//! Keeps the network drives connected, for the VM manager and nobody else.

use crate::mount::Job;
use crate::block;
use crate::proto::{Ask, Fault, Found, MAX_QUESTION, Result, Secret, Share, Shares, State, What, Why, check_password, is_name};
use crate::wires::Wires;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{File, Permissions};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};
use std::time::{Duration, Instant, SystemTime};

const MAX_SHARES: usize = 64;
const MAX_TALKS: usize = 32;
/// Three versions, and each one may wait for the server.
const LIMIT: Duration = Duration::from_secs(40);
/// To prepare one: some GiB are written if it is large.
const FORMAT: Duration = Duration::from_secs(900);
/// To connect it and look at whether another node has it.
const BLOCKS: Duration = Duration::from_secs(150);
/// The most that the kernel waits for that.
const MMP: u64 = 720;
const SILENT: &str = "its server does not answer";
const LEAVE: Duration = Duration::from_secs(12);
const REMOVE: Duration = Duration::from_secs(5);
const WAITS: [u64; 6] = [2, 5, 10, 20, 40, 60];

/// What is written down, only for root.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Kept {
    what: What,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    password: Option<Secret>,
    /// The last time that its server went away and came back while it was connected, in seconds since 1970.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    broke: Option<u64>,
}

struct One {
    kept: Mutex<Kept>,
    /// Whoever mounts or unmounts it. A process that does not end stays here, and nobody is sent after it.
    turn: Mutex<Option<Child>>,
    problem: Mutex<Option<String>>,
    /// Somebody wants to disconnect it: what is waiting to mount it ends.
    leaving: AtomicBool,
    /// How many times it was tried, and when the next one is.
    next: Mutex<(usize, Instant)>,
    /// Its connections, to notice when its server goes away and comes back.
    wires: Mutex<Option<Wires>>,
}

impl One {
    fn new(kept: Kept) -> Arc<Self> {
        Arc::new(Self { kept: kept.into(), turn: Default::default(), problem: Default::default(), leaving: Default::default(), next: (0, Instant::now()).into(), wires: Default::default() })
    }

    fn turn(&self, wait: Duration) -> Result<MutexGuard<'_, Option<Child>>> {
        turn_of(&self.turn, wait)
    }
}

