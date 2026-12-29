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
    /// The most that all its disks may read and write together, in MiB per second. Null without limit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disk_limit: Option<u32>,
    /// The most operations per second of all its disks together. Null without limit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disk_operations: Option<u32>,
    /// The most that each of its cards may send, and the most that it may be sent, in Mbit per second. It
    /// counts on the networks of the node, not on NAT nor on a bridge. Null without limit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub network_limit: Option<u32>,
    /// The processor that it has whenever it wants it, whatever the others do: 100 is one core of the node.
    /// Refused if the node has promised too much already. Null without a guarantee.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu_guaranteed: Option<u32>,
    /// Memory in MiB that is never taken from it. While a machine of the node has some, no other one is started
    /// that would leave the node without memory for all of them. Null without a guarantee.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory_guaranteed: Option<u64>,
    /// The most connections that each of its cards may have open at once, counted by its node on the networks of
    /// the node. Null for the usual, the eighth part of what the node can follow.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connection_limit: Option<u32>,
}

/// What came after the first version that was published with resources, which refuses anything else among them.
/// It is written beside the settings: see `Later` in `model.rs`. Whatever is added to `Resources` goes here.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Later {
    #[serde(skip_serializing_if = "Option::is_none")]
    disk_limit: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    disk_operations: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    network_limit: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cpu_guaranteed: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    memory_guaranteed: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    connection_limit: Option<u32>,
}

/// With fewer, a machine that only updates itself would not work. The network module takes the same.
pub fn check_connections(limit: Option<u32>) -> Result<()> {
    if limit.is_some_and(|l| !(100..=4_000_000).contains(&l)) {
        return Err(Error::bad("The limit of open connections goes from 100 to 4000000"));
    }
    Ok(())
}

/// With less, a machine would be stopped for longer than its clock and its disks stand.
const LEAST_CPU: u32 = 10;

impl Resources {
    pub fn is_plain(&self) -> bool {
        *self == Self::default()
    }

    /// Without what puts it before a normal machine: for one made by somebody who may not decide that.
    /// Its limits stay, and so does what puts it behind the others.
    pub fn without_favours(self) -> Self {
        let importance = if self.importance == Importance::Critical { Importance::Normal } else { self.importance };
        Self { importance, cpu_share: self.cpu_share.filter(|s| *s <= Importance::Normal.share()), cpu_guaranteed: None, memory_guaranteed: None, ..self }
    }

    /// Takes out what a published version does not know.
    pub fn take_later(&mut self) -> Later {
        // Written out, so that a new field does not compile until somebody thinks of this.
        let Self { importance: _, cpu_share: _, cpu_limit: _, disk_limit, disk_operations, network_limit, cpu_guaranteed, memory_guaranteed, connection_limit } = self;
        Later { disk_limit: disk_limit.take(), disk_operations: disk_operations.take(), network_limit: network_limit.take(), cpu_guaranteed: cpu_guaranteed.take(), memory_guaranteed: memory_guaranteed.take(), connection_limit: connection_limit.take() }
    }

    pub fn put_later(&mut self, l: Later) {
        *self = Self { disk_limit: l.disk_limit, disk_operations: l.disk_operations, network_limit: l.network_limit, cpu_guaranteed: l.cpu_guaranteed, memory_guaranteed: l.memory_guaranteed, connection_limit: l.connection_limit, ..*self };
    }

