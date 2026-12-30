//! Where the third vote is, as the cluster agrees on it, and which places each node could use.

use crate::identity::write_private;
use crate::model::{Data, PublicKey, Peer, to_hex};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The record that says it. Only the cluster itself writes it.
pub const THIRD: &str = "cluster-third";
/// Of the location that both nodes see.
const FOLDER: &str = "oxhive-votes";
/// What its address in the consensus begins with. No node can have one like that: it has no port.
const ADDRESS: &str = "vote:";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase", tag = "kind")]
pub enum Kind {
    /// `mark`: the identity of the location. Each node has it wherever it has it.
    Drive { mark: String },
    Witness { address: String, key: PublicKey },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chosen {
    #[serde(flatten)]
    pub kind: Kind,
    /// For people.
    pub name: String,
    /// Of this file and of no other one. It is a key like those of the nodes for the consensus.
    pub nonce: PublicKey,
    /// The two nodes that have a half, the lower one first.
    pub pair: [u64; 2],
    pub by: String,
    /// Unix seconds.
    pub at: u64,
}

impl Chosen {
    /// Its number in the consensus is that of the entry that chose it, so nothing else has it.
    pub fn of(data: &Data) -> Option<(u64, Self)> {
        let r = data.records.get(THIRD)?;
        Some((r.version, serde_json::from_str(&r.value).ok()?))
    }

    pub fn peer(&self) -> Peer {
        Peer { address: format!("{ADDRESS}{}", self.name), key: self.nonce }
    }

    pub fn half(&self, node: u64) -> Option<usize> {
        self.pair.iter().position(|n| *n == node)
    }

    pub fn file(&self, root: &Path) -> PathBuf {
        root.join(FOLDER).join(format!("vote-{}", to_hex(&self.nonce.0[..8])))
    }

    /// As it is told to a person.
    pub fn title(&self) -> String {
        match self.kind {
            Kind::Drive { .. } => format!("the shared drive {}", self.name),
            Kind::Witness { .. } => format!("the witness {}", self.name),
        }
    }
}

pub fn is_third(p: &Peer) -> bool {
    p.address.starts_with(ADDRESS)
}

/// A location that this node has, by the VM manager.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    pub mark: String,
    pub name: String,
    pub path: PathBuf,
    /// Why the vote cannot be there.
    pub why_not: Option<String>,
}

pub fn places_path(log: &Path) -> PathBuf {
    log.with_extension("places.json")
}

pub fn read_places(log: &Path) -> Vec<Place> {
    std::fs::read(places_path(log)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub fn write_places(log: &Path, all: &[Place]) -> anyhow::Result<()> {
    write_private(&places_path(log), &serde_json::to_vec(all)?)
}
