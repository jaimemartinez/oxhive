//! The service of a node: the locations it belongs to, their disks, who may use each one and how
//! it is doing. Any node of a location can serve any of its disks, but only one at a time.

use crate::BLOCK;
use crate::api::{Ask, Disk, DiskState, FORMAT, Fault, Member, NodeState, PoolState, Rules, Safety, Share, Spot, needs_witness};
use crate::engine::Format;
use crate::export::{Export, Finish, Outcome, SHARDS, Served, shard_blocks, volume};
use crate::keeper::{Job, Keeper, READING, now};
use crate::link::{Attend, Call, Lines, Link, Links, News, Reply};
use crate::node::Identity;
use crate::notes::{Note, Notes, valid};
use crate::proto::{Lease, NodeId, Request, Response, Transport, left_complete, nonce_of, slot_of};
use crate::writer::{Config, EPOCH_STEP, another_had_it, granted_to, Error, Health, Status, Throttle, Writer};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// How long a disk stays taken with nobody using it.
const LINGER: Duration = Duration::from_secs(5);
/// How long a machine that is starting has to connect.
const STARTING: Duration = Duration::from_secs(60);
/// How long a machine can be on its way.
const FOLLOW: Duration = Duration::from_secs(24 * 3600);
/// How long to insist on taking a disk from nodes that answer late.
const BUSY: Duration = Duration::from_secs(20);
const NEWS: Duration = Duration::from_secs(2);
/// How long one that leaves insists on telling the others which disks were deleted. Longer than a connection takes to be given up.
const HAND_OVER: Duration = Duration::from_secs(20);
/// News older than this say nothing.
const STALE: Duration = Duration::from_secs(8);
/// A disk that could not be completed is tried again after this at most, or when a node comes back.
const AGAIN: Duration = Duration::from_secs(120);
/// How often the space that a disk in use takes is asked, and for how long an answer is worth something.
const COUNT: Duration = Duration::from_secs(20);
const COUNTED: Duration = Duration::from_secs(60);
/// How long a repair is left to the node that used the disk last, there or not: its machine may be coming
/// back, as after an update, and would find that another node has taken it.
const ITS_TURN: Duration = Duration::from_secs(120);
/// How long nobody takes a disk that is about to be deleted, if whoever asked for that does not say how it ended. It is deleted
/// in half of that or not at all.
const HELD: Duration = Duration::from_secs(30);
/// After this service starts, how long a machine that was using a disk may take to come back for it.
const COMING_BACK: u64 = 30;
const MAX_DISKS: usize = 2000;
const MAX_SIZE: u64 = 64 << 10;

#[derive(Clone, Debug)]
pub struct Options {
    pub data: PathBuf,
    /// Deadline of each operation with the replicas, and when to insist.
    pub timeout: Duration,
    pub retry: Duration,
    /// Bytes per second of repairs and of scrub.
    pub repair: u64,
    pub scrub: u64,
}

impl Options {
    pub fn new(data: PathBuf) -> Self {
        Self { data, timeout: Duration::from_secs(5), retry: Duration::from_millis(250), repair: 100 << 20, scrub: 8 << 20 }
    }
}

struct Location {
    share: Share,
    me: Option<NodeId>,
    keeper: Option<Arc<Keeper>>,
    links: Links,
    /// To whom each link goes, to notice changes.
    goes: BTreeMap<NodeId, (String, String)>,
    news: BTreeMap<NodeId, (Instant, News)>,
}

/// A machine that may come back for its disk after this service restarts.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Session {
    disk: u64,
    name: String,
    /// The epoch with which this node had it, and that of the last attempt to take it, which may have ended
    /// halfway: see `still_its`.
    before: u64,
    after: u64,
}

/// What this node does with a disk.
#[derive(Default)]
struct Using {
    /// The last epoch with which this node tried to take it, whatever the others remember.
    granted: u64,
    export: Option<Arc<Export>>,
    connections: BTreeMap<u64, Hang>,
    /// Those that only read what another node is using.
    guests: BTreeMap<u64, Hang>,
    /// Kept for a machine that is starting.
    until: Option<Instant>,
    idle: Option<Instant>,
    /// Most blocks seen missing, and since when, to tell the progress.
    behind: Option<(Instant, usize)>,
    /// What it took, in bytes, since somebody here uses it, and when that was asked.
    counted: Option<(Instant, u64)>,
    /// Voters that answered in the last attempt to complete it.
    tried: Option<(Instant, BTreeSet<NodeId>)>,
    /// Since when it is another node's turn to complete it, and whose.
    turn: Option<(Instant, BTreeSet<NodeId>)>,
    /// Times in a row that it was closed without being complete.
    failed: u32,
    /// What is in use has stopped because something was forgotten, and that is written down.
    stopped: bool,
    /// It is a machine that has it, or had it since it was taken.
    machine: bool,
}

impl Using {
    /// By a machine or a tool, or kept for one that is starting.
    fn is_used(&self) -> bool {
        !self.connections.is_empty() || self.until.is_some_and(|t| t > Instant::now())
    }
}

type Hang = Box<dyn Fn() + Send>;

/// What is asked to a node to know whether it keeps `replica::HISTORY`. No note can have this name.
const HISTORY_KEPT: &str = "?history";

pub struct Daemon {
    /// The second in which it started.
    since: u64,
    opt: Options,
    me: Arc<Identity>,
    rt: tokio::runtime::Handle,
    locations: Mutex<BTreeMap<String, Location>>,
    disks: Mutex<BTreeMap<u64, Disk>>,
    using: Mutex<BTreeMap<u64, Arc<Mutex<Using>>>>,
    sessions: Mutex<Vec<Session>>,
    looks: Mutex<BTreeMap<u64, DiskState>>,
    repair: Arc<Throttle>,
    scrub: Arc<AtomicU64>,
    /// To tell the others at once.
    changed: AtomicBool,
    next: AtomicU64,
    /// Machines that are on their way here, by disk and session.
    following: Mutex<BTreeMap<(u64, String), Instant>>,
    /// One note at a time.
    writing: Mutex<()>,
    /// What is in memory reaches the disk in order: an older list never replaces a newer one.
    saving: Mutex<()>,
    /// Why the other nodes cannot reach this one.
    deaf: Mutex<Option<String>>,
    /// In each location, the nodes of a version that does not keep which uses a disk has had: see `replica::HISTORY`.
    old: Mutex<BTreeMap<String, BTreeSet<NodeId>>>,
    /// The disks that another node, or this one, is about to delete, by who asked for it, and until when nobody takes them.
    held: Mutex<BTreeMap<(u64, NodeId), Instant>>,
    /// The disks that this service is taking right now only to complete them.
    repairing: Mutex<BTreeSet<u64>>,
    /// Nobody else uses this data folder while it is open.
    _alone: std::fs::File,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Written whole or not at all, and on disk when it returns.
pub fn save(path: &Path, v: &impl Serialize) -> io::Result<()> {
    use std::io::Write;
    let tmp = path.with_extension("tmp");
    let mut f = std::fs::File::create(&tmp)?;
    f.write_all(&serde_json::to_vec_pretty(v)?)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, path)?;
    #[cfg(unix)]
    std::fs::File::open(path.parent().expect("it is in a folder"))?.sync_all()?;
    Ok(())
}

/// What is in a file, with the version of how it is written.
#[derive(Serialize, Deserialize)]
struct Written<T> {
    format: u32,
    all: T,
}

fn load<T: DeserializeOwned + Default>(path: &Path) -> io::Result<T> {
    let read = |b: &[u8]| {
        let v: Written<serde_json::Value> = serde_json::from_slice(b)?;
        if v.format > FORMAT {
            return Err(serde::de::Error::custom("it is of a newer version of Oxhive"));
        }
        serde_json::from_value(v.all)
    };
    match std::fs::read(path) {
        // Going on without it would forget disks: better to stop and say so.
        Ok(b) => read(&b).map_err(|e| io::Error::other(format!("cannot use the file {}: {e}", path.display()))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(e),
    }
}

/// Blocks of each question to the node that uses a disk.
const PIECE: usize = 256;

/// A disk that another node is using, for a machine that comes from there.
struct Follower {
    disk: Disk,
    from: Arc<Link>,
}

impl Served for Follower {
    fn blocks(&self) -> u64 {
        self.disk.blocks()
    }

    fn read(&self, block: u64, count: usize, finish: Finish) {
        let (disk, from) = (self.disk.id, self.from.clone());
        std::thread::spawn(move || {
            let mut out = Vec::with_capacity(count * BLOCK);
            for at in (0..count).step_by(PIECE) {
                let n = PIECE.min(count - at);
                match from.call(Call::Read { disk, block: block + at as u64, count: n as u32 }, Duration::from_secs(6)) {
                    Some(Reply::Data(d)) if d.len() == n * BLOCK => out.extend(d),
                    // It asks again, perhaps when the disk is already here.
                    _ => {
                        std::thread::sleep(Duration::from_millis(200));
                        return finish(Outcome::Gone, vec![]);
                    }
                }
            }
            finish(Outcome::Done, out);
        });
    }

    fn write(&self, _: u64, _: &[u8], finish: Finish) {
        later(finish);
    }

    fn zero(&self, _: u64, _: u64, finish: Finish) {
        later(finish);
    }
}

/// Not until the disk is taken: when the connection ends, it is asked again.
fn later(finish: Finish) {
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        finish(Outcome::Gone, vec![]);
    });
}

/// The longest rehearsal of a change of node.
const REHEARSAL: Duration = Duration::from_secs(10);
const REHEARSAL_FILE: &str = "rehearsal-";

/// The node whose machine had a disk last, with the epoch of the disk.
fn owner_note(disk: u64) -> String {
    format!("disk-{disk:012x}")
}

/// Why a disk is stopped until a person decides, or that they decided to go on, and in which epoch.
/// What proves it is only seen while nobody else takes the disk.
fn stop_note(disk: u64) -> String {
    format!("stop-{disk:012x}")
}

/// How many blocks of a disk were put aside.
fn aside_note(disk: u64) -> String {
    format!("aside-{disk:012x}")
}

/// Pieces of what was put aside that are read at once.
pub const PIECES: usize = 64;

const FORGIVEN: &str = "forgiven ";

