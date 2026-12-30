// Spec: docs/engine-specs/acpi-erst.md
// Public: ACPI Specification 6.5, UEFI Forum, August 2022, 18.5
//! `acpi-erst`: a place where the guest keeps the records of its errors, so that they outlive a crash of it and also a new start.
//!
//! The store is a memory, and perhaps a file that has the same: what is written goes to both. The file is not mapped, because whoever cut it would end the engine with the next access. What is in it may come from outside, so nothing of it is believed.
use crate::{About, Bar, Cx, Function, Seat, Wide, regs};
use oxhive_engine_base::*;
use std::fs::File;
use std::io;
use std::os::fd::AsFd;
use std::os::unix::fs::FileExt;
use std::sync::Arc;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<crate::Pci<Erst>>();

state! {
    /// What a guest can notice, but for the store.
    pub struct ErstState: "acpi-erst", version 1 {
        operation: u8,
        status: u8,
        offset: u32,
        value: u64,
        record: u64,
        /// The slot where the walk goes on.
        walk: u32,
        window: Buffer,
    }
}

const MARK: u64 = u64::from_le_bytes(*b"ERSTSTOR");
const VERSION: u32 = 0x0100;
/// Where the map begins: after the header.
const MAP: u64 = 24;
/// The shortest record, and where it says its length and its identifier.
const LEAST: u32 = 128;
const LEN_AT: usize = 20;
const ID_AT: usize = 96;
/// No record has it, and it is the answer when there are no more.
const NO_MORE: u64 = u64::MAX;
/// It has to come with the order to do it.
const DO_IT: u8 = 0x9c;

mod operation {
    pub const WRITE: u8 = 0;
    pub const READ: u8 = 1;
    pub const CLEAR: u8 = 2;
}
mod status {
    pub const DONE: u8 = 0;
    pub const NO_SPACE: u8 = 1;
    pub const FAILED: u8 = 3;
    pub const EMPTY: u8 = 4;
    pub const NOT_FOUND: u8 = 5;
}

/// Its store: slots of the same size, of which the first ones have the header and the map.
#[derive(Clone)]
pub struct Store {
    all: Memory,
    /// The file, that may be cut or be on a disk without room.
    file: Option<Arc<File>>,
    slot: u32,
    first: u32,
    slots: u32,
}

/// First in the file: what could not be kept there is not in the memory either.
fn put(all: &Memory, file: Option<&File>, at: u64, bytes: &[u8]) -> Result<(), Beyond> {
    if let Some(file) = file {
        file.write_all_at(bytes, at).map_err(|_| Beyond)?;
    }
    all.write(at, bytes)
}

