# The machines of the engine

## A new board

A file of `src` with a `pub static` of [`Board`](src/board.rs), and one line in `BOARDS`: then the program offers it, by its name and its aliases, in those of the programs (`On`) that QEMU has it in, and nowhere else.

```rust
pub static BOARD: Board = Board { name: "virt", about: "...", on: &[...], cpus: 512, ram: Some("riscv_virt_board.ram"), options: OPTIONS, make, ..Board::PLAIN };
fn make(w: &Wanted) -> Result<Made, Refused> { ... }
```

- `make` is given what was asked for, already looked at in what is the same for all (how many processors, a memory that does not change, the models). Its own options come in `w.options`, only those that it says in `options`.
- It puts the devices in a `Machine`, joins them, and gives a `Made`. `things` is how all that is seen in the tree of objects, by whole paths, what holds others first. `buses` is where `-device` puts one of PCI: `Root` is that of a
  board with a bridge that has the lines `pins`. `serials` and `flashes` are those whose other end is outside. `processors` says the places for them. `begins` is what is in the memory after each reset. `ready` is done when the devices of `-device` are there.
- It is not said before it works: whoever sees its name in `query-machines` starts it.

The two PCs do not go this way yet. What follows is of them.

## The PCs

`q35(Wanted)` and `i440fx(Wanted)` give a `Pc`: the memory with its hole, the firmware where a processor begins, the bridges, the SMBus and the serial ports, joined. Then:

- `add(name, &KIND, options)`: a card of PCI, at its `addr` or in the first free place, with its pin joined.
- `port(name, options)`: a port of PCI Express, and the number of the bus behind it. `plug` and `unplug` are for a device behind one, with the machine running; `ejected(sink)` says that the guest let it go, and then
  `let_go(bus, device)` takes it out. `bridge(name, options)` is the same for a bridge to a bus of PCI.
  `add` does it too with any kind that has a bus behind, and `bus` can be the name of the one that a device goes behind.
- `ready()`: with `Wanted::acpi_plugs`, after the last device that the machine begins with and before its first reset. From then on `plug` and `unplug` work in the first bus of `pc`, in the bridges and behind the ports, and
  the guest is told by ACPI: the tables have to name the buses as `found().buses` says.
- `Wanted::globals`: what `-global` says, for any device, also those of the board by their names in QEMU (`mch`, `ICH9-LPC`, `PIIX4_PM`).
- `Wanted::version`: `Version::named("pc-q35-9.2")`. `add`, `port` and `bridge` give each device what that version changes in it, but for what the options say. `pc.version` answers what it changes in the machine itself: whoever
  makes the tables, the processors or the files of the firmware asks it.
- `found()`: what the tables of ACPI need to know, as it is now.
- `chip(...)`: one of the slow chips, with its ports and its interrupts.
- `interrupts(sink)`: lines 0 to 23, for the controllers of the kernel (`Wanted::kernel`) or to look at them. Without `kernel` those of the engine are there, with the 8254. `orders(sink)`: SMI and suspend.
- `machine.watch_memory(Space::MEMORY, ..)` and the same with `host::SMM`, for KVM.
- `machine.reset_all(Reset::On)`, and it can begin. If a kernel is started without a firmware, `without_firmware()` after this one and after each reset.

`isapc(Wanted, low)` gives a `Pc` too, without any bus of PCI: neither `add` nor `plug` put anything in it, and it has two controllers in `disks`, one for each cable. `low` is the end of the firmware, that is a copy in the memory.

Every PC has the keyboard and its mouse, the port 0x92, the two 8237, the clock with its memory, and but for `isapc` the HPET and the I/O APIC. With the kernel, whoever starts it has to look at the line `replaces` of `hpet`: while it is high the 8254 of the kernel has to be quiet.

- `Wanted::floppy`: the controller of floppies, that asks for its two drives by their number (`pc.floppy`). `Wanted::vmware`: the port of VMware and its mouse, if whoever has the processors attends to the space `VMWARE`. `Wanted::no_hpet`: the clock and the 8254 go straight to their interrupts.
- `line_20(sink)`: who is told of the line 20 of the addresses, that the keyboard and the port 0x92 move, both only for the first processor. Whoever listens puts it high at each reset, and does not hear a 0 written over a 0 in one of them while the other one has it high: in QEMU that turns it off. With KVM the memory is not moved by it, as in QEMU: a guest of 16 bits that counts on it does not see it.

Not yet: the page of each local APIC in the memory, that is of each processor.
