//! Reads the other modules over loopback. Each one is optional and fails on its own.

use crate::now;
use anyhow::{Context, Result, ensure};
use reqwest::Client;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

const MAX_REPLY: usize = 8 << 20;

#[derive(Clone, Debug, PartialEq)]
pub enum Reading<T> {
    Ok(T),
    /// Not installed or not running: only some modules are always expected.
    Absent,
    Error(String),
}

impl<T> Reading<T> {
    pub fn ok(&self) -> Option<&T> {
        if let Self::Ok(v) = self { Some(v) } else { None }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Node {
    pub hostname: Option<String>,
    pub version: String,
    pub uptime: u64,
    pub cores: u32,
    pub cpu_percent: f64,
    pub memory_total: u64,
    pub memory_used: u64,
}

/// Free space where the machines or the backups are.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Store {
    pub name: String,
    pub total: u64,
    pub free: u64,
    /// How many more files fit, and in all. Null where only the space limits them. An older server does not tell it.
    #[serde(default)]
    pub files_left: Option<(u64, u64)>,
    /// Why it cannot be used, and then its space is not known.
    #[serde(default)]
    pub problem: Option<String>,
    /// How its disks are, if it is kept in several nodes: `complete`, `rebuilding`, `at_risk`, `stopped` or `unknown`.
    #[serde(default)]
    pub copies: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Vm {
    pub id: u32,
    pub name: String,
    pub status: String,
    /// Its automatic start has not come yet.
    pub waiting: bool,
    pub cores: u32,
    pub cpu_percent: f64,
    pub memory: u64,
    pub memory_used: u64,
    pub started: Option<u64>,
    pub disks: u32,
    /// The last thing asked of its power was to stop.
    pub stop_asked: bool,
    /// What ended it, if it was the system or something outside.
    #[serde(default)]
    pub ended: Option<String>,
    /// How many times it stopped by itself on this node in the last hour, if it is protected.
    #[serde(default)]
    pub crashes: u32,
    /// It was started with a configuration that is not the one that the cluster knew.
    #[serde(default)]
    pub copy_changed: bool,
    /// Why the nodes that would start it if this one failed have an older configuration of it.
    #[serde(default)]
    pub copy_behind: Option<String>,
    /// Why it was started without the access that it had on another node, while nobody gives it here.
    #[serde(default)]
    pub no_access: Option<String>,
    /// The cluster has not said yet who has access to it, nor its groups.
    #[serde(default)]
    pub access_unread: bool,
    /// The groups of the firewall where it was before, and is not now.
    #[serde(default)]
    pub left_groups: Option<LeftGroups>,
    #[serde(default)]
    pub connections: Option<Connections>,
    /// As the guest says, which may say anything. `null` if it does not say it now. An older server does not tell it.
    #[serde(default)]
    pub file_systems: Option<Vec<FileSystem>>,
}

/// One inside a machine.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct FileSystem {
    pub path: String,
    pub used: u64,
    pub total: u64,
}

/// How the open connections of a machine or container go. Missing where nobody counts them.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Connections {
    /// The most that each of its cards may have open at once.
    pub limit: u32,
    /// Seconds since the last one that could not begin because of it.
    #[serde(default)]
    pub ago: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct LeftGroups {
    /// The node that it came from.
    pub from: String,
    pub groups: Vec<String>,
    /// It came from no node: it was restored, and this is why it is not in them.
    #[serde(default)]
    pub why: Option<String>,
}

/// The last time that the system ended a machine for memory. It stays for a day, also if the machine runs again.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct MemoryEnd {
    pub id: u32,
    pub name: String,
    pub at: u64,
    /// Its own process took too much: it was not for lack of memory in the node.
    pub own: bool,
    pub why: String,
}

