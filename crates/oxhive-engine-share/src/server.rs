// Spec: docs/engine-specs/virtio-9p.md
// Public: 9P2000, section 5 of the manual of Plan 9; the protocol 9P2000.L, documents of diod; numbers of the messages, crate p9 of ChromiumOS (BSD-3-Clause)
//! Who reads the messages of a guest and does what they say.
//!
//! - A message is read from a copy that nobody else has.
//! - What a guest has open is a value that is changed whole, by putting another one in its place: who began with one goes on with it.
//! - While something is moved nobody looks for anything by its name.
use crate::tree::{Change, Done, Errno, File, Files, Folder, New, Place, Stat, Time, Wanted, When, code, flag, kind};
use crate::wire::{Broken, Saying, Taking};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock, RwLockReadGuard};

mod unix;

/// The kinds of messages that are asked. Each answer is the next number.
pub mod ask {
    pub const STATFS: u8 = 8;
    pub const LOPEN: u8 = 12;
    pub const LCREATE: u8 = 14;
    pub const SYMLINK: u8 = 16;
    pub const MKNOD: u8 = 18;
    pub const RENAME: u8 = 20;
    pub const READLINK: u8 = 22;
    pub const GETATTR: u8 = 24;
    pub const SETATTR: u8 = 26;
    pub const XATTRWALK: u8 = 30;
    pub const XATTRCREATE: u8 = 32;
    pub const READDIR: u8 = 40;
    pub const FSYNC: u8 = 50;
    pub const LOCK: u8 = 52;
    pub const GETLOCK: u8 = 54;
    pub const LINK: u8 = 70;
    pub const MKDIR: u8 = 72;
    pub const RENAMEAT: u8 = 74;
    pub const UNLINKAT: u8 = 76;
    pub const VERSION: u8 = 100;
    pub const ATTACH: u8 = 104;
    pub const FLUSH: u8 = 108;
    pub const WALK: u8 = 110;
    pub const OPEN: u8 = 112;
    pub const CREATE: u8 = 114;
    pub const READ: u8 = 116;
    pub const WRITE: u8 = 118;
    pub const CLUNK: u8 = 120;
    pub const REMOVE: u8 = 122;
    pub const STAT: u8 = 124;
    pub const WSTAT: u8 = 126;
}
/// The answers of an error, in each of the two.
const NO: u8 = 7;
const NO_WITH_TEXT: u8 = 107;

/// The beginning of each message: its length, its kind and its mark.
pub const HEAD: usize = 7;
const LEAST: u32 = 4096;
/// The longest message: 1022 pages of 4 KiB.
pub const LONGEST: u32 = 1022 * 4096;
/// What is around the bytes of a read or a write, and the fixed part of an entry of a folder.
const AROUND: u32 = 24;
const NAMES: u16 = 16;
/// The most that an extended attribute may have.
const ATTRIBUTE: u64 = 1 << 16;
/// How many things a guest may have at once. A guest has one for each name that it remembers.
const FIDS: usize = 1 << 19;
/// The basic attributes, and the generation.
const BASIC: u64 = 0x7ff;
const GENERATION: u64 = 0x1000;
/// Of removing by name: it is a folder.
const FOLDER: u32 = 0x200;

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub read_only: bool,
    /// How many extended attributes may be open at once. 0 is as many as wanted.
    pub attributes: u32,
}
impl Default for Limits {
    fn default() -> Self {
        Limits { read_only: false, attributes: 1024 }
    }
}

/// Which of the protocols is spoken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Words {
    Unix,
    Linux,
}
#[derive(Clone, Copy, Debug)]
struct Agreed {
    words: Words,
    longest: u32,
}

/// One that counts while it is there.
struct Alive(Arc<AtomicU64>);
impl Drop for Alive {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

/// An attribute that is being written: it is set when it is let go.
struct Setting {
    name: Box<[u8]>,
    flags: u32,
    /// What there is, and how much of it was written.
    value: Mutex<(Vec<u8>, usize)>,
    _alive: Alive,
}

/// A folder that is open.
struct Listing {
    folder: Box<dyn Folder>,
    /// Where the next answer goes on, for who does not say it.
    next: Mutex<u64>,
}
impl Listing {
    fn new(folder: Box<dyn Folder>) -> Arc<Listing> {
        Arc::new(Listing { folder, next: Mutex::new(0) })
    }
    fn next(&self) -> MutexGuard<'_, u64> {
        lock(&self.next)
    }
}

