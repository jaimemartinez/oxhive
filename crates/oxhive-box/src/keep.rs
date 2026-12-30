//! Stays with a container while it runs: it keeps its log and writes how it ended. One process for
//! each, in a service of its own, so that the death of the module or of another one does not reach it.
//! It serves nothing and listens to nobody.

use crate::disk::write_atomic;
use crate::image::now;
use crate::proto::Ended;
use rustix::net::{RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, recvmsg};
use serde::{Deserialize, Serialize};
use std::fs::{File, OpenOptions};
use std::io::{IoSliceMut, Read, Write};
use std::os::unix::fs::{FileExt, OpenOptionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}};
use std::time::{Duration, Instant};

/// Two files at most: this one and the one before.
pub const LOG: u64 = 8 << 20;

#[derive(Debug, Serialize, Deserialize)]
pub struct Order {
    /// The program and what goes before each of its orders.
    pub runtime: PathBuf,
    pub root: PathBuf,
    pub name: String,
    /// `config.json` is here, and here goes what happens.
    pub cell: PathBuf,
    pub log: PathBuf,
    /// Where the kernel counts what the container uses.
    pub group: PathBuf,
    pub terminal: bool,
    /// Who its root is outside.
    pub owner: u32,
    /// The service it is for. Another one that arrives late with this order does nothing.
    pub unit: String,
    /// Nobody waits for it any more.
    #[serde(default)]
    pub over: bool,
    /// One that already runs, whose keeper died.
    #[serde(default)]
    pub adopt: Option<Alive>,
    /// The terminal of a system that is adopted comes in the standard input. Without it, nobody can read it any more.
    #[serde(default)]
    pub handed: bool,
}

/// A process that is not mistaken for another one with its number.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Alive {
    pub pid: u32,
    pub since: u64,
}

impl Alive {
    pub fn of(pid: u32) -> Option<Self> {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        // Its name may have anything, also parentheses.
        let rest: Vec<&str> = stat.rsplit_once(')')?.1.split_whitespace().collect();
        let gone = matches!(*rest.first()?, "Z" | "X");
        (!gone).then_some(Self { pid, since: rest.get(19)?.parse().ok()? })
    }

    pub fn is(&self) -> bool {
        Self::of(self.pid).as_ref() == Some(self)
    }
}

pub fn runtime(program: &Path, root: &Path, args: &[&str]) -> Command {
    let mut c = Command::new(program);
    c.env_clear().env("PATH", crate::run::PATH).current_dir("/").arg("--root").arg(root).arg("--systemd-cgroup").args(args).stdin(Stdio::null());
    c
}

