// Own
//! Finds the regions, has them written, joins them, and goes in and out of them.
#![allow(unsafe_code)]
use crate::ir::{Block, Build, End, To, Why, inside, outside};
use crate::memory::{CODE, CodeMemory};
use crate::places::{Places, Small};
use crate::state::State;
use crate::x64::{Fixed, Input, Lower, Point, Stubs, stubs};
use crate::watch::{One, Seen, Watcher, weave};
use crate::{Guest, Step};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering, fence};
use std::sync::{Mutex, MutexGuard, OnceLock};

/// The memory of the guest, for whoever translates.
pub trait Code: Send + Sync {
    /// The bytes from `pc` on that can be executed, up to 16. Their pages were told to [`Code::watch`] before.
    fn bytes(&self, pc: u64, to: &mut [u8; 16]) -> usize;
    /// Something is going to be translated from this page (its address, a multiple of 4096): from now on a write to it has to be told with [`Engine::changed`] before it is done.
    fn watch(&self, page: u64);
}

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub blocks: usize,
    pub instructions: usize,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits { blocks: 24, instructions: 160 }
    }
}

/// What was done, to know what it costs.
#[derive(Clone, Copy, Default, Debug)]
pub struct Counts {
    pub regions: u64,
    pub instructions: u64,
    pub bytes: u64,
    pub time: std::time::Duration,
    /// How many times the code of the guest was left for a jump that was not known.
    pub jumps: u64,
}

struct Link {
    to: Key,
    miss: u64,
}

/// Which code something is: its address and, in a machine, the page where it is in its memory and the way in which the processor was.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) struct Key {
    pub pc: u64,
    pub page: u64,
    pub way: u32,
}

impl Key {
    fn of(pc: u64) -> Key {
        Key { pc, page: 0, way: 0 }
    }
}

pub(crate) struct Inner {
    known: HashMap<Key, u64>,
    links: Vec<Link>,
    /// Who jumps to an address.
    to: HashMap<Key, Vec<u32>>,
    /// Which code each region of [`Engine::places`] is.
    keys: Vec<Key>,
    /// Those of [`Engine::run_apart`], by all that they were made of: they are never old.
    apart: HashMap<(u64, [u8; 16]), u64>,
    pages: HashMap<u64, Vec<u32>>,
    /// Where the next one goes, and where the first one went.
    next: usize,
    first: usize,
    /// Those of the threads that there are, with the number that each one has for the kernel.
    states: Vec<(usize, i32)>,
    lower: Lower,
    build: Build,
    counts: Counts,
}

pub struct Engine<G: Guest> {
    pub(crate) guest: G,
    code: Box<dyn Code>,
    memory: CodeMemory,
    pub(crate) stubs: Stubs,
    /// From here on is what is translated. Before it, only the stubs.
    translated: u32,
    inner: Mutex<Inner>,
    places: Places,
    quick: Quick,
    /// Those that were found there.
    found: AtomicU64,
    limits: Limits,
    bmi: bool,
    watcher: OnceLock<Box<dyn Watcher>>,
    gate: Gate,
    pub(crate) kick: OnceLock<fn(i32)>,
    halts: Mutex<Halts>,
}

/// Where a debugger wants to stop.
#[derive(Default)]
struct Halts {
    at: HashSet<u64>,
    /// Only the instruction of this address is to be done.
    step: Option<u64>,
}

/// What [`Inner::known`] says of the last ones, for whoever does not have the lock: with many threads that begin, each one asks for hundreds.
struct Quick {
    of: Box<[[AtomicU64; 2]]>,
}

impl Quick {
    fn new() -> Quick {
        Quick { of: (0..1 << 14).map(|_| [const { AtomicU64::new(0) }; 2]).collect() }
    }

    fn place(&self, pc: u64, shift: u8) -> &[AtomicU64; 2] {
        &self.of[(pc >> shift) as usize & (self.of.len() - 1)]
    }

