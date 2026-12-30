// Public: socket(7), tcp(7), udp(7), icmp(7), epoll(7), timerfd_create(2) of Linux
//! What is asked of the system: sockets that never wait, a program with one of them as its input and output, and the file that says when something can be done.
use crate::tcp::Host;
use rustix::event::{Timespec, epoll};
use rustix::io::Errno;
use rustix::net::{self, AddressFamily, RecvFlags, SendFlags, Shutdown, SocketFlags, SocketType, ipproto, sockopt};
use rustix::time::{Itimerspec, TimerfdClockId, TimerfdFlags, TimerfdTimerFlags, timerfd_create, timerfd_settime};
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

const FLAGS: SocketFlags = SocketFlags::CLOEXEC.union(SocketFlags::NONBLOCK);

fn family(a: IpAddr) -> AddressFamily {
    if a.is_ipv4() { AddressFamily::INET } else { AddressFamily::INET6 }
}

/// One end of a connection, or of a pair with a program.
pub struct Stream(pub OwnedFd);

impl Stream {
    /// It begins to call: whether somebody is there is known when it can be written.
    pub fn call(to: SocketAddr) -> io::Result<Stream> {
        let fd = net::socket_with(family(to.ip()), SocketType::STREAM, FLAGS, None)?;
        match net::connect(&fd, &to) {
            Ok(()) | Err(Errno::INPROGRESS | Errno::INTR) => {
                let _ = sockopt::set_tcp_nodelay(&fd, true);
                Ok(Stream(fd))
            }
            Err(e) => Err(e.into()),
        }
    }
    /// What came of the call.
    pub fn called(&self) -> io::Result<()> {
        Ok(sockopt::socket_error(&self.0)??)
    }
    /// The other end sees that it broke, and not that it ended.
    pub fn breaks(&self) {
        let _ = sockopt::set_socket_linger(&self.0, Some(Duration::ZERO));
    }
}
impl Host for Stream {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        again(|| net::send(&self.0, data, SendFlags::NOSIGNAL))
    }
    fn read(&mut self, room: &mut [u8]) -> io::Result<usize> {
        again(|| net::recv(&self.0, &mut *room, RecvFlags::empty()).map(|r| r.0))
    }
    fn shut(&mut self) -> io::Result<()> {
        Ok(net::shutdown(&self.0, Shutdown::Write)?)
    }
}
/// What was cut by a signal is asked again.
fn again<T>(mut call: impl FnMut() -> Result<T, Errno>) -> io::Result<T> {
    loop {
        match call() {
            Err(Errno::INTR) => {}
            other => return Ok(other?),
        }
    }
}

/// A port of this computer where others call.
pub fn listen(at: SocketAddr) -> io::Result<OwnedFd> {
    let fd = net::socket_with(family(at.ip()), SocketType::STREAM, FLAGS, None)?;
    sockopt::set_socket_reuseaddr(&fd, true)?;
    net::bind(&fd, &at)?;
    net::listen(&fd, 64)?;
    Ok(fd)
}
pub fn accept(at: &OwnedFd) -> io::Result<(Stream, Option<SocketAddr>)> {
    let (fd, who) = again(|| net::acceptfrom_with(at, FLAGS))?;
    let _ = sockopt::set_tcp_nodelay(&fd, true);
    Ok((Stream(fd), who.and_then(|a| a.try_into().ok())))
}

/// A socket of datagrams, at a port if one is given.
pub fn datagrams(six: bool, at: Option<SocketAddr>) -> io::Result<OwnedFd> {
    let fd = net::socket_with(if six { AddressFamily::INET6 } else { AddressFamily::INET }, SocketType::DGRAM, FLAGS, None)?;
    if let Some(at) = at {
        net::bind(&fd, &at)?;
    }
    Ok(fd)
}
/// One for the echoes of the guest. It needs no right, but the system may give it to nobody (`net.ipv4.ping_group_range`).
pub fn echoes(six: bool) -> io::Result<OwnedFd> {
    let (family, proto) = if six { (AddressFamily::INET6, ipproto::ICMPV6) } else { (AddressFamily::INET, ipproto::ICMP) };
    Ok(net::socket_with(family, SocketType::DGRAM, FLAGS, Some(proto))?)
}
pub fn send_to(fd: &OwnedFd, data: &[u8], to: SocketAddr) -> io::Result<()> {
    again(|| net::sendto(fd, data, SendFlags::NOSIGNAL, &to)).map(|_| ())
}
/// How much came, and from whom. The room is more than any, so nothing is cut.
pub fn receive(fd: &OwnedFd, room: &mut [u8]) -> io::Result<(usize, Option<SocketAddr>)> {
    let (n, _, who) = again(|| net::recvfrom(fd, &mut *room, RecvFlags::empty()))?;
    Ok((n, who.and_then(|a| a.try_into().ok())))
}
pub fn local(fd: &OwnedFd) -> Option<SocketAddr> {
    net::getsockname(fd).ok()?.try_into().ok()
}

