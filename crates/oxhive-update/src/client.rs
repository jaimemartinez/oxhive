//! The side of the VM manager. It blocks, for no longer than `limit` without an answer.

use crate::proto::{Ask, Fault, Result};
use serde::de::DeserializeOwned;
use std::io::Read;
use std::path::Path;
use std::time::Duration;

const NOT_RUNNING: &str = "the service that updates the node (oxhive-update) is not running";

/// `package` goes after the question: with `put`, its bytes.
#[cfg(unix)]
pub fn ask<T: DeserializeOwned>(socket: &Path, ask: &Ask, package: &mut dyn Read, limit: Duration) -> Result<T> {
    use crate::proto::MAX_ANSWER;
    use std::io::{ErrorKind, Write};
    let mut talk = || {
        let mut s = std::os::unix::net::UnixStream::connect(socket)?;
        s.set_read_timeout(Some(limit))?;
        s.set_write_timeout(Some(limit))?;
        let mut line = serde_json::to_vec(ask)?;
        line.push(b'\n');
        s.write_all(&line)?;
        // It answers before the end if it does not want it.
        match std::io::copy(package, &mut s) {
            Err(e) if ![ErrorKind::BrokenPipe, ErrorKind::ConnectionReset].contains(&e.kind()) => return Err(e),
            _ => {}
        }
        let _ = s.shutdown(std::net::Shutdown::Write);
        let mut out = vec![];
        s.take(MAX_ANSWER).read_to_end(&mut out)?;
        std::io::Result::Ok(out)
    };
    let out = talk().map_err(|e| {
        Fault::Absent(match e.kind() {
            ErrorKind::NotFound | ErrorKind::ConnectionRefused => NOT_RUNNING.into(),
            ErrorKind::WouldBlock | ErrorKind::TimedOut => "the service that updates the node (oxhive-update) does not answer".into(),
            _ => format!("cannot talk to the service that updates the node (oxhive-update): {e}"),
        })
    })?;
    serde_json::from_slice::<Result<T>>(&out).map_err(|_| Fault::Absent("the service that updates the node (oxhive-update) did not give a complete answer".into()))?
}

#[cfg(not(unix))]
pub fn ask<T: DeserializeOwned>(_: &Path, _: &Ask, _: &mut dyn Read, _: Duration) -> Result<T> {
    Err(Fault::Absent(NOT_RUNNING.into()))
}
