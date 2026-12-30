//! What there was at a date, in a storage that keeps what is deleted and what is written over.

use crate::far::{HANDS, LANES, Lease};
use crate::key::{Header, Keys, Secret};
use crate::place::{CHUNKS, Held, Lock, Place};
use crate::repo::{CHUNK, Id, MARK, Repo, SPARE};
use crate::s3::{Also, Bucket, S3, Version, sha256};
use crate::term::spans;
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Without the pieces, which are many.
const REST: [&str; 6] = [MARK, SPARE, "backups/", "guards/", "holds/", "verified/"];

/// All that there is and was, by name, the newest first.
fn everything(s3: &S3) -> io::Result<HashMap<String, Vec<Version>>> {
    let prefixes = Mutex::new((0..256).map(|n| format!("{CHUNKS}/{n:02x}/")).chain(REST.map(String::from)));
    let parts = std::thread::scope(|s| {
        let work = || {
            let mut mine = vec![];
            loop {
                let Some(p) = prefixes.lock().unwrap().next() else { return Ok(mine) };
                mine.extend(s3.versions(&p)?);
            }
        };
        let jobs: Vec<_> = (0..HANDS * 2).map(|_| s.spawn(work)).collect();
        jobs.into_iter().map(|j| j.join().expect("only does I/O")).collect::<io::Result<Vec<_>>>()
    })?;
    let mut all: HashMap<String, Vec<Version>> = HashMap::new();
    for v in parts.into_iter().flatten() {
        all.entry(v.name.clone()).or_default().push(v);
    }
    Ok(all)
}

/// What a name had just before anything was lost at that moment, in milliseconds. Some storages only say the second, and
/// what came and went in the same one was there.
fn then(all: &[Version], at: u64) -> Option<&Version> {
    all.iter().find(|v| v.at < at).filter(|v| !v.gone).or_else(|| all.iter().rfind(|v| v.at == at && !v.gone))
}

/// It can only be read.
pub(crate) struct Past {
    s3: S3,
    at: PathBuf,
    of: HashMap<String, Version>,
}

impl Past {
    pub fn new(bucket: Bucket, at: u64) -> Result<Self> {
        let place = [&bucket.url, &bucket.bucket, &bucket.folder].iter().collect();
        let s3 = S3::new(bucket)?;
        let all = everything(&s3).context("the storage does not say what it had before")?;
        // A piece is named after what it has: if it was deleted before, the one of before is as good.
        let piece = |name: &str, v: &'_ [Version]| v.iter().find(|v| name.starts_with(CHUNKS) && !v.gone && v.at <= at).cloned();
        let of = all.into_iter().filter_map(|(name, v)| { let one = then(&v, at).cloned().or_else(|| piece(&name, &v))?; Some((name, one)) }).collect();
        Ok(Self { s3, at: place, of })
    }
}

/// The one of then, if there is another one now or none.
fn changed(all: &[Version], at: u64) -> Option<&Version> {
    then(all, at).filter(|v| v.id != all[0].id)
}

fn no<T>() -> io::Result<T> {
    Err(io::Error::new(ErrorKind::PermissionDenied, "this is what there was at a date, and it can only be read"))
}

impl Place for Past {
    fn read(&self, name: &str) -> io::Result<Vec<u8>> {
        let v = self.of.get(name).ok_or_else(|| io::Error::new(ErrorKind::NotFound, "it was not there"))?;
        self.s3.get_version(name, &v.id)
    }

    fn exists(&self, name: &str) -> io::Result<bool> {
        Ok(self.of.contains_key(name))
    }

    /// What was read is told to whoever asked, and written nowhere.
    fn write(&self, name: &str, _: &[u8]) -> Result<()> {
        if name.starts_with("verified/") || name == MARK { Ok(()) } else { Ok(no()?) }
    }

    fn write_new(&self, name: &str, data: &[u8]) -> Result<bool> {
        self.write(name, data).map(|_| true)
    }

    fn store(&self, _: u64, _: &str, _: Vec<u8>) -> Result<()> {
        Ok(no()?)
    }

    fn settle(&self, _: u64, _: &[String]) -> Result<usize> {
        Ok(0)
    }

    fn list(&self, folder: &str) -> Result<Vec<(String, u64)>> {
        let at = format!("{folder}/");
        Ok(self.of.iter().filter_map(|(n, v)| Some((n.strip_prefix(&at)?.rsplit('/').next()?.to_string(), v.size))).collect())
    }

    fn remove(&self, _: &str) -> io::Result<()> {
        no()
    }

    fn set_aside(&self, _: &str, _: &str) {}

    fn is_back(&self, _: &str, _: &str) -> io::Result<bool> {
        Ok(false)
    }

