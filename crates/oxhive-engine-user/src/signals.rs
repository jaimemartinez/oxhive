// Spec: docs/engine-specs/linux-user.md
// Public: sigaction(2), signal(7), sigaltstack(2)
//! Signals: those that the node sends to this process are kept for the guest, and are given to it between two of its instructions. **The handler takes no lock, asks for no memory and uses no output of Rust**: it may have stopped this thread while it had any of them.
#![allow(unsafe_code)]
use crate::arch::Arch;
use crate::process::{Task, now};
use crate::{debug, sys};
use oxhive_engine_translate::signal::{Seen, came, fault};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

/// `stack_t`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Alt {
    pub at: u64,
    pub flags: i32,
    pub hole: i32,
    pub size: u64,
}
// SAFETY: numbers, and the hole has a name.
unsafe impl sys::Plain for Alt {}

pub const DISABLED: i32 = 2;

/// `struct sigaction` of the kernel, that is the same in x86-64 and in ARM64.
#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct Action {
    pub function: u64,
    pub flags: u64,
    pub back: u64,
    pub mask: u64,
}
// SAFETY: four numbers.
unsafe impl sys::Plain for Action {}

/// What is given to the guest.
pub struct Coming {
    pub number: i32,
    pub info: [u8; 128],
    pub function: u64,
    pub back: u64,
    /// The top of its stack for signals, if it goes there.
    pub stack: Option<u64>,
    pub alt: Alt,
    /// The one to go back to.
    pub mask: u64,
    pub error: u64,
    pub trap: u64,
    pub address: u64,
}

pub static ACTIONS: [Mutex<Action>; 65] = [const { Mutex::new(Action { function: 0, flags: 0, back: 0, mask: 0 }) }; 65];

/// Where our code to come back is, if the architecture has one.
pub static BACK: AtomicU64 = AtomicU64::new(0);

const NODEFER: u64 = 0x4000_0000;
const ONSTACK: u64 = 0x0800_0000;
const RESTART: u64 = 0x1000_0000;
const RESET: u64 = 0x8000_0000;
const RESTORER: u64 = 0x0400_0000;
const INFO: u64 = 4;

/// Those that the processor gives. They are always ours.
pub const OURS: [i32; 5] = [libc::SIGSEGV, libc::SIGBUS, libc::SIGILL, libc::SIGFPE, libc::SIGTRAP];

pub const fn bit(n: i32) -> u64 {
    1 << (n - 1)
}
pub const NEVER: u64 = bit(libc::SIGKILL) | bit(libc::SIGSTOP);

fn ours() -> u64 {
    OURS.iter().fold(0, |m, n| m | bit(*n))
}

/// Those that came and were not given yet. Who puts them is a handler of this same thread, so one at a time.
pub struct Waiting {
    of: [(i32, [u8; 128]); 64],
    first: AtomicU32,
    last: AtomicU32,
}

impl Waiting {
    /// In a new process nothing waits.
    pub fn empty(&mut self) {
        self.first.store(self.last.load(Ordering::Acquire), Ordering::Release);
    }
}

impl Default for Waiting {
    fn default() -> Self {
        Waiting { of: [(0, [0; 128]); 64], first: AtomicU32::new(0), last: AtomicU32::new(0) }
    }
}

std::arch::global_asm!(".globl oxhive_user_back", "oxhive_user_back:", "mov eax, 15", "syscall");
unsafe extern "C" {
    fn oxhive_user_back();
}

fn node_action(n: i32, function: u64, flags: u64) -> i64 {
    let a = Action { function, flags: flags | RESTORER, back: oxhive_user_back as *const () as u64, mask: !0 };
    // SAFETY: the structure of the kernel, with a function that is a handler, or 0 or 1.
    unsafe { sys::quick(libc::SYS_rt_sigaction, [n as u64, &raw const a as u64, 0, 8, 0, 0]) }
}