impl Store {
    /// One that begins with zeros is new, and has slots of `slot` bytes.
    pub fn new(all: Memory, file: Option<Arc<File>>, size: u64, slot: u32) -> Result<Store, Refused> {
        let broken = || Refused::new("ERST backend storage header is invalid");
        if !slot.is_power_of_two() || slot < 4096 {
            return Err(Refused::new(format!("ERST record_size {slot} is invalid")));
        }
        let mut header = [0; MAP as usize];
        all.read(0, &mut header).map_err(|_| broken())?;
        let long = |at: usize| u32::from_le_bytes([header[at], header[at + 1], header[at + 2], header[at + 3]]);
        let mark = u64::from(long(0)) | u64::from(long(4)) << 32;
        let slot = if mark == 0 { slot } else { long(8) };
        if mark != 0 && (mark != MARK || !slot.is_power_of_two() || slot < 4096 || long(16) != VERSION) {
            return Err(broken());
        }
        if !size.is_multiple_of(slot.into()) {
            return Err(Refused::new(format!("ACPI ERST requires storage size be multiple of record size ({} KiB)", slot >> 10)));
        }
        let slots = u32::try_from(size / u64::from(slot)).map_err(|_| Refused::new("that is too much for the records of errors"))?;
        let first = (MAP + 8 * u64::from(slots)).div_ceil(slot.into()) as u32;
        if first >= slots {
            return Err(Refused::new("there is no room for a record of errors"));
        }
        if mark == 0 {
            let start = first * slot;
            let header = [&MARK.to_le_bytes()[..], &slot.to_le_bytes(), &start.to_le_bytes(), &VERSION.to_le_bytes(), &[0; 4]].concat();
            put(&all, file.as_deref(), 0, &header).map_err(|_| Refused::new("the store of the records of errors cannot be written"))?;
        } else if u64::from(long(12)) != u64::from(first) * u64::from(slot) {
            return Err(broken());
        }
        Ok(Store { all, file, slot, first, slots })
    }
    fn put(&self, at: u64, bytes: &[u8]) -> Result<(), Beyond> {
        put(&self.all, self.file.as_deref(), at, bytes)
    }
    /// What came to the memory from another computer, or with a state that was kept, goes to the file.
    fn settle(&self) -> io::Result<()> {
        let Some(file) = &self.file else { return Ok(()) };
        let (mut ours, mut its) = (vec![0; 1 << 16], vec![0; 1 << 16]);
        let size = u64::from(self.slots) * u64::from(self.slot);
        for at in (0..size).step_by(1 << 16) {
            let len = (size - at).min(1 << 16) as usize;
            self.all.read(at, &mut ours[..len]).map_err(|Beyond| io::ErrorKind::InvalidInput)?;
            if file.read_exact_at(&mut its[..len], at).is_err() || ours[..len] != its[..len] {
                file.write_all_at(&ours[..len], at)?;
            }
        }
        Ok(())
    }

    fn id(&self, n: u32) -> u64 {
        self.all.load_u64(MAP + 8 * u64::from(n)).unwrap_or(0)
    }
    /// The records that there are, from a slot on. An identifier that cannot be is that of nobody.
    fn records(&self, from: u32) -> impl Iterator<Item = (u32, u64)> {
        (from.max(self.first)..self.slots).map(|n| (n, self.id(n))).filter(|(_, id)| *id != 0 && *id != NO_MORE)
    }
    fn find(&self, id: u64) -> Option<u32> {
        self.records(0).find(|(_, i)| *i == id).map(|(n, _)| n)
    }
    fn at(&self, n: u32) -> u64 {
        u64::from(n) * u64::from(self.slot)
    }

    /// Everything of the slot before its place in the map, so that a crash of the node in the middle leaves none by halves that looks whole.
    fn write(&self, record: &[u8], id: u64) -> u8 {
        let free = || (self.first..self.slots).find(|n| matches!(self.id(*n), 0 | NO_MORE));
        let Some(n) = self.find(id).or_else(free) else { return status::NO_SPACE };
        let mut whole = record.to_vec();
        whole.resize(self.slot as usize, 0xff);
        let good = self.put(self.at(n), &whole).and_then(|()| self.put(MAP + 8 * u64::from(n), &id.to_le_bytes())).and_then(|()| self.count());
        if good.is_ok() { status::DONE } else { status::FAILED }
    }
    fn clear(&self, id: u64) -> u8 {
        let Some(n) = self.find(id) else { return status::NOT_FOUND };
        let good = self.put(MAP + 8 * u64::from(n), &[0; 8]).and_then(|()| self.count()).and_then(|()| self.put(self.at(n), &vec![0xff; self.slot as usize]));
        if good.is_ok() { status::DONE } else { status::FAILED }
    }
    /// The header says how many there are, for whoever reads the file.
    fn count(&self) -> Result<(), Beyond> {
        self.put(20, &(self.records(0).count() as u32).to_le_bytes())
    }
}

#[derive(Clone)]
pub struct Setup {
    pub store: Store,
}

pub struct Erst {
    store: Store,
    s: ErstState,
}

