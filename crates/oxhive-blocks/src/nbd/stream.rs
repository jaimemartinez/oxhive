// Own
//! A connection: a socket of the system, with TLS over it or without. One thread at a time receives and another one at a time sends.

use super::proto;
use std::io::{self, IoSlice, Read, Write};
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, RawFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

pub trait Stream: Send + Sync {
    /// Some bytes, at least one: 0 only when the other side has closed.
    fn receive(&self, into: &mut [u8]) -> io::Result<usize>;
    /// Sends the first bytes of the parts, and tells how many.
    fn send_some(&self, parts: &[IoSlice]) -> io::Result<usize>;
    /// Cuts it in both ways: whoever is waiting in another thread comes back.
    fn hang(&self);
    /// As `receive`, but it may wait until all of it has come, which wakes whoever waits fewer times.
    fn receive_all(&self, into: &mut [u8]) -> io::Result<usize> {
        self.receive(into)
    }
    /// Whether the two below can be used: with TLS there is more to do than to look.
    fn can_look(&self) -> bool {
        false
    }
    /// What is here already, without waiting. 0: nothing, or the other side has closed, which is for `receive` to say.
    fn receive_now(&self, _into: &mut [u8]) -> io::Result<usize> {
        Ok(0)
    }
    /// Sends what fits without waiting, which may be nothing.
    fn send_now(&self, _from: &[u8]) -> io::Result<usize> {
        Ok(0)
    }
    /// Says goodbye, if the way of speaking has one, and cuts it.
    fn close(&self) {
        self.hang();
    }
    fn socket(&self) -> &Socket;

    fn send(&self, parts: &mut [IoSlice]) -> io::Result<()> {
        self.send_with(parts, &mut || ())
    }

    /// As `send`, and when the other side takes no more `wait` is called instead of waiting here, as many times as it is needed: it can receive meanwhile.
    fn send_unless_full(&self, parts: &mut [IoSlice], _wait: &mut dyn FnMut() -> io::Result<()>) -> io::Result<()> {
        self.send(parts)
    }

    /// `moved` is called each time that the other side has taken something.
    fn send_with(&self, mut parts: &mut [IoSlice], moved: &mut dyn FnMut()) -> io::Result<()> {
        IoSlice::advance_slices(&mut parts, 0);
        while !parts.is_empty() {
            let n = self.send_some(parts)?;
            if n == 0 {
                return Err(io::ErrorKind::WriteZero.into());
            }
            IoSlice::advance_slices(&mut parts, n);
            moved();
        }
        Ok(())
    }
}

#[derive(Debug)]
pub struct Socket {
    kind: Kind,
    /// When whoever waits gives up, by `clock`. 0: never.
    end: AtomicU64,
}

#[derive(Debug)]
enum Kind {
    Unix(UnixStream),
    Tcp(TcpStream),
}

/// Milliseconds since the first time that it was asked, and one more: never 0.
fn clock() -> u64 {
    static BEGAN: OnceLock<Instant> = OnceLock::new();
    BEGAN.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1
}

/// Where a server is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Address {
    Unix(PathBuf),
    Tcp(String, u16),
}

impl Address {
    pub fn connect(&self) -> io::Result<Socket> {
        match self {
            Self::Unix(path) => Ok(Socket::unix(UnixStream::connect(path)?)),
            Self::Tcp(host, port) => {
                let mut last = io::Error::from(io::ErrorKind::AddrNotAvailable);
                for to in (host.as_str(), *port).to_socket_addrs()? {
                    match TcpStream::connect(to) {
                        Ok(s) => return Socket::tcp(s),
                        Err(e) => last = e,
                    }
                }
                Err(last)
            }
        }
    }
}

impl Socket {
    pub fn unix(s: UnixStream) -> Self {
        Self { kind: Kind::Unix(s), end: AtomicU64::new(0) }
    }

    /// The answers are small and somebody waits for each one: they are not held back.
    pub fn tcp(s: TcpStream) -> io::Result<Self> {
        s.set_nodelay(true)?;
        Ok(Self { kind: Kind::Tcp(s), end: AtomicU64::new(0) })
    }

    /// From now on, all that is sent and received together has this time, however little comes each time. `None`: all the time.
    pub fn limit(&self, time: Option<Duration>) -> io::Result<()> {
        self.end.store(time.map_or(0, |t| clock() + t.as_millis() as u64), Relaxed);
        if time.is_none() { self.patience(None) } else { Ok(()) }
    }