    /// The address is kept turned, so that 0 is nobody's.
    fn get(&self, pc: u64, shift: u8) -> Option<u64> {
        let [whose, host] = self.place(pc, shift);
        if whose.load(Ordering::SeqCst) != !pc {
            return None;
        }
        let h = host.load(Ordering::SeqCst);
        (whose.load(Ordering::SeqCst) == !pc && h != 0).then_some(h)
    }

    /// With the lock of [`Inner`], as the next ones.
    fn put(&self, pc: u64, shift: u8, to: u64) {
        let [whose, host] = self.place(pc, shift);
        whose.store(0, Ordering::SeqCst);
        host.store(to, Ordering::SeqCst);
        whose.store(!pc, Ordering::SeqCst);
    }

    fn forget(&self, pc: u64, shift: u8) {
        let [whose, host] = self.place(pc, shift);
        if whose.load(Ordering::SeqCst) == !pc {
            whose.store(0, Ordering::SeqCst);
            host.store(0, Ordering::SeqCst);
        }
    }

    fn forget_all(&self) {
        for [whose, host] in &self.of {
            whose.store(0, Ordering::SeqCst);
            host.store(0, Ordering::SeqCst);
        }
    }
}

/// How all the threads are taken out of the code of the guest, for what cannot be done with somebody in it.
#[derive(Default)]
struct Gate {
    inside: AtomicU32,
    closed: AtomicBool,
    alone: Mutex<()>,
    /// Nobody goes in any more.
    shut: AtomicBool,
    /// There is little room left for more code.
    full: AtomicBool,
    /// The only state that may go in, or 0.
    only: AtomicUsize,
}

/// What [`crate::signal::fault`] adds to what was not copied.
pub(crate) const REFUSED: usize = 1 << 63;

/// Where a place of the code is in the guest.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Place {
    pub pc: u64,
    pub flags: crate::x64::Flags,
    pub whole: bool,
}

/// The state of one processor, with the stack of the functions of ours below it.
pub struct Thread {
    base: *mut u8,
    len: usize,
    state: *mut State,
}

// SAFETY: it is memory of its own, that goes with whoever has it.
unsafe impl Send for Thread {}

const STACK: usize = 512 << 10;

impl Thread {
    pub fn new() -> std::io::Result<Thread> {
        let len = (STACK + size_of::<State>() + 8191) & !4095;
        // SAFETY: a new place; its first page is taken away, so that a stack that grows too much fails.
        unsafe {
            let base = libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_NORESERVE, -1, 0);
            if base == libc::MAP_FAILED {
                return Err(std::io::Error::last_os_error());
            }
            libc::mprotect(base, 4096, libc::PROT_NONE);
            let state = base.cast::<u8>().add(STACK).cast::<State>();
            // All zeros is a state; what is not 0 is given here.
            (*state).least = 0x8000_0000;
            (*state).flags = 0x200;
            (*state).round = 0x1f80;
            (*state).tags[0] = 1;
            Ok(Thread { base: base.cast(), len, state })
        }
    }

    pub fn state(&mut self) -> &mut State {
        // SAFETY: it is mapped and of this type, and nobody else has it while `self` is lent.
        unsafe { &mut *self.state }
    }

    pub fn pointer(&self) -> *mut State {
        self.state
    }

    /// The same registers in another one: what a new thread of the guest begins with.
    pub fn copy_from(&mut self, other: &State) {
        let s = self.state();
        s.regs = other.regs;
        s.vecs = other.vecs;
        s.flags = other.flags;
        s.round = other.round;
        s.pc = other.pc;
    }
}

impl Drop for Thread {
    fn drop(&mut self) {
        // SAFETY: what `new` mapped.
        unsafe { libc::munmap(self.base.cast(), self.len) };
    }
}

