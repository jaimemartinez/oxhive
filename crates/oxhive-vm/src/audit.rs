//! Who did what, when, from where and with what result.
//!
//! Append-only files with one record per line, `HASH JSON`, where the hash covers the line and
//! the hash of the one before: a record that is edited or removed breaks the chain there. An
//! action leaves two records, before and after it, so one cut halfway shows as unknown.
//! What the chain does not prove is in docs/AUDIT.md.

use crate::manager::write_atomic;
use crate::tasks::now;
use anyhow::{Context, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::io::{ErrorKind, Read, Seek, Write};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

pub mod actions;
pub mod away;
pub mod kinds;
mod verify;
pub use verify::{Report, received, verify};

/// The total is shared by this many files, and the oldest one goes when there is no room.
const FILES: u64 = 8;
const RETRY: Duration = Duration::from_secs(2);
const HEAD_EVERY: Duration = Duration::from_secs(30);
/// A console nobody looks at for this long is closed.
const IDLE_SECS: u64 = 120;
/// Records that anybody can cause: this many at once for each origin, and then one a minute.
/// The rest are counted, so that they neither fill the disk nor push out what matters.
const BURST: f64 = 100.0;
const COUNT_EVERY: u64 = 600;
const MAX_TEXT: usize = 200;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Actor {
    User { user: String },
    Token { user: String, token: String },
    /// A user of a paired node, who proved who they are there.
    Node { user: String, node: String },
    /// What Oxhive does on its own.
    System,
    /// What `oxhive-ha` orders about the machines it protects.
    Ha,
    /// Somebody at the command line of this machine.
    Command { user: String },
    /// Did not prove who they are. The name is only kept if that user exists: people type their
    /// password there by mistake.
    Nobody { claims: Option<String> },
}

impl Actor {
    pub fn user(&self) -> Option<&str> {
        match self {
            Self::User { user } | Self::Token { user, .. } | Self::Node { user, .. } | Self::Command { user } => Some(user),
            Self::System | Self::Ha => Some("oxhive"),
            Self::Nobody { claims } => claims.as_deref(),
        }
    }

    pub fn label(&self) -> String {
        match self {
            Self::User { user } => user.clone(),
            Self::Token { user, token } => format!("{user} (token {token})"),
            Self::Node { user, node } => format!("{user}@{node}"),
            Self::System => "Oxhive".into(),
            Self::Ha => "High availability".into(),
            Self::Command { user } => format!("{user} (command line)"),
            Self::Nobody { claims: Some(user) } => format!("Somebody as {user}"),
            Self::Nobody { claims: None } => "Somebody".into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Machine {
    pub id: u32,
    pub name: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    Ok,
    Refused,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    /// The first of each file.
    Start,
    Intent,
    Result,
    /// Something without a before and an after.
    Event,
    /// Says what a crash left unfinished just before it.
    Repair,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Record {
    seq: u64,
    at: u64,
    kind: Kind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    prev: Option<String>,
    /// The intent it is the result of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    of: Option<u64>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    actor: Option<Actor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    vm: Option<Machine>,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    fields: Map<String, Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    outcome: Option<Outcome>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    code: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    task: Option<u64>,
}

impl Record {
    fn new(kind: Kind) -> Self {
        Self { seq: 0, at: now(), kind, prev: None, of: None, action: String::new(), actor: None, from: None, vm: None, fields: Map::new(), outcome: None, code: None, task: None }
    }

    fn of(kind: Kind, d: Draft) -> Self {
        Self { action: d.action, actor: Some(d.actor), from: d.from, vm: d.vm, fields: d.fields, ..Self::new(kind) }
    }

    /// About the log itself.
    fn own(action: &str, fields: Value) -> Self {
        let fields = fields.as_object().cloned().unwrap_or_default();
        Self { action: action.into(), actor: Some(Actor::System), fields, outcome: Some(Outcome::Ok), ..Self::new(Kind::Event) }
    }
}

/// What is about to be done. Whoever fills it in chooses each field: nothing gets here unasked.
#[derive(Clone, Debug)]
pub struct Draft {
    pub action: String,
    pub actor: Actor,
    pub from: Option<String>,
    pub vm: Option<Machine>,
    pub fields: Map<String, Value>,
}

impl Draft {
    pub fn new(action: &str, actor: Actor) -> Self {
        Self { action: action.into(), actor, from: None, vm: None, fields: Map::new() }
    }

    pub fn field(mut self, key: &str, v: impl Into<Value>) -> Self {
        if let Some(v) = plain(&v.into()) {
            self.fields.insert(key.into(), v);
        }
        self
    }
}

/// An address can carry a user and a password before its `@`. That of an image has a digest after it, and nothing to hide before.
fn without_password(s: &str) -> Cow<'_, str> {
    let hide = |word: &str| {
        let (who, rest) = word.rsplit_once('@')?;
        let start = who.find("://").map_or(0, |i| i + 3);
        (who[start..].contains(':') && !rest.starts_with("sha256:") && !rest.starts_with("sha512:")).then(|| format!("{}(hidden)@{rest}", &who[..start]))
    };
    if !s.contains('@') {
        return s.into();
    }
    s.split(' ').map(|w| hide(w).map_or(Cow::from(w), Cow::from)).collect::<Vec<_>>().join(" ").into()
}

/// Short, in one line and without characters that change how the rest is shown.
pub fn clean(s: &str) -> String {
    if s.contains("oxh_") {
        return "(hidden)".into();
    }
    let s = &without_password(s);
    let mut out = String::new();
    for c in s.chars().take(MAX_TEXT) {
        match c {
            '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{e0000}'..='\u{e007f}' => out.extend(c.escape_unicode()),
            c if c.is_control() => out.extend(c.escape_unicode()),
            c => out.push(c),
        }
    }
    if s.chars().nth(MAX_TEXT).is_some() {
        out.push('…');
    }
    out
}

/// Only simple values and short lists of them.
pub fn plain(v: &Value) -> Option<Value> {
    match v {
        Value::String(s) => Some(clean(s).into()),
        Value::Array(l) => Some(l.iter().take(50).filter_map(|v| if let Value::Array(l) = v { Some(joined(l)) } else { plain(v) }).collect()),
        Value::Object(_) => None,
        v => Some(v.clone()),
    }
}

/// A list inside another, like the machines of each rule.
fn joined(l: &[Value]) -> Value {
    let one = |v: &Value| match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    };
    let all = l.iter().take(50).filter_map(one).collect::<Vec<_>>().join(", ");
    clean(if all.is_empty() { "none" } else { &all }).into()
}

// ---- Files ----

/// The last record. Kept somewhere else, it proves later that nothing before it was changed.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Head {
    pub seq: u64,
    pub hash: String,
}

impl Head {
    fn none() -> Self {
        Self { seq: 0, hash: "0".repeat(64) }
    }

    fn read(dir: &Path) -> Option<Self> {
        serde_json::from_slice(&std::fs::read(dir.join("head.json")).ok()?).ok()
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub total: u64,
    /// `None` to keep them while there is room.
    pub days: Option<u32>,
}

impl Default for Limits {
    fn default() -> Self {
        Self { total: 64 << 20, days: None }
    }
}

impl Limits {
    /// For the commands, which do not know those of the server: making room is up to it.
    pub const NONE: Self = Self { total: u64::MAX / 2, days: None };
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|x| format!("{x:02x}")).collect()
}

fn link(prev: &str, json: &[u8]) -> String {
    hex(&Sha256::new().chain_update(prev).chain_update("\n").chain_update(json).finalize())
}

/// The hash and the rest of a line. The hash is not checked.
fn split(line: &[u8]) -> Option<(&str, &[u8])> {
    let (hash, rest) = line.split_at_checked(64)?;
    let hash = std::str::from_utf8(hash).ok().filter(|h| h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))?;
    Some((hash, rest.strip_prefix(b" ")?))
}

fn parse(line: &[u8]) -> Option<(&str, Record)> {
    let (hash, json) = split(line)?;
    Some((hash, serde_json::from_slice(json).ok()?))
}

/// From old to new, by the number of their first record.
fn files(dir: &Path) -> std::io::Result<Vec<(u64, PathBuf)>> {
    let mut out = vec![];
    let list = match std::fs::read_dir(dir) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(out),
        l => l?,
    };
    for e in list {
        let path = e?.path();
        let first = path.file_name().and_then(|n| n.to_str()?.strip_suffix(".log")?.parse().ok());
        out.extend(first.map(|f| (f, path)));
    }
    out.sort();
    Ok(out)
}

