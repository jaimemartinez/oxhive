# The bytes of a machine that moves

What goes from one QEMU to another, or to a file, when a machine moves: so that one can come from a running QEMU to our engine, and go back. It is written and read **beside** our own format, not in its place. The orders, the states and the texts are in the page of moving, not here. Read; the tool of below proves it against the program.

**Free to be taken** (MIT, in [TAKE.tsv](TAKE.tsv)): `migration/savevm.c` (the frame, the configuration, the commands), `migration/ram.c` (memory), `migration/qemu-file.c` and `include/migration/vmstate.h`. Here is what is not in them, and what they lean on. Public: `docs/devel/migration/` of QEMU.

All the numbers go with the highest byte first. A text is its length in one byte and its letters.

## The frame

`QEVM`, then 3 in four bytes. After it, one after another, until an end:

| Mark | What follows |
|---|---|
| 07 | The configuration, once and the first |
| 01 | A section that goes on begins: number (4), name (text), instance (4), version (4), and its bytes |
| 02, 03 | More of it, and its last: number, and its bytes |
| 04 | A whole section: as 01 |
| 05 | A part of a section: see below |
| 7e | After each piece of 01 to 04: its number again |
| 08 | A command: which (2), length (2) and its bytes |
| 00 | The end |
| 06 | After the end: the description, its length (4) and a text of JSON. It is not there when the pages come after the machine starts |

**There is no length of a section anywhere**: whoever does not know one cannot jump over it. That is why every section needs its layout, and one that is unknown ends the move.

The configuration: the length (4) and the letters of the name of the machine with its version (`pc-q35-10.0`), and as parts: `configuration/target-page-bits` (4 bytes, if they are not the least of that architecture), `configuration/capabilities` (how many, and the text of each one that both sides must have the same) and `configuration/uuid` (16 bytes, when it was asked to be looked at).

Sections of devices are written in this order: first those of the GIC version 3, its ITS, VirtIO memory, the PCI buses, the IOMMU, and then the rest in the order in which they were made. The name of one that hangs from a bus is the place of the device in it, `/` and its own: `0000:00:1f.2/ich9_ahci`. The instance tells apart those with the same name.

## The fields

A section is its fields, one after another, with nothing between them; then its parts. A field inside of another structure is the same, without its version. An element of a list is the same again.

| Kind, as the description says it | Bytes |
|---|---|
| `bool`, `uint8`, `int8` | 1 |
| `uint16`, `uint32`, `uint64` and the signed ones | 2, 4, 8 |
| `... equal` | The same, and it has to be the one that there is here |
| `int32 le` | 4: not less than 0 nor more than the one that there is here |
| `CPU_Double_U` | 8 |
| `timer` | 8: when it ends, in ns of the clock of the machine; all ones if it is stopped |
| `buffer` | As it is |
| `unused_buffer` | Zeros that nobody looks at |
| `bitmap` | Words of 8 bytes, as many as are needed; bit 0 is the lowest of the first one |
| `struct`, `vstruct`, `tmp` | Its fields and its parts |
| `nullptr` | `30`: an element of the list that is not there |
| `qtailq`, `qlist` | For each one, `01` and its fields; at the end `00` |
| `gtree` | How many (4); for each one `01`, its key (8, or its fields) and its value; at the end `00` |
| Others (`virtio`, `pci irq state`, `cpu flags`...) | Of that device alone: [stream-kinds.md](stream-kinds.md) |

A field is there when the version of the section is the one in which it came or later, or when a condition of the device says so. **The condition is not in the bytes**: whoever reads works it out from what came before, or from how the machine was made.

A part (05): name (text), version (4), and its fields and parts. Its name begins as that of what holds it, and it is only sent when it is not in its usual value. One with a name that is not known ends the move. The mark is only a part if after it there is a name that begins so: if not, it belongs to what comes next.

Read with a version newer than ours, or older than the oldest that is known, it ends.

## The text at the end

