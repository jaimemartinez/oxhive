//! Backups of machines, running or stopped.
//!
//! A running machine is never held back: QEMU sets aside the old contents of whatever the
//! guest overwrites (`copy-before-write`) and, if that fails or takes too long, what breaks is
//! the backup, not the guest's write. A stopped machine is read through an auxiliary QEMU.

use super::changes::Since;
use super::guest::Rest;
use super::identity::{Of, Owners};
use super::retain::NOT_FREED;
use super::*;
use super::boxes::is_of_box;
use crate::confine::Reach;
use crate::tasks::{self, Tasks, now};
use anyhow::{bail, ensure};
use futures_util::future::try_join_all;
use oxhive_backup::{Backup, Disk, Listed, Meta, Repo, Report, Source, Untold, Verified, nbd};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// Longest a write of the guest may wait for the old contents to be set aside, in seconds. `v` is what `query-version` answers.
/// Before 9.1 QEMU counted it in nanoseconds in 32 bits: with 10 it gave up after 1.4 s, and 4 is the most that it can count
/// ("block/copy-before-write: use uint64_t for timeout in nanoseconds").
fn guest_wait(v: &Value) -> u32 {
    let n = |k: &str| v["qemu"][k].as_u64().unwrap_or_default();
    if (n("major"), n("minor")) >= (9, 1) { 10 } else { 4 }
}

const VARS: &str = "efi-vars";
const TPM: &str = "tpm-state";
/// In the configuration kept with the backup of a running machine: whether its file systems were at rest.
pub(super) const AT_REST: &str = "at_rest";
/// Why it was not.
const NOT_AT_REST: &str = "not_at_rest";
/// How long it took to be.
const REST_SECONDS: &str = "rest_seconds";
pub(super) const RETRY: Duration = Duration::from_secs(3600);

/// Why a backup is made.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Kind {
    ByHand,
    Automatic,
    /// Of a machine that is copied to the other site all the time.
    Point,
}

#[derive(Clone, Copy, Default, PartialEq)]
pub(super) enum Job {
    #[default]
    Backup,
    Clone,
    Export,
    Import,
    Move,
    Restore,
}

const DRIVE: &str = "A drive of the machine returned an error during the backup, so the backup was not kept";

#[derive(Default)]
pub(super) struct Busy {
    pub(super) job: Job,
    pub(super) done: AtomicU64,
    pub(super) total: AtomicU64,
    /// What was copied is being read again, to compare it with what it came from.
    pub(super) comparing: AtomicBool,
    cancel: AtomicBool,
}

impl Busy {
    pub(super) fn new(job: Job) -> Arc<Self> {
        Arc::new(Self { job, ..Default::default() })
    }

    pub(super) fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub(super) fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    pub(super) fn view(&self) -> Value {
        let mut v = json!({ "done": self.done.load(Ordering::Relaxed), "total": self.total.load(Ordering::Relaxed) });
        if self.comparing.load(Ordering::Relaxed) {
            v["comparing"] = true.into();
        }
        v
    }

    /// So that the task that does it says how far it is. `cancel` is the request that ends it.
    pub(super) fn follow(self: &Arc<Self>, cancel: String) {
        tasks::follow(self, Some(cancel));
    }

    pub(super) fn step(&self, done: u64) -> anyhow::Result<()> {
        self.done.store(done, Ordering::Relaxed);
        ensure!(!self.cancel.load(Ordering::Relaxed), "Backup cancelled");
        Ok(())
    }
}

impl tasks::Count for Busy {
    fn told(&self) -> Option<tasks::Progress> {
        let doing = self.comparing.load(Ordering::Relaxed).then(|| "Comparing it with what it was copied from".into());
        Some(tasks::Progress { done: self.done.load(Ordering::Relaxed), total: self.total.load(Ordering::Relaxed), doing, waiting: false, stopping: self.cancelled() })
    }
}

/// While it exists, nobody else may change the disks of the machine.
pub(super) struct Occupied(Arc<Entry>);

impl Occupied {
    /// With `op` locked and after `require_idle`.
    pub(super) fn new(e: &Arc<Entry>, job: Job) -> (Self, Arc<Busy>) {
        let busy = Busy::new(job);
        *e.busy.lock().unwrap() = Some(busy.clone());
        let what = match job {
            Job::Backup | Job::Restore => Some("backups"),
            Job::Clone => Some("clone"),
            Job::Export => Some("export"),
            Job::Move => Some("move"),
            // Of a system that is put in a machine that was just made.
            Job::Import => None,
        };
        tasks::follow(&busy, what.map(|w| format!("POST /vms/{}/{w}/cancel", e.vm().id)));
        (Self(e.clone()), busy)
    }
}

impl Drop for Occupied {
    fn drop(&mut self) {
        *self.0.busy.lock().unwrap() = None;
    }
}

/// The task says of which machine the backup is. How many bytes it has, if it is there: if not, what is asked of it says so.
pub(super) async fn tell_whose(v: &Arc<Vault>, id: &str) -> Option<u64> {
    let (v, id) = (v.clone(), id.to_string());
    let b = blocking(move || v.get()?.get(&id)).await.ok()?;
    tasks::about(&b.meta.label);
    Some(b.read)
}

/// How each disk was connected before we stepped in. It is on disk so that a new server can
/// put everything back if this one dies halfway.
#[derive(Serialize, Deserialize)]
struct Tapped {
    disks: Vec<Tap>,
    /// We paused the machine and have not resumed it yet.
    resume: bool,
}

#[derive(Serialize, Deserialize)]
struct Tap {
    device: String,
    node: String,
}

/// QEMU without a machine: it only opens disks and shares them with us.
pub(super) struct Helper {
    pub(super) child: tokio::process::Child,
    endpoint: Endpoint,
    qmp: qmp::Connection,
    dir: PathBuf,
}

pub(super) fn helper_name(dir: &Path) -> String {
    format!("oxhive-helper-{}", dir.file_name().unwrap_or_default().to_string_lossy())
}

/// Whether it is `program`, or the launcher that is about to become it with the same arguments.
/// In between, for an instant, it has none.
fn is_program(p: &sysinfo::Process, program: &str) -> bool {
    let name = p.name().to_string_lossy();
    let launcher = cfg!(target_os = "linux") && ["exe", "oxhive-vm"].contains(&&*name) && p.cmd().get(1).is_none_or(|a| a == crate::confine::LAUNCHER);
    name.starts_with(program) || launcher
}

/// Ends a process left behind by a server that died, if it is still the one we started: `program`
/// is its name and `ours` recognises one of its arguments. False if it may still be there.
pub(super) fn end_stray(pid: Pid, program: &str, ours: impl Fn(&str) -> bool) -> bool {
    let mut sys = System::new();
    let kind = ProcessRefreshKind::nothing().with_cmd(sysinfo::UpdateKind::Always);
    for i in 0..100 {
        if i > 0 {
            std::thread::sleep(Duration::from_millis(100));
        }
        sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), true, kind);
        let Some(p) = sys.process(pid).filter(|p| crate::process::runs(p) && is_program(p, program)) else {
            return true;
        };
        // A process that is starting or ending may not tell its arguments: it is asked again.
        if !p.cmd().is_empty() {
            if !p.cmd().iter().any(|a| ours(&a.to_string_lossy())) {
                return true;
            }
            p.kill();
        }
    }
    eprintln!("Warning: process {pid} ({program}) was left by an earlier server and does not end");
    false
}

/// Closes an auxiliary QEMU left behind by a server that died. False if it may still be there.
pub(super) fn kill_stray_helper(dir: &Path) -> bool {
    kill_noted(&dir.join("helper.pid"), &helper_name(dir))
}

/// The number of the QEMU of a machine, from before it exists until it answers.
pub(super) fn starting(dir: &Path) -> PathBuf {
    dir.join("starting.pid")
}

/// Closes the one of a machine that a server started without getting to say so. It waits for its
/// control, and has not touched its disks.
pub(super) fn kill_half_started(dir: &Path, id: u32) -> bool {
    kill_noted(&starting(dir), &qemu::process_name(id))
}

fn kill_noted(file: &Path, name: &str) -> bool {
    let Some(pid) = std::fs::read_to_string(file).ok().and_then(|t| t.trim().parse().ok()).map(Pid::from_u32) else {
        return true;
    };
    // The note is kept until it is gone: without it, nobody would find it again.
    let ended = end_stray(pid, "qemu-system", |a| a == name);
    if ended {
        let _ = std::fs::remove_file(file);
    }
    ended
}

pub(super) fn share_address(dir: &Path) -> anyhow::Result<nbd::Address> {
    if cfg!(unix) {
        let path = dir.join("nbd.sock");
        let _ = std::fs::remove_file(&path);
        return Ok(nbd::Address::Unix(path));
    }
    let l = std::net::TcpListener::bind(("127.0.0.1", 0))?;
    Ok(nbd::Address::Tcp(l.local_addr()?.port()))
}

/// QMP commands that share `nodes` as `disk0`, `disk1`…
pub(super) fn share_commands(address: &nbd::Address, nodes: &[String], writable: bool) -> Vec<(&'static str, Value)> {
    let addr = match address {
        nbd::Address::Tcp(port) => json!({ "type": "inet", "data": { "host": "127.0.0.1", "port": port.to_string() } }),
        nbd::Address::Unix(path) => json!({ "type": "unix", "data": { "path": path.to_string_lossy() } }),
    };
    let mut out = vec![("nbd-server-start", json!({ "addr": addr }))];
    for (i, node) in nodes.iter().enumerate() {
        let export = json!({ "type": "nbd", "id": format!("share{i}"), "node-name": node, "name": format!("disk{i}"), "writable": writable });
        out.push(("block-export-add", export));
    }
    out
}

/// A disk that `share_commands` shares, for qemu-img.
fn shared_image(address: &nbd::Address, disk: usize) -> String {
    let server = match address {
        nbd::Address::Tcp(port) => format!("server.type=inet,server.host=127.0.0.1,server.port={port}"),
        nbd::Address::Unix(path) => format!("server.type=unix,server.path={}", qemu::esc(path)),
    };
    format!("driver=nbd,{server},export=disk{disk}")
}

impl Helper {
    pub(super) async fn exec(&mut self, cmd: &str, args: Option<Value>) -> anyhow::Result<Value> {
        self.qmp.execute(&self.endpoint, cmd, args).await
    }

    pub(super) async fn close(mut self) -> anyhow::Result<()> {
        let _ = self.exec("quit", None).await;
        self.qmp.close();
        let status = tokio::time::timeout(Duration::from_secs(60), self.child.wait()).await.context("the auxiliary QEMU does not exit")??;
        let _ = std::fs::remove_file(self.dir.join("helper.pid"));
        ensure!(status.success(), "the auxiliary QEMU failed: {}", self.log());
        let _ = std::fs::remove_file(self.dir.join("helper.log"));
        Ok(())
    }

    pub(super) fn dir(&self) -> &Path {
        &self.dir
    }

    pub(super) fn log(&self) -> String {
        qemu::said(&super::end_of(&self.dir.join("helper.log")))
    }
}

/// A single error message from work done in its own thread.
pub(super) async fn blocking<T: Send + 'static>(f: impl FnOnce() -> anyhow::Result<T> + Send + 'static) -> anyhow::Result<T> {
    tokio::task::spawn_blocking(f).await.context("internal failure")?
}

/// A location that filled up while a backup was being written to it.
#[derive(Debug)]
pub(super) struct Full(String);

