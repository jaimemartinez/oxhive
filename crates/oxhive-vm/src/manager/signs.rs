//! Two clusters may see the same disks: one that went on alone, and the others, who were only cut off. The number of
//! a start does not tell whether the other one is still there, so each machine that runs from a shared location has a
//! sign beside its shared copy, `LOG.sign`, one for each cluster, which its node writes again as often as its
//! deadline is moved. Before starting it, the signs of the other clusters have to stay the same for longer than a lease.
//!
//! Within one cluster this does nothing: the lease decides.
//!
//! In a location kept in several nodes no signs are written: its stores know who has the disks, and its shared copy
//! which cluster started it. If both start it at once, only the last one can write in the disks.

use super::shared_copy::{LIMIT, folder, private_folder, refresh};
use super::storage::{aside, capital};
use super::*;
use axum::http::StatusCode;
use std::sync::atomic::AtomicU64;

/// A lease of 20 s, its margin of 2 s, and what a sign may be late.
const STILL: Duration = if cfg!(test) { Duration::from_millis(1500) } else { Duration::from_secs(30) };

/// A node is never this far behind its own cluster. Of a number without a cluster it is not known whose it is.
const UNNAMED: u64 = 20_000;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Sign {
    node: String,
    epoch: u64,
    /// Only so that it changes.
    count: u64,
    at: u64,
}

/// Of another cluster, by its log and the mark of the location.
pub(super) type Signs = BTreeMap<Whose, Vec<u8>>;
type Whose = (String, String);

struct Watched {
    sign: Vec<u8>,
    since: Instant,
    changed: bool,
}

#[derive(Default)]
pub(super) struct Others {
    /// The cluster that gives the orders. Empty if it does not say it.
    log: Mutex<String>,
    /// How far its log goes, as far as this node knows.
    applied: AtomicU64,
    watched: Mutex<BTreeMap<(u32, Whose), Watched>>,
    /// The highest number seen of each cluster.
    highest: Mutex<BTreeMap<String, u64>>,
    count: AtomicU64,
}

impl Others {
    pub(super) fn log(&self) -> String {
        self.log.lock().unwrap().clone()
    }

    pub(super) fn is_of(&self, log: &str, applied: u64) {
        // It becomes the name of a file.
        if log.is_empty() || is_safe_name(log, 64) {
            *self.log.lock().unwrap() = log.into();
            self.applied.store(applied, Ordering::SeqCst);
        }
    }

    /// Of one from before they had a name, it is not known whether it is another one.
    pub(super) fn note(&self, log: &str, epoch: u64) {
        if !log.is_empty() {
            let mut all = self.highest.lock().unwrap();
            let last = all.entry(log.into()).or_default();
            *last = (*last).max(epoch);
        }
    }

    /// With which some machine was started by another cluster.
    pub(super) fn highest(&self) -> u64 {
        let log = self.log();
        self.highest.lock().unwrap().iter().filter(|(l, _)| !log.is_empty() && **l != log).map(|(_, e)| *e).max().unwrap_or(0)
    }

    /// Why a number that is written keeps it from starting, if it does.
    pub(super) fn is_above(&self, log: &str, epoch: u64) -> Option<String> {
        let applied = self.applied.load(Ordering::SeqCst);
        // Within one cluster it is only this node that has not read it yet.
        let late = if log.is_empty() { UNNAMED } else { 0 };
        (applied > 0 && *self.log.lock().unwrap() != log && epoch > applied + late).then(|| format!("It was started with number {epoch} by another cluster, and this one goes by {applied}. It can start once this cluster is above, and the log of high availability says if that needs a person"))
    }

