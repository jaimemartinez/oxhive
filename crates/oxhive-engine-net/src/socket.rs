// From: net/socket.c
// From: net/stream.c
// From: net/dgram.c
// From: net/net.c
//
// Release 10.0.16 of QEMU: how a packet goes in each kind of socket, and what happens when one ends.
//
// Copyright (c) 2003-2008 Fabrice Bellard
// Copyright (c) 2022 Red Hat, Inc.
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL
// THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
// THE SOFTWARE.
//! Nets that go by a socket: with a connection, where each packet has its length before it, or without one, where each message is a packet.
use crate::MOST;
use crate::far::Far;
use oxhive_engine_base::{Packet, Takes, Work};
use rustix::io::Errno;
use rustix::net::{self, AddressFamily, RecvFlags, SendFlags, SocketAddrUnix, SocketFlags, SocketType, sockopt};
use std::cell::RefCell;
use std::fmt;
use std::io::{self, IoSlice};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// Where a socket is.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Address {
    Inet(SocketAddr),
    Unix(PathBuf),
    /// A name that is in no directory. One that is not `tight` is filled with zeros up to the most that there may be, and they are part of it.
    Abstract { name: String, tight: bool },
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Address::Inet(a) => write!(f, "{a}"),
            Address::Unix(p) => write!(f, "unix:{}", p.display()),
            Address::Abstract { name, .. } => write!(f, "unix:@{name}"),
        }
    }
}
/// The longest name of a socket that is in no directory.
const NAME: usize = 107;

const FLAGS: SocketFlags = SocketFlags::CLOEXEC.union(SocketFlags::NONBLOCK);

impl Address {
    fn socket(&self, kind: SocketType) -> io::Result<OwnedFd> {
        let family = match self {
            Address::Inet(SocketAddr::V4(_)) => AddressFamily::INET,
            Address::Inet(SocketAddr::V6(_)) => AddressFamily::INET6,
            Address::Unix(_) | Address::Abstract { .. } => AddressFamily::UNIX,
        };
        Ok(net::socket_with(family, kind, FLAGS, None)?)
    }
    /// Without what kind it is. One of IPv6 has no brackets.
    fn bare(&self) -> String {
        match self {
            Address::Inet(a) => format!("{}:{}", a.ip(), a.port()),
            Address::Unix(p) => p.display().to_string(),
            Address::Abstract { name, .. } => name.clone(),
        }
    }
    /// As `info network` says it.
    fn told(&self) -> String {
        format!("{}:{}", if matches!(self, Address::Inet(_)) { "tcp" } else { "unix" }, self.bare())
    }
    /// The address of one that is not of the internet.
    fn unix(&self) -> Result<SocketAddrUnix, Errno> {
        match self {
            Address::Inet(_) => Err(Errno::AFNOSUPPORT),
            Address::Unix(p) => SocketAddrUnix::new(p.as_path()),
            Address::Abstract { name, tight } => {
                let mut name = name.clone().into_bytes();
                if !tight && name.len() < NAME {
                    name.resize(NAME, 0);
                }
                SocketAddrUnix::new_abstract_name(&name)
            }
        }
    }
    fn bind(&self, fd: &OwnedFd) -> io::Result<()> {
        match self {
            Address::Inet(a) => {
                sockopt::set_socket_reuseaddr(fd, true)?;
                net::bind(fd, a)?;
            }
            Address::Unix(p) => {
                // One that was left by somebody who ended.
                match std::fs::remove_file(p) {
                    Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                    _ => {}
                }
                net::bind(fd, &self.unix()?)?;
            }
            Address::Abstract { .. } => net::bind(fd, &self.unix()?)?,
        }
        Ok(())
    }
    fn connect(&self, fd: &OwnedFd) -> Result<(), Errno> {
        match self {
            Address::Inet(a) => net::connect(fd, a),
            _ => net::connect(fd, &self.unix()?),
        }
    }
}

/// Whether this error only says that it cannot be now.
fn is_later(e: Errno) -> bool {
    e == Errno::AGAIN || e == Errno::INTR
}

thread_local! {
    /// What is read goes first here: one for each thread that reads, and not one for each net.
    static ROOM: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}
pub(crate) fn with_room<R>(call: impl FnOnce(&mut [u8]) -> R) -> R {
    ROOM.with_borrow_mut(|room| {
        room.resize(MOST + 1, 0);
        call(room)
    })
}

/// Tells whoever makes the events of QMP that somebody came, or that nobody is there any more.
pub type Told = Arc<dyn Fn(Option<&Address>) + Send + Sync>;

enum Way {
    /// It was given open.
    Given,
    /// It is called again so long after it ended.
    Connects { to: Address, again: Option<Duration> },
    Listens { heard: OwnedFd, at: Address },
}

