# The machines of the 4xx PowerPC: `bamboo` and `sam460ex`

Public documents: AMCC "PowerPC 440EP Embedded Processor User's Manual" (memory controller, PCI bridge), "PPC460EX/EXr/GT Embedded Processor User's Manual" (DDR2, DMA, PCI-X, PCI Express), Silicon Image "SiI3112A PCI to Serial ATA Controller" data sheet, STMicroelectronics M41T80 data sheet. May be taken over, by their header: the interrupt controller, the bus arbiter, the external bus controller, the MAL, the I2C controller and the timers of Book E.

Behaviour only, in our own words. The processors (Book E, with a table of
translations in software), the interrupt controller of the 4xx ("UIC"), its
I2C controller, its external bus controller and its memory access layer (MAL)
are parts apart. All numbers in the registers are big-endian unless it is said.
"Device register N" is a register reached with the processor's orders for
device control (DCR), not an address of memory.

| | `bamboo` | `sam460ex` |
|---|---|---|
| Processor by default | `440epb` | `460exb` |
| Memory by default | 128 MiB | 512 MiB |
| Memory allowed | up to four banks, each of 256, 128, 64, 32, 16, 8 or 4 MiB | one bank: 64 MiB, 128 MiB, 256 MiB, 512 MiB, 1 GiB or 2 GiB |
| Time base | 400 MHz | 1,150 MHz |
| Interrupt controllers | one | four |
| Memory controller | DDR | DDR2 |
| Network card by default | e1000 | none of its own |
| Drives by default | as every machine | IDE |

Both have one processor, whose translation must be of the Book E kind (any
other is refused with an error), and a memory named `ppc4xx.sdram`.

Memory is cut into banks from the largest size that fits to the smallest. When
the banks run out and some memory is left, the machine does not start; the
error says how many banks and which sizes there are, and the nearest amount
that is possible.

## `bamboo`

### Map

| Address | What |
|---|---|
| 0 | memory |
| 0xe8000000, 64 KiB | the input and output ports |
| 0xeec00000, 4 | PCI configuration, address |
| 0xeec00004, 4 | PCI configuration, datum |
| 0xef400000, 0x40 | registers of the PCI bridge |
| 0xef600300 | first serial port, 16550, only if there is one to connect |
| 0xef600400 | second serial port, the same |

The serial ports are 16550 with a register for each byte; the base of their
speed is 399,193.

Inputs of the interrupt controller: 0 and 1 the serial ports, 14 the errors of
the memory controller, 28, 27, 26 and 25 the PCI lines 0, 1, 2 and 3. Its two
outputs go to the ordinary and to the critical input of the processor.

### PCI bridge

The address and the datum of the configuration are little-endian. The bus has a
bridge at slot 0: maker 0x1014, device 0x027f, class "other bridge". All
the pins of slot S, from 1, go to one line, S − 1, and after the fourth one the
lines begin again. The cards by default take the first free slots.

The registers are little-endian words, all kept as written and zero at reset:

| Offset | What |
|---|---|
| 0x00, 0x10, 0x20 | outbound window n: address in the processor's side |
| 0x04, 0x14, 0x24 | its size and its enable |
| 0x08, 0x18, 0x28 | its address in PCI, low half |
| 0x0c, 0x1c, 0x2c | its address in PCI, high half |
| 0x30, 0x38 | inbound window n: size and enable |
| 0x34, 0x3c | its address in the processor's side |

Outside of them a read gives 0. The windows move nothing: the memory of PCI is
the memory of the machine, at the same addresses.

### Memory controller (DDR)

Device register 0x10 keeps an index, 0x11 is the datum at that index.

| Index | Read | Write |
|---|---|---|
| 0x00, 0x08 | error status | clears the bits that are 1 |
| 0x10 | address of the error | kept |
| 0x20 | configuration | kept with the mask 0xffe00000 |
| 0x24 | status | nothing |
| 0x30 | refresh | kept with 0x3ff80000 |
| 0x34 | idle time | kept with 0xf8000000, and 0x07c00000 always set |
| 0x40, 0x44, 0x48, 0x4c | bank 0 to 3 | see below |
| 0x80 | all ones | kept with 0x018fc01f, never seen |
| 0x94 | error correction | kept with 0x00f00000 |
| 0x98 | its status | kept with 0xfff0f000 |
| others | all ones | nothing |

- Bit 31 of the configuration opens the memory: when it goes from 0 to 1 the
  banks appear, and bit 31 of the status is cleared; from 1 to 0 they go and it
  is set. Bit 30 of the status follows bit 30 of the configuration.
