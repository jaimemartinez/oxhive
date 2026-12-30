# Services of several machines

Several machines that do the same answer at one address. Each new connection goes to the one that has the fewest open.
If a machine stops, the others go on, and whoever calls does not notice.

It is declared in **Networks**, *Services of several machines*: a name, a port and the machines. The rest is derived: a free
address, the permission for the service to reach its machines, the test of each one, and its name in `NET.internal` if the
network has names. Nobody writes a rule for it.

## How it works

| Who | What it does | What it may do |
| --- | --- | --- |
| `oxhive-net` | Puts the address in the switch, and decides who gets to it. Writes what is to be shared in `/run/oxhive-net/services.json` | `CAP_NET_ADMIN` |
| `oxhive-front` | Takes the connections and opens another one to a machine. Says how each machine is in `/run/oxhive-front/state.sock` | A user that only exists while it runs, which may listen at the first 1024 ports and nothing else |

The connections **end in the node**, in a program without privileges. The kernel of the node does not forward anything of the
machines, so none of them gets a way to anywhere else.

- **Which machine.** The one with the fewest open connections; among equals, in turns. A connection counts for at least a
  second: otherwise a machine that is broken and cuts them at once would always be the one with the fewest, and get them all.
- **The test.** Every 3 seconds, a connection to each machine. Three failures in a row and it gets no new ones; one success
  and it does again. A real connection that fails counts as well, and is tried on another machine before giving it up, up to
  three.
- **What is not shared.** A machine that is off, whose address is not known, or that may use any address. The page says why.

## What must not happen

- **All fail at once.** It is more likely that the test is wrong than that all died, so new connections are tried on all of
  them, and the page says so in red.
- **A machine is taken out while people use it.** What is open goes on until it ends, and the page shows how many are left.
  Whoever calls in the second that the change takes may wait 2 more, while that machine is tried and another one is chosen.
- **Somebody passes for the service.** No machine may use its address or its card, not even a router. What comes from the
  physical network with them is dropped before the switch learns it.
- **A way into the node.** From the cable of the services the node only takes connections to a declared address and port,
  from its own network. If only a group may call, it is looked at by the card, which no machine can forge.
- **`oxhive-net` stops.** What was being shared goes on, and new connections too.
- **`oxhive-front` stops.** Its connections are cut, since they end in it, and it starts again in 2 seconds. That is the price
  of not giving the kernel of the node the traffic of the machines. Whoever calls meanwhile is refused at once.
- **An update of Oxhive.** With `SIGHUP`, `oxhive-front` starts the installed program and gives it its sockets, with whoever
  is waiting in them, and what it knows of each machine. The new one takes what comes from then on, and the old one has 5
  minutes to end what it has open (`--leave`). The page says how many are left and until when. If there are more
  updates meanwhile, at most three old ones are ending at once; with one more, what they had is cut. Both are the same user with the
  same limits, so nothing more is allowed for this. If the new one cannot take over, it is started again from nothing, as after
  a failure, and that does cut them.

## Going back to a version without services

A version refuses a file with a field that it does not know: in a filter, what is not known could be who may talk to whom.
If the services were in the file of the networks, a version of before would be left without networks. So they are in another,
`fronts.json`, and that version starts with all its networks and rules. Only the services stop, and the page of updates says
which ones before going back. With a version that knows of them they are there again.

- **One change, two files.** `applied.json` decides, and `fronts.json` says of which `applied.json` it is and keeps its part of
  the one of before. With a cut of the power between the two, the change of before is there whole.
- **What changed meanwhile.** Each service is looked at again. One without its network or its group, or whose address was given
  to a machine, is not given and says why. It is repaired or deleted by a person: it does not come back by itself because
  something has the same name again.
- **From a version of after.** A service with something that this one does not know is kept as it was written and waits.
- **A file that cannot be read** takes away the services and not the networks. It is kept aside before writing a new one.

A test holds the list of the fields that the first published version reads, and fails if one more is written in its files.

## Limits

- TCP over IPv4, in a network of one node. In a VLAN, computers outside that are in the same block can call; those that come
  through a router cannot. Nobody can stop a computer out there from telling the others that it is the service: only inside the
  switch is it certain who answers.
- Another firewall of the node, like ufw, can refuse what comes in from the cards of the services (`oxg-…`). Then nobody reaches
  them. The page says so in **Networks**, with the lines that let them in. They open those cards and no more: who gets to a service, and
  that nothing else of the node is reached from there, is still decided by the filter of `oxhive-net`. A rule for another address or
  another port, as some clouds leave in their servers, is not told: each one is compared with the addresses and the ports of the services.
- The machines see the address of the service, not that of whoever calls. With the PROXY protocol (version 1) they are told;
  the program inside has to expect it.
- It does not look inside HTTP and does not hold certificates.
- It does not publish the service at a port of the node yet.
- 64 services, 6000 connections at once in each one and 12000 in all. What is over is closed and counted as lost.
- **The service stays in its node.** If the node stops, so does the service, and high availability does not take it to
  another one: it starts the protected machines there, with their own addresses, but not what was in front of them. The page
  says so when a service is made. A machine that moves to another node is no longer of it.
- Whoever loses the permission to call keeps what was open.

`cargo test --release -p oxhive-front --test program -- --ignored --nocapture` measures how much it carries and what it costs.
