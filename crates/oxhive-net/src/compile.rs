//! From the declaration to the state of a node. Pure function: same input, same output.

use crate::error::{Error, Result};
use crate::model::*;
use crate::plan::{Filter, Link, LinkKind, NodeState};
use crate::rules::{Action, Chain, Cond, FORWARD, Line, Ruleset};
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
const DEFAULT_DENY: &str = "no rule allows it";

pub fn compile(desired: &Desired, node: &str) -> Result<NodeConfig> {
    desired.validate()?;
    let me = desired.nodes.iter().find(|n| n.name == node).ok_or_else(|| {
        Error::invalid(format!("Node {node:?} is not in the declaration"))
    })?;
    let mut nets: Vec<&Network> = desired.networks.iter().filter(|n| n.nodes().contains(&node)).collect();
    nets.sort_by_key(|n| &n.name);

    let mut state = NodeState::default();
    for n in &nets {
        let mtu = desired.mtu(n);
        let link = |kind, master| Link { kind, mtu, master, up: true, peers: Default::default() };
        state.links.insert(n.bridge(), link(LinkKind::Bridge, None));
        let Some(uplink) = n.uplink(node) else { continue };
        match &n.kind {
            Kind::Local { .. } => {}
            Kind::Vlan { vlan: None, .. } => {
                state.attached.insert(uplink, n.bridge());
            }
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
            let kind = LinkKind::Tap { owner: plug.owner };
            let l = Link { kind, mtu: desired.mtu(n), master: Some(n.bridge()), up: true, peers: Default::default() };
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

fn ruleset(d: &Desired, node: &str, nets: &[&Network], ports: &[(&Network, &Port)], state: &NodeState) -> Ruleset {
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
    for (net, p) in ports {
        let (inbound, outbound) = (format!("in_{}", p.tap()), format!("out_{}", p.tap()));
        let mut lines = vec![
            Line::new(vec![Cond::Arp], Action::Accept, "ARP"),
            Line::new(vec![], Action::ByState, "replies"),
            // The answer does not look like one to the kernel, because the request was a
            // broadcast. No VM can send it without permission.
            Line::new(vec![Cond::Service(DHCP_REPLY)], Action::Accept, "DHCP reply"),
        ];
        if p.dhcp_server {
            lines.push(Line::new(vec![Cond::Service(DHCP_REQUEST)], Action::Accept, "DHCP request to a server"));
        }
        lines.extend(allowed(d, p));
        lines.push(drop(vec![], DEFAULT_DENY));
        chain("bridge", &inbound, None, lines);

        chain("bridge", &outbound, None, leaving(net, p, ports));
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
        drop(vec![Cond::OtherProtocol], "IPv4 and ARP only"),
        drop(vec![], "unknown input interface"),
    ];
    if !inputs.is_empty() {
        lines.insert(2, Line::new(vec![], Action::ByInput(inputs), "by source"));
    }
    chain("bridge", FORWARD, Some("forward"), lines);
    // The host itself takes no part in the VM networks.
    chain("bridge", "to_host", Some("input"), vec![drop(vec![Cond::FromOurBridge], "from a VM to the host")]);
    chain("bridge", "from_host", Some("output"), vec![drop(vec![Cond::ToOurBridge], "from the host to a VM")]);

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
    Ruleset(chains)
}

/// What a port may send. The rules recognise a VM by its MAC, so not even `any_address` lets
/// it use one of another port.
fn leaving(net: &Network, p: &Port, ports: &[(&Network, &Port)]) -> Vec<Line> {
    let drop = |conds, note| Line::new(conds, Action::Drop, note);
    let go = |conds, note| Line::new(conds, Action::Goto("deliver".into()), note);
    let others = || ports.iter().filter(|(n, o)| n.name == net.name && o.vm != p.vm).map(|(_, o)| o);
    let mut fixed: Vec<Cidr> = others().flat_map(|o| &o.ips).map(|ip| (*ip).into()).collect();
    let mut lines = Vec::new();
    if p.any_address {
        let mut macs: Vec<_> = others().map(|o| o.mac).collect();
        macs.sort();
        if !macs.is_empty() {
            lines.push(drop(vec![Cond::MacIn(macs.clone())], "MAC of another VM"));
            lines.push(drop(vec![Cond::Arp, Cond::ArpMacIn(macs)], "MAC of another VM in ARP"));
        }
    } else {
        lines.push(drop(vec![Cond::MacNot(p.mac)], "spoofed MAC"));
        lines.push(drop(vec![Cond::Arp, Cond::ArpMacNot(p.mac)], "spoofed MAC in ARP"));
        fixed.extend(net.gateway.map(Cidr::from));
    }
    if !p.dhcp_server {
        lines.push(drop(vec![Cond::Service(DHCP_REPLY)], "this VM may not serve DHCP"));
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
    lines.push(go(vec![], "valid source"));
    lines
}

/// What the user's rules let into a port.
///
/// The source is recognised by its MAC: within a network it arrives intact even across
/// nodes, and the source port has already prevented forging it.
fn allowed(d: &Desired, to: &Port) -> Vec<Line> {
    let has = |g: &str, vm: &str| d.group(g).is_some_and(|g| g.vms.contains(vm));
    let mut rules: Vec<_> = d.rules.iter().filter(|r| has(&r.to, &to.vm)).collect();
    rules.sort_by_key(|r| &r.name);
    let mut out = Vec::new();
    for r in rules {
        let from = match &r.from {
            Source::Cidr(c) => Cond::IpIn(vec![*c]),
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
        for s in &r.services {
            out.push(Line {
                conds: vec![from.clone(), Cond::Service(*s)],
                action: Action::Accept,
                note: format!("rule {}", r.name),
                rule: Some(r.name.clone()),
            });
        }
    }
    out
}
