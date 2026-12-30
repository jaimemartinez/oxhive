# The machine of `alpha`

Public documents: "Alpha Architecture Handbook" 4; "Tsunami/Typhoon 21272 Chipset Hardware Reference Manual" (chapters 6, 7 and 10); "21264/EV67 Microprocessor Hardware Reference Manual"; the data sheets of the Intel 82378, the CMD PCI0646 and the SMSC FDC37C669. What follows is what is done of them, and what they leave open.

There is only one machine: `clipper`, "Alpha DP264/CLIPPER", the one by default; 1 to 4 processors `ev67`, memory from 0, network card `e1000`, disks by IDE. Little-endian, pages of 8 KiB.

## Memory

| At | What |
|---:|---|
| 0 | Memory |
| 0x800_00000000 | Memory of PCI, 4 GiB |
| 0x801_80000000 | Registers of the bridge to PCI ("Pchip"), 256 MiB |
| 0x801_a0000000 | Registers of the control ("Cchip"), 256 MiB |
| 0x801_b0000000 | Registers of the data ("Dchip"), 256 MiB: read 0, writes lost |
| 0x801_f8000000 | PCI interrupt acknowledge, 64 MiB, only by 4 bytes: a read answers the number that the pair of 8259 gives and accepts it; a write does nothing |
| 0x801_fc000000 | Ports of PCI, 32 MiB; where nobody is, reads 0 and writes are lost, without an error |
| 0x801_fe000000 | Configuration of PCI, 16 MiB, by the address: bus 23-16, device and function 15-8, register 7-0; accesses of 1, 2 and 4 bytes |

Only the first of the two bridges to PCI is there, and bit 14 of the first register of the control, 0, says so. There is neither TIGbus nor flash memory.

### What is on PCI

| Device | What |
|---:|---|
| 7.0 | `i82378`: 8086:0484, revision 3, bridge to ISA |
| The first free from 1.0 | `VGA` (or the one of `-vga`), then the network cards, then `cmd646-ide` |

- Device 0 is never given by itself.
- Lines: device D, line A to D as 0 to 3, goes to line `(D + 1) * 4 + line` of the control. There are 64, so from device 15 on there is none: a card there is refused with a message.
- Line 55 of the control is that of the pair of 8259 (it is shared with line D of device 12).
- In ISA: two 8259 with their registers of edge or level at 0x4d0 and 0x4d1, a 8254 at 0x40, the speaker at 0x61, two 8237 with pages, `i82374` at 0x40a and 0x410-0x43f, `mc146818rtc` at 0x70 counting years from 1900, and `smc37c669-superio`: serial ports 0x3f8 and 0x2f8, parallel port 0x378, floppy disk 0x3f1-0x3f5 and 0x3f7, keyboard and mouse at 0x60 and 0x64.
- The line of the clock 0x70 does not go to the 8259: it is the interval interrupt of the control (below).

## The control (Cchip)

One register each 0x40, only by 8 bytes. An address that is in no row: error of the bus.

| At | Read | Write |
|---:|---|---|
| 0x080 MISC | What is kept, with the number of the processor that asks in bits 1-0 | See below |
| 0x200, 0x240, 0x600, 0x640 DIM | Mask of the 64 lines, for processors 0, 1, 2, 3 | The same |
| 0x280, 0x2c0, 0x680, 0x6c0 DIR | Mask and lines | Lost |
| 0x300 DRIR | The lines, as they are | Lost |
| 0x380, 0x3c0, 0x700, 0x740 IIC | Count, with bit 24 "passed" | Bits 23-0; bit 24 goes off |
| 0x000, 0x040, 0x0c0, 0x100, 0x140, 0x180, 0x1c0, 0x340, 0x400, 0x440, 0x480, 0x4c0, 0x580, 0x5c0, 0x780, 0xc00, 0xc40, 0xc80, 0xcc0 | 0 | Lost |

MISC after starting is 0x8_00000000 (the revision of Typhoon). A write, in this order:

1. Of the bits 11-4 and 28, those that are written 1 go off (interval and calls between processors).
2. With bit 20, the bits 23-16 go off. Without it, the bits 23-20 that are written 1 go on; and if the bits 19-16 are 0, they take what is written.
3. The bits 15-12 that are written 1 put on the same one of 11-8.
4. Bits 43-40 take what is written.

After it, each processor has its call by its bit of 11-8, and loses that of the interval if its bit of 7-4 is off.

**Lines**: a processor has the interrupt of devices while the lines and its mask have something in common.

**Interval**: each tick of the clock (when its line goes up) takes 1 from the count of each processor. When it passes under 0, bit 24 goes on and stays until the count is written. With bit 24 on, each tick also puts on the bit of that processor in 7-4 and interrupts it: with a count of 0, all of them do. The alarm of the processor (below) puts on the same bit and gives the same interrupt.

