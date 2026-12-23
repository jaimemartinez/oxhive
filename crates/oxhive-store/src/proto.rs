//! Messages between the writer and the replicas, and the transport that carries them.

use crate::Key;
use serde::{Deserialize, Serialize};
use std::time::Duration;

pub type NodeId = u32;

/// Who is asking and about which volume. `nonce` tells apart two writers with the same epoch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lease {
    pub vol: u64,
    pub epoch: u64,
    pub nonce: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub block: u64,
    pub key: Key,
    /// `None`: no reachable replica holds this data; record that it is missing.
    pub data: Option<Vec<u8>>,
}

/// Any request can be repeated or arrive late without harm.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Request {
    /// Promises not to serve lower epochs. Creates the volume if it does not exist.
    Prepare { blocks: u64 },
    Inventory { from: u64 },
    /// With `joining`, catches up a replica that has not sealed the epoch yet.
    Write { items: Vec<Item>, joining: bool },
    /// The replica now holds the whole starting state of the epoch. `suspicion` is the level
    /// it gave when promising: if it changed, it has lost something again.
    Seal { suspicion: u64 },
    Beat,
    Read { block: u64 },
    Scrub { bytes: u64 },
}

/// Standing of a replica regarding a volume.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Standing {
    pub suspicion: u64,
    pub healthy: bool,
    pub sealed: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Response {
    /// Answer to `Prepare`, `Beat` and `Seal`.
    Ok(Standing),
    Inventory { standing: Standing, blocks: Vec<(u64, Key, bool)>, next: Option<u64> },
    Written,
    /// Version held by the replica and, if intact, the data.
    Block(Option<(Key, Option<Vec<u8>>)>),
    Scrubbed { read: u64, lost: Vec<u64> },
    /// There is a newer writer.
    Fenced { epoch: u64 },
    /// This replica has not promised or sealed the epoch, or is no longer trusted.
    NotReady,
    NoSpace,
    Failed(String),
}

/// Channel to the replicas. May lose, repeat, delay and reorder messages.
pub trait Transport {
    /// Neither waits for nor guarantees delivery.
    fn send(&mut self, node: NodeId, id: u64, lease: Lease, req: Request);
    /// Next answer, or `None` on timeout.
    fn recv(&mut self, timeout: Duration) -> Option<(NodeId, u64, Response)>;
    /// Monotonic clock.
    fn now(&self) -> Duration;
}
