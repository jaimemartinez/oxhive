//! The disks of a machine of ESXi or vCenter, read by pieces while the machine already runs here. Only `feed.rs` uses it, in its
//! own process, so it goes on while the server restarts.
//!
//! They are read from the files of the datastore over HTTPS (`/folder`), with `Range`. `ExportVm` gives each disk from its beginning
//! to its end, so it is of no use for that; it is asked for all the same if the account may, because while it is lent nobody can start
//! the machine there.
//!
//! What comes from there is only good while that machine has not run. That is looked at all the time, and once more after the
//! last piece: with any doubt nothing more is read, and no disk is called whole.

use super::door::{Door, Line, Trust};
use super::vsphere::{self, Session};
use anyhow::{Context, Result, anyhow, bail, ensure};
use axum::http::{HeaderMap, StatusCode, header};
use oxhive_backup::serve::Disk;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use tokio::runtime::Handle;

/// What is asked for at least. A system that starts reads near what it has just read.
const BLOCK: u64 = 256 << 10;
/// What is asked for when it is read in order, if it takes a second at most.
const AHEAD: u64 = 4 << 20;
/// Pieces of `BLOCK` that are kept: 48 MiB.
const KEPT: usize = 192;
/// Without a single byte for so long, that connection is no use. Less than what a request may wait in `serve.rs`.
const SILENT: Duration = Duration::from_secs(9);
/// When it says that it has too many requests.
const REST: Duration = Duration::from_secs(10);
/// How often it is seen whether it is still off. It also keeps the session, which ends after half an hour without use.
const LOOK: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 20 });
/// Between one attempt to have it lent and the next.
const LEND: Duration = Duration::from_secs(300);
/// Those at once for what its system waits for. There is one more for what is brought for later.
const LINES: usize = 2;
/// From so much in one request, it is QEMU copying (512 KiB) and not a system that waits: those read 128 KiB at most when they read ahead.
const FOR_LATER: usize = 256 << 10;
/// What is brought for later lets pass what its system waits for, until it has asked for nothing in so long.
const QUIET: Duration = Duration::from_millis(150);
/// And no longer than this each time, so that the disks end coming.
const YIELD: Duration = Duration::from_millis(1500);
/// What is asked for ahead for a system that reads in order. It waits for all of it.
const NEAR: u64 = 1 << 20;

/// What is known of a disk when it begins to come: its file is no longer the same if any of it changes.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Stamp {
    pub modified: Option<String>,
    pub tag: Option<String>,
}

impl Stamp {
    pub fn of(h: &HeaderMap) -> Self {
        let text = |n| h.get(n).and_then(|v| v.to_str().ok()).filter(|t| t.len() < 200).map(str::to_string);
        Self { modified: text(header::LAST_MODIFIED), tag: text(header::ETAG) }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct FarDisk {
    /// Of its file with the data, as it is asked for. Without the name of the server.
    pub target: String,
    /// Exact. The disk here goes on up to whole GiB, with zeros.
    pub size: u64,
    pub stamp: Stamp,
}

/// Where the disks of a machine come from, for as long as they do. It is written down, so it has no password and no session.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct There {
    pub host: String,
    pub port: u16,
    /// Of the certificate that a person accepted, if no authority signs it.
    #[serde(default)]
    pub fingerprint: Option<String>,
    pub account: String,
    /// `VMware ESXi 8.0.3`
    pub platform: String,
    /// What it is called there, and its name for people.
    pub key: String,
    pub title: String,
    /// The one that the platform gave the machine.
    pub uuid: String,
    pub disks: Vec<FarDisk>,
    /// By the clock there, just before the first piece.
    pub since: String,
    /// Changes with its definition. It is only asked about if it does not say what has happened to it.
    #[serde(default)]
    pub change: Option<String>,
    /// Why what had come is no use. For ever.
    #[serde(default)]
    pub broken: Option<String>,
    /// It lends the machine, and its files can be read all the same.
    #[serde(default)]
    pub lend: bool,
    /// The tests have it in this computer.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub here: bool,
}

impl There {
    pub fn trust(&self) -> Trust {
        self.fingerprint.clone().map_or(Trust::Authorities, Trust::Only)
    }

