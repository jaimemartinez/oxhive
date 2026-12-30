//! What is asked and answered: one line of JSON each way, and one question per connection. The
//! answer of a backup or a restore also carries the open disk.

use crate::platform::Runs;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::net::{Ipv4Addr, Ipv6Addr};

pub const SOCKET: &str = "/run/oxhive-box/vm.sock";
pub const MAX_QUESTION: u64 = 256 << 10;
pub const MAX_ANSWER: u64 = 16 << 20;
/// Above any machine, so that a number says by itself which of the two it is, and the list of
/// machines of a user can hold both.
pub const FIRST_ID: u32 = 1_000_001;
/// Each one has 65536 users of the node and four addresses for itself.
pub const MOST: u32 = 16_000;
pub const MAX_CARDS: usize = 4;
pub const MAX_VOLUMES: usize = 16;
pub const GIB: u64 = 1 << 30;

pub fn is_box(id: u32) -> bool {
    (FIRST_ID..FIRST_ID + MOST).contains(&id)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
// One at a time, and gone at once.
#[allow(clippy::large_enum_variant)]
pub enum Ask {
    /// Whether containers can run on this node, and what keeps them from it.
    Status {},
    List {},
    Look { id: u32 },
    /// These numbers were given before, even if this module lost its folder and does not remember:
    /// somebody may still have permission for them.
    Given { last: u32 },
    /// Makes its disk and unpacks the image in it.
    Create { settings: Settings, image: String },
    Update { id: u32, settings: Settings },
    Delete { id: u32 },
    /// `wires` are the cards on networks of `oxhive-net`, already made by it. With `apart` it has none of them, and starts all the same.
    Start { id: u32, #[serde(default)] wires: Vec<Wire>, #[serde(default)] apart: bool },
    /// Asks it to end, and ends it by force after `seconds`.
    Stop { id: u32, seconds: u32 },
    Logs { id: u32, #[serde(default)] after: Option<u64> },
    /// What the running ones use. Counters only grow while a container runs.
    Use {},

    TermOpen { id: u32, rows: u16, cols: u16 },
    /// Waits a while if there is nothing after `at`.
    TermRead { id: u32, term: String, at: u64 },
    TermWrite { id: u32, term: String, data: String },
    TermSize { id: u32, term: String, rows: u16, cols: u16 },
    TermClose { id: u32, term: String },

    Images {},
    /// Which systems can be downloaded. It uses the internet.
    Systems {},
    /// Downloads an image. It uses the internet.
    /// `platform` is one of `platform::parse`, and that of the node without it.
    Pull { reference: String, #[serde(default)] user: String, #[serde(default)] password: String, #[serde(default, skip_serializing_if = "Option::is_none")] platform: Option<String> },
    PullCancel {},
    ImageDelete { image: String },

    Volumes {},
    VolumeCreate { name: String, size_gib: u64 },
    /// Also while its container runs. Never smaller.
    VolumeGrow { name: String, size_gib: u64 },
    VolumeDelete { name: String },

    Snapshot { id: u32, name: String },
    SnapshotDelete { id: u32, name: String },
    /// Only while it is stopped.
    Rollback { id: u32, name: String },
    Copy { id: u32, name: String },

    /// Sets aside the contents of this instant, of its disk and of its volumes. They last until
    /// `BackupEnd`, and the container goes on.
    BackupBegin { id: u32 },
    /// Gives one of them open, to read.
    BackupDisk { id: u32, index: usize },
    /// Whether what was read is what there was: if it wrote more than fits aside, it is not.
    BackupEnd { id: u32 },
    /// A container that does not exist yet, with empty disks of these sizes.
    RestoreBegin { saved: Saved, sizes: Vec<u64> },
    /// Gives one of them open, to write.
    RestoreDisk { id: u32, index: usize },
    RestoreEnd { id: u32, good: bool },
}

/// What a backup has to read: the disk of the container, and then each of its volumes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Aside {
    pub saved: Saved,
    pub sizes: Vec<u64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// One program.
    #[default]
    App,
    /// A whole system, with its services.
    System,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Env {
    pub name: String,
    /// A secret is never given back: without a value, the one it had stays.
    #[serde(default)]
    pub value: Option<String>,
    #[serde(default)]
    pub secret: bool,
}

/// So that no message ends up with a secret in it.
impl std::fmt::Debug for Env {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}={:?}", self.name, if self.secret { None } else { self.value.as_ref() })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mount {
    pub volume: String,
    pub path: String,
    #[serde(default)]
    pub read_only: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    #[default]
    Tcp,
    Udp,
}

impl Protocol {
    pub fn name(self) -> &'static str {
        if self == Self::Tcp { "tcp" } else { "udp" }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Port {
    pub host: u16,
    pub guest: u16,
    #[serde(default)]
    pub protocol: Protocol,
    /// Also from other machines, not only from the node itself.
    #[serde(default)]
    pub open: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "lowercase", deny_unknown_fields)]
pub enum BoxNetwork {
    Nat {
        #[serde(default)]
        ports: Vec<Port>,
    },
    /// Of `oxhive-net`, which filters it like that of a machine.
    Named {
        network: String,
        /// Needed unless the network gives them.
        #[serde(default)]
        address: Option<Ipv4Addr>,
        /// Set here, never by whoever asks.
        #[serde(default)]
        mac: Option<String>,
    },
}

/// A card on a network of `oxhive-net`, as whoever knows the network says it has to be.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Wire {
    pub network: String,
    /// The end in the switch.
    pub link: String,
    /// The end for the container.
    pub inner: String,
    pub mac: String,
    pub mtu: u32,
    pub address: Ipv4Addr,
    pub prefix: u8,
    #[serde(default)]
    pub gateway: Option<Ipv4Addr>,
    #[serde(default)]
    pub dns: Vec<Ipv4Addr>,
    /// Ending of the names of that network, and the one of this container there.
    #[serde(default)]
    pub zone: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    /// In a /64. Without it, the card has no IPv6.
    #[serde(default)]
    pub address6: Option<Ipv6Addr>,
    #[serde(default)]
    pub router6: Option<Ipv6Addr>,
}

/// What it was given in a network, while it runs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Held {
    pub network: String,
    pub address: Ipv4Addr,
    pub address6: Option<Ipv6Addr>,
    /// By which the others find it there.
    pub name: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BoxAutostart {
    #[serde(default)]
    pub order: u32,
    #[serde(default)]
    pub delay_secs: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub name: String,
    /// Hundredths of a processor.
    pub cpu: u32,
    pub memory_mib: u64,
    pub disk_gib: u64,
    /// Processes and threads.
    #[serde(default = "tasks")]
    pub tasks: u32,
    /// Instead of what the image says.
    #[serde(default)]
    pub command: Vec<String>,
    #[serde(default)]
    pub env: Vec<Env>,
    #[serde(default)]
    pub mounts: Vec<Mount>,
    #[serde(default)]
    pub networks: Vec<BoxNetwork>,
    #[serde(default)]
    pub autostart: Option<BoxAutostart>,
    /// Starts it again if it ends by itself.
    #[serde(default)]
    pub restart: bool,
    /// What its programs may use of the network. One made before this was chosen has none, which is as `any`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocols: Option<Protocols>,
    /// The most connections that each of its cards may have open at once. Without it, the usual of the node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection_limit: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Protocols {
    /// TCP, UDP and ping, with IPv4 and IPv6. Only programs of 64 bits.
    Usual,
    /// Whatever the kernel of the node has, and programs of 32 bits too.
    Any,
}

/// What came to the settings after the versions that refuse whatever they do not know. It is written beside them.
const LATER: [&str; 2] = ["protocols", "connection_limit"];

/// Takes it out of some settings that are going to be kept. Null if there is nothing.
pub fn take_later(settings: &mut serde_json::Value) -> serde_json::Value {
    let Some(s) = settings.as_object_mut() else { return serde_json::Value::Null };
    let out: serde_json::Map<_, _> = LATER.iter().filter_map(|k| s.remove_entry(*k)).collect();
    if out.is_empty() { serde_json::Value::Null } else { out.into() }
}

/// Puts it back. What this version does not know is lost, and nothing else.
pub fn put_later(settings: &mut serde_json::Value, later: serde_json::Value) {
    if let (Some(s), serde_json::Value::Object(l)) = (settings.as_object_mut(), later) {
        s.extend(l.into_iter().filter(|(k, _)| LATER.contains(&k.as_str())));
    }
}

fn tasks() -> u32 {
    2048
}

/// What a backup keeps of a container besides its disk. Without the values of its secrets.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Saved {
    pub settings: Settings,
    pub image: Origin,
}

/// Where a container came from. It holds everything needed to run it without the image.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Origin {
    pub name: String,
    pub digest: String,
    pub kind: Kind,
    pub run: Recipe,
    /// Like `linux/386`, only if it is not that of the node: an earlier version refuses it then, instead of starting it wrong.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
}

