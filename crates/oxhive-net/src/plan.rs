//! Differences between two states of a node, in an order that never leaves a VM
//! switch unfiltered.

use crate::model::{BondMode, DOOR, DOOR_FAR, FRONT, FRONT_FAR, Key, MESH};
use crate::rules::{RESET, Ruleset};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};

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
    /// Card of a container: a cable whose other end goes into it, and that ends with it.
    Cable,
    /// WireGuard interface; the rest of it is in `Mesh`.
    Mesh,
    /// Geneve tunnel to a node, inside the encrypted interface.
    Tunnel { vni: u32, remote: Ipv6Addr, port: u16 },
    /// Port of this program in a switch.
    Giver,
    /// Cable between a switch and the node, only for the devices of people. The rest is in `door`.
    Door,
    /// The same for whoever shares the services. The rest is in `front`.
    Front,
    /// Several cards as one; which ones is in `NodeState::joined`.
    Bond { mode: BondMode },
}

impl LinkKind {
    /// Whatever stands on another one is made after it and goes away before it.
    pub(crate) fn floor(&self) -> u8 {
        match self {
            Self::Bridge => 0,
            Self::Bond { .. } => 1,
            _ => 2,
        }
    }
}

/// Who may speak through the encrypted interface. Without the private key, which is only read when
/// it goes to the kernel.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Mesh {
    pub key: Option<Key>,
    pub port: u16,
    pub address: Option<Ipv6Addr>,
    pub peers: BTreeMap<Key, Option<SocketAddr>>,
}

