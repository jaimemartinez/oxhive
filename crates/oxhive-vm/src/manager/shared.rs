//! Networks between nodes: tells the other nodes what there is here, keeps what they say and hands
//! it all to `oxhive-net`. What is decided is in `crate::shared`.
//!
//! What was last heard is kept on disk, so that a node that starts without seeing the others goes
//! on with what they had agreed.

use super::*;
use crate::model::{Card as Socket, CardMac};
use crate::nodes::{Link, Peer};
use crate::shared::{Card, Claim, Definition, EXITS, SharedEdit, Holders, MAX_CARDS, MTU, Member, Order, compare, is_hex};
use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use tokio::sync::Notify;

/// Name of the protocol, which says that a connection is for this.
pub const PROTOCOL: &[u8] = b"oxhive-networks/1";
/// Besides telling every change at once. Without networks it is only to know of invitations.
const ROUND: Duration = Duration::from_secs(10);
const IDLE_ROUND: Duration = Duration::from_secs(60);
const ANSWER: Duration = Duration::from_secs(10);
/// After this long without news of a node it does not keep its machines from starting elsewhere.
const SILENCE: Duration = Duration::from_secs(35);
/// A node that has just started waits this long for its module before it speaks. Less than what the others take for silence.
const UNSURE: Duration = Duration::from_secs(20);
/// An address that nobody has, according to everybody and for this long, can be given again.
const REST: Duration = Duration::from_secs(60);
const MAX_NETWORKS: usize = 64;
/// What this version can do that others may not. Nothing that another node does not understand may
/// be turned on in a network that it is in.
const UNDERSTANDS: [&str; 5] = [crate::shared::IPV6, crate::shared::NAMES, EXITS, "newer-networks", RETURNS];
/// It can receive while it runs a machine that gives its free memory back.
const RETURNS: &str = "memory-returns";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct State {
    networks: BTreeMap<String, Joined>,
    /// By fingerprint.
    heard: BTreeMap<String, Heard>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Joined {
    definition: Definition,
    /// Otherwise it is only an invitation.
    accepted: bool,
    /// Who invited.
    from: Option<String>,
    /// By card, also of the machines that are off.
    #[serde(default)]
    addresses: BTreeMap<String, Vec<Ipv4Addr>>,
    /// Of ours, no longer here: they may have gone to another node.
    #[serde(default)]
    resting: BTreeSet<Ipv4Addr>,
    /// Other versions that do not follow from this one, by the node that has them.
    #[serde(default)]
    conflicts: BTreeMap<String, Definition>,
}

/// What another node said the last time.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Heard {
    /// Public key and port of its encrypted interface.
    key: Option<(String, u16)>,
    at: Option<IpAddr>,
    networks: BTreeMap<String, Told>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    understands: BTreeSet<String>,
    /// Networks of which it said something that this version does not understand.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    newer: BTreeSet<String>,
    /// What its processor can give to a machine (`cpu.rs`). An earlier version does not say it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    processor: Option<Value>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Told {
    /// It accepted, and it also counts on this node.
    accepted: bool,
    version: u64,
    cards: Vec<Card>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    holds: Option<BTreeSet<String>>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Hello {
    /// Which run of the node says it, and its order in it. Older versions do not say it.
    #[serde(default)]
    order: Option<(u64, u64)>,
    key: Option<(String, u16)>,
    /// Each a `Said`. One that is not understood does not keep the others from being heard.
    networks: Vec<Value>,
    #[serde(default)]
    understands: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    processor: Option<Value>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Said {
    definition: Definition,
    cards: Vec<Card>,
    /// Which cards of its groups are of its machines, even if they cannot be on the network now. Nothing if it is
    /// not sure of knowing all of them. Older versions do not say it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    holds: Option<BTreeSet<String>>,
}

/// The cards that are in some group, of those in `all`.
fn grouped(d: &Definition, all: &BTreeSet<String>) -> BTreeSet<String> {
    d.groups.iter().flat_map(|g| &g.macs).filter(|m| all.contains(*m)).cloned().collect()
}

/// Cards that were taken out of the groups of a network.
#[derive(Debug, PartialEq)]
struct Tidied {
    network: String,
    groups: Vec<String>,
    cards: Vec<String>,
}

/// Takes the network, its groups and the cards that were in them.
pub type OnTidied = Arc<dyn Fn(String, Vec<String>, Vec<String>) + Send + Sync>;

/// Of a network that is not understood: what was known of that node is kept, because letting go of
/// its machines could start them twice. Its cards are followed if they are still understood.
fn half_heard(said: &Value, ours: &Definition, before: Option<&Told>, me: &str) -> Option<Told> {
    let cards = serde_json::from_value::<Vec<Card>>(said["cards"].clone()).ok();
    let cards = cards.filter(|l| l.len() <= MAX_CARDS && l.iter().all(|c| c.check(ours)));
    let with_us = said["definition"]["members"].as_array().map(|l| l.iter().any(|m| m["fingerprint"] == *me));
    let version = said["definition"]["version"].as_u64();
    Some(Told {
        accepted: with_us.or(before.map(|t| t.accepted))?,
        version: version.or(before.map(|t| t.version))?,
        cards: cards.or(before.map(|t| t.cards.clone()))?,
        holds: None,
    })
}

#[derive(Default)]
pub(super) struct Shared {
    file: PathBuf,
    state: Mutex<State>,
    /// By network, the cards of this node.
    mine: Mutex<BTreeMap<String, Vec<Card>>>,
    /// Every card of every machine of this node, on any network, if all of them are known.
    owned: Mutex<Option<BTreeSet<String>>>,
    /// Since when nobody says that a card of a group is theirs.
    nobody: Mutex<BTreeMap<(String, String), Instant>>,
    on_tidied: std::sync::OnceLock<OnTidied>,
    /// Last answer of the network module.
    module: Mutex<Value>,
    /// The module has taken the networks and the cards of this run.
    settled: std::sync::atomic::AtomicBool,
    /// When this run was first going to speak to another node.
    begun: std::sync::OnceLock<Instant>,
    last: Mutex<BTreeMap<String, Instant>>,
    holders: Mutex<BTreeMap<String, Holders>>,
    /// Since when nobody says that they have an address that is resting.
    unclaimed: Mutex<BTreeMap<(String, Ipv4Addr), Instant>>,
    /// Of this run, and how much it has said.
    said: Mutex<(u64, u64)>,
    /// The last thing heard from each node, which two connections can bring the other way round.
    newest: Mutex<BTreeMap<String, (u64, u64)>>,
    changed: Notify,
}

/// A card of a machine of this node on a network of `oxhive-net`.
pub(super) struct Plug {
    pub vm: u32,
    pub name: String,
    pub network: String,
    pub mac: String,
    pub fixed: Vec<Ipv4Addr>,
    pub any_address: bool,
    /// Its disks or its memory are still on their way.
    pub arriving: bool,
    pub coming_from: Option<String>,
    pub moving_to: Option<String>,
    /// Of its last start, if it is protected.
    pub epoch: Option<u64>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewShared {
    name: String,
    cidr: String,
    members: Vec<String>,
    #[serde(default)]
    gateway: Option<Ipv4Addr>,
    #[serde(default)]
    dns: Vec<Ipv4Addr>,
    #[serde(default)]
    names: bool,
    /// As when it is changed: a /64, or `auto`.
    #[serde(default)]
    ipv6: String,
    #[serde(default = "default_shares")]
    shares: u8,
    #[serde(default = "default_mtu")]
    mtu: u32,
}

fn default_shares() -> u8 {
    8
}
fn default_mtu() -> u32 {
    MTU
}

/// Nodes that do not understand something of it would stop hearing whoever says it.
fn require_understood(s: &State, d: &Definition, me: &str) -> Result<()> {
    for need in d.needs() {
        let deaf = d.members.iter().find(|m| m.fingerprint != me && !s.heard.get(&m.fingerprint).is_some_and(|h| h.understands.contains(need)));
        if let Some(m) = deaf {
            return Err(Error::conflict(format!("Every node has to understand {need} before it is used, and {} has not said that it does. Update Oxhive on it, or wait until it is heard", m.name)));
        }
    }
    Ok(())
}

/// Nodes that went back to a version without the rules for what leaves that this network has.
fn unaware<'a>(s: &State, d: &'a Definition, me: &str) -> Vec<&'a str> {
    let old = |f: &str| s.heard.get(f).is_some_and(|h| h.key.is_some() && !h.understands.contains(EXITS));
    d.members.iter().map(|m| m.fingerprint.as_str()).filter(|f| !d.exits.is_empty() && *f != me && old(f)).collect()
}

fn found<'a>(s: &'a mut State, id: &str) -> Result<&'a mut Joined> {
    s.networks.get_mut(id).ok_or_else(|| Error::not_found("There is no such network"))
}

