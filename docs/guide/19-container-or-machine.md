# A container or a machine

[Español](es/19-container-or-machine.md)

At the end of this chapter you will be able to choose between a container and a machine for each thing that you want to run, and to say why. You need
to know what each one is: [The ideas](00-ideas.md), and better if you have made one of each: [The first machine](02-first-machine.md) and
[Containers](18-containers.md).

## The difference that decides

A machine brings its own **kernel**, the part of the system that speaks with the hardware and keeps programs apart. A container has none: its programs ask
the kernel of the node.

![A machine has a kernel of its own and a virtual computer before the node. A container asks the kernel of the node through a list of calls](img/19-what-is-in-the-way.svg)

Almost everything else follows from there:

- A container has no second system to start, nor to keep in memory. It starts sooner and takes less.
- It can only run programs for Linux, and only with the kernel that the node has.
- Whoever finds a fault in the kernel and is inside a container is one step from the node. From a machine, they first have to break its kernel, or the
  virtual computer, and then the node.
- A running machine can be taken to another node, because all that it is goes in its memory and its disk. Part of what a container is lives in the
  kernel of its node.

## Four questions

![Four questions lead to a machine when it needs its own kernel, is not trusted or must go to another node, and otherwise to a container](img/19-decide.svg)

Ask them in this order, and stop at the first yes.

1. **Does it need Windows, or its own kernel?** Windows, BSD, a VPN that loads a module, or a program that makes containers itself: a
   machine.
2. **Is it from somebody you do not trust?** A program that you did not choose, a customer with the password of its administrator, students who practise:
   a machine. A container keeps apart what is yours. It is not made to resist somebody who attacks from inside.
3. **Must it go to another node when this one fails?** Containers do not move between nodes, and high availability does not look after them. If nobody can wait until a backup
   is restored, a machine.
4. **Is it a program with an image, or a small Linux?** A container.

If you still doubt, a machine. It can do all that a container does, and costs some memory more.

## Side by side

| | Container | Machine |
|---|---|---|
| Systems | Linux programs, Debian, Alpine and others alike | Any |
| Begins with | An image, downloaded | An installer, or a [template](11-templates-and-cloud-init.md) |
| Memory | What its programs use, up to its limit | What its programs and its own system use |
| Change processor and memory while it runs | Yes | Yes, with [limits](12-change-while-running.md) |
| Screen | No. Terminal and output | Screen, keyboard and terminal |
| Folders of the node | No. Volumes | [Yes](17-folders-of-the-node.md) |
| Networks and firewall | NAT with published ports, and the networks with their rules | The same |
| Snapshot | Its disk, without the volumes, and it returns stopped | [Its disks](24-snapshots.md) |
| Backups | The same repository and the same automatic ones. Not its secrets | The same repository, with rules of its own if you want |
| Automatic tests of backups, signs of an attack | No | [Yes](34-after-an-attack.md) |
| Move to another node | No | [Yes, while it runs](61-moving-machines.md) |
| High availability | No | [Yes](62-high-availability.md) |
| [Projects](51-projects.md) | It counts in them. An administrator makes it | Its people can make them |

## Five cases

**A web and its database, for a small office.** Two containers, as in [the last chapter](18-containers.md). Their authors publish images, they are Linux, and if the node
breaks, the office can wait for a backup to be restored. If it could not wait, the answer would change.

**The accounts program, which only runs on Windows.** A machine. The first question already says so.

**The database that the whole company needs.** A machine. The question is not whether it fits in a container, because it does. It is what happens on the night when the node fails:
with [high availability](62-high-availability.md) a machine starts elsewhere without you.

**Something from the internet that you want to try.** A machine, on a network from which it reaches nothing of yours. Take a snapshot before, and delete it all after.

**Ten small services: names, a calendar, notes.** Containers. Ten machines would keep ten systems in memory, and you would have to update all ten.

### Both at once

They can be on the same network, and a rule can speak of both. A usual design has the web in a container and the database in a machine that moves to another node if its own fails. The web
is made again from its image in minutes. The data is what cannot be made again.

> **Careful.** For this to serve in a failure, the network has to reach both nodes ([Networks between nodes](42-networks-between-nodes.md)), and
> somebody has to make the container again on the other node.

### Containers inside a machine

If you already use Docker or Kubernetes, put them in a Linux machine, and not on the node: Docker changes the firewall of the node, and that cuts the way out of the
containers of Oxhive. Inside a machine they do what they always do, and the machine moves and is copied as any other. In exchange, Oxhive sees one machine and not what is in
it: the use, the alerts and the rules are of the machine.

## If you chose wrong

There is no button that turns one into the other. The data is what is taken across:

1. Make the other one, beside the first.
2. Take the data out with the program's own order, such as the dump of a database. Do not copy the files of a database that is running.
3. Put it into the new one, and try it with the old one still there.
4. Change who reaches it: the rule, the published port or the name.
5. Shut down the old one, leave it some days, and delete it.

## What goes wrong

| What happens | Why | What to do |
|---|---|---|
| A program in a container says `Operation not permitted` | It asks the kernel for something that is not on the list, such as mounting a disk or loading a module | Use a machine. The list is not opened for one container |
| It wants a device of the node, such as a graphics card, and none appears | Containers do not receive the devices of the node | Put that program in a machine, and [give it the device](26-devices.md) |
| The dialog that empties a node names containers that stay | They do not move | Shut them down before turning off the node: [Maintenance](63-maintenance.md) |
| The node failed, its machines started on another, and the containers did not | High availability does not look after them | Restore their backups on another node: [Restore](31-restore.md) |
| `free` inside a container shows much more memory than it has | It shows that of the node | Look at **Use** on its page |

## Try it

**1.** A school wants to give each student a Linux where they are administrators. Container or machine?

<details>
<summary>Answer</summary>

A machine. A system container would give each one a Linux, and take less. But the second question comes first: the administrators inside are people that you did not choose, and
they are there to try things. Ten equal machines come from [a template](11-templates-and-cloud-init.md).

</details>

**2.** An application is published as an image, and the shop closes if it stops for an hour. There are three nodes. What do you do?

<details>
<summary>Answer</summary>

The third question says a machine: a Linux machine with high availability, and the image running inside it, with Docker for example. You keep the image, and the machine is what starts on
another node.

</details>

**3.** Take three things that you run today, and ask the four questions of each. Which one was not where the questions would put it?

<details>
<summary>Answer</summary>

It is yours. If you find one, look at which question decides. The first two are about what can be done and what is safe, and are worth a change. If the fourth is the only one, the change saves memory, and
there is no hurry.

</details>

## To know more

- [Containers](../CONTAINERS.md): what keeps them apart from the node, and their known limits.
- [High availability](../HA.md) and [known limits](../LIMITS.md).
- Next chapter: [The ideas of storage](20-storage-ideas.md).
