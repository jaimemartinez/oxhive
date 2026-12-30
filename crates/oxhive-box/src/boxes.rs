//! The containers of this node: what they are, on disk, and what is being done with them.

use crate::config::Config;
use crate::disk::{self, make_dir, sync_dir, taken, write_atomic};
use crate::image::{Images, now, show};
use crate::keep::{Alive, Order, console_of, older, read_log, reason, runtime, take_terminal};
use crate::net::{self, Published};
use crate::platform;
use crate::proto::*;
use crate::run::{LONG, SHORT, find, others_end, tool, wait};
use crate::spec::{self, Given};
use crate::term::Terms;
use base64::Engine;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::fs::{File, OpenOptions};
use std::os::unix::fs::{PermissionsExt, chown};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Record {
    id: u32,
    identity: String,
    settings: Settings,
    image: Origin,
    created: u64,
    ended: Option<Ended>,
}

/// In the memory of the node, beside the container: a restart of the node ends them both.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Running {
    alive: Alive,
    started: u64,
    /// With which settings.
    with: Settings,
    #[serde(default)]
    held: Vec<Held>,
    paused: bool,
    #[serde(default)]
    replaced: Option<Replaced>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Store {
    name: String,
    size_gib: u64,
    created: u64,
    /// Nobody has used it yet.
    fresh: bool,
}

struct Cell {
    id: u32,
    record: Mutex<Record>,
    running: Mutex<Option<Running>>,
    busy: Mutex<Option<&'static str>>,
    /// Somebody wants it stopped at once, while it was given time to end.
    hurry: AtomicBool,
    /// The same terminal of a system that the process that stays with it reads, to give it to another if that one ends alone.
    console: Mutex<Option<File>>,
}

/// While it exists, nobody else does anything with the container.
struct Hold(Arc<Cell>);
impl Drop for Hold {
    fn drop(&mut self) {
        *self.0.busy.lock().unwrap() = None;
    }
}

impl Cell {
    fn hold(self: &Arc<Self>, what: &'static str) -> Result<Hold> {
        let mut b = self.busy.lock().unwrap();
        match *b {
            Some(now) => Err(busy(format!("The container is {now}: wait until it ends"))),
            None => {
                *b = Some(what);
                Ok(Hold(self.clone()))
            }
        }
    }

    fn record(&self) -> Record {
        self.record.lock().unwrap().clone()
    }

    /// The same, but it waits for the one that has it.
    fn hold_soon(self: &Arc<Self>, what: &'static str, limit: Duration) -> Result<Hold> {
        let since = Instant::now();
        loop {
            match self.hold(what) {
                Err(e) if e.why == Why::Busy && since.elapsed() < limit => std::thread::sleep(Duration::from_millis(20)),
                other => return other,
            }
        }
    }

    fn running(&self) -> Option<Running> {
        self.running.lock().unwrap().clone()
    }

    fn require_stopped(&self) -> Result<()> {
        if self.running().is_some() { Err(busy("Stop the container first")) } else { Ok(()) }
    }
}

/// What a backup is reading.
struct Tap {
    /// Of a stopped one: it cannot start meanwhile.
    hold: Option<Hold>,
    disks: Vec<(String, PathBuf)>,
    /// Of a running one, whose contents were set aside.
    shadowed: bool,
}

struct Restoring {
    record: Record,
    disks: Vec<PathBuf>,
}

pub struct Boxes {
    pub c: Arc<Config>,
    pub images: Images,
    pub terms: Terms,
    map: RwLock<BTreeMap<u32, Arc<Cell>>>,
    /// To give numbers and names, one at a time.
    naming: Mutex<()>,
    volumes: Mutex<()>,
    /// Volumes that something still used when this began, to be put right when it ends.
    late: Mutex<Vec<String>>,
    filter: Mutex<()>,
    taps: Mutex<HashMap<u32, Tap>>,
    restoring: Mutex<HashMap<u32, Restoring>>,
    health: Mutex<Option<(Instant, Status)>>,
    crowds: Mutex<net::Crowds>,
    /// Tried once: the drive of the data does not change while this runs.
    direct: OnceLock<bool>,
}

fn read<T: serde::de::DeserializeOwned>(p: &Path) -> Option<T> {
    serde_json::from_slice(&std::fs::read(p).ok()?).ok()
}

fn put(p: &Path, v: &impl Serialize) -> Result<()> {
    Ok(write_atomic(p, &serde_json::to_vec(v)?)?)
}

/// Something with settings in `at`. What an earlier version refuses among them goes beside, where it does not look.
fn put_with(p: &Path, at: &str, v: &impl Serialize) -> Result<()> {
    let mut v = serde_json::to_value(v)?;
    let later = take_later(&mut v[at]);
    if !later.is_null() {
        v["later"] = later;
    }
    put(p, &v)
}

fn read_with<T: serde::de::DeserializeOwned>(p: &Path, at: &str) -> Option<T> {
    let mut v = read::<serde_json::Value>(p)?;
    let later = v.as_object_mut()?.remove("later").unwrap_or_default();
    put_later(v.get_mut(at)?, later);
    serde_json::from_value(v).ok()
}

fn new_identity() -> Result<String> {
    let mut b = [0; 16];
    std::io::Read::read_exact(&mut File::open("/dev/urandom")?, &mut b)?;
    Ok(b.iter().map(|b| format!("{b:02x}")).collect())
}

fn random_mac() -> Result<String> {
    let mut b = [0; 4];
    std::io::Read::read_exact(&mut File::open("/dev/urandom")?, &mut b)?;
    Ok(format!("56:6f:{:02x}:{:02x}:{:02x}:{:02x}", b[0], b[1], b[2], b[3]))
}

/// The addresses of the cards are ours: whoever asks can only keep the ones there were.
fn number_cards(s: &mut Settings, before: &[BoxNetwork]) -> Result<()> {
    for n in &mut s.networks {
        if let BoxNetwork::Named { network, mac, .. } = n {
            let old = before.iter().find_map(|b| if let BoxNetwork::Named { network: x, mac, .. } = b { (x == network).then(|| mac.clone()).flatten() } else { None });
            *mac = Some(old.map_or_else(random_mac, Ok)?);
        }
    }
    Ok(())
}

