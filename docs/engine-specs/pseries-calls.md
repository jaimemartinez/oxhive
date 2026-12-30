# `pseries`: the calls, the agreement at the start, plugging and distances

Behaviour only, in our own words. The devices of the virtual bus and their calls are in [pseries-vio.md](pseries-vio.md); what the tests touch, in [ppc64-first.md](ppc64-first.md). Only read, not seen running.

**These files are free by their header** (MIT) and their writer may take them over instead of reading this: `spapr_rtas.c`, `spapr_caps.c`, `spapr_events.c`, `spapr_rtc.c`, `spapr_vhyp_mmu.c` (hash page tables: enter, remove, protect, read, remove several, change the size), `xics.c`, `xics_spapr.c`. What is below is all the others.

Public documents: "Linux on Power Architecture Reference" (LoPAR); Power ISA 3.0B and 3.1. "Bit 0" is the highest one, as IBM counts, unless it says "from the right".

## The call

`sc 1` with the number in R3 and the arguments from R4. The answer goes in R3 and the results from R4. From the problem state it is -3. Numbers: up to 0x488 in steps of 4; 0xef00 to 0xef10; 0xf000 to 0xf80c. One that nobody has: -2.

| | | | | | |
|---|---|---|---|---|---|
| 0 well | 1 busy | 2 closed | 3 not to be had | 18 go on | 9900 to 9905 busy, come back in 1 ms, 10, 100, 1 s, 10, 100 |
| -1 hardware | -2 not known | -3 no right | -4 argument 1, or any | -5 bad state | -6 group full |
| -7 not found | -8 DABR of the hypervisor | -9 no memory | -10 not allowed | -16 no resource | -55 to -62 arguments 2 to 9 |
| -75 state | -77 in use | -256 a flag that is not there | -9005 other processors run | | |

"Memory" is here the memory of the start and what is plugged.

| Number | Arguments | What it does |
|---|---|---|
| 0x24 | value | SPRG0 |
| 0x28 | value | DABR, with DABRX 3 if there is one; without DABRX, the third bit from the right must be 1: -8. Without DABR, -1 |
| 0x134 | DABR, DABRX | Both. DABRX: only its 4 low bits, not the one of the hypervisor, and one of kernel or user: otherwise -4. Without the registers, -1 |
| 0x2c | flags, to, from | A page of 4 KiB: copies it (bit 49), or fills it with zeros (bit 48), or nothing; bits 40 and 41 make the instructions of that page be read again. Another flag, or an address that is not a page of memory: -4 |
| 0x3c, 0x44 | size, address | Reads 1, 2, 4 or 8 bytes, to R4. Another size -4 |
| 0x40, 0x48 | size, address, value | Writes them |
| 0x4c, 0x50 | | Well, nothing |
| 0xdc | which, processor, address | Areas of a processor, below |
| 0xe0 | | Waits. Lets interrupts in (MSR.EE) and, if somebody had woken it before, goes on at once; otherwise it stops until there is something to do |
| 0xe4 | processor or -1, count | Gives its turn. To itself: stops until it is woken, or not if it had been. To another: well at once if it has no area, the count is even, or is not that of its area (0x100, 32 bits); otherwise, or with -1, it yields once |
| 0xe8 | processor | Wakes one: it runs, or will not stop the next time |
| 0x298 | | Joins: interrupts must be out (-5). If all the others are joined, 18; otherwise it stops until it is woken |
| 0x380 | processor, -1 all, -2 all but me | A system reset (0x100) in those. Lower than -2, or not there: -4 |
| 0x31c | value, what, value 1, value 2 | Modes, below |
| 0x1c8 | | Faults of the processor and how to go round them, below |
| 0x2ec | 1, processor | Where it is, below |
| 0x374, 0x378 | | -2 |
| 0x37c | flags, address, page, size | Table of processes, below |
| 0x36c, 0x370 | flags, size | Changes the size of the hash table, below |
| 0xf000 | address | Calls RTAS: number, how many arguments, how many results, and then both, 4 bytes each. A number that nobody has gives -3 as first result and -4 here |
| 0xf001 | to, from, size, how many, 0 or 1 | Copies elements of 1, 2, 4 or 8 bytes (0 to 3), with 1 turned over. The two may overlap. More than 2^31, not aligned, another size or way: -4 |
| 0xf002 | list, tree, room | The agreement, below |
| 0xf003 | tree | The firmware gives back the tree as it left it. It may be at most twice what it was, and must be a good one: otherwise -4. From then on it is the one of `dumpdtb` and of who looks for RTAS in it. In the versions up to 3.1 it is not looked at |

