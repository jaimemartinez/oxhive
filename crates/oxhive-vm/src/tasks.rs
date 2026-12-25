//! Operation log: every change runs as a task and is recorded.

use crate::audit::{Audit, Job, Outcome};
use crate::audit_api::outcome;
use crate::error::Result;
use crate::manager::write_atomic;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::future::Future;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

const KEEP: usize = 200;
/// They may be so many that nothing else would be left on the list.
pub const SNAPSHOT: &str = "automatic snapshot";
/// Numbers that are set aside at once, so that not every task has to wait for the disk.
const BLOCK: u64 = 100;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Running,
    Ok,
    Error,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Task {
    pub id: u64,
    pub action: String,
    pub vm: Option<u32>,
    pub user: String,
    pub started: u64,
    pub ended: Option<u64>,
    pub state: State,
    pub message: Option<String>,
}

/// What a task leaves written when it goes well: nothing, or a message.
pub trait Summary: Send + 'static {
    fn text(self) -> Option<String>;
}

impl Summary for () {
    fn text(self) -> Option<String> {
        None
    }
}

impl Summary for Option<String> {
    fn text(self) -> Option<String> {
        self
    }
}

impl Summary for String {
    fn text(self) -> Option<String> {
        Some(self)
    }
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

pub struct Tasks {
    /// In `audit`, beside the file of the tasks.
    pub audit: Arc<Audit>,
    list: Mutex<VecDeque<Task>>,
    file: PathBuf,
    numbers: Mutex<Numbers>,
    /// The file may end in the middle of a line, and the next one would be lost with it.
    cut: AtomicBool,
}

/// A task is only in the file once it ends, so what is there does not say which numbers were given.
struct Numbers {
    next: u64,
    /// Those below this one may have been given already, whatever happens to the server.
    reserved: u64,
    file: PathBuf,
}

impl Numbers {
    fn load(file: PathBuf, last: Option<u64>, used: bool) -> Self {
        let after = last.map_or(1, |n| n.saturating_add(1));
        let next = match std::fs::read_to_string(&file).ok().and_then(|t| t.trim().parse::<u64>().ok()) {
            Some(n) => after.max(n),
            // Nobody knows which were given: the clock is past all of them.
            None if used => after.max(millis()),
            None => after,
        };
        Self { next, reserved: next, file }
    }

    fn take(&mut self) -> u64 {
        if self.next >= self.reserved {
            match write_atomic(&self.file, (self.next + BLOCK).to_string().as_bytes()) {
                Ok(()) => self.reserved = self.next + BLOCK,
                Err(e) => {
                    eprintln!("Warning: the numbers of the tasks could not be saved: {e:#}");
                    self.next = self.next.max(millis());
                }
            }
        }
        self.next += 1;
        self.next - 1
    }
}

/// Of a task that was under way when the server ended, however it ended.
const CUT: &str = "Cut: Oxhive ended in the middle of it. Look at how it was left before repeating it";

fn millis() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

impl Tasks {
    pub fn load(file: PathBuf) -> Self {
        let read = std::fs::read(&file);
        let used = !read.as_ref().is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) || file.with_file_name("audit").exists();
        // One bad byte only loses its own line.
        let text = String::from_utf8_lossy(&read.unwrap_or_default()).into_owned();
        let mut list: VecDeque<Task> = text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
        let numbers = Mutex::new(Numbers::load(file.with_file_name("tasks.next"), list.iter().map(|t| t.id).max(), used));
        while list.len() > KEEP {
            list.pop_front();
        }
        let cut = AtomicBool::new(!text.is_empty() && !text.ends_with('\n'));
        let this = Self { audit: Audit::new(file.with_file_name("audit")), list: Mutex::new(list), file, numbers, cut };
        this.tell_cut();
        this
    }

    /// Those that were under way the last time and never ended.
    fn tell_cut(&self) {
        let open = self.file.with_file_name("tasks.open");
        let text = std::fs::read(&open).unwrap_or_default();
        let mut list = self.list.lock().unwrap();
        for mut t in String::from_utf8_lossy(&text).lines().filter_map(|l| serde_json::from_str::<Task>(l).ok()) {
            // It may have ended, or been told, just before the server did.
            if list.iter().any(|k| (k.id, k.started) == (t.id, t.started)) {
                continue;
            }
            // When it was found: when it happened is not known.
            (t.state, t.message, t.ended) = (State::Error, Some(CUT.into()), Some(now()));
            self.write(&t);
            list.push_back(t);
        }
        let _ = std::fs::remove_file(open);
    }

