# The engine of the machines

The program that runs each machine, in Rust and ours, in the place of QEMU. There is this design, the inventory, the measures, and of the program its base and a serial port.
What QEMU has is all in the scope: every architecture, every device, every machine. The order says what goes first, never what stays out.

## What it has to do, before anything else

1. **Every test of QEMU passes**, run as it is against our program. They are counted always over all of them: [the inventory](engine-specs/TESTS.md).
2. **It spends less than QEMU**: memory and processor.
3. **It is faster than QEMU.** Not the same: faster.
4. **None of it is GPL.** How that is kept: [who read what](engine-specs/RECORD.md).

2 and 3 weigh the same. A part that spends more or is slower is not finished, and work on it goes on. If something else of this page goes against
one of the four, the four win, and it is said here with its measure.

`packaging/engine/against.py` decides 2 and 3: the same machine that Oxhive starts, with both engines by turns in the same computer. It fails
unless ours is better with 95 % of certainty, so chance does not decide, and it says every figure also when it is bad.

Two limits of what can be asked, said now and not later:

- What the processor runs by itself under KVM is the same in both. There what counts is how many times it comes out to the engine and how long each one takes.
- The speed of a big read is that of the drive if the drive is slower than both engines. Such a figure cannot be better in ours, and
  `against.py` would say *not proved*. For those the disk is one that answers at once, so that what is measured is the engine.

## How it is divided

So that many can write at the same time without touching the same files:

| Crate | What it has | Waits for |
|---|---|---|
| `oxhive-engine-base` | The words that all the rest speak: device, line, clock, memory of the guest, state, request. Small, and it hardly changes | Nothing. **It is the first** |
| `oxhive-engine-chips` | Serial, clock, timers, interrupts, keyboard, floppy, parallel, DMA | base |
| `oxhive-engine-pci` | The PCI bus, bridges, MSI, PCIe, and the host bridges | base |
| `oxhive-engine-virtio` | The queues, its PCI and MMIO forms, and each device | base; pci only to join them |
| `oxhive-engine-drives` | IDE, AHCI, NVMe, SCSI, SD, flash | base; `oxhive-blocks` only to join them |
| `oxhive-engine-usb`, `-cards`, `-screen`, `-sound`, `-tpm` | Each family: controllers and devices | base |
| `oxhive-engine-tables` | ACPI, SMBIOS, device trees, what is given to the firmware | Nothing |
| `oxhive-engine-talk` | QMP, HMP, the command line, qtest, the character devices | base |
| `oxhive-engine-kvm` | The processors with KVM, their models, the interrupts of the kernel | base |
| `oxhive-engine-translate` | Translation: the language in between, what makes it quicker, and what writes it for each processor of a node | Nothing |
| `oxhive-engine-cpu-NAME` | Each emulated architecture | translate, for its joint only |
| `oxhive-engine-boards` | Each machine: which parts it has and where | what each one uses |
| `oxhive-engine-move` | Moves, sleep, points to go back to | base |
| `oxhive-engine` | The program | all |

A device is one folder: `src/NAME/mod.rs`, its tests and its fuzz target. **Nobody writes it in a list**: the build looks at the folders and makes the list. The same goes for machines
and architectures. So two writers never meet in a file, but for `base`, which only changes with a note to all of them.

**Only what a machine has is loaded.** The list has, of each device, a name, its options and how to make one. What a machine does not ask for takes no memory but its code in the file, which the
kernel does not read. A guest cannot reach it: there is no object of it, no port and no address. The walls of the process are those of what it
has: without a network card there is no permission for a tap. The emulated architectures are programs apart (`oxhive-engine-ARCH`), so that nobody carries the translators.

## How a device is written

This is the rule that decides the rest. Several of the improvements below exist only if every device keeps it, from the first one.

1. **All that a guest can notice of a device is in its `State`**: plain data, without references, handles, threads or times of the node.
2. **It has nothing else** but what it was made with (`Setup`, which never changes) and what can be worked out again from both.
3. **It reaches nothing by itself.** The clock, its lines, the memory of the guest and the outside come in `Cx`, at each call. A device
   opens no file, makes no thread and asks nobody the time.
4. **What it asks outside is counted.** Each request has a number, and stays in the `State` until its answer has been seen by the guest. When a state is put back, what was
   asked and had no answer is asked again.
5. **Its state has a version from the first day.** A newer engine reads the older ones. An older one refuses a newer state before it touches anything.
6. **Nothing that a guest does ends the engine.** A number out of place is answered as the hardware would. If a program error remains (a panic), it ends that device and not the machine.

What it looks like, and how one is written, step by step: [the page of the base](../crates/oxhive-engine-base/README.md). In short:

```rust
pub trait Device: Send + Sized + 'static {
    const NAME: &'static str;
    type Setup: Clone + Send;         // what it is made with; it never changes
    type State: State;                // plain data, with a version

    fn state(&mut self) -> &mut Self::State;
    fn check(&self, state: &Self::State) -> Result<(), Refused>;
    /// The state was put there: it says its lines, timers, places and requests again.
    fn resume(&mut self, cx: &mut Cx);
    fn reset(&mut self, why: Reset, cx: &mut Cx);
    fn read(&mut self, place: Place, size: Size, cx: &mut Cx) -> u64;
    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut Cx);
    fn line(&mut self, line: u16, high: bool, cx: &mut Cx) {}
    fn due(&mut self, timer: u16, cx: &mut Cx) {}
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx) {}
    // and new, setup, shape: how it is made and what is seen of it
}
```

