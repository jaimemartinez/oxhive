# High availability

[Español](es/62-high-availability.md)

At the end of this chapter you can have a machine start by itself on another node when its own is lost, know before the failure whether it would
work, and decide which machines should not have it. You need [several nodes](60-several-nodes.md), and a [location](22-network-drives.md) that they share.

It was tried here with three nodes in one computer: lose one, lose two, and bring them back. It was not tried with separate servers, with a network drive, or by cutting real power.

## The idea: it is a restart, not a second copy

A protected machine runs in one node, like any other. If that node is lost, another one starts the machine from its disks. For the machine it is like a power cut: what it had not
written yet is lost, and its programs start again.

So it is useful for a server that breaks at three in the morning. It does not help with a program that hangs, an update that goes wrong, or a deleted file. Those need [alerts](70-every-day.md), [snapshots](24-snapshots.md) and [backups](30-backups.md).

### Why three nodes

A node that does not answer may be off, or may be working with its network cut. From outside they look the same. If another node started its machines and it was the second case, two machines would write on the same disk, and destroy it.

What solves it is a majority. Each node that votes counts how many it can talk with.

![East is cut off: north and south are two of three and start its machines, and east ends them by itself](img/62-majority.svg)

- With **three** nodes that vote, one may be lost.
- With **five**, two may be lost.
- With **two**, none. If either is lost, the other has no majority, and the protected machines stop. That is worse than not protecting them.

The third node may be a small one. It is there to vote, and it does not need to have machines. And with two nodes, the third vote does not need to be a node.

### With two nodes: a third vote

Something that is neither of the two nodes has the deciding vote. There are two ways, and one is enough:

| | The drive that both share | A witness |
|---|---|---|
| What it is | A file in a [location](22-network-drives.md) of NFS 4 that both nodes have | `oxhive-witness`, a very small program in another computer: a Raspberry Pi, a NAS that runs containers, a rented virtual server |
| What you have to buy | Nothing: the disks of the machines are there already | Nothing, if there is some computer that is always on |
| When to choose it | Almost always | If the drive is not NFS 4, or is inside one of the two nodes |

When the two nodes stop hearing each other, only one gets that vote. It goes on, and the other one ends its protected machines, as in a cluster of three. If what has the third vote fails and the
nodes hear each other, nothing stops. **One** of the three may fail, and not two: if the drive has the vote and is off, the loss of a node stops the protected machines.

