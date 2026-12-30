# The map of the networks

[Español](es/46-map-of-the-networks.md)

At the end of this chapter you will be able to see at a glance by which cable each machine goes out, to know what is left without network before you pull that cable, to find why two machines do not see each other, and to draw your networks by hand instead of filling in forms. You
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

## Draw your networks

**Edit**, above the map, turns it into a drawing that you can change. Nothing that you draw changes the node until you review it and press **Apply**: until then it is a draft, in your browser.

We drew a small office like this, on a node with two free cards, `ox1` and `ox2`, and three machines that were running.

### 1. Join the two cards

Drag `ox2` onto `ox1` and let go. The form of a group opens, with both chosen. Call it `main` and press **Continue**.

The node has to have those cards free. If its system keeps them, the drawing says so: [a network](41-networks-of-a-node.md) says how to free them.

### 2. Put the networks on it

1. From the row **New**, drag **Network by a card** onto `main`.
2. Call it `office`, with VLAN `10` and the addresses `10.10.0.0/24`. Press **Continue**.
3. The same with `cams`, VLAN `20` and `10.20.0.0/24`.
4. Drag **Network inside a node** onto the node, for `lab`, with `10.50.0.0/24`. That one goes out by no cable.

### 3. Connect the machines

Each piece has a small circle at its side. Pull a line from that of `web` to `office`.

While you pull, the networks that can take it are lit, and the others are dim. Over one of them, a text says what it does, or why it cannot. Let go, and the line stays. Do the same from `recorder` to `cams` and from `db` to `lab`.

![Dashed lines from the group main to two new networks, and from these to the machines, with seven changes in words at the right](img/46-draw.png)

What is new or changes has a dashed line and a word. At the right is the same in words. **Undo** and **Redo** go over all of it, also with Ctrl+Z and Ctrl+Shift+Z.

### 4. Review it and apply it

Press **Review and apply**. Oxhive asks the node what it would do, and shows the steps in order, who loses connections, and what waits for the next start of a machine. Read it, and press **Apply**.

![The steps in order: first the networks of the node, then each machine](img/46-review.png)

If the node cannot be reached after the change, it undoes itself within a minute, and no machine is touched. We tried it by cutting the way to the node just then: the networks went back by themselves, and the drawing was still there to try again.

This office took 6 presses, 7 drags and 9 fields. With the forms of the lists it took 26 presses and 19 fields.

## Change what there is

- **Move**: take the line of a machine near the network, and take it to another one.
- **Cut**: let that end go where there is nothing. Or press the line, and then the Delete key.
- **Give a network its way out**: pull a line from the network to a card. It asks for the VLAN.
- **Several at once**: press them with Shift held, or draw a rectangle around them. Then pull from one of them, or press **Connect to…**.
- **Put a piece where you like it**: drag it by its middle. It is only the drawing, and only yours. **Arrange by itself** puts all of them back.

A machine that moves to another network does not take its address along. The list says it, and also when a rule stops being used because of it.

### Without dragging

**Connect to…** is in the menu of each piece, and does the same: it lists all that the piece can be connected to, and apart what it cannot, with the reason. On a phone it is the way. With the keyboard, go to a piece and press C.

With a finger on a tablet, hold the piece or its circle for a moment before you drag. If you do not hold, the page scrolls.

### If something fails in the middle

What is done stays done, and nothing more is tried. The page says which steps are done, which one failed and why, and gives you two ways: **Go on with the rest**, or **Go back to how it was**.

![One step done and one that failed, with its reason and both buttons](img/46-stopped.png)

### If somebody else changes the networks meanwhile

Your draft goes over what there is now, and nothing of theirs is undone. If you both changed the same thing, choose: **Keep mine** or **Take theirs**.

## Move one card with its settings before you

1. Press the machine, and then **Move a card…**.
2. Choose the card and the network, and press **Go on**.
3. The settings of the machine open, with the change written and what it means above it: which address it loses, which rules name it, who is cut off and when.
4. Read it. Write the new address if it needs a fixed one, and press **Save**.

