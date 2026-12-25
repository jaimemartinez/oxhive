//! A machine that is suspended: its memory in a file, to go on later where it was.
//!
//! It is in the folder `memory` of the machine, and what counts changes in one step. With `state.json`
//! there, the machine is that file: a QEMU that still runs has nothing that is not in it, and its guest
//! does not run. Without it, the machine is its QEMU, and what the folder has is of no use. With
//! `returning.json`, it is on its way back to a snapshot, and all that is left is to finish. So wherever
//! it is cut, `settle_memory` leaves it on one side or the other.

mod moment;

use super::backup::blocking;
use super::migrate::{Live, local_address, migration_uri, processor};
use super::*;
use crate::tasks::now;
use oxhive_backup::nbd::Address;
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{Read, Write};
use std::sync::atomic::AtomicU64;

const DIR: &str = "memory";
const STATE: &str = "state.json";
/// There while it goes to the file or comes from it: whether its guest ran.
const GOING: &str = "going.json";
const RAM: &str = "ram";
/// Without a single byte in this time, the drive or QEMU are not going to end.
const STUCK: Duration = Duration::from_secs(60);
const STEP: Duration = Duration::from_millis(20);
/// More than what the devices need, and what the drive keeps for the rest.
const MARGIN: u64 = 1 << 30;
const FLUSH: u64 = 32 << 20;
const PIECE: usize = 1 << 20;
const NO_LIMIT: u64 = 1 << 40;
/// In ms, what a guest is stopped for at the end if it can be chosen.
const SHORT: u64 = 100;

/// The memory of a machine and all that it needs to go on.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Kept {
    at: u64,
    bytes: u64,
    /// SHA-256 of the file.
    sum: String,
    live: Live,
    had_mib: u64,
    /// How each disk was left. Volumes do not say when they changed.
    disks: Vec<Option<Mark>>,
}

/// What has been sent out of a QEMU, with who writes it down.
struct Copy {
    flow: Arc<Flow>,
    writer: tokio::task::JoinHandle<anyhow::Result<(u64, String)>>,
    _ends: Ends,
}

impl Copy {
    /// What went wrong here says more than what QEMU noticed.
    async fn failed(self, why: anyhow::Error) -> anyhow::Error {
        self.flow.end.store(true, Ordering::Relaxed);
        match self.writer.await {
            Ok(Err(w)) if w.to_string() != "cancelled" => w,
            _ => why,
        }
    }

    async fn written(self) -> anyhow::Result<(u64, String)> {
        let mut last = (0, Instant::now());
        while !self.writer.is_finished() {
            let done = self.flow.done.load(Ordering::Relaxed);
            if done != last.0 {
                last = (done, Instant::now());
            }
            anyhow::ensure!(last.1.elapsed() < STUCK * 5, "the drive does not finish writing it");
            tokio::time::sleep(STEP).await;
        }
        self.writer.await?
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Mark {
    size: u64,
    changed: (u64, u32),
}

#[derive(Debug, Serialize, Deserialize)]
struct Going {
    ran: bool,
}

/// How far a copy has got, and the way to end it.
#[derive(Default)]
struct Flow {
    done: AtomicU64,
    end: AtomicBool,
}

/// Whoever waited for the copy is no longer there.
struct Ends(Arc<Flow>);

impl Drop for Ends {
    fn drop(&mut self) {
        self.0.end.store(true, Ordering::Relaxed);
    }
}

impl Kept {
    /// Seconds without running, if it was.
    pub(super) fn slept(&self) -> Option<u64> {
        self.live.running.then(|| now().saturating_sub(self.at))
    }

    /// For the ceiling of its process: its guest may have more than its settings say, if it was asked
    /// for some back and had not given it yet.
    pub(super) fn with_all_it_had(&self, vm: &Vm) -> Vm {
        let mut vm = vm.clone();
        vm.settings.memory_mib = vm.settings.memory_mib.max(self.had_mib);
        vm
    }

    pub(super) fn args(&self, vm: &Vm, build: impl FnOnce(&Vm, &[String]) -> Vec<String>) -> anyhow::Result<Vec<String>> {
        self.live.args(vm, build)
    }
}

trait Wire: Read + Write + Send {}
impl<T: Read + Write + Send> Wire for T {}

enum Door {
    #[cfg(unix)]
    Unix(std::os::unix::net::UnixListener),
    #[cfg(not(unix))]
    Tcp(std::net::TcpListener),
}

impl Door {
    fn open(dir: &Path) -> anyhow::Result<(Address, Self)> {
        #[cfg(unix)]
        {
            let path = dir.join("memory.sock");
            let _ = std::fs::remove_file(&path);
            let l = std::os::unix::net::UnixListener::bind(&path)?;
            std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
            l.set_nonblocking(true)?;
            Ok((Address::Unix(path), Self::Unix(l)))
        }
        #[cfg(not(unix))]
        {
            let _ = dir;
            let l = std::net::TcpListener::bind(("127.0.0.1", 0))?;
            l.set_nonblocking(true)?;
            Ok((Address::Tcp(l.local_addr()?.port()), Self::Tcp(l)))
        }
    }

    fn accept(self, flow: &Flow) -> anyhow::Result<Box<dyn Wire>> {
        loop {
            anyhow::ensure!(!flow.end.load(Ordering::Relaxed), "cancelled");
            let s: std::io::Result<Box<dyn Wire>> = match &self {
                #[cfg(unix)]
                Self::Unix(l) => l.accept().and_then(|(s, _)| { s.set_nonblocking(false)?; s.set_read_timeout(Some(Duration::from_secs(1)))?; Ok(Box::new(s) as _) }),
                #[cfg(not(unix))]
                Self::Tcp(l) => l.accept().and_then(|(s, _)| { s.set_nonblocking(false)?; s.set_read_timeout(Some(Duration::from_secs(1)))?; Ok(Box::new(s) as _) }),
            };
            match s {
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(5)),
                s => return Ok(s?),
            }
        }
    }
}

fn dial(address: &Address) -> anyhow::Result<Box<dyn Wire>> {
    let patience = Some(Duration::from_secs(1));
    Ok(match address {
        Address::Tcp(port) => {
            let s = std::net::TcpStream::connect(("127.0.0.1", *port))?;
            s.set_write_timeout(patience)?;
            Box::new(s)
        }
        #[cfg(unix)]
        Address::Unix(path) => {
            let s = std::os::unix::net::UnixStream::connect(path)?;
            s.set_write_timeout(patience)?;
            Box::new(s)
        }
        #[cfg(not(unix))]
        Address::Unix(_) => anyhow::bail!("Unix sockets are not available on this system"),
    })
}

fn is_slow(e: &std::io::Error) -> bool {
    matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut | std::io::ErrorKind::Interrupted)
}

