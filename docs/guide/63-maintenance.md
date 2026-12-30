# Maintenance

[Español](es/63-maintenance.md)

At the end of this chapter you can switch off a node, repair it or change its drives, and bring it back, without the people who use the machines noticing it. You need
a cluster with [high availability](62-high-availability.md) turned on. Without it, you can do the same by hand, and that is told too.

It was tried here with three nodes in one computer and two machines, up to the empty node and the end of its maintenance. The node was not really switched off. The steps were asked through the API, and not by pressing the page.

## The idea: first empty, then touch

A node with nothing on it can be switched off at any hour. Maintenance empties it for you, in an order that does not lose the protection of the machines, and says when it is ready.

![Plan, empty, ready, work and end; while north empties, web goes to south and db to east, one at a time](img/63-steps.svg)

From the moment it begins, nothing new starts in that node and nothing arrives. What has not left yet goes on running and is still protected. The state is kept by all the nodes together, so it goes on if one is restarted in the middle.

## Step by step: change the memory of north

`north` has `web` and `db`. You are going to open it and add memory.

### 1. Ask for the plan

In **Availability**, choose **Empty for maintenance…** in the line of `north`. Nothing is touched yet. It says which machine goes where, and how:

```text
move web (100) to south without stopping it
move db (101) to east without stopping it
```

It may also say these three things, and they are not the same:

| It says | Meaning | What happens |
|---|---|---|
| What prevents it | A machine that cannot leave | You cannot start. Solve it and ask for the plan again |
| Risks | What would be left in danger, such as losing the majority, or a machine that has to stop to leave | You can start if you mark **I accept these risks** |
| Warnings | Which machines would have nowhere to go if **another** node failed meanwhile | You can start. Choose a quiet hour |

The first time it was tried here, it could not start. The disk of `db` was in the data folder:

*north cannot be emptied: db (101) cannot leave north: south: it cannot be moved running (Disk 0 is in the data folder of this node, which no other node sees: move it to a storage location that other nodes also have, such as a network folder) nor started there …*

Its disk was moved to the location `shared`, with the machine running, and the next plan had no obstacles. That is why you ask for the plan some days before.

### 2. Start

Choose **Start maintenance**. The machines leave one at a time. The line of `north` says how many are left and what it is doing:

```text
2 left. Now: move web (100) to south without stopping it
1 left. Now: move db (101) to east without stopping it
nothing runs on it: it can be switched off
```

With two small machines it took less than 40 seconds here. With large ones, count what [moving each one](61-moving-machines.md) takes.

### 3. Wait until it says that it is empty

![Availability with north empty: it can be switched off, and web runs on south](img/63-maintenance.png)

Only then, when it says **Empty: it can be switched off**, shut it down: in **Nodes**, the menu of `north` has **Switch off the node…**. Its power button does the same, and so does `systemctl poweroff`. Open it, add the memory, and switch it on.