    /// Those under way, for the next start. Not waiting for the disk: after a power cut some may be missing.
    fn note_open(&self, list: &VecDeque<Task>) {
        let text: String = list.iter().filter(|t| t.state == State::Running).map(|t| serde_json::to_string(t).expect("a task is always serialisable") + "\n").collect();
        let (part, whole) = (self.file.with_file_name("tasks.open.part"), self.file.with_file_name("tasks.open"));
        if let Err(e) = std::fs::write(&part, text).and_then(|()| std::fs::rename(&part, &whole)) {
            eprintln!("Could not note the tasks under way: {e}");
        }
    }

    /// Most recent first.
    pub fn list(&self) -> Vec<Task> {
        self.list.lock().unwrap().iter().rev().cloned().collect()
    }

    pub fn get(&self, id: u64) -> Option<Task> {
        self.list.lock().unwrap().iter().rev().find(|t| t.id == id).cloned()
    }

    pub async fn finished(&self, id: u64) {
        while self.get(id).is_some_and(|t| t.ended.is_none()) {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
    }

    /// Runs the operation detached from the HTTP request: it completes even if the client leaves.
    pub fn spawn<F, T: Summary>(self: &Arc<Self>, action: &str, vm: Option<u32>, user: &str, work: F) -> u64
    where
        F: Future<Output = Result<T>> + Send + 'static,
    {
        let id = {
            let mut list = self.list.lock().unwrap();
            let id = self.numbers.lock().unwrap().take();
            list.push_back(Task {
                id,
                action: action.into(),
                vm,
                user: user.into(),
                started: now(),
                ended: None,
                state: State::Running,
                message: None,
            });
            if list.len() > KEEP
                && let Some(i) = list.iter().position(|t| t.state == State::Ok && t.action == SNAPSHOT).or_else(|| list.iter().position(|t| t.state != State::Running))
            {
                list.remove(i);
            }
            self.note_open(&list);
            id
        };
        let this = self.clone();
        // Nested task so that a panic is also recorded as an error.
        let job = Job::new(&self.audit, action, vm);
        let work = tokio::spawn(job.clone().run(crate::users_api::still_asking(work)));
        tokio::spawn(async move {
            let (state, message, result, code) = match work.await {
                Ok(Ok(done)) => (State::Ok, done.text(), Outcome::Ok, None),
                Ok(Err(e)) => (State::Error, Some(e.message), outcome(e.status), Some(e.status.as_u16())),
                Err(e) => (State::Error, Some(format!("internal failure: {e}")), Outcome::Failed, None),
            };
            job.finish(result, code, id).await;
            this.finish(id, state, message);
        });
        id
    }

    fn finish(&self, id: u64, state: State, message: Option<String>) {
        let mut list = self.list.lock().unwrap();
        let Some(t) = list.iter_mut().rev().find(|t| t.id == id && t.state == State::Running) else { return };
        t.state = state;
        t.message = message;
        t.ended = Some(now());
        let t = t.clone();
        self.write(&t);
        self.note_open(&list);
    }

    fn write(&self, t: &Task) {
        let line = serde_json::to_string(t).expect("a task is always serialisable");
        let start = if self.cut.load(Ordering::Relaxed) { "\n" } else { "" };
        let written = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.file)
            .and_then(|mut f| f.write_all(format!("{start}{line}\n").as_bytes()));
        self.cut.store(written.is_err(), Ordering::Relaxed);
        if let Err(e) = written {
            eprintln!("Could not save the task log: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder() -> PathBuf {
        let d = std::env::temp_dir().join(format!("oxhive-tasks-{}", crate::auth::random_hex(6).unwrap()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    async fn done(t: &Arc<Tasks>, what: &str) -> u64 {
        let id = t.spawn(what, None, "a", async { Ok(()) });
        while t.get(id).unwrap().ended.is_none() {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        id
    }

    #[tokio::test]
    async fn a_number_is_never_given_twice() {
        let d = folder();
        let file = d.join("tasks.jsonl");
        let open = || Arc::new(Tasks::load(file.clone()));
        let t = open();
        // The long one is not in the file when the server dies.
        let long = t.spawn("long", None, "a", std::future::pending::<Result<()>>());
        let short = done(&t, "short").await;
        assert_eq!((long, short), (1, 2));
        let last = t.spawn("last", None, "a", std::future::pending::<Result<()>>());
        let t = open();
        let mut given = vec![long, short, last];
        let mut fresh = |id: u64| {
            assert!(!given.contains(&id) && given.iter().all(|g| *g < id), "{id} after {given:?}");
            given.push(id);
        };
        fresh(done(&t, "after").await);
        // The file of the tasks is behind, damaged or gone.
        for text in [Some(&b""[..]), Some(b"\xff\xfe{"), None] {
            match text {
                Some(b) => std::fs::write(&file, b).unwrap(),
                None => std::fs::remove_file(&file).unwrap(),
            }
            fresh(done(&open(), "again").await);
        }
        // And so is the one of the numbers.
        for text in [Some("x"), None] {
            match text {
                Some(b) => std::fs::write(d.join("tasks.next"), b).unwrap(),
                None => std::fs::remove_file(d.join("tasks.next")).unwrap(),
            }
            fresh(done(&open(), "clock").await);
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        // Nowhere to write it.
        std::fs::remove_file(d.join("tasks.next")).unwrap();
        std::fs::create_dir_all(d.join("tasks.next/x")).unwrap();
        let t = open();
        fresh(done(&t, "blind").await);
        fresh(done(&t, "blind").await);
        let _ = std::fs::remove_dir_all(d);
    }

    #[tokio::test]
    async fn what_was_under_way_is_told_as_cut() {
        let d = folder();
        let open = || Arc::new(Tasks::load(d.join("tasks.jsonl")));
        let t = open();
        let long = t.spawn("back up", Some(100), "ana", std::future::pending::<Result<()>>());
        let short = done(&t, "short").await;
        // The one that ends just before the server, with what was under way still written down.
        let before = std::fs::read(d.join("tasks.open")).unwrap();
        let other = t.spawn("other", None, "a", std::future::pending::<Result<()>>());
        assert_eq!(String::from_utf8(before).unwrap().lines().count(), 1);
        for again in 0..3 {
            let t = open();
            let told = t.get(long).unwrap();
            assert!(told.state == State::Error && told.ended.is_some() && told.message.unwrap().starts_with("Cut") && told.user == "ana" && told.vm == Some(100));
            assert_eq!(t.get(other).unwrap().state, State::Error);
            assert_eq!(t.get(short).unwrap().state, State::Ok);
            assert_eq!(t.list().len(), 3, "told once, also at start {again}");
        }
        // Told, and the server ended before the note was deleted.
        let line = std::fs::read_to_string(d.join("tasks.jsonl")).unwrap().lines().find(|l| l.contains("back up")).unwrap().to_string();
        std::fs::write(d.join("tasks.open"), line + "\n{").unwrap();
        assert_eq!(open().list().len(), 3);
        let _ = std::fs::remove_dir_all(d);
    }

    #[tokio::test]
    async fn old_records_keep_what_they_said() {
        let d = folder();
        let file = d.join("tasks.jsonl");
        let old = |id: u64, action: &str| format!(r#"{{"id":{id},"action":"{action}","vm":null,"user":"a","started":1,"ended":2,"state":"ok","message":"{action}"}}"#);
        // As versions before left it: a number twice, a line that is not text, and the last one cut.
        let mut text = format!("{}\n{}\n", old(5, "first"), old(5, "second")).into_bytes();
        text.extend(b"\xff\xfe\n");
        text.extend(format!("{}\n{}", old(9, "third"), &old(10, "cut")[..20]).into_bytes());
        std::fs::write(&file, text).unwrap();
        let t = Arc::new(Tasks::load(file.clone()));
        assert_eq!(t.list().iter().map(|t| t.action.as_str()).collect::<Vec<_>>(), ["third", "second", "first"]);
        let id = done(&t, "new").await;
        assert!(id > 10);
        for t in [t, Arc::new(Tasks::load(file))] {
            let l = t.list();
            assert_eq!(l.iter().map(|t| t.action.as_str()).collect::<Vec<_>>(), ["new", "third", "second", "first"]);
            assert!(l[1..].iter().all(|t| t.message.as_deref() == Some(&t.action) && t.ended == Some(2)));
        }
        let _ = std::fs::remove_dir_all(d);
    }
}
