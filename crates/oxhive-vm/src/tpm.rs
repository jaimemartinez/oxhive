//! A TPM 2.0 for each machine: a `swtpm` process of its own, with its state in the folder of the
//! machine. Like QEMU, it outlives the server; it ends by itself when QEMU closes the connection.
//!
//! What it stores is the identity of the machine and the keys it has sealed: whoever has a copy
//! can open what the guest encrypted with it.

use crate::manager::write_atomic;
use crate::confine::{Mode, Program};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;
use sysinfo::Signal;
#[cfg(not(target_os = "linux"))]
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

#[cfg(target_os = "linux")]
pub mod keeper;
pub mod volume;

pub const MISSING: &str = if cfg!(target_os = "linux") {
    "This node cannot provide a TPM: install the package swtpm and restart Oxhive"
} else {
    "This node cannot provide a TPM: it is only available on Linux"
};

const START: Duration = Duration::from_secs(10);
/// Much more than any state takes up.
pub const LARGEST: u64 = 1 << 20;
const STEP: Duration = Duration::from_millis(50);

pub fn find() -> Option<PathBuf> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join("swtpm")).find(|p| p.is_file())
}

pub fn socket_path(vm_dir: &Path) -> PathBuf {
    vm_dir.join("tpm.sock")
}

/// The name is the one swtpm gives it.
pub fn state_path(vm_dir: &Path) -> PathBuf {
    vm_dir.join("tpm").join("tpm2-00.permall")
}

/// Where its state is kept, whole after a cut. That of `swtpm` is only what it works with.
pub fn volume_path(vm_dir: &Path) -> PathBuf {
    vm_dir.join("tpm-volume")
}

/// A volume, for whoever keeps the state in it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Place {
    File(PathBuf),
    /// A disk of the store, by the session of this start.
    Store { socket: PathBuf, session: String },
}

/// The one of a machine that keeps it beside its disks, where other nodes find it (`manager/tpm_place.rs`), instead of in its folder.
#[derive(Clone, Debug)]
pub struct Beside {
    pub place: Place,
    pub identity: String,
    /// The machine is on its way here, and its TPM with its memory: another node has the volume until `take`.
    pub waits: bool,
}

#[cfg(target_os = "linux")]
impl Beside {
    /// Fails if somebody else has it. `None` if it has never been started.
    pub fn read(&self) -> Result<Option<Vec<u8>>> {
        let state = volume::look(&mut self.place.open()?, &self.identity)?;
        Ok(Some(state.bytes).filter(|b| !b.is_empty()))
    }

    /// Another state, on purpose. Its number goes on from the one that there was.
    pub fn write(&self, by: &str, state: &[u8]) -> Result<()> {
        let (mut v, was) = volume::Volume::open(self.place.open()?, &self.identity)?;
        if was.bytes != state {
            v.save(by, state)?;
            v.settle()?;
        }
        Ok(())
    }

    /// There was nothing there.
    pub fn create(&self, by: &str, state: &[u8]) -> Result<()> {
        match &self.place {
            Place::File(p) => {
                std::fs::create_dir_all(p.parent().context("no folder")?)?;
                keeper::create(p, &self.identity, by, state)
            }
            Place::Store { .. } => volume::Volume::create(self.place.open()?, &self.identity, by, state).map(drop),
        }
    }
}

#[cfg(not(target_os = "linux"))]
impl Beside {
    pub fn read(&self) -> Result<Option<Vec<u8>>> {
        bail!(MISSING)
    }

    pub fn write(&self, _: &str, _: &[u8]) -> Result<()> {
        bail!(MISSING)
    }

    pub fn create(&self, _: &str, _: &[u8]) -> Result<()> {
        bail!(MISSING)
    }
}

/// Where the guard of the machine, and this server, find what keeps its TPM.
pub const ASKS: &str = "tpm-ask.sock";

/// Another node takes the volume once this returns well. The machine is stopped.
#[cfg(target_os = "linux")]
pub async fn let_go(vm_dir: &Path) -> Result<()> {
    ask(vm_dir, keeper::LET_GO).await
}

