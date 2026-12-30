// Spec: docs/engine-specs/linux-user.md
// Spec: docs/engine-specs/linux-calls.md
// Public: syscalls(2) and the page of each call; the headers of the kernel for programs
//! The calls to the kernel. The memory of the guest is this same one, so most of them go as they come. Here are those that would take away something of ours, those that are of the process as the guest sees it, and those whose structures are others.
#![allow(unsafe_code)]
// The numbers of the calls have the names of the kernel.
#![allow(non_upper_case_globals)]
use crate::arch::Arch;
use crate::maps::{PAGE, of_node};
use crate::process::{self, New, Process, Task};
use crate::{debug, elf, plugins, signals, sys};
use libc::*;
use oxhive_engine_translate::state::State;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::sync::atomic::Ordering;

pub enum Did {
    Answer(i64),
    /// The registers are already what they have to be.
    Kept,
    /// This thread ends.
    End(i32),
}
use Did::*;

const fn e(n: i32) -> i64 {
    -(n as i64)
}
const UNKNOWN: i64 = e(ENOSYS);

/// Whether a call that a signal cut is made again when its function asks for it. The others always say that they were cut: signal(7).
pub fn again<A: Arch>(n: i64, args: &[u64; 6]) -> bool {
    match A::number(n).unwrap_or(-1) {
        SYS_poll | SYS_ppoll | SYS_select | SYS_pselect6 | SYS_epoll_wait | SYS_epoll_pwait | SYS_epoll_pwait2 | SYS_rt_sigsuspend | SYS_pause | SYS_nanosleep | SYS_clock_nanosleep | SYS_rt_sigtimedwait | SYS_semop | SYS_semtimedop | SYS_msgrcv
        | SYS_msgsnd | SYS_io_getevents => false,
        SYS_futex => args[1] as i32 & 0x7f != FUTEX_WAIT || args[3] == 0,
        _ => true,
    }
}

/// Where the arguments have a path, and the one of the directory before it.
fn path_of(n: i64) -> Option<usize> {
    match n {
        SYS_open | SYS_readlink | SYS_stat | SYS_lstat | SYS_access | SYS_execve => Some(0),
        SYS_openat | SYS_readlinkat | SYS_newfstatat | SYS_faccessat | SYS_execveat => Some(1),
        _ => None,
    }
}

pub fn call<A: Arch>(p: &'static Process<A>, task: &mut Task, s: &mut State, n: i64, args: [u64; 6]) -> Did {
    let did = one(p, task, s, n, args);
    if p.line.strace {
        let r = match &did {
            Answer(v) if (-4095..0).contains(v) => format!(" = -1 errno={} ({})", -v, std::io::Error::from_raw_os_error(-*v as i32)),
            Answer(v) => format!(" = {v:#x}"),
            _ => String::new(),
        };
        eprintln!("{} call {n}({:#x},{:#x},{:#x},{:#x},{:#x},{:#x}){r}", std::process::id(), args[0], args[1], args[2], args[3], args[4], args[5]);
    }
    did
}