/// The terminal that the runtime opened, given through its socket.
pub fn take_terminal(l: &UnixListener, limit: Duration) -> std::io::Result<File> {
    use rustix::event::{PollFd, PollFlags, poll};
    let time = rustix::time::Timespec { tv_sec: limit.as_secs() as i64, tv_nsec: 0 };
    let late = || std::io::Error::other("the terminal did not open");
    if poll(&mut [PollFd::new(l, PollFlags::IN)], Some(&time))? == 0 {
        return Err(late());
    }
    let s: UnixStream = l.accept()?.0;
    s.set_read_timeout(Some(limit))?;
    let mut space = [std::mem::MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
    let mut extra = RecvAncillaryBuffer::new(&mut space);
    recvmsg(&s, &mut [IoSliceMut::new(&mut [0; 256])], &mut extra, RecvFlags::CMSG_CLOEXEC)?;
    let fd = extra.drain().find_map(|m| if let RecvAncillaryMessage::ScmRights(mut f) = m { f.next() } else { None });
    let tty = fd.map(File::from).ok_or_else(late)?;
    if !crate::term::is_terminal(&tty) {
        return Err(std::io::Error::other("what the runtime gave is not a terminal"));
    }
    Ok(tty)
}

/// Another hold of the terminal that the process `keeper` reads, so that it does not go away with that process.
pub fn console_of(keeper: u32) -> Option<File> {
    use rustix::process::{Pid, PidfdFlags, PidfdGetfdFlags, pidfd_getfd, pidfd_open};
    let is = |e: &std::fs::DirEntry| std::fs::read_link(e.path()).is_ok_and(|l| l.to_string_lossy().ends_with("ptmx"));
    let number = std::fs::read_dir(format!("/proc/{keeper}/fd")).ok()?.flatten().find(is)?.file_name().to_str()?.parse().ok()?;
    let process = pidfd_open(Pid::from_raw(keeper as i32)?, PidfdFlags::empty()).ok()?;
    pidfd_getfd(&process, number, PidfdGetfdFlags::empty()).ok().map(File::from)
}

/// Bytes as they came, in two files that take turns. `base` is how many were in the ones that are gone,
/// so that whoever reads knows where they are.
pub struct Log {
    path: PathBuf,
    file: File,
    size: u64,
    most: u64,
}

pub fn older(log: &Path) -> PathBuf {
    log.with_extension("old")
}

impl Log {
    pub fn open(path: &Path, most: u64) -> std::io::Result<Self> {
        let file = OpenOptions::new().append(true).create(true).mode(0o600).open(path)?;
        Ok(Self { path: path.into(), size: file.metadata()?.len(), file, most })
    }

    pub fn write(&mut self, data: &[u8]) -> std::io::Result<()> {
        if self.size + data.len() as u64 > self.most {
            let base = base(&self.path) + std::fs::metadata(older(&self.path)).map_or(0, |m| m.len());
            std::fs::rename(&self.path, older(&self.path))?;
            write_atomic(&self.path.with_extension("base"), base.to_string().as_bytes())?;
            *self = Self::open(&self.path, self.most)?;
        }
        self.size += data.len() as u64;
        self.file.write_all(data)
    }
}

fn base(log: &Path) -> u64 {
    std::fs::read_to_string(log.with_extension("base")).ok().and_then(|t| t.trim().parse().ok()).unwrap_or(0)
}

/// From byte `after`, or the last part: what there is, where it ends, and whether some is gone.
pub fn read_log(log: &Path, after: Option<u64>, most: u64) -> std::io::Result<(Vec<u8>, u64, bool)> {
    let open = |p: PathBuf| File::open(p).ok();
    let (old, new) = (open(older(log)), open(log.into()));
    let len = |f: &Option<File>| f.as_ref().and_then(|f| f.metadata().ok()).map_or(0, |m| m.len());
    let (base, a, b) = (base(log), len(&old), len(&new));
    let end = base + a + b;
    let from = after.unwrap_or(end.saturating_sub(most)).min(end).max(base);
    // Whoever asks from a place that is not there any more, or that is still to come, starts again.
    let cut = after.is_some_and(|x| x < base || x > end);
    let mut out = vec![0; (end - from).min(most) as usize];
    let first = (a.saturating_sub(from - base) as usize).min(out.len());
    if let Some(f) = &old {
        f.read_exact_at(&mut out[..first], from - base)?;
    }
    if let Some(f) = &new {
        let at = (from - base + first as u64).saturating_sub(a);
        f.read_exact_at(&mut out[first..], at)?;
    }
    let next = from + out.len() as u64;
    Ok((out, next, cut))
}

/// Until there is no more to come: somebody always has a pipe of these open, so its end is not told by it.
fn follow(mut from: File, mut log: Log, over: &AtomicBool) {
    use rustix::event::{PollFd, PollFlags, poll};
    let mut buf = vec![0; 64 << 10];
    loop {
        let last = over.load(Ordering::Acquire);
        let time = rustix::time::Timespec { tv_sec: 0, tv_nsec: 100_000_000 };
        match poll(&mut [PollFd::new(&from, PollFlags::IN)], Some(&time)) {
            Ok(0) if last => return,
            Ok(0) | Err(rustix::io::Errno::INTR) => continue,
            _ => {}
        }
        match from.read(&mut buf) {
            // Nobody has the terminal open now, and that is not its end: a system lets go of it when it
            // starts and opens it again for each thing it says. Without us it could not, and it would
            // spend a second trying every time.
            Err(e) if e.raw_os_error() == Some(libc::EIO) && !last => std::thread::sleep(Duration::from_millis(50)),
            Ok(0) | Err(_) => return,
            // With the drive full, what cannot be kept is lost. The container goes on.
            Ok(n) => drop(log.write(&buf[..n])),
        }
    }
}

/// Whether the kernel ended something of the container because it had no memory left. The group goes
/// away with its last process, so it is looked at all the time and not when everything is over.
struct Short {
    file: File,
    last: Mutex<(u64, Option<Instant>)>,
}

impl Short {
    fn open(group: &Path) -> Option<Arc<Self>> {
        let s = Arc::new(Self { file: File::open(group.join("memory.events")).ok()?, last: Mutex::default() });
        s.last.lock().unwrap().0 = s.count()?;
        let t = s.clone();
        std::thread::spawn(move || {
            use rustix::event::{PollFd, PollFlags, poll};
            while t.look().is_some() {
                let _ = poll(&mut [PollFd::new(&t.file, PollFlags::PRI)], None);
            }
        });
        Some(s)
    }

    fn count(&self) -> Option<u64> {
        let mut b = [0; 1024];
        let n = self.file.read_at(&mut b, 0).ok()?;
        std::str::from_utf8(&b[..n]).ok()?.lines().find_map(|l| l.strip_prefix("oom_kill ")?.parse().ok())
    }

    fn look(&self) -> Option<()> {
        let mut last = self.last.lock().unwrap();
        let n = self.count()?;
        if n > last.0 {
            *last = (n, Some(Instant::now()));
        }
        Some(())
    }

    /// Just now: one from long ago is not why it ended.
    fn just_now(&self) -> bool {
        let _ = self.look();
        self.last.lock().unwrap().1.is_some_and(|t| t.elapsed() < Duration::from_secs(10))
    }
}

fn told(cell: &Path, name: &str, v: &impl Serialize) -> std::io::Result<()> {
    write_atomic(&cell.join(name), &serde_json::to_vec(v)?)
}

/// The whole process `oxhive-box keep`. The module starts what this one makes, once it has a network.
pub fn main(order: &Order, unit: &str) -> anyhow::Result<()> {
    if order.over || order.unit != unit {
        return Ok(());
    }
    // SAFETY: plain calls with numbers. What a container leaves behind becomes a child of ours.
    unsafe {
        libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0);
        libc::setsid();
    }
    let over = Arc::new(AtomicBool::new(false));
    if let Some(a) = &order.adopt {
        // First what it writes: with nothing to read, there is nobody in the place of the one that ended.
        let from = match adopted(order) {
            Ok(f) => f,
            Err(e) => return Ok(told(&order.cell, "keeper.fault", &format!("what it writes cannot be read: {e:#}"))?),
        };
        told(&order.cell, "keeper.json", &Alive::of(std::process::id()))?;
        let reader = from.map(|(from, log)| {
            let over = over.clone();
            std::thread::spawn(move || follow(from, log, &over))
        });
        let short = Short::open(&order.group);
        while a.is() {
            std::thread::sleep(Duration::from_millis(200));
        }
        // What it wrote last is still on its way.
        over.store(true, Ordering::Release);
        let _ = reader.map(|r| r.join());
        // It is a child of somebody else, who is the one that knows its code.
        return Ok(told(&order.cell, "ended.json", &Ended { at: now(), out_of_memory: short.is_some_and(|s| s.just_now()), ..Ended::default() })?);
    }
    told(&order.cell, "keeper.json", &Alive::of(std::process::id()))?;
    let (pid, reader) = match make(order, over.clone()) {
        Ok(x) => x,
        Err(e) => {
            let _ = runtime(&order.runtime, &order.root, &["delete", "--force", &order.name]).stdout(Stdio::null()).stderr(Stdio::null()).status();
            told(&order.cell, "ended.json", &Ended { at: now(), problem: Some(format!("{e:#}")), ..Ended::default() })?;
            return Ok(());
        }
    };
    let short = Short::open(&order.group);
    let mut status = 0;
    loop {
        // SAFETY: `status` is alive during the call.
        let got = unsafe { libc::waitpid(-1, &mut status, 0) };
        if got == pid as i32 || got == -1 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ECHILD) {
            break;
        }
    }
    let (code, signal) = (libc::WIFEXITED(status).then(|| libc::WEXITSTATUS(status)), libc::WIFSIGNALED(status).then(|| libc::WTERMSIG(status)));
    // Shells say 137 of the one that was ended in them.
    let out_of_memory = (signal == Some(libc::SIGKILL) || code == Some(128 + libc::SIGKILL)) && short.is_some_and(|s| s.just_now());
    let ended = Ended { at: now(), code, signal, out_of_memory, ..Ended::default() };
    // What it wrote last is still on its way.
    over.store(true, Ordering::Release);
    let _ = reader.join();
    told(&order.cell, "ended.json", &ended)?;
    Ok(())
}

