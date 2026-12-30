//! The folder of a repository that is on a drive of its own is only touched by another process: one that asks a drive that hangs may never
//! come back, and this one has the machines, the page and the ports. See `oxhive_backup::Apart`.

use super::*;
use anyhow::ensure;
use oxhive_backup::{Apart, Limits};

/// Processes of one folder that were given up and have not ended yet, before no other one begins so soon.
const LEFT: usize = 4;
const LATER: Duration = Duration::from_secs(900);

#[derive(Default)]
struct Now {
    apart: Option<Arc<Apart>>,
    /// Those that were given up. The kernel ends them when it can, and if it has a fault, never.
    left: Vec<Arc<AtomicBool>>,
    /// Unix seconds since nothing answers, from the one before.
    since: Option<u64>,
    begun: Option<Instant>,
}

pub(super) struct Hands {
    dir: PathBuf,
    data: PathBuf,
    now: Mutex<Now>,
}

fn limits() -> Limits {
    if cfg!(test) { Limits { hung: Duration::from_secs(15), look: Duration::from_secs(5) } } else { Limits::default() }
}

/// What the process apart does.
pub fn main(dir: &Path) -> anyhow::Result<()> {
    #[cfg(target_os = "linux")]
    if let Err(e) = crate::confine::launcher::stay_in(dir) {
        eprintln!("Warning: the process that uses {} is not confined: {e:#}", dir.display());
    }
    oxhive_backup::keep_folder(dir)
}

impl Hands {
    pub(super) fn new(data: &Path, dir: &Path) -> Self {
        Self { dir: dir.into(), data: data.into(), now: Default::default() }
    }

    /// Without the drive of the data nothing works anyway. This looks at no drive.
    fn needed(&self) -> bool {
        if cfg!(test) && self.dir.ends_with("second") {
            return true;
        }
        mounts::drive_of(&self.dir).is_some_and(|p| !self.data.starts_with(p))
    }

    /// The process that has the folder. None if this one can use it by itself.
    pub(super) fn get(&self) -> anyhow::Result<Option<Arc<Apart>>> {
        if !self.needed() {
            return Ok(None);
        }
        let mut n = self.now.lock().unwrap();
        if let Some(a) = n.apart.take_if(|a| a.is_over()) {
            n.since = n.since.or(a.silent_since());
            n.left.push(a.end());
        }
        if let Some(a) = &n.apart {
            return Ok(Some(a.clone()));
        }
        n.left.retain(|ended| !ended.load(Ordering::Acquire));
        let soon = n.begun.is_some_and(|t| t.elapsed() < LATER);
        ensure!(n.left.len() < LEFT || !soon, NotNow(format!("The drive of {} does not answer, and {} attempts to use it are still waiting", self.dir.display(), n.left.len())));
        let mut run = files::own_command()?;
        run.arg("keep-folder").arg(&self.dir).env_clear();
        #[cfg(unix)]
        run.current_dir("/");
        #[cfg(windows)]
        if let Some(root) = std::env::var_os("SystemRoot") {
            run.env("SystemRoot", root);
        }
        let a = Apart::start(&self.dir, run, limits())?;
        n.begun = Some(Instant::now());
        n.apart = Some(a.clone());
        Ok(Some(a))
    }

    /// Another process, for one that says that there is no permission: if the drive was mounted again, what that one may use is of the other time.
    pub(super) fn other_than(&self, a: &Arc<Apart>) -> anyhow::Result<Option<Arc<Apart>>> {
        self.now.lock().unwrap().apart.take_if(|now| Arc::ptr_eq(now, a));
        self.get()
    }

    pub(super) fn answered(&self) {
        self.now.lock().unwrap().since = None;
    }

    /// Unix seconds since the drive does not answer something that was asked, if it is longer than normal.
    pub(super) fn silent_since(&self) -> Option<u64> {
        let n = self.now.lock().unwrap();
        n.since.or_else(|| n.apart.as_ref()?.silent_since())
    }

    #[cfg(test)]
    pub(super) fn process(&self) -> Option<u32> {
        self.now.lock().unwrap().apart.as_ref().map(|a| a.process())
    }
}
