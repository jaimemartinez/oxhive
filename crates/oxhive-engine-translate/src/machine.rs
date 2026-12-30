// Own
//! The memory and the processors of a whole machine: the tables of pages that the translated code looks in, what is done when a page is not there, devices, and how the others are told that something is not so any more. The design is in docs/TRANSLATED-MACHINES.md.
//!
//! Each thread is a processor and has its own tables, that only it changes. Whoever wants something of another one leaves it written ([`Line`]) and takes it out of the code of the guest with a signal.
//!
//! **Only for architectures whose guests say when they change code** (ARM64, RISC-V with `FENCE.I`, that has to throw away all): a write to a page with translated code is not noticed yet.
#![allow(unsafe_code)]
use crate::engine::{Code, Engine, Key, Limits, Thread, why};
use crate::ir::{Why, inside, outside};
use crate::state::{AT_ONCE, ENTRY_BITS, Fault, PAGES, State, WAY, WRITES};
use crate::{Guest, signal};
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, Ordering, fence};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, RwLock};

/// The word of [`State::more`] with the interrupts that are high, for the translated code to look at when it unmasks them.
pub const HIGH: usize = 0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Access {
    Read,
    Write,
    Execute,
}

/// What the tables of the guest say of an address.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Page {
    pub physical: u64,
    /// The logarithm of its size. Below 12, the access is good but nothing is kept.
    pub bits: u8,
    pub read: bool,
    /// Not for ever: the first write asks again.
    pub write: bool,
}

/// A page of 4096 bytes of the memory of the machine, in this process.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Host {
    pub at: u64,
    pub write: bool,
}

/// Nobody is at that address, or whoever is there does not want it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Refused;

/// The memory of the machine and its devices, as one processor sees them.
///
/// # Safety
/// What [`Physical::page`] gives is mapped, 4096 bytes from there on, can be read (and written if it says so), and stays so until all the processors have forgotten it ([`Group::ask`]). It may change at any moment, for it is the memory of the guest.
pub unsafe trait Physical: Send + Sync {
    /// Where the page that begins at this address is, if it is memory.
    fn page(&self, physical: u64) -> Option<Host>;
    /// A device: `1 << size` bytes, up to 8.
    fn read(&self, physical: u64, size: u8) -> Result<u64, Refused>;
    fn write(&self, physical: u64, size: u8, value: u64) -> Result<(), Refused>;
    /// Another number each time that what [`Physical::page`] says changes: whoever changed it with a write sees it in its next instruction. The others are asked ([`Group::ask`]).
    fn moves(&self) -> u64 {
        0
    }
}

impl dyn Physical + '_ {
    fn place(&self, physical: u64, size: u8, write: bool) -> Result<u64, Refused> {
        let far = physical & 4095;
        if !physical.is_multiple_of(1 << size.min(3)) {
            return Err(Refused);
        }
        self.page(physical - far).filter(|h| h.write || !write).map(|h| h.at + far).ok_or(Refused)
    }

    /// For the tables of the guest: 4 or 8 bytes that are read at once.
    pub fn word(&self, physical: u64, size: u8) -> Result<u64, Refused> {
        let at = self.place(physical, size, false)?;
        // SAFETY: [`Physical`] promises that it is there, and it is aligned.
        unsafe { if size == 2 { Ok((*(at as *const AtomicU32)).load(Ordering::Acquire) as u64) } else { Ok((*(at as *const AtomicU64)).load(Ordering::Acquire)) } }
    }

    /// Changes one of them if it is still `old`. Whether it was.
    pub fn change(&self, physical: u64, size: u8, old: u64, new: u64) -> Result<bool, Refused> {
        let at = self.place(physical, size, true)?;
        // SAFETY: as above.
        unsafe {
            Ok(if size == 2 {
                (*(at as *const AtomicU32)).compare_exchange(old as u32, new as u32, Ordering::SeqCst, Ordering::SeqCst).is_ok()
            } else {
                (*(at as *const AtomicU64)).compare_exchange(old, new, Ordering::SeqCst, Ordering::SeqCst).is_ok()
            })
        }
    }
}

/// Why the processor goes to its handlers.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Event {
    /// The one that was noted in the state.
    Exception,
    Interrupt(u32),
}

/// What to do after an instruction that the code left.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum After {
    Go,
    /// Until some interrupt is high, masked or not.
    Sleep,
    /// [`Core::run`] ends with this number.
    Out(u32),
}

/// Pages that are not what they were.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Forget {
    /// From this address, so many bytes; or all.
    pub at: Option<(u64, u64)>,
    /// Only those of this process; or of all, with those that are of everybody.
    pub process: Option<u64>,
}

pub const ALL: Forget = Forget { at: None, process: None };

/// It could not be, and the exception is noted in the state.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Noted;