/// The volume is of this node now, with the state that the TPM has here.
#[cfg(target_os = "linux")]
pub async fn take(vm_dir: &Path) -> Result<()> {
    ask(vm_dir, keeper::TAKE).await
}

#[cfg(target_os = "linux")]
async fn ask(vm_dir: &Path, what: &[u8]) -> Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let talk = async {
        let mut s = tokio::net::UnixStream::connect(vm_dir.join(ASKS)).await?;
        s.write_all(what).await?;
        let mut said = vec![];
        s.take(4096).read_to_end(&mut said).await?;
        anyhow::Ok(said)
    };
    let said = tokio::time::timeout(START, talk).await.context("the TPM does not answer")?.context("the TPM does not answer")?;
    if said != keeper::YES {
        bail!("{}", if said.is_empty() { "the TPM ended".into() } else { String::from_utf8_lossy(&said) });
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
pub async fn let_go(_: &Path) -> Result<()> {
    bail!(MISSING)
}

#[cfg(not(target_os = "linux"))]
pub async fn take(_: &Path) -> Result<()> {
    bail!(MISSING)
}

/// In its folder it can only be of its machine, whose identity may change.
const HERE: &str = "here";
/// What a version without a volume writes when it starts a TPM, and this one does not.
const BEFORE: &str = "tpm.log";
pub const LOG: &str = "tpm-keeper.log";

/// What `swtpm` works with. While it runs, the same that is kept or what is about to be.
pub fn worked_with(vm_dir: &Path) -> Result<Option<Vec<u8>>> {
    match crate::manager::read_up_to(&state_path(vm_dir), LARGEST) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).context("cannot read the state of the TPM"),
    }
}

#[cfg(target_os = "linux")]
fn kept(vm_dir: &Path) -> Result<Option<Vec<u8>>> {
    let mut f = match std::fs::File::open(volume_path(vm_dir)) {
        Ok(f) => f,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).context("cannot read the state of the TPM"),
    };
    // While it runs, it may be found when one of its two places is being written and the other was just before.
    let mut tries = 0;
    loop {
        match volume::look(&mut f, HERE) {
            Ok(s) => return Ok(Some(s.bytes)),
            Err(e) if tries == 5 => return Err(e),
            Err(_) => std::thread::sleep(Duration::from_millis(20)),
        }
        tries += 1;
    }
}

#[cfg(not(target_os = "linux"))]
fn kept(_: &Path) -> Result<Option<Vec<u8>>> {
    Ok(None)
}

/// `None` if it has never been started. Also while it runs: what the machine was told to be kept is in it.
pub fn read(vm_dir: &Path) -> Result<Option<Vec<u8>>> {
    let some = |b: Vec<u8>| Some(b).filter(|b| !b.is_empty());
    let Some(kept) = kept(vm_dir)? else { return worked_with(vm_dir) };
    // An earlier version may have used it since, and knows nothing of the volume: it was the last one to start it, or it
    // changed it with the machine off. After a cut, what differs is only what nobody was told to be kept.
    let left_by_it = vm_dir.join(BEFORE).exists() || !vm_dir.join("tpm").join("running").exists();
    match worked_with(vm_dir)? {
        Some(now) if left_by_it && now != kept => Ok(some(now)),
        _ => Ok(some(kept)),
    }
}

