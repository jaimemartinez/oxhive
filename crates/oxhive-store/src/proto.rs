//! Messages between the writer and the replicas, and the transport that carries them.

use crate::Key;
use serde::{Deserialize, Serialize};
use std::time::Duration;

pub type NodeId = u32;

/// A `nonce` that says who made it. Slot 0 is nobody: the volume was given back.
pub fn nonce_of(slot: NodeId, random: u64) -> u64 {
    random << 8 | (slot as u64 & 0xff)
}

pub fn slot_of(nonce: u64) -> NodeId {
    (nonce & 0xff) as NodeId
}

/// The one that a writer leaves when it finishes. `complete`: every replica had everything.
pub fn farewell(slot: NodeId, random: u64, complete: bool) -> u64 {
    nonce_of(0, random << 9 | (slot as u64 & 0xff) << 1 | complete as u64)
}

/// Who had it last, whether it has finished or not.
pub fn last_of(nonce: u64) -> NodeId {
    if slot_of(nonce) == 0 { (nonce >> 9 & 0xff) as NodeId } else { slot_of(nonce) }
}

pub fn left_complete(nonce: u64) -> bool {
    slot_of(nonce) == 0 && nonce >> 8 & 1 == 1
}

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
    /// `None`: no reachable replica holds this data; record that it is missing. Empty: all zeros.
    #[serde(with = "serde_bytes")]
    pub data: Option<Vec<u8>>,
}

/// What a replica has of a block.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Found {
    pub key: Key,
    /// If intact. Empty: all zeros.
    #[serde(with = "serde_bytes")]
    pub data: Option<Vec<u8>>,
}

/// Any request can be repeated or arrive late without harm.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Request {
    /// Promises not to serve lower epochs. Creates the volume if it does not exist. `guard` is the
    /// epoch given by whoever decides where machines run, if anybody does: a lower one than the
    /// last seen is refused for ever, whatever the epoch of the writer.
    Prepare { blocks: u64, guard: Option<u64> },
    /// Who has the volume. Changes nothing, and anybody may ask.
    Peek,
    Inventory { from: u64 },
    /// With `joining`, catches up a replica that has not sealed the epoch yet.
    Write { items: Vec<Item>, joining: bool },
    /// The replica now holds the whole starting state of the epoch. `suspicion` is the level
    /// it gave when promising: if it changed, it has lost something again.
    Seal { suspicion: u64 },
    Beat,
    Read { blocks: Vec<u64> },
    Scrub { bytes: u64 },
    /// Stores what it already knows again, only to see how long that takes. Anybody may ask.
    Rehearse,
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
    /// One for each block asked for.
    Blocks(Vec<Option<Found>>),
    /// `nonce` is the one of the holder of the promise. `lost`: blocks known to be damaged.
    Peeked { promised: u64, nonce: u64, guard: u64, sealed: u64, healthy: bool, lost: u64, stored: u64 },
    Scrubbed { read: u64, lost: Vec<u64> },
    /// There is a newer writer.
    Fenced { epoch: u64 },
    /// The machine was given to somebody else, with this epoch.
    Outdated { guard: u64 },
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
    /// Whether it makes sense to send anything to that replica. If in doubt, it does.
    fn reachable(&self, _: NodeId) -> bool {
        true
    }
    /// Monotonic clock.
    fn now(&self) -> Duration;
}