/// The rules for what leaves are written beside each definition and not in it. A version that does not
/// know them would refuse the whole file, and not even open its page. This way it goes on without them,
/// and the other nodes see that it does.
fn apart(state: &State) -> Result<Value> {
    let mut v = serde_json::to_value(state)?;
    for n in v["networks"].as_object_mut().into_iter().flat_map(|l| l.values_mut()) {
        let own = n["definition"].as_object_mut().and_then(|d| d.remove("exits"));
        let there: serde_json::Map<_, _> = n["conflicts"].as_object_mut().into_iter().flatten().filter_map(|(f, d)| Some((f.clone(), d.as_object_mut()?.remove("exits")?))).collect();
        if let Some(own) = own {
            n["exits"] = own;
        }
        if !there.is_empty() {
            n["exits_there"] = there.into();
        }
    }
    Ok(v)
}

fn together(mut v: Value) -> serde_json::Result<State> {
    for n in v["networks"].as_object_mut().into_iter().flat_map(|l| l.values_mut()) {
        let Some(n) = n.as_object_mut() else { continue };
        if let (Some(own), Some(d)) = (n.remove("exits"), n.get_mut("definition").and_then(Value::as_object_mut)) {
            d.insert("exits".into(), own);
        }
        let there = n.remove("exits_there");
        for (f, own) in there.iter().filter_map(Value::as_object).flatten() {
            if let Some(d) = n.get_mut("conflicts").and_then(|c| c.get_mut(f)).and_then(Value::as_object_mut) {
                d.insert("exits".into(), own.clone());
            }
        }
    }
    serde_json::from_value(v)
}