/// Run by root, what it creates must still be usable by the user of the service.
#[cfg(unix)]
fn like_parent(path: &Path, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt, chown};
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))?;
    let (own, parent) = (path.metadata()?, path.parent().unwrap_or(path).metadata()?);
    if own.uid() != parent.uid() {
        chown(path, Some(parent.uid()), Some(parent.gid()))?;
    }
    Ok(())
}
#[cfg(not(unix))]
fn like_parent(_: &Path, _: u32) -> std::io::Result<()> {
    Ok(())
}

/// So that a power cut does not lose the name of a new file.
fn sync_folder(_dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    File::open(_dir)?.sync_all()?;
    Ok(())
}

/// That these bytes are in the drive, and not only in the memory of the system, as far as the system lets go of what it has there.
fn read_back(file: &mut File, bytes: &[u8]) -> anyhow::Result<()> {
    #[cfg(target_os = "linux")]
    rustix::fs::fadvise(&*file, 0, None, rustix::fs::Advice::DontNeed)?;
    let mut there = vec![];
    file.rewind()?;
    file.read_to_end(&mut there)?;
    ensure!(there == bytes, "the drive says that it has the log, and does not have it");
    Ok(())
}

/// A file as it was opened once.
struct Paper {
    file: File,
    /// Up to where the drive has it for sure.
    kept: AtomicU64,
}

