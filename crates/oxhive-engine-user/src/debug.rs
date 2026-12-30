// Spec: docs/engine-specs/linux-user.md, "Debugger"
// Public: "Debugging with GDB", appendix E, "The GDB Remote Serial Protocol", and appendix G, "Target Descriptions"
//! A debugger that comes by a socket. **It rules the program, and with it all that its user can do**: so a port is only of this node (127.0.0.1), and whoever wants it from outside brings it by a tunnel.
//!
//! When something has to be told, the thread that it happened to takes all the others out of the code of the guest ([`oxhive_engine_translate::Engine::alone`]) and answers the debugger until it says to go on. While the program runs, a thread of ours waits for the
//! debugger to ask for a stop. Points where to stop are not written in the memory of the guest: the translation ends there.
#![allow(unsafe_code)]
use crate::arch::Arch;
use crate::process::Process;
use crate::{calls, signals, sys};
use oxhive_engine_translate::state::State;
use std::collections::HashSet;
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::FileExt;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};

/// What is asked of the process, whatever its architecture is.
trait Inside: Sync {
    fn alone(&self, what: &mut dyn FnMut());
    fn states(&self) -> Vec<(usize, i32)>;
    /// Where to stop; if only one instruction is to be done, where it is; and the only state that runs, or 0.
    fn halt(&self, at: &HashSet<u64>, step: Option<u64>, only: usize);
    fn registers(&self) -> usize;
    fn register(&self, s: &State, n: usize) -> Vec<u8>;
    fn set_register(&self, s: &mut State, n: usize, v: &[u8]);
    fn described(&self) -> String;
    fn auxv(&self) -> &[u8];
    fn program(&self) -> &[u8];
    fn made(&self, what: &[u8]) -> Option<Vec<u8>>;
    /// How much of this is of the guest, from its beginning on.
    fn of_guest(&self, at: u64, len: u64) -> u64;
}

impl<A: Arch> Inside for Process<A> {
    fn alone(&self, what: &mut dyn FnMut()) {
        self.engine.alone(signals::out_of_there, what);
    }
    fn states(&self) -> Vec<(usize, i32)> {
        self.engine.states()
    }
    fn halt(&self, at: &HashSet<u64>, step: Option<u64>, only: usize) {
        self.engine.halt(at, step, only);
    }
    fn registers(&self) -> usize {
        A::REGISTERS.len()
    }
    fn register(&self, s: &State, n: usize) -> Vec<u8> {
        let mut v = Vec::new();
        A::register(s, n, &mut v);
        v
    }
    fn set_register(&self, s: &mut State, n: usize, v: &[u8]) {
        A::set_register(s, n, v);
    }
    fn described(&self) -> String {
        let mut t = format!("<?xml version=\"1.0\"?><!DOCTYPE target SYSTEM \"gdb-target.dtd\"><target version=\"1.0\"><architecture>{}</architecture>", A::GDB);
        let mut group = "";
        // SAFETY: numbers, all of which may be 0; it is as large as the tables of jumps are, so it does not go in the stack.
        let blank = unsafe { Box::<State>::new_zeroed().assume_init() };
        for (n, r) in A::REGISTERS.iter().enumerate() {
            if r.group != group {
                if !group.is_empty() {
                    t += "</feature>";
                }
                t += &format!("<feature name=\"{}\">", r.group);
                group = r.group;
            }
            let bytes = self.register(&blank, n).len();
            let kind = match (bytes, r.name) {
                (10, _) => "i387_ext",
                (16, _) => "uint128",
                (_, "pc" | "rip" | "eip") => "code_ptr",
                (_, "sp" | "rsp" | "esp") => "data_ptr",
                _ => "int",
            };
            t += &format!("<reg name=\"{}\" bitsize=\"{}\" type=\"{kind}\" regnum=\"{n}\"/>", r.name, bytes * 8);
        }
        t + "</feature></target>"
    }
    fn auxv(&self) -> &[u8] {
        &self.auxv
    }
    fn program(&self) -> &[u8] {
        self.program.as_bytes()
    }
    fn made(&self, what: &[u8]) -> Option<Vec<u8>> {
        calls::made(self, what)
    }
    fn of_guest(&self, at: u64, len: u64) -> u64 {
        let end = at.saturating_add(len);
        let hole = self.maps.lock().holes(at, end).first().map_or(end, |h| h.0);
        hole - at
    }
}

/// Which calls to the system it wants to know of.
#[derive(Default, PartialEq)]
enum Calls {
    #[default]
    None,
    All,
    These(Vec<i64>),
}