`configuration`, `page_size` and `devices`: for each section its name, instance, `vmsd_name`, `version`, `fields` and `subsections`. A field has `name`, `type`, `size` (bytes written) and, if it is a structure, `struct` with the same inside. Of a list whose elements are all alike only the first is told, with `array_len`; of others, each one with `index`. A name twice in the same structure gets `[0]`, `[1]`. A list like `qtailq` writes the same names again for each element. Memory and what is written by the old way have no fields: `data`, of kind `buffer`.

Whoever reads the stream reads this and does nothing with it. Ours writes it too: it is how the tools of others understand it.

## Commands, and the way back

`08`: 1 open the way back; 2 are you there (4 bytes); 3 pages may come later; 4 listen for them; 5 run; 6 forget these pages; 7 all this in a packet; 8 the two together; 9 go on with one that was cut; 10 which ones came; 11 the change begins. Those that come back by the same socket are type (2), length (2) and bytes: 1 the end, with 0 if it went well (4); 2 here I am (4); 3 pages from a place, with its length and the name of the memory (8, 4, text), and 4 without the name when it is the same; 5 which ones came; 6 ready to go on; 7 ready for the change.

## Several channels

With `multifd`, each other channel begins with `11223344`, 1 (4 each), the UUID of the machine (16), its number (1), and 39 zeros. Then packets, each one with the same two numbers and its flags (4 each): bit 0, wait here for the others; bits 1–5, how it is compressed (0 not, 1 zlib, 2 zstd, 4 QPL, 8 UADK, 16 QATzip); bit 6, it is of a device. Of memory: pages that fit, how many come, bytes that follow (4 each), number of the packet (8), how many are zeros (4), 28 bytes of zeros, the name in 256 bytes, and the place of each page (8 each), first those that come and then the zeros. Of a device: name in 256 bytes, instance and length (4 each). Up to 512 KiB of pages in a packet.

## How the layouts are had

[`packaging/engine/states.py`](../../packaging/engine/states.py) starts the original, moves each machine to a file, reads the text at the end, and looks for each section in the bytes: that the sum of the sizes gives exactly to its end is the proof that nothing is missing. It does it with every machine stopped, with those of today after some seconds of their firmware, with KVM, and with each device that can be put in a board; and it asks for all that is declared, also what is only sent sometimes. What comes out is data, and no one has to open a file of QEMU for it. What it cannot give: when each part is sent, what a kind of its own has inside, and what the numbers mean. That goes in the page of each device.

## The rule for who writes a device

**The state of each device keeps all that the original's keeps, under names that a table can join to those of the data**: so that changing one into the other is a table, not another device. What ours keeps in another way (one number for two, a time instead of a count) is worked out in both ways, without loss. What the original keeps and ours does not need is kept too, if a guest or a later version could see it; if it is only of how it is made inside, the table says what is written there. The names, the kinds and the sizes are looked at in the data, not in the source.

## What comes in is not believed

All that [LIMITS.md](LIMITS.md) says of a guest, for each byte of the stream, also when it comes from a QEMU:

- Nothing changes in the machine until the whole section is read and looked at. Each device says which values it may have: an index, a length, a count, a state.
- A length is compared with what is left before anything is reserved; a list has a most of elements; structures inside of others have a most of depth; the text at the end, a most of size.
- A section twice, one of a device that is not there, or one that is missing: it ends, with the name, and the machine of here has not started.
- The memory: its name, its length, and that each page is inside and in its place.
- A fuzzer begins with good streams, those of the tool.

## The judge

1. `/migration/analyze-script`, in five architectures.
2. For every layout of the data: read by ours and written again, it gives **the same bytes**.
3. For every machine that both have: what the original writes stopped, ours loads; what ours writes, the original loads.
4. A Debian and a Windows that run, from QEMU to ours and back, with disk, network, screen and TPM: a program that counts and writes with each sum looked at, a download that does not break, the same picture, the same keys of the TPM, the clock without jumps, and how long it was stopped, beside QEMU to QEMU.
5. Broken streams: cut at each byte, with each length changed. Neither ends the engine nor starts the machine.