A copy of many elements must not hold the other processors nor the monitor for all its time.

**Areas of a processor.** The first argument, bits 16 to 18: 1 registers the area, 2 the log of turns, 3 the shadow of the segments; 5, 6 and 7 take them away. Another, or a processor that is not there: -4. To register at 0: -1. The address must be memory.

- The area: multiple of the line of cache; its length (from 4, 16 bits) 640 or more, and not over the page of 4 KiB: -4. Its byte 9 gets the bit 2, "shared". To take it away, the other two must be out: -16.
- The shadow: length (from 4, 32 bits) 8 or more, in one page. The log: 48 or more. Both need the area: -16.

All go at a reset of the processor.

**Modes** (0x31c). A value that must be 0 and is not: -56 for the first, -57 for the second; the mode, -256; the thing, -55.

| What | |
|---|---|
| 1 | CIABR, value 1. Not with the two low bits at 3: -56. Mode and value 2, 0 |
| 2, 5 | DAWR0 and DAWRX0; DAWR1 and DAWRX1. Not for the hypervisor (bit 61 of value 2): -57. Mode 0 |
| 3 | Where interrupts begin: 0, or 3 (0xc000000000004000) if the capability `ail-mode-3` is there; in all the processors |
| 4 | Order of bytes in interrupts, all the processors: 0 big, 1 little. The screen of the machine takes it too |

**Faults of the processor** (0x1c8). R4, what there is; R5, what to do. In R4 always bit 5; in R5 always bit 0.

| Capability | broken | workaround | fixed |
|---|---|---|---|
| `cfpc`, the cache | R5 1 | R4 2, 3, 4; R5 1 | R5 7, 8 |
| `sbbc`, bounds | R5 2 | R4 0; R5 2 | nothing |
| `ibs`, branches | nothing | R5 5, and R4 9 with `ccf-assist` | `fixed-ibs` R4 1; `fixed-ccd` R4 7; `fixed-na` nothing |

**Table of processes** (0x37c). Flags, 5 low bits: 0x10 changes it, 8 registers one, 4 radix, 2 hash with table of processes, 1 the guest may empty the translations itself. More: -4.

- 0x18 and radix: address a multiple of 4096 and under 2^60 (-55), page 0 (-56), size up to 24 (-57). The entry is the address with the size, and its first bit at 1.
- 0x18 without radix: with 2, -4. Address under 2^38 (-55), page of 3 bits (-56), size up to 24. The entry is address by 2^25, page by 32, size.
- 0x10 without 8: takes it away; what it was, radix or hash, stays.
- Without 0x10: keeps it; it must be of the same kind (-4).

If the kind changes, the hash table is made or let go. Then, in all the processors, LPCR: UPRT and HR with radix, UPRT with 2, GTSE with 1, the others of them at 0. With KVM, the kernel is told and its answer is the answer.

**Size of the hash table** (property `resize-hpt`: enabled, disabled, required). Disabled: -10. A guest with radix: 3. First 0x36c: flags 0; the size, a power of two from 18 to 46, or 0 to leave off: -4; not more than one over what goes with the memory: -16. It answers 9902 until it is ready, then well, or -9. Another size leaves the first one. Then 0x370 with the same: 2 if it was not asked, 1 if it is not ready; it passes the entries that are marked as fixed, and only those; two that go to the same place, -6, and the old one stays. The size that goes with the memory is that of 1/128 of it, in whole powers, from 18 up.

## The agreement at the start (0xf002, or through the small firmware)

The kernel says what it can do; the machine takes its part of it, and gives a new tree.

1. Another processor that runs: -9005.
2. **The model.** The list is pairs of mask and value, 32 bits each, up to 512, and ends in the first where the value has a bit that the mask has not. The processor itself may be in the list; and of the "logical" ones, the highest that this processor can be, not over `max-cpu-compat`. If there is one, all take it. If not, the processor as it is, if it is in the list and there is no `max-cpu-compat`. Otherwise `Couldn't negotiate a suitable PVR during CAS` and -1.
3. **The vectors.** After the list, a byte with how many there are less one, and then each: a byte with its length less one, and its bytes. The first and the fifth must be there: -4.
4. Vector 5 cannot ask for hash and radix at once, nor both ways of interrupts, nor a way that `ic-mode` does not have; nor say that it cannot change the size of the hash table with `resize-hpt=required`. All of these end the machine with an error of its own.
5. A guest with hash that does not know how to change the size gets now the table for `maxmem`.
6. What is agreed is what both have. Bits (byte, bit from its highest):

