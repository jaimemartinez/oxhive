//! Answers the VM manager, and nobody else, about the folders that the administrator allows.

use crate::alone::{DOOR, HERE, Order};
use crate::config::Config;
use crate::proto::{Ask, Fault, List, MAX_QUESTION, Opened, Result, State, Why};
use rustix::process::{Pid, PidfdFlags, Signal, pidfd_open, pidfd_send_signal};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::Permissions;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The one that QEMU had in C, in /usr/lib/qemu, understands other options.
const PROGRAMS: [&str; 3] = ["/usr/libexec/virtiofsd", "/usr/lib/virtiofsd", "/usr/bin/virtiofsd"];
const MAX_TALKS: usize = 32;
const MAX_OPEN: usize = 256;
/// For a folder to be opened. Its drive may not answer.
const PATIENCE: Duration = Duration::from_secs(15);
const LOOK: Duration = Duration::from_secs(5);
/// Without a single step in all this time, it is not working.
const STUCK: Duration = Duration::from_secs(15);
/// The same, of one that waits for a drive that does answer others, or of which nothing is known: a slow one takes
/// long with what came before.
const LOST: Duration = Duration::from_secs(120);
/// Nobody asked about one that ended.
const FORGET: Duration = Duration::from_secs(24 * 3600);

/// One that was opened. In a file: the machines go on while this is started again.
#[derive(Clone, Serialize, Deserialize)]
struct Live {
    pid: i32,
    /// When it started, as the kernel counts it: the numbers of the processes are used again.
    start: u64,
    folder: String,
}

/// A thread that waits for a drive or was stopped.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Still {
    thread: String,
    /// How many times it has run.
    runs: u64,
    stopped: bool,
}

/// Since when each one that is still has not taken a single step, and since when its drive has done
/// nothing. One look says nothing: a process that works waits for the drive many times.
#[derive(Default)]
struct Pulse {
    still: HashMap<Still, Instant>,
    /// Nothing if it is not known, as in a folder that comes by the network.
    drive: Option<(u64, Instant)>,
    /// What the server of an NFS folder has answered.
    replies: Option<u64>,
}

impl Pulse {
    fn see(&mut self, still: Vec<Still>, done: Option<u64>, replies: Option<u64>, at: Instant) {
        // One that waits for an NFS server that is gone runs each time that it tries to connect again. Without a
        // single answer in between it is the same wait.
        let quiet = replies.is_some() && replies == self.replies;
        let since = |t: &Still| self.still.get(t).or_else(|| self.still.iter().find(|(o, _)| quiet && o.thread == t.thread && o.stopped == t.stopped).map(|o| o.1)).copied().unwrap_or(at);
        self.still = still.into_iter().map(|t| { let since = since(&t); (t, since) }).collect();
        self.replies = replies;
        self.drive = done.map(|n| self.drive.filter(|d| d.0 == n).unwrap_or((n, at)));
    }

    fn state(&self, at: Instant) -> State {
        let long = |since: &Instant, most| at.saturating_duration_since(*since) >= most;
        let any = |most, stopped: bool| self.still.iter().any(|(t, since)| long(since, most) && (t.stopped || !stopped));
        let silent = self.drive.as_ref().map(|(_, since)| long(since, STUCK));
        if any(STUCK, true) || silent == Some(true) && any(STUCK, false) {
            State::Stuck
        } else if any(LOST, false) {
            State::Lost
        } else if silent.is_none() && any(STUCK, false) {
            State::Slow
        } else {
            State::Working
        }
    }
}

pub struct Folders {
    config: Config,
    dir: PathBuf,
    pulses: Mutex<HashMap<String, Pulse>>,
    opening: Mutex<()>,
}

fn failed(e: impl std::fmt::Display) -> Fault {
    Fault::new(Why::Failed, e.to_string())
}

