//! What is asked of the VM manager of this node, and its HTTP client. The contract is in
//! docs/HA.md: the safety of the whole depends on the manager keeping it.

use crate::clock::{self, Ms};
use crate::model::Answer;
use oxhive_placement::promise::{Given, Memory};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

pub type BoxFut<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Off {
    /// It has not run since the manager can remember.
    Idle,
    /// Its guest or a person switched it off.
    Asked,
    Crashed,
    /// Stopped by its deadline or by `stop`.
    Ended,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum State {
    /// Without `until` it has no deadline: nobody would stop it if this module died.
    Running { until: Option<Ms> },
    Off { why: Off },
    /// Leaving for another node; until it says otherwise, nobody knows where it is. With a note, a person has to
    /// look at it: that move cannot go on, or the files of a machine that does not run cannot be read.
    Moving,
    /// It belongs to another node. Told until `free`.
    Moved { to: u64 },
}

/// A machine of this node, as its manager sees it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Local {
    pub id: u32,
    pub identity: String,
    pub name: String,
    pub cpu: u64,
    pub memory_mib: u64,
    #[serde(default)]
    pub cpu_guaranteed: u64,
    #[serde(default)]
    pub memory_guaranteed: u64,
    #[serde(default)]
    pub disks_memory: u64,
    /// Protected: the manager never starts it by itself.
    pub marked: bool,
    /// Highest epoch it has been given; lower ones are refused.
    pub epoch: u64,
    /// Why the last start or move failed.
    #[serde(default)]
    pub note: String,
    /// The drives of NFS with its disks, by the mark of their location.
    #[serde(default)]
    pub drives: BTreeSet<String>,
    /// It is as if it ran, deadline included, but its guest does not run yet.
    #[serde(default)]
    pub starting: bool,
    /// Changes when the shared copy of its files does. Empty if it is not known.
    #[serde(default)]
    pub seen: String,
    /// It was the system that ended it, because this node had no memory left. Goes with `crashed`.
    #[serde(default)]
    pub starved: bool,
    /// It runs, but `hold` has paused it, and only a person decides about it.
    #[serde(default)]
    pub held: bool,
    #[serde(flatten)]
    pub state: State,
}

const HELD: &str = "another node started it while it ran here, so two copies wrote on its disk. This one is paused and writes nothing more. Look at the disk of the other one before switching this one off";

