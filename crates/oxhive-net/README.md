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
- `from` is a group or a CIDR. A CIDR covers both outside machines and VMs.
- Traffic leaving for a physical network is not limited.
- A VM can only use its own MAC and IPs; if you declare no IPs, any address of the network
  except the `gateway` and those declared for others. `any_address` lifts it for routers and
  nested VMs, which still cannot use the MACs and IPs of other VMs.
- IPv4 and ARP only. **IPv6 and VLAN-tagged frames from guests are dropped.**
- DHCP works without rules, but only VMs with `dhcp_server` get the requests and may answer.
  Servers of a physical network may answer too. Router advertisements are IPv6: always dropped.
- Oxhive does not route between networks, and the node takes no part in its VMs' networks.

Whoever declares the ports by hand must create each tap with the name and MTU returned by
`plan` and plug it into the given switch. Anything else plugged in is isolated.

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
- Only these are touched: `oxb-`, `oxv-` and `oxx-` interfaces marked `oxhive-net`, `oxw-nodes`,
  `oxp…` and `oxd-…` for the networks between nodes, the
  `oxhive_net` tables, and the physical interface you declare in a `vlan` network.
- The node is read again after applying. If anything fails, the previous state is restored.
- A `vlan` network without a number attaches the whole physical interface. If that interface
  carries the default route, has an IP or supports another one that does, `--accept-risk` is
  required, and the change undoes itself unless you run `confirm` in time.
- The network lives in the kernel: it keeps working without this process and without quorum.
  After a reboot, put it back with `serve --restore` or `apply`.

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
| `GET /v1/vm/shared` | —. Networks between nodes: public key, problems and who is heard |
| `PUT /v1/vm/shared` | `{networks}`, all of them, with the cards of the other nodes |
| `POST /v1/vm/preview` | `{change}`, without the wrapper |
| `POST /v1/vm/change` | `{change, accept_risk?, confirm_secs?}` |
| `POST /v1/vm/explain`, `/confirm`, `/revert` | As above |

## Limitations

- Removing a rule does not cut connections already established.
- A manual edit of the filter that keeps the number of rules is not detected.
- With `br_netfilter` active (Docker usually enables it), the host's IP firewall also filters
  traffic between VMs. You get a warning, but it is not changed.
- Except for the networks between paired nodes, each node has its own declaration. VXLAN networks have to be created on each one, and
  groups only cover VMs of the same node; for those of others, write rules from a CIDR.
- Needs kernel 5.3 or later (connection tracking on bridges).

## Tests

`cargo test -p oxhive-net` works on any system and does not touch the network. The tests
with real traffic need Linux and `sudo`:

```sh
sudo apt-get install -y iproute2 nftables
CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER="sudo -n" \
  cargo test -p oxhive-net --test netns --test spans_netns -- --ignored --test-threads=1
```

They work inside `oxhtest-…` and `oxtest-…` network namespaces and delete them when done. With
`qemu-system-x86_64` installed, QEMU also opens a tap as an unprivileged user. If the kernel
lacks `vxlan`, `geneve`, `wireguard` or `nf_conntrack_bridge`, install `linux-modules-extra-$(uname -r)`.
