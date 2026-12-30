// Own
//! What one device sees of the memory of the guest when somebody is between: an IOMMU.
//!
//! The [`Memory`] that such a device gets, in its calls and for its outside, asks a [`View`] at each access, so no device has to know it. An answer is a place and a range, never a pointer: the access goes
//! on by the ways of `Memory`, with its limits and its marks.
//!
//! **What was seen is forgotten** with [`Behind::forget`], after the tables changed and before the guest is told that it is done:
//! - It waits for the accesses that had begun, each of which is one copy. Those that begin later see the tables as they are now, so it does not wait for them.
//! - Nobody asks and then keeps the answer: a drive or a net that ends later writes by the `Memory`, that asks again at that moment.
//! - What is lent (`Memory::lend`) is written by an address, and nobody can ask it to stop. If it is still lent and its place is not the same any more, `forget` does not wait but says `false`: the guest is
//!   not to be told yet, and the IOMMU tries again later. If the drive never ends, the guest is never told, as with a card that does not answer; its processors go on, and no page is written that is of another one.
//! - Whoever calls it from inside of its own access, a view that looks in its tables, does not wait for itself. That access ends as it had begun.
use crate::memory::Beyond;
use crate::lock;
use std::cell::RefCell;
use std::sync::atomic::{AtomicU64, Ordering, fence};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

/// Which function asks: with the number of its bus that the guest gave it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Who {
    pub bus: u8,
    /// Its place in the bus, and its function in the three lowest bits.
    pub devfn: u8,
    /// The address space of a process, if the access says one.
    pub pasid: Option<u32>,
}

/// From `first` to `last`, both in it, what the function sees is what there is in the memory of the guest from `to` on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Piece {
    pub first: u64,
    pub last: u64,
    pub to: u64,
    pub read: bool,
    pub write: bool,
}

impl Piece {
    /// Where that address is, and how many bytes there are from it on. An answer that does not have the address, or that goes beyond the last one, is no answer.
    fn find(&self, at: u64, write: bool) -> Result<(u64, u64), Beyond> {
        let from = at.checked_sub(self.first).filter(|_| at <= self.last && if write { self.write } else { self.read }).ok_or(Beyond)?;
        Ok((self.to.checked_add(from).ok_or(Beyond)?, (self.last - at).saturating_add(1)))
    }
}

/// Who says what a function sees. It is asked from any thread, with the lock of the device that asks held, so it never waits for a device, not even its own, nor calls the machine.
/// Its tables are of the guest: there is a limit to how many are read for one answer, and only memory is read, never a device.
pub trait View: Send + Sync {
    /// Where that address is now. It changes nothing but the marks of use that the tables may have.
    fn at(&self, who: Who, at: u64, write: bool) -> Result<Piece, Beyond>;
    /// An access that `at` refused was tried. It is told to the IOMMU, if it wants to know, with [`Back::leave`](crate::Back::leave).
    fn refused(&self, _who: Who, _at: u64, _write: bool) {}
    /// An interrupt that is a message: what it is really, or none if it does not go on.
    fn message(&self, who: Who, at: u64, data: u32) -> Option<(u64, u32)>;
}

/// Something that is lent, as the function sees it, and where it was.
struct Hold {
    id: u64,
    first: u64,
    len: u64,
    to: u64,
    write: bool,
}

/// A function that has a view between it and the memory.
pub struct Behind {
    view: Arc<dyn View>,
    /// Its memory goes by the view too, and not only its messages.
    pub(crate) sees: bool,
    /// Its bus and its place there.
    who: AtomicU64,
    /// It goes up each time that something is forgotten; its lowest bit says which of the two counts is that of the accesses that begin.
    turn: AtomicU64,
    under_way: [AtomicU64; 2],
    /// Only one forgets at once.
    forgetting: Mutex<()>,
    held: Mutex<Vec<Hold>>,
    next: AtomicU64,
}

thread_local! {
    /// The accesses in which this thread is: of whom, and in which count.
    static MINE: RefCell<Vec<(usize, usize)>> = const { RefCell::new(Vec::new()) };
}

/// One access under way.
pub(crate) struct Use<'a> {
    of: &'a Behind,
    side: usize,
}

impl Drop for Use<'_> {
    fn drop(&mut self) {
        MINE.with_borrow_mut(|m| m.pop());
        self.of.under_way[self.side].fetch_sub(1, Ordering::SeqCst);
    }
}

/// What is lent is so until the last one lets go of it.
pub(crate) struct Kept {
    of: Arc<Behind>,
    id: u64,
}

impl Drop for Kept {
    fn drop(&mut self) {
        lock(&self.of.held).retain(|h| h.id != self.id);
    }
}

