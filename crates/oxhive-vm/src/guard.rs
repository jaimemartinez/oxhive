//! The guard of a protected machine: a process of its own that ends QEMU when its deadline
//! passes, whatever has become of the server, of `oxhive-ha` or of the guard itself.
//!
//! Nothing here depends on who is whose parent. `PR_SET_PDEATHSIG` would tie QEMU to the thread
//! that started it, it cannot be given to a machine that already runs, and after a restart of the
//! server the parent of everything is `init`. What there is instead are two orders given to the
//! kernel beforehand (`process.rs`), and it carries them out even if the guard is stopped:
//!
//! - a timer on the clock that counts suspended time, which kills the guard at the deadline;
//! - a pipe whose reading end is held by QEMU and whose writing end only the guard has: when the
//!   guard ends, however it does, the kernel sends SIGKILL to QEMU.

use serde::{Deserialize, Serialize};
#[cfg(target_os = "linux")]
use std::path::Path;

#[cfg(target_os = "linux")]
pub mod process;

/// First argument of this executable when it is a guard.
pub const GUARD: &str = "guard";
pub const MISSING: &str = "This system cannot give deadlines to machines, so none can be protected here: it is only available on Linux";

pub const fn available() -> bool {
    cfg!(target_os = "linux")
}

/// Milliseconds since the host booted, also those it was suspended: the clock of `oxhive-ha`.
pub fn now() -> u64 {
    #[cfg(target_os = "linux")]
    return process::now();
    #[cfg(windows)]
    // SAFETY: no arguments and no preconditions.
    return unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() };
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        static ORIGIN: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        ORIGIN.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64
    }
}

/// What a guard is asked through its socket, `guard.sock` in the folder of the machine.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(tag = "ask", rename_all = "lowercase")]
pub enum Ask {
    Status,
    /// Only forward: an order that arrives late does not bring it closer.
    Extend { until: u64 },
    /// Lets the machine go on without a deadline, and ends. Whoever does not hear the answer asks something else afterwards: it is
    /// attended in order, so then it is known.
    Release,
}

/// Where a guard leaves the number of the QEMU that it is about to let go, in the folder of the machine.
#[cfg(target_os = "linux")]
const LET_GO: &str = "guard.released";

/// What the guards of a machine did, in its folder: when they were asked to let go, and when a deadline passed.
#[cfg(target_os = "linux")]
pub const LOG: &str = "guard.log";

/// Whether the guard of that QEMU let go of it because it was asked. If not, one without a guard is ending.
pub fn has_let_go(dir: &std::path::Path, pid: u32) -> bool {
    #[cfg(target_os = "linux")]
    return std::fs::read_to_string(dir.join(LET_GO)).is_ok_and(|t| t.trim() == pid.to_string());
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (dir, pid);
        false
    }
}

