# Networks between nodes

One network, defined once, on several paired nodes. A machine on it keeps its address and its
connections when it is moved to another node while running. The definition is in
`crates/oxhive-vm/src/shared.rs`, what the nodes tell each other in `src/manager/shared.rs`, and the
part that touches the kernel in `crates/oxhive-net` (`wg.rs`, `giver.rs`, `service.rs`).

The networks of a single node, with or without a VLAN, are still those of
[`oxhive-net`](../crates/oxhive-net/README.md).

## Using it

1. Pair the nodes, each one with the address of the others, and open UDP port 14790 between them.
2. On one of them: *Networks*, *New network between nodes*. Choose the range, and the nodes.
3. On each of the others, accept the invitation. Until then nothing reaches it, and it is not told
   which machines there are.
4. Choose the network for the cards of the machines, on any node.

The page says of each node whether it is connected and since when. That is measured inside the
encrypted channel, and in both directions.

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

## Isolation

The protections of the other networks apply here twice: where the frame leaves and where it arrives.
Each node knows from the others which cards and addresses each one has, and only takes from a node
what that node has. So a machine cannot use the address of another, nor answer DHCP, not even if its
own node were not filtering.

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

The filter of the target has not seen the connections of the machine. They go on as soon as the machine
says something, which TCP does by itself while there is something to confirm. One that only waits, without
sending anything, may not receive until it speaks.

## If something fails

- Another node, or the link: the local machines do not notice.
- `oxhive-vm`: traffic goes on. Nobody learns of new machines meanwhile.
- `oxhive-net`: traffic goes on, but no address is given and the page does not know who is connected.
- A network that this node cannot make: it is refused, and everything stays as it was. `oxhive-net` also checks afterwards that the
  interfaces that the node needs are still there, and undoes the change if not.

## Limits

- Linux only. The kernel needs `wireguard` and `geneve`, which come with the usual distributions.
- IPv4 only, as in the other networks.
- Every node needs a direct path to the others: there is no relay. A node behind NAT only
  works if it reaches the others by itself, and two behind different ones never do.
- Up to 32 nodes per network, chosen when it is created.