**A call is done whole or not at all.** What a device asks of `Cx` happens when the call returns, and then its state is copied. If it panics, the copy takes its place, and the call is done once more; if it panics again it is left out. So starting again
needs no record of what entered since some moment, and it is the same path as going to another engine: `resume`.

**No device ever calls another one.** What one does to another (a line) stays in the inbox of the other, in its order, and is read before anything else enters it. So two of them never wait for each other, although each has its own lock.

### The example: a serial port

[`oxhive-engine-chips/src/serial`](../crates/oxhive-engine-chips/src/serial/mod.rs). Its `State` is what the data sheet of the 16550 says, the time when the guest is told of letters that wait, the letter that is going out, and the numbers of its three
requests: that letter, *whatever comes*, and *the signals of the modem when they change*.

- A write to the data register asks for the letter to be written. If the outside takes it at once, there is room again when the write returns; else the letter stays in the state, and the port tells the guest when its answer comes.
- Its state put in another engine asks again for that letter, listens again, and sets its line and its timer.
- A letter that had come out just before its answer was noted comes out twice. For a console that is allowed and written there. **Each device says which of the two it chooses, twice or never**, and why the guest cannot be harmed.

What each kind chooses:

| Requests | If it is not known whether they were done |
|---|---|
| Reading and writing a disk, flushing, giving space back | Again. The same bytes in the same place give the same disk, and a guest never sends two writes of the same place without waiting for the first one, or it already accepts any order |
| Writing at the end of a zone, atomic operations between several machines (reservations) | Never blindly: it is looked at first |
| Packets of the network | Never again: a lost packet is something that every network has |
| Letters of a console, sound, movements of a mouse | Again |
| A command of a TPM | Never again: it is looked at with the TPM, and if it is not known the guest is told that it failed |

### Laws

`oxhive-engine-base` has a trial that any device goes through with one line, `laws::<Serial>()`. It makes up thousands of orders of reads, writes, lines, times and answers, from the bytes of a fuzzer, and looks at whether:

- taking the state and putting it in a new device, at any point and also with requests under way, gives one that nobody can tell from the first;
- a state goes through its bytes and comes back the same, and the states of earlier versions, kept in the repository, are still read;
- bytes that are not a state, or that are of a newer one, are refused without a change;
- a reset gives the same as a new one, but for what the data sheet says that survives;
- a panic at any point where it looks outside is not noticed by the guest;
- all that it writes in the memory of the guest, or in the one that it brings, is marked, so that a machine that moves takes it to the other side;
- it writes in no other memory of its own that whoever moves the machine does not know of;
- nothing else panics, also with a state that somebody changed.

That is besides the tests of QEMU, which do not look at any of this for most devices.

### Quick devices

For a disk or a card, a call and an answer for each request would be slow. Its queues are served by a thread of their own that reads them in batches, without going through the processors:

- The kernel wakes that thread when the guest rings (`ioeventfd`), and gives the interrupt by itself (`irqfd`). The processor of the guest does not wait.
- The rule is the same. The place in each queue is in the memory of the guest, as VirtIO wants. What is under way is in a small page of memory, a line for each request, which is written before it is asked and
  crossed out after the guest can see its answer. If the thread dies at any point, another one reads that page and asks again for what is not crossed out.
- Taking the state does not wait for the requests under way: they go in it.

## Threads and processes

**What there is.** One thread for each processor of the machine, one for control (QMP, the slow chips, the timers), and those of the queues: they begin as one, and more are made when it does not rest and there is something to divide,
and go away when they are not needed. Nobody has to choose a number.

**Without a lock for everything.** Each device has its own. Finding whose an address is takes no lock: the table is replaced whole when it changes.

**Walls inside.** What is measured first, and decides: how much a process apart costs (its private memory, its tables and what the kernel keeps for it) and what a request costs more. Three degrees, from least to most:

| | What a device that is taken over by its guest reaches | Cost |
|---|---|---|
| A thread of the engine | Everything that the engine has. But the engine is in Rust, without `unsafe` in the devices, so the way in that QEMU has given most of the times, writing out of place, is not there | None |
| A process of its own, with the memory of the guest | The memory of the guest and its own disk or card. Not those of the others, nor control, nor KVM | One process. The way of a request is the same as with a thread, because the kernel wakes both the same |
| A process of its own, without that memory | Its own disk or card, and the bytes that it was given | The bytes are copied, or the guest puts them in one place |

The second is what `vhost-user` does, and crosvm for all its devices. In the third the memory has to be out of reach some way:

- **A copy by whoever has it.** For a network card with packets of 1500 bytes it is little, and the kernel copies them anyway. For a disk with reads of 1 MiB it is not.
- **A place that is shared, chosen by the guest.** Linux can be told to pass everything by one area (`swiotlb=force`, with the VirtIO bit that asks for it). Only that area is in the process. It costs a copy inside the guest and that area of its memory, and Windows does not know how.
- **A virtual IOMMU.** The guest says what each device may see. Putting each page in and out of a process for each request costs more than copying it, so it only serves for buffers that stay.

**The choice**: the engine is made so that the same device, without a change, runs in any of the three. The default is one process for everything that touches the outside of the machine (network and disks) and another one for the processors, if the
measure says that it fits; else threads, and then what is lost is said here. The third is for whoever asks for it, for each card.

## The budget

