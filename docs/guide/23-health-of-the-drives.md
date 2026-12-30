# The health of the drives

[Español](es/23-health-of-the-drives.md)

At the end of this chapter you will know how each drive of the node is, be warned when one begins to fail, and change it without losing a machine. You need
[Locations](21-locations.md), and [backups](30-backups.md) somewhere else.

## What a drive tells

Drives do not always break in an instant. A hard drive finds a sector that it can no longer read, and uses a spare one. A solid state drive counts what has been written in it, and knows for how much it was made.
Almost all of them note these things, and tell whoever asks. In SATA and SAS drives this is called **SMART**, and NVMe has its own page.

They also give a verdict of themselves, "passed" or "failed". It is little use alone: there are drives with sectors that nobody can read and that still pass. So Oxhive calls a drive good only if it gives its verdict **and** its counters, and none of them says otherwise.

![Four states: good, nothing to do. Wearing out, buy another one. About to fail, back up now and replace it. Not known, read the reason](img/23-states.svg)

The fourth state is the most important to understand. **Not known** is neither good nor bad. It means that nobody could ask the drive, and it says why.

> **Careful.** A drive can also die without telling anything. This gives you time in many cases, not in all. What protects your data is a [backup](30-backups.md) on another drive.

## Who looks at them

Oxhive has no permission to ask the drives. A small service does it, that only reads them, and it runs from the first day. If the page says **Nobody looks at the drives**, it is stopped. Start it:

```sh
systemctl enable --now oxhive-node
```

Drives are read every ten minutes, so give it that long.

## Look at them

1. In **Storage**, open the tab **Drives**. Those that need you are at the top.
2. **On it** says which storage is on each drive. It is what is at stake.
3. **Details** has its serial number, its temperature, its age and its counters.

![The page Drives, with one drive about to fail, one wearing out, one not known and one good, and what is on each](img/23-drives.png)

Write down the serial number of each drive today, and which bay of the case it is in. On the day that one fails you may have several equal ones in front of you, and it is easy to take out the wrong one.

### What makes a drive be in each state

| State | When |
|---|---|
| **Wearing out** | It has sectors that it cannot read, or errors that it could not correct. It replaced 50 sectors or more. It used 90% of its life. The temperature of an NVMe is out of its limits |
| **About to fail** | It says so. A counter is under the limit of its maker. An NVMe has almost no spare space, is no longer reliable, only lets itself be read, or has its memory no longer protected from power cuts |

Fewer than 50 replaced sectors are shown and are not an alarm: many drives live for years with some. What matters is whether they go on growing. Write the number down, and look at it again in a week.

## When one begins to fail

You see it at the top of the page, and among the [alerts](70-every-day.md), which can reach you by mail.

1. Look at **On it**, at **Machines** and at **Containers**.
2. **Back up now** those machines, to a place that is not that drive.
3. **Move what is on it…** opens the list of disks, to take them to [another location](21-locations.md#move-a-disk). The machines go on running. The list has the 8 machines with the largest disks there. If there are more, open it again when those have moved: the next ones take their place. If there are several locations on the drive, it opens the first one: the others are in [Locations](21-locations.md). Containers and their volumes are not moved from there: [restore them from their backup](18-containers.md#8-the-way-back) in another place.
4. If the data folder is on that drive, moving the disks is not enough. It has the settings of the machines, and often the system of the node. Prepare another node, or another drive, and [restore](31-restore.md) there.
5. When nothing is left on it, replace it. Look at its serial number twice.

If it is one of [the drives of the system](28-the-drives-of-the-system.md) and there are two, the node goes on with the other, and the page changes it step by step. If the drive was half of another mirror, that mirror goes on too. Replace it with the tools of whoever made the mirror: `mdadm`, ZFS or the controller.

Do not start long tests on a drive that is failing. They make it work a lot, and it may not stand it. First take the data out.

## What goes wrong

**It does not offer SMART, or something in between hides it, such as a RAID controller or a USB case.** The drive is behind something that does not let the question through. Look at it with the program of the controller. Oxhive will not warn about it.

**It is a drive given by a hypervisor. The health of the real one is only known there.** Your node is itself a virtual machine. Look at the drives of the computer below.

**smartctl, which reads this kind of drive, is not installed. It is in the package smartmontools.** Install it, as above.

**Its SMART is turned off. Turn it on with smartctl --smart=on, or in the firmware of the node.** Oxhive does not turn it on, because it writes nothing in the drives.

**It is asleep, and it is not woken up only to look at it.** It is shown as it was the last time. It is normal in a drive for backups that is used once a day.

**It does not answer. A drive that hangs is often about to fail.** Take it as if it said **About to fail**.

**It only says that it passes its own check, without its counters. That is not enough to call it good.** From here nothing more can be known.

**It lost its power without notice 7 times**, or another number. It is not a fault of the drive. Look at the cable, and at whether the node shuts down properly.

**The health of the drives is not known.** The service does not answer. `journalctl -u oxhive-node -n 50 --no-pager` says why.

An alert ends by itself after an hour without the problem. It also ends when the drive is no longer there: one that you replaced and one that died look the same from here. The location that was on it has its own warning.

## Try it

**1.** Look at your drives and make a table with their name, serial number, bay and age. Which one would you replace first?

<details><summary>Answer</summary>

The one that is wearing out, if there is one. If all are good, the oldest. Two drives bought together and with the same work can fail near each other, so in a mirror it is worth having two of different ages.

</details>

**2.** A drive went from 8 to 30 replaced sectors in a week. The page says **Good**. What do you do?

<details><summary>Answer</summary>

Have another one ready and move what matters. The number is still under the limit, and it is growing fast, which is what counts.

</details>

**3.** All your drives say **Not known**, and the node is a computer with a RAID controller. Is that bad?

<details><summary>Answer</summary>

It is not bad: it is not known. The controller hides them. Install the program of its maker, and have it warn you by mail, because Oxhive cannot.

</details>

## Every function

| Function | Where | What it is for, and its limits | Who may use it |
|---|---|---|---|
| **Drives** | Tab of **Storage** | The state of each one. Read every ten minutes | Whoever sees the whole node |
| **Details** | Each drive | All that it told | The same |
| **Move what is on it…** | The warning, and Details of a drive that wears out or is about to fail | The 8 machines with the largest disks of its first location, one by one. With two locations or more | Administrator of everything |
| Alerts | [Every day](70-every-day.md) | A warning for a drive that wears out, and a critical one for a drive about to fail | |

What **Details** says, if the drive tells it: **State**, **On it**, **Machines**, **Containers**, **Folders**, **Kind**, **Size**, **Serial number**, **Temperature**, **Life used**, **Written**, **Running for**, **Sectors replaced**, **Sectors it cannot read**,
**Errors it could not correct** and when it was **Read**.

Nothing of this chapter was tried on a drive that fails. The states and messages are those of the program, which according to its [technical page](../DRIVES.md) was tried with emulated drives and not yet with real ones.

## To know more

- [Drives of the node](../DRIVES.md): how they are read, and with what permissions.
- [A drive of the system has failed](28-the-drives-of-the-system.md): those where the node itself is.
- Next: [Snapshots](24-snapshots.md).