To choose it, open **Cluster** on either node, with both on. **Third vote** says what happens without one, and offers the drive with one button. For a witness, install it on the other computer as
[the document of the cluster](../MEMBERS.md#the-witness) says, ask it for a code, and paste the code in **Use a witness…**.

> **Careful.** The third vote has to fail apart from the nodes. A drive that one of them serves, or a witness in a machine of theirs, is lost with that node, and then nothing decides.

In the trials, a node with the drive in NFS lost its power and its machine ran in the other one after 92 to 114 seconds. Almost all of that is the server, which keeps the disk locked for 90. The witness can be far away: up to a quarter of a second there and back.

If you add a third node later, it takes the place of that vote by itself. If you go back to two, the vote comes back.

### What the node that is cut off does

A protected machine runs on loan. Its node renews the loan every few seconds, and if it cannot, it ends the machine **before** another one may start it.

![A node loses the network, ends its machine between seconds 17 and 20, and another may start it from second 22](img/00-node-lost.svg)

The seconds are counted from the last renewal, and not from the failure. The loan lasts 20 seconds. The node ends the machine at second 17, and at second 20 it is dead. Another node may start it from second 22, never before.

> **Careful.** This is the price: a protected machine is ended if its node loses the others, although the node itself is well. If the whole cluster loses its majority, all the protected machines stop until it comes back. The machines that are not protected go on.

### Which machines to protect

![Three questions: is a minute or two off enough, may it stop if its node is cut off, are its disks shared](img/62-protect-it.svg)

A machine that already has its own way of surviving, such as two directory servers or a database with a copy, may be better without it: put each one in a different node.

> **Careful.** For another node to start a machine with a TPM, the keys in it are kept beside its disks. Whoever can read the shared drive can then also open what the machine encrypts with its TPM, such as BitLocker. Before, those keys were only in its node.

## Step by step: three nodes that protect web

`north`, `south` and `east` are paired with each other, with the same names that they will have in the cluster. Each has the location `shared`.

### 1. Make the cluster

In `north`, open **Nodes**, then **Cluster**, and choose **How to make a cluster…**. It asks for the name and the address, and gives the commands ready to copy. The first node creates it:

```sh
runuser -u oxhive -- /usr/lib/oxhive/oxhive-cluster --data /var/lib/oxhive/cluster init --name north --address 192.0.2.11:8700 --memory-mib 61440
```

```text
Cluster created. Start it with `oxhive-cluster serve`.
```

The address has to be the one where the others reach it, and cannot be changed later. Then the service is added to `/etc/oxhive/oxhive.toml`, with `nano`:

```toml
[[modules]]
name = "cluster"
command = "oxhive-cluster"
args = ["--data", "/var/lib/oxhive/cluster", "serve"]
health_url = "http://127.0.0.1:8701/healthz"
```

And Oxhive is restarted with `systemctl restart oxhive`. The machines go on running.

### 2. Add the other two

In `north`, ask for an invitation. It is a long line, and each node needs its own:

```sh
runuser -u oxhive -- /usr/lib/oxhive/oxhive-cluster --data /var/lib/oxhive/cluster invite
```

```text
Works only once, for 10 min. Treat it like a password.
```

In `south`, join. The `-` makes it ask for the invitation, so that it does not stay in the history of the terminal:

```sh
runuser -u oxhive -- /usr/lib/oxhive/oxhive-cluster --data /var/lib/oxhive/cluster join - --name south --address 192.0.2.12:8700 --memory-mib 61440
```

```text
Node 10 admitted. Start it with `oxhive-cluster serve`: it will vote once caught up.
WARNING: 2 voters tolerate no failures. Add a third node, or choose a shared drive or a witness for the third vote.
```

Add the service in `south` as in `north` and restart Oxhive. Then the same in `east`.

**How to know that it went well.** **Cluster** says *Has quorum, 3 nodes, tolerates 1 failure*. Quorum is that majority.

![The page of the cluster: three nodes that vote, north is the leader, and it tolerates one failure](img/62-cluster.png)

### 3. Turn on high availability

On **every** node, open **Availability**, choose **How to turn it on…** and add this service in the same way:

```toml
[[modules]]
name = "ha"
command = "oxhive-ha"
args = ["serve", "--cluster-dir", "/var/lib/oxhive/cluster"]
health_url = "http://127.0.0.1:8095/healthz"
```

Nothing changes for the machines yet.

### 4. Choose the machines

In **Availability**, in the line of `web`, choose **Start it elsewhere…**. The window says whether another node could start it, and what you accept in exchange. The machine has to be running.

**Order** says which ones start first when there are several: the lower numbers. Give the lowest to what the others need, such as the database.

### 5. Look at the answer before you need it

![Availability: web would start on south and east, and db would stay off because its disk is only in north](img/62-availability.png)

This page is the important one. It says for each machine what would happen **if its node failed now**, and why. Every node is asked whether it could start each machine, all the time. Here `db` would stay off: its disk is where only `north` sees it.

> **Good to know.** Open this page on the day that you protect a machine, and after each change of its disks. The day of the failure is a bad day to learn it.

### 6. Try it, one quiet day

Take a machine that does not matter, protect it, and lose its node. There are two ways, and they try different things:

- **A failure**: take out its power cable, or hold its power button until it goes off. The others find out because it stops answering.
- **An ordered shutdown**: press the button once, or `systemctl poweroff`. The node shuts its machines down first, and then another one starts them.

This is what was seen here when every process of `south` was ended at once. Before:

```text
web: it runs on south
```

After, while another node takes it:

```text
web: it is about to start on north: assigned to north: south stopped answering
```

And with it already in `north`, the page gives the next advice:

*1 of the 3 nodes that vote does not answer: south. If one more of them failed, no machine would start elsewhere and the protected ones would stop. Bring south back*

How long it took is in the next part.

## How long it takes

![A machine is started on another node after 20 to 23 seconds if its node dies, and 9 in planned maintenance](img/62-times.svg)

From [HA.md](../HA.md#with-real-machines). Three nodes in one Linux computer, with a shared folder, in the last run of its thirteen cases. They are not averages. They count until the machine is started; its system then takes what it always takes.

In the trial for this chapter, one node lost, it was 34 seconds. That computer was overloaded, and it was done once.

With the disks in an NFS drive, count on about two minutes if a node loses its power. Its server keeps the disk locked for the node that died until 90 seconds have passed, and nobody else can open it before. It was 103 seconds in [one trial](../STORAGE.md) and 131 in another, each measured once. Without that lock, count on half a minute, and more if the nodes are very busy.

If the node was only cut off, it gives the disk back itself some time after its network returns. With a cut of 30 seconds, the machines were running in another node after 59 to 67 seconds, in eleven trials.

If the power of the whole place is cut and comes back, each machine started by itself after 7 to 21 seconds in that same trial. If one node stayed off, its machine was in another after 35 to 45.

### When you lose two of three

The trial went on: with `south` gone, `east` was also ended. In `north`, `web` was ended 17 seconds later, by its own node. A person who tries to start it gets this:

```json
{"action":"start","state":"error","message":"there is no quorum: nothing shared can be changed now"}
```

It is what has to happen: `north` cannot know that the other two are off. When both came back, `web` and `db` started again by themselves, some 35 seconds after the first of them began to start.

If the two nodes will not come back, see [Disasters](81-disasters.md).

## Take a node out of the cluster

A node counts in the majority until it is taken out, also when it is off or burnt. With three nodes and one lost for ever, the next failure stops every protected machine. So take out the one that is not coming back, and add another.

This part was not tried for the chapter. It was read in the program.

1. In **Nodes**, **Cluster**, open the menu of the node and choose **Remove from the cluster…**. It asks for your password, so do it on the page of a node of the cluster itself, and not from another one that manages it.
2. Read what it says: how many nodes vote now and afterwards, and how many failures they stand. Then what happens with the protected machines, which ones no other node could start, and in which networks between nodes it stays.
3. Confirm:
   - If the node **does not answer**, write its name and press **Remove**. Its protected machines start elsewhere when their loan has ended, and not sooner.
   - If it **answers**, do it on its own page. It is emptied first, as for [maintenance](63-maintenance.md), and the button is **Empty it and leave**. It goes on if you close the page. Until the node is out, ending its maintenance cancels it.

It is for ever: to come back, that computer joins as a new node, with an invitation.

| What stays | What to do |
|---|---|
| Its machines that are not protected | They go on running there. If it does not answer, nobody starts them elsewhere |
| Its disks, its backups and the copies of other sites | Nothing is touched |
| Its pairing with the others | **Unpair…**, in [Several nodes](60-several-nodes.md#remove-a-node) |
| Its place in the [networks between nodes](42-networks-between-nodes.md) | Take it out of them, if it is not coming back |
| Its place in the list | It takes one of the 64 until another node comes with its name or its address |

It is refused if the nodes that would be left and answer now are not a majority, and if it is the only one that votes. With three nodes and one dead, only the dead one can be taken out.

> **Careful.** A machine that was being moved, or that had just been protected, when its node died may still be running there. No other node starts it, now or after taking the node out, until somebody says in **Availability** that it no longer runs there. Go and look first: two copies would write on the same disk.

If that node was only cut off and comes back, nobody listens to it. Its page says that it was removed, by whom, and how to come in again. Its protected machines do not start there.

When most of the nodes are lost for ever nothing can be agreed, nor anybody taken out. That is another case, with another order: [Two of three do not come back](81-disasters.md#two-of-three-do-not-come-back).

## What does not start elsewhere

**Availability** says these from the first day, with the reason.

| Situation | Why | What can be done |
|---|---|---|
| It is not protected | Nobody asked for it | Step 4 |
| A disk is in the data folder of the node, or on LVM or ZFS | No other node sees it | Move it to a shared location |
| It depends on a template | The template is only in its node | A copy made with **Full copy, independent** does not depend on it |
| It has a TPM, and it was running when you asked for its protection | Its keys are still only in its node | Shut it down and start it once: from then on they are beside its disks |
| Its node runs Windows | There, machines cannot be ended in time | Linux on that node |
| No other node has room, or all are in maintenance | It would not fit | Leave memory free: with three nodes, a third |
| It is a container | Containers do not start on another node | Keep a [backup](30-backups.md) of it elsewhere, or use a machine |

And there are cases where it waits or gives up:

- A machine that you switch off stays off. It is respected.
- If the machine fails and its node is well, it starts again there, after 10 seconds, 20, 40, up to 5 minutes. After three failures, on another node.
- After five attempts it gives up until a person asks. If its nodes die each time it arrives, it may be the cause.
- A node that has just come back is given nothing for 60 seconds. If it goes and returns again and again, the wait doubles each time, up to 32 minutes, as long as there is another node that can receive machines.
- With an NFS 4 drive, the server keeps the disk of a node that died locked for about 90 seconds. It is tried again until it opens. If the node was only cut off, it is sooner. [How long it takes](#how-long-it-takes) counts it.
- If you move a protected machine just after such a cut, the move may wait until the server has recovered. **Availability** says what it waits for. The machine goes on running, protected, and the move begins by itself. After 5 minutes it is given up. **Cancel its move** ends the wait.

## What the nodes need

- **A disk that answers.** The agreement is written on the disk of each node that votes. Each write has to end in 0.4 seconds or less. From 0.25 seconds during one minute there is an alert. Somewhere between 0.4 and 1 second, machines that are well begin to be ended. Do not keep it in the same drive as heavy work.
- **Some processor left.** Do not fill it with machines to the last core.
- **A network between them that does not fail.** Best with its own cable, and not through the same switch as everything else if you can choose.
- **Never suspended.** A node with protected machines must not sleep.
- **The same version of Oxhive in all**, except during an [update](71-updates.md).

The trial for this chapter found the first one. Its disk was so busy that no node could receive machines, and Oxhive said it before any failure:

*there is a majority, but it does not save the changes in time. If a node failed now, its machines might not start elsewhere. Look at the disks of the nodes that vote*

To go on with the trial, the data of the agreement was put in memory. That was only for the trial. Never do it in a real node: if it goes off, it forgets what it had agreed. A real node needs a disk that is fast enough.

## Every function and every setting

| In the page | What it does | Who | In the API |
|---|---|---|---|
| **Start it elsewhere…** | Protects a machine that is running | Administrator | `PUT /ha/machines/{id}` |
| **Order** | From lower to higher. Two start at a time in each node | Administrator | `order` |
| **Keep it off instead…** | Removes the protection. It goes on running | Administrator | `DELETE /ha/machines/{id}` |
| **Move…** | Moves it to another node while it runs. It has no protection while it moves | Administrator | `POST /ha/machines/{id}/move` |
| **Cancel its move** | Only while it waits to begin | Administrator | `DELETE /ha/machines/{id}/move` |
| **Availability**, the lists | What would happen now, and why | Viewer | `GET /ha` |
| **Cluster** | Nodes, who votes, and who holds each machine | Viewer | `GET /cluster` |
| **Maintenance…**, in Cluster | The node receives no new machines, and those that it has stay. To empty it, use the [next chapter](63-maintenance.md) | Administrator | `PUT /cluster/nodes/{id}/maintenance` |
| **Remove from the cluster…**, in Cluster | [Takes the node out](#take-a-node-out-of-the-cluster) for ever, after saying what it would do | Administrator of everything, on the page of a node of the cluster | `GET /cluster/nodes/{id}/removal`, `DELETE /cluster/nodes/{id}`. For the node of the page, `POST /cluster/leave/plan` and `POST /cluster/leave` |

| Command of the cluster | What it does |
|---|---|
| `init --name --address --memory-mib` | Creates it, in the first node |
| `invite` | An invitation for one node. It works once, for 10 minutes. The service has to be running |
| `join - --name --address --memory-mib` | Joins with that invitation |
| `memory AMOUNT` | Changes the memory that this node gives, in MiB, or `automatic` for all that it has. Nothing is restarted |
| `remove NAME` | Takes a node out for ever. It says first what would happen, and asks for the name. One that answers and has protected machines has to be emptied before |
| `go-on-alone` | The others are lost for ever: this node goes on as the only one of its cluster. With the service stopped. See [Disasters](81-disasters.md#two-of-three-do-not-come-back) |

In the list of **Cluster**, a node is **Leader** (it writes the agreement, and any other that votes can take its place), **Voter**, or **Does not vote yet** while it catches up. The most is 64 nodes. The ones that were taken out are below, under **Removed nodes**, with the day and by whom.

Per node, the memory that you give with `--memory-mib` is what may be promised to machines. If you say nothing, it is all that the node has, also when that changes. Write less, so that the system of the node keeps 4 GiB, or a sixteenth if that is more: 61440 for a node of 64 GiB. [How to design it](82-design.md) works it out.

## What goes wrong

| What it says | What it is | What to do |
|---|---|---|
| *there is no quorum. Protected machines stop when their lease ends; the others and the hosts carry on* | This node does not reach a majority | Look at the network and at the other nodes. When they are back, it goes on by itself |
| *it receives no machines: it does not answer* | That node is off, or cut off | Bring it back |
| *it receives no machines: it does not read what the cluster writes: look at its disk* | Its disk is too slow | See what else writes there |
| *it runs on north. If that node failed, it could not start anywhere else* | Protected, but alone | Its reason is in **Availability** |
| *web was not moved: What watches over it did not answer in time, so it goes on where it was, protected as before* | Its node was too busy to lift its protection for the move. The machine did not stop | Ask again in a moment. If it happens again, see what keeps that node busy |
| *it runs on north. It is not known yet whether another node could start it if that one failed* | It has just been protected, or a node has not answered yet | Wait half a minute. If it stays, look at that node in **Availability** |
| *Error: the node is not running: start `oxhive-cluster serve` first* | `invite`, before the service runs | Add the service and restart Oxhive |
| *Error: the invite is not valid: copy all of it* | A part of it is missing | Copy the whole line |
| *High availability is not running on this node, or does not answer* | Step 3 is missing here | Do it on every node |

All of them were seen in the trial, some with other names. The commands were run with other folders, addresses and sizes, and the pages were not pressed: the same was asked through the API.

## Try it

**1.** A company has two servers and no money for a third. Should it turn on high availability?

<details><summary>Answer</summary>

Yes, if something else has the third vote: the drive that both share, or a witness in any small computer. With the two servers and nothing else, no: if either is lost, the protected machines of both stop. Then pair the two, keep good backups of each in the other, and start by hand what is lost.

</details>

**2.** `mail` is protected. An administrator unplugs the network cable of its node for a minute, and `mail` restarts in another node. "But the server was working!" What do you explain?

<details><summary>Answer</summary>

That the others could not know it. Its node ended `mail` at second 17 so that another could start it without two of them writing on one disk. Before touching the network of a node, [empty it](63-maintenance.md): the machines leave without stopping.

</details>

**3.** You have three nodes with 64 GiB each, and protected machines that add up to 170. What happens if one fails?

<details><summary>Answer</summary>

The two that remain have 128 GiB in all, less what they need for themselves. Not everything fits. They start in their order until there is no room, and the rest stays off, with the reason in the page. Have the low numbers in what matters, or protect less, or add memory.

</details>

## To know more

- [High availability and maintenance](../HA.md): the rules, why they are enough, and how it was tested.
- [Known limits](../LIMITS.md).
- The next chapter, [Maintenance](63-maintenance.md), is what to do when you know that a node is going to stop.