/// A net by a connection.
pub struct Stream {
    way: Way,
    fd: Option<OwnedFd>,
    /// Its answer has not come.
    connecting: bool,
    /// What is sent before there is somebody waits, as in `-netdev socket`; if not it is lost, as in `-netdev stream`.
    keeps: bool,
    /// Why the last call was in vain.
    bad: Option<String>,
    /// By which number it was given.
    number: Option<i32>,
    told: Option<Told>,
    /// What came and was not taken yet, from here on.
    got: Vec<u8>,
    from: usize,
    /// What is left of a packet that began to go.
    rest: Vec<u8>,
    gone: usize,
}

impl Stream {
    fn new(way: Way, fd: Option<OwnedFd>) -> Stream {
        Stream { way, fd, connecting: false, keeps: false, bad: None, number: None, told: None, got: Vec::new(), from: 0, rest: Vec::new(), gone: 0 }
    }
    /// One that is already connected.
    pub fn given(fd: OwnedFd) -> io::Result<Stream> {
        rustix::io::ioctl_fionbio(&fd, true)?;
        // It is no error that it is not of TCP.
        let _ = sockopt::set_tcp_nodelay(&fd, true);
        Ok(Stream::new(Way::Given, Some(fd)))
    }
    pub fn listen(at: Address) -> io::Result<Stream> {
        let heard = at.socket(SocketType::STREAM)?;
        at.bind(&heard)?;
        net::listen(&heard, 1)?;
        Ok(Stream::new(Way::Listens { heard, at }, None))
    }
    /// It does not wait for the other end: whether there is somebody is known later. An error is one that waiting does not cure.
    pub fn connect(to: Address, again: Option<Duration>) -> io::Result<Stream> {
        let mut s = Stream::new(Way::Connects { to, again }, None);
        match s.call() {
            Err(e) if again.is_none() => Err(e),
            _ => Ok(s),
        }
    }
    /// The number that whoever gave it knows, if it is not that of here.
    pub fn numbered(self, number: Option<i32>) -> Stream {
        Stream { number, ..self }
    }
    pub fn keeps(self) -> Stream {
        Stream { keeps: true, ..self }
    }
    pub fn told(self, told: Told) -> Stream {
        if self.fd.is_some() && !self.connecting {
            told(Some(&self.whose()));
        }
        Stream { told: Some(told), ..self }
    }
    fn whose(&self) -> Address {
        match &self.way {
            // One of a pair has no name.
            Way::Given => self.other().unwrap_or(Address::Unix(PathBuf::new())),
            Way::Connects { to, .. } => to.clone(),
            // Of the internet it is told who came, and of the others where.
            Way::Listens { at, .. } => self.other().unwrap_or_else(|| at.clone()),
        }
    }

    /// Who is at the other end, if it is of the internet.
    fn other(&self) -> Option<Address> {
        let a = net::getpeername(self.fd.as_ref()?).ok()?;
        SocketAddr::try_from(a?).ok().map(Address::Inet)
    }

    fn call(&mut self) -> io::Result<()> {
        let Way::Connects { to, .. } = &self.way else { return Ok(()) };
        let fd = to.socket(SocketType::STREAM)?;
        self.connecting = match to.connect(&fd) {
            Ok(()) => false,
            Err(Errno::INPROGRESS | Errno::INTR) => true,
            Err(e) => return Err(e.into()),
        };
        self.fd = Some(fd);
        if !self.connecting {
            self.is_there();
        }
        Ok(())
    }
    fn is_there(&mut self) {
        self.connecting = false;
        self.bad = None;
        if let Some(fd) = &self.fd {
            let _ = sockopt::set_tcp_nodelay(fd, true);
        }
        if let Some(told) = &self.told {
            told(Some(&self.whose()));
        }
    }
    fn end(&mut self) {
        let was = self.fd.take().is_some() && !self.connecting;
        self.connecting = false;
        (self.got, self.from, self.rest, self.gone) = (Vec::new(), 0, Vec::new(), 0);
        if let Some(told) = self.told.as_ref().filter(|_| was) {
            told(None);
        }
    }
    /// Where the first packet that is whole begins and ends in what came. An error if it says that it is bigger than any.
    fn whole(&self) -> io::Result<Option<(usize, usize)>> {
        let mut at = self.from;
        while let Some(head) = self.got[at..].first_chunk::<4>() {
            let len = u32::from_be_bytes(*head) as usize;
            if len > MOST {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "a packet that is too big"));
            }
            at += 4;
            // One of nothing is nothing.
            if len > 0 {
                return Ok((self.got.len() - at >= len).then_some((at, at + len)));
            }
        }
        Ok(None)
    }
}

