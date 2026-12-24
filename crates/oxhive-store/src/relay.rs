//! For a QEMU that is not allowed to connect to anything: it is born with one end of a connection
//! that never breaks, and this small process has the other. If the store ends, it waits for the
//! next one and asks again for whatever had no answer.

use crate::export::{Finish, Outcome, Served};
use crate::{BLOCK, client, nbd};
use std::collections::BTreeMap;
use std::io::{self, Read};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// How long the first connection is tried.
const FIRST: Duration = Duration::from_secs(20);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Attends QEMU at `s` until it ends. `patience` is how long it can be without store before the
/// guest gets errors, which pause its machine.
pub fn run(disk: &Path, s: UnixStream, patience: Duration) -> io::Result<()> {
    let (r, end) = (io::BufReader::with_capacity(256 << 10, s.try_clone()?), s.try_clone()?);
    let open = |name: &str| Remote::new(disk, name, patience).map(|r| r as Arc<dyn Served>).map_err(|e| e.to_string());
    nbd::serve(r, s, open, move || _ = end.shutdown(Shutdown::Both))
}

struct Pending {
    kind: u8,
    at: u64,
    len: u32,
    data: Arc<Vec<u8>>,
    finish: Finish,
}

struct Remote {
    disk: PathBuf,
    name: String,
    blocks: u64,
    patience: Duration,
    /// Only whoever has it sends, so no request goes twice through a connection: the second one
    /// could undo what another wrote in between.
    to: Mutex<To>,
    pending: Mutex<BTreeMap<u64, Pending>>,
}

struct To {
    s: Option<UnixStream>,
    next: u64,
    /// Since when there is no store.
    alone: Instant,
}

fn dial(disk: &Path, name: &str) -> io::Result<(UnixStream, u64)> {
    let mut s = UnixStream::connect(disk)?;
    let len = client::greet(&mut s, name)?;
    Ok((s, len / BLOCK as u64))
}

impl Remote {
    fn new(disk: &Path, name: &str, patience: Duration) -> io::Result<Arc<Self>> {
        let start = Instant::now();
        let (s, blocks) = loop {
            match dial(disk, name) {
                Ok(s) => break s,
                Err(e) if start.elapsed() > FIRST => return Err(e),
                Err(_) => std::thread::sleep(Duration::from_millis(100)),
            }
        };
        let to = To { s: None, next: 0, alone: Instant::now() };
        let r = Arc::new(Self { disk: disk.into(), name: name.into(), blocks, patience, to: Mutex::new(to), pending: Default::default() });
        let me = r.clone();
        std::thread::spawn(move || me.follow(s));
        Ok(r)
    }

    /// Without connection it stays written down for the next one.
    fn submit(&self, kind: u8, block: u64, count: u64, data: Vec<u8>, finish: Finish) {
        let mut to = lock(&self.to);
        if to.s.is_none() && to.alone.elapsed() > self.patience {
            return finish(Outcome::Lost, vec![]);
        }
        let (id, at, len, data) = (to.next, block * BLOCK as u64, (count * BLOCK as u64) as u32, Arc::new(data));
        to.next += 1;
        lock(&self.pending).insert(id, Pending { kind, at, len, data: data.clone(), finish });
        if let Some(s) = &mut to.s
            && client::request(s, kind, id, at, len, &data).is_err()
        {
            to.cut();
        }
    }

    /// One connection after another.
    fn follow(self: Arc<Self>, first: UnixStream) {
        let mut next = Some(first);
        loop {
            if let Some(s) = next.take().or_else(|| dial(&self.disk, &self.name).ok().filter(|d| d.1 == self.blocks).map(|d| d.0))
                && let (Ok(from), Ok(ours)) = (s.try_clone(), s.try_clone())
            {
                // The answers are read while everything is asked again, or both ends could be waiting to write.
                let me = self.clone();
                let answers = std::thread::spawn(move || me.answers(from));
                self.ask_again(ours);
                let _ = answers.join();
                lock(&self.to).cut();
            }
            std::thread::sleep(Duration::from_millis(100));
            if lock(&self.to).alone.elapsed() > self.patience {
                let old = std::mem::take(&mut *lock(&self.pending));
                old.into_values().for_each(|p| (p.finish)(Outcome::Lost, vec![]));
            }
        }
    }

    fn ask_again(&self, mut s: UnixStream) {
        let mut to = lock(&self.to);
        let ids: Vec<u64> = lock(&self.pending).keys().copied().collect();
        for id in ids {
            let p = lock(&self.pending).get(&id).map(|p| (p.kind, p.at, p.len, p.data.clone()));
            let Some((kind, at, len, data)) = p else { continue };
            if client::request(&mut s, kind, id, at, len, &data).is_err() {
                let _ = s.shutdown(Shutdown::Both);
                return;
            }
        }
        to.s = Some(s);
    }

    fn answers(&self, s: UnixStream) -> io::Result<()> {
        let mut r = io::BufReader::with_capacity(256 << 10, &s);
        let done = loop {
            let mut head = [0; 16];
            if let Err(e) = r.read_exact(&mut head) {
                break Err(e);
            }
            let error = u32::from_be_bytes(head[4..8].try_into().expect("4 bytes"));
            let id = u64::from_be_bytes(head[8..].try_into().expect("8 bytes"));
            let Some((kind, len)) = lock(&self.pending).get(&id).map(|p| (p.kind, p.len)) else { break Err(io::Error::other("lost in the conversation")) };
            let mut data = vec![0; if error == 0 && kind == 0 { len as usize } else { 0 }];
            if let Err(e) = r.read_exact(&mut data) {
                break Err(e);
            }
            let Some(p) = lock(&self.pending).remove(&id) else { continue };
            (p.finish)(match error {
                0 => Outcome::Done,
                28 => Outcome::NoSpace,
                _ => Outcome::Lost,
            }, data);
        };
        // Whoever is sending finds out too.
        let _ = s.shutdown(Shutdown::Both);
        done
    }
}

impl To {
    fn cut(&mut self) {
        if let Some(s) = self.s.take() {
            let _ = s.shutdown(Shutdown::Both);
            self.alone = Instant::now();
        }
    }
}

impl Served for Remote {
    fn blocks(&self) -> u64 {
        self.blocks
    }

    fn read(&self, block: u64, count: usize, finish: Finish) {
        self.submit(0, block, count as u64, vec![], finish);
    }

    fn write(&self, block: u64, data: &[u8], finish: Finish) {
        self.submit(1, block, (data.len() / BLOCK) as u64, data.to_vec(), finish);
    }

    fn zero(&self, block: u64, count: u64, finish: Finish) {
        self.submit(6, block, count, vec![], finish);
    }
}