- A bank is: bits 31 to 23 its address, bits 19 to 17 its size (4 MiB shifted
  by that number, 0 to 6), bit 0 whether it is there. It is kept with the mask
  0xffdee001. A bank with no memory behind refuses writes. A bank that is
  changed while the memory is open moves at once.
- The input of the interrupt controller goes up when the status at 0x98 goes
  from zero to something and down when it returns to zero.
- After a reset: index 0, configuration 0x00800000, idle time 0x07c00000,
  refresh 0x05f00000, the rest 0. The machine opens the memory itself when it is
  made, as no firmware does it, and a reset leaves the banks where they are.

### Start

Only with a kernel. It is a U-Boot image or a big-endian ELF; anything else ends
the start with an error that names the file. The initial disk goes to 0x1900000
and the device tree to 0x1800000.

The tree is a file, `bamboo.dtb`, looked for where the firmware is. It is changed
before it is given:

- `/memory`: `reg` is 0, 0 and the size of the memory (three cells);
- `/chosen`: `linux,initrd-start`, `linux,initrd-end` and `bootargs`;
- `/cpus/cpu@0`: `clock-frequency` and `timebase-frequency`, 400 MHz.

At reset the processor begins at the entry of the kernel with R1 = 16 MiB − 8,
R3 = the address of the tree, and two translations of 2 GiB that cover the 32
bits of addresses one to one.

We write a tree of our own: the one that the original carries is not under a
licence of ours.

## `sam460ex`

Its bus is wider than 32 bits.

### Map

| Address | What |
|---|---|
| 0 | memory |
| 0x4_0000_0000, 256 KiB | memory that stands for the second-level cache |
| 0x4_bffd_0000, 0x100 | USB 1.1 controller (OHCI), 6 ports |
| 0x4_bffd_0400 | USB 2.0 controller (EHCI): capabilities 0x10, orders from 0x10, ports from 0x54 to 0x6b |
| 0x4_ef60_0300 | first serial port, 16550, only if there is one to connect |
| 0x4_ef60_0400 | second serial port, the same |
| 0x4_ef60_0700, 0x4_ef60_0800 | two I2C controllers, 0x12 each |
| 0x4_fff0_0000, 1 MiB | flash, only when there is no kernel |
| 0xc_0800_0000, 64 KiB | the input and output ports |
| 0xc_0ec0_0000, 4 | PCI configuration, address |
| 0xc_0ec0_0004, 4 | PCI configuration, datum |
| 0xc_0ec8_0000, 0xff | registers of the PCI-X bridge |

The ports of the OHCI controller belong to the same USB bus as the EHCI one, and
on that bus there are always a keyboard and a mouse (`usb-kbd`, `usb-mouse`).

The second slot of the I2C bus of the first controller holds two parts: at 0x50
the description of the memory module (DDR when there is less than 128 MiB, DDR2
from there; the byte 20, kind of module, is 4), and at 0x68 a clock, below.

### Interrupts

The four controllers have their device registers at 0xc0, 0xd0, 0xe0 and 0xf0.
Controller 0 goes to the processor; the ordinary output of 1, 2 and 3 goes to
the inputs 30, 10 and 16 of controller 0, and the critical one to the next
input.

| Controller | Input | What |
|---|---|---|
| 0 | 1 | second serial port |
| 0 | 2, 3 | I2C controllers |
| 1 | 0 | the PCI-X bus, all pins of all slots |
| 1 | 1 | first serial port |
| 2 | 3 to 6 | the memory access layer, its four outputs in order |
| 2 | 29 | EHCI |
| 2 | 30 | OHCI |

### Memory controller (DDR2)

Device registers 0x10 (index) and 0x11 (datum), and 0x40 to 0x43 for the
banks. The machine opens it when it is made.

- 0x40 to 0x43 answer the bank: its address divided by 4, bits 31 to 21; its size
  in bits 15 to 6, as 1024 less the number of blocks of 8 MiB; and bit 0
  set. A bank with no memory gives 0. Writes do nothing.
- 0x45, 0x4a, 0x4b, 0x4f and 0x50 read 0 and keep nothing.
- Index 0x14 and 0x1f read 0x80000000; 0x40 reads 0x00008001; 0x7a reads
  0x02000000; 0xe1 reads 0x20000000; others 0.
- Index 0x21: only bit 27 is kept. It opens and closes the memory as bit 31 does
  in the DDR one. A reset clears it, without closing the memory.

### Other device registers