impl<G: Guest> Engine<G> {
    pub fn new(guest: G, code: Box<dyn Code>, limits: Limits) -> std::io::Result<Engine<G>> {
        assert!(std::is_x86_feature_detected!("sse4.2") && std::is_x86_feature_detected!("popcnt"), "this processor is too old: SSE4.2 and POPCNT are needed");
        let memory = CodeMemory::new()?;
        let mut a = crate::x64::asm::Asm::default();
        let stubs = stubs(&mut a, G::HOMES);
        memory.write(0, &a.buf)?;
        for (word, at) in [(Fixed::Helper, stubs.helper), (Fixed::LeaveLink, stubs.leave_link), (Fixed::LeaveGo, stubs.leave_go), (Fixed::Leave, stubs.leave), (Fixed::Slow, stubs.slow)] {
            memory.set_word(word as usize, memory.base() + at as u64);
        }
        let bmi = std::is_x86_feature_detected!("bmi1") && std::is_x86_feature_detected!("bmi2") && std::is_x86_feature_detected!("lzcnt");
        let inner = Inner {
            known: HashMap::new(),
            links: Vec::new(),
            to: HashMap::new(),
            keys: Vec::new(),
            apart: HashMap::new(),
            pages: HashMap::new(),
            next: (a.buf.len() + 63) & !63,
            first: (a.buf.len() + 63) & !63,
            states: Vec::new(),
            lower: Lower::new(G::HOMES, G::WHOLE),
            build: Build::default(),
            counts: Counts::default(),
        };
        Ok(Engine { guest, code, memory, stubs, translated: inner.first as u32, inner: Mutex::new(inner), places: Places::default(), quick: Quick::new(), found: AtomicU64::new(0), limits, bmi, watcher: OnceLock::new(), gate: Gate::default(), kick: OnceLock::new(), halts: Mutex::default() })
    }

    pub(crate) fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn guest(&self) -> &G {
        &self.guest
    }

    pub fn counts(&self) -> Counts {
        let mut c = self.inner().counts;
        c.jumps += self.found.load(Ordering::Relaxed);
        c
    }

    /// The descriptor of the file with the code, that nobody else may close.
    pub fn descriptor(&self) -> i32 {
        self.memory.descriptor()
    }

    /// What of our memory is of the generated code.
    pub fn kept(&self) -> std::ops::Range<u64> {
        self.memory.whole()
    }

    pub(crate) fn stub(&self, at: u32) -> u64 {
        self.memory.base() + at as u64
    }

    /// Whether this address is of the code that is written, and which one.
    pub(crate) fn within(&self, ip: u64) -> Option<u32> {
        self.memory.has(ip).then(|| (ip - self.memory.base()) as u32)
    }

    /// From now on each block is told to it before it is written. Only once, and before anything is run.
    pub fn watch(&self, w: Box<dyn Watcher>) {
        assert!(self.watcher.set(w).is_ok(), "there is somebody looking already");
    }

    /// How a thread is made to come out of the code of the guest, as in [`Engine::alone`]: with it, nobody goes round and round in something that was thrown away.
    pub fn kicks(&self, how: fn(i32)) {
        assert!(self.kick.set(how).is_ok(), "it is known already");
    }

    /// The thread that calls begins, and has to be told of what changes.
    pub fn begins(&self, t: *mut State) {
        // SAFETY: it only gives a number.
        let id = unsafe { libc::syscall(libc::SYS_gettid) } as i32;
        self.inner().states.push((t as usize, id));
    }

    /// The states of the threads that there are, with the number that each one has for the kernel.
    pub fn states(&self) -> Vec<(usize, i32)> {
        self.inner().states.clone()
    }

    /// Where to come out ([`Why::Break`]); with `step`, that only the instruction of that address is done ([`Why::Step`]); and the only state that may run, or 0. Only from [`Engine::alone`].
    pub fn halt(&self, at: &HashSet<u64>, step: Option<u64>, only: usize) {
        *self.halts.lock().unwrap_or_else(|e| e.into_inner()) = Halts { at: at.clone(), step };
        self.gate.only.store(only, Ordering::SeqCst);
        self.forget();
    }

    pub(crate) fn go_in(&self, s: *mut State) {
        let g = &self.gate;
        let shut = || g.closed.load(Ordering::SeqCst) || ![0, s as usize].contains(&g.only.load(Ordering::SeqCst));
        loop {
            // SAFETY: the state is of this thread, and the others only read this word.
            unsafe { (*s).inside.store(1, Ordering::SeqCst) };
            g.inside.fetch_add(1, Ordering::SeqCst);
            if !shut() {
                return;
            }
            self.go_out(s);
            while shut() {
                std::thread::sleep(std::time::Duration::from_micros(50));
            }
        }
    }

