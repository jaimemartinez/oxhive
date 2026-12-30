# The machines of `hppa`

Public documents: "PA-RISC 1.1 Architecture and Instruction Set Reference Manual"; "PA-RISC 2.0 Architecture" (Kane), with its appendix H on absolute addresses; HP's external reference specifications of Dino, Lasi, Astro and Elroy, which the PA-RISC Linux project keeps; Intel, "82596CA High-Performance 32-Bit Local Area Network Coprocessor". What follows is what is done of them, and what they leave open.

| Name | Text | Processor | Memory at the start | At most |
|---|---|---|---:|---:|
| `B160L` (the one by default) | "HP B160L workstation" | `hppa` (PA 1.1, 32 bits) | 512 MiB | 3.75 GiB |
| `C3700` | "HP C3700 workstation" | `hppa64` (PA 2.0) | 1 GiB | 256 GiB |

Both: 1 to 16 processors, 1 at the start; big-endian; pages of 4 KiB; disks by SCSI (`lsi53c895a`, which is there only if some disk is given so); network card `tulip`; order of start `cd`. In `C3700`, the memory above 3.75 GiB is at 0x1_00000000.

Refusals: "The HP B160L workstation requires a 32-bit CPU. Use '-machine C3700' instead.", "The HP C3000 workstation requires a 64-bit CPU. Use '-machine B160L' instead." (it says C3000). With more memory than the most: "Max RAM size limited to N MB", as a notice, and the machine starts with the most.

## Addresses

They are given in 32 bits. In `C3700` they are the ones that the processor makes of them without wide addresses (appendix H, 40 bits kept):

- with bits 31-28 other than 15, the same;
- 0xf1000000 to 0xffffffff, extended with ones to 64 bits (0xfffa0000 is 0xffffffff_fffa0000);
- 0xf0000000 to 0xf0ffffff, with ones in bits 63 to 36 (0xfffffff0_f0000000).

| At | What | In |
|---:|---|---|
| 0 | Memory | both |
| 0xf0000000 | Memory of the firmware, 8 MiB; the word of the power button at 0xf07ffff0 | both |
| 0xf8000000 | Registers of the screen, 4 MiB | both, with a screen |
| 0xf9000000 | Memory of the screen, 8 MiB; without it, in `B160L`, the ports of ISA, 2 KiB, with a pair of 8259 | both |
| 0xfed00000 | Astro, 256 KiB, with four Elroy | `C3700` |
| 0xffd00000 | Lasi, 1 MiB | `B160L` |
| 0xfff80000 | Dino, 4 KiB | `B160L` |
| 0xfffa0000 | Selection of `fw_cfg`, 2 bytes; its data at 0xfffa0004, 1 byte | both |
| 0xfffb0000 + 0x1000 × N | Processor N | both |

Of each processor:

| At | What |
|---:|---|
| +0 | Only by 4 bytes. A write of N asks the external interrupt N: it puts bit 31 − (N and 31) of the register of external interrupts, or 63 − (N and 63) in a processor of 64 bits whose default state is wide. A read gives that register |
| +0x10 | The clock, 8 bytes: seconds since 1970 of the clock of the machine; a write changes the difference |
| +0x18 | Processor 0 only: a write sends a byte to the first serial line, or to the error output of the program if there is none; a read gives 0xe9 |

The external interrupt 0 is that of the timer of the processor.

## What is given to the firmware

Files of `fw_cfg`, numbers of 8 bytes, little-endian:

| File | What |
|---|---|
| `/etc/firmware-min-version` | 12 |
| `/etc/cpu/tlb_entries` | 240 in 32 bits, 256 in 64 |
| `/etc/cpu/btlb_entries` | 16 in 32 bits, 0 in 64 |
| `/etc/hppa/machine` | The name of the machine, text with its 0 |
| `/etc/hppa/power-button-addr` | Address of the word of the power button |
| `/etc/hppa/rtc-addr` | Address of the clock |
| `/etc/hppa/DebugOutputPort` | Address of the console of the firmware |
| `/etc/qemu-version` | The version, text with its 0 |

