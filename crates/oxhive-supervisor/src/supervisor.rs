use crate::backoff::{Backoff, jitter};
use crate::config::{Config, HealthUrl, Module, Policy};
use crate::{http, logs::ModuleLog, note, progress};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::sleep;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    /// Started, not yet answering healthz.
    Starting,
    Running,
    /// Waiting to restart it.
    Backoff,
    /// Keeps failing: retried once in a while.
    Failed,
    Stopping,
    Stopped,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ModuleStatus {
    pub name: String,
    pub state: State,
    pub pid: Option<u32>,
    /// Last healthz check; null if there is none or it has not run yet.
    pub healthy: Option<bool>,
    /// Its last good answer (Unix seconds), or its start, if it does not answer but is seen to work.
    #[serde(default)]
    pub silent_since: Option<u64>,
    /// With the above: one of its threads waits for a drive, so it could not end and is not restarted.
    #[serde(default)]
    pub waits_for_drive: bool,
    /// Starts after the first one.
    pub restarts: u64,
    /// Failures since the last healthy period.
    pub failures: u32,
    /// Time of the last state change (Unix seconds).
    pub since: u64,
    /// Next attempt (Unix seconds).
    pub retry_at: Option<u64>,
    /// How the previous process ended or why it could not be started.
    pub last_exit: Option<String>,
}

/// Percentage of the time in which nothing at all could go on.
const STARVED: f64 = 10.0;

type Shared = Arc<Mutex<ModuleStatus>>;

fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

fn update(s: &Shared, f: impl FnOnce(&mut ModuleStatus)) {
    let mut s = s.lock().unwrap_or_else(|e| e.into_inner());
    let before = s.state;
    f(&mut s);
    if s.state != before {
        s.since = unix_now();
    }
}

#[derive(Clone)]
pub struct StatusReader(Arc<[Shared]>);

impl StatusReader {
    pub fn get(&self) -> Vec<ModuleStatus> {
        self.0.iter().map(|s| s.lock().unwrap_or_else(|e| e.into_inner()).clone()).collect()
    }
}

/// Set of running modules, each with its own task and no shared state.
pub struct Supervisor {
    status: StatusReader,
    stop: watch::Sender<bool>,
    tasks: Vec<JoinHandle<()>>,
    stop_grace: Duration,
}

struct Job {
    module: Module,
    policy: Policy,
    data: PathBuf,
    log: ModuleLog,
    status: Shared,
}

impl Supervisor {
    /// Starts the modules. `data` is the common data folder; logs go in `data/logs`.
    pub fn start(cfg: Config, data: &Path) -> Result<Self> {
        cfg.validate()?;
        let data = std::path::absolute(data)?;
        let logs = data.join("logs");
        std::fs::create_dir_all(&logs).with_context(|| format!("cannot create {}", logs.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&logs, std::fs::Permissions::from_mode(0o700))?;
        }
        let (stop, stopped) = watch::channel(false);
        let stop_grace = cfg.policy.stop_grace();
        let (mut status, mut tasks) = (Vec::new(), Vec::new());
        for module in cfg.modules {
            let shared = Arc::new(Mutex::new(ModuleStatus {
                name: module.name.clone(),
                state: State::Starting,
                pid: None,
                healthy: None,
                silent_since: None,
                waits_for_drive: false,
                restarts: 0,
                failures: 0,
                since: unix_now(),
                retry_at: None,
                last_exit: None,
            }));
            status.push(shared.clone());
            let log = ModuleLog::new(&logs, &module.name, cfg.log.clone());
            let job = Arc::new(Job { module, policy: cfg.policy.clone(), data: data.clone(), log, status: shared });
            tasks.push(tokio::spawn(guard(job, stopped.clone())));
        }
        Ok(Self { status: StatusReader(status.into()), stop, tasks, stop_grace })
    }

    pub fn status(&self) -> StatusReader {
        self.status.clone()
    }

    /// Closes all modules at once. Always finishes, even if one cannot be killed.
    pub async fn shutdown(self) {
        let _ = self.stop.send(true);
        let deadline = tokio::time::Instant::now() + self.stop_grace + Duration::from_secs(5);
        for mut t in self.tasks {
            if tokio::time::timeout_at(deadline, &mut t).await.is_err() {
                t.abort();
            }
        }
    }
}