impl Behind {
    pub fn new(view: Arc<dyn View>, bus: u8, devfn: u8) -> Arc<Behind> {
        Self::with(view, bus, devfn, true)
    }
    /// Of one that says to the guest that it goes to the memory directly: only its messages go by the view.
    pub fn for_messages(view: Arc<dyn View>, bus: u8, devfn: u8) -> Arc<Behind> {
        Self::with(view, bus, devfn, false)
    }
    fn with(view: Arc<dyn View>, bus: u8, devfn: u8, sees: bool) -> Arc<Behind> {
        Arc::new(Behind { view, sees, who: AtomicU64::new(u64::from(bus) << 8 | u64::from(devfn)), turn: AtomicU64::new(0), under_way: Default::default(), forgetting: Mutex::default(), held: Mutex::default(), next: AtomicU64::new(0) })
    }
    /// The guest gave another number to its bus.
    pub fn set_place(&self, bus: u8, devfn: u8) {
        self.who.store(u64::from(bus) << 8 | u64::from(devfn), Ordering::Release);
    }
    pub fn who(&self) -> Who {
        let who = self.who.load(Ordering::Acquire);
        Who { bus: (who >> 8) as u8, devfn: who as u8, pasid: None }
    }
    pub fn message(&self, at: u64, data: u32) -> Option<(u64, u32)> {
        self.view.message(self.who(), at, data)
    }

    fn me(&self) -> usize {
        std::ptr::from_ref(self).addr()
    }
    fn begin(&self) -> Use<'_> {
        loop {
            let turn = self.turn.load(Ordering::SeqCst);
            let side = (turn & 1) as usize;
            self.under_way[side].fetch_add(1, Ordering::SeqCst);
            // If the turn passed meanwhile, whoever passed it may not have seen this one.
            if self.turn.load(Ordering::SeqCst) == turn {
                MINE.with_borrow_mut(|m| m.push((self.me(), side)));
                return Use { of: self, side };
            }
            self.under_way[side].fetch_sub(1, Ordering::SeqCst);
        }
    }
    /// Where that address is and how much there is from it on, good while the `Use` lives.
    pub(crate) fn find(&self, at: u64, write: bool) -> Result<(u64, u64, Use<'_>), Beyond> {
        let (this, who) = (self.begin(), self.who());
        match self.view.at(who, at, write).and_then(|p| p.find(at, write)) {
            Ok((to, room)) => Ok((to, room, this)),
            Err(Beyond) => {
                drop(this);
                self.view.refused(who, at, write);
                Err(Beyond)
            }
        }
    }
    /// Notes what is lent, before the `Use` of its answer ends.
    pub(crate) fn keep(self: &Arc<Self>, first: u64, len: u64, to: u64, write: bool) -> Arc<Kept> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        lock(&self.held).push(Hold { id, first, len, to, write });
        Arc::new(Kept { of: self.clone(), id })
    }

    /// The tables of this function changed between two addresses, both in it. True if from now on nobody uses what they said before; false if something is still lent that they do not say any more, and then
    /// it is to be called again. See the beginning of this file.
    pub fn forget(&self, first: u64, last: u64) -> bool {
        let one = lock(&self.forgetting);
        // What the guest wrote in its tables is seen by whoever begins after this.
        fence(Ordering::SeqCst);
        let side = (self.turn.fetch_add(1, Ordering::SeqCst) & 1) as usize;
        let mine = MINE.with_borrow(|m| m.iter().filter(|u| **u == (self.me(), side)).count()) as u64;
        let mut looks = 0u32;
        while self.under_way[side].load(Ordering::SeqCst) > mine {
            looks = looks.saturating_add(1);
            match looks {
                0..64 => std::hint::spin_loop(),
                64..256 => std::thread::yield_now(),
                // Whoever is in the middle of its copy has no processor.
                _ => std::thread::sleep(Duration::from_micros(50)),
            }
        }
        drop(one);
        let who = self.who();
        lock(&self.held).iter().filter(|h| h.first <= last && h.first.saturating_add(h.len - 1) >= first).all(|h| self.goes_on(who, h))
    }
    /// Whether what is lent is still what the function sees there.
    fn goes_on(&self, who: Who, h: &Hold) -> bool {
        let mut done = 0;
        while done < h.len {
            match self.view.at(who, h.first.saturating_add(done), h.write).and_then(|p| p.find(h.first.saturating_add(done), h.write)) {
                Ok((to, room)) if to == h.to.saturating_add(done) => done = done.saturating_add(room),
                _ => return false,
            }
        }
        true
    }
}

/// Those that are behind one IOMMU, for it to have them forget.
#[derive(Default)]
pub struct Behinds(Mutex<Vec<Weak<Behind>>>);

impl Behinds {
    pub fn add(&self, one: &Arc<Behind>) {
        let mut all = lock(&self.0);
        all.retain(|b| b.strong_count() > 0);
        all.push(Arc::downgrade(one));
    }
    /// [`Behind::forget`] of all those that are wanted, by who they are now. True if it was so for every one.
    pub fn forget(&self, wanted: impl Fn(Who) -> bool, first: u64, last: u64) -> bool {
        let all: Vec<_> = lock(&self.0).iter().filter_map(Weak::upgrade).filter(|b| wanted(b.who())).collect();
        // All of them, also after one that could not.
        let mut good = true;
        for b in all {
            good &= b.forget(first, last);
        }
        good
    }
}
