# Two cards for the way to the node

*Nodes*, *How it should be* shows the way to the node: the card and the address that it is reached through. *Use two cards…*
puts a second one, so that the node goes on answering when a card, a cable or a port of the switch fails. The code is in
`crates/oxhive-keeper/src/things/way.rs` and `ui/way.js`.

## How it works

- **One mechanism.** The change is one more thing of `oxhive-keeper`, beside SSH, the names and the
  firewall. It is shown before it is made, what there was is on disk first, and it undoes itself unless
  somebody confirms it from the page. If the service falls, a process apart undoes it. If the power goes,
  it is undone when the node is back. `oxhive-keeper undo` does it from the console.
- **systemd-networkd owns it.** The node installed from the ISO has its network in
  `/etc/systemd/network/10-oxhive.network`, and that file is not touched. Four files are put before it,
  and undoing is deleting them. If another program has the card (ifupdown, NetworkManager, netplan), or
  the file has something that would not be carried whole, the page says so and does not offer it.
- **The node keeps its address.** The group has the MAC of the card of today and the same settings, so
  whoever gives the addresses sees the same node.
- **The new card works and the other one waits**, from the first moment, unless both at once is chosen ([LACP](#lacp)). So whoever confirms the change came through the new one,
  and proves that it leads somewhere. The old one was already proved. The switch needs no change.

## The files

| File | What it says |
|---|---|
| `05-oxhive-node.netdev` | The group `oxnode0`, its MAC and its mode |
| `05-oxhive-node.network` | The settings of `10-oxhive.network`, for the group |
| `04-oxhive-node-2.network` | The new card is in the group |
| `04-oxhive-node-1.network` | The card of today is in the group |

They are written in that order and deleted in the opposite one. The card of today is the last to go in and
the first to come out, so a power cut between two files never leaves it waiting for a group that does not
exist. When undoing, the new card comes out of the group first, unless the one of today has no cable: if both spoke with the same MAC,
even for a moment, the kernel could take the IPv6 address of the node for one of somebody else. Cards are matched by their permanent MAC: inside a group both show the same one.

Then `systemctl reload systemd-networkd`, which needs no more privileges than the keeper has. After
undoing, systemd-networkd lets go of the card of today and forgets the other one inside `oxnode0`, where it would speak
with the MAC of the first through another port of the switch. The keeper deletes the group at once, and the card is off and free again.

## What is refused

- A card without a cable, in use by a network of the machines, or with an address or settings of its own. If the card is off it is
  not known whether it has a cable: it can be chosen, and if it has none all is put back.
- A card of today with VLANs, a bridge or networks of the machines on top. That is a later stage: they have
  to move to the group in the same change.
- To undo it when the card of before has no cable, or when something was put on top of the group.
- Anything while another change waits for its confirmation.

## LACP

*Both at once (LACP)* can be chosen instead, and is never the one that is chosen beforehand. With LACP and nobody at the other
end, the group still answers through one card. **So a page that answers does not prove that LACP works.** What proves it is what the
switch says at each card, and all of this has to be true of both:

- the same switch answers, with a MAC that is neither zero nor the one of the node, in the group that is in use;
- the node heard it, and it is not old: the kernel makes up what it does not hear, and marks it;
- both ends are in step, and each one takes what the other one sends.

Without that within 15 seconds it is undone, and the page says at which card the switch does not answer. Afterwards the same is looked at
each time, so a port that somebody takes out of the group of the switch is told, though the node goes on answering.

Both cards have to go equally fast, in both directions at the same time. If not, the page says so and offers the card only to wait.
To go from one mode to the other, take the group away first.

**What nobody can know from the node.** With one card it does not speak LACP. Many switches turn off a port of a group on which nobody
speaks it, unless they are told to let it work alone. Then the node would not be reached before the change nor after undoing it, and the
page says so before.

### Going back from LACP

A switch goes on sending to a card that does not speak LACP any more until it notices. Linux notices in 7 seconds if it asks the node to speak each
second, and in a minute and a half if it asks each 30 seconds, as many switches do. Nothing in the node makes it shorter: measured with the group of
the kernel (6.8) at both ends and a ping each 20 ms, the longest time without an answer was

| | The switch asks each second | Each 30 seconds |
|---|---|---|
| Both cards come out at once | 6.2 s | **97.2 s** |
| Only the second one comes out, and the first one goes on in the group | 0.1 s | 0.1 s |
| With that one, somebody takes its port out of the group in the switch | 7.2 s | 6.2 s |
| And after that the group goes | 0.1 s | 0.1 s |

So there are two steps, and the second one is optional:

1. **Go back to one card.** Only the second card comes out. The first one goes on in `oxnode0`, with the address of the node, speaking LACP. It can
   stay so for good, and the node makes the same group after a restart: only the file of the second card is gone. *Use two cards…* puts a second one again.
2. **Take the group away.** It is offered when the node sees that the switch does not speak LACP with that card any more. Before that,
   the page says what to do in the switch and what happens then: the node does not answer for some 7 seconds.

If the switch speaks LACP with neither card when somebody goes back, there is nobody to wait for, and it is one step.

**What undoes itself does the same.** When nobody confirms the change, the cluster does not answer in time, the switch answers at one card only or the node
restarts meanwhile, the card of before stays in the group and goes on speaking if the switch answered at any of the two. That card also works in the
group if the switch never spoke with it. All is put back as it was only if the switch never answered. After a restart it is not known yet, so the group stays.
If the card of before has no cable at that moment, the other one does not come out until it has.

**A port that waits.** When the group goes, the light of the card goes and comes, and some switches wait for half a minute before they let a port
speak. They would wait again if that was undone, so undoing it saves nobody. What the switch takes was seen when the group was made: `oxhive-vm`
tells the keeper when the cluster answers again, and it is kept with the change. With protected machines on the node the second step is refused if it was more than 8
seconds, or if it is not known. Empty the node first. The page says it before anybody touches the switch, because that also makes the port wait.

### With an older version

A version from before the two steps ignores what it does not know in the records, and never takes a group with one card apart by itself: the node goes on through it.

| What it finds | What it does |
|---|---|
| LACP being made, and nobody confirmed it | It removes the whole group at once, as it always did. With a switch that asks slowly the node may not answer for a minute and a half, and then it does |
| The second card being taken out, and nobody confirmed it | It puts it back |
| The same, confirmed there | It goes on with one card and forgets the record, so it can neither add a card nor take the group away. The newer version reads that from the files again |
| A group with one card, and somebody takes it away there | It does, without looking whether the switch still speaks LACP. If nobody confirms it, the group comes back |

So with protected machines, confirm or undo the change before returning to such a version.

## When it counts as good

For 20 seconds, or 70 if somebody gives the address, because many switches let a card speak half a minute after it gets
light, the keeper looks for what can be seen from inside: the group has the address and the way out of before,
both cards have a cable and the new one is the one that works. If not, all is put back at once.

Then it waits for the confirmation. It only counts if the page was opened at the address of that card, from another computer, because
somebody who manages the node another way proves nothing. A proxy in the node itself does not count either. From another node of Oxhive
it counts if that node reaches this one at that address.

With a fixed address, a second card connected to another network cannot be told from inside. That is what the confirmation is for: through
it, nobody would arrive. If somebody gives the address, on another network nobody gives the same one: all is put back, and
the node does not answer meanwhile.

## In a cluster

A node that has no answer from its cluster for 17 seconds ends its protected machines, and from 22 seconds on
another one starts them ([high availability](HA.md)). A wrong change can leave the node alone for longer than that, and
so can a right one, when somebody gives the address and the switch takes half a minute. So `oxhive-vm`, which knows the
cluster, looks before it is made and before it is put back (`src/alone.rs`):

| What there is | What happens |
|---|---|
| Protected machines on this node | They are named, with whether another node could start them. It offers to empty the node first, and does not go on without accepting it. If another machine is protected meanwhile, it has to be accepted again |
| Protected machines on this node, and the group of LACP is going to be taken away | Refused if the node did not answer for more than 8 seconds when the group was made, or if nobody measured it: see [going back](#going-back-from-lacp) |
| This node votes, and the others that answer are not a majority without it | Refused, and it says what to do first |
| This node votes, and the others are a majority | It says so |
| The cluster or its high availability do not answer | What is not known is said, and it has to be accepted. If it cannot be known whether the others would keep their majority, it is refused |

With two nodes that vote, either one alone is not a majority. So it is refused if a machine of any of them is protected, and
otherwise it has to be accepted. The machines without protection go on running in all cases.

**It does not wait for a person to find out.** With a fixed address and a second card on another network, all looks right from
inside, and the node would be alone until the time to confirm it ends. So if it had a majority before, it has to have it again in
5 seconds from the change (8 for LACP, below), or it is undone at once. `oxhive-vm` asks for something that only a majority can answer, and tells
the keeper. If `oxhive-vm` falls, nobody tells it, and it is undone just the same. The 5 seconds are for the protected machines to
go on: the last answer may be 3 seconds old, undoing takes one or two, and at 17 they are ended. A switch that lets a card
speak only after half a minute does not fit there, neither for the change nor to undo it: empty the node first. With no
protected machine on it, it has 75 seconds.

For both cards at once there are 8 seconds. The kernel and the switch take some 3 to agree, and what the other nodes had sent meanwhile only arrives when TCP tries
again, at 6: with 5 seconds, one good change of two was undone in the trials. There is time for it because undoing it does not interrupt the card of before.

**With an address that a server gives**, the first request can be lost, because the card just got light, and systemd-networkd asks again some
4 seconds later. A good change was undone in the trials for that. So while the card has no address at all it is asked for anew after 1.5 and 3
seconds, and then every 5.

A change that nobody confirms is undone without asking the cluster.

## What was tried before writing this

The real systemd-networkd (255) in a namespace of its own, with two virtual cards, a virtual switch and a
ping every tenth of a second:

| | Result |
|---|---|
| Into the group, one waits | One ping lost, answers again after 1.1 s |
| Cable of the active card cut | Answers when looked at 1.5 s later, through the other |
| Files deleted | No ping lost, the address is on the card of before |
| LACP and nobody at the other end | Six pings lost, answers after 7 s through one card, partner `00:00:00:00:00:00` |
| LACP when the switch starts to speak it | Both cards in, with its partner |

Both cards at once (LACP), the keeper and systemd 255 in a virtual machine, and a group of LACP of Linux at the other end:

| | Result |
|---|---|
| Made | Both ends count two cards. At most 3.1 s without an answer |
| The cable of each card cut, one after the other | At most 0.8 s without an answer, it is told, and both work again when it is back |
| The machine ended and started again | Both work |
| Back to one card | At most 6.9 s without an answer |
| The switch does not speak LACP, speaks it at one card only, or each card goes to another one | Undone each time, and told after 17 s, at most 6.9 s without an answer |

That was when it went back in one step. The switch there asked each second, and one that asks each 30 seconds would have left the node without an answer for a minute
and a half: that is why there are [two steps](#going-back-from-lacp) now.

The keeper in a virtual machine with four cards, with cables that are pulled and the machine ended by force:

| | Result |
|---|---|
| The new card leads nowhere and nobody confirms, with 30 s to do it | One card again after 28.8 s, also with the service stopped |
| The machine is ended while it waits, with 900 s to confirm | It answers through one card 24.5 s after it is on |
| The machine is ended at 35 moments while it is made or undone | It answers through one card every time |
| The second card has no cable | Refused |
| The address is given, and the new card leads nowhere | Refused, because the group does not get it, and all is put back |

**What those sudden ends do not prove.** Ending a virtual machine leaves in the memory of the computer below what the machine had written, and
nothing is lost. So they prove that the change is undone from any point where it stops, and not that its files survive a drive that loses
what it was not told to keep. `packaging/trial/way.py` cuts the power now with a drive that does lose it (`forgetful.py`), and
`packaging/trial/way_cluster.py` does the change in a cluster of three servers: with a card that waits, with LACP, and pressed in the page of the
node with a real browser (`way_page.mjs`).

With `way.py`, on Debian 13 (systemd 257) and Ubuntu 24.04 (systemd 255), with a written address and with one that is given, these have passed: the
change and going back, each cable cut, nobody who confirms, a card without a cable, and LACP with a switch that speaks it and with three that do not.
In its power cuts the node answered every time, but most of them came when the drive had nothing left to lose, so they prove little: they are
being repeated with a node that writes without end. The cluster has not passed yet, and neither have the two steps with a switch that asks slowly (`slow` in `way.py`,
`asking` and `pressed` in `way_cluster.py`).

**No real switch has been tried, nor real cards.** The switch of all these trials is a bridge and a group of LACP of Linux. A real one may take
longer to let a port speak, turn off a port on which nobody speaks LACP, or call its settings another way. That needs one, with LACP and without it. What a
program asks the drive to keep with the write itself (FUA) has only been tried in the check of `forgetful.py`, not with a system.

## Not done yet: a card that keeps its name

This is a design. Nothing of it is in the program.

The system names a card by where it is, so another kernel, another firmware or a card more in the computer can change the name.
Networks, VLANs, groups, the page and the configuration that the nodes share all call a card by its name. The address of the node itself does not
depend on it: the installer writes it for the permanent address of the card.

The names would stay as they are, and be made to last. For each physical card in use, the node writes a `.link` file of systemd, with
`PermanentMACAddress=` in `[Match]` and the name that it has now in `Name=`. It is written when a network or a group with that card is confirmed, and by
the installer for the card of the node.

It must never name another card:

- Only the permanent address counts. The current one, inside a group, may be that of another card.
- Exactly one physical card has to have it. VLANs, macvlans, the functions of SR-IOV and cards without a permanent address are left out.
- If the address is missing or repeated, or another card already has that name, nothing is written, and it is said.
- A card that was replaced does not match. The page says which one is missing and which one is new, and a person chooses.

To be tried before it is written: names such as `eth0`, which the kernel may already have given to another card; whether the initramfs needs the file too; two
cards that exchange their names; and a start with the cards moved, in a virtual machine.

## What others get wrong

In other platforms this is a file that is edited by hand and applied with the hope that it is right, or a
form that writes it and asks for a restart. If it was wrong, somebody has to go to the console.