/// Where one that already runs writes, or nothing if it is a system whose terminal is lost.
fn adopted(o: &Order) -> anyhow::Result<Option<(File, Log)>> {
    use std::os::fd::AsFd;
    let from = match (o.terminal, o.handed) {
        (true, true) => File::from(std::io::stdin().as_fd().try_clone_to_owned()?),
        (true, false) => return Ok(None),
        (false, _) => OpenOptions::new().read(true).write(true).open(o.cell.join("out"))?,
    };
    Ok(Some((from, Log::open(&o.log, LOG)?)))
}

fn make(o: &Order, over: Arc<AtomicBool>) -> anyhow::Result<(u32, std::thread::JoinHandle<()>)> {
    use anyhow::{Context, bail};
    let log = Log::open(&o.log, LOG)?;
    let (pid_file, socket, errors) = (o.cell.join("pid"), o.cell.join("tty"), o.cell.join("runtime.log"));
    let text = |p: &Path| p.to_string_lossy().into_owned();
    let (cell, pid_path, tty_path, errors_path) = (text(&o.cell), text(&pid_file), text(&socket), text(&errors));
    let mut args = vec!["--log", &errors_path, "create", "--bundle", &cell, "--pid-file", &pid_path];
    let mut listener = None;
    let mut out = None;
    if o.terminal {
        let _ = std::fs::remove_file(&socket);
        listener = Some(UnixListener::bind(&socket)?);
        args.extend(["--console-socket", &tty_path]);
    }
    args.push(&o.name);
    let mut c = runtime(&o.runtime, &o.root, &args);
    if o.terminal {
        c.stdout(Stdio::null()).stderr(Stdio::null());
    } else {
        // With a name, so that the container always has somebody to write to, even if this process dies.
        let fifo = o.cell.join("out");
        let _ = std::fs::remove_file(&fifo);
        rustix::fs::mknodat(rustix::fs::CWD, &fifo, rustix::fs::FileType::Fifo, rustix::fs::Mode::from_raw_mode(0o600), 0)?;
        let both = OpenOptions::new().read(true).write(true).open(&fifo)?;
        // Many images write their log in /dev/stderr, which opens this again: it has to be of the container.
        std::os::unix::fs::fchown(&both, Some(o.owner), Some(o.owner))?;
        c.stdout(both.try_clone()?).stderr(both.try_clone()?);
        out = Some(both);
    }
    let status = c.status().context("could not run the container runtime")?;
    if !status.success() {
        let said = std::fs::read_to_string(&errors).unwrap_or_default();
        bail!("{}", reason(&said));
    }
    if let Some(l) = listener {
        out = Some(take_terminal(&l, Duration::from_secs(10))?);
        let _ = std::fs::remove_file(&socket);
    }
    let pid: u32 = std::fs::read_to_string(&pid_file)?.trim().parse()?;
    let alive = Alive::of(pid).context("the container ended before it started")?;
    let from = out.context("no output")?;
    let reader = std::thread::spawn(move || follow(from, log, &over));
    told(&o.cell, "made.json", &alive)?;
    Ok((pid, reader))
}

