# A PCI device of the node inside a machine

`vfio-pci`: the guest drives a card of the node by itself. Row 4 and row 11. The code of QEMU for this is GPL, so this page is all that there is of it for whoever writes ours.

## Public documents

- The interface of the kernel: `Documentation/driver-api/vfio.rst`, `Documentation/userspace-api/iommufd.rst` and the comments of `include/uapi/linux/vfio.h` and `iommufd.h` (GPL-2.0 with the note that lets any program use them).
- PCI Express Base Specification, for the capabilities named here. The free crates `vfio-bindings` and `vfio-ioctls` (Apache-2.0 or BSD-3-Clause) have the numbers.

## Properties

One of these says which device. Without any: `No provided host device`.

| | |
|---|---|
| `host` | `[DDDD:]BB:DD.F` |
| `sysfsdev` | Its folder in `/sys`. The way for a mediated device |
| `fd` | Already open, and only with `iommufd`: `Use FD passing only with iommufd backend` |

| | By itself | |
|---|---|---|
| `iommufd` | none | The object of that name. Without it, the older way of groups |
| `vf-token` | none | UUID that the kernel asks for a virtual function whose owner uses VFIO |
| `x-vga` | off | The VGA addresses go to the card also |
| `x-req` | on | The kernel may ask for the device back |
| `x-no-mmap` | off | Every access goes through the engine. For looking for faults |
| `x-intx-mmap-timeout-ms` | 1100 | See the interrupt of the line |
| `x-no-kvm-intx`, `x-no-kvm-msi`, `x-no-kvm-msix`, `x-no-kvm-ioeventfd`, `x-no-vfio-ioeventfd` | off | Each takes away one short way of the interrupts |
| `x-pci-vendor-id`, `x-pci-device-id`, `x-pci-sub-vendor-id`, `x-pci-sub-device-id` | those of the card | What the guest sees. Up to 0xFFFF, and the vendor less than that: `invalid PCI vendor ID provided` and so on |
| `x-msix-relocation` | off | `bar0` to `bar5`: puts the table of MSI-X in a BAR of its own or after what there is. `auto` always fails |
| `rombar`, `romfile`, `bootindex` | | Those of any PCI card |
| `x-balloon-allowed` | off | Only for mediated devices |
| `enable-migration`, `migration-events`, `x-pre-copy-dirty-page-tracking`, `x-device-dirty-page-tracking`, `x-migration-multifd-transfer` | auto, off, on, on, auto | For moves: [vfio-moves.md](vfio-moves.md) |
| `skip-vsc-check` | on | In a move, what a capability of the vendor holds after its first 3 bytes is not compared |
| `display`, `xres`, `yres`, `ramfb`, `x-ramfb-migrate` | off, 0, 0, off, auto | The screen of a mediated card. `ramfb` is only in `vfio-pci-nohotplug`, which cannot be put in while running |
| `x-igd-*`, `x-nv-gpudirect-clique`, `x-no-geforce-quirks` | | Of one maker each: [vfio-makers.md](vfio-makers.md) |

Faults begin with `vfio NAME: `, where NAME is the last part of the folder (`0000:01:00.0`).

## Opening it

**By groups.** The group is the last part of the link `iommu_group` of its folder.

| | Text |
|---|---|
| The folder is not there | `no such host device` |
| No link | `no iommu_group found` |
| Another device of the group is not with VFIO | `group N is not viable`, and `Please ensure all devices within the iommu_group are bound to their vfio bus driver.` |
| Its group is already in a machine with another view of memory | `group N used in multiple address spaces` |
| It is already in this machine | `device is already attached` |
| The kernel does not give it | `error getting device from group N` |
| The kernel has no way to translate | `No available IOMMU models` |

The device has to be of PCI (`this isn't a PCI device`), with at least the 8 regions and the 3 interrupts that the interface names. Devices with the same view of memory share one container: what one maps the others have too, and the limit of locked memory is counted once.

**Balloon.** While there is one that is not mediated, memory given back by the guest is not given back to the node, because the card has it locked.

## Memory that the card reaches

The card sees the memory of the guest at the addresses of the guest. For that, all of it is mapped before the guest starts, and locked: `RLIMIT_MEMLOCK` has to let it.

- What is mapped: all that behaves as RAM in the view of the device, with its permission (what is ROM, only to read), and also the BARs of other passed cards, so that one reaches the other. What is not: ports of devices, what is private to the guest, and what is above bit 63.
- Only whole pages of the node: the beginning goes up, the end goes down, and what has no whole page is left out. If the address in the guest and the one in the region are not equally aligned, it is said and left out.
- When something changes (a BAR moves, memory is added or taken) it is mapped and unmapped at that moment, before the guest goes on.
- A failure with memory when the device is being added makes that fail. The same while it runs **ends the machine**. With the BAR of another card it is only a warning: `PCI peer-to-peer transactions on BARs are not supported.`
- `virtio-mem`: only the blocks that are in are mapped, each apart, and each one is unmapped when it goes. The kernel has a limit of maps (65,535 by itself in its older interface); if the blocks may reach it there is a warning.
- With an IOMMU inside the machine nothing is mapped at once: each entry that the guest writes there is mapped, and unmapped when the guest invalidates it. When the device arrives, all that is already there.

## Configuration space

**Each bit belongs to one of the two: to us or to the card.** A read joins both. A write goes whole to the card, whose driver in the kernel lets through what it may, and also to our copy.

Ours: the six BARs and that of the ROM; the bit of several functions in the header; the beginning of the list of capabilities, each `next` in it, and its bit in the status; the capability of MSI and the first 12 bytes of that of MSI-X, whole; and whatever `x-pci-*` or the table below changes. All the rest is of the card.