/// Until the other side closes. The file is on the drive when this returns.
fn write_down(mut from: impl Read, mut to: File, most: u64, flow: &Flow) -> anyhow::Result<(u64, String)> {
    let (mut buf, mut sum, mut n, mut safe) = (vec![0; PIECE], Sha256::new(), 0u64, 0u64);
    loop {
        anyhow::ensure!(!flow.end.load(Ordering::Relaxed), "cancelled");
        let some = match from.read(&mut buf) {
            Ok(0) => break,
            Ok(some) => some,
            Err(e) if is_slow(&e) => continue,
            Err(e) => return Err(e.into()),
        };
        n += some as u64;
        anyhow::ensure!(n <= most, "it takes up more than expected");
        sum.update(&buf[..some]);
        to.write_all(&buf[..some]).context("the memory could not be written")?;
        // If it all waited for the end, so would the snapshot of the disks, with the machine stopped.
        if n - safe >= FLUSH {
            to.sync_data().context("the memory could not be written")?;
            safe = n;
        }
        flow.done.store(n, Ordering::Relaxed);
    }
    to.sync_all()?;
    Ok((n, hex(sum)))
}

fn read_back(mut from: File, mut to: impl Write, flow: &Flow) -> anyhow::Result<(u64, String)> {
    let (mut buf, mut sum, mut n) = (vec![0; PIECE], Sha256::new(), 0u64);
    loop {
        let some = from.read(&mut buf).context("the memory could not be read")?;
        if some == 0 {
            return Ok((n, hex(sum)));
        }
        sum.update(&buf[..some]);
        let mut left = &buf[..some];
        while !left.is_empty() {
            anyhow::ensure!(!flow.end.load(Ordering::Relaxed), "cancelled");
            match to.write(left) {
                Ok(0) => anyhow::bail!("QEMU closed its side"),
                Ok(w) => left = &left[w..],
                Err(e) if is_slow(&e) => {}
                Err(e) => return Err(e).context("QEMU did not take it"),
            }
        }
        n += some as u64;
        flow.done.store(n, Ordering::Relaxed);
    }
}

