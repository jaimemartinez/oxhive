//! What the nodes tell each other, in records of the cluster.

use crate::judge::Proposal;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const SETTINGS: &str = "bal-settings";
/// What is being moved without anybody having asked for it, and what was.
pub const WORK: &str = "bal-work";
pub const HOUR: u64 = 3600;
pub const DAY: u64 = 86400;
/// The cluster keeps records of up to 64 KiB.
pub const MAX_RECORD: usize = 60 << 10;

/// When a machine arrived at its node, in seconds since 1970: 0 if it has been there from its first day.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(from = "Kept")]
pub struct Arrival {
    pub at: u64,
    /// It is not known: then it is when that was noticed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub doubt: bool,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Kept {
    /// The first versions, that wrote 0 also when they did not know.
    Before(u64),
    Now { at: u64, #[serde(default)] doubt: bool },
}

impl From<Kept> for Arrival {
    fn from(k: Kept) -> Self {
        match k {
            Kept::Before(at) => Self { at, doubt: at == 0 },
            Kept::Now { at, doubt } => Self { at, doubt },
        }
    }
}

pub type Seen = BTreeMap<String, Arrival>;

pub fn report_key(node: u64) -> String {
    format!("bal-node-{node}")
}

/// Average of the last hour, and of its last ten minutes.
pub type Pair = [f64; 2];

/// What a node says of itself every few minutes.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Report {
    /// By its own clock, which nobody compares with another: it only makes each report different.
    pub at: u64,
    pub cores: f64,
    pub memory_mib: f64,
    /// Cores and MiB in use, by the machines and by everything else. None until it has measured long enough.
    pub used: Option<Used>,
    /// By identity.
    pub machines: BTreeMap<String, Machine>,
    /// Who it is for the servers of NFS, if it has used one. Two nodes with the same take the locks away from each other.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nfs: Option<String>,
    /// Milliseconds that its drive took for a write of the cluster: the most since the last report. None if not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk_ms: Option<u64>,
    /// How long the last machines that left were stopped, from old to new.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pauses: Vec<Pause>,
    /// Machines that did not fit here, the ones that use the least.
    #[serde(default)]
    pub left_out: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pause {
    /// None if it left while this service was off.
    pub machine: Option<String>,
    /// Name of the node where it went.
    pub to: String,
    pub ms: u64,
    /// Seconds since 1970.
    pub at: u64,
    /// Seconds that the whole move took.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub took: Option<u64>,
    /// What it had to copy then, of memory and disks. None if it is not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mib: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Used {
    pub cpu: Pair,
    pub memory: Pair,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Machine {
    pub id: u32,
    pub name: String,
    pub cpu: u64,
    pub memory_mib: u64,
    pub running: bool,
    /// Between two nodes at the moment, or waiting for somebody to say where it stays.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub moving: bool,
    /// Cores and MiB. None if it has been measured here for less than three quarters of an hour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used: Option<Used>,
    /// Seconds that it still rests, because it has just arrived.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub rests: u64,
    /// It rests only because nobody knows when it arrived: somebody may still move it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub doubt: bool,
    /// What the VM managers answered about moving it, by node.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub checks: BTreeMap<u64, Check>,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Check {
    /// Why it cannot be moved there. Empty if it can.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub no: String,
    /// MiB of disks that would have to be copied; 0 if both nodes see them.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub disks_mib: u64,
    /// Some of its disks would stay in a drive of NFS that both nodes use.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub nfs: bool,
    /// Who would lose it there, or that it is not known. Then it does not move without somebody asking.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub people: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    /// Percent of its processor from which a node is overloaded.
    pub limit: u32,
    /// Advice that somebody put away, until when.
    pub dismissed: BTreeMap<String, u64>,
    /// What is advised is also done.
    pub itself: bool,
    /// Only between these minutes of the day, in UTC. Any time without them.
    pub from: Option<u32>,
    pub to: Option<u32>,
    /// Also the machines that high availability protects.
    pub protected: bool,
    /// A machine that its last move stopped for longer than these milliseconds is only moved for a rule that must be met.
    pub pause: u64,
    /// When that was chosen, in seconds since 1970.
    pub since: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Self { limit: 80, dismissed: BTreeMap::new(), itself: false, from: None, to: None, protected: false, pause: 1000, since: 0 }
    }
}

impl Settings {
    pub fn valid(&self) -> Result<(), String> {
        if !(50..=95).contains(&self.limit) {
            return Err("The limit has to be between 50 and 95 percent".into());
        }
        if self.dismissed.len() > 500 {
            return Err("Too much advice has been put away".into());
        }
        if !(100..=60_000).contains(&self.pause) {
            return Err("The longest pause has to be between 0.1 and 60 seconds".into());
        }
        match (self.from, self.to) {
            (None, None) => Ok(()),
            (Some(a), Some(b)) if a < 1440 && b < 1440 && a != b => Ok(()),
            _ => Err("The hours need a start and an end that are not the same".into()),
        }
    }