Besides, the number of processors, the most there can be (16), the memory, the first letter of the boot order with its later changes, and the number of further roots of PCI.

When the user asks to turn off: if bits 31-8 of the word of the power button are 0, the machine turns off at once; else bit 0 of that word goes off, and turning off is the guest's.

Firmware: `hppa-firmware.img` in `B160L`, `hppa-firmware64.img` in `C3700`, or the one of `-bios`; a big-endian ELF of PA-RISC that has to fit between 0xf0000000 and 0xf0800000. Without it: "no firmware provided"; "could not load firmware 'F'"; "Firmware overlaps with memory or IO space". Under `qtest` none is looked for.

`-kernel`: a big-endian ELF, each address with its four highest bits off. The command line goes to 0x4000, 4 KiB at most with its 0. The initial disk goes as high as it can, on a page, under the smaller of the memory and 1 GiB, less 64 KiB. "could not load kernel 'F'", "could not load initial ram disk 'F'", "kernel and initial ram disk too large!".

### At a reset

Every processor begins at the entry of the firmware, with only the bit Q of its state on and `r5` = its own address (0xfffb0000 + 0x1000 × N). Processor 0 has besides:

| Register | With a kernel | Without |
|---|---|---|
| `r26` | Memory | the same |
| `r25` | Entry of the kernel | 1 if a menu was asked for, else 0 |
| `r24` | Address of the command line | First letter of the boot order |
| `r23`, `r22` | Start and end of the initial disk | 0 |
| `r21` | Number of processors | the same |
| `r19` | Address of `fw_cfg` | the same |

A second start does not load the kernel again: it is as without one, with the letter `c`.

## What is on PCI

| Device | What |
|---:|---|
| 2.0 | `diva-gsp`, in both |
| The first free from 1.0 | `lsi53c895a` if there are disks of SCSI; the network cards; in `C3700` with a screen and without `-nodefaults`, `pci-ohci` with `usb-kbd` and `usb-mouse` |

The serial lines of `-serial` go in `B160L` to that of Lasi and to that of Dino, in this order; in `C3700`, to the ports of `diva-gsp`.

### `diva-gsp`

103c:1048, subsystem 103c:1049, revision 3, class 0x0700, interface 2 (option `prog_if`), line A. Region 0, memory of 4 KiB: three ports 16550 of 8 registers at 0, 8 and 16. Region 1, memory of 128 KiB that can be read ahead, empty. The line is on while that of some port is. Options: `chardev1` to `chardev4`, `disable`, `subvendor` (0x1049), which chooses the ports:

| Subsystem | Ports at |
|---|---|
| 0x1049 (Tosca, first), 0x1223 (Superdome), 0x1226 (Keystone) | 0, 8, 16 |
| 0x1227 (Powerbar), 0x132a (Hurricane) | 0 |
| 0x104a (Tosca, second) | 0, 8 |
| 0x1282 (Everest) | 0, 16, 56 |
| 0x104b (Maestro) | 0, 8, 16, 56 |

There is also `diva-aux`, which the user cannot ask for: 103c:1290, subsystem 103c:1291, revision 1, class 0x0702, interface 2, line A, with a region of memory of 16 bytes that is empty.

## Lasi (`B160L`)

Big-endian; accesses of 1, 2 or 4 bytes, at the first address of each register; any other: error of the bus.

| At | What |
|---:|---|
| 0x00 | Requests, only to read |
| 0x04 | Mask |
| 0x08 | Pending: a read gives it and clears it, a write clears it |
| 0x0c | Control: a read gives only bit 8 (error of the bus); while it is on, no interrupt is sent |
| 0x10 | Where interrupts go: the address with the five lowest bits off, and in these the number to write there. At a reset 0xfffb0003 |
| 0x2000, 0x4000, 0x5000, 0x7000, 0xa000 | Reset of the parallel port, sound, serial port, network and floppy disk; they read 0 |
| 0x9000 | Clock in seconds, 32 bits; a write puts it |
| 0xc000 | A write of 2 turns the machine off; reads 0 |
| 0xc004, 0xc010 | Two registers that keep what is written |
| 0xc008, 0xc00c | Version, 0, and general reset; read 0 |

