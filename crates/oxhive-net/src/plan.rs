//! Differences between two states of a node, in an order that never leaves a VM
//! switch unfiltered.

use crate::rules::{RESET, Ruleset};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::net::Ipv4Addr;

/// Mark (alias) of the interfaces created by Oxhive. Without it they are not touched.
pub const ALIAS: &str = "oxhive-net";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LinkKind {
    Bridge,
    Vlan { parent: String, id: u16 },
    Vxlan { vni: u32, local: Ipv4Addr, port: u16 },
    /// Card of a VM. It outlives its program and this one; only `owner` may open it.
    Tap { owner: u32 },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Link {
    pub kind: LinkKind,
    pub mtu: u32,
    pub master: Option<String>,
    pub up: bool,
    /// Nodes to which VXLAN replicates traffic with an unknown destination.
    #[serde(default)]
    pub peers: BTreeSet<Ipv4Addr>,
}

/// Loaded filter. Compared by fingerprint and by the number of rules in each chain;
/// the text is only used to load or restore it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Filter {
    pub fingerprint: String,
    pub counts: BTreeMap<String, usize>,
    pub text: String,
}

impl PartialEq for Filter {
    fn eq(&self, o: &Self) -> bool {
        self.fingerprint == o.fingerprint && self.counts == o.counts
    }
}

impl From<&Ruleset> for Filter {
    fn from(r: &Ruleset) -> Self {
        Filter {
            fingerprint: r.fingerprint(),
            counts: r.0.iter().map(|c| (format!("{}/{}", c.family, c.name), c.lines.len())).collect(),
            text: r.render(),
        }
    }
}

/// The part of the node Oxhive manages; anything foreign is not shown here.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct NodeState {
    pub links: BTreeMap<String, Link>,
    /// Physical interfaces plugged whole into one of our switches.
    pub attached: BTreeMap<String, String>,
    pub filter: Option<Filter>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    Detach { iface: String },
    Delete { name: String },
    LoadFilter(Filter),
    Create { name: String, kind: LinkKind },
    SetMtu { name: String, mtu: u32 },
    SetMaster { name: String, master: Option<String> },
    AddPeer { name: String, peer: Ipv4Addr },
    RemovePeer { name: String, peer: Ipv4Addr },
    SetUp { name: String, up: bool },
    Attach { iface: String, bridge: String },
    RemoveFilter,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tool {
    Ip,
    Bridge,
    Nft,
}

impl Step {
    /// Program and the text it gets on standard input (`-batch -` or `-f -`).
    pub fn command(&self) -> (Tool, String) {
        let ip = |s: String| (Tool::Ip, s + "\n");
        let fdb = |op, name, peer| (Tool::Bridge, format!("fdb {op} 00:00:00:00:00:00 dev {name} dst {peer} self permanent\n"));
        match self {
            Self::Detach { iface } => ip(format!("link set dev {iface} nomaster")),
            Self::Attach { iface, bridge } => ip(format!("link set dev {iface} master {bridge}")),
            Self::Delete { name } => ip(format!("link delete dev {name}")),
            Self::Create { name, kind } => {
                let add = match kind {
                    LinkKind::Bridge => format!("link add name {name} type bridge stp_state 0 mcast_snooping 0 vlan_filtering 0"),
                    LinkKind::Vlan { parent, id } => format!("link add link {parent} name {name} type vlan id {id}"),
                    LinkKind::Vxlan { vni, local, port } => {
                        format!("link add name {name} type vxlan id {vni} local {local} dstport {port}")
                    }
                    LinkKind::Tap { owner } => format!("tuntap add dev {name} mode tap user {owner}"),
                };
                ip(format!("{add}\nlink set dev {name} alias {ALIAS}"))
            }
            Self::SetMtu { name, mtu } => ip(format!("link set dev {name} mtu {mtu}")),
            Self::SetMaster { name, master: Some(m) } => ip(format!("link set dev {name} master {m}")),
            Self::SetMaster { name, master: None } => ip(format!("link set dev {name} nomaster")),
            Self::SetUp { name, up } => ip(format!("link set dev {name} {}", if *up { "up" } else { "down" })),
            Self::AddPeer { name, peer } => fdb("append", name, peer),
            Self::RemovePeer { name, peer } => fdb("delete", name, peer),
            Self::LoadFilter(f) => (Tool::Nft, f.text.clone()),
            Self::RemoveFilter => (Tool::Nft, RESET.into()),
        }
    }

    /// The interface it touches, if it is not the filter.
    pub fn subject(&self) -> Option<&str> {
        match self {
            Self::LoadFilter(_) | Self::RemoveFilter => None,
            Self::Detach { iface: n } | Self::Attach { iface: n, .. } | Self::Delete { name: n } | Self::Create { name: n, .. } => Some(n),
            Self::SetMtu { name: n, .. } | Self::SetMaster { name: n, .. } | Self::SetUp { name: n, .. } => Some(n),
            Self::AddPeer { name: n, .. } | Self::RemovePeer { name: n, .. } => Some(n),
        }
    }