#[derive(Clone)]
enum What {
    Closed,
    File(Arc<dyn File>),
    Folder(Arc<Listing>),
    Attribute(Arc<(Vec<u8>, Alive)>),
    Setting(Arc<Setting>),
}
/// What a number of the guest means.
struct Fid {
    place: Place,
    uid: u32,
    what: What,
}
impl Fid {
    fn is_closed(&self) -> bool {
        matches!(self.what, What::Closed)
    }
}

type Then = Box<dyn FnOnce() + Send>;
/// A request that has not ended.
struct Under {
    wanted: Wanted,
    /// What is done when it ends. `None` once it has.
    after: Mutex<Option<Vec<Then>>>,
}

/// What the guest gets.
#[derive(Debug, PartialEq, Eq)]
pub enum Reply {
    Bytes(Vec<u8>),
    /// It was cancelled: its room comes back empty.
    Nothing,
    /// The device stops.
    Broken,
}
pub type Say = Box<dyn FnOnce(Reply) + Send>;

/// Why a request has no good answer.
enum Stop {
    No(Errno),
    Broken,
}
impl From<Errno> for Stop {
    fn from(e: Errno) -> Stop {
        Stop::No(e)
    }
}
impl From<Broken> for Stop {
    fn from(_: Broken) -> Stop {
        Stop::Broken
    }
}
type Answer = Result<Saying, Stop>;

/// A message that has been taken, and has its place among the others.
pub struct Job {
    kind: u8,
    len: usize,
    room: usize,
    tag: u16,
    under: Arc<Under>,
}
impl Job {
    /// How many bytes come after its head.
    pub fn rest(&self) -> usize {
        self.len - HEAD
    }
    /// It says that another one is not wanted. It waits for that one, so it may not wait for its turn behind it.
    pub fn cancels(&self) -> bool {
        self.kind == ask::FLUSH
    }
    /// To say that nobody wants it any more, from another thread.
    pub fn end(&self) -> End {
        End(self.under.clone())
    }
}
pub struct End(Arc<Under>);
impl End {
    pub fn now(&self) {
        self.0.wanted.no_more();
    }
}
pub struct Server {
    files: Arc<dyn Files>,
    limits: Limits,
    agreed: Mutex<Agreed>,
    fids: Mutex<HashMap<u32, Arc<Fid>>>,
    moving: Arc<RwLock<()>>,
    under: Mutex<HashMap<u16, Arc<Under>>>,
    alive: Arc<AtomicU64>,
    /// What was already said to whoever looks after the machine. A guest does not fill anything with it.
    noted: Arc<Mutex<HashSet<&'static str>>>,
    tell: Arc<dyn Fn(&str) + Send + Sync>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The identifier of a file: its kind, its version and its number.
fn identifier(say: Saying, s: &Stat) -> Saying {
    let kind = match s.mode & kind::ALL {
        kind::FOLDER => 0x80,
        kind::LINK => 2,
        _ => 0,
    };
    say.u8(kind).u32(s.modified.0 as u32 ^ (s.size << 8) as u32).u64(s.id)
}
fn time(say: Saying, t: Time) -> Saying {
    say.u64(t.0).u64(t.1.into())
}

/// The name of something new.
fn new_name(at: &Place, name: &[u8]) -> Done<Place> {
    if name == b"." || name == b".." { Err(code::EEXIST) } else { at.with(name) }
}
/// Those of something that is moved.
fn moved_name(at: &Place, name: &[u8]) -> Done<Place> {
    if name == b"." || name == b".." { Err(code::EISDIR) } else { at.with(name) }
}

impl Server {
    /// `alive` counts the extended attributes that are open. `tell` is given what whoever looks after the machine should know, each thing once.
    pub fn new(files: Arc<dyn Files>, limits: Limits, alive: Arc<AtomicU64>, tell: Arc<dyn Fn(&str) + Send + Sync>) -> Server {
        Server {
            files,
            limits,
            agreed: Mutex::new(Agreed { words: Words::Linux, longest: LEAST }),
            fids: Mutex::default(),
            moving: Arc::default(),
            under: Mutex::default(),
            alive,
            noted: Arc::default(),
            tell,
        }
    }
    /// Whether the guest has something of the share.
    pub fn is_used(&self) -> bool {
        !lock(&self.fids).is_empty()
    }
    /// For a guest that begins again: it has nothing of before, and what is late of that one opens nothing in it. To let go of this one may take its time, because it closes its files.
    pub fn another(&self) -> Server {
        for u in lock(&self.under).values() {
            u.wanted.no_more();
        }
        Server {
            files: self.files.clone(),
            limits: self.limits,
            agreed: Mutex::new(Agreed { words: Words::Linux, longest: LEAST }),
            fids: Mutex::default(),
            moving: self.moving.clone(),
            under: Mutex::default(),
            alive: self.alive.clone(),
            noted: self.noted.clone(),
            tell: self.tell.clone(),
        }
    }
    fn forget_all(&self) {
        // They go without the lock: to close a file may take its time.
        let all = std::mem::take(&mut *lock(&self.fids));
        drop(all);
    }
    fn note(&self, what: &'static str, text: &str) {
        if lock(&self.noted).insert(what) {
            (self.tell)(text);
        }
    }

