//! Virtual machine lifecycle.
//!
//! Main rule: a VM is considered stopped only once its process is dead.
//! While it exists, its disks are not touched even if QMP does not answer.

use crate::error::{Error, NotNow, Result};
use crate::confine::{Level, Program, Reach, Report};
use crate::devices::Held;
use crate::model::{Arch, Boot, Bus, Detached, Disk, Firmware, MAX_DISKS, MAX_ID, MIN_ID, Network, NewDisk, Settings, Shape, Vm, is_safe_name};
use crate::tasks::now;
use crate::nodes::Nodes;
use crate::qemu::{self, Tools, build_args, port_taken, process_name};
#[cfg(test)]
use crate::qemu::disk_path;
use crate::qmp::{self, Endpoint};
use crate::{reach, tpm};
use anyhow::Context;
use futures_util::future::join_all;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::time::{Duration, Instant};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

/// Why something that copies whole disks does not begin yet.
const ONE_COPY: &str = "Waiting for its turn: whole disks are copied one machine at a time";

pub mod actions;
pub mod android;
mod autostart;
mod away;
mod backup;
mod backup_hours;
mod boot_entries;
pub(crate) mod boxes;
pub mod captures;
mod card_address;
mod brake;
mod busy;
pub(crate) mod careful;
mod changes;
mod checks;
mod clock;
mod devices;
use devices::Cards;
pub(crate) mod door;
mod ended;
mod failed;
mod folders;
mod export;
mod given;
mod guest;
mod had;
pub mod hands;
mod ha;
mod host;
mod hot;
mod identity;
mod import;
mod keys;
mod origin;
mod limits;
mod luggage;
mod measure;
mod memory;
mod mend;
mod migrate;
mod mounts;
mod move_disk;
mod net_groups;
mod clean_room;
mod copy_base;
mod copy_live;
mod files;
mod flaws;
mod members;
pub(crate) mod ports;
mod patience;
mod processors;
mod queues;
mod promises;
mod arrive;
pub mod feed;
mod put_back;
mod qcow2;
mod retain;
mod far_place;
mod received;
mod replicas;
pub mod requests;
mod second_copy;
mod sites;
mod secure_keys;
mod security;
pub(crate) mod shares;
mod known;
mod shared_copy;
mod signs;
pub mod shared;
mod snap_rule;
mod tags;
mod holders;
pub(crate) mod storage;
mod template;
mod told;
mod tpm_place;
#[cfg(test)]
mod tests;
mod trial;
pub mod unread;
mod vault;
use promises::Reader;
pub use backup_hours::{BackupHours, zone_name};
pub use brake::stand_guard;
pub use careful::{CHANGED_SINCE, seen};
pub use host::Limits;
pub use export::{NewExport, Outgoing};
pub use copy_live::NewCopies;
pub use keys::Opens;
pub use import::{NewImport, check_image_name};
pub use origin::{Asked, BackupLook, NewBring, NewOrigin, NewSession, is_backup_name};
pub(crate) use import::{disc_cut, looks_whole};
pub(crate) use ha::NOT_LET_GO;
pub use migrate::{Disks, Trip};
pub use files::{Download, this_is_the_program};
pub(crate) use retain::keep_or_number;
pub use retain::{OwnRule, Policy};
pub use snap_rule::SnapshotRule;
pub(crate) use net_groups::{Left as LeftGroups, tell_left};
pub use known::{Look, Shelf};
pub use holders::Left;
pub use tags::Kin;
pub use storage::{SafeWrites, free_space};
pub(crate) use storage::{driver_of, aside as apart, When, discard, file_options, is_replicated, is_volume, normal, sync_folder};
pub use template::NewClone;
pub(crate) use template::backing;
pub use trial::TrialPolicy;
pub use far_place::Destination;
pub use received::Sender;
pub use replicas::ReplicaRule;
pub use sites::{NewPlan, PlanRun};
pub use vault::{Place, Places};
use guest::{Resting, describe_rest};
use vault::Vault;

const ALL_OR_NONE: &str = "Either all the disks of a machine are encrypted, or none";
const SAMPLE_SECS: u64 = 5;
const SAMPLES: usize = 120;

/// Beside the configuration of a machine that went back to a snapshot: the largest that each disk has been.
const LARGEST: &str = "largest-disks.json";

/// Recent usage in percent, oldest first.
#[derive(Clone, Default, Serialize)]
struct Usage {
    cpu: VecDeque<f32>,
    memory: VecDeque<f32>,
}