struct Session {
    way: File,
    ack: bool,
    /// What the debugger said that it knows.
    many: bool,
    forks: bool,
    soft: bool,
    /// The thread that it asks about.
    now: i32,
    at: HashSet<u64>,
    calls: Calls,
    /// Signals that it does not want to know of.
    pass: HashSet<i32>,
    /// What was said the last time.
    last: String,
    info: Option<[u8; 128]>,
    /// The son that has just been made, and how it is told whose it is.
    child: Option<(i32, OwnedFd)>,
    files: Vec<Option<Vec<u8>>>,
}

enum Go {
    /// With a signal, and only one thread.
    On { signal: i32, only: Option<i32> },
    Step { signal: i32, thread: i32 },
    /// It does not want to know any more.
    Free,
}

enum Did {
    Say(Vec<u8>),
    Go(Go),
}

static ON: AtomicBool = AtomicBool::new(false);
static PROCESS: OnceLock<&'static dyn Inside> = OnceLock::new();
static SESSION: Mutex<Option<Session>> = Mutex::new(None);
/// The state that does one instruction, or 0; and the only one that runs.
static STEPS: AtomicUsize = AtomicUsize::new(0);
static ONLY: AtomicUsize = AtomicUsize::new(0);

fn session() -> MutexGuard<'static, Option<Session>> {
    SESSION.lock().unwrap_or_else(|e| e.into_inner())
}

/// Nobody has it while it lasts: for `fork`.
pub fn still() -> impl Sized {
    session()
}

pub fn on() -> bool {
    ON.load(Ordering::Acquire)
}

/// The numbers that the debugger gives to the signals.
const NUMBERS: [i32; 32] = [0, 1, 2, 3, 4, 5, 6, 10, 8, 9, 30, 11, 31, 13, 14, 15, 0, 20, 19, 17, 18, 21, 22, 16, 24, 25, 26, 27, 28, 23, 32, 12];

fn to_gdb(n: i32) -> i32 {
    match n {
        0..32 => NUMBERS[n as usize],
        32 => 77,
        64 => 78,
        _ => n + 12,
    }
}

fn from_gdb(n: i32) -> i32 {
    (1..=64).find(|k| n != 0 && to_gdb(*k) == n).unwrap_or(0)
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

fn bytes(t: &str) -> Option<Vec<u8>> {
    let t = t.as_bytes();
    let of = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    t.len().is_multiple_of(2).then(|| t.chunks(2).map(|p| Some(of(p[0])? << 4 | of(p[1])?)).collect())?
}

fn number(t: &str) -> Option<u64> {
    u64::from_str_radix(t, 16).ok()
}

/// `pP.T`, `T`, `-1`: the process and the thread.
fn who(t: &str) -> Option<(i64, i64)> {
    let one = |t: &str| if t == "-1" { Some(-1) } else { number(t).map(|n| n as i64) };
    match t.strip_prefix('p') {
        Some(t) => match t.split_once('.') {
            Some((p, t)) => Some((one(p)?, one(t)?)),
            None => Some((one(t)?, -1)),
        },
        None => Some((0, one(t)?)),
    }
}

fn pid() -> i32 {
    std::process::id() as i32
}

// ---------------------------------------------------------------- the beginning

/// What `-g` says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asks {
    pub path: String,
    pub waits: bool,
}

pub fn asks(text: &str) -> Result<Asks, String> {
    let how = "Usage: -g {port|path}[,suspend={y|n}]";
    let mut a = Asks { path: String::new(), waits: true };
    for (i, part) in text.split(',').enumerate() {
        match part.split_once('=') {
            Some(("suspend", v)) => {
                a.waits = match v {
                    "y" | "on" | "yes" | "true" => true,
                    "n" | "off" | "no" | "false" => false,
                    _ => return Err(format!("gdbstub: missing \"suspend\" option value\n{how}")),
                }
            }
            None if part == "suspend" => return Err(format!("gdbstub: missing \"suspend\" option value\n{how}")),
            None if i == 0 => a.path = part.into(),
            _ => return Err(format!("gdbstub: unknown option \"{part}\"\n{how}")),
        }
    }
    if a.path.is_empty() { Err(format!("gdbstub: port or path not specified\n{how}")) } else { Ok(a) }
}