/// A program for one connection of the guest, with nothing of ours but its socket.
pub struct Program(Child);
impl Program {
    pub fn begin(line: &str) -> io::Result<(Program, Stream)> {
        let (ours, its) = net::socketpair(AddressFamily::UNIX, SocketType::STREAM, SocketFlags::CLOEXEC, None)?;
        rustix::io::ioctl_fionbio(&ours, true)?;
        let child = Command::new("/bin/sh").arg("-c").arg(line).stdin(Stdio::from(its.try_clone()?)).stdout(Stdio::from(its)).stderr(Stdio::inherit()).spawn()?;
        Ok((Program(child), Stream(ours)))
    }
    /// Whether it has ended, so that nothing is left of it.
    pub fn ended(&mut self) -> bool {
        !matches!(self.0.try_wait(), Ok(None))
    }
    pub fn end(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// What can be done now with a file.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Can {
    pub read: bool,
    pub write: bool,
}

/// All the files, and the time, in one that says that there is something.
pub struct Watch {
    all: OwnedFd,
    clock: OwnedFd,
    set: Option<Duration>,
}
pub const CLOCK: u64 = u64::MAX;

impl Watch {
    pub fn new() -> io::Result<Watch> {
        let all = epoll::create(epoll::CreateFlags::CLOEXEC)?;
        let clock = timerfd_create(TimerfdClockId::Monotonic, TimerfdFlags::CLOEXEC | TimerfdFlags::NONBLOCK)?;
        epoll::add(&all, &clock, epoll::EventData::new_u64(CLOCK), epoll::EventFlags::IN)?;
        Ok(Watch { all, clock, set: None })
    }
    pub fn fd(&self) -> BorrowedFd<'_> {
        self.all.as_fd()
    }
    /// It is said once each time that something changes: whoever hears it has to go on until it cannot.
    pub fn add(&self, fd: &OwnedFd, key: u64, writes: bool) -> io::Result<()> {
        let mut flags = epoll::EventFlags::IN | epoll::EventFlags::RDHUP | epoll::EventFlags::ET;
        if writes {
            flags |= epoll::EventFlags::OUT;
        }
        Ok(epoll::add(&self.all, fd, epoll::EventData::new_u64(key), flags)?)
    }
    /// What there is, without waiting.
    pub fn look(&self, out: &mut Vec<(u64, Can)>) {
        out.clear();
        let mut events = [epoll::Event { flags: epoll::EventFlags::empty(), data: epoll::EventData::new_u64(0) }; 64];
        let now = Timespec { tv_sec: 0, tv_nsec: 0 };
        let n = epoll::wait(&self.all, &mut events[..], Some(&now)).unwrap_or(0);
        out.extend(events[..n].iter().map(|e| {
            let (key, flags) = (e.data.u64(), e.flags);
            let bad = flags.intersects(epoll::EventFlags::ERR | epoll::EventFlags::HUP);
            (key, Can { read: bad || flags.intersects(epoll::EventFlags::IN | epoll::EventFlags::RDHUP), write: bad || flags.contains(epoll::EventFlags::OUT) })
        }));
    }
    /// It says that there is something after so long; with nothing, at once.
    pub fn ring(&mut self, after: Option<Duration>) {
        // The clock stops with zero, so at once is a moment.
        let after = after.map(|d| d.max(Duration::from_nanos(1)));
        if after == self.set && after.is_none() {
            return;
        }
        let d = after.unwrap_or_default();
        let value = Timespec { tv_sec: d.as_secs().min(1 << 30) as i64, tv_nsec: d.subsec_nanos().into() };
        let _ = timerfd_settime(&self.clock, TimerfdTimerFlags::empty(), &Itimerspec { it_interval: Timespec { tv_sec: 0, tv_nsec: 0 }, it_value: value });
        self.set = after;
    }
    pub fn heard(&mut self) {
        let _ = rustix::io::read(&self.clock, &mut [0u8; 8]);
        self.set = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn until(w: &Watch, mut there: impl FnMut(u64, Can) -> bool) {
        let mut all = Vec::new();
        for _ in 0..500 {
            w.look(&mut all);
            if all.iter().any(|(k, c)| there(*k, *c)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("it was never said");
    }

    #[test]
    fn a_call_and_its_answer() {
        let w = Watch::new().unwrap();
        let at = listen("127.0.0.1:0".parse().unwrap()).unwrap();
        let mut a = Stream::call(local(&at).unwrap()).unwrap();
        w.add(&a.0, 7, true).unwrap();
        until(&w, |k, c| k == 7 && c.write);
        a.called().unwrap();
        let (mut b, who) = accept(&at).unwrap();
        assert_eq!(who, local(&a.0));
        assert_eq!(a.read(&mut [0; 9]).unwrap_err().kind(), io::ErrorKind::WouldBlock);
        assert_eq!(b.write(b"hello").unwrap(), 5);
        until(&w, |k, c| k == 7 && c.read);
        let mut room = [0; 9];
        assert_eq!((a.read(&mut room).unwrap(), &room[..5]), (5, &b"hello"[..]));
        drop(at);
        // Nobody is there.
        let gone = Stream::call("127.0.0.1:1".parse().unwrap());
        if let Ok(s) = gone {
            w.add(&s.0, 8, true).unwrap();
            until(&w, |k, _| k == 8);
            assert_eq!(s.called().unwrap_err().kind(), io::ErrorKind::ConnectionRefused);
        }
    }

    #[test]
    fn a_program_and_the_time() {
        let mut w = Watch::new().unwrap();
        let (mut p, mut s) = Program::begin("read a; echo \"<$a>\"").unwrap();
        w.add(&s.0, 1, true).unwrap();
        s.write(b"x y\n").unwrap();
        let (mut got, mut room) = (Vec::<u8>::new(), [0; 64]);
        until(&w, |_, _| {
            while let Ok(n @ 1..) = s.read(&mut room) {
                got.extend(&room[..n]);
            }
            got == b"<x y>\n"
        });
        p.end();
        assert!(p.ended());
        w.ring(Some(Duration::from_millis(20)));
        until(&w, |k, _| k == CLOCK);
        w.heard();
        w.ring(None);
    }
}
