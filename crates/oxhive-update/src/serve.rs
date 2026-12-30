//! Answers the VM manager, and nobody else. It does one update at a time.

use crate::engine;
use crate::package::{self, Kept};
use crate::proto::{Ask, Fault, Job, MAX_PACKAGE, MAX_QUESTION, Phase, Release, Result, Status};
use crate::sign;
use crate::system::{System, read_job, rehearse};
use std::fs::{self, Permissions};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::SocketAddr;
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const MAX_TALKS: usize = 16;
/// The one of whoever administers the node, and the one that comes with the package.
const KEYS: [&str; 2] = ["/etc/oxhive/update-keys", "/usr/lib/oxhive/update-keys"];

pub struct Settings {
    pub dir: PathBuf,
    pub supervisor: SocketAddr,
    pub uid: u32,
}

pub struct Updater {
    set: Settings,
    seen: Arc<Mutex<Job>>,
    /// Changing the package that was put, or using it.
    turn: Mutex<()>,
    busy: AtomicBool,
}

fn refused(m: impl Into<String>) -> Fault {
    Fault::Refused(m.into())
}

fn ready(dir: &Path) -> Option<Release> {
    serde_json::from_slice(&fs::read(dir.join("ready.json")).ok()?).ok()
}

impl Updater {
    pub fn new(set: Settings) -> anyhow::Result<Self> {
        Kept::open(set.dir.clone())?;
        let job = read_job(&set.dir).map_err(anyhow::Error::msg)?;
        Ok(Self { set, seen: Arc::new(Mutex::new(job)), turn: Mutex::new(()), busy: AtomicBool::new(false) })
    }

    fn system(&self) -> System {
        System { kept: Kept(self.set.dir.clone()), supervisor: self.set.supervisor, uid: self.set.uid, seen: self.seen.clone() }
    }

