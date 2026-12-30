# Calls to the kernel, for programs of Linux

What `qemu-ARCH` does with each call that its program makes ([linux-user.md](linux-user.md)). QEMU 10.0.16 answers 386 names, each architecture some 300 of them, with its own numbers. **Most are only translated**: what they do is in the manual pages of Linux, section 2. Here is the order in which to do them, the common rule, and those that do NOT do what the kernel does.

## In what order

Each common test program counts for 200 cases: 25 architectures, by itself and with seven plugins. So one call that a program needs holds back 200 cases, and one that all need holds back all.

| | Calls | Cases that wait |
|---|---|---|
| 1. **What the C library does before and after any program** | `brk`, `mmap`, `munmap`, `mprotect`, `set_tid_address`, `set_robust_list`, `rseq`, `prlimit64` or `getrlimit`, `readlinkat` or `readlink`, `getrandom`, `uname`, `fstat`, `newfstatat`, `statx`, `ioctl` (is it a terminal), `write`, `writev`, `exit_group`; `arch_prctl`, `set_thread_area` or that of each architecture | All 5,875 |
| 2. Clocks | `gettimeofday`, `clock_gettime`, `clock_gettime64` (also from the vDSO) | 200 for `vma-pthread` |
| 3. Signals | `rt_sigaction`, `rt_sigprocmask`, `rt_sigreturn`, `sigaltstack`, `tgkill`, `kill`, `getpid`, `gettid` | 200 for each of `signals`, `sigreturn-sigmask`, `sigbus`, `segfault`, `linux-sigrtminmax`, and nearly all that try a fault in each architecture |
| 4. Threads | `clone` (and `clone3`, that gives `ENOSYS`: the library then uses the old one), `futex`, `futex_time64`, `madvise`, `sched_yield`, `exit`, `sched_getaffinity` | 200 for each of `testthread`, `threadcount`, `tb-link`, `munmap-pthread`, `vma-pthread`, `signals`, `sigreturn-sigmask` |
| 5. Maps | `mremap`, `msync`, `shmget`, `shmat`, `shmdt`, `shmctl`, `ipc`, `openat`, `read`, `close`, `unlink`, `ftruncate`, `lseek` | 200 for each of six |
| 6. Processes | `fork` or `clone`, `wait4`, `waitid`, `pipe2`, `execve` | 200 for each of `follow-fork-mode`, `linux-sigrtminmax`, `linux-test` |
| 7. `linux-test` | Files: `getcwd`, `chdir`, `mkdir`, `rmdir`, `rename`, `chmod`, `access`, `symlink`, `utime`, `truncate`, `readv`, `getdents64`; sockets; `setitimer`, `getitimer`, `nanosleep`, `getrusage`, `select`, `fcntl` | 200. All in one program: until the last one is there none of the 200 passes |
| 8. Timers | `timer_create`, `timer_settime`, `timer_delete` | 200 (`signals`) |
| 9. The others | | None directly |

The first row is what a C library of today does in general, and not a list taken from running: with `-strace` of our own program it is seen at once what is missing.

## The rule for all

