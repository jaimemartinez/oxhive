//! The folder of a repository in the hands of another process.
//!
//! A thread that asks something of a drive can stay in the kernel for ever, where nothing ends it, and take with it the process that it is
//! of: its ports, its locks, and the wait of whoever asked. A network drive that is cut in the middle of a copy does that. So the files of a
//! drive that can hang are only touched by another process, which does nothing else: it is given up when it does not answer, and there is
//! another one. It never has the keys, nor sees anything that is not encrypted in an encrypted repository: only names and bytes.
//!
//! What it does is what `Folder` does, with the same promises about what is written. One that is given up is killed, and does nothing more
//! than what the kernel had already begun. Its locks are let go when that ends and not before, so nobody cleans under a write that comes late.

use crate::place::{Folder, Folders, Held, Lock, Place};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{self, BufReader, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// How often the other process says of each thing whether it goes on.
const BEAT: Duration = Duration::from_secs(5);
/// Most that is waited for a lock that somebody has, while the drive answers.
const LONGEST_LOCK: Duration = Duration::from_secs(3600);

#[derive(Clone, Copy)]
pub struct Limits {
    /// Without a step for this long, it is given up.
    pub hung: Duration,
    /// Whoever only looks does not wait longer than this.
    pub look: Duration,
}

impl Default for Limits {
    /// Linux gives a server of SMB for lost after two minutes, and may still go on by itself after that.
    fn default() -> Self {
        Self { hung: Duration::from_secs(180), look: Duration::from_secs(20) }
    }
}

/// Nobody knows what there is: neither that it is damaged nor that it is missing.
#[derive(Debug)]
struct NoAnswer(String);

impl std::fmt::Display for NoAnswer {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NoAnswer {}

/// The same as `no_answer`.
pub fn is_silent(e: &io::Error) -> bool {
    e.get_ref().is_some_and(|e| e.is::<NoAnswer>())
}

/// Whether something failed because the drive did not answer.
pub fn no_answer(e: &anyhow::Error) -> bool {
    e.chain().any(|e| e.downcast_ref::<io::Error>().is_some_and(is_silent))
}

#[derive(Serialize, Deserialize)]
enum Ask {
    Read(String),
    Exists(String),
    Refresh(String),
    Write(String),
    WriteNew(String),
    Store(u64, String),
    Settle(u64, Vec<String>),
    Waits(u64, String),
    Forget(u64),
    List(String),
    Remove(String),
    SetAside(String, String),
    IsBack(String, String),
    Lock(Lock),
    Check(u64),
    Unlock(u64),
    Cleaning,
    Sweep,
    Folders(Folders),
    /// Why there is no permission for that.
    Refused(String),
    Real,
    /// Free and in all, of the nearest folder that there is.
    Space,
    /// How many more files its drive takes, and in all. None if only the space limits them.
    Files,
    Device,
    /// Whoever asked for this one does not wait for it any more.
    Leave(u64),
}

/// An error as it travels: what each one says, from the outermost, and what the system said.
#[derive(Serialize, Deserialize)]
struct Fault {
    around: Vec<String>,
    code: Option<i32>,
    kind: u8,
    text: String,
    /// The innermost one is of the system.
    system: bool,
}

const KINDS: [ErrorKind; 12] = [
    ErrorKind::Other, ErrorKind::NotFound, ErrorKind::PermissionDenied, ErrorKind::AlreadyExists, ErrorKind::StorageFull, ErrorKind::WouldBlock,
    ErrorKind::TimedOut, ErrorKind::Interrupted, ErrorKind::InvalidInput, ErrorKind::InvalidData, ErrorKind::NotADirectory, ErrorKind::UnexpectedEof,
];

impl From<anyhow::Error> for Fault {
    fn from(e: anyhow::Error) -> Self {
        let mut around: Vec<String> = e.chain().map(|e| e.to_string()).collect();
        let text = around.pop().unwrap_or_default();
        let system = e.root_cause().downcast_ref::<io::Error>();
        let kind = system.and_then(|s| KINDS.iter().position(|k| *k == s.kind())).unwrap_or(0) as u8;
        Self { around, code: system.and_then(io::Error::raw_os_error), kind, text, system: system.is_some() }
    }
}

impl Fault {
    fn system(self) -> io::Error {
        match self.code {
            Some(c) => io::Error::from_raw_os_error(c),
            None => io::Error::new(KINDS.get(self.kind as usize).copied().unwrap_or(ErrorKind::Other), self.text),
        }
    }

    fn whole(mut self) -> anyhow::Error {
        let around = std::mem::take(&mut self.around);
        let inner = if self.system { anyhow::Error::new(self.system()) } else { anyhow::anyhow!(self.text) };
        around.into_iter().rev().fold(inner, anyhow::Error::context)
    }
}

const DONE: u8 = 0;
const FAILED: u8 = 1;
const GOES_ON: u8 = 2;
/// More than any piece, list or record.
const LONGEST: u32 = 1 << 30;

fn number<const N: usize>(from: &mut impl Read) -> io::Result<[u8; N]> {
    let mut b = [0; N];
    from.read_exact(&mut b)?;
    Ok(b)
}

fn bytes(from: &mut impl Read) -> io::Result<Vec<u8>> {
    let len = u32::from_le_bytes(number(from)?);
    if len > LONGEST {
        return Err(ErrorKind::InvalidData.into());
    }
    let mut b = vec![0; len as usize];
    from.read_exact(&mut b)?;
    Ok(b)
}

fn length(b: &[u8]) -> io::Result<[u8; 4]> {
    u32::try_from(b.len()).ok().filter(|n| *n <= LONGEST).map(u32::to_le_bytes).ok_or_else(|| io::Error::new(ErrorKind::InvalidInput, "too long"))
}

// ---- The process apart ----

/// What one thread of the process apart has done, for whoever waits.
#[derive(Default)]
struct Steps {
    count: AtomicU64,
    left: AtomicBool,
}

thread_local!(static STEPS: RefCell<Option<Arc<Steps>>> = const { RefCell::new(None) });

/// Between two things that the drive does. Nothing where nobody counts them.
pub(crate) fn step() -> io::Result<()> {
    STEPS.with_borrow(|s| match s {
        Some(s) if s.left.load(Ordering::Relaxed) => Err(io::Error::other("nobody waits for this any more")),
        Some(s) => {
            s.count.fetch_add(1, Ordering::Relaxed);
            Ok(())
        }
        None => Ok(()),
    })
}

/// For the threads that do a part of the same.
pub(crate) fn along<T>(f: impl FnOnce() -> T) -> impl FnOnce() -> T {
    let mine = STEPS.with_borrow(Clone::clone);
    move || {
        STEPS.set(mine);
        f()
    }
}

struct Hands {
    folder: Folder,
    dir: PathBuf,
    locks: Mutex<HashMap<u64, Arc<dyn Held>>>,
    going: Mutex<HashMap<u64, Arc<Steps>>>,
}

fn told(v: &impl Serialize) -> Result<Vec<u8>> {
    Ok(serde_json::to_vec(v)?)
}

impl Hands {
    fn there(&self) -> &Path {
        self.dir.ancestors().find(|p| p.is_dir()).unwrap_or(&self.dir)
    }

    fn lock(&self, id: u64) -> Result<Arc<dyn Held>> {
        self.locks.lock().unwrap().get(&id).cloned().context("that lock is not held")
    }

    fn done(&self, id: u64, ask: Ask, body: Vec<u8>) -> Result<Vec<u8>> {
        let f = &self.folder;
        match ask {
            Ask::Read(n) => Ok(f.read(&n)?),
            Ask::Exists(n) => told(&f.exists(&n)?),
            Ask::Refresh(n) => told(&f.refresh(&n)),
            Ask::Write(n) => told(&f.write(&n, &body)?),
            Ask::WriteNew(n) => told(&f.write_new(&n, &body)?),
            Ask::Store(batch, n) => told(&f.store(batch, &n, body)?),
            Ask::Settle(batch, names) => told(&f.settle(batch, &names)?),
            Ask::Waits(batch, n) => told(&f.waits(batch, &n)),
            Ask::Forget(batch) => told(&f.forget(batch)),
            Ask::List(n) => told(&f.list(&n)?),
            Ask::Remove(n) => told(&f.remove(&n)?),
            Ask::SetAside(chunk, id) => told(&f.set_aside(&chunk, &id)),
            Ask::IsBack(chunk, id) => told(&f.is_back(&chunk, &id)?),
            Ask::Lock(what) => {
                let held = f.lock(what)?;
                let got = held.is_some();
                if let Some(h) = held {
                    self.locks.lock().unwrap().insert(id, Arc::from(h));
                }
                told(&got)
            }
            Ask::Check(lock) => told(&self.lock(lock)?.check()?),
            Ask::Unlock(lock) => {
                let held = self.locks.lock().unwrap().remove(&lock);
                drop(held);
                told(&())
            }
            Ask::Cleaning => told(&f.cleaning()?),
            Ask::Sweep => told(&f.sweep()?),
            Ask::Folders(how) => told(&f.folders(how)?),
            Ask::Refused(n) => told(&f.refused(&n, ErrorKind::PermissionDenied.into()).to_string()),
            Ask::Real => told(&f.real()?),
            Ask::Space => {
                #[cfg(target_os = "linux")]
                {
                    let s = rustix::fs::statvfs(self.there()).map_err(io::Error::from)?;
                    told(&(s.f_bavail.saturating_mul(s.f_frsize), s.f_blocks.saturating_mul(s.f_frsize)))
                }
                #[cfg(not(target_os = "linux"))]
                {
                    anyhow::bail!("the space of {} is not known", self.there().display())
                }
            }
            Ask::Files => {
                #[cfg(unix)]
                {
                    let s = rustix::fs::statvfs(self.there()).map_err(io::Error::from)?;
                    told(&Some((s.f_favail, s.f_files)).filter(|(_, all)| *all > 0))
                }
                #[cfg(not(unix))]
                {
                    told(&None::<(u64, u64)>)
                }
            }
            Ask::Device => {
                #[cfg(unix)]
                {
                    told(&std::os::unix::fs::MetadataExt::dev(&std::fs::metadata(self.there())?))
                }
                #[cfg(not(unix))]
                {
                    anyhow::bail!("the drive of {} is not known", self.there().display())
                }
            }
            Ask::Leave(_) => Ok(vec![]),
        }
    }
}

fn say(out: &Mutex<io::Stdout>, id: u64, how: u8, body: &[u8]) -> io::Result<()> {
    let head = [&id.to_le_bytes()[..], &[how], &length(body)?].concat();
    let mut out = out.lock().unwrap();
    out.write_all(&head)?;
    out.write_all(body)?;
    out.flush()
}

/// What the process apart does, until whoever began it closes its input.
pub fn serve(dir: &Path) -> Result<()> {
    let hands = Arc::new(Hands { folder: Folder::new(dir), dir: dir.into(), locks: Mutex::default(), going: Mutex::default() });
    let out = Arc::new(Mutex::new(io::stdout()));
    let (h, o) = (hands.clone(), out.clone());
    std::thread::Builder::new().spawn(move || {
        let mut before: HashMap<u64, u64> = HashMap::new();
        loop {
            std::thread::sleep(BEAT);
            let now: HashMap<u64, u64> = h.going.lock().unwrap().iter().map(|(id, s)| (*id, s.count.load(Ordering::Relaxed))).collect();
            for (id, n) in &now {
                if before.get(id).copied().unwrap_or(0) != *n && say(&o, *id, GOES_ON, &[]).is_err() {
                    return;
                }
            }
            before = now;
        }
    })?;
    let mut from = BufReader::with_capacity(1 << 16, io::stdin().lock());
    // An error is that nobody is there any more.
    let mut next = || -> io::Result<(u64, Ask, Vec<u8>)> {
        let id = u64::from_le_bytes(number(&mut from)?);
        let ask = serde_json::from_slice(&bytes(&mut from)?)?;
        Ok((id, ask, bytes(&mut from)?))
    };
    while let Ok((id, ask, body)) = next() {
        if let Ask::Leave(of) = ask {
            if let Some(s) = hands.going.lock().unwrap().get(&of) {
                s.left.store(true, Ordering::Relaxed);
            }
            continue;
        }
        let steps = Arc::new(Steps::default());
        hands.going.lock().unwrap().insert(id, steps.clone());
        let (h, o) = (hands.clone(), out.clone());
        // One for each: those that hang do not keep the others.
        let begun = std::thread::Builder::new().spawn(move || {
            STEPS.set(Some(steps));
            let (how, body) = match h.done(id, ask, body) {
                Ok(b) => (DONE, b),
                Err(e) => (FAILED, serde_json::to_vec(&Fault::from(e)).unwrap_or_default()),
            };
            h.going.lock().unwrap().remove(&id);
            let _ = say(&o, id, how, &body);
        });
        if let Err(e) = begun {
            hands.going.lock().unwrap().remove(&id);
            say(&out, id, FAILED, &serde_json::to_vec(&Fault::from(anyhow::Error::new(e)))?)?;
        }
    }
    // With something halfway the locks go with the process, when the kernel ends with it.
    if hands.going.lock().unwrap().is_empty() {
        hands.locks.lock().unwrap().clear();
    }
    std::process::exit(0)
}

// ---- Whoever asks ----

struct Pending {
    /// Since its last step, for this process and for people.
    at: (Instant, SystemTime),
    /// To be let in, which can take as long as another one has it.
    lock: bool,
    /// Whoever asked gave up.
    left: bool,
    answer: Option<(u8, Vec<u8>)>,
    bell: Arc<Condvar>,
}

#[derive(Default)]
struct Table {
    last: u64,
    pending: HashMap<u64, Pending>,
    /// It is not to be used for anything new, since then.
    retired: Option<SystemTime>,
    /// It was given up and has not answered anything since.
    silent: bool,
    ended: bool,
}

struct Shared {
    table: Mutex<Table>,
    child: Mutex<Child>,
    /// The process does not exist any more.
    gone: Arc<AtomicBool>,
}

/// A process that has the folder of a repository in its hands. The last one to let go of it ends it.
pub struct Apart {
    dir: PathBuf,
    limits: Limits,
    shared: Arc<Shared>,
    to: Mutex<Option<mpsc::Sender<Vec<u8>>>>,
}

impl Apart {
    /// `run` becomes a process that calls `serve` with `dir`.
    pub fn start(dir: &Path, mut run: Command, limits: Limits) -> Result<Arc<Self>> {
        let mut child = run.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().context("the process that uses the drive could not be started")?;
        let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else { anyhow::bail!("the process that uses the drive has no way to answer") };
        // A whole piece at a time. With less it only goes slower.
        #[cfg(target_os = "linux")]
        {
            let _ = rustix::pipe::fcntl_setpipe_size(&stdin, 1 << 20);
            let _ = rustix::pipe::fcntl_setpipe_size(&stdout, 1 << 20);
        }
        let shared = Arc::new(Shared { table: Mutex::default(), child: Mutex::new(child), gone: Arc::default() });
        let (to, asked) = mpsc::channel::<Vec<u8>>();
        let me = Arc::new(Self { dir: dir.into(), limits, shared: shared.clone(), to: Mutex::new(Some(to)) });
        // With a thread of its own nobody waits for a process that does not read. When there is nobody left to ask, its input is closed.
        let end = |s: &Shared| drop(s.child.lock().unwrap().kill());
        std::thread::Builder::new().spawn(move || while let Ok(b) = asked.recv() && stdin.write_all(&b).is_ok() {}).inspect_err(|_| end(&shared))?;
        let s = shared.clone();
        std::thread::Builder::new().spawn(move || s.listen(stdout)).inspect_err(|_| end(&shared))?;
        Ok(me)
    }

    fn no_answer(&self) -> io::Error {
        io::Error::new(ErrorKind::TimedOut, NoAnswer(format!("The drive of {} does not answer", self.dir.display())))
    }

    /// The answer, or that there is none.
    fn ask(&self, ask: &Ask, body: &[u8], look: bool) -> io::Result<Result<Vec<u8>, Fault>> {
        self.numbered(ask, body, look).map(|(_, answer)| answer)
    }

    /// The same with the number that it was asked with.
    fn numbered(&self, ask: &Ask, body: &[u8], look: bool) -> io::Result<(u64, Result<Vec<u8>, Fault>)> {
        let head = serde_json::to_vec(ask)?;
        let (bell, begun) = (Arc::new(Condvar::new()), Instant::now());
        let mut t = self.shared.table.lock().unwrap();
        if t.ended || t.silent {
            return Err(self.no_answer());
        }
        t.last += 1;
        let (id, lock) = (t.last, matches!(ask, Ask::Lock(_)));
        t.pending.insert(id, Pending { at: (begun, SystemTime::now()), lock, left: false, answer: None, bell: bell.clone() });
        drop(t);
        let frame = [&id.to_le_bytes()[..], &length(&head)?, &head, &length(body)?, body].concat();
        if let Some(to) = &*self.to.lock().unwrap() {
            // If it is not there, whoever listens says so.
            let _ = to.send(frame);
        }
        let limit = if look { self.limits.look } else { self.limits.hung };
        let mut t = self.shared.table.lock().unwrap();
        loop {
            let ended = t.ended;
            let p = t.pending.get_mut(&id).expect("only its owner takes it away");
            if let Some((how, body)) = p.answer.take() {
                t.pending.remove(&id);
                return Ok((id, if how == DONE { Ok(body) } else { Err(serde_json::from_slice(&body)?) }));
            }
            if ended {
                t.pending.remove(&id);
                return Err(self.no_answer());
            }
            let left = limit.saturating_sub(p.at.0.elapsed());
            if !left.is_zero() {
                t = bell.wait_timeout(t, left).unwrap().0;
                continue;
            }
            if lock && !look && begun.elapsed() < LONGEST_LOCK {
                // Somebody may have it. If the drive answers, that is what it is.
                drop(t);
                let there = self.ask(&Ask::Exists("lock".into()), &[], false).is_ok();
                t = self.shared.table.lock().unwrap();
                if there {
                    if let Some(p) = t.pending.get_mut(&id) {
                        p.at = (Instant::now(), SystemTime::now());
                    }
                    continue;
                }
            }
            let since = t.pending.get_mut(&id).map(|p| {
                p.left = true;
                p.at.1
            });
            if !look {
                t.silent = true;
                t.retired = t.retired.or(since);
                drop(t);
                self.leave(id);
            }
            return Err(self.no_answer());
        }
    }

    fn leave(&self, id: u64) {
        let head = serde_json::to_vec(&Ask::Leave(id)).unwrap_or_default();
        if let (Some(to), Ok(len)) = (&*self.to.lock().unwrap(), length(&head)) {
            let _ = to.send([&0u64.to_le_bytes()[..], &len, &head, &0u32.to_le_bytes()].concat());
        }
    }

    fn system<T: for<'a> Deserialize<'a>>(&self, ask: &Ask) -> io::Result<T> {
        let b = self.ask(ask, &[], false)?.map_err(Fault::system)?;
        Ok(serde_json::from_slice(&b)?)
    }

    /// Without waiting long, and not at all while the one before still waits: whoever looks again would learn nothing.
    fn look(&self, ask: &Ask) -> io::Result<Vec<u8>> {
        if self.shared.table.lock().unwrap().pending.values().any(|p| p.left) {
            return Err(self.no_answer());
        }
        self.ask(ask, &[], true)?.map_err(Fault::system)
    }

    fn looked<T: for<'a> Deserialize<'a>>(&self, ask: &Ask) -> io::Result<T> {
        Ok(serde_json::from_slice(&self.look(ask)?)?)
    }

    fn whole<T: for<'a> Deserialize<'a>>(&self, ask: &Ask, body: &[u8]) -> Result<T> {
        let b = self.ask(ask, body, false)?.map_err(Fault::whole)?;
        Ok(serde_json::from_slice(&b)?)
    }

    /// Whether another one has to take its place: it ended, or something that nobody waits for did not come in time either.
    pub fn is_over(&self) -> bool {
        let mut t = self.shared.table.lock().unwrap();
        let hung = t.pending.values().filter(|p| !p.lock && p.at.0.elapsed() >= self.limits.hung).map(|p| p.at.1).min();
        t.retired = t.retired.or(hung);
        t.ended || t.retired.is_some()
    }

    /// Unix seconds since something waits, if it is longer than whoever looks waits.
    pub fn silent_since(&self) -> Option<u64> {
        let t = self.shared.table.lock().unwrap();
        let late = t.pending.values().filter(|p| !p.lock && p.at.0.elapsed() >= self.limits.look).map(|p| p.at.1);
        late.chain(t.retired).min().map(|at| at.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()))
    }

    /// True when its process does not exist any more.
    pub fn end(&self) -> Arc<AtomicBool> {
        self.shared.gone.clone()
    }

    pub fn process(&self) -> u32 {
        self.shared.child.lock().unwrap().id()
    }

    // ---- What is asked of the folder without opening the repository ----

    /// As `Repo::header`, but of a folder.
    pub fn header(&self) -> io::Result<Vec<u8>> {
        self.look(&Ask::Read("format.json".into()))
    }

    pub fn has(&self, name: &str) -> io::Result<bool> {
        self.looked(&Ask::Exists(name.into()))
    }

    /// Whether there is any backup, readable or not.
    pub fn has_backups(&self) -> io::Result<bool> {
        match self.looked::<Vec<(String, u64)>>(&Ask::List("backups".into())) {
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
            all => all.map(|a| !a.is_empty()),
        }
    }

    /// Free and in all.
    pub fn space(&self) -> io::Result<(u64, u64)> {
        self.looked(&Ask::Space)
    }

    pub fn files(&self) -> io::Result<Option<(u64, u64)>> {
        self.looked(&Ask::Files)
    }

    /// The number that the system gives to its drive.
    pub fn device(&self) -> io::Result<u64> {
        self.looked(&Ask::Device)
    }

    /// As `refused`, for one that said that there is no permission.
    pub fn refused(&self, name: &str) -> anyhow::Error {
        self.looked::<String>(&Ask::Refused(name.into())).map_or_else(anyhow::Error::new, anyhow::Error::msg)
    }

    /// Where the folder really is.
    pub fn real(&self) -> io::Result<PathBuf> {
        self.looked(&Ask::Real)
    }
}

impl Drop for Apart {
    fn drop(&mut self) {
        let t = self.shared.table.lock().unwrap();
        let halfway = t.retired.is_some() || !t.pending.is_empty();
        drop(t);
        // Without an input it lets go of what it has and ends.
        self.to.lock().unwrap().take();
        if halfway {
            let _ = self.shared.child.lock().unwrap().kill();
        }
    }
}

impl Shared {
    fn listen(&self, from: impl Read) {
        let mut from = BufReader::with_capacity(1 << 16, from);
        let mut next = || -> io::Result<(u64, u8, Vec<u8>)> { Ok((u64::from_le_bytes(number(&mut from)?), number::<1>(&mut from)?[0], bytes(&mut from)?)) };
        while let Ok((id, how, body)) = next() {
            let mut t = self.table.lock().unwrap();
            t.silent = false;
            let Some(p) = t.pending.get_mut(&id) else { continue };
            if how == GOES_ON {
                p.at = (Instant::now(), SystemTime::now());
            } else if p.left {
                t.pending.remove(&id);
            } else {
                p.answer = Some((how, body));
                p.bell.notify_all();
            }
        }
        let mut t = self.table.lock().unwrap();
        t.ended = true;
        t.pending.values().for_each(|p| p.bell.notify_all());
        drop(t);
        // It has no output any more, so it has ended or is about to.
        let mut c = self.child.lock().unwrap();
        let _ = c.kill();
        let _ = c.wait();
        self.gone.store(true, Ordering::Release);
    }
}

/// A repository uses it like any other place.
pub(crate) struct Through(pub Arc<Apart>);

struct Lent(Arc<Apart>, u64);

impl Held for Lent {
    fn check(&self) -> Result<()> {
        self.0.whole(&Ask::Check(self.1), &[])
    }
}

impl Drop for Lent {
    fn drop(&mut self) {
        // One that is given up may still have a write halfway: its locks go when it does.
        if !self.0.is_over() {
            let _ = self.0.ask(&Ask::Unlock(self.1), &[], true);
        }
    }
}

impl Place for Through {
    fn read(&self, name: &str) -> io::Result<Vec<u8>> {
        self.0.ask(&Ask::Read(name.into()), &[], false)?.map_err(Fault::system)
    }

    fn exists(&self, name: &str) -> io::Result<bool> {
        self.0.system(&Ask::Exists(name.into()))
    }

    fn refresh(&self, name: &str) {
        let _ = self.0.system::<()>(&Ask::Refresh(name.into()));
    }

    fn write(&self, name: &str, data: &[u8]) -> Result<()> {
        self.0.whole(&Ask::Write(name.into()), data)
    }

    fn write_new(&self, name: &str, data: &[u8]) -> Result<bool> {
        self.0.whole(&Ask::WriteNew(name.into()), data)
    }

    fn store(&self, batch: u64, name: &str, data: Vec<u8>) -> Result<()> {
        self.0.whole(&Ask::Store(batch, name.into()), &data)
    }

    fn settle(&self, batch: u64, names: &[String]) -> Result<usize> {
        self.0.whole(&Ask::Settle(batch, names.to_vec()), &[])
    }

    fn waits(&self, batch: u64, name: &str) -> bool {
        self.0.system(&Ask::Waits(batch, name.into())).unwrap_or(false)
    }

    fn forget(&self, batch: u64) {
        let _ = self.0.system::<()>(&Ask::Forget(batch));
    }

    fn list(&self, folder: &str) -> Result<Vec<(String, u64)>> {
        self.0.whole(&Ask::List(folder.into()), &[])
    }

    fn remove(&self, name: &str) -> io::Result<()> {
        self.0.system(&Ask::Remove(name.into()))
    }

    fn set_aside(&self, chunk: &str, id: &str) {
        let _ = self.0.system::<()>(&Ask::SetAside(chunk.into(), id.into()));
    }

    fn is_back(&self, chunk: &str, id: &str) -> io::Result<bool> {
        self.0.system(&Ask::IsBack(chunk.into(), id.into()))
    }

    fn lock(&self, what: Lock) -> Result<Option<Box<dyn Held>>> {
        // The number of what was asked is that of the lock.
        let (id, got) = self.0.numbered(&Ask::Lock(what), &[], false)?;
        let got: bool = serde_json::from_slice(&got.map_err(Fault::whole)?)?;
        Ok(got.then(|| Box::new(Lent(self.0.clone(), id)) as Box<dyn Held>))
    }

    fn cleaning(&self) -> Result<()> {
        self.0.whole(&Ask::Cleaning, &[])
    }

    fn sweep(&self) -> Result<()> {
        self.0.whole(&Ask::Sweep, &[])
    }

    fn far(&self) -> bool {
        false
    }

    fn folders(&self, how: Folders) -> Result<()> {
        self.0.whole(&Ask::Folders(how), &[])
    }

    fn refused(&self, name: &str, e: io::Error) -> anyhow::Error {
        if e.kind() == ErrorKind::PermissionDenied { self.0.refused(name) } else { anyhow::Error::new(e).context(format!("cannot use {name}")) }
    }

    fn real(&self) -> io::Result<PathBuf> {
        self.0.system(&Ask::Real)
    }

    fn free(&self) -> io::Result<Option<u64>> {
        self.0.system::<(u64, u64)>(&Ask::Space).map(|s| Some(s.0))
    }
}
