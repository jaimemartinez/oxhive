// Spec: docs/engine-specs/linux-user.md
// Public: asm-generic/unistd.h, asm/sigcontext.h and asm/ucontext.h of ARM64 (what the kernel gives to programs); syscall(2)
//! What ARM64 has of its own under Linux.
use crate::arch::{Arch, Other, Register, number, registers};
use crate::process::Process;
use crate::signals::Coming;
use crate::{semihost, sys};
use oxhive_engine_cpu_arm64::{Arm64, BRANCH, FPCR, GUARDED, HELD, SP, THREAD};
use oxhive_engine_translate::Guest;
use oxhive_engine_translate::state::State;

#[derive(Default)]
pub struct A64(Arm64);

impl Guest for A64 {
    const HOMES: oxhive_engine_translate::Homes = Arm64::HOMES;
    const POSITIVE: bool = Arm64::POSITIVE;
    fn exact(&self, s: &mut State, code: &[u8]) -> bool {
        self.0.exact(s, code)
    }
    fn one(&self, b: &mut oxhive_engine_translate::ir::Build, pc: u64, code: &[u8]) -> oxhive_engine_translate::Step {
        self.0.one(b, pc, code)
    }
}

/// The calls of the new architectures, in the order of their numbers, with those of x86-64. From 424 on they are the same in all.
const CALLS: [i16; 294] = {
    use libc::*;
    let all: [i64; 244] = [
        SYS_io_setup, SYS_io_destroy, SYS_io_submit, SYS_io_cancel, SYS_io_getevents, SYS_setxattr, SYS_lsetxattr, SYS_fsetxattr, SYS_getxattr, SYS_lgetxattr, SYS_fgetxattr, SYS_listxattr, SYS_llistxattr, SYS_flistxattr, SYS_removexattr,
        SYS_lremovexattr, SYS_fremovexattr, SYS_getcwd, -1, SYS_eventfd2, SYS_epoll_create1, SYS_epoll_ctl, SYS_epoll_pwait, SYS_dup, SYS_dup3, SYS_fcntl, SYS_inotify_init1, SYS_inotify_add_watch, SYS_inotify_rm_watch, SYS_ioctl, SYS_ioprio_set,
        SYS_ioprio_get, SYS_flock, SYS_mknodat, SYS_mkdirat, SYS_unlinkat, SYS_symlinkat, SYS_linkat, SYS_renameat, SYS_umount2, SYS_mount, SYS_pivot_root, -1, SYS_statfs, SYS_fstatfs, SYS_truncate, SYS_ftruncate, SYS_fallocate, SYS_faccessat,
        SYS_chdir, SYS_fchdir, SYS_chroot, SYS_fchmod, SYS_fchmodat, SYS_fchownat, SYS_fchown, SYS_openat, SYS_close, SYS_vhangup, SYS_pipe2, SYS_quotactl, SYS_getdents64, SYS_lseek, SYS_read, SYS_write, SYS_readv, SYS_writev, SYS_pread64,
        SYS_pwrite64, SYS_preadv, SYS_pwritev, SYS_sendfile, SYS_pselect6, SYS_ppoll, SYS_signalfd4, SYS_vmsplice, SYS_splice, SYS_tee, SYS_readlinkat, SYS_newfstatat, SYS_fstat, SYS_sync, SYS_fsync, SYS_fdatasync, SYS_sync_file_range,
        SYS_timerfd_create, SYS_timerfd_settime, SYS_timerfd_gettime, SYS_utimensat, SYS_acct, SYS_capget, SYS_capset, SYS_personality, SYS_exit, SYS_exit_group, SYS_waitid, SYS_set_tid_address, SYS_unshare, SYS_futex, SYS_set_robust_list,
        SYS_get_robust_list, SYS_nanosleep, SYS_getitimer, SYS_setitimer, SYS_kexec_load, SYS_init_module, SYS_delete_module, SYS_timer_create, SYS_timer_gettime, SYS_timer_getoverrun, SYS_timer_settime, SYS_timer_delete, SYS_clock_settime,
        SYS_clock_gettime, SYS_clock_getres, SYS_clock_nanosleep, SYS_syslog, SYS_ptrace, SYS_sched_setparam, SYS_sched_setscheduler, SYS_sched_getscheduler, SYS_sched_getparam, SYS_sched_setaffinity, SYS_sched_getaffinity, SYS_sched_yield,
        SYS_sched_get_priority_max, SYS_sched_get_priority_min, SYS_sched_rr_get_interval, SYS_restart_syscall, SYS_kill, SYS_tkill, SYS_tgkill, SYS_sigaltstack, SYS_rt_sigsuspend, SYS_rt_sigaction, SYS_rt_sigprocmask, SYS_rt_sigpending,
        SYS_rt_sigtimedwait, SYS_rt_sigqueueinfo, SYS_rt_sigreturn, SYS_setpriority, SYS_getpriority, SYS_reboot, SYS_setregid, SYS_setgid, SYS_setreuid, SYS_setuid, SYS_setresuid, SYS_getresuid, SYS_setresgid, SYS_getresgid, SYS_setfsuid,
        SYS_setfsgid, SYS_times, SYS_setpgid, SYS_getpgid, SYS_getsid, SYS_setsid, SYS_getgroups, SYS_setgroups, SYS_uname, SYS_sethostname, SYS_setdomainname, SYS_getrlimit, SYS_setrlimit, SYS_getrusage, SYS_umask, SYS_prctl, SYS_getcpu,
        SYS_gettimeofday, SYS_settimeofday, SYS_adjtimex, SYS_getpid, SYS_getppid, SYS_getuid, SYS_geteuid, SYS_getgid, SYS_getegid, SYS_gettid, SYS_sysinfo, SYS_mq_open, SYS_mq_unlink, SYS_mq_timedsend, SYS_mq_timedreceive, SYS_mq_notify,
        SYS_mq_getsetattr, SYS_msgget, SYS_msgctl, SYS_msgrcv, SYS_msgsnd, SYS_semget, SYS_semctl, SYS_semtimedop, SYS_semop, SYS_shmget, SYS_shmctl, SYS_shmat, SYS_shmdt, SYS_socket, SYS_socketpair, SYS_bind, SYS_listen, SYS_accept,
        SYS_connect, SYS_getsockname, SYS_getpeername, SYS_sendto, SYS_recvfrom, SYS_setsockopt, SYS_getsockopt, SYS_shutdown, SYS_sendmsg, SYS_recvmsg, SYS_readahead, SYS_brk, SYS_munmap, SYS_mremap, SYS_add_key, SYS_request_key, SYS_keyctl,
        SYS_clone, SYS_execve, SYS_mmap, SYS_fadvise64, SYS_swapon, SYS_swapoff, SYS_mprotect, SYS_msync, SYS_mlock, SYS_munlock, SYS_mlockall, SYS_munlockall, SYS_mincore, SYS_madvise, SYS_remap_file_pages, SYS_mbind, SYS_get_mempolicy,
        SYS_set_mempolicy, SYS_migrate_pages, SYS_move_pages, SYS_rt_tgsigqueueinfo, SYS_perf_event_open, SYS_accept4, SYS_recvmmsg,
    ];
    let more: [i64; 34] = [
        SYS_wait4, SYS_prlimit64, SYS_fanotify_init, SYS_fanotify_mark, SYS_name_to_handle_at, SYS_open_by_handle_at, SYS_clock_adjtime, SYS_syncfs, SYS_setns, SYS_sendmmsg, SYS_process_vm_readv, SYS_process_vm_writev, SYS_kcmp, SYS_finit_module,
        SYS_sched_setattr, SYS_sched_getattr, SYS_renameat2, SYS_seccomp, SYS_getrandom, SYS_memfd_create, SYS_bpf, SYS_execveat, SYS_userfaultfd, SYS_membarrier, SYS_mlock2, SYS_copy_file_range, SYS_preadv2, SYS_pwritev2, SYS_pkey_mprotect,
        SYS_pkey_alloc, SYS_pkey_free, SYS_statx, -1, SYS_rseq,
    ];
    let mut t = [-1; 294];
    let mut i = 0;
    while i < 244 {
        t[i] = all[i] as i16;
        i += 1;
    }
    i = 0;
    while i < 34 {
        t[260 + i] = more[i] as i16;
        i += 1;
    }
    t
};