1. The arguments have the width of the guest. In those of 32 bits, a number of 64 comes in two registers, in the order of its bytes, and **in some architectures the first has to be an even one** (ARM, MIPS of 32 bits, PowerPC, Xtensa and some calls of SH4): then one register is left out.
2. Each address is looked at before it is used, in all its length: reading for what goes in, writing for what comes out. `EFAULT` if not. An address with a tag loses it, except in `brk`, `mmap`, `mremap` to a new address, and shared memory.
3. Structures are copied piece by piece with the order, widths and holes of the guest. What is only a datum for its owner (`epoll_data`, the value of a signal) goes as it is, but in the order of its bytes.
4. The flags that have other numbers in that architecture are changed one by one: those of `open`, of `mmap`, `fcntl`, sockets, terminals, `clone`, limits.
5. The error comes back with the number of the guest.
6. **Those that may wait may be interrupted by a signal without losing it.** They are: `read`, `write`, their relatives with vectors and positions, `openat`, `wait4`, `waitid`, `execve`, `pselect6`, `ppoll`, `epoll_pwait`, `futex`, `rt_sigsuspend`, `rt_sigtimedwait`, `kill`, `tkill`, `tgkill`, `nanosleep`, `clock_nanosleep`, `fcntl`, `ioctl`, `flock`, `copy_file_range`, `connect`, `accept4`, `sendto`, `recvfrom`, `sendmsg`, `recvmsg`, those of messages, `semtimedop`, `mq_timedsend`, `mq_timedreceive`.
7. An absolute path is looked for first under `-L` in: `open` and its relatives, `stat` and its relatives, `access`, `readlink`, `statfs`, `futimesat`, `utimensat`, `acct`, `inotify_add_watch`. Not in the others (`faccessat` is one of them).
8. Those that do not exist: `ENOSYS`, and with `-d unimp`, `Unsupported syscall: N`.

## Those that are different

**Memory**

- `brk`: below the first value, or if it cannot grow, gives the present one, without error (Alpha: `ENOMEM`). It never takes the place of another map. What it leaves is given back.
- `mmap`: size 0, a position or a fixed address that is not of a page of the guest, or a permission that does not exist, `EINVAL`; a size that overflows or a fixed place out of its space, `ENOMEM`; fixed without replacing, `EEXIST`. With a page of the host greater than that of the guest, a shared file that does not fall in its place is `EINVAL`.
- **The first shared map, or the first thread**, makes all that was translated useless: from then on the exclusive accesses have to be true ones.
- `mprotect` out of the space of the guest, `ENOMEM`; not in a page, `EINVAL`. Taking the permission to execute, or giving that to write, throws away what was translated there.
- `mremap` keeps to the space of the guest; old size 0 makes a second map of the same thing, only if it may move.
- `madvise`: all are taken as advice and give 0, but `DONTNEED`, that has to leave zeros, and `WIPEONFORK` and `KEEPONFORK`, that give `EINVAL` if they cannot be done.
- `shmat`: at the multiple that the architecture asks for; rounding if allowed; over something, `EINVAL`. `shmdt` of what is not the beginning of one, `EINVAL`.
- `shmget`, `semget`, `msgget` and their relatives by themselves, and also all together in `ipc`; sockets, in `socketcall`.

**Processes and threads**

- `clone`. The order of the arguments is one of four, by architecture. With `VFORK`, it is a `fork`. With `VM`, only a complete thread (`VM`, `FS`, `FILES`, `SIGHAND`, `THREAD`, `SYSVSEM`), else `EINVAL`. Without `VM`, a `fork`: only with `SIGCHLD` as signal of the end, and without new spaces of names, else `EINVAL`. `DETACHED` and `IO` are ignored. The number of the thread is written in both places before either goes on.
- `exit` ends the thread; writes 0 where it was asked to and wakes whoever waits there; if it is the last, it is the end of the program. `exit_group`, the end: plugins and debugger are told.
- `set_tid_address` keeps the address and gives the number of the thread.
- `set_robust_list`, `get_robust_list`, `rseq`, `clone3`: `ENOSYS`. The library knows how to live without them.
- `futex`: the value is compared in the order of the guest. The operations with inheritance of priority exist only if the order is that of the host. Unknown ones, `ENOSYS`.
- `execve`, `execveat`: `/proc/self/exe` is the program. It is the kernel who begins the new one.
- `wait4` and the others: the signal inside the state is changed to that of the guest.
- `prctl`: name, signal at the death of the father, and some twenty without an address, are passed. `SECCOMP`, `MM`, `TSC`, `THP_DISABLE`, `ENDIAN`, `FPEMU`, `SYSCALL_USER_DISPATCH`, `EINVAL`: they would break our own program. Those of vectors, tags and keys of ARM, and of floating point of MIPS, act on the emulated processor. Another, `EINVAL`, and it is told.
- `setrlimit`, `prlimit64`: those of addresses, data and stack give 0 **and change nothing**, because they would limit us.
- `sched_getaffinity`: size not a multiple of a word, `EINVAL`.