    /// Takes a message by its head. It is called in the order in which they came, so that one that cancels another finds it, and does not wait. `sent` is how many bytes there are with the head, and
    /// `room` those that there are for the answer. After it comes `run`, or `leave`.
    pub fn begin(&self, head: &[u8; HEAD], sent: usize, room: usize) -> Result<Job, Broken> {
        let mut m = Taking(head);
        let (len, kind, tag) = (m.u32()? as usize, m.u8()?, m.u16()?);
        // None is longer than that, whatever was agreed.
        if room < HEAD || len < HEAD || len > sent || len > LONGEST as usize {
            return Err(Broken);
        }
        let under = Arc::new(Under { wanted: Wanted::default(), after: Mutex::new(Some(Vec::new())) });
        lock(&self.under).insert(tag, under.clone());
        Ok(Job { kind, len, room, tag, under })
    }
    /// It is not done, and has no answer.
    pub fn leave(&self, job: &Job) {
        self.ended(job);
    }
    /// Does it, in the thread of whoever calls, with what comes after its head, and says its answer: now, or when that of the one that it cancels has been said.
    pub fn run(self: &Arc<Self>, job: Job, body: &[u8], say: Say) {
        if job.cancels() {
            return self.cancel(job, body, say);
        }
        let reply = if job.under.wanted.is() {
            match self.does(job.kind, Taking(body), &job) {
                Err(Stop::Broken) => Reply::Broken,
                Err(Stop::No(code::EINTR)) if !job.under.wanted.is() => Reply::Nothing,
                Err(Stop::No(e)) => self.reply(&job, Err(e)),
                Ok(s) => self.reply(&job, Ok(s)),
            }
        } else {
            Reply::Nothing
        };
        say(reply);
        self.ended(&job);
    }
    fn cancel(self: &Arc<Self>, job: Job, body: &[u8], say: Say) {
        let Ok(other) = Taking(body).u16() else {
            say(Reply::Broken);
            return self.ended(&job);
        };
        let other = lock(&self.under).get(&other).cloned();
        let itself = other.as_ref().is_some_and(|o| Arc::ptr_eq(o, &job.under));
        if itself {
            self.note("itself", "the guest sent a self-referencing 9P flush request");
        }
        let reply = self.reply(&job, Ok(Saying::default()));
        let this = self.clone();
        let then = move || {
            say(reply);
            this.ended(&job);
        };
        if let Some(other) = other.filter(|_| !itself) {
            other.wanted.no_more();
            if let Some(after) = &mut *lock(&other.after) {
                return after.push(Box::new(then));
            }
        }
        then();
    }
    fn ended(&self, job: &Job) {
        {
            let mut all = lock(&self.under);
            if all.get(&job.tag).is_some_and(|u| Arc::ptr_eq(u, &job.under)) {
                all.remove(&job.tag);
            }
        }
        let after = lock(&job.under.after).take();
        for then in after.into_iter().flatten() {
            then();
        }
    }
    fn reply(&self, job: &Job, what: Result<Saying, Errno>) -> Reply {
        let (kind, body) = match what {
            Ok(s) => (job.kind.wrapping_add(1), s.0),
            Err(e) if lock(&self.agreed).words == Words::Linux => (NO, Saying::default().u32(e.0).0),
            Err(e) => {
                let text = std::io::Error::from_raw_os_error(e.0 as i32).to_string();
                let text = text.split(" (os error").next().unwrap_or_default();
                (NO_WITH_TEXT, Saying::default().text(text.as_bytes()).u32(e.0).0)
            }
        };
        let len = HEAD + body.len();
        if len > job.room {
            return Reply::Broken;
        }
        let mut all = Vec::with_capacity(len);
        all.extend((len as u32).to_le_bytes());
        all.push(kind);
        all.extend(job.tag.to_le_bytes());
        all.extend(body);
        Reply::Bytes(all)
    }

    // ---------------------------------------------------------------- the numbers of the guest