/// From the configuration of the image.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    pub entrypoint: Vec<String>,
    pub command: Vec<String>,
    pub env: Vec<String>,
    pub folder: String,
    pub user: String,
    /// Number of the signal that asks it to end.
    pub stop: Option<i32>,
    /// `80/tcp`
    pub ports: Vec<String>,
    /// Folders whose data should outlive the container.
    pub volumes: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Running,
    /// The drive of the node is almost full: it goes on by itself when there is room.
    Paused,
    Stopped,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Ended {
    /// Unix seconds.
    pub at: u64,
    pub code: Option<i32>,
    pub signal: Option<i32>,
    /// The kernel ended some of its processes because it went over its memory.
    pub out_of_memory: bool,
    /// Somebody asked for it.
    pub asked: bool,
    /// Why it did not even start.
    #[serde(default)]
    pub problem: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Snap {
    pub name: String,
    pub created: u64,
    /// Taken on the drive of the node.
    pub used: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct View {
    pub id: u32,
    /// Of this one and no other, on any node: numbers begin at the same one on all of them. It says
    /// whose a backup is, so a copy and a restored one have their own.
    pub identity: String,
    pub settings: Settings,
    pub image: Origin,
    pub created: u64,
    pub state: State,
    pub started: Option<u64>,
    pub ended: Option<Ended>,
    /// What is being done with it.
    pub busy: Option<String>,
    /// Its address behind NAT, while it runs.
    pub address: Option<Ipv4Addr>,
    /// In the networks of Oxhive, while it runs.
    #[serde(default)]
    pub held: Vec<Held>,
    /// Taken on the drive of the node.
    pub used: u64,
    pub snapshots: Vec<Snap>,
    /// Secrets whose value is missing, after restoring it.
    pub missing: Vec<String>,
    /// Changes that wait for the next start.
    pub pending: bool,
    /// Hundredths of a processor and MiB of memory that it has while it runs, which may not be yet those
    /// of its settings. An older module does not say it.
    #[serde(default)]
    pub has: Option<(u32, u64)>,
    /// The process that stays with it ended alone since it started. How the container ends will not be known, because
    /// only that one could know it.
    #[serde(default)]
    pub replaced: Option<Replaced>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Replaced {
    /// When it was noticed the last time, in Unix seconds.
    pub at: u64,
    /// The console of a system could not be taken again: what it says there is lost until it starts again.
    #[serde(default)]
    pub console_lost: bool,
    /// Why there is no other in its place yet. Meanwhile nobody keeps what the container writes, and one that writes much waits.
    #[serde(default)]
    pub missing: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    /// Changes when it starts again, and the counters with it.
    pub pid: u32,
    /// Microseconds of processor.
    pub cpu: u64,
    pub memory: u64,
    pub tasks: u64,
    pub read: u64,
    pub written: u64,
    pub reads: u64,
    pub writes: u64,
    pub received: u64,
    pub sent: u64,
    /// Used and size of its disk, as it sees it.
    pub disk: (u64, u64),
    /// The same of each of its volumes. An older module does not measure them, which is not that they are empty.
    #[serde(default)]
    pub volumes: Option<BTreeMap<String, (u64, u64)>>,
    /// How many of its programs the kernel has ended for lack of memory since it started, whether or not it
    /// goes on without them. An older module does not say it.
    #[serde(default)]
    pub short: Option<u64>,
    /// The connections of its card behind NAT. Missing if it has none, or nobody counts them.
    #[serde(default)]
    pub connections: Option<Connections>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Connections {
    /// At most, at once.
    pub limit: u32,
    /// Those that could not begin because of it.
    pub refused: u64,
    /// Seconds since the last one that could not.
    #[serde(default)]
    pub ago: Option<u64>,
}

pub type Uses = BTreeMap<u32, Usage>;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Image {
    /// `sha256:…` of its manifest, or of its only file.
    pub digest: String,
    pub name: String,
    pub kind: Kind,
    pub size: u64,
    pub pulled: u64,
    pub run: Recipe,
    /// Like `linux/386`, only if it is not that of the node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    /// Containers made from it. They do not need it any more.
    #[serde(default)]
    pub boxes: Vec<u32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct System {
    /// What to ask for: `system:debian/trixie`.
    pub reference: String,
    pub title: String,
    pub size: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Volume {
    pub name: String,
    pub size_gib: u64,
    pub used: u64,
    pub created: u64,
    /// The container that has it. Only one can.
    pub of: Option<u32>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Pulling {
    pub reference: String,
    pub done: u64,
    pub total: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Status {
    /// If there is any, no container can start.
    pub problems: Vec<String>,
    pub warnings: Vec<String>,
    pub runtime: String,
    pub free: u64,
    pub total: u64,
    pub pulling: Option<Pulling>,
    /// For which processors it can have images, its own first.
    #[serde(default)]
    pub platforms: Vec<Runs>,
}

/// Bytes in base64, and where they end: what to ask for next.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Piece {
    pub data: String,
    pub next: u64,
    /// Older ones were there and are gone.
    #[serde(default)]
    pub cut: bool,
    #[serde(default)]
    pub ended: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Why {
    /// The question makes no sense or is not allowed.
    Refused,
    Missing,
    /// It cannot be done now.
    Busy,
    /// Containers are not available here.
    Absent,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Fault {
    pub why: Why,
    pub message: String,
}

impl Fault {
    pub fn new(why: Why, message: impl Into<String>) -> Self {
        Self { why, message: message.into() }
    }
}

pub fn refused(message: impl Into<String>) -> Fault {
    Fault::new(Why::Refused, message)
}
pub fn busy(message: impl Into<String>) -> Fault {
    Fault::new(Why::Busy, message)
}
pub fn missing(message: impl Into<String>) -> Fault {
    Fault::new(Why::Missing, message)
}
pub fn failed(message: impl Into<String>) -> Fault {
    Fault::new(Why::Failed, message)
}

impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Fault {}

impl From<std::io::Error> for Fault {
    fn from(e: std::io::Error) -> Self {
        failed(e.to_string())
    }
}

impl From<serde_json::Error> for Fault {
    fn from(e: serde_json::Error) -> Self {
        failed(format!("damaged record: {e}"))
    }
}

pub type Result<T> = std::result::Result<T, Fault>;

/// Letters, digits, dot, hyphen and underscore, starting with a letter or a digit.
pub fn is_name(s: &str, max: usize) -> bool {
    s.len() <= max && s.starts_with(|c: char| c.is_ascii_alphanumeric()) && s.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

fn check_name(what: &str, s: &str) -> Result<()> {
    if is_name(s, 63) { Ok(()) } else { Err(refused(format!("Invalid name of {what}: up to 63 letters, digits, '.', '-' or '_', starting with a letter or digit"))) }
}

pub fn check_volume(name: &str, size_gib: u64) -> Result<()> {
    check_name("a volume", name)?;
    if (1..=16384).contains(&size_gib) { Ok(()) } else { Err(refused("A volume has between 1 and 16384 GiB")) }
}

pub fn check_snapshot(name: &str) -> Result<()> {
    check_name("a snapshot", name)
}

/// Where a volume may appear. What the container needs from the kernel cannot be covered.
pub fn is_mount_path(p: &str) -> bool {
    let whole = p.starts_with('/') && p.len() > 1 && p.len() <= 512 && !p.contains(['\0', '\n']);
    let parts: Vec<_> = p.split('/').skip(1).collect();
    whole && parts.iter().all(|x| !x.is_empty() && *x != "." && *x != "..") && !["proc", "sys", "dev"].contains(&parts[0])
}

pub fn is_mac(m: &str) -> bool {
    let b: Vec<_> = m.split(':').filter(|x| x.len() == 2).filter_map(|x| u8::from_str_radix(x, 16).ok()).collect();
    m.len() == 17 && b.len() == 6 && b[0] & 1 == 0
}

impl Settings {
    pub fn check(&self) -> Result<()> {
        check_name("the container", &self.name)?;
        let within = |what: &str, v: u64, low: u64, high: u64| if (low..=high).contains(&v) { Ok(()) } else { Err(refused(format!("{what} must be between {low} and {high}"))) };
        within("The processor limit, in hundredths of a core,", self.cpu.into(), 5, 25600)?;
        within("Memory, in MiB,", self.memory_mib, 16, 1 << 20)?;
        within("The disk, in GiB,", self.disk_gib, 1, 16384)?;
        within("The limit of processes", self.tasks.into(), 16, 32768)?;
        if let Some(l) = self.connection_limit {
            within("The limit of open connections", l.into(), 100, 4_000_000)?;
        }
        let texts = || self.command.iter().chain(self.env.iter().filter_map(|e| e.value.as_ref()));
        if self.command.len() > 256 || self.env.len() > 256 || texts().any(|t| t.contains('\0')) || texts().map(String::len).sum::<usize>() > 96 << 10 {
            return Err(refused("The command or its variables are too long, or have characters that cannot be used"));
        }
        if self.command.first().is_some_and(String::is_empty) {
            return Err(refused("The command is empty"));
        }
        let mut seen = HashSet::new();
        for e in &self.env {
            let good = e.name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') && e.name.len() <= 128 && e.name.chars().all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c));
            if !good || !seen.insert(e.name.as_str()) {
                return Err(refused(format!("Invalid or repeated variable: {:?}", e.name)));
            }
            if !e.secret && e.value.is_none() {
                return Err(refused(format!("The variable {} has no value", e.name)));
            }
        }
        if self.mounts.len() > MAX_VOLUMES {
            return Err(refused(format!("At most {MAX_VOLUMES} volumes")));
        }
        let (mut names, mut paths) = (HashSet::new(), HashSet::new());
        for m in &self.mounts {
            check_name("a volume", &m.volume)?;
            if !is_mount_path(&m.path) {
                return Err(refused(format!("A volume cannot be at {:?}: use a whole path such as /data, outside /proc, /sys and /dev", m.path)));
            }
            if !names.insert(&m.volume) || !paths.insert(&m.path) {
                return Err(refused("Each volume goes in one place, and each place holds one volume"));
            }
        }
        self.check_networks()
    }

    fn check_networks(&self) -> Result<()> {
        if self.networks.len() > MAX_CARDS {
            return Err(refused(format!("At most {MAX_CARDS} networks")));
        }
        let (mut nat, mut named, mut hosts) = (0, HashSet::new(), HashSet::new());
        for n in &self.networks {
            match n {
                BoxNetwork::Nat { ports } => {
                    nat += 1;
                    for p in ports {
                        if p.host == 0 || p.guest == 0 {
                            return Err(refused("Ports go from 1 to 65535"));
                        }
                        if !hosts.insert((p.host, p.protocol)) {
                            return Err(refused(format!("Port {} of the node is published twice", p.host)));
                        }
                    }
                }
                BoxNetwork::Named { network, mac, .. } => {
                    if !is_name(network, 11) || network.contains(['.', '_']) {
                        return Err(refused("Invalid network name"));
                    }
                    if !named.insert(network) {
                        return Err(refused(format!("Two cards on the network {network}: a container can only have one on each")));
                    }
                    if mac.as_ref().is_some_and(|m| !is_mac(m)) {
                        return Err(refused("Invalid address of a network card"));
                    }
                }
            }
        }
        if nat > 1 {
            return Err(refused("One card with NAT is enough"));
        }
        if hosts.len() > 64 {
            return Err(refused("At most 64 published ports"));
        }
        Ok(())
    }

    pub fn ports(&self) -> impl Iterator<Item = &Port> {
        self.networks.iter().flat_map(|n| if let BoxNetwork::Nat { ports } = n { ports.as_slice() } else { &[] })
    }

    pub fn has_nat(&self) -> bool {
        self.networks.iter().any(|n| matches!(n, BoxNetwork::Nat { .. }))
    }

    /// Takes the secrets that come without a value from the ones there were.
    pub fn keep_secrets(&mut self, before: &Settings) {
        for e in self.env.iter_mut().filter(|e| e.secret && e.value.is_none()) {
            e.value = before.env.iter().find(|b| b.name == e.name && b.secret).and_then(|b| b.value.clone());
        }
    }

    pub fn without_secrets(mut self) -> Self {
        self.env.iter_mut().filter(|e| e.secret).for_each(|e| e.value = None);
        self
    }

    pub fn missing(&self) -> Vec<String> {
        self.env.iter().filter(|e| e.value.is_none()).map(|e| e.name.clone()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn settings(v: Value) -> Settings {
        let mut all = json!({ "name": "web", "cpu": 100, "memory_mib": 256, "disk_gib": 2 });
        all.as_object_mut().unwrap().extend(v.as_object().unwrap().clone());
        serde_json::from_value(all).unwrap()
    }

    #[test]
    fn refuses_what_could_step_on_something_else() {
        settings(json!({})).check().unwrap();
        for bad in [
            json!({ "name": "../x" }),
            json!({ "name": "" }),
            json!({ "cpu": 0 }),
            json!({ "memory_mib": 0 }),
            json!({ "tasks": 0 }),
            json!({ "command": [""] }),
            json!({ "command": ["a\0b"] }),
            json!({ "env": [{ "name": "A=B", "value": "" }] }),
            json!({ "env": [{ "name": "A" }] }),
            json!({ "env": [{ "name": "A", "value": "1" }, { "name": "A", "value": "2" }] }),
            json!({ "mounts": [{ "volume": "a", "path": "/proc/1" }] }),
            json!({ "mounts": [{ "volume": "a", "path": "/a/../proc" }] }),
            json!({ "mounts": [{ "volume": "../a", "path": "/a" }] }),
            json!({ "mounts": [{ "volume": "a", "path": "/x" }, { "volume": "b", "path": "/x" }] }),
            json!({ "networks": [{ "mode": "nat" }, { "mode": "nat" }] }),
            json!({ "networks": [{ "mode": "nat", "ports": [{ "host": 0, "guest": 80 }] }] }),
            json!({ "networks": [{ "mode": "named", "network": "lan; drop" }] }),
            json!({ "networks": [{ "mode": "named", "network": "lan", "mac": "zz:00:00:00:00:00" }] }),
        ] {
            assert!(settings(bad.clone()).check().is_err(), "{bad}");
        }
        for path in ["/", "a", "/a/", "//a", "/a//b", "/dev", "/sys/x", "/a/."] {
            assert!(!is_mount_path(path), "{path}");
        }
        assert!(is_mount_path("/var/lib/data") && is_mount_path("/process"));
    }

    #[test]
    fn there_is_no_way_to_ask_for_privileges() {
        for extra in ["privileged", "capabilities", "devices", "host", "user_namespace", "seccomp", "runtime_args"] {
            let mut v = serde_json::to_value(settings(json!({}))).unwrap();
            v[extra] = true.into();
            assert!(serde_json::from_value::<Settings>(v).is_err(), "{extra}");
        }
    }

    #[test]
    fn a_secret_is_not_given_back_nor_lost() {
        let before = settings(json!({ "env": [{ "name": "KEY", "value": "s3cret", "secret": true }, { "name": "A", "value": "1" }] }));
        assert!(!format!("{before:?}").contains("s3cret"));
        let mut shown = before.clone().without_secrets();
        assert!(!serde_json::to_string(&shown).unwrap().contains("s3cret"));
        assert_eq!(shown.missing(), ["KEY"]);
        shown.keep_secrets(&before);
        assert_eq!(shown, before);
        // Turning it into a normal one would show it.
        let mut open = before.clone().without_secrets();
        open.env[0].secret = false;
        open.keep_secrets(&before);
        assert_eq!(open.env[0].value, None);
        assert!(open.check().is_err());
    }
}
