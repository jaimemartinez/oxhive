//! Operation log: every change runs as a task and is recorded.

use crate::audit::{Audit, Job, Outcome};
use crate::audit_api::outcome;
use crate::error::Result;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::future::Future;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

const KEEP: usize = 200;
/// They may be so many that nothing else would be left on the list.
pub const SNAPSHOT: &str = "automatic snapshot";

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
}

impl Tasks {
    pub fn load(file: PathBuf) -> Self {
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        let mut list: VecDeque<Task> = text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
        while list.len() > KEEP {
            list.pop_front();
        }
        Self { audit: Audit::new(file.with_file_name("audit")), list: Mutex::new(list), file }
    }

    /// Most recent first.
    pub fn list(&self) -> Vec<Task> {
        self.list.lock().unwrap().iter().rev().cloned().collect()
    }

    pub fn get(&self, id: u64) -> Option<Task> {
        self.list.lock().unwrap().iter().find(|t| t.id == id).cloned()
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
            let id = list.back().map_or(1, |t| t.id + 1);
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
            id
        };
        let this = self.clone();
        // Nested task so that a panic is also recorded as an error.
        let job = Job::new(&self.audit, action, vm);
        let work = tokio::spawn(job.clone().run(work));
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
        let Some(t) = list.iter_mut().find(|t| t.id == id) else { return };
        t.state = state;
        t.message = message;
        t.ended = Some(now());
        let line = serde_json::to_string(t).expect("a task is always serialisable");
        let written = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.file)
            .and_then(|mut f| writeln!(f, "{line}"));
        if let Err(e) = written {
            eprintln!("Could not save the task log: {e}");
        }
    }
}