    fn fid(&self, n: u32, or: Errno) -> Done<Arc<Fid>> {
        lock(&self.fids).get(&n).cloned().ok_or(or)
    }
    fn is_taken(&self, n: u32) -> bool {
        lock(&self.fids).contains_key(&n)
    }
    fn put(&self, n: u32, fid: Fid) -> Done<()> {
        let mut all = lock(&self.fids);
        if all.contains_key(&n) {
            return Err(code::EINVAL);
        }
        if all.len() >= FIDS {
            return Err(code::ENFILE);
        }
        all.insert(n, Arc::new(fid));
        Ok(())
    }
    /// One that was closed is something else from now on.
    fn turn(&self, n: u32, to: impl FnOnce(&Fid) -> Fid) -> Done<()> {
        let mut all = lock(&self.fids);
        let fid = all.get_mut(&n).ok_or(code::EBADF)?;
        if !fid.is_closed() {
            return Err(code::EINVAL);
        }
        *fid = Arc::new(to(fid));
        Ok(())
    }
    /// Nothing is moved while this is held.
    fn still(&self) -> RwLockReadGuard<'_, ()> {
        self.moving.read().unwrap_or_else(PoisonError::into_inner)
    }
    /// One more extended attribute.
    fn alive(&self) -> Done<Alive> {
        let before = self.alive.fetch_add(1, Ordering::Relaxed);
        // If it is one too many, it goes when this returns.
        let one = Alive(self.alive.clone());
        if self.limits.attributes != 0 && before >= self.limits.attributes.into() {
            self.note("attributes", "9pfs: xattr_fid_count limit exceeded (configurable by option 'max_xattr').");
            return Err(code::ENOSPC);
        }
        Ok(one)
    }

    // ---------------------------------------------------------------- what is asked

    fn does(&self, what: u8, m: Taking<'_>, job: &Job) -> Answer {
        let agreed = *lock(&self.agreed);
        let changes = matches!(
            what,
            ask::LCREATE | ask::SYMLINK | ask::MKNOD | ask::RENAME | ask::SETATTR | ask::XATTRCREATE | ask::LINK | ask::MKDIR | ask::RENAMEAT | ask::UNLINKAT | ask::WRITE | ask::REMOVE | ask::CREATE | ask::WSTAT
        );
        if changes && self.limits.read_only {
            return Err(code::EROFS.into());
        }
        match what {
            ask::VERSION => self.version(m),
            ask::ATTACH => self.attach(m),
            ask::WALK => self.walk(m),
            ask::CLUNK => self.clunk(m),
            ask::OPEN => self.open_one(m, agreed),
            ask::CREATE => self.create_one(m, agreed),
            ask::STAT => self.stat_one(m),
            ask::WSTAT => self.change_one(m),
            ask::LOPEN => self.open(m, agreed),
            ask::LCREATE => self.create(m, agreed),
            ask::READ => self.read(m, agreed, job.room),
            ask::WRITE => self.write(m, &job.under.wanted),
            ask::READDIR => self.list(m, agreed, job.room),
            ask::GETATTR => self.attributes(m),
            ask::SETATTR => self.change(m),
            ask::STATFS => self.space(m, agreed),
            ask::FSYNC => self.sync(m),
            ask::LOCK | ask::GETLOCK => self.locks(what, m),
            ask::SYMLINK | ask::MKNOD | ask::MKDIR => self.make(what, m),
            ask::LINK => self.name_too(m),
            ask::READLINK => self.target(m),
            ask::RENAME | ask::RENAMEAT => self.rename(what, m),
            ask::REMOVE => self.remove(m),
            ask::UNLINKAT => self.remove_name(m),
            ask::XATTRWALK => self.attribute(m),
            ask::XATTRCREATE => self.new_attribute(m),
            _ => Err(code::EOPNOTSUPP.into()),
        }
    }

