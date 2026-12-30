//! Keeps the ports of `oxhive-net` in step with the machines.
//!
//! Each time it sends every card there is, instead of what changed: that way, whatever either
//! process missed while it was down is put right by the next call. The interfaces belong to the
//! kernel, so the traffic of running machines depends on neither of them.

use super::*;
use crate::model::Tap;
use crate::networks::{Connections, Joined, Net, Outside, Plugged};
use std::collections::BTreeSet;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::sync::Notify;

/// In case nobody tells us that the module is back.
const RECHECK: Duration = Duration::from_secs(60);
/// While it does not answer, so that what was changed meanwhile counts soon after it does.
const RETRY: Duration = Duration::from_secs(5);

#[derive(Default)]
pub(super) struct Ports {
    net: OnceLock<Net>,
    /// About to run: their process does not exist yet, but their ports have to.
    starting: Mutex<BTreeSet<u32>>,
    pub(super) changed: Notify,
    /// How many changes there have been, and how many of them the module knows.
    asked: AtomicU64,
    told: AtomicU64,
    /// Why the module could not be told the last time.
    problem: Mutex<Option<String>>,
    /// The limit of the cards of each machine that the module took the last time.
    pub(super) limits: Mutex<BTreeMap<u32, Option<u32>>>,
    /// The connections of each machine and container, on networks and on bridges of the node, the last time that they were counted.
    crowds: Mutex<[BTreeMap<u32, Crowd>; 2]>,
    /// Machines whose groups are others since the other nodes were told of them.
    regrouped: Mutex<BTreeSet<u32>>,
    /// One at a time, so that an older list never arrives after a newer one.
    turn: tokio::sync::Mutex<Answered<Vec<Plugged>>>,
    /// How many lists have been begun, of the networks and of the bridges of the node.
    begun: [AtomicU64; 2],
    /// The same for the cards on a bridge of the node. Whether it is known that none has an interface.
    outside: tokio::sync::Mutex<(bool, Answered<Vec<Joined>>)>,
    pub(super) members: Mutex<super::members::Known>,
    pub(super) on_left: OnceLock<super::members::Left>,
}

/// The last answer of the module, and which list it was for. Each list has every card and takes the module a while, so
/// those that waited while it had another one share the next: forty machines that start at once need two or three, not forty.
struct Answered<T>(u64, Option<T>);

impl<T> Default for Answered<T> {
    fn default() -> Self {
        Self(0, None)
    }
}

impl<T: Clone> Answered<T> {
    /// If its list was begun after the first `before`, so it had whatever there was when they were counted.
    fn after(&self, before: u64) -> Option<T> {
        self.1.clone().filter(|_| self.0 > before)
    }
}

#[derive(Clone, Copy)]
struct Crowd {
    limit: u32,
    refused: u64,
    last: Option<Instant>,
}

impl Crowd {
    /// Of all its cards.
    fn join(all: impl Iterator<Item = (u32, Option<Connections>)>) -> BTreeMap<u32, Self> {
        let mut out = BTreeMap::<u32, Self>::new();
        for (id, c) in all.filter_map(|(id, c)| Some((id, c?))) {
            let last = c.ago.and_then(|s| Instant::now().checked_sub(Duration::from_secs(s)));
            let had = out.entry(id).or_insert(Self { limit: c.limit, refused: 0, last });
            (had.refused, had.last) = (had.refused + c.refused, had.last.max(last));
        }
        out
    }
}

/// How the connections of a machine or container go.
#[derive(Clone, Debug, Serialize)]
pub struct CrowdView {
    /// The most that each of its cards may have open at once.
    pub limit: u32,
    /// Those that could not begin because of the limit, since it runs.
    pub refused: u64,
    /// Seconds since the last one that could not. Missing if there was none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ago: Option<u64>,
}

/// While it exists, the ports of the machine are kept.
pub(super) struct Hold<'a>(&'a Ports, u32);

impl Drop for Hold<'_> {
    fn drop(&mut self) {
        self.0.starting.lock().unwrap().remove(&self.1);
        self.0.check();
    }
}

impl Ports {
    fn check(&self) {
        self.asked.fetch_add(1, Ordering::SeqCst);
        self.changed.notify_one();
    }

    /// Somebody may have written a group, or brought one back.
    pub(super) fn rewritten(&self) {
        let mut known = self.members.lock().unwrap();
        known.settled = false;
        self.check();
    }

    /// Whether nothing was asked for since `asked`.
    pub(super) fn still(&self, asked: u64) -> bool {
        self.asked.load(Ordering::SeqCst) == asked
    }
}