fn one<A: Arch>(p: &'static Process<A>, task: &mut Task, s: &mut State, n: i64, mut args: [u64; 6]) -> Did {
    if let Some(v) = A::own_call(s, n, &args) {
        return Answer(v);
    }
    let Some(n) = A::number(n) else { return Answer(UNKNOWN) };
    let ours = p.engine.descriptor() as u64;
    let int = |v: u64| v as u32 as u64;
    Answer(match n {
        SYS_exit => return End(args[0] as i32),
        SYS_exit_group => {
            process::end(p, args[0] as i32)
        }
        SYS_brk => brk(p, args[0]),
        SYS_mmap => mmap(p, args),
        SYS_munmap => munmap(p, args[0], args[1]),
        SYS_mprotect => mprotect(p, args),
        SYS_mremap => mremap(p, args),
        SYS_madvise => {
            let r = plain(p, task, n, args);
            if r == 0 && matches!(args[2] as i32, MADV_DONTNEED | MADV_FREE | MADV_REMOVE) {
                p.engine.changed(args[0], args[1]);
            }
            r
        }
        SYS_shmat => shmat(p, args),
        SYS_shmdt => {
            let mut m = p.maps.lock();
            let Some(len) = m.shared.remove(&args[0]) else { return Answer(e(EINVAL)) };
            m.unwatch(args[0], args[0] + len);
            // SAFETY: it is one that the guest asked for.
            let r = unsafe { sys::quick(n, args) };
            m.take_away(args[0], args[0] + len);
            drop(m);
            p.engine.changed(args[0], len);
            r
        }
        SYS_rt_sigaction => signals::action::<A>(int(args[0]), args[1], args[2], args[3]),
        SYS_rt_sigprocmask => signals::mask(task, int(args[0]), args[1], args[2], args[3]),
        SYS_sigaltstack => signals::alternative(task, s.regs[A::STACK as usize], args[0], args[1]),
        SYS_rt_sigreturn => {
            match A::leave(s) {
                Some(mask) => {
                    task.mask = mask & !signals::NEVER;
                    signals::node_mask(task.mask);
                }
                None => signals::give::<A>(task, SIGSEGV, signals::told(SIGSEGV, 0x80, 0), true),
            }
            return Kept;
        }
        SYS_clone => {
            let (pointer, child) = if A::GENERIC { (args[3], args[4]) } else { (args[4], args[3]) };
            clone(p, task, s, args[0], args[1], args[2], child, pointer)
        }
        SYS_fork | SYS_vfork => clone(p, task, s, SIGCHLD as u64, 0, 0, 0, 0),
        SYS_set_tid_address => {
            task.clear = args[0];
            sys::thread_id() as i64
        }
        // Not to have them is allowed. The first two need the kernel to know how a program of the guest is stopped in the middle, and it does not.
        SYS_clone3 | SYS_rseq | SYS_ptrace | SYS_seccomp | SYS_modify_ldt => UNKNOWN,
        SYS_prctl if matches!(args[0] as i32, PR_SET_SECCOMP | 59 | PR_SET_MM) => e(EINVAL),
        // They would be for this program too, that has more than the guest sees.
        SYS_setrlimit if matches!(args[0] as i32, 2 | 3 | 9) => 0,
        SYS_prlimit64 if matches!(args[1] as i32, 2 | 3 | 9) => {
            args[2] = 0;
            plain(p, task, n, args)
        }
        // The file of the translated code: for the guest it is not there.
        SYS_close | SYS_fstat | SYS_fcntl | SYS_dup | SYS_dup2 | SYS_dup3 if int(args[0]) == ours => e(EBADF),
        SYS_dup2 | SYS_dup3 if int(args[1]) == ours => e(EBADF),
        SYS_close_range if (int(args[0])..=int(args[1])).contains(&ours) => {
            let r = if int(args[0]) < ours { plain(p, task, n, [args[0], ours - 1, args[2], 0, 0, 0]) } else { 0 };
            if r == 0 && int(args[1]) > ours { plain(p, task, n, [ours + 1, args[1], args[2], 0, 0, 0]) } else { r }
        }
        SYS_uname => uname(p, args[0]),
        _ => match path_of(n) {
            Some(at) => path(p, task, n, args, at),
            None => shapes(p, task, n, args),
        },
    })
}

/// As it is. If the kernel could not write in a page from which something was translated, it can the next time: another thread may translate from it again in between, so it is tried while that goes on, but not for ever.
fn plain<A: Arch>(p: &Process<A>, task: &Task, n: i64, args: [u64; 6]) -> i64 {
    // SAFETY: the state is of this thread.
    let pending = unsafe { &raw const (*task.state).pending };
    let free = |from: u64, to: u64| {
        let pages = p.maps.lock().unwatch(from, to);
        for page in &pages {
            p.engine.changed(*page, PAGE);
        }
        !pages.is_empty()
    };
    // These lose what they had read if it cannot be written, so it is looked at before.
    if matches!(n, SYS_read | SYS_pread64 | SYS_recvfrom) {
        free(args[1] & !(PAGE - 1), args[1].saturating_add(args[2]));
    }
    // SAFETY: what the guest asks for. What could take away something of ours was looked at by `one`.
    unsafe {
        for _ in 0..1000 {
            let turns = p.maps.lock().turns;
            let r = sys::call(pending, n, args);
            // Whoever was there first may have given the permission back already.
            if r != e(EFAULT) || !free(0, u64::MAX) && p.maps.lock().turns == turns {
                return r;
            }
        }
        e(EFAULT)
    }
}