    fn version(&self, mut m: Taking<'_>) -> Answer {
        let (wanted, name) = (m.u32()?, m.text()?);
        self.forget_all();
        let longest = wanted.min(LONGEST);
        let words = match name {
            b"9P2000.u" => Words::Unix,
            b"9P2000.L" => Words::Linux,
            _ => return Ok(Saying::default().u32(longest).text(b"unknown")),
        };
        if wanted < LEAST {
            self.note("small", "9pfs: Client requested msize < minimum msize (4096) supported by this server.");
            return Err(code::EMSGSIZE.into());
        }
        if longest < wanted {
            self.note("large", &format!("9p: client msize capped to {longest} (transport limit)"));
        }
        if longest <= 8192 {
            let text = "9p: degraded performance: a reasonable high msize should be chosen on client/guest side (chosen msize is <= 8192). See https://wiki.qemu.org/Documentation/9psetup#msize for details.";
            self.note("slow", text);
        }
        *lock(&self.agreed) = Agreed { words, longest };
        Ok(Saying::default().u32(longest).text(name))
    }
    fn attach(&self, mut m: Taking<'_>) -> Answer {
        let (n, _, _, _, uid) = (m.u32()?, m.u32()?, m.text()?, m.text()?, m.u32()?);
        let stat = self.files.stat(&Place::root())?;
        self.put(n, Fid { place: Place::root(), uid, what: What::Closed })?;
        Ok(identifier(Saying::default(), &stat))
    }
    fn walk(&self, mut m: Taking<'_>) -> Answer {
        let (n, new, count) = (m.u32()?, m.u32()?, m.u16()?);
        if count > NAMES {
            return Err(code::EINVAL.into());
        }
        let names = (0..count).map(|_| m.text()).collect::<Result<Vec<_>, _>>()?;
        let _still = self.still();
        let from = self.fid(n, code::ENOENT)?;
        if n == new && !from.is_closed() || n != new && self.is_taken(new) {
            return Err(code::EINVAL.into());
        }
        let (mut at, mut got) = (from.place.clone(), Vec::new());
        for name in &names {
            let next = match *name {
                b".." => Ok(at.up()),
                b"." => Ok(at.clone()),
                name => at.with(name),
            };
            match next.and_then(|next| Ok((self.files.stat(&next)?, next))) {
                Ok((stat, next)) => {
                    got.push(stat);
                    at = next;
                }
                // Only the first one is an error. After it, the guest sees how far it came.
                Err(e) if got.is_empty() => return Err(e.into()),
                Err(_) => break,
            }
        }
        if got.len() == names.len() {
            let fid = Fid { place: at, uid: from.uid, what: What::Closed };
            if n == new { self.turn(n, |_| fid)? } else { self.put(new, fid)? }
        }
        Ok(got.iter().fold(Saying::default().u16(got.len() as u16), identifier))
    }
    fn clunk(&self, mut m: Taking<'_>) -> Answer {
        let n = m.u32()?;
        let _still = self.still();
        let fid = lock(&self.fids).remove(&n).ok_or(code::ENOENT)?;
        if let What::Setting(s) = &fid.what {
            let value = lock(&s.value);
            if value.1 != value.0.len() {
                return Err(code::EINVAL.into());
            }
            if value.0.is_empty() {
                self.files.remove_attribute(&fid.place, &s.name)?;
            } else {
                self.files.set_attribute(&fid.place, &s.name, &value.0, s.flags)?;
            }
        }
        Ok(Saying::default())
    }

    /// How much is asked for at once best: whole blocks that fit in a message.
    fn unit(stat: &Stat, agreed: Agreed) -> u32 {
        let most = agreed.longest - AROUND;
        let block = stat.block.max(1);
        if block > most { most } else { most / block * block }
    }
    fn open(&self, mut m: Taking<'_>, agreed: Agreed) -> Answer {
        let (n, flags) = (m.u32()?, m.u32()?);
        self.open_as(n, flags, agreed)
    }
    fn open_as(&self, n: u32, flags: u32, agreed: Agreed) -> Answer {
        let _still = self.still();
        let fid = self.fid(n, code::ENOENT)?;
        if !fid.is_closed() {
            return Err(code::EINVAL.into());
        }
        let stat = self.files.stat(&fid.place)?;
        let (what, unit) = if stat.is_folder() {
            (What::Folder(Listing::new(self.files.open_folder(&fid.place)?)), 0)
        } else {
            if self.limits.read_only && flags & (flag::HOW | flag::APPEND | flag::EMPTY) != 0 {
                return Err(code::EROFS.into());
            }
            let flags = flags & !(flag::DIRECT | flag::NO_TERMINAL | flag::TELL | flag::CREATE);
            (What::File(self.files.open(&fid.place, flags)?.into()), Self::unit(&stat, agreed))
        };
        self.turn(n, |old| Fid { place: old.place.clone(), uid: old.uid, what })?;
        Ok(identifier(Saying::default(), &stat).u32(unit))
    }
    fn create(&self, mut m: Taking<'_>, agreed: Agreed) -> Answer {
        let (n, name, flags, mode, gid) = (m.u32()?, m.text()?, m.u32()?, m.u32()?, m.u32()?);
        let _still = self.still();
        let fid = self.fid(n, code::ENOENT)?;
        let place = new_name(&fid.place, name)?;
        if !fid.is_closed() {
            return Err(code::EINVAL.into());
        }
        let flags = flags & !(flag::DIRECT | flag::NO_TERMINAL | flag::TELL);
        let file = self.files.make_file(&place, flags, &New { mode: mode & 0o7777, uid: fid.uid, gid })?;
        let stat = file.stat()?;
        self.turn(n, |old| Fid { place, uid: old.uid, what: What::File(file.into()) })?;
        Ok(identifier(Saying::default(), &stat).u32(Self::unit(&stat, agreed)))
    }

