//! What changed in the disks of a running machine since its last backup, so that the next one
//! reads only that.
//!
//! QEMU notes it in memory (`block-dirty-bitmap`) while it runs. Nothing is supposed about what it
//! did not note: with another QEMU, another disk or another size, everything is read. The new
//! notes begin before the instant of the backup and the old ones end after it, so at the border
//! something may be read twice, never missed. And every week everything is read all the same and
//! compared with what was noted.

use super::clean_room::Held;
use super::*;
use crate::tasks::now;
use oxhive_backup::{Backup, Base, Repo};

const MARK: &str = "oxhive-changes-";
pub(super) const FILE: &str = "changes.json";
const CHECK: u64 = 7 * 86400;

#[derive(Clone, Serialize, Deserialize)]
struct Noted {
    backup: String,
    tag: String,
    /// What QEMU called each disk, in the order of the backup. If one is removed, the others move
    /// up, and what one noted must never be taken for another.
    nodes: Vec<String>,
    /// When everything was last read.
    whole: u64,
    /// Something changed once without being noted: they are not used again with this machine.
    #[serde(default)]
    distrust: bool,
}

/// For a backup that is being made.
pub(super) struct Since {
    old: Option<Noted>,
    tag: String,
    nodes: Vec<String>,
    /// Of each disk, or None if everything has to be read.
    pub(super) changed: Vec<Option<Vec<(u64, u64)>>>,
}

impl Since {
    /// Everything is read, although it is known what changed.
    fn check(&self) -> bool {
        self.old.as_ref().is_some_and(|o| now().saturating_sub(o.whole) >= CHECK || o.whole > now())
    }

    fn partial(&self) -> bool {
        self.changed.iter().any(Option::is_some) && !self.check()
    }

    /// The backup from which this one takes what did not change.
    pub(super) fn before(&self) -> Option<&str> {
        self.old.as_ref().map(|o| &*o.backup).filter(|_| self.partial())
    }

    /// What each disk has in common with the backup before.
    pub(super) fn bases(&self, repo: &Repo) -> Vec<Option<Base>> {
        let before: Option<Backup> = self.old.as_ref().and_then(|o| repo.get(&o.backup).ok());
        let base = |(i, changed): (usize, &Option<Vec<(u64, u64)>>)| {
            let disk = before.as_ref()?.disks.iter().find(|d| d.name == format!("disk-{i}"))?.clone();
            Some(Base { disk, changed: changed.clone()?, check: self.check() })
        };
        self.changed.iter().enumerate().map(base).collect()
    }

    /// Name of the notes to share with disk `i`, if they are of that same disk.
    pub(super) fn notes(&self, i: usize) -> Option<String> {
        let old = self.old.as_ref()?;
        (old.nodes.get(i)? == self.nodes.get(i)?).then(|| format!("{MARK}{}", old.tag))
    }
}

impl Manager {
    fn noted(&self, id: u32) -> Option<Noted> {
        serde_json::from_slice(&std::fs::read(self.vm_dir(id).join(FILE)).ok()?).ok()
    }