    fn lock(&self, _: Lock) -> Result<Option<Box<dyn Held>>> {
        // Nothing that is read here can go: at most it is no longer there.
        Ok(Some(Box::new(Lease::only_to_read())))
    }

    fn cleaning(&self) -> Result<()> {
        Ok(no()?)
    }

    fn sweep(&self) -> Result<()> {
        Ok(no()?)
    }

    fn far(&self) -> bool {
        true
    }

    fn real(&self) -> io::Result<PathBuf> {
        Ok(self.at.clone())
    }
}

/// Things that went or changed at about the same time, and that the storage still has.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Change {
    /// Unix seconds, of the first one.
    pub from: u64,
    pub to: u64,
    /// Backups that are not there any more.
    pub deleted: usize,
    /// Backups with something else written over them.
    pub replaced: usize,
    /// What opens the backups was deleted or written over. Changing the passphrase does it too.
    pub keys: bool,
}

/// A moment to which it can be gone back: what opens the backups was there, and some backup that is lost now.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Point {
    /// Unix milliseconds. Just before something was lost then.
    pub at: u64,
    /// The backups that would come back.
    pub backups: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct History {
    /// The newest first.
    pub changes: Vec<Change>,
    /// The newest first, and three at most: those that give back the most. None without what opens the backups.
    pub points: Vec<Point>,
}

/// More than this apart, it is something else.
const APART: u64 = 600;
/// Whoever attacks can write for as long as they want. The first ones are those from before, and each header is slow to open.
const MOST_HEADERS: usize = 30;
const MOST_MOMENTS: usize = 1000;
/// Larger than any header or record.
const MOST_BYTES: u64 = 16 << 20;

type Contents = HashMap<(String, String), Vec<u8>>;

/// What each of these versions has. Those that went meanwhile are left out.
fn contents<'a>(s3: &S3, of: impl Iterator<Item = &'a Version> + Send) -> io::Result<Contents> {
    let next = Mutex::new(of.filter(|v| !v.gone && v.size <= MOST_BYTES));
    let parts = std::thread::scope(|s| {
        let work = || {
            let mut mine = vec![];
            loop {
                let Some(v) = next.lock().unwrap().next() else { return Ok(mine) };
                match s3.get_version(&v.name, &v.id) {
                    Err(e) if e.kind() == ErrorKind::NotFound => {}
                    data => mine.push(((v.name.clone(), v.id.clone()), data?)),
                }
            }
        };
        let jobs: Vec<_> = (0..LANES).map(|_| s.spawn(work)).collect();
        jobs.into_iter().map(|j| j.join().expect("only does I/O")).collect::<io::Result<Vec<_>>>()
    })?;
    Ok(parts.into_iter().flatten().collect())
}

/// The versions of what opens the backups that `secret` opens, by their contents. Each one with a number, the same for the
/// same keys.
fn opened(all: &[Version], data: &Contents, secret: &Secret) -> (HashMap<String, usize>, Vec<Keys>) {
    let (mut of, mut keys, mut tried) = (HashMap::new(), Vec::<Keys>::new(), HashSet::new());
    let last = all.first();
    for v in all.iter().rev().chain(last) {
        let Some(d) = data.get(&(v.name.clone(), v.id.clone())) else { continue };
        let what = sha256(d);
        // The one of now, whatever was written before.
        if tried.len() >= MOST_HEADERS && last.is_none_or(|l| l.id != v.id) || !tried.insert(what.clone()) {
            continue;
        }
        let Some(k) = Header::read(d).ok().and_then(|h| h.unlock(secret).ok()) else { continue };
        let n = keys.iter().position(|o| o.same(&k)).unwrap_or(keys.len());
        if n == keys.len() {
            keys.push(k);
        }
        of.insert(what, n);
    }
    (of, keys)
}

