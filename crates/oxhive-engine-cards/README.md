# The network cards that are real chips

Each folder of `src` is a card, and `KINDS` has them all: `build.rs` makes the list. What is at the other end of the cable is not here, but in [oxhive-engine-net](../oxhive-engine-net/README.md); how a PCI function is written, in
[oxhive-engine-pci](../oxhive-engine-pci/README.md).

| Card | What it is | Options besides `mac` |
|---|---|---|
| `e1000` | Intel 82540EM, 82544GC and 82545EM | `model`, `extra_mac_registers`, `init-vet` |
| `e1000e` | Intel 82574L: two queues each way, five messages | `subsys_ven`, `subsys`, `init-vet` |
| `eepro100` | Intel PRO/100, thirteen of them | `model` |
| `igb` | Intel 82576: sixteen queues each way, ten messages, and eight virtual functions, each with two queues and three messages | `x-pcie-flr-init` |
| `ne2k_pci`, `ne2k_isa` | NE2000, on PCI and on ISA | |
| `pcnet` | AMD PCnet-PCI II | |
| `rtl8139` | Realtek 8139C+ | |
| `tulip` | DEC 21143 | |
| `vmxnet3` | That of VMware: up to eight queues each way, 25 messages | |

## What they have in common

| File | |
|---|---|
| `wire.rs` | A packet that goes, those that came and have no place yet, and whether there is a cable |
| `later.rs` | What is written in the memory of the guest goes at the end of the call |
| `eeprom.rs` | The memory of 64 words that is read by one wire, and that which can be written too |
| `intel.rs` | Registers, filters and descriptors that go out, of the gigabit cards of Intel |
| `ns8390.rs` | The chip of both NE2000 |
| `bench.rs` | A machine with one card, for tests |

## Rules for a card

1. **Every call begins with `Later::begin` and ends with one function, `end`**: what came goes to the guest, what the guest gave goes out, `Wire::listen` says if more is wanted, the pin and the timers are said, and `Later::end` writes the last of all. The base gives out what was said when the call has ended, so the guest is told after. The
   memory of the guest is the only thing that stays from a call that is done again, so nothing is written there before.
2. What a call gives back to the guest is not seen in its memory until the end of that call. A card whose descriptors say whose they are has to know which ones it has already used in it.
3. **A packet that the guest has no room for waits in `Wire::held`**, and no more are asked for. If the guest says when there is room, it is looked at then; if not, with a timer. One that would not fit even in an empty ring is lost, or those behind it would
   wait for ever.
4. One packet goes out at a time, and the next one is looked for when it has gone.
5. Lengths, chains and rings are of the guest: each has a limit in one call, and what is left goes on with a timer. Whose a descriptor is gets read before the rest of it, and the word that gives it back is written last.
6. `states/1.hex` is a state of version 1 that has to be read for ever.

## What is not here yet

`igb` and its virtual functions, `lance` of the Sparc machines, the programs of start of the cards, and moving packets without a copy. Packets are taken whole and with their sums done, although some of these cards could take them otherwise.
