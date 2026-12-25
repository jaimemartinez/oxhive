//! Answers the VM manager, and nobody else, about the folders that the administrator allows.

use crate::alone::{DOOR, Order};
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

/// The threads of a process that wait for a drive or were stopped, and since when each one has not taken
/// a single step. One look says nothing: a process that works waits for the drive many times.
#[derive(Default)]
struct Pulse(HashMap<(String, u64), Instant>);

impl Pulse {
    fn see(&mut self, still: Vec<(String, u64)>, at: Instant) {
        self.0 = still.into_iter().map(|t| { let since = self.0.get(&t).copied().unwrap_or(at); (t, since) }).collect();
    }

    fn stuck(&self, at: Instant) -> bool {
        self.0.values().any(|since| at.saturating_duration_since(*since) >= STUCK)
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

impl Live {
    fn is_there(&self) -> bool {
        stat(Path::new(&format!("/proc/{}/stat", self.pid))).is_some_and(|(state, start)| start == self.start && !matches!(state, 'Z' | 'X'))
    }

    /// Those that wait for a drive or were stopped, with how many times each has run.
    fn still(&self) -> Vec<(String, u64)> {
        let mut out = vec![];
        for t in std::fs::read_dir(format!("/proc/{}/task", self.pid)).into_iter().flatten().flatten() {
            if !stat(&t.path().join("stat")).is_some_and(|(s, _)| matches!(s, 'D' | 'T' | 't')) {
                continue;
            }
            let status = std::fs::read_to_string(t.path().join("status")).unwrap_or_default();
            let runs = status.lines().filter(|l| l.contains("ctxt_switches")).filter_map(|l| l.split_whitespace().nth(1)?.parse::<u64>().ok()).sum();
            out.push((t.file_name().to_string_lossy().into_owned(), runs));
        }
        out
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
        let stuck = self.pulses.lock().unwrap().get(id).is_some_and(|p| p.stuck(Instant::now()));
        if stuck { State::Stuck } else { State::Working }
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
            let now = live.still();
            self.pulses.lock().unwrap().entry(id).or_default().see(now, Instant::now());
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

    #[test]
    fn one_that_waits_for_the_drive_and_goes_on_is_not_stuck() {
        let (mut p, start) = (Pulse::default(), Instant::now());
        let at = |s| start + Duration::from_secs(s);
        let t = |name: &str, runs| (name.to_string(), runs);
        for s in (0..60).step_by(5) {
            // Always waiting when it is looked at, but each time after another step.
            p.see(vec![t("1", s), t("2", s / 10)], at(s));
            assert!(!p.stuck(at(s)), "{s}");
        }
        p.see(vec![t("1", 100), t("2", 7)], at(60));
        p.see(vec![t("1", 101), t("2", 7)], at(74));
        assert!(!p.stuck(at(74)));
        p.see(vec![t("1", 102), t("2", 7)], at(75));
        assert!(p.stuck(at(75)), "one is enough, whatever the others do");
        p.see(vec![t("2", 8)], at(80));
        assert!(!p.stuck(at(80)), "it goes on");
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
