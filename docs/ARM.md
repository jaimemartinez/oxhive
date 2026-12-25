# Machines for ARM

A node with an Intel or AMD processor can also run systems made for ARM of 64 bits (aarch64), from
their usual ISO. It is for trying things, building and testing for ARM. It is not for work that needs
speed.

## How slow

The node has to translate every instruction. Expect them to be about 10 to 15 times slower than a
machine of the node's own kind, on average. It comes from two trials with Linux on QEMU 10.0 (Debian 13):

- With the usual settings of QEMU, against a machine of the node's own kind on the same computer: 14
  times slower on average, 17 when compiling and 72 with AES encryption.
- The settings that Oxhive chooses, against the usual ones: 1.3 times faster on average, 1.2 when
  compiling, the same with AES, and nothing slower. The ISO of Alpine asked who is there after about
  19 seconds instead of 21, on one of those computers.
- Their firmware waits 5 seconds for a key each time it starts, and Oxhive tells it not to: the same ISO
  asked after about 20 seconds instead of 25, on another of those computers. "Start in its boot menu"
  still waits, 20 seconds.

The computers were servers of GitHub: on another one the figures will be others. The trial is in
`crates/oxhive-vm/tests/real/arm`.

Those settings leave out two things of the most recent processors: the signing of pointers, which some
systems use as one more defence against flaws in their own programs, and the longest vectors (SVE and SME).

What helps: no more processors than physical ones the node has free. What nothing here changes: it
will not be as fast as a real computer with ARM.

## What a node needs

The packages `qemu-system-arm` and `qemu-efi-aarch64` in Debian and Ubuntu. They are not installed
with Oxhive, which only suggests them. Without them, the page of a new machine says so, and a machine
for ARM cannot be created, started or moved there. After installing them,
restart Oxhive.

QEMU is GPL-2.0 and the firmware (EDK II) BSD-2-Clause-Patent. Both stay packages of their own.

## How it is chosen

Oxhive reads from each ISO the processors it starts on. If there is only one, nobody is asked. If it
starts on several, or does not say, the new machine has a field to choose. In the API it is
`settings.arch`: `aarch64`, or nothing for Intel and AMD. It cannot change later.

An imported disk does not say what it is for: there it is always chosen.

## What works and what does not

What says "tried" was done by Oxhive itself with Alpine Linux 3.25 for ARM, on a server of GitHub with
Debian 13: `crates/oxhive-vm/tests/real/arm/product.py` repeats it.

| | |
|---|---|
| Installing | Tried: from the ISO to a system that starts from its own disk |
| Importing a disk | Tried with a raw image |
| Firmware | Only UEFI. Each machine keeps 64 MiB for its variables |
| Disks | Only VirtIO: these machines have no SATA |
| Screen | VirtIO, with keyboard and pointer by USB. The text console works too |
| Secure Boot and TPM | Not yet: refused |
| Shutting down when asked | With the power button or the agent of its system, as in any machine. Tried with the button. The live disc of Alpine does not listen to it until its service `acpid` is started, and neither does the one for Intel and AMD |
| Snapshots, copies, backups, restoring, starting from a backup, test restores | The same as in any machine. Tried |
| Templates | The same as in any machine. Not tried yet with these |
| Moving to another node | The same. While it runs, both need the same version of QEMU. Tried running and stopped, between two servers of Oxhive on one computer |
| High availability | Only starts on nodes that have those packages. Not tried yet with these machines |
| Confinement | The same as in any machine. Tried, with all its parts |
| Windows for ARM | Not yet, and not tried. Its installer has no drivers for these disks or this screen |

On a node whose own processor is ARM the machine would use it directly, without translating. That
path is written but nobody has tried it.