/// The mask that this thread has in the node: the guest's, but for those that the processor gives.
pub fn node_mask(mask: u64) {
    let m = mask & !ours();
    // SAFETY: a number of 8 bytes that is there while it runs.
    unsafe { sys::quick(libc::SYS_rt_sigprocmask, [libc::SIG_SETMASK as u64, &raw const m as u64, 0, 8, 0, 0]) };
}

pub fn first_mask() -> u64 {
    let mut m = 0u64;
    // SAFETY: it writes 8 bytes in `m`.
    unsafe { sys::quick(libc::SYS_rt_sigprocmask, [0, 0, &raw mut m as u64, 8, 0, 0]) };
    m
}

/// A stack for the handlers of this thread: that of the guest may be anything.
pub fn own_stack() -> Vec<u8> {
    const SIZE: usize = 256 << 10;
    let mut at = vec![0u8; SIZE];
    let s = libc::stack_t { ss_sp: at.as_mut_ptr().cast(), ss_flags: 0, ss_size: SIZE };
    // SAFETY: whoever has it gives it to `no_stack` before it goes away.
    unsafe { libc::sigaltstack(&s, std::ptr::null_mut()) };
    at
}

/// It is not used any more.
pub fn no_stack(at: Vec<u8>) {
    let s = libc::stack_t { ss_sp: std::ptr::null_mut(), ss_flags: libc::SS_DISABLE, ss_size: 0 };
    // SAFETY: only this thread's, that is not in a handler.
    unsafe { libc::sigaltstack(&s, std::ptr::null_mut()) };
    drop(at);
}

/// Nobody changes the actions while it lasts.
pub fn still() -> Vec<std::sync::MutexGuard<'static, Action>> {
    ACTIONS.iter().map(|a| a.lock().unwrap_or_else(|e| e.into_inner())).collect()
}

/// A fault of this program: it is told, and comes again when the handler returns, to end it.
///
/// # Safety
/// With what the kernel gave to the handler.
unsafe fn of_ours(n: i32, info: *const libc::siginfo_t, uc: *const libc::ucontext_t) {
    use std::io::Write;
    node_action(n, 0, 0);
    // SAFETY: what whoever calls says.
    let (ip, address) = unsafe { ((*uc).uc_mcontext.gregs[libc::REG_RIP as usize], (*info).si_addr() as u64) };
    let mut text = [0u8; 160];
    let mut left = &mut text[..];
    let _ = writeln!(left, "oxhive-engine-user: a fault of its own: signal {n} at {ip:#x}, address {address:#x}");
    let len = 160 - left.len();
    // SAFETY: as many bytes as there are. Not by the output of Rust, that has a lock.
    unsafe { sys::quick(libc::SYS_write, [2, text.as_ptr() as u64, len as u64, 0, 0, 0]) };
}

unsafe extern "C" fn handler<A: Arch>(n: i32, info: *mut libc::siginfo_t, uc: *mut libc::c_void) {
    let Some((p, task)) = now::<A>() else {
        // SAFETY: what the kernel gave.
        if OURS.contains(&n) && unsafe { (*info).si_code } > 0 {
            // SAFETY: the same.
            unsafe { of_ours(n, info, uc.cast()) };
        }
        return;
    };
    // SAFETY: the task is of this thread, that is stopped here, and it is only looked at by way of pointers; `info` and `uc` are what the kernel gave.
    unsafe {
        let s = (*task).state;
        if OURS.contains(&n) && (*info).si_code > 0 {
            if fault(&p.engine, n, info, uc, s) == Seen::Ours {
                of_ours(n, info, uc.cast());
            }
            return;
        }
        if n == libc::SIGTRAP && (*info).si_code == libc::SI_QUEUE && (*info).si_value().sival_ptr as u64 == OUT {
            came(&p.engine, uc, s);
            sys::unstick(&mut (*uc.cast::<libc::ucontext_t>()).uc_mcontext.gregs[libc::REG_RIP as usize]);
            return;
        }
        let w = &mut (*task).waiting;
        let last = w.last.load(Ordering::Relaxed);
        if last.wrapping_sub(w.first.load(Ordering::Relaxed)) < 64 {
            w.of[last as usize % 64] = (n, info.cast::<[u8; 128]>().read_unaligned());
            w.last.store(last.wrapping_add(1), Ordering::Release);
        }
        // Another one like it stays in the kernel until this is given, as it would if it had been given at once: `give_all` lets it come again.
        if !OURS.contains(&n) {
            let blocked = (&raw mut (*uc.cast::<libc::ucontext_t>()).uc_sigmask).cast::<u64>();
            *blocked |= bit(n);
        }
        came(&p.engine, uc, s);
        sys::unstick(&mut (*uc.cast::<libc::ucontext_t>()).uc_mcontext.gregs[libc::REG_RIP as usize]);
    }
}

