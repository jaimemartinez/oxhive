// Own
//! Finds the regions, has them written, joins them, and goes in and out of them.
#![allow(unsafe_code)]
use crate::ir::{Block, Build, End, INSIDE, To, Why};
use crate::memory::{CODE, CodeMemory};
use crate::state::State;
use crate::x64::{Fixed, Input, Lower, Point, Stubs, stubs};
use crate::{Guest, Step};
use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};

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

/// A region, for when something fails in it.
struct Piece {
    host: u32,
    pc: u64,
    points: Box<[Small]>,
    gone: bool,
}

/// A `Point` in eight bytes.
#[derive(Clone, Copy)]
struct Small {
    host: u32,
    pc: i32,
}

struct Link {
    pc: u64,
    miss: u64,
}

struct Inner {
    known: HashMap<u64, u64>,
    links: Vec<Link>,
    /// Who jumps to an address.
    to: HashMap<u64, Vec<u32>>,
    pieces: Vec<Piece>,
    pages: HashMap<u64, Vec<u32>>,
    next: usize,
    states: Vec<usize>,
    lower: Lower,
    build: Build,
    counts: Counts,
}

pub struct Engine<G: Guest> {
    guest: G,
    code: Box<dyn Code>,
    memory: CodeMemory,
    pub(crate) stubs: Stubs,
    inner: Mutex<Inner>,
    limits: Limits,
    bmi: bool,
}

