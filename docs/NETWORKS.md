# Networks between nodes

One network, defined once, on several paired nodes. A machine on it keeps its address and its
connections when it is moved to another node while running. The definition is in
`crates/oxhive-vm/src/shared.rs`, what the nodes tell each other in `src/manager/shared.rs`, and the
part that touches the kernel in `crates/oxhive-net` (`wg.rs`, `links.rs`, `giver.rs`, `service.rs`).

The networks of a single node, with or without a VLAN, are still those of
[`oxhive-net`](../crates/oxhive-net/README.md).

Its cards, and groups of them, are [at the end](#cards-of-the-node).

## Using it

1. Pair the nodes, each one with the address of the others, and open UDP port 14790 between them.
2. On one of them: *Networks*, *New network between nodes*. Choose the range, and the nodes.
3. On each of the others, accept the invitation. Until then nothing reaches it, and it is not told
   which machines there are.
4. Choose the network for the cards of the machines, on any node.

The page says of each node whether it is connected and since when. That is measured inside the
encrypted channel, and in both directions.

[The map of the networks](NETWORK-MAP.md) shows them with the cards of each node and the machines, and what is left without network if something falls.

## The path of a packet

| Layer | What for |
|---|---|
| WireGuard, one interface per node (`oxw-nodes`) | Encrypts and authenticates. A node only has the keys of those that share an accepted network with it |
| Geneve, one tunnel per network and node | Says which network a frame is of. It only exists inside WireGuard |
| A bridge per network | Joins the tunnels and the machines of this node |

**Keys.** `oxhive-net` makes the private key, keeps it in its folder (`nodes.key`, only for root) and
gives it to the kernel. `oxhive-vm` only ever gets the public one. Public keys are exchanged through
the channel of the paired nodes, TLS 1.3 with both certificates known beforehand, so no key is believed
because of the place that it comes from.

**No loops.** Each node has a direct tunnel to every other one, and tunnels are isolated ports of the
bridge: what comes in through one never goes out through another. There is no spanning tree because
there is nothing for it to cut.

**No floods.** The filter knows which cards are on each node, and frames for any other are not sent.
Broadcasts have a limit for each card and for each node.

**MTU.** Everything that is added takes up to 150 bytes. The network has an MTU of 1350, which fits in
a cable of 1500, and machines learn it from the card (`host_mtu`) and by DHCP. A large packet is also
tried between the nodes: if the small ones arrive and the large ones do not, the page says so, instead
of leaving some connections hanging for no visible reason.

## The card that a machine sees

Each card has a model, `"model"` in its settings. VirtIO is the usual one, and nothing is written for it. The others are for systems that have no driver for
VirtIO, and are the four that Proxmox VE has with the same names, so that a machine that comes from there or from VMware keeps the one that it had.

| Model | What it looks like | For | What is known of its safety |
|---|---|---|---|
| **VirtIO** | Made for virtual machines | Linux from 2.6.25, BSD, illumos. Windows, with its driver | It has had faults too. It is the simplest of these, the one that most people use and look at, and QEMU treats it as safe against the machine |
| **`e1000e`** | Intel 82574L, of 2008 | Windows 8, Server 2012 and newer, until they have the drivers. It is what [VMware gives them](https://knowledge.broadcom.com/external/article/321259) | 6 faults with a number in the [list of Debian](https://security-tracker.debian.org/tracker/source-package/qemu). QEMU treats it as [safe against the machine](https://www.qemu.org/docs/master/system/security.html) |
| **`e1000`** | Intel 82540EM, of 2002 | Windows Vista and 7, Server 2003 to 2008 R2, an old Linux | The same count, and one without a correction, [CVE-2026-144214](https://security-tracker.debian.org/tracker/CVE-2026-144214): see below |
| **`rtl8139`** | Realtek 8139C+, 100 Mbit/s | Windows 2000 and XP, DOS, and what knows no Intel card | The same fault as `e1000`, [CVE-2026-128868](https://security-tracker.debian.org/tracker/CVE-2026-128868) |
| **`vmxnet3`** | That of VMware | A machine that comes from VMware and has its driver | QEMU does not count it among the devices that are safe against the machine, and few people look at it. The page says so where it is chosen |

A card is code that a machine can speak to, and it runs in the program that holds it. **None of these is better than VirtIO** for safety, so a system that knows VirtIO is never
offered another one, and a machine that no longer needs its card is offered to change. If a machine breaks out of its QEMU, [confinement](CONFINEMENT.md) is what is left, as with any device.
Others that QEMU has (`pcnet`, `ne2000`, `tulip`, `eepro100`, `igb`) are not offered: nothing that we know of needs them once these are there.

The two faults without a correction need the card to be in a port from which it can be taken out while the machine runs. Here a card that is not VirtIO is never in one:
it sits on the main PCI bus, and is only added, changed or taken out **with the machine off**. That is what we read in their description, and nobody tried to use them against Oxhive.

What is different with all four:

- Their rules, limits and published ports change while the machine runs, as with VirtIO. The card itself does not.
- They are not told the MTU of their network (`host_mtu` is of VirtIO). In a network between nodes a system that asks by DHCP learns it there, if it
  listens to it: the network of systemd only does with `UseMTU=yes`, which netplan writes. One with a fixed address has to be given 1350 by hand.
- The limits of speed and of connections, the firewall and the addresses are the same: they are in the node, on the other side of the card.
- They are slower, and use more of the processor. Between two nodes with QEMU 10, each a virtual machine itself, which costs these cards much more than a server
  would: VirtIO gave from 730 to 820 Mbit/s, `vmxnet3` 140, `e1000e` 100 to 110, `e1000` 6 to 48 and `rtl8139` 4 to 50. On an older computer all four gave 2 and
  VirtIO 47 to 127. Nobody measured them on a real server yet. A limit of 8 Mbit/s held each of them.
- The driver of FreeDOS for the `e1000` does not work: it speaks to the card by its I/O ports, and [that of QEMU does not listen there](https://gitlab.com/qemu-project/qemu/-/blob/v10.0.0/hw/net/e1000.c). The one for the `rtl8139` is in the same disc.
- Machines with an ARM processor do not have them.
- They go with the machine in a move, a backup, a clone, a template and a snapshot. **A node with an earlier version** does not know them, and refuses the machine with that reason
  instead of giving it another card.
- To the system, another model is another card: it may have another name inside, and in Windows a fixed address has to be written again. The address of the card (MAC) stays.

`packaging/trial/networks.py` looked at each of the four between two nodes with Debian 13 and QEMU 10, with a Linux inside: its driver, its rules, a snapshot with memory and going back
to it, three moves while it runs, and a restart. An older node refused the machine and left it as it was. Windows 10, 11 and Server 2022 brought a driver for `e1000e`, `e1000` and
`rtl8139`. Windows 11 and Server 2022 also had one for `vmxnet3`, and Windows 10 did not.

A card that another platform had and we do not (SR-IOV, Hyper-V, PCnet) comes as the nearest of these. [SYSTEMS.md](SYSTEMS.md) says which one each system gets.

### The address of a card

Oxhive gives each card a random hardware address (MAC), `56:6f:…`, when it is made, copied or taken out of NAT. Behind NAT, where nobody else sees it, it comes from the number of the machine (`52:54:00:…`), unless another
machine of the node has it already. Versions before this one also took it from the number on bridges and on the networks of a node, and each node numbers its machines by itself: two of them on the same physical network had the
same address. **Cards that exist keep theirs**, because a system, a DHCP server or a license may know them by it. The page warns of two machines of paired nodes that run on a bridge with the same one. It does not
compare the cards of named networks that go out by an interface of the node, nor nodes that are not paired. To cure it, switch one of the machines off and write another address in its card.

An administrator of the whole node may ask for another with `hardware_address` in the card (`manager/card_address.rs`), as with fixed addresses. Empty, it goes back to the one of Oxhive. It is refused when it is

- of a group of computers, of nobody, or of those that the network module gives to its own routers (`02:6f:78` to `02:6f:7b`);
- of another machine or container of the node, also if it waits for a start or is arriving, or of an interface of the node itself. If some machine cannot be read, nobody knows, and it is refused too;
- of a card of another node in a network between nodes, or in a group of one: the groups go by it, and whoever took it would be let through as the others. Neither does a card with a chosen address enter a network whose groups have it.

It only changes with the machine off. The filters go by the address that the card has, so nothing else changes in them. A clone gets another; a move, a backup and a template keep it. Older nodes read it: they know it from the machines that were
brought with theirs. What is outside Oxhive is not looked at.

## Isolation

The protections of the other networks apply here twice: where the frame leaves and where it arrives.
Each node knows from the others which cards and addresses each one has, and only takes from a node
what that node has. So a machine cannot use the address of another, nor answer DHCP, not even if its
own node were not filtering.

The switch of a network learns where a card is only from what its rules have looked at (`no_linklocal_learn`), so nothing that a
machine sends moves the place of another. A switch that an earlier version made is put right when `oxhive-net` starts.

A card has one holder. A node cannot take the traffic of a machine by saying that it has it: the one
that had it keeps it until it lets go of it, says that it is moving it there, or has not been heard for
35 seconds. The last case lets a machine be started elsewhere when its node dies. A machine with [high
availability](HA.md#the-copy-of-the-configuration) that starts on another node does not wait for it.

Paired nodes trust each other with these networks, but no more than with these networks: a node that
is taken over can speak as its own machines, and not as those of others.

## One definition, and nobody in charge

Every node has the whole definition and works alone. Its last known state is on disk, so a node that
starts without seeing the others goes on as it was.

Each change makes a new version, which carries the fingerprints of those before it. With that a node
that was away knows that the new one comes from its own, and takes it. If two nodes were changed without
hearing each other, neither version comes from the other: each node goes on with its own, the page shows
both, and a person chooses. Nothing is merged silently, because half of a firewall and half of another
is a firewall that nobody wrote.

Range, name, MTU and number of parts never change. A node that is behind by more than 256 versions is
taken as a conflict.

A node only leaves by itself or by being taken out of the list by another one. In the second case its
machines go on among themselves and the page says so.

**Nodes with different versions of Oxhive.** A node may say of a network something that an older one does not
understand. The older one goes on with the definition that it had, follows the cards of the other if it can,
and otherwise keeps the last ones it knew: to forget them could start a machine twice. It says so in the
page, and does not let anybody change that network until it is updated. Versions from before this one do not
do it: they stop hearing the whole node. So each node says in its greeting what it understands, and nothing new may
be turned on in a network until all of its nodes do.

## Addresses

There is no single DHCP server: it would be one more thing to fail, and with the nodes separated there
would be two. The range is divided into parts, one for each node there has ever been, and a node only
gives new addresses from its own part. Two nodes that do not hear each other cannot give the same one.

The address is of the card, not of the lease. Each node answers its own machines, always with the same
answer, and a machine that moves takes its address with it. One that is released is not given again
until all the nodes have been heard, none has it, and a minute has gone by.

An address chosen by hand has to be of the part of its node, or the one of the router.

Two machines or containers may have the same address written, to take turns: only one of them runs. The
second one does not start, and while one runs its address cannot be written in another one of the same
node. An address that the network gave by itself, or that is on another node, is only looked at when the
machine starts. A container says to its networks which card has its address three times in its first seconds, so whoever talked to the one that
had it before, as with one that was restored, finds the new one at once.

With **names**, a machine called `web` on the network `red` is `web.red.internal` on every node. The node of
each machine answers, with what the others say of theirs, so names also go on working when the nodes are
separated. The rules are [those of the networks of a node](../crates/oxhive-net/README.md#addresses-and-names):
two machines with the same name have none, wherever they are, and each node asks by itself the DNS servers
of the network, which therefore cannot be machines of it. They can only be turned on when every node has
said that it understands them, and a node that has not cannot join afterwards.

## What may leave

The [rules for what leaves a machine](../crates/oxhive-net/README.md#what-may-leave) are the same as in the networks of one
node, with the groups of this network. Both nodes look at them: the one where the machine is, and the one where the packet
arrives, which does not trust the other.

**Every node has to know them.** Each one says in its greeting what it understands, and the first rule cannot be written
until all have said so. The page says which one is missing.

If a node goes back later to a version from before them, it opens its networks as always and does not apply them. Its machines
begin whatever they want there. The others see it: the network shows which node it is, and two versions of the
definition, one with the rules and one without them. They go on applying the rules to what comes from that node, so
between machines of the network nothing gets through that they do not allow. What goes out by a router of that same node does.

## The groups and the machines that are gone

A group of a network between nodes has cards, because the number of a machine is only of its node. The card of a
deleted machine leaves its groups by itself, and the audit log says it. So does that of a machine that moved to a node
that is not in the network. For that, every node of the network has to be heard and to be sure of which machines it has, for a
minute: the card of a machine that is off, or whose node is, keeps its place. While a node is missing, or has a version that
does not say it, the card stays in the group.

It lets nobody in meanwhile. A machine that is made, copied or imported on such a network has cards of its own, which
nobody has had, whatever its number.

## The way out

The network has no way out by itself. If one is needed, a machine is the router: a card on this network
with the address of the router and without spoofing protection, and another one on a network that goes
out. Any router system works.

**If the node of the router dies, the machines of the others go on talking to each other, and lose
internet access until the router runs on another node.** It can be moved while running like any other,
with nothing to change in the rest. With high availability on that machine it is started elsewhere by
itself, with the same card and address.

NAT on each node was discarded. The same machine would go out with another address after a move, which
cuts its connections, and that is what this network is for avoiding.

## Moving a machine

The target checks beforehand that it is on the same network, and the source that both hear each other.
As the machine starts on the target, QEMU announces its card, and the target tells the other nodes at
once, without waiting for the next round. Until they know, both nodes are taken as good for that card.

The filter of the target has not seen the connections of the machine begin. As soon as the machine says
something, its answers are known again. But one that is waiting for an answer has nothing to say: it is the
other end that insists. So, from when it arrives until two minutes after, TCP packets of connections that had
already begun are let in, from the machines of the network. One that begins still needs its rule.

After that, a connection in which nobody spoke for those two minutes, and in which the other end speaks first,
may not receive until the machine says something. The same goes for UDP, which does not tell a packet that
answers from one that begins.

## If something fails

- Another node, or the link: the local machines do not notice.
- `oxhive-vm`: traffic goes on. Nobody learns of new machines meanwhile. When it starts again it says nothing to the other nodes until
  `oxhive-net` has its cards, or for 20 seconds: they go on with the last that they knew.
- `oxhive-net`: traffic goes on, and the rules stay as they were, in the kernel. Meanwhile they cannot be changed, no address is
  given and the page does not know who is connected. The address of a machine is given for 24 hours, so after a day without
  the module those that ask for it lose it. systemd starts it again by itself, for as long as it takes.
- A network that this node cannot make: it is refused, and everything stays as it was. `oxhive-net` also checks afterwards that the
  interfaces that the node needs are still there, and undoes the change if not.

## Limits

- Linux only. The kernel needs `wireguard` and `geneve`, which come with the usual distributions.
- IPv6 only with the address that each card is given, by DHCPv6, and with no way out. [Why](NETWORKS-IPV6.md).
- Every node needs a direct path to the others: there is no relay. A node behind NAT only
  works if it reaches the others by itself, and two behind different ones never do.
- Up to 32 nodes per network, chosen when it is created.

# Cards of the node

*Networks*, *Physical cards*: what each one is, its speed, whether it has a link, its errors, what uses
it and which program keeps it. Two or more can be a **group** (a bond): networks use it like one card,
and go on if a cable, a card or a switch fails.

| They work | Needs of the switch | In Linux |
|---|---|---|
| One, and the others wait | Nothing. They may be on two different switches | `active-backup` |
| All at once | Those ports as one LACP group | `802.3ad` |

The other five modes of Linux are not offered: they need a switch set in a way that nothing checks, or
confuse it when there are machines with cards of their own behind.

## What others get wrong

- The change is written in a file and applied by restarting the network. If it was wrong, somebody has to
  go to the machine. Here every change is made with a journal on disk before it, is read again from the
  kernel, and **undoes itself** unless the page confirms it within a minute, which it only can if the
  node is still reached. Another process counts the time, so it also happens if `oxhive-net` dies.
- After a power cut in the middle, half of a change is left. Here nothing of it outlives the node: it
  starts with the last one that was confirmed. The time is that of the kernel, not of the clock, which
  may be wrong when a node starts.
- A group with one cable less looks fine, until the second one fails. Here the card says it, and so does
  a group whose switch does not answer to LACP.
- Errors are counted since the node started, so nobody knows whether they are of today. Here they are a
  problem if there were any within the last hour.
- One missing card keeps the whole network from being made at startup. Here the group works with those
  that are left, a network whose only card is missing waits, and the others are made.

## Beside other programs

`oxhive-net` writes no file of netplan, `systemd-networkd`, NetworkManager or ifupdown, and does not
take from them what they keep:

- It reads from their own state which cards they keep, and the page says so.
- A card that is kept by one of them, that has an address of the node or that supports whatever has it
  **cannot be in a group**. The first would put it back sooner or later; the others would cut the node off.
- A VLAN for a network does not change the card below, so any card will do for that.
- A card that nobody keeps and is turned off is turned on when a network needs it. The preview says it.
  The node takes no IPv6 address on it nor on a group, so nobody on that cable can reach it, or offer it a
  way out.

**Its rules stay when another program empties the firewall of the node**, which is what restarting the service `nftables`
or `nft flush ruleset` do.

| The node has | What happens |
|---|---|
| Linux 6.9 and nftables 1.1, as Debian 13 | The filter of the networks belongs to `oxhive-net`. The kernel passes over it when the rest is emptied, and lets no other program change it |
| Anything older, as Ubuntu 24.04 | The kernel says at once that it was deleted, and it is loaded again. Until then, some hundredths of a second, there is no filter |

In both, the filter does not depend on the service: it stays when the service ends, is killed or is updated, and is
changed in one step, so there is no moment without it and no connection is cut. A service that ends well leaves it as every
version writes it. If this version is killed and an earlier one is installed over it without starting this one again, the
earlier one cannot change the filter: `nft delete table bridge oxhive_net; nft delete table inet oxhive_net` lets it. The tables of
the remote access, of the services and of the containers behind NAT are always put back in the second way.

### How many connections each card may have

Linux keeps every connection that crosses the node in one table, and when it is full nobody opens a new one. So each card has a
limit of its own, and one machine alone never fills it.

- **The usual limit is an eighth of what the node can follow**: 32768 for each card in a node with more than 4 GiB of memory, where Linux
  follows 262144, and 8192 in a smaller one. After as many at once as the limit, a thirtieth of it may begin each second with TCP: 1092 and 273.
  A server that takes more new ones than that, without reusing them, needs a higher limit.
- **Why an eighth**: one that ends still takes up a place. It is remembered for 10 seconds, instead of 2 minutes, and the kernel may take another
  minute to give back its place. Counting that, a card takes up less than seven eighths of the table whatever it does, with the times that Linux
  has for UDP. With the worst that was tried, TCP and UDP that begin and end without pause, it took up 26 %.
- It is changed in the settings of each machine or container, from 100 to 4000000, at once and without cutting anything. What the node can
  follow is `net.netfilter.nf_conntrack_max`: raise it too if a machine needs more than that.
- **At the limit** the connections that are open go on, and new ones are dropped. The page says how many were refused, the alert `connections`
  tells it, and `oxhive_vm_connections_refused_total` counts them.
- A connection between two machines of the node is of the one that began it, so nobody uses up what another one has.

It is a table of nftables of its own, `bridge oxhive_count`, with a set for each card that cannot hold more than its limit. Only the first
packet of each connection is counted, and it costs the same with ten as with a million, unlike the lists of `ct count`. Between two
machines of a node, 2 to 5 % fewer connections of TCP begin each second, of some 16000, and what goes through one that is open does not
change (`crates/oxhive-net/tests/real/connections.py`). It takes at most about
1 MiB of the kernel for each card. It goes on without the service, and it is put back as the filter is.

What it does not cover: a card on NAT of a machine has no interface, and what limits it is the 65536 open files of its process, but
nothing limits how fast it opens them. On a bridge of the node connections are only followed, and limited, while the node has some network of Oxhive with cards.

Tried beside a real `systemd-networkd` of versions 249, 255 and 259 (Ubuntu 22.04, 24.04 and 26.04), which
was also started again with a group made. What NetworkManager and ifupdown keep is read from their files,
and has only been tried with samples of them.

## Limits

- The card through which the node is managed cannot be in a group that is made here. Make that group
  where its address is configured (netplan, for example): it is then one more card for the networks.
- Speed and errors are what the driver says, and some say nothing.
- The node has no address on the switches of the machines, so it does not matter that Linux changes the MAC
  of a switch when a machine leaves it. Whatever routes there one day needs one that does not change.
- A card that comes back after the node started is put in its group with *Repair*, not by itself.
