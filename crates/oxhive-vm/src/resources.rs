//! What a machine gets when others want the same: by what it is for, or with numbers. The design is in
//! docs/RESOURCES.md. Here there is nothing about the system; how it is applied is in `manager/limits.rs`.

use crate::error::{Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// What a machine is for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Importance {
    /// Goes before the others, and is the last to be stopped if the node runs out of memory.
    Critical,
    #[default]
    Normal,
    /// Takes what the others leave, and is the first to be stopped if the node runs out of memory.
    Background,
}

impl Importance {
    /// In percent of what a normal machine gets for each core.
    pub fn share(self) -> u32 {
        match self {
            Self::Critical => 400,
            Self::Normal => 100,
            Self::Background => 25,
        }
    }

    /// Added to what the kernel looks at to choose what it ends when the memory runs out: thousandths of
    /// the memory of the node. Only upwards, which needs no privilege.
    pub fn first_to_go(self) -> i32 {
        match self {
            Self::Critical => 0,
            Self::Normal => 400,
            Self::Background => 1000,
        }
    }
}

/// What a machine gets of its node when others want the same. It changes at any time, also while it runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Resources {
    pub importance: Importance,
    /// Its share of the processor for each core, in percent of what a normal machine gets. Null for the
    /// one of its importance.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu_share: Option<u32>,
    /// The most processor that it may use even if there is more free: 100 is one core of the node. Null
    /// without limit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu_limit: Option<u32>,
}

/// With less, a machine would be stopped for longer than its clock and its disks stand.
const LEAST_CPU: u32 = 10;

impl Resources {
    pub fn is_plain(&self) -> bool {
        *self == Self::default()
    }

    pub fn share(&self) -> u32 {
        self.cpu_share.unwrap_or(self.importance.share())
    }

    pub fn validate(&self) -> Result<()> {
        if self.cpu_share.is_some_and(|s| !(1..=10_000).contains(&s)) {
            return Err(Error::bad("The share of the processor goes from 1 to 10000, and 100 is a normal machine"));
        }
        if self.cpu_limit.is_some_and(|l| !(LEAST_CPU..=12_800).contains(&l)) {
            return Err(Error::bad("The limit of processor goes from 10 to 12800, and 100 is one core"));
        }
        Ok(())
    }
}

/// The weight of each machine, for the kernel, and that of the service itself, which keeps a tenth of the
/// processor however many machines want it: it answers the page, and the high availability depends on it.
pub fn weights(asks: &[(u32, u32, Resources)]) -> (u32, BTreeMap<u32, u32>) {
    let each: Vec<(u32, u64)> = asks.iter().map(|(id, cores, r)| (*id, u64::from(*cores) * u64::from(r.share()))).collect();
    let all: u64 = each.iter().map(|(_, s)| s).sum();
    // Ninths of the machines are a tenth of everything.
    let ours = (all as f64 / 9.0).max(1.0);
    let most = each.iter().map(|(_, s)| *s as f64).fold(ours, f64::max);
    // The most that the kernel takes, so that the small ones keep their proportion.
    let scaled = |s: f64| ((s / most * MOST_WEIGHT).round() as u32).max(1);
    (scaled(ours), each.iter().map(|(id, s)| (*id, scaled(*s as f64))).collect())
}
const MOST_WEIGHT: f64 = 10_000.0;

/// The most that the process of a machine may take. The memory of the guest and what QEMU needs around
/// it, with room to spare: past this something is wrong with it, and only it is ended.
pub fn ceiling(memory_mib: u64, translated: bool) -> u64 {
    // Without KVM, the code that QEMU translates takes up to 1 GiB more.
    (memory_mib + memory_mib / 16 + 1024 + if translated { 1024 } else { 0 }) << 20
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(importance: Importance) -> Resources {
        Resources { importance, ..Default::default() }
    }

    #[test]
    fn by_what_they_are_for_and_by_their_cores() {
        use Importance::*;
        let (ours, w) = weights(&[(100, 2, of(Critical)), (101, 2, of(Normal)), (102, 2, of(Background)), (103, 4, of(Normal))]);
        assert_eq!((w[&100], w[&101], w[&102], w[&103]), (10_000, 2500, 625, 5000));
        let all: u32 = w.values().sum::<u32>() + ours;
        assert!((ours as f64 / all as f64 - 0.1).abs() < 0.001, "a tenth for the service: {ours} of {all}");
        // The service keeps its part also when one of them has everything, and none is left with nothing.
        let huge = Resources { cpu_share: Some(10_000), ..Default::default() };
        let (ours, w) = weights(&[(100, 128, huge), (101, 1, Resources { cpu_share: Some(1), ..Default::default() })]);
        assert_eq!((ours, w[&100], w[&101]), (1111, 10_000, 1));
        assert_eq!(weights(&[]), (10_000, BTreeMap::new()));
    }

    #[test]
    fn only_what_is_chosen_is_written_and_only_what_makes_sense_is_taken() {
        let read = |t: &str| serde_json::from_str::<Resources>(t);
        assert!(read("{}").unwrap().is_plain());
        assert_eq!(serde_json::to_string(&of(Importance::Critical)).unwrap(), r#"{"importance":"critical"}"#);
        assert_eq!(read(r#"{"importance":"background","cpu_share":7}"#).unwrap().share(), 7);
        for bad in [r#"{"importance":"high"}"#, r#"{"weight":1}"#, r#"{"cpu_limit":-1}"#, r#"{"cpu_limit":1.5}"#] {
            assert!(read(bad).is_err(), "{bad}");
        }
        for bad in [r#"{"cpu_share":0}"#, r#"{"cpu_share":10001}"#, r#"{"cpu_limit":9}"#, r#"{"cpu_limit":12801}"#] {
            assert!(read(bad).unwrap().validate().is_err(), "{bad}");
        }
        assert!(read(r#"{"cpu_share":1,"cpu_limit":10}"#).unwrap().validate().is_ok());
    }

    #[test]
    fn the_ceiling_leaves_room_for_qemu() {
        assert_eq!(ceiling(1024, false), (1024 + 64 + 1024) << 20);
        assert_eq!(ceiling(64, true), (64 + 4 + 2048) << 20);
    }
}