    fn read(&self, mut m: Taking<'_>, agreed: Agreed, room: usize) -> Answer {
        let (n, at, count) = (m.u32()?, m.u64()?, m.u32()?);
        let fid = self.fid(n, code::EINVAL)?;
        let most = (count.min(agreed.longest - HEAD as u32 - 4) as usize).min(room.saturating_sub(HEAD + 4));
        // How many there are goes before them.
        let mut all = vec![0; 4];
        match &fid.what {
            What::File(f) => {
                all.resize(4 + most, 0);
                let got = f.read(at, &mut all[4..])?;
                all.truncate(4 + got);
            }
            What::Attribute(a) => {
                let from = usize::try_from(at).unwrap_or(usize::MAX).min(a.0.len());
                all.extend(a.0[from..].iter().take(most));
            }
            What::Folder(f) if agreed.words == Words::Unix => all.extend(self.read_folder(&fid, f, at, most)?),
            What::Folder(_) => return Err(code::EOPNOTSUPP.into()),
            What::Closed | What::Setting(_) => return Err(code::EINVAL.into()),
        }
        let len = (all.len() - 4) as u32;
        all[..4].copy_from_slice(&len.to_le_bytes());
        Ok(Saying(all))
    }
    fn write(&self, mut m: Taking<'_>, wanted: &Wanted) -> Answer {
        let (n, at, count) = (m.u32()?, m.u64()?, m.u32()?);
        let bytes = m.bytes(count as usize)?;
        let fid = self.fid(n, code::EINVAL)?;
        let done = match &fid.what {
            What::File(f) => f.write(at, bytes, wanted)?,
            What::Setting(s) => {
                let mut value = lock(&s.value);
                let from = usize::try_from(at).map_err(|_| code::ENOSPC)?;
                let to = from.checked_add(bytes.len()).filter(|to| *to <= value.0.len()).ok_or(code::ENOSPC)?;
                value.0[from..to].copy_from_slice(bytes);
                value.1 = value.1.saturating_add(bytes.len());
                bytes.len()
            }
            _ => return Err(code::EINVAL.into()),
        };
        Ok(Saying::default().u32(done as u32))
    }
    fn list(&self, mut m: Taking<'_>, agreed: Agreed, room: usize) -> Answer {
        let (n, from, count) = (m.u32()?, m.u64()?, m.u32()?);
        if agreed.words != Words::Linux {
            return Err(code::EOPNOTSUPP.into());
        }
        let most = agreed.longest - HEAD as u32 - 4;
        if count > most {
            self.note("list", "9p: bad client: T_readdir with count > msize - 11");
        }
        let most = (count.min(most) as usize).min(room.saturating_sub(HEAD + 4));
        let fid = self.fid(n, code::EINVAL)?;
        let folder = match &fid.what {
            What::Folder(f) => &f.folder,
            What::Closed => return Err(code::EINVAL.into()),
            _ => {
                self.note("not a folder", "9p: bad client: T_readdir on non-directory stream");
                return Err(code::ENOTDIR.into());
            }
        };
        let mut all = Saying::default();
        folder.list(from, &mut |e| {
            if all.0.len() + AROUND as usize + e.name.len() > most {
                return false;
            }
            let kind = match e.kind {
                4 => 0x80,
                10 => 2,
                _ => 0,
            };
            all = std::mem::take(&mut all).u8(kind).u32(0).u64(e.id).u64(e.at).u8(e.kind).text(e.name);
            true
        })?;
        Ok(Saying::default().u32(all.0.len() as u32).bytes(&all.0))
    }