When line N goes on, bit N of the pending goes on; if the mask has it, that of the requests too, and the interrupt is sent. Lines: 5 serial port, 7 parallel port, 8 network, 26 keyboard and mouse.

Inside: serial port at 0x5800, registers 1 apart, big-endian, 7,272,727 / 16 bauds with divisor 1; parallel port at 0x2800; network at 0x7000; keyboard at 0x8000 and mouse at 0x8100.

### Keyboard and mouse (`lasips2`)

Each port has 0x100 bytes; only bits 3-2 of the address count.

| At | Read | Write |
|---:|---|---|
| 0 | 0 the keyboard, 1 the mouse | Reset: nothing |
| 4 | Next byte | A byte for the device |
| 8 | Control | Control |
| 12 | State | — |

Control: bit 0 on, 1 loop, 5 diagnosis, 6 and 7 the levels of data and clock in diagnosis. In loop, what is written comes back in the reading, and asks for the interrupt till it is read. State: bit 0 there is a byte, bit 4 some of the two ports asks for the interrupt, bits 6 and 7 data and clock, on except in diagnosis with that bit of the control off. The two share one line.

### Network (`lasi_82596`)

An Intel 82596. Address 08:00:09:ef:34:f6. It is there when the network of the board is asked for (`-nic user,model=lasi_82596`, or `lasi`). Only by 4 bytes:

| At | Write | Read |
|---:|---|---|
| 0 | Reset | 0xffffffff |
| 4 | The command to the port in two writes: first the low half, then the high; bits 3-0 of the first are the order (0 reset, 2 address of the initial structure) and the whole, with bits 7-0 off, the address | 0xffffffff |
| 8 | Call of attention | 0xffffffff |
| 12 | Writes the address of the card, 6 bytes, at that place of memory | 0xbeefbabe |

All in the memory of the guest is big-endian by halves of 16 bits, with the low half of each number of 32 first. Only the linear mode, flexible in reception. A null pointer is 0xffffffff; in the list of commands, also 0.

- The first call of attention after the order 2 reads byte 3 of the initial structure, then at 8 the address of the intermediate, in this at 4 the address of the control block, and clears its byte 1.
- Each call takes the word at 2 of the control block, writes 0 there, and does in order: bits 15-12 clear those of the state; bits 10-8 command unit (1 begin, 4 abort); bits 6-4 reception (1 begin, 2 go on, 3 suspend, 4 abort); bit 7 reset. The state goes at 0: 15 a command with interrupt ended, 14 a frame came, 13 the command unit stopped, 12 reception stopped, 10-8 and 6-4 the states.
- The list begins at 4 of the control block. Of each command: state at 0 (0x4000 while it is done, 0xa000 at the end), order at 2 (bit 15 last, 14 stop after it, 13 interrupt), next at 4.

| Command | What |
|---:|---|
| 0 | Nothing |
| 1 | Address of the card, 6 bytes at 8 |
| 2 | Configuration: length in the 4 low bits of byte 8, from 4 to 14; it is copied from 8. Byte 2 is kept and 0x82, or 0x40; bit 3 of byte 7 is 0; byte 10, the shortest frame, at least 5; byte 12 and 0x40; byte 13 or 0x3f |
| 3 | List of groups: length in bytes at 8, addresses at 10, 64 at most; a table of 64 by bits 7-2 of the CRC of the address |
| 4 | Sends: list of pieces from 8; of each, length in bits 13-0 of 0 with the last in bit 15, next at 4, data at 8. The pieces make one frame |
| 5 | Test of the cable: at 8, 0x8000 if it is connected, 0 if not |
| 6, 7 | Dump and diagnosis: they end as good, with what the manual says |

