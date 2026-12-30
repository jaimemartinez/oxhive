// Own
//! The power goes at every write, and what the drive may have then is looked at.

use super::*;
use crate::node::Preallocation;
use crate::qcow2::bitmaps::Change;

/// The disk and its snapshots, by name.
#[derive(Clone, PartialEq)]
struct Whole {
    now: Vec<u8>,
    kept: Vec<(String, Vec<u8>)>,
}

fn whole(m: &Arc<Memory>) -> Whole {
    let i = open(m, false, false).unwrap();
    let kept = i.snapshots().into_iter().map(|s| {
        let i = open(m, false, false).unwrap();
        i.snapshot_open(&s.id).unwrap();
        (s.name, read(&i))
    });
    Whole { now: read(&i), kept: kept.collect() }
}

/// `what` is done to `base` with the power cut at each of its writes. The image has to be as before or as after, and has to go on being right when it is used.
pub(super) fn at_every_write(base: &[u8], name: &str, what: &dyn Fn(&Image) -> Result<()>) {
    let m = Arc::new(Memory::from_vec(base));
    let before = whole(&m);
    let i = open(&m, true, false).unwrap();
    let first = m.calls();
    what(&i).unwrap();
    i.close().unwrap();
    let last = m.calls();
    let after = whole(&m);
    clean(&m, name);
    for n in first..=last {
        for seed in 0..6 {
            let m = Arc::new(Memory::from_vec(base));
            let i = open(&m, true, false).unwrap();
            m.fail_at(n);
            let done = what(&i).and_then(|()| i.close());
            assert_eq!(done.is_ok(), n == last, "{name}, call {n}");
            let left = Arc::new(m.cut(seed));
            let place = format!("{name}, call {n} of {first}..{last}, cut {seed}");
            let mut is = whole(&left);
            assert!(is == before || is == after, "{place}: something else was left");
            let (r, said) = check(&left, Fix::No);
            r.unwrap();
            // Refcounts that are too high, and flags that say less than they could, are all that may be wrong.
            let bad: Vec<_> = said.iter().filter(|s| !s.starts_with("Leaked ") && !s.starts_with("ERROR OFLAG_COPIED ")).collect();
            assert!(bad.is_empty(), "{place}: {bad:#?}");
            // It goes on without a repair, and no write is seen in a snapshot.
            let mut dice = Dice::new(n * 8 + seed);
            let i = open(&left, true, false).unwrap();
            for _ in 0..20 {
                scribble(&i, &mut is.now, &mut dice);
            }
            i.close().unwrap();
            drop(i);
            assert!(whole(&left) == is, "{place}: it was damaged by its use");
            check(&left, Fix::All).0.unwrap();
            clean(&left, &place);
            assert!(whole(&left) == is, "{place}: it was damaged by the repair");
        }
    }
}

/// An image with two snapshots and changes after them.
pub(super) fn used(shape: Shape) -> Vec<u8> {
    let mut dice = Dice::new(shape.size);
    let m = Arc::new(Memory::from_vec(&blank(shape)));
    let i = open(&m, true, false).unwrap();
    let mut model = vec![0; shape.size as usize];
    for name in ["one", "two"] {
        for _ in 0..8 {
            scribble(&i, &mut model, &mut dice);
        }
        i.snapshot_create(name, 1, 2).unwrap();
    }
    for _ in 0..5 {
        scribble(&i, &mut model, &mut dice);
    }
    i.close().unwrap();
    m.to_vec()
}

#[test]
fn a_new_size_cut_at_every_write() {
    for shape in [SHAPES[0], SHAPES[4]] {
        let base = used(shape);
        for size in [512, shape.size / 3 / 512 * 512, shape.size / 512 * 512 + 512, shape.size / 512 * 1024 + 1536] {
            at_every_write(&base, &format!("{size} from {shape:?}"), &|i| i.resize(size, Preallocation::Off));
        }
        at_every_write(&base, &format!("set apart from {shape:?}"), &|i| i.resize(shape.size / 512 * 1024, Preallocation::Metadata));
    }
}

