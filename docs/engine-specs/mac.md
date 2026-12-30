# `g3beige` and `mac99`, the Macs with PowerPC

`g3beige` is an old one ("old world") and starts 14 functional tests; `mac99` a new one ("new world"), 3 of them. Both are in the tests of the order of starting, the serial port, the variables of the firmware, the CD and the order of the bytes.

Public documents: "PowerPC Microprocessor Common Hardware Reference Platform: I/O Device Reference" (the serial ports, the DMA), "Open PIC Multiprocessor Interrupt Controller Register Interface Specification 1.2", the data sheets of the MOS 6522 and of the Zilog 85C30, and "Inside Macintosh: Devices" for the desktop bus.

## What can be taken over

By their headers (`TAKE.tsv`), or because they were looked at (`LOOKED.tsv`): both boards, the bridges Grackle and UniNorth, the interrupt controllers of both, Cuda, the PMU, the pins, the DMA, the nvram, the 6522, the serial ports, the desktop bus with its keyboard and mouse, and the disks.

**Not free**, so nobody who writes opens them: the chip that joins all of these (Mac-IO), the header files of the interrupt controller of the new one and of the PMU, and the network card of `mac99`. The first three are below; the card is in [sungem.md](sungem.md).

The numbers of the interrupts of each part are in the header of Mac-IO, which is free, and are not repeated here.

## Mac-IO

A PCI device. Vendor 0x106b, class 0xff00. Two kinds, that share what is common:

| | Old, `macio-oldworld` | New, `macio-newworld` |
|---|---|---|
| Device | 0x0010 | 0x0022 |
| Options | `frequency` | `frequency`, `has-pmu` (off), `has-adb` (off) |

`frequency` is that of the time base of the processor, 0 if nobody says it; Cuda needs it. It has one window, the first, in memory, of 0x80000 bytes. What is inside hangs from a bus called `macio.0`.

| At | Is | In |
|---:|---|---|
| 0x00000 | The interrupt controller Heathrow | old |
| 0x00050 | The pins | new, only with the PMU |
| 0x08000 | The DMA | both |
| 0x12000 | The serial ports in their older order, 256 bytes | both |
| 0x13000 | The serial ports | both |
| 0x15000 | The timer, 0x1000 bytes | new |
| 0x16000 | Cuda; in the new one with `has-pmu`, the PMU in its place | both |
| 0x20000, 0x21000 | The two controllers of disks | both |
| 0x40000 | The interrupt controller OpenPIC, of the KeyLargo kind | new |
| 0x60000 | The nvram: 0x2000 bytes, one every 16 addresses | old |

- **Serial ports**: a clock of 3,686,400 Hz, registers every 16 bytes, both channels serial. The first interrupt is of channel B and the second of channel A.
- **The older order** is another way to the same registers, two bytes each:

  | Here | 0x00 | 0x02 | 0x04 | 0x06 | 0x08 | 0x0a | 0x80 | 0x90 | 0xa0 | 0xb0 |
  |---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
  | There | 0x00 | 0x20 | 0x10 | 0x30 | 0x40 | 0x50 | 0x80 | 0x90 | 0xa0 | 0xb0 |

  That is: orders of B, orders of A, data of B, data of A, the two of enhancement, the count of recovery, the starts of A and B, and the detection.
- **Disks**: the first uses channel 0x16 of the DMA and the second 0x1a. Each has two interrupts, one of its DMA and one of the disk.
- **The nvram** of the old one gets its empty partitions when the machine is made.
- **The timer** counts at 18.432 MHz from the start of the machine. Its low half is at 0x38 and its high half at 0x3c, little-endian; the rest reads 0 and writes do nothing. The original rounds first to steps of 1/1,048,575 of a second, so its count jumps by 17 or 18.
- **The pins** give two interrupts to the controller: those of pins 1 and 9.
- With `has-pmu`, `has-adb` tells the PMU whether it has a desktop bus. Without it there is Cuda and no pins.
- When a machine is moved the two kinds are called `macio-oldworld` and `macio-newworld`, version 0, and hold only the state of a PCI device: each part goes by itself.

## What the interrupt controller leans on

The file of the controller names constants that are not in it.

Kinds of controller: 1 is Freescale 2.0, 2 is Freescale 4.2, 3 is KeyLargo. It reports version 3.

| | Any | KeyLargo |
|---|---:|---:|
| Processors | 32 | 4 |
| Sources from outside | 256 | 64 |
| Messages between processors | 4 | 4, the sources after those |
| Timers | 4 | 0 |
| Messages of PCI | 8 registers | |

