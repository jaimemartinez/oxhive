//! What the VM manager asks this module, one line of JSON each way through a unix socket, and the
//! description of locations and disks.

use crate::notes::Note;
use crate::proto::NodeId;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// In the data folder: the socket to ask things, and the folder with the sockets of the disks, in
/// one for each location.
pub const CONTROL: &str = "store/control.sock";
pub const DISKS: &str = "store/disks";
pub const MAX_LINE: u64 = 4 << 20;
/// The slot of a node is written in one byte, and 0 is nobody.
pub const MAX_MEMBERS: usize = 32;
/// The room that QEMU sees in a disk, for each GiB of its size: snapshots need more than one copy.
pub const ROOM: u64 = 16;

/// A node of a location.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Member {
    /// Never reused, unless another node takes the place of this one.
    pub slot: NodeId,
    /// The one it is paired with.
    pub fingerprint: String,
    pub name: String,
    /// Where its store listens, as host:port.
    pub address: String,
    /// It votes but keeps no data.
    pub witness: bool,
    /// It took the place of another one, so it starts without what that one had.
    #[serde(default)]
    pub replaced: bool,
    /// What fails at once with it: a rack, a room, a building. The copies of a disk go to different
    /// ones if they can. Empty: only the node itself.
    #[serde(default)]
    pub place: String,
}

/// A replicated location, which is the same in all its nodes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pool {
    pub id: String,
    pub name: String,
    /// Grows with each change. The highest one counts.
    pub rev: u64,
    pub members: Vec<Member>,
    /// How many nodes can fail without stopping a disk that does not say otherwise.
    #[serde(default)]
    pub failures: u32,
}

impl Pool {
    pub fn check(&self) -> Result<(), String> {
        let ok = |s: &str, max| !s.is_empty() && s.len() <= max && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b));
        if !ok(&self.id, 32) || !ok(&self.name, 32) || self.id.starts_with('.') {
            return Err("invalid name of the location".into());
        }
        if self.members.is_empty() || self.members.len() > MAX_MEMBERS {
            return Err(format!("a location has between 1 and {MAX_MEMBERS} nodes"));
        }
        for (i, m) in self.members.iter().enumerate() {
            if m.slot == 0 || m.slot > 255 || self.members[..i].iter().any(|o| o.slot == m.slot || o.fingerprint == m.fingerprint) {
                return Err("the same node appears twice".into());
            }
            if !m.place.is_empty() && !ok(&m.place, 32) {
                return Err(format!("the place of {} is not valid: letters, digits, dot, hyphen or underscore", m.name));
            }
            if m.address.rsplit_once(':').is_none_or(|(h, p)| h.is_empty() || p.parse::<u16>().is_err()) {
                return Err(format!("the address of {} has to be host:port", m.name));
            }
        }
        if self.members.iter().all(|m| m.witness) {
            return Err("some node has to keep data".into());
        }
        Ok(())
    }
}

/// What this node puts in a location.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Share {
    pub pool: Pool,
    pub folder: PathBuf,
    pub capacity_mib: u64,
}

/// What a disk asks for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rules {
    /// How many nodes keep the data, and how many can fail without losing it nor stopping.
    pub copies: u32,
    pub failures: u32,
}

/// Where it is now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Spot {
    /// Slots that keep the data, and the one that only votes.
    pub nodes: Vec<NodeId>,
    pub witness: Option<NodeId>,
}

/// Of the description of a disk. A node leaves alone those with a higher one: they have rules that it
/// does not know, and it would break them.
pub const FORMAT: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Disk {
    pub format: u32,
    /// 48 random bits.
    pub id: u64,
    pub pool: String,
    /// For people.
    pub label: String,
    pub size_gib: u64,
    pub rules: Rules,
    pub at: Spot,
    pub created: u64,
    /// For ever.
    pub deleted: bool,
}

impl Disk {
    /// The name of its socket, which is also how a machine calls it.
    pub fn file(id: u64) -> String {
        format!("{id:012x}.nbd")
    }

    pub fn parse(file: &str) -> Option<u64> {
        let hex = file.strip_suffix(".nbd").filter(|h| h.len() == 12)?;
        u64::from_str_radix(hex, 16).ok().filter(|id| Self::file(*id) == file)
    }

    pub fn voters(&self) -> impl Iterator<Item = NodeId> {
        self.at.nodes.iter().copied().chain(self.at.witness)
    }

    /// Its socket, starting at the data folder.
    pub fn socket(&self) -> PathBuf {
        Path::new(DISKS).join(&self.pool).join(Self::file(self.id))
    }

    /// Size that QEMU sees, in blocks. Nothing is taken until it is written.
    pub fn blocks(&self) -> u64 {
        (self.size_gib * ROOM + 16) << 18
    }
}

/// Whether a path is that of the socket of a disk.
pub fn is_disk(path: &Path) -> bool {
    path.file_name().and_then(|n| n.to_str()).is_some_and(|n| Disk::parse(n).is_some())
}

