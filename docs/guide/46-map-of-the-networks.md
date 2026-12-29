# The map of the networks

[Español](es/46-map-of-the-networks.md)

At the end of this chapter you will be able to see at a glance by which cable each machine goes out, to know what is left without network before you pull that cable, and to find why two machines do not see each other. You
need [a network](41-networks-of-a-node.md) with some machine on it.

## The idea

Between a machine and the outside there is a chain: the network, perhaps a VLAN, a card or a group of cards, and a cable. The lists of **Networks** show each part apart. The map shows the chain.

What matters is not only what is joined, but what is left when something fails:

![The card eno2 fails: web-1 has another way by office, and nvr-1 reaches only its own node](img/46-falls.svg)

The map counts this for you, for each piece, with how things are at that moment.

## A real case: a cable that nobody misses until it is too late

We made it with a node called `a`. Two cards, `ox1` and `ox2`, work as the group `main`. By it go two networks: `office`, and `cams` on VLAN 20. There are three machines: `web`, `recorder`, and `db`, which is off. A second node, `b`, shares a network with it.

### 1. Open it

In **Networks**, open the tab **Map**. The page remembers it: the next time, **Networks** opens what you used last.

![The nodes with their cards at the left, the networks in the middle and the machines at the right, joined by lines](img/46-map.png)

It is read from left to right. Each piece has its state, with a mark and with words. With few machines everything is there. With many, it opens on a summary: the nodes and the networks together by kind, each group with its counts.

### 2. Ask what happens if a card fails

Press `ox1`. The rest leaves, and only what goes by that card stays. Above it says:

```text
If it fails: Nobody is left without network: main goes on with ox2.
```

Now go back with **Whole map**, and press the group, `main`:

```text
If it fails: 3 machines lose cams and office. 2 have another way out. 1 reaches only what is on the same node. Nobody is left without network.
```

Two of them have another way because they have a second card, with NAT, that goes out by another card of the node.

### 3. Pull a cable

We pulled the cable of `ox1`. All the machines went on working, and that is the danger: nobody notices. The map said it in the card, in its node and in the count above:

```text
It has no link, so the group main has one card less: look at its cable
```

![The card ox1 in red with its text, and the rest working](img/46-cable.png)

And the answer for `ox2` was no longer the same. It was now the only one, so if it failed, three machines would lose their networks. We pulled it too, and it was so: neither `web` nor `recorder` reached the other side, and NAT went on.

### 4. Ask whether two see each other

1. Press **Do these two see each other?**.
2. Write in **From** and **To** a machine or an address, and in **On** what for, such as `tcp/443` or `icmp`.
3. Press **Check**.

![From an address to the machine web, the network office stops it with its reason](img/46-see.png)

It draws by which network it goes, and says which rule lets it pass or where it stops. Nothing is sent to the machines. It is the same answer as **Why does this not arrive?** in [the firewall](43-firewall.md).

## Move a machine to another network

1. Press the machine, and then **Move a card…**.
2. Choose the card and the network, and press **Go on**.
3. The settings of the machine open, with the change written and what it means above it: which address it loses, which rules name it, who is cut off and when.
4. Read it. Write the new address if it needs a fixed one, and press **Save**.

![Above the card, four lines say what happens with its address, its rules, who is cut and when](img/46-move.png)

With a mouse you can also drop the machine on the network. It opens the same settings. Dropping it changes nothing by itself.

## With many machines

- **Search** by name, address, network, card or node. Enter goes straight to the path of the first one.
- **Filter** by node, VLAN or tag, or **Only with faults**.
- A group that is closed says the faults that it has inside. Press the text of the fault to go to its place.
- On a network with many machines, those with a fault are seen, and the others are counted. **Together by node** can also be by tag or by network. Press a group to open it.
- The address of the browser is that of what you are looking at. Send it to a colleague, who will see the same if their permissions let them.

## Every button

| What | What it does |
|---|---|
| **See as a list** | The same, one thing below another. A phone shows it so from the beginning, and a screen reader reads both |
| **Only with faults** | Leaves only what fails and what it goes by |
| **Who speaks with whom** | In a path: which machines are talking now, on what and how much. It is off at first, and it counts only while it is on |
| **Save as SVG** | The drawing as it is seen, in the menu with three points. It has the names that you see: think of who you send it to |
| **Print…** | The same on paper |
| **In the list** | Goes to the usual list, where networks are changed |

From a machine, its menu has **Show in the map**.

With the keyboard, Tab goes over the pieces, the arrows go to the one beside, and Enter opens it.

## What it does not know

- Whether the switch or the router have a second way. For the map, the world ends at the cable.
- Whether two nodes with a network of the same name and VLAN are joined by the switch. It draws them as one.
- By which card NAT goes out, if you have written routes of your own. It takes the card of the default route.

## Who sees it

Everybody sees the same as in the lists. Whoever only has one machine sees that machine and the names of the networks that they may use. They do not see the cards of the node, nor other machines, nor how many there are.

## What goes wrong

| Message | What it means | What to do |
|---|---|---|
| It has no link: look at its cable | The card does not hear the switch | The cable, both ends, and the port of the switch |
| It has no link, so the group main has one card less: look at its cable | The others go on. The next failure is the last one | The same, today |
| The switch does not answer to LACP, so only one card works: set those ports as one group on the switch | The group asks for LACP, and nobody answers | Set the ports of the switch |
| It does not answer through the tunnel | Two nodes do not hear each other for a [network between nodes](42-networks-between-nodes.md) | The network between them, and UDP port 14790 |
| It runs, and its card on office is not connected to the network | The machine is on, and its card is loose | Shut it down and start it |
| The network module is not running: machines on its networks keep their traffic, and cannot start | The service of networks of that node is stopped | `sudo systemctl start oxhive-net` in that node, and look at why it stopped |
| This node does not say it yet: it has an earlier version | That node has no map | [Update it](71-updates.md) |

## Try it

**1.** Your node has two cards in a group, and the map says of one of them that nobody is left without network. Can you pull its cable?

<details><summary>Answer</summary>

Yes. The other one goes on. Look first at that other one: if it has a fault, the text would be another, because the map counts with how things are now.

</details>

**2.** A machine says "It reaches only what is on its node without the group main". Is it left without network?

<details><summary>Answer</summary>

Not wholly. It goes on talking with the machines of its network that are on the same node, because that switch is inside the node. It does not reach the router nor anything outside.

</details>

## To know more

- [How it is made, and what it answers to a program](../NETWORK-MAP.md).
- [The firewall](43-firewall.md), which decides who may reach whom.
- [Find a fault](80-find-a-fault.md), when what fails is not the network.