/// An architecture, with what only a system sees.
pub trait Machine: Guest {
    /// The page of an address. On `Err` the exception is noted in the state. `memory` has the tables of the guest, and may refuse.
    fn walk(&self, s: &mut State, memory: &dyn Physical, address: u64, space: u8, what: Access) -> Result<Page, Noted>;
    /// Nobody took the access at this address of the guest: notes the exception. Also for what is written and read at once in a device or across two pages.
    fn refused(&self, s: &mut State, address: u64, what: Access);
    /// Leaves in the state where it goes on.
    fn enter(&self, s: &mut State, why: Event);
    /// Which one of the interrupts that are high counts now.
    fn wanted(&self, s: &State, high: u64) -> Option<u32>;
    /// All that changes what is made of the same bytes: the level and the like. It goes to [`crate::ir::Build::way`].
    fn way(&self, s: &State) -> u32;
    /// In which space, of 8, are the accesses of that way if they do not say another ([`crate::ir::Op::Space`]), and the reading of code.
    fn space(&self, way: u32) -> u8;
    /// The number of the process whose pages are used.
    fn process(&self, s: &State) -> u64;
    /// The code was left at [`State::pc`] for this, with [`State::n`].
    fn left(&self, s: &mut State, why: Why, around: &mut dyn Around) -> After;
}

/// What an instruction of the system can ask for.
pub trait Around {
    fn physical(&self) -> &dyn Physical;
    /// In this processor, now.
    fn forget(&mut self, what: Forget);
    /// In the others: they begin to do it.
    fn others_forget(&mut self, what: Forget);
    /// Until all of them have done what they were asked.
    fn wait(&mut self);
    /// What is written in these addresses of the memory of the machine is not the code that it was.
    fn forget_code(&mut self, physical: u64, len: u64);
    /// All that was translated.
    fn forget_all_code(&mut self);
    /// `1 << size` bytes, up to 8, of an address of the guest. On `Err` the exception is noted.
    fn load(&mut self, s: &mut State, address: u64, size: u8, space: u8) -> Result<u64, Noted>;
    fn store(&mut self, s: &mut State, address: u64, size: u8, space: u8, value: u64) -> Result<(), Noted>;
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Entry {
    read: u64,
    write: u64,
    add: u64,
    place: u64,
}

/// No page begins here.
const NONE: u64 = 1;
const EMPTY: Entry = Entry { read: NONE, write: NONE, add: 0, place: 0 };
const _: () = assert!(size_of::<Entry>() == 1 << ENTRY_BITS);

/// The one of the spaces that were not used yet.
static NOTHING: [Entry; PAGES] = [EMPTY; PAGES];

/// An address without its last byte, that some processors do not look at.
fn bare(at: u64) -> u64 {
    ((at << 8) as i64 >> 8) as u64
}

struct Table {
    of: Box<[Entry]>,
    /// The first and the last address of those of larger pages, that are kept in pieces.
    large: Option<(u64, u64)>,
}

impl Table {
    fn new() -> Table {
        Table { of: vec![EMPTY; PAGES].into(), large: None }
    }

    fn forget(&mut self, at: Option<(u64, u64)>) {
        let Some((from, len)) = at else {
            self.of.fill(EMPTY);
            self.large = None;
            return;
        };
        let last = from.saturating_add(len.max(1) - 1);
        let near = self.large.is_some_and(|(a, b)| from <= b && last >= a);
        if near || last - from >= (PAGES as u64) << 12 {
            for e in self.of.iter_mut() {
                let page = if e.read == NONE { e.write } else { e.read };
                let page = if page == NONE { page } else { bare(page) };
                // All of the large page of which this is a piece.
                let mask = (1u64 << (e.place & 63).max(12)) - 1;
                if page != NONE && page & !mask <= last && page | mask >= from {
                    *e = EMPTY;
                }
            }
        } else {
            for n in from >> 12..=last >> 12 {
                // One with something in its last byte is in the same place.
                let e = &mut self.of[n as usize & (PAGES - 1)];
                if [e.read, e.write].iter().any(|p| [*p, bare(*p)].contains(&(n << 12))) {
                    *e = EMPTY;
                }
            }
        }
    }
}

/// Where the code of each address is, in one way of the processor.
struct Way {
    way: u32,
    jumps: Box<[[AtomicU64; 2]]>,
    /// The last pages from which code was read: their address, their place in the memory of the machine, and here.
    pages: [[u64; 3]; 64],
    /// Some bits of the number of each page that is in one of those two: the others need not be looked for.
    seen: [u64; 16],
    large: bool,
}

impl Way {
    fn clear(&mut self, shift: u8) {
        for (i, [tag, _]) in self.jumps.iter().enumerate() {
            tag.store(nobody(i, shift), Ordering::Relaxed);
        }
        self.pages = [[NONE, 0, 0]; 64];
        self.seen = [0; 16];
        self.large = false;
    }
}

/// An address that is never looked for in this place.
fn nobody(i: usize, shift: u8) -> u64 {
    ((i as u64 + 1) & (WAY as u64 - 1)) << shift
}

fn index(pc: u64, shift: u8) -> usize {
    (pc >> shift) as usize & (WAY - 1)
}

/// The pages of one of the last processes.
struct Context {
    process: u64,
    tables: [Option<Table>; 8],
    ways: Vec<Way>,
    used: u64,
}

const CONTEXTS: usize = 8;
const WAYS_EACH: usize = 4;

/// From another thread, with the lock of the engine: the code of this address is not where it was.
///
/// # Safety
/// `s` is a state that has begun and has not ended.
pub(crate) unsafe fn forget_jump(s: *const State, pc: u64, shift: u8) {
    // SAFETY: the tables are of that thread, that only changes which ones there are with the same lock; their words are atomic.
    unsafe {
        for t in (*s).all_ways {
            if t != 0 {
                let i = index(pc, shift);
                let _ = (*(t as *const [AtomicU64; 2]).add(i))[0].compare_exchange(pc, nobody(i, shift), Ordering::SeqCst, Ordering::Relaxed);
            }
        }
    }
}

/// The same for all of them.
///
/// # Safety
/// As [`forget_jump`].
pub(crate) unsafe fn forget_jumps(s: *const State, shift: u8) {
    // SAFETY: as above.
    unsafe {
        for t in (*s).all_ways {
            if t != 0 {
                for i in 0..WAY {
                    (*(t as *const [AtomicU64; 2]).add(i))[0].store(nobody(i, shift), Ordering::SeqCst);
                }
            }
        }
    }
}

#[derive(Default)]
struct Asked {
    /// The state, while it runs.
    state: usize,
    id: i32,
    what: Vec<Forget>,
}

/// What others can do to a processor, from any thread and at any moment.
#[derive(Default)]
pub struct Line {
    high: AtomicU64,
    asked: Mutex<Asked>,
    /// How many times it was asked for something, and how many of them are done.
    asks: AtomicU64,
    done: AtomicU64,
    wakes: Condvar,
    stop: AtomicBool,
}

impl Line {
    fn asked(&self) -> MutexGuard<'_, Asked> {
        self.asked.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Takes it out of the code of the guest, if it is in it. Whoever goes in says so first and looks at `pending` after.
    fn poke(&self, a: &Asked) {
        if a.state == 0 {
            return;
        }
        // SAFETY: it is there until `Core::run` takes it away from here, with this same lock.
        unsafe {
            let s = a.state as *const State;
            AtomicU32::from_ptr((&raw const (*s).pending).cast_mut()).store(1, Ordering::SeqCst);
            if (*s).inside.load(Ordering::SeqCst) != 0 {
                kick(a.id);
            }
        }
    }

