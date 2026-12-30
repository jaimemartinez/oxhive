# What the stream does not tell of itself

[stream.md](stream.md) has the frame and the common kinds, and the text at the end of each stream has the fields of nearly everything. Here is what that text only gives as one piece, with its size: VirtIO, the requests of a disk that are not over, and some registers. Read, not yet proved. Numbers with the highest byte first, if it is not said.

## PCI

The state of a PCI card: `int32 le` its version (2), its configuration (256 bytes, or 4,096 if it is of PCI Express: the text says which), and the four lines of interrupt that it holds up (4 each, 0 or 1). The bit of the status that says that a line is up is sent as 0. In the configuration, a byte that is not the same as here ends the move, but in what the guest may write.

- `msix state`: the table (16 for each message), and one bit for each message that waits, in as many bytes as are needed. After it is read, each message is looked at again: one that waited and is no longer masked is sent.
- `shpc`: its registers, as they are.

## VirtIO

One piece of kind `virtio`, in this order. What is in it is not told by the text at the end.

1. **The bus.** PCI: the state of the card as above; then, if it has MSI-X, table and waiting bits, and the message of the configuration (2; `ffff`, none). MMIO: which features of the device and of the guest are being looked at, and how much its page is shifted (4 each). s390x: the state of its subchannel, the three places of its indicators, the message of the configuration (2), its routes, the class of its interrupts (1) and its revision (4); the data gives its size, and [the page of s390x](s390x-machine.md) the rest.
2. The status (1), the interrupts that wait (1), the queue chosen (2), the low 32 bits of what the guest accepted (4), and the configuration: length (4) and bytes.
3. How many queues have a size (4), only up to the first that has none; and for each one: its size (4), its alignment (4, **only with MMIO**), where its descriptors are (8), the last one that was taken (2), and, with MSI-X or on s390x, its message (2).
4. What is of the kind of device: below.
5. Parts, under the name `virtio`:

| Part | When | What |
|---|---|---|
| `virtio/device_endian` | The order of its bytes is not the usual one; for version 1, not the lowest first | 1: 1 lowest first, 2 highest first |
| `virtio/64bit_features` | The device offers some above bit 31 | What the guest accepted (8) |
| `virtio/virtqueues` | It offers version 1 | **For the 1,024 queues**, there or not: available and used (8 each) |
| `virtio/ringsize` | A queue does not have its usual size | For the 1,024: the usual size (4) |
| `virtio/broken` | It is | 1 |
| `virtio/extra_state` | On PCI, unless the machine is so old that it is not sent; on MMIO of version 1 | Under `virtio_pci`, if it has version 1, the part `virtio_pci/modern_state`: which features of each side are looked at (4 each), those of the guest (4, 4), and for the 1,024: size (2), a 0, whether it is on (1), and the three places, each one the low half and the high one (4, 4). Under `virtio_mmio`, `virtio_mmio/state`: those of the guest, and the same for the 1,024 without that 0 |
| `virtio/started` | It is | 1 |
| `virtio/packed_virtqueues` | It offers the packed ring | For the 1,024: the last one taken (2) and its turn (1), the last one given back (2) and its turn (1), how many are out (4) |
| `virtio/disabled` | It is | 1 |

**The queues that the device does not have** are written as zeros, but for the two turns of the packed ring, which are 1. When they are read they say nothing and are left out, whatever comes in them: a guest can choose one of them and write in it. Only one that has a size in point 3 and that the device does not have ends the move.

**A request that is not over** goes as it was in the memory of the program that wrote it, in the order of the bytes of **its** computer, and always whole: which one (4), how many pieces of out (4) and of in (4), 4 bytes of nothing; 1,024 places of in and 1,024 of out (8 each); 1,024 pairs of in and 1,024 of out (8 of nothing, and the length, 8): 49,168 bytes. If the packed ring is offered, before it go how many descriptors it took (4). Two computers with another order of bytes do not understand each other in this.

### Each kind

| | What it adds |
|---|---|
| Disk | For each request to be done again: `01`, its queue (4, only with more than one) and the request; at the end `00` |
| Network, version 11 | The address (6); whether something of the first queue waits (4); joined buffers (4); status (2); all of them, all the groups (1 each); how many addresses (4) and the addresses (6 each; more than fit are jumped over); the VLANs, a bit for each of the 4,096, **as words of 32 bits of the computer that wrote** (512); header of offload (4); groups and single ones that did not fit, all the single ones, no groups, no single ones, no broadcast (1 each); UFO (1). With more than one pair: how many there can be (2, and it has to be the same) and how many are used (2). Then for each pair in use but the first, whether something waits (4). If it offers the order of offload, which ones (8). Part `virtio-net-device/rss`, if it is on: on, by queue, with sum (1 each), kinds (4), how many entries (2), queue of the rest (2), the key (40), and the entries (2 each) |
| Console | Columns, rows (2 each) and most ports (4), that nobody reads; the ports taken, a bit each in words of 32; how many are there (4), and for each one: number (4), open in the guest, open here (1 each), and whether one of its buffers is half used (4); if so, which piece (4), how much of it (8) and the request |
| SCSI | Nothing here: its requests go in each disk |
| Memory balloon | What is asked for and what there is (4 each). Parts `virtio-balloon-device/free-page-report`: number and state (4 each); `virtio-balloon-device/page-poison`: the value (4) |
| Memory by blocks | The place, the size of all, that of a block, and the node, which have to be the same (8, 8, 8, 4); the size that can be used (8), the one that there is (8), the one asked for (8), and a bitmap of the blocks. In new machines what has to be the same, the size there is and the bitmap go **before the memory**, in a section `virtio-mem-device-early`, and not here |
| IOMMU | Version 2. A `gtree` by the number of the domain: number (4), its `gtree` of ranges (its key is a range), its `qlist` of devices (4 each), and whether it lets pass (1); then whether all of it lets pass (1) |
| Random numbers, input, 9p, vsock | Nothing |
| Sound, crypto, vDPA, and those of vhost-user but disk, network and files | They cannot be moved |

