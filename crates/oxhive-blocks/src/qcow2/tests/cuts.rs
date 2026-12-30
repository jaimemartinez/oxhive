// Own
//! The power goes at every write, and what the drive may have then is looked at.

use super::*;
use crate::node::{Preallocation, Zeros};
use crate::qcow2::bitmaps::Change;
use crate::Error;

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

type Way = (&'static str, fn(&Arc<Image>) -> Result<()>);

/// Every way in which what a disk reads as can change.
const WAYS: [Way; 13] = [
    ("nothing", |_| Ok(())),
    ("write", |i| i.write(3000, &[0xa5; 5000])),
    ("write_through", |i| i.write_through(3000, &[0xa5; 700])),
    ("compress", |i| i.write_compressed(0, &vec![0xa5; i.cluster_size().unwrap() as usize])),
    ("zero", |i| i.zero(1000, 40_000, Zeros::default())),
    ("zero_unmap", |i| i.zero(0, 65536, Zeros { unmap: true, fast: false })),
    ("discard", |i| i.discard(0, 65536)),
    ("shorter", |i| i.resize(30_208, Preallocation::Off)),
    ("longer", |i| i.resize(i.len() / 512 * 512 + 70_144, Preallocation::Metadata)),
    ("back_to_a_snapshot", |i| i.snapshot_apply("one")),
    ("empty", |i| i.empty()),
    ("commit", |i| {
        use crate::jobs::{Commit, Free, commit};
        let above = Shape { version: 3, cluster_bits: 12, order: 4, extended: false, lazy: false, size: i.len() };
        let base: Arc<dyn Node> = i.clone();
        let how = Open { write: true, check: false, cache: 1 << 20, unmap: true };
        let top = Image::open(Arc::new(Memory::from_vec(&blank(above))), how, &|_| Ok(Parts { backing: Some(base.clone()), ..Parts::default() }))?;
        top.write(5000, &[0xc3; 9000])?;
        commit(&Commit { top: &(Arc::new(top) as Arc<dyn Node>), base: &base, workers: 1, empty: false }, &Free).map(drop)
    }),
    ("nbd", |i| {
        use crate::nbd::{client, export, server, stream};
        let s = server::Server::new(server::Limits::default(), None, |_| ())?;
        s.add(export::Export::new(export::Setup::new("n", i.clone()))?)?;
        let (ours, theirs) = stream::pair()?;
        s.attend(theirs);
        let wish = client::Wish { export: "n", time: Some(std::time::Duration::from_secs(20)), ..client::Wish::default() };
        let done = client::Client::new(ours, &wish).is_ok_and(|c| {
            let done = c.write(7000, &[0x3c; 3000], 0).is_ok();
            c.leave();
            done
        });
        s.stop();
        if done { Ok(()) } else { Err(Error::code(crate::error::code::EIO)) }
    }),
];

/// Until something changes, a bitmap says that it can be trusted, and it can. From then on it says that it cannot, before the drive has anything of the change,
/// whatever the way. With OXHIVE_LEAVE, a folder, what each cut left stays there, for another program to say the same of it (tests/bitmaps-cross.sh).
#[test]
fn a_bitmap_is_marked_before_any_change_reaches_the_drive() {
    const GRAIN: u64 = 2048;
    let leave = std::env::var("OXHIVE_LEAVE").ok();
    for (k, shape) in [SHAPES[0], SHAPES[3], SHAPES[4]].into_iter().enumerate() {
        let m = Arc::new(Memory::from_vec(&used(shape)));
        let i = open(&m, true, false).unwrap();
        i.bitmap_change("b", &Change::Add { granularity: Some(GRAIN) }).unwrap();
        i.close().unwrap();
        drop(i);
        let (base, was) = (m.to_vec(), whole(&m).now);
        for (name, way) in WAYS {
            let (mut trusted, mut marked) = (0, 0);
            for n in 0.. {
                let mut done = false;
                for seed in 0..6 {
                    let m = Arc::new(Memory::from_vec(&base));
                    let i = Arc::new(open(&m, true, false).unwrap());
                    m.fail_at(m.calls() + n);
                    // It is never closed: the machine dies.
                    done = way(&i).and_then(|()| i.flush()).is_ok();
                    let left = Arc::new(m.cut(seed));
                    let what = format!("{shape:?}, {name}, call {n}, cut {seed}");
                    let i = open(&left, false, false).unwrap();
                    let Some(b) = i.bitmaps().unwrap().into_iter().find(|b| b.name == "b") else { panic!("{what}: it was lost") };
                    *if b.in_use { &mut marked } else { &mut trusted } += 1;
                    if !b.in_use {
                        let is = read(&i);
                        let mut was = was.clone();
                        was.resize(is.len(), 0);
                        let places: Vec<u64> = (0..i.len().div_ceil(GRAIN)).map(|n| n * GRAIN).collect();
                        let says = i.bitmap_read("b", &places).unwrap();
                        for (at, says) in places.iter().zip(says) {
                            let part = *at as usize..((at + GRAIN) as usize).min(is.len());
                            assert!(says || was[part.clone()] == is[part], "{what}: a change at {at} is not in the bitmap");
                        }
                    }
                    if let Some(folder) = &leave {
                        let says = if b.in_use { "marked" } else { "trusted" };
                        std::fs::write(format!("{folder}/{says}-{name}-{k}-{n}-{seed}.qcow2"), left.to_vec()).unwrap();
                    }
                }
                if done {
                    break;
                }
            }
            assert!(trusted > 0, "{shape:?}, {name}: opening it was enough to lose it");
            assert_eq!(marked > 0, name != "nothing", "{shape:?}, {name}");
        }
    }
}

/// What each bitmap says of each `GRAIN` of the disk, by name; `None`: that it cannot be trusted.
fn bitmaps_of(m: &Arc<Memory>, grain: u64) -> Vec<(String, Option<Vec<bool>>)> {
    let i = open(m, false, false).unwrap();
    let places: Vec<u64> = (0..i.len().div_ceil(grain)).map(|n| n * grain).collect();
    i.bitmaps().unwrap().into_iter().map(|b| (b.name.clone(), (!b.in_use).then(|| i.bitmap_read(&b.name, &places).unwrap()))).collect()
}

/// Where each bitmap has its table, by name.
fn tables_of(m: &Arc<Memory>) -> Vec<(String, u64)> {
    crate::qcow2::bitmaps::tables(&open(m, false, false).unwrap().header(), &**m).unwrap()
}

/// In one closing, some bitmaps have changed and others have not, and these stay where they are. The power goes at every write: none is taken as good that is
/// not, none that was not in use is lost, and no place has two owners. With OXHIVE_LEAVE, a folder, what each cut left stays there with what is right for it
/// beside, for another program to read it (tests/bitmaps-stay.sh).
#[test]
fn bitmaps_that_did_not_change_stay_in_their_place() {
    const GRAIN: u64 = 2048;
    let leave = std::env::var("OXHIVE_LEAVE").ok();
    // The coarse one has already what is written now, and the fine one has not.
    type Way = fn(&Arc<Image>) -> Result<()>;
    let ways: [(&str, &[&str], Way); 5] = [
        ("one", &["fine"], |i| i.write(14_400, &[0xc3; 100])),
        ("both", &["fine", "coarse"], |i| i.write(40_000, &[0xc3; 5000])),
        ("none", &[], |i| i.write(10_300, &[0xc3; 100])),
        ("many", &["fine", "coarse"], |i| (0..12).try_for_each(|n| i.write(20_000 + n * 3000, &[n as u8 | 1; 700]))),
        ("kept_and_more", &["fine", "coarse"], |i| i.write(40_000, &[0xc3; 5000]).and_then(|()| i.flush()).and_then(|()| i.write(60_000, &[0x3c; 900]))),
    ];
    for (k, shape) in [SHAPES[0], SHAPES[3], SHAPES[4]].into_iter().enumerate() {
        let m = Arc::new(Memory::from_vec(&used(shape)));
        let i = open(&m, true, false).unwrap();
        for (name, grain) in [("still", 4096), ("coarse", 8192), ("fine", GRAIN), ("asleep", GRAIN)] {
            i.bitmap_change(name, &Change::Add { granularity: Some(grain) }).unwrap();
        }
        i.write(10_300, &[0x5a; 200]).unwrap();
        i.write(30_000, &[0x5a; 20]).unwrap();
        i.bitmap_change("still", &Change::Disable).unwrap();
        i.bitmap_change("asleep", &Change::Disable).unwrap();
        i.close().unwrap();
        drop(i);
        clean(&m, "the beginning");
        let (base, before, at, data) = (m.to_vec(), bitmaps_of(&m, GRAIN), tables_of(&m), whole(&m).now);
        assert!(before.len() == 4 && before.iter().all(|b| b.1.as_ref().is_some_and(|b| b.contains(&true))));
        for (name, changed, way) in ways {
            // What is right after all of it.
            let m = Arc::new(Memory::from_vec(&base));
            let i = Arc::new(open(&m, true, false).unwrap());
            way(&i).and_then(|()| i.close()).unwrap();
            drop(i);
            clean(&m, name);
            let after = bitmaps_of(&m, GRAIN);
            for ((who, was), (_, is)) in at.iter().zip(tables_of(&m)) {
                assert_eq!(*was != is, changed.contains(&who.as_str()), "{shape:?}, {name}: the place of {who}");
            }
            for n in 0.. {
                let mut done = false;
                for seed in 0..6 {
                    let m = Arc::new(Memory::from_vec(&base));
                    let i = Arc::new(open(&m, true, false).unwrap());
                    m.fail_at(m.calls() + n);
                    done = way(&i).and_then(|()| i.close()).is_ok();
                    drop(i);
                    let left = Arc::new(m.cut(seed));
                    let what = format!("{shape:?}, {name}, call {n}, cut {seed}");
                    let is = bitmaps_of(&left, GRAIN);
                    assert_eq!(is.len(), 4, "{what}: one was lost");
                    let now = whole(&left).now;
                    for (j, (who, says)) in is.iter().enumerate() {
                        assert_eq!(*who, before[j].0, "{what}");
                        if ["still", "asleep"].contains(&who.as_str()) {
                            assert!(*says == before[j].1, "{what}: {who} did not have to change");
                        }
                        let Some(says) = says else { continue };
                        assert!(Some(says) == before[j].1.as_ref() || Some(says) == after[j].1.as_ref(), "{what}: {who} is neither as before nor as after");
                        for (g, says) in says.iter().enumerate().filter(|_| ["fine", "coarse"].contains(&who.as_str())) {
                            let part = g * GRAIN as usize..((g + 1) * GRAIN as usize).min(now.len());
                            assert!(*says || now[part.clone()] == data[part], "{what}: {who} is trusted and has not the change at {g}");
                        }
                    }
                    if done {
                        assert!(is == after, "{what}: it ended, and something is not as it should");
                        clean(&left, &what);
                    }
                    // Nothing has two owners, and what has none is only room, which a repair gives back.
                    let (r, said) = check(&left, Fix::No);
                    r.unwrap();
                    let bad: Vec<_> = said.iter().filter(|s| !s.starts_with("Leaked ") && !s.starts_with("ERROR OFLAG_COPIED ")).collect();
                    assert!(bad.is_empty() || shape.lazy, "{what}: {bad:#?}");
                    if let Some(folder) = &leave {
                        let name = format!("{folder}/{name}-{k}-{n}-{seed}");
                        std::fs::write(format!("{name}.qcow2"), left.to_vec()).unwrap();
                        let line = |(who, says): &(String, Option<Vec<bool>>)| {
                            let says = says.as_ref().map(|b| b.iter().map(|&b| if b { '1' } else { '0' }).collect());
                            format!("{who} {}\n", says.unwrap_or_else(|| "marked".to_string()))
                        };
                        std::fs::write(format!("{name}.txt"), is.iter().map(line).collect::<String>()).unwrap();
                    }
                    check(&left, Fix::All).0.unwrap();
                    clean(&left, &what);
                    assert!(bitmaps_of(&left, GRAIN) == is, "{what}: the repair changed them");
                }
                if done {
                    break;
                }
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

/// One write, one flush or one discard fails and the next ones do not. What nobody knows whether it is on the drive is not let go, so nothing is ever used twice,
/// and a flush that failed is told.
#[test]
fn a_fault_that_goes_away_costs_only_room() {
    let more: [Way; 6] = [
        ("add_a_bitmap", |i| i.bitmap_change("c", &Change::Add { granularity: None })),
        ("remove_a_bitmap", |i| i.bitmap_change("b", &Change::Remove)),
        ("merge", |i| i.write(0, &[1; 9000]).and_then(|()| i.bitmap_change("d", &Change::Merge("b".into())))),
        ("make_a_snapshot", |i| i.snapshot_create("three", 1, 2)),
        ("delete_a_snapshot", |i| i.snapshot_delete("1", "one")),
        ("older", |i| i.amend(&crate::qcow2::Change { version: Some(2), ..Default::default() }, &mut |_, _| ())),
    ];
    for shape in [SHAPES[0], SHAPES[4]] {
        let m = Arc::new(Memory::from_vec(&used(shape)));
        let i = open(&m, true, false).unwrap();
        for name in ["b", "d"] {
            i.bitmap_change(name, &Change::Add { granularity: Some(2048) }).unwrap();
        }
        i.close().unwrap();
        drop(i);
        let base = m.to_vec();
        for (name, way) in WAYS.into_iter().chain(more) {
            if name == "older" && shape.extended {
                continue;
            }
            for n in 0.. {
                let m = Arc::new(Memory::from_vec(&base));
                let i = Arc::new(open(&m, true, false).unwrap());
                let at = m.calls() + n;
                m.fail_once(at);
                let what = format!("{shape:?}, {name}, call {n}");
                let mut told = way(&i).is_err();
                // Whoever uses it goes on, if it lets them.
                told |= i.write(20_000, &[0x77; 6000]).is_err();
                told |= i.flush().is_err();
                told |= i.close().is_err();
                assert!(told || !m.unkept(), "{what}: a flush failed and nobody was told");
                for seed in 0..4 {
                    let left = Arc::new(m.cut(seed));
                    let (report, said) = check(&left, Fix::No);
                    let report = report.unwrap_or_else(|e| panic!("{what}, cut {seed}: {e}"));
                    assert_eq!((report.corruptions, report.check_errors), (0, 0), "{what}, cut {seed}: {said:#?}");
                }
                if m.calls() <= at {
                    break;
                }
            }
        }
    }
}

/// After a commit the image is emptied, and something fails at each moment of it, once or from there on. What a guest reads is the same, and the image is
/// right: nothing but room is lost, and at the moments that are before the first change not even that.
#[test]
fn faults_while_it_is_emptied() {
    const BEFORE: [&str; 4] = ["l1_update", "empty_image_prepare", "reftable_update", "refblock_alloc"];
    const ALL: [&str; 9] = ["l1_update", "empty_image_prepare", "reftable_update", "refblock_alloc", "l2_load", "l2_update", "refblock_load", "refblock_update_part", "cluster_free"];
    for shape in [SHAPES[0], SHAPES[4], SHAPES[5]] {
        let mut dice = Dice::new(7);
        let m = Arc::new(Memory::from_vec(&blank(shape)));
        let i = open(&m, true, false).unwrap();
        let mut model = vec![0; shape.size as usize];
        for _ in 0..20 {
            scribble(&i, &mut model, &mut dice);
        }
        i.close().unwrap();
        drop(i);
        for (kind, top) in [("alone", m.to_vec()), ("with snapshots", used(shape))] {
            let now = whole(&Arc::new(Memory::from_vec(&top)));
            // What is behind has all of it already.
            let behind: Arc<dyn Node> = Arc::new(crate::raw::Raw::new(Arc::new(Memory::from_vec(&now.now)), false).unwrap());
            let over = |file: Arc<dyn crate::bytes::Bytes>, write| {
                Image::open(file, Open { write, check: false, cache: 1 << 20, unmap: true }, &|_| Ok(Parts { backing: Some(behind.clone()), ..Parts::default() }))
            };
            let look = |m: &Arc<Memory>, what: &str, room: bool| {
                same(&read(&over(m.clone(), false).unwrap()), &now.now, what);
                let (r, said) = check(m, Fix::No);
                let r = r.unwrap_or_else(|e| panic!("{what}: {e}"));
                assert!(r.corruptions + r.check_errors == 0 && (room || r.leaks == 0), "{what}: {said:#?}");
            };
            for once in ["on", "off"] {
                for event in ALL {
                    let m = Arc::new(Memory::from_vec(&top));
                    let mut o = crate::options::Flat::new();
                    for (k, v) in [("inject-error.0.event", event), ("inject-error.0.once", once)] {
                        o.set(k, v);
                    }
                    let i = over(Arc::new(crate::debug::Debug::new(m.clone(), &mut o).unwrap()), true);
                    let what = format!("{shape:?} {kind}, {event}, once {once}");
                    let Ok(i) = i else {
                        look(&m, &what, false);
                        continue;
                    };
                    let done = i.empty();
                    let _ = i.close();
                    assert!(done.is_err() || !BEFORE.contains(&event), "{what}: nobody was told");
                    // What cannot be freed any more is only told, as the original does.
                    look(&m, &what, !BEFORE.contains(&event));
                }
            }
            for n in 0.. {
                let m = Arc::new(Memory::from_vec(&top));
                let i = over(m.clone(), true).unwrap();
                let at = m.calls() + n;
                m.fail_once(at);
                let told = i.empty().is_err() | i.close().is_err();
                let what = format!("{shape:?} {kind}, call {n}");
                assert!(told || !m.unkept(), "{what}: a flush failed and nobody was told");
                for seed in 0..4 {
                    look(&Arc::new(m.cut(seed)), &format!("{what}, cut {seed}"), true);
                }
                if m.calls() <= at {
                    assert!(!told, "{what}");
                    break;
                }
            }
        }
    }
}
