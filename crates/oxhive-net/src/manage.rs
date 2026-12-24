//! What the VM manager may ask for: networks, rules and the ports of its own machines.
//!
//! It never runs with privileges and is the program most exposed to the outside, so nothing
//! here lets it name an interface to create, choose who may open one or touch what is foreign.

use crate::compile::compile;
use crate::engine::{Applied, Engine, Guard, Options, Pending, Saved, check};
use crate::error::{Error, Result};
use crate::host::{Env, Host};
use crate::model::*;
use crate::plan::{LinkKind, NodeState, plan};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::net::Ipv4Addr;

/// Ports that belong to the VM manager; those declared by hand are left alone.
const OURS: &str = "vm-";

/// Set by whoever starts this module, never by the VM manager.
#[derive(Clone, Debug, Default)]
pub struct Limits {
    /// User that runs the VMs: the only one that may open their interfaces.
    pub owner: u32,
    /// Physical interfaces that networks may use. By default, all but those the node needs.
    pub uplinks: Option<BTreeSet<String>>,
}

/// A declaration without the ports.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Intent {
    pub nodes: Vec<Node>,
    pub networks: Vec<Network>,
    pub groups: Vec<Group>,
    pub rules: Vec<Rule>,
}

impl Intent {
    fn of(d: &Desired) -> Self {
        Self { nodes: d.nodes.clone(), networks: d.networks.clone(), groups: d.groups.clone(), rules: d.rules.clone() }
    }

    fn with(self, ports: Vec<Port>) -> Desired {
        Desired { nodes: self.nodes, networks: self.networks, ports, groups: self.groups, rules: self.rules }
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
}

/// Every machine there is and every card they have. If two clash, the first one wins.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Machines {
    pub vms: BTreeSet<u32>,
    pub cards: Vec<Card>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Plugged {
    pub vm: u32,
    pub network: String,
    /// Absent if the machine is not running or there is an error.
    pub tap: Option<String>,
    pub mtu: u32,
    pub error: Option<String>,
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
}

#[derive(Debug, Serialize)]
pub struct PortState {
    pub vm: String,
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
    pub ports: Vec<PortState>,
    pub interfaces: Vec<Interface>,
    pub addresses: Vec<Ipv4Addr>,
    pub pending: Option<Pending>,
}

fn is_tap(k: &LinkKind) -> bool {
    matches!(k, LinkKind::Tap { .. })
}

/// Physical interface a network uses on a node.
fn parent<'a>(n: &'a Network, node: &str) -> Option<&'a String> {
    if let Kind::Vlan { interfaces, .. } = &n.kind { interfaces.get(node) } else { None }
}

