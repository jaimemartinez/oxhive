//! Copies to another repository.

mod common;

use anyhow::{Result, bail};
use common::*;
use oxhive_backup::{Backup, CHUNK, Meta, Repo, Selection, Step, Synced};
use std::fs;
use std::path::PathBuf;

fn sync(a: &Repo, b: &Repo) -> Synced {
    let s = a.sync(b, &Selection { decrypt: true, ..Default::default() }, &mut |_| Ok(())).unwrap();
    assert!(s.failed.is_empty(), "{:?}", s.failed);
    s
}

fn save_as(r: &Repo, owner: &str, data: &[u8]) -> Backup {
    r.create(Meta { owner: owner.into(), ..meta() }, vec![source(data)], &mut |_| Ok(())).unwrap()
}

/// Every combination: neither encrypted, one of them, or both with different keys.
fn pairs(name: &str, test: impl Fn(&Dir, Repo, &Dir, Repo)) {
    for (i, (x, y)) in [(false, false), (false, true), (true, false), (true, true)].into_iter().enumerate() {
        let (a, b) = (Dir::new(&format!("{name}-{i}-a")), Dir::new(&format!("{name}-{i}-b")));
        let make = |d: &Dir, enc, pass| if enc { encrypted(&d.0, pass) } else { Repo::open(&d.0).unwrap() };
        let (ra, rb) = (make(&a, x, "a"), make(&b, y, "b"));
        test(&a, ra, &b, rb);
    }
}

fn record(d: &Dir, id: &str) -> PathBuf {
    d.0.join("backups").join(format!("{id}.json"))
}

#[test]
fn copies_only_what_is_missing_and_never_deletes() {
    pairs("sync", |da, a, db, b| {
        let mut data = noise(4, 40);
        data[CHUNK..2 * CHUNK].fill(0);
        data.extend_from_slice(&[7; 1234]);
        let first = save(&a, &data);
        let s = sync(&a, &b);
        let copy = &s.copied[0];
        assert_eq!((s.copied.len(), copy.created, &copy.meta.label), (1, first.created, &first.meta.label));
        assert_eq!(b.read_all(&copy.disks[0]).unwrap(), data);
        assert!(b.list().unwrap().0[0].verified.is_none(), "a copy is not good until it is read back");
        assert_eq!(verify(&b, &copy.id), 0);
        let again = sync(&a, &b);
        assert_eq!((again.copied.len(), again.already, again.added), (0, 1, 0));

        data[3 * CHUNK] ^= 1;
        let old: Vec<_> = da.chunks().into_iter().filter(|p| fs::metadata(p).unwrap().len() > CHUNK as u64 / 2).collect();
        save(&a, &data);
        // What is already there is not even read in the source: with it damaged, this works too.
        assert_eq!(old.len(), 3);
        old.iter().for_each(|p| flip(p, 100));
        let s = sync(&a, &b);
        assert!(s.added > CHUNK as u64 / 2 && s.added < CHUNK as u64 * 3 / 2, "{}", s.added);
        assert_eq!(b.read_all(&s.copied[0].disks[0]).unwrap(), data);

        for l in a.list().unwrap().0 {
            a.delete(&l.backup.id).unwrap();
        }
        cleaned(&a);
        assert_eq!(sync(&a, &b).already, 0);
        let (good, bad) = b.list().unwrap();
        assert_eq!((good.len(), bad.len()), (2, 0));
        assert!(good.iter().all(|l| verify(&b, &l.backup.id) == 0));
        assert_eq!(cleaned(&b), 0);
        assert!(!db.chunks().is_empty());
    });
}

