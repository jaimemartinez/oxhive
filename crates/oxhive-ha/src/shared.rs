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

    /// Several leases with their epochs, in one request. Each one has its answer, in the same order.
    fn renew<'a>(&'a self, leases: &'a [(String, u64)]) -> BoxFut<'a, Vec<Result<Heard, Failure>>>;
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

impl HttpShared {
    async fn renew_all(&self, leases: &[(String, u64)]) -> Vec<Result<Heard, Failure>> {
        let all = |e: String| leases.iter().map(|_| Err(Failure::Unknown(e.clone()))).collect();
        let (addr, token) = match (Access { dir: self.dir.clone() }).read() {
            Ok(a) => a,
            Err(e) => return all(e),
        };
        let body = leases.iter().map(|(l, e)| (l.clone(), json!(e))).collect::<serde_json::Map<_, _>>();
        let (status, body) = match http(addr, "PUT", "/v1/leases", &token, Some(Value::Object(body)), self.limit).await {
            Ok(r) => r,
            Err(e) => return all(e),
        };
        match status {
            200 => {}
            // The module of the cluster is still of an earlier version, during an update.
            404 | 405 => {
                let each = leases.iter().map(|(l, e)| Say::Renew { lease: l.clone(), epoch: *e });
                let mut tasks: Vec<_> = each.map(|s| Box::pin(async move { self.say(&s).await })).collect();
                let mut said = vec![];
                // All at once: a slow one must not hold up the others.
                std::future::poll_fn(|cx| {
                    said.resize_with(tasks.len(), || None);
                    for (t, r) in tasks.iter_mut().zip(&mut said).filter(|(_, r)| r.is_none()) {
                        if let std::task::Poll::Ready(v) = t.as_mut().poll(cx) {
                            *r = Some(v);
                        }
                    }
                    if said.iter().all(Option::is_some) { std::task::Poll::Ready(()) } else { std::task::Poll::Pending }
                })
                .await;
                return said.into_iter().flatten().collect();
            }
            _ => return all(message(&body)),
        }
        let said: BTreeMap<String, Value> = match serde_json::from_slice(&body) {
            Ok(v) => v,
            Err(e) => return all(format!("unexpected answer from the cluster module: {e}")),
        };
        let one = |(l, _): &(String, u64)| match said.get(l) {
            Some(v) => match (v["epoch"].as_u64(), v["duration_ms"].as_u64(), v["refused"].as_bool()) {
                (Some(epoch), Some(lasts), _) => Ok(Heard::Lease { epoch, lasts }),
                (_, _, Some(true)) => Err(Failure::Refused(v["message"].as_str().unwrap_or_default().into())),
                _ => Err(Failure::Unknown(v["message"].as_str().unwrap_or("unexpected answer from the cluster module").into())),
            },
            None => Err(Failure::Unknown("the cluster module said nothing of it".into())),
        };
        leases.iter().map(one).collect()
    }
}

impl Shared for HttpShared {
    fn renew<'a>(&'a self, leases: &'a [(String, u64)]) -> BoxFut<'a, Vec<Result<Heard, Failure>>> {
        Box::pin(self.renew_all(leases))
    }

    fn call<'a>(&'a self, say: &'a Say) -> BoxFut<'a, Result<Heard, Failure>> {
        Box::pin(self.say(say))
    }
}
