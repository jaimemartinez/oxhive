//! Confinement of the programs that handle what a guest controls: QEMU, qemu-img and swtpm.
//!
//! On Linux they start through a launcher, this same executable, which gives up everything that
//! the program does not need and then becomes it, with the same process number. A program of its
//! own rather than code between `fork` and `exec`: there, in a process with threads, hardly
//! anything is allowed, not even asking for memory.
//!
//! See docs/CONFINEMENT.md.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::process::{Child, Command};

#[cfg(target_os = "linux")]
mod options;
#[cfg(target_os = "linux")]
pub(crate) use options::Wanted;
#[cfg(target_os = "linux")]
pub mod launcher;
#[cfg(target_os = "linux")]
pub mod relay;
#[cfg(target_os = "linux")]
pub(crate) mod sys;

/// Where a program has to be before it starts: the list of processes of its control group, open to write.
pub type Seat = std::fs::File;

/// First argument of this executable when it is the launcher.
pub const LAUNCHER: &str = "confine";
/// The same when it stands between a QEMU and what serves it a disk.
pub const RELAY: &str = "relay";

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Nothing is confined
    Off,
    /// Whatever this system offers; each machine says what it is missing
    #[default]
    Available,
    /// Machines do not start unless they are fully confined
    Required,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Full,
    Partial,
    None,
}

/// How a program was confined, as told by the launcher.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub level: Level,
    /// Version of Landlock that was applied.
    pub landlock: Option<u32>,
    /// What keeps it from being full.
    pub missing: Vec<String>,
    /// No other machine runs on the other half of a core that it is using.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cores_apart: bool,
}

impl Report {
    pub fn none(why: &str) -> Self {
        Self { level: Level::None, landlock: None, missing: vec![why.into()], cores_apart: false }
    }
}

/// Everything that a program may touch, apart from the libraries and data of the system.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Reach {
    /// Files or folders, only to read.
    pub read: Vec<PathBuf>,
    /// Files to read and write. Of a folder, the files that are in it now or later, but not
    /// creating or deleting them.
    pub write: Vec<PathBuf>,
    /// The same for files that may not exist yet: they are created empty first.
    pub new: Vec<PathBuf>,
    /// Folders where it can also create and delete files.
    pub own: Vec<PathBuf>,
    pub kvm: bool,
    /// Connections of its own to the network, for NAT, and the ports it may publish.
    pub nat: Option<Vec<u16>>,
    /// Devices of USB may be handed to it while it runs.
    pub usb: bool,
    /// The groups of the cards of the node that it has. Its memory cannot leave its place.
    pub cards: Vec<u32>,
}

/// Chosen for the whole node when the server starts.
static CORES_APART: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// From now on, no machine that starts shares a core with another one at the same moment.
pub fn keep_cores_apart() {
    CORES_APART.store(true, std::sync::atomic::Ordering::Relaxed);
}

#[cfg(target_os = "linux")]
#[derive(Serialize, Deserialize)]
struct Order {
    required: bool,
    /// Its threads share a core only among themselves.
    cores_apart: bool,
    program: PathBuf,
    reach: Reach,
    /// Whether this QEMU has its own filter of system calls; null if it is another program.
    sandbox: Option<bool>,
    /// It translates, and writes to the memory that it runs.
    translates: bool,
    /// What else the program finds open.
    keep: Vec<i32>,
}

/// The launcher answers with one line before it becomes the program, and another if it cannot.
#[cfg(target_os = "linux")]
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Answer {
    Ready(Report),
    Failed(String),
}

/// A program about to start, detached from the server.
pub struct Program {
    path: PathBuf,
    args: Vec<std::ffi::OsString>,
    /// Holds everything but the program and its arguments.
    cmd: Command,
    mode: Mode,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    reach: Reach,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    qemu: bool,
    #[cfg(target_os = "linux")]
    keep: Vec<std::io::PipeReader>,
    note: Option<PathBuf>,
}

