//! The end that a confined QEMU has of a replicated disk, or of a backup that is arriving: it cannot
//! connect again when the other end restarts, so this process does it. See `oxhive_store::relay`.

use anyhow::{Context, Result};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::time::Duration;

/// Does not return. The socket is its argument, with how many seconds it waits for it before the
/// machine is paused, as without confinement. QEMU is at the other end of its input.
pub fn run() -> ! {
    let done = (|| {
        let disk = std::env::args_os().nth(2).context("no disk")?;
        let wait = std::env::args().nth(3).and_then(|s| s.parse().ok()).context("no time")?;
        let s = UnixStream::from(std::io::stdin().as_fd().try_clone_to_owned()?);
        rustix::stdio::dup2_stdin(std::fs::File::open("/dev/null")?)?;
        anyhow::Ok(oxhive_store::relay::run(Path::new(&disk), s, Duration::from_secs(wait))?)
    })();
    match done {
        Err(e) => {
            eprintln!("The relay of a disk ended: {e:#}");
            std::process::exit(1)
        }
        Ok(()) => std::process::exit(0),
    }
}

/// The end for QEMU of a new one, which lives as long as that end is open.
pub(crate) fn start(disk: &Path, wait: u64) -> Result<OwnedFd> {
    let (ours, theirs) = UnixStream::pair()?;
    let mut cmd = super::ourselves();
    cmd.arg(super::RELAY).arg(disk).arg(wait.to_string()).stdin(OwnedFd::from(theirs)).stdout(std::process::Stdio::null());
    // It outlives the server, like the machine.
    cmd.process_group(0);
    let mut child = cmd.spawn().context("could not run the relay of a disk")?;
    std::thread::spawn(move || child.wait());
    Ok(ours.into())
}
