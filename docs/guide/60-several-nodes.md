# Several nodes

[Español](es/60-several-nodes.md)

At the end of this chapter you can join two or more nodes, see and handle all of them from one page, and decide what each one may do in the others.
You need two nodes that work ([Install it](01-install.md)) and to know the [roles of people](50-people-and-roles.md).

What is told here was tried with three nodes in one computer, asking them the same as the page asks. It was not tried with separate servers.

## The idea: three steps, and you choose where to stop

Joining nodes is not one thing. There are three, each one adds to the one before, and most places need only the first two.

![First two paired nodes, then one that manages the other, then a cluster of three that agree among themselves](img/60-three-steps.svg)

- **Paired** nodes know each other. A machine can move between them. Nothing else is shared.
- A **managed** node lets another one show it and handle it. It has to be allowed on the managed one, and it goes in one direction only.
- A **cluster** is an agreement between three or more nodes, or two with a [third vote](62-high-availability.md#with-two-nodes-a-third-vote), about which one holds each machine. It is what lets a machine start elsewhere when its node is lost. It has its own chapter, [High availability](62-high-availability.md).

Paired nodes go on being independent. Each one has its own people, its own machines with its own numbers, its own networks and its own backups. If one goes off, the
other does not notice, apart from showing it as **Not reachable**.

### How they know each other

Every node has a key of its own, and a fingerprint: a long number that belongs to that key and to no other. Pairing is telling each node the fingerprint of the other. From
then on, whoever does not have that key is cut off before it can ask for anything. An address can be copied by somebody else; a key cannot. That is why the fingerprint has to come from a page that you trust, and not from a message.

## Step by step: join north and south

Two nodes, `north` at 192.0.2.11 and `south` at 192.0.2.12. You need to be an administrator of both.

### 1. Give each one the line of the other

Open the two pages, one beside the other. In both, open **Nodes** and choose **Pair with a node…**. The dialog begins with the line of that node: its name, its address and its fingerprint. Press **Copy** beside it, and paste it in **Its line** in the other one. **Name** and **Address** are written from it.

![The window that pairs a node: the line of this one to take away, the box for the line of the other, and what it may do](img/60-pair.png)

The address of the line is the one with which you opened that page. If the nodes reach each other by another one, correct **Address**.

### 2. Choose what each one allows

**Let paired nodes reach this one** is ticked. At first a node reaches others and nobody reaches it, and this opens the TCP port 8445 for the nodes that are paired. Without it, the node sends machines and does not receive them. It is no longer asked once it is open.

**Let the other one manage this node** is not ticked. To see and manage `south` from the page of `north`, tick it in `south`. It gives `north` the role of administrator there. For less than that, leave it as it is and choose **What it may do here…** later, in the menu of `north`.

Press **Pair** in both. Nothing stops meanwhile. With one side only, the other cuts the connection.

![The page of the nodes: north and south are reachable, and east is not and was seen 13 minutes ago](img/60-nodes.png)

> **Good to know.** Oxhive does not change the firewall of the node. If it has one, let that port in from the other node. Do not open it to the Internet.

### How to know that it went well

- **Nodes** says **Reachable** beside the other one.
- Its machines are in the list at the left, under its name.
- An action in one of them, such as opening its screen, works from here.
- **Processor of the machines**, under the list of nodes, says what processor the new machines have so that they can go to any of them, and which node holds the others back.

If `south` does not let `north` manage it, it is there but refuses to show anything. This is what `north` answers then:

```json
{"error":"south does not let this node manage it"}
```

## What each person may do in the other node

Two roles count: the one of the person in the node where they signed in, and the one that this node was given in the other. The lower one wins.

![Ana is an operator in north, but south only lets north look, so ana can only look in south](img/60-lower-role.svg)

| In `north`, ana is | `south` lets `north` be | In `south`, ana can |
|---|---|---|
| Administrator | Administrator | Manage it, except what is listed below |
| Administrator | Operator | Start, stop and use its machines |
| Operator | Administrator | Start, stop and use its machines |
| Any | Viewer | Look |
| Limited to some machines | Any | Nothing: she does not see other nodes |

What she does in `south` is written there under `ana@north`. This is a real line of the activity of a node, after an administrator of `north` moved a machine of `south`:

```json
{"action":"migrate","state":"ok","message":"Now on north","user":"admin@north"}
```

These things are only done in the page of each node, never from another one:

- users, passwords, tokens and signing in with the company account;
- pairing, and deciding what a paired node may do;
- creating a repository of backups that is encrypted, because its key is shown once.

> **Careful.** Whoever controls a node can do in the others all that its role allows, and say that it was any of its people. Give the lowest role that is enough, and keep a copy of the backups where that node cannot delete it.

## Remove a node

1. Move away the machines that you want to keep, as in [Move machines](61-moving-machines.md).
2. In each node, open the menu of the other one and choose **Unpair…**. Do it on both sides.

Its machines are not touched. If the node was lost or stolen, unpair it from all the others at once: its key stops being valid there.

A node that is in a cluster has to be taken out of the agreement too. Unpairing does not do it, and taking it out does not unpair it: [Take a node out](62-high-availability.md#take-a-node-out-of-the-cluster).

## Every function and every setting

| In the page | What it does | Who | In the API |
|---|---|---|---|
| **Let other nodes reach this one…** | Opens one TCP port for paired nodes. 8445 if you do not choose another | Administrator | `PUT /nodes/listen` |
| **Choose another port…** | Changes it, while no node is paired | Administrator | `PUT /nodes/listen` |
| **Turn it off…** | Closes it. Not while a node is paired or this one is in a cluster | Administrator | `DELETE /nodes/listen` |
| **Pair with a node…** | Shows the line of this node, and takes the one of the other. Without an address it can send machines here, and not receive them | Administrator | `POST /nodes` |
| **Name and address…** | Changes them. The fingerprint is the same node | Administrator | `POST /nodes` |
| **Copy its fingerprint** | To compare it with the one that its page shows | Viewer | |
| **What it may do here…** | Nothing, look, operate or administer this node | Administrator | `PUT /nodes/{fingerprint}/manage` |
| **Unpair…** | It can no longer send, receive or manage | Administrator | `DELETE /nodes/{fingerprint}` |
| **Nodes**, the list | State, machines, processor, memory and health of each one | Viewer | `GET /fleet` |
| Anything in another node | The same routes, behind `/at/` and the fingerprint | The lower role | `/at/{node}/…` |

All except the list and the last row are done in the page of the node itself.

Limits: the state of a node is asked with 5 seconds of patience, and one that hangs delays only itself. Up to 24 requests of the browsers wait for one node at a time.

### What the states mean

| State | Meaning |
|---|---|
| **Reachable** | It answers, and what you see is of now |
| **Not reachable** | It does not answer. Its machines are shown in grey, as they were and with the time. They may well be running |
| **Only sends machines here** | It was paired without an address |
| **Does not let itself be managed from here** | Machines can move, but it was not allowed in it |
| **Another version** | It does not understand this one for managing. Moving machines may still work |

## What goes wrong

| What is seen | What it is | What to do |
|---|---|---|
| *Cannot connect to south at 192.0.2.12:8445: nothing listens at that address and port* | The node is off, Oxhive is stopped there, or step 1 was not done | Look at the node. Open its page |
| It waits, and in the end does not connect | A firewall drops the port, or the address is another | `openssl s_client -connect 192.0.2.12:8445 </dev/null` from the other node. If it writes `CONNECTED`, it got there, and the error after it is right: that port only talks to nodes. If it waits, or says *Connection refused*, it did not |
| *south does not let this node manage it* | They are paired, and that was not allowed in `south` | In `south`, **What it may do here…** |
| *Something else on this node already uses port 8445: choose another one* | Another program has it | `ss -ltnp` says which. Choose another port |
| *Unpair … first: it comes in through here* | The port is in use by a paired node | Unpair it, change the port, and pair again |
| *Two servers are called the same…* | Both have the same host name. With an NFS drive in both, a disk could be opened twice | Give one another name before connecting that drive |

The first four were seen in the trial, with other addresses. The rest was read in the program.

## Try it

**1.** You manage `south` from `north`. Now `north` goes off. What happens to the machines of `south`, and how do you handle them?

<details><summary>Answer</summary>

Nothing happens to them. Open the page of `south` and sign in there with a user of `south`. So have one, and know its password, before the day you need it.

</details>

**2.** Luis is an administrator of `north`. You want him to restart machines of `south`, and not to delete them. What do you do, and where?

<details><summary>Answer</summary>

In `south`, **What it may do here…** of `north`, **As an operator**. It counts for everybody who comes from `north`, not for Luis alone. If the others should have more, give Luis a user in `south` instead.

</details>

**3.** The page says that `east` is not reachable, and it has a machine that you need. Do you start a copy of it in `north`?

<details><summary>Answer</summary>

Not yet. Not reachable does not mean off: the machine may be running, and two of them would write different data and use the same address. First look at `east` itself, on its own screen if there is no other way. When you know that it is
off, restore the last backup and do not let the old one start again.

</details>

## To know more

- [Managing several nodes from one](../NODES.md): the channel, the limits, and what a compromised node could do.
- [Networks between paired nodes](42-networks-between-nodes.md), so that machines of different nodes are in the same one.
- The next chapter, [Move machines](61-moving-machines.md).
