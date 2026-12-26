# Storage locations

A **location** is a folder of the node where disks can be: on another drive, or on a network drive
(NFS, SMB), which can be connected [from the page](#network-drives-from-the-page). The data folder is always there, under no name, and
machines made before locations existed stay in it without any conversion. Locations are managed in
"Storage", or in `/api/storage`.

Each disk has its own location, chosen when it is created, imported, restored or copied. The rest of
a machine (configuration, UEFI variables, TPM, initial configuration, sockets, and the space that a backup
of a running machine needs) stays in the data folder.

## What is in a location

```
oxhive-location.json          its identity: a random number
oxhive-disks/SERVER/lock      held while that server is running
oxhive-disks/SERVER/*.qcow2   the disks of that server
oxhive-machines/              copy of the configuration of protected machines
```

- The identity is checked before each operation. Without it, or with another one, the location is
  "not connected". And as the folder for disks is only created when the location is added, there is
  nowhere to write by mistake in the empty folder of a drive that is not mounted.
- Several servers can share a location: each one only touches its own folder, except for the disks of a
  protected machine that it has taken over from another node ([how](HA.md#the-copy-of-the-configuration)). Two servers with a copy
  of the same data folder cannot use it at once, because of the lock.
- A location without disks can be removed. The folder is left as it is.
- With the package, the service can only write in its own folder and in the network drives added from the page. For any other folder, add the location with
  `sudo systemctl edit oxhive`: `[Service]` and `ReadWritePaths=-/mnt/disks`. The hyphen lets the
  service start when the folder is not there. Write the place where the drive is mounted, and not a folder inside it:
  otherwise a drive that is pulled out and connected again is not seen until Oxhive restarts. Without that line, a drive that is mounted while Oxhive runs
  could be written until the next restart and not after it. So such a folder is not added, the page gives the line, and it warns about the locations that were
  there from before. The folder has to belong to `oxhive`, and not be in `/home`.
- To unmount the drive, stop its machines and Oxhive first: both have files open in it.

## Network drives from the page

*Storage*, *Add location*, NFS or SMB. `oxhive-shares`, a small service with root, mounts the drive in
`/var/lib/oxhive-shares/at/NAME`, and from then on it is a location like any other, with its identity in the drive: every
node that connects it, by whatever name or address, sees the same one. Nothing in the drive is erased or formatted.

- **It is not part of `oxhive-volumes`**, because they need opposite things. That one runs without network, with its own view of the
  files and without secrets. This one needs the network, has to mount where the others see it, and keeps passwords.
- **What can be asked of it is closed**: connect, disconnect, look. No options of mount, no folders of the node. It answers only to the user of
  Oxhive. Drives are mounted without devices, setuid or programs (`nodev`, `nosuid`, `noexec`).
- **Always `hard`**, NFS 4.0 to 4.2 and SMB 3.0 or 3.1.1. NFS 3 needs other services for its locks, and SMB 1 and 2 are not safe: they are refused.
- **It is connected again** after a restart of the node, or if somebody unmounts it: after 2 seconds, and up to a minute between tries. Meanwhile the
  page says why it is not. The folder is of root, so nothing can be written by mistake where the drive was.
- **Two nodes with the same host name** would be one for an NFS server (see "Two computers and the same disk"). So each node gives a name of its own
  before its first NFS drive, if the administrator did not write another one. It cannot change what this node had already mounted from that server.
- **Nobody waits for a server.** Each mount runs in a process of its own with a limit; the service answers what it knows without asking the drive.
- **An NFS server that has just started gives no locks** for up to 90 seconds, so that whoever had them can ask for them
  again. A drive that is connected in that time is waited for, and the page says so. After 2 minutes, which is longer than those 90 seconds, or
  if it is cancelled, it is disconnected again: without locks two nodes could write to the same disk.
- **The password of SMB** goes to the kernel directly: it is in no command line, log or answer. It is kept in
  `/var/lib/oxhive-shares/private/shares.json`, which only root can read, and **not encrypted**, because the node has to connect by itself after a restart.
  Use a user that is only for this. To change it, stop the machines that have disks there.
- **To disconnect it**, no machine can have disks there, and everything is written out first. If its server does not answer, that is refused after some
  12 seconds and the drive stays connected. It leaves only if nobody touched it since everything was written. If the server falls just after
  that, it is disconnected, and the page says that something may be missing. If the server is gone for good, it can be left behind, and what had not reached it may be lost. If
  this node still tries to send it, the page says so: until it ends, the drive must not be used from another node.

### Drives of blocks: iSCSI and NVMe over TCP

A shared folder can be used by several nodes at once. A drive of blocks cannot: it has a file system of its own, and
two nodes that write in it destroy it. So:

- **One node at a time.** It is prepared with ext4 and its protection against being mounted twice (MMP), which is written in the drive
  itself. Another node that sees the same drive is refused by the kernel, not by an agreement between nodes. For machines that move
  between nodes without copying their disks, or for high availability, use NFS.
- **Nothing is erased without showing what is there.** The page looks at the drive first and says what it holds. Preparing it needs a
  yes to that, and if something in the places that were read changed since then, it is refused and has to be looked at again. A drive that
  Oxhive prepared before is connected with what it has.
- **A node that did not leave it well**, because its power went, keeps its name in the drive. Another node takes it only after
  somebody says that the first one is off. The kernel still looks at whether that node writes there: some 20 seconds, but up to 12 minutes if the
  network of that node was slow just before, because the time is written in the drive. The page says at most how long and why, and it can be cancelled.
  In a trial, after a cut of 35 seconds, it was 256.
- **A drive that comes back with another identity**, as from a server that was restored, is another device for the kernel. What was
  mounted never works again, so it is unmounted and connected again by itself. What had not reached the server is lost, and it says so in the system log. A
  machine with disks there gets errors and is paused: it has to be stopped and started.
- **To disconnect it**, everything is written and the file system closed, and it is checked that no other program of the node still has the drive. If one
  does, the page says which, and the drive stays connected. Other drives of the same target go on. If its server is gone for good, what had not
  reached it is lost. With iSCSI, the empty session goes on trying until the server comes back or the node restarts: `iscsid` does not close it before.
  Leaving it behind just after the cut can take the kernel some minutes, because it waits first for what it was trying: until then the page says that it has not let go of the drive,
  and it cannot be connected again.
  **With NVMe, this node may have to be restarted before it can use the drive again**: in one of two trials on Linux 7.0 the kernel never let go of it. If the server can come
  back, wait for it: what was waiting is written then.
- **iSCSI needs the package `open-iscsi`** in the node. Its password (CHAP) is written only in the file of `iscsiadm`, which only
  root reads. NVMe needs the module `nvme_tcp` of the kernel, in some Ubuntu kernels in `linux-modules-extra`; the service loads it when it starts. Passwords and encryption of NVMe are not supported.
- **Neither of them encrypts** what goes through the network. Use a network that is only for storage.

### Does the server keep what it confirms?

An NFS server can confirm that something is written before it is on its drive. If its power goes then, machines
lose what they had already saved, databases included. This was measured with NFS 4.2 on Linux 6.8, with writes like those of QEMU: with
`sync` on the server its drive had 40 of 40 confirmed writes; with `async`, 0 of 40. The node cannot see which one it is, so the page asks. On a Linux server
the line of `/etc/exports` has to say it:

```
/export/machines 192.0.2.0/24(rw,sync,no_subtree_check)
```

`exportfs -v` shows what is in use. The answer is kept in this node, is `safe_writes` in `GET /storage`, and can be changed later. *No* and *I do not know* leave a
warning, and forbid nothing. For SMB nothing was measured, so it is always not known, and there is no warning.

## A network drive that does not answer

Whoever asks something of it may wait forever, without even being able to be killed. So the check
runs in a thread of its own, one at a time for each location, and nobody waits for it for more than
15 seconds; then the location is "not available" until that thread comes back. Machines with disks
there cannot be started or changed meanwhile. The others do not notice, not even at start: what a
disk in a location was made from is also written in the configuration, so that it is not asked.

The check also reads a piece of a disk that is in use, past the memory of the node, because the rest may be answered
from there. It matters because QEMU does not say it: while its drive hangs, a machine is still "running" and without
errors. *Storage* says which machines may be halted, and there is an alert after 5 minutes. Nothing is stopped or moved
by itself for that.

Mount NFS with `hard` (the default). With `soft`, a pause in the network becomes an error.
With `hard` a cut may still end in one, because the server can forget the locks of the node: see [below](#when-it-fills-up-or-fails).

## Two computers and the same disk

On Linux, QEMU locks every disk it opens and refuses one that another QEMU is writing to. The locks
are seen by other computers with NFS 4. With `nolock` or
`local_lock` they are not, and the "Storage" page warns about it.

**With NFS 3 do not rely on them.** QEMU asks the server whether another computer has the disk. In a trial with Linux 6.8 in
the server and in both nodes, and the lock service working in all of them, the server had the locks of the first node, refused to give them to the
second one, and answered that nobody had them when it was only asked: the second node opened the disk of a machine that was running.
So a folder that is mounted with NFS 3 is only for one node. A second one cannot add it, its machines cannot move without their disks,
and another node does not start them if the first one fails. In that node it works, and the page says all this next to it.
Two nodes that add the same folder in the same instant may both get it, but the moves and the starts on the other one are refused all the same.
The network drives that are added from the page never use it.
On Windows QEMU does not lock
disks: there the only protection is the lock of the folder, which does not cover the machines that
go on running after their server has closed.

**Each node needs a host name of its own.** An NFS 4 server knows a computer by its host name, and
nodes installed from the same image often have the same one. Then they are one computer for the
server, and each takes away the locks of the other. In a trial with two kernels (6.8, NFS 4.2), a
machine was running in the first node, and it stopped writing as soon as the second node mounted the
drive, before opening anything; then the second node could open the disk of that machine. With two
different names, the first one went on writing and the second one was refused.

So give each node its name **before the first mount**. Changing it with the drive mounted does not
help until the drive is mounted again: shut down the machines there, change the name, restart the
node, and look at the machines that were running, which may have lost what they wrote. If no disk is
there, there is another way: remove the location, unmount the drive in both nodes (and take it out of
`/etc/fstab`), and add it from the page as a network drive, which gives each node a name of its own.
A location with disks cannot change its folder: linked disks have the whole path of their base inside. The "Nodes"
page says when two servers are called the same, before any of them has a drive. The "Storage" page
says, next to a drive, when its server knows the node only by its host name (nothing else in
`/sys/fs/nfs/net/nfs_client/identifier`), and warns when two nodes managed from here are the same one.

**When a node dies, its locks stay for a while.** The NFS server keeps them until the time that it
gives to its clients (its lease, 90 seconds in Linux) has passed. Measured once, with NFS 4.2 and
90 seconds: another node could start the machine 103 seconds after the first one was cut off. Until
then the start is refused because of the lock, which is right, and it has to be tried again. An NFS
server that has just started also makes everybody wait, for up to the same time, before it gives new
locks.

## Settings of the disks

| Setting | Value | Why |
|---|---|---|
| `cache.direct` | `on` if the disk and those it depends on can be opened with `O_DIRECT`; if not, `off`. Always `off` on Windows | The cache of the host only repeats that of the guest. On NFS, moreover, a write kept in it can fail when it has already been acknowledged. Not everything supports `O_DIRECT`, so it is tried on the files themselves at each start |
| `cache.no-flush` | `off`, always | What the guest asks to be written out is written out. Nothing in Oxhive changes this |
| `discard` | `unmap` | What the guest deletes goes back to the location, where the file system allows it. Where it does not, nothing happens |
| `aio` | that of QEMU (`threads`) | It works on everything. `native` needs `O_DIRECT` and can hold up the machine while a file grows |
| `werror`, `rerror` | `stop` | See below |
| Preallocation | none | Disks take up space as they are written to |

## When it fills up or fails

Disks may add up to more than there is. "If disks fill up" says how much they could take, and how
much of it would not fit. There is a warning when less than a tenth is free (at most 50 GiB, at least
2), here and in the log of the server.

If there is still no space, or the drive returns an error, QEMU **pauses the machine** with the
request pending: the guest does not see an error, so it does not go on with a damaged file system.
Its page says which disk it is and what to do. Free some space or move the disk to another
location, which works with the machine paused, and resume it: the request is repeated. Once the disk is moved
the machine is still paused, and its page says that the disk is already in its new place and that only
"Resume" is missing.

After an error of the drive, resuming may fail again even if the drive works. An NFS server can forget
the locks of a node that it does not hear. There is no length of cut that is sure to be harmless: in trials
with Linux 6.8 on both sides, 30 seconds were enough when another node read the disk meanwhile, or only
listed its folder, and 240 when nobody touched anything. The file that QEMU has open then gives an error
for ever. The page says so after the first resume that fails, with a button that stops the machine by
force and starts it. What its system had not written yet is lost with that, as in a power cut. What is
already on the drive stays.

On a location without `O_DIRECT` (`cache.direct` is `off` there) more care is needed after an error while
writing. Linux forgets what it could not write out and goes on showing it, so the machine that starts again
may read something that the drive does not have, and that is gone after the next restart of the node. Once
the drive is well, restart the node before starting the machine again, or restore a backup.

The price is that a machine whose drive has an unreadable sector is paused each time it reads it.
Restore a backup on another drive.

### When qemu-img does not hear the drive

`qemu-img` makes the full copies, the imports and the new disks, and with the machine off it also grows disks and takes, deletes and goes
back to snapshots. When it ends it tells the drive to keep all, but in QEMU 8.2 it ends well also if the drive answers with an
error, and Linux tells that error only to the programs that had the file open. So Oxhive opens the file before `qemu-img` writes to it, and
asks the drive itself afterwards. If the drive refused something, the task fails with "the drive did not keep what was written to it". What
was new is deleted. A disk that was there already may have been changed or not: repeat it once the drive is well, or restore a
backup.
It was tried with full copies to a drive that gives errors for a moment (`packaging/trial/copy-drive.py`): without this, 3 of 3 were called
done and were different on the drive. With it the 3 were refused.

### What is read again and compared

A drive can also say yes and not keep what it was given. That is only seen by reading it again from the drive, so it is done when the
original is going to be deleted:

| | Compared | Why |
|---|---|---|
| Import of an image | Yes, as a step of its own that can be cancelled | The uploaded image is deleted once the machine is made. Until then it stays, also if the import is cancelled or fails |
| Move of a disk, machine off | Yes | The original is deleted |
| Move of a disk, machine running | No, QEMU confirms that everything is written | The guest goes on writing |
| Full copy of a machine | No | The original stays |

It is not free. With 10 GiB on an NVMe drive of a virtual server that read some 400 MB/s, a copy took 72 seconds. Comparing it took 34 more with
what the copy had left of the original in memory, and 52 more with both read from the drive.

### With the data folder on a full drive

Oxhive starts, lets people in and shows every machine as it is, paused or running: that is when the page is needed. "Storage"
says that nothing can be saved in the data folder and why. A small file is written there every minute to know it, because with a
thin pool behind, the free space of the folder says nothing about the pool.

- **Refused, with the reason:** whatever has to be written before it counts, such as machines, settings, people and permissions. What was there stays.
- **A migration that a restart finds halfway** and whose outcome cannot be written stops only its machine, which waits and says why. The other
  node is told neither yes nor no. With room again, restart the service of Oxhive.
- **Tried again without restarting anything:** the certificate made by Oxhive (it is used meanwhile, always the same one), the audit log, which writes down how
  many events are missing, and the addresses and tokens with which the modules find each other.
- **Lost:** what the programs say in their logs while there is no room. No program ends because its log cannot be written.
- **The networks of the node** are put back after a reboot, because what is put back is already saved. Changing them is refused.
- The very first start needs room: without it there is no password for anybody. The module of the cluster needs to write its log of decisions:
  if it cannot, it ends, it is started again later, and high availability decides nothing in that node meanwhile.

### What has been tested with full drives

With Oxhive as it is installed, KVM and guests with Debian 13 (`packaging/trial/full.py`):

- Three machines writing on the same drive of 3 GiB: all are paused, each page says why, and one on another
  drive goes on. Resumed with the drive still full, they are paused again.
- After freeing some space they went on for 225 to 341 MiB, until it was full again. Moving a disk with its
  machine paused freed 1.0 GiB at once, and all of them finished.
- The drive of the data folder full: its machines are paused and making another one is refused. Oxhive, started again
  like that, let people in, showed the machines paused and kept all its modules. With room again, the machines went on and
  settings were saved.
- In all of it, every piece of 1 MiB that a guest had been told was written was there (2048 or 3072 in each machine), and
  no guest saw an error of its disk.

## Moving a disk

The configuration says which file is the disk. It changes in a single step, once both files are
equal; before a file is created, or before one is no longer needed, it is written down in
`leftovers.json`, and files on that list that no machine has are deleted. So a crash at any point
leaves one good disk, and whatever is left over is cleaned, even if its drive comes back days later.

- **Stopped**: the file is copied as it is, with its snapshots, and read back and compared.
- **Running**: QEMU copies it (`blockdev-mirror`) while the guest goes on. When both are equal it
  holds the writes of the guest for an instant, the configuration is saved, and QEMU switches. If the
  server dies halfway, `moving.json` lets the next one finish or undo it by asking QEMU what it has
  open. If it dies in that very instant, the guest waits for its disk until the server is back.
  Here the copy is not read back: QEMU confirms that everything is written, and the original is
  deleted once QEMU has the new one in use and has closed the old one.
- Some versions of QEMU can lose a write when that copy begins: with one of them the disk only moves with the
  machine off. Which ones, and how to cure it, is in
  [MIGRATION.md](MIGRATION.md#a-fault-of-qemu-80-to-102-that-loses-writes).
- QEMU cannot copy the snapshots of a running machine, so with them the move is refused.
- The space of the old file is free as soon as it is deleted, also with the machine on or paused. The kernel
  keeps every file that a [confined](CONFINEMENT.md) program was allowed to touch until that program ends, even
  closed and without a name, so the file is emptied before it is deleted. That is done only if it is the
  same file that was there, it has no other name, no program has it open and no other disk is made from it. If any
  of that cannot be known, as in a network drive that does not tell who has a file open, it is only
  deleted: if the server of that drive does not free it, its space comes back when the machine is shut
  down. The same is done with a disk that is detached and then deleted, with what is left of a
  move that was cancelled, and with an installation disc that was taken out of the drive of a machine that
  is on. Deleting a snapshot deletes no file: its space goes back into that of the disk.
- A linked disk stays linked. The disks of a template do not move while others depend on them.
- One move, copy or import at a time.

A disk linked to another in a different location keeps its complete path. Moving the data folder, or
mounting the location somewhere else, breaks that link: the machine refuses to start and nothing is
lost, but the link has to be corrected by hand (`qemu-img rebase -u`).

## Together with the rest

- **Another node**: the locations of a node mean nothing in another one. A machine that is
  [migrated](MIGRATION.md) leaves its disks where they are if the other node sees the same locations. Otherwise it arrives whole in the data folder of its new node, linked disks included, or in the
  location of that node that is written when migrating it. Its disks in the locations of the source are deleted when the
  machine is no longer there, or when their drive comes back. While a disk is being moved, the machine
  cannot be migrated, and the other way round.
- **Restore**, also from the second copy: by default each disk goes where it was, or to the data folder if
  this server has no location with that name.
- **Test restores** always use the data folder.
- **Alerts**: `disk_space` also watches each location, and says when one is not available.

## What has been tested

Power cuts, with a drive that loses half of what it was not told to keep, and with the data folder on another one
(`packaging/trial/arrive-cut.py`): a full copy and a move to it, the move with the machine off and running. Of 45 cuts, in 12 there was no
machine yet, all of them of full copies. In the other 33 the disk was the same as the original.

On Linux 6.8 with KVM and QEMU 8.2, with a guest that never stops writing numbered sectors, which are
checked afterwards: moves between ext4, XFS, tmpfs and NFS 4.2 while it runs; a file system that fills
up; a drive that is unmounted; and an NFS server cut off by a firewall, also in the
middle of a move and while Oxhive restarts (it closes in 2 seconds, and the location is back seconds
after the network). A second NFS client, with
its own network and name but on the same computer, was refused the location and the disk.

iSCSI, with the target of the Linux kernel on the same computer (6.8, `open-iscsi` 2.1.9): a write halfway through a cut of 35 seconds arrived
whole; a drive was not taken away while another program had a disk open in it, not even in a view of its own; one that another node had not left
well was taken; and a server that was gone was left behind and connected again when it came back.

SMB 3 (Samba), NFS 4.2 and NVMe over TCP (the target of the Linux kernel), on Linux 7.0 and with the server on the same computer: cuts while something
was being written, which arrived whole; a disconnection refused while the server does not answer, that changes nothing; and a server that comes back. Those programs held no locks: a machine does, and its
cuts are in "When it fills up or fails".
With NFS, one program wrote without rest while the drive was disconnected: that was refused while it was in use, and the 875 files that it had closed were whole.

Not tested: a server that falls in the instant after everything was written out and before its drive is gone, two nodes with the same drive of blocks at once, and two separate computers.

## Encrypted disks (designed, not built)

1. Each disk is a qcow2 with LUKS inside, which QEMU reads by itself: no root, and the same on a folder, NFS, iSCSI or Windows.
2. Each disk has a random key of its own. It is kept wrapped with the key of its location, never as it is.
3. The key of the location is not in the location, nor in its backups. The person chooses where it is: a passphrase, the TPM of the node, or another node.
4. With a passphrase, machines there do not start by themselves after a restart until somebody writes it. The page says so before it is chosen.
5. With the TPM, they start alone. It protects a drive that is taken away, not a server that is taken away whole.
6. A recovery key is shown once, and has to be written back before the first disk is encrypted. Without any of the keys, nobody can recover it.
7. QEMU receives the key by its control socket, never in its command line, a file or a log. It is in its memory while the machine runs.
8. Snapshots, linked clones and moves keep the key of the disk. A full clone gets a new one. An existing disk is encrypted by moving it.
9. To another node, the key goes through the paired connection, only if that node can keep it too. High availability needs that before it accepts the machine.
10. Changing the passphrase wraps the keys again and does not touch the disks. Backups have their own encryption and do not depend on this one.

## LVM and ZFS volumes

On Linux a location can also be a **thin pool of LVM or a ZFS dataset**. Each disk is then a volume of
its own. Creating, growing, activating and deleting volumes needs root, and the VM manager does not
have it and must not. A small separate process, `oxhive-volumes`, does those things for it.

To use it, write `/etc/oxhive/volumes.toml` (there is an example in the documentation of the
package), look at the result with `sudo /usr/lib/oxhive/oxhive-volumes check`, and run
`sudo systemctl enable --now oxhive-volumes`. The pool then appears in "Storage", "Add location".

```toml
user = "oxhive"

[[pools]]
name = "fast"
lvm = "vg0/thin"        # group/thin-pool

[[pools]]
name = "tank"
zfs = "tank/oxhive"     # never the root of the pool
```

A ZFS file system or an LVM volume *with a file system, mounted by the system*, needs none of this: it
is a folder like any other.

ZFS keeps in memory what it has read, and gives it back when somebody needs it, in seconds. Linux says that
this cache is in use. Oxhive counts as free the part that nobody is using, above the least that ZFS keeps,
in the memory of the node on the page and when it looks whether a machine can grow, arrive or be tried.

### What is in a volume

**The same qcow2 image as in a file**, not the raw disk of the guest. So snapshots at the same
instant in all the disks, linked copies, backups and moves are the same as in a folder, and can be
mixed. There is another reason: the node looks at the devices that appear in it, and a raw disk
written by a guest can have LVM groups, RAID members or ZFS pools that the node would pick up as its
own. A device that starts with a qcow2 header, and whose end is never written, has none.

A file grows by itself; a volume does not. So it is made with room for everything that the image
could need: the disk, and once more for each snapshot. That takes up nothing until it is written. The
volume grows before a snapshot or a larger disk needs it, and never shrinks.

The snapshots of LVM and ZFS are not used, and `oxhive-volumes` cannot make them. Those that
an administrator makes are theirs: in ZFS they prevent deleting the volume, which then stays pending.

### Who can do what

| Who | Can |
|---|---|
| `oxhive-volumes`, root, without network | Only in the pools of the file: list, create, open, grow and delete volumes that it created |
| `oxhive-vm`, without privileges | Ask for that, and use the devices of the volumes that it has opened |
| The guest | Its disk |

- **Denied by default.** A pool that is not in the file cannot be named. The file and its folder have to
  belong to root, with nobody else able to write to them, or the process does not start.
- **It only touches its own.** A volume needs a name `oxhive-SERVER-…` *and* the mark it was given when it
  was created: a tag in LVM, a property of its own (not inherited) in ZFS. In LVM it must also belong to
  that thin pool. LVM checks the tag again in the same step that deletes it.
- **Who asks** is what the kernel says of the other end of the socket, not what it says of itself.
- **What is asked** is one line of at most 4 KiB with known fields only. Names allow lower case
  letters, digits and hyphens, and sizes have limits. The tools are run by their complete path, without a
  shell or any of its environment, and with limits of time and output.
- **Access** is given by changing the owner of that one node of `/dev`, after checking that the
  device behind it is that volume: by its identifier in LVM, and by asking the device in ZFS.

If somebody takes control of `oxhive-vm`, they have what it has: the disks of its machines, also those
of other Oxhive servers of the same user in the declared pools, which they can read and delete.
They can fill the pools. They cannot reach any other volume, pool or device, or run anything as root.
Someone with root needs none of this, and is not a threat it considers. It does trust the LVM and ZFS
tools and the kernel, which read what is in the pool, never what a guest wrote.

The earlier design passed an open file to QEMU instead of changing the owner of the device. It does not work
with the rest: `qemu-img` does not take the files of others, and snapshots, linked disks and the
recovery after a restart name the disks by their path. The node of the kernel disappears
with its volume, so the permission cannot end up on another one. Making a second node in a folder of our
own would have that danger, because the numbers of the devices are used again.

The unit of `oxhive-vm` lets it use the devices of LVM and ZFS, because systemd cannot say which ones.
What decides is still the owner of each one, and for the QEMU of each machine, its
[confinement](CONFINEMENT.md): it only reaches its own volumes, and those of its template to read them.

### What was written before

**A new volume never shows what a deleted one had.** ZFS does not, and LVM zeroes each block before using
it. That can be switched off in a thin pool, and then `oxhive-volumes` refuses the whole pool.

### When the pool fills up

- "Storage" warns as with a folder, and also when the *metadata* of a thin pool is 75% full. Without
  metadata nothing can be written even if there is space, so the free space that is shown counts both.
- When it is full, the machine is **paused** and goes on where it was once there is room.
- LVM by default holds the writes for a minute before saying that there is no space, and the machine seems
  frozen meanwhile. `lvchange --errorwhenfull y GROUP/POOL` pauses it at once; the page says so.
- If the metadata does run out, LVM makes the whole pool read-only: its machines are paused too, and what
  they had written out is still there. It needs their machines stopped, the pool deactivated
  (`lvchange -an`) and `lvextend --poolmetadatasize`. So extend it when the warning appears, which can be done
  with everything running.
- ZFS gives back the space of a deleted volume some seconds later.
- A volume is not emptied before it is deleted, because what the kernel keeps for a confined machine is
  the name of its device and not the volume. Measured with a confined machine that goes on after its disk
  leaves: the 1.49 GiB of a thin pool and the 1.53 GiB of a ZFS pool were free again within a minute.

### When something goes wrong

- The volume is written down in `leftovers.json` before it is created, as files are. After a crash it is
  either the disk of a machine or on that list, and what is on the list and in no machine is deleted.
- **A volume of this server that nobody knows about is shown, and never deleted automatically**: it may
  come from restoring an old copy of the data folder. "Volumes without a machine" in the menu of the location
  lists them, and an administrator can delete them one by one. That is refused if a disk was made from it,
  or if that cannot be found out. Those of other servers are shown too, but not deleted from here.
- Without `oxhive-volumes`, the machines that are running do not notice. Nothing can be started, created
  or deleted in its pools, and the page says why. What was going to be deleted waits.
- When the node shuts down, the machines are shut down without asking anything of `oxhive-volumes`, and
  before it, LVM and ZFS stop.
- A pool that is suspended or missing a drive is "not available". Each pool has its own turn, and
  if one of its tools hangs in the kernel nothing else is sent after it until it ends. The other pools
  and `oxhive-vm` go on.
- LVM suspends the pool for an instant during each change. If the command dies by force right then, the
  pool stays suspended, and its machines with it, until `lvchange --refresh` is used on the pool and then on
  its volumes. So `oxhive-volumes` never ends a command by force, and its unit lets them finish
  even if the service dies. The page names this case.
- The identity of a location is that of the pool itself (the UUID of LVM, the GUID of ZFS). Another
  with the same name is not accepted. A lock prevents two servers with copies of the same data folder
  from using it at once.

### What is not supported

It is refused with the reason: LVM without a thin pool, groups shared between computers (`lvmlockd`), and the
root of a ZFS pool as dataset. Raw disks of the guest on a volume, and importing volumes made by others,
do not exist either. LVM and ZFS below NFS or iSCSI have not been tried.

### What has been tested with volumes

On Linux 6.8 with LVM 2.03, ZFS 2.2, QEMU 8.2 and KVM, with real pools over files (not on whole drives), and
with `oxhive-volumes` running under its unit:

- On both: disks, snapshots, growing, moves to and from folders with the machine stopped and running, backups,
  restores and test restores, full and linked copies, and a machine that migrates to a volume of
  another server while it writes, or is cancelled halfway. The last tests are run with
  `OXHIVE_TEST_VOLUMES` (see `storage/volumes/tests.rs`).
- A pool filled by a guest that writes numbered pieces: it pauses, goes on after making room, pauses
  again, and every piece is there. With LVM, only with `--errorwhenfull y`.
- A thin pool whose metadata was filled up with 95,600 scattered writes: the warning came at 78%, the pool became
  read-only at the end, everything that had been written out was correct, and it worked again after extending it.
- Shutting down with the node a machine that writes to a volume, with `oxhive-volumes` out of reach. The order
  of the units is only what systemd says of it.
- What a new volume contains, read after deleting others full of data in the same pool.
- `oxhive-volumes` killed at random moments while creating, growing and deleting. Of 75 operations, 63 were
  cut short with LVM and 27 with ZFS: repeating them always reached the same end, and nothing was left behind.
- A suspended LVM pool, and a ZFS pool whose only drive stops answering and comes back: it is said at once, the
  other pools go on, and the pending writes finish afterwards.

Not tested: restarting the whole node (only deactivating the volume and closing its device, as a restart
does), a power cut, pools on real drives or with several of them, and newer versions of LVM and ZFS.