/// A backup that trusts a bitmap copies what it says. So after a cut, one that says that it can be trusted has every change since it was begun.
#[test]
fn bitmaps_cut_at_every_write() {
    const GRAIN: u64 = 2048;
    for shape in [SHAPES[0], SHAPES[4]] {
        let m = Arc::new(Memory::from_vec(&used(shape)));
        let i = open(&m, true, false).unwrap();
        i.bitmap_change("b", &Change::Add { granularity: Some(GRAIN) }).unwrap();
        i.close().unwrap();
        drop(i);
        let base = m.to_vec();
        let was = whole(&m).now;
        let places: Vec<u64> = (0..shape.size.div_ceil(GRAIN)).map(|n| n * GRAIN).collect();
        let writes = |i: &Image| {
            i.write(3000, &[0xa5; 5000])?;
            i.flush()?;
            i.zero(shape.size / 2, 9000, crate::node::Zeros::default())?;
            i.bitmap_change("c", &Change::Add { granularity: None })?;
            i.write(shape.size - 700, &[0x5a; 700])?;
            i.snapshot_apply("one")?;
            i.close()
        };
        for n in 0.. {
            let mut done = false;
            for seed in 0..6 {
                let m = Arc::new(Memory::from_vec(&base));
                let i = open(&m, true, false).unwrap();
                m.fail_at(m.calls() + n);
                done = writes(&i).is_ok();
                let left = Arc::new(m.cut(seed));
                let what = format!("{shape:?}, call {n}, cut {seed}");
                let is = whole(&left).now;
                let i = open(&left, false, false).unwrap();
                let Some(b) = i.bitmaps().unwrap().into_iter().find(|b| b.name == "b") else { panic!("{what}: it was lost") };
                if !b.in_use {
                    let says = i.bitmap_read("b", &places).unwrap();
                    for (at, says) in places.iter().zip(says) {
                        let part = *at as usize..((at + GRAIN) as usize).min(was.len());
                        assert!(says || was[part.clone()] == is[part], "{what}: a change at {at} is not in the bitmap");
                    }
                }
                assert!(!done || !b.in_use, "{what}: nobody can use it any more");
                check(&left, Fix::All).0.unwrap();
                clean(&left, &what);
            }
            if done {
                break;
            }
        }
    }
}

/// The repair of an image whose refcounts are lost, and of others that are damaged, with the power cut at each write. What a guest reads is never changed.
#[test]
fn repairs_cut_at_every_write() {
    for shape in [SHAPES[0], SHAPES[3]] {
        let cluster = 1usize << shape.cluster_bits;
        let base = used(shape);
        let was = whole(&Arc::new(Memory::from_vec(&base)));
        for (name, at, len) in [("the block", 2 * cluster, cluster), ("the table", cluster, cluster), ("half a block", 2 * cluster + cluster / 2, cluster / 2)] {
            let mut bad = base.clone();
            bad[at..at + len].fill(0);
            for n in 0.. {
                let mut done = false;
                for seed in 0..6 {
                    let m = Arc::new(Memory::from_vec(&bad));
                    let i = open(&m, true, true).unwrap();
                    m.fail_at(m.calls() + n);
                    done = i.check(Fix::All, &mut |_| ()).and_then(|r| i.close().map(|()| r)).is_ok_and(|r| r.check_errors == 0);
                    let left = Arc::new(m.cut(seed));
                    let what = format!("{name} of {shape:?}, call {n}, cut {seed}");
                    assert!(whole(&left) == was, "{what}: the repair changed what is read");
                    if done {
                        clean(&left, &what);
                    }
                    check(&left, Fix::All).0.unwrap();
                    clean(&left, &what);
                    assert!(whole(&left) == was, "{what}: the second repair changed what is read");
                }
                if done {
                    break;
                }
            }
        }
    }
}

#[test]
fn snapshots_cut_at_every_write() {
    for shape in [SHAPES[0], SHAPES[1], SHAPES[4]] {
        let base = used(shape);
        let name = |what: &str| format!("{what} {shape:?}");
        at_every_write(&base, &name("create"), &|i| i.snapshot_create("three", 3, 4));
        at_every_write(&base, &name("apply"), &|i| i.snapshot_apply("one"));
        at_every_write(&base, &name("delete the first"), &|i| i.snapshot_delete("1", "one"));
        at_every_write(&base, &name("delete the last"), &|i| i.snapshot_delete("2", "two"));
    }
}
