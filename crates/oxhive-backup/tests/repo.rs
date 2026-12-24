//! Rules of every repository. `encrypted.rs` runs these same tests with encryption.

pub mod common;

use anyhow::{Result, bail};
use common::*;
use oxhive_backup::{CHUNK, Reader, Repo, Selection, Source};
use std::fs;
use std::sync::Arc;

#[test]
fn restores_exactly_and_stores_only_what_changes() {
    let (d, mut data) = (Dir::new("dedup"), noise(4, 1));
    let r = open(&d.0);
    data[CHUNK..2 * CHUNK].fill(0);
    data.extend_from_slice(&[7; 1234]); // it does not end on a chunk boundary
    let a = save(&r, &data);
    assert_eq!(r.read_all(&a.disks[0]).unwrap(), data);
    assert_eq!(save(&r, &data).added, 0, "the same data takes no extra space");
    data[3 * CHUNK + 5] ^= 1;
    let c = save(&r, &data);
    assert!(c.added > CHUNK as u64 / 2 && c.added < CHUNK as u64 * 3 / 2, "{}", c.added);
    assert_eq!(r.read_all(&c.disks[0]).unwrap(), data);
    let (list, bad) = open(&d.0).list().unwrap();
    assert_eq!((list.len(), bad.len()), (3, 0));
    assert!(list[0].verified.is_none(), "a new backup is not good until it is read back");
    assert_eq!(verify(&r, &c.id), 0);
}

#[test]
fn known_empty_areas_are_not_read() {
    let d = Dir::new("zeros");
    let r = open(&d.0);
    let c = CHUNK as u64;
    // The second range does not cover its chunk, so that one must be read.
    let zeros = vec![(0, 2 * c), (3 * c, 4 * c - 1)];
    let mut asked = vec![];
    let s = Source { name: "x".into(), size: 4 * c, zeros, read: Box::new(|at, b| { asked.push(at); b.fill(1); Ok(()) }) };
    assert_eq!(s.data(), 2 * c);
    let b = r.create(meta(), vec![s], &mut |_| Ok(())).unwrap();
    assert_eq!(asked, [2 * c, 3 * c]);
    let out = r.read_all(&b.disks[0]).unwrap();
    assert!(out[..2 * CHUNK].iter().all(|b| *b == 0) && out[2 * CHUNK..].iter().all(|b| *b == 1));
}

#[test]
fn any_damage_is_detected_and_the_next_backup_repairs_it() {
    let (d, data) = (Dir::new("damage"), noise(3, 2));
    let r = open(&d.0);
    let b = save(&r, &data);
    for path in d.chunks() {
        let original = fs::read(&path).unwrap();
        for case in 0..4 {
            match case {
                0 => flip(&path, 0),
                1 => flip(&path, original.len() / 2),
                2 => fs::write(&path, &original[..original.len() / 2]).unwrap(),
                _ => fs::remove_file(&path).unwrap(),
            }
            assert!(r.read_all(&b.disks[0]).is_err(), "damaged data must never be handed over");
            assert!(verify(&r, &b.id) > 0);
            assert!(r.list().unwrap().0[0].verified.as_ref().unwrap().damaged > 0);
            let again = save(&r, &data);
            assert_eq!(verify(&r, &b.id), 0, "case {case}: the old backup is whole again");
            r.delete(&again.id).unwrap();
            assert!(ENCRYPTED || fs::read(&path).unwrap() == original);
        }
    }
}

#[test]
fn remains_of_an_interrupted_backup_are_never_trusted() {
    let (d, data) = (Dir::new("interrupted"), noise(3, 3));
    let r = open(&d.0);
    let mut s = source(&data);
    let mut read = std::mem::replace(&mut s.read, Box::new(|_, _| Ok(())));
    s.read = Box::new(move |at, b| if at >= 2 * CHUNK as u64 { bail!("unplugged") } else { read(at, b) });
    assert!(r.create(meta(), vec![s], &mut |_| Ok(())).is_err());
    assert!(r.list().unwrap().0.is_empty());
    // As after a power cut: files with the right name and nothing useful inside.
    let left = d.chunks();
    assert_eq!(left.len(), 2);
    left.iter().for_each(|p| fs::write(p, b"").unwrap());
    let b = save(&r, &data);
    assert_eq!(r.read_all(&b.disks[0]).unwrap(), data);
}

