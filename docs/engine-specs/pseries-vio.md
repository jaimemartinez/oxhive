# `pseries`: the virtual bus and what hangs from it

Behaviour only, in our own words. The bus of paravirtual devices of the machine `pseries` (`spapr-vio-bridge`), its tables of translation, the terminal, the network card, the SCSI adapter, the TPM, the NVRAM and the random numbers. What the tests touch before any instruction, and how the firmware is called from qtest, is in [ppc64-first.md](ppc64-first.md). Only read, not seen running.

Public documents: "Linux on Power Architecture Reference" (LoPAR), chapters of virtual input and output, of the calls and of RTAS; SRP (T10, revision 16a). LoPAR wins where this page says nothing.

Everything is big-endian. A call has its number in R3 and its arguments from R4; it answers in R3, and its results from R4. "Argument 1" is R4. An argument that is wrong is always answered to the guest; none ends the program.

| Answer | | Answer | |
|---|---|---|---|
| 0 | well | -7 | not found |
| 1 | busy | -12 | dropped |
| -1 | of the hardware | -16 | no resource |
| -4 | a wrong argument | | |

RTAS answers 0 well, -1 hardware, -3 a wrong argument.

## The bus

Each device has a number of unit, property `reg` (32 bits). If it is not given, the next free one from 0x71000000. Two with the same: `T1 and T2 devices conflict at address 0xN`, by their types. A device without `id` takes `NAME@UNIT` (hexadecimal without zeros in front) as its own, and that is also its place in the bus and in the tree.

**What the machine makes, in this order:** a terminal for each `-serial`, the NVRAM (always), after the PCI bridge a card for each network of model `spapr-vlan` or `ibmveth` (what a card without model is), and an adapter `spapr-vscsi` for each bus number of `-drive if=scsi`.

**Its interrupt** is an edge, 0x1100 plus 8 bits taken from the unit:

| Unit | The 8 bits |
|---|---|
| 0x71000000 or more | the 8 lowest |
| 0x30000000 or more | 0xf0 with bits 12 to 15 |
| the others | bits 12 to 19 |

If it is taken, the device cannot be made. The versions up to 3.0 take the first free one instead.

| Call | | |
|---|---|---|
| 0x104 | unit, mode | Whether the device interrupts: only bit 0, and only in devices that have a queue or are the card. Another bit: -4 |
| 0x0fc | unit, address, length | Registers the queue. Length of 4 KiB to 256 MiB and a multiple of 16, address a multiple of 4096: otherwise -4. A device without a queue -7. With one already, -16 |
| 0x100 | unit | Lets it go: well also when there was none |
| 0x108 | unit, two words of 64 bits | A message to the device. In one without a queue, -1 |
| 0x2b0 | unit | Nothing, well |

A unit that is not there is -4 in all of them.

**A message to the guest**, 16 bytes: if the first byte of the next place in the queue is not 0, the queue is full and the message is lost. Otherwise bytes 8 to 15 are written, then, after a barrier, 0 to 7; the place goes on by 16 and round; and it interrupts if the mode has bit 0. All bytes that this page does not name are 0.

**RTAS** `ibm,set-tce-bypass` (unit, 0 or 1): the device goes to memory without its table. A device without a table is a wrong argument. `quiesce` (no arguments): empties all the tables of this bus and lets go all the queues. A reset does the same with each device, puts its mode at 0 and takes the bypass off.

**In the tree:** `/vdevice`, with `device_type` "vdevice", `compatible` "IBM,vdevice", `#address-cells` 1, `#size-cells` 0, `#interrupt-cells` 2, `interrupt-controller`. Below, by order of unit, `NAME@UNIT` with `reg`, `device_type`, `compatible`, `interrupts` (number, and 0 for an edge), and if it has a table `ibm,#dma-address-cells` 2, `ibm,#dma-size-cells` 2, `ibm,my-dma-window` (number of table, address in 64 bits, size in 64 bits).

| Type | Name | `device_type` | `compatible` | Table | Besides |
|---|---|---|---|---|---|
| `spapr-vty` | vty | serial | hvterm1 | no | |
| `spapr-nvram` | nvram | nvram | qemu,spapr-nvram | no | `#bytes`, the size |
| `spapr-vlan` | l-lan | network | IBM,l-lan | 256 MiB | below |
| `spapr-vscsi` | v-scsi | vscsi | IBM,v-scsi | 256 MiB | `#address-cells` 2, `#size-cells` 0 |
| `tpm-spapr` | vtpm | IBM,vtpm | IBM,vtpm or, with TPM 2.0, IBM,vtpm20 | 256 MiB | |

**To move the machine:** unit and interrupt must be the same; mode, and address, length and place of the queue.

## Tables of translation (TCE)

