//! Engine input. Units: vCPUs, MiB of memory and GiB of disk.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const MAX_NODES: usize = 1000;
pub const MAX_VMS: usize = 20_000;
/// Upper bound for every amount; with it no internal arithmetic overflows.
pub const MAX_AMOUNT: u64 = 1 << 36;
pub const MAX_FAILURES: u32 = 3;
/// Upper bound on failure combinations checked per decision.
pub const MAX_SCENARIOS: u64 = 200_000;

/// The input cannot be interpreted (not to be confused with "there is no room").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputError(pub String);

impl std::fmt::Display for InputError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for InputError {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cluster {
    pub nodes: Vec<Node>,
    #[serde(default)]
    pub vms: Vec<Vm>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Node {
    pub id: String,
    /// What fails together (rack, room, power line). Without it, each node is its own domain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
    /// Assignable vCPUs: to overcommit, declare more than the physical ones.
    pub cpu: u64,
    pub memory_mib: u64,
    /// GiB per performance class.
    #[serde(default)]
    pub storage_gib: BTreeMap<String, u64>,
    /// Usage unrelated to the listed VMs (host, other services). The engine adds up the VMs' own.
    #[serde(default)]
    pub reserved: Usage,
    #[serde(default = "yes")]
    pub online: bool,
    #[serde(default)]
    pub maintenance: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Usage {
    pub cpu: u64,
    pub memory_mib: u64,
    pub storage_gib: BTreeMap<String, u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Vm {
    pub id: u32,
    pub cpu: u64,
    pub memory_mib: u64,
    #[serde(default)]
    pub disk_gib: u64,
    /// Higher numbers are placed first.
    #[serde(default)]
    pub priority: u32,
    /// Where it runs; empty if yet to be placed.
    #[serde(default)]
    pub node: Option<String>,
    /// Where its data replicas already are.
    #[serde(default)]
    pub replicas_on: Vec<String>,
    #[serde(default)]
    pub intent: Intent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Intent {
    pub tolerate: Tolerate,
    /// Data replicas, always in distinct domains. Tolerating f failures requires 2f+1.
    pub replicas: u32,
    pub class: Option<String>,
    pub together: Vec<Peer>,
    pub apart: Vec<Peer>,
    /// Allows moving it while running (maintenance and rebalancing). Does not affect restarting
    /// it on another node after a failure, nor moving its data replicas.
    pub movable: bool,
}

impl Default for Intent {
    fn default() -> Self {
        Intent { tolerate: Tolerate::default(), replicas: 1, class: None, together: vec![], apart: vec![], movable: true }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Tolerate {
    pub level: Level,
    pub failures: u32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    #[default]
    Node,
    Domain,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Peer {
    pub vm: u32,
    /// Required (the default) or merely preferred.
    #[serde(default = "yes")]
    pub required: bool,
}

fn yes() -> bool {
    true
}

/// Replicas needed to keep a majority after `f` failures.
pub fn replicas_for(f: u32) -> u32 {
    2 * f + 1
}
