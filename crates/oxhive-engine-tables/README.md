# oxhive-engine-tables

What a machine of the engine says of itself: the tables of ACPI, for now, and with time SMBIOS and the device trees. It knows nothing of KVM nor of devices: it takes a description and gives bytes.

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

**How it is checked.** `packaging/engine/tables.py` asks the original for the tables of many machines, asks for the same ones here (`examples/tables.rs`), and compares all the bytes. The bytes of the original are not kept in the repository.

**What is not there yet**: more root buses (`pxb`), IOMMU, NVDIMM, HMAT, ERST, CXL, IPMI, SMC, the bus of Hyper-V, SGX, and the checks of `-acpitable`; `microvm` and `virt`; SMBIOS; device trees.