/// Whether a disk needs a witness, or why it cannot be.
pub fn needs_witness(copies: u32, failures: u32) -> Result<bool, String> {
    let votes = copies.max(2 * failures + 1);
    match votes.checked_sub(copies) {
        _ if copies == 0 || copies > 5 => Err("between 1 and 5 copies".into()),
        Some(w) if failures >= copies || w > 1 => Err(format!("{copies} copies cannot tolerate {failures} failures")),
        w => Ok(w == Some(1)),
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Ask {
    /// Everything: locations, their nodes and their disks.
    Status {},
    /// Joins a location or changes it.
    Join { share: Share },
    /// Leaves it. Refused while it has disks here.
    Leave { pool: String },
    Create { pool: String, label: String, size_gib: u64, copies: u32, failures: u32 },
    /// `mine`: only if no machine of another node had it last. False if one did, and then nothing is deleted.
    Delete { disk: u64, mine: bool },
    /// Whether this node could use the disk now, with the latest data. Changes nothing.
    CanOpen { disk: u64, guard: Option<u64> },
    /// Takes the disk for a machine that is about to start, which will ask for it by `session`: if
    /// another node takes it later, that machine will never have it back. `force`: even if the
    /// node that had it does not answer.
    Open { disk: u64, session: String, guard: Option<u64>, force: bool },
    /// Lets a machine that is on its way here read, by `session`, a disk that the node it comes from is
    /// still using. What it writes waits until the disk is taken with `Open` and the same session.
    Follow { disk: u64, session: String },
    /// Asks and writes as much as taking the disk would, without taking it: what it takes is what a
    /// machine that comes here would be stopped for.
    Rehearse { disk: u64 },
    /// The machine stays on this node for good, although another one may have taken the disk. If it
    /// did, whoever had it here before does not get it back: the machine has to start again.
    Keep { disk: u64 },
    /// A person decides to go on with the data that there is, when a disk stopped because some of it
    /// was forgotten: what only one node still has is given up.
    GoOn { disk: u64 },
    /// What was put aside of a disk, its data, one piece after another, or discarding it for good. What
    /// is read or discarded is named with its part and its place.
    Asides { disk: u64 },
    TakeAside { disk: u64, pieces: Vec<(u64, u64)> },
    DiscardAside { disk: u64, pieces: Vec<(u64, u64)> },
    /// Keeps a note in the nodes of a location, or reads it. See `notes.rs`.
    Put { pool: String, note: Note },
    Get { pool: String, name: String },
    /// Limit for repairs, in MiB per second.
    Repair { mib: u64 },
}

/// Why a disk is stopped until a person decides, or that they decided to go on, and in which epoch.
/// What proves it is only seen while nobody else takes the disk.
pub fn stop_note(disk: u64) -> String {
    format!("stop-{disk:012x}")
}

/// How that note begins once they have decided.
pub const FORGIVEN: &str = "forgiven ";

/// How a disk is, for people and for the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Safety {
    /// Everything it promises.
    Complete,
    /// On its way to that.
    Rebuilding,
    /// It works, but another failure would stop it or lose data.
    AtRisk,
    /// It cannot be used.
    Stopped,
    /// Nobody has looked yet, or it is something that only a later version knows.
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DiskState {
    pub id: u64,
    pub safety: Safety,
    pub words: String,
    /// Percentage done and seconds left, while rebuilding.
    pub done: Option<u32>,
    pub left: Option<u64>,
    /// Name of the node that is using it.
    pub used_by: Option<String>,
    /// Bytes taken in one copy, if one that has everything said so lately.
    #[serde(default)]
    pub stored: Option<u64>,
    /// It waits for a person to decide: see `Ask::GoOn`.
    #[serde(default)]
    pub forgotten: bool,
    /// Unix seconds.
    pub at: u64,
}

/// A block that only one node still had, of which something newer was lost: it is kept apart until a person discards it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PutAside {
    pub part: u64,
    pub place: u64,
    /// Where it was in the disk, in bytes, and which node had it. Nothing if that can no longer be read.
    pub at: Option<u64>,
    pub node: Option<NodeId>,
    /// When the disk was taken by who wrote it, and by who put it aside, in Unix seconds.
    pub written: u64,
    pub kept: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NodeState {
    pub slot: NodeId,
    pub connected: bool,
    /// Not ready, but this has only just begun and there is still nothing wrong.
    #[serde(default)]
    pub connecting: bool,
    /// What is wrong with it.
    pub problem: Option<String>,
    pub free: u64,
    pub total: u64,
    /// Bytes checked by the last complete scrub and when it ended.
    pub scrubbed: Option<u64>,
    /// Damaged pieces found since it started.
    pub damaged: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PoolState {
    pub share: Share,
    pub me: NodeId,
    pub nodes: Vec<NodeState>,
    pub disks: Vec<(Disk, DiskState)>,
    /// How many blocks each disk has put aside, if any.
    #[serde(default)]
    pub asides: std::collections::BTreeMap<u64, u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fault {
    /// The module is not there, as opposed to having refused.
    pub absent: bool,
    pub message: String,
}

impl Fault {
    pub fn absent(message: impl Into<String>) -> Self {
        Self { absent: true, message: message.into() }
    }
}

impl From<String> for Fault {
    fn from(message: String) -> Self {
        Self { absent: false, message }
    }
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Fault {}

/// Of a question. `len`: what was seen of it.
pub fn too_long(len: u64) -> String {
    format!("the store (oxhive-store) was asked something of {len} bytes or more, and it takes up to {MAX_LINE}")
}

#[cfg(unix)]
const NOT_RUNNING: &str = "the service of the replicated disks (oxhive-store) is not running on this node";

/// Asks and waits, for no longer than `limit` once it is connected.
#[cfg(unix)]
pub fn ask<T: DeserializeOwned>(data: &Path, ask: &Ask, limit: Duration) -> Result<T, Fault> {
    use std::io::{ErrorKind, Read, Write};
    let mut line = serde_json::to_vec(ask).map_err(|e| Fault::from(e.to_string()))?;
    line.push(b'\n');
    if line.len() as u64 > MAX_LINE {
        return Err(too_long(line.len() as u64).into());
    }
    let talk = || {
        let mut s = std::os::unix::net::UnixStream::connect(data.join(CONTROL))?;
        s.set_read_timeout(Some(limit))?;
        s.set_write_timeout(Some(limit))?;
        // One that is refused before it was read whole has its answer waiting, with why.
        let sent = s.write_all(&line);
        let mut out = vec![];
        let got = s.take(MAX_LINE).read_to_end(&mut out);
        if out.is_empty() {
            sent?;
            got?;
        }
        std::io::Result::Ok(out)
    };
    let out = talk().map_err(|e| {
        Fault::absent(match e.kind() {
            ErrorKind::NotFound | ErrorKind::ConnectionRefused => NOT_RUNNING.into(),
            ErrorKind::WouldBlock | ErrorKind::TimedOut => "the store (oxhive-store) does not answer".into(),
            _ => format!("cannot talk to the store (oxhive-store): {e}"),
        })
    })?;
    let answer: Result<T, Fault> = serde_json::from_slice(&out).map_err(|_| Fault::absent("the store (oxhive-store) did not give a complete answer"))?;
    answer
}

#[cfg(not(unix))]
pub fn ask<T: DeserializeOwned>(_: &Path, _: &Ask, _: Duration) -> Result<T, Fault> {
    Err(Fault::absent("replicated disks need Linux on this node"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_which_disks_are_possible() {
        for (copies, failures, witness) in [(1, 0, false), (2, 0, false), (2, 1, true), (3, 1, false), (3, 0, false), (4, 2, true), (5, 2, false)] {
            assert_eq!(needs_witness(copies, failures), Ok(witness), "{copies} {failures}");
        }
        for (copies, failures) in [(0, 0), (1, 1), (2, 2), (3, 2), (6, 1)] {
            assert!(needs_witness(copies, failures).is_err(), "{copies} {failures}");
        }
        assert_eq!(Disk::parse(&Disk::file(77)), Some(77));
        for bad in ["77.nbd", "00000000004G.nbd", "../000000000001.nbd", "00000000004d"] {
            assert_eq!(Disk::parse(bad), None);
        }
    }

    /// The manager may be of another version than the service, until both have started again after an update.
    #[test]
    fn a_later_version_is_refused_or_read_as_far_as_it_is_known() {
        // What it would have done is not what was asked.
        for ask in [r#"{"status":{"more":1}}"#, r#"{"a_new_one":{}}"#, r#"{"open":{"disk":1,"session":"s","guard":null,"force":false,"more":true}}"#] {
            assert!(serde_json::from_str::<Ask>(ask).is_err(), "{ask}");
        }
        let node = r#"{"slot":1,"connected":true,"problem":null,"free":1,"total":2,"scrubbed":null,"damaged":0,"more":1}"#;
        let disk = r#"{"format":1,"id":9,"pool":"p","label":"l","size_gib":1,"rules":{"copies":1,"failures":0,"more":1},"at":{"nodes":[1],"witness":null},"created":5,"deleted":false,"more":1}"#;
        let state = r#"{"id":9,"safety":"a_new_one","words":"w","done":null,"left":null,"used_by":null,"at":3,"more":1}"#;
        let share = r#"{"pool":{"id":"p","name":"p","rev":1,"members":[],"more":1},"folder":"/f","capacity_mib":1,"more":1}"#;
        let answer = format!(r#"{{"Ok":[{{"share":{share},"me":1,"nodes":[{node}],"disks":[[{disk},{state}]],"more":1}}]}}"#);
        let all = serde_json::from_str::<Result<Vec<PoolState>, Fault>>(&answer).unwrap().unwrap();
        assert_eq!((all[0].nodes[0].total, all[0].disks[0].0.id, all[0].disks[0].1.safety), (2, 9, Safety::Unknown));
        for s in [Safety::Complete, Safety::Rebuilding, Safety::AtRisk, Safety::Stopped, Safety::Unknown] {
            assert_eq!(serde_json::from_value::<Safety>(serde_json::to_value(s).unwrap()).unwrap(), s);
        }
    }
}