    fn patience(&self, time: Option<Duration>) -> io::Result<()> {
        match &self.kind {
            Kind::Unix(s) => s.set_read_timeout(time).and_then(|()| s.set_write_timeout(time)),
            Kind::Tcp(s) => s.set_read_timeout(time).and_then(|()| s.set_write_timeout(time)),
        }
    }

    fn on_time(&self) -> io::Result<()> {
        match self.end.load(Relaxed) {
            0 => Ok(()),
            end => match end.saturating_sub(clock()) {
                0 => Err(io::ErrorKind::TimedOut.into()),
                left => self.patience(Some(Duration::from_millis(left))),
            },
        }
    }

    /// Waits until it can receive or send, and tells whether it can receive.
    pub fn either(&self) -> io::Result<bool> {
        let mut p = libc::pollfd { fd: self.as_raw_fd(), events: libc::POLLIN | libc::POLLOUT, revents: 0 };
        // SAFETY: one element that lives until the call ends.
        match unsafe { libc::poll(&mut p, 1, -1) } {
            -1 => match io::Error::last_os_error() {
                e if e.kind() == io::ErrorKind::Interrupted => Ok(false),
                e => Err(e),
            },
            // If it was cut, that is told by receiving.
            _ => Ok(p.revents & !libc::POLLOUT != 0),
        }
    }

    /// Waits until it can send, or that long.
    pub fn has_room(&self, time: Duration) -> io::Result<()> {
        let mut p = libc::pollfd { fd: self.as_raw_fd(), events: libc::POLLOUT, revents: 0 };
        // SAFETY: one element that lives until the call ends.
        match unsafe { libc::poll(&mut p, 1, time.as_millis() as libc::c_int) } {
            -1 => Some(io::Error::last_os_error()).filter(|e| e.kind() != io::ErrorKind::Interrupted).map_or(Ok(()), Err),
            _ => Ok(()),
        }
    }

    /// The other side has gone. What it sent before does not count.
    pub fn gone(&self) -> bool {
        let mut p = libc::pollfd { fd: self.as_raw_fd(), events: libc::POLLRDHUP, revents: 0 };
        // SAFETY: one element that lives until the call ends.
        unsafe { libc::poll(&mut p, 1, 0) > 0 }
    }
}

impl AsFd for Socket {
    fn as_fd(&self) -> BorrowedFd<'_> {
        match &self.kind {
            Kind::Unix(s) => s.as_fd(),
            Kind::Tcp(s) => s.as_fd(),
        }
    }
}

impl AsRawFd for Socket {
    fn as_raw_fd(&self) -> RawFd {
        self.as_fd().as_raw_fd()
    }
}

fn again<T>(mut f: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    loop {
        match f() {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            // What a socket says when the patience is over.
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Err(io::ErrorKind::TimedOut.into()),
            r => return r,
        }
    }
}

fn at_once(n: isize) -> io::Result<usize> {
    if n >= 0 {
        return Ok(n as usize);
    }
    match io::Error::last_os_error() {
        e if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted) => Ok(0),
        e => Err(e),
    }
}

impl Stream for Socket {
    fn receive(&self, into: &mut [u8]) -> io::Result<usize> {
        self.on_time()?;
        again(|| match &self.kind {
            Kind::Unix(s) => (&*s).read(into),
            Kind::Tcp(s) => (&*s).read(into),
        })
    }

    fn receive_all(&self, into: &mut [u8]) -> io::Result<usize> {
        self.on_time()?;
        again(|| {
            // SAFETY: the length is that of the slice, and the socket lives as long as `self`.
            let n = unsafe { libc::recv(self.as_raw_fd(), into.as_mut_ptr().cast(), into.len(), libc::MSG_WAITALL) };
            if n < 0 { Err(io::Error::last_os_error()) } else { Ok(n as usize) }
        })
    }

    fn can_look(&self) -> bool {
        true
    }

    fn receive_now(&self, into: &mut [u8]) -> io::Result<usize> {
        // SAFETY: the length is that of the slice, and the socket lives as long as `self`.
        at_once(unsafe { libc::recv(self.as_raw_fd(), into.as_mut_ptr().cast(), into.len(), libc::MSG_DONTWAIT) })
    }

    fn send_now(&self, from: &[u8]) -> io::Result<usize> {
        // SAFETY: as above.
        at_once(unsafe { libc::send(self.as_raw_fd(), from.as_ptr().cast(), from.len(), libc::MSG_DONTWAIT | libc::MSG_NOSIGNAL) })
    }