    /// One of its interrupts changes. It may be called with the lock of a device held.
    pub fn set(&self, n: u32, high: bool) {
        let bit = 1u64.checked_shl(n).unwrap_or(0);
        let before = if high { self.high.fetch_or(bit, Ordering::SeqCst) } else { self.high.fetch_and(!bit, Ordering::SeqCst) };
        if (before & bit != 0) == high {
            return;
        }
        let a = self.asked();
        if a.state != 0 {
            // SAFETY: as in `poke`.
            unsafe { AtomicU64::from_ptr((&raw const (*(a.state as *const State)).more[HIGH]).cast_mut()).store(self.high.load(Ordering::SeqCst), Ordering::SeqCst) };
        }
        if high {
            self.poke(&a);
            self.wakes.notify_all();
        }
    }

    pub fn high(&self) -> u64 {
        self.high.load(Ordering::SeqCst)
    }

    /// [`Core::run`] ends as soon as an instruction is whole.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        let a = self.asked();
        self.poke(&a);
        self.wakes.notify_all();
    }

    fn ask(&self, what: Forget) {
        let mut a = self.asked();
        a.what.push(what);
        self.asks.fetch_add(1, Ordering::SeqCst);
        self.poke(&a);
    }

    fn waits(&self) -> bool {
        self.asks.load(Ordering::SeqCst) != self.done.load(Ordering::SeqCst)
    }

    /// Whether what it was asked up to `n` cannot be noticed any more: it is done, or it will be before it goes in.
    fn has_done(&self, n: u64) -> bool {
        if self.done.load(Ordering::SeqCst) >= n {
            return true;
        }
        let a = self.asked();
        // SAFETY: as in `poke`.
        a.state == 0 || unsafe { (*(a.state as *const State)).inside.load(Ordering::SeqCst) == 0 }
    }
}

/// The processors of a machine.
#[derive(Default)]
pub struct Group {
    lines: RwLock<Vec<Arc<Line>>>,
}

impl Group {
    fn each(&self, mut f: impl FnMut(&Arc<Line>)) {
        self.lines.read().unwrap_or_else(|e| e.into_inner()).iter().for_each(&mut f);
    }

    /// They begin to forget all that they had of their pages. It waits for nobody, so it may be called from any place. For whoever takes memory away, that keeps it until this is done.
    pub fn ask(&self) -> Forgets {
        let mut n = Vec::new();
        self.each(|l| {
            l.ask(ALL);
            // Also those that sleep: it is not enough that they do it before they go on.
            l.wakes.notify_all();
            n.push((l.clone(), l.asks.load(Ordering::SeqCst)));
        });
        Forgets(n)
    }

    /// The same from a thread that is not a processor: when it comes back it is done.
    pub fn forget(&self) {
        let asked = self.ask();
        while !asked.done() {
            std::thread::sleep(std::time::Duration::from_micros(20));
        }
    }
}

/// What all of them were asked at one moment.
pub struct Forgets(Vec<(Arc<Line>, u64)>);

impl Forgets {
    /// None of them has any more, in its tables or in its hands, where a page of then was.
    pub fn done(&self) -> bool {
        self.0.iter().all(|(l, n)| l.done.load(Ordering::SeqCst) >= *n || l.asked().state == 0)
    }
}

struct Nobody;
impl Code for Nobody {
    fn bytes(&self, _: u64, _: &mut [u8; 16]) -> usize {
        0
    }
    fn watch(&self, _: u64) {}
}

/// A page of the guest, as it was when it was going to be translated.
struct Whole {
    of: [u8; 4096],
}