    /// For people.
    pub fn describe(&self) -> String {
        match self {
            Self::Detach { iface } => format!("Disconnect the interface {iface} from its switch"),
            Self::Attach { iface, bridge } => format!("Connect the whole interface {iface} to the switch {bridge}"),
            Self::Delete { name } => format!("Remove {name}"),
            Self::Create { name, kind } => match kind {
                LinkKind::Bridge => format!("Create the switch {name}"),
                LinkKind::Vlan { parent, id } => format!("Create {name}: VLAN {id} of {parent}"),
                LinkKind::Vxlan { vni, local, .. } => format!("Create {name}: tunnel {vni} between nodes, from {local}"),
                LinkKind::Tap { .. } => format!("Create the machine port {name}"),
            },
            Self::SetMtu { name, mtu } => format!("Set the MTU of {name} to {mtu}"),
            Self::SetMaster { name, master: Some(m) } => format!("Connect {name} to {m}"),
            Self::SetMaster { name, master: None } => format!("Disconnect {name}"),
            Self::AddPeer { name, peer } => format!("Reach the node {peer} through {name}"),
            Self::RemovePeer { name, peer } => format!("Stop reaching the node {peer} through {name}"),
            Self::SetUp { name, up } => format!("Bring {name} {}", if *up { "up" } else { "down" }),
            Self::LoadFilter(f) => format!("Load the firewall ({} lines)", f.counts.values().sum::<usize>()),
            Self::RemoveFilter => "Remove the firewall: no networks are left".into(),
        }
    }

    /// Effect of the step on the model, to simulate without touching anything.
    pub fn apply_to(&self, s: &mut NodeState) {
        match self {
            Self::Detach { iface } => {
                s.attached.remove(iface);
            }
            Self::Attach { iface, bridge } => {
                s.attached.insert(iface.clone(), bridge.clone());
            }
            Self::Delete { name } => {
                s.links.remove(name);
                s.attached.retain(|_, b| b != name);
                s.links.values_mut().filter(|l| l.master.as_ref() == Some(name)).for_each(|l| l.master = None);
            }
            Self::Create { name, kind } => {
                let l = Link { kind: kind.clone(), mtu: 0, master: None, up: false, peers: BTreeSet::new() };
                s.links.insert(name.clone(), l);
            }
            Self::LoadFilter(f) => s.filter = Some(f.clone()),
            Self::RemoveFilter => s.filter = None,
            Self::SetMtu { name, .. }
            | Self::SetMaster { name, .. }
            | Self::AddPeer { name, .. }
            | Self::RemovePeer { name, .. }
            | Self::SetUp { name, .. } => {
                let Some(l) = s.links.get_mut(name) else { return };
                match self {
                    Self::SetMtu { mtu, .. } => l.mtu = *mtu,
                    Self::SetMaster { master, .. } => l.master.clone_from(master),
                    Self::AddPeer { peer, .. } => {
                        l.peers.insert(*peer);
                    }
                    Self::RemovePeer { peer, .. } => {
                        l.peers.remove(peer);
                    }
                    Self::SetUp { up, .. } => l.up = *up,
                    _ => {}
                }
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Plan {
    pub steps: Vec<Step>,
    pub warnings: Vec<String>,
}

/// Order: detach and delete leftovers, load the filter, create what is missing. A new
/// switch is born filtered and an old one keeps its filter until it is gone.
pub fn plan(actual: &NodeState, desired: &NodeState) -> Plan {
    let mut steps = Vec::new();
    for (iface, bridge) in &actual.attached {
        if desired.attached.get(iface) != Some(bridge) {
            steps.push(Step::Detach { iface: iface.clone() });
        }
    }
    let is_bridge = |l: &Link| l.kind == LinkKind::Bridge;
    let stale = |name: &String, l: &Link| desired.links.get(name).is_none_or(|d| d.kind != l.kind);
    for bridges in [false, true] {
        for (name, _) in actual.links.iter().filter(|(n, l)| is_bridge(l) == bridges && stale(n, l)) {
            steps.push(Step::Delete { name: name.clone() });
        }
    }
    if let Some(f) = &desired.filter
        && actual.filter.as_ref() != Some(f)
    {
        steps.push(Step::LoadFilter(f.clone()));
    }
    for bridges in [true, false] {
        for (name, want) in desired.links.iter().filter(|(_, l)| is_bridge(l) == bridges) {
            link_steps(name, actual.links.get(name).filter(|l| l.kind == want.kind), want, &mut steps);
        }
    }
    for (iface, bridge) in &desired.attached {
        if actual.attached.get(iface) != Some(bridge) {
            steps.push(Step::Attach { iface: iface.clone(), bridge: bridge.clone() });
        }
    }
    if desired.filter.is_none() && actual.filter.is_some() {
        steps.push(Step::RemoveFilter);
    }

    let vxlan: Vec<_> = desired.links.iter().filter(|(_, l)| matches!(l.kind, LinkKind::Vxlan { .. })).map(|(n, _)| n.as_str()).collect();
    let mut warnings = Vec::new();
    if !vxlan.is_empty() {
        warnings.push(format!(
            "VXLAN is not encrypted: anyone who can listen on the network between nodes will see the traffic of {}. Use a trusted network.",
            vxlan.join(", ")
        ));
    }
    Plan { steps, warnings }
}

fn link_steps(name: &str, have: Option<&Link>, want: &Link, steps: &mut Vec<Step>) {
    let name = || name.to_string();
    if have.is_none() {
        steps.push(Step::Create { name: name(), kind: want.kind.clone() });
    }
    if have.map(|l| l.mtu) != Some(want.mtu) {
        steps.push(Step::SetMtu { name: name(), mtu: want.mtu });
    }
    let none = BTreeSet::new();
    let peers = have.map_or(&none, |l| &l.peers);
    steps.extend(peers.difference(&want.peers).map(|p| Step::RemovePeer { name: name(), peer: *p }));
    steps.extend(want.peers.difference(peers).map(|p| Step::AddPeer { name: name(), peer: *p }));
    if have.and_then(|l| l.master.as_ref()) != want.master.as_ref() {
        steps.push(Step::SetMaster { name: name(), master: want.master.clone() });
    }
    if have.is_some_and(|l| l.up) != want.up {
        steps.push(Step::SetUp { name: name(), up: want.up });
    }
}