/// Opens the door, and if it was asked for waits for somebody to come.
pub fn open<A: Arch>(p: &'static Process<A>, asks: &Asks) -> Result<(), String> {
    let _ = PROCESS.set(p);
    let door: OwnedFd = if let Ok(port) = asks.path.parse::<u16>() {
        std::net::TcpListener::bind(("127.0.0.1", port)).map_err(|e| format!("gdbstub: could not open the port {port}: {e}"))?.into()
    } else {
        let path = asks.path.replace("%d", &pid().to_string());
        // One that an earlier program left. Nothing else is taken away.
        if std::fs::symlink_metadata(&path).is_ok_and(|m| std::os::unix::fs::FileTypeExt::is_socket(&m.file_type())) {
            let _ = std::fs::remove_file(&path);
        }
        std::os::unix::net::UnixListener::bind(&path).map_err(|e| format!("gdbstub: could not open {path}: {e}"))?.into()
    };
    if asks.waits {
        let way = accept(&door).ok_or("gdbstub: failed to accept connection")?;
        began(way);
        watch(None);
    } else {
        watch(Some(door));
    }
    Ok(())
}

fn accept(door: &OwnedFd) -> Option<File> {
    loop {
        // SAFETY: it gives a number, that is only ours; whoever runs after an `exec` does not have it.
        let r = unsafe { libc::accept4(door.as_raw_fd(), std::ptr::null_mut(), std::ptr::null_mut(), libc::SOCK_CLOEXEC) };
        if r >= 0 {
            let yes = 1i32;
            // SAFETY: a number of 4 bytes that is there; in one that is not of TCP it does nothing. The file is ours.
            unsafe {
                libc::setsockopt(r, libc::IPPROTO_TCP, libc::TCP_NODELAY, (&raw const yes).cast(), 4);
                return Some(File::from_raw_fd(r));
            }
        }
        if std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) {
            return None;
        }
    }
}

fn began(way: File) {
    let last = format!("T05thread:p{0:x}.{0:x};", pid());
    *session() = Some(Session { way, ack: true, many: false, forks: false, soft: false, now: pid(), at: HashSet::new(), calls: Calls::None, pass: HashSet::new(), last, info: None, child: None, files: Vec::new() });
    ON.store(true, Ordering::Release);
}

/// The thread that waits for the debugger to ask for a stop while the program runs; before that, for it to come.
fn watch(door: Option<OwnedFd>) {
    let run = move || {
        let mut comes = false;
        if let Some(d) = door {
            let Some(way) = accept(&d) else { return };
            began(way);
            comes = true;
        }
        let Some(p) = PROCESS.get() else { return };
        while on() {
            let Some(way) = session().as_ref().map(|s| s.way.as_raw_fd()) else { return };
            let mut f = libc::pollfd { fd: way, events: libc::POLLIN, revents: 0 };
            // SAFETY: one structure that is there.
            if !comes && unsafe { libc::poll(&mut f, 1, 100) } <= 0 {
                continue;
            }
            p.alone(&mut || {
                let mut held = session();
                let Some(s) = held.as_mut() else { return };
                let mut b = [0u8];
                // SAFETY: one byte that is there. The way is open while the session is.
                let n = unsafe { libc::recv(way, b.as_mut_ptr().cast(), 1, libc::MSG_PEEK | libc::MSG_DONTWAIT) };
                let thread = p.states().first().map_or(pid(), |s| s.1);
                let go = match (n, b[0]) {
                    // Nobody is there any more: the program goes on.
                    (0, _) => Go::Free,
                    _ if comes => {
                        s.now = thread;
                        serve(*p, s)
                    }
                    (1, 3) => {
                        let _ = s.way.read(&mut b);
                        s.tell(thread, 2, "");
                        serve(*p, s)
                    }
                    (1, b'+' | b'-') => {
                        let _ = s.way.read(&mut b);
                        return;
                    }
                    (1, _) => serve(*p, s),
                    _ => return,
                };
                let signal = if let Go::On { signal, .. } | Go::Step { signal, .. } = go { signal } else { 0 };
                goes(*p, &mut held, go);
                sends(thread, signal);
            });
            comes = false;
        }
    };
    // Nothing for the guest may come to it.
    let old = signals::first_mask();
    signals::node_mask(!0);
    if std::thread::Builder::new().stack_size(1 << 20).spawn(run).is_err() {
        eprintln!("gdbstub: nobody can wait for the debugger");
    }
    signals::node_mask(old);
}

// ---------------------------------------------------------------- what happens

/// What a thread stops for.
pub enum Stop {
    First,
    /// A point where to stop, or one instruction that was done.
    Break,
    Step,
    Signal(i32, [u8; 128]),
    Enter(i64),
    Return(i64),
    Fork(i32, OwnedFd),
    /// The debugger is of this process from now on.
    Son,
}

/// The debugger wants the guest to go on with a signal that did not come: as if somebody sent it, so that it waits if it is blocked.
fn sends(thread: i32, signal: i32) {
    if signal != 0 {
        // SAFETY: a signal for a thread of this process.
        unsafe { libc::syscall(libc::SYS_tgkill, pid(), thread, signal) };
    }
}

