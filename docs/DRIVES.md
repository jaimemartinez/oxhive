# Drives of the node

*Storage*, *Drives* shows how each drive of the node is, what is on it and what to do. The code is in
`crates/oxhive-node`, `crates/oxhive-vm/src/care.rs` and `ui/drives.js`.

The part above, *Drives of the system*, is of another service, because that one writes: [the mirror of the system](ISO.md#the-mirror-of-the-system).

## What goes wrong elsewhere

- **"Passed" is taken for healthy.** The check that a drive makes of itself fails very late, or never:
  there are drives with sectors that nobody can read that still pass it. Here a drive is *Good* only if
  its own check **and** its counters were read, and none of them says otherwise.
- **Not known looks like good.** Behind a RAID controller or a USB case nothing can be read, and the list
  shows a dash or a green mark. Here it is *Not known*, with the reason and what would solve it.
- **Too many numbers.** SMART has dozens, and each maker gives them its own meaning. Few of them say
  something in every drive, and only those count.
- **The alert says that something is wrong, not what is at stake.** Here it says which storage is on
  that drive, and the button moves it.
- **Looking wakes the drives up.** One that is asleep is left alone, and shown as it was the last time.

## States

| State | When | Alert |
|---|---|---|
| Good | It passes its own check, its counters were read and there is nothing below | |
| Wearing out | Sectors that cannot be read, errors that it could not correct, 50 or more sectors replaced, 90% of its life used, or too hot (NVMe) | `drive_worn`, a warning |
| About to fail | It says so itself, a counter is under the limit of its maker or, in NVMe, it has almost no spare space, is no longer reliable or only lets itself be read | `drive_failing`, critical |
| Not known | Anything else: why is always said | None, and one under way does not end because of it |

Fewer than 50 replaced sectors are told, but they are no alarm: many drives live for years with some.
A virtual drive is *Not known* even if it says that all is well, because a hypervisor made that up. If it says
that it fails, it is believed.

An alert ends after an hour without the problem. When a drive is no longer there the alert ends too: from
here, one that was replaced and one that died look the same. The storage that was on it has its own alert.

## How it is read

`oxhive-vm` has no privileges, so a small service with root, `oxhive-node`, does it. It has three questions,
without names of devices or files: the drives, the messages of the services of Oxhive, and whether the kernel ended a process
[for lack of memory](RESOURCES.md).

- **NVMe**: the health page of the standard, asked to the kernel. Nothing has to be installed. That is the only
  command that the code can make.
- **The rest** (SATA, SAS, some USB): `smartctl` version 7 or later, if it is installed (package
  `smartmontools`). It is asked not to wake up a drive that sleeps, and nothing that writes. It does not turn SMART on where
  it is off: it says so.
- What is on each drive comes from the kernel: partitions, LVM, RAID and encryption are followed up to
  the folders. Where a ZFS or Btrfs file system is, the kernel does not say, and then it is not shown.
- Each drive is read in a thread of its own. One that hangs is shown as such after 20 seconds, does not
  hold up the others, and is not asked again until it answers.
- It is read every ten minutes, and never more than once every two minutes.

The service is confined by systemd: it opens drives only to read, has no network and writes nowhere.
It still has `CAP_SYS_ADMIN`, because the kernel asks for it to talk to an NVMe drive. It answers only to
the user of `oxhive-vm`, which it checks with the kernel. Whoever controls `oxhive-vm` gets from it the
models and serial numbers of the drives, and nothing else.

On Windows the drives are not read, and the page says so.

## Limits

- Drives behind a RAID controller are not looked for one by one.
- No self-tests are started: they load a drive that may be about to fail, and somebody has to choose when.
- A drive can fail without any of this changing first. It warns; a backup protects.

## Not proved yet

- **No real drive has been read.** The trial of the package (`packaging/trial`) asks an emulated NVMe drive and an
  emulated SATA one, from the service as systemd confines it.
- **The real `smartctl` is only tried by `packaging/trial/drives.py`**, on a computer that is thrown away. In that trial a small program takes its place: it opens the drive as version 7.4 does
  according to its source, only to read, and sends the same ATA commands. The answers in the tests are written by hand from its documentation.
- **SAS, a RAID card, USB, SCSI that says that it will fail and NVMe that warns**: `packaging/trial/smart.py` asks the real `smartctl` and the kernel for them, up to the page and the alert, with drives that QEMU
  and the kernel (`scsi_debug`) imitate. It has not run yet. QEMU gives no counters of errors to a SAS or USB drive, nor sectors that cannot be read to a SATA one: those
  are only tried with answers written by hand, until there is a real drive.
