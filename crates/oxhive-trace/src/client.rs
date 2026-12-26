//! The side of the VM manager. It blocks.

use crate::proto::{Captured, Card, Fault, Pair, Result, Tried};
use std::fs::File;
use std::path::Path;

const NOT_RUNNING: &str = "The service that looks at the traffic (oxhive-trace) is not running on this node";

#[cfg(unix)]
mod talk {
    use super::*;
    use crate::proto::{Ask, MAX_ANSWER};
    use rustix::net::{SendAncillaryBuffer, SendAncillaryMessage, SendFlags, sendmsg};
    use serde::de::DeserializeOwned;
    use std::io::{ErrorKind, IoSlice, Read, Write};
    use std::os::fd::AsFd;
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    fn fault(e: std::io::Error) -> Fault {
        Fault::Absent(match e.kind() {
            ErrorKind::NotFound | ErrorKind::ConnectionRefused => NOT_RUNNING.into(),
            ErrorKind::WouldBlock | ErrorKind::TimedOut => "The service that looks at the traffic (oxhive-trace) does not answer".into(),
            _ => format!("Cannot talk to the service that looks at the traffic (oxhive-trace): {e}"),
        })
    }

    /// Something that is being looked at.
    pub struct Doing(UnixStream);
    pub struct Stop(UnixStream);

    impl Stop {
        /// What there is until now is kept.
        pub fn stop(&self) {
            let _ = self.0.shutdown(std::net::Shutdown::Write);
        }
    }

    impl Doing {
        pub(super) fn ask(socket: &Path, ask: &Ask, file: Option<&File>, limit: Duration) -> Result<Self> {
            let talk = || {
                let s = UnixStream::connect(socket)?;
                s.set_read_timeout(Some(limit))?;
                s.set_write_timeout(Some(Duration::from_secs(5)))?;
                let mut line = serde_json::to_vec(ask)?;
                line.push(b'\n');
                let mut sent = 0;
                if let Some(f) = file {
                    let fds = [f.as_fd()];
                    let mut space = [std::mem::MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
                    let mut control = SendAncillaryBuffer::new(&mut space);
                    control.push(SendAncillaryMessage::ScmRights(&fds));
                    sent = sendmsg(&s, &[IoSlice::new(&line)], &mut control, SendFlags::NOSIGNAL)?;
                }
                (&s).write_all(&line[sent..])?;
                std::io::Result::Ok(Self(s))
            };
            talk().map_err(fault)
        }

        /// To end it from another place.
        pub fn stopper(&self) -> Result<Stop> {
            self.0.try_clone().map(Stop).map_err(fault)
        }

        pub(super) fn end<T: DeserializeOwned>(self) -> Result<T> {
            let mut out = vec![];
            self.0.take(MAX_ANSWER).read_to_end(&mut out).map_err(fault)?;
            // It ends without a word if it dies halfway or does not know who we are.
            serde_json::from_slice::<Result<T>>(&out).map_err(|_| Fault::Absent("The service that looks at the traffic (oxhive-trace) did not give a complete answer".into()))?
        }
    }

    pub fn try_it(socket: &Path, pair: Pair, seconds: u64) -> Result<Tried> {
        Doing::ask(socket, &Ask::Try { pair, seconds }, None, Duration::from_secs(seconds + 20))?.end()
    }

    /// Only what is of `mac`, to a file that is already open.
    pub fn capture(socket: &Path, card: Card, mac: [u8; 6], seconds: u64, mib: u64, whole: bool, file: &File) -> Result<Doing> {
        Doing::ask(socket, &Ask::Capture { card, mac, seconds, mib, whole }, Some(file), Duration::from_secs(seconds + 20))
    }

    pub fn captured(d: Doing) -> Result<Captured> {
        d.end()
    }
}

#[cfg(not(unix))]
mod talk {
    use super::*;

    pub enum Doing {}
    pub enum Stop {}

    impl Stop {
        pub fn stop(&self) {
            match *self {}
        }
    }

    impl Doing {
        pub fn stopper(&self) -> Result<Stop> {
            match *self {}
        }
    }

    pub fn try_it(_: &Path, _: Pair, _: u64) -> Result<Tried> {
        Err(Fault::Absent(NOT_RUNNING.into()))
    }

    pub fn capture(_: &Path, _: Card, _: [u8; 6], _: u64, _: u64, _: bool, _: &File) -> Result<Doing> {
        Err(Fault::Absent(NOT_RUNNING.into()))
    }

    pub fn captured(d: Doing) -> Result<Captured> {
        match d {}
    }
}

pub use talk::{Doing, Stop, capture, captured, try_it};
