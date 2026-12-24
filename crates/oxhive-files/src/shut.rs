//! Leaves the process with what it has open and nothing else, before it reads anything of a guest.

use anyhow::{Result, ensure};
use std::io::Error;

#[cfg(target_arch = "x86_64")]
const ARCH: u32 = 0xc000_003e;
#[cfg(target_arch = "aarch64")]
const ARCH: u32 = 0xc000_00b7;

/// Memory, reading and writing what is already open, and ending.
const ALLOWED: &[libc::c_long] = &[
    libc::SYS_read, libc::SYS_write, libc::SYS_writev, libc::SYS_exit, libc::SYS_exit_group, libc::SYS_munmap, libc::SYS_mremap, libc::SYS_brk,
    libc::SYS_madvise, libc::SYS_futex, libc::SYS_rt_sigreturn, libc::SYS_rt_sigprocmask, libc::SYS_rt_sigaction, libc::SYS_sigaltstack,
    libc::SYS_getrandom, libc::SYS_restart_syscall, libc::SYS_clock_gettime,
];

const LOAD: u16 = 0x20;
const EQUAL: u16 = 0x15;
const ANY_BIT: u16 = 0x45;
const RETURN: u16 = 0x06;

fn rule(code: u16, jt: u8, jf: u8, k: u32) -> libc::sock_filter {
    libc::sock_filter { code, jt, jf, k }
}

pub fn shut() -> Result<()> {
    let limit = |what, n: u64| {
        let l = libc::rlimit { rlim_cur: n, rlim_max: n };
        // SAFETY: the pointer is to a value of this function.
        ensure!(unsafe { libc::setrlimit(what, &l) } == 0, "setrlimit: {}", Error::last_os_error());
        Ok(())
    };
    limit(libc::RLIMIT_AS, 1 << 30)?;
    limit(libc::RLIMIT_CORE, 0)?;
    limit(libc::RLIMIT_FSIZE, 0).or(Ok::<_, anyhow::Error>(()))?;
    limit(libc::RLIMIT_NOFILE, 0)?;
    let (allow, kill) = (libc::SECCOMP_RET_ALLOW, libc::SECCOMP_RET_KILL_PROCESS);
    let mut f = vec![
        rule(LOAD, 0, 0, 4),
        rule(EQUAL, 1, 0, ARCH),
        rule(RETURN, 0, 0, kill),
        rule(LOAD, 0, 0, 0),
        // Memory, but never to run what is written there.
        rule(EQUAL, 0, 4, libc::SYS_mmap as u32),
        rule(LOAD, 0, 0, 32),
        rule(ANY_BIT, 0, 1, libc::PROT_EXEC as u32),
        rule(RETURN, 0, 0, kill),
        rule(RETURN, 0, 0, allow),
    ];
    for n in ALLOWED {
        f.extend([rule(EQUAL, 0, 1, *n as u32), rule(RETURN, 0, 0, allow)]);
    }
    f.push(rule(RETURN, 0, 0, kill));
    let p = libc::sock_fprog { len: f.len() as u16, filter: f.as_mut_ptr() };
    // SAFETY: the filter lives until the calls return, and they only read it.
    unsafe {
        ensure!(libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) == 0, "no_new_privs: {}", Error::last_os_error());
        ensure!(libc::prctl(libc::PR_SET_SECCOMP, libc::SECCOMP_MODE_FILTER, &p) == 0, "seccomp: {}", Error::last_os_error());
    }
    Ok(())
}
