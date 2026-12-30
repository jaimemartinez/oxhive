# Programs of Linux, architecture by architecture

What each one has of its own when a program of Linux runs by itself. What is common is in [linux-user.md](linux-user.md), and the calls are in [linux-calls.md](linux-calls.md). ARM has pages of its own. Of the some 227 cases that each architecture has here, some 190 are the same small programs with
each plugin, and 11 with a debugger: **what is in the tables below, and the instructions that a C library uses, open nearly all of them.**

## Public documents

The System V ABI of each processor, and its manual. The headers that the kernel gives to programs (`asm/unistd.h`, `asm/sigcontext.h`, `asm/ucontext.h`, `asm/ptrace.h`, `asm/hwcap.h`): numbers of the calls, of the errors and of the signals, and shape of what is left in the
stack for a signal. Here is only what they do not say. The manual pages `syscall(2)`, `clone(2)`, `vdso(7)` and `sigreturn(2)`.

## How the kernel is called

After the call, the program goes on at the next instruction. A call that is interrupted and has to be made again leaves the program **at the instruction of the call, with its registers as they were**. A return from a signal writes no result.

| | Instruction | Number | Arguments | Result | How an error is told |
|---|---|---|---|---|---|
| x86-64 | `syscall` | RAX | RDI RSI RDX R10 R8 R9 | RAX | negative |
| i386; `int 0x80` in x86-64 | `int 0x80`, and in i386 also `syscall` | EAX | EBX ECX EDX ESI EDI EBP | EAX | negative |
| MIPS O32 | `syscall` | $2, from 4000 | $4 to $7; the others from the stack, at 16, 20, 24 and 28 of $29 | $2 | $7 = 1 and $2 positive; else $7 = 0 |
| MIPS N32, N64 | `syscall` | $2, from 6000 and 5000 | $4 to $11 | $2 | the same |
| PowerPC | `sc` | R0 | R3 to R8 | R3 | bit SO of CR0 = 1 and R3 positive; else SO = 0 |
| RISC-V | `ecall` | A7 (T0 in the ABI of 16 registers) | A0 to A5 | A0 | negative |
| s390x | `svc N`; with 0, the number is in R1 | N or R1 | R2 to R7 | R2 | negative |
| SPARC of 32 | `ta 0x10` | G1 | O0 to O5 | O0 | carry of `icc` = 1 and O0 positive; else 0 |
| SPARC of 64 | `ta 0x6d` | G1 | O0 to O5 | O0 | the same with the carry of `xcc` |
| LoongArch | `syscall` | A7 (R11) | A0 to A5 | A0 | negative |
| m68k | `trap #0` | D0 | D1 to D5, A0 | D0 | negative |
| Alpha | `call_pal 0x83` | V0 | A0 to A5 | V0 | A3 = 1 and V0 positive; else A3 = 0. See below |
| Hexagon | `trap0(#1)` | R6 | R0 to R5 | R0 | negative |
| HPPA | to go to 0x100 of page 0 (`ble 0x100(%sr2,%r0)`) | R20 | R26 R25 R24 R23 R22 R21 | R28 | negative. It goes on where R31 says |
| SH4 | `trapa` with any number | R3 | R4 to R7, R0, R1 | R0 | negative |
| MicroBlaze | `brki r14, 8` | R12 | R5 to R10 | R3 | negative. It goes on 4 after R14, and R14 is left there |
| Xtensa | `syscall` | A2 | A6 A3 A4 A5 A8 A9 | A2 | negative |

- An error is a value from -515 to -1 in PowerPC and SPARC, and from -1133 to -1 in MIPS. A larger number is a result, although it looks negative: an address, for example.
- **MIPS O32**: a number that the architecture does not have gives `ENOSYS`. Only the calls that have more than four arguments read the stack: if it cannot be read, the call answers with that error and is not made.
- **Alpha**: some calls may give a result that looks like an error (`getpriority`, `ptrace` and the like). For those, V0 is 0 when the result is written, and then A3 = 0. `getxpid`, `getxuid` and `getxgid` give a second result in A4.
- **SPARC**: `pipe` gives its second result in O1. After `fork`, O1 is 1 in the child and 0 in the father.
- MIPS, SH4, Alpha and SPARC give the second end of `pipe` in a register: $3, R1, A4 and O1.
- PowerPC does not say that it has `scv`, so nobody calls with it.
- A guest that makes an exception loses its reservation (`ll`/`sc` and the like) in Alpha, PowerPC and SH4. In the others too, each time a signal enters.

## The start, the threads