/// What was deleted or written over and is still below, and to when it can be gone back. What Oxhive deletes itself leaves nothing.
pub fn history(bucket: &Bucket, secret: Option<&Secret>) -> Result<History> {
    let s3 = S3::new(bucket.clone())?;
    let mut all: HashMap<String, Vec<Version>> = HashMap::new();
    for prefix in ["backups/", MARK, SPARE] {
        for v in s3.versions(prefix).context("the storage does not say what it had before")? {
            if prefix.ends_with('/') || v.name == prefix {
                all.entry(v.name.clone()).or_default().push(v);
            }
        }
    }
    if !all.values().any(|v| v.windows(2).any(|w| !w[1].gone)) {
        return Ok(History::default());
    }
    let is_record = |name: &str| name.starts_with("backups/");
    let mut data = contents(&s3, all.iter().filter(|(n, v)| v.len() > 1 || !is_record(n)).flat_map(|(_, v)| v))?;
    let marks = all.get(MARK).map_or(&[][..], |v| v);
    let (headers, keys) = match secret {
        Some(s) => opened(marks, &data, s),
        None => Default::default(),
    };
    let what = |data: &Contents, v: &Version| data.get(&(v.name.clone(), v.id.clone())).map_or_else(|| v.id.clone(), |d| sha256(d));
    let opens = |data: &Contents, k: &Keys, v: &Version| {
        let id = v.name.trim_start_matches("backups/").trim_end_matches(".json");
        data.get(&(v.name.clone(), v.id.clone())).is_some_and(|d| k.open_record("backups", id, d).is_ok())
    };

    // What was good and went, unless there is the same now.
    let mut lost = vec![];
    for (name, all) in &all {
        let first = all.iter().rfind(|v| !v.gone).map(|v| what(&data, v));
        for two in all.windows(2).filter(|w| !w[1].gone) {
            let (new, old, was) = (&two[0], &two[1], what(&data, &two[1]));
            let good = match is_record(name) {
                // Without the keys, the first one is the backup.
                true if keys.is_empty() => first.as_ref() == Some(&was),
                true => keys.iter().any(|k| opens(&data, k, old)),
                false => data.get(&(name.clone(), old.id.clone())).is_some_and(|d| Header::read(d).is_ok()),
            };
            let same = |v: &Version| !v.gone && what(&data, v) == was;
            if good && !same(new) && !same(&all[0]) {
                lost.push((new.at, name.as_str(), new.gone));
            }
        }
    }
    lost.sort_unstable();
    let mut out = History::default();
    for &(at, name, gone) in &lost {
        let at = at / 1000;
        if out.changes.last().is_none_or(|c| c.to + APART < at) {
            out.changes.push(Change { from: at, ..Default::default() });
        }
        let c = out.changes.last_mut().expect("there is one");
        c.to = at;
        c.keys |= !is_record(name);
        c.deleted += usize::from(is_record(name) && gone);
        c.replaced += usize::from(is_record(name) && !gone);
    }
    out.changes.reverse();

    let mark = |at: Option<&Version>, data: &Contents| at.and_then(|v| headers.get(&what(data, v)).copied());
    let now = mark(marks.first().filter(|v| !v.gone), &data);
    // Only a new passphrase: nothing is lost.
    if keys.is_empty() || now.is_some() && keys.len() == 1 && lost.iter().all(|l| !is_record(l.1)) {
        return Ok(out);
    }
    data.extend(contents(&s3, all.iter().filter(|(n, v)| v.len() == 1 && is_record(n)).flat_map(|(_, v)| v))?);
    let records: Vec<_> = all.iter().filter(|(n, _)| is_record(n)).map(|(_, v)| v).collect();
    let good: Vec<HashSet<(&str, &str)>> = keys.iter().map(|k| records.iter().flat_map(|v| v.iter()).filter(|v| opens(&data, k, v)).map(|v| (&*v.name, &*v.id)).collect()).collect();
    let whole = |k: usize, v: &Version| good[k].contains(&(&*v.name, &*v.id));
    let here: HashSet<&str> = records.iter().filter(|v| now.is_some_and(|k| whole(k, &v[0]))).map(|v| &*v[0].name).collect();
    let mut moments: Vec<u64> = lost.iter().filter(|l| l.1 != SPARE).map(|l| l.0).collect();
    moments.dedup();
    // The oldest first: a later one with all that an earlier one has takes its place.
    let mut found: Vec<(u64, BTreeSet<&str>)> = vec![];
    for at in moments.into_iter().take(MOST_MOMENTS) {
        let Some(k) = mark(then(marks, at), &data) else { continue };
        let back: BTreeSet<&str> = records.iter().filter_map(|v| then(v, at)).filter(|v| whole(k, v) && !here.contains(&*v.name)).map(|v| &*v.name).collect();
        if back.is_empty() || found.iter().any(|(_, f)| f.len() > back.len() && f.is_superset(&back)) {
            continue;
        }
        found.retain(|(_, f)| !back.is_superset(f));
        found.push((at, back));
    }
    found.sort_by_key(|(at, back)| Reverse((back.len(), *at)));
    out.points = found.into_iter().take(3).map(|(at, back)| Point { at, backups: back.len() }).collect();
    out.points.sort_by_key(|p| Reverse(p.at));
    Ok(out)
}

/// What going back did.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Back {
    pub backups: usize,
    pub pieces: usize,
    /// Backups made after that date that the keys of then do not open.
    pub hidden: usize,
}