| | | | |
|---|---|---|---|
| 2, 2 memory by blocks | 5, 0 distances of form 1 | 5, 2 distances of form 2 | 6, 5 events of plugging |
| 6, 7 size of the hash table | 22, 0 blocks in the short form | 23, 0 both interrupts; 23, 1 XIVE | 24, 0 both tables; 24, 1 radix |
| 26, 1 the guest empties the translations | vector 1: 3, 0 Power ISA 3.0 | | |

7. The interrupts go to the way agreed; all that was half plugged or unplugged is done, and its events are forgotten; the hash table is made if it is needed and there is none.
8. The answer: at the address, 4 bytes with version 1 and then the tree, in the room given. Without room for the 4 bytes, or for the tree, the machine ends with an error.

## Plugging: connectors

Each thing that can come and go has a connector with a number of 32 bits: the kind in the 4 high bits, and its own number.

| Kind | What | Its number | Name | Type |
|---|---|---|---|---|
| 1 | A core | its first processor | `CPU n` | CPU |
| 2 | A PCI bridge | its index | `PHB n` | PHB |
| 4 | A place of a bus | index of the bridge by 2^16, chassis of the PCI bridge (0 in the first bus) by 2^8, place and function in 8 bits | `Cn` | 28 |
| 8 | 256 MiB of memory | address by 2^-28 | `LMB n` | MEM |
| 9 | Memory that stays | its slot | `PMEM n` | PMEM |

In the tree, in the node of the owner: `ibm,drc-indexes`, `ibm,drc-power-domains` (-1 each), `ibm,drc-names`, `ibm,drc-types`; all four begin with how many there are, 32 bits; names and types end in 0. In the objects: `/dr-connector/NUMBER`, a link to `dr-connector[N]` of its owner, with `id`, `index`, `fdt` and, if there is something, `device`.

The places of a bus are *physical*; the others, *logical*.

| State of a logical one | | A physical one | |
|---|---|---|---|
| 1 | it cannot be used (empty) | 6 | on (empty) |
| 2 | it can | 7 | not isolated |
| 3 | not isolated | 8 | configured (ready) |
| 4 | configured (ready) | | |

At a reset, and at the agreement, what waits to leave leaves; what is there is ready, what is not is empty.

`set-indicator` (which, connector, value), one result:

- **9001, isolate**: 0 isolates, 1 lets go.
  - Isolate, logical: from 4 to 2; from 1 and 2 nothing; from 3, -3. Memory that nobody asked to take away, -1.
  - Isolate, physical: from 8 to 6; and if it was to leave, it leaves now. From 7, -3.
  - Let go, logical: from 2 to 3; from 1, -3. From 3 and 4 nothing, but if it was to leave, the guest is saying no: it stays, `Device hotunplug rejected by the guest for device ID` and the event `DEVICE_UNPLUG_GUEST_ERROR`.
  - Let go, physical: from 6 to 7 if there is something, otherwise -3.
- **9002, light** (only physical): 0 to 3. At a reset, 1 if there is something, 0 if not.
- **9003, allocate** (only logical): 1, from 1 to 2 if there is something and it is not to leave, otherwise -3. 0, from 2 to 1, and if it was to leave it leaves now; from 3 and 4, -3.
- Another: -3.

`get-sensor-state` (9003, connector), two results: 0 nothing, 1 there is, 2 cannot be used (logical, state 1).

`set-power-level` and `get-power-level`: domain -1, always 100.

`ibm,configure-connector` (address of 4096 bytes, low and high): the first 4 bytes are the connector. In states 1, 2 and 6, -9003. It gives the piece of tree of the thing, one step each time: 2 a node (name), 3 a property (name, length, value), 4 back to the father, 0 it is over, and the connector is ready; -1 it could not. Name in byte 20, where it is in 8; the length in 12, where the value is in 16, just after the name. What does not fit is left out. After the end it begins again. With memory that was to leave, it stays.

**To move:** the state and whether it is to leave, only of those with something that are not ready; the light if it is not that of a reset.

