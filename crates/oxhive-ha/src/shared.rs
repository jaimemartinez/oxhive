//! What is asked of the cluster module of this node, and its HTTP client.

use crate::clock::Ms;
use crate::driver::{Access, BoxFut, Failure, http, message};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::PathBuf;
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

/// Everything shared, as this node knows it: it may be old, but it all comes from the same moment.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Snapshot {
    /// This node.
    pub id: u64,
    pub quorum: bool,
    #[serde(default)]
    pub consensus: Consensus,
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
        };
        let (status, body) = http(addr, method, &path, &token, body, self.limit).await.map_err(Failure::Unknown)?;
        let odd = |e: serde_json::Error| Failure::Unknown(format!("unexpected answer from the cluster module: {e}"));
        match status {
            200 if matches!(say, Say::Read) => Ok(Heard::Snapshot(serde_json::from_slice(&body).map_err(odd)?)),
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

impl Shared for HttpShared {
    fn call<'a>(&'a self, say: &'a Say) -> BoxFut<'a, Result<Heard, Failure>> {
        Box::pin(self.say(say))
    }
}
