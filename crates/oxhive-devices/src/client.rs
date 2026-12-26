//! The side of the VM manager. It blocks, for no longer than `limit`.

use crate::proto::{Ask, Device, Fault, Given, Id, Result};
use std::path::Path;
use std::time::Duration;

const NOT_RUNNING: &str = "the service that gives devices (oxhive-devices) is not running";

#[cfg(unix)]
mod talk {
    use super::*;
    use crate::proto::MAX_ANSWER;
    use rustix::net::{RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, recvmsg};
    use serde::de::DeserializeOwned;
    use std::io::{ErrorKind, IoSliceMut, Write};
    use std::os::fd::OwnedFd;
    use std::os::unix::net::UnixStream;

    pub(super) fn ask<T: DeserializeOwned>(socket: &Path, ask: &Ask, limit: Duration) -> Result<(T, Option<OwnedFd>)> {
        let talk = || {
            let mut s = UnixStream::connect(socket)?;
            s.set_read_timeout(Some(limit))?;
            s.set_write_timeout(Some(limit))?;
            let mut line = serde_json::to_vec(ask)?;
            line.push(b'\n');
            s.write_all(&line)?;
            let (mut out, mut fd, mut buf) = (vec![], None, [0; 16 << 10]);
            loop {
                let mut space = [std::mem::MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
                let mut control = RecvAncillaryBuffer::new(&mut space);
                let n = match recvmsg(&s, &mut [IoSliceMut::new(&mut buf)], &mut control, RecvFlags::CMSG_CLOEXEC) {
                    Err(rustix::io::Errno::INTR) => continue,
                    r => r?.bytes,
                };
                for m in control.drain() {
                    if let RecvAncillaryMessage::ScmRights(fds) = m {
                        fd = fds.last().or(fd);
                    }
                }
                if n == 0 {
                    return std::io::Result::Ok((out, fd));
                }
                out.extend_from_slice(&buf[..n]);
                if out.len() as u64 > MAX_ANSWER {
                    return Err(ErrorKind::InvalidData.into());
                }
            }
        };
        let (out, fd) = talk().map_err(|e| {
            Fault::Absent(match e.kind() {
                ErrorKind::NotFound | ErrorKind::ConnectionRefused => NOT_RUNNING.into(),
                ErrorKind::WouldBlock | ErrorKind::TimedOut => "the service that gives devices (oxhive-devices) does not answer".into(),
                _ => format!("cannot talk to the service that gives devices (oxhive-devices): {e}"),
            })
        })?;
        // It ends without a word if it dies halfway or does not know who we are.
        let answer = serde_json::from_slice::<Result<T>>(&out).map_err(|_| Fault::Absent("the service that gives devices (oxhive-devices) did not give a complete answer".into()))??;
        Ok((answer, fd))
    }
}

#[cfg(unix)]
pub fn list(socket: &Path, limit: Duration) -> Result<Vec<Device>> {
    talk::ask(socket, &Ask::List {}, limit).map(|(l, _)| l)
}

/// The number of each one that is plugged in.
#[cfg(unix)]
pub fn find(socket: &Path, ids: Vec<Id>, limit: Duration) -> Result<Vec<Option<String>>> {
    let n = ids.len();
    let (found, _) = talk::ask::<Vec<_>>(socket, &Ask::Find { ids }, limit)?;
    if found.len() == n { Ok(found) } else { Err(Fault::Failed("the service that gives devices (oxhive-devices) answered something else".into())) }
}

#[cfg(unix)]
pub fn give(socket: &Path, id: Id, limit: Duration) -> Result<(Given, std::os::fd::OwnedFd)> {
    let (given, fd) = talk::ask(socket, &Ask::Give { id }, limit)?;
    Ok((given, fd.ok_or_else(|| Fault::Failed("the service that gives devices (oxhive-devices) did not send the device".into()))?))
}

#[cfg(not(unix))]
pub fn list(_: &Path, _: Duration) -> Result<Vec<Device>> {
    Err(Fault::Absent(NOT_RUNNING.into()))
}

#[cfg(not(unix))]
pub fn find(_: &Path, _: Vec<Id>, _: Duration) -> Result<Vec<Option<String>>> {
    Err(Fault::Absent(NOT_RUNNING.into()))
}