    fn send_unless_full(&self, mut parts: &mut [IoSlice], wait: &mut dyn FnMut() -> io::Result<()>) -> io::Result<()> {
        IoSlice::advance_slices(&mut parts, 0);
        while !parts.is_empty() {
            self.on_time()?;
            // SAFETY: all zeros is a message with nothing.
            let mut m: libc::msghdr = unsafe { std::mem::zeroed() };
            m.msg_iov = parts.as_ptr().cast_mut().cast();
            m.msg_iovlen = parts.len().min(1024) as _;
            // SAFETY: an `IoSlice` is an `iovec`, they are only read, and they live until the call ends.
            match at_once(unsafe { libc::sendmsg(self.as_raw_fd(), &m, libc::MSG_DONTWAIT | libc::MSG_NOSIGNAL) })? {
                0 => wait()?,
                n => IoSlice::advance_slices(&mut parts, n),
            }
        }
        Ok(())
    }

    fn send_some(&self, parts: &[IoSlice]) -> io::Result<usize> {
        self.on_time()?;
        again(|| match &self.kind {
            Kind::Unix(s) => (&*s).write_vectored(parts),
            Kind::Tcp(s) => (&*s).write_vectored(parts),
        })
    }

    fn hang(&self) {
        // It fails if it was cut already.
        let _ = match &self.kind {
            Kind::Unix(s) => s.shutdown(Shutdown::Both),
            Kind::Tcp(s) => s.shutdown(Shutdown::Both),
        };
    }

    fn socket(&self) -> &Socket {
        self
    }
}

/// Puts TLS over a connection, as the side that it was made for.
pub trait Secure: Send + Sync {
    /// The time of the socket counts for it too. The error says why not.
    fn wrap(&self, socket: Arc<Socket>) -> Result<Arc<dyn Stream>, String>;
}

/// What has been received and nobody has taken yet: small messages that came together cost one call to the system.
pub struct Input {
    bytes: Box<[u8]>,
    at: usize,
    end: usize,
    /// How much is asked for at a time, at most.
    once: usize,
}

impl Default for Input {
    fn default() -> Self {
        Self::new(16 << 10)
    }
}

impl Input {
    pub fn new(len: usize) -> Self {
        Self { bytes: vec![0; len].into(), at: 0, end: 0, once: len }
    }

    /// The same, with more room.
    pub fn larger(self, len: usize) -> Self {
        let mut to = Self::new(len.max(self.bytes.len()));
        to.end = self.end - self.at;
        to.bytes[..to.end].copy_from_slice(&self.bytes[self.at..self.end]);
        to
    }

    /// How much is taken at a time from now on. What is large is better left in the system, and goes from there to its place without passing by here.
    pub fn at_once(&mut self, n: usize) {
        self.once = n.min(self.bytes.len());
    }

    pub fn is_empty(&self) -> bool {
        self.at == self.end
    }

    /// Whether a part of an answer is here up to its end, so that reading it waits for nobody.
    /// `simple`: how long a simple one is, if it is known.
    pub fn is_whole_part(&self, simple: Option<u64>) -> bool {
        let b = &self.bytes[self.at..self.end];
        let size = match b.first_chunk().map(|m| u32::from_be_bytes(*m)) {
            Some(proto::SIMPLE_REPLY) => match simple {
                Some(n) => n,
                None => return false,
            },
            Some(proto::PART) if b.len() >= 20 => 20 + proto::u32_at(b, 16) as u64,
            Some(proto::LONG_PART) if b.len() >= 32 => proto::u64_at(b, 24).saturating_add(32),
            _ => return false,
        };
        size <= b.len() as u64
    }

    /// Takes what is here already, without waiting.
    pub fn look(&mut self, from: &dyn Stream) -> io::Result<()> {
        if self.is_empty() {
            (self.at, self.end) = (0, 0);
        } else if self.end == self.bytes.len() {
            self.bytes.copy_within(self.at..self.end, 0);
            (self.at, self.end) = (0, self.end - self.at);
        }
        let until = self.bytes.len().min(self.end + self.once);
        if until > self.end {
            self.end += from.receive_now(&mut self.bytes[self.end..until])?;
        }
        Ok(())
    }

