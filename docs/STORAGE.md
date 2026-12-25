# Storage locations

A **location** is a folder of the node where disks can be: on another drive, or on a network drive
(NFS, SMB) that the system has already mounted. The data folder is always there, under no name, and
machines made before locations existed stay in it without any conversion. Locations are managed in
"Storage", or in `/api/storage`. A location can also be [on several nodes at once](REPLICATED.md),
without any network drive: most of this page does not apply to it, because it has no folder.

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
- With the package, the service can only write in its own folder. Add the location with
  `sudo systemctl edit oxhive`: `[Service]` and `ReadWritePaths=-/mnt/disks`. The hyphen lets the
  service start when the folder is not there. The folder has to belong to `oxhive`, and not be in `/home`.
- To unmount the drive, stop its machines and Oxhive first: both have files open in it.

## A network drive that does not answer

Whoever asks something of it may wait forever, without even being able to be killed. So the check
runs in a thread of its own, one at a time for each location, and nobody waits for it for more than
15 seconds; then the location is "not available" until that thread comes back. Machines with disks
there cannot be started or changed meanwhile. The others do not notice, not even at start: what a
disk in a location was made from is also written in the configuration, so that it is not asked.

Mount NFS with `hard` (the default). With `soft`, a pause in the network becomes an error.

## Two computers and the same disk

On Linux, QEMU locks every disk it opens and refuses one that another QEMU is writing to. The locks
are seen by other computers with NFS 4, and with NFS 3 if its lock service works. With `nolock` or
`local_lock` they are not, and the "Storage" page warns about it. On Windows QEMU does not lock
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
node, and look at the machines that were running, which may have lost what they wrote. The "Nodes"
page says when two servers are called the same, before any of them has a drive. The "Storage" page
says, next to a drive, when its server knows the node only by its host name (nothing else in
`/sys/fs/nfs/net/nfs_client/identifier`), and warns when two nodes managed from here are the same one.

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
location, which works with the machine paused, and resume it: the request is repeated.

The price is that a machine whose drive has an unreadable sector is paused each time it reads it.
Restore a backup on another drive.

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
- QEMU cannot copy the snapshots of a running machine, so with them the move is refused.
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
- **Alerts**: `disk_space` also watches each location, and says when one is not available. `copies_at_risk` and `copies_stopped`
  watch the disks [kept in several nodes](REPLICATED.md).

## What has been tested

On Linux 6.8 with KVM and QEMU 8.2, with a guest that never stops writing numbered sectors, which are
checked afterwards: moves between ext4, XFS, tmpfs and NFS 4.2 while it runs; a file system that fills
up; a drive that is unmounted; and an NFS server cut off by a firewall, also in the
middle of a move and while Oxhive restarts (it closes in 2 seconds, and the location is back seconds
after the network). A second NFS client, with
its own network and name but on the same computer, was refused the location and the disk.

Not tested: SMB, NFS 3 with its lock service, and two separate computers.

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
