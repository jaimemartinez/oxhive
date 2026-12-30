//! From the declaration to the state of a node. Pure function: same input, same output.

use crate::error::{Error, Result};
use crate::model::*;
use crate::plan::{Filter, Joined, Link, LinkKind, Mesh, NodeState};
use crate::rules::{Action, Chain, Cond, FORWARD, Line, Ruleset, Talk, Told};
use serde::Serialize;
use std::collections::BTreeMap;

/// Interface of a VM. Unless the port says where it is plugged in, the VM manager must create it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Tap {
    pub vm: String,
    pub network: String,
    pub name: String,
    pub bridge: String,
    pub mtu: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NodeConfig {
    pub state: NodeState,
    pub rules: Ruleset,
    pub taps: Vec<Tap>,
}

const DHCP_REQUEST: Service = Service::Udp(67, 67);
const DHCP_REPLY: Service = Service::Udp(68, 68);
/// Packets per second to everybody, from a card and from another node.
const LOUD_CARD: u32 = 200;
const LOUD_NODE: u32 = 2000;
const DHCP6_REQUEST: Service = Service::Udp(547, 547);
const DHCP6_REPLY: Service = Service::Udp(546, 546);
const NO_IPV6: &str = "this network has no IPv6";
/// All the DHCP servers of the link.
const SERVERS6: std::net::Ipv6Addr = std::net::Ipv6Addr::new(0xff02, 0, 0, 0, 0, 0, 1, 2);
const DNS: Service = Service::Udp(53, 53);
const DEFAULT_DENY: &str = "no rule allows it";
pub(crate) const NO_EXIT: &str = "no rule lets it leave";

pub fn compile(desired: &Desired, node: &str) -> Result<NodeConfig> {
    desired.validate()?;
    let me = desired.nodes.iter().find(|n| n.name == node).ok_or_else(|| {
        Error::invalid(format!("Node {node:?} is not in the declaration"))
    })?;
    let mut nets: Vec<&Network> = desired.networks.iter().filter(|n| n.nodes().contains(&node)).collect();
    nets.sort_by_key(|n| &n.name);

    let mut state = NodeState::default();
    for b in desired.bonds.iter().filter(|b| b.node == node) {
        let l = Link { kind: LinkKind::Bond { mode: b.mode }, mtu: b.mtu(), master: None, up: true, isolated: false, careful: false, peers: Default::default() };
        state.links.insert(b.link(), l);
        state.joined.extend(b.cards.iter().map(|c| (c.clone(), Joined { bond: b.link(), preferred: b.preferred.as_ref() == Some(c) })));
    }
    for n in &nets {
        let mtu = desired.mtu(n);
        let link = |kind: LinkKind, master| Link { careful: kind == LinkKind::Bridge, kind, mtu, master, up: true, isolated: false, peers: Default::default() };
        state.links.insert(n.bridge(), link(LinkKind::Bridge, None));
        if n.giver().is_some() {
            state.links.insert(n.giver_tap(), link(LinkKind::Giver, Some(n.bridge())));
        }
        if n.door().is_some() {
            state.links.insert(n.door_link(), link(LinkKind::Door, Some(n.bridge())));
        }
        if n.front().is_some() {
            state.links.insert(n.front_link(), link(LinkKind::Front, Some(n.bridge())));
        }
        if let Some(s) = n.shared() {
            for p in &s.peers {
                // What comes from a node never goes on to another: there is no way to make a loop.
                let kind = LinkKind::Tunnel { vni: s.vni, remote: p.key.address(), port: TUNNEL_PORT };
                state.links.insert(p.tunnel(&n.name), Link { isolated: true, ..link(kind, Some(n.bridge())) });
                let mesh = state.mesh.get_or_insert_with(|| Mesh { key: Some(s.key), port: s.port, address: Some(s.key.address()), peers: Default::default() });
                let known = mesh.peers.entry(p.key).or_default();
                *known = known.or(p.endpoint);
                let below = state.links.entry(MESH.into()).or_insert_with(|| Link { kind: LinkKind::Mesh, mtu: 1280, master: None, up: true, isolated: false, careful: false, peers: Default::default() });
                below.mtu = below.mtu.max(mtu + TUNNEL_OVERHEAD);
            }
        }
        let Some(uplink) = n.uplink(node) else { continue };
        match &n.kind {
            Kind::Local { .. } | Kind::Shared(_) => {}
            Kind::Vlan { vlan: None, .. } => match state.links.get_mut(&uplink) {
                Some(bond) => bond.master = Some(n.bridge()),
                None => drop(state.attached.insert(uplink, n.bridge())),
            },
            Kind::Vlan { vlan: Some(id), interfaces } => {
                let kind = LinkKind::Vlan { parent: interfaces[node].clone(), id: *id };
                state.links.insert(uplink, link(kind, Some(n.bridge())));
            }
            Kind::Vxlan { vni, nodes } => {
                let kind = LinkKind::Vxlan { vni: *vni, local: me.ip, port: VXLAN_PORT };
                let mut l = link(kind, Some(n.bridge()));
                l.peers = desired.nodes.iter().filter(|m| m.name != node && nodes.contains(&m.name)).map(|m| m.ip).collect();
                state.links.insert(uplink, l);
            }
        }
    }

    // Ports of every VM in these networks are included, whether on this node or not:
    // when a VM moves, its policy is already at the destination.
    let mut ports: Vec<(&Network, &Port)> =
        nets.iter().flat_map(|n| desired.ports.iter().filter(|p| p.network == n.name).map(|p| (*n, p))).collect();
    ports.sort_by_key(|(n, p)| (&n.name, &p.vm));

    for (n, p) in &ports {
        if let Some(plug) = p.plug.as_ref().filter(|x| x.node == node) {
            let kind = if plug.cable { LinkKind::Cable } else { LinkKind::Tap { owner: plug.owner } };
            let l = Link { kind, mtu: desired.mtu(n), master: Some(n.bridge()), up: true, isolated: false, careful: false, peers: Default::default() };
            state.links.insert(p.tap(), l);
        }
    }

    let rules = if nets.is_empty() { Ruleset::default() } else { ruleset(desired, node, &nets, &ports, &state) };
    if !nets.is_empty() {
        state.filter = Some(Filter::from(&rules));
    }
    let taps = ports
        .iter()
        .map(|(n, p)| Tap { vm: p.vm.clone(), network: n.name.clone(), name: p.tap(), bridge: n.bridge(), mtu: desired.mtu(n) })
        .collect();
    Ok(NodeConfig { state, rules, taps })
}

