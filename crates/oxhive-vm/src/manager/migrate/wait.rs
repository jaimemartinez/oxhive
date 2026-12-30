//! A move waits for a drive that does not answer yet, instead of being refused.
//!
//! An NFS server lends a file to a node that reads it, and takes it back before another one writes on it. After a cut it
//! may take minutes to do so, and until then it answers "later" to whoever writes. That one waits inside the kernel, with
//! the folder closed for everybody else of its node. Reading the drive goes well meanwhile, so nothing else tells it.
//!
//! The machine goes on running, and nothing of it is held: it can be stopped, or its move cancelled.

use super::*;

/// How long a move waits for the drives of its machine.
const DRIVE: Duration = Duration::from_secs(if cfg!(test) { 20 } else { 180 });
/// A drive that takes longer than this to answer is waited for.
pub(in crate::manager) const SOON: Duration = Duration::from_secs(2);

/// A move that was asked for and has not begun.
pub(in crate::manager) struct Wait {
    /// Fingerprint of the node where it goes.
    node: String,
    /// What it waits for. Nothing while it is only looked at whether it can go.
    note: Mutex<Option<String>>,
    cancel: AtomicBool,
    begun: AtomicBool,
}

impl Wait {
    fn go_on(&self) -> Result<()> {
        if self.cancel.load(Ordering::SeqCst) { Err(Error::conflict("Migration cancelled")) } else { Ok(()) }
    }

    /// From here on the move has a record of its own, which is what is cancelled. Call it once that one can be seen.
    pub(super) fn begin(&self, m: &Move) {
        self.begun.store(true, Ordering::SeqCst);
        if self.cancel.load(Ordering::SeqCst) {
            m.cancel.store(true, Ordering::SeqCst);
        }
    }

    pub(super) fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }

    /// With the same names as one that has begun.
    pub(super) fn view(&self, m: &Manager, vm: &Vm, live: bool) -> Option<Value> {
        let note = self.note.lock().unwrap().clone()?;
        Some(json!({
            "pause_ms": null, "would_ms": null, "id": "", "vm": vm.id, "name": vm.settings.name, "node": m.nodes.name(&self.node), "stage": Copying, "live": live, "stays": true,
            "phase": "waiting", "done": 0, "total": 0, "note": note, "decide": false,
        }))
    }
}

impl crate::tasks::Count for Wait {
    fn told(&self) -> Option<crate::tasks::Progress> {
        let doing = self.note.lock().unwrap().clone().filter(|_| !self.begun.load(Ordering::SeqCst))?;
        Some(crate::tasks::Progress { doing: Some(doing), waiting: true, stopping: self.cancel.load(Ordering::SeqCst), ..Default::default() })
    }
}

struct Waiting<'a>(&'a Entry, Arc<Wait>);

impl<'a> Waiting<'a> {
    fn new(e: &'a Entry, node: &str) -> Result<Self> {
        let mut now = e.waiting.lock().unwrap();
        if now.is_some() {
            return Err(Error::conflict("This machine is already being moved"));
        }
        let w = Arc::new(Wait { node: node.into(), note: Default::default(), cancel: Default::default(), begun: Default::default() });
        *now = Some(w.clone());
        Ok(Self(e, w))
    }
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        *self.0.waiting.lock().unwrap() = None;
    }
}

/// Whether all that prevents it is a location that does not answer, here or at the other node.
fn is_silence(why: &str) -> bool {
    // Said as well of the disks that several nodes keep.
    let mut words = why.split(". ").map(|w| w.trim_end_matches(stay::NOT_NOW).trim_end());
    words.all(|w| w.contains("ocation ") && w.ends_with("does not answer") || w.starts_with("If it is a network drive"))
}

pub(in crate::manager) fn waiting_for(words: &str) -> String {
    format!("Waiting for {words}: it does not finish what was asked of it. Its server may still be recovering")
}

