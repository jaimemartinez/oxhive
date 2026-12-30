//! A repository in S3-compatible storage. The same files as in a folder, always encrypted here
//! before they leave.
//!
//! There are no locks there, so whoever uses it leaves a small object that says so and writes it
//! again every few minutes; one that is old by the clock of the storage counts for nothing.
//! Everybody first writes theirs and then looks for those of others: of two at once, at least one
//! sees the other. Whoever cannot renew it stops well before anybody else takes it for dead.

use crate::key::{hex, random};
use crate::place::{CHUNKS, CLEANED, Held, Lock, Place};
use crate::s3::{Also, Bucket, Object, PATIENCE, S3, http_date};
use crate::repo::{MARK, SPARE};
use crate::term::{TERMS, spans};
use anyhow::{Context, Result, bail, ensure};
use std::collections::{HashMap, HashSet};
use std::io::{self, ErrorKind};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

/// Whole chunks at the same time, in each direction.
pub(crate) const HANDS: usize = 8;
/// And small ones: with few, the time that each answer takes would be the limit.
pub(crate) const LANES: usize = 64;
/// On their way at once. More would not go faster, and on a slow line none would arrive in time.
/// It is also the most that has to go again after a cut.
pub(crate) const FLYING: usize = HANDS << 20;
/// One this old is of somebody who died.
const DEAD: u64 = 30 * 60;
/// Without having renewed it for this long, nothing is written. The rest until `DEAD` is for the
/// request under way and for the delay in noticing.
const SURE: Duration = Duration::from_secs(20 * 60);
const RENEW: Duration = Duration::from_secs(5 * 60);
const WAIT: Duration = Duration::from_secs(if cfg!(test) { 6 } else { 120 });
const _: () = assert!(SURE.as_secs() + PATIENCE.as_secs() < DEAD);

/// Chunks on their way, of one that writes.
#[derive(Default)]
struct Sending {
    going: usize,
    /// Those that did not arrive the first time.
    again: usize,
    /// With its kind: whoever copies tries again soon if it was only the line.
    failed: Option<io::Error>,
}

#[derive(Default)]
struct Sky {
    chunks: usize,
    bytes: usize,
    of: HashMap<u64, Sending>,
}

/// What a lock far away needs: small objects, and the clock of whoever keeps them.
pub(crate) trait Post: Send + Sync {
    fn put(&self, name: &str, data: &[u8]) -> io::Result<()>;
    fn delete(&self, name: &str) -> io::Result<()>;
    fn list(&self, prefix: &str) -> io::Result<(Vec<Object>, u64)>;
    /// A folder. A lock is over there when whoever had it goes on, also if the program ends then.
    fn near(&self) -> bool {
        false
    }
}

impl Post for S3 {
    fn put(&self, name: &str, data: &[u8]) -> io::Result<()> {
        S3::put(self, name, data).map(|_| ())
    }

    fn delete(&self, name: &str) -> io::Result<()> {
        S3::delete(self, name)
    }

    fn list(&self, prefix: &str) -> io::Result<(Vec<Object>, u64)> {
        S3::list(self, prefix)
    }
}

#[derive(Clone, Copy)]
struct Piece {
    size: u32,
    /// When it was written.
    at: u64,
    /// Nobody asked for it to be locked.
    loose: bool,
}

/// All the chunks, as they were listed and with those stored since. It serves while nobody has
/// cleaned: only then may one go.
struct Seen {
    cleaned: Vec<u8>,
    at: Instant,
    chunks: HashMap<[u8; 32], Piece>,
}

/// And for no longer than this, for those that go in some other way.
const TRUSTED: Duration = Duration::from_secs(24 * 3600);

fn chunk(name: &str) -> Option<[u8; 32]> {
    blake3::Hash::from_hex(name.rsplit('/').next()?.as_bytes()).ok().map(|h| *h.as_bytes())
}

type Shared = Arc<(Mutex<Sky>, Condvar)>;
type Job = (u64, String, Vec<u8>, Also);
/// Days, and bytes that still fit.
type Ours = Option<(u32, Option<u64>)>;

