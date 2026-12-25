//! What is asked and answered: one line of JSON each way, and one question per connection. After `put`
//! go the bytes of the package.

use serde::{Deserialize, Serialize};

pub const SOCKET: &str = "/run/oxhive-update/vm.sock";
pub const MAX_QUESTION: u64 = 4 << 10;
pub const MAX_ANSWER: u64 = 1 << 20;
pub const MAX_PACKAGE: u64 = 512 << 20;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
pub enum Ask {
    Status {},
    /// A package of `size` bytes and what `minisign` wrote for it.
    Put { size: u64, signature: String },
    /// Forgets the one that was put.
    Drop {},
    /// Installs the one that was put, if it is still `version`.
    Start { version: String, no_return: bool },
    /// To the version before, which is kept.
    Back { version: String },
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Release {
    pub version: String,
    /// The format of the data that it writes. One with another number cannot read them.
    pub data: u32,
    /// What it understands in the configuration of a machine; empty if it does not say.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub machines: Vec<String>,
    /// The newest format of the replicated disks that it reads; 0, as 1, if it does not say.
    #[serde(default, skip_serializing_if = "is_none")]
    pub store: u32,
}

fn is_none(n: &u32) -> bool {
    *n == 0
}

/// Which package it is. What an earlier updater wrote down does not have the rest, and it is the same one.
impl PartialEq for Release {
    fn eq(&self, other: &Self) -> bool {
        (&self.version, self.data) == (&other.version, other.data)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    /// Nothing was ever done here.
    #[default]
    Idle,
    /// Its files are being changed.
    Installing,
    /// The modules are changing to it, one by one.
    Restarting,
    /// The files of the version before are being put back.
    Undoing,
    /// The modules are changing back.
    Returning,
    Done,
    /// It did not go well, and the version before is running again.
    Returned,
    /// It did not go well, and it needs a person.
    Stuck,
}

impl Phase {
    pub fn under_way(self) -> bool {
        matches!(self, Self::Installing | Self::Restarting | Self::Undoing | Self::Returning)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StepState {
    Waiting,
    Running,
    Ok,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Step {
    pub name: String,
    pub state: StepState,
    /// Unix seconds of its last change.
    pub at: u64,
}

/// What is being done, or was done last. Each change is on the disk before the next step.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Job {
    pub phase: Phase,
    pub from: Option<Release>,
    pub to: Option<Release>,
    pub steps: Vec<Step>,
    pub started: u64,
    pub ended: Option<u64>,
    /// Why it went back or stopped.
    pub why: Option<String>,
    /// Worth knowing, such as a machine that ended meanwhile.
    pub notes: Vec<String>,
    /// Services that already did not work before: they are not asked to work after.
    pub broken: Vec<String>,
    /// The processes of the machines that were running, to see that they still are.
    pub machines: Vec<Machine>,
}

impl Job {
    /// The version before can read what this one wrote.
    pub fn can_return(&self) -> bool {
        matches!((&self.from, &self.to), (Some(a), Some(b)) if a.data == b.data)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Machine {
    pub pid: u32,
    /// Of its process, so that another one with its number is not taken for it.
    pub since: u64,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Status {
    pub installed: Option<Release>,
    /// The package that was put and can be installed.
    pub ready: Option<Release>,
    /// The version before, if it is kept and can read the data.
    pub previous: Option<Release>,
    /// Why it cannot go back to the version before, if that is only because of this node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_return: Option<String>,
    /// How many keys are trusted. With none, nothing can be installed from the page.
    pub keys: usize,
    pub job: Job,
}

/// `absent`: this module is not there or does not answer. `refused`: it cannot be, and why.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "why", content = "message", rename_all = "lowercase")]
pub enum Fault {
    Absent(String),
    Refused(String),
    Failed(String),
}

impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (Self::Absent(m) | Self::Refused(m) | Self::Failed(m)) = self;
        f.write_str(m)
    }
}

impl std::error::Error for Fault {}

pub type Result<T> = std::result::Result<T, Fault>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_an_earlier_updater_wrote_down_is_the_same_package() {
        let old: Release = serde_json::from_str(r#"{"version":"1.2.0","data":1}"#).unwrap();
        let new = Release { machines: vec!["name".into()], ..old.clone() };
        assert!(old == new && old != Release { data: 2, ..old.clone() } && old.machines.is_empty());
    }
}
