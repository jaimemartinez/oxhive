# The little machines of the tests of the translation

291 of the cases of the translation run without Linux: a program of a few kilobytes in a bare machine. This page says what each machine has to have for them. ARM and AArch64 (69 of them) have pages of their own. The options are those of [command-line.md](command-line.md), and the plugins are in [plugins.md](plugins.md).

They are cheap, and they prove the translation of what only the system uses: interrupts, protected memory, pages, traps. **None needs a disk, a network or a screen.**

## What is common

- The program is given with `-kernel`: an ELF without a system. What it writes goes to `-chardev file,path=FILE,id=output`, and always with `-monitor none -display none`.
- It passes if **the program of ours ends with 0** in 120 s. What it writes is not compared.
- `hello`, `memory` and `interrupt` are common to all the architectures here but RISC-V, TriCore and Xtensa: each one alone, and with each of the seven plugins. `memory` reads and writes in all sizes, aligned and not. With `libmem` and its regions, the number of accesses that the plugin counts has to
  be the one that the program says that it made: **each access of the guest is told once**.
- Four with a debugger, for i386, x86-64, ARM and AArch64: GDB over a socket of Unix, stops in memory, the registers, two processors, and a packet that comes when it should not.

## By machine

| | Cases | Options | How it writes | How it ends |
|---|---:|---|---|---|
| x86-64 | 28 | the machine that there is when none is said (`pc`); `-device isa-debugcon,chardev=output`, `-device isa-debug-exit,iobase=0xf4,iosize=0x4` | port 0xE9 | well: 0x2000 of 16 bits to port 0x604, turned off by ACPI. Badly: a value to port 0xF4; the program ends with twice the value plus 1 |
| i386 | 28 | the same | the same | the same |
| s390x | 56 | the machine without a name; `-action panic=exit-failure -nographic -serial chardev:output` | SCLP, written as ASCII | well: a disabled wait whose address ends in 0xFFF. Any other disabled wait is a panic, and the program ends with 1 |
| Xtensa | 39 | `-M sim -cpu dc232b -nographic -semihosting -icount 6` | `simcall` | `simcall` with A2 = 1: ends with A3 |
| Alpha | 24 | the machine without a name (`clipper`), `-serial chardev:output` | COM1, at 0x3F8 of the ports: 0xFFFFFD01FC0003F8 | `call_pal halt`: ends with 0 |
| LoongArch | 24 | the machine without a name (`virt`), `-serial chardev:output` | serial port at 0x1FE001E0 | byte 0x34 to 0x100E001C, turned off by ACPI |
| TriCore | 21 | `-M tricore_testboard -cpu tc37x -nographic` | nothing | 4 bytes to 0xF0000000: ends with that value |
| RISC-V of 64 | 2 | `-M virt -display none -semihosting -device loader,file=FILE`; one also with `-icount shift=1` | nothing | semihosting, order 0x20 |

### x86

- x86-64: the program enters as PVH says: the ELF has a note `Xen` of type 18 with the address, 32 bits, protected, without pages. i386: multiboot 1, with the addresses in the header (flag 0x10000) and nothing asked for. Both by [pc-machines.md](pc-machines.md).
- **Port 0x604 is that of the firmware**: the block of ACPI of the PIIX4 is at 0x600 only because the firmware puts it there and turns it on. Whoever starts the program without firmware has to leave it so, as well as the segments, the descriptors and the rest that it finds.
- x86-64 turns on pages of 2 MiB for the first 4 GiB, writes and reads there, and stops with `hlt` in a loop.

### s390x

- `hello`, `memory` and `interrupt` use SCLP: the service call, its interrupt, and the orders to say what there is and to write (event of type ASCII, 0x1A). The other programs are of one instruction each, and use nothing: 17, and those of `pgm-specification`, that make an odd jump, an odd `ex`, an `lpswe` that is not
  valid and the like, and look at the code and the length of the program interruption in the low page.
