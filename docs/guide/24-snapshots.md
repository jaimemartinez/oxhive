# Snapshots

[Español](es/24-snapshots.md)

At the end of this chapter you will be able to try something risky in a machine and go back in seconds, and to have that way back made by itself every few hours. You need a machine with a disk:
[The first machine](02-first-machine.md). How a disk is kept is in [The ideas of storage](20-storage-ideas.md).

## What it is

A snapshot remembers how all the disks of a machine were at one instant.

![A snapshot takes nothing when it is made. When a block changes, it keeps the old one. Going back uses the old one again](img/24-what-it-keeps.svg)

It copies nothing. When you take it, it notes which blocks the disk has. From then on, when the machine changes a block, the new one is written elsewhere and the old one stays, because the snapshot needs it. So:

- Taking it is quick, however large the disk.
- At first it takes no space. It grows with what the machine changes afterwards, and it keeps growing until you delete it.
- Going back is quick too. And everything written since then is lost.

> **Careful.** A snapshot is not a backup. It is inside the same file as the disk, on the same drive. If the drive breaks, or the machine is deleted, both are gone. Have
> [backups](30-backups.md) as well.

A usual snapshot has only the disks. The memory is not in it: a machine that goes back starts as after a power cut. Nor are its settings, such as its memory or its network cards. With UEFI and a TPM, those of the machine go back too if the snapshot has them.

If you mark **With its memory, to return to it running** when you take it, the memory and the settings are in it, and the machine goes back running: [Suspend, and snapshots with memory](25-suspend-and-memory.md). The rest of this chapter is about the usual ones.

## Before an upgrade