/// What says that a signal is of [`out_of_there`].
const OUT: u64 = 0x6f78_6869_7665_2121;

/// Gives back to the kernel a signal that is blocked now, with all that it says. Whether it took it.
fn put_back(n: i32, info: &[u8; 128]) -> bool {
    // SAFETY: a structure of 128 bytes that the kernel made, for this same thread.
    unsafe { sys::quick(libc::SYS_rt_tgsigqueueinfo, [std::process::id() as u64, sys::thread_id() as u64, n as u64, info.as_ptr() as u64, 0, 0]) == 0 }
}

/// Makes a thread of this process come out of the code of the guest. Nothing is told to the guest.
pub fn out_of_there(thread: i32) {
    let mut i = [0u32; 32];
    i[0] = libc::SIGTRAP as u32;
    i[2] = libc::SI_QUEUE as u32;
    i[4] = std::process::id();
    i[6] = OUT as u32;
    i[7] = (OUT >> 32) as u32;
    // SAFETY: a structure of 128 bytes, for a thread of this process, whose handler knows it.
    unsafe { sys::quick(libc::SYS_rt_tgsigqueueinfo, [std::process::id() as u64, thread as u64, libc::SIGTRAP as u64, &raw const i as u64, 0, 0]) };
}

pub fn begin<A: Arch>() {
    // What was ignored stays so, and the guest sees it.
    for n in 1..=64 {
        let mut a = Action::default();
        // SAFETY: it writes the structure in `a`.
        unsafe { sys::quick(libc::SYS_rt_sigaction, [n as u64, 0, &raw mut a as u64, 8, 0, 0]) };
        if a.function == 1 && n != libc::SIGPIPE {
            ACTIONS[n as usize].lock().unwrap().function = 1;
        }
    }
    // Rust ignores this one when a program begins, and nobody asked it to.
    node_action(libc::SIGPIPE, 0, 0);
    for n in OURS {
        // `out_of_there` cuts nothing that waits.
        node_action(n, handler::<A> as *const () as u64, INFO | ONSTACK | RESTART);
    }
}

/// `rt_sigaction`.
pub fn action<A: Arch>(n: u64, new: u64, old: u64, size: u64) -> i64 {
    if size != 8 || n == 0 || n > 64 {
        return -(libc::EINVAL as i64);
    }
    let n = n as i32;
    // The memory of the guest is not touched with the lock.
    let x = match new {
        0 => None,
        _ => match sys::read::<Action>(new) {
            None => return -(libc::EFAULT as i64),
            _ if NEVER & bit(n) != 0 => return -(libc::EINVAL as i64),
            x => x,
        },
    };
    let mut a = ACTIONS[n as usize].lock().unwrap_or_else(|e| e.into_inner());
    let was = *a;
    if let Some(x) = x {
        *a = Action { mask: x.mask & !NEVER, ..x };
        if !OURS.contains(&n) {
            // Flags about children: not to be told when they stop, nor to wait for them.
            let f = if x.function > 1 { handler::<A> as *const () as u64 } else { x.function };
            node_action(n, f, INFO | ONSTACK | x.flags & 3);
        }
    }
    drop(a);
    if old != 0 && !sys::write(old, was) { -(libc::EFAULT as i64) } else { 0 }
}