impl Code for Whole {
    fn bytes(&self, pc: u64, to: &mut [u8; 16]) -> usize {
        let from = &self.of[(pc & 4095) as usize..];
        let n = from.len().min(16);
        to[..n].copy_from_slice(&from[..n]);
        n
    }
    fn watch(&self, _: u64) {}
}

impl<G: Machine> Engine<G> {
    /// One for a machine, that all its processors share.
    pub fn machine(guest: G, limits: Limits) -> std::io::Result<Engine<G>> {
        assert!(G::WHOLE, "it is an architecture for programs");
        let e = Engine::new(guest, Box::new(Nobody), limits)?;
        e.kicks(kick);
        Ok(e)
    }
}

struct Found {
    at: Option<u64>,
    physical: u64,
    kept: bool,
}

/// A processor.
pub struct Core<G: Machine> {
    engine: Arc<Engine<G>>,
    physical: Arc<dyn Physical>,
    group: Arc<Group>,
    line: Arc<Line>,
    contexts: Vec<Context>,
    /// Which one, and which of its ways.
    now: Option<(usize, usize)>,
    turn: u64,
    /// The last [`Physical::moves`] that it saw.
    moves: u64,
    thread: Thread,
}

// SAFETY: its state is of nobody else, and what others do with it they do through `Line`, only while `run` is running.
unsafe impl<G: Machine> Send for Core<G> {}

impl<G: Machine> Core<G> {
    pub fn new(engine: Arc<Engine<G>>, physical: Arc<dyn Physical>, group: Arc<Group>) -> std::io::Result<Core<G>> {
        let mut thread = Thread::new()?;
        let line = Arc::new(Line::default());
        group.lines.write().unwrap_or_else(|e| e.into_inner()).push(line.clone());
        let s = thread.state();
        s.slow = slow::<G> as *const () as u64;
        s.tables = [NOTHING.as_ptr() as u64; 8];
        let moves = physical.moves();
        Ok(Core { engine, physical, group, line, contexts: Vec::new(), now: None, turn: 0, moves, thread })
    }

    pub fn state(&mut self) -> &mut State {
        self.thread.state()
    }

    pub fn line(&self) -> Arc<Line> {
        self.line.clone()
    }

    /// Chooses the tables of the process and of the way in which the processor is.
    fn select(&mut self) {
        let s = self.thread.pointer();
        // SAFETY: the state is of this thread.
        let (process, way) = unsafe { (self.engine.guest.process(&*s), self.engine.guest.way(&*s)) };
        if let Some((c, w)) = self.now
            && self.contexts[c].process == process
            && self.contexts[c].ways[w].way == way
        {
            return;
        }
        self.turn += 1;
        let c = match self.contexts.iter().position(|c| c.process == process) {
            Some(c) => c,
            None if self.contexts.len() < CONTEXTS => {
                self.contexts.push(Context { process, tables: [const { None }; 8], ways: Vec::new(), used: 0 });
                self.contexts.len() - 1
            }
            None => {
                let (n, c) = self.contexts.iter_mut().enumerate().min_by_key(|(_, c)| c.used).expect("there are some");
                c.process = process;
                c.tables.iter_mut().flatten().for_each(|t| t.forget(None));
                c.ways.iter_mut().for_each(|w| w.clear(G::HOMES.shift));
                n
            }
        };
        let context = &mut self.contexts[c];
        context.used = self.turn;
        let w = match context.ways.iter().position(|w| w.way == way) {
            Some(w) => w,
            None => {
                let mut new = Way { way, jumps: (0..WAY).map(|_| [const { AtomicU64::new(0) }; 2]).collect(), pages: [[NONE, 0, 0]; 64], seen: [0; 16], large: false };
                new.clear(G::HOMES.shift);
                let n = if context.ways.len() < WAYS_EACH { context.ways.len() } else { self.turn as usize % WAYS_EACH };
                // Others look at the list of tables with this lock.
                let lock = self.engine.inner();
                // SAFETY: the state is of this thread, and the lock is that of whoever reads this word.
                unsafe { (*s).all_ways[c * WAYS_EACH + n] = new.jumps.as_ptr() as u64 };
                let old = if n < context.ways.len() {
                    Some(std::mem::replace(&mut context.ways[n], new))
                } else {
                    context.ways.push(new);
                    None
                };
                drop(lock);
                drop(old);
                n
            }
        };
        self.now = Some((c, w));
        // SAFETY: as above.
        unsafe {
            (*s).ways = context.ways[w].jumps.as_ptr() as u64;
            let s = &mut *s;
            for (to, t) in s.tables.iter_mut().zip(&context.tables) {
                *to = t.as_ref().map_or(NOTHING.as_ptr(), |t| t.of.as_ptr()) as u64;
            }
        }
    }

