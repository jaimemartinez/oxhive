//! Moves a machine to another node, running or stopped. The disks do not have to be shared.
//!
//! What matters is that at most one side can run the machine and that one complete copy always
//! exists. Both sides keep a record of each move on disk, written before acting on it, and only
//! the source decides: until it has recorded `HandedOver` the machine is its own, and the target
//! never starts it without being told. The whole state machine is in docs/MIGRATION.md.

use super::backup::{Helper, blocking, kill_stray_helper, share_address, share_commands};
use super::*;
use crate::nodes::{Link, Peer};
use crate::tasks::Tasks;
use anyhow::{bail, ensure};
use oxhive_backup::nbd;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::task::JoinSet;

/// How often the source gives signs of life, and how long the target waits for them.
const BEAT: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 2 });
const SILENCE: Duration = Duration::from_secs(if cfg!(test) { 5 } else { 20 });
const ANSWER: Duration = Duration::from_secs(if cfg!(test) { 4 } else { 15 });
/// The machine is stopped meanwhile: beyond this, it goes on at the source.
const SWITCH: Duration = Duration::from_secs(if cfg!(test) { 12 } else { 60 });
/// Without getting any closer to the end: the guest writes faster than the network copies.
const PATIENCE: Duration = Duration::from_secs(180);
const RETRY: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 5 });
const MAX_VARS: u64 = 16 << 20;
const NO_LIMIT: u64 = 1 << 40;

/// Where the tests interrupt a migration.
#[cfg(not(test))]
async fn reached(_: &Path, _: &str) {}
#[cfg(test)]
use tests::reached;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Stage {
    // At the source.
    /// The machine is ours; the target has nothing it could start.
    Copying,
    /// The point of no return: the target may start it, so we do not until it says no.
    HandedOver,
    /// It stays here; the target still has to be told to forget it.
    Kept,
    /// It runs at the target: our copy is no longer needed.
    Moved,
    /// Our copy is out of the way; the target can forget the record.
    Gone,
    // At the target.
    Arriving,
    /// Everything is here, but the source decides.
    Received,
    /// The source gave it to us: from now on it is ours.
    Owned,
    /// It has started (or it was stopped, and is safely here).
    Started,
    /// It never started here and never will.
    Refused,
}
use Stage::*;

#[derive(Clone, Serialize, Deserialize)]
struct Record {
    id: String,
    /// Fingerprint of the other node.
    node: String,
    stage: Stage,
    vm: Vm,
    /// With its memory, or only the disks of a stopped machine.
    live: bool,
    /// It was running, and not paused.
    resume: bool,
    /// Source: its QEMU may still have our jobs and nodes.
    hooked: bool,
    /// Target: the QEMU that waits for it.
    runtime: Option<Runtime>,
}

#[derive(Clone, Default, Serialize)]
struct Progress {
    phase: &'static str,
    done: u64,
    total: u64,
    /// Why it does not go on by itself.
    note: Option<String>,
}

pub(super) struct Move {
    record: Mutex<Record>,
    progress: Mutex<Progress>,
    cancel: AtomicBool,
    /// A task is taking care of it.
    active: AtomicBool,
    /// We have tried to record the hand-over, so the disk may say that it happened.
    handing: AtomicBool,
    /// Its record is gone, and with it the right to write or delete anything. Set under the lock of the record.
    forgotten: AtomicBool,
    /// Decisions about it, one at a time.
    turn: tokio::sync::Mutex<()>,
    arrival: Mutex<Option<Arc<Arrival>>>,
}

/// What the target prepares before the machine is its own.
struct Arrival {
    entry: Arc<Entry>,
    /// Holds the disks of a stopped machine.
    helper: tokio::sync::Mutex<Option<Helper>>,
    disks: nbd::Address,
    memory: nbd::Address,
}

/// What the source says about the machine so that the target can judge.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Offer {
    vm: Vm,
    /// Exact size of each disk, and what they may take up in all.
    disks: Vec<u64>,
    used: u64,
    iso: Option<u64>,
    /// Sizes of the UEFI code and of its variables, if it already has them.
    uefi: Option<(u64, Option<u64>)>,
    live: Option<Live>,
    /// Where the source asks to put the disks.
    #[serde(default)]
    location: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Live {
    version: (u64, u64),
    machine: String,
    accel: String,
    cpu: String,
    processor: Processor,
    running: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Processor {
    model: String,
    features: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "ask", rename_all = "lowercase")]
