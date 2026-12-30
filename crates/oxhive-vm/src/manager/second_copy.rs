//! Copies of the backups in a second repository, on another drive.
//!
//! It never makes a backup fail and never deletes anything there. What is known about the
//! copies is kept here too, so that listing the backups does not wait for a slow or absent drive.

use super::backup::{Busy, Job, blocking, damage, item};
use super::template::RESERVE;
use super::*;
use crate::tasks::{Tasks, now};
use anyhow::ensure;
use oxhive_backup::{Repo, Selection, Synced, no_answer};
use std::collections::{BTreeSet, HashSet};
use std::sync::atomic::Ordering;

const CANCELLED: &str = "Copy cancelled";
const CHECK: Duration = Duration::from_secs(60);
/// A drive that takes longer than this to answer is given for disconnected.
const PATIENCE: Duration = Duration::from_secs(20);
const RETRY: Duration = Duration::from_secs(3600);
/// After a drive stopped answering in the middle of a copy, and answers again: what is waited before each new attempt. Then, `RETRY`.
const AGAIN: [Duration; 3] = [Duration::ZERO, Duration::from_secs(300), Duration::from_secs(1200)];
const SILENT: &str = "Its drive does not answer. See that the computer that has it is on, and its network. When it answers, it goes on by itself";

/// What the system says when it gives up a network drive, and may be over in a while. A disk that breaks says the first one too.
fn of_the_network(e: &anyhow::Error) -> bool {
    use std::io::ErrorKind::*;
    let codes = [5, 112]; // EIO and EHOSTDOWN have no name.
    let kinds = [TimedOut, WouldBlock, HostUnreachable, NetworkUnreachable, NetworkDown, NotConnected, ConnectionReset, ConnectionAborted, StaleNetworkFileHandle];
    e.chain().filter_map(|e| e.downcast_ref::<std::io::Error>()).any(|e| kinds.contains(&e.kind()) || cfg!(target_os = "linux") && e.raw_os_error().is_some_and(|c| codes.contains(&c)))
}

/// The state of the copies the last time the second repository was seen.
#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct Known {
    location: PathBuf,
    /// When everything was copied without failures.
    at: Option<u64>,
    /// Why the last attempt stopped.
    error: Option<String>,
    /// Ids in the first repository.
    copied: BTreeSet<String>,
    failed: BTreeMap<String, String>,
}

struct Running {
    busy: Arc<Busy>,
    backup: Mutex<String>,
}

impl crate::tasks::Count for Running {
    fn told(&self) -> Option<crate::tasks::Progress> {
        // The bytes are of this one: how many are left is not known before looking at each.
        let one = Some(self.backup.lock().unwrap().clone()).filter(|b| !b.is_empty());
        Some(crate::tasks::Progress { doing: one.map(|b| format!("Copying backup {b}")), ..self.busy.told()? })
    }
}

type Slot = Mutex<Option<Arc<Running>>>;

/// While it exists, a copy is under way.
struct Turn<'a>(&'a Slot, Arc<Running>);

impl<'a> Turn<'a> {
    fn new(slot: &'a Slot) -> Self {
        let r = Arc::new(Running { busy: Busy::new(Job::Backup), backup: Default::default() });
        crate::tasks::follow(&r, Some("POST /backups/copy/cancel".into()));
        *slot.lock().unwrap() = Some(r.clone());
        Self(slot, r)
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        // The thread that copies may go on without us, for example when the server closes.
        self.1.busy.cancel();
        *self.0.lock().unwrap() = None;
    }
}

#[derive(Default)]
pub(super) struct Copies {
    pub(super) known: Mutex<Known>,
    /// State of the second repository, reason, free bytes and whether it shares the drive of the first.
    pub(super) seen: Mutex<Value>,
    copying: Slot,
    bringing: Slot,
    pub(super) turn: tokio::sync::Mutex<()>,
    pub(super) wake: tokio::sync::Notify,
    /// Copies in a row that ended because a drive did not answer, or the system gave it up.
    unanswered: AtomicUsize,
}

impl Copies {
    pub(super) fn load(data: &Path, second: Option<&Vault>) -> Self {
        let known: Option<Known> = std::fs::read(data.join("backup-copy.json")).ok().and_then(|b| serde_json::from_slice(&b).ok());
        let known = known.filter(|k| second.is_some_and(|s| s.location() == k.location)).unwrap_or_default();
        Self { known: Mutex::new(known), seen: Mutex::new(json!({ "state": "checking" })), ..Default::default() }
    }

    /// The threads that copy notice it at the next chunk.
    pub(super) fn cancel(&self) {
        for slot in [&self.copying, &self.bringing] {
            if let Some(r) = &*slot.lock().unwrap() {
                r.busy.cancel();
            }
        }
    }
}

fn progress(slot: &Slot) -> Option<Value> {
    let r = slot.lock().unwrap().clone()?;
    let mut v = r.busy.view();
    v["backup"] = json!(*r.backup.lock().unwrap());
    Some(v)
}