impl Paper {
    fn new(file: File, kept: u64) -> Arc<Self> {
        Arc::new(Self { file, kept: kept.into() })
    }
}

/// What may be gone from a file after an error.
struct Again {
    path: PathBuf,
    at: u64,
    bytes: Vec<u8>,
}

struct Current {
    paper: Arc<Paper>,
    path: PathBuf,
    size: u64,
    /// What follows what the drive has. After an error the system may drop it and go on showing it, and the next wait
    /// says that all is well: it can only be written again by whoever still has it.
    fresh: Vec<u8>,
    /// When its first record was written.
    since: u64,
}

struct Log {
    current: Option<Current>,
    head: Head,
    limits: Limits,
    /// Intents of this process without a result yet.
    open: HashSet<u64>,
    error: Option<String>,
    retry: Option<Instant>,
    again: Option<Again>,
    /// Records that could not be written.
    missed: u64,
    dirty: bool,
    /// Last one left in `head.json`.
    saved: (u64, Instant),
}

impl Log {
    fn put(&mut self, mut r: Record) -> anyhow::Result<u64> {
        let c = self.current.as_mut().context("it is not open")?;
        r.seq = self.head.seq + 1;
        let json = serde_json::to_vec(&r)?;
        let hash = link(&self.head.hash, &json);
        let line = [hash.as_bytes(), b" ", &json, b"\n"].concat();
        (&c.paper.file).write_all(&line)?;
        c.size += line.len() as u64;
        c.fresh.extend(line);
        self.head = Head { seq: r.seq, hash };
        self.dirty = true;
        Ok(r.seq)
    }

    fn create(&mut self, dir: &Path) -> anyhow::Result<()> {
        let path = dir.join(format!("{:012}.log", self.head.seq + 1));
        let file = File::options().append(true).create_new(true).open(&path)?;
        like_parent(&path, 0o600)?;
        sync_folder(dir)?;
        self.current = Some(Current { paper: Paper::new(file, 0), path, size: 0, fresh: vec![], since: now() });
        self.put(Record { prev: Some(self.head.hash.clone()), ..Record::new(Kind::Start) })?;
        Ok(())
    }

    /// Waits for the drive. Only for a file that nobody else is waiting for: an error is told once to all of those.
    fn settle(&mut self) -> anyhow::Result<()> {
        let c = self.current.as_mut().context("it is not open")?;
        c.paper.file.sync_data()?;
        c.paper.kept.store(c.size, SeqCst);
        c.fresh.clear();
        Ok(())
    }