fn permitted(limits: &Limits, env: &Env, name: &str, whole: bool) -> bool {
    match &limits.uplinks {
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
        for n in &now.networks {
            let users: BTreeSet<_> = now.ports.iter().filter(|p| p.network == n.name).map(|p| p.vm.as_str()).collect();
            if !users.is_empty() && !c.intent.networks.iter().any(|m| m.name == n.name) {
                let users: Vec<_> = users.into_iter().collect();
                return Err(Error::conflict(format!("Network {} has cards of {}; move them to another one first", n.name, users.join(", "))));
            }
        }
        let next = c.intent.clone().with(now.ports);
        let cfg = compile(&next, &self.node)?;
        let env = self.read_for(&cfg)?.1;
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
        if self.pending()?.is_some() {
            return Err(Error::conflict("There is an unconfirmed change: keep it or undo it first"));
        }
        let next = self.change_from(self.current()?.map(|s| s.desired), c, limits)?;
        let p = self.preview(&next)?;
        let confirm = !p.risks.is_empty() || p.steps.iter().any(|s| s.subject().is_some());
        Ok(Impact { confirm, steps: p.steps.iter().map(|s| s.describe()).collect(), warnings: p.warnings, risks: p.risks })
    }

    /// If it touches more than the filter, it undoes itself unless confirmed: whoever confirms
    /// proves that the node can still be reached.
    pub fn change(&self, c: &Change, limits: &Limits, accept_risk: bool, confirm_secs: u64, guard: Guard) -> Result<Applied> {
        let opts = Options { accept_risk, always_confirm: true, confirm_secs };
        self.apply_with(|now| self.change_from(now, c, limits), &opts, guard)
    }

    /// Makes the ports match the machines. It only touches the interfaces of machines and the
    /// filter, so that a broken uplink does not keep machines of other networks from starting.
    pub fn sync(&self, m: &Machines, limits: &Limits) -> Result<Vec<Plugged>> {
        let _lock = self.lock()?;
        self.recover_locked()?;
        let saved = self.current()?;
        let fresh = saved.is_none();
        let saved = saved.unwrap_or_else(|| Saved { desired: self.blank(), accept_risk: false });
        let physical = self.attached_before()?.0;
        let (actual, env) = self.host.read(&physical)?;

        let mut next = saved.desired.clone();
        for g in &mut next.groups {
            // Another machine may get the number of a deleted one, but not its permissions.
            g.vms.retain(|vm| vm.strip_prefix(OURS).and_then(|n| n.parse().ok()).is_none_or(|id| m.vms.contains(&id)));
        }
        let (old, by_hand): (Vec<_>, Vec<_>) = std::mem::take(&mut next.ports).into_iter().partition(|p| p.vm.starts_with(OURS));
        let mut taken = Taken::default();
        next.ports = by_hand;
        // Whoever has the interface of a card that is gone keeps it until the machine stops.
        let listed = |p: &Port| m.cards.iter().any(|c| p.network == c.network && p.vm == format!("{OURS}{}", c.vm));
        let (gone, old): (Vec<_>, Vec<_>) = old.into_iter().partition(|p| !listed(p));
        next.ports.extend(gone.into_iter().filter(|p| env.in_use.contains(&p.tap())));
        next.ports.iter().for_each(|p| drop(taken.add(p)));

        let mut out = Vec::new();
        let mut running = BTreeSet::new();
        for c in &m.cards {
            let mut p = Port {
                vm: format!("{OURS}{}", c.vm),
                network: c.network.clone(),
                mac: c.mac,
                ips: c.ips.clone(),
                any_address: c.any_address,
                dhcp_server: c.dhcp_server,
                plug: None,
            };
            let mut errors = next.port_problems(&p);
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
            }
            let mtu = net.map_or(0, |n| next.mtu(n));
            let ok = errors.is_empty();
            // A machine that still runs keeps its card, whatever its manager believes.
            let open = env.in_use.contains(&p.tap());
            if ok && (c.running || open) {
                p.plug = Some(self.plug(&actual, &p, open, limits));
            }
            let tap = p.plug.as_ref().map(|_| p.tap());
            if let Some(t) = &tap {
                running.insert(t.clone());
            }
            out.push(Plugged { vm: c.vm, network: c.network.clone(), tap, mtu, error: (!ok).then(|| errors.join(". ")) });
            if ok {
                next.ports.push(p);
            }
        }
        // Its card is wrong now, but the machine started when it was not.
        next.ports.extend(old.into_iter().filter(|p| env.in_use.contains(&p.tap()) && !running.contains(&p.tap()) && taken.add(p).is_empty()));
        if fresh && next.ports.is_empty() {
            return Ok(out);
        }

        let cfg = compile(&next, &self.node)?;
        let mut want = actual.clone();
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
        self.execute(&steps, &want, actual, physical, next, None)?;
        Ok(out)
    }

    fn plug(&self, actual: &NodeState, p: &Port, open: bool, limits: &Limits) -> Plug {
        // The owner of an interface in use cannot be changed without cutting the machine off.
        let owner = match actual.links.get(&p.tap()).map(|l| &l.kind) {
            Some(LinkKind::Tap { owner }) if open => *owner,
            _ => limits.owner,
        };
        Plug { node: self.node.clone(), owner }
    }

    pub fn overview(&self, limits: &Limits) -> Result<Overview> {
        let d = self.in_effect()?.map_or_else(|| self.blank(), |s| s.desired);
        let cfg = compile(&d, &self.node)?;
        let (actual, env) = self.read_for(&cfg)?;
        let p = plan(&actual, &cfg.state);
        let (mut problems, mut warnings) = (Vec::new(), p.warnings);
        warnings.extend(d.warnings());
        warnings.extend(env.warnings.clone());
        if let Err(e) = check(&cfg.state, &p.steps, &env) {
            problems.extend(e.to_string().lines().map(str::to_string));
        }

        let mut names: BTreeMap<String, &str> = BTreeMap::new();
        for n in &d.networks {
            names.insert(n.bridge(), &n.name);
            names.extend(n.uplink(&self.node).map(|u| (u, n.name.as_str())));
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
                    None => problems.push(format!("There is no interface {i} on this node")),
                    Some(x) if !x.up => problems.push(format!("{i} is turned off")),
                    Some(x) if !x.carrier => problems.push(format!("{i} has no link: look at its cable")),
                    Some(_) => {}
                }
            }
            problems.extend(by_network.remove(n.name.as_str()).unwrap_or_default());
            Health { name: n.name.clone(), here: n.nodes().contains(&self.node.as_str()), mtu: d.mtu(n), problems }
        });
        let networks = networks.collect();
        let interfaces = env.ifaces.iter().filter(|(_, i)| i.physical).map(|(name, i)| Interface {
            name: name.clone(),
            up: i.up,
            carrier: i.carrier,
            mtu: i.mtu,
            needed: env.protected.get(name).cloned(),
            tagged: permitted(limits, &env, name, false),
            whole: permitted(limits, &env, name, true),
        });
        let interfaces = interfaces.collect();
        let ports = d.ports.iter().map(|p| PortState {
            vm: p.vm.clone(),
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
            ports,
            interfaces,
            addresses: env.addresses.keys().copied().collect(),
            pending: self.pending()?,
        })
    }
}