- Reception: with it suspended or without cable, the frame waits outside. Shorter than byte 10: lost. Byte 8 of the configuration: bit 0 all frames, bit 1 none of all stations; byte 11: bit 5 groups, which are looked up in the table. The rest, only for its own address.
- The frame, with its CRC of 4 bytes, goes into the pieces of the descriptor at 8 of the control block: it needs bit 3 of the word at 2; its list of pieces at 8. Of each piece: at 0 what came, with bits 15 (last) and 14 (full); next at 4, address at 8, room at 12, with its last mark in bit 15. Then the next descriptor gets at 8 the first free piece, and the state is 0xa000, and 1 if it was for all or for a group. Bit 14 of the word suspends reception.
- What is not whole or not possible (a null pointer, a piece without room, a list that comes back on itself, a mode that is not done) **ends that frame or that command with an error in its state, never the program**. A round over a list has a limit of steps and leaves the rest for a later turn.

## Dino (`B160L`)

Big-endian, accesses of 1, 2 or 4 bytes at the first address of each register; the rest, error of the bus.

| At | What |
|---:|---|
| 0x004, 0x010 | Where interrupts go, first and second, as in Lasi. At a reset 0xfffb0003 |
| 0x00c, 0x014 | Only to read: level and mask, of those not chosen by 0x024 and of those chosen |
| 0x018 | Mask |
| 0x01c | Pending: a read gives it and clears it, a write clears it |
| 0x020 | Address of the transfer of control: 0xfffa0030 or (written and 0x1e000) |
| 0x024 | Which go by the second address |
| 0x028 | Level, only to read |
| 0x038 | Control: bits 8-7 at 1 open the windows to PCI |
| 0x05c | 2 bits |
| 0x060 | Bit N, from 1 to 30: window N, 8 MiB at 0xf0000000 + N × 8 MiB, the same address in PCI |
| 0x064 | Address of the configuration of PCI, only by 4 bytes; it reads what was written |
| 0x068 | Data of the configuration, little-endian; bit 31 of the address need not be on |
| 0x06c | Data of a port of PCI, at the address of 0x064 and the 2 low bits of this; big-endian |
| 0x800-0x833 | Registers that keep these bits: 0x800 1, 0x804 7, 0x808 7, 0x80c 8, 0x810 7, 0x814 9, 0x818 32, 0x81c 8, 0x820 30, 0x824 24, 0x828 22, 0x82c 32, 0x830 9. Read always 0: bit 0 of 0x804, bits 2-0 of 0x81c, bits 3, 7-5, 12-16 and 24 of 0x820 |

- A line that goes on puts its bit in the pending; with its mask, the interrupt is sent. Lines 0 to 3 of PCI, 10 the serial port. A card goes to line (number of the device and 3), whichever its own is.
- A card sees the memory of the machine below 0xf0800000, PCI from there to 0xff7fffff, and the machine from 0xfff00000.
- Serial port at 0x3800 with line 10, as that of Lasi.

## Astro and Elroy (`C3700`)

Little-endian, accesses of 4 or 8 bytes; the half with bit 2 of the address on is the high one. An address in no row: error of the bus.

| At | At a reset | What |
|---:|---:|---|
| 0x00000 | 9 | Who it is |
| 0x00008 | 0x29cf | Control, 24 bits |
| 0x00010, 0x00030, 0x00078, 0x10220, 0x10230 | — | Read all ones, writes lost |
| 0x00300-0x003d7 | below | 27 registers of ranges |
| 0x10200, 0x20050 | — | Read 0 |
| 0x20040 (and 0x22040) | 0xc5f | Configuration of the ropes |
| 0x20108 | 0 | State |
| 0x20200-0x2023f | 0 | One of each rope |
| 0x20300, 0x20308, 0x20310, 0x20318, 0x20320 (and + 0x2000) | 0 | Translation: base, mask, purge, size of page, table |
| 0x20400 | 0xb03 | Purge |
| 0x22108 | 0 | State |
| 0x30000 + 0x2000 × rope | | An Elroy; where there is none, 0 and 8 read 0, and 0x28 and 0x30, all ones |

Ranges at a reset: 0x360 0xf4000001, 0x368 0xfc000000, 0x390 0xfffee00001, 0x398 0xffffff0000, 0x3a0 0x3400000000000000, 0x3c0 0xfffee00000, 0x3c8 0xffffff0000; the rest 0. The first twelve are four direct windows of base, mask and rope: with bit 0 of the base on and a size other than 0 (the mask with its sign changed), that range goes to the Elroy of that number.

