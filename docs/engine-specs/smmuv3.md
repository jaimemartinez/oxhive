# The IOMMU of ARM: SMMUv3

The other three are in [iommus.md](iommus.md), with what is common to all: which cards go through it, and what happens with those of a real device. Here, only what this one chooses where the standard lets it, and what it does not have.

## Public documents

- *Arm System Memory Management Unit Architecture Specification, SMMU version 3* (IHI 0070): registers, tables, orders, events. The names in capitals are those of that document.
- *Arm Architecture Reference Manual* (DDI 0487), chapter of the translation of addresses, for the walk of the tables.
- *IO Remapping Table* (DEN 0049), revision E.b, for what the firmware is told.

## How it is asked for

`-machine virt,iommu=smmuv3` (or `none`, which is what there is by itself). Another word: `Invalid iommu value`, with the hint `Valid values are none, smmuv3.` The board `sbsa-ref` always has it. It is not made with `-device`: it is `arm-smmuv3`, with `stage`, `bus_num` (0; it does nothing) and `primary-bus`, and without the last one
`SMMU is not attached to any PCI bus!`.

| `stage` | What it offers |
|---|---|
| `1`, or nothing | The first translation only. `virt` up to 9.1, and `sbsa-ref` |
| `2` | The second only |
| `nested` | Both, one after the other. `virt` from 9.2 on |

| Board | Where | Interrupts |
|---|---|---|
| `virt` | 0x09050000, 128 KiB | SPI 74 to 77 |
| `sbsa-ref` | 0x60050000, 128 KiB | Its four, in the same order |

The four, in order: events, requests of pages (it never rises), end of an order, global errors. **They are pulses**, of edge.

With `default-bus-bypass-iommu=on` the first bus does not go through it, and with `bypass_iommu=on` that of a `pxb-pcie`. The number of a stream is that of the card on its bus: bus × 256 + device × 8 + function.

**What the guest is told.** By the tree of devices: `/smmuv3@9050000`, `arm,smmu-v3`, `reg`, the four interrupts of edge with their names `eventq`, `priq`, `cmdq-sync`, `gerror`, `dma-coherent`, `#iommu-cells` 1; and on the PCI bus an `iommu-map` of the 65,536 numbers, if the first bus goes through it.
By ACPI: IORT revision 3 with the group of the ITS, the SMMU (revision 4; flags 1, that it is coherent; model 0; its interrupts in the order of the table: events, pages, errors, end of an order; one map of 65,536 to the ITS) and the root of PCI (revision 3), with a map to the SMMU for each group of buses that goes through it, in order, and maps to the ITS for
all that is left between them.

## What it says that it is

| Register | Value |
|---|---|
| IDR0 | `0x0D44101A` with stage 1; `0x0D441019` with 2; `0x0D44101B` with both |
| IDR1 | `0x02730010`: streams of 16 bits, no substreams, queues of up to 2^19 |
| IDR2, IDR4 | 0 |
| IDR3 | `0x1404`: attributes of the tables may be ignored, orders by ranges, changes of the size of a block at level 2. With the second translation, `0x1414` |
| IDR5 | `0x74`: 44 bits of address, and pages of 4, 16 and 64 KiB |
| IIDR | 0 |
| AIDR | 1: version 3.1 |
| 0xFD0 to 0xFFF, one byte each four | 04 00 00 00 84 B4 F0 10 0D F0 05 B1 |

In words: tables of AArch64 only, in the order of small first; coherent with the memory; ASID and VMID of 16 bits; tables of streams of one or of two levels. **It does not have**: stopping a request until the guest decides, messages in the place of its interrupts, translations asked for by the cards (ATS) or requests of pages (PRI), marking what was used or written in the tables,
substreams (PASID), the secure world, nor AArch32.

## Registers

The second page of 64 KiB is the same as the first one. Accesses of 4 and of 8 bytes; those of 8 only for the bases and the addresses of the messages: any other, 0 and without effect. A register that is not there reads 0.