/// Once it is written that the machine is not protected.
pub fn forget_release(dir: &std::path::Path) {
    #[cfg(target_os = "linux")]
    let _ = std::fs::remove_file(dir.join(LET_GO));
    #[cfg(not(target_os = "linux"))]
    let _ = dir;
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Told {
    /// The QEMU it watches.
    pub pid: u32,
    pub until: u64,
}

const HELPER: &str = "OXHIVE_HELPER";

/// For each process that is this same program with another job. One of them never starts another: a
/// program that did not know that job would go on without end.
pub fn as_helper(cmd: &mut tokio::process::Command) -> anyhow::Result<()> {
    anyhow::ensure!(std::env::var_os(HELPER).is_none(), "a helper process cannot start another one");
    cmd.env(HELPER, "1");
    Ok(())
}

#[cfg(target_os = "linux")]
mod client {
    use super::*;
    use anyhow::{Context, Result, bail};
    use std::process::Stdio;
    use std::time::Duration;
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    use tokio::process::Command;

    const ANSWER: Duration = Duration::from_secs(2);
    const ATTACH: Duration = Duration::from_secs(8);

    /// This same executable, even if an upgrade has replaced its file.
    fn executable() -> Result<std::path::PathBuf> {
        // The tests are other executables, somewhere below the folder of this one.
        let tested = || {
            let exe = std::env::current_exe().ok().filter(|p| !p.ends_with("oxhive-vm"))?;
            exe.ancestors().skip(1).map(|d| d.join("oxhive-vm")).find(|p| p.is_file())
        };
        match if cfg!(any(test, debug_assertions)) { tested() } else { None } {
            Some(p) => Ok(p),
            // These tests do not know how to be a guard.
            None if cfg!(test) => bail!("oxhive-vm is not built: cargo build -p oxhive-vm"),
            None => Ok("/proc/self/exe".into()),
        }
    }

    /// Starts the guard of a QEMU that already runs. Once this returns, the kernel has both orders.
    /// Nobody may be connected to the control socket of that QEMU: it only serves one at a time.
    pub async fn attach(dir: &Path, name: &str, pid: u32, until: u64) -> Result<()> {
        let mut cmd = Command::new(executable()?);
        cmd.arg(GUARD).arg(name).arg(pid.to_string()).arg(until.to_string());
        cmd.current_dir(dir).env_clear().stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        super::as_helper(&mut cmd)?;
        crate::qemu::detach(&mut cmd);
        let mut child = cmd.spawn().context("could not run the guard")?;
        let mut out = child.stdout.take().context("no output")?;
        let mut said = String::new();
        let heard = tokio::time::timeout(ATTACH, out.read_to_string(&mut said)).await;
        if matches!(heard, Ok(Ok(_))) && said == "ready\n" {
            tokio::spawn(async move { child.wait().await });
            return Ok(());
        }
        let _ = child.kill().await;
        let why = said.trim();
        bail!("the guard of the machine did not start: {}", if why.is_empty() { "it does not answer" } else { why })
    }

    /// `None` if there is certainly no guard.
    pub async fn ask(dir: &Path, ask: Ask) -> Result<Option<Told>> {
        let talk = async {
            let mut s = match tokio::net::UnixStream::connect(dir.join("guard.sock")).await {
                Ok(s) => s,
                Err(e) if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused) => return Ok(None),
                Err(e) => return Err(e.into()),
            };
            s.write_all(format!("{}\n", serde_json::to_string(&ask)?).as_bytes()).await?;
            let mut line = String::new();
            BufReader::new(s).take(4096).read_line(&mut line).await?;
            anyhow::ensure!(!line.is_empty(), "the guard of the machine has ended");
            Ok(Some(serde_json::from_str(&line)?))
        };
        tokio::time::timeout(ANSWER, talk).await.map_err(|_| anyhow::anyhow!("the guard of the machine does not answer"))?
    }

    /// The QEMU that a guard watches, and its deadline. `None` if there is none, or if it has just ended.
    pub async fn hold(dir: &Path) -> Result<Option<(Held, u64)>> {
        let Some(first) = ask(dir, Ask::Status).await? else { return Ok(None) };
        let Some(held) = Held::open(first.pid) else { return Ok(None) };
        // A guard ends as soon as its QEMU does. If it still answers, that number had not been given to
        // another process when it was opened, and what is open never becomes another one.
        let again = ask(dir, Ask::Status).await?;
        Ok(again.filter(|t| t.pid == first.pid).map(|t| (held, t.until)))
    }
}

/// A process, and not its number, which may be another one's later.
#[cfg(target_os = "linux")]
pub struct Held(std::os::fd::OwnedFd);

#[cfg(target_os = "linux")]
impl Held {
    fn open(pid: u32) -> Option<Self> {
        use std::os::fd::FromRawFd;
        // SAFETY: it only gives back a new descriptor, or an error.
        let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
        // SAFETY: it is new, and only ours.
        let held = (fd >= 0).then(|| Self(unsafe { std::os::fd::OwnedFd::from_raw_fd(fd as _) }))?;
        std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?.starts_with("qemu-system").then_some(held)
    }

    pub fn runs(&self) -> bool {
        use std::os::fd::AsRawFd;
        let mut p = libc::pollfd { fd: self.0.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: one element, as it says. It can be read once the process has ended.
        unsafe { libc::poll(&mut p, 1, 0) <= 0 }
    }

    pub fn kill(&self) {
        use std::os::fd::AsRawFd;
        // SAFETY: the descriptor is ours, and without details of the signal.
        unsafe { libc::syscall(libc::SYS_pidfd_send_signal, self.0.as_raw_fd(), libc::SIGKILL, std::ptr::null::<libc::siginfo_t>(), 0) };
    }
}

#[cfg(target_os = "linux")]
pub use client::{ask, attach, hold};

#[cfg(not(target_os = "linux"))]
pub async fn attach(_: &std::path::Path, _: &str, _: u32, _: u64) -> anyhow::Result<()> {
    anyhow::bail!(MISSING)
}

#[cfg(not(target_os = "linux"))]
pub async fn ask(_: &std::path::Path, _: Ask) -> anyhow::Result<Option<Told>> {
    Ok(None)
}

#[cfg(not(target_os = "linux"))]
pub struct Held;

#[cfg(not(target_os = "linux"))]
impl Held {
    pub fn runs(&self) -> bool {
        false
    }

    pub fn kill(&self) {}
}

#[cfg(not(target_os = "linux"))]
pub async fn hold(_: &std::path::Path) -> anyhow::Result<Option<(Held, u64)>> {
    Ok(None)
}

#[cfg(all(test, target_os = "linux"))]
mod tests;