fn slower(p: &Port) -> Option<Line> {
    Some(Line::new(vec![], Action::DropFaster(p.limit?), "over the limit of its card"))
}

/// Where goes what is given to the machines of a network without looking at their rules, because it was
/// decided before: straight to them, but not past the limit of their cards.
fn direct(net: &Network, ports: &[(&Network, &Port)]) -> BTreeMap<String, Option<String>> {
    ports.iter().filter(|(n, _)| n.name == net.name).map(|(_, p)| (p.tap(), p.limit.map(|_| format!("to_{}", p.tap())))).collect()
}

fn ruleset(d: &Desired, node: &str, nets: &[&Network], ports: &[(&Network, &Port)], state: &NodeState) -> Ruleset {
    // Those without it go on as if it did not exist.
    let six = nets.iter().any(|n| n.ipv6.is_some());
    let mut chains = Vec::new();
    let mut inputs = BTreeMap::new();
    let mut outputs = BTreeMap::new();
    let mut chain = |family, name: &str, hook, lines| chains.push(Chain { family, name: name.into(), hook, lines });
    let drop = |conds, note| Line::new(conds, Action::Drop, note);

    for n in nets {
        if let Some(u) = n.uplink(node) {
            inputs.insert(u.clone(), "deliver".to_string());
            outputs.insert(u, None);
        }
    }
    // Those of other nodes have the same protections here, whatever their node lets out.
    let remote: Vec<(&Network, &SharedPeer, Port)> =
        nets.iter().flat_map(|n| n.shared().into_iter().flat_map(|s| &s.peers).flat_map(move |p| p.ports(&n.name).map(move |c| (*n, p, c)))).collect();
    let everyone: Vec<(&Network, &Port)> = ports.iter().copied().chain(remote.iter().map(|(n, _, p)| (*n, p))).collect();
    let mut arriving = BTreeMap::new();
    for (net, p) in ports {
        let mine = format!("mac_{}", p.tap());
        let mut macs: Vec<_> = everyone.iter().filter(|(n, o)| n.name == net.name && o.mac != p.mac).map(|(_, o)| o.mac).chain(net.giver().map(|g| g.0)).chain(net.own_cards().into_iter().map(|c| c.0)).collect();
        macs.sort();
        macs.dedup();
        let lines = match p.any_address {
            false => vec![drop(vec![Cond::MacNot(p.mac)], "spoofed MAC")],
            true if macs.is_empty() => vec![],
            true => vec![drop(vec![Cond::MacIn(macs)], "MAC of another machine")],
        };
        chain("bridge", &mine, None, lines);
        arriving.insert(p.tap(), mine);
    }
    let accept = |conds, note| Line::new(conds, Action::Accept, note);
    for (_, p) in ports {
        if let Some(l) = slower(p) {
            chain("bridge", &format!("to_{}", p.tap()), None, vec![l, accept(vec![], "decided before")]);
        }
    }
    for (net, (mac, ip)) in nets.iter().filter_map(|n| Some((*n, n.giver()?))) {
        let (tap, names) = (net.giver_tap(), net.has_names());
        let (inbound, outbound) = (format!("in_{tap}"), format!("out_{tap}"));
        let go = |conds, note| Line::new(conds, Action::Goto("deliver".into()), note);
        let mut lines = vec![accept(vec![Cond::Arp], "ARP"), accept(vec![Cond::Service(DHCP_REQUEST)], "asks for its address"), drop(vec![], DEFAULT_DENY)];
        if names {
            lines.insert(2, accept(vec![Cond::Service(DNS)], "asks for a name"));
        }
        if net.ipv6.is_some() {
            lines.insert(0, accept(vec![Cond::AsksRouter], "asks which network this is"));
            lines.insert(1, accept(vec![Cond::Ip6, Cond::Service(DHCP6_REQUEST)], "asks for its address"));
        }
        chain("bridge", &inbound, None, lines);
        let mut lines = vec![
            drop(vec![Cond::MacNot(mac)], "not whoever gives the addresses"),
            drop(vec![Cond::Arp, Cond::ArpIpNotIn(vec![ip.into()])], "not its address"),
            go(vec![Cond::Arp], "ARP"),
            go(vec![Cond::Service(DHCP_REPLY)], "an address"),
            drop(vec![], "it only gives addresses"),
        ];
        if names {
            lines.splice(4..4, [drop(vec![Cond::IpNotIn(vec![ip.into()])], "not its address"), go(vec![Cond::Names], "a name")]);
        }
        if net.ipv6.is_some() {
            let own = vec![Cidr6::LINK.of(mac).into()];
            lines.splice(1..1, [drop(vec![Cond::Ip6NotIn(own)], "not its address"), go(vec![Cond::Announces], "which network this is"), go(vec![Cond::Ip6, Cond::Service(DHCP6_REPLY)], "an address")]);
        }
        chain("bridge", &outbound, None, lines);
        inputs.insert(tap.clone(), outbound);
        outputs.insert(tap, Some(inbound));
        for p in net.shared().into_iter().flat_map(|s| &s.peers) {
            let (tunnel, cards) = (p.tunnel(&net.name), remote.iter().filter(|(n, q, _)| n.name == net.name && q.key == p.key).map(|r| &r.2));
            let (from, mine) = (format!("from_{tunnel}"), format!("mac_{tunnel}"));
            let of = |c: &Port| format!("out_{}", c.tap());
            let known: BTreeMap<Mac, String> = cards.clone().map(|c| (c.mac, of(c))).collect();
            let router = cards.clone().find(|c| c.any_address);
            let mut lines = vec![
                Line::new(vec![Cond::Broadcast], Action::DropOver(LOUD_NODE), "too many to everybody"),
                drop(vec![Cond::Service(DHCP_REQUEST)], "each node gives its own addresses"),
                drop(vec![Cond::Service(DHCP_REPLY)], "each node gives its own addresses"),
            ];
            if net.ipv6.is_some() {
                lines.extend([DHCP6_REQUEST, DHCP6_REPLY].map(|s| drop(vec![Cond::Ip6, Cond::Service(s)], "each node gives its own addresses")));
            }
            let macs: Vec<_> = known.keys().copied().collect();
            if !known.is_empty() {
                lines.push(Line::new(vec![], Action::ByMac(known), "by its card"));
            }
            lines.push(match router {
                Some(c) => Line::new(vec![], Action::Goto(of(c)), "through a router of that node"),
                None => drop(vec![], "that node did not say it has this card"),
            });
            chain("bridge", &from, None, lines);
            // Before the switch learns where it is, so that a false one does not divert anything.
            let mut lines = vec![];
            if !macs.is_empty() {
                lines.push(accept(vec![Cond::MacIn(macs)], "a card of that node"));
            }
            match router {
                Some(_) => {
                    let mut others: Vec<_> = everyone.iter().filter(|(n, _)| n.name == net.name).map(|(_, o)| o.mac).chain([mac]).collect();
                    others.sort();
                    others.dedup();
                    lines.push(drop(vec![Cond::MacIn(others)], "a card of another node"));
                }
                None => lines.push(drop(vec![], "that node did not say it has this card")),
            }
            chain("bridge", &mine, None, lines);
            arriving.insert(tunnel.clone(), mine);
            inputs.insert(tunnel.clone(), from);
            outputs.insert(tunnel, Some("to_nodes".into()));
        }
    }
    for (net, (mac, ip)) in nets.iter().filter_map(|n| Some((*n, n.door()?))) {
        let link = net.door_link();
        let (inbound, outbound) = (format!("in_{link}"), format!("out_{link}"));
        chain("bridge", &inbound, None, vec![accept(vec![Cond::Arp], "ARP"), Line::new(vec![], Action::ByState, "replies"), drop(vec![], "nobody calls a device")]);
        let mut lines = vec![
            drop(vec![Cond::MacNot(mac)], "not the door"),
            drop(vec![Cond::Arp, Cond::ArpIpNotIn(vec![ip.into()])], "not its address"),
            drop(vec![Cond::IpNotIn(vec![ip.into()])], "not its address"),
        ];
        if six {
            lines.push(drop(vec![Cond::Ip6], "remote access has no IPv6"));
        }
        // Which device reaches which machine was decided before (`door`). Straight to the machines,
        // so that nobody outside can pass for the door, and never out through the uplink.
        let machines = direct(net, ports);
        if !machines.is_empty() {
            lines.push(Line::new(vec![], Action::ByOutput(machines), "remote access"));
        }
        lines.push(drop(vec![], "only to machines"));
        chain("bridge", &outbound, None, lines);
        inputs.insert(link.clone(), outbound);
        outputs.insert(link, Some(inbound));
    }
    for (net, mac) in nets.iter().filter_map(|n| Some((*n, n.front()?))) {
        let link = net.front_link();
        let (inbound, outbound) = (format!("in_{link}"), format!("out_{link}"));
        let addresses: Vec<Cidr> = net.own_cards().into_iter().filter(|c| c.0 == mac).flat_map(|c| c.1).map(Cidr::from).collect();
        // Who may call each one is looked at where the address is known (`front`).
        let mut lines = vec![accept(vec![Cond::Arp], "ARP"), Line::new(vec![], Action::ByState, "replies")];
        let called: BTreeMap<u16, &str> = net.fronts.iter().map(|f| (f.port, f.name.as_str())).collect();
        lines.extend(called.iter().map(|(p, name)| Line::new(vec![Cond::Service(Service::Tcp(*p, *p))], Action::Accept, &format!("service {name}"))));
        lines.push(drop(vec![], "no service there"));
        chain("bridge", &inbound, None, lines);
        let mut lines = vec![
            drop(vec![Cond::MacNot(mac)], "not the services"),
            drop(vec![Cond::Arp, Cond::ArpIpNotIn(addresses.clone())], "not its address"),
            drop(vec![Cond::IpNotIn(addresses.clone())], "not its address"),
        ];
        if six {
            lines.push(drop(vec![Cond::Ip6], "services have no IPv6"));
        }
        // Straight to the machines, as remote access, but each one looks at what comes in.
        let machines: BTreeMap<_, _> = ports.iter().filter(|(n, _)| n.name == net.name).map(|(_, p)| (p.tap(), Some(format!("in_{}", p.tap())))).collect();
        if !machines.is_empty() {
            lines.push(Line::new(vec![], Action::ByOutput(machines), "to a machine"));
        }
        if let Some(u) = net.uplink(node) {
            // Whoever calls may be outside, and is answered. It never calls there itself: with a
            // machine off, somebody else could have its address.
            lines.extend([accept(vec![Cond::Arp], "ARP"), Line::new(vec![], Action::ByState, "replies")]);
            let (from, mine) = (format!("from_{u}"), format!("mac_{u}"));
            chain("bridge", &mine, None, vec![drop(vec![Cond::MacIn(vec![mac])], "passes for the services")]);
            chain("bridge", &from, None, vec![
                drop(vec![Cond::MacIn(vec![mac])], "passes for the services"),
                drop(vec![Cond::Arp, Cond::ArpIpIn(addresses.clone())], "passes for the services"),
                drop(vec![Cond::IpIn(addresses)], "passes for the services"),
                Line::new(vec![], Action::Goto("deliver".into()), "from the physical network"),
            ]);
            arriving.insert(u.clone(), mine);
            inputs.insert(u, from);
        }
        lines.push(drop(vec![], "only to machines"));
        chain("bridge", &outbound, None, lines);
        inputs.insert(link.clone(), outbound);
        outputs.insert(link, Some(inbound));
    }
    if nets.iter().any(|n| n.shared().is_some_and(|s| !s.peers.is_empty())) {
        let own = |conds| drop(conds, "each node gives its own addresses");
        let mut lines = vec![own(vec![Cond::Service(DHCP_REQUEST)]), own(vec![Cond::Service(DHCP_REPLY)])];
        if nets.iter().any(|n| n.shared().is_some() && n.ipv6.is_some()) {
            lines.extend([DHCP6_REQUEST, DHCP6_REPLY].map(|s| own(vec![Cond::Ip6, Cond::Service(s)])));
        }
        lines.push(accept(vec![], "to another node"));
        chain("bridge", "to_nodes", None, lines);
    }
    for (net, _, p) in &remote {
        chain("bridge", &format!("out_{}", p.tap()), None, leaving(d, net, p, &everyone, six));
    }
    if !arriving.is_empty() {
        chain("bridge", "arriving", Some("prerouting"), vec![Line::new(vec![], Action::ByInput(arriving), "by source")]);
    }
    for (net, p) in ports {
        let (inbound, outbound) = (format!("in_{}", p.tap()), format!("out_{}", p.tap()));
        let mut lines = vec![Line::new(vec![Cond::Arp], Action::Accept, "ARP")];
        match net.ipv6 {
            // Whoever sent it was checked where it came in.
            Some(_) => {
                lines.push(Line::new(vec![Cond::HeardNeighbour], Action::Accept, "neighbours and routers"));
                if p.any_address {
                    lines.push(Line::new(vec![Cond::AsksRouter], Action::Accept, "looks for a router"));
                }
            }
            None if six => lines.push(drop(vec![Cond::Ip6], NO_IPV6)),
            None => {}
        }
        lines.extend([
            Line::new(vec![], Action::ByState, "replies"),
            // The answer does not look like one to the kernel, because the request was a
            // broadcast. No VM can send it without permission.
            Line::new(vec![Cond::Service(DHCP_REPLY)], Action::Accept, "DHCP reply"),
        ]);
        if p.moved.is_some() {
            lines.push(Line::new(vec![Cond::Midway], Action::Accept, "of a connection that came with it"));
        }
        if net.ipv6.is_some() {
            lines.push(Line::new(vec![Cond::Ip6, Cond::Service(DHCP6_REPLY)], Action::Accept, "DHCP reply"));
            if p.dhcp_server {
                lines.push(Line::new(vec![Cond::Ip6, Cond::Service(DHCP6_REQUEST)], Action::Accept, "DHCP request to a server"));
            }
        }
        if p.dhcp_server {
            lines.push(Line::new(vec![Cond::Service(DHCP_REQUEST)], Action::Accept, "DHCP request to a server"));
        }
        lines.extend(allowed(d, net, p));
        lines.push(drop(vec![], DEFAULT_DENY));
        lines.splice(0..0, slower(p));
        chain("bridge", &inbound, None, lines);

        let mut lines = leaving(d, net, p, &everyone, six);
        if net.shared().is_some() {
            lines.insert(0, Line::new(vec![Cond::Broadcast], Action::DropOver(LOUD_CARD), "too many to everybody"));
        }
        lines.splice(0..0, slower(p));
        chain("bridge", &outbound, None, lines);
        inputs.insert(p.tap(), outbound);
        outputs.insert(p.tap(), Some(inbound));
    }

    let mut lines = vec![drop(vec![], "unknown output interface")];
    if !outputs.is_empty() {
        lines.insert(0, Line::new(vec![], Action::ByOutput(outputs), "by destination"));
    }
    chain("bridge", "deliver", None, lines);

    let mut lines = vec![
        Line::new(vec![Cond::ForeignBridge], Action::Accept, "foreign switch"),
        if six { drop(vec![Cond::OtherThanIp], "IP and ARP only") } else { drop(vec![Cond::OtherProtocol], "IPv4 and ARP only") },
        drop(vec![], "unknown input interface"),
    ];
    if !inputs.is_empty() {
        lines.insert(2, Line::new(vec![], Action::ByInput(inputs), "by source"));
    }
    chain("bridge", FORWARD, Some("forward"), lines);
    // The host itself takes no part in the VM networks.
    chain("bridge", "to_host", Some("input"), vec![drop(vec![Cond::FromOurBridge], "from a machine to the host")]);
    chain("bridge", "from_host", Some("output"), vec![drop(vec![Cond::ToOurBridge], "from the host to a machine")]);

    let mut peers: Option<Vec<Cidr>> = None;
    for l in state.links.values().filter(|l| matches!(l.kind, LinkKind::Vxlan { .. })) {
        peers.get_or_insert_default().extend(l.peers.iter().map(|ip| Cidr::from(*ip)));
    }
    if let Some(mut peers) = peers {
        peers.sort();
        peers.dedup();
        let mut conds = vec![Cond::Service(Service::Udp(VXLAN_PORT, VXLAN_PORT))];
        if !peers.is_empty() {
            conds.push(Cond::IpNotIn(peers));
        }
        chain("inet", "tunnel_in", Some("input"), vec![drop(conds, "VXLAN from an unknown node")]);
    }
    if let Some(address) = state.mesh.as_ref().and_then(|m| m.address) {
        let port = |p| Cond::Service(Service::Udp(p, p));
        chain("inet", "nodes_in", Some("input"), vec![
            Line::new(vec![Cond::FromMesh, port(TUNNEL_PORT)], Action::Accept, "networks between nodes"),
            Line::new(vec![Cond::FromMesh, port(PROBE_PORT)], Action::Accept, "whether the nodes hear each other"),
            drop(vec![Cond::FromMesh], "nothing else of this node"),
            drop(vec![Cond::ToMesh(address)], "not encrypted"),
            drop(vec![port(TUNNEL_PORT)], "not encrypted"),
            drop(vec![port(PROBE_PORT)], "not encrypted"),
        ]);
        chain("inet", "nodes_forward", Some("forward"), vec![drop(vec![Cond::FromMesh], "it leads nowhere else"), drop(vec![Cond::OutMesh], "it leads nowhere else")]);
    }
    Ruleset(chains)
}

