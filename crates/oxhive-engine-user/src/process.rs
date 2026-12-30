// Spec: docs/engine-specs/linux-user.md
// Spec: docs/engine-specs/linux-arches.md
//! The process: how it begins, its threads, and what each one does when it comes out of the code of the guest.
#![allow(unsafe_code)]
use crate::arch::{Arch, Other};
use crate::line::{self, Line};
use crate::maps::{Maps, PAGE};
use crate::signals::{self, Alt, DISABLED, Waiting};
use crate::{calls, debug, elf, log, plugins, sys};
use oxhive_engine_translate::ir::Why;
use oxhive_engine_translate::state::State;
use oxhive_engine_translate::{Code, Engine, Limits, Thread, copy};
use std::cell::Cell;
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::sync::atomic::{AtomicU32, Ordering};

pub struct Process<A: Arch> {
    pub engine: Engine<A>,
    pub maps: &'static Maps,
    pub line: Line,
    /// Its path, and what `/proc` says of it.
    pub program: OsString,
    pub args: Vec<OsString>,
    pub auxv: Vec<u8>,
    /// From where to where the stack of its first thread is.
    pub stack: (u64, u64),
    pub threads: AtomicU32,
}

/// What this program knows of a thread of the guest.
pub struct Task {
    pub state: *mut State,
    pub mask: u64,
    pub alt: Alt,
    pub waiting: Waiting,
    /// What the functions entered since it last ran the guest do not want over them.
    pub held: u64,
    /// To be set to 0 when it ends.
    pub clear: u64,
    pub first: bool,
}

impl Task {
    pub fn new(state: *mut State, mask: u64, first: bool) -> Task {
        Task { state, mask, alt: Alt { at: 0, flags: DISABLED, hole: 0, size: 0 }, waiting: Waiting::default(), held: 0, clear: 0, first }
    }
}

thread_local! {
    static NOW: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
}

/// The process and the thread that this one runs, for the handlers.
pub fn now<A: Arch>() -> Option<(&'static Process<A>, *mut Task)> {
    let (p, t) = NOW.try_with(Cell::get).ok()?;
    // SAFETY: `live` puts there the process, that is never given back, of the only architecture that this program was started with; and the task, that is there until it takes it away.
    (p != 0).then(|| (unsafe { &*(p as *const Process<A>) }, t as *mut Task))
}

impl Code for &'static Maps {
    fn bytes(&self, pc: u64, to: &mut [u8; 16]) -> usize {
        self.code(pc, to)
    }
    fn watch(&self, page: u64) {
        Maps::watch(self, page);
    }
}

/// If it was us that did not let the guest write here, because something was translated from there: now it can, and that is thrown away. Whether it can be tried again.
fn given<A: Arch>(e: &Engine<A>, maps: &Maps, address: u64) -> bool {
    let yes = maps.unwatch(address);
    if yes {
        e.changed(address & !4095, 4096);
    }
    yes
}

