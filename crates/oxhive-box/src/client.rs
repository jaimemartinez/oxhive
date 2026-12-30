//! The side of the VM manager. It blocks, for no longer than `limit` without hearing anything.

use crate::proto::{Ask, Fault, Result, Why};
use serde::de::DeserializeOwned;
use std::fs::File;
use std::path::Path;
use std::time::Duration;

pub const NOT_RUNNING: &str = if cfg!(target_os = "linux") {
    "The containers module (oxhive-box) is not running on this node. To turn it on, press \"New container…\" in Overview as an administrator of the whole node, or run \"apt update && apt install runc xz-utils dmsetup nftables && systemctl enable --now oxhive-box\" in a terminal of the node, as root"
} else {
    "Containers are only available on Linux"
};

/// The answer, and the disk that comes with that of a backup or a restore.
#[cfg(target_os = "linux")]
pub fn ask_with_file<T: DeserializeOwned>(socket: &Path, ask: &Ask, limit: Duration) -> Result<(T, Option<File>)> {
    use crate::proto::MAX_ANSWER;
    use rustix::net::{RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, recvmsg};
    use std::io::{ErrorKind, IoSliceMut, Read, Write};
    let talk = || {
        let mut s = std::os::unix::net::UnixStream::connect(socket)?;
        s.set_read_timeout(Some(limit))?;
        s.set_write_timeout(Some(Duration::from_secs(10)))?;
        let mut line = serde_json::to_vec(ask)?;
        line.push(b'\n');
        s.write_all(&line)?;
        // The file comes with the first byte.
        let (mut first, mut file) = ([0; 1], None);
        let mut space = [std::mem::MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
        let mut extra = RecvAncillaryBuffer::new(&mut space);
        let n = recvmsg(&s, &mut [IoSliceMut::new(&mut first)], &mut extra, RecvFlags::CMSG_CLOEXEC)?.bytes;
        for m in extra.drain() {
            if let RecvAncillaryMessage::ScmRights(fds) = m {
                file = fds.map(File::from).next();
            }
        }
        let mut out = first[..n].to_vec();
        s.take(MAX_ANSWER).read_to_end(&mut out)?;
        std::io::Result::Ok((out, file))
    };
    let (out, file) = talk().map_err(|e| match e.kind() {
        ErrorKind::NotFound | ErrorKind::ConnectionRefused => Fault::new(Why::Absent, NOT_RUNNING),
        ErrorKind::WouldBlock | ErrorKind::TimedOut => Fault::new(Why::Absent, "The containers module (oxhive-box) does not answer"),
        _ => Fault::new(Why::Absent, format!("Cannot talk to the containers module (oxhive-box): {e}")),
    })?;
    // It ends without a word if it dies halfway or does not know who we are.
    let answer: Result<T> = serde_json::from_slice(&out).map_err(|_| Fault::new(Why::Absent, "The containers module (oxhive-box) did not give a complete answer"))?;
    Ok((answer?, file))
}

#[cfg(not(target_os = "linux"))]
pub fn ask_with_file<T: DeserializeOwned>(_: &Path, _: &Ask, _: Duration) -> Result<(T, Option<File>)> {
    Err(Fault::new(Why::Absent, NOT_RUNNING))
}

pub fn ask<T: DeserializeOwned>(socket: &Path, question: &Ask, limit: Duration) -> Result<T> {
    ask_with_file(socket, question, limit).map(|(v, _)| v)
}