/// It is somewhere else now, or was used in another node since: nothing here speaks of it any more. Only with the machine stopped.
pub fn forget(vm_dir: &Path) -> std::io::Result<()> {
    let files = [state_path(vm_dir), vm_dir.join("tpm").join("running"), volume_path(vm_dir), vm_dir.join(BEFORE)];
    for f in files {
        match std::fs::remove_file(f) {
            Err(e) if e.kind() != ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    Ok(())
}

/// Only with the machine stopped.
pub fn write(vm_dir: &Path, state: &[u8]) -> Result<()> {
    private_folder(&vm_dir.join("tpm"))?;
    #[cfg(target_os = "linux")]
    keep(vm_dir, state)?;
    // For an earlier version, if it comes back.
    write_atomic(&state_path(vm_dir), state)
}

/// Its number goes on from the one that there was, if there was one.
#[cfg(target_os = "linux")]
fn keep(vm_dir: &Path, state: &[u8]) -> Result<()> {
    let path = volume_path(vm_dir);
    if path.exists() {
        let (mut v, was) = volume::Volume::open(Place::File(path).open()?, HERE)?;
        if was.bytes != state {
            v.save(BY, state)?;
            v.settle()?;
        }
    } else {
        keeper::create(&path, HERE, BY, state)?;
    }
    // From here on the volume is the good one. That has to be on the drive before the state changes again.
    match std::fs::remove_file(vm_dir.join(BEFORE)) {
        Err(e) if e.kind() != ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }
    Ok(std::fs::File::open(vm_dir)?.sync_all()?)
}

/// What makes the state.
pub const BY: &str = "swtpm";

pub fn private_folder(dir: &Path) -> std::io::Result<()> {
    let mut b = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.recursive(true).create(dir)
}

/// Its process, if the PID is still that of the swtpm of this machine.
fn process(vm_dir: &Path) -> Option<u32> {
    let pid = std::fs::read_to_string(vm_dir.join("tpm.pid")).ok()?.trim().parse().ok()?;
    let (name, cwd) = name_and_folder(pid)?;
    let here = std::fs::canonicalize(vm_dir).ok()?;
    let ours = name.starts_with("swtpm") && cwd.and_then(|d| std::fs::canonicalize(d).ok()) == Some(here);
    ours.then_some(pid)
}

/// It is asked every second for each machine that has one.
#[cfg(target_os = "linux")]
fn name_and_folder(pid: u32) -> Option<(String, Option<PathBuf>)> {
    Some((crate::process::look(pid)?.name, std::fs::read_link(format!("/proc/{pid}/cwd")).ok()))
}

#[cfg(not(target_os = "linux"))]
fn name_and_folder(pid: u32) -> Option<(String, Option<PathBuf>)> {
    let pid = Pid::from_u32(pid);
    let mut sys = System::new();
    let kind = ProcessRefreshKind::nothing().with_cwd(UpdateKind::Always);
    sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), true, kind);
    let p = sys.process(pid)?;
    Some((p.name().to_string_lossy().into_owned(), p.cwd().map(PathBuf::from)))
}

/// Both `swtpm` and what keeps its state. A machine that an earlier version started has only the first one.
pub fn alive(vm_dir: &Path) -> bool {
    process(vm_dir).is_some() && (!keeper_pid(vm_dir).exists() || keeper(vm_dir).is_some())
}

fn keeper_pid(vm_dir: &Path) -> PathBuf {
    vm_dir.join("tpm-keeper.pid")
}

#[cfg(target_os = "linux")]
fn keeper(vm_dir: &Path) -> Option<u32> {
    let pid = std::fs::read_to_string(keeper_pid(vm_dir)).ok()?.trim().parse().ok()?;
    let (_, cwd) = name_and_folder(pid)?;
    let said = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    let ours = said.split(|b| *b == 0).nth(1) == Some(keeper::KEEPER.as_bytes()) && cwd? == std::fs::canonicalize(vm_dir).ok()?;
    ours.then_some(pid)
}

#[cfg(not(target_os = "linux"))]
fn keeper(_: &Path) -> Option<u32> {
    None
}

/// By which name the one that runs has its volume in the store.
#[cfg(target_os = "linux")]
pub fn session(vm_dir: &Path) -> Option<String> {
    let said = std::fs::read(format!("/proc/{}/cmdline", keeper(vm_dir)?)).ok()?;
    match serde_json::from_slice::<keeper::Order>(said.split(|b| *b == 0).nth(2)?).ok()?.volume {
        Place::Store { session, .. } => Some(session),
        Place::File(_) => None,
    }
}

#[cfg(not(target_os = "linux"))]
pub fn session(_: &Path) -> Option<String> {
    None
}

/// Of the `swtpm` of this node. `None` if it does not say it.
pub async fn version(swtpm: &Path) -> Option<String> {
    static KNOWN: tokio::sync::OnceCell<Option<String>> = tokio::sync::OnceCell::const_new();
    let ask = async || {
        let said = tokio::time::timeout(START, tokio::process::Command::new(swtpm).arg("--version").output()).await.ok()?.ok()?;
        version_in(&String::from_utf8_lossy(&said.stdout))
    };
    KNOWN.get_or_init(ask).await.clone()
}