/// Everything that `to` lacks. A shared destination may hold backups of others, so nothing is
/// chosen or deleted by owner.
fn copy(from: &Repo, to: &Repo, to_dir: &Path, r: &Running) -> anyhow::Result<Synced> {
    let mut steps = 0u32;
    from.sync(to, &Selection { loose: Some(replicas::is_point), ..Default::default() }, &mut |s| {
        ensure!(!r.busy.cancelled(), CANCELLED);
        let mut backup = r.backup.lock().unwrap();
        if *backup != s.backup {
            *backup = s.backup.into();
        }
        // The last step of each backup is only to be able to cancel before it is written.
        if s.total > 1 {
            r.busy.done.store(s.done, Ordering::Relaxed);
            r.busy.total.store(s.total, Ordering::Relaxed);
        }
        // Far away it is the storage that says when it is full.
        if !to.far() && steps.is_multiple_of(64) {
            let free = match to.free()? {
                Some(free) => free,
                None => free_space(to_dir)?,
            };
            ensure!(free >= RESERVE, "there is not enough free space in the destination: delete old copies there or use a bigger drive");
        }
        steps += 1;
        Ok(())
    })
}

/// An error if some could not be copied; the others were. If not, what is worth knowing.
fn all_copied(s: &Synced) -> Result<Option<String>> {
    match s.failed.first() {
        None => Ok(s.resent()),
        Some((id, e)) => Err(anyhow::anyhow!("{} could not be copied, the first {id}: {e:#}", s.failed.len()).into()),
    }
}

impl Manager {
    /// The one there is now: somebody can change it at any moment.
    pub(super) fn second_place(&self) -> Option<Arc<Vault>> {
        self.second.read().unwrap().clone()
    }

    fn second(&self) -> Result<Arc<Vault>> {
        self.second_place().ok_or_else(|| Error::bad("There is no second repository yet: choose where to copy the backups in \"Backups\""))
    }

    pub(super) fn vault(&self, place: Place) -> Result<Arc<Vault>> {
        if place == Place::First { Ok(self.first.clone()) } else { self.second() }
    }

    /// Updates what is known about each copy, from what is really there.
    fn refresh_copies(&self, from: &Repo, to: &Repo, change: impl FnOnce(&mut Known)) -> anyhow::Result<()> {
        let there: HashSet<String> = to.list()?.0.into_iter().map(|l| l.origin).collect();
        let (mine, unreadable) = from.list()?;
        let mut k = self.copies.known.lock().unwrap();
        change(&mut k);
        k.location = self.second_place().map(|s| s.location()).unwrap_or_default();
        k.copied = mine.iter().filter(|l| there.contains(&l.origin)).map(|l| l.backup.id.clone()).collect();
        let Known { failed, copied, .. } = &mut *k;
        failed.retain(|id, _| !copied.contains(id) && (unreadable.contains(id) || mine.iter().any(|l| l.backup.id == *id)));
        write_atomic(&self.data.join("backup-copy.json"), &serde_json::to_vec(&*k)?)
    }

    /// One that arrived outside of `copy_backups`, and those that are not here any more.
    pub(super) fn note_copied(&self, id: &str, gone: &[String]) -> anyhow::Result<()> {
        let mut k = self.copies.known.lock().unwrap();
        // Of a new place only this is known. Whoever looks at it finds the rest.
        let here = self.second_place().map(|s| s.location()).unwrap_or_default();
        if here != k.location {
            *k = Known { location: here, ..Default::default() };
        }
        k.copied.insert(id.into());
        k.failed.remove(id);
        k.copied.retain(|i| !gone.contains(i));
        write_atomic(&self.data.join("backup-copy.json"), &serde_json::to_vec(&*k)?)
    }

    /// Copies what is missing in the second repository. It can be repeated: it goes on from there.
    pub async fn copy_backups(self: &Arc<Self>) -> Result<Option<String>> {
        let second = self.second()?;
        let _one = crate::tasks::waited(self.copies.turn.lock(), "Waiting for what is being done with the second repository to end").await;
        let turn = Turn::new(&self.copies.copying);
        let (this, r) = (self.clone(), turn.1.clone());
        let done = blocking(move || {
            this.first.wait_for_its_drive();
            second.wait_for_its_drive();
            let (from, to) = (this.first.get()?, second.get()?);
            this.match_holds(&from, &to)?;
            let done = copy(&from, &to, &second.dir, &r);
            let cancelled = r.busy.cancelled();
            // The drive may be gone by now, and that must not hide the first error.
            let noted = this.refresh_copies(&from, &to, |k| match &done {
                Ok(s) => {
                    k.failed = s.failed.iter().map(|(id, e)| (id.clone(), format!("{e:#}"))).collect();
                    k.error = None;
                    if s.failed.is_empty() {
                        k.at = Some(now());
                    }
                }
                Err(_) if cancelled => k.error = None,
                Err(e) => {
                    k.error = Some(format!("{e:#}"));
                    let backup = r.backup.lock().unwrap().clone();
                    if !backup.is_empty() {
                        k.failed.insert(backup, format!("{e:#}"));
                    }
                }
            });
            let done = done?;
            noted?;
            this.tidy_copies(&from, &to)?;
            Ok(done)
        })
        .await;
        match done {
            Ok(s) => {
                self.copies.unanswered.store(0, Ordering::Relaxed);
                all_copied(&s)
            }
            Err(_) if turn.1.busy.cancelled() => Err(Error::conflict(CANCELLED)),
            Err(e) => {
                self.went_while_copying(&e);
                let e = if no_answer(&e) {
                    self.copies.unanswered.fetch_add(1, Ordering::Relaxed);
                    anyhow::Error::new(NotNow(format!("{}. What was copied is kept, and the rest is copied when it answers", e.root_cause())))
                } else {
                    let n = if of_the_network(&e) { self.copies.unanswered.load(Ordering::Relaxed) + 1 } else { 0 };
                    self.copies.unanswered.store(n, Ordering::Relaxed);
                    e
                };
                self.copies.known.lock().unwrap().error = Some(format!("{e:#}"));
                Err(e.into())
            }
        }
    }