    pub(crate) fn go_out(&self, s: *mut State) {
        // SAFETY: as in `go_in`.
        unsafe { (*s).inside.store(0, Ordering::SeqCst) };
        self.gate.inside.fetch_sub(1, Ordering::SeqCst);
    }

    /// Does something while no thread is in the code of the guest. `call(n)` has to make the thread `n` come out of it, as a signal does ([`crate::signal::came`]). Whoever calls is not in [`Engine::run`].
    pub fn alone<R>(&self, call: impl Fn(i32), what: impl FnOnce() -> R) -> R {
        let g = &self.gate;
        let _one = g.alone.lock().unwrap_or_else(|e| e.into_inner());
        g.closed.store(true, Ordering::SeqCst);
        while g.inside.load(Ordering::SeqCst) != 0 {
            let inner = self.inner();
            for (s, id) in &inner.states {
                // SAFETY: the threads take themselves out before their state goes away.
                if unsafe { (*(*s as *const State)).inside.load(Ordering::SeqCst) } != 0 {
                    call(*id);
                }
            }
            drop(inner);
            std::thread::sleep(std::time::Duration::from_micros(50));
        }
        let r = what();
        g.closed.store(g.shut.load(Ordering::SeqCst), Ordering::SeqCst);
        r
    }

    /// From [`Engine::alone`]: nobody goes in after it.
    pub fn close(&self) {
        self.gate.shut.store(true, Ordering::SeqCst);
    }

    /// Throws away all that was translated. Only from [`Engine::alone`].
    pub fn forget(&self) {
        let mut inner = self.inner();
        assert!(self.gate.closed.load(Ordering::SeqCst), "somebody may be in it");
        inner.known.clear();
        self.quick.forget_all();
        inner.links.clear();
        inner.to.clear();
        inner.keys.clear();
        inner.apart.clear();
        // SAFETY: nobody is in the code, nor goes in until `alone` ends, and it is only from there.
        unsafe { self.places.clear() };
        inner.pages.clear();
        inner.next = inner.first;
        self.gate.full.store(false, Ordering::Release);
        for (s, _) in &inner.states {
            // SAFETY: as above, and none of them is running.
            unsafe { if G::WHOLE { crate::machine::forget_jumps(*s as *const State, G::HOMES.shift) } else { (*(*s as *mut State)).forget_all() } };
        }
    }

    /// What was translated is not good any more, but it does no harm to who is in it: it is thrown away soon.
    pub fn stale(&self) {
        self.gate.full.store(true, Ordering::Release);
    }

    /// Somebody wants to be alone.
    pub(crate) fn closed(&self) -> bool {
        self.gate.closed.load(Ordering::SeqCst)
    }

    /// There is little room left for more code: nothing is run until it is forgotten.
    pub fn full(&self) -> bool {
        self.gate.full.load(Ordering::Acquire)
    }

    pub fn ends(&self, t: &Thread) {
        self.inner().states.retain(|s| s.0 != t.state as usize);
    }

    /// `fork`, by whoever knows how: it says whether this is the child. Nobody translates meanwhile, and the child has its own code after.
    pub fn fork(&self, how: impl FnOnce() -> i64) -> i64 {
        let _alone = self.gate.alone.lock().unwrap_or_else(|e| e.into_inner());
        let mut inner = self.inner();
        let r = how();
        if r == 0 {
            inner.states.clear();
            self.gate.inside.store(0, Ordering::SeqCst);
            self.memory.part_ways(inner.next).expect("the child could not have its own code");
        }
        r
    }

    /// Runs from `pc` of the state until something that is not a jump. The lock of nobody is held meanwhile.
    ///
    /// # Safety
    /// The code of the guest does with the memory of this process what it wants: whoever calls has decided that it may. `s` is of this thread.
    pub unsafe fn run(&self, s: *mut State) -> Why {
        self.go_in(s);
        // SAFETY: what whoever calls says.
        let r = unsafe { self.go(s, false) };
        self.go_out(s);
        r
    }