/// Tells it, and waits until the debugger says to go on. The signal for the guest, or 0.
pub fn stop(state: *mut State, what: Stop) -> i32 {
    let as_it_came = if let Stop::Signal(n, _) = what { n } else { 0 };
    let Some(p) = PROCESS.get().filter(|_| on()) else { return as_it_came };
    let me = sys::thread_id();
    let mut what = Some(what);
    let mut signal = as_it_came;
    while what.is_some() {
        // Another one goes first.
        while on() && ![0, state as usize].contains(&ONLY.load(Ordering::Acquire)) {
            std::thread::sleep(std::time::Duration::from_micros(200));
        }
        p.alone(&mut || {
            if on() && ![0, state as usize].contains(&ONLY.load(Ordering::Acquire)) {
                return;
            }
            let Some(what) = what.take() else { return };
            let mut held = session();
            let Some(s) = held.as_mut() else {
                if let Stop::Fork(_, way) = what {
                    let _ = File::from(way).write(b"d");
                }
                return;
            };
            // SAFETY: the state is of the thread that calls.
            let pc = unsafe { (*state).pc };
            match what {
                Stop::First => s.now = me,
                Stop::Son => {
                    s.last = format!("T05{}", s.thread(me));
                    s.now = me;
                    s.child = None;
                }
                // It may have been taken away while this one waited.
                Stop::Break if !s.at.contains(&pc) => return,
                Stop::Break if s.soft => s.tell(me, 5, "swbreak:;"),
                Stop::Break | Stop::Step => s.tell(me, 5, ""),
                Stop::Signal(n, _) if s.pass.contains(&n) => return,
                Stop::Signal(n, info) => {
                    s.info = Some(info);
                    s.tell(me, to_gdb(n), "");
                }
                Stop::Enter(n) => s.tell(me, 5, &format!("syscall_entry:{n:x};")),
                Stop::Return(n) => s.tell(me, 5, &format!("syscall_return:{n:x};")),
                Stop::Fork(child, way) => {
                    if !s.forks {
                        let _ = File::from(way).write(b"d");
                        return;
                    }
                    s.child = Some((child, way));
                    s.tell(me, 5, &format!("fork:p{child:x}.{child:x};"));
                }
            }
            let go = serve(*p, s);
            signal = match go {
                Go::On { signal, .. } | Go::Step { signal, .. } => signal,
                Go::Free => as_it_came,
            };
            goes(*p, &mut held, go);
        });
    }
    if as_it_came == 0 {
        sends(me, signal);
        return 0;
    }
    signal
}

/// Whether the thread was told to do only one instruction, and it is a call to the system: the others go on meanwhile, for it may wait for them.
pub fn steps_a_call(state: *mut State) -> bool {
    if STEPS.load(Ordering::Acquire) != state as usize {
        return false;
    }
    if let Some(p) = PROCESS.get() {
        p.alone(&mut || {
            if let Some(s) = session().as_mut() {
                resume(*p, s, None, 0);
            }
        });
    }
    true
}

pub fn catches(n: i64) -> bool {
    session().as_ref().is_some_and(|s| match &s.calls {
        Calls::None => false,
        Calls::All => true,
        Calls::These(v) => v.contains(&n),
    })
}

/// The end of the program, by itself or by a signal.
pub fn ends(code: Result<i32, i32>) {
    if on()
        && let Some(s) = session().as_mut()
    {
        let t = match code {
            Ok(n) => format!("W{:02x}", n & 0xff),
            Err(n) => format!("X{:02x}", to_gdb(n)),
        };
        s.say(if s.many { format!("{t};process:{:x}", pid()) } else { t }.as_bytes());
    }
}

/// Before a `fork`: how the father says to the son whose it is.
pub fn pair() -> Option<[OwnedFd; 2]> {
    let mut f = [0i32; 2];
    // SAFETY: it writes two numbers, that are only ours.
    unsafe {
        if !on() || libc::pipe2(f.as_mut_ptr(), libc::O_CLOEXEC) != 0 {
            return None;
        }
        Some([OwnedFd::from_raw_fd(f[0]), OwnedFd::from_raw_fd(f[1])])
    }
}

/// In the son: it waits to know whether the debugger is its own.
pub fn son(state: *mut State, way: OwnedFd) {
    STEPS.store(0, Ordering::Release);
    ONLY.store(0, Ordering::Release);
    let mut b = [0u8];
    if File::from(way).read(&mut b).is_ok_and(|n| n == 1) && b[0] == b'k' {
        watch(None);
        stop(state, Stop::Son);
    } else if let Some(p) = PROCESS.get() {
        p.alone(&mut || goes(*p, &mut session(), Go::Free));
    }
}