- **Clocks**: index at 0x0c, datum at 0x0d, only for reading: 0x60 gives
  0xb5010900, 0x80 gives 0x05000000, 0xc0 gives 0x02000000, 0xe0 and 0x100 give
  0x01000000, others 0.
- **System**: index at 0x0e, datum at 0x0f, only for reading: 0x20 gives
  0x0000b519, 0x21 gives 0xa9000000, 0x83 gives 0x00100000, 0xe1 gives
  0x20000000. For the two PCI Express ports: 0x303 and 0x343 give 0x1000; 0x304
  and 0x344 give 0x01010000; 0x305 and 0x345 give 0x00011000; 0x310 and 0x365
  give 1. Others 0. The device registers 0x66, 0x67, 0x80 and 0x320 exist and
  read 0.
- **Bridge to AHB**: 0xa4 and 0xa5 are kept; 0 at reset.
- **Second-level cache**: 0x30 to 0x37 and the memory inside the chip, 0x20 to
  0x23, 0x27 and 0x2a, 0xb0, 0xb7 and 0xba. Writes do nothing. All read 0 but
  0x34, the state, which reads 0x80000000.

### Copies of memory (DMA)

Four channels, at the device registers 0x200, 0x208, 0x210 and 0x218, each
with: +0 control, +1 count, +2 and +3 the origin (high, low), +4 and +5 the
destination, +6 and +7 the list. All are kept; the list is not followed. At 0x220
is the state, where a write clears the bits that are 1. 0x223, 0x225 and 0x226
exist, read 0 and are written in the log as not made.

A write to the control with bit 31 set does the whole copy before the order
ends. The low 16 bits of the count are the number of pieces (0: nothing), bits
26 and 25 of the control the size of a piece (1, 2, 4 or 8 bytes). Bit 24 makes
the destination go on after each piece and bit 23 the origin; without it, the
same address is used for all of them, and each piece is written there, also when
it is a device. When both go up, a copy over itself comes out as if the origin
had been read whole first. If either side is not whole in reach, nothing is
copied. The control and the count are not changed, no state is set and there is
no interrupt.

With bit 2 an address that goes on goes down instead of up, by the size of a
piece.

### PCI-X bridge

The address of the configuration takes only whole words at its first byte; the
two low bits are dropped and bit 31 is set always, whatever is written: there
are guests that leave it out. The datum is little-endian. The first slot given
to a card is 1. All the pins of all the slots are one line.

The registers are little-endian words:

| Offset | What |
|---|---|
| 0x00 to 0x3f | kept as written |
| 0x68, 0x6c | outbound window 0: address in the processor's side, low and high |
| 0x70 | its size and its enable |
| 0x74, 0x78 | its address in PCI, low and high |
| 0x7c, 0x80, 0x84, 0x88, 0x8c | outbound window 1, the same five |
| 0x90 | window 2: size, only kept |
| 0x98, 0xf8 | inbound window 0: size and enable, low and high |
| 0x9c, 0xa0 | its address in the processor's side, low and high |
| 0xa4 | inbound window 1: size and enable, 32 bits |
| 0xa8, 0xac | its address |
| 0xb0, 0xfc | inbound window 2: size and enable, low and high |
| 0xb4, 0xb8 | its address |
| 0xe0 | state, kept |
| others | read 0, writes nothing; both to the log |

- An outbound window is there while bit 0 of its size is 1. Its size is two's
  complement: the value without bit 0, negated. If that gives 0 the window has 4
  GiB less one byte. It shows the memory of PCI.
- An inbound window is there while bit 0 of its size is 1; the size is the value
  without its three low bits, negated in 64 bits. All begin at address 0 of
  PCI, behind the memory of the cards themselves, and show the memory of the
  machine from their address on.
- A window is moved at once by each write to any of its words.
- A reset takes all the windows away and puts everything at 0, except the high
  half of the size of the inbound windows, all ones. The words from 0 to 0x3f are
  not touched.

Cards: at slot 6 the graphics chip `sm501` (another page, not written yet). With
the default devices, a disk card `sii3112` in the first free slot: the first IDE
drive on its first channel, and on its second one the second IDE drive or, if
there is none, the third.

### PCI Express

Two root buses, `pcie.0` and `pcie.1`, with no card, enough for a guest to find
them empty. Each has 23 device registers, from 0x100 and from 0x120, all kept
and read back:

| Offset | What |
|---|---|
| 0, 1, 2 | configuration window: address high, low, and mask |
| 3, 4, 5 | message window, the same |
| 6 to 9 | outbound 1: address high, low, mask high, low |
| 10 to 13 | outbound 2 |
| 14 to 17 | outbound 3 |
| 18, 19, 20 | registers window: address high, low, and mask |
| 21 | special |
| 22 | configuration |

