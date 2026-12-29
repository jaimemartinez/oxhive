//! What is asked of the cluster module of this node, and its HTTP client.

use crate::clock::Ms;
use crate::driver::{Access, BoxFut, Failure, Which, http, message};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct NodeView {
    pub id: u64,
    pub name: String,
    pub capacity: Capacity,
    pub maintenance: bool,
    pub voter: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Capacity {
    pub cpus: u64,
    pub memory_mib: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct LeaseView {
    pub vm: String,
    pub node: u64,
    pub epoch: u64,
    pub renewed: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Record {
    pub value: String,
    pub version: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Consensus {
    /// False when the last change was not saved in time, though there may be a majority.
    pub saves: bool,
}

impl Default for Consensus {
    fn default() -> Self {
        Self { saves: true }
    }
}

/// The vote that two nodes have in a shared drive or in a witness.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Third {
    /// As it is told to a person: "the shared drive nas".
    pub title: String,
    pub votes: bool,
    /// With this node. The other one may know better.
    pub answers: bool,
    #[serde(default)]
    pub spoilt: bool,
}

/// How the memory of this node was chosen. The cluster module of before does not say it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Choice {
    Automatic,
    Chosen,
    #[default]
    #[serde(other)]
    Before,
}

/// Everything shared, as this node knows it: it may be old, but it all comes from the same moment.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Snapshot {
    /// This node.
    pub id: u64,
    pub quorum: bool,
    #[serde(default)]
    pub consensus: Consensus,
    #[serde(default)]
    pub third: Option<Third>,
    #[serde(default)]
    pub memory: Choice,
    /// Last entry of the log it includes.
    pub applied: u64,
    pub nodes: Vec<NodeView>,
    pub leases: Vec<LeaseView>,
    pub records: BTreeMap<String, Record>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Say {
    Read,
    Acquire { lease: String, duration: Ms },
    Renew { lease: String, epoch: u64 },
    /// Only once nothing it allowed can happen any more.
    Release { lease: String, epoch: u64 },
    /// Without a value, deletes it. Refused if it is no longer at version `expect`.
    Put { key: String, value: Option<String>, expect: u64 },
    Flag { node: u64, active: bool },
    /// Takes the node out of the cluster for ever.
    Remove { node: u64, by: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Heard {
    Done,
    Snapshot(Box<Snapshot>),
    /// `lasts` counts from before asking.
    Lease { epoch: u64, lasts: Ms },
}

pub trait Shared: Send + Sync + 'static {
    fn call<'a>(&'a self, say: &'a Say) -> BoxFut<'a, Result<Heard, Failure>>;
}

/// `oxhive-cluster` over HTTP, with the address and token it leaves in its data folder.
pub struct HttpShared {
    pub dir: PathBuf,
    pub limit: Duration,
    pub which: Arc<Which>,
}

impl HttpShared {
    async fn say(&self, say: &Say) -> Result<Heard, Failure> {
        let (addr, token) = Access { dir: self.dir.clone() }.read().map_err(Failure::Unknown)?;
        let (method, path, body) = match say {
            Say::Read => ("GET", "/v1/state".to_string(), None),
            Say::Acquire { lease, duration } => ("POST", format!("/v1/leases/{lease}"), Some(json!({ "duration_ms": duration }))),
            Say::Renew { lease, epoch } => ("PUT", format!("/v1/leases/{lease}"), Some(json!({ "epoch": epoch }))),
            Say::Release { lease, epoch } => ("DELETE", format!("/v1/leases/{lease}?epoch={epoch}"), None),
            Say::Put { key, value, expect } => ("PUT", format!("/v1/records/{key}"), Some(json!({ "value": value, "expect": expect }))),
            Say::Flag { node, active } => ("PUT", format!("/v1/nodes/{node}/maintenance"), Some(json!({ "active": active }))),
            Say::Remove { node, by } => ("DELETE", format!("/v1/nodes/{node}"), Some(json!({ "by": by }))),
        };
        let (status, body) = http(addr, method, &path, &token, body, self.limit).await.map_err(Failure::Unknown)?;
        let odd = |e: serde_json::Error| Failure::Unknown(format!("unexpected answer from the cluster module: {e}"));
        match status {
            200 if matches!(say, Say::Read) => {
                let s: Box<Snapshot> = serde_json::from_slice(&body).map_err(odd)?;
                self.compare(&s, addr, token);
                Ok(Heard::Snapshot(s))
            }
            200 if matches!(say, Say::Acquire { .. } | Say::Renew { .. }) => {
                let v: Value = serde_json::from_slice(&body).map_err(odd)?;
                match (v["epoch"].as_u64(), v["duration_ms"].as_u64()) {
                    (Some(epoch), Some(lasts)) => Ok(Heard::Lease { epoch, lasts }),
                    _ => Err(Failure::Unknown("unexpected answer from the cluster module".into())),
                }
            }
            200..300 => Ok(Heard::Done),
            // Only these come from the shared state; anything else says nothing about it.
            400 | 409 => Err(Failure::Refused(message(&body))),
            _ => Err(Failure::Unknown(message(&body))),
        }
    }
}

impl HttpShared {
    /// The machines have been in another cluster with higher numbers: this one goes above them.
    fn compare(&self, s: &Snapshot, addr: SocketAddr, token: String) {
        let name: Value = s.records.get("cluster-log").and_then(|r| serde_json::from_str(&r.value).ok()).unwrap_or_default();
        *self.which.log.lock().unwrap() = name["id"].as_str().unwrap_or_default().into();
        self.which.applied.store(s.applied, Ordering::SeqCst);
        let highest = self.which.highest.load(Ordering::SeqCst);
        if !s.quorum || highest < s.applied || self.which.rising.swap(true, Ordering::SeqCst) {
            return;
        }
        let which = self.which.clone();
        tokio::spawn(async move {
            let r = http(addr, "POST", "/v1/rise", &token, Some(json!({ "above": highest })), Duration::from_secs(120)).await;
            let (e, wait) = match r {
                Ok((204, _)) => (None, 0),
                Ok((_, body)) => (Some(message(&body)), 60),
                Err(e) => (Some(e), 10),
            };
            if let Some(e) = e.filter(|e| which.told.lock().unwrap().replace(e.clone()).as_ref() != Some(e)) {
                eprintln!("WARNING: some machine was started with number {highest}, above the log of this cluster: {e}");
            }
            tokio::time::sleep(Duration::from_secs(wait)).await;
            which.rising.store(false, Ordering::SeqCst);
        });
    }
}

impl Shared for HttpShared {
    fn call<'a>(&'a self, say: &'a Say) -> BoxFut<'a, Result<Heard, Failure>> {
        Box::pin(self.say(say))
    }
}
