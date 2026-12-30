// Spec: docs/engine-specs/vhost-user-front.md
// Public: the numbers and the shapes of the messages, from the crate `vhost` of rust-vmm (Apache-2.0)
//! The messages of vhost-user: a head of 12 bytes, a body, and files that go with them. What comes is of another process, and is looked at before it is used.
use rustix::event::{PollFd, PollFlags, poll};
use rustix::net::{RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, ReturnFlags, SendAncillaryBuffer, SendAncillaryMessage, SendFlags, recvmsg, sendmsg};
use rustix::time::Timespec;
use std::io::{IoSlice, IoSliceMut};
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

/// What the machine says.
pub mod ask {
    pub const GET_FEATURES: u32 = 1;
    pub const SET_FEATURES: u32 = 2;
    pub const SET_OWNER: u32 = 3;
    pub const SET_MEM_TABLE: u32 = 5;
    pub const SET_LOG_BASE: u32 = 6;
    pub const SET_VRING_NUM: u32 = 8;
    pub const SET_VRING_ADDR: u32 = 9;
    pub const SET_VRING_BASE: u32 = 10;
    pub const GET_VRING_BASE: u32 = 11;
    pub const SET_VRING_KICK: u32 = 12;
    pub const SET_VRING_CALL: u32 = 13;
    pub const SET_VRING_ERR: u32 = 14;
    pub const GET_PROTOCOL_FEATURES: u32 = 15;
    pub const SET_PROTOCOL_FEATURES: u32 = 16;
    pub const GET_QUEUE_NUM: u32 = 17;
    pub const SET_VRING_ENABLE: u32 = 18;
    pub const SET_BACKEND_REQ_FD: u32 = 21;
    pub const GET_CONFIG: u32 = 24;
    pub const SET_CONFIG: u32 = 25;
    pub const GET_INFLIGHT_FD: u32 = 31;
    pub const SET_INFLIGHT_FD: u32 = 32;
    pub const GET_MAX_MEM_SLOTS: u32 = 36;
    pub const ADD_MEM_REG: u32 = 37;
    pub const REM_MEM_REG: u32 = 38;
    pub const SET_STATUS: u32 = 39;
}
/// What the other one says by its own way.
pub mod says {
    pub const CONFIG_CHANGE: u32 = 2;
}
/// What both agree on of the protocol, by its bits.
pub mod can {
    pub const QUEUES: u64 = 1;
    pub const LOG: u64 = 1 << 1;
    pub const ANSWERS: u64 = 1 << 3;
    pub const SAYS: u64 = 1 << 5;
    pub const CONFIG: u64 = 1 << 9;
    pub const UNDER_WAY: u64 = 1 << 12;
    pub const PIECES: u64 = 1 << 15;
    pub const STATUS: u64 = 1 << 16;
}
/// In the features of the device: there is a protocol to agree on, and what is written can be noted.
pub const PROTOCOL: u64 = 1 << 30;
pub const NOTES: u64 = 1 << 26;

const HEAD: usize = 12;
const VERSION: u32 = 1;
const IS_ANSWER: u32 = 1 << 2;
const WANTS_ANSWER: u32 = 1 << 3;
/// The longest body that is taken, and how many files come with one.
const MOST: usize = 4096;
const FILES: usize = 8;

#[derive(Debug)]
pub enum Broken {
    /// It ended, or could not be reached.
    Gone(std::io::Error),
    /// It did not answer in its time.
    Late,
    /// What it said cannot be.
    Wrong(String),
}
impl std::fmt::Display for Broken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Broken::Gone(e) => write!(f, "it is not there any more: {e}"),
            Broken::Late => f.write_str("it did not answer in its time"),
            Broken::Wrong(what) => f.write_str(what),
        }
    }
}
impl From<std::io::Error> for Broken {
    fn from(e: std::io::Error) -> Self {
        match e.kind() {
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut => Broken::Late,
            _ => Broken::Gone(e),
        }
    }
}
impl From<rustix::io::Errno> for Broken {
    fn from(e: rustix::io::Errno) -> Self {
        std::io::Error::from(e).into()
    }
}

/// The body of a message, as it is written.
#[derive(Default, Clone, Debug, PartialEq)]
pub struct Body(pub Vec<u8>);
impl Body {
    pub fn u16(mut self, n: u16) -> Self {
        self.0.extend(n.to_ne_bytes());
        self
    }
    pub fn u32(mut self, n: u32) -> Self {
        self.0.extend(n.to_ne_bytes());
        self
    }
    pub fn u64(mut self, n: u64) -> Self {
        self.0.extend(n.to_ne_bytes());
        self
    }
    pub fn bytes(mut self, b: &[u8]) -> Self {
        self.0.extend(b);
        self
    }
}
/// The body of a message, as it is read: nothing beyond its end.
pub struct Reading<'a>(pub &'a [u8]);
impl Reading<'_> {
    fn number<const N: usize>(&mut self) -> Result<[u8; N], Broken> {
        let (now, rest) = self.0.split_first_chunk().ok_or_else(|| Broken::Wrong("Received bad msg size.".into()))?;
        self.0 = rest;
        Ok(*now)
    }
    pub fn u16(&mut self) -> Result<u16, Broken> {
        self.number().map(u16::from_ne_bytes)
    }
    pub fn u32(&mut self) -> Result<u32, Broken> {
        self.number().map(u32::from_ne_bytes)
    }
    pub fn u64(&mut self) -> Result<u64, Broken> {
        self.number().map(u64::from_ne_bytes)
    }
}