pub(crate) struct Far {
    /// What tells it apart from others.
    at: PathBuf,
    s3: Arc<S3>,
    sending: Shared,
    queue: Mutex<Option<Sender<Job>>>,
    seen: Arc<Mutex<Option<Seen>>>,
    /// Those that are damaged there: only they are replaced.
    bad: Arc<Mutex<HashSet<[u8; 32]>>>,
    /// Days that a storage is asked to lock what is added.
    days: Option<u32>,
    /// What a server of ours says, and when it said it.
    ours: Mutex<Option<(Instant, Ours)>>,
    /// Batches whose chunks need not be locked.
    loose: Mutex<HashSet<u64>>,
    /// Until when each backup that was read is locked.
    until: Mutex<HashMap<String, u64>>,
}

/// A server of ours is asked again after this long.
const SAID: Duration = Duration::from_secs(600);

/// One that is there already arrived whole, from us or from another server.
fn send(s3: &S3, seen: &Mutex<Option<Seen>>, bad: &Mutex<HashSet<[u8; 32]>>, name: &str, data: &[u8], also: Also, again: &mut u32) -> io::Result<()> {
    let id = chunk(name);
    let replace = id.is_none_or(|id| bad.lock().unwrap().contains(&id));
    let at = if replace { s3.replace(name, data, also, again)? } else { s3.add(name, data, also, again)? };
    if let (Some(id), Some(s)) = (id, &mut *seen.lock().unwrap()) {
        s.chunks.insert(id, Piece { size: data.len() as u32, at, loose: also.loose });
    }
    Ok(())
}

#[allow(clippy::type_complexity)]
fn hand((s3, seen, bad): (&S3, &Mutex<Option<Seen>>, &Mutex<HashSet<[u8; 32]>>), sending: &Shared, jobs: &Mutex<Receiver<Job>>) {
    loop {
        let Ok((batch, name, data, also)) = jobs.lock().unwrap().recv() else { return };
        let mut again = 0;
        let done = send(s3, seen, bad, &name, &data, also, &mut again);
        if done.is_err() {
            // It may have arrived although its answer did not: the next copy looks at what there is.
            *seen.lock().unwrap() = None;
        }
        let mut all = sending.0.lock().unwrap();
        (all.chunks, all.bytes) = (all.chunks - 1, all.bytes - data.len());
        if let Some(s) = all.of.get_mut(&batch) {
            s.going -= 1;
            s.again += usize::from(again > 0);
            if let Err(e) = done {
                s.failed.get_or_insert(io::Error::new(e.kind(), format!("{name} could not be stored: {e}")));
            }
        }
        sending.1.notify_all();
    }
}

/// Both sides of a lock see each other if one is of a kind that the other cannot live with.
fn others(what: Lock) -> &'static [&'static str] {
    match what {
        Lock::Use => &["clean"],
        Lock::Clean => &["clean", "use"],
        Lock::Guards => &["guards"],
        Lock::Keys => &["keys"],
    }
}

fn try_post(at: &Arc<dyn Post>, what: Lock) -> Result<Option<Lease>> {
    let kind = match what { Lock::Use => "use", Lock::Clean => "clean", Lock::Guards => "guards", Lock::Keys => "keys" };
    let name = format!("locks/{kind}-{}", hex(&random::<8>()?));
    let start = (Instant::now(), SystemTime::now());
    match at.put(&name, b"1") {
        Err(e) if e.kind() == ErrorKind::PermissionDenied && what == Lock::Use => return Ok(Some(Lease::only_to_read())),
        done => done?,
    }
    let lease = Lease::start(at.clone(), name.clone(), start);
    let (all, now) = at.list("locks/")?;
    let alive = |o: &Object| o.name != name && o.size > 0 && o.modified + DEAD > now && others(what).iter().any(|k| o.name.strip_prefix("locks/").is_some_and(|n| n.starts_with(k)));
    Ok((!all.iter().any(alive)).then_some(lease))
}

/// Waits for whoever is there, except to clean.
pub(crate) fn lock(at: &Arc<dyn Post>, what: Lock) -> Result<Option<Box<dyn Held>>> {
    let start = Instant::now();
    loop {
        if let Some(l) = try_post(at, what)? {
            return Ok(Some(Box::new(l)));
        }
        if what == Lock::Clean {
            return Ok(None);
        }
        ensure!(start.elapsed() < WAIT, "another server is {} the repository, or was until less than half an hour ago", if what == Lock::Use { "cleaning" } else { "changing" });
        let some = random::<1>()?[0];
        std::thread::sleep(Duration::from_millis(500 + u64::from(some) * 8));
    }
}