    pub async fn door(&self) -> Result<Door> {
        Door::new(&self.host, self.port, self.trust(), self.here).await
    }
}

/// `bytes 0-511/4096`
fn range(h: &HeaderMap) -> Option<(u64, u64, u64)> {
    let (part, total) = h.get(header::CONTENT_RANGE)?.to_str().ok()?.strip_prefix("bytes ")?.split_once('/')?;
    let (first, last) = part.split_once('-')?;
    Some((first.parse().ok()?, last.parse().ok()?, total.parse().ok()?))
}

/// Why a piece did not come.
#[derive(Debug)]
pub(crate) enum No {
    /// The session ended: somebody has to sign in again.
    Session,
    /// The account may not.
    Permission,
    Busy,
    /// It is not the disk that it was.
    Other(String),
    Failed(anyhow::Error),
}

impl From<anyhow::Error> for No {
    fn from(e: anyhow::Error) -> Self {
        No::Failed(e)
    }
}

/// One piece of a disk, checked: exactly what was asked for, of a file of that size.
pub(crate) async fn piece(line: &mut Line, cookie: &str, target: &str, size: u64, at: u64, len: u64) -> std::result::Result<(Vec<u8>, Stamp), No> {
    let headers = [(header::COOKIE, cookie.to_string()), (header::RANGE, format!("bytes={at}-{}", at + len - 1))];
    let (status, headers, body) = line.get(target, &headers, len as usize, SILENT).await?;
    match status {
        StatusCode::PARTIAL_CONTENT => {}
        StatusCode::UNAUTHORIZED => return Err(No::Session),
        StatusCode::FORBIDDEN => return Err(No::Permission),
        StatusCode::SERVICE_UNAVAILABLE | StatusCode::TOO_MANY_REQUESTS => return Err(No::Busy),
        StatusCode::NOT_FOUND => return Err(No::Other("the file of one of its disks is no longer there".into())),
        StatusCode::RANGE_NOT_SATISFIABLE => return Err(No::Other("one of its disks is smaller than it was".into())),
        StatusCode::OK => return Err(anyhow!("it gives its disks only whole, and not by pieces").into()),
        s => return Err(anyhow!("it answers with error {} when asked for a disk", s.as_u16()).into()),
    }
    let (first, last, total) = range(&headers).context("it does not say which piece of the disk it gives")?;
    if total != size {
        return Err(No::Other(format!("one of its disks has {total} bytes there, and it had {size}")));
    }
    if (first, last) != (at, at + len - 1) || body.len() as u64 != len {
        return Err(anyhow!("it gives another piece of the disk than the one that was asked for").into());
    }
    Ok((body, Stamp::of(&headers)))
}

#[derive(Default)]
struct Kept {
    blocks: HashMap<(usize, u64), Arc<Vec<u8>>>,
    order: VecDeque<(usize, u64)>,
    /// Somebody asked for them already.
    coming: HashSet<(usize, u64)>,
    /// Where each one that reads in order goes on.
    next: HashMap<usize, VecDeque<u64>>,
}

impl Kept {
    fn put(&mut self, key: (usize, u64), data: Vec<u8>) {
        if self.blocks.insert(key, Arc::new(data)).is_none() {
            self.order.push_back(key);
        }
        while self.order.len() > KEPT {
            if let Some(old) = self.order.pop_front() {
                self.blocks.remove(&old);
            }
        }
    }
}

/// How it is, for the server.
#[derive(Clone, Default, PartialEq)]
pub(crate) struct Health {
    pub broken: Option<String>,
    pub needs_session: bool,
}

pub(crate) struct Far {
    there: There,
    cookie: String,
    door: Door,
    runtime: Handle,
    kept: Mutex<Kept>,
    changed: Condvar,
    lines: [tokio::sync::Mutex<Option<Line>>; LINES + 1],
    /// What its system waits for now, and when the last of it came.
    waited: Mutex<(usize, Option<Instant>)>,
    /// Bytes in a second, of the last pieces.
    pace: Mutex<f64>,
    /// Until when it is left alone.
    rest: Mutex<Option<Instant>>,
    broken: Mutex<Option<String>>,
    lost: AtomicBool,
    session: tokio::sync::Mutex<Option<Session>>,
    lease: tokio::sync::Mutex<Lease>,
}

#[derive(Default)]
struct Lease {
    key: Option<String>,
    tried: Option<Instant>,
}

impl Far {
    pub async fn new(there: There, cookie: String) -> Result<Arc<Self>> {
        let door = there.door().await?;
        let broken = Mutex::new(there.broken.clone());
        // Without a session it says so, and the machine waits.
        let lost = AtomicBool::new(cookie.is_empty());
        Ok(Arc::new(Self {
            there, cookie, door, runtime: Handle::current(), broken, kept: Default::default(), changed: Condvar::new(), lost, lines: Default::default(), waited: Default::default(), pace: Mutex::new(BLOCK as f64), rest: Default::default(), session: Default::default(), lease: Default::default(),
        }))
    }