fn is_id(id: &str) -> bool {
    id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

fn program() -> Option<PathBuf> {
    PROGRAMS.iter().map(PathBuf::from).find(|p| p.is_file())
}

/// Of the line of a process or a thread: its state and when it started.
fn stat(path: &Path) -> Option<(char, u64)> {
    let text = std::fs::read_to_string(path).ok()?;
    // Its name goes in brackets and may have anything inside.
    let rest: Vec<&str> = text.rsplit_once(')')?.1.split_whitespace().collect();
    Some((rest.first()?.chars().next()?, rest.get(19)?.parse().ok()?))
}

/// The number of the drive of its folder, as that process sees it.
fn drive_of(mounts: &str) -> Option<String> {
    mounts.lines().map(|l| l.split(' ').collect::<Vec<_>>()).rfind(|l| l.get(4) == Some(&HERE)).map(|l| l[2].to_string())
}

/// What it read, wrote, discarded and flushed to the end. The last two came later.
fn done(stat: &str) -> Option<u64> {
    let n: Vec<u64> = stat.split_whitespace().map_while(|n| n.parse().ok()).collect();
    (n.len() >= 11).then(|| [0, 4, 11, 15].iter().filter_map(|i| n.get(*i)).sum())
}

/// How many answers have come from the server of its folder, if it is of NFS, as that process sees it.
fn replies_in(stats: &str) -> Option<u64> {
    let own = format!(" mounted on {HERE} with fstype nfs");
    let folder = stats.split("\ndevice ").filter(|d| d.lines().next().is_some_and(|l| l.contains(&own))).last()?;
    // One line for each connection. That of UDP does not have three of the numbers that come before.
    let all: Vec<u64> = folder.lines().filter_map(|l| {
        let mut words = l.trim_start().strip_prefix("xprt:")?.split_whitespace();
        let at = if words.next()? == "udp" { 3 } else { 6 };
        words.nth(at)?.parse().ok()
    }).collect();
    (!all.is_empty()).then(|| all.iter().sum())
}

impl Live {
    fn is_there(&self) -> bool {
        stat(Path::new(&format!("/proc/{}/stat", self.pid))).is_some_and(|(state, start)| start == self.start && !matches!(state, 'Z' | 'X'))
    }

    /// Those that wait for a drive or were stopped.
    fn still(&self) -> Vec<Still> {
        let mut out = vec![];
        for t in std::fs::read_dir(format!("/proc/{}/task", self.pid)).into_iter().flatten().flatten() {
            let Some((state @ ('D' | 'T' | 't'), _)) = stat(&t.path().join("stat")) else { continue };
            let status = std::fs::read_to_string(t.path().join("status")).unwrap_or_default();
            let runs = status.lines().filter(|l| l.contains("ctxt_switches")).filter_map(|l| l.split_whitespace().nth(1)?.parse::<u64>().ok()).sum();
            out.push(Still { thread: t.file_name().to_string_lossy().into_owned(), runs, stopped: state != 'D' });
        }
        out
    }

    /// How many things the drive of its folder has done. Without asking anything of the drive, which may not answer.
    fn drive(&self) -> Option<u64> {
        let number = drive_of(&std::fs::read_to_string(format!("/proc/{}/mountinfo", self.pid)).ok()?)?;
        done(&std::fs::read_to_string(format!("/sys/dev/block/{number}/stat")).ok()?)
    }

    /// The kernel has it counted: the server is not asked anything.
    fn replies(&self) -> Option<u64> {
        replies_in(&std::fs::read_to_string(format!("/proc/{}/mountstats", self.pid)).ok()?)
    }

    fn end(&self) {
        let Some(pid) = Pid::from_raw(self.pid) else { return };
        // What is open is that process, whatever becomes of its number.
        if let Ok(fd) = pidfd_open(pid, PidfdFlags::empty())
            && self.is_there()
        {
            let _ = pidfd_send_signal(fd, Signal::KILL);
        }
    }
}

impl Folders {
    pub fn new(config: Config, dir: PathBuf) -> Self {
        Self { config, dir, pulses: Default::default(), opening: Default::default() }
    }

    fn record(&self, id: &str) -> PathBuf {
        self.dir.join("live").join(format!("{id}.json"))
    }

    fn door(&self, id: &str) -> PathBuf {
        self.dir.join("doors").join(format!("{id}.sock"))
    }

    fn live(&self, id: &str) -> Option<Live> {
        serde_json::from_slice(&std::fs::read(self.record(id)).ok()?).ok()
    }

    fn all(&self) -> Vec<(String, Live)> {
        let names = std::fs::read_dir(self.dir.join("live")).into_iter().flatten().flatten();
        let ids = names.filter_map(|f| Some(f.file_name().to_str()?.strip_suffix(".json")?.to_string())).filter(|id| is_id(id));
        ids.filter_map(|id| self.live(&id).map(|l| (id, l))).collect()
    }

    fn missing(&self) -> Option<String> {
        program().is_none().then(|| "this node does not have the package virtiofsd: install it".into())
    }

    fn answer(&self, ask: Ask) -> Result<serde_json::Value> {
        let value = match ask {
            Ask::List {} => serde_json::to_value(List { folders: self.config.folders.clone(), user: self.config.own.name.clone(), missing: self.missing() }),
            Ask::Open { name, write } => serde_json::to_value(self.open(&name, write)?),
            Ask::Look { ids } => serde_json::to_value(ids.iter().map(|id| self.look(id)).collect::<Vec<_>>()),
            Ask::End { id } => serde_json::to_value(self.end(&id)?),
        };
        value.map_err(failed)
    }

    fn open(&self, name: &str, write: bool) -> Result<Opened> {
        let folder = self.config.folders.iter().find(|f| f.name == name).ok_or_else(|| Fault::new(Why::Refused, format!("this node does not share a folder called {name}")))?;
        if write && !folder.write {
            return Err(Fault::new(Why::Refused, format!("the folder {name} is only to be read")));
        }
        let program = program().ok_or_else(|| Fault::new(Why::Failed, self.missing().unwrap_or_default()))?;
        // One at a time: they are put together in the same place.
        let _turn = self.opening.lock().unwrap_or_else(|e| e.into_inner());
        if self.all().len() >= MAX_OPEN {
            return Err(Fault::new(Why::Failed, "too many folders are open"));
        }
        let mut raw = [0; 8];
        getrandom::fill(&mut raw).map_err(failed)?;
        let id: String = raw.iter().map(|b| format!("{b:02x}")).collect();
        let (door, stage) = (self.door(&id), self.dir.join("stage"));
        make_dir(&stage, 0o700).map_err(failed)?;
        let listener = UnixListener::bind(&door).map_err(failed)?;
        let drop_door = |e: Fault| { let _ = std::fs::remove_file(&door); e };
        let given = std::fs::set_permissions(&door, Permissions::from_mode(0o600)).and_then(|_| std::os::unix::fs::chown(&door, Some(self.config.uid), None));
        given.map_err(|e| drop_door(failed(e)))?;
        let own = &self.config.own;
        let order = Order { program, path: folder.path.clone(), write, stage, user: own.name.clone(), uid: own.uid, gid: own.gid };
        let pid = start(&order, listener.into()).map_err(drop_door)?;
        let start = stat(Path::new(&format!("/proc/{pid}/stat"))).map(|s| s.1);
        let live = Live { pid, start: start.unwrap_or(0), folder: name.into() };
        // One that does not like something ends in an instant.
        std::thread::sleep(Duration::from_millis(200));
        if start.is_none() || !live.is_there() {
            return Err(drop_door(Fault::new(Why::Failed, "virtiofsd ended as soon as it started: the log of oxhive-folders says why")));
        }
        if let Err(e) = std::fs::write(self.record(&id), serde_json::to_vec(&live).map_err(failed)?) {
            live.end();
            return Err(drop_door(failed(e)));
        }
        Ok(Opened { id, socket: door })
    }

    fn look(&self, id: &str) -> State {
        if !is_id(id) || !self.live(id).is_some_and(|l| l.is_there()) {
            return State::Ended;
        }
        self.pulses.lock().unwrap().get(id).map_or(State::Working, |p| p.state(Instant::now()))
    }

    fn end(&self, id: &str) -> Result<()> {
        if !is_id(id) {
            return Err(Fault::new(Why::Refused, "that is not the number of a folder"));
        }
        if let Some(l) = self.live(id) {
            l.end();
        }
        self.forget(id);
        Ok(())
    }

    fn forget(&self, id: &str) {
        let _ = std::fs::remove_file(self.door(id));
        let _ = std::fs::remove_file(self.record(id));
        self.pulses.lock().unwrap().remove(id);
    }

    /// Whether each one moves, and what is left of old ones.
    fn watch(&self) {
        for (id, live) in self.all() {
            if !live.is_there() {
                let old = std::fs::metadata(self.record(&id)).and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|t| t > FORGET));
                if old { self.forget(&id) }
                continue;
            }
            let (still, done, replies) = (live.still(), live.drive(), live.replies());
            self.pulses.lock().unwrap().entry(id).or_default().see(still, done, replies, Instant::now());
        }
    }

    fn attend(&self, s: UnixStream) -> std::io::Result<()> {
        let peer = rustix::net::sockopt::socket_peercred(&s)?.uid.as_raw();
        if peer != self.config.uid {
            eprintln!("Refused: user {peer} is not the one of the VM manager");
            return Ok(());
        }
        s.set_read_timeout(Some(Duration::from_secs(5)))?;
        s.set_write_timeout(Some(Duration::from_secs(5)))?;
        let mut line = vec![];
        BufReader::new((&s).take(MAX_QUESTION)).read_until(b'\n', &mut line)?;
        let ask = if line.ends_with(b"\n") { serde_json::from_slice(&line).ok() } else { None };
        let answer = ask.ok_or_else(|| Fault::new(Why::Refused, "the question is not understood")).and_then(|a| self.answer(a));
        if let Err(e) = &answer {
            eprintln!("Not done: {e}");
        }
        (&s).write_all(&serde_json::to_vec(&answer)?)
    }

    pub fn serve(self) -> anyhow::Result<()> {
        for (d, mode) in [("", 0o755), ("doors", 0o755), ("live", 0o700)] {
            make_dir(&self.dir.join(d), mode)?;
        }
        let path = self.dir.join("vm.sock");
        // Left by a previous run. Anything else is not ours to delete.
        if std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_socket()) {
            std::fs::remove_file(&path)?;
        }
        let listener = UnixListener::bind(&path)?;
        // Who may ask is decided for each connection: this is only to be found.
        std::fs::set_permissions(&path, Permissions::from_mode(0o666))?;
        println!("Serving {} folders at {}", self.config.folders.len(), path.display());
        let (this, talks) = (Arc::new(self), Arc::new(AtomicUsize::new(0)));
        let watcher = this.clone();
        std::thread::spawn(move || loop {
            watcher.watch();
            std::thread::sleep(LOOK);
        });
        for s in listener.incoming() {
            let Ok(s) = s else {
                std::thread::sleep(Duration::from_millis(100));
                continue;
            };
            // It is told by closing: only a broken manager asks so much at once.
            let Some(place) = Place::take(&talks) else { continue };
            let this = this.clone();
            std::thread::spawn(move || {
                let _place = place;
                let _ = this.attend(s);
            });
        }
        Ok(())
    }

    /// For the administrator: what is allowed and whether it can be served.
    pub fn check(&self) -> bool {
        println!("Served to user {}, with the permissions of {}", self.config.uid, self.config.own.name);
        let mut good = true;
        if let Some(m) = self.missing() {
            println!("{m}");
            good = false;
        }
        for f in &self.config.folders {
            let there = f.path.is_dir();
            good &= there;
            println!("{}: {}, {}{}", f.name, f.path.display(), if f.write { "machines may write to it" } else { "only to be read" }, if there { "" } else { ". There is no such folder" });
        }
        good
    }
}