enum Ask {
    Check { offer: Offer },
    /// Followed by `vars` bytes with the UEFI variables.
    Prepare { id: String, offer: Offer, vars: u64 },
    Ping,
    /// Puts on disk what has been copied so far. The last one closes the disks to the source.
    Flush { last: bool },
    Receive { vm: Vm },
    /// From here on, the connection carries a disk or the memory.
    Stream { id: String, what: What },
    Go { id: String },
    Abort { id: String },
    Forget { id: String },
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum What {
    Disk(usize),
    Memory,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Trip {
    /// Fingerprint of the target.
    pub node: String,
    /// MiB per second; without limit by default.
    #[serde(default)]
    pub limit_mib: Option<u64>,
    /// Seconds without getting closer to the end before giving up.
    #[serde(default)]
    pub patience_secs: Option<u64>,
    /// Storage location of the target for its disks; none for its data folder.
    #[serde(default)]
    pub location: Option<String>,
}

enum Outcome {
    Done,
    /// The machine is again at the source.
    Back(String),
    /// Nobody starts it until this is known.
    Unknown(String),
}

/// Whoever runs the machine during the copy, or an auxiliary QEMU if it is stopped.
enum Engine {
    Vm(Arc<Entry>),
    Helper(Box<tokio::sync::Mutex<Helper>>),
}

impl Engine {
    async fn exec(&self, cmd: &str, args: Value) -> anyhow::Result<Value> {
        let args = Some(args).filter(|a| !a.is_null());
        match self {
            Engine::Vm(e) => e.qmp(cmd, args).await.map_err(plain),
            Engine::Helper(h) => h.lock().await.exec(cmd, args).await,
        }
    }

    /// Our mirrors, in order. One that is missing is an error.
    async fn mirrors(&self, count: usize) -> anyhow::Result<Vec<Value>> {
        let all = self.exec("query-jobs", Value::Null).await?;
        let find = |i: usize| all.as_array()?.iter().find(|j| j["id"] == mirror(i)).cloned();
        (0..count).map(|i| find(i).with_context(|| format!("QEMU stopped copying disk {i}"))).collect()
    }
}

/// Releases the move even if its task dies; then `follow_moves` takes over.
struct Active(Arc<Move>);

impl Active {
    fn new(m: &Arc<Move>) -> Option<Self> {
        (!m.active.swap(true, Ordering::SeqCst)).then(|| Self(m.clone()))
    }
}

impl Drop for Active {
    fn drop(&mut self) {
        self.0.active.store(false, Ordering::SeqCst);
    }
}

impl Move {
    fn new(record: Record) -> Arc<Self> {
        Arc::new(Self {
            record: Mutex::new(record),
            progress: Default::default(),
            cancel: Default::default(),
            active: Default::default(),
            handing: Default::default(),
            forgotten: Default::default(),
            turn: Default::default(),
            arrival: Default::default(),
        })
    }

    fn record(&self) -> Record {
        self.record.lock().unwrap().clone()
    }

    fn stage(&self) -> Stage {
        self.record.lock().unwrap().stage
    }

    pub(super) fn is_of(&self, vm: u32) -> bool {
        self.record.lock().unwrap().vm.id == vm
    }

    /// The machine must not be touched here.
    fn fences(&self) -> bool {
        let r = self.record.lock().unwrap();
        matches!(r.stage, Copying | HandedOver | Moved | Gone) || r.stage == Kept && r.hooked
    }

    fn phase(&self, phase: &'static str, done: u64, total: u64) {
        *self.progress.lock().unwrap() = Progress { phase, done, total, note: None };
    }

    fn note(&self, note: String) {
        self.progress.lock().unwrap().note = Some(note);
    }

    fn go_on(&self) -> anyhow::Result<()> {
        ensure!(!self.cancel.load(Ordering::SeqCst), "Migration cancelled");
        Ok(())
    }

    fn arrival(&self) -> Option<Arc<Arrival>> {
        self.arrival.lock().unwrap().clone()
    }

    /// Asks the target without making a cancellation wait for the answer.
    async fn ask(&self, link: &mut Link, q: Ask, limit: Duration) -> anyhow::Result<Value> {
        let cancelled = async {
            while self.go_on().is_ok() {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        };
        tokio::select! {
            r = link.ask(&q, limit) => r,
            _ = cancelled => bail!("Migration cancelled"),
        }
    }
}

fn plain(e: Error) -> anyhow::Error {
    anyhow::anyhow!(e.message)
}

fn without_places(vm: &mut Vm) {
    vm.disks.iter_mut().for_each(|d| d.place = None);
}

fn mirror(disk: usize) -> String {
    format!("mirror{disk}")
}

/// A record that must survive a power cut: whoever reads it decides who runs the machine.
fn write_durable(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    write_atomic(path, bytes)?;
    // The rename has to reach the disk too.
    if cfg!(unix) { sync_dir(path.parent().context("no folder")?) } else { sync_file(path) }
}

fn sync_file(path: &Path) -> anyhow::Result<()> {
    Ok(std::fs::OpenOptions::new().write(true).open(path)?.sync_all()?)
}

fn sync_dir(path: &Path) -> anyhow::Result<()> {
    if cfg!(unix) {
        std::fs::File::open(path)?.sync_all()?;
    }
    Ok(())
}

fn missing(r: &std::io::Result<()>) -> bool {
    r.as_ref().is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
}

fn remove_dir(path: &Path) -> anyhow::Result<()> {
    let r = std::fs::remove_dir_all(path);
    if missing(&r) { Ok(()) } else { r.with_context(|| format!("could not delete {}", path.display())) }
}

/// In the folder of a machine that arrives, the id of its move. The number of a machine is used again,
/// so it does not tell whose folder it is.
const MARK: &str = "arrived.move";

fn came_with(dir: &Path, id: &str) -> bool {
    std::fs::read_to_string(dir.join(MARK)).is_ok_and(|t| t == id)
}

/// Where the folder of an arrival is made and deleted, so that with its number it is always whole.
fn aside(dir: &Path, id: &str) -> PathBuf {
    dir.with_file_name(format!(".move-{id}"))
}

/// On Windows the files stay open for a moment after a process ends, and others look at the new ones.
fn insist(f: impl Fn() -> anyhow::Result<()>) -> anyhow::Result<()> {
    (0..20).find_map(|_| f().ok().or_else(|| { std::thread::sleep(Duration::from_millis(100)); None })).map_or_else(&f, Ok)
}

fn make_arrival(dir: &Path, id: &str) -> anyhow::Result<()> {
    let new = aside(dir, id);
    std::fs::create_dir(&new)?;
    write_durable(&new.join(MARK), id.as_bytes())?;
    insist(|| {
        ensure!(!dir.exists(), "{} already exists", dir.display());
        Ok(std::fs::rename(&new, dir)?)
    })?;
    sync_dir(new.parent().context("a folder without a place")?)
}

/// Deletes what arrived with a move, and nothing else that has the same number.
fn remove_arrival(dir: &Path, id: &str) -> anyhow::Result<()> {
    let old = aside(dir, id);
    if came_with(dir, id) {
        std::fs::rename(dir, &old).with_context(|| format!("could not delete {}", dir.display()))?;
        sync_dir(old.parent().context("a folder without a place")?)?;
    }
    remove_dir(&old)
}

/// Whether the process is still the QEMU we started, and not another one with its number.
fn is_alive(rt: &Runtime, kill: bool) -> bool {
    let pid = Pid::from_u32(rt.pid);
    let mut sys = System::new();
    let kind = ProcessRefreshKind::nothing().with_cmd(sysinfo::UpdateKind::Always);
    sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), true, kind);
    let option = qemu::qmp_option(&rt.qmp);
    let Some(p) = sys.process(pid).filter(|p| p.cmd().iter().any(|a| a.to_string_lossy() == option)) else {
        return false;
    };
    if kill {
        p.kill();
        p.wait();
    }
    !kill
}

/// The files of a machine that a migration moves or can do without.
fn is_known(name: &str) -> bool {
    let numbered = |prefix: &str, suffix: &str| {
        name.strip_prefix(prefix).and_then(|n| n.strip_suffix(suffix)).is_some_and(|n| n.parse::<usize>().is_ok())
    };
    ["config.json", "runtime.json", "efi-vars.fd", "screen.png", "qemu.log", "helper.log", "helper.pid", "seed.iso", "efi-vars.old.fd", "moving.json", MARK].contains(&name)
        || name.ends_with(".sock")
        || name.ends_with(".tmp")
        || numbered("disk-", ".qcow2")
}

fn processor() -> Processor {
    let info = std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
    let find = |key: &str| info.lines().find(|l| l.starts_with(key)).and_then(|l| l.split_once(':')).map_or(String::new(), |(_, v)| v.trim().into());
    Processor { model: find("model name"), features: find("flags") }
}

fn gib(n: u64) -> String {
    format!("{:.1} GiB", n as f64 / (1u64 << 30) as f64)
}

trait Pipe: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Pipe for T {}

async fn dial(address: &nbd::Address) -> anyhow::Result<Box<dyn Pipe>> {
    Ok(match address {
        nbd::Address::Tcp(port) => {
            let s = tokio::net::TcpStream::connect(("127.0.0.1", *port)).await?;
            s.set_nodelay(true)?;
            Box::new(s)
        }
        #[cfg(unix)]
        nbd::Address::Unix(path) => Box::new(tokio::net::UnixStream::connect(path).await?),
        #[cfg(not(unix))]
        nbd::Address::Unix(_) => bail!("Unix sockets are not available on this system"),
    })
}

async fn join(mut a: impl Pipe, mut b: impl Pipe) {
    let _ = tokio::io::copy_bidirectional_with_sizes(&mut a, &mut b, 1 << 18, 1 << 18).await;
}

/// Where a QEMU of this machine can reach us or wait for us, never from outside.
fn local_address(dir: &Path, name: &str) -> anyhow::Result<nbd::Address> {
    Ok(match Manager::endpoint_in(dir, name)? {
        Endpoint::Tcp(port) => nbd::Address::Tcp(port),
        Endpoint::Unix(path) => {
            let _ = std::fs::remove_file(&path);
            nbd::Address::Unix(path.into())
        }
    })
}

fn migration_uri(address: &nbd::Address) -> String {
    match address {
        nbd::Address::Tcp(port) => format!("tcp:127.0.0.1:{port}"),
        nbd::Address::Unix(path) => format!("unix:{}", path.display()),
    }
}

/// Takes one connection of the local QEMU and carries it to the target. It ends with `tunnels`.
async fn tunnel(tunnels: &mut JoinSet<()>, mut link: Link, id: &str, what: What, dir: &Path) -> anyhow::Result<nbd::Address> {
    link.ask(&Ask::Stream { id: id.into(), what }, ANSWER).await?;
    let name = match what {
        What::Disk(i) => format!("move{i}.sock"),
        What::Memory => "move.sock".into(),
    };
    #[cfg(unix)]
    {
        let path = dir.join(name);
        let _ = std::fs::remove_file(&path);
        let l = tokio::net::UnixListener::bind(&path)?;
        tunnels.spawn(async move {
            if let Ok((s, _)) = l.accept().await {
                drop(l);
                join(s, link.0).await;
            }
        });
        Ok(nbd::Address::Unix(path))
    }
    #[cfg(not(unix))]
    {
        let _ = (dir, name);
        let l = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
        let port = l.local_addr()?.port();
        tunnels.spawn(async move {
            if let Ok((s, _)) = l.accept().await {
                drop(l);
                let _ = s.set_nodelay(true);
                join(s, link.0).await;
            }
        });
        Ok(nbd::Address::Tcp(port))
    }
}

/// Notices that something stopped getting smaller.
struct Watch {
    least: u64,
    since: Instant,
    patience: Duration,
}

impl Watch {
    fn new(patience: Duration) -> Self {
        Self { least: u64::MAX, since: Instant::now(), patience }
    }

    fn see(&mut self, left: u64, what: &str) -> anyhow::Result<()> {
        if left < self.least {
            (self.least, self.since) = (left, Instant::now());
        }
        ensure!(self.since.elapsed() < self.patience, "The machine changes its {what} faster than the network copies it; try with less load, without a speed limit or with the machine stopped");
        Ok(())
    }
}

impl Entry {
    /// Nobody is moving it to another node, or it has just arrived.
    pub(super) fn require_here(&self) -> Result<()> {
        match &*self.moving.lock().unwrap() {
            Some(m) if m.fences() => Err(Error::conflict(match m.stage() {
                Copying | Kept => "This machine is being moved to another node: wait for it or cancel it",
                HandedOver => "This machine was handed over to another node and it is not known whether it runs there. Starting it here too could damage its data: decide what to do with the migration first",
                _ => "This machine is now on another node; this copy is being deleted",
            })),
            _ => Ok(()),
        }
    }

    /// For what takes part in the hand-over: while the copy lasts, the machine can still be switched off.
    pub(super) fn require_not_handed(&self) -> Result<()> {
        let copying = self.moving.lock().unwrap().as_ref().is_some_and(|m| m.stage() == Copying);
        if copying { Ok(()) } else { self.require_here() }
    }

    /// The other node still has the only other copy, and has not been told that this one is good.
    pub(super) fn require_settled(&self) -> Result<()> {
        match &*self.moving.lock().unwrap() {
            Some(m) if m.stage() == Owned => Err(Error::conflict("This machine arrived from another node and has not started here yet: start it, or decide what to do with the migration")),
            _ => Ok(()),
        }
    }