const FRAME: u64 = 128 + 176 + 288 + 4096;
const MAGIC: u64 = 528 << 32 | 0x4650_8001;

impl Arch for A64 {
    const REGISTERS: &'static [Register] = registers! {
        "org.gnu.gdb.aarch64.core": "x0" "x1" "x2" "x3" "x4" "x5" "x6" "x7" "x8" "x9" "x10" "x11" "x12" "x13" "x14" "x15" "x16" "x17" "x18" "x19" "x20" "x21" "x22" "x23" "x24" "x25" "x26" "x27" "x28" "x29" "x30" "sp" "pc" "cpsr";
        "org.gnu.gdb.aarch64.fpu": "v0" "v1" "v2" "v3" "v4" "v5" "v6" "v7" "v8" "v9" "v10" "v11" "v12" "v13" "v14" "v15" "v16" "v17" "v18" "v19" "v20" "v21" "v22" "v23" "v24" "v25" "v26" "v27" "v28" "v29" "v30" "v31" "fpsr" "fpcr";
    };

    fn register(s: &State, n: usize, to: &mut Vec<u8>) {
        match n {
            0..32 => to.extend(s.regs[n].to_le_bytes()),
            32 => to.extend(s.pc.to_le_bytes()),
            33 => to.extend(nzcv(s.flags).to_le_bytes()),
            34..66 => s.vecs[n - 34].iter().for_each(|v| to.extend(v.to_le_bytes())),
            66 => to.extend((state_of(s) as u32).to_le_bytes()),
            _ => to.extend((s.regs[FPCR as usize] as u32).to_le_bytes()),
        }
    }

    const GDB: &'static str = "aarch64";

    fn set_register(s: &mut State, n: usize, v: &[u8]) {
        let w = number(v);
        match n {
            0..32 => s.regs[n] = w,
            32 => s.pc = w,
            33 => s.flags = from_nzcv(w as u32),
            34..66 => s.vecs[n - 34] = [w, number(v.get(8..).unwrap_or_default())],
            66 => oxhive_engine_cpu_arm64::put_state(s, w),
            _ => oxhive_engine_cpu_arm64::put_control(s, w),
        }
    }

    const NAME: &'static str = "aarch64";
    const MACHINE: u16 = 183;
    const LEAST: (u32, u32, u32) = (3, 8, 0);
    const STACK: u8 = SP;
    const CALL: u64 = 4;
    const PLATFORM: &'static str = "aarch64";
    const GENERIC: bool = true;
    // mov x8, #139; svc #0
    const BACK: &'static [u32] = &[0xd280_1168, 0xd400_0001];
    const UNKNOWN: i32 = 1;

    fn has() -> [u64; 2] {
        // FP, ASIMD, SHA1, SHA2, CRC32, ATOMICS, CPUID, ASIMDDP; AES and PMULL if the node has them.
        [0x10_09e3 | if oxhive_engine_cpu_arm64::ciphers() { 0x18 } else { 0 }, 0]
    }

    fn begin(s: &mut State) {
        s.regs[HELD as usize] = u64::MAX;
        // `POSITIVE`
        s.round &= !0x80;
    }

    fn stop(s: &State) -> (i32, u64) {
        (1, s.pc)
    }

    const ALIGN: u64 = 4;
    // PROT_BTI
    const PAGES: i32 = 0x10;

    fn unaligned(s: &State) -> Option<u64> {
        oxhive_engine_cpu_arm64::unaligned(s, sys::read::<u32>(s.pc)?)
    }
    fn guards() -> bool {
        !GUARDED.swap(true, std::sync::atomic::Ordering::SeqCst)
    }

    fn other(p: &'static Process<Self>, s: &mut State) -> Other {
        match s.n {
            1 => match semihost::asked(p, s.regs[0] as u32, s.regs[1], true) {
                semihost::Did::Answer(v) => {
                    s.regs[0] = v;
                    s.pc += 4;
                    Other::On
                }
                semihost::Did::End(code) => Other::End(code),
            },
            2 => jump(p, s),
            _ => Other::Signal(libc::SIGILL, 1),
        }
    }

    fn asked(s: &State) -> (i64, [u64; 6]) {
        let r = &s.regs;
        (r[8] as i32 as i64, [r[0], r[1], r[2], r[3], r[4], r[5]])
    }

    fn number(n: i64) -> Option<i64> {
        match n {
            0..294 => Some(CALLS[n as usize] as i64).filter(|n| *n >= 0),
            424..=462 => Some(n),
            _ => None,
        }
    }

    fn answer(s: &mut State, v: i64) {
        s.regs[0] = v as u64;
    }

    fn thread_pointer(s: &mut State, v: u64) {
        s.regs[THREAD as usize] = v;
    }

    fn enter(s: &mut State, c: &Coming) -> bool {
        // First a pair as that of any function, for who follows them.
        let pair = (c.stack.unwrap_or(s.regs[SP as usize]) & !15).wrapping_sub(16);
        let sp = pair.wrapping_sub(FRAME);
        let (info, context) = (sp, sp + 128);
        let mut head = [0u64; 22];
        head[2] = c.alt.at;
        head[3] = c.alt.flags as u64;
        head[4] = c.alt.size;
        head[5] = c.mask;
        let mut regs = [0u64; 36];
        regs[0] = c.address;
        regs[1..33].copy_from_slice(&s.regs[..32]);
        regs[33] = s.pc;
        regs[34] = nzcv(s.flags) as u64 | std::mem::take(&mut s.regs[BRANCH as usize]) << 10;
        let mut point = [0u64; 66];
        point[0] = MAGIC;
        point[1] = state_of(s) | s.regs[FPCR as usize] << 32;
        for (i, v) in s.vecs[..32].iter().enumerate() {
            point[2 + 2 * i..4 + 2 * i].copy_from_slice(v);
        }
        let all = sys::write(pair, [s.regs[29], s.regs[30]]) && sys::write(info, c.info) && sys::write(context, head) && sys::write(context + 176, regs) && sys::write(context + 464, point) && sys::write(context + 464 + 528, 0u64);
        if !all {
            return false;
        }
        s.regs[0] = c.number as u64;
        s.regs[1] = info;
        s.regs[2] = context;
        s.regs[29] = pair;
        s.regs[30] = c.back;
        s.regs[SP as usize] = sp;
        s.pc = c.function;
        true
    }

    fn leave(s: &mut State) -> Option<u64> {
        let context = s.regs[SP as usize] + 128;
        let head: [u64; 22] = sys::read(context)?;
        let regs: [u64; 36] = sys::read(context + 176)?;
        let point: [u64; 66] = sys::read(context + 464)?;
        if point[0] != MAGIC {
            return None;
        }
        s.regs[..32].copy_from_slice(&regs[1..33]);
        s.pc = regs[33];
        s.flags = from_nzcv(regs[34] as u32);
        for (i, v) in s.vecs[..32].iter_mut().enumerate() {
            *v = [point[2 + 2 * i], point[3 + 2 * i]];
        }
        oxhive_engine_cpu_arm64::put_control(s, point[1] >> 32);
        oxhive_engine_cpu_arm64::put_state(s, point[1] & 0xffff_ffff);
        s.regs[HELD as usize] = u64::MAX;
        Some(head[5])
    }
}