impl Usage {
    fn push(&mut self, cpu: f32, memory: f32) {
        for (list, v) in [(&mut self.cpu, cpu), (&mut self.memory, memory)] {
            if list.len() == SAMPLES {
                list.pop_front();
            }
            // One decimal is plenty and keeps the reply small.
            list.push_back((v.clamp(0.0, 100.0) * 10.0).round() / 10.0);
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Runtime {
    pid: u32,
    qmp: Endpoint,
    #[serde(skip, default = "unknown")]
    status: String,
    #[serde(skip)]
    cpu: f32,
    #[serde(skip)]
    memory: u64,
    #[serde(skip)]
    started: u64,
    /// Absent if an older version started it.
    #[serde(default)]
    confinement: Option<Report>,
    /// If it was confined with a network of its own, the ports that it may publish.
    #[serde(default)]
    nat: Option<Vec<u16>>,
    /// Those of the node that it started with.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    folders: Vec<folders::Given>,
    /// High availability froze it because another node runs it too, and only a person decides about it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    held: bool,
    /// The processor that it was started with, if it is not all that of the node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    level: Option<crate::cpu::Level>,
}

fn unknown() -> String {
    "unknown".into()
}

/// What a machine starts with, besides what its settings say.
struct With<'a> {
    drives: &'a [qemu::Drive],
    cards: &'a Cards,
    /// The memory it goes on with.
    wake: Option<&'a memory::Kept>,
}

struct Entry {
    vm: RwLock<Vm>,
    runtime: RwLock<Option<Runtime>>,
    /// Serialises the operations that change the VM.
    op: tokio::sync::Mutex<()>,
    /// Taken before `op` by whoever only asks whether it could move, so that one question is not what is in the way of the next.
    asked: tokio::sync::Mutex<()>,
    qmp: tokio::sync::Mutex<qmp::Connection>,
    usage: Mutex<Usage>,
    /// Set while a backup or a copy uses the disks.
    busy: Mutex<Option<Arc<backup::Busy>>>,
    /// Why QEMU paused it, if nobody else did.
    problem: Mutex<Option<storage::Fault>>,
    /// What its QEMU does wrong when its disks are copied, and the process that said its version.
    flaw: Mutex<Option<(u32, flaws::Faults)>>,
    /// When its clock was last looked at.
    clock: Mutex<Option<Instant>>,
    /// Its disks have to be looked at before it starts, because their drive gave an error.
    failed: Mutex<Option<failed::Failed>>,
    ends: failed::Ends,
    /// It is running, but the process of its TPM is not.
    tpm_lost: AtomicBool,
    /// Of which file of UEFI variables it was seen, and whether it lacks the certificates of 2023.
    keys: Mutex<Option<((std::time::SystemTime, u64), bool)>>,
    folders: Mutex<folders::Seen>,
    /// Set while it is being moved to or from another node.
    moving: Mutex<Option<Arc<migrate::Move>>>,
    /// Its move was asked for, and there is nothing of it yet.
    waiting: Mutex<Option<Arc<migrate::wait::Wait>>>,
    /// Held by whoever looks at whether its drives answer, for as long as they do not.
    looking: Arc<tokio::sync::Mutex<()>>,
    /// Until somebody decides, what it was restored from and what it was before.
    restored: RwLock<Option<(put_back::Restored, Vm)>>,
    /// It runs from a backup, and its disks do not have everything yet.
    arriving: RwLock<Option<arrive::Arriving>>,
    apart: RwLock<Option<copy_live::Apart>>,
    had: RwLock<Option<had::Had>>,
    guest: guest::Guest,
    /// Set while somebody takes its disks to another platform.
    export: Mutex<Option<Arc<export::Export>>>,
    /// What high availability knows of it.
    ha: ha::Mine,
    hot: hot::Hot,
    meter: measure::Meter,
    screen: crate::screen::Screen,
    text: crate::serial::Serial,
    /// It is suspended.
    memory: RwLock<memory::Memory>,
    /// Of the tools inside.
    port: Arc<crate::screen::Port>,
    /// The next start waits in the boot menu.
    menu: AtomicBool,
    start: patience::Start,
    devices: devices::Mine,
    share: Mutex<limits::Share>,
    end: Mutex<ended::End>,
    given: Mutex<given::Given>,
    /// Held while the move of one of its disks ends, when QEMU may be holding the writes of the guest until `op` is free.
    ending: tokio::sync::RwLock<()>,
    /// What each disk of a machine that is being copied accepts, in bytes per second.
    brakes: Mutex<BTreeMap<String, u64>>,
    /// Why its files cannot be read: then `vm` is only what could be known.
    unread: RwLock<Option<unread::Unread>>,
    /// Something that is tried again and again was already told.
    said: AtomicBool,
    /// Why it did not get to run when it arrived, until it starts.
    lost: Mutex<Option<String>>,
}

/// A disk as the running QEMU sees it.
struct BlockDevice {
    qdev: String,
    node: String,
    size: u64,
    snapshots: Vec<Snapshot>,
}

#[derive(Serialize)]
pub struct VmView {
    /// Whole, as whoever wrote its settings knows them, and not as it is written in a file.
    #[serde(flatten, serialize_with = "Vm::whole")]
    vm: Vm,
    /// Addresses of its network cards, in order.
    macs: Vec<String>,
    /// The same of those that wait for its next start.
    #[serde(skip_serializing_if = "Option::is_none")]
    next_macs: Option<Vec<String>>,
    /// Of its configuration, to ask for a change only if it is still the same.
    revision: String,
    /// For each card, the address of IPv6 that its network gives it. Only if some network does.
    #[serde(skip_serializing_if = "Option::is_none")]
    ipv6: Option<Vec<Option<std::net::Ipv6Addr>>>,
    status: String,
    /// It will be started automatically when its turn comes.
    waiting: bool,
    /// Percentage of all assigned cores.
    cpu_percent: f32,
    memory_used: u64,
    /// Unix seconds; null while stopped.
    started: Option<u64>,
    /// Stopped, to go on where it was: since when and what its memory takes up.
    suspended: Option<Value>,
    /// Bytes done and total of the backup under way.
    backup: Option<Value>,
    /// The same for a copy being made from this machine.
    clone: Option<Value>,
    /// The export under way: the same, with its stage and the name and size of its file.
    export: Option<Value>,
    /// The same for a disk being moved to another location of this node.
    disk_move: Option<Value>,
    /// The same for a backup being restored over it.
    restoring: Option<Value>,
    /// It was restored, and it can still go back to what it was.
    restored: Option<put_back::Restored>,
    /// It runs from a backup: how much of its disks has arrived, and why it does not go on.
    arriving: Option<Value>,
    /// It is a copy that shares its disks with the machine it was made from: how much of them it has
    /// already, if it is being separated, and why it does not go on.
    #[serde(skip_serializing_if = "Option::is_none")]
    sharing: Option<Value>,
    /// How many copies use its disks, and what they cost in space.
    #[serde(skip_serializing_if = "Option::is_none")]
    copies: Option<Value>,
    /// It is a copy without its network until it is another machine for the others.
    #[serde(skip_serializing_if = "Option::is_none")]
    apart: Option<Value>,
    /// What the original of this one had, until somebody has seen it.
    #[serde(skip_serializing_if = "Option::is_none")]
    had: Option<Value>,
    /// Why it is paused, when it was not the user who paused it.
    problem: Option<String>,
    /// It is not resumed: only stopping it by force and starting it again can cure it.
    problem_stays: bool,
    /// Nobody heard why it paused: a person may resume it, or stop it by force and start it.
    problem_unknown: bool,
    /// Numbers of the disks that an error of their drive damaged. The machine does not start until they are repaired.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    damaged: BTreeSet<usize>,
    /// Copies of what there was in them, of a repair that did not end.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    before_repair: Vec<String>,
    /// The same of those that could not be looked at after that error.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    unchecked: BTreeSet<usize>,
    /// The same of those whose drive failed about when their node ended, without time to look at them. They do not keep the machine from starting.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    doubtful: BTreeSet<usize>,
    /// Why its disks are not copied while it runs, by the QEMU that it runs: `text`, and `unsure` if whoever asks for
    /// the copy may accept it.
    #[serde(skip_serializing_if = "Option::is_none")]
    copy_flaw: Option<flaws::Flaw>,
    /// Its files cannot be read, so the rest is only what could be known and nothing is changed in it.
    unread: Option<unread::Unread>,
    /// Initial guest configuration, without secrets.
    guest: Option<Value>,
    /// What the system inside says about itself, if it has an agent. It may say anything.
    agent: Option<Value>,
    /// It has started before: Secure Boot and the TPM only change through their own route.
    security_fixed: bool,
    /// It has Secure Boot and trusts only the certificates of Microsoft of 2011, so what is signed since 2026 may not start.
    old_keys: Option<bool>,
    tpm_lost: bool,
    /// The location whose server forgot the locks that its disks had, while it runs. No other node uses them.
    unlocked_in: Option<String>,
    /// What is wrong with the folders of the node that it sees.
    folder_trouble: Vec<String>,
    /// How its QEMU is confined; null while stopped.
    confinement: Option<Report>,
    /// What it gets of the node and what is not limited; null while stopped.
    share: Option<limits::ShareView>,
    /// Why it is off, if the system ended it for its memory or something outside did.
    ended: Option<&'static str>,
    /// Why it is off, if it did not get to run when it arrived.
    lost: Option<String>,
    /// The same, with the memory of the node just before.
    #[serde(skip_serializing_if = "Option::is_none")]
    ended_by: Option<ended::EndedView>,
    /// The move to or from another node, until it is settled.
    migration: Option<Value>,
    /// By high availability, which is the only one that starts it.
    protected: bool,
    /// The processor that it has now, if it is not all that of its node: its `id` and its `text`.
    #[serde(skip_serializing_if = "Option::is_none")]
    level: Option<Value>,
    /// How each of its devices is, by its slot: `attached`, `ready` (plugged in, for when it starts),
    /// `missing`, `refused` or `unknown`, and why.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    device_states: Vec<Value>,
    /// Bytes done and total of the memory that is set aside for its cards before it starts.
    #[serde(skip_serializing_if = "Option::is_none")]
    aside: Option<Value>,
    /// What each of its disks is called, in order. It does not change when another one goes.
    numbers: Vec<usize>,
    /// The serial number that each one has inside, if it has one.
    serials: Vec<Option<String>>,
    /// Why each one cannot be taken out while the machine runs, if it cannot.
    stays: Vec<Option<&'static str>>,
    /// What will be different at its next start, in words.
    changes: Vec<String>,
    /// What does not agree with its settings while it runs.
    unsettled: Value,
}

impl VmView {
    pub fn id(&self) -> u32 {
        self.vm.id
    }

    pub fn settings(&self) -> &Settings {
        &self.vm.settings
    }

    /// How many it has.
    pub fn has_disk(&self, number: usize) -> bool {
        self.vm.position(number).is_ok()
    }

    /// The cards that were taken from it when it was isolated.
    pub fn isolated(&self) -> Option<&Vec<crate::model::Card>> {
        self.vm.isolated.as_ref()
    }

    /// The settings that wait for its next start.
    pub fn next(&self) -> Option<&Settings> {
        self.vm.next.as_ref()
    }

    pub fn is_running(&self) -> bool {
        self.status != "stopped"
    }

    pub fn status(&self) -> &str {
        &self.status
    }

    pub fn is_template(&self) -> bool {
        self.vm.template
    }

    /// Whether it is a copy without its networks.
    pub fn is_apart(&self) -> bool {
        self.apart.is_some()
    }

    /// Whether high availability starts it on another node if this one fails.
    pub fn is_protected(&self) -> bool {
        self.protected
    }

    /// Of its cards, in order.
    pub fn macs(&self) -> &[String] {
        &self.macs
    }

    pub fn identity(&self) -> Option<&str> {
        self.vm.identity.as_deref()
    }
}

#[derive(Serialize)]
pub struct Snapshot {
    name: String,
    created: u64,
    /// Made by a rule, which will delete it.
    automatic: bool,
    /// Made for copies of the running machine: how many still use it.
    #[serde(skip_serializing_if = "Option::is_none")]
    copies: Option<usize>,
    /// What its memory takes up and for how many ms the machine stopped, if it has it.
    #[serde(skip_serializing_if = "Option::is_none")]
    memory: Option<Value>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Input {
    /// `code` is the name that QEMU gives to the key: `a`, `1`, `ret`, `spc`, `esc`, `shift`, `ctrl`, `f10`.
    Key { code: String, down: bool },
    /// Absolute coordinates, 0..=32767.
    Move { x: u16, y: u16 },
    Button { button: Button, down: bool },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Button {
    Left,
    Middle,
    Right,
    WheelUp,
    WheelDown,
}

/// What to do before an id may be used again.
pub type Release = Arc<dyn Fn(u32) -> Result<()> + Send + Sync>;

pub struct Manager {
    pub data: PathBuf,
    /// Of the machines being created that must be the only one with it.
    names: Mutex<HashSet<String>>,
    /// See `card_address.rs`.
    addresses: Mutex<()>,
    first: Arc<Vault>,
    second: RwLock<Option<Arc<Vault>>>,
    copies: second_copy::Copies,
    trials: trial::Trials,
    backup_turn: tokio::sync::Mutex<()>,
    checks: checks::Checks,
    clock: backup_hours::Clock,
    replicating: replicas::Replicating,
    sites: sites::Sites,
    /// Held while the rules of the backups are changed.
    rules_turn: Mutex<()>,
    /// Damaged backups are repaired one at a time: they often lack the same.
    mending: tokio::sync::Mutex<()>,
    /// What does not let the space of the deleted backups be freed, since the last time it was tried.
    not_freed: Mutex<Option<Value>>,
    copy_turn: tokio::sync::Mutex<()>,
    bases: copy_base::Bases,
    /// What nobody waits for about them is done by one at a time.
    weighing: Arc<tokio::sync::Mutex<()>>,
    /// Somebody is looking at the disks in doubt of a machine.
    doubting: AtomicBool,
    snaps: snap_rule::Snaps,
    actions: actions::Actions,
    tags: tags::Tags,
    known: known::Known,
    net_groups: net_groups::Groups,
    desk: requests::Desk,
    telling: tokio::sync::Mutex<holders::Telling>,
    /// Places to read the files inside the backups.
    readers: Arc<tokio::sync::Semaphore>,
    /// Images being converted, by name.
    imports: Mutex<BTreeMap<String, Arc<backup::Busy>>>,
    looks: import::Looks,
    tools: Tools,
    accel: Vec<String>,
    vms: RwLock<BTreeMap<u32, Arc<Entry>>>,
    create: tokio::sync::Mutex<()>,
    sys: Mutex<System>,
    #[cfg(target_os = "linux")]
    by_process: crate::process::Looks,
    /// Taken after `sys`.
    busy: Mutex<busy::Busy>,
    /// While a disk goes from one machine to another.
    giving: tokio::sync::Mutex<()>,
    usage: Mutex<Usage>,
    autostart: Mutex<autostart::Queue>,
    storage: storage::Storage,
    keys: Arc<keys::Keys>,
    drives: shares::Socket,
    pub nodes: Nodes,
    moves: Mutex<BTreeMap<String, Arc<migrate::Move>>>,
    /// The longest pause that a plan told, in ms, and when, by machine and node.
    pauses_told: Mutex<BTreeMap<(u32, String), (f64, Instant)>>,
    ports: ports::Ports,
    pub(crate) drawing: crate::drawing::Board,
    boxes: boxes::Boxes,
    ha: ha::Ha,
    shared: shared::Shared,
    on_release: std::sync::OnceLock<Release>,
    meter: measure::Meter,
    saving: measure::Saving,
    /// Records of moves that cannot be read.
    lost: Vec<unread::Lost>,
    shares: limits::Shares,
    ends: ended::Ends,
    starting: promises::Starting,
    /// Held while something is promised to a machine.
    promising: Mutex<()>,
    pub(crate) care: crate::care::Care,
    pub(crate) ups: crate::ups::Ups,
    pub(crate) mirror: crate::mirror::Mirror,
    pub(crate) devices: crate::devices::Service,
    captures: captures::Captures,
    pub(crate) setup: crate::setup::Setup,
    pub(crate) downloads: crate::downloads::Downloads,
    pub(crate) uploads: crate::uploads::Uploads,
    pub(crate) rollouts: crate::rollout::Rollouts,
    folders: folders::Folders,
    origins: origin::Origins,
    processors: processors::Processors,
    queues: queues::Queues,
}

/// The temporary files being written now. No other process writes ours: see `lock` in main.rs.
static WRITING: (Mutex<BTreeSet<PathBuf>>, Condvar) = (Mutex::new(BTreeSet::new()), Condvar::new());

/// The turn to write one of them. Those of other files do not wait for it.
struct Writing(PathBuf);

impl Writing {
    fn new(tmp: PathBuf, most: Duration) -> anyhow::Result<Self> {
        let (mut all, waited) = WRITING.1.wait_timeout_while(WRITING.0.lock().unwrap(), most, |all| all.contains(&tmp)).unwrap();
        anyhow::ensure!(!waited.timed_out(), "could not write {}: its drive does not finish an earlier write", tmp.display());
        all.insert(tmp.clone());
        Ok(Self(tmp))
    }
}

impl Drop for Writing {
    fn drop(&mut self) {
        WRITING.0.lock().unwrap().remove(&self.0);
        WRITING.1.notify_all();
    }
}

/// Two at once on the same file go one after the other: with the same temporary file, one would put
/// in place what the other has half written. Whoever changes what it read needs a lock of its own.
/// A file that a program of a machine writes, which may have grown out of all reason. Then it is an error, before it is
/// brought to memory.
pub fn read_up_to(path: &Path, most: u64) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let mut bytes = vec![];
    std::fs::File::open(path)?.take(most + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > most {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, format!("{} is far larger than it should be", path.display())));
    }
    Ok(bytes)
}

/// The last of what a program said, which may be endless. Nothing if it cannot be read.
pub fn end_of(log: &Path) -> Vec<u8> {
    use std::io::{Read, Seek, SeekFrom};
    const MOST: u64 = 256 << 10;
    let read = || -> std::io::Result<Vec<u8>> {
        let mut f = std::fs::File::open(log)?;
        let from = f.metadata()?.len().saturating_sub(MOST);
        f.seek(SeekFrom::Start(from))?;
        let mut bytes = vec![];
        f.take(MOST).read_to_end(&mut bytes)?;
        // The first line was cut somewhere.
        if from > 0 && let Some(at) = bytes.iter().position(|b| *b == b'\n') {
            bytes.drain(..=at);
        }
        Ok(bytes)
    };
    read().unwrap_or_default()
}

/// Empty, and for whoever only adds at its end, wherever that is by then: `shorten` can cut it while it is written.
pub fn new_log(path: &Path) -> std::io::Result<std::fs::File> {
    std::fs::File::create(path)?;
    std::fs::OpenOptions::new().append(true).open(path)
}

/// A guest can make its QEMU complain as often as it wants. Past 4 MiB only the end of what it said is kept.
fn shorten(log: &Path) -> std::io::Result<()> {
    use std::io::Write;
    const MOST: u64 = 4 << 20;
    let m = match std::fs::symlink_metadata(log) {
        Ok(m) if m.is_file() => m,
        _ => return Ok(()),
    };
    // One that was opened by an earlier version goes on where it was, over nothing.
    #[cfg(unix)]
    let takes = std::os::unix::fs::MetadataExt::blocks(&m) * 512;
    #[cfg(not(unix))]
    let takes = m.len();
    if takes <= MOST {
        return Ok(());
    }
    let end = end_of(log);
    let mut f = std::fs::OpenOptions::new().append(true).open(log)?;
    f.set_len(0)?;
    f.write_all(b"(what it said before is not kept: it was too long)\n")?;
    f.write_all(&end)
}

pub fn write_atomic(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    use std::io::Write;
    let writing = Writing::new(path.with_extension("tmp"), Duration::from_secs(30))?;
    let tmp = &writing.0;
    let mut f = std::fs::File::create(tmp).with_context(|| format!("could not write {}", tmp.display()))?;
    f.write_all(bytes)?;
    sync_new(&f, tmp)?;
    drop(f);
    std::fs::rename(tmp, path).with_context(|| format!("could not write {}", path.display()))?;
    // Files on other drives are deleted counting on what this one says.
    Ok(storage::sync_folder(path)?)
}

fn sync_new(f: &std::fs::File, _path: &Path) -> std::io::Result<()> {
    f.sync_all()?;
    #[cfg(test)]
    migrate::tests::power::file(_path);
    Ok(())
}

/// From the description of an image given by QEMU or qemu-img.
fn snapshots_in(image: &Value) -> Vec<Snapshot> {
    let list = image["snapshots"].as_array().map(Vec::as_slice).unwrap_or_default();
    list.iter()
        .map(|s| Snapshot { name: s["name"].as_str().unwrap_or_default().into(), created: s["date-sec"].as_u64().unwrap_or(0), automatic: false, memory: None, copies: None })
        .collect()
}

impl Entry {
    fn new(vm: Vm, runtime: Option<Runtime>) -> Arc<Self> {
        Arc::new(Self { vm: RwLock::new(vm), runtime: RwLock::new(runtime), op: Default::default(), asked: Default::default(), qmp: Default::default(), usage: Default::default(), busy: Default::default(), problem: Default::default(), flaw: Default::default(), clock: Default::default(), failed: Default::default(), ends: Default::default(), tpm_lost: Default::default(), folders: Default::default(), moving: Default::default(), waiting: Default::default(), looking: Default::default(), restored: Default::default(), arriving: Default::default(), apart: Default::default(), guest: Default::default(), meter: Default::default(), screen: Default::default(), text: Default::default(), port: Default::default(), memory: Default::default(), menu: Default::default(), devices: Default::default(), ha: Default::default(), share: Default::default(), end: Default::default(), given: Default::default(), ending: Default::default(), brakes: Default::default(), hot: Default::default(), unread: Default::default(), said: Default::default(), export: Default::default(), lost: Default::default(), start: Default::default(), had: Default::default(), keys: Default::default() })
    }

    fn vm(&self) -> Vm {
        self.vm.read().unwrap().clone()
    }

    fn runtime(&self) -> Option<Runtime> {
        self.runtime.read().unwrap().clone()
    }

    /// Off, and not to go on later with the memory that it had.
    fn require_stopped(&self) -> Result<()> {
        self.require_off()?;
        self.require_awake()
    }

    fn require_off(&self) -> Result<()> {
        match self.runtime() {
            None => Ok(()),
            Some(_) => Err(Error::conflict("The machine must be stopped to do this")),
        }?;
        self.require_unused()
    }

    async fn qmp(&self, cmd: &str, args: Option<Value>) -> Result<Value> {
        if cmd != "cont" {
            return self.ask(cmd, args).await;
        }
        self.require_good_drives().await?;
        self.require_drivers().await?;
        self.first_cont().await.1
    }

    /// `cont` for a QEMU that has never been asked it, without the look at its disks before it. Also whether QEMU itself
    /// said no, and so the guest has not run: without an answer, it may have.
    async fn first_cont(&self) -> (bool, Result<Value>) {
        let Some(rt) = self.runtime() else { return (false, Err(Error::conflict("The machine is not running"))) };
        if let Err(why) = self.require_unheld() {
            return (true, Err(why));
        }
        // Here, where every `cont` goes by.
        #[cfg(test)]
        if let Err(why) = memory::refuse(self) {
            return (true, Err(why));
        }
        let done = match self.qmp.lock().await.execute(&rt.qmp, "cont", None).await {
            Ok(done) => done,
            Err(e) => return (e.is::<qmp::Refused>(), Err(e.into())),
        };
        if let Err(why) = self.require_drivers().await {
            // Better halted than writing on as if that disk were broken.
            let _ = self.ask("stop", None).await;
            return (false, Err(why));
        }
        (false, Ok(done))
    }

    /// A disk that QEMU could not open again has nothing behind it, and stays so. The `cont` that found it out
    /// fails, but the next one is accepted, and the guest would run without that disk.
    async fn require_drivers(&self) -> Result<()> {
        match self.lost_disk().await? {
            Some(which) => Err(Error::conflict(format!("QEMU could not open {which} again, and it cannot any more. Check that drive, and then stop the machine by force and start it: what is on the drive stays, and what is only in its memory is lost"))),
            None => Ok(()),
        }
    }

    /// The disk that has nothing behind it, or a file below one.
    async fn lost_disk(&self) -> Result<Option<String>> {
        // It fails if any of them is so. `query-block` does not say which files are below.
        let Err(why) = self.ask("query-named-block-nodes", Some(json!({ "flat": true }))).await else { return Ok(None) };
        let (blocks, vm) = (self.ask("query-block", None).await, self.vm());
        let gone = |i: &usize| blocks.as_ref().is_ok_and(|b| b.as_array().into_iter().flatten().any(|b| b["device"] == qemu::disk_name(&vm, *i) && b["inserted"].is_null()));
        match (0..vm.disks.len()).find(gone) {
            Some(i) => Ok(Some(format!("disk {}", vm.number(i)))),
            None if why.message.contains("is ejected") => Ok(Some("one of its disks, or a file that it is based on,".into())),
            None => blocks.map(|_| None),
        }
    }

    async fn ask(&self, cmd: &str, args: Option<Value>) -> Result<Value> {
        let rt = self.runtime().ok_or_else(|| Error::conflict("The machine is not running"))?;
        self.require_unheld()?;
        Ok(self.qmp.lock().await.execute(&rt.qmp, cmd, args).await?)
    }

    /// The first `count` disks, in order.
    async fn block_devices(&self, count: usize) -> Result<Vec<BlockDevice>> {
        let (all, vm) = (self.qmp("query-block", None).await?, self.vm());
        let find = |i: usize| {
            let b = all.as_array()?.iter().find(|b| b["device"] == qemu::disk_name(&vm, i))?;
            let (media, image) = (&b["inserted"], &b["inserted"]["image"]);
            Some(BlockDevice {
                qdev: b["qdev"].as_str()?.into(),
                node: media["node-name"].as_str()?.into(),
                size: image["virtual-size"].as_u64()?,
                snapshots: snapshots_in(image),
            })
        };
        (0..count).map(|i| find(i).ok_or_else(|| Error::conflict(format!("QEMU does not report disk {}", vm.number(i))))).collect()
    }
}

impl Manager {
    pub fn new(data: PathBuf, backup_dir: PathBuf, tools: Tools, accel: Vec<String>) -> anyhow::Result<Arc<Self>> {
        Self::with_backups(data, Places { first: backup_dir, ..Default::default() }, tools, accel)
    }

    pub fn with_backups(data: PathBuf, places: Places, tools: Tools, accel: Vec<String>) -> anyhow::Result<Arc<Self>> {
        let (first, second) = Vault::both(&data, places)?;
        for d in ["vms", "iso", "import"] {
            std::fs::create_dir_all(data.join(d))?;
        }
        import::remove_partial_uploads(&data.join("import"))?;
        import::remove_partial_uploads(&data.join("iso"))?;
        let downloads = crate::downloads::Downloads::load(&data)?;
        let storage = storage::Storage::load(&data)?;
        let keys = keys::Keys::load(&data);
        let (moves, lost) = migrate::load(&data, &storage)?;
        let ha = ha::Ha::load(&data)?;
        let setup = crate::setup::Setup::load(&data);
        let needed = put_back::finish_all(&data.join("vms"))?;
        let mut vms = BTreeMap::new();
        for e in std::fs::read_dir(data.join("vms"))? {
            let dir = e?.path();
            let ended = backup::kill_stray_helper(&dir);
            // A restore, a clone or an import that was cut short: it never became a machine.
            if dir.file_name().is_some_and(|n| n.to_string_lossy().starts_with(template::HIDDEN)) {
                // Its folder says which process it is, for the next time.
                if !needed.contains(&dir) && template::kill_stray_copy(&dir) && ended {
                    drop(template::Building(dir));
                }
                continue;
            }
            let Some(id) = dir.file_name().and_then(|n| n.to_str()).and_then(|n| n.parse::<u32>().ok()) else {
                continue;
            };
            let file = dir.join("config.json");
            if !file.exists() && !lost.iter().any(|l| l.vm.id == id) {
                if moves.values().any(|m| m.is_of(id)) {
                    continue;
                }
                eprintln!("Warning: {} has no config.json, ignoring it", dir.display());
                continue;
            }
            let (vm, why) = unread::read(id, &dir, &ha, &lost);
            if let Some(w) = &why {
                eprintln!("Warning: machine {id} ({}) stays as it is: {w}", vm.settings.name);
            }
            if dir.join("runtime.json").exists() || backup::kill_half_started(&dir, id) {
                let _ = std::fs::remove_file(backup::starting(&dir));
            }
            // VMs that kept running after the server closed; polling confirms whether they are still alive.
            let e = Entry::new(vm, unread::runtime(&dir));
            *e.unread.write().unwrap() = why;
            *e.restored.write().unwrap() = put_back::read(&dir);
            *e.arriving.write().unwrap() = arrive::read(&dir);
            *e.apart.write().unwrap() = copy_live::read(&dir);
            e.know_memory(&dir);
            *e.failed.lock().unwrap() = failed::read(&dir);
            e.ends.alone.store(e.runtime().is_some(), Ordering::Relaxed);
            *e.had.write().unwrap() = had::read(&dir);
            vms.insert(id, e);
        }
        migrate::attach(&moves, &vms);
        ha.attach(&vms);
        let shared = shared::Shared::load(&data)?;
        let nodes = Nodes::load(&data)?;
        let m = Arc::new_cyclic(|me: &std::sync::Weak<Self>| Self {
            nodes,
            names: Default::default(),
            addresses: Default::default(),
            moves: Mutex::new(moves),
            pauses_told: Default::default(),
            copies: second_copy::Copies::load(&data, second.as_deref()),
            trials: trial::Trials::load(&data),
            checks: checks::Checks::load(&data),
            data,
            first,
            second: second.into(),
            backup_turn: Default::default(),
            clock: Default::default(),
            replicating: Default::default(),
            sites: Default::default(),
            rules_turn: Default::default(),
            mending: Default::default(),
            not_freed: Default::default(),
            copy_turn: Default::default(),
            snaps: Default::default(),
            actions: Default::default(),
            tags: Default::default(),
            known: Default::default(),
            net_groups: Default::default(),
            desk: Default::default(),
            telling: Default::default(),
            readers: files::readers(),
            imports: Default::default(),
            looks: Default::default(),
            tools: Tools {
                templates: reach::Templates::new({
                    let me = me.clone();
                    move |file| me.upgrade().is_some_and(|m| m.is_of_template(file))
                }),
                ..tools
            },
            accel,
            vms: RwLock::new(vms),
            create: Default::default(),
            sys: Mutex::new(crate::process::node()),
            #[cfg(target_os = "linux")]
            by_process: Default::default(),
            busy: Mutex::default(),
            giving: Default::default(),
            usage: Default::default(),
            autostart: Default::default(),
            storage,
            keys,
            ports: Default::default(),
            drawing: Default::default(),
            boxes: Default::default(),
            ha,
            shared,
            on_release: Default::default(),
            meter: Default::default(),
            saving: Default::default(),
            lost,
            shares: Default::default(),
            ends: Default::default(),
            starting: Default::default(),
            promising: Default::default(),
            care: Default::default(),
            ups: Default::default(),
            mirror: Default::default(),
            devices: Default::default(),
            captures: Default::default(),
            setup,
            downloads,
            uploads: Default::default(),
            drives: Default::default(),
            rollouts: Default::default(),
            folders: Default::default(),
            origins: Default::default(),
            processors: Default::default(),
            queues: Default::default(),
            bases: Default::default(),
            weighing: Default::default(),
            doubting: Default::default(),
        });
        if let Err(e) = m.finish_handing() {
            eprintln!("Warning: a disk was being given to another machine and it could not be finished: {}", e.message);
        }
        m.look_for_shared_disks();
        Ok(m)
    }

    fn vm_dir(&self, id: u32) -> PathBuf {
        self.data.join("vms").join(id.to_string())
    }

    pub fn iso_dir(&self) -> PathBuf {
        self.data.join("iso")
    }

    fn entry(&self, id: u32) -> Result<Arc<Entry>> {
        let vms = self.vms.read().unwrap();
        vms.get(&id).cloned().ok_or_else(|| Error::not_found(format!("Machine {id} does not exist")))
    }

    /// Whether it is still the one that has its number.
    fn is_current(&self, e: &Entry) -> bool {
        self.entry(e.vm().id).is_ok_and(|x| std::ptr::eq(&*x, e))
    }

    /// Its turn to be changed. While this waited it may have been deleted, and its number may be of
    /// another machine by now.
    async fn turn_of<'a>(&self, e: &'a Entry) -> Result<tokio::sync::MutexGuard<'a, ()>> {
        // Whoever has the turn may wait for the guest, and the guest would be waiting for its disk.
        let ending = tokio::time::timeout(move_disk::ENDS, e.ending.read()).await;
        let _ending = ending.map_err(|_| Error::conflict("The move of a disk of this machine is about to end: try again in a moment"))?;
        let op = self.lock(e).await?;
        e.require_read()?;
        e.require_seen()?;
        Ok(op)
    }