/// What a port may send. The rules recognise a VM by its MAC, so not even `any_address` lets
/// it use one of another port.
fn leaving(d: &Desired, net: &Network, p: &Port, ports: &[(&Network, &Port)], six: bool) -> Vec<Line> {
    let drop = |conds, note| Line::new(conds, Action::Drop, note);
    let go = |conds, note| Line::new(conds, Action::Goto("deliver".into()), note);
    let others = || ports.iter().filter(|(n, o)| n.name == net.name && o.vm != p.vm && o.mac != p.mac).map(|(_, o)| o);
    let giver = net.giver();
    let node = net.own_cards();
    let mut fixed: Vec<Cidr> = giver.iter().map(|g| g.1).chain(node.iter().flat_map(|c| c.1.iter().copied())).map(Cidr::from).collect();
    fixed.extend(others().flat_map(|o| &o.ips).map(|ip| Cidr::from(*ip)));
    let mut lines = Vec::new();
    if p.any_address {
        let mut macs: Vec<_> = others().map(|o| o.mac).chain(giver.map(|g| g.0)).chain(node.iter().map(|c| c.0)).collect();
        macs.sort();
        macs.dedup();
        if !macs.is_empty() {
            lines.push(drop(vec![Cond::MacIn(macs.clone())], "MAC of another machine"));
            lines.push(drop(vec![Cond::Arp, Cond::ArpMacIn(macs)], "MAC of another machine in ARP"));
        }
    } else {
        lines.push(drop(vec![Cond::MacNot(p.mac)], "spoofed MAC"));
        lines.push(drop(vec![Cond::Arp, Cond::ArpMacNot(p.mac)], "spoofed MAC in ARP"));
        fixed.extend(net.gateway.map(Cidr::from));
    }
    if !p.dhcp_server {
        lines.push(drop(vec![Cond::Service(DHCP_REPLY)], "this machine may not serve DHCP"));
    }
    let mut own: Vec<Cidr> = p.ips.iter().map(|ip| (*ip).into()).collect();
    if own.is_empty() || p.any_address {
        fixed.retain(|c| !own.contains(c));
        fixed.sort();
        fixed.dedup();
        if !fixed.is_empty() {
            lines.push(drop(vec![Cond::Arp, Cond::ArpIpIn(fixed.clone())], "IP of another machine in ARP"));
            lines.push(drop(vec![Cond::IpIn(fixed)], "IP of another machine"));
        }
        own.clone_from(&net.cidrs);
    }
    if !p.any_address {
        own.sort();
        let mut arp = own.clone();
        arp.insert(0, std::net::Ipv4Addr::UNSPECIFIED.into()); // duplicate address probe
        lines.push(drop(vec![Cond::Arp, Cond::ArpIpNotIn(arp)], "spoofed IP in ARP"));
        lines.push(go(vec![Cond::Arp], "ARP"));
        lines.push(go(vec![Cond::DhcpRequest], "DHCP request"));
        lines.push(drop(vec![Cond::IpNotIn(own)], "spoofed IP"));
    }
    match &net.ipv6 {
        Some(s) => lines.extend(leaving6(s, p, &others().map(|o| o.mac).chain(giver.map(|g| g.0)).chain(node.iter().map(|c| c.0)).collect::<Vec<_>>(), net.shared().is_some())),
        None if six => lines.push(drop(vec![Cond::Ip6], NO_IPV6)),
        None => {}
    }
    match exits(d, net, p) {
        None => lines.push(go(vec![], "valid source")),
        Some(rules) => lines.extend(only(d, net, p, &rules, ports)),
    }
    lines
}