- After a reset: everything off; `GBPA` `0x1000`; the queues say their greatest size, 2^19. What `GBPA` says is what happens while it is off: with `ABORT` every access ends in error, without an event; if not, they pass as they are.
- `CR0`: `CR0ACK` answers at once, without the bits that do not exist. `IRQ_CTRL_ACK` too.
- `GBPA` is only taken if `UPDATE` comes in the same write, and that bit then reads 0.
- `GERRORN`: only the bits of an error that waits should be changed. What it is told is kept all the same.
- A size of queue greater than 2^19 counts as that one.
- The addresses of the messages can be written and read, and do nothing.
- **What is changed counts from the next access on.** Also the format of the table of streams: going back to one level, after two, has to be obeyed.

## Orders

They are done in the write that gives them (`CMDQ_PROD`), and also in that of `CR0` that turns the queue on and in that of `GERRORN` that says that an error was seen. In order, one at a time; `CMDQ_CONS` goes on after each one. While there is an error of orders that waits, none is done.

| Order | |
|---|---|
| `CFGI_STE`, `CFGI_CD`, `CFGI_CD_ALL` | What is kept of that stream is forgotten. For one without a card, nothing |
| `CFGI_STE_RANGE`, `CFGI_ALL` | That of all those of the range |
| `TLBI_NH_ALL`, `TLBI_NH_ASID`, `TLBI_NH_VA`, `TLBI_NH_VAA` | Need the first translation. The VMID only counts if there is a second one |
| `TLBI_S12_VMALL`, `TLBI_S2_IPA` | Need the second one |
| `TLBI_NSNH_ALL` | All |
| `CMD_SYNC` | It ends at once, for what was before it is done. With the signal by interrupt, a pulse; the one by a message is not there |
| `PREFETCH_*`, those of EL2 and EL3, `ATC_INV`, `PRI_RESP`, `RESUME`, `STALL_TERM` | Accepted, and nothing |
| Any other; one that needs what is not there; those of `CFGI` for the secure world | Error of orders, `CERROR_ILL` |
| It cannot be read from memory | Error of orders, `CERROR_ABT` |

At an error: its number in `CMDQ_CONS`, the bit in `GERROR`, the pulse if it is enabled, and the queue stays at that order.

By ranges (`TG` not 0): (`NUM` + 1) × 2^`SCALE` pages of that size. Without `TG`, one address, of the size that its table has.

**An order that forgets has to reach whoever keeps translations outside**: `vhost` and `vhost-user`. For all of them, or for the range. When both translations are on, what these keep are addresses of the first one, so an order of the second one that says an address of its own cannot be passed on as it is: all that they have has to be forgotten.

## A translation

1. **The stream.** Its number has to be less than 2^`LOG2SIZE` and than 65,536. In two levels, `SPLIT` as it comes, and `SPAN` 0 is a stream that is not there (`C_BAD_STREAMID`); beyond its `SPAN`, `C_BAD_STE`. The base of the table is cut to its size.
2. **Its entry** (STE). Abort: an error, **without an event**. Bypass: it passes. `C_BAD_STE` if it is not valid; if it asks for a translation that is not there; if it has several contexts (`S1CDMax`); if it asks to stop (`S2S`, or `S1STALLD`); and for the second translation, if its tables are of AArch32, if its size of page is the one reserved, `S2SL0` 3, an address of
   the table out of the range, `S2T0SZ` greater than 39 or less than 16 (or than what the range allows), more than 16 tables joined at the beginning, or the order of big first.
3. **Its context** (CD), of stage 1. `C_BAD_CD` if it is not valid, if it is not of AArch64, if `A` is 0, if `S`, `HA` or `HD` are 1, `TxSZ` out of 16 to 39, a size of page that is not there, big first, or a table out of the range. The range is the least of `IPS`, 44, and 48 if the pages are not of 64 KiB.
4. **The walk**, as in the document of the architecture. The top byte is ignored if `TBI` says so. What is between the two halves is a fault of translation. Of the permissions of the tables above, only those of the first translation, and not if `HAD` says that they are ignored. The flag of access that is 0 is a fault, before that of permission, unless `AFFD`.
   **Neither the privilege nor whether it is an instruction come with the access**: in the first translation what is mapped can always be read, and only whether it writes is looked at. The second one has a bit for each thing, and both count, also in a translation that was kept.