/// A bug while watching a module must not leave it unwatched either.
async fn guard(job: Arc<Job>, stop: watch::Receiver<bool>) {
    while let Err(e) = tokio::spawn(job.clone().supervise(stop.clone())).await {
        note(format_args!("[{}] internal supervisor failure: {e}", job.module.name));
        sleep(Duration::from_secs(1)).await;
    }
}

async fn stopped(stop: &mut watch::Receiver<bool>) {
    // If the sender disappears, it is also time to stop.
    let _ = stop.wait_for(|s| *s).await;
}

/// Gives up the priority of the supervisor, if it has any: no privilege is needed for that. What
/// this process starts, such as the machines, begins without it too.
#[cfg(unix)]
fn without_priority() -> std::io::Result<()> {
    // SAFETY: it has no memory to look after. 0 is this process.
    unsafe {
        if libc::getpriority(libc::PRIO_PROCESS as _, 0) < 0 {
            libc::setpriority(libc::PRIO_PROCESS as _, 0, 0);
        }
    }
    Ok(())
}

impl Job {
    async fn supervise(self: Arc<Self>, mut stop: watch::Receiver<bool>) {
        let name = &self.module.name;
        let mut backoff = Backoff::default();
        let mut first = true;
        while !*stop.borrow() {
            update(&self.status, |s| {
                s.state = State::Starting;
                (s.healthy, s.retry_at) = (None, None);
                s.restarts += u64::from(!first);
            });
            first = false;

            // In a separate thread: a slow disk or antivirus does not hold up the others.
            let job = self.clone();
            let launched = tokio::task::spawn_blocking(move || job.launch()).await;
            let reason = match launched {
                Ok(Ok(mut child)) => {
                    let pid = child.id();
                    update(&self.status, |s| s.pid = pid);
                    note(format_args!("[{name}] running (PID {})", pid.unwrap_or_default()));
                    let reason = self.watch(&mut child, &mut backoff, &mut stop).await;
                    update(&self.status, |s| (s.pid, s.healthy, s.silent_since, s.waits_for_drive) = (None, None, None, false));
                    reason
                }
                Ok(Err(e)) => format!("could not start:{e:#}"),
                Err(e) => format!("could not start:{e}"),
            };
            note(format_args!("[{name}] {reason}"));
            update(&self.status, |s| s.last_exit = Some(reason));
            if *stop.borrow() {
                break;
            }

            let retry = backoff.failure(&self.policy, Instant::now(), jitter());
            update(&self.status, |s| {
                s.state = if retry.failed { State::Failed } else { State::Backoff };
                s.failures = backoff.streak();
                s.retry_at = Some(unix_now() + retry.delay.as_secs_f64().ceil() as u64);
            });
            note(format_args!("[{name}] retrying in {:.1} s", retry.delay.as_secs_f64()));
            tokio::select! {
                _ = sleep(retry.delay) => {}
                _ = stopped(&mut stop) => {}
            }
        }
        update(&self.status, |s| {
            s.state = State::Stopped;
            s.retry_at = None;
        });
    }

    fn launch(&self) -> Result<Child> {
        if let Err(e) = self.log.rotate_if_needed() {
            note(format_args!("[{}] could not rotate the log: {e}", self.module.name));
        }
        // Without a log it starts just the same, and what it says goes where our own notices go.
        let outs = self.log.open().and_then(|f| Ok((f.try_clone()?.into(), f.into())));
        let (out, err): (Stdio, Stdio) = outs.unwrap_or_else(|e| {
            note(format_args!("[{}] cannot open its log: {e}", self.module.name));
            (Stdio::inherit(), Stdio::inherit())
        });
        let mut cmd = Command::new(&self.module.command);
        cmd.args(&self.module.args)
            .arg("--supervised")
            .env("OXHIVE_DATA", &self.data)
            .envs(&self.module.env)
            .stdin(Stdio::piped())
            .stdout(out)
            .stderr(err)
            .kill_on_drop(false);
        // Its own group: Ctrl-C from the terminal only reaches the supervisor, which closes cleanly.
        #[cfg(windows)]
        cmd.creation_flags(0x0800_0000 | 0x0000_0200); // CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP
        #[cfg(unix)]
        cmd.process_group(0);
        #[cfg(unix)]
        if !self.module.goes_first() {
            // SAFETY: only two system calls, between `fork` and `exec`.
            unsafe { cmd.pre_exec(without_priority) };
        }
        #[cfg(target_os = "linux")]
        if self.module.goes_first() {
            return self.launch_first(cmd);
        }
        Ok(cmd.spawn()?)
    }