#[test]
fn can_be_interrupted_at_every_step() {
    let data = noise(4, 41);
    pairs("steps", |_, a, db, b| {
        save(&a, &data[..3 * CHUNK]);
        save(&a, &data);
        let mut steps = 0;
        let what = Selection { decrypt: true, ..Default::default() };
        for stop in 0.. {
            let mut n = 0;
            let r = a.sync(&b, &what, &mut |_: Step| -> Result<()> {
                n += 1;
                if n > stop { bail!("interrupted") } else { Ok(()) }
            });
            let (good, bad) = b.list().unwrap();
            assert!(bad.is_empty());
            assert!(good.iter().all(|l| verify(&b, &l.backup.id) == 0), "what is there is whole");
            if r.is_ok() {
                assert_eq!(good.len(), 2);
                break;
            }
            assert!(good.len() < 2);
            steps += 1;
            // As after a power cut: the remains have the right name and rubbish inside.
            if good.is_empty() && stop % 2 == 0 && let Some(p) = db.chunks().first() {
                fs::write(p, b"").unwrap();
            }
        }
        assert!(steps >= 5, "{steps}");
        assert_eq!(cleaned(&b), 0);
    });
}

#[test]
fn what_a_copy_left_halfway_is_written_again() {
    let data = noise(4, 42);
    pairs("resume", |_, a, db, b| {
        save(&a, &data);
        let what = Selection { decrypt: true, ..Default::default() };
        let mut stop = |s: Step| -> Result<()> { if s.done >= 3 * CHUNK as u64 { bail!("interrupted") } else { Ok(()) } };
        assert!(a.sync(&b, &what, &mut stop).is_err());
        assert!(b.list().unwrap().0.is_empty());
        let s = sync(&a, &b);
        assert!(s.added > data.len() as u64, "what was left halfway is not trusted: {}", s.added);
        assert_eq!(b.read_all(&s.copied[0].disks[0]).unwrap(), data);
        // Neither what has the right name and rubbish inside, if no backup answers for it.
        b.delete(&s.copied[0].id).unwrap();
        db.chunks().iter().for_each(|p| fs::write(p, b"").unwrap());
        assert_eq!(b.read_all(&sync(&a, &b).copied[0].disks[0]).unwrap(), data);
    });
}

#[test]
fn damage_in_the_source_is_never_copied() {
    let (one, two) = (noise(2, 43), noise(2, 44));
    pairs("source", |da, a, _, b| {
        let good = save_as(&a, "1", &one);
        let before = da.chunks();
        let bad = save_as(&a, "2", &two);
        flip(da.chunks().iter().find(|p| !before.contains(p)).unwrap(), 5000);
        let unreadable = save_as(&a, "3", &one);
        flip(&record(da, &unreadable.id), 200);
        let s = a.sync(&b, &Selection { decrypt: true, ..Default::default() }, &mut |_| Ok(())).unwrap();
        let mut failed: Vec<_> = s.failed.into_iter().map(|f| f.0).collect();
        failed.sort();
        let mut expected = [bad.id, unreadable.id];
        expected.sort();
        assert_eq!(failed, expected);
        assert_eq!((s.copied.len(), s.copied[0].created), (1, good.created));
        assert_eq!(b.read_all(&s.copied[0].disks[0]).unwrap(), one);
        assert_eq!(b.list().unwrap().0.len(), 1);
    });
}

#[test]
fn repairs_the_damage_in_the_destination() {
    let data = noise(3, 45);
    pairs("repair", |_, a, db, b| {
        save(&a, &data);
        let copy = sync(&a, &b).copied.remove(0);
        for p in db.chunks() {
            flip(&p, 100);
            assert!(verify(&b, &copy.id) > 0);
            let s = sync(&a, &b);
            assert_eq!((s.repaired, s.copied.len()), (vec![copy.id.clone()], 0));
            assert_eq!(verify(&b, &copy.id), 0);
        }
        // A damaged record is written again under the same name.
        flip(&record(db, &copy.id), 200);
        assert_eq!(b.list().unwrap().1.len(), 1);
        assert_eq!(sync(&a, &b).copied[0].id, copy.id);
        let (good, bad) = b.list().unwrap();
        assert_eq!((good.len(), bad.len()), (1, 0));
        assert_eq!(b.read_all(&good[0].backup.disks[0]).unwrap(), data);
    });
}

