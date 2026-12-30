# The machine `s390-ccw-virtio`

Behaviour only, in our own words. Its options, processors and channels by their numbers are in [s390x-first.md](s390x-first.md). Here is what it needs to start a system: the service processor (SCLP) with its events and consoles, the start (IPL), the resets, the clock, the keys of memory and the interrupts that are not of one processor. The orders of channel, PCI, the topology and the watchdog have pages of their own. Only read, not seen running.

Public documents: "z/Architecture Principles of Operation" (SA22-7832); the kernel of Linux, `Documentation/virt/kvm/s390`, and what its drivers of SCLP say of the numbers.

Everything is big-endian. "Bit 0" is here the highest one, as IBM counts.

## Service calls

The instruction (`servc`) carries an order of 32 bits and the address of a block, SCCB. Before anything:

1. in the problem state, a privileged exception;
2. an address that is not of memory, or cannot be read: addressing;
3. in the first 8 KiB, in the 8 KiB of the prefix of this processor, above 2 GiB or not a multiple of 8: specification;
4. a length (first two bytes) under 8: specification.

The block is copied once, with the length that was read then; the answer is written over it whole, and if it cannot be, protection. The third byte of the order (`0xffff00ff` is what counts) is not looked at. An order that is not there answers 0x01f0. A block that goes over the end of its page answers 0x0100, but for the two of information if the processor has the long ones (feature `els`).

After each one comes the external interrupt of service: its parameter is the address, with the last bit at 1 if an event is waiting that the guest wants; with nothing in it, it does not come. Several that wait become one, with the parameters joined by "or".

**The block:** 0-1 length, 2 function, 3-5 control (bit 0 of byte 5: the length may be changed), 6-7 answer, 8 and on the data.

| Order | What | Answer when it is well |
|---|---|---|
| 0x00020001, 0x00120001 | Information of the machine | 0x0010 |
| 0x00010001 | Processors | 0x0010 |
| 0x001a0001, 0x001b0001 | Put or take away an adapter. Byte 8 is its type: only 2, PCI, if the processor has `zpci`; otherwise 0x06f0. Under 16 bytes, 0x0300 | that of PCI |
| 0x00770005, 0x00760005, 0x00780005 | Events: read, write, mask | below |

**Information**: it needs 144 bytes and 16 for each processor that there may be (`maxcpus`). With less, 0x0300, and if the length may be changed and there is `els`, it is written there.

| Byte | |
|---|---|
| 8 | Pieces of memory, 2 bytes; if they are 0x10000 or more, 0 here and 8 bytes in 104 |
| 10 | Size of a piece in MiB if it is 128 or less; otherwise 0 here and 4 bytes in 100 |
| 15 | 4 if the processor has the topology, otherwise 0 |
| 16, 18 | How many processors there are now, and where their list begins: 144 with `els`, otherwise 128 |
| 24 | `loadparm`, 8 letters in EBCDIC |
| 48 | What it can do, 8 bytes: 0x0800000040000000 |
| 76, 99, 124 | Of the model of the processor: the generations it can pretend to be (lowest and own), the power of the highest address, the instructions of the host |
| 80 (19), 116 (4), 134 (1, with `els`) | The features of the model that are told here |
| 120 | The greatest number of processor |

Each processor: number (1 byte), 1 empty, its features (6), 6 empty, type 0, 1 empty. Memory that can be plugged is not told here.

A piece is 1 MiB. In the versions up to 4.2 it is the first power of two with which there are no more than 1,020, and memory is rounded down to it: `Ram size NMB was fixed up to MMB to match machine restrictions. Consider updating the guest definition.`

**Processors**: 24 bytes and 16 for each one. 8 how many, 10 where (24), 12 in reserve 0, 14 where those in reserve would be: after the others. From 24, the same list.

### Events

A mask has a bit for each type, bit T - 1 for type T. A device in this bus says which it gives and which it takes.

| Type | What | From, to the guest |
|---|---|---|
| 0x01 | An order of the operator | `sclplmconsole` gives it |
| 0x02 | A message | `sclplmconsole` takes it |
| 0x04 | The processors have changed | given when one is plugged |
| 0x09 | A message with priority | `sclplmconsole`, both |
| 0x1a | Letters of a terminal | `sclpconsole`, both |
| 0x1d | Turn off | given by `system_powerdown` |

- **Mask** (0x00780005): 10-11 the size of a mask, 1 to 1,021 bytes, or 0x74f0 (exactly 4 with `allow_all_mask_sizes=off`, which is so up to version 2.11). From 12, four masks: what the guest takes, what it gives, and, written by us, what we take and what we give. Only the first 64 bits count, the rest reads 0. Without room for the four, 0x0300. Well: 0x0020.
- **Read** (0x00770005): the length has to be 4,096, or 0x0300. Function 0 gives all that the guest takes; 1, only the types of a mask in 8, of the size of the last one; if the guest takes nothing, or asks for what it does not take, 0x70f0; another function, 0x40f0. Events go one after another from 8; with none, 0x60f0; with some, 0x0020. If the length may be changed, that bit goes off and the length becomes what was used.
- **Write** (0x00760005): function 0, or 0x40f0. The lengths of the events have to fill the block: 0x73f0 or 0x72f0 otherwise. Each one goes to the device that takes its type; with none, 0x40f0. After one that fails the rest are not done, and lose the mark of accepted.
- An event has 2 bytes of length, with these 6; type; marks (0x80, accepted); 2 empty.
- *Turn off*: 9 bytes, the last three 0. *Processors*: 8, the last one 1.

