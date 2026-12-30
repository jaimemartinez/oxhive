// Spec: docs/engine-specs/pseries-vio.md
// Public: Linux on Power Architecture Reference, "DMA Address Translation" and "Translation Control Entries"
//! A table of translation (TCE) of a `pseries` machine: what the cards of a bridge, or a device of the virtual bus, reach of the memory of the guest. The guest writes it with calls of the hypervisor, that come here by
//! an area that no guest sees: an entry of 8 bytes for each page, one after another.
//!
//! It is in two parts. The device has the entries, that are its state. The [`Sight`] has the same ones where any thread finds them without the lock of the device, and only for the pieces of the table that have something.
//!
//! An entry that changes is told to those that go by it before the call ends. If a card still has some of it lent, [`register::BUSY`] says so until it lets go: the guest is not to be told before that.
use oxhive_engine_base::*;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<SpaprTce>();

/// The pages of these tables.
pub const PAGE: u64 = 4096;
/// A window of 1 GiB, as that of a bridge of PCI.
pub const USUAL: usize = 1 << 18;
/// 32 GiB.
pub const MOST: usize = 1 << 23;

pub const ENTRIES: u16 = 0;
pub const REGISTERS: u16 = 1;
pub mod register {
    /// Not 0: the devices go to the memory without the table.
    pub const BYPASS: u64 = 0;
    /// 1 while something that was taken away is still in use. Reading it looks again.
    pub const BUSY: u64 = 4;
    pub const LEN: u64 = 8;
}

/// What an entry lets do. Without any it is a fault.
pub const READ: u64 = 1;
pub const WRITE: u64 = 2;

state! {
    pub struct SpaprTceState: "spapr_tce", version 1 {
        /// Each one as the guest gave it, high byte first.
        table: Buffer,
        bypass: bool,
        /// Something that was taken away was still in use the last time that somebody looked.
        busy: bool,
    }
}

/// How many entries go together.
const PART: usize = 512;
type Entries = [AtomicU64; PART];

/// What the devices see by the table.
pub struct Sight {
    parts: Box<[OnceLock<Box<Entries>>]>,
    len: usize,
    bypass: AtomicBool,
    behinds: Behinds,
}

impl Sight {
    pub fn new(len: usize) -> Result<Arc<Sight>, Refused> {
        if len == 0 || len > MOST {
            return Err(Refused::new(format!("a table of translation has from 1 to {MOST} entries")));
        }
        Ok(Arc::new(Sight { parts: (0..len.div_ceil(PART)).map(|_| OnceLock::new()).collect(), len, bypass: AtomicBool::new(false), behinds: Behinds::default() }))
    }
    fn entry(&self, n: usize) -> u64 {
        self.parts.get(n / PART).and_then(OnceLock::get).map_or(0, |p| p[n % PART].load(Ordering::SeqCst))
    }
    /// True if it changed.
    fn set(&self, n: usize, entry: u64) -> bool {
        let Some(part) = self.parts.get(n / PART) else { return false };
        if entry == 0 && part.get().is_none() {
            return false;
        }
        part.get_or_init(|| Box::new([const { AtomicU64::new(0) }; PART]))[n % PART].swap(entry, Ordering::SeqCst) != entry
    }
    /// For one more device that goes by this table.
    pub fn behind(self: &Arc<Self>) -> Arc<Behind> {
        let behind = Behind::new(self.clone(), 0, 0);
        self.behinds.add(&behind);
        behind
    }
}

impl View for Sight {
    fn at(&self, _: Who, at: u64, _: bool) -> Result<Piece, Beyond> {
        if self.bypass.load(Ordering::SeqCst) {
            return Ok(Piece { first: 0, last: u64::MAX, to: 0, read: true, write: true });
        }
        let n = usize::try_from(at / PAGE).ok().filter(|n| *n < self.len).ok_or(Beyond)?;
        let entry = self.entry(n);
        let first = at & !(PAGE - 1);
        Ok(Piece { first, last: first | (PAGE - 1), to: entry & !(PAGE - 1), read: entry & READ != 0, write: entry & WRITE != 0 })
    }
    /// The messages of a card are for the bridge, not for the memory.
    fn message(&self, _: Who, at: u64, data: u32) -> Option<(u64, u32)> {
        Some((at, data))
    }
}

