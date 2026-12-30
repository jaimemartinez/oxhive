# The ideas

[Español](es/00-ideas.md)

At the end of this chapter you will know what the words of the page mean: machine, container, node, network, snapshot,
backup and cluster. You do not need to know anything before, nor to have Oxhive installed.

## One computer that does the work of several

A server is a computer that works for others: it keeps the web of a shop, the mail of an office, the photographs of a family.
The careful way of having three of those jobs is to have three computers, so that a failure in one does not break the others.
It is also wasteful, because each one is nearly idle most of the time.

A **virtual machine** is a computer made by a program. It has a processor, memory, a disk and a screen, and
the system that you install inside believes that they are real. In this guide it is just a **machine**. Several of them fit in one real
computer, each apart from the rest.

![Three nearly idle computers become three machines in one node, and what was free is together](img/00-one-for-each.svg)

The real computer is a **node**. The program that makes machines possible is a **hypervisor**. In Oxhive that is KVM, which is already
inside the Linux of the node, together with QEMU, which makes the parts of each machine. Oxhive is what surrounds them: the page
where you create machines, their disks, their networks, their copies and who may touch them.

## A machine

![Two machines with a system of their own and a container that uses that of the node, on the hardware](img/00-node.svg)

A machine has a whole system of its own, from the first program that starts it. So one node can have
Linux and Windows machines side by side. What happens inside one, even a system that crashes or is attacked, stays inside.

Seen from the node, a machine is two things that are kept: its **settings** (how many processors, how much memory, which cards) and its **disk**, with
all its data.

![Off, a machine is its settings and its disk. On, a program uses processor and memory, and writes on the disk](img/00-off-and-on.svg)

A few things follow, and they explain much of the page:

- A machine that is off costs only the space of its disk.
- To copy a machine is to copy its disk and its settings. That is why ten equal machines take minutes, and not days.
- To move a machine to another node is to take its settings there, and what is in its memory if it is running. Its disk
  goes too, unless both nodes can already see it.
- Changing a setting is not opening a computer with a screwdriver. Many of them change [while it runs](12-change-while-running.md).

Memory is what limits how many machines fit. A processor can be shared out among many, because they rarely need it at once. The memory that a
machine uses is not free for the others.

## A container

A **container** has no system of its own. It is a group of programs, with their files, that the Linux of the node keeps apart
from everything else. It starts sooner and takes less, because there is no second system to start. In exchange, it only runs programs for
Linux, and the wall around it is thinner: all the containers of a node trust the same Linux.

| | Machine | Container |
|---|---|---|
| System inside | Any: Linux, Windows, BSD | Only the programs of a Linux |
| What it shares with the node | The hardware | The hardware and the Linux |
| Moves to another node while it runs | Yes | No |
| Good for | A Windows, a system that you did not prepare, what strangers use | An application that is published as an image, many small Linux services |

You do not have to choose one for everything. [A container or a machine](19-container-or-machine.md) helps in each case.

## A network

A machine has network cards, as a real computer has. The question is what is at the other end of the cable.

![A machine with NAT only goes outwards. Two in a network see each other, and others may reach them](img/00-networks.svg)

**NAT** is how a new machine is connected if you change nothing. It can reach the Internet, and nobody can begin a conversation with it. It is good to
install and to try. If you need to get in, you publish a port, and then the node itself can reach that port.

A **network** joins machines as if they were plugged into the same box. They have addresses in it, they see each other, and you
decide whether it goes out to the rest of your computers. A web and its database go in one.

Part [Networks](40-network-ideas.md) begins with what an address is.

## A snapshot is not a backup

This is the difference that costs people their data.

A **snapshot** remembers how the disk of a machine was at one instant. It is quick to make and takes little space, because it keeps
only what changes afterwards. That is also its weakness: it is on the same drive, and needs it.

A **backup** is a whole copy, kept elsewhere, that can be read without the original. It takes longer. A **second copy** is that backup
again, in another place.