    /// Whether another node has to know what came later.
    pub fn has_later(mut self) -> bool {
        self.take_later() != Later::default()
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
        if self.cpu_guaranteed == Some(0) || self.memory_guaranteed == Some(0) {
            return Err(Error::bad("Leave a guarantee empty rather than 0"));
        }
        if let (Some(g), Some(l)) = (self.cpu_guaranteed, self.cpu_limit) && g > l {
            return Err(Error::bad("It cannot be guaranteed more processor than its limit"));
        }
        // With less, a system takes so long to write that it believes that its disk is broken.
        if self.disk_limit.is_some_and(|l| !(1..=1_000_000).contains(&l)) {
            return Err(Error::bad("The limit of the disks goes from 1 to 1000000 MiB per second"));
        }
        if self.disk_operations.is_some_and(|l| !(50..=10_000_000).contains(&l)) {
            return Err(Error::bad("The limit of operations of the disks goes from 50 to 10000000 per second"));
        }
        if self.network_limit.is_some_and(|l| !(1..=100_000).contains(&l)) {
            return Err(Error::bad("The limit of the network goes from 1 to 100000 Mbit per second"));
        }
        check_connections(self.connection_limit)?;
        Ok(())
    }
}

/// What a machine that runs gets of the processor.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Ask {
    pub id: u32,
    pub cores: u32,
    pub resources: Resources,
    /// Guaranteed, and kept: 100 is one core.
    pub sure: u64,
    /// How many times more it has to weigh to get that. The kernel does not give the exact proportion.
    pub push: f64,
    /// Its QEMU has not answered yet.
    pub rises: bool,
}

/// The weight of each machine, for the kernel, and that of the service itself, which keeps a tenth of the
/// processor however many machines want it: it answers the page, and the high availability depends on it.
/// What is guaranteed goes first, and the rest of the `room` that the machines have is shared out.
///
/// While machines `start` it keeps a quarter, as long as half of what nobody was guaranteed is still for the machines:
/// each start is a long talk with its QEMU, and those that already run would leave the service so little that the
/// others wait for minutes, ready, for somebody to speak to them. In the same way, of what is left the machines that rise
/// have at least another quarter among them: one alone, with the part of one among many, takes half a minute to have
/// its QEMU ready, and when the node starts each one waits for the one before.
pub fn weights(asks: &[Ask], room: u64, start: bool) -> (u32, BTreeMap<u32, u32>) {
    let share = |a: &Ask| f64::from(a.cores) * f64::from(a.resources.share());
    let (shares, sure): (f64, u64) = (asks.iter().map(share).sum(), asks.iter().map(|a| a.sure).sum());
    // Without guarantees only the proportion counts.
    let (room, rest) = if sure == 0 { (shares, shares) } else { (room as f64, room.saturating_sub(sure) as f64) };
    // The machines have nine tenths: a sixth of that is what goes from a tenth to a quarter.
    let more = if start { (room / 6.0).min(rest / 2.0) } else { 0.0 };
    let rest = rest - more;
    let rising = asks.iter().filter(|a| start && a.rises).count().max(1) as f64;
    let least = (room / 3.6).min(rest / 2.0) / rising;
    let short = |a: &Ask| if start && a.rises { (least - a.sure as f64 - rest * share(a) / shares.max(1.0)).max(0.0) } else { 0.0 };
    let given: f64 = asks.iter().map(short).sum();
    let each: Vec<(u32, f64)> = asks.iter().map(|a| (a.id, a.sure as f64 * a.push.max(1.0) + (rest - given) * share(a) / shares.max(1.0) + short(a))).collect();
    let all: f64 = each.iter().map(|(_, s)| s).sum();
    // Ninths of the machines are a tenth of everything.
    let ours = ((all + more) / 9.0 + more).max(1.0);
    let most = each.iter().map(|(_, s)| *s).fold(ours, f64::max);
    // The most that the kernel takes, so that the small ones keep their proportion.
    let scaled = |s: f64| ((s / most * MOST_WEIGHT).round() as u32).max(1);
    (scaled(ours), each.iter().map(|(id, s)| (*id, scaled(*s))).collect())
}
const MOST_WEIGHT: f64 = 10_000.0;

