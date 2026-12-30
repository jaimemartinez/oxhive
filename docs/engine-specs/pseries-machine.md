# `pseries`: the machine

How it is made, its tree, its memory, what is plugged and how it moves. The calls are in [pseries-calls.md](pseries-calls.md), the virtual bus in [pseries-vio.md](pseries-vio.md), the interrupts of POWER9 in [pseries-xive.md](pseries-xive.md), the machines inside of it in [pseries-nested.md](pseries-nested.md), protected machines and the errors of cards of the host in [power-small.md](power-small.md), and the bridge of PCI, with its places, in [ppc64-first.md](ppc64-first.md). Read, not seen running. The texts of errors are not to be copied where no test looks at them.

Public: *Linux on Power Architecture Reference*, *IEEE 1275* with its part for PowerPC, and the documentation of `pseries` that QEMU publishes.

## How it is asked for

| Option of the machine | |
|---|---|
| `kvm-type` | `auto` (if it is not said), `hv` or `pr`, in capitals or not. Another: error |
| `modern-hotplug-events` | yes. Without it, memory cannot be taken away while it runs |
| `max-cpu-compat` | the newest processor that the guest may see |
| `resize-hpt` | `default`, `disabled`, `enabled`, `required` |
| `vsmt` | numbers of processor for each core; if it is not said, the threads, or in 4.1 and before the greatest of 8 and the threads |
| `kernel-addr` | 0x400000 |
| `x-vof` | the small firmware (below) |
| `ic-mode` | `xics`, `xive`, `dual` |
| `host-model`, `host-serial` | what the tree says of the host. Nothing if it is not said |
| `vfio-no-msix-emulation` | always yes, only read |
| `rtc-time` | the date of the guest, only read |
| `cap-...` | see [pseries-calls.md](pseries-calls.md) |

- Memory 512 MiB if it is not said. It, the greatest one and that of each node are multiples of 256 MiB. Disks without a kind are SCSI, in a `spapr-vscsi` for each bus. One node of memory is made if nobody asks for any.
- **Real mode area**: the least of the memory, the greatest power of two that fits in the first node with memory, 1 TiB, and 16 GiB in 4.2 and before. Less than 128 MiB is an error.
- Threads: a power of two, at most 8 without KVM, and only with POWER8 or later if they are more than one. `vsmt` not less than them. Processors, and the greatest number, multiples of the threads. The number of a processor is (index / threads) x `vsmt` + (index modulo threads).
- Places for memory: at most 32, or with KVM half of its own if that is more.
- It is made with: an NVRAM (with the first `-drive if=pflash`), a clock, a terminal for each `-serial`, bridge 0, an `spapr-vlan` for each `-net nic` that says `spapr-vlan` or `ibmveth` or nothing, and the other cards in the bridge. `-vga std`, `virtio`, `cirrus` and `none`; another is an error. With a screen, USB is put if nothing was said against it: `nec-usb-xhci`, `usb-kbd` and `usb-mouse`.
- **Kernel**: an ELF of 64 bits, big or little endian. Only the low 28 bits of its addresses count, over `kernel-addr`; if it says another place, a warning, and that one counts. The initrd goes after it: (address + size + 0x1ffff) without its low 16 bits, and must end 40 MiB before the end of the real mode area, or of the first 2 GiB.

## At a reset

1. 32 bytes by chance for `rng-seed`.
2. The table of pages, if there has to be one (all but KVM with radix): 1/128 of the memory, the greatest one if it cannot change its size and that of now if it can, up to a power of two, from 256 KiB to 64 TiB. All at 0.
3. The devices; what was agreed is forgotten; the greatest compatible processor is back; the connectors; the events.
4. The tree is made again, in 2 MiB below the real mode area or 2 GiB, the lowest.
5. The first processor starts in 0x100 with the tree in R3, and R4, R5 at 0. The firmware is at 0, at most 4 MiB.

With only `qtest`, all that the machine offers is taken as agreed.

`nmi` gives a system reset to all the processors: in 0x100 or, if the guest gave an address with `ibm,nmi-register`, there: R3 is saved, big endian, in the base of RTAS + 2048 + 16 x the processor, with 8 bytes of 0 after it, and R3 is then that address. If the base is not known, the guest is taken as panicked.

## The tree