impl Manager {
    pub async fn migrate(self: &Arc<Self>, id: u32, trip: Trip) -> Result<String> {
        let e = self.entry(id)?;
        let waiting = Waiting::new(&e, &trip.node)?;
        crate::tasks::place(&format!("To node {}", self.nodes.name(&trip.node)));
        crate::tasks::follow(&waiting.1, Some(format!("POST /vms/{id}/migrate/cancel")));
        let (w, until, ran) = (&waiting.1, Instant::now() + DRIVE, e.runtime().is_some());
        // What is copied does not need that the other node sees the drive, nor to write in it.
        let stays = trip.location.is_none() && trip.disks != Some(Disks::Copy);
        let mut tries = 1;
        loop {
            if stays {
                self.wait_for_drives(&e, w, until).await?;
            }
            let err = match crate::tasks::apart(|| self.migrate_now(&e, trip.clone(), w)).await {
                // It stayed as it was, so the whole move is made again.
                Err(err) if err.message.contains(super::vars::RESTLESS) && tries < super::vars::TRIES => {
                    tries += 1;
                    println!("Machine {id} is moved again, {tries} of {}: {}", super::vars::TRIES, err.message);
                    Error::conflict(super::vars::RESTLESS)
                }
                Err(err) if stays && !w.begun.load(Ordering::SeqCst) && is_silence(&err.message) && Instant::now() < until => err,
                done => return done,
            };
            *w.note.lock().unwrap() = Some(format!("{}. It is tried again", err.message));
            tokio::time::sleep(Duration::from_secs(1)).await;
            w.go_on()?;
            if e.runtime().is_some() != ran {
                return Err(Error::conflict(CHANGED));
            }
        }
    }

    async fn wait_for_drives(&self, e: &Entry, w: &Wait, until: Instant) -> Result<()> {
        let ran = e.runtime().is_some();
        while let Some(words) = self.silent_place(e, SOON).await {
            w.go_on()?;
            if Instant::now() >= until {
                return Err(Error::conflict(format!("{} does not answer, and it was waited for during {} s. Try again once it does", storage::capital(&words), DRIVE.as_secs())));
            }
            *w.note.lock().unwrap() = Some(waiting_for(&words));
            // Its look goes on by itself, and this hears of its end.
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        if e.runtime().is_some() != ran {
            return Err(Error::conflict(CHANGED));
        }
        w.go_on()
    }

    /// The first location of its disks that does not do, within `limit`, what a move has to do there. There is never more than
    /// one look at a time for each machine, however many times it is asked: the kernel does not let go of one that hangs.
    pub(in crate::manager) async fn silent_place(&self, e: &Entry, limit: Duration) -> Option<String> {
        let (vm, shared, until) = (e.vm(), self.record_of(e).shared, tokio::time::Instant::now() + limit);
        let places: std::collections::BTreeSet<_> = vm.disks.iter().filter_map(|d| d.place.as_ref()).map(|p| &p.location).collect();
        for l in places {
            let Some(site) = self.storage.site(Some(l)).ok().filter(|s| !s.is_replicated()) else { continue };
            let Ok(name) = crate::auth::random_hex(16) else { continue };
            let server = self.storage.server().to_string();
            let file = site.disks().join(&server).join(format!("move-{name}"));
            let copy = vm.identity.as_deref().filter(|_| shared.as_deref() == Some(site.mark())).map(|i| shared_copy::folder(&site, vm.id, i));
            let look = async {
                let turn = e.looking.clone().lock_owned().await;
                storage::aside(limit, move || {
                    let _turn = turn;
                    // What goes wrong is told, with its reason, by whoever needs it.
                    if std::fs::File::options().write(true).create_new(true).open(&file).is_ok() {
                        let _ = std::fs::remove_file(&file);
                    }
                    if let Some(dir) = copy {
                        let _ = shared_copy::try_folder(&dir, &server);
                    }
                }).await
            };
            if tokio::time::timeout_at(until, look).await.ok().flatten().is_none() {
                return Some(site.words());
            }
        }
        None
    }
}

const CHANGED: &str = "The machine was started or switched off while its move waited for its storage: ask for it again";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_silence_is_waited_for() {
        for yes in ["Location nas does not answer", "On b: Location nas does not answer", "Location nas does not answer. On b: Location nas does not answer",
            "Location nas does not answer. If it is a network drive, check the connection and the server that shares it"] {
            assert!(is_silence(yes), "{yes}");
            // As the node that they go to says it of the disks that several nodes keep.
            let kept = format!("{yes} {}", stay::NOT_NOW);
            assert!(is_silence(&kept), "{kept}");
        }
        for no in ["", "Location nas does not answer. It has a device of this node", "QEMU does not answer", "On b: Location nas has the mark of the one of the other node", "Nothing can be written in location nas: no space"] {
            assert!(!is_silence(no), "{no}");
            assert!(!is_silence(&format!("{no} {}", stay::NOT_NOW)), "{no}");
        }
    }
}
