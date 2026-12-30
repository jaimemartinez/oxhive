//! The backups that nobody has read back yet. Making them goes first, one machine after another. Reading them comes behind, one at a time and
//! in the order in which they were made, and no machine waits for it.

use super::backup::{RETRY, is_good};
use super::identity::Of;
use super::*;
use crate::tasks::{Tasks, now};
use oxhive_backup::Repo;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};

const FILE: &str = "checks.json";
/// In the list of tasks.
pub(super) const CHECK: &str = "check backup";
const DAY: u64 = 86400;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Waiting {
    backup: String,
    /// The one from which it took what did not change.
    #[serde(default)]
    before: Option<String>,
    made: u64,
    /// Whoever made it reads it too. After a restart nobody does.
    #[serde(skip)]
    taken: bool,
}

#[derive(Default)]
pub(super) struct Checks {
    line: Mutex<Vec<Waiting>>,
    now: Mutex<Option<String>>,
    turn: tokio::sync::Mutex<()>,
    /// Automatic backups are being made.
    round: AtomicBool,
    wake: tokio::sync::Notify,
    /// Machines whose last one was read and is not good.
    failed: Mutex<HashMap<u32, Instant>>,
}

impl Checks {
    /// Without the file, those that waited are only backups that nobody verified, and their machines are due.
    pub(super) fn load(data: &Path) -> Self {
        let line = match std::fs::read(data.join(FILE)) {
            Ok(b) => serde_json::from_slice(&b).unwrap_or_else(|e| {
                eprintln!("Warning: {FILE} is damaged, and it is not known which backups wait to be checked: {e}");
                vec![]
            }),
            Err(_) => vec![],
        };
        Self { line: Mutex::new(line), ..Default::default() }
    }

    pub(super) fn waiting(&self) -> HashSet<String> {
        self.line.lock().unwrap().iter().map(|w| w.backup.clone()).collect()
    }

    pub(super) fn state_of(&self, backup: &str) -> Value {
        if !self.line.lock().unwrap().iter().any(|w| w.backup == backup) {
            return Value::Null;
        }
        json!(if self.now.lock().unwrap().as_deref() == Some(backup) { "running" } else { "waiting" })
    }

    /// While the plan makes backups the others wait, up to a limit.
    pub(super) fn round(&self, goes_on: bool) {
        self.round.store(goes_on, Ordering::Relaxed);
        if !goes_on {
            self.wake.notify_one();
        }
    }

    /// With a drive that spoils them, one after another would be made.
    pub(super) fn failed_lately(&self, id: u32) -> bool {
        self.failed.lock().unwrap().get(&id).is_some_and(|t| t.elapsed() < RETRY)
    }

    pub(super) fn notice(&self) -> Option<Value> {
        let n = self.line.lock().unwrap().iter().filter(|w| w.made + DAY < now()).count();
        let title = if n == 1 { "1 backup has waited more than a day to be checked".into() } else { format!("{n} backups have waited more than a day to be checked") };
        (n > 0).then(|| json!({ "subject": "checks", "title": title, "detail": "Nobody knows yet whether they can be read. They are read one at a time, after making the ones that are due. If this goes on, put them on a faster drive or make them less often." }))
    }
}

impl Manager {
    fn change_line(&self, change: impl FnOnce(&mut Vec<Waiting>)) {
        let mut line = self.checks.line.lock().unwrap();
        change(&mut line);
        if let Err(e) = serde_json::to_vec(&*line).map_err(Into::into).and_then(|b| write_atomic(&self.data.join(FILE), &b)) {
            eprintln!("Warning: after a restart it will not be known which backups wait to be checked: {e:#}");
        }
    }

    /// `taken`: whoever made it calls `check_waiting`.
    pub(super) fn wait_for_check(&self, backup: &str, before: Option<&str>, taken: bool) {
        self.change_line(|l| l.push(Waiting { backup: backup.into(), before: before.map(Into::into), made: now(), taken }));
        if !taken {
            self.checks.wake.notify_one();
        }
    }