## The bridge to PCI (Pchip)

One register each 0x40, only by 8 bytes; an address in no row, an error of the bus.

| At | What | Bits that are kept |
|---:|---|---|
| 0x000, 0x040, 0x080 | Base of the windows 0 to 2 | 0xfff00003 |
| 0x0c0 | Base of the window 3 | 0x80_fff00001, and bit 1 always on |
| 0x100 to 0x1c0 | Mask of each window | 0xfff00000 |
| 0x200 to 0x2c0 | Where each goes in memory | 0x7_fffffc00 |
| 0x300 | Control | 0x1c_ff0fc7ff; the rest does not change |
| 0x340, 0x3c0, 0x400, 0x440, 0x480, 0x4c0, 0x500, 0x540, 0x800 | Read 0, writes lost: no errors are kept, and what forgets translations has nothing to forget if tables are read each time | |

What a device of PCI asks of memory goes through the windows:

- Under 4 GiB: with bit 5 of the control, from 0x80000 to 0xfffff nothing is found. Then windows 0, 1, 2, and 3 if it is not for addresses of 64 bits (bit 39 of its base). A window counts with bit 0 on, and if the address, without the bits of the mask and the low 20, is its base.
- Without bit 1 it goes directly: where it goes, without the bits of the mask and the low 20, and those of the address. With bit 1, by a table: the entry is at (where it goes, without the mask divided by 1024) or'd with (address and (mask or'd with 0xfe000)) divided by 1024. In it bit 0 is valid, and bits 21-1 are the page of 8 KiB.
- From 0x100_00000000 to 0x1ff_ffffffff, with bit 6 of the control: memory directly, by bits 34-0.
- From 0x800_00000000 to 0xfff_ffffffff, with window 3 on and bit 39 of its base: by a table, with the entry at (bits 34-22 of where window 3 goes) or'd with bits 31-13 of the address by 8.
- Any other, and an entry that is not valid: the access fails, for read and for write. Nothing is written down, nor does the processor hear of it.

No test looks at the windows: they need a trial of our own, each way once.

## Giving it a program

The first thing that runs is a firmware of its own, made for the engine and not that of a real machine: the file `palcode-clipper`, or that of `-bios`. It is an ELF for Alpha; it goes where it says, and all the processors start at its entry, which is also the base of their firmware. Without it, `no palcode provided` and the program ends with 1. In the addresses of an ELF, those of the kernel's fixed segment (bits 42-41 are 2) lose all from bit 40 up.

**That file is GPL: ours has to be written, with two hands.** What it has to do is in the handbook: the PALcode of OSF/1, and the console, with the table that says how the machine is (HWRPB). What it needs from the engine is in "The processor".

It is told, in the three registers of arguments of processor 0: the bytes of memory; where the kernel begins, or 0; and how many processors (bits 5-0), with bit 6 if there is `-nographic`.

`-kernel FILE`, an ELF for Alpha. Its lowest address less 0x6000 is where its arguments go: the line of `-append`, 256 bytes at most with its end; at 0x100 the address of the initrd (8 bytes, as an address of the kernel: 0xfffffc00_00000000 more than where it is), and at 0x108 its size. The initrd goes as high as it can, at a multiple of 8 KiB.

## The processor

| Model | Also | Says of itself (`IMPLVER`) | Has (`AMASK`) |
|---|---|---:|---:|
| `ev4` | `21064` | 0 | 0 |
| `ev5` | `21164` | 1 | 0 |
| `ev56` | `21164a` | 1 | 0x1 |
| `pca56` | `21164pc` | 1 | 0x101 |
| `ev6` | `21264` | 2 | 0x303 |
| `ev67`, `ev68` | `21264a` (`ev67`) | 2 | 0x1307 |

An instruction that the model does not have is "not an instruction". The full name is `MODEL-alpha-cpu`. The machine answers neither `query-cpu-definitions` nor `query-hotpluggable-cpus`.

- Starts in the mode of the firmware, with floating point on.
- **Modes**: kernel and user. In that of the firmware memory is the kernel's, and registers 8 to 14 and 25 are others, its own eight.
- **Addresses**: 43 bits; the ones above have to be as the last of them. If bits 42-41 are 2 and the address is negative it is the fixed segment, only for the kernel: bits 39-0, with bit 40 at bit 43. The others by three tables of 1024 entries, from the base: bit 0 valid, bits 1 to 3 fault on read, write and run, bits 8 and 9 the kernel and the user can read and run, 12 and 13 write, and bits 63-32 the page. In the first two tables bit 8 has to be on.
- **A fault of memory** says: 0 not valid, 1 not allowed, 2 fault on read, 3 on run, 4 on write.
- **Exceptions**: they go to the base of the firmware plus what the table says, keep the address (with bit 0 if it was already in the mode of the firmware) and enter that mode.

