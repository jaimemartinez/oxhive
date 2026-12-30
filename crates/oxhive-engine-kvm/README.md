# The processors of a machine, with KVM

The machine, with its devices, its memory and its clock, is the one of [`oxhive-engine-base`](../oxhive-engine-base/README.md). This crate gives it processors, shows the kernel its memory, and joins its lines to the chips of the kernel.
How a system starts without firmware, and what a firmware reads, is in `oxhive-engine-boot`.

```rust
let machine = Machine::new(setup);
let mut vm = Vm::new(&machine, &Setup { most: 2, ..Default::default() }, tell)?;    // It follows the memory of the machine from here on.
machine.join_sink(&serial, 0, vm.lines()?, 4);                                       // Line 4 of a PC.
machine.reset_all(Reset::On);
vm.add_cpu(0, &vm.leaves(0)?)?;
vm.go()?;                                                                            // It is made stopped.
// `tell` is given what happens: it starts again, it turns itself off, or it cannot go on.
```

`examples/start.rs` is a whole one: it starts a Linux kernel with a serial port. `packaging/engine/small.sh PROGRAM` tries it and measures it beside QEMU.

## What is where

| | |
|---|---|
| `sys.rs` | **The only `unsafe`**: what kvm-ioctls does not do, or does losing something |
| `cpu.rs` | A processor, its thread, and how it is taken out of the guest |
| `vm.rs` | The machine in the kernel: memory, chips, clocks, stop, go on, states |
| `state.rs` | The state of a processor and of the chips of the kernel |
| `lines.rs` | The 24 lines of a PC, and the messages |
| `bells.rs` | The registers in which a guest only says "look", heard by the kernel |
| `cpuid.rs` | What the node can do, and the number of each processor |

## What it promises

- **Nothing half done.** `stop` comes back when no processor has an access under way: the kernel finishes with the one that it had before it looks at who calls.
- **One time.** The clock of the machine, the one of KVM, its timer and the TSC stop together and go on together.
- **The memory changes under processors that run.** When a piece is taken away and another one is put in its place, no processor is in the guest in between.
- **It says why.** A restart that was asked for and a triple fault are told apart. What cannot go on comes with the registers, and is not tried again.

## SMM

With `Setup::smm` a processor in SMM sees that space in place of `Space::MEMORY`, and what it does with the devices goes there too. The board decides what is hidden in each one. `vm.smis()` is how a chip asks for an SMI.

## Its order

- With [`Bells`](src/bells.rs): after `vm.stop()` comes `hold()` of each one, and before `vm.go()` its `go()`.
- Taking: `vm.stop()`, `machine.take()` and `vm.take()`.
- Moving while it runs: `vm.log(&memory, true)`; `vm.changed(&memory)`, `vm.forget` and then the copy, again and again; `vm.stop()`, and once more. `memory` is where the pages are: the space that the board has them in.
- Putting, in one that is made the same and stopped: the memory, `machine.clock.set`, `machine.put`, `vm.put`, `vm.go`.
- Starting again: `vm.stop()`, `machine.reset_all(Reset::Machine)`, `vm.reset()`, `vm.go()`.

## What it does not do yet

- Models of processors: `leaves` gives what the node has. Hyper-V, and processors that come and go while it runs.
- Our own I/O APIC, 8259 and 8254: with `Chips::Split` the lines go to devices of another crate.