fn put_back(s3: &S3, name: &str, all: &[Version], old: &Version, until: Option<u64>) -> io::Result<()> {
    let above = all.iter().position(|v| v.id == old.id).unwrap_or(0);
    // Of those of the same moment, not every storage says in which order they came.
    for v in all.iter().enumerate().filter(|(i, v)| *i < above || v.gone && v.at == old.at).map(|(_, v)| v) {
        match s3.delete_version(name, &v.id, false) {
            // It is locked too, or this key may not: what there was goes above it again.
            Err(e) if e.kind() == ErrorKind::PermissionDenied => {
                let data = s3.get_version(name, &old.id)?;
                return s3.replace(name, &data, Also::until(until), &mut 0).map(|_| ());
            }
            done => done?,
        }
    }
    Ok(())
}

impl Repo {
    /// What there was at that moment, just before anything was lost then. In Unix milliseconds. It can only be read.
    pub fn open_past(at: &Path, secret: &Secret, when: u64) -> Result<Self> {
        Self::existing_at(at, Box::new(Past::new(Bucket::read(at)?, when)?), Some(secret))
    }

    /// All that was deleted or written over after that moment is again as it was then. What was added later stays, if the same
    /// keys open it. A piece also comes back if it was lost before: its name says what it had. Cut halfway, it can be done again.
    pub fn go_back(at: &Path, secret: &Secret, when: u64) -> Result<Back> {
        let bucket = Bucket::read(at)?;
        // First that it serves: with that passphrase, and with something to read.
        let old = Self::open_past(at, secret, when).context("what there was at that date cannot be opened")?;
        let (good, _) = old.list()?;
        ensure!(!good.is_empty(), "there were no backups at that date");
        let days = bucket.lock_days.filter(|d| *d > 0);
        let s3 = S3::new(bucket)?;
        let all = everything(&s3)?;
        let closed = !s3.get(MARK).ok().and_then(|d| Header::read(&d).ok()?.unlock(secret).ok()).is_some_and(|k| old.has_keys(&k));
        let until = |name: &str| days.map(|d| s3.now() + if name.starts_with("backups/") { spans(d).0 } else { spans(d).1 });
        for f in [SPARE, MARK] {
            if let Some((all, v)) = all.get(f).and_then(|all| Some((all, changed(all, when)?))) {
                put_back(&s3, f, all, v, until(f))?;
            }
        }
        // Spoiled some time before the other one, it is written again.
        let mark = s3.get(MARK)?;
        if !s3.get(SPARE).is_ok_and(|d| d == mark) {
            s3.replace(SPARE, &mark, Also::until(until(SPARE)), &mut 0)?;
        }
        let now = Self::open_existing(at, Some(secret))?;
        let names = Mutex::new(all.keys().filter(|n| ![MARK, SPARE].contains(&n.as_str())));
        let parts = std::thread::scope(|s| {
            let work = || {
                let mut back = Back::default();
                loop {
                    let Some(name) = names.lock().unwrap().next() else { return Ok(back) };
                    let had = &all[name];
                    let v = match Id::parse(name.rsplit('/').next().unwrap_or("")).filter(|_| name.starts_with(CHUNKS)) {
                        // A damaged piece is written again, and then the later one is the good one.
                        Some(id) if had.len() == 1 || !had[0].gone && now.load(&id).is_ok() => None,
                        Some(id) => {
                            let mut good = None;
                            for v in had.iter().rev().filter(|v| !v.gone && v.at <= when && v.size <= 2 * CHUNK as u64) {
                                let d = match s3.get_version(name, &v.id) {
                                    Err(e) if e.kind() == ErrorKind::NotFound => continue,
                                    // A network that fails is not a piece that is not there.
                                    d => d?,
                                };
                                if now.unpack(&id, d).is_ok() {
                                    good = Some(v);
                                    break;
                                }
                            }
                            good
                        }
                        None => changed(had, when),
                    };
                    let Some(v) = v else { continue };
                    put_back(&s3, name, had, v, if name.starts_with("backups/") || name.starts_with(CHUNKS) { until(name) } else { None })?;
                    back.backups += usize::from(name.starts_with("backups/"));
                    back.pieces += usize::from(name.starts_with(CHUNKS));
                }
            };
            let jobs: Vec<_> = (0..LANES).map(|_| s.spawn(work)).collect();
            jobs.into_iter().map(|j| j.join().expect("only does I/O")).collect::<Result<Vec<_>>>()
        })?;
        let mut back = parts.into_iter().fold(Back::default(), |a, b| Back { backups: a.backups + b.backups, pieces: a.pieces + b.pieces, hidden: 0 });
        if closed {
            back.backups = good.len();
        }
        for id in now.list()?.1 {
            let name = Self::record_name(&id)?;
            if all.get(&name).is_none_or(|v| then(v, when).is_none()) {
                s3.cover(&name)?;
                back.hidden += 1;
            }
        }
        Ok(back)
    }
}