/// Where a place of the code is in the guest.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Place {
    pub pc: u64,
    pub flags: crate::x64::Flags,
    pub whole: bool,
    pub gone: bool,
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
        for (word, at) in [(Fixed::Helper, stubs.helper), (Fixed::LeaveLink, stubs.leave_link), (Fixed::LeaveGo, stubs.leave_go), (Fixed::Leave, stubs.leave)] {
            memory.set_word(word as usize, memory.base() + at as u64);
        }
        let bmi = std::is_x86_feature_detected!("bmi1") && std::is_x86_feature_detected!("bmi2") && std::is_x86_feature_detected!("lzcnt");
        let inner = Inner {
            known: HashMap::new(),
            links: Vec::new(),
            to: HashMap::new(),
            pieces: Vec::new(),
            pages: HashMap::new(),
            next: (a.buf.len() + 63) & !63,
            states: Vec::new(),
            lower: Lower::new(G::HOMES),
            build: Build::default(),
            counts: Counts::default(),
        };
        Ok(Engine { guest, code, memory, stubs, inner: Mutex::new(inner), limits, bmi })
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn counts(&self) -> Counts {
        self.inner().counts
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

    /// A thread begins, and has to be told of what changes.
    pub fn begins(&self, t: &Thread) {
        self.inner().states.push(t.state as usize);
    }

    pub fn ends(&self, t: &Thread) {
        self.inner().states.retain(|s| *s != t.state as usize);
    }

    /// `fork`, by whoever knows how: it says whether this is the child. Nobody translates meanwhile, and the child has its own code after.
    pub fn fork(&self, how: impl FnOnce() -> i64) -> i64 {
        let mut inner = self.inner();
        let r = how();
        if r == 0 {
            inner.states.clear();
            self.memory.part_ways(inner.next).expect("the child could not have its own code");
        }
        r
    }

    /// Runs from `pc` of the state until something that is not a jump. The lock of nobody is held meanwhile.
    ///
    /// # Safety
    /// The code of the guest does with the memory of this process what it wants: whoever calls has decided that it may. `s` is of this thread.
    pub unsafe fn run(&self, s: *mut State) -> Why {
        // SAFETY: the first stub, with the convention of C, written at the beginning.
        let enter: unsafe extern "C" fn(*mut State, u64) = unsafe { std::mem::transmute(self.stub(self.stubs.enter) as *const ()) };
        // SAFETY: `s` is of this thread, and nobody has a reference to it while the code runs.
        unsafe {
            let mut pc = (*s).pc;
            loop {
                let host = {
                    let mut inner = self.inner();
                    inner.counts.jumps += 1;
                    let host = match inner.known.get(&pc) {
                        Some(h) => *h,
                        None => self.translate(&mut inner, pc),
                    };
                    // With the lock, so that what is thrown away is not learnt after.
                    (*s).learn(pc, G::HOMES.shift, host);
                    host
                };
                (*s).pc = pc;
                enter(s, host);
                pc = match (*s).why {
                    x if x == Why::Link as u32 => {
                        let n = (*s).link;
                        let mut inner = self.inner();
                        let pc = inner.links[n as usize].pc;
                        if !inner.known.contains_key(&pc) {
                            self.translate(&mut inner, pc);
                        }
                        pc
                    }
                    x if x == Why::Go as u32 => (*s).pc,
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
                let piece = &mut inner.pieces[n as usize];
                if std::mem::replace(&mut piece.gone, true) {
                    continue;
                }
                let pc = piece.pc;
                inner.known.remove(&pc);
                for l in inner.to.get(&pc).into_iter().flatten() {
                    self.memory.set_word(Fixed::Count as usize + *l as usize, inner.links[*l as usize].miss);
                }
                for s in &inner.states {
                    // SAFETY: the threads take themselves out before their state goes away. It is a word that the other one only reads or gives again with this lock.
                    unsafe { (*(*s as *mut State)).forget(pc, G::HOMES.shift) };
                }
            }
        }
        !pages.is_empty()
    }

    /// Which instruction of the guest a place of the code is.
    pub(crate) fn place(&self, at: u32) -> Option<Place> {
        let inner = self.inner();
        let n = inner.pieces.partition_point(|p| p.host <= at).checked_sub(1)?;
        let piece = &inner.pieces[n];
        let far = at - piece.host;
        let k = piece.points.partition_point(|p| p.host >> 3 <= far).checked_sub(1)?;
        let p = piece.points[k];
        Some(Place {
            pc: (piece.pc & !INSIDE).wrapping_add(p.pc as i64 as u64),
            flags: [crate::x64::Flags::Node, crate::x64::Flags::Slot, crate::x64::Flags::Both, crate::x64::Flags::Lost][(p.host & 3) as usize],
            whole: p.host & 4 != 0 && p.host >> 3 == far,
            gone: piece.gone,
        })
    }

    // ---------------------------------------------------------------- translating

    fn translate(&self, inner: &mut Inner, pc: u64) -> u64 {
        let began = std::time::Instant::now();
        let (mut blocks, tmps, count, pages) = self.region(&mut inner.build, &inner.pages, pc);
        inner.lower.region(Input { blocks: &mut blocks, tmps: &tmps, bmi: self.bmi });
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
        inner.known.insert(pc, host);
        for (k, (to, _)) in lower.links.iter().enumerate() {
            let n = first + k as u32;
            let miss = host + lower.misses[k] as u64;
            inner.links.push(Link { pc: *to, miss });
            inner.to.entry(*to).or_default().push(n);
            self.memory.set_word(Fixed::Count as usize + n as usize, inner.known.get(to).copied().unwrap_or(miss));
        }
        for n in inner.to.get(&pc).into_iter().flatten() {
            self.memory.set_word(Fixed::Count as usize + *n as usize, host);
        }
        let piece = inner.pieces.len() as u32;
        let mut points: Vec<Small> = Vec::with_capacity(lower.points.len());
        for p in &lower.points {
            points.push(small(p, pc & !INSIDE));
        }
        inner.pieces.push(Piece { host: at as u32, pc, points: points.into(), gone: false });
        for page in pages {
            inner.pages.entry(page).or_default().push(piece);
        }
        inner.next = (at + lower.a.buf.len() + 15) & !15;
        let c = &mut inner.counts;
        c.regions += 1;
        c.instructions += count as u64;
        c.bytes += lower.a.buf.len() as u64;
        c.time += began.elapsed();
        host
    }

    /// All the blocks that are reached from here without a call nor a jump by a register, up to the limit.
    fn region(&self, build: &mut Build, watched: &HashMap<u64, Vec<u32>>, pc: u64) -> (Vec<Block>, Vec<u32>, usize, Vec<u64>) {
        let mut pages: Vec<u64> = Vec::new();
        let mut starts = vec![pc];
        let mut blocks: Vec<Block> = Vec::new();
        let mut tmps = Vec::new();
        let mut count = 0;
        let mut code = [0; 16];
        while blocks.len() < starts.len() {
            let start = starts[blocks.len()];
            build.begin();
            let mut at = start;
            loop {
                if at != start {
                    if let Some(b) = starts.iter().position(|s| *s == at) {
                        build.finish(End::Go(To::Block(b as u32)));
                        break;
                    }
                    if count >= self.limits.instructions {
                        build.finish(End::Go(To::Out(at)));
                        break;
                    }
                }
                // Before it is read: what is written after that is told, and waits for this to end.
                for page in [(at & !INSIDE) >> 12, ((at & !INSIDE) + 15) >> 12] {
                    if pages.last() != Some(&page) && !pages.contains(&page) {
                        if !watched.contains_key(&page) {
                            self.code.watch(page << 12);
                        }
                        pages.push(page);
                    }
                }
                let n = self.code.bytes(at & !INSIDE, &mut code);
                build.at(at & !INSIDE);
                match self.guest.one(build, at, &code[..n]) {
                    Step::Next(len) => at += len as u64,
                    Step::End(_) => {
                        count += 1;
                        break;
                    }
                    Step::Short => {
                        build.finish(End::Leave { why: Why::NoCode, pc: at & !INSIDE, n: n as u32 });
                        break;
                    }
                }
                count += 1;
            }
            let full = count >= self.limits.instructions;
            let far = build.far;
            let mut near = |to: &mut To| {
                if let To::Out(t) = *to
                    && !far
                {
                    if let Some(b) = starts.iter().position(|s| *s == t) {
                        *to = To::Block(b as u32);
                    } else if !full && starts.len() < self.limits.blocks && (t & !INSIDE).abs_diff(pc & !INSIDE) < 1 << 30 {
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

fn why(n: u32) -> Why {
    [Why::Link, Why::Go, Why::System, Why::Unknown, Why::Stop, Why::Fault, Why::Signal, Why::Other, Why::NoCode][n as usize]
}

/// Copies between our memory and an address that the guest gave, that may be of nothing: how many bytes could not be copied.
///
/// # Safety
/// The side that is ours has to be good for `len` bytes. The handler of faults of [`crate::signal`] has to be there.
pub unsafe fn copy<G: Guest>(e: &Engine<G>, to: *mut u8, from: *const u8, len: usize) -> usize {
    // SAFETY: the stub that copies, with the convention of C.
    unsafe {
        let f: unsafe extern "C" fn(*mut u8, *const u8, usize) -> usize = std::mem::transmute(e.stub(e.stubs.copy) as *const ());
        f(to, from, len)
    }
}