/// Where a node is, the kernel learns by itself when it changes.
impl PartialEq for Mesh {
    fn eq(&self, o: &Self) -> bool {
        (self.key, self.port, self.address) == (o.key, o.port, o.address) && self.peers.keys().eq(o.peers.keys())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Link {
    pub kind: LinkKind,
    pub mtu: u32,
    pub master: Option<String>,
    pub up: bool,
    /// What enters through it does not leave through another that also is.
    #[serde(default)]
    pub isolated: bool,
    /// A switch that learns where a card is only from what goes through its rules, and not from what it keeps for itself.
    #[serde(default)]
    pub careful: bool,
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

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Joined {
    pub bond: String,
    /// It works whenever it can.
    #[serde(default)]
    pub preferred: bool,
}

/// The part of the node Oxhive manages; anything foreign is not shown here.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct NodeState {
    pub links: BTreeMap<String, Link>,
    /// Physical interfaces plugged whole into one of our switches.
    pub attached: BTreeMap<String, String>,
    /// Cards that are part of one of our bonds.
    #[serde(default)]
    pub joined: BTreeMap<String, Joined>,
    /// Whether a card is turned on. In what is wanted, only those that have to change.
    #[serde(default)]
    pub cards: BTreeMap<String, bool>,
    pub filter: Option<Filter>,
    #[serde(default)]
    pub mesh: Option<Mesh>,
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
    Isolate { name: String, on: bool },
    Careful { name: String },
    MeshKey { key: Key, port: u16 },
    MeshAddress { address: Ipv6Addr },
    MeshPeer { key: Key, endpoint: Option<SocketAddr> },
    MeshForget { key: Key },
    Attach { iface: String, bridge: String },
    /// Turns a card on or off. On, the node takes no address there by itself.
    Turn { iface: String, on: bool },
    Join { iface: String, bond: String },
    /// Left turned on, as it was found or so that it can be used for something else.
    Leave { iface: String },
    Prefer { bond: String, card: Option<String> },
    RemoveFilter,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tool {
    Ip,
    Bridge,
    Nft,
    /// Goes to the kernel without any program: the private key would be seen on the way.
    WireGuard,
    /// Written in a file of the kernel, because no program can do it.
    Kernel,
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
            Self::Turn { iface, on } => ip(format!("link set dev {iface} {}", if *on { "up" } else { "down" })),
            // The kernel only takes a card that is turned off, and turns it on.
            Self::Join { iface, bond } => ip(format!("link set dev {iface} down\nlink set dev {iface} master {bond}")),
            Self::Leave { iface } => ip(format!("link set dev {iface} nomaster\nlink set dev {iface} up")),
            Self::Prefer { bond, card } => (Tool::Kernel, format!("# {bond}: preferred card {}\n", card.as_deref().unwrap_or("none"))),
            Self::Create { name, kind } => {
                let add = match kind {
                    LinkKind::Bridge => format!("link add name {name} type bridge stp_state 0 mcast_snooping 0 vlan_filtering 0 no_linklocal_learn 1"),
                    LinkKind::Vlan { parent, id } => format!("link add link {parent} name {name} type vlan id {id}"),
                    LinkKind::Vxlan { vni, local, port } => {
                        format!("link add name {name} type vxlan id {vni} local {local} dstport {port}")
                    }
                    LinkKind::Bond { mode: BondMode::Backup } => format!("link add name {name} type bond mode active-backup miimon 100"),
                    LinkKind::Bond { mode: BondMode::Lacp } => {
                        format!("link add name {name} type bond mode 802.3ad miimon 100 lacp_rate fast xmit_hash_policy layer3+4")
                    }
                    LinkKind::Giver => format!("tuntap add dev {name} mode tap user 0"),
                    LinkKind::Mesh => format!("link add name {name} type wireguard"),
                    LinkKind::Tunnel { vni, remote, port } => format!("link add name {name} type geneve id {vni} remote {remote} dstport {port}"),
                    LinkKind::Tap { owner } => format!("tuntap add dev {name} mode tap user {owner}"),
                    LinkKind::Cable => format!("link add dev {name} type veth peer name {}", crate::model::far_end(name)),
                    LinkKind::Door => format!("link add dev {name} type veth peer name {}", name.replacen(DOOR, DOOR_FAR, 1)),
                    LinkKind::Front => format!("link add dev {name} type veth peer name {}", name.replacen(FRONT, FRONT_FAR, 1)),
                };
                ip(format!("{add}\nlink set dev {name} alias {ALIAS}"))
            }
            Self::SetMtu { name, mtu } => ip(format!("link set dev {name} mtu {mtu}")),
            Self::SetMaster { name, master: Some(m) } => ip(format!("link set dev {name} master {m}")),
            Self::SetMaster { name, master: None } => ip(format!("link set dev {name} nomaster")),
            Self::SetUp { name, up } => ip(format!("link set dev {name} {}", if *up { "up" } else { "down" })),
            Self::Isolate { name, on } => ip(format!("link set dev {name} type bridge_slave isolated {}", if *on { "on" } else { "off" })),
            Self::Careful { name } => ip(format!("link set dev {name} type bridge no_linklocal_learn 1")),
            Self::MeshAddress { address } => ip(format!("addr replace {address}/32 dev {MESH} nodad")),
            Self::MeshKey { key, port } => (Tool::WireGuard, format!("# {MESH}: key {key}, port {port}\n")),
            Self::MeshPeer { key, endpoint } => (Tool::WireGuard, format!("# {MESH}: node {key} at {}\n", endpoint.map_or("unknown".into(), |e| e.to_string()))),
            Self::MeshForget { key } => (Tool::WireGuard, format!("# {MESH}: without node {key}\n")),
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
            Self::Turn { iface: n, .. } | Self::Join { iface: n, .. } | Self::Leave { iface: n } | Self::Prefer { bond: n, .. } => Some(n),
            Self::Detach { iface: n } | Self::Attach { iface: n, .. } | Self::Delete { name: n } | Self::Create { name: n, .. } => Some(n),
            Self::SetMtu { name: n, .. } | Self::SetMaster { name: n, .. } | Self::SetUp { name: n, .. } => Some(n),
            Self::AddPeer { name: n, .. } | Self::RemovePeer { name: n, .. } | Self::Isolate { name: n, .. } | Self::Careful { name: n } => Some(n),
            Self::MeshKey { .. } | Self::MeshAddress { .. } | Self::MeshPeer { .. } | Self::MeshForget { .. } => Some(MESH),
        }
    }

    /// For people.
    pub fn describe(&self) -> String {
        match self {
            Self::Detach { iface } => format!("Disconnect the interface {iface} from its switch"),
            Self::Attach { iface, bridge } => format!("Connect the whole interface {iface} to the switch {bridge}"),
            Self::Delete { name } => format!("Remove {name}"),
            Self::Turn { iface, on: true } => format!("Turn on the card {iface}, without an address for the node on it"),
            Self::Turn { iface, on: false } => format!("Turn off the card {iface}"),
            Self::Join { iface, bond } => format!("Put the card {iface} in the group {bond}"),
            Self::Leave { iface } => format!("Take the card {iface} out of its group"),
            Self::Prefer { bond, card: Some(c) } => format!("Prefer {c} in the group {bond}"),
            Self::Prefer { bond, card: None } => format!("Prefer no card in the group {bond}"),
            Self::Create { name, kind } => match kind {
                LinkKind::Bridge => format!("Create the switch {name}"),
                LinkKind::Vlan { parent, id } => format!("Create {name}: VLAN {id} of {parent}"),
                LinkKind::Vxlan { vni, local, .. } => format!("Create {name}: tunnel {vni} between nodes, from {local}"),
                LinkKind::Bond { mode: BondMode::Backup } => format!("Create {name}, a group of cards where one works and the others wait"),
                LinkKind::Bond { mode: BondMode::Lacp } => format!("Create {name}, a group of cards that work at once (LACP)"),
                LinkKind::Tap { .. } | LinkKind::Cable => format!("Create the machine port {name}"),
                LinkKind::Door => format!("Create {name}, where remote access comes in"),
                LinkKind::Front => format!("Create {name}, where the services of several machines answer"),
                LinkKind::Giver => format!("Create {name}, where addresses are given"),
                LinkKind::Mesh => format!("Create {name}, the encrypted interface between nodes"),
                LinkKind::Tunnel { .. } => format!("Create {name}: encrypted tunnel to another node"),
            },
            Self::SetMtu { name, mtu } => format!("Set the MTU of {name} to {mtu}"),
            Self::SetMaster { name, master: Some(m) } => format!("Connect {name} to {m}"),
            Self::SetMaster { name, master: None } => format!("Disconnect {name}"),
            Self::AddPeer { name, peer } => format!("Reach the node {peer} through {name}"),
            Self::RemovePeer { name, peer } => format!("Stop reaching the node {peer} through {name}"),
            Self::Isolate { name, on } => format!("Keep {name} {} the other tunnels", if *on { "apart from" } else { "together with" }),
            Self::Careful { name } => format!("Let the switch {name} learn only from what its rules look at"),
            Self::MeshKey { port, .. } => format!("Listen to the other nodes at UDP port {port}"),
            Self::MeshAddress { address } => format!("Give {MESH} the address {address}"),
            Self::MeshPeer { key, .. } => format!("Let the node with key {:.8} in", key.to_string()),
            Self::MeshForget { key } => format!("Shut the node with key {:.8} out", key.to_string()),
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
                if s.links.remove(name).is_some_and(|l| l.kind == LinkKind::Mesh) {
                    s.mesh = None;
                }
                s.attached.retain(|_, b| b != name);
                s.joined.retain(|_, j| j.bond != *name);
                // The kernel takes its VLANs with it.
                s.links.retain(|_, l| !matches!(&l.kind, LinkKind::Vlan { parent, .. } if parent == name));
                s.links.values_mut().filter(|l| l.master.as_ref() == Some(name)).for_each(|l| l.master = None);
            }
            Self::Create { name, kind } => {
                let l = Link { kind: kind.clone(), mtu: 0, master: None, up: false, isolated: false, careful: *kind == LinkKind::Bridge, peers: BTreeSet::new() };
                s.links.insert(name.clone(), l);
                if *kind == LinkKind::Mesh {
                    s.mesh = Some(Mesh::default());
                }
            }
            Self::Turn { iface, on } => drop(s.cards.insert(iface.clone(), *on)),
            Self::Join { iface, bond } => {
                s.joined.insert(iface.clone(), Joined { bond: bond.clone(), preferred: false });
                s.cards.insert(iface.clone(), true);
            }
            Self::Leave { iface } => {
                s.joined.remove(iface);
                s.cards.insert(iface.clone(), true);
            }
            Self::Prefer { bond, card } => s.joined.iter_mut().filter(|(_, j)| j.bond == *bond).for_each(|(n, j)| j.preferred = Some(n) == card.as_ref()),
            Self::LoadFilter(f) => s.filter = Some(f.clone()),
            Self::RemoveFilter => s.filter = None,
            Self::MeshKey { .. } | Self::MeshAddress { .. } | Self::MeshPeer { .. } | Self::MeshForget { .. } => {
                let Some(m) = &mut s.mesh else { return };
                match self {
                    Self::MeshKey { key, port } => (m.key, m.port) = (Some(*key), *port),
                    Self::MeshAddress { address } => m.address = Some(*address),
                    Self::MeshPeer { key, endpoint } => drop(m.peers.insert(*key, *endpoint)),
                    Self::MeshForget { key } => drop(m.peers.remove(key)),
                    _ => {}
                }
            }
            Self::SetMtu { name, .. }
            | Self::SetMaster { name, .. }
            | Self::AddPeer { name, .. }
            | Self::RemovePeer { name, .. }
            | Self::Isolate { name, .. }
            | Self::Careful { name }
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
                    Self::Isolate { on, .. } => l.isolated = *on,
                    Self::Careful { .. } => l.careful = true,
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
    let changed = |name: &String, l: &Link| desired.links.get(name).is_none_or(|d| d.kind != l.kind);
    // What stands on a bond goes with it, and has to be made again.
    let stale = |name: &String, l: &Link| changed(name, l) || matches!(&l.kind, LinkKind::Vlan { parent, .. } if actual.links.get(parent).is_some_and(|p| changed(parent, p)));
    let joined = |iface: &String, j: &Joined| desired.joined.get(iface).is_some_and(|w| w.bond == j.bond) && !actual.links.get(&j.bond).is_none_or(|l| stale(&j.bond, l));
    for (iface, _) in actual.joined.iter().filter(|(i, j)| !joined(i, j)) {
        steps.push(Step::Leave { iface: iface.clone() });
    }
    for floor in [2, 1, 0] {
        for (name, _) in actual.links.iter().filter(|(n, l)| l.kind.floor() == floor && stale(n, l)) {
            steps.push(Step::Delete { name: name.clone() });
        }
    }
    if let Some(f) = &desired.filter
        && actual.filter.as_ref() != Some(f)
    {
        steps.push(Step::LoadFilter(f.clone()));
    }
    let turn = |way: bool| {
        let cards = desired.cards.iter().filter(move |(i, on)| **on == way && actual.cards.get(*i) != Some(*on));
        cards.map(|(i, on)| Step::Turn { iface: i.clone(), on: *on })
    };
    steps.extend(turn(true));
    for floor in [0, 1, 2] {
        for (name, want) in desired.links.iter().filter(|(_, l)| l.kind.floor() == floor) {
            link_steps(name, actual.links.get(name).filter(|l| !stale(name, l)), want, &mut steps);
        }
    }
    for (iface, j) in &desired.joined {
        if !actual.joined.get(iface).is_some_and(|a| joined(iface, a)) {
            steps.push(Step::Join { iface: iface.clone(), bond: j.bond.clone() });
        }
    }
    let preferred = |s: &NodeState, bond: &String| s.joined.iter().find(|(_, j)| j.bond == *bond && j.preferred).map(|(n, _)| n.clone());
    for (bond, l) in desired.links.iter().filter(|(_, l)| matches!(l.kind, LinkKind::Bond { .. })) {
        let card = preferred(desired, bond);
        let have = preferred(actual, bond).filter(|_| actual.links.get(bond).is_some_and(|a| a.kind == l.kind));
        if card != have {
            steps.push(Step::Prefer { bond: bond.clone(), card });
        }
    }
    // Nothing works any more on one that is turned off, and nothing can be turned on over it.
    steps.extend(turn(false));
    if let Some(want) = &desired.mesh {
        // Made again, it starts from nothing.
        let same = actual.links.get(MESH).is_some_and(|l| l.kind == LinkKind::Mesh);
        let have = actual.mesh.clone().filter(|_| same).unwrap_or_default();
        steps.extend(want.key.filter(|k| (Some(*k), want.port) != (have.key, have.port)).map(|key| Step::MeshKey { key, port: want.port }));
        steps.extend(want.address.filter(|a| have.address != Some(*a)).map(|address| Step::MeshAddress { address }));
        steps.extend(have.peers.keys().filter(|k| !want.peers.contains_key(k)).map(|k| Step::MeshForget { key: *k }));
        steps.extend(want.peers.iter().filter(|(k, _)| !have.peers.contains_key(k)).map(|(k, e)| Step::MeshPeer { key: *k, endpoint: *e }));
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
    // A port that changes switch forgets it.
    if want.isolated && (!have.is_some_and(|l| l.isolated && l.master == want.master)) || !want.isolated && have.is_some_and(|l| l.isolated) {
        steps.push(Step::Isolate { name: name(), on: want.isolated });
    }
    if want.careful && have.is_some_and(|l| !l.careful) {
        steps.push(Step::Careful { name: name() });
    }
    if have.is_some_and(|l| l.up) != want.up {
        steps.push(Step::SetUp { name: name(), up: want.up });
    }
}