fn repair(r: &Repo, id: &str, from: &Repo) -> (usize, usize) {
    let found = r.verify(id, &mut |_| Ok(())).unwrap();
    assert!(!found.damage.is_empty());
    let back = r.repair_from(id, from, &mut || Ok(())).unwrap();
    let left = r.verify_repaired(id, &found, &mut |_| Ok(())).unwrap().damage.len();
    assert_eq!(r.lost_again(&back).unwrap(), 0);
    (back.len(), left)
}

fn large(p: &PathBuf) -> bool {
    fs::metadata(p).unwrap().len() > 1 << 19
}

/// The other way round: what the first one lost comes back from the copy, whatever it was.
#[test]
fn a_damaged_backup_is_repaired_from_its_copy() {
    let mut data = noise(4, 46);
    data[CHUNK..2 * CHUNK].fill(0);
    data.extend_from_slice(&[7; 1234]);
    pairs("back", |da, a, _, b| {
        let first = save(&a, &data);
        sync(&a, &b);
        // Three pieces, the short one at the end, and the list of them.
        assert_eq!(da.chunks().len(), 5);
        for p in da.chunks() {
            flip(&p, 100);
            assert_eq!(repair(&a, &first.id, &b), (1, 0));
            fs::remove_file(&p).unwrap();
            assert_eq!(repair(&a, &first.id, &b), (1, 0));
        }
        da.chunks().iter().for_each(|p| flip(p, 100));
        // With the list lost only that is seen at first, and the rest is lost as well.
        assert!(a.repair_from(&first.id, &b, &mut || Ok(())).unwrap().is_empty(), "nobody said yet that they are damaged");
        while verify(&a, &first.id) > 0 {
            assert!(!a.repair_from(&first.id, &b, &mut || Ok(())).unwrap().is_empty());
        }
        assert_eq!(a.read_all(&first.disks[0]).unwrap(), data);
        assert_eq!(a.list().unwrap().0[0].verified.as_ref().map(|v| v.damaged), Some(0));
    });
}

/// One that was not copied yet is repaired with what it shares with one that was.
#[test]
fn what_the_copy_does_not_have_stays_damaged() {
    let data = noise(3, 47);
    pairs("part", |da, a, db, b| {
        save(&a, &data);
        sync(&a, &b);
        let shared: Vec<_> = da.chunks().into_iter().filter(large).collect();
        let mut next = data.clone();
        next[2 * CHUNK..].copy_from_slice(&noise(1, 48));
        let second = save(&a, &next);
        let own: Vec<_> = da.chunks().into_iter().filter(|p| large(p) && !shared.contains(p)).collect();
        assert_eq!((shared.len(), own.len()), (3, 1));
        shared.iter().for_each(|p| flip(p, 9));
        assert_eq!(repair(&a, &second.id, &b), (2, 0));
        flip(&own[0], 9);
        assert_eq!(repair(&a, &second.id, &b), (0, 1));
        // What is damaged there too is never taken.
        db.chunks().iter().filter(|p| large(p)).for_each(|p| flip(p, 9));
        shared.iter().filter(|p| p.exists()).for_each(|p| flip(p, 9));
        assert_eq!(repair(&a, &second.id, &b), (0, 3));
    });
}

/// It may have changed since: only what is the same serves.
#[test]
fn a_damaged_backup_is_repaired_from_the_disk() {
    let mut data = noise(3, 49);
    data.extend_from_slice(&[7; 1234]);
    let dir = Dir::new("from-disk");
    let r = Repo::open(&dir.0).unwrap();
    let b = save(&r, &data);
    let index = serde_json::to_value(&b.disks[0]).unwrap()["index"][0].as_str().unwrap().to_string();
    dir.chunks().iter().filter(|p| !p.ends_with(&index)).for_each(|p| flip(p, 9));
    let found = r.verify(&b.id, &mut |_| Ok(())).unwrap();
    assert_eq!(found.damage.len(), 4);
    let mut now = data.clone();
    now[CHUNK + 5] ^= 1;
    let mut read = |name: &str, at: u64, buf: &mut [u8]| {
        assert_eq!(name, "disk-0");
        buf.copy_from_slice(&now[at as usize..at as usize + buf.len()]);
        Ok(true)
    };
    assert_eq!(r.repair_with(&b.id, &mut read).unwrap().len(), 3);
    let left = r.verify_repaired(&b.id, &found, &mut |_| Ok(())).unwrap();
    assert_eq!(left.damage.iter().map(|d| d.offset).collect::<Vec<_>>(), [CHUNK as u64]);
    assert!(r.repair_with(&b.id, &mut |_, _, _| Ok(false)).unwrap().is_empty());
}

