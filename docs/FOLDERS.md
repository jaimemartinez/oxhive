# Folders of the node inside a machine

A machine can see a folder of its node as if it were its own, without copying anything and without a
network. It goes through `virtiofsd`, the program that QEMU uses for this (virtio-fs). Linux only, on x86-64.

## Setting it up

Nothing is shared until whoever administers the node says what can be. That is a file of root, and not a page:
a path that anyone could type in a page would be a way to read the node.

1. Install `virtiofsd` in the node: `apt update && apt install virtiofsd`.
2. Copy `/usr/share/doc/oxhive/folders.example.toml` to `/etc/oxhive/folders.toml` and write the folders there, each with a name.
3. Look at the result with `/usr/lib/oxhive/oxhive-folders check` and run `systemctl enable --now oxhive-folders`.
4. Give the user `oxhive-folders` permission over what is in them, as to any other user of the node. If the folder comes by NFS it is done [in its server](#a-folder-that-comes-by-nfs).

Then they are chosen on the page of each machine, *Folders of the node*. Each one is only read unless both the
file and the page say that it can be written. Inside a Linux, `mount -t virtiofs NAME /mnt`. Windows needs WinFsp and the
VirtIO-FS service of the VirtIO drivers; that has not been tried.

For a Linux to mount it each time that it starts, in its `/etc/fstab`:

```
NAME /mnt virtiofs nofail 0 0
```

With `nofail` it also starts where the folder is not there, as in a copy or a restored machine that comes without any.
Without it, a system with systemd stops at boot and waits for somebody at its screen. When the folder is not there, what is written in `/mnt` ends
in the disk of the guest: a service that needs the folder says so with `RequiresMountsFor=/mnt`, and does not start without it.

### A folder that comes by NFS

Mount it with NFS 4. With NFS 3 the node has to open more ports: [NFS mounted by hand](STORAGE.md#nfs-mounted-by-hand) says which, and how.

An NFS server usually takes the root of another computer for nobody (`root_squash`). That is good, and it does not have to be changed, but then `chown` in the node says
*Operation not permitted*. Permission is given in the server, and by number, because NFS compares the numbers of the users and not their names:

1. In the node, `id -u oxhive-folders` says its number, for example 997.
2. In the server, `chown 997 /the/folder` on the one that is shared, and on what is already in it if machines have to write there. That number may belong to another user of the server, who
   would have the same permission: in that case, change one of the two before.
3. The folders above it, if they come by NFS too, have to let anybody pass (`chmod o+x`), because the root of the node goes through them as nobody.
4. In the node, `runuser -u oxhive-folders -- ls /the/folder` has to work. With write permission, try also to create a file.

What the machines write there belongs to that number. Steps 1, 2 and 4 were tried with a server that takes the root of others for nobody; step 3 was not.

## Who may do it

It takes a permission over the whole node, *Share folders of the node with machines*, because what is in them is of the node
and whoever has the machine reads it. Whoever can only configure the machine neither adds them nor takes them away.

What is accepted is accepted for one machine in one node, and it is written apart from its settings, in
`folders.json`. A copy, a restored backup or a machine that arrives from another node wants the same names,
where they may be other folders with other things. So it does not start until somebody with the permission saves which ones it
may see. A copy of a running machine, an isolated machine, one that is run straight from a backup and one that another
site takes over come without any.

## What is lost

It is said in the same place where they are chosen.

| | |
|---|---|
| Moving it while it runs | Refused. Shut down, it can move, and in the other node its folders have to be accepted |
| High availability | A machine with folders cannot be protected, and a protected one cannot have them |
| More memory without restarting | From the next start |
| Suspending it, and snapshots with its memory | Refused: `virtiofsd` keeps a part of its own (what is open), and QEMU cannot write it down with the memory. Its folders are taken away first, and it is shut down and started |
| Going back to a snapshot with memory of when it had none | It works. It goes on without them, and has them again when it starts from zero |
| Snapshots of the disks, and backups | They work, without what is in the folders. An export says it too |

## How it is confined

`virtiofsd` reads what an unknown guest asks of it. It is treated as if that guest already controlled it.

- **`oxhive-folders`** is a small program with root, without network, that answers only the user that runs Oxhive. It is
  asked for a folder by its name, never by a path, and only gives those in its file. Folders of the system and of Oxhive
  are refused there, also those that have one of them inside. A path that goes through a link is refused as well: whoever can write in a
  folder above could make it lead somewhere else.
- **`virtiofsd` never has root.** Before it starts, the same program gives it a root of its own, where there is only `/usr` and the libraries, to
  be read, and the folder. No `/etc`, `/home`, `/var`, disks of machines or devices. Of `/proc` it has itself and the one number that it asks for. It has no network, sees no process but itself, cannot get
  privileges back, and Landlock and its own filter of system calls go on top.
- **Only to be read** is so in the kernel, not an option of `virtiofsd`: the folder is mounted that way for it.
- **A link inside the folder** that leads outside is resolved by the guest in its own files. If `virtiofsd` followed it
  anyway, there is nothing on the other side.
- **Permissions** are those of the user `oxhive-folders` and its groups. What the guest writes belongs to that user, never to root.
  The guest can mark a program of its own as `setuid`: whoever ran it in the node would run it as `oxhive-folders`. Nothing of Oxhive runs what is
  there, and a drive mounted with `nosuid` avoids it too. The filter of systemd against it cannot be used: it also takes away `openat2`, with which links are not followed.

QEMU has [the walls of always](CONFINEMENT.md). The launcher opens the socket of each folder and hands it over, so QEMU
cannot reach any other. What changes is that the memory of the machine is shared with its `virtiofsd`, and nobody else's.

## When something goes wrong

The machine matters more than its folders.

- **If `virtiofsd` ends**, the machine goes on without the folder, and its page and the list say so. It cannot be connected again
  while it runs: it comes back when the machine is shut down and started. Programs of the guest that were using it may wait for it.
- **If it does not move**, usually because the drive of the folder does not answer, it is said after some 20 seconds. The machine goes on, and so does the
  folder when the drive answers. If QEMU stops answering too, the folder is taken away from it.
  A drive that is only slow is not told as one that does not answer: while it does something for others, nothing is said until something has waited two
  minutes. Of a folder that comes by the network, and with btrfs or ZFS, what the drive does is not known: after those 20 seconds it is said that
  something has not finished, and that the drive may be only slow. Then the folder is only taken away after the two minutes.
  With NFS, trying to reach the server again is not taken for a step: only an answer of the server is.
- **If the folder cannot be opened** when the machine starts, it does not start, and says why. Without its folder, a guest could write what
  was meant for it in its own disk without anybody noticing.
- **`oxhive-folders` can be restarted** or upgraded. It only starts the others and looks at them.

## Going back to an earlier version

One from before the folders does not read a machine that has them. The page says which ones before it goes back. There, that
machine waits: it is on the list with the reason, nothing of it is changed or deleted, and if it runs it goes on running, with its
folders. The others work as always. With this version again, it comes back as it was.

- To go back for good, take the folders away from the machines first, and shut down those that run.
- A role of one's own with the permission to share folders gives everything but that there ([why](ACCESS.md#going-back-to-an-earlier-version)).
- The service is stopped, because that version does not have it, and it comes disabled with the newer one: enable it again.

## What it does not do

- Another drive mounted inside a shared folder is seen as an empty folder. Share it with a name of its own.
- Only the root of the guest can create files with the `virtiofsd` 1.10 of Ubuntu 24.04. Other users of the guest are refused, because it would have to become
  another user of the node, and it cannot.
- Changes made in the node are seen with a delay of about a second.
- Everybody who has a file locked is in the same guest: locks do not reach other machines nor the node.
- A drive that has a folder in use cannot be taken out until those machines are switched off.
- It is not there for ARM.

## The trial

`crates/oxhive-vm/tests/real/folders.py` uses a real `virtiofsd`, the unit of the package and a small Linux, in a machine that is thrown away afterwards: reading,
writing where it can and where it cannot, links that lead outside, what the process has in view and with which user, `virtiofsd` killed and
stopped, and the service restarted while the machine runs. It ends with 1 if Oxhive did not do what it should, and with 2 if the trial could not get to see it.

- With `--load`, 3000 files are taken one by one to a drive that is made slow, and nobody may say that it does not answer. One of its threads was up to
  32 s without a step, and it was not said, because the drive went on.
- With `--silent`, the drive stops answering while the guest writes to it. It was said after 18 and 19 s, the machine and its other folder went on, it could be stopped and started
  meanwhile, and when the drive answered again what was being written arrived whole. With a drive that fails, the guest is told so.

It passed whole in Ubuntu 24.04 (`virtiofsd` 1.10, QEMU 8.2) and in Debian 13 with its own kernel (6.12, QEMU 10.0). There the guest starts in about the same time as with QEMU alone.

- With `--drive=btrfs` (in both) and `--drive=zfs` (only in Ubuntu), where what the drive does is not known, a drive that did not answer was told after 17 to 23 s as one that may be only slow, and after
  120 to 125 s as one that may be lost. It was never affirmed that it does not answer. What was being written arrived whole each time. With QEMU stopped as well, the folder was taken
  away after 126 to 133 s, only that one, and the machine and its other folder went on.
- With `--drive=nfs` (in both), a server whose drive did not answer was told after 19 and 23 s as slow, and what was being written arrived whole. **A server that was gone was not told**: each time
  that the kernel tried to connect again it was taken for a step forward. It is corrected: in Ubuntu it was told after 125 s as one that may be lost, and what was being written arrived
  whole when the server came back. There the machine did not start again with its folder, because Oxhive asked, as root, which folder it was. Once its user has used the folder, the kernel 7.0 asks the server to be told of its changes (`directory_delegations` of the module `nfsv4`), together with the next question about it. A server refuses that to the root of others, and with it the whole question, once. The server is not asked any more. With QEMU stopped as well, there the folder
  was taken away after 123 to 126 s, after 183 to 190, or not in 240: each minute Oxhive asked its clock to a QEMU that did not answer, waited for a minute, and looked at nothing meanwhile. It does not ask it any more.
- With `--hung`, a QEMU stopped for 50 s with its folders well kept both. With one of its folders stopped too, that one was taken away after 26 s, the machine went on, and after
  starting again it had both.
- With `--hours`, seven programs of a guest used two folders at the same time for 4.5 hours in Ubuntu: 285,000 turns of writing 30 files, renaming, reading and deleting them, 850 files of
  100 MiB, and 3.4 million turns of a lock that two of them shared. Nothing was lost, changed or refused, also with the service restarted in the middle. What each `virtiofsd` takes for itself did
  not grow: 0.5 MiB, and 4 of its program. The rest that is counted as its own is memory of the machine, which it has mapped: 56 and 88 MiB at the end, and 331 after reading a file of 300 MiB at once.
  In Debian 13 the same 4.5 hours were 74,000 turns, 193 files of 100 MiB and 434,000 turns of the lock, on a slower computer, with the same result: nothing lost, changed or refused, and 0.5 and 0.6 MiB
  of its own for each `virtiofsd`, from the first hour to the last.

In a Debian that was itself a virtual machine, on an AMD processor, the guest took 31 to 47 s to start with the usual memory of QEMU, but 149 and 215 s, and another time more than 900 s, with the shared memory that
folders need. It was with QEMU alone, without Oxhive. Tried later in 3 models of AMD, it took from 89 to 222 s, or it did not answer in the 200 or 300 s that it was given, which was the usual. With that memory in 2 MiB pages reserved before (`hugetlb`),
which Oxhive does not use, it answered in 40 to 106 s, so it has to do with its small pages; why they do that is not known. On an Intel both took the same. If your node is a virtual machine, try one before relying on it.

Not tried: Windows, heavy use for days, and folders that come by the network with something other than NFS.