/// `TPM emulator version 0.7.1, Copyright (c) 2014-2021 IBM Corp.`
fn version_in(said: &str) -> Option<String> {
    let v = said.split("version ").nth(1)?.split([',', ' ', '\n']).next()?;
    v.starts_with(|c: char| c.is_ascii_digit()).then(|| v.into())
}

/// An older one may not read what a later one wrote.
pub fn is_older(ours: &str, theirs: &str) -> bool {
    let numbers = |v: &str| v.split(['.', '-', '~', '+']).map_while(|n| n.parse::<u32>().ok()).collect::<Vec<_>>();
    numbers(ours) < numbers(theirs)
}

/// Returns once it no longer runs. It normally ends with QEMU; one that nobody ever connected
/// to, or that hangs, has to be told.
pub async fn settle(vm_dir: &Path) {
    end(vm_dir, &[None, Some(Signal::Term), Some(Signal::Kill)]).await
}

async fn end(vm_dir: &Path, signals: &[Option<Signal>]) {
    for signal in signals.iter().copied() {
        for i in 0..40 {
            // Without `swtpm`, the other one ends once it has kept what it did last.
            let Some(pid) = process(vm_dir).or_else(|| keeper(vm_dir)) else { return };
            if let (0, Some(s)) = (i, signal) {
                crate::process::send(pid, s);
            }
            tokio::time::sleep(STEP).await;
        }
    }
    eprintln!("Warning: the TPM process in {} does not exit", vm_dir.display());
}

/// A TPM waiting for its QEMU. Unless it is kept, it ends.
pub struct Started(Option<PathBuf>);

impl Started {
    pub fn keep(mut self) {
        self.0 = None;
    }
}

impl Drop for Started {
    fn drop(&mut self) {
        if let Some(dir) = self.0.take() {
            tokio::spawn(async move { settle(&dir).await });
        }
    }
}

/// Whether the swtpm of this node opens the state in the folder, which came from another one: an
/// older version may not. The state stays as it was.
pub async fn check(swtpm: &Path, vm_dir: &Path, confine: Mode) -> Result<()> {
    let state = read(vm_dir)?.context("there is no state of the TPM")?;
    start(swtpm, vm_dir, confine, None).await?.keep();
    let opened = tokio::time::timeout(START, init(&socket_path(vm_dir))).await;
    end(vm_dir, &[Some(Signal::Term), Some(Signal::Kill)]).await;
    if alive(vm_dir) {
        bail!("the process of the TPM does not exit");
    }
    write(vm_dir, &state)?;
    opened.unwrap_or_else(|_| bail!("swtpm does not answer"))
}

/// Switches it on, as QEMU does, without a guest.
#[cfg(unix)]
async fn init(socket: &Path) -> Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    const INIT: u32 = 2;
    let mut s = tokio::net::UnixStream::connect(socket).await?;
    s.write_all(&[INIT.to_be_bytes(), [0; 4]].concat()).await?;
    match s.read_u32().await? {
        0 => Ok(()),
        n => bail!("the swtpm of this node cannot open its state (error {n:#x}): it may be of an older version than that of the other node"),
    }
}

#[cfg(not(unix))]
async fn init(_: &Path) -> Result<()> {
    bail!(MISSING)
}

/// Where `swtpm` listens, which only the process in between uses.
const BEHIND: &str = "tpm-behind.sock";