    pub(super) fn migration(&self, m: &Manager) -> Option<Value> {
        self.moving.lock().unwrap().as_ref().map(|x| m.view_move(x))
    }
}

/// Where the folder of a machine that left waits to be deleted.
fn trash(data: &Path, id: &str) -> PathBuf {
    data.join("vms").join(format!(".moved-{id}"))
}

/// Reads the records and finishes what does not need anybody else. Called before the machines are read.
pub(super) fn load(data: &Path, storage: &storage::Storage) -> anyhow::Result<BTreeMap<String, Arc<Move>>> {
    let folder = data.join("moves");
    std::fs::create_dir_all(&folder)?;
    let mut all = BTreeMap::new();
    for f in std::fs::read_dir(&folder)? {
        let path = f?.path();
        if path.extension().is_none_or(|x| x != "json") {
            continue;
        }
        let damaged = || format!("damaged record of a migration: {}", path.display());
        let mut r: Record = serde_json::from_slice(&std::fs::read(&path)?).with_context(damaged)?;
        let dir = data.join("vms").join(r.vm.id.to_string());
        // The number may be of another machine by now, or of this one after coming again.
        let clear = |r: &Record| {
            if came_with(&dir, &r.id) {
                kill_stray_helper(&dir);
                storage.forget(data, &r.vm)?;
            } else if dir.exists() && !dir.join("config.json").exists() {
                eprintln!("Warning: {} may be from a migration that did not end. Nothing says so for certain, so it is not deleted", dir.display());
            }
            remove_arrival(&dir, &r.id)
        };
        let before = r.stage;
        let alive = r.runtime.as_ref().is_some_and(|rt| is_alive(rt, false));
        match r.stage {
            Arriving => {
                if let Some(rt) = &r.runtime {
                    is_alive(rt, true);
                }
                match clear(&r) {
                    Ok(()) => { std::fs::remove_file(&path)?; continue }
                    Err(e) => eprintln!("Warning: {e:#}"),
                }
            }
            // Its memory was here and nowhere else in motion: the source still has everything.
            Received if r.live && !alive => r.stage = Refused,
            // Once it was taken out, whatever has its number is another one.
            Moved if !dir.exists() || trash(data, &r.id).exists() => r.stage = Gone,
            Owned if dir.exists() => {
                if !dir.join("config.json").exists() {
                    write_durable(&dir.join("config.json"), &serde_json::to_vec_pretty(&r.vm)?)?;
                }
                if let Some(rt) = r.runtime.as_ref().filter(|_| alive) {
                    write_atomic(&dir.join("runtime.json"), &serde_json::to_vec(rt)?)?;
                }
            }
            _ => {}
        }
        if r.stage != before {
            write_durable(&path, &serde_json::to_vec_pretty(&r)?)?;
        }
        if r.stage == Refused {
            // Its volumes too. If it is told twice, those that a machine has are not deleted.
            if let Err(e) = clear(&r) {
                eprintln!("Warning: {e:#}");
            }
        }
        let m = Move::new(r.clone());
        if r.stage == Received {
            // The disks are closed already, so nobody will connect to these addresses.
            let none = nbd::Address::Tcp(0);
            let entry = Entry::new(r.vm.clone(), r.runtime.clone());
            *m.arrival.lock().unwrap() = Some(Arc::new(Arrival { entry, helper: Default::default(), disks: none.clone(), memory: none }));
        }
        all.insert(r.id, m);
    }
    Ok(all)
}

/// Ties each unsettled move to its machine, so that nobody touches it until it is settled.
pub(super) fn attach(moves: &BTreeMap<String, Arc<Move>>, vms: &BTreeMap<u32, Arc<Entry>>) {
    for m in moves.values().filter(|m| m.fences() && m.stage() != Gone || m.stage() == Owned) {
        if let Some(e) = vms.get(&m.record().vm.id) {
            *e.moving.lock().unwrap() = Some(m.clone());
        }
    }
}

impl Manager {
    // ---- Records ----

    fn move_file(&self, id: &str) -> PathBuf {
        self.data.join("moves").join(format!("{id}.json"))
    }

    fn find_move(&self, id: &str) -> Option<Arc<Move>> {
        self.moves.lock().unwrap().get(id).cloned()
    }

    fn all_moves(&self) -> Vec<Arc<Move>> {
        self.moves.lock().unwrap().values().cloned().collect()
    }

    /// The machines from other nodes that are not in their place here yet.
    pub(super) fn arriving(&self) -> Vec<Vm> {
        self.all_moves().iter().map(|m| m.record()).filter(|r| matches!(r.stage, Arriving | Received | Owned)).map(|r| r.vm).collect()
    }

    /// Machines on their way: their number, the other node and whether they come here.
    pub(super) fn bound(&self) -> Vec<(u32, String, bool)> {
        let way = |r: Record| match r.stage {
            Copying | HandedOver | Moved | Gone => Some((r.vm.id, r.node, false)),
            Arriving | Received | Owned | Started => Some((r.vm.id, r.node, true)),
            Kept | Refused => None,
        };
        self.all_moves().iter().filter_map(|m| way(m.record())).collect()
    }

    /// Changes the record, first on disk.
    fn mark(&self, m: &Move, f: impl FnOnce(&mut Record)) -> anyhow::Result<()> {
        let mut now = m.record.lock().unwrap();
        ensure!(!m.forgotten.load(Ordering::SeqCst), "that migration is over");
        let mut new = now.clone();
        f(&mut new);
        write_durable(&self.move_file(&new.id), &serde_json::to_vec_pretty(&new)?).context("could not record the migration")?;
        *now = new;
        self.check_ports();
        Ok(())
    }

    fn drop_move(&self, m: &Move) -> anyhow::Result<()> {
        let r = m.record.lock().unwrap();
        let (id, dir) = (r.id.clone(), self.vm_dir(r.vm.id));
        let gone = std::fs::remove_file(self.move_file(&id));
        if !missing(&gone) {
            gone?;
        }
        m.forgotten.store(true, Ordering::SeqCst);
        drop(r);
        if came_with(&dir, &id) {
            // It is a machine like any other now.
            let _ = std::fs::remove_file(dir.join(MARK));
        }
        self.moves.lock().unwrap().remove(&id);
        Ok(())
    }

    fn unfence(&self, m: &Arc<Move>) {
        if let Ok(e) = self.entry(m.record().vm.id) {
            let mut moving = e.moving.lock().unwrap();
            if moving.as_ref().is_some_and(|x| Arc::ptr_eq(x, m)) {
                *moving = None;
            }
        }
    }

    fn view_move(&self, m: &Move) -> Value {
        let (r, p) = (m.record(), m.progress.lock().unwrap().clone());
        // What it says is only pending if nothing is taking care of it.
        let decide = match r.stage {
            HandedOver => !m.active.load(Ordering::SeqCst),
            Received => true,
            Owned => p.note.is_some(),
            _ => false,
        };
        json!({
            "id": r.id, "vm": r.vm.id, "name": r.vm.settings.name, "node": self.nodes.name(&r.node), "stage": r.stage, "live": r.live,
            "phase": p.phase, "done": p.done, "total": p.total, "note": p.note, "decide": decide,
        })
    }

    /// This node, the ones it is paired with and the moves that are not settled.
    pub fn nodes_view(&self) -> Value {
        let mut v = self.nodes.view();
        let settled = |m: &Arc<Move>| matches!(m.stage(), Started | Refused);
        v["moves"] = self.all_moves().iter().filter(|m| !settled(m)).map(|m| self.view_move(m)).collect();
        v
    }

    pub fn unpair(&self, fingerprint: &str) -> Result<()> {
        let with: Vec<_> = self.all_moves().into_iter().filter(|m| m.record().node == fingerprint).collect();
        if let Some(m) = with.iter().find(|m| m.fences() && m.stage() != Gone || matches!(m.stage(), Arriving | Received | Owned)) {
            return Err(Error::conflict(format!("The migration of machine {} with that node is not settled", m.record().vm.id)));
        }
        self.nodes.unpair(fingerprint)?;
        // On this side they are settled: only the other one was left to be told.
        Ok(with.iter().try_for_each(|m| self.drop_move(m))?)
    }

    // ---- Prior check ----

    async fn versions(&self) -> anyhow::Result<((u64, u64), Vec<String>)> {
        let run = async |args: &[&str]| {
            let mut cmd = Command::new(&self.tools.system);
            cmd.args(args).stdin(Stdio::null()).kill_on_drop(true);
            qemu::detach(&mut cmd);
            let out = tokio::time::timeout(Duration::from_secs(20), cmd.output()).await.context("QEMU does not answer")??;
            anyhow::Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        };
        let version = run(&["--version"]).await?;
        let number = version.split_whitespace().skip_while(|w| *w != "version").nth(1).unwrap_or_default();
        let mut parts = number.split('.').map(|n| n.parse::<u64>().ok());
        let (Some(Some(major)), Some(Some(minor))) = (parts.next(), parts.next()) else { bail!("cannot read the version of QEMU") };
        let machines = run(&["-machine", "help"]).await?.lines().filter_map(|l| l.split_whitespace().next()).map(Into::into).collect();
        Ok(((major, minor), machines))
    }

    /// Describes the machine, with everything on this side that prevents moving it. Changes nothing.
    async fn offer(&self, e: &Entry) -> Result<(Offer, Vec<String>)> {
        let (mut vm, dir) = (e.vm(), self.vm_dir(e.vm().id));
        let mut no = vec![];
        if self.has_disk_move(vm.id) {
            no.push("A disk of it is being moved to another storage location".into());
        }
        if let Err(linked) = self.require_unlinked(vm.id) {
            no.push(format!("{}, so they would stop working", linked.message));
        }
        if vm.settings.tpm {
            no.push("It has a TPM, and what the guest encrypts with it would be lost: a migration does not move it yet".into());
        }
        for f in std::fs::read_dir(&dir)? {
            let name = f?.file_name().to_string_lossy().into_owned();
            if !is_known(&name) && !(vm.settings.tpm && name.starts_with("tpm")) {
                no.push(format!("The folder of the machine contains {name}, which a migration does not know how to move"));
            }
        }
        let mut images = vec![];
        if e.runtime().is_some() {
            let all = e.qmp("query-block", None).await?;
            for i in 0..vm.disks.len() {
                let b = all.as_array().and_then(|l| l.iter().find(|b| b["device"] == format!("disk{i}")));
                images.push(b.map(|b| b["inserted"]["image"].clone()).unwrap_or_default());
            }
        } else {
            for d in self.drives(&vm).await? {
                let out = qemu::img(&self.tools, ["info".as_ref(), "--output=json".as_ref(), d.path.as_os_str()]).await?;
                images.push(serde_json::from_str(&out)?);
            }
        }
        // The locations of this node mean nothing there.
        without_places(&mut vm);
        let mut offer = Offer { disks: vec![], used: 0, iso: None, uefi: None, live: None, location: None, vm };
        let mut names = std::collections::BTreeSet::new();
        for (i, image) in images.iter().enumerate() {
            let size = image["virtual-size"].as_u64().ok_or_else(|| Error::conflict(format!("QEMU does not report disk {i}")))?;
            // One based on another image is copied whole.
            let whole = image.get("backing-filename").is_some();
            // QEMU does not know what a volume takes up.
            let volume = self.disk_file(&e.vm(), i).ok().filter(|p| storage::is_volume(p));
            let used = if let Some(p) = volume { self.stored(&p).await.ok() } else { image["actual-size"].as_u64() };
            offer.used += used.filter(|_| !whole).unwrap_or(size);
            offer.disks.push(size);
            names.extend(snapshots_in(image).into_iter().map(|s| s.name));
        }
        if !names.is_empty() {
            let names = names.into_iter().collect::<Vec<_>>().join(", ");
            no.push(format!("It has snapshots, which would be lost: {names}. Delete them first"));
        }
        if let Some(iso) = &offer.vm.settings.iso {
            offer.iso = std::fs::metadata(self.iso_dir().join(iso)).ok().map(|m| m.len());
        }
        if offer.vm.settings.firmware == Firmware::Uefi {
            let vars = std::fs::metadata(qemu::vars_path(&dir)).ok().map(|m| m.len());
            let code = self.firmware(&offer.vm.settings).ok().and_then(|(code, _)| std::fs::metadata(code).ok()).map_or(0, |m| m.len());
            offer.uefi = Some((code, vars));
        }
        if e.runtime().is_some() {
            let live = self.describe(e, &mut no).await?;
            offer.live = Some(live);
        }
        Ok((offer, no))
    }