    /// Before the instant of the backup: from here on what changes is for the next one. And from
    /// here on nothing says that the old notes serve, unless this backup ends well.
    pub(super) async fn begin_notes(&self, e: &Entry, nodes: Vec<String>) -> Result<Since> {
        let id = e.vm().id;
        let old = self.noted(id);
        if old.as_ref().is_some_and(|o| o.distrust) {
            self.drop_notes(e, None).await;
            return Ok(Since { old: None, tag: String::new(), changed: vec![None; nodes.len()], nodes });
        }
        match std::fs::remove_file(self.vm_dir(id).join(FILE)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
        self.drop_notes(e, old.as_ref().map(|o| &*o.tag)).await;
        let tag = crate::auth::random_hex(8)?;
        for n in &nodes {
            // Without them the next one reads everything, and nothing else.
            let _ = e.qmp("block-dirty-bitmap-add", Some(json!({ "node": n, "name": format!("{MARK}{tag}"), "granularity": 65536, "persistent": false }))).await;
        }
        Ok(Since { old, tag, changed: vec![None; nodes.len()], nodes })
    }

    /// Ours, except the ones with this tag.
    async fn drop_notes(&self, e: &Entry, keep: Option<&str>) {
        let Ok(all) = e.qmp("query-named-block-nodes", Some(json!({ "flat": true }))).await else { return };
        for n in all.as_array().into_iter().flatten() {
            for b in n["dirty-bitmaps"].as_array().into_iter().flatten().filter_map(|b| b["name"].as_str()) {
                if b.strip_prefix(MARK).is_some_and(|tag| Some(tag) != keep) {
                    let _ = e.qmp("block-dirty-bitmap-remove", Some(json!({ "node": n["node-name"], "name": b }))).await;
                }
            }
        }
    }

    /// Ranges that QEMU noted, with the disk already shared. None if it does not speak of all of it.
    pub(super) async fn read_notes(&self, image: &str, notes: &str, size: u64) -> Option<Vec<(u64, u64)>> {
        let out = qemu::img(&self.tools, ["map", "--output=json", "--image-opts", &format!("{image},x-dirty-bitmap=qemu:dirty-bitmap:{notes}")]).await.ok()?;
        noted_ranges(&out, size)
    }

    /// The backup ended: from now on the notes are those since it. If it is not good when it is read, they are forgotten.
    pub(super) async fn keep_notes(&self, e: &Entry, since: &Since, backup: &str) -> anyhow::Result<()> {
        let id = e.vm().id;
        if since.tag.is_empty() || self.noted(id).is_some_and(|n| n.distrust) {
            return Ok(());
        }
        self.drop_notes(e, Some(&since.tag)).await;
        let whole = since.old.as_ref().filter(|_| since.partial()).map_or_else(now, |o| o.whole);
        let n = Noted { backup: backup.into(), tag: since.tag.clone(), nodes: since.nodes.clone(), whole, distrust: false };
        write_atomic(&self.vm_dir(id).join(FILE), &serde_json::to_vec(&n)?)
    }

    /// What the next one took from a damaged backup would be damaged too: it reads everything.
    pub(super) fn forget_notes(&self, id: u32) {
        if self.noted(id).is_some_and(|n| !n.distrust)
            && let Err(e) = std::fs::remove_file(self.vm_dir(id).join(FILE))
        {
            eprintln!("Warning: the next backup of machine {id} may take something from a damaged one: {e}");
        }
    }

    pub(super) fn distrusted(&self, id: u32) -> bool {
        self.noted(id).is_some_and(|n| n.distrust)
    }

    /// Something changed and nobody noted it. From now on every backup of this machine reads
    /// everything; and as the ones since the last whole reading may lack it, its rule deletes none.
    pub(super) async fn untold(self: &Arc<Self>, id: u32, u: String) -> anyhow::Result<()> {
        let why = format!("{u}, so the backups that only read what changed may lack something. The older ones are kept, and from now on everything is read");
        eprintln!("Machine {id}: {why}");
        let held = Held { backup: String::new(), created: now(), at: now(), reasons: vec![why] };
        self.stop_rule(id, held).await?;
        self.distrust_notes(id)
    }

    fn distrust_notes(&self, id: u32) -> anyhow::Result<()> {
        let n = Noted { backup: String::new(), tag: String::new(), nodes: vec![], whole: 0, distrust: true };
        write_atomic(&self.vm_dir(id).join(FILE), &serde_json::to_vec(&n)?)
    }
}

fn noted_ranges(map: &str, size: u64) -> Option<Vec<(u64, u64)>> {
    #[derive(Deserialize)]
    struct Stretch {
        start: u64,
        length: u64,
        /// Seen through the notes, false is what changed.
        data: bool,
    }
    let (mut at, mut changed) = (0, vec![]);
    for a in serde_json::from_str::<Vec<Stretch>>(map).ok()? {
        if a.start != at {
            return None;
        }
        at += a.length;
        if !a.data {
            changed.push((a.start, at));
        }
    }
    (at == size).then_some(changed)
}

#[cfg(test)]
mod tests {
    use super::super::backup::tests::Lab;
    use super::*;
    use oxhive_backup::Disk;

