//! Keeps the ports of `oxhive-net` in step with the machines.
//!
//! Each time it sends every card there is, instead of what changed: that way, whatever either
//! process missed while it was down is put right by the next call. The interfaces belong to the
//! kernel, so the traffic of running machines depends on neither of them.

use super::*;
use crate::model::Tap;
use crate::networks::{Net, Plugged};
use std::collections::BTreeSet;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::sync::Notify;

/// In case nobody tells us that the module is back.
const RECHECK: Duration = Duration::from_secs(60);

#[derive(Default)]
pub(super) struct Ports {
    net: OnceLock<Net>,
    /// About to run: their process does not exist yet, but their ports have to.
    starting: Mutex<BTreeSet<u32>>,
    pub(super) changed: Notify,
    /// How many changes there have been, and how many of them the module knows.
    asked: AtomicU64,
    told: AtomicU64,
    /// One at a time, so that an older list never arrives after a newer one.
    turn: tokio::sync::Mutex<()>,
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
}

fn named(vm: &Vm) -> impl Iterator<Item = &crate::model::Card> {
    vm.settings.networks.iter().filter(|c| matches!(c.network, Network::Named { .. }))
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
        let machines = self.entries().into_iter().filter(|e| e.runtime().is_some()).map(|e| { let v = e.vm(); (v.id, v.settings.name.clone(), written(&v.settings)) });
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
        let (given, shared) = self.shared.prepare(&self.nodes, &plugs)?;
        let (mut cards, mut refused) = (vec![], vec![]);
        for (runs, vm) in vms.iter().filter(|(_, v)| !v.template) {
            for c in named(vm) {
                let Network::Named { network, addresses, any_address, dhcp_server, .. } = &c.network else { continue };
                let addresses = match given.get(&(vm.id, network.clone())) {
                    Some(Ok(ips)) => ips,
                    Some(Err(why)) => {
                        refused.push(Plugged { vm: vm.id, network: network.clone(), tap: None, mtu: 0, error: Some(why.clone()), given: None });
                        continue;
                    }
                    None => addresses,
                };
                cards.push(json!({
                    "vm": vm.id, "name": crate::seed::hostname_from(&vm.settings.name), "network": network, "mac": vm.mac(c), "ips": addresses, "any_address": any_address,
                    "dhcp_server": dhcp_server, "running": *runs || starting.contains(&vm.id),
                }));
            }
        }
        let (of_boxes, not_theirs) = self.box_cards(&given, |id| starting.contains(&id));
        cards.extend(of_boxes);
        refused.extend(not_theirs);
        Ok((json!({ "vms": ids, "cards": cards }), shared, refused))
    }

    /// The ports of `id` stay while this is kept, even if it does not run yet.
    pub(super) fn hold_ports(&self, id: u32) -> Hold<'_> {
        self.ports.starting.lock().unwrap().insert(id);
        Hold(&self.ports, id)
    }

    pub(super) async fn sync_ports(&self) -> Result<Vec<Plugged>> {
        let net = self.net().ok_or_else(|| Error::conflict("The network module (oxhive-net) is not configured on this node"))?;
        let _turn = self.ports.turn.lock().await;
        let asked = self.ports.asked.load(Ordering::SeqCst);
        let (cards, shared, refused) = self.cards()?;
        self.share_networks(&net, &shared).await?;
        let reply = net.call("PUT", "/v1/vm/ports", &cards, 60).await?;
        let mut ports: Vec<Plugged> = serde_json::from_value(reply)?;
        ports.extend(refused);
        self.ports.told.fetch_max(asked, Ordering::SeqCst);
        Ok(ports)
    }

    /// Gets the interfaces for a machine that is about to start and writes them in `vm`. Keep
    /// the result until its process is recorded.
    pub(super) async fn plug(&self, vm: &mut Vm) -> Result<Option<Hold<'_>>> {
        let id = vm.id;
        let Some(first) = named(vm).next().map(|c| c.network.describe()) else { return Ok(None) };
        self.ports.starting.lock().unwrap().insert(id);
        let hold = Hold(&self.ports, id);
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

    /// Whether this node has the networks of a machine that wants to come.
    pub(super) async fn check_networks(&self, vm: &Vm) -> Result<()> {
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
            let error = match self.sync_ports().await {
                Ok(_) => String::new(),
                // Nobody misses it.
                Err(e) if !self.entries().iter().any(|x| named(&x.vm()).next().is_some()) => { drop(e); String::new() }
                Err(e) => e.message,
            };
            if error != last {
                eprintln!("{}", if error.is_empty() { "The ports of the machines are up to date again.".into() } else { format!("Warning: cannot check the ports of the machines. {error}") });
                last = error;
            }
            let _ = tokio::time::timeout(RECHECK, self.ports.changed.notified()).await;
            // Several changes usually come together.
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }
}
