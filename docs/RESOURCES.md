# What each machine gets of its node

When everything fits, nobody notices this. It is for when two machines want the same processor, or one
takes more memory than it should. The code is in `crates/oxhive-vm/src/resources.rs` (what can be asked
for), `src/groups.rs` (the control groups of the kernel) and `src/manager/limits.rs` (who gets what).

## What is chosen

On the page of a machine, *Priority, guarantees and limits*, or in its settings. It counts at once, also while it runs.

| | Processor, for each core | If the node runs out of memory |
|---|---|---|
| **Critical** | 4 times a normal machine | The last one to be ended |
| **Normal** | | |
| **Background** | A quarter of a normal machine | The first one to be ended |

With numbers, for whoever wants them:

- **Always at least** so many cores of the node, whatever the others do ([guarantees](#guarantees)).
- **Memory that is always its own**.
- **Share of the processor**, instead of the one of its importance: 100 is a normal machine.
- **Never more than** so many cores of the node, even if there is more free.
- **Its disks, never more than** so many MiB per second, or operations per second, reading and writing, all its disks together.
- **Each of its network cards, never more than** so many Mbit per second, sending and as many more receiving. Only on [networks of the node](NETWORKS.md).
- **Open connections of each card, at most** so many. There is always a limit, an eighth of what the node can follow, and
  it [can be changed](NETWORKS.md#how-many-connections-each-card-may-have).

The share only counts when there is not enough: a background machine alone uses the whole node. It is for each
core, so a machine with 8 cores gets 4 times what one with 2 gets. The page says how much that is now, *at least
1.2 cores if every machine wants all it can use*, and for how much of the time it had to wait. Oxhive itself keeps a
tenth of the processor, because the page depends on it, and a quarter while machines start, so that those that already run do not make the others wait.
For the same reason a machine that starts has, until its QEMU answers, at least a quarter too, shared with the others that do. None of it ever comes from what a machine was guaranteed, and *at least* does not count it. What Oxhive does not use is for the machines. The consensus and the high availability
have a part of their own besides, as large as the one of the largest machine and never more than a quarter of the processors, or one if the node has less than four: without them
protected machines stop. They use little, and what they do not use is for the machines too.

**Memory.** The process of each machine has a ceiling: its memory, a sixteenth more and 1 GiB (2 GiB without KVM).
A healthy one never gets there. One that does has something wrong, or somebody has taken control of it, and the
system ends only that one (first it goes on into the swap of the node, if there is any, with the same ceiling). The page says so instead of "it stopped by itself".

**If the node itself runs out of memory**, the kernel ends the machine that suits it best, and people look for the fault inside that machine
when it is in the node. So its page, the tasks and the alert say it: *The node ran out of memory and the system stopped this machine*. The page
adds how much was in use just before, the five machines with most of it, how much everything else on the node had, and what to do.
Only whoever sees the whole node reads the amounts. It is only said with proof:

| What is known | What is said |
|---|---|
| The group of the machine counts a death for lack of memory, and it was at its own ceiling | Its process took too much memory |
| The same, it was not at its ceiling, and no group above has a limit | The node ran out of memory |
| No group of its own, or one above has a limit: the kernel wrote that it killed that process. `oxhive-node` looks for it, and answers when it was and whether it was for a limit, nothing else | The node ran out of memory, or a limit that somebody put on Oxhive was reached |
| `systemd-oomd`, if the node has it, ended it before there was none left: it writes so on the group of the machine | The node was running out of memory |
| Signal 9 that Oxhive did not send, and nothing of the above | Something outside Oxhive ended its process |
| QEMU ended with a signal of failure (ILL, ABRT, BUS, FPE or SEGV), or the last thing in its log is a check of its own that failed | The program that runs the machine failed. For the machine it was as a power cut |
| Any other end | What was always said |

**A limit of memory put on Oxhive as a whole can end more machines than needed.** With `MemoryMax` in `oxhive.service`, the kernel goes in the same order, but it does not always wait until the memory of the
machine that it ended is back. With Linux 7.0 it ended the next one some 3 milliseconds later, with nothing given back yet. In four turns with three machines, where ending two was enough, it ended the critical one too in three of them, and in one of those
also two programs of Oxhive, which started again. Oxhive cannot prevent it, and puts no such limit itself. When it was the memory of the node itself that ran out, in the same four turns, it ended the background one, almost a second later the normal one, and nothing else (`packaging/trial/machines.py`).

A machine without a control group of its own (systemd earlier than 254, or a service that was changed) that `systemd-oomd` ends goes on being *something outside*:
there is no group of the machine on which that could be written.

**If `systemd-oomd` chooses Oxhive itself.** It ends whole control groups, and Oxhive is one more: `manager`, with the program that starts the modules and all of
them but the consensus and the high availability, which are in `first` and end by themselves when that program does. It chooses the group that makes the kernel look for memory the most or, if what is short is the swap, the one with most of it there. That is nearly always a machine, because Oxhive
takes some tens of MB. `ManagedOOMPreference=avoid` is in the service, but `systemd-oomd` does not read it for the groups inside, which belong to the user
`oxhive`. What the service is made for is this:

- No machine is ended. Each one has its own group, and the service neither takes them with it (`KillMode=process`) nor stops because something of it was ended (`OOMPolicy=continue`).
- systemd starts Oxhive again after 2 seconds, and it finds its machines running. The page does not answer meanwhile, and whoever was in it logs in again.
- Nothing is said of the machines, because nothing happened to them. The journal of `systemd-oomd` has the line, with `Killed` and the name of the group.

The trial (`packaging/trial/exhaust.py`, *the group of Oxhive*) puts a program that takes everything in that group and looks at each of these. In Debian 13, with systemd 257, `systemd-oomd`
ended the whole group, the page and every module were back 2 seconds later, and the two machines went on as they were. Whoever wants it never to happen can leave `system.slice` out of what it watches, and then the kernel chooses, as in any
node without it.

The amounts are the fullest look of the last 30 seconds at which the machine still had its memory: once it is gone there is room again.

**With almost no memory left, the kernel can take minutes to end anything, and the page may not answer meanwhile.** Everything is almost stopped, reading again and again what
was just thrown away. The same trial, on a server of 2.7 GiB without swap, took from 4 to 16 seconds in some computers, and in a slower one 136 and 316 seconds, with
the page up to 156 seconds without an answer, and once more than 400 without the kernel ending anything. Memory left free for the node keeps it from getting there.

The program that answers the page is kept in memory (`LimitMEMLOCK` in the service; its log says how much), so that it is not
among what is read again. Measured on two servers of 2.7 GiB without swap, one after the other, with a machine that takes all of it, until the kernel ended that machine:

| The longest without an answer, in seconds | First server, 3 turns | Second server, 3 turns |
|---|---|---|
| With the program kept, some 50 MiB | 56, 26, 53 | 150, 196, 148 |
| Without that | 50, 79, 80 | 132, Oxhive restarted its modules, 185 |

The time varies more from one server to another than with this, so it does not make the page answer sooner for certain. What was seen is that
with it Oxhive was never started again in six turns, and without it once in six. Nothing else is set apart: what is free on the node already leaves it out. Even so the page may be slow, or not
answer, meanwhile. Oxhive does not take its own modules for hung then: a new one would have even more to
read, and everybody would have to log in again. It gives them up to five minutes while the kernel says (`/proc/pressure/memory`) that
nothing could go on for a tenth of the time or more.

Nothing starts a machine again after this
unless it is [protected](HA.md), which is told of it.

The alert, `vm_memory`, is given at once and does not go away because the machine is back: one that is ended every hour and starts again in
seconds would otherwise go unnoticed. It says how many times it has happened, and it ends when somebody says that they have seen it, or a day
after the last time if the machine is not off. An end at its own ceiling gives the same alert, with its reason.

Memory [given to a machine that runs](RUNNING.md) raises its ceiling before it is offered. If the guest never takes it, the change waits
for the next start and the ceiling stays raised. If memory is taken back, the ceiling stays where it was, because the guest may be slow to
give it, or never do it. So a ceiling only comes down at the next start.

**Who may change it.** What one machine gets the others do not, so it takes a permission over the whole node, *Decide what
each machine gets of the node*, and not only over the machine.

## Guarantees

A share says who goes first. A guarantee says how much, and a node only gives it if it can keep it with all the others.

| | What a node can promise | What counts against it |
|---|---|---|
| Processor | 90 % of its cores. The rest is for Oxhive | What was guaranteed to the machines that run |
| Memory | What the node has, less what it keeps for itself (a sixteenth, with 256 MiB at least and 4 GiB at most), less the least that the cache of ZFS keeps if it has pools | **All** the memory of the machines and containers that run, guaranteed or not, and [what the QEMU of each machine takes besides](#what-a-machine-takes-besides-its-memory) |

The processor that is guaranteed is for the whole machine: what QEMU works for its disks and its network comes out of it too. Measured three times with one core guaranteed,
on nodes of 4 where all the others wanted everything: the machine always had its whole core, 1.00 to 1.03. If it only worked out, its programs had all of it or nearly, from 0.94. If it also
read between 1160 and 1660 times per second, 4 KiB each time, they had 0.73, 0.83 and 0.89, and the rest went on those reads, in its own system and in QEMU. What the others write and send took
nearly nothing from it: 0.89, and 0.91 when they only worked out. How long a read takes is not guaranteed: between 0.6 and 0.9 ms on average, and 188 ms the worst one. Give more to a database that reads a lot.

Machines that arrive from another node or are starting count too, so two that come at once are not promised the same. One that is
off counts nothing. What is guaranteed and not used is for the others meanwhile.
If processors are added to the node or taken away while it runs, what it can promise follows in a second: nothing is stopped, and what is no longer kept is said.

High availability and *What if* count the same memory, and say the same of the rest. The first one uses what the node keeps for itself only when a
protected machine would be off without it, and then *Availability* says so. The memory of a node in a cluster is what it has, read
again while it runs. If somebody gave it less (`--memory-mib` when it joined, or `oxhive-cluster memory` later), that figure is what counts for the three and nothing else
is taken from it. With more than it has, high availability may fill it that far, as a last resort, but nothing is guaranteed on memory that there is not.

Versions of before always wrote a figure. A node that joined with one is taken as automatic if it is within a thirty-second of what it has. If it is less, it
may be a choice or memory that was added later: *Cluster* says it, with the command that makes it automatic. The figure with which it joined stays in the cluster, and is
what a version of before goes by.

The memory counts whole because nobody can take it back from a guest that has it. So while one machine has memory guaranteed, its node does not
give more than it has: also a machine that asks for no guarantee is refused if there is no memory for all of them. Without any
guarantee a node takes as many machines as somebody starts, as always.

### What a machine takes besides its memory

Eight machines of 4 GiB do not fit in 32 GiB. Each one has a QEMU, with its own memory, and the kernel keeps tables for it. So a machine counts as its
memory, 128 MiB more, 4 MiB more for each GiB that it has, and what its disks need: QEMU keeps in memory where each piece of a disk is, 1 MiB for each 8 GiB of its size and
32 MiB at most for each disk, and twice that for one that was made from a template and still depends on it. One of 4 GiB with six disks of 1 TiB counts as 4 GiB and 336 MiB. It is the same figure (`taken`, in `promise.rs`) wherever memory is counted: the guarantees of the node,
where high availability starts a machine, and [What if?](ADVICE.md).

It was measured with `packaging/trial/overhead.py` and pages of 4 KiB: on Debian 13 with its QEMU 10.0.13, and before with QEMU 8.2.2 of Ubuntu 24.04. The most that each one took was:

| Its memory | Debian 13, up to four people at its screen | Ubuntu on a server of GitHub, two people | Ubuntu on a PC with WSL, four people |
|---|---|---|---|
| 512 MiB | 33 MiB | 33 MiB (nobody at its screen) | 90 MiB (with UEFI, and it includes Oxhive's small server) |
| 2 GiB | 37 MiB | 44 MiB (with 8 cores) | |
| 2 GiB, with one disk of 300 GiB all written | 64 MiB | | |
| 2 GiB, with four of them | 163 MiB | | |
| 8 GiB | 46 MiB | 51 MiB | |
| 32 GiB, 10 of them used on Debian and 12 on Ubuntu | 55 MiB | 63 MiB | |

It depends on the computer, so what counts is the most, 90 MiB, and there is room on top of it. What grows with its memory is the tables: 2 MiB for each GiB used with large pages for nearly all of it, and up to 4 with
none. That of the disks is the size that QEMU gives by itself to that part (`l2-cache-size`, which Oxhive does not change): 32 MiB for each of those of 300 GiB, as is counted. On Debian the one with 8 cores
did not answer in time and was not measured. Those of UEFI took up to 33 MiB there, with its disk empty. It is not the ceiling of its process, which is much higher because it is for one that has something wrong.

The page of the node says how much everything that runs there could take together, and how much there is for it. That is said and not refused: without guarantees a node still takes as many
machines as somebody starts. Where a guarantee does refuse one, it says how much is of the machine and how much is for the program that runs it. High availability prefers a node where they fit with this figure. If there is none it counts only their own memory, as before, because
a protected machine that is off is worse than a node that is too full.

**Before it runs out.** The alert `node_memory` is given when less than a twentieth of the memory is free for half a minute (2 GiB at most, 192 MiB at least). It says how much is left, and which machine
grew the most in the last half hour or, if none did, which one has the most. By then the machines that [can give memory back](RUNNING.md) have been asked for it, from a tenth on. It ends when twice as much is free. If something takes
all of it in some seconds there is no time to warn, and the alert is the one of the machine that was ended.

**Who is refused.** Where a person reads the answer, what cannot be kept is refused with the figures: when it is written, when the
machine starts, when it is given more memory while it runs, and when it is moved running. Whoever may not see the node is told the reason without
the figures. Where nobody reads it, the machine runs, because being off is worse than not having a guarantee:

| | |
|---|---|
| High availability starts it, or moves it to empty a node | It looks first for a node that keeps the guarantees of all. If there is none, it goes where it would have gone without them |
| It starts with its node, or a plan of another site starts it | It starts, and the task says what is not kept |
| Its guest restarts it | It starts |

Then its page says what is not kept and why, and so does the metric `oxhive_vm_guarantee_kept`. Of the processor, the machines that were running first
keep theirs. It is kept again by itself as soon as there is room. The account is in `oxhive-placement` (`promise.rs`), and high
availability and each node use the same.

**How the processor is kept.** Each machine weighs what it was guaranteed and its share of the rest. The kernel gives the
proportion of the weights only more or less, so every 5 seconds the time that it had is compared with what it was guaranteed. If it wanted more and
got less, it weighs more until it gets it. So on a full node it takes about a minute to have all of it, not from the first second; the page says so when it was just changed.

**What was tried for the memory and left out:**

- *Stopping the growth of the others* (`memory.high`), when the node is short: a guest that asked for more memory stopped completely for as long as
  it lasted, instead of going slowly. QEMU took up to 0.26 s to answer, and 9 s while it was moved, instead of 0.1 s. That move, which took 9 s without it, had not
  ended after 90 s. High availability could take that for a machine that hangs.
- *Reserving it in the kernel* (`memory.min`): it only counts if the groups above have it too, which are of root, and it only prevents the memory from
  going to swap. On a node without swap that never happens to the memory of a guest, and it does not change who is ended when there is none left.

Only against the machines and containers of Oxhive: other programs of the node may take what was guaranteed.

## Memory given back

Without this, a guest that took memory once keeps it for its node for ever, even if it has it free.

**What a guest has free goes back to the node by itself**, a few seconds after its system frees it (`free-page-reporting` of VirtIO). Nothing is
asked, and it takes it again when it writes there. It needs Linux 5.7 or later inside.

A machine with a [card of the node](DEVICES.md#cards) needs all of its memory in its place, so nothing goes back from it and it is not asked. Its page says so.

**When the node runs short, it asks for more**: memory that a system keeps only because nobody wanted it, mostly the cache of its files.

| | |
|---|---|
| When | The node has less than a tenth of its memory free. Each time it asks for no more than what is missing to have 15 %. What can be had of the [cache of ZFS](STORAGE.md#lvm-and-zfs-volumes) counts as free |
| Of whom | Machines in the background first, then the normal ones. Never a critical one |
| How much | A sixteenth of its memory every 5 seconds. Nothing is taken that would leave its system less than a fifth of its memory available, and 512 MiB at least |
| Never below | What was guaranteed to it. Without a guarantee, half of its memory. If it is made critical, or guaranteed more, when it is already without a part, it has that back in the next look, however short the node is |
| Given back at once, all of it | If its system writes to its own swap, has less than half of that left, loses it so fast that there would be nothing in three looks, or stops answering. It is looked at every second while it is without something. Then it is not asked again in 10 minutes |
| Given back little by little | When the node has more than a quarter free. Between a tenth and a quarter nothing is taken and nothing goes back, so that it does not come and go |

If a guest runs out of memory before that, its driver takes back what it gave instead of ending a program (`deflate-on-oom`).

The node does not count on this memory: what is guaranteed, where high availability starts a machine and whether one more fits are decided
with all the memory that each one was assigned, because its guest can have it back at any time.

It takes one more device, and **a machine does not change by updating Oxhive**: new machines, also those made from an image, have it, those from before when somebody chooses it in
their settings, from their next start. It always has the same place, and what a machine was started with is written beside its disks, so it is built the same on another
node or from its saved memory. A node with an earlier version cannot receive it while it runs, only switched off, and then it starts there without it. The same after going back to an earlier version.

So while a paired node has an earlier version, or has never said which one it has, **new machines and copies are made without it**: that a machine can
move while it runs matters more. When all of them know it, the page of each machine without it offers it, from its next full stop and start. Before
going back to an earlier version, the page of updates names the machines that run with it, which could not move until they are switched off, and
those that would lose limits or guarantees.

If its system does not answer (no driver, as in Windows without the VirtIO ones, or a machine that is starting), nothing is asked of it and its page says so.
Machines for ARM do not have it yet, nor nodes with Windows.

## How it is applied

`oxhive.service` has no privileges, and limits belong to control groups, which are of root. There were three ways:

| | |
|---|---|
| A helper with root, like the one of the volumes | One more program with root, to be asked for each start. It would be needed for something that systemd already does |
| Asking systemd for a unit for each machine | It also takes root or a rule of polkit, and with that rule our user could create units for anything |
| **systemd hands over the group of the service** (`Delegate=`) | No program and no privilege. Our user can only share out what the service itself has |

So `oxhive.service` asks for its own group, puts Oxhive in `manager`, the consensus and the high availability in `first` and each machine in `machine-ID`. The program that
starts the modules makes `first`, so it is there also while the manager of machines is not. A machine sits in its
group before it is QEMU, so that all of its memory is counted. The groups stay when the service stops or is updated, and so do
the limits. A QEMU that somebody controls [cannot open them](CONFINEMENT.md).

**The disks are different.** Their limits are in QEMU, which has the same for all the disks of a machine wherever they are: a file, a volume or a
share of the network. The control group would only see the drives of the node, not a share, and it needs a number for each drive. A move
that [slows down the writes](MIGRATION.md) of a machine uses the same place in QEMU, so both are written by the same code: the
lower one counts meanwhile, for each disk, and what was chosen comes back after it. Without a control group these limits count all the same, also on Windows.

**The network** is limited by the filter that each card already goes through, in `oxhive-net`: what goes over the limit is dropped, and the
other end slows down, as with a slow line. After a pause, as much as fits in one second goes at once
(125 MB with a limit of 1 Gbit): the kernel does not let this filter have less. There is no queue, so nothing more to create or undo in the kernel, and nothing that adds
delay. It goes on without Oxhive, it is there before the machine starts, and it goes with it to another node. What comes from
[remote access](NETWORKS-ACCESS.md) counts too. What is sent to everybody counts once for each card that it goes to. A card on NAT or on a bridge
does not go through that filter, so it has no limit, and the page of the machine says so. While `oxhive-net` does
not answer the limit that there was goes on, and the page shows that one beside the one chosen, which counts a few seconds after it is back.

Every 5 seconds, and after each change, what the kernel has is compared with what it should have, and only
the difference is written. There is nothing to undo when a machine starts, ends or arrives, whoever did it.

The machines hang directly from the group of the service, and not from one for all of them: with one in between, an
earlier version of Oxhive could not start again while they run.

## When it cannot be applied

The machines run all the same, and the page of each one says what is not limited and why:

- **Without systemd 254 or later**, without control groups of version 2, or started in another way than with the
  service of the package: no shares, no limits and no ceiling. On Linux, who is ended first still counts.
- **On Windows**: only the limits of the disks count.
- **Machines that were already running** when this version arrived: the processor counts at once, and the memory from their
  next start, because what they had taken stays counted where it was.

## What happens to it

| | |
|---|---|
| Moving to another node, high availability | It goes with the machine |
| Moving to a node with an earlier version | What that one does not know does not count there. Whoever moves it reads what that is and has to accept it; when high availability empties a node nobody is asked, and the task says it. The node that it left keeps it, and it counts again when the machine comes back there from the older one. On any other node it has to be chosen again |
| Its node dies and one with an earlier version starts it | It starts, without what that version does not know, and nobody there can say so. It is not recovered by itself |
| Returning to a snapshot, restoring over the machine | It stays as it is now: it is a decision of today |
| Moving where a guarantee cannot be kept | Refused, with the reason. A machine that is off moves, and it is looked at when it starts |
| Another machine from a backup, a copy, a template | It has the same as the original. If whoever makes it may not decide what each machine gets, it does not go before a normal one: the limits stay, the rest does not, and the answer says so |
| Going back to an earlier version of Oxhive | What that version does not know stops counting, and is lost for a machine as soon as that version writes its settings. The machines and the networks go on. A version from before there were priorities refuses the machines that have one, or a share or a limit of the processor: leave them as normal first. The page says which ones before [going back](UPDATES.md) |

## What was measured

On a virtual server that was busy with other work, with KVM. Two machines that wanted all the processor they could get:

| | Critical to normal | Normal to background | Critical to background |
|---|---|---|---|
| 2 cores each, on the same 2 processors, load 14 to 24 | 4.0 | 4.0 to 4.4 | 16 to 17 |
| 6 cores each, on the same 6 processors, load 17 to 25 | 2.9 to 3.1 | 2.9 to 3.0 | 4.9 to 5.1 |

So with many processors that are also wanted by others, the difference may be a good deal less than the one of the shares.

What was guaranteed, on a node of 6 processors with a load of 14 and two normal machines of 6 cores that wanted everything:

| | Cores that it had |
|---|---|
| A machine of 1 core, critical and without a guarantee | 0.80 |
| The same with 1 core guaranteed, every 10 seconds | 0.91, 0.87, 0.94, 0.92, 0.93, 0.95, 0.99, 0.97 |
| That one, and two of 2 cores with 1.5 guaranteed to each | 0.94, 1.45 and 1.49. The other two were left with 0.27 and 0.23 |

A guest with 3 GiB that filled 1.8 GiB and then freed it, with QEMU 8.2.2: without the device its process stayed at 2.4 GiB for as long as it
was looked at, with it it went back to 0.7 GiB in 12 seconds. The price: writing those 1.8 GiB again took 44 s instead of 27 s, because the node has to
give the memory again, as the first time. That was in a machine inside a machine, where this costs the most. Asked for half of its memory while it was moved running, it arrived without the
same half, and had it all back when it was given.

The same, all of it done by Oxhive, with a guest of 3 GiB with Linux on a node that was made to look short
(`tests/real/memory.py`):

| | |
|---|---|
| From when the node is short until half of its memory was asked for | 39 to 52 s |
| What its process had | From about 1.8 or 1.9 GiB to 1.5 |
| With 2560 MiB guaranteed | It was asked for 512, and never more. Known again after Oxhive restarted |
| When the node had enough | All back in 15 to 18 s |

Then programs in it took about 2200 MiB as fast as they could, which is 1200 more than it had left. Meanwhile somebody listed a folder and logged in by SSH,
over and over. On the busy virtual server of above, once, when each guest was still looked at every 5 seconds:

| | It took | Worst `ls` | Worst login |
|---|---|---|---|
| With nothing taken from it, before and after | 74 and 49 s | 1.6 and 0.6 s | 5.1 and 9.0 s |
| Without half, one program | 68 s | 1.3 s | 5.9 s |
| Without half, two programs | 46 s | 2.3 s | 12.9 s |
| Without half, two programs, and Oxhive stopped | 63 s | 8.8 s | 38.7 s |

There it took as long with nothing taken, so the time was of the node, a machine inside a machine. The same trial on virtual machines of GitHub, with
Ubuntu 24.04 (QEMU 8.2.2) and Debian 13 (QEMU 10.0.13), says what being without half costs. *Before* is with a look every 5 seconds, two
rounds on each system. *Now* is with a look every second while something is taken, and twice as much left to the guest: **one round on each**, so take
the difference as approximate. Each figure is of one taking of 2200 MiB, in seconds, and in brackets the worst login meanwhile:

| | Ubuntu, before | Ubuntu, now | Debian, before | Debian, now |
|---|---|---|---|---|
| With nothing taken from it | 0.7, 1.0, 0.8, 1.1 (1.2) | 0.9, 1.1 (1.1) | 0.4, 0.6, 0.4, 1.3 (0.6) | 0.4, 0.5 (0.5) |
| Without half | 5.9, 6.2, 6.1, 5.5 (5.0) | 4.4, 3.5 (1.7) | 5.8, 6.4, 10.1, 5.5 (6.1) | 3.3, 2.9 (1.4) |
| Again, once it has it back | 1.1, 0.7 (0.4) | 1.0, 0.7 (0.4) | 0.7, 0.8 (0.2) | 0.3, 0.2 (0.2) |

So a guest that is without half of its memory and wants it all at once still waits for it: about four times as long as with nothing taken on Ubuntu, and
seven on Debian. Before it was between six and seven, and ten. Whoever logs in waits about a third of what they did, and less on Debian. It is paid once: the next time it is as fast as if nothing had been taken.

With Oxhive stopped only the driver of the guest gives memory back, and the look does not matter. In three rounds on each system it took 44.4, 6.8 and 7.1 s on
Ubuntu, and 12.4, 8.4 and 8.6 s on Debian, and a login waited for nearly all of it. We do not know why one of them took 44.

Linux ended no program in any of them, not even with Oxhive stopped. One that asked for more than the whole machine was ended, so it would have been
seen. With the look every 5 seconds the guest got down to nothing available each time. With the one every second it did not while Oxhive ran, but it was left with 24 MiB at the least.

The look every second does not show in what Oxhive uses while nobody asks for anything. For 60 seconds, once each, with one machine, as a part of one processor:

| | Ubuntu, before | Ubuntu, now | Debian, before | Debian, now |
|---|---|---|---|---|
| Oxhive, with nothing taken | 0.30 % | 0.28 % | 0.25 % | 0.28 % |
| Oxhive, with 512 MiB taken | 0.27 % | 0.28 % | 0.25 % | 0.22 % |
| The machine, with nothing taken | 0.43 % | 0.38 % | 1.50 % | 0.93 % |
| The machine, with 512 MiB taken | 0.45 % | 0.43 % | 1.47 % | 0.83 % |

## What others get wrong

- In Proxmox VE the same weight (`cpuunits`) goes by default to a machine with 1 core and to one with 32, so the large one
  suffers first. Here it is for each core.
- Both Proxmox VE and vSphere ask for numbers that mean nothing alone: 1024 units, 2000 shares. Here the page says what
  they mean now, in cores.
- Limits that are set and forgotten: a machine is slow for months and nobody knows that it was its own limit. Here the page
  says for how much of the time it was at it, and so does Prometheus.
- In vSphere a limit of memory lower than that of the machine makes it swap without saying so inside. There is no such limit here.

## What it does not do yet

- Shares of the disk: its importance does not count there, only its limits. The kernel can share a drive out, but only with the `bfq`
  scheduler or with `io.cost`, which somebody with root has to turn on and measure for each drive. For a machine that
  disturbs the others, give it a limit. That the limit is kept is measured; how much of a saturated drive it leaves to the others is not.
- A guest that is without part of its memory is looked at every second. One that wants a lot at once may still be left with nothing available until then, and its driver gives back what it can.
- A node with ZFS whose cache has most of the memory. Measured with 15.6 GiB, 12.4 of them of the cache: a machine of 3 GiB started, and its
  system had 2000 MiB in 3.9 s instead of 1.2. Another one grew by 1.5 GiB while it ran and had 3400 MiB in 10.9 s. No page of memory took more than 0.12 s, and
  nobody was asked for memory. A node with more memory was not measured.
- Machines being asked for memory by a node that is really short was seen once with ZFS and once without it. With ZFS: with 15.6 GiB, and 6.6 % of them left to be had, the machine without a guarantee
  was asked 4 s later and went from 4449 to 4244 MiB. The one with its memory guaranteed kept it all, and the other had it back 4 s after there was enough. Without ZFS,
  with four machines and 6.9 % left, the two that did not use theirs were asked within 9 s. Their systems went from 1404 to 1020 MiB, the one with its memory guaranteed and the one that was using its own
  kept it all, no system ended a program, and all had it back when there was enough. In what is measured above the node only looked short to Oxhive.
- The memory that a machine was given [while it ran](RUNNING.md) goes back when it is free, but is not asked for: only what it started with is.
- A machine has its limits of disk less than a second after it starts, not from its first moment.
- Being told why without a control group of its own and without `oxhive-node`: then it is only *something outside*. The same if the kernel wrote it and
  the journal was not kept, or if `systemd-oomd` ended one without a control group of its own.
- Containers: they have limits of their own, and are not counted in *at least*.
- Other programs of the node. The service has twice the weight of any other one, but whatever somebody runs by hand
  in a session takes its part too.
- QEMU that is started for a backup, a move or a test restore goes in the tenth of Oxhive.