    async fn describe(&self, e: &Entry, no: &mut Vec<String>) -> Result<Live> {
        let status = e.qmp("query-status", None).await?["status"].as_str().unwrap_or_default().to_string();
        if status != "running" && status != "paused" {
            no.push(format!("The machine must be running, paused or stopped, and QEMU says it is {status}"));
        }
        let m = e.qmp("query-migrate", None).await?;
        for r in m["blocked-reasons"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            no.push(format!("QEMU cannot move this machine while it runs, only stopped: {}", r.trim()));
        }
        let v = e.qmp("query-version", None).await?["qemu"].take();
        let machine = e.qmp("qom-get", Some(json!({ "path": "/machine", "property": "type" }))).await?;
        let cpus = e.qmp("query-cpus-fast", None).await?;
        let cpu = e.qmp("qom-get", Some(json!({ "path": cpus[0]["qom-path"], "property": "type" }))).await?;
        let accel = match e.qmp("query-accelerators", None).await {
            Ok(a) => a["enabled"].as_str().unwrap_or_default().to_string(),
            // Before QEMU 10.
            Err(_) => if e.qmp("query-kvm", None).await?["enabled"] == true { "kvm" } else { "tcg" }.into(),
        };
        let name = |v: &Value, suffix: &str| v.as_str().unwrap_or_default().trim_end_matches(suffix).to_string();
        Ok(Live {
            version: (v["major"].as_u64().unwrap_or(0), v["minor"].as_u64().unwrap_or(0)),
            machine: name(&machine, "-machine"),
            accel,
            cpu: name(&cpu, "-x86_64-cpu"),
            processor: processor(),
            running: status == "running",
        })
    }

    /// Everything on this side that prevents receiving the machine. Changes nothing.
    async fn objections(&self, o: &Offer) -> Vec<String> {
        let (vm, s) = (&o.vm, &o.vm.settings);
        let mut no = vec![];
        if let Err(e) = s.validate() {
            no.push(e.message);
        }
        if let Err(e) = self.check_security(s) {
            no.push(e.message);
        }
        if vm.disks.iter().any(|d| d.place.is_some()) || vm.disks.len() > MAX_DISKS || vm.disks.len() != o.disks.len() || vm.disks.iter().any(|d| d.validate().is_err()) {
            no.push("Its disks are not valid here".into());
        }
        if let Err(e) = self.pick_id(Some(vm.id)) {
            no.push(e.message);
        }
        match (&s.iso, o.iso) {
            (Some(iso), Some(size)) => match std::fs::metadata(self.iso_dir().join(iso)) {
                Ok(m) if m.len() == size => {}
                Ok(_) => no.push(format!("ISO {iso} is a different file here")),
                Err(_) => no.push(format!("ISO {iso} is missing: upload it, or remove it from the machine")),
            },
            (Some(iso), None) => no.push(format!("ISO {iso} is missing at the source")),
            _ => {}
        }
        let space = o.used + (1 << 30);
        let free = match &o.location {
            None => free_space(&self.data),
            Some(l) => match self.storage.site(Some(l)) {
                Ok(site) => self.free_in(&site).await.map_err(plain),
                Err(e) => Err(plain(e)),
            },
        };
        match free {
            Ok(free) if free < space => no.push(format!("Not enough space: it needs {} and there are {} free", gib(space), gib(free))),
            Ok(_) => {}
            Err(e) if o.location.is_some() => no.push(format!("{e:#}")),
            Err(_) => no.push("Cannot find out how much space is free".into()),
        }
        let (available, total) = {
            let mut sys = self.sys.lock().unwrap();
            sys.refresh_memory();
            (sys.available_memory(), sys.total_memory())
        };
        let memory = s.memory_mib << 20;
        if o.live.is_some() && memory + (128 << 20) > available {
            no.push(format!("Not enough memory: the machine has {} and there are {} available", gib(memory), gib(available)));
        } else if memory > total {
            no.push(format!("The machine has {} of memory, more than this node", gib(memory)));
        }
        for c in &s.networks {
            if let Network::Bridge { bridge } = &c.network
                && !Path::new("/sys/class/net").join(bridge).join("bridge").exists()
            {
                no.push(format!("Bridge {bridge} does not exist"));
            }
        }
        if let Err(e) = self.check_networks(vm).await {
            no.push(e.message);
        }
        for f in s.forwards() {
            if std::net::TcpListener::bind(("127.0.0.1", f.host)).is_err() {
                no.push(format!("Host port {} is in use", f.host));
            }
        }
        if let Some((other, mac)) = self.address_clash(vm) {
            no.push(format!("Machine {other} is running with the same network address, {mac}"));
        }
        if let Some((code, vars)) = o.uefi {
            let size = |p: &Path| std::fs::metadata(p).map_or(0, |m| m.len());
            match self.firmware(s) {
                Err(e) if !s.secure_boot => no.push(e.message),
                Ok((c, v)) if vars.is_some_and(|vars| (code, vars) != (size(c), qemu::template_len(v))) => no.push("The UEFI firmware is of a different kind".into()),
                _ => {}
            }
        }
        if let Some(live) = &o.live {
            match self.versions().await {
                Ok((version, machines)) => no.extend(self.incompatible(live, version, &machines)),
                Err(e) => no.push(format!("Cannot check QEMU: {e:#}")),
            }
        }
        no
    }

    fn incompatible(&self, live: &Live, version: (u64, u64), machines: &[String]) -> Vec<String> {
        let mut no = vec![];
        let text = |v: (u64, u64)| format!("{}.{}", v.0, v.1);
        // `max` is whatever that QEMU offers on that processor: nothing else guarantees the same.
        let exact = ["max", "host"].contains(&live.cpu.as_str());
        if version < live.version || exact && version != live.version {
            let need = if exact { "the same version" } else { "the same version or a later one" };
            no.push(format!("It has QEMU {} and the machine runs on {}: a running machine needs {need}", text(version), text(live.version)));
        }
        if !machines.contains(&live.machine) {
            no.push(format!("Its QEMU does not support machine type {}", live.machine));
        }
        if !self.accel.contains(&live.accel) || live.accel == "kvm" && std::fs::OpenOptions::new().read(true).write(true).open("/dev/kvm").is_err() {
            no.push(format!("A running machine that uses {} needs it on both nodes", live.accel));
        }
        if live.accel != "tcg" {
            let here = processor();
            if here != live.processor {
                no.push(if here.model == live.processor.model { format!("The processors, {}, do not offer the same features", here.model) } else {
                    format!("The processors are different: {} here and {} at the source", here.model, live.processor.model)
                });
            }
        }
        no
    }

    /// Asks both sides whether the machine can be moved, and lists every reason why it cannot.
    pub async fn check_migration(&self, id: u32, node: &str, location: Option<String>) -> Result<Value> {
        let e = self.entry(id)?;
        let peer = self.nodes.peer(node)?;
        let Ok(_op) = e.op.try_lock() else {
            return Ok(json!({ "live": e.runtime().is_some(), "reasons": ["Another operation on this machine is under way"] }));
        };
        let (mut offer, mut reasons) = self.offer(&e).await?;
        offer.location = location;
        if let Err(busy) = e.require_idle() {
            reasons.push(busy.message);
        }
        let live = offer.live.as_ref().is_some_and(|l| l.running);
        let used = offer.used;
        match self.objections_of(&peer, offer).await {
            Ok(theirs) => reasons.extend(theirs.into_iter().map(|r| format!("On {}: {r}", peer.name))),
            Err(e) => reasons.push(format!("{e:#}")),
        }
        Ok(json!({ "live": live, "used": used, "reasons": reasons }))
    }

    async fn objections_of(&self, peer: &Peer, offer: Offer) -> anyhow::Result<Vec<String>> {
        let cut = self.cut_off_at(&peer.fingerprint, &offer.vm);
        if !cut.is_empty() {
            return Ok(cut);
        }
        let mut link = self.nodes.connect(peer).await?;
        let r = link.try_ask(&Ask::Check { offer }, Duration::from_secs(60)).await;
        let r = r.with_context(|| format!("{} did not accept the connection: is this node paired there too?", peer.name))?;
        Ok(serde_json::from_value(r.map_err(|e| anyhow::anyhow!(e))?)?)
    }

    // ---- Source ----