impl std::fmt::Display for Full {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Full {}

pub(super) fn fits(place: &str, needed: u64, free: u64) -> anyhow::Result<()> {
    if needed > free {
        let [n, f, s] = [needed, free, needed - free].map(storage::size);
        return Err(NotNow(format!("{place} does not have enough free space: the backup writes {n} and {f} are free, so {s} more are needed. Nothing was written")).into());
    }
    Ok(())
}

pub(super) fn damage(r: &Report) -> anyhow::Result<()> {
    if let Some(d) = r.damage.first() {
        let places = if let [_] = r.damage[..] { "one place,".into() } else { format!("{} places, the first", r.damage.len()) };
        bail!("The backup is damaged in {places} in {} at byte {}", d.disk, d.offset);
    }
    Ok(())
}

/// What the interface shows of a backup.
pub(super) fn item(l: Listed, owners: &Owners) -> Value {
    let ((vm, of), deleted) = (owners.of(&l.backup), owners.deleted(&l.backup));
    let (b, kept) = (l.backup, l.guard.reason());
    let size: u64 = b.disks.iter().filter(|d| is_disk(&d.name)).map(|d| d.size).sum();
    json!({
        "id": b.id, "vm": vm, "of": of, "deleted": deleted, "name": b.meta.label, "created": b.created,
        "automatic": b.meta.automatic, "size": size, "read": b.read, "added": b.added, "verified": l.verified,
        "point": replicas::is_point(&b),
        "tpm": b.disks.iter().any(|d| d.name == TPM), "at_rest": b.meta.config[AT_REST], "not_at_rest": b.meta.config[NOT_AT_REST], "rest_seconds": b.meta.config[REST_SECONDS], "container": is_of_box(&b),
        "encrypted_disks": b.meta.config["disks"].as_array().is_some_and(|l| l.iter().any(|d| d["encrypted"] == true)),
        "protected_until": l.guard.until, "kept_because": kept, "locked_until": l.locked,
    })
}

fn bytes_source(name: &str, data: Vec<u8>) -> Source<'static> {
    let size = data.len() as u64;
    let read = move |at: u64, buf: &mut [u8]| {
        buf.copy_from_slice(&data[at as usize..at as usize + buf.len()]);
        Ok(())
    };
    Source { name: name.into(), size, zeros: vec![], base: None, read: Box::new(read) }
}

/// The most empty areas of a disk that are kept, 4 MiB of them.
const HOLES: usize = 1 << 18;

/// Sorted and apart. When there are too many, those of the smallest sizes are left out.
#[derive(Default)]
struct Zeros {
    all: Vec<(u64, u64)>,
    least: u64,
}

impl Zeros {
    fn add(&mut self, start: u64, end: u64) {
        match self.all.last_mut() {
            Some(last) if last.1 == start => last.1 = end,
            _ => {
                // The last one could still grow until now.
                if self.all.last().is_some_and(|l| l.1 - l.0 < self.least) {
                    self.all.pop();
                }
                while self.all.len() >= HOLES {
                    self.least = (self.least * 2).max(128 << 10);
                    self.all.retain(|a| a.1 - a.0 >= self.least);
                }
                self.all.push((start, end));
            }
        }
    }
}

impl Entry {
    /// Nobody is reading or writing the disks on our behalf, and they are all here.
    pub(super) fn require_idle(&self) -> Result<()> {
        self.require_unused()?;
        self.require_arrived()
    }

    /// The same, but they may still be arriving from a backup.
    pub(super) fn require_unused(&self) -> Result<()> {
        self.require_ours()?;
        self.require_idle_disks()
    }

    pub(super) fn require_idle_disks(&self) -> Result<()> {
        self.require_read()?;
        self.require_here()?;
        match self.busy.lock().unwrap().as_ref().map(|b| b.job) {
            None => Ok(()),
            Some(Job::Backup) => Err(Error::conflict("A backup is reading the disks of this machine: wait for it or cancel it")),
            Some(Job::Export) => Err(Error::conflict("This machine is being exported: wait until its file has been fetched, or cancel it")),
            Some(Job::Restore) => Err(Error::conflict("A backup is being restored over this machine: wait for it or cancel it")),
            Some(Job::Move) => Err(Error::conflict("A disk of this machine is being moved: wait for it or cancel it")),
            Some(_) => Err(Error::conflict("The disks of this machine are being copied: wait for the copy or cancel it")),
        }
    }
}

impl Manager {
    // ---- Repository ----