/// A drive that writes badly spoils what is put back as well.
#[test]
fn what_is_put_back_and_damaged_again_is_not_good() {
    let data = noise(2, 50);
    let dir = Dir::new("again");
    let r = Repo::open(&dir.0).unwrap();
    let b = save(&r, &data);
    let pieces: Vec<_> = dir.chunks().into_iter().filter(large).collect();
    pieces.iter().for_each(|p| flip(p, 9));
    let found = r.verify(&b.id, &mut |_| Ok(())).unwrap();
    let back = r.repair_with(&b.id, &mut |_, at, buf| { buf.copy_from_slice(&data[at as usize..at as usize + buf.len()]); Ok(true) }).unwrap();
    flip(&pieces[0], 9);
    assert_eq!(r.verify_repaired(&b.id, &found, &mut |_| Ok(())).unwrap().damage.len(), 1);
    assert_eq!((back.len(), r.lost_again(&back).unwrap()), (2, 1));
    assert_eq!(r.list().unwrap().0[0].verified.as_ref().map(|v| v.damaged), Some(1));
}

/// Whoever restores it meanwhile gets it whole or is told, and never something else.
#[test]
fn it_can_be_restored_and_deleted_while_it_is_repaired() {
    let data = noise(3, 51);
    let dir = Dir::new("meanwhile");
    let (r, other) = (Repo::open(&dir.0).unwrap(), Repo::open(&dir.0).unwrap());
    let b = save(&r, &data);
    let spoil = || dir.chunks().iter().filter(|p| large(p)).for_each(|p| flip(p, 9));
    let fill = |at: u64, buf: &mut [u8]| buf.copy_from_slice(&data[at as usize..at as usize + buf.len()]);
    let get = || match other.read_all(&b.disks[0]) {
        Ok(got) => assert!(got == data, "it is not what was saved"),
        Err(e) => assert!(format!("{e:#}").contains("is damaged at"), "{e:#}"),
    };
    for _ in 0..3 {
        spoil();
        let found = r.verify(&b.id, &mut |_| Ok(())).unwrap();
        assert_eq!(found.damage.len(), 3);
        std::thread::scope(|s| {
            let restoring = s.spawn(|| (0..8).for_each(|_| get()));
            r.repair_with(&b.id, &mut |_, at, buf| { get(); fill(at, buf); Ok(true) }).unwrap();
            restoring.join().unwrap();
        });
        assert_eq!(r.verify_repaired(&b.id, &found, &mut |_| Ok(())).unwrap().damage.len(), 0);
        assert!(other.read_all(&b.disks[0]).unwrap() == data);
    }

    // Deleted halfway: the space waits, and nothing is left of it.
    spoil();
    let found = r.verify(&b.id, &mut |_| Ok(())).unwrap();
    r.repair_with(&b.id, &mut |_, at, buf| {
        if at == 0 {
            other.delete(&b.id).unwrap();
            assert_eq!(other.clean().unwrap(), None);
        }
        fill(at, buf);
        Ok(true)
    })
    .unwrap();
    assert!(r.verify_repaired(&b.id, &found, &mut |_| Ok(())).is_err());
    cleaned(&r);
    let left = |d: &str| fs::read_dir(dir.0.join(d)).unwrap().count();
    assert_eq!((dir.chunks().len(), left("verified"), left("backups")), (0, 0, 0));

    // And while it is only read.
    let b = save(&r, &data);
    let mut gone = false;
    let e = r.verify(&b.id, &mut |_| { if !std::mem::replace(&mut gone, true) { other.delete(&b.id)?; } Ok(()) }).err().unwrap();
    assert!(e.to_string().contains("was deleted while it was read"), "{e:#}");
    assert_eq!(left("verified"), 0);
}