/// Those of whoever died long ago.
pub(crate) fn sweep(at: &dyn Post) -> Result<()> {
    let (locks, now) = at.list("locks/")?;
    for o in locks.iter().filter(|o| o.modified + DEAD * 2 < now) {
        at.delete(&o.name)?;
    }
    Ok(())
}

impl Far {
    pub fn new(bucket: Bucket) -> Result<Self> {
        let at = [&bucket.url, &bucket.bucket, &bucket.folder].iter().collect();
        let days = bucket.lock_days;
        Ok(Self { at, days, ours: Default::default(), loose: Default::default(), until: Default::default(), s3: Arc::new(S3::new(bucket)?), sending: Default::default(), queue: Default::default(), seen: Default::default(), bad: Default::default() })
    }

    fn ours(&self) -> io::Result<Ours> {
        // One that is asked for a lock is of another kind.
        if self.days.is_some() {
            return Ok(None);
        }
        let mut said = self.ours.lock().unwrap();
        if let Some((_, o)) = said.as_ref().filter(|(at, _)| at.elapsed() < SAID) {
            return Ok(*o);
        }
        let o = self.s3.ours()?;
        *said = Some((Instant::now(), o));
        Ok(o)
    }

    /// Until when a storage is asked to lock it. A server of ours decides by itself.
    fn also(&self, name: &str) -> Also {
        let span = self.days.filter(|d| *d > 0).map(spans).and_then(|(backup, piece)| match name {
            _ if name.starts_with("backups/") => Some(backup),
            _ if name.starts_with(CHUNKS) || [MARK, SPARE].contains(&name) => Some(piece),
            _ => None,
        });
        Also::until(span.map(|s| self.s3.now() + s))
    }

    /// Chunks that somebody found damaged, and nobody has written again since.
    fn damaged(&self, chunks: &HashMap<[u8; 32], Piece>) -> io::Result<HashSet<[u8; 32]>> {
        let (all, _) = self.s3.list("damaged/")?;
        Ok(all.iter().filter_map(|o| Some((chunk(&o.name)?, o.modified))).filter(|(id, at)| chunks.get(id).is_some_and(|c| c.at <= *at)).map(|c| c.0).collect())
    }

    /// Changes each time that somebody deletes chunks, from here or from the other side.
    fn cleaned(&self) -> io::Result<Vec<u8>> {
        match self.s3.get(CLEANED) {
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(vec![]),
            done => done,
        }
    }

    fn list_chunks(&self) -> Result<Vec<(String, u64)>> {
        let cleaned = self.cleaned()?;
        let known = self.seen.lock().unwrap().as_ref().is_some_and(|s| s.cleaned == cleaned && s.at.elapsed() < TRUSTED);
        if !known {
            // A thousand each time: many at once, or it would take minutes.
            let shards = Mutex::new(0..256u32);
            let at = Instant::now();
            let parts = std::thread::scope(|s| {
                let work = || {
                    let mut mine = vec![];
                    loop {
                        let Some(n) = shards.lock().unwrap().next() else { return Ok(mine) };
                        mine.extend(self.s3.list(&format!("{CHUNKS}/{n:02x}/"))?.0.iter().filter_map(|o| Some((chunk(&o.name)?, Piece { size: o.size as u32, at: o.modified, loose: o.loose }))));
                    }
                };
                let jobs: Vec<_> = (0..HANDS * 2).map(|_| s.spawn(work)).collect();
                jobs.into_iter().map(|j| j.join().expect("only does I/O")).collect::<io::Result<Vec<_>>>()
            })?;
            *self.seen.lock().unwrap() = Some(Seen { cleaned, at, chunks: parts.into_iter().flatten().collect() });
        }
        let seen = self.seen.lock().unwrap();
        let chunks = &seen.as_ref().context("nothing was listed")?.chunks;
        let bad = self.damaged(chunks)?;
        let all = chunks.iter().filter(|(id, _)| !bad.contains(*id)).map(|(id, p)| (hex(id), u64::from(p.size))).collect();
        *self.bad.lock().unwrap() = bad;
        Ok(all)
    }
}

