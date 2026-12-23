//! Reasons, changes and steps: data for programs plus a sentence for people.
use crate::model::{Cluster, Node, Tolerate, Usage};
use serde::Serialize;
use std::collections::BTreeMap;
use std::fmt::{Display, Formatter, Result};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Explained<T> {
    #[serde(flatten)]
    pub what: T,
    pub text: String,
}

impl<T: Display> From<T> for Explained<T> {
    fn from(what: T) -> Self {
        Explained { text: what.to_string(), what }
    }
}

/// Why a node is unsuitable, or why there is no solution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Reason {
    Offline,
    Maintenance,
    Cpu { missing: u64 },
    Memory { missing_mib: u64 },
    NoClass { class: String },
    Storage { class: String, missing_gib: u64 },
    DomainInUse { domain: String },
    Apart { vm: u32, other: u32 },
    Together { vm: u32, other: u32, node: String },
    Contradiction { vm: u32, other: u32 },
    /// After losing `down`, `vm` no longer fits. If 0 resources are missing, the constraints prevent it.
    Reserve { down: Vec<String>, vm: u32, missing_cpu: u64, missing_mib: u64, already_broken: bool },
    TooFewReplicas { vm: u32, replicas: u32, needed: u32 },
    TooFewDomains { vm: u32, found: usize, needed: usize },
    DataUnavailable { vm: u32, alive: usize, total: usize },
    DataAtRisk { vm: u32 },
    NotMovable { vm: u32 },
    NoTarget { vms: Vec<u32>, missing_cpu: u64, missing_mib: u64 },
    NoReplicaTarget { vm: u32 },
    NoNodeFits,
}

impl Display for Reason {
    fn fmt(&self, f: &mut Formatter) -> Result {
        match self {
            Reason::Offline => write!(f, "it is offline"),
            Reason::Maintenance => write!(f, "it is in maintenance"),
            Reason::Cpu { missing } => write!(f, "{missing} vCPU short"),
            Reason::Memory { missing_mib } => write!(f, "{missing_mib} MiB of memory short"),
            Reason::NoClass { class } => write!(f, "it has no '{class}' storage"),
            Reason::Storage { class, missing_gib } => write!(f, "{missing_gib} GiB of '{class}' storage short"),
            Reason::DomainInUse { domain } => write!(f, "domain '{domain}' already has a replica"),
            Reason::Apart { vm, other } => write!(f, "VM {vm} must be kept apart from VM {other}, which is here"),
            Reason::Together { vm, other, node } => write!(f, "VM {vm} must be together with VM {other}, which is on '{node}'"),
            Reason::Contradiction { vm, other } => {
                write!(f, "VMs {vm} and {other} must be both together and apart")
            }
            Reason::Reserve { down, vm, missing_cpu, missing_mib, already_broken } => {
                if *already_broken {
                    write!(f, "the reserve was already broken before this change: ")?;
                }
                write!(f, "if {} fails, VM {vm} would have nowhere to start", down.join(" + "))?;
                gap(f, *missing_cpu, *missing_mib)
            }
            Reason::TooFewReplicas { vm, replicas, needed } => {
                write!(f, "VM {vm} asks for {replicas} replica(s), but its failure tolerance requires {needed} to keep a majority")
            }
            Reason::TooFewDomains { vm, found, needed } => {
                write!(f, "VM {vm} needs {needed} more domain(s) with room for its replicas and there are only {found}")
            }
            Reason::DataUnavailable { vm, alive, total } => {
                write!(f, "VM {vm} has no majority of reachable replicas ({alive} of {total})")
            }
            Reason::DataAtRisk { vm } => {
                write!(f, "the replicas of VM {vm} would not survive the failures it must tolerate")
            }
            Reason::NotMovable { vm } => write!(f, "VM {vm} cannot be moved"),
            Reason::NoTarget { vms, missing_cpu, missing_mib } => {
                write!(f, "there is no room for {}", list(vms))?;
                gap(f, *missing_cpu, *missing_mib)
            }
            Reason::NoReplicaTarget { vm } => {
                write!(f, "there is no other node, in a free domain and with space, for the replica of VM {vm}")
            }
            Reason::NoNodeFits => write!(f, "no node meets all the conditions"),
        }
    }
}

fn gap(f: &mut Formatter, cpu: u64, mib: u64) -> Result {
    match (cpu, mib) {
        (0, 0) => write!(f, " (prevented by the combination of gaps, separations and affinities)"),
        (c, 0) => write!(f, " (the best node is {c} vCPU short)"),
        (0, m) => write!(f, " (the best node is {m} MiB short)"),
        (c, m) => write!(f, " (the best node is {c} vCPU and {m} MiB short)"),
    }
}

pub(crate) fn list(vms: &[u32]) -> String {
    let ids: Vec<_> = vms.iter().map(u32::to_string).collect();
    format!("{} {}", if ids.len() == 1 { "VM" } else { "VMs" }, ids.join(", "))
}

/// A change that, as verified by the engine itself, would make placement possible.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Change {
    EndMaintenance { node: String },
    BringOnline { node: String },
    PreferApart { vm: u32, other: u32 },
    GrowNode { node: String, cpu: u64, memory_mib: u64, storage_gib: BTreeMap<String, u64> },
    SetIntent { vm: u32, replicas: u32, tolerate: Tolerate },
    SetClass { vm: u32, class: String },
    AddNodes { count: u32, cpu: u64, memory_mib: u64, storage_gib: BTreeMap<String, u64> },
}

