# `sungem`, the network card of the new Macs

The one that `mac99` has if nobody says another. It is Sun's GEM, that Apple put in its bridge.

Public document: "GEM Gigabit Ethernet ASIC Specification" of Sun. The registers below are those that have an effect; the names are those of that document.

A PCI card: vendor 0x106b, device 0x0021, revision 1, class 0x0200, no subsystem, line A, minimum grant and maximum latency 0x40; it says that it is fast, medium and of 66 MHz. One window of memory of 0x200000 bytes. Options: those of any network card, `bootindex`, and `phy_addr` (0), the number of its transceiver.

Every register is of 32 bits and little-endian. What is not in a list keeps what is written; outside the pieces named in each heading, it reads 0 and ignores writes.

## The window

| At | Is |
|---:|---|
| 0x0000 | Interrupts and reset (0x00–0x1f, 0x1000–0x1010) |
| 0x2000 | Sending (0x00–0x37, 0x100–0x118) |
| 0x3000 | Waking up, 0x14 bytes: it is not there. It reads all ones |
| 0x4000 | Receiving (0x00–0x28, 0x100–0x120) |
| 0x6000 | The line (0x00–0x134) |
| 0x6200 | The way to the transceiver (0x00–0x1c) |
| 0x9000 | The serial link (0x00–0x18, 0x50–0x5c): it only keeps what is written, except 0x04, 0x18 and 0x5c, that cannot be written |

## Interrupts and reset

| At | Is | Notes |
|---:|---|---|
| 0x0000 | State of the bus | Only read |
| 0x000c | State | Bit 0 one that asked for an interrupt was sent, 1 all sent, 2 one sent, 4 one received, 5 no room, 6 broken tag, 14 the line about sending, 15 about receiving, 16 about control. **Reading it clears bits 0, 1, 4, 5 and 6.** Bits 31-19 are always the place of the last one sent |
| 0x0010 | Mask | A 1 silences. On reset 0x0fffffff |
| 0x0014 | Clear | A 1 clears that bit, only of those five |
| 0x001c | State again | Reading it clears nothing |
| 0x1000, 0x1004 | Errors of PCI and their mask | The first is only read; of the second, 3 bits |
| 0x1010 | Reset | Bit 0 sending, bit 1 receiving, bit 2 the pin. When both 0 and 1 are written everything is reset, and they read 0 at once; with only one of them, that half is reset and the bit stays |

- The line is up while any bit of the state is not silenced, without counting 31-19.
- Bit 2 is not cleared by reading nor by 0x14: only by resetting everything. The driver silences it.

## Sending

A ring of descriptors of 16 bytes, two little-endian words of 64 bits: control and address.

| At | Is |
|---:|---|
| 0x0000 | Up to where there is work |
| 0x0004 | Bit 0 on; bits 4-1 the size of the ring, 32 × 2^N. On reset 0x118010 |
| 0x0008, 0x000c | Address of the ring, low and high |
| 0x0100 | Up to where it is sent. Only read |
| 0x0118 | Size of its queue, 0x90. Only read, as 0x24, 0x28, 0x30, 0x34 and 0x108 |

Control: bits 14-0 the length, 20-15 from where to add up, 28-21 where to put the sum, 29 whether to do it, 30 last piece, 31 first piece, 32 tell me.

- Writing 0x0000 sends everything up to there, if this half and the sending of the line (below, 0x30) are on. If not, the write is kept and nothing is sent.
- A first piece throws away what was half done. The sum and its places are those of the first piece.
- The sum is that of the Internet, from its place to the end of the packet, written with the high byte first. If the start or the place is past the last two bytes of the packet, it is not done.
- No packet is longer than 9,016 bytes: what is over is lost.
- After each descriptor, bit 2 of the state goes on, and bit 0 if it asks for it, and 0x0100 moves on; at the end, bit 1.
- With the loop on (below, 0x3c) the packet comes back as received, and does not go out.

## Receiving