    /// Writes once more what may have been dropped after an error. Never over something else.
    ///
    /// In a new file, which takes the place of the other once the drive has it. If the blocks that failed are only written again,
    /// ext4 can say that all is well and go on taking them for empty: it did not note that they have something when the error
    /// came, and does not look at that again.
    fn rewrite(&mut self, dir: &Path) -> anyhow::Result<()> {
        let Some(a) = &self.again else { return Ok(()) };
        let mut all = match std::fs::read(&a.path) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
            all => all?,
        };
        let at = a.at as usize;
        // What was dropped reads as zeros, or is past the end.
        if all.len() < at || !all[at..].iter().zip(&a.bytes).all(|(b, ours)| b == ours || *b == 0) {
            return Ok(());
        }
        let end = all.len().min(at + a.bytes.len());
        all.splice(at..end, a.bytes.iter().copied());
        let new = a.path.with_extension("new");
        let written = (|| {
            let mut file = File::options().read(true).write(true).create(true).truncate(true).open(&new)?;
            like_parent(&new, 0o600)?;
            file.write_all(&all)?;
            file.sync_all()?;
            read_back(&mut file, &all)
        })();
        if written.is_err() {
            // It may be the room that is missing.
            let _ = std::fs::remove_file(&new);
        }
        written?;
        std::fs::rename(&new, &a.path)?;
        Ok(sync_folder(dir)?)
    }

    /// Goes on where the last file ends, whatever state a crash left it in.
    fn resume(&mut self, dir: &Path) -> anyhow::Result<()> {
        if !dir.is_dir() {
            std::fs::create_dir_all(dir)?;
            like_parent(dir, 0o700)?;
        }
        self.rewrite(dir)?;
        let known = Some(self.head.clone()).filter(|h| h.seq > 0).or_else(|| Head::read(dir));
        let list = files(dir)?;
        // Of one that ended while it wrote the last one again.
        if let Some((_, last)) = list.last() {
            let _ = std::fs::remove_file(last.with_extension("new"));
        }
        let (mut last, mut changed, mut tail, mut since, mut closed, mut whole) = (None, false, vec![], now(), true, vec![]);
        for (i, (_, path)) in list.iter().enumerate().rev() {
            let bytes = std::fs::read(path)?;
            let mut end = bytes.len();
            while end > 0 && last.is_none() {
                let start = bytes[..end - 1].iter().rposition(|b| *b == b'\n').map_or(0, |p| p + 1);
                // The last one may only lack its end of line.
                let line = bytes[start..end].strip_suffix(b"\n");
                if let Some((hash, r)) = line.or((end == bytes.len()).then_some(&bytes[start..end])).and_then(parse) {
                    last = Some(Head { seq: r.seq, hash: hash.into() });
                    break;
                }
                end = start;
            }
            if i + 1 == list.len() {
                tail = bytes[end..].to_vec();
                closed = bytes.last().is_none_or(|b| *b == b'\n');
                since = bytes.split(|b| *b == b'\n').next().and_then(parse).map_or(since, |(_, r)| r.at);
            }
            let found = last.is_some();
            if found {
                let of = |r: &Record| known.as_ref().is_some_and(|k| k.seq == r.seq);
                changed = bytes.split(|b| *b == b'\n').filter_map(parse).any(|(h, r)| of(&r) && known.as_ref().is_some_and(|k| k.hash != h));
            }
            if i + 1 == list.len() {
                whole = bytes;
            }
            if found {
                break;
            }
        }
        let last = last.unwrap_or_else(Head::none);
        // What is remembered counts more than what is there: the gap stays visible for ever.
        let gone = known.filter(|k| k.seq > last.seq);
        self.head = gone.clone().unwrap_or(last.clone());
        match list.last() {
            None => self.create(dir)?,
            Some((_, path)) => {
                let file = File::options().append(true).open(path)?;
                let size = file.metadata()?.len();
                // Another process may have left it halfway to the drive.
                if let Err(e) = file.sync_data() {
                    self.again = Some(Again { path: path.clone(), at: 0, bytes: whole });
                    return Err(e.into());
                }
                let empty = tail.len() as u64 == size;
                if empty {
                    sync_folder(dir)?;
                }
                self.current = Some(Current { paper: Paper::new(file, size), path: path.clone(), size, fresh: vec![], since });
                if !closed {
                    let c = self.current.as_mut().context("it is not open")?;
                    (&c.paper.file).write_all(b"\n")?;
                    c.size += 1;
                    c.fresh.push(b'\n');
                }
                if empty {
                    self.put(Record { prev: Some(self.head.hash.clone()), ..Record::new(Kind::Start) })?;
                }
                if !tail.is_empty() {
                    let fields = json!({ "bytes": tail.len(), "sha256": hex(&Sha256::digest(&tail)) });
                    self.put(Record { kind: Kind::Repair, ..Record::own("", fields) })?;
                }
            }
        }
        if gone.is_some() || changed {
            self.put(Record::own("audit.damaged", json!({ "found": last.seq })))?;
        }
        self.again = None;
        Ok(())
    }

    /// Leaves room for one more file. It is said before it is done.
    fn prune(&mut self, dir: &Path) -> anyhow::Result<()> {
        let mut list = files(dir)?;
        let part = self.limits.total / FILES;
        let size = |p: &Path| p.metadata().map_or(0, |m| m.len());
        let mut total: u64 = list.iter().map(|(_, p)| size(p)).sum();
        let oldest = self.limits.days.map(|d| std::time::SystemTime::now() - Duration::from_secs(d as u64 * 86400));
        let old = |p: &Path| oldest.is_some_and(|o| p.metadata().and_then(|m| m.modified()).is_ok_and(|t| t < o));
        let mut gone = vec![];
        while list.len() > 1 && (total > self.limits.total - part || old(&list[0].1)) {
            total -= size(&list[0].1);
            gone.push(list.remove(0).1);
        }
        if gone.is_empty() {
            return Ok(());
        }
        self.put(Record::own("audit.prune", json!({ "until": list[0].0 - 1 })))?;
        self.settle()?;
        for p in gone {
            std::fs::remove_file(p)?;
        }
        Ok(())
    }

    fn turn(&mut self, dir: &Path) -> anyhow::Result<()> {
        self.settle()?;
        self.create(dir)?;
        self.prune(dir)
    }

    fn ready(&mut self, dir: &Path) -> anyhow::Result<()> {
        if self.current.is_some() {
            return Ok(());
        }
        if self.retry.is_some_and(|t| t > Instant::now()) {
            bail!(self.error.clone().unwrap_or_default());
        }
        self.resume(dir)?;
        self.prune(dir)?;
        if self.missed > 0 {
            self.put(Record::own("audit.gap", json!({ "count": self.missed })))?;
        }
        if self.error.take().is_some() {
            eprintln!("The audit log can be written again");
        }
        self.missed = 0;
        Ok(())
    }

    fn full(&self) -> bool {
        self.current.as_ref().is_some_and(|c| c.size > self.limits.total / FILES)
    }

    /// After a failure the file is not trusted: it is read again before going on.
    fn failed(&mut self, e: &anyhow::Error) {
        if self.error.is_none() {
            eprintln!("Warning: the audit log cannot be written: {e:#}");
        }
        self.error = Some(format!("{e:#}"));
        if let Some(c) = self.current.take().filter(|c| !c.fresh.is_empty()) {
            self.again = Some(Again { path: c.path, at: c.paper.kept.load(SeqCst), bytes: c.fresh });
        }
        // What is refused while waiting does not start the wait again: whoever insisted would keep it closed for ever.
        if self.retry.is_none_or(|t| t <= Instant::now()) {
            self.retry = Some(Instant::now() + RETRY);
        }
    }
}