- The entry is that of the ELF, in the 64-bit mode. How a kernel is loaded is in the page of that machine, when there is one. `precise-smc` changes the instruction that comes next. `per` looks at the events of storage and of a successful jump. `sckc` waits for the clock comparator. `unaligned-lowcore` moves the prefix.

### Xtensa

- `sim`: the processor and its memory, no more. RAM where the core `dc232b` has it. The ELF is loaded by the addresses that the processor translates after a reset. **What each core has (its options, registers and instructions) is in files that come from GDB and BFD and are GPL: nobody
  takes them.** It has to be written anew from the manual of the instruction set, with a page that says which options and numbers `dc232b` has, not written yet. The rest of `target/xtensa` is BSD and may be taken (TAKE.tsv says which files).
- `simcall`, with the number in A2 and the arguments in A3, A4, A5. The result goes to A2 and the error to A3, with the numbers of errors of newlib: 1 ends; 3 reads and 4 writes (file, address, length); 5 opens; 6 closes, that for 0, 1 and 2 does nothing; 19 moves; 29 waits for a file; 1000 how many arguments, 1001 their
  size, 1002 the arguments; 1004 fills memory. Another one, -1 and `ENOSYS`. With a character device, 0, 1 and 2 are it: to read when there is nothing is `EAGAIN`, and another file, `EBADF`. Without one, they are those of our own program, so that **a guest with `-semihosting` may open any file of who runs it**: it is off if nobody asks.
- `-icount 6`: each instruction takes 64 ns. `timer` and `interrupt` count on it.

### Alpha

- The program begins without firmware of its own, but calls PALcode: `wrkgp` (55), `wrent` (52), `halt` (0). QEMU has a firmware for that, `palcode-clipper`, with its own licence (GPL): **ours has to be made anew**, with the calls that Linux and these programs use, as "Alpha Architecture Reference Manual" says.
- `kseg` (0xFFFFFC0000000000) is the memory without translating; the ports are 0x101FC000000 after it.

### LoongArch

- The ELF is entered at its address in the direct mode, without translating. The register that turns off is that of the machine `virt`: byte 0x34 = `SLP_EN` and type 5, at 0x1C of its block of events at 0x100E0000. Bit 5 of the register at 0x1FE001E5 says that a character may be written.

### TriCore

- RAM of 2 MiB at 0x80000000, 4 MiB at 0xA1000000, 48 KiB at 0xD4000000 and at 0xD0000000, 16 KiB at 0xF0050000 and 32 KiB at 0xF0060000. A device of 4 bytes at 0xF0000000: only accesses of 4; it reads 0xDEADBEEF. Without a file, or one that is not an ELF for it: `no kernel file 'NAME'` and 1.
- 21 programs of one or a few instructions, with what the manual gives as result: 19 of an instruction and two of C, that call functions and see that the areas of context are given back.

### RISC-V

- The semihosting is that of ARM: `ebreak` between `slli zero, zero, 0x1f` and `srai zero, zero, 7`, the three in the same page. A0 is the order and A1 the address of what is asked. Order 0x20: two words, 0x20026 and the value with which to end. One program looks at `mtval` after each instruction that is illegal, **which has to
  have the bits of the instruction**, and the other at `minstret` around `wfi`.

## What to do first

1. The common programs in x86-64 and i386: the machine is the one that there is already.
2. TriCore, Xtensa and s390x: 116 cases with hardly any machine; nearly all of the work is the translator of each one.
3. LoongArch, and Alpha, that needs its firmware.

## What was not read

The programs of ARM. The description of the core of Xtensa, only its headers. Nothing of this page was run.

Described from: 2026-12-30, QEMU 10.0.16. Opened: `tests/tcg/*/Makefile.softmmu-target`, the start of the programs of each architecture (`boot.S`, `head64.S`, `console.c`, `macros.inc`, `crt.S`), `tests/tcg/riscv64/issue1060.S`, `hw/tricore/tricore_test{board,device}.c`, `hw/xtensa/sim.c`, `target/xtensa/xtensa-semi.c`, `target/s390x/helper.c` in part.
