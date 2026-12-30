# The chips of the machine `q800`

Behaviour only, in our own words. Public documents: Apple "Guide to the Macintosh Family Hardware", Technical Note HW26 (built-in video of the Quadra) and "Designing Cards and Drivers for the Macintosh Family", Rockwell "R6522" data sheet, National Semiconductor "DP83932 SONIC" data sheet, Texas Instruments "NuBus Specification", and what Linux and NetBSD say of these machines.

By their headers the board itself, the way its interrupts are joined, the SCSI and serial chips, the keyboard and mouse and their bus may be taken over: the map and the lines are there. The sound is in `asc.md`. Here goes the rest. Everything is big-endian. Only read, not seen running.

## Two small ones

- **`djMEMC`**, 8 KiB: registers of 4 bytes from 0 to 0x34, all kept as written, 0 at reset; the rest reads 0. They move nothing in the map.
- **`IOSB`**: registers at 0, 0x100, 0x200 ... 0x600, 32 bits kept as written, 0 at reset but the first, which is 1; the rest reads 0.

## The two VIA

Types `mos6522-q800-via1` and `mos6522-q800-via2`, 8 KiB each, a register of a 6522 every 0x200 (bits 12-9 of the address, the rest is not looked at), any width. Both timers at 783,360 Hz.

### VIA 1

**Causes** (bits of its flags): 0 once a second; 1 the screen, every 16,625.8 µs; 2 the keyboard bus has a byte. Those of time come at whole multiples of their period of the clock of the machine, and each one is a new edge.

**Port A** always reads 1 in bits 1 and 4 and 0 in 2 and 6: it is what tells a Quadra 800.

**Port B** at reset is 0x3c. Bits: 6 chooses how the interrupts are joined (1 the classic way), and changing it also puts bit 3 at 1; 5-4 the state of the keyboard bus; 3 its signal, 0 is active; 2 the clock chip is not chosen; 1 and 0 its clock and its data.

#### Clock and memory of parameters

With bit 2 at 0. If bit 0 is an output, each rise of bit 1 takes a bit, highest first; at the eighth there is a byte. If it is an input, each fall of bit 1 puts the next bit of the answer in bit 0 while there are any.

First byte, the order, with bit 7 (`r`) at 1 to read; `x` is any:

| Order | What |
|---|---|
| r00x bb01 | Byte bb of the seconds since 1 January 1904, 0 the lowest. They begin at the time of `-rtc`; to write, a second byte is taken and changes nothing |
| 0011 0001 | Test: takes a byte, nothing |
| 0011 0101 | Protection: takes a byte; its bit 7 at 1 stops every writing but this one |
| r010 bb01 | Byte 0x10 + bb of the memory |
| r1bb bb01 | Byte bbbb |
| r011 1sss | A second byte `0bbb bb00` follows: byte 32 × sss + bbbbb. To write, a third with the value |

Any other is ignored. The memory is 256 bytes, kept in the drive that the property `drive` names (in the machine, `-drive if=mtd`), read when it is made and written back at each change; without one it begins with zeros. A reset leaves it. If it cannot be read: `can't read PRAM contents`.

#### Keyboard bus

The state is bits 5-4 of port B: 0 begins an order, 1 and 2 even and odd byte, 3 idle. Things happen when the state changes, and the direction is that of the shift register (bit 4 of its control: 1 out).

*Out.* State 0: polling stops; if an answer of polling is waiting, bit 3 goes to 0; otherwise bit 3 goes to 1 and the shift register is the first byte of an order. States 1 and 2: bit 3 to 1 and the shift register is one more byte. Each of them sets cause 2. State 3: bit 3 to 1, polling goes on, no cause. The order is run when it is whole: three bytes for "listen" to registers 2 and 3, one for the rest. An order has 16 bytes at most; what comes after is dropped. If nobody answers, the answer is two bytes 0xff. A "talk" is kept as the one that polling repeats, and from then on only its device is polled.

*In.* State 0: bit 3 to 1, nothing more. State 3: bit 3 to 1, polling goes on. States 1 and 2 give the next byte in the shift register and set cause 2, and bit 3 tells:

- first byte: 0 if nobody answered;
- second: 0 if another device wants to speak;
- the next ones: 1 while there are bytes. After the last, a byte 0 (0xff if nobody answered) with bit 3 at 0; after that 0xff with bit 3 at 0, and polling goes on.

*Polling*, as often as the bus does it. If there is an answer that nobody has begun to read, its order is put in the shift register. Otherwise the devices are asked: an answer puts its first byte in the shift register and the rest for reading; with none, the shift register has the last "talk" and two bytes 0xff wait. Always bit 3 to 0 and cause 2, and there is no more polling until the answer is read.

NetBSD sends the order that follows a reset of the bus (byte 0) without leaving state 0: writing the shift register, in state 0, out, when it had 0, counts as beginning an order.