/// The rules that say where a card may go. Nothing if there is none for its machine, which is not
/// the same as rules that let it go nowhere.
pub(crate) fn exits<'a>(d: &'a Desired, net: &'a Network, p: &Port) -> Option<Vec<&'a Exit>> {
    let all = net.shared().map_or(&d.exits, |s| &s.exits);
    let mut rules: Vec<_> = all.iter().filter(|r| belongs(d, net, &r.from, p)).collect();
    rules.sort_by_key(|r| &r.name);
    (!rules.is_empty()).then_some(rules)
}

/// Between nodes, machines are known by their cards.
fn belongs(d: &Desired, net: &Network, group: &str, p: &Port) -> bool {
    match net.shared() {
        Some(s) => s.groups.iter().any(|g| g.name == group && g.macs.contains(&p.mac)),
        None => d.group(group).is_some_and(|g| g.vms.contains(&p.vm)),
    }
}

/// What leaves a machine with rules for it. Before this, everything false has been stopped already.
///
/// What it needs to be in the network at all is not up to them: an address, the names that the node
/// gives, and finding its neighbours.
fn only(d: &Desired, net: &Network, p: &Port, rules: &[&Exit], ports: &[(&Network, &Port)]) -> Vec<Line> {
    let go = |conds, note| Line::new(conds, Action::Goto("deliver".into()), note);
    let here = || ports.iter().filter(|(n, _)| n.name == net.name).map(|(_, o)| *o);
    let mut lines = vec![go(vec![Cond::Open], "of an open connection"), go(vec![Cond::WakesUp], "where it is now")];
    if p.any_address {
        lines.extend([go(vec![Cond::Arp], "ARP"), go(vec![Cond::DhcpRequest], "DHCP request")]);
    }
    if here().any(|o| o.moved.is_some()) {
        lines.push(go(vec![Cond::Midway], "of a connection that came with a machine"));
    }
    // To renew it, it asks from its own address.
    let mut renews = vec![Cond::Service(DHCP_REQUEST)];
    if let Some((_, ip)) = net.giver() {
        if net.has_names() {
            lines.push(go(vec![Cond::IpTo(vec![ip.into()]), Cond::Service(DNS)], "asks for a name"));
        }
        renews.insert(0, Cond::IpTo(vec![ip.into(), std::net::Ipv4Addr::BROADCAST.into()]));
    }
    lines.push(go(renews, "DHCP request"));
    if p.dhcp_server {
        lines.push(go(vec![Cond::Service(DHCP_REPLY)], "serves DHCP"));
    }
    if net.ipv6.is_some() {
        if p.any_address {
            lines.push(go(vec![Cond::AnyNeighbour], "neighbours and routers"));
        }
        lines.push(go(vec![Cond::Listens], "what it listens to"));
        lines.push(go(vec![Cond::Ip6To(vec![SERVERS6.into()]), Cond::Service(DHCP6_REQUEST)], "DHCP request"));
        if p.dhcp_server {
            lines.push(go(vec![Cond::Ip6, Cond::Service(DHCP6_REPLY)], "serves DHCP"));
        }
    }
    for r in rules {
        // For IPv4 and for IPv6.
        let (mut four, mut six) = (Vec::new(), Vec::new());
        match &r.to {
            Goal::Nowhere => {}
            Goal::Anywhere => (four, six) = (vec![vec![]], vec![vec![]]),
            Goal::Cidr(c) => four.push(vec![Cond::IpTo(vec![*c])]),
            Goal::Cidr6(c) => six.push(vec![Cond::Ip6To(vec![*c])]),
            // By the card and by the address. By the card alone, a router of the group would be a way to
            // everywhere; by the address alone, another machine could have taken it.
            Goal::Group(g) => {
                let (known, unknown): (Vec<_>, Vec<_>) = here().filter(|o| o.mac != p.mac && o.vm != p.vm && belongs(d, net, g, o)).partition(|o| !o.ips.is_empty());
                let to = |l: &[&Port], mut ips: Vec<Cidr>| {
                    let mut macs: Vec<_> = l.iter().map(|o| o.mac).collect();
                    macs.sort();
                    ips.sort();
                    vec![Cond::MacTo(macs), Cond::IpTo(ips)]
                };
                if !known.is_empty() {
                    four.push(to(&known, known.iter().flat_map(|o| &o.ips).map(|ip| (*ip).into()).collect()));
                }
                if !unknown.is_empty() {
                    four.push(to(&unknown, net.cidrs.clone()));
                }
                if let Some(s) = &net.ipv6 {
                    let mut macs: Vec<_> = known.iter().chain(&unknown).map(|o| o.mac).collect();
                    macs.sort();
                    if !macs.is_empty() {
                        // Between nodes each card has only the ones it was given.
                        let to = if net.shared().is_some() { macs.iter().flat_map(|m| s.of(*m)).map(Cidr6::from).collect() } else { s.blocks() };
                        six.push(vec![Cond::MacTo(macs), Cond::Ip6To(to)]);
                    }
                }
            }
        }
        let line = |mut conds: Vec<Cond>, what| {
            conds.push(what);
            Line { conds, action: Action::Goto("deliver".into()), note: format!("rule {}", r.name), rule: Some(r.name.clone()) }
        };
        for s in &r.services {
            lines.extend(four.iter().map(|c| line(c.clone(), Cond::Service(*s))));
            if net.ipv6.is_none() {
                continue;
            }
            match s {
                Service::Icmp => lines.extend(six.iter().map(|c| line(c.clone(), Cond::Echo6))),
                // Without a condition of its own, the line before is already for both.
                _ if r.to == Goal::Anywhere => {}
                _ => lines.extend(six.iter().map(|c| line(c.clone(), Cond::Service(*s)))),
            }
        }
    }
    lines.push(Line::new(vec![], Action::Drop, NO_EXIT));
    lines
}

