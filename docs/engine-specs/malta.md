# `malta`, the usual machine of MIPS

It is the machine of most functional tests of MIPS ([functional.md](functional.md)). This page says which parts can be taken over, describes those that cannot, and says what each test needs.

Public documents: "MIPS Malta User's Manual" (MD00048), "MIPS32 / MIPS64 Architecture For Programmers", "MIPS Coherent Processing System" manuals of the I6400, and the data sheets of the GT-64120A and of the PIIX4.

## What can be taken over

These files have an MIT header and are in `TAKE.tsv`: `hw/mips/{malta,mips_int}.c`, `hw/pci-host/gt64120.c`, `hw/isa/piix.c`, `hw/i2c/smbus_eeprom.c`, `hw/ide/piix.c`, `hw/usb/hcd-uhci.c`, `hw/net/{pcnet,pcnet-pci}.c`, `hw/display/cirrus_vga.c`, `hw/char/{serial,serial-mm}.c`, `hw/intc/i8259.c`, `hw/timer/i8254.c`, `hw/rtc/mc146818rtc.c`, `hw/block/fdc.c`, `hw/input/pckbd.c`. So the board, its memory, its bridge and nearly all its chips need no description: whoever writes them opens those files, and no others beside them.

**They call things that are not free**: the small program that starts a kernel, the coherent system of the I6400, the flash memory (its page is `flash.md`), the power chip of the PIIX4 (`hw/acpi/piix4.c`), the super I/O, and the processor itself. Those files are not to be opened. The first two are below.

## The small program that starts a kernel

With `-kernel` there is no firmware: the machine writes a few instructions where the processor starts. What they have to do, in this order:

1. What the board asks for first: writes of a constant of 32 bits, or of the size of a register of the processor, to a fixed address. These set the windows of the bridge.
2. Load the stack pointer and the first four arguments, those that are given, with constants of the size of a register.
3. Jump to the address where the kernel starts. The instruction after the jump runs before it: it does nothing.

- They are ordinary instructions that are in every release, the sixth too; so the jump is that which also links. A 64-bit constant is made in pieces of 16 bits with shifts, and only on a processor of 64 bits.
- An `I7200` runs nanoMIPS: the same, in its own instructions.
- The address of the constants is in the part of memory that is not cached, so that nothing has to be set up before.
- Only the effect counts. Our own can be shorter, or there may be none: the processor may start at the kernel with its registers and the bridge already as they would be left, which also saves the time. If it is done so, a reset has to leave them in the same way.

## The coherent system

A processor model with global configuration registers (bit 29 of `Config3`), such as the `I6400`, has all its processors in one system, with three devices of its own; the others have none of this, and their only interrupts are those of the processor. In `malta` the output of the interrupt controller of the PC goes then to input 3 of the global one, and not to the processor. The lists give all that answers: any other address reads 0 and does nothing.

At reset only the first processor runs. The others start with the power controller, and begin at their reset address.

### Configuration registers

32 KiB, at first at 0x1fbf8000 or where the processor says that they are. Registers of 32 or 64 bits.

| Address | Is | Notes |
|---:|---|---|
| 0x0000 | Configuration | 0: one core |
| 0x0008 | Its own base | It moves; the processors see it at once in their own register, shifted 4 to the right. Bits 15 to 47 |
| 0x0030 | Revision | 0x800 |
| 0x0080 | Base of the interrupt controller | Bit 0 turns it on; the address is in multiples of 128 KiB |
| 0x0088 | Base of the power controller | The same, in multiples of 32 KiB |
| 0x00d0, 0x00f0 | There is an interrupt controller; there is a power controller | 1 |
| 0x0130 | Second level cache | Bit 20: it is bypassed |

At 0x2000 there is a block for the processor that reads, and at 0x4000 the same block for the one that it has chosen:

| Address | Is |
|---:|---|
| +0x10 | How many processors, less 1 |
| +0x18 | Which one is chosen, 0 to 7. One that there is not leaves it as it was |
| +0x20 | Reset address, in multiples of 4 KiB; at first 0xbfc00000. It counts at once |