/// Does what the debugger said.
fn goes(p: &dyn Inside, held: &mut Option<Session>, go: Go) {
    let Some(s) = held.as_mut() else { return };
    if let Some((_, way)) = s.child.take() {
        let _ = File::from(way).write(b"d");
    }
    let state = |thread: i32| p.states().iter().find(|s| s.1 == thread).map_or(0, |s| s.0);
    match go {
        Go::On { only, .. } => resume(p, s, None, only.map_or(0, state)),
        Go::Step { thread, .. } => {
            let one = state(thread);
            // SAFETY: the state of a thread that is not running, that takes it away from the list before it ends.
            let pc = (one != 0).then(|| unsafe { (*(one as *const State)).pc });
            resume(p, s, pc, one);
        }
        Go::Free => {
            s.at.clear();
            resume(p, s, None, 0);
            ON.store(false, Ordering::Release);
            *held = None;
        }
    }
}

fn resume(p: &dyn Inside, s: &Session, step: Option<u64>, only: usize) {
    STEPS.store(if step.is_some() { only } else { 0 }, Ordering::Release);
    ONLY.store(only, Ordering::Release);
    p.halt(&s.at, step, only);
}

// ---------------------------------------------------------------- the talk

impl Session {
    fn thread(&self, t: i32) -> String {
        format!("thread:{};", self.id(pid(), t))
    }

    fn id(&self, p: i32, t: i32) -> String {
        if self.many { format!("p{p:x}.{t:x}") } else { format!("{t:x}") }
    }

    fn tell(&mut self, thread: i32, signal: i32, more: &str) {
        self.now = thread;
        self.last = format!("T{signal:02x}{}{more}", self.thread(thread));
        let t = self.last.clone();
        self.say(t.as_bytes());
    }

    /// Sends one, and waits for it to be taken if that is how they talk. If nobody is there, the next one that is waited for says so.
    fn say(&mut self, what: &[u8]) {
        let mut b = vec![b'$'];
        for c in what {
            if matches!(c, b'$' | b'#' | b'}' | b'*') {
                b.extend([b'}', c ^ 0x20]);
            } else {
                b.push(*c);
            }
        }
        let sum = b[1..].iter().fold(0u8, |s, c| s.wrapping_add(*c));
        b.extend(format!("#{sum:02x}").bytes());
        for _ in 0..8 {
            if self.way.write_all(&b).is_err() || !self.ack {
                return;
            }
            loop {
                match self.byte() {
                    Some(b'-') => break,
                    Some(b'+') | None => return,
                    _ => {}
                }
            }
        }
    }

    fn byte(&mut self) -> Option<u8> {
        let mut b = [0];
        loop {
            match self.way.read(&mut b) {
                Ok(1) => return Some(b[0]),
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                _ => return None,
            }
        }
    }

    /// The next thing that it asks for.
    fn hear(&mut self) -> Option<Vec<u8>> {
        loop {
            while self.byte()? != b'$' {}
            let (mut v, mut sum) = (Vec::new(), 0u8);
            loop {
                let c = self.byte()?;
                if c == b'#' {
                    break;
                }
                sum = sum.wrapping_add(c);
                if c == b'}' {
                    let c = self.byte()?;
                    sum = sum.wrapping_add(c);
                    v.push(c ^ 0x20);
                } else {
                    v.push(c);
                }
                if v.len() > 1 << 20 {
                    return None;
                }
            }
            let told = [self.byte()?, self.byte()?];
            if !self.ack {
                return Some(v);
            }
            let good = std::str::from_utf8(&told).ok().and_then(number) == Some(sum as u64);
            let _ = self.way.write_all(if good { b"+" } else { b"-" });
            if good {
                return Some(v);
            }
        }
    }
}

fn serve(p: &dyn Inside, s: &mut Session) -> Go {
    loop {
        let Some(asked) = s.hear() else { return Go::Free };
        match answer(p, s, &asked) {
            Did::Say(v) => {
                s.say(&v);
                if asked == b"QStartNoAckMode" {
                    s.ack = false;
                }
            }
            Did::Go(g) => return g,
        }
    }
}

fn say(t: impl Into<String>) -> Did {
    Did::Say(t.into().into_bytes())
}

/// A part of something: `offset,length`.
fn part(of: &[u8], how: &str) -> Did {
    let Some((at, len)) = how.split_once(',').and_then(|(a, l)| Some((number(a)? as usize, number(l)? as usize))) else { return say("E22") };
    if at > of.len() {
        return say("E01");
    }
    let end = at.saturating_add(len.min(1 << 16)).min(of.len());
    let mut v = vec![if end == of.len() { b'l' } else { b'm' }];
    v.extend(&of[at..end]);
    Did::Say(v)
}