// ------------------------------------------------------------------ memory

fn up(a: u64) -> Option<u64> {
    a.checked_add(PAGE - 1).map(|a| a & !(PAGE - 1))
}

fn brk<A: Arch>(p: &Process<A>, to: u64) -> i64 {
    let mut m = p.maps.lock();
    let now = m.break_now;
    if to < m.break_from {
        return now as i64;
    }
    let (Some(a), Some(b)) = (up(now), up(to)) else { return now as i64 };
    if b > a {
        // SAFETY: a place that is of nobody, or it is refused.
        let r = unsafe { sys::map(a, b - a, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED_NOREPLACE, -1, 0) };
        if r != a as i64 {
            return now as i64;
        }
        m.put(a, b, PROT_READ | PROT_WRITE);
    }
    m.break_now = to;
    drop(m);
    if b < a {
        munmap(p, b, a - b);
    }
    to as i64
}

/// What the guest wants to put in a fixed place may not fall on something of ours. What is not its own is taken first, if it is of nobody.
fn take(m: &crate::maps::Inside, from: u64, to: u64) -> bool {
    let holes = m.holes(from, to);
    for (i, (a, b)) in holes.iter().enumerate() {
        // SAFETY: only where there is nothing.
        let r = unsafe { sys::map(*a, b - a, PROT_NONE, MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED_NOREPLACE | MAP_NORESERVE, -1, 0) };
        if r != *a as i64 {
            for (a, b) in &holes[..i] {
                // SAFETY: what was just taken.
                unsafe { sys::quick(SYS_munmap, [*a, b - a, 0, 0, 0, 0]) };
            }
            return false;
        }
    }
    true
}

fn mmap<A: Arch>(p: &Process<A>, args: [u64; 6]) -> i64 {
    let [mut at, len, prot, flags, fd, offset] = args;
    let (prot, mut flags) = (prot as i32, flags as i32);
    let Some(whole) = up(len).filter(|l| *l != 0) else { return e(if len == 0 { EINVAL } else { ENOMEM }) };
    let mut m = p.maps.lock();
    if flags & MAP_FIXED != 0 && flags & MAP_FIXED_NOREPLACE != MAP_FIXED_NOREPLACE {
        let Some(end) = at.checked_add(whole).filter(|_| at.is_multiple_of(PAGE)) else { return e(EINVAL) };
        if end > 1 << 47 || !take(&m, at, end) {
            return e(ENOMEM);
        }
    } else {
        flags &= !MAP_FIXED;
        // Out of what the guest has it is as if it said nothing: some nodes have more than that, and give it to who asks.
        if flags & MAP_FIXED_NOREPLACE == 0 && at.checked_add(whole).is_none_or(|end| end > 1 << 47) {
            at = 0;
        }
    }
    // SAFETY: a new place, or one where there is only what is of the guest.
    let r = unsafe { sys::map(at, len, of_node(prot), flags, fd as i32, offset) };
    if r < 0 {
        return r;
    }
    m.put(r as u64, r as u64 + whole, prot & (7 | A::PAGES));
    drop(m);
    guards(p, prot);
    p.engine.changed(r as u64, whole);
    r
}

fn munmap<A: Arch>(p: &Process<A>, at: u64, len: u64) -> i64 {
    let Some(end) = up(len).and_then(|l| at.checked_add(l)).filter(|end| at.is_multiple_of(PAGE) && *end > at && *end <= 1 << 47) else { return e(EINVAL) };
    let mut m = p.maps.lock();
    for (a, b) in m.within(at, end) {
        // SAFETY: only what the guest has.
        let r = unsafe { sys::quick(SYS_munmap, [a, b - a, 0, 0, 0, 0]) };
        if r < 0 {
            return r;
        }
    }
    m.take_away(at, end);
    drop(m);
    p.engine.changed(at, end - at);
    0
}

