//! Moves a machine to another node, running or stopped. The disks do not have to be shared.
//!
//! What matters is that at most one side can run the machine and that one complete copy always
//! exists. Both sides keep a record of each move on disk, and only the source decides: until it has
//! handed the machine over it is its own, and the target never starts it without being told. The
//! whole state machine is in docs/MIGRATION.md, and what each side does after a crash in `pact`.

use super::brake::Brake;
use super::backup::{Helper, blocking, kill_half_started, kill_stray_helper, share_address, share_commands, starting};
use super::luggage::{Luggage, after};
use super::net_groups::Trust;
use super::*;
use crate::cpu::{self, Level};
use crate::qemu::MAX_VARS;
use crate::nodes::{Link, Peer};
use crate::tasks::Tasks;
use anyhow::{bail, ensure};
use oxhive_backup::nbd;
use std::io;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context as Cx, Poll};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, ReadBuf};
use tokio::task::JoinSet;

mod pact;
use pact::{Act, Did};

/// How often the source gives signs of life, and how long the target waits for them.
const BEAT: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 2 });
const SILENCE: Duration = Duration::from_secs(if cfg!(test) { 5 } else { 20 });
const ANSWER: Duration = Duration::from_secs(if cfg!(test) { 4 } else { 15 });
/// For each disk of a machine that is off to say what it is, and to tell the other node what is coming.
const LOOK: Duration = Duration::from_secs(if cfg!(test) { 10 } else { 60 });
/// The machine is stopped meanwhile: beyond this, it goes on at the source.
const SWITCH: Duration = Duration::from_secs(if cfg!(test) { 12 } else { 60 });
/// The same if it was running: somebody is waiting for it.
const PAUSE: Duration = Duration::from_secs(if cfg!(test) { 12 } else { 15 });
/// How long the machine may be expected to stop, in ms, unless something else is asked for.
const SHORT: u64 = 300;
/// Less than this never fits, and with more somebody notices anyway.
const SENSIBLE: std::ops::RangeInclusive<u64> = 200..=10_000;
/// What the pause takes at most, in ms, apart from the disks and the rest of the memory. Usually it
/// is from 60 to 100, but whoever was told a limit cares about the other times.
const FIXED: f64 = 150.0;
/// Without getting any closer to the end: the guest writes faster than the network copies.
const PATIENCE: Duration = Duration::from_secs(180);
const BROKEN: &str = "The machine failed by itself while it was copied, and it never ran on the other node. Its disks are here: stop it by force and start it again";
/// The other node would open its disks and repeat only what failed: the same as resuming it.
const DRIVE: &str = "A drive of the machine returned an error while it was being moved, and it never ran on the other node. Its disks are here: stop it by force and start it again";
const RESTLESS: &str = "The machine writes to its disks without rest, and their copy does not come to its end";
/// To undo a move QEMU is asked again and again to leave it. After this the machine goes on without waiting for that.
const STUCK: Duration = Duration::from_secs(1);
const LOST: &str = "The connection that copies the disks was lost";
const STALE: &str = "The machine may have run on the other node with the same disks, so it does not go on where it was: start it";
const RETRY: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 5 });
const NO_LIMIT: u64 = if cfg!(test) { 4 << 20 } else { 1 << 40 };
/// Bytes per second with which QEMU does not get to the end of the memory, nor look for more.
const HOLD: u64 = 64 << 10;
/// The same while both sides record what they may do. No limit holds back empty memory: QEMU only counts what it has
/// put together, 32 KiB every 0.1 s, which is `EMPTY` of it.
const STILL: u64 = 100;
/// Bytes per ms. Measured with 8.2.2 and 11.1.4.
const EMPTY: f64 = 142.0 * 1048.576;
/// Without holding it back, the most that a processor goes through, in bytes per ms.
const EMPTY_FREE: f64 = 16e6;
/// With less memory than this left, or than what goes in these ms, QEMU can stop a machine that changes nothing
/// before anybody asks it how it goes.
const NEAR: f64 = (1u64 << 30) as f64;
const NEAR_MS: f64 = 1000.0;
/// So near the end of the memory, in ms, a machine that changes little is sent more and more slowly, but not below this in
/// bytes per second. At full speed QEMU could send all that it changed between two looks at it, and stop it by itself
/// without anybody having measured how long that would be.
const END_MS: f64 = 200.0;
const SLOWEST: u64 = 1 << 20;
/// What a machine writes to its disks all the time, even if it does nothing.
const NOTHING: u64 = 64 << 10;

pub(super) mod stay;
pub(in crate::manager) mod wait;

/// Whether QEMU can be told how fast the last part of the memory will go. Before 8.2 it cannot.
async fn exact(#[cfg_attr(not(test), expect(unused_variables))] data: &Path, e: &Entry) -> anyhow::Result<bool> {
    #[cfg(test)]
    if tests::when(data) == Some(tests::When::Old) {
        return Ok(false);
    }
    Ok(e.qmp("query-migrate-parameters", None).await.map_err(plain)?.get("avail-switchover-bandwidth").is_some())
}

/// What is said before a move from an older one.
const INEXACT: &str = "QEMU is older than 8.2 on this node. Moves have not been tried with it, and it cannot be told how fast the end of the memory will go, so the machine may be stopped for longer than what was allowed";