impl Place for Far {
    fn read(&self, name: &str) -> io::Result<Vec<u8>> {
        let a = self.s3.fetch(name)?;
        if name.starts_with("backups/") {
            self.until.lock().unwrap().insert(name.into(), a.until.unwrap_or(0));
        }
        Ok(a.body)
    }

    fn exists(&self, name: &str) -> io::Result<bool> {
        self.s3.has(name)
    }

    fn write(&self, name: &str, data: &[u8]) -> Result<()> {
        self.until.lock().unwrap().remove(name);
        Ok(self.s3.replace(name, data, self.also(name), &mut 0).map(|_| ())?)
    }

    fn write_new(&self, name: &str, data: &[u8]) -> Result<bool> {
        Ok(self.s3.put_new(name, data, self.also(name))?)
    }

    fn store(&self, batch: u64, name: &str, data: Vec<u8>) -> Result<()> {
        let tx = self.queue.lock().unwrap().get_or_insert_with(|| {
            let (tx, rx) = channel();
            let rx = Arc::new(Mutex::new(rx));
            for _ in 0..LANES {
                let (s3, seen, bad, sending, rx) = (self.s3.clone(), self.seen.clone(), self.bad.clone(), self.sending.clone(), rx.clone());
                std::thread::spawn(move || hand((&s3, &seen, &bad), &sending, &rx));
            }
            tx
        }).clone();
        {
            let mut all = self.sending.0.lock().unwrap();
            loop {
                // With one lost there will be no backup, so it is not worth sending the rest.
                if all.of.get(&batch).is_some_and(|s| s.failed.is_some()) {
                    drop(all);
                    // The others may still arrive: whoever tries again has to see them there.
                    return self.settle(batch, &[]).map(drop);
                }
                if all.chunks == 0 || all.chunks < LANES && all.bytes + data.len() <= FLYING {
                    break;
                }
                all = self.sending.1.wait(all).unwrap();
            }
            (all.chunks, all.bytes) = (all.chunks + 1, all.bytes + data.len());
            all.of.entry(batch).or_default().going += 1;
        }
        let loose = self.loose.lock().unwrap().contains(&batch);
        let also = if loose { Also { loose: self.counts(), ..Default::default() } } else { self.also(name) };
        tx.send((batch, name.into(), data, also)).context("nobody is sending")
    }

    fn settle(&self, batch: u64, _: &[String]) -> Result<usize> {
        let mut all = self.sending.0.lock().unwrap();
        while all.of.get(&batch).is_some_and(|s| s.going > 0) {
            all = self.sending.1.wait(all).unwrap();
        }
        let done = all.of.remove(&batch).unwrap_or_default();
        done.failed.map_or(Ok(done.again), |e| Err(e.into()))
    }

    fn list(&self, folder: &str) -> Result<Vec<(String, u64)>> {
        if folder == CHUNKS {
            return self.list_chunks();
        }
        let at = format!("{folder}/");
        Ok(self.s3.list(&at)?.0.into_iter().filter_map(|o| Some((o.name.strip_prefix(&at)?.to_string(), o.size))).collect())
    }

    fn remove(&self, name: &str) -> io::Result<()> {
        self.s3.delete(name)?;
        if let (Some(id), Some(s)) = (chunk(name), &mut *self.seen.lock().unwrap()) {
            s.chunks.remove(&id);
        }
        Ok(())
    }

    /// It may not be possible to delete it, so it is only written down.
    fn set_aside(&self, _: &str, id: &str) {
        let _ = self.s3.put(&format!("damaged/{id}"), b"");
    }

    /// As in `damaged`.
    fn is_back(&self, chunk: &str, id: &str) -> io::Result<bool> {
        let when = |name: &str| self.s3.list(name).map(|(all, _)| all.iter().find(|o| o.name == name).map(|o| o.modified));
        // `None` is before any other.
        Ok(when(chunk)? > when(&format!("damaged/{id}"))?)
    }

