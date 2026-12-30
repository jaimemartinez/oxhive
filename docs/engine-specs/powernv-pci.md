# The bridges of PCI Express of powernv

For [powernv-machine.md](powernv-machine.md): what POWER8 has (called 3 here), POWER9 (4) and POWER10 (5). Read, not seen running. Bits from the high one of 64; registers of the bridge are of high byte first.

## What there is

`pnv-phb`, with the options `index`, `chip-id` and `version` (3, 4 or 5; without it, `version not specified`). Without `-nodefaults` the chips bring all of theirs, each one with a root port in 00.0; with it none, and they are added with `-device pnv-phb` and `-device pnv-phb-root-port`.

| | Bridges of a chip |
|---|---|
| POWER8 | 3 (8E and 8), 4 (8NVL). A higher number: `invalid PHB index: N` |
| POWER9 | 6 in three groups, of 1, 2 and 3 |
| POWER10 | 6 in two groups of 3 |

A chip that is not there: `invalid chip id: N`. In 4 and 5, a number of no group: `pnv-phb4 chip-id C index N didn't match any existing PEC`. Name for the path of a device: `00CC:NN`, chip and number in hexadecimal. The root bus holds one device only, and has `phb-id` and `chip-id`.

The root port is of IBM (0x1014), 0x03DC, 0x04C1 or 0x0652, revision 0, without interrupt pin; chassis is the chip and slot the number of the bridge; Express at 0x48, errors at 0x100. In 4 and 5 a reset leaves its windows wide open: memory from 0 to 0xFFF0, the prefetchable 0x1 to 0xFFF1 with the high parts 1 and 0xFFFFFFFF.

There are no ports of input and output. Interrupt pin N of a device goes to line N modulo 4, without turning with the slot.

## Registers common to the three

The bridge has 0x1000 bytes of registers in 3 and 0x2000 in 4 and 5. Of 8 bytes, aligned; others are ignored and read all ones. The one exception is 0x130. What is not named is kept.

| | |
|---|---|
| 0x100 | Where the pins begin, in units of 8: bits 5–12 in 3, 4–12 in the others |
| 0x130 | Data of configuration, 1, 2 or 4 bytes, low byte first: of the device in 0x140, its bytes 20–31 without the last two bits, plus the place in 0x130 |
| 0x140 | Bit 0, valid; 4–11 bus; 12–19 device and function; 20–31 register. Without a device, or beyond its room, all ones. In 4 and 5, bus 0 device 0 is not reached this way |
| 0x160 | Bit 8: messages at 0xFFFF0000; bit 14: messages at 1 << 60. In 3, bit 16 opens the window of 32 bits |
| 0x168 | Table of groups: bit 0 valid, address in bits 14–46 (3) or 8–46 |
| 0x1A0 | Where the window of 32 bits begins for PCI |
| 0x1F0 | High bits of the windows of 64: the first 14 in 3, the first 8 in others |
| 0x200 | Reads bit 1: finished |
| 0x208 | Forgets the groups that were looked up |
| 0x210 | In 4 and 5 bits 0 to 2 read 0 |
| 0x220 | Which place of the inner tables: bit 0 goes to the next one after each access, 11–15 the table, 54–63 (55–63 in 3) the place, which turns at the end of the table |
| 0x228 | The place chosen. Tables that are not kept read 0 |
| 0x800 | 0xA300000005, 0xA400000002, 0xA500000002 |
| 0x888 | Bit 0 stays, unless bit 1 is written too: 0 |
| 0xC00, 0xC18 | Errors and their mask; 0xC08 and 0xC20 "and" on them, 0xC10 and 0xC28 "or" |
| 0xC40 | Always 0 |

Only in 3: 0x600 reads 0x441100FC30000000. 0x640 reads bits 19 and 23 if there is a device in bus 1, or 0. 0x240 gives its value and leaves bit 0 set. 0x238 sends the message whose address is written, without looking at the group, and takes 0x240 to 0.