impl Shared {
    pub fn load(data: &Path) -> anyhow::Result<Self> {
        let file = data.join("shared-networks.json");
        let state: State = match std::fs::read(&file) {
            Ok(b) => serde_json::from_slice(&b).and_then(together).with_context(|| format!("damaged list of networks between nodes: {}", file.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => State::default(),
            Err(e) => return Err(e.into()),
        };
        let mut run = [0; 8];
        getrandom::fill(&mut run).map_err(|e| anyhow::anyhow!("no random numbers: {e}"))?;
        Ok(Self { file, state: Mutex::new(state), said: Mutex::new((u64::from_le_bytes(run), 0)), ..Self::default() })
    }

    /// First on disk. Nothing is written if nothing changes.
    fn change<T>(&self, f: impl FnOnce(&mut State) -> Result<T>) -> Result<(T, bool)> {
        let mut now = self.state.lock().unwrap();
        let mut new = now.clone();
        let out = f(&mut new)?;
        let changed = new != *now;
        if changed {
            write_atomic(&self.file, &serde_json::to_vec(&apart(&new)?)?)?;
            *now = new;
        }
        Ok((out, changed))
    }

    fn state(&self) -> State {
        self.state.lock().unwrap().clone()
    }

    #[cfg(test)]
    pub(super) fn heard_as(&self, node: &str, understands: &[&str]) {
        let h = serde_json::from_value(json!({ "key": null, "networks": [], "understands": understands })).unwrap();
        self.hear("me", node, None, h).unwrap();
    }

    /// Whether what `hello` says is so. Just after a start neither the cards nor the key of this node are known, and the others would
    /// take that for a node without machines, and cut them off. If the module does not come, what there is gets said.
    fn can_tell(&self) -> bool {
        self.settled.load(std::sync::atomic::Ordering::SeqCst) || self.state.lock().unwrap().networks.values().all(|e| !e.accepted) || self.begun.get_or_init(Instant::now).elapsed() >= UNSURE
    }

    fn is_heard(&self, node: &str) -> bool {
        self.last.lock().unwrap().get(node).is_some_and(|t| t.elapsed() < SILENCE)
    }

    /// An accepted network with that name.
    fn named(s: &State, name: &str) -> Option<Joined> {
        s.networks.values().find(|e| e.accepted && e.definition.name == name).cloned()
    }

    /// Decides the addresses of the cards of this node and what the module has to do. For each
    /// machine and network, its addresses or why it cannot have any.
    #[allow(clippy::type_complexity)]
    pub fn prepare(&self, nodes: &Nodes, plugs: &[Plug], owned: Option<BTreeSet<String>>) -> Result<(BTreeMap<(u32, String), std::result::Result<Vec<Ipv4Addr>, String>>, Value)> {
        let me = nodes.fingerprint.as_str();
        let (mut out, mut mine, mut agreed) = (BTreeMap::new(), BTreeMap::new(), vec![]);
        self.change(|s| {
            let heard = s.heard.clone();
            for (id, e) in s.networks.iter_mut().filter(|(_, e)| e.accepted) {
                let d = e.definition.clone();
                let here: Vec<_> = plugs.iter().filter(|p| p.network == d.name).collect();
                let told: Vec<(&String, &Told)> = heard.iter().filter_map(|(n, h)| Some((n, h.networks.get(id)?))).collect();
                let there = || told.iter().flat_map(|(_, t)| &t.cards);
                let share = d.member(me).map(|m| m.share);
                // What was given to those that are gone waits until it is known that nobody has it.
                let gone: Vec<_> = e.addresses.keys().filter(|m| !here.iter().any(|p| p.mac == **m)).cloned().collect();
                for mac in gone {
                    e.resting.extend(e.addresses.remove(&mac).into_iter().flatten().filter(|ip| share.is_some() && d.share_of(*ip) == share));
                }
                let mut cards = vec![];
                for p in here {
                    let known = e.addresses.get(&p.mac).cloned().or_else(|| there().find(|c| c.mac == p.mac).map(|c| c.ips.clone())).unwrap_or_default();
                    let taken = |ip: Ipv4Addr| there().any(|c| c.mac != p.mac && c.ips.contains(&ip)) || e.addresses.iter().any(|(m, l)| *m != p.mac && l.contains(&ip));
                    let given = if !p.fixed.is_empty() {
                        // Only of our part, so that no other node gives them meanwhile; or already of this machine.
                        let wrong = p.fixed.iter().find_map(|ip| match () {
                            () if !d.contains(*ip) => Some(format!("{ip} is not an address for machines of {}", d.cidr)),
                            () if taken(*ip) => Some(format!("Another machine of the network has {ip}")),
                            () if known.contains(ip) || d.gateway == Some(*ip) || d.share_of(*ip) == share => None,
                            () => Some(format!("{ip} is of the part of another node: choose one of this node, or none and it will be given one")),
                        });
                        wrong.map_or_else(|| Ok(p.fixed.clone()), Err)
                    } else if p.any_address {
                        Ok(vec![])
                    } else if let Some(ip) = known.first().filter(|ip| d.contains(**ip)) {
                        Ok(vec![*ip])
                    } else if p.arriving {
                        Err("the node that it comes from has not said its address yet".into())
                    } else if let Some(share) = share {
                        d.free(share, |ip| taken(ip) || e.resting.contains(&ip)).map(|ip| vec![ip]).ok_or_else(|| "this node has no free addresses left".into())
                    } else {
                        Err("this node is no longer in the network".into())
                    };
                    if let Ok(ips) = &given {
                        e.resting.retain(|ip| !ips.contains(ip));
                        e.addresses.insert(p.mac.clone(), ips.clone());
                        cards.push(Card { mac: p.mac.clone(), ips: ips.clone(), any_address: p.any_address, name: p.name.clone(), moving_to: p.moving_to.clone(), epoch: p.epoch });
                    }
                    out.insert((p.vm, p.network.clone()), given);
                }
                let peers: Vec<_> = if share.is_none() { vec![] } else {
                    told.iter().filter(|(n, t)| t.accepted && d.member(n).is_some()).filter_map(|(n, t)| Some((nodes.peer(n).ok()?, heard[*n].key.clone()?, heard[*n].at, *t))).collect()
                };
                // Whoever is sending us a machine does not need to say it twice.
                let theirs: Vec<Vec<Card>> = peers.iter().map(|(peer, _, _, t)| {
                    let ours = |c: &Card| plugs.iter().any(|p| p.mac == c.mac && p.coming_from.as_ref() == Some(&peer.fingerprint));
                    t.cards.iter().map(|c| if ours(c) { Card { moving_to: Some(me.into()), ..c.clone() } } else { c.clone() }).collect()
                }).collect();
                let mut claims = vec![Claim { node: me, heard: true, cards: &cards }];
                claims.extend(peers.iter().zip(&theirs).map(|((p, ..), cards)| Claim { node: &p.fingerprint, heard: self.is_heard(&p.fingerprint), cards }));
                let mut holders = self.holders.lock().unwrap();
                let holders = holders.entry(id.clone()).or_default();
                let good = holders.settle(&claims);
                let kept = good.get(me).map(Vec::as_slice).unwrap_or_default();
                for p in plugs.iter().filter(|p| p.network == d.name) {
                    let Some(Ok(ips)) = out.get(&(p.vm, p.network.clone())) else { continue };
                    if !kept.iter().any(|c| c.mac == p.mac && c.ips == *ips) {
                        let who = holders.holder(&p.mac).filter(|n| *n != me).map_or("another node".into(), |n| nodes.name(n));
                        out.insert((p.vm, p.network.clone()), Err(format!("a machine of {who} has the same card or address")));
                    }
                }
                let peers: Vec<_> = peers.iter().map(|(p, (key, port), at, _)| json!({
                    "name": p.name, "key": key, "endpoint": at.map(|ip| SocketAddr::new(ip, *port)),
                    "cards": good.get(&p.fingerprint).into_iter().flatten().map(|c| {
                        let mut card = json!({ "mac": c.mac, "ips": c.ips, "any_address": c.any_address });
                        if d.names {
                            card["name"] = crate::seed::hostname_from(&c.name).into();
                        }
                        card
                    }).collect::<Vec<_>>(),
                })).collect();
                agreed.push(json!({
                    "id": id, "name": d.name, "vni": d.vni, "cidr": d.cidr, "mtu": d.mtu, "gateway": d.gateway, "dns": d.dns, "names": d.names, "ipv6": d.ipv6,
                    "groups": d.groups, "rules": d.rules, "exits": d.exits, "peers": peers,
                }));
                mine.insert(id.clone(), cards);
            }
            Ok(())
        })?;
        // Before the others, so that nobody hears of a card and not of whose it is.
        *self.owned.lock().unwrap() = owned;
        let mut before = self.mine.lock().unwrap();
        if *before != mine {
            *before = mine;
            self.changed.notify_one();
        }
        Ok((out, json!({ "networks": agreed })))
    }

    fn hello(&self, me: &str, to: &str) -> Hello {
        // Held until the end: a higher number never says something older.
        let mut order = self.said.lock().unwrap();
        order.1 += 1;
        let (s, mine) = (self.state(), self.mine.lock().unwrap().clone());
        let owned = self.owned.lock().unwrap().clone();
        let told = |id: &String| s.heard.get(to).and_then(|h| h.networks.get(id));
        // Also to whoever is no longer in it: that is how it knows.
        let networks = s.networks.iter().filter(|(id, e)| e.accepted && (e.definition.member(to).is_some() || told(id).is_some())).map(|(id, e)| {
            let both = e.definition.member(to).is_some() && e.definition.member(me).is_some() && told(id).is_some_and(|t| t.accepted);
            let holds = owned.as_ref().filter(|_| both).map(|all| grouped(&e.definition, all));
            json!(Said { definition: e.definition.clone(), cards: if both { mine.get(id).cloned().unwrap_or_default() } else { vec![] }, holds })
        });
        let module = self.module.lock().unwrap();
        let key = module["key"].as_str().map(String::from).zip(module["port"].as_u64().and_then(|p| p.try_into().ok()));
        Hello { order: Some(*order), key, networks: networks.collect(), understands: UNDERSTANDS.map(String::from).into(), processor: None }
    }

    /// Returns whether anything is no longer as it was.
    fn hear(&self, me: &str, from: &str, at: Option<IpAddr>, h: Hello) -> Result<bool> {
        self.last.lock().unwrap().insert(from.into(), Instant::now());
        let mut newest = self.newest.lock().unwrap();
        if let Some(new) = h.order {
            if newest.get(from).is_some_and(|old| old.0 == new.0 && old.1 > new.1) {
                return Ok(false);
            }
            newest.insert(from.into(), new);
        }
        let ((), changed) = self.change(|s| {
            let known = s.heard.entry(from.into()).or_default();
            known.key = h.key.filter(|(k, port)| is_hex(k, 64) && *port > 0);
            known.at = at.map(|a| a.to_canonical()).or(known.at);
            known.understands = h.understands.into_iter().filter(|u| u.len() <= 32).take(32).collect();
            // One that has not been able to ask its QEMU now goes on having the processor that it had.
            known.processor = h.processor.filter(|p| crate::cpu::Offered::heard(p).is_some()).or(known.processor.take());
            known.newer.clear();
            let before = std::mem::take(&mut known.networks);
            let mut said = BTreeSet::new();
            for raw in h.networks.into_iter().take(MAX_NETWORKS) {
                let n = serde_json::from_value::<Said>(raw.clone()).ok();
                let good = |n: &Said| n.definition.check().is_ok() && n.cards.len() <= MAX_CARDS && n.cards.iter().all(|c| c.check(&n.definition));
                let Some(n) = n.filter(good) else {
                    let Some(id) = raw["definition"]["id"].as_str().filter(|id| is_hex(id, 32)) else { continue };
                    if !said.insert(id.into()) {
                        continue;
                    }
                    let ours = s.networks.get(id).filter(|e| e.accepted && e.definition.member(from).is_some());
                    let told = ours.and_then(|e| half_heard(&raw, &e.definition, before.get(id), me));
                    let known = s.heard.entry(from.into()).or_default();
                    known.newer.insert(id.into());
                    known.networks.extend(told.map(|t| (id.into(), t)));
                    continue;
                };
                let d = n.definition;
                let id = d.id.clone();
                if !said.insert(id.clone()) {
                    continue;
                }
                let accepted = d.member(me).is_some() && d.member(from).is_some();
                let full = s.networks.len() >= MAX_NETWORKS;
                match s.networks.get_mut(&id) {
                    None if !accepted || full => continue,
                    None => {
                        let new = Joined { definition: d.clone(), accepted: false, from: Some(from.into()), addresses: Default::default(), resting: Default::default(), conflicts: Default::default() };
                        s.networks.insert(id.clone(), new);
                    }
                    Some(e) if !e.accepted => {
                        if compare(&e.definition, &d) != Order::Ahead {
                            (e.definition, e.from) = (d.clone(), Some(from.into()));
                        }
                    }
                    Some(e) if !e.definition.is_same_network(&d) => continue,
                    // Only a node of the network may change it. One that was taken out is told so.
                    Some(e) if e.definition.member(from).is_none() => {
                        s.heard.entry(from.into()).or_default().networks.insert(id, Told { accepted: false, version: d.version, cards: vec![], holds: None });
                        continue;
                    }
                    Some(e) => {
                        match compare(&e.definition, &d) {
                            Order::Behind => e.definition = d.clone(),
                            Order::Conflict => drop(e.conflicts.insert(from.into(), d.clone())),
                            Order::Same | Order::Ahead => drop(e.conflicts.remove(from)),
                        }
                        let now = &e.definition;
                        e.conflicts.retain(|n, c| now.member(n).is_some() && compare(now, c) == Order::Conflict);
                    }
                }
                s.heard.entry(from.into()).or_default().networks.insert(id, Told { accepted, version: d.version, cards: n.cards, holds: n.holds.map(|h| grouped(&d, &h)) });
            }
            // An invitation lasts for as long as whoever made it holds to it.
            s.networks.retain(|id, e| e.accepted || e.from.as_deref() != Some(from) || said.contains(id) && e.definition.member(me).is_some());
            Ok(())
        })?;
        Ok(changed)
    }

    /// Lets go of the addresses that nobody has any more.
    fn rest(&self, me: &str) -> Result<()> {
        let mut unclaimed = self.unclaimed.lock().unwrap();
        self.change(|s| {
            unclaimed.retain(|(id, ip), _| s.networks.get(id).is_some_and(|e| e.resting.contains(ip)));
            for (id, e) in &mut s.networks {
                let told: Vec<_> = s.heard.iter().filter(|(n, _)| *n != me).filter_map(|(n, h)| Some((n, h.networks.get(id)?))).filter(|(_, t)| t.accepted).collect();
                let all = told.iter().all(|(n, _)| self.is_heard(n));
                e.resting.retain(|ip| {
                    let at = (id.clone(), *ip);
                    if !all || told.iter().any(|(_, t)| t.cards.iter().any(|c| c.ips.contains(ip))) {
                        unclaimed.remove(&at);
                        return true;
                    }
                    !told.is_empty() && unclaimed.entry(at).or_insert_with(Instant::now).elapsed() < REST
                });
            }
            Ok(())
        })?;
        Ok(())
    }

    /// Takes out of the groups the cards that no machine has, after `rest` without anybody saying that one is
    /// theirs: whoever is let in by a group is somebody's decision about a machine, and ends with it. Only with
    /// every node of the network heard and sure of its machines, because one that is off keeps its place. And a
    /// single node does it, the first by its fingerprint, so that there are never two versions because of this.
    fn tidy(&self, me: &str, rest: Duration) -> Result<Vec<Tidied>> {
        let mut nobody = self.nobody.lock().unwrap();
        let owned = self.owned.lock().unwrap().clone();
        let (mut out, mut still) = (vec![], BTreeMap::new());
        self.change(|s| {
            let State { networks, heard } = s;
            for (id, e) in networks.iter_mut().filter(|(_, e)| e.accepted && e.conflicts.is_empty()) {
                let d = &e.definition;
                let Some(mut held) = owned.clone().filter(|_| d.members.iter().map(|m| m.fingerprint.as_str()).min() == Some(me)) else { continue };
                let all_said = d.members.iter().filter(|m| m.fingerprint != me).all(|m| {
                    let told = heard.get(&m.fingerprint).and_then(|h| h.networks.get(id)).filter(|t| t.accepted && t.version == d.version && self.is_heard(&m.fingerprint));
                    let Some((t, holds)) = told.and_then(|t| Some((t, t.holds.as_ref()?))) else { return false };
                    held.extend(holds.iter().cloned().chain(t.cards.iter().map(|c| c.mac.clone())));
                    true
                });
                if !all_said {
                    continue;
                }
                let mut gone = BTreeSet::new();
                for mac in d.groups.iter().flat_map(|g| &g.macs).filter(|m| !held.contains(*m)) {
                    let at = (id.clone(), mac.clone());
                    let since = nobody.get(&at).copied().unwrap_or_else(Instant::now);
                    if since.elapsed() >= rest {
                        gone.insert(mac.clone());
                    } else {
                        still.insert(at, since);
                    }
                }
                if !gone.is_empty() {
                    let groups = d.groups.iter().filter(|g| !g.macs.is_disjoint(&gone)).map(|g| g.name.clone()).collect();
                    out.push(Tidied { network: d.name.clone(), groups, cards: gone.iter().cloned().collect() });
                    e.definition = d.without(&gone);
                }
            }
            Ok(())
        })?;
        *nobody = still;
        Ok(out)
    }
}

impl NewShared {
    pub(crate) fn name(&self) -> &str {
        &self.name
    }
}

impl Manager {
    /// Hands the module the networks between nodes. Without any, nobody misses it.
    pub(super) async fn share_networks(&self, net: &crate::networks::Net, body: &Value) -> Result<()> {
        match net.call("PUT", "/v1/vm/shared", body, 60).await {
            Ok(v) => {
                let known = std::mem::replace(&mut *self.shared.module.lock().unwrap(), v)["key"].is_string();
                let settled = self.shared.settled.swap(true, std::sync::atomic::Ordering::SeqCst);
                if !known || !settled {
                    self.shared.changed.notify_one();
                }
                Ok(())
            }
            Err(_) if body["networks"].as_array().is_none_or(Vec::is_empty) => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// The rules for what leaves of all the networks between nodes.
    pub(super) fn shared_exits(&self) -> Vec<String> {
        self.shared.state().networks.values().filter(|e| e.accepted).flat_map(|e| e.definition.exits.iter().map(|r| format!("{} of {}", r.name, e.definition.name)).collect::<Vec<_>>()).collect()
    }

    /// Names and addresses, to choose one for a card.
    pub fn shared_names(&self) -> Value {
        self.shared.state().networks.values().filter(|e| e.accepted).map(|e| json!({ "name": e.definition.name, "cidrs": [e.definition.cidr] })).collect()
    }

    /// The ones where a node with that name takes part.
    pub fn shared_with(&self, name: &str) -> Vec<String> {
        let is = |m: &crate::shared::Member| self.nodes.peer(&m.fingerprint).map_or(m.name.clone(), |p| p.name).eq_ignore_ascii_case(name);
        self.shared.state().networks.values().filter(|e| e.definition.members.iter().any(is)).map(|e| e.definition.name.clone()).collect()
    }

    /// A new card that is not behind NAT has an address of its own: each node numbers its machines by itself, so that of the
    /// number is also of the machine with that number in another node, and the bridges of both may reach the same network. So
    /// does one that leaves NAT, and one that enters a network between nodes. Behind NAT nobody else sees it, and it comes from
    /// the number unless another machine of this node has that one: a restored one keeps those of the number that it had.
    /// Those that were already there keep theirs.
    pub(super) fn give_macs(&self, vm: &Vm, cards: &mut [Socket], before: &[Socket]) {
        let (s, of) = (self.shared.state(), vm.address_of.unwrap_or(vm.id));
        let others = self.entries().into_iter().map(|e| e.vm()).chain(self.arriving()).filter(|v| v.id != vm.id);
        let used: BTreeSet<String> = others.flat_map(|v| v.all_cards().map(|c| v.mac(c)).collect::<Vec<_>>()).collect();
        for c in cards {
            if c.mac.as_ref().is_some_and(|m| m.of == of) {
                continue;
            }
            let shared = match &c.network {
                Network::Named { network, .. } if Shared::named(&s, network).is_some() => Some(network),
                _ => None,
            };
            let on = |b: &Socket, name: &String| matches!(&b.network, Network::Named { network, .. } if network == name);
            let nat = |c: &Socket| matches!(c.network, Network::User { .. });
            let there = before.iter().any(|b| b.slot == c.slot && shared.map_or(nat(c) || !nat(b), |name| on(b, name)));
            if !there && (!nat(c) || used.contains(&vm.mac(c))) {
                c.mac = CardMac::random(of);
            }
        }
    }

    /// For a machine that is made now with the cards of another one: none of them is known to anybody. The number
    /// may be of one that is gone, and the groups of a network between nodes go by the card. Only one that was brought with its
    /// address keeps it.
    pub(super) fn new_macs(&self, vm: &mut Vm) {
        let who = vm.clone();
        let of = who.address_of.unwrap_or(who.id);
        for cards in std::iter::once(&mut vm.settings.networks).chain(&mut vm.isolated) {
            cards.iter_mut().for_each(|c| c.mac = c.mac.take().filter(|m| m.of == CardMac::KEPT).map(|m| CardMac { of, ..m }));
            self.give_macs(&who, cards, &[]);
        }
    }

    /// For one that comes back with the cards that it had. Those that come from its number may have been of another
    /// machine, so they do not bring the groups of that one.
    pub(super) fn known_macs(&self, vm: &mut Vm) {
        let (s, of) = (self.shared.state(), vm.address_of.unwrap_or(vm.id));
        let taken = |c: &Socket, mac: &String| {
            let Network::Named { network, .. } = &c.network else { return false };
            c.mac.as_ref().is_none_or(|m| m.of != of) && Shared::named(&s, network).is_some_and(|e| e.definition.groups.iter().any(|g| g.macs.contains(mac)))
        };
        let new = |vm: &Vm, cards: &[Socket]| cards.iter().map(|c| taken(c, &vm.mac(c))).collect::<Vec<_>>();
        let (now, apart) = (new(vm, &vm.settings.networks), new(vm, vm.isolated.as_deref().unwrap_or_default()));
        let cards = vm.settings.networks.iter_mut().zip(now).chain(vm.isolated.iter_mut().flatten().zip(apart));
        cards.filter(|(_, taken)| *taken).for_each(|(c, _)| c.mac = CardMac::random(of));
    }

    /// Whose a hardware address is in the networks between nodes, or in the one with that name: of a card of another node, or
    /// of a group, which gives whoever has it what the group may do.
    pub(super) fn known_between_nodes(&self, mac: &str, network: Option<&str>) -> Option<String> {
        let s = self.shared.state();
        s.networks.values().filter(|n| network.is_none_or(|name| n.definition.name == name)).find_map(|n| {
            let (d, both) = (&n.definition, "two with the same one would take each other's traffic");
            let there = s.heard.values().filter_map(|h| h.networks.get(&d.id)).flat_map(|t| &t.cards).any(|c| c.mac == mac);
            let group = d.groups.iter().find(|g| g.macs.contains(mac));
            if there {
                return Some(format!("A machine of another node has the address {mac} in the network {}: {both}", d.name));
            }
            group.map(|g| format!("The address {mac} is in the group {} of the network {}, and a card that took it would be let through as those of that group. Choose another, or take it out of the group first", g.name, d.name))
        })
    }

    /// Only once, before anything starts.
    pub fn on_tidied(&self, f: OnTidied) {
        let _ = self.shared.on_tidied.set(f);
    }

    async fn tidy_groups(&self) {
        let done = match self.shared.tidy(&self.nodes.fingerprint, REST) {
            Ok(done) if done.is_empty() => return,
            Ok(done) => done,
            Err(e) => return eprintln!("Warning: cannot write down the networks between nodes. {}", e.message),
        };
        self.spread();
        let Some(tell) = self.shared.on_tidied.get().cloned() else { return };
        if let Err(e) = tokio::task::spawn_blocking(move || done.into_iter().for_each(|t| tell(t.network, t.groups, t.cards))).await {
            eprintln!("Warning: what cards were taken out of their groups could not be written down: {e}");
        }
    }

    /// A copy of a machine may have on another node one with the same card: before starting for the
    /// first time it can still change.
    pub(super) fn settle_macs(&self, e: &Entry, vm: &mut Vm) -> Result<()> {
        let s = self.shared.state();
        let mut new = vm.clone();
        for i in 0..new.settings.networks.len() {
            let c = &new.settings.networks[i];
            let Network::Named { network, .. } = &c.network else { continue };
            let (mac, Some(n)) = (new.mac(c), Shared::named(&s, network)) else { continue };
            let there = s.heard.values().filter_map(|h| h.networks.get(&n.definition.id)).any(|t| t.cards.iter().any(|c| c.mac == mac));
            if there && c.mac.is_none() {
                new.settings.networks[i].mac = CardMac::random(new.address_of.unwrap_or(new.id));
            }
        }
        if new.settings != vm.settings {
            self.save(e, new.clone())?;
            *vm = new;
        }
        Ok(())
    }

    /// The IPv6 address of each card, for those of a network between nodes that has it.
    pub(super) fn addresses6(&self, vm: &Vm) -> Vec<Option<std::net::Ipv6Addr>> {
        let s = self.shared.state.lock().unwrap();
        let on = |name: &str| s.networks.values().find(|e| e.accepted && e.definition.name == name);
        let of = |c: &Socket| if let Network::Named { network, .. } = &c.network { on(network)?.definition.address6(&vm.mac(c)) } else { None };
        vm.settings.networks.iter().map(of).collect()
    }

    /// The network between nodes with that name, the same number for all of them.
    pub(super) fn shared_id(&self, name: &str) -> Option<String> {
        Shared::named(&self.shared.state(), name).map(|e| e.definition.id)
    }

    /// Without waiting for the next round, nor for the nodes that do not answer.
    pub(super) fn tell_cards(self: &Arc<Self>) {
        if self.shared.state().networks.values().all(|e| !e.accepted) {
            return;
        }
        for p in self.nodes.peers().into_iter().filter(|p| p.address.is_some()) {
            let this = self.clone();
            tokio::spawn(async move {
                if this.greet(&p).await.unwrap_or(false) {
                    this.spread();
                }
            });
        }
    }

    /// Why a machine would be cut off on another node. For the source of a migration.
    pub(super) fn cut_off_at(&self, node: &str, vm: &Vm) -> Vec<String> {
        let s = self.shared.state();
        let names = vm.settings.networks.iter().filter_map(|c| if let Network::Named { network, .. } = &c.network { Shared::named(&s, network) } else { None });
        let why = |e: Joined| {
            let (name, h) = (&e.definition.name, s.heard.get(node));
            if !h.is_some_and(|h| h.networks.get(&e.definition.id).is_some_and(|t| t.accepted)) {
                return Some(format!("Network {name} does not reach that node, or it has not been accepted there"));
            }
            let key = h.and_then(|h| h.key.as_ref()).map(|k| k.0.as_str());
            let module = self.shared.module.lock().unwrap();
            let contact = module["nodes"].as_array().into_iter().flatten().find(|n| n["key"].as_str() == key).map(|n| n["contact"]["connected"] == true);
            (contact != Some(true)).then(|| format!("The two nodes do not hear each other through network {name}: look at it in Networks"))
        };
        names.filter_map(why).collect()
    }

    /// Whether a machine that wants to come is on the same network at its node. For the target.
    pub(super) fn is_known_there(&self, vm: &Vm, card: &Socket, name: &str) -> Option<bool> {
        let s = self.shared.state();
        let e = Shared::named(&s, name)?;
        let mac = vm.mac(card);
        Some(s.heard.values().filter_map(|h| h.networks.get(&e.definition.id)).any(|t| t.cards.iter().any(|c| c.mac == mac)))
    }

    /// Returns once they have all heard it, or could not be reached.
    pub(super) async fn tell_all(&self) {
        let peers = self.nodes.peers();
        let heard = join_all(peers.iter().filter(|p| p.address.is_some()).map(|p| self.greet(p))).await;
        if heard.into_iter().any(|r| r.unwrap_or(false)) {
            self.spread();
        }
    }

    /// The paired nodes that could not receive, while it runs, a machine that gives its free memory back: those with
    /// an earlier version, and those that have never said which one they have.
    pub(super) fn without_returns(&self) -> Vec<String> {
        let s = self.shared.state();
        let knows = |p: &Peer| s.heard.get(&p.fingerprint).is_some_and(|h| h.understands.contains(RETURNS));
        self.nodes.peers().into_iter().filter(|p| !knows(p)).map(|p| p.name).collect()
    }

    /// What each paired node said that its processor gives, by its fingerprint.
    pub(super) fn processors_heard(&self) -> BTreeMap<String, crate::cpu::Offered> {
        self.shared.state().heard.iter().filter_map(|(f, h)| Some((f.clone(), crate::cpu::Offered::heard(h.processor.as_ref()?)?))).collect()
    }

    // ---- With the other nodes ----

    async fn greet(&self, peer: &Peer) -> anyhow::Result<bool> {
        anyhow::ensure!(self.shared.can_tell(), "this node does not know its own cards yet");
        let mut link = self.nodes.connect_as(peer, Some(PROTOCOL)).await?;
        let (tcp, tls) = link.0.get_ref().get_ref();
        anyhow::ensure!(tls.alpn_protocol() == Some(PROTOCOL), "{} has an older version of Oxhive", peer.name);
        let at = tcp.peer_addr()?.ip();
        let processor = self.processor_to_tell().await;
        let talk = async {
            link.send(&Hello { processor, ..self.shared.hello(&self.nodes.fingerprint, &peer.fingerprint) }).await?;
            link.receive::<Hello>().await
        };
        let theirs = tokio::time::timeout(ANSWER, talk).await.map_err(|_| anyhow::anyhow!("it does not answer"))??;
        self.shared.hear(&self.nodes.fingerprint, &peer.fingerprint, Some(at), theirs).map_err(|e| anyhow::anyhow!(e.message))
    }

    /// The other side of `greet`.
    pub(crate) async fn greeted(&self, peer: Peer, mut link: Link) {
        let talk = async {
            // Where it calls from only counts if nobody said where it is.
            let at = link.0.get_ref().get_ref().0.peer_addr().ok().map(|a| a.ip()).filter(|_| peer.address.is_none());
            let theirs = link.receive::<Hello>().await?;
            let changed = self.shared.hear(&self.nodes.fingerprint, &peer.fingerprint, at, theirs).map_err(|e| anyhow::anyhow!(e.message))?;
            // Without an answer the other one goes on with what it knew.
            if self.shared.can_tell() {
                let processor = self.processor_to_tell().await;
                link.send(&Hello { processor, ..self.shared.hello(&self.nodes.fingerprint, &peer.fingerprint) }).await?;
            }
            anyhow::Ok(changed)
        };
        if let Ok(Ok(true)) = tokio::time::timeout(ANSWER, talk).await {
            self.spread();
        }
    }

    /// Something changed: the module and the other nodes have to know.
    fn spread(&self) {
        self.check_ports();
        self.shared.changed.notify_one();
    }

    pub async fn watch_shared(self: Arc<Self>) {
        let m = self.clone();
        let _ = self.nodes.networks.set(Arc::new(move |peer, link| {
            let m = m.clone();
            Box::pin(async move { m.greeted(peer, link).await })
        }));
        loop {
            self.tell_all().await;
            if let Err(e) = self.shared.rest(&self.nodes.fingerprint) {
                eprintln!("Warning: cannot write down the networks between nodes. {}", e.message);
            }
            self.tidy_groups().await;
            let idle = self.shared.state.lock().unwrap().networks.is_empty();
            let _ = tokio::time::timeout(if idle { IDLE_ROUND } else { ROUND }, self.shared.changed.notified()).await;
            // Several changes usually come together.
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    // ---- What people do ----

    /// The networks between nodes, seen from this one.
    pub async fn shared_view(&self) -> Value {
        let me = &self.nodes.fingerprint;
        let mut fault = None;
        match self.net() {
            Some(net) => match net.call("GET", "/v1/vm/shared", &Value::Null, 15).await {
                Ok(v) => *self.shared.module.lock().unwrap() = v,
                Err(e) => fault = Some(e.message),
            },
            None => fault = Some("The network module is not configured on this node".into()),
        }
        let (s, mine, module) = (self.shared.state(), self.shared.mine.lock().unwrap().clone(), self.shared.module.lock().unwrap().clone());
        let list = |k: &str| module[k].as_array().cloned().unwrap_or_default();
        let networks = s.networks.iter().map(|(id, e)| {
            let d = &e.definition;
            let members = d.members.iter().map(|m| {
                let (h, own) = (s.heard.get(&m.fingerprint), m.fingerprint == *me);
                let told = h.and_then(|h| h.networks.get(id));
                let key = h.and_then(|h| h.key.as_ref()).map(|k| k.0.as_str());
                let accepted = if own { e.accepted } else { told.is_some_and(|t| t.accepted) };
                let contact = list("nodes").into_iter().find(|n| key.is_some() && n["key"].as_str() == key).map(|n| n["contact"].clone());
                json!({
                    "fingerprint": m.fingerprint, "name": self.nodes.peer(&m.fingerprint).map_or(m.name.clone(), |p| p.name), "me": own,
                    "paired": own || self.nodes.peer(&m.fingerprint).is_ok(), "accepted": accepted, "heard": own || self.shared.is_heard(&m.fingerprint),
                    "newer": h.is_some_and(|h| h.newer.contains(id)), "contact": contact.filter(|_| accepted), "version": told.map(|t| t.version),
                    "cards": if own { mine.get(id).cloned().unwrap_or_default() } else { told.map(|t| t.cards.clone()).unwrap_or_default() },
                })
            });
            let mut problems = list("networks").into_iter().find(|n| n["id"] == **id).and_then(|n| n["problems"].as_array().cloned()).unwrap_or_default();
            problems.extend(unaware(&s, d, me).into_iter().map(|n| Value::from(format!("{} has a version of Oxhive that does not know the rules for what leaves a machine, so its machines begin whatever they want there. The other nodes do apply them to what comes from it", self.nodes.peer(n).map_or_else(|_| self.nodes.name(n), |p| p.name)))));
            let conflicts = e.conflicts.iter().map(|(n, c)| json!({ "node": n, "name": self.nodes.name(n), "definition": c }));
            json!({
                "id": id, "revision": d.hash(), "definition": d, "accepted": e.accepted, "from": e.from.as_ref().map(|f| self.nodes.name(f)),
                "member": d.member(me).is_some(), "members": members.collect::<Vec<_>>(), "conflicts": conflicts.collect::<Vec<_>>(),
                "problems": problems, "giver": d.giver(),
            })
        });
        json!({
            "me": me, "fault": fault, "port": module["port"],
            "newer": s.heard.iter().filter(|(n, h)| !h.newer.is_empty() && self.nodes.peer(n).is_ok()).map(|(n, _)| self.nodes.name(n)).collect::<Vec<_>>(),
            "networks": networks.collect::<Vec<_>>(),
            "nodes": self.nodes.peers().into_iter().map(|p| json!({ "name": p.name, "fingerprint": p.fingerprint })).collect::<Vec<_>>(),
        })
    }

    /// Puts it in place; if this node cannot have it, everything stays as it was.
    async fn try_shared(&self, id: &str, before: Option<Joined>) -> Result<()> {
        let wrong = match self.sync_ports().await {
            Err(e) => Some(e.message),
            Ok(_) => {
                let module = self.shared.module.lock().unwrap();
                let mine = module["networks"].as_array().into_iter().flatten().find(|n| n["id"] == *id);
                let problems: Vec<_> = mine.and_then(|n| n["problems"].as_array()).into_iter().flatten().filter_map(Value::as_str).collect();
                (!problems.is_empty()).then(|| problems.join(". "))
            }
        };
        if let Some(why) = wrong {
            self.shared.change(|s| {
                match before {
                    Some(b) => s.networks.insert(id.into(), b),
                    None => s.networks.remove(id),
                };
                Ok(())
            })?;
            self.check_ports();
            return Err(Error::conflict(why));
        }
        self.spread();
        Ok(())
    }

    /// The name is free here: machines choose their network by it.
    async fn require_free_name(&self, id: &str, name: &str) -> Result<()> {
        let net = self.net().ok_or_else(|| Error::conflict("The network module (oxhive-net) is not configured on this node"))?;
        let state = net.call("GET", "/v1/vm/state", &Value::Null, 15).await?;
        let own = state["intent"]["networks"].as_array().into_iter().flatten().any(|n| n["name"] == *name);
        if own || Shared::named(&self.shared.state(), name).is_some_and(|e| e.definition.id != id) {
            return Err(Error::conflict(format!("This node already has a network called {name}")));
        }
        Ok(())
    }

    pub async fn create_shared(&self, n: NewShared) -> Result<String> {
        let mut number = [0; 3];
        getrandom::fill(&mut number).map_err(|e| Error::conflict(e.to_string()))?;
        let me = self.nodes.fingerprint.clone();
        // For those that are not paired with this one.
        let name = sysinfo::System::host_name().filter(|n| crate::model::is_safe_name(n, 63)).unwrap_or_else(|| "node-1".into());
        let mut members = vec![Member { fingerprint: me.clone(), name, share: 0 }];
        for f in n.members.iter().filter(|f| **f != me) {
            members.push(Member { fingerprint: f.clone(), name: self.nodes.peer(f)?.name, share: members.len().try_into().unwrap_or(u8::MAX) });
        }
        let mut d = Definition {
            id: crate::auth::random_hex(16)?, name: n.name, cidr: n.cidr, shares: n.shares, mtu: n.mtu,
            vni: u32::from_be_bytes([0, number[0], number[1], number[2]]).max(1), version: 1, history: vec![],
            next_share: members.len().try_into().unwrap_or(u8::MAX), members, former: vec![], gateway: n.gateway, dns: n.dns, names: n.names, ipv6: None, groups: vec![], rules: vec![], exits: vec![],
        };
        d.with_ipv6(&n.ipv6).map_err(Error::bad)?;
        if d.members.len() > d.shares.into() {
            return Err(Error::bad("Divide the range into at least as many parts as nodes"));
        }
        d.check().map_err(Error::bad)?;
        require_understood(&self.shared.state(), &d, &me)?;
        self.require_free_name(&d.id, &d.name).await?;
        let (id, name) = (d.id.clone(), d.name.clone());
        let new = Joined { definition: d, accepted: true, from: None, addresses: Default::default(), resting: Default::default(), conflicts: Default::default() };
        self.shared.change(|s| Ok(s.networks.insert(id.clone(), new)))?;
        self.try_shared(&id, None).await?;
        Ok(name)
    }

    pub async fn accept_shared(&self, id: &str) -> Result<()> {
        let before = found(&mut self.shared.state(), id)?.clone();
        if before.accepted {
            return Ok(());
        }
        self.require_free_name(id, &before.definition.name).await?;
        self.shared.change(|s| {
            found(s, id)?.accepted = true;
            Ok(())
        })?;
        self.try_shared(id, Some(before)).await
    }

    /// `revision` is that of the version that was seen, so that nobody overwrites another one.
    pub fn edit_shared(&self, id: &str, revision: &str, e: SharedEdit) -> Result<()> {
        let me = &self.nodes.fingerprint;
        let mine: Vec<_> = self.shared.mine.lock().unwrap().get(id).into_iter().flatten().map(|c| c.mac.clone()).collect();
        self.shared.change(|s| {
            let theirs = s.heard.values().filter_map(|h| h.networks.get(id)).flat_map(|t| &t.cards).map(|c| c.mac.clone());
            let cards: BTreeSet<_> = theirs.chain(mine).collect();
            let newer: Vec<_> = s.heard.iter().filter(|(_, h)| h.newer.contains(id)).map(|(n, _)| n.clone()).collect();
            let j = found(s, id)?;
            if j.definition.hash() != revision {
                return Err(Error::conflict("Somebody changed the network in the meantime. Look at it again before going on."));
            }
            if !j.accepted || j.definition.member(me).is_none() {
                return Err(Error::conflict("This node is not in the network"));
            }
            if !j.conflicts.is_empty() {
                return Err(Error::conflict("There are two versions of this network: choose one before changing it"));
            }
            // It would not come from theirs, and there would be two versions.
            if let Some(n) = newer.iter().find(|n| j.definition.member(n).is_some()) {
                return Err(Error::conflict(format!("{} has this network in a way that this version of Oxhive does not understand. Update this node before changing it", self.nodes.name(n))));
            }
            if !e.members.contains(me) {
                return Err(Error::bad("To take this node out of the network, leave it instead"));
            }
            for g in &e.groups {
                let had = j.definition.groups.iter().find(|x| x.name == g.name);
                if let Some(mac) = g.macs.iter().find(|m| !cards.contains(*m) && !had.is_some_and(|h| h.macs.contains(*m))) {
                    return Err(Error::bad(format!("Group {} has {mac}, and no machine that this node knows of has that card on this network: make it first", g.name)));
                }
            }
            let next = j.definition.edited(e, |f| self.nodes.peer(f).ok().map(|p| p.name)).map_err(Error::bad)?;
            require_understood(s, &next, me)?;
            found(s, id)?.definition = next;
            Ok(())
        })?;
        self.spread();
        Ok(())
    }

    /// Ends a conflict with what this node has or with what the other one does.
    pub fn resolve_shared(&self, id: &str, revision: &str, node: &str, ours: bool) -> Result<()> {
        self.shared.change(|s| {
            let j = found(s, id)?;
            if j.definition.hash() != revision {
                return Err(Error::conflict("Somebody changed the network in the meantime. Look at it again before going on."));
            }
            let theirs = j.conflicts.remove(node).ok_or_else(|| Error::conflict("There is no longer another version of this network on that node"))?;
            j.definition = if ours { j.definition.settled(&theirs) } else { theirs.settled(&j.definition) };
            j.definition.check().map_err(Error::bad)
        })?;
        self.spread();
        Ok(())
    }

    /// Leaves the network, or turns the invitation down. The other nodes go on with it.
    pub fn leave_shared(&self, id: &str) -> Result<()> {
        let e = found(&mut self.shared.state(), id)?.clone();
        let on = |vm: &Vm| vm.settings.networks.iter().any(|c| matches!(&c.network, Network::Named { network, .. } if *network == e.definition.name));
        let users: Vec<_> = self.entries().iter().map(|e| e.vm()).chain(self.arriving()).filter(|vm| e.accepted && on(vm)).map(|vm| vm.settings.name).collect();
        if !users.is_empty() {
            return Err(Error::conflict(format!("Network {} has cards of {}; move them to another one first", e.definition.name, users.join(", "))));
        }
        self.shared.change(|s| Ok(s.networks.remove(id)))?;
        self.spread();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: &str = "00000000000000000000000000000000000000000000000000000000000000aa";
    const OTHER: &str = "00000000000000000000000000000000000000000000000000000000000000bb";

    fn definition(n: u8) -> Definition {
        let member = |f: &str, share| Member { fingerprint: f.into(), name: format!("node-{share}"), share };
        Definition {
            id: format!("{n:032x}"), name: format!("net{n}"), cidr: format!("10.{n}.0.0/24"), shares: 4, mtu: MTU, vni: n.into(), version: 1, history: vec![],
            members: vec![member(ME, 0), member(OTHER, 1)], former: vec![], next_share: 2, gateway: None, dns: vec![], names: false, ipv6: None, groups: vec![], rules: vec![], exits: vec![],
        }
    }

    /// What the other node says of a network, with a machine on it.
    fn said(n: u8, host: u8) -> Value {
        json!({ "definition": definition(n), "cards": [{ "mac": "52:54:00:00:00:01", "ips": [format!("10.{n}.0.{host}")], "name": "web", "moving_to": null, "any_address": false }] })
    }

    /// As it arrives from a node of today, which does not say what it understands.
    fn hear(s: &Shared, networks: &[Value]) -> bool {
        let text = json!({ "key": ["ab".repeat(32), 14790], "networks": networks }).to_string();
        s.hear(ME, OTHER, None, serde_json::from_str(&text).unwrap()).unwrap()
    }

    fn cards(s: &Shared, n: u8) -> Vec<String> {
        let state = s.state();
        let told = state.heard[OTHER].networks.get(&definition(n).id);
        told.filter(|t| t.accepted).into_iter().flat_map(|t| &t.cards).flat_map(|c| &c.ips).map(|ip| ip.to_string()).collect()
    }

    /// One goes back to the version before them. It has to open its file, and the others to know it.
    #[test]
    fn an_earlier_version_goes_on_without_the_rules_for_what_leaves() {
        let dir = std::env::temp_dir().join(format!("oxhive-exits-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let s = Shared::load(&dir).unwrap();
        let grouped = Definition { groups: vec![crate::shared::Group { name: "web".into(), macs: Default::default() }], ..definition(1) };
        let with = |name: &str| Definition { exits: vec![serde_json::from_value(json!({ "name": name, "from": "web", "to": "nowhere" })).unwrap()], ..grouped.clone() };
        s.change(|s| {
            let conflicts = [(OTHER.into(), with("theirs"))].into();
            s.networks.insert(definition(1).id, Joined { definition: with("ours"), accepted: true, from: None, addresses: Default::default(), resting: Default::default(), conflicts });
            Ok(())
        }).unwrap();
        let mut v: Value = serde_json::from_slice(&std::fs::read(dir.join("shared-networks.json")).unwrap()).unwrap();
        let n = &v["networks"][definition(1).id];
        assert!(n["definition"].get("exits").is_none() && n["conflicts"][OTHER].get("exits").is_none(), "{n}");
        assert_eq!(Shared::load(&dir).unwrap().state(), s.state(), "this version finds them again");
        // What the earlier one would write after reading it.
        let n = v["networks"][definition(1).id].as_object_mut().unwrap();
        n.remove("exits");
        n.remove("exits_there");
        let theirs = together(v).unwrap().networks[&definition(1).id].definition.clone();
        assert_eq!(theirs, grouped);

        // The one that stays on this version says it, and does not take the other version for its own.
        s.change(|s| { s.networks.get_mut(&definition(1).id).unwrap().conflicts.clear(); Ok(()) }).unwrap();
        assert!(unaware(&s.state(), &with("ours"), ME).is_empty(), "not heard yet");
        hear(&s, &[json!({ "definition": theirs, "cards": [] })]);
        assert_eq!(unaware(&s.state(), &with("ours"), ME), [OTHER]);
        assert!(unaware(&s.state(), &grouped, ME).is_empty());
        let j = &s.state().networks[&definition(1).id];
        assert!(j.definition.exits.len() == 1 && j.conflicts.contains_key(OTHER));
        let e = require_understood(&s.state(), &with("ours"), ME).unwrap_err();
        assert!(e.message.contains("understand rules for what leaves before"), "{}", e.message);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_address_that_is_chosen_is_no_way_into_a_group() {
        let lab = crate::manager::backup::tests::Lab::new().await;
        let m = &lab.0;
        let (theirs, grouped, free) = ("52:54:00:00:00:01", "00:50:56:00:00:02", "00:50:56:00:00:03");
        let set = |groups: &[&str]| m.shared.change(|s| {
            let group = crate::shared::Group { name: "web".into(), macs: groups.iter().map(|m| m.to_string()).collect() };
            let definition = Definition { groups: vec![group], ..definition(1) };
            s.networks.insert(definition.id.clone(), Joined { definition, accepted: true, from: None, addresses: Default::default(), resting: Default::default(), conflicts: Default::default() });
            Ok(())
        }).unwrap();
        set(&[grouped]);
        hear(&m.shared, &[said(1, 9)]);
        let on = |network: Value, address: Option<&str>| -> Settings {
            let mut card = network;
            (card["slot"], card["hardware_address"]) = (json!(0), json!(address));
            serde_json::from_value(json!({ "name": "lab", "cores": 1, "memory_mib": 64, "networks": [card] })).unwrap()
        };
        let (nat, shared) = (json!({ "mode": "user" }), json!({ "mode": "named", "network": "net1" }));
        // Also in a card that is not there: it could be put there later.
        for network in [&nat, &shared] {
            let no = m.update(100, on(network.clone(), Some(grouped)), false).await.unwrap_err();
            assert!(no.status == 409 && no.message.contains("in the group web of the network net1"), "{}", no.message);
            let no = m.update(100, on(network.clone(), Some(theirs)), false).await.unwrap_err();
            assert!(no.status == 409 && no.message.contains("another node"), "{}", no.message);
        }
        // Chosen when no group had it.
        m.update(100, on(nat.clone(), Some(free)), false).await.unwrap();
        set(&[free]);
        assert_eq!(m.update(100, on(shared.clone(), None), false).await.unwrap_err().status, 409);
        set(&[]);
        m.update(100, on(shared.clone(), None), false).await.unwrap();
        let mac = || { let vm = m.entry(100).unwrap().vm(); vm.mac(&vm.settings.networks[0]) };
        assert_eq!(mac(), free);
        // Once it is there, it is put in the group by whoever may, and goes on in it.
        set(&[free]);
        m.update(100, Settings { cores: 2, ..on(shared.clone(), Some(free)) }, false).await.unwrap();
        assert_eq!(mac(), free);
        // Between nodes, the one that Oxhive gives does not come from its number, which other nodes have too.
        m.update(100, on(shared, Some("")), false).await.unwrap();
        assert!(mac().starts_with("56:6f:"), "{}", mac());
    }

    /// Versions before gave the cards of a network of the node the address of the number of their machine.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_restored_machine_does_not_bring_the_groups_of_a_number() {
        let lab = crate::manager::backup::tests::Lab::new().await;
        let m = &lab.0;
        let e = m.entry(100).unwrap();
        let old: Settings = serde_json::from_value(json!({ "name": "old", "cores": 1, "memory_mib": 64, "networks": [{ "slot": 0, "mode": "named", "network": "net1" }] })).unwrap();
        m.save(&e, Vm { settings: old, ..e.vm() }).unwrap();
        let mac = || { let vm = m.entry(100).unwrap().vm(); vm.mac(&vm.settings.networks[0]) };
        let of_its_number = "52:54:00:00:00:64";
        assert_eq!(mac(), of_its_number);
        m.backup(100, false).await.unwrap();
        let backup = lab.newest().await["id"].as_str().unwrap().to_string();
        for grouped in [false, true] {
            m.delete(100).await.unwrap();
            m.shared.change(|s| {
                let macs = grouped.then(|| of_its_number.to_string()).into_iter().collect();
                let definition = Definition { groups: vec![crate::shared::Group { name: "db".into(), macs }], ..definition(1) };
                s.networks.insert(definition.id.clone(), Joined { definition, accepted: true, from: None, addresses: Default::default(), resting: Default::default(), conflicts: Default::default() });
                Ok(())
            }).unwrap();
            assert_eq!(m.restore_backup(backup.clone(), None, false, vec![]).await.unwrap(), 100);
            assert_eq!(mac() == of_its_number, !grouped, "{}", mac());
        }
    }

    #[test]
    fn a_newer_node_goes_on_being_heard() {
        let dir = std::env::temp_dir().join(format!("oxhive-greeting-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let s = Shared::load(&dir).unwrap();
        s.change(|s| {
            for n in [1, 2] {
                let new = Joined { definition: definition(n), accepted: true, from: None, addresses: Default::default(), resting: Default::default(), conflicts: Default::default() };
                s.networks.insert(definition(n).id, new);
            }
            Ok(())
        })
        .unwrap();
        hear(&s, &[said(1, 70), said(2, 70)]);
        assert_eq!((cards(&s, 1), cards(&s, 2)), (vec!["10.1.0.70".into()], vec!["10.2.0.70".into()]));
        assert!(s.state().heard[OTHER].newer.is_empty() && s.state().heard[OTHER].understands.is_empty());

        // The definition says more than what is known here. Its cards are followed, and the other
        // network does not notice.
        let mut new = said(1, 71);
        new["definition"]["ipv6"] = json!({ "cidr": "2001:db8:1::/64" });
        new["definition"]["version"] = 2.into();
        assert!(hear(&s, &[new.clone(), said(2, 71)]));
        assert_eq!((cards(&s, 1), cards(&s, 2)), (vec!["10.1.0.71".into()], vec!["10.2.0.71".into()]));
        let state = s.state();
        assert_eq!(state.heard[OTHER].newer, [definition(1).id].into());
        assert_eq!(state.networks[&definition(1).id].definition, definition(1), "ours stays as it was");
        assert!(state.networks[&definition(1).id].conflicts.is_empty());

        // Its cards neither: the last that was known counts, so nobody takes its machines for free.
        new["cards"][0]["ips6"] = json!(["2001:db8:1::1"]);
        new["cards"][0]["ips"] = json!(["10.1.0.72"]);
        hear(&s, &[new.clone(), said(2, 72)]);
        assert_eq!((cards(&s, 1), cards(&s, 2)), (vec!["10.1.0.71".into()], vec!["10.2.0.72".into()]));
        // It is on disk, for a node that starts again.
        assert_eq!(Shared::load(&dir).unwrap().state(), s.state());

        // It took this node out.
        new["definition"]["members"].as_array_mut().unwrap().remove(0);
        hear(&s, &[new, said(2, 72)]);
        assert!(cards(&s, 1).is_empty());

        // It does not say that it understands names, so they cannot be used with it.
        let named = Definition { names: true, ..definition(2) };
        let e = require_understood(&s.state(), &named, ME).unwrap_err();
        assert!(e.message.contains("node-1 has not said that it does"), "{}", e.message);
        assert!(require_understood(&s.state(), &definition(2), ME).is_ok());
        let hello: Hello = serde_json::from_value(json!({ "key": null, "networks": [said(1, 71), said(2, 72)], "understands": ["names", "flying"] })).unwrap();
        s.hear(ME, OTHER, None, hello).unwrap();
        assert!(require_understood(&s.state(), &named, ME).is_ok());

        // Something that is not even a network, and one that nobody here knows.
        hear(&s, &[json!(7), json!({ "definition": { "id": "x" } }), json!({ "definition": { "id": "9".repeat(32), "new": true } }), said(1, 73), said(2, 73)]);
        assert_eq!((cards(&s, 1), cards(&s, 2)), (vec!["10.1.0.73".into()], vec!["10.2.0.73".into()]));
        assert_eq!(s.state().networks.len(), 2);
        hear(&s, &[said(1, 73), said(2, 73)]);
        assert!(s.state().heard[OTHER].newer.is_empty());

        // What is understood replaces everything that was known, so nothing old is in the way of a
        // protected machine that starts elsewhere: neither its epoch nor a card that is gone.
        let mut protected = said(1, 73);
        protected["cards"][0]["epoch"] = json!(6);
        hear(&s, &[protected.clone(), said(2, 73)]);
        assert_eq!(s.state().heard[OTHER].networks[&definition(1).id].cards[0].epoch, Some(6));
        protected["cards"] = json!([]);
        hear(&s, &[protected, said(2, 73)]);
        assert!(cards(&s, 1).is_empty() && s.state().heard[OTHER].newer.is_empty());

        // An older node reads what this one says: a field more in the greeting, and none in the rest.
        let ours = json!(s.hello(ME, OTHER));
        assert_eq!(ours["understands"], json!(["ipv6", "memory-returns", "names", "newer-networks", "rules for what leaves"]));
        let known: Vec<_> = ours["networks"][0]["definition"].as_object().unwrap().keys().cloned().collect();
        let today: Vec<_> = json!(definition(1)).as_object().unwrap().keys().cloned().collect();
        assert_eq!(known, today);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_node_that_starts_says_nothing_until_it_knows_its_cards() {
        let dir = std::env::temp_dir().join(format!("oxhive-unsure-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let s = Shared::load(&dir).unwrap();
        assert!(s.can_tell(), "without networks there is nothing to be wrong about");
        s.change(|s| {
            let new = Joined { definition: definition(1), accepted: true, from: None, addresses: Default::default(), resting: Default::default(), conflicts: Default::default() };
            s.networks.insert(definition(1).id, new);
            Ok(())
        })
        .unwrap();
        assert!(!s.can_tell());
        s.settled.store(true, std::sync::atomic::Ordering::SeqCst);
        assert!(s.can_tell());
        let late = Shared::load(&dir).unwrap();
        assert!(!late.can_tell(), "each start");
        let late = Shared { begun: Instant::now().checked_sub(UNSURE).unwrap().into(), ..late };
        assert!(late.can_tell(), "the module did not come");
        assert!(UNSURE + ROUND < SILENCE);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_card_that_nobody_has_leaves_its_groups() {
        let dir = std::env::temp_dir().join(format!("oxhive-tidy-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let s = Shared::load(&dir).unwrap();
        let mac = |n: u8| format!("56:6f:00:00:00:{n:02x}");
        let set = |l: &[u8]| l.iter().map(|n| mac(*n)).collect::<BTreeSet<_>>();
        let group = |name: &str, l: &[u8]| crate::shared::Group { name: name.into(), macs: set(l) };
        let d = Definition { groups: vec![group("web", &[1, 2]), group("db", &[3])], ..definition(1) };
        s.change(|s| {
            let new = Joined { definition: d.clone(), accepted: true, from: None, addresses: Default::default(), resting: Default::default(), conflicts: Default::default() };
            s.networks.insert(d.id.clone(), new);
            Ok(())
        })
        .unwrap();
        // The card of the first is on the network. That of the second is not, for whatever reason, but it is there.
        let said = |holds: Option<BTreeSet<String>>| {
            let mut v = json!({ "definition": d, "cards": [] });
            if let Some(h) = holds {
                v["holds"] = json!(h);
            }
            hear(&s, &[v]);
        };
        let gone = || s.tidy(ME, Duration::ZERO).unwrap();
        *s.owned.lock().unwrap() = Some(set(&[1, 9]));
        assert_eq!(gone(), [], "the other one has not been heard");
        said(None);
        assert_eq!(gone(), [], "an older one, or one that is not sure of what it has");
        said(Some(set(&[2])));
        *s.owned.lock().unwrap() = None;
        assert_eq!(gone(), [], "this one is not sure");
        *s.owned.lock().unwrap() = Some(set(&[1, 9]));
        assert_eq!(s.tidy(OTHER, Duration::ZERO).unwrap(), [], "only one of them does it");
        assert_eq!(s.tidy(ME, REST).unwrap(), [], "it may be on its way");
        assert_eq!(s.state().networks[&d.id].definition, d);
        assert_eq!(json!(s.hello(ME, OTHER))["networks"][0]["holds"], json!([mac(1)]), "only those in some group");

        assert_eq!(gone(), [Tidied { network: "net1".into(), groups: vec!["db".into()], cards: vec![mac(3)] }]);
        let now = s.state().networks[&d.id].definition.clone();
        assert_eq!((now.groups.clone(), now.version), (vec![group("web", &[1, 2]), group("db", &[])], 2), "the group stays, for its rules");
        assert!(now.check().is_ok() && compare(&d, &now) == Order::Behind, "the other nodes take it as the next one");
        assert_eq!(gone(), [], "the other one has said nothing of this version");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