The rest of the registers begin at 0, unless the processor gives them another value when it is turned on.

| | Stack | The first instruction, and what else | Pointer of the thread |
|---|---|---|---|
| x86-64 | RSP | | the base of FS |
| i386 | ESP | EDX = 0: there is nothing to do at the end | an entry of the GDT, 6, 7 or 8, with GS |
| MIPS | $29 | a bit 0 set: MIPS16 or microMIPS | register `UserLocal`, that `rdhwr $29` gives |
| PowerPC of 32 | R1 | | R2 |
| PowerPC of 64 | R1 | ABI 1 (the bits 0 and 1 of the flags of the ELF are less than 2): the entry is a descriptor; its first word is the address and the second goes to R2. ABI 2: R12 has the address | R13 |
| RISC-V | X2 | | X4 |
| s390x | R15 | PSW: 64 bits, user, primary space | A0 the upper half, A1 the lower one |
| SPARC | O6, 16 words lower, and less 2047 in 64 | the next one, 4 after | G7 |
| LoongArch | R3 | | R2 |
| m68k | A7 | SR = 0 | kept by the kernel: `get_thread_area`, `set_thread_area` |
| Alpha | R30 | | what `call_pal rduniq` gives |
| Hexagon | R29 | USR = 0x56000 | UGP |
| HPPA | R30, 64 bytes above, for the stack grows up | R24 = arguments, R25 = how many, R23 = 0, R31 = the entry; privilege 3 in the two low bits of the address | CR27 |
| SH4 | R15 | | GBR |
| MicroBlaze | R1 | | R21 |
| Xtensa | A1 | window 0, and it is the only one in use. In FDPIC: A4 the map of the program, A5 that of the interpreter, A6 the dynamic section of the interpreter, or that of the program if there is none | `THREADPTR` |

- **A new thread** begins after the call with its own stack, if one was given, with 0 as result (and as said above for errors) and the pointer of its thread. In Alpha, A4 = 1 in the child, and 0 in the father unless it asked for `CLONE_SETTLS`. In HPPA it goes on where R31 says.
  In Xtensa, with a stack of its own, it begins in window 0. In SPARC, with a stack of its own, it begins without any window to give back.
- **Pages** of 4,096 bytes for the loader; 8,192 in Alpha and m68k. SPARC of 64 and others have their own size: that of the processor.
- **The program may run code in its stack**, if its ELF does not say otherwise, in i386, PowerPC of 32, MIPS and LoongArch.
- **PowerPC**: before all the pairs of information go two of type `IGNOREPPC` (22), with 22 as value; then `DCACHEBSIZE`, `ICACHEBSIZE` and `UCACHEBSIZE` = 0. The C library finds the pairs by them.
- **i386**: if there is a vDSO, `SYSINFO` with its entry. **Platform**: `x86_64`; in i386, `i386`, `i486`, `i586` or `i686` by the family of the processor; `PARISC`. **In MIPS**, the platform of base: the most that it has among `mips`, `mips2`, `mips32`, `mips32r2`, `mips32r5`, `mips32r6`, `mips3`,
  `mips4`, `mips5`, `mips64`, `mips64r2`, `mips64r5` and `mips64r6`; one of 64 goes before.
- **What it says that it has** (`HWCAP`) comes from the model of processor. x86: CPUID 1, EDX. RISC-V: the letters I M A F D C V of `misa`. Alpha: what `amask` takes away. MIPS: R6, MSA, Loongson MMI and EXT, and nothing else. SH4: always FPU, and LLSC in the SH4A. SPARC of 32: `FLUSH`, `STBAR`, `SWAP` and
  `MULDIV`. s390x: `esan3`, `zarch` and `highgprs` always. LoongArch, m68k, Hexagon, Xtensa, MicroBlaze and HPPA: 0.

### MIPS: the mode of the floating point

It is chosen with what the program and its interpreter say of themselves (`.MIPS.abiflags`), as the document "MIPS O32 ABI - FR0 and FR1 Interlinking" and the header `asm/elf.h` tell. If there is no mode for both: `Can't find a matching FPU mode`, and it ends with 1. If the flags of the ELF ask for the
other form of NaN (`NAN2008`) and the processor cannot change it: `ELF binary's NaN mode not supported by CPU`, and 1.

RISC-V: a processor of 16 registers with a program that is not of that ABI: `Incompatible ELF: RVE cpu requires RVE ABI binary`, and 1. x86-64 with a processor without long mode: `The selected x86 CPU does not support 64 bit mode`, and 1.

## A signal