    /// The same, but the first instruction is translated by itself, and its page is not watched for it. It is for one that writes where something was translated from: if that is its own page, it would be thrown away before it could write, again and again.
    ///
    /// # Safety
    /// As [`Engine::run`].
    pub unsafe fn run_apart(&self, s: *mut State) -> Why {
        self.go_in(s);
        // SAFETY: what whoever calls says.
        let r = unsafe { self.go(s, true) };
        self.go_out(s);
        r
    }

    unsafe fn go(&self, s: *mut State, mut apart: bool) -> Why {
        let enter = self.enter();
        // SAFETY: `s` is of this thread, and nobody has a reference to it while the code runs.
        unsafe {
            let mut pc = (*s).pc;
            loop {
                if self.gate.closed.load(Ordering::SeqCst) || self.full() {
                    (*s).pc = pc;
                    return Why::Signal;
                }
                let first = std::mem::take(&mut apart);
                let quick = self.quick.get(pc, G::HOMES.shift).filter(|_| !first).filter(|h| {
                    (*s).learn(pc, G::HOMES.shift, *h);
                    // Whoever throws it away takes it first from there and then from each thread: or it sees what was just learnt, or it is seen here.
                    fence(Ordering::SeqCst);
                    let still = self.quick.get(pc, G::HOMES.shift) == Some(*h);
                    if !still {
                        (*s).forget(pc, G::HOMES.shift);
                    }
                    still
                });
                let host = if let Some(h) = quick {
                    self.found.fetch_add(1, Ordering::Relaxed);
                    h
                } else if first {
                    self.apart(&mut self.inner(), pc)
                } else {
                    let mut inner = self.inner();
                    inner.counts.jumps += 1;
                    let host = self.find(&mut inner, Key::of(pc), &*self.code, 0);
                    // With the lock, so that what is thrown away is not learnt after.
                    (*s).learn(pc, G::HOMES.shift, host);
                    self.quick.put(pc, G::HOMES.shift, host);
                    host
                };
                (*s).pc = pc;
                enter(s, host);
                pc = match (*s).why {
                    x if x == Why::Link as u32 => {
                        let n = (*s).link;
                        let mut inner = self.inner();
                        let to = inner.links[n as usize].to;
                        self.find(&mut inner, to, &*self.code, 0);
                        to.pc
                    }
                    // Only what is written here says a part of an instruction: for the guest there is nothing there.
                    x if x == Why::Go as u32 && inside((*s).pc) => {
                        (*s).n = 0;
                        return Why::NoCode;
                    }
                    x if x == Why::Go as u32 => (*s).pc,
                    x if x == Why::Exact as u32 => {
                        let mut code = [0; 16];
                        let n = self.code.bytes((*s).pc, &mut code);
                        if self.guest.exact(&mut *s, &code[..n]) {
                            self.gate.full.store(true, Ordering::Release);
                        }
                        (*s).pc
                    }
                    x => return why(x),
                };
            }
        }
    }