    fn lock(&self, what: Lock) -> Result<Option<Box<dyn Held>>> {
        let at: Arc<dyn Post> = self.s3.clone();
        lock(&at, what)
    }

    fn cleaning(&self) -> Result<()> {
        *self.seen.lock().unwrap() = None;
        Ok(self.s3.put(CLEANED, hex(&random::<8>()?).as_bytes()).map(|_| ())?)
    }

    fn sweep(&self) -> Result<()> {
        sweep(&*self.s3)
    }

    fn far(&self) -> bool {
        true
    }

    fn real(&self) -> io::Result<PathBuf> {
        Ok(self.at.clone())
    }

    fn free(&self) -> io::Result<Option<u64>> {
        Ok(self.ours()?.and_then(|o| o.1))
    }

    fn lock_days(&self) -> Result<Option<u32>> {
        Ok(self.days.or(self.ours()?.map(|o| o.0)).filter(|d| *d > 0))
    }

    fn counts(&self) -> bool {
        self.ours().is_ok_and(|o| o.is_some())
    }

    fn now(&self) -> u64 {
        self.s3.now()
    }

    fn written(&self, id: &[u8; 32]) -> Option<u64> {
        self.seen.lock().unwrap().as_ref()?.chunks.get(id).filter(|c| !c.loose).map(|c| c.at)
    }

    fn retain(&self, names: &[String], until: u64) -> Result<()> {
        let next = Mutex::new(names.iter());
        std::thread::scope(|s| {
            let work = || -> io::Result<()> {
                loop {
                    let Some(name) = next.lock().unwrap().next() else { return Ok(()) };
                    match self.s3.retain(name, None, until, None) {
                        // It was locked for longer.
                        Err(e) if e.kind() == ErrorKind::PermissionDenied && self.s3.look(name, None)?.until.is_some_and(|u| u >= until) => {}
                        done => done.map_err(|e| io::Error::new(e.kind(), format!("{name} could not be locked until {}: {e}", http_date(until))))?,
                    }
                }
            };
            let jobs: Vec<_> = (0..LANES.min(names.len())).map(|_| s.spawn(work)).collect();
            jobs.into_iter().try_for_each(|j| j.join().expect("only does I/O"))
        })?;
        Ok(())
    }

    fn locked_until(&self, name: &str) -> io::Result<Option<u64>> {
        if let Some(u) = self.until.lock().unwrap().get(name) {
            return Ok(Some(*u).filter(|u| *u > 0));
        }
        match self.s3.look(name, None) {
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            a => Ok(a?.until),
        }
    }

    fn terms(&self) -> Result<Vec<(String, u64)>> {
        let at = format!("{TERMS}/");
        Ok(self.s3.list(&at)?.0.into_iter().filter_map(|o| Some((o.name.strip_prefix(&at)?.to_string(), o.modified))).collect())
    }

    fn loose(&self, batch: u64, yes: bool) {
        let mut all = self.loose.lock().unwrap();
        if yes { all.insert(batch); } else { all.remove(&batch); }
    }

    fn forget(&self, batch: u64) {
        self.loose.lock().unwrap().remove(&batch);
    }

    fn write_loose(&self, name: &str, data: &[u8]) -> Result<()> {
        let also = Also { loose: self.counts(), ..Default::default() };
        Ok(self.s3.replace(name, data, also, &mut 0).map(|_| ())?)
    }
}

/// What was seen of the lock of a place.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Holds {
    /// It is another server of ours: the days are those that whoever runs it chose, and 0 is none.
    pub ours: bool,
    pub days: u32,
    /// Each thing that was tried, and what happened.
    pub seen: Vec<String>,
}

/// If it is another server of ours, for how many days nobody can delete there what arrives. 0 is none.
pub fn lock_there(bucket: &Bucket) -> Result<Option<u32>> {
    Ok(S3::new(bucket.clone())?.ours()?.map(|o| o.0))
}