What is left in the stack has the shape that the headers say. When the function begins:

| | Aligned to | Number, information, context | Where it returns |
|---|---|---|---|
| x86-64 | 16, less 8 | RDI, RSI, RDX; RAX = 0 | the function that the program gave, which is compulsory: without it, `SIGSEGV` |
| i386 | 16, less 4 | in the stack, and besides EAX, EDX and ECX | that of the program, or ours |
| MIPS | 8, after leaving 32 bytes free | $4, $5, $6; $25 = the function; in the old form $5 = 0 and $6 = the context | $31, ours |
| PowerPC | 16 | R3, R4, R5, and R6 = all of it; old form: R3, and R4 = the context | LR, ours. R1 is lower, and there is a link to the one before |
| RISC-V | 16 | A0 A1 A2 | RA, ours |
| s390x | 8 | R2 R3 R4; R5 = 0. Old form: R2, R3 = the context, R4 to R6 = 0 | R14: that of the program, or ours |
| SPARC of 32 | 16 | O0, O1, O2 = the registers; old form: O1 and O2 the registers | O7: that of the program, or ours, minus 8 |
| SPARC of 64 | 16 | O0, O1, O2 = O1 | O7: that of the program |
| LoongArch | 16 | A0 A1 A2 | R1, ours |
| m68k | 8 | in the stack | in the stack, ours |
| Alpha | 32 | R16 R17 R18; R27 = the function; old form: R17 = 0, R18 = the context | R26: that of the program, or ours |
| Hexagon | 8 | R0 R1 R2 | R31, ours |
| HPPA | 64, going up | R26 R25 R24. The function may be a descriptor: with the bit 1 set, there is the address and R19 | R2, ours |
| SH4 | 8 | R4 R5 R6; old form: R5 = 0, R6 = the context | PR: that of the program, or ours |
| MicroBlaze | 8 | R5 R6 R7 | R15, ours, minus 8 |
| Xtensa | 16 | A2 A3 A4 without windows; with them, A6 A7 A8, as if called with `call4` | A0 or A4: that of the program, or ours |

- There is an **old form**, for who does not ask for `SA_SIGINFO`, in i386, MIPS O32, PowerPC of 32, s390x, SPARC of 32, m68k, Alpha and SH4. The others have only the new one.
- **"Ours"** is a page that only can be read and run, where there is the code that asks for the call `rt_sigreturn` (and `sigreturn`) in the way of the table above; or the function of the vDSO, where there is one. A debugger and the library that unwinds the stack know those instructions, so they have to be the
  ones that the kernel of that architecture uses: they are in the manual page `vdso(7)`, and each ABI has them.
- x86-64 leaves free the 128 bytes under the stack pointer. i386, x86-64: the state of the floating point is aligned to 64, and is that of `XSAVE` if the processor has it, with the two magic numbers of `asm/sigcontext.h`; else that of `FXSAVE`; else that of `FSAVE`. When it
  comes back, without the magic numbers only the old part is taken. FS and GS are 0 in x86-64. TF goes off in the function.
- **What comes back from the program is not trusted.** x86: the two low bits of CS and SS are 3, and of the flags only 0x40DD5 change. s390x: of the PSW, only the space, the condition, the mask of the program and the size of addresses. A space that is not for users becomes the primary one.
  LoongArch: a piece of the context that is unknown, or shorter than it has to be, is `SIGSEGV`.
- PowerPC: FPSCR = 0 in the function, and the order of bytes that of the architecture. SH4: FPSCR = double precision.
- **SH4, gUSA**: with R15 from -128 to -1 and the program before R0, it was in the middle of a sequence that has to be done whole. It goes back to R0 + R15 - 2, and R15 takes R1. At R0 exactly, only R15 takes R1. `testthread` and the C library lean on it.
- MIPS, SH4: in the slot of a jump, it goes back to the jump.
- SPARC, Xtensa: the windows that are not in the stack are written before the frame.
- If the frame does not fit, `SIGSEGV`; if it was that one, it kills.

## What the processor cannot do

An access that is not possible is `SIGSEGV`, and one that has to be aligned and is not, `SIGBUS` with `BUS_ADRALN`, in all of them. The address of the others is that of the instruction, unless it says something else.