The figures to beat are those of the QEMU 10.0 of Debian 13 with the same machine: [below](#what-qemu-spends). For each part of ours:

- **A device spends what its state takes.** A chip, less than 1 KiB. A queue, what it has under way.
- **No buffers for later.** What is not used is given back at once, and what is under way has a limit.
- **Nothing wakes up by itself.** A machine at rest wakes the engine only for what its guest asked for. No timer that repeats, unless its guest set it and looks at it.
- **What nobody asked for is not made.** No screen in memory of the engine if nobody looks at it.
- **The firmware is there once for the whole computer.** A machine keeps a copy of its firmware, about 3.5 MiB for UEFI, so that nothing happens to it if somebody writes in the file or cuts it. If the file is in memory (`memfd`) and
  sealed against being written, cut and made longer, and against taking off the seals, the engine shares it instead. It asks the kernel for the seals, and does not believe whoever gives the file.

  *To do in Oxhive, when it starts this engine*: make one of those files for each different firmware, look at its sum when it is made, give it to every machine, and make a new one when the package changes. The machines that are on
  keep theirs.

## What QEMU spends

QEMU 10.0.13 of Debian 13 with the machine that Oxhive starts: q35, 2 processors, 1 GiB, a disk and a network card of VirtIO, KVM. Measured by `packaging/engine/against.py` in computers of GitHub, which are machines themselves: the figures of time are higher than in a real computer, and only serve against others
of the same computer. Each cell is the median of five and half of what goes from the least to the most. Nothing was measured yet with ours.

| | EPYC 7763 | Xeon 8573C | Xeon 6975P-C |
|---|---:|---:|---:|
| From the start of the process to its first answer by QMP, ms | 29 ±8 % | 27.2 ±8 % | 24.2 ±7 % |
| From the start of the process to the first program of the guest, ms | 1,164 ±3 % | 1,076 ±3 % | 1,122 ±2 % |
| Memory at rest, without that of the guest: PSS, MiB | 66.4 ±0 % | 66.2 ±0 % | 66.2 ±0 % |
| The same, private, MiB | 65.3 ±0 % | 65.2 ±0 % | 65.2 ±0 % |
| What the kernel keeps for it (tables, KVM, stacks), MiB | 1.79 ±3 % | 1.8 ±0 % | 1.84 ±1 % |
| Of that, tables of pages, MiB | 0.883 ±2 % | 0.895 ±2 % | 0.906 ±2 % |
| Threads | 7 ±0 % | 7 ±0 % | 7 ±0 % |
| Processor at rest, thousandths of one | 7.67 ±7 % | 5.31 ±2 % | 11.2 ±13 % |
| One read of a register of the serial port, ns | 11,591 ±8 % | 10,280 ±7 % | 14,247 ±8 % |
| One read of a register of the clock, ns | 11,599 ±9 % | 10,299 ±7 % | 14,323 ±8 % |
| One read of the configuration of PCI, ns | 9,705 ±11 % | 9,957 ±8 % | 14,151 ±8 % |
| Disk, one read of 4 KiB at a time: delay, us | 220 ±2 % | 249 ±1 % | 134 ±1 % |
| Disk, one write of 4 KiB at a time: delay, us | 168 ±2 % | 202 ±1 % | 72.7 ±1 % |
| Disk, reads of 4 KiB, 32 at once, per second | 19,688 ±0 % | 18,705 ±1 % | 85,444 ±1 % |
| Disk, writes of 4 KiB, 32 at once, per second | 9,507 ±8 % | 6,412 ±1 % | 42,455 ±1 % |
| Disk, reads of 1 MiB, 4 at once, MB/s | 440 ±0 % | 250 ±0 % | 615 ±1 % |
| Disk, writes of 1 MiB, 4 at once, MB/s | 441 ±0 % | 249 ±1 % | 288 ±3 % |
| Disk, processor of the whole machine for each read of 4 KiB, 32 at once, us | 73.5 ±1 % | 69.5 ±1 % | 39.2 ±1 % |
| Disk, processor of the whole machine for each write of 4 KiB, 32 at once, us | 244 ±3 % | 217 ±1 % | 74.1 ±2 % |
| Memory after working, without that of the guest: PSS, MiB | 66.7 ±0 % | 67.2 ±1 % | 67.1 ±1 % |
| The most threads while it works | 40 ±10 % | 62 ±25 % | 49 ±31 % |
| Network, there and back: delay, us | 117 ±4 % | 67.7 ±7 % | 42.5 ±11 % |
| Processor of the whole machine for each trip, us | 312 ±4 % | 179 ±5 % | 108 ±4 % |
| Network, out of the machine, MB/s | 3,065 ±10 % | 3,711 ±4 % | 5,019 ±5 % |
| Network, into the machine, MB/s | 2,813 ±28 % | 3,062 ±10 % | 3,256 ±5 % |
| Processor of the whole machine for each GB that goes out, ms | 730 ±13 % | 582 ±4 % | 438 ±7 % |
| The same for each GB that comes in, ms | 871 ±60 % | 777 ±23 % | 873 ±8 % |
| Move of a machine at rest: time stopped, ms | 17.5 ±9 % | 21.1 ±29 % | 10.6 ±3 % |
| Move of a machine at rest: from the beginning to the end, ms | 139 ±6 % | 135 ±5 % | 107 ±6 % |
| Move of one that writes in its memory (100 MiB/s): time stopped, ms | 45 ±46 % | 25.6 ±75 % | 42.6 ±14 % |
| Many machines at rest: memory of the engine for each, PSS, MiB | 36.9 ±0 % | 36.9 ±0 % | 36.9 ±0 % |
| The same, private, MiB | 36.2 ±0 % | 36.2 ±0 % | 36.2 ±0 % |
| What the kernel keeps for each, MiB | 1.66 ±0 % | 1.67 ±0 % | 1.7 ±0 % |
| Many machines at rest: processor for each, thousandths of one | 8.46 ±3 % | 7.39 ±5 % | 9.25 ±7 % |
| Many machines started at once: until the last one is up, ms | 24,206 ±4 % | 19,579 ±1 % | 20,593 ±8 % |
| ARM translated: from the start of the process to the first program, ms | 2,596 ±2 % | 2,542 ±4 % | 1,811 ±1 % |
| ARM translated: memory after working, without that of the guest, PSS, MiB | 129 ±1 % | 131 ±1 % | 131 ±1 % |
| ARM translated: sums of whole numbers, per second | 388 M ±1 % | 394 M ±1 % | 531 M ±0 % |
| ARM translated: sums of floating point, per second | 48 M ±1 % | 52 M ±2 % | 77.7 M ±1 % |
| ARM translated: elements of vectors, per second | 50.1 M ±1 % | 60.3 M ±2 % | 79.9 M ±1 % |
| ARM translated: reads all over the memory, per second | 65.9 M ±5 % | 92.5 M ±7 % | 91.6 M ±3 % |
| ARM translated: decisions, per second | 98.2 M ±0 % | 93.7 M ±0 % | 126 M ±1 % |
| ARM translated: calls to the system, per second | 233,120 ±2 % | 265,055 ±1 % | 372,228 ±2 % |
| ARM translated: new pages, per second | 45,748 ±3 % | 52,512 ±1 % | 71,485 ±2 % |

With the same disk in the memory of the computer, so that it is the engine that is measured and not the drive (Xeon 8573C, ten times):

| | |
|---|---:|
| one read of 4 KiB at a time: delay, us | 60.4 ±3 % |
| one write of 4 KiB at a time: delay, us | 62.8 ±3 % |
| reads of 4 KiB, 32 at once, per second | 161,259 ±9 % |
| writes of 4 KiB, 32 at once, per second | 148,824 ±5 % |
| reads of 1 MiB, 4 at once, MB/s | 8,706 ±2 % |
| writes of 1 MiB, 4 at once, MB/s | 5,162 ±1 % |
| processor of the whole machine for each read of 4 KiB, 32 at once, us | 21.6 ±8 % |
| processor of the whole machine for each write of 4 KiB, 32 at once, us | 23 ±4 % |
| Exits from the guest at rest, per second | 49.7 ±6 % |

**How many turns.** The same disk in memory, QEMU against itself thirty times in a Xeon 6975P-C: 37 and 33 us of delay in a read and a write, 223,000 and 206,000 per second, 15.9 and 16.6 us of processor each.
Each start of the machine gives something else, by 4 to 8 % (one standard deviation), and taking the two of the same turn together does not help. So the limits of a comparison are, for 95 of each 100:

| | 5 turns | 30 turns | 60 turns |
|---|---|---|---|
| Per second, 32 at once | ±5 to 9 % | ±2 to 4 % | ±2 % |
| Processor of each one | ±4 to 8 % | ±2 to 3 % | ±1 to 2 % |
| Delay of one at a time | ±13 to 14 % | ±3 to 6 % | ±2 to 3 % |

A real gain of 5 % was told by 30 turns 96 of each 100 times in writes per second and 53 in reads; so **what is said of this disk is said with 60** (`--turns 60 --parts ram`), some 50 minutes, and never with five.

What is not here: the exits at rest in the first table, whose counter did not work yet then, and the copies of the ARM machine, which the compiler had thrown away. The many machines are 40, of 256 MiB each; started at once in 4 processors, that figure is of a computer that is full.

## Emulated processors

Most of the architectures of QEMU need this: the guest's program is translated to that of the node. It is where being faster than QEMU is hardest, because its translator is the
work of twenty years. No figure is promised. What can be done, in the order in which it would be tried and measured:

1. **What QEMU has and is free** is taken over: the language in between, its optimiser and what writes for each processor of a node are mostly under MIT (what writes for ARM64 is not). That is the beginning, and no better than the same.
2. **Floating point by the processor of the node.** QEMU does much of it by program to be exact in every flag. The node can do it and be asked for the flags only when the guest reads them; the odd cases go to the exact program (Berkeley SoftFloat, free).
3. **The memory of the guest by the tables of the node**, instead of looking up each address by program: the processor finds most of them, and a fault says when it does not.
4. **Whole ways and not pieces.** What runs often is translated again, with what follows it, by a thread that has time, with more registers kept and what is not used left out.
5. **What was translated is kept**, for the next start of the same system, with the sum of what it came from.
6. **Vectors and encryption** one to one with those of the node, where they have the same meaning. Our [changes for ARM](../packaging/qemu/README.md) already showed what is there.

For each architecture, the description of its instructions: from the public and free ones where there are (the models in Sail of RISC-V, ARM and others; their licences are looked at one by one), and by two hands where there is not. The programs of `tests/tcg` judge, and besides them,
running the same instructions in a real processor, or in QEMU, and comparing.

The first one is **RISC-V**: a small, public and free description. **Xtensa** is free in QEMU itself and can go beside it. ARM is the one that Oxhive needs, and goes right after the way has been proved.

## What QEMU does not have

Accepted by the user on 29 December 2026: they are part of the engine. The first three go first. *Who does it* comes from a short search on that day
([QEMU](https://www.qemu.org/docs/master/devel/migration/CPR.html), [crosvm](https://chromium.googlesource.com/crosvm/crosvm/+/refs/heads/main/ARCHITECTURE.md), [Firecracker](https://github.com/firecracker-microvm/firecracker/blob/main/docs/snapshotting/snapshot-support.md), [Kani](https://aws.amazon.com/blogs/opensource/how-open-source-projects-are-using-kani-to-write-better-software-in-rust/),
[KRR](https://www.usenix.org/conference/osdi25/presentation/zhang-tianren), [Samsara](https://usenix.org/system/files/conference/atc16/atc16_paper-ren.pdf)) and, for what has a `°`, only from what is generally known of those products, not looked up. Nothing here claims to be the first.

| | What it gives | What it costs | What it needs | How it is proved | Who does it |
|---|---|---|---|---|---|
| **A device that fails starts again by itself** | A fault in a card does not turn a machine off | For chips, a copy of the state after each call: its size again, and some ns. For queues, the page of what is under way | The rules above | A panic put in any place of any device while a guest writes and checks what it wrote; the process of a queue killed thousands of times: nothing lost, nothing twice | crosvm and QEMU go on if a `vhost-user` process is started again by somebody. Of the devices inside we found nobody ° |
| **Going back to any moment of the last minutes**, with memory and disks | An update that goes wrong, or somebody who enters: back to before it | Memory: what the machine changes in that time, kept on a drive, with a limit that its owner sets. Time: each page is copied the first time that it changes after each point. It has to be measured with machines that write a lot, where it may cost more than is allowed; then the points go further apart, and the page says it | A point of the disks at the same instant (below). The guest is told that it went back | A guest that writes the same number in memory and disk, taken back to a hundred moments: both always agree | VMware and others have snapshots with memory, made by hand. Research systems and debuggers go back continuously ° |
| **Why it is slow** | Which part of the time of a machine is waiting for a processor, for its disk, for the network, for exits, without anything inside it | Two readings of a counter for each exit, and one line for each request | Nothing of the guest | Against a drive with a delay put on purpose, a node that is full and a limited network: it has to name each one. Cost with and without it | VMware (`esxtop`) and Hyper-V have much of it. QEMU gives counters, and nobody joins them ° |
| **Each device apart** | What is above in *Threads and processes* | There | There | A device that is made to do harm tries to reach what is not its own, as `examples/escape.rs` | crosvm, with all the memory of the guest in each one |
| **Replicated disks without steps between** | A request goes from the queue to the network of the nodes without another process and its two changes | Less than now. But the faults of that code reach the engine, so it goes in the process of the queues and not in the one of the processors | `oxhive-blocks` and `oxhive-store` as libraries | Its delay against today's way, by turns | Ceph (librbd) does it inside QEMU; Nutanix and VMware have ways of their own ° |
| **The engine replaced under a running machine** | A security correction without turning off nor moving anything | Nothing until it is done; then a pause to be measured | The state of all the devices; the memory in a file without a name that goes from one program to the other; KVM opened again | A guest that counts time and writes, with a hundred replacements in a row, also between two versions | QEMU has it since 10.0 (`cpr-transfer`) for virtual devices; Cloud Hypervisor between corrections of its long-lived versions. **It is not new; ours has it from the first device** |
| **Moves that always end** | No move is given up | The machine goes slower, only at the end and only what writes. It says how much | The pages that each processor changes, which KVM tells apart (*dirty ring*) | Guests that write faster than the network: all end, with their pause and what they lost | QEMU has a limit for each processor (`dirty-limit`) and `postcopy`, which always ends but leaves the machine in two nodes meanwhile ° |
| **Only what a machine has is loaded** | Fewer doors | Less than now | Nothing | What the process maps and may call, listed for each machine | Firecracker and Cloud Hypervisor, by having few devices; QEMU in part, with modules ° |
| **A record of the last seconds before a fault** | To see a fault of a device again | What enters each device in a ring in memory, of a size that is set | The rules above | A fault found by the fuzzer is recorded, and gives the same in another computer | See below |
| **An instant copy of a running machine** | Ten machines like this one, now | The memory is one until one of them writes; then a page at a time | Another identity: generation number, addresses, name, keys (branch `back-in-time`). A guest without a driver for it has the same random numbers in both | Copies that write different things, and that never see those of another | Firecracker, from a file; others over it. For us, with any system |
| **An idle machine leaves the memory** | Room for others | The time to come back, which is that of reading what it needs. The first answer is late | Its owner turns it on. A clock that jumps, and connections of its own that end | A machine that is called by a packet, by a person and by its clock; how long each takes | Services over Firecracker do it with theirs; we found nobody for any machine ° |
| **Memory that is not touched is compressed** | The same | Processor when it is touched again, with a limit: over it, it stops | Nothing: Linux does it for the engine if it is told which (`memory.reclaim`, `zswap`). The guest's own way (giving it back) goes first. Never the same page for two machines: that tells one what the other has | Delay of a machine that wakes, and of its neighbours | VMware and Hyper-V. With QEMU, by hand ° |
| **Threads that fit themselves** | Nobody chooses numbers | Watching: it has to be next to nothing | Nothing | Against each fixed number, by turns: never worse than the best one by more than the spread | VMware in part. In QEMU they are chosen (`iothread`, and since 9.0 the queues of each one) ° |
| **Proofs by machine** | For every possible input and not only those tried: that the reading of a queue, of a descriptor or of a table never goes out of place | Nothing when it runs. Hours of a computer in the checks | Small functions, which the rules above already give | The proof fails if a check is taken out on purpose | Firecracker, with Kani, for queues and for the limits of the network |

**The record is not a repetition of the machine.** With KVM, a machine with several processors cannot be made to go again the same way: in which order they saw each other's memory is written nowhere. Research has done it at a high
cost (SMP-ReVirt, Samsara) or only for the kernel of the guest (KRR, 2025). What is exact here is **each device by itself**, because all that enters it is known. So it is called a record of the devices. It has data of the guest in it (what is written to a disk, what is typed):
it stays in memory, and it is only written on the drive if the owner of that machine said yes, without the contents unless they said that too.

### Proposed besides

Not accepted by anybody yet:

- **Starting from a machine that already started.** The firmware does the same for each machine of the same kind. A state taken after it, kept for each shape of machine and version of the firmware, takes it out of the time to start. Firecracker does it with whole systems. With Secure Boot and a TPM it has to be measured again, so not there.
- **A machine that its node cannot read** (SEV-SNP of AMD, TDX of Intel). QEMU and Cloud Hypervisor have it. The rules above already say what each device may see, which is what such a machine asks for. It needs those processors to try it, and we have none.
- **The state as something that a person can read.** `oxhive-engine show FILE` says what each device of a machine that sleeps was doing. It comes with the names of the state.

None of what was accepted was found to be impossible or against the four. **Going back in time is the one at risk**, by the memory that is copied: its first measure comes before its first use, in the part 3.

## The state, moves and QEMU

**Ours.** Each device gives its name, its version, and each field with its name and its kind. Whoever reads refuses what it does not know, unless the field says that it may be left out. The memory goes first while the machine runs, by several connections; then the states. The same
format serves for sleeping, moving, replacing the engine, copying and going back.

**From a QEMU that runs to ours.** It could be done: what QEMU sends carries a description of all its fields, and the machines that Oxhive makes have some twenty kinds of devices. But a field with another meaning would not be noticed until the guest fails days later, with its data. It would take
a trial for each device and version, for something that is used once for each machine. **The judgement: no, for now.** Their disks and variables serve as they are, so a machine passes to ours the next time that it is turned off, and it is told which are waiting. The first image comes out with ours, so nobody who begins with it has a QEMU to come from.

**What an installed system sees** does not change: the same places in PCI, the same numbers, the same tables of ACPI. The tests of QEMU compare those tables byte by byte, and Windows would ask to be activated again if they changed.

**The tests of moves** of QEMU use its command line and its orders, and are the same program at both ends, so our format passes them. Those that read the format itself (`analyze-migration.py`, `vmstate-static-checker.py`) ask for its description at the end: ours carries one of the same form.

## With the disks

`oxhive-blocks` has everything from a request to the bytes on a drive. The engine has everything from the guest to the request. Between them, this and no more:

```rust
/// A disk that is open. Each queue of the guest has a lane of its own, so that they do not wait for one another.
pub trait Disk: Send + Sync {
    fn shape(&self) -> Shape;                     // size, blocks, what it can give back, most of each thing
    fn lane(&self) -> Result<Box<dyn Lane>>;
    /// A point of all that has been answered until now. What is under way may be in it or not: it will be asked again.
    fn point(&self) -> Result<Point>;
    fn back_to(&self, point: Point) -> Result<()>;
    /// Lets go of the disk so that another program has it, and takes it back. In between nothing is written.
    fn let_go(&self) -> Result<()>;
    fn take_back(&self) -> Result<()>;
}

pub trait Lane: Send {
    /// Never waits. Buffers are pieces of the memory of the guest, and stay lent until their answer.
    fn ask(&mut self, requests: &mut Vec<Request>);
    fn answers(&mut self, out: &mut Vec<(Ask, io::Result<()>)>);
    /// To sleep until there is an answer.
    fn bell(&self) -> BorrowedFd<'_>;
}
```

- `Request` is read, write, flush, zero, give back, with its place, its buffers, its number and whether it has to be safe before its answer (FUA).
- A flush covers all that was answered before it was asked for, in any lane.
- The points of several disks are taken with the processors stopped, so they are of the same instant.
- The orders of QMP about disks (`blockdev-add`, `drive-mirror`...) are of `oxhive-blocks`, which takes them as JSON with `fn order(&self, name: &str, arguments: Value) -> Result<Value>` and tells its events the same way. The engine passes them without looking.

## Different on purpose

What ours does in another way than QEMU because it is better, proved by a test of ours. A test of QEMU that fails only for one of these is counted apart, never as passed. The ones of the disks are in [BLOCKS.md](BLOCKS.md#different-on-purpose).

| What | QEMU | Ours, and why it is better | Its proof | What else changes |
|---|---|---|---|---|
| QMP: a number that is too large to exist, as `1E400` | Takes it as infinite, and writes `inf` where it gives it back (in `id`), which is not JSON: whoever reads that answer cannot | Refuses that order with an error that says which number it is, and does not carry it out. The next order is answered as always | `a_number_too_large_is_refused` | Nothing: all the numbers that JSON and 64 bits can say are answered the same. `qmp-test/protocol` and the 1,887 cases of `qmp-cmd-test` pass with it, and JSON has no way to write an infinite number, so nobody can mean one |
| i440FX: the lock of the memory of SMM (bit 4 of the register 0x72) | Does nothing: the memory where the firmware keeps its most protected code can be opened again by any program of the guest with access to the ports | Works as the datasheet of the 82441FX says: that memory closes, and does not open again until the machine is reset. Q35 does the same, in QEMU too | `the_lock_of_the_memory_of_smm_holds_until_a_reset`, `what_is_locked_stays_locked` | Nothing that is known: no qtest writes that bit in `pc`. A machine that comes from QEMU goes on with the register as it was; if the bit was on, the lock holds from its next write on. No firmware for `pc` is known that locks and then writes again |
| Tables of ARM `virt` with `gic-version=3,its=off` | Tells a system that there is an ITS, at an address where there is nothing | Does not tell it: a system that believes the tables speaks to a chip that is there | `packaging/engine/tables.py`, case `virt-v3-its`, reads the tables of both | Nothing: the rest of that table and all the others are the same, byte by byte |
| Tables of `q35` with `cxl=on` and a window in high memory | Gives, among the ranges of the first bus, one under 4 GiB that ends before it begins | Leaves that range out: it has nothing in it, and a system has to look for what it means | `packaging/engine/tables.py`, case `q35-cxl` | Nothing: the ranges that have something are the same and in the same order |
| A machine that comes from another computer (`-incoming`), if the way breaks at the change of side | Runs as soon as it has all of it, without asking whether the other one let go. If the last of it did not come, the program ends | Each one runs it only when the other has said so. If one of them cannot know, it keeps the machine whole and stopped, does not end, and says that `cont` has it go on there | `it_never_runs_in_both_wherever_the_way_breaks` | Whoever moves it has to look at both if the way breaks in that moment, and say `cont` to one |
| A move to a file, `file:PATH` | Writes over what was there from the beginning on: if it fails half way, neither is there | The file has its name when it is whole and on the drive | `one_that_cannot_be_written_goes_on` | It needs room for both while it is written. With `offset=` it is as in QEMU |

## The parts

Each one ends in something that runs, with its tests. **The first image waits for all of them.** What each has of the tests of QEMU, over all of them, is in [the inventory](engine-specs/TESTS.md), written by a program.

| | What there is at the end | Waits for | At the same time |
|---|---|---|---|
| 1. The disk tools | Ours in place of `qemu-img`, `qemu-io`, `qemu-nbd` and the storage daemon | Nothing: branch `own-blocks` | With everything |
| 2. The ground | `base`, the qtest protocol, QMP and the command line: a machine with nothing (`-machine none`) that answers | `base` first, some days before the rest | Talk, base and tables: three writers |
| 3. A Linux that starts | q35 and i440fx with KVM, chips, PCI, `virtio-blk`, `virtio-net`, serial, SeaBIOS. **The three improvements that go first, and the first comparison with QEMU** | 2 to join them. Each device, only for `base` | One writer for each family of chips, one for PCI, one for the queues, one for each VirtIO device, one for KVM and one for the models of processors |
| 4. All that Oxhive gives to a machine | UEFI and Secure Boot, TPM, AHCI, CD, USB, the screen by VNC, sound, balloon, memory and processors added while it runs, cards of the node (VFIO), the firewall's networks | 3 | One for each |
| 5. Moves, sleep, copies, replacing the engine | What Oxhive does today with them, and what is accepted above | 3, and the states of 4 | One for the memory, one for the format, one for the orders |
| 6. Windows and what comes from others | The helps for Hyper-V, `pvscsi`, `vmxnet3`, `e1000`, `e1000e` | 4 | One for each |
| 7. Translation | RISC-V and Xtensa from beginning to end, then ARM of 32 and 64 bits, then x86 | Nothing to begin: it is tried with programs (`linux-user`), without machines | The common part and one for each architecture |
| 8. ARM machines | `virt` with KVM and translated, GIC, SMMU; then `sbsa-ref` and the boards | 7 for the translated ones; the rest, for 3 | One for each family of boards |
| 9. Old PCs and their devices | ISA, IDE, SCSI, network, sound and screen cards of before | 3 | One for each |
| 10. The other architectures | S390x, POWER, MIPS, SPARC, LoongArch, m68k, SH4, Alpha, HPPA, OpenRISC, MicroBlaze, Hexagon, TriCore, AVR, RX, with their machines and devices; the BSD programs | 7 | One for each |
| 11. The rest of the tools | Record and repeat with translation, plugins, `gdb`, remote devices, Xen, the guest agent | 7 or 3 | One for each |

Each part can be used in Oxhive as soon as it is finished, for each machine and with a way back, and that is how it is tried in the meantime: QEMU in C goes on until then, as a measure and for our own trials.

**From process to process with QEMU in C** (`vhost-user`, NBD, the TPM socket) one part could enter before the rest. Looked at one by one:

| | What it would lose | So |
|---|---|---|
| The disk tools, for what is done with the machine off | Nothing: they are programs apart | **It enters by itself when it is finished** |
| Disks, `vhost-user-blk` | Snapshots, copies, backups and moves of disks, which QEMU does from inside; the limits of speed; `werror=stop` | It does not enter |
| Disks, by NBD | Snapshots of QEMU, unless ours makes them; one more step for each request | It does not enter, except for those kept on several nodes, which already go that way |
| Network, `vhost-user-net` | All the memory of the guest has to be shared; giving memory back in pages of 4 KiB; a move needs both ends to know | It does not enter: it gives nothing by itself |
| TPM, by its socket | Nothing: `swtpm` is already a program apart, under a BSD licence | It is not of QEMU and there is no hurry |

### What can begin today

Nobody has to wait for anybody but for `base`, and what is marked with a star not even for that. *From*: files of QEMU that are free (`licences.py clean` takes them out), or public documents.

| Writer | What | From |
|---|---|---|
| 1 | **`oxhive-engine-base`** and its laws, with the serial port as the first device | This page; the data sheet of the 16550; `hw/char/serial.c` |
| 2 | `talk`: qtest, QMP, the command line, character devices * | [qtest.md](engine-specs/qtest.md), [qmp.md](engine-specs/qmp.md), [command-line.md](engine-specs/command-line.md), [objects.md](engine-specs/objects.md); `monitor/*`, `chardev/*`, `util/qemu-option.c`, `system/vl.c`, `system/runstate.c` |
| 3 | Chips of a PC: `mc146818`, 8254, 8259, 8237, keyboard and mouse, parallel, floppy | `hw/rtc/mc146818rtc.c`, `hw/timer/i8254*.c`, `hw/intc/i8259*.c`, `hw/dma/i8257.c`, `hw/input/{pckbd,ps2,hid}.c`, `hw/char/parallel*.c`, `hw/block/fdc*.c` |
| 4 | Interrupts and clocks from Intel: local APIC, IOAPIC, HPET | [interrupts.md](engine-specs/interrupts.md), [hpet.md](engine-specs/hpet.md); Intel SDM volume 3; 82093AA; the HPET specification 1.0a |
| 5 | PCI: the bus, bridges, i440fx, q35, PIIX, ICH9, SMBus; and MSI, MSI-X, PCIe | [pc-machines.md](engine-specs/pc-machines.md), [memory.md](engine-specs/memory.md); `hw/pci/{pci,pci_bridge}.c`, `hw/pci-host/{i440fx,q35,pam}.c`, `hw/isa/{piix,lpc_ich9}.c`; PCI 3.0 and PCIe 5.0; the ICH9 and Q35 data sheets |
| 6 | VirtIO: queues, PCI, MMIO * | VirtIO 1.2 and 1.3; `virtio-queue` of rust-vmm |
| 7 | VirtIO: disk, network, console, balloon, random numbers, then the rest | The same |
| 8 | KVM: processors, their registers, exits, interrupts of the kernel | [kvm.md](engine-specs/kvm.md), [interrupts.md](engine-specs/interrupts.md); The document of the KVM API; `kvm-ioctls`; `hw/i386/kvm/i8254.c` |
| 9 | Processor models * | [cpu-models.md](engine-specs/cpu-models.md); Intel SDM volume 2 (CPUID), AMD APM volume 3; what QEMU answers to `query-cpu-model-expansion` |
| 10 | Tables: ACPI, SMBIOS, device trees * | ACPI 6.5, SMBIOS 3.7, Devicetree 0.4; `acpi_tables` and `vm-fdt` of rust-vmm |
| 11 | What the firmware reads, and the start of a kernel | [pc-machines.md](engine-specs/pc-machines.md); `hw/nvram/fw_cfg.c`, `hw/i386/{x86-common,multiboot,e820_memory_layout}.c`; the boot protocol of Linux |
| 12 | IDE and CD; AHCI; NVMe | `hw/ide/{core,atapi,ioport,isa,pci,piix}.c`; AHCI 1.3.1; NVMe 1.4 |
| 13 | USB: the common part, keyboard, tablet, hub, UHCI; then xHCI, EHCI, OHCI | `hw/usb/{core,dev-hid,dev-hub,hcd-uhci}.c`; xHCI 1.2, EHCI 1.0, OHCI 1.0a |
| 14 | Screen: VGA, Cirrus, VMware; the VNC server | `hw/display/{vga*,cirrus_vga*,vmware_vga}.c`, `ui/{vnc*,console,keymaps}.c`; RFC 6143 |
| 15 | Network cards: `rtl8139`, `ne2000`, `pcnet`; then `e1000`, `e1000e`, `igb` | `hw/net/{rtl8139,ne2000*,pcnet*}.c`; Intel manuals 8254x, 82574, 82576 |
| 16 | Sound: the common part, AC97, Sound Blaster, Intel HDA | `audio/*`, `hw/audio/{sb16,adlib,gus*,cs4231a,pcspk}.c`; AC97 2.3, HDA 1.0a |
| 17 | SCSI: `esp`; TPM: CRB and TIS; flash | `hw/scsi/esp*.c`; TCG PTP 1.05; CFI and JEDEC data sheets |
| 18 | Translation: the language in between, its optimiser, what writes for x86-64; and for ARM64, which in QEMU is GPL * | `tcg/{optimize,region,tcg-op*}.c`, `tcg/i386/*`, `include/tcg/*`; for ARM64, the ARM Architecture Reference Manual |
| 19 | Floating point, exact * | `subprojects/berkeley-softfloat-3`, `subprojects/berkeley-testfloat-3` as its judge |
| 20 | RISC-V, translated * | The RISC-V manuals and their model in Sail |
| 21 | Xtensa, translated * | `target/xtensa/*` |
| 22 | The network inside the program (NAT) * | RFCs; `smoltcp`; its behaviour seen from the guest |

A folder named here with `*` may also have files that are GPL. The lists that count are [TAKE.tsv](engine-specs/TAKE.tsv) and [LOOKED.tsv](engine-specs/LOOKED.tsv), and the folder that a writer gets has no others.

## What is hardest

- **Being faster with translated processors.** See above. It is the only one of the four requirements without a known way to the end.
- **Windows**, which asks for what no document says, and whose faults are seen after hours.
- **The amount.** QEMU has more than 2 million lines. The devices and boards of small architectures are many, each one small, and some have no public data sheet: there the description of what QEMU does is all there is.
- **Tests that look inside.** The unit tests of QEMU join its own functions and cannot run against another program. Each one has one of ours beside it that proves the same, and that is a judgement of ours, not of the test.
- **Tests that want their own words.** Some compare the text of an error or of `-help`. Those words are answered, because somebody reads them.
