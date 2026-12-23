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
oxhive-net serve    --node node-a [--restore] [--supervised]
```

[`example.json`](example.json) shows the full format.

## Rules

- **Inbound traffic is denied by default**, also between VMs of the same group. Replies pass.
- `from` is a group or a CIDR. A CIDR covers both outside machines and VMs.
- Traffic leaving for a physical network is not limited.
- A VM can only use its own MAC and IPs; if you declare no IPs, any address of the network.
- IPv4 and ARP only. **IPv6 and VLAN-tagged frames from guests are dropped.**
- DHCP needs rules: `udp/67` to the server and `udp/68` to the clients.
- Oxhive does not route between networks, and the node takes no part in its VMs' networks.

The VM manager must create each tap with the name and MTU returned by `plan` and plug it
into the given switch. Anything else plugged in is isolated.

## Security and failures

- **VXLAN neither encrypts nor authenticates.** Use it only on a trusted network between
  nodes. The filter drops VXLAN that does not come from another node's IP, but that IP can
  be forged. Encryption (WireGuard) is pending. It uses UDP port 14789.
- Only these are touched: `oxb-`, `oxv-` and `oxx-` interfaces marked `oxhive-net`, the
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

## Limitations

- Removing a rule does not cut connections already established.
- A manual edit of the filter that keeps the number of rules is not detected.
- With `br_netfilter` active (Docker usually enables it), the host's IP firewall also filters
  traffic between VMs. You get a warning, but it is not changed.
- Needs kernel 5.3 or later (connection tracking on bridges).

## Tests

`cargo test -p oxhive-net` works on any system and does not touch the network. The test with
real traffic needs Linux and `sudo`:

```sh
sudo apt-get install -y iproute2 nftables
CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER="sudo -n" \
  cargo test -p oxhive-net --test netns -- --ignored --test-threads=1
```

It works inside `oxhtest-…` network namespaces and deletes them when done. If the kernel
lacks `vxlan` or `nf_conntrack_bridge`, install `linux-modules-extra-$(uname -r)`.