/// Whether nobody can really delete what is locked there. It is tried and not believed: with a small object, that stays there for
/// some minutes. An error says what the storage did instead.
pub fn try_lock(bucket: &Bucket, days: u32) -> Result<Holds> {
    let s3 = S3::new(Bucket { lock_days: None, ..bucket.clone() })?;
    if let Some((days, _)) = s3.ours()? {
        return Ok(Holds { ours: true, days, seen: vec![] });
    }
    let mut seen = vec![];
    // Those of the other times, if they can go already.
    for v in s3.versions(&format!("{CHUNKS}/00/try-")).context("this storage does not keep what is deleted, so it cannot lock anything. Its bucket needs versions and Object Lock")? {
        let _ = s3.delete_version(&v.name, &v.id, false);
    }
    let name = format!("{CHUNKS}/00/try-{}", hex(&random::<8>()?));
    let until = s3.now() + 600;
    let put = s3.put_told(&name, b"1", Also::until(Some(until))).context("the storage does not take anything that is locked. The bucket has to be made with Object Lock, and the key has to be allowed to use it (s3:PutObjectRetention)")?;
    let id = put.version.filter(|v| v != "null").context("the storage took it without a word, but it keeps no versions, so what is written over is lost")?;
    let there = s3.look(&name, None)?;
    ensure!(there.until.is_some_and(|u| u.abs_diff(until) < 2), "the storage took it without a word, but it does not say that it is locked. Perhaps the key is not allowed to see it (s3:GetObjectRetention)");
    let refused = |r: io::Result<()>, what: &str| match r {
        Err(e) if e.kind() == ErrorKind::PermissionDenied => Ok(()),
        // Each one says it in its own way. Whether it is still there is looked at after.
        Err(e) if e.kind() != ErrorKind::TimedOut => Ok(()),
        Err(e) => Err(anyhow::Error::new(e)),
        Ok(()) => bail!("{what}: this storage does not protect what is locked"),
    };
    let whole = || Ok::<_, io::Error>(s3.get_version(&name, &id)? == b"1");
    refused(s3.delete_version(&name, &id, false), "a locked object was deleted with the same key")?;
    refused(s3.delete_version(&name, &id, true), "a locked object was deleted by asking for it in another way")?;
    ensure!(whole()?, "a locked object is not there any more: this storage does not protect what is locked");
    seen.push("A small object was locked, and this same key could not delete it".into());
    refused(s3.retain(&name, Some(&id), until - 300, None), "the time of a locked object was made shorter")?;
    refused(s3.retain(&name, Some(&id), until, Some("GOVERNANCE")), "a locked object was given a weaker lock")?;
    let still = s3.look(&name, Some(&id))?.until;
    ensure!(still.is_some_and(|u| u.abs_diff(until) < 2), "the lock of an object changed when nobody should be able to do it: this storage does not protect what is locked");
    seen.push("Its time could not be made shorter".into());
    s3.retain(&name, None, until + 60, None).context("the time of a locked object cannot be made longer, and the pieces that several backups use need it")?;
    ensure!(s3.look(&name, Some(&id))?.until.is_some_and(|u| u.abs_diff(until + 60) < 2), "the time of a locked object was not made longer, and the pieces that several backups use need it");
    seen.push("Its time could be made longer".into());
    s3.put(&name, b"2")?;
    s3.cover(&name)?;
    ensure!(!s3.has(&name)?, "what is deleted is still in its place");
    let all = s3.versions(&name)?;
    ensure!(all.len() == 3 && all[0].gone && all.iter().any(|v| v.id == id) && whole()?, "what is locked cannot be read after something was written over it");
    seen.push("It was written over and deleted as any program does, and it could still be read".into());
    Ok(Holds { ours: false, days, seen })
}

/// Those that have not said yet, in the storage, that they are over.
static LEAVING: AtomicUsize = AtomicUsize::new(0);

/// Before the program ends: what is not said there makes the next one wait for half an hour.
pub fn say_over() {
    let begun = Instant::now();
    while LEAVING.load(Ordering::SeqCst) > 0 && begun.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(5));
    }
}

pub(crate) struct Lease {
    renewed: Arc<Mutex<(Instant, SystemTime)>>,
    over: Arc<(Mutex<bool>, Condvar)>,
    /// To wait until it is over.
    last: Option<JoinHandle<()>>,
    /// The key cannot write, so nobody knows that we are here.
    reading: bool,
}

impl Lease {
    pub(crate) fn only_to_read() -> Self {
        Self { renewed: Arc::new(Mutex::new((Instant::now(), SystemTime::now()))), over: Default::default(), last: None, reading: true }
    }