impl Display for Change {
    fn fmt(&self, f: &mut Formatter) -> Result {
        let disks = |f: &mut Formatter, s: &BTreeMap<String, u64>| {
            s.iter().filter(|(_, g)| **g > 0).try_for_each(|(c, g)| write!(f, ", {g} GiB of '{c}'"))
        };
        match self {
            Change::EndMaintenance { node } => write!(f, "take '{node}' out of maintenance"),
            Change::BringOnline { node } => write!(f, "bring node '{node}' back online"),
            Change::PreferApart { vm, other } => {
                write!(f, "make the separation between VMs {vm} and {other} preferred instead of required")
            }
            Change::GrowNode { node, cpu, memory_mib, storage_gib } => {
                write!(f, "grow '{node}' by {cpu} vCPU, {memory_mib} MiB")?;
                disks(f, storage_gib)
            }
            Change::SetIntent { vm, replicas, tolerate } => {
                write!(f, "have VM {vm} ask for {replicas} replica(s) and tolerate {} failure(s)", tolerate.failures)
            }
            Change::SetClass { vm, class } => write!(f, "use class '{class}' for VM {vm}"),
            Change::AddNodes { count, cpu, memory_mib, storage_gib } => {
                write!(f, "add {count} node(s) in new domains with {cpu} vCPU, {memory_mib} MiB")?;
                disks(f, storage_gib)?;
                write!(f, " each")
            }
        }
    }
}

impl Change {
    pub fn apply(&self, c: &mut Cluster) {
        let grow = |s: &mut BTreeMap<String, u64>, by: &BTreeMap<String, u64>| {
            by.iter().for_each(|(k, g)| *s.entry(k.clone()).or_default() += g)
        };
        match self {
            Change::EndMaintenance { node } => each_node(c, node, |n| n.maintenance = false),
            Change::BringOnline { node } => each_node(c, node, |n| n.online = true),
            Change::GrowNode { node, cpu, memory_mib, storage_gib } => each_node(c, node, |n| {
                n.cpu += cpu;
                n.memory_mib += memory_mib;
                grow(&mut n.storage_gib, storage_gib);
            }),
            Change::PreferApart { vm, other } => {
                for (a, b) in [(vm, other), (other, vm)] {
                    for v in c.vms.iter_mut().filter(|v| v.id == *a) {
                        v.intent.apart.iter_mut().filter(|p| p.vm == *b).for_each(|p| p.required = false);
                    }
                }
            }
            Change::SetIntent { vm, replicas, tolerate } => {
                for v in c.vms.iter_mut().filter(|v| v.id == *vm) {
                    v.intent.replicas = *replicas;
                    v.intent.tolerate = *tolerate;
                }
            }
            Change::SetClass { vm, class } => {
                c.vms.iter_mut().filter(|v| v.id == *vm).for_each(|v| v.intent.class = Some(class.clone()))
            }
            Change::AddNodes { count, cpu, memory_mib, storage_gib } => {
                let mut i = 0;
                for _ in 0..*count {
                    let id = loop {
                        i += 1;
                        let id = format!("new-{i}");
                        if !c.nodes.iter().any(|n| n.id == id || n.domain.as_ref() == Some(&id)) {
                            break id;
                        }
                    };
                    c.nodes.push(Node {
                        id,
                        domain: None,
                        cpu: *cpu,
                        memory_mib: *memory_mib,
                        storage_gib: storage_gib.clone(),
                        reserved: Usage::default(),
                        online: true,
                        maintenance: false,
                    });
                }
            }
        }
    }
}

fn each_node(c: &mut Cluster, id: &str, f: impl FnMut(&mut Node)) {
    c.nodes.iter_mut().filter(|n| n.id == id).for_each(f)
}

/// One step of a plan. It completes before the next one starts, and the source is only
/// released once the target is ready.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Step {
    /// Copy the data to `to`, then remove the replica from `from`.
    MoveReplica { vm: u32, from: String, to: String },
    /// Move at once VMs that must stay together.
    MoveVms { vms: Vec<u32>, from: String, to: String },
}

impl Display for Step {
    fn fmt(&self, f: &mut Formatter) -> Result {
        match self {
            Step::MoveReplica { vm, from, to } => write!(f, "move the replica of VM {vm} from '{from}' to '{to}'"),
            Step::MoveVms { vms, from, to } => write!(f, "move {} from '{from}' to '{to}'", list(vms)),
        }
    }
}

impl Step {
    pub fn apply(&self, c: &mut Cluster) {
        match self {
            Step::MoveReplica { vm, from, to } => {
                for v in c.vms.iter_mut().filter(|v| v.id == *vm) {
                    v.replicas_on.iter_mut().filter(|r| *r == from).for_each(|r| r.clone_from(to));
                }
            }
            Step::MoveVms { vms, to, .. } => {
                c.vms.iter_mut().filter(|v| vms.contains(&v.id)).for_each(|v| v.node = Some(to.clone()))
            }
        }
    }
}