fn named(vm: &Vm) -> impl Iterator<Item = &crate::model::Card> {
    vm.settings.networks.iter().filter(|c| matches!(c.network, Network::Named { .. }))
}

fn bridged(vm: &Vm) -> impl Iterator<Item = &crate::model::Card> {
    vm.settings.networks.iter().filter(|c| matches!(c.network, Network::Bridge { .. }))
}

/// The addresses that a machine has written, each with its network.
pub(crate) fn written(s: &crate::model::Settings) -> Vec<(String, std::net::Ipv4Addr)> {
    let of = |c: &crate::model::Card| match &c.network {
        Network::Named { network, addresses, .. } => addresses.iter().map(|a| (network.clone(), *a)).collect(),
        _ => vec![],
    };
    s.networks.iter().flat_map(of).collect()
}

impl Manager {
    /// Refuses at once what would be refused when it starts: an address that another one that is running has. One
    /// that is off does not count, because two may take turns. `before` is what it had, which it may keep.
    /// Who the other one is, is only told to whoever sees it.
    pub(crate) fn check_addresses(&self, id: Option<u32>, before: &[(String, std::net::Ipv4Addr)], after: &[(String, std::net::Ipv4Addr)]) -> Result<()> {
        let new: Vec<_> = after.iter().filter(|a| !before.contains(a)).collect();
        if new.is_empty() {
            return Ok(());
        }
        let machines = self.entries().into_iter().filter(|e| e.is_connected()).map(|e| { let v = e.vm(); (v.id, v.settings.name.clone(), written(&v.settings)) });
        for (other, name, has) in machines.chain(self.running_box_addresses()).filter(|(other, ..)| Some(*other) != id) {
            if let Some((network, ip)) = new.iter().find(|a| has.contains(a)) {
                return Err(Error::conflict(if crate::users_api::me().access.sees(other) {
                    format!("{ip} on the network {network} is the address of {name} ({other}), which is running: choose another one, or stop it first")
                } else {
                    format!("{ip} is already in use on the network {network}: choose another one")
                }));
            }
        }
        Ok(())
    }

    /// The ports of this node that `s` adds are free. It is asked before anything is saved: with one in use the machine would not start, and
    /// whoever restarts it to have the port would find it off. One that is off may have that of another machine, if they never run together.
    pub(crate) fn check_node_ports(&self, now: &VmView, s: &Settings) -> Result<()> {
        let id = now.id();
        let has = |s: &Settings, port: u16| s.forwards().any(|f| f.host == port);
        let had = |port| has(now.settings(), port) || now.next().is_some_and(|n| has(n, port));
        for f in s.forwards().filter(|f| !had(f.host)) {
            let of_another = || self.entries().into_iter().filter(|e| e.vm().id != id).any(|e| has(&e.vm().settings, f.host));
            if std::net::TcpListener::bind(("127.0.0.1", f.host)).is_err() && (now.is_running() || !of_another()) {
                return Err(Error::conflict(format!("Host port {} is in use: choose another one", f.host)));
            }
        }
        Ok(())
    }

    /// Only once, before anything starts.
    pub fn use_net(&self, net: Net) {
        let _ = self.ports.net.set(net);
    }

    pub fn net(&self) -> Option<Net> {
        self.ports.net.get().cloned()
    }

    /// Asks for a check soon.
    pub fn check_ports(&self) {
        self.ports.check();
    }

    /// Waits until the module knows of every change that there was when it was asked.
    pub async fn ports_told(&self) -> Result<()> {
        let asked = self.ports.asked.load(Ordering::SeqCst);
        if self.ports.told.load(Ordering::SeqCst) < asked {
            self.sync_ports().await?;
        }
        Ok(())
    }

    /// Whether a machine or a container has a card on a network of the module.
    pub fn is_on_networks(&self, id: u32) -> bool {
        self.entry(id).is_ok_and(|e| named(&e.vm()).next().is_some()) || self.known_box(id).is_some_and(|v| v.settings.networks.iter().any(|n| matches!(n, oxhive_box::proto::BoxNetwork::Named { .. })))
    }

    /// After one that was on them is deleted. The module takes it out of its groups, and whoever goes to change the networks next would be
    /// told that somebody changed them meanwhile. A module that does not answer does not keep the deletion from ending: it is said.
    pub async fn tell_gone(&self) -> Option<String> {
        self.net()?;
        self.check_ports();
        let told = tokio::time::timeout(Duration::from_secs(5), self.ports_told()).await;
        (!matches!(told, Ok(Ok(())))).then(|| "It is deleted, but the network module does not answer, so the groups of the firewall still name it. It is taken out of them when that module answers".into())
    }

