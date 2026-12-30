//! What a node may promise to its machines, so that everybody counts it in the same way: the node that
//! starts them, and whoever chooses the node. See docs/RESOURCES.md.

use serde::{Deserialize, Serialize};

/// Of one node: what it can give for certain.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Room {
    /// 100 is one of its processors.
    pub cpu: u64,
    pub memory_mib: u64,
    pub rest: Rest,
}

/// Why the machines do not get all the memory that the node has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Rest {
    #[default]
    Itself,
    /// And ZFS keeps some for its cache, whoever asks for it.
    Cache,
    /// Somebody said how much, for the cluster.
    Given,
}

impl Rest {
    /// The same words wherever this memory is counted.
    pub fn words(self) -> &'static str {
        match self {
            Self::Itself => "The rest is for the node itself",
            Self::Cache => "The rest is for the node itself and for the least that the cache of ZFS keeps",
            Self::Given => "It was given that much for the cluster",
        }
    }
}

/// The memory with which a node is in the cluster, if it is not all that it has at each moment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Given {
    pub mib: u64,
    /// False for a node from before that was asked. The page wrote then all that the node had, and that was
    /// not a choice, although another kernel may count a little more or less.
    pub chosen: bool,
}

/// The memory of a node for its machines, as it tells it to the others.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Memory {
    pub mib: u64,
    /// `Rest::words`.
    pub rest: String,
}

pub fn size(mib: u64) -> String {
    if mib < 1024 { format!("{mib} MiB") } else { format!("{} GiB", (mib as f64 / 102.4).round() / 10.0) }
}

/// What a machine that runs, or is about to, takes from that.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Load {
    /// All that it has been assigned, promised or not: nobody can take it back from a guest, so it counts whole. Of a machine, `taken`.
    pub memory_mib: u64,
    /// How much of that is not of the machine itself, to say it apart.
    pub besides: u64,
    pub promise: Promise,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Promise {
    /// 100 is one processor.
    pub cpu: u64,
    pub memory_mib: u64,
}

/// What a machine takes from its node when its guest uses all that it was assigned: that, and its QEMU with what the kernel
/// keeps for it. In docs/RESOURCES.md is how it was measured. It is not its ceiling, which is for one that has something wrong.
/// `maps`: the sum of `map` of its disks.
pub fn taken(memory_mib: u64, maps: u64) -> u64 {
    memory_mib.saturating_add(QEMU + SCREEN + memory_mib / 1024 * TABLES).saturating_add(maps)
}
/// Where each piece of a disk is, which QEMU keeps in memory: 8 bytes for each 64 KiB, and 32 MiB at most. A disk that
/// was made from another one has a map for each.
pub fn map(size_gib: u64) -> u64 {
    size_gib.div_ceil(8).min(32)
}
const QEMU: u64 = 96;
/// Of whoever looks at its screen.
const SCREEN: u64 = 32;
/// For each GiB of its memory: 2 MiB here and 2 for its guest, if none of it is in large pages.
const TABLES: u64 = 4;

impl Promise {
    pub fn is_none(&self) -> bool {
        *self == Self::default()
    }
}

/// Why a machine does not fit beside the others without breaking a promise.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Short {
    /// The others were promised `taken` of what there is.
    Cpu { asked: u64, taken: u64, room: u64 },
    /// `promised`: how many of all of them, with this one, have memory promised.
    Memory { asked: u64, taken: u64, room: u64, promised: usize },
}

impl Room {
    /// A tenth of the processors is for the node itself, and a sixteenth of the memory, with 256 MiB at
    /// least and 4 GiB at most. `cache` is the least that the one of ZFS keeps.
    ///
    /// `given` is what counts if it is less than there is, and nothing else is taken from it.
    pub fn of(cores: u64, memory_mib: u64, cache: u64, given: Option<Given>) -> Self {
        let cpu = cores.saturating_mul(90);
        if let Some(g) = given.filter(|g| g.mib > 0 && g.mib < if g.chosen { memory_mib } else { memory_mib - memory_mib / 32 }) {
            return Self { cpu, memory_mib: g.mib, rest: Rest::Given };
        }
        let own = (memory_mib / 16).clamp(256, 4096);
        Self { cpu, memory_mib: memory_mib.saturating_sub(own).saturating_sub(cache), rest: if cache > 0 { Rest::Cache } else { Rest::Itself } }
    }

    pub fn memory(&self) -> Memory {
        Memory { mib: self.memory_mib, rest: self.rest.words().into() }
    }

    /// Everything that is in the way of `new` beside `others`. A node without promises refuses nothing.
    pub fn check(&self, others: &[Load], new: &Load) -> Vec<Short> {
        let mut no = vec![];
        let taken = others.iter().fold(0u64, |a, l| a.saturating_add(l.promise.cpu));
        if new.promise.cpu > 0 && taken.saturating_add(new.promise.cpu) > self.cpu {
            no.push(Short::Cpu { asked: new.promise.cpu, taken, room: self.cpu });
        }
        let promised = others.iter().chain([new]).filter(|l| l.promise.memory_mib > 0).count();
        let taken = memory(others);
        if promised > 0 && taken.saturating_add(new.memory_mib) > self.memory_mib {
            no.push(Short::Memory { asked: new.memory_mib, taken, room: self.memory_mib, promised });
        }
        no
    }

    /// Which promises of processor are kept, when more was started than fits: those that come first.
    pub fn kept_cpu(&self, all: &[Load]) -> Vec<bool> {
        let mut left = self.cpu;
        all.iter().map(|l| match left.checked_sub(l.promise.cpu) {
            Some(rest) => { left = rest; true }
            None => false,
        }).collect()
    }

