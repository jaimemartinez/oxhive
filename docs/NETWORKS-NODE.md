# Two cards for the way to the node

**This is a design. Nothing of it is made yet.**

The networks of the machines can already use several cards as one. The card through which the node is
managed cannot: today it is refused, because a mistake there leaves everybody outside. This is how it
becomes possible.

## What is decided

- **One mechanism.** The change is one more thing of `oxhive-keeper`, beside SSH, the names and the
  firewall. It is shown before it is made, what there was is on disk first, and it undoes itself unless
  somebody confirms it from the page. If the service falls, a process apart undoes it. If the power goes,
  it is undone when the node is back. `oxhive-keeper undo` does it from the console.
- **systemd-networkd owns it.** The node installed from the ISO has its network in
  `/etc/systemd/network/10-oxhive.network`, and that file is not touched. Four files are put before it,
  and undoing is deleting them. If another program has the card (ifupdown, NetworkManager, netplan), or
  the file is not the one that we wrote, the page says so and does not offer it.
- **The node keeps its address.** The group has the MAC of the card of today and the same settings, so
  whoever gives the addresses sees the same node.
- **One works and the other waits**, unless something else is chosen. The switch needs no change.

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

Then `systemctl reload systemd-networkd`, which needs no more privileges than the keeper has. An empty
`oxnode0`, without an address, can remain after undoing. `oxhive-net` deletes it before the next try,
because the mode of a group that exists does not change.

## What is refused

- A card without a cable, in use by a network of the machines, or with an address of its own.
- A card of today with VLANs, a bridge or networks of the machines on top. That is a later stage: they have
  to move to the group in the same change.
- Anything while another change waits for its confirmation.

## LACP

With LACP and nobody at the other end, the group still answers through one card. **So a page that answers
does not prove that LACP works.** What proves it is that both cards see the same partner, with a MAC that
is not zero. Without that within 15 seconds it is undone, and the page says that the switch does not answer.
It comes after the first mode, and it is never the one that is chosen beforehand.

## When it counts as good

The keeper looks at what can be seen from inside: the group has the address and the way out of before, and
both cards have a cable. Then it waits for the confirmation. It only counts if it comes in through the address
of that card, because somebody who manages the node through another one proves nothing.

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

Not tried yet: Debian 13, which has a newer networkd; DHCP; a power cut; real cards and switches.

## What others get wrong

In other platforms this is a file that is edited by hand and applied with the hope that it is right, or a
form that writes it and asks for a restart. If it was wrong, somebody has to go to the console.