#[derive(Debug)]
pub struct Message {
    pub kind: u32,
    pub flags: u32,
    pub body: Vec<u8>,
    pub files: Vec<OwnedFd>,
}
impl Message {
    pub fn is_answer(&self) -> bool {
        self.flags & IS_ANSWER != 0
    }
    pub fn wants_answer(&self) -> bool {
        self.flags & WANTS_ANSWER != 0
    }
}

/// One end of the talk. Nothing waits beyond the time that it is given.
#[derive(Debug)]
pub struct Wire(UnixStream);

fn left(until: Instant) -> Result<Duration, Broken> {
    until.checked_duration_since(Instant::now()).filter(|d| !d.is_zero()).ok_or(Broken::Late)
}
/// Waits until one of them has something, or has ended. Which ones.
pub fn wait(files: &[BorrowedFd<'_>], until: Option<Instant>) -> Result<Vec<bool>, Broken> {
    loop {
        let mut all: Vec<PollFd<'_>> = files.iter().map(|f| PollFd::from_borrowed_fd(*f, PollFlags::IN)).collect();
        let time = match until {
            Some(until) => {
                let d = until.saturating_duration_since(Instant::now());
                Some(Timespec { tv_sec: d.as_secs().min(1 << 30) as i64, tv_nsec: d.subsec_nanos().into() })
            }
            None => None,
        };
        match poll(&mut all, time.as_ref()) {
            Err(rustix::io::Errno::INTR) => {}
            Err(e) => return Err(e.into()),
            Ok(_) => return Ok(all.iter().map(|p| !p.revents().is_empty()).collect()),
        }
    }
}

impl Wire {
    pub fn new(stream: UnixStream) -> Wire {
        Wire(stream)
    }
    pub fn stream(&self) -> &UnixStream {
        &self.0
    }

    pub fn send(&self, kind: u32, answer: bool, wants: bool, body: &Body, files: &[BorrowedFd<'_>], until: Instant) -> Result<(), Broken> {
        let flags = VERSION | if answer { IS_ANSWER } else { 0 } | if wants { WANTS_ANSWER } else { 0 };
        let all = Body::default().u32(kind).u32(flags).u32(body.0.len() as u32).bytes(&body.0).0;
        let mut done = 0;
        while done < all.len() {
            self.0.set_write_timeout(Some(left(until)?))?;
            let mut room = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(FILES))];
            let mut with = SendAncillaryBuffer::new(&mut room);
            if done == 0 && !files.is_empty() && !with.push(SendAncillaryMessage::ScmRights(files)) {
                return Err(Broken::Wrong("too many files for one message".into()));
            }
            match sendmsg(&self.0, &[IoSlice::new(&all[done..])], &mut with, SendFlags::NOSIGNAL) {
                Err(rustix::io::Errno::INTR) => {}
                Err(e) => return Err(e.into()),
                Ok(n) => done += n,
            }
        }
        Ok(())
    }

    fn fill(&self, out: &mut [u8], files: &mut Vec<OwnedFd>, until: Instant) -> Result<(), Broken> {
        let mut done = 0;
        while done < out.len() {
            self.0.set_read_timeout(Some(left(until)?))?;
            let mut room = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(FILES))];
            let mut with = RecvAncillaryBuffer::new(&mut room);
            let got = match recvmsg(&self.0, &mut [IoSliceMut::new(&mut out[done..])], &mut with, RecvFlags::CMSG_CLOEXEC) {
                Err(rustix::io::Errno::INTR) => continue,
                Err(e) => return Err(e.into()),
                Ok(got) => got,
            };
            for m in with.drain() {
                if let RecvAncillaryMessage::ScmRights(all) = m {
                    files.extend(all);
                }
            }
            if got.bytes == 0 {
                return Err(Broken::Gone(std::io::ErrorKind::UnexpectedEof.into()));
            }
            if files.len() > FILES || got.flags.contains(ReturnFlags::CTRUNC) {
                return Err(Broken::Wrong("too many files came with one message".into()));
            }
            done += got.bytes;
        }
        Ok(())
    }
    /// The next message, whole.
    pub fn take(&self, until: Instant) -> Result<Message, Broken> {
        let (mut head, mut files) = ([0; HEAD], Vec::new());
        self.fill(&mut head, &mut files, until)?;
        let mut r = Reading(&head);
        let (kind, flags, len) = (r.u32()?, r.u32()?, r.u32()? as usize);
        if flags & 3 != VERSION {
            return Err(Broken::Wrong(format!("Failed to read msg header. Flags {flags:#x} instead of 0x5.")));
        }
        if len > MOST {
            return Err(Broken::Wrong("Received bad msg size.".into()));
        }
        let mut body = vec![0; len];
        self.fill(&mut body, &mut files, until)?;
        Ok(Message { kind, flags, body, files })
    }
}
impl AsFd for Wire {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}
