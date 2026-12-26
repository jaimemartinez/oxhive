//! The thread that owns the data that this node keeps for a location. Whatever is waiting is
//! stored together, and with nothing to do it checks what is stored.

use crate::disk::FileDisk;
use crate::engine::{Config, Engine, Format};
use crate::proto::{Lease, Request, Response};
use crate::replica::Replica;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// Requests stored together, at most.
const TOGETHER: usize = 64;
/// Bytes read at a time while scrubbing.
const SLICE: u64 = 256 << 10;

/// Before anything is known.
pub const READING: &str = "is still reading its data";

type Tell<'a> = &'a dyn Fn(&dyn Fn(&mut Facts));
pub type Done = Box<dyn FnOnce(Response) + Send>;

pub enum Job {
    Ask(Lease, Request, Done),
    /// Forgets a volume for ever.
    Drop(Vec<u64>),
}

/// What is known of the data without asking the thread.
#[derive(Clone, Debug, Default)]
pub struct Facts {
    /// Why it does not work.
    pub problem: Option<String>,
    pub free: u64,
    pub total: u64,
    /// When the last complete scrub ended, in Unix seconds.
    pub scrubbed: Option<u64>,
    /// Damaged pieces found since the start.
    pub damaged: u64,
}

pub struct Keeper {
    tx: Mutex<Sender<Job>>,
    facts: Arc<Mutex<Facts>>,
}

pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

impl Keeper {
    /// `scrub`: bytes per second, or 0 for none.
    pub fn start(dir: PathBuf, capacity: u64, scrub: Arc<AtomicU64>) -> Arc<Self> {
        let (tx, rx) = channel();
        let facts = Arc::new(Mutex::new(Facts { problem: Some(READING.into()), ..Facts::default() }));
        let known = facts.clone();
        std::thread::spawn(move || {
            let cfg = Config { capacity, ..Config::default() };
            // Creating the folder here would hide that its disk is not mounted.
            let engine = if dir.is_dir() { FileDisk::open(&dir).map_err(Into::into).and_then(|d| Engine::open(Box::new(d), cfg)).map_err(|e| e.to_string()) } else { Err(format!("the folder {} is not there: is its disk mounted?", dir.display())) };
            let set = |f: &dyn Fn(&mut Facts)| f(&mut known.lock().unwrap_or_else(PoisonError::into_inner));
            match engine {
                Err(e) => {
                    set(&|f| f.problem = Some(e.clone()));
                    for job in rx {
                        if let Job::Ask(_, _, done) = job {
                            done(Response::Failed(e.clone()));
                        }
                    }
                }
                Ok(e) => {
                    for c in &e.report().corruption {
                        eprintln!("DAMAGE DETECTED in {}: {c}", dir.display());
                    }
                    work(Replica::new(e), rx, &scrub, &set)
                }
            }
        });
        Arc::new(Self { tx: Mutex::new(tx), facts })
    }

    pub fn format(dir: &std::path::Path, mode: Format) -> Result<(), String> {
        crate::disk::make_folder(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        let disk = FileDisk::open(dir).map_err(|e| format!("cannot use {}: {e}", dir.display()))?;
        Engine::format(Box::new(disk), mode).map_err(|e| e.to_string())
    }

    pub fn send(&self, job: Job) {
        let _ = self.tx.lock().unwrap_or_else(PoisonError::into_inner).send(job);
    }

    pub fn facts(&self) -> Facts {
        self.facts.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

fn work(mut r: Replica, rx: Receiver<Job>, scrub: &AtomicU64, set: Tell) {
    let (mut told, mut next) = (None::<Instant>, Instant::now());
    loop {
        if told.is_none_or(|t| t.elapsed() > Duration::from_secs(1)) {
            told = Some(Instant::now());
            let (free, total) = r.engine.space();
            let problem = r.engine.failure().map(|e| format!("has a disk error: {e}"));
            set(&|f| (f.problem, f.total, f.free) = (problem.clone(), total, free));
        }
        let first = match rx.recv_timeout(Duration::from_millis(if r.engine.untidy() { 1 } else { 100 })) {
            Ok(job) => Some(job),
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => None,
        };
        let idle = first.is_none();
        let (mut reqs, mut done) = (Vec::new(), Vec::new());
        for job in first.into_iter().chain(std::iter::from_fn(|| rx.try_recv().ok())).take(TOGETHER) {
            match job {
                Job::Ask(lease, req, d) => {
                    reqs.push((lease, req));
                    done.push(d);
                }
                Job::Drop(vols) => {
                    for v in vols {
                        if let Err(e) = r.engine.drop_volume(v) {
                            eprintln!("Cannot delete a volume: {e}");
                        }
                    }
                }
            }
        }
        done.into_iter().zip(r.handle_many(&reqs)).for_each(|(d, resp)| d(resp));
        let rate = scrub.load(Ordering::Relaxed);
        if rate > 0 && Instant::now() >= next && r.engine.failure().is_none() {
            // A little even with work to do, or a busy node would never be checked.
            let slice = if idle { SLICE } else { SLICE / 4 };
            if let Ok(s) = r.engine.scrub(slice) {
                next = Instant::now() + Duration::from_secs_f64((s.read as f64 / rate as f64).clamp(0.01, 5.0));
                let (found, wrapped) = (s.damaged, s.wrapped);
                set(&|f| {
                    f.damaged += found;
                    if wrapped {
                        f.scrubbed = Some(now());
                    }
                });
            }
        }
        if idle {
            let _ = r.engine.maintain(0);
        }
    }
}
