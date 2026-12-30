# The drives of the engine

What an ATA disk and a CD do, once, and the controllers that they are joined to. What every device keeps is in the [README of the base](../oxhive-engine-base/README.md), and what is of the PCI bus in [that of its crate](../oxhive-engine-pci/README.md).

| | |
|---|---|
| [`ata`](src/ata.rs) | A disk and a CD: their registers and their commands. It says what is to be done (`Act`), and knows nothing of how the bytes travel |
| [`ahci`](src/ahci/mod.rs) | `ich9-ahci`, with a queue of 32 for each disk. `hba.rs` has no PCI, for the boards that have the controller without it |
| `piix`, in `piix3ide` and `piix4ide` | The IDE controller of the `pc` machines. `cable.rs` is one cable, with its bus master |
| `isaide` | `isa-ide`: one cable at the legacy ports, without a bus master |
| `around`, `job`, `parts` | What a controller sees around it; what it writes in the memory of the guest, all at the end of a call; and several of the same, of which only those that changed are copied |

- The drives of a controller are in its setup, by their place, and are asked for with `Request::Of`: port 0 is drive 0. By words: `drives=0:hd/2:cd`.
- **The bytes never go through the device**: it gives the pieces of the memory of the guest to whoever serves the drive. Only whole sectors of a CD (2352 bytes), which there are nowhere, are put together here.
- **What a guest wants to be safe goes with `safe`**: FUA, in the queue or not, and every write while the guest has the cache off.
- **What is under way when the guest stops or resets is waited for.** Until it has ended the port runs, or the controller resets. Otherwise a late read would write in memory that the guest already uses for something else, and a late write would undo a newer one.
- An error of the drive is one of the command. Stopping the machine instead is of whoever serves it: he does not answer until it was put right.

- **What the guest has set in a disk is part of its state**: its cache on or off travels in a move, a suspension and a snapshot, and is obeyed from the first write after it (`a_power_cut_after_a_move`).
- A reset of the machine forgets what was asked; only one that the guest asks for by the registers of the controller waits for it.

**Compared.** `packaging/engine/pages.py PROGRAM ahci ide` asks a QEMU that runs (with `STOPPED=1` that of Debian) for registers, messages and tables. With `--ours` it takes the differences below, each with exactly what ours gives, and nothing else.
`packaging/engine/fuzz.sh ahci` and `ide` give them registers and memory by chance.

## Different on purpose

`packaging/engine/apart.py PROGRAM theirs|ours` does each of these to both programs. In all of them, the rest of the same claim of `pages.py` is as in QEMU.

| What the guest does | QEMU 10.0 | Ours | Better because | Who could notice |
|---|---|---|---|---|
| A write with less memory than sectors | Says that it went well, and writes nothing | An error, and that there was too much data | What was not written is not told as written | Only who gives a wrong table |
| A read like that | Says that it went well, and gives nothing | The same error | The guest does not take old memory for data | The same |
| More commands after one that failed, without stopping the port | They are done | They wait until the port is stopped, as in the standard | What the guest does again does not go over what came later | A driver that goes on without looking at the error: AHCI does not let it |
| Asks which one of the queue failed (log 10) | There is no such log | It says which one, and where | One command is done again, and not all of them | Nobody: it was an error |
| A write of the queue that has to be safe (FUA) | Is not made safe | Is safe before it is told | A power cut does not lose what the guest was told is safe | It takes as long as a write that is safe |
| The same out of the queue (WRITE DMA FUA EXT) | Refuses it | Does it, and it is safe before it is told | The guest needs one order and not two | The registers do not say that there is one, as in the original, so nobody has to use it |
| Reads a sector of a CD that is bad | Says that the command is wrong | Says that the sector cannot be read | The person sees that the disc is bad | Nobody: both are errors |

Two more are of order and not of result, and have no comparison yet: a reset waits for what is under way without stopping the machine, and a cable of IDE with only the second drive has nothing in the first place.

Not yet: NVMe, SCSI; adding and taking away a controller or a drive of AHCI while the machine runs.