/// Where the tests interrupt a migration, or the start of a QEMU. Those of high availability with real servers do it with a
/// file in the data folder, which only a debug build looks at.
#[cfg(not(test))]
pub(super) async fn reached(data: &Path, point: &str) {
    let stop = data.join("stop-at");
    if cfg!(debug_assertions) && std::fs::read_to_string(&stop).is_ok_and(|p| p == point) {
        let _ = std::fs::write(data.join("stopped-at"), point);
        while stop.exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
}
#[cfg(test)]
pub(super) use tests::reached;

/// The target says that the disks are safe without having waited for them. Only in a debug build, for the trial with
/// real servers to show that it would notice: in the others this is not even compiled. QEMU flushes them as it closes them
/// too, so it is also opened without that.
#[cfg(debug_assertions)]
pub(super) fn careless(data: &Path) -> bool {
    data.join("unwaited").exists()
}
#[cfg(not(debug_assertions))]
pub(super) const fn careless(_: &Path) -> bool {
    false
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Stage {
    // At the source.
    /// The machine is ours; the target has nothing it could start.
    Copying,
    /// Only on disk, or after a restart: we do not know whether we told the target to start it.
    Promised,
    /// The point of no return: the target may start it, so we do not until it says no.
    HandedOver,
    /// It stays here; the target still has to be told to forget it.
    Kept,
    /// It runs at the target: our copy is no longer needed.
    Moved,
    /// Our copy is out of the way; the target can forget the record.
    Gone,
    // At the target.
    Arriving,
    /// May be told to start at any moment. That it was is said by its seal, not here.
    Armed,
    /// Everything is here, but the source decides.
    Received,
    /// The source gave it to us: from now on it is ours.
    Owned,
    /// It has started (or it was stopped, and is safely here).
    Started,
    /// It never started here and never will.
    Refused,
}
use Stage::*;

#[derive(Clone, Serialize, Deserialize)]
struct Record {
    id: String,
    /// Fingerprint of the other node.
    node: String,
    stage: Stage,
    vm: Vm,
    /// With its memory, or only the disks of a stopped machine.
    live: bool,
    /// It was running, and not paused.
    resume: bool,
    /// Source: its QEMU may still have our jobs and nodes.
    hooked: bool,
    /// Target: the QEMU that waits for it.
    runtime: Option<Runtime>,
    /// Its disks are the same for both nodes: neither of them deletes them (`stay.rs`).
    #[serde(default)]
    stays: bool,
    /// With `stays`: it may have run at the target, so the memory that the source has is older than
    /// the disks and must not go on.
    #[serde(default)]
    stale: bool,
    /// When it was `Promised` or `Armed`: see `pact::boot`.
    #[serde(default)]
    boot: Option<String>,
    /// Its folder says that it came with this move. The records of earlier versions do not promise it.
    #[serde(default)]
    marked: bool,
    /// `Refused` by an earlier version, and there is a machine here that may be what it did not get to
    /// delete, while the other node runs it. False once a person has decided.
    #[serde(default)]
    doubtful: Option<bool>,
    /// Target: the source has an earlier version, and what that one lost was still kept here.
    #[serde(default)]
    recalled: bool,
    /// What it has of its own for backups and snapshots (`luggage.rs`), if both sides know it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rules: Option<Value>,
    /// Source: what has to be said of them once it is there.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    told: Vec<String>,
}

#[derive(Clone, Default, Serialize)]
struct Progress {
    phase: &'static str,
    done: u64,
    total: u64,
    /// Why it does not go on by itself.
    note: Option<String>,
}

pub(super) struct Move {
    record: Mutex<Record>,
    progress: Mutex<Progress>,
    cancel: AtomicBool,
    /// A task is taking care of it.
    active: AtomicBool,
    /// We have tried to record the hand-over, so the disk may say that it happened.
    handing: AtomicBool,
    /// Its record is gone, and with it the right to write or delete anything. Set under the lock of the record.
    forgotten: AtomicBool,
    /// Decisions about it, one at a time.
    turn: tokio::sync::Mutex<()>,
    arrival: Mutex<Option<Arc<Arrival>>>,
    /// What carries the disks and the memory of the local QEMU to the other node.
    tunnels: Mutex<JoinSet<()>>,
    /// Set when the other node leaves one of the disks halfway. QEMU is not told until `cut`.
    lost: tokio::sync::watch::Sender<bool>,
    /// How long the machine was stopped to undo it.
    halted: Mutex<Option<Duration>>,
    /// At the source: since when its QEMU does not answer, while the move has to be undone.
    silent: Mutex<Option<Instant>>,
    /// Why it did not get to run at the target.
    fate: Mutex<Option<String>>,
    /// At the target: its QEMU answered that it could not begin to run it. Never written down: whoever does not
    /// know it has to suppose that it ran.
    unrun: AtomicBool,
    /// At the source, where it came back: it waits, stopped and with its memory, for a disk that cannot be read.
    waits: AtomicBool,
    /// At the source: for how many ms the machine was expected to stop, the last time that it was going to.
    expected: Mutex<Option<f64>>,
    /// Of that, what the end of the copy of its disks was reckoned to take.
    ending: Mutex<f64>,
    /// What opening its disks at the target is estimated to add to the pause, in ms.
    reopen: Mutex<f64>,
    /// The longest pause that somebody accepted while it was moving, in ms. It only makes longer the one there was.
    accepted: Mutex<Option<f64>>,
    /// The longest pause that counts now, in ms.
    longest: Mutex<f64>,
    /// For how long it would have to be stopped, while that is more than what is allowed.
    need: Mutex<Need>,
    /// At the target: the ms that it took to have its replicated disks.
    took: Mutex<Option<f64>>,
    /// At the target: the store did not say whether it gave them, and nobody has told its QEMU to go on.
    untouched: AtomicBool,
    /// Since when the source has it promised.
    promised: Mutex<Option<Instant>>,
}

impl crate::tasks::Count for Move {
    fn told(&self) -> Option<crate::tasks::Progress> {
        let p = self.progress.lock().unwrap().clone();
        let doing = match p.phase {
            "preparing" => "Preparing it",
            "disks" => "Copying the disks",
            "memory" => "Copying the memory",
            "handing over" => "Handing it over",
            _ => "Finishing",
        };
        let doing = p.note.unwrap_or_else(|| doing.into());
        Some(crate::tasks::Progress { done: p.done, total: p.total, doing: Some(doing), waiting: false, stopping: self.cancel.load(Ordering::SeqCst) })
    }
}

/// What the target prepares before the machine is its own.
struct Arrival {
    entry: Arc<Entry>,
    /// Holds the disks of a stopped machine.
    helper: tokio::sync::Mutex<Option<Helper>>,
    disks: nbd::Address,
    memory: nbd::Address,
    /// The state of its TPM that is on disk for certain.
    tpm: Mutex<Option<Vec<u8>>>,
}

/// What the source says about the machine so that the target can judge.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Offer {
    vm: Vm,
    /// Exact size of each disk, and what they may take up in all.
    disks: Vec<u64>,
    used: u64,
    iso: Option<u64>,
    /// Sizes of the UEFI code and of its variables, if it already has them.
    uefi: Option<(u64, Option<u64>)>,
    live: Option<Live>,
    /// Where the source asks to put the disks.
    #[serde(default)]
    location: Option<String>,
    /// The disks are not copied: identity of each of their locations, by its name at the source.
    #[serde(default)]
    stays: Option<BTreeMap<String, String>>,
    /// File that the source has just made in each of those locations. An earlier version does not say it.
    #[serde(default)]
    proof: Option<String>,
    /// It comes even if what is guaranteed there cannot be kept.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    anyway: bool,
    /// The source knows of limits of disks and of network, of guarantees and of memory given back: if the machine
    /// has none, it is because nobody chose them.
    #[serde(default)]
    says_all: bool,
    /// The same as in the record. An earlier version does not say it, nor listens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rules: Option<Value>,
    /// Its disks in doubt (`failed.rs`), if they stay where they are. An earlier version does not listen, and that doubt is lost.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    doubtful: BTreeSet<usize>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Live {
    version: (u64, u64),
    machine: String,
    accel: String,
    /// With a level, a text that no version from before the levels takes for the name of a processor: it would make it with
    /// what the model has and nothing else, and the memory is of another one.
    cpu: String,
    /// The processor that it was started with, if it is not all that of its node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) level: Option<Level>,
    /// What it has of `WINDOWS_HELPS`. Its settings may have changed their meaning since it started.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    helps: Vec<String>,
    /// Whether virtual machines can run inside it, for the same reason. An earlier version does not say it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    nests: Option<bool>,
    /// The revision of its QEMU, if the queues of its devices are long (`queues.rs`). An earlier version does not say it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    long_queues: Option<String>,
    processor: Processor,
    pub(super) running: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Processor {
    model: String,
    features: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "ask", rename_all = "lowercase")]
enum Ask {
    /// Answered with what it understands of the machines of others. A node from before this closes
    /// the connection.
    Knows,
    Check { offer: Offer },
    /// What a machine that would come would lose with the rules that count there. Whoever answers takes
    /// those that it has of its own.
    Rules { rules: Value },
    /// Whether what whoever asks says of the accepted tags of a machine counts there.
    Tags,
    /// The same of its groups in the networks of the node, and which of these no group there has.
    Groups { names: super::net_groups::Names },
    /// Which of those who have a machine here would not have it, or not all of it, there. `has` are its tags, and
    /// `tags` what was accepted of them.
    People { id: u32, identity: String, has: Vec<String>, tags: Option<Value>, those: Vec<crate::auth::Holder> },
    /// Who has the protected machines of whoever says it, by their identity. All of them: it replaces what was said before.
    Names { names: BTreeMap<String, Vec<String>> },
    /// Whether it knows how to receive the state of a TPM.
    Tpm,
    /// Who it is for an NFS server.
    Nfs,
    /// Whether the machine with that identity is there.
    Has { identity: String },
    /// Followed by `vars` bytes with the UEFI variables and `tpm` with the state of the TPM.
    Prepare {
        id: String,
        offer: Offer,
        vars: u64,
        #[serde(default, skip_serializing_if = "is_zero")]
        tpm: u64,
    },
    Ping,
    /// As much work as taking its replicated disks.
    Rehearse,
    /// Puts on disk what has been copied so far. The last one closes the disks to the source.
    Flush { last: bool },
    /// Everything that is slow to record is recorded now, while the machine still runs.
    Arm { vm: Vm },
    Receive { vm: Vm },
    /// From here on, the connection carries a disk or the memory.
    Stream { id: String, what: What },
    Go { id: String },
    /// Like `Go`, but answers as soon as the machine runs, with everything else still to be done.
    Run { id: String },
    /// We do not know whether we told it to go. If we did not, it never will.
    Back { id: String },
    Abort { id: String },
    Forget { id: String },
    /// The scheduled actions of a machine, to know which would go with it or for them to be kept.
    Actions { parcel: actions::Parcel },
    /// How long the disks that stay may take to be opened there, in ms. Only for a node that knows `REOPEN`.
    Reopen { offer: Offer },
    /// Why the machine is off although it was told as started, if it did not get to run. Only for a node
    /// that knows `FATE`.
    Fate { id: String },
    /// Whether it holds the lock of its folder in the location with that identity. An earlier version closes the connection.
    /// With the name of a file, whether it sees it there.
    Locks { location: String, look: Option<String> },
    /// Whether it sees that these disks of the location with that identity are locked. An earlier version closes the connection.
    Locked { location: String, files: Vec<String> },
    /// How long taking the replicated disks of a machine that would come takes there now, in ms. Only for a node
    /// that knows `HAND`.
    Hand { offer: Offer },
    /// How long it takes there to put something on disk in that location, in ms. Only for a node that knows `SETTLE`.
    Settle { location: Option<String> },
    /// Like `Rehearse`, on a connection of its own: nobody waits for the answer.
    RehearseOf { id: String },
    /// How long it took for one that has just come, to tell it from what QEMU took to open them.
    Took { id: String },
}

impl Link {
    /// Whether the other node understands that. One from before `Knows` closes the connection.
    async fn knows(&mut self, what: &str) -> bool {
        self.try_ask(&Ask::Knows, Duration::from_secs(20)).await.is_ok_and(|k| k.is_ok_and(|k| k.as_array().is_some_and(|l| l.iter().any(|x| x == what))))
    }
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum What {
    Disk(usize),
    Memory,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Trip {
    /// Fingerprint of the target.
    pub node: String,
    /// MiB per second; without limit by default.
    #[serde(default)]
    pub limit_mib: Option<u64>,
    /// Seconds without getting closer to the end before giving up.
    #[serde(default)]
    pub patience_secs: Option<u64>,
    /// The machine is only stopped if it is expected to be for less than these ms; 300 by default, and
    /// with replicated disks what the nodes that keep them take besides, up to 1000 in all unless the plan to empty the node said more.
    #[serde(default)]
    pub pause_ms: Option<u64>,
    /// Without slowing the machine down if it changes faster than it is copied: it gives up instead.
    #[serde(default)]
    pub never_slow: bool,
    /// Storage location of the target for its disks; none for its data folder.
    #[serde(default)]
    pub location: Option<String>,
    /// Whether its disks are copied. If not said, they stay where they are if the target sees them too.
    /// If it has their location and they only cannot be had there at that moment, nothing is moved.
    #[serde(default)]
    pub disks: Option<Disks>,
    /// Also where what it was guaranteed cannot be kept: nobody is there to choose another node.
    #[serde(skip)]
    pub anyway: bool,
    /// Also where part of what was chosen for it does not count, because that node has an earlier version.
    #[serde(default)]
    pub lose: bool,
    /// Copies its disks while it runs although it is not known whether its QEMU can lose a write then.
    #[serde(default)]
    pub risk: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Disks {
    /// Without copying them, or it does not move.
    Stay,
    Copy,
}

/// What both sides say of a move that has not begun.
struct Terrain {
    offer: Offer,
    reasons: Vec<String>,
    /// How many of them only say that something could not be known.
    unsure: usize,
    /// Why its disks have to be copied, if they could have stayed.
    why: Option<String>,
    /// What could not be checked, and does not prevent it.
    note: Option<String>,
    /// What opening its disks at the target is estimated to add to the pause, in ms.
    reopen: f64,
    /// The same of having those that are replicated.
    hand: f64,
    /// For how long it would be stopped if it writes without rest to disks that are copied: see `Ends`.
    restless: Option<f64>,
    /// What it would run without there. Whoever moves it has to accept it.
    loses: Option<String>,
    /// What is not known of its QEMU, and may lose something of the copy. Also to be accepted.
    risk: Option<String>,
    _proof: Option<stay::Proof>,
}

enum Outcome {
    Done,
    /// The machine is again at the source.
    Back(String),
    /// Nobody starts it until this is known.
    Unknown(String),
}

/// Something that is waited for out of the stack.
type Apart<'a, T> = std::pin::Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Whoever runs the machine during the copy, or an auxiliary QEMU if it is stopped.
enum Engine {
    Vm(Arc<Entry>),
    Helper(Box<tokio::sync::Mutex<Helper>>),
}

impl Live {
    /// Those of a QEMU that waits for the memory of this machine, equal to the one where it ran.
    pub(super) fn args(&self, vm: &Vm, build: impl FnOnce(&Vm, &[String]) -> Vec<String>) -> anyhow::Result<Vec<String>> {
        // What it has for Windows is what is said here, and not what its settings would give now. The console of an Android is a device, and stays.
        let mut vm = vm.clone();
        if vm.settings.system != crate::model::System::Android {
            vm.settings.system = Default::default();
        }
        let mut args = build(&vm, std::slice::from_ref(&self.accel));
        // Values from another node: they must not carry more options with them.
        let helps: Vec<&str> = qemu::WINDOWS_HELPS.into_iter().filter(|h| self.helps.iter().any(|l| l == h)).collect();
        ensure!(helps.len() == self.helps.len(), "invalid processor from the source");
        let cpu = match &self.level {
            Some(l) => {
                ensure!(self.cpu == levelled(&l.model), "invalid processor from the source");
                cpu::check(&l.with, self.nests != Some(false))?;
                &l.model
            }
            None => &self.cpu,
        };
        for (option, value) in [("-machine", &self.machine), ("-cpu", cpu)] {
            ensure!(crate::model::is_safe_name(value, 64), "invalid {option} from the source");
            let value = if option == "-cpu" {
                let whole = self.level.as_ref().map_or_else(|| value.clone(), Level::option);
                qemu::processor(&whole, self.nests != Some(false), &helps)
            } else { value.clone() };
            match args.iter().position(|a| a == option) {
                // What we say about the type of machine after its name stays. All of the processor is said by the source.
                Some(i) => {
                    let rest = args[i + 1].find(',').filter(|_| option == "-machine").map_or("", |at| &args[i + 1][at..]);
                    args[i + 1] = format!("{value}{rest}");
                }
                None => args.extend([option.into(), value]),
            }
        }
        args.extend(["-S", "-incoming", "defer"].map(String::from));
        Ok(args)
    }
}

impl Engine {
    async fn exec(&self, cmd: &str, args: Value) -> anyhow::Result<Value> {
        let args = Some(args).filter(|a| !a.is_null());
        match self {
            Engine::Vm(e) => e.qmp(cmd, args).await.map_err(plain),
            Engine::Helper(h) => h.lock().await.exec(cmd, args).await,
        }
    }

    /// Until QEMU has stopped the machine by itself. When it was last seen running.
    async fn ended(&self) -> anyhow::Result<Instant> {
        let mut running = Instant::now();
        loop {
            let asked = Instant::now();
            if migration_state(&self.exec("query-migrate", Value::Null).await?)? == "pre-switchover" {
                return Ok(running);
            }
            running = asked;
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    /// Our mirrors, in order. One that is missing is an error.
    async fn mirrors(&self, count: usize) -> anyhow::Result<Vec<Value>> {
        let all = self.exec("query-jobs", Value::Null).await?;
        let find = |i: usize| all.as_array()?.iter().find(|j| j["id"] == mirror(i)).cloned();
        let mut ours: Vec<_> = (0..count).map(|i| find(i).with_context(|| format!("QEMU stopped copying disk {i}"))).collect::<anyhow::Result<_>>()?;
        // With `careful`, one that fails waits instead of ending.
        if ours.iter().any(|j| matches!(j["status"].as_str(), Some("paused" | "standby"))) {
            let all = self.exec("query-block-jobs", Value::Null).await?;
            for j in &mut ours {
                let state = all.as_array().into_iter().flatten().find(|b| b["device"] == j["id"]).and_then(|b| b["io-status"].as_str());
                match state {
                    Some("nospace") => j["error"] = json!("there is no space left"),
                    Some("failed") => j["error"] = json!("a disk could not be read here or written there"),
                    _ => {}
                }
            }
        }
        Ok(ours)
    }
}

/// QEMU 8.2.0 to 8.2.2 can hang for ever, and the guest with it, if a mirror begins or ends while
/// another one copies what the guest writes (corrected in 8.2.3, "mirror: Don't call
/// job_pause_point() under graph lock"). Who packages it may have corrected it without saying so.
fn is_fragile(version: &Value) -> bool {
    let n = |k: &str| version["qemu"][k].as_u64();
    (n("major"), n("minor")) == (Some(8), Some(2)) && n("micro").is_some_and(|m| m <= 2)
}

/// Releases the move even if its task dies; then `follow_moves` takes over.
struct Active(Arc<Move>);

impl Active {
    fn new(m: &Arc<Move>) -> Option<Self> {
        (!m.active.swap(true, Ordering::SeqCst)).then(|| Self(m.clone()))
    }
}

impl Drop for Active {
    fn drop(&mut self) {
        self.0.active.store(false, Ordering::SeqCst);
    }
}

impl Move {
    fn new(record: Record) -> Arc<Self> {
        Arc::new(Self {
            record: Mutex::new(record),
            progress: Default::default(),
            cancel: Default::default(),
            active: Default::default(),
            handing: Default::default(),
            forgotten: Default::default(),
            turn: Default::default(),
            arrival: Default::default(),
            tunnels: Default::default(),
            lost: Default::default(),
            halted: Default::default(),
            silent: Default::default(),
            fate: Default::default(),
            unrun: Default::default(),
            waits: Default::default(),
            expected: Default::default(),
            ending: Default::default(),
            took: Default::default(),
            untouched: Default::default(),
            reopen: Default::default(),
            accepted: Default::default(),
            longest: Mutex::new(SHORT as f64),
            need: Default::default(),
            promised: Default::default(),
        })
    }

    /// Closes what QEMU has open towards the other node, also if it is waiting for it.
    fn cut(&self) {
        self.tunnels.lock().unwrap().abort_all();
    }

    async fn is_lost(&self) {
        let _ = self.lost.subscribe().wait_for(|l| *l).await;
    }

    fn record(&self) -> Record {
        self.record.lock().unwrap().clone()
    }

    fn stage(&self) -> Stage {
        self.record.lock().unwrap().stage
    }

    pub(super) fn is_of(&self, vm: u32) -> bool {
        self.record.lock().unwrap().vm.id == vm
    }

    /// The machine must not be touched here.
    fn fences(&self) -> bool {
        let r = self.record.lock().unwrap();
        matches!(r.stage, Copying | Promised | HandedOver | Moved | Gone) || r.stage == Kept && r.hooked || r.doubtful == Some(true)
    }

    fn phase(&self, phase: &'static str, done: u64, total: u64) {
        *self.progress.lock().unwrap() = Progress { phase, done, total, note: None };
    }

    fn note(&self, note: String) {
        self.progress.lock().unwrap().note = Some(note);
    }

    /// The longest pause, in ms: `before`, or what was accepted since then if it is longer.
    fn allowed(&self, before: f64) -> f64 {
        let ms = self.accepted.lock().unwrap().map_or(before, |a| a.max(before));
        *self.longest.lock().unwrap() = ms;
        ms
    }

    /// It would be stopped for `ms`, which is too long, so it goes on running.
    fn needs(&self, ms: f64) {
        self.need.lock().unwrap().see(ms, Instant::now());
    }

    fn go_on(&self) -> anyhow::Result<()> {
        ensure!(!self.cancel.load(Ordering::SeqCst), "Migration cancelled");
        Ok(())
    }

    fn arrival(&self) -> Option<Arc<Arrival>> {
        self.arrival.lock().unwrap().clone()
    }

    /// Asks the target without making a cancellation wait for the answer.
    async fn ask(&self, link: &mut Link, q: Ask, limit: Duration) -> anyhow::Result<Value> {
        let cancelled = async {
            while self.go_on().is_ok() {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        };
        tokio::select! {
            r = link.ask(&q, limit) => r,
            _ = cancelled => bail!("Migration cancelled"),
        }
    }
}

fn plain(e: Error) -> anyhow::Error {
    anyhow::anyhow!(e.message)
}

/// The places of the devices are recorded, so that they are the same everywhere.
const PORTS: &str = "ports";
/// To say who would lose a machine. A plan for a whole node asks it for each one.
const PEOPLE: Duration = Duration::from_secs(8);
const ACTIONS: &str = "actions";
/// It says whether what arrived is off because it did not get to run.
const FATE: &str = "fate";
/// It says how long its drives may take to open the disks.
const REOPEN: &str = "reopen";
/// It says how long it would take to have the replicated disks.
const HAND: &str = "hand";
/// It says how long it takes to put something on disk where the copies would be.
const SETTLE: &str = "settle";
/// The limits and the guarantees that came after the first ones.
const LIMITS: &str = "limits";
/// The device through which a guest gives its memory back.
const GIVES: &str = "gives";
/// The disks on the root bus that say their number inside.
const ROOTED: &str = "rooted";
/// Whether virtual machines can run inside.
const NESTED: &str = "nested";
/// The processor that each machine has (`cpu.rs`).
const LEVELS: &str = "levels";

fn forget_file(file: &Path) -> anyhow::Result<()> {
    match std::fs::remove_file(file) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

/// What travels beside the settings, which an earlier version leaves out without a word.
fn needs_later(vm: &Vm) -> Vec<(&'static str, &'static str)> {
    let all = || std::iter::once(&vm.settings).chain(&vm.next);
    let limits = all().any(|s| s.resources.is_some_and(|r| r.has_later()));
    let gives = vm.shape.is_some_and(|s| s.gives) || all().any(|s| s.gives_back());
    let rooted = vm.shape.is_some_and(|s| s.rooted) && vm.disks.iter().any(|d| matches!(d.seat, Some(crate::model::Seat::Fixed(_))));
    let bare = all().any(|s| s.nested == Some(false));
    let level = all().any(|s| s.processor() != cpu::NODE);
    [(level, (LEVELS, "the kind of processor of each machine")), (bare, (NESTED, "whether virtual machines can run inside a machine")), (rooted, (ROOTED, "the numbers that disks on the root bus say inside")), (limits, (LIMITS, "limits of disks and of network, nor guarantees")), (gives, (GIVES, "machines that give their free memory back"))].into_iter().filter(|n| n.0).map(|n| n.1).collect()
}

fn needs_ports(vm: &Vm) -> bool {
    vm.shape.is_some() || vm.disks.iter().any(|d| d.seat.is_some()) || (0..vm.disks.len()).any(|i| vm.number(i) != i) || vm.settings.networks.iter().any(|c| c.seat.is_some())
}

fn without_places(vm: &mut Vm) {
    vm.disks.iter_mut().for_each(|d| d.place = None);
}

fn mirror(disk: usize) -> String {
    format!("mirror{disk}")
}

/// A record that must survive a power cut: whoever reads it decides who runs the machine.
fn write_durable(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    write_atomic(path, bytes)?;
    // The rename has to reach the disk too.
    if cfg!(unix) { sync_dir(path.parent().context("no folder")?) } else { sync_file(path) }
}

fn sync_file(path: &Path) -> anyhow::Result<()> {
    Ok(std::fs::OpenOptions::new().write(true).open(path)?.sync_all()?)
}

fn sync_dir(path: &Path) -> anyhow::Result<()> {
    if cfg!(unix) {
        std::fs::File::open(path)?.sync_all()?;
    }
    #[cfg(test)]
    tests::power::folder(path);
    Ok(())
}

/// What a side did, according to its seal. Older versions put theirs on disk before acting.
fn did(r: &Record, seal: &Path) -> anyhow::Result<Did> {
    Ok(pact::did(pact::is_broken(seal)?, r.boot.as_deref().is_none_or(pact::same_boot)))
}

fn missing(r: &std::io::Result<()>) -> bool {
    r.as_ref().is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
}

fn remove_dir(path: &Path) -> anyhow::Result<()> {
    let r = storage::remove_folder(path);
    if missing(&r) { Ok(()) } else { r.with_context(|| format!("could not delete {}", path.display())) }
}

/// In the folder of a machine that arrives, the id of its move. The number of a machine is used again,
/// so it does not tell whose folder it is.
const MARK: &str = "arrived.move";

fn came_with(dir: &Path, id: &str) -> bool {
    std::fs::read_to_string(dir.join(MARK)).is_ok_and(|t| t == id)
}

/// Where the folder of an arrival is made and deleted, so that with its number it is always whole.
fn aside(dir: &Path, id: &str) -> PathBuf {
    dir.with_file_name(format!(".move-{id}"))
}

/// On Windows the files stay open for a moment after a process ends, and others look at the new ones.
fn insist(f: impl Fn() -> anyhow::Result<()>) -> anyhow::Result<()> {
    (0..20).find_map(|_| f().ok().or_else(|| { std::thread::sleep(Duration::from_millis(100)); None })).map_or_else(&f, Ok)
}

fn make_arrival(dir: &Path, id: &str) -> anyhow::Result<()> {
    let new = aside(dir, id);
    std::fs::create_dir(&new)?;
    write_durable(&new.join(MARK), id.as_bytes())?;
    insist(|| {
        ensure!(!dir.exists(), "{} already exists", dir.display());
        Ok(std::fs::rename(&new, dir)?)
    })?;
    sync_dir(new.parent().context("a folder without a place")?)
}

/// Deletes what arrived with a move, and nothing else that has the same number.
fn remove_arrival(dir: &Path, id: &str) -> anyhow::Result<()> {
    let old = aside(dir, id);
    if came_with(dir, id) {
        std::fs::rename(dir, &old).with_context(|| format!("could not delete {}", dir.display()))?;
        sync_dir(old.parent().context("a folder without a place")?)?;
    }
    remove_dir(&old)
}

/// Whether the process is still the QEMU we started, and not another one with its number.
fn is_alive(rt: &Runtime, kill: bool) -> bool {
    let pid = Pid::from_u32(rt.pid);
    let mut sys = System::new();
    let kind = ProcessRefreshKind::nothing().with_cmd(sysinfo::UpdateKind::Always).with_cwd(sysinfo::UpdateKind::Always);
    sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), true, kind);
    let control = qemu::control_of(&rt.qmp);
    // A confined one does not have it, but it runs in the folder of its machine.
    let folder = match &rt.qmp { Endpoint::Unix(path) => Path::new(path).parent().and_then(|d| std::fs::canonicalize(d).ok()), Endpoint::Tcp(_) => None };
    let ours = |p: &sysinfo::Process| p.cmd().iter().any(|a| a.to_string_lossy().strip_prefix(&*control).is_some_and(|rest| rest.starts_with(','))) || folder.is_some() && p.cwd() == folder.as_deref() && p.name().to_string_lossy().starts_with("qemu-system");
    let Some(p) = sys.process(pid).filter(|p| ours(p)) else {
        return false;
    };
    if kill {
        p.kill();
        crate::process::wait(pid);
    }
    !kill
}

/// The files of a machine that a migration moves or can do without.
fn is_known(name: &str) -> bool {
    let numbered = |prefix: &str, suffix: &str| {
        name.strip_prefix(prefix).and_then(|n| n.strip_suffix(suffix)).is_some_and(|n| n.parse::<usize>().is_ok())
    };
    ["config.json", "runtime.json", "efi-vars.fd", "screen.png", "qemu.log", "helper.log", "helper.pid", "starting.pid", "guard.log", "guard.released", "seed.iso", "efi-vars.old.fd", "moving.json", "aside", "metrics.bin", "metrics.part", "tpm", "tpm.pid", "tpm.log", MARK, super::LARGEST, super::copy_base::LIST, super::copy_live::FILE, super::failed::FILE].contains(&name)
        || name.ends_with(".sock")
        || name.ends_with(".tmp")
        || numbered("disk-", ".qcow2")
        || name.starts_with(super::failed::COPY)
        || numbered("disk-", ".locked.qcow2")
        || numbered("efi-vars.old-", ".fd")
}

impl Live {
    /// The QEMU that would have it go on here, if that is all that is different.
    pub(super) fn needs_back(&self, now: (u64, u64)) -> Option<(u64, u64)> {
        if self.long_queues.is_some() && now >= queues::LOOKS && now > self.version {
            return Some(self.version);
        }
        if self.level.is_some() {
            return (now < self.version).then_some(self.version);
        }
        (now != self.version && (self.accel == "tcg" || processor() == self.processor)).then_some(self.version)
    }

    /// Of a machine for PC on KVM, a model whose content nobody has said.
    fn is_vague(&self) -> bool {
        self.level.is_none() && self.accel == "kvm" && cpu::GENERATIONS.iter().any(|g| g.model() == self.cpu)
    }
}

/// Whether that type of machine is a PC, the only ones with levels.
fn is_pc(machine: &str) -> bool {
    machine.starts_with("pc")
}

fn levelled(model: &str) -> String {
    format!("{model} with a level")
}

fn processor() -> Processor {
    let info = std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
    let find = |key: &str| info.lines().find(|l| l.starts_with(key)).and_then(|l| l.split_once(':')).map_or(String::new(), |(_, v)| v.trim().into());
    Processor { model: find("model name"), features: find("flags") }
}

fn gib(n: u64) -> String {
    format!("{:.1} GiB", n as f64 / (1u64 << 30) as f64)
}

trait Pipe: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Pipe for T {}

async fn dial(address: &nbd::Address) -> anyhow::Result<Box<dyn Pipe>> {
    Ok(match address {
        nbd::Address::Tcp(port) => {
            let s = tokio::net::TcpStream::connect(("127.0.0.1", *port)).await?;
            s.set_nodelay(true)?;
            Box::new(s)
        }
        #[cfg(unix)]
        nbd::Address::Unix(path) => Box::new(tokio::net::UnixStream::connect(path).await?),
        #[cfg(not(unix))]
        nbd::Address::Unix(_) => bail!("Unix sockets are not available on this system"),
    })
}

async fn join(mut a: impl Pipe, mut b: impl Pipe) {
    let _ = tokio::io::copy_bidirectional_with_sizes(&mut a, &mut b, 1 << 18, 1 << 18).await;
}

/// The other node, as the QEMU that copies a disk to it sees it: if it goes away halfway, nothing
/// more is heard of it, and whoever waits for `lost` decides when QEMU is told.
struct Far<P> {
    pipe: P,
    lost: Arc<Move>,
    /// QEMU has finished with it.
    done: bool,
}

impl<P: Pipe> Far<P> {
    fn lose<T>(&self) -> Poll<T> {
        self.lost.lost.send_replace(true);
        Poll::Pending
    }
}

impl<P: Pipe> AsyncRead for Far<P> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Cx<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let before = buf.filled().len();
        match Pin::new(&mut self.pipe).poll_read(cx, buf) {
            Poll::Ready(r) if !self.done && (r.is_err() || buf.filled().len() == before) => self.lose(),
            r => r,
        }
    }
}

impl<P: Pipe> AsyncWrite for Far<P> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Cx<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        match Pin::new(&mut self.pipe).poll_write(cx, buf) {
            Poll::Ready(Err(_)) => self.lose(),
            r => r,
        }
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Cx<'_>) -> Poll<io::Result<()>> {
        match Pin::new(&mut self.pipe).poll_flush(cx) {
            Poll::Ready(Err(_)) => self.lose(),
            r => r,
        }
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Cx<'_>) -> Poll<io::Result<()>> {
        self.done = true;
        Pin::new(&mut self.pipe).poll_shutdown(cx)
    }
}

/// Where a QEMU of this machine can reach us or wait for us, never from outside.
pub(super) fn local_address(dir: &Path, name: &str) -> anyhow::Result<nbd::Address> {
    Ok(match Manager::endpoint_in(dir, name)? {
        Endpoint::Tcp(port) => nbd::Address::Tcp(port),
        Endpoint::Unix(path) => {
            let _ = std::fs::remove_file(&path);
            nbd::Address::Unix(path.into())
        }
    })
}

pub(super) fn migration_uri(address: &nbd::Address) -> String {
    match address {
        nbd::Address::Tcp(port) => format!("tcp:127.0.0.1:{port}"),
        nbd::Address::Unix(path) => format!("unix:{}", path.display()),
    }
}

/// Takes one connection of the local QEMU and carries it to the target, until `Move::cut`.
async fn tunnel(m: &Arc<Move>, mut link: Link, what: What, dir: &Path) -> anyhow::Result<nbd::Address> {
    link.ask(&Ask::Stream { id: m.record().id, what }, ANSWER).await?;
    let lost = m.clone();
    let carry = async move |s| match what {
        What::Disk(_) => join(s, Far { pipe: link.0, lost, done: false }).await,
        What::Memory => join(s, link.0).await,
    };
    let name = match what {
        What::Disk(i) => format!("move{i}.sock"),
        What::Memory => "move.sock".into(),
    };
    #[cfg(unix)]
    {
        let path = dir.join(name);
        let _ = std::fs::remove_file(&path);
        let l = tokio::net::UnixListener::bind(&path)?;
        m.tunnels.lock().unwrap().spawn(async move {
            if let Ok((s, _)) = l.accept().await {
                drop(l);
                carry(s).await;
            }
        });
        Ok(nbd::Address::Unix(path))
    }
    #[cfg(not(unix))]
    {
        let _ = (dir, name);
        let l = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
        let port = l.local_addr()?.port();
        m.tunnels.lock().unwrap().spawn(async move {
            if let Ok((s, _)) = l.accept().await {
                drop(l);
                let _ = s.set_nodelay(true);
                carry(s).await;
            }
        });
        Ok(nbd::Address::Tcp(port))
    }
}

/// How long each step took while the machine was stopped.
struct Steps {
    last: Instant,
    text: String,
}

impl Steps {
    fn new() -> Self {
        Self { last: Instant::now(), text: String::new() }
    }

    fn done(&mut self, step: &str) {
        self.text += &format!(" {step} {}", self.last.elapsed().as_millis());
        self.last = Instant::now();
    }
}

/// What the last flushes of the disks of both sides took, to know what one would take with the
/// machine stopped.
struct Pace {
    /// The least that a flush takes, in ms.
    least: f64,
    /// Bytes per ms, once there was enough to write.
    speed: f64,
    /// The most that the machine wrote during one of them.
    burst: f64,
}

impl Pace {
    fn new() -> Self {
        Self { least: f64::MAX, speed: 50_000.0, burst: 0.0 }
    }

    fn see(&mut self, bytes: u64, took: Duration) {
        let ms = took.as_secs_f64() * 1e3;
        // It forgets little by little, because the disk may get busier.
        self.least = (self.least * 1.1).min(ms);
        self.burst = (self.burst * 0.9).max(bytes as f64);
        if bytes >= 4 << 20 {
            self.speed = (self.speed + bytes as f64 / ms.max(1.0)) / 2.0;
        }
    }

    /// If it is writing now, it will go on for as long as the other times.
    fn expect(&self, bytes: u64) -> f64 {
        self.least + if bytes > NOTHING { self.burst.max(bytes as f64) / self.speed } else { 0.0 }
    }
}

/// Bytes per second with which what is left lasts for longer than `end` ms, however little it is. Few steps, not one for each look.
fn slowly(left: f64, end: f64, speed: f64) -> u64 {
    ((left * 1e3 / (end * 1.5)) as u64).next_power_of_two().min((speed * 1e3) as u64).max(SLOWEST)
}

fn flush_all(images: &[PathBuf]) {
    images.iter().for_each(|p| { let _ = std::fs::OpenOptions::new().write(true).open(p).and_then(|f| f.sync_data()); });
}

/// What the network takes now, which is not the best that it ever took: others use it too.
struct Speed {
    /// When the count started, and what had been sent, what was left and the times it had looked.
    from: Option<(Instant, [f64; 3])>,
    /// Bytes and ms of the last counts.
    last: VecDeque<(f64, f64)>,
}

impl Speed {
    fn new() -> Self {
        Self { from: None, last: VecDeque::new() }
    }

    /// `now`: the same three. Only what is sent without a pause says how fast it can go.
    fn see(&mut self, at: Instant, now: [f64; 3], busy: bool) {
        let [sent, left, looks] = now;
        let Some((since, before)) = self.from.filter(|(_, b)| busy && left > 0.0 && b[2] == looks) else {
            self.from = busy.then_some((at, now));
            return;
        };
        let (bytes, ms) = (sent - before[0], (at - since).as_secs_f64() * 1e3);
        if ms < 100.0 {
            return;
        }
        self.from = Some((at, now));
        // Empty memory is not sent, only told.
        if bytes * 2.0 > before[1] - left && bytes > 0.0 {
            self.last.push_back((bytes, ms));
            if self.last.len() > 5 {
                self.last.pop_front();
            }
        }
    }

    /// Bytes that may be gone before it is asked again, `gap` ms later, and, if they are empty, before what takes `took` ms is recorded.
    fn near(&self, took: f64, gap: f64) -> f64 {
        if self.last.is_empty() { NEAR } else { NEAR.min((self.now() * NEAR_MS).max(EMPTY * NEAR_MS.max(took * 2.0 + 500.0)).max(EMPTY_FREE * gap * 3.0)) }
    }

    /// Bytes per ms.
    fn now(&self) -> f64 {
        let (bytes, ms) = self.last.iter().fold((0.0, 0.0), |a, l| (a.0 + l.0, a.1 + l.1));
        if ms > 0.0 { bytes / ms } else { 1000.0 }
    }
}

/// Bytes that the mirrors still have to copy. Until QEMU has counted what there is in a disk it says
/// zero of zero, which is not that nothing is left: nothing would ever be less than that.
fn left(jobs: &[Value]) -> u64 {
    let of = |j: &Value| match j["total-progress"].as_u64() {
        None | Some(0) => u64::MAX,
        Some(total) => total.saturating_sub(j["current-progress"].as_u64().unwrap_or(0)),
    };
    jobs.iter().map(of).fold(0, u64::saturating_add)
}

/// The shortest pause that can be asked for.
fn least(reopen: f64) -> f64 {
    FIXED + 30.0 + reopen
}

/// The pause to ask for after insisting for a while: at first a short one, because it may well come,
/// and in a few seconds up to the longest.
fn aim(insisted: Duration, longest: f64, reopen: f64) -> f64 {
    let least = least(reopen).min(longest);
    least + (longest - least) * (insisted.as_secs_f64() / 5.0).min(1.0)
}

/// How long the copies of the disks would take to come to their end with the machine stopped. QEMU only says that one is ready at a moment
/// with nothing left to copy, and with some delay between both nodes a machine that writes without rest never has one: see docs/MIGRATION.md.
struct Ends {
    /// Bytes left in the last looks.
    left: VecDeque<(Instant, u64)>,
    since: Instant,
    /// What it takes the other node to say that all it has is on disk, in ms: the most lately.
    round: Option<f64>,
    /// What it takes it to answer when nothing is asked of its drive, the least: the delay between both nodes.
    least: f64,
    ready: bool,
}

impl Ends {
    /// What is left goes up and down all the time: what counts is the most of each while.
    const WHILE: Duration = Duration::from_secs(2);
    /// More than this is still the copy of what there was.
    const LITTLE: u64 = 4 << 20;
    /// QEMU copies up to 16 pieces of 64 KiB at once.
    const AT_ONCE: f64 = 1048576.0;
    /// Times that something goes to the other node and comes back: what is on its way, what follows it and putting it on disk. With what
    /// is asked afterwards, 10 to 12 were measured with 5 to 40 ms of delay.
    const ROUNDS: f64 = 5.0;
    /// What is asked of the other node afterwards, one thing after another: to end the copy, to close the disks, to take the rest of the
    /// memory, to receive the machine and to start it. The first one is two.
    const ASKED: f64 = 6.0;

    fn new(ready: bool) -> Self {
        Self { left: VecDeque::new(), since: Instant::now(), round: None, least: f64::MAX, ready }
    }

    fn see(&mut self, jobs: &[Value], at: Instant) {
        self.ready |= jobs.iter().all(|j| j["status"] == "ready");
        self.left.push_back((at, left(jobs)));
        while self.left.front().is_some_and(|(t, _)| at.saturating_duration_since(*t) > Self::WHILE) {
            self.left.pop_front();
        }
    }

    #[cfg(test)]
    fn unready(&mut self, yes: bool) {
        self.ready &= !yes;
    }

    /// What it took to answer, and to say that all it has is on disk.
    fn heard(&mut self, answer: Duration, flush: Duration) {
        let [answer, flush] = [answer, flush].map(|t| t.as_secs_f64() * 1e3);
        self.round = Some(self.round.map_or(flush, |r| flush.max(r * 0.9)));
        self.least = self.least.min(answer).min(flush);
    }

    /// The most that was left lately, once it has been little for long enough.
    fn little(&self, at: Instant) -> Option<u64> {
        let most = self.left.iter().map(|(_, l)| *l).max()?;
        (at.saturating_duration_since(self.since) >= Self::WHILE && most <= Self::LITTLE).then_some(most)
    }

    /// In ms, what the delay between both nodes adds to every move that copies its disks.
    fn delay(&self) -> f64 {
        self.round.map_or(0.0, |_| self.least * Self::ASKED)
    }

    /// In ms. Nothing for one that is ready: it is counted with what is left to write.
    fn expect(&self) -> f64 {
        if self.ready {
            return 0.0;
        }
        let most = self.left.iter().map(|(_, l)| *l).max().unwrap_or(0) as f64;
        // The drive of the other node counts once.
        self.round.map_or(1e9, |r| self.least * (Self::ROUNDS + (most / Self::AT_ONCE).floor()) + r - self.least)
    }

    /// In ms, of what it takes the other node to have it on disk, what is not the delay: that is already counted.
    fn drive(&self) -> f64 {
        self.round.map_or(0.0, |r| r - self.least)
    }

    /// In ms, all that the disks take: that, the delay, and to put on disk what is left once they have come to their end.
    fn whole(&self) -> f64 {
        self.delay() + self.expect() + self.drive()
    }
}

/// What `approach` has to respect.
struct Terms {
    /// The end of the copy of its disks.
    ends: Ends,
    /// Bytes per second.
    limit: Option<u64>,
    patience: Duration,
    /// The longest pause, in ms, if somebody chose it.
    pause: Option<f64>,
    /// What opening the disks at the target is estimated to add.
    reopen: f64,
    /// The longest pause if nobody did, with replicated disks: see `take_told_pause`.
    most: f64,
    /// Whether the machine may be slowed down.
    slow: bool,
    /// Whether the target has recorded already what it may do, and whether both have.
    armed: bool,
    ready: bool,
    /// What the drive of this node takes to record something, in ms.
    took: f64,
    /// What its replicated disks take, if it has any.
    hand: Option<stay::Handing>,
}

/// For how long a machine that waits would have to be stopped, in ms. What is left of its memory goes up and down all the
/// time, and it is moved when there is least, so what counts is the least of each while.
#[derive(Default)]
struct Need {
    /// Since when this while lasts, and the least of it.
    now: Option<(Instant, f64)>,
    /// That of the one before: until there is one, nothing is said.
    told: Option<f64>,
}

impl Need {
    const WHILE: Duration = Duration::from_secs(2);

    fn see(&mut self, ms: f64, at: Instant) {
        let (since, least) = self.now.get_or_insert((at, f64::MAX));
        *least = least.min(ms);
        if at.saturating_duration_since(*since) >= Self::WHILE {
            (self.told, self.now) = (Some(*least), None);
        }
    }
}

/// Notices that something stopped getting smaller.
struct Watch {
    least: u64,
    since: Instant,
    patience: Duration,
}

impl Watch {
    fn new(patience: Duration) -> Self {
        Self { least: u64::MAX, since: Instant::now(), patience }
    }

    fn see(&mut self, left: u64, what: &str) -> anyhow::Result<()> {
        if left < self.least {
            (self.least, self.since) = (left, Instant::now());
        }
        // The pause is only reckoned once they are copied, and going slower is only for the memory.
        ensure!(self.since.elapsed() < self.patience || what != "disks", "{RESTLESS}. Try when it writes less, without a speed limit or with the machine stopped");
        ensure!(self.since.elapsed() < self.patience, "The machine changes its {what} faster than the network copies it; try with less load, without a speed limit, with a longer pause, letting it be slowed down or with the machine stopped");
        Ok(())
    }
}

impl Entry {
    /// Nobody is moving it to another node, or it has just arrived.
    pub(super) fn require_here(&self) -> Result<()> {
        match &*self.moving.lock().unwrap() {
            Some(m) if m.fences() => Err(Error::conflict(match m.stage() {
                Copying | Promised | Kept => "This machine is being moved to another node: wait for it or cancel it",
                Refused => "This machine may be a copy that should have been deleted when a migration was refused, and it may be running on the other node: decide what to do with the migration first",
                HandedOver => "This machine was handed over to another node and it is not known whether it runs there. Starting it here too could damage its data: decide what to do with the migration first",
                _ => "This machine is now on another node; this copy is being deleted",
            })),
            _ => Ok(()),
        }
    }

    /// One that has just arrived does not run before this node has its disks: what it wrote would wait, and nobody would take them.
    pub(super) fn require_disks(&self) -> Result<()> {
        let waits = self.moving.lock().unwrap().as_ref().is_some_and(|m| m.stage() == Owned && m.record().stays && m.took.lock().unwrap().is_none());
        if waits { Err(Error::conflict("The machine has just arrived and this node does not have its disks yet: it goes on by itself when it does")) } else { Ok(()) }
    }

    /// For what takes part in the hand-over: while the copy lasts, the machine can still be switched off.
    pub(super) fn require_not_handed(&self) -> Result<()> {
        // `Kept` is ours already, and stopping it is the way out if QEMU does not let it be undone.
        let ours = self.moving.lock().unwrap().as_ref().is_some_and(|m| matches!(m.stage(), Copying | Kept) && m.record().doubtful != Some(true));
        if ours { Ok(()) } else { self.require_here() }
    }

    /// The other node still has the only other copy, and has not been told that this one is good.
    pub(super) fn require_settled(&self) -> Result<()> {
        self.require_sole()?;
        match &*self.moving.lock().unwrap() {
            Some(m) if m.stage() == Owned => Err(Error::conflict("This machine arrived from another node and has not started here yet: start it, or decide what to do with the migration")),
            _ => Ok(()),
        }
    }

    /// It arrived without its disks and the source has not said that it knows. Meanwhile a person may
    /// have started it there, with the same disks.
    pub(super) fn require_sole(&self) -> Result<()> {
        match &*self.moving.lock().unwrap() {
            Some(m) if m.record().stays && matches!(m.stage(), Owned | Started) => Err(Error::conflict("This machine arrived from another node that uses the same disks, and that node has not confirmed that it gave it up: wait for it, or decide what to do with the migration")),
            _ => Ok(()),
        }
    }

    pub(super) fn migration(&self, m: &Manager) -> Option<Value> {
        let Some(x) = self.moving.lock().unwrap().clone() else {
            return self.waiting.lock().unwrap().as_ref()?.view(m, &self.vm(), self.runtime().is_some());
        };
        (x.stage() != Started || m.unconfirmed(&x)).then(|| m.view_move(&x))
    }
}

/// Where the folder of a machine that left waits to be deleted.
fn trash(data: &Path, id: &str) -> PathBuf {
    data.join("vms").join(format!(".moved-{id}"))
}

/// What an earlier version left cannot be told from another machine, so it is not deleted.
fn tell_what_stays(dir: &Path, r: &Record) {
    if r.marked || r.doubtful == Some(false) || !dir.exists() || dir.join(MARK).exists() {
        return;
    }
    let disks: Vec<_> = r.vm.disks.iter().filter(|_| !r.stays).filter_map(|d| d.place.as_ref()).map(|p| format!("{} in {}", p.file, p.location)).collect();
    let also = if disks.is_empty() { String::new() } else { format!(", nor {}", disks.join(", ")) };
    eprintln!("Warning: {} may be from a migration that did not end. Nothing says so for certain, so it is not deleted{also}", dir.display());
}

/// Whether the machine that is here can be the copy that was being deleted: it never ran here, and
/// nobody has written its configuration since.
fn is_doubtful(dir: &Path, record: &Path, r: &Record) -> bool {
    let when = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    !r.marked && !dir.join(MARK).exists() && !dir.join("runtime.json").exists() && when(&dir.join("config.json")).is_some_and(|t| when(record).is_none_or(|r| t <= r))
}

type Moves = BTreeMap<String, Arc<Move>>;

/// Reads the records and finishes what does not need anybody else. Called before the machines are read.
/// One that cannot be read only leaves its machine waiting.
pub(super) fn load(data: &Path, storage: &storage::Storage) -> anyhow::Result<(Moves, Vec<unread::Lost>)> {
    let folder = data.join("moves");
    std::fs::create_dir_all(&folder)?;
    let (mut all, mut lost) = (BTreeMap::new(), vec![]);
    for f in std::fs::read_dir(&folder)? {
        let path = f?.path();
        if path.extension().is_none_or(|x| x != "json") {
            continue;
        }
        let damaged = || format!("damaged record of a migration: {}", path.display());
        let bytes = std::fs::read(&path).with_context(damaged)?;
        let mut r: Record = match serde_json::from_slice(&bytes) {
            Ok(r) => r,
            Err(e) => {
                // Without its number nobody knows which machine may be running on another node.
                let v: Value = serde_json::from_slice(&bytes).with_context(damaged)?;
                let vm: u32 = v["vm"]["id"].as_u64().and_then(|n| n.try_into().ok()).with_context(damaged)?;
                let dir = data.join("vms").join(vm.to_string());
                eprintln!("Warning: {e}: {}", damaged());
                lost.push(unread::Lost {
                    id: path.file_stem().unwrap_or_default().to_string_lossy().into_owned(), node: v["node"].as_str().map(String::from),
                    vm: unread::guess(vm, &dir, Some(&v["vm"])).0, unread: unread::of_json(&path, &e, true).after("restart the service of Oxhive, which reads the migrations only when it starts"),
                });
                continue;
            }
        };
        let dir = data.join("vms").join(r.vm.id.to_string());
        // The number may be of another machine by now, or of this one after coming again.
        let clear = |r: &Record| {
            if came_with(&dir, &r.id) {
                kill_stray_helper(&dir);
                kill_half_started(&dir, r.vm.id);
                if !r.stays {
                    storage.forget(data, &r.vm)?;
                }
            } else {
                tell_what_stays(&dir, r);
            }
            remove_arrival(&dir, &r.id)
        };
        let (before, seal) = (r.stage, path.with_extension("seal"));
        let alive = r.runtime.as_ref().is_some_and(|rt| is_alive(rt, false));
        match r.stage {
            Arriving => {
                if let Some(rt) = &r.runtime {
                    is_alive(rt, true);
                }
                match clear(&r) {
                    Ok(()) => { std::fs::remove_file(&path)?; continue }
                    Err(e) => eprintln!("Warning: {e:#}"),
                }
            }
            Promised if r.boot.is_some() => r.stage = pact::source_returns(did(&r, &seal)?),
            Armed | Received if seal.exists() => match pact::target_returns(did(&r, &seal)?, alive) {
                Armed => {}
                known => r.stage = known,
            },
            // Its memory was here and nowhere else in motion: the source still has everything.
            Received if r.live && !alive => r.stage = Refused,
            // Once it was taken out, whatever has its number is another one.
            Moved if !dir.exists() || trash(data, &r.id).exists() => r.stage = Gone,
            _ => {}
        }
        let doubt = r.stage == Refused && r.doubtful.is_none() && is_doubtful(&dir, &path, &r);
        if doubt {
            r.doubtful = Some(true);
        }
        let write = || -> anyhow::Result<()> {
            if r.stage == Owned && dir.exists() {
                if !dir.join("config.json").exists() {
                    write_durable(&dir.join("config.json"), &serde_json::to_vec_pretty(&r.vm)?)?;
                }
                if let Some(rt) = r.runtime.as_ref().filter(|_| alive) {
                    let (file, bytes) = (dir.join("runtime.json"), serde_json::to_vec(rt)?);
                    if std::fs::read(&file).ok().as_ref() != Some(&bytes) {
                        write_atomic(&file, &bytes)?;
                    }
                }
            }
            if r.stage != before || doubt {
                write_durable(&path, &serde_json::to_vec_pretty(&r)?)?;
            }
            Ok(())
        };
        // What is not written down does not count: the machine waits, and the next start decides the same.
        if let Err(e) = write() {
            eprintln!("Warning: the migration of machine {} waits, because what was decided cannot be written: {e:#}", r.vm.id);
            let unread = unread::unwritten(&path, &e).after("restart the service of Oxhive, which goes on with the migrations when it starts");
            lost.push(unread::Lost { id: r.id, node: Some(r.node), vm: r.vm, unread });
            continue;
        }
        if r.stage == Refused {
            // Its volumes too. If it is told twice, those that a machine has are not deleted.
            if let Err(e) = clear(&r) {
                eprintln!("Warning: {e:#}");
            }
        }
        let m = Move::new(r.clone());
        if r.doubtful == Some(true) {
            m.note("A migration that ended here refused this machine, and an earlier version may not have got to delete this copy. The other node may have the machine".into());
        }
        if matches!(r.stage, Armed | Received) {
            // The disks are closed already, so nobody will connect to these addresses.
            let none = nbd::Address::Tcp(0);
            let entry = Entry::new(r.vm.clone(), r.runtime.clone());
            *entry.failed.lock().unwrap() = super::failed::read(&dir);
            *m.arrival.lock().unwrap() = Some(Arc::new(Arrival { entry, helper: Default::default(), disks: none.clone(), memory: none, tpm: Mutex::new(None) }));
        }
        all.insert(r.id, m);
    }
    Ok((all, lost))
}

/// Ties each unsettled move to its machine, so that nobody touches it until it is settled.
pub(super) fn attach(moves: &BTreeMap<String, Arc<Move>>, vms: &BTreeMap<u32, Arc<Entry>>) {
    for m in moves.values().filter(|m| m.fences() && m.stage() != Gone || m.stage() == Owned || m.stage() == Started && m.record().stays) {
        if let Some(e) = vms.get(&m.record().vm.id) {
            *e.moving.lock().unwrap() = Some(m.clone());
        }
    }
}

impl Manager {
    // ---- Records ----

    fn move_file(&self, id: &str) -> PathBuf {
        self.data.join("moves").join(format!("{id}.json"))
    }

    fn seal_file(&self, id: &str) -> PathBuf {
        self.move_file(id).with_extension("seal")
    }

    fn find_move(&self, id: &str) -> Option<Arc<Move>> {
        self.moves.lock().unwrap().get(id).cloned()
    }

    #[cfg(test)]
    pub(super) fn move_of(&self, vm: u32) -> Option<String> {
        self.all_moves().iter().map(|m| m.record()).find(|r| r.vm.id == vm).map(|r| r.id)
    }

    fn all_moves(&self) -> Vec<Arc<Move>> {
        self.moves.lock().unwrap().values().cloned().collect()
    }

    /// The machines from other nodes that are not in their place here yet.
    pub(super) fn arriving(&self) -> Vec<Vm> {
        self.all_moves().iter().map(|m| m.record()).filter(|r| matches!(r.stage, Arriving | Armed | Received | Owned)).map(|r| r.vm).collect()
    }

    /// Machines on their way: their number, the other node and whether they come here.
    pub(super) fn bound(&self) -> Vec<(u32, String, bool)> {
        let way = |r: Record| match r.stage {
            Copying | Promised | HandedOver | Moved | Gone => Some((r.vm.id, r.node, false)),
            Arriving | Armed | Received | Owned | Started => Some((r.vm.id, r.node, true)),
            Kept | Refused => None,
        };
        self.all_moves().iter().filter_map(|m| way(m.record())).collect()
    }

    /// Changes the record, first on disk.
    fn mark(&self, m: &Move, f: impl FnOnce(&mut Record)) -> anyhow::Result<()> {
        let mut now = m.record.lock().unwrap();
        ensure!(!m.forgotten.load(Ordering::SeqCst), "that migration is over");
        let mut new = now.clone();
        f(&mut new);
        write_durable(&self.move_file(&new.id), &serde_json::to_vec_pretty(&new)?).context("could not record the migration")?;
        *now = new;
        self.check_ports();
        Ok(())
    }

    fn drop_move(&self, m: &Arc<Move>) -> anyhow::Result<()> {
        let r = m.record.lock().unwrap();
        let (id, dir) = (r.id.clone(), self.vm_dir(r.vm.id));
        let gone = std::fs::remove_file(self.move_file(&id));
        if !missing(&gone) {
            gone?;
        }
        m.forgotten.store(true, Ordering::SeqCst);
        drop(r);
        if came_with(&dir, &id) {
            // It is a machine like any other now.
            let _ = std::fs::remove_file(dir.join(MARK));
        }
        let _ = std::fs::remove_file(self.seal_file(&id));
        self.moves.lock().unwrap().remove(&id);
        self.unfence(m);
        Ok(())
    }

    /// Arrived without its disks and off, and the source has not said that it knows: see `Entry::require_sole`.
    fn unconfirmed(&self, m: &Arc<Move>) -> bool {
        m.stage() == Started && self.entry(m.record().vm.id).is_ok_and(|e| e.runtime().is_none() && e.moving.lock().unwrap().as_ref().is_some_and(|x| Arc::ptr_eq(x, m)))
    }

    fn unfence(&self, m: &Arc<Move>) {
        if let Ok(e) = self.entry(m.record().vm.id) {
            let mut moving = e.moving.lock().unwrap();
            if moving.as_ref().is_some_and(|x| Arc::ptr_eq(x, m)) {
                *moving = None;
            }
        }
    }

    fn view_move(&self, m: &Arc<Move>) -> Value {
        let (r, p) = (m.record(), m.progress.lock().unwrap().clone());
        // Whoever decides has the same choices.
        let stage = match r.stage {
            Promised => HandedOver,
            Armed => Received,
            s => s,
        };
        // What it says is only pending if nothing is taking care of it.
        let decide = match r.stage {
            Promised | HandedOver | Armed => !m.active.load(Ordering::SeqCst),
            Received => true,
            Owned => p.note.is_some(),
            Started => self.unconfirmed(m),
            Refused => r.doubtful == Some(true),
            Kept => m.waits.load(Ordering::SeqCst),
            _ => false,
        };
        // How long it is stopped can only be chosen while it runs and is here.
        let waits = r.stage == Copying && r.resume;
        let (longest, would) = (*m.longest.lock().unwrap(), m.need.lock().unwrap().told);
        json!({
            "pause_ms": waits.then(|| longest.round() as u64), "would_ms": would.filter(|ms| waits && *ms > longest).map(|ms| ms.ceil() as u64),
            "id": r.id, "vm": r.vm.id, "name": r.vm.settings.name, "node": self.nodes.name(&r.node), "stage": stage, "live": r.live, "stays": r.stays,
            "phase": p.phase, "done": p.done, "total": p.total, "note": p.note, "decide": decide,
        })
    }

    /// This node, the ones it is paired with and the moves that are not settled.
    pub fn nodes_view(&self) -> Value {
        let mut v = self.nodes.view();
        let settled = |m: &Arc<Move>| matches!(m.stage(), Started | Refused) && !self.unconfirmed(m) && !m.fences();
        v["moves"] = self.all_moves().iter().filter(|m| !settled(m)).map(|m| self.view_move(m)).collect();
        v
    }

    pub fn unpair(&self, fingerprint: &str) -> Result<()> {
        let with: Vec<_> = self.all_moves().into_iter().filter(|m| m.record().node == fingerprint).collect();
        if let Some(m) = with.iter().find(|m| m.fences() && m.stage() != Gone || matches!(m.stage(), Arriving | Armed | Received | Owned) || self.unconfirmed(m)) {
            return Err(Error::conflict(format!("The migration of machine {} with that node is not settled", m.record().vm.id)));
        }
        if let Some(l) = self.lost.iter().find(|l| l.node.as_deref().is_none_or(|n| n == fingerprint)) {
            return Err(Error::conflict(format!("The record of the migration of machine {} with that node cannot be read, so it is not known whether it is settled", l.vm.id)));
        }
        self.nodes.unpair(fingerprint)?;
        // On this side they are settled: only the other one was left to be told.
        Ok(with.iter().try_for_each(|m| self.drop_move(m))?)
    }

    // ---- Prior check ----

    pub(super) async fn versions(&self, arch: Arch) -> anyhow::Result<((u64, u64), Vec<String>)> {
        let run = async |args: &[&str]| {
            let mut cmd = Program::qemu(&self.tools.of(arch), Default::default());
            cmd.args(args).kill_on_drop(true);
            let out = tokio::time::timeout(Duration::from_secs(20), cmd.output()).await.map_err(|_| anyhow::anyhow!("QEMU does not answer"))??;
            anyhow::Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        };
        let version = run(&["--version"]).await?;
        let number = version.split_whitespace().skip_while(|w| *w != "version").nth(1).unwrap_or_default();
        let mut parts = number.split('.').map(|n| n.parse::<u64>().ok());
        let (Some(Some(major)), Some(Some(minor))) = (parts.next(), parts.next()) else { bail!("cannot read the version of QEMU") };
        let machines = run(&["-machine", "help"]).await?.lines().filter_map(|l| l.split_whitespace().next()).map(Into::into).collect();
        Ok(((major, minor), machines))
    }

    /// Describes the machine, with everything on this side that prevents moving it. Changes nothing.
    async fn offer(&self, peer: &Peer, e: &Entry, stay: bool) -> Result<(Offer, Vec<String>)> {
        let (mut vm, dir) = (e.vm(), self.vm_dir(e.vm().id));
        let mut no = vec![];
        if self.has_disk_move(vm.id) {
            no.push("A disk of it is being moved to another storage location".into());
        }
        no.extend(e.why_not_leave());
        no.extend(vm.require_open("the other node would not have their keys: moving them is not possible yet").err().map(|e| e.message));
        no.extend(self.require_none_given(vm.id).err().map(|e| e.message));
        if let Err(e) = e.require_arrived() {
            no.push(e.message);
        }
        if e.is_suspended() {
            no.push("It is suspended, and its memory only goes on in this node: start it, or forget its memory first".into());
        }
        if self.has_moments(vm.id) {
            no.push("It has snapshots with memory, which only this node can use: delete them first".into());
        }
        no.extend(self.site_objection(vm.id));
        no.extend(vm.require_no_devices("They stay in this node").err().map(|e| e.message));
        if e.restored.read().unwrap().is_some() {
            no.push("It was restored from a backup and what it had before is still kept here: say first whether you keep the restored one or go back".into());
        }
        if let Err(linked) = self.require_unlinked(vm.id) {
            no.push(format!("{}, so they would stop working", linked.message));
        }
        no.extend(self.require_no_copies(&vm).err().map(|e| e.message));
        if e.is_apart() {
            no.push("It is a copy that is not connected to its networks yet: connect it first".into());
        }
        // Also if it is turned off now: its state is kept for when it is turned on again.
        if vm.settings.tpm || tpm::state_path(&dir).exists() {
            let mut link = self.nodes.connect(peer).await?;
            if link.try_ask(&Ask::Tpm, Duration::from_secs(20)).await.is_err() {
                no.push("It has a TPM, and the Oxhive of the other node is older and would lose its keys: update it".into());
            }
            if e.runtime().is_some() && vm.settings.tpm && !tpm::alive(&dir) {
                no.push("The process of its TPM has stopped, and its keys cannot be taken from it: restart the machine first".into());
            }
        }
        // The other node would not know that they have to be looked at.
        if e.must_look() {
            no.push("One of its drives returned an error, and its disks are looked at when it starts again: stop it by force if it is still paused, and start it here first".into());
        }
        for f in std::fs::read_dir(&dir)? {
            let name = f?.file_name().to_string_lossy().into_owned();
            if name == super::changes::FILE {
                // It speaks of what this QEMU has in memory: without it, the next backup reads everything. Except this, which nobody there would know.
                if self.distrusted(vm.id) {
                    no.push("Something once changed in its disks without being noted, so all its backups read everything, and the other node would not know it".into());
                }
                continue;
            }
            if !is_known(&name) && !["before", "moments", "tpm-snapshots"].contains(&name.as_str()) && !(name == "memory" && e.is_suspended()) {
                no.push(format!("The folder of the machine contains {name}, which a migration does not know how to move"));
            }
        }
        let mut images = vec![];
        if e.runtime().is_some() {
            let all = e.qmp("query-block", None).await?;
            for i in 0..vm.disks.len() {
                let b = all.as_array().and_then(|l| l.iter().find(|b| b["device"] == qemu::disk_name(&vm, i)));
                images.push(b.map(|b| b["inserted"]["image"].clone()).unwrap_or_default());
            }
        } else {
            for d in self.drives(&vm).await? {
                // Nobody could cancel this yet, and it has the turn of the machine.
                let look = qemu::img(&self.tools, ["info".as_ref(), "-f".as_ref(), "qcow2".as_ref(), "--output=json".as_ref(), d.path.as_os_str()]);
                let out = tokio::time::timeout(LOOK, look).await.map_err(|_| anyhow::anyhow!("{} does not answer", d.path.display()))??;
                images.push(serde_json::from_str(&out)?);
            }
        }
        // The locations of this node mean nothing there.
        let stays = if stay { self.common_places(&vm).await.map_err(|why| no.push(why)).ok() } else { None };
        if stays.is_none() {
            without_places(&mut vm);
        }
        #[cfg(test)]
        let says_all = !tests::is_old(&self.data);
        #[cfg(not(test))]
        let says_all = true;
        let doubtful = if stays.is_some() { e.failed_disks()[2].clone() } else { Default::default() };
        let mut offer = Offer { disks: vec![], used: 0, iso: None, uefi: None, live: None, location: None, stays, proof: None, anyway: false, says_all, rules: None, doubtful, vm };
        let mut names = std::collections::BTreeSet::new();
        for (i, image) in images.iter().enumerate() {
            let size = image["virtual-size"].as_u64().ok_or_else(|| Error::conflict(format!("QEMU does not report disk {i}")))?;
            // One based on another image is copied whole.
            let whole = image.get("backing-filename").is_some();
            // QEMU does not know what a volume takes up.
            let volume = self.disk_file(&e.vm(), i).ok().filter(|p| storage::is_fixed(p));
            let used = if let Some(p) = volume { self.stored(&p).await.ok() } else { image["actual-size"].as_u64() };
            offer.used += used.filter(|_| !whole).unwrap_or(size);
            offer.disks.push(size);
            names.extend(snapshots_in(image).into_iter().map(|s| s.name));
        }
        if !names.is_empty() && offer.stays.is_none() {
            let names = names.into_iter().collect::<Vec<_>>().join(", ");
            no.push(format!("It has snapshots, which would be lost: {names}. Delete them first"));
        } else if !names.is_empty() && dir.join("tpm-snapshots").exists() {
            no.push("Its snapshots keep the state that its TPM had, which does not move with them: delete them first".into());
        }
        if let Some(iso) = &offer.vm.settings.iso {
            offer.iso = std::fs::metadata(self.iso_dir().join(iso)).ok().map(|m| m.len());
        }
        if offer.vm.settings.firmware == Firmware::Uefi {
            let vars = std::fs::metadata(qemu::vars_path(&dir)).ok().map(|m| m.len());
            let code = self.firmware(&offer.vm.settings).ok().and_then(|(code, _)| std::fs::metadata(code).ok()).map_or(0, |m| m.len());
            offer.uefi = Some((code, vars));
        }
        if e.runtime().is_some() {
            if broken(e).await.unwrap_or(false) {
                no.push("It failed by itself and it cannot go on, here or on another node: stop it by force first".into());
            }
            let live = self.describe(e, &mut no).await?;
            offer.live = Some(live);
        }
        Ok((offer, no))
    }

    pub(super) async fn describe(&self, e: &Entry, no: &mut Vec<String>) -> Result<Live> {
        let status = e.qmp("query-status", None).await?["status"].as_str().unwrap_or_default().to_string();
        if status != "running" && status != "paused" {
            no.push(format!("The machine must be running, paused or stopped, and QEMU says it is {status}"));
        }
        let m = e.qmp("query-migrate", None).await?;
        for r in m["blocked-reasons"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            no.push(format!("QEMU cannot move this machine while it runs, only stopped: {}", r.trim()));
        }
        let v = e.qmp("query-version", None).await?["qemu"].take();
        let machine = e.qmp("qom-get", Some(json!({ "path": "/machine", "property": "type" }))).await?;
        let cpus = e.qmp("query-cpus-fast", None).await?;
        let cpu = e.qmp("qom-get", Some(json!({ "path": cpus[0]["qom-path"], "property": "type" }))).await?;
        let mut helps = vec![];
        let pc = e.vm().settings.arch() == Arch::X86_64;
        for help in qemu::WINDOWS_HELPS.into_iter().filter(|_| pc) {
            let (name, value) = help.split_once('=').map_or((help, json!(true)), |(n, v)| (n, json!(v.parse::<u64>().unwrap_or(0))));
            if e.qmp("qom-get", Some(json!({ "path": cpus[0]["qom-path"], "property": name }))).await.is_ok_and(|v| v == value) {
                helps.push(help.to_string());
            }
        }
        let mut nests = pc.then_some(false);
        for one in qemu::NESTING.into_iter().filter(|_| pc) {
            match e.qmp("qom-get", Some(json!({ "path": cpus[0]["qom-path"], "property": one }))).await {
                Ok(v) if v == false => {}
                Ok(_) => nests = Some(true),
                Err(_) => nests = nests.filter(|n| *n),
            }
        }
        let accel = match e.qmp("query-accelerators", None).await {
            Ok(a) => a["enabled"].as_str().unwrap_or_default().to_string(),
            // Before QEMU 10.
            Err(_) => if e.qmp("query-kvm", None).await?["enabled"] == true { "kvm" } else { "tcg" }.into(),
        };
        let name = |v: &Value, suffix: &str| v.as_str().unwrap_or_default().trim_end_matches(suffix).to_string();
        let mut cpu = name(&cpu, if e.vm().settings.arch().is_arm() { "-arm-cpu" } else { "-x86_64-cpu" });
        let level = e.runtime().and_then(|r| r.level).filter(|l| l.model == cpu);
        if let Some(l) = &level {
            cpu = levelled(&l.model);
        }
        Ok(Live {
            version: (v["major"].as_u64().unwrap_or(0), v["minor"].as_u64().unwrap_or(0)),
            machine: name(&machine, "-machine"),
            accel,
            cpu,
            level,
            helps,
            nests,
            long_queues: e.long_queues().await,
            processor: processor(),
            running: status == "running",
        })
    }

    /// Everything on this side that prevents receiving the machine. Changes nothing.
    async fn objections(&self, o: &Offer) -> Vec<String> {
        let (vm, s) = (&o.vm, &o.vm.settings);
        let mut no = vec![];
        if let Err(e) = s.validate() {
            no.push(e.message);
        }
        if let Err(e) = self.check_security(s) {
            no.push(e.message);
        }
        if o.stays.is_none() && vm.disks.iter().any(|d| d.place.is_some()) || vm.disks.len() > MAX_DISKS || vm.disks.len() != o.disks.len() || vm.disks.iter().any(|d| d.validate().is_err() || s.arch().check_bus(d.bus).is_err()) {
            no.push("Its disks are not valid here".into());
        }
        if let Err(e) = self.pick_id(Some(vm.id)) {
            no.push(e.message);
        }
        match (&s.iso, o.iso) {
            (Some(iso), Some(size)) => match std::fs::metadata(self.iso_dir().join(iso)) {
                Ok(m) if m.len() == size => {}
                Ok(_) => no.push(format!("ISO {iso} is a different file here")),
                Err(_) => no.push(format!("ISO {iso} is missing: upload it, or remove it from the machine")),
            },
            (Some(iso), None) => no.push(format!("ISO {iso} is missing at the source")),
            _ => {}
        }
        let space = o.used.saturating_add(1 << 30);
        let free = match &o.location {
            None => free_space(&self.data),
            Some(l) => match self.storage.site(Some(l)) {
                Ok(site) => self.free_in(&site).await.map_err(plain),
                Err(e) => Err(plain(e)),
            },
        };
        match free {
            _ if o.stays.is_some() => no.extend(self.places_here(o).await.err().map(|e| e.message)),
            Ok(free) if free < space => no.push(format!("Not enough space: it needs {} and there are {} free", gib(space), gib(free))),
            Ok(_) => {}
            Err(e) if o.location.is_some() => no.push(format!("{e:#}")),
            Err(_) => no.push("Cannot find out how much space is free".into()),
        }
        let (total, available) = {
            let mut sys = self.sys.lock().unwrap();
            sys.refresh_memory();
            crate::process::memory(&sys)
        };
        let memory = s.memory_mib << 20;
        if o.live.is_some() && memory + (128 << 20) > available {
            no.push(format!("Not enough memory: the machine has {} and there are {} available", gib(memory), gib(available)));
        } else if memory > total {
            no.push(format!("The machine has {} of memory, more than this node", gib(memory)));
        }
        if o.live.is_some() && !o.anyway {
            no.extend(self.no_place_for(vm));
        }
        for c in &s.networks {
            if let Network::Bridge { bridge, .. } = &c.network
                && !Path::new("/sys/class/net").join(bridge).join("bridge").exists()
            {
                no.push(format!("Bridge {bridge} does not exist"));
            }
        }
        if let Err(e) = self.check_networks(vm).await {
            no.push(e.message);
        }
        for f in s.forwards() {
            if std::net::TcpListener::bind(("127.0.0.1", f.host)).is_err() {
                no.push(format!("Host port {} is in use", f.host));
            }
        }
        if let Some((other, mac)) = self.address_clash(vm) {
            no.push(format!("Machine {other} is running with the same network address, {mac}"));
        }
        if let Some((code, vars)) = o.uefi {
            let size = |p: &Path| std::fs::metadata(p).map_or(0, |m| m.len());
            match self.firmware(s) {
                Err(e) if !s.secure_boot => no.push(e.message),
                Ok((c, v)) if vars.is_some_and(|vars| code != size(c) || vars != qemu::template_len(v) && vars != qemu::template_len(v) + code) => no.push("The UEFI firmware is of a different kind".into()),
                _ => {}
            }
        }
        if let Some(live) = &o.live {
            match self.versions(s.arch()).await {
                Ok((version, machines)) => no.extend(self.incompatible(live, &self.accel_of(s), version, &machines, false).await),
                Err(e) => no.push(format!("Cannot check QEMU: {e:#}")),
            }
        }
        no
    }

    pub(super) async fn incompatible(&self, live: &Live, accel: &[String], version: (u64, u64), machines: &[String], kept: bool) -> Vec<String> {
        let mut no = vec![];
        let text = |v: (u64, u64)| format!("{}.{}", v.0, v.1);
        // `max` is whatever that QEMU offers on that processor: nothing else guarantees the same.
        let exact = ["max", "host"].contains(&live.cpu.as_str());
        if version < live.version || exact && version != live.version {
            let need = if exact { "the same version" } else { "the same version or a later one" };
            // One that has all that its node has is the usual reason, and it has a cure.
            let cure = if exact && live.accel == "kvm" { ". Switched off and on with the processor that all the nodes share, it goes to later ones too" } else { "" };
            no.push(if kept { format!("This node has QEMU {} now and its memory was written by {}: it needs {need}", text(version), text(live.version)) } else {
                format!("It has QEMU {} and the machine runs on {}: a running machine needs {need}{cure}", text(version), text(live.version))
            });
        }
        if !machines.contains(&live.machine) {
            no.push(format!("Its QEMU does not support machine type {}", live.machine));
        }
        if let Some(by) = live.long_queues.as_ref().filter(|_| no.is_empty() && version >= queues::LOOKS) {
            let arch = if is_pc(&live.machine) { Arch::X86_64 } else { Arch::Aarch64 };
            match self.takes_long_queues(arch, &live.machine, by).await {
                Ok(true) => {}
                Ok(false) => no.push(if kept { format!("Its memory was written by QEMU {by}, and the one of this node cannot read what it says of the VirtIO devices, which is a known fault between those versions of QEMU") } else {
                    format!("The machine runs on QEMU {by}, and the one there cannot go on with its VirtIO devices, which is a known fault between those versions of QEMU. Switched off and on there it runs, and from then on it moves")
                }),
                Err(e) => no.push(format!("It is not known whether its QEMU can go on with the VirtIO devices of the machine: {e:#}")),
            }
        }
        if live.helps.iter().any(|h| !qemu::WINDOWS_HELPS.contains(&h.as_str())) {
            no.push("Its Oxhive does not know all that this machine for Windows was started with: update it, or move the machine stopped".into());
        }
        if !accel.contains(&live.accel) || live.accel == "kvm" && std::fs::OpenOptions::new().read(true).write(true).open("/dev/kvm").is_err() {
            no.push(if kept { format!("Its memory needs {}, which this node does not offer now", live.accel) } else { format!("A running machine that uses {} needs it on both nodes", live.accel) });
        }
        if live.is_vague() {
            no.push("It is not known all that its processor has: an earlier version of Oxhive moved it or runs it. Switch it off to move it".into());
        }
        if let Some(l) = live.level.as_ref().filter(|_| live.accel == "kvm") {
            match self.asked_processor().await {
                Ok(a) => no.extend(cpu::misfit(&l.model, &l.with, &a.offered)),
                Err(e) => no.push(format!("It is not known what its processor can give to a machine: {e:#}")),
            }
            // What a machine that runs others inside keeps of them depends on the processor itself.
            if live.nests != Some(false) && processor().model != live.processor.model {
                no.push("The machine can run virtual machines inside, and while it runs it only goes to a node with the same processor. Switch it off to move it".into());
            }
        } else if live.accel != "tcg" {
            let here = processor();
            if here != live.processor {
                let intel = |p: &Processor| p.model.to_ascii_lowercase().contains("intel");
                let cure = match (kept || live.processor.model.is_empty(), intel(&here) == intel(&live.processor)) {
                    (true, _) => "",
                    (_, true) if live.accel == "kvm" && is_pc(&live.machine) => ". Switched off and on with the processor that all the nodes share, it can go there while it runs",
                    (_, true) => "",
                    _ => ". No running machine goes between Intel and AMD: move it switched off",
                };
                no.push(if here.model == live.processor.model { format!("The processors, {}, do not offer the same features", here.model) } else {
                    format!("The processors are different: {} here and {} {}", here.model, live.processor.model, if kept { "when its memory was written" } else { "at the source" })
                } + cure);
            }
        }
        no
    }

    /// Asks both sides whether the machine can be moved, and lists every reason why it cannot.
    pub async fn check_migration(&self, id: u32, node: &str, location: Option<String>, disks: Option<Disks>) -> Result<Value> {
        let mut v = crate::tasks::apart(|| self.check_trip(id, node, location, disks, false)).await?;
        let (vm, peer, mut no) = (self.entry(id)?.vm(), self.nodes.peer(node)?, None);
        match self.luggage(&vm) {
            Ok(l) => match self.lacks(&peer, &l).await {
                Ok(there) => v["rules"] = json!(l.tell(&peer.name, there.as_deref())),
                Err(why) => no = Some(why),
            },
            Err(e) => no = Some(unread(&e)),
        }
        v["tags"] = json!(self.tags_from_here(&vm, &peer).await);
        v["groups"] = json!(self.groups_from_here(&vm, &peer).await);
        if let (Some(all), Some(why)) = (v["reasons"].as_array_mut(), no) {
            all.push(json!(why));
        }
        Ok(v)
    }

    /// What whoever moves it has to know of its accepted tags.
    async fn tags_from_here(&self, vm: &Vm, peer: &Peer) -> Option<String> {
        self.tags_there(vm, &peer.name, None)?;
        let mut link = self.nodes.connect(peer).await.ok()?;
        let kin = link.try_ask(&Ask::Tags, ANSWER).await.ok().and_then(std::result::Result::ok).and_then(|v| v.as_bool());
        self.tags_there(vm, &peer.name, kin)
    }

    /// What whoever moves it has to know of its groups in the networks of the node.
    async fn groups_from_here(&self, vm: &Vm, peer: &Peer) -> Vec<String> {
        let Some(names) = self.groups_of(vm).filter(|n| !n.is_empty()) else { return vec![] };
        // If it cannot be reached, whatever else it is asked says so.
        let Ok(mut link) = self.nodes.connect(peer).await else { return vec![] };
        let there = link.try_ask(&Ask::Groups { names }, ANSWER).await.ok().and_then(std::result::Result::ok).and_then(|v| serde_json::from_value(v).ok());
        self.groups_there(vm, &peer.name, there)
    }

    /// The names, of those who have a machine here, of the ones who would not have it there, or why it is not known.
    pub(super) async fn who_loses_there(&self, vm: &Vm, peer: &Peer, those: Vec<crate::auth::Holder>) -> std::result::Result<Vec<String>, String> {
        let q = Ask::People { id: vm.id, identity: vm.identity.clone().unwrap_or_default(), has: vm.settings.tags.clone(), tags: self.tags_to_send(vm), those };
        let mut link = self.nodes.connect(peer).await.map_err(|e| format!("{e:#}"))?;
        // One that does not know the question closes the connection.
        let answer = link.try_ask(&q, PEOPLE).await.map_err(|_| "it does not answer to that, or its Oxhive is older".to_string())??;
        serde_json::from_value(answer).map_err(|_| "its answer is not understood".into())
    }

    /// Whether it took them. An older one closes the connection.
    pub(super) async fn names_go(&self, peer: &Peer, names: &BTreeMap<String, Vec<String>>) -> bool {
        let go = async { self.nodes.connect(peer).await?.try_ask(&Ask::Names { names: names.clone() }, PEOPLE).await };
        matches!(go.await, Ok(Ok(_)))
    }

    /// What the machines of an emptied node lose where each would go, by their names, and which would be stopped for long.
    pub async fn rules_there(&self, id: u32, to: &str) -> Vec<String> {
        let stops = self.long_stop(id, to).await;
        let look = async {
            let (vm, peer) = (self.entry(id).ok()?.vm(), self.paired(to).ok()?);
            let l = self.luggage(&vm).ok()?;
            let there = self.lacks(&peer, &l).await.ok()?;
            let mut all = l.warn(&peer.name, there.as_deref());
            // Only what it leaves.
            all.extend(self.groups_from_here(&vm, &peer).await.into_iter().filter(|s| s.starts_with(super::net_groups::LEAVES)));
            Some(all.into_iter().map(|s| format!("{} ({id}): {s}", vm.settings.name)).collect::<Vec<_>>())
        };
        look.await.unwrap_or_default().into_iter().chain(stops).collect()
    }

    /// What the other node does less for the machine, `None` if it does not know what it is asked, or
    /// why it cannot take its rules.
    async fn lacks(&self, peer: &Peer, l: &Luggage) -> std::result::Result<Option<Vec<String>>, String> {
        // If it cannot be reached, whatever else it is asked says so.
        let Ok(mut link) = self.nodes.connect(peer).await else { return Ok(None) };
        match link.try_ask(&Ask::Rules { rules: json!(l) }, ANSWER).await {
            Ok(Ok(answer)) => Ok(serde_json::from_value(answer).unwrap_or_default()),
            Ok(Err(why)) => Err(format!("On {}: {why}", peer.name)),
            Err(_) => Ok(None),
        }
    }

    /// The same without its rules, which prevent nothing. `anyway`: see `Trip`.
    pub(super) async fn check_trip(&self, id: u32, node: &str, location: Option<String>, disks: Option<Disks>, anyway: bool) -> Result<Value> {
        let e = self.entry(id)?;
        let peer = self.nodes.peer(node)?;
        // The page asks again with each thing that is chosen, and the one before may still wait for a node.
        let _asked = tokio::time::timeout(ANSWER, e.asked.lock()).await;
        let Ok(_op) = e.op.try_lock() else {
            return Ok(json!({ "live": e.runtime().is_some(), "busy": true, "reasons": ["Another operation on this machine is under way"], "unsure": true }));
        };
        let Terrain { offer, mut reasons, why, note, reopen, hand, restless, loses, risk, mut unsure, .. } = crate::tasks::apart(|| self.survey(&e, &peer, location, disks, anyway)).await?;
        if let Err(busy) = e.require_idle() {
            reasons.insert(0, busy.message);
            unsure += 1;
        }
        // Nobody said no: something could not be asked, or ends by itself.
        let unsure = unsure > 0 && unsure == reasons.len();
        let live = offer.live.as_ref().is_some_and(|l| l.running);
        let stay = offer.stays.as_ref().map(|s| s.keys().collect::<Vec<_>>());
        let used = if stay.is_some() { 0 } else { offer.used };
        Ok(json!({ "live": live, "used": used, "stay": stay, "why_copied": why, "note": note, "loses": loses, "risk": risk, "pause_ms": SHORT, "reopen_ms": reopen.round() as u64, "hand_ms": hand.ceil() as u64, "restless_ms": restless.map(|ms| ms.ceil() as u64), "changes": self.actions_lost(&e.vm(), &peer).await, "reasons": reasons, "unsure": unsure }))
    }

    /// Asks both sides, first without copying the disks if nobody chose. It only copies them by itself if
    /// what prevents leaving them where they are does not prevent moving it.
    async fn survey(&self, e: &Entry, peer: &Peer, location: Option<String>, disks: Option<Disks>, anyway: bool) -> Result<Terrain> {
        if disks == Some(Disks::Stay) && location.is_some() {
            return Err(Error::bad("The disks either stay where they are or go to a location of the other node"));
        }
        let both = async |stay: bool| {
            let (mut offer, mut reasons) = self.offer(peer, e, stay).await?;
            (offer.location, offer.anyway) = (location.clone(), anyway);
            let sure = reasons.len();
            let proof = match self.prove(&mut offer).await {
                Ok(p) => p,
                Err(e) => { reasons.push(e.message); None }
            };
            let mut unsure = reasons.len() - sure;
            let (mut note, mut loses, mut risk) = (None, None, None);
            if !stay && offer.live.is_some() && !offer.vm.disks.is_empty() {
                match self.flaw(e).await? {
                    Some(f) if f.unsure => risk = Some(f.text),
                    Some(f) => reasons.push(f.text),
                    None => {}
                }
            }
            if offer.stays.is_some() {
                match self.apart_on_nfs(peer, &offer.vm).await {
                    Ok(n) => note = n,
                    Err(e) => reasons.push(e.message),
                }
            }
            // Only what was asked for without its disks is told as such.
            if !stay || offer.stays.is_some() {
                match self.objections_of(peer, offer.clone()).await {
                    Ok((theirs, without)) => {
                        // It only sends words, in every version: this is what it says of a location of its own that is slow.
                        unsure += theirs.iter().filter(|r| r.contains("does not answer") || r.ends_with(stay::NOT_NOW)).count();
                        reasons.extend(theirs.into_iter().map(|r| format!("On {}: {r}", peer.name)));
                        loses = without;
                    }
                    Err(e) => {
                        reasons.push(format!("{e:#}"));
                        unsure += 1;
                    }
                }
            }
            let live = offer.live.as_ref().is_some_and(|l| l.running);
            let reopen = if live && offer.stays.is_some() && reasons.is_empty() { self.reopening_at(peer, &offer).await.max(self.worst_reopening(&peer.fingerprint, &e.vm()).await) } else { 0.0 };
            let hand = if live && offer.stays.is_some() && reasons.is_empty() { self.handing_at(peer, &offer).await } else { 0.0 };
            let restless = if live && offer.stays.is_none() && !offer.vm.disks.is_empty() && reasons.is_empty() { self.restless_at(peer, &offer).await } else { None };
            if live && !exact(&self.data, e).await.map_err(|e| Error::conflict(format!("{e:#}")))? {
                note = Some(note.map_or(INEXACT.into(), |n| format!("{n}. {INEXACT}")));
            }
            if let Some(l) = offer.live.as_ref().filter(|l| l.accel == "kvm" && reasons.is_empty()) {
                note = note.into_iter().chain(self.about_going(&peer.fingerprint, l.version, l.level.as_ref())).reduce(|a, b| format!("{a}. {b}"));
            }
            Ok::<_, Error>(Terrain { offer, reasons, unsure, why: None, note, reopen, hand, restless, loses, risk, _proof: proof })
        };
        if disks == Some(Disks::Copy) || location.is_some() {
            return both(false).await;
        }
        let here = both(true).await?;
        if disks.is_some() || here.reasons.is_empty() {
            return Ok(here);
        }
        // Nobody said no: what could not be asked, or not be had just now, is no reason to take its disks away from where they are.
        if here.unsure == here.reasons.len() {
            return Ok(here);
        }
        let mut copied = both(false).await?;
        let own: Vec<_> = here.reasons.iter().filter(|r| !copied.reasons.contains(r)).cloned().collect();
        // Without copying them it only has the problems that it has anyway.
        if own.is_empty() {
            return Ok(here);
        }
        // The other node may still have been forgetting a move that ended just before: a copy takes hours, and asking again nothing.
        let again = both(true).await?;
        if again.reasons.is_empty() || again.unsure == again.reasons.len() {
            println!("Machine {} can leave its disks where they are, although a moment ago it could not: {}", again.offer.vm.id, own.join(". "));
            return Ok(again);
        }
        copied.why = Some(own.join(". "));
        Ok(copied)
    }

    /// Also what the machine would run without there.
    async fn objections_of(&self, peer: &Peer, offer: Offer) -> anyhow::Result<(Vec<String>, Option<String>)> {
        let cut = self.cut_off_at(&peer.fingerprint, &offer.vm);
        if !cut.is_empty() {
            return Ok((cut, None));
        }
        let mut later = needs_later(&offer.vm);
        // It may run with one and wait for the next start to be without it.
        let level = offer.live.as_ref().is_some_and(|l| l.level.is_some());
        let mut knows_levels = true;
        if needs_ports(&offer.vm) || level || !later.is_empty() {
            let mut link = self.nodes.connect(peer).await?;
            let known: Vec<String> = match link.try_ask(&Ask::Knows, Duration::from_secs(20)).await {
                Ok(Ok(k)) => serde_json::from_value(k).unwrap_or_default(),
                _ => vec![],
            };
            if needs_ports(&offer.vm) && !known.iter().any(|x| x == PORTS) {
                // A connection that failed for another reason says so by itself.
                self.nodes.connect(peer).await?;
                return Ok((vec!["It has an older version of Oxhive, which would build the machine in another way: update it first".into()], None));
            }
            knows_levels = known.iter().any(|x| x == LEVELS);
            later.retain(|(what, _)| known.iter().all(|x| x != what));
        }
        let older = |what: &str| format!("Its Oxhive is older and does not know {what}: update it, or take that from the settings of the machine");
        // Its memory arrives for a machine with that device, which that node would not make.
        let runs = offer.live.is_some() && offer.vm.shape.is_some_and(|s| s.gives) && later.iter().any(|(what, _)| *what == GIVES);
        let alien = level && !knows_levels;
        later.retain(|(what, _)| (!runs || *what != GIVES) && (!alien || *what != LEVELS));
        let runs = [
            runs.then_some("Its Oxhive is older and cannot go on with a running machine that gives its free memory back: update it first, or switch the machine off to move it"),
            alien.then_some("Its Oxhive is older and does not know which processor this running machine has: update it first, or switch the machine off to move it"),
        ].into_iter().flatten().map(String::from).collect::<Vec<_>>();
        let lost = (!later.is_empty()).then(|| {
            let what: Vec<_> = later.iter().map(|(_, text)| *text).collect();
            format!("The Oxhive of {} is older and does not know {}. There it runs without what it has of that, and it has it again when it comes back to this node", peer.name, what.join(", nor "))
        });
        let mut link = self.nodes.connect(peer).await?;
        let r = link.try_ask(&Ask::Check { offer: offer.clone() }, Duration::from_secs(60)).await;
        if r.is_err() && let Some(what) = self.unknown_there(peer, offer).await {
            return Ok((std::iter::once(older(&what)).chain(runs).collect(), lost));
        }
        let r = r.with_context(|| format!("{} did not accept the connection: is this node paired there too?", peer.name))?;
        let mut all: Vec<String> = serde_json::from_value(r.map_err(|e| anyhow::anyhow!(e))?)?;
        all.extend(runs);
        Ok((all, lost))
    }

    fn later_file(&self, vm: &Vm) -> Option<PathBuf> {
        // It becomes the name of a file.
        let name = vm.identity.as_ref().filter(|i| (1..=64).contains(&i.len()) && i.bytes().all(|b| b.is_ascii_alphanumeric()))?;
        Some(self.data.join("left").join(format!("{name}.json")))
    }

    /// The machine leaves this node, and the one where it goes may have an earlier version.
    fn keep_later(&self, vm: &Vm) -> anyhow::Result<()> {
        let (Some(file), later) = (self.later_file(vm), vm.later()) else { return Ok(()) };
        if later.is_empty() {
            return forget_file(&file);
        }
        std::fs::create_dir_all(file.parent().context("no folder")?)?;
        write_durable(&file, &serde_json::to_vec(&later)?)
    }

    /// It comes back from a node that did not know that. What cannot be read is as if it was not there.
    fn recall_later(&self, vm: &mut Vm) -> bool {
        let later = self.later_file(vm).and_then(|f| std::fs::read(f).ok()).and_then(|b| serde_json::from_slice::<crate::model::Later>(&b).ok());
        later.map(|l| vm.put_later(l)).is_some()
    }

    pub(super) async fn ask_about_actions(&self, peer: &Peer, parcel: &actions::Parcel) -> anyhow::Result<actions::Answer> {
        let limit = Duration::from_secs(20);
        let known = self.nodes.connect(peer).await?.try_ask(&Ask::Knows, limit).await;
        if !known.is_ok_and(|k| k.is_ok_and(|k| k.as_array().is_some_and(|l| l.iter().any(|x| x == ACTIONS)))) {
            // A connection that failed for another reason says so by itself.
            self.nodes.connect(peer).await?;
            bail!(actions::Older(peer.name.clone()));
        }
        let parcel = serde_json::from_value(json!(parcel))?;
        let r = self.nodes.connect(peer).await?.try_ask(&Ask::Actions { parcel }, limit).await?;
        let r: actions::Answer = serde_json::from_value(r.map_err(|e| anyhow::anyhow!("{} answers: {e}", peer.name))?)?;
        Ok(r)
    }

    /// One that does not understand a question closes without a word. It is asked again without
    /// what is new in it.
    async fn unknown_there(&self, peer: &Peer, mut offer: Offer) -> Option<String> {
        let whole = offer.clone();
        let (mut windows, mut limits, mut folders, mut cards) = (false, false, false, false);
        for s in std::iter::once(&mut offer.vm.settings).chain(offer.vm.next.as_mut()) {
            windows |= !std::mem::take(&mut s.system).is_other();
            limits |= s.resources.take().is_some_and(|mut r| { r.take_later(); !r.is_plain() });
            folders |= s.folders.take().is_some();
            s.networks.iter_mut().for_each(|c| cards |= c.model.take().is_some());
        }
        let new: Vec<_> = [(windows, "machines for Windows"), (limits, "priorities nor limits"), (folders, "folders of the node"), (cards, "network cards that are not VirtIO")].into_iter().filter(|n| n.0).map(|n| n.1).collect();
        if new.is_empty() {
            return None;
        }
        let mut link = self.nodes.connect(peer).await.ok()?;
        let limit = Duration::from_secs(60);
        // The whole question once more: it may have been the network.
        let older = link.try_ask(&Ask::Check { offer }, limit).await.is_ok() && link.try_ask(&Ask::Check { offer: whole }, limit).await.is_err();
        older.then(|| new.join(", nor "))
    }

    /// Those that arrive with their memory, which is already taken here.
    pub(super) fn arriving_running(&self) -> Vec<Vm> {
        let all: Vec<_> = self.moves.lock().unwrap().values().cloned().collect();
        all.iter().map(|m| m.record()).filter(|r| r.live && matches!(r.stage, Arriving | Armed | Received | Owned)).map(|r| r.vm).collect()
    }

    // ---- Source ----

    async fn migrate_now(self: &Arc<Self>, e: &Arc<Entry>, trip: Trip, wait: &wait::Wait) -> Result<String> {
        if trip.limit_mib.is_some_and(|l| !(1..=1 << 20).contains(&l)) {
            return Err(Error::bad("The speed limit is at least 1 MiB per second"));
        }
        if trip.pause_ms.is_some_and(|p| !SENSIBLE.contains(&p)) {
            return Err(Error::bad(format!("The longest pause goes from {} to {} ms", SENSIBLE.start(), SENSIBLE.end())));
        }
        let (id, peer) = (e.vm().id, self.nodes.peer(&trip.node)?);
        let op = self.turn_of(e).await?;
        e.require_idle()?;
        self.release(e).await?;
        self.may_leave(e).await?;
        let Terrain { mut offer, mut reasons, why, reopen, loses, risk, _proof: proof, .. } = crate::tasks::apart(|| self.survey(e, &peer, trip.location.clone(), trip.disks, trip.anyway)).await?;
        let mut lacks = None;
        match self.luggage(&e.vm()) {
            Ok(l) => match self.lacks(&peer, &l).await {
                Ok(there) => lacks = there,
                Err(why) => reasons.push(why),
            },
            Err(e) => reasons.push(unread(&e)),
        }
        if !reasons.is_empty() {
            return Err(Error::conflict(reasons.join(". ")));
        }
        if let Some(l) = loses.as_ref().filter(|_| !trip.lose && !trip.anyway) {
            return Err(Error::conflict(format!("{l}. It only moves if that is accepted")));
        }
        if let Some(r) = risk.filter(|_| !trip.risk) {
            return Err(Error::conflict(format!("{r}. It is only copied while it runs if that is accepted")));
        }
        if let Some(p) = trip.pause_ms.filter(|p| (*p as f64) < least(reopen)) {
            return Err(Error::conflict(format!("{} is estimated to take up to {reopen:.0} ms to open its disks, by how its storage answers now and by the last moves there, so the machine cannot be moved with a longest pause of {p} ms. Allow at least {:.0}, or try later", peer.name, least(reopen).ceil())));
        }
        self.cancel_autostart(id);
        let m = Move::new(Record {
            id: crate::auth::random_hex(16)?,
            node: peer.fingerprint.clone(),
            stage: Copying,
            vm: offer.vm.clone(),
            live: offer.live.is_some(),
            resume: offer.live.as_ref().is_some_and(|l| l.running),
            hooked: offer.live.is_some(),
            runtime: None,
            stays: offer.stays.is_some(),
            stale: false,
            boot: None,
            marked: true,
            doubtful: None,
            recalled: false,
            rules: None,
            told: vec![],
        });
        *m.reopen.lock().unwrap() = reopen;
        let _active = Active::new(&m);
        self.mark(&m, |_| ())?;
        self.moves.lock().unwrap().insert(m.record().id, m.clone());
        *e.moving.lock().unwrap() = Some(m.clone());
        crate::tasks::follow(&m, None);
        wait.begin(&m);
        drop(op);
        // Only now: from here on nobody changes them.
        let packed = self.luggage(&e.vm()).and_then(|l| {
            let there = lacks.as_deref();
            offer.rules = there.map(|_| json!(l));
            self.mark(&m, |r| (r.rules, r.told) = (offer.rules.clone(), l.tell(&peer.name, there)))
        });
        if let Err(e) = packed {
            let _turn = m.turn.lock().await;
            let _ = self.keep(&m).await;
            return Err(Error::conflict(format!("{e:#}. The machine stays on this node, as it was")));
        }

        let result = crate::tasks::apart(|| self.carry(e, &m, &peer, offer, proof, &trip)).await;
        let stopped = match result {
            Ok(stopped) => {
                m.cut();
                stopped
            }
            Err(err) => {
                let switched_off = m.record().live && e.runtime().is_none_or(|rt| self.probe(rt.pid).is_none());
                let _turn = m.turn.lock().await;
                let kept = self.keep(&m).await;
                m.cut();
                let why = if m.go_on().is_err() { "Migration cancelled".into() } else if switched_off { "The machine was switched off during the migration".into() } else { format!("{err:#}") };
                return Err(Error::conflict(match kept {
                    Ok(()) => {
                        let halted = m.halted.lock().unwrap().map(|t| format!(". It was stopped for {} ms to undo it", t.as_millis()));
                        format!("{why}. The machine stays on this node, as it was{}", halted.unwrap_or_default())
                    }
                    Err(e) => format!("{why}. The machine stays on this node, but it could not be left as it was yet: {e:#}"),
                }));
            }
        };
        // The machine is stopped on both sides, so this cannot wait for the next round.
        let since = Instant::now();
        loop {
            match self.settle(&m).await {
                Ok(Outcome::Done) => break,
                Ok(Outcome::Back(why)) => return Err(Error::conflict(format!("{why}. The machine goes on at this node"))),
                Err(e) if m.waits.load(Ordering::SeqCst) => return Err(Error::conflict(format!("The other node could not start the machine, and it is on this one. {e:#}"))),
                pending if since.elapsed() > SWITCH / 2 => {
                    let why = match pending {
                        Ok(Outcome::Unknown(why)) => why,
                        Err(e) => format!("{e:#}"),
                        _ => String::new(),
                    };
                    return Err(Error::conflict(format!("{why}. It is not known whether the machine runs on {}, so it is not started here. This goes on trying to find out; you can also decide", peer.name)));
                }
                _ => tokio::time::sleep(Duration::from_millis(500)).await,
            }
        }
        let pause = match stopped {
            Some(t) => {
                let said = m.expected.lock().unwrap().map_or("it was not known before how long it would be: QEMU stopped it by itself".into(), |ms| format!("{ms:.0} were expected"));
                format!(". The machine was stopped for {} ms, and {said}", t.as_millis())
            }
            None if m.record().resume => ". The connection failed at the end, so it is not known how long the machine was stopped".into(),
            None => String::new(),
        };
        let copied = why.map(|w| format!(". Its disks were copied: {w}")).unwrap_or_default();
        self.moved_and_told(&m, &format!("{pause}{copied}{}", loses.map(|l| format!(". {l}")).unwrap_or_default()))
    }

    /// Copies everything and records the hand-over. Any error before that leaves the machine ours.
    /// Returns how long the machine was stopped, if it ran and the target said at once that it runs.
    async fn carry(self: &Arc<Self>, e: &Arc<Entry>, m: &Arc<Move>, peer: &Peer, offer: Offer, proof: Option<stay::Proof>, trip: &Trip) -> anyhow::Result<Option<Duration>> {
        let r = m.record();
        let (dir, count) = (self.vm_dir(r.vm.id), if r.stays { 0 } else { r.vm.disks.len() });
        let patience = trip.patience_secs.map_or(PATIENCE, Duration::from_secs);
        let limit = trip.limit_mib.map(|l| l << 20);
        m.phase("preparing", 0, 0);
        let mut link = self.nodes.connect(peer).await?;
        let vars = if offer.uefi.is_some_and(|(_, vars)| vars.is_some()) { qemu::read_vars(&dir)? } else { vec![] };
        if !r.live {
            tpm::settle(&dir).await;
        }
        // Of a running one, what it has now; its QEMU sends the rest at the end.
        let keys = tpm::read(&dir)?.unwrap_or_default();
        ensure!(keys.len() as u64 <= tpm::LARGEST, "The state of its TPM is too large to be one");
        let sent = async {
            link.send(&Ask::Prepare { id: r.id.clone(), offer, vars: vars.len() as u64, tpm: keys.len() as u64 }).await?;
            link.write(&vars).await?;
            link.write(&keys).await
        };
        tokio::time::timeout(LOOK, sent).await.map_err(|_| anyhow::anyhow!("the other node did not answer in time"))??;
        m.ask(&mut link, Ask::Ping, Duration::from_secs(120)).await?;
        drop(proof);

        let prepare = async {
            reached(&self.data, "source prepared").await;
            let (engine, careful) = if r.live {
                (Engine::Vm(e.clone()), count > 1 && is_fragile(&e.qmp("query-version", None).await.map_err(plain)?))
            } else {
                let drives = if r.stays { vec![] } else { self.drives(&e.vm()).await.map_err(plain)? };
                (Engine::Helper(Box::new(tokio::sync::Mutex::new(self.helper(&dir, &drives, false).await?.0))), false)
            };
            // One that ended by itself while another one copies would be too late to undo with care.
            let on_error = if careful { "stop" } else { "report" };
            for i in 0..count {
                let local = tunnel(m, self.nodes.connect(peer).await?, What::Disk(i), &dir).await?;
                let server = match &local {
                    nbd::Address::Tcp(port) => json!({ "type": "inet", "host": "127.0.0.1", "port": port.to_string() }),
                    nbd::Address::Unix(path) => json!({ "type": "unix", "path": path.to_string_lossy() }),
                };
                engine.exec("blockdev-add", json!({ "driver": "nbd", "node-name": format!("moved{i}"), "server": server, "export": format!("disk{i}") })).await?;
                // None copies until all are there: see `is_fragile`.
                engine.exec("blockdev-mirror", json!({
                    "job-id": mirror(i), "device": if r.live { qemu::disk_name(&r.vm, i) } else { format!("image{i}") }, "target": format!("moved{i}"),
                    "sync": "full", "auto-dismiss": false, "speed": 1, "on-source-error": on_error, "on-target-error": on_error,
                })).await?;
                engine.exec("block-job-pause", json!({ "device": mirror(i) })).await?;
            }
            for i in 0..count {
                engine.exec("block-job-set-speed", json!({ "device": mirror(i), "speed": limit.map_or(0, |l| (l / count as u64).max(1)) })).await?;
                engine.exec("block-job-resume", json!({ "device": mirror(i) })).await?;
            }
            reached(&self.data, "source copying").await;
            anyhow::Ok(engine)
        };
        let mut beat = Instant::now();
        let prepared = async {
            let mut prepare = std::pin::pin!(prepare);
            loop {
                tokio::select! {
                    r = &mut prepare => break r,
                    () = m.is_lost() => bail!(LOST),
                    () = tokio::time::sleep(BEAT) => self.keep_in_touch(m, &mut link, &mut beat).await?,
                }
            }
        };
        let engine = match Box::pin(prepared).await {
            Ok(engine) => engine,
            Err(e) => {
                // It may be waiting for the other node, with the guest stopped.
                m.cut();
                return Err(e);
            }
        };
        // What it takes to open them again is already in the least that is allowed.
        let (chosen, reopen) = (trip.pause_ms.map(|p| p as f64), *m.reopen.lock().unwrap());
        let (mut watch, mut ends, mut asked) = (Watch::new(patience), Ends::new(false), None::<Instant>);
        loop {
            let jobs = engine.mirrors(count).await?;
            let sum = |k: &str| jobs.iter().filter_map(|j| j[k].as_u64()).sum::<u64>();
            check_mirrors(&jobs)?;
            ensure!(!r.resume || !broken(e).await?, BROKEN);
            ensure!(!r.live || e.failed_drive().await.map_err(plain)?.is_none(), DRIVE);
            m.phase("disks", sum("current-progress"), sum("total-progress"));
            ends.see(&jobs, Instant::now());
            #[cfg(test)]
            ends.unready(tests::never_rests(&self.data));
            if ends.ready {
                break;
            }
            // There may never be a moment with nothing left. With the machine stopped there is one at once, if it fits in its pause.
            if r.resume && ends.little(Instant::now()).is_some() {
                if asked.is_none_or(|t| t.elapsed() > Duration::from_secs(1)) {
                    let t = Instant::now();
                    m.ask(&mut link, Ask::Ping, SWITCH).await?;
                    let (answer, t) = (t.elapsed(), Instant::now());
                    m.ask(&mut link, Ask::Flush { last: false }, Duration::from_secs(600)).await?;
                    ends.heard(answer, t.elapsed());
                    #[cfg(test)]
                    println!("PARTS first: answer {:.1} least {:.1} flush {:.1} most {:.1} ends {:.1} whole {:.1} reopen {reopen:.1}", answer.as_secs_f64() * 1e3, ends.least, t.elapsed().as_secs_f64() * 1e3, ends.round.unwrap_or(0.0), ends.expect(), ends.whole());
                    (asked, beat) = (Some(Instant::now()), Instant::now());
                }
                let (would, pause) = (FIXED + reopen + ends.whole(), m.allowed(chosen.unwrap_or(SHORT as f64 + reopen)));
                if would <= pause {
                    println!("Machine {}: the copy of its disks comes to its end with the machine stopped, in {:.0} ms by what it takes now", r.vm.id, ends.expect());
                    *m.need.lock().unwrap() = Need::default();
                    break;
                }
                m.needs(would);
                ensure!(watch.since.elapsed() < patience, "{RESTLESS} while it runs. It would have to be stopped for {would:.0} ms, and {pause:.0} ms are allowed. Try when it writes less, or with a longer pause");
            }
            self.keep_in_touch(m, &mut link, &mut beat).await?;
            watch.see(left(&jobs), "disks")?;
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        // So that there is little left to write once the machine is stopped.
        if !r.stays {
            m.ask(&mut link, Ask::Flush { last: false }, Duration::from_secs(600)).await?;
        }

        let most = self.take_told_pause(r.vm.id, &r.node);
        let hand = self.can_hand(m, &mut link, |h| m.allowed(chosen.unwrap_or_else(|| h.fair(reopen, most))), FIXED + reopen, patience).await?;
        let handed = hand.is_some();
        let mut stopped = None;
        let mut steps = Steps::new();
        // Before it is armed: from then on it opens nothing else.
        let memory = if r.live { Some(tunnel(m, self.nodes.connect(peer).await?, What::Memory, &dir).await?) } else { None };
        // An armed target decides nothing while the source has not promised, so it need not wait for the end.
        let ahead = r.resume;
        #[cfg(test)]
        let ahead = ahead && !matches!(tests::when(&self.data), Some(tests::When::Late | tests::When::LastSecond));
        let took = if ahead {
            self.arm(e, m, &mut link, &mut beat).await?;
            self.time_a_record(m).await?
        } else {
            0.0
        };
        // All of it could be gone before that is recorded.
        let ready = ahead && ((e.vm().settings.memory_mib << 20) as f64) <= NEAR;
        if ready {
            self.promise(m, took, None).await?;
            reached(&self.data, "source promised").await;
        }
        if let Some(memory) = memory {
            let on = |c: &str| json!({ "capability": c, "state": true });
            let slow = json!({ "capability": "auto-converge", "state": !trip.never_slow });
            engine.exec("migrate-set-capabilities", json!({ "capabilities": [on("pause-before-switchover"), slow] })).await?;
            // With so little allowed, QEMU goes on copying until `approach` says so.
            let (downtime, bandwidth) = if r.resume { (1, STILL) } else { (300, limit.unwrap_or(NO_LIMIT)) };
            let mut to = json!({ "max-bandwidth": bandwidth, "downtime-limit": downtime });
            if exact(&self.data, e).await? {
                to["avail-switchover-bandwidth"] = json!(0);
            } else if r.resume {
                println!("Machine {}: {INEXACT}", r.vm.id);
            }
            engine.exec("migrate-set-parameters", to).await?;
            engine.exec("migrate", json!({ "uri": migration_uri(&memory) })).await?;
        }
        // Nobody may switch it off or resume it from here on.
        let _op = if r.resume {
            let (op, since) = {
                let terms = Terms { ends, limit, patience, reopen, pause: chosen, most, slow: !trip.never_slow, armed: ahead, ready, took, hand };
                crate::tasks::apart(|| self.approach(e, m, &engine, &mut link, &mut beat, terms)).await?
            };
            (stopped, steps.last) = (Some(since), since);
            op
        } else {
            let (mut watch, spare) = (Watch::new(patience), e.room_for_memory().await);
            loop {
                if !r.live {
                    break;
                }
                let s = engine.exec("query-migrate", Value::Null).await?;
                if migration_state(&s)? == "pre-switchover" {
                    break;
                }
                let ram = |k: &str| s["ram"][k].as_u64().unwrap_or(0);
                m.phase("memory", ram("total").saturating_sub(ram("remaining") + spare), ram("total").saturating_sub(spare));
                check_mirrors(&engine.mirrors(count).await?)?;
                self.keep_in_touch(m, &mut link, &mut beat).await?;
                if ram("total") > 0 {
                    watch.see(ram("remaining"), "memory")?;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            e.op.lock().await
        };
        m.phase("handing over", 0, 0);
        *m.need.lock().unwrap() = Need::default();
        let mut vm = e.vm();
        without_places(&mut vm);
        let limit = if r.resume { PAUSE } else { SWITCH };
        // From then on the other node may close before QEMU does.
        let copied = AtomicBool::new(false);
        let switch = async {
            if r.live {
                steps.done("stop");
                engine.exec("migrate-set-parameters", json!({ "max-bandwidth": NO_LIMIT })).await?;
                reached(&self.data, "source stopped").await;
            }
            for i in 0..count {
                engine.exec("block-job-set-speed", json!({ "device": mirror(i), "speed": 0 })).await?;
            }
            if let Some(since) = stopped {
                let pause = m.allowed(chosen.unwrap_or(SHORT as f64 + reopen));
                // The rest of what was expected comes after this.
                let ending = *m.ending.lock().unwrap();
                let rest = m.expected.lock().unwrap().map_or(FIXED + reopen, |ms| ms - ending);
                if let Some(why) = self.disks_end(&engine, count, since, (pause - rest).max(ending).max(100.0)).await? {
                    // From here the other node closes that connection because it is told to.
                    copied.store(true, Ordering::SeqCst);
                    return Err(self.go_on_here(&engine, m, since, why).await);
                }
                steps.done("disks");
                reached(&self.data, "source disks ended").await;
            }
            for i in 0..count {
                // On a mirror that is up to date this means finishing, not giving up.
                engine.exec("block-job-cancel", json!({ "device": mirror(i) })).await?;
            }
            loop {
                let jobs = engine.mirrors(count).await?;
                if let Some(e) = jobs.iter().find_map(|j| j["error"].as_str()) {
                    bail!("The copy of the disks failed: {e}");
                }
                if jobs.iter().all(|j| j["status"] == "concluded") {
                    ensure!(jobs.iter().all(|j| j["current-progress"] == j["total-progress"]), "The copy of the disks was left incomplete");
                    break;
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
            copied.store(true, Ordering::SeqCst);
            for i in 0..count {
                engine.exec("job-dismiss", json!({ "id": mirror(i) })).await?;
                engine.exec("blockdev-del", json!({ "node-name": format!("moved{i}") })).await?;
            }
            steps.done("mirrors");
            reached(&self.data, "source disks closed").await;
            if !r.stays {
                m.ask(&mut link, Ask::Flush { last: true }, limit).await?;
            }
            steps.done("flush");
            let mut told = false;
            loop {
                if !r.live {
                    break;
                }
                let s = engine.exec("query-migrate", Value::Null).await?;
                match migration_state(&s)? {
                    "pre-switchover" if !told => {
                        engine.exec("migrate-continue", json!({ "state": "pre-switchover" })).await?;
                        told = true;
                        continue;
                    }
                    "completed" => {
                        // QEMU knows better than us if it stopped before we asked.
                        let real = s["downtime"].as_u64().map(Duration::from_millis).and_then(|d| Instant::now().checked_sub(d));
                        if let (Some(t), Some(real)) = (stopped, real) {
                            steps.text += &format!(" unanswered {}", t.saturating_duration_since(real).as_millis());
                        }
                        stopped = stopped.min(real).or(stopped);
                        break;
                    }
                    _ => tokio::time::sleep(Duration::from_millis(2)).await,
                }
            }
            if r.stays {
                self.sync_shared(&e.vm()).await?;
            }
            steps.done("memory");
            // As it stopped, what was being written had to end.
            ensure!(!r.live || e.failed_drive().await.map_err(plain)?.is_none(), DRIVE);
            reached(&self.data, "source copied").await;
            m.ask(&mut link, Ask::Receive { vm }, limit).await?;
            steps.done("receive");
            anyhow::Ok(())
        };
        let switch = async {
            tokio::select! {
                r = switch => r,
                () = async {
                    m.is_lost().await;
                    if copied.load(Ordering::SeqCst) {
                        std::future::pending().await
                    }
                } => bail!(LOST),
            }
        };
        tokio::time::timeout(limit, switch).await.map_err(|_| anyhow::anyhow!("Handing over took too long"))??;
        if let Engine::Helper(h) = engine {
            h.into_inner().close().await?;
        }
        reached(&self.data, "source ready").await;
        m.go_on()?;
        m.handing.store(true, Ordering::SeqCst);
        if r.resume {
            // On disk it is promised, and the seal says that it was done: nothing to wait for.
            pact::break_seal(&self.seal_file(&r.id)).context("could not record the migration")?;
            m.record.lock().unwrap().stage = HandedOver;
            self.sync_seal(&r.id);
        } else {
            self.mark(m, |r| r.stage = HandedOver)?;
        }
        if let Some(t) = *m.promised.lock().unwrap() {
            println!("Machine {} was handed over {} ms after it was promised", r.vm.id, t.elapsed().as_millis());
        }
        reached(&self.data, "source handed").await;
        // Told right away on the connection we already have; if it fails, `settle` asks again.
        if !r.resume {
            let _ = link.try_ask(&Ask::Go { id: r.id.clone() }, ANSWER).await;
            return Ok(None);
        }
        let opening = Instant::now();
        let told = link.try_ask(&Ask::Run { id: r.id.clone() }, ANSWER).await;
        let opening = opening.elapsed();
        let pause = stopped.map(|t| t.elapsed()).filter(|_| matches!(told, Ok(Ok(v)) if v == "running"));
        steps.done("run");
        if let Some(t) = pause {
            println!("Machine {} was stopped for {} ms:{}", r.vm.id, t.as_millis(), steps.text);
            // That of the replicated ones is measured before each move, and it is not of that way.
            let took = if handed { link.try_ask(&Ask::Took { id: r.id.clone() }, ANSWER).await.ok().and_then(|v| v.ok()?.as_f64()) } else { Some(0.0) };
            if let Some(took) = took.filter(|_| r.stays) {
                self.note_reopening(&r.node, &e.vm(), opening.saturating_sub(Duration::from_secs_f64(took / 1e3))).await;
            }
        }
        reached(&self.data, "source told").await;
        Ok(pause)
    }

    /// Stops the machine at a good moment, with everything slow already done: a slow disk takes
    /// longer to record a decision than the machine should be stopped. Returns since when.
    async fn approach<'a>(self: &Arc<Self>, e: &'a Entry, m: &Move, engine: &Engine, link: &mut Link, beat: &mut Instant, Terms { limit, patience, pause: chosen, reopen, most, slow, armed, mut ready, took, mut hand, mut ends }: Terms) -> anyhow::Result<(tokio::sync::MutexGuard<'a, ()>, Instant)> {
        // Who did not choose, as high availability, moves it all the same: waiting does not make that drive faster.
        let always = FIXED + reopen;
        let vm = e.vm();
        let stays = m.record().stays;
        let count = if stays { 0 } else { vm.disks.len() };
        let images = self.disk_files(&vm).map_err(plain)?;
        let written = async || e.written(0..count).await.map_err(plain);
        // Looking for changed memory stops the devices of the machine for up to 0.3 s in an old
        // QEMU with UEFI, so it is done only when it is worth it: meanwhile QEMU is held.
        // Since 8.2 QEMU can be told how fast the last part will go, and then it stops the machine by
        // itself only if what it finds when it looks for the last time fits in what is allowed.
        let exact = exact(&self.data, e).await?;
        let pace_to = async |bandwidth: u64, downtime: u64, last: u64| {
            // If we are who sends slowly, QEMU must not take it for a machine that changes too much, and slow it down.
            let (first, more) = if bandwidth >= limit.unwrap_or(NO_LIMIT) { (20, 10) } else { (1, 1) };
            let mut to = json!({ "max-bandwidth": bandwidth, "downtime-limit": downtime, "cpu-throttle-initial": first, "cpu-throttle-increment": more });
            if exact {
                to["avail-switchover-bandwidth"] = json!(last);
            }
            engine.exec("migrate-set-parameters", to).await
        };
        let (mut watch, mut pace) = (Watch::new(patience), Pace::new());
        // It begins `STILL`, because it may be all it has to send.
        let (mut still, mut insisting, mut flushed) = (true, None, 0);
        // What it writes goes to both disks, and to its memory first.
        let mut brake = Brake::new(0..count);
        // How fast it goes near the end, and the flush of these disks that goes on meanwhile, with when it began.
        let (mut gentle, mut gentled) = (None::<u64>, None::<(Instant, f64)>);
        let mut ahead: Option<(Instant, tokio::task::JoinHandle<f64>)> = None;
        // The same for what its replicated disks take. Nobody waits for the network while the memory may end: QEMU
        // would have the machine stopped, and nobody would know.
        let mut trying: Option<(Instant, tokio::task::JoinHandle<anyhow::Result<f64>>)> = None;
        // When that was last answered.
        let mut heard = None::<Instant>;
        // How long it would be stopped by what its disks take, in ms, if QEMU gets ahead: then no memory is left.
        // Without that, or if it is too long, the end of its memory is not let go. Since when it is not.
        let (mut foreseen, mut kept) = (None::<f64>, None::<Instant>);
        // Of that, what its replicated disks take.
        let mut counted = 0.0f64;
        // When it was last looked at, and the longest lately between two looks, in ms.
        let (mut seen, mut gap) = (Instant::now(), 0.0f64);
        if ready {
            flushed = written().await?;
            brake.wait(flushed);
        }
        // Puts on disk, on both sides, what the machine wrote. The bytes that are left after it, when it began, the ms that it took, and all that was written.
        // `$apart`: what the replicated disks take is asked apart, and it is not waited for here. `$held`: if it is, for how long the
        // machine would be stopped and for how long it may be, in ms.
        macro_rules! look {
            ($apart:expr, $held:expr) => {{
                let (apart, from, t, here) = ($apart, written().await?, Instant::now(), images.clone());
                // Older than what is asked now.
                if !apart && let Some((_, f)) = trying.take() {
                    f.abort();
                }
                // The less there is left to put on disk, the shorter the pause.
                // Only to save time later: QEMU does it again, and checks it. A network drive may not answer.
                let ours = async {
                    storage::aside(Duration::from_secs(60), move || flush_all(&here)).await;
                    t.elapsed()
                };
                // Nearly everything is there already: whoever takes longer than this does not answer.
                let theirs = async {
                    m.ask(link, Ask::Ping, SWITCH).await?;
                    let (answer, t) = (t.elapsed(), Instant::now());
                    match hand.as_mut().filter(|_| !apart) {
                        Some(h) => self.rehearse(h, m, link).await,
                        None => m.ask(link, if stays { Ask::Ping } else { Ask::Flush { last: false } }, SWITCH).await.map(drop),
                    }
                    .map(|()| (answer, t.elapsed()))
                };
                let (ours, theirs) = self.unless_it_ends(engine, m, $held, Box::pin(async { tokio::join!(ours, theirs) })).await?;
                let (answer, theirs) = theirs?;
                ends.heard(answer, theirs);
                *beat = Instant::now();
                // What the replicated ones take comes after the others are on disk: see `takes`.
                // With disks that are copied, the way to the other node is counted apart: see `Ends::delay`.
                let way = Duration::from_secs_f64(if count > 0 { ends.least / 1e3 } else { 0.0 });
                let took = if hand.is_some() { ours } else { ours.max(theirs.saturating_sub(way)) };
                let now = written().await?;
                pace.see(now.saturating_sub(flushed), took);
                flushed = from;
                let left: u64 = engine.mirrors(count).await?.iter().map(|j| j["total-progress"].as_u64().unwrap_or(0).saturating_sub(j["current-progress"].as_u64().unwrap_or(0))).sum();
                let took = took.as_secs_f64() * 1e3;
                #[cfg(test)]
                let took = took + tests::flush_lag(&self.data);
                (now.saturating_sub(from) + left, t, took, now)
            }};
        }
        // QEMU counts as memory also the place for what may be added later, and says that it has been sent.
        let spare = e.room_for_memory().await;
        // How many times the memory was looked at, and when the last one was.
        let (mut speeds, mut looks, mut looked, mut held) = (Speed::new(), 1.0, Instant::now(), false);
        // What it costs QEMU to look, in ms: it does not answer meanwhile.
        let (mut scan, mut silent) = (0.0f64, 0.0f64);
        let takes = |h: &Option<stay::Handing>| h.as_ref().map_or(0.0, stay::Handing::takes);
        let mut running = Instant::now();
        let mut accepted = *m.accepted.lock().unwrap();
        loop {
            let jobs = engine.mirrors(count).await?;
            check_mirrors(&jobs)?;
            ends.see(&jobs, Instant::now());
            #[cfg(test)]
            ends.unready(tests::never_rests(&self.data));
            // As long as the copy of its disks has not come to its end, that is part of the pause.
            let with = |ends: &Ends| always + ends.expect() + if count > 0 { ends.delay() } else { 0.0 };
            let fixed = with(&ends);
            *m.ending.lock().unwrap() = ends.expect();
            let pause = m.allowed(chosen.unwrap_or_else(|| hand.as_ref().map_or(SHORT as f64 + reopen, |h| h.fair(reopen, most))));
            // Whoever accepts a longer one begins to wait again.
            let last = *m.accepted.lock().unwrap();
            if last != accepted {
                (accepted, kept, watch) = (last, None, Watch::new(patience));
                if let Some(h) = hand.as_mut() {
                    h.again();
                }
            }
            let asked = Instant::now();
            gap = ((asked - seen).as_secs_f64() * 1e3).max(gap * 0.9);
            seen = asked;
            let s = engine.exec("query-migrate", Value::Null).await?;
            silent = silent.max(asked.elapsed().as_secs_f64() * 1e3);
            // It can stop by itself, if the machine changes nothing at all.
            let early = migration_state(&s)? == "pre-switchover";
            if !early {
                running = asked;
            }
            // How long it would be stopped, if what its replicated disks take is part of it.
            let would = hand.as_ref().map(|h| foreseen.unwrap_or(fixed + scan + h.takes()));
            // Nothing was given to the other node yet, so it is still time. Somebody may have accepted more meanwhile.
            if let Some(would) = would.filter(|ms| early && *ms > m.allowed(pause)) {
                return Err(self.go_on_here(engine, m, running, too_slow(would, pause)).await);
            }
            let ram = |k: &str| s["ram"][k].as_f64().unwrap_or(0.0);
            speeds.see(Instant::now(), [ram("transferred"), ram("remaining"), ram("dirty-sync-count")], !held && !still && gentle.is_none());
            let speed = speeds.now();
            if ram("dirty-sync-count") > looks {
                (looks, looked) = (ram("dirty-sync-count"), Instant::now());
                // We may have asked just before or just after.
                scan = std::mem::take(&mut silent).max(scan * 0.7);
            }
            let changed = ram("dirty-pages-rate") * 4.096 * looked.elapsed().as_secs_f64() * 1e3;
            let memory = (ram("remaining") + changed) / speed;
            m.phase("memory", ((ram("total") - ram("remaining")) as u64).saturating_sub(spare), (ram("total") as u64).saturating_sub(spare));
            if let Some(why) = brake.why() {
                m.note(why);
            } else if let Some(less) = s["cpu-throttle-percentage"].as_u64().filter(|l| *l > 0) {
                #[cfg(test)]
                tests::was_slowed(&self.data, less);
                m.note(format!("The machine changes its memory faster than it can be copied: until it is, its processors go {less}% slower"));
            }
            ensure!(!broken(e).await?, BROKEN);
            ensure!(e.failed_drive().await.map_err(plain)?.is_none(), DRIVE);
            // Whatever a drive or the network can delay is done with the machine running.
            // Not much sooner: if both nodes lost their power after the promise, a person would have to decide.
            // With the same disks nobody would have to.
            let near = if stays { NEAR } else { speeds.near(took, gap) };
            #[cfg(test)]
            let near = match tests::when(&self.data) {
                None | Some(tests::When::SlowLooks | tests::When::Abrupt | tests::When::Old) => near,
                Some(tests::When::Late) => 0.0,
                Some(tests::When::LastSecond) => if speeds.last.is_empty() { NEAR } else { NEAR.min(speeds.now() * NEAR_MS) },
            };
            if !ready && (early || ram("total") > 0.0 && ram("remaining") < near) {
                m.go_on()?;
                if early {
                    // It should not happen, and what follows is part of the pause.
                    eprintln!("Machine {} was stopped by QEMU before it was ready to be handed over", vm.id);
                } else {
                    pace_to(STILL, 1, 0).await?;
                }
                if !armed {
                    self.arm(e, m, link, beat).await?;
                }
                self.promise(m, took, Some(ram("remaining"))).await?;
                reached(&self.data, "source promised").await;
                *beat = Instant::now();
                // The mirrors stay as they are. With `write-blocking` there would be less left at the
                // end, but QEMU 8.2.2 corrupts its own memory, and ends the machine, if one of
                // those is interrupted, and a network that fails is enough for that.
                (ready, flushed, watch) = (true, written().await?, Watch::new(patience));
                brake.wait(flushed);
                still = !early;
                continue;
            }
            if early {
                let foreseen = foreseen.or(would);
                *m.expected.lock().unwrap() = foreseen;
                println!("Machine {} was stopped by QEMU itself: {}", vm.id, foreseen.map_or("how long it would be was not measured".into(), |ms| format!("by what its disks took just before, {ms:.0} ms are expected")));
                return Ok((e.op.lock().await, Instant::now()));
            }
            if still && ram("total") > 0.0 {
                let known = foreseen;
                #[cfg(test)]
                let known = known.or((tests::when(&self.data) == Some(tests::When::Abrupt)).then_some(0.0));
                if ready && known.is_none_or(|ms| ms > pause) {
                    let since = *kept.get_or_insert(asked);
                    let (left, _, took, _) = look!(false, would.map(|ms| (ms, pause)));
                    seen = Instant::now();
                    // The first time, until now nobody knew how far the other node is.
                    let fixed = with(&ends);
                    if let Some(h) = hand.as_mut()
                        && let Some(why) = h.wait(pause, fixed + scan, patience)?
                    {
                        m.note(why);
                        if let Some(takes) = h.known() {
                            m.needs(fixed + scan + takes);
                        }
                        if let Ok(since) = tokio::time::timeout(Duration::from_millis(500), engine.ended()).await {
                            let (since, would, pause) = (since?, fixed + scan + takes(&hand), m.allowed(pause));
                            if would > pause {
                                return Err(self.go_on_here(engine, m, since, too_slow(would, pause)).await);
                            }
                        }
                        // It is not that it was slow to look.
                        seen = Instant::now();
                        continue;
                    }
                    (foreseen, counted) = (Some(fixed + scan + took.max(pace.expect(left)) + takes(&hand)), takes(&hand));
                    #[cfg(test)]
                    println!("PARTS second: least {:.1} most {:.1} ends {:.1} delay {:.1} scan {scan:.1} took {took:.1} pace {:.1} reopen {reopen:.1} all {:.1}", ends.least, ends.round.unwrap_or(0.0), ends.expect(), ends.delay(), pace.expect(left), foreseen.unwrap_or(0.0));
                    if let Some(ms) = foreseen.filter(|ms| *ms > pause) {
                        m.needs(ms);
                        ensure!(since.elapsed() < patience.max(Duration::from_secs(30)), "The disks take too long to have everything written: the machine would be stopped for {:.0} ms, and {pause:.0} are allowed. Try with less load or with a longer pause", ms);
                        if slow {
                            brake.press(e, written().await?).await.map_err(plain)?;
                        }
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                    continue;
                }
                still = false;
                reached(&self.data, "source lets go").await;
                if let Some(t) = kept.take() {
                    watch.since += t.elapsed();
                }
                pace_to(limit.unwrap_or(NO_LIMIT), 1, 0).await?;
                // What was sent meanwhile says nothing of how fast it can go.
                speeds.from = None;
            }
            // The first round is the whole memory; the others, what changed during the previous one.
            // Near the end of the first one it is asked already: after it there may be no other.
            if ready && (looks > 1.0 || gentle.is_some()) {
                insisting.get_or_insert_with(Instant::now);
            }
            let allowed = insisting.map_or(pause, |t| aim(t.elapsed(), pause, reopen + takes(&hand)));
            // Held back nothing else is sent, so there has to be room for the disks too.
            let enough = insisting.is_some() && memory < (allowed - fixed - takes(&hand)) * 0.8;
            // For the first seconds a shorter pause is looked for, and it may well come.
            if !enough && allowed > pause - 1.0 && insisting.is_some() {
                m.needs(fixed + takes(&hand) + (memory / 0.8).max(memory + pace.expect(0)));
            }
            if enough != held {
                held = enough;
                pace_to(if held { HOLD } else { limit.unwrap_or(NO_LIMIT) }, 1, 0).await?;
                gentle = None;
            }
            if gentle.is_none() && let Some((t, ms)) = gentled.take() {
                println!("Machine {} had the last of its memory sent slowly for {} ms, and at full speed it would have been {ms:.0}", vm.id, t.elapsed().as_millis());
            }
            if !held {
                // Of one that changes a lot there is always something left, and to go slowly would only leave more.
                let quiet = looks <= 1.0 || ram("dirty-pages-rate") * 4.096 < speed / 20.0;
                let end = END_MS.max(gap * 3.0);
                let now = (ready && quiet && ram("total") > 0.0 && ram("remaining") / speed < end).then(|| slowly(ram("remaining"), end, speed));
                #[cfg(test)]
                let now = now.filter(|_| tests::when(&self.data) != Some(tests::When::Abrupt));
                if now != gentle {
                    if gentle.is_none() {
                        gentled = Some((Instant::now(), ram("remaining") / speed));
                    }
                    gentle = now;
                    pace_to(now.unwrap_or(limit.unwrap_or(NO_LIMIT)), 1, 0).await?;
                }
                #[cfg(test)]
                tests::look_slowly(&self.data).await;
            }
            if let Some(h) = hand.as_mut().filter(|_| ready) {
                let mut takes = h.takes();
                if let Some((_, f)) = trying.take_if(|(_, f)| f.is_finished()) {
                    // If it fails it is asked again above, with the memory still, and then it ends the move.
                    takes = f.await.context("internal failure").flatten().map_or(1e9, |ms| { h.saw(ms); h.takes() });
                    heard = Some(Instant::now());
                }
                let (since, _) = trying.get_or_insert_with(|| (Instant::now() + stay::APART, self.rehearse_apart(m)));
                // One that has not answered yet already takes that.
                let takes = takes.max(since.elapsed().as_secs_f64() * 1e3);
                foreseen = foreseen.map(|ms| ms - std::mem::replace(&mut counted, takes) + takes);
            }
            // Held back, what is left to flush has its own turn below.
            let wait = if held { hand.is_some() && fixed + scan + counted > pause } else { foreseen > Some(pause) && ram("remaining") < speeds.near(0.0, gap) };
            if wait {
                println!("Machine {} waits with the end of its memory: by what its disks take now, it would be stopped for {:.0} ms", vm.id, foreseen.unwrap_or(0.0));
                (still, gentle, held) = (true, None, false);
                pace_to(STILL, 1, 0).await?;
                continue;
            }
            if !held {
                // If QEMU stops it all the same, it finds little to flush, and how long that takes is known.
                if ready && ahead.as_ref().is_none_or(|(t, f)| f.is_finished() && t.elapsed() > Duration::from_secs(1)) {
                    if let Some((_, f)) = ahead.take() && let Ok(took) = f.await && foreseen.is_some() {
                        (foreseen, counted) = (Some(fixed + scan + took.max(pace.expect(0)) + takes(&hand)), takes(&hand));
                    }
                    let images = images.clone();
                    #[cfg(test)]
                    let more = tests::flush_lag(&self.data);
                    #[cfg(not(test))]
                    let more = 0.0;
                    let (since, flush) = (Instant::now(), storage::aside(Duration::from_secs(60), move || flush_all(&images)));
                    ahead = Some((since, tokio::spawn(async move { flush.await; since.elapsed().as_secs_f64() * 1e3 + more })));
                }
                self.keep_in_touch(m, link, beat).await?;
                if ready && slow {
                    brake.press(e, written().await?).await.map_err(plain)?;
                }
                if ram("total") > 0.0 {
                    watch.see(ram("remaining") as u64, "memory")?;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
                continue;
            }
            // Held back its memory may end all the same, and while the other node answered nobody would see it.
            if hand.is_some() && heard.is_none_or(|t| t.elapsed() > Duration::from_secs(1)) {
                self.keep_in_touch(m, link, beat).await?;
                tokio::time::sleep(Duration::from_millis(5)).await;
                continue;
            }
            let (left, t, _, had) = look!(hand.is_some(), None::<(f64, f64)>);
            let memory = memory + changed / speed * t.elapsed().as_secs_f64() / looked.elapsed().as_secs_f64().max(1e-3);
            if let Some(h) = hand.as_mut()
                && let Some(why) = h.wait(pause, fixed + scan, patience)?
            {
                m.note(why);
                // Held back it would still get to the end, and stop: it waits as at first, until they take less.
                (foreseen, counted) = (Some(fixed + scan + h.takes()), h.takes());
                (still, gentle, held, seen) = (true, None, false, Instant::now());
                pace_to(STILL, 1, 0).await?;
                continue;
            }
            let expected = fixed + memory + pace.expect(left) + takes(&hand);
            if expected > allowed {
                if allowed > pause - 1.0 {
                    m.needs(expected);
                }
                watch.see(expected as u64, "disks or its memory")?;
                if slow {
                    brake.press(e, had).await.map_err(plain)?;
                }
                continue;
            }
            let Ok(op) = e.op.try_lock() else { continue };
            if let Some((_, f)) = trying.take() {
                f.abort();
            }
            println!("Machine {} is expected to stop for {:.0} ms: {fixed:.0} always, {scan:.0} to look at its memory, {memory:.0} to send what is left ({:.1} MiB, and {:.1} that may have changed in {:.0} ms, at {:.0} MiB/s), {:.0} for its disks and {:.0} for the other node",
                vm.id, expected + scan, ram("remaining") / 1048576.0, changed / 1048576.0, looked.elapsed().as_secs_f64() * 1e3, speed * 1e3 / 1048576.0, pace.expect(left), takes(&hand));
            *m.expected.lock().unwrap() = Some(expected + scan);
            let room = allowed - (expected - memory);
            // Without anything allowed, an older one sends what is left and looks again. It takes up
            // to 0.1 s to notice.
            let (downtime, time) = if exact { (room as u64, 400) } else { (0, 150) };
            pace_to(NO_LIMIT, downtime, (speed * 1e3) as u64).await?;
            let t = Instant::now();
            let mut found = memory * speed;
            while t.elapsed() < Duration::from_millis(time) && (exact || written().await? <= had + NOTHING) {
                let s = engine.exec("query-migrate", Value::Null).await?;
                if migration_state(&s)? == "pre-switchover" {
                    return Ok((op, Instant::now()));
                }
                found = s["ram"]["remaining"].as_f64().unwrap_or(0.0);
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
            // It changed more than it seemed: the machine goes on, and so does the copy.
            if exact || found / speed > room {
                drop(op);
                pace_to(limit.unwrap_or(NO_LIMIT), 1, 0).await?;
                held = false;
                watch.see((found / speed) as u64 + 1, "memory")?;
                continue;
            }
            let since = Instant::now();
            // QEMU puts on disk what the machine had written, here and at the target.
            tokio::time::timeout(PAUSE, engine.exec("stop", Value::Null)).await.map_err(|_| anyhow::anyhow!("Stopping the machine took too long"))??;
            return Ok((op, since));
        }
    }

    /// Waits until QEMU says that the copies of the disks have nothing left, with the machine stopped: given up before that, they would be
    /// left incomplete. It says why if they take longer than the machine may be stopped.
    fn disks_end<'a>(&'a self, engine: &'a Engine, count: usize, since: Instant, pause: f64) -> Apart<'a, anyhow::Result<Option<String>>> {
        Box::pin(async move {
            loop {
                let jobs = engine.mirrors(count).await?;
                check_mirrors(&jobs)?;
                let ready = jobs.iter().all(|j| j["status"] == "ready");
                #[cfg(test)]
                let ready = ready && !tests::never_ends(&self.data);
                if ready {
                    return Ok(None);
                }
                if since.elapsed().as_secs_f64() * 1e3 > pause {
                    return Ok(Some(format!("The copy of its disks did not come to its end in {pause:.0} ms with the machine stopped, and it may not be stopped for longer. Try again when it writes less, or with a longer pause")));
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        })
    }

    /// QEMU stopped the machine by itself, because it had no more memory to send, and it would be stopped for longer than what was
    /// allowed. The other node has not been given its end, so here it only has to go on: at once, and `keep` undoes the rest.
    fn go_on_here<'a>(&'a self, engine: &'a Engine, m: &'a Move, since: Instant, why: String) -> Apart<'a, anyhow::Error> {
        Box::pin(async move {
            let back = async {
                while !matches!(engine.exec("query-migrate", Value::Null).await?["status"].as_str(), None | Some("none" | "failed" | "cancelled")) {
                    engine.exec("migrate_cancel", Value::Null).await?;
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                engine.exec("cont", Value::Null).await
            };
            // If not, `keep` tries it too, and says why.
            if let Ok(Ok(_)) = tokio::time::timeout(ANSWER, back).await {
                *m.halted.lock().unwrap() = Some(since.elapsed());
            }
            anyhow::Error::msg(why)
        })
    }

    /// Waits for something with the end of the memory held back. Held back it gets there all the same, only later, and QEMU stops the
    /// machine then: whoever only waited would not see it. `held`: for how long it would be stopped, and for how long it may be, in ms.
    fn unless_it_ends<'a, T: Send + 'a>(&'a self, engine: &'a Engine, m: &'a Move, held: Option<(f64, f64)>, mut what: Apart<'a, T>) -> Apart<'a, anyhow::Result<T>> {
        Box::pin(async move {
            let Some((would, pause)) = held else { return Ok(what.await) };
            let since = tokio::select! {
                r = &mut what => return Ok(r),
                since = engine.ended() => since?,
            };
            // If it still fits, for as long as it does. What was accepted while it waited counts too.
            let pause = m.allowed(pause);
            let left = Duration::from_secs_f64(((pause - would) / 1e3).clamp(0.0, 60.0)).saturating_sub(since.elapsed());
            match tokio::time::timeout(left, what).await {
                Ok(r) => Ok(r),
                Err(_) => Err(self.go_on_here(engine, m, since, too_slow(would, pause)).await),
            }
        })
    }

    /// Before the promise, so that whoever finds it also finds somebody to ask.
    async fn arm(&self, e: &Entry, m: &Move, link: &mut Link, beat: &mut Instant) -> anyhow::Result<()> {
        m.go_on()?;
        let mut vm = e.vm();
        without_places(&mut vm);
        m.ask(link, Ask::Arm { vm }, Duration::from_secs(60)).await?;
        reached(&self.data, "source armed").await;
        *beat = Instant::now();
        Ok(())
    }

    /// How long this drive takes with a record, in ms: the same one is written again.
    async fn time_a_record(&self, m: &Move) -> anyhow::Result<f64> {
        let (r, t) = (m.record(), Instant::now());
        let file = self.move_file(&r.id);
        #[cfg(test)]
        tests::be_slow(&self.data).await;
        blocking(move || write_durable(&file, &serde_json::to_vec_pretty(&r)?)).await.context("could not record the migration")?;
        Ok(t.elapsed().as_secs_f64() * 1e3)
    }

    /// Records that the target may be told to start the machine. While we live we know better, so
    /// it only counts for whoever reads it after us, together with the seal: see `pact`.
    /// `took` is what the drive needed for another record, in ms, and `left` the memory still to be sent when the promise begins.
    async fn promise(&self, m: &Move, took: f64, left: Option<f64>) -> anyhow::Result<()> {
        let began = Instant::now();
        let r = Record { stage: Promised, boot: Some(pact::boot()), ..m.record() };
        let (seal, file) = (self.seal_file(&r.id), self.move_file(&r.id));
        #[cfg(test)]
        tests::be_slow(&self.data).await;
        blocking(move || {
            pact::new_seal(&seal)?;
            write_durable(&file, &serde_json::to_vec_pretty(&r)?)
        })
        .await
        .context("could not record the migration")?;
        m.promised.lock().unwrap().get_or_insert(began);
        // So that a slow drive can be told afterwards from what else makes a pause long.
        let left = left.map_or("before any memory was sent".into(), |l| format!("with {} MiB of memory left", l as u64 >> 20));
        println!("Machine {} was promised {left}: recording it was expected to take {took:.0} ms and took {}", m.record().vm.id, began.elapsed().as_millis());
        Ok(())
    }

    async fn keep_in_touch(&self, m: &Move, link: &mut Link, last: &mut Instant) -> anyhow::Result<()> {
        m.go_on()?;
        ensure!(!*m.lost.borrow(), LOST);
        if last.elapsed() > BEAT {
            m.ask(link, Ask::Ping, ANSWER).await?;
            *last = Instant::now();
        }
        Ok(())
    }

    pub fn cancel_migration(&self, id: u32) -> Result<()> {
        let e = self.entry(id)?;
        let moving = e.moving.lock().unwrap();
        if moving.is_none() && let Some(w) = &*e.waiting.lock().unwrap() {
            w.cancel();
            return Ok(());
        }
        match &*moving {
            Some(m) if m.stage() == Copying => m.cancel.store(true, Ordering::SeqCst),
            // It is being undone already, for whatever reason: what was asked for is what happens.
            Some(m) if m.stage() == Kept => {}
            Some(m) if m.fences() => return Err(Error::conflict("It is too late to cancel: the machine has been handed over")),
            _ => return Err(Error::conflict("This machine is not being moved")),
        }
        Ok(())
    }

    /// Accepts, for a machine that is being moved while it runs, that it is stopped for up to `ms`. What was copied is kept.
    pub fn allow_pause(&self, id: u32, ms: u64) -> Result<()> {
        if !SENSIBLE.contains(&ms) {
            return Err(Error::bad(format!("The longest pause goes from {} to {} ms", SENSIBLE.start(), SENSIBLE.end())));
        }
        let e = self.entry(id)?;
        let moving = e.moving.lock().unwrap();
        let Some(m) = moving.as_ref().filter(|m| m.stage() == Copying && m.record().resume) else {
            return Err(Error::conflict(match &*moving {
                Some(m) if m.fences() => "It is too late to choose for how long it may be stopped",
                _ => "This machine is not being moved while it runs",
            }));
        };
        let longest = *m.longest.lock().unwrap();
        if ms as f64 <= longest {
            return Err(Error::conflict(format!("It may be stopped for {longest:.0} ms already")));
        }
        *m.accepted.lock().unwrap() = Some(ms as f64);
        *m.need.lock().unwrap() = Need::default();
        Ok(())
    }

    /// The machine stays at the source. It can be repeated until it works. Needs `turn`.
    async fn keep(&self, m: &Arc<Move>) -> anyhow::Result<()> {
        let e = self.entry(m.record().vm.id).map_err(plain)?;
        if m.stage() != Kept {
            let marked = self.mark(m, |r| r.stage = Kept);
            // If the disk may say that it was handed over, it has to be corrected before going on.
            if matches!(m.stage(), Promised | HandedOver) || m.handing.load(Ordering::SeqCst) {
                marked?;
            } else if marked.is_err() {
                // The record on disk says `Copying`, which leads here too.
                m.record.lock().unwrap().stage = Kept;
            }
        }
        if m.record().hooked {
            match e.runtime().filter(|_| m.record().stale) {
                // Its disks are closed since it was handed over: it writes nothing more.
                Some(rt) => self.power_off(&e, &rt).await.map_err(plain)?,
                None => self.unhook(&e, m).await?,
            }
            m.waits.store(false, Ordering::SeqCst);
            m.record.lock().unwrap().hooked = false;
            let _ = self.mark(m, |_| ());
        }
        kill_stray_helper(&self.vm_dir(e.vm().id));
        self.unfence(m);
        Ok(())
    }

    /// The machine stays at the source, but it may have run at the target with the same disks.
    async fn keep_stale(&self, m: &Arc<Move>) -> anyhow::Result<()> {
        self.mark(m, |r| (r.stage, r.stale) = (Kept, true))?;
        self.keep(m).await
    }

    /// Leaves the running machine without any trace of the move.
    async fn unhook(&self, e: &Entry, m: &Move) -> anyhow::Result<()> {
        let r = m.record();
        let gone = || e.runtime().is_none_or(|rt| self.probe(rt.pid).is_none());
        let run = async |cmd: &str, args: Value| e.qmp(cmd, Some(args).filter(|a| !a.is_null())).await.map_err(plain);
        let began = Instant::now();
        let step = Mutex::new("answer");
        let work = async {
            let deadline = began + Duration::from_secs(20);
            let wait = async || {
                ensure!(Instant::now() < deadline, "In {} s QEMU did not {}", began.elapsed().as_secs(), step.lock().unwrap());
                tokio::time::sleep(Duration::from_millis(10)).await;
                anyhow::Ok(())
            };
            // It answers at once, or it is not worth waiting for the rest.
            run("query-status", Value::Null).await?;
            let jobs = run("query-jobs", Value::Null).await?;
            let copies: Vec<_> = jobs.as_array().into_iter().flatten().map(|j| &j["id"]).filter(|i| i.as_str().is_some_and(|i| i.starts_with("mirror"))).collect();
            let halted = if r.resume && copies.len() > 1 && is_fragile(&run("query-version", Value::Null).await?) {
                let since = Instant::now();
                // It waits for what is on its way, which may never arrive.
                let mut stop = std::pin::pin!(run("stop", Value::Null));
                tokio::select! {
                    r = &mut stop => { r?; }
                    () = tokio::time::sleep(Duration::from_millis(20)) => {
                        m.cut();
                        stop.await?;
                    }
                }
                // One that failed may wait where it does not let the others end.
                for id in copies {
                    let _ = run("block-job-resume", json!({ "device": id })).await;
                }
                Some(since)
            } else {
                None
            };
            m.cut();
            // RULE: this node keeps it, so the other one never runs it. It does not wait stopped until QEMU has ended with the rest.
            let mut asked = began;
            let mut go_on_meanwhile = async || {
                if !r.resume || halted.is_some() || began.elapsed() < STUCK || asked.elapsed() < Duration::from_millis(500) {
                    return anyhow::Ok(());
                }
                asked = Instant::now();
                let status = run("query-status", Value::Null).await?["status"].take();
                if !matches!(status.as_str(), Some("paused" | "postmigrate" | "finish-migrate")) {
                    return Ok(());
                }
                // It let go of its disks. What is wrong with them is said at the end.
                if status != "paused" && (r.stays && self.take_back(e).await.is_err() || self.look_at_heads(e, m).await.is_err()) {
                    return Ok(());
                }
                match run("cont", Value::Null).await {
                    Ok(_) => {
                        *m.halted.lock().unwrap() = Some(began.elapsed());
                        println!("Machine {} goes on, although QEMU did not {} yet", r.vm.id, step.lock().unwrap());
                    }
                    Err(why) => eprintln!("Machine {} does not go on yet: {why:#}", r.vm.id),
                }
                Ok(())
            };
            *step.lock().unwrap() = "stop sending its memory";
            loop {
                let s = run("query-migrate", Value::Null).await?;
                let ended = matches!(s["status"].as_str(), None | Some("none" | "completed" | "failed" | "cancelled"));
                #[cfg(test)]
                let ended = ended && !tests::is_stuck(&self.data, "memory");
                if ended {
                    break;
                }
                let _ = run("migrate_cancel", Value::Null).await;
                go_on_meanwhile().await?;
                wait().await?;
            }
            *step.lock().unwrap() = "leave the copy of its disks";
            loop {
                let jobs = run("query-jobs", Value::Null).await?;
                let ours: Vec<_> = jobs.as_array().into_iter().flatten().filter(|j| j["id"].as_str().is_some_and(|i| i.starts_with("mirror"))).collect();
                let ended = ours.is_empty();
                #[cfg(test)]
                let ended = ended && !tests::is_stuck(&self.data, "disks");
                if ended {
                    break;
                }
                for j in ours {
                    let _ = if j["status"] == "concluded" { run("job-dismiss", json!({ "id": j["id"] })).await } else {
                        run("block-job-cancel", json!({ "device": j["id"], "force": true })).await
                    };
                }
                go_on_meanwhile().await?;
                wait().await?;
            }
            for i in 0..r.vm.disks.len() {
                // An error here means that it is not there.
                let _ = run("blockdev-del", json!({ "node-name": format!("moved{i}") })).await;
            }
            e.unbrake().await?;
            let off = |c: &str| json!({ "capability": c, "state": false });
            run("migrate-set-capabilities", json!({ "capabilities": [off("pause-before-switchover"), off("auto-converge")] })).await?;
            // What a QEMU that was never moved has.
            let mut usual = json!({ "max-bandwidth": 128 << 20, "downtime-limit": 300, "cpu-throttle-initial": 20, "cpu-throttle-increment": 10 });
            if exact(&self.data, e).await? {
                usual["avail-switchover-bandwidth"] = json!(0);
            }
            run("migrate-set-parameters", usual).await?;
            let (mut looked, mut had) = (false, !r.stays);
            *step.lock().unwrap() = "make it go on";
            loop {
                let status = run("query-status", Value::Null).await?["status"].take();
                let status = status.as_str().unwrap_or_default();
                if !had && matches!(status, "postmigrate" | "finish-migrate") {
                    // The other node may have taken some of its disks, or all, before it gave the machine back.
                    if let Err(why) = self.take_back(e).await {
                        m.waits.store(true, Ordering::SeqCst);
                        bail!("The machine is stopped here, with all its memory, because its disks cannot be taken back from the other node: {}. It is tried again every few seconds, and the machine goes on by itself where it was", why.message.trim_end_matches('.'));
                    }
                    had = true;
                }
                match status {
                    s @ ("paused" | "postmigrate" | "finish-migrate") if r.resume => {
                        if s != "paused" && !looked {
                            looked = true;
                            self.look_at_heads(e, m).await?;
                        }
                        if run("cont", Value::Null).await.is_err() {
                            e.require_drivers().await.map_err(plain)?;
                            // It stays paused, and its page says why.
                            if e.failed_drive().await.map_err(plain)?.is_some() {
                                if let Some(t) = halted {
                                    *m.halted.lock().unwrap() = Some(t.elapsed());
                                }
                                return Ok(());
                            }
                        }
                    }
                    "finish-migrate" => {}
                    _ => {
                        if let Some(t) = halted {
                            *m.halted.lock().unwrap() = Some(t.elapsed());
                        }
                        return Ok(());
                    }
                }
                wait().await?;
            }
        };
        match work.await {
            // Switched off: there is nothing to undo.
            Err(_) if gone() => Ok(()),
            Err(e) => {
                let answers = tokio::time::timeout(ANSWER, run("query-status", Value::Null)).await;
                if let Ok(Ok(v)) = &answers {
                    *m.silent.lock().unwrap() = None;
                    // Whoever reads it has to know which of the two it is.
                    let how = match v["status"].as_str() {
                        Some("running") => "The machine runs meanwhile",
                        _ if r.resume => "The machine is stopped meanwhile, with all its memory",
                        _ => "The machine is as it was, stopped",
                    };
                    return Err(e.context(how));
                }
                if gone() {
                    *m.silent.lock().unwrap() = None;
                    return Err(e);
                }
                // One that says nothing can be waiting for a network or a drive, and go on by itself: nobody is told that it is dead.
                let since = *m.silent.lock().unwrap().get_or_insert(began);
                bail!("QEMU has not answered for {} s, and the machine may be stopped meanwhile. It is asked again every few seconds. When it answers, the move is undone, the machine goes on and this notice goes away. Its disks are here, and whole", since.elapsed().as_secs())
            }
            r => {
                *m.silent.lock().unwrap() = None;
                r
            }
        }
    }

    /// Its QEMU let go of the disks, and one that it cannot open again it loses for good. Whoever cannot be read is
    /// waited for, with the machine stopped and all its memory. Without saying what it is, anything can be read as `raw`.
    async fn look_at_heads(&self, e: &Entry, m: &Move) -> anyhow::Result<()> {
        let vm = e.vm();
        for (i, path) in self.disk_files(&vm).map_err(plain)?.iter().enumerate() {
            let args = ["info".as_ref(), "-U".as_ref(), "-f".as_ref(), "qcow2".as_ref(), "--backing-chain".as_ref(), "--output=json".as_ref(), path.as_os_str()];
            let read = tokio::time::timeout(Duration::from_secs(20), qemu::img(&self.tools, args)).await.unwrap_or_else(|_| Err(anyhow::anyhow!("it does not answer")));
            if let Err(why) = read {
                m.waits.store(true, Ordering::SeqCst);
                bail!("The machine is stopped here, with all its memory, because disk {} cannot be read: {why:#}. Repair its drive: it is looked at every few seconds, and the machine goes on by itself where it was, or at once with \"Go on here\". It can wait for as long as this node is on, and meanwhile it answers nobody. If it is stopped by force, what was only in its memory is lost", vm.number(i));
            }
        }
        m.waits.store(false, Ordering::SeqCst);
        Ok(())
    }

    /// Whether that node has a machine with this identity, if it says so.
    pub(super) async fn is_at(&self, peer: &Peer, identity: &str) -> Option<bool> {
        let ask = async { self.nodes.connect(peer).await.ok()?.try_ask(&Ask::Has { identity: identity.into() }, ANSWER).await.ok()?.ok()?.as_bool() };
        tokio::time::timeout(ANSWER, ask).await.ok()?
    }

    pub(super) async fn held_there(&self, peer: &Peer, location: &str, look: Option<String>) -> anyhow::Result<storage::HeldThere> {
        let limit = Duration::from_secs(10);
        let mut link = tokio::time::timeout(limit, self.nodes.connect(peer)).await.context("it does not answer")??;
        Ok(serde_json::from_value(link.ask(&Ask::Locks { location: location.into(), look }, limit).await?)?)
    }

    pub(super) async fn locked_there(&self, peer: &Peer, location: &str, files: &[String]) -> anyhow::Result<Option<bool>> {
        let limit = Duration::from_secs(10);
        let mut link = tokio::time::timeout(limit, self.nodes.connect(peer)).await.context("it does not answer")??;
        Ok(serde_json::from_value(link.ask(&Ask::Locked { location: location.into(), files: files.to_vec() }, limit).await?)?)
    }

    async fn ask_node(&self, node: &str, q: Ask) -> anyhow::Result<Value> {
        let mut link = self.nodes.connect(&self.nodes.peer(node).map_err(plain)?).await?;
        link.ask(&q, Duration::from_secs(30)).await
    }

    /// Takes the move as far as it can go now, asking the target if necessary.
    async fn settle(&self, m: &Arc<Move>) -> anyhow::Result<Outcome> {
        let _turn = m.turn.lock().await;
        let mut r = m.record();
        if r.stage == Promised {
            match self.ask_node(&r.node, Ask::Back { id: r.id.clone() }).await?.as_str() {
                Some("refused") => {
                    self.keep(m).await?;
                    return Ok(Outcome::Back("The migration was interrupted".into()));
                }
                Some("stale") => {
                    self.keep_stale(m).await?;
                    return Ok(Outcome::Back(STALE.into()));
                }
                Some("owned") => self.mark(m, |r| r.stage = HandedOver)?,
                Some("unsure") => return Ok(Outcome::Unknown("Both nodes went down just when the machine changed places, and it may have run on the other one for a moment. If it stays here, what it did there in that moment is lost".into())),
                _ => return Ok(Outcome::Unknown("The other node knows nothing about this migration".into())),
            }
            r = m.record();
        }
        match r.stage {
            Copying => {
                self.keep(m).await?;
                Ok(Outcome::Back("The migration was interrupted".into()))
            }
            Kept => {
                if r.hooked {
                    self.keep(m).await?;
                }
                let v = self.ask_node(&r.node, Ask::Abort { id: r.id.clone() }).await?;
                ensure!(v != "started", "The machine has ALSO been started on {}: stop one of the two, their data has diverged", self.nodes.name(&r.node));
                self.drop_move(m)?;
                Ok(Outcome::Back("The migration was undone".into()))
            }
            HandedOver => match self.ask_node(&r.node, Ask::Go { id: r.id.clone() }).await?.as_str() {
                Some("started") => {
                    self.mark(m, |r| r.stage = Moved)?;
                    reached(&self.data, "source moved").await;
                    if r.live {
                        *m.fate.lock().unwrap() = self.fate(&r).await;
                    }
                    self.clear_out(m).await?;
                    Ok(Outcome::Done)
                }
                Some("refused") => {
                    self.keep(m).await?;
                    // Asked once it goes on here.
                    let why = if r.live { self.fate(&r).await } else { None };
                    Ok(Outcome::Back(format!("The other node could not start the machine{}", why.map(|w| format!(": {w}")).unwrap_or_default())))
                }
                Some("stale") => {
                    self.keep_stale(m).await?;
                    Ok(Outcome::Back(STALE.into()))
                }
                Some("off") => Ok(Outcome::Unknown("The machine is on the other node, but it is not running there".into())),
                _ => Ok(Outcome::Unknown("The other node knows nothing about this migration".into())),
            },
            Moved | Gone => self.clear_out(m).await.map(|()| Outcome::Done),
            _ => bail!("not ours to decide"),
        }
    }

    /// Asked once: it is only to tell it, and the machine is there in any case.
    async fn fate(&self, r: &Record) -> Option<String> {
        let ask = async {
            let mut link = self.nodes.connect(&self.nodes.peer(&r.node).ok()?).await.ok()?;
            // An earlier one would close the connection.
            if !link.knows(FATE).await {
                return None;
            }
            serde_json::from_value(link.ask(&Ask::Fate { id: r.id.clone() }, ANSWER).await.ok()?).ok()?
        };
        tokio::time::timeout(ANSWER, ask).await.ok()?
    }

    /// How a move that ended is told, with what there is to know of its rules.
    fn moved_and_told(&self, m: &Move, more: &str) -> Result<String> {
        let r = m.record();
        let (name, rules) = (self.nodes.name(&r.node), after(&r.told));
        match &*m.fate.lock().unwrap() {
            Some(why) => Err(Error::conflict(format!("It moved, but it is off at {name}: {}{rules}", why.trim_end_matches('.')))),
            None => Ok(format!("Now on {name}{more}{rules}")),
        }
    }

    /// The target runs the machine: only now are our disks deleted.
    async fn clear_out(&self, m: &Arc<Move>) -> anyhow::Result<()> {
        let r = m.record();
        let (id, trash) = (r.vm.id, trash(&self.data, &r.id));
        if m.stage() == Moved {
            // If it was taken out and could not be recorded, whatever has its number is another one.
            let taken = trash.exists();
            if !taken {
                self.keep_later(&r.vm)?;
            }
            self.actions_leave(&r.vm);
            if !taken && let Ok(e) = self.entry(id) {
                self.has_left(id, &r.node);
                if let Some(rt) = e.runtime() {
                    self.power_off(&e, &rt).await.map_err(plain)?;
                }
                self.vms.write().unwrap().remove(&id);
            }
            // Out of the way in one step, because the id may be used again.
            if !taken && self.vm_dir(id).exists() {
                self.release_id(id).await.map_err(plain)?;
                if r.rules.is_some() {
                    self.leave_rules(&r.vm);
                }
                // Read from disk: a previous attempt may have taken it off the list already.
                if let Ok(b) = std::fs::read(self.vm_dir(id).join("config.json")) {
                    self.part_with(&r, &serde_json::from_slice(&b)?)?;
                }
                std::fs::rename(self.vm_dir(id), &trash)?;
            }
            self.mark(m, |r| r.stage = Gone)?;
            reached(&self.data, "source gone").await;
        }
        remove_dir(&trash)?;
        self.clean_leftovers().await;
        // The machine is already where it must be: the rest can wait for the next round.
        let Ok(peer) = self.nodes.peer(&r.node) else { return Ok(()) };
        if let Err(e) = self.actions_follow(&r.vm, &peer).await {
            eprintln!("The scheduled actions of machine {id} are still to be sent: {e:#}");
            return Ok(());
        }
        if self.ask_node(&r.node, Ask::Forget { id: r.id.clone() }).await.is_ok() {
            self.drop_move(m)?;
        }
        Ok(())
    }

    /// Finishes or undoes the moves that nobody is taking care of, for example those that a
    /// server left halfway.
    pub async fn follow_moves(self: Arc<Self>, tasks: Arc<Tasks>) {
        self.adopt().await;
        loop {
            for m in self.all_moves() {
                let Some(_active) = Active::new(&m) else { continue };
                let (r, before) = (m.record(), m.stage());
                let result = match before {
                    Owned => {
                        let _turn = m.turn.lock().await;
                        // The source may have asked while we waited.
                        let done = if m.stage() == Owned { self.take_over(&m, false, false).await } else { Ok("") };
                        if matches!(done, Ok("started")) {
                            self.log_arrival(&m, &tasks);
                        }
                        done.map(|_| None)
                    }
                    Arriving => { let _turn = m.turn.lock().await; self.discard(&m, false).await.map(|()| None) }
                    Armed | Received | Started | Refused => continue,
                    _ => self.settle(&m).await.map(Some),
                };
                let done = match result {
                    Ok(Some(Outcome::Unknown(why))) => { m.note(why); None }
                    Err(e) => { m.note(format!("{e:#}")); None }
                    Ok(Some(Outcome::Done)) if matches!(before, Promised | HandedOver) => Some(self.moved_and_told(&m, "")),
                    Ok(Some(Outcome::Back(why))) if before != Kept => Some(Err(Error::conflict(format!("{why}. The machine stays on this node")))),
                    _ => None,
                };
                if let Some(done) = done {
                    tasks.spawn("settle migration", Some(r.vm.id), "oxhive", async move { done });
                }
            }
            tokio::time::sleep(RETRY).await;
        }
    }

    /// A person decides because the other node does not answer: the machine stays on this one, or
    /// this copy is given up. If the other node answers after all, what it says counts.
    pub async fn decide(self: &Arc<Self>, id: &str, here: bool) -> Result<String> {
        let m = self.find_move(id).ok_or_else(|| Error::not_found("That migration is already settled"))?;
        // It is taken care of from time to time too, and asking the other node lasts a moment.
        let free = async {
            loop {
                match Active::new(&m) {
                    Some(a) => return a,
                    None => tokio::time::sleep(Duration::from_millis(50)).await,
                }
            }
        };
        let _active = tokio::time::timeout(Duration::from_secs(10), free).await.map_err(|_| Error::conflict("The migration is still under way"))?;
        if matches!(m.stage(), Promised | HandedOver) {
            match self.settle(&m).await {
                Ok(Outcome::Done) => return Ok("The other node answered: the machine runs there".into()),
                Ok(Outcome::Back(why)) => return Ok(format!("{why}. The machine stays on this node")),
                _ => {}
            }
        }
        let _turn = m.turn.lock().await;
        let r = m.record();
        match (r.stage, here) {
            (Promised | HandedOver, true) if r.stays => {
                self.keep_replicated(&self.entry(r.vm.id)?.vm()).await?;
                self.keep_stale(&m).await?;
                return Ok("The machine stays on this node, switched off: it may have run on the other one, and its disks are the same".into());
            }
            (Promised | HandedOver, true) => self.keep(&m).await?,
            (Kept, true) if r.hooked => self.keep(&m).await?,
            (Promised | HandedOver, false) => {
                self.mark(&m, |r| r.stage = Moved)?;
                self.clear_out(&m).await?;
            }
            (Armed | Received | Owned, true) => {
                if r.stage == Armed && !self.is_complete(&m).await? {
                    return Err(Error::conflict("The machine did not arrive complete: it can only go on at the other node"));
                }
                if r.stage != Owned {
                    self.accept(&m)?;
                    self.sync_seal(&r.id);
                }
                if self.take_over(&m, false, false).await? != "started" {
                    self.mark(&m, |r| r.stage = Started)?;
                }
                self.unfence(&m);
            }
            (Owned, false) if m.untouched.load(Ordering::SeqCst) => {
                // It never ran, and the source has its memory.
                if let Ok(e) = self.entry(r.vm.id)
                    && let Some(rt) = e.runtime()
                {
                    self.end_at_once(&e, &rt).await?;
                }
                m.unrun.store(true, Ordering::SeqCst);
                let done = self.discard(&m, true).await;
                m.unrun.store(false, Ordering::SeqCst);
                done?;
            }
            (Armed | Received | Owned, false) => self.discard(&m, true).await?,
            (Refused, _) if r.doubtful == Some(true) => {
                let e = self.entry(r.vm.id)?;
                let _op = self.turn_of(&e).await?;
                if e.runtime().is_some() {
                    return Err(Error::conflict("The machine is running here"));
                }
                if here {
                    self.mark(&m, |r| r.doubtful = Some(false))?;
                    self.unfence(&m);
                } else {
                    self.release_id(r.vm.id).await?;
                    write_durable(&self.vm_dir(r.vm.id).join(MARK), r.id.as_bytes())?;
                    self.mark(&m, |r| r.doubtful = Some(false))?;
                    self.vms.write().unwrap().remove(&r.vm.id);
                    self.part_with(&r, &e.vm())?;
                    self.discard(&m, true).await?;
                }
            }
            (Started, _) if self.unconfirmed(&m) => if here { self.unfence(&m) } else { self.discard(&m, true).await? },
            _ => return Err(Error::conflict("There is nothing to decide about this migration")),
        }
        Ok(match here {
            true => "The machine stays on this node",
            false if r.stays => "The machine is no longer on this node, and its disks were not touched",
            false => "The copy on this node was deleted",
        }.into())
    }

    // ---- Target ----

    /// Serves paired nodes that move machines here.
    pub async fn serve_nodes(self: Arc<Self>, listener: tokio::net::TcpListener, tasks: Arc<Tasks>) -> anyhow::Result<()> {
        let this = self.clone();
        self.nodes.serve(listener, move |peer, link| this.clone().attend(peer, link, tasks.clone())).await
    }

    async fn attend(self: Arc<Self>, peer: Peer, mut link: Link, tasks: Arc<Tasks>) {
        let mut mine: Option<Arc<Move>> = None;
        let mut last = false;
        while let Ok(Ok(q)) = tokio::time::timeout(SILENCE.max(if last { SWITCH } else { SILENCE }), link.receive::<Ask>()).await {
            #[cfg(test)]
            if tests::too_new(&self.data, &q) {
                break;
            }
            // It was looked at when it called, and the connection may be open since long before. With a move under way it cannot be taken away.
            if self.nodes.peer(&peer.fingerprint).is_err() {
                break;
            }
            let known = |id: &str| self.find_move(id).filter(|m| m.record().node == peer.fingerprint);
            let answer = match q {
                #[cfg(test)]
                Ask::Knows if tests::is_old(&self.data) => Ok(json!([PORTS])),
                Ask::Knows => Ok(json!([PORTS, ACTIONS, FATE, REOPEN, HAND, SETTLE, LIMITS, GIVES, ROOTED, NESTED, LEVELS])),
                // As if it did not answer: "unknown" would mean that it is settled.
                Ask::Stream { ref id, .. } | Ask::Go { ref id } | Ask::Run { ref id } | Ask::Back { ref id } | Ask::Abort { ref id } | Ask::Forget { ref id } if self.is_lost(id) => {
                    Err(anyhow::anyhow!("The record of that migration cannot be read on the other node: a person has to look at it there"))
                }
                Ask::Actions { parcel } => {
                    let here = parcel.take && self.all_moves().iter().any(|m| { let r = m.record(); r.node == peer.fingerprint && r.stage == Started && parcel.is_of(&r.vm) });
                    self.receive_actions(&parcel, here).map(|v| json!(v)).map_err(plain)
                }
                Ask::Reopen { offer } => Ok(json!(self.reopening(&offer).await)),
                Ask::Hand { offer } => Ok(json!(self.handing_ms(&offer).await)),
                Ask::Settle { location } => Ok(json!(self.settling(location).await)),
                Ask::RehearseOf { id } => match known(&id) {
                    Some(m) => { let vm = m.record().vm; self.rehearse_replicated(&vm).await.map(|()| Value::Null).map_err(plain) }
                    None => Err(anyhow::anyhow!("There is no such migration here")),
                },
                Ask::Took { id } => Ok(json!(known(&id).and_then(|m| *m.took.lock().unwrap()))),
                // Not knowing the containers is not that it is not here.
                Ask::Has { identity } => Ok(json!(if self.owners().has(&identity) { Some(true) } else { self.box_macs().map(|_| false) })),
                Ask::Fate { id } if known(&id).is_some_and(|m| m.stage() == Refused) => Ok(json!(known(&id).and_then(|m| m.fate.lock().unwrap().clone()))),
                Ask::Fate { id } => Ok(json!(known(&id).and_then(|m| self.entry(m.record().vm.id).ok()).filter(|e| e.runtime().is_none()).and_then(|e| e.lost.lock().unwrap().clone()))),
                Ask::Check { offer } => Ok(json!(self.objections(&offer).await)),
                Ask::Rules { rules } => match Luggage::read(&rules) {
                    Some(l) => self.takes(&l).await.map(|l| json!(l)),
                    // They are of a later version.
                    None => Ok(Value::Null),
                },
                Ask::Tags => Ok(json!(self.is_kin(&peer.name).await)),
                // Which ones there are is not for a node of somebody else.
                Ask::Groups { names } => Ok(json!(if self.is_kin(&peer.name).await { (true, self.groups_lacking(names).await) } else { (false, BTreeSet::new()) })),
                Ask::People { id, identity, has, tags, those } => Ok(json!(self.who_would_lose(&peer.name, id, &identity, &has, tags.as_ref(), &those).await)),
                Ask::Names { names } => self.hear_names(&peer, names).await.map(|()| Value::Null),
                Ask::Tpm => Ok(Value::Null),
                Ask::Nfs => Ok(json!(self.name_on_nfs())),
                Ask::Locks { location, look } => Ok(json!(self.held_here(&location, look).await)),
                Ask::Locked { location, files } => Ok(json!(self.locked_here(&location, files).await)),
                Ask::Prepare { id, offer, vars, tpm } => {
                    let (mut bytes, mut keys) = (vec![0; vars.min(MAX_VARS) as usize], vec![0; tpm.min(tpm::LARGEST) as usize]);
                    let read = async {
                        link.0.read_exact(&mut bytes).await?;
                        link.0.read_exact(&mut keys).await
                    };
                    if !matches!(tokio::time::timeout(SILENCE, read).await, Ok(Ok(_))) || mine.is_some() {
                        break;
                    }
                    // The answer goes with the first ping. The move is known from its first
                    // moment, so if this fails halfway it is discarded below all the same.
                    match self.arrive(&peer, id, offer, bytes, keys, &mut mine).await {
                        Ok(()) => continue,
                        Err(e) => {
                            let _ = link.receive::<Ask>().await;
                            let _ = link.reply(Err(format!("On the other node: {e:#}"))).await;
                            break;
                        }
                    }
                }
                Ask::Stream { id, what } => {
                    let arrival = known(&id).filter(|m| m.stage() == Arriving).and_then(|m| m.arrival());
                    let address = arrival.as_ref().map(|a| match what { What::Disk(_) => &a.disks, What::Memory => &a.memory });
                    match address {
                        Some(a) => match dial(a).await {
                            Ok(s) => {
                                if link.reply(Ok(Value::Null)).await.is_ok() {
                                    join(link.0, s).await;
                                }
                                return;
                            }
                            Err(e) => Err(e),
                        },
                        None => Err(anyhow::anyhow!("There is no such migration here")),
                    }
                }
                Ask::Run { id } => match known(&id) {
                    Some(m) => {
                        let _turn = m.turn.lock().await;
                        self.go(&m, true).await.map(|r| json!(r))
                    }
                    None => Ok(json!("unknown")),
                },
                Ask::Back { id } => match known(&id) {
                    Some(m) => {
                        let _turn = m.turn.lock().await;
                        match m.stage() {
                            Owned | Started => Ok(json!("owned")),
                            Armed | Received if self.did(&m).is_ok_and(|d| pact::on_back(d, m.record().stays) == Act::Unknown) => Ok(json!("unsure")),
                            // Remembered, because a `Run` may still be on its way.
                            _ => self.discard(&m, true).await.map(|()| json!(refusal(&m))),
                        }
                    }
                    None => Ok(json!("unknown")),
                },
                Ask::Go { id } => match known(&id) {
                    Some(m) => {
                        let _turn = m.turn.lock().await;
                        let before = m.stage();
                        let r = self.go(&m, false).await;
                        if r.as_ref().is_ok_and(|r| *r == "started") && before != Started {
                            self.log_arrival(&m, &tasks);
                        }
                        r.map(|r| json!(r))
                    }
                    None => Ok(json!("unknown")),
                },
                Ask::Abort { id } => match known(&id) {
                    Some(m) => {
                        let _turn = m.turn.lock().await;
                        match m.stage() {
                            // The source only says this now if a person decided so there.
                            Owned | Started if self.can_yield(&m) => self.discard(&m, false).await.map(|()| json!("refused")),
                            Owned | Started => Ok(json!("started")),
                            _ => self.discard(&m, false).await.map(|()| json!("refused")),
                        }
                    }
                    None => Ok(json!("refused")),
                },
                Ask::Forget { id } => match known(&id).filter(|m| matches!(m.stage(), Started | Refused)) {
                    Some(m) => {
                        let _turn = m.turn.lock().await;
                        if m.stage() == Refused { self.discard(&m, false).await } else { self.drop_move(&m) }.map(|()| Value::Null)
                    }
                    None => Ok(Value::Null),
                },
                q => match mine.as_ref().and_then(|m| Some((m.clone(), m.arrival()?))) {
                    Some((m, a)) => {
                        last |= matches!(q, Ask::Flush { .. });
                        match self.advance(&m, &a, q).await {
                            Ok(()) => Ok(Value::Null),
                            Err(e) => Err(self.why_not(&m, &a, e).await),
                        }
                    }
                    None => Err(anyhow::anyhow!("There is no migration on this connection")),
                },
            };
            if link.reply(answer.map_err(|e| format!("{e:#}"))).await.is_err() {
                break;
            }
        }
        // Without the source, a copy that is not complete is worth nothing.
        if let Some(m) = mine {
            reached(&self.data, "target hung up").await;
            let _turn = m.turn.lock().await;
            let armed = m.stage() == Armed;
            // Once armed, the source may ask what became of it.
            if (armed || m.stage() == Arriving)
                && let Err(e) = self.discard(&m, armed).await
            {
                eprintln!("Warning: machine {} that was arriving: {e:#}", m.record().vm.id);
            }
        }
    }

    /// Whoever records that the machine started here says so, once.
    fn log_arrival(self: &Arc<Self>, m: &Move, tasks: &Arc<Tasks>) {
        let (this, r) = (self.clone(), m.record());
        tasks.spawn("receive machine", Some(r.vm.id), "oxhive", async move {
            let from = this.nodes.name(&r.node);
            let mut all = this.arrived_with(&from, r.rules.as_ref()).await;
            all.extend(this.tags_said(r.vm.id));
            all.extend(this.groups_said(r.vm.id).await);
            Ok(format!("From {from}{}", after(&all)))
        });
    }

    async fn arrive(self: &Arc<Self>, peer: &Peer, id: String, offer: Offer, vars: Vec<u8>, keys: Vec<u8>, mine: &mut Option<Arc<Move>>) -> anyhow::Result<()> {
        // It becomes the name of a file.
        ensure!(id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()) && self.find_move(&id).is_none(), "invalid migration");
        let guard = self.create.lock().await;
        let no = self.objections(&offer).await;
        ensure!(no.is_empty(), no.join(". "));
        let (mut vm, dir) = (offer.vm.clone(), self.vm_dir(offer.vm.id));
        #[cfg(test)]
        if tests::is_old(&self.data) {
            vm.take_later();
        }
        let recalled = !offer.says_all && self.recall_later(&mut vm);
        let live = offer.live.clone();
        let m = Move::new(Record {
            id: id.clone(), node: peer.fingerprint.clone(), stage: Arriving, vm: vm.clone(),
            live: live.is_some(), resume: live.as_ref().is_some_and(|l| l.running), hooked: false, runtime: None, boot: None, stays: offer.stays.is_some(), stale: false,
            marked: true, doubtful: None, recalled, rules: offer.rules.clone(), told: vec![],
        });
        // Nobody else takes care of it while its connection lives.
        m.active.store(true, Ordering::SeqCst);
        let _turn = m.turn.lock().await;
        self.mark(&m, |_| ())?;
        self.moves.lock().unwrap().insert(id, m.clone());
        *mine = Some(m.clone());
        let (at, name) = (dir.clone(), m.record().id);
        blocking(move || make_arrival(&at, &name)).await?;
        self.begin_number(vm.id).await.map_err(plain)?;
        drop(guard);
        reached(&self.data, "target arriving").await;
        m.phase("receiving", 0, 0);

        // They do nothing until it is here, and then they are what counts from the first moment.
        if let Some(l) = offer.rules.as_ref().and_then(Luggage::read) {
            self.unpack(&vm, &l.own).map_err(plain)?;
            let kin = self.is_kin(&peer.name).await;
            self.take_tags_of(&vm, &peer.name, l.tags.as_ref(), kin, false).await;
            self.take_groups(&vm, &peer.name, l.groups.as_ref(), if kin { Trust::Kin } else { Trust::Apart });
        }
        let mut images = vec![];
        if offer.stays.is_some() {
            vm.disks = self.places_here(&offer).await.map_err(plain)?;
            self.mark(&m, |r| r.vm.disks = vm.disks.clone())?;
            if !offer.doubtful.is_empty() {
                write_atomic(&dir.join(super::failed::FILE), &serde_json::to_vec(&super::failed::Failed::of_doubt(offer.doubtful.clone()))?)?;
            }
            if live.is_some() {
                self.follow_replicated(&vm, &m.record().id).await.map_err(plain)?;
            }
        }
        for (i, size) in offer.disks.iter().enumerate().filter(|_| offer.stays.is_none()) {
            // Wherever they were. It waits if a file with that name is being cleaned.
            let new = self.allot(&dir, vm.number(i), &vm.settings.name, size.div_ceil(1 << 30), offer.location.as_deref(), false).await.map_err(plain)?;
            vm.disks[i].place = new.place.clone();
            self.mark(&m, |r| r.vm.disks[i].place = new.place.clone())?;
            self.create_image(&new.path, Some(*size), None, None).await.map_err(plain)?;
            if live.is_some() {
                self.open_one(&new.path).await.map_err(plain)?;
            }
            images.push(new.path.clone());
        }
        if !vars.is_empty() {
            write_atomic(&qemu::vars_path(&dir), &vars)?;
        }
        // The same disc as at the source: it only depends on the machine.
        if let Some(g) = &vm.guest {
            write_atomic(&qemu::seed_path(&dir), &g.disc_with(&vm, crate::arm::programs))?;
        }
        if !keys.is_empty() {
            tpm::write(&dir, &keys)?;
            if vm.settings.tpm {
                // Before anything is copied, and not when the source has nothing any more.
                let swtpm = self.tools.swtpm.as_ref().context(tpm::MISSING)?;
                tpm::check(swtpm, &dir, self.tools.confine).await?;
            }
            self.sync_tpm(&dir)?;
        }
        let memory = local_address(&dir, "incoming.sock")?;
        let (entry, helper, disks) = if let Some(live) = &live {
            let entry = self.await_memory(&m, &vm, &dir, live).await?;
            let address = if offer.stays.is_some() {
                self.wait_for_disks(&entry).await?;
                nbd::Address::Tcp(0)
            } else {
            let nodes: Vec<_> = entry.block_devices(vm.disks.len()).await.map_err(plain)?.into_iter().map(|d| d.node).collect();
            let address = share_address(&dir)?;
            for (cmd, args) in share_commands(&address, &nodes, true) {
                entry.qmp(cmd, Some(args)).await.map_err(plain)?;
            }
            address
            };
            entry.qmp("migrate-incoming", Some(json!({ "uri": migration_uri(&memory) }))).await.map_err(plain)?;
            (entry, None, address)
        } else if offer.stays.is_some() {
            // Nobody opens them until somebody starts it.
            (Entry::new(vm, None), None, nbd::Address::Tcp(0))
        } else {
            let mut drives = vec![];
            for (i, path) in images.iter().enumerate() {
                drives.push(self.drive(vm.number(i), path.clone()).await.map_err(plain)?);
            }
            let (helper, address) = self.helper(&dir, &drives, true).await?;
            (Entry::new(vm, None), Some(helper), address)
        };
        *entry.failed.lock().unwrap() = super::failed::read(&dir);
        *m.arrival.lock().unwrap() = Some(Arc::new(Arrival { entry, helper: tokio::sync::Mutex::new(helper), disks, memory, tpm: Mutex::new(Some(keys).filter(|k| !k.is_empty())) }));
        Ok(())
    }

    /// QEMU with the same machine as at the source, waiting for its memory. It does not start by itself.
    async fn await_memory(&self, m: &Move, vm: &Vm, dir: &Path, live: &Live) -> anyhow::Result<Arc<Entry>> {
        let endpoint = Self::endpoint_in(dir, "qmp.sock")?;
        let code = self.firmware(&vm.settings).ok().map(|(code, _)| code.as_path());
        // From here on it counts among the machines that are arriving, which keep their ports.
        let mut plugged = vm.clone();
        let _ports = self.plug(&mut plugged).await.map_err(plain)?;
        let drives = self.drives(vm).await.map_err(plain)?;
        let mut args = live.args(&plugged, |vm, accel| build_args(vm, dir, &drives, &self.iso_dir(), &endpoint, accel, code))?;
        if careless(&self.data) {
            args.iter_mut().for_each(|a| *a = a.replace("cache.no-flush=off", "cache.no-flush=on"));
        }
        let log = super::new_log(&dir.join("qemu.log"))?;
        let reach = reach::machine(&plugged, dir, &drives, &self.iso_dir(), code, std::slice::from_ref(&live.accel))?;
        // Its state arrives with the memory.
        let tpm = match &self.tools.swtpm {
            Some(swtpm) if vm.settings.tpm => Some(tpm::start(swtpm, dir, self.tools.confine).await?),
            _ => None,
        };
        let nat = reach.nat.clone();
        let mut cmd = Program::qemu(&self.tools.of(vm.settings.arch()), reach);
        cmd.args(args).current_dir(dir).stdout(log.try_clone()?).stderr(log).seat(self.seat(vm)).note(starting(dir));
        let (mut child, confinement) = cmd.spawn().await.context("could not run QEMU")?;
        reached(&self.data, "target spawned").await;
        let pid = child.id().context("QEMU exited on startup")?;
        let rt = Runtime { pid, qmp: endpoint, status: "starting".into(), cpu: 0.0, memory: 0, started: 0, confinement: Some(confinement), nat, folders: vec![], held: false, level: live.level.clone() };
        if let Err(e) = self.mark(m, |r| r.runtime = Some(rt.clone())) {
            let _ = child.kill().await;
            return Err(e);
        }
        reached(&self.data, "target noted").await;
        let entry = Entry::new(vm.clone(), Some(rt));
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            if entry.qmp("query-name", None).await.is_ok_and(|v| v["name"] == process_name(vm.id)) {
                let _ = std::fs::remove_file(starting(dir));
                break;
            }
            if child.try_wait()?.is_some() || Instant::now() > deadline {
                let _ = child.kill().await;
                bail!("QEMU did not start: {}", qemu_log(dir));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        if let Some(t) = tpm {
            t.keep();
        }
        // Collects the process when it ends; that it did is noticed by looking for it.
        tokio::spawn(async move { let _ = child.wait().await; });
        Ok(entry)
    }

    /// The steps of the source while the machine is arriving.
    /// A QEMU that does not accept the machine ends, and says why only in its log: what is seen first is that nobody answers at one of its sockets.
    async fn why_not(&self, m: &Move, a: &Arrival, e: anyhow::Error) -> anyhow::Error {
        let r = m.record();
        let Some(rt) = a.entry.runtime().filter(|_| r.live) else { return e };
        for _ in 0..5 {
            if self.probe(rt.pid).is_none() {
                return anyhow::anyhow!("QEMU ended at the target: {}", qemu_log(&self.vm_dir(r.vm.id)));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        e
    }

    async fn advance(&self, m: &Arc<Move>, a: &Arrival, q: Ask) -> anyhow::Result<()> {
        let _turn = m.turn.lock().await;
        ensure!(matches!(m.stage(), Arriving | Armed) && !m.forgotten.load(Ordering::SeqCst), "The machine is no longer arriving");
        let (r, dir) = (m.record(), self.vm_dir(m.record().vm.id));
        if r.live {
            let rt = a.entry.runtime().context("QEMU ended at the target")?;
            ensure!(self.probe(rt.pid).is_some(), "QEMU ended at the target: {}", qemu_log(&dir));
        } else if let Some(h) = a.helper.lock().await.as_mut() {
            h.exec("query-status", None).await.context("QEMU ended at the target")?;
        }
        // The source does not know where we put the disks.
        let check = |mut vm: Vm| {
            let mut ours = r.vm.clone();
            without_places(&mut ours);
            // They are only written when they are not their positions.
            [&mut vm, &mut ours].into_iter().for_each(Vm::fix_numbers);
            ensure!(vm.id == ours.id && vm.disks == ours.disks && vm.shape == ours.shape, "The machine changed during the migration");
            vm.disks = r.vm.disks.clone();
            #[cfg(test)]
            if tests::is_old(&self.data) {
                vm.take_later();
            }
            if r.recalled {
                vm.put_later(r.vm.later());
            }
            vm.settings.validate().map_err(plain)?;
            Ok(vm)
        };
        match q {
            Ask::Rehearse => self.rehearse_replicated(&r.vm).await.map_err(plain)?,
            Ask::Flush { last } => {
                let (address, count) = (a.disks.clone(), r.vm.disks.len());
                let careless = careless(&self.data);
                // Asked through NBD because QEMU reports there whether it worked.
                blocking(move || {
                    if careless {
                        return Ok(());
                    }
                    (0..count).try_for_each(|i| {
                        let flush = || nbd::Client::connect(&address, &format!("disk{i}"))?.flush();
                        // A slow disk may need longer than the client waits.
                        (0..if last { 0 } else { 5 }).find_map(|_| flush().ok()).map_or_else(flush, Ok)
                    })
                })
                .await?;
                if last && r.live {
                    let run = async |cmd: &str| a.entry.qmp(cmd, None).await.map_err(plain);
                    run("nbd-server-stop").await?;
                    while run("query-block-exports").await?.as_array().is_none_or(|l| !l.is_empty()) {
                        tokio::time::sleep(Duration::from_millis(1)).await;
                    }
                } else if last && let Some(h) = a.helper.lock().await.take() {
                    h.close().await?;
                }
            }
            Ask::Arm { vm } => {
                ensure!(r.stage == Arriving && r.resume, "This machine is not expected to run");
                #[cfg(test)]
                tests::be_slow(&self.data).await;
                let vm = check(vm)?;
                self.sync_files(&vm, false)?;
                pact::new_seal(&self.seal_file(&r.id))?;
                self.mark(m, |r| (r.stage, r.vm, r.boot) = (Armed, vm, Some(pact::boot())))?;
                reached(&self.data, "target armed").await;
            }
            Ask::Receive { vm } => {
                let vm = check(vm)?;
                while r.live && !arrived(&a.entry).await.with_context(|| format!("The memory did not arrive well: {}", qemu_log(&dir)))? {
                    tokio::time::sleep(Duration::from_millis(2)).await;
                }
                // It may have failed just before it was stopped. Nothing says yet that it is ours.
                ensure!(!r.live || !broken(&a.entry).await?, BROKEN);
                ensure!(a.helper.lock().await.is_none(), "The disks are still open");
                if r.live && vm.settings.tpm {
                    // Almost always the same that is on disk since the beginning.
                    let now = tpm::read(&dir)?;
                    let known = std::mem::replace(&mut *a.tpm.lock().unwrap(), now.clone());
                    if now != known {
                        self.sync_tpm(&dir)?;
                    }
                }
                // Its disks were flushed as they were closed, and the rest was recorded when it was armed.
                let ready = r.stage == Armed && json!(vm) == json!(r.vm);
                if !ready {
                    self.sync_files(&vm, !r.stays)?;
                }
                *a.entry.vm.write().unwrap() = vm.clone();
                reached(&self.data, "target complete").await;
                if ready {
                    m.record.lock().unwrap().stage = Received;
                } else {
                    self.mark(m, |r| (r.stage, r.vm) = (Received, vm))?;
                }
                m.active.store(false, Ordering::SeqCst);
                m.note("Everything is here. The other node has to say whether the machine starts".into());
                reached(&self.data, "target received").await;
            }
            _ => {}
        }
        Ok(())
    }

    fn sync_tpm(&self, dir: &Path) -> anyhow::Result<()> {
        let state = tpm::state_path(dir);
        if state.exists() {
            sync_file(&state)?;
            sync_dir(state.parent().context("no folder")?)?;
        }
        Ok(())
    }

    /// Puts on disk the files that arrived, and that they are there.
    fn sync_files(&self, vm: &Vm, disks: bool) -> anyhow::Result<()> {
        let dir = self.vm_dir(vm.id);
        for i in (0..vm.disks.len()).filter(|_| disks && !careless(&self.data)) {
            sync_file(&self.disk_file(vm, i).map_err(plain)?)?;
        }
        if qemu::vars_path(&dir).exists() {
            sync_file(&qemu::vars_path(&dir))?;
        }
        self.sync_tpm(&dir)?;
        sync_dir(&dir)?;
        sync_dir(&self.data.join("vms"))
    }

    /// Whether a machine that was armed when the server restarted has all its memory. The disks
    /// are closed before the last of it, so they are complete too.
    async fn is_complete(&self, m: &Move) -> anyhow::Result<bool> {
        let a = m.arrival().context("nothing arrived")?;
        Ok(match a.entry.runtime() {
            Some(rt) if is_alive(&rt, false) => arrived(&a.entry).await.unwrap_or(false) && !broken(&a.entry).await.unwrap_or(true) && self.sync_tpm(&self.vm_dir(m.record().vm.id)).is_ok(),
            _ => false,
        })
    }

    /// The source has handed the machine over. It can be told several times. Needs `turn`.
    /// `soon`: answers `running` as soon as it runs, and somebody will ask again.
    async fn go(self: &Arc<Self>, m: &Arc<Move>, soon: bool) -> anyhow::Result<&'static str> {
        let mut steps = Steps::new();
        match m.stage() {
            _ if m.forgotten.load(Ordering::SeqCst) => Ok("unknown"),
            Armed | Received => {
                // Its memory is in that process: without it we can still say no, and the source has it all.
                let a = m.arrival().context("nothing arrived")?;
                let usable = !m.record().live || a.entry.runtime().is_some_and(|rt| is_alive(&rt, false)) && (m.stage() == Received || self.is_complete(m).await?);
                if pact::on_go(self.did(m)?, usable) != Act::Take {
                    self.discard(m, true).await?;
                    return Ok(refusal(m));
                }
                steps.done("check");
                self.accept(m)?;
                steps.done("record");
                reached(&self.data, "target owned").await;
                let r = self.take_over(m, soon, true).await;
                self.sync_seal(&m.record().id);
                steps.done("resume");
                if m.stage() != Refused {
                    println!("Machine {} arrived, ms:{}", m.record().vm.id, steps.text);
                }
                r
            }
            Owned => self.take_over(m, soon, false).await,
            Started => Ok("started"),
            Refused => Ok(refusal(m)),
            _ => Ok("unknown"),
        }
    }

    /// From here on the machine is ours. If this node loses its power before the seal is on disk,
    /// it does not know it any more, but it knows that it does not know.
    fn accept(&self, m: &Arc<Move>) -> anyhow::Result<()> {
        let r = m.record();
        if !self.seal_file(&r.id).exists() {
            return self.mark(m, |r| r.stage = Owned);
        }
        pact::break_seal(&self.seal_file(&r.id)).context("could not record the migration")?;
        m.record.lock().unwrap().stage = Owned;
        Ok(())
    }

    /// Puts the seal on disk while the machine goes on.
    fn sync_seal(&self, id: &str) {
        let path = self.seal_file(id);
        std::thread::spawn(move || {
            if let Err(e) = sync_file(&path) && path.exists() {
                eprintln!("Warning: could not put {} on disk: {e:#}", path.display());
            }
        });
    }

    /// What an armed target knows that it did.
    fn did(&self, m: &Move) -> anyhow::Result<Did> {
        did(&m.record(), &self.seal_file(&m.record().id))
    }

    /// Puts the machine that is already ours in its place and starts it. Needs `turn`.
    /// `first`: nobody can have asked its QEMU to go on.
    async fn take_over(self: &Arc<Self>, m: &Arc<Move>, soon: bool, first: bool) -> anyhow::Result<&'static str> {
        let (r, id) = (m.record(), m.record().vm.id);
        let dir = self.vm_dir(id);
        let e = match self.entry(id) {
            Ok(e) => e,
            Err(_) => {
                let a = m.arrival().context("the files of the machine are missing")?;
                *a.entry.moving.lock().unwrap() = Some(m.clone());
                self.vms.write().unwrap().insert(id, a.entry.clone());
                a.entry.clone()
            }
        };
        *m.arrival.lock().unwrap() = None;
        // It runs first: what is left to record can be repeated if we do not get to do it.
        let woke = if r.live { self.wake(&e, m, first).await? } else { Woke::Runs };
        if let Woke::Never(why) = &woke {
            reached(&self.data, "target failed").await;
            // The source has all of it, its memory too.
            *m.fate.lock().unwrap() = Some(why.clone());
            m.unrun.store(true, Ordering::SeqCst);
            let back = self.discard(m, true).await;
            m.unrun.store(false, Ordering::SeqCst);
            if m.stage() == Refused {
                if let Err(e) = back {
                    eprintln!("Warning: machine {id} was given back, but not all that arrived is deleted yet: {e:#}");
                }
                println!("Machine {id} did not run here and was given back: {why}");
                reached(&self.data, "target refused").await;
                return Ok(refusal(m));
            }
            eprintln!("Warning: machine {id} did not run here, but it could not be given back: {:#}", back.err().unwrap_or_else(|| anyhow::anyhow!("it is not known why")));
        }
        let alive = matches!(woke, Woke::Runs);
        if alive && soon {
            return Ok("running");
        }
        {
            // It is a machine like any other already, so its configuration may be changing.
            let _op = e.op.lock().await;
            write_durable(&dir.join("config.json"), &serde_json::to_vec_pretty(&e.vm())?)?;
            if let Some(rt) = e.runtime() {
                write_atomic(&dir.join("runtime.json"), &serde_json::to_vec(&rt)?)?;
            }
        }
        if !alive && r.stays {
            // Nothing is lost but its memory, as when it is switched off by force: its disks go on from here.
            eprintln!("Machine {id} arrived, but its QEMU ended before or just after starting it");
            e.lost.lock().unwrap().get_or_insert_with(|| "its QEMU ended before or just after going on there. What is on the drive stays, and what was only in its memory is lost. Its log may say more. Start the machine".into());
        } else if !alive {
            let lost = e.lost.lock().unwrap().clone();
            m.note(lost.map_or_else(|| "The machine arrived, but it is not running: QEMU ended before or just after starting it. Start it, or give it back".into(), |why| format!("{why}, or give it back")));
            return Ok("off");
        }
        if r.live && qemu::vars_path(&dir).exists() {
            // QEMU has just written them again from the memory of the machine.
            sync_file(&qemu::vars_path(&dir))?;
        }
        self.mark(m, |r| r.stage = Started)?;
        // With the same disks, it is tied to its move until the source knows: see `Entry::require_sole`.
        if !r.stays {
            self.unfence(m);
        }
        reached(&self.data, "target started").await;
        self.refresh(&e).await;
        if r.resume {
            // Its clock stopped with it. Not waited for: there may be nobody inside to ask.
            let this = self.clone();
            tokio::spawn(async move {
                if let Err(why) = this.set_clock(&e).await {
                    eprintln!("The clock of machine {} was not put right: {why}", e.vm().id);
                }
            });
        }
        Ok("started")
    }

    /// Of one that did not get to run: it wrote nothing, and it does not get to write as it ends.
    async fn end_at_once(&self, e: &Entry, rt: &Runtime) -> Result<()> {
        let was = rt.clone();
        blocking(move || Ok(is_alive(&was, true))).await?;
        self.power_off(e, rt).await
    }

    /// Resumes a machine that has just arrived. A QEMU that lost a disk is ended: asked again it would run
    /// without it, and nothing gives it back.
    async fn wake(&self, e: &Entry, m: &Move, first: bool) -> anyhow::Result<Woke> {
        let (r, first) = (m.record(), first || m.untouched.load(Ordering::SeqCst));
        let Some(rt) = e.runtime() else { return Ok(Woke::Off) };
        if self.probe(rt.pid).is_none() {
            self.clear_runtime(e, rt.pid);
            return Ok(Woke::Off);
        }
        let status = async || anyhow::Ok(e.qmp("query-status", None).await.map_err(plain)?["status"].take());
        let running = status().await? == "running";
        if running && (!r.stays || m.took.lock().unwrap().is_some()) {
            return Ok(Woke::Runs);
        }
        let end = async |never: bool, text: String| {
            if never { self.end_at_once(e, &rt).await } else { self.power_off(e, &rt).await }.map_err(plain)?;
            *e.lost.lock().unwrap() = Some(text);
            anyhow::Ok(())
        };
        // Also if it stays paused: whoever resumes it later does not ask for them.
        if r.stays {
            let start = Instant::now();
            if let Err(f) = self.take_followed(e).await {
                // Without an answer they may still be taken: it is asked again. A no is a no, and the source has everything.
                if first && f.absent {
                    m.untouched.store(true, Ordering::SeqCst);
                }
                ensure!(first && !running && !f.absent, "The replicated disks of the machine cannot be taken: {}. It is tried again every few seconds{}", f.message.trim_end_matches('.'), if first { ", and meanwhile it is stopped, with its memory. It can also be given back" } else { "" });
                let why = format!("its replicated disks could not be taken there: {}", f.message.trim_end_matches('.'));
                end(true, why.clone()).await?;
                return Ok(Woke::Never(why));
            }
            let took = start.elapsed().as_secs_f64() * 1e3;
            *m.took.lock().unwrap() = Some(took);
            println!("Machine {} took its replicated disks in {took:.0} ms", r.vm.id);
        }
        if running || !r.resume {
            return Ok(Woke::Runs);
        }
        #[cfg(test)]
        if tests::cannot_run(&self.data) {
            end(true, String::new()).await?;
            return Ok(Woke::Never("QEMU could not open a disk again there".into()));
        }
        m.untouched.store(false, Ordering::SeqCst);
        let (refused, resumed) = if first { e.first_cont().await } else { (false, e.qmp("cont", None).await) };
        if let Err(why) = resumed {
            let Some(which) = e.lost_disk().await.map_err(plain)? else { return Err(plain(why)) };
            let text = format!("QEMU could not open {which} again when the machine arrived, and was ended. What is on the drive stays, and what was only in its memory is lost. Check that drive, and then start the machine");
            let never = refused && status().await.is_ok_and(|s| s != "running");
            end(never, text.clone()).await?;
            if never {
                return Ok(Woke::Never(format!("QEMU could not open {which} again there")));
            }
            eprintln!("Warning: machine {}: {text}", e.vm().id);
            return Ok(Woke::Off);
        }
        let now = status().await?;
        ensure!(now == "running", "QEMU does not resume the machine: {now}");
        // The switches learn where the machine is now.
        let _ = e.qmp("announce-self", Some(json!({ "initial": 50, "max": 550, "rounds": 5, "step": 100 }))).await;
        reached(&self.data, "target resumed").await;
        Ok(Woke::Runs)
    }

    /// Whether the machine that has that number now is the one that arrived with this move.
    fn is_from(&self, e: &Entry, r: &Record) -> bool {
        e.moving.lock().unwrap().as_ref().is_some_and(|x| x.record().id == r.id) || came_with(&self.vm_dir(r.vm.id), &r.id)
    }

    /// It is off here and its disks are the same, so nothing is lost if the source has it.
    fn can_yield(&self, m: &Move) -> bool {
        let r = m.record();
        r.stays && self.entry(r.vm.id).is_ok_and(|e| self.is_from(&e, &r) && e.runtime().is_none() && !e.ha.is_marked())
    }

    /// Deletes what arrived. `remember` that it never started, if the source may ask. Needs `turn`.
    async fn discard(&self, m: &Arc<Move>, remember: bool) -> anyhow::Result<()> {
        // Another connection may have settled it while this one waited for its turn.
        if m.forgotten.load(Ordering::SeqCst) {
            return Ok(());
        }
        let (r, dir) = (m.record(), self.vm_dir(m.record().vm.id));
        // Whatever the source says, a person has to look at it first.
        if r.doubtful == Some(true) {
            return Ok(());
        }
        let never = pact::never_ran(m.unrun.load(Ordering::SeqCst), self.entry(r.vm.id).is_ok_and(|e| e.runtime().is_some()));
        // Without being able to read it, it is as if it had.
        let wrote = !never && matches!(r.stage, Owned | Started) && r.stays || !never && matches!(r.stage, Armed | Received) && pact::may_have_written(self.did(m).unwrap_or(Did::Unsure), r.stays);
        let refuse = |r: &mut Record| (r.stage, r.stale) = (Refused, r.stale || wrote);
        if matches!(r.stage, Owned | Started) {
            let e = self.entry(r.vm.id).map_err(plain)?;
            let _op = self.turn_of(&e).await.map_err(plain)?;
            ensure!(e.runtime().is_none(), "The machine is running here");
            ensure!(!e.ha.is_marked(), "The machine is protected here by high availability: remove its protection first");
            ensure!(self.is_from(&e, &r), "The machine that is here now did not arrive with this migration");
            self.release_id(r.vm.id).await.map_err(plain)?;
            // An older version did not write it.
            write_durable(&dir.join(MARK), r.id.as_bytes())?;
            self.mark(m, refuse)?;
            self.vms.write().unwrap().remove(&r.vm.id);
            // It may have been given disks in other locations since it arrived.
            self.part_with(&r, &e.vm())?;
        } else if remember && r.stage != Refused {
            self.mark(m, refuse)?;
        }
        if r.rules.is_some() {
            self.leave_rules(&r.vm);
        }
        // Also if it was refused already: that time it may not have been possible.
        let a = m.arrival.lock().unwrap().take();
        if let Some(a) = a {
            // Closed by force: nobody wants these disks any more.
            drop(a.helper.lock().await.take());
        }
        if !came_with(&dir, &r.id) {
            tell_what_stays(&dir, &r);
        }
        let (ours, id, runtime, at) = (came_with(&dir, &r.id), r.id.clone(), r.runtime.clone(), dir.clone());
        blocking(move || {
            if let Some(rt) = runtime {
                is_alive(&rt, true);
            }
            if ours {
                kill_stray_helper(&at);
            }
            Ok(())
        }).await?;
        if ours {
            tpm::settle(&self.vm_dir(r.vm.id)).await;
        }
        // Its disks before its folder, which is what says that they are to be deleted.
        let done = match if ours { self.part_with(&r, &r.vm) } else { Ok(()) } {
            Ok(()) => blocking(move || insist(|| remove_arrival(&dir, &id))).await,
            e => e,
        };
        if let Err(e) = done {
            // It is tried again.
            m.active.store(false, Ordering::SeqCst);
            return Err(e);
        }
        if remember { Ok(()) } else { self.drop_move(m) }
    }
}

/// What became of a machine that arrived.
enum Woke {
    Runs,
    /// Its QEMU has ended, and it may have run.
    Off,
    /// Its QEMU has ended without having run it, and why.
    Never(String),
}

fn unread(e: &anyhow::Error) -> String {
    format!("It is not known which rules the machine has of its own for backups and snapshots: {e:#}")
}

/// How a target that does not have the machine says so.
fn refusal(m: &Move) -> &'static str {
    if m.record().stale { "stale" } else { "refused" }
}

/// `would` and `pause` in ms.
fn too_slow(would: f64, pause: f64) -> String {
    let would = if would < 1e8 { format!("for {}", stay::time(would)) } else { "nobody knows for how long".into() };
    format!("All of its memory was sent while the nodes that keep its disks were too slow: it would have been stopped {would}, and {pause:.0} ms are allowed. Try again when their drives are less busy, or with a longer pause")
}

fn check_mirrors(jobs: &[Value]) -> anyhow::Result<()> {
    match jobs.iter().find(|j| j["status"] == "concluded" || j["error"].is_string()) {
        Some(j) => bail!("The copy of the disks failed: {}", j["error"].as_str().unwrap_or("it ended too soon")),
        None => Ok(()),
    }
}

/// Whether a QEMU that waited for its memory has it all.
async fn arrived(e: &Entry) -> anyhow::Result<bool> {
    let run = async |cmd: &str| e.qmp(cmd, None).await.map_err(plain);
    let state = run("query-migrate").await?["status"].take();
    ensure!(state != "failed", "QEMU could not read it");
    Ok(state == "completed" && run("query-status").await?["status"] != "inmigrate")
}

/// Its processor stopped by itself, for good. QEMU gives no way to go on from there, not even
/// on another node, where it would arrive the same.
async fn broken(e: &Entry) -> anyhow::Result<bool> {
    let s = e.qmp("query-status", None).await.map_err(plain)?;
    Ok(matches!(s["status"].as_str(), Some("internal-error" | "shutdown")))
}

/// The state of the memory copy, or why it will not finish.
fn migration_state(s: &Value) -> anyhow::Result<&str> {
    match s["status"].as_str().unwrap_or("none") {
        "failed" | "cancelled" | "cancelling" | "none" => bail!("The copy of the memory failed: {}", s["error-desc"].as_str().unwrap_or("QEMU does not say why")),
        x => Ok(x),
    }
}

fn qemu_log(dir: &Path) -> String {
    qemu::said(&super::end_of(&dir.join("qemu.log")))
}

#[cfg(test)]
pub(super) mod tests;