// ---- What the rest uses ----

struct Live {
    entry: Open,
    first: u64,
    last: u64,
}

struct Bucket {
    left: f64,
    at: Instant,
    omitted: u64,
    told: u64,
}

type Names = Box<dyn Fn(u32) -> Option<String> + Send + Sync>;

pub struct Audit {
    pub dir: PathBuf,
    log: Mutex<Log>,
    /// Whoever waits for the drive, always taken before `log`. One at a time, because an error is told only to one.
    drive: Mutex<()>,
    live: Mutex<HashMap<String, Live>>,
    buckets: Mutex<HashMap<String, Bucket>>,
    names: OnceLock<Names>,
    /// Reading everything is expensive: one at a time, and exports apart, because they last
    /// as long as the other end wants.
    pub reading: tokio::sync::Semaphore,
    pub exporting: Arc<tokio::sync::Semaphore>,
    /// What goes to another computer.
    pub away: away::Away,
}

/// An action under way. Dropped without a result, its result is unknown.
pub struct Open {
    audit: Arc<Audit>,
    /// `None` when it could not be recorded, or does not have to be.
    pub seq: Option<u64>,
}

impl Drop for Open {
    fn drop(&mut self) {
        if let Some(seq) = self.seq {
            self.audit.log().open.remove(&seq);
        }
    }
}

impl Open {
    /// Without an outcome, it is not known how it ended.
    pub fn finish_now(self, outcome: impl Into<Option<Outcome>>, code: Option<u16>, task: Option<u64>, fields: Map<String, Value>) {
        if self.seq.is_some() {
            let _ = self.audit.append(Record { of: self.seq, outcome: outcome.into(), code, task, fields, ..Record::new(Kind::Result) }, false);
        }
    }

    pub async fn finish(self, outcome: impl Into<Option<Outcome>>, code: Option<u16>, task: Option<u64>, fields: Map<String, Value>) {
        let outcome = outcome.into();
        let _ = tokio::task::spawn_blocking(move || self.finish_now(outcome, code, task, fields)).await;
    }
}

impl Audit {
    /// Nothing is opened until there is something to write, and a failure is not final.
    pub fn new(dir: PathBuf) -> Arc<Self> {
        let log = Log {
            current: None, head: Head::none(), limits: Limits::default(), open: HashSet::new(), error: None, retry: None, again: None, missed: 0, dirty: false,
            saved: (0, Instant::now()),
        };
        Arc::new(Self {
            dir,
            log: Mutex::new(log),
            drive: Default::default(),
            live: Default::default(),
            buckets: Default::default(),
            names: OnceLock::new(),
            reading: tokio::sync::Semaphore::new(1),
            exporting: Arc::new(tokio::sync::Semaphore::new(1)),
            away: Default::default(),
        })
    }

    pub fn limit(&self, limits: Limits) {
        self.log().limits = Limits { total: limits.total.max(FILES * 1024), ..limits };
    }

    /// To put a name to the machines in what Oxhive does on its own.
    pub fn know_names(&self, names: impl Fn(u32) -> Option<String> + Send + Sync + 'static) {
        let _ = self.names.set(Box::new(names));
    }

    pub(crate) fn machine(&self, id: u32) -> Machine {
        Machine { id, name: self.names.get().and_then(|n| n(id)).map(|n| clean(&n)) }
    }

