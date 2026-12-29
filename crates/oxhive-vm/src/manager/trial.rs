//! Test restores: a backup is restored to a hidden machine without network, which is started
//! and watched from outside, and always deleted.
//!
//! Without an agent in the guest, all that can be known is that a system took control of the
//! processor and went on using its disks without restarting. That is called "started": it does
//! not say that its services work, so the last screen is kept for a person to look at. If the
//! guest has an agent, it is asked how its start went; what it says only adds detail.

use super::backup::{AT_REST, Busy, Helper, Job, blocking, is_good};
use super::template::RESERVE;
use super::*;
use crate::agent::{self, Connection, Line, Services};
use crate::tasks::{Tasks, now};
use std::sync::atomic::Ordering;

/// Enough for a system to start; the one that runs in earnest may have much more.
const MAX_MEMORY_MIB: u64 = 4096;
const MAX_CORES: u32 = 2;
/// Memory left for the node and its machines.
const SPARE_MEMORY: u64 = 512 << 20;
/// Work with the disks, after a system takes control, that finding and checking them does not need.
const READ_MORE: u64 = 4 << 20;
const WRITE_MORE: u64 = 16;
/// Some systems restart once on their own when they notice another machine.
const RESTARTS: u32 = 2;
const DAY: u64 = 24 * 3600;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrialPolicy {
    /// Days between the tests of each machine; null turns them off.
    pub every_days: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Outcome {
    Started,
    Failed,
    /// The node could not do the test, which says nothing about the backup.
    Unfinished,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Trial {
    outcome: Outcome,
    detail: String,
    /// Unix seconds.
    at: u64,
    vm: u32,
    /// There is a picture of the last screen.
    screen: bool,
}

#[derive(Default, Serialize, Deserialize)]
struct Results {
    /// By backup.
    backups: BTreeMap<String, Trial>,
    /// The last one of each machine, which outlives its backup: the schedule depends on it.
    machines: BTreeMap<u32, (u64, Outcome)>,
}

pub(super) struct Trials {
    dir: PathBuf,
    results: Mutex<Results>,
    /// The backup being tested.
    running: Mutex<Option<(String, Arc<Busy>)>>,
    turn: tokio::sync::Mutex<()>,
    #[cfg(test)]
    fake: Mutex<Option<Line>>,
}

/// How long to wait for each thing.
#[derive(Clone, Copy)]
struct Patience {
    /// A system that has started must go on this long.
    settle: Duration,
    /// Without a system or any use of the disks. One whose processor works is not idle: on a slow node a kernel takes minutes before it reads.
    idle: Duration,
    total: Duration,
    /// For its services, once it has started, if there is an agent to ask.
    services: Duration,
}

const PATIENCE: Patience = Patience { settle: Duration::from_secs(20), idle: Duration::from_secs(120), total: Duration::from_secs(900), services: Duration::from_secs(180) };

const STARTED: &str = "An operating system took control and went on using its disks without restarting";

/// The agent of the machine being tested.
#[derive(Default)]
struct Witness {
    /// It had one when the backup was made.
    expected: bool,
    line: Connection,
    #[cfg(test)]
    fake: Option<Line>,
}

impl Witness {
    /// What to say about the services, or nothing if it is worth waiting. `last`: there will not
    /// be another chance.
    async fn ask(&mut self, q: &mut Helper, last: bool) -> anyhow::Result<Option<&'static str>> {
        let at = agent::line(&q.exec("query-chardev", None).await?, q.dir());
        #[cfg(test)]
        let at = self.fake.clone().unwrap_or(at);
        let services = match at {
            Line::Open(ep) => agent::services(&mut self.line, &ep).await.ok(),
            _ if !self.expected => return Ok(Some("Whether its services work is not known")),
            _ => None,
        };
        Ok(match services {
            Some(Services::Up) => Some("Its guest agent answers and says that all its services are up"),
            Some(Services::Degraded) => Some("Its guest agent answers and says that it finished starting, but some services failed; without a network that may be normal"),
            Some(Services::Unknown) => Some("Its guest agent answers, so part of its services are up"),
            Some(Services::Starting) if last => Some("Its guest agent answers, but its services had not finished starting"),
            None if last => Some("Its guest agent did not answer, so whether its services work is not known"),
            Some(Services::Starting) | None => None,
        })
    }
}

impl Trials {
    pub(super) fn load(data: &Path) -> Self {
        let dir = data.join("trials");
        let results = std::fs::read(dir.join("results.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Self { dir, results: Mutex::new(results), running: Default::default(), turn: Default::default(), #[cfg(test)] fake: Default::default() }
    }

    fn save(&self, r: &Results) -> anyhow::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        write_atomic(&self.dir.join("results.json"), &serde_json::to_vec(r)?)
    }

    /// The next one with its number has not been tested.
    pub(super) fn forget_machine(&self, id: u32) -> anyhow::Result<()> {
        let mut r = self.results.lock().unwrap();
        if r.machines.remove(&id).is_some() { self.save(&r) } else { Ok(()) }
    }

    fn screen(&self, backup: &str) -> PathBuf {
        self.dir.join(format!("{backup}.png"))
    }

    pub(super) fn cancel(&self) {
        if let Some((_, busy)) = &*self.running.lock().unwrap() {
            busy.cancel();
        }
    }
}

/// While it exists, that backup is being tested.
struct Turn<'a>(&'a Trials, Arc<Busy>);

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        // The thread that restores may go on without us, for example when the server closes.
        self.1.cancel();
        *self.0.running.lock().unwrap() = None;
    }
}

