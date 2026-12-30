# Between a board of ARM and a processor that is translated

Agreed on 30 December 2026 by who writes each side. The board and its devices are on one side (`oxhive-engine-boards`, `oxhive-engine-chips`) and the processors on the other (`oxhive-engine-cpu-arm64`, `oxhive-engine-translate`). Neither uses the other: the program joins them.

The first goal of both: the kernel of Debian for ARM64 up to its login in `-machine virt -cpu cortex-a57`, one processor and then four, without KVM and without a firmware.

## What the board gives

`Made::processors` has one `Processor` for each, with:

| | |
|---|---|
| `model` | By its name in `-cpu`, with what was written after it |
| `options` | `mp-affinity`, `has_el2`, `has_el3`, `psci-conduit` (0 nobody, 1 SMC, 2 HVC), `start-powered-off`, `rvbar`, `cntfrq`: with the names that they have in the original |
| `lines` | From which line of which device each of its interrupts comes |
| `sees` | New. Pieces of the physical addresses that are others for this processor: from where, how long, what is there instead (`Space` and address), and in which side of security. It is looked at when a page is found for the first time, so it costs nothing after that. It does not change while the machine runs |
| `first` | New. Where it starts in each reset if there is no firmware: its program counter, its first four registers and its exception level. Without it, it starts as the manual says, at `rvbar` |

## Interrupts that enter

The board joins them to a `Sink` of the processor. It is called from any thread and with the lock of a device held: it notes a bit, wakes the processor if it sleeps, takes its thread out of its region with a signal of the node if it runs, and returns. It waits for no lock of the processor. It is called only when the level changes, which the base already sees to.

| Number | Is |
|---:|---|
| 0, 1 | IRQ and FIQ. With GICv3 and one side of security, group 1 and group 0 |
| 2, 3 | Virtual IRQ and FIQ |
| 4, 5 | GICv3 with two sides: group 1 of the secure one, and of the other. **The processor** says if it is an IRQ or a FIQ, by where it is: so the controller has not to know when it changes level. Group 0 is always 1 |
| 6, 7 | The one that is high is an NMI, and the same of the virtual one |

They are levels. The processor looks at its bits when it comes out of a region and when it unmasks them. What of `HCR_EL2`, `SCR_EL3` and `PSTATE` counts for them is of the processor alone.

## Registers that are of a device

They are read and written with the `Door` of the thread, in `Space(4)`, 8 bytes, at

    processor << 22 | side << 20 | (op0 & 1) << 17 | op1 << 14 | CRn << 10 | CRm << 6 | op2 << 3

`side`: 0 not secure, 1 secure, 2 from EL3, 3 virtual. The processor has already decided that the access is allowed, and if it is to the real interface or to the virtual one.

- **GICv3**: `ICC_*`, `ICV_*`, `ICH_*`. A processor with GICv2 has none.
- **Timers**: a device of its own for each processor has the control and the comparison of the seven, `CNTVOFF_EL2`, and `CNTPOFF_EL2` as it counts at that moment (0 while the control of EL2 or EL3 has it off), wakes when it is time, and moves its lines to the controller. So a sleeping processor needs no clock, the tests move the time, and what travels is in one place.
- **The counter is not asked for there**: guests read it without rest. The processor works it out from the clock of the machine: `now * cntfrq / 10^9`, less the offset, that it keeps when it is written. The clock is one, `Clock::now`, that has no lock, so all of them read the same. `TVAL` is worked out by the processor too, from the count and `CVAL`. `CNTHCTL_EL2` is all of the processor.
- The timers have no sides: their `side` is always 0.

GICv2 has no registers of this kind: it is all in `sees`.

| Line of the controller | Moved by |
|---|---|
| 19, 20, 26, 27, 28, 29, 30 | The timers |
| 23 | The processor, when a counter of events overflows: `Processor::out`, new, a line of a device for it |
| 25 | The controller itself, for the hypervisor |

## Memory

- What is memory, where, and whether it is written, is given by `Machine::watch_memory`, as to KVM: it is told before whoever changes it goes on, and a piece lives while somebody has its `Lent`, so a processor lets go of the old one when none of its threads uses it. The descriptor of the file of a piece and its place in it, for a second mapping, are not given yet. What is in none of it goes by the `Door`, in pieces of 1, 2, 4 or 8 bytes; a pair is two. A flash is read as memory and written by the `Door`.
- An address where nobody is has to be an external abort in `virt`. The `Door` does not say it yet: it reads zeros. Nothing of the first goal needs it, but its answer will have to say it, for Linux tries addresses in some drivers and in ACPI.
- A device that writes over instructions tells nobody: in ARM the guest has to say it (`IC IVAU`), and the processor throws away by physical address what it had translated of there.
- What a processor writes in memory that a device lends (`Lent`) is noted for a move with `wrote`, or by the page.

## PSCI

`psci::call`, in the boards and without state, gets the first four registers and whether who asks runs instructions of 64 bits, and says what it does now: `Answer`, a number for `x0`; `Sleep`; `Off`, this one; `MachineOff`; `Restart`. The owner of the threads has the trait `Processors`: `power(affinity)` says how one is, and `start(affinity, at, context)` turns it on and says how it was, all in one step, so that of two that ask for the same one only one hears that it was off. The processor calls it when it does the instruction of `psci-conduit`; with another one it does what the manual says. The same function is for each board that has PSCI, and with KVM nobody calls it: there the kernel answers.

## Sleep and restart

- `WFI` sleeps while bits 0 to 7 are all low, masked or not. The order is: say that it sleeps, look at the bits again, sleep. Whoever raises one sets the bit first, and then looks at whether it sleeps.
- There is a thread for each processor. `WFE` may return at once. `SEV` is between processors, and no device takes part.
- A restart: all the processors stop outside of a region; `Machine::reset_all`; what is in memory at the beginning (`Made::begins`, `Made::chance`) is put again; each one gets its first registers; they go.

## What the board has to know of a model before it is made

The first model is `cortex-a57` without EL2 and EL3; then `max`. One function of the models, by the name in `-cpu`: how the tree calls it (`arm,cortex-a57`), if it has the 64 bits, EL2, EL3 and counters of events, how many bits of physical address (they decide what fits above 4 GiB), and how many of priority and how many lists its interface of the GIC has. It says what the model has; what the board takes away goes in `options`. All the rest Linux reads in its registers, and it is not in the tree.

## Who writes what

| Board | Processor |
|---|---|
| `virt` with GICv2, its tree and its start without firmware; the timers; `psci::call`; then GICv3 and its ITS | Levels, tables of pages, exceptions, registers of identity; the `Sink`; the counter; sleep; the threads and `-accel tcg` |
| A test with a processor that is made up: it takes an interrupt of the timer by each of the two controllers | A test with a machine that is made up: memory, a serial port and one line |