#[test]
fn chooses_owners_and_the_newest() {
    let (a, b) = (Dir::new("choose-a"), Dir::new("choose-b"));
    let (a, b) = (Repo::open(&a.0).unwrap(), Repo::open(&b.0).unwrap());
    let mut last = vec![];
    for owner in ["1", "2", "3"] {
        for n in 0..3 {
            last.push((owner, n, save_as(&a, owner, &[n + 1; 100]).disks[0].clone()));
        }
    }
    let what = Selection { owners: vec!["1".into(), "3".into()], newest: Some(1), ..Default::default() };
    let s = a.sync(&b, &what, &mut |_| Ok(())).unwrap();
    let mut got: Vec<_> = s.copied.iter().map(|c| (c.meta.owner.clone(), b.read_all(&c.disks[0]).unwrap()[0])).collect();
    got.sort();
    // The three may have the same second, and then the order is that of their names.
    assert_eq!(got.iter().map(|g| g.0.as_str()).collect::<Vec<_>>(), ["1", "3"]);
    assert!(got.iter().all(|g| g.1 == 3), "{got:?}");
}

#[test]
fn a_copy_of_a_copy_is_the_same_backup() {
    let (da, db, dc) = (Dir::new("chain-a"), Dir::new("chain-b"), Dir::new("chain-c"));
    let (a, b, c) = (Repo::open(&da.0).unwrap(), encrypted(&db.0, "b"), encrypted(&dc.0, "c"));
    save(&a, &noise(2, 46));
    sync(&a, &b);
    sync(&b, &c);
    for (x, y) in [(&a, &c), (&c, &a), (&b, &a), (&c, &b)] {
        let s = sync(x, y);
        assert_eq!((s.already, s.copied.len()), (1, 0));
    }
}

#[test]
fn a_missing_destination_is_never_created() {
    let (da, db) = (Dir::new("missing-a"), Dir::new("missing-b"));
    let a = Repo::open(&da.0).unwrap();
    save(&a, &noise(3, 47));
    assert!(error(Repo::open_existing(&db.0, None)).contains("is its drive connected?"));
    assert!(!db.0.exists());
    // The folder where a drive is mounted exists even without it.
    fs::create_dir(&db.0).unwrap();
    assert!(error(Repo::open_existing(&db.0, None)).contains("is its drive connected?"));
    assert_eq!(fs::read_dir(&db.0).unwrap().count(), 0);

    // It goes away before starting.
    let away = Dir::new("missing-away");
    let b = Repo::open(&db.0).unwrap();
    fs::rename(&db.0, &away.0).unwrap();
    fs::create_dir(&db.0).unwrap();
    assert!(error(a.sync(&b, &Selection::default(), &mut |_| Ok(()))).contains("is its drive connected?"));
    assert!(b.create(meta(), vec![source(&[1; 10])], &mut |_| Ok(())).is_err());
    assert!(b.clean().is_err());
    assert_eq!(fs::read_dir(&db.0).unwrap().count(), 0, "nothing is written where it was");
}

/// Windows does not let anyone move a folder with open files.
#[cfg(unix)]
#[test]
fn a_destination_that_vanishes_halfway_is_not_created_again() {
    let (da, db, away) = (Dir::new("vanish-a"), Dir::new("vanish-b"), Dir::new("vanish-away"));
    let (a, b) = (Repo::open(&da.0).unwrap(), Repo::open(&db.0).unwrap());
    save(&a, &noise(3, 48));
    let mut vanish = |s: Step| -> Result<()> {
        if s.done == CHUNK as u64 {
            fs::rename(&db.0, &away.0)?;
            fs::create_dir(&db.0)?;
        }
        Ok(())
    };
    assert!(a.sync(&b, &Selection::default(), &mut vanish).is_err());
    assert_eq!(fs::read_dir(&db.0).unwrap().count(), 0);
}

