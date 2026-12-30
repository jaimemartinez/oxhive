//! How much memory is asked back from each guest when its node runs short, and when it is given back to it.
//! The design is in docs/RESOURCES.md. Here there is nothing about QEMU; that is in `manager/given.rs`.
//!
//! Memory that a guest has free goes back to the node by itself. This is about the rest: what a guest keeps
//! only because nobody else asked for it, mostly the cache of its files.

use crate::resources::Importance;

/// A guest whose driver answers. Everything in MiB.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Guest {
    pub id: u32,
    pub kind: Importance,
    /// What it was assigned.
    pub whole: u64,
    /// Of that, what it has been left without.
    pub gone: u64,
    /// What its system says that it could still give to a program without using its swap.
    pub available: u64,
    /// Below this nothing is asked, whatever its system says.
    pub floor: u64,
    /// Its system had to write memory to its own swap, or has less left than it needs.
    pub pressed: bool,
    /// It was pressed not long ago.
    pub rests: bool,
}

/// With less than a tenth available, or than this, a guest has everything back.
const LEAST_CUSHION: u64 = 256;
/// Nothing is taken that leaves it with less than so many of those tenths.
const ROOM: u64 = 2;
/// Nor does it wait for that if, as fast as it goes, nothing would be left in so many looks.
const AHEAD: u64 = 3;
/// Each time, so that its system has time to answer.
const STEP: u64 = 16;

impl Guest {
    fn cushion(&self) -> u64 {
        (self.whole / 10).max(LEAST_CUSHION)
    }

    /// Whether its system has too little left for the next surprise. `before` is what it had available in the last look,
    /// and `took` what was taken from it since: that is not haste of its own.
    pub fn is_tight(&self, before: Option<u64>, took: u64) -> bool {
        let pace = before.unwrap_or(0).saturating_sub(self.available).saturating_sub(took);
        self.available < self.cushion() || self.available < pace * AHEAD
    }

    /// The most it may be without, whatever the node lacks.
    fn most(&self) -> u64 {
        if self.kind == Importance::Critical { 0 } else { self.whole.saturating_sub(self.floor) }
    }

    fn may_give(&self) -> u64 {
        let left = self.whole.saturating_sub(self.gone);
        self.available.saturating_sub(self.cushion() * ROOM).min(left.saturating_sub(self.floor)).min(self.whole / STEP)
    }
}

