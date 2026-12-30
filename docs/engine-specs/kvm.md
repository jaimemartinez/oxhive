# KVM on x86

**What it is.** How the engine asks the kernel to run the processors: what it needs, what it turns on, in which order it gives and takes the state, what it does with each exit, the clocks, and what Windows sees of Hyper-V. The interrupts are in [interrupts.md](interrupts.md) and what each model has, in [cpu-models.md](cpu-models.md).

## Public documents

`Documentation/virt/kvm/api.rst` of Linux: every order here is described there. For the guest's side, `Documentation/virt/kvm/x86/{cpuid,msr,hypercalls}.rst`. For Windows, the Hypervisor Top Level Functional Specification, version 6.0b. Crates that can be used: `kvm-ioctls`, `kvm-bindings` (Apache-2.0 or MIT).

## Options of `-accel kvm`

`kernel-irqchip=on|off|split`; `device=` (`/dev/kvm`); `kvm-shadow-mem=` bytes; `dirty-ring-size=` (0: a map of bits); `notify-vmexit=run|internal-error|disable` and `notify-window=`; `rapl=` and `rapl-helper-socket=`; `xen-version=` and two more for guests of Xen.

## Opening

It is refused, with these messages and exit status 1, if: the device does not open (`Could not access KVM kernel module: ` and the reason); the version is not 12 (`kvm version too old`, `kvm version not supported`); the machine asks for more processors than the kernel can (`Number of SMP cpus requested (N) exceeds the maximum cpus supported by KVM (M)`, and `hotpluggable`
for `maxcpus`; over what it recommends, only a warning, with `the recommended cpus`); or it lacks something that is needed (`kvm does not support X`).

Ours needs Linux 6.12, that of Debian 13. It may take for granted what every kernel since then has, and **say it plainly once if it is not there**, instead of the many ways that QEMU keeps for old kernels.

Turned on, if the kernel has it: errors with what they carry; the event of a triple fault; registers of the processor given to the engine by a filter (only that of 0x35, how many cores and threads; and the four of energy with `rapl=on`); exits by a window without interrupts, with `notify-vmexit`; exits by a locked bus, if the machine has a limit (`bus-lock-ratelimit`); marking written pages by hand; writes of
memory and ports that wait in a ring. With `-overcommit cpu-pm=on`, the guest keeps the processor when it halts, waits or pauses.

The three pages of the kernel's own (a task for real mode and a table of identity) go at 0xFEFFC000 to 0xFEFFFFFF: **the guest is told that this memory is taken**.

## A processor

Its number in the kernel is its APIC id. Before it runs:

1. Its frequency of TSC, if one is given. If it is not that of the computer and this cannot scale it, it only goes on when it differs by less than 250 parts in a million; if not, `TSC frequency mismatch between VM (N kHz) and host (M kHz), and TSC scaling unavailable`, and with a frequency that the person gave it does not start. If none is given, that of the computer is noted, to be sent in a move.
2. Its leaves of CPUID. 100 at most; those that are all zeros are not given.
3. If it is of family 6 or more with machine check: 10 banks and what the kernel can do of those abilities. If one is missing, a warning; if it is that of errors for only one processor, it does not start.
4. Registers that tell abilities: of architecture, core, performance, microcode and VMX.

### What is offered besides what the kernel says

When it is asked what this computer can give, these are added to or taken from its answer: added, MTRR, PAT, machine check and `ht`; `hypervisor`; `tsc-deadline`; `arat`; `topoext`; those that only say that something is fast (`erms`, `fsrm`, `fzrm`, `fsrs`, `fsrc`) and `mcdt-no`, if this computer has them; those of AMD about recovering from errors; `kvm-hint-dedicated`; the components of XSAVE that
have to be asked for (AMX); `fb-clear` if it is not needed as nothing is at fault. Taken away: `x2apic` and `kvm-pv-unhalt` without an interrupt controller in the kernel; TSX in the models of Haswell in which it is broken; `arch-capabilities` if its register is not there.

### State

There are three sizes of it. **While it runs**, only what an exit may have changed. **After a reset**, and **after a move**, everything.

The order matters. **Giving**: control of features (so that a reset takes it out of VMX) – segments and control registers – nested – general – XSAVE – XCR0 – the other registers – events – whether it runs or waits – deadline of the TSC – debug.
**Taking**: events – whether it runs or waits (it may change where it is) – general – XSAVE – XCR0 – segments – the other registers – APIC – debug – nested.

Only with all of it: TSC and its clocks, those of KVM and Hyper-V, counters of performance (they are stopped first and started last), MTRR (their masks cut to the bits of an address), Intel PT, SGX, LBR (only if both ends have the same depth). What belongs to the whole machine in Hyper-V (who the guest is, the page of calls, the page of TSC) is given only through
the first processor, so that one that is added does not clear it.

Which registers there are is asked of the kernel (`KVM_GET_MSR_INDEX_LIST`): **one that the kernel says and the engine does not know must stop a move with a clear message, and not be lost**. QEMU does lose them.

