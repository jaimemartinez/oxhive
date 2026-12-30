//! Backups that are damaged and can be whole again: what they lack is taken from the other repository or from
//! the disks of the machine, wherever it is still the same.

use super::backup::{Busy, Job, Occupied, blocking, damage, is_disk};
use super::identity::Of;
use super::*;
use oxhive_backup::{Id, Repo, Report, nbd};
use std::collections::{HashMap, HashSet};

/// What was tried, and what came out of it.
#[derive(Default)]
struct Tried {
    from: Vec<&'static str>,
    not: Vec<String>,
    back: HashSet<Id>,
}

impl Tried {
    fn note(&mut self, whose: &'static str, done: anyhow::Result<HashSet<Id>>) -> bool {
        match done {
            Ok(back) if back.is_empty() => self.not.push(format!("{whose} did not have it")),
            Ok(back) => {
                self.from.push(whose);
                self.back.extend(back);
            }
            Err(e) => self.not.push(format!("{whose} could not be used: {e:#}")),
        }
        matches!(self.from.last(), Some(w) if *w == whose)
    }
}

/// While something runs in this node, whoever checks a backup leaves the drive alone for as long as it used it. Far away
/// there is a limit for what is read, which somebody chooses.
pub(super) struct Pause {
    of: Arc<Manager>,
    far: bool,
    from: Instant,
    asked: Option<(Instant, bool)>,
}

impl Pause {
    pub(super) fn new(of: &Arc<Manager>, far: bool) -> Self {
        Self { of: of.clone(), far, from: Instant::now(), asked: None }
    }

    /// After each piece.
    pub(super) fn take(&mut self) {
        if self.far {
            return;
        }
        let took = self.from.elapsed();
        let runs = match self.asked {
            Some((at, runs)) if at.elapsed() < Duration::from_secs(1) => runs,
            _ => {
                let runs = self.of.vms.read().unwrap().values().any(|e| e.runtime().is_some()) || !self.of.running_boxes().is_empty();
                self.asked = Some((Instant::now(), runs));
                runs
            }
        };
        if runs {
            std::thread::sleep(took.min(Duration::from_secs(1)));
        }
        self.from = Instant::now();
    }
}

impl Manager {
    /// Reads a backup again. If it is damaged, it is repaired when it can be, and then it says so. With `before` it only
    /// reads what that other one does not have.
    pub(super) async fn read_back(self: &Arc<Self>, place: Place, id: String, before: Option<String>) -> Result<Option<String>> {
        let v = self.vault(place)?;
        let far = v.is_far();
        let busy = Busy::new(Job::Backup);
        let size = super::backup::tell_whose(&v, &id).await;
        // Of one of which only the new part is read, how much that is is not known.
        busy.total.store(size.filter(|_| before.is_none()).unwrap_or(0), Ordering::Relaxed);
        crate::tasks::follow(&busy, None);
        let (repo, mut report) = {
            let (id, mut rest) = (id.clone(), Pause::new(self, far));
            blocking(move || {
                let r = v.get()?;
                let step = &mut |done: u64| -> anyhow::Result<()> {
                    busy.done.store(done, Ordering::Relaxed);
                    rest.take();
                    Ok(())
                };
                let report = match before {
                    Some(b) => r.verify_new(&id, &b, step)?,
                    None => r.verify(&id, step)?,
                };
                Ok((r, report))
            })
            .await?
        };
        if report.damage.is_empty() {
            return Ok(None);
        }
        let found = damage(&report).map_or_else(|e| format!("{e:#}"), |()| String::new());
        let mut tried = Tried::default();
        let left = async {
            let _one = match self.mending.try_lock() {
                Ok(one) => one,
                Err(_) => {
                    let one = crate::tasks::waited(self.mending.lock(), "Waiting for the repair of another backup to end").await;
                    // The one before may have put back what this one lacked too.
                    report = again(&repo, &id, report, Pause::new(self, far)).await?;
                    one
                }
            };
            self.mend(place, repo.clone(), id.clone(), report, &mut tried).await
        }
        .await;
        let (r, b, back) = (repo.clone(), id.clone(), tried.back.clone());
        let (there, lost) = blocking(move || Ok((r.are_all(&[b], |_| true).unwrap_or(true), r.lost_again(&back).unwrap_or(0)))).await?;
        if !there {
            return Err(Error::not_found("The backup was deleted while it was repaired"));
        }
        let left = left?;
        match damage(&left) {
            Ok(()) if tried.from.is_empty() => Ok(Some(format!("{found}. It is whole again: another backup lacked the same, and was repaired first. Look at the health of the drive of the backups"))),
            Ok(()) => Ok(Some(format!("{found}. It is whole again: what it lacked was taken from {}. Look at the health of the drive of the backups", tried.from.join(" and from ")))),
            Err(e) => {
                let mut said = vec![format!("{e:#}")];
                if lost > 0 {
                    let some = if lost == 1 { "One piece that was put back was".into() } else { format!("{lost} pieces that were put back were") };
                    said.push(format!("{some} damaged again when read from the drive. Do not trust it: keep the backups in another one"));
                }
                if tried.back.len() > lost {
                    said.push(format!("The rest of what it lacked was taken from {}", tried.from.join(" and from ")));
                }
                said.extend(tried.not.iter().map(|n| storage::capital(n)));
                if left.damage.iter().any(|d| d.list) {
                    said.push("A list of its pieces is lost. If the machine is still here and has not changed since, a new backup writes it again".into());
                }
                Err(anyhow::anyhow!("{}", said.join(". ")).into())
            }
        }
    }