Screen: after the piece, `virtio-gpu`: each image that has its own memory: number, width, height, format, how many pieces of the guest it has (4 each), for each one its place (8) and length (4), and its pixels; at the end a 0 (4). Then the outputs: how many are on (4), how many there can be (4, the same), and for each one the image, width, height, x, y, the image of the pointer, its hot point and its place (4 each), and, if it is sent, the format, 4 of nothing, width, height, how long a line is and where it begins (4 each). Part `virtio-gpu/blob`: number, size and pieces of those that are in the memory of the guest, and a 0.

What another program keeps (files and network by vhost-user): pieces, each one with its length (4), and one of length 0 at the end. It is only sent if that program says that it can be moved inside.

## Requests of SCSI

`scsi-requests`, in each disk: for each one 1 if it is to be done again, or 2; its order (16), its tag and its LUN (4 each); what the card adds; what the disk adds; at the end `00`.

- The card: VirtIO, its queue without counting the first two (4) and the request as above. The others, in their page.
- The disk, for reading and writing: the first sector (8), how many (4), how long its buffer is (4); if it is not 0: what is written, whole; or, of what is read and is not to be done again, how much there is (4) and what. A disk with `migrate-emulated-scsi-request` does it with all the orders.
- A device that passes orders through: the length of its buffer (4) and, if it is of writing, what is written.

Once here they are not given as done: they are put again.

## Old way

These have no fields, only their bytes.

| Section | |
|---|---|
| `slirp`, version 4 | The connections of the network of the user, written by libslirp (BSD): its own source says how |
| `todclock`, version 1 (s390x) | `01`, the highest byte (1) and the rest (8) of the clock; or `00` if it could not be read |
| `s390-skeys`, version 1 | For each piece of memory: where it begins with bit 1 up (8), how many pages (8), a byte for each one; at the end 1 (8), or 4 if it failed |
| `s390-storage_attributes`, version 0 | At the start 1 (8). Then pieces: where, with bit 1 up (8), how many (8), a byte for each one; with the last ones 8 (8), and always 1 (8) |
| `spapr/htab`, version 1 | At the start, how big the table is, as a power of 2 (4), or all ones if there is none. In each piece a 0 (4), or all ones; and groups: the first entry (4), how many are good and how many not (2 each), and the good ones (16 each); one of all zeros at the end |
| `dirty-bitmap` | Flags (1): 1 the end, 2 zeros, 4 it says which bitmap, 8 it says which disk, 16 it begins, 32 it is over, 64 it is data. The names (text). When it begins: how much each bit is (8) and 1: bit 0 it was on, bit 1 it is kept, bit 2 it is loaded by itself. Data: first sector (8), how many (4), and if they are not zeros, length (8) and bytes |

## Processors

Those that keep a register in another shape send it as the manual of the architecture has it, whole:

| | |
|---|---|
| Alpha `fpcr`, HPPA `psw` | 8 |
| ARM `cpsr` | 4: CPSR; PSTATE if it runs in 64 bits, which is known by its bit 4; in M, XPSR without the number of the exception |
| ARM `fpscr`, `fpcr`, `fpsr` | 4, 8, 8. The first one is 0 when the others are sent, and they are when FPSCR cannot hold all |
| ARM `powered_off` | 1 |
| AVR `sreg`, `eind` and the like | 1: the byte of the register |
| MicroBlaze `msr`, OpenRISC `sr` | 4 |
| SPARC `psr`, and the window | 4, 4 |
| SPARC `fsr` | 4, or 8 in the one of 64 bits |
| SPARC `xcc` | 4: the four conditions of 64 bits, in bits 20 to 23 |
| MIPS `fpr` | 16: the whole vector, first the low half |
| MIPS `tlb_entry` | VPN (4 or 8), mask (4), ASID (2), MMID (4), bits (2), and the two pages (8 each). Bits: 15 EHINV, 14 RI1, 13 RI0, 12 XI1, 11 XI0, 10 G, 7–9 C0, 4–6 C1, 3 V0, 2 V1, 1 D0, 0 D1. Of C0 and C1 three bits are sent; ours reads the three |
| HPPA `tlb entry` | First, last and physical page (8 each), and 8 of bits: 0 it is good, 1–31 its number of access, 51 U, 52–53 and 54–55 the two levels, 56–58 the kind, 59 B, 60 D, 61 T; 0 if it is not good |
| PowerPC `fpr`, `vsr` | 8, 8: the high half and the low one of each of the first 32 |
| PowerPC `avr` | 16: the first half as it is in the memory of who wrote it, and the second |
| PowerPC `cpu/altivec/vscr` | 4 |
| PowerPC `slbe` | ESID and VSID (8 each) |

## Rules of ours

- The lengths, the counts and the numbers of queue, image, domain or port that come here are of a stranger: [LIMITS.md](LIMITS.md). A request: no more than 1,024 pieces of each side, and each one inside of the memory of the guest. How many queues: no more than the device has. What a disk read: no more than its buffer.
- A queue whose places do not fit in the memory ends the move, with its name.
- When ours writes, the bytes of nothing are zeros: no address of our own memory goes in them.