/// If a page has a permission that only its architecture has.
fn guards<A: Arch>(p: &Process<A>, prot: i32) {
    if prot & A::PAGES != 0 && A::guards() {
        p.engine.stale();
    }
}

fn mprotect<A: Arch>(p: &Process<A>, args: [u64; 6]) -> i64 {
    let [at, len, prot, ..] = args;
    let prot = prot as i32;
    if !at.is_multiple_of(PAGE) || prot & !(7 | A::PAGES | PROT_GROWSDOWN | PROT_GROWSUP) != 0 {
        return e(EINVAL);
    }
    let Some(end) = up(len).and_then(|l| at.checked_add(l)) else { return e(ENOMEM) };
    if end == at {
        return 0;
    }
    let mut m = p.maps.lock();
    // As the kernel, up to the first hole.
    let hole = m.holes(at, end).first().copied();
    let to = hole.map_or(end, |h| h.0);
    let mut r = 0;
    if to > at {
        r = sys::protect(at, to - at, of_node(prot));
        if r == 0 {
            m.protect(at, to, prot & (7 | A::PAGES));
        }
    }
    drop(m);
    guards(p, prot);
    if to > at {
        p.engine.changed(at, to - at);
    }
    if r == 0 && hole.is_some() { e(ENOMEM) } else { r }
}

fn mremap<A: Arch>(p: &Process<A>, args: [u64; 6]) -> i64 {
    let [old, old_len, new_len, flags, new, _] = args;
    let Some(b) = up(new_len).filter(|b| *b != 0 && old.is_multiple_of(PAGE)) else { return e(EINVAL) };
    // One so long that it goes out of all that there is has holes.
    let Some((a, end)) = up(old_len).and_then(|a| Some((a, old.checked_add(a)?))) else { return e(EFAULT) };
    let mut m = p.maps.lock();
    let Some((_, piece)) = m.at(old) else { return e(EFAULT) };
    if !m.holes(old, end).is_empty() {
        return e(EFAULT);
    }
    if flags as i32 & MREMAP_FIXED != 0 {
        let Some(to) = new.checked_add(b).filter(|t| new.is_multiple_of(PAGE) && *t <= 1 << 47) else { return e(EINVAL) };
        if !take(&m, new, to) {
            return e(ENOMEM);
        }
    }
    // One of ours in the middle, that cannot be written, would make of it several.
    m.unwatch(old, end);
    // SAFETY: from what is of the guest, to a new place or one that is of the guest too.
    let r = unsafe { sys::quick(SYS_mremap, args) };
    if r >= 0 {
        if flags as i32 & MREMAP_DONTUNMAP == 0 && a != 0 {
            m.take_away(old, end);
        }
        m.put(r as u64, r as u64 + b, piece.prot);
    }
    drop(m);
    p.engine.changed(old, a);
    if r >= 0 {
        p.engine.changed(r as u64, b);
    }
    r
}

fn shmat<A: Arch>(p: &Process<A>, args: [u64; 6]) -> i64 {
    // SAFETY: numbers.
    let mut about: shmid_ds = unsafe { std::mem::zeroed() };
    // SAFETY: it writes one of these.
    let r = unsafe { sys::quick(SYS_shmctl, [args[0], IPC_STAT as u64, &raw mut about as u64, 0, 0, 0]) };
    if r < 0 {
        return r;
    }
    let Some(len) = up(about.shm_segsz as u64) else { return e(ENOMEM) };
    let flags = args[2] as i32;
    let mut m = p.maps.lock();
    if flags & SHM_REMAP != 0 && args[1] != 0 {
        let at = args[1] & !(PAGE - 1);
        if !at.checked_add(len).is_some_and(|to| take(&m, at, to)) {
            return e(EINVAL);
        }
    }
    // SAFETY: a new place, or what is of the guest.
    let r = unsafe { sys::quick(SYS_shmat, [args[0], args[1], (flags & !SHM_EXEC) as u64, 0, 0, 0]) };
    if r >= 0 {
        let prot = PROT_READ | if flags & SHM_RDONLY == 0 { PROT_WRITE } else { 0 } | if flags & SHM_EXEC != 0 { PROT_EXEC } else { 0 };
        m.put(r as u64, r as u64 + len, prot);
        m.shared.insert(r as u64, len);
        drop(m);
        p.engine.changed(r as u64, len);
    }
    r
}