    /// The same for what only concerns its process, which can be done without knowing what it is.
    async fn power_turn_of<'a>(&self, e: &'a Entry) -> Result<tokio::sync::MutexGuard<'a, ()>> {
        let _soon = guest::Hurry::new(e);
        self.lock(e).await
    }

    async fn lock<'a>(&self, e: &'a Entry) -> Result<tokio::sync::MutexGuard<'a, ()>> {
        let op = e.op.lock().await;
        if self.is_current(e) { Ok(op) } else { Err(Error::not_found(format!("Machine {} does not exist", e.vm().id))) }
    }

    fn entries(&self) -> Vec<Arc<Entry>> {
        self.vms.read().unwrap().values().cloned().collect()
    }

    pub(crate) fn every_vm(&self) -> Vec<Vm> {
        self.entries().iter().map(|e| e.vm()).collect()
    }

    pub(crate) fn names(&self) -> Vec<(u32, String)> {
        self.vms.read().unwrap().iter().map(|(id, e)| (*id, e.vm().settings.name)).collect()
    }

    fn save(&self, entry: &Entry, mut vm: Vm) -> Result<()> {
        entry.require_read()?;
        // Its number may be of another one later.
        if vm.identity.is_none() {
            vm.identity = crate::auth::random_hex(16).ok();
        }
        write_atomic(&self.vm_dir(vm.id).join("config.json"), &serde_json::to_vec_pretty(&vm)?)?;
        *entry.vm.write().unwrap() = vm;
        self.check_ports();
        Ok(())
    }

    fn view_of(&self, entry: &Entry) -> VmView {
        let [damaged, unchecked, doubtful] = entry.failed_disks();
        let mut vm = entry.vm();
        let changes = hot::changes(&vm);
        let revision = careful::revision(&vm);
        // Its place says whether a disk has a serial number inside.
        let serials = (0..vm.disks.len()).map(|i| qemu::disk_serial(&vm, i)).collect();
        let stays = (0..vm.disks.len()).map(|i| hot::disk_stays(&vm, i)).collect();
        vm.hide_places();
        let guest = vm.guest.take().map(|g| g.view());
        let rt = entry.runtime();
        let busy = entry.busy.lock().unwrap().clone();
        let progress = |job| busy.as_ref().filter(|b| b.job == job).map(|b| b.view());
        VmView {
            revision,
            macs: vm.settings.networks.iter().map(|c| vm.mac(c)).collect(),
            next_macs: vm.next.as_ref().map(|n| n.networks.iter().map(|c| vm.mac(c)).collect()),
            ipv6: Some(self.addresses6(&vm)).filter(|l| l.iter().any(Option::is_some)),
            waiting: self.is_waiting(vm.id),
            status: rt.as_ref().map_or("stopped".into(), |r| r.status.clone()),
            cpu_percent: rt.as_ref().map_or(0.0, |r| (r.cpu / vm.settings.cores as f32).min(100.0)),
            memory_used: rt.as_ref().map_or(0, |r| r.memory),
            started: rt.as_ref().map(|r| r.started).filter(|s| *s > 0),
            suspended: entry.memory_view(),
            backup: progress(backup::Job::Backup),
            clone: progress(backup::Job::Clone),
            export: entry.export.lock().unwrap().as_ref().map(|x| x.view()),
            disk_move: progress(backup::Job::Move),
            restoring: progress(backup::Job::Restore),
            arriving: entry.arriving_view(),
            sharing: entry.sharing_view(),
            copies: self.copies_view(&vm),
            apart: entry.apart_view(),
            had: entry.had_view(),
            restored: entry.restored.read().unwrap().as_ref().map(|r| r.0.clone()),
            unread: entry.unread(),
            problem: rt.as_ref().and_then(|_| entry.problem.lock().unwrap().as_ref().map(|p| p.text.clone())),
            problem_stays: rt.is_some() && entry.problem.lock().unwrap().as_ref().is_some_and(storage::Fault::is_drive),
            problem_unknown: rt.is_some() && entry.problem.lock().unwrap().as_ref().is_some_and(|p| p.unknown),
            damaged,
            before_repair: entry.before_repair(),
            unchecked,
            doubtful,
            copy_flaw: entry.known_flaw(),
            guest,
            agent: entry.guest_view(),
            security_fixed: self.security_fixed(vm.id),
            old_keys: self.old_keys(entry, &vm),
            tpm_lost: entry.tpm_lost.load(Ordering::Relaxed),
            unlocked_in: self.unlocked_in(entry),
            folder_trouble: entry.folder_trouble(),
            level: rt.as_ref().and_then(|r| r.level.as_ref()).map(|l| json!({ "id": l.id, "text": crate::cpu::generation(&l.id).map(|g| g.text) })),
            confinement: rt.map(|r| r.confinement.unwrap_or_else(|| Report::none("Started by a version of Oxhive without confinement: shut the machine down and start it"))),
            share: entry.share_view(),
            ended: entry.ended_by_system(),
            lost: entry.lost.lock().unwrap().clone().filter(|_| entry.runtime().is_none()),
            ended_by: entry.ended_view(),
            migration: entry.migration(self),
            protected: entry.ha.is_marked(),
            device_states: entry.device_states(&vm),
            aside: entry.aside().map(|(done, total)| json!({ "done": done, "total": total })),
            numbers: (0..vm.disks.len()).map(|i| vm.number(i)).collect(),
            serials,
            stays,
            changes,
            unsettled: entry.hot.view(),
            vm,
        }
    }

    pub fn list(&self) -> Vec<VmView> {
        self.entries().iter().map(|e| self.view_of(e)).collect()
    }

    pub fn view(&self, id: u32) -> Result<VmView> {
        Ok(self.view_of(&*self.entry(id)?))
    }

    pub fn node(&self) -> Value {
        let (could, besides, room) = self.all_together();
        let sys = self.sys.lock().unwrap();
        let (memory, free) = crate::process::memory(&sys);
        json!({
            "hostname": System::host_name(),
            "os": System::long_os_version(),
            "uptime": System::uptime(),
            "cores": sys.cpus().len(),
            "cpu_percent": self.busy.lock().unwrap().percent(),
            "memory_total": memory,
            "memory_used": memory - free,
            // All that runs, if it used what it has: see `promises.rs`.
            "memory_could": could,
            "memory_besides": besides,
            "memory_room": room,
            // What of it can be given to machines, and why it is not all.
            "for_machines": self.room_of(&sys).memory(),
            "version": env!("CARGO_PKG_VERSION"),
            "uefi_supported": self.tools.uefi.is_some(),
            // It understands `hardware_address` in a network card.
            "card_addresses": true,
            // Whether it takes back the memory that the guests have free.
            "memory_returns": cfg!(target_os = "linux"),
            // The nodes that could not receive a machine that does it while it runs.
            "memory_returns_not_in": self.without_returns(),
            // Its image is for Intel and AMD.
            "android": (crate::arm::OWN != Arch::Aarch64).then(|| json!({ "name": android::NAME })),
            "arm": { "missing": self.tools.arm.missing(Arch::Aarch64), "translated": crate::arm::OWN != Arch::Aarch64,
                // Of 32 bits, whole or only its programs.
                "small": { "missing": self.tools.arm.missing(Arch::Arm), "translated": !crate::arm::owns(Arch::Arm) }, "fast": crate::arm_linux::systems() },
            // `translates`: also the machines of its own kind, because there is no KVM.
            "processor": { "own": crate::arm::OWN, "missing": self.tools.missing(), "translates": self.translates(crate::arm::OWN) },
            "bridge_supported": cfg!(target_os = "linux"),
            "security": self.security_support(),
            "confinement": self.tools.confine,
            "nfs": crate::nfs::identity(),
        })
    }

    /// Usage of the node and of each VM over the last minutes.
    pub fn history(&self) -> Value {
        let vms: BTreeMap<u32, Usage> =
            self.entries().iter().map(|e| (e.vm().id, e.usage.lock().unwrap().clone())).collect();
        json!({ "interval": SAMPLE_SECS, "node": *self.usage.lock().unwrap(), "vms": vms })
    }

    fn sample(&self) {
        let (cpu, memory) = {
            let sys = self.sys.lock().unwrap();
            let (total, free) = crate::process::memory(&sys);
            (self.busy.lock().unwrap().percent(), (total - free) as f32 / total.max(1) as f32 * 100.0)
        };
        self.usage.lock().unwrap().push(cpu, memory);
        for e in self.entries() {
            let v = self.view_of(&e);
            let memory = v.memory_used as f32 / (v.vm.settings.memory_mib << 20) as f32 * 100.0;
            e.usage.lock().unwrap().push(v.cpu_percent, memory);
        }
    }

    // ---- Processes ----

    /// CPU, memory and start time if `pid` is still a QEMU process.
    #[cfg(target_os = "linux")]
    fn probe(&self, pid: u32) -> Option<(f32, u64, u64)> {
        let (cpu, p) = self.by_process.of(pid)?;
        p.name.starts_with("qemu-system").then_some((cpu, p.memory, p.started))
    }

    #[cfg(not(target_os = "linux"))]
    fn probe(&self, pid: u32) -> Option<(f32, u64, u64)> {
        let pid = Pid::from_u32(pid);
        let mut sys = self.sys.lock().unwrap();
        let kind = ProcessRefreshKind::nothing().with_cpu().with_memory();
        sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), true, kind);
        let p = sys.process(pid).filter(|p| crate::process::runs(p))?;
        p.name().to_string_lossy().starts_with("qemu-system").then(|| (p.cpu_usage(), p.memory(), p.start_time()))
    }

    fn clear_runtime(&self, entry: &Entry, pid: u32) {
        let mut rt = entry.runtime.write().unwrap();
        // It may have been restarted with another process in the meantime.
        if rt.as_ref().is_some_and(|r| r.pid == pid) {
            let dir = self.vm_dir(entry.vm().id);
            let _ = std::fs::remove_file(dir.join("runtime.json"));
            // A confined QEMU cannot delete its sockets.
            if let Some(Endpoint::Unix(path)) = rt.as_ref().map(|r| &r.qmp) {
                let _ = std::fs::remove_file(path);
                let _ = std::fs::remove_file(crate::agent::socket_path(&dir));
                let _ = std::fs::remove_file(qemu::tools_path(&dir));
                let _ = std::fs::remove_file(qemu::text_path(&dir));
            }
            let since = rt.as_ref().map_or(0, |r| r.started);
            self.close_folders(rt.take().map(|r| r.folders).unwrap_or_default());
            *entry.folders.lock().unwrap() = Default::default();
            let proof = self.note_end(entry, pid, since, entry.ha.has_passed());
            self.has_ended(entry, Some(pid), proof);
            self.share_again();
            entry.forget_guest();
            entry.hot.forget();
            entry.text.close();
            entry.port.close();
            self.check_ports();
            entry.tpm_lost.store(false, Ordering::Relaxed);
            if entry.vm().settings.tpm {
                tokio::spawn(async move { tpm::settle(&dir).await });
            }
        }
    }

    /// Updates the status and metrics of a VM.
    async fn refresh(&self, entry: &Entry) {
        self.refresh_within(entry, Duration::ZERO).await;
    }

    /// `patience` is for whoever has just changed how it is and has to leave it said, although another one be asking.
    async fn refresh_within(&self, entry: &Entry, patience: Duration) {
        let Some(rt) = entry.runtime() else { return };
        let Some((cpu, memory, started)) = self.probe(rt.pid) else {
            // The last thing it said, if nobody has read it.
            // Whoever is using the connection will soon find that nobody answers.
            if entry.ha.is_followed() && let Ok(mut c) = tokio::time::timeout(Duration::from_secs(5), entry.qmp.lock()).await && c.switched_off().await {
                entry.ha.expect(Some(ha::Off::Asked));
            }
            // Whoever waits for its process says how it ended a moment later.
            for _ in 0..100 {
                if !entry.is_to_be_heard(rt.pid) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            return self.clear_runtime(entry, rt.pid);
        };
        if rt.held {
            // Nobody answers there.
            *entry.problem.lock().unwrap() = Some(storage::Fault { text: ha::HELD.into(), failed: false, unknown: false, away: false, disks: vec![], moved: vec![] });
            if let Some(r) = entry.runtime.write().unwrap().as_mut()
                && r.pid == rt.pid
            {
                (r.cpu, r.memory, r.started, r.status) = (cpu, memory, started, "paused".into());
            }
            return;
        }
        entry.ends.alone.store(false, Ordering::Relaxed);
        let vm = entry.vm();
        let no_tpm = vm.settings.tpm && !tpm::alive(&self.vm_dir(vm.id));
        // If QEMU is busy with a long command, the last status stays: the other VMs do not wait.
        let status = match tokio::time::timeout(patience, entry.qmp.lock()).await {
            Err(_) => rt.status,
            Ok(mut c) => {
                let status = match c.execute(&rt.qmp, "query-status", None).await {
                    Ok(v) => v["status"].as_str().unwrap_or("unknown").to_string(),
                    Err(_) => unknown(),
                };
                if c.unplugged() {
                    entry.hot.look();
                }
                // Whoever has just not answered is asked nothing else, and nothing here waits for long: the look at all the others waits for this one.
                let answers = status != unknown();
                // A process never changes its version.
                let known = entry.flaw.lock().unwrap().as_ref().is_some_and(|(pid, _)| *pid == rt.pid);
                if answers && !known && let Ok(Ok(v)) = tokio::time::timeout(Duration::from_secs(5), c.execute(&rt.qmp, "query-version", None)).await {
                    *entry.flaw.lock().unwrap() = Some((rt.pid, flaws::faults(&v)));
                }
                if answers && entry.clock.lock().unwrap().is_none_or(|t| t.elapsed() >= clock::EVERY) {
                    *entry.clock.lock().unwrap() = Some(Instant::now());
                    let _ = tokio::time::timeout(Duration::from_secs(5), self.follow_zone(entry, &mut c, &rt.qmp)).await;
                }
                let paused_itself = status == "io-error";
                let problem = if paused_itself {
                    let blocks = c.execute(&rt.qmp, "query-block", None).await.unwrap_or_default();
                    let found = if entry.waits_for_its_reader(&blocks, c.errors()) {
                        let moved = entry.problem.lock().unwrap().as_ref().map(|p| p.moved.clone()).unwrap_or_default();
                        entry.arriving_problem().map(|text| storage::Fault { text, failed: false, unknown: false, away: false, disks: vec![], moved })
                    } else {
                        entry.fault(&blocks, c.errors())
                    };
                    if let Some(f) = found.as_ref().filter(|f| f.is_drive()) {
                        self.note_failed(entry, f);
                        self.spoil_failed(entry, c.errors());
                    }
                    found
                } else {
                    if status == "running" {
                        entry.is_seen_running();
                    }
                    None
                };
                *entry.problem.lock().unwrap() = problem;
                let status = if paused_itself { "paused".into() } else { status };
                // While nobody else can ask. Written at the end, after what takes a while, it hid that one that was waking up already ran.
                if let Some(r) = entry.runtime.write().unwrap().as_mut()
                    && r.pid == rt.pid
                {
                    r.status.clone_from(&status);
                }
                status
            }
        };
        if status != unknown() {
            // If QEMU is busy, the next time.
            let _ = tokio::time::timeout(Duration::from_secs(1), self.follow_text(entry)).await;
            let _ = tokio::time::timeout(Duration::from_secs(1), self.hold_tools(entry)).await;
        }
        self.look_at_folders(entry, &rt.folders, status != unknown()).await;
        // If QEMU still answers, it did not end with it. It cannot connect to another one, so all
        // that can be done is to say it.
        if no_tpm && status != unknown() && !entry.tpm_lost.swap(true, Ordering::Relaxed) {
            eprintln!("Warning: the TPM of machine {} has stopped; restart the machine", vm.id);
        }
        if let Some(r) = entry.runtime.write().unwrap().as_mut()
            && r.pid == rt.pid
        {
            (r.cpu, r.memory, r.started) = (cpu, memory, started);
        }
    }

    /// Discards inherited runtime data whose PID now belongs to something else.
    async fn adopt(&self) {
        // All at once: one with a drive that does not answer must not hold up the rest.
        join_all(self.entries().iter().map(|e| self.adopt_one(e))).await;
    }

    async fn adopt_one(&self, e: &Entry) {
        if let Some(rt) = e.runtime() {
            if self.probe(rt.pid).is_none() {
                // It ended while nobody was looking.
                e.ha.expect(Some(ha::Off::Idle));
                self.clear_runtime(e, rt.pid);
            } else if rt.held {
                // Its process is the same, so it still is. If not, it is made so again.
                if let Err(err) = self.freeze(rt.pid).await {
                    eprintln!("Warning: machine {}: {}", e.vm().id, err.message);
                }
            } else if let Ok(v) = e.qmp("query-name", None).await
                && v["name"] != process_name(e.vm().id)
            {
                self.clear_runtime(e, rt.pid);
            } else if let Err(err) = e.unbrake().await {
                eprintln!("Warning: machine {}: {err:#}", e.vm().id);
            }
        }
        self.adopt_guard(e).await;
        // A backup or a move that the previous server left halfway.
        let _op = e.op.lock().await;
        // Of one that cannot be read, what was left halfway waits with the rest.
        if e.require_read().is_ok() {
            if let Err(err) = self.settle_memory(e).await {
                eprintln!("Warning: the memory of machine {}: {}", e.vm().id, err.message);
            }
            if let Err(err) = self.settle_moments(e).await {
                eprintln!("Warning: the snapshots with memory of machine {}: {}", e.vm().id, err.message);
            }
        }
        if e.require_idle().is_ok()
            && let Err(err) = self.release(e).await
        {
            eprintln!("Warning: machine {}: {}", e.vm().id, err.message);
        }
        e.hot.look();
    }

    pub async fn monitor(self: Arc<Self>) {
        self.adopt().await;
        let (mut sampled, mut looked) = (Instant::now(), Instant::now());
        loop {
            {
                let mut sys = self.sys.lock().unwrap();
                self.busy.lock().unwrap().look(&mut sys);
                sys.refresh_memory();
            }
            join_all(self.entries().iter().map(|e| self.refresh(e))).await;
            self.settle_devices_soon();
            self.renew_failed();
            self.look_at_doubtful();
            self.look_at_all_memory();
            self.tell_names();
            if sampled.elapsed() >= Duration::from_secs(SAMPLE_SECS) {
                sampled = Instant::now();
                self.sample();
            }
            if looked.elapsed() >= Duration::from_secs(5) {
                self.read_again().await;
                self.shorten_logs();
                looked = Instant::now();
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }

    /// Those of what runs now: the others begin again when they start.
    fn shorten_logs(&self) {
        for e in self.entries().iter().filter(|e| e.runtime().is_some()) {
            let dir = self.vm_dir(e.vm().id);
            for name in ["qemu.log", "tpm.log", tpm::LOG] {
                if let Err(err) = shorten(&dir.join(name)) {
                    eprintln!("Warning: {name} of machine {} is too long and could not be shortened: {err}", e.vm().id);
                }
            }
        }
    }

    /// Releases the QEMU connections and the storage locations so that another process can take control.
    pub async fn disconnect(&self) {
        self.copies.cancel();
        self.trials.cancel();
        self.leave_arrivals().await;
        self.release_guests().await;
        self.save_usage().await;
        for e in self.entries() {
            e.qmp.lock().await.close();
        }
        self.storage.unlock().await;
    }

    // ---- Creation and configuration ----

    pub fn is_location(&self, name: &str) -> bool {
        self.storage.site(Some(name)).is_ok()
    }

    pub fn is_iso(&self, name: &str) -> bool {
        crate::model::is_safe_name(name, 255) && self.iso_dir().join(name).is_file()
    }

    fn check_iso(&self, s: &Settings) -> Result<()> {
        match &s.iso {
            Some(iso) if !self.iso_dir().join(iso).is_file() => Err(Error::bad(format!("ISO {iso} does not exist"))),
            _ => Ok(()),
        }
    }

    async fn create_disk(self: &Arc<Self>, dir: &Path, index: usize, name: &str, disk: &NewDisk) -> Result<storage::NewFile> {
        let new = self.allot(dir, index, name, disk.size_gib, disk.location.as_deref(), disk.encrypted == Some(true)).await?;
        let key = if disk.encrypted == Some(true) { Some(self.new_key(disk.location.as_deref()).await?) } else { None };
        self.create_image(&new.path, Some(disk.size_gib << 30), None, key).await?;
        Ok(new)
    }

    fn pick_id(&self, id: Option<u32>) -> Result<u32> {
        // A link to a drive that is away keeps its number too.
        let nothing = |id: u32| std::fs::symlink_metadata(self.vm_dir(id)).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
        let free = |id: u32| !self.vms.read().unwrap().contains_key(&id) && nothing(id);
        match id {
            Some(id) if !(MIN_ID..=MAX_ID).contains(&id) => Err(Error::bad(format!("The id must be between {MIN_ID} and {MAX_ID}"))),
            Some(id) if !free(id) => Err(Error::conflict(format!("Id {id} is already in use"))),
            Some(id) => Ok(id),
            None => (MIN_ID..=MAX_ID).find(|id| free(*id)).ok_or_else(|| Error::conflict("No free ids left")),
        }
    }

    /// Also of one that is being deleted and is no longer on the list.
    pub fn name_of(&self, id: u32) -> Option<String> {
        let gone = || serde_json::from_slice::<Vm>(&std::fs::read(self.vm_dir(id).join("config.json")).ok()?).ok();
        self.entry(id).ok().map(|e| e.vm()).or_else(gone).map(|v| v.settings.name).or_else(|| self.known_box(id).map(|v| v.settings.name))
    }

    pub fn on_release(&self, f: Release) {
        let _ = self.on_release.set(f);
    }

    /// To be called while the folder of the machine still keeps its id: whoever had access to
    /// this machine must not get it to the next one, even if the server dies here.
    async fn release_id(&self, id: u32) -> Result<()> {
        self.trials.forget_machine(id)?;
        self.is_ending(id);
        match self.on_release.get().cloned() {
            Some(f) => tokio::task::spawn_blocking(move || f(id)).await?,
            None => Ok(()),
        }
    }

    /// Whatever this node still has written about a number is not of the machine that gets it now: its folder may be
    /// gone without having been deleted here. On disk before anybody can see the new one, and without it there is none.
    /// With `create` held, or once its folder keeps the number. Never when the server starts: a drive may be late.
    pub(super) async fn begin_number(&self, id: u32) -> Result<()> {
        self.cancel_autostart(id);
        self.release_id(id).await
    }

    pub async fn create(self: &Arc<Self>, id: Option<u32>, mut settings: Settings, disks: Vec<NewDisk>) -> Result<u32> {
        door::settings(None, &mut settings)?;
        settings.validate()?;
        self.check_iso(&settings)?;
        self.check_security(&settings)?;
        settings.arch = settings.arch.filter(|a| *a != Arch::X86_64);
        settings.check_secure_memory(None)?;
        settings.settle_resources(None);
        settings.settle_give_back(None, self.without_returns().is_empty())?;
        settings.settle_nested(None);
        settings.settle_os(None)?;
        settings.settle_processor(None);
        promises::check_written(&settings, None)?;
        if disks.len() > MAX_DISKS {
            return Err(Error::bad(format!("At most {MAX_DISKS} disks")));
        }
        if disks.iter().any(|d| d.at(None).encrypted != disks[0].at(None).encrypted) {
            return Err(Error::bad(ALL_OR_NONE));
        }
        disks.iter().try_for_each(|d| settings.arch().check_bus(d.bus).and_then(|_| d.at(None).validate()))?;
        settings.number_cards(&[]);

        // The folder keeps the id, so others can be created meanwhile.
        let guard = self.create.lock().await;
        let id = self.pick_id(id)?;
        let dir = self.vm_dir(id);
        std::fs::create_dir(&dir)?;
        drop(guard);
        let mut files = vec![];
        let build = async {
            self.begin_number(id).await?;
            for (i, d) in disks.iter().enumerate() {
                files.push(self.create_disk(&dir, i, &settings.name, d).await?);
            }
            let disks = disks.iter().zip(&files).map(|(d, f)| d.at(f.place.clone())).collect();
            let mut vm = Vm { id, identity: None, settings, disks, detached: vec![], shape: None, address_of: None, template: false, guest: None, next: None, isolated: None, devices: vec![], clock: None, tpm_place: None };
            self.new_macs(&mut vm);
            let _addresses = self.hold_addresses();
            let mut cards = std::mem::take(&mut vm.settings.networks);
            self.settle_addresses(&vm, &card_address::Before { now: &[], seen: &[], on: false }, &mut cards)?;
            vm.settings.networks = cards;
            vm.seat_new();
            vm.shape = self.shape_for(&vm);
            let entry = Entry::new(vm.clone(), None);
            self.save(&entry, vm)?;
            self.vms.write().unwrap().insert(id, entry);
            Ok(())
        };
        match build.await {
            Ok(()) => {
                self.check_ports();
                Ok(id)
            }
            Err(e) => {
                // We have just created this folder ourselves.
                let _ = std::fs::remove_dir_all(&dir);
                Err(e)
            }
        }
    }

    /// With `wait`, what cannot change while it runs is kept for its next start.
    pub async fn update(&self, id: u32, settings: Settings, wait: bool) -> Result<()> {
        let e = self.entry(id)?;
        let _op = self.turn_of(&e).await?;
        self.update_held(&e, settings, wait).await
    }

    /// The folders of the node need a permission of their own: they never come with the rest of the settings.
    /// Those that it has, or that wait for its next start, may come back as they were.
    pub fn check_same_folders(&self, id: u32, settings: &Settings) -> Result<()> {
        let vm = self.entry(id)?.vm();
        let known = |s: &Settings| s.folders == settings.folders;
        if settings.folders.is_none() || known(&vm.settings) || vm.next.as_ref().is_some_and(known) {
            return Ok(());
        }
        Err(Error::bad("The folders of the node are not changed with the rest of the settings, but in “Folders of the node”"))
    }

    /// With `op` held.
    async fn update_held(&self, e: &Entry, mut settings: Settings, wait: bool) -> Result<()> {
        let vm = e.vm();
        self.check_same_folders(vm.id, &settings)?;
        // Those that wait for the next start, unless this is about how it is now.
        let own = &vm.next.as_ref().filter(|_| wait || e.runtime().is_none()).unwrap_or(&vm.settings).folders;
        settings.folders = own.clone();
        self.update_with(e, settings, wait).await
    }

    /// The same, with the folders that come.
    async fn update_with(&self, e: &Entry, mut settings: Settings, wait: bool) -> Result<()> {
        // Against what it has now that nobody else is changing it, and not when it was asked for.
        door::settings(Some(&e.vm().settings), &mut settings)?;
        settings.validate()?;
        let id = e.vm().id;
        e.require_not_handed()?;
        self.require_free(e)?;
        let vm = e.vm();
        if vm.isolated.is_some() && !settings.networks.is_empty() {
            return Err(Error::conflict("This machine is isolated until somebody decides that it can be connected: do that first"));
        }
        if settings.boot == Boot::Device && ![Some(&vm.settings), vm.next.as_ref()].into_iter().flatten().any(|s| s.boot == Boot::Device) && !vm.devices.iter().any(Held::may_start) {
            return Err(Error::conflict("It cannot start first from a device of the node: it has none that holds a system, such as a USB drive, an NVMe drive or a drive controller"));
        }
        settings.keep_arch_of(&vm.settings)?;
        settings.settle_resources(vm.settings.resources);
        settings.settle_give_back(Some(&vm.settings), true)?;
        settings.settle_nested(Some(&vm.settings));
        settings.settle_os(Some(&vm.settings))?;
        settings.settle_processor(Some(&vm.settings));
        vm.check_place_to_give(&settings)?;
        settings.number_cards(&vm.settings.networks);
        let on = e.runtime().is_some() || e.is_suspended();
        let wait = wait && on;
        let _addresses = self.hold_addresses();
        self.settle_addresses(&vm, &card_address::Before { now: &vm.settings.networks, seen: &careful::in_front(&vm, wait).networks, on }, &mut settings.networks)?;
        vm.seat_cards(&mut settings)?;
        promises::check_written(&settings, Some(&vm.settings))?;
        // The name, automatic start, tags, note, resources and which system it carries do not concern QEMU, so they can be changed at any time.
        let labels = vm.settings.with_labels_of(&settings);
        if settings != labels {
            self.check_iso(&settings)?;
            if !wait {
                e.require_stopped()?;
            }
        }
        let security = |s: &Settings| (s.secure_boot, s.tpm);
        if security(&settings) != security(&vm.settings) {
            if self.security_fixed(id) {
                return Err(Error::conflict("The machine has already started: change Secure Boot and the TPM separately, in its firmware security"));
            }
            self.check_security(&settings)?;
        }
        settings.check_secure_memory(Some(&vm.settings)).or_else(|e| vm.next.as_ref().map_or(Err(e), |n| settings.check_secure_memory(Some(n))))?;
        if settings.autostart.is_none() {
            self.cancel_autostart(id);
        }
        // Changing only its tags forgets nothing that was waiting.
        let next = match &vm.next {
            _ if wait => (settings != labels).then_some(settings.clone()),
            Some(n) if on => Some(n.with_labels_of(&settings)),
            _ => None,
        };
        let after = Vm { settings: if wait { labels } else { settings }, next, ..vm.clone() };
        let changed = crate::join::changed(&careful::in_front(&vm, on), &careful::in_front(&after, on));
        {
            let _grown = if e.runtime().is_some() { Some(self.may_grow(&vm, &after)?) } else { None };
            self.save(e, after)?;
        }
        crate::audit::note("changed", changed);
        self.share_out();
        // The limits of its disks, which are in QEMU, and those of its cards, which are in the network module.
        self.share_again();
        self.check_ports();
        Ok(())
    }

    pub async fn delete(self: &Arc<Self>, id: u32) -> Result<()> {
        let e = self.entry(id)?;
        let _op = self.turn_of(&e).await?;
        // Before asking to switch it off: that would be for nothing.
        self.require_unlinked(id)?;
        self.require_no_copies(&e.vm())?;
        e.require_off()?;
        e.require_settled()?;
        self.require_none_given(id)?;
        if !e.vm().detached.is_empty() {
            return Err(Error::conflict("This machine has detached disks, which would be deleted with it: attach them to another machine, or delete them first"));
        }
        // Those in other locations are deleted once the machine is gone, as soon as they can be.
        self.end_arrival(&e).await?;
        let before = e.restored.read().unwrap().as_ref().map(|r| r.1.clone());
        let _held = (self.hold_disks(&e.vm())?, before.map(|b| self.hold_disks(&b)).transpose()?);
        self.cancel_autostart(id);
        tpm::settle(&self.vm_dir(id)).await;
        let history = e.meter.history.hold().await?;
        self.is_ending(id);
        // Once it is not in the list, the module takes it out of them and nobody knows.
        let groups = if net_groups::has_card(&e.vm()) { self.groups_asked(id).await } else { None };
        // Removed from the list first so that nobody starts it half-deleted.
        self.vms.write().unwrap().remove(&id);
        if let Err(err) = self.release_backups(&e.vm(), groups).and(self.release_id(id).await) {
            self.vms.write().unwrap().insert(id, e.clone());
            return Err(err);
        }
        let dir = self.vm_dir(id);
        if let Err(err) = tokio::task::spawn_blocking(move || storage::remove_folder(&dir)).await.unwrap_or_else(|e| Err(std::io::Error::other(e))) {
            if self.vm_dir(id).join("config.json").exists() {
                self.vms.write().unwrap().insert(id, e.clone());
            }
            return Err(err.into());
        }
        history.end();
        self.check_ports();
        Ok(())
    }

    pub async fn add_disk(self: &Arc<Self>, id: u32, mut disk: NewDisk) -> Result<()> {
        disk.at(None).validate()?;
        let e = self.entry(id)?;
        self.settle_handing().await?;
        let _op = self.turn_of(&e).await?;
        self.require_changeable_disks(&e).await?;
        let mut vm = e.vm();
        vm.settings.arch().check_bus(disk.bus)?;
        disk.encrypted = disk.encrypted.or(vm.encrypted());
        let number = vm.free_number(disk.bus)?;
        // Only the location counts here: its file does not exist yet.
        self.check_room_for(&e, &disk.at(disk.location.clone().map(|location| crate::model::Place { location, ..Default::default() })))?;
        let new = self.create_disk(&self.vm_dir(id), number.into(), &vm.settings.name, &disk).await?;
        vm.detached.push(Detached { disk: Disk { number: Some(number), ..disk.at(new.place.clone()) }, since: now() });
        self.save(&e, vm)?;
        let done = self.attach_held(&e, number.into()).await;
        // With a place, QEMU may have it: nobody deletes it until that is known.
        if done.is_err() && e.vm().detached.iter().any(|d| d.disk.number == Some(number) && d.disk.seat.is_none()) {
            // It has nothing inside yet.
            let mut vm = e.vm();
            vm.detached.retain(|d| d.disk.number != Some(number));
            self.save(&e, vm)?;
        }
        done
    }

    pub async fn resize_disk(&self, id: u32, number: usize, size_gib: u64) -> Result<()> {
        let e = self.entry(id)?;
        self.settle_handing().await?;
        let _op = self.turn_of(&e).await?;
        self.require_changeable_disks(&e).await?;
        let mut vm = e.vm();
        let index = vm.position(number)?;
        let disk = vm.disks.get_mut(index).ok_or_else(|| Error::not_found("That disk does not exist"))?;
        if size_gib <= disk.size_gib {
            return Err(Error::bad("Disks can only grow"));
        }
        disk.size_gib = size_gib;
        disk.validate()?;
        self.require_room_to_grow(&e, &e.vm(), index, size_gib).await?;
        self.widen(&e, &vm, index, 0).await?;
        if e.runtime().is_some() {
            // Its new part gets its blocks as it is written.
            self.no_longer_whole(&self.disk_file(&vm, index)?).await?;
            let asked = e.qmp("block_resize", Some(json!({ "device": qemu::disk_name(&vm, index), "size": size_gib << 30 }))).await;
            // If its new size is not written down here, it is found out later.
            e.hot.look();
            asked?;
            return self.save(&e, vm);
        }
        let drive = self.drive(number, self.disk_file(&vm, index)?).await?;
        let size = format!("{size_gib}G");
        let blocks = if drive.keeps { "--preallocation=full" } else { "--preallocation=off" };
        self.img_kept(&drive, ["resize".as_ref(), "-q".as_ref(), "-f".as_ref(), "qcow2".as_ref(), blocks.as_ref(), drive.path.as_os_str(), size.as_ref()]).await?;
        self.save(&e, vm)
    }

    /// Only with the machine off. Whether its system has the driver is known by nobody but whoever asks.
    pub async fn change_bus(&self, id: u32, number: usize, bus: Bus) -> Result<()> {
        let e = self.entry(id)?;
        self.settle_handing().await?;
        let _op = self.turn_of(&e).await?;
        self.require_changeable_disks(&e).await?;
        let mut vm = e.vm();
        if vm.detached.iter().any(|d| d.disk.number.map(usize::from) == Some(number)) {
            return Err(Error::conflict("That disk is detached: attach it first"));
        }
        let index = vm.position(number)?;
        if e.runtime().is_some() {
            return Err(Error::conflict("A disk can only be connected in another way with the machine off: shut it down first"));
        }
        vm.change_bus(index, bus)?;
        self.save(&e, vm)
    }

    // ---- Power ----

    fn endpoint_in(dir: &Path, name: &str) -> anyhow::Result<Endpoint> {
        if cfg!(unix) {
            let path = dir.join(name);
            return Ok(Endpoint::Unix(path.to_string_lossy().into_owned()));
        }
        let l = std::net::TcpListener::bind(("127.0.0.1", 0))?;
        Ok(Endpoint::Tcp(l.local_addr()?.port()))
    }

    /// Another running machine on a shared network with an address of this one. Behind NAT each card is alone.
    fn address_clash(&self, vm: &Vm) -> Option<(u32, String)> {
        let bridged = |v: &Vm| -> Vec<String> {
            v.settings.networks.iter().filter(|c| !matches!(c.network, Network::User { .. })).map(|c| v.mac(c)).collect()
        };
        let mine = bridged(vm);
        let others = self.entries().into_iter().filter(|e| e.is_connected()).map(|e| e.vm());
        others.filter(|o| o.id != vm.id).find_map(|o| bridged(&o).into_iter().find(|m| mine.contains(m)).map(|m| (o.id, m)))
    }

    pub async fn start(self: &Arc<Self>, id: u32) -> Result<()> {
        self.start_for(id, Reader::Anybody).await
    }

    /// For somebody who may know how loaded the node is.
    pub async fn start_told(self: &Arc<Self>, id: u32) -> Result<()> {
        self.start_for(id, Reader::WhoSeesTheNode).await
    }

    /// When nobody is there to read why it did not start.
    async fn start_unseen(self: &Arc<Self>, id: u32) -> Result<()> {
        self.start_for(id, Reader::Nobody).await
    }

    async fn start_for(self: &Arc<Self>, id: u32, reader: Reader) -> Result<()> {
        // From now on whether it runs is up to the user.
        self.cancel_autostart(id);
        self.entry(id)?.guest.returning.store(false, Ordering::SeqCst);
        self.power_on(id, false, reader).await
    }

    /// Its firmware waits a while for whoever wants to choose from what it boots.
    pub async fn start_with_menu(self: &Arc<Self>, id: u32) -> Result<()> {
        let e = self.entry(id)?;
        e.menu.store(true, Ordering::SeqCst);
        let r = self.start(id).await;
        e.menu.store(false, Ordering::SeqCst);
        r
    }

    async fn power_on(self: &Arc<Self>, id: u32, automatic: bool, reader: Reader) -> Result<()> {
        let e = self.entry(id)?;
        let _op = self.turn_of(&e).await?;
        let _begun = e.start.begin();
        if e.runtime().is_some() {
            if automatic {
                return Ok(());
            }
            // Its QEMU may be there only to wait for what is decided about a move.
            e.require_here()?;
            return Err(Error::conflict("The machine is already running"));
        }
        // Checked with `op` held: a stop that came first has already cancelled it.
        if automatic && !self.is_waiting(id) {
            return Err(Error::conflict("Automatic start cancelled"));
        }
        e.require_ours()?;
        e.require_sole()?;
        self.require_not_away(&e).await?;
        self.require_time(&e.vm())?;
        self.bring_up(&e, None, reader).await
    }

    /// With `op` held. A protected machine comes with its deadline, and nobody else starts it.
    async fn bring_up(self: &Arc<Self>, e: &Arc<Entry>, until: Option<u64>, reader: Reader) -> Result<()> {
        let id = e.vm().id;
        e.ha.require_unstuck()?;
        e.require_idle_disks()?;
        self.settle_restore(e)?;
        self.release(e).await?;
        // It may have been deleted while we waited for our turn.
        self.entry(id)?;
        self.require_free(e)?;
        let wake = self.waking(e).await?;
        let mut vm = e.vm();
        // What waits for its next start is for when it starts from zero.
        if let Some(next) = vm.next.clone().filter(|_| wake.is_none()) {
            match next.validate().and_then(|_| self.check_iso(&next)).and_then(|_| self.check_security(&next)) {
                Ok(_) => {
                    (vm.settings, vm.next) = (next, None);
                    self.save(e, vm.clone())?;
                }
                // Its node failed: better as it was than not at all. The change goes on waiting.
                Err(x) if until.is_some() => eprintln!("Warning: machine {id} starts without the change that was waiting: {}", x.message),
                Err(x) => return Err(Error { message: format!("The settings that were waiting for this start cannot be used: {}. Change them in its settings", x.message), ..x }),
            }
        }
        // A protected one is known to be the only one: the card that others remember is its own.
        if until.is_none() && wake.is_none() {
            self.settle_macs(e, &mut vm)?;
        }
        self.check_iso(&vm.settings)?;
        self.check_security(&vm.settings)?;
        self.check_folders(&vm)?;
        // The memory only fits in the machine that it was.
        let shape = if wake.is_some() { vm.shape } else { self.shape_for(&vm) };
        if wake.is_none() && (vm.settle_seats() || vm.shape != shape) {
            vm.shape = shape;
            self.save(e, vm.clone())?;
        }
        if let Err(e) = vm.settings.check_secure_memory(None) {
            eprintln!("Warning: machine {id}: {}", e.message);
        }
        for f in vm.settings.forwards() {
            if std::net::TcpListener::bind(("127.0.0.1", f.host)).is_err() {
                return Err(Error::conflict(format!("Host port {} is in use", f.host)));
            }
        }

        // Without saying which: whoever starts this one may not be allowed to know about it.
        if !e.is_apart() && let Some((_, mac)) = self.address_clash(&vm) {
            return Err(Error::conflict(format!("Another running machine has the same network address, {mac}")));
        }

        // High availability has less time.
        let limit = Duration::from_secs(if until.is_some() { 3 } else { 15 });
        for l in vm.disks.iter().filter_map(|d| d.place.as_ref()).map(|p| &p.location).collect::<std::collections::BTreeSet<_>>() {
            if let Ok(s) = self.storage.site(Some(l)) {
                self.settle_locks(&s, limit).await;
            }
        }
        // One that wakes up goes on with the TPM that it had.
        if wake.is_none() {
            let shared = until.is_some() || e.ha.is_marked() || self.record_of(e).tpm_waits;
            self.settle_tpm(e, shared).await?;
            vm.tpm_place = e.vm().tpm_place;
        }
        let _place = self.take_place(&vm, reader)?;
        self.open_replicated(&vm, self.ha.epoch_of(&vm)).await?;
        let drives = self.drives_from(&vm, self.ready_arrival(e).await?).await?;
        let seen = self.look_at_failed(e, &vm, &drives, until).await?;
        self.look_in_case(e, &vm, &drives, until, &seen).await?;
        let dir = self.vm_dir(id);
        if wake.is_none() {
            self.prepare_firmware(&vm.settings, &dir)?;
        }
        self.check_devices(e, &vm, until.is_some()).await?;
        let cards = self.take_cards(e, &vm).await?;
        // One that is apart has its cards, connected to nothing.
        let _ports = if e.is_apart() { None } else { self.plug(&mut vm).await? };
        if let Some(mut g) = e.seed() {
            // Kept with the machine, so that wherever it goes its disc is the same. One that wakes up already read it.
            // The one of a copy that is apart is only for now.
            if wake.is_none() && g.set_cards(&vm) && !e.is_apart() {
                vm.guest = Some(g.clone());
                self.save(e, Vm { guest: Some(g.clone()), ..e.vm() })?;
            }
            write_atomic(&qemu::seed_path(&dir), &g.disc_with(&vm, crate::arm::programs))?;
        }
        let with = With { drives: &drives, cards: &cards, wake: wake.as_deref() };
        let mut tries = 0;
        loop {
            tries += 1;
            match self.launch(e, &vm, &dir, &with, until).await {
                Err(err) if tries < 5 && port_taken(&err.message) => {}
                done => {
                    if let (Ok(()), Some(slept)) = (&done, wake.as_ref().and_then(|k| k.slept())) {
                        self.follow_late_clock(e, slept).await;
                    }
                    return done;
                }
            }
        }
    }

    async fn launch(self: &Arc<Self>, e: &Arc<Entry>, vm: &Vm, dir: &Path, with: &With<'_>, until: Option<u64>) -> Result<()> {
        let With { drives, cards, wake } = *with;
        // Wherever each one comes from, in every test that starts a machine.
        #[cfg(test)]
        self.disk_files(vm)?.iter().for_each(|f| assert!(!qcow2::is_lazy(f), "{}", f.display()));
        *e.lost.lock().unwrap() = None;
        e.start.require_wanted()?;
        let endpoint = Self::endpoint_in(dir, "qmp.sock")?;
        let log_path = dir.join("qemu.log");
        let log = new_log(&log_path)?;
        let code = self.firmware(&vm.settings).ok().map(|(code, _)| code.as_path());
        let accel = self.accel_of(&vm.settings);
        let (folders, more) = self.open_folders(vm).await?;
        let mut folders = folders::Open(self, folders);
        let mut reach = Reach { cards: cards.groups(), ..reach::machine(vm, dir, drives, &self.iso_dir(), code, &accel)? };
        let apart = e.is_apart();
        if apart {
            reach.nat = None;
        }
        let nat = reach.nat.clone();
        let mut cmd = Program::qemu(&self.tools.of(vm.settings.arch()), reach);
        cmd.current_dir(dir).note(backup::starting(dir));
        let mut args = match wake {
            Some(k) => k.args(vm, |vm, accel| build_args(vm, dir, drives, &self.iso_dir(), &endpoint, accel, code))?,
            None => build_args(vm, dir, drives, &self.iso_dir(), &endpoint, &accel, code),
        };
        let level = match wake {
            Some(k) => k.level(),
            None => self.level_of(&vm.settings).await?,
        };
        if let Some(l) = level.as_ref().filter(|_| wake.is_none()) {
            crate::cpu::apply(&mut args, l);
        }
        if e.menu.load(Ordering::SeqCst) {
            qemu::open_menu(&mut args);
        }
        if let Some(base) = clock::option(vm) {
            args.extend(["-rtc".into(), base]);
        }
        if apart {
            qemu::connect_to_nothing(&mut args);
        }
        self.note_apart(e, apart)?;
        if qemu::runs_what_it_writes(&args) {
            eprintln!("Warning: machine {} is translated, and its QEMU may write to the memory that it runs: {} is not `advise` here, and without it the machine would be slower (docs/CONFINEMENT.md)", vm.id, qemu::SHARED_PAGES);
        }
        args.extend(cards.args());
        for (i, d) in drives.iter().enumerate() {
            if let Some(key) = &d.key {
                let file = cmd.secret(key)?;
                cmd.args(["-object".into(), format!("secret,id={},file={file}", qemu::key_name(&qemu::disk_name(vm, i)))]);
            }
        }
        cmd.args(args)
            .args(more)
            .stdout(log.try_clone()?)
            .stderr(log)
            .seat(self.seat(&wake.map_or_else(|| vm.clone(), |k| k.with_all_it_had(vm))));
        let devices = until.is_none() && !vm.devices.is_empty();
        if until.is_some() || devices {
            // Its guest does not run until it has a guard, or its devices: it may boot from one.
            cmd.arg("-S");
        }
        e.ha.expect(None);
        let tpm = match &self.tools.swtpm {
            Some(swtpm) if vm.settings.tpm => Some(tpm::start(swtpm, dir, self.tools.confine, self.tpm_beside(vm)?.as_ref()).await?),
            _ => None,
        };
        let (mut child, confinement) = cmd.spawn().await.context("could not run QEMU")?;
        migrate::reached(&self.data, "machine spawned").await;
        let pid = child.id().context("QEMU exited on startup")?;
        let rt = Runtime { pid, qmp: endpoint, status: "starting".into(), cpu: 0.0, memory: 0, started: 0, confinement: Some(confinement), nat, folders: folders.1.clone(), held: false, level };
        if let Err(err) = write_atomic(&dir.join("runtime.json"), &serde_json::to_vec(&rt)?) {
            let _ = child.kill().await;
            return Err(err.into());
        }
        migrate::reached(&self.data, "machine noted").await;
        // Not even what the one before said of its drives: this one has not used them yet.
        *e.qmp.lock().await = Default::default();
        *e.runtime.write().unwrap() = Some(rt);
        e.is_child(pid);
        // From here on whoever clears it closes them.
        folders.1.clear();
        e.devices.begin();
        e.has_cards(cards);
        self.share_again();

        let mut patience = patience::Patience::new(pid, until.is_some());
        e.start.set_aside(if cards.is_empty() { 0 } else { vm.settings.memory_mib });
        let failure = loop {
            if let Some(s) = child.try_wait()? {
                e.heard_end(pid, s);
                let said = qemu::said(&end_of(&log_path));
                // One that a library ends has no words.
                break format!("QEMU exited on startup: {}", if said.is_empty() { format!("it said nothing ({s}). If it began with a change of QEMU or of its libraries, the confinement may refuse them something: docs/CONFINEMENT.md") } else { said });
            }
            // By name: if its port was taken, whoever answers there may be another machine.
            let answers = {
                let mut asked = std::pin::pin!(e.qmp("query-name", None));
                loop {
                    tokio::select! {
                        r = &mut asked => break r.is_ok_and(|v| v["name"] == process_name(vm.id)),
                        // It takes the question long before it can answer it.
                        () = tokio::time::sleep(Duration::from_millis(200)) => if self.gives_up(e, &mut patience) {
                            break false;
                        }
                    }
                }
            };
            #[cfg(all(test, target_os = "linux"))]
            let answers = answers && ha::tests::pretended(&self.data).is_none();
            if answers && !e.start.is_called_off() {
                e.start.has_answered();
                self.share_again();
                let _ = std::fs::remove_file(backup::starting(dir));
                if until.is_some() && let Err(err) = self.let_go(e, dir, pid).await {
                    e.we_end(pid);
                    let _ = child.kill().await;
                    break err.message;
                }
                if let Some(k) = wake && let Err(err) = self.pour(e, k).await {
                    // One that ends by itself has written why, and here it is only known that it does not answer.
                    let itself = tokio::time::timeout(Duration::from_secs(1), child.wait()).await.is_ok();
                    let _ = child.kill().await;
                    let text = if itself { qemu::said(&end_of(&log_path)) } else { String::new() };
                    let said = if text.is_empty() { text } else { format!(". It said: {text}") };
                    let now = if e.is_suspended() { "it is still suspended" } else { "its memory was already spent: it starts from its disks" };
                    break format!("It could not go on where it was, and {now}: {err:#}{said}");
                }
                if devices && let Err(err) = self.plug_devices(e, vm).await {
                    let _ = child.kill().await;
                    break err.message;
                }
                self.follow_text(e).await;
                // Before its system starts.
                self.hold_tools(e).await;
                if let Some(t) = tpm {
                    t.keep();
                }
                let (this, e2) = (self.clone(), e.clone());
                tokio::spawn(async move {
                    if let Ok(s) = child.wait().await {
                        if s.success() {
                            e2.ha.expect(Some(ha::Off::Asked));
                        }
                        e2.heard_end(pid, s);
                    }
                    this.clear_runtime(&e2, pid);
                });
                self.refresh_within(e, Duration::from_secs(2)).await;
                return Ok(());
            }
            if self.gives_up(e, &mut patience) {
                let (late, called_off) = (e.ha.is_late(), e.start.is_called_off());
                if late || called_off {
                    e.ha.expect(Some(if called_off { ha::Off::Asked } else { ha::Off::Ended }));
                }
                // Its guest has not run a single instruction. While its drive hangs not even the kernel can end it,
                // but the order comes before anything else that it could do.
                e.we_end(pid);
                let _ = child.start_kill();
                let ended = tokio::time::timeout(Duration::from_secs(2), child.wait()).await.is_ok();
                #[cfg(all(test, target_os = "linux"))]
                let ended = ended && ha::tests::pretended(&self.data) != Some(false);
                if !ended {
                    e.ha.stuck.store(pid, Ordering::SeqCst);
                    let e2 = e.clone();
                    #[cfg(all(test, target_os = "linux"))]
                    let data = self.data.clone();
                    tokio::spawn(async move {
                        let _ = child.wait().await;
                        #[cfg(all(test, target_os = "linux"))]
                        while ha::tests::pretended(&data) == Some(false) {
                            tokio::time::sleep(Duration::from_millis(20)).await;
                        }
                        e2.ha.stuck.store(0, Ordering::SeqCst);
                    });
                    self.clear_runtime(e, pid);
                    return e.ha.require_unstuck();
                }
                break if called_off { patience::CALLED_OFF } else if late { ha::LATE } else { "QEMU did not answer after starting" }.to_string();
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        };
        self.clear_runtime(e, pid);
        Err(anyhow::anyhow!(failure).into())
    }

    /// Immediate power-off, like pulling the plug. One that was waiting to start just stays off.
    pub async fn stop(&self, id: u32) -> Result<()> {
        let e = self.entry(id)?;
        let was_waiting = self.cancel_autostart(id);
        e.guest.returning.store(false, Ordering::SeqCst);
        let called_off = e.start.call_off();
        let _op = self.power_turn_of(&e).await?;
        e.require_not_handed()?;
        let rt = match e.runtime() {
            Some(rt) => rt,
            None if was_waiting || called_off => return Ok(()),
            None => return Err(Error::conflict("The machine is already stopped")),
        };
        // Its drive may have failed since the last time that anybody looked.
        if let Ok(Ok(Some(f))) = tokio::time::timeout(Duration::from_secs(2), e.failed_drive()).await {
            self.note_failed(&e, &f);
        }
        e.ha.expect(None);
        e.ha.expect(Some(ha::Off::Asked));
        self.power_off(&e, &rt).await
    }

    async fn power_off(&self, e: &Entry, rt: &Runtime) -> Result<()> {
        if rt.held {
            // What QEMU has in its memory for the disk must not get there.
            self.end_now(e, rt.pid).await?;
            tpm::settle(&self.vm_dir(e.vm().id)).await;
            return Ok(());
        }
        e.we_ask_to_end(rt.pid);
        // Not behind a command that never ends: below there is a harder way.
        let _ = tokio::time::timeout(Duration::from_secs(5), e.qmp("quit", None)).await;
        for i in 0..100 {
            if self.probe(rt.pid).is_none() {
                self.clear_runtime(e, rt.pid);
                tpm::settle(&self.vm_dir(e.vm().id)).await;
                return Ok(());
            }
            if i == 50 {
                e.we_end(rt.pid);
                crate::process::send(rt.pid, sysinfo::Signal::Kill);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Err(anyhow::anyhow!("QEMU process {} does not exit", rt.pid).into())
    }

    /// Asks the guest to shut down and waits for it to complete it.
    pub async fn shutdown(&self, id: u32) -> Result<()> {
        let e = self.entry(id)?;
        let was_waiting = self.cancel_autostart(id);
        e.guest.returning.store(false, Ordering::SeqCst);
        // A guest that has not run has nothing to close.
        let called_off = e.start.call_off();
        // A start under way has to finish before we know whether it runs.
        let runtime = { let _op = self.power_turn_of(&e).await?; e.runtime() };
        let pid = match runtime {
            Some(rt) => rt.pid,
            None if was_waiting || called_off => return Ok(()),
            None => return Err(Error::conflict("The machine is already stopped")),
        };
        if self.leave(&e, pid, Duration::from_secs(60)).await? {
            return Ok(());
        }
        Err(anyhow::anyhow!("The guest did not shut down within 60 s; you can force it to stop").into())
    }

    /// Simple QMP commands: `stop`, `cont`, `system_reset`.
    pub async fn command(self: &Arc<Self>, id: u32, cmd: &str) -> Result<()> {
        let e = self.entry(id)?;
        let _op = self.power_turn_of(&e).await?;
        // Pausing or resuming would confuse who has to do it when the machine is handed over.
        if matches!(cmd, "stop" | "cont") { e.require_here() } else { e.require_not_handed() }?;
        // What it did from here on would not be in the memory that is written.
        if cmd != "stop" {
            e.require_awake()?;
        }
        if cmd == "cont" {
            e.require_disks()?;
        }
        if cmd == "cont" && e.ha.is_marked() && !e.ha.has_deadline() {
            return Err(Error::conflict("This protected machine has no guard, so it cannot go on"));
        }
        // After a restart QEMU would no longer say that it stopped by itself, with the same tables in its memory.
        if cmd == "system_reset" {
            e.require_good_drives().await?;
        }
        if cmd != "cont" || !(self.resume_away(&e).await? || self.resume_unheard(&e).await?) {
            e.qmp(cmd, None).await?;
        }
        if cmd == "cont" {
            e.problem.lock().unwrap().take();
        }
        self.refresh_within(&e, Duration::from_secs(2)).await;
        if cmd == "cont" {
            let (this, e) = (self.clone(), e.clone());
            tokio::spawn(async move {
                if let Err(why) = this.set_clock(&e).await {
                    eprintln!("The clock of machine {} was not put right: {why}", e.vm().id);
                }
            });
        }
        Ok(())
    }

    // ---- Snapshots ----
    //
    // On a running machine QEMU takes them itself, on all disks at the same instant. They hold
    // the disks, not the memory: with an agent in the guest, with its file systems at rest, and
    // without it, as a power cut would leave them.

    async fn disk_snapshots(&self, path: &Path) -> Result<Vec<Snapshot>> {
        let out = qemu::img(&self.tools, ["info".as_ref(), "-f".as_ref(), "qcow2".as_ref(), "--output=json".as_ref(), path.as_os_str()]).await?;
        Ok(snapshots_in(&serde_json::from_str(&out)?))
    }

    pub async fn snapshots(&self, id: u32) -> Result<Vec<Snapshot>> {
        let e = self.entry(id)?;
        // It waits for nobody inside, so it can be asked also while the move of a disk ends.
        let _op = self.lock(&e).await?;
        e.require_read()?;
        e.require_seen()?;
        let vm = e.vm();
        if vm.disks.is_empty() {
            return Ok(vec![]);
        }
        let mut all = match e.runtime() {
            Some(_) => e.block_devices(1).await?.remove(0).snapshots,
            None => self.disk_snapshots(&self.drive(0, self.disk_file(&vm, 0)?).await?.path).await?,
        };
        for s in &mut all {
            if copy_base::is_base(&vm, &s.name) {
                s.copies = Some(self.copies_on(&vm, Some(&s.name))?);
            }
            (s.automatic, s.memory) = (snap_rule::is_automatic(&vm, &s.name), self.memory_of(id, s));
        }
        Ok(all)
    }

    async fn snapshot_cmd(&self, flag: &str, name: &str, disk: &qemu::Drive) -> Result<()> {
        // Older ones do not have `-f` here.
        let locked = if disk.key.is_some() { ",encrypt.key-secret=key" } else { "" };
        let image = format!("{}{locked}", qemu::image_options(&disk.path));
        let keys: Vec<_> = disk.key.iter().map(|k| ("key", &**k)).collect();
        let held = storage::hear(&disk.path, false).await?;
        qemu::img_with(&self.tools, &keys, ["snapshot", flag, name, "--image-opts", &image]).await?;
        storage::kept(held, &disk.path).await
    }

    /// Checks the state and returns, per disk, whether it already contains the snapshot.
    async fn snapshot_presence(&self, e: &Entry, name: &str) -> Result<Vec<(qemu::Drive, bool)>> {
        e.require_idle()?;
        self.require_free(e)?;
        // Not digits only: qemu-img would mistake them for the internal id.
        if !is_safe_name(name, 40) || name.bytes().all(|b| b.is_ascii_digit()) {
            return Err(Error::bad("Invalid name: up to 40 letters, digits, '.', '-' or '_', with at least one letter"));
        }
        let vm = e.vm();
        if vm.disks.is_empty() {
            return Err(Error::bad("The machine has no disks"));
        }
        if e.runtime().is_some() {
            let disks = e.block_devices(vm.disks.len()).await?;
            let has = |d: &BlockDevice| d.snapshots.iter().any(|s| s.name == name);
            // QEMU has them open, and nobody else will.
            let only = |path| qemu::Drive { path, direct: false, keeps: false, session: None, bases: vec![], behind: None, key: None };
            return Ok(self.disk_files(&vm)?.into_iter().zip(&disks).map(|(p, d)| (only(p), has(d))).collect());
        }
        let mut out = vec![];
        for d in self.drives(&vm).await? {
            let has = self.disk_snapshots(&d.path).await?.iter().any(|s| s.name == name);
            out.push((d, has));
        }
        Ok(out)
    }

    /// For a running machine it says how its disks were caught.
    pub async fn snapshot_create(&self, id: u32, name: &str) -> Result<Option<String>> {
        self.require_own_name(id, name)?;
        self.take_snapshot(id, name).await
    }

    fn require_own_name(&self, id: u32, name: &str) -> Result<()> {
        if snap_rule::is_automatic(&self.entry(id)?.vm(), name) {
            return Err(Error::bad("That name is for the automatic snapshots, which are deleted by their rule: choose another"));
        }
        if copy_base::is_base(&self.entry(id)?.vm(), name) {
            return Err(Error::bad("That name is for what the copies of this machine share with it: choose another"));
        }
        Ok(())
    }

    async fn take_snapshot(&self, id: u32, name: &str) -> Result<Option<String>> {
        let e = self.entry(id)?;
        let _op = self.turn_of(&e).await?;
        self.take_held(&e, name).await
    }

    /// With `op` held.
    async fn take_held(&self, e: &Arc<Entry>, name: &str) -> Result<Option<String>> {
        let id = e.vm().id;
        e.require_awake()?;
        let disks = self.snapshot_presence(e, name).await?;
        if disks.iter().any(|(_, has)| *has) {
            return Err(Error::conflict(format!("Snapshot {name} already exists")));
        }
        // When that disk comes back, both would be taken for the same moment.
        if let Some(n) = self.detached_with_snapshot(&e.vm(), Some(name)).await? {
            return Err(Error::conflict(format!("The detached disk {n} has a snapshot called {name}, of another moment: choose another name")));
        }
        for i in 0..disks.len() {
            self.widen(e, &e.vm(), i, 1).await?;
        }
        self.keep_security(&e.vm(), name).await?;
        let resting = if e.runtime().is_some() { Some(Resting::new(e, &self.vm_dir(id)).await) } else { None };
        let taken = self.snapshot_disks(e, name, &disks).await;
        let rest = match resting {
            Some(r) => Some(r.end(e).await),
            None => None,
        };
        if taken.is_err() {
            self.forget_security(id, name);
        }
        let held = taken?;
        self.note_held(&e.vm(), snap_rule::Work::Take, held);
        Ok(rest.as_ref().map(|r| if held < Duration::from_millis(100) { describe_rest(r) } else { format!("{}. The machine did not answer for {:.1} s while it was taken", describe_rest(r), held.as_secs_f64()) }))
    }

    async fn snapshot_disks(&self, e: &Entry, name: &str, disks: &[(qemu::Drive, bool)]) -> Result<Duration> {
        let begun = Instant::now();
        if e.runtime().is_some() {
            let vm = e.vm();
            let take = |i| json!({ "type": "blockdev-snapshot-internal-sync", "data": { "device": qemu::disk_name(&vm, i), "name": name } });
            let actions: Vec<_> = (0..disks.len()).map(take).collect();
            e.qmp("transaction", Some(json!({ "actions": actions }))).await?;
            return Ok(begun.elapsed());
        }
        for (i, (p, _)) in disks.iter().enumerate() {
            if let Err(err) = self.snapshot_cmd("-c", name, p).await {
                // Also from this one: it may have it, if what failed was the drive.
                for (p, _) in &disks[..=i] {
                    let _ = self.snapshot_cmd("-d", name, p).await;
                }
                return Err(err);
            }
        }
        Ok(Duration::ZERO)
    }

    /// The size in GiB of each disk, by its number, or, if one of its snapshots can bring back a
    /// larger one, that one. The detached ones too, which it still has.
    /// It is in a file of its own because an earlier version refuses a disk with something it does not know.
    pub fn largest_disks(&self, id: u32) -> Result<Vec<u64>> {
        let e = self.entry(id)?;
        let vm = e.vm();
        let had: Vec<u64> = match std::fs::read(self.vm_dir(id).join(LARGEST)) {
            Ok(b) => serde_json::from_slice(&b).map_err(|e| Error::conflict(format!("{LARGEST} of machine {id} cannot be read: {e}")))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => vec![],
            Err(e) => return Err(e.into()),
        };
        // What was set aside by a restore can come back too.
        let aside = e.restored.read().unwrap().as_ref().map(|r| r.1.clone());
        let mut out: Vec<u64> = vec![];
        for (n, d) in vm.every_disk().chain(aside.iter().flat_map(|v| v.every_disk())) {
            out.resize(out.len().max(n + 1), 0);
            out[n] = out[n].max(d.size_gib).max(had.get(n).copied().unwrap_or(0));
        }
        Ok(out)
    }

    pub async fn snapshot_rollback(&self, id: u32, name: &str) -> Result<()> {
        let e = self.entry(id)?;
        let _op = self.turn_of(&e).await?;
        e.require_off()?;
        e.require_returnable()?;
        let disks = self.snapshot_presence(&e, name).await?;
        if !disks.iter().all(|(_, has)| *has) {
            return Err(Error::conflict(format!("Snapshot {name} does not exist on all disks")));
        }
        // While nothing has been touched.
        self.kept_security(&e.vm(), name)?;
        self.drives(&e.vm()).await?;
        self.begin_return(&e, name, false)?;
        self.finish_return(&e).await
    }

    /// With `op` held and its QEMU ended. It can be done again from the beginning.
    async fn roll_back(&self, e: &Entry, name: &str) -> Result<Vm> {
        let id = e.vm().id;
        let mut disks = vec![];
        for d in self.drives(&e.vm()).await? {
            if !self.disk_snapshots(&d.path).await?.iter().any(|s| s.name == name) {
                return Err(Error::conflict(format!("Snapshot {name} does not exist on all disks")));
            }
            disks.push(d);
        }
        let kept = self.kept_security(&e.vm(), name)?;
        // Before going back: afterwards nobody would know that they can be this large again.
        write_atomic(&self.vm_dir(id).join(LARGEST), &serde_json::to_vec(&self.largest_disks(id)?)?)?;
        for p in &disks {
            self.snapshot_cmd("-a", name, p).await?;
        }
        self.restore_security(id, kept).await?;
        // Rolling back may change the disk size if it was grown afterwards.
        let mut vm = e.vm();
        for (d, p) in vm.disks.iter_mut().zip(&disks) {
            let out = qemu::img(&self.tools, ["info".as_ref(), "-f".as_ref(), "qcow2".as_ref(), "--output=json".as_ref(), p.path.as_os_str()]).await?;
            if let Some(b) = serde_json::from_str::<Value>(&out)?["virtual-size"].as_u64() {
                storage::note_widest(d, b >> 30);
                d.size_gib = b >> 30;
            }
        }
        Ok(vm)
    }

    pub async fn snapshot_delete(&self, id: u32, name: &str) -> Result<()> {
        let e = self.entry(id)?;
        let _op = self.turn_of(&e).await?;
        self.delete_snapshot(&e, name).await?;
        if copy_base::is_base(&e.vm(), name) {
            self.forget_base(id, name)?;
        }
        Ok(())
    }

    /// With `op` held.
    async fn delete_snapshot(&self, e: &Entry, name: &str) -> Result<()> {
        let id = e.vm().id;
        if copy_base::is_base(&e.vm(), name) {
            match self.copies_on(&e.vm(), Some(name))? {
                0 => {}
                n => return Err(Error::conflict(format!("{} this snapshot: separate {} first", if n == 1 { "A copy uses" } else { "Copies use" }, if n == 1 { "it" } else { "them" }))),
            }
        }
        e.require_awake()?;
        let disks = self.snapshot_presence(e, name).await?;
        if !disks.iter().any(|(_, has)| *has) {
            return Err(Error::not_found(format!("Snapshot {name} does not exist")));
        }
        let begun = Instant::now();
        self.spoil_moment(id, name)?;
        for (i, (p, _)) in disks.iter().enumerate().filter(|(_, (_, has))| *has) {
            if e.runtime().is_some() {
                e.qmp("blockdev-snapshot-delete-internal-sync", Some(json!({ "device": qemu::disk_name(&e.vm(), i), "name": name }))).await?;
                continue;
            }
            self.snapshot_cmd("-d", name, p).await?;
        }
        if e.runtime().is_some() {
            self.note_held(&e.vm(), snap_rule::Work::Delete, begun.elapsed());
        }
        self.forget_security(id, name);
        self.drop_folder(id, name)?;
        // Without snapshots nothing brings back the size that a disk had.
        if e.runtime().is_none() {
            let mut left = e.restored.read().unwrap().is_some();
            for (p, _) in &disks {
                left |= !self.disk_snapshots(&p.path).await.is_ok_and(|l| l.is_empty());
            }
            if !left {
                let _ = std::fs::remove_file(self.vm_dir(id).join(LARGEST));
            }
        }
        Ok(())
    }

    // ---- Console ----

    /// PNG screenshot.
    pub async fn screen(&self, id: u32) -> Result<Vec<u8>> {
        let e = self.entry(id)?;
        let rt = e.runtime().ok_or_else(|| Error::conflict("The machine is not running"))?;
        e.require_unheld()?;
        let path = reach::screen(&self.vm_dir(id));
        // The lock also covers the read so that simultaneous screenshots do not mix.
        let mut qmp = e.qmp.lock().await;
        let args = json!({ "filename": path.to_string_lossy(), "format": "png" });
        qmp.execute(&rt.qmp, "screendump", Some(args)).await?;
        Ok(tokio::task::spawn_blocking(move || reach::picture(&path)).await.context("internal failure")??)
    }

    /// The live screen, for somebody to look at it and use it.
    pub async fn sit(&self, id: u32, user: &str) -> Result<crate::screen::Place> {
        let e = self.entry(id)?;
        let rt = e.runtime().ok_or_else(|| Error::conflict("The machine is not running"))?;
        e.require_unheld()?;
        self.hold_tools(&e).await;
        let connect = || async { Ok(crate::screen::Wires { screen: e.qmp.lock().await.screen(&rt.qmp, rt.pid).await?, tools: e.port.door() }) };
        e.screen.enter(user, connect).await.map_err(|err| Error::conflict(format!("{err:#}")))
    }

    /// The port of the tools inside, whether somebody looks or not.
    async fn hold_tools(&self, e: &Entry) {
        let Some(rt) = e.runtime() else { return };
        let vm = e.vm();
        let (file, android) = (qemu::tools_path(&self.vm_dir(vm.id)), vm.settings.system == crate::model::System::Android);
        e.port.hold(rt.pid, android, async { Some(crate::screen::place(&e.qmp("query-chardev", None).await.ok()?, &file)) }).await;
    }

    /// The serial port, from the first thing that it says.
    async fn follow_text(&self, e: &Entry) {
        let file = qemu::text_path(&self.vm_dir(e.vm().id));
        e.text.follow(async {
            let all = e.qmp("query-chardev", None).await.ok()?;
            match crate::agent::line_of(&all, crate::serial::CHARDEV, &file) {
                crate::agent::Line::Open(ep) => Some(ep),
                _ => None,
            }
        }).await;
    }

    pub async fn text(&self, id: u32) -> Result<Arc<crate::serial::Line>> {
        let e = self.entry(id)?;
        if e.runtime().is_none() {
            return Err(Error::conflict("The machine is not running"));
        }
        self.follow_text(&e).await;
        e.text.line().ok_or_else(|| Error::conflict("This machine was started without a text console: shut it down and start it to have one"))
    }

    pub async fn input(&self, id: u32, events: Vec<Input>) -> Result<()> {
        if events.is_empty() {
            return Ok(());
        }
        let mut out = vec![];
        for ev in events {
            match ev {
                Input::Key { code, down } => out.push(
                    json!({"type":"key","data":{"down":down,"key":{"type":"qcode","data":code}}}),
                ),
                Input::Move { x, y } => {
                    for (axis, v) in [("x", x), ("y", y)] {
                        out.push(json!({"type":"abs","data":{"axis":axis,"value":v.min(32767)}}));
                    }
                }
                Input::Button { button, down } => {
                    out.push(json!({"type":"btn","data":{"down":down,"button":button}}));
                }
            }
        }
        self.entry(id)?.qmp("input-send-event", Some(json!({ "events": out }))).await?;
        Ok(())
    }

    pub fn iso_in_use(&self, name: &str) -> Option<u32> {
        let unsure = |v: &Vm| self.entry(v.id).is_ok_and(|e| e.unread().is_some_and(|u| u.unsure));
        self.entries().iter().map(|e| e.vm()).find(|v| unsure(v) || [Some(&v.settings), v.next.as_ref()].into_iter().flatten().any(|s| s.iso.as_deref() == Some(name))).map(|v| v.id)
    }
}
