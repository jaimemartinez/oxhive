//! The side of the VM manager. It blocks, for no longer than `limit` once it is connected.

use crate::proto::{Ask, Fault, Result, Why};
use serde::de::DeserializeOwned;
use std::path::Path;
use std::time::Duration;

const NOT_RUNNING: &str = "the folders module (oxhive-folders) is not running on this node. To turn it on, write the folders in /etc/oxhive/folders.toml and run \"apt update && apt install virtiofsd && systemctl enable --now oxhive-folders\" in a terminal of the node, as root";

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
    let out = talk().map_err(|e| match e.kind() {
        ErrorKind::NotFound | ErrorKind::ConnectionRefused => Fault::new(Why::Absent, NOT_RUNNING),
        ErrorKind::WouldBlock | ErrorKind::TimedOut => Fault::new(Why::Absent, "the folders module (oxhive-folders) does not answer"),
        _ => Fault::new(Why::Absent, format!("cannot talk to the folders module (oxhive-folders): {e}")),
    })?;
    // It ends without a word if it dies halfway or does not know who we are.
    let answer: std::result::Result<T, Fault> = serde_json::from_slice(&out).map_err(|_| Fault::new(Why::Absent, "the folders module (oxhive-folders) did not give a complete answer"))?;
    answer
}

#[cfg(not(unix))]
pub fn ask<T: DeserializeOwned>(_: &Path, _: &Ask, _: Duration) -> Result<T> {
    Err(Fault::new(Why::Absent, NOT_RUNNING))
}
