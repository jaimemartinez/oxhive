//! Replicated state and its transitions. Everything here is deterministic: no clocks, no randomness.

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::time::Duration;

openraft::declare_raft_types!(
    /// Types used to instantiate openraft.
    pub Types: D = Command, R = Outcome, Node = Peer
);

pub const MAX_NODES: usize = 64;
/// Bounds the size of the state, which travels in a single message.
pub const MAX_LEASES: usize = 4096;
/// Small documents other modules share through the cluster.
pub const MAX_RECORD: usize = 64 * 1024;
pub const MAX_RECORDS: usize = 8192;
/// All of them together: the state is rewritten and may be sent whole.
pub const MAX_RECORD_BYTES: usize = 2 * 1024 * 1024;
/// The record with the nodes that were taken out for ever. A removal is a record and not an entry of its own, so that
/// every version can apply it.
pub const REMOVED: &str = "cluster-removed";
/// The record that says which log this is, for the disks that two clusters may see.
pub const LOG: &str = "cluster-log";
pub use crate::third::place::THIRD;
/// Machines are leased under names that begin so.
pub const MACHINE_LEASE: &str = "ha-vm-";
/// Records of the VM manager about each protected machine, which only it reads.
pub const COPIES: &str = "copy-";
/// With the id of a node: its version keeps those records.
pub const KNOWS: &str = "copy-knows-";
pub const MIN_DURATION: Duration = Duration::from_secs(1);
pub const MAX_DURATION: Duration = Duration::from_secs(600);

pub fn to_hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn from_hex(s: &str) -> Option<Vec<u8>> {
    if !s.is_ascii() || !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

/// A node's public key: its identity on the network.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct PublicKey(pub [u8; 32]);

impl fmt::Debug for PublicKey {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}…", to_hex(&self.0[..4]))
    }
}

/// Bytes that must never show up in a log.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(pub [u8; 32]);

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("***")
    }
}

macro_rules! serde_hex {
    ($t:ident) => {
        impl Serialize for $t {
            fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_str(&to_hex(&self.0))
            }
        }
        impl<'de> Deserialize<'de> for $t {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                from_hex(&String::deserialize(d)?)
                    .and_then(|v| v.try_into().ok())
                    .map($t)
                    .ok_or_else(|| serde::de::Error::custom("expected 32 bytes in hexadecimal"))
            }
        }
    };
}
serde_hex!(PublicKey);
serde_hex!(Secret);

/// The minimum needed to reach a node and check that it is the right one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Peer {
    pub address: String,
    pub key: PublicKey,
}