/// `rt_sigprocmask`.
pub fn mask(task: &mut Task, how: u64, new: u64, old: u64, size: u64) -> i64 {
    if size != 8 {
        return -(libc::EINVAL as i64);
    }
    let was = task.mask;
    if new != 0 {
        let Some(m) = sys::read::<u64>(new) else { return -(libc::EFAULT as i64) };
        task.mask = match how as i32 {
            libc::SIG_BLOCK => was | m,
            libc::SIG_UNBLOCK => was & !m,
            libc::SIG_SETMASK => m,
            _ => return -(libc::EINVAL as i64),
        } & !NEVER;
        node_mask(task.mask);
    }
    if old != 0 && !sys::write(old, was) { -(libc::EFAULT as i64) } else { 0 }
}

/// `sigaltstack`.
pub fn alternative(task: &mut Task, sp: u64, new: u64, old: u64) -> i64 {
    let was = task.alt;
    let on = was.flags & DISABLED == 0 && (was.at..was.at + was.size).contains(&sp);
    if new != 0 {
        let Some(a) = sys::read::<Alt>(new) else { return -(libc::EFAULT as i64) };
        if on {
            return -(libc::EPERM as i64);
        }
        let kind = a.flags & 0x7fff_ffff;
        if !matches!(kind, 0..=2) {
            return -(libc::EINVAL as i64);
        }
        if kind != DISABLED && a.size < 2048 {
            return -(libc::ENOMEM as i64);
        }
        task.alt = if kind == DISABLED { Alt { at: 0, flags: DISABLED, hole: 0, size: 0 } } else { Alt { flags: 0, hole: 0, ..a } };
    }
    if old != 0 && !sys::write(old, Alt { flags: if on { 1 } else { was.flags }, ..was }) {
        return -(libc::EFAULT as i64);
    }
    0
}

/// What the processor says, in the form of `siginfo_t`.
pub fn told(n: i32, code: i32, address: u64) -> [u8; 128] {
    let mut i = [0; 128];
    i[..4].copy_from_slice(&n.to_le_bytes());
    i[8..12].copy_from_slice(&code.to_le_bytes());
    i[16..24].copy_from_slice(&address.to_le_bytes());
    i
}

fn name(n: i32) -> String {
    // SAFETY: it gives a text that stays.
    let t = unsafe { libc::strsignal(n) };
    if t.is_null() {
        return format!("Signal {n}");
    }
    // SAFETY: it ends in 0.
    unsafe { std::ffi::CStr::from_ptr(t) }.to_string_lossy().into_owned()
}

/// The program is ended by this same signal, so that whoever waits for it sees it.
pub fn kill(n: i32) -> ! {
    if matches!(n, libc::SIGABRT | libc::SIGFPE | libc::SIGILL | libc::SIGQUIT | libc::SIGSEGV | libc::SIGTRAP | libc::SIGBUS) {
        eprintln!("qemu: uncaught target signal {n} ({}) - core dumped", name(n));
    }
    // A core of this program would not be of use to anybody.
    let none = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: the action of the kernel, a limit and a signal to ourselves.
    unsafe {
        libc::setrlimit(libc::RLIMIT_CORE, &none);
        node_action(n, 0, 0);
        let m = !bit(n);
        sys::quick(libc::SYS_rt_sigprocmask, [libc::SIG_SETMASK as u64, &raw const m as u64, 0, 8, 0, 0]);
        libc::kill(libc::getpid(), n);
        libc::pause();
    }
    sys::leave(128 + n)
}