    /// Without a group of its own it starts all the same, and shares the processor with the rest of Oxhive.
    #[cfg(target_os = "linux")]
    fn launch_first(&self, mut cmd: Command) -> Result<Child> {
        let shares = |why: &str| note(format_args!("[{}] shares the processor with the rest of Oxhive: {why}", self.module.name));
        let seat = crate::first::seat().unwrap_or_else(|e| {
            shares(&format!("its control group could not be made: {e}"));
            None
        });
        let Some(seat) = seat else { return Ok(cmd.spawn()?) };
        // SAFETY: only one system call, between `fork` and `exec`.
        unsafe {
            cmd.pre_exec(move || {
                crate::first::sit(&seat);
                Ok(())
            })
        };
        let child = cmd.spawn()?;
        // One that has already ended says nothing.
        if child.id().is_some_and(|p| Path::new(&format!("/proc/{p}/cgroup")).exists() && !crate::first::holds(p)) {
            shares("the system did not let it into its control group");
        }
        Ok(child)
    }

    /// Watches the process until it ends, by itself or because we stop it.
    async fn watch(self: &Arc<Self>, child: &mut Child, backoff: &mut Backoff, stop: &mut watch::Receiver<bool>) -> String {
        // `Child::wait` would close stdin, which for the module is the order to stop.
        let (stdin, pid) = (child.stdin.take(), child.id());
        let hung = tokio::select! {
            r = child.wait() => return ended(r),
            _ = stopped(stop) => None,
            why = self.health(pid, backoff) => Some(why),
            _ = self.rotate() => unreachable!("rotation never ends"),
        };
        update(&self.status, |s| s.state = State::Stopping);
        let how = terminate(child, stdin, self.policy.stop_grace()).await;
        match hung {
            Some(why) => format!("hung ({why}); {how}"),
            None => how,
        }
    }

    async fn rotate(self: &Arc<Self>) {
        let mut warned = false;
        loop {
            sleep(Duration::from_secs(1)).await;
            let job = self.clone();
            let Ok(r) = tokio::task::spawn_blocking(move || {
                let _ = job.log.mark();
                job.log.rotate_if_needed()
            }).await else { continue };
            if let Err(e) = &r && !warned {
                note(format_args!("[{}] could not rotate the log: {e}", self.module.name));
            }
            warned = r.is_err();
        }
    }

