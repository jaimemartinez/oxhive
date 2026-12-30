//! Containers of `oxhive-box`, as the rest of Oxhive sees them.
//!
//! They have numbers above those of the machines, so permissions, tasks, audit, history and backups
//! treat both alike. The module runs them; here is what needs the other modules: their networks, when
//! they start, and their backups. Only here do they start, because their ports have to exist before.

use super::backup::{Busy, Job, blocking, fits};
use super::measure::{Meter, unix};
use super::ports::CrowdView;
use super::shared::Plug;
use super::*;
use axum::http::StatusCode;
use crate::metrics::{Metric, Series};
use crate::networks::Plugged;
use crate::tasks::{Tasks, now};
use anyhow::ensure;
use oxhive_backup::{Backup, Meta, Repo, Source};
use oxhive_box::client;
use oxhive_box::proto::{Ask, Aside, BoxNetwork, Fault, Saved, State, Usage, Uses, View, Volume, Why, Wire, is_box, put_later, take_later};
use serde::de::DeserializeOwned;
use std::collections::{HashMap, btree_map::Entry};
use std::net::Ipv4Addr;
use std::sync::OnceLock;

mod apart;
mod tags;

/// In the configuration of a backup: it is of a container.
const CONTAINER: &str = "container";
/// Beside it, because a node with an earlier version refuses a container with settings that it does not know.
const CONTAINER_LATER: &str = "container_later";
/// For its programs to end by themselves.
const GRACE: u32 = 30;
const LOOK: Duration = Duration::from_secs(2);
const MEASURE: Duration = Duration::from_secs(10);
/// Waits between attempts with one that ends again and again, and for how long it has to run to forget them.
const BACK_OFF: [u64; 7] = [1, 2, 5, 15, 30, 60, 300];
const STEADY: u64 = 600;

#[derive(Default)]
pub(super) struct Boxes {
    /// Held from looking at the settings or the tags of one until others are written, for nobody to change them in between.
    changing: tokio::sync::Mutex<()>,
    socket: OnceLock<PathBuf>,
    known: Mutex<Known>,
    /// Backups under way.
    busy: Mutex<BTreeMap<u32, Arc<Busy>>>,
    /// Held while one is written there and while those of a dead server are ended.
    ending: tokio::sync::Mutex<()>,
    /// Only one thing at a time starts or stops each of them.
    turns: Mutex<BTreeMap<u32, Arc<tokio::sync::Mutex<()>>>>,
    /// Those that somebody asked for, for a start that was decided before not to win over them.
    stops: Mutex<Stops>,
    /// Held while the list of those that start with the node is read and changed.
    list: Mutex<()>,
    tags: tags::Tags,
    /// Held by whoever takes a snapshot of each one, from counting them until there is one more.
    snapping: Mutex<BTreeMap<u32, Arc<tokio::sync::Mutex<()>>>>,
    /// Those that were restored and are not on their networks, and why (`boxes/apart.rs`).
    apart: Mutex<BTreeMap<u32, String>>,
}

#[derive(Clone, Default)]
struct Stops(BTreeMap<u32, (u64, u32)>);

/// The number and name of a container, and each network with its address there.
type BoxAddresses = (u32, String, Vec<(String, Ipv4Addr)>);

impl Stops {
    /// How many there have been, or nothing if there is one now. What is the same later had none meanwhile.
    fn of(&self, id: u32) -> Option<u64> {
        let (times, now) = self.0.get(&id).copied().unwrap_or_default();
        (now == 0).then_some(times)
    }
}

struct Stopping<'a>(&'a Mutex<Stops>, u32);

impl<'a> Stopping<'a> {
    fn new(stops: &'a Mutex<Stops>, id: u32) -> Self {
        stops.lock().unwrap().0.entry(id).or_default().1 += 1;
        Self(stops, id)
    }
}

impl Drop for Stopping<'_> {
    fn drop(&mut self) {
        let mut s = self.0.lock().unwrap();
        let (times, now) = s.0.entry(self.1).or_default();
        (*times, *now) = (*times + 1, *now - 1);
    }
}

const MEANWHILE: &str = "Somebody stopped the container meanwhile, so it was not started";

#[derive(Default)]
struct Known {
    /// The highest number there has been, also of those that are gone.
    last: u32,
    /// Also those of the last time, while the module does not answer: their networks and names stay.
    all: BTreeMap<u32, View>,
    /// Why there is no news, if there is not.
    fault: Option<Fault>,
    heard: bool,
    /// Also those of the last time. Nothing if nobody knows them.
    volumes: Option<Vec<Volume>>,
    /// They are of now, and not of the last time.
    volumes_heard: bool,
    /// Deleted here since the server started.
    gone: BTreeSet<u32>,
    used: BTreeMap<u32, Measured>,
    tries: HashMap<u32, (usize, u64)>,
}

/// Of a container, for the alerts.
pub(crate) struct Watched {
    pub view: View,
    /// How many times in a row it was started again.
    pub tries: usize,
    /// It is being started, or will be when its turn comes after the node started.
    pub waiting: bool,
    /// Used and size of its disk, if it is known now.
    pub disk: Option<(u64, u64)>,
    /// The same of each volume that it has.
    pub volumes: BTreeMap<String, Option<(u64, u64)>>,
    pub crowd: Option<CrowdView>,
}

struct Measured {
    at: Instant,
    raw: Usage,
    /// Percent of what it may use.
    cpu: Option<f64>,
    history: Arc<Series>,
}

#[derive(Default, Serialize, Deserialize)]
struct Started {
    boot: String,
    waiting: Vec<u32>,
}

/// Not with `?`: that would make a failure of ours of everything that is refused.
fn told(f: Fault) -> Error {
    let status = match f.why {
        Why::Refused => StatusCode::BAD_REQUEST,
        Why::Missing => StatusCode::NOT_FOUND,
        Why::Busy => StatusCode::CONFLICT,
        Why::Absent => StatusCode::SERVICE_UNAVAILABLE,
        Why::Failed => StatusCode::INTERNAL_SERVER_ERROR,
    };
    Error { status, message: f.message }
}