    /// Where an address of the guest is, and it is kept for the next time.
    fn find(&mut self, s: *mut State, address: u64, space: u8, what: Access) -> Result<Found, Noted> {
        self.select();
        let (c, _) = self.now.expect("it was just chosen");
        let (i, want) = ((address >> 12) as usize & (PAGES - 1), address & !4095);
        if let Some(t) = &self.contexts[c].tables[space as usize & 7] {
            let e = t.of[i];
            if (if what == Access::Write { e.write } else { e.read }) == want {
                return Ok(Found { at: Some(address.wrapping_add(e.add)), physical: e.place & !4095 | address & 4095, kept: true });
            }
        }
        // SAFETY: the state is of this thread.
        let page = self.engine.guest.walk(unsafe { &mut *s }, &*self.physical, address, space, what)?;
        let mask = (1u64 << page.bits.min(63)) - 1;
        let physical = page.physical & !mask | address & mask;
        let place = physical & !4095;
        let Some(host) = self.physical.page(place).filter(|h| h.write || what != Access::Write) else { return Ok(Found { at: None, physical, kept: false }) };
        let kept = page.bits >= 12 && what != Access::Execute;
        if kept {
            let t = self.contexts[c].tables[space as usize & 7].get_or_insert_with(Table::new);
            t.of[i] = Entry { read: if page.read { want } else { NONE }, write: if page.write && host.write { want } else { NONE }, add: host.at.wrapping_sub(want), place: place | page.bits.min(63) as u64 };
            if page.bits > 12 {
                let (a, b) = (address & !mask, address | mask);
                let old = t.large.unwrap_or((a, b));
                t.large = Some((old.0.min(a), old.1.max(b)));
            }
            // SAFETY: as above.
            unsafe { (*s).tables[space as usize & 7] = t.of.as_ptr() as u64 };
        }
        Ok(Found { at: Some(host.at + (address & 4095)), physical, kept })
    }

    fn refused(&self, s: *mut State, address: u64, what: Access) {
        // SAFETY: the state is of this thread.
        self.engine.guest.refused(unsafe { &mut *s }, address, what);
    }

    /// Reads or writes `n` bytes, up to 16, that are in one page.
    fn by_hand(&mut self, s: *mut State, f: &Found, address: u64, bytes: &mut [u8], write: bool) -> Result<(), Noted> {
        if let Some(at) = f.at {
            // SAFETY: [`Physical`] promises that the page is there, and that it can be written if it says so. Those that are a whole of 1, 2, 4 or 8 aligned bytes go at once.
            unsafe {
                match (bytes.len(), at % bytes.len().max(1) as u64) {
                    (8, 0) if write => (at as *mut u64).write_volatile(u64::from_le_bytes(bytes.try_into().expect("they are 8"))),
                    (8, 0) => bytes.copy_from_slice(&(at as *const u64).read_volatile().to_le_bytes()),
                    (4, 0) if write => (at as *mut u32).write_volatile(u32::from_le_bytes(bytes.try_into().expect("they are 4"))),
                    (4, 0) => bytes.copy_from_slice(&(at as *const u32).read_volatile().to_le_bytes()),
                    (2, 0) if write => (at as *mut u16).write_volatile(u16::from_le_bytes(bytes.try_into().expect("they are 2"))),
                    (2, 0) => bytes.copy_from_slice(&(at as *const u16).read_volatile().to_le_bytes()),
                    _ if write => bytes.iter().enumerate().for_each(|(i, b)| (at as *mut u8).add(i).write_volatile(*b)),
                    _ => bytes.iter_mut().enumerate().for_each(|(i, b)| *b = (at as *const u8).add(i).read_volatile()),
                }
            }
            return Ok(());
        }
        // A device. What is not aligned goes in the largest pieces that are.
        let mut k = 0;
        while k < bytes.len() {
            let physical = f.physical + k as u64;
            let size = physical.trailing_zeros().min((bytes.len() - k).ilog2()).min(3) as u8;
            let n = 1usize << size;
            let mut word = [0u8; 8];
            let did = if write {
                word[..n].copy_from_slice(&bytes[k..k + n]);
                self.physical.write(physical, size, u64::from_le_bytes(word))
            } else {
                self.physical.read(physical, size).map(|v| bytes[k..k + n].copy_from_slice(&v.to_le_bytes()[..n]))
            };
            if did.is_err() {
                self.refused(s, address + k as u64, if write { Access::Write } else { Access::Read });
                return Err(Noted);
            }
            k += n;
        }
        // It may have moved memory: a flash that says now what it is.
        let moves = self.physical.moves();
        if moves != self.moves {
            self.moves = moves;
            self.forget_here(ALL);
        }
        Ok(())
    }

    /// The access that the code could not do. Whether it is done, or its page is known now and it has to be tried again.
    fn access(&mut self, s: *mut State) -> Result<bool, Noted> {
        // SAFETY: the state is of this thread, that is not in the code.
        let (address, access, mut bounce) = unsafe { ((*s).address, (*s).access, (*s).bounce) };
        let (n, space) = (1usize << (access & 7).min(4), (access >> 8 & 7) as u8);
        let write = access & WRITES != 0;
        let what = if write { Access::Write } else { Access::Read };
        let first = n.min(4096 - (address & 4095) as usize);
        let a = self.find(s, address, space, what)?;
        if first == n && a.at.is_some() && a.kept {
            return Ok(false);
        }
        // Both pages are looked for before anything is done.
        let b = if first < n { Some(self.find(s, address.wrapping_add(first as u64), space, what)?) } else { None };
        if access & AT_ONCE != 0 {
            self.refused(s, address, what);
            return Err(Noted);
        }
        let mut bytes = [0u8; 16];
        bytes[..8].copy_from_slice(&bounce[0].to_le_bytes());
        bytes[8..].copy_from_slice(&bounce[1].to_le_bytes());
        let (one, two) = bytes[..n].split_at_mut(first);
        self.by_hand(s, &a, address, one, write)?;
        if let Some(b) = b {
            self.by_hand(s, &b, address.wrapping_add(first as u64), two, write)?;
        }
        if !write {
            bounce = [u64::from_le_bytes(bytes[..8].try_into().expect("they are 8")), u64::from_le_bytes(bytes[8..].try_into().expect("they are 8"))];
            // SAFETY: as above.
            unsafe { (*s).bounce = bounce };
        }
        Ok(true)
    }