fn hex(sum: Sha256) -> String {
    sum.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// Only its owner may look at it: it has whatever the guest had in its memory.
fn private(path: &Path) -> anyhow::Result<File> {
    let mut o = File::options();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    o.open(path).with_context(|| format!("could not create {}", path.display()))
}

fn mark_of(file: &Path) -> anyhow::Result<Option<Mark>> {
    if storage::is_volume(file) {
        return Ok(None);
    }
    let m = std::fs::metadata(file).with_context(|| format!("cannot look at {}", file.display()))?;
    let at = m.modified()?.duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    Ok(Some(Mark { size: m.len(), changed: (at.as_secs(), at.subsec_nanos()) }))
}

/// `None` if it is not suspended.
pub(super) fn read(vm_dir: &Path) -> anyhow::Result<Option<Arc<Kept>>> {
    let file = vm_dir.join(DIR).join(STATE);
    match std::fs::read(&file) {
        Ok(b) => Ok(Some(Arc::new(serde_json::from_slice(&b).with_context(|| format!("{} is damaged", file.display()))?))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("cannot read {}", file.display())),
    }
}

/// What is known of the memory of a suspended machine.
#[derive(Clone, Debug, Default)]
pub(super) enum Memory {
    #[default]
    None,
    Kept(Arc<Kept>),
    /// It is there and cannot be understood.
    Lost(String),
    /// It was cut on its way back to this snapshot.
    Returning(String),
}

#[cfg(not(test))]
async fn cut(_: &Path, _: &str) {}
#[cfg(test)]
use tests::cut;

impl Entry {
    pub(super) fn is_suspended(&self) -> bool {
        !matches!(*self.memory.read().unwrap(), Memory::None)
    }

    /// In bytes, with whatever its guest was asked to give back and still has.
    fn all_memory(&self) -> u64 {
        let vm = self.vm();
        let least = vm.settings.memory_mib << 20;
        self.hot.memory_in_use().map_or(least, |mib| least.max(mib << 20))
    }

    fn is_returning(&self) -> bool {
        matches!(*self.memory.read().unwrap(), Memory::Returning(_))
    }

    pub(super) fn require_awake(&self) -> Result<()> {
        if let Memory::Returning(name) = &*self.memory.read().unwrap() {
            return Err(Error::conflict(format!("This machine was interrupted while it returned to snapshot {name}: start it to finish that first")));
        }
        if self.is_suspended() {
            return Err(Error::conflict("This machine is suspended: start it to go on where it was, or forget its memory first"));
        }
        Ok(())
    }

    pub(super) fn memory_view(&self) -> Option<Value> {
        match &*self.memory.read().unwrap() {
            Memory::None => None,
            Memory::Kept(k) => Some(json!({ "at": k.at, "bytes": k.bytes })),
            Memory::Lost(why) => Some(json!({ "lost": why })),
            Memory::Returning(name) => Some(json!({ "returning": name })),
        }
    }

    pub(super) fn know_memory(&self, vm_dir: &Path) {
        if let Some(name) = moment::returning(vm_dir) {
            *self.memory.write().unwrap() = Memory::Returning(name);
            return;
        }
        *self.memory.write().unwrap() = match read(vm_dir) {
            Ok(None) => Memory::None,
            Ok(Some(k)) => Memory::Kept(k),
            Err(e) => Memory::Lost(format!("{e:#}")),
        };
    }

    /// Its QEMU begins to send its memory. With `pause` it stops its guest at the end and waits.
    async fn send_memory(&self, address: &Address, pause: bool) -> anyhow::Result<()> {
        let ask = async |cmd: &str, args: Value| self.qmp(cmd, Some(args)).await.map_err(plain);
        let set = |c: &str, on: bool| json!({ "capability": c, "state": on });
        ask("migrate-set-capabilities", json!({ "capabilities": [set("pause-before-switchover", pause), set("auto-converge", false)] })).await?;
        ask("migrate-set-parameters", json!({ "max-bandwidth": NO_LIMIT, "downtime-limit": SHORT })).await?;
        ask("migrate", json!({ "uri": migration_uri(address) })).await.map(drop)
    }

    /// Until it is there. After `enough` bytes it is not left to go on for ever behind a guest that
    /// changes its memory faster than it is written: it stops for as long as it takes.
    async fn sent(&self, flow: &Flow, until: &str, mut enough: u64) -> anyhow::Result<()> {
        let mut last = (0, Instant::now());
        loop {
            let s = self.qmp("query-migrate", None).await.map_err(plain)?;
            match s["status"].as_str().unwrap_or_default() {
                now if now == until => return Ok(()),
                "failed" | "cancelled" => anyhow::bail!("QEMU did not finish: {}", s["error-desc"].as_str().unwrap_or("it does not say why")),
                _ => {}
            }
            if flow.done.load(Ordering::Relaxed) >= enough {
                enough = u64::MAX;
                self.qmp("migrate-set-parameters", Some(json!({ "downtime-limit": 2_000_000 }))).await.map_err(plain)?;
            }
            let done = flow.done.load(Ordering::Relaxed);
            if done != last.0 {
                last = (done, Instant::now());
            }
            anyhow::ensure!(last.1.elapsed() < STUCK, "The drive has taken nothing in for {} s", STUCK.as_secs());
            tokio::time::sleep(if until == "completed" { Duration::from_millis(2) } else { STEP / 4 }).await;
        }
    }
}

impl Manager {
    fn memory_dir(&self, id: u32) -> PathBuf {
        self.vm_dir(id).join(DIR)
    }

    /// Everything that prevents suspending it, with `op` held.
    async fn suspend_objections(&self, e: &Entry) -> Result<(Live, Vec<String>)> {
        let (live, mut no) = self.copy_objections(e, 1).await?;
        if e.ha.is_marked() {
            no.push("It is protected by high availability, and its memory would be only on this node: take the protection from it first".into());
        }
        if e.restored.read().unwrap().is_some() {
            no.push("It was restored from a backup and what it had before is still kept: say first whether you keep the restored one or go back".into());
        }
        Ok((live, no))
    }

    /// Everything that prevents writing down its memory, that may be up to so many `times`.
    async fn copy_objections(&self, e: &Entry, times: u64) -> Result<(Live, Vec<String>)> {
        let mut no = vec![];
        let live = self.describe(e, &mut no).await?;
        no.extend(e.unsettled());
        no.extend(e.vm().require_memory_without_devices().err().map(|e| e.message));
        let need = times * e.all_memory() + MARGIN;
        match free_space(&self.data) {
            Ok(free) if free < need => no.push(format!("Its memory does not fit: it may need {} GiB and there are {} GiB free in the data folder", need.div_ceil(1 << 30), free >> 30)),
            Ok(_) => {}
            Err(_) => no.push("Cannot find out how much space is free".into()),
        }
        Ok((live, no))
    }

    /// Its guest stops, its memory goes to a file and it ends. If anything fails it goes on running.
    pub async fn suspend(self: &Arc<Self>, id: u32) -> Result<Option<String>> {
        let e = self.entry(id)?;
        let _op = self.turn_of(&e).await?;
        e.require_idle()?;
        e.require_awake()?;
        let rt = e.runtime().ok_or_else(|| Error::conflict("The machine is not running"))?;
        let (live, no) = self.suspend_objections(&e).await?;
        if !no.is_empty() {
            return Err(Error::conflict(no.join(". ")));
        }
        let begun = Instant::now();
        let kept = match self.put_away(&e, live).await {
            Ok(k) => k,
            Err(why) => {
                self.wake_up(&e).await.map_err(|b| Error::conflict(format!("It could not be suspended: {why:#}. And it does not go on: {}", b.message)))?;
                return Err(Error::conflict(format!("It could not be suspended, so it goes on running: {why:#}")));
            }
        };
        let said = format!("{} MiB of memory in {:.1} s", kept.bytes >> 20, begun.elapsed().as_secs_f64());
        *e.memory.write().unwrap() = Memory::Kept(Arc::new(kept));
        e.guest.returning.store(false, Ordering::SeqCst);
        // From here on nothing is lost with it.
        self.power_off(&e, &rt).await?;
        let _ = std::fs::remove_file(self.memory_dir(id).join(GOING));
        Ok(Some(said))
    }

    async fn put_away(&self, e: &Entry, live: Live) -> anyhow::Result<Kept> {
        let vm = e.vm();
        let dir = self.memory_dir(vm.id);
        let _ = std::fs::remove_dir_all(&dir);
        crate::tpm::private_folder(&dir)?;
        let file = private(&dir.join(RAM))?;
        write_atomic(&dir.join(GOING), &serde_json::to_vec(&Going { ran: live.running })?)?;
        cut(&self.data, "noted").await;
        if live.running {
            e.qmp("stop", None).await.map_err(plain)?;
        }
        cut(&self.data, "stopped").await;
        let copy = self.copy_out(e, file, 1, false).await?;
        if let Err(why) = e.sent(&copy.flow, "completed", u64::MAX).await {
            return Err(copy.failed(why).await);
        }
        let (bytes, sum) = copy.written().await?;
        cut(&self.data, "written").await;
        // QEMU has let go of the disks.
        self.sync_shared(&vm).await?;
        let files = self.disk_files(&vm).map_err(plain)?;
        let disks = blocking(move || files.iter().map(|f| mark_of(f)).collect()).await?;
        let kept = Kept { at: now(), bytes, sum, live, had_mib: e.all_memory() >> 20, disks };
        write_atomic(&dir.join(STATE), &serde_json::to_vec_pretty(&kept)?)?;
        cut(&self.data, "suspended").await;
        Ok(kept)
    }

    async fn copy_out(&self, e: &Entry, file: File, times: u64, pause: bool) -> anyhow::Result<Copy> {
        let vm = e.vm();
        let (address, door) = Door::open(&self.vm_dir(vm.id))?;
        let flow = Arc::new(Flow::default());
        let (f, most) = (flow.clone(), times * e.all_memory() + MARGIN);
        let copy = Copy { _ends: Ends(flow.clone()), flow, writer: tokio::spawn(blocking(move || write_down(door.accept(&f)?, file, most, &f))) };
        match e.send_memory(&address, pause).await {
            Ok(()) => Ok(copy),
            Err(why) => Err(copy.failed(why).await),
        }
    }

    /// Its QEMU is the machine again, and what there is of the file goes. With `op` held.
    async fn wake_up(&self, e: &Entry) -> Result<()> {
        let dir = self.memory_dir(e.vm().id);
        let going: Option<Going> = std::fs::read(dir.join(GOING)).ok().and_then(|b| serde_json::from_slice(&b).ok());
        match std::fs::remove_file(dir.join(STATE)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
        *e.memory.write().unwrap() = Memory::None;
        if going.is_some_and(|g| g.ran) {
            self.let_run(e).await?;
        }
        Ok(remove_all(&dir)?)
    }

    /// Whatever its QEMU was doing with its memory ends, and its guest runs.
    async fn let_run(&self, e: &Entry) -> Result<()> {
        if e.runtime().is_some() {
            let status = e.qmp("query-status", None).await?["status"].take();
            if status != "running" {
                let _ = e.qmp("migrate_cancel", None).await;
                let begun = Instant::now();
                while begun.elapsed() < Duration::from_secs(20) {
                    let s = e.qmp("query-migrate", None).await?;
                    if matches!(s["status"].as_str(), None | Some("none" | "cancelled" | "failed" | "completed")) {
                        break;
                    }
                    tokio::time::sleep(STEP).await;
                }
                e.qmp("cont", None).await?;
                if let Err(why) = self.set_clock(e).await {
                    eprintln!("The clock of machine {} was not put right: {why}", e.vm().id);
                }
            }
        }
        Ok(())
    }

    /// What a previous server left halfway. With `op` held.
    pub(super) async fn settle_memory(&self, e: &Entry) -> Result<()> {
        let dir = self.memory_dir(e.vm().id);
        if !dir.exists() {
            return Ok(());
        }
        if e.is_returning() {
            return self.finish_return(e).await;
        }
        if !e.is_suspended() {
            return self.wake_up(e).await;
        }
        // Its guest has not run since: neither one that was going away nor one that was coming back.
        if let Some(rt) = e.runtime() {
            e.ha.expect(Some(ha::Off::Asked));
            self.power_off(e, &rt).await?;
        }
        let _ = std::fs::remove_file(dir.join(GOING));
        Ok(())
    }

    /// Why it cannot go on with its memory now. Its disks are there anyway.
    async fn wake_objections(&self, e: &Entry) -> Vec<String> {
        let memory = e.memory.read().unwrap().clone();
        let k = match memory {
            Memory::None => return vec![],
            Memory::Returning(_) => return vec![],
            Memory::Lost(why) => return vec![format!("What was written about its memory is damaged: {why}")],
            Memory::Kept(k) => k,
        };
        let vm = e.vm();
        let mut no = self.misfits(&vm, &k, &self.memory_dir(vm.id)).await;
        no.extend(vm.require_memory_without_devices().err().map(|e| e.message));
        let Ok(files) = self.disk_files(&vm) else { return no };
        let marks = blocking(move || files.iter().map(|f| mark_of(f)).collect::<anyhow::Result<Vec<_>>>()).await;
        match marks {
            Ok(m) if m == k.disks => {}
            Ok(_) => no.push("Its disks changed after it was suspended, and with the memory of before they would be damaged".into()),
            Err(e) => no.push(format!("Its disks cannot be read: {e:#}")),
        }
        no
    }

    /// What would make that memory of use again, if somebody can do it.
    async fn way_back(&self, e: &Entry) -> Option<String> {
        let Memory::Kept(k) = e.memory.read().unwrap().clone() else { return None };
        let (version, _) = self.versions(e.vm().settings.arch()).await.ok()?;
        // With another processor, that would not be enough.
        (version != k.live.version && (k.live.accel == "tcg" || processor() == k.live.processor)).then(|| format!("put QEMU {}.{} back on this node", k.live.version.0, k.live.version.1))
    }

    /// Why that memory, in that folder, is of no use for this QEMU and this processor.
    async fn misfits(&self, vm: &Vm, k: &Kept, dir: &Path) -> Vec<String> {
        let mut no = match self.versions(vm.settings.arch()).await {
            Ok((version, machines)) => self.incompatible(&k.live, &self.accel_of(&vm.settings), version, &machines, true),
            Err(e) => vec![format!("Cannot check QEMU: {e:#}")],
        };
        match std::fs::metadata(dir.join(RAM)) {
            Ok(m) if m.len() == k.bytes => {}
            Ok(_) => no.push("The file of its memory is not whole".into()),
            Err(e) => no.push(format!("The file of its memory cannot be read: {e}")),
        }
        no
    }

    /// Whether it can go on, for whoever is about to start it.
    pub async fn memory_check(&self, id: u32) -> Result<Value> {
        let e = self.entry(id)?;
        let _op = self.turn_of(&e).await?;
        if e.runtime().is_some() {
            let (_, no) = self.suspend_objections(&e).await?;
            return Ok(json!({ "suspended": null, "reasons": no, "agent": e.guest_speaks(&self.vm_dir(id)).await, "snapshots": self.moments_view(&e).await }));
        }
        let no = self.wake_objections(&e).await;
        let back = if no.is_empty() { None } else { self.way_back(&e).await };
        Ok(json!({ "suspended": e.memory_view(), "reasons": no, "way_back": back, "agent": null, "snapshots": self.moments_view(&e).await }))
    }

    /// With `op` held, before starting it.
    pub(super) async fn waking(&self, e: &Entry) -> Result<Option<Arc<Kept>>> {
        if e.is_returning() {
            self.finish_return(e).await?;
        }
        if !e.is_suspended() {
            return Ok(None);
        }
        let no = self.wake_objections(e).await;
        if !no.is_empty() {
            let or = self.way_back(e).await.map(|w| format!("{w} and start it again, or ")).unwrap_or_default();
            return Err(Error::conflict(format!("It cannot go on where it was: {}. Its disks are as they were left. You can {or}start it from its disks and lose its memory, as after a power cut", no.join(". "))));
        }
        Ok(match &*e.memory.read().unwrap() {
            Memory::Kept(k) => Some(k.clone()),
            _ => None,
        })
    }

    /// Gives a QEMU that has just started, and waits for it, the memory of its machine. Its guest runs
    /// only once nothing can bring that memory back a second time.
    pub(super) async fn pour(&self, e: &Entry, k: &Kept) -> anyhow::Result<()> {
        let id = e.vm().id;
        let (vm_dir, dir) = (self.vm_dir(id), self.memory_dir(id));
        let ask = async |cmd: &str, args: Option<Value>| e.qmp(cmd, args).await.map_err(plain);
        cut(&self.data, "started").await;
        let address = local_address(&vm_dir, "incoming.sock")?;
        ask("migrate-incoming", Some(json!({ "uri": migration_uri(&address) }))).await?;
        let flow = Arc::new(Flow::default());
        let _ends = Ends(flow.clone());
        let (f, file) = (flow.clone(), File::open(dir.join(RAM))?);
        let reader = tokio::spawn(blocking(move || read_back(file, dial(&address)?, &f)));
        let mut last = (0, Instant::now());
        while !reader.is_finished() {
            let done = flow.done.load(Ordering::Relaxed);
            if done != last.0 {
                last = (done, Instant::now());
            }
            anyhow::ensure!(last.1.elapsed() < STUCK, "QEMU has taken nothing in for {} s", STUCK.as_secs());
            tokio::time::sleep(STEP).await;
        }
        let read = reader.await?;
        // If it closed its side, it says why.
        let begun = Instant::now();
        loop {
            let s = ask("query-migrate", None).await?;
            match s["status"].as_str().unwrap_or_default() {
                "completed" => break,
                "failed" => anyhow::bail!("QEMU does not take its memory: {}", s["error-desc"].as_str().unwrap_or("it does not say why")),
                _ => {}
            }
            if let Err(why) = &read {
                anyhow::bail!("{why:#}");
            }
            anyhow::ensure!(begun.elapsed() < STUCK, "QEMU does not finish taking its memory");
            tokio::time::sleep(STEP).await;
        }
        let (bytes, sum) = read?;
        anyhow::ensure!((bytes, &sum) == (k.bytes, &k.sum), "the file of its memory is damaged");
        cut(&self.data, "poured").await;
        write_atomic(&dir.join(GOING), &serde_json::to_vec(&Going { ran: k.live.running })?)?;
        std::fs::remove_file(dir.join(STATE))?;
        // Its disks are about to change.
        storage::sync_folder(&dir.join(STATE))?;
        *e.memory.write().unwrap() = Memory::None;
        cut(&self.data, "spent").await;
        if k.live.running {
            ask("cont", None).await?;
        }
        cut(&self.data, "awake").await;
        if let Err(e) = remove_all(&dir) {
            eprintln!("Warning: the memory of machine {id}, which is of no use any longer, could not be deleted: {e}");
        }
        Ok(())
    }

    /// It will start from its disks, as after a power cut.
    pub async fn forget_memory(&self, id: u32) -> Result<()> {
        let e = self.entry(id)?;
        let _op = self.turn_of(&e).await?;
        if !e.is_suspended() || e.runtime().is_some() {
            return Err(Error::conflict("This machine is not suspended"));
        }
        if e.is_returning() {
            self.finish_return(&e).await?;
            if !e.is_suspended() {
                return Ok(());
            }
        }
        std::fs::remove_file(self.memory_dir(id).join(STATE))?;
        *e.memory.write().unwrap() = Memory::None;
        cut(&self.data, "forgotten").await;
        Ok(remove_all(&self.memory_dir(id))?)
    }
}

fn plain(e: Error) -> anyhow::Error {
    anyhow::anyhow!(e.message)
}

fn remove_all(dir: &Path) -> std::io::Result<()> {
    match std::fs::remove_dir_all(dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        r => r,
    }
}

#[cfg(test)]
mod tests {
    use super::super::backup::tests::Lab;
    use super::*;
    use std::collections::HashMap;

    /// Where to interrupt the server of each data folder, and whether it is already there.
    pub(super) static CUTS: Mutex<Option<HashMap<PathBuf, (String, bool)>>> = Mutex::new(None);

    pub(super) async fn cut(data: &Path, point: &str) {
        let here = CUTS.lock().unwrap().as_mut().and_then(|c| c.get_mut(data)).is_some_and(|c| { c.1 |= c.0 == point; c.0 == point });
        if here {
            std::future::pending().await
        }
    }

    /// Counts in its memory and writes each number in the second sector of its first disk, some 18
    /// times per second. If it started again it would count from zero.
    pub(super) async fn counting() -> Lab {
        let lab = Lab::new().await;
        #[rustfmt::skip]
        let mut boot = vec![
            0x31, 0xc0, 0x8e, 0xd8, 0x8e, 0xc0, 0x8e, 0xd0, 0xbc, 0x00, 0x7c,         // segments and stack to zero
            0xc7, 0x06, 0x00, 0x06, 0x10, 0x00, 0xc7, 0x06, 0x02, 0x06, 0x01, 0x00,   // for the BIOS, at 0x600: 1 sector
            0xc7, 0x06, 0x04, 0x06, 0x00, 0x80, 0xc7, 0x06, 0x06, 0x06, 0x00, 0x00,   // from 0:0x8000
            0x66, 0xc7, 0x06, 0x08, 0x06, 0x01, 0x00, 0x00, 0x00,                     // to sector 1
            0x66, 0xc7, 0x06, 0x0c, 0x06, 0x00, 0x00, 0x00, 0x00,
            0x66, 0xc7, 0x06, 0x00, 0x80, 0x00, 0x00, 0x00, 0x00, 0xfb,               // mov dword [0x8000], 0; sti
            0x66, 0xff, 0x06, 0x00, 0x80,                                             // next: inc dword [0x8000]
            0xbe, 0x00, 0x06, 0xb8, 0x00, 0x43, 0xb2, 0x80, 0xcd, 0x13,               // int 0x13, write
            0xf4, 0xeb, 0xee,                                                         // hlt; jmp next
        ];
        boot.resize(510, 0);
        boot.extend([0x55, 0xaa]);
        let raw = lab.1.join("boot.raw");
        std::fs::write(&raw, &boot).unwrap();
        File::options().write(true).open(&raw).unwrap().set_len(1 << 30).unwrap();
        let disk = disk_path(&lab.0.vm_dir(100), 0);
        qemu::img(&lab.0.tools, ["convert".as_ref(), "-f".as_ref(), "raw".as_ref(), "-O".as_ref(), "qcow2".as_ref(), raw.as_os_str(), disk.as_os_str()]).await.unwrap();
        std::fs::remove_file(&raw).unwrap();
        lab
    }

    pub(super) async fn count(m: &Manager) -> u32 {
        let said = m.entry(100).unwrap().qmp("human-monitor-command", Some(json!({ "command-line": "xp /1wx 0x8000" }))).await.unwrap();
        let text = said.as_str().unwrap().trim().to_string();
        u32::from_str_radix(text.rsplit("0x").next().unwrap(), 16).unwrap_or_else(|_| panic!("{text}"))
    }

    /// Waits until it has counted up to `n`, and says how far it is.
    pub(super) async fn counts(m: &Manager, n: u32) -> u32 {
        let begun = Instant::now();
        loop {
            let c = count(m).await;
            if (n..1 << 24).contains(&c) {
                return c;
            }
            assert!(begun.elapsed() < Duration::from_secs(60), "it does not count: {c} of {n}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    pub(super) fn second_sector(raw: &Path) -> u32 {
        let mut b = [0; 4];
        let mut f = File::open(raw).unwrap();
        std::io::Seek::seek(&mut f, std::io::SeekFrom::Start(512)).unwrap();
        f.read_exact(&mut b).unwrap();
        std::fs::remove_file(raw).unwrap();
        u32::from_le_bytes(b)
    }

    /// Runs `work` until it gets to that point, where its server ends. The one that comes next.
    pub(super) async fn cut_at(m: &Arc<Manager>, data: &Path, point: &str, its_qemu_dies_too: bool, work: impl Future<Output = Result<()>> + Send + 'static) -> Arc<Manager> {
        CUTS.lock().unwrap().get_or_insert_default().insert(data.into(), (point.into(), false));
        let work = tokio::spawn(work);
        let begun = Instant::now();
        while !CUTS.lock().unwrap().as_ref().unwrap()[data].1 {
            assert!(begun.elapsed() < Duration::from_secs(60) && !work.is_finished(), "it does not get to {point}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        work.abort();
        let _ = work.await;
        CUTS.lock().unwrap().as_mut().unwrap().remove(data);
        m.disconnect().await;
        if its_qemu_dies_too && let Some(rt) = std::fs::read(m.vm_dir(100).join("runtime.json")).ok().and_then(|b| serde_json::from_slice::<Runtime>(&b).ok()) {
            let _ = m.probe(rt.pid);
            if let Some(p) = m.sys.lock().unwrap().process(Pid::from_u32(rt.pid)) {
                p.kill();
            }
            while m.probe(rt.pid).is_some() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
        let next = Lab::open(data);
        next.adopt().await;
        next
    }

    pub(super) async fn on_disk(m: &Manager) -> u32 {
        let (disk, raw) = (disk_path(&m.vm_dir(100), 0), m.data.join("look.raw"));
        qemu::img(&m.tools, ["convert".as_ref(), "-O".as_ref(), "raw".as_ref(), disk.as_os_str(), raw.as_os_str()]).await.unwrap();
        second_sector(&raw)
    }

    pub(super) async fn goes_on(m: &Arc<Manager>, from: u32) -> u32 {
        m.refresh(&m.entry(100).unwrap()).await;
        assert_eq!(m.entry(100).unwrap().runtime().unwrap().status, "running");
        let c = counts(m, from).await;
        // What was in the folder has gone, and so has its secret.
        assert!(!m.memory_dir(100).exists() && !m.entry(100).unwrap().is_suspended());
        counts(m, c + 5).await
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_suspended_machine_goes_on_where_it_was() {
        let lab = counting().await;
        let m = &lab.0;
        assert!(m.suspend(100).await.is_err(), "it is off");
        m.start(100).await.unwrap();
        let mut last = counts(m, 30).await;
        for turn in 0..2 {
            let said = m.suspend(100).await.unwrap().unwrap();
            println!("{said}");
            let e = m.entry(100).unwrap();
            assert!(e.runtime().is_none() && e.is_suspended());
            let written = on_disk(m).await;
            assert!(written >= last, "{written} {last}");
            let view = serde_json::to_value(m.view(100).unwrap()).unwrap();
            assert!(view["status"] == "stopped" && view["suspended"]["bytes"].as_u64().unwrap() > 1 << 16, "{view}");
            #[cfg(unix)]
            for (f, mode) in [("", 0o700), (RAM, 0o600)] {
                let m = std::fs::metadata(m.memory_dir(100).join(f)).unwrap();
                assert_eq!(std::os::unix::fs::PermissionsExt::mode(&m.permissions()) & 0o777, mode);
            }
            // Nothing that would leave the memory without its disks.
            let refused = |e: Error| assert!(e.message.contains("is suspended"), "{}", e.message);
            refused(m.suspend(100).await.unwrap_err());
            refused(m.resize_disk(100, 0, 2).await.unwrap_err());
            refused(m.add_disk(100, NewDisk { size_gib: 1, ..Default::default() }).await.unwrap_err());
            refused(m.snapshot_create(100, "x").await.unwrap_err());
            refused(m.move_disk(100, 0, None).await.unwrap_err());
            refused(m.set_template(100, true).await.unwrap_err());
            let mut s = e.vm().settings;
            s.memory_mib = 96;
            refused(m.update(100, s.clone(), false).await.unwrap_err());
            if turn == 0 {
                m.update(100, s, true).await.unwrap();
                assert_eq!((e.vm().settings.memory_mib, e.vm().next.unwrap().memory_mib), (64, 96), "for when it starts from zero");
            }
            // As if the node had been restarted.
            m.disconnect().await;
            let second = Lab::open(&lab.1);
            second.adopt().await;
            assert_eq!(second.memory_check(100).await.unwrap()["reasons"], json!([]));
            second.start(100).await.unwrap();
            last = goes_on(&second, written).await;
            assert_eq!(second.entry(100).unwrap().vm().settings.memory_mib, 64);
            second.disconnect().await;
            *e.runtime.write().unwrap() = second.entry(100).unwrap().runtime();
            e.know_memory(&m.vm_dir(100));
        }
        // From zero, with what was waiting.
        m.stop(100).await.unwrap();
        m.start(100).await.unwrap();
        assert_eq!(m.entry(100).unwrap().vm().settings.memory_mib, 96);
        assert!(count(m).await < last);
        lab.end().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_paused_one_is_still_paused_when_it_comes_back() {
        let lab = counting().await;
        let m = &lab.0;
        m.start(100).await.unwrap();
        counts(m, 10).await;
        m.command(100, "stop").await.unwrap();
        let at = count(m).await;
        m.suspend(100).await.unwrap();
        m.start(100).await.unwrap();
        assert_eq!((m.entry(100).unwrap().runtime().unwrap().status.as_str(), count(m).await), ("paused", at));
        m.command(100, "cont").await.unwrap();
        goes_on(m, at + 1).await;
        lab.end().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn wherever_it_is_cut_it_is_on_one_side() {
        let lab = counting().await;
        let mut m = lab.0.clone();
        let mut last = 0;
        for point in ["noted", "stopped", "written", "suspended", "started", "poured", "spent", "awake", "forgotten"] {
            for its_qemu_dies_too in [false, true] {
                // Shown only if it fails.
                println!("cut at {point}, with its QEMU: {its_qemu_dies_too}");
                if m.entry(100).unwrap().runtime().is_none() {
                    m.start(100).await.unwrap();
                }
                last = counts(&m, if last == 0 { 20 } else { last }).await;
                let coming = ["started", "poured", "spent", "awake", "forgotten"].contains(&point);
                if coming {
                    m.suspend(100).await.unwrap();
                }
                let (first, p) = (m.clone(), point.to_string());
                let next = cut_at(&m, &lab.1, point, its_qemu_dies_too, async move {
                    match p.as_str() {
                        "forgotten" => first.forget_memory(100).await,
                        _ if coming => first.start(100).await,
                        _ => first.suspend(100).await.map(drop),
                    }
                }).await;
                let e = next.entry(100).unwrap();
                let asleep = ["suspended", "started", "poured"].contains(&point);
                assert_eq!(e.is_suspended(), asleep);
                assert_eq!(e.runtime().is_some(), !asleep && !its_qemu_dies_too && point != "forgotten");
                assert_eq!(next.memory_dir(100).exists(), asleep);
                if asleep {
                    next.start(100).await.unwrap();
                }
                if e.runtime().is_some() {
                    last = goes_on(&next, last).await;
                } else {
                    // Off, as after a power cut.
                    last = 0;
                }
                m = next;
            }
        }
        if m.entry(100).unwrap().runtime().is_some() {
            m.stop(100).await.unwrap();
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn does_not_go_on_with_what_is_no_longer_the_same() {
        let lab = counting().await;
        let m = &lab.0;
        m.start(100).await.unwrap();
        let at = counts(m, 20).await;
        m.suspend(100).await.unwrap();
        let e = m.entry(100).unwrap();
        let (ram, state) = (m.memory_dir(100).join(RAM), m.memory_dir(100).join(STATE));
        let good = std::fs::read(&ram).unwrap();
        let refused = async |why: &str| {
            let said = m.start(100).await.unwrap_err().message;
            assert!(said.contains(why), "{said}");
            assert!(e.runtime().is_none() && e.is_suspended(), "{why}");
        };
        // One bit in the memory of the guest.
        let mut bad = good.clone();
        let middle = bad.len() / 2;
        bad[middle] ^= 1;
        std::fs::write(&ram, &bad).unwrap();
        refused("").await;
        std::fs::write(&ram, &good[..middle]).unwrap();
        refused("is not whole").await;
        std::fs::write(&ram, &good).unwrap();
        // Another QEMU, another processor.
        let text = std::fs::read_to_string(&state).unwrap();
        let mut v: Value = serde_json::from_str(&text).unwrap();
        v["live"]["version"] = json!([99, 0]);
        v["live"]["accel"] = json!("kvm");
        v["live"]["processor"]["model"] = json!("Other");
        std::fs::write(&state, v.to_string()).unwrap();
        e.know_memory(&m.vm_dir(100));
        refused("its memory was written by 99.0").await;
        refused("processors are different").await;
        refused("You can start it from its disks and lose its memory").await;
        assert!(m.memory_check(100).await.unwrap()["way_back"].is_null());
        let mut v: Value = serde_json::from_str(&text).unwrap();
        v["live"]["version"] = json!([99, 0]);
        std::fs::write(&state, v.to_string()).unwrap();
        e.know_memory(&m.vm_dir(100));
        refused("You can put QEMU 99.0 back on this node and start it again, or start it from its disks and lose its memory").await;
        assert_eq!(m.memory_check(100).await.unwrap()["way_back"], "put QEMU 99.0 back on this node");
        std::fs::write(&state, "{").unwrap();
        e.know_memory(&m.vm_dir(100));
        refused("damaged").await;
        std::fs::write(&state, &text).unwrap();
        e.know_memory(&m.vm_dir(100));
        // Somebody wrote to its disk.
        let disk = disk_path(&m.vm_dir(100), 1);
        let was = std::fs::metadata(&disk).unwrap().modified().unwrap();
        File::options().write(true).open(&disk).unwrap().set_modified(was + Duration::from_secs(1)).unwrap();
        refused("disks changed").await;
        File::options().write(true).open(&disk).unwrap().set_modified(was).unwrap();
        m.start(100).await.unwrap();
        goes_on(m, at).await;
        // Only with its disks.
        m.suspend(100).await.unwrap();
        m.forget_memory(100).await.unwrap();
        assert!(m.forget_memory(100).await.is_err() && !m.memory_dir(100).exists());
        m.start(100).await.unwrap();
        assert!(count(m).await < at || count(m).await > 1 << 24);
        lab.end().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn one_that_cannot_be_written_goes_on() {
        let lab = counting().await;
        let m = &lab.0;
        m.start(100).await.unwrap();
        let at = counts(m, 10).await;
        // Its socket cannot be made.
        std::fs::create_dir(m.vm_dir(100).join("memory.sock")).unwrap();
        let said = m.suspend(100).await.unwrap_err().message;
        assert!(said.contains("goes on running"), "{said}");
        goes_on(m, at).await;
        lab.end().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn nothing_touches_its_disks_while_it_is_suspended() {
        let lab = counting().await;
        let m = &lab.0;
        m.start(100).await.unwrap();
        m.snapshot_create(100, "before").await.unwrap();
        let at = counts(m, 20).await;
        m.suspend(100).await.unwrap();
        assert!(m.snapshot_create(100, "now").await.is_err());
        assert!(m.snapshot_with_memory(100, "now").await.is_err());
        assert!(m.snapshot_rollback(100, "before").await.is_err());
        assert!(m.snapshot_delete(100, "before").await.is_err());
        // A copy only reads them, and says what it does not have.
        m.backup(100, false).await.unwrap();
        let b = lab.newest().await;
        let id = m.restore_backup(b["id"].as_str().unwrap().into(), None, false, vec![]).await.unwrap();
        assert!(!m.entry(id).unwrap().is_suspended() && !m.memory_dir(id).exists());
        lab.same_disks(100, id).await;
        // And with all that its memory is still good.
        assert_eq!(m.memory_check(100).await.unwrap()["reasons"], json!([]));
        m.start(100).await.unwrap();
        goes_on(m, at).await;
        m.suspend(100).await.unwrap();
        m.delete(100).await.unwrap();
        assert!(!m.vm_dir(100).exists());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn its_clock_is_put_right_when_it_goes_on() {
        use crate::agent::{Line, fake::{Agent, Mood}};
        let lab = counting().await;
        let m = &lab.0;
        let e = m.entry(100).unwrap();
        m.start(100).await.unwrap();
        counts(m, 10).await;
        m.look(&e).await;
        assert_eq!((m.memory_check(100).await.unwrap()["agent"].clone(), e.guest_view().unwrap().get("late")), (json!(false), None));
        m.suspend(100).await.unwrap();
        tokio::time::sleep(Duration::from_secs(3)).await;
        m.start(100).await.unwrap();
        // Nobody answers, and it says so for as long as it is not known.
        m.look(&e).await;
        assert!(e.guest_view().unwrap()["late"]["seconds"].as_u64().is_some_and(|s| (3..60).contains(&s)));
        let agent = Agent::new(Mood::Good).await;
        *e.guest.fake.lock().unwrap() = Some(Line::Open(agent.endpoint()));
        let begun = Instant::now();
        while e.guest_view().unwrap().get("late").is_some() {
            assert!(begun.elapsed() < Duration::from_secs(30));
            tokio::time::sleep(STEP).await;
        }
        assert!(agent.saw("guest-set-time"));
        assert_eq!(m.memory_check(100).await.unwrap()["agent"], json!(true));
        lab.end().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_device_and_the_memory_do_not_go_together() {
        let lab = counting().await;
        let m = &lab.0;
        let e = m.entry(100).unwrap();
        m.start(100).await.unwrap();
        counts(m, 10).await;
        m.snapshot_with_memory(100, "before").await.unwrap();
        let without = e.vm();
        let with = Vm { devices: crate::devices::with_a_device(&without).devices, ..without.clone() };
        m.save(&e, with.clone()).unwrap();
        for r in [m.suspend(100).await.map(drop), m.snapshot_with_memory(100, "with").await.map(drop), m.snapshot_return(100, "before").await] {
            let said = r.unwrap_err();
            assert!(said.status == 409 && said.message.contains("DataTraveler"), "{}", said.message);
        }
        let v = m.memory_check(100).await.unwrap();
        assert!([&v["reasons"], &v["snapshots"]["before"]["reasons"]].iter().all(|r| r.to_string().contains("DataTraveler")), "{v}");
        // Only the disks, as always.
        m.snapshot_create(100, "disks").await.unwrap();
        m.save(&e, without.clone()).unwrap();
        m.suspend(100).await.unwrap();
        let said = m.give_device(100, with.devices[0].device.clone(), true).await.unwrap_err().message;
        assert!(said.contains("suspended"), "{said}");
        // One that came some other way: it does not start with it, and taking it away is the way out.
        m.save(&e, with).unwrap();
        assert!(m.start(100).await.unwrap_err().message.contains("DataTraveler"));
        m.save(&e, without).unwrap();
        m.start(100).await.unwrap();
        lab.end().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn wakes_with_room_for_the_memory_that_its_guest_had_not_given_back() {
        let lab = counting().await;
        let m = &lab.0;
        m.start(100).await.unwrap();
        counts(m, 10).await;
        m.suspend(100).await.unwrap();
        let state = m.memory_dir(100).join(STATE);
        let mut k: Kept = serde_json::from_slice(&std::fs::read(&state).unwrap()).unwrap();
        let vm = m.entry(100).unwrap().vm();
        assert_eq!((k.had_mib, k.with_all_it_had(&vm).settings.memory_mib), (64, 64));
        k.had_mib = 3000;
        assert_eq!(k.with_all_it_had(&vm).settings.memory_mib, 3000);
        k.had_mib = 32;
        assert_eq!(k.with_all_it_had(&vm).settings.memory_mib, 64);
        m.delete(100).await.unwrap();
    }

    /// Needs the packages swtpm and ovmf (or edk2-ovmf).
    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs swtpm and the UEFI firmware with the keys of Microsoft"]
    async fn its_tpm_and_its_firmware_are_of_the_same_instant() {
        let lab = Lab::new().await;
        let m = &lab.0;
        assert!(m.tools.swtpm.is_some() && m.tools.secure.is_some(), "install swtpm and ovmf");
        let e = m.entry(100).unwrap();
        let on = Settings { firmware: Firmware::Uefi, secure_boot: true, tpm: true, memory_mib: 256, ..e.vm().settings };
        m.update(100, on, false).await.unwrap();
        let dir = m.vm_dir(100);
        m.start(100).await.unwrap();
        for _ in 0..300 {
            if crate::tpm::read(&dir).unwrap().is_some() { break }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let running = async || {
            assert_eq!(e.qmp("query-status", None).await.unwrap()["status"], "running");
            assert_eq!(e.qmp("query-tpm", None).await.unwrap()[0]["model"], "tpm-crb");
            assert!(crate::tpm::alive(&dir));
        };
        m.suspend(100).await.unwrap();
        assert!(!crate::tpm::alive(&dir) && crate::tpm::read(&dir).unwrap().is_some());
        m.start(100).await.unwrap();
        running().await;
        m.snapshot_with_memory(100, "one").await.unwrap();
        running().await;
        let vars = || std::fs::read(qemu::vars_path(&dir)).unwrap();
        m.stop(100).await.unwrap();
        let then = vars();
        std::fs::write(qemu::vars_path(&dir), vec![7; then.len()]).unwrap();
        m.snapshot_return(100, "one").await.unwrap();
        running().await;
        assert!(vars() != vec![7; then.len()]);
        lab.end().await;
    }
}