Only in 4 and 5: 0x250 0xE4B8000000000000; 0x258 0x4008440000000400; 0x260 0x0800000000001000; 0x268 0x2000000000000000; these and 0x120, 0x2C8 are not written. Bridges 0 and 3 are the large ones; the others have half of everything, and read 0x2008440000000200, 0x0800000000000800 and 0x1000000000000000. 0x1A40 reads bits 19 and 23. From 0x1000, 0x800 bytes: the configuration of the root port, only by 4 bytes, low byte first.

## Inner tables

| | 3 | 4 and 5, large |
|---|---|---|
| 1 | 8 | 8 |
| 2 | 8, the pins: bits 8–23 the processor × 4, 24–31 priority; others but 56–63 are 0 | 1024, of messages: of each 16 bits, 12 and 13 are 0. Bits 28–31 of 0x220 say which of the four are written, 0 is all |
| 7, 8 | Not kept | 512, only bit 0 |
| 9 | 512 translations, two for each group | 1024 |
| 16 | 16 windows of 64 bits | 64, two for each window |
| 17 | 256 | 512 |
| 20 | 4 | 8 |

## Windows

A window is open if it falls whole inside one of the two rooms of the bridge that are open in the chip; otherwise there is nothing there. Changing it moves it at once.

- **3**: that of 32 bits, base 0x190, mask 0x198, begins in 0x1A0 for PCI. Those of 64: bit 0 valid, 1 of a single group (base aligned to 32 MiB), 2–31 base and 34–63 mask, in MiB; for PCI, the same address with the high bits of 0x1F0.
- **4 and 5**: the even one, bit 0 valid, bit 1 of 32 bits, 8–51 base in units of 4 KiB; the odd one, 8–51 mask. Bit 0 is copied from the one written to the other. That of 32 bits begins in 0x1A0 for PCI and is cut at 4 GiB; the others, the address with the high bits.

## Memory of the devices

The group of a device is read of the table of 0x168, 2 bytes, at 2 × (bus, device and function), and remembered until 0x208 is written. If the table is not valid nothing goes through. A group over 255 in 3 is nothing; in 4 and 5 it is cut to what there is (512, or 256).

The address: bits 0–3 have to be 0 (memory) or 1 (messages). Bit 4 chooses the first or the second translation of the group:

- Bits 0–47 table, in units of 4 KiB; 48–50 levels less 1, 5 at most; 51–55 size, 2^(N+8) entries for each level; 59–63 size of page, 2^(N+11).
- Size of page 0: without translation, the address of 50 bits. In 3, only with bit 51. In 4 and 5, size 0 is closed always; in 3, only when it translates.
- An entry is of 8 bytes, high one first: bit 63 can be read, 62 can be written, address to bit 51. In a middle one, any of the two is enough. A level that is not reached, or more bits than an address has, is nothing.

**Messages.** To 0xFFFF0000 (64 KiB) or 1 << 60 (1 MiB), if they are open. The number is bits 4–19 of the address with the low 5 of the data joined; one that is not there is nothing. A device without a group sends none. Reading gives all ones.

## Interrupts of POWER8

With `xics`. They are on if the chip opens both ways of them and the number of 0x100 is the same as in the chip. Then the messages begin at the base of the chip, as many as its mask leaves less 8 (2048 at most), and the 8 pins at the base plus 0x100.

Pins: level, with the processor and priority of table 2.

Messages: a table in memory, 0x150: bit 0 valid, 14–48 address, 52–63 how many. Each entry 16 bytes, or 128 with bit 24 of 0x810: bits 0–23 the processor × 4, 24–31 priority, 37–38 generation, 39 P, 47 Q, 48–63 group. If the group is not that of the device, nothing.

| P Q | |
|---|---|
| 0 0 | Priority 0xFF: Q. Another: byte 4 becomes 1 + 2 × generation, and it is sent |
| 1 0 | Q |
| . 1 | Nothing |

One that the processor turns away is remembered, and is sent again, without looking at P and Q, when it can take it. A reset forgets them.