/// The last error of the runtime, without its own way of telling it.
pub fn reason(log: &str) -> String {
    let field = |l: &str, k: &str| l.split_once(&format!("{k}=\"")).and_then(|(_, r)| r.rsplit_once('"')).map(|(m, _)| m.replace("\\\"", "\""));
    let last = log.lines().rfind(|l| l.contains("level=error") || l.contains("level=fatal")).or(log.lines().last()).unwrap_or_default();
    let m = field(last, "msg").unwrap_or_else(|| last.to_string());
    let m = m.rsplit("container init: ").next().unwrap_or(&m).to_string();
    if m.is_empty() { "the runtime gave no reason".into() } else { m.chars().take(500).collect() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_log_that_never_ends_takes_two_files() {
        let dir = std::env::temp_dir().join(format!("oxhive-box-log-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("log");
        let mut l = Log::open(&path, 100).unwrap();
        let all: Vec<u8> = (0..1000u32).map(|i| b'a' + (i % 26) as u8).collect();
        for p in all.chunks(30) {
            l.write(p).unwrap();
            assert!(std::fs::metadata(&path).unwrap().len() <= 100);
        }
        let (out, next, cut) = read_log(&path, None, 1000).unwrap();
        assert_eq!((next, cut), (1000, false));
        assert!(out.len() >= 100 && all.ends_with(&out));
        // Every place that is still there can be asked for, across the two files.
        for from in (1000 - out.len())..=1000 {
            assert_eq!(read_log(&path, Some(from as u64), 1000).unwrap(), (all[from..].to_vec(), 1000, false));
        }
        let (some, next, cut) = read_log(&path, Some(0), 7).unwrap();
        assert!(cut && some.len() == 7 && all[next as usize - 7..].starts_with(&some));
        assert!(read_log(&path, Some(5000), 10).unwrap().2);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_reason_is_the_last_error() {
        let log = "time=\"x\" level=warning msg=\"a\"\ntime=\"x\" level=error msg=\"runc create failed: unable to start container process: error during container init: exec: \\\"/no\\\": no such file\"\n";
        assert_eq!(reason(log), "exec: \"/no\": no such file");
        assert_eq!(reason(""), "the runtime gave no reason");
    }

    #[test]
    fn a_process_is_not_another_with_its_number() {
        let me = Alive::of(std::process::id()).unwrap();
        assert!(me.is());
        assert!(!Alive { since: me.since + 1, ..me }.is());
    }
}