/// How much more a machine has to weigh, from what it got of the processor lately (100 is one core) and the
/// percent of the time in which it wanted more. The kernel gives each its proportion only more or less, above all
/// with few virtual cores among many real ones.
pub fn push(before: f64, sure: f64, got: f64, waited: Option<f64>) -> f64 {
    let before = before.max(1.0);
    // One that wants less than what it was guaranteed is not short of anything.
    let wants = waited.is_none_or(|w| w > 3.0);
    if got < sure * 0.98 && wants {
        (before * (sure / got.max(1.0)).clamp(1.1, 1.5)).min(MOST_PUSH)
    } else if got > sure * 1.05 || !wants {
        (before / 1.1).max(1.0)
    } else {
        before
    }
}
const MOST_PUSH: f64 = 20.0;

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
        let ask = |id, cores, resources| Ask { id, cores, resources, ..Default::default() };
        let (ours, w) = weights(&[ask(100, 2, of(Critical)), ask(101, 2, of(Normal)), ask(102, 2, of(Background)), ask(103, 4, of(Normal))], 1, false);
        assert_eq!((w[&100], w[&101], w[&102], w[&103]), (10_000, 2500, 625, 5000));
        let all: u32 = w.values().sum::<u32>() + ours;
        assert!((ours as f64 / all as f64 - 0.1).abs() < 0.001, "a tenth for the service: {ours} of {all}");
        // The service keeps its part also when one of them has everything, and none is left with nothing.
        let huge = Resources { cpu_share: Some(10_000), ..Default::default() };
        let (ours, w) = weights(&[ask(100, 128, huge), ask(101, 1, Resources { cpu_share: Some(1), ..Default::default() })], 1, false);
        assert_eq!((ours, w[&100], w[&101]), (1111, 10_000, 1));
        assert_eq!(weights(&[], 1, false), (10_000, BTreeMap::new()));
    }

    #[test]
    fn what_is_guaranteed_goes_first_and_the_rest_is_shared_out() {
        use Importance::*;
        // Of 4 processors the machines have 360.
        let part = |asks: &[Ask]| {
            let (ours, w) = weights(asks, 360, false);
            let all = f64::from(w.values().sum::<u32>() + ours);
            let part = |w: u32| (f64::from(w) / all * 400.0).round();
            assert!((part(ours) - 40.0).abs() < 1.5, "{asks:?}");
            w.into_iter().map(|(id, w)| (id, part(w))).collect::<BTreeMap<_, _>>()
        };
        let (sure, others) = (Ask { id: 1, cores: 2, sure: 200, resources: of(Background), ..Default::default() }, Ask { id: 2, cores: 8, resources: of(Critical), ..Default::default() });
        let p = part(&[sure, others]);
        assert!(p[&1] >= 200.0 && p[&2] > 150.0 && p[&2] < 160.0, "{p:?}");
        // With everything promised, whoever has no guarantee gets what those leave free.
        let p = part(&[Ask { sure: 360, ..sure }, others]);
        assert!(p[&1] >= 359.0 && p[&2] < 1.0, "{p:?}");
        assert!(part(&[Ask { push: 3.0, ..sure }, others])[&1] > 270.0);
    }

    #[test]
    fn the_service_has_more_while_machines_start_but_not_of_what_is_guaranteed() {
        let part = |asks: &[Ask]| {
            let (ours, w) = weights(asks, 360, true);
            let all = f64::from(w.values().sum::<u32>() + ours);
            let part = |w: u32| f64::from(w) / all * 400.0;
            (part(ours).round(), w.into_iter().map(|(id, w)| (id, part(w))).collect::<BTreeMap<_, _>>())
        };
        let one = |id, sure| Ask { id, cores: 1, sure, ..Default::default() };
        let (ours, w) = part(&[one(1, 0), one(2, 0), one(3, 0)]);
        assert!(ours == 100.0 && (w[&1] - 100.0).abs() < 0.1 && w[&1] == w[&3], "{ours} {w:?}");
        let (ours, w) = part(&[one(1, 200), one(2, 0)]);
        assert!(ours == 100.0 && w[&1] >= 199.9 && w[&2] > 50.0, "{ours} {w:?}");
        let (ours, w) = part(&[one(1, 320), one(2, 0)]);
        assert!(ours == 60.0 && w[&1] >= 319.9 && w[&2] > 15.0, "{ours} {w:?}");
        let (ours, w) = part(&[one(1, 360), one(2, 0)]);
        assert!(ours == 40.0 && w[&1] >= 359.0, "{ours} {w:?}");
        // One that rises among many has much more than its part, and if all of them do, each has its own.
        let all = |rise: u32| (1..=40).map(|id| Ask { rises: id <= rise, ..one(id, 0) }).collect::<Vec<_>>();
        let (ours, w) = part(&all(1));
        assert!(ours == 100.0 && (90.0..=101.0).contains(&w[&1]) && w[&2] > 5.0, "{ours} {w:?}");
        let (ours, w) = part(&all(40));
        assert!(ours == 100.0 && (w[&1] - 7.5).abs() < 0.1 && w[&1] == w[&40], "{ours} {w:?}");
        let (ours, w) = part(&[one(1, 200), Ask { rises: true, ..one(2, 0) }, one(3, 0), one(4, 0), one(5, 0)]);
        assert!(ours == 100.0 && w[&1] >= 199.9 && w[&2] > w[&3], "{ours} {w:?}");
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
        for bad in [r#"{"cpu_share":0}"#, r#"{"cpu_share":10001}"#, r#"{"cpu_limit":9}"#, r#"{"cpu_limit":12801}"#, r#"{"disk_limit":0}"#, r#"{"disk_operations":49}"#, r#"{"network_limit":0}"#, r#"{"cpu_guaranteed":0}"#, r#"{"memory_guaranteed":0}"#, r#"{"cpu_guaranteed":51,"cpu_limit":50}"#] {
            assert!(read(bad).unwrap().validate().is_err(), "{bad}");
        }
        assert!(read(r#"{"cpu_share":1,"cpu_limit":10}"#).unwrap().validate().is_ok());
    }

    #[test]
    fn who_does_not_get_what_it_was_guaranteed_weighs_more_until_it_does() {
        // One that gets the root of what it weighs: far from proportion.
        let mut p = 0.0;
        for _ in 0..40 {
            p = push(p, 100.0, 55.0 * f64::sqrt(p.max(1.0)), Some(50.0));
        }
        let got = 55.0 * p.sqrt();
        assert!((98.0..=110.0).contains(&got), "{got} with {p}");
        assert_eq!(push(1.0, 100.0, 10.0, Some(0.0)), 1.0, "it wants no more");
        assert_eq!(push(19.0, 100.0, 1.0, None), 20.0);
        assert!(push(5.0, 100.0, 10.0, Some(0.0)) < 5.0);
        assert_eq!(push(3.0, 100.0, 101.0, Some(40.0)), 3.0);
    }

    #[test]
    fn without_favours_the_limits_stay() {
        let limits = Resources { cpu_limit: Some(50), disk_limit: Some(5), disk_operations: Some(100), network_limit: Some(20), ..Default::default() };
        assert_eq!(Resources { cpu_guaranteed: Some(50), memory_guaranteed: Some(1), ..limits }.without_favours(), limits);
        let of = |importance, cpu_share| Resources { importance, cpu_share, ..limits };
        use Importance::*;
        for (before, after) in [
            (of(Critical, None), of(Normal, None)),
            (of(Critical, Some(101)), of(Normal, None)),
            (of(Critical, Some(100)), of(Normal, Some(100))),
            (of(Normal, Some(10_000)), of(Normal, None)),
            (of(Background, None), of(Background, None)),
            (of(Background, Some(300)), of(Background, None)),
            (of(Background, Some(5)), of(Background, Some(5))),
        ] {
            assert_eq!(before.without_favours(), after);
            assert!(after.share() <= 100 && after.without_favours() == after);
        }
    }

    #[test]
    fn the_ceiling_leaves_room_for_qemu() {
        assert_eq!(ceiling(1024, false), (1024 + 64 + 1024) << 20);
        assert_eq!(ceiling(64, true), (64 + 4 + 2048) << 20);
    }
}