    /// Something of the guest in these addresses is not what it was: what was translated from there is thrown away. Whether something was.
    pub fn changed(&self, from: u64, len: u64) -> bool {
        let mut inner = self.inner();
        let inner = &mut *inner;
        let (first, last) = (from >> 12, from.saturating_add(len.max(1) - 1) >> 12);
        let pages: Vec<u64> = if last - first < 64 { (first..=last).filter(|p| inner.pages.contains_key(p)).collect() } else { inner.pages.keys().copied().filter(|p| (first..=last).contains(p)).collect() };
        for page in &pages {
            for n in inner.pages.remove(page).unwrap_or_default() {
                if !self.places.throw_away(n as usize) {
                    continue;
                }
                let key = inner.keys[n as usize];
                let pc = key.pc;
                inner.known.remove(&key);
                if !G::WHOLE {
                    self.quick.forget(pc, G::HOMES.shift);
                }
                fence(Ordering::SeqCst);
                for l in inner.to.get(&key).into_iter().flatten() {
                    self.memory.set_word(Fixed::Count as usize + *l as usize, inner.links[*l as usize].miss);
                }
                for (s, _) in &inner.states {
                    // SAFETY: the threads take themselves out before their state goes away. It is a word that the other one only reads or gives again with this lock.
                    unsafe { if G::WHOLE { crate::machine::forget_jump(*s as *const State, pc, G::HOMES.shift) } else { (*(*s as *mut State)).forget(pc, G::HOMES.shift) } };
                }
            }
        }
        if let (false, true, Some(kick)) = (pages.is_empty(), inner.states.len() > 1, self.kick.get()) {
            // SAFETY: it only gives a number.
            let own = unsafe { libc::syscall(libc::SYS_gettid) } as i32;
            for (s, id) in &inner.states {
                // SAFETY: as above.
                if *id != own && unsafe { (*(*s as *const State)).inside.load(Ordering::SeqCst) } != 0 {
                    kick(*id);
                }
            }
        }
        !pages.is_empty()
    }

    /// Which instruction of the guest a place of the code is. Without any lock: who asks is the handler of a signal, and may have stopped the thread that has it.
    pub(crate) fn place(&self, at: u32) -> Option<Place> {
        if at < self.translated {
            return None;
        }
        let piece = self.places.find(at)?;
        let far = at - piece.host;
        let k = piece.points.partition_point(|p| p.host >> 3 <= far).checked_sub(1)?;
        let p = piece.points[k];
        Some(Place {
            pc: outside(piece.pc).wrapping_add(p.pc as i64 as u64),
            flags: [crate::x64::Flags::Node, crate::x64::Flags::Slot, crate::x64::Flags::Both, crate::x64::Flags::Lost][(p.host & 3) as usize],
            whole: p.host & 4 != 0 && p.host >> 3 == far,
        })
    }

    // ---------------------------------------------------------------- translating

    /// Where the code of this is, that is translated if it was not. `space` is that of its accesses in a machine.
    pub(crate) fn find(&self, inner: &mut Inner, key: Key, code: &dyn Code, space: u8) -> u64 {
        match inner.known.get(&key) {
            Some(h) => *h,
            None => self.translate(inner, key, code, space, false),
        }
    }

    pub(crate) fn enter(&self) -> unsafe extern "C" fn(*mut State, u64) {
        // SAFETY: the first stub, with the convention of C, written at the beginning.
        unsafe { std::mem::transmute(self.stub(self.stubs.enter) as *const ()) }
    }

    /// Which code a jump that was not known goes to.
    pub(crate) fn link(&self, inner: &mut Inner, n: u32) -> Key {
        inner.links[n as usize].to
    }

    fn apart(&self, inner: &mut Inner, pc: u64) -> u64 {
        let mut bytes = [0; 16];
        let n = self.code.bytes(outside(pc), &mut bytes);
        // What is not there is not taken for something that is.
        if n < 16 {
            return self.translate(inner, Key::of(pc), &*self.code, 0, true);
        }
        if let Some(h) = inner.apart.get(&(pc, bytes)) {
            return *h;
        }
        let host = self.translate(inner, Key::of(pc), &Read(outside(pc), bytes), 0, true);
        inner.apart.insert((pc, bytes), host);
        host
    }