impl Erst {
    /// The record that the guest put in the window, from where it said, with its identifier.
    fn given(&self) -> Option<(&[u8], u64)> {
        let from = self.s.window.as_slice().get(self.s.offset as usize..)?;
        let len = u32::from_le_bytes(*from.get(LEN_AT..)?.first_chunk()?);
        let id = u64::from_le_bytes(*from.get(ID_AT..)?.first_chunk()?);
        let record = from.get(..len as usize).filter(|_| len >= LEAST)?;
        (id != 0 && id != NO_MORE).then_some((record, id))
    }
    fn fetch(&mut self) -> u8 {
        let store = &self.store;
        if self.s.record == NO_MORE {
            return status::FAILED;
        }
        let Some((first, _)) = store.records(0).next() else { return status::EMPTY };
        let n = if self.s.record == 0 { Some(first) } else { store.find(self.s.record) };
        let Some(n) = n else {
            // The guest goes over them from the beginning, to know which ones there are.
            self.s.walk = 0;
            return status::NOT_FOUND;
        };
        let len = store.all.load_u32(store.at(n) + LEN_AT as u64).unwrap_or(0);
        if len < LEAST || len > store.slot {
            return status::FAILED;
        }
        match self.s.window.piece(self.s.offset as usize, len as usize) {
            Some(to) => store.all.read(store.at(n), to).map_or(status::FAILED, |()| status::DONE),
            _ => status::FAILED,
        }
    }
    fn next_id(&mut self) -> u64 {
        match self.store.records(self.s.walk).next() {
            Some((n, id)) => {
                self.s.walk = n + 1;
                id
            }
            None => {
                self.s.walk = 0;
                NO_MORE
            }
        }
    }

    fn act(&mut self, action: u32, cx: &mut Cx) {
        let value = self.s.value;
        match action {
            0..=3 | 11 => self.s.operation = action as u8,
            4 => self.s.offset = value as u32,
            5 if value as u8 == DO_IT => {
                self.s.status = match self.s.operation {
                    operation::WRITE => self.given().map_or(status::FAILED, |(record, id)| self.store.write(record, id)),
                    operation::READ => self.fetch(),
                    operation::CLEAR if matches!(self.s.record, 0 | NO_MORE) => status::FAILED,
                    operation::CLEAR => self.store.clear(self.s.record),
                    _ => status::DONE,
                };
            }
            // All of it is done when it is asked for.
            6 => self.s.value = 0,
            7 => self.s.value = self.s.status.into(),
            8 => self.s.value = self.next_id(),
            9 => self.s.record = value,
            10 => self.s.value = self.store.records(0).count() as u64,
            13 => self.s.value = (regs::long(cx.config(), regs::BARS + 4) & !0xf).into(),
            14 => self.s.value = self.store.slot.into(),
            15 => self.s.value = 0,
            // In microseconds: 100 at the most, and 10 as usual.
            16 => self.s.value = 100 << 32 | 10,
            _ => {}
        }
    }
}

/// The name of its registers, by which the tables find them.
pub const REGISTERS: &str = "acpi-erst";

impl Function for Erst {
    const NAME: &'static str = "acpi-erst";
    type Setup = Setup;
    type State = ErstState;
    // The window is as the guest left it.
    const OUTLIVES_RESET: bool = true;