    fn serve(&mut self) {
        let (what, n) = {
            let mut a = self.line.asked();
            (std::mem::take(&mut a.what), self.line.asks.load(Ordering::SeqCst))
        };
        for f in what {
            self.forget_here(f);
        }
        self.line.done.store(n, Ordering::SeqCst);
    }

    fn forget_here(&mut self, f: Forget) {
        for c in &mut self.contexts {
            if f.process.is_some_and(|p| p != c.process) {
                continue;
            }
            c.tables.iter_mut().flatten().for_each(|t| t.forget(f.at));
            for w in &mut c.ways {
                match f.at {
                    Some((from, len)) if !w.large && len <= 64 << 12 => {
                        let last = from.saturating_add(len.max(1) - 1);
                        for n in from >> 12..=last >> 12 {
                            let (word, bit) = (n as usize >> 6 & 15, 1u64 << (n & 63));
                            if w.seen[word] & bit == 0 {
                                continue;
                            }
                            let p = &mut w.pages[n as usize & 63];
                            if p[0] == n << 12 {
                                *p = [NONE, 0, 0];
                            }
                            let shift = G::HOMES.shift;
                            for k in 0..WAY.min(4096 >> shift) {
                                let i = index((n << 12) + ((k as u64) << shift), shift);
                                let tag = &w.jumps[i][0];
                                if tag.load(Ordering::Relaxed) >> 12 == n {
                                    tag.store(nobody(i, shift), Ordering::Relaxed);
                                }
                            }
                        }
                    }
                    _ => w.clear(G::HOMES.shift),
                }
            }
        }
    }

    /// Where the code of the state's `pc` is, translated if it was not. On `Err` the exception is noted.
    fn code(&mut self, s: *mut State, pc: u64, jumped: bool) -> Result<u64, Noted> {
        self.select();
        let (c, w) = self.now.expect("it was just chosen");
        let shift = G::HOMES.shift;
        let [tag, host] = &self.contexts[c].ways[w].jumps[index(pc, shift)];
        if tag.load(Ordering::SeqCst) == pc {
            return Ok(host.load(Ordering::SeqCst));
        }
        let way = self.contexts[c].ways[w].way;
        let space = self.engine.guest.space(way);
        // Only what is written here says a part of an instruction: if it is the guest, there is nothing there.
        let at = if jumped { pc } else { outside(pc) };
        let n = (at >> 12) as usize & 63;
        let [page, mut place, mut here] = self.contexts[c].ways[w].pages[n];
        if page != at & !4095 {
            // SAFETY: the state is of this thread.
            let p = self.engine.guest.walk(unsafe { &mut *s }, &*self.physical, at, space, Access::Execute)?;
            let mask = (1u64 << p.bits.min(63)) - 1;
            place = (p.physical & !mask | at & mask) & !4095;
            let Some(h) = self.physical.page(place).filter(|_| p.bits >= 12 && !(jumped && inside(pc))) else {
                self.refused(s, at, Access::Execute);
                return Err(Noted);
            };
            here = h.at;
            let to = &mut self.contexts[c].ways[w];
            to.pages[n] = [at & !4095, place, here];
            to.seen[(at >> 18) as usize & 15] |= 1 << (at >> 12 & 63);
            to.large |= p.bits > 12;
        }
        let key = Key { pc, page: place >> 12, way };
        let engine = &self.engine;
        let mut inner = engine.inner();
        let mut bytes = Whole { of: [0; 4096] };
        // SAFETY: [`Physical`] promises that the page is there. That the guest changes it meanwhile is its own affair: it has to say so after.
        unsafe { std::ptr::copy_nonoverlapping(here as *const u8, bytes.of.as_mut_ptr(), 4096) };
        let to = engine.find(&mut inner, key, &bytes, space);
        // With the lock, so that what is thrown away is not learnt after.
        let [tag, host] = &self.contexts[c].ways[w].jumps[index(pc, shift)];
        host.store(to, Ordering::SeqCst);
        tag.store(pc, Ordering::SeqCst);
        Ok(to)
    }

    /// Runs until something that is not a jump. What comes back is an interrupt that counts, or why the code was left.
    ///
    /// # Safety
    /// `c` is of this thread, and its state has begun.
    unsafe fn go(c: *mut Core<G>) -> Result<Why, u32> {
        // SAFETY: what whoever calls says. While the code of the guest runs there is no reference to what `slow` uses.
        unsafe {
            let engine = Arc::as_ptr(&(*c).engine);
            let s = (*c).thread.pointer();
            (*engine).go_in(s);
            AtomicU32::from_ptr(&raw mut (*s).pending).store(0, Ordering::SeqCst);
            fence(Ordering::SeqCst);
            if (*c).line.waits() {
                (*c).serve();
            }
            let r = match (*engine).guest.wanted(&*s, (*c).line.high()) {
                Some(n) => Err(n),
                None => Ok(Self::turn(c, &*engine, s)),
            };
            (*engine).go_out(s);
            r
        }
    }

