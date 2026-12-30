# oxhive-engine-tables

What a machine of the engine says of itself: the tables of ACPI, SMBIOS and the device trees. It knows nothing of KVM nor of devices: it takes a description and gives bytes.

```rust
use oxhive_engine_tables::{acpi, machine::*};

let mut pc = Pc::new(Kind::Q35, 2);
pc.root.devices = vec![Device { devfn: 0xf8, role: Role::South(vec![Isa::Clock]), plugs: false, index: 0 }];
let files = acpi(&pc);
```

- **With firmware**: `files.for_firmware()` are the files of fw_cfg. They are made when the machine starts, and again the first time that the guest opens one of them after a reset, because by then the firmware has put the registers of power and the window of PCI Express in their places (`power`, `express`).
- **Without firmware**: `files.placed(0xf0000)` gives the same tables with their addresses, to copy them to the memory of the guest. The root pointer is the first byte. What a firmware does, the engine has to do: put the registers of power where `power` says, set the bit `SCI_EN` of `PM1a_CNT` or answer the port `0xb2`, and say `express` only if `PCIEXBAR` is on.
- What the machine does not have is turned off in the description: `hpet`, `smm`, `fw_cfg: 0`, `pci_plug`, `processor_plug`.
- `plug_buses` gives the number that each bus has in the registers of PCI plugging.

## SMBIOS

`smbios::smbios` takes what the machine is and what was asked with `-smbios`, and gives the two files that the firmware reads, `etc/smbios/smbios-anchor` and `etc/smbios/smbios-tables`.

## ARM

`arm::Virt` describes the machine `virt`. `arm::tree` gives its device tree, which the guest finds at the start of its memory, or its firmware does; `arm_acpi::acpi` gives its tables, that only go with a firmware, and takes besides what only they say. `arm::map` and `arm::line` have where each device is and its line. The ITS is told only if there is one. `fdt::Node` serves for the tree of any other machine.

A machine with firmware has the register of events (`events`) from 4.2 on, and `flash` in those before; without it, the button is a pin. Memory is plugged with `slots` and `area`.

**Where it is not equal on purpose**: with GICv3 and `its=off` the original tells an ITS that is not there, and here it is not told. In a `q35` with CXL, before its firmware has run, the original tells a range under 4 GiB that ends before it begins; here no such range is ever told.

## LoongArch

`loongarch::Virt` describes its `virt`: `loongarch::tree` is what it leaves at 1 MiB, always, and `loongarch::acpi` what its firmware takes. Both tell the processors by the list of all those that there may be; the tree only has those that are there.

## microvm

`microvm::Microvm` describes it; `microvm::acpi` gives its tables, and `microvm::tree` its device tree, for when it starts without them.

## What goes in several machines

`machine` has the descriptions that a PC and `virt` share: `Root` (`pxb`), `Nvdimms`, `Iommu`, `Distances` (HMAT) and `Initiator`. Buses, ranges and identifiers are those that the firmware has left, so the tables are made again when it opens them. `own::Own` makes a table of the user with the checks of `-acpitable`; it goes in `Pc::others`.

**How it is checked.** `packaging/engine/tables.py` asks the original for the tables of many machines, asks for the same ones here (`examples/tables.rs`, `smbios.rs` and `arm.rs`), and compares all the bytes. The bytes of the original are not kept in the repository.

**What is not there yet**: SGX (`EPC` and its entries in `SRAT`), because no computer of the tests has it.