pub fn start<A: Arch>(args: Vec<OsString>) -> ! {
    let line = match line::read(A::NAME, args, |n| std::env::var_os(n)) {
        Ok(l) => l,
        Err(e) => {
            if e.1 { print!("{}", e.0) } else { eprint!("{}", e.0) }
            std::process::exit(e.2)
        }
    };
    let maps: &'static Maps = Box::leak(Box::default());
    let limits = if line.small { Limits { blocks: 1, instructions: 1 } } else { Limits::default() };
    let engine = Engine::new(A::default(), Box::new(maps), limits).unwrap_or_else(|e| {
        eprintln!("oxhive-engine-user: {e}");
        std::process::exit(1)
    });
    engine.kicks(signals::out_of_there);
    let mut whole: Vec<OsString> = vec![line.name.clone().unwrap_or_else(|| line.program.clone())];
    whole.extend(line.args.iter().cloned());
    let program = std::fs::canonicalize(&line.program).map_or_else(|_| line.program.clone(), Into::into);
    let p: &'static mut Process<A> = Box::leak(Box::new(Process { engine, maps, line, program, args: whole, auxv: Vec::new(), stack: (0, 0), threads: AtomicU32::new(1) }));
    // Copies go by the code of the engine, that knows what to do with a fault. It stays where it is until the end.
    let e: &'static Engine<A> = {
        let e: *const Engine<A> = &p.engine;
        // SAFETY: it is never given back, and nothing of it is changed by way of `p` from here on.
        unsafe { &*e }
    };
    sys::set_copy(Box::new(move |to, from, len| {
        let mut done = 0;
        // Another thread may translate from it again in between, but not for ever.
        for _ in 0..1000 + len / 4096 {
            // SAFETY: whoever calls gives a side that is ours, and the handlers are put before any address of the guest is looked at.
            let (left, refused) = unsafe { copy(e, to.wrapping_add(done), from.wrapping_add(done), len - done) };
            done = len - left;
            if left == 0 || !refused || !given(e, maps, to as u64 + done as u64) {
                break;
            }
        }
        len - done
    }));
    let mask = signals::first_mask();
    std::mem::forget(signals::own_stack());
    signals::begin::<A>();
    let mut thread = Thread::new().unwrap_or_else(|e| {
        eprintln!("oxhive-engine-user: {e}");
        std::process::exit(1)
    });
    let mut task = Task::new(thread.pointer(), mask, true);
    NOW.set((&raw const *p as usize, &raw mut task as usize));
    let loaded = elf::load(&p.line.program, A::MACHINE, p.line.prefix.as_deref(), maps).unwrap_or_else(|e| {
        println!("Error while loading {}: {}", p.line.program.to_string_lossy(), text(&e));
        std::process::exit(1)
    });
    {
        let mut m = maps.lock();
        m.break_from = loaded.end;
        m.break_now = loaded.end;
    }
    way_back::<A>(maps);
    let s = thread.state();
    A::begin(s);
    s.pc = loaded.entry;
    stack(p, &loaded, s);
    let p: &'static Process<A> = p;
    if let Some(name) = &p.line.log_file
        && let Err(e) = log::open(name)
    {
        eprintln!("qemu: could not open '{}': {}", name.to_string_lossy(), text(&e));
        std::process::exit(1)
    }
    if !p.line.plugins.is_empty() {
        plugins::set_names(elf::functions(&p.line.program, loaded.add));
    }
    if let Err(e) = plugins::open(p, loaded.code, &p.line.plugins, p.line.plugin_log) {
        eprintln!("qemu-{}: {e}", A::NAME);
        std::process::exit(1)
    }
    if let Some(asks) = &p.line.debugger
        && let Err(e) = debug::open(p, asks)
    {
        eprintln!("qemu-{}: {e}", A::NAME);
        std::process::exit(1)
    }
    live(p, &mut task, &mut thread)
}

/// A page with the code that comes back from a signal, that the program can only read and run.
fn way_back<A: Arch>(maps: &Maps) {
    if A::BACK.is_empty() {
        return;
    }
    // SAFETY: a new page.
    let at = unsafe { sys::map(0, PAGE, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_PRIVATE | libc::MAP_ANONYMOUS, -1, 0) };
    let code: Vec<u8> = A::BACK.iter().flat_map(|w| w.to_le_bytes()).collect();
    if at > 0 && sys::write_bytes(at as u64, &code) {
        sys::protect(at as u64, PAGE, libc::PROT_READ);
        maps.lock().put(at as u64, at as u64 + PAGE, libc::PROT_READ | libc::PROT_EXEC);
        signals::BACK.store(at as u64, Ordering::Relaxed);
    }
}

/// As the C library says it, without the number.
fn text(e: &std::io::Error) -> String {
    let t = e.to_string();
    t.split(" (os error").next().unwrap_or(&t).to_string()
}

