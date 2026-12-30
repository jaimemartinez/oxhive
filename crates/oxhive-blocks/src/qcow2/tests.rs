// Own
//! Whole images: against a model, cut at every write, and against the programs of QEMU.

mod against;
mod cuts;
mod hostile;
mod random;

use super::check::counts::set_refcount;
use super::format::{Header, compatible, incompatible};
use super::image::{Open, Parts};
use super::{Fix, Image, Report};
use crate::Result;
use crate::memory::Memory;
use crate::node::Node;
use std::sync::Arc;

pub struct Dice(u64);

impl Dice {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ 0x5851_f42d_4c95_7f2d)
    }

    pub fn n(&mut self, n: u64) -> u64 {
        self.0 = self.0.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(0x1405_7b7e_f767_814f);
        (self.0 >> 33) % n
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Shape {
    pub version: u32,
    pub cluster_bits: u32,
    pub order: u32,
    pub extended: bool,
    pub lazy: bool,
    pub size: u64,
}

/// An image with nothing in it: the header, the table of refcounts, one block and L1.
pub fn blank(s: Shape) -> Vec<u8> {
    let mut h = Header { version: s.version, cluster_bits: s.cluster_bits, size: s.size, refcount_order: s.order, ..Header::default() };
    if s.extended {
        h.incompatible |= incompatible::EXTENDED_L2;
    }
    if s.lazy {
        h.compatible |= compatible::LAZY_REFCOUNTS;
    }
    let cluster = h.cluster();
    h.l1_size = h.l1_needed(s.size) as u32;
    (h.reftable_at, h.reftable_clusters, h.l1_at) = (cluster, 1, 3 * cluster);
    let clusters = 3 + (u64::from(h.l1_size) * 8).div_ceil(cluster);
    let mut b = h.encode().unwrap();
    b.resize((clusters * cluster) as usize, 0);
    b[cluster as usize..][..8].copy_from_slice(&(2 * cluster).to_be_bytes());
    for i in 0..clusters as usize {
        set_refcount(&mut b[2 * cluster as usize..], s.order, i, 1);
    }
    b
}

pub fn open(m: &Arc<Memory>, write: bool, check: bool) -> Result<Image> {
    Image::open(m.clone(), Open { write, check, cache: 1 << 20, unmap: true }, &|_| Ok(Parts::default()))
}

pub fn read(i: &Image) -> Vec<u8> {
    let mut v = vec![0; i.len() as usize];
    i.read(0, &mut v).unwrap();
    v
}

/// What a check says, and how it ends.
pub fn check(m: &Arc<Memory>, fix: Fix) -> (Result<Report>, Vec<String>) {
    let mut said = Vec::new();
    let r = open(m, fix != Fix::No, true).and_then(|i| {
        let r = i.check(fix, &mut |line| said.push(line.to_string()))?;
        i.close()?;
        Ok(r)
    });
    (r, said)
}

pub fn clean(m: &Arc<Memory>, what: &str) {
    let (r, said) = check(m, Fix::No);
    let r = r.unwrap();
    assert!(said.is_empty() && r.corruptions + r.leaks + r.check_errors == 0, "{what}: {r:?} {said:#?}");
}

pub const SHAPES: [Shape; 6] = [
    Shape { version: 3, cluster_bits: 9, order: 4, extended: false, lazy: false, size: 100_000 },
    Shape { version: 2, cluster_bits: 9, order: 4, extended: false, lazy: false, size: 70_144 },
    Shape { version: 3, cluster_bits: 12, order: 3, extended: false, lazy: false, size: 3 << 20 },
    Shape { version: 3, cluster_bits: 10, order: 6, extended: false, lazy: true, size: 300 << 10 },
    Shape { version: 3, cluster_bits: 14, order: 4, extended: true, lazy: false, size: 1 << 20 },
    Shape { version: 3, cluster_bits: 16, order: 5, extended: false, lazy: false, size: 2 << 20 },
];

/// Says where they begin to be different, and what each has there.
pub fn same(is: &[u8], right: &[u8], what: &str) {
    assert_eq!(is.len(), right.len(), "{what}: the size");
    let wrong: Vec<usize> = (0..is.len()).filter(|&k| is[k] != right[k]).collect();
    if let (Some(&first), Some(&last)) = (wrong.first(), wrong.last()) {
        panic!("{what}: {} bytes are something else, {first}..={last}: {:x?} and not {:x?}", wrong.len(), &is[first..][..8.min(is.len() - first)], &right[first..][..8.min(is.len() - first)]);
    }
}

/// Writes something somewhere, in the image and in the model.
pub fn scribble(i: &Image, model: &mut [u8], dice: &mut Dice) {
    let at = dice.n(model.len() as u64);
    let most = 1 << (4 + dice.n(13));
    let len = (1 + dice.n(most)).min(model.len() as u64 - at);
    let range = at as usize..(at + len) as usize;
    if dice.n(5) == 0 {
        i.zero(at, len, crate::node::Zeros::default()).unwrap();
        model[range].fill(0);
    } else {
        model[range.clone()].fill(1 + dice.n(255) as u8);
        i.write(at, &model[range]).unwrap();
    }
}

#[test]
fn snapshots_as_in_a_model() {
    for (n, &shape) in SHAPES.iter().enumerate() {
        let mut dice = Dice::new(n as u64);
        let m = Arc::new(Memory::from_vec(&blank(shape)));
        clean(&m, "nothing in it");
        let mut i = open(&m, true, false).unwrap();
        let mut now = vec![0; shape.size as usize];
        let mut kept: Vec<(String, Vec<u8>)> = Vec::new();
        for round in 0..60 {
            let what = format!("shape {n}, round {round}");
            for _ in 0..dice.n(6) {
                scribble(&i, &mut now, &mut dice);
            }
            same(&read(&i), &now, &format!("{what}, written"));
            let some = (!kept.is_empty()).then(|| dice.n(kept.len().max(1) as u64) as usize);
            match (dice.n(4), some) {
                (0 | 1, _) => {
                    let name = format!("s{round}");
                    i.snapshot_create(&name, round, 5).unwrap();
                    kept.push((name, now.clone()));
                }
                (2, Some(k)) => {
                    i.snapshot_apply(&kept[k].0).unwrap();
                    now = kept[k].1.clone();
                }
                (3, Some(k)) => {
                    let s = i.snapshots().into_iter().find(|s| s.name == kept[k].0).unwrap();
                    i.snapshot_delete(&s.id, &s.name).unwrap();
                    kept.remove(k);
                }
                _ => {}
            }
            same(&read(&i), &now, &what);
            i.close().unwrap();
            drop(i);
            clean(&m, &what);
            for (name, was) in &kept {
                let old = open(&m, false, false).unwrap();
                old.snapshot_open(name).unwrap();
                same(&read(&old), was, &format!("{what}, {name}"));
            }
            i = open(&m, true, false).unwrap();
            assert_eq!(i.snapshots().iter().map(|s| &s.name).collect::<Vec<_>>(), kept.iter().map(|k| &k.0).collect::<Vec<_>>());
        }
    }
}

#[test]
fn sizes_as_in_a_model() {
    use crate::node::Preallocation::*;
    for (n, &shape) in SHAPES.iter().enumerate() {
        let mut dice = Dice::new(100 + n as u64);
        let m = Arc::new(Memory::from_vec(&blank(shape)));
        let mut now = vec![0; shape.size as usize];
        for round in 0..50 {
            let what = format!("shape {n}, round {round}");
            let i = open(&m, true, false).unwrap();
            for _ in 0..dice.n(8) {
                scribble(&i, &mut now, &mut dice);
            }
            if round == 20 && shape.version > 2 {
                i.snapshot_create("s", 1, 1).unwrap();
            }
            let size = (1 + dice.n(shape.size / 256)) * 512;
            let how = if size < now.len() as u64 { Off } else { [Off, Off, Metadata, Falloc, Full][dice.n(5) as usize] };
            i.resize(size, how).unwrap();
            now.resize(size as usize, 0);
            assert_eq!(i.len(), size);
            assert!(read(&i) == now, "{what}: {size} {how:?}");
            i.close().unwrap();
            drop(i);
            clean(&m, &what);
            assert!(read(&open(&m, false, false).unwrap()) == now, "{what}: opened again");
        }
    }
}

/// With refcounts of one bit a cluster cannot be in the disk and in a snapshot. The original loses the cluster of the table that it had set apart (iotest 112).
#[test]
fn a_snapshot_that_fails_leaves_nothing_over() {
    let shape = Shape { version: 3, cluster_bits: 12, order: 0, extended: false, lazy: false, size: 1 << 20 };
    let m = Arc::new(Memory::from_vec(&blank(shape)));
    let i = open(&m, true, false).unwrap();
    i.write(0, &vec![5; 3 << 12]).unwrap();
    i.flush().unwrap();
    for _ in 0..3 {
        assert!(i.snapshot_create("one", 0, 0).is_err());
        assert!(i.snapshots().is_empty());
    }
    i.write(1 << 12, &vec![6; 1 << 12]).unwrap();
    i.close().unwrap();
    drop(i);
    clean(&m, "after a snapshot that failed");
    let b = read(&open(&m, false, false).unwrap());
    assert!(b[..1 << 12] == [5; 1 << 12] && b[1 << 12..2 << 12] == [6; 1 << 12] && b[2 << 12..3 << 12] == [5; 1 << 12]);
}

#[test]
fn bitmaps_follow_the_writes() {
    use super::bitmaps::Change;
    for shape in SHAPES.into_iter().filter(|s| s.version > 2) {
        let mut dice = Dice::new(7);
        let m = Arc::new(Memory::from_vec(&blank(shape)));
        let i = open(&m, true, false).unwrap();
        let granularity = [512, 4096][(shape.cluster_bits % 2) as usize];
        i.bitmap_change("one", &Change::Add { granularity: Some(granularity) }).unwrap();
        assert!(i.bitmap_change("one", &Change::Add { granularity: None }).is_err(), "it is there already");
        i.close().unwrap();
        drop(i);
        let mut changed = vec![false; shape.size.div_ceil(granularity) as usize];
        let places: Vec<u64> = (0..changed.len() as u64).map(|n| n * granularity).collect();
        for round in 0..31 {
            let i = open(&m, true, false).unwrap();
            for _ in 0..dice.n(4) {
                let at = dice.n(shape.size);
                let len = (1 + dice.n(20_000)).min(shape.size - at);
                i.write(at, &vec![1; len as usize]).unwrap();
                assert!(i.bitmaps().unwrap()[0].in_use, "nobody may trust it if the power goes now");
                changed[(at / granularity) as usize..=((at + len - 1) / granularity) as usize].fill(true);
            }
            if round % 2 == 0 {
                // A change of another one ends them, and the next write begins them again.
                i.bitmap_change("other", if round % 4 == 0 { &Change::Add { granularity: None } } else { &Change::Remove }).unwrap();
            } else {
                i.close().unwrap();
            }
            assert!(!i.bitmaps().unwrap()[0].in_use);
            assert!(i.bitmap_read("one", &places).unwrap() == changed, "round {round}");
            if round == 11 {
                i.bitmap_change("one", &Change::Clear).unwrap();
                changed.fill(false);
            }
            i.close().unwrap();
            drop(i);
            clean(&m, &format!("{shape:?}, round {round}"));
        }
        let i = open(&m, true, false).unwrap();
        i.bitmap_change("two", &Change::Add { granularity: Some(2048) }).unwrap();
        i.bitmap_change("two", &Change::Merge("one".into())).unwrap();
        let two = i.bitmap_read("two", &places).unwrap();
        assert!(two.iter().zip(&changed).all(|(two, one)| *two || !*one));
        i.bitmap_change("one", &Change::Disable).unwrap();
        i.bitmap_change("one", &Change::Remove).unwrap();
        assert_eq!(i.bitmaps().unwrap().len(), 1);
        let other = Arc::new(Memory::from_vec(&blank(SHAPES[2])));
        let j = open(&other, true, false).unwrap();
        j.bitmap_change("three", &Change::Add { granularity: Some(1024) }).unwrap();
        j.bitmap_merge("three", &i, "two").unwrap();
        let end = SHAPES[2].size.min(shape.size);
        let there: Vec<u64> = places.iter().copied().filter(|&at| at < end).collect();
        assert!(j.bitmap_read("three", &there).unwrap() == two[..there.len()]);
        assert!(j.bitmap_merge("three", &i, "none").is_err());
        j.close().unwrap();
        clean(&other, "with a bitmap from another image");
        let (longer, half) = (shape.size.next_multiple_of(512) * 3, shape.size / 1024 * 512);
        i.bitmap_change("still", &Change::Add { granularity: Some(512) }).unwrap();
        i.bitmap_change("still", &Change::Disable).unwrap();
        i.resize(longer, crate::node::Preallocation::Off).unwrap();
        i.close().unwrap();
        drop(i);
        clean(&m, "longer");
        let i = open(&m, true, false).unwrap();
        assert_eq!(i.bitmap_read("two", &places[..places.len() - 1]).unwrap(), two[..two.len() - 1]);
        assert_eq!(i.bitmap_read("still", &[0, longer - 1]).unwrap(), [false, false]);
        i.resize(half, crate::node::Preallocation::Off).unwrap();
        i.close().unwrap();
        clean(&m, "shorter");
        assert!(i.bitmaps().unwrap().iter().all(|b| !b.in_use));
        i.bitmap_change("two", &Change::Clear).unwrap();
        i.resize(longer, crate::node::Preallocation::Off).unwrap();
        i.close().unwrap();
        assert_eq!(i.bitmap_read("two", &[0, half + 4096, longer - 1]).unwrap(), [false, true, true], "what was cut off is zeros now");
        i.bitmap_change("still", &Change::Remove).unwrap();
        i.bitmap_change("two", &Change::Remove).unwrap();
        assert!(i.bitmaps().unwrap().is_empty() && i.header().bitmaps.is_none());
        i.close().unwrap();
        drop(i);
        clean(&m, "without bitmaps");
    }
}

/// However little room is left, a bitmap is there and right, or an order fails and nobody trusts it. It is never lost without a word.
#[test]
fn a_bitmap_without_room_is_never_lost_in_silence() {
    use super::bitmaps::Change;
    let shape = Shape { version: 3, cluster_bits: 9, order: 4, extended: false, lazy: false, size: 1 << 20 };
    let m = Arc::new(Memory::from_vec(&blank(shape)));
    let i = open(&m, true, false).unwrap();
    i.write(0, &vec![1; 1 << 20]).unwrap();
    for name in ["one", "two", "three"] {
        i.bitmap_change(name, &Change::Add { granularity: Some(512) }).unwrap();
    }
    i.close().unwrap();
    drop(i);
    let (base, places) = (m.to_vec(), (0..2048u64).map(|n| n * 512).collect::<Vec<_>>());
    // Every second one, so that no piece of them is all ones.
    let wanted: Vec<bool> = (0..2048).map(|n| n % 2 == 0).collect();
    let (mut went, mut failed) = (0, 0);
    for more in 0..60 {
        let m = Arc::new(Memory::from_vec(&base));
        m.ends_at(Some(base.len() as u64 + more * 512));
        let i = open(&m, true, false).unwrap();
        let done = (|| {
            for at in places.iter().step_by(2) {
                i.write(*at, &[2; 512])?;
            }
            i.bitmap_change("four", &Change::Add { granularity: Some(512) })?;
            i.bitmap_change("four", &Change::Merge("one".into()))
        })();
        let all = [done.is_ok(), i.flush().is_ok(), i.close().is_ok()].iter().all(|&ok| ok);
        drop(i);
        m.ends_at(None);
        let i = open(&m, false, false).unwrap();
        let there = i.bitmaps().unwrap();
        for name in ["one", "two", "three", "four"] {
            let one = there.iter().find(|b| b.name == name);
            assert!(!all || one.is_some_and(|b| !b.in_use), "{more}: {name} was lost and nothing was said");
            // One that was only just made has nothing in it yet.
            if one.is_some_and(|b| !b.in_use) && (all || name != "four") {
                assert!(i.bitmap_read(name, &places).unwrap() == wanted, "{more}: {name} is wrong and says that it is not");
            }
        }
        *if all { &mut went } else { &mut failed } += 1;
    }
    assert!(went > 0 && failed > 0, "{went} went and {failed} failed");
}
