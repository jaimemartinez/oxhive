//! What is left of the locks of this node when an NFS server forgets them.
//!
//! The server gives a client away after its lease (90 seconds in Linux) without a word from it, and the kernel of the client then
//! refuses what is read or written through each file that had a lock. The lock of our folder is only held, so nobody would notice:
//! something is written through it at each look. If it was forgotten it is taken again. The disks of the machines that were running
//! may have been left without theirs, and QEMU cannot be made to take them again without risk: what it had not saved may be gone
//! too (`failed.rs`). So each of those machines is in doubt, and no other node may use its disks, until another node sees that they
//! are locked or its process is another one.

use super::*;

/// The process of a machine, and whether nobody else may use its disks. If not, it is only asked.
type Doubt = (u32, bool);

#[derive(Default)]
pub(super) struct Lapse {
    /// Our lock is a new one and nobody has looked yet at the machines that were running. `true` if the one before was forgotten.
    fresh: Mutex<Option<bool>>,
    doubts: Mutex<BTreeMap<u32, Doubt>>,
    /// What the other nodes read does not say it yet.
    untold: AtomicBool,
}

impl Lapse {
    pub(super) fn renewed(&self, forgotten: bool) {
        let mut fresh = self.fresh.lock().unwrap();
        *fresh = Some(forgotten || *fresh == Some(true));
    }

    pub(super) fn is_untold(&self) -> bool {
        self.untold.load(Ordering::SeqCst)
    }
}

pub(super) fn is_nfs(root: &Path) -> bool {
    std::fs::canonicalize(root).is_ok_and(|p| crate::nfs::is_on_nfs(&p))
}

/// It reaches the server, whatever this computer remembers of the file.
fn touch(file: &File) -> std::io::Result<()> {
    #[cfg(unix)]
    std::os::unix::fs::FileExt::write_all_at(file, b"-", 0)?;
    file.sync_data()
}

fn is_refused(r: &std::io::Result<()>) -> bool {
    r.as_ref().is_err_and(|e| e.raw_os_error() == Some(5))
}

/// Whether the server no longer has the lock that this file had. It is an error if it does not take it from anybody.
pub(super) fn is_forgotten(held: &File, name: &Path, root: &Path) -> anyhow::Result<bool> {
    #[cfg(test)]
    if std::fs::remove_file(root.join("forgets-locks")).is_ok() {
        return Ok(true);
    }
    if !is_nfs(root) || !is_refused(&touch(held)) {
        return Ok(false);
    }
    let other = touch(&File::options().write(true).open(name)?);
    if is_refused(&other) {
        other.context("the drive returns an error when something is written")?;
    }
    Ok(true)
}

/// Whether a QEMU that writes has it open, as the server says: these are the locks of who writes and of who lets nobody else write.
#[cfg(unix)]
fn is_in_use(file: &Path) -> std::io::Result<bool> {
    use rustix::process::{Flock, FlockOffsetType, FlockType, fcntl_getlk};
    let file = File::open(file)?;
    for start in [101, 201] {
        let one = Flock { start, length: 1, pid: None, typ: FlockType::WriteLock, offset_type: FlockOffsetType::Set };
        if fcntl_getlk(&file, &one)?.is_none() {
            return Ok(false);
        }
    }
    Ok(true)
}

#[cfg(not(unix))]
fn is_in_use(_: &Path) -> std::io::Result<bool> {
    Err(std::io::ErrorKind::Unsupported.into())
}

impl Manager {
    /// For another node: whether it sees that the disks of a machine of its own are locked. Nothing if it is not known.
    pub(in crate::manager) async fn locked_here(&self, mark: &str, files: Vec<String>) -> Option<bool> {
        let site = self.storage.sites().into_iter().find(|s| s.name().is_some() && s.has_a_lock() && s.mark() == mark)?;
        // They become paths.
        let right = |f: &String| f.split_once('/').is_some_and(|(s, f)| is_safe_name(s, 64) && is_safe_name(f, 128));
        if site.stuck.load(Ordering::Relaxed) || files.is_empty() || files.len() > 64 || !files.iter().all(right) {
            return None;
        }
        let root = site.root().to_path_buf();
        let look = move || {
            #[cfg(test)]
            if root.join("no-disk-locks").exists() {
                return Some(false);
            }
            let seen: std::io::Result<Vec<bool>> = files.iter().map(|f| is_in_use(&root.join(FOLDER).join(f))).collect();
            seen.ok().map(|l| !l.contains(&false))
        };
        aside(Duration::from_secs(5), look).await?
    }

