# Networks of a node

[Español](es/41-networks-of-a-node.md)

At the end of this chapter you will be able to join the machines of a node in networks of their own, to take them to the network of your office or to a VLAN, and to go on working when a cable
fails. You need to know what an address, a router and a VLAN are ([the ideas of networks](40-network-ideas.md)), and to have [a machine](02-first-machine.md).

## The idea

A network of Oxhive is a switch made by a program. You plug the cards of the machines into it. What changes from one network to another is what else is plugged in.

![In a network of only this node nothing goes out, in a physical one the office is there too, and with NAT each machine goes out alone](img/41-kinds.svg)

| How it is connected | Do the machines see each other? | Do they go out? | Who can reach them? |
|---|---|---|---|
| **NAT** | No | Yes, behind the node | Only the node, by the ports that you publish |
| A network that reaches **Only this node** | Yes, if a rule allows it | No | The other machines of the network |
| A network that reaches **A physical network** | The same | Yes, by the router of that network | The computers of that network, if a rule allows it |

A new machine has NAT, because it works everywhere. It is enough to install and to try things. When two machines have to talk to each other, or somebody has to reach one, give it a network.

In all the networks of Oxhive, nobody can call a machine until you allow it. That is the work of [the firewall](43-firewall.md). This chapter makes the way, and that one opens the doors.

## The first time

The service that makes networks is apart, because it changes the network of the node. If the page **Networks** says "Networks of your own are turned off", turn it on in the node:

```sh
sudo apt install nftables
sudo systemctl enable --now oxhive-net
```

Machines with NAT do not need it.

## A real case: a shop, an office and some cameras

We are going to make three networks. The shop needs one that nobody outside sees, for its database. Its web page has to be in the network of the office. And there are some cameras on VLAN 20, for a machine that
records them.

### 1. A network for what nobody outside should see

1. In **Networks**, press **New network**. In **Name** write `inside`.
2. In **Reaches** leave **Only this node**.
3. In **Its machines get their address** choose **From this node, and also names**.
4. In **Addresses** write the block: `10.10.0.0/24`. Leave the rest empty, and press **Continue**.

Oxhive shows what it is going to do before doing it:

```text
This will be done on the node:
  Load the firewall (74 lines)
  Create the switch oxb-inside
  Set the MTU of oxb-inside to 1500
  Bring oxb-inside up
  Create oxd-inside, where addresses are given
  …
If the node cannot be reached afterwards, the change undoes itself within a minute.
```

Press **Apply**. In the list, the network says **Working**.

Now give it to the machines. In the settings of each one, in its network card, choose **Network** in **Connection**, and `inside` in **Name**. You can also add a second card to a machine that already has one.

<!-- pending: all the cards are set up inside at the first start, and a card added later at the next one -->
Oxhive writes the configuration of all the cards of a machine that uses [cloud-init](11-templates-and-cloud-init.md). They are ready at its first start. A card that you add later is ready the next time that the machine is shut down and
started.

In web-1, with two cards, this is what was seen:

```sh
ip -br address
```

```text
lo               UNKNOWN        127.0.0.1/8 ::1/128
eth0             UP             192.0.2.20/24 fe80::5054:ff:fe10:65/64
enp3s0           UP             10.10.0.128/24 metric 100 fe80::5054:ff:fe20:65/64
```

The node gave it `10.10.0.128`. It is its own for as long as the machine exists. And with names, the others find it without knowing the number:

```sh
resolvectl query db-1.inside.internal
```

```text
db-1.inside.internal: 10.10.0.129              -- link: enp3s0
```

The name is that of the machine, that of the network, and `internal`, an ending that is kept for private networks.

### 2. A network that is the one of the office

The page of the shop has to be seen from the office, so web-1 needs an address of the office. That network already exists: it is the one at the other end of a cable of the node. What you make is the place where it comes in.

