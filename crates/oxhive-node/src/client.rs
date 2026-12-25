//! The side of the VM manager. It blocks, for no longer than `limit`.

use crate::proto::{Ask, Fault, Result};
use serde::de::DeserializeOwned;
use std::path::Path;
use std::time::Duration;

const NOT_RUNNING: &str = "the service that reads the node (oxhive-node) is not running";

#[cfg(unix)]
pub fn ask<T: DeserializeOwned>(socket: &Path, ask: &Ask, limit: Duration) -> Result<T> {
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
            ErrorKind::NotFound | ErrorKind::ConnectionRefused => NOT_RUNNING.into(),
            ErrorKind::WouldBlock | ErrorKind::TimedOut => "the service that reads the node (oxhive-node) does not answer".into(),
            _ => format!("cannot talk to the service that reads the node (oxhive-node): {e}"),
        })
    })?;
    // It ends without a word if it dies halfway or does not know who we are.
    serde_json::from_slice::<Result<T>>(&out).map_err(|_| Fault::Absent("the service that reads the node (oxhive-node) did not give a complete answer".into()))?
}

#[cfg(not(unix))]
pub fn ask<T: DeserializeOwned>(_: &Path, _: &Ask, _: Duration) -> Result<T> {
    Err(Fault::Absent(NOT_RUNNING.into()))
}