impl Program {
    pub fn new(path: &Path, mode: Mode, reach: Reach) -> Self {
        #[cfg(target_os = "linux")]
        let cmd = if mode == Mode::Off { Command::new(path) } else { launcher_command() };
        #[cfg(not(target_os = "linux"))]
        let cmd = Command::new(path);
        let mut p = Self { path: path.into(), args: vec![], cmd, mode, reach, qemu: false, #[cfg(target_os = "linux")] keep: vec![], note: None };
        p.cmd.stdin(Stdio::null());
        crate::qemu::detach(&mut p.cmd);
        // Confined, its launcher does it. Without it, a dump of its memory would leave that of the guest in the drive.
        #[cfg(target_os = "linux")]
        if mode == Mode::Off {
            // SAFETY: between `fork` and `exec` it only makes one call to the system.
            unsafe { p.cmd.pre_exec(|| launcher::no_dump().map_err(Into::into)) };
        }
        p
    }

    /// The same for qemu-system, which also confines itself.
    pub fn qemu(tools: &crate::qemu::Tools, reach: Reach) -> Self {
        Self { qemu: true, ..Self::new(tools.any(), tools.confine, reach) }
    }

    pub fn args<S: AsRef<OsStr>>(&mut self, args: impl IntoIterator<Item = S>) -> &mut Self {
        self.args.extend(args.into_iter().map(|a| a.as_ref().to_owned()));
        self
    }

    pub fn arg(&mut self, arg: impl AsRef<OsStr>) -> &mut Self {
        self.args([arg])
    }

    /// If it cannot be there, it starts all the same: whoever gave it looks at it afterwards.
    pub fn seat(&mut self, seat: Option<Seat>) -> &mut Self {
        #[cfg(target_os = "linux")]
        if let Some(mut seat) = seat {
            use std::io::Write;
            // SAFETY: between `fork` and `exec` it only writes on a file that is already open.
            unsafe {
                self.cmd.pre_exec(move || {
                    let _ = seat.write(b"0");
                    Ok(())
                })
            };
        }
        #[cfg(not(target_os = "linux"))]
        let _ = seat;
        self
    }

    /// The name of a file with that key, which can be read once. In its arguments anybody would see it.
    #[cfg(target_os = "linux")]
    pub fn secret(&mut self, key: &oxhive_keys::DiskKey) -> Result<String> {
        use std::io::Write;
        use std::os::fd::AsRawFd;
        let (read, mut write) = std::io::pipe()?;
        write.write_all(key.reveal().as_bytes())?;
        let n = read.as_raw_fd();
        // SAFETY: between `fork` and `exec` it only changes a flag of a file that is already open.
        unsafe {
            self.cmd.pre_exec(move || if libc::fcntl(n, libc::F_SETFD, 0) == -1 { Err(std::io::Error::last_os_error()) } else { Ok(()) });
        }
        self.keep.push(read);
        Ok(format!("/dev/fd/{n}"))
    }

    #[cfg(not(target_os = "linux"))]
    pub fn secret(&mut self, _: &oxhive_keys::DiskKey) -> Result<String> {
        anyhow::bail!("Encrypted disks can only be used on Linux")
    }

    /// Its number is written there before it is told what to run, so that a server that dies next can be
    /// followed by one that finds it.
    pub fn note(&mut self, file: PathBuf) -> &mut Self {
        self.note = Some(file);
        self
    }

    pub fn stdout(&mut self, s: impl Into<Stdio>) -> &mut Self {
        self.cmd.stdout(s);
        self
    }

    pub fn stderr(&mut self, s: impl Into<Stdio>) -> &mut Self {
        self.cmd.stderr(s);
        self
    }

    pub fn current_dir(&mut self, dir: &Path) -> &mut Self {
        self.cmd.current_dir(dir);
        self
    }

    pub fn kill_on_drop(&mut self, yes: bool) -> &mut Self {
        self.cmd.kill_on_drop(yes);
        self
    }

    pub async fn output(mut self) -> Result<std::process::Output> {
        self.stdout(Stdio::piped()).stderr(Stdio::piped());
        Ok(self.spawn().await?.0.wait_with_output().await?)
    }

    /// Returns once it is the program that runs, already confined.
    pub async fn spawn(self) -> Result<(Child, Report)> {
        #[cfg(target_os = "linux")]
        if self.mode != Mode::Off {
            return self.launch().await;
        }
        let Self { mut cmd, args, mode, path, note, .. } = self;
        let why = if !cfg!(target_os = "linux") {
            "Only available on Linux"
        } else {
            debug_assert!(mode == Mode::Off);
            "Turned off by the administrator of this node"
        };
        let _ = path;
        let child = cmd.args(args).spawn()?;
        // Without the launcher nobody holds it back: a server that dies right here leaves it without a note.
        write_down(&child, note.as_deref())?;
        Ok((child, Report::none(why)))
    }

    #[cfg(target_os = "linux")]
    async fn launch(self) -> Result<(Child, Report)> {
        let Self { path, args, mut cmd, mode, reach, qemu, keep, note } = self;
        let sandbox = if qemu { Some(has_sandbox(&path).await?) } else { None };
        let cores_apart = qemu && CORES_APART.load(std::sync::atomic::Ordering::Relaxed);
        let order = Order { required: mode == Mode::Required, cores_apart, program: path, reach, sandbox, translates: qemu && translates(&args), keep: keep.iter().map(std::os::fd::AsRawFd::as_raw_fd).collect() };
        // Where they can be seen, so that a server that dies meanwhile is not left without knowing what this is.
        cmd.args(args);
        let (ours, theirs) = std::os::unix::net::UnixStream::pair()?;
        cmd.stdin(Stdio::from(std::os::fd::OwnedFd::from(theirs)));
        let child = cmd.spawn().context("could not run the launcher")?;
        // It holds the other end.
        drop(cmd);
        write_down(&child, note.as_deref())?;
        launched(child, ours, &serde_json::to_vec(&order)?).await
    }
}

/// Whether a QEMU with these arguments is to write to the memory that it runs: only that of a machine that is translated.
#[cfg(target_os = "linux")]
fn translates(args: &[std::ffi::OsString]) -> bool {
    args.windows(2).any(|a| a[0] == "-accel" && a[1] == "tcg")
}

/// What a program said when it ended, and that it was the confinement that refused it memory to write to and run at once, if it was. These
/// are the words of the C library, which loads the others, and of QEMU when it translates: none of them says who refused.
pub fn explained(said: &str) -> String {
    let why = ["executable stack as shared object", "make segment writable for relocation", "change memory protections", "additional memory protection after relocation", "mprotect failed", "code_gen_buffer", "code gen buffer"];
    if !cfg!(target_os = "linux") || !said.contains("Operation not permitted") || !why.iter().any(|w| said.contains(w)) {
        return said.into();
    }
    format!("{said}\nThe confinement of Oxhive refused it memory that is written to and run at once, which it asks for since it, or one of its libraries, changed. Undo that change, or see docs/CONFINEMENT.md")
}

fn write_down(child: &Child, note: Option<&Path>) -> Result<()> {
    let (Some(file), Some(pid)) = (note, child.id()) else { return Ok(()) };
    std::fs::write(file, pid.to_string()).with_context(|| format!("could not write {}", file.display()))
}

/// Gives the order to the launcher and waits until it has become the program.
#[cfg(target_os = "linux")]
async fn launched(mut child: Child, ours: std::os::unix::net::UnixStream, order: &[u8]) -> Result<(Child, Report)> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    ours.set_nonblocking(true)?;
    let mut ours = tokio::net::UnixStream::from_std(ours)?;
    let talk = async {
        ours.write_all(order).await?;
        ours.shutdown().await?;
        let mut text = String::new();
        // It ends when the launcher becomes the program or dies.
        ours.read_to_string(&mut text).await?;
        anyhow::Ok(text)
    };
    let text = tokio::time::timeout(std::time::Duration::from_secs(30), talk).await;
    let failure = match text {
        Err(_) => "the launcher does not answer".to_string(),
        // It ended without reading all that it was told.
        Ok(Err(e)) if e.downcast_ref().is_some_and(crate::nodes::is_cut) => how_it_ended(&mut child).await,
        Ok(Err(e)) => format!("the launcher failed: {e:#}"),
        Ok(Ok(text)) => match text.lines().last().map(serde_json::from_str) {
            Some(Ok(Answer::Ready(report))) => {
                settled(&mut child).await;
                return Ok((child, report));
            }
            Some(Ok(Answer::Failed(e))) => e,
            _ => how_it_ended(&mut child).await,
        },
    };
    // One held up by a drive that does not answer cannot even be killed.
    let _ = tokio::time::timeout(std::time::Duration::from_secs(5), child.kill()).await;
    anyhow::bail!(failure)
}