/// The environment, the arguments and what the kernel tells to a program that begins.
fn stack<A: Arch>(p: &mut Process<A>, l: &elf::Loaded, s: &mut State) {
    let mut env: Vec<OsString> = std::env::vars_os().map(|(mut n, v)| { n.push("="); n.push(v); n }).collect();
    let name = |v: &OsStr| v.as_bytes().split(|b| *b == b'=').next().unwrap_or_default().to_vec();
    for u in &p.line.unset {
        env.retain(|e| name(e) != u.as_bytes());
    }
    for v in &p.line.set {
        env.retain(|e| name(e) != name(v));
        env.push(v.clone());
    }
    let args = &p.args;
    let texts: usize = env.iter().chain(args).map(|t| t.len() + 1).sum();
    let size = (p.line.stack + texts as u64 + 4095) & !4095;
    let fail = |t: &str| -> ! {
        eprintln!("oxhive-engine-user: {t}");
        std::process::exit(1)
    };
    let prot = libc::PROT_READ | libc::PROT_WRITE | if l.stack_runs { libc::PROT_EXEC } else { 0 };
    // SAFETY: a new place, whose first page cannot be touched.
    let at = unsafe { sys::map(0, size + PAGE, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_NORESERVE, -1, 0) };
    if at < 0 {
        fail("there is no room for the stack");
    }
    let at = at as u64;
    sys::protect(at, PAGE, libc::PROT_NONE);
    {
        let mut m = p.maps.lock();
        m.put(at, at + PAGE, 0);
        m.put(at + PAGE, at + PAGE + size, prot);
    }
    p.stack = (at + PAGE, at + PAGE + size);
    let mut sp = at + PAGE + size - 16;
    let mut put = |b: &[u8]| {
        sp -= b.len() as u64 + 1;
        if !sys::write_bytes(sp, b) {
            fail("the stack cannot be written");
        }
        sp
    };
    let file = put(p.line.program.as_bytes());
    let env: Vec<u64> = env.iter().rev().map(|e| put(e.as_bytes())).collect();
    let args_at: Vec<u64> = args.iter().rev().map(|a| put(a.as_bytes())).collect();
    let platform = put(A::PLATFORM.as_bytes());
    let mut random = [0u8; 16];
    // SAFETY: 16 bytes that are ours.
    unsafe { libc::getrandom(random.as_mut_ptr().cast(), 16, 0) };
    let random = put(&random);
    // SAFETY: they only give numbers.
    let (ids, ticks, secure) = unsafe { ([libc::getuid(), libc::geteuid(), libc::getgid(), libc::getegid()], libc::sysconf(libc::_SC_CLK_TCK) as u64, libc::getauxval(libc::AT_SECURE)) };
    let has = A::has();
    let pairs: [(u64, u64); 19] = [
        (3, l.headers), (4, 56), (5, l.count), (6, PAGE), (7, l.interpreter), (8, 0), (9, l.own_entry), (11, ids[0] as u64), (12, ids[1] as u64), (13, ids[2] as u64), (14, ids[3] as u64), (16, has[0]), (17, ticks), (25, random), (23, secure), (31, file),
        (26, has[1]), (15, platform), (0, 0),
    ];
    p.auxv = pairs.iter().flat_map(|(a, b)| [a.to_le_bytes(), b.to_le_bytes()].concat()).collect();
    let mut words = vec![args_at.len() as u64];
    words.extend(args_at.iter().rev());
    words.push(0);
    words.extend(env.iter().rev());
    words.push(0);
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).chain(p.auxv.iter().copied()).collect();
    let sp = (sp - bytes.len() as u64) & !15;
    if !sys::write_bytes(sp, &bytes) {
        fail("the stack cannot be written");
    }
    s.regs[A::STACK as usize] = sp;
}

/// The life of a thread of the guest. The first one ends here; the others come back, to leave what they had.
fn live<A: Arch>(p: &'static Process<A>, task: &mut Task, thread: &mut Thread) -> ! {
    run(p, task, thread);
    sys::leave(0)
}