    fn log(&self) -> MutexGuard<'_, Log> {
        self.log.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// With `sync`, only returns when it would survive a power cut. The disk is waited for
    /// without the lock, so that nobody else waits for it.
    fn append(&self, r: Record, sync: bool) -> anyhow::Result<u64> {
        let (seq, paper, upto) = {
            let mut log = self.log();
            let written = (|| {
                log.ready(&self.dir)?;
                // While somebody waits for the drive it goes on in the same file.
                if log.full() && let Ok(_alone) = self.drive.try_lock() {
                    log.turn(&self.dir)?;
                }
                let (kind, of) = (r.kind, r.of);
                let seq = log.put(r)?;
                match (kind, of) {
                    (Kind::Intent, _) => drop(log.open.insert(seq)),
                    (_, Some(of)) => drop(log.open.remove(&of)),
                    _ => {}
                }
                let c = log.current.as_ref().context("it is not open")?;
                Ok((seq, c.paper.clone(), c.size))
            })();
            if let Err(e) = &written {
                log.missed += 1;
                log.failed(e);
            }
            written?
        };
        self.away.wrote.notify_one();
        if sync && let Err(e) = self.settle(&paper, upto) {
            self.log().open.remove(&seq);
            return Err(e);
        }
        Ok(seq)
    }

    /// Until the drive has it up to there. One wait counts for all who wrote before it.
    fn settle(&self, paper: &Arc<Paper>, upto: u64) -> anyhow::Result<()> {
        let _alone = self.drive.lock().unwrap_or_else(|e| e.into_inner());
        let ours = |log: &Log| log.current.as_ref().filter(|c| Arc::ptr_eq(&c.paper, paper)).map(|c| c.size);
        let size = ours(&self.log());
        if paper.kept.load(SeqCst) >= upto {
            return Ok(());
        }
        let size = size.context("it failed for somebody else")?;
        let done = paper.file.sync_data();
        let mut log = self.log();
        let still = ours(&log).is_some();
        match done {
            Ok(()) => {
                let more = size - paper.kept.swap(size, SeqCst);
                if let Some(c) = log.current.as_mut().filter(|_| still) {
                    c.fresh.drain(..more as usize);
                }
                Ok(())
            }
            Err(e) => {
                let e = e.into();
                if still {
                    log.failed(&e);
                }
                Err(e)
            }
        }
    }

    /// Before the action. `sync` for what must not happen without a trace.
    pub fn begin_now(self: &Arc<Self>, d: Draft, sync: bool) -> Open {
        Open { audit: self.clone(), seq: self.append(Record::of(Kind::Intent, d), sync).ok() }
    }

    pub async fn begin(self: &Arc<Self>, d: Draft, sync: bool) -> Open {
        let this = self.clone();
        tokio::task::spawn_blocking(move || this.begin_now(d, sync)).await.unwrap_or_else(|_| self.nothing())
    }

    /// For what is not recorded, to treat it like the rest.
    pub fn nothing(self: &Arc<Self>) -> Open {
        Open { audit: self.clone(), seq: None }
    }

    pub fn event_now(&self, d: Draft, outcome: Outcome) {
        let _ = self.append(Record { outcome: Some(outcome), ..Record::of(Kind::Event, d) }, false);
    }

    pub async fn event(self: &Arc<Self>, d: Draft, outcome: Outcome) {
        let this = self.clone();
        let _ = tokio::task::spawn_blocking(move || this.event_now(d, outcome)).await;
    }

    /// Whether there is room for one more record of this origin; if not, it is counted.
    pub fn allows(&self, origin: &str) -> bool {
        let mut all = self.buckets.lock().unwrap();
        let b = all.entry(origin.into()).or_insert_with(|| Bucket { left: BURST, at: Instant::now(), omitted: 0, told: 0 });
        b.left = (b.left + b.at.elapsed().as_secs_f64() / 60.0).min(BURST);
        b.at = Instant::now();
        if b.left < 1.0 {
            b.omitted += 1;
            return false;
        }
        b.left -= 1.0;
        true
    }

    /// One record when a console is opened and another when it is left, not one for each image.
    pub async fn watched(self: &Arc<Self>, d: Draft) {
        let key = format!("{} {:?} {:?} {:?} {:?}", d.action, d.actor, d.from, d.vm, d.fields);
        if let Some(l) = self.live.lock().unwrap().get_mut(&key) {
            l.last = now();
            return;
        }
        let entry = self.begin(d, false).await;
        // Two requests may have opened it at once: the first one stays.
        let mut live = self.live.lock().unwrap();
        live.entry(key).or_insert(Live { entry, first: now(), last: now() }).last = now();
    }

    pub fn end_watched(&self, idle: u64) {
        let over: Vec<_> = self.live.lock().unwrap().extract_if(|_, l| now().saturating_sub(l.last) >= idle).map(|(_, l)| l).collect();
        for l in over {
            let fields = Map::from_iter([("seconds".into(), (l.last - l.first).into())]);
            l.entry.finish_now(Outcome::Ok, None, None, fields);
        }
    }