    /// First from the other repository, which has the same and disturbs nobody.
    async fn mend(self: &Arc<Self>, place: Place, repo: Arc<Repo>, id: String, mut report: Report, tried: &mut Tried) -> Result<Report> {
        let other = if place == Place::First { Place::Copy } else { Place::First };
        let far = self.vault(place)?.is_far();
        if let Ok(v) = self.vault(other) {
            let (r, b) = (repo.clone(), id.clone());
            let done = blocking(move || r.repair_from(&b, &*v.get()?, &mut || Ok(()))).await;
            if tried.note(if other == Place::Copy { "the second copy" } else { "the first copy" }, done) {
                report = again(&repo, &id, report, Pause::new(self, far)).await?;
            }
        }
        if report.damage.iter().any(|d| is_disk(&d.disk) && !d.list)
            && let Some(done) = self.mend_from_disks(&repo, &id).await
            && tried.note("the disks of the machine", done.map_err(|e| anyhow::anyhow!(e.message)))
        {
            report = again(&repo, &id, report, Pause::new(self, far)).await?;
        }
        Ok(report)
    }

    /// `None` if the machine is not here. It can go on running: what it changed since then is simply not the same.
    async fn mend_from_disks(self: &Arc<Self>, repo: &Arc<Repo>, id: &str) -> Option<Result<HashSet<Id>>> {
        let (r, name) = (repo.clone(), id.to_string());
        let b = blocking(move || r.get(&name)).await.ok().filter(|b| !super::boxes::is_of_box(b))?;
        let (Some(vm), Of::Own) = self.owners().of(&b) else { return None };
        let e = self.entry(vm).ok()?;
        Some(self.read_from_disks(&e, repo, id).await)
    }

    async fn read_from_disks(self: &Arc<Self>, e: &Arc<Entry>, repo: &Arc<Repo>, id: &str) -> Result<HashSet<Id>> {
        let op = self.turn_of(e).await?;
        e.require_idle()?;
        let vm = e.vm();
        if vm.disks.is_empty() {
            return Ok(HashSet::new());
        }
        let (_occupied, busy) = Occupied::new(e, Job::Backup);
        if e.runtime().is_none() {
            drop(op);
            let images = self.drives(&vm).await?;
            let (helper, address) = self.helper(&self.vm_dir(vm.id), &images, false).await?;
            let done = put_back(repo, id, address, busy).await;
            helper.close().await?;
            return Ok(done?);
        }
        let done = match self.tap_as(e, &mut None, false, false).await {
            Ok((address, _)) => {
                drop(op);
                put_back(repo, id, address, busy).await.map_err(Error::from)
            }
            Err(err) => {
                drop(op);
                Err(err)
            }
        };
        let _op = e.op.lock().await;
        self.release(e).await?;
        done
    }
}

async fn again(repo: &Arc<Repo>, id: &str, before: Report, mut rest: Pause) -> Result<Report> {
    let (repo, id) = (repo.clone(), id.to_string());
    Ok(blocking(move || {
        repo.verify_repaired(&id, &before, &mut |_| {
            rest.take();
            Ok(())
        })
    })
    .await?)
}

