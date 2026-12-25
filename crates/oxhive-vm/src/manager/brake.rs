//! Slows down the writes of a guest that changes its disks faster than a copy can follow.
//!
//! QEMU has a way for that without this, `write-blocking`, but 8.2 can crash with it (see
//! docs/MIGRATION.md). This is a limit on what the disk accepts, and what matters is that it never
//! stays: whoever sets it starts a guard first, a process that takes the limit off as soon as our
//! server is gone, whatever the reason. Reads have no limit.

use super::*;
use crate::qmp::Connection;
use std::process::Stdio;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Never slower than this, in bytes per second.
const FLOOR: u64 = if cfg!(test) { 64 << 10 } else { 4 << 20 };
/// What a mirror copies again for a write, however small.
const PIECE: u64 = 64 << 10;
/// Between one limit and the next one.
const STEP: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 5 });

#[cfg(test)]
pub(super) static PRESSED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn limit(disk: &str, bytes: u64) -> Value {
    json!({
        "device": disk, "bps": 0, "bps_rd": 0, "bps_wr": bytes,
        "iops": 0, "iops_rd": 0, "iops_wr": bytes.div_ceil(PIECE),
    })
}

/// Half as much each time, from what the guest was writing.
fn next(now: Option<u64>, written: u64) -> u64 {
    (now.unwrap_or(written) / 2).max(FLOOR)
}

/// For one copy. The limit comes off with `Manager::unbrake`.
pub(super) struct Brake {
    disks: std::ops::Range<usize>,
    now: Option<u64>,
    guard: Option<tokio::process::Child>,
    since: Instant,
    written: u64,
}

impl Brake {
    pub(super) fn new(disks: std::ops::Range<usize>) -> Self {
        Self { disks, now: None, guard: None, since: Instant::now(), written: 0 }
    }

    /// It is getting there by itself, or the count starts now.
    pub(super) fn wait(&mut self, written: u64) {
        (self.since, self.written) = (Instant::now(), written);
    }

    /// To be called again and again while the copy does not reach the guest. `written`: by all its
    /// disks since it started.
    pub(super) async fn press(&mut self, e: &Entry, written: u64) -> Result<()> {
        let took = self.since.elapsed();
        if took < STEP || self.now == Some(FLOOR) {
            return Ok(());
        }
        let rate = (written.saturating_sub(self.written) as f64 / took.as_secs_f64()) as u64;
        self.wait(written);
        if self.now.is_none() && rate <= FLOOR {
            return Ok(());
        }
        let to = next(self.now, rate);
        if self.now.is_none() {
            self.guard = guard(e).await?;
        }
        self.now = Some(to);
        for i in self.disks.clone() {
            e.qmp("block_set_io_throttle", Some(limit(&qemu::disk_name(&e.vm(), i), to))).await?;
        }
        #[cfg(test)]
        PRESSED.fetch_add(1, Ordering::SeqCst);
        println!("The disks of machine {} are limited to {} MiB/s until they are copied", e.vm().id, to >> 20);
        Ok(())
    }

    /// For whoever wonders why the machine is slow.
    pub(super) fn why(&self) -> Option<String> {
        self.now.map(|n| format!("The machine writes faster than it can be copied: until it is, its disks accept {} MiB/s", n >> 20))
    }

    /// If this fails, or is never called, the guard notices.
    pub(super) async fn release(mut self, e: &Entry) {
        if self.now.is_some()
            && e.unbrake().await.is_ok()
            && let Some(mut pipe) = self.guard.take().and_then(|mut g| g.stdin.take())
        {
            let _ = pipe.write_all(b".").await;
        }
    }
}

impl Entry {
    /// Bytes that the guest has written to these disks since it started.
    pub(super) async fn written(&self, disks: std::ops::Range<usize>) -> Result<u64> {
        let all = self.qmp("query-blockstats", None).await?;
        let vm = self.vm();
        let names: Vec<_> = disks.map(|i| qemu::disk_name(&vm, i)).collect();
        let ours = |b: &&Value| b["device"].as_str().is_some_and(|d| names.iter().any(|n| n == d));
        Ok(all.as_array().into_iter().flatten().filter(ours).filter_map(|b| b["stats"]["wr_bytes"].as_u64()).sum())
    }

    /// Takes the limits off, whoever set them. It can be repeated.
    pub(super) async fn unbrake(&self) -> anyhow::Result<()> {
        match self.runtime() {
            Some(rt) => clear(&rt.qmp, &mut *self.qmp.lock().await).await,
            None => Ok(()),
        }
    }
}

async fn clear(ep: &Endpoint, qmp: &mut Connection) -> anyhow::Result<()> {
    let all = qmp.execute(ep, "query-block", None).await?;
    for b in all.as_array().into_iter().flatten() {
        let (at, on) = (|k: &str| b["inserted"][k].as_u64().unwrap_or(0), b["device"].as_str().filter(|d| d.starts_with("disk")));
        if let Some(disk) = on
            && at("bps_wr") + at("iops_wr") > 0
        {
            qmp.execute(ep, "block_set_io_throttle", Some(limit(disk, 0))).await?;
        }
    }
    Ok(())
}

/// Without one there is no limit either.
async fn guard(e: &Entry) -> Result<Option<tokio::process::Child>> {
    let rt = e.runtime().ok_or_else(|| Error::conflict("The machine is off"))?;
    if cfg!(test) {
        return Ok(None);
    }
    // This one exists even if the file was replaced by an upgrade.
    let me = PathBuf::from("/proc/self/exe");
    let mut cmd = tokio::process::Command::new(if me.exists() { me } else { std::env::current_exe()? });
    cmd.arg("release-disks").arg(serde_json::to_string(&rt.qmp)?).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    crate::guard::as_helper(&mut cmd)?;
    qemu::detach(&mut cmd);
    let mut child = cmd.spawn().context("could not run the guard of the disks")?;
    // It has to be waiting already.
    let mut ready = [0];
    let out = child.stdout.as_mut().context("no output")?;
    tokio::time::timeout(Duration::from_secs(5), out.read_exact(&mut ready)).await.context("the guard of the disks does not start")??;
    Ok(Some(child))
}

/// The guard: waits until its server is gone, unless it says that all is done.
pub async fn stand_guard(ep: &str) -> anyhow::Result<()> {
    let ep: Endpoint = serde_json::from_str(ep)?;
    // There is nothing else to do here meanwhile.
    use std::io::{Read, Write};
    let mut out = std::io::stdout();
    out.write_all(b"\n")?;
    out.flush()?;
    if matches!(std::io::stdin().read(&mut [0]), Ok(1..)) {
        return Ok(());
    }
    // The server that comes next does it too, so one of the two will.
    let until = Instant::now() + Duration::from_secs(120);
    let mut last = Ok(());
    while Instant::now() < until {
        last = clear(&ep, &mut Connection::default()).await;
        if last.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    last
}
