# Programs of Linux of another architecture

`qemu-ARCH PROGRAM`: one program of Linux, of another architecture, over the kernel of the host. There is no machine: what the program asks of the kernel is translated and asked of ours. Oxhive does not use it, but **5,875 of the 19,237 tests run this way**, almost the same programs in each architecture; 4,879 of all have a plugin too ([plugins.md](plugins.md)). What is here is common to all; what is of each architecture (registers, numbers of the calls, shape of the signals) goes in its page.

## Public documents

The manual of QEMU, "User Mode Emulation" (<https://www.qemu.org/docs/master/user/main.html>); System V ABI, general and of each processor; ELF; the manual pages of Linux, sections 2, 5 (`proc`, `elf`) and 7 (`signal`, `vdso`); GDB, "Remote Protocol". The shapes of the structures are those of the headers that the kernel gives to programs.

## Names of the programs

`qemu-` and: `aarch64`, `aarch64_be`, `alpha`, `arm`, `armeb`, `hexagon`, `hppa`, `i386`, `loongarch64`, `m68k`, `microblaze`, `microblazeel`, `mips`, `mipsel`, `mips64`, `mips64el`, `mipsn32`, `mipsn32el`, `or1k`, `ppc`, `ppc64`, `ppc64le`, `riscv32`, `riscv64`, `s390x`, `sh4`, `sh4eb`, `sparc`, `sparc32plus`, `sparc64`, `x86_64`, `xtensa`, `xtensaeb`.

## Options

`qemu-ARCH [options] PROGRAM [arguments]`. With one dash or two. They end at `--` or at the first that has no dash. **First those of the environment are read, then those of the line, that win**; `-E`, `-U` and `-plugin` add up.

| Option | Variable | |
|---|---|---|
| `-h`, `-help` | | The help, and ends with 0 |
| `-g PORT` | `QEMU_GDB` | Waits for a debugger: see below |
| `-L PATH` | `QEMU_LD_PREFIX` | Absolute paths are looked for first under it. By default, that of the build (`/usr/gnemul/qemu-ARCH`) |
| `-s SIZE` | `QEMU_STACK_SIZE` | Stack, in bytes, or with `k`, `K`, `M`. By default 8 MiB (80 in HPPA), or the limit of the host if it is greater and has an end. Never less than 32 pages of the guest. 0 gives the help and ends with 1 |
| `-cpu MODEL` | `QEMU_CPU` | `help` lists them **and ends with 1** |
| `-E A=B[,C=D]` | `QEMU_SET_ENV` | Variables for the program |
| `-U A[,B]` | `QEMU_UNSET_ENV` | Those taken away |
| `-0 NAME` | `QEMU_ARGV0` | What the program sees as its name |
| `-r VERSION` | `QEMU_UNAME` | The version of the kernel that it sees |
| `-B ADDRESS` | `QEMU_GUEST_BASE` | What is added to each address of the guest |
| `-R SIZE` | `QEMU_RESERVED_VA` | Keeps that much, with `k`, `M`, `G`. 0 is the default |
| `-t LIST` | `QEMU_RTSIG_MAP` | Signals of real time: threes of (the guest's, the host's, how many) |
| `-d LIST`, `-D FILE`, `-dfilter RANGES` | `QEMU_LOG`, `QEMU_LOG_FILENAME`, `QEMU_DFILTER` | The log, as in a machine. `-d` with nothing that exists lists them and ends with 1 |
| `-p SIZE` | `QEMU_PAGESIZE` | Does nothing. If it is not that of the host it warns: `Deprecated page size option cannot change host page size (N)` |
| `-one-insn-per-tb` | `QEMU_ONE_INSN_PER_TB` | |
| `-tb-size SIZE` | `QEMU_TB_SIZE` | |
| `-strace` | `QEMU_STRACE` | Writes each call and its result |
| `-seed N` | `QEMU_RAND_SEED` | What is given as random is always the same |
| `-trace …` | `QEMU_TRACE` | |
| `-plugin …` | `QEMU_PLUGIN` | |
| `-version` | `QEMU_VERSION` | `qemu-ARCH version 10.0.16`, the line of the copyright, and ends with 0 |
| `-perfmap`, `-jitdump` | `QEMU_PERFMAP`, `QEMU_JITDUMP` | For `perf` of Linux |
| `-xtensa-abi-call0` | `QEMU_XTENSA_ABI_CALL0` | Only Xtensa |

A variable of those without a value counts by being there, even when it is empty.

| Fault, and it ends with 1 | Text |
|---|---|
| An option that there is not | `qemu: unknown option 'X'` |
| Its value is missing | `qemu: missing argument for option 'X'` |
| No program | `qemu: no user program specified` |
| It cannot be opened, or loaded | `Error while loading PROGRAM: ` and the text of the error, **to the ordinary output** |
| `-R` | `Reserved virtual address too big`; `Unrecognised -R size suffix 'X'`; `Reserved virtual address not aligned mod SIZE` |
| `-B` | `Requested guest base X does not satisfy host minimum alignment (0xN)`; `PROGRAM: requires virtual address space that is in use (omit the -B option or choose a different value)` |
| There is no room | `PROGRAM: Unable to find a guest_base to satisfy all guest address mapping requirements`, and the ranges |

**When the kernel starts it by itself** (`binfmt_misc`): with the flag O the program comes already open and is not opened by its path; with the flag P there is one argument more, the name that the caller gave, that is what the program has to see as its own.

## Processor when none is said

It depends on the flags of the header of the program in some.

| | |
|---|---|
| x86_64, i386, RISC-V | `max` |
| ARM, both; OpenRISC | `any` |
| MicroBlaze | `any`, with its order of bytes |
| m68k | `m68040`; `any` if it is ColdFire |
| MIPS of 32 bits | release 6, `mips32r6-generic`; microMIPS, `M14Kc`; MIPS16, `74Kf`; NaN of 2008, `P5600`; else `24Kf` |
| MIPS of 64 | Octeon, `Octeon68XX`; `Loongson-2E`, `Loongson-2F`, `Loongson-3A1000`; release 6, `I6400`; release 2, `MIPS64R2-generic`; else `5KEf` |
| PowerPC | `750`; of 64 bits, `POWER9` |
| Alpha `ev67`; HPPA `hppa`; LoongArch `la464`; s390x `qemu`; SH4 `sh7785` | |
| SPARC | `Fujitsu MB86904`; of 64, `TI UltraSparc II` |
| Hexagon | `v73` for all those that it knows, v5 to v73 |
| Xtensa | `dc232b`; `fsf` if the order is the big one |

## Memory

- The address of the guest is that of the host plus a base, the same for all. **0 is tried first**, that costs nothing; if it cannot be, the first hole from 1 GiB up, at a multiple of 1 GiB or what follows an obstacle, and never less than 16 MiB from the heap of our own program.
- With guests of up to 32 bits over a host of 64, all their space is kept from the beginning, without memory behind it.
- Page: that of the guest. If that of the host is greater, a page of the host is shared by several of the guest, with what they may do put together, and a piece of a file that does not fit is read instead of mapped.
- **Writing where there is code that was already translated** has to be seen: those pages are kept without permission to write; the first write takes the translation away and goes on. The program does not notice, nor does it see it in `/proc/self/maps`.
- An access that cannot be is a signal for the guest, with its address and its reason (there is nothing, or not allowed), at the exact instruction, with its registers as they were.

## The start

The file has to be ordinary and have some permission to execute (else `EACCES`), and ELF of that architecture, or `bFLT` in those that have it (else `ENOEXEC`). A script with `#!` is not taken.

The interpreter that it asks for is looked for first under `-L`. A program without a fixed place, or an interpreter, goes where Linux would put it in that architecture.

**Stack**, from high to low: the strings, the name of the platform, 16 random bytes, the pairs of information, the environment, the arguments, and their number, at the alignment of the architecture. (In HPPA it grows up.) Below it there is a page that cannot be touched. It may be executed if the program says so.

**Pairs**, in this order, after those of the architecture: `PHDR`, `PHENT`, `PHNUM`, `PAGESZ` (that of the guest), `BASE`, `FLAGS` 0, `ENTRY`, `UID`, `EUID`, `GID`, `EGID`, `HWCAP`, `CLKTCK`, `RANDOM`, `SECURE`, `EXECFN`; `HWCAP2`, `BASE_PLATFORM`, `PLATFORM`, `SYSINFO_EHDR` in those that have them; `NULL`.

A vDSO of our own is given in those architectures whose signals or clock need it. It has to be built from our own source: that of QEMU is GPL.

**Version of the kernel**: that of the host, unless it is older than the least that the C library of that architecture takes; then that least. 2.6.32 in most; 3.8.0 AArch64; 3.19 Xtensa; 4.15.0 Hexagon and RISC-V of 64; 5.4.0 RISC-V of 32; 5.19.0 LoongArch. The machine is that of the guest: `armv5tel`, `armv5teb`, `parisc`, `i686`, `ppc64le`, `mips`, `mips64`…

## What it sees in `/proc`

Of itself, by `self` or by its number, these are made up; all others are those of the host:

| | |
|---|---|
| `maps`, `smaps` | With the addresses of the guest, its own permissions, and `[stack]`, `[heap]`, `[vdso]`, `[vsyscall]`. The path begins in the column 73. In `smaps`, sizes, and zeros in what is not known |
| `stat` | Its number, its name (15 letters), `R`, its father, how many threads (field 20), when it began (22), the stack (28); the rest, 0 |
| `auxv`, `cmdline` | Its own |
| `exe` | The program, and not `qemu-ARCH`, also with `readlink` and `execve`. With "do not follow links", `ELOOP` |
| `/proc/net/route` | If the orders of bytes are different |
| `/proc/cpuinfo`, `/proc/hardware` | In some architectures |

## The calls

Each one is translated: its number, its arguments, its structures (in both directions, with the order of bytes and the holes of the guest), its flags, and the error, whose numbers are different in Alpha, HPPA, MIPS and SPARC. One that is not known gives `ENOSYS`, and with `-d unimp` it is told. An address that the guest cannot touch gives `EFAULT`; it never ends the program.

- **A signal that arrives just before a call that may wait must not be lost**: either the call is not begun, or it is interrupted. There is no moment between looking and calling.
- What a signal interrupts begins again if the guest asked for it (`SA_RESTART`), with the same arguments.
- `clone` with shared memory is a thread of the host; without it, `fork`. `vfork` is as `fork`. Other mixtures, `EINVAL`.
- Threads: each one is a processor. Exclusive accesses are true ones between threads; those of a greater size than the host has stop all the others.
- `execve` of a program of the same architecture runs it with our program only if the kernel does so (`binfmt_misc`).

## Signals

The numbers of each architecture are its own. Those of real time do not all fit, for the C library of the host keeps some: which guest's one goes to which host's one is a table, that `-t` changes; two processes of the guest have to have the same one. `SIGABRT` of the guest goes by another of the host, because ours is needed to abort.

At the start, those that were ignored are still ignored, and the mask is that of whoever called.

**A signal that kills**: the program is ended **by that same signal**, so that whoever waits for it sees it. In those that leave a core (`ABRT`, `FPE`, `ILL`, `QUIT`, `SEGV`, `TRAP`, `BUS`), one of the guest is written if the limit is not 0 and the process may be read, `qemu_NAME_DATE-TIME_NUMBER.core`, and to the error output, `qemu: uncaught target signal N (TEXT) - core dumped`: **the same text when the limit did not let any be written**. Nothing is said in the architectures without a core, nor when writing it failed.

The end of the guest is our end, with the same number.

## Debugger

`-g` takes a port (any address: **it should be only ours; see below**), or a path of a socket where `%d` is the number of the process, and `,suspend=n` so as not to wait. By default the program does not begin until one comes, and it stops before the first instruction.

Faults: `gdbstub: missing "suspend" option value`, `gdbstub: unknown option "X"`, `gdbstub: port or path not specified`, and after each one how it is used; `gdbstub: failed to accept connection`.

Over what a machine gives, in a program:

- Threads by process and number (`pN.M`). `qAttached` 0.
- `qXfer:auxv:read`, `qXfer:siginfo:read` (that of the last signal, in the shape of the guest; beyond its end `E01`), `qXfer:exec-file:read`, and the reading of files (`vFile:open`, `pread`, `close`, `readlink`, `setfs`), so that GDB can see `/proc/PID/maps`, **the made up one**.
- `QCatchSyscalls`: `0` none, `1` all, `1;N;…` those, in hexadecimal. It stops before and after: `syscall_entry` and `syscall_return`.
- `fork-events+`: father and son; the debugger stays with the one that it wants and the other goes on by itself.
- Memory that the guest cannot read can be read and written by the debugger.
- A signal stops it before the guest gets it, and it may be changed or taken away. The end: `W` and the number, `X` and the signal.

## What the tests ask

They run as `qemu-ARCH [options] PROGRAM`, in 120 s (more in slow builds), and count as passed with 0. Those of numbers with a point compare all that they write with a kept file, for each architecture: **the bits of each result and its flags**.

| Programs | What of |
|---|---|
| `float_convs`, `float_convd`, `float_madds` | Conversions and multiply-and-add, in the four ways of rounding |
| `sha1`, `sha512` | Whole numbers and memory; `sha512` with several sets of instructions |
| `testthread`, `threadcount`, `tb-link` | Threads; a translation that jumps to another while others change it |
| `signals`, `sigreturn-sigmask`, `linux-sigrtminmax` | Signals to threads, masks, real time |
| `sigbus`, `segfault`, `overflow` | Faults with their reason and their address |
| `test-mmap`, `test-vma`, `munmap-pthread`, `vma-pthread`, `linux-madvise`, `linux-shmat-null`, `linux-shmat-maps`, `prot-none` | Maps, also while other threads run in them |
| `linux-test` | A little of each call: files, times, sockets, shared memory, signals |
| `catch-syscalls`, `follow-fork-mode`, `late-attach` | For the debugger |
| `test-plugin-mem-access` | See [plugins.md](plugins.md) |

With the debugger there are eleven for each architecture, each with a real GDB: the basic one, `auxv`, `siginfo`, the maps, a stop in another thread, the registers (that all have a name and none is repeated), memory that cannot be read, calls, father, son, and coming late. Without a GDB that knows the architecture they are not run.

Besides, each architecture has its own programs.

## Faults that are not to be repeated

- The port of `-g` is open to the whole net, without a key: whoever comes rules the program. Ours has to listen only in the host itself unless another address is said.
- Making up `/proc` in a file with a name when there is no memory file: ours always has one.
- **It is not a fence.** The program does with the host all that its user can do. It has to be said where it is told, and Oxhive must never use it to run what it does not trust.

## What was not read

The calls are in [linux-calls.md](linux-calls.md). Not read: the exact text of `-strace`, the loader by architectures, `bFLT`, FDPIC, and the shape of the core. They go in pages of their own, as each architecture is done. Nothing of this page was run.

Described from: 2026-12-30, QEMU 10.0.16. Opened: `linux-user/{main,exit,linuxload,uname}.c`, parts of `linux-user/{elfload,signal,syscall}.c`, `linux-user/*/target_elf.h`, `linux-user/*/target_syscall.h` (the least versions and names of machine), `util/path.c`, `gdbstub/user.c`, `tests/guest-debug/run-test.py`, `tests/tcg/multiarch/Makefile.target`, and the names of the programs of `tests/tcg/multiarch`.
