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
- **The new card works and the other one waits**, from the first moment. So whoever confirms the change came through the new one,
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
exist. Cards are matched by their permanent MAC: inside a group both show the same one.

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

**Not made yet.** With LACP and nobody at the other end, the group still answers through one card. **So a page that answers
does not prove that LACP works.** What proves it is that both cards see the same partner, with a MAC that
is not zero. Without that within 15 seconds it is undone, and the page says that the switch does not answer.
It comes after the first mode, and it is never the one that is chosen beforehand.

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
| This node votes, and the others that answer are not a majority without it | Refused, and it says what to do first |
| This node votes, and the others are a majority | It says so |
| The cluster or its high availability do not answer | What is not known is said, and it has to be accepted. If it cannot be known whether the others would keep their majority, it is refused |

With two nodes that vote, either one alone is not a majority. So it is refused if a machine of any of them is protected, and
otherwise it has to be accepted. The machines without protection go on running in all cases.

**It does not wait for a person to find out.** With a fixed address and a second card on another network, all looks right from
inside, and the node would be alone until the time to confirm it ends. So if it had a majority before, it has to have it again in
5 seconds from the change, or it is undone at once. `oxhive-vm` asks for something that only a majority can answer, and tells
the keeper. If `oxhive-vm` falls, nobody tells it, and it is undone just the same. The 5 seconds are for the protected machines to
go on: the last answer may be 3 seconds old, undoing takes one or two, and at 17 they are ended. A switch that lets a card
speak only after half a minute does not fit there, neither for the change nor to undo it: empty the node first. With no
protected machine on it, it has 75 seconds.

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
`packaging/trial/way_cluster.py` does the change in a cluster of three servers. Neither has passed yet, nor has it been tried with real cards and switches.

## What others get wrong

In other platforms this is a file that is edited by hand and applied with the hope that it is right, or a
form that writes it and asks for a restart. If it was wrong, somebody has to go to the console.
