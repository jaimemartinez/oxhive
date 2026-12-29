# Restore

[Español](es/31-restore.md)

At the end of this chapter you will know which way back suits each disaster, and you will have used all of them. You need a backup:
[Backups](30-backups.md) makes one. If something is broken now, go straight to [Which way](#which-way).

> **Good to know.** Do not hurry. While you think, nothing gets worse if you do not delete anything. Do not delete the broken machine, and do not
> delete its backups, until the restored one works.

## Which way

![Four questions lead to one of five ways: browse the files, the copy that is left, start without network, restore over, or as a new machine](img/31-which-way.svg)

Ask the four questions in order. The ways differ in what happens to the machine that you have, and in how long you wait:

| Way | What it does to the machine that you have | When you can use it |
|---|---|---|
| **Browse files** | Nothing | In seconds |
| **Restore…** | Nothing. It makes another one | When all of the copy has been written |
| **Start from the backup…** | Nothing. It makes another one | In seconds, while the copy is written |
| **Start without network…** | Nothing. It makes another one, alone | In seconds |
| **Restore over the machine…** | Its disks are changed for those of the backup. The ones it had are kept until you decide | When all has been written, or in seconds if you ask for it |

All of them are in **Backups**, in the menu at the end of the row of each backup. A person with access to only some machines sees some of them disabled, with the reason.

![The menu of a backup, with the ways to restore it at the top](img/31-menu.png)

**Which backup?** The newest one from before the damage, and not simply the newest. If the invoices were deleted on Tuesday, the backup of Wednesday does not have
them. **Browse files** lets you look inside several of them in a minute before you choose.

What was done after that backup is not in it. Think of it before you restore over anything, because sometimes both halves are needed: the old invoices, and
the orders of today. In that case take only the files.

## The shop, again

The examples are of machine 100, `shop`, from the previous chapter. It has a disk 0 with its system, and a disk 1 with its data: a file of orders that gets a
line every five seconds, two invoices, and photographs with the list of their checksums. So after each way back three things can be seen: the last order says of what instant
the copy is, the invoices are there or not, and the checksums say whether every photograph is right to the last bit. Each way of this chapter was done with it, except that of the containers.

The backup is from 14:49:09, and its last order is number 71. Somebody has deleted the invoices.

## Some files

1. In the menu of the backup, **Browse files**.
2. At the top are the file systems of its disks. The shop has four: that of its system, two small ones to start, and `shop`, on disk 1. The largest one that can be read is
   already open.
3. Go into the folders. **Find in this folder** looks for names only in the folder where you are.
4. **Download** brings a file. **Download as zip** brings a folder, or everything that you have marked.

![The files inside a backup, with a tab for each file system. One invoice is marked, and each file has its own button to download it](img/31-files.png)

To know that it went well, open the file. The orders ended in number 71, and the photographs were the same bit for bit.

Then you have to put the file back in the machine as you would any other: with `scp`, with its shared folder, or as you usually do. Oxhive does not write inside your machine.

What it cannot open, it says. It reads ext2, ext3, ext4, XFS, NTFS and FAT, also inside LVM. It does not read Btrfs, ZFS, BitLocker, LUKS or RAID made by the
system. For those, restore as a new machine and take the files from there. Links are not put in the zip, and a list inside it says which ones are missing.

> **Careful.** The files are what the machine had. If it had a virus, so do they.

## As a new machine

This is the way when you are in doubt, because it changes nothing.

1. In the menu of the backup, **Restore…**.
2. If the machine is no longer there, the new one takes its number and its network address back, and nothing else is asked. If it is there, or you want something else, open **Another number, address or place**:
   - **Machine ID** can be empty. If the number is in use, a free one is chosen.
   - **Network address** is explained below. Leave **The one it had** if this one will take the place of the other.
   - With more than one location, **Store disks in** says where. By default, each disk goes where it was.
3. **Restore**. The two disks of the shop, 6 GiB with 1.8 written, took about 25 seconds.

The new machine is off, and is called like the other one. If that name is in use, it gets its number behind: `shop-restored101`. It does not start with the node, although the
first one did, so that both do not appear after a power cut. The exception is a machine that got its own number back.

Turn it on when you want. The shop came back with both invoices, with its photographs right, and its orders went on from number 72.

### Two machines that are the same

The copy believes that it is the original. It has the same name inside, the same address and the same keys. So look at these before starting both:

- **The network address** of a card, its MAC, is what your router uses to give an address to the machine. With **The one it had**, the restored one is found by everybody as before. Two
  with the same one cannot be on the same bridge at once. With **A new one** they can, and many systems lose the network, because their configuration names the card by its address. We
  tried it with Ubuntu 24.04: it started, and nobody could reach it.
- **Published ports.** Only one machine can have each port of the node. The second one does not start: `Host port 18222 is in use`. Change the port of one of them in its settings.
- **What it does by itself.** A copy that sends mail, charges cards or talks to other machines does so as soon as it starts. To look without that, use
  [Start without network](#without-network).
- **Its TPM.** It is restored too, so that an encrypted disk opens as before. Keep only one of the two.

## In seconds, from the backup

A disk of 2 TiB takes hours to write. The machine does not have to wait for it.

![The machine writes on its new disk, which fills up from the backup. What has not arrived yet is read from the backup, which is not changed](img/31-from-the-backup.svg)

1. In the menu of the backup, **Start from the backup…**. The fields are the same.
2. **Start**. The shop was running 9 seconds later, and its system answered in less than a minute and a half.
3. Its page says how much has arrived. For the shop everything was there in under two minutes. You do not have to do anything then: it becomes a machine like any other.

Until everything has arrived:

- It is slower. What has not arrived is brought when it asks for it.
- It cannot be copied or moved, and it gets no backups or snapshots.
- That backup cannot be deleted.
- If the drive of the backups is lost, the machine is paused and is not damaged. When the backup can be read again it goes on by itself. We took the folder away in the first
  seconds: the machine stopped after half a minute, came back 3 seconds after the folder did, and every photograph was right.

You can shut it down and start it meanwhile. The disks go on arriving.

## Over the machine

The machine is there, and what is inside is bad: an upgrade that went wrong, a database that somebody emptied. You want the same machine, with its number, its
place in the lists and its network, as it was yesterday.

![The disks of the backup are written beside those of the machine, which are set aside whole. You start it, look and decide](img/31-over.svg)

1. In the menu of the backup, **Restore over the machine…**. If the machine runs, it is shut down first.
2. Choose **All its disks**, or **Only these disks** and mark which. For the shop, disk 1 has the data. Restoring only that one leaves the system as it is.
3. **Start it now, in seconds** does the same as in the previous section. Without it, all is written first and the machine stays off.
4. **Restore**, or **Shut down and restore** if it runs. If its system has not shut down in two minutes, nothing is restored, and the same button offers to cut its power.

![The dialog to restore over a machine, with all its disks or only some](img/31-restore-over.png)

Until the new disks are complete, the machine has not been touched. You can press **Cancel** and it is as it was. We cancelled one halfway, and the files of its disks were the same bit for bit. For the shop it took 19 seconds.

Now start it and look. Its page asks you to decide:

![The page of a machine that was restored and is off, with the buttons to keep it or to go back](img/31-decide.png)

- **Keep the restored one…** deletes for good what it had before.
- **Go back…** puts it again as it was before the restore. The machine has to be off. What it did since the restore is lost.

In our trial we did both. After restoring all the disks, the last order was 71 and the invoices were back. After **Go back**, the orders were again those of the machine that somebody had broken, without its invoices. Then we
restored only disk 1: the invoices were back, and a file that we had just written on the disk of the system was still there.

> **Careful.** Until you decide, both take up space, the machine cannot be restored again, and it does not move to another node. Decide the same day.

What it keeps is its number, its name, its network, its processors and its memory, as they are now. Going back does not undo changes of those settings that you made later. It
does bring back the firmware, Secure Boot and TPM of before, because the disks depend on them.

Its snapshots are set aside with its disks when you restore all of them. If you restore only some disks, there can be no snapshots, because each one is of all the disks at the same instant.

## Without network

When you do not know what is inside the backup, look before you connect it. An intruder may have been there for weeks. It is also good for checking a copy of a
machine that sends mail.

1. In the menu of the backup, **Start without network…**. It starts in seconds, as before, and it has no network card.
2. Look at it from its screen in the browser: [The screen and the keyboard](14-screen-and-keyboard.md).
3. When you are sure, shut it down and press **Connect to its networks…** on its page. It gets its cards back the next time it starts. Nothing else gives them back.

[After an attack](34-after-an-attack.md) says what to look for, and how to know which backup is from before.

## The machine was deleted

Its backups are still there. Deleting a machine does not delete them.

1. In **Backups**, find the newest one. Its row has the number and the name that the machine had.
2. **Restore…**, with **Machine ID** empty. We deleted machine 100 and it came back with its number, its name and its network address.
3. Check that it starts with the node if it should, its [firewall](43-firewall.md), its [high availability](62-high-availability.md) and who has [access](50-people-and-roles.md) to it.
4. Make a backup of it now.

The fourth step matters. To Oxhive this is another machine, with an identity of its own, so that the backups of two different machines are never mixed. The old backups stay until you delete them, and
**Restore over the machine…** is not offered with them.

## The node was lost

The computer does not start, or it was stolen. You have another drive or another place with a repository, and the paper with the recovery key. Any computer with Oxhive is enough.

1. Install Oxhive in the other computer and connect the drive with the backups: [Install it](01-install.md).
2. Write the recovery key in a file that only the service can read, and give the server that file and the folder of the backups. The commands are those of
   [Encrypted](30-backups.md#encrypted), with the recovery key where the passphrase was. **Do not press Create…**: the repository exists.
3. In **Backups** the list is there, with every machine that it has. Restore first what others need: the one that gives names and addresses to the network, then the databases, then the rest.
4. For each one, **Start from the backup…** if there is hurry, or **Restore…** if there is not. Deciding it calmly, before, is what [a plan](35-a-plan-of-backups.md) is for.

We did it with a new server, empty, that had never seen the machine. The list came up with all its backups. The machine was running 2 seconds after asking, with its number, its name and its network address, and
answered in two minutes, with its invoices and its photographs right.

What does not come with a backup is what belongs to the node and not to the machine: users, networks, storage locations and rules. If the machine used a network that is not in the new
node, make one with the same name, or choose another in its settings. [A plan of backups](35-a-plan-of-backups.md) has a sheet to write these things down beforehand.

If your copy is in another server or in the cloud, [Copies far away](32-far-copies.md) says how to connect the new node to it.

### Without Oxhive

The day may come when there is no Oxhive at all. The program `oxhive-backup` is a single file that needs nothing else. Keep a copy of it together with the paper.

```sh
# What there is
oxhive-backup --repo /mnt/backups --key-file paper.key list

# The settings that the machine had: processors, memory, cards, disks
oxhive-backup --repo /mnt/backups --key-file paper.key config 1798210157-18852e1ceb045da6

# One disk, as a file that any other program can use
oxhive-backup --repo /mnt/backups --key-file paper.key extract 1798210157-18852e1ceb045da6 disk-1 shop.raw
```

`shop.raw` is the disk, byte by byte, without a format of ours. `qemu-system-x86_64` starts a machine with it, other platforms import it, and Linux can read its files. Its size is that of the disk, 2 GiB here,
and it takes only 32 MiB, because the empty part is not written. This reads one file of a disk that has no partitions, as that of the shop, without mounting anything:

```sh
debugfs -R 'cat orders.txt' shop.raw | tail -1
```

```text
order 70 at 14:49:04
```

Order 71 is missing, and it is in the backup. The machine was running, and its last seconds are in the **journal** of the file system: the list of what was about to be written, that the system applies when it
starts. `debugfs` does not apply it, and **Browse files** does. With the disk in a machine, or mounted, it is there too.

## A container

In the menu of the backup of a container there is only **Restore…**. It makes a new container with its volumes. If the one from before is still there, it is not touched: the new one is called `db-restored` and a number, and its volumes too. The
values of its secrets are not in the backups: write them again before starting it. [Containers](18-containers.md) is about them.

## What goes wrong

**The machine must be stopped to do this.** Shut it down first. If it does not answer, **Force stop**: when you restore over it, what it had pending is of no use.

**The machine has snapshots, which are of all its disks at once. Delete them first, or restore the whole machine: they are then set aside with it.** You asked for only some
disks. If the snapshots are still useful to you, restore as a new machine and copy the data.

**Restore cancelled. The machine is as it was.** Somebody pressed **Cancel**.

**Host port … is in use.** The original, or another one, has that port published. See [Two machines that are the same](#two-machines-that-are-the-same).

**There is nothing to decide: this machine was not restored, or it was already decided.** Somebody pressed the button before you. **Activity** says who.

**Paused: it is still running from its backup, which cannot be read now (…). Nothing was lost, and it goes on by itself as soon as the backup can be read.** Mount the drive of the backups, or bring back the network that leads to
them. Do not force the machine off: it is waiting.

**A backup that cannot be deleted**, with a machine that is still running from it. Wait until its disks have arrived.

**Location nas does not have enough free space: the backup writes 3.0 GiB and 407 MiB are free, so 2.6 GiB more are needed. Nothing was written.** A restore needs room for all that is written in the disks, and restoring over a machine needs it beside what there is.
Choose another location, or [make room](21-locations.md#make-room).

**Location nas filled up while the backup was being written: 1.2 GiB more are needed. Nothing was left behind.** There was room when it began, and something else used it meanwhile. It is the same cure. If it was over a machine, it ends **The machine is as it was**.

**It starts, and its file system is being repaired.** It was copied while running and without the guest agent, so for its system it is the start after a power cut. It is normal. If a database does not start,
look for the dump that it made the night before.

**It starts, and has no network.** You chose a new network address, or its network does not exist in this node. Look at its cards in **Network**, on its page.

## Try it

Do these with a machine that you can lose. An hour now is worth more than the best plan.

**1.** Write the date in a file inside the machine and make a backup. Delete the file. Bring it back without restoring the machine.

<details><summary>Answer</summary>

**Browse files**, choose the file system, go to the folder and **Download**. If it is not there, was it saved when the backup was made? A file written a second before can still be
in the memory of the machine. `sync`, inside it, writes what is pending. The guest agent does it for you in each backup.

</details>

**2.** Restore the machine over itself, start it, write another file inside, and go back. Which of the two files is there?

<details><summary>Answer</summary>

Neither the second nor anything that you did after restoring: going back brings the disks from before the restore. The first file is there only if it was before you restored.

</details>

**3.** It is Friday, 18:00. The database of the shop was emptied by mistake at 16:30, and people went on writing orders in it, empty as it was. The last backups are of today at 12:00 and of yesterday at 12:00. The orders are also on paper. What do
you do, and in what order?

<details><summary>Answer</summary>

The good backup is that of 12:00 today, because the damage came later. Six hours are not in it, and they are of two kinds:

- From 12:00 to 16:30, the orders were deleted with the rest. They are only on paper.
- From 16:30 to 18:00, they were written in the emptied database. They are on paper, and also in the disk that the machine has now.

So first shut the machine down, so that nobody goes on writing. Then **Restore over the machine**, only the disk of the data, with **Start it now**. Look at the last order: it should be of 12:00.

Do not press **Keep the restored one…** yet, because it deletes what was set aside, and the orders after 16:30 are there. The paper may be enough. If it is not, look at them in the machine: shut it down, **Go back**, start it, take a copy of those
orders out of it, and restore again. It is quicker to take that copy before restoring, if you think of it.

When the six hours are in, **Keep the restored one…**. And on Monday, think whether a backup a day is enough: [A plan of backups](35-a-plan-of-backups.md).

</details>

## Every function

| Function | Where | What it is for, and its limits | Who may use it |
|---|---|---|---|
| **Browse files** | Menu of a backup | Look and download. Only from the first repository, not from a second copy | Operator of the machine |
| **Restore…** | Menu of a backup | A new machine or container | Operator of everything |
| **Start from the backup…** | Menu of a backup | A new machine that runs at once. Not for containers | Operator of everything. A role of your own also needs **Start, stop and pause** |
| **Start without network…** | Menu of a backup | The same, without its network cards | Operator of everything |
| **Connect to its networks…** | Page of a machine that was started without network | Gives it its cards back. It has to be off | Administrator of the machine |
| **Restore over the machine…** | Menu of a backup, if its machine is there | Whole or some disks. If it runs, it is shut down first | Administrator of the machine |
| **Cancel** | Page of the machine, while it is restored | It is as it was | Operator of the machine |
| **Keep the restored one…**, **Go back…** | Page of the machine, afterwards | Decide what stays | Administrator of the machine |
| **Test restore** | Menu of a backup | [Backups](30-backups.md#is-it-good) | Operator of everything |

And the fields of its dialogs:

| Field | |
|---|---|
| **Machine ID** | From 100 to 999999. Empty is automatic |
| **Network address** | **The one it had** or **A new one**, for all its cards |
| **Store disks in** | A location for all, or **Where they were**. It is there with two locations or more |
| **All its disks**, **Only these disks** | What is restored over the machine. Only the disks that were in it when the backup was made |
| **Start it now, in seconds** | It runs from the backup while its disks arrive. It also needs **Start, stop and pause** |

## To know more

- [Protection of data](../PROTECTION.md): how each way is done inside, and why a power cut halfway does not leave a mixture.
- [The repository](../../crates/oxhive-backup/README.md): every command of `oxhive-backup`.
- [The API](../API.md#backups), to restore from a program.
- Next: [Copies far away](32-far-copies.md).
