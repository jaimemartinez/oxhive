# The ideas of networks

[Español](es/40-network-ideas.md)

At the end of this chapter you will be able to read an address such as `192.0.2.20/24`, to say which way a packet takes, and to explain what a VLAN and an
MTU are. You do not need to know anything about networks. If the words machine and node are new to you, read [the ideas](00-ideas.md) first.

The examples were run in web-1, a machine with Ubuntu 24.04. You can type them in any Linux.

## A cable, a switch and a card

Two computers can be joined with a cable. For more than two there is the **switch**: a box where all the cables are plugged in, which takes
each message to the computer that it is for.

The place where the cable goes into the computer is the **network card**. Every card has a number of its own from the factory, the **MAC address**, such as
`52:54:00:10:00:65`. The switch only looks at that number.

A machine has cards too, and the node has a switch made by a program for each network. The machine cannot tell the difference. In web-1 this
command shows the cards, with their MAC addresses:

```sh
ip -br link
```

```text
lo               UNKNOWN        00:00:00:00:00:00 <LOOPBACK,UP,LOWER_UP>
eth0             UP             52:54:00:10:00:65 <BROADCAST,MULTICAST,UP,LOWER_UP>
enp3s0           UP             52:54:00:20:00:65 <BROADCAST,MULTICAST,UP,LOWER_UP>
```

`eth0` and `enp3s0` are its two cards. `lo` is not a card: it is how the machine talks to itself, and its address is always `127.0.0.1`.

What is sent does not travel whole. It is cut into **packets**, small pieces that each say who they are from and who they are for.

## An address

A MAC address says which card it is, but not where it is. For that there is the **IP address**, four numbers from 0 to 255 with dots between them. It has two parts, like a
street and a house number.

![In 192.0.2.20/24 the first three numbers are the network, and the last one is the machine](img/40-address.svg)

What goes after the bar says where the cut is. It is called the **mask**. Each number of the address has 8 bits, so `/24` means that the first three numbers are of the network.
Some programs write the same mask as `255.255.255.0`.

| Mask | Belongs to the network | Addresses for machines | Usual for |
|---|---|---|---|
| `/32` | Everything | 1, that address alone | A rule about a single computer |
| `/28` | Three numbers and a half | 14 | A small network |
| `/24` | Three numbers | 254 | Almost any network |
| `/16` | Two numbers | 65 534 | A whole company, to be cut into smaller ones |

A `/24` has 256 numbers and only 254 are for machines. The first one, `192.0.2.0`, is the name of the network itself. The last one, `192.0.2.255`, is to speak
to all of its machines at once.

A network is written with its first address and its mask: `192.0.2.0/24`. Oxhive calls that a **block**, and the page asks for one in **Addresses**.

### Which addresses may you use?

Addresses of the Internet have an owner. These three blocks have none, and are there for the networks of houses and companies:

- `10.0.0.0/8`, from `10.0.0.0` to `10.255.255.255`
- `172.16.0.0/12`, from `172.16.0.0` to `172.31.255.255`
- `192.168.0.0/16`, from `192.168.0.0` to `192.168.255.255`

They are called **private addresses**. Anybody may use them, and nobody can reach them from the Internet. For a new network take a piece that is not used in your house, in your office, or in
the places from where you will connect. Two networks with the same addresses cannot be joined later without changing one of them.

> **Good to know.** This guide writes `192.0.2.0/24` for the office and `198.51.100.0/24` for the outside world. They are reserved for examples. Put
> your own in their place.

## The way of a packet

web-1 has the address `192.0.2.20/24` and wants to speak to somebody. It first compares the network part of the other address with its own.

![In the same network it calls directly, and for the rest it gives the packet to the router](img/40-path.svg)

- **It is the same.** The other one is on the same switch. web-1 asks aloud "who has 192.0.2.30?", the owner answers with its MAC address, and the packet goes straight there.
- **It is another one.** web-1 cannot reach it by itself. It gives the packet to the **router**, a computer that is on several networks at once and passes packets between them. In
  a house it is the box of the Internet company. Some programs call it **gateway**.

So a machine needs three things to talk to the world: an address, a mask and the address of its router. Look at them in yours:

```sh
ip -br address
ip route
```

```text
lo               UNKNOWN        127.0.0.1/8 ::1/128
eth0             UP             192.0.2.20/24 fe80::5054:ff:fe10:65/64
enp3s0           UP             10.10.0.128/24 metric 100 fe80::5054:ff:fe20:65/64

default via 192.0.2.1 dev eth0 proto static
10.10.0.0/24 dev enp3s0 proto kernel scope link src 10.10.0.128 metric 100
192.0.2.0/24 dev eth0 proto kernel scope link src 192.0.2.20
…
```

