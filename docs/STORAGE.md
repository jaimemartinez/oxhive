# Storage locations

A **location** is a folder of the node where disks can be: on another drive, or on a network drive
(NFS, SMB), which can be connected [from the page](#network-drives-from-the-page). The data folder is always there, under no name, and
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
- With the package, the service can only write in its own folder and in the network drives added from the page. For any other folder, add the location with
  `systemctl edit oxhive`: `[Service]` and `ReadWritePaths=-/mnt/disks`. The hyphen lets the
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
  **With NVMe, this node may have to be restarted before it can use the drive again**: on Linux 7.0 the kernel sometimes never lets go of it, also without Oxhive. It was seen when it had
  not noticed yet that its server left, so Oxhive waits until it does, 25 seconds at the most, before it closes the connection. Nothing waits for that but the task
  of whoever disconnects it. If the server can come back, wait for it: what was waiting is written then.
- **iSCSI needs the package `open-iscsi`** in the node. Its password (CHAP) is written only in the file of `iscsiadm`, which only
  root reads. NVMe needs the module `nvme_tcp` of the kernel, which the image has; the service loads it when it starts. Passwords and encryption of NVMe are not supported.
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
warning, and forbid nothing.

SMB, iSCSI and NVMe have the same question, and it matters more there. When an NFS server comes back without what it had confirmed, the node
notices and sends it again. With the other three nothing says it: the node connects again by itself, asks for everything to be written, and the server
answers that it is, about what it still has. It was seen in tests that cut a server with a cache in its memory: in 4 of them one confirmed write
was missing, twice with a plain NVMe drive, once with ZFS over NVMe and once with SMB, and the machine got no error. A location that was removed after its
server came back could also say that it had left well while a file in it was not whole. So:

- A drive that says that it has no cache is not asked about. Any other one is, when it is added.
- With *No* and *I do not know* the location has a warning, and if its server went away and came back, also when that was last.
- After such a break the drive is not said to have left well.

There are two ways out. One is in the server: a battery for its cache, or its cache off. The other one, for iSCSI and NVMe, is to
[write safely](#write-safely) from this node. The node cannot check the answer. How often it happens is
[below](#a-server-that-loses-what-it-had-confirmed). Where the setting is, as the documentation of each one says:

| Server | Setting |
|---|---|
| iSCSI of Linux (LIO) over a file | `targetcli /backstores/fileio create NAME FILE write_back=false`. It is chosen when it is made: stop the machines, disconnect the drive, delete that backstore, which leaves its file, and make it and its target again. Do not only turn off `emulate_write_cache`: as its source is written, the server then says that it has no cache and goes on having it. That was not tried |
| iSCSI of Linux (LIO) over a drive | None of its own: it is the cache of that drive |
| NVMe of Linux (nvmet) | None. It says that it has a cache whatever is below, so the question is asked although it may be a good one: what counts is the drive |
| A volume of ZFS, given by any of them | `zfs set sync=always` in that volume |
| Samba | `sync always = yes` in the shared folder |

Do not write `write through` in `/sys/block/…/queue/write_cache` of the node: it changes nothing in the server, and the node stops asking it to keep what it has.

What it costs, for 16 writes of 4 KiB at once in the disk of a machine, in a second: with iSCSI over a file, from 14,386 to 2,283 for a machine that never
asks for them to be kept, and from 556 to 2,290 for one that flushes after each one, as a database does.

### Write safely

**Storage → the menu of the location → Write safely**, for drives of iSCSI and NVMe that are connected from the page. The warning about the cache has the
same button. The server is asked to keep each write before the machine is told that it is done (FUA), so nothing that a machine saved is only in the memory of the server.

That only works in a disk that has all its blocks from the beginning. One that gets them as it is written lost some also like this. So:

- Each disk takes up its whole size, and what the system of the machine deletes is not given back.
- **The disks that are already there are written again**, one by one, and each one needs room for another one of its size meanwhile. Their machines can go on
  running, except with a version of QEMU that can lose a write in that copy: then they are left, and have to be stopped first.
- What is made later in that location, or moves there, is written like that too. What arrives in another way (a restored backup, a clone, an import, a machine that
  comes from another node) is left as it arrives.
- **The page names every disk that is left, and why**, and goes on warning until there is none. *Write those that are left* does it again.

| What is done with a disk that writes safely | What happens |
|---|---|
| A snapshot | It gets new blocks while the snapshot is there, so it is on the list until it is deleted |
| Growing it with the machine off | Its new part is written too, and it goes on being safe |
| Growing it with the machine on | It is on the list until it is written again |
| Moving it to another location | It is a normal disk there |
| A linked copy of a template | It only has what is different, so it cannot be done: separate it first |

The price, measured as above:

| | Never asks | Flushes each time |
|---|---|---|
| iSCSI, as usual | 14,386 | 556 |
| iSCSI, writing safely | 5,904 | 1,813 |
| NVMe, as usual | 7,214 | 944 |
| NVMe, writing safely | 6,225 | 1,270 |

So it is slower for what never asks, and faster for what does. If the server goes away while a disk is being written again, that one is not taken for good and the old one stays.
It does nothing for what is in that drive and is not a disk of a machine. SMB has no way to do this from here: set it in the server. What was tried and what was not is
[below](#a-server-that-loses-what-it-had-confirmed).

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

A repository of backups on such a drive is in the hands of [another process](PROTECTION.md#when-the-drive-hangs), which can be given up. This check is
not: its thread is of the server. If the kernel never lets it go, Oxhive goes on, and what is left of it after a restart stays until the node is restarted.

Mount NFS with `hard` (the default). With `soft`, a pause in the network becomes an error.
With `hard` a cut may still end in one, because the server can forget the locks of the node: see [below](#when-it-fills-up-or-fails).

## NFS mounted by hand

The drives that are added from the page need nothing else. A folder that is mounted by hand, with a line in `/etc/fstab`, needs the package
`nfs-common`: `apt update && apt install nfs-common`. While it installs, `apt` says that `rpcbind` is masked: it is what is wanted.

- **NFS 4** works then as it is, locks too. Write `nfs4` as its kind: it does not go down to version 3 by itself.
- **NFS 3** has its locks apart, and the server calls the node to give them. For that `rpcbind` has to answer at the port 111, and it answers
  anybody. So the image leaves it closed (`systemctl mask`), and a folder of NFS 3 says that `rpc.statd` is not running. If your server has nothing newer:

```sh
systemctl unmask rpcbind.socket rpcbind.service
systemctl enable --now rpcbind.socket
```

Besides 111, `rpc.statd` and the locks of the kernel listen at ports that are others after each start. So let in the server by its address, and not by ports:
with ufw, `ufw allow from 192.0.2.20`. To leave only this node with `rpcbind` would break the locks: it is the server that calls. *How it should be* goes on saying that it is open.

## Two computers and the same disk

On Linux, QEMU locks every disk it opens and refuses one that another QEMU is writing to. The locks
are seen by other computers with NFS 4. With `nolock` or
`local_lock` they are not, and some file systems have none. Such a folder is only for one node, as one with NFS 3: its machines cannot move
without their disks, and another node does not start them if the first one fails, unless they were already protected
([what happens then](HA.md#two-nodes-with-the-same-disk)). The "Storage" page says it.

**With NFS 3 do not rely on them.** QEMU asks the server whether another computer has the disk. In a trial with Linux 6.8 in
the server and in both nodes, and the lock service working in all of them, the server had the locks of the first node, refused to give them to the
second one, and answered that nobody had them when it was only asked: the second node opened the disk of a machine that was running.
So a folder that is mounted with NFS 3 is only for one node. A second one cannot add it, its machines cannot move without their disks,
and another node does not start them if the first one fails. In that node it works, and the page says all this next to it.
Two nodes that add the same folder in the same instant may both get it, but the moves and the starts on the other one are refused all the same.
The network drives that are added from the page never use it.

**Oxhive tries it, and does not only read how it is mounted.** Each node holds a lock in its own folder of the location. When a second node adds it, it asks the nodes that it is
paired with whether they hold theirs, and then tries to take it. If it can, the server keeps no locks, or one of the two does not send them, and the location is refused with the reason.
It is tried again when Oxhive starts and when another node appears there, and if it goes wrong later the page says so and no machine moves or starts there without its disks. If the other node does
not answer it is not known, and the page says that too. Two nodes that add it at the same instant do not see each other yet, so the first machine that starts there, or moves there without its disks, waits for
another look, up to 15 seconds. A node that is not paired is not asked. The lock that is tried is the one of the folder and not
one of QEMU. In a drive of blocks it says nothing: that one is only for one node at a time.

**A copy of a storage location**, as from a storage server that was restored or duplicated, has the same mark as the original. While a paired node uses the original, another one does not add the copy:
a machine that is protected could start with old disks. Nothing in either of them has to be deleted.

- **The copy takes the place of the original**: stop the machines that use the original, and turn off its server or unmount it in every node, so that nobody writes there any more. Then mount the copy in the same
  path in each node. They know it by its mark, and nothing has to be added again. A node that has another path for it can add it now. Look at the date of the copy before starting a machine: what was written later is only in
  the original, so keep it until you have seen that nothing is missing.
- **Both stay**: rename `oxhive-location.json` in the copy, and only there, and add the copy. It gets a mark of its own. If you renamed the one of the original by mistake, its page says that its
  mark is not there: give it its name back.
- **If the original comes back** while the copy is in use, the page says it within a minute, and no machine moves or starts on another node without its disks until only one is left.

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
then the start is refused because of the lock, which is right, and it has to be tried again. A node that was only cut off gives its locks back
some time after its network returns ([times](HA.md#a-node-that-is-cut-off-and-comes-back)). An NFS
server that has just started also makes everybody wait, for up to the same time, before it gives new
locks.

## Settings of the disks

| Setting | Value | Why |
|---|---|---|
| `cache.direct` | `on` if the disk and those it depends on can be opened with `O_DIRECT`; if not, `off`. Always `off` on Windows | The cache of the host only repeats that of the guest. On NFS, moreover, a write kept in it can fail when it has already been acknowledged. Not everything supports `O_DIRECT`, so it is tried on the files themselves at each start |
| `cache.no-flush` | `off`, always | What the guest asks to be written out is written out. Nothing in Oxhive changes this |
| `discard` | `unmap` | What the guest deletes goes back to the location, where the file system allows it. Where it does not, nothing happens |
| `aio` | that of QEMU (`threads`) | It works on everything. `native` needs `O_DIRECT` and can hold up the machine while a file grows |
| Threads for the disks (`iothread`) | none | See ["One thread for the disks"](#one-thread-for-the-disks) |
| `werror`, `rerror` | `stop` | See below |
| Preallocation | none | Disks take up space as they are written to |

### One thread for the disks

The system of a machine sees sectors of 512 bytes. Some drives only take blocks of 4096, and so does the server of a
[replicated disk](REPLICATED.md). For a write that is not of whole blocks, QEMU reads the block, changes its part and writes it back, and keeps
whatever else goes to that block waiting meanwhile. Until 10.0.15 that wait has a hole
([correction](https://lists.gnu.org/archive/html/qemu-stable/2026-10/msg00189.html)): a write that comes in from another thread just then is not
seen in time, and what one of the two wrote is lost without any error.

It takes two threads. Oxhive gives no QEMU a thread of its own for the disks, so everything that one asks of them takes turns: the
machine itself, its copies and moves, and the helpers that open disks. `qemu-img` and `qemu-nbd` also work in a single one, whatever they have on
its way at once. A test (`manager/flaws.rs`) fails if a QEMU is given such threads, which would be faster with several disks.
Before doing so, the QEMU that the machine runs has to be 10.0.15 or later, or the drive has to take sectors of 512.

Tried with QEMU 10.0.13 of Debian 13 and a guest with 32 programs that write sectors of 512 bytes in the same four blocks, each one its own sectors,
and read them again:

| | Writes | Sectors that went back to something older |
|---|---|---|
| As Oxhive starts it, a file on a drive of 4096 | 1,510,000 | 0 |
| The same over NBD, with 4096 as the least that the server takes | 1,473,000 | 0 |
| The same with a file, during a mirror | 17,000 | 0 |
| The same with a file, during a backup | 15,000 | 0 |
| With four threads for the disk, a file on a drive of 4096 | 18,000 | 46 |
| With four threads for the disk, over NBD | 10,000 | 10 |

The last four are from another computer, much slower. The server of the NBD rows was not that of the replicated disks, but one that asks for the same.

### Every disk is qcow2

Also the one that is on a volume of LVM or ZFS, or on a server. Besides what the format gives, it matters to whoever turns off the write cache of a
disk inside the machine, so that each write is kept before it is answered. QEMU 10.0.13 of Debian 13 has a fault there
([upstream](https://gitlab.com/qemu-project/qemu/-/work_items/5056)): if the disk is `raw` straight on a file, it may answer such a write without
having asked the drive to keep it. With qcow2 in between it does ask. A test (`qemu.rs`) fails if a machine is given a disk that it can write to in another format.

Tried with that QEMU, writing 40 times after a flush and looking at what it asks of the kernel:

| | Answered before the drive was asked to keep it |
|---|---|
| `raw` on a file, which Oxhive does not use | 40 |
| qcow2 on a file, with the cache of the node and without it, new and with its tables already made | 0 |
| qcow2 on a template, with a key, and with limits | 0 |
| qcow2 on a volume | 0 |
| qcow2 while it is copied to another place, and during a backup | 0 |
| qcow2 over NBD | 0 |

This is not the flush that is lost after an error of the drive, which is told [below](#when-it-fills-up-or-fails).

## When it fills up or fails

Disks may add up to more than there is. "If disks fill up" says how much they could take, and how
much of it would not fit. There is a warning when less than a tenth is free (at most 50 GiB, at least
2), here and in the log of the server.

If there is still no space, or the drive returns an error, QEMU **pauses the machine** with the
request pending: the guest does not see an error, so it does not go on with a damaged file system.
Its page says which disk it is and what to do.

**No space left, or no quota.** Free some space or move the disk to another
location, which works with the machine paused, and resume it: the request is repeated. Nothing is lost. Once the disk is moved
the machine is still paused, and its page says that the disk is already in its new place and that only
"Resume" is missing.

**Any other error.** The machine is not resumed, neither in its page nor through the API, and resetting it is refused too. Once the drive works, stop it by
force and start it: its page has a button for both. What its system was saving in the last moments may be lost, as in a power cut. What is
already on the drive stays.

Resuming would look better and be worse. When a drive gives an error, something that it had taken a moment before, and that nobody had asked it to keep yet, may be gone:
a server that started again with an empty memory, or a drive that was reset. QEMU only repeats the request that failed. That goes well,
and from then on the system of the machine believes that everything before it was saved. So does QEMU itself: a table of the disk that it had written just before
is not written again, and what depends on it is missing the next time that the disk is opened. After a forced stop there is nobody left who believes it.
`cache=directsync` does not avoid it, because that is the same write followed by the same flush. That is why Oxhive does not offer it.

**An error that nobody heard.** QEMU says only once why it pauses a machine, to whoever is connected to it at that moment. If Oxhive was stopped or starting again just then, it is lost. What QEMU
answers later tells a lack of space, but calls a quota that ran out and a drive that fails by the same name. Then the page says that it is not known, and a person chooses:

- **Resume**, if it was a lack of space. The drive of that disk is asked first to keep all that it was given. If it does not answer within 20 seconds, returns an error, or its location or its server stopped answering since the
  machine was last seen running, it was the drive: the machine is not resumed, and it is as any other error. If there is no sign of that, the machine goes on, and its disk is looked at when it is off. No sign is not a proof: a drive that forgot
  something and says that it is well cannot be told from here.
- **Force stop and start…**, if it was the drive or it is not known. The disks are looked at first, as after any error.

A disk of a replicated location is another matter: [nothing that was confirmed is lost](REPLICATED.md#away-for-more-than-5-minutes), so the machine is resumed once the location works.

Nothing resumes such a machine by itself, and resetting it is refused. One protected by high availability does not wait for anybody: it is taken for an error of the drive, stopped by force and started again.

- **Its next start looks at the disks first** with `qemu-img check`, whoever starts it and also after a restart of the node. It is the same for a disk on a volume of LVM or ZFS, which is also a qcow2 image. If one is damaged the machine does not start and its page offers
  "Repair…". Before anything is touched, a copy of the disk as it is goes to the data folder or to the location that you choose. If it does not fit there, or the drive does not keep all of it, nothing is repaired: the copy is read again from the drive and compared first. Repairing
  puts the tables right, but it does not bring back what the drive lost: check the files inside, or restore a backup. The copy in the data folder goes away with the machine, also when it moves to another node;
  one in another location has to be deleted by hand, and the task says its name.
  The disk is only called repaired once its drive has kept the repair and it has been checked again, read from the drive. If the power goes or the drive fails before that, the machine still says that it has to be repaired,
  and its page says where the copy is. A copy that did not end is called `.part`, and is worth nothing.
- **If a disk cannot be checked**, because it takes more than 10 minutes or because the check itself fails, the machine does not start either, and its page offers two ways:
  "Check…", without that limit, and "Do not check…", which lets it start as it is. Nobody but a person does the second: a damaged disk that is used gets worse. The check reads only the tables,
  some 160 MiB for each TiB that is in use, so it is normally a matter of seconds. High availability has less time, what is left of the deadline of its order.
- **A machine protected by high availability** does it without anybody: once its drives answer, it is stopped by force and started again as one that stopped by itself. That its disks have to be looked at is written beside them first, so the node that starts it looks at them, whichever it is. A node with an earlier version of Oxhive does not.
- **If the node died before it could write that**, whoever starts the machine cannot know it: the drive may have been failing. So if its location stopped answering, or its server
  went away and came back, in the last 24 hours, its disks are looked at in case. This can only happen in the time that there is: what is left of the order of high availability minus 8 seconds, or 2 minutes when
  a person starts it after its node died. On our PC 100 GiB in use took 1.2 to 1.5 seconds, and over a network it is more. If it does not end, the machine starts, and its page says that those disks are in
  doubt. They are looked at when it is off, without keeping anybody from starting it: that is why it is not done while it runs, when the tables on the drive are never all there. "Check now…"
  in its page does the same at once, with the machine off. The doubt goes with the machine if it moves with its disks where they are. An NFS server that restarted and that nobody here missed, or a node that lost its own memory of it in a
  restart, is not noticed.
- **While it moves to another node**, the move is given up and the machine stays paused where it was. It cannot leave, be suspended or have a snapshot with its memory
  until it starts again, not even switched off: the other node would not know that its disks have to be looked at.
- **A backup** that was being made is not kept, and there is not another one until the machine starts again and its disks are found sound.
- **One that is still arriving from a backup** goes on by itself when what failed is the backup that it reads from. If what failed is the drive that it arrives to, it is as above, and that disk
  is never taken for whole, because a part of what had already arrived may be missing: check the drive and make the machine again from its backup. Oxhive tells one from the other because what
  reads the backup answers with an error of its own. When that program was gone for more than half a minute there is no answer, and Oxhive goes by what it saw itself. If Oxhive was not running at that moment, it goes by
  whether that program answered with an error since then. If that does not tell either, it is an error that nobody heard, as above. A copy that shares disks with a running machine gets the same error from
  the drive of either of them, so it is also taken for its own. It is the same for the copy that goes on behind while the machine runs: it only goes on by itself if what reads the backup
  says that it answered with an error, or if there was no room. Oxhive asks it, and the copy stays stopped until it answers, however loaded the node is.

An NFS server can also forget
the locks of a node that it does not hear. There is no length of cut that is sure to be harmless: in trials
with Linux 6.8 on both sides, 30 seconds were enough when another node read the disk meanwhile, or only
listed its folder, and 240 when nobody touched anything. The file that QEMU has open then gives an error
for ever, and a new start opens it again.

**What happens to the locks then.** The server of Linux keeps those of a node for 90 seconds without a word from it, and after that it gives them to the first one that asks.
A node with a machine that writes is heard all the time. One that only holds the lock of its folder says something each minute, so for it a cut of a bit more than half a minute may be enough. The kernel
of the node writes `NFS: … lost 1 locks`, still believes that the file is locked, and gives an error to who reads or writes through it. Nobody else is told.

- **The lock of the folder is taken again by itself.** Oxhive writes one byte through it each time that it looks at the location, once a minute, and also when another node asks for it. If the kernel refuses that and
  takes the same through a file that was just opened, the lock was forgotten, and it is taken again. If the drive refuses both, it is the drive that fails, and the location says so.
- **The machines that were running are held back one by one.** Their disks may have lost their locks at the same time. Each minute the node asks the others whether they see the locks that QEMU has on them. Until one does, or the
  machine is another process, it does not move without its disks and no other node starts it. The page of *Storage* says which ones they are. What starts afterwards, and the rest of the location, is not affected.
  One that writes or reads finds the error at once and is paused, as above.
- **Oxhive does not make QEMU take them again.** In a trial with QEMU 10.0, turning its disk off and on (`blockdev-set-active`) first failed and then left it locked and running. But the kernel had already refused something that
  the machine wrote before, and nobody would tell its system. So it is stopped by force and started, as with any other error of its drive.
- **A machine that is held back when its node dies** is not started on another one until that node is back. That is the price of not guessing, and it needs both things within the same minutes.
- With locks that never reached the server, as with `nolock` in NFS 3, nothing is refused, so nothing is taken again, and a second node is refused that folder as always. The kernel of Debian 13 gives them to the
  server with NFS 4.2 whatever `nolock` or `local_lock` say.
- This is for NFS 4. With SMB it was not tried.

### A server that loses what it had confirmed

**This loss is of the server and not of Oxhive**, and any program that writes there has it. But Oxhive cannot hide it from the machines either, so it is said
[when the drive is added](#does-the-server-keep-what-it-confirms) and after its server came back.

A server of drives can say that a write is done when it only has it in its memory. That is right as long as
it keeps everything when it is asked to flush. But if its power goes and it comes back, the kernel of the node
connects to it again by itself with iSCSI, NVMe over TCP and SMB, without telling anybody that what was not flushed yet
is gone. The next flush goes well, and what was before it counts as saved.

Tried with real servers of Linux whose power was cut 20 times in each run while the node wrote 4 KiB at a time, eight at once, and
flushed after each one. A write counts as confirmed once its flush went well. What was missing afterwards:

| Server | Disk of a machine, as Oxhive makes it | The same with `cache=directsync` | What a person sees |
|---|---|---|---|
| iSCSI, LIO, confirms from its memory | 11 of 53,045 in 7 cuts; 9 of 52,213 in 5 | 2 of 36,514; 3 of 34,477 | Old data or none, without an error |
| NVMe over TCP, nvmet, confirms from its memory | 17 of 103,599 in 8 cuts; 30 of 120,098 in 10 | 21 of 81,137; 23 of 93,968 | Old data or none, without an error |
| SMB, Samba, confirms from its memory | 20 of 62,577 in 8 cuts; 12 of 67,932 in 7 | 6 of 54,660; 10 of 58,508 | The same, and in some cut also an error while writing |
| iSCSI, set to confirm only what it kept | 0 of 5,390 | 0 of 4,850 | Nothing is missing. It is few writes, so it is weak evidence |
| iSCSI or NVMe with a drive that loses nothing in a cut | 0 of 230,702 and 0 of 131,807 | 0 of 182,328 and 0 of 104,884 | Nothing is missing |

The two figures of a cell in the first three rows are of Ubuntu 24.04 and of Debian; the last two rows were only tried on Ubuntu. NFS is not in the table:
its client sends again what the server had not kept.

**ZFS in the node, over such a server, does not cure it**, although it notices it. With a pool over the iSCSI drive of the first row, `sync=always` and pieces of
16 KiB, written directly and not by a machine: in 20 cuts 23 of 88,074 confirmed writes were missing in a file, in 1 cut, and 106 of 71,501 in a volume, in 2. All of them give an
error when they are read ("Invalid exchange") instead of old data, and the pool says DEGRADED and goes on. A write smaller than its piece also fails there, until the
whole piece is written again. `zpool status -v` names the files with errors. `zpool clear` only forgets the count: what is missing comes from a backup. The
cause is the server: the same pool over the same drive, set to confirm only what it has kept, lost none of 147,753 confirmed writes in the file nor of 143,233 in the volume,
in 20 cuts, and stayed ONLINE in all of them. It was tried on Ubuntu, with one drive and iSCSI.

So what cures it is in the server: a drive or a controller that keeps its cache without power, or a server that is set to confirm only what is
kept. That it lost nothing here does not prove that every such server is like that. From the node, `cache=directsync` does not cure it.
What lost nothing with iSCSI and NVMe, in 437,523 writes and 80 cuts, was a disk that has all its blocks from the beginning and whose file asks for each write to be kept before it is
confirmed (`chattr +S`). A disk that gets its blocks as it is written lost 9 also with that. The first one is what [Write safely](#write-safely) does. Those figures are of a program
that writes through QEMU. With whole machines, and the page, it has not been tried yet.

On a location without `O_DIRECT` (`cache.direct` is `off` there) more care is needed after an error while
writing. Linux forgets what it could not write out and goes on showing it, so the machine that starts again
may read something that the drive does not have, and that is gone after the next restart of the node. Once
the drive is well, restart the node before starting the machine again, or restore a backup.

The price is that a machine whose drive has an unreadable sector is paused each time it reads it, and has to be started again.
Restore a backup on another drive.

### A fault of QEMU with the space that the guest gives back

If the guest gives back space (discard, TRIM) at the same moment that it writes next to it, QEMU could take that place away under the write, and
the image was damaged ([the correction](https://gitlab.com/qemu-project/qemu/-/commit/b8bfb1478d61512f851badd0d912c6661a2efee7)). It is corrected in 10.0.11, 10.2.4, 11.0.2 and 11.1, and in Debian 13 from
`1:10.0.11+ds-0+deb13u1` on. We looked for it in the source of each of those versions, and in the list of changes of the packages: those of Ubuntu 24.04 (up to `1:8.2.2+ds-0ubuntu1.20`)
and 26.04 (up to `1:10.2.1+ds-1ubuntu3.4`) did not name it.

Oxhive asks each QEMU that runs for its version. The alert `qemu` says which machines run one without the correction, until they are stopped and started again
with a newer one. It forbids nothing. Of a package of another distribution, which may have corrected it without changing the number, it says that it is not known. We have not made the fault happen: what is tested is what is said of each version.

### When qemu-img does not hear the drive

`qemu-img` makes the full copies, the imports and the new disks, and with the machine off it also grows disks and takes, deletes and goes
back to snapshots. When it ends it tells the drive to keep all, but in QEMU 8.2 it ends well also if the drive answers with an
error, and Linux tells that error only to the programs that had the file open. So Oxhive opens the file before `qemu-img` writes to it, and
asks the drive itself afterwards. What `qemu-img` could not write when it closed a disk, for example because there was no room, is only in what it says, so
Oxhive reads that too. If the drive refused something, the task fails with "the drive did not keep what was written to it". What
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

## The TPM of a machine

What a guest seals in its TPM has to be there after a power cut. So between QEMU and `swtpm` there is a process that gives the guest each answer only
when the state is on the drive, in a volume of 4 MiB with two copies that are written in turns: a cut leaves the state of before or the new one, and the guest had
been told of the one that is there or of none. A command that changes nothing, as most of those at a start, writes nothing. If neither copy
is whole, the machine does not start and says so: it never gets an empty TPM, which would look like lost keys.

- The volume is `tpm-volume` in the folder of the machine. With [high availability](HA.md) it is a file `NAME-tpm-….tpm` beside its first disk, or one more disk of the
  [replicated location](REPLICATED.md), with the same copies.
- Only the node that has the machine writes it, like its disks. The state has a number that only goes up. Restoring a backup or a snapshot also writes a new number, with the old keys, on purpose.
- It is not encrypted. Whoever can read the location can open what the machine sealed.
- A machine from an earlier version goes on with its keys: they go to the volume when it starts for the first time.

How it is made, and what was tried: [design/tpm.md](design/tpm.md).

## Together with the rest

- **Another node**: the locations of a node mean nothing in another one. A machine that is
  [migrated](MIGRATION.md) leaves its disks where they are if the other node sees the same locations. Otherwise it arrives whole in the data folder of its new node, linked disks included, or in the
  location of that node that is written when migrating it. Its disks in the locations of the source are deleted when the
  machine is no longer there, or when their drive comes back. While a disk is being moved, the machine
  cannot be migrated, and the other way round.
- **Restore**, also from the second copy: by default each disk goes where it was, or to the data folder if
  this server has no location with that name.
- **Test restores** always use the data folder.
- **Alerts**: `disk_space` also watches each location, and says when one is not available or takes few more files. `copies_at_risk` and `copies_stopped`
  watch the disks [kept in several nodes](REPLICATED.md).

## What has been tested

Power cuts, with a drive that loses half of what it was not told to keep, and with the data folder on another one
(`packaging/trial/arrive-cut.py`): a full copy and a move to it, the move with the machine off and running. Of 45 cuts, in 12 there was no
machine yet, all of them of full copies. In the other 33 the disk was the same as the original.

In the same way, the repair of a damaged disk was cut 16 times: each time either it was whole or its machine said that it had to be repaired, and the copy of before
was where its page said. With a drive that gives errors during the repair (`packaging/trial/copy-drive.py`), a program that does not ask the drive called
repaired 2 disks that were damaged on it, and Oxhive none. In a copy that runs out of room at each of its writes, that program called done the 2
that lacked their last tables, and Oxhive none.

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

## Encrypted disks

Each disk is a qcow2 with LUKS inside, which QEMU reads by itself: no root, and the same in a folder, in an NFS and in a volume. How it works, what it protects from
and what is built are in [ENCRYPTION.md](ENCRYPTION.md).

## LVM and ZFS volumes

On Linux a location can also be a **thin pool of LVM or a ZFS dataset**. Each disk is then a volume of
its own. Creating, growing, activating and deleting volumes needs root, and the VM manager does not
have it and must not. A small separate process, `oxhive-volumes`, does those things for it.

To use it, write `/etc/oxhive/volumes.toml` (there is an example in the documentation of the
package), look at the result with `/usr/lib/oxhive/oxhive-volumes check`, and run
`systemctl enable --now oxhive-volumes`. The pool then appears in "Storage", "Add location".

```toml
user = "oxhive"

[[pools]]
name = "fast"
lvm = "vg0/thin"        # group/thin-pool

[[pools]]
name = "tank"
zfs = "tank/oxhive"     # never the root of the pool
```

Debian does not carry ZFS ready made: it gives its source, in the part `contrib`, and it is built in the node for its kernel, and again with each new
one. It takes some minutes. Add `contrib` to the line of `trixie` in the sources of apt, and then:

```sh
apt update && apt install linux-headers-amd64 zfs-dkms zfsutils-linux && modprobe zfs
```

With Secure Boot the kernel refuses a module that nobody signed for it. That was not tried with ZFS.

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
do not exist either. A pool of ZFS over iSCSI was only tried
for [what it loses](#a-server-that-loses-what-it-had-confirmed), and without machines. LVM there was not.

### What has been tested with volumes

With real pools over files (not on whole drives), and with `oxhive-volumes` running under its unit. The first two of the list are run by
`.github/workflows/pools.yml` in Debian 13 (Linux 6.12, ZFS 2.3.9, QEMU 10.0.13). The others were tried only on Linux 6.8 with LVM 2.03, ZFS 2.2 and QEMU 8.2:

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
does), a power cut, and pools on real drives or with several of them.