An event that does not fit in what is left of the block stays waiting. **What is left is worked out with a sign, and an event writes nothing if not even its beginning fits.**

### The two consoles

There can be one of each. A second: `Multiple VT220 operator consoles are not supported`, `Multiple line-mode operator consoles are not supported`, and then `SCLP event initialization failed.`

**`sclpconsole`** (first `-serial`). To the guest: a byte 0 and then what was typed, up to 4,080 letters kept; what does not fit is given in the next one. From the guest: the letters as they are.

**`sclplmconsole`** (second), by lines and in EBCDIC. Properties `echo` (on: what is typed comes back at once) and `write_errors`. A line ends with a return or a new line, and until it is read no more is taken. It holds 4,066 letters; the rest are dropped.

- *To the guest*, after the 6 bytes: five lengths, one inside the other. 16 + n in all: (length 2, 0x1310), (length 2, 0x1212), (length 2, 0x1320), (length 1, 0x31), (length 1, 0x30), then n letters. Each length counts itself and what is inside, but those with 0x1310 to 0x31, that do not count the letters: 16, 12, 8, 4; the last one, 2 + n.
- *From the guest*, after the 6 bytes: a header of 12 whose first two bytes are its length with all that follows, and then objects with length and type (2 bytes each). Type 4 is text: 6 bytes that are not looked at, and the letters. A new line is written before each text, and not after. Lengths that do not agree, 0x72f0 without writing anything.

## Start

The type `s390-ipl` has `kernel`, `initrd`, `cmdline`, `firmware` and `enforce_bios`.

**Firmware**, `s390-ccw.img` or `-bios`, always, also with `-kernel`: an ELF of 64 bits linked at 0 that goes to (the lesser of memory and 2 GiB, less 3 MiB) without its low 16 bits. If it is not an ELF, up to 4 KiB of it at 0x9000. Faults: `not enough RAM to load the BIOS file` (under 3 MiB), `could not find stage1 bootloader`, `could not load bootloader 'F'`.

**`-kernel`**: an ELF by its addresses, or a file at 0. If at 0x10008 there is `S390EP`, or the ELF begins at 0x10000 or 0x800, it is Linux and begins at 0x10000; otherwise a file begins where the low 31 bits at 4 say. For Linux: the command line at 0x10480, at most what the 8 bytes at 0x10430 say, or 896 if they are 0, with its final 0 (`kernel command line exceeds maximum size: N > M`); `-initrd` at 8 MiB, or at the first MiB with 1 MiB free after the kernel, with its address and size at 0x10408 and 0x10410. Faults: `could not load kernel 'F'`, `could not load initrd 'F'`.

Processor 0 begins, in 64 bits, at the kernel if there is one and no block of start was given; otherwise at the firmware. The others are stopped.

### The block of start

4,096 bytes that say from where:

| Byte | |
|---|---|
| 0, 8 | Length in all, and from 8 on (4 bytes) |
| 12 | 0x02 a channel, 0x00 a disk of FCP, 0x05 a protected machine, 0xff a disk behind `virtio-scsi`, which is ours |
| 13 | Bit 0: `loadparm` is valid |
| 16 | `loadparm`, 8 letters in EBCDIC |
| 109, 110 | Set of channels and number of the device |
| 24, 28, 30 | For 0xff: LUN (4), target, channel |

We make one, of 200 bytes, for the device with the lowest `bootindex`: a device of virtio by channel, a real one (`vfio-ccw`), or a disk behind a `virtio-scsi-ccw`. Its `loadparm` is that of the disk, that of the device, or that of the machine, the first one that is not empty.

With more than one, up to eight in all (`Excess boot devices defined! N boot devices found, but only the first 8 will be considered.`), the blocks of the second and on are written together in memory, to end where the page of the firmware's beginning starts.

In the 28 bytes from 0xcc of the prefix of the processor that begins the firmware finds: 0 marks (0x80 show the menu, 0x40 the disk decides), 12 how long the menu waits (4, in thousandths), 18 how many blocks more there are (2), 20 where (8). The menu is of `-boot menu=on,splash-time=`; without `menu`, a device by channel leaves it to the disk. Warnings: `boot menu requires a bootindex to be specified for the IPL device`, `boot menu is not supported for this device type`, `splash-time is too large, forcing it to max value`.

### Diagnose 0x308

Privileged. The order in a register, the address of a block in the first of a pair, and the answer in the second. An order over 0xffff or that is not here: specification. The block, in a page and in an even pair, or specification; all of it has to be memory, or addressing.