/// The memory, as the kernel lets the process see its own: also what its program cannot touch.
fn memory(p: &dyn Inside, at: u64, len: u64) -> Option<Vec<u8>> {
    let len = p.of_guest(at, len.min(1 << 16));
    let mut v = vec![0; len as usize];
    if len == 0 {
        return None;
    }
    let mut n = File::open("/proc/self/mem").and_then(|f| f.read_at(&mut v, at)).unwrap_or(0);
    if n == 0 {
        n = sys::read_bytes(at, &mut v);
    }
    v.truncate(n);
    (n != 0).then_some(v)
}

fn put_memory(p: &dyn Inside, s: &Session, at: u64, v: &[u8]) -> Did {
    if v.is_empty() {
        return say("OK");
    }
    if p.of_guest(at, v.len() as u64) != v.len() as u64 {
        return say("E14");
    }
    let done = File::options().write(true).open("/proc/self/mem").and_then(|f| f.write_all_at(v, at)).is_ok() || sys::write_bytes(at, v);
    // What was translated from it is not good any more.
    p.halt(&s.at, None, 0);
    say(if done { "OK" } else { "E14" })
}

fn answer(p: &dyn Inside, s: &mut Session, asked: &[u8]) -> Did {
    // Only what is written in memory may be anything.
    if asked.first() == Some(&b'X') {
        let Some(k) = asked.iter().position(|c| *c == b':') else { return say("E22") };
        let at = std::str::from_utf8(&asked[1..k]).ok().and_then(|t| number(t.split(',').next()?));
        return at.map_or_else(|| say("E22"), |a| put_memory(p, s, a, &asked[k + 1..]));
    }
    let Ok(t) = std::str::from_utf8(asked) else { return say("") };
    let bad = || say("E22");
    let Some(first) = t.chars().next() else { return say("") };
    let rest = &t[first.len_utf8()..];
    let state = |thread: i32| p.states().iter().find(|s| s.1 == thread).map(|s| s.0 as *mut State);
    // SAFETY: nobody is in the code of the guest, and each thread takes its state away from the list, with its lock, before it goes.
    let here = || state(s.now).map(|s| unsafe { &mut *s });
    let whole = |v: Option<(i64, i64)>| v.map(|v| v.1 as i32).filter(|t| *t > 0);
    match first {
        '?' => say(s.last.clone()),
        'c' | 's' => Did::Go(if first == 's' { Go::Step { signal: 0, thread: s.now } } else { Go::On { signal: 0, only: None } }),
        'C' | 'S' => {
            let signal = from_gdb(rest.split(';').next().and_then(number).unwrap_or(0) as i32);
            Did::Go(if first == 'S' { Go::Step { signal, thread: s.now } } else { Go::On { signal, only: None } })
        }
        'k' => signals::kill(libc::SIGKILL),
        'D' => {
            let of = rest.strip_prefix(';').and_then(number).unwrap_or(pid() as u64) as i32;
            match s.child.take() {
                Some((child, way)) => {
                    let mine = of != child;
                    s.say(b"OK");
                    let _ = File::from(way).write(if mine { b"k" } else { b"d" });
                    if mine {
                        // From here on it is the son who listens.
                        return Did::Go(Go::Free);
                    }
                    // Said already: nothing more until the next one.
                    s.hear().map_or(Did::Go(Go::Free), |next| answer(p, s, &next))
                }
                None => {
                    s.say(b"OK");
                    Did::Go(Go::Free)
                }
            }
        }
        'H' => {
            let Some((of, t)) = rest.get(1..).and_then(who) else { return bad() };
            if s.child.as_ref().is_some_and(|c| c.0 as i64 == of) || t <= 0 {
                return say("OK");
            }
            if state(t as i32).is_none() {
                return bad();
            }
            if rest.starts_with('g') {
                s.now = t as i32;
            }
            say("OK")
        }
        'T' => {
            let of = who(rest);
            let there = whole(of).is_some_and(|t| state(t).is_some()) || of.is_some_and(|w| s.child.as_ref().is_some_and(|c| c.0 as i64 == w.0));
            say(if there { "OK" } else { "E22" })
        }
        'g' => here().map_or_else(bad, |st| say((0..p.registers()).map(|n| hex(&p.register(st, n))).collect::<String>())),
        'G' => {
            let (Some(v), Some(st)) = (bytes(rest), here()) else { return bad() };
            let mut at = 0;
            for n in 0..p.registers() {
                let len = p.register(st, n).len();
                let Some(b) = v.get(at..at + len) else { break };
                p.set_register(st, n, b);
                at += len;
            }
            say("OK")
        }
        'p' => {
            let (Some(n), Some(st)) = (number(rest), here()) else { return bad() };
            if n < p.registers() as u64 { say(hex(&p.register(st, n as usize))) } else { bad() }
        }
        'P' => {
            let v = rest.split_once('=').and_then(|(n, v)| Some((number(n)? as usize, bytes(v)?)));
            let (Some((n, v)), Some(st)) = (v, here()) else { return bad() };
            if n >= p.registers() || p.register(st, n).len() != v.len() {
                return bad();
            }
            p.set_register(st, n, &v);
            say("OK")
        }
        'm' => {
            let v = rest.split_once(',').and_then(|(a, l)| memory(p, number(a)?, number(l)?));
            v.map_or_else(|| say("E14"), |v| say(hex(&v)))
        }
        'M' => {
            let v = rest.split_once(':').and_then(|(w, v)| Some((number(w.split(',').next()?)?, bytes(v)?)));
            v.map_or_else(bad, |(at, v)| put_memory(p, s, at, &v))
        }
        'Z' | 'z' => {
            let mut w = rest.split([',', ';']);
            if !matches!(w.next(), Some("0" | "1")) {
                return say("");
            }
            let Some(at) = w.next().and_then(number) else { return bad() };
            if first == 'Z' {
                s.at.insert(at);
            } else {
                s.at.remove(&at);
            }
            say("OK")
        }
        'v' => word(p, s, t),
        'q' | 'Q' => question(p, s, t),
        _ => say(""),
    }
}