/// The same for IPv6, where the neighbours are found with messages that are IPv6 themselves.
///
/// Every card has two addresses that nobody else may use, answer for or say to have. Those that a
/// machine invents, as many do, are only known to be of the network. That is not enough to answer for
/// it before other nodes: with `exact`, in the block of the network it only has the one it was given.
fn leaving6(s: &Six, p: &Port, others: &[Mac], exact: bool) -> Vec<Line> {
    let drop = |conds, note| Line::new(conds, Action::Drop, note);
    let go = |conds, note| Line::new(conds, Action::Goto("deliver".into()), note);
    let mut fixed: Vec<_> = others.iter().flat_map(|m| s.of(*m)).collect();
    if !p.any_address {
        fixed.extend(s.router);
    }
    fixed.retain(|ip| !s.of(p.mac).contains(ip));
    fixed.sort();
    fixed.dedup();
    let nobody = || Cond::Ip6In(vec![std::net::Ipv6Addr::UNSPECIFIED.into()]);
    let mut lines = Vec::new();
    if !p.dhcp_server {
        lines.push(drop(vec![Cond::Ip6, Cond::Service(DHCP6_REPLY)], "this machine may not serve DHCP"));
    }
    if !fixed.is_empty() {
        lines.push(drop(vec![Cond::Ip6In(fixed.iter().map(|ip| (*ip).into()).collect())], "IPv6 of another machine"));
        // Also to ask whether somebody has it as if it were about to take it: its owner would let go.
        lines.push(drop(vec![Cond::AnyOf(Talk::Answers), Cond::AboutIn(fixed.clone())], "answers for another machine"));
        lines.push(drop(vec![nobody(), Cond::AnyOf(Talk::Asks), Cond::AboutIn(fixed)], "claims the IPv6 of another machine"));
    }
    if p.any_address {
        return lines;
    }
    for told in [Told::Nothing, Told::Number] {
        lines.push(go(vec![nobody(), Cond::Neighbour(Talk::Asks, told)], "whether its address is free"));
    }
    lines.push(go(vec![nobody(), Cond::Neighbour(Talk::AsksRouters, Told::Nothing)], "looks for a router"));
    let own = s.cidr.of(p.mac);
    if exact {
        lines.push(drop(vec![Cond::Ip6NotIn(vec![own.into(), Cidr6::LINK])], "not the IPv6 it was given"));
        for told in [Told::Nothing, Told::Card(p.mac)] {
            lines.push(go(vec![Cond::Neighbour(Talk::Answers, told), Cond::AboutIn(vec![own])], "answers for its address"));
        }
        lines.push(drop(vec![Cond::AnyOf(Talk::Answers), Cond::AboutNotIn(vec![Cidr6::LINK])], "answers for another address"));
    } else {
        lines.push(drop(vec![Cond::Ip6NotIn(s.blocks())], "spoofed IPv6"));
    }
    lines.push(drop(vec![Cond::AnyOf(Talk::Answers), Cond::AboutNotIn(s.blocks())], "answers for another network"));
    for told in [Told::Nothing, Told::Card(p.mac)] {
        lines.push(go(vec![Cond::Neighbour(Talk::Answers, told)], "answers a neighbour"));
        lines.push(go(vec![Cond::Neighbour(Talk::Asks, told)], "asks for a neighbour"));
        lines.push(go(vec![Cond::Neighbour(Talk::AsksRouters, told)], "looks for a router"));
    }
    lines.push(drop(vec![Cond::AnyNeighbour], "false neighbour or router"));
    lines
}

