# Remote access and load balancer

Remote access is written. **The load balancer is a design**: none of it is written yet. Both let traffic into
networks that are closed otherwise, so what they must not do is decided before what they do.

## Remote access

A person reaches their machines from a laptop or a phone, with the WireGuard program of its system.

1. An administrator turns it on in *Users*, *Remote access*, with the name by which the node is found from outside, and
   opens to it the networks that they want, in *Networks*. If there is a router in front, its UDP port 14794 has to come here.
2. Each person adds a device in *My account*. The browser makes its keys and shows the configuration once, as a QR code
   and as a file. **The node only gets the public key**: whoever steals the data of the node cannot pass for the device.
3. The device reaches the machines over which its owner has the permission *Connect to machines from their own phone or
   laptop*, which viewers have, and nothing else.

| Decision | Why |
|---|---|
| A device is worth what its owner is worth at each moment | An account that is closed and a tunnel that goes on is how former employees come back |
| Every packet is checked, not only the first of each connection | What is taken away is also cut if it was open |
| It waits after 30 days without entering the page, until its owner does | WireGuard has no second factor. The page does |
| Adding one takes the password and the second factor | A session left open must not leave a way in behind |
| Only the ranges of the networks go through the tunnel | The rest of what the person does is none of our business |
| Devices do not see each other | One that is infected must not reach the others |
| It never reaches the page nor the SSH of the node | It must not be the only way in: a failure of a network would lock everybody out |
| A UDP port of its own, not that of the nodes | It can be open to everyone without opening the other |
| Who gets in is not part of a change of the networks | A cut cannot wait for a change to be confirmed, nor be undone with it |

### When somebody stops having access

| What happens | What the devices do |
|---|---|
| The user is disabled or deleted, or the second factor is taken away by an administrator | They are cut at once and removed |
| The password changes | The same: whoever knew the old one may have added one of theirs |
| A role, a group or a tag no longer gives a machine | That machine is cut, in 5 seconds at most |
| The directory says that the person is no longer there, or in no group that gives access | Cut at the next look, every 5 minutes. They are asked about also without a session |
| The directory does not answer | They wait after an hour |
| The account is of an OpenID provider | **It cannot be asked.** They wait 7 days after the last sign-in, instead of 30. To cut one before, disable the user here |

If the network service does not answer, the page says that the cut is written down but not done, and it is tried again
by itself. It never shows as cut what is still in.

### How it is done

`oxhive-vm` decides and `oxhive-net` obeys. The first one keeps the devices in `vpn.json` and says each time everything
that is let in: public key, address and numbers of machines. The second one turns the numbers into addresses,
which it knows because its filter ties each one to a card.

An open network has one more address (`door`), near the end of its range, on a cable between its switch and the node
(`oxr-NET` and `oxs-NET`). The devices arrive by an interface of their own, `oxw-door`. Machines see that address and not the
one of the device, so they need no route.

The first design had a network namespace for each network. It was not done that way: making them needs far more
permissions than the service has, which are only those over the network. It is closed in these ways instead:

- **The node does not become a router.** Forwarding is on only in those interfaces, and what comes from them looks only at a
  table of routes of its own (14793), which has the open networks and nothing else. What the node says from its address in those networks also looks there:
  otherwise it does not answer the machines that ask who has it, and a connection stops when the machine forgets it.
- **A table of the filter of its own**, `inet oxhive_door`, drops what comes from a device or a cable to the node, and lets
  through only the pairs of device and machine. It is replaced in one go: there is no moment without it.
- **The switch** only takes from the cable its own address and card, and never sends its traffic to the physical network. No
  machine can use that address.

### Limits

- **Large UDP packets.** What does not fit in the tunnel (1420) is lost the first time, and the machine is told the size that
  does, as on any other network. A node without a default route cannot tell it. TCP agrees a size that fits from the start.
- **All the ports of the machine.** The rules between machines are not applied to the devices: the permission is over the
  machine, not over one of its services.
- Only networks of one node, over IPv4. A machine that may use any address, or whose address is not known, is not reached,
  and the page says why.
- A device only looks for the networks that were open when it was added. The page says when there is a new one: it has to be added again.
- If the place from where somebody connects uses the same range as a network, its machines are not reached from there.
- Another firewall of the node that drops everything that is forwarded, as Docker leaves it, also drops this.
- A device whose machine moves to another node loses it, unless it has remote access on that one too.
- The name of the node and its port are written in the devices. If they change, the devices have to be added again.

## Load balancer

A **service** has a name, a port and a group of machines. The rest is derived: its address, the rule that lets the
balancer reach the group, the test of each machine, and its name in `NET.internal` if the network has names.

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
- **The machine does not know who called.** It sees the address of the balancer. It is said beside the field, and PROXY
  protocol can be turned on for programs that understand it.
- **The balancer is restarted.** Its connections are cut: they are ended in it. That is the price of not giving the kernel
  of the node the traffic of the machines. An update says how many there are before it does it.

## What the balancer has to prove first

- That a process without privileges can take its connections with nothing worth stealing in it.
- How much it carries, and what it costs in processor, against the same traffic without it.
- That a liar on the network cannot answer for its address, as with whoever gives the addresses.

It does not look inside HTTP (paths, headers): a machine with a program made for it does that better.