#### What the programs of Apple measure

The program of a Quadra measures loops against timer 2; on a processor much faster than the real one the result is so far out that it ends dividing by zero. So:

- After the writes 0x22 to register 12, 0x0c to 8 and 0x03 to 9, in that order with others between, a write of 0x20 to register 14 puts 0x7e00 in the word of memory at 0xd00 and 0x16d7 at 0xd02, unless they are there already. It begins again with each 0x22 to register 12.
- A/UX: after 0xf0 to register 8 and then 0x3c to 9, reads of register 9 give now and then 5 more than they should, until register 9 is written again or 0x20 is written to 14.

### VIA 2

Port A at reset is 0x7f and tells which slots ask, with 0: bits 0 to 5 slots 9 to 14, 6 the screen of the board. Causes: 0 the SCSI has data; 1 a slot; 3 SCSI; 4 sound (classic way). Cause 0 is read live: it is there while its line is active, whatever was written. Writing port B with bit 2 as an output and at 0 turns the machine off (`guest-shutdown`).

### State for a move

All of the 6522, the memory, the clock chip and the bus where they were, and the next moments of the two causes of time. After a move the memory is written to its drive.

## NuBus

32 bits of address. Slot n has 256 MiB at n × 0x10000000 and 16 MiB at 0xf0000000 + n × 0x01000000. Nothing there: a fault of the bus. Type `mac-nubus-bridge`, property `slot-available-mask`; the machine has slots 9 to 14 and shows them at the same addresses of the memory; 9 is taken by the screen. Only one bus: `at most one nubus-bus device is permitted`.

Cards have `slot` (by itself, the first free one) and `romfile`, up to 1 MiB, that goes at the end of the 16 MiB so that its last byte is the last of the slot. Refusals: `Cannot register nubus card, no free slot available`; `Cannot register nubus card, slot N is unavailable or already occupied`; `'slot' value N out of range (must be between 0 and 15)`; `failed to find romfile "F"`; `romfile "F" is empty`; `romfile "F" too large`; `could not load romfile "F"`. The path of a card is `nubus-bus.0/0e`, the slot in two hexadecimal digits.

**`nubus-virtio-mmio`**: at 0 of its slot a `goldfish_pic` ([m68k-boards.md](m68k-boards.md)), and from 0x200 on, 32 `virtio-mmio` of 0x200 with `force-legacy=off`, each on its line. The controller raises the interrupt of the slot.

## Screen

Types `nubus-macfb` (4 MiB of screen at 0 of the slot, registers at 0x800000) and `sysbus-macfb`. Properties `width` 640, `height` 480, `depth` 8, `display` 13.

| `display` | Depth | Size | Bytes a line | First byte | 0x08 | 0x0c |
|---|---|---|---|---|---|---|
| 13 (VGA) | 1, 2, 4, 8 | 640x480 | 0x400 | 0x1000 | 0x100 | 0x71e, 0x70e, 0x706, 0x702 |
| | 24 | 640x480 | 0x1000 | 0x1000 | 0x100 | 0x7ff |
| | 1, 2, 4, 8 | 800x600 | 0x340 | 0xe00 | 0xd0 | 0x70e, 0x706, 0x702, 0x700 |
| | 24 | 800x600 | 0xd00 | 0xe00 | 0x340 | 0x100 |
| 0 (21 inches) | 1, 2, 4 | 1152x870 | 0x240 | 0x80 | 0x90 | 0x506, 0x502, 0x500 |
| | 8 | 1152x870 | 0x480 | 0x80 | 0x120 | 0x5ff |

A size that is not there: `unknown display mode: width W, height H, depth D`, and the list of those that are.

| Register | What |
|---|---|
| 0x00, 0x04 | Kept |
| 0x08, 0x0c | They begin with those of the mode. Writing anything but 0 looks for the first mode of this `display` whose two low bytes are the same; if there is one, it changes |
| 0x1c | The wires that tell the screen |
| 0x104 | Mask: bit 2, the end of the picture, every 16,625.8 µs while it is on |
| 0x108 | Causes, bit 2. The line follows cause and mask |
| 0x10c | Any write clears it |
| 0x200 | Which colour comes next |
| 0x210-0x213 | Red, green and blue in turn, a byte each, and it goes on to the next colour by itself. The same to read |

The rest under 0x200 is kept.

**Wires.** Each screen ties some of its three wires. By number of `display`, 1 is loose: 0→0, 1→1, 2→2, 3→3, 4 and 5→4, 6 and 7→6, the rest→7. Reading gives, for each wire, 1 if it is tied or if what was written has a 0 there. Those of 7 have none tied to earth, but pairs joined: 8 the pair of wires 2 and 0; 9 and 10 the three; 11 and 12 the pair 0 and 1; 13 and 14 the pair 1 and 2. They read 0, unless what was written has a 0 in a wire of a joined pair: then, the opposite of what was written with the two of the pair at 1. With several, the last one counts, in the order 0-1, 1-2, 2-0.