// ----------------------------------------------------------------- processes

#[allow(clippy::too_many_arguments)]
fn clone<A: Arch>(p: &'static Process<A>, task: &mut Task, s: &mut State, flags: u64, stack: u64, father: u64, child: u64, pointer: u64) -> i64 {
    let f = flags as i32 & !0xff;
    let has = |x: i32| f & x != 0;
    let pointer = has(CLONE_SETTLS).then_some(pointer);
    let all = CLONE_VM | CLONE_FS | CLONE_FILES | CLONE_SIGHAND | CLONE_THREAD | CLONE_SYSVSEM;
    let any = CLONE_SETTLS | CLONE_PARENT_SETTID | CLONE_CHILD_SETTID | CLONE_CHILD_CLEARTID | CLONE_DETACHED;
    if has(CLONE_VM) && !has(CLONE_VFORK) {
        if f & all != all || f & !(all | any) != 0 {
            return e(EINVAL);
        }
        let one = |x: i32, a: u64| if has(x) { a } else { 0 };
        return process::new_thread(p, task, s, New { stack, pointer, numbers: [one(CLONE_PARENT_SETTID, father), one(CLONE_CHILD_SETTID, child), one(CLONE_CHILD_CLEARTID, child)] });
    }
    if f & !(any | CLONE_VM | CLONE_VFORK) != 0 {
        return e(EINVAL);
    }
    // What comes meanwhile is for the father, and only once.
    signals::node_mask(!0);
    let ways = debug::pair();
    let r = p.engine.fork(|| {
        let _still = debug::still();
        let actions = signals::still();
        let maps = p.maps.lock();
        // SAFETY: nobody else has any lock of this program, so that the child can go on.
        let r = unsafe { fork() };
        drop((maps, actions));
        // SAFETY: the number of the last fault of this thread.
        if r < 0 { e(unsafe { *__errno_location() }) } else { r as i64 }
    });
    if r == 0 {
        task.waiting.empty();
        task.first = true;
        task.clear = if has(CLONE_CHILD_CLEARTID) { child } else { 0 };
        s.pending = 0;
        s.forget_all();
        p.engine.begins(s);
        plugins::alone();
        p.threads.store(1, Ordering::Release);
        if stack != 0 {
            s.regs[A::STACK as usize] = stack;
        }
        if let Some(v) = pointer {
            A::thread_pointer(s, v);
        }
        if has(CLONE_CHILD_SETTID) {
            sys::write(child, std::process::id());
        }
        if let Some([hears, _]) = ways {
            debug::son(s, hears);
        }
    } else if r > 0 {
        if has(CLONE_PARENT_SETTID) {
            sys::write(father, r as i32);
        }
        if let Some([_, says]) = ways {
            debug::stop(s, debug::Stop::Fork(r as i32, says));
        }
    }
    signals::node_mask(task.mask);
    r
}

fn uname<A: Arch>(p: &Process<A>, at: u64) -> i64 {
    let mut b = [0u8; 65 * 6];
    // SAFETY: it writes 390 bytes.
    let r = unsafe { sys::quick(SYS_uname, [&raw mut b as u64, 0, 0, 0, 0, 0]) };
    if r < 0 {
        return r;
    }
    let mut put = |field: usize, v: &[u8]| {
        let f = &mut b[65 * field..65 * (field + 1)];
        f.fill(0);
        let n = v.len().min(64);
        f[..n].copy_from_slice(&v[..n]);
    };
    if let Some(v) = &p.line.release {
        put(2, v.as_bytes());
    }
    put(4, A::NAME.as_bytes());
    if p.line.release.is_none() {
        let f = &b[130..195];
        let text = String::from_utf8_lossy(&f[..f.iter().position(|c| *c == 0).unwrap_or(65)]).into_owned();
        let mut n = text.split(|c: char| !c.is_ascii_digit()).map(|n| n.parse::<u32>().unwrap_or(0));
        let has = (n.next().unwrap_or(0), n.next().unwrap_or(0), n.next().unwrap_or(0));
        if has < A::LEAST {
            let v = format!("{}.{}.{}", A::LEAST.0, A::LEAST.1, A::LEAST.2);
            b[130..195].fill(0);
            b[130..130 + v.len()].copy_from_slice(v.as_bytes());
        }
    }
    if sys::write(at, b) { 0 } else { e(EFAULT) }
}

