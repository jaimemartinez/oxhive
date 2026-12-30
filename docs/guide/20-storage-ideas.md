# The ideas of storage

[Español](es/20-storage-ideas.md)

At the end of this chapter you will know what happens between a machine and the drive: where its disk is, how much space it takes, when what it saves is safe, and
why some drives make it slow. There are no buttons here. The next four chapters have them. You need [The ideas](00-ideas.md), and nothing else.

## A disk is a file

A **drive** is a thing that you can touch: a hard drive, an SSD, an NVMe. A **disk** is what a machine sees as a drive. To the node it is a file on one of its drives, with a name such as
`disk-0.qcow2`.

This explains almost everything that can be done with it. A file can be copied: that is a backup. It can be put on another drive while it is in use: that is moving a disk. It can remember
how it was: that is a snapshot.

The file is in the format **qcow2**, that of QEMU, which other programs read too. Inside there are the blocks of the disk, and a table that says where each one is. On
[LVM and ZFS](21-locations.md#lvm-and-zfs), instead of a file, each disk is a volume with the same format inside.

A machine has up to 5 disks. Two are better than one when the system and the data are different things: you can restore, grow or move the data without touching the system.

## It takes only what is written

![A disk of 4 GiB and another of 2 GiB. Each one takes only the part that is written, and the rest is promised](img/20-thin.svg)

When you make a disk of 100 GiB, nothing is taken from the drive. The machine sees 100 GiB, and the file grows as the machine writes. It is called a **thin** disk.

So you can promise more than you have. Ten machines with disks of 100 GiB fit on a drive of 500, while each one has 30 written. It is useful, and it has a danger: they can all grow. That is why the page
**Storage** has two figures beside the free space: **Stored**, what the disks take now, and **If disks fill up**, what they could take. If the second does not fit, it says how much is too much.

### What is deleted comes back

A machine deletes a film. Its file system notes that those blocks are free, and the drive knows nothing of it: the file of the disk is as large as before. The machine has to say it, and the word for it is
**discard**, or trim. Most Linux systems do it once a week, and Windows does it too.

These are the figures of the disk 1 of the shop, from the [chapter on backups](30-backups.md#the-first-one-by-hand):

| | The machine sees in use | The file takes |
|---|---|---|
| Before | 20 MiB | 31 MiB |
| With a film of 300 MB | 306 MiB | 318 MiB |
| After deleting it | 20 MiB | 318 MiB |
| After `sudo fstrim -v /srv/shop` inside | 20 MiB | 28 MiB |

**Release unused space**, in the menu of a machine, asks for it from the page. It needs the [guest agent](10-machines.md) in the machine.

> **Good to know.** `ls -l` goes on saying 318 MiB, because it shows the length of the file, and the file has holes now. `du` says what it takes.

## When is it saved

![A program saves a file, which waits in the memory of the machine. A flush sends it to the disk and the drive, and the program waits](img/20-a-write.svg)

When a program saves a file, its system answers at once and keeps it in memory. It takes it to the disk some seconds later, together with others, because it is much quicker that way. If the power goes
in between, those seconds are lost.

For many files that is good enough. For a payment it is not. So there is an order that says "write it now, and tell me when it cannot be lost". It is called a **flush**. Databases give it with every
change that they confirm.

Oxhive always passes it on. It goes from the machine to the drive, and the answer comes back when the drive says that it is there. No setting of Oxhive changes this. Other platforms offer a mode that answers before, which is quick and
loses confirmed data in a power cut.

What Oxhive cannot do is make sure that the other side tells the truth. A server on the network can be set up to answer before it has written. Its owner knows, and nobody can see it from the node. That is why the page asks about it when you
connect one, and **Confirmed writes…**, in the menu of that location, changes your answer. It is only a note, to warn you: it changes nothing in the server nor in how machines write. [Network drives](22-network-drives.md) says how to set the server up well.

### It is what makes a machine slow

Obeying has a price, and it depends only on the drive. Inside the shop we wrote 200 pieces of 4 KiB, 800 KiB in all, in two ways:

| | Time |
|---|---|
| Without a flush | 0.0015 s |
| With a flush after each piece | 2.5 s |

The size is the same. The second had to wait 200 times, about 12 thousandths of a second each. Measure your own drives in the same way, inside a machine:

```sh
dd if=/dev/zero of=test bs=4k count=200 oflag=dsync
rm test
```

The number to look at is not the megabytes in a second, which is what is written on the box. It is this time, divided by 200: the **latency** of a flush. A machine with a database notices
it more than anything else. A film does not notice it at all.

These are usual figures of each kind. They are for orientation, they are not measured by us, and only your own measure counts:

| Drive | A flush takes | Good for |
|---|---|---|
| Hard drive | About 10 ms | Backups, films, archives |
| SSD or NVMe for a home computer | From less than 1 to several ms | Most machines |
| SSD or NVMe for servers, with protection against power cuts | Less than 0.1 ms | Databases, many machines at once |
| Network drive | That of its drive, and that of the network, twice | What several nodes share |

## When the drive cannot

A drive fills up, breaks, or is in another computer that does not answer. If the machine were told "error", its system would go on as it could, with files half written.

Oxhive does another thing: it **pauses** the machine, with the write waiting. Inside, no time passes and nobody sees an error. Its page says which disk it is and what to do. You make room, or repair the
connection, and resume it: the write is repeated, and it goes on from where it was.

[Locations](21-locations.md#a-drive-that-fills-up) shows it with a drive that we filled on purpose.

## Copies that are not the same thing

Three things seem to protect from the same, and do not:

| | A file deleted by mistake | A drive that breaks | The node burns |
|---|---|---|---|
| Two drives with the same, a **mirror** or RAID | No: it is deleted from both | Yes | No |
| A [snapshot](24-snapshots.md) | Yes | No: it is on that drive | No |
| A [backup](30-backups.md) on another drive | Yes | Yes | Only if that drive is somewhere else |

A mirror is so that work goes on when a drive breaks. A backup is so that data comes back. If you have to choose one, choose the backup. Oxhive makes a mirror of [the drives of the system](28-the-drives-of-the-system.md), if you give it two. Those of other locations are made with the system of the node, or with ZFS, before you add them.

## Words that you will find

| Word | |
|---|---|
| **VirtIO**, **SATA** | How the machine sees its disk. VirtIO is quicker, and Windows needs a driver for it. SATA works everywhere |
| **Location** | A place of the node where disks can be: [Locations](21-locations.md) |
| **Network drive** | A place in another computer: [Network drives](22-network-drives.md) |
| **IOPS** | How many reads and writes in each second. With small ones that wait, it is 1 divided by the latency |
| **File system** | What gives names and folders to blocks: ext4, XFS and NTFS are some. The node has one, and inside its disk each machine has its own |

## What goes wrong

**It says 20 GiB free inside the machine and the node is full.** Both are right. The space of the machine is a promise. Release what it deleted, or make room in the node.

**The node is full and nobody has written anything.** Look at the snapshots: each one keeps what has changed since. Then at the backups on the same drive.

**The machine is slow, and the processor is doing nothing.** It waits for the drive. In a Linux machine, `iostat -x 1` shows it: if `w_await` is high, each write waits. See whether another machine, or a backup, uses
the same drive at that time.

**This needs the guest agent, and there is no guest agent running in it.** It is the answer of **Release unused space**. Install the agent, or run `sudo fstrim -av` inside.

## Try it

**1.** A drive has 500 GiB free. You have made six machines with a disk of 200 GiB, and each one has 40 written. How much is free now, and what is the worst that can happen?

<details><summary>Answer</summary>

260 GiB are free: 500 less six times 40. The disks could take 1200 GiB, which are 700 too many. If they grow until the drive is full, the machines that write are paused until there is room. Nothing breaks, and
nobody can work. So look at **If disks fill up** before it happens.

</details>

**2.** A program confirms 100 orders in a second, and gives a flush for each. Is a hard drive enough?

<details><summary>Answer</summary>

Just, and only if nobody else uses it. With 10 ms for each flush there is time for 100 in a second, one after another. Any other machine on that drive makes the orders wait. An SSD takes the problem away.

</details>

**3.** Measure your drive with the `dd` of this chapter, and again while a backup is being made. What changes?

<details><summary>Answer</summary>

Each flush waits longer, because the drive has another customer. If the machines notice it, have the backups made on [another drive](30-backups.md#on-another-drive), and turn them on at an hour when nobody works.

</details>

## To know more

- [Storage locations](../STORAGE.md#settings-of-the-disks): the settings of QEMU that Oxhive uses, and why.
- Next: [Locations](21-locations.md).