    /// `apart`: only its first instruction, and nobody is told that it is there.
    fn translate(&self, inner: &mut Inner, key: Key, code: &dyn Code, space: u8, apart: bool) -> u64 {
        let pc = key.pc;
        let began = std::time::Instant::now();
        inner.build.way = key.way;
        let (mut blocks, tmps, count, pages) = self.region(&mut inner.build, &inner.pages, pc, code, apart);
        // In a machine all of it is of one page, that is known by its place in the memory.
        let pages = if G::WHOLE { vec![key.page] } else { pages };
        inner.lower.region(Input { blocks: &mut blocks, tmps: &tmps, bmi: self.bmi, space });
        let lower = &mut inner.lower;
        let at = inner.next;
        assert!(at + lower.a.buf.len() < CODE && inner.links.len() + lower.links.len() + 64 < self.memory.words(), "there is no more room for translated code");
        let host = self.memory.base() + at as u64;
        let first = inner.links.len() as u32;
        for (at, k) in &lower.numbers {
            lower.a.buf[*at as usize..*at as usize + 4].copy_from_slice(&(first + k).to_le_bytes());
        }
        for (at, word) in &lower.a.words {
            let word = if *word < Fixed::Count as u32 { *word as usize } else { *word as usize + first as usize };
            let far = self.memory.word_address(word) as i64 - (host as i64 + *at as i64 + 4);
            lower.a.buf[*at as usize..*at as usize + 4].copy_from_slice(&(far as i32).to_le_bytes());
        }
        self.memory.write(at, &lower.a.buf).expect("the translated code could not be written");
        // Before anybody can run it: who stops there looks for it without the lock.
        let piece = self.places.len() as u32;
        self.places.push(at as u32, pc, lower.points.iter().map(|p| small(p, outside(pc))).collect());
        inner.keys.push(key);
        if !apart {
            inner.known.insert(key, host);
        }
        for (k, (to, _)) in lower.links.iter().enumerate() {
            let n = first + k as u32;
            let miss = host + lower.misses[k] as u64;
            let to = Key { pc: *to, ..key };
            inner.links.push(Link { to, miss });
            // To another page it goes by the table.
            if lower.near(to.pc) {
                inner.to.entry(to).or_default().push(n);
            }
            self.memory.set_word(Fixed::Count as usize + n as usize, inner.known.get(&to).copied().unwrap_or(miss));
        }
        if !apart {
            for n in inner.to.get(&key).into_iter().flatten() {
                self.memory.set_word(Fixed::Count as usize + *n as usize, host);
            }
            for page in pages {
                inner.pages.entry(page).or_default().push(piece);
            }
        }
        inner.next = (at + lower.a.buf.len() + 15) & !15;
        if inner.next > CODE - (8 << 20) || inner.links.len() > self.memory.words() - (1 << 16) {
            self.gate.full.store(true, Ordering::Release);
        }
        let c = &mut inner.counts;
        c.regions += 1;
        c.instructions += count as u64;
        c.bytes += lower.a.buf.len() as u64;
        c.time += began.elapsed();
        host
    }