    /// A network drive that says that it is not there ends what waited for it. Until somebody looks again, it is not as it was seen before.
    fn went_while_copying(&self, e: &anyhow::Error) {
        if (no_answer(e) || of_the_network(e)) && self.second_place().is_some_and(|s| !s.is_far()) {
            let mut seen = self.copies.seen.lock().unwrap();
            (seen["state"], seen["message"], seen["silent_since"]) = (json!("absent"), json!(SILENT), json!(now()));
        }
    }

    pub fn cancel_copies(&self) -> Result<()> {
        match (&*self.copies.copying.lock().unwrap(), &*self.copies.bringing.lock().unwrap()) {
            (None, None) => return Err(Error::conflict("Nothing is being copied")),
            (a, b) => a.iter().chain(b).for_each(|r| r.busy.cancel()),
        }
        Ok(())
    }

    /// Brings the backups of the repository there was before, for example an unencrypted one,
    /// and reads them back. The old folder is left as it was.
    pub async fn bring_backups(self: &Arc<Self>) -> Result<Option<String>> {
        let _one = self.copies.turn.lock().await;
        let turn = Turn::new(&self.copies.bringing);
        let (this, r) = (self.clone(), turn.1.clone());
        let done = blocking(move || {
            let (from, to) = (this.first.open_previous()?, this.first.get()?);
            let s = copy(&from, &to, &this.first.dir, &r)?;
            // Also those of an attempt that was cut short.
            for l in to.list()?.0.iter().filter(|l| l.verified.is_none()) {
                *r.backup.lock().unwrap() = l.backup.id.clone();
                r.busy.total.store(l.backup.read, Ordering::Relaxed);
                let mut rest = super::mend::Pause::new(&this, false);
                let report = to.verify(&l.backup.id, &mut |done| {
                    rest.take();
                    ensure!(!r.busy.cancelled(), CANCELLED);
                    r.busy.done.store(done, Ordering::Relaxed);
                    Ok(())
                })?;
                damage(&report)?;
            }
            if s.failed.is_empty() {
                this.first.forget_previous()?;
            }
            Ok(s)
        })
        .await;
        match done {
            Ok(s) => {
                self.copies.wake.notify_one();
                all_copied(&s)
            }
            Err(_) if turn.1.busy.cancelled() => Err(Error::conflict(CANCELLED)),
            Err(e) => Err(e.into()),
        }
    }

    pub fn leave_previous(&self) -> Result<()> {
        Ok(self.first.forget_previous()?)
    }

    // ---- What the interface shows ----

    pub(super) fn copy_state(&self, id: &str) -> Value {
        if self.second_place().is_none() {
            return Value::Null;
        }
        let k = self.copies.known.lock().unwrap();
        match k.failed.get(id) {
            _ if k.copied.contains(id) => json!({ "state": "copied" }),
            Some(reason) => json!({ "state": "failed", "reason": reason }),
            None => json!({ "state": "pending" }),
        }
    }

    /// What is known of the place of the second copy, also while something waits for it.
    pub(super) fn copy_seen(&self) -> Value {
        let mut v = self.copies.seen.lock().unwrap().clone();
        if let Some(since) = self.second_place().and_then(|s| s.silent_since()) {
            (v["state"], v["message"], v["silent_since"]) = (json!("absent"), json!(SILENT), json!(since));
        }
        v
    }

    /// Both repositories, for those who see the whole node.
    pub async fn repositories(self: &Arc<Self>) -> Result<Value> {
        let first = self.first.clone();
        let data = self.data.clone();
        let dirs = [Some(first.dir.clone()), first.previous(), self.second_place().filter(|s| !s.is_far()).map(|s| s.dir.clone())].into_iter().flatten().collect::<Vec<_>>();
        let (state, free, previous, waits, beside, drives) = blocking(move || {
            let state = first.state();
            let beside = first.dir.starts_with(&data) || (state.0 != "absent" && first.is_beside(&data));
            Ok((state, first.free(), first.previous(), first.waits(), beside, mounts::for_the_page(&dirs, &data)))
        }).await?;
        let copy = self.second_place().map(|s| {
            let mut v = self.copy_seen();
            let k = self.copies.known.lock().unwrap();
            (v["location"], v["last"], v["error"], v["running"]) = (json!(s.location()), json!(k.at), json!(k.error), json!(progress(&self.copies.copying)));
            v["far"] = self.destination();
            v
        });
        Ok(json!({
            "first": { "silent_since": self.first.silent_since(), "state": state.0, "message": state.1, "encrypted": self.first.encrypted(), "free": free, "beside_machines": beside, "previous": previous, "waits": waits.is_some(), "previous_seen": waits.is_none_or(|w| w.1), "bringing": progress(&self.copies.bringing) },
            "copy": copy,
            "drives": drives,
        }))
    }