Colours at reset: grey, colour n is 255 - n; the screen, zeros. In 1, 2 and 4 bits the first point is in the high bits. 24 bits are four bytes: nothing, red, green, blue.

State for a move: the kind of screen, colours, which comes next, registers and the timer.

## Floppy controller

Type `swim`, a bus of its own with up to two `swim-drive` (`unit`; only blocks of 512). A drive can be given and its picture changed, but no data are read: it is always told that there is no drive.

It begins as the old chip: 16 places every 0x200; each access, reading or writing, puts a latch (address bits 12-10) at the value of bit 9. Latches 7, 6 and 4 choose the register. Reading gives 0xff with the three at 0, and 0 otherwise. Writing the mode register (7 and 6 on, 4 off) with bit 6 as 1, 0, 1, 1 in turn changes it into the new chip; a value that is not the one expected is passed over.

The new one, also every 0x200: writing 3 parameter (16 in turn), 4 phase, 6 turns off bits of the mode and goes back to the first parameter, 7 turns them on; reading 11 parameter, 12 phase, 14 state (0), 15 handshake: 8 when the phase is 0x77, otherwise 0. The rest reads 0. Mode bit 6 at 0 goes back to the old chip.

## Network

Type `dp8393x`, a SONIC; properties `mac`, `netdev`, `it_shift` (2 raised to it, bytes from one register to the next: 4 in this machine), `big_endian` (on in this one). Registers of 16 bits with the numbers of its data sheet. What is of this one:

- **Order (0).** With reset on, writing without that bit only turns it off. The bits that are written are added; each turns off its opposite: stop receiving and receive, stop the timer and start it. Reset stops sending and loading, and receiving. Send, load addresses, and read a resource end inside the write, and their bits go off.
- **1 and 0x3f** only change in reset, with `0xbfff` and `0xf017`. 3 keeps `0xf000`, 2 keeps `0xffe0`, 4 `0x7fff`. 0x15 to 0x18 keep a multiple of 2, or of 4 with 32 bits. 0x2c, 0x2d and 0x2e keep the opposite of what is written. 0x22-0x24 (the address of the entry in 0x21) are only read, and only in reset, 0 otherwise; 0x28 is 4, the revision; 0x2f is only read.
- **5, causes:** a 1 clears. Clearing "no more resources" (0x20) reads the next resource. The line is up if causes and mask (4) have something in common.
- At reset: 0 is 0x0094, 3 is 0x0101, 2 is 0x0020, 0x13 is 0x02f8, 0x28 is 4, the rest 0. The address of the card is not put in its table: the system reads it from the small ROM of the board.
- **Words in memory** take 4 bytes with bit 5 of register 1, and the value is in the low half; otherwise 2.
- **Loading addresses** (0x200 of the order): as many entries of four words (which one, and three with the address) as 0x27 says, `& 0x1f`, from 0x14:0x26, which go on; then the word of which are on, to 0x25. Cause 0x1000.
- **Timer** (0x2a high, 0x29 low) goes down at 5 MHz while it is started; at zero, cause 0x80, and it goes on from 0xffffffff.
- **Resource:** four words from 0x14:0x17, address and number of words, low half first; then the next, going back to 0x15 after 0x16; if it is the same as 0x18, cause 0x20.
- **Sending.** From 0x06:0x07: state, configuration (`& 0xf000`), bytes in all, pieces, and for each piece address (two words, low first) and bytes; after the last, the address of the next. Up to 65,536 bytes. Bit 15 of the configuration sets cause 0x800, and without it that cause goes off; bit 13 says that the last four bytes are the CRC, which is taken away. A frame shorter than that ends the sending. The state written is `& 0x0fff`, with 1. It goes on until a next address with bit 0 on, or until "halt"; then cause 0x200. No more than 65,536 descriptors in one order.
- **Loop** (0x0600 of register 2): what is sent is received, with 2 in its state.
- **Receiving.** Only with receive on. A frame passes by: 0x1000 of register 2, all but those for many; 0x0800, all for many (state 0x100); 0x2000, the one for all (state 0x80); or the addresses that are on. The frame, its CRC, and 0xff up to a multiple of 2 or 4 go to the resource; five words, state (with 1), bytes with the CRC, address (two) and number of order (0x2b, whose low byte goes up), go to the descriptor 0x0d:0x0e. If the link after them has bit 0 on, cause 0x40, and the next frame looks at the link again, waiting outside while it stays on; otherwise 0 in the word after the link, cause 0x400 and the next descriptor.
- When fewer words are left than 0x13 says, the state has 0x40, and the next resource is read; if there is none, frames are lost until there is. A frame that does not fit in the resource is lost, with cause 0x10, and the next resource is read.

State for a move: the addresses, the registers, and that there is no resource left.
