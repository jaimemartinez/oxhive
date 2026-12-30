//! How much memory this node puts in the cluster. By default all that it has, read again while it runs, so
//! that a node with more memory needs nothing else. Or what somebody chose.
//!
//! What a node said when it joined is part of its registration and does not change. Versions of before go by
//! that, so there is always a figure there, and the last one read goes beside it, in a record.

use crate::identity::{node_exists, write_private};
use crate::model::{NodeInfo, Record};
use crate::node::Node;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

/// Where the last figure is written until it is known that it is, and how often it is looked at after that.
const SOON: Duration = Duration::from_secs(2);
const LOOK: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Choice {
    /// A version that did not ask put it in the cluster: nobody knows whether its figure was chosen.
    Before,
    Automatic,
    Chosen,
}

/// Without a figure, it is automatic.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Kept {
    chosen_mib: Option<u64>,
}

/// All the memory of this computer.
pub fn total_mib() -> u64 {
    let mut sys = sysinfo::System::new();
    sys.refresh_memory();
    sys.total_memory() >> 20
}

pub fn write(dir: &Path, chosen_mib: Option<u64>) -> Result<()> {
    ensure!(chosen_mib != Some(0), "the memory has to be more than 0 MiB");
    write_private(&dir.join("memory.json"), &serde_json::to_vec(&Kept { chosen_mib })?)
}

/// Of a node that is already in a cluster.
pub fn change(dir: &Path, chosen_mib: Option<u64>) -> Result<()> {
    ensure!(node_exists(dir), "this node does not belong to a cluster: run `init` or `join` first");
    write(dir, chosen_mib)
}

/// What was chosen, and the figure if it is not the one of its registration.
pub fn read(dir: &Path) -> Result<(Choice, Option<u64>)> {
    let text = match std::fs::read(dir.join("memory.json")) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((Choice::Before, None)),
        Err(e) => return Err(e).context("cannot read memory.json"),
    };
    let kept: Kept = serde_json::from_slice(&text).context("memory.json is damaged: set the memory of this node again")?;
    Ok(match kept.chosen_mib {
        Some(n) => (Choice::Chosen, Some(n)),
        None => (Choice::Automatic, Some(total_mib())),
    })
}

fn key(node: u64) -> String {
    format!("memory-{node}")
}

/// Puts in each node the last figure that it wrote.
pub fn latest<'a>(records: &BTreeMap<String, Record>, nodes: impl Iterator<Item = &'a mut NodeInfo>) {
    for n in nodes {
        if let Some(mib) = records.get(&key(n.id)).and_then(|r| r.value.parse().ok()) {
            n.data.capacity.memory_mib = mib;
        }
    }
}

/// Keeps the record of this node up to date. Never ends.
pub async fn tell(node: &Node, dir: &Path) {
    let mut said = None;
    loop {
        let now = read(dir);
        if let Err(e) = &now
            && said.as_ref() != Some(&e.to_string())
        {
            eprintln!("WARNING: {e:#}");
            said = Some(e.to_string());
        }
        let done = match now {
            Ok((_, Some(mib))) => {
                said = None;
                let shared = node.shared();
                let (key, old) = (key(shared.status.id), shared.records.get(&key(shared.status.id)).cloned());
                let text = mib.to_string();
                // Only this node writes it, so an old request that arrives late does no harm: it is looked at again.
                old.as_ref().is_some_and(|r| r.value == text) || node.put_record(&key, Some(text), old.map_or(0, |r| r.version)).await.is_ok()
            }
            _ => true,
        };
        tokio::time::sleep(if done { LOOK } else { SOON }).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_chosen_is_told_from_what_was_not() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(read(d.path()).unwrap(), (Choice::Before, None));
        assert!(change(d.path(), None).is_err(), "it is in no cluster");
        write(d.path(), None).unwrap();
        assert_eq!(read(d.path()).unwrap(), (Choice::Automatic, Some(total_mib())));
        assert!(total_mib() > 0);
        write(d.path(), Some(1024)).unwrap();
        assert_eq!(read(d.path()).unwrap(), (Choice::Chosen, Some(1024)));
        assert!(write(d.path(), Some(0)).is_err());
        std::fs::write(d.path().join("memory.json"), "{").unwrap();
        assert!(read(d.path()).is_err());
    }
}