/// Runs it until it ends, and gives its number.
fn run<A: Arch>(p: &'static Process<A>, task: &mut Task, thread: &mut Thread) -> i32 {
    let s = thread.pointer();
    let task: *mut Task = task;
    NOW.set((p as *const _ as usize, task as usize));
    p.engine.begins(s);
    plugins::begins(s);
    // SAFETY: the task is of this thread. The handlers touch only its queue, and by way of the pointer.
    let task = unsafe { &mut *task };
    signals::node_mask(task.mask);
    let mut apart = false;
    if task.first && debug::on() {
        debug::stop(s, debug::Stop::First);
    }
    loop {
        if plugins::wanted() {
            plugins::serve(p);
        }
        if p.engine.full() {
            p.engine.alone(signals::out_of_there, || p.engine.forget());
        }
        task.held = 0;
        // SAFETY: the state is of this thread, and its program is trusted with this process: `main.rs` says it.
        let why = unsafe { if std::mem::take(&mut apart) { p.engine.run_apart(s) } else { p.engine.run(s) } };
        // SAFETY: out of the code of the guest nobody else changes it but the handlers, that only write `pending`.
        let st = unsafe { &mut *s };
        match why {
            Why::System => {
                let from = st.pc.wrapping_sub(A::CALL);
                let (mut n, mut args) = A::asked(st);
                let (mut alone, mut caught) = (false, false);
                if debug::on() {
                    alone = debug::steps_a_call(s);
                    caught = debug::catches(n);
                    if caught {
                        debug::stop(s, debug::Stop::Enter(n));
                        // SAFETY: as above.
                        (n, args) = A::asked(unsafe { &*s });
                    }
                }
                // SAFETY: as above.
                let st = unsafe { &mut *s };
                if plugins::any() {
                    plugins::called(n, &args);
                }
                match calls::call::<A>(p, task, st, n, args) {
                    calls::Did::Answer(v) => {
                        if plugins::any() {
                            plugins::answered(n, v);
                        }
                        let stopped = v == sys::AGAIN || v == -(libc::EINTR as i64);
                        let mut told = false;
                        if stopped {
                            // What a signal cut is said to the guest, or made again, by what its function asked for; the function sees one or the other in its context.
                            told = signals::give_all::<A>(task, |t, again| {
                                // SAFETY: as above.
                                let st = unsafe { &mut *t.state };
                                if again && calls::again::<A>(n, &args) { st.pc = from } else { A::answer(st, -(libc::EINTR as i64)) }
                            });
                        }
                        if !told {
                            // SAFETY: as above.
                            let st = unsafe { &mut *s };
                            // One of ours cut it, and the guest is not to know.
                            if stopped { st.pc = from } else { A::answer(st, v) }
                        }
                    }
                    calls::Did::Kept => {}
                    calls::Did::End(code) => {
                        p.engine.ends(thread);
                        finish(p, task, code);
                        return code;
                    }
                }
                if caught {
                    debug::stop(s, debug::Stop::Return(n));
                }
                if alone {
                    debug::stop(s, debug::Stop::Step);
                }
            }
            // `SEGV_ACCERR`.
            Why::Fault if st.fault.signal == libc::SIGSEGV && st.fault.write && st.fault.code == 2 && given(&p.engine, p.maps, st.fault.address) => apart = true,
            Why::Fault => {
                if let Some(at) = A::unaligned(st) {
                    st.fault = oxhive_engine_translate::state::Fault { signal: libc::SIGBUS, code: 1, address: at, write: st.fault.write };
                }
                let f = st.fault;
                signals::give::<A>(task, f.signal, signals::told(f.signal, f.code, if matches!(f.signal, libc::SIGSEGV | libc::SIGBUS) { f.address } else { st.pc }), true);
            }
            Why::NoCode if !st.pc.is_multiple_of(A::ALIGN) => {
                let pc = st.pc;
                st.fault = oxhive_engine_translate::state::Fault { signal: libc::SIGBUS, code: 1, address: pc, write: false };
                signals::give::<A>(task, libc::SIGBUS, signals::told(libc::SIGBUS, 1, pc), true);
            }
            Why::NoCode => {
                if !A::special(st) {
                    // A function of the kernel that the program sees as its own says the address by itself.
                    let at = if st.n == u32::MAX { st.fault.address } else { st.pc.wrapping_add(st.n as u64) };
                    let there = p.maps.lock().at(at).is_some();
                    st.fault = oxhive_engine_translate::state::Fault { signal: libc::SIGSEGV, code: 0, address: at, write: false };
                    signals::give::<A>(task, libc::SIGSEGV, signals::told(libc::SIGSEGV, if there { 2 } else { 1 }, at), true);
                }
            }
            Why::Unknown => {
                if p.line.counts {
                    eprintln!("not known at {:#x}: {:02x?}", st.pc, sys::read::<[u8; 8]>(st.pc).unwrap_or_default());
                }
                signals::give::<A>(task, libc::SIGILL, signals::told(libc::SIGILL, A::UNKNOWN, st.pc), true);
            }
            Why::Stop => {
                let (code, at) = A::stop(st);
                signals::give::<A>(task, libc::SIGTRAP, signals::told(libc::SIGTRAP, code, at), true);
            }
            Why::Other => {
                match A::other(p, st) {
                    Other::Signal(n, code) => signals::give::<A>(task, n, signals::told(n, code, if code == 0x80 { 0 } else { st.pc }), true),
                    Other::On => {}
                    Other::End(code) => end(p, code),
                }
            }
            Why::Break => {
                debug::stop(s, debug::Stop::Break);
            }
            Why::Step => {
                debug::stop(s, debug::Stop::Step);
            }
            Why::Signal | Why::Link | Why::Go | Why::Exact => {}
        }
        signals::give_all::<A>(task, |_, _| {});
    }
}

