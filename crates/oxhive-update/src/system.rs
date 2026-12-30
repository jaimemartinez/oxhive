//! The real node: dpkg, systemd and the supervisor.

use crate::engine::{Done, Host};
use crate::package::{Kept, NAME, installed, tool, tool_with};
use crate::proto::{Job, Machine, Release};
use rustix::process::{Pid, PidfdFlags, Signal, pidfd_open, pidfd_send_signal};
use serde::Deserialize;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const PROGRAMS: &str = "/usr/lib/oxhive/";
/// Of their own, with root. They come first: the modules use them.
const UNITS: [&str; 12] = ["oxhive-node", "oxhive-mirror", "oxhive-seal", "oxhive-keeper", "oxhive-devices", "oxhive-shares", "oxhive-volumes", "oxhive-store", "oxhive-folders", "oxhive-box", "oxhive-net", "oxhive-front"];
/// Its socket starts it when somebody asks, and it ends by itself.
const ON_DEMAND: &str = "oxhive-devices";
const SUPERVISOR: &str = "oxhive";
/// Told to the scripts of the package: whoever restarts here is us.
pub const GUIDED: (&str, &str) = ("OXHIVE_GUIDED_UPDATE", "1");
const TO_WORK: Duration = Duration::from_secs(120);
const STEADY: Duration = Duration::from_secs(5);
const SETTLE: Duration = Duration::from_secs(20);

#[derive(Clone, Debug, Deserialize)]
struct Module {
    name: String,
    state: String,
    pid: Option<u32>,
    healthy: Option<bool>,
    restarts: u64,
}

impl Module {
    fn works(&self) -> bool {
        self.state == "running" && self.healthy != Some(false) && self.pid.is_some()
    }
}

pub struct System {
    pub kept: Kept,
    pub supervisor: SocketAddr,
    pub uid: u32,
    /// What the page sees.
    pub seen: Arc<Mutex<Job>>,
}

pub fn read_job(dir: &Path) -> Result<Job, String> {
    match fs::read(dir.join("state.json")) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| format!("what was being done is written in a way that is not understood: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Job::default()),
        Err(e) => Err(e.to_string()),
    }
}

/// The program of a process, and whether its file is still the installed one.
fn program(pid: u32) -> Option<(PathBuf, bool)> {
    let exe = fs::read_link(format!("/proc/{pid}/exe")).ok()?;
    let name = exe.to_str()?;
    Some(match name.strip_suffix(" (deleted)") {
        Some(n) => (n.into(), false),
        None => (name.into(), true),
    })
}

fn is_current(pid: u32) -> bool {
    // One of somebody else does not change with the package.
    program(pid).is_some_and(|(exe, current)| current || !exe.starts_with(PROGRAMS))
}

fn unit(name: &str) -> (bool, Option<u32>) {
    let out = tool("systemctl", &["show", "-p", "ActiveState,MainPID", &format!("{name}.service")]).unwrap_or_default();
    let get = |k: &str| out.lines().find_map(|l| l.strip_prefix(k)?.strip_prefix('=')).unwrap_or_default().to_string();
    (get("ActiveState") == "active", get("MainPID").parse().ok().filter(|p| *p != 0))
}

/// Whether it failed, or falls and is started again all the time: its unit never gives it up, so systemd does not call that failed.
fn is_down(shown: &str) -> bool {
    shown.lines().any(|l| l == "ActiveState=failed" || l.starts_with("SubState=auto-restart"))
}

/// Or it runs now, but it is not a minute since it was started again after falling. `up` is how long the node has been on.
fn fell_now(shown: &str, up: Duration) -> bool {
    let get = |k: &str| shown.lines().find_map(|l| l.strip_prefix(k)?.strip_prefix('=')?.parse::<u64>().ok()).unwrap_or(0);
    is_down(shown) || get("NRestarts") > 0 && up.saturating_sub(Duration::from_micros(get("ExecMainStartTimestampMonotonic"))) < Duration::from_secs(60)
}

fn look(name: &str) -> String {
    tool("systemctl", &["show", "-p", "ActiveState,SubState,NRestarts,ExecMainStartTimestampMonotonic", &format!("{name}.service")]).unwrap_or_default()
}