/// Starts what stands between QEMU and `swtpm`, and returns once QEMU can connect.
#[cfg(target_os = "linux")]
async fn stand_between(vm_dir: &Path, confine: Mode, log: std::fs::File, beside: Option<&Beside>) -> Result<()> {
    let order = keeper::Order {
        listen: "tpm.sock".into(),
        pid: "tpm-keeper.pid".into(),
        ask: ASKS.into(),
        swtpm: BEHIND.into(),
        state: "tpm/tpm2-00.permall".into(),
        volume: beside.map_or_else(|| Place::File("tpm-volume".into()), |b| b.place.clone()),
        identity: beside.map_or(HERE, |b| &b.identity).into(),
        by: BY.into(),
        confine,
        waits: beside.is_some_and(|b| b.waits),
    };
    let mut child = keeper::start(vm_dir, &order, log)?;
    let begun = std::time::Instant::now();
    let failure = loop {
        if std::fs::read_to_string(keeper_pid(vm_dir)).is_ok_and(|t| t.trim().parse::<u32>().is_ok()) {
            std::thread::spawn(move || child.wait());
            return Ok(());
        }
        if child.try_wait()?.is_some() {
            break format!("the TPM did not start: {}", String::from_utf8_lossy(&crate::manager::end_of(&vm_dir.join(LOG))).trim());
        }
        if begun.elapsed() > START {
            break "the TPM did not start in time".into();
        }
        tokio::time::sleep(STEP).await;
    };
    let _ = child.kill();
    std::thread::spawn(move || child.wait());
    bail!(failure)
}