/// How a container ended the last time.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Ended {
    pub code: Option<i32>,
    pub signal: Option<i32>,
    pub out_of_memory: bool,
    pub asked: bool,
    /// Why it did not even start.
    pub problem: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Container {
    pub id: u32,
    pub name: String,
    /// `running`, `paused` or `stopped`.
    pub state: String,
    /// Something is being done with it.
    pub busy: bool,
    pub ended: Option<Ended>,
    /// It is started again if it ends by itself.
    pub restart: bool,
    /// How many times in a row, without lasting ten minutes.
    pub tries: u32,
    /// Why its automatic start failed, if that was the last thing done with it.
    pub start_failed: Option<String>,
    /// Used and size of its disk, if it is known now.
    pub disk: Option<(u64, u64)>,
    /// The same of each volume that it has.
    pub volumes: BTreeMap<String, Option<(u64, u64)>>,
    pub connections: Option<Connections>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct VmBackups {
    pub good: u32,
    pub damaged: u32,
    pub last_good: Option<u64>,
    /// Whether the newest one, good or bad, passed its check.
    pub last_ok: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Backups {
    pub every_hours: Option<u64>,
    pub unreadable: u32,
    pub vms: BTreeMap<u32, VmBackups>,
    /// Machines whose last backups look like an attack, and why.
    #[serde(default)]
    pub suspicious: BTreeMap<u32, String>,
    /// Anything else that the server has to say of them, already in words.
    #[serde(default)]
    pub notices: Vec<Notice>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Notice {
    pub subject: String,
    pub title: String,
    pub detail: String,
    /// It cannot wait, although others of its rule can.
    #[serde(default)]
    pub critical: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
pub struct Task {
    pub id: u64,
    pub started: u64,
    /// `null` while it runs.
    pub ok: Option<bool>,
}

/// The audit log, in short.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Audit {
    pub records: u64,
    /// The first 48 bits of the hash of the last record.
    pub check: u64,
    pub failing: bool,
    /// Since when it does not reach the computer it is sent to, once it is long. An older server does not tell it.
    #[serde(default)]
    pub away: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Drive {
    pub id: String,
    pub name: String,
    pub model: Option<String>,
    /// `good`, `worn`, `failing` or `unknown`.
    pub health: String,
    pub why: Vec<String>,
    pub mounts: Vec<String>,
    /// Storage locations; `null` is the data folder.
    pub locations: Vec<Option<String>>,
    /// The containers are kept there. An older server does not tell it.
    #[serde(default)]
    pub containers: bool,
}

/// What `oxhive-vm` tells: see `src/watch.rs` there.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Feed {
    pub node: Node,
    pub stores: Vec<Store>,
    pub vms: Vec<Vm>,
    #[serde(default)]
    pub memory_ends: Vec<MemoryEnd>,
    /// `null` if they are not known now. An older server does not tell it.
    #[serde(default)]
    pub boxes: Option<Vec<Container>>,
    /// Why they are not known.
    #[serde(default)]
    pub boxes_error: Option<String>,
    pub backups: Option<Backups>,
    pub backups_error: Option<String>,
    pub tasks: Vec<Task>,
    #[serde(default)]
    pub audit: Option<Audit>,
    /// `null` if nobody could read them.
    #[serde(default)]
    pub drives: Option<Vec<Drive>>,
    /// Rules that did not do something at their hour, in words. An older server does not tell it.
    #[serde(default)]
    pub actions: Option<Vec<Notice>>,
    /// Machines that run a QEMU with a known fault, in words and one for each fault. An older server does not tell it.
    #[serde(default)]
    pub qemu: Option<Vec<Notice>>,
    /// Protected machines with disks where no other node sees their locks, one for each location. An older server does not tell it.
    #[serde(default)]
    pub locks: Option<Vec<Notice>>,
    /// How much of what the cluster keeps for who has access to each machine is taken, from 0 to 1.
    #[serde(default)]
    pub shelf_full: Option<f64>,
    /// Machines that high availability brought and somebody has not got here. An older server does not tell it.
    #[serde(default)]
    pub access: Option<Vec<Notice>>,
    /// What there is to say of the battery of the node. An older server does not tell it.
    #[serde(default)]
    pub ups: Option<Vec<Notice>>,
    /// The mirror of the drives of the system. Null if this node has none.
    #[serde(default)]
    pub mirror: Option<Vec<Notice>>,
    /// What there is to say of the certificate that browsers are shown. Null if this node does not serve HTTPS. An older server does not tell it.
    #[serde(default)]
    pub certificate: Option<Vec<Notice>>,
    /// Whether something keeps the clock of the node in time. Null if it is not known. An older server does not tell it.
    #[serde(default)]
    pub clock: Option<Vec<Notice>>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Module {
    pub name: String,
    pub state: String,
    pub healthy: Option<bool>,
    pub restarts: u64,
    pub failures: u32,
    /// It does not answer, but it is seen to work.
    #[serde(default)]
    pub silent_since: Option<u64>,
    #[serde(default)]
    pub waits_for_drive: bool,
    pub last_exit: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Peer {
    pub id: u64,
    pub name: String,
    pub address: String,
    pub maintenance: bool,
    /// Whether its cluster port accepts connections.
    #[serde(skip)]
    pub up: bool,
}

/// An older module does not tell it.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Consensus {
    pub disk_ms: Option<u64>,
    pub saves: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Cluster {
    pub id: u64,
    pub quorum: bool,
    #[serde(default)]
    pub consensus: Consensus,
    /// With the nodes that answer now, and with all of them. An older module only told the second, as the first.
    #[serde(default)]
    pub failures_tolerated: usize,
    #[serde(default)]
    pub failures_tolerated_with_all: Option<usize>,
    #[serde(default)]
    pub missing: Vec<String>,
    pub nodes: Vec<Peer>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Observation {
    pub at: u64,
    pub vm: Reading<Feed>,
    pub supervisor: Reading<Vec<Module>>,
    pub cluster: Reading<Cluster>,
}

#[derive(Clone, Serialize)]
pub struct SourceState {
    pub name: &'static str,
    /// `ok`, `absent` or `error`.
    pub state: &'static str,
    pub message: Option<String>,
}

impl Observation {
    pub fn sources(&self) -> Vec<SourceState> {
        fn one<T>(name: &'static str, r: &Reading<T>) -> SourceState {
            let (state, message) = match r {
                Reading::Ok(_) => ("ok", None),
                Reading::Absent => ("absent", None),
                Reading::Error(e) => ("error", Some(e.clone())),
            };
            SourceState { name, state, message }
        }
        vec![one("vm", &self.vm), one("supervisor", &self.supervisor), one("cluster", &self.cluster)]
    }
}

pub struct Sources {
    pub vm: SocketAddr,
    pub supervisor: SocketAddr,
    pub cluster_dir: PathBuf,
    /// Shown to `oxhive-vm`, which reads it from the same file.
    pub token: String,
    pub client: Client,
}

pub fn client() -> Result<Client> {
    Ok(Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(1))
        .timeout(Duration::from_secs(8))
        .build()?)
}

impl Sources {
    async fn get<T: DeserializeOwned>(&self, addr: SocketAddr, path: &str, token: Option<&str>) -> Reading<T> {
        let work = async {
            ensure!(addr.ip().is_loopback(), "{addr} is not on this machine");
            let mut r = self.client.get(format!("http://{addr}{path}"));
            if let Some(t) = token {
                r = r.bearer_auth(t);
            }
            let mut r = r.send().await?;
            ensure!(r.status().as_u16() == 200, "it replied with code {}", r.status().as_u16());
            let mut body = Vec::new();
            while let Some(b) = r.chunk().await? {
                body.extend_from_slice(&b);
                ensure!(body.len() <= MAX_REPLY, "its reply is too large");
            }
            serde_json::from_slice(&body).context("unexpected reply")
        };
        match work.await {
            Ok(v) => Reading::Ok(v),
            Err(e) => match e.downcast_ref::<reqwest::Error>() {
                Some(e) if e.is_connect() => Reading::Absent,
                Some(e) if e.is_timeout() => Reading::Error("no answer in time".into()),
                _ => Reading::Error(format!("{e:#}")),
            },
        }
    }

    async fn cluster(&self) -> Reading<Cluster> {
        // This file exists once the node belongs to a cluster.
        let Ok(addr) = tokio::fs::read_to_string(self.cluster_dir.join("api.addr")).await else { return Reading::Absent };
        let token = tokio::fs::read_to_string(self.cluster_dir.join("api.token")).await;
        let (Ok(addr), Ok(token)) = (addr.trim().parse(), token) else {
            return Reading::Error("its address or token cannot be read".into());
        };
        let mut c: Cluster = match self.get(addr, "/v1/cluster", Some(token.trim())).await {
            Reading::Ok(c) => c,
            Reading::Absent => return Reading::Error("it is not running".into()),
            Reading::Error(e) => return Reading::Error(e),
        };
        let probes: Vec<_> = c.nodes.iter().map(|n| (n.id == c.id, n.address.clone())).map(|(own, a)| tokio::spawn(async move { own || answers(&a).await })).collect();
        for (n, p) in c.nodes.iter_mut().zip(probes) {
            n.up = p.await.unwrap_or(false);
        }
        Reading::Ok(c)
    }

    pub async fn observe(&self) -> Observation {
        #[derive(Deserialize)]
        struct Status {
            modules: Vec<Module>,
        }
        let (vm, supervisor, cluster) = tokio::join!(
            self.get(self.vm, "/watch/state", Some(&self.token)),
            self.get::<Status>(self.supervisor, "/status", None),
            self.cluster()
        );
        let supervisor = match supervisor {
            Reading::Ok(s) => Reading::Ok(s.modules),
            Reading::Absent => Reading::Absent,
            Reading::Error(e) => Reading::Error(e),
        };
        Observation { at: now(), vm, supervisor, cluster }
    }
}

async fn answers(address: &str) -> bool {
    let connect = tokio::time::timeout(Duration::from_secs(3), tokio::net::TcpStream::connect(address));
    matches!(connect.await, Ok(Ok(_)))
}
