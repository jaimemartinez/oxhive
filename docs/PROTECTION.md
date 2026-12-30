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
| Several backups share the piece that was damaged, and only the one that was read says so | When a check finds a damaged piece, all the backups of that repository that have it say Damaged from that moment, and no rule counts them. If a later backup writes the piece again they say Not verified until each one is read. The second copy and the other sites do the same with their own pieces |
| A damaged backup is lost, although what it lacks is still in another place | The check that finds the damage repairs it. It takes only the pieces that are missing, first from the other repository, also if each has its own key, and then from the disks of the machine that are still the same there. Each one is compared with the name that it had, which comes from its contents, so nothing that changed is taken. Then it reads what it wrote, and says where it came from. Whoever restores the backup meanwhile gets it whole or an error. If it is deleted meanwhile, it stays deleted |
| What was just written reads well because the system still remembers it, and the drive has something else | Each check, also the one after a repair, makes Linux forget the piece before it is read, so that it comes from the drive. If what was put back is damaged again, the backup is not called good, and the message says not to trust that drive. Limits: a network drive or an S3 storage can answer from its own memory, and so can ZFS, which checks its data by itself |
| Nobody knows what a rule does until it has done it | The dialog shows which would go and which stay, and why, before saving |
| A rule deletes what somebody made on purpose | Those made by hand are only deleted by hand |

The newest good backup is never deleted by a rule, however old it is. When it stays only because those
made after it are damaged or were not read, the page says so. Copies far away are seldom read, so there
the ones that nobody found damaged count too, but the newest one that was read and is whole is not deleted
unless another one like it stays. Before each deletion the rule looks again at the backups that it counts
on, and if damage was found in one meanwhile it decides again. If some backup cannot be read, nobody knows
which pieces it needs: the old ones are deleted, but their space is not freed until that one is deleted
too. The page and the alerts say which one it is, and the new backup does not count as failed. Days begin at 00:00 UTC and weeks on Monday.
A new rule is applied to a machine after its next automatic backup, not when it is saved.

## A machine that changes node

The rules that a machine has of its own, for its backups and for its snapshots, go with it. The
general rules do not: each node has its own, and they count for the machines that are there.

| How it changes | How its own rules get there |
|---|---|
| Somebody moves it, running or off, or its node is emptied | With the move, before the machine. They cannot be changed while it lasts. If the move is undone they are only where they were |
| Its node dies and high availability starts it on another | They are beside the copy of its configuration in the shared location, because nobody can ask the node that died. That copy is brought up to date when they change |
| It comes back | What it brings counts, also if it brings none. Nothing is kept in a node that it left |

How often there is a backup is always said by the general rule, so the same machine can be less
protected on another node. That is said before moving it, in the plan that empties a node, and in the
tasks of both nodes: that there are no automatic backups or snapshots there, that they are made
less often, that fewer stay or for less time, or that the repository of that node cannot be used. It
does not prevent the move. No rule, repository, password or key is made on the other node for it.

An Oxhive from before this, on either side, moves the machine as it always did. Its rules stay in the
node that it leaves, and the move says so. If that node cannot read the file with its rules, or the
other one cannot write in its own, the machine is not moved. High availability does start it, and its
tasks say that they were lost.

## At which hours they are made

By default a backup begins when the last one of the machine is old enough, whatever hour it is. The rule
of the node can also have an hour, or a stretch between two hours. The hours are those of the clock of the
node, and its time zone is chosen on its page, in [How it should be](SETUP.md). If the computer where the page is open has another hour,
the next time is told with both.

| Case | What happens |
|---|---|
| Only an hour, 22:00 | It is the first turn of each day, and the others are counted from it: every 6 hours is 22:00, 04:00, 10:00 and 16:00. A period of a day or more is counted in whole days |
| A stretch, from 22:00 to 06:00 | None begins outside it. One that has begun goes on until it ends |
| The clock changes for summer or winter | The hour on the wall stays. An hour that does not exist that night is done when the clock jumps over it, and one that happens twice is done once |
| The node was off when the stretch ended | As soon as it is back it makes one backup of each machine that had none in that stretch, however many it missed. The rule can say to wait for the next stretch instead |
| The stretch is too short for all the machines | Those without a turn go first in the next one, the oldest backup before the others. The page and an alert say how many they were, and about how long one of each takes |
| A machine without any backup | It waits for the next turn. Make the first one by hand if it cannot wait |
| Somebody changes the time zone during a stretch | The backup that has begun goes on. The machines that had no turn yet go first when the stretch goes on or comes again by the new hour |
| Somebody changes the time zone to one further west after 22:00 | It is 22:00 again some hours later, and there is a second backup that night. Without it a machine would go more than a day without one |
| The time zone of the node cannot be known | Backups are made at any hour, and the page and an alert say so |