    /// Reads back one that waits, once. After that its machine may have too many.
    pub(super) async fn check_waiting(self: &Arc<Self>, backup: &str) -> Result<Option<String>> {
        let _one = self.checks.turn.lock().await;
        let Some(w) = self.checks.line.lock().unwrap().iter().find(|w| w.backup == backup).cloned() else { return Ok(None) };
        *self.checks.now.lock().unwrap() = Some(backup.into());
        let done = self.check_one(&w).await;
        // One that could not be read goes on waiting. Good, damaged or deleted, it does not.
        let name = w.backup.clone();
        let over = done.is_ok() || self.repo(move |r| Ok(!r.are_all(&[name], |v| v.is_none())?)).await.unwrap_or(false);
        self.change_line(|l| match l.iter().position(|x| x.backup == w.backup) {
            Some(i) if over => drop(l.remove(i)),
            Some(i) => l[i].taken = false,
            None => {}
        });
        *self.checks.now.lock().unwrap() = None;
        done
    }

    async fn check_one(self: &Arc<Self>, w: &Waiting) -> Result<Option<String>> {
        let name = w.backup.clone();
        let (b, good) = self.repo(move |r| Ok((r.get(&name)?, r.are_all(&[name], is_good)?))).await?;
        let id = match self.owners().of(&b) {
            (Some(id), Of::Own) => Some(id),
            _ => None,
        };
        // Somebody may have asked for it meanwhile.
        let said = if good { None } else { self.read_back(Place::First, w.backup.clone(), w.before.clone()).await.inspect_err(|_| self.is_not_good(id))? };
        // The second copy may have failed because of what was repaired.
        self.copies.wake.notify_one();
        let Some(id) = id else { return Ok(said) };
        self.checks.failed.lock().unwrap().remove(&id);
        let old = if b.meta.automatic { self.leave_what_its_rule_says(id).await } else { None };
        Ok(said.into_iter().chain(old).reduce(|a, b| format!("{a}. {b}")))
    }

    fn is_not_good(&self, id: Option<u32>) {
        let Some(id) = id else { return };
        self.forget_notes(id);
        self.checks.failed.lock().unwrap().insert(id, Instant::now());
    }

    async fn leave_what_its_rule_says(self: &Arc<Self>, id: u32) -> Option<String> {
        if self.has_box(id) {
            return self.prune_after(id).await;
        }
        match self.may_prune(id).await {
            Ok(true) => self.prune_after(id).await,
            Ok(false) => None,
            // Without knowing, nothing is deleted. The next one looks again.
            Err(e) => {
                eprintln!("The last backup of machine {id} could not be compared with the one before: {e:#}");
                None
            }
        }
    }

    /// Seconds that one waits while others are made. If making them never ended, none would be read.
    fn longest_behind(&self) -> u64 {
        self.backup_policy().every_hours.map_or(3600, |h| (u64::from(h) * 1800).clamp(3600, 6 * 3600))
    }

    /// The next one, and the machine that it is of.
    async fn next_check(self: &Arc<Self>, tried: &mut HashMap<String, Instant>) -> Option<(String, Option<u32>)> {
        let line: Vec<Waiting> = self.checks.line.lock().unwrap().iter().filter(|w| !w.taken).cloned().collect();
        let first = line.iter().map(|w| w.made).min()?;
        if self.checks.round.load(Ordering::Relaxed) && now() < first + self.longest_behind() {
            return None;
        }
        // Without their drive they go on waiting, and in a new place that begins from nothing, too.
        let (there, unreadable) = self.repo(Repo::list).await.ok()?;
        if self.first.waits().is_some() {
            return None;
        }
        let gone = |w: &Waiting| !there.iter().any(|l| l.backup.id == w.backup) && !unreadable.contains(&w.backup);
        let left: HashSet<String> = line.iter().filter(|w| gone(w)).map(|w| w.backup.clone()).collect();
        if !left.is_empty() {
            self.change_line(|l| l.retain(|w| !left.contains(&w.backup)));
        }
        tried.retain(|id, _| line.iter().any(|w| w.backup == *id));
        let owners = self.owners();
        line.iter().filter(|w| tried.get(&w.backup).is_none_or(|t| t.elapsed() >= RETRY)).find_map(|w| {
            let l = there.iter().find(|l| l.backup.id == w.backup)?;
            let id = match owners.of(&l.backup) {
                (Some(id), Of::Own) => Some(id),
                _ => None,
            };
            Some((w.backup.clone(), id))
        })
    }