    fn job(&self) -> Job {
        self.seen.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn status(&self) -> Status {
        let (installed, job, kept) = (package::installed(), self.job(), Kept(self.set.dir.clone()));
        // Only the one that was running just before this one.
        let previous = job.from.clone().filter(|f| job.phase == Phase::Done && job.can_return() && job.to == installed && kept.get(f).is_some());
        let no_return = previous.as_ref().and_then(|p| package::reads_store(p).err());
        let previous = previous.filter(|_| no_return.is_none());
        Status { installed, ready: ready(&self.set.dir), previous, no_return, keys: sign::keys(&KEYS.map(Path::new)).len(), job }
    }

    fn idle(&self) -> Result<()> {
        if self.busy.load(Ordering::SeqCst) || self.job().phase.under_way() { Err(refused("an update is already under way")) } else { Ok(()) }
    }

    /// What anybody could have sent, until it is known who signed it.
    fn put(&self, from: &mut dyn Read, size: u64, signature: &str) -> Result<Release> {
        self.idle()?;
        let Ok(_turn) = self.turn.try_lock() else { return Err(refused("another package is arriving")) };
        let keys = sign::keys(&KEYS.map(Path::new));
        if keys.is_empty() {
            return Err(refused("this node trusts no key yet, so it cannot be known who made the package"));
        }
        if size == 0 || size > MAX_PACKAGE {
            return Err(refused(format!("a package has at most {} MiB", MAX_PACKAGE >> 20)));
        }
        self.forget();
        let part = self.set.dir.join("put.part");
        let done = (|| {
            let mut f = fs::File::create(&part)?;
            let n = std::io::copy(&mut from.take(size), &mut f)?;
            f.sync_all()?;
            std::io::Result::Ok(n)
        })();
        let checked = match done {
            Ok(n) if n == size => fs::File::open(&part).map_err(|e| Fault::Failed(e.to_string())).and_then(|f| sign::verify(f, signature, &keys).map_err(Fault::Refused)),
            Ok(_) => Err(refused("the package did not arrive whole")),
            Err(e) => Err(Fault::Failed(format!("the package could not be kept: {e}"))),
        };
        let keep = checked.and_then(|_| {
            let r = package::read(&part).map_err(|e| refused(format!("this package cannot be installed: {e}")))?;
            self.check(&r)?;
            rehearse(&part).map_err(Fault::Refused)?;
            let io = |e: std::io::Error| Fault::Failed(e.to_string());
            Kept(self.set.dir.clone()).keep(&part, &r).map_err(io)?;
            fs::write(self.set.dir.join("ready.json"), serde_json::to_vec(&r).map_err(|e| Fault::Failed(e.to_string()))?).map_err(io)?;
            Ok(r)
        });
        let _ = fs::remove_file(&part);
        keep
    }

    /// That one may follow the other. An older one is never taken from here, even signed: whoever took over the
    /// VM manager would bring back an error that was already corrected.
    fn check(&self, new: &Release) -> Result<Release> {
        let old = package::installed().ok_or_else(|| refused("the installed version does not say which format its data have: update it once by hand"))?;
        if new.version == old.version {
            return Err(refused(format!("version {} is already installed", old.version)));
        }
        if new.data < old.data {
            return Err(refused(format!("version {} cannot read the data that version {} already wrote", new.version, old.version)));
        }
        if !package::is_newer(&new.version, &old.version) {
            return Err(refused(format!("version {} is older than the installed one, {}", new.version, old.version)));
        }
        Ok(old)
    }

    fn forget(&self) {
        let _ = fs::remove_file(self.set.dir.join("ready.json"));
        let job = self.job();
        Kept(self.set.dir.clone()).only(&[&job.from, &job.to].into_iter().flatten().collect::<Vec<_>>());
    }

    fn start(self: &Arc<Self>, version: &str, no_return: bool) -> Result<()> {
        let new = ready(&self.set.dir).filter(|r| r.version == version).ok_or_else(|| refused("that package is no longer here: choose it again"))?;
        let old = self.check(&new)?;
        if new.data != old.data && !no_return {
            return Err(refused(format!("version {} changes the format of the data, so there is no way back to {}", new.version, old.version)));
        }
        self.go(old, new)
    }

    fn back(self: &Arc<Self>, version: &str) -> Result<()> {
        let s = self.status();
        match (s.previous, s.installed) {
            (Some(p), Some(i)) if p.version == version => self.go(i, p),
            _ if s.no_return.is_some() => Err(refused(s.no_return.unwrap_or_default())),
            _ => Err(refused("that version is not kept here, or it cannot read the data of the one that is installed")),
        }
    }

    /// Answers at once: whoever asks is going to be restarted.
    pub fn go(self: &Arc<Self>, old: Release, new: Release) -> Result<()> {
        self.idle()?;
        if self.busy.swap(true, Ordering::SeqCst) {
            return Err(refused("an update is already under way"));
        }
        let kept = Kept(self.set.dir.clone());
        let prepared = kept.keep_installed(&old).and_then(|()| kept.get(&new).ok_or_else(|| "the new package is damaged: choose it again".to_string()).and_then(|f| rehearse(&f)));
        if let Err(e) = prepared {
            self.busy.store(false, Ordering::SeqCst);
            return Err(refused(e));
        }
        // From now on whoever asks sees this one, and not the last.
        *self.seen.lock().unwrap_or_else(|e| e.into_inner()) = Job { phase: Phase::Installing, from: Some(old.clone()), to: Some(new.clone()), ..Job::default() };
        let this = self.clone();
        std::thread::spawn(move || {
            let mut h = this.system();
            let done = engine::run(&mut h, old, new);
            this.finish(h, done);
        });
        Ok(())
    }

    /// With the services running, what was left halfway.
    pub fn resume(self: &Arc<Self>) {
        let job = self.job();
        if !job.phase.under_way() {
            return;
        }
        self.busy.store(true, Ordering::SeqCst);
        let this = self.clone();
        std::thread::spawn(move || {
            let mut h = this.system();
            // If `recover` did not get to run, its part is done now.
            let done = match job.phase {
                Phase::Installing | Phase::Undoing => whole(&mut h, job),
                _ => Ok(job),
            }.and_then(|j| engine::resume(&mut h, j));
            this.finish(h, done);
        });
    }

    fn finish(&self, mut h: System, mut done: std::result::Result<Job, String>) {
        // It could not be written down, as with a full disk. It is never left halfway for that.
        while let Err(e) = &done {
            eprintln!("Halfway: {e}. Trying again in 10 seconds");
            std::thread::sleep(Duration::from_secs(10));
            let job = self.job();
            done = if job.phase.under_way() { whole(&mut h, job).and_then(|j| engine::resume(&mut h, j)) } else { Ok(job) };
        }
        let job = self.job();
        println!("Ended: {:?}. {}", job.phase, job.why.as_deref().unwrap_or_default());
        self.forget();
        self.busy.store(false, Ordering::SeqCst);
        // This process is still the old one. The unit starts the new one.
        std::process::exit(0);
    }

    fn answer(self: &Arc<Self>, ask: Ask, rest: &mut dyn Read) -> Result<serde_json::Value> {
        fn value(v: impl serde::Serialize) -> Result<serde_json::Value> {
            serde_json::to_value(v).map_err(|e| Fault::Failed(e.to_string()))
        }
        match ask {
            Ask::Status {} => value(self.status()),
            Ask::Put { size, signature } => value(self.put(rest, size, &signature)?),
            Ask::Drop {} => {
                self.idle()?;
                let Ok(_turn) = self.turn.try_lock() else { return Err(refused("another package is arriving")) };
                self.forget();
                value(())
            }
            Ask::Start { version, no_return } => value(self.start(&version, no_return)?),
            Ask::Back { version } => value(self.back(&version)?),
        }
    }

    fn attend(self: &Arc<Self>, s: UnixStream) -> std::io::Result<()> {
        let peer = rustix::net::sockopt::socket_peercred(&s)?.uid.as_raw();
        if peer != self.set.uid {
            eprintln!("Refused: user {peer} is not the one of the VM manager");
            return Ok(());
        }
        s.set_read_timeout(Some(Duration::from_secs(60)))?;
        s.set_write_timeout(Some(Duration::from_secs(10)))?;
        let mut from = BufReader::new(&s);
        let mut line = vec![];
        from.by_ref().take(MAX_QUESTION).read_until(b'\n', &mut line)?;
        let ask = if line.ends_with(b"\n") { serde_json::from_slice(&line).ok() } else { None };
        let answer = ask.ok_or_else(|| refused("the question is not understood")).and_then(|a| self.answer(a, &mut from));
        if let Err(e) = &answer {
            eprintln!("Not done: {e}");
        }
        (&s).write_all(&serde_json::to_vec(&answer)?)?;
        s.shutdown(std::net::Shutdown::Write)?;
        // Closing with something unread would take the reason with it.
        std::io::copy(&mut from.take(MAX_PACKAGE), &mut std::io::sink()).map(drop)
    }

    pub fn serve(self: Arc<Self>, dir: &Path) -> anyhow::Result<()> {
        fs::create_dir_all(dir)?;
        fs::set_permissions(dir, Permissions::from_mode(0o755))?;
        let path = dir.join("vm.sock");
        if fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_socket()) {
            fs::remove_file(&path)?;
        }
        let listener = UnixListener::bind(&path)?;
        // Who may ask is decided for each connection: this is only to be found.
        fs::set_permissions(&path, Permissions::from_mode(0o666))?;
        println!("Serving at {}", path.display());
        self.resume();
        let talks = Arc::new(AtomicUsize::new(0));
        for s in listener.incoming() {
            let Ok(s) = s else {
                std::thread::sleep(Duration::from_millis(100));
                continue;
            };
            let place = Place(talks.clone());
            if talks.fetch_add(1, Ordering::SeqCst) >= MAX_TALKS {
                continue;
            }
            let this = self.clone();
            std::thread::spawn(move || {
                let _place = place;
                let _ = this.attend(s);
            });
        }
        Ok(())
    }
}

/// The files of one version. Without the volume of the data it waits: who gives up here would leave the packages of the node halfway.
fn whole(h: &mut System, job: Job) -> std::result::Result<Job, String> {
    crate::package::data_there()?;
    engine::recover(h, job)
}

/// Before the services start. Without anything halfway it does nothing.
pub fn recover(set: Settings) -> anyhow::Result<()> {
    let up = Updater::new(set)?;
    let job = up.job();
    if job.phase.under_way() {
        let mut h = up.system();
        let job = whole(&mut h, job).map_err(anyhow::Error::msg)?;
        println!("After a cut: {:?}. {}", job.phase, job.why.unwrap_or_default());
    }
    Ok(())
}

struct Place(Arc<AtomicUsize>);

impl Drop for Place {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}