/// Required by openraft's test suite.
#[cfg(test)]
impl Default for Peer {
    fn default() -> Self {
        Self { address: "a:1".into(), key: PublicKey([0; 32]) }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capacity {
    pub cpus: u32,
    pub memory_mib: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeSpec {
    pub name: String,
    pub address: String,
    /// Failure domain: rack, room, site…
    pub domain: String,
    pub capacity: Capacity,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeInfo {
    pub id: u64,
    #[serde(flatten)]
    pub data: NodeSpec,
    pub key: PublicKey,
    /// It gets no new lease. A node that is being emptied has a record of high availability before this.
    pub maintenance: bool,
}

impl NodeInfo {
    pub fn peer(&self) -> Peer {
        Peer { address: self.data.address.clone(), key: self.key }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lease {
    pub vm: String,
    pub node: u64,
    /// Fencing token: index of the log entry that granted it, so it always grows.
    pub epoch: u64,
    /// Index of the last renewal (or of the grant).
    pub renewed: u64,
    pub duration_ms: u64,
}

impl Lease {
    pub fn duration(&self) -> Duration {
        Duration::from_millis(self.duration_ms)
    }

    /// How long another node must wait after seeing the last renewal: the duration plus a 10 %
    /// margin (at least 500 ms) in case the clocks run at different rates.
    pub fn wait(&self) -> Duration {
        self.duration() + (self.duration() / 10).max(Duration::from_millis(500))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    pub value: String,
    /// Index of the log entry that wrote it, so it always grows.
    pub version: u64,
}

/// A node that was removed. Its key tells who it is if it comes back.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Gone {
    pub id: u64,
    pub name: String,
    pub key: PublicKey,
    pub by: String,
    /// Unix seconds, by the clock of the leader.
    pub at: u64,
}

/// The record `cluster-log`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LogName {
    pub id: String,
    /// It goes on from another log, that others may still have. The version of the record is where it begins.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alone: Option<Alone>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Alone {
    pub by: String,
    /// Unix seconds.
    pub at: u64,
}

impl LogName {
    pub fn new(alone: Option<Alone>) -> Self {
        Self { id: to_hex(&crate::identity::random_bytes::<16>()), alone }
    }
}

/// What removing a node would do to the majority, and why it cannot be done.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Removal {
    pub votes: usize,
    pub votes_after: usize,
    /// Of those that would be left.
    pub answering: usize,
    /// Whether it does itself.
    pub answers: bool,
    /// It is refused only because it has to be emptied first.
    pub busy: bool,
    /// Names of the ones that do not answer, whose version is not known.
    pub off: Vec<String>,
    /// Removed ones still take a place each.
    pub places_taken: usize,
    pub places: usize,
    pub refused: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Command {
    Register { data: NodeSpec, key: PublicKey },
    Maintenance { node: u64, active: bool },
    /// `expired`: renewal the leader has seen expire. If another one came in between, it is void.
    Grant { vm: String, node: u64, duration_ms: u64, expired: Option<u64> },
    Renew { vm: String, node: u64, epoch: u64 },
    /// `renewed` stops a delayed release from undoing a later renewal.
    Release { vm: String, node: u64, epoch: u64, renewed: u64 },
    /// Writes, or deletes without a `value`, if nobody has changed it since version `expect`.
    /// To create it, `expect` is the last entry read, or 0 if an old copy of the request does no harm.
    Record { key: String, value: Option<String>, expect: u64 },
}

impl fmt::Display for Command {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Code {
    Invalid,
    NotFound,
    Conflict,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rejection {
    pub code: Code,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Outcome {
    Done,
    Node(u64),
    Lease(Lease),
    /// Version of a record; 0 if it no longer exists.
    Record(u64),
    Rejection(Rejection),
}

fn reject(code: Code, message: impl Into<String>) -> Outcome {
    Outcome::Rejection(Rejection { code, message: message.into() })
}

pub fn valid_name(s: &str) -> bool {
    (1..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

pub fn valid_address(s: &str) -> bool {
    s.len() <= 255
        && s.bytes().all(|b| b.is_ascii_graphic())
        && s.rsplit_once(':').is_some_and(|(h, p)| !h.is_empty() && p.parse::<u16>().is_ok_and(|p| p != 0))
}

pub fn valid_duration(ms: u64) -> bool {
    (MIN_DURATION..=MAX_DURATION).contains(&Duration::from_millis(ms))
}

impl NodeSpec {
    pub fn validate(&self) -> Result<(), &'static str> {
        if !valid_name(&self.name) || !valid_name(&self.domain) {
            Err("name and domain: 1 to 64 letters, digits, dots, hyphens or underscores")
        } else if !valid_address(&self.address) {
            Err("the address must be host:port")
        } else {
            Ok(())
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Data {
    pub nodes: BTreeMap<u64, NodeInfo>,
    pub leases: BTreeMap<String, Lease>,
    #[serde(default)]
    pub records: BTreeMap<String, Record>,
    /// Last entry that deleted a record.
    #[serde(default)]
    pub last_deletion: u64,
}

impl Data {
    /// Applies the command in log entry `index`. `voters` come from the already applied membership.
    pub fn apply(&mut self, index: u64, command: &Command, voters: &BTreeSet<u64>) -> Outcome {
        match command {
            Command::Register { data, key } => self.register(index, data, *key, voters),
            Command::Maintenance { node, active } => match self.nodes.get_mut(node) {
                Some(n) => {
                    n.maintenance = *active;
                    Outcome::Done
                }
                None => reject(Code::NotFound, format!("there is no node {node}")),
            },
            Command::Grant { vm, node, duration_ms, expired } => {
                self.grant(index, vm, *node, *duration_ms, *expired)
            }
            Command::Renew { vm, node, epoch } => match self.leases.get_mut(vm) {
                Some(c) if c.node == *node && c.epoch == *epoch => {
                    c.renewed = index;
                    Outcome::Lease(c.clone())
                }
                _ => reject(Code::Conflict, format!("the lease on {vm} with epoch {epoch} no longer belongs to this node")),
            },
            Command::Release { vm, node, epoch, renewed } => match self.leases.get(vm) {
                None => Outcome::Done,
                Some(c) if (c.node, c.epoch, c.renewed) == (*node, *epoch, *renewed) => {
                    self.leases.remove(vm);
                    Outcome::Done
                }
                Some(_) => reject(Code::Conflict, format!("the lease on {vm} has changed; check the status")),
            },
            Command::Record { key, value, expect } => self.record(index, key, value.as_deref(), *expect),
        }
    }

    /// Which log this is. Empty if only earlier versions have led it.
    pub fn log(&self) -> LogName {
        self.records.get(LOG).and_then(|r| serde_json::from_str(&r.value).ok()).unwrap_or_default()
    }

    /// Of a log that has no name, or that begins from another one.
    pub fn name_log(&self, name: &LogName) -> Command {
        let value = serde_json::to_string(name).expect("text and numbers");
        Command::Record { key: LOG.into(), value: Some(value), expect: self.records.get(LOG).map_or(0, |r| r.version) }
    }

    pub fn gone(&self) -> Vec<Gone> {
        // Only this module writes it.
        self.records.get(REMOVED).and_then(|r| serde_json::from_str(&r.value).ok()).unwrap_or_default()
    }

    /// The nodes there are, without the ones removed: no entry of the log deletes those from `nodes`.
    pub fn present(&self) -> BTreeMap<u64, NodeInfo> {
        let gone = self.gone();
        self.nodes.iter().filter(|(id, _)| !gone.iter().any(|g| g.id == **id)).map(|(id, n)| (*id, n.clone())).collect()
    }

    /// Judged with the ones removed before, whether they still vote or not. `held`: whether a lease has not ended yet.
    pub fn removal(&self, node: u64, voters: &BTreeSet<u64>, answers: impl Fn(u64) -> bool, held: impl Fn(&Lease) -> bool) -> Removal {
        let present = self.present();
        let votes = voters.iter().filter(|v| present.contains_key(v)).count();
        let left: Vec<u64> = voters.iter().copied().filter(|v| *v != node && present.contains_key(v)).collect();
        let answering = left.iter().filter(|v| answers(**v)).count();
        let name = |id: u64| present.get(&id).map_or(format!("node {id}"), |n| n.data.name.clone());
        let mut busy = false;
        let refused = if !present.contains_key(&node) {
            Some(if self.nodes.contains_key(&node) { "that node was already removed".into() } else { format!("there is no node {node}") })
        } else if left.is_empty() {
            Some(format!("{} is the only one that votes", name(node)))
        } else if answering * 2 <= left.len() {
            let quiet: Vec<_> = left.iter().filter(|v| !answers(**v)).map(|v| name(*v)).collect();
            Some(format!("without {} there would be {} that vote, and only {answering} would answer, which is not a majority. No answer from {}", name(node), left.len(), quiet.join(", ")))
        } else if answers(node) && self.leases.values().any(|l| l.node == node && l.vm.starts_with(MACHINE_LEASE) && held(l)) {
            busy = true;
            Some(format!("{} still has protected machines: it has to be emptied first", name(node)))
        } else if answers(node) && let Some(m) = self.without_lease(node) {
            busy = true;
            Some(format!("{m} has no deadline on {}, because it is being moved or was protected a moment ago, and nobody else would start it: wait until that ends, and empty the node first", name(node)))
        } else {
            None
        };
        let off = present.values().filter(|n| n.id != node && !answers(n.id)).map(|n| n.data.name.clone()).collect();
        Removal { votes, votes_after: left.len(), answering, answers: answers(node), busy, off, places_taken: self.nodes.len() - present.len(), places: MAX_NODES, refused }
    }

    /// A machine of high availability that should run there and has no deadline, as while it is moved or just after protecting it, when
    /// nothing says yet that it runs. Nobody starts it elsewhere, so if its node left now it would be left to nobody.
    fn without_lease(&self, node: u64) -> Option<String> {
        let of = |r: &Record| serde_json::from_str::<serde_json::Value>(&r.value).ok().filter(|m| m["target"] == node && m["armed"] == false && m["wanted"] != "stopped" && m["gave_up"] != true);
        let m = self.records.iter().filter(|(k, _)| k.starts_with(MACHINE_LEASE)).find_map(|(_, r)| of(r))?;
        Some(m["name"].as_str().unwrap_or("a protected machine").into())
    }

    /// Written over the version that was read, so that of two at once the second is judged again.
    pub fn remove(&self, node: u64, by: &str, at: u64) -> Option<Command> {
        self.remove_all(&[node], by, at)
    }

    pub fn remove_all(&self, nodes: &[u64], by: &str, at: u64) -> Option<Command> {
        let mut gone = self.gone();
        for node in nodes {
            let n = self.nodes.get(node)?;
            gone.push(Gone { id: *node, name: n.data.name.clone(), key: n.key, by: by.chars().filter(|c| !c.is_control()).take(64).collect(), at });
        }
        let value = serde_json::to_string(&gone).ok()?;
        Some(Command::Record { key: REMOVED.into(), value: Some(value), expect: self.records.get(REMOVED).map_or(0, |r| r.version) })
    }

    fn register(&mut self, index: u64, data: &NodeSpec, key: PublicKey, voters: &BTreeSet<u64>) -> Outcome {
        if let Err(e) = data.validate() {
            return reject(Code::Invalid, e);
        }
        let same = |n: &NodeInfo| n.data.name == data.name || n.data.address == data.address || n.key == key;
        if self.nodes.values().any(|n| same(n) && voters.contains(&n.id)) {
            return reject(Code::Conflict, "there is already a node with that name, address or key");
        }
        // A half-finished registration never got to vote: the new one replaces it.
        self.nodes.retain(|_, n| !same(n));
        if self.nodes.len() >= MAX_NODES {
            return reject(Code::Conflict, format!("the cluster allows at most {MAX_NODES} nodes"));
        }
        // The founder is 1. The rest use the log index: an id is never reused.
        let id = if self.nodes.is_empty() { 1 } else { index };
        self.nodes.insert(id, NodeInfo { id, data: data.clone(), key, maintenance: false });
        Outcome::Node(id)
    }

    /// The entry since which this log goes on alone: what is from before may be old, because the others may have
    /// agreed something later. 0 if that never happened.
    pub fn alone(&self) -> u64 {
        let of = |r: &Record| serde_json::from_str::<serde_json::Value>(&r.value).is_ok_and(|v| !v["alone"].is_null());
        self.records.get(LOG).filter(|r| of(r)).map_or(0, |r| r.version)
    }

    fn record(&mut self, index: u64, key: &str, value: Option<&str>, expect: u64) -> Outcome {
        // Without control characters, its size in JSON is at most double.
        if !valid_name(key) || value.is_some_and(|v| v.len() > MAX_RECORD || v.chars().any(char::is_control)) {
            return reject(Code::Invalid, format!("invalid record: a valid name and up to {MAX_RECORD} bytes without control characters"));
        }
        let current = self.records.get(key);
        // What was asked for already holds: it is the repetition of an unconfirmed write.
        if current.map(|r| r.value.as_str()) == value {
            return Outcome::Record(current.map_or(0, |r| r.version));
        }
        // Creating it with the last entry read proves that it is not an old request that arrives
        // after the record was created and deleted.
        let good = match current {
            Some(r) => r.version == expect,
            None => expect == 0 || expect >= self.last_deletion,
        };
        if !good {
            return reject(Code::Conflict, format!("the record {key} has changed; read it again"));
        }
        let Some(value) = value else {
            self.records.remove(key);
            self.last_deletion = index;
            return Outcome::Record(0);
        };
        let others: usize = self.records.iter().filter(|(k, _)| *k != key).map(|(_, r)| r.value.len()).sum();
        if others + value.len() > MAX_RECORD_BYTES || current.is_none() && self.records.len() >= MAX_RECORDS {
            return reject(Code::Conflict, "there is no room for more records in the cluster");
        }
        self.records.insert(key.into(), Record { value: value.into(), version: index });
        Outcome::Record(index)
    }

    fn grant(&mut self, index: u64, vm: &str, node: u64, ms: u64, expired: Option<u64>) -> Outcome {
        if !valid_name(vm) || !valid_duration(ms) {
            return reject(Code::Invalid, "invalid VM name or duration (duration: 1 s to 10 min)");
        }
        match self.nodes.get(&node) {
            None => return reject(Code::NotFound, format!("there is no node {node}")),
            Some(n) if n.maintenance => {
                return reject(Code::Conflict, "the node is in maintenance: it accepts no new leases");
            }
            Some(_) => {}
        }
        let previous = self.leases.get(vm);
        let duration_ms = match previous {
            // Never shorter than the previous one: its old deadline could still be running.
            Some(c) if c.node == node => ms.max(c.duration_ms),
            Some(c) if expired != Some(c.renewed) => {
                return reject(Code::Conflict, format!("the lease on {vm} is held by node {}", c.node));
            }
            Some(_) => ms,
            None if self.leases.len() >= MAX_LEASES => {
                return reject(Code::Conflict, format!("the cluster allows at most {MAX_LEASES} leases"));
            }
            None => ms,
        };
        let c = Lease { vm: vm.into(), node, epoch: index, renewed: index, duration_ms };
        self.leases.insert(vm.into(), c.clone());
        Outcome::Lease(c)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(n: u8) -> (NodeSpec, PublicKey) {
        let d = NodeSpec {
            name: format!("n{n}"),
            address: format!("host{n}:7000"),
            domain: "a".into(),
            capacity: Capacity::default(),
        };
        (d, PublicKey([n; 32]))
    }

    fn register(e: &mut Data, i: u64, n: u8, voters: &[u64]) -> Outcome {
        let (data, key) = data(n);
        e.apply(i, &Command::Register { data, key }, &voters.iter().copied().collect())
    }

    fn grant(e: &mut Data, i: u64, node: u64, ms: u64, expired: Option<u64>) -> Outcome {
        e.apply(i, &Command::Grant { vm: "vm".into(), node, duration_ms: ms, expired }, &BTreeSet::new())
    }

    fn two_nodes() -> Data {
        let mut e = Data::default();
        assert_eq!(register(&mut e, 2, 1, &[1]), Outcome::Node(1));
        assert_eq!(register(&mut e, 3, 2, &[1]), Outcome::Node(3));
        e
    }

    #[test]
    fn registrations_never_reuse_ids() {
        let mut e = two_nodes();
        // A half-finished registration is replaced under another id; a voter's is not.
        assert_eq!(register(&mut e, 9, 2, &[1]), Outcome::Node(9));
        assert!(!e.nodes.contains_key(&3));
        assert!(matches!(register(&mut e, 10, 2, &[1, 9]), Outcome::Rejection(_)));
        assert!(matches!(register(&mut e, 11, 1, &[1, 9]), Outcome::Rejection(_)));
    }

    #[test]
    fn a_removal_is_judged_with_those_before() {
        let mut e = Data::default();
        for i in 1..=5 {
            register(&mut e, i, i as u8, &[]);
        }
        let voters: BTreeSet<u64> = (1..=5).collect();
        let judge = |e: &Data, node, up: &[u64]| e.removal(node, &voters, |n| up.contains(&n), |_| true);
        assert_eq!(judge(&e, 5, &[1, 2, 3]).refused, None);
        assert!(judge(&e, 1, &[1, 2, 3]).refused.unwrap().contains("not a majority"));
        assert!(judge(&e, 9, &[1, 2, 3]).refused.is_some());
        let (first, second) = (e.remove(5, "ana", 7).unwrap(), e.remove(4, "luis", 7).unwrap());
        assert!(matches!(e.apply(10, &first, &voters), Outcome::Record(_)));
        assert!(matches!(e.apply(11, &second, &voters), Outcome::Rejection(_)), "it has not seen the first");
        // Although 5 still votes.
        let r = judge(&e, 4, &[1, 2, 3]);
        assert_eq!((r.votes, r.votes_after, r.answering, r.refused), (4, 3, 3, None));
        assert!(judge(&e, 5, &[1, 2, 3]).refused.unwrap().contains("already"));
        assert_eq!(e.present().len(), 4);
        // One that answers has to be empty.
        e.apply(12, &Command::Grant { vm: "ha-vm-1".into(), node: 2, duration_ms: 1000, expired: None }, &voters);
        assert!(judge(&e, 2, &[1, 2, 3, 4]).refused.unwrap().contains("emptied"));
        assert_eq!(judge(&e, 2, &[1, 3, 4]).refused, None);
        // Also of one without a lease, as while it is moved.
        let mut put = |i, expect, armed: bool, wanted: &str| {
            let value = serde_json::json!({ "name": "db", "target": 3, "armed": armed, "wanted": wanted, "running": null }).to_string();
            assert_eq!(e.apply(i, &Command::Record { key: "ha-vm-2".into(), value: Some(value), expect }, &voters), Outcome::Record(i));
            [&[1, 2, 3, 4][..], &[1, 2, 4]].map(|up| judge(&e, 3, up))
        };
        let [up, lost] = put(13, 0, false, "running");
        assert!(up.busy && up.refused.unwrap().starts_with("db has no deadline on n3"));
        assert_eq!(lost.refused, None);
        assert_eq!(put(14, 13, false, "stopped").map(|r| r.refused), [None, None]);
        assert_eq!(put(15, 14, true, "running").map(|r| r.refused), [None, None]);
    }

    #[test]
    fn lease_epochs_always_grow() {
        let mut e = two_nodes();
        let Outcome::Lease(a) = grant(&mut e, 10, 1, 5000, None) else { panic!() };
        assert_eq!((a.epoch, a.node), (10, 1));
        // Without proof of expiry, or with one older than the last renewal, it does not move.
        assert!(matches!(grant(&mut e, 11, 3, 5000, None), Outcome::Rejection(_)));
        let renew = Command::Renew { vm: "vm".into(), node: 1, epoch: 10 };
        assert!(matches!(e.apply(12, &renew, &BTreeSet::new()), Outcome::Lease(_)));
        assert!(matches!(grant(&mut e, 13, 3, 5000, Some(10)), Outcome::Rejection(_)));
        let Outcome::Lease(b) = grant(&mut e, 14, 3, 5000, Some(12)) else { panic!() };
        assert_eq!((b.epoch, b.node), (14, 3));
        // The former owner can no longer renew or release.
        assert!(matches!(e.apply(15, &renew, &BTreeSet::new()), Outcome::Rejection(_)));
        let release = |node, epoch, renewed| Command::Release { vm: "vm".into(), node, epoch, renewed };
        assert!(matches!(e.apply(16, &release(1, 10, 12), &BTreeSet::new()), Outcome::Rejection(_)));
        assert_eq!(e.apply(17, &release(3, 14, 14), &BTreeSet::new()), Outcome::Done);
        let Outcome::Lease(c) = grant(&mut e, 18, 1, 5000, None) else { panic!() };
        assert!(c.epoch > b.epoch);
    }

    #[test]
    fn repeating_never_shortens_and_maintenance_blocks() {
        let mut e = two_nodes();
        grant(&mut e, 10, 1, 60_000, None);
        let Outcome::Lease(c) = grant(&mut e, 11, 1, 1000, None) else { panic!() };
        assert_eq!((c.epoch, c.duration_ms), (11, 60_000));
        e.apply(12, &Command::Maintenance { node: 3, active: true }, &BTreeSet::new());
        assert!(matches!(grant(&mut e, 13, 3, 1000, Some(11)), Outcome::Rejection(_)));
        assert!(matches!(grant(&mut e, 14, 1, 10, None), Outcome::Rejection(_)));
    }

    #[test]
    fn records_only_change_from_the_version_seen() {
        let mut e = Data::default();
        let mut put = |i, value: Option<&str>, expect| {
            e.apply(i, &Command::Record { key: "k".into(), value: value.map(Into::into), expect }, &BTreeSet::new())
        };
        assert_eq!(put(5, Some("a"), 0), Outcome::Record(5));
        // Repeating it says so without writing; another value needs the version.
        assert_eq!(put(6, Some("a"), 0), Outcome::Record(5));
        assert!(matches!(put(7, Some("b"), 0), Outcome::Rejection(_)));
        assert_eq!(put(8, Some("b"), 5), Outcome::Record(8));
        assert!(matches!(put(9, None, 5), Outcome::Rejection(_)));
        assert!(matches!(put(10, Some("a\n"), 8), Outcome::Rejection(_)));
        assert!(matches!(put(11, Some(&"a".repeat(MAX_RECORD + 1)), 8), Outcome::Rejection(_)));
        assert_eq!(put(12, None, 8), Outcome::Record(0));
        assert_eq!(put(13, None, 8), Outcome::Record(0));
        // An old request to create it does not bring it back; a new one does.
        assert!(matches!(put(14, Some("a"), 11), Outcome::Rejection(_)));
        assert_eq!(put(15, Some("a"), 14), Outcome::Record(15));
        // A cluster from before there were records.
        let old: Data = serde_json::from_str(r#"{"nodes":{},"leases":{}}"#).unwrap();
        assert!(old.records.is_empty());
    }

    #[test]
    fn a_log_that_went_on_alone_says_since_when() {
        let mut e = Data::default();
        let mut put = |i, v: &str, expect| {
            assert!(matches!(e.record(i, LOG, Some(v), expect), Outcome::Record(_)));
            e.alone()
        };
        assert_eq!(put(5, r#"{"id":"a"}"#, 0), 0);
        assert_eq!(put(900, r#"{"id":"a","alone":{"by":"n1","at":7}}"#, 5), 900);
        assert_eq!(Data::default().alone(), 0);
    }

    #[test]
    fn hidden_secrets_and_hex() {
        assert_eq!(format!("{:?}", Secret([7; 32])), "***");
        assert_eq!(from_hex(&to_hex(&[0, 171, 255])), Some(vec![0, 171, 255]));
        assert_eq!(from_hex("zz"), None);
        assert_eq!(from_hex("€a"), None);
    }

    #[test]
    fn addresses() {
        for d in ["a:1", "[::1]:7000", "10.0.0.1:65535"] {
            assert!(valid_address(d), "{d}");
        }
        for d in ["", "a", ":1", "a:0", "a:99999", "a b:1"] {
            assert!(!valid_address(d), "{d}");
        }
    }
}
