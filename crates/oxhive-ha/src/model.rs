//! What the nodes share through the cluster, and the settings.

use crate::clock::Ms;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Names of leases and records in the cluster.
pub fn machine_key(id: u32) -> String {
    format!("ha-vm-{id}")
}
pub fn node_key(id: u64) -> String {
    format!("ha-node-{id}")
}
pub fn maintenance_key(id: u64) -> String {
    format!("ha-maint-{id}")
}
/// Lease of the node that decides where machines go.
pub const COORDINATOR: &str = "ha-coordinator";

/// The lease with which a node says that it reads nothing new. A record would need to be read first, and would stay.
pub fn deaf_key(id: u64) -> String {
    format!("ha-deaf-{id}")
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Wanted {
    #[default]
    Running,
    Stopped,
}

/// A protected machine. Every change is made from the version that was read, so two nodes never
/// overwrite each other.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Machine {
    /// Two nodes may each have a machine 100: this tells whether it is the same one.
    pub identity: String,
    pub name: String,
    pub cpu: u64,
    pub memory_mib: u64,
    /// Lower numbers start first.
    pub order: u32,
    pub wanted: Wanted,
    /// The only node that may start it, once it holds the lease.
    pub target: Option<u64>,
    /// Every copy that may be running has a deadline. Without this nobody else may start it.
    pub armed: bool,
    /// Epochs up to this one can no longer be used.
    pub floor: u64,
    /// Being moved to this node by the VM manager, which guarantees a single copy meanwhile.
    pub moving: Option<u64>,
    /// Epoch with which it is being started, written before doing it.
    pub claim: Option<u64>,
    /// Epoch with which it was seen running.
    pub running: Option<u64>,
    /// Starts since it last ran without trouble for a while.
    pub attempts: u32,
    /// The last start went well: it is not counted if its node dies later.
    #[serde(default)]
    pub proven: bool,
    /// Too many attempts: a person has to look at it.
    pub gave_up: bool,
    /// Nodes where it has just failed.
    pub avoid: Vec<u64>,
    /// Protection is being removed.
    pub leaving: bool,
    /// Why it is where it is, or what went wrong last.
    pub note: String,
    /// Until another node begins to start it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left: Option<Left>,
    /// The last start was refused because another one has its disks open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locked: Option<Locked>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Locked {
    /// The server may still keep the lock of a node that failed.
    Waiting,
    /// For too long to be that.
    Long,
}

/// The node where it was. It goes on there if it still runs and there is no longer a reason to switch it off.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Left {
    pub node: u64,
    /// It was sent there on purpose. Without it, `node` did not answer.
    pub to: Option<u64>,
}

impl Machine {
    /// It is off through no fault of its own. One that takes its node down as it starts is never
    /// proven, so it does not go on to take down the rest.
    pub fn excuse(&mut self) {
        if std::mem::take(&mut self.proven) {
            self.attempts = self.attempts.saturating_sub(1);
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    pub yes: bool,
    #[serde(default)]
    pub why: String,
}

impl Answer {
    pub fn yes() -> Self {
        Self { yes: true, why: String::new() }
    }
    pub fn no(why: impl Into<String>) -> Self {
        Self { yes: false, why: why.into() }
    }
}

/// A machine as its node lists it, protected or not.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listed {
    pub id: u32,
    pub identity: String,
    pub name: String,
    pub cpu: u64,
    pub memory_mib: u64,
    /// What it was guaranteed: 100 is one processor. Versions from before this do not say it.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub cpu_guaranteed: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub memory_guaranteed: u64,
    /// In MiB, what its QEMU takes for the maps of its disks.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub disks_memory: u64,
    pub running: bool,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// What each node tells the others about itself.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    pub machines: Vec<Listed>,
    /// Whether each protected machine that is not running here could start here.
    pub can_start: BTreeMap<u32, Answer>,
    /// What its module knows: see `KNOWS`. The first versions did not say it.
    #[serde(default)]
    pub knows: u32,
    /// Who it is for the server of each drive of NFS, by the mark of its location. Two nodes that are the same
    /// one for it take away the locks of each other.
    #[serde(default)]
    pub drives: BTreeMap<String, String>,
}

/// 1: a node that is being emptied receives nothing, although the cluster does not say that it is in
/// maintenance until it is empty.
pub const KNOWS: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    /// Moving its machines away.
    Draining,
    /// Nothing runs on it: it can be switched off.
    Ready,
    /// Being cancelled or finished.
    Ending,
}

/// Progress of the maintenance of a node. From when it begins until it ends, nothing arrives or starts there. The
/// flag of the cluster, with which it gets no lease either, comes when it is empty.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Maintenance {
    pub phase: Phase,
    /// The person accepted the risks that the plan listed.
    pub accept_risk: bool,
    /// Machines that the person accepted to shut down here and start elsewhere. The others only leave
    /// without stopping.
    #[serde(default)]
    pub restart: BTreeSet<u32>,
    /// One that cannot leave like that now: it waits for this to change, or for the person.
    #[serde(default)]
    pub waits: Option<u32>,
    pub note: String,
}

#[derive(Clone, Debug)]
pub struct Settings {
    pub lease: Ms,
    pub renew_every: Ms,
    /// Time reserved to end a machine before its lease does.
    pub kill_budget: Ms,
    pub poll: Ms,
    /// How often the VM manager is asked whether it could start each machine.
    pub ask_every: Ms,
    /// Time a node must have been present to receive machines. Doubles each time it disappears.
    pub node_stable: Ms,
    /// How long a guest has to shut down by itself.
    pub shutdown: Ms,
    /// Wait after the first failed attempt. Doubles each time.
    pub backoff: Ms,
    pub max_attempts: u32,
    /// Running for this long, previous failures are forgotten.
    pub settled: Ms,
    /// Machines being started at once on each node.
    pub starts: usize,
    /// How long a machine waits for those with a lower order.
    pub order_patience: Ms,
    /// vCPUs offered for each one of the node.
    pub cpu_overcommit: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            lease: 20_000,
            renew_every: 5_000,
            kill_budget: 3_000,
            poll: 1_000,
            ask_every: 30_000,
            node_stable: 60_000,
            shutdown: 90_000,
            backoff: 10_000,
            max_attempts: 5,
            settled: 300_000,
            starts: 2,
            order_patience: 60_000,
            cpu_overcommit: 4,
        }
    }
}

impl Settings {
    pub fn validate(&self) -> Result<(), &'static str> {
        if !(10_000..=600_000).contains(&self.lease) {
            Err("the lease must last between 10 s and 10 min")
        } else if self.kill_budget < 1_000 || self.kill_budget > self.lease / 3 {
            Err("the time to end a machine must be between 1 s and a third of the lease")
        } else if self.renew_every < 500 || self.renew_every > (self.lease - self.kill_budget) / 3 {
            Err("renewals must fit at least three times in the lease")
        } else {
            Ok(())
        }
    }
}