#[test]
fn cancelling_leaves_no_backup() {
    let (d, data) = (Dir::new("cancel"), noise(3, 4));
    let r = open(&d.0);
    let mut stop = |done: u64| -> Result<()> { if done > CHUNK as u64 { bail!("cancelled") } else { Ok(()) } };
    assert!(r.create(meta(), vec![source(&data)], &mut stop).is_err());
    assert!(r.list().unwrap().0.is_empty());
    assert!(clean(&r) > 0);
    assert!(d.chunks().is_empty());
}

/// Another test that starts a program holds a copy of the lock for an instant, until that program begins.
fn clean(r: &Repo) -> u64 {
    for _ in 0..200 {
        if let Some(freed) = r.clean().unwrap() {
            return freed;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("the repository stays in use");
}

#[test]
fn cleaning_removes_only_what_nobody_uses() {
    let (d, one, two) = (Dir::new("clean"), noise(3, 5), noise(3, 6));
    let r = open(&d.0);
    let mixed = [&one[..CHUNK], &two[..]].concat();
    let (a, b) = (save(&r, &one), save(&r, &mixed));
    assert_eq!(clean(&r), 0);
    r.delete(&a.id).unwrap();
    assert!(clean(&r) >= 2 * CHUNK as u64);
    assert_eq!(r.read_all(&b.disks[0]).unwrap(), mixed);
    assert_eq!(verify(&r, &b.id), 0);
}

#[test]
fn an_unreadable_backup_stops_the_cleaning() {
    let (d, one, two) = (Dir::new("unreadable"), noise(2, 7), noise(2, 8));
    let r = open(&d.0);
    let (a, b) = (save(&r, &one), save(&r, &two));
    flip(&d.0.join("backups").join(format!("{}.json", a.id)), 200);
    let before = d.chunks().len();
    assert!(r.clean().is_err());
    assert_eq!(d.chunks().len(), before);
    let (good, bad) = r.list().unwrap();
    assert_eq!((good.len(), bad), (1, vec![a.id]));
    assert_eq!(good[0].backup.id, b.id);
}

#[test]
fn does_not_clean_while_in_use() {
    let (d, data) = (Dir::new("busy"), noise(2, 9));
    let r = open(&d.0);
    let other = open(&d.0);
    let mut tried = None;
    let b = r.create(meta(), vec![source(&data)], &mut |_| { tried = Some(other.clean()?); Ok(()) }).unwrap();
    assert_eq!(tried, Some(None));
    assert_eq!(verify(&r, &b.id), 0);
}

#[test]
fn rejects_ids_that_leave_the_repository() {
    let d = Dir::new("names");
    let r = open(&d.0);
    for id in ["../format", "a/b", "", "..", r"a\b"] {
        assert!(r.get(id).is_err() && r.delete(id).is_err() && r.verify(id, &mut |_| Ok(())).is_err(), "{id}");
    }
}

/// Two servers that share the folder, each with a machine 100, and several backups at once in each.
#[test]
fn backups_of_the_same_second_do_not_replace_each_other() {
    let d = Dir::new("same second");
    let repos = [open(&d.0), open(&d.0)];
    // So that only their records are new.
    save(&repos[0], b"same");
    let go = std::sync::Barrier::new(8);
    let made: Vec<String> = std::thread::scope(|s| {
        let all: Vec<_> = (0..8)
            .map(|n| {
                let (r, go) = (&repos[n % 2], &go);
                let one = move || {
                    go.wait();
                    save(r, b"same").id
                };
                s.spawn(move || (0..15).map(|_| one()).collect::<Vec<_>>())
            })
            .collect();
        all.into_iter().flat_map(|t| t.join().unwrap()).collect()
    });
    assert_eq!(made.iter().collect::<std::collections::HashSet<_>>().len(), made.len());
    let (list, bad) = repos[0].list().unwrap();
    assert_eq!((list.len(), bad.len()), (made.len() + 1, 0));
    assert_eq!(fs::read_dir(d.0.join("tmp")).unwrap().count(), 0);
}

fn soon() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()
}
const DAY: u64 = 86400;

#[test]
fn nobody_deletes_a_protected_backup() {
    let (d, data) = (Dir::new("protected"), noise(2, 20));
    let r = open(&d.0);
    let b = r.create_protected(meta(), vec![source(&data)], Some(30 * DAY), &mut |_| Ok(())).unwrap();
    // Neither here nor from another process that opens it.
    for r in [&r, &open(&d.0)] {
        assert!(error(r.delete(&b.id)).contains("protected for 30 days"));
    }
    assert_eq!(clean(&r), 0);
    assert_eq!(r.read_all(&b.disks[0]).unwrap(), data);
    // It can be put off, not brought forward, and not for ever.
    let until = r.guard(&b.id).unwrap().until.unwrap();
    for wrong in [until - 1, soon() + 5000 * DAY, 0] {
        assert!(r.protect(&b.id, wrong).is_err(), "{wrong}");
        assert_eq!(r.guard(&b.id).unwrap().until, Some(until));
    }
    r.protect(&b.id, until + DAY).unwrap();
    assert!(error(r.delete(&b.id)).contains("31 days"));
    assert!(r.protect("nothing", until).is_err());
    assert_eq!(r.list().unwrap().0[0].guard.until, Some(until + DAY));
    // Not even when its record is damaged, because who knows what is in it.
    flip(&d.0.join("backups").join(format!("{}.json", b.id)), 200);
    assert!(r.delete(&b.id).is_err());
    // And if what cannot be read is its protection, it counts as protected until it is set again.
    fs::write(d.0.join("guards").join(format!("{}.json", b.id)), b"").unwrap();
    assert!(error(r.delete(&b.id)).contains("cannot be read"));
    r.protect(&b.id, soon() + 1).unwrap();
    std::thread::sleep(std::time::Duration::from_secs(3));
    r.delete(&b.id).unwrap();
    assert!(fs::read_dir(d.0.join("guards")).unwrap().next().is_none(), "nothing is left for the next one with the same name");
}

#[test]
fn a_hold_is_beside_the_backups_and_goes_with_them() {
    let (d, e) = (Dir::new("hold"), Dir::new("hold-copy"));
    let r = open(&d.0);
    assert!(!r.is_held("m1").unwrap() && r.holds().unwrap().is_empty());
    r.hold("m1", &"files with another ending").unwrap();
    r.hold("m1", &"later").unwrap();
    r.hold("m2", &1).unwrap();
    // Any other server that opens it sees the same.
    let other = open(&d.0);
    assert!(other.is_held("m1").unwrap() && !other.is_held("m3").unwrap());
    assert_eq!(other.holds().unwrap()["m1"], Some("files with another ending".into()), "the first one stays");
    assert!(r.hold("../m1", &1).is_err() && r.is_held("../m1").is_err());
    // Cleaning leaves them, and the copies have them.
    clean(&r);
    let copy = open(&e.0);
    r.sync(&copy, &Selection::default(), &mut |_| Ok(())).unwrap();
    assert_eq!(copy.holds().unwrap(), r.holds().unwrap());
    // One that cannot be read counts too.
    fs::write(d.0.join("holds/m2.json"), b"").unwrap();
    assert!(r.is_held("m2").unwrap() && r.holds().unwrap()["m2"].is_none());
    other.release_hold("m1").unwrap();
    other.release_hold("m1").unwrap();
    assert!(!r.is_held("m1").unwrap() && r.is_held("m2").unwrap());
    // Without the drive nobody knows.
    fs::rename(&d.0, d.0.with_extension("away")).unwrap();
    let gone = (r.is_held("m1").is_err(), r.holds().is_err());
    fs::rename(d.0.with_extension("away"), &d.0).unwrap();
    assert_eq!(gone, (true, true));
}

#[test]
fn a_backup_in_use_is_not_deleted() {
    let (d, data) = (Dir::new("in-use"), noise(1, 21));
    let r = open(&d.0);
    let b = save(&r, &data);
    r.enter(&b.id, "machine 100").unwrap();
    r.enter(&b.id, "machine 101").unwrap();
    r.leave(&b.id, "machine 101").unwrap();
    assert!(error(r.delete(&b.id)).contains("in use by machine 100"));
    r.protect(&b.id, soon() + DAY).unwrap();
    r.leave(&b.id, "machine 100").unwrap();
    assert!(error(r.delete(&b.id)).contains("protected"), "leaving does not take the protection away");
    let c = save(&r, &data);
    r.enter(&c.id, "machine 100").unwrap();
    r.leave(&c.id, "machine 100").unwrap();
    r.leave(&c.id, "machine 100").unwrap();
    r.delete(&c.id).unwrap();
    assert!(r.enter(&c.id, "machine 100").is_err());
}

#[test]
fn says_how_much_would_be_freed() {
    let (d, one, two) = (Dir::new("would-free"), noise(4, 22), noise(3, 23));
    let r = open(&d.0);
    let (a, b) = (save(&r, &one), save(&r, &[&one[..2 * CHUNK], &two[..]].concat()));
    let of = |ids: &[&str]| r.would_free(&ids.iter().map(|s| s.to_string()).collect()).unwrap();
    let (first, both) = (of(&[&a.id]), of(&[&a.id, &b.id]));
    assert_eq!(of(&[]), 0);
    r.delete(&a.id).unwrap();
    assert_eq!(clean(&r), first);
    r.delete(&b.id).unwrap();
    assert_eq!(clean(&r), both - first);
}

#[test]
fn a_repository_of_an_earlier_version_can_protect() {
    let (d, data) = (Dir::new("earlier"), noise(1, 24));
    let r = open(&d.0);
    let b = save(&r, &data);
    fs::remove_dir(d.0.join("guards")).unwrap();
    assert!(r.list().unwrap().0[0].guard.reason().is_none());
    clean(&r);
    r.protect(&b.id, soon() + DAY).unwrap();
    assert!(r.delete(&b.id).is_err());
}

#[test]
fn reads_any_part_and_checks_it() {
    let (d, mut data) = (Dir::new("reader"), noise(6, 90));
    data.truncate(5 * CHUNK + 777);
    data[CHUNK..3 * CHUNK].fill(0);
    let repo = Arc::new(open(&d.0));
    let b = save(&repo, &data);
    let r = Reader::open(&repo, &b, "disk-0").unwrap();
    assert_eq!(r.zeros(), [(CHUNK as u64, 3 * CHUNK as u64)]);
    for (at, len) in [(0, 1), (CHUNK - 5, 10), (CHUNK / 2, 3 * CHUNK), (5 * CHUNK, 777), (0, data.len()), (data.len(), 0)] {
        let mut buf = vec![7; len];
        r.read(at as u64, &mut buf).unwrap();
        assert!(buf == data[at..at + len], "{at} {len}");
    }
    assert!(r.read(data.len() as u64, &mut [0]).is_err() && r.read(u64::MAX, &mut [0; 2]).is_err());
    // Nobody takes away what is being read.
    assert!(repo.clean().unwrap().is_none());
    drop(r);
    // What is damaged is never handed over.
    d.chunks().iter().for_each(|f| flip(f, 40));
    if let Ok(r) = Reader::open(&repo, &b, "disk-0") {
        assert!(r.read(0, &mut [0; 10]).is_err());
    }
}

/// Not a test: the process that the next one kills. It makes backups until then.
#[test]
#[ignore = "only run by the one that kills it"]
fn child_that_writes() {
    let Some(dir) = std::env::var_os("OXHIVE_TEST_KILLED") else { return };
    let r = open(std::path::Path::new(&dir));
    for seed in 0..u64::MAX {
        let b = save(&r, &noise(6, 1000 + seed % 5));
        verify(&r, &b.id);
        if seed % 3 == 2 {
            r.delete(&b.id).unwrap();
            r.clean().unwrap();
        }
    }
}

#[test]
fn killed_at_any_moment_it_loses_nothing_finished() {
    let (d, data) = (Dir::new("killed"), noise(6, 1000));
    let first = save(&open(&d.0), &data);
    let name = concat!(module_path!(), "::child_that_writes");
    let name = name.split_once("::").unwrap().1;
    let (mut unfinished, mut most, mut turn, start) = (0, 0, 0u64, std::time::Instant::now());
    let work = || d.chunks().len() + std::fs::read_dir(d.0.join("tmp")).unwrap().count();
    // Until some died with a backup made, however slow this is.
    while turn < 25 || most < 2 && start.elapsed().as_secs() < 300 {
        turn += 1;
        let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
        cmd.args([name, "--exact", "--ignored"]).env("OXHIVE_TEST_KILLED", &d.0).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        let mut child = cmd.spawn().unwrap();
        // It starts to count when it starts to write.
        let before = work();
        for _ in 0..3000 {
            if work() != before {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        // Each time further.
        std::thread::sleep(std::time::Duration::from_millis(turn * 11));
        child.kill().unwrap();
        assert!(!child.wait().unwrap().success(), "it was still writing");
        let r = open(&d.0);
        let (all, bad) = r.list().unwrap();
        assert!(bad.is_empty(), "turn {turn}: {bad:?}");
        assert_eq!(r.read_all(&first.disks[0]).unwrap(), data, "turn {turn}");
        most = most.max(all.len());
        for l in all {
            unfinished += usize::from(l.verified.is_none());
            // Everything that is listed is whole, whether or not there was time to read it back.
            assert_eq!(verify(&r, &l.backup.id), 0, "turn {turn}");
            if l.backup.id != first.id {
                r.delete(&l.backup.id).unwrap();
            }
        }
    }
    println!("{turn} deaths, {most} backups at most, {unfinished} seen without verifying");
    assert!(most > 1, "it had time to make some");
    // What was left halfway is freed, and nothing else.
    let r = open(&d.0);
    clean(&r);
    for l in r.list().unwrap().0 {
        assert_eq!(verify(&r, &l.backup.id), 0);
    }
}

#[test]
fn two_writers_and_a_cleaner_do_not_hurt_each_other() {
    let d = Dir::new("two");
    drop(open(&d.0));
    let made: Vec<(String, Vec<u8>)> = std::thread::scope(|s| {
        let writer = |own: u64| {
            let dir = &d.0;
            move || {
                let r = open(dir);
                // Half of it is the same in both.
                (0..6).map(|n| { let mut v = noise(3, 50 + n); v.extend(noise(3, own * 100 + n)); (save(&r, &v).id, v) }).collect::<Vec<_>>()
            }
        };
        let (a, b) = (s.spawn(writer(1)), s.spawn(writer(2)));
        let cleaner = s.spawn(|| {
            let r = open(&d.0);
            for _ in 0..40 {
                // It is refused while somebody writes; what matters is that it never takes anything.
                let _ = r.clean();
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        });
        cleaner.join().unwrap();
        a.join().unwrap().into_iter().chain(b.join().unwrap()).collect()
    });
    let r = open(&d.0);
    clean(&r);
    assert_eq!((made.len(), r.list().unwrap().0.len()), (12, 12));
    for (id, data) in &made {
        assert_eq!(&r.read_all(&r.get(id).unwrap().disks[0]).unwrap(), data);
    }
}

/// `OXHIVE_TEST_SMALL` is an empty folder in a file system of about 40 MiB.
#[test]
#[ignore = "needs a small file system"]
fn a_full_drive_loses_nothing() {
    let small = std::path::PathBuf::from(std::env::var_os("OXHIVE_TEST_SMALL").expect("OXHIVE_TEST_SMALL"));
    let dir = small.join(module_path!().replace("::", "-"));
    let (r, data) = (open(&dir), noise(10, 1));
    let good = save(&r, &data);
    let big = noise(60, 2);
    for _ in 0..3 {
        let e = error(r.create(meta(), vec![source(&big)], &mut |_| Ok(())));
        println!("{e}");
        let (all, bad) = r.list().unwrap();
        assert_eq!((all.len(), bad.len(), verify(&r, &good.id)), (1, 0, 0));
    }
    // What the failed ones left is freed even with the drive full, and there is room again.
    clean(&r);
    let next = save(&r, &noise(10, 3));
    assert_eq!((verify(&r, &good.id), verify(&r, &next.id)), (0, 0));
    fs::remove_dir_all(dir).unwrap();
}

/// To compare versions: many small backups, one after another.
#[test]
#[ignore = "only measures"]
fn speed() {
    let d = Dir::new("speed");
    let (r, start) = (open(&d.0), std::time::Instant::now());
    for i in 0..60 {
        let b = save(&r, &noise(6, 3000 + i));
        verify(&r, &b.id);
    }
    println!("{:.1} ms for each backup of 6 MiB, read back", start.elapsed().as_secs_f64() * 1000.0 / 60.0);
}
