# The machines of the engine

`q35(Wanted)` and `i440fx(Wanted)` give a `Pc`: the memory with its hole, the firmware where a processor begins, the bridges, the SMBus and the serial ports, joined. Then:

- `add(name, &KIND, options)`: a card of PCI, at its `addr` or in the first free place, with its pin joined.
- `port(name, options)`: a port of PCI Express, and the number of the bus behind it. `plug` and `unplug` are for a device behind one, with the machine running; `ejected(sink)` says that the guest let it go, and then
  `empty(bus)` takes it out. `bridge(name, options)` is the same for a bridge to a bus of PCI, without plugging.
- `found()`: what the tables of ACPI need to know, as it is now.
- `chip(...)`: one of the slow chips, with its ports and its interrupts.
- `interrupts(sink)`: lines 0 to 23, for the controllers of the kernel (`Wanted::kernel`) or to look at them. Without `kernel` those of the engine are there, with the 8254. `orders(sink)`: SMI and suspend.
- `machine.watch_memory(Space::MEMORY, ..)` and the same with `host::SMM`, for KVM.
- `machine.reset_all(Reset::On)`, and it can begin. If a kernel is started without a firmware, `without_firmware()` after this one and after each reset.

Every PC has the keyboard and its mouse, the port 0x92, the two 8237, the clock with its memory, and the HPET. With the kernel, whoever starts it has to look at the line `replaces` of `hpet`: while it is high the 8254 of the kernel has to be quiet.

Not yet: the versions of each machine, the line 20 of the addresses, that the keyboard and the port 0x92 open and nobody listens to, and the page of each local APIC in the memory, that is of each processor.