A reset turns both controllers off and chooses processor 0.

### Power controller

24 KiB. At 0x2000 (its own core) and 0x4000 (the other), the same: +0x28, write the processors that are to run, a bit for each one; +0x20, those that are to stop; +0x30, read which ones run. To run one that already runs does nothing. One that starts is reset first.

### Global interrupt controller

128 KiB, 128 inputs in this system (up to 256, in eights, and up to 32 processors). Its count goes at **100 MHz**, and has 32 bits: the high halves read 0.

| Address | Is |
|---:|---|
| 0x0000 | Configuration: number of processors in bits 0 to 7; inputs / 8 less 1 in 16 to 23; bit 28 stops the count, and is the only one that is written |
| 0x0010 | The count. It is written only when it is stopped |
| 0x0280 | Raise the input of bits 0 to 30 if bit 31 is 1, lower it if it is 0. This is how one processor calls another |
| 0x0300, 0x0380 | Turn off, turn on: a bit for each input |
| 0x0400, 0x0480 | Which are on; which are asking |
| 0x0500 + 4n | Where input n goes: bits 0 to 5, the wire of the processor, 0 to 5; bit 31, that it goes to a wire (30 and 29 are kept) |
| 0x2000 + 32n | To which processor: a bit for each one, and only the lowest one counts |
| 0x8000 | The block of the processor that reads |
| 0xc000 | The same block for the one that it has chosen |
| 0x10000 | The count again, only to be read; a page that a system can give to programs |

The block of a processor:

| Address | Is |
|---:|---|
| +0x00 | Control: 0 |
| +0x04 | What asks. Only bit 1, that the count has come to the value |
| +0x08 | What is on; at first 0x32. +0x0c turns off, +0x10 turns on; 7 bits |
| +0x44 | Which wire the comparison goes to, as for an input; at first bit 31 alone |
| +0x80 | Which processor is chosen |
| +0x88 | Which one is this |
| +0xa0 | The value to compare with; at first 0xffffffff. To write it takes away the request |

- Wire 0 is the hardware interrupt that the architecture calls 2 of its 8, and so on. A wire is high while anything that is on and goes to it asks.
- An input is a level: what comes from a device, or what was written in 0x0280, whichever is last.
- When the count comes to the value again, after a whole turn, it asks again.
- At reset all inputs are off and go to no processor, and the count begins at 0 and runs.
- A size, an input or a processor that there is not: nothing happens.

## What each test needs

| Tests | Processor | Besides the board, a serial port and Linux as far as its first line |
|---|---|---|
| `mips_malta`, `mips64el_malta`, a kernel | The default: `24Kf`, or `20Kc` in 64 bits | Nothing |
| nanoMIPS, three | `I7200` | nanoMIPS whole; pages of 4, 16 and 64 KiB |
| A small system in memory | `24Kf` | `pcnet`, the user network with TFTP, and to end when Linux restarts (`-no-reboot`) |
| Debian 7, one for each kind of MIPS | `24Kf`, `20Kc` | A disk by the PIIX4 with `snapshot=on`, `pcnet` (`e1000` in `mips`), a port sent on to the guest, interrupts by the old controller, USB, the bus of small chips of the PIIX4, and the flash memory with its parts for Linux |
| Firmware, two | `24Kf`, `20Kc` | `-bios` with that of the maker (YAMON), up to its prompt. The strictest for the board: it touches everything |
| Picture, three; QEMU itself marks two as not steady | `I6400` with 1, 7 and 8 | The coherent system, `-vga std`, `screendump`: a penguin for each processor |

**In order**: the kernel, the small system, Debian, the firmware, nanoMIPS, the pictures.

Nothing of this page was run.

Described from: 2026-12-30, QEMU 10.0.16. Opened: `hw/mips/{malta,bootloader,cps}.c`, `hw/misc/{mips_cpc,mips_cmgcr}.c`, `hw/intc/mips_gic.c`, `hw/timer/mips_gictimer.c` and their headers, one function of `target/mips/cpu.c`; `tests/functional/test_mips{,el,64,64el}_malta.py`.
