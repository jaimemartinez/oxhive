# The drives of the engine

What an ATA disk and a CD do, once, and the controllers that they are joined to. What every device keeps is in the [README of the base](../oxhive-engine-base/README.md), and what is of the PCI bus in [that of its crate](../oxhive-engine-pci/README.md).

| | |
|---|---|
| [`ata`](src/ata.rs) | A disk and a CD: their registers and their commands. It says what is to be done (`Act`), and knows nothing of how the bytes travel |
| [`ahci`](src/ahci/mod.rs) | `ich9-ahci`, with a queue of 32 for each disk. `hba.rs` has no PCI, for the boards that have the controller without it |
| `piix`, in `piix3ide` and `piix4ide` | The IDE controller of the `pc` machines. `cable.rs` is one cable, with its bus master |
| `around`, `job`, `parts` | What a controller sees around it; what it writes in the memory of the guest, all at the end of a call; and several of the same, of which only those that changed are copied |

- The drives of a controller are in its setup, by their place, and are asked for with `Request::Of`: port 0 is drive 0. By words: `drives=0:hd/2:cd`.
- **The bytes never go through the device**: it gives the pieces of the memory of the guest to whoever serves the drive. Only whole sectors of a CD (2352 bytes), which there are nowhere, are put together here.
- **What a guest wants to be safe goes with `safe`**: FUA, in the queue or not, and every write while the guest has the cache off.
- **What is under way when the guest stops or resets is waited for.** Until it has ended the port runs, or the controller resets. Otherwise a late read would write in memory that the guest already uses for something else, and a late write would undo a newer one.
- An error of the drive is one of the command. Stopping the machine instead is of whoever serves it: he does not answer until it was put right.

**Compared.** `packaging/engine/pages.py PROGRAM ahci ide` asks a QEMU that runs (with `STOPPED=1` that of Debian) for registers, messages and tables. Where ours is another on purpose:

- Less room in the memory of the guest than what it asks for: QEMU says that a command of AHCI went well and moves nothing, also in a write. Ours ends it with an error, and says that there was too much data.
- FUA is done in the queue too, and a CD tells an unreadable sector as that and not as a wrong command.
- After an error nothing more is done until the guest stops the port, as in the standard. QEMU goes on with what is given.
- After an error in the queue, log 10 says which one it was. In QEMU there is no such log.
- A reset waits for what is under way without stopping the machine.
- A cable of IDE with only the second drive has nothing in the first place.

Not yet: `isa-ide`, NVMe, SCSI; changing drives of AHCI while the machine runs; the shape of a disk taken from its table of partitions.