    pub async fn migrate(self: &Arc<Self>, id: u32, trip: Trip) -> Result<String> {
        if trip.limit_mib.is_some_and(|l| !(1..=1 << 20).contains(&l)) {
            return Err(Error::bad("The speed limit is at least 1 MiB per second"));
        }
        let e = self.entry(id)?;
        let peer = self.nodes.peer(&trip.node)?;
        let op = e.op.lock().await;
        e.require_idle()?;
        self.release(&e).await?;
        self.entry(id)?;
        let (mut offer, mut reasons) = self.offer(&e).await?;
        offer.location = trip.location.clone();
        if reasons.is_empty() {
            reasons = self.objections_of(&peer, offer.clone()).await?.into_iter().map(|r| format!("On {}: {r}", peer.name)).collect();
        }
        if !reasons.is_empty() {
            return Err(Error::conflict(reasons.join(". ")));
        }
        self.cancel_autostart(id);
        let m = Move::new(Record {
            id: crate::auth::random_hex(16)?,
            node: peer.fingerprint.clone(),
            stage: Copying,
            vm: offer.vm.clone(),
            live: offer.live.is_some(),
            resume: offer.live.as_ref().is_some_and(|l| l.running),
            hooked: offer.live.is_some(),
            runtime: None,
        });
        let _active = Active::new(&m);
        self.mark(&m, |_| ())?;
        self.moves.lock().unwrap().insert(m.record().id, m.clone());
        *e.moving.lock().unwrap() = Some(m.clone());
        drop(op);

        let result = self.carry(&e, &m, &peer, offer, &trip).await;
        let stopped = match result {
            Ok(stopped) => stopped,
            Err(err) => {
                let switched_off = m.record().live && e.runtime().is_none_or(|rt| self.probe(rt.pid).is_none());
                let _turn = m.turn.lock().await;
                let kept = self.keep(&m).await;
                let why = if m.go_on().is_err() { "Migration cancelled".into() } else if switched_off { "The machine was switched off during the migration".into() } else { format!("{err:#}") };
                return Err(Error::conflict(match kept {
                    Ok(()) => format!("{why}. The machine stays on this node, as it was"),
                    Err(e) => format!("{why}. The machine stays on this node, but it could not be left as it was yet: {e:#}"),
                }));
            }
        };
        // The machine is stopped on both sides, so this cannot wait for the next round.
        let since = Instant::now();
        loop {
            match self.settle(&m).await {
                Ok(Outcome::Done) => break,
                Ok(Outcome::Back(why)) => return Err(Error::conflict(format!("{why}. The machine goes on at this node"))),
                pending if since.elapsed() > SWITCH / 2 => {
                    let why = match pending {
                        Ok(Outcome::Unknown(why)) => why,
                        Err(e) => format!("{e:#}"),
                        _ => String::new(),
                    };
                    return Err(Error::conflict(format!("{why}. It is not known whether the machine runs on {}, so it is not started here. This goes on trying to find out; you can also decide", peer.name)));
                }
                _ => tokio::time::sleep(Duration::from_millis(500)).await,
            }
        }
        let pause = match stopped {
            Some(t) => format!(". The machine was stopped for {} ms", t.as_millis()),
            None if m.record().resume => ". The connection failed at the end, so it is not known how long the machine was stopped".into(),
            None => String::new(),
        };
        Ok(format!("Now on {}{pause}", peer.name))
    }