    unsafe fn turn(c: *mut Core<G>, engine: &Engine<G>, s: *mut State) -> Why {
        let enter = engine.enter();
        let mut jumped = false;
        // SAFETY: as in `go`.
        let line = unsafe { (*c).line.clone() };
        // SAFETY: as in `go`.
        unsafe {
            loop {
                if engine.closed() || engine.full() || line.stop.load(Ordering::SeqCst) {
                    return Why::Signal;
                }
                let Ok(host) = (*c).code(s, (*s).pc, jumped) else { return Why::Fault };
                enter(s, host);
                jumped = false;
                match why((*s).why) {
                    Why::Link => {
                        let mut inner = engine.inner();
                        (*s).pc = engine.link(&mut inner, (*s).link).pc;
                    }
                    Why::Go => jumped = true,
                    Why::Exact => {
                        let mut code = [0; 4];
                        let pc = (*s).pc;
                        let there = (*c).find(s, outside(pc), engine.guest.space(engine.guest.way(&*s)), Access::Execute);
                        let Ok(f) = there else { return Why::Fault };
                        if (*c).by_hand(s, &f, pc, &mut code, false).is_err() {
                            return Why::Fault;
                        }
                        if engine.guest.exact(&mut *s, &code) {
                            engine.stale();
                        }
                    }
                    other => return other,
                }
            }
        }
    }

    /// Runs the processor in this thread, until something says [`After::Out`] (its number), or [`Line::stop`] (nothing).
    pub fn run(&mut self) -> Option<u32> {
        let stack = Stack::new();
        let engine = self.engine.clone();
        let line = self.line.clone();
        let s = self.thread.pointer();
        // SAFETY: it only gives a number.
        let id = unsafe { libc::syscall(libc::SYS_gettid) } as i32;
        engine.begins(s);
        let c: *mut Core<G> = self;
        // SAFETY: the state is of this thread, and `c` is good until the end of this function.
        unsafe {
            (*s).core = c.cast();
            {
                let mut a = (*c).line.asked();
                (a.state, a.id) = (s as usize, id);
                (*s).more[HIGH] = (*c).line.high();
            }
            HERE.set((s, Arc::as_ptr(&engine).cast(), signalled::<G>));
            let r = loop {
                if line.stop.swap(false, Ordering::SeqCst) {
                    break None;
                }
                if engine.full() {
                    engine.alone(kick, || {
                        if engine.full() {
                            engine.forget()
                        }
                    });
                }
                let after = match Self::go(c) {
                    Err(n) => {
                        engine.guest.enter(&mut *s, Event::Interrupt(n));
                        After::Go
                    }
                    Ok(Why::Fault) => {
                        engine.guest.enter(&mut *s, Event::Exception);
                        After::Go
                    }
                    Ok(Why::Signal) => After::Go,
                    Ok(why) => engine.guest.left(&mut *s, why, &mut *c),
                };
                match after {
                    After::Go => {}
                    After::Out(n) => break Some(n),
                    After::Sleep => {
                        let l = &(*c).line;
                        let mut a = l.asked();
                        while l.high() == 0 && !l.waits() && !l.stop.load(Ordering::SeqCst) {
                            a = l.wakes.wait(a).unwrap_or_else(|e| e.into_inner());
                        }
                    }
                }
            };
            HERE.set((std::ptr::null_mut(), std::ptr::null(), nobody_here));
            (*c).line.asked().state = 0;
            engine.ends(&(*c).thread);
            drop(stack);
            r
        }
    }
}

impl<G: Machine> Around for Core<G> {
    fn physical(&self) -> &dyn Physical {
        &*self.physical
    }

    fn forget(&mut self, what: Forget) {
        self.forget_here(what);
    }

    fn others_forget(&mut self, what: Forget) {
        self.group.each(|l| {
            if !Arc::ptr_eq(l, &self.line) {
                l.ask(what);
            }
        });
    }

    fn wait(&mut self) {
        let mut n = Vec::new();
        self.group.each(|l| {
            if !Arc::ptr_eq(l, &self.line) && l.waits() {
                n.push((l.clone(), l.asks.load(Ordering::SeqCst)));
            }
        });
        // This one is not in the code of the guest, so nobody waits for it.
        for (l, n) in n {
            let mut tries = 0;
            while !l.has_done(n) {
                tries += 1;
                if tries < 100 { std::thread::yield_now() } else { std::thread::sleep(std::time::Duration::from_micros(20)) }
            }
        }
    }

    fn forget_code(&mut self, physical: u64, len: u64) {
        self.engine.changed(physical, len);
    }

    fn forget_all_code(&mut self) {
        self.engine.stale();
    }

    fn load(&mut self, s: &mut State, address: u64, size: u8, space: u8) -> Result<u64, Noted> {
        let mut bytes = [0; 8];
        self.some(s, address, &mut bytes[..1 << size.min(3)], space, false)?;
        Ok(u64::from_le_bytes(bytes))
    }

    fn store(&mut self, s: &mut State, address: u64, size: u8, space: u8, value: u64) -> Result<(), Noted> {
        self.some(s, address, &mut value.to_le_bytes()[..1 << size.min(3)], space, true)
    }
}