/// `beside`: where its state is, if it is not in the folder of the machine.
pub async fn start(swtpm: &Path, vm_dir: &Path, confine: Mode, beside: Option<&Beside>) -> Result<Started> {
    // Two on the same state would damage it.
    settle(vm_dir).await;
    if process(vm_dir).or_else(|| keeper(vm_dir)).is_some() {
        bail!("the previous TPM process of this machine does not exit");
    }
    let (pid, log) = (vm_dir.join("tpm.pid"), vm_dir.join(LOG));
    for f in [&pid, &keeper_pid(vm_dir), &socket_path(vm_dir), &vm_dir.join(BEHIND), &vm_dir.join(ASKS)] {
        let _ = std::fs::remove_file(f);
    }
    private_folder(&vm_dir.join("tpm"))?;
    // A machine that comes from an earlier version, or that never started, has its volume from here on.
    if beside.is_none() {
        #[cfg(target_os = "linux")]
        keep(vm_dir, &read(vm_dir)?.unwrap_or_default()).context("the state of the TPM could not be put in its volume")?;
    }
    let out = crate::manager::new_log(&log)?;
    let mut cmd = Program::new(swtpm, confine, crate::reach::tpm(vm_dir));
    // Relative paths: its options have no way to escape a comma, and sockets have short names.
    cmd.current_dir(vm_dir)
        .args(["socket", "--tpm2", "--terminate", "--tpmstate", "dir=tpm,mode=0600"])
        .args(["--ctrl", &format!("type=unixio,path={BEHIND},mode=0600"), "--pid", "file=tpm.pid"])
        .stdout(out.try_clone()?)
        .stderr(out.try_clone()?);
    let (mut child, _) = cmd.spawn().await.context("could not run swtpm")?;
    let started = tokio::time::timeout(START, async {
        // It writes its PID once it is already listening. Connecting to find out would end it.
        while !std::fs::read_to_string(&pid).is_ok_and(|t| t.trim().parse::<u32>().is_ok()) {
            if child.try_wait()?.is_some() {
                let text = String::from_utf8_lossy(&crate::manager::end_of(&log)).trim().to_string();
                let hint = if text.contains("ermission denied") { ". If AppArmor confines swtpm, allow it to use the data folder" } else { "" };
                bail!("the TPM did not start: {}{hint}", crate::confine::explained(&text));
            }
            tokio::time::sleep(STEP).await;
        }
        Ok(())
    })
    .await;
    match started {
        Ok(r) => r?,
        Err(_) => {
            let _ = child.kill().await;
            bail!("the TPM did not start in time");
        }
    }
    tokio::spawn(async move { child.wait().await });
    let started = Started(Some(vm_dir.into()));
    #[cfg(target_os = "linux")]
    stand_between(vm_dir, confine, out, beside).await?;
    Ok(started)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    struct Machine(PathBuf);

    impl Drop for Machine {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    impl Machine {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("oxhive-tpm-of-{}", crate::auth::random_hex(6).unwrap()));
            private_folder(&dir.join("tpm")).unwrap();
            Self(dir)
        }

        fn has(&self) -> Vec<u8> {
            read(&self.0).unwrap().unwrap_or_default()
        }

        /// As a version without a volume does: it starts it, and the machine changes something.
        fn used_before(&self, state: &[u8]) {
            std::fs::write(self.0.join(BEFORE), "").unwrap();
            std::fs::write(state_path(&self.0), state).unwrap();
        }

        /// What `start` does with the state, without its processes.
        fn begins(&self) {
            keep(&self.0, &read(&self.0).unwrap().unwrap_or_default()).unwrap();
            std::fs::write(self.0.join("tpm").join(keeper::RUNS), "").unwrap();
            std::fs::write(state_path(&self.0), self.has()).unwrap();
        }

        /// The machine keeps this, and `swtpm` writes it.
        fn keeps(&self, state: &[u8]) {
            std::fs::write(state_path(&self.0), state).unwrap();
            keep(&self.0, state).unwrap();
        }

        fn ends(&self) {
            std::fs::remove_file(self.0.join("tpm").join(keeper::RUNS)).unwrap();
        }
    }

    #[test]
    fn which_of_two_is_older() {
        assert_eq!(version_in("TPM emulator version 0.7.1, Copyright (c) 2014-2021 IBM Corp.\n").as_deref(), Some("0.7.1"));
        assert_eq!(version_in("something else"), None);
        assert!(is_older("0.7.1", "0.8") && is_older("0.7.1", "0.10.0") && !is_older("0.7.1", "0.7.1") && !is_older("0.8.0", "0.7.3"));
    }

    #[test]
    fn one_of_before_is_taken_over_once_and_after_a_cut_the_volume_counts() {
        let m = Machine::new();
        m.used_before(b"sealed long ago");
        assert_eq!(m.has(), b"sealed long ago");
        m.begins();
        assert_eq!((m.has(), m.0.join(BEFORE).exists()), (b"sealed long ago".to_vec(), false));
        m.keeps(b"sealed now");
        // What swtpm was writing when the power went.
        for left in [&b""[..], b"half", b"sealed long ago"] {
            std::fs::write(state_path(&m.0), left).unwrap();
            assert_eq!(m.has(), b"sealed now");
        }
        std::fs::remove_file(state_path(&m.0)).unwrap();
        m.begins();
        assert_eq!(m.has(), b"sealed now");
    }

    /// Whatever was done when the power went, starting again takes the state that there was.
    #[test]
    fn a_cut_while_it_is_taken_over_loses_nothing() {
        let m = Machine::new();
        m.used_before(b"sealed long ago");
        // Before the volume is whole there is only this.
        std::fs::write(volume_path(&m.0).with_extension("new"), vec![0; 5000]).unwrap();
        assert_eq!(m.has(), b"sealed long ago");
        // With the volume there, and what the earlier version left still there too.
        m.begins();
        std::fs::write(m.0.join(BEFORE), "").unwrap();
        assert_eq!(m.has(), b"sealed long ago");
        m.begins();
        m.keeps(b"sealed now");
        assert_eq!(m.has(), b"sealed now");
    }

    #[test]
    fn an_earlier_version_goes_on_with_it_and_this_one_after_that() {
        let m = Machine::new();
        m.begins();
        assert!(read(&m.0).unwrap().is_none(), "one that never started is not one with an empty state");
        m.keeps(b"one");
        m.ends();
        // It finds it where it always was.
        assert_eq!(std::fs::read(state_path(&m.0)).unwrap(), b"one");
        m.used_before(b"two");
        assert_eq!(m.has(), b"two");
        m.begins();
        m.keeps(b"three");
        m.ends();
        // It put back a snapshot, without starting it.
        std::fs::write(state_path(&m.0), b"one").unwrap();
        assert_eq!(m.has(), b"one");
        m.begins();
        assert_eq!(m.has(), b"one");
        m.ends();
        write(&m.0, b"four").unwrap();
        assert_eq!((m.has(), std::fs::read(state_path(&m.0)).unwrap()), (b"four".to_vec(), b"four".to_vec()));
    }

    #[test]
    fn a_damaged_volume_is_said_and_never_replaced() {
        let m = Machine::new();
        m.begins();
        m.keeps(b"one");
        std::fs::write(volume_path(&m.0), vec![0; volume::SIZE as usize]).unwrap();
        for _ in 0..2 {
            assert!(read(&m.0).unwrap_err().to_string().contains("damaged"));
            assert!(write(&m.0, b"two").is_err());
        }
    }
}