/// Whether an operating system controls the processor. Every current one keeps its interrupt
/// table in the upper half of the virtual memory; firmware and boot loaders have it at the
/// bottom, and those of the BIOS do not even use virtual memory.
fn system_in_control(registers: &str) -> bool {
    let words: Vec<&str> = registers.split_whitespace().collect();
    let hex = |s: &str| u64::from_str_radix(s, 16).unwrap_or(0);
    // On ARM of 32 bits, only a system runs programs. Where its kernel is says nothing: with a lot of memory, firmware is there too.
    if words.contains(&"usr32") {
        return true;
    }
    // On ARM the kernel itself runs in the upper half, and programs in a mode that firmware does not use.
    if let Some(at) = words.iter().find_map(|w| w.strip_prefix("PC=")) {
        return hex(at) >> 63 == 1 || words.iter().any(|w| w.starts_with("EL0"));
    }
    let register = |name: &str| words.iter().find_map(|w| w.strip_prefix(name)).map_or(0, hex);
    let table = words.iter().position(|w| *w == "IDT=").and_then(|i| words.get(i + 1)).map_or(0, |w| hex(w));
    let (long_mode, paging) = (register("EFER=") & 1 << 10 != 0, register("CR0=") & 1 << 31 != 0);
    if long_mode { table >> 63 == 1 } else { paging && table >= 1 << 31 }
}

/// What the machine has done with its disks: bytes read and number of writes.
#[derive(Clone, Copy, Default, PartialEq)]
struct Use {
    read: u64,
    writes: u64,
}

async fn disk_use(q: &mut Helper) -> anyhow::Result<Use> {
    let all = q.exec("query-blockstats", None).await?;
    let disks = all.as_array().into_iter().flatten().filter(|d| d["device"].as_str().is_some_and(|n| n.starts_with("disk")));
    Ok(disks.fold(Use::default(), |u, d| Use {
        read: u.read + d["stats"]["rd_bytes"].as_u64().unwrap_or(0),
        writes: u.writes + d["stats"]["wr_operations"].as_u64().unwrap_or(0),
    }))
}

/// How hard the processor of the machine works. One that stopped at an error, or waits for somebody, hardly does.
struct Effort {
    system: sysinfo::System,
    looked: Option<Instant>,
    works: bool,
}

impl Effort {
    /// Between two looks. In less, one tick of the clock would say too much.
    const EACH: Duration = Duration::from_secs(3);
    /// Of one processor. The machine has the lowest priority of the node, so it may get little.
    const ENOUGH: f32 = 20.0;

    fn new() -> Self {
        Self { system: crate::process::node(), looked: None, works: false }
    }

    fn look(&mut self, pid: Option<u32>) -> bool {
        if self.looked.is_none_or(|at| at.elapsed() >= Self::EACH) {
            self.looked = Some(Instant::now());
            crate::process::look_at_processors(&mut self.system);
            let pid = pid.map(sysinfo::Pid::from_u32);
            self.system.refresh_processes_specifics(sysinfo::ProcessesToUpdate::Some(pid.as_slice()), false, sysinfo::ProcessRefreshKind::nothing().with_cpu());
            // The first look has nothing to be compared with, and says zero.
            self.works = pid.and_then(|p| self.system.process(p)).is_some_and(|p| p.cpu_usage() >= Self::ENOUGH);
        }
        self.works
    }
}

/// What is thought of a system in control that has not used its disks enough: nothing yet, that it did not start, or that there was no time to
/// know. `idle`: since it last did something. `quiet`: since it last used its disks. A kernel that gave up can go round for ever with
/// all its processor, so working is only believed for so long.
fn doubt(idle: Duration, quiet: Duration, all: Duration, wait: Patience) -> Option<Outcome> {
    if idle >= wait.idle || all >= wait.total && quiet >= wait.total / 2 {
        Some(Outcome::Failed)
    } else if all >= wait.total {
        Some(Outcome::Unfinished)
    } else {
        None
    }
}