    /// Only returns if the module is hung.
    async fn health(&self, pid: Option<u32>, backoff: &mut Backoff) -> String {
        let p = &self.policy;
        let reset_after = Duration::from_secs_f64(p.reset_after_secs);
        let Some(HealthUrl { addr, path }) = &self.module.health_url else {
            update(&self.status, |s| s.state = State::Running);
            sleep(reset_after).await;
            self.forget(backoff);
            return std::future::pending().await;
        };
        let interval = Duration::from_secs_f64(p.health_interval_secs);
        let started = Instant::now();
        let (mut answered, mut failures, mut good_since) = (false, 0, None);
        let mut starving: Option<Instant> = None;
        let (mut heard, mut heard_at, mut before) = (started, unix_now(), None);
        loop {
            // Checked more often at startup, to know soon that it is ready.
            sleep(if answered { interval } else { interval.min(Duration::from_millis(500)) }).await;
            match http::fetch(*addr, path, false, Duration::from_secs_f64(p.health_timeout_secs)).await {
                Ok(_) => {
                    (answered, failures, before) = (true, 0, None);
                    (heard, heard_at) = (Instant::now(), unix_now());
                    if let Some(since) = starving.take() {
                        note(format_args!("[{}] answers again after {:.0} s", self.module.name, since.elapsed().as_secs_f64()));
                    }
                    update(&self.status, |s| (s.state, s.healthy, s.silent_since, s.waits_for_drive) = (State::Running, Some(true), None, false));
                    if good_since.get_or_insert_with(Instant::now).elapsed() >= reset_after {
                        self.forget(backoff);
                    }
                }
                Err(e) => {
                    good_since = None;
                    update(&self.status, |s| s.healthy = Some(false));
                    if starved(&p.pressure) {
                        let since = *starving.get_or_insert_with(|| {
                            note(format_args!("[{}] does not answer ({e:#}), and nothing on the server could go on for {STARVED} % of the last 10 s or more, for lack of memory: it is given up to {:.0} s before it is taken for hung", self.module.name, p.starved_secs));
                            Instant::now()
                        });
                        if since.elapsed().as_secs_f64() < p.starved_secs {
                            continue;
                        }
                    }
                    if answered || started.elapsed().as_secs_f64() > p.start_grace_secs {
                        failures += 1;
                        // Asked by another thread: this one is of all of them.
                        let now = tokio::task::spawn_blocking(move || pid.and_then(progress::of)).await.unwrap_or_default();
                        let works = now.zip(before).is_some_and(|(n, b)| n.since(&b));
                        before = now;
                        if failures < p.health_failures {
                            continue;
                        }
                        let silent = heard.elapsed().as_secs_f64();
                        let waits = now.is_some_and(|n| n.waits);
                        if !works || self.module.goes_first() {
                            return format!("healthz: {e:#}");
                        }
                        if silent >= p.slow_secs && !waits {
                            return format!("it was working, but it has not answered for {silent:.0} s; healthz: {e:#}");
                        }
                        if failures == p.health_failures {
                            note(format_args!("[{}] slow: it has not answered for {silent:.0} s, but it is working", self.module.name));
                        }
                        update(&self.status, |s| (s.silent_since, s.waits_for_drive) = (Some(heard_at), waits));
                    }
                }
            }
        }
    }

    fn forget(&self, backoff: &mut Backoff) {
        backoff.reset();
        update(&self.status, |s| s.failures = 0);
    }
}

/// Whether everything on the server has been stopped for a good part of the last 10 seconds, waiting for memory.
/// Killing a module then frees next to nothing, and the new one has to read its whole program again.
fn starved(pressure: &Path) -> bool {
    std::fs::read_to_string(pressure).ok().and_then(|t| stopped_for(&t)).is_some_and(|percent| percent >= STARVED)
}

fn stopped_for(pressure: &str) -> Option<f64> {
    pressure.lines().find_map(|l| l.strip_prefix("full avg10="))?.split(' ').next()?.parse().ok()
}

fn ended(r: std::io::Result<std::process::ExitStatus>) -> String {
    match r {
        Ok(s) => format!("exited by itself ({s})"),
        Err(e) => format!("could not watch the process: {e}"),
    }
}

/// Asks it to close and, after the grace period, kills only that process: its children (QEMU) must go on.
/// Does not return while it is alive, so that a second copy is never started.
async fn terminate(child: &mut Child, stdin: Option<ChildStdin>, grace: Duration) -> String {
    drop(stdin);
    if let Ok(r) = tokio::time::timeout(grace, child.wait()).await {
        return match r {
            Ok(s) => format!("clean shutdown ({s})"),
            Err(e) => format!("could not watch the process: {e}"),
        };
    }
    let killed = child.start_kill();
    let _ = child.wait().await;
    match killed {
        Ok(()) => "did not close in time; process killed".into(),
        Err(e) => format!("did not close in time and killing it failed: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_how_long_nothing_could_go_on() {
        let text = |full| format!("some avg10=91.20 avg60=4.98 avg300=2.04 total=9\nfull avg10={full} avg60=1.00 avg300=0.10 total=7\n");
        assert_eq!(stopped_for(&text("37.51")), Some(37.51));
        for other in ["", "some avg10=91.20 avg60=4.98 avg300=2.04 total=9\n", &text("much")] {
            assert_eq!(stopped_for(other), None, "{other}");
        }
        assert!(!starved(Path::new("/nowhere/memory")), "a kernel that does not say it");
    }
}