fn word(p: &dyn Inside, s: &mut Session, t: &str) -> Did {
    if t == "vCont?" {
        return say("vCont;c;C;s;S");
    }
    if let Some(all) = t.strip_prefix("vCont;") {
        let (mut signal, mut step, mut only, mut any) = (0, None, None, false);
        for a in all.split(';') {
            let (what, of) = a.split_once(':').map_or((a, None), |(w, t)| (w, who(t)));
            let thread = of.map(|w| w.1 as i32).filter(|t| *t > 0);
            let n = what.get(1..).and_then(number).map_or(0, |n| from_gdb(n as i32));
            if n != 0 && thread.is_none_or(|t| t == s.now) {
                signal = n;
            }
            match (&what[..what.len().min(1)], thread) {
                ("s" | "S", _) if step.is_none() && !any => step = Some(thread.unwrap_or(s.now)),
                ("c" | "C", Some(t)) => only = Some(t),
                _ => any = true,
            }
        }
        return Did::Go(match step {
            Some(thread) => Go::Step { signal, thread },
            None => Go::On { signal, only: only.filter(|_| !any) },
        });
    }
    if t.starts_with("vKill") {
        s.say(b"OK");
        signals::kill(libc::SIGKILL)
    }
    let Some(file) = t.strip_prefix("vFile:") else { return say("") };
    let (what, args) = file.split_once(':').unwrap_or((file, ""));
    let args: Vec<&str> = args.split(',').collect();
    let no = |e: i32| say(format!("F-1,{e:x}"));
    match what {
        "setfs" => say("F0"),
        "open" => {
            let Some(path) = args.first().and_then(|a| bytes(a)) else { return no(22) };
            // Only to be read: what this gives is for looking.
            if args.get(1).and_then(|f| number(f)).unwrap_or(0) & 3 != 0 {
                return no(13);
            }
            let own = [b"/proc/self/".to_vec(), format!("/proc/{}/", pid()).into_bytes()].iter().find_map(|h| path.strip_prefix(h.as_slice()).map(<[u8]>::to_vec));
            let made = own.and_then(|w| if w == b"exe" { std::fs::read(std::ffi::OsStr::from_bytes(p.program())).ok() } else { p.made(&w) });
            let Some(v) = made.or_else(|| std::fs::read(std::ffi::OsStr::from_bytes(&path)).ok()) else { return no(2) };
            let k = s.files.iter().position(Option::is_none).unwrap_or(s.files.len());
            if k == s.files.len() {
                s.files.push(None);
            }
            s.files[k] = Some(v);
            say(format!("F{k:x}"))
        }
        "pread" => {
            let n = |i: usize| args.get(i).and_then(|a| number(a)).map(|n| n as usize);
            let (Some(f), Some(len), Some(at)) = (n(0), n(1), n(2)) else { return no(22) };
            let Some(Some(v)) = s.files.get(f) else { return no(9) };
            let from = at.min(v.len());
            let b = &v[from..from.saturating_add(len.min(1 << 16)).min(v.len())];
            let mut r = format!("F{:x};", b.len()).into_bytes();
            r.extend(b);
            Did::Say(r)
        }
        "close" => match args.first().and_then(|a| number(a)).and_then(|f| s.files.get_mut(f as usize)) {
            Some(f @ Some(_)) => {
                *f = None;
                say("F0")
            }
            _ => no(9),
        },
        "readlink" => {
            let Some(path) = args.first().and_then(|a| bytes(a)) else { return no(22) };
            let own = path == b"/proc/self/exe" || path == format!("/proc/{}/exe", pid()).as_bytes();
            let to = if own { Some(p.program().to_vec()) } else { std::fs::read_link(std::ffi::OsStr::from_bytes(&path)).ok().map(|p| p.as_os_str().as_bytes().to_vec()) };
            let Some(to) = to else { return no(2) };
            let mut r = format!("F{:x};", to.len()).into_bytes();
            r.extend(to);
            Did::Say(r)
        }
        _ => say(""),
    }
}

