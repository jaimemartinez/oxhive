//! What the VM manager may ask for: networks, rules and the ports of its own machines.
//!
//! It never runs with privileges and is the program most exposed to the outside, so nothing
//! here lets it name an interface to create, choose who may open one or touch what is foreign.

use crate::cards::Facts;
use crate::crossing::Crossing;
use crate::compile::{compile, exits};
use crate::connections::{Connections, Part};
use crate::engine::{now, Applied, Engine, Guard, Options, Pending, Saved, check};
use crate::error::{Error, Result};
use crate::giver::Table;
use crate::host::{Env, Host, Iface};
use crate::model::*;
use crate::plan::{LinkKind, NodeState, plan};
use crate::service::{Contact, contact, peers};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::net::{Ipv4Addr, Ipv6Addr};

/// Ports that belong to the VM manager; those declared by hand are left alone.
pub(crate) const OURS: &str = "vm-";
/// How long the answers of connections that came with a machine are let in without having seen them
/// begin. Whoever sends one again waits longer each time, but not this long after a short stop.
const SETTLING: u64 = 120;

/// Set by whoever starts this module, never by the VM manager.
#[derive(Clone, Debug)]
pub struct Limits {
    /// User that runs the VMs: the only one that may open their interfaces.
    pub owner: u32,
    /// Physical interfaces that networks may use. By default, all but those the node needs.
    pub uplinks: Option<BTreeSet<String>>,
    /// UDP port where the other nodes find this one.
    pub port: u16,
}

impl Default for Limits {
    fn default() -> Self {
        Self { owner: 0, uplinks: None, port: MESH_PORT }
    }
}

/// A network between nodes, as the VM manager agreed on it with the others. It does not say which
/// interfaces are made nor with which key: that is decided here.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Agreed {
    pub id: String,
    pub name: String,
    pub vni: u32,
    pub cidr: Cidr,
    pub mtu: u32,
    #[serde(default)]
    pub gateway: Option<Ipv4Addr>,
    #[serde(default)]
    pub dns: Vec<Ipv4Addr>,
    #[serde(default)]
    pub names: bool,
    #[serde(default)]
    pub ipv6: Option<Cidr6>,
    #[serde(default)]
    pub groups: Vec<CardGroup>,
    #[serde(default)]
    pub rules: Vec<Rule>,
    #[serde(default)]
    pub exits: Vec<Exit>,
    /// Only those that also accepted it.
    pub peers: Vec<SharedPeer>,
}

/// All those there are: the ones that are missing go away.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AllAgreed {
    pub networks: Vec<Agreed>,
}

#[derive(Debug, Serialize)]
pub struct Span {
    pub id: String,
    pub name: String,
    pub mtu: u32,
    /// What keeps it from working here.
    pub problems: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct Contacted {
    pub key: Key,
    /// Nothing if it was never heard.
    pub contact: Option<Contact>,
}

#[derive(Debug, Serialize)]
pub struct Spans {
    /// Public key and port by which the others know this node.
    pub key: Key,
    pub port: u16,
    pub networks: Vec<Span>,
    pub nodes: Vec<Contacted>,
}

/// A declaration without the ports.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Intent {
    pub nodes: Vec<Node>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bonds: Vec<Bond>,
    pub networks: Vec<Network>,
    pub groups: Vec<Group>,
    pub rules: Vec<Rule>,
    /// Absent if there are none. Whoever does not know of them must not delete them without knowing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exits: Option<Vec<Exit>>,
    /// Services that are not given. They can be taken out of here, and nothing can be put in.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub broken: Vec<Broken>,
}

impl Intent {
    /// Without the networks between nodes, which are not changed from here.
    fn of(d: &Desired) -> Self {
        let networks = d.networks.iter().filter(|n| n.shared().is_none()).cloned().collect();
        Self { nodes: d.nodes.clone(), bonds: d.bonds.clone(), networks, groups: d.groups.clone(), rules: d.rules.clone(), exits: Some(d.exits.clone()).filter(|e| !e.is_empty()), broken: d.broken.clone() }
    }

    fn with(self, ports: Vec<Port>) -> Desired {
        Desired { nodes: self.nodes, bonds: self.bonds, networks: self.networks, ports, groups: self.groups, rules: self.rules, exits: self.exits.unwrap_or_default(), broken: self.broken }
    }

