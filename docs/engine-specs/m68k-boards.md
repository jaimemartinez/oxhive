# The 68000 boards: an5206, mcf5208evb and virt

Behaviour only, in our own words. Public documents: Freescale "MCF5206 User's Manual" and "MCF5208 ColdFire Microprocessor Reference Manual", Linux "bootinfo" protocol for m68k, Google "Goldfish virtual hardware".

What a program sees of three machines of `qemu-system-m68k`. The processor is in the page of its architecture; `virtio-mmio`, the images and the command line, in theirs. `q800` and `next-cube` go apart. Everything is big-endian. One processor.

The map of `virt` was compared with what the original answers; the two ColdFire boards do not start without a kernel and were only read.

| | an5206 | mcf5208evb | virt |
|---|---|---|---|
| Description | `Arnewsh 5206` | `MCF5208EVB`, the machine by default | `QEMU 10.0 M68K Virtual Machine` |
| Processor | `m5206` | `m5208` | `m68040` |
| Name of the memory | `an5206.ram` | `mcf5208.ram` | `m68k_virt.ram` |
| Memory at | 0 | 0x40000000 | 0 |

Memory by itself: 128 MiB. `virt` exists as `virt-6.0` to `virt-10.0` (6.0, 6.1, 6.2, 7.0, 7.1, 7.2, 8.0, 8.1, 8.2, 9.0, 9.1, 9.2, 10.0), and `virt` is the last; those before 7.1 are told as deprecated. It has no floppy and no parallel port, and refuses more than 3,399,672 KiB: `Too much memory for this machine: N KiB, maximum 3399672 KiB`.

## Starting the ColdFire boards

`-kernel` is tried as an ELF of 68000 (starts at its entry), then as an image of U-Boot (at its entry), then as plain bytes: at 0x10000 in an5206, at 0x40000000 in mcf5208evb, and it starts there. Without it: `Kernel image must be specified`, unless the machine is only being tested or has firmware.

`-bios`, only mcf5208evb: up to 2 MiB into the ROM at 0; the first address is the word at 4 of the ROM. A `-kernel` given too wins. Failures: `Could not find ROM image 'F'`, `Could not load ROM image 'F'`.

A reset of the machine starts again at the same address.

## an5206

- 0x10000000: the registers of the chip (MBAR), 4 KiB. Each 1 KiB is the same again; from 0x200 on they read 0.
- 0x20000000: 512 bytes of memory of the chip (RAMBAR).

The special registers of the processor MBAR and RAMBAR0 begin at 0x10000001 and 0x20000001, VBR at 0. Moving them does not move the blocks.

**Width.** Each register has its own; an access that is wider is made in pieces, high part first, and one that is narrower reads the whole register, puts its part in, and writes it.

| Offsets | Bytes |
|---|---|
| 0x00-0x2f, 0x40, 0x54, 0x60, 0xc8, 0x110, 0x130, 0x140-0x1ff | 1 |
| 0x50, 0x5c, and every 12 bytes from 0x68 to 0xbc (0x68, 0x74, 0x80, 0x8c, 0x98, 0xa4, 0xb0, 0xbc) | 4 |
| The rest under 0x110, 0x120-0x12f | 2 |