fn question(p: &dyn Inside, s: &mut Session, t: &str) -> Did {
    if let Some(theirs) = t.strip_prefix("qSupported") {
        let has = |f: &str| theirs.trim_start_matches(':').split(';').any(|x| x == f);
        (s.many, s.forks, s.soft) = (has("multiprocess+"), has("fork-events+"), has("swbreak+"));
        // What was to be said now has another shape.
        if s.last.starts_with("T05thread:") && !s.last.contains(":;") {
            s.last = format!("T05{}", s.thread(s.now));
        }
        return say("PacketSize=10000;QStartNoAckMode+;multiprocess+;fork-events+;vfork-events+;swbreak+;vContSupported+;qXfer:features:read+;qXfer:auxv:read+;qXfer:siginfo:read+;qXfer:exec-file:read+;QCatchSyscalls+;QPassSignals+");
    }
    if let Some(x) = t.strip_prefix("qXfer:") {
        let w: Vec<&str> = x.splitn(4, ':').collect();
        let [what, "read", name, how] = w[..] else { return say("") };
        return match what {
            "features" if name == "target.xml" => part(p.described().as_bytes(), how),
            "features" => say("E00"),
            "auxv" => part(p.auxv(), how),
            "exec-file" => part(p.program(), how),
            "siginfo" => match &s.info {
                Some(i) => part(&i[..], how),
                None => say("E01"),
            },
            _ => say(""),
        };
    }
    if let Some(v) = t.strip_prefix("QCatchSyscalls:") {
        s.calls = match v.split_once(';') {
            Some(("1", list)) => Calls::These(list.split(';').filter_map(number).map(|n| n as i64).collect()),
            _ if v == "1" => Calls::All,
            _ => Calls::None,
        };
        return say("OK");
    }
    if let Some(v) = t.strip_prefix("QPassSignals:") {
        s.pass = v.split(';').filter_map(number).map(|n| from_gdb(n as i32)).collect();
        return say("OK");
    }
    match t.split(':').next().unwrap_or("") {
        "QStartNoAckMode" => say("OK"),
        "qC" => say(format!("QC{}", s.id(pid(), s.now))),
        "qAttached" => say("0"),
        "qSymbol" => say("OK"),
        "qfThreadInfo" => {
            let mut v: Vec<String> = p.states().iter().map(|(_, t)| s.id(pid(), *t)).collect();
            v.extend(s.child.as_ref().map(|c| s.id(c.0, c.0)));
            say(format!("m{}", v.join(",")))
        }
        "qsThreadInfo" => say("l"),
        _ => say(""),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_and_names() {
        assert_eq!((1..=64).map(|n| from_gdb(to_gdb(n))).filter(|n| *n == 0).count(), 1, "only SIGSTKFLT has none");
        assert_eq!((to_gdb(libc::SIGSEGV), to_gdb(libc::SIGCHLD), to_gdb(33), from_gdb(30)), (11, 20, 45, libc::SIGUSR1));
        assert_eq!((who("p1f.-1"), who("p2.3"), who("0"), who("px")), (Some((31, -1)), Some((2, 3)), Some((0, 0)), None));
        assert_eq!((bytes("00fF"), bytes("0"), bytes("0g")), (Some(vec![0, 255]), None, None));
    }

    #[test]
    fn what_the_line_says() {
        assert_eq!(asks("1234,suspend=n"), Ok(Asks { path: "1234".into(), waits: false }));
        assert_eq!(asks("/tmp/a%d"), Ok(Asks { path: "/tmp/a%d".into(), waits: true }));
        for (t, why) in [("1,suspend", "missing \"suspend\""), ("1,x=2", "unknown option \"x=2\""), ("suspend=n", "port or path not")] {
            assert!(asks(t).unwrap_err().contains(why));
        }
    }
}