    /// The backups in the second repository, whoever they belong to.
    pub async fn copies(self: &Arc<Self>) -> Result<Value> {
        let second = self.second()?;
        let location = second.location();
        let lost = self.lost_there().await;
        // With all of it deleted there is nothing to list, and that is when somebody wants to know what there was.
        let (good, unreadable) = match blocking(move || second.get()?.list()).await {
            Err(_) if !lost.changes.is_empty() => Default::default(),
            all => all?,
        };
        let items: Vec<Value> = { let o = self.owners(); good.into_iter().map(|l| item(l, &o)).collect() };
        Ok(json!({ "location": location, "unreadable": unreadable, "items": items, "changes": lost.changes, "points": lost.points }))
    }

    // ---- Repositories with a key ----

    /// The recovery key of a repository that does not exist yet. Shown once, never stored.
    pub async fn offer_key(&self, place: Place, by: String, again: bool) -> Result<String> {
        let v = self.vault(place)?;
        tokio::task::spawn_blocking(move || v.offer(by, again)).await?
    }

    pub async fn create_repository(self: &Arc<Self>, place: Place, by: String, typed: String, again: bool) -> Result<()> {
        let v = self.vault(place)?;
        tokio::task::spawn_blocking(move || v.create(&by, &typed, again)).await??;
        if place == Place::Copy {
            self.look_at_second().await;
            self.copies.wake.notify_one();
        }
        Ok(())
    }

    // ---- In the background ----

    /// Whether the second repository can be used now.
    pub(super) async fn look_at_second(self: &Arc<Self>) -> bool {
        let Some(second) = self.second_place() else { return false };
        let first = self.first.clone();
        let mut look = tokio::task::spawn_blocking(move || {
            let (state, message) = second.state();
            let both = !second.is_far() && state != "absent" && mounts::does_not_come(&first.dir, false).is_none();
            json!({ "state": state, "message": message, "free": second.free(), "same_drive": both && first.is_with(&second) })
        });
        // A network drive may hang instead of failing. The same thread is waited for, not another.
        let seen = loop {
            match tokio::time::timeout(PATIENCE, &mut look).await {
                Ok(v) => break v.unwrap_or_else(|_| json!({ "state": "error", "message": "internal failure" })),
                Err(_) => *self.copies.seen.lock().unwrap() = json!({ "state": "absent", "message": "The second copy does not answer" }),
            }
        };
        let ready = seen["state"] == "ready";
        *self.copies.seen.lock().unwrap() = seen;
        ready
    }

    async fn pending_copies(self: &Arc<Self>, look: bool) -> bool {
        let this = self.clone();
        let pending = blocking(move || {
            let from = this.first.get()?;
            if look {
                let second = this.second_place().context("there is no second repository")?;
                this.refresh_copies(&from, &*second.get()?, |_| {})?;
            }
            let k = this.copies.known.lock().unwrap();
            Ok(from.list()?.0.iter().any(|l| !k.copied.contains(&l.backup.id)))
        });
        pending.await.unwrap_or(false)
    }

