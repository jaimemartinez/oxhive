//! A TPM 2.0 for each machine: a `swtpm` process of its own, with its state in the folder of the
//! machine. Like QEMU, it outlives the server; it ends by itself when QEMU closes the connection.
//!
//! What it stores is the identity of the machine and the keys it has sealed: whoever has a copy
//! can open what the guest encrypted with it.

use crate::manager::write_atomic;
use crate::confine::{Mode, Program};
use anyhow::{Context, Result, bail};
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

/// `None` if it has never been started. swtpm replaces the file in a single step, so this also
/// works while it runs.
pub fn read(vm_dir: &Path) -> Result<Option<Vec<u8>>> {
    match crate::manager::read_up_to(&state_path(vm_dir), LARGEST) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).context("cannot read the state of the TPM"),
    }
}

/// Only with the machine stopped.
pub fn write(vm_dir: &Path, state: &[u8]) -> Result<()> {
    private_folder(&vm_dir.join("tpm"))?;
    write_atomic(&state_path(vm_dir), state)
}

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

pub fn alive(vm_dir: &Path) -> bool {
    process(vm_dir).is_some()
}

/// Returns once it no longer runs. It normally ends with QEMU; one that nobody ever connected
/// to, or that hangs, has to be told.
pub async fn settle(vm_dir: &Path) {
    end(vm_dir, &[None, Some(Signal::Term), Some(Signal::Kill)]).await
}

async fn end(vm_dir: &Path, signals: &[Option<Signal>]) {
    for signal in signals.iter().copied() {
        for i in 0..40 {
            let Some(pid) = process(vm_dir) else { return };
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
    start(swtpm, vm_dir, confine).await?.keep();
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

pub async fn start(swtpm: &Path, vm_dir: &Path, confine: Mode) -> Result<Started> {
    // Two on the same state would damage it.
    settle(vm_dir).await;
    if alive(vm_dir) {
        bail!("the previous TPM process of this machine does not exit");
    }
    let (pid, log) = (vm_dir.join("tpm.pid"), vm_dir.join("tpm.log"));
    for f in [&pid, &socket_path(vm_dir)] {
        let _ = std::fs::remove_file(f);
    }
    private_folder(&vm_dir.join("tpm"))?;
    let out = crate::manager::new_log(&log)?;
    let mut cmd = Program::new(swtpm, confine, crate::reach::tpm(vm_dir));
    // Relative paths: its options have no way to escape a comma, and sockets have short names.
    cmd.current_dir(vm_dir)
        .args(["socket", "--tpm2", "--terminate", "--tpmstate", "dir=tpm,mode=0600"])
        .args(["--ctrl", "type=unixio,path=tpm.sock,mode=0600", "--pid", "file=tpm.pid"])
        .stdout(out.try_clone()?)
        .stderr(out);
    let (mut child, _) = cmd.spawn().await.context("could not run swtpm")?;
    let started = tokio::time::timeout(START, async {
        // It writes its PID once it is already listening. Connecting to find out would end it.
        while !std::fs::read_to_string(&pid).is_ok_and(|t| t.trim().parse::<u32>().is_ok()) {
            if child.try_wait()?.is_some() {
                let text = String::from_utf8_lossy(&crate::manager::end_of(&log)).trim().to_string();
                let hint = if text.contains("ermission denied") { ". If AppArmor confines swtpm, allow it to use the data folder" } else { "" };
                bail!("the TPM did not start: {text}{hint}");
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
    Ok(Started(Some(vm_dir.into())))
}