    fn start(post: Arc<dyn Post>, name: String, at: (Instant, SystemTime)) -> Self {
        let mut l = Self { renewed: Arc::new(Mutex::new(at)), over: Default::default(), last: None, reading: false };
        let (renewed, over, near) = (l.renewed.clone(), l.over.clone(), post.near());
        LEAVING.fetch_add(1, Ordering::SeqCst);
        let last = std::thread::spawn(move || {
            let mut wait = RENEW;
            loop {
                let (end, _) = over.1.wait_timeout_while(over.0.lock().unwrap(), wait, |end| !*end).unwrap();
                if *end {
                    break;
                }
                drop(end);
                let at = (Instant::now(), SystemTime::now());
                wait = match post.put(&name, b"1") {
                    Ok(()) => { *renewed.lock().unwrap() = at; RENEW }
                    Err(_) => Duration::from_secs(20),
                };
            }
            // A key that cannot delete can say that it is over.
            if post.delete(&name).is_err() {
                let _ = post.put(&name, b"");
            }
            LEAVING.fetch_sub(1, Ordering::SeqCst);
        });
        l.last = near.then_some(last);
        l
    }
}

impl Held for Lease {
    fn check(&self) -> Result<()> {
        ensure!(!self.reading, "this key can only read the storage");
        let (at, wall) = *self.renewed.lock().unwrap();
        // The first does not count the time that the node was suspended, and the second jumps.
        let old = at.elapsed().max(wall.elapsed().unwrap_or_default());
        ensure!(old < SURE, "the storage could not be reached for too long, and meanwhile another server may have cleaned it: this starts again, and goes on from what is there");
        Ok(())
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        *self.over.0.lock().unwrap() = true;
        self.over.1.notify_all();
        if let Some(last) = self.last.take() {
            let _ = last.join();
        }
    }
}

/// What a key can do in a storage, tried and not supposed.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
pub struct Powers {
    /// It can change what is already written.
    pub replaces: bool,
    /// It can delete it.
    pub deletes: bool,
}

/// Writes a small object, tries to replace it and to delete it, and says what happened.
pub fn try_key(bucket: &Bucket) -> Result<Powers> {
    let s3 = S3::new(bucket.clone())?;
    // Like a chunk, which is what matters.
    let name = format!("{CHUNKS}/00/try-{}", hex(&random::<8>()?));
    s3.put(&name, b"1").context("nothing can be written there")?;
    ensure!(s3.get(&name).context("what is written cannot be read")? == b"1", "what is read is not what was written");
    let denied = |r: io::Result<()>| match r {
        Ok(()) => Ok(false),
        Err(e) if matches!(e.kind(), ErrorKind::PermissionDenied | ErrorKind::AlreadyExists) => Ok(true),
        Err(e) => Err(e),
    };
    let replaces = !denied(s3.put(&name, b"2").map(|_| ()))? && s3.get(&name)? == b"2";
    let deletes = !denied(s3.delete(&name))? && !s3.has(&name)?;
    ensure!(s3.list("chunks/00/try-").context("what is there cannot be listed")?.0.iter().any(|o| o.name == name) != deletes, "the list of what is there does not say the truth: backups need one that does");
    Ok(Powers { replaces, deletes })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Otherwise a cut of the line looks like any other failure, and the copy waits for an hour.
    #[test]
    fn a_chunk_that_the_line_did_not_let_through_says_so() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        std::thread::spawn(move || l.incoming().for_each(drop));
        let far = Far::new(Bucket { url, bucket: "copies".into(), folder: "node".into(), region: "us-east-1".into(), key: "k".into(), secret: "s".into(), limit: None, limit_back: None, ca: None, lock_days: Some(0) }).unwrap();
        far.store(1, "chunks/00/00", vec![7; 1 << 10]).unwrap();
        let e = far.settle(1, &[]).unwrap_err();
        assert_eq!(e.downcast_ref::<io::Error>().map(|e| e.kind()), Some(ErrorKind::TimedOut), "{e:#}");
        assert!(e.to_string().starts_with("chunks/00/00 could not be stored: the storage cannot be reached"), "{e:#}");
    }
}