1. Press **New network** and call it `office`. In **Reaches** choose **A physical network**.
2. In **Interface** choose the card of the node where the cable of the office is. Leave **VLAN** empty.
3. In **Addresses** write the block of the office, `192.0.2.0/24`, and in **Router** its router, `192.0.2.1`. No machine will be able to take that address.

Here the node does not give the addresses, because the office already has somebody who does. Two would disagree.

> **Careful.** Without a VLAN, the network takes **the whole card**, and the node cannot use it for itself. Do not do it with the card through which you reach the page. Oxhive refuses: "Networks may not use eno1 on this node (eno1 carries
> the default route)".

So the machines need a card of their own in the node, apart from the one that manages it. If your node has a single card, there are two ways:

- **A VLAN on that same card.** It does not change the card underneath, so the node goes on using it. The switch has to carry that VLAN.
- **A bridge** made in the settings of the network of the node, outside Oxhive. Then choose **Bridge** in **Connection**, in the card of the machine. That way does not go through the firewall of Oxhive. We did not try it for this chapter.

### 3. The cameras, on VLAN 20

The cameras are on VLAN 20 of the switch. In the card that takes it to the node, that VLAN goes tagged.

1. Press **New network**, and call it `cams`. In **Reaches** choose **A physical network**, and the card in **Interface**.
2. In **VLAN** write `20`. In **Addresses**, the block of the cameras: `10.30.0.0/24`.
3. Look at the steps. One of them says "Create oxv-cams: VLAN 20 of…". Press **Apply**.

A machine that was running got a second card on `cams`, with the fixed address `10.30.0.20`. From inside we could reach a computer of that VLAN:

```sh
ping -c 3 10.30.0.50
```

```text
3 packets transmitted, 3 received, 0% packet loss, time 2004ms
```

At the other end of the cable the packets were seen with their number. If you ever doubt whether the switch carries a VLAN, this is how to look, in a Linux that is on the
cable. `sw` is the name of its card:

```sh
sudo tcpdump -c 2 -nei sw
```

```text
15:31:21.519667 52:54:00:10:00:66 > 46:87:60:50:a6:c1, ethertype 802.1Q (0x8100), length 102: vlan 20, p 0, ethertype IPv4 (0x0800), 10.30.0.20 > 10.30.0.50: ICMP echo reply, id 64728, seq 1, length 64
```

On one card there can be as many VLANs as you want, each one with its network, and also one network without a number.

## A change that you regret undoes itself

To change the network of a computer that is far away is dangerous. A mistake leaves you out, and somebody has to go there with a keyboard. Oxhive makes the change and waits. If the page still reaches the node, the change stays. If
within a minute nobody has confirmed it, the node puts back what there was.

![After Apply, the change stays if the page still reaches the node, and is undone if nobody answers within a minute](img/41-undo.svg)

You do not have to do anything: the page confirms it for you. If you close it at that moment, nobody confirms. We tried it: we made a network and did not confirm it, and a little more than a minute later it was gone.

While it waits, the page says "The last change undoes itself in 42 seconds unless you keep it.", with two buttons: **Undo now** and **Keep**.

If the change could leave you out, the page says "You could lose access to the node:" with the reason, and does not let you go on until you mark **I understand and want to go on**. Then it does not confirm by itself. You have to press **Keep**, when you have
seen that everything works.

A power cut in the middle leaves nothing half done: the node starts with the last change that was kept.

## Two cards that work as one

If the cable of the machines breaks, they are all left without network. With two cards in a **group**, the other goes on.

![The cable of eno3 is cut, and the traffic of the machine goes on through eno4](img/41-group.svg)

1. In **Networks**, look for **Physical cards**, and press **Group cards**.
2. Mark two cards. Only those that nothing else uses can be chosen. Beside the others it says why not, for example "the node needs it".
3. In **They work**, choose one:

| They work | What you gain | What the switch needs |
|---|---|---|
| **One, and the others wait for it to fail** | It goes on if a cable, a card or a switch fails | Nothing. The cables can go to two different switches |
| **All at once (LACP)** | The same, and more capacity among many machines | Those ports have to be one LACP group in it |