| Signal and code | |
|---|---|
| `SIGILL`, `ILL_ILLOPC` | an instruction that there is not: RISC-V, s390x, Alpha, HPPA, SH4, SPARC, Xtensa. In PowerPC, `ILLOPC`, `PRVREG`, `COPROC` or `PRVOPC` by the reason |
| `SIGILL`, `ILL_ILLOPN` | the same in x86 and m68k; in s390x, for operands that cannot be |
| `SIGILL`, code of the kernel | MIPS; LoongArch, with code 0 |
| `SIGILL`, `ILL_PRVOPC` | one that is not for users: SPARC, Xtensa, MicroBlaze, HPPA (which gives `PRVREG` for a register, and `ILLOPC` for the word 0x04000000) |
| `SIGILL`, `ILL_ILLTRP` | m68k, `trap` 1 to 14; SPARC, a trap that nobody has |
| `SIGILL`, `ILL_COPROC` | SPARC of 32, a coprocessor; PowerPC, a unit that is off |
| `SIGTRAP`, `TRAP_BRKPT` | the instruction for that of each one. x86: `int3` has the code of the kernel; MIPS: `break` this one, `teq` and the like that of the kernel; m68k, `trap #15` |
| `SIGFPE`, `FPE_INTDIV` | division by zero: x86, s390x, SPARC (also `ta 2`), m68k, Xtensa, MicroBlaze; MIPS `break 7` and `teq` with 7; Alpha `gentrap` -2 |
| `SIGFPE`, `FPE_INTOVF` | overflow: MIPS (also with the code 6), s390x, m68k (`chk`, `trapcc`), HPPA, Alpha `gentrap` -1 |
| `SIGFPE`, of floating point | by the cause, looked for in this order: invalid, by zero, overflow, underflow, inexact, in MIPS and LoongArch; invalid, overflow, underflow, by zero, inexact, in SPARC and MicroBlaze. HPPA, the last of the order inexact, underflow, overflow, by zero, invalid that is on |
| `SIGFPE`, `FPE_CONDTRAP` | HPPA, a condition that is met |
| `SIGSEGV`, code of the kernel | x86: general protection, `into`, `bound`. HPPA: to run what is not in memory (`SEGV_MAPERR`) |
| `SIGBUS`, code of the kernel | x86: a segment that is not present, or that of the stack |
| `SIGBUS`, `BUS_ADRALN` | Hexagon, to jump to an address that is not aligned; the address told is R31 |
| `SIGSYS` | LoongArch, `asrtle` and `asrtgt` that are not met |
| `SIGEMT`, `EMT_TAGOVF` | SPARC, `taddcctv` and `tsubcctv` |

- **MIPS**: the code of `break` may be in the upper or in the lower half of its field: if it is 1,024 or more, the upper ten bits are taken.
- **s390x**: when a program is told of one of these, except of an access, the PSW is already after the instruction, and the address of the signal is that of the instruction. A data exception looks at the code in FPC: 0 is `ILL_ILLOPN`; 0x80 invalid; 0x40 by zero; 0x20, 0x28, 0x2C overflow; 0x10, 0x18, 0x1C underflow; 0x08, 0x0C inexact.
- **MicroBlaze**: R17 is left 4 after the one that failed; if it was in the slot of a jump, the address is that of the jump.
- LoongArch: LSX and LASX are off when the program begins, and are turned on by themselves with the first instruction that needs them. What a signal leaves in the stack depends on which is on.

## Things of the kernel that a program reaches in other ways

**x86.** GDT of the kernel: code 0x23 and data 0x2B in i386; 0x33 and 0x2B in x86-64. In x86-64, DS, ES, FS and GS begin at 0; in i386, DS, ES, SS with that of data, and FS at 0. Interrupts 3, 4 and 0x80 may be asked for by the program; another is a general protection. `modify_ldt` (0 reads, 1 writes in the old
way, 0x11 in the new one), up to 8,192 entries and the same table for all the threads; `set_thread_area` and `get_thread_area` in i386 and `arch_prctl` in x86-64, with FS and GS: those of the manual pages. `rdtsc` works.

**x86-64, page of old calls**, at 0xFFFFFFFFFF600000: only to be run, never read. To call to +0 is `gettimeofday`, to +0x400 `time` and to +0x800 `getcpu`, with the arguments of a function. If what they point to cannot be written, `SIGSEGV` with that address, except 0, that is taken. Another
place of the page is `SIGSEGV`. `test-vsyscall` tries it, and `/proc/self/maps` shows it as `[vsyscall]`.

**i386, `vm86`.** The mode of 8086, with the calls `vm86` and `vm86old`, as the manual page says. `test-i386` tries it.