/// Gives this one to the guest: the registers are left at the beginning of its function. `by_processor`: it cannot be put off.
pub fn give<A: Arch>(task: &mut Task, mut n: i32, mut info: [u8; 128], by_processor: bool) {
    if debug::on() {
        match debug::stop(task.state, debug::Stop::Signal(n, info)) {
            0 => return,
            other if other != n => (n, info) = (other, told(other, 0, 0)),
            _ => {}
        }
    }
    let mut table = ACTIONS[n as usize].lock().unwrap_or_else(|e| e.into_inner());
    let a = *table;
    let held = by_processor && task.mask & bit(n) != 0;
    if a.function == 0 || held || (a.function == 1 && by_processor) {
        // Those whose action is nothing, or to stop, are done by the node and never come here.
        if matches!(n, libc::SIGCHLD | libc::SIGURG | libc::SIGWINCH | libc::SIGCONT) && !by_processor {
            return;
        }
        drop(table);
        debug::ends(Err(n));
        kill(n);
    }
    if a.function == 1 {
        return;
    }
    if a.flags & RESET != 0 {
        table.function = 0;
        if !OURS.contains(&n) {
            node_action(n, 0, 0);
        }
    }
    drop(table);
    // SAFETY: the state is of this thread, that is not in the code of the guest.
    let s = unsafe { &mut *task.state };
    let sp = s.regs[A::STACK as usize];
    let alt = task.alt;
    let on = alt.flags & DISABLED == 0 && (alt.at..alt.at + alt.size).contains(&sp);
    let stack = (a.flags & ONSTACK != 0 && alt.flags & DISABLED == 0 && !on).then_some(alt.at + alt.size);
    let trap = match n {
        libc::SIGSEGV | libc::SIGBUS => 14,
        libc::SIGILL => 6,
        libc::SIGTRAP => 3,
        _ => 0,
    };
    let error = if n == libc::SIGSEGV && by_processor { 4 | (s.fault.write as u64) << 1 | (info[8] == 2) as u64 } else { 0 };
    let c = Coming { number: n, info, function: a.function, back: if a.flags & RESTORER != 0 { a.back } else { BACK.load(Ordering::Relaxed) }, stack, alt: Alt { flags: if on { 1 } else { alt.flags }, ..alt }, mask: task.mask, error, trap: if by_processor { trap } else { 0 }, address: if by_processor && trap == 14 { s.fault.address } else { 0 } };
    if !A::enter(s, &c) {
        debug::ends(Err(libc::SIGSEGV));
        kill(libc::SIGSEGV);
    }
    let more = a.mask | if a.flags & NODEFER != 0 { 0 } else { bit(n) };
    task.mask |= more;
    task.held |= more;
    node_mask(task.mask);
}

/// All those that wait, one over another, but for those that the function of one before them does not want over it: these wait in the kernel until it ends. `again` is called before the first, for the call to the kernel that they cut. Whether there was any.
pub fn give_all<A: Arch>(task: &mut Task, mut again: impl FnMut(&mut Task, bool)) -> bool {
    let (mut any, mut out) = (false, false);
    // SAFETY: the state is of this thread. What comes after this says it again.
    unsafe { (&raw mut (*task.state).pending).write_volatile(0) };
    loop {
        let w = &mut task.waiting;
        let first = w.first.load(Ordering::Relaxed);
        if first == w.last.load(Ordering::Acquire) {
            if out {
                // Those of them that came were blocked in the node until now.
                node_mask(task.mask);
            }
            return any;
        }
        let (n, info) = w.of[first as usize % 64];
        w.first.store(first.wrapping_add(1), Ordering::Release);
        out = true;
        // Not by the mask of the thread: a call that waits may have had another one meanwhile, that let it come.
        if task.held & bit(n) != 0 && !OURS.contains(&n) && put_back(n, &info) {
            continue;
        }
        let a = *ACTIONS[n as usize].lock().unwrap_or_else(|e| e.into_inner());
        if !any {
            again(task, a.function <= 1 || a.flags & RESTART != 0);
        }
        any = true;
        give::<A>(task, n, info, false);
    }
}