web-1 is on two networks, one with each card. In the second list, `default via 192.0.2.1` is the router: whatever is not in the other lines goes there. The addresses that begin
with `fe80::` are of IPv6, which has [its own chapter](44-ipv6.md).

You can ask which way it would take for an address, without sending anything:

```sh
ip route get 10.10.0.129
ip route get 198.51.100.7
```

```text
10.10.0.129 dev enp3s0 src 10.10.0.128 uid 1000
198.51.100.7 via 192.0.2.1 dev eth0 src 192.0.2.20 uid 1000
```

The first one has no `via`: it goes directly, by the card `enp3s0`. The second one goes to the router.

> **Careful.** A machine should have one router, on one of its cards. With two, the answers may leave by the wrong one, and connections fail in ways that are hard to
> understand.

## Who gives the address

There are two ways:

- **By hand.** You write the address, the mask and the router in the machine. It is good for servers, which others have to find always at the same place.
- **By itself.** The machine asks when it starts, and somebody on the network answers with everything it needs. That is **DHCP**. In a house the router does it. In a network of Oxhive
  that does not leave the node, the node can do it.

If two machines have the same address, both work badly, now one and now the other. So never write by hand an address that the DHCP server could give to somebody else.

> **Good to know.** In a network where the node gives the addresses, each machine keeps the same one for as long as it exists, also when it is off.

## Names

Nobody remembers numbers. **DNS** is the service that answers which address a name has. Each machine knows the address of a DNS server and asks it. This asks for the
address of another machine:

```sh
resolvectl query db-1.inside.internal
```

```text
db-1.inside.internal: 10.10.0.129              -- link: enp3s0
```

When "the Internet does not work", it is often only the names. To tell them apart, try an address too. If the address works and the name does not, the DNS server is the problem.

## Ports, and what a connection is

One address can offer many things at once: a web page, a database, a way in to manage it. Each one waits at a **port**, a number from 1 to 65535. The address takes you to the
building, and the port to the door.

| Port | Usually |
|---|---|
| 22 | SSH, to work in a Linux from afar |
| 53 | DNS |
| 80, 443 | Web pages, without and with encryption |
| 3389 | The desktop of a Windows |
| 5432, 3306 | Databases, PostgreSQL and MySQL |

There are two ways to talk to a port. With **TCP** there is first a greeting. Whatever is lost is sent again, and both sides know that the other is there. With **UDP** there is no greeting: each
packet goes on its own and nobody says whether it arrived. Pages, mail and databases use TCP. Names, calls and games usually use UDP. That is why a rule says
`tcp/443` or `udp/53`, and not only a number.

`ping` uses neither of them. It sends an "are you there?" (**ICMP**) which many computers do not answer on purpose. The one of web-1 does not answer either while no rule allows it:

```sh
ping -c 2 -W 1 192.0.2.20
```

```text
2 packets transmitted, 0 received, 100% packet loss, time 1047ms
```

And its web page was working at that moment. **That `ping` fails does not mean that the machine is off.** Which calls get in is decided by [the firewall](43-firewall.md).

## NAT, or many behind one address

Private addresses are of no use on the Internet. When you open a page from home, your router writes its own address on the packet, remembers who asked, and gives you the answer when
it comes back. That is **NAT**.

It has a consequence. Whoever is behind can call outwards, and nobody can call in, because the router does not know which computer an unexpected call is for. To let one in, you tell the
router: "what arrives at port 8443 is for this one". That is to **publish a port**.

A new machine of Oxhive is connected like this, with the node as its router. It is comfortable for trying things, and not enough when others have to reach the machine.

## VLAN: several networks in one cable

An office wants its cameras apart from its computers. It could buy another switch and lay other cables. Or it can use a **VLAN**: the switch writes a number on
each packet, from 1 to 4094, and only mixes those with the same number.

![Through one cable go the office, without a number, and the cameras, with the number 20](img/40-vlan.svg)

The number is put on and taken off by the switches and the node. The cameras and the machines never see it. A computer in the network of the office cannot reach the cameras, unless
a router joins both networks.

In the page of a switch, its manual or an email from whoever manages the network, you will read:

| Word | What it means |
|---|---|
| Untagged | It goes without a number. A normal computer expects this |
| Tagged | It goes with its number. The other end has to know what to do with it: a node, another switch |
| Trunk | A port of the switch that carries several VLANs, tagged. The cable of the node needs one |
| Access port | A port for one VLAN, untagged. For a computer or a camera |

The most frequent mistake is that the switch was not told. The node asks for VLAN 20, the port of the switch does not carry it, and nothing arrives. Nobody gives an error.