| Offset | What | At reset |
|---|---|---|
| 0x03 | Control of the chip, kept | 0xc0 |
| 0x14-0x20 | One for each interrupt, 1 to 13: bit 7 vector by level, 4-2 level, 1-0 order inside the level | 04, 08, 0c, 10, 14, 18, 1c, 1c, 80, 80, 80, 00, 00 |
| 0x36 | Mask, a 1 stops | 0x3ffe |
| 0x3a | Which are up, read only | |
| 0x40 | Cause of the last reset, a 1 clears | 0x80 |
| 0x41 | Watchdog, reads 0, writes do nothing | |
| 0x42 | Vector of the watchdog | 0x0f |
| 0x50 | Mask of the first bank of memory: the size less one, and with 0x0ffe0000 | |
| 0x5c | Mask of the second: 1, empty | |
| 0xcb | What the pins do, kept | 0 |
| 0x100, 0x120 | The two timers | |
| 0x140, 0x180 | The two serial ports, as [below](#serial-port-of-a-coldfire) | |
| 0x170, 0x1b0 | Their vectors | |

Any other reads 0 and drops what is written.

**Interrupts.** 9 and 10 are the timers, 12 and 13 the serial ports, 8 the watchdog. Of those that are up and not masked wins the one with the highest level and order; between equals, the lowest number. With level 0 there is none. The vector is 24 + level with bit 7; without it, 0x42 for 8, 0x170 for 12, 0x1b0 for 13, and 15 for the rest.

**A timer**, offsets from its base:

| Offset | What |
|---|---|
| 0x00 | Mode: bits 15-8 divider less one; 4 interrupt at the reference; 3 begin again at the reference; 2-1 clock, 1 the 66 MHz of the chip, 2 the same by 16, 0 stopped, 3 an outer pin that nobody moves; 0 running. Bit 0 from 1 to 0 also puts the reference at 0 |
| 0x04 | Reference |
| 0x08 | Capture, kept |
| 0x0c | Count, up from 0. It can be written |
| 0x11 | Events, a 1 clears: 1 the reference was reached, 0 capture |

It only runs with the clock at 1 or 2, bit 3 on and bit 0 on: the count goes from 0 to the reference and begins again, setting event 1 each time. The line is up with event 1 and mode bit 4.

## mcf5208evb

| Address | Size | What |
|---|---|---|
| 0 | 2 MiB | ROM |
| 0x40000000 | the memory | |
| 0x80000000 | 16 KiB | Memory of the chip |
| 0xfc030000 | 1 KiB | Network, lines 36 to 48. Only if there is one (it is there by itself) |
| 0xfc048000 | 256 | Interrupts |
| 0xfc060000, 0xfc064000, 0xfc068000 | 64 | Serial ports, lines 26, 27 and 28 |
| 0xfc080000, 0xfc084000 | 16 KiB | Timers, lines 4 and 5 |
| 0xfc0a0000 | 128 | Reset: writing bit 7 of the first byte starts the processor again with its stack from the word at 0 and its address from that at 4. Reads 0 |
| 0xfc0a8000 | 16 KiB | Memory controller, read only: 0x110 gives 0x40000000 and the logarithm of the size less one (128 MiB is 0x4000001a); 0x114 is 0; the rest 0 |

There is nothing at the other blocks of the chip (DMA, I2C, SPI, DMA timers, pins, watchdog, clock).

**Interrupts** (type `mcf-intc`), 64 lines:

| Offset | What |
|---|---|
| 0x00, 0x04 | Lines that are up, high and low half. Read only |
| 0x08, 0x0c | Mask, high and low; a 1 stops. All ones at reset |
| 0x10, 0x14 | Those forced by the program |
| 0x1c, 0x1d | Byte: masks, or lets through, the line of bits 5-0; with bit 6, all |
| 0x40-0x7f | Byte for each line: its level. 0 turns the line off |
| 0xe0 | The vector that is being asked for, 24 if none |

The highest level wins; between equals, the highest number. The vector is 64 + the line. Reading 0xe0 changes nothing. 0xe1 to 0xe7 read 0.

**A timer**, registers of two bytes, at 83,333,333 Hz divided by two to the power of bits 11-8 of the first:

- 0: 0 running, 1 begin again from the limit, 2 it reached zero (a 1 clears), 3 interrupt, 4 a write of the limit is also of the count, 5 and 6 kept. Changing only bit 3 or clearing bit 2 does not disturb the count.
- 2: the limit. Writing it clears bit 2 of the first. With bit 1 on, it is the next limit, and the count too with bit 4; with bit 1 off the limit is 0xffff and only bit 4 puts the count.
- 4: the count, going down. Read only.

At zero it sets bit 2 and goes on from the limit.

### Its network

Type `mcf-fec`. Registers of four bytes:

| Offset | What | At reset |
|---|---|---|
| 0x004 | Causes; a 1 clears | 0 |
| 0x008 | Which of them interrupt | 0 |
| 0x010 | Any write looks for free buffers to receive; reads 0x01000000 while it can | |
| 0x014 | Any write sends; reads 0 | |
| 0x024 | 1 on, 0 reset (it goes to 0 at once) | 0 |
| 0x040 | An order to the PHY; bit 23 of the causes is set at once | |
| 0x044 | Its clock, `& 0xfe` | 0 |
| 0x084 | Reception: 26-16 greatest size, 5-0 kept | 0x05ee0001 |
| 0x0c4 | Sending: bit 0 asks to stop, and sets cause 28 at once | 0 |
| 0x0e4, 0x0e8 | Address, first four bytes and last two (high half; the low one reads 0x8808). Writing changes it | |
| 0x0ec | 0x10000 | |
| 0x118-0x124 | Filters: read 0, written without effect | |
| 0x144 | `& 3` | 0 |
| 0x14c | 0x600 | |
| 0x150 | `& 0x3fc`, with 0x400 | 0x500 |
| 0x180, 0x184 | First descriptor to receive and to send, multiple of 4; writing it also goes back to it | |
| 0x188 | Size of the buffers to receive, `& 0x7f0`; 0 counts as 0x7f0, also at reset | 0x7f0 |
| 0x200-0x2e0 | Counters, can be written | |

0x064 reads 0. Lines from 36 on, one for each cause bit: 27, 26, 19, 20, 25, 24, 23, 21, 31, 28, 22, 29, 30.

**Descriptor**, 8 bytes: flags (2), length (2), address (4). Flags: 15 it is the card's; 13 the last, the next is the first one; 11 the last piece of the frame. The card gives it back with bit 15 off.

*Sending*, from the next descriptor until one that is not the card's, 1,024 at most: the pieces are joined up to 2,032 bytes (more sets cause 29 and is cut); at the last piece the frame goes out and cause 27 is set; each piece sets cause 26.

*Receiving.* Nothing is taken until 0x010 finds a free buffer; then a frame that does not fit in the free buffers waits. After the frame go the 4 bytes of its CRC, as on the wire, and the length counts them; the CRC may be cut between two buffers, or be all in the last. Up to 2,032 bytes in all: more is cut, with flags 0 and 5. More than the greatest size only sets flag 5. The last piece has flag 11 and sets cause 25, the others cause 24. Then it looks at the next descriptor, and if it is not free, stops until 0x010 is written. No walk goes over more than 1,024 descriptors. No address is filtered: every frame goes in.

**PHY**, number 1; any other gives 0xffff. Order: 29 read, 28 write (nothing is kept), 27-23 PHY, 22-18 register, 15-0 the value. Registers: 0 is 0x3100, 1 is 0x786c, 2 is 0x2000, 3 is 0x5c90, 4 is 0x01e1, 5 is 0x41e1; the rest 0xffff.

**Counters**, by number of word from 0x200: 1 frames sent and 17 their bytes, 29 and 19 the same for good ones; by size: 7 less than 64, 10 exactly 64, 11 to 15 up to 127, 255, 511, 1023, 2047, 16 from 2048. Received: the same 32 further on for 1 and 7 to 17 (33, 39, 42 to 49), 51 good ones and 56 their bytes. A size counts the CRC only when receiving. The others stay as they were written.

## Serial port of a ColdFire

Type `mcf-uart`, property `chardev`. Registers of one byte every four:

| Offset | Read | Write |
|---|---|---|
| 0x00 | Mode 1 or mode 2 | The same; after a write it is mode 2, until an order goes back to the first |
| 0x04 | State: 0 there is a byte, 1 its four places are full, 2 ready to send, 3 all sent, 7-4 errors, never set | Clock, dropped |
| 0x08 | 0 | Orders |
| 0x0c | Next byte, 0 if there is none | Byte to send |
| 0x10 | 0 | Dropped |
| 0x14 | Causes: 0 ready to send, 1 received (or full, with bit 6 of mode 1), 2 a break began or ended | Mask, a 1 lets through |
| 0x18, 0x1c | 0 | Dropped |

Orders: bits 6-4: 1 back to mode 1; 2 stop receiving and empty; 3 stop sending, state 3 on and 2 off; 5 clear cause 2; the rest nothing. Bits 3-2: 1 sending on, 2 off. Bits 1-0: 1 receiving on, 2 off.

A byte written while sending is off waits, and goes out when it is turned on. A break that arrives puts a 0 byte in (in the last place if it is full) and sets cause 2. At reset: all 0, state 8, both directions off.

## virt

| Address | Size | What | Line |
|---|---|---|---|
| 0xff000000 to 0xff005000 | 0x24 each | Six `goldfish_pic` | Levels 1 to 6 of the processor |
| 0xff006000, 0xff007000 | 0x24 | Two `goldfish_rtc`, big-endian | Lines 1 and 2 of the sixth |
| 0xff008000 | 0x24 | `goldfish_tty`, the first serial port | Line 32 of the first |
| 0xff009000 | 0x100 | `virt-ctrl` | Line 1 of the first, never up |
| 0xff010000 on | 0x200 each | 128 `virtio-mmio`, `force-legacy=off` | 32 for each, from the second to the fifth |

**To the processor** (`m68k-irqc`): the highest level that is up, vector 24 + level. The order `nmi` puts level 7 up.

**`goldfish_pic`**, property `index` (0 to 5 here), 32 lines, registers of 4 bytes: 0x00 how many are up and let through; 0x04 which (bit 0 is line 1); 0x08 a write turns off all and forgets those that are up; 0x0c turns off those of the value; 0x10 lets them through. `info pic` tells `goldfish-pic.N: pending=0x... enabled=0x...` and `m68k-irqc: ipr=0x...`; `info irq` counts each rise.

**`goldfish_rtc`**: see [riscv-virt.md](riscv-virt.md); here with `big-endian=on`.

**`goldfish_tty`**, registers of 4 bytes, `chardev`:

| Offset | What |
|---|---|
| 0x00 | Write: sends one byte |
| 0x04 | Read: how many have arrived and wait, up to 128 |
| 0x08 | Write, order: 0 no interrupts, 1 interrupts, 2 sends what is in memory, 3 puts in memory what has arrived |
| 0x10, 0x18 | Address in memory, low and high half. Writing the low one puts the high one at 0 |
| 0x14 | How many bytes, 32 bits without sign |
| 0x20 | Read: version, 1 |

Order 3 moves the smaller of what is asked and what there is. The line is up while something waits and interrupts are on. What does not fit waits outside.

**`virt-ctrl`**: 0x00 reads 1 (it can turn off); writing 0x04: 1 resets, 2 turns off (`guest-shutdown`), 3 tells a panic (`guest-panic`), 0 nothing.

### Starting

`-kernel` has to be an ELF: `could not load kernel 'F'`. It starts at its entry with the stack at 0, also after a reset. Without it the machine starts at 0.

From the first even address after the kernel go the records of the Linux protocol, one after another: type (2 bytes), size in all (2, a multiple of 4), data.

| Type | Data |
|---|---|
| 1 | 14, the machine |
| 3, 4, 2 | FPU, MMU and processor: 68020 only type 2 with 1; 68030 types 4 and 2 with 2; 68040 the three with 4; 68060 the three with 8 |
| 5 | 0 and the size of the memory |
| 0x8000 | Version of the program, a byte for each number: 10.0.16 is 0x0a001000 |
| 0x8001 | 0xff000000, 1 |
| 0x8002 | 0xff006000, 168 |
| 0x8003 | 0xff008000, 39 |
| 0x8005 | 0xff009000, 8 |
| 0x8004 | 0xff010000, 40 |
| 7 | The command line, ended in 0 and filled up to 4 |
| 8 | 32 (2 bytes), and 32 bytes by chance, new at each reset but not when a state is loaded |
| 6 | `-initrd`: address and size. It goes at the end of the memory, at the start of a page |
| 0 | The end, size 4 |

The numbers of interrupt: 1 to 7 are the levels; 8 + 32 (controller - 1) + line - 1 for the rest.

The state for a move: the interrupts that are up and let through; of the terminal, address, length, interrupts and what waits; of the clock, what its page tells.