/// Watches the machine until it is clear whether a system starts.
async fn watch(q: &mut Helper, busy: &Busy, wait: Patience, witness: &mut Witness) -> anyhow::Result<(Outcome, String)> {
    let failed = |m: &str| Ok((Outcome::Failed, m.to_string()));
    let unfinished = |m: &str| Ok((Outcome::Unfinished, m.to_string()));
    let start = Instant::now();
    let (mut last, mut moved, mut quiet, mut restarts) = (Use::default(), Instant::now(), Instant::now(), 0);
    // When the system took control, and what the firmware and its boot loader had done until then.
    let mut system: Option<(Instant, Use)> = None;
    let mut settled: Option<Instant> = None;
    let mut effort = Effort::new();
    loop {
        tokio::time::sleep(Duration::from_millis(500)).await;
        anyhow::ensure!(!busy.cancelled(), "Cancelled");
        if q.child.try_wait()?.is_some() {
            return unfinished(&format!("QEMU stopped: {}", q.log()));
        }
        if free_space(q.dir())? < RESERVE {
            return unfinished("There is not enough free space on this node to go on");
        }
        let status = q.exec("query-status", None).await?;
        match status["status"].as_str().unwrap_or_default() {
            "running" => {}
            // It is told to stop here instead of restarting, so that each time is noticed.
            "shutdown" => {
                restarts += 1;
                if restarts > RESTARTS {
                    return failed("It restarted or switched itself off again and again");
                }
                q.exec("system_reset", None).await?;
                (system, settled, moved, quiet) = (None, None, Instant::now(), Instant::now());
                continue;
            }
            // Reset, which QEMU does on its own time, and ready to go on.
            "paused" | "prelaunch" => {
                q.exec("cont", None).await?;
                continue;
            }
            "io-error" => return unfinished("The node could not read or write the temporary disks"),
            "guest-panicked" => return failed("Its operating system started and gave up with a fatal error"),
            other => return failed(&format!("The machine stopped by itself ({other})")),
        }
        let used = disk_use(q).await?;
        if used != last {
            (last, moved, quiet) = (used, Instant::now(), Instant::now());
        }
        if system.is_none() {
            let registers = q.exec("human-monitor-command", Some(json!({ "command-line": "info registers" }))).await?;
            if system_in_control(registers.as_str().unwrap_or_default()) {
                (system, moved, quiet) = (Some((Instant::now(), used)), Instant::now(), Instant::now());
            }
        }
        if system.is_some() && effort.look(q.child.id()) {
            moved = Instant::now();
        }
        let over = moved.elapsed() >= wait.idle || start.elapsed() >= wait.total;
        match system {
            Some((since, before)) => {
                let working = used.read - before.read >= READ_MORE || used.writes - before.writes >= WRITE_MORE;
                if working && since.elapsed() >= wait.settle {
                    let last = settled.get_or_insert_with(Instant::now).elapsed() >= wait.services || start.elapsed() >= wait.total;
                    if let Some(services) = witness.ask(q, last).await? {
                        return Ok((Outcome::Started, format!("{STARTED}. {services}")));
                    }
                } else if !working && let Some(end) = doubt(moved.elapsed(), quiet.elapsed(), start.elapsed(), wait) {
                    if end == Outcome::Failed {
                        return failed("An operating system began to start, but it hardly used its disks: it may have stopped at an error or be waiting for something");
                    }
                    return unfinished("Its operating system was still starting when the time for the test ended. This node may have been too busy, or be slow for it: test it again when it does less");
                }
            }
            None if over && used == Use::default() => return failed("The firmware did not read anything from the disks"),
            None if over => return failed("The firmware read the disks, but no operating system took control"),
            None => {}
        }
    }
}

