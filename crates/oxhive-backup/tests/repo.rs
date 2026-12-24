use anyhow::{Result, bail};
use oxhive_backup::{Backup, CHUNK, Meta, Repo, Source};
use std::fs;
use std::path::{Path, PathBuf};

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let p = std::env::temp_dir().join(format!("oxhive-backup-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        Self(p)
    }

    fn chunks(&self) -> Vec<PathBuf> {
        let shards = fs::read_dir(self.0.join("chunks")).unwrap();
        shards.flat_map(|s| fs::read_dir(s.unwrap().path()).unwrap()).map(|f| f.unwrap().path()).collect()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn meta() -> Meta {
    Meta { owner: "100".into(), label: "test".into(), automatic: false, config: serde_json::json!({ "a": 1 }) }
}

fn source(data: &[u8]) -> Source<'_> {
    Source {
        name: "disk-0".into(),
        size: data.len() as u64,
        zeros: vec![],
        read: Box::new(move |at, buf| {
            buf.copy_from_slice(&data[at as usize..at as usize + buf.len()]);
            Ok(())
        }),
    }
}

fn save(r: &Repo, data: &[u8]) -> Backup {
    r.create(meta(), vec![source(data)], &mut |_| Ok(())).unwrap()
}

fn verify(r: &Repo, id: &str) -> usize {
    r.verify(id, &mut |_| Ok(())).unwrap().damage.len()
}

/// Pseudo-random, so it does not compress; `seed` tells the chunks apart.
fn noise(chunks: usize, seed: u64) -> Vec<u8> {
    let mut out = vec![0; chunks * CHUNK];
    let mut h = blake3::Hasher::new();
    h.update(&seed.to_le_bytes());
    h.finalize_xof().fill(&mut out);
    out
}

fn flip(path: &Path, at: usize) {
    let mut b = fs::read(path).unwrap();
    let at = at.min(b.len() - 1);
    b[at] ^= 1;
    fs::write(path, b).unwrap();
}

#[test]
fn restores_exactly_and_stores_only_what_changes() {
    let (d, mut data) = (Dir::new("dedup"), noise(4, 1));
    let r = Repo::open(&d.0).unwrap();
    data[CHUNK..2 * CHUNK].fill(0);
    data.extend_from_slice(&[7; 1234]); // it does not end on a chunk boundary
    let a = save(&r, &data);
    assert_eq!(r.read_all(&a.disks[0]).unwrap(), data);
    assert_eq!(save(&r, &data).added, 0, "the same data takes no extra space");
    data[3 * CHUNK + 5] ^= 1;
    let c = save(&r, &data);
    assert!(c.added > CHUNK as u64 / 2 && c.added < CHUNK as u64 * 3 / 2, "{}", c.added);
    assert_eq!(r.read_all(&c.disks[0]).unwrap(), data);
    let (list, bad) = Repo::open(&d.0).unwrap().list().unwrap();
    assert_eq!((list.len(), bad.len()), (3, 0));
    assert!(list[0].verified.is_none(), "a new backup is not good until it is read back");
    assert_eq!(verify(&r, &c.id), 0);
}

#[test]
fn known_empty_areas_are_not_read() {
    let d = Dir::new("zeros");
    let r = Repo::open(&d.0).unwrap();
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
    let r = Repo::open(&d.0).unwrap();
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
            assert_eq!(fs::read(&path).unwrap(), original);
        }
    }
}

#[test]
fn remains_of_an_interrupted_backup_are_never_trusted() {
    let (d, data) = (Dir::new("interrupted"), noise(3, 3));
    let r = Repo::open(&d.0).unwrap();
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
    let r = Repo::open(&d.0).unwrap();
    let mut stop = |done: u64| -> Result<()> { if done > CHUNK as u64 { bail!("cancelled") } else { Ok(()) } };
    assert!(r.create(meta(), vec![source(&data)], &mut stop).is_err());
    assert!(r.list().unwrap().0.is_empty());
    assert!(r.clean().unwrap().unwrap() > 0);
    assert!(d.chunks().is_empty());
}

#[test]
fn cleaning_removes_only_what_nobody_uses() {
    let (d, one, two) = (Dir::new("clean"), noise(3, 5), noise(3, 6));
    let r = Repo::open(&d.0).unwrap();
    let mixed = [&one[..CHUNK], &two[..]].concat();
    let (a, b) = (save(&r, &one), save(&r, &mixed));
    assert_eq!(r.clean().unwrap(), Some(0));
    r.delete(&a.id).unwrap();
    assert!(r.clean().unwrap().unwrap() >= 2 * CHUNK as u64);
    assert_eq!(r.read_all(&b.disks[0]).unwrap(), mixed);
    assert_eq!(verify(&r, &b.id), 0);
}

#[test]
fn an_unreadable_backup_stops_the_cleaning() {
    let (d, one, two) = (Dir::new("unreadable"), noise(2, 7), noise(2, 8));
    let r = Repo::open(&d.0).unwrap();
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
    let r = Repo::open(&d.0).unwrap();
    let other = Repo::open(&d.0).unwrap();
    let mut tried = None;
    let b = r.create(meta(), vec![source(&data)], &mut |_| { tried = Some(other.clean()?); Ok(()) }).unwrap();
    assert_eq!(tried, Some(None));
    assert_eq!(verify(&r, &b.id), 0);
}

#[test]
fn rejects_ids_that_leave_the_repository() {
    let d = Dir::new("names");
    let r = Repo::open(&d.0).unwrap();
    for id in ["../format", "a/b", "", "..", r"a\b"] {
        assert!(r.get(id).is_err() && r.delete(id).is_err() && r.verify(id, &mut |_| Ok(())).is_err(), "{id}");
    }
}