    pub(super) async fn repo<T: Send + 'static>(self: &Arc<Self>, f: impl FnOnce(&Repo) -> anyhow::Result<T> + Send + 'static) -> anyhow::Result<T> {
        let first = self.first.clone();
        blocking(move || f(&*first.get()?)).await
    }

    pub async fn backups(self: &Arc<Self>) -> Result<Value> {
        let this = self.clone();
        let (good, unreadable) = self.repo(move |r| { this.see_holds(r)?; r.list() }).await?;
        let owners = self.owners();
        let last_whole = self.last_whole(&good, &owners);
        let items: Vec<Value> = good
            .into_iter()
            .map(|l| {
                let (copy, trial, check) = (self.copy_state(&l.backup.id), self.trial_state(&l.backup.id), self.checks.state_of(&l.backup.id));
                let mut v = item(l, &owners);
                (v["copy"], v["trial"], v["check"]) = (copy, trial, check);
                v
            })
            .collect();
        Ok(json!({ "unreadable": unreadable, "items": items, "last_whole": last_whole }))
    }

    /// The same with the state of everything around them. Without the drive of the backups there
    /// is an `error` instead, because the second copy may be what is needed then.
    pub async fn backups_page(self: &Arc<Self>) -> Result<Value> {
        let mut v = match self.backups().await {
            Ok(v) => v,
            Err(e) => json!({ "error": e.message, "unreadable": [], "items": [] }),
        };
        v["location"] = json!(self.first.dir);
        (v["policy"], v["trials"]) = (json!(self.backup_policy()), json!(self.trial_policy()));
        (v["hours"], v["longest_wait_hours"]) = (self.hours_view(), json!(self.longest_wait()));
        v["own_rules"] = json!(self.own_rules());
        v["longest_protection"] = json!(oxhive_backup::LONGEST_DAYS);
        // `none` is of a machine without a rule of its own or that is not copied.
        v["revisions"] = json!({ "policy": careful::mark(&self.automatic()), "trials": careful::mark(&self.trial_policy()), "none": careful::mark(&()),
            "own_rules": self.own_rules().iter().map(|(id, r)| (*id, careful::mark(r))).collect::<BTreeMap<_, _>>(),
            "replicas": self.replica_revisions() });
        v["held"] = self.held_view();
        v["not_freed"] = json!(self.not_freed());
        v["away"] = self.away_view();
        v["replicas"] = self.replicas_view().await.unwrap_or_else(|e| json!({ "0": { "max_lag_minutes": 0, "lag": null, "late": true, "error": e.message } }));
        // How many of each number wait for somebody to say whether they are of its machine.
        let mut unknown: BTreeMap<u64, u64> = BTreeMap::new();
        for id in v["items"].as_array().into_iter().flatten().filter(|b| b["of"] == "unknown").filter_map(|b| b["vm"].as_u64()) {
            *unknown.entry(id).or_default() += 1;
        }
        unknown.retain(|id, _| self.entry(*id as u32).is_ok());
        v["unknown"] = json!(unknown);
        v["repositories"] = self.repositories().await?;
        v["beside_machines"] = v["repositories"]["first"]["beside_machines"].clone();
        Ok(v)
    }

    /// It says what was repaired, if something was.
    pub async fn verify_backup(self: &Arc<Self>, place: Place, id: String) -> Result<Option<String>> {
        self.read_back(place, id, None).await
    }

    /// It is deleted even if its space cannot be freed yet: then it says so.
    pub async fn delete_backup(self: &Arc<Self>, place: Place, id: String) -> Result<Option<String>> {
        let v = self.vault(place)?;
        tell_whose(&v, &id).await;
        let (b, this) = (id.clone(), self.clone());
        let freed = blocking(move || {
            let r = v.get()?;
            Ok(match r.guard(&b)?.reason() {
                Some(why) => Err(Error::conflict(format!("This backup cannot be deleted: {why}"))),
                None => {
                    r.delete(&b)?;
                    Ok(if place == Place::First {
                        let freed = this.free(&r);
                        let (left, unreadable) = r.list()?;
                        this.forget_gone(&left, &unreadable)?;
                        (!freed).then(|| NOT_FREED.to_string())
                    } else {
                        r.clean().err().map(|e| format!("its space is not freed: {e:#}"))
                    })
                }
            })
        })
        .await??;
        if place == Place::First {
            self.forget_trials(|t| t == id);
            self.forget_looks(|t| t == id);
        }
        Ok(freed.map(|why| format!("The backup is deleted, but {why}")))
    }

    // ---- Reading the disks ----

    pub(super) async fn helper(&self, dir: &Path, images: &[qemu::Drive], writable: bool) -> anyhow::Result<(Helper, nbd::Address)> {
        for _ in 0..4 {
            match self.open_helper(dir, images, writable).await {
                Err(e) if port_taken(&format!("{e:#}")) => {}
                done => return done,
            }
        }
        self.open_helper(dir, images, writable).await
    }

    async fn open_helper(&self, dir: &Path, images: &[qemu::Drive], writable: bool) -> anyhow::Result<(Helper, nbd::Address)> {
        let within = reach::images(&self.tools.templates, images.iter().map(|d| d.path.clone()).collect(), writable).await?;
        let mut h = self.launch_helper(dir, &within, |qmp| ["-machine", "none", "-accel", qemu::TRANSLATES, "-nodefaults", "-display", "none", "-qmp", &qemu::qmp_option(qmp)].map(String::from).to_vec()).await?;
        let mut nodes = vec![];
        for (i, image) in images.iter().enumerate() {
            let node = format!("image{i}");
            let file = storage::file_of(&image.path, None);
            let mut image_node = json!({ "driver": "qcow2", "node-name": node, "read-only": !writable, "cache": { "no-flush": writable && super::migrate::careless(&self.data) }, "file": file });
            if let Some(k) = &image.key {
                let key = qemu::key_name(&node);
                h.exec("object-add", Some(json!({ "qom-type": "secret", "id": key, "data": *k.reveal() }))).await?;
                image_node["encrypt"] = json!({ "format": "luks", "key-secret": key });
            }
            h.exec("blockdev-add", Some(image_node)).await?;
            nodes.push(node);
        }
        // What is read or written next is somebody's disk: it has to be the one that was asked for.
        let open = h.exec("query-named-block-nodes", Some(json!({ "flat": true }))).await?;
        for (node, image) in nodes.iter().zip(images) {
            let file = open.as_array().into_iter().flatten().find(|n| n["node-name"] == **node).and_then(|n| n["file"].as_str()).unwrap_or("nothing");
            // One with a key is told with all its options.
            let inside = file.strip_prefix("json:").and_then(|t| serde_json::from_str::<Value>(t).ok()).and_then(|v| Some(v["file"]["filename"].as_str()?.to_string()));
            ensure!(storage::is_open_as(inside.as_deref().unwrap_or(file), &image.path), "QEMU opened {file} instead of {}", image.path.display());
        }
        let address = share_address(dir)?;
        for (cmd, args) in share_commands(&address, &nodes, writable) {
            h.exec(cmd, Some(args)).await?;
        }
        Ok((h, address))
    }

    /// A QEMU of our own in `dir`, which does not outlive us: if we die, the next server closes it.
    pub(super) async fn launch_helper(&self, dir: &Path, reach: &Reach, args: impl Fn(&Endpoint) -> Vec<String>) -> anyhow::Result<Helper> {
        self.launch_helper_with(&self.tools, dir, reach, &[], args).await
    }

    /// `keys` with the names that the arguments give them.
    pub(super) async fn launch_helper_with(&self, tools: &Tools, dir: &Path, reach: &Reach, keys: &[(String, qemu::Lock)], args: impl Fn(&Endpoint) -> Vec<String>) -> anyhow::Result<Helper> {
        for _ in 0..4 {
            match self.launch_helper_once(tools, dir, reach, keys, &args).await {
                Err(e) if port_taken(&format!("{e:#}")) => {}
                done => return done,
            }
        }
        self.launch_helper_once(tools, dir, reach, keys, &args).await
    }

    async fn launch_helper_once(&self, tools: &Tools, dir: &Path, reach: &Reach, keys: &[(String, qemu::Lock)], args: impl Fn(&Endpoint) -> Vec<String>) -> anyhow::Result<Helper> {
        ensure!(kill_stray_helper(dir), "an auxiliary QEMU of an earlier server is still open");
        let endpoint = Self::endpoint_in(dir, "helper.sock")?;
        let log = std::fs::File::create(dir.join("helper.log"))?;
        let mut cmd = Program::qemu(tools, reach.clone());
        let name = helper_name(dir);
        for (id, key) in keys {
            let file = cmd.secret(key)?;
            cmd.args(["-object".into(), format!("secret,id={id},file={file}")]);
        }
        cmd.args(["-name", &name])
            .args(args(&endpoint))
            .stdout(log.try_clone()?)
            .stderr(log)
            .note(dir.join("helper.pid"))
            .kill_on_drop(true);
        let (child, _) = cmd.spawn().await.context("could not run QEMU")?;
        super::migrate::reached(&self.data, "helper spawned").await;
        let mut h = Helper { child, endpoint, qmp: Default::default(), dir: dir.into() };
        let deadline = Instant::now() + Duration::from_secs(20);
        while !h.exec("query-name", None).await.is_ok_and(|v| v["name"] == name) {
            if h.child.try_wait()?.is_some() || Instant::now() > deadline {
                bail!("the auxiliary QEMU did not start: {}", h.log());
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Ok(h)
    }

    fn fleece(&self, id: u32, disk: usize) -> PathBuf {
        reach::aside(&self.vm_dir(id)).join(format!("backup-{disk}.tmp"))
    }

    fn save_taps(&self, id: u32, taps: &Tapped) -> anyhow::Result<()> {
        write_atomic(&self.vm_dir(id).join("tapped.json"), &serde_json::to_vec(taps)?)
    }

    /// Freezes the current contents of every disk, all at the same instant, and shares them.
    /// Whatever happens, `release` must be called afterwards. Also says whether the guest was at rest.
    #[cfg(test)]
    pub(super) async fn tap(&self, e: &Entry) -> Result<(nbd::Address, Rest)> {
        self.tap_noting(e, &mut None, false).await
    }

    /// With `note` it also begins new notes of what changes, and `since` says what the old ones had.
    pub(super) async fn tap_noting(&self, e: &Entry, since: &mut Option<Since>, note: bool) -> Result<(nbd::Address, Rest)> {
        self.tap_as(e, since, note, true).await
    }

    /// Without `rest` the guest is not asked for anything, nor held still: for whoever checks each piece by itself.
    pub(super) async fn tap_as(&self, e: &Entry, since: &mut Option<Since>, note: bool, rest: bool) -> Result<(nbd::Address, Rest)> {
        self.release(e).await?;
        e.require_good_drives().await?;
        let vm = e.vm();
        let (mut taps, mut sizes) = (Tapped { disks: vec![], resume: false }, vec![]);
        // What the guest had before goes there. If we die nobody needs it, so its key is written nowhere.
        let key = if vm.encrypted() == Some(true) { Some(oxhive_keys::DiskKey::passing()?) } else { None };
        // One started by an older version does not have it.
        std::fs::create_dir_all(reach::aside(&self.vm_dir(vm.id)))?;
        for d in e.block_devices(vm.disks.len()).await? {
            let size = d.size.to_string();
            let file = self.fleece(vm.id, taps.disks.len());
            let keys: Vec<_> = key.iter().map(|k| ("key", k)).collect();
            let how: &[&str] = if key.is_some() { &["-o", qemu::ENCRYPTED] } else { &[] };
            let args = ["create", "-q", "-f", "qcow2"].iter().chain(how).map(std::ffi::OsStr::new).chain([file.as_os_str(), size.as_ref()]);
            qemu::img_with(&self.tools, &keys, args).await?;
            taps.disks.push(Tap { device: d.qdev, node: d.node });
            sizes.push(d.size);
        }
        // One disk switches in a single step; several need the guest to hold still for a moment.
        let running = e.qmp("query-status", None).await?["status"] == "running";
        taps.resume = running && rest && taps.disks.len() > 1;
        self.save_taps(vm.id, &taps)?;
        if note {
            *since = Some(self.begin_notes(e, taps.disks.iter().map(|t| t.node.clone()).collect()).await?);
        }
        let wait = guest_wait(&e.qmp("query-version", None).await?);
        let secret = qemu::key_name("aside");
        if let Some(k) = &key {
            e.qmp("object-add", Some(json!({ "qom-type": "secret", "id": secret, "data": *k.reveal() }))).await?;
        }
        let room: Vec<_> = (0..taps.disks.len()).map(|i| {
            let mut node = json!({ "driver": "qcow2", "node-name": format!("aside{i}"), "file": { "driver": "file", "filename": self.fleece(vm.id, i).to_string_lossy() } });
            if key.is_some() {
                node["encrypt"] = json!({ "format": "luks", "key-secret": secret });
            }
            node
        }).collect();
        // Everything slow is done already: from here until the filters are in place it holds still.
        let resting = if rest { Resting::new(e, &self.vm_dir(vm.id)).await } else { Resting::unasked() };
        if taps.resume {
            e.qmp("stop", None).await?;
        }
        let insert = async {
            for (i, t) in taps.disks.iter().enumerate() {
                e.qmp("blockdev-add", Some(room[i].clone())).await?;
                e.qmp("blockdev-add", Some(json!({
                    "driver": "copy-before-write", "node-name": format!("filter{i}"), "file": t.node, "target": format!("aside{i}"),
                    "on-cbw-error": "break-snapshot", "cbw-timeout": wait,
                }))).await?;
                e.qmp("qom-set", Some(json!({ "path": t.device, "property": "drive", "value": format!("filter{i}") }))).await?;
            }
            Ok::<_, Error>(())
        };
        let inserted = insert.await;
        if key.is_some() {
            // They are open already, or will not be.
            let _ = e.qmp("object-del", Some(json!({ "id": secret }))).await;
        }
        if taps.resume {
            // If a drive failed in that moment, it stays paused and its page says it.
            if e.failed_drive().await?.is_none() {
                e.qmp("cont", None).await?;
            }
            taps.resume = false;
            self.save_taps(vm.id, &taps)?;
        }
        let rest = resting.end(e).await;
        inserted?;
        let mut nodes = vec![];
        for i in 0..taps.disks.len() {
            let node = format!("frozen{i}");
            e.qmp("blockdev-add", Some(json!({ "driver": "snapshot-access", "node-name": node, "file": format!("filter{i}") }))).await?;
            nodes.push(node);
        }
        let mut tries = 0;
        'port: loop {
            let address = share_address(&self.vm_dir(vm.id))?;
            for (cmd, args) in share_commands(&address, &nodes, false) {
                let disk = nodes.iter().position(|n| args["node-name"] == **n);
                if let (Some(s), Some(i)) = (since.as_mut(), disk)
                    && let Some(notes) = s.notes(i)
                {
                    let mut with = args.clone();
                    with["bitmaps"] = json!([{ "node": taps.disks[i].node, "name": notes }]);
                    // If they are not there it is shared without them, and read whole.
                    if e.qmp(cmd, Some(with)).await.is_ok() {
                        s.changed[i] = self.read_notes(&shared_image(&address, i), &notes, sizes[i]).await;
                        continue;
                    }
                }
                match e.qmp(cmd, Some(args)).await {
                    Err(err) if port_taken(&err.message) && tries < 4 => {
                        tries += 1;
                        continue 'port;
                    }
                    done => done?,
                };
            }
            return Ok((address, rest));
        }
    }

    /// Leaves the disks connected as they were. It can be repeated and called at any point.
    pub(super) async fn release(&self, e: &Entry) -> Result<()> {
        self.settle_disk_move(e).await?;
        let id = e.vm().id;
        let file = self.vm_dir(id).join("tapped.json");
        let Ok(text) = std::fs::read(&file) else { return Ok(()) };
        let taps: Tapped = serde_json::from_slice(&text)?;
        if e.runtime().is_some() {
            let _ = e.qmp("nbd-server-stop", None).await;
            // Given the drive that it already has, QEMU 8.2 ends, and the machine with it. That is so if this was cut before the filters were put.
            // By its device and not by its place, which is another one if a disk was put in or taken out meanwhile.
            let astray = async || -> Result<Vec<String>> {
                let all = e.qmp("query-block", None).await?;
                let has = |t: &&Tap| all.as_array().is_some_and(|all| all.iter().any(|b| b["qdev"] == t.device && b["inserted"]["node-name"] != t.node));
                Ok(taps.disks.iter().filter(has).map(|t| t.device.clone()).collect())
            };
            let away = astray().await.unwrap_or_default();
            // Failures here mean "it is not there"; the check below decides.
            let _ = e.qmp("object-del", Some(json!({ "id": qemu::key_name("aside") }))).await;
            for (i, t) in taps.disks.iter().enumerate() {
                let remove = |node: String| e.qmp("blockdev-del", Some(json!({ "node-name": node })));
                let _ = remove(format!("frozen{i}")).await;
                if away.contains(&t.device) {
                    let _ = e.qmp("qom-set", Some(json!({ "path": t.device, "property": "drive", "value": t.node }))).await;
                }
                let _ = remove(format!("filter{i}")).await;
                let _ = remove(format!("aside{i}")).await;
            }
            if taps.resume && e.failed_drive().await?.is_none() {
                e.qmp("cont", None).await?;
            }
            // It may have been switched off in the meantime, and then there is nothing to put back.
            match astray().await {
                Ok(left) if left.is_empty() => {}
                Err(_) if self.probe(e.runtime().map_or(0, |r| r.pid)).is_none() => {}
                Ok(_) => return Err(anyhow::anyhow!("QEMU did not release the disks after the backup; restart the machine").into()),
                Err(err) => return Err(err),
            }
        }
        for i in 0..taps.disks.len() {
            let _ = std::fs::remove_file(self.fleece(id, i));
        }
        Ok(std::fs::remove_file(file)?)
    }

    /// Areas that QEMU knows to be empty. In a disk with very many, only the large ones: the others are read.
    pub(super) async fn zeros(&self, address: &nbd::Address, disk: usize) -> anyhow::Result<Vec<(u64, u64)>> {
        #[derive(Deserialize)]
        struct Area {
            start: u64,
            length: u64,
            zero: bool,
        }
        let image = shared_image(address, disk);
        let mut zeros = Zeros::default();
        qemu::map(&self.tools, ["map", "--output=json", "--image-opts", &image], |a: Area| if a.zero { zeros.add(a.start, a.start + a.length) }).await?;
        Ok(zeros.all)
    }

    /// Whether QEMU gave up the frozen contents so as not to hold the guest back. It does not say
    /// so: from then on it refuses to read any of them, with this error.
    pub(super) async fn lost_its_place(&self, address: &nbd::Address, disks: usize) -> bool {
        for i in 0..disks {
            let answer = tokio::time::timeout(Duration::from_secs(20), self.zeros(address, i)).await;
            if matches!(answer, Ok(Err(e)) if format!("{e:#}").contains("Invalid argument")) {
                return true;
            }
        }
        false
    }

    fn set_aside_failed(&self, dir: &Path, wait: u32, err: &anyhow::Error) -> Error {
        eprintln!("Warning: {} stopped setting aside what its guest overwrites, and its backup ended: {err:#}", dir.display());
        let why = match storage::free_space(dir) {
            Ok(free) if free < 64 << 20 => "there is no space left in the data folder. Free some and try again".to_string(),
            _ => format!("copying it to the data folder took more than {wait} seconds. Try again when the drives of its disks and of the data folder are less busy"),
        };
        Error::conflict(format!("The guest wrote as usual and lost nothing, but what it overwrote could not be kept for the backup: {why}"))
    }

    #[allow(clippy::too_many_arguments)]
    async fn save_disks(self: &Arc<Self>, vm: &Vm, address: nbd::Address, extra: Vec<(&'static str, Vec<u8>)>, rest: Option<&Rest>, since: Option<Arc<Since>>, kind: Kind, protect: Option<u64>, busy: Arc<Busy>) -> anyhow::Result<Backup> {
        let zeros = try_join_all((0..vm.disks.len()).map(|i| self.zeros(&address, i))).await?;
        // Wherever it is restored, those may be of somebody else, or not there.
        let mut config = serde_json::to_value(Vm { devices: vec![], ..vm.clone() })?;
        if let Some(r) = rest {
            config[AT_REST] = json!(r.is_ok());
            match r {
                Ok(took) => config[REST_SECONDS] = json!(took.as_secs_f64().round() as u64),
                Err(why) => config[NOT_AT_REST] = json!(why),
            }
        }
        if net_groups::has_card(vm) {
            // Only to tell it: whoever can write in the repository does not choose where a machine goes.
            config[net_groups::GROUPS] = json!(match self.groups_of(vm) { Some(g) => Some(g), None => self.groups_asked(vm.id).await });
        }
        self.write_had(vm, &mut config);
        if let Some(who) = self.holders_to_send(vm) {
            config[holders::PEOPLE] = who;
        }
        if kind == Kind::Point {
            replicas::mark_point(&mut config);
        }
        let meta = Meta { owner: vm.id.to_string(), label: vm.settings.name.clone(), automatic: kind != Kind::ByHand, config };
        self.repo(move |repo| {
            let mut sources = vec![];
            let mut bases = since.map(|s| s.bases(repo)).unwrap_or_default().into_iter();
            for (i, zeros) in zeros.into_iter().enumerate() {
                let mut c = nbd::Client::connect(&address, &format!("disk{i}"))?;
                sources.push(Source { name: format!("disk-{i}"), size: c.size, zeros, base: bases.next().flatten(), read: Box::new(move |at, buf| c.read(at, buf)) });
            }
            sources.extend(extra.into_iter().map(|(name, v)| bytes_source(name, v)));
            busy.total.store(sources.iter().map(Source::data).sum(), Ordering::Relaxed);
            repo.create_protected(meta, sources, protect, &mut |done| busy.step(done))
        })
        .await
    }

    // ---- Backup and restore ----

    /// Copies the machine and then reads the copy back: it only succeeds if it is verified. For a
    /// running one it says how its disks were caught.
    pub async fn backup(self: &Arc<Self>, id: u32, automatic: bool) -> Result<Option<String>> {
        let (rest, backup) = self.new_backup(id, automatic, true).await?;
        let said = self.check_waiting(&backup).await?;
        Ok(rest.into_iter().chain(said).reduce(|a, b| format!("{a}. {b}")))
    }

    /// The same by the plan: it is read back when its turn comes, and the next machine does not wait for that.
    pub async fn backup_unchecked(self: &Arc<Self>, id: u32) -> Result<Option<String>> {
        Ok(self.new_backup(id, true, false).await?.0)
    }

    /// Nobody has read it back yet: it waits for it. `mine` if whoever calls does it.
    async fn new_backup(self: &Arc<Self>, id: u32, automatic: bool, mine: bool) -> Result<(Option<String>, String)> {
        // One at a time, so as not to saturate the disks of the node.
        let _turn = self.backup_turn.lock().await;
        if self.has_box(id) {
            let (rest, b) = self.backup_box(id, automatic).await?;
            self.wait_for_check(&b.id, None, mine);
            self.copies.wake.notify_one();
            return Ok((rest, b.id));
        }
        let e = self.entry(id)?;
        let (backup, rest, since) = self.make_copy(&e, if automatic { Kind::Automatic } else { Kind::ByHand }).await?;
        self.wait_for_check(&backup.id, since.as_ref().and_then(|s| s.before()), mine);
        self.note_since(&e, since, &backup.id).await;
        self.copies.wake.notify_one();
        Ok((rest.as_ref().map(describe_rest), backup.id))
    }

    /// With `op` held. Without one, nobody would know later whose a backup is.
    pub(super) fn give_identity(&self, e: &Entry) -> Result<()> {
        let vm = e.vm();
        if vm.identity.is_some() {
            return Ok(());
        }
        if !self.is_current(e) {
            return Err(Error::not_found(format!("Machine {} does not exist", vm.id)));
        }
        self.save(e, Vm { identity: Some(crate::auth::random_hex(16)?), ..vm })
    }

    /// One that was read back, in the first repository.
    pub(super) async fn make_backup(self: &Arc<Self>, e: &Arc<Entry>, kind: Kind) -> Result<(Backup, Option<Rest>)> {
        let (backup, rest, since) = self.make_copy(e, kind).await?;
        let before = since.as_ref().and_then(|s| s.before()).map(str::to_owned);
        if let Some(said) = self.read_back(Place::First, backup.id.clone(), before).await? {
            eprintln!("The new backup of machine {}: {said}", e.vm().id);
        }
        self.note_since(e, since, &backup.id).await;
        Ok((backup, rest))
    }

    async fn note_since(&self, e: &Entry, since: Option<Arc<Since>>, backup: &str) {
        if let Some(s) = since
            && let Err(err) = self.keep_notes(e, &s, backup).await
        {
            eprintln!("The next backup of machine {} will read everything: {err:#}", e.vm().id);
        }
    }

    async fn make_copy(self: &Arc<Self>, e: &Arc<Entry>, kind: Kind) -> Result<(Backup, Option<Rest>, Option<Arc<Since>>)> {
        let id = e.vm().id;
        let first = self.first.clone();
        blocking(move || {
            first.wait_for_its_drive();
            Ok(())
        })
        .await?;
        let trusted = !self.distrusted(id);
        match self.copy(e, kind).await {
            // Not all that changed was noted: once more, without the notes.
            Err(_) if trusted && self.distrusted(id) => self.copy(e, kind).await,
            done => done,
        }
    }

    async fn copy(self: &Arc<Self>, e: &Arc<Entry>, kind: Kind) -> Result<(Backup, Option<Rest>, Option<Arc<Since>>)> {
        let op = self.turn_of(e).await?;
        e.require_idle()?;
        self.give_identity(e)?;
        let vm = e.vm();
        if vm.disks.is_empty() {
            return Err(Error::bad("The machine has no disks to back up"));
        }
        let protect = if kind == Kind::Point { None } else { self.protection_of(vm.id)? };
        let (_occupied, busy) = Occupied::new(e, Job::Backup);
        let dir = self.vm_dir(vm.id);
        let vars = if vm.settings.firmware == Firmware::Uefi { qemu::vars_if_any(&dir)? } else { None };
        let mut extra: Vec<_> = vars.into_iter().map(|v| (VARS, v)).collect();
        if vm.settings.tpm {
            // Failing is better than a backup that cannot open the disks it holds.
            extra.extend(self.tpm_state(&vm).await?.map(|t| (TPM, t)));
        }

        let Some(rt) = e.runtime() else {
            // A disk with tables missing would be read as if it had zeros there.
            if e.must_look() {
                return Err(Error::conflict("One of its drives returned an error, and its disks have not been found sound since then: start the machine, or repair them, before making a backup"));
            }
            drop(op);
            let images = self.drives(&vm).await?;
            let (helper, address) = self.helper(&dir, &images, false).await?;
            let saved = self.save_disks(&vm, address, extra, None, None, kind, protect, busy).await;
            let closed = helper.close().await;
            let saved = saved?;
            closed?;
            return Ok((saved, e.is_suspended().then(|| Err("the machine is suspended, and its memory is not in the backup".into())), None));
        };
        let noted = e.failed.lock().unwrap().clone();
        let mut since = None;
        let tapped = self.tap_noting(e, &mut since, true).await;
        let since = since.map(Arc::new);
        // From here on the machine can be shut down or stopped as usual.
        drop(op);
        #[cfg(test)]
        super::migrate::tests::reached(&self.data, "backup tapped").await;
        let saved = match tapped {
            Ok((address, rest)) => match self.save_disks(&vm, address.clone(), extra, Some(&rest), since.clone(), kind, protect, busy.clone()).await {
                Ok(b) => Ok((b, Some(rest), since)),
                Err(err) if !busy.cancelled() && self.lost_its_place(&address, vm.disks.len()).await => {
                    let wait = guest_wait(&e.qmp("query-version", None).await.unwrap_or_default());
                    Err(self.set_aside_failed(&dir, wait, &err))
                }
                Err(err) => {
                    let unsaid = match err.downcast_ref::<Untold>().map(ToString::to_string) {
                        Some(u) => self.untold(vm.id, u).await.err(),
                        None => None,
                    };
                    Err(unsaid.unwrap_or(err).into())
                }
            },
            Err(err) => Err(err),
        };
        let _op = e.op.lock().await;
        let gone = self.probe(rt.pid).is_none();
        // Or while it was, and somebody has already stopped it.
        let failed = match e.failed_drive().await {
            Ok(Some(f)) => {
                // Of the others a person may still have the machine go on.
                if f.is_drive() {
                    self.note_failed(e, &f);
                }
                true
            }
            Ok(None) => false,
            // If it does not answer it is not known, unless it is because it was switched off.
            Err(_) => self.probe(rt.pid).is_some(),
        } || *e.failed.lock().unwrap() != noted;
        let released = self.release(e).await;
        let saved = saved.map_err(|err| {
            if failed {
                Error::conflict(DRIVE)
            } else if busy.cancel.load(Ordering::Relaxed) {
                Error::conflict("Backup cancelled")
            } else if gone {
                Error::conflict("The machine was switched off during the backup")
            } else {
                Error { message: format!("The backup failed; the machine was not affected. {}", err.message), ..err }
            }
        });
        // What it has may be what the drive forgot, and nobody would know it when it is restored.
        let saved = match saved {
            Ok((b, ..)) if failed => {
                if let Err(why) = self.delete_backup(Place::First, b.id.clone()).await {
                    return Err(Error::conflict(format!("{DRIVE}, but it is still there with the name {}: {}", b.id, why.message)));
                }
                Err(Error::conflict(DRIVE))
            }
            s => s,
        };
        released?;
        saved
    }

    pub fn cancel_backup(&self, id: u32) -> Result<()> {
        if self.has_box(id) {
            return self.cancel_box_backup(id);
        }
        match &*self.entry(id)?.busy.lock().unwrap() {
            Some(b) if matches!(b.job, Job::Backup | Job::Restore) => b.cancel(),
            _ => return Err(Error::conflict("No backup of this machine is running, nor being restored over it")),
        }
        Ok(())
    }

    pub fn backup_dir(&self) -> PathBuf {
        self.first.dir.clone()
    }

    /// Free and in all, of the drive of the backups if it is not that of the data.
    pub async fn backup_space(&self) -> Result<Option<(u64, u64)>> {
        let first = self.first.clone();
        Ok(blocking(move || Ok(first.own_space())).await?)
    }

    /// The same of the files that fit there.
    pub async fn backup_files(&self) -> Result<Option<(u64, u64)>> {
        let first = self.first.clone();
        Ok(blocking(move || Ok(first.own_files())).await?)
    }

    /// Creates a new machine from a backup. An existing one is never overwritten.
    /// `locations` says where its disks go; if empty, where they were.
    pub async fn restore_backup(self: &Arc<Self>, backup: String, id: Option<u32>, new_address: bool, locations: Vec<Option<String>>) -> Result<u32> {
        self.restore_from(Place::First, backup, id, new_address, locations).await
    }

    /// The second copy is enough by itself, even if the first repository is lost.
    pub async fn restore_from(self: &Arc<Self>, place: Place, backup: String, id: Option<u32>, new_address: bool, locations: Vec<Option<String>>) -> Result<u32> {
        Ok(self.restore_as(place, backup, id, new_address, locations, false).await?.0)
    }

    /// `modest`: see `clone_as`.
    pub async fn restore_as(self: &Arc<Self>, place: Place, backup: String, id: Option<u32>, new_address: bool, locations: Vec<Option<String>>, modest: bool) -> Result<(u32, bool)> {
        if let Some(id) = id {
            self.pick_id(Some(id))?;
        }
        let repo = { let v = self.vault(place)?; blocking(move || v.get()).await? };
        let b = { let repo = repo.clone(); blocking(move || repo.get(&backup)).await? };
        tasks::about(&b.meta.label);
        if let Some(saved) = super::boxes::saved_in(&b) {
            return Ok((self.restore_box(repo, b, saved).await?, false));
        }
        let mut vm = self.machine_in(&b, new_address)?;
        let dropped = modest && vm.settings.drop_favours();
        storage::check_choice(&locations, vm.disks.len())?;
        // Built in a separate folder: it only becomes a machine once it is complete.
        let dir = self.data.join("vms").join(format!(".restore-{}", crate::auth::random_hex(6)?));
        std::fs::create_dir(&dir)?;
        let mut files = vec![];
        let busy = Busy::new(Job::Restore);
        busy.total.store(b.read, Ordering::Relaxed);
        tasks::follow(&busy, None);
        let done = self.fill(&dir, repo, &b, &mut vm, &locations, &[], &mut files, busy).await;
        let done = match done {
            Ok(()) => {
                let known = copy_live::set_restored(&dir, &vm, self.original_of(&b).await);
                match known {
                    Ok(()) => self.adopt_restored(&dir, vm, id, &b.meta.config, had::in_backup(&b.meta.config)).await,
                    Err(e) => Err(e),
                }
            }
            Err(e) if e.is::<Full>() => {
                let _ = std::fs::remove_dir_all(&dir);
                let left = if self.take_away(files).await { "Nothing was left behind" } else { "What was written there is deleted as soon as it can be" };
                Err(Error::conflict(format!("{e}. {left}")))
            }
            Err(e) => Err(e.into()),
        };
        if done.is_err() {
            // Ours, created a few lines above.
            let _ = std::fs::remove_dir_all(&dir);
        }
        Ok((done?, dropped))
    }

    /// Deletes disks that no machine got. False if some is still there.
    async fn take_away(&self, files: Vec<storage::NewFile>) -> bool {
        // From here on nobody holds them.
        let paths: Vec<PathBuf> = files.into_iter().map(|f| f.path.clone()).collect();
        self.clean_leftovers().await;
        storage::aside(storage::PATIENCE, move || paths.iter().all(|p| p.symlink_metadata().is_err())).await == Some(true)
    }

    /// Fails if what the backup has does not fit where its disks go. `only` is as in `fill`.
    async fn require_room(&self, repo: &Arc<Repo>, b: &Backup, vm: &Vm, locations: &[Option<String>], only: &[usize]) -> anyhow::Result<()> {
        let disks: Vec<_> = b.disks.iter().filter(|d| is_disk(&d.name)).cloned().enumerate().filter(|(i, _)| only.is_empty() || only.contains(i)).collect();
        let repo = repo.clone();
        let sizes = blocking(move || disks.into_iter().map(|(i, d)| Ok((i, repo.data_in(&d)?))).collect::<anyhow::Result<Vec<_>>>()).await?;
        let mut needed: BTreeMap<Option<String>, u64> = BTreeMap::new();
        for (i, n) in sizes {
            // The tables of the disk are less than a thousandth of what they point to.
            *needed.entry(self.location_as(i, vm, locations)).or_default() += n + n / 1000;
        }
        for (location, n) in needed {
            let site = self.storage.site(location.as_deref()).map_err(|e| anyhow::anyhow!(e.message))?;
            let free = self.free_in(&site).await.map_err(|e| anyhow::anyhow!(e.message))?;
            fits(&storage::capital(&site.words()), n, free)?;
        }
        Ok(())
    }

    /// Creates the disks of the backup in `dir` and writes them. With `only` some of them, and then
    /// not what belongs to the machine.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn fill(self: &Arc<Self>, dir: &Path, repo: Arc<Repo>, b: &Backup, vm: &mut Vm, locations: &[Option<String>], only: &[usize], files: &mut Vec<storage::NewFile>, busy: Arc<Busy>) -> anyhow::Result<()> {
        let disks: Vec<_> = b.disks.iter().filter(|d| is_disk(&d.name)).cloned().collect();
        ensure!(!only.is_empty() || disks.len() == vm.disks.len(), "the backup does not contain all the disks");
        let wanted = |i: usize| only.is_empty() || only.contains(&i);
        let disks: Vec<_> = disks.into_iter().enumerate().filter(|(i, _)| wanted(*i)).collect();
        let whole = disks.len() == b.disks.iter().filter(|d| is_disk(&d.name)).count();
        self.require_room(&repo, b, vm, locations, only).await?;
        self.write_disks(dir, repo, b, disks, whole, vm, locations, files, busy).await
    }

    #[allow(clippy::too_many_arguments)]
    async fn write_disks(self: &Arc<Self>, dir: &Path, repo: Arc<Repo>, b: &Backup, disks: Vec<(usize, Disk)>, whole: bool, vm: &mut Vm, locations: &[Option<String>], files: &mut Vec<storage::NewFile>, busy: Arc<Busy>) -> anyhow::Result<()> {
        let mut images = vec![];
        for (i, d) in &disks {
            let i = *i;
            ensure!(d.size == vm.disks[i].size_gib << 30, "disk {i} of the backup has an unexpected size");
            let new = self.create_as(dir, i, vm, locations).await?;
            images.push(self.drive(vm.number(i), new.path.clone()).await.map_err(|e| anyhow::anyhow!(e.message))?);
            files.push(new);
        }
        let (helper, address) = self.helper(dir, &images, true).await?;
        let (b, own, targets) = (b.clone(), dir.to_path_buf(), images.clone());
        // Which one was being written, and how much of it was.
        let reached = Arc::new(Mutex::new((0, 0)));
        let (at_disk, from, all) = (reached.clone(), repo.clone(), disks.clone());
        let written = blocking(move || {
            let mut done = 0;
            for (i, (_, d)) in disks.iter().enumerate() {
                let mut c = nbd::Client::connect(&address, &format!("disk{i}"))?;
                *at_disk.lock().unwrap() = (i, 0);
                repo.restore(d, &mut |at, data| {
                    done += data.len() as u64;
                    busy.done.store(done, Ordering::Relaxed);
                    ensure!(!busy.cancelled(), "Cancelled");
                    c.write(at, data)?;
                    at_disk.lock().unwrap().1 += data.len() as u64;
                    Ok(())
                })?;
                c.flush()?;
            }
            if whole { own_state(&repo, &b, &own) } else { Ok(()) }
        })
        .await;
        let closed = helper.close().await;
        if written.as_ref().is_err_and(|e| e.downcast_ref::<nbd::Refused>().is_some_and(nbd::Refused::full)) {
            let (now, wrote) = *reached.lock().unwrap();
            let site = self.storage.site_of(&targets[now].path);
            // Those that were still to come, in the same place.
            let rest: Vec<Disk> = all.into_iter().zip(&targets).skip(now).filter(|(_, t)| Arc::ptr_eq(&self.storage.site_of(&t.path), &site)).map(|((_, d), _)| d).collect();
            let left = blocking(move || rest.iter().map(|d| from.data_in(d)).sum::<anyhow::Result<u64>>()).await.map(|n| n.saturating_sub(wrote));
            let free = self.free_in(&site).await;
            let short = left.ok().zip(free.ok()).map(|(l, f)| l.saturating_sub(f)).filter(|n| *n > 0);
            let how = short.map_or(String::new(), |n| format!(": {} more are needed", storage::size(n)));
            return Err(Full(format!("{} filled up while the backup was being written{how}", storage::capital(&site.words()))).into());
        }
        written?;
        closed
    }

    /// Where a disk of the machine in a backup goes, if it is not the data folder.
    pub(super) fn location_as(&self, i: usize, vm: &Vm, locations: &[Option<String>]) -> Option<String> {
        // One that this server does not know is of another: it goes to the data folder.
        let was = || vm.disks[i].place.as_ref().map(|p| p.location.clone()).filter(|l| self.storage.site(Some(l)).is_ok());
        storage::choice(locations, i).cloned().unwrap_or_else(was)
    }

    /// An empty disk like the one of the machine in the backup, which gets its new place.
    pub(super) async fn create_as(self: &Arc<Self>, dir: &Path, i: usize, vm: &mut Vm, locations: &[Option<String>]) -> anyhow::Result<storage::NewFile> {
        let location = self.location_as(i, vm, locations);
        let disk = NewDisk { size_gib: vm.disks[i].size_gib, bus: vm.disks[i].bus, location, encrypted: Some(vm.disks[i].encrypted) };
        let new = self.create_disk(dir, vm.number(i), &vm.settings.name, &disk).await.map_err(|e| anyhow::anyhow!(e.message))?;
        vm.disks[i].place = new.place.clone();
        Ok(new)
    }

    /// The machine as it was when it was copied.
    pub(super) fn machine_in(&self, b: &Backup, new_address: bool) -> Result<Vm> {
        if is_of_box(b) {
            return Err(Error::conflict("That is the backup of a container: it is restored, not started from the backup"));
        }
        let mut vm: Vm = serde_json::from_value(b.meta.config.clone()).context("the backup is from an incompatible version")?;
        vm.settings.validate()?;
        // They were not in the backup.
        vm.detached.clear();
        vm.tpm_place = None;
        vm.address_of = (!new_address).then(|| vm.address_of.unwrap_or(vm.id));
        if self.check_iso(&vm.settings).is_err() {
            vm.settings.iso = None;
        }
        Ok(vm)
    }

    pub(super) async fn adopt_restored(self: &Arc<Self>, dir: &Path, mut vm: Vm, id: Option<u32>, config: &Value, had: Option<had::Had>) -> Result<u32> {
        door::whole_machine(&mut vm)?;
        let guard = self.create.lock().await;
        let (original, fresh) = (vm.id, vm.address_of.is_none());
        let id = match id {
            Some(id) => self.pick_id(Some(id))?,
            None => self.pick_id(Some(vm.id)).or_else(|_| self.pick_id(None))?,
        };
        // One of its own from now on: what is written of it is of nobody else.
        let identity = Some(crate::auth::random_hex(16)?);
        let mut vm = Vm { id, identity, address_of: vm.address_of.filter(|a| *a != id), next: None, devices: vec![], detached: vec![], ..vm };
        if fresh { self.new_macs(&mut vm) } else { self.known_macs(&mut vm) }
        if id != original {
            // The machine it was copied from may still be here, and both would start with the node.
            vm.settings.autostart = None;
        }
        // Two machines with the same name would be easy to mix up.
        if self.entries().iter().any(|e| e.vm().settings.name == vm.settings.name) {
            let mut name = vm.settings.name.clone();
            name.truncate(63 - 9 - id.to_string().len());
            vm.settings.name = format!("{name}-restored{id}");
        }
        let _held = self.hold_disks(&vm)?;
        write_atomic(&dir.join("config.json"), &serde_json::to_vec_pretty(&vm)?)?;
        self.begin_number(id).await?;
        self.enter_backup(id, dir).await?;
        std::fs::rename(dir, self.vm_dir(id))?;
        let e = Entry::new(vm, None);
        *e.arriving.write().unwrap() = arrive::read(&self.vm_dir(id));
        *e.apart.write().unwrap() = copy_live::read(&self.vm_dir(id));
        self.vms.write().unwrap().insert(id, e.clone());
        self.take_had(&e, had);
        drop(guard);
        // Its cards are known at once, also by the other nodes, and somebody can put them in a group.
        self.check_ports();
        if !self.is_rehearsal(id) {
            let vm = e.vm();
            let away = vm.isolated.iter().flatten().any(net_groups::named);
            let apart = if vm.isolated.is_some() { Some(net_groups::ISOLATED) } else { e.is_apart().then_some(net_groups::NOT_JOINED) };
            self.groups_again(net_groups::Who { card: net_groups::has_card(&vm) || away, ..(&vm).into() }, config, apart).await;
        }
        Ok(id)
    }

    // ---- Automatic backups ----

    /// Machines without a recent good backup, or one that nobody has read yet. A machine that was off at its time is not skipped.
    pub async fn due(self: &Arc<Self>) -> anyhow::Result<Vec<u32>> {
        Ok(self.due_since().await?.0)
    }

    /// Also the moment of the last one that counts of each.
    async fn due_since(self: &Arc<Self>) -> anyhow::Result<(Vec<u32>, HashMap<u32, u64>)> {
        let Some(hours) = self.backup_policy().every_hours else { return Ok(Default::default()) };
        let (mut last, owners): (HashMap<u32, u64>, _) = (HashMap::new(), self.owners());
        // Also those of before the list: one may be read meanwhile.
        let mut waiting = self.checks.waiting();
        let all = self.repo(Repo::list).await?.0;
        waiting.extend(self.checks.waiting());
        let counts = |l: &Listed| is_good(&l.verified) || l.verified.is_none() && waiting.contains(&l.backup.id);
        for l in all.into_iter().filter(|l| counts(l) && !replicas::is_point(&l.backup)) {
            if let (Some(id), Of::Own) = owners.of(&l.backup) {
                let t = last.entry(id).or_default();
                *t = (*t).max(l.backup.created);
            }
        }
        // They would begin from nothing, and the drive would have everything twice. After the list,
        // which is what notices that the place changed.
        if self.first.waits().is_some() {
            return Ok(Default::default());
        }
        let all: Vec<u32> = self.entries().iter().filter(|e| e.require_arrived().is_ok()).map(|e| e.vm()).filter(|v| !v.disks.is_empty()).map(|v| v.id).chain(self.known_boxes()).collect();
        Ok((self.whose_turn(&all, &last, hours, now()), last))
    }

    pub async fn schedule_backups(self: Arc<Self>, tasks: Arc<Tasks>) {
        let mut tried: HashMap<u32, (Instant, u64)> = HashMap::new();
        loop {
            tokio::time::sleep(Duration::from_secs(60)).await;
            self.on_watch(now(), false);
            let (due, last) = self.due_since().await.unwrap_or_default();
            self.on_watch(now(), true);
            // Whoever had its turn, or has to wait for the next one, begins again from nothing.
            tried.retain(|id, _| due.contains(id));
            let end = self.stretch_ends(now());
            self.checks.round(!due.is_empty());
            for id in due {
                if end.is_some_and(|e| now() >= e) {
                    break;
                }
                if tried.get(&id).is_some_and(|t| waits_after(t, last.get(&id))) || self.checks.failed_lately(id) {
                    continue;
                }
                let (this, began, at) = (self.clone(), Instant::now(), now());
                self.turn_begins(id);
                let task = tasks.spawn("automatic backup", Some(id), "oxhive", async move { this.backup_unchecked(id).await });
                tasks.finished(task).await;
                self.on_watch(now(), true);
                if tasks.get(task).is_some_and(|t| t.state == crate::tasks::State::Ok) {
                    self.turn_took(id, began.elapsed().as_secs());
                }
                tried.insert(id, (Instant::now(), at));
            }
            self.checks.round(false);
        }
    }
}