## Interrupts of POWER9 and POWER10

A source of XIVE of 4096, or 2048, with its pages of P and Q in the room of interrupts. 0x810: bit 11 pages of 64 KiB, or of 4; 12 the end of interrupt with a store; 9 P and Q are looked at by the chip, not here; 10 the other way of telling. The 8 pins at 0x100 are of level, the others are not.

- Without bit 10: 8 bytes are written in the address of 0x300: 0x308 (its low 32 bits) joined with the number, and bit 1 if P and Q were looked at here.
- With it: 0x300 without bit 1 is the base of the pages of the chip, of 64 KiB with bit 1 or of 4. Zeros are written in the page of number × 2 + 1, at 0x800 more if P and Q were looked at here.

## The chip, POWER8

| | |
|---|---|
| 0x2012000 + 0x400 × N, 0x46 | 0x1A base and 0x1B mask of the interrupts (0–18), 0x1F number of pins (0–7), 0x40 and 0x41 the rooms, 0x43 and 0x44 their masks, 0x42 the registers, 0x45 opens: 0 and 1 the rooms, 2 the registers, 3 and 4 the interrupts |
| 0x9012000 + 0x400 × N, 0x15 | 0x0B, kept |
| 0x9013C00 + 0x40 × N, 5 | 0 which register of the bridge, 2 its value; 1, what is written is taken away |

Addresses 14 bits up. From the beginning, with C the chip: rooms at 0x3D00000000000 + 0x4000000000 × C + 0x1000000000 × N of 64 GiB, and 0x3FF8000000000 + 0x200000000 × C + 0x80000000 × N of 2 GiB; registers at 0x3FFFE40000000 + 0x400000 × C + 0x100000 × N. All closed.

Tree: `pbcq@REG`, `ibm,power8-pbcq`, `reg` the three places with their sizes, `ibm,phb-index`, `ibm,chip-id`.

## The chip, POWER9 and POWER10

G is the group and K the bridge in it.

| | POWER9 | POWER10 |
|---|---|---|
| Of the group | 0x4010C00 + 0x400 × G | 0x3011800 − 0x1000000 × G |
| Of the group, for PCI | 0xD010800 + 0x1000000 × G | 0x8010800 + 0x1000000 × G |
| Of the unit | 0xD000000 + 0x1000000 × G | 0x8000000 + 0x1000000 × G |

In the first two, at 0x40 × (K + 1) is what each bridge has, and in the second at 0x100 + 0x40 × K a way to its registers. In the unit, register 9 says how the lanes are shared: 2 in bits 10–11 for group 2 of POWER9, and in bits 0–1 for both of POWER10.

Of each bridge, in the first: 0 errors (0–27), 1 "and", 2 "or", 3 mask, 4 "and", 5 "or", 6 and 7 kept, 8 is 0; 0x0D (0–7); 0x0E and 0x10 the rooms, 0x0F and 0x11 their masks (0–39), 0x12 the registers (0–41), 0x13 the interrupts (0–27, 4096 × 64 KiB), 0x14 opens: 0, 1 the rooms, 2 registers, 3 interrupts; 0x15 (0–27), 0x16 (3–5), 0x17 (0–7). Addresses 8 bits up. In the second: 0 to 8 the same with bits 0–5; 0x0A bit 0; 0x0D and 0x0E kept.

The way to the registers: 0 which one, bits 51–63, bit 0 valid, 1 of 4 bytes, 2 goes to the next; 1 its value, all ones if it is not valid; 8 to 0x10 are 0xC00 to 0xC40, 0x17 to 0x1B are 0xF88 to 0xFA8.

Tree: `pbcq@REG`, `ibm,power9-pbcq` or `ibm,power10-pbcq`, `reg` both places (0x100 and 0x200), `ibm,pec-index`, cells 1 and 0; inside, for each bridge that there is, `stack@K`, `ibm,power9-phb-stack` or `ibm,power10-phb-stack`, `reg` K, `ibm,phb-index`.