**Root**: `device_type` `chrp`; `model` `IBM pSeries (emulated by qemu)`; `compatible` `qemu,pseries`; `vm,uuid` always, `system-id` the same if it was given; `ibm,partition-name` that of `-name`; `host-model`, `host-serial`; both cells 2; the connectors of memory, bridges and persistent memory.

**`memory@0`** the real mode area. After it, for each node, pieces of the greatest power of two that fits and that divides its address. Each: `device_type` `memory`, `reg`, `ibm,associativity`.

**`ibm,dynamic-reconfiguration-memory`**, if it was agreed and the machine can grow: `ibm,lmb-size` 256 MiB in 64 bits; `ibm,memory-flags-mask` 0xff; `ibm,memory-preservation-time` 0; the table of nodes; and one of

- `ibm,dynamic-memory`: how many blocks from 0 to the end, and six words for each: address (two), connector, 0, node, flags. Below the plugged memory: connector 0, node -1, flags 0xa0. From there: its connector; its node or -1; 8 if there is memory.
- `ibm,dynamic-memory-v2`, if it was agreed: how many groups, and for each how many blocks, address (64 bits), connector of the first, node, flags. The first group is all below the plugged memory, the same as above; then one for each module (flags 0x108) and one for each gap (0, node -1).

**`cpus`**, 1 cell of address and 0 of size, and a node for each core, with the number of its first processor:

| | |
|---|---|
| `reg` | the number |
| `device_type`, `status` | `cpu`, `okay` |
| `cpu-version` | the PVR, or that of the compatible one |
| `ibm,my-drc-index` | its connector |
| `d-cache-block-size`, `d-cache-line-size`, `i-...` | the line |
| `d-cache-size`, `i-cache-size` | the first cache |
| `timebase-frequency`, `clock-frequency` | 512000000 and 1000000000; with KVM those of the host |
| `slb-size`, `ibm,slb-size` | how many |
| `64-bit` | empty |
| `ibm,purr`, `ibm,spurr` | 1, if it has PURR |
| `ibm,processor-segment-sizes` | 28, 40, -1, -1, if it has segments of 1 TiB |
| `ibm,vmx` | 2 with VSX, 1 without it |
| `ibm,dfp` | 1, if `cap-dfp` |
| `ibm,segment-page-sizes` | those of the processor |
| `ibm,pa-features`, `ibm,pi-features` | below |
| `ibm,chip-id` | index / (threads x cores of a socket) |
| `ibm,pft-size` | 0 and the power of the table of pages |
| `ibm,associativity` | with more than one node |
| `ibm,ppc-interrupt-server#s` | the numbers of its threads, no more than the compatible processor has |
| `ibm,ppc-interrupt-gserver#s` | each number and 0 |
| `ibm,processor-radix-AP-encodings` | those of the processor |
| `ibm,dec-bits` | if `cap-large-decr` |

`ibm,pa-features`: how many bytes, 0, and them. Those that are not 0, by the version that the guest sees (*LoPAR* says what each is):

| Byte | 2.06 (6 bytes) | 2.07 (24) | 3.0 (66) | 3.1 (74) |
|---|---|---|---|---|
| 0, 1, 2 | 0xf6 0x1f 0xc7 | the same | the same | the same |
| 3 | 0 | 0xc0 | 0xc0 | 0xc0 |
| 5 | 0xc0 | 0xf0 | 0xf0 | 0xf0 |
| 6, 16, 18, 20 | | 0x80 | 0x80 | 0x80 |
| 24, 26, 28, 32, 40, 42, 44, 46, 48, 50, 52, 54, 56, 58, 60, 62 | | | 0x80 | 0x80 |
| 34 | | | 0xc0 | 0xc0 |
| 68 | | | | 0xce |
| 72 | | | | 0x80 |

And: byte 1, 0x20 more, if the processor has large pages without cache; byte 22, 0x80, with `cap-htm`; byte 40 at 0 if the guest cannot do radix; byte 64, 0x80, with `cap-dawr1`. `ibm,pi-features`: 1, 0 and a byte, 0; with KVM and 3.0 or later, 8.

**`ibm,platform-facilities/ibm,random-v1`** if there is `spapr-rng`: `device_type` `ibm,platform-facilities`, cells 1 and 0; `compatible` `ibm,random`.