fn cards(v: &View) -> impl Iterator<Item = (&String, &Option<Ipv4Addr>, &String)> {
    v.settings.networks.iter().filter_map(|n| if let BoxNetwork::Named { network, address, mac: Some(mac) } = n { Some((network, address, mac)) } else { None })
}

/// The addresses that a container has written, each with its network.
pub(crate) fn written(s: &oxhive_box::proto::Settings) -> Vec<(String, Ipv4Addr)> {
    s.networks.iter().filter_map(|n| if let BoxNetwork::Named { network, address: Some(a), .. } = n { Some((network.clone(), *a)) } else { None }).collect()
}

/// What a backup says of the container it is of.
pub(super) fn saved_in(b: &Backup) -> Option<Saved> {
    let mut saved = b.meta.config[CONTAINER].clone();
    put_later(saved.get_mut("settings")?, b.meta.config[CONTAINER_LATER].clone());
    serde_json::from_value(saved).ok()
}

pub(super) fn is_of_box(b: &Backup) -> bool {
    b.meta.owner.parse().is_ok_and(is_box)
}

impl Manager {
    /// Only once, before anything starts.
    pub fn use_boxes(&self, socket: PathBuf) {
        let _ = self.boxes.socket.set(socket);
        let all: Vec<View> = std::fs::read(self.data.join("containers.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let last = std::fs::read(self.last_file()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(0);
        let mut k = self.boxes.known.lock().unwrap();
        k.last = all.iter().map(|v| v.id).max().unwrap_or(0).max(last);
        k.all = all.into_iter().map(|v| (v.id, v)).collect();
        drop(k);
        self.load_apart();
        self.load_tags();
    }

    /// What a restore says when it ends.
    pub async fn restored_note(&self, id: u32) -> Option<String> {
        let apart = self.box_apart(id).map(|why| format!("It is not connected to its networks: {why}. Its page can connect it"));
        let all: Vec<String> = door::made(id).into_iter().chain(apart).chain(self.groups_said(id).await).collect();
        (!all.is_empty()).then(|| all.join(". "))
    }

    fn last_file(&self) -> PathBuf {
        self.data.join("containers-last.json")
    }

    /// The module never gives a number twice, unless it loses its folder and counts from the beginning.
    /// Somebody could still have permission for those.
    async fn given_boxes(&self) -> Result<()> {
        self.look_at_boxes().await?;
        let last = self.boxes.known.lock().unwrap().last;
        if last == 0 { Ok(()) } else { self.ask_box(Ask::Given { last }, 20).await }
    }

    pub async fn ask_box<T: DeserializeOwned + Send + 'static>(&self, ask: Ask, secs: u64) -> Result<T> {
        door::container(&ask, |id| self.known_box(id).map(|v| v.settings))?;
        self.tell_box(ask, secs).await
    }

    /// Without asking who may: only for what undoes an order that was allowed, and what the node asks for itself.
    async fn tell_box<T: DeserializeOwned + Send + 'static>(&self, ask: Ask, secs: u64) -> Result<T> {
        let got = self.hear(ask, secs).await?.map_err(told)?;
        // It answers, so the list does not go on saying that it is not there.
        if self.boxes.known.lock().unwrap().fault.is_some() {
            let _ = self.look_at_boxes().await;
        }
        Ok(got)
    }