![A snapshot is lost with its drive, a backup on another drive with the node, and a copy elsewhere is kept](img/00-where-copies-are.svg)

Take a snapshot before changing something, and delete it when all went well. Have backups always.

![Two questions that lead to a snapshot, a backup on another drive, or a backup with a copy elsewhere](img/00-snapshot-or-backup.svg)

> **Careful.** Until you choose another place, Oxhive keeps its backups on the same drive as the machines. They help if you
> delete something, and not if the drive breaks. [Backups](30-backups.md) says how to change it.

## Several nodes

With one node, what the node cannot do is not done. If it is switched off to add memory, its machines are off meanwhile.

Two nodes can be **paired**: they know each other and trust each other. Then a machine can move from one to the other while it runs, and one page can
show both.

Three or more, or two with a [third vote](62-high-availability.md#with-two-nodes-a-third-vote), can make a **cluster**: a group that agrees on who does what, even when one of them is missing.

![Three nodes that agree, share a storage and let a machine move from one to another while it runs](img/00-cluster.svg)

A cluster makes **high availability** possible: if a node is lost, another starts its machines. It takes some seconds, for a good
reason. When a node stops answering, the others cannot see whether it is dead or only cut off. If it were still running the machine and
another started it too, both would write on the same disk and destroy it.

So a node that is cut off ends its own machine first, and the others wait until that time has passed for sure.

![A node loses the network, ends its machine between seconds 17 and 20, and another may start it from second 22](img/00-node-lost.svg)

And why three, and not two? Because with two, when they stop hearing each other, neither knows which one is cut off. With
three, the two that still hear each other are the majority. [High availability](62-high-availability.md) tells it second by second.

High availability does not replace backups. If somebody deletes a file, it is deleted in every node at once.

## The words, together

| Word | What it is |
|---|---|
| Node | A real computer with Oxhive |
| Machine | A computer made by a program, with a system of its own |
| Container | Programs kept apart, which use the Linux of the node |
| Hypervisor | The program that makes machines possible: here, KVM with QEMU |
| Disk | Where a machine keeps its data. For the node it is a file or a volume |
| Drive | The real piece where the node keeps things |
| NAT | A connection that goes out, and lets nobody in |
| Network | What joins machines, and them with the rest |
| Snapshot | How a disk was at one instant, on the same drive |
| Backup | A whole copy that does not need the original |
| Second copy | That backup, in another place |
| Paired nodes | Two that trust each other |
| Cluster | Three or more that agree on who does what, or two and a third vote |

All the words of the guide are in [91-words.md](91-words.md).

## Try it

Think of an answer before opening each one.

**1.** You have a computer with 16 GiB of memory. You want a Windows with 8 GiB, a Linux with 4 and another with 4. Do they fit at once?

<details><summary>Answer</summary>

No. The Linux of the node and Oxhive also need memory, and the three machines take the 16 whole. Give less to one, or have only two running. The third one can
exist, off, and take only its disk.

</details>

**2.** Before updating the system of a machine you take a snapshot. The update goes wrong. Next day the drive fails. What could the snapshot
do in each case?

<details><summary>Answer</summary>

After the update, it takes you back in a moment. After the failure, nothing: it was on the same drive. Only a backup on another one helps.

</details>

**3.** A shop has two nodes and wants its machines to start by themselves on the other one if one fails. What is missing?

<details><summary>Answer</summary>

A third vote. With two, when they stop hearing each other, neither has a majority, and starting the machine could destroy its disk. The third can be the drive that both share, a [witness](62-high-availability.md#with-two-nodes-a-third-vote), or a node, which can
be a small one: it is there to vote. The disks also have to be where the other node can see them.

</details>

## To know more

- [Install it](01-install.md) is the next chapter.
- [Containers](../CONTAINERS.md), [snapshots](../SNAPSHOTS.md), [protection of data](../PROTECTION.md) and [high availability](../HA.md): how each one is made and what was tried.