async fn put_back(repo: &Arc<Repo>, id: &str, address: nbd::Address, busy: Arc<Busy>) -> anyhow::Result<HashSet<Id>> {
    let (repo, id) = (repo.clone(), id.to_string());
    blocking(move || {
        let mut disks: HashMap<String, Option<nbd::Client>> = HashMap::new();
        repo.repair_with(&id, &mut |name, at, buf| {
            anyhow::ensure!(!busy.cancelled(), "Cancelled");
            let disk = disks.entry(name.into()).or_insert_with(|| nbd::Client::connect(&address, &format!("disk{}", name.strip_prefix("disk-")?)).ok());
            // It may have fewer disks now, or a smaller one.
            let Some(c) = disk.as_mut().filter(|c| at + buf.len() as u64 <= c.size) else { return Ok(false) };
            c.read(at, buf)?;
            Ok(true)
        })
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::super::backup::tests::Lab;
    use super::super::second_copy::tests::{create, serve};
    use super::*;

    /// The pieces of data in a folder, and not the lists.
    fn large(dir: &Path) -> Vec<PathBuf> {
        let all = std::fs::read_dir(dir.join("chunks")).unwrap().flat_map(|s| std::fs::read_dir(s.unwrap().path()).unwrap()).map(|f| f.unwrap().path());
        all.filter(|p| p.metadata().unwrap().len() > 2000).collect()
    }

    /// Three pieces, each one different.
    async fn fill(lab: &Lab) {
        lab.0.start(100).await.unwrap();
        for at in 0..3 {
            lab.guest(0, &format!("write -P {} {at}M 1M", at + 1)).await;
        }
    }

    fn spoil(files: &[PathBuf]) {
        for f in files {
            let mut b = std::fs::read(f).unwrap();
            b[1000] ^= 1;
            std::fs::write(f, b).unwrap();
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_damaged_backup_is_repaired_from_the_disks_of_the_machine() {
        let lab = Lab::new().await;
        let (m, dir) = (lab.0.clone(), lab.1.join("backups"));
        fill(&lab).await;
        m.backup(100, false).await.unwrap();
        let id = lab.newest().await["id"].as_str().unwrap().to_string();
        let pieces = large(&dir);
        assert_eq!(pieces.len(), 3);
        // While it runs, and off.
        for off in [false, true] {
            if off {
                m.stop(100).await.unwrap();
            }
            spoil(&pieces);
            let said = m.verify_backup(Place::First, id.clone()).await.unwrap().unwrap();
            assert!(said.contains("damaged in 3 places") && said.contains("taken from the disks of the machine"), "{said}");
            assert_eq!(lab.newest().await["verified"]["damaged"], 0);
            assert!(m.entry(100).unwrap().busy.lock().unwrap().is_none() && !lab.1.join("vms/100/tapped.json").exists());
            assert_eq!(m.verify_backup(Place::First, id.clone()).await.unwrap(), None);
        }
        assert_eq!(m.restore_backup(id.clone(), None, false, vec![]).await.unwrap(), 101);
        lab.same_disks(100, 101).await;

        // Two that lack the same, asked for at once: neither gets in the way of the other.
        m.backup(100, false).await.unwrap();
        let second = lab.newest().await["id"].as_str().unwrap().to_string();
        assert_eq!(large(&dir).len(), 3);
        spoil(&pieces);
        let (a, b) = tokio::join!(m.verify_backup(Place::First, id.clone()), m.verify_backup(Place::First, second.clone()));
        assert!(a.is_ok() && b.is_ok(), "{a:?} {b:?}");
        m.delete_backup(Place::First, second).await.unwrap();

        // What changed since then cannot come from there, and the rest does.
        m.start(100).await.unwrap();
        lab.guest(0, "write -P 9 1M 1M").await;
        spoil(&pieces);
        let e = m.verify_backup(Place::First, id.clone()).await.unwrap_err().message;
        assert!(e.contains("damaged in one place, in disk-0 at byte 1048576. The rest of what it lacked was taken from the disks"), "{e}");
        assert_eq!(lab.newest().await["verified"]["damaged"], 1);
        // Without the machine there is nothing to look at.
        m.stop(100).await.unwrap();
        m.delete(100).await.unwrap();
        let e = m.verify_backup(Place::First, id).await.unwrap_err().message;
        assert!(e.contains("damaged in one place") && !e.contains("disks of the machine"), "{e}");
        lab.end().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_damaged_backup_is_repaired_from_the_other_copy_and_the_other_way_round() {
        let mut lab = Lab::new().await;
        serve(&mut lab, Some("vault"), true);
        let m = lab.0.clone();
        create(&m, Place::First).await;
        create(&m, Place::Copy).await;
        fill(&lab).await;
        m.backup(100, false).await.unwrap();
        m.copy_backups().await.unwrap();
        m.stop(100).await.unwrap();
        let id = lab.newest().await["id"].as_str().unwrap().to_string();
        let copy = m.copies().await.unwrap()["items"][0]["id"].as_str().unwrap().to_string();
        // The machine does not have it any more.
        m.delete(100).await.unwrap();
        for (place, folder, id, from) in [(Place::First, "vault", &id, "the second copy"), (Place::Copy, "second", &copy, "the first copy")] {
            spoil(&large(&lab.1.join(folder)));
            let said = m.verify_backup(place, id.clone()).await.unwrap().unwrap();
            assert!(said.contains(&format!("taken from {from}")), "{said}");
            assert_eq!(m.verify_backup(place, id.clone()).await.unwrap(), None);
        }
        // Damaged in both, and it says that both were looked at.
        spoil(&large(&lab.1.join("second")));
        m.verify_backup(Place::Copy, copy.clone()).await.unwrap().unwrap();
        spoil(&large(&lab.1.join("second")));
        spoil(&large(&lab.1.join("vault")));
        let e = m.verify_backup(Place::First, id).await.unwrap_err().message;
        assert!(e.contains("damaged in 3 places") && e.contains("The second copy did not have it"), "{e}");
    }
}
