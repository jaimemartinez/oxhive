# The ESP controllers of the engine

SCSI controllers with an NCR 53C9x inside. What the units do, and their drives, are of `oxhive-engine-drives`.

| Folder | |
|---|---|
| `am53c974` | `am53c974`: AMD PCscsi, of PCI, with its own way to the memory |
| `dc390` | Tekram DC-390: the same with a small memory that its BIOS reads and writes |
| `sysbus` | `sysbus-esp`: of the Sun, the Macintosh and the Jazz machines; another chip brings the bytes |

[chip.rs](src/chip.rs) is the chip: it takes a command from one phase to the next one, and holds one chunk of its bytes, of 64 KiB at the most. A command that nobody wants any more leaves the bus before the next one begins: a
write that was under way never goes over a later one.

What it does otherwise than QEMU 10.0: a command that comes by the queue is whole when its last byte has come, and not one before; a command that is cut is refused; the message and the command of an attempt that was given up are not in the next one; a write
to the second, third or fourth byte of a register goes there; memory that is not there is told in the status of the card; a reset of the chip gives up what was under way; its line that asks for bytes goes low when a command ends.