    /// The next `n` bytes, at most those that fit. `None`: the other side closed before the first one.
    pub fn next(&mut self, from: &dyn Stream, n: usize) -> io::Result<Option<&[u8]>> {
        debug_assert!(n <= self.bytes.len());
        while self.end - self.at < n {
            if self.is_empty() {
                (self.at, self.end) = (0, 0);
            } else if self.at + n > self.bytes.len() {
                self.bytes.copy_within(self.at..self.end, 0);
                (self.at, self.end) = (0, self.end - self.at);
            }
            let until = self.bytes.len().min(self.end + self.once.max(n - (self.end - self.at)));
            match from.receive(&mut self.bytes[self.end..until])? {
                0 if self.is_empty() => return Ok(None),
                0 => return Err(io::ErrorKind::UnexpectedEof.into()),
                got => self.end += got,
            }
        }
        self.at += n;
        Ok(Some(&self.bytes[self.at - n..self.at]))
    }

    /// The same when they have to be there.
    pub fn need(&mut self, from: &dyn Stream, n: usize) -> io::Result<&[u8]> {
        self.next(from, n)?.ok_or_else(|| io::ErrorKind::UnexpectedEof.into())
    }

    /// Fills `into`. `moved` is called each time that something comes.
    pub fn fill(&mut self, from: &dyn Stream, into: &mut [u8], moved: &mut dyn FnMut()) -> io::Result<()> {
        let have = into.len().min(self.end - self.at);
        into[..have].copy_from_slice(&self.bytes[self.at..self.at + have]);
        self.at += have;
        let mut left = &mut into[have..];
        while !left.is_empty() {
            match from.receive(left)? {
                0 => return Err(io::ErrorKind::UnexpectedEof.into()),
                got => left = &mut left[got..],
            }
            moved();
        }
        Ok(())
    }

    /// The same, for who has nothing else to do meanwhile.
    pub fn fill_whole(&mut self, from: &dyn Stream, into: &mut [u8]) -> io::Result<()> {
        let have = into.len().min(self.end - self.at);
        into[..have].copy_from_slice(&self.bytes[self.at..self.at + have]);
        self.at += have;
        let mut left = &mut into[have..];
        while !left.is_empty() {
            match from.receive_all(left)? {
                0 => return Err(io::ErrorKind::UnexpectedEof.into()),
                got => left = &mut left[got..],
            }
        }
        Ok(())
    }

    pub fn skip(&mut self, from: &dyn Stream, mut n: u64) -> io::Result<()> {
        while n > 0 {
            if self.is_empty() {
                (self.at, self.end) = (0, from.receive(&mut self.bytes)?);
                if self.end == 0 {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
            }
            let now = n.min((self.end - self.at) as u64);
            self.at += now as usize;
            n -= now;
        }
        Ok(())
    }
}

/// Two ends in memory of the system, for the tests and for what is served to oneself.
pub fn pair() -> io::Result<(Socket, Socket)> {
    let (a, b) = UnixStream::pair()?;
    Ok((Socket::unix(a), Socket::unix(b)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_little_each_time_does_not_make_the_time_longer() {
        let (a, b) = pair().unwrap();
        a.limit(Some(Duration::from_millis(150))).unwrap();
        let began = Instant::now();
        std::thread::scope(|s| {
            s.spawn(|| while b.send(&mut [IoSlice::new(&[1])]).is_ok() {
                std::thread::sleep(Duration::from_millis(20));
            });
            let e = Input::default().need(&a, 4096).map(|_| ()).unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::TimedOut);
            a.hang();
        });
        assert!(began.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn what_came_together_is_taken_apart() {
        let (a, b) = pair().unwrap();
        let bytes: Vec<u8> = (0..50_000).map(|n| n as u8).collect();
        std::thread::scope(|s| {
            s.spawn(|| {
                b.send(&mut [IoSlice::new(&bytes[..10]), IoSlice::new(&[]), IoSlice::new(&bytes[10..])]).unwrap();
                b.hang();
            });
            let mut input = Input::default();
            assert_eq!(input.need(&a, 16).unwrap(), &bytes[..16]);
            let mut v = vec![0; 20_000];
            input.fill(&a, &mut v, &mut || ()).unwrap();
            assert_eq!(v, bytes[16..20_016]);
            input.skip(&a, 10_000).unwrap();
            for at in (30_016..49_000).step_by(1000) {
                assert_eq!(input.need(&a, 1000).unwrap(), &bytes[at..at + 1000]);
            }
            input.skip(&a, 50_000 - 49_016).unwrap();
            assert!(input.next(&a, 1).unwrap().is_none());
        });
    }
}