![Above the card, four lines say what happens with its address, its rules, who is cut and when](img/46-move.png)

With a mouse you can also drop the machine on the network, outside **Edit**. It opens the same settings. Dropping it changes nothing by itself.

## With many machines

- **Search** by name, address, network, card or node. Enter goes straight to the path of the first one.
- **Filter** by node, VLAN or tag, or **Only with faults**.
- A group that is closed says the faults that it has inside. Press the text of the fault to go to its place.
- On a network with many machines, those with a fault are seen, and the others are counted. **Together by node** can also be by tag or by network. Press a group to open it.
- The address of the browser is that of what you are looking at. Send it to a colleague, who will see the same if their permissions let them.

## Every button

| What | What it does |
|---|---|
| **Edit** | Draws upon the map. It is there if you may change the networks or some machine |
| **Discard** | Throws your draft away. What is on the nodes stays as it is |
| **See as a list** | The same, one thing below another. A phone shows it so from the beginning, and a screen reader reads both |
| **Only with faults** | Leaves only what fails and what it goes by |
| **Who speaks with whom** | In a path: which machines are talking now, on what and how much. It is off at first, and it counts only while it is on |
| **Save as SVG** | The drawing as it is seen, in the menu with three points. It has the names that you see: think of who you send it to |
| **Print…** | The same on paper |
| **In the list** | Goes to the usual list, where the rules, the names and the addresses are |

From a machine, its menu has **Show in the map**.

With the keyboard, Tab goes over the pieces, the arrows go to the one beside, and Enter opens it.

## What it does not do

- **NAT for a network inside the node.** Give its machines a second card on NAT, or give the network a card to go out by.
- **Another name for a network.** Make another one, move its machines and delete the first: all of it in one draft.
- **Take a machine to another node.** That is [moving it](61-moving-machines.md), from its page.

## What it does not know

- Whether the switch or the router have a second way. For the map, the world ends at the cable.
- Whether two nodes with a network of the same name and VLAN are joined by the switch. It draws them as one.
- By which card NAT goes out, if you have written routes of your own. It takes the card of the default route.

## Who sees it

Everybody sees the same as in the lists. Whoever only has one machine sees that machine and the names of the networks that they may use, and in **Edit** they can only connect that one. They do not see the cards of the node, nor other machines, nor how many there are.

## What goes wrong

| Message | What it means | What to do |
|---|---|---|
| It has no link: look at its cable | The card does not hear the switch | The cable, both ends, and the port of the switch |
| It has no link, so the group main has one card less: look at its cable | The others go on. The next failure is the last one | The same, today |
| The switch does not answer to LACP, so only one card works: set those ports as one group on the switch | The group asks for LACP, and nobody answers | Set the ports of the switch |
| It does not answer through the tunnel | Two nodes do not hear each other for a [network between nodes](42-networks-between-nodes.md) | The network between them, and UDP port 14790 |
| It runs, and its card on office is not connected to the network | The machine is on, and its card is loose | Shut it down and start it |
| It cannot be done as it is drawn | The node looked at your draft and says what does not fit. Nothing was changed | Read the reasons, and **Back to the drawing** |
| The change of the networks was undone, because nobody confirmed that the node could still be reached | The page lost the node after the change, and the node went back by itself | Look at what you drew for the card that you use to reach the node |
| You changed the cards of web on a, and somebody else changed them meanwhile | Two people, the same machine | **Keep mine** or **Take theirs** |
| The network module is not running: machines on its networks keep their traffic, and cannot start | The service of networks of that node is stopped | `systemctl start oxhive-net` in that node, and look at why it stopped |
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

**3.** You drew ten changes, and you close the browser without applying. What happens on the node? And with your drawing?

<details><summary>Answer</summary>

Nothing happens on the node: it never knew of them. Your drawing is there when you come back with the same browser, for thirty days.

</details>

## To know more

- [How it is made, and what it answers to a program](../NETWORK-MAP.md).
- [The firewall](43-firewall.md), which decides who may reach whom.
- [Find a fault](80-find-a-fault.md), when what fails is not the network.
