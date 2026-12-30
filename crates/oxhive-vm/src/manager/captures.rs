//! What goes by the card of a machine, to a file that deletes itself. The capture is made by `oxhive-trace`, which
//! gets the file open: it never knows where it is. The files are in a folder that only this program reads.

use super::Manager;
use super::storage::free_space;
use crate::error::{Error, Result};
use crate::model::Network;
use oxhive_trace::client::{self, Stop};
use oxhive_trace::proto::{Captured, Card, Fault, MAX_CAPTURE, MAX_MIB, Pair, SOCKET, Tried};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Together, in MiB, counting what those that go on may still take.
const TOTAL: u64 = 500;
/// What is left for the node.
const SPARE: u64 = 1 << 30;
pub const KEEP: Duration = Duration::from_secs(3600);

enum State {
    Going(Stop),
    Ended(std::result::Result<Captured, Fault>, u64),
}

struct Capture {
    about: Value,
    mib: u64,
    state: State,
}

pub struct Captures {
    socket: RwLock<PathBuf>,
    list: Mutex<BTreeMap<String, Capture>>,
}

impl Default for Captures {
    fn default() -> Self {
        Self { socket: RwLock::new(SOCKET.into()), list: Mutex::default() }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewCapture {
    pub machine: u32,
    pub network: String,
    pub seconds: u64,
    pub mib: u64,
    /// Not only the headers.
    #[serde(default)]
    pub whole: bool,
}

fn said(f: Fault) -> Error {
    match f {
        Fault::Absent(m) => Error { status: axum::http::StatusCode::SERVICE_UNAVAILABLE, message: m },
        Fault::Refused(m) => Error::conflict(m),
        Fault::Failed(m) => Error { status: axum::http::StatusCode::INTERNAL_SERVER_ERROR, message: m },
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Nobody else, not even for a moment.
fn private_file(dir: &Path, name: &str) -> std::io::Result<File> {
    let mut b = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.recursive(true).create(dir)?;
    let mut o = File::options();
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    o.write(true).create_new(true).open(dir.join(name))
}

impl Manager {
    pub fn use_trace_service(&self, socket: PathBuf) {
        *self.captures.socket.write().unwrap() = socket;
    }

    fn trace_service(&self) -> PathBuf {
        self.captures.socket.read().unwrap().clone()
    }

    fn captures_dir(&self) -> PathBuf {
        self.data.join("captures")
    }

    /// Those of before a restart have nobody who deletes them in time.
    pub fn delete_old_captures(&self) {
        match std::fs::remove_dir_all(self.captures_dir()) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => eprintln!("Warning: the captures of before could not be deleted from {}: {e}", self.captures_dir().display()),
            _ => {}
        }
    }

    pub async fn follow_packet(&self, pair: Pair, seconds: u64) -> Result<Tried> {
        let socket = self.trace_service();
        tokio::task::spawn_blocking(move || client::try_it(&socket, pair, seconds)).await.map_err(|e| said(Fault::Failed(e.to_string())))?.map_err(said)
    }

    pub async fn start_capture(self: &Arc<Self>, c: NewCapture, by: &str) -> Result<Value> {
        if !(1..=MAX_CAPTURE).contains(&c.seconds) || !(1..=MAX_MIB).contains(&c.mib) {
            return Err(Error::bad(format!("A capture has up to {MAX_CAPTURE} seconds and {MAX_MIB} MiB")));
        }
        let e = self.entry(c.machine)?;
        let vm = e.vm();
        let card = vm.settings.networks.iter().find(|x| matches!(&x.network, Network::Named { network, .. } if *network == c.network));
        let card = card.ok_or_else(|| Error::conflict(format!("The machine has no card on {}. Only what goes by the networks of Oxhive can be captured, and not by NAT or by a switch of the node", c.network)))?;
        if e.runtime().is_none() {
            return Err(Error::conflict("The machine is off, so nothing goes by its card"));
        }
        let mac = octets(&vm.mac(card)).ok_or_else(|| Error::conflict("The address of its card is not understood"))?;
        let port = self.sync_ports().await?.into_iter().find(|p| p.vm == c.machine && p.network == c.network);
        let tap = port.and_then(|p| p.tap).and_then(|t| Card::try_from(t).ok()).ok_or_else(|| Error::conflict("Its card is not connected now"))?;
        let free = free_space(&self.data)?;
        if free < SPARE + (c.mib << 20) {
            return Err(Error::conflict(format!("The drive of Oxhive has only {} MiB free, and a capture must not fill it", free >> 20)));
        }

        let began = now();
        let id = {
            let mut list = self.captures.list.lock().unwrap();
            let taken: u64 = list.values().map(|c| match &c.state { State::Going(_) => c.mib << 20, State::Ended(Ok(d), _) => d.bytes, State::Ended(..) => 0 }).sum();
            if taken + (c.mib << 20) > TOTAL << 20 {
                return Err(Error::conflict(format!("The captures of this node take {} MiB, and together they have up to {TOTAL}. Delete one, or ask for a smaller one", taken >> 20)));
            }
            let id = (0..).map(|n| if n == 0 { format!("{}-{}-{began}", c.machine, c.network) } else { format!("{}-{}-{began}-{n}", c.machine, c.network) }).find(|id| !list.contains_key(id)).unwrap_or_default();
            let file = private_file(&self.captures_dir(), &id)?;
            let doing = client::capture(&self.trace_service(), tap, mac, c.seconds, c.mib, c.whole, &file).and_then(|d| Ok((d.stopper()?, d)));
            let (stop, doing) = doing.map_err(|e| { let _ = std::fs::remove_file(self.captures_dir().join(&id)); said(e) })?;
            let about = json!({ "id": id, "machine": c.machine, "network": c.network, "by": by, "whole": c.whole, "seconds": c.seconds, "mib": c.mib, "began": began });
            list.insert(id.clone(), Capture { about, mib: c.mib, state: State::Going(stop) });
            let (this, name) = (self.clone(), id.clone());
            tokio::spawn(async move {
                let r = tokio::task::spawn_blocking(move || client::captured(doing)).await.unwrap_or_else(|e| Err(Fault::Failed(e.to_string())));
                let failed = r.is_err();
                if let Some(c) = this.captures.list.lock().unwrap().get_mut(&name) {
                    c.state = State::Ended(r, now() + KEEP.as_secs());
                }
                if failed {
                    let _ = std::fs::remove_file(this.captures_dir().join(&name));
                }
                tokio::time::sleep(KEEP).await;
                let _ = this.delete_capture(&name);
            });
            id
        };
        Ok(json!({ "id": id }))
    }

    pub fn list_captures(&self) -> Value {
        let list = self.captures.list.lock().unwrap();
        json!(list.values().map(|c| {
            let mut v = c.about.clone();
            match &c.state {
                State::Going(_) => v["state"] = json!("running"),
                State::Ended(Ok(d), until) => (v["state"], v["result"], v["until"]) = (json!("ready"), json!(d), json!(until)),
                State::Ended(Err(f), until) => (v["state"], v["error"], v["until"]) = (json!("failed"), json!(f.to_string()), json!(until)),
            }
            v
        }).collect::<Vec<_>>())
    }

    pub fn has_capture(&self, id: &str) -> bool {
        self.captures.list.lock().unwrap().contains_key(id)
    }

    pub fn stop_capture(&self, id: &str) -> Result<()> {
        match self.captures.list.lock().unwrap().get(id).map(|c| &c.state) {
            Some(State::Going(s)) => s.stop(),
            Some(_) => {}
            None => return Err(gone()),
        }
        Ok(())
    }

    /// Only one that ended, open: if it is deleted meanwhile, it still gets there whole.
    pub fn read_capture(&self, id: &str) -> Result<(File, u64)> {
        let list = self.captures.list.lock().unwrap();
        match list.get(id).map(|c| &c.state) {
            Some(State::Ended(Ok(_), _)) => {}
            Some(State::Ended(Err(f), _)) => return Err(Error::conflict(f.to_string())),
            Some(State::Going(_)) => return Err(Error::conflict("It has not ended yet. Stop it first")),
            None => return Err(gone()),
        }
        let f = File::open(self.captures_dir().join(id))?;
        let size = f.metadata()?.len();
        Ok((f, size))
    }

    pub fn delete_capture(&self, id: &str) -> Result<()> {
        let mut list = self.captures.list.lock().unwrap();
        // The name of a file only comes from the list.
        let Some(c) = list.get(id) else { return Err(gone()) };
        if let State::Going(s) = &c.state {
            s.stop();
        }
        match std::fs::remove_file(self.captures_dir().join(id)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
        list.remove(id);
        Ok(())
    }
}

fn gone() -> Error {
    Error::not_found("There is no such capture. They delete themselves after an hour")
}

fn octets(text: &str) -> Option<[u8; 6]> {
    let parts: Vec<_> = text.split(':').map(|p| u8::from_str_radix(p, 16)).collect::<std::result::Result<_, _>>().ok()?;
    parts.try_into().ok()
}
