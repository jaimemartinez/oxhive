# Load balancer and remote access

A design: **none of this is written yet.** Both let traffic into networks that are closed today, so what they
must not do is decided before what they do.

## The piece that both need

Today the node takes no part in the networks of the machines: it has no address there, and the filter drops whatever
comes from a machine to it. That does not change.

| Question | Answer | Why |
|---|---|---|
| Where it runs | A network namespace for each network (`oxhive-door-…`), with one card on its bridge | It has its own addresses, routes and ports. A mistake there does not open the node |
| Who makes it | `oxhive-net`, as one more step of its plan | It is undone like the rest if the change is not confirmed |
| Who works inside | A process of its own, without privileges, that is given its sockets already open | It speaks with whoever comes from outside, so it must have nothing worth taking |
| What the filter lets through | From its card, only to the machines and ports of a declared service or a declared device | The rules are still in one place, and `explain` has to know them |

On a network between nodes, each node has its own door. All of them answer on the same address and card, like
whoever gives the addresses, so a machine uses that of its node and there is no node whose failure stops the rest.
To call machines of *other* nodes, each door needs an address that only it has: the answers would otherwise go to the
door of the wrong node. It takes one from the part of the range of its node.

## Load balancer

A **service** has a name, a port and a group of machines. The rest is derived: its address, the rule that lets the
door reach the group, the test of each machine, and its name in `NET.internal` if the network has names.

1. **First stage: TCP, inside a network.** Each new connection goes to the machine with the fewest open ones.
   A machine that does not accept a connection three times in a row gets no new ones until it accepts one again.
2. **Then, from the cable of the node.** The service is also published on a port of the node. A port in use is
   refused with the name of who has it.
3. **Then, HTTPS.** With certificates, once the node can get them. Not before: a page that asks for a key to be
   pasted is a key that somebody has in an email.

What must not happen:

- **All machines fail the test at once.** It is more likely that the test is wrong than that all died. New connections
  go to all of them, and the page says so in red.
- **A machine is taken out while people use it.** Its open connections go on until they end, or until a time that is
  shown.
- **The machine does not know who called.** It sees the address of the door. It is said beside the field, and PROXY
  protocol can be turned on for programs that understand it.
- **The door is restarted.** Its connections are cut: they are ended in it. That is the price of not giving the kernel
  of the node the traffic of the machines. An update says how many there are before it does it.

## Remote access

A person reaches some machines from a laptop or a phone, with the WireGuard program of its system.

1. The person asks for a device in their own account page. An administrator has said before which groups of machines
   each user may reach.
2. The browser makes the key and shows the configuration as a file and as a QR code, once. **The node only gets the
   public key**: whoever steals the data of the node cannot pass for the device.
3. The device gets an address of the network. The door answers for it, so machines need no route, and the filter knows
   it like any other card.

| Decision | Why |
|---|---|
| A device is of a user. Disabling the user, or taking the group away, cuts it at once, also what is open | An account that is closed and a tunnel that goes on is how former employees come back |
| It ends after 30 days without entering the page | WireGuard has no second factor. The page does |
| Only the ranges of the networks go through the tunnel | The rest of what the person does is none of our business |
| Devices do not see each other | One that is infected must not reach the others |
| It never reaches the page nor the SSH of the node | It must not be the only way in: a failure of a network would lock everybody out |
| A UDP port of its own, not that of the nodes | It can be open to everyone without opening the other |

What must not happen: that a change of a network silently leaves people outside. The preview of a change says which
devices and services it touches, by name.

## What has to be proved first

- That a process without privileges can work with sockets that were opened in another namespace, on the kernels of the
  distributions that are supported, and that it cannot open others.
- How much one door carries, and what it costs in processor, against the same traffic without it.
- That a machine that moves to another node keeps a connection that came through the door of the first one.
- That a liar on the network cannot answer for the address of the door, as with whoever gives the addresses.

Nothing has to be downloaded for this: the kernel, `iproute2` and `nftables` are the ones used already.

## To decide

- **Which one first.** Proposed: remote access. Without it, people publish machines on the Internet to reach them,
  which is worse than having no balancer.
- **30 days** without entering the page (proposed), or a time that each administrator chooses, up to a limit.
- **HTTP** in the balancer (paths, headers): proposed not to have it, and to use a machine with a program made for it.
