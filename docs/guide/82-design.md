# How to design it

[Español](es/82-design.md)

At the end of this chapter you will be able to say how many nodes you need, how much memory, which drives and which network, before you buy anything. There are three complete examples, with their sums, and you put your figures in their place. The trial of the second and the third, on virtual servers with a sixteenth of that memory, was not tried yet.
You need [The ideas](00-ideas.md). [High availability](62-high-availability.md) and [A plan of backups](35-a-plan-of-backups.md) go deeper into two of the decisions.

> **Careful.** Oxhive is at an early stage: do not use it in production yet. Try it with what you can afford to lose, and with backups that you have restored. The designs of this chapter are for learning to do the sums. [Known limits](../LIMITS.md) says what does not work or works differently from what you would expect. Read it before you buy.

## Begin with the people

The size of the processor comes last. First write, for each thing that people use:

1. **How long can it be off?** A day, an hour, a minute.
2. **How much work may be lost?** That of a day, of an hour, nothing.
3. **Who will be there when it fails?** A cluster of three nodes that nobody understands is worse than one node with good backups.

The answers of the most demanding thing decide the shape:

![Three questions lead to one node with backups, two nodes, a shared drive with three nodes or two and a third vote, or a second site](img/82-which.svg)

| Shape | If a node dies | What it asks of you |
|---|---|---|
| **One node** | Off until you repair it or restore in another computer | Backups on another drive and in another place |
| **Two nodes** | You start the important things in the other, by hand, from their backup | The same, and that each one has room for the important things of the other |
| **Two nodes, a shared drive and a third vote** | As with three nodes, if all of it fits in the one that is left | A cluster, a drive of NFS 4 on the network, and half of the memory free. The [third vote](62-high-availability.md#with-two-nodes-a-third-vote) can be in that drive |
| **Three nodes and a shared drive** | The protected machines start in another by themselves, in [half a minute to some two minutes](62-high-availability.md#how-long-it-takes) | A cluster, a drive on the network, and somebody who knows both |

Two nodes with [high availability](62-high-availability.md#why-three-nodes) and nothing else is not a shape. If one is lost, the other has no majority, and stops the machines that it should protect.

> **Good to know.** With a shared drive, the drive is now the thing that must not fail. Three nodes do not help if it is one old box. It needs its own redundancy, its own power, and it needs backups **outside of it**.

## Memory

Memory is what runs out first. Add three things:

```text
memory of the machines that are on
+ what the node keeps for itself: 4 GiB, or a sixteenth if that is more
+ what comes from another node, if one fails
```

- Give each machine what it needs, and not what it might need one day. It is easy to [give it more](12-change-while-running.md) later.
- Do not promise more memory than there is. When it really runs out, the node [ends a machine](13-priorities-and-limits.md).
- For *n* nodes that must stand the loss of one, all the protected machines have to fit in *n* − 1. With three nodes, fill each one to two thirds at most.

<!-- pending: when each machine counts with what QEMU needs besides its own memory: this paragraph, the --memory-mib and the 56 of 60 GiB of the third example, which may stop fitting, and the answer of exercise 3. Together with chapter 13 -->
Neither **What if** nor high availability takes away what the system of the node uses. They count the memory of the machines, and compare it with the one that the node has. In a cluster, you say how much that is: give `--memory-mib` without the part of the node, as in the third example.

## Processor

The cores can be shared, because almost all machines sleep almost all the time. **What if** and high availability count **four virtual cores for each real one**. For ordinary offices it is a reasonable beginning. For machines that calculate all day, count one for each.

In a cluster, buy all the nodes with processors of the same maker: no running machine goes between Intel and AMD. They can be of different years, and then the machines have [the best that all of them have](10-machines.md#kind-of-processor), so one that is much older holds the others back.

## Drives

What makes machines slow is almost never the processor. It is the time that the drive takes to confirm a write, and [The ideas of storage](20-storage-ideas.md#it-is-what-makes-a-machine-slow) says how to measure it.

| For | Choose |
|---|---|
| The machines | SSD or NVMe, two as a mirror, which [the installer makes](01-install.md#two-drives-as-a-mirror). For databases, those for servers, with protection against power cuts |
| The system of the node | It may be in the same ones. In a cluster, do not put it in a slow one: the agreement of the nodes is written there, and has to be saved in 0.4 seconds or less |
| The backups | Another drive, always. A hard drive is good for this |
| The second copy | Another building, or a rented place |

A mirror protects from a drive that breaks. It does not protect from a deletion, a virus or a fire. Only backups do.

For the size: what the machines have written today, and what it will grow in three years, and a fifth free. That of the backups is worked out step by step in [A plan of backups](35-a-plan-of-backups.md#step-4-how-much-space).

## Network

| What travels | How to size it |
|---|---|
| What people do with the machines | 1 Gbit/s is enough for most offices |
| The disks, if they are on a shared drive | 10 Gbit/s. Every write of every machine goes through there, with the delay of the cable |
| Machines that move | Their memory. See below |
| The agreement of the cluster | Very little, but it must not be cut. If you can, a cable and a switch of its own |

This is only arithmetic, and a real network does not reach it. It is the memory divided by the speed:

| Memory that moves | 1 Gbit/s | 10 Gbit/s | 25 Gbit/s |
|---|---|---|---|
| 8 GiB | 69 s | 7 s | 3 s |
| 40 GiB, a whole node | 344 s | 34 s | 14 s |

And the power: a UPS that lasts for 10 minutes gives time for the machines to shut down in order, if something tells the node to do so. Connect the switch to it as well.

## Three examples

### Ana's shop: one node

Three machines: `shop` with 8 GiB, `files` with 4 and `test` with 4. The shop may be off for one hour, and it can lose 4 hours of work.

```text
Memory:   8 + 4 + 4           = 16 GiB of machines
          + 4 for the node    = 20 GiB   -> buy 32
Cores:    4 + 2 + 2           = 8 virtual -> 4 real are enough
Drives:   260 GiB written     -> two SSD of 1 TB as a mirror
Backups:  594 GiB             -> a hard drive of 1 TB, and a copy in another street
```

The figures of the drives are those of [A plan of backups](35-a-plan-of-backups.md#the-example). With 32 GiB there is room to start a restored copy of the shop beside the other one, which is how she tries her backups.

**What it does not cover.** If the node burns, the shop is off until there is another computer. Ana has it written down, and accepts it.

### A workshop: two nodes

Two equal nodes, `north` and `south`, with 64 GiB. The important machines are `erp`, with 16 GiB, and `mail`, with 8. There are seven more, that can wait for a day.

```text
north:    erp 16 + three others of 8     = 40 GiB
south:    mail 8 + four others of 8      = 40 GiB
If north dies: 40 + 16 (erp)             = 56 GiB in south
If south dies: 40 + 8 (mail)             = 48 GiB in north
Each node has 64 - 4 for itself          = 60 GiB
```

It fits. The backups of `north` go to a drive that `south` also sees, and the other way round, so that the [restore](31-restore.md) begins at once. They are [paired](60-several-nodes.md), and not in a cluster: the disks of the machines are in each node, so none could start by itself on the other one.

**What it does not cover.** Somebody has to be there and start `erp` by hand. What was written after the last backup is lost.

### A company: three nodes and a shared drive

Three nodes with 64 GiB and 16 cores, and a drive on the network. Eight machines, all protected:

| | north | south | east |
|---|---|---|---|
| | `db` 24, `files` 16 | `erp` 24, `web-1` 8, `names` 8 | `mail` 16, `web-2` 8, `watch` 8 |
| Memory in use | 40 GiB | 40 GiB | 32 GiB |

To the cluster you say 60 GiB for each node, and not 64, so that the node keeps 4: `--memory-mib 61440`.

![The memory of three nodes, and where each machine of north goes if it dies: db to east and files to south, both within 60 GiB](img/82-one-fails.svg)

```text
Together:              112 GiB
Two nodes that remain: 2 x 60 = 120 GiB
```

The sum fits. But machines are not water: each one has to fit whole. So look at each node separately:

| It dies | Where its machines fit | The fullest one |
|---|---|---|
| `north` | `db` to `east`, `files` to `south` | 56 of 60 GiB |
| `south` | `erp` to `east`, `web-1` and `names` to `north` | 56 of 60 GiB |
| `east` | `mail` to `north`, `web-2` and `watch` to `south` | 56 of 60 GiB |

There is room for nothing else. One machine more of 16 GiB would run today without a complaint, and on the day of the fault something would stay off. When it is needed, buy memory first.

**What it does not cover.** Two nodes at once, and the shared drive. The backups go to another device, in another room. If the company cannot be without its drive for a day, it needs [another site](33-another-site.md).

## Ask Oxhive

You do not have to do these sums twice. **Capacity**, **What if** answers with the machines that you have:

- **A node fails**: where each machine would go, and which ones would not fit.
- **I add machines**: how many cores, how much memory, how much disk.
- **I replace a node**: with another processor and memory.
- **I move a machine**.

It changes nothing, and it works between [paired nodes](60-several-nodes.md) without a cluster. In a cluster, **Availability** says it all the time, machine by machine, in the column **If its node failed now**.

Ask it after each new machine. A design is right only on the day when it is made.

**Capacity** looks at the nodes every ten minutes, and its page says when it did: *As of*, with the hour. A machine that you have just made, or a node that you have just paired, may not be counted until then. A node that it has not seen yet is not in the lists.

## What goes wrong

| Mistake | What happens | Better |
|---|---|---|
| Two nodes with high availability | The loss of one stops everything | A [third vote](62-high-availability.md#with-two-nodes-a-third-vote), a third node, or two without a cluster |
| Three nodes at 90 % of their memory | One dies, and a part starts nowhere | Two thirds at most |
| The backups in the shared drive of the machines | The same fault takes both | Another device, and another place |
| Buying for five years | Money that sleeps, and does not get younger | For two or three, with free slots for memory |
| Everything redundant except the switch | One plug stops all | Follow the cable of each thing, and ask what happens if it is cut |
| No fault was ever rehearsed | The first one is on the worst day | [A quiet day](62-high-availability.md#6-try-it-one-quiet-day), twice a year |

## Try it

**1.** Three nodes with 128 GiB. How much memory can the protected machines have together?

<details><summary>Answer</summary>

A sixteenth for the node is 8 GiB, so 120 for each one. Two that remain have 240 GiB, which is 80 in each node of three. And no machine may be so large that it does not fit in the hole that is left: look at each node separately.

</details>

**2.** In the third example, somebody asks for a machine of 8 GiB for tests. It fits in `east`, which has 28 GiB free. Do you make it there?

<details><summary>Answer</summary>

Not to have it always on. Together they would be 120 of 120 GiB, but no node would have a hole for the largest one. If `north` dies, `db` needs 24 GiB, and `east` and `south` would have 20 each. It does not matter that the new one is not protected: it takes the room all the same. Buy memory first, or switch it on only
while it is used, and off again. **What if** answers it before you make it.

</details>

**3.** Take your node. Write what each machine has, add the part of the node, and compare it with what there is. Then ask **What if** the same.

<details><summary>Answer</summary>

If yours is larger than its answer, it is the part of the node, which it does not count. Believe yours.

</details>

## The sheet

```text
DESIGN OF ______________________   Date: __________

The most demanding thing:     ____________________
  Can be off:  __________     Can lose:  __________
Shape:                        1 node / 2 nodes / 3 and a shared drive
Memory of the machines:       ______ GiB
  + for each node:            ______ GiB
  + if one fails:             ______ GiB
Virtual cores / real cores:   ______ / ______
Written today / in 3 years:   ______ / ______ GiB
A flush takes:                ______ ms
Backups go to:                ____________________
Does not cover:               ____________________
```

## To know more

- [Capacity](../ADVICE.md): how it foresees what will run out.
- [High availability](../HA.md): what the nodes and their drives have to give.
- [Known limits](../LIMITS.md).
- The next chapter, [How it works inside](83-how-it-works.md).