/// Of a launcher that did not get to say why: a signal, a system that refuses it, or a file that
/// is not whole.
#[cfg(target_os = "linux")]
async fn how_it_ended(child: &mut Child) -> String {
    use tokio::io::AsyncReadExt;
    let limit = std::time::Duration::from_secs(5);
    let state = match tokio::time::timeout(limit, child.wait()).await {
        Ok(Ok(state)) => state.to_string(),
        _ => "it goes on without a word".into(),
    };
    let mut said = vec![];
    if let Some(e) = child.stderr.take() {
        let _ = tokio::time::timeout(limit, e.take(2000).read_to_end(&mut said)).await;
    }
    let said = String::from_utf8_lossy(&said);
    let said = said.trim();
    format!("the launcher ended before it answered ({state}){}{said}", if said.is_empty() { "" } else { ": " })
}

/// The kernel closes our end an instant before the process has its new name and arguments, by
/// which others recognise it.
#[cfg(target_os = "linux")]
async fn settled(child: &mut Child) {
    let Some(file) = child.id().map(|id| format!("/proc/{id}/cmdline")) else { return };
    for _ in 0..200 {
        if std::fs::read(&file).is_ok_and(|text| !text.is_empty()) || !matches!(child.try_wait(), Ok(None)) {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(1)).await;
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn launcher_command() -> Command {
    let mut cmd = Command::from(ourselves());
    cmd.arg(LAUNCHER);
    cmd
}

/// This same executable, even if an upgrade has replaced its file.
#[cfg(target_os = "linux")]
pub(crate) fn ourselves() -> std::process::Command {
    // The tests are other executables, somewhere below the folder of this one.
    let tested = || {
        let exe = std::env::current_exe().ok().filter(|p| !p.ends_with("oxhive-vm"))?;
        exe.ancestors().skip(1).map(|d| d.join("oxhive-vm")).find(|p| p.is_file())
    };
    let path = if cfg!(any(test, debug_assertions)) { tested() } else { None };
    // The tests do not know how to be a launcher.
    assert!(path.is_some() || !cfg!(test), "oxhive-vm is not built: cargo build -p oxhive-vm");
    let mut cmd = std::process::Command::new(path.unwrap_or("/proc/self/exe".into()));
    // Whatever is in the environment of the server concerns nobody else.
    cmd.env_clear().env("PATH", "/usr/bin:/bin");
    cmd
}

/// Some builds of QEMU cannot filter their own system calls, and they refuse the option.
#[cfg(target_os = "linux")]
async fn has_sandbox(qemu: &Path) -> Result<bool> {
    static KNOWN: std::sync::Mutex<std::collections::BTreeMap<PathBuf, bool>> = std::sync::Mutex::new(std::collections::BTreeMap::new());
    if let Some(known) = KNOWN.lock().unwrap().get(qemu) {
        return Ok(*known);
    }
    let mut cmd = Command::new(qemu);
    cmd.args(["-sandbox", "on", "--version"]).stdin(Stdio::null()).kill_on_drop(true);
    crate::qemu::detach(&mut cmd);
    let out = tokio::time::timeout(std::time::Duration::from_secs(30), cmd.output()).await.map_err(|_| anyhow::anyhow!("QEMU does not answer"))?.context("could not run QEMU")?;
    let has = out.status.success();
    KNOWN.lock().unwrap().insert(qemu.into(), has);
    Ok(has)
}

#[cfg(all(test, target_os = "linux"))]
pub(crate) mod tests;