At reset the first processor runs and the others wait to be called. One that is taken out keeps its place in the kernel, which cannot forget it, and it is used again if it comes back.

## Running

One thread for each processor. To take it out: the flag of leaving at once, and a signal. After every exit by a port or memory it has to go in again before its state is right: if it must stop, it goes in with that flag on.

| Exit | |
|---|---|
| Port, memory | To the device, without the lock of the whole machine. A string of a port is given one by one |
| Halted | Only without an interrupt controller in the kernel |
| Shutdown (triple fault) | The machine starts again: cause `guest-reset` |
| Event of the system | Shutdown, restart, or the guest has crashed (Hyper-V): `GUEST_PANICKED` |
| Ring of written pages full | It is emptied, and it goes on |
| Fault of memory | One that is private goes to shared or the other way, for confidential guests |
| Hypercall | Only that of private pages |
| End of an interrupt | To our I/O APIC, with `split` |
| Register filtered | The engine answers |
| Hyper-V | See below |
| Window without interrupts | A warning, once, and it goes on; if its state is lost, or with `internal-error`, it stops |
| Locked bus | It sleeps what the limit says |
| Debug | To gdb if it asked; if not, the guest gets the exception |
| Internal error, entry that fails, unknown | **The machine stops, `internal-error`**, and its registers go to the standard error. One of emulation does not stop it if the guest was in protected mode and in its own programs' level: it goes on |

Before it goes in, what waits: NMI and SMI by their orders. Devices see if the access comes from SMM.

**What a device does must not make a processor wait**: this is the exit that counts most in the speed. Those that only tell that there is work go by a file of event (`KVM_IOEVENTFD`) and never come out.

## Errors of the computer's memory

The kernel says by `SIGBUS` that a page is broken. If it belongs to the guest and this has the recovery of errors, it gets a machine check with its address in the bank 9: to all the processors for Intel, unless the guest asked for only one, and only to its own for AMD. The page is replaced at the next restart. If it is of the engine itself and it is needed, the engine ends: `Hardware memory error`. The event
`MEMORY_FAILURE` tells it.

## Clocks

`kvmclock` is a device without registers. It is there if the guest has that feature.

- When the machine stops: the TSC of all is taken, and then the clock once. **It is not taken again while it is stopped.**
- When it goes on: it is given back, and each processor is told that it was stopped, so that Linux does not think that it hung.
- In a move of a machine that was running, it is taken again at the very end, so that the time of the last pages counts for the guest. If it was paused by the person, it does not.
- What is sent says that it comes from a kernel whose clock can be trusted. If it does not, the clock is worked out from the page that the guest itself reads.
- With `invtsc` and no frequency given there is no move: `State blocked by non-migratable CPU device (invtsc flag)`.

## Hyper-V, for Windows

Each `hv-*` is on by itself. **If the kernel does not have one it does not start** (`Hyper-V relaxed timing (hv-relaxed) is not supported by kernel`), nor if it lacks one that it leans on (`Hyper-V synthetic timers (hv-stimer) requires Hyper-V clocksources (hv-time)`):

| | Leaf, register, bit(s) by their name in the document | Leans on |
|---|---|---|
| `hv-relaxed` relaxed timing | 4 EAX: relaxed timing | |
| `hv-vapic` virtual APIC | 3 EAX: APIC registers; and, without `hv-avic`, 4 EAX: use them | |
| `hv-time` clocksources | 3 EAX: reference counter and TSC page | |
| `hv-crash` crash MSRs | 3 EDX: guest crash registers | |
| `hv-reset` reset MSR | 3 EAX: reset | |
| `hv-vpindex` VP_INDEX MSR | 3 EAX: VP index | |
| `hv-runtime` VP_RUNTIME MSR | 3 EAX: VP runtime | |
| `hv-synic` synthetic interrupt controller | 3 EAX: SynIC; 3 EBX: post messages, signal events | `hv-vpindex` |
| `hv-stimer` synthetic timers | 3 EAX: synthetic timers | `hv-synic`, `hv-time` |
| `hv-frequencies` frequency MSRs | 3 EAX: access to them; 3 EDX: there are | |
| `hv-reenlightenment` reenlightenment MSRs | 3 EAX: access to them | |
| `hv-tlbflush` paravirtualized TLB flush | 4 EAX: remote flush, and masks of more than 64 | `hv-vpindex` |
| `hv-evmcs` enlightened VMCS | 4 EAX: enlightened VMCS; 0xA EAX: versions 1 to 1 | `hv-vapic` |
| `hv-ipi` paravirtualized IPI | 4 EAX: cluster IPI, and masks of more than 64 | `hv-vpindex` |
| `hv-stimer-direct` direct mode synthetic timers | 3 EDX: direct timers | `hv-stimer` |
| `hv-avic`, `hv-apicv` AVIC/APICv support | 4 EAX: do not use AutoEOI | |
| `hv-emsr-bitmap` enlightened MSR-Bitmap | 0xA EAX: map of registers | |
| `hv-xmm-input` XMM fast hypercall input | 3 EDX: input in XMM | |
| `hv-tlbflush-ext` Extended gva ranges for TLB flush hypercalls | 3 EDX: longer ranges | `hv-tlbflush` |
| `hv-tlbflush-direct` direct TLB flush | 0xA EAX: direct flush | `hv-vapic` |
| `hv-syndbg` Enable synthetic kernel debugger channel | 3 EDX: debug registers; leaves 0x80 to 0x82 | `hv-synic`, `hv-relaxed` |