/// Until it is so for a while without a break.
fn wait(limit: Duration, steady: Duration, mut good: impl FnMut() -> Result<(), String>) -> Done {
    let (start, mut since) = (Instant::now(), None);
    loop {
        match good() {
            Ok(()) if since.get_or_insert_with(Instant::now).elapsed() >= steady => return Ok(()),
            Ok(()) => {}
            Err(e) if start.elapsed() > limit => return Err(e),
            Err(_) => since = None,
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

impl System {
    fn modules(&self) -> Result<Vec<Module>, String> {
        #[derive(Deserialize)]
        struct All {
            modules: Vec<Module>,
        }
        let ask = || {
            let limit = Some(Duration::from_secs(3));
            let mut s = TcpStream::connect_timeout(&self.supervisor, Duration::from_secs(3))?;
            s.set_read_timeout(limit)?;
            s.set_write_timeout(limit)?;
            s.write_all(b"GET /status HTTP/1.0\r\nHost: localhost\r\nConnection: close\r\n\r\n")?;
            let mut out = String::new();
            s.take(1 << 20).read_to_string(&mut out)?;
            std::io::Result::Ok(out)
        };
        let out = ask().map_err(|e| format!("the supervisor does not answer: {e}"))?;
        let (_, body) = out.split_once("\r\n\r\n").ok_or("the supervisor did not answer whole")?;
        Ok(serde_json::from_str::<All>(body).map_err(|e| format!("the answer of the supervisor is not understood: {e}"))?.modules)
    }

    fn module(&self, name: &str) -> Result<Module, String> {
        self.modules()?.into_iter().find(|m| m.name == name).ok_or_else(|| "the supervisor does not have it".into())
    }

    /// As with Ctrl-C, which all of them take as closing well. The supervisor starts it again.
    fn close(&self, pid: u32) -> Done {
        use std::os::unix::fs::MetadataExt;
        let raw = Pid::from_raw(pid as i32).ok_or("a process without a number")?;
        // First hold it, then look: its number could have gone to another one.
        let Ok(held) = pidfd_open(raw, PidfdFlags::empty()) else { return Ok(()) };
        let ours = program(pid).is_some_and(|(exe, _)| exe.starts_with(PROGRAMS)) && fs::metadata(format!("/proc/{pid}")).is_ok_and(|m| m.uid() == self.uid);
        if !ours {
            return Err(format!("process {pid} is not a module of Oxhive"));
        }
        pidfd_send_signal(held, Signal::INT).map_err(|e| e.to_string())
    }

    fn settled(&self, broken: &[String]) -> Result<Vec<(String, u64)>, String> {
        for u in UNITS {
            if !broken.iter().any(|b| b == u) && is_down(&look(u)) {
                return Err(format!("{u} stopped"));
            }
        }
        let all = self.modules()?;
        match all.iter().find(|m| !broken.contains(&m.name) && !(m.works() && m.pid.is_some_and(is_current))) {
            Some(m) => Err(format!("{} is {}", m.name, if m.state == "running" { "not healthy" } else { &m.state })),
            None => Ok(all.into_iter().map(|m| (m.name, m.restarts)).collect()),
        }
    }
}

/// The lock that apt takes, so that nobody else installs meanwhile.
fn lock() -> Result<File, String> {
    use rustix::fs::{FlockOperation, fcntl_lock};
    let f = File::options().read(true).write(true).create(true).truncate(false).open("/var/lib/dpkg/lock-frontend").map_err(|e| e.to_string())?;
    let start = Instant::now();
    while let Err(e) = fcntl_lock(&f, FlockOperation::NonBlockingLockExclusive) {
        if start.elapsed() > Duration::from_secs(300) {
            return Err(format!("something else is installing packages on this node: {e}"));
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    Ok(f)
}

/// Whether it could be installed, without touching anything.
pub fn rehearse(file: &Path) -> Done {
    let audit = tool("dpkg", &["--audit"])?;
    if !audit.trim().is_empty() {
        return Err(format!("the packages of this node are halfway through something else: {}", audit.lines().next().unwrap_or_default()));
    }
    // Twice what it takes: both versions are there for a moment.
    let size: u64 = tool("dpkg-deb", &["--field", file.to_str().ok_or("a strange name")?, "Installed-Size"])?.trim().parse().unwrap_or(200 << 10);
    let free = rustix::fs::statvfs("/usr").map_err(|e| e.to_string())?;
    if (free.f_bavail * free.f_frsize) >> 10 < 2 * size + (100 << 10) {
        return Err(format!("there is not enough space on the drive of the system: it needs {} MiB", ((2 * size) >> 10) + 100));
    }
    let _lock = lock()?;
    tool_with("dpkg", &["--no-act", "--force-downgrade", "-i", file.to_str().ok_or("a strange name")?], &[("DPKG_FRONTEND_LOCKED", "1")]).map(drop)
        .map_err(|e| format!("this system does not have what it needs: {e}"))
}

impl Host for System {
    fn save(&mut self, job: &Job) -> Done {
        let (part, whole) = (self.kept.0.join("state.part"), self.kept.0.join("state.json"));
        let write = || {
            let mut f = File::create(&part)?;
            f.write_all(&serde_json::to_vec_pretty(job)?)?;
            f.sync_all()?;
            fs::rename(&part, &whole)?;
            File::open(&self.kept.0)?.sync_all()
        };
        *self.seen.lock().unwrap_or_else(|e| e.into_inner()) = job.clone();
        write().map_err(|e| format!("could not write down the update: {e}"))
    }

    fn now(&self) -> u64 {
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
    }

    fn install(&mut self, r: &Release) -> Done {
        let file = self.kept.get(r).ok_or_else(|| format!("the package of version {} is not there or is damaged", r.version))?;
        let _lock = lock()?;
        let env = [GUIDED, ("DPKG_FRONTEND_LOCKED", "1")];
        crate::package::reads_store(r)?;
        println!("Installing {}", r.version);
        let force = "--force-confold,confdef,downgrade";
        tool_with("dpkg", &[force, "-i", file.to_str().ok_or("a strange name")?], &env)?;
        // What dpkg did not flush would be of two versions after a power cut.
        rustix::fs::sync();
        match installed() {
            Some(i) if i == *r => tool("dpkg", &["--verify", NAME]).map(drop),
            i => Err(format!("dpkg ended well, but what is installed is {}", i.map_or("nothing".into(), |i| i.version))),
        }
    }

    fn ready(&mut self) -> Done {
        crate::package::data_there()
    }

    fn fits(&mut self, r: &Release) -> Done {
        crate::package::reads_store(r)
    }

    fn services(&mut self) -> Result<Vec<String>, String> {
        let mut out: Vec<String> = UNITS.into_iter().filter(|u| unit(u).0).map(String::from).collect();
        if !unit(SUPERVISOR).0 {
            // What was stopped stays stopped.
            return Ok(out);
        }
        // After a start of the node it takes a while.
        let mut all = vec![];
        wait(TO_WORK, Duration::ZERO, || { all = self.modules()?; Ok(()) })?;
        // The one that has the machines, once the others are known to work.
        all.sort_by_key(|m| m.name == "vm");
        out.extend(all.into_iter().map(|m| m.name));
        out.push(SUPERVISOR.into());
        Ok(out)
    }

    fn broken(&mut self) -> Vec<String> {
        let now = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
        let up = Duration::new(now.tv_sec as u64, now.tv_nsec as u32);
        let mut out: Vec<String> = UNITS.into_iter().filter(|u| fell_now(&look(u), up)).map(String::from).collect();
        match self.modules() {
            Ok(all) => out.extend(all.into_iter().filter(|m| !m.works()).map(|m| m.name)),
            Err(_) => out.push(SUPERVISOR.into()),
        }
        out
    }

    fn change(&mut self, name: &str, any: bool) -> Done {
        println!("Changing {name}");
        if name == SUPERVISOR || UNITS.contains(&name) {
            if name != SUPERVISOR && tool("systemctl", &["show", "-p", "LoadState", "--value", &format!("{name}.service")])?.trim() == "not-found" {
                // An older version came back that does not have it. Its package should have stopped it already.
                let _ = tool("systemctl", &["stop", &format!("{name}.service")]);
                return if unit(name).0 { Err("it is not in this version, and it goes on running".into()) } else { Ok(()) };
            }
            if !unit(name).1.is_some_and(is_current) {
                let service = format!("{name}.service");
                // This one can change without cutting what is open. The units of before did not know how.
                if name != "oxhive-front" || tool("systemctl", &["reload", &service]).is_err() {
                    tool("systemctl", &["restart", &service])?;
                }
            }
            let any = any && name != SUPERVISOR;
            return wait(if any { Duration::from_secs(15) } else { TO_WORK }, STEADY, || match unit(name) {
                (true, Some(pid)) if is_current(pid) => if name == SUPERVISOR { self.modules().map(drop) } else { Ok(()) },
                (false, None) if name == ON_DEMAND && tool("systemctl", &["is-failed", "--quiet", &format!("{name}.service")]).is_err() => Ok(()),
                _ => Err("it does not stay running".into()),
            }).or_else(|e| if any { Ok(()) } else { Err(e) });
        }
        let m = self.module(name)?;
        if let Some(pid) = m.pid.filter(|p| !is_current(*p)) {
            self.close(pid)?;
        } else if !any && ["failed", "backoff"].contains(&m.state.as_str()) {
            // It failed with the other version, and it would wait up to five minutes to try this one.
            tool("systemctl", &["restart", &format!("{SUPERVISOR}.service")])?;
        }
        wait(if any { Duration::from_secs(15) } else { TO_WORK }, STEADY, || {
            let m = self.module(name)?;
            if m.pid.is_some_and(is_current) && m.works() { Ok(()) } else { Err(if m.state == "running" { "it does not answer that it is healthy".into() } else { format!("it is {}", m.state) }) }
        }).or_else(|e| if any { Ok(()) } else { Err(e) })
    }

    fn settle(&mut self, broken: &[String]) -> Done {
        if !unit(SUPERVISOR).0 {
            return Ok(());
        }
        let mut before = None;
        wait(TO_WORK, SETTLE, || {
            let now = self.settled(broken)?;
            let quiet = before.as_ref().is_none_or(|b| *b == now);
            before = Some(now);
            if quiet { Ok(()) } else { Err("the modules keep restarting".into()) }
        })
    }

    fn machines(&mut self) -> Vec<Machine> {
        use std::os::unix::fs::MetadataExt;
        fs::read_dir("/proc").into_iter().flatten().flatten().filter_map(|e| {
            let pid: u32 = e.file_name().to_str()?.parse().ok()?;
            let dir = e.path();
            if fs::metadata(&dir).ok()?.uid() != self.uid || !fs::read_to_string(dir.join("comm")).ok()?.starts_with("qemu-system") {
                return None;
            }
            let args = fs::read(dir.join("cmdline")).ok()?;
            let args: Vec<_> = args.split(|b| *b == 0).map(String::from_utf8_lossy).collect();
            // Without the images that are only being looked at.
            let name = args.iter().position(|a| a == "-name").and_then(|n| args.get(n + 1))?.split(',').next()?.trim_start_matches("guest=").to_string();
            let stat = fs::read_to_string(dir.join("stat")).ok()?;
            let since = stat.rsplit_once(')')?.1.split_whitespace().nth(19)?.parse().ok()?;
            Some(Machine { pid, since, name })
        }).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_that_falls_all_the_time_is_down() {
        for (shown, so) in [
            ("ActiveState=failed\nSubState=failed\n", true),
            ("ActiveState=activating\nSubState=auto-restart\n", true),
            ("ActiveState=activating\nSubState=auto-restart-queued\n", true),
            ("ActiveState=active\nSubState=running\n", false),
            ("ActiveState=activating\nSubState=start\n", false),
            // Stopped by somebody, or not in this node.
            ("ActiveState=inactive\nSubState=dead\n", false),
        ] {
            assert_eq!(is_down(shown), so, "{shown}");
        }
        let up = Duration::from_secs(1000);
        for (restarts, started, so) in [(3, 990, true), (3, 900, false), (0, 990, false)] {
            assert_eq!(fell_now(&format!("NRestarts={restarts}\nExecMainStartTimestampMonotonic={started}000000\nActiveState=active\nSubState=running\n"), up), so);
        }
    }
}