This is what a snapshot is best at. The machine is the shop of [Backups](30-backups.md#the-first-one-by-hand), and it was running.

1. On the page of the machine, in **Snapshots**, press **Take…**. Give it a name that you will understand in a week: `before-upgrade`. It can have letters, digits, dots, hyphens and underscores, up to 40.
2. It is in the list with its date. The machine stopped for a tenth of a second while it was taken.
3. Do the upgrade. In our trial we did something worse: we deleted the folder of the invoices.
4. It went wrong. Shut the machine down.
5. In the menu of the snapshot, **Restore…**. It took less than a second.
6. Start it. The invoices are back, with the orders up to the instant of the snapshot.

If the upgrade went well, delete the snapshot after a few days. That deletes only the way back; the disks of today do not change.

![The snapshots of a machine, one made by hand and the others automatic. The machine is running, so the menu lets you delete one, and restoring is grey](img/24-panel.png)

To go back you do not have to use the last one. You can restore any of them, and those that are newer stay in the list.

**A snapshot of a machine that runs** is like a backup of a machine that runs. With the [guest agent](10-machines.md), its system writes what is pending first. Without it, the page says **Consistent as after a power cut**. For a database, shutting the
machine down before taking it is still the surest.

## By themselves

A rule makes them for you, for the mistakes that nobody announced.

1. In **Backups**, in **Automatic snapshots**, press **Change…**.
2. **Make one** says how often: every hour, every 4 hours, every 12, every day or every week.
3. The five numbers say which ones stay. They are those of the backups, and [work in the same way](30-backups.md#which-ones-stay).
4. Below, the page says what would go now, and what there will be in time. With one every 4 hours, the 6 newest and one a day for 7 days, it says that each machine will have 11.
5. **Save**. Each running machine gets the first within a minute.

![The dialog of the automatic snapshots, with one every 4 hours. Below, that each machine will have 11 in time, and which ones](img/24-rule.png)

What it does and does not do:

- A machine that is off gets none, because nothing changes in it. If its time came while it was off, it gets one within a minute of starting.
- It never deletes those that you made by hand.
- If the last backups of a machine [look like an attack](34-after-an-attack.md), it deletes none until a person looks.
- A machine can have a rule of its own: **Change…** in its panel **Snapshots**.
- The rule is of the node. When a machine moves to another one, that of the other one counts.

A usual rule for a machine where people work is one every 4 hours, the 6 newest and one a day for 7 days. Together with a backup a day to another drive, it covers both the mistake of this morning and the drive that breaks.

### When the drive is filling up

Snapshots are what fills a drive without anybody noticing. Oxhive stops making automatic ones when less than a tenth of the drive is free. It is at least 2 GiB, and 50 at most. The page of the machine says since when, which old
ones could be deleted, and about how much that would free. **Delete them…** does it, after showing their dates. Nothing is deleted without the rule or you.

## What they cost

While one is taken or deleted, QEMU goes over the table of the whole disk, and the machine waits. With the small disks of the shop it is a tenth of a second. It grows with what is written:

| Written in the disk | Taking it | Deleting it |
|---|---|---|
| 20 GiB | 0.6 to 0.7 s | 1.2 to 1.9 s |
| 100 GiB | 2.6 to 3.6 s | 5.3 to 5.5 s |
| 400 GiB | 10 to 11 s, and 167 s once | 22 to 35 s |

They were measured for the [technical page](../SNAPSHOTS.md) on a server that was very busy with other work. For a disk of several TiB, one a day is better than one an hour. When it stopped yours for more than a second, its page says for how long.

There are also things that a machine with snapshots cannot do:

| | |
|---|---|
| Move a disk to another location while it runs | Shut it down first, or delete them |
| Move to a node that does not see its disks | Delete them. To one that sees them, they go along |
| Restore only some of its disks from a backup | Restore all, or delete them: [Restore](31-restore.md#over-the-machine) |
| Give a detached disk to another machine | Attach it back, delete them, and try again |

And there are things in which they are not: a backup, a copy of the machine and a machine made from a template have only the disks of now.

## Containers

A container can have snapshots too, taken by hand: they are of its volumes. The rule is only for machines. [Containers](18-containers.md) shows them.

## What goes wrong

**The machine must be stopped to do this.** Going back only with the disks needs it off. Taking and deleting do not, nor does [returning to a snapshot with its memory](25-suspend-and-memory.md#go-back-with-everything-running).

**Snapshot … already exists.** Each name is used once in a machine. Choose another, or delete the old one.

**That name is for the automatic snapshots, which are deleted by their rule: choose another.** You wrote a name that this rule could give. Any other is good.

**The disk was not moved, and the machine was not affected. This disk has snapshots, which can only be moved with the machine stopped: shut it down or delete them.** It is what the table above says. With the machine off, the disk
is moved with its snapshots.

**No automatic ones are made since …: only … are free in ….** The drive is filling up. Delete the old ones that it offers, or [make room](21-locations.md#make-room).

**The snapshot was made, but the old ones could not be deleted.** It is tried again with the next one. If it repeats, the reason is in **Activity**.

## Try it

**1.** Take a snapshot, write a file inside the machine, restore the snapshot. Is the file there? And if you had taken a second snapshot after writing the file, could you have it back?

<details><summary>Answer</summary>

The file is not there. With a second snapshot, yes: restore the second one. The two are independent, and going back to the first does not delete the second.

</details>

**2.** A machine writes 10 GiB of new data a day over the old data. You take a snapshot and forget it for a month. How much more space does it take?

<details><summary>Answer</summary>

Up to what the disk had when you took it. If the machine always writes over the same 10 GiB, the snapshot keeps the old 10 GiB and no more. If each day it writes over different ones, it keeps up to 300 GiB, if there were so many.

</details>

**3.** You have a snapshot from every hour of the last two days. The drive breaks. What do you have?

<details><summary>Answer</summary>

What was in your last backup. The snapshots were on the drive.

</details>

## Every function

| Function | Where | What it is for, and its limits | Who may use it |
|---|---|---|---|
| **Take…** | **Snapshots**, on the page of a machine | One of all its disks at the same instant | Operator of the machine |
| **Restore…** | Menu of a snapshot. In one with memory it is **Restore only its disks…** | Go back. The machine has to be off. What came later is lost | Operator of the machine |
| **Return to it, running…** | Menu of a snapshot with memory | Go back with its memory and its settings of then: [chapter 25](25-suspend-and-memory.md) | Operator of the machine |
| **Delete…** | Menu of a snapshot | Only the way back is deleted | Operator of the machine |
| **Show all** | The same panel | The list shows the 6 newest | Whoever sees the machine |
| **Change…** | The same panel | The general rule, or **One of its own** | Administrator of the machine |
| **Automatic snapshots**, **Change…** | **Backups** | The rule of every machine | Administrator of everything |
| **Delete them…** | The same panel, when the drive fills up | The old ones that it names | Operator of the machine |

| Field | |
|---|---|
| **Name** | Up to 40 letters, digits, dots, hyphens and underscores |
| **Make one** | **Never**, or from every hour to every week. By the API, any number of hours up to a year |
| **Keep the newest**, **One a day for**, **One a week for**, **One a month for**, **One a year for** | Up to 1000 of each. At least one snapshot stays |

## To know more

- [Snapshots](../SNAPSHOTS.md): how each decision was taken, and what was measured.
- [The API](../API.md), to take one from a script before each upgrade.
- Next: [Backups](30-backups.md).
