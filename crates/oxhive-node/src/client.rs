//! The side of the VM manager. It blocks, for no longer than `limit`.

use crate::proto::{Ask, Fault, Result};
use serde::{Serialize, de::DeserializeOwned};
use std::path::Path;
use std::time::Duration;

const READER: &str = "the service that reads the node (oxhive-node)";

pub fn ask<T: DeserializeOwned>(socket: &Path, ask: &Ask, limit: Duration) -> Result<T> {
    ask_to(READER, socket, ask, limit)
}

/// The same to another service like it, which `who` names for people.
#[cfg(unix)]
pub fn ask_to<T: DeserializeOwned>(who: &str, socket: &Path, ask: &impl Serialize, limit: Duration) -> Result<T> {
    use crate::proto::MAX_ANSWER;
    use std::io::{ErrorKind, Read, Write};
    let talk = || {
        let mut s = std::os::unix::net::UnixStream::connect(socket)?;
        s.set_read_timeout(Some(limit))?;
        s.set_write_timeout(Some(limit))?;
        let mut line = serde_json::to_vec(ask)?;
        line.push(b'\n');
        s.write_all(&line)?;
        let mut out = vec![];
        s.take(MAX_ANSWER).read_to_end(&mut out)?;
        std::io::Result::Ok(out)
    };
    let out = talk().map_err(|e| {
        Fault::Absent(match e.kind() {
            ErrorKind::NotFound | ErrorKind::ConnectionRefused => format!("{who} is not running"),
            ErrorKind::WouldBlock | ErrorKind::TimedOut => format!("{who} does not answer"),
            _ => format!("cannot talk to {who}: {e}"),
        })
    })?;
    // It ends without a word if it dies halfway or does not know who we are.
    serde_json::from_slice::<Result<T>>(&out).map_err(|_| Fault::Absent(format!("{who} did not give a complete answer")))?
}

#[cfg(not(unix))]
pub fn ask_to<T: DeserializeOwned>(who: &str, _: &Path, _: &impl Serialize, _: Duration) -> Result<T> {
    Err(Fault::Absent(format!("{who} is not running")))
}