/// The new `gone` of those where it changes. `free` and `total` are of the node.
pub fn decide(free: u64, total: u64, guests: &[Guest]) -> Vec<(u32, u64)> {
    let mut out: Vec<(u32, u64)> = vec![];
    // Those that need it have it back at once, however short the node is: it was assigned to them.
    let (hurt, fine): (Vec<&Guest>, Vec<&Guest>) = guests.iter().partition(|g| g.pressed);
    out.extend(hurt.iter().filter(|g| g.gone > 0).map(|g| (g.id, 0)));
    // So does what is over the most of each one: it was made critical, or was guaranteed more, after it was taken.
    let (over, fine): (Vec<&Guest>, Vec<&Guest>) = fine.into_iter().partition(|g| g.gone > g.most());
    out.extend(over.iter().map(|g| (g.id, g.most())));
    let free = free.saturating_sub(hurt.iter().map(|g| g.gone).chain(over.iter().map(|g| g.gone - g.most())).sum());
    if free < total / 10 {
        let mut short = total * 3 / 20 - free;
        for kind in [Importance::Background, Importance::Normal] {
            for g in fine.iter().filter(|g| g.kind == kind && !g.rests) {
                let take = g.may_give().min(short);
                if take > 0 {
                    short -= take;
                    out.push((g.id, g.gone + take));
                }
            }
        }
    } else if free > total / 4 {
        // The other way round, and without taking the node back to where it was short.
        let mut spare = free - total / 5;
        for kind in [Importance::Normal, Importance::Background] {
            for g in fine.iter().filter(|g| g.kind == kind && g.gone > 0) {
                let back = g.gone.min(spare).min((g.whole / STEP).max(1));
                if back > 0 {
                    spare -= back;
                    out.push((g.id, g.gone - back));
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn guest(id: u32, kind: Importance) -> Guest {
        Guest { id, kind, whole: 4096, gone: 0, available: 3000, floor: 2048, pressed: false, rests: false }
    }

    #[test]
    fn asks_only_when_it_is_short_and_background_first() {
        let all = [guest(1, Importance::Critical), guest(2, Importance::Normal), guest(3, Importance::Background)];
        assert_eq!(decide(20_000, 100_000, &all), []);
        assert_eq!(decide(9_900, 100_000, &all), [(3, 256), (2, 256)], "a sixteenth of each, and nothing of the critical one");
        assert_eq!(decide(990, 10_000, &all), [(3, 256), (2, 254)], "only what is missing");
    }

    #[test]
    fn one_that_needs_it_has_it_back_at_once() {
        let hurt = Guest { gone: 1500, pressed: true, ..guest(1, Importance::Background) };
        assert_eq!(decide(100, 100_000, &[hurt]), [(1, 0)]);
        assert_eq!(decide(100, 100_000, &[Guest { gone: 1500, rests: true, ..guest(1, Importance::Background) }]), [], "and it is left alone for a while");
        let has = |available| Guest { available, ..guest(1, Importance::Normal) };
        assert!(has(400).is_tight(None, 0) && has(400).is_tight(Some(400), 0) && !has(420).is_tight(None, 0));
        assert!(!has(820).is_tight(Some(820 + 256), 0) && has(820).is_tight(Some(1100), 0), "at that pace it ends before it is looked at three times");
        assert!(!has(820).is_tight(Some(1100), 256) && has(820).is_tight(Some(1400), 256), "what was taken from it is not haste of its own");
        assert!(!has(820).is_tight(Some(100), 0), "it has more than before");
    }

    #[test]
    fn what_is_promised_after_it_was_taken_goes_back_at_once() {
        let gone = |kind, floor| Guest { gone: 1500, floor, ..guest(1, kind) };
        for free in [100, 20_000, 90_000] {
            assert_eq!(decide(free, 100_000, &[gone(Importance::Critical, 2048)]), [(1, 0)], "critical now");
            assert_eq!(decide(free, 100_000, &[gone(Importance::Normal, 4000)]), [(1, 96)], "guaranteed more now");
        }
        assert_eq!(decide(20_000, 100_000, &[gone(Importance::Normal, 2048)]), []);
    }

    #[test]
    fn goes_back_little_by_little_without_being_short_again() {
        let gone = |id, kind| Guest { gone: 1000, ..guest(id, kind) };
        let all = [gone(1, Importance::Background), gone(2, Importance::Normal)];
        assert_eq!(decide(20_000, 100_000, &all), [], "in between nothing moves");
        assert_eq!(decide(26_000, 100_000, &all), [(2, 744), (1, 744)]);
        assert_eq!(decide(2_600, 10_000, &all), [(2, 744), (1, 744)]);
    }

    proptest! {
        #[test]
        fn never_below_its_floor_nor_what_it_uses(
            free in 0u64..20_000, total in 1u64..200_000,
            all in prop::collection::vec((0u64..16_000, 0u64..16_000, 0u64..16_000, 0u64..16_000, any::<(bool, bool)>(), 0usize..3), 0..8),
        ) {
            let guests: Vec<_> = all.iter().enumerate().map(|(i, &(whole, gone, available, floor, (pressed, rests), kind))| Guest {
                id: i as u32, kind: [Importance::Critical, Importance::Normal, Importance::Background][kind],
                whole, gone: gone.min(whole), available, floor: floor.min(whole), pressed, rests,
            }).collect();
            let new = decide(free, total, &guests);
            for (id, to) in &new {
                let g = guests[*id as usize];
                prop_assert_ne!(*to, g.gone);
                if *to > g.gone {
                    prop_assert!(!g.pressed && !g.rests && g.kind != Importance::Critical);
                    prop_assert!(g.whole - to >= g.floor && g.available - (to - g.gone) >= g.cushion() * ROOM);
                }
            }
            for g in &guests {
                let left = new.iter().find(|n| n.0 == g.id).map_or(g.gone, |n| n.1);
                prop_assert!(left == 0 || g.kind != Importance::Critical && g.whole - left >= g.floor);
            }
            // With room in the node nothing is taken from anybody, and in no case is one decided twice.
            let taken = new.iter().any(|(id, to)| *to > guests[*id as usize].gone);
            prop_assert!(!taken || free.saturating_sub(guests.iter().map(|g| g.gone).sum()) < total / 10);
            prop_assert_eq!(new.iter().map(|n| n.0).collect::<std::collections::HashSet<_>>().len(), new.len());
            prop_assert!(guests.iter().filter(|g| g.pressed && g.gone > 0).all(|g| new.contains(&(g.id, 0))));
        }
    }
}