// --------------------------------------------------------------------- paths

/// What it asks of itself in `/proc`.
fn own(path: &[u8]) -> Option<&[u8]> {
    let rest = path.strip_prefix(b"/proc/")?;
    if let Some(r) = rest.strip_prefix(b"self/") {
        return Some(r);
    }
    rest.strip_prefix(format!("{}/", std::process::id()).as_bytes())
}

fn path<A: Arch>(p: &Process<A>, task: &Task, n: i64, mut args: [u64; 6], at: usize) -> i64 {
    let Some(text) = sys::text(args[at]) else { return shapes(p, task, n, args) };
    if let Some(what) = own(&text) {
        match n {
            SYS_open | SYS_openat => {
                if let Some(v) = made(p, what) {
                    return in_file(&v, args[at + 1] & 0x80000 != 0);
                }
            }
            SYS_readlink | SYS_readlinkat if what == b"exe" => {
                let b = p.program.as_bytes();
                let len = b.len().min(args[at + 2] as usize);
                return if len == 0 { e(EINVAL) } else if sys::write_bytes(args[at + 1], &b[..len]) { len as i64 } else { e(EFAULT) };
            }
            _ => {}
        }
        if what == b"exe" && !matches!(n, SYS_readlink | SYS_readlinkat | SYS_lstat) {
            if n == SYS_openat && args[2] as i32 & if A::GENERIC { 0o100000 } else { O_NOFOLLOW } != 0 {
                return e(ELOOP);
            }
            return with_path(p, task, n, args, at, p.program.as_os_str());
        }
    }
    if p.line.prefix.is_some() {
        let other = elf::under(p.line.prefix.as_deref(), OsStr::from_bytes(&text));
        if other.as_bytes() != text {
            return with_path(p, task, n, args, at, &other);
        }
    }
    let mut same = text;
    same.push(0);
    // The same path that was looked at, and not what another thread may have put there after.
    args[at] = same.as_ptr() as u64;
    shapes(p, task, n, args)
}

fn with_path<A: Arch>(p: &Process<A>, task: &Task, n: i64, mut args: [u64; 6], at: usize, path: &OsStr) -> i64 {
    let mut text = path.as_bytes().to_vec();
    text.push(0);
    args[at] = text.as_ptr() as u64;
    shapes(p, task, n, args)
}

/// A file without a name with this inside.
fn in_file(v: &[u8], close: bool) -> i64 {
    // SAFETY: a new descriptor, that is given to the guest; the bytes are ours.
    unsafe {
        let fd = memfd_create(c"proc".as_ptr(), if close { MFD_CLOEXEC } else { 0 });
        if fd < 0 {
            return e(EMFILE);
        }
        let mut left = v;
        while !left.is_empty() {
            let n = write(fd, left.as_ptr().cast(), left.len());
            if n <= 0 {
                close_(fd);
                return e(EIO);
            }
            left = &left[n as usize..];
        }
        lseek(fd, 0, SEEK_SET);
        fd as i64
    }
}

unsafe fn close_(fd: i32) {
    // SAFETY: what whoever calls says: it is his.
    unsafe { libc::close(fd) };
}