**`rtas`**: `ibm,hypertas-functions`: `hcall-pft`, `hcall-term`, `hcall-dabr`, `hcall-interrupt`, `hcall-tce`, `hcall-vio`, `hcall-splpar`, `hcall-join`, `hcall-bulk`, `hcall-set-mode`, `hcall-sprg0`, `hcall-copy`, `hcall-debug`, `hcall-vphn`, `hcall-rpt-invalidate` (`cap-rpt-invalidate`), `hcall-multi-tce`, `hcall-hpt-resize` (if it can), `hcall-watchdog`. `qemu,hypertas-functions`: `hcall-memop1`. `rtas-size`: 20 + 2048 + 16 x greatest number of processors + 8. `rtas-error-log-max` 2048; `rtas-event-scan-rate` 1; `ibm,change-msix-capable` and `ibm,extended-os-term` empty; `ibm,lrdr-capacity`: end of all the memory, 256 MiB, each in 64 bits, and the greatest number of cores. Distances, and the number of each call.

**`chosen`**: `rng-seed`; `ibm,architecture-vec-5` what is agreed. And only in the tree of a reset: `bootargs`; `linux,initrd-start`, `linux,initrd-end`; `qemu,boot-kernel` (address and size, 64 bits), `qemu,boot-kernel-le`; `qemu,boot-menu`; `qemu,graphic-width`, `-height`, `-depth`; `qemu,boot-list` the list of what to start, by spaces; `qemu,boot-device` that of `-boot`; `linux,stdout-path` and `stdout-path`, the first terminal, if there is no screen or with `-nographic`; `linux,pci-probe-only` 0, from 4.2; and `ibm,arch-vec-5-platform-support`, pairs: 23 with 0 XICS, 0x40 XIVE or 0x80 both; 24 with 0 hash, 0x40 radix, 0x80 both with KVM, 0xc0 without it; 25 and 0; 26 and 0x40. Before 3.0, 23 and 24 with 0.

**`hypervisor`**, with KVM: `compatible` `linux,kvm`, and `hcall-instructions` if the kernel gives them.

The kernel and the initrd are in the map of reserved memory.

**Names of what to start**: bridge, `pci@800000020000000`; bridge behind a bridge, `pci@SLOT`; a disk, `disk@` and 16 digits: in vscsi (0x8000 + target x 256 + bus x 32 + lun) x 2^48; in virtio-scsi and vhost-scsi (0x1000000 + target x 65536 + lun, with 0x4000 from lun 256) x 2^32; in USB the same with the port instead of the target; a disk of USB of the host, `storage@PORT/disk`.

## What is plugged

All through the connectors; the guest is told, and it leaves when the guest lets go, or at a reset.

- **`pc-dimm`**: multiple of 256 MiB, and its pages as big as `cap-hpt-max-page-size` asks. One connector each 256 MiB. It leaves when the guest has let go of all its blocks; if it keeps one, all stays, and `DEVICE_UNPLUG_GUEST_ERROR`. Again while it is on its way: `Memory unplug already in progress for device ID`. If the guest did not agree to the new events: `Memory hot unplug not supported for this guest`. An `nvdimm` cannot leave.
- **A core**: of the kind of the machine; `core-id` a multiple of the threads, free and in its limits; `nr-threads` the same. The first one cannot leave. It takes the compatible version of the first. Asking again tells the guest again.
- **A bridge**: `index` is needed, once each. Not in 3.1 and before.
- **`spapr-tpm-proxy`**: only one.
- Of the other devices, those of PCI are of their bridge.

`info pic` ends with `irqchip: in-kernel` or `irqchip: emulated`. `query-hotpluggable-cpus` gives the cores with `core-id` and, with nodes, `node-id`; if it is not said, the node is (index / cores of a socket) modulo nodes.

## Versions

| Up to | What changes |
|---|---|
| 8.2 | processor `power9_v2.2` |
| 6.1 | no distances of form 2 |
| 5.1 | all the nodes far the same |
| 5.0 | `-numa node,mem=`; other reference points; the bridge with `pre-5.1-associativity` |
| 4.2 | `cap-ccf-assist` and `cap-fwnmi` off; 16 GiB of real mode area; no persistent memory |
| 4.1 | `pgsz` 0x11000; `vsmt` as above; no `linux,pci-probe-only` |
| 4.0 | only `xics` |
| 3.1 | processor `power8_v2.0`; the guest does not change the tree of the machine; bridges are not plugged; model and serial of the host in the tree; `cap-cfpc`, `cap-sbbc`, `cap-ibs` `broken`; `cap-large-decr` off |
| 3.0 | 1024 interrupts, shared out as before; `ic-mode` cannot be said |