Each has a number of 32 bits (in this bus, the unit), a size of page, a place in the bus where it begins and one entry of 8 bytes for each page. An entry is the address with its low bits free: bit 0 lets read, bit 1 lets write; with none, a fault. Out of the table, a fault. Here the pages are of 4 KiB and all start empty; those of PCI may be others.

| Call | Arguments | |
|---|---|---|
| 0x20 | table, place, entry | writes one |
| 0x1c | table, place | reads one, to R4 |
| 0x13c | table, place, address of a list, how many | writes up to 512 from a list in memory; the list is a multiple of 4096 |
| 0x138 | table, place, entry, how many | the same in all of them; no more than the table has |

The place is rounded down to a page. A table that is not there, a number with something over bit 31, too many, or a place out of the table: -4. Those before the wrong one stay written. None at all in the last two is also -4. Each change is told to whoever keeps translations (vhost, VFIO). A reset empties the table; it does not change its shape.

**To move:** number (the same), how many entries, bypass, the entries; and, if they are not 0 and 12, where it begins and the size of page.

## The terminal, `spapr-vty`

Needs `chardev`: `chardev property not set`. It keeps 16 bytes of what comes in, and asks for no more than fit.

- 0x58 (unit, length, two words): sends the first bytes of the 16. A length over 16 is -4.
- 0x54 (unit): answers the length in R4 and up to 16 bytes in R5 and R6, the rest 0. A byte 0 that follows a carriage return is left for the next time, as first: Linux drops it otherwise.

Unit 0, when no device has it, is the terminal of the lowest unit; the kernel speaks to it before it knows the tree. A unit that is no terminal is -4.

It interrupts, always, when something comes in while it was empty. Its console is the first one, and `stdout-path` names it if there is no screen.

## The network card, `spapr-vlan`

Properties of every card, `bootindex` and `use-rx-buffer-pools` (yes).

**In the tree** `local-mac-address`: 6 bytes if the two low bits of the first one are 10, otherwise 8 with two zeros in front, because Linux before 3.10 reads it so. `ibm,mac-address-filters` 0.

A descriptor is 64 bits: bit 63 valid, 62 the turn, 57 no sum of control, 56 sum well, 32 to 55 the length, 0 to 31 the address, through the table.

| Call | Arguments | |
|---|---|---|
| 0x114 | unit, page of buffers, queue (descriptor), page of filters | Opens it. Open already: -16. Both pages multiples of 4096, the queue valid with address and length multiples of 16 and not empty, and all three must be reachable to read and to write: otherwise -4. |
| 0x118 | unit | Closes it, and it is as after a reset. Closed: -16 |
| 0x11c | unit, descriptor | Gives a buffer. Address and length multiples of 4, 16 bytes or more, reachable: otherwise -4. Closed: -16. No room: -16 |
| 0x120 | unit, 6 descriptors, token | Sends one frame made of the descriptors up to the first that is not valid. Closed: -12. A token that is not 0: -1. Nothing to send: well. Over 65,536 bytes: -16. One that cannot be read: its error, and nothing goes out |
| 0x130 | unit, … | Filters of groups: well, does nothing |
| 0x14c | unit, address | Changes the address, in the 48 low bits. A reset gives back the first |

A unit that is not a card is -4 in all of them.

**On opening:** the page of buffers takes the descriptor of the queue with its turn at 0 (byte 0), that of the filters (byte 8) and zeros in the rest; the queue is filled with zeros. The last 8 bytes of the page count the frames that were lost.

**A frame that comes in** needs a buffer with 8 bytes more than its length. It is written from byte 8 of the buffer: the first 8 are a number of the guest. Then, in the next place of the queue, 16 bytes: from 8, that number; from 4, the length (32 bits); from 2, 8 (16 bits), where it begins; and last, byte 0, 0x40 with bit 7 the opposite of the turn that is in the page. The place goes on by 16; at the end of the queue it is 0 again and the turn in the page changes. It interrupts if the mode has bit 0. With no buffer that serves, one more in the count, and the frame waits. Closed, it is not taken.

**The buffers:** with groups, five sizes with 4,096 buffers each. The one that is given goes to the group of its length, or to one that is empty; a frame takes the last one given of the smallest that serves. Without them they are kept in the page itself, from byte 16, 509 of them, and taken in a round from the one after the last. What waits outside is taken 500 microseconds after the last buffer was given, so that several go together.

**To move:** that of the bus; open, address of the page, the two places in it, how many buffers, place in the queue; and the five groups (length, how many, 4,096 descriptors), if they are used.

## The SCSI adapter, `spapr-vscsi`

The disks go in its bus, which nobody plugs while it runs: channels 0 to 7, units 0 to 63, LUN 0 to 31. Up to 24 orders at once.

A message of the queue: 0 valid, 1 format, 3 state, 4 time (2), 6 length (2), 8 address (8).