    fn count_omitted(&self, every: u64) {
        let mut told = vec![];
        self.buckets.lock().unwrap().retain(|origin, b| {
            if b.omitted > 0 && now().saturating_sub(b.told) >= every {
                told.push((origin.clone(), std::mem::take(&mut b.omitted)));
                b.told = now();
            }
            b.omitted > 0 || b.left + b.at.elapsed().as_secs_f64() / 60.0 < BURST
        });
        for (origin, count) in told {
            let _ = self.append(Record::own("audit.omitted", json!({ "count": count, "origin": clean(&origin) })), false);
        }
    }

    /// What nobody waits for: once a second.
    fn tidy(&self) {
        self.end_watched(IDLE_SECS);
        self.count_omitted(COUNT_EVERY);
        let file = {
            let _alone = self.drive.lock().unwrap_or_else(|e| e.into_inner());
            let mut log = self.log();
            // Somebody took the file away, or writes on it too.
            let touched = log.current.as_ref().is_some_and(|c| c.path.metadata().map_or(true, |m| m.len() != c.size));
            let age = |c: &Current| now().saturating_sub(c.since);
            let stale = log.limits.days.is_some_and(|d| log.current.as_ref().is_some_and(|c| age(c) > d as u64 * 86400 / FILES));
            let done = (|| {
                ensure!(!touched, "something else changed its file");
                log.ready(&self.dir)?;
                if stale || log.full() { log.turn(&self.dir) } else { Ok(()) }
            })();
            if let Err(e) = done {
                log.failed(&e);
                // What somebody else did to it stays as it is, to be seen.
                if touched {
                    log.again = None;
                }
                return;
            }
            if !std::mem::take(&mut log.dirty) {
                return;
            }
            log.current.as_ref().map(|c| (c.paper.clone(), c.size, log.head.clone()))
        };
        let Some((paper, size, head)) = file else { return };
        if self.settle(&paper, size).is_err() {
            return;
        }
        self.keep_head(head, HEAD_EVERY);
    }

    /// Beside the log, to notice if its end is cut off while nobody looks.
    fn keep_head(&self, head: Head, every: Duration) {
        let due = {
            let mut log = self.log();
            let due = log.saved.0 == 0 || log.saved.1.elapsed() >= every;
            if due {
                log.saved = (head.seq, Instant::now());
            } else {
                log.dirty = true;
            }
            due
        };
        if due {
            let path = self.dir.join("head.json");
            let _ = write_atomic(&path, json!(head).to_string().as_bytes()).and_then(|()| Ok(like_parent(&path, 0o600)?));
        }
    }

    pub async fn tend(self: Arc<Self>) {
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let this = self.clone();
            let _ = tokio::task::spawn_blocking(move || this.tidy()).await;
        }
    }

    pub fn close(&self) {
        self.end_watched(0);
        self.count_omitted(0);
        let (file, head) = {
            let log = self.log();
            (log.current.as_ref().map(|c| (c.paper.clone(), c.size)), log.head.clone())
        };
        if file.is_some_and(|(paper, size)| self.settle(&paper, size).is_ok()) {
            self.keep_head(head, Duration::ZERO);
        }
    }

    /// Why it cannot be written, if it cannot.
    pub fn failing(&self) -> Option<String> {
        self.log().error.clone()
    }

    pub fn head(&self) -> Head {
        self.log().head.clone()
    }

    // ---- Reading ----

    /// From new to old, each action together with its result.
    pub fn read(&self, mut each: impl FnMut(Entry) -> ControlFlow<()>) -> anyhow::Result<()> {
        let (end, open) = {
            let log = self.log();
            (if log.head.seq == 0 { u64::MAX } else { log.head.seq }, log.open.clone())
        };
        let mut results: BTreeMap<u64, Record> = BTreeMap::new();
        for (_, path) in files(&self.dir)?.into_iter().rev() {
            let bytes = match std::fs::read(&path) {
                // Its turn to go came while reading the others.
                Err(e) if e.kind() == ErrorKind::NotFound => break,
                b => b?,
            };
            for (_, r) in bytes.rsplit(|b| *b == b'\n').filter_map(parse) {
                let entry = match (r.kind, r.of) {
                    (Kind::Result, Some(of)) => {
                        results.insert(of, r);
                        continue;
                    }
                    (Kind::Intent, _) if r.seq <= end => {
                        let result = results.remove(&r.seq);
                        let running = open.contains(&r.seq);
                        Entry::new(r, result, running)
                    }
                    (Kind::Event, _) if r.seq <= end => Entry::new(r, None, false),
                    _ => continue,
                };
                if each(entry).is_break() {
                    return Ok(());
                }
            }
        }
        Ok(())
    }
}