![The dialog Group cards: eno3 and eno4 can be marked, and beside eno1 and eno2 it says why they cannot](img/41-group-cards.png)

If you do not know, choose the first. The networks that were on one of the cards go to the group. After that, in **Interface**, the group is one more to choose.

This is the list with the group made. One card works and the other waits for it to fail, and **Used by** says who would notice if a card were lost:

![Five rows: eno1 of the node, eno2 of the network office, eno3 working and eno4 waiting in the group main, and the group, used by cams](img/41-cards.png)

We made the group `main` with `eno3` and `eno4`, and cut the first cable. The machine went on reaching the cameras. In **Physical cards** the card said this:

```text
eno3   Needs attention   It has no link, so the group main has one card less: look at its cable
eno4   Working
```

That message matters. A group with one cable less works as always, and if nobody finds out, the next failure is the last one. With the two cables cut, the group says "None of its cards has a link: look at the cables".

With LACP we did the same with a switch made by a program, which speaks it. While its ports were not set, only one card worked, and the page said why: "The switch does not answer to LACP, so only one card works: set those ports as one group on the switch".
Once they were set, both worked, and the group said 20 Gb/s. Then we cut one cable, put it back and cut the other, with a `ping` five times a second going through. Of 155, one was lost.

> **Good to know.** The card through which you reach the node cannot be in a group that is made here. Make that group where the address of the node is configured, before installing Oxhive or with a keyboard in front of the node.

<!-- trial: the group made after taking the cards out: part cables of packaging/trial/networks.py -->
### If the system of the node keeps the card

A Debian or Ubuntu made from a cloud image, and other installations too, can have every card written in netplan, also those without an address. Then **Group cards** does not let you choose them: beside each one it says "kept by netplan, in /etc/netplan". A program gets this answer:

```text
eno3 is kept by netplan, in /etc/netplan, which would take it out of the group. Take it out of there first
```

Take out only the cards for the machines. The one through which you reach the node stays as it is. In a terminal of the node:

1. Look at what there is. Find the entry of the card that has the address of the node, and do not touch it.

   ```sh
   sudo netplan get
   ```

2. Take each of the other cards out. This changes the files, and not yet the network.

   ```sh
   sudo netplan set ethernets.eno3=null
   sudo netplan set ethernets.eno4=null
   ```

3. Look again with `sudo netplan get`. The card of the node has to be there, with its address.
4. Try it:

   ```sh
   sudo netplan try --timeout 30
   ```

   ```text
   Do you want to keep these settings?


   Press ENTER before the timeout to accept the new configuration


   Changes will revert in 30 seconds
   ```

   If you still reach the node, press Enter. It says "Configuration accepted.", and in a few seconds **Physical cards** says no more that netplan keeps them. If you were cut off, wait: the network comes back by itself.

> **Careful.** What comes back is the network, and not the files. We let the time run out: the address was there again, and the card was still missing in `/etc/netplan`. At the next start the node would have done what the files said. So if
> `netplan try` cuts you off, correct the files before anything else.

An entry can also be for many cards at once, with a pattern such as `name: "en*"`. It takes the cards that you have just taken out, even one that now has another name, because it also looks at the names that the card had before. In that case write an entry
for the card of the node alone, with its name, and take out the one with the pattern. Do both before `netplan try`.

We did this on an Ubuntu 24.04, through SSH. The connection was not cut, and after a restart the cards were still free.

## Every setting

### Of a network

