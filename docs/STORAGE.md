# Storage locations

A **location** is a folder of the node where disks can be: on another drive, or on a network drive
(NFS, SMB) that the system has already mounted. The data folder is always there, under no name, and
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
```

- The identity is checked before each operation. Without it, or with another one, the location is
  "not connected". And as the folder for disks is only created when the location is added, there is
  nowhere to write by mistake in the empty folder of a drive that is not mounted.
- Several servers can share a location: each one only touches its own folder. Two servers with a copy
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
  [migrated](MIGRATION.md) arrives whole in the data folder of its new node, linked disks included, and
  can then be moved to a location there. Its disks in the locations of the source are deleted when the
  machine is no longer there, or when their drive comes back. While a disk is being moved, the machine
  cannot be migrated, and the other way round.
- **Restore**, also from the second copy: by default each disk goes where it was, or to the data folder if
  this server has no location with that name.
- **Test restores** always use the data folder.
- **Alerts**: `disk_space` also watches each location, and says when one is not available.

## What has been tested

On Linux 6.8 with KVM and QEMU 8.2, with a guest that never stops writing numbered sectors, which are
checked afterwards: moves between ext4, XFS, tmpfs and NFS 4.2 while it runs; a file system that fills
up; a drive that is unmounted; and an NFS server cut off by a firewall, also in the
middle of a move and while Oxhive restarts (it closes in 2 seconds, and the location is back seconds
after the network). A second NFS client, with
its own network and name but on the same computer, was refused the location and the disk.

Not tested: SMB, NFS 3 with its lock service, and two separate computers.

## LVM and ZFS volumes: not done

Creating, growing, activating and deleting volumes needs root, and the VM manager does not have it
and must not. A ZFS file system or an LVM volume **with a file system, mounted by the system**, works
as any other folder. For the volumes themselves the design is:

- `oxhive-volumes`, a small process with root, started by the system and not by the supervisor, with
  a Unix socket that only the user of `oxhive-vm` can open.
- A configuration owned by root lists the thin pools and ZFS datasets it may touch. The other side
  names a pool of that list and a volume, never a path or a command.
- Few operations: list, create, grow, delete, snapshot, and *open*. Volumes are named
  `oxhive-SERVER-ID`, and it refuses to touch any other.
- *Open* activates the volume and passes the open file through the socket, so QEMU receives a
  descriptor (`/dev/fdset`) and nobody has to change the permissions of `/dev`.
- It reports the space of the pool, data and metadata: a thin pool without metadata is worse than a
  full one. The machine is paused as with a folder.
- Volumes would hold qcow2 at first, so that snapshots, linked disks and moves do not change.

What is missing to do it well is a place to try it: pools that fill up, a helper that dies halfway
and volumes that stay active. Doing half of it would risk disks.