## MTU: how large a packet may be

A network card takes packets up to a size, the **MTU**. In almost every network it is 1500 bytes. `ping` can check it. This sends a packet of exactly 1500, and then one more byte:

```sh
ping -M do -c 1 -s 1472 192.0.2.50
ping -M do -c 1 -s 1473 192.0.2.50
```

```text
1480 bytes from 192.0.2.50: icmp_seq=1 ttl=64 time=4.62 ms
…
ping: local error: message too long, mtu=1500
```

The number is 1472 because `ping` and the address take 28 bytes more. `-M do` means "do not cut it in pieces".

You will meet the MTU when a network travels inside another one. A **tunnel** puts each packet inside a larger packet, to encrypt it or to take it to another node. The wrapping also
takes room.

![A tunnel that adds 150 bytes leaves 1350 for the machine, and one of 1500 does not fit](img/40-mtu.svg)

If somebody in the middle believes that 1500 fit and they do not, the large packets are lost. The symptom is strange: `ping` works, you can enter by SSH, and a long list or a web page
hangs half way. **When the small works and the large hangs, think of the MTU.**

Oxhive takes care of this in its own [networks between nodes](42-networks-between-nodes.md): it gives the machines the size that fits, and tries a large packet between the nodes to
see that it does. You have to think of it if you use tunnels of your own, or a network with large packets (**jumbo**, 9000): there every card and every switch of the way has to have the
same size.

## The words, together

| Word | What it is |
|---|---|
| Network card | Where a machine is joined to a network |
| MAC address | The number of a card |
| Switch | What joins the cards of one network |
| Packet | A piece of what is sent, with who it is from and who it is for |
| IP address | Where a machine is: a part for the network and another for itself |
| Mask | Where the address is cut, as `/24` |
| Block | All the addresses of a network, as `192.0.2.0/24` |
| Private address | One that anybody may use inside, and that the Internet does not know |
| Router, gateway | Who passes packets from one network to another |
| DHCP | How a machine is given its address |
| DNS | How a name becomes an address |
| Port | The number of a door inside an address |
| TCP, UDP | The two ways to talk to a port |
| ICMP | What `ping` uses |
| NAT | Many that go out with the address of one |
| VLAN | A numbered network inside a shared cable |
| MTU | The largest packet that a network takes |
| Tunnel | A network that travels inside another |

## What goes wrong

| What you see | What it usually is | How to know |
|---|---|---|
| `Network is unreachable` | The machine has no router | `ip route` has no line with `default` |
| The address begins with `169.254` | It asked for an address and nobody answered | Look at whether somebody gives addresses on that network |
| An address works and its name does not | The DNS server | `resolvectl status` says which one is asked |
| It works at times | Two with the same address | Turn one off and `ping` its address: somebody goes on answering |
| It reaches its own network and nothing else | The router, or the mask | `ip route get` with an address from outside |
| Nothing arrives on a VLAN | The switch does not carry that number to the node | Ask whoever manages the switch whether the port is a trunk with that VLAN |
| Small things work and large ones hang | The MTU | `ping -M do -s 1472` to the other end, and smaller until it answers |

These come from how networks work in general, not from messages of Oxhive. In the trial for this chapter we only saw the case of the MTU.

## Try it

**1.** A machine has `192.0.2.20/24`. Which of these does it reach without a router: `192.0.2.200`, `192.0.3.20`, `198.51.100.20`?

<details><summary>Answer</summary>

Only `192.0.2.200`. With `/24` the first three numbers have to be the same. The third number of `192.0.3.20` is 3, so it is another network.

</details>

**2.** You need a network for 40 machines that will never be more than 100. The office uses `192.168.50.0/24`. Which block do you choose?

<details><summary>Answer</summary>

Any private `/24` that is not in use, such as `10.10.0.0/24`. It has 254 addresses, more than enough, and it is easy to read. Not `192.168.50.0/24`: it is the one of the office, and
then nobody could tell which of the two an address is of.

</details>

**3.** The cameras are on VLAN 20. A program in the office has to see them. What is missing, and where would you decide what may pass?

<details><summary>Answer</summary>

A router with one foot in each network, because VLANs do not see each other. What may pass is decided there. The other way is to give a machine two cards, one on each network, and
let the program run in it. That is what the shop does with its database in [the firewall](43-firewall.md).

</details>

## To know more

- [Networks of a node](41-networks-of-a-node.md): make one, and take it to a VLAN.
- [Find a fault](80-find-a-fault.md): the same questions, as a tree.
- All the words of the guide are in [91-words.md](91-words.md).
