# Corrections for the QEMU of the image

`patches` has what the QEMU of the image carries on top of QEMU 10.0.x as it was published. All of it is already in the main branch
of QEMU and none of it in 10.0.17, the last 10.0.x on 29 December 2026. There are only corrections, no features, and none
changes what a machine sends when it moves to another node.

The files go in the order of `series`. Each one has its author, its description and its commit in the first line, as
`git format-patch` writes them. Two say `[Oxhive: ...]`: there the lines around the change are those of 10.0, and the change is the
same. The personal addresses of two people who reported a fault are left out; their names stay.

| | commit | subject | why | goes away with |
|---|---|---|---|---|
| 1 | 8ff9e1def0ef | pci: Cache the bus mastering status in the device | Corrects nothing by itself: 4 needs it | 10.1 |
| 2 | d7f16bad8f02 | hw/ide/ahci: refuse a PIO transfer with no command header | 3 needs it, or QEMU would end where it now reads memory that is no longer its own | 11.2 |
| 3 | a2fbf1785b7a | hw/ide/ahci: clear cur_cmd when the command list is unmapped | A guest could make the SATA controller, which nearly every machine has, use memory already given back | 11.2 |
| 4 | 0db80653c221 | ahci: Check Bus Master before starting DMA/FIS engines | **Data.** A Windows with a SATA disk at rest that moves to another node could find a piece of its memory full of zeros, or not be able to move | the first version after 11.2.0 |
| 5 | f91491f727f3 | hw/ide/atapi: fix division by zero in cd_read_sector after migration | QEMU ended if a machine moved while it read its CD without DMA. It came in with 10.0.13. The read now fails and the guest asks again | the first version after 11.2.0 |
| 6 | 52bba3fbe8a3 | hw/ide: fix crash on reset during an ATAPI PIO read | The same, when the whole machine is reset during the read | the first version after 11.2.0 |
| 7 | 777d9f78ff0b | accel/kvm: Don't clear pending #SMI in kvm_get_vcpu_events | With Secure Boot, a guest now and then could not read or write a UEFI variable if something asked for the state of its processors at that moment | 11.0 |
| 8 | 26f65c01edcf | migration: Do not try to start VM if disk activation fails | **Data.** If a move fails and the origin cannot take its disks back, because the other node may have them, it no longer goes on with them | 10.2 |
| 9 | 431dfff912e9 | util/coroutine: trim sysctl's max_map_count newline before parsing | The limit of what QEMU keeps for its disk requests never worked, and with many at once it could run out of maps of memory and end | 11.2 |
| 10 | 188e69beb03c | util/coroutine: Reduce default idle pool max size | The same limit when that file cannot be read, as in the [confinement](../../../docs/CONFINEMENT.md) of Oxhive | 11.2 |

A 10.0.x may also bring one of them: `patch` then says that it is already there, and its file and its line of `series` go away. 2 and
3 only go together, and so do 1 and 4.

## What they could break

- 4: if a guest turned the controller off and later on again without starting its ports, its disk would not answer after a move.
  Its author saw that Windows 10 starts them again.
- 8: after such a failure the machine stays stopped and QEMU refuses to let it go on. It has to be switched off and started.
- 9 and 10: fewer coroutines are kept than before for a great many requests at once, so some are made again.

## What was tried

On 29 December 2026, on Debian 13, with the source of the tags of QEMU:

- The ten apply in order and without fuzz over 10.0.16 and 10.0.17. With them 10.0.17 builds without warnings (only the program for x86, and the tools).
- The trials of QEMU itself pass: 108 of its parts, those of its devices for x86 and 130 of qcow2. One of qcow2, 108, fails
  the same without these changes, because the container had no `fusermount3`.
- Four trials fail with 10.0.17 alone and pass with these: the memory of a machine that moves with its SATA controller off (4), a write while
  the port stops (2 and 3 together, a trial of QEMU: d05ae87e7a6a), and a move (5) and a reset of the machine (6) in the middle of a read of the CD.
- The limit of 9 was 4294967295, that is, none. It is now 521788 where the kernel allows 1048576 maps.

**Not tried**, only read: 7, 8 and 10 doing what they are for, Windows, and a move between this QEMU and that of Debian. Nor was 5
seen to happen with the SATA controller: its trial uses the IDE one of the older machines.

## What was left out

- The size of the queues of virtio in a move (d6384ad1c159, d530f2dfbd2d): it changes what is sent. Oxhive has its own way around it.
- Corrections for streams of a move that were made to do harm (1332990194b5, 10dd206e92e0 and others): the nodes of a cluster trust each other.
- The timer that cleans the cache of qcow2 (f86dde9a1524): it needs disk threads, which Oxhive does not use.
- TLS that waits without resting (87d784f6b449, CVE-2026-141376): Oxhive does not give QEMU any TLS.