/// Ends all the processes of a group and waits for it, also if the group is not there.
fn end_group(dir: &Path) -> Result<()> {
    let since = Instant::now();
    while std::fs::read_to_string(dir.join("cgroup.events")).is_ok_and(|e| e.contains("populated 1")) {
        if std::fs::write(dir.join("cgroup.kill"), "1").is_err() {
            // A kernel before 5.14.
            for p in std::fs::read_to_string(dir.join("cgroup.procs")).unwrap_or_default().lines().filter_map(|p| rustix::process::Pid::from_raw(p.parse().ok()?)) {
                let _ = rustix::process::kill_process(p, rustix::process::Signal::KILL);
            }
        }
        if since.elapsed() > Duration::from_secs(20) {
            return Err(failed("The container does not end: something of the node that it uses does not answer"));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

/// Where the disks of a container are mounted. One by one and only if they are empty: if a disk were
/// still there, this fails and deletes nothing of it.
fn delete_door(door: &Path) -> Result<()> {
    for e in std::fs::read_dir(door).into_iter().flatten().flatten() {
        if e.file_name() == "files" {
            delete_tree(&e.path())?;
        } else {
            std::fs::remove_dir(e.path()).map_err(|e| failed(format!("a disk of the container is still in its place: {e}")))?;
        }
    }
    match std::fs::remove_dir(door) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

/// How long whoever begins waits for what another of us left running.
const PATIENCE: Duration = Duration::from_secs(5);
const INDIRECT: &str = "The file system where the containers are kept does not let their disks be written directly, so what they write goes through the memory once more and counts as theirs. A container with less than 512 MiB that writes fast can be ended for lack of memory. Give it more, or keep the data of Oxhive on ext4 or XFS";

/// Never goes through a link, and goes on if it is not there.
fn delete_tree(p: &Path) -> Result<()> {
    match std::fs::remove_dir_all(p) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

/// That this node runs the programs of an image, and that its container may use what they need.
fn check_platform(name: Option<&str>, s: &Settings) -> Result<()> {
    match platform::wanted(name)? {
        Some(p) if p.name == "linux/386" && s.protocols == Some(Protocols::Usual) => Err(refused("Its programs are of 32 bits, and need “Any, and programs of 32 bits” in Protocols (`any`): how they use the network cannot be looked at")),
        _ => Ok(()),
    }
}

impl Boxes {
    /// Finds the containers that run and puts right whatever a death of ours left halfway.
    pub fn open(c: Config) -> Result<Arc<Self>> {
        let c = Arc::new(c);
        for (d, mode) in [(c.data.clone(), 0o711), (c.data.join("boxes"), 0o700), (c.data.join("volumes"), 0o700), (c.run.clone(), 0o755), (c.run.join("b"), 0o700), (c.run.join("raw"), 0o700), (c.run.join("runtime"), 0o700), (c.run.join("c"), 0o711)] {
            make_dir(&d, mode)?;
        }
        let this = Self {
            images: Images::open(c.clone())?, c, terms: Terms::default(), map: RwLock::default(), naming: Mutex::default(), volumes: Mutex::default(), filter: Mutex::default(),
            late: Mutex::default(), crowds: Mutex::default(), taps: Mutex::default(), restoring: Mutex::default(), health: Mutex::default(), direct: OnceLock::new(),
        };
        this.recover()?;
        Ok(Arc::new(this))
    }

    /// Nobody is answered until it ends, so it waits for nothing that may take long: that is left for `watch`.
    fn recover(&self) -> Result<()> {
        others_end(&self.c, PATIENCE);
        let since = Instant::now();
        // Those that a tool goes on making larger, which nobody can stop.
        let growing: Vec<String> = self.volumes()?.into_iter().map(|v| v.name).filter(|n| !disk::is_free(&self.volume_dir(n).join("disk.img"), PATIENCE.saturating_sub(since.elapsed()))).collect();
        let left = |d: &str| growing.iter().any(|n| self.c.volume(n) == d);
        let mut half = vec![];
        for e in std::fs::read_dir(self.c.data.join("boxes"))?.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if let Some(id) = name.strip_prefix(".new-").or(name.strip_prefix(".gone-")) {
                half.push((id.parse().ok(), e.path()));
                continue;
            }
            let Some(id) = name.parse::<u32>().ok().filter(|i| is_box(*i)) else { continue };
            match read_with::<Record>(&e.path().join("box.json"), "settings").filter(|r| r.id == id) {
                Some(r) => drop(self.map.write().unwrap().insert(id, Arc::new(Cell { id, record: Mutex::new(r), running: Mutex::default(), busy: Mutex::default(), hurry: AtomicBool::default(), console: Mutex::default() }))),
                // Its disk is left as it is, for whoever knows what happened.
                None => eprintln!("The record of container {id} cannot be read: it is not shown"),
            }
        }
        // One that cannot be put right does not leave the others without anybody. What is left of it is
        // tried again when it starts, and one that ended, all the time.
        let told = |what: &str, done: Result<()>| if let Err(e) = done { eprintln!("Could not put {what} right: {e}") };
        for cell in self.all() {
            told(&format!("container {}", cell.id), self.find_again(&cell));
        }
        for (id, path) in half {
            // Its number says what to close, and only while there is nobody with that number: what was left
            // halfway a while ago never decides about what is there now.
            let alone = id.filter(|id| !self.c.dir(*id).exists());
            told(&path.display().to_string(), alone.map_or(Ok(()), |id| self.clean(id)).and_then(|()| delete_tree(&path)));
        }
        // Devices and mounts of nobody.
        let used: Vec<String> = self.all().iter().filter_map(|x| Some((x.id, x.running()?))).flat_map(|(id, r)| std::iter::once(self.c.name(id)).chain(r.with.mounts.iter().map(|m| self.c.volume(&m.volume))).collect::<Vec<_>>()).collect();
        let raw = self.c.run.join("raw");
        for m in disk::mounts().iter().filter(|m| m.parent() == Some(&raw) && !used.iter().any(|u| m.ends_with(u)) && !m.file_name().and_then(|n| n.to_str()).is_some_and(left)) {
            told(&m.display().to_string(), disk::unmount(&self.c, m));
        }
        for d in disk::devices(&self.c)?.iter().filter(|d| !d.ends_with("-real") && !d.ends_with("-then") && !used.contains(d) && !left(d)) {
            told(d, disk::close_within(&self.c, d, PATIENCE));
        }
        disk::forget_loops(&self.c);
        for f in std::fs::read_dir(self.c.data.join("volumes"))?.flatten().filter(|f| f.file_name().to_string_lossy().starts_with('.')) {
            told(&f.path().display().to_string(), delete_tree(&f.path()));
        }
        for v in self.volumes()? {
            let dev = self.c.volume(&v.name);
            // Also one that could not be closed: opening it again would wait for the same.
            if left(&dev) || disk::is_open(&dev) && !used.contains(&dev) {
                eprintln!("The volume {} is put right later: something still uses it", v.name);
                self.late.lock().unwrap().push(v.name);
            } else {
                told(&format!("volume {}", v.name), self.level(&v.name).map(drop));
            }
        }
        if self.all().iter().any(|x| x.running().is_some_and(|r| r.with.has_nat())) {
            self.publish()?;
        }
        Ok(())
    }

    fn find_again(&self, cell: &Cell) -> Result<()> {
        let state = self.state(cell.id);
        let was = read_with::<Running>(&state.join("running.json"), "with");
        match was {
            Some(r) if r.alive.is() => {
                *cell.running.lock().unwrap() = Some(r.clone());
                let whole = std::iter::once(self.c.name(cell.id)).chain(r.with.mounts.iter().map(|m| self.c.volume(&m.volume))).map(|n| disk::unshadow(&self.c, &n)).collect::<Vec<_>>();
                self.freeze(cell.id, r.paused);
                if self.is_kept(cell.id) { self.hold_console(cell) } else { self.replace_keeper(cell) }
                whole.into_iter().collect()
            }
            Some(r) => {
                *cell.running.lock().unwrap() = Some(r);
                self.finish(cell)
            }
            None if state.exists() => self.clean(cell.id),
            None => Ok(()),
        }
    }

    // ---- Looking ----

    fn all(&self) -> Vec<Arc<Cell>> {
        self.map.read().unwrap().values().cloned().collect()
    }

    fn cell(&self, id: u32) -> Result<Arc<Cell>> {
        self.map.read().unwrap().get(&id).cloned().ok_or_else(|| missing(format!("Container {id} does not exist")))
    }

    /// What happens with it while it runs. Only root gets here.
    fn state(&self, id: u32) -> PathBuf {
        self.c.run.join("b").join(id.to_string())
    }

    fn group(&self, id: u32) -> PathBuf {
        Path::new("/sys/fs/cgroup").join(spec::slice(&self.c)).join(format!("{}.scope", self.c.name(id)))
    }

    fn view(&self, x: &Cell) -> View {
        let (r, run) = (x.record(), x.running());
        let dir = self.c.dir(x.id);
        let replaced = run.as_ref().and_then(|r| r.replaced.clone());
        View {
            id: x.id,
            identity: r.identity,
            created: r.created,
            state: match &run {
                None => State::Stopped,
                Some(r) if r.paused => State::Paused,
                Some(_) => State::Running,
            },
            started: run.as_ref().map(|r| r.started),
            ended: r.ended,
            busy: x.busy.lock().unwrap().map(str::to_owned),
            address: run.as_ref().filter(|r| r.with.has_nat()).map(|_| self.c.addresses(x.id).1),
            held: run.as_ref().map(|r| r.held.clone()).unwrap_or_default(),
            used: taken(&dir.join("disk.img")),
            snapshots: self.snapshots(x.id),
            missing: r.settings.missing(),
            has: run.as_ref().map(|w| (w.with.cpu, w.with.memory_mib)),
            pending: run.is_some_and(|w| w.with != Settings { name: w.with.name.clone(), autostart: w.with.autostart, restart: w.with.restart, connection_limit: w.with.connection_limit, ..r.settings.clone() }),
            settings: r.settings.without_secrets(),
            image: r.image,
            replaced,
        }
    }

    pub fn list(&self) -> Vec<View> {
        self.all().iter().map(|x| self.view(x)).collect()
    }

    pub fn look(&self, id: u32) -> Result<View> {
        Ok(self.view(&*self.cell(id)?))
    }

    pub fn status(&self) -> Status {
        let mut h = self.health.lock().unwrap();
        let mut s = match &*h {
            Some((at, s)) if at.elapsed() < Duration::from_secs(60) && s.problems.is_empty() => s.clone(),
            _ => {
                let s = self.examine();
                *h = Some((Instant::now(), s.clone()));
                s
            }
        };
        (s.free, s.total) = disk::room(&self.c.data).unwrap_or_default();
        s.pulling = self.images.pulling();
        s
    }

    fn examine(&self) -> Status {
        let c = &self.c;
        let mut s = Status { platforms: platform::here(), ..Status::default() };
        match tool(c, &c.runtime, &["--version"], SHORT) {
            Ok(v) => s.runtime = v.lines().next().unwrap_or_default().to_string(),
            Err(e) => s.problems.push(format!("The container runtime cannot be used: {e}")),
        }
        for t in ["mkfs.ext4", "e2fsck", "resize2fs", "dmsetup", "losetup", "mount", "umount", "nft", "ip", "nsenter", "systemd-run", "xz"] {
            s.problems.extend(find(c, t).err().map(|e| e.message));
        }
        if !Path::new("/sys/fs/cgroup/cgroup.controllers").exists() {
            s.problems.push("This node does not use version 2 of the control groups, so no limit would hold".into());
        }
        if !Path::new("/run/systemd/system").exists() {
            s.problems.push("Containers need systemd, which keeps them running apart from this module".into());
        }
        s.problems.extend(disk::Users::new(c, c.owner(FIRST_ID)).err().map(|e| e.message));
        if net::resolvers(&[], true).is_empty() {
            s.warnings.push("This node has no name servers that a container behind NAT could use".into());
        }
        if !self.direct.get_or_init(|| disk::writes_directly(c, &c.data).unwrap_or(true)) {
            s.warnings.push(INDIRECT.into());
        }
        s
    }

    fn require_health(&self) -> Result<()> {
        match self.status().problems.first() {
            Some(p) => Err(Fault::new(Why::Absent, format!("Containers cannot run on this node. {p}"))),
            None => Ok(()),
        }
    }

    fn require_room(&self, bytes: u64) -> Result<()> {
        let free = disk::room(&self.c.data)?.0;
        if free < bytes + self.c.reserve {
            return Err(busy(format!("There is not enough room on the node: {} MiB are needed and {} are free, of which {} are kept for the containers that run", bytes >> 20, free >> 20, self.c.reserve >> 20)));
        }
        Ok(())
    }

    // ---- Making and changing ----

    /// A number that was never used here, not even by one that is gone.
    fn number(&self) -> Result<u32> {
        let file = self.c.data.join("last");
        // By their folders: also one whose record cannot be read has its number.
        let there = std::fs::read_dir(self.c.data.join("boxes"))?.flatten().filter_map(|e| e.file_name().to_str()?.rsplit('-').next()?.parse().ok()).filter(|n| is_box(*n));
        let last = read::<u32>(&file).unwrap_or(FIRST_ID - 1).max(there.max().unwrap_or(0));
        let id = last + 1;
        if !is_box(id) {
            return Err(busy("This node has given all the numbers for containers"));
        }
        put(&file, &id)?;
        Ok(id)
    }

    pub fn given(&self, last: u32) -> Result<()> {
        if !is_box(last) {
            return Err(refused("That is not the number of a container"));
        }
        let _one = self.naming.lock().unwrap();
        let file = self.c.data.join("last");
        if read::<u32>(&file).is_none_or(|n| n < last) { put(&file, &last) } else { Ok(()) }
    }

    /// Against the others: names, volumes and ports are of one.
    fn check_others(&self, id: u32, s: &Settings) -> Result<()> {
        for m in &s.mounts {
            if !self.c.data.join("volumes").join(&m.volume).join("volume.json").exists() {
                return Err(refused(format!("There is no volume {}", m.volume)));
            }
        }
        for x in self.all().iter().filter(|x| x.id != id) {
            let o = x.record().settings;
            if o.name == s.name {
                return Err(busy(format!("There is already a container called {}", s.name)));
            }
            if let Some(m) = s.mounts.iter().find(|m| o.mounts.iter().any(|y| y.volume == m.volume)) {
                return Err(busy(format!("The volume {} is of the container {}", m.volume, o.name)));
            }
            if let Some(p) = s.ports().find(|p| o.ports().any(|y| y.host == p.host && y.protocol == p.protocol)) {
                return Err(busy(format!("Port {} of the node is published by the container {}", p.host, o.name)));
            }
        }
        Ok(())
    }

    fn adopt(&self, r: Record, dir: &Path) -> Result<u32> {
        put_with(&dir.join("box.json"), "settings", &r)?;
        sync_dir(dir)?;
        let at = self.c.dir(r.id);
        std::fs::rename(dir, &at)?;
        sync_dir(at.parent().expect("inside the data folder"))?;
        let id = r.id;
        self.map.write().unwrap().insert(id, Arc::new(Cell { id, record: Mutex::new(r), running: Mutex::default(), busy: Mutex::default(), hurry: AtomicBool::default(), console: Mutex::default() }));
        Ok(id)
    }

    fn new_dir(&self, id: u32) -> Result<PathBuf> {
        let dir = self.c.data.join("boxes").join(format!(".new-{id}"));
        make_dir(&dir, 0o700)?;
        Ok(dir)
    }

    pub fn create(&self, mut settings: Settings, image: &str) -> Result<u32> {
        settings.check()?;
        settings.protocols = settings.protocols.or(Some(Protocols::Usual));
        self.require_health()?;
        let image = self.images.get(image)?;
        check_platform(image.platform.as_deref(), &settings)?;
        if let Some(e) = settings.env.iter().find(|e| e.value.is_none()) {
            return Err(refused(format!("The secret {} has no value", e.name)));
        }
        self.require_room(image.size().saturating_mul(3).min(settings.disk_gib * GIB))?;
        number_cards(&mut settings, &[])?;
        let id = {
            let _one = self.naming.lock().unwrap();
            self.check_others(0, &settings)?;
            self.number()?
        };
        let dir = self.new_dir(id)?;
        let work = || -> Result<Record> {
            let file = dir.join("disk.img");
            disk::create(&self.c, &file, settings.disk_gib)?;
            disk::open(&self.c, &file, &self.c.name(id))?;
            let root = self.mount_disk(id, &self.c.name(id), "rootfs")?;
            let done = self.images.unpack(&image, &root, self.c.owner(id), settings.disk_gib * GIB)?;
            let mut run = image.run.clone();
            run.stop = done.stop.or(run.stop);
            let origin = Origin { name: image.name.clone(), digest: image.digest.clone(), kind: image.kind, run, platform: image.platform.clone() };
            Ok(Record { id, identity: new_identity()?, settings: settings.clone(), image: origin, created: now(), ended: None })
        };
        let made = work();
        let cleaned = self.clean(id);
        let done = made.and_then(|r| {
            cleaned?;
            File::open(dir.join("disk.img"))?.sync_all()?;
            let _one = self.naming.lock().unwrap();
            self.check_others(id, &r.settings)?;
            self.adopt(r, &dir)
        });
        if done.is_err() {
            // Ours, made a few lines above.
            let _ = delete_tree(&dir);
        }
        done
    }

    pub fn update(&self, id: u32, mut settings: Settings) -> Result<()> {
        settings.check()?;
        let x = self.cell(id)?;
        let _hold = x.hold("being changed")?;
        let mut r = x.record();
        settings.keep_secrets(&r.settings);
        // Whoever does not know of it does not change it.
        settings.protocols = settings.protocols.or(r.settings.protocols);
        check_platform(r.image.platform.as_deref(), &settings)?;
        if settings.disk_gib < r.settings.disk_gib {
            return Err(refused("A disk can only grow"));
        }
        number_cards(&mut settings, &r.settings.networks)?;
        let _one = self.naming.lock().unwrap();
        self.check_others(id, &settings)?;
        if let Some(mut run) = x.running() {
            // What the kernel can change now. The rest waits for the next start.
            let (w, s) = (&run.with, &settings);
            if (w.cpu, w.memory_mib, w.tasks) != (s.cpu, s.memory_mib, s.tasks) {
                let memory = (s.memory_mib << 20).to_string();
                self.runtime(&["update", "--cpu-period", "100000", "--cpu-quota", &(u64::from(s.cpu) * 1000).to_string(), "--memory", &memory, "--memory-swap", &memory, "--memory-reservation", &((s.memory_mib << 20) / 10 * 9).to_string(), "--pids-limit", &s.tasks.to_string(), &self.c.name(id)])
                    .map_err(|e| busy(format!("The new limits could not be set: {}", e.message)))?;
                (run.with.cpu, run.with.memory_mib, run.with.tasks) = (s.cpu, s.memory_mib, s.tasks);
                put_with(&self.state(id).join("running.json"), "with", &run)?;
                *x.running.lock().unwrap() = Some(run.clone());
            }
            if run.with.connection_limit != settings.connection_limit {
                run.with.connection_limit = settings.connection_limit;
                put_with(&self.state(id).join("running.json"), "with", &run)?;
                *x.running.lock().unwrap() = Some(run);
                self.count();
            }
        }
        r.settings = settings;
        self.save(&x, r)
    }

    fn save(&self, x: &Cell, r: Record) -> Result<()> {
        put_with(&self.c.dir(x.id).join("box.json"), "settings", &r)?;
        *x.record.lock().unwrap() = r;
        Ok(())
    }

    /// Its volumes stay.
    pub fn delete(&self, id: u32) -> Result<()> {
        let x = self.cell(id)?;
        let _hold = x.hold("being deleted")?;
        x.require_stopped()?;
        self.clean(id)?;
        let gone = self.c.data.join("boxes").join(format!(".gone-{id}"));
        std::fs::rename(self.c.dir(id), &gone)?;
        self.map.write().unwrap().remove(&id);
        delete_tree(&gone)
    }

    // ---- Disks and volumes ----

    /// Leaves an open device where the container will find it, and returns where.
    fn mount_disk(&self, id: u32, name: &str, inside: &str) -> Result<PathBuf> {
        let door = self.c.cell(id);
        make_dir(&door, 0o500)?;
        let owner = self.c.owner(id);
        chown(&door, Some(owner), Some(owner))?;
        let at = door.join(inside);
        disk::mount(&self.c, name, &self.c.run.join("raw").join(name), &at, owner)?;
        Ok(at)
    }

    /// So that one that writes fast waits for the drive instead of being ended for lack of memory. It is a part of its memory, so
    /// it follows by itself when that changes.
    fn hold_writes(&self, id: u32, s: &Settings) {
        disk::hold_back(&self.c.name(id));
        for m in &s.mounts {
            disk::hold_back(&self.c.volume(&m.volume));
        }
    }

    fn volume_dir(&self, name: &str) -> PathBuf {
        self.c.data.join("volumes").join(name)
    }

    fn owner_of(&self, volume: &str) -> Option<u32> {
        self.all().iter().find(|x| x.record().settings.mounts.iter().any(|m| m.volume == volume)).map(|x| x.id)
    }

    pub fn volumes(&self) -> Result<Vec<Volume>> {
        let mut all: Vec<Volume> = std::fs::read_dir(self.c.data.join("volumes"))?
            .flatten()
            .filter_map(|d| read::<Store>(&d.path().join("volume.json")).map(|s| (d.path(), s)))
            .map(|(d, s)| Volume { used: taken(&d.join("disk.img")), of: self.owner_of(&s.name), name: s.name, size_gib: s.size_gib, created: s.created })
            .collect();
        all.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(all)
    }

    pub fn volume_create(&self, name: &str, size_gib: u64) -> Result<()> {
        check_volume(name, size_gib)?;
        let _one = self.volumes.lock().unwrap();
        if self.volume_dir(name).exists() {
            return Err(busy(format!("There is already a volume called {name}")));
        }
        self.require_room(0)?;
        let new = self.c.data.join("volumes").join(format!(".new-{name}"));
        delete_tree(&new)?;
        make_dir(&new, 0o700)?;
        disk::create(&self.c, &new.join("disk.img"), size_gib)?;
        put(&new.join("volume.json"), &Store { name: name.into(), size_gib, created: now(), fresh: true })?;
        std::fs::rename(new, self.volume_dir(name))?;
        Ok(())
    }

    /// Its container goes on with it, or it is opened for a moment if nobody has it.
    pub fn volume_grow(&self, name: &str, size_gib: u64) -> Result<()> {
        check_volume(name, size_gib)?;
        let _one = self.volumes.lock().unwrap();
        let naming = self.naming.lock().unwrap();
        if !self.volume_dir(name).exists() {
            return Err(missing(format!("There is no volume {name}")));
        }
        // The one that has it in its settings and the one that runs with it may not be the same.
        let has = |s: &Settings| s.mounts.iter().any(|m| m.volume == name);
        let of: Vec<_> = self.all().into_iter().filter(|x| has(&x.record().settings) || x.running().is_some_and(|r| has(&r.with))).collect();
        let _held = of.iter().map(|x| x.hold("having a volume grown")).collect::<Result<Vec<_>>>()?;
        // Nobody can take one that has no container while it is open.
        let _naming = of.is_empty().then_some(naming);
        let dev = self.c.volume(name);
        if self.taps.lock().unwrap().values().any(|t| t.disks.iter().any(|(n, _)| *n == dev)) {
            return Err(busy("The volume is being backed up: wait until it ends"));
        }
        let now = self.level(name)?;
        if size_gib <= now {
            return Err(refused(format!("A volume can only grow, and {name} already has {now} GiB")));
        }
        self.require_room(0)?;
        self.with_volume(name, now, || {
            let done = disk::grow(&self.c, &self.volume_dir(name).join("disk.img"), &dev, size_gib);
            match (self.level(name), done) {
                (Ok(n), _) if n == size_gib => Ok(()),
                (Ok(n), done) => Err(failed(format!("The volume {name} could not grow, and has {n} GiB as before. {}", done.err().map_or(String::new(), |e| e.message)))),
                (Err(e), done) => Err(done.err().unwrap_or(e)),
            }
        })
    }

    /// One of those that were left for later. False if it is not its moment yet.
    fn put_right(&self, name: &str) -> Result<bool> {
        let image = self.volume_dir(name).join("disk.img");
        let Ok(_one) = self.volumes.try_lock() else { return Ok(false) };
        if !image.exists() {
            return Ok(true);
        }
        if !disk::is_free(&image, Duration::ZERO) {
            return Ok(false);
        }
        let naming = self.naming.lock().unwrap();
        let has = |s: &Settings| s.mounts.iter().any(|m| m.volume == name);
        let of: Vec<_> = self.all().into_iter().filter(|x| has(&x.record().settings) || x.running().is_some_and(|r| has(&r.with))).collect();
        let Ok(_held) = of.iter().map(|x| x.hold("having a volume put right")).collect::<Result<Vec<_>>>() else { return Ok(false) };
        let _naming = of.is_empty().then_some(naming);
        let dev = self.c.volume(name);
        if self.taps.lock().unwrap().values().any(|t| t.disks.iter().any(|(n, _)| *n == dev)) {
            return Ok(false);
        }
        disk::let_go(&self.c, &image, &dev)?;
        if !of.iter().any(|x| x.running().is_some_and(|r| has(&r.with))) {
            let raw = self.c.run.join("raw").join(&dev);
            disk::unmount(&self.c, &raw)?;
            let _ = std::fs::remove_dir(&raw);
            disk::close_within(&self.c, &dev, PATIENCE)?;
        }
        self.level(name).map(|_| true)
    }

    /// What a cut left halfway while a volume grew, put right. Says its size.
    fn level(&self, name: &str) -> Result<u64> {
        let (file, image) = (self.volume_dir(name).join("volume.json"), self.volume_dir(name).join("disk.img"));
        let mut s: Store = read(&file).ok_or_else(|| missing(format!("There is no volume {name}")))?;
        if std::fs::metadata(&image)?.len() > s.size_gib * GIB {
            let now = self.with_volume(name, s.size_gib, || disk::level(&self.c, &image, &self.c.volume(name), s.size_gib))?;
            if now != s.size_gib {
                s.size_gib = now;
                put(&file, &s)?;
            }
        }
        Ok(s.size_gib)
    }

    /// While it is mounted, as it is by its container or only for this: a file system that grows
    /// without being mounted has no journal of it.
    fn with_volume<T>(&self, name: &str, size_gib: u64, work: impl FnOnce() -> Result<T>) -> Result<T> {
        let (c, dev, image) = (&self.c, self.c.volume(name), self.volume_dir(name).join("disk.img"));
        let raw = c.run.join("raw").join(&dev);
        if disk::mounts().contains(&raw) {
            return work();
        }
        disk::close(c, &dev)?;
        disk::prepare(c, &image, size_gib)?;
        disk::open(c, &image, &dev)?;
        let done = disk::mount_raw(c, &dev, &raw).and_then(|()| work());
        if let Err(e) = disk::unmount(c, &raw).and_then(|()| disk::close(c, &dev)) {
            eprintln!("The volume {name} could not be closed: {e}");
        }
        let _ = std::fs::remove_dir(&raw);
        done
    }

    pub fn volume_delete(&self, name: &str) -> Result<()> {
        check_volume(name, 1)?;
        let _one = (self.volumes.lock().unwrap(), self.naming.lock().unwrap());
        if !self.volume_dir(name).exists() {
            return Err(missing(format!("There is no volume {name}")));
        }
        if let Some(id) = self.owner_of(name) {
            return Err(busy(format!("The volume {name} is of the container {}: take it away from it first", self.cell(id)?.record().settings.name)));
        }
        disk::close(&self.c, &self.c.volume(name))?;
        let gone = self.c.data.join("volumes").join(format!(".gone-{name}"));
        std::fs::rename(self.volume_dir(name), &gone)?;
        delete_tree(&gone)
    }

    /// The first time, it belongs to whoever has that folder in the image, or a program that does not
    /// run as root could not write in it. And it is empty: databases do not begin in a folder that has something.
    fn settle(&self, root: &Path, m: &Mount, at: &Path) -> Result<()> {
        use rustix::fs::{Mode, OFlags, ResolveFlags, fstat, openat2};
        use std::os::unix::fs::MetadataExt;
        let file = self.volume_dir(&m.volume).join("volume.json");
        let Some(mut s) = read::<Store>(&file).filter(|s| s.fresh) else { return Ok(()) };
        let dir = File::open(root)?;
        if let Ok(like) = openat2(&dir, m.path.trim_start_matches('/'), OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC, Mode::empty(), ResolveFlags::IN_ROOT).and_then(fstat) {
            let to = File::open(at)?;
            if to.metadata()?.uid() != like.st_uid || to.metadata()?.gid() != like.st_gid {
                std::os::unix::fs::fchown(&to, Some(like.st_uid), Some(like.st_gid))?;
            }
            to.set_permissions(std::fs::Permissions::from_mode(like.st_mode & 0o7777))?;
        }
        let _ = std::fs::remove_dir(at.join("lost+found"));
        s.fresh = false;
        put(&file, &s)
    }

    /// A copy of a system is another one: two with the same identity are taken for one on a network.
    fn renew(&self, x: &Cell, root: &Path) -> Result<()> {
        use rustix::fs::{Mode, OFlags, ResolveFlags, openat2};
        let mark = self.c.dir(x.id).join("copied");
        if !mark.exists() {
            return Ok(());
        }
        let how = OFlags::WRONLY | OFlags::TRUNC | OFlags::NONBLOCK | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        match openat2(&File::open(root)?, "etc/machine-id", how, Mode::empty(), ResolveFlags::IN_ROOT | ResolveFlags::NO_MAGICLINKS) {
            Ok(_) | Err(rustix::io::Errno::NOENT) => {}
            // Something else is there, which is its own business.
            Err(rustix::io::Errno::LOOP | rustix::io::Errno::NXIO | rustix::io::Errno::ISDIR) => {}
            Err(e) => return Err(std::io::Error::from(e).into()),
        }
        Ok(std::fs::remove_file(mark)?)
    }

    // ---- Running ----

    fn runtime(&self, args: &[&str]) -> Result<()> {
        let log = self.c.run.join("runtime").join(format!(".log-{}", rustix::thread::gettid().as_raw_nonzero()));
        let _ = std::fs::remove_file(&log);
        let text = log.to_string_lossy().into_owned();
        let all: Vec<&str> = ["--log", &text].into_iter().chain(args.iter().copied()).collect();
        let mut child = runtime(&find(&self.c, &self.c.runtime)?, &self.c.run.join("runtime"), &all).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
        let status = wait(&mut child, SHORT)?;
        let said = std::fs::read_to_string(&log).unwrap_or_default();
        let _ = std::fs::remove_file(&log);
        match status {
            Some(s) if s.success() => Ok(()),
            Some(_) => Err(failed(reason(&said))),
            None => Err(failed("the container runtime does not answer")),
        }
    }

    /// Starts the process that stays with it, in a service of its own.
    fn keep(&self, id: u32, adopt: Option<Alive>, console: Option<File>) -> Result<()> {
        let x = self.cell(id)?;
        let state = self.state(id);
        // Of its own, because its name may still be taken by one that is on its way out.
        let unit = format!("{}-keep-{id}-{}", self.c.prefix, std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos());
        let order = Order {
            runtime: find(&self.c, &self.c.runtime)?, root: self.c.run.join("runtime"), name: self.c.name(id), cell: state.clone(), log: self.c.dir(id).join("log"), group: self.group(id),
            terminal: x.record().image.kind == Kind::System, owner: self.c.owner(id), unit: unit.clone(), over: false, adopt, handed: console.is_some(),
        };
        put(&state.join("order.json"), &order)?;
        let mut child = Command::new(find(&self.c, "systemd-run")?)
            .args(["--scope", "--quiet", "--collect", "--property", "Before=oxhive-box.service", "--slice", &spec::slice(&self.c), "--unit", &unit, "--"])
            .arg(&self.c.exe).arg("keep").arg(state.join("order.json")).arg(&unit)
            .env_clear().env("PATH", crate::run::PATH).current_dir("/").stdin(console.map_or_else(Stdio::null, Stdio::from)).stdout(Stdio::null()).stderr(Stdio::null())
            .spawn()?;
        std::thread::spawn(move || child.wait());
        Ok(())
    }

    fn is_kept(&self, id: u32) -> bool {
        read::<Alive>(&self.state(id).join("keeper.json")).is_some_and(|k| k.is())
    }

    fn hold_console(&self, x: &Cell) {
        if x.record().image.kind != Kind::System {
            return;
        }
        let keeper = read::<Alive>(&self.state(x.id).join("keeper.json")).filter(|k| k.is());
        *x.console.lock().unwrap() = keeper.and_then(|k| console_of(k.pid).filter(|_| k.is()));
    }

    /// The process that stays with one that runs ended alone. Another one goes on reading where the container writes, and the container
    /// notices nothing. What cannot be put right stays written in it until it starts again.
    fn replace_keeper(&self, x: &Cell) {
        let Some(mut run) = x.running() else { return };
        let state = self.state(x.id);
        let console = x.console.lock().unwrap().as_ref().and_then(|c| c.try_clone().ok());
        let lost = x.record().image.kind == Kind::System && console.is_none();
        let another = || -> Result<()> {
            self.end_keeper(&state)?;
            for f in ["keeper.json", "keeper.fault"] {
                let _ = std::fs::remove_file(state.join(f));
            }
            self.keep(x.id, Some(run.alive.clone()), console)?;
            let since = Instant::now();
            while !self.is_kept(x.id) {
                if let Some(why) = read::<String>(&state.join("keeper.fault")) {
                    return Err(failed(why));
                }
                if since.elapsed() > Duration::from_secs(3) {
                    return Err(failed("it did not begin"));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Ok(())
        };
        let missing = another().err().map(|e| e.message);
        match &missing {
            None => eprintln!("The process that stays with container {} ended alone, and another one took its place{}", x.id, if lost { ". Its console is lost until it starts again" } else { "" }),
            Some(why) => eprintln!("The process that stays with container {} ended alone, and there is no other yet: {why}", x.id),
        }
        run.replaced = Some(Replaced { at: now(), console_lost: lost, missing });
        if let Err(e) = put_with(&state.join("running.json"), "with", &run) {
            eprintln!("What happened to container {} could not be written down: {e}", x.id);
        }
        *x.running.lock().unwrap() = Some(run);
    }

    /// Ends the process that stays with it. It lives in a service of its own, so after a death of ours
    /// it may be halfway through making the container that is about to be cleaned.
    fn end_keeper(&self, state: &Path) -> Result<()> {
        let file = state.join("order.json");
        let Some(mut order) = read::<Order>(&file) else { return Ok(()) };
        // First this: the one that has not arrived yet will find it.
        order.over = true;
        put(&file, &order)?;
        end_group(&Path::new("/sys/fs/cgroup").join(spec::slice(&self.c)).join(format!("{}.scope", order.unit)))
    }

    fn write_files(&self, id: u32, s: &Settings, wires: &[Wire]) -> Result<PathBuf> {
        let dir = self.c.cell(id).join("files");
        make_dir(&dir, 0o755)?;
        let own = s.networks.iter().find_map(|n| match n {
            BoxNetwork::Nat { .. } => Some(self.c.addresses(id).1),
            BoxNetwork::Named { network, .. } => wires.iter().find(|w| w.network == *network).map(|w| w.address),
        });
        let servers: String = net::resolvers(wires, s.has_nat()).iter().map(|a| format!("nameserver {a}\n")).collect();
        // Beside its own, they are also found without the ending.
        let zones: Vec<&str> = wires.iter().filter_map(|w| w.zone.as_deref()).collect();
        let servers = if zones.is_empty() { servers } else { format!("search {}\n{servers}", zones.join(" ")) };
        let hosts = format!("127.0.0.1 localhost\n{}", own.map_or(String::new(), |a| format!("{a} {}\n", s.name)));
        for (name, text) in [("resolv.conf", servers), ("hosts", hosts), ("hostname", format!("{}\n", s.name))] {
            let p = dir.join(name);
            let _ = std::fs::remove_file(&p);
            std::fs::write(&p, text)?;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644))?;
            chown(&p, Some(self.c.owner(id)), Some(self.c.owner(id)))?;
        }
        Ok(dir)
    }

    /// Without `wires` it is not on its networks: it has only the card of NAT, if it has one.
    pub fn start(&self, id: u32, wires: Option<&[Wire]>) -> Result<()> {
        let x = self.cell(id)?;
        let _hold = x.hold("starting")?;
        if x.running().is_some() {
            return Err(busy("The container is already running"));
        }
        let mut r = x.record();
        self.require_health()?;
        check_platform(r.image.platform.as_deref(), &r.settings)?;
        if let Some(m) = r.settings.missing().first() {
            return Err(refused(format!("The secret {m} has no value: a backup does not keep it. Write it again in the settings")));
        }
        self.require_room(0)?;
        net::check_wires(wires.unwrap_or_default())?;
        net::check_free(&r.settings.ports().cloned().collect::<Vec<_>>())?;
        self.clean(id)?;
        let started = self.launch(&x, &r, wires);
        if let Err(e) = started {
            *x.running.lock().unwrap() = None;
            let _ = self.clean(id);
            let _ = self.publish();
            r.ended = Some(Ended { at: now(), problem: Some(e.message.clone()), ..Ended::default() });
            self.save(&x, r)?;
            return Err(Fault { message: format!("The container could not start: {}", e.message), ..e });
        }
        r.ended = None;
        self.save(&x, r)
    }

    fn launch(&self, x: &Cell, r: &Record, given: Option<&[Wire]>) -> Result<()> {
        let wires = given.unwrap_or_default();
        let (id, s, c) = (x.id, &r.settings, &self.c);
        let state = self.state(id);
        make_dir(&state, 0o700)?;
        let open = |file: &Path, name: &str, gib: u64| -> Result<()> {
            // A backup may still be reading it from before.
            if !disk::device(name).exists() {
                disk::prepare(c, file, gib)?;
            }
            disk::open(c, file, name)
        };
        open(&c.dir(id).join("disk.img"), &c.name(id), s.disk_gib)?;
        let root = self.mount_disk(id, &c.name(id), "rootfs")?;
        self.renew(x, &root)?;
        let mut volumes = vec![];
        for (n, m) in s.mounts.iter().enumerate() {
            let v: Store = read(&self.volume_dir(&m.volume).join("volume.json")).ok_or_else(|| missing(format!("There is no volume {}", m.volume)))?;
            open(&self.volume_dir(&m.volume).join("disk.img"), &c.volume(&m.volume), v.size_gib)?;
            let at = self.mount_disk(id, &c.volume(&m.volume), &format!("v{n}"))?;
            // It opens with one size or with the other: this is no reason not to start.
            if let Err(e) = self.level(&m.volume) {
                eprintln!("Could not put volume {} right: {e}", m.volume);
            }
            self.settle(&root, m, &at)?;
            volumes.push(at);
        }
        self.hold_writes(id, s);
        let files = self.write_files(id, s, wires)?;
        let translate = match platform::wanted(r.image.platform.as_deref())? {
            Some(p) if platform::here().iter().any(|h| h.name == p.name && h.translated()) => Some(crate::translate::hook(&p, &c.exe, &root).ok_or_else(|| refused("Nothing on this node translates its programs"))?),
            _ => None,
        };
        let config = spec::build(c, &Given { id, settings: s, image: &r.image, root: &root, files: &files, volumes: &volumes, translate })?;
        // It has the secrets: only root can read it, and it goes away with the container.
        put(&state.join("config.json"), &config)?;
        self.keep(id, None, None)?;
        let since = Instant::now();
        let alive: Alive = loop {
            if let Some(a) = read(&state.join("made.json")) {
                break a;
            }
            if let Some(e) = read::<Ended>(&state.join("ended.json")) {
                return Err(refused(e.problem.unwrap_or_else(|| "it ended at once".into())));
            }
            if since.elapsed() > Duration::from_secs(60) {
                return Err(failed("the container runtime does not answer"));
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        net::attach(c, id, alive.pid, &s.networks, given)?;
        let run = Running { alive, started: now(), with: s.clone(), held: wires.iter().map(|w| Held { network: w.network.clone(), address: w.address, address6: w.address6, name: w.name.clone() }).collect(), paused: false, replaced: None };
        self.hold_console(x);
        *x.running.lock().unwrap() = Some(run.clone());
        self.publish()?;
        put_with(&state.join("running.json"), "with", &run)?;
        self.runtime(&["start", &c.name(id)])
    }

    /// Loads the filter for those that run now.
    fn publish(&self) -> Result<()> {
        let _one = self.filter.lock().unwrap();
        let all: Published = self.all().iter().filter_map(|x| Some((x.id, x.running()?.with))).filter(|(_, s)| s.has_nat()).map(|(id, s)| (id, s.ports().cloned().collect())).collect();
        if all.is_empty() && !self.c.run.join("was-closed").exists() {
            return Ok(());
        }
        net::apply(&self.c, &all)?;
        self.count();
        Ok(())
    }

    /// Limits the connections of those behind NAT that run now, and returns how it goes. They work the same if it cannot be done.
    fn count(&self) -> BTreeMap<String, Connections> {
        let cards = self.all().iter().filter_map(|x| Some((self.c.name(x.id), x.running()?.with))).filter(|(_, s)| s.has_nat()).map(|(n, s)| (n, s.connection_limit)).collect();
        self.crowds.lock().unwrap().settle(&self.c, cards)
    }

    /// Puts the filter back whenever another program deletes it.
    pub fn guard_filter(&self) {
        net::guard(&self.c, || self.publish());
    }

    /// It is never refused because something else is being done with it: whoever has one that starts
    /// again and again wants to stop it more than anything.
    pub fn stop(&self, id: u32, seconds: u32) -> Result<()> {
        let x = self.cell(id)?;
        let waits = x.busy.lock().unwrap().is_some();
        if seconds == 0 {
            x.hurry.store(true, Ordering::SeqCst);
        }
        let hold = x.hold_soon("stopping", Duration::from_secs(60));
        x.hurry.store(false, Ordering::SeqCst);
        let _hold = hold?;
        let Some(run) = x.running() else {
            // It ended a moment ago. If it was going to start again, it does not any more.
            let mut r = x.record();
            let again = r.settings.restart;
            return match r.ended.as_mut().filter(|e| !e.asked && (again || waits)) {
                Some(e) => {
                    e.asked = true;
                    self.save(&x, r)
                }
                None if waits => Ok(()),
                None => Err(busy("The container is not running")),
            };
        };
        self.freeze(id, false);
        std::fs::write(self.state(id).join("asked"), "")?;
        let name = self.c.name(id);
        if seconds > 0 {
            let r = x.record();
            let signal = r.image.run.stop.unwrap_or(libc::SIGTERM);
            // To say what it stops, systemd opens its console each time, and tries for a second when it is lost: it would take a minute,
            // and it is ended before by force. This tells it to say nothing.
            if r.image.kind == Kind::System && signal == libc::SIGRTMIN() + 3 && run.replaced.as_ref().is_some_and(|r| r.console_lost) {
                let _ = self.runtime(&["kill", &name, &(libc::SIGRTMIN() + 21).to_string()]);
            }
            let _ = self.runtime(&["kill", &name, &signal.to_string()]);
            let until = Instant::now() + Duration::from_secs(seconds.min(3600).into());
            while run.alive.is() && !x.hurry.load(Ordering::SeqCst) && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        if run.alive.is() {
            // The kernel ends all of them at once, also those that are being made.
            if std::fs::write(self.group(id).join("cgroup.kill"), "1").is_err() {
                self.runtime(&["kill", &name, "KILL"])?;
            }
            if !self.gone(&run.alive, Duration::from_secs(20)) {
                return Err(failed("The container does not end: something of the node that it uses does not answer"));
            }
        }
        self.finish(&x)
    }

    fn gone(&self, a: &Alive, limit: Duration) -> bool {
        let since = Instant::now();
        while a.is() {
            if since.elapsed() > limit {
                return false;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        true
    }

    /// Of one that is not alive any more, whoever ended it.
    fn finish(&self, x: &Cell) -> Result<()> {
        let state = self.state(x.id);
        let since = Instant::now();
        let ended = loop {
            if let Some(e) = read::<Ended>(&state.join("ended.json")) {
                break e;
            }
            if since.elapsed() > Duration::from_secs(3) || !read::<Alive>(&state.join("keeper.json")).is_some_and(|k| k.is()) {
                break read(&state.join("ended.json")).unwrap_or(Ended { at: now(), ..Ended::default() });
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let mut r = x.record();
        r.ended = Some(Ended { asked: state.join("asked").exists(), ..ended });
        self.save(x, r)?;
        self.clean(x.id)?;
        *x.running.lock().unwrap() = None;
        self.publish()
    }

    /// Takes away everything of a container that does not run. It can be repeated, and called from any point.
    fn clean(&self, id: u32) -> Result<()> {
        self.terms.close_all(id);
        if let Ok(x) = self.cell(id) {
            *x.console.lock().unwrap() = None;
        }
        let (c, state, door) = (&self.c, self.state(id), self.c.cell(id));
        if state.exists() {
            self.end_keeper(&state)?;
            end_group(&self.group(id))?;
            let _ = self.runtime(&["delete", "--force", &c.name(id)]);
        }
        let raw = c.run.join("raw");
        // Its volumes are the ones that are mounted for it, whatever its settings say now.
        let volumes: Vec<String> = read_with::<Running>(&state.join("running.json"), "with").map(|r| r.with).or_else(|| self.cell(id).ok().map(|x| x.record().settings)).into_iter().flat_map(|s| s.mounts).map(|m| c.volume(&m.volume)).collect();
        for m in disk::mounts().iter().filter(|m| m.starts_with(&door)) {
            disk::unmount(c, m)?;
        }
        let tapped: Vec<String> = self.taps.lock().unwrap().values().flat_map(|t| t.disks.iter().map(|(n, _)| n.clone())).collect();
        for name in std::iter::once(c.name(id)).chain(volumes) {
            let at = raw.join(&name);
            if !tapped.contains(&name) {
                // A death of ours may have left it waiting, and then nothing below would end.
                disk::unshadow(c, &name)?;
            }
            if disk::mounts().contains(&at) {
                disk::trim(c, &at);
                disk::unmount(c, &at)?;
            }
            let _ = std::fs::remove_dir(&at);
            if !tapped.contains(&name) {
                disk::close(c, &name)?;
            }
        }
        delete_door(&door)?;
        delete_tree(&state)
    }

    pub fn logs(&self, id: u32, after: Option<u64>) -> Result<Piece> {
        self.cell(id)?;
        let (data, next, cut) = read_log(&self.c.dir(id).join("log"), after, 256 << 10)?;
        Ok(Piece { data: base64::prelude::BASE64_STANDARD.encode(data), next, cut, ended: false })
    }

    pub fn terminal(&self, id: u32, rows: u16, cols: u16) -> Result<String> {
        let x = self.cell(id)?;
        if x.running().is_none_or(|r| r.paused) {
            return Err(busy("The container is not running"));
        }
        self.terms.room(id)?;
        let socket = self.c.run.join("runtime").join(format!(".tty-{}", rustix::thread::gettid().as_raw_nonzero()));
        let _ = std::fs::remove_file(&socket);
        let l = UnixListener::bind(&socket)?;
        let asked = self.runtime(&["exec", "--detach", "--tty", "--console-socket", &socket.to_string_lossy(), "--cwd", "/", "--env", "TERM=xterm-256color", &self.c.name(id), "/bin/sh", "-c", "cd; if command -v bash >/dev/null; then exec bash -l; fi; exec sh -l"]);
        let tty = asked.and_then(|()| Ok(take_terminal(&l, Duration::from_secs(10))?));
        let _ = std::fs::remove_file(&socket);
        let tty = tty.map_err(|e| failed(if e.message.contains("/bin/sh") { "The image of this container has no shell, so there is nothing to open a terminal with".into() } else { format!("The terminal could not open: {}", e.message) }))?;
        self.terms.add(id, tty, rows, cols)
    }

    // ---- Watching ----

    fn freeze(&self, id: u32, yes: bool) {
        let _ = std::fs::write(self.group(id).join("cgroup.freeze"), if yes { "1" } else { "0" });
    }

    /// Notices those that ended, and stops them all for a while when the drive is about to fill up: a file
    /// system that cannot write what it already accepted loses it.
    pub fn watch(&self) {
        let (mut tight, mut held) = (false, None::<Instant>);
        // When each one was last given another process, not to do it all the time if that fails.
        let mut tried = HashMap::<u32, Instant>::new();
        let mut again = Instant::now();
        loop {
            std::thread::sleep(Duration::from_millis(500));
            self.terms.forget_lonely();
            if again <= Instant::now() {
                let late = std::mem::take(&mut *self.late.lock().unwrap());
                for name in late {
                    match self.put_right(&name) {
                        Ok(true) => println!("The volume {name} is right again"),
                        other => {
                            if let Err(e) = other {
                                eprintln!("Could not put volume {name} right: {e}");
                                again = Instant::now() + Duration::from_secs(30);
                            }
                            self.late.lock().unwrap().push(name);
                        }
                    }
                }
            }
            // Every ten seconds, because what the node lets wait can be changed, and at once those that another run of ours left.
            if held.is_none_or(|t| t.elapsed() > Duration::from_secs(10)) {
                held = Some(Instant::now());
                for x in self.all() {
                    if let Some(run) = x.running() {
                        self.hold_writes(x.id, &run.with);
                    }
                }
            }
            if let Ok((free, _)) = disk::room(&self.c.data) {
                tight = free < if tight { self.c.reserve / 4 * 5 } else { self.c.reserve };
            }
            for x in self.all() {
                // Looked at before the container: when that one ends, the process that stays with it ends just after.
                let alone = !self.is_kept(x.id) && tried.get(&x.id).is_none_or(|t| t.elapsed() > Duration::from_secs(20));
                // Only with a reason is it held, or whoever asks for something would find it busy.
                if x.running().is_none_or(|r| r.alive.is() && r.paused == tight && !alone) {
                    continue;
                }
                let Ok(_hold) = x.hold("ending") else { continue };
                let Some(run) = x.running() else { continue };
                if !run.alive.is() {
                    if let Err(e) = self.finish(&x) {
                        eprintln!("Container {} ended, and it could not be put away: {e}", x.id);
                    }
                    continue;
                }
                if alone && !self.is_kept(x.id) {
                    self.replace_keeper(&x);
                    tried.insert(x.id, Instant::now());
                }
                if let Some(run) = x.running().filter(|r| r.paused != tight) {
                    self.freeze(x.id, tight);
                    eprintln!("Container {} {}", x.id, if tight { "waits: the drive of the node is almost full" } else { "goes on" });
                    let run = Running { paused: tight, ..run };
                    let _ = put_with(&self.state(x.id).join("running.json"), "with", &run);
                    *x.running.lock().unwrap() = Some(run);
                }
            }
        }
    }

    pub fn usage(&self) -> Uses {
        let counted = self.count();
        self.all().iter().filter_map(|x| {
            let run = x.running()?;
            let group = self.group(x.id);
            let text = |f: &str| std::fs::read_to_string(group.join(f)).unwrap_or_default();
            let one = |f: &str| text(f).trim().parse::<u64>().unwrap_or(0);
            let field = |t: &str, k: &str| t.lines().find_map(|l| l.strip_prefix(k)?.trim().parse::<u64>().ok()).unwrap_or(0);
            let (mut u, io) = (Usage { pid: run.alive.pid, ..Usage::default() }, text("io.stat"));
            u.cpu = field(&text("cpu.stat"), "usage_usec ");
            // What can be let go at any moment is not in use.
            u.memory = one("memory.current").saturating_sub(field(&text("memory.stat"), "inactive_file "));
            u.tasks = one("pids.current");
            u.connections = counted.get(&self.c.name(x.id)).copied();
            u.short = Some(field(&text("memory.events"), "oom_kill "));
            // Each write goes through several devices of ours, one over another: only what it asked for counts.
            let mine: Vec<String> = std::iter::once(self.c.name(x.id)).chain(run.with.mounts.iter().map(|m| self.c.volume(&m.volume))).filter_map(|n| {
                use std::os::unix::fs::MetadataExt;
                let d = std::fs::metadata(disk::device(&n)).ok()?.rdev();
                Some(format!("{}:{}", rustix::fs::major(d), rustix::fs::minor(d)))
            }).collect();
            for l in io.lines().filter(|l| l.split(' ').next().is_some_and(|d| mine.iter().any(|m| m == d))) {
                let n = |k: &str| l.split(' ').find_map(|f| f.strip_prefix(k)?.parse::<u64>().ok()).unwrap_or(0);
                u.read += n("rbytes=");
                u.written += n("wbytes=");
                u.reads += n("rios=");
                u.writes += n("wios=");
            }
            (u.received, u.sent) = net::traffic(run.alive.pid);
            let room = |name: String| disk::room(&self.c.run.join("raw").join(name)).ok().map(|(free, total)| (total - free, total));
            u.disk = room(self.c.name(x.id)).unwrap_or_default();
            u.volumes = Some(run.with.mounts.iter().filter_map(|m| Some((m.volume.clone(), room(self.c.volume(&m.volume))?))).collect());
            Some((x.id, u))
        }).collect()
    }

    // ---- Contents of an instant ----

    /// All its disks at the same instant, if it runs.
    fn shadow_all(&self, x: &Cell, disks: &[(String, PathBuf)]) -> Result<Vec<PathBuf>> {
        let each = disk::room(&self.c.data)?.0.saturating_sub(self.c.reserve) / 2 / disks.len() as u64;
        let ready = disks.iter().map(|(name, file)| {
            disk::Ready::new(&self.c, name, &self.c.data.join(format!(".aside-{name}")), std::fs::metadata(file)?.len().min(each).max(1 << 20))
        }).collect::<Result<Vec<_>>>();
        let done = ready.and_then(|all| {
            // What it has written and is not in the disk yet goes there now, while nobody waits.
            for (n, _) in disks {
                let _ = File::open(self.c.run.join("raw").join(n)).map(rustix::fs::syncfs);
            }
            disk::shadow(&self.c, &all)
        });
        match done {
            Ok((out, waited)) => {
                println!("Container {} could not write for {} ms, to set its disks aside", x.id, waited.as_millis());
                Ok(out)
            }
            Err(e) => {
                for (name, _) in disks {
                    let _ = disk::unshadow(&self.c, name);
                }
                Err(e)
            }
        }
    }

    fn own_disk(&self, id: u32) -> (String, PathBuf) {
        (self.c.name(id), self.c.dir(id).join("disk.img"))
    }

    /// Copies its disk as it is now to a new file.
    fn copy_disk(&self, x: &Cell, to: &Path) -> Result<()> {
        if self.taps.lock().unwrap().contains_key(&x.id) {
            return Err(busy("The container is being backed up: wait until it ends"));
        }
        let own = self.own_disk(x.id);
        self.require_room(taken(&own.1))?;
        let size = std::fs::metadata(&own.1)?.len();
        let _ = std::fs::remove_file(to);
        let new = disk::new_file(to)?;
        let mut step = |_| self.require_room(0);
        if x.running().is_none() {
            return disk::copy(&File::open(&own.1)?, &new, size, &mut step);
        }
        disk::trim(&self.c, &self.c.run.join("raw").join(&own.0));
        let from = self.shadow_all(x, std::slice::from_ref(&own))?.remove(0);
        let done = File::open(from).map_err(Fault::from).and_then(|f| disk::copy(&f, &new, size, &mut step));
        let whole = disk::is_whole(&self.c, &own.0);
        disk::unshadow(&self.c, &own.0)?;
        done?;
        if whole { Ok(()) } else { Err(busy("The container wrote more than there was room to set aside. Nothing was lost in it, but the copy is not valid. Try again when it writes less")) }
    }

    fn snapshots(&self, id: u32) -> Vec<Snap> {
        let dir = self.c.dir(id).join("snaps");
        let mut all: Vec<Snap> = std::fs::read_dir(&dir).into_iter().flatten().flatten().filter_map(|f| {
            let name = f.file_name().to_str()?.strip_suffix(".img")?.to_string();
            let created = f.metadata().ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
            check_snapshot(&name).ok().map(|()| Snap { created, used: taken(&f.path()), name })
        }).collect();
        all.sort_by_key(|s| s.created);
        all
    }

    pub fn snapshot(&self, id: u32, name: &str) -> Result<()> {
        check_snapshot(name)?;
        let x = self.cell(id)?;
        let _hold = x.hold("being copied")?;
        let dir = self.c.dir(id).join("snaps");
        make_dir(&dir, 0o700)?;
        let at = dir.join(format!("{name}.img"));
        if at.exists() {
            return Err(busy(format!("There is already a snapshot called {name}")));
        }
        let new = dir.join(".new");
        if let Err(e) = self.copy_disk(&x, &new) {
            let _ = std::fs::remove_file(&new);
            return Err(e);
        }
        std::fs::rename(new, at)?;
        Ok(sync_dir(&dir)?)
    }

    pub fn snapshot_delete(&self, id: u32, name: &str) -> Result<()> {
        check_snapshot(name)?;
        let x = self.cell(id)?;
        let _hold = x.hold("being changed")?;
        std::fs::remove_file(self.c.dir(id).join("snaps").join(format!("{name}.img"))).map_err(|_| missing(format!("There is no snapshot {name}")))
    }

    pub fn rollback(&self, id: u32, name: &str) -> Result<()> {
        check_snapshot(name)?;
        let x = self.cell(id)?;
        let _hold = x.hold("going back to a snapshot")?;
        x.require_stopped()?;
        if self.taps.lock().unwrap().contains_key(&id) {
            return Err(busy("The container is being backed up: wait until it ends"));
        }
        let dir = self.c.dir(id);
        let from = File::open(dir.join("snaps").join(format!("{name}.img"))).map_err(|_| missing(format!("There is no snapshot {name}")))?;
        self.require_room(taken(&dir.join("snaps").join(format!("{name}.img"))))?;
        let new = dir.join("disk.new");
        let _ = std::fs::remove_file(&new);
        let to = disk::new_file(&new)?;
        let done = disk::copy(&from, &to, from.metadata()?.len(), &mut |_| self.require_room(0)).and_then(|()| disk::close(&self.c, &self.c.name(id)));
        if let Err(e) = done {
            let _ = std::fs::remove_file(&new);
            return Err(e);
        }
        // Either the one there was, or the whole one of the snapshot.
        std::fs::rename(new, dir.join("disk.img"))?;
        Ok(sync_dir(&dir)?)
    }

    /// Another one with the same contents, without what can only be of one: volumes, ports and addresses.
    pub fn copy(&self, id: u32, name: &str) -> Result<u32> {
        let x = self.cell(id)?;
        let _hold = x.hold("being copied")?;
        let mut r = x.record();
        let s = &mut r.settings;
        (s.name, s.autostart, s.mounts) = (name.into(), None, vec![]);
        for n in &mut s.networks {
            match n {
                BoxNetwork::Nat { ports } => ports.clear(),
                BoxNetwork::Named { address, .. } => *address = None,
            }
        }
        s.check()?;
        number_cards(s, &[])?;
        let new = {
            let _one = self.naming.lock().unwrap();
            self.check_others(0, &r.settings)?;
            self.number()?
        };
        let dir = self.new_dir(new)?;
        let done = self.copy_disk(&x, &dir.join("disk.img")).and_then(|()| {
            std::fs::write(dir.join("copied"), "")?;
            let _one = self.naming.lock().unwrap();
            self.check_others(new, &r.settings)?;
            self.adopt(Record { id: new, identity: new_identity()?, created: now(), ended: None, ..r }, &dir)
        });
        if done.is_err() {
            let _ = delete_tree(&dir);
        }
        done
    }

    // ---- Backups ----

    pub fn backup_begin(&self, id: u32) -> Result<Aside> {
        let x = self.cell(id)?;
        // Of one whose reader died. If it was stopped, it still holds it.
        self.untap(id)?;
        let hold = x.hold("being backed up")?;
        let r = x.record();
        let run = x.running();
        // Those that it has now, not the ones it will have when it starts again.
        let settings = run.as_ref().map_or(&r.settings, |w| &w.with).clone();
        let mut disks = vec![self.own_disk(id)];
        disks.extend(settings.mounts.iter().map(|m| (self.c.volume(&m.volume), self.volume_dir(&m.volume).join("disk.img"))));
        let sizes = disks.iter().map(|(_, f)| Ok(std::fs::metadata(f)?.len())).collect::<Result<Vec<_>>>()?;
        let saved = Saved { settings: Settings { mounts: settings.mounts, ..r.settings }.without_secrets(), image: r.image };
        let tap = match run {
            Some(_) => {
                disks.iter().for_each(|(n, _)| disk::trim(&self.c, &self.c.run.join("raw").join(n)));
                self.shadow_all(&x, &disks)?;
                Tap { hold: None, disks, shadowed: true }
            }
            None => Tap { hold: Some(hold), disks, shadowed: false },
        };
        self.taps.lock().unwrap().insert(id, tap);
        Ok(Aside { saved, sizes })
    }

    pub fn backup_disk(&self, id: u32, index: usize) -> Result<File> {
        let taps = self.taps.lock().unwrap();
        let t = taps.get(&id).ok_or_else(|| missing("No backup of that container is being made"))?;
        let (name, file) = t.disks.get(index).ok_or_else(|| missing("There is no such disk"))?;
        Ok(File::open(if t.shadowed { disk::device(&format!("{name}-then")) } else { file.clone() })?)
    }

    /// Whether what was read is good.
    pub fn backup_end(&self, id: u32) -> Result<bool> {
        self.cell(id)?;
        self.untap(id)?.ok_or_else(|| missing("No backup of that container is being made"))
    }

    fn untap(&self, id: u32) -> Result<Option<bool>> {
        let mut taps = self.taps.lock().unwrap();
        let Some(t) = taps.get(&id) else { return Ok(None) };
        let mut whole = true;
        if t.shadowed {
            for (n, _) in &t.disks {
                whole &= disk::is_whole(&self.c, n);
                disk::unshadow(&self.c, n)?;
                // It was stopped meanwhile.
                if !disk::mounts().contains(&self.c.run.join("raw").join(n)) {
                    disk::close(&self.c, n)?;
                }
            }
        }
        let t = taps.remove(&id);
        drop(taps);
        drop(t.map(|t| t.hold));
        Ok(Some(whole))
    }

    pub fn restore_begin(&self, saved: Saved, sizes: &[u64]) -> Result<u32> {
        let Saved { mut settings, image } = saved;
        settings.check()?;
        let good = |s: &u64| *s >= 1 << 20 && s.is_multiple_of(1 << 20) && *s <= 16384 * GIB;
        if sizes.len() != settings.mounts.len() + 1 || !sizes.iter().all(good) || sizes[0] > settings.disk_gib * GIB {
            return Err(refused("The backup does not have the disks that it says"));
        }
        self.require_health()?;
        check_platform(image.platform.as_deref(), &settings)?;
        self.require_room(0)?;
        let _one = self.naming.lock().unwrap();
        let id = self.number()?;
        // It may still be here, with its name, its volumes and its ports.
        let short = |n: &str| n.chars().take(40).collect::<String>();
        if self.all().iter().any(|x| x.record().settings.name == settings.name) {
            settings.name = format!("{}-restored{id}", short(&settings.name));
            settings.autostart = None;
        }
        for m in &mut settings.mounts {
            if self.volume_dir(&m.volume).exists() {
                m.volume = format!("{}-restored{id}", short(&m.volume));
            }
        }
        let taken: Vec<(u16, Protocol)> = self.all().iter().flat_map(|x| x.record().settings.ports().map(|p| (p.host, p.protocol)).collect::<Vec<_>>()).collect();
        for n in &mut settings.networks {
            if let BoxNetwork::Nat { ports } = n {
                ports.retain(|p| !taken.contains(&(p.host, p.protocol)));
            }
        }
        number_cards(&mut settings, &[])?;
        settings.check()?;
        let dir = self.new_dir(id)?;
        let mut disks = vec![dir.join("disk.img")];
        disks.extend((0..settings.mounts.len()).map(|n| dir.join(format!("volume-{n}.img"))));
        for (d, size) in disks.iter().zip(sizes) {
            disk::new_file(d)?.set_len(*size)?;
        }
        let record = Record { id, identity: new_identity()?, settings, image, created: now(), ended: None };
        self.restoring.lock().unwrap().insert(id, Restoring { record, disks });
        Ok(id)
    }

    pub fn restore_disk(&self, id: u32, index: usize) -> Result<File> {
        let all = self.restoring.lock().unwrap();
        let d = all.get(&id).and_then(|r| r.disks.get(index)).ok_or_else(|| missing("That container is not being restored"))?;
        Ok(OpenOptions::new().read(true).write(true).open(d)?)
    }

    pub fn restore_end(&self, id: u32, good: bool) -> Result<u32> {
        let Restoring { record, disks } = self.restoring.lock().unwrap().remove(&id).ok_or_else(|| missing("That container is not being restored"))?;
        let dir = self.new_dir(id)?;
        let work = || -> Result<u32> {
            if !good {
                return Err(busy("The restore was cancelled"));
            }
            for d in &disks {
                File::open(d)?.sync_all()?;
                // Before the kernel looks at it: what comes from outside may be anything.
                let whole = crate::run::output(&self.c, "e2fsck", &["-fp", &d.to_string_lossy()], "", LONG)?;
                if !matches!(whole.code, Some(0 | 1)) {
                    return Err(refused("What the backup has is not the disk of a container"));
                }
            }
            let _one = (self.volumes.lock().unwrap(), self.naming.lock().unwrap());
            for (m, d) in record.settings.mounts.iter().zip(&disks[1..]) {
                let new = self.c.data.join("volumes").join(format!(".new-{}", m.volume));
                delete_tree(&new)?;
                make_dir(&new, 0o700)?;
                let size_gib = std::fs::metadata(d)?.len().div_ceil(GIB);
                std::fs::rename(d, new.join("disk.img"))?;
                put(&new.join("volume.json"), &Store { name: m.volume.clone(), size_gib, created: now(), fresh: false })?;
                if self.volume_dir(&m.volume).exists() {
                    return Err(busy(format!("There is already a volume called {}", m.volume)));
                }
                std::fs::rename(new, self.volume_dir(&m.volume))?;
            }
            self.check_others(id, &record.settings)?;
            self.adopt(record.clone(), &dir)
        };
        let done = work();
        if done.is_err() {
            let _ = delete_tree(&dir);
        }
        done
    }

    // ---- Images ----

    pub fn images(&self) -> Vec<Image> {
        let used: Vec<(u32, String)> = self.all().iter().map(|x| (x.id, x.record().image.digest)).collect();
        let mut all: Vec<Image> = self.images.list().into_iter().map(show).collect();
        for i in &mut all {
            i.boxes = used.iter().filter(|(_, d)| *d == i.digest).map(|(id, _)| *id).collect();
        }
        all.sort_by_key(|i| std::cmp::Reverse(i.pulled));
        all
    }

    /// For the tests and for whoever takes the module away: nothing of ours is left in the kernel.
    pub fn stop_all(&self, seconds: u32) {
        // At once: with one after another the last ones would have no time left.
        std::thread::scope(|s| {
            for x in self.all().into_iter().filter(|x| x.running().is_some()) {
                s.spawn(move || {
                    if let Err(e) = self.stop(x.id, seconds) {
                        eprintln!("Container {}: {e}", x.id);
                    }
                });
            }
        });
        net::clear(&self.c);
    }

    pub fn log_files(&self, id: u32) -> [PathBuf; 2] {
        let l = self.c.dir(id).join("log");
        [older(&l), l]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_disk_that_is_still_in_its_place_is_not_deleted() {
        let door = std::env::temp_dir().join(format!("oxhive-box-door-{}", new_identity().unwrap()));
        std::fs::create_dir_all(door.join("rootfs")).unwrap();
        std::fs::create_dir_all(door.join("files")).unwrap();
        std::fs::write(door.join("files/hosts"), "x").unwrap();
        // As if there were a disk that nobody recognised as mounted.
        std::fs::write(door.join("rootfs/precious"), "x").unwrap();
        assert!(delete_door(&door).unwrap_err().message.contains("still in its place"));
        assert!(door.join("rootfs/precious").exists());
        std::fs::remove_file(door.join("rootfs/precious")).unwrap();
        delete_door(&door).unwrap();
        assert!(!door.exists());
        delete_door(&door).unwrap();
    }
}