    /// Why it has to wait, if it does.
    fn look(&self, id: u32, now: &Signs) -> Option<String> {
        let mut watched = self.watched.lock().unwrap();
        watched.retain(|(i, k), _| *i != id || now.contains_key(k));
        let mut why = None;
        for (k, sign) in now {
            let w = watched.entry((id, k.clone())).or_insert_with(|| Watched { sign: sign.clone(), since: Instant::now(), changed: false });
            if w.sign != *sign {
                *w = Watched { sign: sign.clone(), since: Instant::now(), changed: true };
            }
            if w.since.elapsed() < STILL {
                let node = serde_json::from_slice::<Sign>(sign).map(|s| s.node).ok().filter(|n| !n.is_empty()).unwrap_or_else(|| "a node".into());
                why = Some(if w.changed {
                    format!("{node}, which is in another cluster, runs it now")
                } else {
                    format!("{node}, which is in another cluster, had it, and it is not known yet whether it still runs there. It takes {} s to know", STILL.as_secs())
                });
            }
        }
        why
    }
}

fn read_signs(dir: &Path, server: &str) -> anyhow::Result<Vec<(String, Vec<u8>)>> {
    if !refresh(dir, server)? {
        return Ok(vec![]);
    }
    let mut all = vec![];
    for f in std::fs::read_dir(dir)? {
        let f = f?;
        if let Some(log) = f.file_name().to_str().and_then(|n| n.strip_suffix(".sign")) {
            match std::fs::read(f.path()) {
                Ok(b) => all.push((log.to_string(), b)),
                // Whoever wrote it has just taken it away.
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
    }
    Ok(all)
}

/// It is not kept through a power cut, which is no loss: it counts only while it changes.
fn write_sign(dir: &Path, log: &str, server: &str, sign: &[u8]) -> anyhow::Result<()> {
    private_folder(dir)?;
    let new = dir.join(format!(".{log}-{server}"));
    std::fs::write(&new, sign)?;
    let sign = dir.join(format!("{log}.sign"));
    match std::fs::rename(new, &sign) {
        // Those that waited for a drive that did not answer go on at once, and the first one took what all of them had written.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && sign.exists() => Ok(()),
        r => Ok(r?),
    }
}

fn busy(why: String) -> Error {
    Error { status: StatusCode::LOCKED, message: why }
}

impl Manager {
    /// The signs that other clusters have left for a machine. `mark` is the location with its shared copy, which has to answer.
    async fn signs_of_others(&self, id: u32, identity: &str, mark: &str) -> Result<Signs> {
        let (log, mut all) = (self.ha.others.log(), Signs::new());
        for site in self.storage.common() {
            let seen = async {
                self.free_in(&site).await.map_err(|e| e.message)?;
                if site.is_replicated() {
                    return self.sign_in_store(&site, id, identity).await.map(|s| s.into_iter().collect()).map_err(|e| format!("{}: {e:#}", site.words()));
                }
                let (dir, server) = (folder(&site, id, identity), self.storage.server().to_string());
                aside(LIMIT, move || read_signs(&dir, &server)).await.ok_or(format!("{} does not answer", site.words()))?.map_err(|e| format!("{}: {e:#}", site.words()))
            };
            match seen.await {
                Ok(l) => all.extend(l.into_iter().filter(|(l, _)| *l != log).map(|(l, s)| ((l, site.mark().to_string()), s))),
                Err(e) if site.mark() == mark => return Err(Error::conflict(capital(&e))),
                Err(_) => {}
            }
        }
        Ok(all)
    }

    /// What would be written of whoever has its replicated disks, with the cluster that started it. It changes while they are in
    /// use, and stays the same if that node does not answer.
    async fn sign_in_store(&self, site: &storage::Site, id: u32, identity: &str) -> anyhow::Result<Option<(String, Vec<u8>)>> {
        let Some((vm, log, node, epoch)) = self.shelved_by(site, id, identity).await? else { return Ok(None) };
        if log.is_empty() || log == self.ha.others.log() {
            return Ok(None);
        }
        let count = match self.has_elsewhere(&vm).await.map_err(|e| anyhow::anyhow!(e.message))? {
            None => return Ok(None),
            Some(false) => 0,
            Some(true) => self.ha.others.count.fetch_add(1, Ordering::SeqCst) + 1,
        };
        Ok(Some((log, serde_json::to_vec(&Sign { node, epoch, count, at: 0 })?)))
    }

    /// Nothing, if no other cluster runs it nor may be running it. It starts to be known with the first question.
    pub(super) async fn require_no_other(&self, id: u32, identity: &str, mark: Option<&str>) -> Result<Signs> {
        let Some(mark) = mark.filter(|_| !self.ha.others.log().is_empty() && is_safe_name(identity, 64)) else { return Ok(Signs::new()) };
        let now = self.signs_of_others(id, identity, mark).await?;
        self.ha.others.look(id, &now).map_or(Ok(now), |why| Err(busy(why)))
    }

    /// The last thing before it starts: whoever does the same at this moment sees this sign, or this one sees theirs.
    pub(super) async fn take_from_others(&self, id: u32, identity: &str, mark: Option<&str>, epoch: u64, seen: &Signs) -> Result<()> {
        let Some(mark) = mark.filter(|_| !self.ha.others.log().is_empty() && is_safe_name(identity, 64)) else { return Ok(()) };
        self.write_sign(id, identity, mark, epoch).await?;
        let now = self.signs_of_others(id, identity, mark).await?;
        if now == *seen {
            return Ok(());
        }
        self.ha.others.look(id, &now);
        if let Some(site) = self.storage.common().into_iter().find(|s| s.mark() == mark && !s.is_replicated()) {
            let file = folder(&site, id, identity).join(format!("{}.sign", self.ha.others.log()));
            let _ = aside(LIMIT, move || std::fs::remove_file(file)).await;
        }
        Err(busy("A node of another cluster is starting it at this moment".into()))
    }

    pub(super) async fn write_sign(&self, id: u32, identity: &str, mark: &str, epoch: u64) -> Result<()> {
        let lost = || Error::conflict("The storage location with its shared configuration does not answer");
        let site = self.storage.common().into_iter().find(|s| s.mark() == mark).ok_or_else(lost)?;
        self.free_in(&site).await?;
        if site.is_replicated() {
            return Ok(());
        }
        let (dir, log, server) = (folder(&site, id, identity), self.ha.others.log(), self.storage.server().to_string());
        let sign = Sign { node: System::host_name().unwrap_or_default(), epoch, count: self.ha.others.count.fetch_add(1, Ordering::SeqCst), at: crate::tasks::now() };
        let sign = serde_json::to_vec(&sign)?;
        aside(LIMIT, move || write_sign(&dir, &log, &server, &sign)).await.ok_or_else(lost)?.map_err(|e| Error::conflict(format!("Its sign in the shared location could not be written: {e:#}")))
    }

    /// While it runs here with a deadline. Nobody waits for it: a drive that hangs does not take the machine down.
    pub(super) fn sign_soon(self: &Arc<Self>, e: &Arc<Entry>, epoch: u64) {
        let (vm, r) = (e.vm(), self.record_of(e));
        let (Some(mark), Some(identity)) = (r.shared, vm.identity) else { return };
        if self.ha.others.log().is_empty() || e.ha.signing.swap(true, Ordering::SeqCst) {
            return;
        }
        let (this, e) = (self.clone(), e.clone());
        tokio::spawn(async move {
            if let Err(err) = this.write_sign(vm.id, &identity, &mark, epoch).await {
                eprintln!("Warning: machine {}: {}", vm.id, err.message);
            }
            e.ha.signing.store(false, Ordering::SeqCst);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn several_that_were_waiting_write_the_same_sign() {
        let dir = std::env::temp_dir().join(format!("oxhive-signs-{}", std::process::id()));
        for _ in 0..50 {
            std::thread::scope(|s| {
                let all: Vec<_> = (0..8).map(|n| (n, dir.clone())).map(|(n, dir)| s.spawn(move || write_sign(&dir, "log", "server", format!("{n}").as_bytes()))).collect();
                all.into_iter().for_each(|t| t.join().unwrap().unwrap());
            });
            assert!(dir.join("log.sign").exists());
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }
}
