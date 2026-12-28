# oxhive-net

Virtual networks declared by intent: you say which networks exist and who may talk to whom.
Each node's switches, VLANs, VXLAN tunnels and `nftables` filter follow from that, and so
does the explanation of why something gets through or not.

```sh
oxhive-net validate --file example.json
oxhive-net simulate --file example.json --node node-a          # any system
oxhive-net explain  --file example.json web-1 db-1 tcp/5432
oxhive-net plan     --file example.json --node node-a          # Linux, root
oxhive-net apply    --file example.json --node node-a [--dry-run]
oxhive-net serve    --node node-a [--restore] [--supervised] [--vm-user oxhive] [--uplinks eno2]
oxhive-net serve    --node node-a --simulate                   # an imaginary node, any system
```

[`example.json`](example.json) shows the full format.

## Rules

- **Inbound traffic is denied by default**, also between VMs of the same group. Replies pass.
- The machines of a group have to be in `ports`: `apply` and the rest refuse a file with one that is missing, and say
  which. Those of the VM manager (`vm-` and a number) are checked by it.
- `from` is a group or a CIDR. A CIDR covers both outside machines and VMs.
- Everything may leave a machine, until [a rule](#what-may-leave) says what its group may begin.
- A VM can only use its own MAC and IPs; if you declare no IPs, any address of the network
  except the `gateway` and those declared for others. `any_address` lifts it for routers and
  nested VMs, which still cannot use the MACs and IPs of other VMs.
- IPv4 and ARP, and [IPv6](#ipv6) on the networks that say so. **On the others, and with VLAN tags, everything else
  from guests is dropped.**
- DHCP works without rules, but only VMs with `dhcp_server` get the requests and may answer.
  Servers of a physical network may answer too. Only a router (`any_address`) may send router advertisements.
- Oxhive does not route between networks, and the node takes no part in its VMs' networks.

Whoever declares the ports by hand must create each tap with the name and MTU returned by
`plan` and plug it into the given switch. Anything else plugged in is isolated.

### What may leave

```json
"exits": [
  { "name": "web-to-db", "from": "web", "to": { "group": "db" }, "services": ["tcp/5432"] },
  { "name": "web-updates", "from": "web", "to": { "cidr": "192.0.2.0/24" }, "services": ["tcp/443"] },
  { "name": "lab-shut", "from": "lab", "to": "nowhere" }
]
```

`to` is a `group`, a `cidr`, a `cidr6`, `anywhere` or `nowhere`. A machine that no such rule names begins whatever it
wants. **From the first one that names its group, it only begins what its rules say.** Taken out of the group, it is as
free as before.

- What arrives is decided apart. A connection between two machines needs a rule to leave, if there are any for the one
  that calls, and one to get in.
- **Connections that are open go on** when a rule is written, as long as the node remembers them, and so do the answers to
  whoever may call the machine. To cut them, stop the machine or its card.
- These always get out: ARP and the messages between neighbours, asking for an address and renewing it, the names that
  the node gives (`names`), and what a machine says when it wakes up somewhere else. A machine that asks other DNS
  servers needs a rule with `udp/53`, and the change says so before it is made.
- A group is recognised by the card and by the address, so a router that is in it is not a way to everywhere. A member
  without fixed addresses counts with all those of its network. Machines behind a router are written by their addresses.
- A router (`any_address`) with rules for what leaves has them for everything that goes through it.
- For 2 minutes after a machine arrives from another node, TCP packets that look like the middle of a connection get out,
  as they get in, because this node did not see it begin.
- Services are TCP, UDP and ping. With any rule, everything else (GRE, IPsec, multicast that no rule covers) stays in.

The rules are kept beside the declaration in `applied.json`, not in it. **A version from before them reads the file and
does not apply them**: the networks go on working and the machines begin anything again, which is also what its page shows. If
the networks are changed there, the rules are lost.

## IPv6

A network has it if it has a block: `"ipv6": { "cidr": "2001:db8:1::/64", "router": "fe80::1" }`. It is a /64, because
machines make their own address in it. The router is optional, and no machine may take its address.

- Each card owns two addresses, the ones that come from its MAC: that of the network and that of the cable (`fe80::`).
  No other machine may use them, answer for them, or say that they are taken so that their owner lets go of them.
- Neighbours are found with IPv6 messages, so those are read inside. One is only let through if it is of exactly one
  of the known shapes and says the card that really sends it. With something added, or hidden behind another header, it
  is dropped. So are redirections, and routers that nobody declared.
- Rules between groups are the same for both. `icmp` is also the ping of IPv6. A block of addresses is of one or of the
  other (`cidr`, `cidr6`): `0.0.0.0/0` lets in nobody over IPv6.

**What it does not do.** Many systems also use addresses that they invent. They work, but only as addresses of the
network: a hostile neighbour could answer for one of them, as in IPv4 for a machine without a fixed address. The node
never says that it is a router: on a VLAN the one of that network does. `explain` and `follow` also take an address of IPv6, and then answer about IPv6.

**When the node gives the addresses** (`dhcp`, and always [between nodes](../../docs/NETWORKS-IPV6.md)), it also announces
the block and gives each card, by DHCPv6, the address of its MAC. Between nodes that is the only one of the block that is
let through. On any other network without a router, machines only have `fe80::` and what is written in them.

## Who talks to whom

`GET /v1/vm/talks` tells each conversation: who called, whom, which service, and the bytes both ways. Many connections
to the same service are one line.

- **It costs nothing while nobody looks.** The first question makes a table of nftables (`oxhive_look`) that counts, and
  it is deleted a minute after the last one. Others leave accounting on for every connection of the node, or copy packets
  to a program. A process that is killed leaves the table until it starts again.
- The table comes after the filter and decides nothing. What the filter stops is not a conversation, and neither is what
  is sent to everybody. Content is never read.
- Up to 4096 at once of each kind (those who call and those who answer, with IPv4 and IPv6). If there are more, it says so.
- Protocols are read by number, so the system does not need a list of their names (`/etc/protocols`). Nothing else of
  this module does either: its tests run it without those files.
- It needs nftables 1.0.9 or newer (Debian 13 and Ubuntu 24.04 have it). With 1.0.2, that of Ubuntu 22.04, the rest
  works and this answers that it cannot be counted. Reading the port from each packet would work there too, but the
  later fragments of a packet do not carry it, so they would be missing everywhere.
- A machine is known by its card, not by the address it says to have. Whoever is outside only has an address.

What is kept for weeks is another table (`oxhive_seen`), off until it is turned on for a network with `PUT /v1/vm/seen`:
[what was seen in the last weeks](../../docs/TRAFFIC.md#what-was-seen-in-the-last-weeks).

## Addresses and names

A network that does not leave its node (`local`) can have the node give the addresses: `"dhcp": { "names": true, "dns": ["192.0.2.53"] }`.
On the others somebody else already gives them, and two would disagree, so it is refused.

- **An address stays with its card**, also while the machine is off, until the machine is deleted. To choose it, write it
  in the card (`ips`). New ones come from the second half of the block, so the first half is free for those.
- One that somebody chooses for a machine is taken from another that is off, but never from one that is running.
- The node answers at the last address of the block, or at the one before if the router has it, and only to its own
  machines. No machine can answer in its place. It gives addresses and names, and nothing else of the node is reached.
- If machines were already on the network, they can only use the address that they are given from then on. The page says
  which one before the change is made.

With `names`, a machine called `web` on the network `lan` is `web.lan.internal`, the ending that is kept for private
networks. Some systems do not add the ending by themselves: there the whole name is needed.

- `dns` are the servers that **the node** asks, from its own network, for whatever is not of this one. It asks nobody that
  is not written there, not even its own servers. **It is a way out for a closed network**: with names of the outside a
  program can send data to it. Without any server, names of the outside are refused.
- Without `names`, those servers are told to the machines, which ask them on their own.
- Two machines with the same name have none, and there is a warning: otherwise, to call a machine like another would be
  enough to get its visits. A machine called `example.com` is only `example.com.lan.internal`.
- Each machine may have 16 names being asked outside at once, and the network 128. The rest ask again.

**What it does not do.** Only over UDP: an answer that does not fit says so, and there is nobody to ask it to over TCP.
Names are only IPv4, and not signed. While this process is stopped nobody gets an address or a name: what machines
have goes on working. [Networks between nodes](../../docs/NETWORKS.md#addresses) have the same names.

## Ports for the VM manager

With `--vm-user`, this module, the only one with `CAP_NET_ADMIN`, also serves `oxhive-vm`,
which has no privileges:

- It creates a persistent tap for each card, which only that user can open. QEMU opens it
  (`-netdev tap,ifname=…,script=no`) without any capability.
- They talk through a Unix socket (`/run/oxhive-net/vm.sock`). The kernel says which user is
  calling, so there is no secret to keep, and only that user and root are served.
- The socket only has the `/v1/vm/…` routes. The VM manager says which cards its machines have
  and which networks and rules there should be. It cannot choose who opens a tap, touch ports
  declared by hand, or use a physical interface that the node needs, unless it is in `--uplinks`.
- It sends the complete list of cards each time, so either process can restart or crash: the
  next call puts everything right. A tap that a VM has open is never deleted, and it works
  without this process.
- Changes of networks undo themselves unless confirmed, because the VM manager can only confirm
  them if somebody can still reach it.

`oxhive-net` needs read and write access to `/dev/net/tun`, and QEMU too.

## Security and failures

- **VXLAN neither encrypts nor authenticates.** Use it only on a trusted network between
  nodes. The filter drops VXLAN that does not come from another node's IP, but that IP can
  be forged. It uses UDP port 14789.
- [Networks between paired nodes](../../docs/NETWORKS.md) do go encrypted, through WireGuard on UDP
  port 14790 (`--nodes-port`). The private key is `nodes.key` in the data folder; it never leaves it.
- Only these are touched: `oxb-`, `oxv-`, `oxx-` and `oxn-` (groups of cards) interfaces marked `oxhive-net`, `oxw-nodes`,
  `oxp…` and `oxd-…` for the networks between nodes, `oxf-`, `oxg-`, the `oxhive_front` table and the routes of table 14794 for
  [services of several machines](../../docs/FRONT.md), `oxr-`, `oxs-`, `oxw-door`, the `oxhive_door` table and the routes of table 14793 for
  [remote access](../../docs/NETWORKS-ACCESS.md) (UDP port 14794, private key `door.key`), the
  `oxhive_net` tables, and the physical interfaces that you declare in a `vlan` network or a group,
  [unless another program keeps them](../../docs/NETWORKS.md#cards-of-the-node).
- The node is read again after applying. If anything fails, the previous state is restored.
- A `vlan` network without a number attaches the whole physical interface. If that interface
  carries the default route, has an IP or supports another one that does, `--accept-risk` is
  required, and the change undoes itself unless you run `confirm` in time.
- The network lives in the kernel: it keeps working without this process and without quorum.
  After a reboot, put it back with `serve --restore` or `apply`.

A network of the node may have the same block as one that the node reaches by itself: it gives the node no address and no route, so
nothing is cut, and there is a warning that its machines do not reach those computers. The address by which remote access comes in is
the node's own, and so are those of the services of several machines, so one that is that of its router, its DNS server or itself is refused. A declaration that was already like this only
gets the warning.

## API

On `127.0.0.1:8084`. `GET /healthz` needs no token; everything else takes
`Authorization: Bearer <token>`, with the token from the private `token` file in the data
folder (created on first start).

| Route (`POST`) | Body |
|---|---|
| `/v1/plan`, `/v1/simulate` | `{desired}` |
| `/v1/explain` | `{from, to, service, desired?}` |
| `/v1/apply` | `{desired, dry_run?, accept_risk?, confirm_secs?}` |
| `/v1/confirm` | `{id}` |
| `/v1/revert` | — |

The routes of the socket, also here with the token (`{change}` is `{revision, intent}`):

| Route | Body |
|---|---|
| `GET /v1/vm/state` | — |
| `PUT /v1/vm/ports` | `{vms, cards}`, all of them |
| `PUT /v1/vm/outside` | `{cards}`, those on a bridge that somebody made in the node, of the machines that run or are about to: `{vm, mac, bridge}`. Each one gets an interface joined to it, and those of the rest go away. The bridge is never made, changed nor deleted. With `--uplinks`, it has to be in that list |
| `GET /v1/vm/shared` | —. Networks between nodes: public key, problems and who is heard |
| `PUT /v1/vm/shared` | `{networks}`, all of them, with the cards of the other nodes |
| `GET /v1/vm/door` | —. Remote access: public key, open networks, which cards are reached and when each device was last there |
| `GET /v1/vm/fronts` | —. [Services of several machines](../../docs/FRONT.md): where each one is and how its machines are |
| `PUT /v1/vm/door` | `{on, port, range, devices}`, all of them. Whoever is missing is out when it answers |
| `POST /v1/vm/preview` | `{change}`, without the wrapper |
| `POST /v1/vm/change` | `{change, accept_risk?, confirm_secs?}` |
| `POST /v1/vm/explain`, `/confirm`, `/revert` | As above. `explain` counts a change that is not confirmed yet |
| `POST /v1/vm/explain`, `/confirm`, `/revert` | As above |
| `POST /v1/vm/follow` | `{from, to, service}`: [each step](../../docs/TRAFFIC.md) up to the first one that stops it |

## Limitations

- Removing a rule, or writing the first one for what leaves, does not cut connections already established.
- Rules look at addresses and ports. They do not know which program or which site is behind them.
- A manual edit of the filter that keeps the number of rules is not detected.
- Another firewall of the node can stop what crosses it: containers with NAT, remote access and,
  with `br_netfilter` active, the traffic between the VMs of a network. It can also stop what ends in
  it: the services of several machines. `GET /v1/vm/state` says so in
  `crossing`, with the lines that let it through, but it is never changed. If one of its rules asks
  something that is not known here, it says that it may. Rules of `iptables-legacy` are only told to
  be there, since the service may not read them.

  Lines typed in Docker's chain are lost when the node starts again. To keep them, write each one in
  `/etc/systemd/system/docker.service.d/oxhive.conf`, and then `sudo systemctl daemon-reload`:

  ```ini
  [Service]
  ExecStartPost=/bin/sh -c '/usr/sbin/iptables -C DOCKER-USER -i oxc-+ -j ACCEPT 2>/dev/null || /usr/sbin/iptables -I DOCKER-USER -i oxc-+ -j ACCEPT'
  ExecStartPost=/bin/sh -c '/usr/sbin/iptables -C DOCKER-USER -o oxc-+ -j ACCEPT 2>/dev/null || /usr/sbin/iptables -I DOCKER-USER -o oxc-+ -j ACCEPT'
  ```

  Those of `ufw` and firewalld stay by themselves.
- Between two machines by their names, `explain` answers about IPv4. For IPv6, one of the ends has to be an address. A real packet is only looked for in IPv4.
- Except for the networks between paired nodes, each node has its own declaration. VXLAN networks have to be created on each one, and
  groups only cover VMs of the same node; for those of others, write rules from a CIDR.
- Needs kernel 5.3 or later (connection tracking on bridges).

## Tests

`cargo test -p oxhive-net` works on any system and does not touch the network. The tests
with real traffic need Linux and `sudo`:

```sh
sudo apt-get install -y iproute2 nftables iputils-ping tcpdump busybox-static qemu-system-x86
CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER="sudo -n" \
  cargo test -p oxhive-net --test netns --test spans_netns --test cards_netns --test ipv6_netns --test names_netns --test door_netns --test front_netns -- --ignored --test-threads=1
```

They work inside `oxhtest-…`, `oxtest-…`, `oxhcard-…`, `oxhsix-…`, `oxhname-…`, `oxhdoor-…` and `oxhfront-…` network namespaces and delete them when done.
QEMU opens a tap as an unprivileged user. If the kernel
lacks `vxlan`, `geneve`, `wireguard` or `nf_conntrack_bridge`, install `linux-modules-extra-$(uname -r)`.