impl<G: Machine> Core<G> {
    fn some(&mut self, s: *mut State, address: u64, bytes: &mut [u8], space: u8, write: bool) -> Result<(), Noted> {
        let what = if write { Access::Write } else { Access::Read };
        let first = bytes.len().min(4096 - (address & 4095) as usize);
        let a = self.find(s, address, space, what)?;
        let (one, two) = bytes.split_at_mut(first);
        let next = address.wrapping_add(first as u64);
        let b = if two.is_empty() { None } else { Some(self.find(s, next, space, what)?) };
        self.by_hand(s, &a, address, one, write)?;
        b.map_or(Ok(()), |b| self.by_hand(s, &b, next, two, write))
    }
}

impl<G: Machine> Drop for Core<G> {
    fn drop(&mut self) {
        self.group.lines.write().unwrap_or_else(|e| e.into_inner()).retain(|l| !Arc::ptr_eq(l, &self.line));
    }
}

/// From the code of the guest, by way of its stub: 0 to try again, 1 if it is done, 2 to come out.
unsafe extern "C" fn slow<G: Machine>(s: *mut State, back: u64) -> u32 {
    // SAFETY: `run` put there the processor, and has no reference to it while the code runs.
    unsafe {
        let c = (*s).core.cast::<Core<G>>();
        match (*c).access(s) {
            Ok(done) => done as u32,
            Err(Noted) => {
                let e = &*Arc::as_ptr(&(*c).engine);
                let at = e.within(back).and_then(|at| e.place(at)).expect("it was called from the code of the guest");
                (*s).fault = Fault { signal: 0, code: 0, address: (*s).address, write: (*s).access & WRITES != 0 };
                (*s).pc = at.pc;
                (*s).why = Why::Fault as u32;
                2
            }
        }
    }
}

// -------------------------------------------------------------------- signals

type Handler = unsafe fn(*const (), i32, *mut libc::siginfo_t, *mut libc::c_void, *mut State) -> bool;

thread_local! {
    /// The state of the processor that runs in this thread, and its engine.
    static HERE: Cell<(*mut State, *const (), Handler)> = const { Cell::new((std::ptr::null_mut(), std::ptr::null(), nobody_here as Handler)) };
}

/// The signal that takes a processor out, or 0 if [`signals`] was not called.
static KICK: AtomicI32 = AtomicI32::new(0);

unsafe fn nobody_here(_: *const (), n: i32, _: *mut libc::siginfo_t, _: *mut libc::c_void, _: *mut State) -> bool {
    n == KICK.load(Ordering::Relaxed)
}

unsafe fn signalled<G: Machine>(e: *const (), n: i32, info: *mut libc::siginfo_t, uc: *mut libc::c_void, s: *mut State) -> bool {
    // SAFETY: `run` put there its own engine, and is still running.
    unsafe {
        let e = &*e.cast::<Engine<G>>();
        if n == KICK.load(Ordering::Relaxed) {
            signal::came(e, uc, s);
            true
        } else {
            signal::fault(e, n, info, uc, s) == signal::Seen::Done
        }
    }
}

extern "C" fn handler(n: i32, info: *mut libc::siginfo_t, uc: *mut libc::c_void) {
    let (s, e, f) = HERE.get();
    // SAFETY: what the kernel gives, in the thread of that state.
    unsafe {
        if !f(e, n, info, uc, s) {
            // It is a fault of ours: it comes again, and there the program ends as it would.
            libc::signal(n, libc::SIG_DFL);
        }
    }
}

/// Takes the signals of the program that this needs: the four of the processor, and `kick`, that nobody else may use. Once, before any [`Core::run`].
pub fn signals(kick: i32) -> std::io::Result<()> {
    KICK.store(kick, Ordering::SeqCst);
    for n in [libc::SIGSEGV, libc::SIGILL, libc::SIGFPE, libc::SIGTRAP, kick] {
        // SAFETY: a structure of zeros with what has to be said; the handler is good for all of them.
        unsafe {
            let mut a: libc::sigaction = std::mem::zeroed();
            a.sa_sigaction = handler as *const () as usize;
            a.sa_flags = libc::SA_SIGINFO | libc::SA_ONSTACK | libc::SA_RESTART;
            libc::sigfillset(&mut a.sa_mask);
            if libc::sigaction(n, &a, std::ptr::null_mut()) != 0 {
                return Err(std::io::Error::last_os_error());
            }
        }
    }
    Ok(())
}

fn kick(id: i32) {
    // SAFETY: it only sends a signal to a thread of this process; if it is not there any more, to nobody.
    unsafe { libc::syscall(libc::SYS_tgkill, libc::getpid(), id, KICK.load(Ordering::Relaxed)) };
}

/// The stack for the handlers of this thread: the one that it has in the code of the guest is the state.
struct Stack {
    _of: Vec<u8>,
    old: libc::stack_t,
}

impl Stack {
    fn new() -> Stack {
        let mut of = vec![0u8; 128 << 10];
        let new = libc::stack_t { ss_sp: of.as_mut_ptr().cast(), ss_flags: 0, ss_size: of.len() };
        let mut old = libc::stack_t { ss_sp: std::ptr::null_mut(), ss_flags: libc::SS_DISABLE, ss_size: 0 };
        // SAFETY: the memory lives until `drop`, that puts back what there was.
        let r = unsafe { libc::sigaltstack(&new, &mut old) };
        assert!(r == 0, "the thread could not have a stack for its signals");
        Stack { _of: of, old }
    }
}

impl Drop for Stack {
    fn drop(&mut self) {
        // SAFETY: what there was before.
        unsafe { libc::sigaltstack(&self.old, std::ptr::null_mut()) };
    }
}