/// The turn of what is done one at a time, once the process of the time before ended, also if it had to be left waiting.
fn turn_of(slot: &Mutex<Option<Child>>, wait: Duration) -> Result<MutexGuard<'_, Option<Child>>> {
    let since = Instant::now();
    let busy = || Fault::new(Why::Absent, SILENT);
    let mut turn = loop {
        match slot.try_lock() {
            Ok(g) => break g,
            Err(TryLockError::Poisoned(p)) => break p.into_inner(),
            Err(TryLockError::WouldBlock) if since.elapsed() >= wait => return Err(busy()),
            Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    if let Some(c) = turn.as_mut() {
        if !matches!(c.try_wait(), Ok(Some(_))) {
            return Err(busy());
        }
        *turn = None;
    }
    Ok(turn)
}

pub struct Server {
    uid: u32,
    gid: u32,
    /// For the socket.
    run: PathBuf,
    /// With the folder of each one in `at`. It is not in `/run`: what systemd empties there could be somebody's drive.
    dir: PathBuf,
    file: PathBuf,
    /// Tells this node apart for the servers of NFS.
    node: String,
    /// This same program, also if a newer one took its place, for the process of each time.
    program: PathBuf,
    all: Mutex<BTreeMap<String, Arc<One>>>,
    /// The drives that somebody is changing now, by name and by what they are. The others do not wait for them.
    changing: Mutex<Vec<(String, String)>>,
    /// Those that are being connected for the first time, which are not in the list yet.
    coming: Mutex<BTreeMap<String, Arc<One>>>,
    /// What has no drive in the list, by what it is about. One that does not even die stays here: nobody waits for it, and there is
    /// never a second one for the same.
    loose: Mutex<BTreeMap<String, Arc<Mutex<Option<Child>>>>>,
}

/// What is mounted in a folder: the last one hides the others. It asks nothing of any server.
fn mounted(folder: &Path) -> Option<String> {
    Some(mount_at(&std::fs::read_to_string("/proc/self/mountinfo").ok()?, folder)?.1)
}

/// The number of its device and where it comes from.
fn mount_at(all: &str, folder: &Path) -> Option<(String, String)> {
    let plain = |s: &str| s.replace("\\040", " ").replace("\\011", "\t").replace("\\134", "\\");
    all.lines().rev().find_map(|l| {
        let (left, right) = l.split_once(" - ")?;
        (Path::new(&plain(left.split(' ').nth(4)?)) == folder).then(|| (left.split(' ').nth(2).unwrap_or_default().into(), plain(right.split(' ').nth(1).unwrap_or_default())))
    })
}

pub(crate) fn is_mounted(folder: &Path) -> bool {
    mounted(folder).is_some()
}

/// What is missing from a server that lost its power is not known by anybody, and it answers well to everything that comes after.
const BROKE: &str = "its server went away and came back while it was connected. If it lost its power, what was written just before may be missing, although it was confirmed. Look at what is in it before using it";

const HELD: &str = "the kernel of this node has not let go of it yet. What was waiting for its server may be lost, or arrive late: do not use the drive from another node until that ends, which can take some minutes. If it still cannot be connected here after a while, this node has to be restarted";

/// Whether the kernel still has something of a drive that was left. It has a moment to end.
fn held(traces: &[PathBuf]) -> bool {
    let since = Instant::now();
    while traces.iter().any(|p| p.exists()) {
        if since.elapsed() > Duration::from_secs(1) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

/// How a disconnection ended. Out of its folder the drive is not here any more, whatever its server answers, but what may be missing
/// from it, or may still come to it, is said.
fn gone(left: Result<()>, still: bool, force: bool, held: bool) -> Result<Option<String>> {
    match left {
        Err(e) if still || force && e.why != Why::Absent => Err(e),
        Err(e) if e.why == Why::Unsure => Ok(Some(BROKE.into())),
        _ if held => Ok(Some(HELD.into())),
        Err(_) if force => Ok(Some("this node still tries to send what was waiting for its server. That may be lost, or arrive late: do not use the drive from another node until its server is back and this node has finished, or this node has restarted".into())),
        Err(_) => Ok(Some("its server stopped answering at the last moment, and did not confirm that it has what was written in the last seconds. Look at what is in it before using it".into())),
        Ok(()) => Ok(None),
    }
}

/// Whether what is mounted is that. A drive of blocks has another name each time.
fn is_it(what: &What, source: &str) -> bool {
    if what.is_blocks() { block::device(what).is_some_and(|d| d == Path::new(source)) } else { source == what.source() }
}

/// Whether what is mounted is of a drive of blocks that the kernel has already taken away: its server gave it another identity, or took
/// it away for a while. It never comes back to that mount, which only gives errors, and the same drive has another device.
fn is_gone(what: &What, number: &str) -> bool {
    let all = Path::new("/sys/dev/block");
    what.is_blocks() && !number.is_empty() && !number.starts_with("0:") && all.is_dir() && !all.join(number).exists()
}

/// That, of what is mounted in a folder.
fn left_over(what: &What, folder: &Path) -> bool {
    std::fs::read_to_string("/proc/self/mountinfo").ok().and_then(|all| mount_at(&all, folder)).is_some_and(|(number, _)| is_gone(what, &number))
}

/// A number of this node, always the same. A copy of its drive on another computer has another machine-id.
fn whoami(file: &Path) -> std::io::Result<String> {
    if !file.exists() {
        let mut b = [0u8; 12];
        File::open("/dev/urandom")?.read_exact(&mut b)?;
        // An empty one would be the number of this node from then on.
        std::fs::write(file, b.iter().map(|b| format!("{b:02x}")).collect::<String>()).inspect_err(|_| {
            let _ = std::fs::remove_file(file);
        })?;
    }
    let machine = std::fs::read_to_string("/etc/machine-id").unwrap_or_default();
    // An image may be cloned with the file and that one inside.
    let machine = machine + &std::fs::read_to_string("/sys/class/dmi/id/product_uuid").unwrap_or_default();
    let mixed = machine.trim().bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100000001b3));
    Ok(format!("oxhive-{}-{mixed:016x}", std::fs::read_to_string(file)?.trim()))
}

fn failed(m: impl Into<String>) -> Fault {
    Fault::new(Why::Failed, m)
}

impl Server {
    pub fn new(user: &str, run: PathBuf, dir: PathBuf) -> anyhow::Result<Self> {
        let users = std::fs::read_to_string("/etc/passwd")?;
        let line: Vec<&str> = users.lines().map(|l| l.split(':').collect::<Vec<_>>()).find(|f| f[0] == user).ok_or_else(|| anyhow::anyhow!("there is no user {user:?} in /etc/passwd"))?;
        let (uid, gid): (u32, u32) = (line[2].parse()?, line[3].parse()?);
        anyhow::ensure!(uid != 0, "the user cannot be root");
        make_dir(&dir)?;
        let state = &dir.join("private");
        std::fs::create_dir_all(state)?;
        std::fs::set_permissions(state, Permissions::from_mode(0o700))?;
        anyhow::ensure!(std::fs::metadata(state)?.uid() == rustix::process::geteuid().as_raw(), "{} is not of root", state.display());
        let file = state.join("shares.json");
        let kept: BTreeMap<String, Kept> = match std::fs::read(&file) {
            Ok(b) => serde_json::from_slice(&b).map_err(|e| anyhow::anyhow!("{} is damaged: {e}", file.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(e) => return Err(e.into()),
        };
        let node = whoami(&state.join("node"))?;
        let all = kept.into_iter().filter(|(n, k)| is_name(n) && k.what.check().is_ok()).map(|(n, k)| (n, One::new(k))).collect::<BTreeMap<_, _>>();
        Ok(Self { uid, gid, run, dir, file, node, program: "/proc/self/exe".into(), all: all.into(), changing: Default::default(), coming: Default::default(), loose: Default::default() })
    }

    fn begin(&self, name: &str, source: &str) -> Result<Changing<'_>> {
        let mut now = self.changing.lock().unwrap();
        if now.iter().any(|(n, s)| n.eq_ignore_ascii_case(name) || s == source) {
            return Err(Fault::new(Why::Busy, "that drive is being connected or disconnected now: wait for it to end"));
        }
        now.push((name.into(), source.into()));
        Ok(Changing(self, name.into()))
    }

    /// Written down before it counts.
    fn edit(&self, change: impl FnOnce(&mut BTreeMap<String, Arc<One>>)) -> Result<()> {
        let mut all = self.all.lock().unwrap();
        let mut new = all.clone();
        change(&mut new);
        self.save(&new).map_err(|e| failed(format!("it could not be written down: {e}")))?;
        *all = new;
        Ok(())
    }

    fn remove(&self, folder: &Path) {
        let _ = self.run_loose(format!("remove {}", folder.display()), &Job::Remove { folder: folder.into() }, REMOVE);
    }

    fn run_loose(&self, about: String, job: &Job, limit: Duration) -> Result<Option<Found>> {
        self.sweep();
        let slot = self.loose.lock().unwrap().entry(about).or_default().clone();
        let mut turn = turn_of(&slot, Duration::ZERO)?;
        self.run(None, &mut turn, job, limit)
    }

    /// Forgets those that ended.
    fn sweep(&self) {
        self.loose.lock().unwrap().retain(|_, slot| Arc::strong_count(slot) > 1 || turn_of(slot, Duration::ZERO).is_err());
    }

    fn folder(&self, name: &str) -> PathBuf {
        self.dir.join("at").join(name)
    }

    fn save(&self, all: &BTreeMap<String, Arc<One>>) -> std::io::Result<()> {
        let kept: BTreeMap<&String, Kept> = all.iter().map(|(n, o)| (n, o.kept.lock().unwrap().clone())).collect();
        let new = self.file.with_extension("new");
        let mut f = File::options().create(true).write(true).truncate(true).mode(0o600).open(&new)?;
        f.write_all(&serde_json::to_vec_pretty(&kept)?)?;
        f.sync_all()?;
        std::fs::rename(&new, &self.file)?;
        File::open(self.file.parent().unwrap_or(Path::new("/")))?.sync_all()
    }

    /// With `one`, it ends when somebody wants to disconnect it, and says there why it takes long.
    fn run(&self, one: Option<&One>, turn: &mut MutexGuard<'_, Option<Child>>, job: &Job, mut limit: Duration) -> Result<Option<Found>> {
        let mut child = Command::new(&self.program).arg("once").env_clear().current_dir("/").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().map_err(|e| failed(format!("it could not begin: {e}")))?;
        let text = serde_json::to_vec(job).map_err(|e| failed(e.to_string()))?;
        // It is shorter than what a pipe holds, so this does not wait.
        let sent = child.stdin.take().expect("it was asked for").write_all(&text);
        let since = Instant::now();
        let mut killed = false;
        let mut pipe = child.stdout.take().expect("it was asked for");
        rustix::fs::fcntl_setfl(&pipe, rustix::fs::OFlags::NONBLOCK).map_err(|e| failed(e.to_string()))?;
        let mut out = vec![];
        loop {
            if one.is_some() {
                let mut some = [0; 64];
                if let Ok(n) = pipe.read(&mut some) {
                    out.extend(&some[..n]);
                }
                if let Some(at) = out.iter().position(|b| *b == b'\n') {
                    let first: Vec<u8> = out.drain(..=at).collect();
                    let more: u64 = String::from_utf8_lossy(&first).trim().parse().unwrap_or(0);
                    limit = since.elapsed() + Duration::from_secs(more.min(MMP) + 30);
                    if let Some(one) = one {
                        *one.problem.lock().unwrap() = Some(format!("it was not left well the last time, so the kernel first makes sure that no other node writes there, for up to {} min", more.div_ceil(60)));
                    }
                }
            }
            match child.try_wait() {
                Ok(Some(_)) => break,
                Err(e) => return Err(failed(format!("lost track of it: {e}"))),
                Ok(None) => {}
            }
            if !killed && (since.elapsed() > limit || one.is_some_and(|o| o.leaving.load(Ordering::Relaxed))) {
                killed = true;
                limit = since.elapsed();
                let _ = child.kill();
            }
            if since.elapsed() > limit + Duration::from_secs(2) {
                **turn = Some(child);
                return Err(Fault::new(Why::Absent, SILENT));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        if killed && one.is_some_and(|o| o.leaving.load(Ordering::Relaxed)) {
            return Err(Fault::new(Why::Refused, "it was cancelled"));
        }
        if killed {
            return Err(Fault::new(Why::Absent, SILENT));
        }
        // It ended, so everything is there already.
        let read = pipe.take(64 << 10).read_to_end(&mut out);
        sent.and(read.map(drop)).map_err(|e| failed(format!("it ended badly: {e}")))?;
        let answer = out.rsplit(|b| *b == b'\n').next().unwrap_or_default();
        serde_json::from_slice::<Result<Option<Found>>>(answer).unwrap_or_else(|_| Err(failed("it ended badly: look at the system log")))
    }

    /// With the turn of the share taken.
    fn mount(&self, one: &One, turn: &mut MutexGuard<'_, Option<Child>>, name: &str, kept: &Kept, erase: Option<String>, take: bool) -> Result<()> {
        let folder = self.folder(name);
        if left_over(&kept.what, &folder) {
            eprintln!("{name}: its device is gone from this node, with what was not written to it yet. It is connected again");
            self.run(None, turn, &Job::Unmount { what: None, folder: folder.clone(), force: true, wires: None }, LEAVE)?;
        }
        match mounted(&folder) {
            Some(s) if is_it(&kept.what, &s) => return Ok(()),
            Some(s) => return Err(failed(format!("{s} is mounted in {}, and not by Oxhive", folder.display()))),
            None => {}
        }
        // Nobody but root can write in it while there is nothing mounted.
        make_dir(&folder).map_err(|e| failed(format!("{} could not be made: {e}", folder.display())))?;
        let limit = if erase.is_some() { FORMAT } else if kept.what.is_blocks() { BLOCKS } else { LIMIT };
        let job = Job::Mount { what: kept.what.clone(), password: kept.password.clone(), folder: folder.clone(), uid: self.uid, gid: self.gid, node: self.node.clone(), erase, take };
        let done = self.run(Some(one), turn, &job, limit).map(drop);
        // One that was killed may have ended just before.
        if done.is_err() && mounted(&folder).is_some_and(|s| is_it(&kept.what, &s)) {
            return Ok(());
        }
        done.map_err(|e| {
            // It did get to the drive, so it is not its server that does not answer.
            let old = e.why == Why::Absent && e.message == SILENT && block::traces(&kept.what).iter().any(|p| p.starts_with("/sys/fs/ext4"));
            if old { Fault::new(Why::Absent, "the kernel of this node has not let go of what it had of that drive from before, so it cannot be connected yet. If that does not end by itself in some minutes, this node has to be restarted") } else { e }
        })
    }

    fn look(&self) -> Shares {
        let all = self.all.lock().unwrap().clone();
        let changing = self.changing.lock().unwrap().clone();
        let coming = self.coming.lock().unwrap().clone();
        for (name, one) in &all {
            // Whoever is changing it cuts its connections too.
            if let Ok(_turn) = one.turn.try_lock() {
                self.notice(name, one);
            }
        }
        let shares = coming.into_iter().filter(|(n, _)| !all.contains_key(n)).chain(all.clone()).map(|(name, one)| {
            let (what, folder) = (one.kept.lock().unwrap().what.clone(), self.folder(&name));
            let there = mounted(&folder).is_some_and(|s| is_it(&what, &s));
            let problem = one.problem.lock().unwrap().clone().filter(|_| !there);
            let (broke, cache) = (one.kept.lock().unwrap().broke, block::device(&what).and_then(|d| block::cache(&d)));
            Share { state: if changing.iter().any(|(n, _)| *n == name) { State::Changing } else if there { State::Connected } else { State::Waiting }, name, what, folder, problem, broke, cache }
        }).collect();
        Shares { uid: self.uid, shares }
    }

    fn connect(&self, name: String, what: What, password: Option<Secret>, erase: Option<String>, take: bool) -> Result<PathBuf> {
        what.check()?;
        if !is_name(&name) {
            return Err(Fault::new(Why::Refused, "that name cannot be used"));
        }
        match (&what, &password) {
            (What::Smb { .. }, Some(p)) => check_password(p)?,
            (What::Smb { .. }, None) => return Err(Fault::new(Why::Refused, "write the password")),
            (What::Nfs { .. }, Some(_)) => return Err(Fault::new(Why::Refused, "NFS has no password")),
            (What::Nvme { .. }, Some(_)) => return Err(Fault::new(Why::Refused, "a password for NVMe is not supported yet")),
            (What::Iscsi { user, .. }, p) if user.is_empty() == p.is_some() => return Err(Fault::new(Why::Refused, "write both the user and the password, or neither")),
            (What::Iscsi { .. }, Some(p)) => check_password(p)?,
            (w, _) if !w.is_blocks() && (erase.is_some() || take) => return Err(Fault::new(Why::Refused, "a shared folder is never erased")),
            _ => {}
        }
        let _mine = self.begin(&name, &what.source())?;
        let all = self.all.lock().unwrap().clone();
        let mut kept = Kept { what, password, broke: None };
        if let Some((n, _)) = all.iter().find(|(n, o)| **n != name && (n.eq_ignore_ascii_case(&name) || o.kept.lock().unwrap().what.source() == kept.what.source())) {
            return Err(Fault::new(Why::Refused, format!("that is already connected as {n}")));
        }
        let old = all.get(&name).cloned();
        let one = match &old {
            // The drive that is there is not changed for another: the disks of the machines are in it.
            Some(o) if o.kept.lock().unwrap().what.source() != kept.what.source() => return Err(Fault::new(Why::Refused, format!("{name} is another drive: choose another name"))),
            Some(o) => o.clone(),
            None if all.len() >= MAX_SHARES => return Err(Fault::new(Why::Refused, "there are too many network drives")),
            None => One::new(kept.clone()),
        };
        if old.is_none() {
            self.coming.lock().unwrap().insert(name.clone(), one.clone());
        }
        let mut turn = one.turn(LIMIT)?;
        let before = one.kept.lock().unwrap().clone();
        kept.broke = before.broke;
        let there = old.is_some() && mounted(&self.folder(&name)).is_some() && !left_over(&kept.what, &self.folder(&name));
        if there && erase.is_some() {
            return Err(Fault::new(Why::Refused, "it is connected and in use: disconnect it before erasing it"));
        }
        if there && before != kept {
            self.notice(&name, &one);
            kept.broke = one.kept.lock().unwrap().broke;
            *one.wires.lock().unwrap() = None;
            self.run(None, &mut turn, &Job::Unmount { what: Some(before.what.clone()), folder: self.folder(&name), force: false, wires: None }, LEAVE)?;
        }
        if let Err(e) = self.mount(&one, &mut turn, &name, &kept, erase, take) {
            if there {
                // As it was.
                let _ = self.mount(&one, &mut turn, &name, &before, None, false);
            } else if old.is_none() {
                if kept.what.is_blocks() {
                    // One that was ended halfway did not take it away.
                    let _ = self.run(None, &mut turn, &Job::Unmount { what: Some(kept.what.clone()), folder: self.folder(&name), force: false, wires: None }, LEAVE);
                }
                self.remove(&self.folder(&name));
            }
            return Err(e);
        }
        *one.kept.lock().unwrap() = kept.clone();
        if let Err(e) = self.edit(|new| drop(new.insert(name.clone(), one.clone()))) {
            *one.kept.lock().unwrap() = before.clone();
            if old.is_none() {
                let _ = self.run(None, &mut turn, &Job::Unmount { what: Some(before.what.clone()), folder: self.folder(&name), force: false, wires: None }, LEAVE);
                self.remove(&self.folder(&name));
            }
            return Err(e);
        }
        *one.problem.lock().unwrap() = None;
        println!("Connected {name}: {}", kept.what.source());
        Ok(self.folder(&name))
    }

    fn disconnect(&self, name: &str, force: bool, keeps: bool) -> Result<Option<String>> {
        if let Some(one) = self.coming.lock().unwrap().get(name) {
            // Whoever is connecting it leaves nothing behind.
            one.leaving.store(true, Ordering::Relaxed);
            return Ok(None);
        }
        let one = self.all.lock().unwrap().get(name).cloned().ok_or_else(|| Fault::new(Why::Missing, format!("there is no network drive called {name}")))?;
        let _mine = self.begin(name, &one.kept.lock().unwrap().what.source())?;
        let folder = self.folder(name);
        let what = Some(one.kept.lock().unwrap().what.clone());
        // To leave it behind, nothing has to answer.
        one.leaving.store(true, Ordering::Relaxed);
        // The kernel has to notice first that the server of an NVMe drive left. Only whoever asked for this waits.
        let limit = if force && matches!(what, Some(What::Nvme { .. })) { LEAVE * 2 + block::NOTICE } else { LEAVE };
        let turn = one.turn(if force { Duration::from_secs(1) } else { LEAVE });
        one.leaving.store(false, Ordering::Relaxed);
        match turn {
            Ok(mut turn) => {
                let blocks = what.as_ref().is_some_and(What::is_blocks);
                let mut told = None;
                // One that says that it has no cache is believed, as the kernel does.
                let keeps = keeps || what.as_ref().and_then(block::device).and_then(|d| block::cache(&d)) == Some(false);
                self.notice(name, &one);
                let broke = !keeps && one.kept.lock().unwrap().broke.is_some();
                let wires = one.wires.lock().unwrap().clone().filter(|_| !keeps && !force);
                if mounted(&folder).is_some() || blocks {
                    let traces = what.as_ref().filter(|_| force).map(block::traces).unwrap_or_default();
                    let left = self.run(None, &mut turn, &Job::Unmount { what, folder: folder.clone(), force, wires }, limit);
                    if left.as_ref().is_err_and(|e| e.why == Why::Refused) && mounted(&folder).is_none() {
                        // Somebody else has it, so it stays as it was. If this does not do it, the keeper will.
                        let kept = one.kept.lock().unwrap().clone();
                        let _ = self.mount(&one, &mut turn, name, &kept, None, false);
                    }
                    // One of blocks also has a connection to close, so without force it is only gone when all of it ended well.
                    let left = if blocks && !force && !left.as_ref().is_err_and(|e| e.why == Why::Unsure) { left.map(|_| None) } else { gone(left.map(drop), mounted(&folder).is_some(), force, held(&traces)) };
                    self.set_apart(name, &mut turn);
                    told = left.map_err(|e| if e.why == Why::Absent { Fault::new(Why::Absent, "its server does not answer, so what was not written yet cannot be finished") } else { e })?.or_else(|| broke.then(|| BROKE.into()));
                }
                self.forget(name)?;
                Ok(told)
            }
            Err(e) if !force => Err(e),
            Err(_) => {
                let traces = what.as_ref().map(block::traces).unwrap_or_default();
                let left = self.run_loose(format!("leave {name}"), &Job::Unmount { what, folder: folder.clone(), force, wires: None }, limit);
                // Out of the folder, it is only its goodbye that goes on.
                let told = gone(left.map(drop), mounted(&folder).is_some(), force, held(&traces))?;
                if let Ok(mut t) = one.turn.try_lock() {
                    self.set_apart(name, &mut t);
                }
                self.forget(name)?;
                Ok(told)
            }
        }
    }

    /// Whether its server went away and came back since it was looked at the last time. While it does not answer, that is not known yet.
    fn notice(&self, name: &str, one: &One) {
        let what = one.kept.lock().unwrap().what.clone();
        {
            let mut wires = one.wires.lock().unwrap();
            if wires.as_ref().is_some_and(|w| !w.cut()) {
                return;
            }
            let Some(new) = Wires::of(&what, &self.folder(name)) else { return };
            if wires.replace(new).is_none() {
                return;
            }
        }
        println!("{name}: its server went away and came back");
        one.kept.lock().unwrap().broke = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).ok().map(|t| t.as_secs());
        // To remember it after a restart. If it cannot be written down, it is known until then.
        let _ = self.edit(|_| {});
    }

    /// A process that does not end, of a drive that nobody has any more.
    fn set_apart(&self, name: &str, turn: &mut Option<Child>) {
        if let Some(c) = turn.take() {
            self.loose.lock().unwrap().insert(format!("before {name} {}", c.id()), Arc::new(Mutex::new(Some(c))));
        }
    }

    fn forget(&self, name: &str) -> Result<()> {
        self.edit(|new| drop(new.remove(name)))?;
        self.remove(&self.folder(name));
        println!("Disconnected {name}");
        Ok(())
    }

    /// Connects those that are not: after a restart, or if somebody unmounted them by hand.
    fn keep(self: Arc<Self>) {
        loop {
            self.sweep();
            let all = self.all.lock().unwrap().clone();
            for (name, one) in all {
                let folder = self.folder(&name);
                // Whoever is connecting it or taking it away cuts its connections too.
                if let Ok(_turn) = one.turn.try_lock() {
                    self.notice(&name, &one);
                }
                if mounted(&folder).is_some_and(|s| is_it(&one.kept.lock().unwrap().what, &s)) || one.next.lock().unwrap().1 > Instant::now() {
                    continue;
                }
                let this = self.clone();
                std::thread::spawn(move || {
                    let Ok(mut turn) = one.turn(Duration::ZERO) else { return };
                    // It may have been disconnected while this thread began.
                    if !this.all.lock().unwrap().get(&name).is_some_and(|o| Arc::ptr_eq(o, &one)) {
                        return;
                    }
                    let kept = one.kept.lock().unwrap().clone();
                    let done = this.mount(&one, &mut turn, &name, &kept, None, false);
                    let mut next = one.next.lock().unwrap();
                    let mut problem = one.problem.lock().unwrap();
                    match done {
                        Ok(()) => {
                            println!("Connected {name}: {}", kept.what.source());
                            (*problem, *next) = (None, (0, Instant::now()));
                        }
                        Err(e) => {
                            if problem.as_ref() != Some(&e.message) {
                                eprintln!("{name} is not connected: {e}");
                            }
                            *problem = Some(e.message);
                            *next = (next.0 + 1, Instant::now() + Duration::from_secs(WAITS[next.0.min(WAITS.len() - 1)]));
                        }
                    }
                });
            }
            std::thread::sleep(Duration::from_secs(2));
        }
    }

    fn answer(&self, ask: Ask) -> Result<serde_json::Value> {
        let value = |v: serde_json::Result<serde_json::Value>| v.map_err(|e| failed(e.to_string()));
        match ask {
            Ask::Look {} => value(serde_json::to_value(self.look())),
            Ask::Connect { name, what, password, erase, take } => value(serde_json::to_value(self.connect(name, what, password, erase, take)?)),
            Ask::Examine { what, password } => {
                what.check()?;
                if !what.is_blocks() {
                    return Err(Fault::new(Why::Refused, "only a drive of blocks is looked at"));
                }
                let source = what.source();
                let _mine = self.begin(&source, &source)?;
                value(serde_json::to_value(self.run_loose(format!("examine {source}"), &Job::Examine { what, password }, LIMIT)?))
            }
            Ask::Disconnect { name, force, keeps } => value(serde_json::to_value(self.disconnect(&name, force, keeps)?)),
        }
    }

    fn attend(&self, s: UnixStream) -> std::io::Result<()> {
        let peer = rustix::net::sockopt::socket_peercred(&s)?.uid.as_raw();
        if peer != self.uid {
            eprintln!("Refused: user {peer} is not the one of the VM manager");
            return Ok(());
        }
        s.set_read_timeout(Some(Duration::from_secs(5)))?;
        s.set_write_timeout(Some(Duration::from_secs(5)))?;
        let mut line = vec![];
        BufReader::new((&s).take(MAX_QUESTION)).read_until(b'\n', &mut line)?;
        // Why it is not understood is not said: it could have a piece of the password.
        let ask = if line.ends_with(b"\n") { serde_json::from_slice(&line).ok() } else { None };
        let answer = ask.ok_or_else(|| Fault::new(Why::Refused, "the question is not understood")).and_then(|a| self.answer(a));
        (&s).write_all(&serde_json::to_vec(&answer)?)
    }

    pub fn serve(self) -> anyhow::Result<()> {
        // Before there is any other thread. Each one starts with those of the thread that makes it.
        crate::mount::lower()?;
        make_dir(&self.run)?;
        make_dir(&self.dir.join("at"))?;
        // Mounted just before a cut, and never written down.
        for e in std::fs::read_dir(self.dir.join("at"))?.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if !self.all.lock().unwrap().contains_key(&name) {
                let _ = self.run_loose(format!("leave {name}"), &Job::Unmount { what: None, folder: e.path(), force: false, wires: None }, LEAVE);
                self.remove(&e.path());
            }
        }
        let path = self.run.join("vm.sock");
        // Left by a previous run. Anything else is not ours to delete.
        if std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_socket()) {
            std::fs::remove_file(&path)?;
        }
        let listener = UnixListener::bind(&path)?;
        // Who may ask is decided for each connection: this is only to be found.
        std::fs::set_permissions(&path, Permissions::from_mode(0o666))?;
        println!("Serving {} network drives at {}", self.all.lock().unwrap().len(), path.display());
        let (this, talks) = (Arc::new(self), Arc::new(AtomicUsize::new(0)));
        let keeper = this.clone();
        std::thread::spawn(move || keeper.keep());
        for s in listener.incoming() {
            let Ok(s) = s else {
                std::thread::sleep(Duration::from_millis(100));
                continue;
            };
            let place = Place(talks.clone());
            if talks.fetch_add(1, Ordering::SeqCst) >= MAX_TALKS {
                continue;
            }
            let this = this.clone();
            std::thread::spawn(move || {
                let _place = place;
                let _ = this.attend(s);
            });
        }
        Ok(())
    }
}

struct Changing<'a>(&'a Server, String);