    /// After our lock was taken, and before anybody is told that it is held.
    pub(super) fn note_lapse(&self, s: &Site) {
        let mut doubts = s.lapse.doubts.lock().unwrap();
        let Some(forgotten) = s.lapse.fresh.lock().unwrap().take() else { return };
        for e in self.entries() {
            let Some(r) = e.runtime() else { continue };
            if e.vm().disks.iter().any(|d| d.place.as_ref().is_some_and(|p| Some(p.location.as_str()) == s.name())) {
                let before = doubts.get(&e.vm().id).is_some_and(|(pid, barred)| *pid == r.pid && *barred);
                doubts.insert(e.vm().id, (r.pid, forgotten || before));
            }
        }
        if doubts.values().any(|(_, barred)| *barred) {
            s.lapse.untold.store(true, Ordering::SeqCst);
        }
    }

    /// The location where its disks may have no lock while it runs. Then no other node may use them.
    pub(in crate::manager) fn unlocked_in(&self, e: &Entry) -> Option<String> {
        let (id, pid) = (e.vm().id, e.runtime()?.pid);
        self.storage.sites().iter().inspect(|s| self.note_lapse(s)).find(|s| s.lapse.doubts.lock().unwrap().get(&id) == Some(&(pid, true))).and_then(|s| s.name().map(String::from))
    }

    /// Asks the other nodes about the machines in doubt, and leaves it written for them.
    pub(in crate::manager) async fn settle_lapses(&self) {
        for s in self.storage.sites().into_iter().filter(|s| s.name().is_some() && s.has_a_lock()) {
            self.note_lapse(&s);
            let doubts = s.lapse.doubts.lock().unwrap().clone();
            if doubts.is_empty() && !s.lapse.is_untold() || s.stuck.load(Ordering::Relaxed) {
                continue;
            }
            for (id, was) in &doubts {
                let e = self.entry(*id).ok().filter(|e| e.runtime().is_some_and(|r| r.pid == was.0));
                let seen = match &e {
                    // Whoever runs now opened its disks again.
                    None => Some(true),
                    // Its disks are passing from one to the other.
                    Some(e) if e.moving.lock().unwrap().is_some() => None,
                    Some(e) => self.locked_for_others(&s, &e.vm()).await,
                };
                let mut now = s.lapse.doubts.lock().unwrap();
                if let Some(seen) = seen.filter(|_| now.get(id) == Some(was)) {
                    if seen { now.remove(id) } else { now.insert(*id, (was.0, true)) };
                }
            }
            let mut told = true;
            for e in doubts.keys().filter_map(|id| self.entry(*id).ok()) {
                if let Err(err) = self.share_doubt(&e).await {
                    eprintln!("Warning: machine {}: {}", e.vm().id, err.message);
                    told = false;
                }
            }
            // One that came meanwhile is told the next time.
            let now = s.lapse.doubts.lock().unwrap();
            if told && now.iter().all(|(id, (_, barred))| !barred || doubts.contains_key(id)) {
                s.lapse.untold.store(false, Ordering::SeqCst);
            }
        }
    }

    /// One that sees them is enough: the lock is in the server.
    async fn locked_for_others(&self, s: &Site, vm: &Vm) -> Option<bool> {
        let files: Vec<String> = vm.disks.iter().filter_map(|d| d.place.as_ref()).filter(|p| Some(p.location.as_str()) == s.name()).map(|p| p.file.clone()).collect();
        let peers: Vec<_> = self.nodes.peers().into_iter().filter(|p| p.address.is_some()).collect();
        let said = join_all(peers.iter().map(|p| self.locked_there(p, s.mark(), &files))).await;
        let said: Vec<bool> = said.into_iter().filter_map(|r| r.ok().flatten()).collect();
        said.iter().copied().reduce(|a, b| a || b)
    }

    /// What the page of storage says of them.
    pub(super) fn lapse_warning(&self, s: &Site) -> Option<String> {
        // The data folder has none, as the machines that are well.
        s.name()?;
        let names: Vec<_> = self.entries().iter().filter(|e| self.unlocked_in(e).as_deref() == s.name()).map(|e| format!("{} ({})", e.vm().settings.name, e.vm().id)).collect();
        (!names.is_empty()).then(|| format!("Its server forgot the locks of this node, and the disks of these machines may have none now: {}. {UNLOCKED}", names.join(", ")))
    }
}

pub(in crate::manager) const UNLOCKED: &str = "Until each one is stopped by force and started again, or another node sees that its disks are locked, it does not move to another node without its disks and no other node starts it";