A stretch makes the longest wait longer. With a backup every hour from 22:00 to 06:00, the last one
begins at 05:00 and the next one at 22:00, so up to 17 hours of work can be lost. The dialog says this
figure before anything is saved, and the alert about old backups counts with it.

The hours are in a file of their own beside the rule. A version of Oxhive that does not know them goes on
with the rest of the rule and makes the backups at any hour.

### Its groups of the firewall

A restored machine goes back into the groups of the networks of the node where the original was if whoever restores it may manage the networks, the
original is no longer on this node, and this node wrote down its groups when it was deleted. The reasons of each one, and what counts as its
groups, are in [Containers](CONTAINERS.md#backups-snapshots-and-copies): it is the same for both. One that is started without its
networks is only to be looked at, and goes into none.

If not, it is in none, and nobody has to find it out: the task says it and why, its page says it and leads to *Networks*, and there **Put it back…**
and **Leave it out** end it. A backup made by an earlier version, or while the network module did not answer, does not say in which groups
the machine was. That is told in the same places, until it is put in one or somebody presses **It was in none**.
A backup restored over its machine changes nothing: it is still in its groups.
## What the original had

A copy, a machine made from a template and a backup restored as new are other machines, with another
identity, so what goes by identity would be lost without a word. The rules that the original has of
its own, for its backups and for its snapshots, are given to the new machine by themselves: without
them it could be less protected. The page of the new machine lists them, under "What the original
had", until somebody says that it has been seen. Changing them changes only the new one.

| From | Whose rules |
|---|---|
| A copy or a template | Those that it has at that moment |
| A backup | Those that the machine had when the backup was made: they are in it, so it does not matter whether the original still exists or was on another node |
| A backup from before this | The general ones, as always. It does not say what the original had |
| A backup started without network | The general ones. It is only to be looked at |
| A backup restored over its machine | Those of the machine now. It is still the same one |

If they cannot be given, because a later version wrote them or the file of rules of the node is
damaged, the machine is made all the same and its page says why they are not there. An earlier
Oxhive reads these backups and ignores what it does not know. Containers have none of their own.

## Whose a backup is

The number of a deleted machine is used again. Elsewhere that is all that joins a machine to its
backups, so the new machine 103 is offered the disks of the old one, its rule deletes them, and
whoever is given the new one can restore the other. Here each machine also has an identity that is
never used again. It goes with its backups, and stays when the machine moves to another node or when a
backup is restored over it. A backup restored as a new machine, a copy or a clone gets another: the
original may still be alive in another place. Rules, the schedule, alerts, restoring over
the machine and users who only see some machines count only the backups with the same identity.

So no rule deletes the backups of a machine that was deleted, also after one of them is restored
with its number. **Backups** shows them together, as of the earlier machine, and says that they are
there. Whoever manages the backups of the whole node can delete them all at once, after seeing how
much they take and which would stay: those that are protected or in use, and the last one that is
whole, until the machine that has the number now has a verified one of its own. The backups of a
machine that is alive in another node with the same repository are never deleted this way.

Backups made before machines had one say so. No rule deletes them, and only those who see the whole
node see them, until an administrator says once that they are of the machine that has the number.

## Backups that cannot be deleted

A backup can be protected until a date, by hand or as it is made. The date can be put off, never
brought forward, by anybody, up to ten years (3653 days). It is written before the backup counts as made, and
its copies in the second repository inherit it.

What it protects from depends on what the attacker has:

| They have | Protected |
|---|---|
| Any account of Oxhive, even an administrator, or its API | Yes |
| The command `oxhive-backup` and the key of the repository | Yes, as long as they only use the command |
| Writing access to the folder, or the system of the node | **No.** They can delete the files. Only a repository on another machine, with credentials that cannot delete, solves that: [copies that nobody can delete for a time](#copies-that-nobody-can-delete-for-a-time) |

A clock put forward while the server works does not end the protection. After a restart there is
nothing to compare it with, and the clock of the system is believed.

If the file that says until when cannot be read, the backup counts as protected.

## Without the drive of the backups

- **Oxhive starts without it, and so do the machines.** The backups fail, and the page and the alerts say that the
  drive is not there. The same goes for the drive of the second copy, without which the first backups go on.
- **Nothing is written in the empty folder** of a drive that is not mounted. Oxhive knows that there should be one
  because `/etc/fstab` says so, or because the last time the repository was on a drive mounted there, which it
  notes in its data folder (`backup-location-drive`, and `backup-copy-location-drive` for the second copy). It is looked at
  before each operation, so it is the same at the start and while it works.
- What cannot be known: a new folder on a drive that is not in `/etc/fstab` and has never been mounted there while
  Oxhive used it. Then the page says that the backups are on the same drive as the machines.
- With `x-systemd.automount` the system mounts the drive when somebody looks. Without the drive there is nowhere to
  write. The system takes a minute and a half to give up, or what `x-systemd.device-timeout` says. Only one look
  waits for it: the page waits 3 seconds at most, and a backup up to 2 minutes, because a drive may take a while to
  begin. After that it is said at once that the drive is not there, and it is looked at again every 20 seconds, when
  somebody asks.
- When the drive is mounted again, the backups go on without restarting Oxhive.

### When the drive hangs

A drive that is not there gives an error. One that hangs gives nothing: whoever asks something of it stays in the kernel, and if the
kernel has a fault, for ever. Nothing can end it, nor the process that it is of. It also reaches every program that this process starts later,
which begins by closing the files of the first one and waits for the same: in a trial with SMB and Linux 6.8, a server that touched that drive
by itself could not make any machine from then on.

- **The files of a repository on a drive of its own are only touched by another process**, `oxhive-vm keep-folder`, one for each
  repository. It is so with any drive that is not the one of the data folder, of the network or not. The server asks it for each thing, and
  keeps the keys: what goes to an encrypted repository is encrypted before.
- **The page says it after 20 seconds**, with the time since when, and the rest of the page goes on.
- **After 3 minutes without any step it is given up.** What was asked ends with an error that says that the drive does not answer. That
  process is killed, and the next one who needs the folder begins another. The rest of what was being done in that folder goes on until it ends.
- **The copy goes on by itself** when the drive answers, from where it was. If it hangs again, it is tried 5 minutes later, then
  20, and then every hour. It is the same if the system gives the drive up first, and what comes is an error of the network.
- What was half written is not a backup: its record is the last thing written, after everything else is on the drive.
  A check that gets no answer says nothing of the backup, neither that it is good nor that it is damaged.
- A process that the kernel does not let go keeps its lock on the repository. The backups are made all the same, but the space of the
  deleted ones is not freed until it ends, because what it had begun to write could still arrive. If that never
  happens, it takes a restart of the node.
- After 4 of them that have not ended, another one is tried every 15 minutes at most.

What it costs was measured with 512 MiB encrypted, in the same computer and by turns, over SMB to itself: writing is the same with and without the process apart (96 and
97 MiB/s on average, between 78 and 110 in each case), and checking what is still in memory goes from 420 to 315 MiB/s.

Oxhive can be restarted with one of these processes behind, because it has neither its ports nor its data. What still runs in a thread of
the server is asking for the state of the [locations](STORAGE.md#a-network-drive-that-does-not-answer) of the disks.

The lines of the service are those of **Use another drive…**. In a node with the drive mounted in `/mnt/backups`:

```ini
[Unit]
After=mnt-backups.mount
[Service]
ReadWritePaths=-/mnt/backups
```

### When their place changes

If there were backups in the place of before, no automatic one begins in the new place until somebody
decides: **Bring them here…**, which copies them and reads them back, or **Leave them**, to begin from
nothing. Without that, every machine would be copied whole again, and the old ones would have no rule.
It is also so if the place of before could not be read, because its drive may only be disconnected. If it
is gone for good, leave them. Backups by hand can be made meanwhile. Since no machine has automatic
backups while it lasts, the alert is a critical one.

### If you followed the steps of an earlier version

They told to write `RequiresMountsFor=/mnt/backups` and `ReadWritePaths=/mnt/backups`, without a hyphen. With those, a node
that starts without the drive starts neither Oxhive nor any machine, and systemd marks nothing as failed. The page
*Backups* says whether the service has them, and gives the lines to change. Oxhive never changes its own service.

Run `systemctl edit oxhive`, write the four lines above in the place of those, with the unit of your drive, and leave
the others as they are. Nothing has to be restarted: it counts from the next start. The line of the drive in `/etc/fstab`
should have `nofail`.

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

Before anything is written it is checked that what the backup has fits where its disks go. If the
place fills up meanwhile, what was written is deleted and the error says how much was missing.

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

If the drive gives an error while the disk arrives, the disk is never taken for whole, also if the drive
is well again: Linux forgets what it could not write out, and says yes the next time. The page says so,
the backup stays held, and the machine has to be made again on a good drive. What it has written is still in that disk, and it works while the backup can be read:
copy it elsewhere from inside first. An error of what reads the backup is not taken for one of the drive, also if another process takes its place before anybody looks. The system tells such an
error only to the programs that had the file open. So one case is not covered: the drive fails, QEMU ends,
and Oxhive ends too before it has looked, all within a few seconds. Then nobody is left who knows it. This is a precaution: it was tried with a drive that gives errors for a while,
and the version without it lost nothing there.

Power cuts were tried with a drive that loses half of what it was not told to keep, and that has only the disk: the data folder of Oxhive
is on another one (`packaging/trial/arrive-cut.py`). The disk arrived with the machine off and with it running. Of 35 cuts, in 11 there was
no machine yet, and in the other 24 the disk ended the same as the one of the backup. A program that does not wait for the drive, tried in
the same way, lost all of the 12 disks that it had called whole, so the trial does notice it.

The same trial puts only the backups on that drive, and cuts its power during a backup of what changed or up to a second after it, while the machine goes on. In 15 cuts,
all the backups that were listed were good, and the next one was the same as the disk. That is for a drive that keeps what it is told to. One that says so
and does not, as some network drives, can leave a damaged piece: an empty one is noticed at the next backup that would use it and written again, and any other at the next whole reading, every 7 days.

Those cuts did not come while the machine asked for its own writes to be kept. That was tried with QEMU alone (`packaging/trial/arrive-qemu.py`, 25 December 2026),
on a drive that loses part of what it was not told to keep: in 100 cuts with QEMU 8.2.2 and 100 with 10.2.1 no disk said that it had a piece whose data
was not there. With the option `lazy_refcounts` of qcow2 some did, in 9 of 100 and in 13 of 100, so the trial does notice it. Oxhive makes no disk with that option,
and an image that has it can be imported: it is always written again, and the disk that comes out does not have it. A file that somebody puts by hand in the place of a disk
of Oxhive is not looked at for this.

When a disk is whole, the mark that says where it comes from is taken away, and Oxhive waits for the drive once more before it forgets
that. This last wait is a precaution: a version without it lost nothing in 36 cuts.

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
attack is enough for all. The second copy carries the mark too, and a node that keeps its backups
somewhere else takes it from there when the machine moves to it. Versions from before this do not know
it: update every server that shares a place for backups.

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

## Copies far away

The second copy can be in S3-compatible storage or in another Oxhive server. It is the same
repository as in a folder, always encrypted here before it leaves, and the passphrase stays here.

| Usual problem | Here |
|---|---|
| The stolen server deletes its copies too | A place in another Oxhive server can be given with a key that only adds: it neither deletes nor replaces a backup. What the key can really do is tried when it is set, and the page shows what was seen |
| A cut in the middle leaves half a copy that looks whole | The record goes last. What had arrived is used when it goes on |
| Two servers clean and write at once, without locks in the storage | Each one leaves a mark that says what it does and renews it. One that cannot renew it stops long before the others take it for dead |
| The copies take the whole connection | A limit in MiB per second for what is sent. What comes back, as when a machine is restored, has none unless a second limit is given. The headers of the requests count, and small pieces go many at once so that a slow answer does not become the limit |
| The program ends in the middle, on either side | What had arrived whole is used, also what arrived without its answer coming back. At most the 8 MiB on their way go again. What was arriving is deleted when the other server starts again |
| Something changes on the way, without HTTPS | The other side refuses it and it is sent again. What is read is read twice before saying that it is damaged |

To use another Oxhive server, its administrator chooses **Keep the copies of another server** and
gives the code that appears to the first one, which pastes it. The server that keeps them cannot
read them.

Encrypting costs between 3 and 4 seconds of one processor for each GiB that is stored, and about 1
when it is read back. That is from four runs of 1 GiB on a computer busy with other things. With all
of it in memory, limits of 8, 40 and 100 MiB per second were reached in both directions, and none was
exceeded by more than 1 %. The way back was measured with its own limit. On the drive of that computer the way there stayed below those of 40 and
100, at 20 to 37 and 23 to 57: there the drive that writes the copy is the limit.

On a slow line, or one that is cut:

- A backup goes in pieces of up to 1 MiB, with up to 8 MiB on their way at once. Each piece has five
  minutes, with all its tries. The pieces share the line, so it has to carry about 30 KiB per second;
  the limit cannot be set under 128 KiB per second, which leaves a margin.
- A piece that fails is sent again by itself, however long it had been going well until then. Only
  when it has failed at least three times and for about 45 seconds is the copy given up.
- What had arrived stays there. The next try is an hour later at most, or after the next backup, and
  goes on from there.
- If the storage refuses something, its reason is given, also when it answers and hangs up without
  waiting for the whole piece. A storage that cannot say for a moment who may come in, such as
  another Oxhive server whose list of keys cannot be read, is asked again and not taken for a refusal.

This was tried with cuts on purpose on one machine and with 100 ms of delay each way, not on a real
slow line. The 30 KiB per second are a calculation, not a measure.

What it does not solve:

- With a key that cannot delete, old copies pile up until somebody deletes them on the other side.
- There is one second place, not several.

### Copies that nobody can delete for a time

The second copy can be in a place where nobody can delete a backup before a date, not with the complete key and not as administrator
of the node that makes them. It is off until somebody turns it on. It is not the protection [by hand](#backups-that-cannot-be-deleted),
which only binds Oxhive: here it is the other side that refuses.

| Place | What is promised | What is not |
|---|---|---|
| S3-compatible storage with **Object Lock** | No key deletes a copy, nor makes its time shorter, before its date. Each object is locked in the mode called compliance, which not even the owner of the account takes away. What is written over is still below | Whoever closes the account, or has the drives of the storage. That the storage does what it says: only what a small object shows is tried |
| Another **Oxhive server** | No key deletes or replaces a copy before its date, and that server counts the days. Its page can make them more, and never fewer for what is there | Whoever has all the permissions in the system of that server, or its drive in their hands, deletes what they want. If the same person administers both nodes with the same password, there are not two |
| A **folder**, a drive or a network folder | **Nothing.** Whoever administers the node can write there, so they can delete. Marks such as `chattr +i` or the permissions of a file are taken away by the same person, so they are not offered as this | All of it. The page says so and offers the other two. A drive that is unplugged and kept somewhere else is the honest version |

**How it is chosen.** For S3, in the place of the second copy, **Nobody can delete them for**. For another server, there: in **From
other servers**. The one that sends cannot choose it, only see it. Each copy says until when.

**The storage is tried, not believed.** Oxhive writes a small object that is locked for ten minutes and, with the same key, tries to
delete it, also in the way that goes over the weaker kind of lock, to make its time shorter, to give it the weaker kind, and to make it
longer. Then it writes over it, deletes it as any program does, and reads the first one again. If any of that does not go as it should, the
place is refused and it says which. The page keeps the day when it was tried. After each copy the date of its record is asked for, and the
copy fails if the storage does not say it.

**What the bucket needs.** Object Lock, which most storages only give when the bucket is made and which brings versions with it. A default
time for the bucket is not needed, and is better left out: it would also lock the small objects that say who is working. The key needs to
read, list, write, `s3:PutObjectRetention` and `s3:GetObjectRetention`. To free space it also needs `s3:DeleteObject`,
`s3:DeleteObjectVersion` and `s3:ListBucketVersions`: here a key that can delete does no harm to what is locked. Without them, give the
bucket a rule that forgets old versions. Whoever steals a key that can lock can also lock for a hundred years, which deletes nothing and costs money: where the storage has it, as Amazon does, limit the days in the rules of the bucket.

**The pieces are shared.** A backup uses pieces that older ones wrote, so each new one has to make their time longer. A record is locked for
the days that were chosen. A piece is locked for those and half as many more, from 1 to 30 days more. So the next copies find it locked for long
enough, and it is only asked for again when that ran out. What is locked, and until when, is written beside the pieces in `terms/`, encrypted, so nobody asks one
by one. If those files are lost the pieces are asked for again, which costs requests and nothing else. Eight pieces of each copy are asked for all the same, and if
one is not locked, all are. The two files that hold the wrapped keys go like the pieces: a whole backup that nobody can open is not protected.

| For 1 TiB that does not compress, 30 days, with one copy each day | Requests each month | With the prices of Amazon |
|---|---|---|
| Asking for each piece in each copy | 31 million `HEAD` | $12.6 |
| Making each piece longer in each copy | 31 million `PUT` | $157 |
| **As it is done** | 2.1 million `PUT` | $10.5 |
| Keeping the TiB, to compare | | $23.6 |

Those are calculations, with $0.005 for each thousand `PUT`, $0.0004 for each thousand `HEAD` and $0.023 for each GB and month: look at the prices of your provider before counting on them. With 60 days or more it is half. Backblaze B2 says
that these requests are free. Counted in a test, `a_piece_used_again_is_locked_for_longer_without_asking_each_day`, with 60 daily copies that start with 20 pieces and get one more each day: 156 requests to make a time longer, against about 3 000 with one for each piece in each copy. On the days 15, 30 and 45 it is asked for all that there was at first, and on the others only for the piece that came 15 days before, and 8 `HEAD` in each copy to see that it is true.
In another Oxhive server there is no request for each piece: it reads `terms/` by itself, 16 bytes for each piece.

**The space.** What is locked cannot be deleted to make room, by anybody. What is deleted here takes space there until its date, and its pieces up
to 30 days more. The page says before how much that is, from the backups of the last month. A rule never fails because of a lock: it goes on with the others, and says until when each one is locked.
The cleanup says how much nobody uses and cannot be freed yet. If the place is another Oxhive server, there is a warning two weeks before it is full, counting what is added each
day. If it fills up, new copies fail and what is there stays. An S3 storage does not say how much is left.
There is also a warning when the last locked copy of a machine is about to end and no newer one has arrived.

**The points of the machines copied [to another site](#machines-copied-to-another-site) are not locked.** There is a new one every few minutes and only the last ones
stay: with a lock they would fill any drive. They are no defence against an attacker, and the backups are.

**By mistake.** The longest is 366 days, not the ten years of the protection by hand: that one can be undone by whoever has the drive, and this one by nobody. What is offered as usual is 30 days. Attackers were
inside for 14 days before they were noticed, in half of the cases that [Mandiant investigated in 2025](https://cloud.google.com/blog/topics/threat-intelligence/m-trends-2026); 30 days is twice that. It cannot be turned on without
accepting a sentence with the day before which nothing can be deleted. Fewer days, or none, count for what is copied later.

**The clock.** An S3 storage has its own. Another Oxhive server does not go by the clock of its system, which NTP or anybody with permission can put forward: it counts the seconds that the system has been on, which nobody changes.
Of the time that it was off only that clock knows, and each time it is believed for one day at most. So a lock can last longer than was said, and does not end before. If the node was off for a month, it ends 29 days late. If the file with that clock
is lost, it goes on from the last moment that is known, also late.

**Going back.** Whoever deletes with the complete key only covers what is locked, and can write rubbish above it. The page of the second copy says that something was deleted or written over, and when. Below it offers up to three moments,
the newest first, with how many lost backups each one brings back. Only those are offered at which the passphrase of the node opened what there was and there was some backup that is lost now. If a later one brings back all that an earlier one does, only the later one is.
So a new passphrase, or the same thing written twice, minutes before an attack does not move the date, and somebody who writes keys of their own over ours does not hide what was below. **Go back to before that…** puts back all that there was.
The pieces come back also if they were spoiled before that moment, because the name of each one says what it had. What came and went in the same second counts as being there, since some storages only say the second.
The copies made later stay if the same passphrase opens them. On a node that is new, the place says that there was a repository, asks for its passphrase, and then says the same moments. It never begins another one over it.

Only what opens the backups and their records are looked at for this. If somebody deletes only pieces, nothing is offered, and it is the verification that finds it, and then the date is chosen by hand. With the command:

```sh
oxhive-backup --repo place.json --key-file key history                         # and to when it can go back
oxhive-backup --repo place.json --key-file key --at 2026-12-24T10:15 list      # only looks. Also verify, config and extract
oxhive-backup --repo place.json --key-file key --at 2026-12-24T10:15 go-back
oxhive-backup --repo place.json try-lock
```

The time is in UTC, and `10:15` is the second 10:15:00. With milliseconds, as `history` writes it, it is what there was just before. `place.json` has `url`, `bucket`, `folder`, `region`, `key`, `secret` and `lock_days`.

**The passphrase.** Those copies are encrypted, and the passphrase is in the node that was attacked. If it is not written down somewhere else, nobody can delete the copies and nobody can open them. The recovery key is asked for back when the
repository is made, and the page says it again when the days are chosen. Somebody with the passphrase can also change what opens the copies: that is written over the old one, and going back brings it.

**Going back to an earlier version of Oxhive.** It does not know about locks. It opens the repository and goes on copying, without locking what it adds. Each locked copy also has the protection by hand with the same date, which that version respects. If it deletes something else in
an S3 storage, it is only covered. In another Oxhive server, a key that may delete is written as one that only adds, so an earlier version deletes nothing. If only the one that sends is old, what arrives is locked, but it does not say which older pieces it uses again: update both. Tried with the last version before this: it lists, adds and cleans in a bucket with locked copies, and nothing that was locked is missing. Its `oxhive-far`, in the folder of ours, refuses to delete every file.

**What was tried.** `.github/workflows/locked-copies.yml` does it every week, on servers that are thrown away afterwards. In MinIO, RustFS 1.1.0 and SeaweedFS 4.59: a bucket made with Object Lock is accepted and one without it is refused; with the complete key and the `mc`
of MinIO, which is not ours, everything is deleted and written over that can be, and Oxhive goes back and reads all of it. In MinIO also from the page and with a machine: the passphrase is changed two seconds before, **Go back to before that…** is pressed and both copies are whole; then all is deleted again, its node is lost, and a new one, with only the recovery key, brings it back the same to the last byte. Between two servers of ours: the key that may
delete asks for each file, also with the clock ten years ahead and after starting `oxhive-far` again. Not tried: any provider on the internet, Garage, Ceph, a node that is really off for days, and months of real time. In the tests the months pass by moving the clock of a made-up storage.

**What others do.** Veeam makes the time of each block longer by 10 or 30 days, for the same reason, and its hardened repository stops when the clock jumps more than a day, until somebody looks. Here it goes on, late. Kopia makes longer the time of everything, in a maintenance that
has to be turned on and has to run in time, and it does not do it in a copy of a repository. Here it is part of each copy, which does not end without it. Proxmox Backup Server does not support Object Lock, and with it on, its cleanup and its shared pieces go wrong. The users of
Xen Orchestra tell that joining an old backup with a newer one changes a file that was locked. Here nothing that was written changes. This is from their documentation and their forums, not from trying them.

### What a storage has to know how to do

| | Needed | Without it |
|---|---|---|
| Signature version 4, the bucket in the path of the address, one-piece `PUT`, `GET`, `HEAD`, `ListObjectsV2` | Yes | It does not work |
| A list that shows at once what was just written and deleted | Yes. It is tried when the place is set | It is refused |
| `DELETE` | No. It is tried, and the page says whether the key can | Old copies pile up. If it cannot delete, neither can whoever steals the key |
| Refuse to write over what is there | No. It is tried too. In many storages a key that can write can also write over, although it cannot delete, and then the page says so | Whoever steals the key can spoil the copies, unless the bucket keeps the versions of each object |
| Write only what is not there (`If-None-Match: *`) | No | Before writing a name it is looked for, and a new repository is read back. The names of the backups are random, so two servers do not choose the same one. Pieces have the name of their contents: replacing one leaves the same data |
| Versions of each object | No | With versions, what is deleted still takes space until the storage forgets the old ones: give the bucket a rule for that, or the figure of what was freed is not true there |
| Object Lock in compliance mode, for each object: dates in the headers of `PUT`, `PUT ?retention`, `ListObjectVersions`, and `GET`, `HEAD` and `DELETE` of one version | Only so that [nobody can delete for a time](#copies-that-nobody-can-delete-for-a-time). It is tried | That cannot be chosen there. Each object goes with its SHA-256, which those buckets ask for |

A piece that does not arrive is sent again, for some minutes. The task of the copy says at the end how many
needed it: with many, the storage or the network to it is what makes the copies slow.

SeaweedFS, Garage and MinIO (built from its latest source) were tried on throwaway servers: a
backup is sent, read back, deleted and cleaned. **No provider on the internet was tried**, Amazon
included, nor these three with a real network in between. The table also says what their makers and
their users tell, which we have not checked point by point:

| | Conditional writes | Deleting | Versions and lock |
|---|---|---|---|
| Amazon S3 | Yes, and a 409 that means "again" | By key and by policy | Both |
| MinIO | Yes. Some versions answer 404 when there is nothing: it is taken for a storage that has none | By key and by policy | Both. The lock was tried |
| RustFS | Not looked at | By key and by policy | Both. The lock was tried |
| SeaweedFS | Yes in recent versions | By key | Both, with corrections still arriving. The lock was tried |
| Garage | **No: it ignores the condition and replaces without a word** | With the right to write, for everything: there is no key that only adds | Neither |
| Another Oxhive server | Yes | A key may only add | It counts the days by itself. A key that only adds replaces no backup |

200 MiB, with no network in between: SeaweedFS took them in 0.66 s and gave them back in 0.19, MinIO
in 0.73 and 0.25, and Garage in 1.55 and 0.94. After deleting the backup, the three freed all of it.

A stolen key can delete everything in Garage. Use another place against that, or another Oxhive
server with a key that only adds.

## Only what changed

While a machine runs, QEMU notes which parts of its disks are written, and the next backup reads
only those. Every backup is still complete: the rest is taken from the one before, and any of them
can be deleted without touching the others.

Elsewhere, notes of this kind have missed changes, and it was known when restoring
([lesson 9](LESSONS.md)). So the notes are used only while nothing makes them doubtful: with another
QEMU, another disk, another size or a clock that jumped, everything is read. And every seven days
everything is read anyway and compared with them. If something changed and had not been noted, the
notes are never used again with that machine, an alert is raised, and its rule deletes nothing until
somebody looks.

The notes are in the memory of QEMU: after the machine has been off, the next backup reads
everything.

### What the check of each backup costs

Each backup is read back from the drive after it is made. The machine is not held for that: its
disks are free before the check begins. No other machine waits for it either, but the drive of the
backups is used.

- One made by hand is read at once, and its task ends when that ends. Those that the plan makes are read
  apart: first it makes the ones that are due, one machine after another, and then they are read one at
  a time, in the order in which they were made. Each one is a task of its own, **check backup**.
- While the plan makes backups no other check begins. If that goes on for half of the time between two
  backups of a machine, but never less than an hour nor more than 6, the checks go on beside it.
- Until it is read, a backup says **Not checked yet**. No rule counts it as good, and none deletes
  another because of it. Its machine is not copied again before its time for that.
- The ones that wait are written down in the data folder. After a restart they go on waiting, and one
  that was being read is read again from the beginning.
- If one is damaged and cannot be repaired, its machine is due again, an hour later at the soonest.
- With the notes, only what is new is read. Without them, which is the case of the containers, of a
  machine that has been off and of the reading every seven days, the whole backup is.
- While a machine or a container runs in the node, the check rests after each piece for as long as it
  took to read it, one second at most. It uses the drive half of the time, and lasts twice as long.
  With all of them off it does not rest. The making of the backup, which comes before, has no limit.
- In a second copy far away it does not rest. There, what is read has the limit that somebody chose.

For whoever makes a backup every hour, this is a calculation and not a measure. On a drive that reads
150 MiB per second, 2 GiB of changes take 14 seconds to read and 27 with the rests. A container of
100 GiB takes 11 minutes and 23. If the checks of all the machines together come near an hour, the
backups are still made on time, but more and more of them wait to be read. An alert says when one has
waited for more than a day: put them on a faster drive, or make them less often. The time of each one is in
**Tasks**. `packaging/trial/check-cost.py` measures it.

## Machines copied to another site

**Copy to the other site** asks for one thing: how many minutes of work may be lost at most, from 2
minutes to a week. From then on the server takes points of the machine, all its disks at the same
instant, and sends them to the second place, soon enough for each one to be there in time.

What the page shows is how far behind the copy is: the time since the instant of the last point that
is **whole there**. One that is on its way does not count. If it goes over the maximum, it says so
and an alert is raised. The last 12 points of each machine stay, apart from its backups, so they do
not use up the rule of these.

It is not a mirror: what was done after the last point is lost if the site is lost. Machines
protected by high availability cannot be copied this way yet. The setting is of the node: if the
machine moves to another one, it has to be set there. Signs of an attack are not looked for in the
points.

## Going on in another site

It needs the second place to be another Oxhive server. There, **Machines of other sites** opens the
copies with their recovery key. Do it before it is needed: on the day of a disaster the key may be in
the site that is gone.

A plan says which machines, in which order, how long to wait between them, and which network of here
is each one of there. If a number was used again there, only its last machine is offered, and the older
ones are under **Show older**. A machine with a network that the plan does not mention does not start.

It can also say the name and the number that each machine has here. Without them it keeps the ones that it
has there and, if a machine of here has them, it gets others: `web-restored101`, for example. When a
machine comes home with a name like that, the page proposes its old one if nobody has it here, and says
who has it if somebody does. A name of the plan that is taken is not changed for another in silence: a
rehearsal and a move do not begin, and say why before anything is touched. A takeover goes on with a free
one, because the other site is gone, and what the plan did says so.

It can be carried out in three ways:

| | What it does | What is lost |
|---|---|---|
| **Rehearse** | Starts the machines from their last copies without any network, measures it, and deletes them. Production does not notice | Nothing |
| **Move here** | The other site shuts each machine down, sends its last changes, and only then it starts here. Those of a step shut down at the same time, the last step first, and the page says which ones it waits for and since when. If one cannot be handed over (its guest has 3 minutes), all go on there. If the other site does not have it any more, or does not copy it, the plan says which one within half a minute or so | Nothing. They are off meanwhile |
| **Take over** | For when the other site is gone. They start from their last copies | What they did after them |

The disks go to the location that has the same name here, or else to the data folder. If that location
is [replicated](REPLICATED.md), they go to the data folder as well, because a disk cannot arrive there while its machine
runs. Once it has everything, it can be moved to that location without stopping.

A rehearsal says that they start and how long it takes. It does not say that people can reach them.

### Never both at once

Two copies of a machine on the network, with the same addresses and data that go apart, are worse
than none. So:

- Before a takeover starts anything, the other site has to confirm that it cut the network of its
  machine. If it does not answer within a minute, nothing starts.
- If it is known that the other site is off, a person can say so. **That is the one point where a
  mistake gives two**, and the page says it there.
- A machine that the other site can start asks before it starts. If the other site cannot be asked,
  it does not start, and an administrator can start it anyway. A server that comes back after a
  disaster therefore does not bring back the machines that already went on in the other.
- Either server may end in the middle of a move. What each one decides is written before it is done,
  and the next one goes on from there by itself. It does not if the plan was cancelled, if more than
  an hour went by, or if the server stopped four times with it: what was decided then may not be what
  is wanted now. The machines that had not been taken yet then go on where they were. If one is
  left off in both sites, the page names it and has the buttons to go on or to give it back.
- After a cut, that the other site is off is not taken for true again for a machine that had not
  been taken yet: it could have started there meanwhile, so its site has to confirm it.
- If a site cannot give back what it asked for, it says so and goes on trying.

A machine that was already running when both sites lose sight of each other goes on running. If
somebody says then that its server is off, and it is not, there are two until they see each other
again; then the first one loses its network.

### Coming back

It is the same way in the opposite direction: the second site copies the machine to the first, and
the first one asks for it. The first copy is whole. It arrives as a new machine beside the old one,
which stays off until somebody deletes it. If what was done in the second site does not matter,
delete the machine there and **give it back**: the first one can start it with what it had.

## What has not been tried

- **A real power cut.** Everything above is written to stand one, and the tests kill the processes
  at each step and compare the contents afterwards. But that does not lose what the system had not
  yet taken to the drive, and a power cut does.
- Restoring over a machine, and starting from a backup, with a Windows or a Linux that somebody
  uses. The tests check the disks byte by byte, not that a system goes on well.
- The clean room with real ransomware. Its limits come from reasoning and from made-up disks.
- The second copy at a storage provider on the internet, and there its lock.
- Two sites with a real line between them. The tests cut and delay the connection between two servers
  of the same machine.