/// A jump by a register when there are pages that only take it in some places.
fn jump(p: &Process<A64>, s: &mut State) -> Other {
    let Some(c) = sys::read::<u32>(s.pc) else { return Other::Signal(libc::SIGILL, 1) };
    let r = c >> 5 & 31;
    let to = if r == 31 { 0 } else { s.regs[r as usize] };
    let from = p.maps.lock().at(s.pc).is_some_and(|(_, p)| p.prot & A64::PAGES != 0);
    let call = c >> 21 & 3 == 1;
    if call {
        s.regs[30] = s.pc + 4;
    }
    s.pc = to;
    let how = if call { 2 } else if from && !matches!(r, 16 | 17) { 3 } else { 1 };
    if p.maps.lock().at(to).is_none_or(|(_, p)| p.prot & A64::PAGES == 0) {
        return Other::On;
    }
    let takes = match sys::read::<u32>(to) {
        // bti c, paciasp, pacibsp; bti j; bti jc
        Some(0xd503_245f | 0xd503_233f | 0xd503_237f) => how != 3,
        Some(0xd503_249f) => how != 2,
        Some(0xd503_24df) | None => true,
        // Those that stop.
        Some(c) => c & 0xffe0_001f == 0xd420_0000 || c & 0xffe0_001f == 0xd440_0000,
    };
    if takes {
        return Other::On;
    }
    s.regs[BRANCH as usize] = how;
    Other::Signal(libc::SIGILL, 1)
}

fn state_of(s: &State) -> u64 {
    oxhive_engine_cpu_arm64::state(s)
}

/// N Z C V at the top, from the form of the state, where C is turned.
fn nzcv(f: u32) -> u32 {
    (f >> 15 & 1) << 31 | (f >> 14 & 1) << 30 | (f >> 8 & 1 ^ 1) << 29 | (f & 1) << 28
}

fn from_nzcv(p: u32) -> u32 {
    1 << 9 | (p >> 31) << 15 | (p >> 30 & 1) << 14 | (p >> 29 & 1 ^ 1) << 8 | p >> 28 & 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn some_numbers() {
        // write, exit_group, newfstatat, mmap, wait4, getrandom, statx
        for (n, h) in [(64, 1), (94, 231), (79, 262), (222, 9), (260, 61), (278, 318), (291, 332), (435, 435)] {
            assert_eq!(A64::number(n), Some(h), "{n}");
        }
        assert_eq!((A64::number(250), A64::number(-1), A64::number(9999)), (None, None, None));
    }

    #[test]
    fn flags_come_back() {
        for f in 0..16 {
            assert_eq!(nzcv(from_nzcv(f << 28)), f << 28);
        }
    }
}