    pub async fn check_backups(self: Arc<Self>, tasks: Arc<Tasks>) {
        let mut tried: HashMap<String, Instant> = HashMap::new();
        loop {
            let Some((backup, id)) = self.next_check(&mut tried).await else {
                let _ = tokio::time::timeout(Duration::from_secs(60), self.checks.wake.notified()).await;
                continue;
            };
            tried.insert(backup.clone(), Instant::now());
            let this = self.clone();
            let task = tasks.spawn(CHECK, id, "oxhive", async move { this.check_waiting(&backup).await });
            tasks.finished(task).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::backup::tests::Lab;
    use super::super::retain::Policy;
    use super::*;
    use oxhive_backup::retention::Keep;

    async fn states(m: &Arc<Manager>) -> Vec<(Value, Value)> {
        m.backups().await.unwrap()["items"].as_array().unwrap().iter().map(|b| (b["check"].clone(), b["verified"]["damaged"].clone())).collect()
    }

    fn the_one(m: &Manager) -> String {
        let all = m.checks.waiting();
        assert_eq!(all.len(), 1);
        all.into_iter().next().unwrap()
    }

    fn checked(tasks: &Tasks) -> usize {
        tasks.list().iter().filter(|t| t.action == CHECK).count()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn those_that_wait_are_read_once_each_also_after_a_restart() {
        let lab = Lab::new().await;
        let m = lab.0.clone();
        m.set_backup_policy(Policy { every_hours: Some(24), keep: Keep::last(1), ..Default::default() }).unwrap();
        assert_eq!(m.due().await.unwrap(), [100]);
        // Two of the same machine, the second made while the first one waits.
        for n in 1..=2 {
            m.backup_unchecked(100).await.unwrap();
            assert_eq!(states(&m).await, vec![(json!("waiting"), Value::Null); n], "nothing is deleted by one that nobody read");
        }
        assert!(m.due().await.unwrap().is_empty(), "it has one of today, although nobody read it yet");
        assert!(m.checks.notice().is_none());

        // The node starts again: they are the same two, in the same order.
        let line = m.checks.line.lock().unwrap().clone();
        let again = Lab::open(&lab.1);
        assert_eq!(*again.checks.line.lock().unwrap(), line);
        let tasks = Arc::new(Tasks::load(lab.1.join("tasks.jsonl")));
        again.checks.round(true);
        let work = tokio::spawn(again.clone().check_backups(tasks.clone()));
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(checked(&tasks), 0, "the plan goes first");
        again.checks.round(false);
        for _ in 0..600 {
            if again.checks.waiting().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(states(&again).await, [(Value::Null, json!(0))], "and then its rule leaves one");
        assert_eq!(checked(&tasks), 2);
        // Whoever makes one by hand reads it, and the line does not do it again.
        again.backup(100, false).await.unwrap();
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(checked(&tasks) == 2 && again.checks.waiting().is_empty());
        work.abort();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn one_that_is_damaged_makes_its_machine_due_again_but_not_at_once() {
        let lab = Lab::new().await;
        let m = lab.0.clone();
        m.set_backup_policy(Policy { every_hours: Some(24), ..Default::default() }).unwrap();
        m.start(100).await.unwrap();
        lab.guest(0, "write -P 1 0 1M").await;
        m.backup_unchecked(100).await.unwrap();
        // The machine does not have that any more, so nobody can put it back.
        lab.guest(0, "write -P 2 0 1M").await;
        let of = |dir: &Path| std::fs::read_dir(dir).unwrap().map(|f| f.unwrap().path()).collect::<Vec<_>>();
        for f in of(&lab.1.join("backups/chunks")).iter().flat_map(|d| of(d)) {
            std::fs::write(f, b"broken").unwrap();
        }
        let id = the_one(&m);
        m.check_waiting(&id).await.unwrap_err();
        assert!(m.checks.waiting().is_empty() && m.checks.failed_lately(100));
        assert_eq!(m.due().await.unwrap(), [100]);
        // It does not take anything from the one that is damaged.
        m.backup_unchecked(100).await.unwrap();
        let id = the_one(&m);
        assert_eq!(m.check_waiting(&id).await.unwrap(), None);
        assert!(m.due().await.unwrap().is_empty() && !m.checks.failed_lately(100));
        // One deleted while it waits is forgotten, and one whose turn never comes is told.
        m.backup_unchecked(100).await.unwrap();
        let id = the_one(&m);
        m.change_line(|l| l[0].made -= 2 * DAY);
        assert_eq!(m.checks.notice().unwrap()["title"], "1 backup has waited more than a day to be checked");
        m.delete_backup(Place::First, id).await.unwrap();
        assert!(m.next_check(&mut HashMap::new()).await.is_none() && m.checks.waiting().is_empty());
        lab.end().await;
    }
}