impl Drop for Changing<'_> {
    fn drop(&mut self) {
        self.0.changing.lock().unwrap().retain(|(n, _)| *n != self.1);
        self.0.coming.lock().unwrap().remove(&self.1);
    }
}

struct Place(Arc<AtomicUsize>);

impl Drop for Place {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn make_dir(path: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(path)?;
    std::fs::set_permissions(path, Permissions::from_mode(0o755))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mount_whose_device_is_gone_is_told_from_the_one_of_somebody_else() {
        let all = "36 1 8:1 / / rw - ext4 /dev/sda1 rw\n90 36 259:7 / /at/nas rw shared:5 - ext4 /dev/nvme0n1 rw\n91 36 0:51 / /at/a\\040b rw - nfs4 nas:/m rw\n";
        let at = |f: &str| mount_at(all, Path::new(f));
        assert_eq!(at("/at/nas").unwrap(), ("259:7".into(), "/dev/nvme0n1".into()));
        assert_eq!(at("/at/a b").unwrap(), ("0:51".into(), "nas:/m".into()));
        assert!(at("/at/other").is_none());

        let nvme = What::Nvme { server: "nas".into(), port: 4420, nqn: "nqn.2024-01.com.example:x".into(), space: 1 };
        let nfs = What::Nfs { server: "nas".into(), path: "/m".into() };
        // No kernel gives this number.
        let never = "4095:1048575";
        assert!(is_gone(&nvme, never));
        assert!(!is_gone(&nfs, never) && !is_gone(&nvme, "0:51") && !is_gone(&nvme, ""));
        for d in std::fs::read_dir("/sys/dev/block").unwrap().flatten() {
            assert!(!is_gone(&nvme, &d.file_name().to_string_lossy()), "it is here: {d:?}");
        }
    }

    #[test]
    fn a_drive_that_left_without_an_answer_is_never_a_plain_success() {
        let silent = || Err(Fault::new(Why::Absent, "silence"));
        assert_eq!(gone(silent(), true, false, false).unwrap_err().why, Why::Absent, "it is still in its folder");
        assert!(gone(silent(), false, false, false).unwrap().unwrap().contains("did not confirm"));
        assert!(gone(silent(), false, true, false).unwrap().unwrap().contains("another node") && gone(Err(failed("no")), false, true, false).is_err() && gone(Ok(()), false, false, false).unwrap().is_none());
        assert_eq!(gone(Err(Fault::new(Why::Unsure, "x")), false, false, false).unwrap().unwrap(), BROKE, "it left, and that is not all there is to say");
        assert_eq!(gone(Ok(()), false, true, true).unwrap().unwrap(), HELD, "to have left its folder is not enough");
    }
}