pub fn made<A: Arch>(p: &Process<A>, what: &[u8]) -> Option<Vec<u8>> {
    match what {
        b"maps" => Some(maps(p, false)),
        b"smaps" => Some(maps(p, true)),
        b"auxv" => Some(p.auxv.clone()),
        b"cmdline" => Some(process::joined(&p.args)),
        b"stat" => {
            let real = std::fs::read_to_string("/proc/self/stat").ok()?;
            let after: Vec<&str> = real.rsplit_once(") ")?.1.split(' ').collect();
            let name = p.program.as_bytes().rsplit(|c| *c == b'/').next().unwrap_or_default();
            let name = String::from_utf8_lossy(&name[..name.len().min(15)]).into_owned();
            let mut t = format!("{} ({name})", std::process::id());
            for f in 3..=52 {
                t += &match f {
                    3 => " R".to_string(),
                    4 | 22 => format!(" {}", after.get(f - 3).unwrap_or(&"0")),
                    20 => format!(" {}", p.threads.load(Ordering::Acquire)),
                    28 => format!(" {}", p.stack.1),
                    _ => " 0".to_string(),
                };
            }
            Some((t + "\n").into_bytes())
        }
        _ => None,
    }
}

/// The pieces of the guest, with the names that the kernel gives to them.
fn maps<A: Arch>(p: &Process<A>, long: bool) -> Vec<u8> {
    let real = std::fs::read_to_string("/proc/self/maps").unwrap_or_default();
    let m = p.maps.lock();
    let mut out: Vec<(u64, u64, i32, bool, u64, String, String)> = Vec::new();
    for line in real.lines() {
        let mut w = line.splitn(6, ' ');
        let (Some(range), Some(perms), Some(offset), Some(device), Some(inode)) = (w.next(), w.next(), w.next(), w.next(), w.next()) else { continue };
        let name = w.next().unwrap_or("").trim_start();
        let Some((a, b)) = range.split_once('-') else { continue };
        let hex = |t: &str| u64::from_str_radix(t, 16).unwrap_or(0);
        let (a, b, offset) = (hex(a), hex(b), hex(offset));
        for (x, y) in m.within(a, b) {
            let Some((_, piece)) = m.at(x) else { continue };
            let name = match name {
                n if n.starts_with('/') => n.to_string(),
                _ if x < p.stack.1 && y > p.stack.0 => "[stack]".into(),
                // The kernel may have joined it with what is before.
                _ if x < m.break_now && y > m.break_from => "[heap]".into(),
                _ => String::new(),
            };
            let (shared, offset) = (perms.ends_with('s'), if inode == "0" { 0 } else { offset + (x - a) });
            let file = format!("{device} {inode}");
            // What only we divided is one.
            if let Some(l) = out.last_mut()
                && l.1 == x
                && (l.2, l.3, &l.5, &l.6) == (piece.prot, shared, &file, &name)
                && (inode == "0" || l.4 + (x - l.0) == offset)
            {
                l.1 = y;
                continue;
            }
            out.push((x, y, piece.prot, shared, offset, file, name));
        }
    }
    let mut t = String::new();
    for (a, b, prot, shared, offset, file, name) in out {
        let bit = |n: i32, c: char| if prot & n != 0 { c } else { '-' };
        let line = format!("{a:08x}-{b:08x} {}{}{}{} {offset:08x} {file} ", bit(PROT_READ, 'r'), bit(PROT_WRITE, 'w'), bit(PROT_EXEC, 'x'), if shared { 's' } else { 'p' });
        t += &if name.is_empty() { line } else { format!("{line:<73}{name}") };
        t.push('\n');
        if long {
            t += &format!("Size: {:>14} kB\nKernelPageSize:        4 kB\nMMUPageSize:           4 kB\n", (b - a) / 1024);
            for n in ["Rss", "Pss", "Pss_Dirty", "Shared_Clean", "Shared_Dirty", "Private_Clean", "Private_Dirty", "Referenced", "Anonymous", "LazyFree", "AnonHugePages", "ShmemPmdMapped", "FilePmdMapped", "Shared_Hugetlb", "Private_Hugetlb", "Swap", "SwapPss", "Locked"] {
                t += &format!("{:<16}{:>8} kB\n", format!("{n}:"), 0);
            }
            t += &format!("THPeligible:    0\nVmFlags:{}{}{}{}\n", if prot & PROT_READ != 0 { " rd" } else { "" }, if prot & PROT_WRITE != 0 { " wr" } else { "" }, if prot & PROT_EXEC != 0 { " ex" } else { "" }, if shared { " sh" } else { "" });
        }
    }
    if A::MACHINE == 62 {
        t += "ffffffffff600000-ffffffffff601000 --xp 00000000 00:00 0                  [vsyscall]\n";
    }
    t.into_bytes()
}