| At | Why | Arguments |
|---:|---|---|
| 0x000 | Reset | |
| 0x080 | Error of the machine: an address where nobody answers | Address; 1 if it was a write |
| 0x100 | A call from another processor | |
| 0x180 | Interval | |
| 0x200 | Devices | |
| 0x280 | Fault of memory | Address; which (above); 0 read, 1 write, -1 run |
| 0x300 | Address that is not a multiple | Address; operation (bits 31-26 of the instruction); its register |
| 0x380 | Not an instruction | |
| 0x400 | Arithmetic | What happened; the register, as a bit |
| 0x480 | Floating point is off | |
| 0x1000 + 64 N | `CALL_PAL` N, from 0 to 0x3f, only for the kernel | |
| 0x2000 + 64 (N - 0x80) | `CALL_PAL` N, from 0x80 to 0xbf | |

- Interrupts are not taken in the mode of the firmware. By the level of the state (bits 2-0): devices up to 3, interval up to 4, calls up to 5, error of the machine up to 6; with several, the last of this list goes first.
- The counter of cycles: 32 low bits at 250 MHz, whatever the real one is; the 32 high bits are what the firmware writes.

These calls are done by the engine itself and never reach the firmware: 0x01, 0x02 and 0x86 (nothing), 0x2d, 0x31, 0x32, 0x35, 0x36, 0x38, 0x3a, 0x3c, 0x3e, 0x9e, 0x9f, each as in the handbook. 0x35 (level) lets an interrupt come in at once; 0x3e (wait) stops the processor until any interrupt and gives 0.

### What the firmware has

Its five operations: 0x19 reads a register of the processor and 0x1d writes it, by the number in bits 15-0; 0x1b reads memory and 0x1f writes it; 0x1e goes back, to the register given or, if it is 31, to where the exception was, with bit 0 of the address saying if it stays in the mode. Outside of the mode they are not instructions.

Memory, by bits 15-12: 0 and 1, physical of 4 and 8 bytes; 2 and 3, the same with reservation; only for reads, 0xa and 0xb as the kernel, 0xe and 0xf as the user. The others are not instructions. All of them have to be at a multiple.

A real processor has other registers. These are only for the firmware and nobody else sees them; ours keeps the numbers so that a firmware of theirs, given with `-bios`, also runs:

| Number | What |
|---:|---|
| 0, 1 | State; floating point is on |
| 2 | High part of the counter of cycles |
| 3, 4, 5 | The three arguments of an exception |
| 6 | Where the exception was |
| 7 | Base of the firmware |
| 8 | Base of the tables of pages |
| 9, 10, 11, 12 | Virtual address of the tables; the word that is each thread's; the kernel's word; stack of the user |
| 32 to 38, 39 | Registers 8 to 14 and 25 that the others see |
| 40 to 63 | 24 words for what it wants |
| 249, 250 | Only read: nanoseconds of the machine, and of the time of day |
| 251 | Alarm: the nanosecond of the machine when it has to come; 0 takes it off |
| 252 | Writing 0 turns the machine off; another, resets it |
| 253 | Stops the processor until an interrupt |
| 254, 255 | Forgets the translation of one address; of all |

Any other reads 0 and what is written is lost.

### The debugger

67 registers of 8 bytes: the 31, one always 0; the 31 of floating point; its control; the address; one always 0; the word of the thread. There is no description: the debugger has to know the architecture.

## When a machine is moved

`cpu` 1, with `env` 3 in it: the 31 registers and the 31 of floating point; its control as the 64 bits of the handbook; the address; the word of the thread; address and value of the reservation; one word of 32 bits with the mode of the firmware (byte 0), the state (byte 1), the flag of `RS` and `RC` (byte 2) and floating point on (byte 3); the high part of the counter; the three arguments; where the exception was; the bases of the firmware and of the tables; the virtual address of the tables; the kernel's word; the stack of the user; the eight registers of the firmware and its 24 words.

The control, the bridge to PCI and the alarm go in a piece apart, of our own.

## What holds tests back

- `boot-serial-test`: that a firmware runs and writes on the first serial port.
- `cdrom-test`, `display-vga-test`: that it starts with each device.
- Whole-system programs of `tcg`: see [tcg-machines.md](tcg-machines.md).
- Functional: Linux as an ELF, with the firmware.
- Those that go through every machine: `qom-test`, `test-hmp`, `machine-none-test`.

## What is not proved

The addresses, the devices of ISA, the names of the models and the two devices of PCI that are there without a screen or a network agree with what Debian's program, 10.0.13, answers. The rest was only read.