5. With both translations, the context, the tables of the first one and what comes out of it go through the second one.

What was found is kept. QEMU keeps 256 translations, and when there is no room it forgets them all; and for each card, its stream and its context. **Ours may keep more or fewer, as long as nothing is used after the order that forgets it.**

What passes without translation is told for one page of 4 KiB each time.

## Events

32 bytes each one. They are written if the queue is on; with it full or its memory out of reach, the event is lost and `GERROR` tells it (`EVENTQ_ABT_ERR`), with its pulse. After each one that was written, the pulse of events if it is enabled.

- `C_BAD_STREAMID`, `F_STE_FETCH`, `C_BAD_STE`, `F_CD_FETCH`, `C_BAD_CD`, `F_WALK_EABT`: always. `F_TRANSLATION`, `F_ADDR_SIZE`, `F_ACCESS`, `F_PERMISSION`: only if the context (`R`), or the stream for the second translation (`S2R`), asks for them.
- In those of a walk: the address of the access, whether it was in the second translation, the class (0 the context, 1 a table, 2 the access itself), and for the second one the address that it was asked for. `RnW` is 1 for a read. That it waits (`STALL`) is never said.

The access that failed ends with an error for the card.

## What is refused

A card of a real device (`vfio-pci`) needs to be told of each thing that is mapped, and this one cannot tell it: `device BB.DD.F requires iommu MAP notifier which is not currently supported`. One with its own cache of translations: `SMMUv3 does not support dev-iotlb yet`. *Ours can do the first one later by walking the tables when they are forgotten; it is not of this page.*

## What is kept when the machine moves

Section `smmuv3`, version 1, **before that of any card**. In order: features (32 bits: 1 if the table of streams has two levels), size of the streams (8; it is 0), `SPLIT` (8), CR0 to CR2, CR0ACK, STATUSR, IRQ_CTRL, GERROR, GERRORN, the configuration of the interrupt of errors (64, 32, 32), base of the table of streams (64) and its configuration (32), the configuration of that of
events (64, 32, 32); then the queue of orders and that of events, each one `smmuv3_queue` version 1: base (64), written, read (32 each), size (8). Apart, `smmuv3/gbpa`, only if it is not `0x1000`.

Nothing that was kept of the translations goes: it is found again. What it says that it is, does not go either: **both ends have to be of the same `stage`**, that the machine decides by its version.

## What the tests ask

- `test_aarch64_smmu`, functional, needs KVM of ARM: Fedora 31 and 33 with a disk and a network card behind it, by itself, with `iommu.passthrough=on` and with `iommu.strict=0`. The older kernel does not know the orders by ranges and the newer one does: this is what makes both different.
- `test_aarch64_virt` starts one with it and nested machines. `bios-tables-test` has the IORT only without it.
- Nothing tries its registers one by one, nor its events. **Ours needs a trial of its own**: a small guest, or `qtest` with `edu` or `virtio-blk`, that makes each event of the table above and looks at its 32 bytes.

## Cost

A translation that is not kept is up to four reads of the memory, and with both up to twenty-four. What is kept makes the difference: count how many are found. Linux with `strict=0` forgets everything each 10 ms; by itself, a range for each request, so the order of a range has to cost what it forgets and not what there is.

Described from: 2026-12-30, QEMU 10.0.16. Opened: `hw/arm/smmuv3.c`, `hw/arm/smmuv3-internal.h`, `hw/arm/smmu-common.c`; the part of it in `hw/arm/virt.c` and `hw/arm/virt-acpi-build.c`; `tests/functional/test_aarch64_smmu.py`.