/// Starts it and waits until it has become `virtiofsd`.
fn start(order: &Order, door: OwnedFd) -> Result<i32> {
    let (ours, theirs) = UnixStream::pair().map_err(failed)?;
    let mut cmd = Command::new("/proc/self/exe");
    cmd.arg("alone").env_clear().stdin(Stdio::from(OwnedFd::from(theirs))).stdout(Stdio::null());
    let from = door.as_raw_fd();
    // SAFETY: only calls that are allowed there, with numbers of our own.
    unsafe {
        cmd.pre_exec(move || {
            // In a group of its own: what is typed to stop this is not for it.
            let _ = libc::setpgid(0, 0);
            // The same number would stay closed when it starts.
            let r = if from == DOOR { libc::fcntl(from, libc::F_SETFD, 0) } else { libc::dup2(from, DOOR) };
            if r < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
        });
    }
    let mut child = cmd.spawn().map_err(failed)?;
    drop(cmd);
    let pid = child.id() as i32;
    let talk = || {
        ours.set_read_timeout(Some(PATIENCE))?;
        (&ours).write_all(&serde_json::to_vec(order)?)?;
        ours.shutdown(std::net::Shutdown::Write)?;
        let mut said = String::new();
        (&ours).take(4096).read_to_string(&mut said)?;
        std::io::Result::Ok(said)
    };
    let said = talk();
    let wrong = match said {
        Ok(s) if s.is_empty() => None,
        Ok(s) => Some(s),
        Err(_) => Some(format!("{} does not answer", order.path.display())),
    };
    if wrong.is_some() {
        let _ = child.kill();
    }
    // Somebody has to be told that it ended, or it would stay in the list of processes.
    std::thread::spawn(move || child.wait());
    match wrong {
        Some(w) => Err(Fault::new(Why::Failed, w)),
        None => Ok(pid),
    }
}