> **Careful.** While `north` is off there are two nodes of three. If one more failed, the protected machines would stop. Do not empty a second node, nor begin another job, until this one is back. With two nodes and a [third vote](62-high-availability.md#with-two-nodes-a-third-vote) it is the same: the other node goes on, and stands no failure meanwhile.

### 4. End it

When the node is on, look first that it is well: its drives in **Storage**, its networks in **Networks**, its version in **Updates**. Then choose **End maintenance** in **Availability**.

**How to know that it went well.** Its line says **Working**, *it can receive machines*. The machines stay where they went. If you want them back, move them by hand: nothing returns by itself, because each move is a risk that nobody asked for.

## When a machine cannot leave

If a machine could move when you asked for the plan and now cannot, it is **not** shut down. It goes on running, the others leave, and the line says **Waiting for you**. You choose:

- Wait. It tries again by itself.
- **Shut it down…**, and then **Shut down and start elsewhere**. It is off for some seconds: 9 in the [trial of the technical page](../HA.md#with-real-machines).
- **End maintenance**, and leave it for another day.

Containers do not move. The plan names the ones that run, and asks you to accept it. They are not stopped: while one runs, the node does not say that it can be switched off. Shut them down yourself, when it is a good moment for who uses them.

## Without high availability

With two paired nodes there is no plan, but you do not have to go one by one:

1. In **Nodes**, open the menu of the node and choose **Move its machines away…**. Each machine says there whether it can go, and how much has to be copied. Take off the tick of those that are to stay.
2. Press **Move**. They go one after another, and those that run go on running. One that fails stays where it was, with the reason beside it. If you close the window, the one that is moving ends and the rest stay.
3. The page says when none is left, and which containers still run there, because containers do not move.
4. In the same menu, **Switch off the node…** says what still runs in it and what nobody would start again, and switches it off. When the node is back, bring the machines with the menu of the other one.

A machine that would lose something in the other node, such as a person who has it here, is not moved from there: you accept that in its own page, with [**Migrate…**](61-moving-machines.md).

What this does not have: nobody prevents that a machine is started there meanwhile. Tell your colleagues.

## Several nodes, one after another

To do the same in all of them, such as a new kernel: one, wait until it is back and **Working**, and then the next. Leave for the end the one where you have the page open.

A node that has just come back receives nothing during its first 60 seconds, so the plan of the next one may have fewer places. Wait a minute and ask again.

With [replicated disks](../REPLICATED.md), wait also until all of them say **Complete** in **Storage**. The plan does not look at it.

A running machine never goes to a node with an earlier QEMU. If one node was updated and the next was not, it says so: see [QEMU in several nodes](71-updates.md).

To update only Oxhive you do not have to empty anything: see [Updates](71-updates.md).

## Every function and every setting

| In the page | What it does | Who | In the API |
|---|---|---|---|
| **Empty for maintenance…** | Asks for the plan. Touches nothing | Administrator | `POST /ha/plan` |
| **Start maintenance** | Begins, with the plan that you saw. If something changed since, it is refused | Administrator | `POST /ha/maintenance`, with `plan` |
| **I accept these risks** | Needed if the plan has risks | Administrator | `accept_risk` |
| **Shut it down…** | Lets one machine that cannot move be stopped and started elsewhere | Administrator | `POST /ha/maintenance/{node}/restart`, with `machine` |
| **End maintenance** | At any moment. What is moving finishes, and what moved stays there | Administrator | `DELETE /ha/maintenance/{node}` |
| **Maintenance…**, in **Cluster** | Only that nothing new arrives. It does not empty the node | Administrator | `PUT /cluster/nodes/{id}/maintenance` |

| State of the node | Meaning |
|---|---|
| **Working** | *it can receive machines* |
| **Being emptied** | Machines are leaving |
| **Waiting for you** | One cannot leave without stopping |
| **No machines left, but … still runs here** | A container is running |
| **Empty: it can be switched off** | It is ready |
| **Ending maintenance** | It is finishing what it had begun |

The plan is asked in the node that is going to be emptied. From the page of another one, choose it above, in **Node**, if it lets itself be [managed](60-several-nodes.md) as an administrator.

## What goes wrong

| What is seen | What it is | What to do |
|---|---|---|
| *north cannot be emptied: …* | A machine has nowhere to go. Each node says why | Usually its disk: move it to a shared location |
| The same machine is tried again and again | Its move fails, and it is tried in another node, and then after 10 seconds, 20, 40, up to 5 minutes | **Tasks** has the reason. Meanwhile it runs, and is protected |
| The plan is refused when you start | Something changed since you saw it | Ask for it again and read it |
| After ending, the node still says that it is in maintenance | An order arrived late | End it again |

The first one was seen in the trial. The others were read in the technical pages.

## Try it

**1.** Ask for the plan of each of your nodes today, without starting. What do you learn?

<details><summary>Answer</summary>

Which machines tie you to a node. Each one that cannot leave is a job for before the day of the fault: a disk to move, a snapshot to delete, a container to think about.

</details>

**2.** `north` is empty and off. A colleague calls: a machine in `south` is slow, and they want to restart `south`. What do you say?

<details><summary>Answer</summary>

No. With `north` off, `south` is one of the two that make the majority. Without it, the protected machines of `east` would also stop. Look at the slow machine itself with [Find a fault](80-find-a-fault.md), and wait for `north`.

</details>

**3.** The node does not come back: the board is dead. It was empty. What is lost, and what is left to do?

<details><summary>Answer</summary>

No protected machine: they are in the other two. Lost are the backups that were only in that node, and the containers and machines that were off and lived on its own drives. And one failure more would now stop everything, so what is urgent is a third node.
[Disasters](81-disasters.md) says how to put one in its place.

</details>

## To know more

- [Maintenance](../HA.md#maintenance), in the technical page, with what happens if something fails in the middle.
- [Updates](71-updates.md), to change the version of all the nodes.
- The next chapter, [Every day](70-every-day.md).