/// A thread that ends: whoever waits for it is told.
fn finish<A: Arch>(p: &'static Process<A>, task: &mut Task, code: i32) {
    // From here on the signals of the process are for the others.
    signals::node_mask(!0);
    plugins::ends();
    // While the handlers know this thread: the address may be of nothing.
    if task.clear != 0 && sys::write(task.clear, 0u32) {
        sys::wake(task.clear);
    }
    NOW.set((0, 0));
    let left = p.threads.fetch_sub(1, Ordering::AcqRel) - 1;
    if left == 0 {
        end(p, code);
    }
    if task.first {
        // SAFETY: it ends only this thread, whose stack stays; the process goes on with the others, as in Linux.
        unsafe { sys::quick(libc::SYS_exit, [code as u64, 0, 0, 0, 0, 0]) };
    }
}

/// The end of the program, by itself.
pub fn end<A: Arch>(p: &'static Process<A>, code: i32) -> ! {
    plugins::end(p);
    counts(p);
    debug::ends(Ok(code));
    sys::leave(code)
}

fn counts<A: Arch>(p: &Process<A>) {
    if p.line.counts {
        let c = p.engine.counts();
        eprintln!("translated: {} regions, {} instructions, {} bytes, {} us, {} jumps out", c.regions, c.instructions, c.bytes, c.time.as_micros(), c.jumps);
    }
}

/// What a new thread is asked for.
pub struct New {
    pub stack: u64,
    pub pointer: Option<u64>,
    /// Where to write its number: for the father, for the child, and at the end.
    pub numbers: [u64; 3],
}

/// `clone` with everything shared.
pub fn new_thread<A: Arch>(p: &'static Process<A>, task: &Task, s: &State, new: New) -> i64 {
    let no = -(libc::EAGAIN as i64);
    let Ok(mut thread) = Thread::new() else { return no };
    thread.copy_from(s);
    let st = thread.state();
    if new.stack != 0 {
        st.regs[A::STACK as usize] = new.stack;
    }
    if let Some(v) = new.pointer {
        A::thread_pointer(st, v);
    }
    A::answer(st, 0);
    let mask = task.mask;
    let (tell, told) = std::sync::mpsc::sync_channel(1);
    // Nothing for the guest may come to the new thread before it knows what it is.
    signals::node_mask(!0);
    p.threads.fetch_add(1, Ordering::AcqRel);
    let made = std::thread::Builder::new().stack_size(256 << 10).spawn(move || {
        let stack = signals::own_stack();
        let mut thread = thread;
        let mut task = Task::new(thread.pointer(), mask, false);
        let id = sys::thread_id();
        // That for the father too, as the kernel does before the new one runs: written after, it would go over the 0 of one that has ended already, and whoever waits for it would never know.
        for at in [new.numbers[0], new.numbers[1]] {
            if at != 0 {
                sys::write(at, id);
            }
        }
        task.clear = new.numbers[2];
        // The other one may have gone only if it was ended.
        let _ = tell.send(id);
        run(p, &mut task, &mut thread);
        signals::no_stack(stack);
    });
    let r = match made {
        Ok(_) => told.recv().map_or(no, i64::from),
        Err(_) => {
            p.threads.fetch_sub(1, Ordering::AcqRel);
            no
        }
    };
    signals::node_mask(mask);
    r
}

/// The bytes of a list of texts, each with its 0.
pub fn joined(texts: &[OsString]) -> Vec<u8> {
    texts.iter().cloned().flat_map(|t| [t.into_vec(), vec![0]].concat()).collect()
}