    /// Copies everything and records the hand-over. Any error before that leaves the machine ours.
    /// Returns how long the machine was stopped, if it ran and the target said at once that it runs.
    async fn carry(self: &Arc<Self>, e: &Arc<Entry>, m: &Arc<Move>, peer: &Peer, offer: Offer, trip: &Trip) -> anyhow::Result<Option<Duration>> {
        let r = m.record();
        let (dir, count) = (self.vm_dir(r.vm.id), r.vm.disks.len());
        let patience = trip.patience_secs.map_or(PATIENCE, Duration::from_secs);
        let limit = trip.limit_mib.map(|l| l << 20);
        m.phase("preparing", 0, 0);
        let mut link = self.nodes.connect(peer).await?;
        let vars = if offer.uefi.is_some_and(|(_, vars)| vars.is_some()) { std::fs::read(qemu::vars_path(&dir))? } else { vec![] };
        link.send(&Ask::Prepare { id: r.id.clone(), offer, vars: vars.len() as u64 }).await?;
        link.0.write_all(&vars).await?;
        m.ask(&mut link, Ask::Ping, Duration::from_secs(120)).await?;

        reached(&self.data, "source prepared").await;

        let engine = if r.live { Engine::Vm(e.clone()) } else {
            let images: Vec<_> = self.drives(&e.vm()).await.map_err(plain)?.into_iter().map(|d| d.path).collect();
            Engine::Helper(Box::new(tokio::sync::Mutex::new(self.helper(&dir, &images, false).await?.0)))
        };
        let mut tunnels = JoinSet::new();
        for i in 0..count {
            let local = tunnel(&mut tunnels, self.nodes.connect(peer).await?, &r.id, What::Disk(i), &dir).await?;
            let server = match &local {
                nbd::Address::Tcp(port) => json!({ "type": "inet", "host": "127.0.0.1", "port": port.to_string() }),
                nbd::Address::Unix(path) => json!({ "type": "unix", "path": path.to_string_lossy() }),
            };
            engine.exec("blockdev-add", json!({ "driver": "nbd", "node-name": format!("moved{i}"), "server": server, "export": format!("disk{i}") })).await?;
            engine.exec("blockdev-mirror", json!({
                "job-id": mirror(i), "device": if r.live { format!("disk{i}") } else { format!("image{i}") }, "target": format!("moved{i}"),
                "sync": "full", "auto-dismiss": false, "speed": limit.map_or(0, |l| (l / count as u64).max(1)),
            })).await?;
        }

        reached(&self.data, "source copying").await;
        let mut beat = Instant::now();
        let mut watch = Watch::new(patience);
        loop {
            let jobs = engine.mirrors(count).await?;
            let sum = |k: &str| jobs.iter().filter_map(|j| j[k].as_u64()).sum::<u64>();
            check_mirrors(&jobs)?;
            m.phase("disks", sum("current-progress"), sum("total-progress"));
            if jobs.iter().all(|j| j["status"] == "ready") {
                break;
            }
            self.keep_in_touch(m, &mut link, &mut beat).await?;
            watch.see(sum("total-progress").saturating_sub(sum("current-progress")), "disks")?;
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        // So that there is little left to write once the machine is stopped.
        m.ask(&mut link, Ask::Flush { last: false }, Duration::from_secs(600)).await?;

        let mut stopped = None;
        let _op = if r.live {
            let memory = tunnel(&mut tunnels, self.nodes.connect(peer).await?, &r.id, What::Memory, &dir).await?;
            let on = |c: &str| json!({ "capability": c, "state": true });
            engine.exec("migrate-set-capabilities", json!({ "capabilities": [on("pause-before-switchover"), on("auto-converge")] })).await?;
            engine.exec("migrate-set-parameters", json!({ "max-bandwidth": limit.unwrap_or(NO_LIMIT), "downtime-limit": 300 })).await?;
            engine.exec("migrate", json!({ "uri": migration_uri(&memory) })).await?;
            let mut watch = Watch::new(patience);
            loop {
                let s = engine.exec("query-migrate", Value::Null).await?;
                if migration_state(&s)? == "pre-switchover" {
                    break;
                }
                let ram = |k: &str| s["ram"][k].as_u64().unwrap_or(0);
                m.phase("memory", ram("total").saturating_sub(ram("remaining")), ram("total"));
                check_mirrors(&engine.mirrors(count).await?)?;
                self.keep_in_touch(m, &mut link, &mut beat).await?;
                if ram("total") > 0 {
                    watch.see(ram("remaining"), "memory")?;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            stopped = Some(Instant::now());
            reached(&self.data, "source stopped").await;
            // Nobody may switch it off or resume it from here on.
            e.op.lock().await
        } else {
            e.op.lock().await
        };
        m.phase("handing over", 0, 0);
        let mut vm = e.vm();
        without_places(&mut vm);
        let switch = async {
            for i in 0..count {
                engine.exec("block-job-set-speed", json!({ "device": mirror(i), "speed": 0 })).await?;
                // On a mirror that is up to date this means finishing, not giving up.
                engine.exec("block-job-cancel", json!({ "device": mirror(i) })).await?;
            }
            loop {
                let jobs = engine.mirrors(count).await?;
                if let Some(e) = jobs.iter().find_map(|j| j["error"].as_str()) {
                    bail!("The copy of the disks failed: {e}");
                }
                if jobs.iter().all(|j| j["status"] == "concluded") {
                    ensure!(jobs.iter().all(|j| j["current-progress"] == j["total-progress"]), "The copy of the disks was left incomplete");
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            for i in 0..count {
                engine.exec("job-dismiss", json!({ "id": mirror(i) })).await?;
                engine.exec("blockdev-del", json!({ "node-name": format!("moved{i}") })).await?;
            }
            m.ask(&mut link, Ask::Flush { last: true }, SWITCH).await?;
            if r.live {
                engine.exec("migrate-set-parameters", json!({ "max-bandwidth": NO_LIMIT })).await?;
                engine.exec("migrate-continue", json!({ "state": "pre-switchover" })).await?;
                loop {
                    let s = engine.exec("query-migrate", Value::Null).await?;
                    if migration_state(&s)? == "completed" {
                        // QEMU knows better than us when it stopped.
                        let real = s["downtime"].as_u64().map(Duration::from_millis).and_then(|d| Instant::now().checked_sub(d));
                        stopped = stopped.min(real).or(stopped);
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            }
            reached(&self.data, "source copied").await;
            m.ask(&mut link, Ask::Receive { vm }, SWITCH).await?;
            anyhow::Ok(())
        };
        tokio::time::timeout(SWITCH, switch).await.context("Handing over took too long")??;
        if let Engine::Helper(h) = engine {
            h.into_inner().close().await?;
        }
        reached(&self.data, "source ready").await;
        m.go_on()?;
        m.handing.store(true, Ordering::SeqCst);
        self.mark(m, |r| r.stage = HandedOver)?;
        reached(&self.data, "source handed").await;
        let stopped = stopped.filter(|_| r.resume);
        // Told right away on the connection we already have; if it fails, `settle` asks again.
        let told = link.try_ask(&Ask::Go { id: r.id.clone() }, ANSWER).await;
        Ok(stopped.map(|t| t.elapsed()).filter(|_| matches!(told, Ok(Ok(v)) if v == "started")))
    }

    async fn keep_in_touch(&self, m: &Move, link: &mut Link, last: &mut Instant) -> anyhow::Result<()> {
        m.go_on()?;
        if last.elapsed() > BEAT {
            m.ask(link, Ask::Ping, ANSWER).await?;
            *last = Instant::now();
        }
        Ok(())
    }

    pub fn cancel_migration(&self, id: u32) -> Result<()> {
        match &*self.entry(id)?.moving.lock().unwrap() {
            Some(m) if m.stage() == Copying => m.cancel.store(true, Ordering::SeqCst),
            Some(m) if m.fences() => return Err(Error::conflict("It is too late to cancel: the machine has been handed over")),
            _ => return Err(Error::conflict("This machine is not being moved")),
        }
        Ok(())
    }

    /// The machine stays at the source. It can be repeated until it works. Needs `turn`.
    async fn keep(&self, m: &Arc<Move>) -> anyhow::Result<()> {
        let e = self.entry(m.record().vm.id).map_err(plain)?;
        if m.stage() != Kept {
            let marked = self.mark(m, |r| r.stage = Kept);
            // If the disk may say that it was handed over, it has to be corrected before going on.
            if m.stage() == HandedOver || m.handing.load(Ordering::SeqCst) {
                marked?;
            } else if marked.is_err() {
                // The record on disk says `Copying`, which leads here too.
                m.record.lock().unwrap().stage = Kept;
            }
        }
        if m.record().hooked {
            self.unhook(&e, &m.record()).await?;
            m.record.lock().unwrap().hooked = false;
            let _ = self.mark(m, |_| ());
        }
        kill_stray_helper(&self.vm_dir(e.vm().id));
        self.unfence(m);
        Ok(())
    }

    /// Leaves the running machine without any trace of the move.
    async fn unhook(&self, e: &Entry, r: &Record) -> anyhow::Result<()> {
        let gone = || e.runtime().is_none_or(|rt| self.probe(rt.pid).is_none());
        let run = async |cmd: &str, args: Value| e.qmp(cmd, Some(args).filter(|a| !a.is_null())).await.map_err(plain);
        let work = async {
            let deadline = Instant::now() + Duration::from_secs(20);
            let wait = async || {
                ensure!(Instant::now() < deadline, "QEMU does not undo the migration");
                tokio::time::sleep(Duration::from_millis(50)).await;
                anyhow::Ok(())
            };
            loop {
                let s = run("query-migrate", Value::Null).await?;
                if matches!(s["status"].as_str(), None | Some("none" | "completed" | "failed" | "cancelled")) {
                    break;
                }
                let _ = run("migrate_cancel", Value::Null).await;
                wait().await?;
            }
            loop {
                let jobs = run("query-jobs", Value::Null).await?;
                let ours: Vec<_> = jobs.as_array().into_iter().flatten().filter(|j| j["id"].as_str().is_some_and(|i| i.starts_with("mirror"))).collect();
                if ours.is_empty() {
                    break;
                }
                for j in ours {
                    let _ = if j["status"] == "concluded" { run("job-dismiss", json!({ "id": j["id"] })).await } else {
                        run("block-job-cancel", json!({ "device": j["id"], "force": true })).await
                    };
                }
                wait().await?;
            }
            for i in 0..r.vm.disks.len() {
                // An error here means that it is not there.
                let _ = run("blockdev-del", json!({ "node-name": format!("moved{i}") })).await;
            }
            let off = |c: &str| json!({ "capability": c, "state": false });
            run("migrate-set-capabilities", json!({ "capabilities": [off("pause-before-switchover"), off("auto-converge")] })).await?;
            loop {
                let status = run("query-status", Value::Null).await?["status"].take();
                match status.as_str().unwrap_or_default() {
                    "paused" | "postmigrate" | "finish-migrate" if r.resume => { let _ = run("cont", Value::Null).await; }
                    "finish-migrate" => {}
                    _ => return Ok(()),
                }
                wait().await?;
            }
        };
        match work.await {
            // Switched off: there is nothing to undo.
            Err(_) if gone() => Ok(()),
            r => r,
        }
    }

    async fn ask_node(&self, node: &str, q: Ask) -> anyhow::Result<Value> {
        let mut link = self.nodes.connect(&self.nodes.peer(node).map_err(plain)?).await?;
        link.ask(&q, Duration::from_secs(30)).await
    }

    /// Takes the move as far as it can go now, asking the target if necessary.
    async fn settle(&self, m: &Arc<Move>) -> anyhow::Result<Outcome> {
        let _turn = m.turn.lock().await;
        let r = m.record();
        match r.stage {
            Copying => {
                self.keep(m).await?;
                Ok(Outcome::Back("The migration was interrupted".into()))
            }
            Kept => {
                if r.hooked {
                    self.keep(m).await?;
                }
                let v = self.ask_node(&r.node, Ask::Abort { id: r.id.clone() }).await?;
                ensure!(v != "started", "The machine has ALSO been started on {}: stop one of the two, their data has diverged", self.nodes.name(&r.node));
                self.drop_move(m)?;
                Ok(Outcome::Back("The migration was undone".into()))
            }
            HandedOver => match self.ask_node(&r.node, Ask::Go { id: r.id.clone() }).await?.as_str() {
                Some("started") => {
                    self.mark(m, |r| r.stage = Moved)?;
                    reached(&self.data, "source moved").await;
                    self.clear_out(m).await?;
                    Ok(Outcome::Done)
                }
                Some("refused") => {
                    self.keep(m).await?;
                    Ok(Outcome::Back("The other node could not start the machine".into()))
                }
                Some("off") => Ok(Outcome::Unknown("The machine is on the other node, but it is not running there".into())),
                _ => Ok(Outcome::Unknown("The other node knows nothing about this migration".into())),
            },
            Moved | Gone => self.clear_out(m).await.map(|()| Outcome::Done),
            _ => bail!("not ours to decide"),
        }
    }

    /// The target runs the machine: only now are our disks deleted.
    async fn clear_out(&self, m: &Arc<Move>) -> anyhow::Result<()> {
        let r = m.record();
        let (id, trash) = (r.vm.id, trash(&self.data, &r.id));
        if m.stage() == Moved {
            // If it was taken out and could not be recorded, whatever has its number is another one.
            let taken = trash.exists();
            if !taken && let Ok(e) = self.entry(id) {
                if let Some(rt) = e.runtime() {
                    self.power_off(&e, &rt).await.map_err(plain)?;
                }
                self.vms.write().unwrap().remove(&id);
            }
            // Out of the way in one step, because the id may be used again.
            if !taken && self.vm_dir(id).exists() {
                self.release_id(id).await.map_err(plain)?;
                // Read from disk: a previous attempt may have taken it off the list already.
                if let Ok(b) = std::fs::read(self.vm_dir(id).join("config.json")) {
                    self.forget_disks(&serde_json::from_slice(&b)?).map_err(plain)?;
                }
                std::fs::rename(self.vm_dir(id), &trash)?;
            }
            self.mark(m, |r| r.stage = Gone)?;
            reached(&self.data, "source gone").await;
        }
        remove_dir(&trash)?;
        self.clean_leftovers().await;
        // The machine is already where it must be: the rest can wait for the next round.
        if self.ask_node(&r.node, Ask::Forget { id: r.id.clone() }).await.is_ok() {
            self.drop_move(m)?;
        }
        Ok(())
    }

    /// Finishes or undoes the moves that nobody is taking care of, for example those that a
    /// server left halfway.
    pub async fn follow_moves(self: Arc<Self>, tasks: Arc<Tasks>) {
        self.adopt().await;
        loop {
            for m in self.all_moves() {
                let Some(_active) = Active::new(&m) else { continue };
                let (r, before) = (m.record(), m.stage());
                let result = match before {
                    Owned => {
                        let _turn = m.turn.lock().await;
                        // The source may have asked while we waited.
                        if m.stage() == Owned { self.take_over(&m).await.map(|_| None) } else { Ok(None) }
                    }
                    Arriving => { let _turn = m.turn.lock().await; self.discard(&m, false).await.map(|()| None) }
                    Received | Started | Refused => continue,
                    _ => self.settle(&m).await.map(Some),
                };
                let done = match result {
                    Ok(Some(Outcome::Unknown(why))) => { m.note(why); None }
                    Err(e) => { m.note(format!("{e:#}")); None }
                    Ok(Some(Outcome::Done)) if before == HandedOver => Some(Ok(format!("Now on {}", self.nodes.name(&r.node)))),
                    Ok(Some(Outcome::Back(why))) if before != Kept => Some(Err(Error::conflict(format!("{why}. The machine stays on this node")))),
                    _ => None,
                };
                if let Some(done) = done {
                    tasks.spawn("settle migration", Some(r.vm.id), "oxhive", async move { done });
                }
            }
            tokio::time::sleep(RETRY).await;
        }
    }

    /// A person decides because the other node does not answer: the machine stays on this one, or
    /// this copy is given up. If the other node answers after all, what it says counts.
    pub async fn decide(&self, id: &str, here: bool) -> Result<String> {
        let m = self.find_move(id).ok_or_else(|| Error::not_found("That migration is already settled"))?;
        let _active = Active::new(&m).ok_or_else(|| Error::conflict("The migration is still under way"))?;
        if m.stage() == HandedOver {
            match self.settle(&m).await {
                Ok(Outcome::Done) => return Ok("The other node answered: the machine runs there".into()),
                Ok(Outcome::Back(why)) => return Ok(format!("{why}. The machine stays on this node")),
                _ => {}
            }
        }
        let _turn = m.turn.lock().await;
        let r = m.record();
        match (r.stage, here) {
            (HandedOver, true) => self.keep(&m).await?,
            (HandedOver, false) => {
                self.mark(&m, |r| r.stage = Moved)?;
                self.clear_out(&m).await?;
            }
            (Received | Owned, true) => {
                if r.stage == Received {
                    self.accept(&m).await?;
                }
                if self.take_over(&m).await? != "started" {
                    self.mark(&m, |r| r.stage = Started)?;
                    self.unfence(&m);
                }
            }
            (Received | Owned, false) => self.discard(&m, true).await?,
            _ => return Err(Error::conflict("There is nothing to decide about this migration")),
        }
        Ok(if here { "The machine stays on this node" } else { "The copy on this node was deleted" }.into())
    }

    // ---- Target ----

    /// Serves paired nodes that move machines here.
    pub async fn serve_nodes(self: Arc<Self>, listener: tokio::net::TcpListener, tasks: Arc<Tasks>) -> anyhow::Result<()> {
        let this = self.clone();
        self.nodes.serve(listener, move |peer, link| this.clone().attend(peer, link, tasks.clone())).await
    }

    async fn attend(self: Arc<Self>, peer: Peer, mut link: Link, tasks: Arc<Tasks>) {
        let mut mine: Option<Arc<Move>> = None;
        let mut last = false;
        while let Ok(Ok(q)) = tokio::time::timeout(SILENCE.max(if last { SWITCH } else { SILENCE }), link.receive::<Ask>()).await {
            let known = |id: &str| self.find_move(id).filter(|m| m.record().node == peer.fingerprint);
            let answer = match q {
                Ask::Check { offer } => Ok(json!(self.objections(&offer).await)),
                Ask::Prepare { id, offer, vars } => {
                    let mut bytes = vec![0; vars.min(MAX_VARS) as usize];
                    if !matches!(tokio::time::timeout(SILENCE, link.0.read_exact(&mut bytes)).await, Ok(Ok(_))) || mine.is_some() {
                        break;
                    }
                    // The answer goes with the first ping. The move is known from its first
                    // moment, so if this fails halfway it is discarded below all the same.
                    match self.arrive(&peer, id, offer, bytes, &mut mine).await {
                        Ok(()) => continue,
                        Err(e) => {
                            let _ = link.receive::<Ask>().await;
                            let _ = link.reply(Err(format!("On the other node: {e:#}"))).await;
                            break;
                        }
                    }
                }
                Ask::Stream { id, what } => {
                    let arrival = known(&id).filter(|m| m.stage() == Arriving).and_then(|m| m.arrival());
                    let address = arrival.as_ref().map(|a| match what { What::Disk(_) => &a.disks, What::Memory => &a.memory });
                    match address {
                        Some(a) => match dial(a).await {
                            Ok(s) => {
                                if link.reply(Ok(Value::Null)).await.is_ok() {
                                    join(link.0, s).await;
                                }
                                return;
                            }
                            Err(e) => Err(e),
                        },
                        None => Err(anyhow::anyhow!("There is no such migration here")),
                    }
                }
                Ask::Go { id } => match known(&id) {
                    Some(m) => {
                        let _turn = m.turn.lock().await;
                        let before = m.stage();
                        let r = self.go(&m).await;
                        if r.as_ref().is_ok_and(|r| *r == "started") && before != Started {
                            let text = format!("From {}", peer.name);
                            tasks.spawn("receive machine", Some(m.record().vm.id), "oxhive", async move { Ok(text) });
                        }
                        r.map(|r| json!(r))
                    }
                    None => Ok(json!("unknown")),
                },
                Ask::Abort { id } => match known(&id) {
                    Some(m) => {
                        let _turn = m.turn.lock().await;
                        match m.stage() {
                            Owned | Started => Ok(json!("started")),
                            _ => self.discard(&m, false).await.map(|()| json!("refused")),
                        }
                    }
                    None => Ok(json!("refused")),
                },
                Ask::Forget { id } => match known(&id).filter(|m| matches!(m.stage(), Started | Refused)) {
                    Some(m) => self.drop_move(&m).map(|()| Value::Null),
                    None => Ok(Value::Null),
                },
                q => match mine.as_ref().and_then(|m| Some((m.clone(), m.arrival()?))) {
                    Some((m, a)) => {
                        last |= matches!(q, Ask::Flush { .. });
                        self.advance(&m, &a, q).await.map(|()| Value::Null)
                    }
                    None => Err(anyhow::anyhow!("There is no migration on this connection")),
                },
            };
            if link.reply(answer.map_err(|e| format!("{e:#}"))).await.is_err() {
                break;
            }
        }
        // Without the source, a copy that is not complete is worth nothing.
        if let Some(m) = mine {
            reached(&self.data, "target hung up").await;
            let _turn = m.turn.lock().await;
            if m.stage() == Arriving
                && let Err(e) = self.discard(&m, false).await
            {
                eprintln!("Warning: machine {} that was arriving: {e:#}", m.record().vm.id);
            }
        }
    }

    async fn arrive(self: &Arc<Self>, peer: &Peer, id: String, offer: Offer, vars: Vec<u8>, mine: &mut Option<Arc<Move>>) -> anyhow::Result<()> {
        // It becomes the name of a file.
        ensure!(id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()) && self.find_move(&id).is_none(), "invalid migration");
        let guard = self.create.lock().await;
        let no = self.objections(&offer).await;
        ensure!(no.is_empty(), no.join(". "));
        let (mut vm, dir) = (offer.vm.clone(), self.vm_dir(offer.vm.id));
        let live = offer.live.clone();
        let m = Move::new(Record {
            id: id.clone(), node: peer.fingerprint.clone(), stage: Arriving, vm: vm.clone(),
            live: live.is_some(), resume: live.as_ref().is_some_and(|l| l.running), hooked: false, runtime: None,
        });
        // Nobody else takes care of it while its connection lives.
        m.active.store(true, Ordering::SeqCst);
        let _turn = m.turn.lock().await;
        self.mark(&m, |_| ())?;
        self.moves.lock().unwrap().insert(id, m.clone());
        *mine = Some(m.clone());
        let (at, name) = (dir.clone(), m.record().id);
        blocking(move || make_arrival(&at, &name)).await?;
        drop(guard);
        reached(&self.data, "target arriving").await;
        m.phase("receiving", 0, 0);

        let mut images = vec![];
        for (i, size) in offer.disks.iter().enumerate() {
            // Wherever they were. It waits if a file with that name is being cleaned.
            let new = self.allot(&dir, i, &vm.settings.name, size.div_ceil(1 << 30), offer.location.as_deref()).await.map_err(plain)?;
            vm.disks[i].place = new.place.clone();
            self.mark(&m, |r| r.vm.disks[i].place = new.place.clone())?;
            self.create_image(&new.path, Some(*size), None).await.map_err(plain)?;
            images.push(new.path.clone());
        }
        if !vars.is_empty() {
            write_atomic(&qemu::vars_path(&dir), &vars)?;
        }
        // The same disc as at the source: it only depends on the machine.
        if let Some(g) = &vm.guest {
            write_atomic(&qemu::seed_path(&dir), &g.disc(&vm))?;
        }
        let memory = local_address(&dir, "incoming.sock")?;
        let (entry, helper, disks) = if let Some(live) = &live {
            let entry = self.await_memory(&m, &vm, &dir, live).await?;
            let nodes: Vec<_> = entry.block_devices(vm.disks.len()).await.map_err(plain)?.into_iter().map(|d| d.node).collect();
            let address = share_address(&dir)?;
            for (cmd, args) in share_commands(&address, &nodes, true) {
                entry.qmp(cmd, Some(args)).await.map_err(plain)?;
            }
            entry.qmp("migrate-incoming", Some(json!({ "uri": migration_uri(&memory) }))).await.map_err(plain)?;
            (entry, None, address)
        } else {
            let (helper, address) = self.helper(&dir, &images, true).await?;
            (Entry::new(vm, None), Some(helper), address)
        };
        *m.arrival.lock().unwrap() = Some(Arc::new(Arrival { entry, helper: tokio::sync::Mutex::new(helper), disks, memory }));
        Ok(())
    }

    /// QEMU with the same machine as at the source, waiting for its memory. It does not start by itself.
    async fn await_memory(&self, m: &Move, vm: &Vm, dir: &Path, live: &Live) -> anyhow::Result<Arc<Entry>> {
        let endpoint = Self::endpoint_in(dir, "qmp.sock")?;
        let code = self.firmware(&vm.settings).ok().map(|(code, _)| code.as_path());
        // From here on it counts among the machines that are arriving, which keep their ports.
        let mut plugged = vm.clone();
        let _ports = self.plug(&mut plugged).await.map_err(plain)?;
        let mut args = build_args(&plugged, dir, &self.drives(vm).await.map_err(plain)?, &self.iso_dir(), &endpoint, std::slice::from_ref(&live.accel), code);
        for (option, value) in [("-machine", &live.machine), ("-cpu", &live.cpu)] {
            // Values from another node: they must not carry more options with them.
            ensure!(crate::model::is_safe_name(value, 64), "invalid {option} from the source");
            match args.iter().position(|a| a == option) {
                Some(i) => args[i + 1] = value.clone(),
                None => args.extend([option.into(), value.clone()]),
            }
        }
        args.extend(["-S", "-incoming", "defer"].map(String::from));
        let log = std::fs::File::create(dir.join("qemu.log"))?;
        let mut cmd = Command::new(&self.tools.system);
        cmd.args(args).stdin(Stdio::null()).stdout(log.try_clone()?).stderr(log);
        qemu::detach(&mut cmd);
        let mut child = cmd.spawn().context("could not run QEMU")?;
        let pid = child.id().context("QEMU exited on startup")?;
        let rt = Runtime { pid, qmp: endpoint, status: "starting".into(), cpu: 0.0, memory: 0, started: 0 };
        if let Err(e) = self.mark(m, |r| r.runtime = Some(rt.clone())) {
            let _ = child.kill().await;
            return Err(e);
        }
        let entry = Entry::new(vm.clone(), Some(rt));
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            if entry.qmp("query-name", None).await.is_ok_and(|v| v["name"] == process_name(vm.id)) {
                break;
            }
            if child.try_wait()?.is_some() || Instant::now() > deadline {
                let _ = child.kill().await;
                bail!("QEMU did not start: {}", qemu_log(dir));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        // Collects the process when it ends; that it did is noticed by looking for it.
        tokio::spawn(async move { let _ = child.wait().await; });
        Ok(entry)
    }

    /// The steps of the source while the machine is arriving.
    async fn advance(&self, m: &Arc<Move>, a: &Arrival, q: Ask) -> anyhow::Result<()> {
        let _turn = m.turn.lock().await;
        ensure!(m.stage() == Arriving, "The machine is no longer arriving");
        let (r, dir) = (m.record(), self.vm_dir(m.record().vm.id));
        if r.live {
            let rt = a.entry.runtime().context("QEMU ended at the target")?;
            ensure!(self.probe(rt.pid).is_some(), "QEMU ended at the target: {}", qemu_log(&dir));
        } else if let Some(h) = a.helper.lock().await.as_mut() {
            h.exec("query-status", None).await.context("QEMU ended at the target")?;
        }
        match q {
            Ask::Flush { last } => {
                let (address, count) = (a.disks.clone(), r.vm.disks.len());
                // Asked through NBD because QEMU reports there whether it worked.
                blocking(move || {
                    (0..count).try_for_each(|i| {
                        let flush = || nbd::Client::connect(&address, &format!("disk{i}"))?.flush();
                        // A slow disk may need longer than the client waits.
                        (0..if last { 0 } else { 5 }).find_map(|_| flush().ok()).map_or_else(flush, Ok)
                    })
                })
                .await?;
                if last && r.live {
                    let run = async |cmd: &str| a.entry.qmp(cmd, None).await.map_err(plain);
                    run("nbd-server-stop").await?;
                    while run("query-block-exports").await?.as_array().is_none_or(|l| !l.is_empty()) {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                } else if last && let Some(h) = a.helper.lock().await.take() {
                    h.close().await?;
                }
            }
            Ask::Receive { mut vm } => {
                // The source does not know where we put them.
                let mut ours = r.vm.clone();
                without_places(&mut ours);
                ensure!(vm.id == r.vm.id && vm.disks == ours.disks, "The machine changed during the migration");
                vm.disks = r.vm.disks.clone();
                vm.settings.validate().map_err(plain)?;
                loop {
                    if !r.live {
                        break;
                    }
                    let run = async |cmd: &str| a.entry.qmp(cmd, None).await.map_err(plain);
                    let state = run("query-migrate").await.with_context(|| format!("QEMU ended at the target: {}", qemu_log(&dir)))?;
                    let ready = state["status"] == "completed" && run("query-status").await?["status"] != "inmigrate";
                    if ready {
                        break;
                    }
                    ensure!(state["status"] != "failed", "The memory did not arrive well: {}", qemu_log(&dir));
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                ensure!(a.helper.lock().await.is_none(), "The disks are still open");
                for i in 0..vm.disks.len() {
                    sync_file(&self.disk_file(&vm, i).map_err(plain)?)?;
                }
                if qemu::vars_path(&dir).exists() {
                    sync_file(&qemu::vars_path(&dir))?;
                }
                sync_dir(&dir)?;
                sync_dir(&self.data.join("vms"))?;
                *a.entry.vm.write().unwrap() = vm.clone();
                reached(&self.data, "target complete").await;
                self.mark(m, |r| (r.stage, r.vm) = (Received, vm))?;
                m.active.store(false, Ordering::SeqCst);
                m.note("Everything is here. The other node has to say whether the machine starts".into());
                reached(&self.data, "target received").await;
            }
            _ => {}
        }
        Ok(())
    }

    /// The source has handed the machine over. It can be told several times. Needs `turn`.
    async fn go(&self, m: &Arc<Move>) -> anyhow::Result<&'static str> {
        match m.stage() {
            _ if m.forgotten.load(Ordering::SeqCst) => Ok("unknown"),
            Received => {
                let a = m.arrival().context("nothing arrived")?;
                // Its memory was in that process: we can still say no, and the source has it all.
                if m.record().live && a.entry.runtime().is_none_or(|rt| !is_alive(&rt, false)) {
                    self.discard(m, true).await?;
                    return Ok("refused");
                }
                self.accept(m).await?;
                reached(&self.data, "target owned").await;
                self.take_over(m).await
            }
            Owned => self.take_over(m).await,
            Started => Ok("started"),
            Refused => Ok("refused"),
            _ => Ok("unknown"),
        }
    }

    /// From here on the machine is ours, whatever happens to us.
    async fn accept(&self, m: &Arc<Move>) -> anyhow::Result<()> {
        self.mark(m, |r| r.stage = Owned)
    }

    /// Puts the machine that is already ours in its place and starts it. Needs `turn`.
    async fn take_over(&self, m: &Arc<Move>) -> anyhow::Result<&'static str> {
        let (r, id) = (m.record(), m.record().vm.id);
        let dir = self.vm_dir(id);
        let off = || {
            m.note("The machine arrived, but it is not running: QEMU ended before or just after starting it. Start it, or give it back".into());
            Ok("off")
        };
        let e = match self.entry(id) {
            Ok(e) => e,
            Err(_) => {
                let a = m.arrival().context("the files of the machine are missing")?;
                write_durable(&dir.join("config.json"), &serde_json::to_vec_pretty(&r.vm)?)?;
                if let Some(rt) = a.entry.runtime() {
                    write_atomic(&dir.join("runtime.json"), &serde_json::to_vec(&rt)?)?;
                }
                *a.entry.moving.lock().unwrap() = Some(m.clone());
                self.vms.write().unwrap().insert(id, a.entry.clone());
                a.entry.clone()
            }
        };
        *m.arrival.lock().unwrap() = None;
        if r.live {
            let Some(rt) = e.runtime() else { return off() };
            if self.probe(rt.pid).is_none() {
                self.clear_runtime(&e, rt.pid);
                return off();
            }
            if r.resume {
                let status = e.qmp("query-status", None).await.map_err(plain)?["status"].take();
                if status != "running" {
                    e.qmp("cont", None).await.map_err(plain)?;
                }
                let now = e.qmp("query-status", None).await.map_err(plain)?["status"].take();
                ensure!(now == "running", "QEMU does not resume the machine: {now}");
                reached(&self.data, "target resumed").await;
                // The switches learn where the machine is now.
                let _ = e.qmp("announce-self", Some(json!({ "initial": 50, "max": 550, "rounds": 5, "step": 100 }))).await;
            }
            if qemu::vars_path(&dir).exists() {
                // QEMU has just written them again from the memory of the machine.
                sync_file(&qemu::vars_path(&dir))?;
            }
        }
        self.mark(m, |r| r.stage = Started)?;
        self.unfence(m);
        reached(&self.data, "target started").await;
        self.refresh(&e).await;
        Ok("started")
    }

    /// Deletes what arrived. `remember` that it never started, if the source may ask. Needs `turn`.
    async fn discard(&self, m: &Arc<Move>, remember: bool) -> anyhow::Result<()> {
        // Another connection may have settled it while this one waited for its turn.
        if m.forgotten.load(Ordering::SeqCst) {
            return Ok(());
        }
        let (r, dir) = (m.record(), self.vm_dir(m.record().vm.id));
        if matches!(r.stage, Owned) {
            let e = self.entry(r.vm.id).map_err(plain)?;
            let _op = e.op.lock().await;
            ensure!(e.runtime().is_none(), "The machine is running here");
            let tied = e.moving.lock().unwrap().as_ref().is_some_and(|x| Arc::ptr_eq(x, m));
            ensure!(tied || came_with(&dir, &r.id), "The machine that is here now did not arrive with this migration");
            self.release_id(r.vm.id).await.map_err(plain)?;
            // An older version did not write it.
            write_durable(&dir.join(MARK), r.id.as_bytes())?;
            self.mark(m, |r| r.stage = Refused)?;
            self.vms.write().unwrap().remove(&r.vm.id);
            // It may have been given disks in other locations since it arrived.
            self.forget_disks(&e.vm()).map_err(plain)?;
        } else if remember && r.stage != Refused {
            self.mark(m, |r| r.stage = Refused)?;
        }
        if r.stage != Refused {
            let a = m.arrival.lock().unwrap().take();
            if let Some(a) = a {
                // Closed by force: nobody wants these disks any more.
                drop(a.helper.lock().await.take());
            }
            let (ours, id, runtime, at) = (came_with(&dir, &r.id), r.id.clone(), r.runtime.clone(), dir.clone());
            blocking(move || {
                if let Some(rt) = runtime {
                    is_alive(&rt, true);
                }
                if ours {
                    kill_stray_helper(&at);
                }
                Ok(())
            }).await?;
            if ours {
                // Before its folder, which is what says that they are to be deleted.
                self.forget_disks(&r.vm).map_err(plain)?;
            }
            if let Err(e) = blocking(move || insist(|| remove_arrival(&dir, &id))).await {
                m.active.store(false, Ordering::SeqCst);
                return Err(e);
            }
        }
        if remember { Ok(()) } else { self.drop_move(m) }
    }
}

fn check_mirrors(jobs: &[Value]) -> anyhow::Result<()> {
    match jobs.iter().find(|j| j["status"] == "concluded" || j["error"].is_string()) {
        Some(j) => bail!("The copy of the disks failed: {}", j["error"].as_str().unwrap_or("it ended too soon")),
        None => Ok(()),
    }
}

/// The state of the memory copy, or why it will not finish.
fn migration_state(s: &Value) -> anyhow::Result<&str> {
    match s["status"].as_str().unwrap_or("none") {
        "failed" | "cancelled" | "cancelling" | "none" => bail!("The copy of the memory failed: {}", s["error-desc"].as_str().unwrap_or("QEMU does not say why")),
        x => Ok(x),
    }
}

fn qemu_log(dir: &Path) -> String {
    String::from_utf8_lossy(&std::fs::read(dir.join("qemu.log")).unwrap_or_default()).trim().to_string()
}

#[cfg(test)]
mod tests;
