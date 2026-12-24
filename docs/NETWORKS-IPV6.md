# IPv6 in the networks between nodes

What the networks [between nodes](NETWORKS.md) do with IPv6, and why. Those of a single node are
[explained with their filter](../crates/oxhive-net/README.md#ipv6).

## What it does

A network between nodes may have a /64, off unless it is asked for. Each card has one address in it, which is always the same, goes with its
machine to another node, and nobody else can use, on any node.

| Question | Answer | Why |
|---|---|---|
| Which address | The block and the MAC of the card | Nothing to share out or to remember. Two nodes that do not hear each other cannot give the same one, without dividing the block into parts |
| Which block | A private one (`fd…`), derived from the identifier of the network, or one that is written | Two networks do not clash if they are joined one day |
| Who gives it | Each node to its own machines, as it does with IPv4: DHCPv6, and an announcement that says to ask there | No new program, and no server that can be missing |
| Who announces | The same card that gives the IPv4 addresses, with its MAC derived from the network | It is the same on every node, so it does not change when a machine moves or a switch loses a port |
| The way out | None. The announcement says that it is not a router. A machine declared as router announces itself | As in IPv4 |

**Only the given address is let through**, unlike in the networks of one node, where one that a system invents also
works. Here each node answers for its machines before the others, and "some address of the network" is not enough
for that. The price: a system that does not ask by DHCPv6 has no IPv6 except on its own cable (`fe80::`). The page says
it beside the field, and in each machine beside its address.

The names of the machines are only answered with their IPv4 address.

## What can go wrong

1. **A node with an older version stops hearing the others.** It refuses a definition with a field that it does not
   know, and with it the whole message, so also the networks that did not change. After 35 seconds without hearing it, its
   machines may be started elsewhere. So: each node says in its greeting what it understands, which the older ones
   ignore. IPv6 cannot be turned on until **every** node of the network has said so, nor can one that has not be invited
   afterwards. The page says which one is missing.
2. **Every network looks changed after an update.** The versions of a definition are compared by a hash of its text.
   A new field that is empty has to be left out of it, or an updated node and one that is not would be in conflict.
   A test keeps the hash of a definition of today.
3. **Going back to the older version.** It would refuse the file with the networks. The page says so before turning
   IPv6 on, and turning it off leaves the file as it was, except for the version and its history.
4. **Two nodes change it without hearing each other.** As with the rest of the definition: each goes on with its own,
   and a person chooses. To change the block, IPv6 has to be turned off first.
5. **Packets that are too large.** IPv6 needs 1280 bytes. The usual 1350 are enough; a network made with fewer cannot
   have it, and says why.
6. **More noise.** Neighbours are looked for by speaking to many, and that has a limit for each card and each node.
   **Not measured yet** with many machines that start at once: it is not known whether the limit is right.
7. **A node that is taken over** can speak as its own machines, and not as those of others: the receiving node checks
   neighbours again with the cards of that node, as it does now with ARP.

## What is tested

In `tests/spans_netns.rs` of `oxhive-net`, with three nodes, and in the unit tests of the definition:

- A machine on another node, which does not filter it, that uses and answers for the address of another. Without the
  filter here, that has to work.
- A machine moves with a connection open over IPv6, and keeps it.
- `systemd-networkd` as the client, which knows nothing of this.

Not tested: Windows and NetworkManager as clients, and two real nodes with different versions.