The four Elroy are in ropes 0, 1, 4 and 6, each with its own PCI bus; the user's cards go only on the first. Rope R has the memory 0xf4000000 + R × 8 MiB, the same address in PCI, and the ports 0xfee00000 + R × 0x2000.

Translation of what the cards ask, in pages of 4 KiB. Without bit 0 of the base, or if the address and the mask is not the base: the address as that of the table of 32 bits above, or itself if it is longer. Else the entry number (address >> 12) of the table, 8 bytes, little-endian: bit 63 valid, and the address with its 12 low bits off. Not valid: the access fails. A write to the purge forgets what was kept.

Each Elroy, 8 KiB, little-endian, 4 or 8 bytes:

| At | What |
|---:|---|
| 0x0008 | 0x6000005 |
| 0x0040, 0x0048 | Address and data of the configuration of PCI |
| 0x0058 | Its number, and again in bits 15-8 |
| 0x0080 | Mask of the arbiter |
| 0x0108 | Control; bit 6: an address in no row is an error of the bus; off, it reads all ones |
| 0x0200-0x024f | Ranges: 0xf0000001, 0xf8000000, 0xf800000001, 0xff80000000, 0xf0000001, 0xf0000000, 0xf800000001, 0xfc00000000, rope × 0x2000 + 1, 0xe000 |
| 0x0680, 0x0688 | Configuration of errors; errors, 0 |
| 0x0800, 0x0810 | Choice of a register of interrupts, and its data |
| 0x0840 | End of an interrupt, by its number (6 bits) |

Registers of interrupts: 1 is 0x200001; from 0x10, two for each of the 8 lines. The first: bits 5-0 the number, 13 low, 15 by level, 16 off. The second is the processor: its bits 23-16 are bits 27-20 of its address, and its bits 31-24, bits 19-12. At a reset, line N: number N + 2, low, by level, off, processor 0. A line that goes on with its register not off writes its number at the address of the processor, once until its end is told; if it is still on then, again. A card goes to line (number of the device and 7).

## The screen (`artist`)

Options `width` (1280), `height` (1024), `depth` (8; with 1 it says one colour), `disable`. From 640×480 to 2048×2048: out of it, "artist: screen size can not exceed 2048 x 2048 pixel." or "artist: minimum screen size is 640 x 480 pixel.", and the nearest is taken. Registers of 4 MiB, big-endian, 1 to 4 bytes, where a part of a register changes only that part.

Planes: the picture (width × height, 1 byte), the colours (2048 × 4 bytes, those of the picture from 0x400: 256 of 4 bytes, `00rrggbb`), two of the pointer and one of attributes, of 64 × 64. Bits 15-12 of the way of access choose the plane: 1 picture, 6 and 7 pointer, 13 attributes, 15 colours.