    /// All the blocks that are reached from here without a call nor a jump by a register, up to the limit.
    fn region(&self, build: &mut Build, watched: &HashMap<u64, Vec<u32>>, pc: u64, from: &dyn Code, apart: bool) -> (Vec<Block>, Vec<u32>, usize, Vec<u64>) {
        let mut pages: Vec<u64> = Vec::new();
        let mut starts = vec![pc];
        let mut blocks: Vec<Block> = Vec::new();
        let mut tmps = Vec::new();
        let mut count = 0;
        let mut code = [0; 16];
        let limits = if apart { Limits { blocks: 1, instructions: 1 } } else { self.limits };
        let halts = self.halts.lock().unwrap_or_else(|e| e.into_inner());
        while blocks.len() < starts.len() {
            let start = starts[blocks.len()];
            build.begin();
            let mut at = start;
            let mut ones: Vec<One> = Vec::new();
            loop {
                if at != start {
                    if let Some(b) = starts.iter().position(|s| *s == at) {
                        build.finish(End::Go(To::Block(b as u32)));
                        break;
                    }
                    if count >= limits.instructions || G::WHOLE && outside(at) >> 12 != outside(pc) >> 12 {
                        build.finish(End::Go(To::Out(at)));
                        break;
                    }
                }
                if !inside(at) {
                    let why = match halts.step {
                        Some(f) if f != at => Some(Why::Step),
                        None if halts.at.contains(&at) => Some(Why::Break),
                        _ => None,
                    };
                    if let Some(why) = why {
                        build.at(at);
                        build.finish(End::Leave { why, pc: at, n: 0 });
                        break;
                    }
                }
                // Before it is read: what is written after that is told, and waits for this to end.
                for page in [outside(at) >> 12, (outside(at) + 15) >> 12] {
                    if pages.last() != Some(&page) && !pages.contains(&page) {
                        if !apart && !watched.contains_key(&page) {
                            from.watch(page << 12);
                        }
                        pages.push(page);
                    }
                }
                let n = from.bytes(outside(at), &mut code);
                build.at(outside(at));
                let did = self.guest.one(build, at, &code[..n]);
                if let (Some(_), Step::Next(len) | Step::End(len)) = (self.watcher.get(), did) {
                    ones.push(One { pc: outside(at), bytes: code[..len as usize].to_vec(), ..One::default() });
                }
                match did {
                    Step::Next(len) => at += len as u64,
                    Step::End(_) => {
                        count += 1;
                        break;
                    }
                    Step::Short => {
                        build.finish(End::Leave { why: Why::NoCode, pc: outside(at), n: n as u32 });
                        break;
                    }
                }
                count += 1;
            }
            // Whoever watches was told of this instruction when it was tried the first time.
            if let Some(w) = self.watcher.get()
                && !apart
                && !ones.is_empty()
            {
                let mut seen = Seen { pc: outside(start), ones, before: Vec::new() };
                w.block(&mut seen);
                weave(build, &seen);
            }
            let full = count >= limits.instructions;
            let far = build.far;
            let mut near = |to: &mut To| {
                if let To::Out(t) = *to
                    && !far
                {
                    if let Some(b) = starts.iter().position(|s| *s == t) {
                        *to = To::Block(b as u32);
                    } else if !full && (!G::WHOLE || outside(t) >> 12 == outside(pc) >> 12) && starts.len() < limits.blocks && outside(t).abs_diff(outside(pc)) < 1 << 30 {
                        starts.push(t);
                        *to = To::Block(starts.len() as u32 - 1);
                    }
                }
            };
            match &mut build.end {
                End::Go(to) => near(to),
                End::If { yes, no, .. } | End::IfBits { yes, no, .. } => {
                    near(no);
                    near(yes);
                }
                _ => {}
            }
            tmps.push(build.tmps);
            blocks.push(Block { pc: start, ops: std::mem::take(&mut build.ops), end: build.end });
        }
        (blocks, tmps, count, pages)
    }
}

fn small(p: &Point, pc: u64) -> Small {
    let flags = p.flags as u32;
    debug_assert!(p.host < 1 << 29);
    // What has no instruction (what a jump leaves done) says one that is never looked at.
    let far = if p.pc == 0 { 0 } else { p.pc.wrapping_sub(pc) as i64 as i32 };
    Small { host: p.host << 3 | (p.whole as u32) << 2 | flags, pc: far }
}

pub(crate) fn why(n: u32) -> Why {
    [Why::Link, Why::Go, Why::System, Why::Unknown, Why::Stop, Why::Fault, Why::Signal, Why::Other, Why::NoCode, Why::Break, Why::Step, Why::Exact][n as usize]
}

/// The bytes of one instruction, as they were read.
struct Read(u64, [u8; 16]);

impl Code for Read {
    fn bytes(&self, pc: u64, to: &mut [u8; 16]) -> usize {
        let far = pc.wrapping_sub(self.0).min(16) as usize;
        to[..16 - far].copy_from_slice(&self.1[far..]);
        16 - far
    }
    fn watch(&self, _: u64) {}
}

/// Copies between our memory and an address that the guest gave, that may be of nothing: how many bytes could not be copied, and whether it was because it may not be written there, which may be our doing.
///
/// # Safety
/// The side that is ours has to be good for `len` bytes. The handler of faults of [`crate::signal`] has to be there.
pub unsafe fn copy<G: Guest>(e: &Engine<G>, to: *mut u8, from: *const u8, len: usize) -> (usize, bool) {
    // SAFETY: the stub that copies, with the convention of C.
    unsafe {
        let f: unsafe extern "C" fn(*mut u8, *const u8, usize) -> usize = std::mem::transmute(e.stub(e.stubs.copy) as *const ());
        let left = f(to, from, len);
        (left & !REFUSED, left & REFUSED != 0)
    }
}