    const OPTIONS: &'static [Opt] = &[
        Opt { name: "memdev", kind: "text", about: "the memory where the records are: its name, or how much, and perhaps `shared` or `own` and its file" },
        Opt { name: "record_size", kind: "number", about: "how long a record can be, for a new store: a power of 2 from 4096 on" },
    ];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        let text = options.text("memdev").ok_or_else(|| Refused::new("'memdev' property is not set"))?;
        let mut parts = text.splitn(3, ' ');
        let bad = || Refused::new(format!("memdev={text}: it is how much, `shared` or `own`, and a file"));
        let size: u64 = parts.next().and_then(|n| n.parse().ok()).ok_or_else(bad)?;
        let all = Memory::new(vec![Part { start: 0, len: size, file: None, read_only: false }])?;
        let file = match (parts.next(), parts.next()) {
            (None, _) => None,
            (Some(how @ ("shared" | "own")), Some(path)) => {
                let bad = |e: io::Error| Refused::new(format!("{path}: {e}"));
                let file = File::options().read(true).write(how == "shared").open(path).map_err(bad)?;
                if file.metadata().map_err(bad)?.len() < size {
                    return Err(Refused::new(format!("{path}: it is shorter than {size} bytes")));
                }
                all.read_from(file.as_fd(), 0, 0, size).map_err(bad)?;
                (how == "shared").then(|| Arc::new(file))
            }
            _ => return Err(bad()),
        };
        Ok(Setup { store: Store::new(all, file, size, options.fitting("record_size")?.unwrap_or(8192))? })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        let window = Buffer::new(setup.store.slot as usize);
        Ok(Erst { store: setup.store, s: ErstState { operation: 0, status: 0, offset: 0, value: 0, record: 0, walk: 0, window } })
    }
    fn about(&self, _: &Seat) -> About {
        let window = Area::new("window", self.store.slot.into()).accepts(Size::One, Size::Eight).works(Size::One, Size::Eight).unaligned();
        About {
            vendor: 0x1b36,
            device: 0x0012,
            class: 0xff_00_00,
            bars: vec![Bar::new(0, Wide::Memory, Area::new(REGISTERS, 16).accepts(Size::Four, Size::Eight).works(Size::Four, Size::Eight)), Bar::new(1, Wide::Memory, window)],
            ..About::default()
        }
    }
    fn memory(&self) -> Option<Memory> {
        Some(self.store.all.clone())
    }
    fn apart(setup: &Setup) -> Setup {
        // Without room for another one there is nothing to try.
        let all = setup.store.all.copied().unwrap_or_default();
        Setup { store: Store { all, file: None, ..setup.store } }
    }
    fn state(&mut self) -> &mut ErstState {
        &mut self.s
    }
    fn check(&self, s: &ErstState) -> Result<(), Refused> {
        if s.window.as_slice().len() != self.store.slot as usize {
            return Err(Refused::new("its records are of another size"));
        }
        Ok(())
    }

    fn resume(&mut self, cx: &mut Cx) {
        if let Err(e) = self.store.settle() {
            cx.tell(Tell::Said(format!("the records of errors do not go to their file: {e}").into()));
        }
    }
    fn reset(&mut self, _: Reset, _: &mut Cx) {
        let window = std::mem::replace(&mut self.s.window, Buffer::new(0));
        self.s = ErstState { operation: 0, status: 0, offset: 0, value: 0, record: 0, walk: 0, window };
    }

    fn read(&mut self, place: Place, size: Size, _: &mut Cx) -> u64 {
        let (at, len) = (place.at as usize, size.bytes());
        if place.area == 1 {
            let mut all = [0; 8];
            if let Some(from) = self.s.window.as_slice().get(at..at + len) {
                all[..len].copy_from_slice(from);
            }
            return u64::from_le_bytes(all);
        }
        match at {
            8 => self.s.value,
            12 => self.s.value >> 32,
            _ => 0,
        }
    }
    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut Cx) {
        let (at, len) = (place.at as usize, size.bytes());
        if place.area == 1 {
            if let Some(to) = self.s.window.piece(at, len) {
                to.copy_from_slice(&value.to_le_bytes()[..len]);
            }
            return;
        }
        match (at, len) {
            (0, _) => self.act(value as u32, cx),
            (8, 8) => self.s.value = value,
            (8, _) => self.s.value = self.s.value & !0xffff_ffff | value & 0xffff_ffff,
            (12, _) => self.s.value = self.s.value & 0xffff_ffff | value << 32,
            _ => {}
        }
    }
}