| At | Is |
|---:|---|
| 0x0000 | Bit 0 on; bits 4-1 the size, as above; 12-10 how far into the buffer the packet begins, in bytes; 19-13 from where to add up. On reset 0x1000010 |
| 0x0004, 0x0008 | Address of the ring, low and high |
| 0x0020 | Thresholds of pause, on reset 0xf8 |
| 0x0100 | Up to where there are empty ones |
| 0x0104 | Up to where they are full. Only read |
| 0x0108 | Delay of interrupts; it has no effect |
| 0x0120 | Size of its queue, 0x140. Only read, as 0x18, 0x1c, 0x24, 0x28 and 0x110 |

- The ring is full when the place after the last full one is that of 0x0100. Then, or while this half or the receiving of the line are off, packets wait outside; they are asked for again when either of them goes on.
- A packet of less than 6 bytes, or that with its 4 of check is longer than the most allowed (below, 0x54), is lost.
- Whose it is, in this order: everybody's, if everything is accepted; the broadcast; a group: if all groups are accepted, or by the table; the address of the card; its second address. If none, it is lost.
- The table has 16 registers of 16 bits. With C the check of 32 bits of Ethernet (low bit first) of the 6 bytes of the address, without inverting at the end: bits 31-28 of C choose the register, and bits 27-24 the bit, 0 being the highest.
- The packet is written at the address of the descriptor without its low 3 bits, plus the offset.
- Then the first word of the descriptor is written: bits 15-0 the sum of the packet from its place, not inverted; 30-16 the length; 59-44 the high 16 bits of C; 60 it came by the table; 61 by the second address. The address is written back as it was.
- The length counts 4 more bytes unless the line takes off the check (below, bit 2 of 0x34). Those 4 are not written: nobody looks at them.
- Bit 4 of the state goes on, and bit 5 if that was the last place.

## The line

| At | Is | Notes |
|---:|---|---|
| 0x00, 0x04 | Reset sending, receiving | They always read 0: it is already done |
| 0x10, 0x14, 0x18 | States | Only read, and reading clears them (of the last, bits 31-16 stay). Nothing here ever sets them |
| 0x20, 0x24, 0x28 | Their masks | |
| 0x30 | Sending | Bit 0 on |
| 0x34 | Receiving | Bit 0 on, 2 take off the check, 3 accept everything, 4 all groups, 5 use the table |
| 0x3c | The way out | Bit 1 the loop |
| 0x50 | Shortest packet | 10 bits; no effect |
| 0x54 | Longest packet | 15 bits count |
| 0x80–0x88 | Address of the card, 16 bits each, the last two bytes first | On reset, that of the machine |
| 0x8c–0x94 | The second address, the same way | |
| 0xc0–0xfc | The table | |
| 0x114, 0x134 | | Only read |

Bits 14, 15 and 16 of the state of the card are for these three. The original works them out only when a mask is written, and with the mask and the state the other way round: a mask with any bit on raises its bit. As the states are always 0, ours leaves them at 0, which is what the document says; if a guest is found that needs the other, it is written here.

## The transceiver

0x0c sends an order and at once has its answer; 0x10 is its configuration, where bit 8 always reads 1 and bit 9 always 0; 0x18 and 0x1c are only read.

The order: bits 31-30 have to be 01, or it reads 0xffff; 29-28 are 1 to write and 2 to read; 27-23 which transceiver; 22-18 which register; 15-0 the data. The answer has bit 16 on: the data when it reads, the order itself when it writes, 0xffff for any other order. Writing changes nothing.

It says that it is a BCM5201. Another number than `phy_addr` reads 0xffff. Its registers:

| Register | Reads |
|---:|---|
| 1 | It can do 100 Mb/s in both ways and agree by itself (0x4008); and if the cable is in, that it has agreed and there is link (0x0024) |
| 2, 3 | 0x0040, 0x6210 |
| 4, 5 | 100 Mb/s in both ways (0x0100) |
| 0x18 | 3 |
| The rest | 0 |

## When a machine is moved

`sungem`, version 0, in this order: the PCI device; the address of the card; `phy_addr`; every register of the six pieces that are kept (0x800, 0x400, 0x800, 0x80, 8 and 0x18 words); the sizes of the rings less one, receiving and sending; the 9,016 bytes of the packet half done, how many there are, and the control of its first piece.

What arrives is of another computer: the length of the packet half done has to be 9,016 at most, and the sizes of the rings are worked out again.

## What is not proved

This was only read. Nothing was run.