**A core**: `MODEL-spapr-cpu-core`, `core-id`, `nr-threads`, `node-id`. Models: 970_v2.2, 970mp_v1.0, 970mp_v1.1, power5p_v2.1, power7_v2.3, power7p_v2.1, power8_v2.0, power8e_v2.1, power8nvl_v1.0, power9_v2.0, power9_v2.2, power10_v2.0, power11_v2.0 and, with KVM, host. In another machine: `spapr-cpu-core needs a pseries machine`.

All the processors begin stopped; the machine starts the first. At a reset: 32 bits, MSR with ME and FP; HIOR 0; interrupts go to the guest and not to the hypervisor (LPCR with LPES, without VPM1, ISL, KBV and the reasons to wake up); PSSCR.EC; AMOR all at 1. The time base is 512 MHz. PIR is its number, TIR that of its thread. **To move:** the area, the shadow and the log, if they are there.

## Windows of PCI

With `ddw` in the bridge there may be two at once. Arguments 1 to 3: place, and the bridge in two halves.

- `ibm,query-pe-dma-window`, five results or six: well; how many are left; the greatest number of entries, 0x80000000, or in six 0x20 and 0; the pages; 0. Pages: 1 4 KiB, 2 64 KiB, 4 16 MiB, 8 32 MiB, 0x10 64 MiB, 0x20 128 MiB, 0x40 256 MiB, 0x80 16 GiB, 0x100 2 MiB; those that `pgsz` lets.
- `ibm,create-pe-dma-window` (…, power of the page, power of the window), four results: well, its table, its address in two halves. The first goes where the window of always is, the second in `dma64_win_addr`. A page that is not in the mask, or a window smaller than it, or with more than 2^32 - 1 entries: -3. None left, or no memory: -1.
- `ibm,remove-pe-dma-window` (table): only one of a bridge with `ddw` and in use. If it was the last and not that of always, that one comes back.
- `ibm,reset-pe-dma-window`: that of always, and only that.

Another number of arguments or results, a bridge that is not there or without `ddw`: -3.

## Distances

`ibm,associativity` says where a thing is: how many numbers follow, and they are.

**Form 2**, if it is agreed: one number, the node. In `/rtas`: `ibm,associativity-reference-points` 1; `ibm,max-associativity-domains` 1 and how many nodes; `ibm,numa-lookup-index-table`, how many and their numbers; `ibm,numa-distance-table`, how many bytes (32 bits) and all the distances, one byte each, by rows.

**Form 1**: four numbers, the last one the node. Two nodes share the numbers from 1 to L, by their distance: 10, four; 12 to 30, three; 32 to 60, two; 62 to 120, one; others none. All begin with their own node in every place; then by order, each one gives its first L numbers to those after it. Reference points 4, 3, 2, 1; greatest, 4 and four times how many nodes. With only one node, or in the versions up to 5.1: 0, 0, 0 and the node; reference points 4, 4, 2 (up to 5.0 only 4, 4), greatest 4, 0, 0, 0 and how many. A distance not given is 10 with itself and 20 with another.

With form 1 each node needs memory or a processor, and the distances must be the same both ways: `Memory-less/cpu-less nodes are not supported with FORM1 NUMA (node N)`, `Asymmetrical NUMA topologies aren't supported in the pSeries machine using FORM1 NUMA`; both end the machine, at the agreement.

A processor has one number more, last: its own. `ibm,associativity-lookup-arrays`, for the memory: how many nodes, how many numbers each, and them. Call 0x2ec gives those of a processor by pairs of 32 bits, R4 to R9, and -1 in the rest; another flag than 1 is -2, one that is not there -55.

## Who has the interrupts

`ic-mode`: `xics`, `xive`, `dual` (what there is if it is not said; in the versions up to 4.0, xics). Without Power ISA 3.0, `dual` is `xics` and `xive` cannot be: `XIVE-only machines require a POWER9 CPU`. In dual both exist and all the interrupts are taken in both; the one that works is that of the agreement, and before it, XICS. With KVM the kernel does it if it can, and only the one that works; `kernel_irqchip split mode not supported on pseries`.

Numbers: 0 to 0xfff, of one processor to another (only XIVE); 0x1000 the events of power, 0x1001 of plugging, 0x1100 the virtual bus (256), 0x1200 the lines of PCI (4 for each bridge), 0x1300 and on the messages. The messages of a device go together, in the first gap where they fit, and with the order "by itself" of `ibm,change-msi` also a multiple of how many they are. None left: `can't find a free N-IRQ block`.
