# IOMMUs of a PC, and the one of VirtIO

`intel-iommu`, `amd-iommu` and `virtio-iommu-pci`: what stands between a card and the memory of the guest. Rows 5 and 11. The code of QEMU for the three is GPL. That of ARM is in [smmuv3.md](smmuv3.md).

## Public documents

- *Intel Virtualization Technology for Directed I/O*, revision 4.1. The names of registers and fields here are its names.
- *AMD I/O Virtualization Technology (IOMMU) Specification*, publication 48882.
- VirtIO 1.3, section 5.13.

This page says only what those leave open, what is offered and what is not, and where QEMU does something else.

## The three alike

- One for each machine at most. A second one: `QEMU does not support multiple vIOMMUs for x86 yet.`
- `intel-iommu` and `amd-iommu` go in the command line without a bus, only in a PC with PCI (`Machine-type 'NAME' not supported by IOMMU`), and cannot be put in or out while running.
- Every PCI function has its own view of the memory, by the number of its bus as it is now (the guest can change it) and its place. What goes under a host bridge with `bypass_iommu=on`,
  or the first bus with `default-bus-bypass-iommu=on` of the machine, sees the memory as it is and never asks.
- A card of VirtIO asks only with `iommu_platform=on`. Without it, it reads the memory directly also with an IOMMU.
- What an engine keeps of the answers is not seen by the guest except in this: **it may go on using an old one until the guest says it is no longer good**, and never after. QEMU keeps up to 1,024
  answers and forgets all when they are full. Ours may keep more or less.

Properties of `intel-iommu` and `amd-iommu`:

| | By itself | |
|---|---|---|
| `intremap` | auto | Remapping of interrupts. `auto` is on unless every interrupt controller is in the kernel. On, and all in the kernel: `Interrupt Remapping cannot work with kernel-irqchip=on, please use 'split\|off'.` |
| `device-iotlb` | off | Translation services for the cards (ATS) |
| `pt` | on; off up to 2.6 | A card can be told to pass without translation |

### Interrupts that pass through one

A write of 4 bytes of a card in `0xFEE00000` to `0xFEEFFFFF` is an interrupt, not memory, and it goes through the remapping with the number of the card. The I/O APIC goes too: for Intel as the function
`ff:00.0`, for AMD as `00:14.0`, and those are the numbers that the tables of ACPI say. Reads there give nothing of use.

The message that comes out has the address `0xFEE` with the destination in bits 12 to 19, what is over 8 bits of it in the high 32 bits of the address, the hint and the mode in their bits, and in the data
the vector, the kind of delivery, the level 1 and the way of raising of the table. For Intel the two low bits of the address are those that the card wrote.

With the local APICs in the kernel, each route is translated when it is made, and **every route has to be made again when the guest says that an entry of the interrupts changed**. An interrupt that cannot be
translated is lost, and the machine goes on.

## Intel

Registers at `0xFED90000`, up to `0x22F`. Accesses of 4 and 8 bytes. Outside of it, ones.

| Property | By itself | |
|---|---|---|
| `aw-bits` | 48 | Width of the addresses: 39 or 48 (`Legacy mode: supported values for aw-bits are: 39, 48`; with scalable mode it says `Scalable mode(flts=off)`). With `x-flts` only 48: `Scalable mode(flts=on): supported value for aw-bits is: 48` |
| `eim` | auto | Destinations of 32 bits. `auto`: on if interrupts are remapped and some controller is in the kernel. Without remapping: `eim=on cannot be selected without intremap=on` |
| `caching-mode` | off | The guest tells also of what was not there before. A passed card needs it, and the machine does not start without it: `We need to set caching-mode=on for intel-iommu to enable device assignment with IOMMU protection.` |
| `x-scalable-mode` | off | Tables with PASID, second stage |
| `x-flts` | off | The same with the first stage. Alone: `x-flts is only available in scalable mode` |
| `fs1gp` | on | Pages of 1 GiB in the first stage |
| `x-pasid-mode` | off | Cards may give a PASID. Alone: `Need to set scalable mode for PASID`. With `device-iotlb`: `PASID based device IOTLB is not supported` |
| `snoop-control` | off | |
| `dma-drain` | on; off up to 2.12 | Off with scalable mode: `Need to set dma_drain for scalable mode` |
| `dma-translation` | on | Off: only interrupts. No width is offered and the order to translate is not obeyed |
| `stale-tm` | off | Bit 62 of a last entry is not reserved if there is `device-iotlb` |
| `x-buggy-eim` | off; on up to 2.7 | |
| `version` | 0 | It changes nothing seen |

What it says of itself, `CAP` (0x08) and `ECAP` (0x10):

- `CAP`, always: one place for a fault, at `0x220`; 65,536 domains; invalidation by page with mask up to 18; large pages of 2 MiB and 1 GiB; the width. And 39 bits, or 39 and 48, by `aw-bits`; bits 54 and 55 with
  `dma-drain`; 7 with `caching-mode`; 56 with `x-flts` and `fs1gp`. No protected ranges, no advanced log, no posted interrupts.
