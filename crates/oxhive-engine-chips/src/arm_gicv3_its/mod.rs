// Spec: docs/engine-specs/arm-gicv3.md
// Public: ARM IHI 0069, chapter 5, the Interrupt Translation Service
//! Turns the messages of the devices into interrupts of a GIC of version 3, by tables that are in the memory of the guest: which device, which of its events, which collection, which processor. The guest does not write in the tables
//! but in a queue of commands.
//!
//! Nothing of the tables is kept here, so a machine that goes to another place takes them with its memory. Who sends a message is known by the bus and never by what is written: it comes by the line "messages" (`from`).
//!
//! Not there yet: the virtual interrupts of version 4.
use crate::arm_gicv3::{MADE_BY, MESSAGES, identity, its};
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Its>();

/// How long each of its two halves is: what it is told, and where the messages are written.
pub const HALF: u64 = 0x1_0000;
/// Where a message is written, in the second one.
pub const TRANSLATER: u64 = 0x40;
/// The line out, to `GicSetup::from_its`.
pub const TO_GIC: u16 = 0;

/// The address with which a message of a device of PCI enters by the line, by its bus, its place and its function.
pub fn from(device: u16) -> u64 {
    u64::from(device) << 16 | TRANSLATER
}

state! {
    pub struct ItsState: "arm-gicv3-its", version 1 {
        on: bool,
        queue: u64,
        /// Up to where the guest has written, and up to where it was read.
        written: u32,
        read: u32,
        /// It could not read something of the memory, and waits until the guest says that it goes on.
        stalled: bool,
        devices: u64,
        collections: u64,
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ItsSetup {
    pub cpus: u16,
    /// The GIC has no secure side: then the guest may say from where the commands are read.
    pub one_side: bool,
}

pub struct Its {
    setup: ItsSetup,
    s: ItsState,
}

const VALID: u64 = 1 << 63;
/// 16 bits for each device, event and collection.
const NUMBERS: u32 = 1 << 16;
/// How many commands are done before the others go on.
const TOGETHER: u32 = 64;
const COMMAND: u32 = 32;

mod base {
    pub const TWO_LEVELS: u64 = 1 << 62;
    /// What the guest can write.
    pub const WRITTEN: u64 = 0xf8e0_ffff_ffff_ffff;
    /// What each one is, that its entries have 8 bytes, and pages of 64 KiB until something else is said.
    pub const DEVICES: u64 = 1 << 56 | 7 << 48;
    pub const COLLECTIONS: u64 = 4 << 56 | 7 << 48;
    pub const FRESH: u64 = 2 << 8;
}
const QUEUE: u64 = VALID | 7 << 59 | 7 << 53 | 0x000f_ffff_ffff_f000 | 3 << 10 | 0xff;

/// A command that is wrong is passed over; one that needs something that cannot be read stops the queue.
enum No {
    Wrong,
    Lost,
}
impl std::convert::From<Beyond> for No {
    fn from(_: Beyond) -> No {
        No::Lost
    }
}
type Done<T> = Result<T, No>;

/// An interrupt, as it is in the table of its device.
#[derive(Clone, Copy)]
struct Entry {
    at: u64,
    irq: u32,
    collection: u16,
}

fn number(bytes: &[u8]) -> u64 {
    bytes.iter().rev().fold(0, |all, b| all << 8 | u64::from(*b))
}
fn half(all: u64, high: bool) -> u32 {
    (all >> if high { 32 } else { 0 }) as u32
}
fn put_half(all: u64, high: bool, value: u32) -> u64 {
    if high { all & 0xffff_ffff | u64::from(value) << 32 } else { all >> 32 << 32 | u64::from(value) }
}

impl Its {
    fn word(&self, at: u64, cx: &mut Cx) -> Done<u64> {
        let mut b = [0; 8];
        cx.memory().read(at, &mut b)?;
        Ok(u64::from_le_bytes(b))
    }
    /// Where the entry of a number is in one of the two tables.
    fn place(&self, table: u64, n: u32, cx: &mut Cx) -> Done<u64> {
        if table & VALID == 0 || n >= NUMBERS {
            return Err(No::Wrong);
        }
        let page: u64 = [0x1000, 0x4000, 0x1_0000, 0x1_0000][(table >> 8 & 3) as usize];
        // In pages of 64 KiB the four lowest bits of the page are the highest ones of the address.
        let at = if page == 0x1_0000 { table & 0xffff_ffff_0000 | (table >> 12 & 0xf) << 48 } else { table & 0xffff_ffff_f000 };
        let (len, n) = (((table & 0xff) + 1) * page, u64::from(n));
        if table & base::TWO_LEVELS == 0 {
            return if n * 8 < len { Ok(at + n * 8) } else { Err(No::Wrong) };
        }
        let each = page / 8;
        if n / each * 8 >= len {
            return Err(No::Wrong);
        }
        let second = self.word(at + n / each * 8, cx)?;
        if second & VALID == 0 {
            return Err(No::Wrong);
        }
        Ok((second & 0x000f_ffff_ffff_f000 & !(page - 1)) + n % each * 8)
    }
    /// The table of a device: where it is, and how many events it has.
    fn events(&self, device: u32, cx: &mut Cx) -> Done<(u64, u32)> {
        let at = self.place(self.s.devices, device, cx)?;
        let entry = self.word(at, cx)?;
        // It is memory of the guest, that may have written there itself.
        let bits = (entry >> 1 & 0x1f) as u32 + 1;
        if entry & 1 == 0 || bits > 16 { Err(No::Wrong) } else { Ok(((entry >> 6 & 0xfff_ffff_ffff) << 8, 1 << bits)) }
    }
    fn place_of(&self, device: u32, event: u32, cx: &mut Cx) -> Done<u64> {
        let (at, count) = self.events(device, cx)?;
        if event < count { Ok(at + u64::from(event) * 12) } else { Err(No::Wrong) }
    }
    fn entry(&self, device: u32, event: u32, cx: &mut Cx) -> Done<Entry> {
        let at = self.place_of(device, event, cx)?;
        let entry = self.word(at, cx)?;
        let irq = (entry >> 2 & 0xff_ffff) as u32;
        if entry & 3 != 3 || !(MESSAGES..NUMBERS).contains(&irq) { Err(No::Wrong) } else { Ok(Entry { at, irq, collection: (entry >> 32) as u16 }) }
    }
    fn put_entry(&self, e: Entry, cx: &mut Cx) -> Done<()> {
        let mut b = [0; 12];
        b[..8].copy_from_slice(&(3 | u64::from(e.irq) << 2 | u64::from(e.collection) << 32).to_le_bytes());
        // No bell.
        b[8..].copy_from_slice(&1023u32.to_le_bytes());
        Ok(cx.memory().write(e.at, &b)?)
    }
    fn processor(&self, collection: u16, cx: &mut Cx) -> Done<u16> {
        let at = self.place(self.s.collections, collection.into(), cx)?;
        let entry = self.word(at, cx)?;
        self.exists(entry >> 1 & 0xffff).filter(|_| entry & 1 != 0).ok_or(No::Wrong)
    }
    fn exists(&self, cpu: u64) -> Option<u16> {
        u16::try_from(cpu).ok().filter(|n| *n < self.setup.cpus)
    }

    fn command(&self, c: &[u8; COMMAND as usize], cx: &mut Cx) -> Done<()> {
        let word = |n: usize| number(&c[8 * n..8 * n + 8]);
        let (device, event, third) = ((word(0) >> 32) as u32, word(1) as u32, word(2));
        let (collection, valid) = (third as u16, third & VALID != 0);
        let target = |w: u64| self.exists(w >> 16 & 0xf_ffff_ffff).ok_or(No::Wrong);
        match c[0] {
            // MAPD: the table of a device.
            0x08 => {
                let size = word(1) & 0x1f;
                let at = self.place(self.s.devices, device, cx)?;
                if valid && size > 15 {
                    return Err(No::Wrong);
                }
                let entry = if valid { 1 | size << 1 | (third >> 8 & 0xfff_ffff_ffff) << 6 } else { 0 };
                cx.memory().write(at, &entry.to_le_bytes())?;
            }
            // MAPC: the processor of a collection.
            0x09 => {
                let entry = if valid { 1 | u64::from(target(third)?) << 1 } else { 0 };
                let at = self.place(self.s.collections, collection.into(), cx)?;
                cx.memory().write(at, &entry.to_le_bytes())?;
            }
            // MAPTI and MAPI: the interrupt of an event, that may be the same number.
            code @ (0x0a | 0x0b) => {
                let irq = if code == 0x0a { (word(1) >> 32) as u32 } else { event };
                let at = self.place_of(device, event, cx)?;
                if !(MESSAGES..NUMBERS).contains(&irq) {
                    return Err(No::Wrong);
                }
                self.put_entry(Entry { at, irq, collection }, cx)?;
            }
            // MOVI: to another collection.
            0x01 => {
                let e = self.entry(device, event, cx)?;
                let (before, after) = (self.processor(e.collection, cx)?, self.processor(collection, cx)?);
                self.put_entry(Entry { collection, ..e }, cx)?;
                tell(cx, its::MOVE, before, u64::from(after) << 32 | u64::from(e.irq));
            }
            // INT, CLEAR, DISCARD and INV.
            code @ (0x03 | 0x04 | 0x0f | 0x0c) => {
                let e = self.entry(device, event, cx)?;
                let cpu = self.processor(e.collection, cx)?;
                if code == 0x0f {
                    cx.memory().write(e.at, &[0; 12])?;
                }
                let what = match code {
                    0x03 => its::SET,
                    0x0c => its::LOOK,
                    _ => its::CLEAR,
                };
                tell(cx, what, cpu, e.irq.into());
            }
            // INVALL
            0x0d => {
                let cpu = self.processor(collection, cx)?;
                tell(cx, its::LOOK, cpu, 0);
            }
            // MOVALL
            0x0e => {
                let (before, after) = (target(third)?, target(word(3))?);
                tell(cx, its::MOVE_ALL, before, u64::from(after) << 32);
            }
            // SYNC, for which nothing is ever left; and those that are not here.
            _ => {}
        }
        Ok(())
    }
    /// Does what is in the queue, or a part of it.
    fn go(&mut self, cx: &mut Cx) {
        let (at, len) = (self.s.queue & 0x000f_ffff_ffff_f000, ((self.s.queue & 0xff) as u32 + 1) * 0x1000);
        // Out of the queue there is nothing to read.
        if !self.s.on || self.s.stalled || self.s.queue & VALID == 0 || self.s.written >= len || self.s.read >= len {
            return cx.wake(0, None);
        }
        for _ in 0..TOGETHER {
            if self.s.read == self.s.written {
                break;
            }
            let mut c = [0; COMMAND as usize];
            // Where there is no memory there are zeros, that are no command: they are passed over, and only a table that is lost stops it.
            if cx.memory().read(at + u64::from(self.s.read), &mut c).is_err() {
                c.fill(0);
            }
            if let Err(No::Lost) = self.command(&c, cx) {
                self.s.stalled = true;
                break;
            }
            self.s.read = (self.s.read + COMMAND) % len;
        }
        let more = !self.s.stalled && self.s.read != self.s.written;
        let now = cx.now();
        cx.wake(0, more.then_some(now));
    }
    fn translate(&self, device: u16, event: u32, cx: &mut Cx) {
        if !self.s.on {
            return;
        }
        if let Ok(e) = self.entry(device.into(), event, cx)
            && let Ok(cpu) = self.processor(e.collection, cx)
        {
            tell(cx, its::SET, cpu, e.irq.into());
        }
    }

    fn read_word(&self, at: u64) -> u32 {
        /// Entries of 12 bytes, 16 bits of event, of device and of collection.
        const TYPE: u64 = 0x1f_0001_efb1;
        let s = &self.s;
        let high = at & 4 != 0;
        match at {
            // It is always quiet.
            0x00 => 1 << 31 | u32::from(s.on),
            0x04 => MADE_BY,
            0x08 | 0x0c => half(TYPE, high),
            0x80 | 0x84 => half(s.queue, high),
            0x88 => s.written,
            0x90 => s.read | u32::from(s.stalled),
            0x100 | 0x104 => half(s.devices, high),
            0x108 | 0x10c => half(s.collections, high),
            _ => identity(at, 0x94),
        }
    }
    fn write_word(&mut self, at: u64, value: u32) {
        /// Where a pointer of the queue may be.
        const POINTER: u32 = 0xf_ffe0;
        let s = &mut self.s;
        let high = at & 4 != 0;
        match at {
            0x00 => {
                let on = value & 1 != 0;
                s.stalled &= s.on || !on;
                s.on = on;
            }
            0x80 | 0x84 if !s.on => {
                s.queue = put_half(s.queue, high, value) & QUEUE;
                (s.read, s.stalled) = (0, false);
            }
            0x88 => (s.written, s.stalled) = (value & POINTER, false),
            0x90 if self.setup.one_side && !s.on => (s.read, s.stalled) = (value & POINTER, false),
            0x100 | 0x104 if !s.on => s.devices = put_half(s.devices, high, value) & base::WRITTEN | base::DEVICES,
            0x108 | 0x10c if !s.on => s.collections = put_half(s.collections, high, value) & base::WRITTEN | base::COLLECTIONS,
            _ => {}
        }
    }
    fn fresh() -> ItsState {
        ItsState { on: false, queue: 0, written: 0, read: 0, stalled: false, devices: base::DEVICES | base::FRESH, collections: base::COLLECTIONS | base::FRESH }
    }
}

fn tell(cx: &mut Cx, what: u64, cpu: u16, data: u64) {
    cx.send(TO_GIC, what | u64::from(cpu), data);
}

impl Device for Its {
    const NAME: &'static str = "arm-gicv3-its";
    type Setup = ItsSetup;
    type State = ItsState;

    fn setup(_: &Options) -> Result<ItsSetup, Refused> {
        Ok(ItsSetup { cpus: 1, one_side: true })
    }
    fn new(setup: ItsSetup) -> Result<Self, Refused> {
        if setup.cpus == 0 { Err(Refused::new("the GIC of an ITS has a processor at least")) } else { Ok(Its { setup, s: Self::fresh() }) }
    }
    fn shape(&self) -> Shape {
        let area = |name| Area::new(name, HALF).accepts(Size::One, Size::Eight).works(Size::One, Size::Eight);
        Shape {
            areas: vec![area("control"), area("translation")],
            lines_in: vec![Lines { name: "messages", first: 0, count: 1 }],
            lines_out: vec![Lines { name: "to-gic", first: TO_GIC, count: 1 }],
        }
    }
    fn state(&mut self) -> &mut ItsState {
        &mut self.s
    }
    fn check(&self, s: &ItsState) -> Result<(), Refused> {
        let pointers = [s.read, s.written].iter().all(|n| n & !0xf_ffe0 == 0);
        let tables = s.devices & !base::WRITTEN == base::DEVICES && s.collections & !base::WRITTEN == base::COLLECTIONS;
        if pointers && tables && s.queue & !QUEUE == 0 { Ok(()) } else { Err(Refused::new("its tables or its queue cannot be those")) }
    }
    fn resume(&mut self, cx: &mut Cx) {
        let waits = self.s.on && !self.s.stalled && self.s.read != self.s.written;
        let now = cx.now();
        cx.wake(0, waits.then_some(now));
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        self.s = Self::fresh();
        cx.wake(0, None);
    }
    fn read(&mut self, place: Place, size: Size, _: &mut Cx) -> u64 {
        match (place.area, size) {
            (0, Size::Four) => self.read_word(place.at).into(),
            (0, Size::Eight) if matches!(place.at, 0x08 | 0x80..=0x90 | 0x100 | 0x108) => u64::from(self.read_word(place.at)) | u64::from(self.read_word(place.at + 4)) << 32,
            _ => 0,
        }
    }
    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut Cx) {
        match (place.area, size) {
            (0, Size::Four) => self.write_word(place.at, value as u32),
            (0, Size::Eight) if matches!(place.at, 0x80..=0x90 | 0x100 | 0x108) => {
                self.write_word(place.at, value as u32);
                self.write_word(place.at + 4, half(value, true));
            }
            // A processor that writes there is the device 0.
            (1, Size::Two | Size::Four) if place.at == TRANSLATER => return self.translate(0, value as u32, cx),
            _ => return,
        }
        self.go(cx);
    }
    fn due(&mut self, _: u16, cx: &mut Cx) {
        self.go(cx);
    }
    fn message(&mut self, _: u16, at: u64, data: u64, cx: &mut Cx) {
        if let Ok(device) = u16::try_from(at >> 16)
            && at & 0xffff == TRANSLATER
        {
            self.translate(device, data as u32, cx);
        }
    }
}