**HPPA, page 0**: only to be run. 0xB0: light calls, with the number in R20, that may not be interrupted: 0 compares and changes 4 bytes; 2 the same, with a size of 1, 2, 4 or 8 in R23 (0 to 3) and the values given by address. R26 the address, R25 the old one, R24 the new one. R28: what there was (in 0), or if it
did not change (in 2). R21: 0, or `-EFAULT` if it is not aligned or cannot be written, or `-ENOSYS`. 0xE0: R26 goes to CR27, the pointer of the thread. 0x100: the calls. They return to where R31 says.

**Alpha**: `call_pal` 0x80 and 0x81 are stops (`TRAP_BRKPT` and `TRAP_UNK`); 0x86 (`imb`) does nothing; 0x9E and 0x9F read and write the pointer of the thread; 0xAA (`gentrap`) is a signal by R16: -1 overflow and -2 division of integers; -3 overflow, -4 by zero, -5 underflow, -6 invalid, -7 inexact of floating point;
-11 `FPE_FLTUNK`; another one, `TRAP_UNK`.

**SPARC**: `ta 1` a stop, `ta 2` division by zero, `ta 3` writes the windows in the stack, `ta 0x20` and `ta 0x21` read and write `icc` with G1, `ta 0x22` gives the PSR in G1; in 64, `ta 0x6e` and `ta 0x6f` read and write the context. **The windows** go to the stack and come back by themselves when there
are none left: 16 registers from O6 (plus 2047 in 64).

**Xtensa**: the same with its windows, of 4, 8 and 12 registers: the first four go under the stack of who was called, and the others under that of who called the caller, as "The Xtensa ABI" says. `movsp` brings back the one that is missing.

**RISC-V**: call 259, `riscv_flush_icache`, does nothing and answers 0; `ebreak` between its two marks is semihosting, and works here too. **m68k**: `atomic_cmpxchg_32` and `cacheflush` are calls. **s390x**, **MIPS**: `cacheflush` and `sysmips`, as their manual pages.

**vDSO**, with the names and versions of `vdso(7)`: x86-64, i386, PowerPC, RISC-V, s390x, LoongArch and HPPA. What it has inside may just make the call. The others have none, and nothing says that it is missing.

## A core

Regular, with one `PRSTATUS` for each thread, `PRPSINFO`, `AUXV` and what there is in memory. RISC-V, Hexagon, HPPA and SPARC leave none. The registers go as in `asm/ptrace.h` and `asm/elf.h` of each one; MIPS leaves $26 and $27 as 0.

## What the tests ask

- `sigbus`, `sha1`, `sha512`, `threadcount`, `testthread`, `signals`, `linux-test` and the rest of the common ones: in all.
- `noexec`, `vma-pthread`, `test-mmap`: when it changes what may be run, what was translated of it is not used any more.
- x86: `test-i386` and its kin compare each result **and each flag**, with those of the manual that stay undefined left out by the test itself; `test-vsyscall`, `cmpxchg`, `adox`, `test-flags`, `cross-modifying-code`, `fma`, `test-avx`, `test-mmx`, `test-sse` and the like, with what a real processor gave.
- s390x has 85 of its own, Hexagon 79: nearly all of a few instructions each. In the rest, from none to seven.

## Faults that are not to be repeated

- With an exception that it does not expect, QEMU writes the registers and ends by itself. Ours says which one it was, in one line, and gives the program the signal that Linux would give.
- Alpha, `gentrap` -4, division by zero of floating point: QEMU gives `TRAP_UNK`. Linux gives `FPE_FLTDIV`, and so does ours.
- SPARC of 32, a signal whose function has no way back given: a function comes back to O7 + 8, so O7 has to be 8 less than our code. As read, QEMU does not take the 8 away. The C library gives its own, so it is not noticed. Not tried.
- An `into` or a `bound` in x86 is `SIGSEGV` with the code of the kernel in Linux too: it is right, although it looks wrong.

## What was not read

`bFLT`, FDPIC in detail, the o32 flags of MIPS one by one, the details of `vm86`, the text of `/proc/cpuinfo` in each one, and OpenRISC, which has no case here. Nothing of this page was run: the judge will do it with the program of ours. Where this page and a header of the kernel do not say the same, the header is right, and
whoever finds it writes it here.

Described from: 2026-12-30, QEMU 10.0.16. Opened: `linux-user/{x86_64,i386,mips,mips64,ppc,riscv,s390x,sparc,loongarch64,m68k,alpha,hexagon,hppa,sh4,microblaze,xtensa}/{cpu_loop.c,target_cpu.h}`, `signal.c` of the same (in part: PowerPC, SPARC and LoongArch), `linux-user/elfload.c` (what is of each architecture), `linux-user/syscall.c` (segments of x86).