    /// Changes whenever the intent does, so that nobody overwrites what they have not seen.
    fn revision(&self) -> Result<String> {
        Ok(format!("{:016x}", fnv(&[&serde_json::to_string(self)?])))
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    /// The one that the change starts from.
    pub revision: String,
    pub intent: Intent,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Card {
    pub vm: u32,
    /// By which the other machines find it.
    #[serde(default)]
    pub name: Option<String>,
    pub network: String,
    pub mac: Mac,
    #[serde(default)]
    pub ips: Vec<Ipv4Addr>,
    #[serde(default)]
    pub any_address: bool,
    #[serde(default)]
    pub dhcp_server: bool,
    /// Running, or about to.
    pub running: bool,
    /// Of a container: it needs a cable that goes into it, and not an interface that a program opens.
    #[serde(default)]
    pub cable: bool,
    #[serde(default)]
    pub limit: Option<u32>,
    /// At most, at once. Without it, the usual.
    #[serde(default)]
    pub connections: Option<u32>,
}

/// Every machine there is and every card they have. If two clash, the one that is already using it wins,
/// then the one that runs, and otherwise the first one.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Machines {
    pub vms: BTreeSet<u32>,
    pub cards: Vec<Card>,
    /// The groups of a machine that comes from another node: here it is in those with that name, and in no other.
    #[serde(default)]
    pub came: BTreeMap<u32, BTreeSet<String>>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Plugged {
    pub vm: u32,
    pub network: String,
    /// Absent if the machine is not running or there is an error.
    pub tap: Option<String>,
    pub mtu: u32,
    pub error: Option<String>,
    /// Nobody asks from inside a container for what the network gives, and the first start of a machine is written with it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub given: Option<Given>,
    /// The groups of the networks of the node that its machine is in.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub groups: BTreeSet<String>,
    /// Absent if it has no interface, or they cannot be limited here.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connections: Option<Connections>,
}

/// What a card of the network has, the same that its machines get by asking.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Given {
    /// Whether a machine that asks for an address is answered.
    pub asked: Answers,
    /// Absent if nobody gives them in this network and none was written.
    pub address: Option<Ipv4Addr>,
    pub prefix: u8,
    pub router: Option<Ipv4Addr>,
    pub dns: Vec<Ipv4Addr>,
    /// Ending of the names of its machines, and the whole name of this one.
    pub zone: Option<String>,
    pub name: Option<String>,
    pub address6: Option<Ipv6Addr>,
    pub router6: Option<Ipv6Addr>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Answers {
    /// This node does.
    Always,
    /// Whoever is in its physical network, or a machine that is allowed to.
    Perhaps,
    #[default]
    Never,
}

impl Given {
    fn of(d: &Desired, n: &Network, p: &Port, table: Option<&Table>) -> Given {
        let address = p.ips.first().copied();
        let others = || matches!(n.kind, Kind::Vlan { .. }) || d.ports.iter().any(|o| o.network == n.name && o.dhcp_server && o.mac != p.mac);
        let block = n.cidrs.iter().find(|c| address.is_some_and(|a| c.is_host(a))).or(n.cidrs.first());
        let name = |t: &Table| Some(format!("{}.{}", t.names.iter().find(|(_, ip)| Some(**ip) == address)?.0, t.zone.as_ref()?));
        Given {
            asked: match table {
                Some(t) if t.cards.contains_key(&p.mac) => Answers::Always,
                None if others() => Answers::Perhaps,
                _ => Answers::Never,
            },
            address,
            prefix: block.map_or(0, |c| c.mask().count_ones() as u8),
            router: n.gateway.filter(|g| Some(*g) != address),
            dns: table.map(|t| t.dns.clone()).unwrap_or_default(),
            name: table.and_then(name),
            zone: table.and_then(|t| t.zone.clone()),
            address6: n.ipv6.as_ref().map(|s| s.cidr.of(p.mac)),
            router6: n.ipv6.as_ref().and_then(|s| s.router),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Impact {
    /// For people.
    pub steps: Vec<String>,
    pub warnings: Vec<String>,
    pub risks: Vec<String>,
    /// It undoes itself unless confirmed.
    pub confirm: bool,
}

#[derive(Debug, Serialize)]
pub struct Health {
    pub name: String,
    /// It reaches this node.
    pub here: bool,
    pub mtu: u32,
    /// What keeps it from working, or differs from what was declared.
    pub problems: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct Interface {
    pub name: String,
    pub up: bool,
    pub carrier: bool,
    pub mtu: u32,
    /// Why the node needs it for itself.
    pub needed: Option<String>,
    /// Whether networks may use a VLAN of it, or all of it.
    pub tagged: bool,
    pub whole: bool,
    /// Which program keeps it as its own configuration says.
    pub keeper: Option<String>,
    /// Networks and the like that are on it. For a card of a group, the group.
    pub users: Vec<String>,
    /// Its name in the declaration, if it is a group of cards made here.
    pub group: Option<String>,
    pub problems: Vec<String>,
    pub facts: Facts,
}

#[derive(Debug, Serialize)]
pub struct PortState {
    pub vm: String,
    /// By which the other machines find it, if the network has names.
    pub name: Option<String>,
    pub network: String,
    pub mac: Mac,
    pub ips: Vec<Ipv4Addr>,
    pub any_address: bool,
    pub dhcp_server: bool,
    /// Its interface exists, and a program has it open.
    pub plugged: bool,
    pub in_use: bool,
}

#[derive(Debug, Serialize)]
pub struct Overview {
    pub node: String,
    pub revision: String,
    pub intent: Intent,
    pub networks: Vec<Health>,
    /// Of the node as a whole.
    pub problems: Vec<String>,
    pub warnings: Vec<String>,
    /// Another firewall of the node that stops, or may stop, what is ours.
    pub crossing: Option<Crossing>,
    pub ports: Vec<PortState>,
    pub interfaces: Vec<Interface>,
    pub addresses: Vec<Ipv4Addr>,
    pub pending: Option<Pending>,
}

/// What changes for the machines that had no rule for what leaves them, or that no longer have any.
fn limited(before: &Desired, next: &Desired) -> Vec<String> {
    let of = |d: &Desired| -> BTreeSet<(String, String)> {
        d.ports.iter().filter(|p| d.network(&p.network).is_some_and(|n| exits(d, n, p).is_some())).map(|p| (p.vm.clone(), p.network.clone())).collect()
    };
    let (was, is) = (of(before), of(next));
    let names = |l: Vec<&(String, String)>| l.into_iter().map(|x| x.0.as_str()).collect::<BTreeSet<_>>().into_iter().collect::<Vec<_>>().join(", ");
    let mut out = Vec::new();
    let new: Vec<_> = is.difference(&was).collect();
    let blind: Vec<_> = new.iter().copied().filter(|(vm, net)| {
        let (Some(n), Some(p)) = (next.network(net), next.ports.iter().find(|p| p.vm == *vm && p.network == *net)) else { return false };
        let asks = |r: &Exit| r.to != Goal::Nowhere && r.services.iter().any(|s| s.covers(Service::Udp(53, 53)));
        !n.has_names() && !exits(next, n, p).unwrap_or_default().into_iter().any(asks)
    }).collect();
    if !new.is_empty() {
        out.push(format!("From now on, these machines only begin what the rules let them: {}. What they have open goes on, and they still get their address", names(new)));
    }
    if !blind.is_empty() {
        out.push(format!("No rule lets these machines ask a DNS server (udp/53), so they may not find anything by its name: {}", names(blind)));
    }
    let free: Vec<_> = was.difference(&is).filter(|(vm, net)| next.ports.iter().any(|p| p.vm == *vm && p.network == *net)).collect();
    if !free.is_empty() {
        out.push(format!("No rule says any longer what may leave these machines, so they may begin anything: {}", names(free)));
    }
    out
}

fn is_tap(k: &LinkKind) -> bool {
    matches!(k, LinkKind::Tap { .. } | LinkKind::Cable)
}

/// Physical interface a network uses on a node.
fn parent<'a>(n: &'a Network, node: &str) -> Option<&'a String> {
    if let Kind::Vlan { interfaces, .. } = &n.kind { interfaces.get(node) } else { None }
}

fn permitted(limits: &Limits, env: &Env, name: &str, whole: bool) -> bool {
    match &limits.uplinks {
        // Its cards were allowed one by one.
        _ if name.starts_with(BOND) => true,
        Some(list) => list.contains(name),
        None => !whole || !env.protected.contains_key(name),
    }
}

impl<H: Host> Engine<H> {
    /// What there is before the first change.
    fn blank(&self) -> Desired {
        Desired { nodes: vec![Node { name: self.node.clone(), ip: Ipv4Addr::UNSPECIFIED, mtu: 1500 }], ..Desired::default() }
    }

    fn change_from(&self, now: Option<Desired>, c: &Change, limits: &Limits) -> Result<Desired> {
        let now = now.unwrap_or_else(|| self.blank());
        let before = Intent::of(&now);
        if before.revision()? != c.revision {
            return Err(Error::conflict("Somebody changed the networks in the meantime. Look at them again before going on."));
        }
        if c.intent.networks.iter().any(|n| n.shared().is_some()) {
            return Err(Error::invalid("A network between nodes is not declared here"));
        }
        if c.intent.broken.iter().any(|b| !now.broken.contains(b)) {
            return Err(Error::invalid("A service that is not given can be repaired or deleted, and not declared"));
        }
        if before.exits.is_some() && c.intent.exits.is_none() {
            return Err(Error::invalid("There are rules for what may leave the machines, and this change says nothing of them. Send `exits` as it was, or an empty list to remove them"));
        }
        for n in now.networks.iter().filter(|n| n.shared().is_none()) {
            let users: BTreeSet<_> = now.ports.iter().filter(|p| p.network == n.name).map(|p| p.vm.as_str()).collect();
            if !users.is_empty() && !c.intent.networks.iter().any(|m| m.name == n.name) {
                let users: Vec<_> = users.into_iter().collect();
                return Err(Error::conflict(format!("Network {} has cards of {}; move them to another one first", n.name, users.join(", "))));
            }
        }
        let mut next = c.intent.clone().with(now.ports);
        next.give();
        next.networks.extend(now.networks.iter().filter(|n| n.shared().is_some()).cloned());
        let cfg = compile(&next, &self.node)?;
        let env = self.read_for(&cfg)?.1;
        for b in next.bonds.iter().filter(|b| b.node == self.node && !before.bonds.contains(b)) {
            for c in &b.cards {
                let physical = env.ifaces.get(c).is_none_or(|i| i.physical);
                if !permitted(limits, &env, c, true) || (limits.uplinks.is_none() && !physical) {
                    let why = env.protected.get(c).map(|w| format!(" ({c} {w})")).unwrap_or_default();
                    return Err(Error::conflict(format!("{c} cannot be part of a group of cards: it is not free on this node{why}")));
                }
            }
        }
        for n in next.networks.iter().filter(|n| !before.networks.contains(n)) {
            let Some(i) = parent(n, &self.node) else { continue };
            let whole = matches!(n.kind, Kind::Vlan { vlan: None, .. });
            if !permitted(limits, &env, i, whole) {
                let why = env.protected.get(i).map(|w| format!(" ({i} {w})")).unwrap_or_default();
                return Err(Error::conflict(format!(
                    "Networks may not use {i} on this node{why}. Whoever manages the node can allow it with `oxhive-net serve --uplinks`."
                )));
            }
        }
        Ok(next)
    }

    pub fn preview_change(&self, c: &Change, limits: &Limits) -> Result<Impact> {
        // One without time left is undone by the change itself, if nobody could do it before.
        if self.pending()?.is_some_and(|p| p.seconds > 0) {
            return Err(Error::conflict("There is an unconfirmed change: keep it or undo it first"));
        }
        let now = self.current()?.map(|s| s.desired);
        let next = self.change_from(now.clone(), c, limits)?;
        let mut p = self.preview(&next)?;
        // It may have been using another one, written inside of it.
        let had = |p: &Port| now.iter().flat_map(|d| &d.ports).any(|o| o.tap() == p.tap() && o.ips.is_empty());
        for x in next.ports.iter().filter(|p| p.plug.is_some() && !p.ips.is_empty() && had(p)) {
            let ip = x.ips[0];
            p.warnings.push(format!("{} may only use {ip} in {} from now on. If it already has another address there, write it first in its card as a fixed one", x.vm, x.network));
        }
        p.warnings.extend(limited(&now.unwrap_or_default(), &next));
        let confirm = !p.risks.is_empty() || p.steps.iter().any(|s| s.subject().is_some());
        Ok(Impact { confirm, steps: p.steps.iter().map(|s| s.describe()).collect(), warnings: p.warnings, risks: p.risks })
    }

    /// If it touches more than the filter, it undoes itself unless confirmed: whoever confirms
    /// proves that the node can still be reached.
    pub fn change(&self, c: &Change, limits: &Limits, accept_risk: bool, confirm_secs: u64, guard: Guard) -> Result<Applied> {
        let opts = Options { accept_risk, always_confirm: true, confirm_secs };
        let before = self.current()?.map(|s| s.desired);
        let done = self.apply_with(|now| self.change_from(now, c, limits), &opts, guard)?;
        // As it was: if somebody else changed it meanwhile, this change was refused.
        if let Some(b) = before.filter(|b| (&b.rules, &b.exits) != (&c.intent.rules, &c.intent.exits.clone().unwrap_or_default())) {
            self.keep_rules(&b);
        }
        Ok(done)
    }

    /// Makes the ports match the machines. It only touches the interfaces of machines and the
    /// filter, so that a broken uplink does not keep machines of other networks from starting.
    pub fn sync(&self, m: &Machines, limits: &Limits) -> Result<Vec<Plugged>> {
        let mut out = self.sync_cards(m, limits)?;
        // In the order of the question.
        let cards: Vec<_> = out.iter().zip(&m.cards).filter_map(|(p, c)| Some((p.tap.clone()?, c.connections))).collect();
        let counted = self.count(Part::Networks, &cards);
        for p in &mut out {
            p.connections = p.tap.as_ref().and_then(|t| counted.get(t).cloned());
        }
        Ok(out)
    }

    fn sync_cards(&self, m: &Machines, limits: &Limits) -> Result<Vec<Plugged>> {
        let _lock = self.lock()?;
        self.recover_locked()?;
        let saved = self.current()?;
        let fresh = saved.is_none();
        let saved = saved.unwrap_or_else(|| Saved { desired: self.blank(), accept_risk: false });
        let physical = self.taken_before()?;
        let (actual, env) = self.host.read(&physical)?;

        let mut next = saved.desired.clone();
        for g in &mut next.groups {
            // Another machine may get the number of a deleted one, but not its permissions.
            g.vms.retain(|vm| vm.strip_prefix(OURS).and_then(|n| n.parse().ok()).is_none_or(|id| m.vms.contains(&id)));
            for (id, names) in m.came.iter().filter(|(id, _)| m.vms.contains(id)) {
                let vm = format!("{OURS}{id}");
                if names.contains(&g.name) { g.vms.insert(vm) } else { g.vms.remove(&vm) };
            }
        }
        let (old, by_hand): (Vec<_>, Vec<_>) = std::mem::take(&mut next.ports).into_iter().partition(|p| p.vm.starts_with(OURS));
        let mut taken = Taken::default();
        next.ports = by_hand;
        // Whoever has the interface of a card that is gone keeps it until the machine stops.
        let listed = |p: &Port| m.cards.iter().any(|c| p.network == c.network && p.vm == format!("{OURS}{}", c.vm));
        let (gone, old): (Vec<_>, Vec<_>) = old.into_iter().partition(|p| !listed(p));
        next.ports.extend(gone.into_iter().filter(|p| env.in_use.contains(&p.tap())));
        next.ports.iter().for_each(|p| drop(taken.add(p)));

        // Whoever is using an address goes first: another one that is given it now does not take it away. Then those
        // that run or are about to, so that one that is off keeps nobody from starting.
        let uses = |c: &Card| {
            let mut had = old.iter().filter(|p| p.mac == c.mac && p.network == c.network && c.ips.iter().all(|ip| p.ips.contains(ip)));
            // It may have been given its interface a moment ago and not have it open yet.
            !c.ips.is_empty() && had.any(|p| env.in_use.contains(&p.tap()) || c.running && p.plug.is_some())
        };
        let mut order: Vec<usize> = (0..m.cards.len()).collect();
        order.sort_by_key(|i| { let c = &m.cards[*i]; (!uses(c), !c.running) });
        let mut used: BTreeSet<Ipv4Addr> = m.cards.iter().filter(|c| uses(c)).flat_map(|c| c.ips.iter().copied()).collect();
        used.extend(next.ports.iter().flat_map(|p| p.ips.iter().copied()));

        // The addresses that the node gives stay with their card, also while it is off.
        fn gives<'a>(d: &'a Desired, c: &Card) -> Option<&'a Network> {
            d.network(&c.network).filter(|n| n.dhcp.is_some() && c.ips.is_empty() && !c.any_address)
        }
        let fixed: BTreeSet<_> = m.cards.iter().flat_map(|c| c.ips.iter().copied()).collect();
        let mut held = BTreeMap::new();
        for c in &m.cards {
            let Some(n) = gives(&next, c) else { continue };
            let known = old.iter().find(|p| p.mac == c.mac && p.network == c.network).and_then(|p| p.ips.first()).copied();
            // One that somebody chose for another machine is left to it, but never while in use.
            let good = |ip: &Ipv4Addr| n.cidrs[0].is_host(*ip) && !n.is_own(*ip);
            if let Some(ip) = known.filter(good).filter(|ip| c.running || !fixed.contains(ip)) {
                held.entry(ip).or_insert(c.mac);
            }
        }
        let mut busy: BTreeSet<_> = fixed.iter().copied().chain(held.keys().copied()).chain(next.ports.iter().flat_map(|p| p.ips.iter().copied())).collect();

        let mut out = Vec::new();
        let mut running = BTreeSet::new();
        let mut written = Vec::new();
        for (i, c) in order.iter().map(|i| (*i, &m.cards[*i])) {
            let mut ips = c.ips.clone();
            let mut errors = vec![];
            if let Some(n) = gives(&next, c) {
                let known = held.iter().find(|(ip, m)| **m == c.mac && n.cidrs[0].is_host(**ip)).map(|(ip, _)| *ip);
                match known.or_else(|| n.free(&busy)) {
                    Some(ip) => ips.push(ip),
                    None => errors.push(format!("Network {} has no free addresses left", n.name)),
                }
                busy.extend(&ips);
            } else if let Some(ip) = ips.iter().find(|ip| held.get(ip).is_some_and(|m| *m != c.mac)) {
                errors.push(format!("Another machine that is running was given {ip}: choose another one, or stop it first"));
            }
            // While the other node also has it, it is still arriving.
            let before = old.iter().find(|p| p.mac == c.mac && p.network == c.network);
            let there = next.network(&c.network).and_then(Network::shared).is_some_and(|s| s.peers.iter().flat_map(|p| &p.cards).any(|r| r.mac == c.mac));
            let new = before.is_none_or(|p| p.plug.is_none() || p.moved.is_some());
            let moved = if there && new { Some(now()) } else { before.and_then(|p| p.moved).filter(|t| now().checked_sub(*t).is_some_and(|s| s < SETTLING)) };
            let mut p = Port {
                vm: format!("{OURS}{}", c.vm),
                // Only where it is of use: a version from before would not understand it.
                name: c.name.clone().filter(|_| next.network(&c.network).is_some_and(Network::has_names)),
                network: c.network.clone(),
                mac: c.mac,
                ips,
                any_address: c.any_address,
                dhcp_server: c.dhcp_server,
                plug: None,
                moved: moved.filter(|_| c.running),
                limit: c.limit,
            };
            if errors.is_empty() {
                errors = next.port_problems(&p);
            }
            let net = next.network(&c.network);
            if let Some(n) = net {
                if !n.nodes().contains(&self.node.as_str()) {
                    errors.push(format!("Network {} does not reach this node", n.name));
                } else if c.running && !actual.links.contains_key(&n.bridge()) {
                    errors.push(format!("Network {} is declared but is not working on this node; look at it in Networks", n.name));
                }
            }
            if errors.is_empty() {
                errors = taken.add(&p);
                if !errors.is_empty() && p.ips.iter().any(|ip| used.contains(ip)) {
                    errors.push("Another one that is running has that address: choose another one, or stop it first".into());
                }
            }
            let mtu = net.map_or(0, |n| next.mtu(n));
            let ok = errors.is_empty();
            // A machine that still runs keeps its card, whatever its manager believes.
            let open = env.in_use.contains(&p.tap());
            if ok && (c.running || open) {
                p.plug = Some(self.plug(&actual, &p, open, c.cable, limits));
            }
            let tap = p.plug.as_ref().map(|_| p.tap());
            if let Some(t) = &tap {
                running.insert(t.clone());
            }
            out.push(Plugged { vm: c.vm, network: c.network.clone(), tap, mtu, error: (!ok).then(|| errors.join(". ")), given: None, connections: None, groups: next.groups.iter().filter(|g| g.vms.contains(&p.vm)).map(|g| g.name.clone()).collect() });
            if ok {
                written.push((i, p));
            }
        }
        // In the order of the question, so that starting or stopping one does not change what is written of the others.
        written.sort_by_key(|(i, _)| *i);
        next.ports.extend(written.into_iter().map(|(_, p)| p));
        // Its card is wrong now, but the machine started when it was not.
        next.ports.extend(old.into_iter().filter(|p| env.in_use.contains(&p.tap()) && !running.contains(&p.tap()) && taken.add(p).is_empty()));
        let tables: BTreeMap<_, _> = next.networks.iter().map(|n| (&n.name, Table::of(&next, n))).collect();
        for (o, c) in out.iter_mut().zip(order.iter().map(|i| &m.cards[*i])).filter(|(o, c)| (c.cable || c.running) && o.error.is_none()) {
            let p = next.ports.iter().find(|p| p.mac == c.mac && p.network == c.network);
            o.given = p.zip(next.network(&c.network)).map(|(p, n)| Given::of(&next, n, p, tables[&n.name].as_ref()));
        }
        // The answer goes in the order of the question.
        let mut back: Vec<_> = order.into_iter().zip(out).collect();
        back.sort_by_key(|(i, _)| *i);
        let out: Vec<_> = back.into_iter().map(|(_, p)| p).collect();
        if fresh && next.ports.is_empty() {
            return Ok(out);
        }

        let cfg = compile(&next, &self.node)?;
        let mut want = actual.clone();
        want.cards.clear();
        want.filter = cfg.state.filter;
        let known = |name: &String| actual.links.contains_key(name);
        want.links.retain(|_, l| !is_tap(&l.kind));
        want.links.extend(cfg.state.links.into_iter().filter(|(_, l)| is_tap(&l.kind) && l.master.as_ref().is_some_and(known)));
        // An open interface that no port explains stays as it is: the filter isolates it.
        for (name, l) in actual.links.iter().filter(|(n, l)| is_tap(&l.kind) && env.in_use.contains(*n)) {
            want.links.entry(name.clone()).or_insert_with(|| l.clone());
        }
        let steps = plan(&actual, &want).steps;
        let same = next == saved.desired;
        let next = Saved { desired: next, ..saved };
        if steps.is_empty() {
            if !same {
                self.save(&next)?;
            }
            return Ok(out);
        }
        let taps = NodeState { links: want.links.iter().filter(|(_, l)| is_tap(&l.kind)).map(|(n, l)| (n.clone(), l.clone())).collect(), ..NodeState::default() };
        check(&taps, &steps, &env)?;
        self.execute(&steps, &want, actual, physical, next, None, Some(&env))?;
        Ok(out)
    }

    /// Makes the networks between nodes match what was agreed. It touches nothing else, and one
    /// that cannot be does not keep the others from working.
    pub fn share(&self, all: &AllAgreed, limits: &Limits) -> Result<Spans> {
        let _lock = self.lock()?;
        self.recover_locked()?;
        let key = self.key()?;
        let saved = self.current()?;
        let fresh = saved.is_none();
        let saved = saved.unwrap_or_else(|| Saved { desired: self.blank(), accept_risk: false });
        let physical = self.taken_before()?;
        let (actual, env) = self.host.read(&physical)?;

        let mut next = saved.desired.clone();
        let (old, own): (Vec<_>, Vec<_>) = std::mem::take(&mut next.networks).into_iter().partition(|n| n.shared().is_some());
        next.networks = own;
        let ports = std::mem::take(&mut next.ports);
        let used = |name: &str| ports.iter().any(|p| p.network == name && (p.plug.is_some() || env.in_use.contains(&p.tap())));
        let mut out = Vec::new();
        for a in &all.networks {
            let n = Network {
                name: a.name.clone(),
                kind: Kind::Shared(Shared {
                    node: self.node.clone(),
                    key,
                    port: limits.port,
                    id: a.id.clone(),
                    vni: a.vni,
                    dns: a.dns.clone(),
                    names: a.names,
                    groups: a.groups.clone(),
                    rules: a.rules.clone(),
                    exits: a.exits.clone(),
                    peers: a.peers.clone(),
                }),
                cidrs: vec![a.cidr],
                mtu: Some(a.mtu),
                gateway: a.gateway,
                ipv6: a.ipv6.map(|cidr| Six { cidr, router: None }),
                dhcp: None,
                door: None,
                fronts: vec![],
            };
            next.networks.push(n);
            let problems = match next.validate() {
                Ok(()) => vec![],
                Err(Error::Invalid(v)) => v,
                Err(e) => vec![e.to_string()],
            };
            if !problems.is_empty() {
                next.networks.pop();
                // What worked until now goes on as it was.
                if let Some(o) = old.iter().find(|o| o.name == a.name && o.shared().is_some_and(|s| s.id == a.id)) {
                    next.networks.push(o.clone());
                    if next.validate().is_err() {
                        next.networks.pop();
                    }
                }
            }
            out.push(Span { id: a.id.clone(), name: a.name.clone(), mtu: a.mtu, problems });
        }
        for o in old.iter().filter(|o| used(&o.name)) {
            if next.network(&o.name).is_some() {
                continue;
            }
            // Its machines go on talking on this node, and with nobody else.
            let mut alone = o.clone();
            if let Kind::Shared(s) = &mut alone.kind {
                s.peers.clear();
            }
            next.networks.push(alone);
            if next.validate().is_err() {
                next.networks.pop();
            }
        }
        next.ports = ports.into_iter().filter(|p| next.network(&p.network).is_some() && next.port_problems(p).is_empty()).collect();
        if fresh && next.networks.is_empty() {
            return self.spans(key, limits, out, &next);
        }

        let ours = |k: &LinkKind| matches!(k, LinkKind::Mesh | LinkKind::Tunnel { .. } | LinkKind::Giver);
        let bridges = |d: &Desired| d.networks.iter().filter(|n| n.shared().is_some()).map(Network::bridge).collect::<BTreeSet<_>>();
        let (before, after) = (bridges(&saved.desired), bridges(&next));
        let cfg = compile(&next, &self.node)?;
        let mut want = actual.clone();
        want.cards.clear();
        want.links.retain(|n, l| !ours(&l.kind) && (!before.contains(n) || after.contains(n)));
        // Interfaces of machines that no longer have where to be, unless they are open.
        want.links.retain(|n, l| !is_tap(&l.kind) || env.in_use.contains(n) || cfg.state.links.contains_key(n));
        want.links.extend(cfg.state.links.into_iter().filter(|(n, l)| ours(&l.kind) || after.contains(n)));
        want.filter = cfg.state.filter;
        want.mesh = cfg.state.mesh;
        let steps = plan(&actual, &want).steps;
        let same = next == saved.desired;
        let saved = Saved { desired: next.clone(), ..saved };
        if !steps.is_empty() {
            let named = steps.iter().filter_map(|s| s.subject()).collect::<BTreeSet<_>>();
            let part = NodeState { links: want.links.iter().filter(|(n, _)| named.contains(n.as_str())).map(|(n, l)| (n.clone(), l.clone())).collect(), ..NodeState::default() };
            check(&part, &steps, &env)?;
            self.execute(&steps, &want, actual, physical, saved, None, Some(&env))?;
        } else if !same {
            self.save(&saved)?;
        }
        self.spans(key, limits, out, &next)
    }

    fn spans(&self, key: Key, limits: &Limits, networks: Vec<Span>, d: &Desired) -> Result<Spans> {
        let nodes = peers(d).into_iter().flat_map(|(_, p, _)| p.into_keys()).map(|k| Contacted { key: k, contact: contact(key, k) });
        Ok(Spans { key, port: limits.port, networks, nodes: nodes.collect() })
    }

    /// How the networks between nodes are now.
    pub fn spanning(&self, limits: &Limits) -> Result<Spans> {
        let d = self.in_effect()?.map_or_else(|| self.blank(), |s| s.desired);
        let cfg = compile(&d, &self.node)?;
        let (actual, env) = self.read_for(&cfg)?;
        let p = plan(&actual, &cfg.state);
        let general: Vec<_> = check(&cfg.state, &p.steps, &env).err().map(|e| e.to_string()).into_iter().collect();
        let networks = d.networks.iter().filter_map(|n| Some((n, n.shared()?))).map(|(n, s)| {
            let mut names: BTreeSet<_> = s.peers.iter().map(|p| p.tunnel(&n.name)).collect();
            names.extend([n.bridge(), n.giver_tap(), MESH.into()]);
            let mut problems: Vec<_> = p.steps.iter().filter(|s| s.subject().is_none_or(|x| names.contains(x))).map(|s| s.describe()).collect();
            if !problems.is_empty() {
                problems.extend(general.clone());
            }
            Span { id: s.id.clone(), name: n.name.clone(), mtu: d.mtu(n), problems }
        });
        self.spans(self.key()?, limits, networks.collect(), &d)
    }

    fn plug(&self, actual: &NodeState, p: &Port, open: bool, cable: bool, limits: &Limits) -> Plug {
        // The owner of an interface in use cannot be changed without cutting the machine off.
        let owner = match actual.links.get(&p.tap()).map(|l| &l.kind) {
            Some(LinkKind::Tap { owner }) if open => *owner,
            _ => limits.owner,
        };
        Plug { node: self.node.clone(), owner, cable }
    }

    /// The cards of the node and the groups made of them, with what each one is for.
    fn interfaces(&self, d: &Desired, actual: &NodeState, env: &Env, limits: &Limits, missing: &[(String, String)]) -> Vec<Interface> {
        let bonds: Vec<_> = d.bonds.iter().filter(|b| b.node == self.node).collect();
        let listed = |n: &String, i: &Iface| i.physical || limits.uplinks.as_ref().is_some_and(|l| l.contains(n)) || bonds.iter().any(|b| b.cards.contains(n));
        let cards: Vec<_> = env.ifaces.iter().filter(|(n, i)| listed(n, i)).collect();
        let facts = self.host.facts(&cards.iter().map(|(n, _)| (*n).clone()).chain(bonds.iter().map(|b| b.link())).collect());
        let users = |name: &String| {
            let networks = d.networks.iter().filter(|n| parent(n, &self.node) == Some(name)).map(|n| n.name.clone());
            // Of others: its VLANs, and the switch or the group where it is.
            let foreign = env.uppers.get(name).into_iter().flatten().chain(env.ifaces.get(name).and_then(|i| i.master.as_ref()));
            networks.chain(foreign.filter(|u| !actual.links.contains_key(*u)).cloned()).collect::<Vec<_>>()
        };
        let mut out = Vec::new();
        for (name, i) in cards {
            let facts = facts.get(name).cloned().unwrap_or_default();
            let bond = bonds.iter().find(|b| b.cards.contains(name));
            let mut problems = Vec::new();
            if let Some(b) = bond {
                if actual.joined.get(name).is_none_or(|j| j.bond != b.link()) {
                    problems.push(format!("It is not in the group {}, where it should be", b.name));
                } else if !i.carrier {
                    problems.push(format!("It has no link, so the group {} has one card less: look at its cable", b.name));
                }
            }
            if let Some(r) = facts.recent.filter(|r| r.errors > 0) {
                problems.push(format!("{} errors in the last {}: a bad cable, connector or port", r.errors, if r.seconds >= 3000 { "hour".into() } else { format!("{} minutes", r.seconds.div_ceil(60)) }));
            }
            if facts.full_duplex == Some(false) && i.carrier {
                problems.push("It works in one direction at a time (half duplex): look at the switch and the cable".into());
            }
            out.push(Interface {
                name: name.clone(),
                up: i.up,
                carrier: i.carrier,
                mtu: i.mtu,
                needed: env.protected.get(name).cloned(),
                tagged: bond.is_none() && permitted(limits, env, name, false),
                whole: bond.is_none() && permitted(limits, env, name, true),
                keeper: env.keepers.get(name).cloned(),
                users: bond.map_or_else(|| users(name), |b| vec![b.link()]),
                group: None,
                problems,
                facts,
            });
        }
        for b in bonds {
            let name = b.link();
            let link = actual.links.get(&name);
            let facts = facts.get(&name).cloned().unwrap_or_default();
            let mut problems: Vec<_> = missing.iter().filter(|(x, _)| *x == name).map(|(_, why)| why.clone()).collect();
            let linked = env.linked.contains(&name);
            if link.is_none_or(|l| !l.up) {
                problems.push("It is declared but not working on this node".into());
            } else if !linked {
                problems.push("None of its cards has a link: look at the cables".into());
            } else if b.mode == BondMode::Lacp && facts.group.as_ref().is_some_and(|g| g.partner == Some(false)) {
                problems.push("The switch does not answer to LACP, so only one card works: set those ports as one group on the switch".into());
            }
            out.push(Interface {
                up: link.is_some_and(|l| l.up),
                carrier: linked,
                mtu: b.mtu(),
                needed: env.protected.get(&name).cloned(),
                tagged: true,
                whole: true,
                keeper: None,
                users: users(&name),
                group: Some(b.name.clone()),
                problems,
                facts,
                name,
            });
        }
        out
    }

    pub fn overview(&self, limits: &Limits) -> Result<Overview> {
        // Before the networks: if it is undone while this looks, they are not said to be kept.
        let pending = self.pending()?;
        let d = self.in_effect()?.map_or_else(|| self.blank(), |s| s.desired);
        let mut cfg = compile(&d, &self.node)?;
        let (actual, env) = self.read_for(&cfg)?;
        let missing = self.settle(&mut cfg.state, &env, false)?;
        let p = plan(&actual, &cfg.state);
        let (mut problems, mut warnings) = (Vec::new(), p.warnings);
        warnings.extend(d.warnings());
        let clashes = crate::clash::clashes(&d, &self.node, &env);
        warnings.extend(clashes.warnings.into_iter().chain(clashes.errors.into_iter().map(|(_, why)| why)));
        warnings.extend(env.warnings.clone());
        if let Err(e) = check(&cfg.state, &p.steps, &env) {
            problems.extend(e.to_string().lines().map(str::to_string));
        }

        let mut names: BTreeMap<String, &str> = BTreeMap::new();
        for n in &d.networks {
            names.insert(n.bridge(), &n.name);
            names.extend(n.uplink(&self.node).map(|u| (u, n.name.as_str())));
            names.extend(n.giver().map(|_| (n.giver_tap(), n.name.as_str())));
            names.extend(n.door().map(|_| (n.door_link(), n.name.as_str())));
            names.extend(n.front().map(|_| (n.front_link(), n.name.as_str())));
            names.extend(n.shared().into_iter().flat_map(|s| &s.peers).map(|p| (p.tunnel(&n.name), n.name.as_str())));
        }
        names.extend(d.ports.iter().map(|p| (p.tap(), p.network.as_str())));
        let mut by_network: BTreeMap<&str, Vec<String>> = BTreeMap::new();
        for s in &p.steps {
            match s.subject().and_then(|n| names.get(n)) {
                Some(n) => by_network.entry(n).or_default().push(s.describe()),
                None => problems.push(s.describe()),
            }
        }
        let networks = d.networks.iter().map(|n| {
            let mut problems = Vec::new();
            if let Some(i) = parent(n, &self.node) {
                match env.ifaces.get(i) {
                    None if d.bond(&self.node, i).is_some() => {
                        problems.extend(missing.iter().filter(|(x, _)| x == i).map(|(_, why)| why.clone()));
                        if actual.links.contains_key(i) && !env.linked.contains(i) {
                            problems.push(format!("No card of the group {i} has a link: look at the cables"));
                        }
                    }
                    None => problems.push(format!("There is no interface {i} on this node")),
                    Some(x) if !x.up => problems.push(match env.keepers.get(i) {
                        Some(k) => format!("{i} is turned off, and only {k} may turn it on"),
                        None => format!("{i} is turned off"),
                    }),
                    Some(x) if !x.carrier => problems.push(format!("{i} has no link: look at its cable")),
                    Some(_) => {}
                }
            }
            problems.extend(by_network.remove(n.name.as_str()).unwrap_or_default());
            Health { name: n.name.clone(), here: n.nodes().contains(&self.node.as_str()), mtu: d.mtu(n), problems }
        });
        let networks = networks.collect();
        let interfaces = self.interfaces(&d, &actual, &env, limits, &missing);
        let ports = d.ports.iter().map(|p| PortState {
            vm: p.vm.clone(),
            name: d.network(&p.network).and_then(|n| n.names(&d)).and_then(|(zone, all)| all.contains_key(&p.host_name()).then(|| format!("{}.{zone}", p.host_name()))),
            network: p.network.clone(),
            mac: p.mac,
            ips: p.ips.clone(),
            any_address: p.any_address,
            dhcp_server: p.dhcp_server,
            plugged: actual.links.contains_key(&p.tap()),
            in_use: env.in_use.contains(&p.tap()),
        });
        let ports = ports.collect();
        let intent = Intent::of(&d);
        Ok(Overview {
            node: self.node.clone(),
            revision: intent.revision()?,
            intent,
            networks,
            problems,
            warnings,
            crossing: self.host.crossing(&crate::front::served(&d, &self.node)),
            ports,
            interfaces,
            addresses: env.addresses.keys().copied().collect(),
            pending,
        })
    }
}