impl Local {
    /// Why it waits for a person. A move that goes well has no note.
    pub fn stuck(&self) -> Option<&str> {
        if self.held {
            return Some(HELD);
        }
        (self.state == State::Moving && !self.note.is_empty()).then_some(&self.note)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeRef {
    pub id: u64,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ask {
    /// It is told the memory with which its node is in the cluster, if that is not all that it has or it is not known.
    List { given: Option<Given> },
    /// The number may belong to another machine of the host, made meanwhile: every order says whose it is.
    /// `seen` is what the node that has it says of its shared copy: with the same one there is nothing new to look at.
    CanStart { id: u32, identity: String, seen: String },
    CanMove { id: u32, to: NodeRef },
    /// Starts it with a deadline that holds even if the manager and this module die.
    Start { id: u32, identity: String, epoch: u64, until: Ms },
    /// Moves the deadline, or gives one to a machine that had none, and marks it as protected.
    Extend { id: u32, identity: String, epoch: u64, until: Ms },
    /// Only marks it as protected and closes the epoch, if it is off. Refused if it runs.
    Mark { id: u32, identity: String, epoch: u64 },
    /// Asks the guest to shut down. Returns at once.
    Shutdown { id: u32, identity: String },
    /// Ends it. Once it answers, it is off and nothing asked with that epoch or a lower one can start it.
    /// If the number is another machine's, that one goes on, and the rest holds all the same.
    Stop { id: u32, identity: String, epoch: u64 },
    /// Removes the deadline and the mark, unless it has been given a higher epoch. Of a machine
    /// that was moved, erases its trace, but only with an epoch above the one it had.
    /// `to`: where it is to be moved, for the list of tasks.
    Free { id: u32, identity: String, epoch: u64, to: Option<NodeRef> },
    /// Pauses it without letting it write anything more, not even what QEMU has in its memory for its disk. It stays so until a
    /// person decides. Refused if it has a deadline or is being moved.
    Hold { id: u32, identity: String },
    /// Moves it, running, to another node. Returns at once; refused while it has a deadline.
    Migrate { id: u32, identity: String, to: NodeRef },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Got {
    Done,
    /// And who this node is for the server of each drive of NFS that it has, and how much memory it has for its machines.
    Machines(Vec<Local>, BTreeMap<String, String>, Option<Memory>),
    Answer(Answer),
    /// It did not start, but nothing is wrong with it: another one still has its disks locked, maybe a node that
    /// failed, or their drive does not answer.
    Locked(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// It was not done and will not be.
    Refused(String),
    /// It may have been done, or may still be.
    Unknown(String),
}

pub trait Driver: Send + Sync + 'static {
    fn call<'a>(&'a self, ask: &'a Ask) -> BoxFut<'a, Result<Got, Failure>>;
    /// The same, and it leaves written why for people.
    fn call_because<'a>(&'a self, ask: &'a Ask, _why: &'a str) -> BoxFut<'a, Result<Got, Failure>> {
        self.call(ask)
    }
}

/// Minimal HTTP on loopback. `Err` means that it is not known what happened.
pub async fn http(addr: SocketAddr, method: &str, path: &str, token: &str, body: Option<Value>, limit: Duration) -> Result<(u16, Vec<u8>), String> {
    if !addr.ip().is_loopback() {
        return Err(format!("{addr} is not on this machine"));
    }
    let work = async {
        let mut s = TcpStream::connect(addr).await.map_err(|e| e.to_string())?;
        let body = body.map(|b| b.to_string()).unwrap_or_default();
        let head = format!(
            "{method} {path} HTTP/1.0\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        s.write_all((head + &body).as_bytes()).await.map_err(|e| e.to_string())?;
        let mut r = Vec::new();
        s.take(16 << 20).read_to_end(&mut r).await.map_err(|e| e.to_string())?;
        let end = r.windows(4).position(|w| w == b"\r\n\r\n").ok_or("incomplete answer")?;
        let status = String::from_utf8_lossy(&r[..end]).split(' ').nth(1).and_then(|c| c.parse().ok()).ok_or("it does not speak HTTP")?;
        Ok((status, r.split_off(end + 4)))
    };
    tokio::time::timeout(limit, work).await.map_err(|_| "no answer in time".to_string())?
}

pub(crate) fn message(body: &[u8]) -> String {
    let v: Value = serde_json::from_slice(body).unwrap_or_default();
    v["message"].as_str().unwrap_or("refused without a reason").chars().filter(|c| !c.is_control()).take(300).collect()
}

/// The VM manager over HTTP. It proves who it is with the token of this module, which the
/// manager reads from the data folder, as with `oxhive-watch`.
pub struct HttpDriver {
    pub addr: SocketAddr,
    pub token: String,
    pub limit: Duration,
    pub which: Arc<Which>,
}

/// What each side has to know of the other: which log this is, and the highest number that the machines have seen.
/// Another cluster may see the same disks, and have started them with higher ones.
#[derive(Default)]
pub struct Which {
    /// Empty if only earlier versions have led the cluster.
    pub log: Mutex<String>,
    pub applied: AtomicU64,
    pub highest: AtomicU64,
    pub(crate) rising: AtomicBool,
    pub(crate) told: Mutex<Option<String>>,
}

#[derive(Serialize, Deserialize)]
pub struct Machines {
    /// Clock of the manager: the deadlines only mean something if it is the same as ours.
    pub now: Ms,
    pub machines: Vec<Local>,
    /// Of any start that is written in this node or beside the disks.
    #[serde(default)]
    pub highest: u64,
    #[serde(default)]
    pub drives: BTreeMap<String, String>,
    #[serde(default)]
    pub for_machines: Option<Memory>,
}

/// Clocks of the same kind only differ in how they round.
const CLOCK_TOLERANCE: Ms = 100;

impl HttpDriver {
    async fn ask(&self, ask: &Ask, why: &str) -> Result<Got, Failure> {
        let (id, what, mut body) = match ask {
            Ask::List { given } => {
                let before = clock::now();
                let m: Machines = self.send("GET", &given.map_or("/ha/machines".into(), |g| format!("/ha/machines?given_mib={}&chosen={}", g.mib, g.chosen)), None).await?;
                self.which.highest.store(m.highest, Ordering::SeqCst);
                // It read its clock at some point between these two.
                return if m.now + CLOCK_TOLERANCE < before || m.now > clock::now() + CLOCK_TOLERANCE {
                    Err(Failure::Refused("the VM manager uses another clock, so its deadlines cannot be trusted".into()))
                } else {
                    Ok(Got::Machines(m.machines, m.drives, m.for_machines))
                };
            }
            Ask::CanStart { id, identity, seen } => (id, "can-start", json!({ "identity": identity, "seen": seen })),
            Ask::CanMove { id, to } => (id, "can-move", json!({ "to": to })),
            Ask::Start { id, identity, epoch, until } => (id, "start", json!({ "identity": identity, "epoch": epoch, "until": until })),
            Ask::Extend { id, identity, epoch, until } => (id, "extend", json!({ "identity": identity, "epoch": epoch, "until": until })),
            Ask::Mark { id, identity, epoch } => (id, "mark", json!({ "identity": identity, "epoch": epoch })),
            Ask::Shutdown { id, identity } => (id, "shutdown", json!({ "identity": identity })),
            Ask::Stop { id, identity, epoch } => (id, "stop", json!({ "identity": identity, "epoch": epoch, "why": why })),
            Ask::Free { id, identity, epoch, to } => (id, "free", json!({ "identity": identity, "epoch": epoch, "to": to })),
            Ask::Hold { id, identity } => (id, "hold", json!({ "identity": identity })),
            Ask::Migrate { id, identity, to } => (id, "migrate", json!({ "identity": identity, "to": to })),
        };
        body["log"] = json!(*self.which.log.lock().unwrap());
        body["applied"] = json!(self.which.applied.load(Ordering::SeqCst));
        let path = format!("/ha/machines/{id}/{what}");
        match ask {
            Ask::CanStart { .. } => self.send("POST", &path, Some(body)).await.map(Got::Answer),
            Ask::CanMove { .. } => {
                // The other node has to answer too, and it may have much to do.
                let (status, body) = http(self.addr, "POST", &path, &self.token, Some(body), self.limit * 3).await.map_err(Failure::Unknown)?;
                read(status, &body).map(Got::Answer)
            }
            Ask::Start { .. } => {
                // Its disks may be on a network drive, and nothing else about it can be asked meanwhile.
                let (status, body) = http(self.addr, "POST", &path, &self.token, Some(body), self.limit * 3).await.map_err(Failure::Unknown)?;
                if status == 423 { Ok(Got::Locked(message(&body))) } else { read::<Value>(status, &body).map(|_| Got::Done) }
            }
            _ => self.send::<Value>("POST", &path, Some(body)).await.map(|_| Got::Done),
        }
    }

    async fn send<T: DeserializeOwned>(&self, method: &str, path: &str, body: Option<Value>) -> Result<T, Failure> {
        let (status, body) = http(self.addr, method, path, &self.token, body, self.limit).await.map_err(Failure::Unknown)?;
        read(status, &body)
    }
}

fn read<T: DeserializeOwned>(status: u16, body: &[u8]) -> Result<T, Failure> {
    match status {
        200 => serde_json::from_slice(body).map_err(|e| Failure::Unknown(format!("unexpected answer: {e}"))),
        400..500 => Err(Failure::Refused(message(body))),
        _ => Err(Failure::Unknown(format!("the VM manager answered with code {status}: {}", message(body)))),
    }
}

impl Driver for HttpDriver {
    fn call<'a>(&'a self, ask: &'a Ask) -> BoxFut<'a, Result<Got, Failure>> {
        self.call_because(ask, "")
    }

    fn call_because<'a>(&'a self, ask: &'a Ask, why: &'a str) -> BoxFut<'a, Result<Got, Failure>> {
        Box::pin(self.ask(ask, why))
    }
}

/// Reads the token of another module each time, in case it starts later or changes it.
pub(crate) struct Access {
    pub dir: PathBuf,
}

impl Access {
    pub fn read(&self) -> Result<(SocketAddr, String), String> {
        let read = |f: &str| std::fs::read_to_string(self.dir.join(f)).map_err(|_| "this node is not in a cluster or its module is not running".to_string());
        let addr = read("api.addr")?.trim().parse().map_err(|_| "the address of the cluster module is damaged")?;
        let token = read("api.token")?.trim().to_string();
        if !token.bytes().all(|b| b.is_ascii_graphic()) {
            return Err("the token of the cluster module is damaged".into());
        }
        Ok((addr, token))
    }
}