- `ECAP`, always: the queue (bit 1) and the registers of invalidation at `0xF0`. Bits 3 and 20 to 23 with remapping; 4 with `eim`; 2 with `device-iotlb`; 6 with `pt`; 7 with `snoop-control`; 40 with `x-pasid-mode`;
  43 and 47 with `x-flts`; or 43, 46 and 31 with scalable mode alone.

At the start and after a reset, everything at 0 but: version (0x00) `0x10`, `CAP`, `ECAP`, and the mask of `FECTL` (0x38) and `IECTL` (0xA0), which is on: `0x80000000`. A reset of the machine leaves it off, so the cards see
all the memory.

### Registers

- `GCMD` (0x18) always reads 0. `GSTS` (0x1C) says at once what was done: nothing takes time. The two orders to set a table are obeyed each time that their bit is written, the others when they change. They go in this order: translation, root
  table, queue, table of interrupts, remapping.
- `RTADDR` (0x20) and `IRTA` (0xB8) can be written at any time, and what is in use changes only with the order of `GCMD`. Bit 10 of `RTADDR`, scalable mode, counts only if it is offered.
- An invalidation by registers (`CCMD` 0x28, `IOTLB` 0xF8, with the address in 0xF0) ends in the write itself, and says what it did in its field. If the queue is on, it does nothing and its bit stays at 1. By domain in `CCMD` it does the
  global one, and says so.
- `PMEN` (0x64) reads 0 and takes nothing. The high halves of the addresses of its own interrupts too: those interrupts go below 4 GiB.
- `FEADDR` (0x40) may be written with 8 bytes: some guests do.

### The queue

- `IQA` (0x90) has the size, 2^(n+8) entries of 16 bytes; with bit 11, only in scalable mode, they are of 32 bytes and half as many. `IQT` (0x88) starts the work in the same write, and `IQH` (0x80) moves on after each one.
- Turning it on with the tail other than 0 is against the document, but Windows does it: it is taken, and what there is is done at once.
- It goes off only if it is empty and the last thing done was a wait. If not, it stays on.
- Known: 1 context, 2 translations, 3 those of a card, 4 interrupts, 5 wait, 6 translations of a PASID (only in entries of 32 bytes), 7 PASID (only in scalable mode, nothing to do) and 8 those of a card with PASID. Any other, a reserved bit, a mask over 18, a
  wait that asks for nothing, or a tail past the end: bit `IQE` of `FSTS`, the interrupt of faults, and the queue stops at that one until the guest clears it and writes the tail again.
- A wait writes its 32 bits, and then asks for its interrupt, in this order. If `ICS` still has its bit, there is no second interrupt.

### Translating

- Off: address for address. On, by the tables of the document. The reserved bits are looked at in each one, and the first thing wrong is what is told.
- In legacy mode the kind `pass` needs `pt`, and the one with ATS needs `device-iotlb`; if not, the entry is a wrong one. In scalable mode the first stage has always 4 levels. Nested is not there: a wrong entry.
- A result inside `0xFEE00000` to `0xFEEFFFFF` is a fault (0x0E, or 0x87 in scalable mode).
- The first stage writes the bits of access and of written in the tables, with an exchange that does not lose what the guest writes at the same time. The second one does not have them.
- A request with PASID does not have the window of the interrupts: that address is translated as any other, and if its entry says to pass it is a fault.

### Faults

- There is one place. A fault of a card that has one there without being read is not told. Of another card, with the place taken, it puts `PFO` and is lost.
- Told with its reason, the card, the address of the page and whether it was a read. Those that the bit of the entry silences are the ones that the document calls qualified; those of the root, of reading a table and of a table of PASID that
  cannot be read are told always.
- The interrupt is asked for when there was nothing pending in `FSTS`. If it is masked, it waits in bit 30 of `FECTL` and goes when the mask is taken away. Clearing `FSTS` clears that wait.
- Of the interrupts: an address with something in the high half, or reserved bits, 0x20; a number past the table 0x21; not there 0x22; the table cannot be read 0x23; reserved bits in the entry 0x24; another card's 0x26. Those of the old form pass as they come.

## AMD

Registers of 16 KiB at `0xFED80000`, accesses of 1 to 8 bytes. It is two things: the device of the command line and a PCI function that it puts in the first bus by itself, `1022:1419`, class `0x0806`, with its own capability and MSI.
Property `xtsup` (off): destinations of 32 bits. With KVM and processors past 255 and without it: `AMD IOMMU with x2APIC configuration requires xtsup=on`, and the engine ends.

- Capability of the document (`0x0F`) with: `0x1F03000F` in the first word, the address of the registers **without its bit of on**, buses 0 to 255, and in the last one 40 bits of memory, 48 of the guest and 2 of the other field.
- Extended features (0x30), read only: `0x29D3`, and bit 2 with `xtsup`. It promises prefetch, requests of pages, guest translation and hardware errors, of which there is nothing: the orders are taken and nothing happens. Ours offers
  the same, so that the same guest chooses the same.