Besides, what each version changes in all the machines. In the newest: `cap-htm` off, `cap-vsx` on, `cap-dfp` on, `cap-cfpc`, `cap-sbbc` and `cap-ibs` `workaround`, pages up to 64 KiB, nested off, `cap-large-decr`, `cap-ccf-assist`, `cap-fwnmi`, `cap-dawr1` and `cap-ail-mode-3` on, `cap-rpt-invalidate` off.

## To move

- `spapr`, version 3: the time base. And each only if it is needed: what was agreed; the entry of the table of processes; the events that wait; each `cap-` that is not that of its version; which interrupts are taken; the tree with its size now and at the start (from 4.0); the two addresses of `ibm,nmi-register` and which processor is in it.
- `spapr/htab`, version 1, while it runs: a number, the power of the size of the table, or -1 without one. Then in each turn 0, and pieces: first entry (32 bits), how many valid (16), how many not (16), and the valid ones, 16 bytes each. A piece of zeros ends the turn. The first time all the valid ones go, then those that change. What comes is looked at: a piece must be inside the table.

## The small firmware

`x-vof=on`, and `pegasos2` when no `-bios` is given: `vof.bin`, at 0. In place of a whole Open Firmware, a program that gives the guest its services and passes them to us with the call 0xf005, address in R4. It is not taken over from QEMU: ours is written from here. It starts in 0x100; R1 is the end of the stack less 0x20, R3 and R4 where the initrd is and its size. It looks for `qemu,boot-kernel` in `/chosen` and jumps there with R3, R4 the same and R5 its door for the services. That door does by itself only `call-method` `instantiate-rtas`: if `rtas-size` is enough, it copies in the address given 20 bytes that make the call 0xf000 with R4 the address of the arguments, and gives that address back; the rest, to us.

**The call**: 32 bits, big endian: name (at most 63 letters), how many arguments, how many results, and up to 10 between both. Not readable, more than that, or 10 arguments: -4. The first result is that of the service; the others 0 if it does not say. A service that is not there, or with another number of them, gives -1 in the first.

| Service | In → out | |
|---|---|---|
| `finddevice` | 1 → 1 | path, up to 255 letters; the letters of an address after `@` may be capitals. -1 if it is not there |
| `getprop` | 4 → 1 | node, name (up to 64), where, room. What fits is written; the whole length is answered. `name` is always there: that of the node without `@` |
| `getproplen` | 2 → 1 | |
| `setprop` | 4 → 1 | up to 2048 bytes; the length, or -1. In `/chosen`, `bootargs`, `linux,initrd-start` and `linux,initrd-end` (32 or 64 bits) also stay for the machine |
| `nextprop` | 3 → 1 | node, name before (empty, the first), where. 1, or 0 if there are no more |
| `peer`, `child`, `parent` | 1 → 1 | 0 if none; `peer` of 0 is the root |
| `open` | 1 → 1 | a number, from 1, never used again; -1 |
| `close` | 1 → 0 | |
| `instance-to-package` | 1 → 1 | |
| `instance-to-path`, `package-to-path` | 3 → 1 | what fits in the room is written; its length with the 0 |
| `write` | 3 → 1 | it is read and goes nowhere; 0 |
| `claim` | 3 → 1 | address, size, alignment. Without alignment, there or -1; with it, the first free after the last one given. -1 with size 0 or without room |
| `release` | 2 → 0 | exactly one that was given; that of the firmware itself, no |
| `call-method` | any | method, number of `open`, arguments. In `/`, `ibm,client-architecture-support`: the agreement of [pseries-calls.md](pseries-calls.md) |
| `interpret` | any | always -1 |
| `milliseconds` | 0 → 1 | of the machine |
| `quiesce` | any | the tree changes no more |
| `exit` | any | the machine is paused |

A missing argument is taken as 0. The tree is not given to the guest in memory. Before it starts, each node has a `phandle`; `/chosen` has `stdout`, an open one of the first terminal; and `/memory@0` has `available`, what is free between what was given, that changes with `claim` and `release`. At the start are given: the firmware from 0, 32 KiB of stack aligned to 32 KiB, the kernel and the initrd. Only what is below 4 GiB is given.