struct Place(Arc<AtomicUsize>);

impl Place {
    fn take(all: &Arc<AtomicUsize>) -> Option<Self> {
        let place = Self(all.clone());
        (all.fetch_add(1, Ordering::SeqCst) < MAX_TALKS).then_some(place)
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn make_dir(path: &Path, mode: u32) -> std::io::Result<()> {
    std::fs::create_dir_all(path)?;
    std::fs::set_permissions(path, Permissions::from_mode(mode))
}

#[cfg(test)]
mod tests {
    use super::*;
    use State::*;

    #[test]
    fn one_that_waits_for_the_drive_and_goes_on_is_not_stuck() {
        let (mut p, start) = (Pulse::default(), Instant::now());
        let at = |s| start + Duration::from_secs(s);
        let t = |name: &str, runs| Still { thread: name.into(), runs, stopped: false };
        for s in (0..60).step_by(5) {
            // Always waiting when it is looked at, but each time after another step.
            p.see(vec![t("1", s), t("2", s / 10)], None, None, at(s));
            assert_eq!(p.state(at(s)), Working, "{s}");
        }
        p.see(vec![t("1", 100), t("2", 7)], None, None, at(60));
        p.see(vec![t("1", 101), t("2", 7)], None, None, at(74));
        assert_eq!(p.state(at(74)), Working);
        p.see(vec![t("1", 102), t("2", 7)], None, None, at(75));
        assert_eq!(p.state(at(75)), Slow, "one is enough, whatever the others do");
        p.see(vec![t("2", 7)], None, None, at(179));
        assert_eq!(p.state(at(179)), Slow);
        assert_eq!(p.state(at(180)), Lost);
        p.see(vec![t("2", 8)], None, None, at(180));
        assert_eq!(p.state(at(180)), Working, "it goes on");
    }

    #[test]
    fn a_slow_drive_is_not_one_that_does_not_answer() {
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        let one = |stopped| vec![Still { thread: "1".into(), runs: 1, stopped }];
        let mut p = Pulse::default();
        for s in (0..120).step_by(5) {
            p.see(one(false), Some(s), None, at(s));
            assert_eq!(p.state(at(s)), Working, "the drive goes on: {s}");
        }
        p.see(one(false), Some(120), None, at(120));
        assert_eq!(p.state(at(120)), Lost);

        let mut p = Pulse::default();
        p.see(vec![], Some(1), None, at(0));
        p.see(one(false), Some(1), None, at(60));
        assert_eq!(p.state(at(60)), Working, "a drive with nothing to do is not one that does not answer");
        p.see(one(false), Some(1), None, at(75));
        assert_eq!(p.state(at(75)), Stuck);
        p.see(one(false), Some(2), None, at(80));
        assert_eq!(p.state(at(80)), Working, "it answers again");

        let mut p = Pulse::default();
        p.see(one(true), Some(1), None, at(0));
        p.see(one(true), Some(2), None, at(15));
        assert_eq!(p.state(at(15)), Stuck, "of one that was stopped, the drive says nothing");
    }

    #[test]
    fn trying_to_connect_again_is_not_a_step() {
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        let t = |runs| vec![Still { thread: "1".into(), runs, stopped: false }];
        let mut p = Pulse::default();
        for s in (0..=120).step_by(5) {
            // It runs each time that it is looked at, and the server says nothing.
            p.see(t(s), None, Some(7), at(s));
            assert_eq!(p.state(at(s)), match s { 0..15 => Working, 15..120 => Slow, _ => Lost }, "{s}");
        }
        p.see(t(125), None, Some(8), at(125));
        assert_eq!(p.state(at(125)), Working, "it answers again");
        p.see(t(125), None, Some(9), at(140));
        assert_eq!(p.state(at(140)), Slow, "the server answers others, and this one has not run");
        p.see(vec![], None, Some(9), at(145));
        p.see(t(130), None, Some(9), at(150));
        assert_eq!(p.state(at(150)), Working, "it had ended, and this is another wait");
    }

    #[test]
    fn finds_what_its_server_has_answered() {
        let nfs = |at: &str, lines: &str| format!("device 192.0.2.7:/a mounted on {at} with fstype nfs4 statvers=1.1\n\topts:\trw,vers=4.2\n\tRPC iostats version: 1.1  p/v: 100003/4 (nfs)\n{lines}\tper-op statistics\n\t        READ: 5 5 0 900 9000 1 2 3 0\n");
        let tcp = "\txprt:\ttcp 771 1 2 0 11 340 338 0 350 0 2 5 6\n";
        assert_eq!(replies_in(&format!("device tmpfs mounted on / with fstype tmpfs\n{}", nfs("/folder", tcp))), Some(338));
        assert_eq!(replies_in(&nfs("/folder", &format!("{tcp}{tcp}"))), Some(676));
        assert_eq!(replies_in(&nfs("/folder", "\txprt:\tudp 771 1 340 339 0 350 0\n")), Some(339));
        assert_eq!((replies_in(&nfs("/folder/other", tcp)), replies_in(&nfs("/folder", "")), replies_in("")), (None, None, None));
        assert_eq!(replies_in("device /dev/sda1 mounted on /folder with fstype ext4\n"), None);
    }

    #[test]
    fn finds_what_its_drive_has_done() {
        let mounts = "36 35 98:0 /mnt1 / rw,noatime master:1 - ext3 /dev/root rw\n37 36 253:4 /srv/in /folder rw - ext4 /dev/mapper/a rw\n38 36 0:5 / /proc rw - proc proc rw\n";
        assert_eq!(drive_of(mounts).as_deref(), Some("253:4"));
        assert_eq!(drive_of("36 35 98:0 /mnt1 / rw - ext3 /dev/root rw"), None);
        assert_eq!(done("  10 1 2 3 20 4 5 6 9 7 8 30 1 1 1 40 2\n"), Some(100));
        assert_eq!(done("10 1 2 3 20 4 5 6 9 7 8"), Some(30), "of an old kernel");
        assert_eq!((done(""), done("10 1")), (None, None));
    }

    #[test]
    fn knows_a_process_that_does_not_move() {
        let mut child = Command::new("sleep").arg("60").spawn().unwrap();
        let start = stat(Path::new(&format!("/proc/{}/stat", child.id()))).unwrap().1;
        let live = Live { pid: child.id() as i32, start, folder: "a".into() };
        assert!(live.is_there());
        // While it starts it may wait for the drive, like any other.
        let since = Instant::now();
        while stat(Path::new(&format!("/proc/{}/stat", live.pid))).unwrap().0 != 'S' {
            assert!(since.elapsed().as_secs() < 10);
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(live.still().is_empty(), "waiting for something to do is not being stuck");
        assert!(!Live { start: start + 1, ..live.clone() }.is_there(), "another one with its number");
        rustix::process::kill_process(Pid::from_raw(live.pid).unwrap(), Signal::STOP).unwrap();
        let since = Instant::now();
        while live.still().is_empty() {
            assert!(since.elapsed().as_secs() < 10);
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(live.still(), live.still());
        live.end();
        child.wait().unwrap();
        assert!(!live.is_there());
    }
}