/// What the user's rules let into a port.
///
/// The source is recognised by its MAC: within a network it arrives intact even across
/// nodes, and the source port has already prevented forging it.
fn allowed(d: &Desired, net: &Network, to: &Port) -> Vec<Line> {
    if let Some(s) = net.shared() {
        let of = |g: &str| s.groups.iter().find(|x| x.name == g).map(|g| &g.macs);
        let mut rules: Vec<_> = s.rules.iter().filter(|r| of(&r.to).is_some_and(|m| m.contains(&to.mac))).collect();
        rules.sort_by_key(|r| &r.name);
        let from = |r: &Rule| match &r.from {
            Source::Cidr(c) => Some(Cond::IpIn(vec![*c])),
            Source::Cidr6(_) => None,
            Source::Group(g) => Some(of(g)?.iter().copied().filter(|m| *m != to.mac).collect::<Vec<_>>()).filter(|m| !m.is_empty()).map(Cond::MacIn),
        };
        return rules.into_iter().filter_map(|r| Some((r, from(r)?))).flat_map(|(r, from)| lines_of(r, from, net.ipv6.is_some())).collect();
    }
    let has = |g: &str, vm: &str| d.group(g).is_some_and(|g| g.vms.contains(vm));
    let mut rules: Vec<_> = d.rules.iter().filter(|r| has(&r.to, &to.vm)).collect();
    rules.sort_by_key(|r| &r.name);
    let mut out = Vec::new();
    for f in net.fronts.iter().filter(|f| has(&f.to, &to.vm)) {
        let port = f.to_port.unwrap_or(f.port);
        let conds = vec![Cond::MacIn(net.front().into_iter().collect()), Cond::Service(Service::Tcp(port, port))];
        out.push(Line::new(conds, Action::Accept, &format!("service {}", f.name)));
    }
    for r in rules {
        let from = match &r.from {
            Source::Cidr(c) => Cond::IpIn(vec![*c]),
            Source::Cidr6(_) if net.ipv6.is_none() => continue,
            Source::Cidr6(c) => Cond::Ip6In(vec![*c]),
            Source::Group(g) => {
                let mut macs: Vec<_> = d
                    .ports
                    .iter()
                    .filter(|p| p.network == to.network && p.vm != to.vm && has(g, &p.vm))
                    .map(|p| p.mac)
                    .collect();
                if macs.is_empty() {
                    continue;
                }
                macs.sort();
                Cond::MacIn(macs)
            }
        };
        out.extend(lines_of(r, from, net.ipv6.is_some()));
    }
    out
}

/// A ping is not the same protocol in IPv4 and in IPv6; the rest is.
fn lines_of(r: &Rule, from: Cond, six: bool) -> Vec<Line> {
    let only6 = matches!(from, Cond::Ip6In(_));
    let line = |what| Line { conds: vec![from.clone(), what], action: Action::Accept, note: format!("rule {}", r.name), rule: Some(r.name.clone()) };
    let mut out = Vec::new();
    for s in &r.services {
        if !only6 || *s != Service::Icmp {
            out.push(line(Cond::Service(*s)));
        }
        if *s == Service::Icmp && six && !matches!(from, Cond::IpIn(_)) {
            out.push(line(Cond::Echo6));
        }
    }
    out
}