| Setting | What it is for | Keep in mind |
|---|---|---|
| **Name** | How you call it, and part of the names of the machines | Up to 11 lowercase letters, digits or hyphens. It cannot be changed |
| **Reaches** | **Only this node**, **A physical network**, or **Other nodes, by a tunnel** | The third one is explained below |
| **Its machines get their address** | **By themselves, or from one of them**; **From this node**; **From this node, and also names** | Only in a network of this node |
| **DNS servers** | Whom to ask for the names of the outside | Optional. See below |
| **Interface** | The card of the node, or a group | It says "used by the node", "only with a VLAN" or "no link" where it is so |
| **VLAN** | From 1 to 4094 | Empty takes the whole card |
| **Addresses** | The block, one or several | It may not overlap with another network |
| **Router** | Its address, which no machine may take | Optional |
| **IPv6**, **IPv6 router** | See [IPv6](44-ipv6.md) | Empty is off |
| **Devices of people** | Whether [remote access](45-remote-access.md) reaches it | Off at first |

**About the addresses that the node gives.** New ones come from the second half of the block, so the first half is free for those that you choose. The node keeps the last address of the block for itself, to answer from it. If machines were already on
the network, the page says before the change which address each one will have.

**About the DNS servers.** With names, it is the node that asks those servers whatever is not of this network. A closed network with DNS servers is not closed at all: a program can take data out in the names that it asks for. If that worries you, leave it
empty. Then only the machines of the network are found.

### Of the card of a machine

| Setting | What it is for | Keep in mind |
|---|---|---|
| **Connection** | **NAT**, **Network** or **Bridge** | **Bridge** is for one that you made in the node yourself |
| **Name** | Which network | A network that is no longer there says "(not available)" |
| **Fixed addresses** | The only ones that this card may use | Without them, any of the network that nobody has fixed. If the node gives the addresses, it will give this one |
| **Spoofing protection** | On, the card can only use its own addresses | Off only for a machine that is a router, or that has machines inside |
| **Serving DHCP** | Whether it may give addresses to the others | Blocked, except in the machine that is the DHCP server. Where the node gives them, nobody else can |

A fixed address is worth writing. It keeps other machines from taking it, and the firewall and **Why does this not arrive?** know whose it is.

### The list, and its menu

| What | What it does |
|---|---|
| **State** | **Working**, **Needs attention** with the reason above, or **Not on this node** |
| **Addresses…** | Which address each machine has |
| **Edit…** | The same settings, except the name |
| **Delete…** | Only when no machine uses it |
| **Repair** | Appears with "The node is not as it was decided", when something outside Oxhive changed what it had made. It puts it back |

### Physical cards

| Column | What it says |
|---|---|
| **State** | **Working**, **Waiting** (of a group, in reserve), **No link**, **Off** or **Needs attention** |
| **Speed** | The one agreed with the switch. If a card of 10 Gb/s says 100 Mb/s, suspect the cable |
| **Used by** | The node, a network or a group, and which program of the node keeps it |
| **Traffic** | What goes through now |
| **Errors** | Since the card was found. Hold the pointer over it to see those of late, which are the ones that matter |

### Other nodes, by a tunnel

This makes a **VXLAN** tunnel: the same network on several nodes, made by hand on each one, with the same **Tunnel number**, the **Address of this node** and the list of **Other nodes**. **It is not encrypted**, so use it only on a
cable that you trust. It is there for joining with equipment that speaks VXLAN. Between nodes of Oxhive, use a [network between nodes](42-networks-between-nodes.md), which is encrypted and is defined once.

We tried it with two nodes. This is what has to be the same, and what has to be done twice:

- The name of the network, its number and its addresses are the same on both. Each node has its own **Address of this node** and its own list.
- The tunnel uses UDP port 14789, and not 4789, which is the usual one. Say so to the equipment at the other end.
- **The rules are of each node.** A group only counts the machines that are on that node, so write the rules with addresses, such as `10.87.0.0/24`, and not from a group to another.
- A machine that you move does not take its groups with it. We moved one while it was running, and nobody reached it until we put it in the group on the other node.

Its **MTU** is 1450, because the tunnel takes some room.

### From a program