At the beginning, ours: BARs at 0, and the bit of several functions as our own `multifunction` says and not as the card.

**The capabilities are at the same places as in the card and in the same order.** Those that are left out are jumped over by the one before.

| | |
|---|---|
| PCI Express (0x10), type | Only end points, old end points and integrated ones: `assignment of PCIe type 0xT devices is not currently supported` |
| | In a bus that is not express but whose root is: the capability is not shown |
| | In the root bus: an end point is shown as integrated, and all of its link (capabilities, control and state, 1 and 2) reads 0; an old end point does not show the capability |
| | Below a port: an integrated one is shown as an end point with a link x1 of 2.5 GT/s |
| | Version 0 is shown as 1: some virtual functions say 0, and Windows refuses them |
| | Below a root port, alone in its slot at function 0: if the port says nothing of atomic operations, it gets those that the kernel says that the way to this card has. They are taken away with the card |
| MSI, MSI-X | See below |
| Extended ones | Only in an express bus, and if the card has PCI Express. **Not shown: SR-IOV, ARI** and those that the kernel hides (id 0). If none is left, the first 4 bytes read 0 |
| Resizable BAR (0x15) | It says that each BAR has only the size that it has now, and cannot be changed. If it is of more than 512 GiB or less than 1 MiB, it is not shown |

## BARs

The same size and type as in the card. What the kernel lets be mapped is seen by the guest directly, without exits; the rest goes one access at a time to the kernel, of 1, 2, 4 or 8 bytes, little endian. **A read that fails gives all ones**; a write that fails is said and lost.

- The table of MSI-X is never seen directly. If the kernel does not say that the whole BAR may be mapped, the pages of the node that it touches are left out.
- A BAR smaller than a page of the node is mapped only while the guest has it at the beginning of a page and nothing else is in that page.
- Each piece is mapped at an address aligned to its size, up to 1 GiB, so that the kernel can use large pages.
- **The ROM** is read from the card the first time that the guest reads it, and kept. Beyond its size it reads 0. If the card gives none: `vfio-pci: Cannot read device rom at NAME`, once, and it reads 0. If the ROM says the same vendor and another device, the device is put right and its sum also. Writes do nothing. A few known cards do not show it unless `romfile` or `rombar=1` is given.

## Interrupts

At any moment there is one kind: of line, MSI or MSI-X. The guest changes it with the bits of its capabilities, and the kernel is told then. Going out of MSI or MSI-X goes back to the line.

**Of line.** The kernel masks it when it comes. The short way: KVM raises the line and tells the kernel to unmask at the end of the interrupt, without us. Without the short way:

1. It comes: our line goes up, and the BARs stop being seen directly.
2. **Any access to a BAR counts as the guest having attended to it**: the line goes down and the kernel unmasks. If it was not so, it will come again.
3. When `x-intx-mmap-timeout-ms` go by with nothing pending, the BARs are seen directly again. With 0 they are not until the interrupts change.

If the guest changes where the line goes, the short way is made again to the new place.

**MSI.** With as many vectors as the card says and the guest allows. Each by its own channel straight to KVM. If the kernel gives fewer than asked, it is tried again with those that it says. A change of address or data while on is sent to KVM.

**MSI-X.** The table and the pending bits are ours; the channel of each vector is opened when the guest unmasks it for the first time, and not before, because a card may offer thousands. If the kernel cannot add them one by one, all are closed and opened again with one more: an interrupt that comes meanwhile may be lost, which is why kernels that can are preferred. **A vector that comes while masked is put in the pending bits**, and is sent when it is unmasked. The place of the pending bits is ours only while there is one; otherwise the guest sees what the card has there.

If its table or pending bits do not fit in its BAR: `hardware reports invalid configuration, MSIX PBA outside of specified BAR`, unless they are moved with `x-msix-relocation`. Two known virtual functions say it wrong and are put right: Chelsio 0x58xx (0x1000) and Baidu Kunlun (0xB400).

## Reset

1. The interrupts stop. In the command register ports, memory, master and the mask of the line are cleared, so the card can reach no memory. If it was in low power it is taken to D0.
2. The first of these that works: what is known for that card; the reset of the function (if it has it, or if it has no other through its power states); that of the bus, **only if every device that it would touch is of this machine**; that of its power states.
3. The line works again, and the BARs of the card are cleared.

A bus with several cards of this machine is reset once, when the whole machine is. If it cannot: `vfio: Cannot reset device NAME, no available reset mechanism.`, or `depends on group N which is not owned.`, and the machine goes on.

## While it runs

- **The card says that it has failed beyond repair**: the machine stops with the state `internal-error`, and says `Unrecoverable error detected. Please collect any data possible and then kill the guest`.
- **The kernel asks for it back** (somebody unbinds it): the same as `device_del`.
- **It is taken out**: the guest is asked, as any other. Then its interrupts, its maps and its files are closed, in that order.

## Rules of ours

- The process that has the card open can reach all of the guest's memory through it. The rest of what the card can do has the limit that the kernel puts, so **what matters is that no page stays mapped after the guest loses it**. It is tested with a count of maps against the view of memory after each change.
- The first piece of a move or a restart: while another engine takes the place of this one, the files of VFIO go to it and the card does not stop.

## What the tests ask

No test of QEMU has a passed device: none of the 19,237. So ours are needed, and also a way to have one without a card: a machine with an Intel IOMMU inside KVM, whose guest passes one of its VirtIO cards to a machine of its own. The same is run with QEMU and what the inner guest sees is compared.

## Compared

Nothing was compared with a program that runs. It was only read: all of it: it needs a card of the node, and the page says how to have one.