- Table of devices of 32 bytes for each, orders and events of 16 bytes, as in the document. The size of the table is not looked at: a device past the end reads what is there. **Ours looks, and tells it as a device without an entry.**
- An address with V at 0 passes as it is. With V and TV, by the tables, modes 0 to 6, and the pages of mode 7 with their size in the address.
- Orders are done in the write of the tail, or when the queue goes on, and the head goes round at the end of the queue: the test of QEMU asks for this. Writing the base puts the head and the tail at 0.
- A wait writes its 8 bytes if it asks for it, and with its bit of interrupt it puts bit 2 of the state and sends the MSI. What an order forgets: that of a domain, all the pages of the domain; that of a card, one page or all of them.
- Interrupts: entries of 4 bytes, or of 16 with bit 17 of the control. By the entry of the device: stop, pass or remap. An NMI, an INIT or an external one passes only with its bit; an SMI never. With `intremap=off` and the entry
  asking for it, the interrupt is lost.
- What is told of faults: do not take the program as the judge of the log of events. Ours follows the document, with the same kinds of event: 1 entry, 2 page, 3 table of devices, 4 table of pages, 5 order, 6 reading an order.
- **It cannot be moved nor saved.** A passed card, or vhost, cannot be behind it: `device BB.DD.F requires iommu notifier which is not currently supported`. Ours may do both one day: nothing in the document is against it.

## VirtIO

`virtio-iommu-pci`, only VirtIO 1, in the root bus (`virtio-iommu-pci must be plugged on the root bus`), not to be put in while running. It needs a table of ACPI or a tree of devices to be found.

| Property | By itself | |
|---|---|---|
| `boot-bypass` | on | What a card without a domain sees at the start: all, or nothing |
| `granule` | host | `4k`, `8k`, `16k`, `64k`, `host`: the smallest page |
| `aw-bits` | 64 | 32 to 64: `aw-bits must be within [32,64]` |
| `reserved-regions` | none; in a PC the engine puts the window of interrupts | List of `LOW:HIGH:KIND`; KIND 0 reserved, 1 interrupts. Another: `reserved region N has an invalid type` |

- Two queues of 256: orders and events. Configuration: sizes of page (the smallest and all the larger ones), addresses 0 to the last one of `aw-bits`, domains 0 to `0xFFFFFFFF`, 512 bytes of probe, and `bypass`, which the guest may write with 0 or 1.
- Features 0, 1, 2, 4, 5 and 6 of its own (not 3, the old way of `bypass`), with events by index and indirect tables.
- A card is known by its bus, place and function. The order of a card that is not there: `NOENT`.

| Order | Answers |
|---|---|
| Attach | A flag other than bypass, or a domain that is there with the other kind of bypass: `INVAL`. A card that was in another leaves it first, also if then it fails. A domain without cards goes away with all its pages |
| Detach | Without having ever been put: `NOENT`. In another domain: `INVAL`. Then the card is as new |
| Map | No such domain: `NOENT`. The end before the beginning, an unknown flag, a domain of bypass, or something of it already mapped: `INVAL`. Addresses need not be of whole pages: the tests map from 0 to 9 |
| Unmap | All that is whole inside the range goes. Nothing inside is well. One that would be cut: `RANGE`, and it stays, but those before it in the range are gone |
| Probe | The reserved ranges, those of the real card first. Without room for all: `INVAL` |
| Another | `UNSUPP` |

- An order without room for its answer, or without its head, breaks the device. One shorter than it should be: `INVAL`.
- A fault puts one event with its reason (1 no domain, 2 no such page or not allowed, 0 not known), the card and the address. Without a buffer the event is lost.
- **A guest that puts orders without end does not hold the engine**: after as many as there are in the queue, it lets others go, and goes on.
- `bypass` returns to `boot-bypass` with a reset of the machine, not with one of the device.
- With a passed card, the sizes of page are those that both have, and they cannot change after the machine starts: `virtio-iommu does not support frozen granule 0x...`.

## State that travels

| | Name | Version |
|---|---|---|
| Intel | `iommu-intel` | 1: root, table of interrupts, address of the queue; size of the table of interrupts; head, tail and size of the queue, next place of a fault; all the registers; the last kind of order; and on or off: translation, queue, interrupts, 32 bits |
| VirtIO | `virtio-iommu`, and in it `virtio-iommu-device` | 2: domains with their pages and cards, and `bypass`. It goes before every other card, as they need it to be there |
| AMD | | It cannot |

After arriving, the views of the cards are made again from the tables of the guest, which arrived with the memory.

## Tests

`intel-iommu-test`, `amd-iommu-test` and `virtio-iommu-test` with qtest; `bios-tables-test` for the tables; `test_intel_iommu` with a real Linux and KVM: with the orders one at a time and together, with `caching-mode`, and passing.
