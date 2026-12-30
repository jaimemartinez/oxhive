# The machines of the engine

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

Every PC has the keyboard and its mouse, the port 0x92, the two 8237, the clock with its memory, and the HPET. With the kernel, whoever starts it has to look at the line `replaces` of `hpet`: while it is high the 8254 of the kernel has to be quiet.

Not yet: the line 20 of the addresses, that the keyboard and the port 0x92 open and nobody listens to, and the page of each local APIC in the memory, that is of each processor.