    /// Everything there is for the module: its ports, the networks between nodes, and the cards
    /// that cannot be on theirs.
    fn cards(&self) -> Result<(Value, Value, Vec<Plugged>)> {
        let starting = self.ports.starting.lock().unwrap().clone();
        let mut vms: Vec<_> = self.entries().iter().map(|e| (e.runtime().is_some(), e.vm())).collect();
        // Those of another node have their ports before their memory arrives.
        for vm in self.arriving() {
            if !vms.iter().any(|(_, v)| v.id == vm.id) {
                vms.push((true, vm));
            }
        }
        let ids: Vec<_> = vms.iter().map(|(_, v)| v.id).chain(self.box_ids()).collect();
        // Also those that are apart: that one is in no group has to be known before somebody puts it in one.
        let here: Vec<_> = vms.iter().map(|(_, v)| (v.id, v.identity.clone())).chain(self.boxes_here()).collect();
        let every = self.every_card(vms.iter().map(|(_, v)| v));
        // Those that are apart have no port: they would take that of the original, here or on another node.
        let apart: BTreeSet<_> = self.entries().iter().filter(|e| e.is_off_networks()).map(|e| e.vm().id).collect();
        vms.retain(|(_, v)| !apart.contains(&v.id));
        // Two machines may have the same address (a restored one keeps it): the first one wins.
        vms.sort_by_key(|(runs, v)| (!runs, !starting.contains(&v.id), v.id));
        let bound = self.bound();
        let going = |id, coming| bound.iter().find(|(vm, _, c)| *vm == id && *c == coming).map(|(_, node, _)| node.clone());
        let arriving: Vec<_> = self.arriving().iter().map(|v| v.id).collect();
        let plugs: Vec<_> = vms.iter().filter(|(_, v)| !v.template).flat_map(|(_, vm)| named(vm).filter_map(|c| {
            let Network::Named { network, addresses, any_address, .. } = &c.network else { return None };
            Some(super::shared::Plug {
                vm: vm.id, name: vm.settings.name.clone(), network: network.clone(), mac: vm.mac(c), fixed: addresses.clone(), any_address: *any_address,
                arriving: arriving.contains(&vm.id), coming_from: going(vm.id, true), moving_to: going(vm.id, false), epoch: self.ha.epoch_of(vm),
            })
        })).chain(self.box_plugs()).collect();
        let (given, shared) = self.shared.prepare(&self.nodes, &plugs, every)?;
        let (mut cards, mut refused) = (vec![], vec![]);
        for (runs, vm) in vms.iter().filter(|(_, v)| !v.template) {
            for c in named(vm) {
                let Network::Named { network, addresses, any_address, dhcp_server, .. } = &c.network else { continue };
                let addresses = match given.get(&(vm.id, network.clone())) {
                    Some(Ok(ips)) => ips,
                    Some(Err(why)) => {
                        refused.push(Plugged { vm: vm.id, network: network.clone(), tap: None, mtu: 0, error: Some(why.clone()), given: None, groups: BTreeSet::new(), connections: None });
                        continue;
                    }
                    None => addresses,
                };
                let mut card = json!({
                    "vm": vm.id, "name": crate::seed::hostname_from(&vm.settings.name), "network": network, "mac": vm.mac(c), "ips": addresses, "any_address": any_address,
                    "dhcp_server": dhcp_server, "running": *runs || starting.contains(&vm.id),
                });
                // An earlier module takes the ones that have none.
                if let Some(l) = vm.settings.resources.and_then(|r| r.network_limit) {
                    card["limit"] = l.into();
                }
                if let Some(l) = vm.settings.resources.and_then(|r| r.connection_limit) {
                    card["connections"] = l.into();
                }
                cards.push(card);
            }
        }
        let (of_boxes, not_theirs) = self.box_cards(&given, |id| starting.contains(&id));
        cards.extend(of_boxes);
        refused.extend(not_theirs);
        let (mut all, came) = (json!({ "vms": ids, "cards": cards }), self.groups_that_came(&here));
        // An earlier module takes the list without them.
        if !came.is_empty() {
            all["came"] = json!(came);
        }
        Ok((all, shared, refused))
    }

