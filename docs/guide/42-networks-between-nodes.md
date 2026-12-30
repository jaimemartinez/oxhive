# Networks between nodes

[Español](es/42-networks-between-nodes.md)

At the end of this chapter you will be able to join machines that are on different nodes in one network, and to move one of them from a node to another without cutting its connections. You need two nodes that are
[paired](60-several-nodes.md), and to know [the networks of a node](41-networks-of-a-node.md).

## The idea

A network between nodes is one switch that is in several nodes at once. The machines do not know it. They are all neighbours, whichever computer they run on.

![web-1 is on node-a and db-1 on node-b, on one network that goes between the nodes encrypted](img/42-one-network.svg)

What goes from one node to another is encrypted with **WireGuard**, a program for tunnels that comes with Linux. So the nodes may be joined by any network, also by one that you do not trust.

What you gain is in the last line of the drawing. In a normal move, a machine arrives at a place with another network, and its address is no longer good. Here the network is the same, so it takes the address with it.

Compare it with the other way of doing the same: a [VLAN](41-networks-of-a-node.md#3-the-cameras-on-vlan-20) that reaches all the nodes.

| | Network between nodes | A VLAN on all the nodes |
|---|---|---|
| What the switches need | Nothing | To carry the VLAN to every node |
| Where it is written | Once, on any node | In each node, and in the switches |
| Encrypted | Yes | No |
| Way out | A machine that you put there | The router of that network |
| Up to | 32 nodes | What your switches allow |

## A real case: the database goes to another node

The shop has its page, web-1, and its database, db-1, on node-a. We want db-1 to go to node-b, because node-a has to be turned off, and that nobody notices.

### 1. Open the port

The nodes talk to each other by **UDP port 14790**. If there is a firewall between them, open it in both directions. Each node has to reach every other one directly.

### 2. Make the network

1. On node-a, in **Networks**, press **New network between nodes…**.
2. In **Name** write `red`. In **Addresses**, a block that nobody uses: `10.70.0.0/24`.
3. In **At most** choose how many nodes it can ever have. We left room for `4 nodes`.
4. In **Names** choose "Machines find each other as web.red.internal". Mark node-b, and press **Create**.

![The dialog New network between nodes, empty, with node-b to mark and a note on what cannot be changed later](img/42-new-network.png)

> **Careful.** The name, the addresses and the number of nodes cannot be changed afterwards. The block is divided among the nodes: with 4, each one gives addresses out of its own quarter. That way two nodes
> that do not hear each other never give the same one. If in doubt, choose a bigger block and more nodes.

### 3. Accept it on the other node

On node-b, **Networks** now says "node-a invites this node to the network red, 10.70.0.0/24." Press **Accept**. Nobody can put a node into a network without its administrator.

In a few seconds, **Connections** says **Connected** on both sides. That is measured inside the encrypted channel, so it is true for the traffic of the machines too.

With the machines connected and the rule of step 5, the page of node-a ends like this. "1 of 1 node connected" is right, although the network has two nodes: each node counts the others, and not itself.

![The network red with 1 of 1 node connected, its connection to node-b, its rule from web to db and its two groups](img/42-networks.png)

### 4. Connect the machines

In the settings of each machine, give it a card with **Connection** "Network" and **Name** `red`. Inside web-1 we then saw:

```sh
ip -br address show enp1s0
```

```text
enp1s0           UP             10.70.0.1/24 metric 100 fe80::546f:99ff:fee3:7f61/64
```

The **MTU** of this network is 1350 and not 1500, because the encryption takes some room in each packet. The machines learn it by themselves. One with a card that is [not VirtIO](10-machines.md#network-cards) learns it only if it asks for its address by DHCP. With a fixed address, write 1350 in its system.

### 5. The rule

As in every network of Oxhive, nobody can call until a rule says so. These networks have their own groups and rules, which are on all their nodes.

1. In the menu of `red`, choose **New group…**. Call it `web`, and mark the card of web-1. Make another one, `db`, with db-1.
2. Choose **New rule…**. **Who** is `web`, **May reach** is `db`, and **On** is `tcp/5432`.

From web-1, by its name:

```sh
nc -w 4 db-1.red.internal 5432
```

```text
12 orders
```

### 6. Move it

A machine can only go to a node that has all its networks. Ours still had a card on `inside`, which is only of node-a, and before moving it Oxhive said:

```text
On node-b: This node has no network inside: create it here first, or accept it if it is between nodes
```

We took that card out. Then, in the page of db-1, we [moved it](61-moving-machines.md) to node-b while it was running. In web-1 there was a program that sent a letter to db-1 ten times a second on one connection that was always the same, and wrote down the
longest wait:

```text
Now on node-b. The machine was stopped for 301 ms
1798213325 longest wait 1.26
```

The connection was not cut. The worst letter took 1.26 seconds to come back, in a small laboratory where the two nodes were in one computer. The address was still `10.70.0.2`, and the rule went on counting.

## When the nodes do not hear each other

There is no node in charge. Each one has the whole network written down, and works alone. We cut the cable between the two for some 50 seconds, and saw this:

- In less than a minute, the other node was **Not connected**.
- The machines of one same node went on as always among themselves.
- The connection between web-1 and db-1 waited 53 seconds, and went on when the cable came back. It was not cut. A program that waits less than that would have given up.

### Two versions

There is one case that you have to decide. If somebody changes the network on each side while they do not hear each other, there are two networks with the same name.

![Each node goes on from version 3 to a different version 4, and a person chooses one](img/42-two-versions.svg)

We did it: on node-a we added a rule for `ping`, and on node-b one for SSH. When the cable was back, the page said on both:

```text
red was changed here and on node-b without them hearing each other. Each node goes on with its own version.
```

Press **Choose one**. You see the differences between the two, and choose in **Keep**. What is only in one of them is in bold. The one that you choose goes to all the nodes, and what was only in the other is lost. If you want both things, write down what is missing before, and add it again.

![The two versions of red one under the other, each with the rule that the other lacks in bold, and the choice in Keep](img/42-versions.png)

Oxhive does not join them by itself on purpose. Half of the rules of one and half of the other would be a firewall that nobody has thought of.

To avoid it: if a node is missing, wait to make changes.

## The way out

This network does not go out to the Internet by itself. If its machines need it, one of them is the router.

![db-1 goes out through the machine router, which is on another node](img/42-way-out.svg)

1. Make a machine with two cards. One is on a network that goes out, such as `office`. The other is on `red`.
2. In that second card, write the address of the router in **Fixed addresses**, for example `10.70.0.60`, and turn off **Spoofing protection**. A router sends packets of others, and the protection would stop them.
3. Inside the machine, write that same address in the card, and turn it into a router. Any router system does. In a common Linux these are the three things:

   ```sh
   sudo sysctl -w net.ipv4.ip_forward=1
   sudo nft add table ip way
   sudo nft 'add chain ip way out { type nat hook postrouting priority 100; }'
   sudo nft add rule ip way out ip saddr 10.70.0.0/24 ip daddr != 10.70.0.0/24 masquerade
   ```

   They last until it is turned off. The system has its files to keep them.
4. In the menu of `red`, **Edit…**, write that address in **Router**. The machines learn it the next time that they ask for their address.
5. **Write a rule.** Put the router in a group, and let the addresses of the network, `10.70.0.0/24`, reach that group on what may go out.

The last step is the one that is forgotten. What goes to the Internet enters the router first, and nobody enters a machine without a rule. Without it, from db-1:

```text
curl: (28) Connection timed out after 5004 milliseconds
```

With it, the same page of a computer of the office arrived. That rule also lets the machines call the router itself, so close inside it what they should not use.

If its node dies, the rest go on talking, and nobody goes out until the router runs again. It is a good machine for [high availability](62-high-availability.md).

The last address of the block cannot be the router. It is the one from which each node gives the addresses, and Oxhive says so: "The router needs an address of 10.71.0.0/24, and not the last one, 10.71.0.254, which is for giving the others".

Many machines do not need it. Give them a second card in a network of their node that goes out, but remember that such a card has to exist on every node where the machine may go.

## Every setting

| Setting | What it is for | Keep in mind |
|---|---|---|
| **Name** | How you call it, and part of the names | Up to 11 letters, digits or hyphens. For ever |
| **Addresses** | The block | For ever. It cannot overlap with another network |
| **At most** | 4, 8, 16 or 32 nodes | For ever. More nodes, fewer addresses for each one |
| **Router** | The machine that is the way out | Optional |
| **DNS servers** | Whom to ask for the names of the outside | Each node asks by itself, so they cannot be machines of this network |
| **Names** | `machine.network.internal` | All the nodes need a version that knows about it. The same on every node |
| **IPv6** | `auto`, a `/64`, or nothing | The same. See [IPv6](44-ipv6.md) |
| The nodes | Who is in it | Only paired ones. Each one accepts |

**Leave…** takes this node out of the network. It does not let you while a machine uses it. If another node takes yours out, its machines go on among themselves, and the page says so.

| State | What it means |
|---|---|
| **2 of 2 nodes connected** | All well. The number does not count this node |
| **Only this node** | Nobody else is in it |
| **Two versions** | You have to choose one |
| **Needs attention** | The reason is above the list |
| **This node was taken out** | Take its machines to another network, and leave it |

| Connection | What it means |
|---|---|
| **Connected**, **Not connected** | Whether they hear each other now, and **Since** when |
| **Connecting** | It has not been measured yet |
| **Has not accepted it yet** | Somebody has to press **Accept** there |
| **Not reachable, or has not accepted it** | That node does not answer this one |
| **Not paired with this node** | [Pair them](60-several-nodes.md). All the nodes of a network have to be paired with each other |

### From a program

| Route | What it does |
|---|---|
| `GET /networks/shared` | The networks, their rules, and who is connected |
| `POST /networks/shared` | Makes one |
| `PUT /networks/shared/{id}` | Changes it, with the `revision` that you read. The rules and the groups are here too |
| `POST /networks/shared/{id}/accept` | Accepts the invitation |
| `POST /networks/shared/{id}/resolve` | Chooses between two versions |
| `DELETE /networks/shared/{id}` | Leaves it |

To see them takes a viewer of the whole node, and to change them an administrator of all.

## What goes wrong

| Message | What it means | What to do |
|---|---|---|
| node-b cannot be heard. Machines of this node go on among themselves. Check that UDP port 14790 is open between the nodes. | Nothing arrives from it | Is it on? Is the port open in both directions? |
| Large packets do not reach node-b: the network in between has an MTU smaller than usual, and some connections may hang. | The cable between the nodes carries less than 1500 | Correct the MTU of that way. Until then a web page may open and a large file stop halfway |
| There are two versions of this network: choose one before changing it | See above | **Choose one** |
| Somebody changed the network in the meantime. Look at it again before going on. | Another person was faster | Open it again, and repeat your change |
| On node-b: This node has no network inside: create it here first, or accept it if it is between nodes | The machine has a card that would have nowhere to go | Take the card out, or make the network there |
| Every node has to understand names before it is used, and node-b has not said that it does… | A node has an older Oxhive, or has not been heard yet | Update it, or wait. The words were taken from the program: our nodes were equal |
| red has a rule and it does not arrive | The rules of a network between nodes are not those of **Firewall** | **Why does this not arrive?** sees both, and also whether the nodes hear each other |

If `oxhive-net` stops on a node, traffic goes on. No address is given meanwhile, and the page does not know who is connected.

## Try it

**1.** You have three nodes and will never have more than six. How many do you choose in **At most**, with the block `10.70.0.0/24`?

<details><summary>Answer</summary>

8. Each part has 32 addresses, so each node can give some 30. If you will have more machines than that on one node, take a bigger block, for example `10.70.0.0/22`. It cannot be changed later.

</details>

**2.** node-b was off for a weekend. Meanwhile you wrote three rules on node-a. What do you have to do when it comes back?

<details><summary>Answer</summary>

Nothing. The version of node-a comes from the one that node-b has, so node-b takes it. There are two versions only if both were changed.

</details>

**3.** A machine with one card on `red` and another on `office` has to be able to move to node-b. What is missing?

<details><summary>Answer</summary>

A network called `office` on node-b too, on a cable that reaches the same office. If it is another network with the same name, the machine will arrive with an address that is no good there.

</details>

## To know more

- [Move a machine](61-moving-machines.md), with all that can stop it.
- [How these networks are made](../NETWORKS.md): the path of a packet, who may say what, and the limits.