| Route | What it does |
|---|---|
| `GET /networks` | Everything on this page, with the `revision` |
| `POST /networks/preview` | The steps, the warnings and the risks of a change, without making it |
| `PUT /networks` | Makes it. With `accept_risk` if there are risks |
| `POST /networks/confirm` | Keeps it. **A program has to do it too**, with the `id` of `pending`, or the change is undone within a minute |
| `POST /networks/revert` | Undoes it now |

They are in the [API](../API.md), and changing networks takes the permission "Change networks and the firewall" ([people and roles](50-people-and-roles.md)).

## What goes wrong

| Message | What it means | What to do |
|---|---|---|
| Networks may not use eno1 on this node (eno1 carries the default route). | It is the card of the node. The message ends by saying that whoever manages the node can allow it with `oxhive-net serve --uplinks` | Another card, or a VLAN |
| 10.10.0.0/24 (inside) and 10.10.0.0/25 (x) overlap | Two networks with the same addresses | Choose another block |
| The node only gives addresses on a network that does not leave it, and x does | In a physical network somebody else gives them | Leave it as **By themselves** |
| The gateway 10.51.0.1 is not an address of network x | The router has to be inside the block | Correct one of the two |
| Networks office and x use the same VLAN of eno2 on node node-a | That cable, without a number, is already another network | Use the one that there is, or another VLAN |
| There is no interface eno9 on this node | The card was taken out, or has another name now | Look in **Physical cards** |
| eno3 cannot be part of a group of cards: it is not free on this node | Something else uses it, or keeps it | Beside each card it says who |
| eno2 is kept by netplan, in /etc/netplan, which may take it out of the switch when it starts again | A warning. Another program of the node also manages that card | [Take the card out](#if-the-system-of-the-node-keeps-the-card) of the configuration of that program |
| eno3 is kept by netplan, in /etc/netplan, which would take it out of the group. Take it out of there first | A group cannot be made with it while netplan has it written | [Take it out](#if-the-system-of-the-node-keeps-the-card), without touching the card of the node |
| Network inside has cards of web-1; move them to another one first | It cannot be deleted while it is used | Change those cards |
| The machine is on the network and does not get an address | In a physical network it is the DHCP of that one that answers, if there is any | Look at **Physical cards**, at the VLAN in the switch, and at whether the card is set up inside the machine |
| It reaches nobody | Nobody can be called without a rule | [The firewall](43-firewall.md) shows how to ask, in **Why does this not arrive?** |

## If the service stops

The networks are in the system of the node, not in the service. If `oxhive-net` stops, the machines that run go on talking. Meanwhile no address is given, no name is answered, and no machine with a card on these networks can be started. After a restart of the
node, the service puts everything back.

## Try it

**1.** You make a network of only this node for two machines. They get addresses, and a `ping` from one to the other does not arrive. Is the network broken?

<details><summary>Answer</summary>

No. Nobody can call a machine until a rule says so, not even from the same network. Write a rule with `icmp`, and it arrives. Ask first in **Why does this not arrive?**: it stops at **Arriving**, with "No rule allows it and inbound traffic is denied by default."

</details>

**2.** Your node has a single card, and you want a machine to have an address of the office. What do you do?

<details><summary>Answer</summary>

Oxhive does not give that card whole to a network, because you would lose the node. Buy a second card, which is cheap and separates the machines from the management. Or, if your switch has VLANs, put the network of the machines on one. Or make a bridge in the node by hand, knowing that it is not filtered.

</details>

**3.** Make a network, and close the page as soon as you press **Apply**. Open it again after two minutes. Is the network there?

<details><summary>Answer</summary>

It depends on when you closed it. The page confirms the change about three seconds after making it. If it was closed before, nobody confirmed, and the network is gone. It is the same that happens when a change cuts the way between you and the node.

</details>

## To know more

- [Networks between nodes](42-networks-between-nodes.md), when there is more than one node.
- [The firewall](43-firewall.md), which is what you need next.
- [How the cards of the node are managed](../NETWORKS.md#cards-of-the-node), and beside which other programs it was tried.
- [The module, inside](../../crates/oxhive-net/README.md).