impl Far for Stream {
    fn info(&self) -> String {
        match (&self.way, &self.fd) {
            (Way::Given, Some(fd)) if self.keeps => format!("socket: fd={}", self.number.unwrap_or(fd.as_raw_fd())),
            (Way::Connects { to, .. }, _) if self.keeps => format!("socket: connect to {}", to.bare()),
            (Way::Listens { .. }, None) if self.keeps => String::new(),
            (Way::Listens { .. }, _) if self.keeps => format!("socket: connection from {}", self.whose().bare()),
            (Way::Listens { .. }, None) => "listening".into(),
            (Way::Connects { again: Some(_), .. }, None) => "connecting".into(),
            _ if self.connecting => "connecting".into(),
            _ => self.bad.as_ref().map_or_else(|| self.whose().told(), |bad| format!("error: {bad}")),
        }
    }
    fn fd(&self) -> Option<BorrowedFd<'_>> {
        match (&self.fd, &self.way) {
            (Some(fd), _) => Some(fd.as_fd()),
            (None, Way::Listens { heard, .. }) => Some(heard.as_fd()),
            _ => None,
        }
    }
    fn is_up(&self) -> bool {
        self.fd.is_some() && (!self.connecting || self.keeps)
    }
    fn is_waiting(&self) -> bool {
        self.connecting || self.fd.is_none() && matches!(self.way, Way::Listens { .. })
    }
    fn is_connection(&self) -> bool {
        self.fd.is_some() && !self.connecting
    }
    fn has_more(&self) -> bool {
        matches!(self.whole(), Ok(Some(_)))
    }
    fn is_behind(&self) -> bool {
        self.gone < self.rest.len()
    }

    fn send(&mut self, bytes: &[u8], _: &Work) -> io::Result<bool> {
        if self.connecting || !self.flush()? {
            return Ok(false);
        }
        let Some(fd) = &self.fd else { return Err(io::ErrorKind::NotConnected.into()) };
        let head = (bytes.len() as u32).to_be_bytes();
        let n = match rustix::io::writev(fd, &[IoSlice::new(&head), IoSlice::new(bytes)]) {
            Ok(n) => n,
            Err(e) if is_later(e) => return Ok(false),
            Err(e) => return Err(e.into()),
        };
        if n < 4 + bytes.len() {
            self.rest.clear();
            self.rest.extend_from_slice(&head[n.min(4)..]);
            self.rest.extend_from_slice(&bytes[n.saturating_sub(4)..]);
            self.gone = 0;
        }
        Ok(true)
    }
    fn flush(&mut self) -> io::Result<bool> {
        while self.gone < self.rest.len() {
            let Some(fd) = &self.fd else { return Ok(true) };
            match rustix::io::write(fd, &self.rest[self.gone..]) {
                Ok(n) => self.gone += n,
                Err(e) if is_later(e) => return Ok(false),
                Err(e) => return Err(e.into()),
            }
        }
        Ok(true)
    }
    fn receive(&mut self, _: Takes) -> io::Result<Option<Packet>> {
        if self.connecting {
            return Ok(None);
        }
        if self.whole()?.is_none() {
            let Some(fd) = &self.fd else { return Ok(None) };
            let Stream { got, from, .. } = self;
            let read: Result<usize, Errno> = with_room(|room| {
                let n = rustix::io::read(fd, &mut *room)?;
                got.drain(..std::mem::take(from));
                got.extend_from_slice(&room[..n]);
                Ok(n)
            });
            match read {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(_) => {}
                Err(e) if is_later(e) => return Ok(None),
                Err(e) => return Err(e.into()),
            }
        }
        let Some((at, end)) = self.whole()? else { return Ok(None) };
        let packet = Packet { bytes: self.got[at..end].into(), work: Work::default() };
        self.from = end;
        if end == self.got.len() {
            // What a flood needed is not kept for later.
            self.got.clear();
            self.got.shrink_to(4096);
            self.from = 0;
        }
        Ok(Some(packet))
    }

    fn again(&mut self) -> Option<Duration> {
        if self.connecting {
            let answer = self.fd.as_ref().map(sockopt::socket_error);
            // It has an address at the other end only when somebody is there.
            let there = self.fd.as_ref().is_some_and(|fd| net::getpeername(fd).is_ok());
            if let Some(Ok(Ok(()))) = answer {
                if there {
                    self.is_there();
                }
                return None;
            }
            self.bad = answer.and_then(|a| a.and_then(|a| a).err()).map(|e| io::Error::from(e).to_string().split(" (os error").next().unwrap_or_default().to_string());
        } else if self.fd.is_none()
            && let Way::Listens { heard, .. } = &self.way
        {
            // Somebody who went before being heard is no error.
            if let Ok(fd) = net::accept_with(heard, FLAGS) {
                self.fd = Some(fd);
                self.is_there();
            }
            return None;
        }
        let called = self.fd.is_none();
        self.end();
        let Way::Connects { again: Some(after), .. } = self.way else { return None };
        // Its time came, or it has just ended.
        if called && self.call().is_ok() { None } else { Some(after) }
    }
}