| At | What |
|---:|---|
| 0x100080 | With 0x7d, filling takes its height from the size and goes on down |
| 0x1004a0 | Place in the plane; clears the row |
| 0x1005a0 | Mask of points |
| 0x100600, 0x100604 | Data; the place goes on in X |
| 0x100620 | Data; the row goes on in Y |
| 0x100800, 0x100804, 0x100808 | Start, size and origin (X in the high half, Y in the low) |
| 0x100820 | Kept |
| 0x1008a0 | Letter: next two rows |
| 0x100a00 | Start, and fills the rectangle |
| 0x100a04 | Size, and fills; with a write of half, the other half is that of 0x100804 |
| 0x100aa0 | Letter: first two rows |
| 0x100b00 | Destination, and copies |
| 0x100b04 | Size, and copies to the start |
| 0x100ccc | Length of a line in its high half, and draws it, or its next stretch |
| 0x100e04, 0x100e44 | End of a line, and draws it; the start moves to its end |
| 0x100ecc | Stretch, and begins a line in stretches |
| 0x118000 | The way of access for writing and reading; 0x118004 writing, 0x118008 reading |
| 0x11800c | Plane of control: with other than 0, neither filling nor copying is done |
| 0x118010, 0x118014 | Colour of the front and of the back |
| 0x118018 | Mask of planes, at the start 0xff |
| 0x11801c | Operation, at the start 0x23000300: bit 29 the mask of points counts, bit 28 the back is not painted, bits 11-8 the operation, bit 1 filling with the front |
| 0x300008, 0x380008 | Read 0x10: room for orders |
| 0x300100 | Place of the pointer |
| 0x300104 | Pointer: bit 7 seen, bits 7-4 and 3-0 what is taken from X and Y |
| 0x300200 | Edge: any write puts 0x202000 |
| 0x300208 | Bits 31-24 read the low 8 of the height |
| 0x300218 | Bits 27 and 25, both on: the screen is on (so at the start); bit 18 changes at each read; bits 15-8 read the high 8 of the height |
| 0x300308 | Control, bit 23 on at the start |
| 0x211110 | Reads width and height; bit 31 one colour |
| 0x30023c | Reads 0xac4ffdac |
| 0x380004 | Reads 0x6dc20006, or 0 with `disable` |
| 0, 0x100000, 0x300000, 0x300004, 0x380000 | Read 0 |

- Operations, always under the mask of planes: 0 clears, 3 copies, 6 exclusive or, 10 inverts, 15 puts ones. Another: nothing.
- Ways of writing, by the high half: 0x3ba0 and 0xbbe0, four points, first the lowest byte, the address is the place; 0x1360, four points, first the highest byte, the address is Y × 2048 + X; 0x13a0, the same with the address / 4; 0x2ea0, a point for each bit with the two colours, address / 4; 0x28a0, the same with 1 and 0. After a write through 0x100600 the place goes on 4, and 16 with 0x13a0.
- Of reading: 0x3ba0, 0x13a0 and 0x2ea0, four points from the address / 4, in the same order as when writing. Another: all ones.
- The memory of the screen is written and read in the same way, at the address.
- A letter is of 16 points of width in each half, first the high; at the end of its height the start moves by its width.
- A line of length by 0x100ccc goes along each axis as the sign of that half of the size (0: does not move).
- The pointer is of 32 × 32: a point of the first plane is black, of the second white. X is ((place >> 19) + 4) × 4 − H, plus ((place >> 16 and 7) − H, and 3), plus 7, less bits 7-4 of the control, with H = 4 × (the two middle bytes of the edge + 2); Y is the height less the low half of the place, less bits 3-0.
- With the screen off, black.
- Each point is looked at against the plane, in both directions and also below 0, before it is touched: one that is out is not done and the rest goes on. Of a read of four points, those that are out are 0.

## Processor

Exceptions, registers and instructions are those of the manuals. What they leave open:

- Table of translations: 256 entries; in 32 bits, 16 of them are of blocks.
- After a reset, before the board: address 0xf0000004, state with only the bit of masked machine checks; in 64 bits, the diagnosis register 2 with the mixing of spaces on.
- Physical addresses of 40 bits in both. With wide addresses, only the low 40 bits, with their sign.
- The interrupt asked for from outside (`nmi`) is the transfer of control, in all the processors.
- `gdb`: 128 registers of 4 bytes in both, without a description of them.

## State

| Name | Version |
|---|---|
| `cpu` | 1, with `env` 4 and in it `env/tlb` 1 |
| `Dino` | 2 |
| `Lasi` | 2 |
| `Astro` | 1 |
| `Elroy` | 1 |
| `lasips2`, with `lasips2-port` for each | 1 |
| `i82596`, with another `i82596` inside | 1 |
| `artist` | 3, takes from 2 |
| `pci-diva-serial` | 1 |

What ours sends besides, in sections of its own that are there only when it is needed: the rest of the registers of Dino and its address of the configuration; the 82596 while its rings are in use; what is drawn in the screen by stretches, and its planes.

## Not looked at yet

No guest was started to compare. The addresses, the cards and the names were compared with what the original answers, with both machines started without a guest.