/// Whether the last try of a machine, which ended then and had begun `at`, makes it wait. Not if its backup is there: it is due because
/// another turn has come, which may be only a moment later.
fn waits_after((ended, at): &(Instant, u64), last: Option<&u64>) -> bool {
    ended.elapsed() < RETRY && last.is_none_or(|l| l < at)
}

/// Writes what belongs to the machine and is not a disk.
pub(super) fn own_state(repo: &Repo, b: &Backup, dir: &Path) -> anyhow::Result<()> {
    let find = |name: &str| b.disks.iter().find(|d| d.name == name);
    if let Some(v) = find(VARS) {
        write_atomic(&qemu::vars_path(dir), &repo.read_all(v)?)?;
    }
    if let Some(s) = find(TPM) {
        tpm::write(dir, &repo.read_all(s)?)?;
    }
    Ok(())
}

/// The rest is what goes with them: UEFI variables and TPM.
pub(super) fn is_disk(name: &str) -> bool {
    name.starts_with("disk-")
}

pub(super) fn is_good(v: &Option<Verified>) -> bool {
    v.as_ref().is_some_and(|v| v.damaged == 0)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::model::Bus;

    const MIB: usize = 1 << 20;

    pub struct Lab(pub Arc<Manager>, pub PathBuf);

    impl Lab {
        /// Machine 100 with two disks. It has nothing to boot: the tests write for the guest.
        pub async fn new() -> Self {
            let data = std::env::temp_dir().join(format!("oxhive-lab-{}", crate::auth::random_hex(6).unwrap()));
            std::fs::create_dir_all(&data).unwrap();
            let m = Self::open(&data);
            let settings = json!({ "name": "lab", "cores": 1, "memory_mib": 64, "iso": "gone.iso", "networks": [{ "mode": "user" }, { "mode": "user" }], "autostart": {} });
            std::fs::write(data.join("iso/gone.iso"), b"x").unwrap();
            let disks = vec![NewDisk { size_gib: 1, ..Default::default() }, NewDisk { size_gib: 1, bus: Bus::Sata, ..Default::default() }];
            m.create(None, serde_json::from_value(settings).unwrap(), disks).await.unwrap();
            Self(m, data)
        }

        pub fn open(data: &Path) -> Arc<Manager> {
            Self::open_with(data, |_| ())
        }

        pub fn open_with(data: &Path, change: impl FnOnce(&mut Tools)) -> Arc<Manager> {
            Self::open_as(data, std::env::var("OXHIVE_TEST_ACCEL").unwrap_or("tcg".into()), change)
        }

        pub fn open_as(data: &Path, accel: String, change: impl FnOnce(&mut Tools)) -> Arc<Manager> {
            let mut tools = Tools::find(None).unwrap();
            change(&mut tools);
            Manager::new(data.into(), data.join("backups"), tools, vec![accel]).unwrap()
        }

        /// Writes to a disk as the guest would: `write -P 1 0 1M`. QEMU does not report failures
        /// here, so the tests always read the data afterwards.
        pub async fn guest(&self, disk: usize, io: &str) {
            let line = format!("qemu-io disk{disk} \"{io}\"");
            let e = self.0.entry(100).unwrap();
            let said = e.qmp("human-monitor-command", Some(json!({ "command-line": line }))).await.unwrap();
            // The one without disk 0 has no "disk0", and QEMU only says it here.
            assert_eq!(said, "", "{line}");
        }

        /// Writes a MiB while a disk is moved. At the end of it QEMU holds what is written until it is told to go on, and with
        /// `guest` its monitor would wait for that write without listening. `written_meanwhile` has to be called afterwards.
        pub async fn guest_meanwhile(&self, disk: usize, value: usize, mib: usize) {
            let e = self.0.entry(100).unwrap();
            let had = e.written(disk..disk + 1).await.unwrap();
            self.guest(disk, &format!("aio_write -q -P {value} {mib}M 1M")).await;
            let start = std::time::Instant::now();
            while e.written(disk..disk + 1).await.unwrap() < had + (1 << 20) {
                assert!(start.elapsed() < std::time::Duration::from_secs(120), "MiB {mib} is not written");
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        }

        /// What the guest writes by itself counts too, so the last ones may not have ended.
        pub async fn written_meanwhile(&self, disk: usize) {
            self.guest(disk, "aio_flush").await;
        }

        /// Fills the first MiB of a disk, in pieces so that a busy computer answers in time.
        pub async fn fill(&self, disk: usize, value: u8, mib: usize) {
            for at in (0..mib).step_by(8) {
                self.guest(disk, &format!("write -P {value} {at}M 8M")).await;
            }
        }

        /// What the disk of the running machine contains now, in the MiB that starts at `at`.
        async fn now(&self, disk: usize, at: usize) -> u8 {
            let e = self.0.entry(100).unwrap();
            let (address, _) = self.0.tap(&e).await.unwrap();
            let value = tokio::task::spawn_blocking(move || read(&address, disk, at)).await.unwrap();
            self.0.release(&e).await.unwrap();
            value
        }

        pub async fn same_disks(&self, a: u32, b: u32) {
            for i in 0..2 {
                let [a, b] = [a, b].map(|id| self.0.disk_file(&self.0.entry(id).unwrap().vm(), i).unwrap());
                qemu::img(&self.0.tools, ["compare".as_ref(), "-f".as_ref(), "qcow2".as_ref(), "-F".as_ref(), "qcow2".as_ref(), a.as_os_str(), b.as_os_str()]).await.unwrap();
            }
        }

        pub async fn newest(&self) -> Value {
            self.0.backups().await.unwrap()["items"][0].clone()
        }

        pub async fn end(self) {
            for e in self.0.entries() {
                if e.runtime().is_some() {
                    self.0.stop(e.vm().id).await.unwrap();
                }
            }
        }
    }

    impl Drop for Lab {
        fn drop(&mut self) {
            for e in self.0.entries() {
                if let Some(rt) = e.runtime()
                    && self.0.probe(rt.pid).is_some()
                    && crate::process::send(rt.pid, sysinfo::Signal::Kill)
                {
                    crate::process::wait(Pid::from_u32(rt.pid));
                }
            }
            let _ = std::fs::remove_dir_all(&self.1);
        }
    }

    pub fn read(address: &nbd::Address, disk: usize, at: usize) -> u8 {
        let mut c = nbd::Client::connect(address, &format!("disk{disk}")).unwrap();
        let mut buf = vec![0; MIB];
        c.read(at as u64, &mut buf).unwrap();
        assert!(buf.iter().all(|b| *b == buf[0]));
        buf[0]
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_copy_does_not_see_what_the_guest_writes_later() {
        let lab = Lab::new().await;
        lab.0.start(100).await.unwrap();
        lab.guest(0, "write -P 1 0 2M").await;
        lab.guest(1, "write -P 2 0 2M").await;
        let e = lab.0.entry(100).unwrap();
        let before: Vec<_> = e.block_devices(2).await.unwrap().into_iter().map(|d| d.node).collect();
        let (address, rest) = lab.0.tap(&e).await.unwrap();
        assert!(rest.unwrap_err().contains("no guest agent"));
        assert_eq!(e.qmp("query-status", None).await.unwrap()["status"], "running");
        lab.guest(0, "write -P 9 0 8M").await;
        lab.guest(1, "write -z 0 1M").await;
        let a = address.clone();
        tokio::task::spawn_blocking(move || {
            assert_eq!((read(&a, 0, 0), read(&a, 0, MIB), read(&a, 0, 4 * MIB)), (1, 1, 0));
            assert_eq!((read(&a, 1, 0), read(&a, 1, MIB)), (2, 2));
        })
        .await
        .unwrap();
        assert_eq!(lab.0.zeros(&address, 0).await.unwrap(), [(2 * MIB as u64, 1 << 30)]);

        lab.0.release(&e).await.unwrap();
        let after: Vec<_> = e.block_devices(2).await.unwrap().into_iter().map(|d| d.node).collect();
        assert_eq!(before, after, "the disks are connected as before");
        assert_eq!((lab.now(0, 0).await, lab.now(0, 7 * MIB).await, lab.now(1, 0).await, lab.now(1, MIB).await), (9, 9, 0, 2));
        assert!(!lab.0.fleece(100, 0).exists());
        lab.end().await;
    }

    #[test]
    fn a_disk_in_pieces_does_not_fill_the_memory() {
        const K: u64 = 1 << 10;
        let mut z = Zeros::default();
        // Every other piece of 64 KiB of 1 TiB, and now and then a large one, which QEMU says in two parts.
        for i in 0..8 << 20 {
            let at = i * 128 * K;
            z.add(at, at + 64 * K);
            if i % 1000 == 0 {
                z.add(at + 64 * K, at + 128 * K);
            }
            assert!(z.all.len() <= HOLES);
        }
        assert!(z.all.capacity() <= 2 * HOLES);
        assert!(z.all.windows(2).all(|w| w[0].1 < w[1].0), "sorted and apart");
        for i in (0..8 << 20).step_by(1000) {
            let at = i * 128 * K;
            assert!(z.all.binary_search(&(at, at + 192 * K)).is_ok(), "the large ones are all there: {i}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn says_when_the_drive_could_not_keep_up() {
        let lab = Lab::new().await;
        lab.0.start(100).await.unwrap();
        let e = lab.0.entry(100).unwrap();
        // What is overwritten goes to a drive that takes 100 kB per second.
        let room = lab.0.fleece(100, 9);
        std::fs::create_dir_all(room.parent().unwrap()).unwrap();
        qemu::img(&lab.0.tools, ["create".as_ref(), "-q".as_ref(), "-f".as_ref(), "qcow2".as_ref(), room.as_os_str(), "1M".as_ref()]).await.unwrap();
        e.qmp("object-add", Some(json!({ "qom-type": "throttle-group", "id": "slow", "limits": { "bps-write": 100_000 } }))).await.unwrap();
        for node in [
            json!({ "driver": "null-co", "node-name": "disk", "size": 1 << 20, "read-zeroes": true }),
            json!({ "driver": "throttle", "node-name": "room", "throttle-group": "slow", "file": { "driver": "qcow2", "file": { "driver": "file", "filename": room.to_string_lossy() } } }),
            json!({ "driver": "copy-before-write", "node-name": "filter", "file": "disk", "target": "room", "on-cbw-error": "break-snapshot", "cbw-timeout": 1 }),
            json!({ "driver": "snapshot-access", "node-name": "frozen", "file": "filter" }),
        ] {
            e.qmp("blockdev-add", Some(node)).await.unwrap();
        }
        let address = share_address(&lab.0.vm_dir(100)).unwrap();
        for (cmd, args) in share_commands(&address, &["frozen".into()], false) {
            e.qmp(cmd, Some(args)).await.unwrap();
        }
        assert!(!lab.0.lost_its_place(&address, 1).await);
        // The first one is let through, and the next one waits for it.
        for io in ["write 0 512k", "write 512k 64k"] {
            e.qmp("human-monitor-command", Some(json!({ "command-line": format!("qemu-io filter \"{io}\"") }))).await.unwrap();
        }
        assert!(lab.0.lost_its_place(&address, 1).await, "{:?}", lab.0.zeros(&address, 0).await);
        assert_eq!(e.qmp("query-status", None).await.unwrap()["status"], "running");
        e.qmp("nbd-server-stop", None).await.unwrap();
        let said = lab.0.set_aside_failed(&lab.0.vm_dir(100), 10, &anyhow::anyhow!("x")).message;
        assert!(said.contains("lost nothing") && said.contains("10 seconds"), "{said}");
        lab.end().await;
    }

    #[test]
    fn asks_each_qemu_for_a_wait_that_it_can_count() {
        let of = |major: u64, minor: u64| guest_wait(&json!({ "qemu": { "major": major, "minor": minor, "micro": 2 } }));
        assert_eq!([of(8, 2), of(9, 0), of(9, 1), of(10, 0), of(11, 0), guest_wait(&Value::Null)], [4, 4, 10, 10, 10, 4]);
    }

    /// The program itself, because it is its counting what went wrong: with 10 s, one before 9.1 gave up after 1.4.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_write_that_waits_for_two_seconds_does_not_end_the_backup() {
        let lab = Lab::new().await;
        lab.0.start(100).await.unwrap();
        let e = lab.0.entry(100).unwrap();
        let wait = guest_wait(&e.qmp("query-version", None).await.unwrap());
        let room = lab.0.fleece(100, 9);
        std::fs::create_dir_all(room.parent().unwrap()).unwrap();
        qemu::img(&lab.0.tools, ["create".as_ref(), "-q".as_ref(), "-f".as_ref(), "qcow2".as_ref(), room.as_os_str(), "1M".as_ref()]).await.unwrap();
        e.qmp("object-add", Some(json!({ "qom-type": "throttle-group", "id": "slow", "limits": { "bps-write": 100_000 } }))).await.unwrap();
        for node in [
            json!({ "driver": "null-co", "node-name": "disk", "size": 1 << 20, "read-zeroes": true }),
            json!({ "driver": "throttle", "node-name": "room", "throttle-group": "slow", "file": { "driver": "qcow2", "file": { "driver": "file", "filename": room.to_string_lossy() } } }),
            json!({ "driver": "copy-before-write", "node-name": "filter", "file": "disk", "target": "room", "on-cbw-error": "break-snapshot", "cbw-timeout": wait }),
            json!({ "driver": "snapshot-access", "node-name": "frozen", "file": "filter" }),
        ] {
            e.qmp("blockdev-add", Some(node)).await.unwrap();
        }
        let address = share_address(&lab.0.vm_dir(100)).unwrap();
        for (cmd, args) in share_commands(&address, &["frozen".into()], false) {
            e.qmp(cmd, Some(args)).await.unwrap();
        }
        let write = async |io: &str| {
            let began = Instant::now();
            e.qmp("human-monitor-command", Some(json!({ "command-line": format!("qemu-io filter \"{io}\"") }))).await.unwrap();
            began.elapsed()
        };
        // The first one is let through, and the next one waits for its 2.6 s.
        write("write 0 256k").await;
        let took = write("write 256k 64k").await;
        assert!(took > Duration::from_secs(2), "it had to wait: {took:?}");
        assert!(!lab.0.lost_its_place(&address, 1).await, "given up after {took:?}, with {wait} s asked for");
        e.qmp("nbd-server-stop", None).await.unwrap();
        lab.end().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_new_server_undoes_what_a_dead_one_left() {
        let lab = Lab::new().await;
        lab.0.start(100).await.unwrap();
        let e = lab.0.entry(100).unwrap();
        let nodes = |e: Arc<Entry>| async move { e.block_devices(2).await.unwrap().into_iter().map(|d| d.node).collect::<Vec<_>>() };
        let before = nodes(e.clone()).await;
        let _ = lab.0.tap(&e).await.unwrap();
        lab.guest(0, "write -P 5 0 1M").await;
        // The worst moment: with the machine paused by us.
        e.qmp("stop", None).await.unwrap();
        let file = lab.0.vm_dir(100).join("tapped.json");
        let mut t: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        t["resume"] = json!(true);
        std::fs::write(&file, t.to_string()).unwrap();
        lab.0.disconnect().await;

        let second = Lab::open(&lab.1);
        second.adopt().await;
        let e2 = second.entry(100).unwrap();
        assert_eq!(nodes(e2.clone()).await, before);
        assert_eq!(e2.qmp("query-status", None).await.unwrap()["status"], "running");
        assert!(!file.exists());
        second.disconnect().await;
        assert_eq!(lab.now(0, 0).await, 5);
        lab.end().await;
    }

    /// While the guest came to rest, which a Windows does in half a minute, or between a disk and the next one.
    #[tokio::test(flavor = "multi_thread")]
    async fn one_cut_before_the_filters_are_put_does_not_end_the_machine() {
        let lab = Lab::new().await;
        lab.0.start(100).await.unwrap();
        let e = lab.0.entry(100).unwrap();
        let nodes = async || e.block_devices(2).await.unwrap().into_iter().map(|d| (d.qdev, d.node)).collect::<Vec<_>>();
        let before = nodes().await;
        // The last ones, as if the disks had changed places meanwhile.
        for (filters, turned) in [(0, false), (1, false), (0, true), (1, true)] {
            let mut disks: Vec<_> = before.iter().map(|(d, n)| Tap { device: d.clone(), node: n.clone() }).collect();
            if turned {
                disks.reverse();
            }
            let taps = Tapped { disks, resume: true };
            lab.0.save_taps(100, &taps).unwrap();
            for Tap { device, node } in taps.disks.iter().take(filters) {
                e.qmp("blockdev-add", Some(json!({ "driver": "null-co", "node-name": "aside0", "size": 1 << 30 }))).await.unwrap();
                e.qmp("blockdev-add", Some(json!({ "driver": "copy-before-write", "node-name": "filter0", "file": node, "target": "aside0" }))).await.unwrap();
                e.qmp("qom-set", Some(json!({ "path": device, "property": "drive", "value": "filter0" }))).await.unwrap();
            }
            lab.0.release(&e).await.unwrap();
            assert_eq!(nodes().await, before);
            assert_eq!(e.qmp("query-status", None).await.unwrap()["status"], "running");
        }
        lab.end().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn backs_up_and_restores_running_and_stopped_machines() {
        let lab = Lab::new().await;
        lab.0.start(100).await.unwrap();
        lab.guest(0, "write -P 3 5M 3M").await;
        lab.guest(1, "write -P 4 1000M 1M").await;
        lab.0.backup(100, false).await.unwrap();
        let live = lab.newest().await;
        assert_eq!((&live["vm"], &live["read"], &live["verified"]["damaged"]), (&json!(100), &json!(4 * MIB), &json!(0)));
        lab.0.stop(100).await.unwrap();

        // The disc it had is gone, so the new machine starts without one.
        std::fs::remove_file(lab.1.join("iso/gone.iso")).unwrap();
        let id = live["id"].as_str().unwrap().to_string();
        let new = lab.0.restore_backup(id.clone(), None, false, vec![]).await.unwrap();
        assert_eq!(new, 101, "the original is never overwritten");
        lab.same_disks(100, 101).await;
        let (original, mut copy) = (lab.0.entry(100).unwrap().vm(), lab.0.entry(101).unwrap().vm());
        let macs = |vm: &Vm| vm.settings.networks.iter().map(|c| vm.mac(c)).collect::<Vec<_>>();
        assert_eq!(macs(&copy).len(), 2);
        assert_eq!(macs(&copy), macs(&original), "the guest finds the network cards it knows");
        assert_eq!((original.settings.autostart.is_some(), copy.settings.autostart), (true, None), "only the original starts with the node");
        // Pretends that the original is running, connected to a bridge.
        let e = lab.0.entry(100).unwrap();
        copy.settings.networks[1].network = Network::Bridge { bridge: "br0".into(), tap: None };
        e.vm.write().unwrap().settings.networks = copy.settings.networks.clone();
        let qmp = Endpoint::Tcp(1);
        *e.runtime.write().unwrap() = Some(Runtime { pid: u32::MAX, qmp, status: "running".into(), cpu: 0., memory: 0, started: 0, confinement: None, nat: None, folders: vec![], held: false, level: None });
        assert_eq!(lab.0.address_clash(&copy), Some((100, macs(&copy)[1].clone())), "both cannot run on a bridge");
        let mut alone = copy.clone();
        alone.settings.networks.swap_remove(1);
        assert_eq!(lab.0.address_clash(&alone), None, "behind NAT they do not see each other");
        *e.runtime.write().unwrap() = None;
        *e.vm.write().unwrap() = original;
        assert_eq!(lab.0.address_clash(&copy), None);
        let other = lab.0.restore_backup(id.clone(), None, true, vec![]).await.unwrap();
        let other_macs = macs(&lab.0.entry(other).unwrap().vm());
        assert!(other_macs.iter().all(|m| !macs(&copy).contains(m)));
        lab.0.delete(other).await.unwrap();
        let copy = lab.0.entry(101).unwrap().vm().settings;
        assert_eq!((copy.iso, copy.name.as_str()), (None, "lab-restored101"));
        assert!(lab.0.restore_backup(id.clone(), Some(100), false, vec![]).await.is_err());
        lab.0.start(101).await.unwrap();
        lab.0.stop(101).await.unwrap();

        lab.0.backup(100, false).await.unwrap();
        assert_eq!(lab.newest().await["added"], 0, "nothing changed since the previous one");
        lab.0.delete(100).await.unwrap();
        assert_eq!(lab.0.restore_backup(id, None, true, vec![]).await.unwrap(), 100, "its old id is free again");
        assert_eq!(lab.0.entry(100).unwrap().vm().settings.name, "lab");
        lab.same_disks(100, 101).await;
        let left: Vec<_> = std::fs::read_dir(lab.1.join("vms")).unwrap().map(|f| f.unwrap().file_name()).collect();
        assert_eq!(left.len(), 2, "{left:?}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn restores_a_backup_from_when_there_was_a_single_card() {
        let lab = Lab::new().await;
        let config = json!({ "id": 258, "disks": [], "settings": { "name": "old", "cores": 1, "memory_mib": 64,
            "network": { "mode": "user", "forwards": [{ "host": 2222, "guest": 22 }] } } });
        let meta = Meta { owner: "258".into(), label: "old".into(), automatic: false, config };
        let id = lab.0.repo(move |r| r.create(meta, vec![], &mut |_| Ok(()))).await.unwrap().id;
        assert_eq!(lab.0.restore_backup(id, Some(300), false, vec![]).await.unwrap(), 300);
        let vm = lab.0.entry(300).unwrap().vm();
        assert_eq!(vm.mac(&vm.settings.networks[0]), "52:54:00:00:01:02");
        assert_eq!(vm.settings.forwards().next().unwrap().host, 2222);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_machine_can_be_stopped_during_a_backup() {
        let lab = Lab::new().await;
        lab.0.start(100).await.unwrap();
        lab.fill(0, 6, 512).await;
        let m = lab.0.clone();
        let task = tokio::spawn(async move { m.backup(100, false).await });
        let e = lab.0.entry(100).unwrap();
        while e.busy.lock().unwrap().as_ref().is_none_or(|b| b.done.load(Ordering::Relaxed) == 0) {
            assert!(!task.is_finished());
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let refused = lab.0.snapshot_create(100, "x").await.unwrap_err().message;
        assert!(refused.contains("backup"), "{refused}");
        lab.0.stop(100).await.unwrap();
        let err = task.await.unwrap().unwrap_err().message;
        assert!(err.contains("switched off"), "{err}");
        assert_eq!(lab.0.backups().await.unwrap()["items"], json!([]));
        lab.0.start(100).await.unwrap();

        // And cancelling leaves everything ready for the next one.
        let m = lab.0.clone();
        let task = tokio::spawn(async move { m.backup(100, false).await });
        while lab.0.cancel_backup(100).is_err() {
            assert!(!task.is_finished());
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(task.await.unwrap().unwrap_err().message.contains("cancelled"));
        lab.fill(0, 7, 512).await;
        lab.0.backup(100, false).await.unwrap();
        lab.end().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn snapshots_of_a_running_machine() {
        let lab = Lab::new().await;
        lab.0.start(100).await.unwrap();
        lab.guest(0, "write -P 1 0 1M").await;
        lab.guest(1, "write -P 1 0 1M").await;
        lab.0.snapshot_create(100, "live").await.unwrap();
        assert!(lab.0.snapshot_create(100, "live").await.is_err());
        lab.guest(0, "write -P 2 0 1M").await;
        lab.guest(1, "write -P 2 0 1M").await;
        assert_eq!((lab.now(0, 0).await, lab.now(1, 0).await), (2, 2));
        lab.0.snapshot_create(100, "later").await.unwrap();
        lab.0.snapshot_delete(100, "later").await.unwrap();
        let names: Vec<_> = lab.0.snapshots(100).await.unwrap().into_iter().map(|s| s.name).collect();
        assert_eq!(names, ["live"]);
        assert!(lab.0.snapshot_rollback(100, "live").await.is_err(), "going back needs the machine stopped");
        lab.0.stop(100).await.unwrap();
        lab.0.snapshot_rollback(100, "live").await.unwrap();
        lab.0.start(100).await.unwrap();
        assert_eq!((lab.now(0, 0).await, lab.now(1, 0).await), (1, 1));
        lab.end().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn keeps_only_the_newest_automatic_copies() {
        let lab = Lab::new().await;
        assert!(lab.0.due().await.unwrap().is_empty(), "off by default");
        assert!(lab.0.set_backup_policy(Policy { every_hours: Some(0), ..Default::default() }).is_err());
        lab.0.set_backup_policy(Policy { every_hours: Some(24), keep: oxhive_backup::retention::Keep::last(2), protect_days: None }).unwrap();
        assert_eq!(lab.0.due().await.unwrap(), [100]);
        lab.0.backup(100, false).await.unwrap();
        assert!(lab.0.due().await.unwrap().is_empty());
        for _ in 0..4 {
            lab.0.backup(100, true).await.unwrap();
        }
        let list = lab.0.backups().await.unwrap()["items"].as_array().unwrap().clone();
        let automatic = list.iter().filter(|b| b["automatic"] == true).count();
        assert_eq!((list.len(), automatic), (3, 2), "the manual one stays");
    }

    #[test]
    fn a_turn_that_comes_just_after_a_backup_is_not_lost() {
        let tried = (Instant::now(), 1000);
        assert!(waits_after(&tried, None) && waits_after(&tried, Some(&999)), "it failed, so it is not tried again each minute");
        assert!(!waits_after(&tried, Some(&1000)) && !waits_after(&tried, Some(&1060)), "it was made, and now it is another turn");
    }

    fn ids(all: &Value, what: impl Fn(&Value) -> bool) -> Vec<String> {
        all["items"].as_array().unwrap().iter().filter(|b| what(b)).map(|b| b["id"].as_str().unwrap().into()).collect()
    }

    /// Whose the backups are, sorted: two may be of the same second.
    async fn whose(m: &Arc<Manager>) -> Vec<String> {
        let mut all: Vec<String> = m.backups().await.unwrap()["items"].as_array().unwrap().iter().map(|b| b["of"].as_str().unwrap().into()).collect();
        all.sort();
        all
    }

    fn only_one() -> Policy {
        Policy { every_hours: Some(24), keep: oxhive_backup::retention::Keep::last(1), protect_days: None }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_number_used_again_does_not_take_the_backups_of_the_old_machine() {
        let lab = Lab::new().await;
        let m = &lab.0;
        m.set_backup_policy(only_one()).unwrap();
        m.backup(100, true).await.unwrap();
        let old = lab.newest().await["id"].as_str().unwrap().to_string();
        let first = m.entry(100).unwrap().vm().identity;
        m.delete(100).await.unwrap();
        let settings = serde_json::from_value(json!({ "name": "other", "cores": 1, "memory_mib": 64, "networks": [] })).unwrap();
        let new = m.create(None, settings, vec![NewDisk { size_gib: 1, ..Default::default() }]).await.unwrap();
        assert_eq!(new, 100, "the number is given again");
        assert_eq!(m.due().await.unwrap(), [100], "the backup of the old one is not of this one");
        for _ in 0..3 {
            m.backup(100, true).await.unwrap();
        }
        assert_eq!(whose(m).await, ["earlier", "own"], "its own are limited as always");
        assert!(m.due().await.unwrap().is_empty());

        // The original may still be alive in another place, so a restored one is another.
        let restored = m.restore_backup(old.clone(), None, false, vec![]).await.unwrap();
        let its = m.entry(restored).unwrap().vm().identity;
        assert!(first.is_some() && its.is_some() && its != first);
        m.backup(restored, true).await.unwrap();
        assert_ne!(m.entry(restored).unwrap().vm().identity, first, "not even when the original was deleted");
        assert_eq!(whose(m).await, ["earlier", "own", "own"]);
        m.delete_backup(Place::First, old).await.unwrap();
        assert_eq!(whose(m).await, ["own", "own"], "by hand it can be deleted");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn another_server_with_the_same_repository_keeps_its_backups() {
        let (a, b) = (Lab::new().await, Lab::new().await);
        let other = Manager::new(b.1.clone(), a.1.join("backups"), Tools::find(None).unwrap(), vec!["tcg".into()]).unwrap();
        for m in [&a.0, &other] {
            m.set_backup_policy(only_one()).unwrap();
        }
        a.0.backup(100, true).await.unwrap();
        assert_eq!(other.due().await.unwrap(), [100], "it is the 100 of the other server");
        for _ in 0..2 {
            other.backup(100, true).await.unwrap();
        }
        assert_eq!(whose(&other).await, ["earlier", "own"]);
        a.0.backup(100, true).await.unwrap();
        assert_eq!(a.0.backups().await.unwrap()["items"].as_array().unwrap().len(), 2, "one of each");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn those_from_before_machines_had_an_identity_stay_and_it_is_told() {
        let lab = Lab::new().await;
        lab.0.set_backup_policy(only_one()).unwrap();
        let meta = Meta { owner: "100".into(), label: "lab".into(), automatic: true, config: json!({ "id": 100 }) };
        let made = move |r: &Repo| { let b = r.create(meta, vec![], &mut |_| Ok(()))?; r.verify(&b.id, &mut |_| Ok(()))?; Ok(b.id) };
        let old = lab.0.repo(made).await.unwrap();
        assert_eq!(lab.0.due().await.unwrap(), [100], "nobody knows whether it is of this one");
        for _ in 0..2 {
            lab.0.backup(100, true).await.unwrap();
        }
        assert_eq!(whose(&lab.0).await, ["own", "unknown"]);
        assert_eq!(ids(&lab.0.backups().await.unwrap(), |b| b["of"] == "unknown"), [old]);
    }

    /// The first version with identities did only this: a field in the machine, and so in its backups.
    #[tokio::test(flavor = "multi_thread")]
    async fn knows_the_backups_of_the_first_version_with_identities() {
        let lab = Lab::new().await;
        let file = lab.1.join("vms/100/config.json");
        let mut config: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        config["identity"] = json!("0123456789abcdef0123456789abcdef");
        config.as_object_mut().unwrap().remove("isolated");
        std::fs::write(&file, config.to_string()).unwrap();
        config[AT_REST] = json!(false);
        let meta = Meta { owner: "100".into(), label: "lab".into(), automatic: true, config };
        let made = move |r: &Repo| { let b = r.create(meta, vec![], &mut |_| Ok(()))?; r.verify(&b.id, &mut |_| Ok(()))?; Ok(b.id) };
        lab.0.repo(made).await.unwrap();

        let m = Lab::open(&lab.1);
        m.set_backup_policy(only_one()).unwrap();
        assert_eq!(whose(&m).await, ["own"]);
        assert!(m.due().await.unwrap().is_empty(), "it counts as a backup of this machine");
        m.backup(100, true).await.unwrap();
        assert_eq!(whose(&m).await, ["own"], "and its rule deletes it");
    }

    #[test]
    fn says_what_does_not_fit() {
        assert!(fits("Location nas", 5 << 30, 5 << 30).is_ok());
        let e = fits("Location nas", 3 << 30, 407 << 20).unwrap_err();
        assert_eq!(e.to_string(), "Location nas does not have enough free space: the backup writes 3.0 GiB and 407 MiB are free, so 2.6 GiB more are needed. Nothing was written");
        assert_eq!(Error::from(e).status, axum::http::StatusCode::CONFLICT);
    }

    /// `OXHIVE_TEST_FEW` is an empty folder in a file system for some 200 files.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs a file system where few files fit"]
    async fn a_place_says_how_many_files_fit() {
        let few = PathBuf::from(std::env::var_os("OXHIVE_TEST_FEW").expect("OXHIVE_TEST_FEW"));
        let lab = Lab::new().await;
        let m = lab.0.clone();
        let (left, all) = storage::files_left(&few).unwrap();
        assert!(0 < left && left < all && all <= 512, "{left} of {all}");
        let folder = few.join("machines");
        std::fs::create_dir(&folder).unwrap();
        m.add_location("few", folder.to_str().unwrap()).await.unwrap();
        m.look_at_storage().await;
        let seen = |m: &Manager| m.storage_seen().iter().find(|l| l["name"] == "few").unwrap()["files_left"].clone();
        let before = seen(&m)[0].as_u64().unwrap();
        (0..20).for_each(|i| std::fs::write(few.join(i.to_string()), "").unwrap());
        m.look_at_storage().await;
        assert_eq!(seen(&m), json!([before - 20, all]));
    }

    /// `OXHIVE_TEST_SMALL` is an empty folder in a file system of about 60 MiB.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs a small file system"]
    async fn a_restore_that_does_not_fit_says_where_and_leaves_nothing() {
        let small = PathBuf::from(std::env::var_os("OXHIVE_TEST_SMALL").expect("OXHIVE_TEST_SMALL"));
        let lab = Lab::new().await;
        let m = lab.0.clone();
        m.start(100).await.unwrap();
        lab.fill(0, 1, 48).await;
        m.stop(100).await.unwrap();
        m.backup(100, false).await.unwrap();
        let backup = lab.newest().await["id"].as_str().unwrap().to_string();
        let folder = small.join("machines");
        std::fs::create_dir(&folder).unwrap();
        m.add_location("small", folder.to_str().unwrap()).await.unwrap();
        std::fs::write(small.join("full"), vec![1; 40 << 20]).unwrap();
        fn disks(folder: &Path) -> usize {
            std::fs::read_dir(folder).unwrap().map(|f| f.unwrap().path()).map(|p| if p.is_dir() { disks(&p) } else { usize::from(p.extension().is_some_and(|e| e == "qcow2")) }).sum()
        }
        let place = vec![Some("small".to_string())];
        let e = m.restore_backup(backup.clone(), None, true, place.clone()).await.unwrap_err();
        println!("{e}");
        assert!(e.message.starts_with("Location small does not have enough free space") && e.message.ends_with("Nothing was written"), "{e}");

        // Somebody else takes the room once it began.
        let repo = m.first.get().unwrap();
        let b = repo.get(&backup).unwrap();
        let mut vm = m.machine_in(&b, true).unwrap();
        let dir = m.building().unwrap();
        let all: Vec<_> = b.disks.iter().filter(|d| is_disk(&d.name)).cloned().enumerate().collect();
        let mut files = vec![];
        let e = m.write_disks(&dir.0, repo, &b, all, true, &mut vm, &place, &mut files, Default::default()).await.unwrap_err();
        println!("{e:#}");
        assert!(e.is::<Full>() && e.to_string().starts_with("Location small filled up while the backup was being written: ") && e.to_string().ends_with(" more are needed"), "{e:#}");
        assert_eq!((files.len(), disks(&folder)), (2, 2));
        assert!(m.take_away(files).await);
        assert_eq!(disks(&folder), 0);

        std::fs::remove_file(small.join("full")).unwrap();
        // The system may take a moment to give back what a program that has just ended had open.
        let start = Instant::now();
        while storage::free_space(&small).unwrap() < 55 << 20 {
            assert!(start.elapsed().as_secs() < 10, "something still has what was deleted: {} are free", storage::size(storage::free_space(&small).unwrap()));
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        println!("all the room is back after {:?}", start.elapsed());
        let new = m.restore_backup(backup, None, true, place).await.unwrap();
        assert_eq!(disks(&folder), 2);
        m.delete(new).await.unwrap();
        lab.end().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn does_not_replace_a_repository_that_is_not_connected() {
        let lab = Lab::new().await;
        lab.0.backup(100, false).await.unwrap();
        std::fs::rename(lab.1.join("backups"), lab.1.join("unplugged")).unwrap();
        std::fs::create_dir(lab.1.join("backups")).unwrap(); // an empty mount point
        assert!(lab.0.backup(100, false).await.unwrap_err().message.contains("connected"));
        assert_eq!(std::fs::read_dir(lab.1.join("backups")).unwrap().count(), 0);
    }
}