    /// Of the machines and containers of this node, on or off and on any network. Nothing if there may be more.
    fn every_card<'a>(&self, vms: impl Iterator<Item = &'a Vm>) -> Option<BTreeSet<String>> {
        if !self.lost.is_empty() || self.entries().iter().any(|e| e.unread().is_some()) {
            return None;
        }
        let of_boxes = self.box_macs()?;
        Some(vms.flat_map(|vm| vm.all_cards().map(move |c| vm.mac(c))).chain(of_boxes).collect())
    }

    /// The limit that the cards of a machine have now, which may not be the one chosen, and what has none
    /// and why. Nothing instead of the first if it is not known.
    pub(super) fn limit_of_cards(&self, vm: &Vm) -> (Option<Option<u32>>, Vec<String>) {
        let chosen = vm.settings.resources.and_then(|r| r.network_limit);
        let mut out: Vec<_> = vm.settings.networks.iter().filter(|c| chosen.is_some() && !matches!(c.network, Network::Named { .. }))
            .map(|c| format!("Its card on {}: only those on networks of the node can have a limit", c.network.describe())).collect();
        if vm.settings.resources.is_some_and(|r| r.connection_limit.is_some()) {
            out.extend(vm.settings.networks.iter().filter(|c| matches!(c.network, Network::User { .. })).map(|_| "Its card on NAT: its open connections have the limit of the open files of its process, not the one chosen".into()));
        }
        if named(vm).next().is_none() {
            return (Some(None), out);
        }
        let now = self.ports.limits.lock().unwrap().get(&vm.id).copied();
        let why = self.ports.problem.lock().unwrap().clone().unwrap_or_else(|| "the network module has not answered yet".into());
        match now {
            Some(l) if l == chosen => {}
            Some(_) => out.push(format!("Its network: the limit just chosen does not count yet: {why}")),
            None => out.push(format!("Its network: the limit that its cards have now is not known: {why}")),
        }
        (now, out)
    }

    /// Nothing if nobody counts them.
    pub(super) fn crowd(&self, id: u32) -> Option<CrowdView> {
        let [a, b] = &*self.ports.crowds.lock().unwrap();
        let (a, b) = (a.get(&id), b.get(&id));
        let limit = a.or(b)?.limit;
        let all = || a.into_iter().chain(b);
        Some(CrowdView { limit, refused: all().map(|c| c.refused).sum(), ago: all().filter_map(|c| c.last).max().map(|t| t.elapsed().as_secs()) })
    }

    /// The ports of `id` stay while this is kept, even if it does not run yet.
    pub(super) fn hold_ports(&self, id: u32) -> Hold<'_> {
        self.ports.starting.lock().unwrap().insert(id);
        Hold(&self.ports, id)
    }

    pub(super) async fn sync_ports(&self) -> Result<Vec<Plugged>> {
        let net = self.net().ok_or_else(|| Error::conflict("The network module (oxhive-net) is not configured on this node"))?;
        let begun = &self.ports.begun[0];
        let before = begun.load(Ordering::SeqCst);
        let mut turn = self.ports.turn.lock().await;
        if let Some(ports) = turn.after(before) {
            return Ok(ports);
        }
        // Before anything is read for it.
        let this = begun.fetch_add(1, Ordering::SeqCst) + 1;
        let asked = self.ports.asked.load(Ordering::SeqCst);
        let (cards, shared, refused) = self.cards()?;
        self.share_networks(&net, &shared).await?;
        let here = cards["vms"].as_array().into_iter().flatten().filter_map(|v| Some(v.as_u64()? as u32)).collect();
        let leaving = self.leaving(&net, &here).await?;
        let reply = net.call("PUT", "/v1/vm/ports", &cards, 60).await?;
        self.left_groups_told(leaving, here, asked).await;
        let mut ports: Vec<Plugged> = serde_json::from_value(reply)?;
        self.ports.crowds.lock().unwrap()[0] = Crowd::join(ports.iter().map(|p| (p.vm, p.connections)));
        let limits: BTreeMap<_, _> = cards["cards"].as_array().into_iter().flatten().filter_map(|c| Some((c["vm"].as_u64()? as u32, c["limit"].as_u64().map(|l| l as u32)))).collect();
        *self.ports.problem.lock().unwrap() = None;
        let came = serde_json::from_value(cards["came"].clone()).unwrap_or_default();
        self.ports.regrouped.lock().unwrap().extend(self.groups_are(&ports, &came));
        let changed = { let mut had = self.ports.limits.lock().unwrap(); std::mem::replace(&mut *had, limits) != *had };
        if changed {
            self.share_again();
        }
        ports.extend(refused);
        self.ports.told.fetch_max(asked, Ordering::SeqCst);
        *turn = Answered(this, Some(ports.clone()));
        Ok(ports)
    }

    /// Those on a bridge of the node of the machines that run, start or arrive.
    fn on_bridges(&self) -> Vec<Value> {
        let starting = self.ports.starting.lock().unwrap().clone();
        let mut vms: Vec<_> = self.entries().iter().map(|e| (e.is_connected(), e.vm())).filter(|(runs, v)| *runs || starting.contains(&v.id)).map(|(_, v)| v).collect();
        for vm in self.arriving() {
            if !vms.iter().any(|v| v.id == vm.id) {
                vms.push(vm);
            }
        }
        vms.iter().flat_map(|vm| bridged(vm).filter_map(|c| {
            let Network::Bridge { bridge, .. } = &c.network else { return None };
            let mut card = json!({ "vm": vm.id, "mac": vm.mac(c), "bridge": bridge });
            if let Some(l) = vm.settings.resources.and_then(|r| r.connection_limit) {
                card["connections"] = l.into();
            }
            Some(card)
        })).collect()
    }

    /// Nobody waits for the rest of the networks here, so that these cards work without them.
    async fn sync_bridges(&self) -> Result<Vec<Joined>> {
        let begun = &self.ports.begun[1];
        let before = begun.load(Ordering::SeqCst);
        let mut outside = self.ports.outside.lock().await;
        let (none, last) = &mut *outside;
        if let Some(cards) = last.after(before) {
            return Ok(cards);
        }
        let this = begun.fetch_add(1, Ordering::SeqCst) + 1;
        let cards = self.on_bridges();
        if cards.is_empty() && *none {
            return Ok(vec![]);
        }
        let net = self.net().ok_or_else(|| Error::conflict("The network module (oxhive-net) is not configured on this node"));
        let reply = match net {
            Ok(net) => net.call("PUT", "/v1/vm/outside", &json!({ "cards": cards }), 60).await,
            Err(e) => Err(e),
        };
        let reply: Outside = match reply {
            Ok(r) => serde_json::from_value(r)?,
            // Nobody misses it.
            Err(_) if cards.is_empty() => return Ok(vec![]),
            Err(e) if e.status == axum::http::StatusCode::NOT_FOUND => {
                return Err(Error::conflict("The network module (oxhive-net) that is running is older than Oxhive and does not know how to do it: restart it"));
            }
            Err(e) => return Err(e),
        };
        *none = cards.is_empty() && reply.left == 0;
        self.ports.crowds.lock().unwrap()[1] = Crowd::join(reply.cards.iter().map(|c| (c.vm, c.connections)));
        *last = Answered(this, Some(reply.cards.clone()));
        Ok(reply.cards)
    }

    /// Gets the interfaces for a machine that is about to start and writes them in `vm`. Keep
    /// the result until its process is recorded.
    pub(super) async fn plug(&self, vm: &mut Vm) -> Result<Option<Hold<'_>>> {
        let id = vm.id;
        let (first, on_bridge) = (named(vm).next().map(|c| c.network.describe()), bridged(vm).next().map(|c| c.network.describe()));
        if first.is_none() && on_bridge.is_none() {
            return Ok(None);
        }
        self.ports.starting.lock().unwrap().insert(id);
        let hold = Hold(&self.ports, id);
        if let Some(what) = on_bridge {
            let joined = self.sync_bridges().await.map_err(|e| Error { message: format!("This machine uses {what}. {}", e.message), ..e })?;
            let macs: Vec<_> = vm.settings.networks.iter().map(|c| vm.mac(c)).collect();
            for (c, mac) in vm.settings.networks.iter_mut().zip(macs) {
                let what = c.network.describe();
                let Network::Bridge { tap, .. } = &mut c.network else { continue };
                let refused = |m: &str| Error::conflict(format!("This machine cannot use {what}: {m}"));
                let got = joined.iter().find(|j| j.vm == id && j.mac.eq_ignore_ascii_case(&mac)).ok_or_else(|| refused("the network module did not answer about it"))?;
                if let Some(e) = &got.error {
                    return Err(refused(e));
                }
                let name = got.tap.clone().filter(|t| is_safe_name(t, 15)).ok_or_else(|| refused("there is no interface for it"))?;
                *tap = Some(Tap { name, mtu: got.mtu, given: None });
            }
        }
        let Some(first) = first else { return Ok(Some(hold)) };
        let ports = self.sync_ports().await.map_err(|e| Error { message: format!("This machine uses {first}. {}", e.message), ..e })?;
        for c in &mut vm.settings.networks {
            let what = c.network.describe();
            let Network::Named { network, tap, .. } = &mut c.network else { continue };
            let port = ports.iter().find(|p| p.vm == id && p.network == *network);
            let refused = |m: &str| Error::conflict(format!("This machine cannot use {what}: {m}"));
            let port = port.ok_or_else(|| refused("the network module did not answer about it"))?;
            if let Some(e) = &port.error {
                return Err(refused(e));
            }
            let name = port.tap.clone().filter(|t| is_safe_name(t, 15)).ok_or_else(|| refused("there is no interface for it"))?;
            *tap = Some(Tap { name, mtu: port.mtu, given: port.given.clone() });
        }
        Ok(Some(hold))
    }

    /// Whether this node has the networks of a machine that wants to come, and it only brings what is its own.
    pub(super) async fn check_networks(&self, vm: &Vm) -> Result<()> {
        self.require_only_its_own(vm)?;
        self.require_networks(self.unshared_networks(vm)?).await
    }

    fn unshared_networks<'a>(&self, vm: &'a Vm) -> Result<Vec<&'a String>> {
        let mut wanted: Vec<&String> = vec![];
        for c in named(vm) {
            let Network::Named { network, .. } = &c.network else { continue };
            match self.is_known_there(vm, c, network) {
                Some(true) => {}
                Some(false) => return Err(Error::conflict(format!("Network {network} is between nodes here, and the machine is on another one with that name"))),
                None => wanted.push(network),
            }
        }
        Ok(wanted)
    }

    /// The same for a protected machine. `theirs` are the networks between nodes that it was on,
    /// by name, if it comes from another node.
    pub(super) async fn check_networks_again(&self, vm: &Vm, theirs: Option<&BTreeMap<String, String>>) -> Result<()> {
        let mut wanted = vec![];
        for c in named(vm) {
            let Network::Named { network, .. } = &c.network else { continue };
            let here = self.shared_id(network);
            if let Some(theirs) = theirs
                && theirs.get(network) != here.as_ref()
            {
                return Err(Error::conflict(match here {
                    Some(_) => format!("Network {network} is between nodes here, and the machine is on another one with that name"),
                    None if theirs.contains_key(network) => format!("Network {network} does not reach this node, or it has not been accepted here"),
                    None => unreachable!("they would be equal"),
                }));
            }
            if here.is_none() {
                wanted.push(network);
            } else if theirs.is_some() && self.is_known_there(vm, c, network) != Some(true) {
                // It would be given another address.
                return Err(Error::conflict(format!("This node has not been told yet of the card of this machine on network {network}")));
            }
        }
        self.require_networks(wanted).await
    }

    /// For a machine that is not here yet. Those between nodes were accepted here, or they would not be known.
    pub(super) async fn require_known_networks(&self, cards: &[crate::model::Card]) -> Result<()> {
        let wanted = cards.iter().filter_map(|c| match &c.network {
            Network::Named { network, .. } if self.shared_id(network).is_none() => Some(network),
            _ => None,
        });
        self.require_networks(wanted.collect()).await
    }

    async fn require_networks(&self, wanted: Vec<&String>) -> Result<()> {
        if wanted.is_empty() {
            return Ok(());
        }
        let net = self.net().ok_or_else(|| Error::conflict("The network module (oxhive-net) is not configured on this node"))?;
        let state = net.call("GET", "/v1/vm/state", &Value::Null, 15).await?;
        let has = |name: &String| state["intent"]["networks"].as_array().is_some_and(|l| l.iter().any(|n| n["name"] == **name));
        match wanted.iter().find(|n| !has(n)) {
            Some(n) => Err(Error::conflict(format!("This node has no network {n}: create it here first, or accept it if it is between nodes"))),
            None => Ok(()),
        }
    }

    pub async fn watch_ports(self: Arc<Self>) {
        let mut last = String::new();
        loop {
            let outside = self.sync_bridges().await.err().map(|e| e.message);
            let error = match self.sync_ports().await {
                Ok(_) => String::new(),
                // Nobody misses it.
                Err(e) if !self.entries().iter().any(|x| named(&x.vm()).next().is_some()) => { drop(e); String::new() }
                Err(e) => e.message,
            };
            let error = if error.is_empty() { outside.unwrap_or_default() } else { error };
            let regrouped = std::mem::take(&mut *self.ports.regrouped.lock().unwrap());
            for id in regrouped {
                if let Ok(e) = self.entry(id) {
                    self.groups_changed(&e);
                }
            }
            if error != last {
                *self.ports.problem.lock().unwrap() = Some(error.clone()).filter(|e| !e.is_empty());
                self.share_again();
                eprintln!("{}", if error.is_empty() { "The ports of the machines are up to date again.".into() } else { format!("Warning: cannot check the ports of the machines. {error}") });
                last = error;
            }
            let _ = tokio::time::timeout(if last.is_empty() { RECHECK } else { RETRY }, self.ports.changed.notified()).await;
            // Several changes usually come together.
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::backup::tests::Lab;
    use super::super::copy_live;
    use super::*;
    use crate::auth::Identity;
    use crate::users::{Access, Role};
    use crate::users_api::as_whoever;

    /// Both with the same network address, as after restoring one beside its original.
    #[tokio::test(flavor = "multi_thread")]
    async fn one_that_is_apart_takes_nothing_from_its_original() {
        let lab = Lab::new().await;
        let m = lab.0.clone();
        let cards = json!([{ "mode": "named", "network": "red", "addresses": ["10.9.0.5"] }, { "mode": "bridge", "bridge": "br0" }]);
        let settings = json!({ "name": "copy", "cores": 1, "memory_mib": 64, "networks": cards });
        m.create(Some(101), serde_json::from_value(settings).unwrap(), vec![]).await.unwrap();
        let (original, copy) = (m.entry(100).unwrap(), m.entry(101).unwrap());
        original.vm.write().unwrap().settings.networks = copy.vm().settings.networks;
        let macs = |e: &Entry| { let v = e.vm(); v.settings.networks.iter().map(|c| v.mac(c)).collect::<Vec<_>>() };
        copy.vm.write().unwrap().address_of = Some(original.vm().address_of.unwrap_or(100));
        assert_eq!(macs(&original), macs(&copy));

        let runs = |e: &Entry| {
            let r = Runtime { pid: u32::MAX, qmp: Endpoint::Tcp(1), status: "running".into(), cpu: 0., memory: 0, started: 0, confinement: None, nat: None, folders: vec![], held: false, level: None };
            *e.runtime.write().unwrap() = Some(r);
        };
        let state = |joined: bool, out: bool| {
            let v = json!({ "state": "person", "why": null, "joined": joined, "out": out, "changed": [], "same": [] });
            std::fs::write(m.vm_dir(101).join(copy_live::FILE), v.to_string()).unwrap();
            *copy.apart.write().unwrap() = copy_live::read(&m.vm_dir(101));
        };
        let told = || {
            let all = m.cards().unwrap().0;
            assert_eq!(all["vms"], json!([100, 101]), "it is not gone");
            all["cards"].as_array().unwrap().iter().map(|c| c["vm"].as_u64().unwrap()).collect::<Vec<_>>()
        };
        // It is asked by a person, who is told whose it is only if they see that machine.
        let written_by = async |vms: Option<u32>| {
            let access = Access { role: Role::Administrator, vms: vms.map(|id| [id].into()) };
            let who = Identity { user: "ana".into(), access: access.into(), session: Some("s".into()), token: None };
            as_whoever(Some(Arc::new(who)), async { m.check_addresses(None, &[], &[("red".into(), "10.9.0.5".parse().unwrap())]) }).await
        };
        runs(&copy);
        // Until somebody connects it, and then until it has another process.
        for (joined, out) in [(false, true), (true, true)] {
            state(joined, out);
            assert_eq!((told(), m.on_bridges().len()), (vec![100], 0), "{joined}");
            assert_eq!(m.address_clash(&original.vm()), None);
            written_by(None).await.unwrap();
        }
        state(true, false);
        assert_eq!((told(), m.on_bridges().len()), (vec![101, 100], 1), "the one that runs is first");
        assert!(m.address_clash(&original.vm()).is_some());
        let (all, some) = (written_by(None).await.unwrap_err().message, written_by(Some(100)).await.unwrap_err().message);
        assert!(all.contains("copy (101)") && some.contains("already in use") && !some.contains("copy"), "{all} | {some}");
        // Off, but not connected yet.
        *copy.runtime.write().unwrap() = None;
        state(false, false);
        assert_eq!(told(), [100]);
        lab.end().await;
    }

    /// Whoever waits for its turn has the answer of a list that was begun after it asked, with its card, and never of one from before.
    #[tokio::test(flavor = "multi_thread")]
    async fn those_that_wait_share_the_next_list() {
        use super::super::migrate::tests::groups::module;
        let lab = Lab::new().await;
        let m = lab.0.clone();
        module(&m, &[]);
        let e = m.entry(100).unwrap();
        let has = |on: bool| {
            let mut vm = e.vm();
            vm.settings.networks = serde_json::from_value(if on { json!([{ "mode": "named", "network": "red" }]) } else { json!([]) }).unwrap();
            m.save(&e, vm).unwrap();
        };
        let begun = || m.ports.begun[0].load(Ordering::SeqCst);
        // One after the other, each has its own.
        for on in [true, false, true, false] {
            has(on);
            let before = begun();
            assert_eq!(m.sync_ports().await.unwrap().len(), usize::from(on));
            assert_eq!(begun(), before + 1);
        }
        let turn = m.ports.turn.lock().await;
        let before = begun();
        let all: Vec<_> = (0..40).map(|_| { let m = m.clone(); tokio::spawn(async move { m.sync_ports().await.map(|p| p.len()) }) }).collect();
        tokio::time::sleep(Duration::from_millis(500)).await;
        has(true);
        drop(turn);
        for a in all {
            assert_eq!(a.await.unwrap().unwrap(), 1);
        }
        assert_eq!(begun(), before + 1);
        lab.end().await;
    }

    /// From the backup itself. The groups that are offered wait too, whoever is first: the person that connects it or
    /// the one that puts it in the group.
    #[tokio::test(flavor = "multi_thread")]
    async fn one_restored_beside_its_original_is_in_no_group_until_it_is_connected() {
        use super::super::migrate::tests::groups::module;
        let lab = Lab::new().await;
        let m = lab.0.clone();
        let table = module(&m, &["db", "web"]);
        let e = m.entry(100).unwrap();
        let mut vm = e.vm();
        vm.settings.networks = serde_json::from_value(json!([{ "mode": "named", "network": "red" }])).unwrap();
        m.save(&e, vm).unwrap();
        for g in table.lock().unwrap().values_mut() {
            assert!(g.insert(100));
        }
        m.sync_ports().await.unwrap();
        m.backup(100, false).await.unwrap();
        let backup = lab.newest().await["id"].as_str().unwrap().to_string();
        let is_in = |id: u32| table.lock().unwrap().iter().filter(|(_, g)| g.contains(&id)).map(|(n, _)| n.clone()).collect::<Vec<_>>();
        let port = |id: u32| m.cards().unwrap().0["cards"].as_array().unwrap().iter().any(|c| c["vm"] == id);
        let counts = |id: u32| m.groups_of(&m.entry(id).unwrap().vm()).unwrap_or_default().into_iter().collect::<Vec<_>>();
        let offered = |id: u32| m.left_groups_view().as_array().unwrap().iter().find(|l| l["vm"] == id).map(|l| l["groups"].clone());

        for connected_first in [true, false] {
            let id = m.restore_backup(backup.clone(), None, true, vec![]).await.unwrap();
            assert!(m.entry(id).unwrap().is_apart());
            m.sync_ports().await.unwrap();
            assert!(is_in(id).is_empty() && !port(id) && counts(id).is_empty());
            m.take_groups(&m.entry(id).unwrap().vm(), "far", Some(&json!(["web"])), net_groups::Trust::Copy);
            m.sync_ports().await.unwrap();
            assert!(is_in(id).is_empty() && !port(id) && offered(id) == Some(json!(["web"])));
            let accept = async || {
                table.lock().unwrap().get_mut("web").unwrap().insert(id);
                m.sync_ports().await.unwrap();
            };
            let connect = async || {
                m.connect_isolated(id).await.unwrap();
                m.sync_ports().await.unwrap();
            };
            if connected_first {
                connect().await;
                assert!(port(id) && counts(id).is_empty() && offered(id).is_some(), "nobody has accepted it");
                accept().await;
            } else {
                accept().await;
                assert!(!port(id) && counts(id).is_empty() && offered(id).is_some(), "it is written, and it counts for nothing");
                connect().await;
            }
            assert!(port(id) && offered(id).is_none());
            assert_eq!((is_in(id), counts(id)), (vec!["web".to_string()], vec!["web".to_string()]), "{connected_first}");
        }
        assert_eq!((is_in(100), counts(100).len()), (vec!["db".to_string(), "web".into()], 2), "its original loses nothing");
        lab.end().await;
    }
}