- With any of them the leaves of Hyper-V are at 0x40000000 and those of KVM go to 0x40000100. Always, besides: 3 EAX, the page of calls; 3 EDX, processors that come and go, **without which Windows cannot take one more**.
- Leaf 0: the highest, 0x40000005, or 0x4000000A if that has something, or 0x40000082 with the debugger; and `hv-vendor-id`, `Microsoft Hv`, 12 letters at most. Leaf 1: `Hv#1`. Leaf 2: the version, `hv-version-id-*`. Leaf 4 EBX: `hv-spinlocks`, 0xFFFFFFFF without it. Leaf 5: all ones, that is, no limit of processors, and 64.
- `hv-passthrough`: all that the kernel has but the debugger; it cannot be moved. `hv-enforce-cpuid`: the guest cannot use what was not offered. `hv-no-nonarch-coresharing=on|off|auto`: 4 EAX, that threads of a core are never apart; `auto` cannot be moved.
- Calls that come out: only post a message, signal an event, and the three of the debugger. Any other: status 2. They are for VMBus, on its own page.
- When the guest crashes with `hv-crash`, its five numbers go in `GUEST_PANICKED`, of type `hyper-v`.

**Its leaves, as the guest sees them, are in `cpuid` of the answers**, under the name of the options, with those that Oxhive gives to Windows and with each one alone.

## Xen

With `xen-version=` a guest of Xen finds what it looks for. It is of another page; nothing here changes without it.

## What the tests ask

- All the functional ones that start with KVM, and `migration-test`.
- `test-x86-cpuid-compat` and `cpu-plug-test`, with KVM closed as well.
- `hyperv` of kvm-unit-tests is not of QEMU, and is run besides.
- `query-stats` and `query-stats-schemas` give what the kernel counts of the machine and of each processor.

## Cost

At rest nothing comes out: the clocks are of the kernel and nobody asks from time to time. QEMU, with a Linux at rest, about 50 exits each second. **The thread of a processor must be small**: its stack and what it keeps count for each processor of each machine.

## Found when it was written

By the writer of `oxhive-engine-kvm`, with real nodes; none of it goes against what is above, and none of it was said:

- **A triple fault does not leave the same registers everywhere.** Some nodes (AMD) have already put them as when it is turned on. What is shown to a person has to be taken with that in mind.
- After a triple fault in real mode, an EPYC 9V74 did not run that processor again until its mode was changed: at reset, its mode is changed and put back.
- The deadline of the TSC is said in the count of the guest: if that count is put back when the machine goes on, the deadline goes back with it. One that went off while the machine was stopped comes early, once.
- An order of the kernel that gives all the registers stops at the first one that it cannot read, without an error: how many came has to be looked at. This is how one is lost in silence.

Described from: 2026-12-29, QEMU 10.0.16. Opened: parts of `accel/kvm/kvm-all.c`, `target/i386/kvm/kvm.c`, `target/i386/kvm/hyperv.c`; `hw/i386/kvm/clock.c`.

### A write that ends after the question of what changed

A write that came out of the guest looks where it goes, and then writes and marks its page. If its piece of memory goes away in between, it ends in the old place, and a question asked meanwhile does not tell it. The next one does, as it is marked after it is written.

- Seen: once by itself in 251 turns of all the tests of the guests, on an EPYC 9V45 with all its processors busy. It came out 3.83 ms before it was marked, and that was 0.49 ms after the question. The next question told it, and then both copies were the same. Forced step by step: 50 of 50.
- Not seen: a page that a processor writes by itself where nothing is any more, and that nobody tells. None in 480,000 turns made for it, nor in those 251.
- An inference, and not proved: that the two failures of the old test, that began this, were the same thing. That test did not say who had written. They fit.

So whoever wants the last word stops the machine first, takes the states with `Machine::take_last`, and only then asks what changed. `Vm::stop` waits for each processor, `Disk::hold` until the device knows, and `take_last` for whoever is in a device; after it nothing enters in one. Each of these waits has a test that holds a write before its mark. If the devices do not end telling each other things, `take_last` is an error and nothing is cut.

## Compared

Nothing was compared with a program that runs. It was only read: all of it: it is about the calls to the kernel, that no program shows from outside. The measures that it gives were taken as it says.