    /// Copies after each backup, when the drive comes back and, after a failure, every hour.
    pub async fn keep_copies(self: Arc<Self>, tasks: Arc<Tasks>) {
        let mut place = None;
        let (mut was_ready, mut woken, mut tried) = (false, false, Instant::now());
        loop {
            let now = self.second_place().map(|s| s.location());
            if now != place {
                (place, was_ready) = (now, false);
                self.copies.unanswered.store(0, Ordering::Relaxed);
            }
            if place.is_none() {
                self.copies.wake.notified().await;
                continue;
            }
            let ready = self.look_at_second().await;
            let unanswered = self.copies.unanswered.load(Ordering::Relaxed);
            let wait = if unanswered == 0 { RETRY } else { AGAIN.get(unanswered - 1).copied().unwrap_or(RETRY) };
            // A drive that did not answer is there again each time that it does, and that is not a reason to begin at once. One far
            // away is. It may also be back before the copy notices that it went, so its failures count too.
            let back = !was_ready && (unanswered == 0 || self.second_place().is_some_and(|s| s.is_far()));
            if ready && self.pending_copies(!was_ready).await && (woken || back || tried.elapsed() >= wait) {
                let this = self.clone();
                let task = tasks.spawn("copy backups to the second repository", None, "oxhive", async move { this.copy_backups().await });
                tasks.finished(task).await;
                tried = Instant::now();
            }
            was_ready = ready;
            woken = tokio::time::timeout(CHECK, self.copies.wake.notified()).await.is_ok();
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::backup::tests::Lab;
    use super::*;

    /// The same machines with a server that has these repositories, each with its key.
    pub fn serve(lab: &mut Lab, first: Option<&str>, second: bool) {
        let key = |name: &str| {
            let f = lab.1.join(format!("{name}.key"));
            if !f.exists() {
                std::fs::write(&f, format!("a passphrase for {name}\n")).unwrap();
                #[cfg(unix)]
                std::fs::set_permissions(&f, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
            }
            f
        };
        let places = Places {
            first: lab.1.join(first.unwrap_or("backups")),
            first_key: first.map(key),
            second: second.then(|| (lab.1.join("second"), key("second"))),
        };
        lab.0 = Manager::with_backups(lab.1.clone(), places, Tools::find(None).unwrap(), vec!["tcg".into()]).unwrap();
    }

    pub async fn create(m: &Arc<Manager>, place: Place) {
        let key = m.offer_key(place, "me".into(), false).await.unwrap();
        m.create_repository(place, "me".into(), key, false).await.unwrap();
    }

    async fn error<T>(f: impl Future<Output = Result<T>>) -> String {
        f.await.err().expect("it should have failed").message
    }

    async fn first_state(m: &Arc<Manager>) -> String {
        m.repositories().await.unwrap()["first"]["state"].as_str().unwrap().into()
    }

    async fn write(lab: &Lab, io: &str) {
        lab.0.start(100).await.unwrap();
        lab.guest(0, io).await;
        lab.0.stop(100).await.unwrap();
    }

    pub fn unplug(lab: &Lab, name: &str) {
        std::fs::rename(lab.1.join(name), lab.1.join("unplugged")).unwrap();
        std::fs::create_dir(lab.1.join(name)).unwrap(); // an empty mount point
    }

    pub fn plug(lab: &Lab, name: &str) {
        std::fs::remove_dir(lab.1.join(name)).expect("nothing was written where it was mounted");
        std::fs::rename(lab.1.join("unplugged"), lab.1.join(name)).unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_encrypted_repository_needs_its_recovery_key_kept_and_its_passphrase() {
        let mut lab = Lab::new().await;
        serve(&mut lab, Some("vault"), false);
        let (m, dir) = (lab.0.clone(), lab.1.join("vault"));
        assert_eq!(first_state(&m).await, "new");
        assert!(error(m.backup(100, false)).await.contains("create it"));

        let shown = m.offer_key(Place::First, "me".into(), false).await.unwrap();
        let wrong = shown.replace(|c: char| c.is_ascii_digit(), "a");
        assert!(m.create_repository(Place::First, "me".into(), wrong, false).await.is_err());
        assert!(m.create_repository(Place::First, "another session".into(), shown.clone(), false).await.is_err());
        assert!(!dir.exists(), "nothing is created until the key comes back");
        m.create_repository(Place::First, "me".into(), shown.clone(), false).await.unwrap();
        assert!(error(m.create_repository(Place::First, "me".into(), shown, true)).await.contains("already a repository"));
        assert_eq!(first_state(&m).await, "ready");
        m.backup(100, false).await.unwrap();
        assert!(Arc::ptr_eq(&m.first.get().unwrap(), &m.first.get().unwrap()), "the passphrase is worked out once");
        let page = m.backups_page().await.unwrap().to_string();
        assert!(!page.contains("passphrase for") && !page.contains("oxhive-recovery"), "{page}");

        // Unplugged and plugged again, with the server running.
        unplug(&lab, "vault");
        assert_eq!(first_state(&m).await, "absent");
        assert!(error(m.backup(100, false)).await.contains("connected"));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "nothing is written where it was mounted");
        assert!(error(m.offer_key(Place::First, "me".into(), false)).await.contains("disconnected"));
        plug(&lab, "vault");
        m.backup(100, false).await.unwrap();

        // Another passphrase, none, and one kept beside the data.
        let key = lab.1.join("vault.key");
        for bad in ["not the passphrase of this one", "short"] {
            std::fs::write(&key, bad).unwrap();
            serve(&mut lab, Some("vault"), false);
            assert_eq!(first_state(&lab.0).await, "error");
            let e = error(lab.0.backup(100, false)).await;
            assert!(!e.contains(bad), "{e}");
        }
        std::fs::remove_file(&key).unwrap();
        assert_eq!(first_state(&lab.0).await, "error");
        lab.0 = Manager::new(lab.1.clone(), dir.clone(), Tools::find(None).unwrap(), vec!["tcg".into()]).unwrap();
        assert!(error(lab.0.backup(100, false)).await.contains("is encrypted"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn moves_an_unencrypted_repository_to_an_encrypted_one() {
        let mut lab = Lab::new().await;
        write(&lab, "write -P 7 0 3M").await;
        lab.0.backup(100, false).await.unwrap();
        serve(&mut lab, Some("backups"), false);
        assert!(error(lab.0.backup(100, false)).await.contains("not encrypted"), "never downgraded nor converted on the spot");

        serve(&mut lab, Some("vault"), false);
        create(&lab.0, Place::First).await;
        assert_eq!(lab.0.first.previous(), Some(lab.1.join("backups")));
        lab.0.bring_backups().await.unwrap();
        let b = lab.newest().await;
        assert_eq!((&b["vm"], &b["verified"]["damaged"]), (&json!(100), &json!(0)));
        assert_eq!(lab.0.first.previous(), None);
        assert!(lab.1.join("backups/format.json").exists(), "the old one is left as it was");
        assert_eq!(lab.0.restore_backup(b["id"].as_str().unwrap().into(), None, false, vec![]).await.unwrap(), 101);
        lab.same_disks(100, 101).await;
    }

    /// Once it changed, nothing begins by itself until the ones of before are here or somebody says so.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_new_place_waits_for_the_backups_of_before() {
        let daily = || Policy { every_hours: Some(24), ..Default::default() };
        let waits = async |m: &Arc<Manager>| { let r = m.repositories().await.unwrap(); (r["first"]["waits"] == true, r["first"]["previous_seen"] == true) };
        let told = async |m: &Arc<Manager>| m.backup_notices().await.iter().any(|n| n["subject"] == "waits" && n["critical"] == true);
        for what in ["brought", "left", "not connected", "empty"] {
            let mut lab = Lab::new().await;
            if what == "empty" {
                lab.0.backups().await.unwrap();
            } else {
                lab.0.backup(100, false).await.unwrap();
            }
            if what == "not connected" {
                unplug(&lab, "backups");
            }
            serve(&mut lab, Some("vault"), false);
            let m = lab.0.clone();
            m.set_backup_policy(daily()).unwrap();
            create(&m, Place::First).await;
            if what == "empty" {
                assert!(!waits(&m).await.0 && !told(&m).await, "there was nothing to bring");
                assert_eq!(m.due().await.unwrap(), [100]);
                continue;
            }
            assert!(m.due().await.unwrap().is_empty() && told(&m).await, "{what}");
            assert_eq!(waits(&m).await, (true, what != "not connected"));
            // Another server does not forget it.
            serve(&mut lab, Some("vault"), false);
            let m = lab.0.clone();
            assert!(m.due().await.unwrap().is_empty(), "{what}");
            match what {
                "brought" => {
                    m.bring_backups().await.unwrap();
                    assert!(m.due().await.unwrap().is_empty(), "it has one of a moment ago");
                    assert_eq!(m.backups().await.unwrap()["items"].as_array().unwrap().len(), 1);
                }
                _ => {
                    if what == "not connected" {
                        assert!(error(m.bring_backups()).await.contains("gone for good"));
                        assert!(m.due().await.unwrap().is_empty());
                    }
                    m.leave_previous().unwrap();
                    assert_eq!(m.due().await.unwrap(), [100], "{what}");
                }
            }
            assert!(!waits(&m).await.0 && !told(&m).await, "{what}");
        }
        // One of an earlier version, which never stopped them, goes on as it was.
        let mut lab = Lab::new().await;
        lab.0.backup(100, false).await.unwrap();
        serve(&mut lab, Some("vault"), false);
        lab.0.set_backup_policy(daily()).unwrap();
        create(&lab.0, Place::First).await;
        std::fs::remove_file(lab.1.join("backup-previous-waits")).unwrap();
        assert!(lab.0.first.previous().is_some() && !waits(&lab.0).await.0);
        assert_eq!(lab.0.due().await.unwrap(), [100]);
    }

    /// Backups are ordered by the second in which they were made.
    async fn next_second() {
        tokio::time::sleep(Duration::from_millis(1100)).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_second_copy_never_gets_in_the_way_and_is_enough_alone() {
        let mut lab = Lab::new().await;
        serve(&mut lab, Some("vault"), true);
        let m = lab.0.clone();
        create(&m, Place::First).await;
        write(&lab, "write -P 7 0 3M").await;
        m.backup(100, false).await.unwrap();
        assert_eq!(lab.newest().await["copy"]["state"], "pending");
        assert!(error(m.copy_backups()).await.contains("has not been created yet"), "the second one is not created on its own");
        let e = m.copies().await.unwrap_err();
        assert_eq!((e.status, e.message.contains("has not been created yet"), e.message.contains("create it in")), (axum::http::StatusCode::CONFLICT, true, true));
        assert!(!lab.1.join("second").exists());
        create(&m, Place::Copy).await;
        m.copy_backups().await.unwrap();
        assert_eq!(lab.newest().await["copy"]["state"], "copied");

        // Without the second drive there are backups all the same.
        unplug(&lab, "second");
        assert!(!m.look_at_second().await);
        next_second().await;
        write(&lab, "write -P 8 8M 3M").await;
        m.backup(100, false).await.unwrap();
        assert!(error(m.copy_backups()).await.contains("connected"));
        let copy = m.repositories().await.unwrap()["copy"].clone();
        assert_eq!(copy["state"], "absent");
        let told = m.backup_notices().await;
        assert!(told.iter().any(|n| n["subject"] == "second-copy" && n["detail"].as_str().unwrap().contains("connected")), "{told:?}");
        assert!(copy["error"].as_str().unwrap().contains("connected"), "{copy}");
        let states = |v: Value| v["items"].as_array().unwrap().iter().map(|b| b["copy"]["state"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!(states(m.backups().await.unwrap()), ["pending", "copied"], "newest first");
        plug(&lab, "second");

        // Cancelled halfway, it goes on the next time.
        let task = {
            // It waits here with nothing copied until it is cancelled: it may take less than the time to look at it.
            let second = m.second_place().unwrap();
            let _held = second.open.lock().unwrap();
            let task = tokio::spawn({ let m = m.clone(); async move { m.copy_backups().await } });
            while m.cancel_copies().is_err() {
                assert!(!task.is_finished());
                std::thread::sleep(Duration::from_millis(1));
            }
            task
        };
        assert_eq!(task.await.unwrap().unwrap_err().message, CANCELLED);
        assert_eq!(states(m.backups().await.unwrap()), ["pending", "copied"]);
        m.copy_backups().await.unwrap();
        assert_eq!(states(m.backups().await.unwrap()), ["copied", "copied"]);

        // One that cannot be read does not stop the others, and says why.
        next_second().await;
        write(&lab, "write -P 9 16M 3M").await;
        m.backup(100, false).await.unwrap();
        let damaged = lab.newest().await["id"].as_str().unwrap().to_string();
        std::fs::write(lab.1.join(format!("vault/backups/{damaged}.json")), b"broken").unwrap();
        next_second().await;
        write(&lab, "write -P 5 24M 3M").await;
        m.backup(100, false).await.unwrap();
        assert!(error(m.copy_backups()).await.contains(&damaged));
        assert_eq!(states(m.backups().await.unwrap()), ["copied", "copied", "copied"]);
        assert_eq!(m.copy_state(&damaged)["state"], "failed");
        assert!(m.copy_state(&damaged)["reason"].as_str().unwrap().contains("damaged"));
        serve(&mut lab, Some("vault"), true);
        assert_eq!(lab.0.copy_state(&damaged)["state"], "failed", "it is remembered");

        // The first one is lost.
        std::fs::remove_dir_all(lab.1.join("vault")).unwrap();
        let page = lab.0.backups_page().await.unwrap();
        assert!(page["error"].as_str().unwrap().contains("connected"));
        let copies = lab.0.copies().await.unwrap();
        assert_eq!(copies["items"].as_array().unwrap().len(), 3);
        let id = copies["items"][0]["id"].as_str().unwrap().to_string();
        lab.0.verify_backup(Place::Copy, id.clone()).await.unwrap();
        assert_eq!(lab.0.restore_from(Place::Copy, id, None, false, vec![]).await.unwrap(), 101);
        lab.same_disks(100, 101).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn copies_on_its_own_after_a_backup() {
        let mut lab = Lab::new().await;
        serve(&mut lab, Some("vault"), true);
        let m = lab.0.clone();
        create(&m, Place::First).await;
        create(&m, Place::Copy).await;
        let tasks = Arc::new(Tasks::load(lab.1.join("tasks.jsonl")));
        let keeper = tokio::spawn(m.clone().keep_copies(tasks.clone()));
        m.backup(100, false).await.unwrap();
        for _ in 0..200 {
            if lab.newest().await["copy"]["state"] == "copied" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(lab.newest().await["copy"]["state"], "copied");
        assert_eq!(tasks.list().len(), 1);
        keeper.abort();
    }

    /// What the kernel does to whoever asks a drive that hangs, for all that the process apart does.
    #[cfg(target_os = "linux")]
    fn stop(v: &Vault) -> u32 {
        let p = v.hands.process().expect("somebody has the folder in its hands");
        // SAFETY: only a signal, to a process that this test began.
        assert_eq!(unsafe { libc::kill(p as i32, libc::SIGSTOP) }, 0);
        p
    }

    #[cfg(target_os = "linux")]
    async fn until(what: &str, seconds: u64, mut done: impl AsyncFnMut() -> bool) {
        let begun = Instant::now();
        while !done().await {
            assert!(begun.elapsed() < Duration::from_secs(seconds), "{what}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_drive_that_hangs_in_the_middle_of_a_copy_is_given_up_and_the_copy_goes_on_later() {
        let mut lab = Lab::new().await;
        serve(&mut lab, Some("vault"), true);
        let m = lab.0.clone();
        create(&m, Place::First).await;
        create(&m, Place::Copy).await;
        write(&lab, "write -P 7 0 3M").await;
        m.backup(100, false).await.unwrap();
        m.copy_backups().await.unwrap();
        let before = m.copies().await.unwrap()["items"][0]["id"].as_str().unwrap().to_string();

        // All of it different, so that it takes a while.
        next_second().await;
        lab.0.start(100).await.unwrap();
        for n in 0..120 {
            lab.guest(0, &format!("write -P {} {}M 1M", n + 9, n + 8)).await;
        }
        lab.0.stop(100).await.unwrap();
        m.backup(100, false).await.unwrap();
        let second = m.second_place().unwrap();
        let task = tokio::spawn({ let m = m.clone(); async move { m.copy_backups().await } });
        let chunks = || walk(&lab.1.join("second/chunks"));
        let had = chunks();
        until("it copies", 60, async || chunks() > had).await;
        let hung = stop(&second);
        assert!(!task.is_finished(), "it is in the middle");

        // While it hangs the page answers, and says it.
        until("the page says it", 10, async || {
            let page = m.repositories().await.unwrap();
            assert!(page["copy"]["running"].is_object(), "{page}");
            page["copy"]["state"] == "absent" && page["copy"]["silent_since"].as_u64().is_some_and(|s| now() - s < 30)
        }).await;
        assert!(m.backup_notices().await.iter().any(|n| n["subject"] == "second-copy" && n["detail"].as_str().unwrap().contains("does not answer")));
        m.backup(100, false).await.unwrap();

        let e = task.await.unwrap().unwrap_err();
        assert!(e.message.contains("does not answer") && e.message.contains("What was copied is kept"), "{}", e.message);
        assert!(m.copies.known.lock().unwrap().error.as_ref().unwrap().contains("does not answer"));

        // Another process uses it, and the one before is not there any more.
        assert!(m.look_at_second().await);
        assert_ne!(second.hands.process(), Some(hung));
        until("it was ended", 10, async || !Path::new(&format!("/proc/{hung}")).exists()).await;
        assert!(m.copy_seen()["silent_since"].is_null());
        assert_eq!(m.copies().await.unwrap()["items"].as_array().unwrap().len(), 1, "what was halfway is not a backup");
        m.verify_backup(Place::Copy, before.clone()).await.unwrap();
        let kept = chunks();
        assert!(kept > had, "what was copied is kept: {kept}, and there were {had}");
        m.copy_backups().await.unwrap();
        assert!(chunks() > kept);
        let all = m.copies().await.unwrap()["items"].as_array().unwrap().clone();
        assert_eq!(all.len(), 3);
        for b in all {
            m.verify_backup(Place::Copy, b["id"].as_str().unwrap().into()).await.unwrap();
        }
        // Nobody has it any more: the space of what is deleted there can be freed.
        m.delete_backup(Place::Copy, before).await.unwrap();
        assert!(second.get().unwrap().clean().unwrap().is_some());
    }

    #[cfg(target_os = "linux")]
    fn walk(dir: &Path) -> usize {
        std::fs::read_dir(dir).unwrap().map(|d| std::fs::read_dir(d.unwrap().path()).unwrap().count()).sum()
    }

    /// As a network drive did: one thing never comes back, and the rest of the same folder works.
    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "multi_thread")]
    async fn one_thing_that_hangs_does_not_keep_the_others_nor_says_that_a_backup_is_damaged() {
        let mut lab = Lab::new().await;
        serve(&mut lab, Some("vault"), true);
        let m = lab.0.clone();
        create(&m, Place::First).await;
        create(&m, Place::Copy).await;
        write(&lab, "write -P 7 0 3M").await;
        m.backup(100, false).await.unwrap();
        m.copy_backups().await.unwrap();
        let had: HashSet<PathBuf> = files(&lab.1.join("second/chunks"));
        let first = m.copies().await.unwrap()["items"][0]["id"].as_str().unwrap().to_string();
        next_second().await;
        write(&lab, "write -P 8 8M 3M").await;
        m.backup(100, false).await.unwrap();
        m.copy_backups().await.unwrap();
        let second = m.copies().await.unwrap()["items"][0]["id"].as_str().unwrap().to_string();

        // Whoever opens it to read waits for one that writes, and nobody does.
        let one = files(&lab.1.join("second/chunks")).difference(&had).next().unwrap().clone();
        let kept = std::fs::read(&one).unwrap();
        std::fs::remove_file(&one).unwrap();
        assert!(std::process::Command::new("mkfifo").arg(&one).status().unwrap().success());
        let hangs = tokio::spawn({ let (m, b) = (m.clone(), second.clone()); async move { m.verify_backup(Place::Copy, b).await } });
        tokio::time::sleep(Duration::from_secs(1)).await;
        let begun = Instant::now();
        assert_eq!(m.copies().await.unwrap()["items"].as_array().unwrap().len(), 2);
        m.verify_backup(Place::Copy, first.clone()).await.unwrap();
        assert_eq!(m.restore_from(Place::Copy, first, None, false, vec![]).await.unwrap(), 101);
        assert!(!hangs.is_finished(), "after {:?}", begun.elapsed());
        let e = hangs.await.unwrap().unwrap_err();
        assert!(e.message.contains("does not answer") && !e.message.contains("damaged"), "{}", e.message);
        let listed = m.copies().await.unwrap();
        let b = listed["items"].as_array().unwrap().iter().find(|b| b["id"] == second.as_str()).unwrap().clone();
        assert_ne!(b["verified"]["damaged"].as_u64().unwrap_or(0), 1, "{b}");

        std::fs::remove_file(&one).unwrap();
        std::fs::write(&one, kept).unwrap();
        m.verify_backup(Place::Copy, second).await.unwrap();
    }

    #[cfg(target_os = "linux")]
    fn files(dir: &Path) -> HashSet<PathBuf> {
        std::fs::read_dir(dir).unwrap().flat_map(|d| std::fs::read_dir(d.unwrap().path()).unwrap().map(|f| f.unwrap().path())).collect()
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_network_that_fails_is_not_a_drive_without_space() {
        let e = |code: i32| anyhow::Error::new(std::io::Error::from_raw_os_error(code)).context("cannot save the backup to disk");
        assert!([5, 11, 110, 112, 113, 116].iter().all(|c| of_the_network(&e(*c))));
        assert!(![2, 13, 28, 30].iter().any(|c| of_the_network(&e(*c))));
        assert!(!of_the_network(&anyhow::anyhow!("the index is damaged")));
    }

    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_drive_that_says_that_it_went_is_not_shown_as_ready() {
        let mut lab = Lab::new().await;
        serve(&mut lab, Some("vault"), true);
        let m = lab.0.clone();
        create(&m, Place::First).await;
        create(&m, Place::Copy).await;
        let failed = |code: i32| m.went_while_copying(&anyhow::Error::new(std::io::Error::from_raw_os_error(code)).context("cannot write to the destination"));
        assert!(m.look_at_second().await);
        failed(28);
        assert_eq!((&m.copy_seen()["state"], &m.copy_seen()["silent_since"]), (&json!("ready"), &Value::Null));
        failed(112);
        assert!(m.copy_seen()["state"] == "absent" && m.copy_seen()["silent_since"].is_u64(), "{}", m.copy_seen());
        assert!(m.look_at_second().await);
        assert_eq!((&m.copy_seen()["state"], &m.copy_seen()["silent_since"]), (&json!("ready"), &Value::Null));
    }

    /// Without anybody asking for it, and not after an hour.
    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_copy_that_was_given_up_begins_again_by_itself() {
        let mut lab = Lab::new().await;
        serve(&mut lab, Some("vault"), true);
        let m = lab.0.clone();
        create(&m, Place::First).await;
        create(&m, Place::Copy).await;
        m.look_at_second().await;
        m.backup(100, false).await.unwrap();
        stop(&m.second_place().unwrap());
        let e = error(m.copy_backups()).await;
        assert!(e.contains("does not answer"), "{e}");
        let tasks = Arc::new(Tasks::load(lab.1.join("tasks.jsonl")));
        let keeper = tokio::spawn(m.clone().keep_copies(tasks.clone()));
        until("it is copied", 150, async || lab.newest().await["copy"]["state"] == "copied").await;
        assert!(m.copy_seen()["silent_since"].is_null());
        keeper.abort();
    }
}