impl Manager {
    pub fn trial_policy(&self) -> TrialPolicy {
        std::fs::read(self.data.join("trial.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn set_trial_policy(&self, p: TrialPolicy) -> Result<()> {
        if p.every_days.is_some_and(|d| !(1..=365).contains(&d)) {
            return Err(Error::bad("Test restores run every 1 to 365 days"));
        }
        let _one = self.rules_turn.lock().unwrap();
        careful::still(&self.trial_policy())?;
        Ok(write_atomic(&self.data.join("trial.json"), &serde_json::to_vec_pretty(&p)?)?)
    }

    pub(super) fn trial_state(&self, backup: &str) -> Value {
        if let Some((_, busy)) = self.trials.running.lock().unwrap().as_ref().filter(|(id, _)| id == backup) {
            let mut v = busy.view();
            v["outcome"] = json!("running");
            return v;
        }
        json!(self.trials.results.lock().unwrap().backups.get(backup))
    }

    /// The results go away with their backup.
    pub(super) fn forget_trials(&self, gone: impl Fn(&str) -> bool) {
        let mut r = self.trials.results.lock().unwrap();
        let before = r.backups.len();
        r.backups.retain(|id, _| {
            let keep = !gone(id);
            if !keep {
                let _ = std::fs::remove_file(self.trials.screen(id));
            }
            keep
        });
        if r.backups.len() != before
            && let Err(e) = self.trials.save(&r)
        {
            eprintln!("Could not save the test restores: {e:#}");
        }
    }

    pub async fn trial_screen(&self, backup: &str) -> Result<Vec<u8>> {
        if !self.trials.results.lock().unwrap().backups.get(backup).is_some_and(|t| t.screen) {
            return Err(Error::not_found("There is no picture of that test"));
        }
        Ok(tokio::fs::read(self.trials.screen(backup)).await?)
    }

    pub fn cancel_trial(&self, backup: &str) -> Result<()> {
        match &*self.trials.running.lock().unwrap() {
            Some((id, busy)) if id == backup => busy.cancel(),
            _ => return Err(Error::conflict("That backup is not being tested")),
        }
        Ok(())
    }

    /// Restores the backup to a machine that nobody sees, starts it and records what happened.
    /// Fails unless a system started.
    pub async fn try_backup(self: &Arc<Self>, backup: String) -> Result<()> {
        self.try_with(backup, PATIENCE).await
    }

    async fn try_with(self: &Arc<Self>, backup: String, wait: Patience) -> Result<()> {
        let _one = crate::tasks::waited(self.trials.turn.lock(), "Waiting for the test of another backup to end").await;
        let b = { let id = backup.clone(); self.repo(move |r| r.get(&id)).await? };
        crate::tasks::about(&b.meta.label);
        if super::boxes::is_of_box(&b) {
            return Err(Error::conflict("Only the backups of machines can be tested this way. That of a container is checked by restoring it with another name"));
        }
        let (owner, of) = self.owners().of(&b);
        let owner = owner.context("the backup does not belong to a machine")?;
        // A test of another machine that had the number says nothing about this one.
        let own = of == identity::Of::Own;
        let busy = Busy::new(Job::Backup);
        busy.total.store(b.read, Ordering::Relaxed);
        busy.follow(format!("POST /backups/{backup}/trial/cancel"));
        *self.trials.running.lock().unwrap() = Some((backup.clone(), busy.clone()));
        let turn = Turn(&self.trials, busy.clone());
        // Only now that no other test is taking them.
        let tried = match self.room_for(&b) {
            Ok(()) => self.start_hidden(&b, busy.clone(), wait).await,
            Err(e) => Ok((Outcome::Unfinished, e.message, None)),
        };
        if busy.cancelled() {
            // The schedule leaves it alone until tomorrow.
            let mut r = self.trials.results.lock().unwrap();
            if own {
                r.machines.insert(owner, (now(), Outcome::Unfinished));
            }
            self.trials.save(&r)?;
            return Err(Error::conflict("Test cancelled"));
        }
        // Also those of backups that somebody deleted without us.
        if let Ok(all) = self.repo(oxhive_backup::Repo::list).await {
            self.forget_trials(|t| !all.0.iter().any(|l| l.backup.id == t) && !all.1.iter().any(|id| id == t));
        }
        let (outcome, detail, picture) = tried.unwrap_or_else(|e| (Outcome::Unfinished, format!("{e:#}"), None));
        {
            let mut r = self.trials.results.lock().unwrap();
            std::fs::create_dir_all(&self.trials.dir)?;
            let file = self.trials.screen(&backup);
            let _ = std::fs::remove_file(&file);
            let screen = picture.is_some_and(|p| write_atomic(&file, &p).is_ok());
            let at = now();
            r.backups.insert(backup, Trial { outcome, detail: detail.clone(), at, vm: owner, screen });
            if own {
                r.machines.insert(owner, (at, outcome));
            }
            self.trials.save(&r)?;
        }
        drop(turn);
        match outcome {
            Outcome::Started => Ok(()),
            Outcome::Failed => Err(anyhow::anyhow!("The restored machine did not start. {detail}").into()),
            Outcome::Unfinished => Err(anyhow::anyhow!("The test could not be done. {detail}").into()),
        }
    }

    /// The running machines come first: without enough to spare, there is no test. The messages
    /// give no figures, because they would tell others how loaded the node is.
    fn room_for(&self, b: &oxhive_backup::Backup) -> Result<()> {
        let vm: Vm = serde_json::from_value(b.meta.config.clone()).context("the backup is from an incompatible version")?;
        let free = {
            let mut sys = self.sys.lock().unwrap();
            sys.refresh_memory();
            crate::process::memory(&sys).1
        };
        if free < (vm.settings.memory_mib.min(MAX_MEMORY_MIB) << 20) + SPARE_MEMORY {
            return Err(Error::conflict("There is not enough free memory on this node"));
        }
        // The guest also writes while it starts.
        if free_space(&self.data)? < b.read + 2 * RESERVE {
            return Err(Error::conflict("There is not enough free space on this node"));
        }
        Ok(())
    }

    async fn start_hidden(self: &Arc<Self>, b: &oxhive_backup::Backup, busy: Arc<Busy>, wait: Patience) -> anyhow::Result<(Outcome, String, Option<Vec<u8>>)> {
        let mut vm: Vm = serde_json::from_value(b.meta.config.clone())?;
        // Without a network it cannot disturb the original or anyone else.
        vm.settings.networks.clear();
        (vm.settings.iso, vm.guest) = (None, None);
        vm.settings.memory_mib = vm.settings.memory_mib.min(MAX_MEMORY_MIB);
        vm.settings.cores = vm.settings.cores.min(MAX_CORES);
        vm.settings.validate().map_err(|e| anyhow::anyhow!(e.message))?;
        let rooted = vm.shape.is_some_and(|s| s.rooted);
        vm.shape = (!vm.settings.arch().is_arm()).then(|| Shape { rooted, tells: crate::generation::is_heard(&vm.settings), ..Shape::new(vm.ports()) });
        vm.generation = Some(Guid::new()?);
        vm.detached.clear();

        // Declared before the machine, so that it is deleted after closing it. If we die, the
        // next server closes and deletes both.
        let dir = self.building().map_err(|e| anyhow::anyhow!(e.message))?;
        let repo = { let first = self.first.clone(); blocking(move || first.get()).await? };
        // Always in the data folder, wherever the original has them: that is where there was room.
        let mut files = vec![];
        self.fill(&dir.0, repo, b, &mut vm, &[None], &[], &mut files, busy.clone()).await?;
        let mut drives = vec![];
        for (i, f) in files.iter().enumerate() {
            drives.push(self.drive(i, f.path.clone()).await.map_err(|e| anyhow::anyhow!(e.message))?);
        }
        if let Err(e) = self.check_security(&vm.settings) {
            return Ok((Outcome::Unfinished, e.message, None));
        }
        let code = if vm.settings.firmware == Firmware::Uefi {
            self.prepare_firmware(&vm.settings, &dir.0).map_err(|e| anyhow::anyhow!(e.message))?;
            Some(self.firmware(&vm.settings).map_err(|e| anyhow::anyhow!(e.message))?.0.as_path())
        } else {
            None
        };
        // With its own TPM: without it, an encrypted system would not start. It ends with the test.
        let _tpm = match &self.tools.swtpm {
            Some(swtpm) if vm.settings.tpm => Some(tpm::start(swtpm, &dir.0, self.tools.confine).await?),
            _ => None,
        };
        let accel = self.accel_of(&vm.settings);
        let args = |qmp: &Endpoint| {
            // Without its name, which is the one of the original.
            let mut a = build_args(&vm, &dir.0, &drives, &self.iso_dir(), qmp, &accel, code).split_off(2);
            // The last card lets a system that knows it say that its kernel gave up.
            a.extend(["-action", "reboot=shutdown,shutdown=pause,panic=pause", "-device", "pvpanic-pci"].map(String::from));
            a
        };
        let keys: Vec<_> = drives.iter().enumerate().filter_map(|(i, d)| Some((qemu::key_name(&qemu::disk_name(&vm, i)), d.key.clone()?))).collect();
        let mut q = self.launch_helper_with(&self.tools.of(vm.settings.arch()), &dir.0, &reach::machine(&vm, &dir.0, &drives, &self.iso_dir(), code, &accel)?, &keys, args).await?;
        let mut witness = Witness { expected: b.meta.config[AT_REST] == true, ..Default::default() };
        #[cfg(test)]
        {
            witness.fake = self.trials.fake.lock().unwrap().clone();
        }
        let seen = watch(&mut q, &busy, wait, &mut witness).await;
        let file = reach::screen(&dir.0);
        let shot = q.exec("screendump", Some(json!({ "filename": file.to_string_lossy(), "format": "png" }))).await;
        let picture = shot.ok().and_then(|_| reach::picture(&file).ok());
        // Nothing of it has to be kept.
        let _ = q.child.kill().await;
        let (outcome, detail) = seen?;
        Ok((outcome, detail, picture))
    }

    // ---- Schedule ----

    /// The newest good backup of the machine that has gone longest without a test, if it is due.
    async fn next_trial(self: &Arc<Self>) -> anyhow::Result<Option<(u32, String)>> {
        let Some(days) = self.trial_policy().every_days else { return Ok(None) };
        let (mut newest, owners): (BTreeMap<u32, String>, _) = (BTreeMap::new(), self.owners());
        for l in self.repo(oxhive_backup::Repo::list).await?.0.into_iter().filter(|l| is_good(&l.verified)) {
            if let (Some(id), identity::Of::Own) = owners.of(&l.backup) {
                newest.entry(id).or_insert(l.backup.id);
            }
        }
        let r = self.trials.results.lock().unwrap();
        let due = self.entries().into_iter().map(|e| e.vm().id).filter_map(|id| {
            let backup = newest.remove(&id)?;
            let (at, outcome) = r.machines.get(&id).copied().unwrap_or((0, Outcome::Started));
            // What could not be done is tried again the next day.
            let days = if outcome == Outcome::Unfinished { 1 } else { days.into() };
            (now().saturating_sub(at) >= days * DAY).then_some((at, id, backup))
        });
        Ok(due.min().map(|(_, id, backup)| (id, backup)))
    }

    /// One at a time, and the next one a minute later, so that they do not load the node.
    pub async fn schedule_trials(self: Arc<Self>, tasks: Arc<Tasks>) {
        loop {
            tokio::time::sleep(Duration::from_secs(60)).await;
            let Ok(Some((id, backup))) = self.next_trial().await else { continue };
            let this = self.clone();
            let task = tasks.spawn("automatic test restore", Some(id), "oxhive", async move { this.try_backup(backup).await });
            tasks.finished(task).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::backup::tests::Lab;
    use super::*;
    #[cfg(target_arch = "x86_64")]
    use crate::agent::fake::{Agent, Mood};

    // The smallest thing that looks like an operating system from outside: with its interrupt
    // table in high memory, it goes on reading the disk. The BIOS reads for it, so it leaves
    // virtual memory each time.
    #[cfg(target_arch = "x86_64")]
    std::arch::global_asm!(
        ".code16",
        "oxhive_test_system:",
        "cli",
        "xorw %ax, %ax",
        "movw %ax, %ds",
        "movw %ax, %es",
        "movw %ax, %ss",
        "movw $0x7c00, %sp",
        "movb %dl, 0x600",
        // Page directory: the first 4 MiB in their place and also at 3 GiB.
        "cld",
        "movw $0x2000, %di",
        "movw $2048, %cx",
        "rep stosw",
        "movl $0x83, 0x2000",
        "movl $0x83, 0x2c00",
        // What to read: 127 sectors to 0x10000.
        "movl $0x7f0010, 0x610",
        "movl $0x10000000, 0x614",
        "movl $0, 0x618",
        "movl $0, 0x61c",
        "movw $0xffff, 0x630",
        "movl $0xc0001000, 0x632",
        "1:",
        "sti",
        "movw $0x610, %si",
        "movb $0x42, %ah",
        "movb 0x600, %dl",
        "int $0x13",
        "addl $127, 0x618",
        "cli",
        "sidtw 0x620",
        "lidtl 0x630",
        "movl $0x2000, %eax",
        "movl %eax, %cr3",
        "movl %cr4, %eax",
        "orl $0x10, %eax",
        "movl %eax, %cr4",
        "movl %cr0, %eax",
        "orl $0x80000001, %eax",
        "movl %eax, %cr0",
        "movl $0x800000, %ecx",
        "2:",
        "decl %ecx",
        "jnz 2b",
        "movl %cr0, %eax",
        "andl $0x7ffffffe, %eax",
        "movl %eax, %cr0",
        "lidtw 0x620",
        "jmp 1b",
        "oxhive_test_system_end:",
        ".code64",
        options(att_syntax)
    );
    #[cfg(target_arch = "x86_64")]
    unsafe extern "C" {
        static oxhive_test_system: u8;
        static oxhive_test_system_end: u8;
    }

    #[cfg(target_arch = "x86_64")]
    fn boot_sector(code: &[u8]) -> Vec<u8> {
        let mut s = code.to_vec();
        assert!(s.len() <= 446);
        s.resize(510, 0);
        s.extend([0x55, 0xaa]);
        s
    }

    #[cfg(target_arch = "x86_64")]
    fn system() -> Vec<u8> {
        // SAFETY: both labels are in the block above, in this order.
        boot_sector(unsafe {
            let (a, b) = (&raw const oxhive_test_system, &raw const oxhive_test_system_end);
            std::slice::from_raw_parts(a, b.offset_from(a) as usize)
        })
    }

    async fn backup_with(lab: &Lab, sector: &[u8]) -> String {
        lab.0.start(100).await.unwrap();
        // In the only folder where its QEMU can read something new.
        let file = reach::aside(&lab.0.vm_dir(100)).join("sector");
        std::fs::write(&file, sector).unwrap();
        let path = file.to_string_lossy().replace('\\', "/");
        lab.guest(0, &format!("write -s {path} 0 512")).await;
        lab.0.stop(100).await.unwrap();
        lab.0.backup(100, false).await.unwrap();
        lab.newest().await["id"].as_str().unwrap().into()
    }

    #[cfg(target_arch = "x86_64")]
    const SHORT: Patience = Patience { settle: Duration::from_secs(3), idle: Duration::from_secs(8), total: Duration::from_secs(90), services: Duration::from_secs(6) };

    /// The temporary ones are gone, at once or as soon as the system lets go of their files.
    async fn only_the_machine(lab: &Lab) {
        for _ in 0..40 {
            if folders(lab).len() == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        assert_eq!(folders(lab), ["100"]);
    }

    fn folders(lab: &Lab) -> Vec<String> {
        std::fs::read_dir(lab.1.join("vms")).unwrap().map(|f| f.unwrap().file_name().to_string_lossy().into_owned()).collect()
    }

    /// It is tried in the data folder, whatever the pool has.
    #[cfg(all(target_arch = "x86_64", unix))]
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs real pools, in OXHIVE_TEST_VOLUMES"]
    async fn a_backup_of_a_volume_starts_too() {
        for (lab, _) in storage::labs().await {
            lab.0.move_disk(100, 0, Some("p".into())).await.unwrap();
            let id = backup_with(&lab, &system()).await;
            lab.0.try_with(id.clone(), SHORT).await.unwrap();
            assert_eq!(lab.0.trial_state(&id)["outcome"], "started");
            lab.0.delete(100).await.unwrap();
            lab.0.clean_leftovers().await;
        }
    }

    #[test]
    fn tells_a_system_from_the_firmware() {
        let seen = |idt: &str, cr0: &str, efer: &str| system_in_control(&format!("CPL=0 II=0\r\nGDT=     0 0\r\nIDT=     {idt} 00000fff\r\nCR0={cr0} CR2=0 CR3=0\r\nEFER={efer}\r\n"));
        assert!(seen("fffffe0000000000", "80050033", "0000000000000d01"), "Linux");
        assert!(seen("fffff80312345000", "80050033", "0000000000000d01"), "Windows");
        assert!(seen("c0001000", "80000011", "0000000000000000"), "32 bits");
        assert!(!seen("000000007f5de018", "80010033", "0000000000000d00"), "UEFI");
        assert!(!seen("00000000bf5de018", "80010033", "0000000000000d00"), "UEFI with more memory");
        assert!(!seen("000f61be", "00000011", "0000000000000000"), "BIOS");
        assert!(!seen("ffff0000", "00000011", "0000000000000000"), "without paging");
        assert!(!system_in_control("something else"));
        let arm = |pc: &str, mode: &str| system_in_control(&format!("CPU#0\n PC={pc} X00=0000000000000000 X01=ffff800081a2b3c0\nPSTATE=600000c5 -ZC- {mode}\n"));
        assert!(arm("ffff800080f2c1a4", "EL1h") && arm("0000aaaac1b21c40", "EL0t"), "Linux and one of its programs");
        assert!(!arm("000000013fb21c40", "EL1h") && !arm("0000000000000000", "EL1h"), "firmware");
        let small = |pc: &str, mode: &str| system_in_control(&format!("CPU#0\nR00=00000000 R01=c1a2b3c4 R02=00000000 R03=00000001\nR12=00000000 R13=be9c1a30 R14=b6f01234 R15={pc}\nPSR=60000010 -ZC- A NS {mode}\n"));
        assert!(small("b6f0a1c4", "usr32") && !small("fe8a1c40", "svc32"), "a program, and firmware with 3 GiB");
    }

    #[cfg(target_arch = "x86_64")]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_backup_that_starts_is_told_from_those_that_do_not() {
        let lab = Lab::new().await;
        let good = backup_with(&lab, &system()).await;
        // After the first backup, which gives the machine its identity.
        let before = std::fs::read(lab.1.join("vms/100/config.json")).unwrap();
        lab.0.try_with(good.clone(), SHORT).await.unwrap();
        let b = lab.newest().await;
        assert_eq!((&b["trial"]["outcome"], &b["trial"]["vm"]), (&json!("started"), &json!(100)));
        assert!(b["trial"]["detail"].as_str().unwrap().ends_with("Whether its services work is not known"));
        assert!(lab.0.trial_screen(&good).await.unwrap().starts_with(b"\x89PNG"));

        // What an agent says is only more detail, also when it hangs.
        for (mood, says) in [(Mood::Good, "some services failed"), (Mood::Garbage, "did not answer"), (Mood::Mute, "did not answer")] {
            let agent = Agent::new(mood).await;
            *lab.0.trials.fake.lock().unwrap() = Some(Line::Open(agent.endpoint()));
            lab.0.try_with(good.clone(), SHORT).await.unwrap();
            let t = lab.0.trial_state(&good);
            assert!(t["detail"].as_str().unwrap().contains(says), "{mood:?}: {t}");
        }
        *lab.0.trials.fake.lock().unwrap() = None;

        // Nothing to start, something that is not a system, and one that restarts for ever.
        let sectors = [(vec![0; 512], "no operating system"), (boot_sector(&[0xfa, 0xf4, 0xeb, 0xfd]), "no operating system"), (boot_sector(&[0xea, 0xf0, 0xff, 0x00, 0xf0]), "restarted")];
        for (sector, why) in sectors {
            let id = backup_with(&lab, &sector).await;
            let e = lab.0.try_with(id.clone(), SHORT).await.unwrap_err().message;
            assert!(e.contains("did not start") && e.contains(why), "{e}");
            assert_eq!(lab.0.trial_state(&id)["outcome"], "failed");
        }
        only_the_machine(&lab).await;
        assert_eq!(std::fs::read(lab.1.join("vms/100/config.json")).unwrap(), before);
        assert_eq!(lab.0.list().len(), 1);

        // The result is still there after a restart and goes away with the backup.
        let again = Lab::open(&lab.1);
        assert_eq!(again.trial_state(&good)["outcome"], "started");
        again.delete_backup(Place::First, good.clone()).await.unwrap();
        assert!(again.trial_state(&good).is_null() && again.trial_screen(&good).await.is_err());
        assert_eq!(std::fs::read_dir(lab.1.join("trials")).unwrap().count(), 4, "three pictures and the results");
    }

    #[test]
    fn a_slow_start_is_not_a_backup_that_does_not_start() {
        let m = |n: u64| Duration::from_secs(n * 60);
        assert_eq!(PATIENCE.total, m(15));
        // It works, and has not read for four minutes.
        assert_eq!(doubt(m(0), m(4), m(9), PATIENCE), None);
        assert_eq!(doubt(m(0), m(4), m(15), PATIENCE), Some(Outcome::Unfinished));
        // It does nothing at all.
        assert_eq!(doubt(m(2), m(2), m(3), PATIENCE), Some(Outcome::Failed));
        // It goes round and round, as a kernel that gave up.
        assert_eq!(doubt(m(0), m(14), m(15), PATIENCE), Some(Outcome::Failed));
    }

    /// The two take control and never read again. One works, and is given all the time, and the other has stopped.
    #[cfg(target_arch = "x86_64")]
    #[tokio::test(flavor = "multi_thread")]
    async fn one_that_works_is_given_more_time_than_one_that_has_stopped() {
        let lab = Lab::new().await;
        let ends = |with: [u8; 4]| {
            let mut s = system();
            // Where it counts down before it reads again: `decl %ecx; jnz`.
            let at = s.windows(3).position(|w| w == [0x66, 0x49, 0x75]).unwrap();
            s[at..at + 4].copy_from_slice(&with);
            s
        };
        let round = backup_with(&lab, &ends([0xeb, 0xfe, 0x90, 0x90])).await;
        let began = Instant::now();
        let e = lab.0.try_with(round, Patience { total: Duration::from_secs(30), ..SHORT }).await.unwrap_err().message;
        assert!(began.elapsed() >= Duration::from_secs(30) && e.contains("did not start") && e.contains("hardly used its disks"), "{e}");
        let stopped = backup_with(&lab, &ends([0xf4, 0xeb, 0xfd, 0x90])).await;
        let began = Instant::now();
        let e = lab.0.try_with(stopped.clone(), SHORT).await.unwrap_err().message;
        assert!(began.elapsed() < Duration::from_secs(60) && e.contains("did not start") && e.contains("hardly used its disks"), "{e}");
        assert_eq!(lab.0.trial_state(&stopped)["outcome"], "failed");
    }

    #[cfg(all(target_arch = "x86_64", target_os = "linux"))]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_backup_of_an_encrypted_machine_starts_too() {
        let lab = Lab::new().await;
        let m = &lab.0;
        super::super::keys::tests::begin(m).await;
        m.encrypt_disks(100).await.unwrap();
        let id = backup_with(&lab, &system()).await;
        m.try_with(id.clone(), SHORT).await.unwrap();
        assert_eq!(m.trial_state(&id)["outcome"], "started");
        only_the_machine(&lab).await;
        // With its keys closed it says so, and not that the backup is bad.
        let closed = Lab::open(&lab.1);
        assert!(closed.try_with(id.clone(), SHORT).await.unwrap_err().message.contains("are closed"));
        assert_eq!(closed.trial_state(&id)["outcome"], "unfinished");
    }

    #[cfg(target_arch = "x86_64")]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_test_does_not_touch_the_location_of_the_original() {
        let d = super::super::storage::tests::Drives::new().await;
        let m = &d.lab.0;
        m.move_disk(100, 0, Some("a".into())).await.unwrap();
        let id = backup_with(&d.lab, &system()).await;
        let original = d.files("a");
        let before = std::fs::read(&original[0]).unwrap();
        m.try_with(id, SHORT).await.unwrap();
        assert_eq!((d.count("a").await, d.files("a")), (1, original.clone()));
        assert!(std::fs::read(&original[0]).unwrap() == before);
        assert_eq!(folders(&d.lab), ["100"]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_test_can_be_cancelled_and_leaves_nothing_even_if_the_server_dies() {
        let lab = Lab::new().await;
        let id = backup_with(&lab, &[0; 512]).await;
        let start = |m: Arc<Manager>, id: String| tokio::spawn(async move { m.try_with(id, PATIENCE).await });
        let pid = async || loop {
            let found = std::fs::read_dir(lab.1.join("vms")).unwrap().flatten().find_map(|d| {
                // The machine, not the QEMU that writes the disks.
                std::fs::read_to_string(d.path().join("helper.pid")).ok().filter(|_| std::fs::read(d.path().join("helper.log")).is_ok() && !d.path().join("nbd.sock").exists())
            });
            if let Some(p) = found.and_then(|p| p.parse::<u32>().ok()) {
                break p;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        let task = start(lab.0.clone(), id.clone());
        pid().await;
        assert_eq!(lab.0.trial_state(&id)["outcome"], "running");
        lab.0.cancel_trial(&id).unwrap();
        assert!(task.await.unwrap().unwrap_err().message.contains("cancelled"));
        assert_eq!(folders(&lab), ["100"]);
        assert!(lab.0.trial_state(&id).is_null());

        // What a server that died would leave: a hidden folder with its machine running.
        let dir = lab.1.join("vms/.restore-dead");
        std::fs::create_dir(&dir).unwrap();
        let q = lab.0.launch_helper(&dir, &Default::default(), |qmp| ["-display", "none", "-nic", "none", "-qmp", &qemu::qmp_option(qmp)].map(String::from).to_vec()).await.unwrap();
        let left = q.child.id().unwrap();
        assert!(lab.0.probe(left).is_some());
        let second = Lab::open(&lab.1);
        assert!(second.probe(left).is_none(), "closed by the next server");
        // Another program that has the same number now is left alone: here, this one.
        assert!(super::super::backup::end_stray(Pid::from_u32(std::process::id()), "qemu-system", |_| true));
        // One caught before it becomes QEMU, still waiting for its order, is recognised too.
        #[cfg(target_os = "linux")]
        {
            let name = super::super::backup::helper_name(&dir);
            let mut early = crate::confine::launcher_command().args(["-name", &name]).stdin(std::process::Stdio::piped()).spawn().unwrap();
            let pid = Pid::from_u32(early.id().unwrap());
            assert!(super::super::backup::end_stray(pid, "qemu-system", |a| a == "somebody else"));
            assert!(early.try_wait().unwrap().is_none(), "it was not ours");
            assert!(super::super::backup::end_stray(pid, "qemu-system", |a| a == name));
            let _ = early.wait().await;
        }
        only_the_machine(&lab).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_schedule_is_off_until_asked_and_takes_turns() {
        let lab = Lab::new().await;
        let id = backup_with(&lab, &[0; 512]).await;
        assert!(lab.0.next_trial().await.unwrap().is_none(), "off by default");
        assert!(lab.0.set_trial_policy(TrialPolicy { every_days: Some(0) }).is_err());
        lab.0.set_trial_policy(TrialPolicy { every_days: Some(7) }).unwrap();
        assert_eq!(lab.0.next_trial().await.unwrap(), Some((100, id)));
        let tested = |days: u64, outcome| { lab.0.trials.results.lock().unwrap().machines.insert(100, (now() - days * DAY, outcome)); };
        tested(3, Outcome::Failed);
        assert!(lab.0.next_trial().await.unwrap().is_none());
        tested(3, Outcome::Unfinished);
        assert!(lab.0.next_trial().await.unwrap().is_some());
        tested(8, Outcome::Started);
        assert!(lab.0.next_trial().await.unwrap().is_some());
        // The next one with its number does not come already tested.
        tested(3, Outcome::Started);
        lab.0.delete(100).await.unwrap();
        assert!(lab.0.trials.results.lock().unwrap().machines.is_empty());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn without_room_there_is_no_verdict() {
        let lab = Lab::new().await;
        let mut b = { backup_with(&lab, &[0; 512]).await; lab.0.repo(|r| Ok(r.list()?.0.remove(0).backup)).await.unwrap() };
        assert!(lab.0.room_for(&b).is_ok());
        b.read = u64::MAX / 2;
        assert!(lab.0.room_for(&b).unwrap_err().message.contains("space"));
    }
}