    pub fn health(&self) -> Health {
        Health { broken: self.broken.lock().unwrap().clone(), needs_session: self.lost.load(Ordering::Relaxed) }
    }

    fn spoil(&self, why: String) {
        self.broken.lock().unwrap().get_or_insert(why);
    }

    fn may_go_on(&self) -> Result<()> {
        if let Some(why) = &*self.broken.lock().unwrap() {
            bail!("{why}");
        }
        ensure!(!self.lost.load(Ordering::Relaxed), "the session with {} has ended", self.there.host);
        ensure!(self.rest.lock().unwrap().is_none_or(|u| Instant::now() > u), "{} has too many requests now", self.there.host);
        Ok(())
    }

    /// Whether its system waits for something, or has just done.
    fn busy(&self) -> bool {
        let (now, last) = *self.waited.lock().unwrap();
        now > 0 || last.is_some_and(|l| l.elapsed() < QUIET)
    }

    /// Before saying that something is coming, or its system could be waiting for what waits for it.
    fn let_pass(&self) {
        let since = Instant::now();
        while self.busy() && since.elapsed() < YIELD {
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Through one of the lines. What is only for later has one of its own.
    async fn ask(&self, disk: usize, at: u64, len: u64, later: bool) -> Result<Vec<u8>> {
        let mut slot = if later {
            self.lines[LINES].lock().await
        } else {
            match self.lines[0].try_lock() {
                Ok(l) => l,
                Err(_) => tokio::select! { l = self.lines[0].lock() => l, l = self.lines[1].lock() => l },
            }
        };
        self.may_go_on()?;
        let d = &self.there.disks[disk];
        let began = Instant::now();
        // It may have closed it while nobody asked for anything. A new one says whether it is there.
        for again in [true, false] {
            let old = slot.take();
            let fresh = old.is_none();
            let mut line = match old {
                Some(l) => l,
                None => tokio::time::timeout(SILENT, self.door.line()).await.map_err(|_| anyhow!("{} does not answer", self.there.host))??,
            };
            let why = match piece(&mut line, &self.cookie, &d.target, d.size, at, len).await {
                Ok((data, stamp)) => {
                    if stamp != d.stamp {
                        self.spoil(format!("the disks of {} have changed in {}", self.there.title, self.there.host));
                        bail!("its disks have changed there");
                    }
                    *slot = Some(line);
                    if len >= BLOCK {
                        let mut pace = self.pace.lock().unwrap();
                        *pace = *pace * 0.7 + len as f64 / began.elapsed().as_secs_f64().max(0.001) * 0.3;
                    }
                    return Ok(data);
                }
                Err(why) => why,
            };
            match why {
                No::Failed(_) if again && !fresh => continue,
                No::Failed(e) => return Err(e),
                No::Session => {
                    self.lost.store(true, Ordering::Relaxed);
                    bail!("the session with {} has ended", self.there.host);
                }
                No::Permission => bail!("{} no longer lets that account read the files of its disks", self.there.host),
                No::Busy => {
                    *self.rest.lock().unwrap() = Some(Instant::now() + REST);
                    bail!("{} has too many requests now", self.there.host);
                }
                No::Other(why) => {
                    self.spoil(format!("{why}, in {}", self.there.host));
                    bail!("{why}");
                }
            }
        }
        bail!("{} cut the connection", self.there.host)
    }

    fn size(&self, disk: usize) -> u64 {
        self.there.disks[disk].size
    }

    /// A block that is kept, or the first of those that this one has to ask for, with how many.
    fn block(&self, disk: usize, n: u64, later: bool) -> Result<Arc<Vec<u8>>> {
        if later && !self.kept.lock().unwrap().blocks.contains_key(&(disk, n)) {
            self.let_pass();
        }
        let (from, count) = {
            let mut k = self.kept.lock().unwrap();
            loop {
                if let Some(b) = k.blocks.get(&(disk, n)) {
                    return Ok(b.clone());
                }
                if !k.coming.contains(&(disk, n)) {
                    break;
                }
                let (now, late) = self.changed.wait_timeout(k, SILENT * 2).unwrap();
                k = now;
                ensure!(!late.timed_out(), "{} does not answer", self.there.host);
            }
            let next = k.next.entry(disk).or_default();
            let place = next.iter().position(|p| *p == n);
            let in_order = place.is_some();
            if let Some(i) = place {
                next.remove(i);
            }
            let ahead = (*self.pace.lock().unwrap() as u64).clamp(BLOCK, if later { AHEAD } else { NEAR });
            let most = if in_order { ahead / BLOCK } else { 1 };
            let end = self.size(disk).div_ceil(BLOCK);
            let count = (n..end.min(n + most)).take_while(|b| !k.blocks.contains_key(&(disk, *b)) && !k.coming.contains(&(disk, *b))).count() as u64;
            let next = k.next.entry(disk).or_default();
            next.push_back(n + count);
            if next.len() > 8 {
                next.pop_front();
            }
            k.coming.extend((n..n + count).map(|b| (disk, b)));
            (n, count)
        };
        let (at, end) = (from * BLOCK, ((from + count) * BLOCK).min(self.size(disk)));
        let got = self.runtime.block_on(self.ask(disk, at, end - at, later));
        let mut k = self.kept.lock().unwrap();
        for b in from..from + count {
            k.coming.remove(&(disk, b));
        }
        let done = got.map(|data| {
            for (i, piece) in data.chunks(BLOCK as usize).enumerate().rev() {
                k.put((disk, from + i as u64), piece.to_vec());
            }
            k.blocks[&(disk, n)].clone()
        });
        drop(k);
        self.changed.notify_all();
        done
    }

    fn read(&self, disk: usize, at: u64, buf: &mut [u8]) -> Result<()> {
        self.may_go_on()?;
        let later = buf.len() >= FOR_LATER;
        let _waits = (!later).then(|| Waits::new(self));
        let (size, mut at, mut left) = (self.size(disk), at, buf);
        while !left.is_empty() {
            if at >= size {
                // After its end it is ours, up to the next GiB.
                left.fill(0);
                break;
            }
            let block = self.block(disk, at / BLOCK, later)?;
            let from = (at % BLOCK) as usize;
            let n = (block.len() - from).min(left.len());
            let (now, rest) = left.split_at_mut(n);
            now.copy_from_slice(&block[from..from + n]);
            (left, at) = (rest, at + n as u64);
        }
        Ok(())
    }

    // ---- Whether it is still as it was ----

    /// It is well only if it is known that nothing has changed. An error may only say that it cannot be known now.
    pub async fn look(&self, thorough: bool) -> Result<()> {
        self.may_go_on()?;
        let mut session = self.session.lock().await;
        let done = async {
            if session.is_none() {
                *session = Some(Session::resume(&self.door, &self.cookie, self.there.here).await?);
            }
            let s = session.as_ref().context("no session")?;
            self.look_with(s).await?;
            self.keep_lent(s).await;
            anyhow::Ok(())
        };
        let done = done.await;
        if let Err(e) = &done
            && e.is::<vsphere::Ended>()
        {
            self.lost.store(true, Ordering::Relaxed);
        }
        done?;
        if thorough {
            for i in 0..self.there.disks.len() {
                // Its size and its date.
                self.ask(i, 0, 512, false).await?;
            }
        }
        self.may_go_on()
    }

    async fn look_with(&self, s: &Session) -> Result<()> {
        let t = &self.there;
        let now = s.state(&self.door, &t.key).await?;
        if now.uuid != t.uuid {
            self.spoil(format!("{} is no longer in {}, or it is another machine", t.title, t.host));
        }
        if now.power != "poweredOff" {
            self.spoil(format!("{} was turned on in {}", t.title, t.host));
        }
        // It may have been on and off again since the last look.
        match s.ran_since(&self.door, &t.key, &t.since).await {
            Ok(Some(when)) => self.spoil(format!("{} was turned on in {} ({when})", t.title, t.host)),
            Ok(None) => {}
            // Without that, any change of its definition counts, because turning it on is one.
            Err(e) if e.is::<vsphere::Refused>() && t.change.is_some() && now.change.is_some() => {
                if now.change != t.change {
                    self.spoil(format!("{} was changed in {}, which does not say whether it was turned on ({e:#})", t.title, t.host));
                }
            }
            Err(e) => return Err(e),
        }
        Ok(())
    }

    /// While it is lent, it refuses to start it.
    async fn keep_lent(&self, s: &Session) {
        let mut l = self.lease.lock().await;
        if let Some(key) = l.key.clone() {
            // Without an answer it may still be lent, and then it has to be given back.
            if s.beat(&self.door, &key).await.is_err_and(|e| e.is::<vsphere::Refused>()) {
                l.key = None;
            }
            return;
        }
        if !self.there.lend || l.tried.is_some_and(|t| t.elapsed() < LEND) {
            return;
        }
        l.tried = Some(Instant::now());
        l.key = s.lend(&self.door, &self.there.key).await.ok();
    }

    pub async fn follow(self: Arc<Self>) {
        let mut said = String::new();
        loop {
            let now = self.look(false).await.err().map(|e| format!("{e:#}")).unwrap_or_default();
            if now != said {
                eprintln!("{}", if now.is_empty() { "It answers again" } else { &now });
                said = now;
            }
            tokio::time::sleep(LOOK).await;
        }
    }

    /// Gives back what was lent, so that it can be turned on there again at once.
    pub async fn leave(&self) {
        let work = async {
            if let (Some(s), Some(key)) = (&*self.session.lock().await, self.lease.lock().await.key.take()) {
                s.give_back(&self.door, &key).await;
            }
        };
        let _ = tokio::time::timeout(Duration::from_secs(4), work).await;
    }
}

/// While it exists, its system waits for something.
struct Waits<'a>(&'a Far);

impl<'a> Waits<'a> {
    fn new(far: &'a Far) -> Self {
        far.waited.lock().unwrap().0 += 1;
        Self(far)
    }
}

impl Drop for Waits<'_> {
    fn drop(&mut self) {
        let mut w = self.0.waited.lock().unwrap();
        *w = (w.0 - 1, Some(Instant::now()));
    }
}

/// One of its disks, with the size that it has here.
pub(crate) struct Side {
    pub far: Arc<Far>,
    pub disk: usize,
    pub size: u64,
}

impl Disk for Side {
    fn size(&self) -> u64 {
        self.size
    }

    fn read(&self, at: u64, buf: &mut [u8]) -> Result<()> {
        self.far.read(self.disk, at, buf)
    }

    fn answers(&self) -> bool {
        self.far.runtime.block_on(self.far.ask(self.disk, 0, 512, false)).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_piece_says_which_one_it_is() {
        let h = |text: &str| { let mut h = HeaderMap::new(); h.insert(header::CONTENT_RANGE, text.parse().unwrap()); range(&h) };
        assert_eq!(h("bytes 0-511/4096"), Some((0, 511, 4096)));
        for bad in ["bytes */4096", "bytes 0-511/*", "0-511/4096", "bytes 0-511", "bytes -1-5/6", "bytes a-b/c"] {
            assert_eq!(h(bad), None, "{bad}");
        }
    }

    #[test]
    fn what_is_kept_has_a_limit() {
        let mut k = Kept::default();
        for n in 0..KEPT as u64 + 10 {
            k.put((0, n), vec![n as u8]);
            k.put((0, n), vec![n as u8]);
        }
        assert_eq!((k.blocks.len(), k.order.len(), k.blocks.contains_key(&(0, 9)), k.blocks.contains_key(&(0, 10))), (KEPT, KEPT, false, true));
    }
}