enum To {
    /// It was given with whoever it is for.
    Connected,
    Inet(SocketAddr),
    Unix(SocketAddrUnix),
}

/// A net where each message is a packet.
pub struct Dgram {
    fd: OwnedFd,
    to: To,
    said: String,
}

impl Dgram {
    /// `number`: the one that whoever gave it knows, if it is not that of here.
    pub fn given(fd: OwnedFd, number: Option<i32>) -> io::Result<Dgram> {
        rustix::io::ioctl_fionbio(&fd, true)?;
        let kind = match net::getsockname(&fd).map(|a| a.address_family()) {
            Ok(AddressFamily::UNIX) => " unix",
            Ok(AddressFamily::INET | AddressFamily::INET6) => " inet",
            _ => "",
        };
        let said = format!("fd={}{kind}", number.unwrap_or(fd.as_raw_fd()));
        Ok(Dgram { fd, to: To::Connected, said })
    }
    /// One of `-netdev socket`, that says it in another way.
    pub fn old(self) -> Dgram {
        let what = match &self.to {
            To::Inet(a) if !a.ip().is_multicast() => format!("udp={a}"),
            _ => self.said,
        };
        Dgram { fd: self.fd, to: self.to, said: format!("socket: {what}") }
    }
    pub fn between(here: &Address, there: &Address) -> io::Result<Dgram> {
        let fd = here.socket(SocketType::DGRAM)?;
        here.bind(&fd)?;
        let to = match there {
            Address::Inet(a) => To::Inet(*a),
            _ => To::Unix(there.unix()?),
        };
        let between = if matches!(here, Address::Inet(_)) { '/' } else { ':' };
        Ok(Dgram { fd, to, said: format!("udp={}{between}{}", here.bare(), there.bare()) })
    }
    /// With all those of a group. `by` is the address of ours by which they are reached.
    pub fn group(group: SocketAddrV4, by: Option<Ipv4Addr>) -> io::Result<Dgram> {
        if !group.ip().is_multicast() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("specified mcastaddr {} (0x{:08x}) does not contain a multicast address", group.ip(), u32::from(*group.ip()))));
        }
        let to = SocketAddr::V4(group);
        let here = Address::Inet(to);
        let fd = here.socket(SocketType::DGRAM)?;
        here.bind(&fd)?;
        sockopt::set_ip_add_membership(&fd, group.ip(), &by.unwrap_or(Ipv4Addr::UNSPECIFIED))?;
        // Others may be in the same node.
        sockopt::set_ip_multicast_loop(&fd, true)?;
        if let Some(by) = by {
            sockopt::set_ip_multicast_if(&fd, &by)?;
        }
        Ok(Dgram { fd, to: To::Inet(to), said: format!("mcast={group}") })
    }
}

impl Far for Dgram {
    fn info(&self) -> String {
        self.said.clone()
    }
    fn fd(&self) -> Option<BorrowedFd<'_>> {
        Some(self.fd.as_fd())
    }
    fn send(&mut self, bytes: &[u8], _: &Work) -> io::Result<bool> {
        let sent = match &self.to {
            To::Connected => net::send(&self.fd, bytes, SendFlags::NOSIGNAL),
            To::Inet(a) => net::sendto(&self.fd, bytes, SendFlags::NOSIGNAL, a),
            To::Unix(a) => net::sendto(&self.fd, bytes, SendFlags::NOSIGNAL, a),
        };
        match sent {
            Ok(_) => Ok(true),
            Err(e) if is_later(e) => Ok(false),
            Err(e) => Err(e.into()),
        }
    }
    fn receive(&mut self, _: Takes) -> io::Result<Option<Packet>> {
        with_room(|room| {
            // An error is of something that was sent before, and is seen once. One of nothing, or too big, is no packet. If there are more, it is called again.
            for _ in 0..64 {
                match net::recv(&self.fd, &mut *room, RecvFlags::empty()) {
                    Ok((n, _)) if n > 0 && n <= MOST => return Ok(Some(Packet { bytes: room[..n].into(), work: Work::default() })),
                    Err(Errno::AGAIN) => return Ok(None),
                    _ => {}
                }
            }
            Ok(None)
        })
    }
}