    /// What the module answers, and nothing else.
    async fn hear<T: DeserializeOwned + Send + 'static>(&self, ask: Ask, secs: u64) -> Result<std::result::Result<T, Fault>> {
        Ok(match self.boxes.socket.get().cloned() {
            Some(s) => tokio::task::spawn_blocking(move || client::ask(&s, &ask, Duration::from_secs(secs))).await.context("internal failure")?,
            None => Err(Fault::new(Why::Absent, client::NOT_RUNNING)),
        })
    }

    // ---- Looking ----

    pub async fn look_at_boxes(&self) -> Result<()> {
        let got = self.hear(Ask::List {}, 20).await?;
        let (changed, volumes) = self.learn_boxes(got)?;
        if changed {
            self.check_ports();
        }
        if volumes && let Err(e) = self.look_at_volumes().await {
            // It is asked again the next time, and until then they are as they were.
            eprintln!("Warning: the volumes of the containers are not known now: {}", e.message);
        }
        Ok(())
    }

    /// Whether they are not the same as before, and whether the volumes have still to be asked for.
    fn learn_boxes(&self, got: std::result::Result<Vec<View>, Fault>) -> Result<(bool, bool)> {
        let mut k = self.boxes.known.lock().unwrap();
        let all: BTreeMap<u32, View> = match got {
            Ok(l) => l.into_iter().map(|v| (v.id, v)).collect(),
            Err(e) => {
                (k.fault, k.volumes_heard) = (Some(e.clone()), false);
                return Err(told(e));
            }
        };
        let gist = |m: &BTreeMap<u32, View>| m.values().map(|v| (v.id, v.settings.clone(), v.state == State::Stopped)).collect::<Vec<_>>();
        let changed = gist(&k.all) != gist(&all);
        if let Some(n) = all.keys().max().copied().filter(|n| *n > k.last) {
            write_atomic(&self.last_file(), &serde_json::to_vec(&n)?)?;
            k.last = n;
        }
        if changed || !k.heard {
            // For the names and the networks while the module is away. There are no secrets in it.
            let mut views = serde_json::to_value(all.values().collect::<Vec<_>>())?;
            // An earlier version would not read any of them if one had a setting that it does not know.
            views.as_array_mut().into_iter().flatten().for_each(|v| drop(take_later(&mut v["settings"])));
            write_atomic(&self.data.join("containers.json"), &serde_json::to_vec(&views)?)?;
        }
        k.used.retain(|id, _| all.contains_key(id));
        (k.all, k.fault, k.heard) = (all, None, true);
        Ok((changed, !k.volumes_heard))
    }

    /// `rules`: whether whoever asks may change those of the firewall. The others only know that there were groups.
    fn show_box(&self, k: &Known, v: &View, left: &BTreeMap<u32, net_groups::Left>, rules: bool) -> Value {
        let mut out = serde_json::to_value(v).unwrap_or_default();
        out.as_object_mut().map(|o| o.remove("identity"));
        let tags = self.tags_of(v.id, &v.identity).unwrap_or_default();
        out["revision"] = super::careful::mark(&(&v.settings, &tags)).into();
        out["tags"] = json!(tags);
        let fresh = k.used.get(&v.id).filter(|m| m.at.elapsed() < MEASURE * 3 && v.state != State::Stopped);
        out["usage"] = fresh.map_or(Value::Null, |m| json!({ "cpu_percent": m.cpu, "memory": m.raw.memory, "tasks": m.raw.tasks, "short": m.raw.short, "disk_used": m.raw.disk.0, "disk_size": m.raw.disk.1,
            "volumes": m.raw.volumes.as_ref().map(|l| l.iter().map(|(n, v)| (n, json!({ "used": v.0, "size": v.1 }))).collect::<BTreeMap<_, _>>()) }));
        out["connections"] = json!(self.box_crowd(v, fresh.map(|m| &m.raw)));
        out["backup"] = self.boxes.busy.lock().unwrap().get(&v.id).map_or(Value::Null, |b| b.view());
        net_groups::tell_left(&mut out, left.get(&v.id), rules);
        out["apart"] = json!(self.box_apart(v.id));
        out
    }

    /// The connections of all its cards, on networks and behind NAT.
    fn box_crowd(&self, v: &View, used: Option<&Usage>) -> Option<CrowdView> {
        let on = self.crowd(v.id).filter(|_| v.state != State::Stopped);
        let nat = used.and_then(|u| u.connections).map(|c| CrowdView { limit: c.limit, refused: c.refused, ago: c.ago });
        match (on, nat) {
            (Some(a), Some(b)) => Some(CrowdView { limit: a.limit, refused: a.refused + b.refused, ago: a.ago.into_iter().chain(b.ago).min() }),
            (a, b) => a.or(b),
        }
    }

    /// `absent` where there are no containers, and that is no error.
    pub fn boxes_view(&self, sees: impl Fn(u32) -> bool, rules: bool) -> Value {
        let left = self.left_groups();
        let k = self.boxes.known.lock().unwrap();
        match &k.fault {
            Some(f) if f.why == Why::Absent && k.all.is_empty() => json!({ "state": "absent", "message": f.message }),
            Some(f) => json!({ "state": "error", "message": f.message }),
            None if !k.heard => json!({ "state": "absent" }),
            None => json!({ "state": "ok", "data": k.all.values().filter(|v| sees(v.id)).map(|v| self.show_box(&k, v, &left, rules)).collect::<Vec<_>>() }),
        }
    }

    /// For the alerts. Without them, why, or nothing if nobody has looked yet.
    pub(crate) fn watched_boxes(&self) -> std::result::Result<Vec<Watched>, Option<String>> {
        let waiting = self.started().waiting;
        let k = self.boxes.known.lock().unwrap();
        match &k.fault {
            Some(f) if f.why == Why::Absent && k.all.is_empty() => Ok(vec![]),
            Some(f) => Err(Some(f.message.clone())),
            None if !k.heard => Err(None),
            None => Ok(k.all.values().map(|v| {
                let used = k.used.get(&v.id).filter(|m| m.at.elapsed() < MEASURE * 3 && v.state != State::Stopped);
                let volumes = v.settings.mounts.iter().map(|m| (m.volume.clone(), used.and_then(|u| u.raw.volumes.as_ref()?.get(&m.volume).copied()))).collect();
                Watched { volumes, view: v.clone(), tries: k.tries.get(&v.id).map_or(0, |t| t.0), waiting: waiting.contains(&v.id), disk: used.map(|m| m.raw.disk), crowd: self.box_crowd(v, used.map(|m| &m.raw)) }
            }).collect()),
        }
    }

    pub async fn box_view(&self, id: u32, rules: bool) -> Result<Value> {
        self.look_at_boxes().await?;
        let left = self.left_groups();
        let k = self.boxes.known.lock().unwrap();
        k.all.get(&id).map(|v| self.show_box(&k, v, &left, rules)).ok_or_else(|| Error::not_found(format!("Container {id} does not exist")))
    }

    /// Those that run on this node, as of the last news: they never leave it by themselves.
    pub fn running_boxes(&self) -> Vec<(u32, String)> {
        self.boxes.known.lock().unwrap().all.values().filter(|v| v.state != State::Stopped).map(|v| (v.id, v.settings.name.clone())).collect()
    }

    /// Number and memory of those that run.
    pub(super) fn boxes_memory(&self) -> Vec<(u32, u64)> {
        self.boxes.known.lock().unwrap().all.values().filter(|v| v.state != State::Stopped).map(|v| (v.id, v.settings.memory_mib)).collect()
    }

    pub(crate) fn known_box(&self, id: u32) -> Option<View> {
        self.boxes.known.lock().unwrap().all.get(&id).cloned()
    }

    pub fn has_box(&self, id: u32) -> bool {
        self.known_box(id).is_some()
    }

    /// Whether a container has a card on that network.
    pub fn box_on(&self, network: &str) -> bool {
        self.boxes.known.lock().unwrap().all.values().any(|v| cards(v).any(|c| c.0 == network))
    }

    // ---- Networks ----

    /// Not those that are apart: they would take the port of the original, here or on another node.
    fn boxes_with_cards(&self) -> Vec<View> {
        let apart = self.boxes.apart.lock().unwrap().clone();
        self.boxes.known.lock().unwrap().all.values().filter(|v| cards(v).next().is_some() && !apart.contains_key(&v.id)).cloned().collect()
    }

    pub(crate) fn box_names(&self) -> Vec<(u32, String)> {
        self.boxes.known.lock().unwrap().all.values().map(|v| (v.id, v.settings.name.clone())).collect()
    }

    pub(crate) fn box_ids(&self) -> Vec<u32> {
        self.boxes.known.lock().unwrap().all.keys().copied().collect()
    }

    /// Of all of them, or nothing if they are not known: nobody has said yet which there are, and there were some.
    pub(super) fn box_macs(&self) -> Option<Vec<String>> {
        let k = self.boxes.known.lock().unwrap();
        (k.heard || !k.all.is_empty() || k.last == 0).then(|| k.all.values().flat_map(cards).map(|(.., mac)| mac.clone()).collect())
    }

    pub(super) fn boxes_here(&self) -> Vec<(u32, Option<String>)> {
        self.boxes.known.lock().unwrap().all.values().map(|v| (v.id, Some(v.identity.clone()).filter(|u| !u.is_empty()))).collect()
    }

    pub(super) fn running_box_addresses(&self) -> Vec<BoxAddresses> {
        let apart = self.boxes.apart.lock().unwrap().clone();
        let k = self.boxes.known.lock().unwrap();
        k.all.values().filter(|v| v.state != State::Stopped && !apart.contains_key(&v.id)).map(|v| (v.id, v.settings.name.clone(), written(&v.settings))).collect()
    }

    pub(super) fn box_plugs(&self) -> Vec<Plug> {
        let plug = |v: &View| {
            cards(v).map(|(network, address, mac)| Plug { vm: v.id, name: v.settings.name.clone(), network: network.clone(), mac: mac.clone(), fixed: address.iter().copied().collect(), any_address: false, arriving: false, coming_from: None, moving_to: None, epoch: None }).collect::<Vec<_>>()
        };
        self.boxes_with_cards().iter().flat_map(plug).collect()
    }

    /// `given` has the address of those on a network between nodes.
    pub(super) fn box_cards(&self, given: &BTreeMap<(u32, String), std::result::Result<Vec<Ipv4Addr>, String>>, starting: impl Fn(u32) -> bool) -> (Vec<Value>, Vec<Plugged>) {
        let (mut out, mut refused) = (vec![], vec![]);
        for v in self.boxes_with_cards() {
            for (network, address, mac) in cards(&v) {
                let ips = match given.get(&(v.id, network.clone())) {
                    Some(Err(why)) => {
                        refused.push(Plugged { vm: v.id, network: network.clone(), tap: None, mtu: 0, error: Some(why.clone()), given: None, groups: BTreeSet::new(), connections: None });
                        continue;
                    }
                    Some(Ok(ips)) => ips.clone(),
                    None => address.iter().copied().collect(),
                };
                let mut card = json!({ "vm": v.id, "name": crate::seed::hostname_from(&v.settings.name), "network": network, "mac": mac, "ips": ips, "running": v.state != State::Stopped || starting(v.id), "cable": true });
                if let Some(l) = v.settings.connection_limit {
                    card["connections"] = l.into();
                }
                out.push(card);
            }
        }
        (out, refused)
    }

    /// The cables for one that is about to start, whose ports are already there.
    fn wires(&self, v: &View, ports: &[Plugged]) -> Result<Vec<Wire>> {
        let mut out = vec![];
        for (network, _, mac) in cards(v) {
            let refused = |m: &str| Error::conflict(format!("The container cannot use the network {network}: {m}"));
            let port = ports.iter().find(|p| p.vm == v.id && p.network == *network).ok_or_else(|| refused("the network module did not answer about it"))?;
            if let Some(e) = &port.error {
                return Err(refused(e));
            }
            let link = port.tap.clone().filter(|t| is_safe_name(t, 15)).ok_or_else(|| refused("there is no interface for it"))?;
            let inner = link.strip_prefix("oxt").map(|r| format!("oxq{r}")).ok_or_else(|| refused("its interface is not the one of a container"))?;
            let g = port.given.clone().ok_or_else(|| refused("the network module of this node is from an older version than this server, and does not say what address it has"))?;
            let address = g.address.ok_or_else(|| refused("write the address that the container will have, because nobody gives them in this network"))?;
            out.push(Wire {
                network: network.clone(), link, inner, mac: mac.clone(), mtu: port.mtu, address, prefix: g.prefix, gateway: g.router, dns: g.dns.into_iter().take(3).collect(),
                zone: g.zone, name: g.name, address6: g.address6, router6: g.router6,
            });
        }
        Ok(out)
    }

    // ---- Starting and stopping ----

    fn box_turn(&self, id: u32) -> Arc<tokio::sync::Mutex<()>> {
        self.boxes.turns.lock().unwrap().entry(id).or_default().clone()
    }

    /// The only way in which a container starts.
    pub async fn start_box(&self, id: u32) -> Result<()> {
        let turn = self.box_turn(id);
        let _turn = turn.lock().await;
        let stops = self.stops_of(id);
        if stops.is_none() {
            return Err(Error::conflict("The container is stopping: wait until it ends"));
        }
        self.start_box_now(id, stops).await?.then_some(()).ok_or_else(|| Error::conflict(MEANWHILE))
    }

    fn stops_of(&self, id: u32) -> Option<u64> {
        self.boxes.stops.lock().unwrap().of(id)
    }

    /// `stops`: those that there were when it was decided. With another one since then, it is left
    /// stopped, and that is what `false` says.
    async fn start_box_now(&self, id: u32, stops: Option<u64>) -> Result<bool> {
        let stopped = || stops.is_none() || self.stops_of(id) != stops;
        // Its settings may have changed a moment ago.
        self.look_at_boxes().await?;
        let v = self.known_box(id).ok_or_else(|| Error::not_found(format!("Container {id} does not exist")))?;
        if v.state != State::Stopped {
            return Err(Error::conflict("The container is already running"));
        }
        if stopped() {
            return Ok(false);
        }
        let apart = self.box_apart(id).is_some();
        let done = if apart || cards(&v).next().is_none() {
            self.ask_box(Ask::Start { id, wires: vec![], apart }, 180).await
        } else {
            let _ports = self.hold_ports(id);
            let mut tries = 0;
            let done = loop {
                let ports = self.sync_ports().await?;
                let wires = self.wires(&v, &ports)?;
                let done = self.ask_box(Ask::Start { id, wires, apart: false }, 180).await;
                // The system takes away the cards of one that has just stopped an instant after it says so: the network module may have
                // counted with the old one. Nothing was started, and with the next look it makes another.
                tries += 1;
                match &done {
                    Err(e) if tries < 8 && e.message.contains("The card for the network") && e.message.contains("is not there") => tokio::time::sleep(Duration::from_millis(250)).await,
                    _ => break done,
                }
            };
            let _ = self.look_at_boxes().await;
            done
        };
        let stopped = done.is_ok() && stopped();
        if stopped {
            // That one may have come before there was anything to stop.
            let _ = self.ask_box::<()>(Ask::Stop { id, seconds: GRACE }, u64::from(GRACE) + 90).await;
        }
        let _ = self.look_at_boxes().await;
        done.map(|()| !stopped)
    }

    /// `seconds` for it to end by itself; none and it ends at once.
    pub async fn stop_box(&self, id: u32, seconds: u32) -> Result<()> {
        let _stopping = Stopping::new(&self.boxes.stops, id);
        let starting = self.box_turn(id).try_lock().is_err();
        match self.stop_box_now(id, seconds).await {
            // There was nothing yet, and there will not be.
            Err(e) if starting && e.status == StatusCode::CONFLICT && self.known_box(id).is_some_and(|v| v.state == State::Stopped) => Ok(()),
            done => done,
        }
    }

    async fn stop_box_now(&self, id: u32, seconds: u32) -> Result<()> {
        // Whoever stops it does not want it to start again by itself.
        self.forget_start(id);
        let done = self.ask_box(Ask::Stop { id, seconds }, u64::from(seconds) + 90).await;
        let _ = self.look_at_boxes().await;
        done
    }

    pub async fn restart_box(&self, id: u32, seconds: u32) -> Result<()> {
        let turn = self.box_turn(id);
        let _turn = turn.lock().await;
        let stops = self.stops_of(id);
        self.stop_box_now(id, seconds).await?;
        self.start_box_now(id, stops).await?.then_some(()).ok_or_else(|| Error::conflict(MEANWHILE))
    }

    /// Asks for something that changes it, and learns how it was left.
    pub async fn changing_box(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.boxes.changing.lock().await
    }

    pub async fn change_box<T: DeserializeOwned + Send + 'static>(&self, ask: Ask, secs: u64) -> Result<T> {
        let done = self.ask_box(ask, secs).await;
        let _ = self.look_at_boxes().await;
        done
    }

    /// Nobody has permission for it yet, whatever happened before.
    pub async fn new_box(&self, ask: Ask, secs: u64) -> Result<u32> {
        self.given_boxes().await?;
        let id = self.ask_box::<u32>(ask, secs).await?;
        self.no_longer_apart_box(id);
        let clean = self.release_id(id).await;
        if clean.is_err() {
            // Whoever may make them may not always delete them, and this one was never theirs.
            let _ = self.tell_box::<()>(Ask::Delete { id }, 120).await;
        }
        let _ = self.look_at_boxes().await;
        clean.map(|()| id)
    }

    pub async fn delete_box(&self, id: u32) -> Result<()> {
        let v = self.known_box(id).ok_or_else(|| Error::not_found(format!("Container {id} does not exist")))?;
        if v.state != State::Stopped {
            return Err(Error::conflict("Stop the container first"));
        }
        // Once it is deleted nobody knows it.
        let groups = if cards(&v).next().is_some() { self.groups_asked(id).await } else { None };
        self.release_id(id).await?;
        self.remember_gone_as(v.identity, id, &v.settings.name, groups)?;
        self.boxes.known.lock().unwrap().gone.insert(id);
        if let Err(e) = self.change_box::<()>(Ask::Delete { id }, 120).await {
            self.boxes.known.lock().unwrap().gone.remove(&id);
            return Err(e);
        }
        self.forget_tags(id);
        self.no_longer_apart_box(id);
        let _ = std::fs::remove_file(self.box_history_file(id));
        self.check_ports();
        Ok(())
    }

    // ---- By themselves ----

    fn started_file(&self) -> PathBuf {
        self.data.join("containers-started.json")
    }

    fn save_started(&self, s: &Started) {
        if let Err(e) = serde_json::to_vec(s).map_err(Into::into).and_then(|b| write_atomic(&self.started_file(), &b)) {
            eprintln!("Warning: could not record the automatic start of the containers: {e:#}");
        }
    }

    fn started(&self) -> Started {
        std::fs::read(self.started_file()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    fn forget_start(&self, id: u32) {
        self.boxes.known.lock().unwrap().tries.remove(&id);
        let _one = self.boxes.list.lock().unwrap();
        let mut s = self.started();
        if s.waiting.contains(&id) {
            s.waiting.retain(|w| *w != id);
            self.save_started(&s);
        }
    }

    /// Follows them: starts those that start with the node, and those that ended by themselves and have
    /// to go on.
    pub async fn follow_boxes(self: Arc<Self>, tasks: Arc<Tasks>) {
        if !cfg!(target_os = "linux") {
            return;
        }
        let boot = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap_or_default().trim().to_string();
        let (mut first, mut measured) = (true, Instant::now() - MEASURE);
        let mut saved = Instant::now();
        loop {
            let stops = self.boxes.stops.lock().unwrap().clone();
            let ok = self.look_at_boxes().await.is_ok();
            if ok && first {
                first = false;
                // A backup of a server that died halfway keeps what it set aside.
                for id in self.box_ids() {
                    let _ending = self.boxes.ending.lock().await;
                    // One of this server, which began before this look.
                    if self.boxes.busy.lock().unwrap().contains_key(&id) {
                        continue;
                    }
                    let _ = self.ask_box::<bool>(Ask::BackupEnd { id }, 60).await;
                }
                self.clone().start_with_node(&boot, &tasks);
            }
            if ok {
                self.start_again_boxes(&tasks, &stops);
            }
            if ok && measured.elapsed() >= MEASURE {
                measured = Instant::now();
                self.measure_boxes().await;
            }
            if saved.elapsed() >= Duration::from_secs(300) {
                saved = Instant::now();
                self.save_box_usage().await;
            }
            tokio::time::sleep(LOOK).await;
        }
    }

    fn start_with_node(self: Arc<Self>, boot: &str, tasks: &Arc<Tasks>) {
        let one = self.boxes.list.lock().unwrap();
        let mut s = self.started();
        if s.boot != boot {
            let k = self.boxes.known.lock().unwrap();
            let mut list: Vec<_> = k.all.values().filter(|v| v.state == State::Stopped).filter_map(|v| Some((v.settings.autostart?.order, v.id))).collect();
            drop(k);
            list.sort_unstable();
            s = Started { boot: boot.into(), waiting: list.into_iter().map(|(_, id)| id).collect() };
            self.save_started(&s);
        }
        drop(one);
        let tasks = tasks.clone();
        tokio::spawn(async move {
            for id in s.waiting {
                if !self.started().waiting.contains(&id) {
                    continue;
                }
                let Some(rule) = self.known_box(id).filter(|v| v.state == State::Stopped).and_then(|v| v.settings.autostart) else { self.forget_start(id); continue };
                let this = self.clone();
                // What is missing right after booting, such as a network, takes a while.
                let task = tasks.spawn("automatic start", Some(id), "oxhive", async move {
                    let mut done = this.start_box(id).await;
                    for wait in [5, 15, 40] {
                        if done.is_ok() || !this.started().waiting.contains(&id) {
                            break;
                        }
                        tokio::time::sleep(Duration::from_secs(wait)).await;
                        done = this.start_box(id).await;
                    }
                    this.forget_start(id);
                    done
                });
                tasks.finished(task).await;
                tokio::time::sleep(Duration::from_secs(rule.delay_secs.into())).await;
            }
        });
    }

    /// `stops`: from before it was known which ones ended.
    fn start_again_boxes(self: &Arc<Self>, tasks: &Arc<Tasks>, stops: &Stops) {
        let mut due = vec![];
        {
            let mut k = self.boxes.known.lock().unwrap();
            let k = &mut *k;
            for v in k.all.values().filter(|v| v.settings.restart && v.busy.is_none() && stops.of(v.id).is_some()) {
                if v.state != State::Stopped {
                    if v.started.is_some_and(|t| now().saturating_sub(t) > STEADY) {
                        k.tries.remove(&v.id);
                    }
                    continue;
                }
                let Some(e) = v.ended.as_ref().filter(|e| !e.asked) else { continue };
                let (n, at) = k.tries.get(&v.id).copied().unwrap_or((0, 0));
                // One that somebody started and could not start was told to them already.
                if e.problem.is_some() && n == 0 || now() < at.max(e.at + BACK_OFF[n.min(BACK_OFF.len() - 1)]) {
                    continue;
                }
                k.tries.insert(v.id, (n + 1, now() + BACK_OFF[n.min(BACK_OFF.len() - 1)]));
                due.push(v.id);
            }
        }
        for id in due {
            let (this, stops) = (self.clone(), stops.of(id));
            tasks.spawn("start again, because it ended by itself", Some(id), "oxhive", async move {
                let turn = this.box_turn(id);
                let _turn = turn.lock().await;
                Ok((!this.start_box_now(id, stops).await?).then(|| MEANWHILE.to_string()))
            });
        }
    }

    // ---- Use ----

    pub(super) fn box_history_file(&self, id: u32) -> PathBuf {
        self.data.join("containers").join(format!("{id}.bin"))
    }

    pub(super) fn box_history(&self, id: u32) -> Result<Arc<Series>> {
        let mut k = self.boxes.known.lock().unwrap();
        if !k.all.contains_key(&id) {
            return Err(Error::not_found(format!("Container {id} does not exist")));
        }
        Ok(k.used.entry(id).or_insert_with(|| Measured { at: Instant::now() - MEASURE * 10, raw: Usage::default(), cpu: None, history: Meter::default().history }).history.clone())
    }

    async fn measure_boxes(&self) {
        let Ok(all) = self.ask_box::<Uses>(Ask::Use {}, 20).await else { return };
        let (at, wall) = (Instant::now(), unix());
        for (id, u) in all {
            let Ok(history) = self.box_history(id) else { continue };
            let mut k = self.boxes.known.lock().unwrap();
            let Some(v) = k.all.get(&id) else { continue };
            let (share, used) = (f64::from(v.settings.cpu) / 100.0, v.used);
            let Some(m) = k.used.get_mut(&id) else { continue };
            let secs = (at - m.at).as_secs_f64();
            let mut got = vec![(Metric::Memory, u.memory as f64, secs.min(20.0)), (Metric::Space, used as f64, secs.min(20.0))];
            // Another start begins to count again.
            if m.raw.pid == u.pid && secs < 30.0 {
                let rate = |a: u64, b: u64| b.saturating_sub(a) as f64 / secs;
                let cpu = (rate(m.raw.cpu, u.cpu) / 1e6 / share * 100.0).clamp(0.0, 100.0);
                m.cpu = Some(cpu);
                got.extend([(Metric::Cpu, cpu, secs), (Metric::DiskRead, rate(m.raw.read, u.read), secs), (Metric::DiskWrite, rate(m.raw.written, u.written), secs), (Metric::NetIn, rate(m.raw.received, u.received), secs), (Metric::NetOut, rate(m.raw.sent, u.sent), secs)]);
            } else {
                m.cpu = None;
            }
            (m.at, m.raw) = (at, u);
            drop(k);
            history.add(wall, &got);
        }
    }

    pub async fn save_box_usage(&self) {
        let all: Vec<_> = self.boxes.known.lock().unwrap().used.iter().map(|(id, m)| (*id, m.history.clone())).collect();
        let _ = std::fs::create_dir_all(self.data.join("containers"));
        for (id, h) in all {
            if let Err(e) = h.save(&self.box_history_file(id)).await {
                eprintln!("Warning: the history of container {id} cannot be written: {e}");
            }
        }
    }

    // ---- Backups ----

    /// Only the copy: it is read back later, like with a machine.
    pub(super) async fn backup_box(self: &Arc<Self>, id: u32, automatic: bool) -> Result<(Option<String>, Backup)> {
        let v = self.known_box(id).ok_or_else(|| Error::not_found(format!("Container {id} does not exist")))?;
        let busy = Busy::new(Job::Backup);
        {
            let _ending = self.boxes.ending.lock().await;
            match self.boxes.busy.lock().unwrap().entry(id) {
                Entry::Occupied(_) => return Err(Error::conflict("A backup of this container is already running")),
                Entry::Vacant(e) => e.insert(busy.clone()),
            };
        }
        busy.follow(format!("POST /containers/{id}/backups/cancel"));
        let done = self.copy_box(&v, automatic, busy.clone()).await;
        self.boxes.busy.lock().unwrap().remove(&id);
        let b = done.map_err(|e| if busy.cancelled() { Error::conflict("Backup cancelled") } else { Error { message: format!("The backup failed; the container was not affected. {}", e.message), ..e } })?;
        let caught = (v.state != State::Stopped).then(|| "The disks were caught at one instant while it ran, as after a power cut".to_string());
        Ok((caught, b))
    }

    async fn copy_box(self: &Arc<Self>, v: &View, automatic: bool, busy: Arc<Busy>) -> Result<Backup> {
        let id = v.id;
        // Known before starting: without knowing it, there would be one that anybody could delete.
        let protect = self.protection_of(id)?;
        // Whoever deletes it takes it out of them, and then nobody would know. Without an answer, the backup does not say.
        let groups = self.groups_asked(id).await;
        let a: Aside = self.ask_box(Ask::BackupBegin { id }, 120).await?;
        let socket = self.boxes.socket.get().cloned().unwrap_or_default();
        let mut container = serde_json::to_value(&a.saved)?;
        let later = take_later(&mut container["settings"]);
        let meta = Meta { owner: id.to_string(), label: v.settings.name.clone(), automatic, config: json!({ CONTAINER: container, CONTAINER_LATER: later, "identity": v.identity, net_groups::GROUPS: groups, tags::TAGS: self.tags_for_backup(v) }) };
        let saved = self.repo(move |repo| {
            let mut sources = vec![];
            for (index, size) in a.sizes.iter().enumerate() {
                let disk = client::ask_with_file::<()>(&socket, &Ask::BackupDisk { id, index }, Duration::from_secs(30))?.1.context("the module did not give the disk")?;
                sources.push(Source { name: format!("disk-{index}"), size: *size, zeros: vec![], base: None, read: Box::new(move |at, buf| read_at(&disk, at, buf)) });
            }
            busy.total.store(a.sizes.iter().sum(), std::sync::atomic::Ordering::Relaxed);
            repo.create(meta, sources, &mut |done| busy.step(done))
        })
        .await;
        let whole = self.ask_box::<bool>(Ask::BackupEnd { id }, 60).await;
        let b = saved?;
        if !matches!(whole, Ok(true)) {
            // What it has is not of one instant: worse than none.
            self.delete_backup(Place::First, b.id.clone()).await?;
            whole?;
            return Err(Error::conflict("It wrote more meanwhile than there is room to set aside. Try again when it writes less, or free some space"));
        }
        // Only now, because one that is not whole has to go.
        if let Some(seconds) = protect {
            let (it, until) = (b.id.clone(), crate::tasks::now() + seconds);
            self.repo(move |r| r.protect(&it, until)).await?;
        }
        Ok(b)
    }

    pub(super) fn cancel_box_backup(&self, id: u32) -> Result<()> {
        self.boxes.busy.lock().unwrap().get(&id).map(|b| b.cancel()).ok_or_else(|| Error::conflict("No backup of this container is running"))
    }

    /// Always a new one: nothing is overwritten.
    pub(super) async fn restore_box(self: &Arc<Self>, repo: Arc<Repo>, b: Backup, mut saved: Saved) -> Result<u32> {
        door::whole_box(&mut saved.settings);
        let apart = self.apart_from(&b, &saved.settings).await;
        self.given_boxes().await?;
        let id: u32 = self.ask_box(Ask::RestoreBegin { saved, sizes: b.disks.iter().map(|d| d.size).collect() }, 60).await?;
        // Before anybody can start it.
        let known = match &apart {
            Some(why) => self.set_box_apart(id, why),
            None => { self.no_longer_apart_box(id); Ok(()) }
        };
        if let Err(e) = match known { Ok(()) => self.release_id(id).await, e => e } {
            self.no_longer_apart_box(id);
            let _ = self.change_box::<u32>(Ask::RestoreEnd { id, good: false }, 120).await;
            return Err(e);
        }
        let socket = self.boxes.socket.get().cloned().unwrap_or_default();
        let config = b.meta.config.clone();
        let written = blocking(move || {
            for (index, d) in b.disks.iter().enumerate() {
                ensure!(d.name == format!("disk-{index}"), "the backup does not have its disks in order");
                let disk = client::ask_with_file::<()>(&socket, &Ask::RestoreDisk { id, index }, Duration::from_secs(30))?.1.context("the module did not give the disk")?;
                // They all go to the same place.
                if index == 0 {
                    let needed = b.disks.iter().map(|d| repo.data_in(d)).sum::<anyhow::Result<u64>>()?;
                    fits("The folder of the containers", needed, free_at(&disk)?)?;
                }
                repo.restore(d, &mut |at, data| write_at(&disk, at, data)).map_err(|e| {
                    let full = e.downcast_ref::<std::io::Error>().is_some_and(|e| e.kind() == std::io::ErrorKind::StorageFull);
                    if full { NotNow("The folder of the containers filled up while the backup was being written. Nothing was left behind".into()).into() } else { e }
                })?;
            }
            Ok(())
        })
        .await;
        let done = self.change_box::<u32>(Ask::RestoreEnd { id, good: written.is_ok() }, 900).await;
        let done = match written.map_err(Error::from).and(done) {
            Ok(done) => done,
            Err(e) => {
                self.no_longer_apart_box(id);
                return Err(e);
            }
        };
        if let Some(v) = self.known_box(done) {
            let who = net_groups::Who { id: done, card: cards(&v).next().is_some(), uid: Some(v.identity.clone()).filter(|u| !u.is_empty()) };
            self.groups_again(who, &config, apart.map(|_| net_groups::NOT_JOINED)).await;
        }
        self.bring_tags(done, &config).await;
        Ok(done)
    }

    /// Whose a backup is goes by this, as with machines. Without the module nobody knows them, and
    /// then none of their backups is of one that is here: no rule deletes any.
    pub(super) fn box_identities(&self) -> BTreeMap<u32, String> {
        self.boxes.known.lock().unwrap().all.values().filter(|v| !v.identity.is_empty()).map(|v| (v.id, v.identity.clone())).collect()
    }

    /// Those that can be backed up.
    pub(super) fn known_boxes(&self) -> Vec<u32> {
        let k = self.boxes.known.lock().unwrap();
        if k.fault.is_some() || !k.heard { vec![] } else { k.all.keys().copied().collect() }
    }
}

#[cfg(unix)]
fn read_at(f: &std::fs::File, at: u64, buf: &mut [u8]) -> anyhow::Result<()> {
    Ok(std::os::unix::fs::FileExt::read_exact_at(f, buf, at)?)
}
#[cfg(unix)]
fn write_at(f: &std::fs::File, at: u64, data: &[u8]) -> anyhow::Result<()> {
    Ok(std::os::unix::fs::FileExt::write_all_at(f, data, at)?)
}
#[cfg(unix)]
fn free_at(f: &std::fs::File) -> anyhow::Result<u64> {
    let s = rustix::fs::fstatvfs(f)?;
    Ok(s.f_bavail.saturating_mul(s.f_frsize))
}
#[cfg(not(unix))]
fn free_at(_: &std::fs::File) -> anyhow::Result<u64> {
    anyhow::bail!(client::NOT_RUNNING)
}
#[cfg(not(unix))]
fn read_at(_: &std::fs::File, _: u64, _: &mut [u8]) -> anyhow::Result<()> {
    anyhow::bail!(client::NOT_RUNNING)
}
#[cfg(not(unix))]
fn write_at(_: &std::fs::File, _: u64, _: &[u8]) -> anyhow::Result<()> {
    anyhow::bail!(client::NOT_RUNNING)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manager::backup::tests::Lab;

    /// Otherwise the one that was stopped would start again by itself.
    #[tokio::test(flavor = "multi_thread")]
    async fn stopping_one_while_another_starts_forgets_both() {
        let lab = Lab::new().await;
        let m = &lab.0;
        m.save_started(&Started { boot: "this".into(), waiting: (200..216).collect() });
        std::thread::scope(|s| (200..216).for_each(|id| _ = s.spawn(move || m.forget_start(id))));
        assert_eq!(m.started().waiting, Vec::<u32>::new());
        assert_eq!(m.started().boot, "this");
    }

    /// The containers ask for the volumes. If those asked for the containers again when there is bad news, a module that comes and
    /// goes would keep both asking for ever.
    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "multi_thread")]
    async fn asking_for_the_containers_ends_with_a_module_that_comes_and_goes() {
        use std::io::{BufRead, BufReader, Write};
        let lab = Lab::new().await;
        let m = lab.0.clone();
        let socket = lab.1.join("boxes.sock");
        let l = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let asked = Arc::new(Mutex::new((0, 0)));
        let (n, k) = (asked.clone(), m.clone());
        std::thread::spawn(move || {
            for s in l.incoming() {
                let (mut s, mut line) = (s.unwrap(), String::new());
                BufReader::new(&s).read_line(&mut line).unwrap();
                match serde_json::from_str(&line).unwrap() {
                    Ask::List {} => n.lock().unwrap().0 += 1,
                    Ask::Volumes {} => {
                        n.lock().unwrap().1 += 1;
                        // Meanwhile somebody else asked, and it was not there.
                        let mut k = k.boxes.known.lock().unwrap();
                        (k.fault, k.volumes_heard) = (Some(Fault::new(Why::Absent, client::NOT_RUNNING)), false);
                    }
                    other => panic!("nobody has to ask for {other:?}"),
                }
                let _ = s.write_all(br#"{"Ok":[]}"#);
            }
        });
        m.use_boxes(socket);
        let ended = tokio::time::timeout(Duration::from_secs(10), m.look_at_boxes()).await;
        let asked = *asked.lock().unwrap();
        assert!(ended.is_ok(), "after 10 s it goes on asking: {asked:?} times for the containers and the volumes");
        ended.unwrap().unwrap();
        assert_eq!(asked, (1, 1));
    }
}