/// An action as it is shown.
#[derive(Clone, Debug, Serialize)]
pub struct Entry {
    pub id: u64,
    pub at: u64,
    pub ended: Option<u64>,
    pub action: String,
    pub actor: Option<Actor>,
    pub from: Option<String>,
    pub vm: Option<Machine>,
    pub fields: Map<String, Value>,
    /// `ok`, `refused`, `failed`, `running` or `unknown`.
    pub result: &'static str,
    pub code: Option<u16>,
    pub task: Option<u64>,
}

impl Entry {
    fn new(r: Record, result: Option<Record>, running: bool) -> Self {
        let mut fields = r.fields;
        let (outcome, code, task, ended) = match result {
            Some(e) => {
                fields.extend(e.fields);
                (e.outcome, e.code, e.task, Some(e.at))
            }
            None => (r.outcome, r.code, r.task, None),
        };
        let result = match outcome {
            Some(Outcome::Ok) => "ok",
            Some(Outcome::Refused) => "refused",
            Some(Outcome::Failed) => "failed",
            None if running => "running",
            None => "unknown",
        };
        Self { id: r.seq, at: r.at, ended, action: r.action, actor: r.actor, from: r.from, vm: r.vm, fields, result, code, task }
    }
}

// ---- What is being done now ----

/// Goes along with a request, and with the task it starts.
pub struct Doing {
    actor: Actor,
    from: Option<String>,
    entry: Mutex<Option<Open>>,
    /// Its tasks leave no record of their own.
    told: bool,
    notes: Mutex<Map<String, Value>>,
}

tokio::task_local! {
    static NOW: Arc<Doing>;
}

/// Adds to the result something only known at the end, like the number of a new machine.
pub fn note(key: &str, v: impl Into<Value>) {
    let v = plain(&v.into());
    let _ = NOW.try_with(|c| v.map(|v| c.notes.lock().unwrap().insert(key.into(), v)));
}

/// Whether something was noted in what is being done now.
pub(crate) fn noted(key: &str) -> bool {
    NOW.try_with(|c| c.notes.lock().unwrap().contains_key(key)).unwrap_or(false)
}

impl Doing {
    pub fn new(actor: Actor, from: Option<String>, entry: Option<Open>) -> Arc<Self> {
        Arc::new(Self { actor, from, entry: Mutex::new(entry), told: false, notes: Default::default() })
    }

    /// For the tasks of what already has its record.
    pub fn told() -> Arc<Self> {
        Arc::new(Self { actor: Actor::System, from: None, entry: Mutex::new(None), told: true, notes: Default::default() })
    }

    pub fn run<F: Future>(self: Arc<Self>, work: F) -> impl Future<Output = F::Output> {
        NOW.scope(self, Box::pin(work))
    }

    /// Unless a task took it, and then its result is the one that counts.
    pub async fn finish(&self, outcome: Option<Outcome>, code: u16) {
        let (entry, notes) = (self.entry.lock().unwrap().take(), self.notes.lock().unwrap().clone());
        if let Some(e) = entry {
            e.finish(outcome, Some(code), None, notes).await;
        }
    }
}

/// The record of a task: that of the request that starts it or, without one, its own.
pub struct Job {
    audit: Arc<Audit>,
    context: Arc<Doing>,
    entry: Mutex<Option<Open>>,
    draft: Option<Draft>,
}

impl Job {
    pub fn new(audit: &Arc<Audit>, action: &str, vm: Option<u32>) -> Arc<Self> {
        let context = NOW.try_with(Arc::clone).unwrap_or_else(|_| Doing::new(Actor::System, None, None));
        let entry = context.entry.lock().unwrap().take();
        let draft = (entry.is_none() && !context.told).then(|| Draft {
            from: context.from.clone(),
            vm: vm.map(|id| audit.machine(id)),
            ..Draft::new(actions::TASK, context.actor.clone()).field("task", action)
        });
        Arc::new(Self { audit: audit.clone(), context, entry: Mutex::new(entry), draft })
    }

    pub async fn run<F: Future>(self: Arc<Self>, work: F) -> F::Output {
        if let Some(d) = &self.draft {
            let entry = self.audit.begin(d.clone(), false).await;
            *self.entry.lock().unwrap() = Some(entry);
        }
        self.context.clone().run(work).await
    }

    pub fn noted(&self, key: &str) -> Option<Value> {
        self.context.notes.lock().unwrap().get(key).cloned()
    }

    pub async fn finish(&self, outcome: Outcome, code: Option<u16>, task: u64) {
        let (entry, notes) = (self.entry.lock().unwrap().take(), self.context.notes.lock().unwrap().clone());
        if let Some(e) = entry {
            e.finish(outcome, code, Some(task), notes).await;
        }
    }
}

#[cfg(test)]
mod tests;