    /// All the promises of memory are kept, or none is certain: whichever machine grows takes it from any other.
    pub fn keeps_memory(&self, all: &[Load]) -> bool {
        memory(all) <= self.memory_mib
    }
}

fn memory(all: &[Load]) -> u64 {
    all.iter().fold(0, |a, l| a.saturating_add(l.memory_mib))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn load(memory_mib: u64, cpu: u64, promised: u64) -> Load {
        Load { memory_mib, besides: 0, promise: Promise { cpu, memory_mib: promised } }
    }

    #[test]
    fn part_of_the_node_is_for_itself() {
        let of = |cores, memory| Room::of(cores, memory, 0, None);
        assert_eq!(of(4, 32 << 10), Room { cpu: 360, memory_mib: 30 << 10, rest: Rest::Itself });
        assert_eq!(of(1, 1024).memory_mib, 768);
        assert_eq!(of(1, 1 << 20).memory_mib, (1 << 20) - 4096);
        assert_eq!(of(0, 100), Room::default());
        assert_eq!(of(u64::MAX, u64::MAX).cpu, u64::MAX);
    }

    #[test]
    fn the_cache_of_zfs_and_what_a_person_gave_count_once() {
        let of = |cache, given| { let r = Room::of(4, 32 << 10, cache, given); (r.memory_mib, r.rest) };
        let before = |mib| Some(Given { mib, chosen: false });
        assert_eq!(of(1024, None), (29 << 10, Rest::Cache));
        // One that was chosen needs no guess.
        let chosen = |mib| of(1024, Some(Given { mib, chosen: true }));
        assert_eq!(chosen((32 << 10) - 1), ((32 << 10) - 1, Rest::Given));
        assert_eq!((chosen(32 << 10), chosen(64 << 10)), ((29 << 10, Rest::Cache), (29 << 10, Rest::Cache)));
        assert_eq!(of(40 << 10, None).0, 0);
        // What the page writes, also if the node counts a little more or less since then, and more than there is.
        for given in [32 << 10, (32 << 10) - 300, (32 << 10) + 300, 64 << 10, 0] {
            assert_eq!(of(1024, before(given)), (29 << 10, Rest::Cache), "{given}");
        }
        assert_eq!(of(1024, before(20 << 10)), (20 << 10, Rest::Given));
        assert_eq!(of(0, before(31 << 10)), (30 << 10, Rest::Itself));
        assert_eq!(of(0, before((31 << 10) - 1)), ((31 << 10) - 1, Rest::Given));
    }

    #[test]
    fn a_machine_takes_more_than_its_guest_has() {
        assert_eq!([0, 512, 8192].map(|m| taken(m, 0) - m), [128, 128, 160]);
        assert_eq!(taken(u64::MAX, 1), u64::MAX);
        assert_eq!([0, 1, 8, 9, 256, 1024, u64::MAX].map(map), [0, 1, 1, 2, 32, 32, 32]);
        assert_eq!(taken(4096, 6 * map(1024)) - 4096, 336);
        // Eight of 4 GiB are not 32 GiB: with what each one takes besides there is no room for the last one.
        let (room, one) = (Room { cpu: 360, memory_mib: 32 << 10, ..Default::default() }, load(taken(4096, 0), 0, 4096));
        assert!(room.check(&[one; 6], &one).is_empty() && room.check(&[one; 7], &one).len() == 1);
    }

    #[test]
    fn says_what_is_missing() {
        let room = Room { cpu: 360, memory_mib: 1000, ..Default::default() };
        // Nobody was promised anything: as many as somebody wants.
        assert_eq!(room.check(&[load(900, 0, 0), load(900, 0, 0)], &load(900, 0, 0)), []);
        // One that asks for nothing is refused too if it could take what another one was promised.
        assert_eq!(room.check(&[load(600, 0, 100)], &load(401, 0, 0)), [Short::Memory { asked: 401, taken: 600, room: 1000, promised: 1 }]);
        assert_eq!(room.check(&[load(600, 0, 0)], &load(401, 0, 1)).len(), 1);
        assert_eq!(room.check(&[load(600, 0, 100)], &load(400, 0, 0)), []);
        assert_eq!(room.check(&[load(1, 300, 0)], &load(1, 61, 0)), [Short::Cpu { asked: 61, taken: 300, room: 360 }]);
        assert_eq!(room.check(&[load(1, 300, 0)], &load(1, 60, 0)), []);
        // Of processor, one that was promised nothing takes nothing away.
        assert_eq!(room.check(&[load(1, 400, 0)], &load(1, 0, 0)), []);
    }

    proptest! {
        /// What was let in one by one is kept, and one that got in without asking breaks nothing of the first ones.
        #[test]
        fn what_was_accepted_is_kept(all in prop::collection::vec((1u64..600, 0u64..300, 0u64..600), 0..12), forced in (1u64..600, 0u64..500, 0u64..600)) {
            let room = Room { cpu: 720, memory_mib: 2000, ..Default::default() };
            let mut on: Vec<Load> = vec![];
            for (m, c, p) in all {
                let new = load(m, c, p.min(m));
                if room.check(&on, &new).is_empty() {
                    on.push(new);
                }
            }
            prop_assert!(room.kept_cpu(&on).into_iter().all(|k| k));
            let promised = on.iter().any(|l| l.promise.memory_mib > 0);
            prop_assert!(!promised || room.keeps_memory(&on));
            let n = on.len();
            on.push(load(forced.0, forced.1, forced.2));
            let kept = room.kept_cpu(&on);
            prop_assert!(kept[..n].iter().all(|k| *k));
            prop_assert!(on.iter().zip(&kept).filter(|(_, k)| **k).map(|(l, _)| l.promise.cpu).sum::<u64>() <= room.cpu);
        }
    }
}
