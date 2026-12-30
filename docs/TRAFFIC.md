# Why does this not arrive?

From a machine, or from an address outside, to an address and a port: the first step where it stops, with the rule that does
it and a link to it. *Networks*, *Why does this not arrive?*. Who talks to whom is in
[the networks](../crates/oxhive-net/README.md#who-talks-to-whom).

## Reading the rules

`oxhive-net` goes through what it knows, in order, and stops at the first step that fails. Each step is *it passes*, *it stops
here* or *not known*, and never says more than what was read. If all of them pass, the answer is that Oxhive lets it
through and that what is left is the system of the other machine and its program, never that it works.

| Step | It stops if |
|---|---|
| Card | The machine or container is off, its card is not plugged in, or nothing has it open |
| Network | They share none, or its switch is not as declared. Outside: the network does not go out, or its cable has no link |
| Address | It is of another network and this one leads nowhere. *Not known* if nobody has it fixed, or if the router is a machine |
| Leaving | The protection of the card of the one who calls: another address, another card |
| Between nodes | It never stops here. *Not known* if the other node is not heard: the network between them may be cut, or only its network module stopped, and then everything goes on |
| Arriving | No rule allows it. The one that does is named |
| Limit | It never stops here. It says which limit the card has |

The rules are not described twice: the answer comes from the same ones that are loaded. If those of the kernel are not the
ones that were decided, because somebody changed them or the module has just started, what they do is *not known*. A
machine of another node is only known to be on by its node. With an IPv6 address, the steps are those of IPv6.

The VM manager adds the cards that are not of `oxhive-net`: one behind NAT cannot be called from outside, and what happens
on a bridge of the node that Oxhive does not manage is *not known*. Seeing all this takes seeing the node.

## Trying it

Reading does not see what happens inside a machine. *Follow a real packet* looks for 20 seconds, and the person makes the
connection again meanwhile. Then it says, for what really came by:

- which rule dropped it, by the trace of nftables; or that it never left the machine
- whether the other machine has that address (it is asked by ARP, only on its card)
- what it answered: it took the connection, it refused it (nothing listens there), or nothing (its own firewall or its program)

If nothing was seen to leave, it says so, and that maybe nobody tried: it is never taken for a failure of the machine. A
packet dropped by the limit of a card shows as dropped by that rule, but the limit lets the first ones of a pause through, so
one try may not meet it. It takes the permission to change the networks, because it marks packets, and it is in the
record of actions.

## Capture

Of one card, to a pcap file, up to 5 minutes and 100 MiB. Only what is from or for that card, and
what is sent to everybody: what the switch sends to every card because it does not know whose it is, is of others and is
left out, also of the headers. Only the headers are kept, unless whole packets are asked for apart: they
may hold passwords and what other people say, and the page says so then. It has a permission of its own, only given over
everything, it is in the record of actions with who started it and who downloaded it, and it deletes itself after an hour.

The files are in a folder that only the VM manager reads, with a total of 500 MiB for the node. It does not start if it
would leave the drive with less than 1 GiB, and what a cut left is deleted when it starts. The limit ends it, also if the page is closed.

## What was seen in the last weeks

*Networks*, *What was seen*. It is **off until somebody turns it on for a network**. From then on this node keeps, for 35 days,
who called whom and on which port: the card and the address of each machine, the port, on which days and when last. Never what was said,
nor the names of sites. Of an address outside only its block is kept (/24, or /48 of IPv6).

It is for writing narrow rules where there is a wide one, so **what it did not see is said first**: the days there are, if there is no
first or end of a month among them or some day of the week, the minutes missing on each day, the machines that were not connected
in all that time, and if there was more than fits. A day of which less than half was looked at does not count as covered. It never says
that it is complete: 35 days do not show what happens each quarter.

- By TCP a call is noted when it is answered, so somebody trying closed ports leaves nothing. By UDP and ping it is noted when it is
  let through, and it is not known whether anybody answered. What is sent to everybody and the asking for an address are not noted.
- The connections open when it begins are read from the kernel, because one that stays open for months would never look new. They are
  marked. If two networks have the same addresses it is not known of which one they are, and they are left out.
- **What the rules stopped** is a list apart, up to 2,000 different calls a day: what was there before the filter and not after it. *Allow* opens a
  new rule already filled in, to be read before it is made. Another filter of the node that stops something shows here too.
- It decides nothing. Its table of nftables comes after the filter, has an owner and goes away with `oxhive-net`. If it fails, the
  rules stay as they are, the page says why it does not see, and that time stays as missing.
- Every five minutes it is written to one file for each day, in `/var/lib/oxhive-net/seen`. If the node is cut, those five minutes are
  lost and show as missing. So does the time that it was asleep, or that its clock was put forward. Above 100 MB the oldest days go first, and it says up to which one.
- More than 65,536 different conversations of one kind on a network in twelve minutes do not fit, and it says on which day.
- Each node keeps what it sees. On a network between nodes, look at it on each of them. The days are in UTC.
- Reading it, turning it on and off and deleting it take a permission of their own (`traffic-history`), only given over everything to an
  administrator, and are in the record of actions. Deleting the network deletes it too. It is not in the report for support.

## Narrowing a wide rule

*Networks*, on a rule, *Narrow it*. It proposes narrow rules from what was seen, asks a draft what it would have stopped, and changes nothing until
somebody does. It needs the same permission as seeing the last weeks, and changing the rules needs the one of always.

1. **Proposed**, after 7 days of which at least half was looked at, on every network where the machines of the rule are. Only what no other rule lets in counts.
   Machines become a group that already exists if at least half of it was seen, and it says which were never seen and could get in too. More than 8 blocks of addresses
   outside become whoever the wide rule said. What was seen once, whoever called more than 20 ports, and machines that need a group are
   listed apart, to be added by hand. If it would take more than 12 rules it proposes none: those machines do different things.
2. **The draft** is asked with the same code that builds the filter, about all the days there are, so every change is answered at once. It lists each call
   that it would have stopped, on how many days and when last, and how many it cannot answer for: machines that are gone, protocols without rules, and a part
   of a block. A draft that would let in something that the wide rule does not is refused.
3. **Change the rule** says how many of those calls stop, and is a change like any other, with its preview. Open connections go on, so a program may only fail when it
   connects again: look at what the rules stopped on the days after.
4. **Go back** (*Who may reach whom*) has the rules that there were until each change of the last 35 days, also those of what may leave. It shows what comes back and what
   goes away. It never goes back by itself: whoever makes many calls that are stopped could open the firewall that way.

Only for the rules of the node. Those of a network between nodes are in it, each node sees a part of its traffic, and they are not proposed yet.

## How it is done

`oxhive-trace` is a service apart, started by its socket when somebody asks and ended when it is not needed. It is
not root: it has a user that only exists meanwhile and two capabilities, `CAP_NET_ADMIN` and `CAP_NET_RAW`. It
only answers the user of the VM manager.

- **Nothing is left behind.** Its table of nftables has an owner (`flags owner`): the kernel deletes it when the program
  that made it ends, also if it is killed. It decides nothing, and only marks the packets of those two addresses, that
  protocol and that port, a few per second. Each question has a table of its own, so two people do not cut each other.
- **No free filters.** A question is a card, an address, a protocol and a port, as numbers. The socket sees
  one card. Its filter, which spares the kernel from copying everything, is always the same with the number of the port in
  it, and what is of others in a capture is left out by the program. The card has to be one of a machine on a switch of Oxhive, which the service looks at by itself.
- **What it costs** to follow or capture. Nothing while nobody looks. Meanwhile the kernel copies what is looked at, and the page says so before
  starting: what goes by those cards may go up to 30 % slower. That was seen in a busy test machine, and not measured
  on a real one. A capture of whole packets got to its size at once, so what it costs is not known.
- The file is given as an open descriptor, so the service has no place of its own to write.
- Without it, the rest goes on: the steps are read, and trying and capturing say why they cannot.

## What is left out

- Copying traffic to another card, captures of the cards of the node, and looking inside packets on the page.
- Trying a connection over IPv6 with a real packet: the steps answer, and the trial only follows IPv4.
- Sending a packet in the name of a machine: the answer would be of a connection that nobody asked for.
- The services of the balancer, until it is joined. They are one more step, which it can already tell.
- What is after the cable: other switches and routers only show as *it left, and nothing came back*.
