# Priorities, guarantees and limits

[Español](es/13-priorities-and-limits.md)

At the end of this chapter you will be able to decide which machine goes first when the node has not enough for all, to promise one what it needs, and to put a limit on one that takes too much.
Before it, read [Machines](10-machines.md).

Who goes first, a limit of processor, the ceiling of memory and which machine is ended first were tried with Ubuntu 24.04 on a virtual server. The rest comes from the program and from its
document [What each machine gets of its node](../RESOURCES.md), which has the figures that were measured, and where.

## Two different questions

A node lends its processor and its memory to its machines. While there is enough, nobody has to decide anything, and most nodes live like that. There are two moments in which somebody has to decide:

- **All want the processor at the same time.** Nobody is ended. Each one goes slower, and the question is how much slower.
- **There is no memory left.** Memory cannot be shared by turns as the processor is. The system of the node ends a program to go on, and the question is which one.

You answer both with a single word for each machine, its **Importance**:

| Importance | Processor, for each core | If the node runs out of memory | For what |
|---|---|---|---|
| **Critical** | 4 times that of a normal machine | The last one to be ended | The database that the others need |
| **Normal** | | | Everything, if you decide nothing |
| **Background** | A quarter of a normal machine | The first one to be ended | Reports, tests, copies |

![With all three asking, the critical machine gets most of the node. When only the background one asks, it gets all of it](img/13-share.svg)

The drawing is of a node with 4 cores and three machines with 4 cores each. Look at the second line: the importance takes nothing from anybody while there is enough. A background machine that is alone uses the whole node.

Oxhive keeps a tenth of the processor for itself, because the page and [high availability](62-high-availability.md) depend on it. While machines start it keeps a quarter, so that many can start at once. It takes nothing of what is guaranteed. What it does not use is for the machines.

> **Careful.** If everything is critical, nothing is. Three critical machines share the node as three normal ones do. Keep the word for one or two.

## A real case: the reports slow the shop

The node of Ana has three machines: `db`, the database; `shop`, which uses it; and `reports`, which adds up the sales every night. The reports now take until ten in the morning, and the first customers wait.

1. Open the page of `db`. In the panel **Priority, guarantees and limits**, press **Change…**.
2. In **Importance**, choose **Critical**. The dialog says in a sentence what it means. Press **Save**.
3. Do the same in `reports` with **Background**.

It counts at once. No machine has to be restarted, and nobody inside notices anything except the speed.

Now the panel of `shop` says what Ana wants to know:

| Line of the panel | What it says |
|---|---|
| **Importance** | The word that you chose |
| **Processor** | `At least 0.7 cores`, *if every machine wants all it can use* |
| **Guaranteed** | What you promised it, and if it is **Kept**. Only with a [guarantee](#a-guarantee) |
| **Limit of processor** | `None`, or the one that you set |
| **Waiting for the processor** | For how much of the last seconds it wanted the processor and did not have it |
| **At its limit** | For how much of the last seconds its own limit held it. Only with a limit |
| **Limit of its disks**, **Limit of each card** | The ones that you set. Only with a [limit](#a-limit-for-its-disks-and-its-network) |
| **Memory with its process** | `At most …`: past that, [only this machine is ended](#a-machine-that-takes-too-much-memory) |
| **Not limited** | What could not be applied on this node, and why. If it is not there, all of it counts |

**Processor** is the worst case: all the machines asking for all at the same time. It usually gets more. It is not a promise either: if you start another machine tomorrow, the figure goes down. For a promise there is the guarantee.

**Waiting for the processor** is the line to look at when somebody says that a machine is slow. If it is near zero, the processor of the node is not the cause, and more importance will change nothing. Look at the [disks and the network](80-find-a-fault.md) then.

## It counts for each core

A machine with 8 cores gets 4 times what one with 2 gets, with the same importance. It is as if each core were a person in a queue: a larger machine sends more people.

So more cores is also more priority. To slow a machine that has too many, take cores from it, or make it **Background**.

## A guarantee

The importance says who goes first. A guarantee says how much, and the node keeps it whatever the others do. In the same dialog:

- **Always at least**: so many cores of the node. What the machine does not use is for the others meanwhile.
- **Memory that is always its own**: so many MiB. When the node is short, it asks its machines for the memory that they have free. This part is never asked for.

A node only promises what it can keep:

<!-- pending: when each machine counts with what QEMU needs besides its own memory: the row of the memory, the 15 GiB below and the exercise. Together with chapter 82 -->
| | What a node can promise | What counts against it |
|---|---|---|
| Processor | 90% of its cores. The rest is for Oxhive | What you guaranteed to the machines that run |
| Memory | All but a sixteenth, which is never less than 256 MiB nor more than 4 GiB | All the memory of the machines and containers that run, guaranteed or not |

So a node with 4 cores and 16 GiB can promise 3.6 cores and 15 GiB. If Ana guarantees 2 cores to `db`, 1.6 are left to promise to others.

Look at the second row. While one machine has memory guaranteed, the node does not give more memory than it has, to any machine. A machine without any guarantee is refused too, if there is no memory for all of them.

A machine that is off counts nothing. If somebody asks for more than there is, when you write it, when the machine starts or when it is moved running, Oxhive says no and gives the figures. If [high availability](62-high-availability.md) starts it, or the node starts and nobody is looking, it runs all the same: a machine without its guarantee is better than none. Then its page says **Not kept now**, and why.

On a full node it takes about a minute to have all the processor that you guaranteed.

The guarantee is for the whole machine. The work of its disks and its network is paid from it too, so a database that reads a lot has less left for its own programs: give it a little more than
what its programs need. With 1 core guaranteed and all the others busy, the programs of a machine that only worked out had practically the whole core. Those of one that also read between 1160 and 1660
times per second had between 0.73 and 0.89 ([measures](../RESOURCES.md)).

> **Careful.** Guarantee what the machine cannot do without, and not what it has. If you guarantee everything to all of them, the next machine does not start.

## A limit

A priority only counts when there is not enough. A **limit** always counts: with **Never more than** 0.5 cores, a machine uses half a core even if the rest of the node is asleep.

It is for few cases: a machine that you rent to somebody, a program that heats the node for nothing, or a trial of how something behaves on a small computer. In any other case use the importance, which wastes nothing.

> **Careful.** Limits are forgotten. A machine is slow for months and nobody remembers why. Before you look for the cause of a slow machine, look at the line **At its limit**.

The work that the node does for the disks and the screen of the machine counts too. With a very low limit, its disks also go slower.

## A limit for its disks and its network

One machine that copies files all night can make the others slow without using the processor. The dialog has three fields for that:

- **Its disks, never more than**: MiB per second, reading and writing, all its disks together.
- **Operations of its disks**: how many reads and writes per second, all its disks together. It is the one for many small pieces, as in a database.
- **Each network card, never more than**: Mbit per second sending, and as many more receiving. After a pause, what fits in one second goes at once.

They count at once, and the machine goes on running. The limit of the network is only for cards on the [networks of the node](41-networks-of-a-node.md): with one on NAT or on a bridge it does not count, and the page says so.

The importance does not count for the disks. A critical machine does not go first there. If one disturbs the others, give a limit to that one.

## With numbers

If three words are not enough, open **With a number instead** in the dialog and write a **Share of the processor**. It is for each core, and 100 is a normal machine. **Critical** is 400 and **Background** is 25. With 200, a machine gets twice what a normal one does.

The number changes only the processor. Who is ended first when there is no memory still depends on the importance.

## A machine that takes too much memory

![Background machines are ended first and critical ones last. A machine that takes far more than it has is the only one ended](img/13-memory.svg)

You give memory to a machine, and QEMU, the program that runs it, needs some more around it. The process of each machine has a ceiling: its memory, a sixteenth more, and 1 GiB. For a machine of 4 GiB, that is 5.25 GiB. On a node without KVM it is 1 GiB more.

A healthy machine never gets there. One that does has a fault, or somebody has taken control of it. The system ends that one and does not touch the others. You do not have to set anything, and you cannot turn it off.

This is not the memory inside the machine. If the programs inside use all of it, the system inside deals with that, and the node sees nothing strange.

## What goes wrong

**The node ran out of memory and the system stopped this machine.** You gave the machines more memory than the node has, and they used it. Start it again when there is room, give less memory to some machine, or move one to [another node](61-moving-machines.md). If the wrong one was ended, look at its importance.

**Its process took much more memory than the machine has, so the system ended it. The others were not touched. Its log may say more.** It reached its ceiling. Look at its log in the page. If it happens again, update the node: it is a fault of a program and not of your settings.

**Its memory: it was already running when its limits came, so they count from its next start.** It is in **Not limited**. Its processor already counts. Restart it from the page when you can.

**Its processor and memory: …** in **Not limited**. The node cannot share. It needs systemd 254 or later, control groups of version 2, and Oxhive started as a service. A node installed from the image has them, so somebody changed something. The machines run all the same, without shares, limits or ceiling.

**The share of the processor goes from 1 to 10000, and 100 is a normal machine**, and **The limit of processor goes from 10 to 12800, and 100 is one core.** You see them from a program that uses the API. There, limits are in hundredths of a core.

**This node could not keep what it guarantees: …** What follows says how much is missing and to whom it is promised. Take something from the guarantee of another machine, ask for less, or use another node. Somebody who may not see the whole node reads **What this node has guaranteed to its machines leaves no place for this one now**, without the figures.

**It cannot be guaranteed more processor than its limit.** You wrote both, and one says the opposite of the other. The guarantee cannot be more than the cores of the machine either, nor more than its memory.

**Leave a guarantee empty rather than 0.** An empty field is no guarantee.

**Change cannot be pressed.** What one machine gets the others lose, so being administrator of one machine is not enough. It needs the permission *Decide what each machine gets of the node*, over the whole node. See [People and roles](50-people-and-roles.md).

## What it does not do

- **Turns for the disk.** There are limits for it, but the importance does not count there.
- **Containers** have limits of their own, and do not count in *at least*. They are in [Containers](18-containers.md).
- **Other programs of the node.** What somebody runs by hand on it takes its part too, also of what you guaranteed.

## Try it

**1.** A node has 4 cores. Two machines with 4 cores each, both **Normal**, work as much as they can. How much does each one get? And if you make both **Critical**?

<details><summary>Answer</summary>

Oxhive keeps up to a tenth, so at least 1.8 cores each. If both are critical, the same: the importance only compares.

</details>

**2.** Give a Linux machine a limit of 0.5 cores, and run `sha256sum /dev/zero` inside. Look at **Limit of processor** and **At its limit**. Then take the limit away without stopping the program.

<details><summary>Answer</summary>

**At its limit** goes up, although nobody else wants the processor. When you empty the field **Never more than** and save, it goes away in a few seconds and the program goes faster. Stop it with Ctrl+C.

</details>

**3.** `shop` is slow. Its panel says that it waits 1% of the time and that it has no limit. Do you make it **Critical**?

<details><summary>Answer</summary>

No. It already has all the processor that it asks for. The cause is somewhere else: its disk, its network, the memory inside, or the database that it waits for.

</details>

**4.** A node has 4 cores. `db` has 2 cores guaranteed and `shop` has 1, and both run. You want 1 core guaranteed for `reports`. What happens?

<details><summary>Answer</summary>

It is refused if `reports` runs, and if not, when you start it. The node can promise 3.6 cores and 3 are promised already, so 0.4 are missing. Ask for 0.6, or for nothing: without a guarantee it starts, and takes what the others leave.

</details>

## Every setting

| Setting | Values | Without anything |
|---|---|---|
| **Importance** | **Critical**, **Normal**, **Background** | **Normal** |
| **Always at least** | Cores of the node, up to those of the machine and to its limit | No guarantee |
| **Memory that is always its own** | MiB, up to the memory of the machine | No guarantee |
| **Never more than** | From 0.1 to 128 cores of the node | No limit |
| **Its disks, never more than** | From 1 to 1000000 MiB per second, all together | No limit |
| **Operations of its disks** | From 50 to 10000000 per second, all together | No limit |
| **Each network card, never more than** | From 1 to 100000 Mbit per second, each way | No limit |
| **Open connections of each card, at most** | From 100 to 4000000 | An eighth of what the node can follow: 32768 in most |
| **Share of the processor** | From 1 to 10000, and 100 is a normal machine | 400, 100 or 25, by its importance |

They are in the panel **Priority, guarantees and limits**, and in **Edit…** of **Hardware**. In a program they are `resources` in the settings: `PUT /vms/{id}` with `importance`, `cpu_guaranteed`, `memory_guaranteed`, `cpu_limit`, `disk_limit`, `disk_operations`, `network_limit`, `connection_limit` and `cpu_share`. For the processor, 100 is one core there. What the panel shows is `share` in `GET /vms/{id}`.

The node follows the connections of all its machines in one table. With its limit, a machine that opens too many leaves the others with room for theirs. When it reaches it, the ones that are open go on and new ones do not begin. The panel says how many were refused, and there is an [alert](70-every-day.md). Raise it for a machine that serves many people at once.

What happens to them:

| When | |
|---|---|
| The machine moves to another node | They go with it |
| It returns to a snapshot, or a backup is restored over it | They stay as they are now |
| It moves to a node that cannot keep its guarantee | A machine that runs is refused, with the reason. One that is off moves, and it is looked at when it starts |
| Another machine is made from it, from its backup or from its template | It has the same. If whoever makes it may not decide this, it does not get what puts it before the others |

[Prometheus](../METRICS.md) also gets them: `oxhive_vm_cpu_least_cores`, `oxhive_vm_cpu_waited_seconds_total`, `oxhive_vm_cpu_held_seconds_total`, `oxhive_vm_memory_ceiling_bytes`, `oxhive_vm_cpu_guaranteed_cores`, `oxhive_vm_memory_guaranteed_bytes` and `oxhive_vm_guarantee_kept`, which is 0 while something is not kept.

## To know more

- [What each machine gets of its node](../RESOURCES.md): how it is done with the control groups of Linux, and why.
- [Change it while it runs](12-change-while-running.md): more processors and memory for a machine.
