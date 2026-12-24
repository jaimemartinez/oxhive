# Protection of data

What stays, who can delete it, and how to get it back. The format of the repository and its
encryption are in [its README](../crates/oxhive-backup/README.md).

## How long backups stay

A rule says how many: the last ones, and the newest of each of the last days, weeks, months and
years. A backup stays if any of them wants it. There is a rule for the node, and any machine can
have its own.

| Usual problem | Here |
|---|---|
| Rules by age delete everything of a machine that was off for a month | Days that have a backup are counted, not days that have passed |
| A clock that jumps empties the repository | Ages are not used, and backups dated in the future are left alone |
| The good ones go and the damaged ones stay | Only backups read back and found whole count. Until there are enough, the others stay too |
| Nobody knows what a rule does until it has done it | The dialog shows which would go and which stay, and why, before saving |
| A rule deletes what somebody made on purpose | Those made by hand are only deleted by hand |

The newest good backup is never deleted by a rule. Days begin at 00:00 UTC and weeks on Monday.
A new rule is applied to a machine after its next automatic backup, not when it is saved. The rule of
one machine stays in its node, and is there again if the machine comes back. In the node that it moves
to the general one counts until somebody sets another, also for the backups that both nodes keep in the
same repository.

## Whose a backup is

The number of a deleted machine is used again. Elsewhere that is all that joins a machine to its
backups, so the new machine 103 is offered the disks of the old one, its rule deletes them, and
whoever is given the new one can restore the other. Here each machine also has an identity that is
never used again. It goes with its backups, and stays when the machine moves to another node or when a
backup is restored over it. A backup restored as a new machine, a copy or a clone gets another: the
original may still be alive in another place. Rules, the schedule, alerts, restoring over
the machine and users who only see some machines count only the backups with the same identity.

Backups made before machines had one say so. No rule deletes them, and only those who see the whole
node see them, until an administrator says once that they are of the machine that has the number.

## Backups that cannot be deleted

A backup can be protected until a date, by hand or as it is made. The date can be put off, never
brought forward, by anybody, up to ten years. It is written before the backup counts as made, and
its copies in the second repository inherit it.

What it protects from depends on what the attacker has:

| They have | Protected |
|---|---|
| Any account of Oxhive, even an administrator, or its API | Yes |
| The command `oxhive-backup` and the key of the repository | Yes, as long as they only use the command |
| Writing access to the folder, or the system of the node | **No.** They can delete the files. Only a repository on another machine, with credentials that cannot delete, solves that |

A clock put forward while the server works does not end the protection. After a restart there is
nothing to compare it with, and the clock of the system is believed.

If the file that says until when cannot be read, the backup counts as protected.

## Files inside a backup

**Backups, Browse files** shows the disks of a backup and downloads files, or folders as a zip,
without restoring anything.

What is in those disks was written by a guest, and mounting it would hand it to the kernel of the
node: file systems are not written to resist a disk made to attack them. The other usual answer, a
small virtual machine, needs its own kernel to be kept up to date, seconds to start, and KVM. Here
they are read by our own code, in memory-safe Rust, in a process apart (`crates/oxhive-files`):

- It has no files, network, keys nor environment. It asks the server for blocks through a pipe,
  and the server checks each one against the backup before handing it over.
- On Linux the kernel ends it if it tries anything but reading and writing that pipe and using
  memory, up to 1 GiB. On Windows there is no such limit: it is only a process apart.
- It never writes to the backup. If it fails or hangs, only that request does.

| Read | Not read, and it says so |
|---|---|
| ext2, ext3 and ext4, with what was pending in the journal | Btrfs, ZFS, F2FS, exFAT, ReFS, SquashFS |
| XFS; without its journal, so the last seconds of a running machine may be missing | Encrypted disks: LUKS, BitLocker, EFS |
| NTFS, also compressed files; without its journal | NTFS files kept elsewhere (deduplicated, in the cloud) or with the compression of system files |
| FAT12, FAT16 and FAT32 | RAID by software |
| GPT and MBR partitions, and LVM volumes, linear or striped, over several disks | LVM thin, mirrored or with cache |

Links and special files are not put in the zip, which has a list of what is missing. A download
that cannot be completed is cut, so that half a file is not taken for a whole one. Files are read
from the first repository only.

## Over the same machine

A backup can be restored as a new machine, or over the one it was made from: whole, or only some
of its disks. The machine keeps its number, name, network, processors and memory, and has to be
off.

1. The disks are restored and checked beside the ones it has. Until then the machine is untouched.
2. The old ones are set aside, whole, and the new ones take their place.
3. Somebody starts it, looks, and decides: keep the restored one, which deletes the old, or go back.

