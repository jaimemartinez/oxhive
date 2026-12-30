# Locations

[Español](es/21-locations.md)

At the end of this chapter your machines will have their disks where they should be: the database on the fast drive, the films on the large one. You will move them without
turning anything off, and you will know what to do when a drive fills up. You need [The ideas of storage](20-storage-ideas.md).

## What it is

A **location** is a place of the node where disks can be. It has a name, and behind it there is a folder, a [network drive](22-network-drives.md), or a pool of [LVM or ZFS](#lvm-and-zfs).

![A node with its data folder and two locations. The data folder has the settings of the machines, and the locations have only disks](img/21-where.svg)

There is always one, the **data folder** of Oxhive. The settings of all the machines are there, and so are the disks for which you do not say anything else. While there is no other, the page does not ask you where to
store each disk.

A machine can have its disks in different locations. The settings and the UEFI variables stay in the data folder, wherever the disks are. The TPM does too, unless the machine is protected by high availability: then it is beside its first disk.

### Where to keep each disk

![Three questions lead to a network drive, an SSD of the node, a large hard drive, or the data folder](img/21-which.svg)

> **Good to know.** Two machines that work a lot do not improve by having two locations on the same drive. What counts is the drive behind.

## Add one

The example is a second drive, already formatted, that the system mounts in `/mnt/fast`.

1. Have the system mount it always in the same place, with a line in `/etc/fstab`. With the option `nofail`, the node starts although the drive is not there. `lsblk` says the name of the drive, `/dev/sdb1` here:

   ```sh
   mkdir -p /mnt/fast
   echo "UUID=$(blkid -s UUID -o value /dev/sdb1)  /mnt/fast  ext4  defaults,nofail  0  2" >> /etc/fstab
   systemctl daemon-reload
   mount -a
   findmnt /mnt/fast
   ```

2. Make a folder for Oxhive and let the service write there:

   ```sh
   install -d -o oxhive -g oxhive -m 700 /mnt/fast/oxhive

   # In the editor that opens, the two lines of the next block,
   # between the two comments: what is below the second one is thrown away
   systemctl edit oxhive
   systemctl restart oxhive
   ```

   ```ini
   [Service]
   ReadWritePaths=-/mnt/fast
   ```

   The hyphen lets Oxhive start when the drive is missing. Write the place where the drive is mounted, not the folder inside: only the user `oxhive` can write in that folder anyway, and
   a drive that is pulled out and connected again is seen without restarting Oxhive. When it restarts, the machines go on running, except those protected by [high availability](62-high-availability.md), which may start on another node. These commands were not run for this chapter: the
   location was tried on a server started by hand, which needs none of them.
3. In **Storage**, press **Add location…**. In **Name**, `fast`. In **Kind**, **Folder**. In **Folder**, `/mnt/fast/oxhive`.
4. **Add**. It is in the list, **Ready**, with what is free.

![The page Storage with the data folder and two locations, one of them on a network drive](img/21-page.png)

**Encrypted disks**, below the list, is another matter: [Hardening](55-hardening.md#8-a-drive-that-somebody-takes-away) says when it is worth it.

From now on, each dialog that makes a disk asks for its **Location** and says how much is free in each one.

Oxhive leaves a small file in the folder, its **mark**. If one day the drive is not mounted, the folder is still there and is empty. Without the mark nothing is written in it. Otherwise the disks would go to the drive of the system, and
would disappear from sight as soon as the other one came back.

## Move a disk

![The machine runs all the time while the new file fills up. When both are equal it changes to the new one, and the old one is deleted](img/21-move.svg)

1. On the page of the machine, in **Disks**, open the menu of the disk and choose **Move…**.
2. Choose where. **Move**.
3. A line says how much is done, and **Cancel** leaves the disk where it was.

The disk 1 of the shop, with 42 MiB written, moved in a second while its orders went on coming in. None was missing. Only what is written is copied, so a disk of 1 TiB with 50 GiB written takes the time of 50.

With the machine off it works too, also with its snapshots, and the copy is read back and compared before the original is deleted. With the machine running, QEMU confirms that everything is written, and the copy is not read again.

> **Careful.** While a disk is being moved it needs room in both places. If the machine writes faster than the new drive can, it does not end: do it at a quiet hour.

At any moment there is one good disk. If the power goes halfway, Oxhive ends the move or undoes it when it comes back, and deletes what was left over.

## Make room

When a drive has less than a tenth free, the page and the [alerts](70-every-day.md) say it. In the menu of the location, **Free space…** gathers what can be done:

![The dialog to free space, with the machines that take the most and a button to release or to move each one](img/21-free-space.png)

| | What it does | What it costs |
|---|---|---|
| **Release** | Gives back what the system of the machine deleted | Nothing. It needs the [guest agent](10-machines.md) |
| **Move…** | Takes a disk to another location | Time |
| **Volumes without a machine** | On LVM and ZFS, what nobody uses | Look first: it may be the only copy of a disk |
| **Old backups** | Opens the page of the backups | Fewer days to go back to |
| **Installation discs and images** | Opens their page | Downloading them again |

An installation disc is only needed while you install. In **Images**, **Installation discs**, the column **Used by** says which machines have it in the drive, and which ones will have it **from its next start**. **Delete…** takes the file from this node.

If a machine has it, also one that is off, or one that will have it from its next start, the answer is **The ISO is assigned to machine 100**, with the number of yours. On the page of that machine, in **Disc in the drive**, press **Change or eject…**, and delete it then.

[Snapshots](24-snapshots.md) also take room, on the page of each machine.

## A drive that fills up

If you do nothing, it fills up. We made a location of 1.5 GiB on purpose, moved there the disk of the orders, and copied a film of 1 GB inside the machine. 31 seconds later the machine was **Paused**, and its page said:

```text
Paused: there is no space left in location small for disk 1. Nothing was lost. Free some space there, or move the disk to another location, and then resume the machine
```

1. Make room, or press **Move the disk…** on its page if there is another location with room. A paused machine can be moved too.
2. **Resume**.

If there is still no room, it is paused again. We tried it, and nothing happens. After making room, the copy of the film ended as if nothing had occurred. The orders were all there, and the photographs were right. The only trace is this:

```text
order 106 at 15:21:39
order 107 at 15:21:50
```

The order that should have come at 15:21:44 waited while the machine was paused.

Those who use a paused machine see that it does not answer. All the machines that write on that drive are paused, one after another, each when it needs more room. That is why the warnings come earlier.

## A drive that is not there

We took the drive of a location away, with the machine off. In a few seconds the page **Storage** said **Not available**, and the machine did not start:

```text
Location second is not connected: it is expected in …/second, and its mark is not there. Mount its drive and try again
```

The empty folder went on being empty. When the drive came back, the location was **Ready** by itself. The machines that are in other locations do not notice anything.

## LVM and ZFS

These two are for whoever already manages the drives of the node with them. The location is not a folder but a **pool**, and each disk is a volume of its own, that the tools of the system can see. They need root to make volumes, and Oxhive does
not have it, so a small separate program does only that. It has to be told which pools it may touch:

1. Write them in `/etc/oxhive/volumes.toml`:

   ```toml
   user = "oxhive"

   [[pools]]
   name = "fast"
   lvm = "vg0/thin"        # group/thin-pool

   [[pools]]
   name = "tank"
   zfs = "tank/oxhive"     # never the root of the pool
   ```

2. Look at the result, and turn the program on:

   ```sh
   /usr/lib/oxhive/oxhive-volumes check
   systemctl enable --now oxhive-volumes
   ```

3. In **Add location…**, the pools are in **Kind**, such as **LVM vg0/thin**.

LVM has to be a **thin pool**. Two warnings are only of LVM:

- Its thin pools have a small separate space, the metadata. If it runs out, the whole pool can only be read. The page warns at 75%. Extend it then, with everything running: `lvextend --poolmetadatasize +1G vg0/thin`.
- When a pool is full, LVM by default holds the writes for a minute, and the machines seem frozen. With `lvchange --errorwhenfull y vg0/thin` they are paused at once, and the page says why.

This part was not tried for this chapter. It comes from [the trials of the technical page](../STORAGE.md#what-has-been-tested-with-volumes).

A ZFS file system, or an LVM volume with a file system that the node has mounted, needs none of this. It is a folder like any other.

## Take one away

1. Move its disks: the menu of the location says how many there are. Also those that are [detached](12-change-while-running.md).
2. **Remove…**. Oxhive stops using it, and what is in the folder stays.
3. To take the drive out, unmount it. If the system says that it is busy, a machine still has something open there.

## What goes wrong

**Location … is not connected: it is expected in …, and its mark is not there. Mount its drive and try again.** The drive is not mounted, or another one is mounted in its place. `findmnt /mnt/fast` says what is there.

**There are … disks in …: move them to another location first.** A location with disks cannot be removed.

**Not enough free space there: 1066 MiB are needed.** It counts what the disk has written and 1 GiB that is always left free.

**This disk has snapshots, which can only be moved with the machine stopped: shut it down or delete them.** QEMU cannot copy the [snapshots](24-snapshots.md) of a disk in use.

**Only … GiB are free. When it fills up, the machines that write there are paused until there is space.** Now is the good moment: [Make room](#make-room).

**A drive stopped answering, so the disk stays as it was.** Look at the drive, or at the network that leads to it. Then try again.

**There is already a location called …** and **That folder is already part of location …** say what they mean. A folder is one location only.

**In … there is 1 volume without a machine. Oxhive does not delete them by itself.** Only on LVM and ZFS. It can come from an old copy of the data folder. **Volumes without a machine…** shows them with their dates. If you do not recognise one, leave it.

## Try it

**1.** You do not need another drive to practise. Make a second location in a folder of the same drive, and move a disk of a running machine there and back. Did the machine notice?

<details><summary>Answer</summary>

It should not. Leave `ping` running to it, or a program that writes the time each second, and look for holes. Afterwards remove the location: the page does not let you while there is a disk in it.

</details>

**2.** The drive of the machines is at 95%. You have a location on the network with a lot of room, a machine with an archive of 400 GiB, and another with a database of 30. Which one do you move?

<details><summary>Answer</summary>

The archive. It frees much more, and it does not notice the longer wait of the network. The database does, with each change that it confirms. Before that, try **Release** with both: it may be enough.

</details>

**3.** After a restart of the node, a location is **Not available** and three machines did not start. What do you look at, in order?

<details><summary>Answer</summary>

What the page says of the location. Then whether the drive is mounted, with `findmnt`, and whether the system sees it at all, with `lsblk`. If it is there and not mounted, look at its line in `/etc/fstab`. When it is mounted, the
location comes back by itself, and you start the machines. If the drive is dead, [Restore](31-restore.md) them in another location.

</details>

## Every function

| Function | Where | What it is for, and its limits | Who may use it |
|---|---|---|---|
| **Add location…** | **Storage** | A folder, a network drive or a pool | Administrator of everything |
| **Free space…** | Menu of a location | What can be done to have more room | Whoever sees it. Each action asks for its own permission |
| **Copy the path** | Menu of a location | To use it in a terminal | Whoever sees it |
| **Volumes without a machine…** | Menu of a location of LVM or ZFS | Look at them, and delete them one by one | Administrator of everything |
| **Confirmed writes…**, **User and password…**, **Disconnect…** | Menu of a network drive | [Network drives](22-network-drives.md) | Administrator of everything |
| **Remove…** | Menu of a location | Stop using it. Without disks only, and never the data folder | Administrator of everything |
| **Move…** | Menu of a disk, on the page of its machine | Take it to another location. One at a time in the node | Administrator of the machine |
| **Cancel** | The same page, while it moves | The disk stays where it was | Administrator of the machine |
| **Delete…** | **Images**, **Installation discs** | Deletes the file of a disc. Not while a machine has it, or will have it from its next start | Administrator of everything, or a role that may manage images |
| **Location** | When a disk is made, imported, restored or copied | Where it will be. It is there with two locations or more | |

What each column of **Storage** says:

| Column | |
|---|---|
| **State** | **Ready**, **Needs attention** or **Not available**. The reason is above the list |
| **Place** | The folder, or the server and its folder |
| **Disks** | How many disks of machines are there |
| **Stored** | What they take now |
| **If disks fill up** | What they could take, and how much of it would not fit |
| **Free** | What is free in the drive, for everybody who uses it |

The tab **Drives** is about the drives themselves: [The health of the drives](23-health-of-the-drives.md).

## To know more

- [Storage locations](../STORAGE.md): what is in each folder, how a move survives a power cut, and what was tried.
- [The API](../API.md): `/storage`, `/vms/{id}/disks/{index}/move` and `/isos/{name}`.
- Next: [Network drives](22-network-drives.md).