// ------------------------------------------------- structures that are not the same

/// The four flags of `open` that are other in the new architectures that follow ARM.
const OPEN: [(u64, u64); 4] = [(0o40000, O_DIRECTORY as u64), (0o100000, O_NOFOLLOW as u64), (0o200000, O_DIRECT as u64), (0o400000, 0o100000)];

fn flags_in(v: u64) -> u64 {
    OPEN.iter().fold(v & !0o740000, |r, (g, h)| if v & g != 0 { r | h } else { r })
}

fn flags_out(v: u64) -> u64 {
    OPEN.iter().fold(v & !0o740000, |r, (g, h)| if v & h != 0 { r | g } else { r })
}

fn shapes<A: Arch>(p: &Process<A>, task: &Task, n: i64, mut args: [u64; 6]) -> i64 {
    if !A::GENERIC {
        return plain(p, task, n, args);
    }
    match n {
        SYS_openat => {
            args[2] = flags_in(args[2]);
            plain(p, task, n, args)
        }
        SYS_fcntl if args[1] as i32 == F_SETFL => {
            args[2] = flags_in(args[2]);
            plain(p, task, n, args)
        }
        SYS_fcntl if args[1] as i32 == F_GETFL => {
            let r = plain(p, task, n, args);
            if r < 0 { r } else { flags_out(r as u64) as i64 }
        }
        SYS_pipe2 => {
            args[1] = flags_in(args[1]);
            plain(p, task, n, args)
        }
        SYS_fstat | SYS_newfstatat => {
            let at = if n == SYS_fstat { 1 } else { 2 };
            let to = args[at];
            let mut h = [0u64; 18];
            args[at] = &raw mut h as u64;
            let r = plain(p, task, n, args);
            if r < 0 {
                return r;
            }
            // Device, inode, mode and links, owner and group, special device, hole, size, block, blocks, three times, hole.
            let g: [u64; 16] = [h[0], h[1], h[3] & 0xffff_ffff | h[2] << 32, h[3] >> 32 | h[4] << 32, h[5], 0, h[6], h[7] & 0xffff_ffff, h[8], h[9], h[10], h[11], h[12], h[13], h[14], 0];
            if sys::write(to, g) { r } else { e(EFAULT) }
        }
        SYS_semctl if matches!(args[2] as i32 & 0xff, IPC_STAT | 18) => {
            // Six words of who may, two times with a hole after each one, and how many.
            let to = args[3];
            let mut h = [0u64; 13];
            args[3] = &raw mut h as u64;
            let r = plain(p, task, n, args);
            let g: [u64; 11] = [h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[8], h[10], 0, 0];
            if r >= 0 && !sys::write(to, g) { e(EFAULT) } else { r }
        }
        SYS_epoll_ctl if args[3] != 0 => {
            let Some(g) = sys::read::<[u64; 2]>(args[3]) else { return e(EFAULT) };
            let h = epoll_event { events: g[0] as u32, u64: g[1] };
            args[3] = &raw const h as u64;
            plain(p, task, n, args)
        }
        SYS_epoll_pwait | SYS_epoll_pwait2 => {
            let most = (args[2] as i32).clamp(0, 4096) as usize;
            let mut v = vec![epoll_event { events: 0, u64: 0 }; most.max(1)];
            let to = std::mem::replace(&mut args[1], v.as_mut_ptr() as u64);
            args[2] = (args[2] as i32).min(4096) as u32 as u64;
            let r = plain(p, task, n, args);
            for (i, h) in v.iter().take(r.max(0) as usize).enumerate() {
                if !sys::write(to + i as u64 * 16, [h.events as u64, h.u64]) {
                    return e(EFAULT);
                }
            }
            r
        }
        _ => plain(p, task, n, args),
    }
}