Each step is noted before it is done and can be repeated, so after a power cut the machine is
either the one from before or the restored one, never a mixture. Until somebody decides, both take
up space, and it is not moved to another node. Single disks are not restored if the machine has
snapshots: they are of all its disks at once.

Going back brings the disks, and with them what their system was installed with: firmware, Secure
Boot and TPM, and a change of those that was waiting for the next start. Every other setting stays as
it is now, also what somebody changed or left waiting after the restore. What the restored machine
wrote, the disks added to it, and its firmware, Secure Boot and TPM are lost, and the page says so
before going back.

## Starting directly from a backup

**Backups, Start from the backup** creates a machine that runs at once and reads from the backup
while its disks arrive. **Restore over the machine** can do the same with the original one.

- Each disk is new and empty, and knows which parts were empty in the backup. What it lacks, QEMU
  asks of a small process of ours over the NBD protocol, which reads the repository and checks each
  piece before handing it over. In the background QEMU copies everything to the disk
  (`block-stream`), also while the machine is off.
- What the guest writes goes to its own disk and never to the backup.
- If a piece is damaged or missing, it is taken from the second copy, if there is one.
- **If the repository goes away, the machine waits.** After 12 seconds QEMU gets an error, which
  pauses the machine with the request pending instead of telling the guest. The page says why, and
  it goes on by itself when the backup can be read again.
- The server can be restarted or die, and so can that process: the machine goes on, or waits for
  the process to be started again.
- Meanwhile that backup cannot be deleted, and the machine cannot be copied, moved or have
  snapshots.

The danger here is a disk taken for whole when it is not: what it lacks would read as zeros, and
nobody would notice. So its header names a disk behind it that does not exist, and nothing can open
it unless told what to put there: neither the server by mistake, nor `qemu-img` by hand. The mark is
only taken away once the file itself has been read from outside QEMU, is seen to have everything,
and has been synced. That is written down before the mark goes; if a cut falls in between, it is
done again. Other platforms ask for the copy to be ended by hand, or leave the machine depending on
the backup until somebody remembers.

## Clean room

After an attack the question is which backup to trust. **Signs of an attack**, in the menu of any
backup, looks at all those of a machine and shows since when something looks wrong:

| Looked at | What counts |
|---|---|
| What changed since the backup before | How much, how much of it looks random now, and how much of that was readable before |
| The beginning of files of known kinds | Those that are not what their names say, such as a PDF that does not begin like one |
| The names of files | The same ending added to many, and the known names of ransom notes |

Each sign comes with its figures, and beside them what was **not** looked at: file systems that are
not read, files that could not be opened, a disk that was encrypted from the start, where random
data tells nothing. It never says that a backup is good. An attacker who has not encrypted anything
yet leaves none of these signs.

Every automatic backup is looked at in the same way when it ends. If it looks like an attack, an
alert is raised and the rule stops deleting backups of that machine, so that the good ones are not
pushed out by the encrypted ones. It stays so until an administrator says that it was not one. If the
comparison cannot be made, nothing is deleted that time either.

That is written beside the backups, not in the node. So it holds in every node that keeps its backups
in the same place, also after the machine moves to one of them, and saying in one that it was not an
attack is enough for all. Copies of the backups in another place carry the mark too. Versions from
before this do not know it: update every server that shares a place for backups.

**Do not count on this alone: a slow or small attack does not stop the rule.** It stops only when,
since the backup before,

- at least 256 MiB **and** at least 10 % of the data changed, and either 40 % of what changed was
  readable before and looks random now, or 80 % of it looks random and it is far more than that
  machine usually changes; or
- the files say it clearly: 3 ransom notes with a known name in one file system, the same ending
  added to 30 files or more that are a fifth of those looked at, or 20 opened files or more, a
  quarter of them, that are not what their names say.

On a disk with 1 TiB of data, an attacker who encrypts 90 GiB each day stays under the first one,
and only the files can give them away. Disks that the guest encrypts itself, and file systems that
are not read, leave nothing to go by. What holds in all those cases is keeping backups for longer
than an attack may go unnoticed: some of the last weeks and months in the rule, and days during
which nobody can delete them.

**Start without network** runs any backup as a new machine with its network cards taken away. They
are kept apart, and nothing gives them back but **Connect to its networks**, on its page, with the
machine off. Changing its settings does not connect it by the way.

## What has not been tried

- **A real power cut.** Everything above is written to stand one, and the tests kill the processes
  at each step and compare the contents afterwards. But that does not lose what the system had not
  yet taken to the drive, and a power cut does.
- Restoring over a machine, and starting from a backup, with a Windows or a Linux that somebody
  uses. The tests check the disks byte by byte, not that a system goes on well.
- The clean room with real ransomware. Its limits come from reasoning and from made-up disks.
- The second copy on a real network drive.