    fn attributes(&self, mut m: Taking<'_>) -> Answer {
        let (n, wanted) = (m.u32()?, m.u64()?);
        let _still = self.still();
        let fid = self.fid(n, code::ENOENT)?;
        // By what is open, that is there although its name is not any more.
        let s = if let What::File(f) = &fid.what { f.stat()? } else { self.files.stat(&fid.place)? };
        let generation = if wanted & GENERATION != 0 { self.files.generation(&fid.place) } else { None };
        let valid = BASIC | if generation.is_some() { GENERATION } else { 0 };
        let say = identifier(Saying::default().u64(valid), &s).u32(s.mode).u32(s.uid).u32(s.gid).u64(s.links).u64(s.rdev).u64(s.size).u64(s.block.into()).u64(s.blocks);
        let say = [s.accessed, s.modified, s.changed, (0, 0)].into_iter().fold(say, time);
        Ok(say.u64(generation.unwrap_or(0)).u64(0))
    }
    fn change(&self, mut m: Taking<'_>) -> Answer {
        let (n, valid, mode, uid, gid, size) = (m.u32()?, m.u32()?, m.u32()?, m.u32()?, m.u32()?, m.u64()?);
        let is = |bit: u32| valid & bit != 0;
        let mut when = |now: u32, given: u32| -> Result<Option<When>, Stop> {
            let (s, ns) = (m.u64()?, m.u64()?);
            if !is(now) {
                return Ok(None);
            }
            if !is(given) {
                return Ok(Some(When::Now));
            }
            let ns = u32::try_from(ns).ok().filter(|n| *n < 1_000_000_000).ok_or(code::EINVAL)?;
            Ok(Some(When::At((s, ns))))
        };
        let (accessed, modified) = (when(0x10, 0x80)?, when(0x20, 0x100)?);
        let _still = self.still();
        let fid = self.fid(n, code::EINVAL)?;
        let mut what = Change { mode: is(1).then_some(mode & 0o7777), accessed, modified, uid: is(2).then_some(uid), gid: is(4).then_some(gid), touched: false, size: is(8).then_some(size) };
        what.touched = is(0x40) && what == Change::default();
        if let What::File(f) = &fid.what { f.change(&what)? } else { self.files.change(&fid.place, &what)? }
        Ok(Saying::default())
    }
    fn space(&self, mut m: Taking<'_>, agreed: Agreed) -> Answer {
        let n = m.u32()?;
        let _still = self.still();
        let s = self.files.space(&self.fid(n, code::ENOENT)?.place)?;
        let times = ((agreed.longest - AROUND) / s.block.max(1)).max(1);
        let less = |n: u64| n / u64::from(times);
        let say = Saying::default().u32(s.kind).u32(s.block.saturating_mul(times)).u64(less(s.blocks)).u64(less(s.free)).u64(less(s.left));
        Ok(say.u64(s.files).u64(s.files_free).u64(s.id).u32(s.longest))
    }
    fn sync(&self, mut m: Taking<'_>) -> Answer {
        let n = m.u32()?;
        // The first ones that spoke it did not say this.
        let only_data = m.u32().unwrap_or(0) != 0;
        match &self.fid(n, code::ENOENT)?.what {
            What::File(f) => f.sync(only_data)?,
            What::Folder(f) => f.folder.sync(only_data)?,
            _ => return Err(code::EBADF.into()),
        }
        Ok(Saying::default())
    }
    /// They are always free, and always given: they are only of this guest, that looks after its own.
    fn locks(&self, what: u8, mut m: Taking<'_>) -> Answer {
        let (n, _) = (m.u32()?, m.u8()?);
        let flags = if what == ask::LOCK { m.u32()? } else { 0 };
        let (start, len, who, name) = (m.u64()?, m.u64()?, m.u32()?, m.text()?);
        let fid = self.fid(n, code::ENOENT)?;
        if flags & !1 != 0 {
            return Err(code::EINVAL.into());
        }
        if !matches!(fid.what, What::File(_) | What::Folder(_)) {
            return Err(code::EBADF.into());
        }
        Ok(if what == ask::LOCK { Saying::default().u8(0) } else { Saying::default().u8(2).u64(start).u64(len).u32(who).text(name) })
    }