    impl Lab {
        async fn saved(&self) -> (Vec<Disk>, bool) {
            self.0.backup(100, false).await.unwrap();
            let id = self.newest().await["id"].as_str().unwrap().to_string();
            let all = self.0.repo(Repo::list).await.unwrap().0;
            let l = all.into_iter().find(|l| l.backup.id == id).unwrap();
            let v = l.verified.unwrap();
            assert_eq!(v.damaged, 0);
            (l.backup.disks, v.rest_at.is_some())
        }

        /// The names of the pieces are their hashes: the last backup against one that reads
        /// everything from the files, with the machine off.
        async fn is_the_truth(&self, last: &[Disk]) {
            self.0.stop(100).await.unwrap();
            let (disks, partial) = self.saved().await;
            assert!(!partial);
            for (a, b) in last.iter().zip(&disks) {
                assert!(json!(a) == json!(b), "{} is not what the machine has", a.name);
            }
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn reads_only_what_changed_and_loses_nothing() {
        let lab = Lab::new().await;
        lab.0.start(100).await.unwrap();
        lab.fill(0, 1, 32).await;
        lab.fill(1, 2, 16).await;
        assert!(!lab.saved().await.1, "the first one reads everything");
        lab.guest(0, "write -P 3 5M 4k").await;
        lab.guest(0, "write -z 9M 1M").await;
        lab.guest(1, "write -P 4 700M 64k").await;
        assert!(lab.saved().await.1, "QEMU noted what changed");
        // Writing all the time, also while each one is made.
        for round in 0..4 {
            let writes = async {
                for n in 0..40 {
                    lab.guest(n % 2, &format!("write -P {} {}k 12k", 10 + round * 40 + n, (n * 7919 + round * 131) % 60000 * 4)).await;
                }
            };
            let (saved, ()) = tokio::join!(lab.saved(), writes);
            assert!(saved.1);
        }
        // One that did not end.
        let e = lab.0.entry(100).unwrap();
        lab.guest(0, "write -P 77 20M 1M").await;
        let (_, rest) = lab.0.tap_noting(&e, &mut None, true).await.unwrap();
        assert!(rest.is_err(), "its guest has no agent");
        lab.guest(1, "write -P 78 3M 1M").await;
        lab.0.release(&e).await.unwrap();
        assert!(!lab.saved().await.1, "after one that failed, everything is read");
        lab.guest(1, "write -P 79 4M 1M").await;
        let (last, partial) = lab.saved().await;
        assert!(partial);
        lab.is_the_truth(&last).await;
        lab.0.start(100).await.unwrap();
        assert!(!lab.saved().await.1, "another QEMU knows nothing");
        lab.end().await;
    }

    /// Others have lost data here: the notes of what changed do not know the new part, or are of the size of before.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_disk_that_grows_between_two_backups_comes_back_whole() {
        let lab = Lab::new().await;
        let m = lab.0.clone();
        let mut size = m.entry(100).unwrap().vm().disks[0].size_gib;
        for (case, (running, again)) in [(true, false), (true, true), (false, false), (false, true)].into_iter().enumerate() {
            m.start(100).await.unwrap();
            lab.fill(0, 1 + case as u8, 16).await;
            lab.saved().await;
            lab.guest(0, "write -P 3 5M 4k").await;
            if !running {
                m.stop(100).await.unwrap();
            }
            let old = size << 10;
            size += 1;
            m.resize_disk(100, 0, size).await.unwrap();
            // Only once the other one: both ways in one backup.
            if case == 1 {
                m.resize_disk(100, 1, size + 1).await.unwrap();
            }
            if !running {
                m.start(100).await.unwrap();
            }
            // Over the old end, in the last block of all, and in what there was.
            for io in [format!("write -P 21 {}k 2M", (old << 10) - 1020), format!("write -P 22 {}k 4k", (size << 20) - 4), "write -P 23 700M 64k".into(), "write -z 9M 1M".into()] {
                lab.guest(0, &io).await;
            }
            lab.guest(1, &format!("write -P 24 {}M 1M", 30 + case)).await;
            let (mut last, mut partial) = lab.saved().await;
            if again {
                lab.guest(0, &format!("write -P 25 {}M 3M", old + 300)).await;
                lab.guest(0, "write -P 26 6M 12k").await;
                (last, partial) = lab.saved().await;
                assert!(partial, "once its size is known, only what changed is read again");
            }
            println!("case {case}: running {running}, again {again}, partial {partial}");
            assert_eq!(last[0].size, size << 30);
            let id = lab.newest().await["id"].as_str().unwrap().to_string();
            assert_eq!(m.restore_backup(id, Some(300), false, vec![]).await.unwrap(), 300);
            lab.is_the_truth(&last).await;
            lab.same_disks(100, 300).await;
            m.delete(300).await.unwrap();
        }
        // While one is being made. It may have to wait, but nothing is lost.
        m.start(100).await.unwrap();
        lab.fill(0, 9, 256).await;
        let grow = async {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            m.resize_disk(100, 0, size + 1).await
        };
        let (_, grown) = tokio::join!(lab.saved(), grow);
        println!("while one is made: {grown:?}");
        if grown.is_err() {
            m.resize_disk(100, 0, size + 1).await.unwrap();
        }
        lab.guest(0, &format!("write -P 27 {}k 2M", (size << 20) - 1020)).await;
        let (last, _) = lab.saved().await;
        let id = lab.newest().await["id"].as_str().unwrap().to_string();
        m.restore_backup(id, Some(300), false, vec![]).await.unwrap();
        lab.is_the_truth(&last).await;
        lab.same_disks(100, 300).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn what_was_not_noted_is_found_said_and_kept() {
        let lab = Lab::new().await;
        lab.0.start(100).await.unwrap();
        lab.fill(0, 1, 8).await;
        lab.saved().await;
        lab.guest(0, "write -P 9 3M 1M").await;
        // As if QEMU had missed it, and a week later.
        let mut n = lab.0.noted(100).unwrap();
        let e = lab.0.entry(100).unwrap();
        e.qmp("block-dirty-bitmap-clear", Some(json!({ "node": n.nodes[0], "name": format!("{MARK}{}", n.tag) }))).await.unwrap();
        n.whole -= CHECK;
        std::fs::write(lab.0.vm_dir(100).join(FILE), serde_json::to_vec(&n).unwrap()).unwrap();
        let (last, partial) = lab.saved().await;
        assert!(!partial && lab.0.distrusted(100));
        lab.0.backups().await.unwrap();
        let held = lab.0.held_view()["100"].clone();
        assert!(held["reasons"][0].as_str().unwrap().contains("without being noted"), "{held}");
        assert!(!lab.0.may_prune(100).await.unwrap(), "no backup is deleted by its rule");
        lab.guest(0, "write -P 8 1M 1M").await;
        assert!(!lab.saved().await.1, "never again with this machine");
        lab.guest(0, "write -P 1 1M 1M").await;
        lab.is_the_truth(&last).await;
    }

    fn since(whole: u64, nodes: [&str; 2]) -> Since {
        let old = Noted { backup: "b".into(), tag: "t".into(), nodes: vec!["n0".into(), "n1".into()], whole, distrust: false };
        Since { old: Some(old), tag: "u".into(), nodes: nodes.map(String::from).to_vec(), changed: vec![Some(vec![]), None] }
    }

    #[test]
    fn what_one_disk_noted_is_never_of_another() {
        let s = since(now(), ["n1", "n2"]);
        assert!(s.notes(0).is_none() && s.notes(1).is_none() && s.notes(2).is_none());
        assert_eq!(since(now(), ["n0", "n2"]).notes(0).unwrap(), "oxhive-changes-t");
    }

    #[test]
    fn everything_is_read_each_week_and_when_the_clock_jumps() {
        assert_eq!(since(now() - 60, ["n0", "n1"]).before(), Some("b"));
        assert_eq!(since(now() - CHECK, ["n0", "n1"]).before(), None);
        assert_eq!(since(now() + 9000, ["n0", "n1"]).before(), None);
    }

    #[test]
    fn a_map_with_gaps_does_not_serve() {
        let map = r#"[{"start":0,"length":10,"data":true},{"start":10,"length":5,"data":false},{"start":15,"length":5,"data":true}]"#;
        assert_eq!(noted_ranges(map, 20), Some(vec![(10, 15)]));
        assert_eq!(noted_ranges(map, 21), None);
        assert_eq!(noted_ranges(&map.replace("15,", "16,"), 20), None);
    }
}