#[test]
fn does_not_decrypt_or_copy_onto_itself_by_accident() {
    let (da, db) = (Dir::new("accident-a"), Dir::new("accident-b"));
    let (a, b) = (encrypted(&da.0, "a"), Repo::open(&db.0).unwrap());
    save(&a, &noise(1, 49));
    assert!(error(a.sync(&b, &Selection::default(), &mut |_| Ok(()))).contains("explicitly"));
    assert!(b.list().unwrap().0.is_empty());
    assert!(error(a.sync(&encrypted(&da.0, "a"), &Selection::default(), &mut |_| Ok(()))).contains("same repository"));
}

/// Made by the version before encryption existed.
#[test]
fn copies_of_one_second_keep_their_order() {
    let (da, db) = (Dir::new("second-a"), Dir::new("second-b"));
    let (a, b) = (open(&da.0), Repo::open(&db.0).unwrap());
    // Many, so that some are of the same second.
    let made: Vec<String> = (0..20).map(|i| save(&a, &noise(1, 700 + i)[..100]).id).collect();
    a.sync(&b, &Selection { decrypt: true, ..Default::default() }, &mut |_| Ok(())).unwrap();
    let origins = |r: &Repo| r.list().unwrap().0.into_iter().map(|l| l.origin).collect::<Vec<_>>();
    assert_eq!(origins(&a), origins(&b));
    let mut order: Vec<String> = a.list().unwrap().0.into_iter().map(|l| l.backup.id).collect();
    order.reverse();
    assert_eq!(order, made);
}

#[test]
fn repositories_of_the_first_version_still_work() {
    let (da, db) = (Dir::new("old-a"), Dir::new("old-b"));
    for d in ["chunks", "backups", "verified", "tmp", "damaged"] {
        fs::create_dir_all(da.0.join(d)).unwrap();
    }
    fs::write(da.0.join("format.json"), br#"{"format":1}"#).unwrap();
    let put = |plain: &[u8]| {
        let id = blake3::hash(plain).to_hex().to_string();
        let dir = da.0.join("chunks").join(&id[..2]);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(&id), [&[0], plain].concat()).unwrap();
        id
    };
    let data = b"from the first version";
    let index = put(blake3::hash(data).as_bytes());
    put(data);
    let body = format!(
        r#"{{"format":1,"id":"7-1000","created":1000,"owner":"7","label":"old","automatic":false,"config":null,"disks":[{{"name":"disk-0","size":{},"index":["{index}"]}}],"read":22,"added":56}}"#,
        data.len()
    );
    fs::write(record(&da, "7-1000"), format!("{}\n{body}", blake3::hash(body.as_bytes()).to_hex())).unwrap();
    let a = Repo::open(&da.0).unwrap();
    assert_eq!(verify(&a, "7-1000"), 0);
    assert_eq!(cleaned(&a), 0);
    let b = encrypted(&db.0, "b");
    let s = sync(&a, &b);
    assert_eq!(b.read_all(&s.copied[0].disks[0]).unwrap(), data);
}

#[test]
fn a_copy_is_protected_like_the_original() {
    pairs("sync-protected", |_, a, _, b| {
        let day = 86400;
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        let first = a.create_protected(meta(), vec![source(&noise(1, 60))], Some(9 * day), &mut |_| Ok(())).unwrap();
        let copy = sync(&a, &b).copied.remove(0);
        assert_eq!(b.guard(&copy.id).unwrap().until, a.guard(&first.id).unwrap().until);
        assert!(error(b.delete(&copy.id)).contains("protected"));
        // Also if it is put off later, and never the other way round.
        a.protect(&first.id, now + 20 * day).unwrap();
        sync(&a, &b);
        assert_eq!(b.guard(&copy.id).unwrap().until, Some(now + 20 * day));
        b.protect(&copy.id, now + 90 * day).unwrap();
        sync(&a, &b);
        assert_eq!(b.guard(&copy.id).unwrap().until, Some(now + 90 * day));
        // That somebody uses the original says nothing about the copy.
        let used = save(&a, &noise(1, 61));
        a.enter(&used.id, "machine 100").unwrap();
        let copy = sync(&a, &b).copied.remove(0);
        b.delete(&copy.id).unwrap();
    });
}