    /// Seconds until the time chosen ends. None if it is not now.
    pub fn left(&self, wall: u64) -> Option<u64> {
        let (Some(a), Some(b)) = (self.from, self.to) else { return Some(u64::MAX) };
        let (a, b, now) = (u64::from(a) * 60, u64::from(b) * 60, wall % DAY);
        let (long, gone) = ((b + DAY - a) % DAY, (now + DAY - a) % DAY);
        (gone < long).then(|| long - gone)
    }
}

/// One move at a time in the whole cluster: whoever writes this from the version that it read is the only one.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Work {
    pub order: Option<Order>,
    /// Of all the orders there have been.
    pub count: u64,
    /// The last ones, from oldest to newest.
    pub log: Vec<Entry>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Order {
    pub n: u64,
    pub proposal: Proposal,
    /// Which of its steps is next, and since when it is being done, by the clock of the node that does it.
    pub at: usize,
    pub began: Option<u64>,
    pub made: Vec<Made>,
}

/// How a move went: the milliseconds that it was stopped, if they are known, and the seconds in all, until it was
/// protected again if it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Went {
    pub stopped: Option<u64>,
    pub took: u64,
}

/// A step that was done, with what was promised.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Made {
    pub id: u32,
    pub name: String,
    pub from: u64,
    pub to: u64,
    /// The most that was expected, and the least if it was known.
    pub promised: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub least: Option<u64>,
    pub took: u64,
    /// Its disks were copied too.
    pub copied: bool,
    /// Milliseconds that it was stopped, if it is known.
    pub stopped: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub n: u64,
    pub title: String,
    pub wrong: String,
    pub gains: String,
    pub made: Vec<Made>,
    pub ended: u64,
    /// Why it did not end well, and the machine that was not moved.
    pub failed: Option<String>,
    pub stopped_at: Option<String>,
}

impl Work {
    /// The step that is being done went well. Without knowing how long it took, it is since it was written.
    pub fn step(mut self, wall: u64, went: Option<Went>) -> Self {
        let Some(o) = &mut self.order else { return self };
        if let Some(s) = o.proposal.steps.get(o.at) {
            let (stopped, took) = went.map_or_else(|| (None, o.began.map_or(0, |b| wall.saturating_sub(b))), |w| (w.stopped, w.took));
            o.made.push(Made { id: s.id, name: s.name.clone(), from: s.from, to: s.to, promised: s.seconds, least: s.least, took, copied: s.copy_mib > 0, stopped });
        }
        (o.at, o.began) = (o.at + 1, None);
        if o.at < o.proposal.steps.len() { self } else { self.end(wall, None) }
    }

    pub fn end(mut self, wall: u64, failed: Option<String>) -> Self {
        let Some(o) = self.order.take() else { return self };
        let failed: Option<String> = failed.map(|f| f.chars().take(300).collect());
        let stopped_at = failed.as_ref().and_then(|_| o.proposal.steps.get(o.at)).map(|s| s.identity.clone());
        self.log.push(Entry { n: o.n, title: o.proposal.title, wrong: o.proposal.wrong, gains: o.proposal.gains, made: o.made, ended: wall, failed, stopped_at });
        while self.log.len() > crate::mind::LOG || serde_json::to_string(&self.log).map_or(0, |t| t.len()) > MAX_RECORD / 2 {
            self.log.remove(0);
        }
        self
    }
}

/// Oldest to newest, one value each `step` seconds: the averages, if at least three quarters of the hour were measured.
pub fn pair(step: u64, values: &[Option<f32>]) -> Option<Pair> {
    let hour = (HOUR / step.max(1)) as usize;
    let last = &values[values.len().saturating_sub(hour)..];
    let mean = |v: &[Option<f32>], least: usize| {
        let known: Vec<f64> = v.iter().flatten().map(|x| f64::from(*x)).filter(|x| x.is_finite()).collect();
        (known.len() >= least.max(1)).then(|| known.iter().sum::<f64>() / known.len() as f64)
    };
    let ten = hour / 6;
    Some([mean(last, hour * 3 / 4)?, mean(&last[last.len().saturating_sub(ten)..], ten / 2)?])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hours_may_go_past_midnight() {
        let s = |from, to| Settings { from, to, ..Default::default() };
        let night = s(Some(23 * 60), Some(60));
        assert_eq!([22, 23, 24, 25].map(|h| night.left(h * HOUR + 1800)), [None, Some(5400), Some(1800), None]);
        assert_eq!(s(Some(60), Some(120)).left(DAY + HOUR), Some(HOUR));
        assert_eq!(s(None, None).left(7), Some(u64::MAX));
        assert!(s(Some(1), None).valid().is_err() && s(Some(5), Some(5)).valid().is_err() && s(Some(0), Some(1440)).valid().is_err() && night.valid().is_ok());
    }

    #[test]
    fn little_measured_is_nothing_known() {
        let mut v = vec![Some(10.0); 300];
        v.extend([Some(70.0); 60]);
        assert_eq!(pair(10, &v), Some([20.0, 70.0]));
        assert_eq!(pair(10, &[Some(50.0); 200]), None);
        // Holes at the end: it is not known how it is now.
        v[330..].fill(None);
        assert_eq!(pair(10, &v), Some([330.0f64.recip() * (3000.0 + 2100.0), 70.0]));
        v[320..].fill(None);
        assert_eq!(pair(10, &v), None);
        assert_eq!(pair(0, &[]), None);
    }
}