Only the mask of the configuration window does something: with bit 0 at 1 the
configuration of the bus appears at the address, with a size that is the mask
without bit 0, negated in 32 bits. More than 256 MiB is 256 MiB (the firmware
asks for 512). A size of 0, of less than 1 MiB or that is not a power of two
opens no window: the value is kept and a line goes to the log.

### The clock on I2C (`m41t80`)

The first byte written after a start is the register; each byte more moves it
forward by one and changes nothing. Reads go forward by one. All in BCD: 0 the
hundredths of a second, 1 seconds, 2 minutes, 3 hours, 4 day of the week, 5 day,
6 month, 7 year of the century. From 8 to 19 it reads 0 and says to the log that
it is not made; beyond, 0 and a mistake of the guest. A read with no register
given begins at 0. The time is the one of the machine, with its option for the
clock.

### Start

Without a kernel: the flash has a block of 64 KiB, bytes, maker 0x89, device
0x18, and takes the first drive of the kind `pflash`. With none, it is empty
and the file `u-boot-sam460-20100605.bin` goes to 0x4_fff8_0000. The processor
begins at 0xfffffffc with a translation of 256 MiB from 0xf0000000 to
0x4_f000_0000.

With a kernel: as in `bamboo`, with the same addresses, but the file of the tree
is `canyonlands.dtb`, only the lower 2 GiB are translated, R6 = 0x45504150 and
R7 = 16 MiB − 8. In the tree:

- `/memory` as in `bamboo`; `/chosen` is made, with the same three;
- `/cpus/cpu@0`: both frequencies 1,150 MHz;
- the node `/cpm`, if it is there, is taken away;
- every node compatible with `ns16550`: `clock-frequency` 11,059,200;
- `/plb` 230 MHz, `/plb/opb` 115 MHz, `/plb/opb/ebc` 115 MHz.

More than 2 GiB or less than 64 MiB of memory is refused, each with its error.

The firmware by default is GPL. It is not ours to carry in the engine: until
there is one of our own, the file is looked for and, if it is not there, the
machine says so. The tree has to be ours, as in `bamboo`.

## The disk card `sii3112`

A PCI card: maker 0x1095, device 0x3112, revision 1, class RAID, pin A, size
of the cache line 8. Two channels, each with one drive.

Region 5 is memory, 0x200 bytes, little-endian. The other five are ports that
show pieces of it: 0 the 8 bytes at 0x80, 1 the 4 at 0x88, 2 the 8 at 0xc0, 3 the
4 at 0xc8, 4 the 16 at 0.

| Offset | What |
|---|---|
| 0x00, 0x08 | order of the direct access of channel 0, 1 |
| 0x01, 0x09 | 6 bits kept |
| 0x02, 0x0a | its state |
| 0x04 to 0x07, 0x0c to 0x0f | its table |
| 0x10, 0x18 | the same order when written; read, see below |
| 0x11, 0x19 and 0x12, 0x1a | written, as 0x01, 0x09 and 0x02, 0x0a |
| 0x80 to 0x87, 0xc0 to 0xc7 | the registers of the IDE channel |
| 0x8a, 0xca | its second state, and its control |
| 0xa0, 0xe0 | interrupt and settings: 0x65150000, and bit 11 is the interrupt |
| 0x100, 0x180 | SATA control: 12 bits kept; bit 0 resets the channel |
| 0x104, 0x184 | SATA state: 0x113 with a drive, 0 without; not writable |
| 0x148, 0x1c8 | which SATA errors interrupt: bits 16 to 31, with the mask 0x3eed |
| others | read 0, writes nothing |

Reading 0x10: bits 0 to 7 the order of channel 0; bit 4 also the interrupt of
channel 0; bit 6 that of channel 1; bit 14 the interrupt bit of the state of
channel 1; bits 16 to 23 the state of channel 0, 24 to 31 that of channel 1.
Reading 0x18: the order of channel 1, bit 4 also its interrupt, and bits 16 to
23 its state.

The line of the card is up while either channel has its bit 11. A reset puts
0xa0 and 0xe0 at their value and resets both channels.

## State that moves

What is written above as kept has to travel when a machine is saved or moved:
the banks and the windows as they are, and not only as they were at the start.

## Compared

The memory map of both machines, their processors and the cards at the start
were compared with what the original answers when it is started without a guest:
the same. The rest is read, not measured.
