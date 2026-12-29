# Suspend, and snapshots with memory

[Español](es/25-suspend-and-memory.md)

At the end of this chapter you will be able to switch a machine off without closing anything inside it, and to go back to an instant with its programs still running. You need to know the
[life of a machine](10-machines.md#the-life-of-a-machine) and what a [snapshot](24-snapshots.md) is.

The measures come from a Debian 13 with PostgreSQL 17, 2 processors and 1 GiB of memory, on a virtual server, and where it is said from a Windows Server 2025. Windows 11, and a disk encrypted with BitLocker, have not been measured. The buttons were pressed on a machine without a system in it. The same buttons on that Debian,
and what is marked below as not tried, are in a trial that is written and has not run yet.

## The idea: the memory is also kept

When a machine is switched off, what was only in its memory is gone: open programs, connections, what was typed and not saved. A usual snapshot does not have it either. Here are two ways of keeping it.

![Suspending keeps the memory in a file that is used once. A snapshot with memory can be returned to as often as you want](img/25-in-time.svg)

| | Pause | Suspend | Snapshot with memory |
|---|---|---|---|
| What it is for | Stopping it for a moment | Using its memory for something else, or restarting the node | Going back after a mistake |
| The machine | Its processors stop | It goes off | It goes on running |
| Its memory | Stays in use in the node | In a file on the drive | In a file, together with a snapshot of its disks |
| If the node is switched off | It is lost | It is kept | It is kept |
| How often you can use it | | Once: then the file goes | As often as you want, until you delete it |

> **Careful.** The memory of a system has its passwords and keys in it. The file can only be read by the account of Oxhive on the node, like the disks. Do not leave more snapshots with memory than you need.

## Suspend a machine

Ana wants to restart the node, and `web` has a job that has been working since the morning.

1. On the page of `web`, open **More actions** (the three dots) and choose **Suspend…**.
2. Read what it says of the clock. If the [guest agent](10-machines.md#the-guest-agent) answers, its clock is put right when it goes on. If not, it will be late.
3. Press **Suspend**. With 1 GiB of memory it took from 2 to 5 seconds here.
4. The page says **Suspended**, since when, and how much its memory takes up. Now you can restart the node.
5. When the node is back, press **Resume**. The database answered between 1.3 and 2.4 seconds later.

**How to know that it went well.** The programs are the same ones, and not started again. In our trial the machine was suspended for 1, 5 and 45 seconds, and once Oxhive was restarted meanwhile. A program that
wrote a number after another in the database did not lose its connection, nor a single number.

A Windows Server 2025 with 3 GiB went on in the same way: the same start of Windows, the same programs with what they had only in memory, and the network back. It was suspended for 30 seconds and for 10 minutes, the second time with Oxhive killed and started again
meanwhile. Its memory was written in about 6 seconds, on a drive that others were using. A program that wrote numbered lines lacks none: it has one gap as long as the time off. Its clock lost that time and, as it has the guest agent, was then put right.

Connections with other computers are another matter. Whoever was at the other side stopped waiting. A browser asks again by itself; a terminal opened by SSH may have to be opened again.

If the power of the node goes while the machine is suspended, or while its memory is being read, it is still suspended afterwards. In the instant after that, its memory is lost and it starts from its disks. The power of a virtual server was cut twenty times to see it,
and what the machine had saved was always there.

A machine with [automatic start](10-machines.md) that is suspended goes on where it was when the node starts.

### While it is suspended

Its memory only fits with its disks as they are. So whatever would change them is refused: a new disk, restoring a snapshot or a backup over it, moving it to another node. You can change its settings. They wait until it starts from zero.

### If you do not want that memory

**Forget its memory…**, and then **Forget**. The machine is off, and it starts from its disks as after a power cut: what its programs had not saved is lost.

## Go back with everything running

This time Ana is going to change the configuration of `web`, and she wants to be able to return to this very instant.

1. In **Snapshots**, press **Take…**. Write a name, such as `before-upgrade`.
2. Mark **With its memory, to return to it running**. It is only there while the machine runs.
3. Press **Take**. The machine goes on while its memory is written, and stops at the end. Here it stopped for 104 to 149 thousandths of a second, and the Windows of before for 292.
4. In the list, the snapshot says how much memory it has.
5. The change went wrong. In the menu of the snapshot, choose **Return to it, running…**, read what is lost, and press **Return**.

The machine goes on from that instant, with its memory, its disks and its settings of then. It was off for 1.0 to 1.7 seconds here, and the Windows for 5.3. Before that its memory is checked, with the machine still running: if the file is damaged, nothing is changed.

> **Careful.** Everything since then is lost, in the disks too. A shop that took orders after the snapshot loses those orders.

**Restore only its disks…**, in the same menu, is the way back of a usual snapshot. It needs the machine off, and the machine starts as after a power cut.

### What it costs

It takes about as much room as the memory of the machine, and up to twice that if the machine changes it a lot meanwhile. The free space is looked at before beginning.

How long the machine stops depends on the drive. With 2 GiB, the [technical page](../SNAPSHOTS.md#snapshots-with-memory) measured less than half a second with the drive nearly free, and from 1 to 8 seconds on one that others kept busy. The task in **Activity** says
how long it was for yours. For an automatic rule every few hours, the snapshots without memory of [chapter 24](24-snapshots.md#by-themselves) are the ones that are made.

## When it is refused

It is said before anything is touched, with the reason.

| What the machine has | What happens | What to do |
|---|---|---|
| A [device of the node](26-devices.md) | It cannot be suspended, nor keep its memory, nor return to one. Nobody can put a real device back as it was | Take the device away first. Snapshots of the disks work |
| A [folder of the node](17-folders-of-the-node.md) | The same: what serves the folder keeps a part that is not in the memory of the machine | Take its folders away, shut it down and start it |
| [High availability](62-high-availability.md) | It cannot be suspended, nor return to a memory: it would be only on this node. The snapshot with memory can be taken | Take the protection from it first |
| Little free space | *Its memory does not fit: it may need … GiB and there are … GiB free in the data folder* | [Make room](21-locations.md#make-room) |
| An [export](27-take-a-machine-away.md) under way | It waits | Fetch the file, or cancel the export |

A machine that is suspended cannot be exported or protected either. A backup of it can be made: it has the disks as after a power cut, and not the memory.

**An encrypted disk does not prevent it.** If the system inside encrypts its disk, its key is in the memory, and so in the file. Whoever can read that file can open that disk.

## Every function

| In the page | What it does | Who | In the API |
|---|---|---|---|
| **Suspend…** | Writes the memory and switches it off | Operator, **Start, stop and pause** | `POST /vms/{id}/power/suspend` |
| **Resume** | It goes on where it was | The same | `POST /vms/{id}/power/start` |
| **Forget its memory…** | It is off, and starts from its disks | The same | `DELETE /vms/{id}/memory` |
| **Start from its disks…** | Instead of the one before, when the memory is of no use. It forgets and starts | The same | The two before |
| What it says of its memory | Whether it can be suspended, or go on, and why not | Whoever sees the machine | `GET /vms/{id}/memory` |
| **Take…**, with **With its memory, to return to it running** | A snapshot of the disks and the memory | Operator, **Make, restore and delete snapshots** | `POST /vms/{id}/snapshots`, with `name` and `"memory": true` |
| **Return to it, running…** | Goes back to that instant, running | Operator, the same permission and **Start, stop and pause** | `POST /vms/{id}/snapshots/{name}/rollback?memory=true` |
| **Restore only its disks…** | Goes back only with the disks, with the machine off | Operator, **Make, restore and delete snapshots** | The same without `?memory=true` |
| **Delete…**, in the menu of the snapshot | The snapshot and its memory go | The same | `DELETE /vms/{id}/snapshots/{name}` |

Returning brings back the settings of then. If somebody took something away from the machine since, such as a card in a network or a published port, only a person who could give it today can return to that memory. Anybody can still restore the disks.

## What goes wrong

**It is suspended, and it cannot go on where it was: ….** The memory needs the same QEMU or a later one, and a processor that can give what the machine had. A machine with **All that this node has** needs exactly the same of both, so an update of QEMU is enough. The page says what would have to be put back, if that would help. Otherwise, **Start from its disks…**. To avoid it,
resume or shut down the suspended machines before [updating](71-updates.md) the node.

**It went on again on …, and its clock lost … meanwhile. No guest agent has put it right: check the time in its system.** Without the agent, the clock of the machine goes on from the instant in which it stopped. Until its system asks the time, logins, certificates and databases may fail. Install the
agent. A machine without it was not tried for this chapter.

**This machine is suspended: start it to go on where it was, or forget its memory first.** You asked for something that would change its disks.

**It cannot return to the memory of …: It has other disks than then.** A disk was added or taken away after the snapshot. **Restore only its disks…** may also refuse, because the snapshot is not in all of them.

**It was interrupted while it returned to snapshot …. Start it to finish.** The node stopped in the middle. What was to be done is written down, so starting it finishes it. A power cut at that moment has not been tried yet.

## Try it

**1.** You suspend a machine on Friday and resume it on Monday. Which things inside will be wrong for a while?

<details><summary>Answer</summary>

Its connections, which the other side closed. And its clock, if it has no guest agent: it believes that it is Friday until its system asks the time.

</details>

**2.** A machine with 32 GiB of memory runs on a node with 40 GiB free in the data folder. Can it be suspended? Can you take a snapshot of it with memory?

<details><summary>Answer</summary>

It can be suspended: it needs its 32 GiB and one more. The snapshot is refused, because it may need up to twice its memory. Take one without memory, or make room.

</details>

**3.** You want to try a new version of a program, and people are working with the machine. Do you choose a snapshot with memory or a usual one?

<details><summary>Answer</summary>

For the way back it is nearly the same: in both, the work done after the snapshot is lost. With memory you return in seconds and nothing starts again. Without it, it takes less room, and the program starts afresh, which is often what you want after an upgrade. Choose memory when what matters is what
is running, such as a long job, or a fault that you want to look at more than once.

</details>

## To know more

- [Snapshots](../SNAPSHOTS.md), the technical page: what happens if the power goes at each step, and all the measures.
- Next: [Devices of the node](26-devices.md).