pub struct SpaprTce {
    sight: Arc<Sight>,
    s: SpaprTceState,
}

impl SpaprTce {
    fn forget(&mut self, first: u64, last: u64) {
        // What waited before is not forgotten by a change in another place.
        self.s.busy = if self.s.busy { !self.sight.behinds.forget(|_| true, 0, u64::MAX) } else { !self.sight.behinds.forget(|_| true, first, last) };
    }
    /// What the devices see is made as the state is.
    fn show(&mut self) {
        let mut changed = self.sight.bypass.swap(self.s.bypass, Ordering::SeqCst) != self.s.bypass;
        for (n, entry) in self.s.table.as_slice().as_chunks::<8>().0.iter().enumerate() {
            changed |= self.sight.set(n, u64::from_be_bytes(*entry));
        }
        if changed {
            self.forget(0, u64::MAX);
        }
    }
}

impl Device for SpaprTce {
    const NAME: &'static str = "spapr-tce-table";
    type Setup = Arc<Sight>;
    type State = SpaprTceState;

    fn setup(_: &Options) -> Result<Arc<Sight>, Refused> {
        Sight::new(USUAL)
    }
    fn apart(setup: &Arc<Sight>) -> Arc<Sight> {
        // It was made with that length before.
        Sight::new(setup.len).unwrap_or_else(|_| setup.clone())
    }
    fn new(sight: Arc<Sight>) -> Result<Self, Refused> {
        let table = Buffer::new(sight.len * 8);
        Ok(SpaprTce { sight, s: SpaprTceState { table, bypass: false, busy: false } })
    }
    fn shape(&self) -> Shape {
        let entries = Area::new("spapr-tce-entries", self.sight.len as u64 * 8).accepts(Size::Eight, Size::Eight).works(Size::Eight, Size::Eight).order(Order::Big);
        let registers = Area::new("spapr-tce-registers", register::LEN).accepts(Size::Four, Size::Four).works(Size::Four, Size::Four).order(Order::Big);
        Shape { areas: vec![entries, registers], lines_in: vec![], lines_out: vec![] }
    }
    fn state(&mut self) -> &mut SpaprTceState {
        &mut self.s
    }
    fn check(&self, s: &SpaprTceState) -> Result<(), Refused> {
        if s.table.as_slice().len() != self.sight.len * 8 {
            return Err(Refused::new("it is of a table of translation with another number of entries"));
        }
        Ok(())
    }
    fn resume(&mut self, _: &mut Cx) {
        self.show();
    }
    /// It keeps its shape and loses its entries.
    fn reset(&mut self, _: Reset, _: &mut Cx) {
        self.s.bypass = false;
        if self.s.table.as_slice().iter().any(|b| *b != 0) {
            let len = self.s.table.as_slice().len();
            if let Some(all) = self.s.table.piece(0, len) {
                all.fill(0);
            }
        }
        // The cards begin again too, and let go of what they had.
        self.s.busy = false;
        self.show();
        self.s.busy = false;
    }
    fn read(&mut self, place: Place, _: Size, _: &mut Cx) -> u64 {
        match (place.area, place.at) {
            (ENTRIES, at) => self.s.table.as_slice().get(at as usize..at as usize + 8).map_or(0, |b| Order::Big.number(b)),
            (_, register::BYPASS) => self.s.bypass.into(),
            _ => {
                if self.s.busy {
                    self.forget(0, u64::MAX);
                }
                self.s.busy.into()
            }
        }
    }
    fn write(&mut self, place: Place, _: Size, value: u64, _: &mut Cx) {
        match (place.area, place.at) {
            (ENTRIES, at) => {
                let Some(entry) = self.s.table.piece(at as usize, 8) else { return };
                Order::Big.bytes(value, entry);
                if self.sight.set((at / 8) as usize, value) {
                    let first = at / 8 * PAGE;
                    self.forget(first, first | (PAGE - 1));
                }
            }
            (_, register::BYPASS) => {
                self.s.bypass = value != 0;
                if self.sight.bypass.swap(self.s.bypass, Ordering::SeqCst) != self.s.bypass {
                    self.forget(0, u64::MAX);
                }
            }
            _ => {}
        }
    }
}