**Signals**

- `rt_sigaction`: another size of mask, `EINVAL`; of `KILL` or `STOP`, `EINVAL`. One of real time that has no place in the host gives 0 and never comes. What is ignored is ignored in the host too, so as not to interrupt.
- `rt_sigprocmask` changes the mask of the guest; `SEGV` and `BUS` are never masked in the host.
- `sigaltstack`: smaller than the least, `ENOMEM`; while it is in use, `EPERM`; unknown flags, `EINVAL`.
- The one that a fault makes goes first, and if it was masked or ignored it kills. The others go from the least number up. **Of each number only one is kept**, those of real time too: a guest that sends two before the first is taken gets one. The kernel keeps all: ours has to.
- The mask during the handler: that which there was, that of the action, and itself unless `NODEFER`. `RESETHAND` goes back to the default after.
- `TSTP`, `TTIN`, `TTOU` by default stop the process; `CHLD`, `URG`, `WINCH`, `CONT` do nothing; all others kill.
- `-t` badly written: `Malformed target signal in QEMU_RTSIG_MAP`, the same with `host signal` and `signal count`; `N is not a target rt signal`; `N is not a host rt signal`; `N already maps M`; `N is already mapped to M`; `No rt signals left for interrupt and SIGABRT mapping`. By default, from the third of those of the C library of the host on.

**Files and system**

- `openat` and its relatives: the files made up of `/proc`. `readlinkat` of `/proc/self/exe`: the program; size 0, `EINVAL`.
- `ioctl`: only those that are known, some 520 in all, each with its structure. Another, `ENOTTY`, and it is told.
- `uname`: the machine of the guest, and the version as said in linux-user.md.
- `timer_create`: at most 32 at once, then `EAGAIN`.
- `getpagesize`: that of the guest.
- `sendfile`, `splice`, `copy_file_range`: with the positions of the guest.
- Sockets of `netlink`, `signalfd`, `eventfd`, `inotify` and `timerfd`: also what is read and written by them is translated. A number of file that is closed or used again forgets it.
- Those that the kernel keeps for the administrator (`mount`, `reboot`, `swapon`, `sethostname`, `pivot_root`, `settimeofday`…) are passed: it is the host who says no. **With the administrator's rights the guest rules the host.**

**Only translated**, by the rule above: all those that are not named here, among them those of files, owners, extended attributes, clocks, priorities, messages, `epoll`, `memfd_create`, `getrandom`, `membarrier`, capabilities, `pidfd_*`, `name_to_handle_at`, `fsopen` and its family.

## Better than there

- Real time signals are kept all, in order.
- `MADV_DONTNEED` always leaves zeros: there, when it cannot, it says that it did and leaves what was.
- Robust lists: ours sees the end of each thread, so it can go over them by itself.
- `clone3` and `rseq` may come later: the tests do not ask for them.

## What was not read

The structures of each `ioctl`; the exact text of `-strace` (nobody compares it: only that it does not fail); `netlink`; the shape of the frame of a signal in each architecture, that goes in its page. The numbers of the calls are in the headers of Linux for each architecture (`unistd.h`, `syscall.tbl`), that say themselves that programs may use them. Nothing of this page was run.

Described from: 2026-12-30, QEMU 10.0.16. Opened: `linux-user/syscall.c`, of which the first part of the calls, `brk`, `clone`, `prctl`, `execve`, `futex`, `ioctl` and some thirty more were read, and of the others only their names; `linux-user/mmap.c`; `linux-user/signal.c`.