/// Who asks for a disk.
#[derive(Clone, Copy)]
enum Who<'a> {
    /// A tool of this node.
    Tool,
    /// A machine that had it already.
    Back(&'a str),
    /// The manager, for a machine about to start.
    Start { session: &'a str, guard: Option<u64>, force: bool },
    /// This service, to complete it.
    Repair,
}

/// What a voter says of the parts of a disk.
type Seen = BTreeMap<NodeId, Vec<Peeked>>;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Peeked {
    promised: u64,
    nonce: u64,
    guard: u64,
    sealed: u64,
    healthy: bool,
    lost: u64,
    stored: u64,
}

impl Session {
    /// Before asking for it with this epoch.
    fn asks(&mut self, epoch: u64) {
        self.after = epoch;
    }

    /// It has it, whole.
    fn has(&mut self, epoch: u64) {
        self.before = epoch;
    }

    /// What the writer has to refuse to take over: see `writer::Config::since`.
    fn since(&self) -> Option<u64> {
        Some(self.before).filter(|s| *s < self.after)
    }
}

/// Whether no other node has had the disk since. Only a seal says that somebody had it: an attempt that ended
/// halfway leaves higher epochs, and neither hides the one that did have it nor takes it from anybody.
fn still_its(s: &Session, seen: &Seen, me: NodeId) -> bool {
    (0..SHARDS as usize).all(|i| seen.values().any(|p| floor(p[i].promised) >= s.before) && !seen.values().any(|p| another_had_it(p[i].sealed, s.before, me)))
}

/// Bytes in the fullest of these copies. One that is behind may have less than the disk, so it does not count.
fn stored_in(seen: &Seen, whole: impl Fn(&NodeId) -> bool) -> Option<u64> {
    seen.iter().filter(|(n, _)| whole(n)).map(|(_, p)| p.iter().map(|p| p.stored).sum()).max()
}

/// Who had each part last, which is not whoever asked for it last.
fn last_users(seen: &Seen) -> BTreeSet<NodeId> {
    (0..SHARDS as usize).filter_map(|i| seen.values().map(|p| p[i].sealed).max().filter(|s| *s > 0)).map(granted_to).collect()
}

/// The other nodes that may be using it. An epoch that is not the highest one counts if nobody has sealed the
/// disk since: the one above may be of an attempt that ended halfway.
fn users(seen: &Seen, me: NodeId) -> BTreeSet<NodeId> {
    let part = |i: usize| {
        let sealed = seen.values().map(|p| floor(p[i].sealed)).max().unwrap_or(0);
        seen.values().filter(move |p| p[i].promised >= sealed).map(move |p| slot_of(p[i].nonce))
    };
    (0..SHARDS as usize).flat_map(part).filter(|s| *s != 0 && *s != me).collect()
}

/// `2026-01-31 08:05 UTC`. The page puts it in the time of whoever reads it.
fn utc(secs: u64) -> String {
    // The day from those since 1970 (Howard Hinnant's algorithm).
    let z = secs / 86400 + 719_468;
    let (era, doe) = (z / 146_097, z % 146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (day, month) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    format!("{:04}-{month:02}-{day:02} {:02}:{:02} UTC", yoe + era * 400 + u64::from(month <= 2), secs / 3600 % 24, secs / 60 % 60)
}

fn floor(epoch: u64) -> u64 {
    epoch - epoch % EPOCH_STEP
}

/// The epoch for the node `me`, always above `last`. If those at hand have forgotten the last one, counting
/// would grant the same number again, and what two writers did under it could not be told apart. So it
/// takes the clock, and ends in the slot of the node: two of them never get the same one. That there is
/// one writer depends on neither.
fn after(last: u64, now: u64, me: NodeId) -> u64 {
    // A clock gone mad leaves room for as many as anybody can open.
    let n = (last / EPOCH_STEP + 1).max(now.min(1 << 38) << 8);
    (n + ((me as u64).wrapping_sub(n) & 0xff)) * EPOCH_STEP
}

/// Why a disk could not be taken, and whether it was only that the nodes took too long or that another one was faster.
struct Refused {
    slow: bool,
    fenced: bool,
    words: String,
}

impl From<&str> for Refused {
    fn from(words: &str) -> Self {
        words.to_string().into()
    }
}

impl From<String> for Refused {
    fn from(words: String) -> Self {
        Self { slow: false, fenced: false, words }
    }
}

/// Why a disk is not deleted.
enum Kept {
    /// Another node has it.
    Used(String),
    /// It is not known, or not yet: it can be tried again.
    Unsure(String),
}

impl From<String> for Kept {
    fn from(why: String) -> Self {
        Self::Unsure(why)
    }
}

impl Daemon {
    pub fn start(opt: Options) -> io::Result<Arc<Self>> {
        let dir = opt.data.join("store");
        std::fs::create_dir_all(&dir)?;
        let alone = std::fs::File::options().create(true).truncate(false).write(true).open(dir.join("lock"))?;
        // The one before may be ending.
        let deadline = Instant::now() + Duration::from_secs(10);
        while alone.try_lock().is_err() {
            if Instant::now() > deadline {
                return Err(io::Error::other("another oxhive-store uses this data folder"));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        // Of those that were cut.
        for f in std::fs::read_dir(&dir)?.flatten().filter(|f| f.file_name().to_string_lossy().starts_with(REHEARSAL_FILE)) {
            let _ = std::fs::remove_file(f.path());
        }
        let me = Identity::load(&opt.data)?;
        let shares: Vec<Share> = load(&dir.join("pools.json"))?;
        let disks: Vec<Disk> = load(&dir.join("disks.json"))?;
        let d = Arc::new(Self {
            since: now(),
            me,
            rt: tokio::runtime::Handle::current(),
            locations: Default::default(),
            disks: Mutex::new(disks.into_iter().map(|d| (d.id, d)).collect()),
            using: Default::default(),
            sessions: Mutex::new(load(&dir.join("sessions.json"))?),
            looks: Default::default(),
            repair: Throttle::new(opt.repair),
            scrub: Arc::new(AtomicU64::new(opt.scrub)),
            changed: AtomicBool::new(true),
            next: AtomicU64::new(1),
            deaf: Default::default(),
            old: Default::default(),
            held: Default::default(),
            repairing: Default::default(),
            following: Default::default(),
            writing: Default::default(),
            saving: Default::default(),
            _alone: alone,
            opt,
        });
        for s in shares {
            d.enter(s);
        }
        let ids: Vec<u64> = lock(&d.disks).values().filter(|d| !d.deleted).map(|d| d.id).collect();
        ids.into_iter().for_each(|id| d.listen(id));
        let weak = Arc::downgrade(&d);
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(Duration::from_secs(20));
                let Some(d) = weak.upgrade() else { return };
                d.spread();
            }
        });
        let weak = Arc::downgrade(&d);
        std::thread::spawn(move || {
            while let Some(d) = weak.upgrade() {
                d.ask_versions();
                drop(d);
                std::thread::sleep(Duration::from_secs(5));
            }
        });
        let weak = Arc::downgrade(&d);
        std::thread::spawn(move || {
            while let Some(d) = weak.upgrade() {
                d.count();
                drop(d);
                std::thread::sleep(Duration::from_secs(1));
            }
        });
        let weak = Arc::downgrade(&d);
        std::thread::spawn(move || {
            let mut told = Instant::now();
            while let Some(d) = weak.upgrade() {
                d.look_after();
                let changed = d.changed.swap(false, Ordering::AcqRel);
                if changed || told.elapsed() >= NEWS {
                    told = Instant::now();
                    d.tell_all(changed);
                }
                drop(d);
                std::thread::sleep(Duration::from_millis(500));
            }
        });
        Ok(d)
    }

    /// Listens for the other nodes as soon as there is a location: until then nothing is open.
    pub async fn hear(self: Arc<Self>, at: std::net::SocketAddr, ready: impl FnOnce(std::net::SocketAddr)) {
        loop {
            if !lock(&self.locations).is_empty() {
                match tokio::net::TcpListener::bind(at).await {
                    Ok(l) => {
                        *lock(&self.deaf) = None;
                        ready(l.local_addr().unwrap_or(at));
                        let _ = crate::link::serve(l, self.identity(), self.clone()).await;
                        return;
                    }
                    Err(e) => *lock(&self.deaf) = Some(format!("cannot listen for the others at {at}: {e}")),
                }
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }

    pub fn identity(&self) -> Arc<Identity> {
        self.me.clone()
    }

    fn file(&self, name: &str) -> PathBuf {
        self.opt.data.join("store").join(name)
    }

    fn folder(share: &Share) -> PathBuf {
        share.folder.join(format!("oxhive-store-{}", share.pool.id))
    }

    // ---- Locations ----

    /// Puts a location to work, or changes one that already does.
    fn enter(self: &Arc<Self>, share: Share) {
        let mut all = lock(&self.locations);
        let mine = share.pool.members.iter().find(|m| m.fingerprint == self.me.fingerprint);
        let l = all.entry(share.pool.id.clone()).or_insert_with(|| {
            let keeper = mine.map(|_| Keeper::start(Self::folder(&share), share.capacity_mib << 20, self.scrub.clone()));
            Location { share: share.clone(), me: None, keeper, links: Default::default(), goes: Default::default(), news: Default::default() }
        });
        l.me = mine.map(|m| m.slot);
        let want: BTreeMap<NodeId, (String, String)> = if mine.is_none() { BTreeMap::new() } else { share.pool.members.iter().filter(|m| m.fingerprint != self.me.fingerprint).map(|m| (m.slot, (m.address.clone(), m.fingerprint.clone()))).collect() };
        let mut links = l.links.write().unwrap_or_else(PoisonError::into_inner);
        links.retain(|slot, link| {
            let same = want.get(slot) == l.goes.get(slot);
            if !same {
                link.close();
            }
            same
        });
        let _here = self.rt.enter();
        for (slot, (address, peer)) in &want {
            if !links.contains_key(slot) {
                l.news.remove(slot);
                links.insert(*slot, Link::open(*slot, address.clone(), peer.clone(), share.pool.id.clone(), self.me.clone(), self.clone()));
            }
        }
        drop(links);
        l.goes = want;
        l.share = share;
    }

    fn save_locations(&self) -> Result<(), String> {
        self.write_locations(&lock(&self.saving), None)
    }

    fn write_locations(&self, _one: &MutexGuard<()>, new: Option<&Share>) -> Result<(), String> {
        let mut all: Vec<Share> = lock(&self.locations).values().map(|l| l.share.clone()).collect();
        if let Some(s) = new {
            all.retain(|o| o.pool.id != s.pool.id);
            all.push(s.clone());
        }
        save(&self.file("pools.json"), &Written { format: FORMAT, all: &all }).map_err(|e| format!("cannot write down the locations: {e}"))
    }

    fn join(self: &Arc<Self>, share: Share) -> Result<(), String> {
        share.pool.check()?;
        let Some(me) = share.pool.members.iter().find(|m| m.fingerprint == self.me.fingerprint) else { return Err("this node is not one of those of the location".into()) };
        if let Some(m) = share.pool.members.iter().find(|m| m.fingerprint != self.me.fingerprint && !self.me.trusts(&m.fingerprint)) {
            return Err(format!("this node is not paired with {}: every node of a replicated location has to be paired with all the others", m.name));
        }
        let old = {
            let all = lock(&self.locations);
            if all.values().any(|l| l.share.pool.name == share.pool.name && l.share.pool.id != share.pool.id) {
                return Err(format!("there is already a replicated location called {}", share.pool.name));
            }
            all.get(&share.pool.id).map(|l| l.share.clone())
        };
        match &old {
            Some(old) if old.pool.rev > share.pool.rev => return Err("the location has changed meanwhile: look at it again".into()),
            Some(old) if old.folder != share.folder => return Err("the folder of a node cannot be changed: replace the node instead".into()),
            Some(_) => {}
            None => {
                if !share.folder.is_absolute() || !share.folder.is_dir() {
                    return Err(format!("the folder {} does not exist on {}", share.folder.display(), me.name));
                }
                if share.capacity_mib < 1024 {
                    return Err("a node has to provide at least 1 GiB".into());
                }
                Keeper::format(&Self::folder(&share), if me.replaced { Format::Replacement } else { Format::New })?;
            }
        }
        if old.is_some_and(|o| o.capacity_mib != share.capacity_mib) {
            // The thread that owns the data only reads it when it starts.
            return Err("the capacity of a node cannot be changed while it works".into());
        }
        // Written down first: once its folder is in use it cannot be made again, and if the power went in between,
        // this node could never be part of it.
        let one = lock(&self.saving);
        self.write_locations(&one, Some(&share))?;
        self.enter(share);
        drop(one);
        self.changed.store(true, Ordering::Release);
        Ok(())
    }

    fn leave(&self, pool: &str) -> Result<(), String> {
        let mut told = BTreeSet::new();
        let mut all = loop {
            let all = lock(&self.locations);
            let l = all.get(pool).ok_or("there is no such location")?;
            if let Some(me) = l.me
                && let Some(d) = lock(&self.disks).values().find(|d| d.pool == pool && !d.deleted && d.voters().any(|s| s == me))
            {
                return Err(format!("this node still has a part in the disk {}", d.label));
            }
            let gone: Vec<Disk> = lock(&self.disks).values().filter(|d| d.pool == pool && d.deleted && !told.contains(&d.id)).cloned().collect();
            if gone.is_empty() {
                break all;
            }
            drop(all);
            self.hand_over(pool, &gone)?;
            told.extend(gone.iter().map(|d| d.id));
        };
        let l = all.remove(pool).expect("it was there");
        l.links.write().unwrap_or_else(PoisonError::into_inner).values().for_each(|l| l.close());
        drop(all);
        lock(&self.disks).retain(|_, d| d.pool != pool);
        self.save_disks(&lock(&self.saving))?;
        self.save_locations()?;
        // One that is still a member and has forgotten them would count as one that never had any.
        self.notes(pool).forget();
        Ok(())
    }

    /// Before this node forgets which disks were deleted, another one has to know it: if only this one did, the rest would keep
    /// them for ever, and could not delete them either, because the node that had them last would not answer any more. With nobody
    /// there to be told, it leaves all the same: the others may have left before, or be lost.
    fn hand_over(&self, pool: &str, gone: &[Disk]) -> Result<(), String> {
        let deadline = Instant::now() + HAND_OVER;
        loop {
            let links: Vec<Arc<Link>> = lock(&self.locations).get(pool).map(|l| l.links.read().unwrap_or_else(PoisonError::into_inner).values().cloned().collect()).unwrap_or_default();
            let there: Vec<&Arc<Link>> = links.iter().filter(|l| l.connected()).collect();
            if there.is_empty() && !links.iter().any(|l| l.connecting()) {
                return Ok(());
            }
            let knows = &|l: &Link| gone.iter().all(|d| l.call(Call::Keep(d.clone()), Duration::from_secs(5)) == Some(Reply::Yes));
            let known = std::thread::scope(|t| {
                let asked: Vec<_> = there.iter().map(|&l| t.spawn(move || knows(l))).collect();
                // All of them, though one is enough: it is the one that tells the rest.
                asked.into_iter().filter_map(|a| a.join().ok()).filter(|knows| *knows).count() > 0
            });
            if known {
                return Ok(());
            }
            // One that has just left still seems to be there for a moment.
            if Instant::now() >= deadline {
                return Err(format!("{} did not confirm which disks were deleted, and would keep them: try again", self.names(pool, there.iter().map(|l| l.slot))));
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    fn name(&self, pool: &str, slot: NodeId) -> String {
        lock(&self.locations).get(pool).and_then(|l| l.share.pool.members.iter().find(|m| m.slot == slot)).map_or_else(|| format!("node {slot}"), |m| m.name.clone())
    }

    fn names(&self, pool: &str, slots: impl IntoIterator<Item = NodeId>) -> String {
        slots.into_iter().map(|s| self.name(pool, s)).collect::<Vec<_>>().join(", ")
    }

    fn lines(&self, pool: &str) -> Result<(NodeId, Lines), String> {
        let all = lock(&self.locations);
        let l = all.get(pool).ok_or("its location is not on this node")?;
        let me = l.me.ok_or("this node was replaced by another one in that location")?;
        Ok((me, Lines::new(me, l.keeper.clone(), l.links.clone())))
    }

    fn link(&self, pool: &str, slot: NodeId) -> Option<Arc<Link>> {
        lock(&self.locations).get(pool)?.links.read().unwrap_or_else(PoisonError::into_inner).get(&slot).cloned()
    }

    fn connected(&self, pool: &str) -> BTreeSet<NodeId> {
        let all = lock(&self.locations);
        let Some(l) = all.get(pool) else { return BTreeSet::new() };
        l.links.read().unwrap_or_else(PoisonError::into_inner).values().filter(|l| l.connected()).map(|l| l.slot).chain(l.me).collect()
    }

    // ---- What there is ----

    fn save_disks(&self, _one: &MutexGuard<()>) -> Result<(), String> {
        let all: Vec<Disk> = lock(&self.disks).values().cloned().collect();
        save(&self.file("disks.json"), &Written { format: FORMAT, all: &all }).map_err(|e| format!("cannot write down the disks: {e}"))
    }

    fn disk(&self, id: u64) -> Result<Disk, String> {
        lock(&self.disks).get(&id).filter(|d| !d.deleted).cloned().ok_or_else(|| "there is no such replicated disk".into())
    }

    /// Learns of disks that others created or deleted.
    fn learn(self: &Arc<Self>, pool: &str, news: Vec<Disk>) -> Result<(), String> {
        let (mut fresh, mut gone, mut before) = (Vec::new(), Vec::new(), Vec::new());
        let one = lock(&self.saving);
        {
            let mut all = lock(&self.disks);
            for d in news.into_iter().filter(|d| d.pool == pool && d.id < 1 << 48 && d.format <= FORMAT) {
                match all.get(&d.id) {
                    Some(old) if old.deleted || !d.deleted || old.pool != d.pool => continue,
                    _ => {}
                }
                if d.deleted { gone.push(d.id) } else { fresh.push(d.id) }
                before.push((d.id, all.insert(d.id, d)));
            }
        }
        if fresh.is_empty() && gone.is_empty() {
            return Ok(());
        }
        if let Err(e) = self.save_disks(&one) {
            // As if it had not been heard, so that it is tried again.
            let mut all = lock(&self.disks);
            for (id, old) in before {
                match old {
                    Some(d) => all.insert(id, d),
                    None => all.remove(&id),
                };
            }
            return Err(e);
        }
        drop(one);
        fresh.into_iter().for_each(|id| self.listen(id));
        gone.into_iter().for_each(|id| self.forget(pool, id));
        Ok(())
    }

    /// Of a disk that has been deleted.
    fn forget(&self, pool: &str, id: u64) {
        if let Some(d) = lock(&self.disks).get(&id) {
            let _ = std::fs::remove_file(self.opt.data.join(d.socket()));
        }
        if let Some(u) = lock(&self.using).remove(&id) {
            let mut u = lock(&u);
            if let Some(e) = u.export.take() {
                e.close();
            }
            u.connections.values().for_each(|hang| hang());
        }
        lock(&self.looks).remove(&id);
        self.notes(pool).remove(&owner_note(id));
        self.notes(pool).remove(&stop_note(id));
        self.notes(pool).remove(&aside_note(id));
        if let Some(k) = lock(&self.locations).get(pool).and_then(|l| l.keeper.clone()) {
            k.send(Job::Drop((0..SHARDS).map(|s| volume(id, s)).collect()));
        }
    }

    fn create(self: &Arc<Self>, pool: &str, label: String, size_gib: u64, copies: u32, failures: u32) -> Result<Disk, String> {
        let witness = needs_witness(copies, failures)?;
        if size_gib == 0 || size_gib > MAX_SIZE {
            return Err(format!("a replicated disk has between 1 and {MAX_SIZE} GiB"));
        }
        if label.len() > 200 {
            return Err("the name is too long".into());
        }
        if lock(&self.disks).values().filter(|d| !d.deleted).count() >= MAX_DISKS {
            return Err(format!("there are already {MAX_DISKS} replicated disks"));
        }
        let (me, here) = (self.lines(pool)?.0, self.connected(pool));
        // It may have just joined.
        let starting = || lock(&self.locations).get(pool).and_then(|l| l.keeper.clone()).is_some_and(|k| k.facts().total == 0 && k.facts().problem.is_some_and(|p| p.contains("still")));
        let deadline = Instant::now() + Duration::from_secs(5);
        while starting() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        let (nodes, witness) = {
            let all = lock(&self.locations);
            let l = all.get(pool).ok_or("there is no such location")?;
            let room = |m: &Member| -> Option<u64> {
                if m.slot == me {
                    let f = l.keeper.as_ref()?.facts();
                    return f.problem.is_none().then_some(f.free);
                }
                l.news.get(&m.slot).filter(|n| here.contains(&m.slot) && n.0.elapsed() < STALE && n.1.problem.is_none()).map(|n| n.1.free)
            };
            let mut keep: Vec<(bool, u64, NodeId)> = l.share.pool.members.iter().filter(|m| !m.witness).filter_map(|m| Some((m.slot == me, room(m)?, m.slot))).collect();
            // One copy stays here, where the machine is most likely to run, and the others where there is more room.
            keep.sort_unstable_by(|a, b| b.cmp(a));
            if keep.len() < copies as usize {
                return Err(format!("{copies} copies need as many nodes that keep data, and only {} can be used now", keep.len()));
            }
            // Each one in another place while there are any left.
            let place = |slot: NodeId| l.share.pool.members.iter().find(|m| m.slot == slot).map(|m| m.place.as_str()).filter(|p| !p.is_empty());
            let mut nodes: Vec<NodeId> = Vec::new();
            while nodes.len() < copies as usize {
                let apart = |s: NodeId| place(s).is_none_or(|p| !nodes.iter().any(|n| place(*n) == Some(p)));
                let next = keep.iter().position(|k| apart(k.2)).unwrap_or(0);
                nodes.push(keep.remove(next).2);
            }
            let free = |m: &&Member| !nodes.contains(&m.slot) && room(m).is_some();
            let vote = l.share.pool.members.iter().filter(free).max_by_key(|m| (m.place.is_empty() || !nodes.iter().any(|n| place(*n) == Some(&m.place)), m.witness)).map(|m| m.slot);
            if witness && vote.is_none() {
                return Err(format!("{copies} copies that go on after losing {failures} need one more node, which only votes: without it, two groups of nodes that stop seeing each other could not know which one has to go on"));
            }
            (nodes, vote.filter(|_| witness))
        };
        let id = loop {
            let id = crate::random().map_err(|e| e.to_string())? >> 16;
            if id != 0 && !lock(&self.disks).contains_key(&id) {
                break id;
            }
        };
        let disk = Disk { format: FORMAT, id, pool: pool.into(), label, size_gib, rules: Rules { copies, failures }, at: Spot { nodes, witness }, created: now(), deleted: false };
        self.learn(pool, vec![disk.clone()])?;
        // Enough of them have to know it to find it if this node is lost right now.
        let missing: Vec<NodeId> = disk.voters().filter(|s| *s != me && self.link(pool, *s).and_then(|l| l.call(Call::Keep(disk.clone()), Duration::from_secs(5))) != Some(Reply::Yes)).collect();
        if !missing.is_empty() {
            // Nobody else has been told its number yet, so nobody can be using it.
            self.learn(pool, vec![Disk { deleted: true, ..disk }])?;
            self.changed.store(true, Ordering::Release);
            return Err(format!("{} did not confirm the new disk", self.names(pool, missing)));
        }
        self.changed.store(true, Ordering::Release);
        Ok(disk)
    }

    /// A node may still have an old description of a machine that another one runs now, and a machine
    /// that is off uses nothing: who had the disk last says whose it is.
    ///
    /// RULE: it is only deleted if everybody who may have it says that they do not. Those are the one whose machine had it last, by its
    /// note, and the ones that the voters know: whoever has it, a machine or a tool, was promised it by more than half of them before
    /// writing or reading anything, and the note comes later. Not to answer, or not to be able to say it, is not a no. What any other node does
    /// not say means nothing: without that promise it cannot have the disk.
    ///
    /// Somebody could take it after saying no. So they are asked again, and from that answer on they let nobody take it (`Call::Hold`); then the
    /// voters are asked again, in case somebody else did meanwhile; and only then is it marked. What is left is a node that does not hear this
    /// one and takes it after that: it is as if it had an old list, and the voters refuse the disk as soon as they know that it was deleted.
    fn delete(self: &Arc<Self>, id: u64, mine: bool) -> Result<bool, String> {
        let disk = self.disk(id)?;
        if self.in_use(id) {
            return Err("the disk is in use on this node".into());
        }
        let me = self.lines(&disk.pool)?.0;
        let owner = self.get(&disk.pool, &owner_note(id))?.and_then(|n| n.text.parse::<NodeId>().ok()).filter(|o| *o != me);
        if mine && owner.is_some() {
            return Ok(false);
        }
        let seen = self.peek(&disk, Duration::from_secs(3))?;
        self.enough(&disk, &seen)?;
        let may: BTreeSet<NodeId> = users(&seen, me).into_iter().chain(owner).collect();
        let free = self.nobody_has(&disk, &may, &Call::InUse(id)).and_then(|()| {
            let asked = Instant::now();
            match self.hold(id, me, me, true) {
                Reply::No => {}
                Reply::Failed(why) => return Err(Kept::Unsure(why)),
                _ => return Err(Kept::Unsure("the disk is in use on this node".into())),
            }
            self.nobody_has(&disk, &may, &Call::Hold { disk: id, on: true })?;
            let seen = self.peek(&disk, Duration::from_secs(3))?;
            self.enough(&disk, &seen)?;
            if let Some(n) = users(&seen, me).difference(&may).next() {
                return Err(Kept::Used(format!("{} has just taken the disk", self.name(&disk.pool, *n))));
            }
            if asked.elapsed() > HELD / 2 { Err(Kept::Unsure("the other nodes took too long to answer: try again".into())) } else { Ok(()) }
        });
        let done = match free {
            Ok(()) => self.learn(&disk.pool.clone(), vec![Disk { deleted: true, ..disk.clone() }]).map(|()| true),
            // It is not of the machine that is deleted. If that is not known, whoever asked tries again.
            Err(Kept::Used(why)) if mine => {
                eprintln!("Disk {id:012x}: it is not deleted with its machine: {why}");
                Ok(false)
            }
            Err(Kept::Used(why) | Kept::Unsure(why)) => Err(why),
        };
        if done == Ok(true) {
            self.changed.store(true, Ordering::Release);
            return done;
        }
        self.hold(id, me, me, false);
        let d = self.clone();
        std::thread::spawn(move || d.ask_all(&disk.pool, &Call::Hold { disk: id, on: false }));
        done
    }

    /// Asks every node whether somebody there has this disk. Each of `may` has to say that nobody does.
    fn nobody_has(&self, disk: &Disk, may: &BTreeSet<NodeId>, call: &Call) -> Result<(), Kept> {
        let said: BTreeMap<NodeId, Reply> = self.ask_all(&disk.pool, call).into_iter().collect();
        if let Some((n, _)) = said.iter().find(|(_, r)| **r == Reply::Yes) {
            return Err(Kept::Used(format!("the disk is in use on {}", self.name(&disk.pool, *n))));
        }
        for n in may {
            let had = || format!("a machine of {} had the disk last, and that node", self.name(&disk.pool, *n));
            match said.get(n) {
                Some(Reply::No) => {}
                Some(Reply::Failed(why)) => return Err(format!("{} cannot say whether it still has it: {why}", had()).into()),
                _ => return Err(format!("{} does not answer: it may still be running there", had()).into()),
            }
        }
        Ok(())
    }

    /// `by`: who is about to delete it. `No` if nobody has it here, and then nobody takes it until that one says so or `HELD` passes.
    fn hold(&self, id: u64, me: NodeId, by: NodeId, on: bool) -> Reply {
        if !on {
            lock(&self.held).remove(&(id, by));
            return Reply::Yes;
        }
        let using = self.using(id);
        let deadline = Instant::now() + Duration::from_secs(2);
        // Whoever is taking it keeps it taken until it has it or not.
        while Instant::now() < deadline {
            let Ok(u) = using.try_lock() else {
                std::thread::sleep(Duration::from_millis(20));
                continue;
            };
            if u.is_used() {
                return Reply::Yes;
            }
            // Its QEMU tries again every few seconds. This node knows its own machines without that.
            if by != me && now() < self.since + COMING_BACK && lock(&self.sessions).iter().any(|s| s.disk == id) {
                return Reply::Failed("its service has just started, and a machine may be coming back for the disk. Try again in a minute".into());
            }
            let mut held = lock(&self.held);
            held.retain(|_, until| *until > Instant::now());
            held.insert((id, by), Instant::now() + HELD);
            return Reply::No;
        }
        if lock(&self.repairing).contains(&id) { Reply::Failed("it is being completed there. Try again in a minute".into()) } else { Reply::Yes }
    }

    fn is_held(&self, id: u64) -> bool {
        lock(&self.held).iter().any(|((d, _), until)| *d == id && *until > Instant::now())
    }

    // ---- Taking a disk ----

    /// Asks each voter about each part, for as long as it takes or `limit`.
    fn peek(&self, disk: &Disk, limit: Duration) -> Result<Seen, String> {
        let (_, mut net) = self.lines(&disk.pool)?;
        let voters: Vec<NodeId> = disk.voters().filter(|s| net.reachable(*s)).collect();
        for s in 0..SHARDS {
            for v in &voters {
                net.send(*v, s + 1, Lease { vol: volume(disk.id, s), epoch: 0, nonce: 0 }, Request::Peek);
            }
        }
        let mut got: BTreeMap<NodeId, BTreeMap<u64, Peeked>> = BTreeMap::new();
        let mut left = voters.len() as u64 * SHARDS;
        let deadline = Instant::now() + limit;
        while left > 0 {
            let Some((n, id, r)) = net.recv(deadline.saturating_duration_since(Instant::now()).max(Duration::from_millis(1))) else {
                if Instant::now() >= deadline {
                    break;
                }
                continue;
            };
            left -= 1;
            if let Response::Peeked { promised, nonce, guard, sealed, healthy, lost, stored } = r {
                got.entry(n).or_default().insert(id, Peeked { promised, nonce, guard, sealed, healthy, lost, stored });
            }
        }
        Ok(got.into_iter().filter(|(_, p)| p.len() as u64 == SHARDS).map(|(n, p)| (n, p.into_values().collect())).collect())
    }

    /// The latest that is known of who has each part: epoch and `nonce`.
    fn holders(seen: &Seen) -> Vec<(u64, u64)> {
        (0..SHARDS as usize).map(|s| seen.values().map(|p| (p[s].promised, p[s].nonce)).max().unwrap_or_default()).collect()
    }

    fn enough(&self, disk: &Disk, seen: &Seen) -> Result<(), String> {
        let total = disk.voters().count();
        if seen.len() > total / 2 {
            return Ok(());
        }
        let away: Vec<NodeId> = disk.voters().filter(|v| !seen.contains_key(v)).collect();
        Err(format!("only {} of the {total} nodes of the disk answer and more than half are needed; missing: {}", seen.len(), self.names(&disk.pool, away)))
    }

    /// Whether another node is using it. An error if that cannot be known.
    fn used_elsewhere(&self, disk: &Disk, seen: &Seen, me: NodeId) -> Result<(), String> {
        for slot in users(seen, me) {
            let name = self.name(&disk.pool, slot);
            match self.link(&disk.pool, slot).and_then(|l| l.call(Call::InUse(disk.id), Duration::from_secs(3))) {
                Some(Reply::No) => {}
                Some(_) => return Err(format!("the disk is in use on {name}")),
                None => return Err(format!("the disk was in use on {name}, which does not answer: its machine may still be running there")),
            }
        }
        Ok(())
    }

    fn can_open(&self, id: u64, guard: Option<u64>) -> Result<(), String> {
        let disk = self.disk(id)?;
        let me = self.lines(&disk.pool)?.0;
        self.stopped(&disk)?;
        let seen = self.peek(&disk, Duration::from_secs(3))?;
        self.enough(&disk, &seen)?;
        for s in 0..SHARDS as usize {
            let last = seen.values().map(|p| p[s].sealed).max().unwrap_or(0);
            if !seen.iter().any(|(n, p)| disk.at.nodes.contains(n) && p[s].sealed == last && p[s].healthy) && last > 0 {
                return Err("the nodes with the latest data are away; those at hand are out of date".into());
            }
            if let Some(g) = seen.values().map(|p| p[s].guard).max().filter(|g| guard.is_some_and(|mine| mine < *g)) {
                return Err(format!("the machine was given to another node (epoch {g})"));
            }
        }
        if guard.is_none() && !self.in_use(id) { self.used_elsewhere(&disk, &seen, me) } else { Ok(()) }
    }

    // ---- What was forgotten ----

    /// The epoch until which a person gave up what was forgotten, or why it is stopped.
    fn stopped(&self, d: &Disk) -> Result<u64, String> {
        match self.notes(&d.pool).get(&stop_note(d.id)) {
            Ok(Some(n)) => n.text.strip_prefix(FORGIVEN).and_then(|e| e.parse().ok()).ok_or(n.text),
            _ => Ok(0),
        }
    }

    /// Here at once, and to the others that are there.
    fn put_stop(self: &Arc<Self>, d: &Disk, text: String) -> Result<(), String> {
        let last = self.notes(&d.pool).get(&stop_note(d.id)).ok().flatten().map_or(0, |n| n.epoch);
        let note = Note { name: stop_note(d.id), epoch: now().max(last + 1), turn: 0, text };
        self.put_here(&d.pool, &note)?;
        let (me, pool) = (self.clone(), d.pool.clone());
        std::thread::spawn(move || me.ask_all(&pool, &Call::Put(note)));
        Ok(())
    }

    fn stop(self: &Arc<Self>, d: &Disk, holder: NodeId) {
        if self.stopped(d).is_err() {
            return;
        }
        let name = self.name(&d.pool, holder);
        // An epoch begins with the time when the disk was taken.
        let times = self.peek(d, Duration::from_secs(2)).ok().and_then(|seen| {
            let last = |its: bool| seen.iter().filter(|(n, _)| (**n == holder) == its).flat_map(|(_, p)| p.iter().map(|p| p.sealed)).max().map(|e| (e / EPOCH_STEP) >> 8);
            last(true).zip(last(false)).filter(|(newer, without)| (1 << 30..=*without).contains(newer) && *without <= now() + 60)
        });
        let when = times.map_or(String::new(), |(newer, without)| {
            format!(": at least what was written from {} until {name} stopped answering. Since {} the disk has gone on without it", utc(newer), utc(without))
        });
        let words = format!("Stopped: {name} holds newer data that the other nodes have lost{when}. That data is still in {name}: do not delete this disk nor replace that node. Whatever uses the disk waits for you. If you go on, it continues with the data of the other nodes, and what only {name} has is given up for good. The other way is to restore a backup as another machine, which leaves this disk as it is.");
        eprintln!("Disk {:012x}: {words}", d.id);
        if let Err(e) = self.put_stop(d, words) {
            eprintln!("Disk {:012x}: cannot write down why it is stopped: {e}", d.id);
        }
    }

    /// Looks at one in use. True if it has to be taken again: it was stopped and somebody has decided to go on, or nothing was
    /// written in it and no machine has seen it, so what the others forgot can still be taken back.
    fn forgotten(self: &Arc<Self>, d: &Disk, all: &[Status], u: &mut Using) -> bool {
        let Some(holder) = all.iter().find_map(|s| s.forgotten) else { return false };
        if u.stopped && self.stopped(d).is_ok() {
            return true;
        }
        if !u.machine && !all.iter().any(|s| s.wrote) {
            eprintln!("Disk {:012x}: {} remembers a use that the others have forgotten. Nothing was written since it was taken, so it is taken again", d.id, self.name(&d.pool, holder));
            u.tried = None;
            return true;
        }
        self.stop(d, holder);
        u.stopped = true;
        false
    }

    fn go_on(self: &Arc<Self>, id: u64) -> Result<(), String> {
        let d = self.disk(id)?;
        if self.stopped(&d).is_ok() {
            return Err("the disk is not waiting for that decision".into());
        }
        let seen = self.peek(&d, Duration::from_secs(3))?;
        self.enough(&d, &seen)?;
        let last = Self::holders(&seen).iter().map(|h| floor(h.0)).max().unwrap_or(0) + EPOCH_STEP - 1;
        self.put_stop(&d, format!("{FORGIVEN}{last}"))?;
        lock(&self.looks).remove(&id);
        lock(&self.using(id)).tried = None;
        Ok(())
    }

    /// How many blocks it has put aside, as the last one that used it said.
    fn aside_of(&self, d: &Disk) -> u64 {
        self.notes(&d.pool).get(&aside_note(d.id)).ok().flatten().and_then(|n| n.text.parse().ok()).unwrap_or(0)
    }

    /// So that it is known everywhere, and also while nobody uses the disk.
    fn count_aside(self: &Arc<Self>, d: &Disk, e: &Export) {
        let all = e.status();
        let Some(n) = all.iter().map(|s| s.aside).sum::<Option<usize>>().filter(|n| all.len() as u64 == SHARDS && *n as u64 != self.aside_of(d)) else { return };
        let last = self.notes(&d.pool).get(&aside_note(d.id)).ok().flatten().map_or(0, |n| n.epoch);
        let note = Note { name: aside_note(d.id), epoch: now().max(last + 1), turn: 0, text: n.to_string() };
        if let Err(why) = self.put_here(&d.pool, &note) {
            eprintln!("Disk {:012x}: how much was put aside cannot be written down: {why}", d.id);
            return;
        }
        eprintln!("Disk {:012x}: {n} blocks are put aside", d.id);
        let (me, pool) = (self.clone(), d.pool.clone());
        std::thread::spawn(move || me.ask_all(&pool, &Call::Put(note)));
    }

    /// With the disk, which may be in use here, by nobody, or in another node, that is then the one that has to do it.
    fn about_aside(self: &Arc<Self>, disk: u64, call: Call) -> Result<Reply, String> {
        if matches!(&call, Call::TakeAside { pieces, .. } if pieces.len() > PIECES) {
            return Err(format!("no more than {PIECES} at once"));
        }
        let d = self.disk(disk)?;
        if !self.in_use(disk)
            && let Ok(l) = self.user_of(&d)
        {
            if lock(&self.old).get(&d.pool).is_some_and(|o| o.contains(&l.slot)) {
                return Err(format!("{} is using the disk, and it has an earlier version", self.name(&d.pool, l.slot)));
            }
            return match l.call(call, Duration::from_secs(25)) {
                Some(Reply::Failed(e)) => Err(e),
                Some(r) => Ok(r),
                None => Err(format!("{} is using the disk and does not answer", self.name(&d.pool, l.slot))),
            };
        }
        self.aside_here(&d, call)
    }

    fn aside_here(self: &Arc<Self>, d: &Disk, call: Call) -> Result<Reply, String> {
        let e = self.open(d.id, Who::Tool)?;
        Ok(match call {
            Call::Asides(_) => Reply::Asides(e.asides()?),
            Call::TakeAside { pieces, .. } => Reply::Data(e.take_aside(&pieces)?),
            Call::DiscardAside { pieces, .. } => {
                let done = e.discard_aside(&pieces);
                self.count_aside(d, &e);
                done?;
                Reply::Yes
            }
            _ => return Err("that is not about what was put aside".into()),
        })
    }

    fn using(&self, id: u64) -> Arc<Mutex<Using>> {
        lock(&self.using).entry(id).or_default().clone()
    }

    /// By a machine or a tool, or about to be.
    fn in_use(&self, id: u64) -> bool {
        let u = lock(&self.using).get(&id).cloned();
        u.is_some_and(|u| {
            // If it is being taken right now, whoever is taking it needs it. A repair gives way.
            let Ok(u) = u.try_lock() else { return !lock(&self.repairing).contains(&id) };
            u.is_used()
        })
    }

    /// There are enough nodes when it begins. If they take long, their drives are busy: starting a
    /// machine is not worth failing for that. The ones that are not there are told at once.
    fn open(self: &Arc<Self>, id: u64, who: Who) -> Result<Arc<Export>, String> {
        let start = Instant::now();
        loop {
            match self.try_open(id, who) {
                Err(Refused { slow: true, .. }) if start.elapsed() < BUSY && !matches!(who, Who::Repair) => std::thread::sleep(Duration::from_millis(200)),
                // It may have been another node that only wanted to complete it: a machine does not stay off for that.
                Err(Refused { fenced: true, .. }) if start.elapsed() < BUSY && !matches!(who, Who::Repair) && self.let_go(id, who) => std::thread::sleep(Duration::from_millis(200)),
                r => return r.map_err(|e| e.words),
            }
        }
    }

    /// Whether nobody uses a disk that was taken from us while we took it, nor was its machine given to another node.
    /// Those that do not answer count for nothing here. `try_open` asks about them again, and there not to answer is not a no, unless it was
    /// told to take the disk whoever has it.
    fn let_go(&self, id: u64, who: Who) -> bool {
        let Ok(disk) = self.disk(id) else { return false };
        let (Ok((me, _)), Ok(seen)) = (self.lines(&disk.pool), self.peek(&disk, Duration::from_secs(2))) else { return false };
        if let Who::Start { guard: Some(g), .. } = who
            && seen.values().flatten().any(|p| p.guard > g)
        {
            return false;
        }
        !self.connected(&disk.pool).into_iter().filter(|s| *s != me).any(|s| self.link(&disk.pool, s).and_then(|l| l.call(Call::InUse(id), Duration::from_secs(3))) == Some(Reply::Yes))
    }

    fn try_open(self: &Arc<Self>, id: u64, who: Who) -> Result<Arc<Export>, Refused> {
        let using = self.using(id);
        let mut u = lock(&using);
        let disk = self.disk(id)?;
        // It is over soon, one way or the other.
        if self.is_held(id) {
            return Err(Refused { slow: true, fenced: false, words: "the disk is about to be deleted".into() });
        }
        let known = |name: &str| lock(&self.sessions).iter().any(|s| s.disk == id && s.name == name);
        let taken = "another node has taken the disk since this machine started: it cannot have it back";
        if let Who::Back(name) = who
            && !known(name)
        {
            return Err(taken.into());
        }
        // If another node took it and it came back at once, a disk that did nothing meanwhile has not noticed.
        let mine = |s: &Session| self.peek(&disk, Duration::from_secs(2)).is_ok_and(|seen| {
            let me = self.lines(&disk.pool).map(|l| l.0);
            self.enough(&disk, &seen).is_ok() && Self::holders(&seen).iter().all(|h| floor(h.0) == s.after && Ok(slot_of(h.1)) == me) && me.is_ok_and(|me| still_its(s, &seen, me))
        });
        let for_a_machine = matches!(who, Who::Back(_) | Who::Start { .. });
        if let Some(e) = u.export.clone().filter(|e| !e.gone()) {
            u.machine |= for_a_machine;
            match who {
                // It may bring a newer guard, so it has to be taken again.
                Who::Start { guard: Some(_), .. } => {}
                Who::Start { session, .. } => {
                    let now = lock(&self.sessions).iter().find(|s| s.disk == id).cloned();
                    if let Some(s) = now
                        && mine(&s)
                    {
                        // Whoever had it before does not come back.
                        self.remember(id, |all| {
                            all.retain(|s| s.disk != id);
                            all.push(Session { name: session.into(), ..s });
                        })?;
                        u.connections.values().for_each(|hang| hang());
                        u.until = Some(Instant::now() + STARTING);
                        return Ok(e);
                    }
                }
                _ => return Ok(e),
            }
        }
        if let Some(e) = u.export.take() {
            self.forgotten(&disk, &e.status(), &mut u);
            e.close();
            let deadline = Instant::now() + Duration::from_secs(10);
            while !e.finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(2));
            }
            u.connections.values().for_each(|hang| hang());
        }
        let forgiven = self.stopped(&disk)?;
        let me = self.lines(&disk.pool)?.0;
        let seen = self.peek(&disk, Duration::from_secs(2))?;
        if let Err(words) = self.enough(&disk, &seen) {
            let connected = self.connected(&disk.pool);
            let slow = disk.voters().filter(|v| connected.contains(v)).count() > disk.voters().count() / 2;
            return Err(Refused { slow, fenced: false, words: if slow { format!("{words}. They are connected, but their drives take too long") } else { words } });
        }
        let holders = Self::holders(&seen);
        // Those that nobody else has interrupted.
        let valid = |s: &Session| still_its(s, &seen, me);
        for s in lock(&self.sessions).iter().filter(|s| s.disk == id && !valid(s)) {
            eprintln!("Disk {id:012x}: {} had it here and cannot have it back, as another node has taken it since", s.name);
        }
        self.remember(id, |all| all.retain(|s| s.disk != id || valid(s)))?;
        let mut guard = None;
        match who {
            Who::Back(name) if !known(name) => return Err(taken.into()),
            Who::Back(_) => {}
            Who::Start { guard: Some(g), .. } => guard = Some(g),
            Who::Start { force: true, .. } => {}
            Who::Tool | Who::Repair | Who::Start { .. } => self.used_elsewhere(&disk, &seen, me)?,
        }
        let last = holders.iter().map(|h| floor(h.0)).max().unwrap_or(0);
        // The one from before this service started may have been in this same second.
        while now() == self.since {
            std::thread::sleep(Duration::from_millis(20));
        }
        let epoch = after(last.max(u.granted), now(), me);
        u.granted = epoch;
        // Before trying: if this service dies halfway, the machine can still come back for it.
        self.remember(id, |all| {
            for s in all.iter_mut().filter(|s| s.disk == id) {
                s.asks(epoch);
            }
            if let Who::Start { session, .. } = who {
                all.retain(|s| s.disk != id);
                all.push(Session { disk: id, name: session.into(), before: epoch, after: epoch });
            }
        })?;
        // Also for a repair: taking it would hide that somebody else had it.
        let since = lock(&self.sessions).iter().filter(|s| s.disk == id).filter_map(Session::since).min();
        let slots: Vec<NodeId> = disk.voters().collect();
        // One that was away may remember what the others have forgotten, and has to be heard before anything is decided.
        let apart = (0..SHARDS as usize).any(|i| seen.values().filter(|p| p[i].healthy).map(|p| p[i].sealed).collect::<BTreeSet<_>>().len() > 1);
        let hear: BTreeSet<NodeId> = if apart { seen.keys().copied().collect() } else { BTreeSet::new() };
        let mut writers = Vec::new();
        for s in 0..SHARDS {
            let nonce = nonce_of(me, crate::random().map_err(|e| e.to_string())?);
            let cfg = Config {
                vol: volume(id, s),
                blocks: shard_blocks(disk.blocks()),
                epoch,
                nonce,
                guard,
                nodes: slots.iter().copied().collect(),
                witness: disk.at.witness,
                near: Some(me),
                timeout: self.opt.timeout,
                retry: self.opt.retry,
                beat: Duration::from_secs(5),
                repair: self.repair.clone(),
                scrub: 4096,
                forgiven,
                since,
                seen: seen.values().map(|p| &p[s as usize]).filter(|p| p.healthy).map(|p| p.sealed).max().unwrap_or(0),
                hear: hear.clone(),
            };
            writers.push(Writer::new(self.lines(&disk.pool)?.1, cfg));
        }
        let e = Export::open(disk.blocks(), writers, me, slots, if matches!(who, Who::Repair) { Duration::ZERO } else { BUSY }).map_err(|e| match e {
            Error::Fenced(_) => Refused { slow: false, fenced: true, words: "another node took the disk at the same time".into() },
            Error::Forgotten(n) => {
                let here = self.connected(&disk.pool);
                let away: Vec<NodeId> = disk.voters().filter(|v| !here.contains(v)).collect();
                if away.is_empty() {
                    self.stop(&disk, n);
                    return self.stopped(&disk).err().unwrap_or_default().into();
                }
                format!("{} holds newer data that this disk may have confirmed, and those at hand have forgotten it: {} may know of it, and has to be there", self.name(&disk.pool, n), self.names(&disk.pool, away)).into()
            }
            e => Refused { slow: matches!(e, Error::NoQuorum(_) | Error::Unconfirmed), fenced: false, words: self.words(&disk, &e.to_string()) },
        })?;
        // If it cannot be written down, the earlier one is as good.
        if let Err(e) = self.remember(id, |all| all.iter_mut().filter(|s| s.disk == id).for_each(|s| s.has(epoch))) {
            eprintln!("Disk {id:012x}: {e}");
        }
        let why = match who {
            Who::Tool => "a tool".into(),
            Who::Back(name) => format!("{name}, which had it already"),
            Who::Start { session, force, .. } => format!("{session}, which is starting{}", if force { ", without asking the others" } else { "" }),
            Who::Repair => "a repair".to_string(),
        };
        let before: BTreeSet<String> = last_users(&seen).into_iter().map(|s| if s == me { "this node".into() } else { self.name(&disk.pool, s) }).collect();
        eprintln!("Disk {id:012x}: taken for {why}, with epoch {epoch}. Before it had it: {}", if before.is_empty() { "nobody".into() } else { before.into_iter().collect::<Vec<_>>().join(", ") });
        if let Some(n) = e.recalled {
            eprintln!("Disk {id:012x}: {} remembered a use that the others had forgotten. Nobody had written since, so the disk is as it was then", self.name(&disk.pool, n));
        }
        (u.export, u.counted, u.machine) = (Some(e.clone()), None, for_a_machine);
        u.idle = Some(Instant::now());
        (u.behind, u.tried, u.stopped) = (None, None, false);
        if !matches!(who, Who::Repair) {
            u.failed = 0;
        }
        if let Who::Start { session, .. } = who {
            u.until = Some(Instant::now() + STARTING);
            // They come back at once, now to the disk itself.
            lock(&self.following).remove(&(id, session.to_string()));
            u.guests.values().for_each(|hang| hang());
            // Not before it starts: the guest may be stopped until then. Those that miss it now are told by `spread`.
            let (d, note) = (self.clone(), Note { name: owner_note(id), epoch, turn: 0, text: me.to_string() });
            std::thread::spawn(move || {
                if let Err(e) = d.put(&disk.pool, note) {
                    eprintln!("Disk {id:012x}: not everybody knows yet that this node has it: {e}");
                }
            });
        }
        Ok(e)
    }

    fn rehearse(&self, id: u64) -> Result<(), String> {
        let disk = self.disk(id)?;
        let seen = self.peek(&disk, Duration::from_secs(3))?;
        self.enough(&disk, &seen)?;
        // Like `remember`, in a file that no other one uses: whoever asked for one may have stopped waiting and asked for
        // another, and with the same name one would take from the other what it is going to rename.
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let (all, file) = (lock(&self.sessions).clone(), self.file(&format!("{REHEARSAL_FILE}{id:012x}-{}", NEXT.fetch_add(1, Ordering::Relaxed))));
        let saved = (0..2).try_for_each(|_| save(&file, &Written { format: FORMAT, all: &all })).map_err(|e| format!("cannot write in the data folder: {e}"));
        let _ = (std::fs::remove_file(&file), std::fs::remove_file(file.with_extension("tmp")));
        saved?;
        let (_, mut net) = self.lines(&disk.pool)?;
        let there: Vec<_> = disk.voters().filter(|v| net.reachable(*v)).collect();
        let (need, deadline) = (disk.voters().count() / 2 + 1, Instant::now() + REHEARSAL);
        let ask = |net: &mut Lines, part: u64, turn: u64| {
            there.iter().for_each(|v| net.send(*v, turn * SHARDS + part, Lease { vol: volume(id, part), epoch: 0, nonce: 0 }, Request::Rehearse));
        };
        (0..SHARDS).for_each(|part| ask(&mut net, part, 0));
        // Each part goes on as soon as most nodes have answered it: a promise, a seal, and what the
        // guest has to put on disk when it is stopped.
        let (mut answers, mut left) = (BTreeMap::new(), SHARDS);
        while left > 0 {
            let wait = deadline.saturating_duration_since(Instant::now());
            if wait.is_zero() {
                // It has taken too long already, and that is all there was to know.
                break;
            }
            let Some((_, i, Response::Ok(_) | Response::Written)) = net.recv(wait) else { continue };
            let n: &mut usize = answers.entry(i).or_default();
            *n += 1;
            if *n == need {
                if i / SHARDS < 2 { ask(&mut net, i % SHARDS, i / SHARDS + 1) } else { left -= 1 }
            }
        }
        Ok(())
    }

    fn remember(&self, disk: u64, f: impl FnOnce(&mut Vec<Session>)) -> Result<(), String> {
        let mut all = lock(&self.sessions);
        let old = all.clone();
        f(&mut all);
        // The last ones of each disk are enough.
        let extra = all.iter().filter(|s| s.disk == disk).count().saturating_sub(8);
        let mut n = 0;
        all.retain(|s| s.disk != disk || { n += 1; n > extra });
        if *all == old {
            return Ok(());
        }
        save(&self.file("sessions.json"), &Written { format: FORMAT, all: &*all }).map_err(|e| {
            *all = old;
            format!("cannot write down who has the disk: {e}")
        })
    }

    /// The writers speak of nodes by number.
    fn words(&self, disk: &Disk, text: &str) -> String {
        let mut out = text.to_string();
        for slot in disk.voters() {
            let name = self.name(&disk.pool, slot);
            for kind in ["replica", "witness"] {
                out = out.replace(&format!("{kind} {slot} "), &format!("{name} "));
            }
        }
        out
    }

    // ---- Connections of QEMU ----

    #[cfg(unix)]
    fn listen(self: &Arc<Self>, id: u64) {
        use std::os::unix::fs::PermissionsExt;
        let Some(path) = lock(&self.disks).get(&id).map(|d| self.opt.data.join(d.socket())) else { return };
        let _ = std::fs::create_dir_all(path.parent().expect("it is in a folder"));
        let _ = std::fs::remove_file(&path);
        let listener = match std::os::unix::net::UnixListener::bind(&path) {
            Ok(l) => l,
            Err(e) => return eprintln!("Cannot listen at {}: {e}", path.display()),
        };
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        let weak = Arc::downgrade(self);
        let _here = self.rt.enter();
        let _ = listener.set_nonblocking(true);
        let Ok(listener) = tokio::net::UnixListener::from_std(listener) else { return };
        tokio::spawn(async move {
            loop {
                // The file goes away with the disk.
                let Ok(next) = tokio::time::timeout(Duration::from_secs(2), listener.accept()).await else {
                    if !path.exists() || weak.strong_count() == 0 {
                        return;
                    }
                    continue;
                };
                let (Ok((s, _)), Some(d)) = (next, weak.upgrade()) else { continue };
                let Ok(s) = s.into_std() else { continue };
                std::thread::spawn(move || {
                    let _ = d.attend(id, s);
                });
            }
        });
    }

    #[cfg(not(unix))]
    fn listen(self: &Arc<Self>, _: u64) {}

    #[cfg(unix)]
    fn attend(self: &Arc<Self>, id: u64, s: std::os::unix::net::UnixStream) -> io::Result<()> {
        s.set_nonblocking(false)?;
        let key = self.next.fetch_add(1, Ordering::Relaxed);
        let hang = |s: &std::os::unix::net::UnixStream| -> io::Result<Hang> {
            let s = s.try_clone()?;
            Ok(Box::new(move || _ = s.shutdown(std::net::Shutdown::Both)))
        };
        let (r, for_us) = (io::BufReader::with_capacity(256 << 10, s.try_clone()?), Mutex::new(Some(hang(&s)?)));
        let end = s.try_clone()?;
        let open = |name: &str| -> Result<Arc<dyn Served>, String> {
            if lock(&self.following).contains_key(&(id, name.to_string())) {
                if let Some(h) = lock(&for_us).take() {
                    lock(&self.using(id)).guests.insert(key, h);
                }
                let disk = self.disk(id)?;
                return Ok(Arc::new(Follower { from: self.user_of(&disk)?, disk }));
            }
            let e = self.open(id, if name.is_empty() { Who::Tool } else { Who::Back(name) })?;
            if let Some(h) = lock(&for_us).take() {
                let using = self.using(id);
                let mut u = lock(&using);
                u.connections.insert(key, h);
                if !name.is_empty() {
                    u.until = None;
                }
                // It may have changed hands in between.
                if e.gone() {
                    return Err("the disk has just been taken by another node".into());
                }
                // Or somebody was told that nobody had it.
                if self.is_held(id) {
                    return Err("the disk is about to be deleted".into());
                }
            }
            Ok(e)
        };
        let r = crate::nbd::serve(r, s, open, move || _ = end.shutdown(std::net::Shutdown::Both));
        let using = self.using(id);
        let mut u = lock(&using);
        u.connections.remove(&key);
        u.guests.remove(&key);
        u.idle = Some(Instant::now());
        r
    }

    // ---- Looking after the disks ----

    fn look_after(self: &Arc<Self>) {
        let all: Vec<Disk> = lock(&self.disks).values().filter(|d| !d.deleted).cloned().collect();
        for d in all {
            let using = self.using(d.id);
            // Somebody is taking it.
            let Ok(mut u) = using.try_lock() else { continue };
            if let Some(e) = u.export.clone() {
                if e.gone() {
                    u.connections.values().for_each(|hang| hang());
                    // Nor is it kept for anybody here: it is another node's.
                    (u.export, u.until) = (None, None);
                    continue;
                }
                // One look for both: what is said of a disk that has just stopped is what was written down.
                let all = e.status();
                if self.forgotten(&d, &all, &mut u) {
                    // Whoever uses it comes back for it, and it is taken again.
                    e.close();
                    u.connections.values().for_each(|hang| hang());
                    u.export = None;
                    continue;
                }
                self.count_aside(&d, &e);
                let state = self.at_work(&d, &e, &all, &mut u);
                let idle = u.connections.is_empty() && u.until.is_none_or(|t| t < Instant::now()) && u.idle.is_none_or(|t| t.elapsed() > LINGER);
                // With nobody using it, there is nothing else to do if it is complete or whoever is missing is away.
                let busy = e.status().iter().any(|s| s.replicas.values().any(|r| r.trouble.is_none() && r.missing != Some(0)));
                if idle && (!busy || state.safety == Safety::Complete) {
                    e.close();
                    let answered = self.connected(&d.pool).into_iter().filter(|s| d.voters().any(|v| v == *s)).collect();
                    u.tried = Some((Instant::now(), answered));
                    u.failed = if state.safety == Safety::Complete { 0 } else { u.failed + 1 };
                    u.export = None;
                }
                lock(&self.looks).insert(d.id, state);
                continue;
            }
            drop(u);
            self.visit(&d, &using);
        }
    }

    /// Asks how much each disk in use here takes. In a thread of its own and without keeping anything taken: a
    /// node that does not answer delays only the next figure.
    fn count(&self) {
        let all: Vec<Disk> = lock(&self.disks).values().filter(|d| !d.deleted).cloned().collect();
        for d in all {
            let using = self.using(d.id);
            let e = {
                // Somebody is taking it.
                let Ok(u) = using.try_lock() else { continue };
                let due = u.counted.is_none_or(|c| c.0.elapsed() > COUNT);
                let Some(e) = u.export.clone().filter(|e| due && !e.gone()) else { continue };
                e
            };
            let asked = Instant::now();
            let all = e.status();
            let whole = |n: &NodeId| d.at.nodes.contains(n) && all.iter().all(|s| s.replicas.get(n).is_some_and(|r| r.current && r.missing == Some(0)));
            let Some(stored) = self.peek(&d, Duration::from_secs(2)).ok().and_then(|seen| stored_in(&seen, whole)) else { continue };
            let mut u = lock(&using);
            if u.export.as_ref().is_some_and(|now| Arc::ptr_eq(now, &e)) {
                u.counted = Some((asked, stored));
            }
        }
    }

    /// Of a disk that nobody uses here.
    fn visit(self: &Arc<Self>, d: &Disk, using: &Mutex<Using>) {
        if self.told(d).is_some() {
            return;
        }
        if let Err(words) = self.stopped(d) {
            lock(&self.looks).insert(d.id, DiskState { id: d.id, safety: Safety::Stopped, words, done: None, left: None, used_by: None, stored: None, forgotten: true, at: now() });
            return;
        }
        let Ok((me, _)) = self.lines(&d.pool) else { return };
        let here = self.connected(&d.pool);
        let voters: BTreeSet<NodeId> = d.voters().filter(|v| here.contains(v)).collect();
        // Only one of them does it: who used it last, or after a while the first one that keeps data.
        let first = d.at.nodes.iter().filter(|n| here.contains(n)).min() == Some(&me);
        let old = lock(&self.looks).get(&d.id).cloned();
        if old.as_ref().is_some_and(|o| o.at + if first || lock(&self.sessions).iter().any(|s| s.disk == d.id) { 10 } else { 30 } > now() && (o.safety != Safety::Stopped || voters.len() <= d.voters().count() / 2)) && lock(using).tried.as_ref().is_none_or(|t| t.1 == voters) {
            return;
        }
        let Ok(seen) = self.peek(d, Duration::from_secs(2)) else { return };
        let (state, complete) = self.at_rest(d, &seen);
        lock(&self.looks).insert(d.id, state);
        let last = last_users(&seen);
        let mine = {
            let mut u = lock(using);
            if complete || last == BTreeSet::from([me]) {
                u.turn = None;
                true
            } else {
                if u.turn.as_ref().is_none_or(|t| t.1 != last) {
                    u.turn = Some((Instant::now(), last));
                }
                first && u.turn.as_ref().is_some_and(|t| t.0.elapsed() > ITS_TURN)
            }
        };
        let due = {
            let u = lock(using);
            // Soon at first: who was missing may have come back just when it was closed.
            let wait = Duration::from_secs(5 << u.failed.min(5)).min(AGAIN);
            u.tried.as_ref().is_none_or(|t| t.1 != voters || t.0.elapsed() > wait)
        };
        if mine && !complete && due && self.enough(d, &seen).is_ok() {
            lock(using).tried = Some((Instant::now(), voters));
            lock(&self.repairing).insert(d.id);
            let _ = self.open(d.id, Who::Repair);
            lock(&self.repairing).remove(&d.id);
        }
    }

    /// What another node said lately about a disk that it is taking care of.
    fn told(&self, d: &Disk) -> Option<DiskState> {
        let all = lock(&self.locations);
        let news = &all.get(&d.pool)?.news;
        news.values().filter(|n| n.0.elapsed() < STALE).find_map(|n| n.1.states.iter().find(|s| s.id == d.id).cloned())
    }

    /// What the replicas say of a disk that nobody has, and whether nothing is left to do with those at hand. If they are
    /// all the same and one is away, taking the disk would complete nothing, and would put an epoch above that of
    /// the one that is away: if it is the only one that remembers something, it has to be able to say it.
    fn at_rest(&self, d: &Disk, seen: &Seen) -> (DiskState, bool) {
        let holders = Self::holders(seen);
        let late: Vec<NodeId> = seen.iter().filter(|(_, p)| p.iter().zip(&holders).any(|(p, h)| (p.promised, p.nonce) != *h || !p.healthy || p.lost > 0)).map(|(n, _)| *n).collect();
        let away: Vec<NodeId> = d.voters().filter(|v| !seen.contains_key(v)).collect();
        // If it was not closed in order, or by one that is away, nobody here can tell who has everything.
        let stored = if holders.iter().all(|h| h.0 == 0 || left_complete(h.1)) { stored_in(seen, |n| d.at.nodes.contains(n) && !late.contains(n)) } else { None };
        let state = |safety, words: String| DiskState { id: d.id, safety, words, done: None, left: None, used_by: None, stored, forgotten: false, at: now() };
        if let Err(e) = self.enough(d, seen) {
            return (state(Safety::Stopped, format!("It cannot be used: {e}.")), false);
        }
        if holders.iter().all(|h| h.0 == 0) {
            return (state(Safety::Complete, "Empty: nothing has been written yet.".into()), true);
        }
        if away.is_empty() && late.is_empty() && holders.iter().all(|h| left_complete(h.1)) {
            return (state(Safety::Complete, self.promise(d)), true);
        }
        let holder = holders.iter().map(|h| slot_of(h.1)).find(|s| *s != 0);
        let mut why = Vec::new();
        if !away.is_empty() {
            why.push(format!("{} {} not answer", self.names(&d.pool, away.clone()), if away.len() == 1 { "does" } else { "do" }));
        }
        if !late.is_empty() {
            why.push(format!("{} {} behind and has to be brought up to date", self.names(&d.pool, late.clone()), if late.len() == 1 { "is" } else { "are" }));
        }
        if let Some(h) = holder.filter(|h| away.contains(h)) {
            why.push(format!("{} had it in use when it stopped answering", self.name(&d.pool, h)));
        }
        if why.is_empty() {
            why.push("it was closed before every copy was complete, and it is going to be checked".into());
        }
        let same = late.is_empty() && holders.iter().all(|h| left_complete(h.1));
        (state(Safety::AtRisk, format!("Not every copy is up to date: {}.", why.join("; "))), same)
    }

    /// What a complete disk survives.
    fn promise(&self, d: &Disk) -> String {
        match (d.rules.copies, d.rules.failures) {
            (1, _) => format!("One copy, on {}: if that node is lost, so is the disk.", self.names(&d.pool, d.at.nodes.clone())),
            (c, 0) => format!("{c} complete copies. If one node fails nothing is lost, but the disk may stop until it comes back."),
            (c, f) => format!("{c} complete copies. {} can fail and the disk goes on.", if f == 1 { "Any one node".into() } else { format!("Any {f} nodes") }),
        }
    }

    fn at_work(&self, d: &Disk, e: &Export, all: &[Status], u: &mut Using) -> DiskState {
        let me = self.lines(&d.pool).map_or(0, |l| l.0);
        let blocks = |f: &dyn Fn(&Status) -> usize| all.iter().map(f).sum::<usize>();
        // Of the replica that has the most left.
        let missing = d.at.nodes.iter().map(|n| blocks(&|s| s.replicas.get(n).and_then(|r| r.missing).unwrap_or(0))).max().unwrap_or(0);
        let holes = blocks(&|s| s.holes);
        let coming = d.voters().any(|n| all.iter().any(|s| s.replicas.get(&n).is_some_and(|r| r.trouble.is_none() && (!r.current || r.missing != Some(0)))));
        let spare = all.iter().map(|s| s.spare).min().unwrap_or(0);
        let troubles: Vec<String> = d
            .voters()
            .filter_map(|n| all.iter().find_map(|s| s.replicas.get(&n)?.trouble.clone()).map(|t| format!("{} {}", self.name(&d.pool, n), if ["is ", "has ", "was "].iter().any(|w| t.starts_with(w)) { t } else { format!("reports: {t}") })))
            .collect();
        let worst = all.iter().map(|s| s.health).max_by_key(|h| *h as u8).unwrap_or(Health::NoQuorum);
        let (mut done, mut left) = (None, None);
        if missing == 0 {
            u.behind = None;
        } else {
            let (since, most) = *u.behind.get_or_insert((Instant::now(), missing));
            if missing > most {
                u.behind = Some((Instant::now(), missing));
            }
            let advance = most.saturating_sub(missing);
            done = Some((advance * 100 / most.max(1)) as u32);
            if advance > 0 && since.elapsed() > Duration::from_secs(2) {
                left = Some((since.elapsed().as_secs_f64() / advance as f64 * missing as f64).ceil() as u64);
            }
        }
        let after = if d.rules.failures == 0 && d.rules.copies == 1 {
            String::new()
        } else if spare == 0 {
            " Until then, another failure would stop it.".into()
        } else {
            format!(" Meanwhile it can still survive {spare} more failure{}.", if spare == 1 { "" } else { "s" })
        };
        let why = if troubles.is_empty() { String::new() } else { format!(" {}.", troubles.join("; ")) };
        // Without the words there is nothing to decide: somebody has just done it.
        let stopped = self.stopped(d).err().filter(|_| all.iter().any(|s| s.forgotten.is_some()));
        let forgotten = stopped.is_some();
        let (safety, words) = if let Some(words) = stopped {
            (Safety::Stopped, words)
        } else if worst == Health::NoQuorum || (e.stuck() && all.iter().any(|s| s.health != Health::Healthy)) {
            (Safety::Stopped, format!("Stopped: there are not enough nodes, so the machine waits instead of losing data.{why} It goes on by itself when they come back."))
        } else if holes > 0 {
            (Safety::AtRisk, format!("{holes} blocks have no good copy at hand.{why}"))
        } else if worst == Health::Healthy {
            (Safety::Complete, self.promise(d))
        } else {
            let doing = if coming && missing > 0 { format!("Copying {} MiB to the nodes that are behind.", (missing * BLOCK) >> 20) } else if coming { "Checking what each node has.".into() } else { "A copy is not up to date.".into() };
            (if spare == 0 || !coming { Safety::AtRisk } else { Safety::Rebuilding }, format!("{doing}{why}{after}"))
        };
        let stored = u.counted.filter(|c| c.0.elapsed() < COUNTED).map(|c| c.1);
        DiskState { id: d.id, safety, words, done, left, used_by: (!u.connections.is_empty()).then(|| self.name(&d.pool, me)), stored, forgotten, at: now() }
    }

    fn state(&self, d: &Disk) -> DiskState {
        let mine = lock(&self.using).get(&d.id).is_some_and(|u| u.try_lock().map_or(true, |u| u.export.is_some()));
        let look = lock(&self.looks).get(&d.id).cloned();
        let told = if mine { None } else { self.told(d) };
        // What nobody has confirmed for a while is not known.
        let limit = now().saturating_sub(60);
        told.or(look.filter(|s| s.at >= limit)).unwrap_or(DiskState { id: d.id, safety: Safety::Unknown, words: "It is being checked.".into(), done: None, left: None, used_by: None, stored: None, forgotten: false, at: now() })
    }

    // ---- With the others ----

    fn news(&self, pool: &str, all: bool) -> News {
        let mut n = News::default();
        {
            let ls = lock(&self.locations);
            let Some(l) = ls.get(pool) else { return n };
            if all {
                n.pool = Some(l.share.pool.clone());
            }
            if let Some(f) = l.keeper.as_ref().map(|k| k.facts()) {
                (n.problem, n.free, n.total, n.scrubbed, n.damaged) = (f.problem, f.free, f.total, f.scrubbed, f.damaged);
            }
        }
        if all {
            n.disks = lock(&self.disks).values().filter(|d| d.pool == pool).cloned().collect();
        }
        let mine: Vec<u64> = lock(&self.using).iter().filter(|(_, u)| u.try_lock().map_or(true, |u| u.export.as_ref().is_some_and(|e| !e.gone()))).map(|(id, _)| *id).collect();
        let disks = lock(&self.disks);
        let looks = lock(&self.looks);
        n.states = mine.iter().filter(|id| disks.get(id).is_some_and(|d| d.pool == pool)).filter_map(|id| looks.get(id).cloned()).collect();
        n
    }

    /// `changed`: with every disk and the members, also when it is not their turn.
    fn tell_all(&self, changed: bool) {
        let pools: Vec<(String, Links)> = lock(&self.locations).iter().map(|(id, l)| (id.clone(), l.links.clone())).collect();
        let n = self.next.fetch_add(1, Ordering::Relaxed);
        for (pool, links) in pools {
            let news = self.news(&pool, changed || n.is_multiple_of(15));
            links.read().unwrap_or_else(PoisonError::into_inner).values().for_each(|l| l.news(news.clone()));
        }
    }

    // ---- What the manager asks ----

    pub fn answer(self: &Arc<Self>, ask: Ask) -> Result<serde_json::Value, Fault> {
        let json = |v: Result<serde_json::Value, serde_json::Error>| v.map_err(|e| Fault::from(e.to_string()));
        match ask {
            Ask::Status {} => json(serde_json::to_value(self.status())),
            Ask::Join { share } => Ok(self.join(share).map(|()| true.into())?),
            Ask::Leave { pool } => Ok(self.leave(&pool).map(|()| true.into())?),
            Ask::Create { pool, label, size_gib, copies, failures } => json(serde_json::to_value(self.create(&pool, label, size_gib, copies, failures)?)),
            Ask::Delete { disk, mine } => Ok(self.delete(disk, mine).map(Into::into)?),
            Ask::CanOpen { disk, guard } => Ok(self.can_open(disk, guard).map(|()| true.into())?),
            Ask::Open { disk, session, guard, force } => {
                if session.is_empty() || session.len() > 64 {
                    return Err("invalid session".to_string().into());
                }
                Ok(self.open(disk, Who::Start { session: &session, guard, force }).map(|_| true.into())?)
            }
            Ask::Follow { disk, session } => {
                let d = self.disk(disk)?;
                if session.is_empty() || session.len() > 64 {
                    return Err("invalid session".to_string().into());
                }
                self.user_of(&d)?;
                let mut all = lock(&self.following);
                all.retain(|_, t| t.elapsed() < FOLLOW);
                all.insert((disk, session), Instant::now());
                Ok(true.into())
            }
            Ask::Rehearse { disk } => {
                self.rehearse(disk)?;
                Ok(true.into())
            },
            Ask::Keep { disk } => {
                let d = self.disk(disk)?;
                let me = self.lines(&d.pool)?.0;
                let seen = self.peek(&d, Duration::from_secs(3))?;
                self.enough(&d, &seen)?;
                if last_users(&seen) != [me].into() {
                    self.open(disk, Who::Start { session: "keep", guard: None, force: true })?;
                }
                Ok(true.into())
            }
            Ask::GoOn { disk } => Ok(self.go_on(disk).map(|()| true.into())?),
            Ask::Asides { disk } => match self.about_aside(disk, Call::Asides(disk))? {
                Reply::Asides(l) => json(serde_json::to_value(l)),
                _ => Err("the other node did not say it".to_string().into()),
            },
            Ask::TakeAside { disk, pieces } => match self.about_aside(disk, Call::TakeAside { disk, pieces })? {
                Reply::Data(d) => json(serde_json::to_value(d)),
                _ => Err("the other node did not give it".to_string().into()),
            },
            Ask::DiscardAside { disk, pieces } => match self.about_aside(disk, Call::DiscardAside { disk, pieces })? {
                Reply::Yes => Ok(true.into()),
                _ => Err("the other node did not discard it".to_string().into()),
            },
            Ask::Put { pool, note } => Ok(self.put(&pool, note).map(|()| true.into())?),
            Ask::Get { pool, name } => json(serde_json::to_value(self.get(&pool, &name)?)),
            Ask::Repair { mib } => {
                self.repair.set(mib.clamp(1, 100_000) << 20);
                Ok(true.into())
            }
        }
    }

    // ---- Reading what another node is using ----

    fn user_of(&self, disk: &Disk) -> Result<Arc<Link>, String> {
        let links: Vec<Arc<Link>> = lock(&self.locations).get(&disk.pool).map(|l| l.links.read().unwrap_or_else(PoisonError::into_inner).values().filter(|l| l.connected()).cloned().collect()).unwrap_or_default();
        links.into_iter().find(|l| l.call(Call::InUse(disk.id), Duration::from_secs(3)) == Some(Reply::Yes)).ok_or_else(|| "no other node is using the disk now".into())
    }

    fn read_for(&self, id: u64, block: u64, count: usize) -> Reply {
        let e = lock(&self.using(id)).export.clone().filter(|e| !e.gone());
        let Some(e) = e.filter(|e| (1..=PIECE).contains(&count) && block.checked_add(count as u64).is_some_and(|end| end <= e.blocks)) else {
            return Reply::Failed("the disk is not in use here".into());
        };
        let (tx, rx) = std::sync::mpsc::channel();
        e.read(block, count, Box::new(move |o, data| _ = tx.send((o, data))));
        match rx.recv_timeout(Duration::from_secs(5)) {
            Ok((Outcome::Done, data)) => Reply::Data(data),
            _ => Reply::Failed("the disk could not be read".into()),
        }
    }

    // ---- Notes ----

    fn notes(&self, pool: &str) -> Notes {
        Notes::of(&self.opt.data.join("store"), pool)
    }

    fn put_here(&self, pool: &str, note: &Note) -> Result<bool, String> {
        let _one = lock(&self.writing);
        if lock(&self.disks).values().any(|d| d.deleted && [owner_note(d.id), stop_note(d.id), aside_note(d.id)].contains(&note.name)) {
            return Ok(true);
        }
        self.notes(pool).put(note).map_err(|e| e.to_string())
    }

    /// Asks the rest at once. The answers of those that say something.
    fn ask_all(&self, pool: &str, call: &Call) -> Vec<(NodeId, Reply)> {
        let links: Vec<Arc<Link>> = lock(&self.locations).get(pool).map(|l| l.links.read().unwrap_or_else(PoisonError::into_inner).values().filter(|l| l.connected()).cloned().collect()).unwrap_or_default();
        let asked: Vec<_> = links.into_iter().map(|l| {
            let call = call.clone();
            std::thread::spawn(move || l.call(call, Duration::from_secs(5)).map(|r| (l.slot, r)))
        }).collect();
        asked.into_iter().filter_map(|t| t.join().ok().flatten()).collect()
    }

    /// Which nodes keep the history of the disks. An earlier version says that there can be no note with that name; of one that
    /// does not answer, what was known stays.
    fn ask_versions(&self) {
        let pools: Vec<String> = lock(&self.locations).keys().cloned().collect();
        for pool in pools {
            for (n, r) in self.ask_all(&pool, &Call::Get(HISTORY_KEPT.into())) {
                let mut old = lock(&self.old);
                let old = old.entry(pool.clone()).or_default();
                if r == Reply::Yes { old.remove(&n) } else { old.insert(n) };
            }
        }
    }

    /// What has to be said of a disk while some of its copies are in a node of an earlier version.
    fn without_memory(&self, d: &Disk) -> Option<String> {
        let old: Vec<NodeId> = lock(&self.old).get(&d.pool)?.iter().filter(|n| d.at.nodes.contains(n)).copied().collect();
        let one = old.len() == 1;
        (!old.is_empty()).then(|| format!(" It works without the memory of who was left out until all the servers are updated: {} {} an earlier version.", self.names(&d.pool, old), if one { "has" } else { "have" }))
    }

    fn members(&self, pool: &str) -> Result<(NodeId, Vec<Member>), String> {
        let me = self.lines(pool)?.0;
        let all = lock(&self.locations);
        Ok((me, all.get(pool).map(|l| l.share.pool.members.clone()).unwrap_or_default()))
    }

    fn put(&self, pool: &str, note: Note) -> Result<(), String> {
        let (_, members) = self.members(pool)?;
        if self.notes(pool).get(&note.name).is_err() {
            self.get(pool, &note.name)?;
        }
        if !self.put_here(pool, &note)? {
            return Err("there is a newer one".into());
        }
        let said = self.ask_all(pool, &Call::Put(note));
        if said.iter().any(|(_, r)| *r == Reply::No) {
            return Err("there is a newer one".into());
        }
        let kept = 1 + said.iter().filter(|(_, r)| *r == Reply::Yes).count();
        if kept <= members.len() / 2 {
            return Err(format!("only {kept} of the {} nodes of the location kept it, and more than half are needed", members.len()));
        }
        Ok(())
    }

    fn get(&self, pool: &str, name: &str) -> Result<Option<Note>, String> {
        if !valid(name) {
            return Err("invalid name".into());
        }
        let (me, members) = self.members(pool)?;
        let mut said = self.ask_all(pool, &Call::Get(name.into()));
        said.push((me, self.notes(pool).get(name).map_or_else(|e| Reply::Failed(e.to_string()), Reply::Note)));
        // One that took the place of another does not know what that one knew.
        let blank = |slot: NodeId| members.iter().any(|m| m.slot == slot && m.replaced);
        let said: Vec<Option<Note>> = said.into_iter().filter_map(|(slot, r)| match r {
            Reply::Note(None) if blank(slot) => None,
            Reply::Note(n) => Some(n),
            _ => None,
        }).collect();
        if said.len() <= members.len() / 2 {
            return Err(format!("only {} of the {} nodes of the location answer, and more than half are needed", said.len(), members.len()));
        }
        let best = said.into_iter().flatten().reduce(|a, b| if b.newer(&a) { b } else { a });
        {
            let _one = lock(&self.writing);
            self.notes(pool).mend(name, best.as_ref()).map_err(|e| e.to_string())?;
        }
        // So that it does not disappear if who had it does.
        if let Some(n) = &best {
            self.put(pool, n.clone())?;
        }
        Ok(best)
    }

    /// Those that joined or came back later get what they missed.
    fn spread(&self) {
        let pools: Vec<String> = lock(&self.locations).iter().filter(|(_, l)| l.me.is_some()).map(|(p, _)| p.clone()).collect();
        for p in pools {
            for name in self.notes(&p).names() {
                match self.notes(&p).get(&name) {
                    Ok(Some(n)) => _ = self.ask_all(&p, &Call::Put(n)),
                    Ok(None) => {}
                    // The others know what it said. If they are not enough, it stays as it is.
                    Err(e) => {
                        if let Err(why) = self.get(&p, &name) {
                            eprintln!("{e}, and it cannot be repaired yet: {why}");
                        }
                    }
                }
            }
        }
    }

    pub fn status(&self) -> Vec<PoolState> {
        let mut out: Vec<PoolState> = lock(&self.locations)
            .values()
            .map(|l| {
                let links = l.links.read().unwrap_or_else(PoisonError::into_inner);
                let nodes = l.share.pool.members.iter().map(|m| {
                    if Some(m.slot) == l.me {
                        let f = l.keeper.as_ref().map(|k| k.facts()).unwrap_or_default();
                        return NodeState { slot: m.slot, connected: true, connecting: false, problem: f.problem.or_else(|| lock(&self.deaf).clone()), free: f.free, total: f.total, scrubbed: f.scrubbed, damaged: f.damaged };
                    }
                    let link = links.get(&m.slot);
                    let connected = link.is_some_and(|l| l.connected());
                    let news = l.news.get(&m.slot).map(|n| n.1.clone());
                    let reading = news.as_ref().is_none_or(|n| n.problem.as_deref() == Some(READING));
                    let connecting = link.is_some_and(|l| l.connecting() || l.young() && reading || connected && news.is_none());
                    let n = news.unwrap_or_default();
                    let problem = if connecting { None } else if connected { n.problem } else { Some(link.map_or("this node was replaced by another one".into(), |l| lock(&l.why).clone())) };
                    // Its space is not known yet: whoever adds it up must not count a zero.
                    NodeState { slot: m.slot, connected: connected && !connecting, connecting, problem, free: n.free, total: n.total, scrubbed: n.scrubbed, damaged: n.damaged }
                });
                PoolState { me: l.me.unwrap_or(0), nodes: nodes.collect(), share: l.share.clone(), disks: Vec::new(), asides: BTreeMap::new() }
            })
            .collect();
        let disks: Vec<Disk> = lock(&self.disks).values().filter(|d| !d.deleted).cloned().collect();
        for p in &mut out {
            p.asides = disks.iter().filter(|d| d.pool == p.share.pool.id).map(|d| (d.id, self.aside_of(d))).filter(|a| a.1 > 0).collect();
            p.disks = disks.iter().filter(|d| d.pool == p.share.pool.id).map(|d| {
                let mut s = self.state(d);
                if s.safety != Safety::Unknown && !s.forgotten {
                    s.words.push_str(&self.without_memory(d).unwrap_or_default());
                }
                (d.clone(), s)
            }).collect();
        }
        out
    }

    /// Waits for a question at a time in each connection. Does not return.
    #[cfg(unix)]
    pub fn control(self: &Arc<Self>) -> io::Result<()> {
        use std::io::{BufRead, BufReader, Read, Write};
        use std::os::unix::fs::PermissionsExt;
        let path = self.opt.data.join(crate::api::CONTROL);
        let _ = std::fs::remove_file(&path);
        let listener = std::os::unix::net::UnixListener::bind(&path)?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        let talks = Arc::new(());
        fn say(mut s: &std::os::unix::net::UnixStream, r: Result<serde_json::Value, Fault>) {
            let _ = s.write_all(&serde_json::to_vec(&r).unwrap_or_default());
        }
        loop {
            let Ok((s, _)) = listener.accept() else {
                std::thread::sleep(Duration::from_millis(50));
                continue;
            };
            let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
            let _ = s.set_write_timeout(Some(Duration::from_secs(5)));
            if Arc::strong_count(&talks) > 64 {
                // It fits in what the system keeps for it, so nobody is waited for.
                say(&s, Err(Fault::absent("the store (oxhive-store) has too much to answer now")));
                continue;
            }
            let (d, talk) = (self.clone(), talks.clone());
            std::thread::spawn(move || {
                let _talk = talk;
                let mut line = Vec::new();
                if BufReader::new(&s).take(crate::api::MAX_LINE).read_until(b'\n', &mut line).is_err() {
                    return;
                }
                if line.len() as u64 == crate::api::MAX_LINE && line.last() != Some(&b'\n') {
                    // The rest is not read, but whoever asks is told why.
                    say(&s, Err(crate::api::too_long(crate::api::MAX_LINE).into()));
                } else if line.last() == Some(&b'\n') {
                    let r = serde_json::from_slice(&line).map_err(|e| Fault::from(format!("this version of the store (oxhive-store) does not know what it was asked: {e}"))).and_then(|a| d.answer(a));
                    say(&s, r);
                }
            });
        }
    }
}

/// The daemon itself, for the links, which need to keep it.
impl Attend for Daemon {
    fn slot(&self, pool: &str, fingerprint: &str) -> Option<NodeId> {
        lock(&self.locations).get(pool)?.share.pool.members.iter().find(|m| m.fingerprint == fingerprint).map(|m| m.slot)
    }

    fn keeper(&self, pool: &str) -> Option<Arc<Keeper>> {
        let all = lock(&self.locations);
        let l = all.get(pool)?;
        l.me?;
        l.keeper.clone()
    }

    fn call(self: Arc<Self>, pool: &str, from: NodeId, call: Call) -> Reply {
        match call {
            Call::InUse(id) => {
                if self.in_use(id) { Reply::Yes } else { Reply::No }
            }
            Call::Hold { disk, on } => match self.lines(pool) {
                Ok((me, _)) => self.hold(disk, me, from, on),
                Err(e) => Reply::Failed(e),
            },
            Call::Put(n) => match self.put_here(pool, &n) {
                Ok(true) => Reply::Yes,
                Ok(false) => Reply::No,
                Err(e) => Reply::Failed(e),
            },
            Call::Read { disk, block, count } => match self.disk(disk) {
                Ok(d) if d.pool == pool => self.read_for(disk, block, count as usize),
                _ => Reply::Failed("there is no such disk".into()),
            },
            Call::Asides(disk) | Call::TakeAside { disk, .. } | Call::DiscardAside { disk, .. } => match self.disk(disk) {
                // It was asked because it is in use here. If it no longer is, whoever asks can do it.
                Ok(d) if d.pool == pool && self.in_use(disk) => self.aside_here(&d, call).unwrap_or_else(Reply::Failed),
                Ok(d) if d.pool == pool => Reply::Failed("the disk has just been let go: try again".into()),
                _ => Reply::Failed("there is no such disk".into()),
            },
            Call::Get(name) if valid(&name) => self.notes(pool).get(&name).map_or_else(|e| Reply::Failed(e.to_string()), Reply::Note),
            Call::Get(name) if name == HISTORY_KEPT => Reply::Yes,
            Call::Get(_) => Reply::Failed("invalid name".into()),
            Call::Keep(d) if d.format > FORMAT => Reply::Failed("this node needs a newer version of Oxhive".into()),
            Call::Keep(d) => match self.learn(pool, vec![d]) {
                Ok(()) => Reply::Yes,
                Err(e) => Reply::Failed(e),
            },
        }
    }

    fn news(self: Arc<Self>, pool: &str, from: NodeId, mut news: News) {
        let changed = {
            let mut all = lock(&self.locations);
            let Some(l) = all.get_mut(pool) else { return };
            let new = news.pool.take().filter(|p| p.id == pool && p.rev > l.share.pool.rev && p.check().is_ok());
            let share = new.map(|pool| Share { pool, ..l.share.clone() });
            let disks = std::mem::take(&mut news.disks);
            l.news.insert(from, (Instant::now(), news));
            (share, disks)
        };
        if let Some(share) = changed.0 {
            self.enter(share);
            if let Err(e) = self.save_locations() {
                eprintln!("{e}");
            }
        }
        if let Err(e) = self.learn(pool, changed.1) {
            eprintln!("{e}");
        }
    }

    fn tell(&self, pool: &str) -> News {
        Daemon::news(self, pool, true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_epoch_is_granted_twice() {
        let (now, step) = (1_800_000_000, EPOCH_STEP);
        for last in [0, step, now * 256 * step, 1 << 62, 200 << 54] {
            for now in [0, 1, now, u64::MAX] {
                let all: BTreeSet<u64> = (1..=255).map(|me| after(last, now, me)).collect();
                assert!(all.len() == 255 && all.iter().all(|e| *e > last && e % step == 0));
                assert!(after(after(last, now, 7), now, 7) > after(last, now, 7));
            }
        }
        assert!(after(step, now + 1, 1) > after(step, now, 255), "the forgotten one is always below");
        assert_eq!((after(step, 1_772_323_140, 7) / EPOCH_STEP) >> 8, 1_772_323_140, "it says when");
        assert_eq!([utc(0), utc(951_782_400), utc(1_772_323_140)], ["1970-01-01 00:00 UTC", "2000-02-29 00:00 UTC", "2026-02-28 23:59 UTC"]);
    }

    const ME: NodeId = 1;

    /// Three nodes, as whoever asks them sees each part of the disk.
    fn seen(parts: impl Fn(NodeId, usize) -> (u64, NodeId, u64)) -> Seen {
        let part = |n, i| { let (promised, who, sealed) = parts(n, i); Peeked { promised, nonce: nonce_of(who, 7), guard: 0, sealed, healthy: true, lost: 0, stored: 0 } };
        (1..=3).map(|n| (n, (0..SHARDS as usize).map(|i| part(n, i)).collect())).collect()
    }

    /// Two attempts in a row reach only some parts of the disk, as with slow drives, and the machine comes back.
    #[test]
    fn attempts_halfway_do_not_lose_a_disk() {
        let (e1, e2, e3) = (after(0, 100, ME), after(0, 101, ME), after(0, 102, ME));
        let mut s = Session { disk: 1, name: "vm".into(), before: e1, after: e1 };
        assert!(still_its(&s, &seen(|_, _| (e1, ME, e1)), ME));
        s.after = e2;
        let first = |n: NodeId, i: usize| if i < 4 && n < 3 { (e2, ME, e1) } else { (e1, ME, e1) };
        assert!(still_its(&s, &seen(first), ME));
        s.after = e3;
        // The last parts still have the first one of all.
        let second = |n: NodeId, i: usize| if i < 2 { (e3, ME, e2) } else { first(n, i) };
        assert!(still_its(&s, &seen(second), ME));
    }

    /// The opposite: another node had it in between, and what this one did afterwards does not hide it.
    #[test]
    fn what_a_disk_takes_is_said_by_who_has_all_of_it() {
        let has = |stored| (0..SHARDS).map(|_| Peeked { promised: 1, nonce: 1, guard: 0, sealed: 1, healthy: true, lost: 0, stored }).collect::<Vec<_>>();
        let seen = Seen::from([(1, has(100)), (2, has(7)), (3, has(0))]);
        assert_eq!(stored_in(&seen, |_| true), Some(100 * SHARDS));
        assert_eq!(stored_in(&seen, |n| *n == 2), Some(7 * SHARDS));
        // The one that knows does not answer: that is not 0, nor what the others have.
        assert_eq!(stored_in(&seen, |n| *n == 4), None);
    }

    #[test]
    fn a_disk_that_another_node_had_is_not_given_back() {
        let (e1, e2, e3) = (after(0, 100, ME), after(0, 101, 2), after(0, 102, ME));
        let s = Session { disk: 1, name: "vm".into(), before: e1, after: e3 };
        let mine = (e1, ME, e1);
        assert!(!still_its(&s, &seen(|n, _| if n > 1 { (e2, 2, e2) } else { mine }), ME), "it has it now");
        assert!(!still_its(&s, &seen(|n, i| if n > 1 && i == 5 { (e2, 2, e2) } else { mine }), ME), "it had a part");
        assert!(!still_its(&s, &seen(|n, _| match n { 1 => mine, 2 => (e3, ME, e2), _ => (e2, 2, e2) }), ME), "an attempt of ours is above");
        assert!(!still_its(&s, &seen(|n, _| if n > 1 { (e3, ME, e2) } else { mine }), ME), "only its seal is left");
        assert!(!still_its(&s, &seen(|_, _| (0, 0, 0)), ME), "they have forgotten it");
        // What another one did before is no obstacle.
        let old = after(0, 99, 2);
        assert!(still_its(&s, &seen(|n, _| if n == 3 { (old, 2, old) } else { mine }), ME));
    }

    /// One that only asked for it has done nothing to it, and does not become the last one that had it.
    #[test]
    fn asking_for_a_disk_is_not_having_it() {
        let (e1, e2) = (after(0, 100, ME), after(0, 3700, 2));
        let s = Session { disk: 1, name: "vm".into(), before: e1, after: e1 };
        let asked = seen(|n, i| if n == 3 || i == 5 { (e2, 2, e1) } else { (e1, ME, e1) });
        assert!(still_its(&s, &asked, ME));
        assert_eq!(last_users(&asked), [ME].into());
        assert_eq!(last_users(&seen(|n, _| if n > 1 { (e2, 2, e2) } else { (e2 + EPOCH_STEP, ME, e1) })), [2].into());
        assert!(last_users(&seen(|_, _| (0, 0, 0))).is_empty());
    }

    #[test]
    fn who_may_be_using_it() {
        let (e1, e2, e3) = (after(0, 100, ME), after(0, 101, 2), after(0, 3700, ME));
        let (one, two) = (|_: NodeId, _: usize| (e1, ME, e1), |n: NodeId, _: usize| if n > 1 { (e2, 2, e2) } else { (e3, ME, e1) });
        assert!(users(&seen(one), ME).is_empty() && users(&seen(one), 3) == [ME].into());
        assert_eq!(users(&seen(two), ME), [2].into(), "an attempt of ours that ended halfway hides it");
        assert_eq!(users(&seen(two), 3), [ME, 2].into());
        // It left, and later another one had it.
        assert!(users(&seen(|n, _| if n > 1 { (e2, 0, e2) } else { (e1, ME, e1) }), 3).is_empty());
    }

    /// What a node is doing with the disk: what it saw, and then what it asks for.
    struct Attempt {
        epoch: u64,
        nonce: u64,
        since: Option<u64>,
        machine: bool,
        start: bool,
    }

    /// Nodes that take the disk one after another or at once, for their machines or to repair it, with clocks
    /// that do not agree, replicas that do not answer and attempts that end anywhere. A machine only comes back
    /// if no other one has had the disk since, and always if no other node has asked for it.
    fn comings_and_goings(seed: u64) -> [u64; 4] {
        use crate::sim::Rng;
        let mut rng = Rng(seed);
        let mut all = seen(|_, _| (0, 0, 0));
        // Some of them an hour ahead, and any of them may be set right in the middle.
        let mut clocks: Vec<u64> = (0..4).map(|_| 10_000 + rng.below(40) + if rng.chance(30) { 3600 } else { 0 }).collect();
        let mut sessions: Vec<Option<Session>> = vec![None; 4];
        let mut trying: Vec<Option<Attempt>> = (0..4).map(|_| None).collect();
        // Whose machine had it last, and which nodes have seen another one seal since they began.
        let (mut last, mut touched, mut granted) = (0, [false; 4], [0; 4]);
        // `needless`: refused, and nobody else had had it whole.
        let (mut back, mut refused, mut halfway, mut needless, mut whose) = (0, 0, 0, 0, 0);
        for step in 0..60 {
            let me = 1 + rng.below(3) as NodeId;
            let m = me as usize;
            if rng.chance(3) {
                clocks[m] = 10_000 + if rng.chance(50) { 3600 } else { 0 };
            }
            if trying[m].is_none() {
                let mut look = all.clone();
                if rng.chance(50) {
                    look.remove(&(1 + rng.below(3) as NodeId));
                }
                let had = sessions[m].is_some();
                sessions[m].take_if(|s| !still_its(s, &look, me));
                assert!(!had || sessions[m].is_some() || touched[m], "seed {seed}: nobody else had it and it was lost");
                needless += (had && sessions[m].is_none() && whose == me) as u64;
                let top = Daemon::holders(&look).iter().map(|h| floor(h.0)).max().unwrap();
                let epoch = after(top.max(granted[m]), clocks[m] + step / 4, me);
                granted[m] = epoch;
                let start = rng.chance(25);
                if start {
                    let beyond = all.values().flatten().any(|p| p.promised >= epoch);
                    (sessions[m], touched[m]) = (Some(Session { disk: 1, name: String::new(), before: epoch, after: epoch }), beyond);
                }
                let machine = start || rng.chance(60);
                if machine && sessions[m].is_none() {
                    refused += 1;
                    continue;
                }
                if let Some(s) = &mut sessions[m] {
                    s.asks(epoch);
                }
                let since = sessions[m].as_ref().and_then(Session::since);
                trying[m] = Some(Attempt { epoch, nonce: nonce_of(me, rng.below(1 << 40)), since, machine, start });
                continue;
            }
            let a = trying[m].take().unwrap();
            let slow = rng.chance(40);
            let mut whole = true;
            for i in 0..SHARDS as usize {
                let mut inside = vec![];
                for n in 1..=3 {
                    let p = &mut all.get_mut(&n).unwrap()[i];
                    if !(slow && rng.chance(50)) && a.epoch > p.promised {
                        (p.promised, p.nonce) = (a.epoch, a.nonce);
                        inside.push(n);
                    }
                }
                let sealed = inside.iter().map(|n| all[n][i].sealed).max().unwrap_or(0);
                if inside.len() < 2 || a.since.is_some_and(|s| another_had_it(sealed, s, me)) {
                    whole = false;
                    continue;
                }
                let some = if slow { rng.below(4) as usize } else { 3 };
                inside.iter().take(some).for_each(|n| all.get_mut(n).unwrap()[i].sealed = a.epoch);
                (0..4).filter(|o| *o != m && some > 0).for_each(|o| touched[o] = true);
                whole &= some.min(inside.len()) >= 2;
            }
            if !whole {
                halfway += 1;
                // Then the machine is not started.
                sessions[m].take_if(|_| a.start);
                continue;
            }
            if let Some(s) = &mut sessions[m] {
                s.has(a.epoch);
            }
            whose = me;
            if a.machine {
                assert!(a.since.is_none() || last == me, "seed {seed}: the machine of {me} came back after that of {last}");
                back += a.since.is_some() as u64;
                last = me;
            }
        }
        [back, refused, halfway, needless]
    }

    /// OXHIVE_RUNS for more.
    #[test]
    fn nobody_comes_back_over_another() {
        let runs = std::env::var("OXHIVE_RUNS").ok().and_then(|v| v.parse().ok()).unwrap_or(20_000);
        let t = (1..=runs).map(comings_and_goings).fold([0; 4], |a, b| std::array::from_fn(|i| a[i] + b[i]));
        println!("{runs} runs: {} came back, {} refused, {} halfway, {} refused though nobody else had it whole", t[0], t[1], t[2], t[3]);
        assert!(t[..3].iter().all(|n| *n > runs / 2), "{t:?}");
    }
}