    fn make(&self, what: u8, mut m: Taking<'_>) -> Answer {
        let (n, name) = (m.u32()?, m.text()?);
        let into = |or: Errno| -> Done<(Place, u32)> {
            let fid = self.fid(n, or)?;
            Ok((new_name(&fid.place, name)?, fid.uid))
        };
        let _still = self.still();
        let at = match what {
            ask::SYMLINK => {
                let (target, gid) = (m.text()?, m.u32()?);
                let (at, uid) = into(code::EINVAL)?;
                self.files.make_link(&at, target, &New { mode: 0o777, uid, gid })?;
                at
            }
            ask::MKNOD => {
                let (mode, major, minor, gid) = (m.u32()?, m.u32()?, m.u32()?, m.u32()?);
                let (at, uid) = into(code::ENOENT)?;
                self.files.make_node(&at, (major, minor), &New { mode, uid, gid })?;
                at
            }
            _ => {
                let (mode, gid) = (m.u32()?, m.u32()?);
                let (at, uid) = into(code::ENOENT)?;
                self.files.make_folder(&at, &New { mode: mode & 0o7777, uid, gid })?;
                at
            }
        };
        Ok(identifier(Saying::default(), &self.files.stat(&at)?))
    }
    fn name_too(&self, mut m: Taking<'_>) -> Answer {
        let (n, old, name) = (m.u32()?, m.u32()?, m.text()?);
        let _still = self.still();
        let (into, old) = (self.fid(n, code::ENOENT)?, self.fid(old, code::ENOENT)?);
        self.files.name_too(&old.place, &new_name(&into.place, name)?)?;
        Ok(Saying::default())
    }
    fn target(&self, mut m: Taking<'_>) -> Answer {
        let n = m.u32()?;
        let _still = self.still();
        Ok(Saying::default().text(&self.files.target(&self.fid(n, code::ENOENT)?.place)?))
    }
    fn rename(&self, what: u8, mut m: Taking<'_>) -> Answer {
        let n = m.u32()?;
        let old = if what == ask::RENAMEAT { Some(m.text()?) } else { None };
        let (to, name) = (m.u32()?, m.text()?);
        self.moves(|| {
            let (from, to) = (self.fid(n, code::ENOENT)?, self.fid(to, code::ENOENT)?);
            let from = match old {
                Some(old) => moved_name(&from.place, old)?,
                None => from.place.clone(),
            };
            Ok((from, moved_name(&to.place, name)?))
        })?;
        Ok(Saying::default())
    }
    /// From where to where is found with nobody else at it.
    fn moves(&self, which: impl FnOnce() -> Done<(Place, Place)>) -> Done<()> {
        let _alone = self.moving.write().unwrap_or_else(PoisonError::into_inner);
        let (from, to) = which()?;
        if from.is_root() {
            return Err(code::EBUSY);
        }
        self.files.rename(&from, &to)?;
        // All that the guest has of it goes with it.
        for fid in lock(&self.fids).values_mut() {
            if let Some(Ok(place)) = fid.place.moved(&from, &to) {
                *fid = Arc::new(Fid { place, uid: fid.uid, what: fid.what.clone() });
            }
        }
        Ok(())
    }
    /// Its number goes always, also if it cannot be done.
    fn remove(&self, mut m: Taking<'_>) -> Answer {
        let n = m.u32()?;
        let _still = self.still();
        let fid = lock(&self.fids).remove(&n).ok_or(code::EINVAL)?;
        if fid.place.is_root() {
            return Err(code::EBUSY.into());
        }
        self.files.remove(&fid.place, self.files.stat(&fid.place)?.is_folder())?;
        Ok(Saying::default())
    }
    fn remove_name(&self, mut m: Taking<'_>) -> Answer {
        let (n, name, flags) = (m.u32()?, m.text()?, m.u32()?);
        let _still = self.still();
        let into = self.fid(n, code::EINVAL)?;
        if flags & !FOLDER != 0 || name == b"." {
            return Err(code::EINVAL.into());
        }
        if name == b".." {
            return Err(code::ENOTEMPTY.into());
        }
        self.files.remove(&into.place.with(name)?, flags & FOLDER != 0)?;
        Ok(Saying::default())
    }

    fn attribute(&self, mut m: Taking<'_>) -> Answer {
        let (n, new, name) = (m.u32()?, m.u32()?, m.text()?);
        let _still = self.still();
        let fid = self.fid(n, code::ENOENT)?;
        if self.is_taken(new) {
            return Err(code::EINVAL.into());
        }
        let alive = self.alive()?;
        let value = if name.is_empty() { self.files.attributes(&fid.place)? } else { self.files.attribute(&fid.place, name)? };
        let len = value.len() as u64;
        self.put(new, Fid { place: fid.place.clone(), uid: fid.uid, what: What::Attribute(Arc::new((value, alive))) })?;
        Ok(Saying::default().u64(len))
    }
    fn new_attribute(&self, mut m: Taking<'_>) -> Answer {
        let (n, name, size, flags) = (m.u32()?, m.text()?, m.u64()?, m.u32()?);
        if flags & !3 != 0 {
            return Err(code::EINVAL.into());
        }
        if size > ATTRIBUTE {
            return Err(code::E2BIG.into());
        }
        let _still = self.still();
        if !self.fid(n, code::EINVAL)?.is_closed() {
            return Err(code::EINVAL.into());
        }
        let setting = Setting { name: name.into(), flags, value: Mutex::new((vec![0; size as usize], 0)), _alive: self.alive()? };
        self.turn(n, |old| Fid { place: old.place.clone(), uid: old.uid, what: What::Setting(Arc::new(setting)) })?;
        Ok(Saying::default())
    }
}