| Order | |
|---|---|
| 0 | Reset with everything cleared in the processors, and load: this processor goes on from the PSW that is at 0 |
| 1 | The same, but the others only have a normal reset, and this one an initial one |
| 3 | Reset as from outside, and start again from the block that was given |
| 5 | Give the block. It has to have at least 200 bytes for a channel and 384 for FCP; one of ours (0xff) is made again, from the number at 110, which is taken as the place in the order of start. Its `loadparm` becomes that of the machine. Answers 1, or 0x402 |
| 6 | Take it: as many bytes as it says. 1, or 0x102 if there is none |
| 8, 9, 10 | The same for a protected machine, and begin it; only if the processor has `unpack` |

## Reset

From outside, or with order 3: channels, events, interrupts, watchdog, PCI and the bus of cryptography first; then the other devices, with the processors cleared; then only processor 0 begins. A reset from outside forgets the block of start; order 3 keeps it. Orders 0, 1 and 10 only touch that first group and the processors; they do not send `RESET` nor obey `-no-reboot`.

`inject-nmi` is a restart interrupt for that processor, and wakes it.

## Diagnose 0x500

The order in register 1, the answer in 2. 0: old, 0 if register 2 is an address of memory. **3**: tell a device of virtio that there is something in a queue: 2 the subchannel, 3 the queue in its low 16 bits (with the feature for it, the place in the next 16). It has to exist, or -22. **4**: the last address that memory may have, plugged one included. Another: specification.

Memory that is plugged (`virtio-mem`, by channel or PCI) begins at the end of the first, rounded up to 1 GiB. Its pages have to be of the same size as those of the first: `Memory device uses a bigger page size than initial memory`. KVM is told the limit when the machine is made: `host supports a maximum of N GB`.

## Clock

104 bits; it counts microseconds in bit 51 from 1 January 1900, and begins at the time of `-rtc`. Translated, it goes with the clock of the machine; writing it changes when each processor's comparator is due. With KVM it is the kernel's, and it is kept when the machine stops and put back when it goes on. In a move: a byte 1, the high byte, and the low 8.

## Keys of memory

A byte for each page of 4 KiB: access (4 bits), protection against reading, referenced, changed, and one empty. The first instruction that uses them makes the list, for all memory that there may be; until then there is none.

- `info skeys ADDRESS`: `  key: 0xK`. Errors: `Error: This guest is not using storage keys`, `Error: The given address is not valid`.
- `dump-skeys FILE`: a line for each page, `page=PPP: key(N) => ACC=A, FP=F, REF=R, ch=C, reserved=0`, with the page in hexadecimal and each of the last ones with the value of its bit (8, 4, 2, 1), not 1. Without keys: `This guest is not using storage keys - nothing to dump`.
- In a move, for each piece of memory: 8 bytes with its address and 2 in the low bits, 8 with how many pages, and the keys. At the end 8 bytes with 1, or 4 if they could not be read.

**Marks of use** (CMMA), only with KVM: which pages the guest does not need. `migration-enabled` on. `info cmma ADDRESS [COUNT]` and `migrationmode MODE` show and change them. Translated there are none, and it says `  CMMA attributes, pages N+0 (0xOFFSET):`.

## Interrupts that are of nobody

Type `qemu-s390-flic` translated, `kvm-s390-flic` with KVM ([s390x-kvm-interrupts.md](s390x-kvm-interrupts.md)). They wait for the first processor that lets them in: that of service, one of channel for each of its eight classes, and the machine check of the channels. From class 0 up; inside one, ours gives them in the order in which they came.

- One of channel has subchannel (which and number), parameter and word. The one of an adapter has the first three at 0 and the word with the class and bit 0.
- With the feature for it (`ais`), a class may be asked to give adapters' interrupts always, or one and no more until asked again; the others are lost.
- Clearing a subchannel takes away its own that wait.
- All of it is in the state of a move; `migrate-all-state=off`, up to 9.0, only the ways of `ais`.

## What the old versions change

Besides what they share with those of other architectures:

| Up to | |
|---|---|
| 9.2 | PCI devices without `relaxed-translation` |
| 9.0 | the interrupts that wait do not move |
| 8.1 | no `drawers` nor `books` |
| 7.1 | PCI devices without `interpret` nor `forwarding-assist`; more than one thread a core is accepted; `qemu` is a 8561 (generation 15) |
| 6.2 | `qemu` is a 3906 (14, 2) |
| 6.1 | `-smp` prefers sockets; without `nnpa`, `vxpdeh2`, `beareh`, `rdp`, `pai` |
| 6.0 | `qemu` is a 2964 (13, 2) |
| 4.2 | memory is rounded |
| 4.0 | `qemu` is a 2827 (12, 2) |
| 3.1 | without the clock of several epochs |
| 3.0 | KVM without pages of 1 MiB |
| 2.12 | without `ppa15` and `bpb` |
| 2.11 | `qemu` is a 2064 (7, 1); masks of events of 4 bytes only |
| 2.9 | without `esop`, `sea_esop2`, `zpci`, `ais` and `aen`; the channels, the marks of use and the interrupts do not move |
