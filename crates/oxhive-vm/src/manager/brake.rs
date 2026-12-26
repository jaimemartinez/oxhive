//! Slows down the writes of a guest that changes its disks faster than a copy can follow.
//!
//! QEMU has a way for that without this, `write-blocking`, but 8.2 can crash with it (see
//! docs/MIGRATION.md). This is a limit on what the disk accepts, and what matters is that it never
//! stays: whoever sets it starts a guard first, a process that takes the limit off as soon as our
//! server is gone, whatever the reason. Reads have no limit.
//!
//! The limits that a person chose (docs/RESOURCES.md) are in the same place in QEMU, so both are
//! written from here: without a brake, what is left is what the person chose.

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

/// The most that a person lets the disks of a machine do, all of them together. Zero is no limit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct Pace {
    bytes: u64,
    operations: u64,
}

impl Pace {
    pub(super) fn of(vm: &Vm) -> Self {
        let r = vm.settings.resources.unwrap_or_default();
        Self { bytes: u64::from(r.disk_limit.unwrap_or(0)) << 20, operations: r.disk_operations.unwrap_or(0).into() }
    }

    pub(super) fn is_free(self) -> bool {
        self == Self::default()
    }
}

/// Disks with the same one share the limit.
const TOGETHER: &str = "machine";

/// What QEMU has to have for a disk. It does not take a limit of everything and another one of writes at
/// once: with both, the lower one is of everything. A disk with a brake has its limit for itself.
fn limit(disk: &str, pace: Pace, brake: Option<u64>) -> Value {
    let both = |all: u64, writes: u64| match (all, writes) {
        (0, w) => (0, w),
        (a, 0) => (a, 0),
        (a, w) => (a.min(w), 0),
    };
    let brake = brake.unwrap_or(0);
    let (bytes, operations) = (both(pace.bytes, brake), both(pace.operations, brake.div_ceil(PIECE)));
    json!({
        "device": disk, "group": if brake == 0 && !pace.is_free() { TOGETHER } else { disk },
        "bps": bytes.0, "bps_rd": 0, "bps_wr": bytes.1,
        "iops": operations.0, "iops_rd": 0, "iops_wr": operations.1,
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
        let vm = e.vm();
        e.brakes.lock().unwrap().extend(self.disks.clone().map(|i| (qemu::disk_name(&vm, i), to)));
        e.pace_disks().await?;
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

    /// Leaves only the limits that a person chose, whoever set the others. It can be repeated.
    pub(super) async fn unbrake(&self) -> anyhow::Result<()> {
        self.brakes.lock().unwrap().clear();
        self.pace_disks().await
    }

    /// Makes QEMU have the limits that its disks should have now.
    pub(super) async fn pace_disks(&self) -> anyhow::Result<()> {
        let Some(rt) = self.runtime().filter(|r| !r.held) else { return Ok(()) };
        let mut qmp = self.qmp.lock().await;
        // Once it is our turn: they may have changed while we waited.
        let brakes = self.brakes.lock().unwrap().clone();
        settle(&rt.qmp, &mut qmp, Pace::of(&self.vm()), Some(&brakes)).await
    }
}

/// Only writes what is different. Without `brakes` it takes off those there are and touches nothing else.
async fn settle(ep: &Endpoint, qmp: &mut Connection, pace: Pace, brakes: Option<&BTreeMap<String, u64>>) -> anyhow::Result<()> {
    let all = qmp.execute(ep, "query-block", None).await?;
    for b in all.as_array().into_iter().flatten() {
        let Some(disk) = b["device"].as_str().filter(|d| d.starts_with("disk") && b["inserted"].is_object()) else { continue };
        let want = limit(disk, pace, brakes.and_then(|b| b.get(disk).copied()));
        let numbers = ["bps", "bps_rd", "bps_wr", "iops", "iops_rd", "iops_wr"];
        let (has, free) = (|k: &str| b["inserted"][k].as_u64().unwrap_or(0), numbers.iter().all(|k| want[k] == 0));
        // The next server may be here already, with limits that the person changed meanwhile.
        if brakes.is_none() && (b["inserted"]["group"] == TOGETHER || numbers.iter().all(|k| has(k) == 0)) {
            continue;
        }
        // It only says the group of one that has limits.
        if numbers.iter().any(|k| want[k] != has(k)) || !free && b["inserted"]["group"] != want["group"] {
            qmp.execute(ep, "block_set_io_throttle", Some(want)).await?;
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
    cmd.arg("release-disks").arg(serde_json::to_string(&(&rt.qmp, Pace::of(&e.vm())))?).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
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
pub async fn stand_guard(of: &str) -> anyhow::Result<()> {
    // With what the person had chosen, which is what has to be left.
    let (ep, pace): (Endpoint, Pace) = serde_json::from_str(of)?;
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
        last = settle(&ep, &mut Connection::default(), pace, None).await;
        if last.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    last
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_person_chose_and_the_brake_live_together() {
        let of = |pace: (u64, u64), brake| {
            let l = limit("disk1", Pace { bytes: pace.0, operations: pace.1 }, brake);
            (l["group"].as_str().unwrap().to_string(), ["bps", "bps_wr", "iops", "iops_wr"].map(|k| l[k].as_u64().unwrap()))
        };
        let mib = 1 << 20;
        assert_eq!(of((0, 0), None), ("disk1".into(), [0; 4]));
        assert_eq!(of((0, 0), Some(8 * mib)), ("disk1".into(), [0, 8 * mib, 0, 128]));
        assert_eq!(of((50 * mib, 0), None), ("machine".into(), [50 * mib, 0, 0, 0]));
        // Never both kinds of the same thing, which QEMU refuses, nor more than the person chose.
        assert_eq!(of((50 * mib, 0), Some(8 * mib)), ("disk1".into(), [8 * mib, 0, 0, 128]));
        assert_eq!(of((2 * mib, 100), Some(8 * mib)), ("disk1".into(), [2 * mib, 0, 100, 0]));
    }
}