- Outputs of each processor, in this order: ordinary interrupt, critical, machine check, debug, reset.
- **Vector and priority** of a source: bit 31 masked, 30 active (only read), 29 mode, 23 polarity, 22 by level, bits 16 to 19 the priority. The vector is in the low ones, as many as the kind says.
- **Destination** of a source, only in Freescale before 4: bit 31 to the outer pin, bit 30 critical. The low ones are one for each processor.
- Three types of source: ordinary; internal of Freescale, always by level; and special of Freescale (timers and messages between processors), by edge and without polarity.
- What it keeps for each source: those two registers, the processors it can go to, the last that got it, its output, whether it waits, its type, whether it is by level, and whether it cannot be masked. For each processor: its priority, what is raised and what is being served (a set of sources each, with the best of them and its priority), and how many sources are active in each output that is not the ordinary one. For each timer: its count, its base, its source, and from when it counts.
- In a moved machine those sets are written with a multiple of 64 sources, the same in computers of 32 and 64 bits.

## What the PMU leans on

The PMU has buffers of 128 bytes for the order and the answer, and three states: waiting, getting an order, answering.

| Number | Does | Number | Does |
|---:|---|---:|---|
| 0x10, 0x11 | Power of some parts | 0x70 | The mask of interrupts |
| 0x20 | A packet of the desktop bus | 0x78 | Read and clear the interrupts |
| 0x21 | No more asking the desktop bus | 0x7d | Speed of the processor |
| 0x30, 0x38 | Set and read the clock | 0x7e | Turn off |
| 0x33, 0x3b | Write and read the nvram | 0x7f | Sleep |
| 0x40, 0x48 | Set and read the volume | 0x8f | Events of power |
| 0x41, 0xd9 | Set and read the brightness | 0x9a | I2C |
| 0x4c | Take out the card | 0xd0 | Reset the processor |
| 0x6b, 0x6f | The battery, old and new way | 0xdc | Is the lid closed |
| 0xdf | The system is awake | 0xe2 | State of the download |
| 0xe8 | Read its memory | 0xea | Its version |

- Interrupts and their mask: 0x04 card, 0x08 volume and brightness, 0x10 desktop bus, 0x20 battery, 0x40 surroundings, 0x80 one each second. With 0x10, the bit 0x04 says that the data came without being asked for.
- Events of power (the first byte after 0x8f): 0, 1 and 2 read, set and clear those that turn it on; 3, 4 and 5 the same for those that wake it.

**How many bytes go and come** with each order. Where it says L, a byte with the length goes before them. Unless it is below: an order whose last hexadecimal digit is 0 to 7 sends L and gets nothing, and one with 8 to f sends L and gets L.

| Sends | Gets | Orders |
|---:|---:|---|
| 0 | 0 | 1f, 21, 51, 82, a5, d0, ef |
| 0 | 1 | 18, 19, 48, 49, 58, 98, 99, dc, e2, ea |
| 0 | 2 | 5a, 5b, 6a |
| 0 | 3 | 68, 69 |
| 0 | 4 | 38 |
| 0 | 5 | 88 |
| 0 | 8 | 6b |
| 0 | 20 | 39 |
| 0 | L | 28, 29, 2f, 5c, 6c, 6d, 78, 79, dd, ec |
| 1 | 0 | 10, 11, 23, 24, 40, 41, 4b, 4c, 50, 55, 57, 59, 70, 71, 72, 90, a9 |
| 1 | 1 | a8, d8, d9 |
| 2 | 0 | 22, 52, 53, 60, 91, a0, a1, a2, ab |
| 2 | 1 | 3b |
| 2 | L | 3a |
| 3 | 0 | 33, 56, aa |
| 3 | L | 3c, e8 |
| 4 | 0 | 30, 3f, 80, a3, e1, e5 |
| 4 | 1 | 7e, 7f |
| 5 | 1 | 7d |
| 20 | 0 | 31 |

## What the machines need from outside

- The firmware is OpenBIOS for PowerPC, of the package of QEMU's firmware: it is a program of the guest, kept as it is.
- `mac99` gives the guest a driver of the screen for Mac OS through the configuration of the firmware. It is a program of the guest too.

## What is not proved

The numbers of both PCI devices are as the machines of a QEMU 10.0.13 say them. The rest was only read: until a guest places it, the window of Mac-IO is nowhere in memory, so a machine just started does not show its map. The table of lengths is the next thing to compare.