- Valid 0xc0, format 1: answers 0xc0 with 2. Format 2 is taken without answer. 0xff, nothing.
- Valid 0x80, format 1 (SRP) or 2 (management): reads that length, 256 at most, from the address. More, or one that cannot be read, or no order free: no answer.
- Anything else, nothing. The call always answers well.

**An answer** is written over the same address, then goes a message with 0x80, the same format, its length, state 0 (0x10 if it could not be written) and, in the address, the tag of what was asked.

**SRP**, as in its document:

- *Login*: the answer grants 22 orders, 256 bytes for both sizes and formats 6 (straight and by list).
- *Order*: the unit is, by the two high bits: 0 and the whole high byte 0, LUN in bits 48 to 55; 0 with something there, channel in 56 to 61, unit in 48 to 55, and the next 16 bits say the LUN; 1, LUN in 48 to 61; 2, unit in 56 to 61, channel 53 to 55, LUN 48 to 52; 3, none.
  - `REPORT LUNS` to LUN 0 or to the well-known one is answered here: LUN 0 first, always, and then each disk, with 0 or with way 2 of above.
  - To a unit that is not there: `INQUIRY` answers 36 bytes with 0x7f, version 6, format 2, 31, byte 7 0x10, "QEMU    ", "QEMU EMPTY      "; if a page is asked, and in any other order, sense 5/24/00.
  - Data: none, one descriptor (address 8, key 4, length 4) or a list of them with its table; those that come in the message are used first and the table is read for the rest. What does not fit in 256 bytes, or cannot be reached: sense 4/00/00.
  - The answer grants 1 order more, says what was left over or missing and brings the sense if there is any, up to what fits in the 256 bytes.
- *Task*: abort one, the whole set, clear it, reset the LUN. The answer brings 4 bytes, the last one 0 well, 2 no such unit or function, 4 for "clear ACA".
- Others: no answer.

**Management:** type 3, who we are: "16.a", "qemu", number 0, version 1, system 2, and 2 MiB as the most for the first port. Type 5, what we can do: what came is given back with the flags, the two answers and their data at 0. In both, what was asked over the known length is filled with zeros; the state is 0, or 0xf7 if the memory could not be reached. The others, 0xf1.

**To move:** only that of the bus, and each order that is under way, which starts again.

## The TPM, `tpm-spapr`

Needs `tpmdev`: `'tpmdev' property is required`; and only one: `at most one TPM device is permitted`. Messages of 16 bytes: 0 valid, 1 type, 2 length (2), 4 data (4).

- 0xc0 with 1 or with 2: answers the same.
- 0x80 with 1, version: 0x81, data 1 (TPM 1.2) or 2 (2.0). With 3, size of buffer: 0x83, the length is the smaller of 4096 and what the backend takes. With 4, prepare to stop: 0x84. With another, nothing.
- 0x80 with 2, an order: it is read whole from the address in the data and given to the TPM. While one is under way, the call answers 1, busy. When it ends, the answer goes to the same address and the message is 0x80, 0x82, its length and the same data. If the memory could not be read or written, 0x80, 0xff, length 0, data 3 or 4; an order that could not be read is not given to the TPM.

An order under way when the machine is moved is waited for; its answer goes with the machine and is written on the other side. **To move:** that of the bus, state, length of the answer that waits, the answer, the address.

## The NVRAM, `spapr-nvram`

64 KiB with zeros, or as big as its `drive` (which the machine gives from the first `-drive if=pflash`), between 8 KiB and 1 MiB: `spapr-nvram must be between 8192 and 1048576 bytes in size`. Without a drive and with `-prom-env`, a partition "system" of CHRP with those variables, each ended by a 0, and one 0 more: 2 KiB, or what they need in steps of 16 bytes. After it, one "free" with the rest. If they do not fit in the NVRAM, `NVRAM is too small. Try to pass less data to -prom-env`.

RTAS `nvram-fetch` and `nvram-store` (place, address in memory, length; two results, the state and how many bytes). Out of its size, or an address that is not memory, -3. A drive that cannot be written, -1 with 0.

**To move:** the size and what it has; on the other side it is written to the drive when the machine starts.

## Random numbers, `spapr-rng`

One only: `spapr-rng can not be instantiated twice!`. Properties `rng` (an object) and `use-kvm`. With `use-kvm` the kernel answers; if it cannot, the object does, and without one `Could not initialize in-kernel H_RANDOM call!`. Without either, `spapr-rng needs an RNG backend!`. Call 0x300: 8 bytes in R4; the processor waits for them and the others go on. In the tree, when there is one, `/ibm,platform-facilities` (`device_type` the same name, `#address-cells` 1, `#size-cells` 0) with `ibm,random-v1`, `compatible` "ibm,random".
