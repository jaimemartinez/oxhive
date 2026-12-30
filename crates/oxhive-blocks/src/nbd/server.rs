// Spec: docs/engine-specs/NBD.md
//! The server: what it exports, who listens, and how many are let in.

use super::export::Export;
use super::greet::{self, House, Refused};
use super::proto;
use super::room::Room;
use super::serve;
use super::stream::{Secure, Socket, Stream};
use crate::{Error, Result};
use std::collections::HashMap;
use std::io;
use std::net::TcpListener;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixListener;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// Connections that are still negotiating, all together. Beyond them, the one that has been longer at it leaves.
const GREETING: usize = 64;

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// How many are served at once. 0: any.
    pub clients: usize,
    /// To negotiate. `None`: all that they want.
    pub greeting: Option<Duration>,
    /// For the data of all the requests that are under way.
    pub memory: usize,
    /// How long whoever holds memory that others need may be without moving.
    pub patience: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self { clients: 100, greeting: Some(Duration::from_secs(10)), memory: 256 << 20, patience: Duration::from_secs(30) }
    }
}

type Log = Box<dyn Fn(&str) + Send + Sync>;

pub struct Server {
    limits: Limits,
    tls: Option<Box<dyn Secure>>,
    log: Log,
    room: Arc<Room>,
    state: Mutex<State>,
    changed: Condvar,
    /// Wakes whoever is in `run`.
    bell: OwnedFd,
}

#[derive(Default)]
struct State {
    exports: Vec<Arc<Export>>,
    next: u64,
    /// Those that negotiate, the oldest first.
    greeting: Vec<(u64, Arc<Socket>)>,
    /// Those that wait for a place and those that have it, each with the export that it uses once it is known.
    waiting: usize,
    served: HashMap<u64, (Arc<Socket>, Option<Arc<Export>>)>,
    /// Places given to those that have not said yet to which export.
    places: usize,
    /// Somebody has been served.
    ever: bool,
    stopped: bool,
}

pub enum Listener {
    Unix(UnixListener),
    Tcp(TcpListener),
}

impl Listener {
    fn fd(&self) -> RawFd {
        match self {
            Self::Unix(l) => l.as_raw_fd(),
            Self::Tcp(l) => l.as_raw_fd(),
        }
    }

    fn accept(&self) -> io::Result<Socket> {
        match self {
            Self::Unix(l) => l.accept().map(|(s, _)| Socket::unix(s)),
            Self::Tcp(l) => l.accept().and_then(|(s, _)| Socket::tcp(s)),
        }
    }

    fn without_waiting(&self) -> io::Result<()> {
        match self {
            Self::Unix(l) => l.set_nonblocking(true),
            Self::Tcp(l) => l.set_nonblocking(true),
        }
    }
}

/// Why `run` came back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// The last one that was served has left.
    Alone,
    Stopped,
    /// There is something to read in the descriptor that it was given.
    Told,
}

impl Server {
    pub fn new(limits: Limits, tls: Option<Box<dyn Secure>>, log: impl Fn(&str) + Send + Sync + 'static) -> Result<Arc<Self>> {
        // SAFETY: it takes two numbers, and what it gives is checked.
        let bell = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
        if bell < 0 {
            return Err(io::Error::last_os_error().into());
        }
        Ok(Arc::new(Self {
            limits,
            tls,
            log: Box::new(log),
            room: Room::new(limits.memory, limits.patience),
            state: Mutex::default(),
            changed: Condvar::new(),
            // SAFETY: it has just been made, and nobody else has it.
            bell: unsafe { OwnedFd::from_raw_fd(bell) },
        }))
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn add(&self, export: Export) -> Result<Arc<Export>> {
        let mut s = self.lock();
        if s.exports.iter().any(|e| e.name() == export.name()) {
            return Err(Error::invalid(format!("NBD server already has export named '{}'", export.name())));
        }
        let export = Arc::new(export);
        s.exports.push(export.clone());
        Ok(export)
    }

    /// Cuts whoever uses it, waits for what is under way and leaves the disk alone. False: there was none with that name.
    pub fn remove(&self, name: &str) -> bool {
        let mut s = self.lock();
        let Some(i) = s.exports.iter().position(|e| e.name() == name) else { return false };
        let gone = s.exports.remove(i);
        loop {
            let mut left = 0;
            for (socket, _) in s.served.values().filter(|(_, e)| e.as_ref().is_some_and(|e| Arc::ptr_eq(e, &gone))) {
                socket.hang();
                left += 1;
            }
            // Those that are entering may have found it before.
            if left == 0 && s.places == 0 && s.waiting == 0 && s.greeting.is_empty() {
                return true;
            }
            s = self.changed.wait_timeout(s, Duration::from_millis(50)).unwrap_or_else(PoisonError::into_inner).0;
            if left == 0 && Arc::strong_count(&gone) == 1 {
                return true;
            }
        }
    }

    /// Cuts everybody and waits for what is under way. Nobody else is let in.
    pub fn stop(&self) {
        let mut s = self.lock();
        s.stopped = true;
        self.changed.notify_all();
        self.ring();
        while !s.greeting.is_empty() || !s.served.is_empty() {
            s.greeting.iter().for_each(|(_, socket)| socket.hang());
            s.served.values().for_each(|(socket, _)| socket.hang());
            s = self.changed.wait_timeout(s, Duration::from_millis(200)).unwrap_or_else(PoisonError::into_inner).0;
        }
        s.exports.clear();
    }

    fn ring(&self) {
        let one = 1u64.to_ne_bytes();
        // SAFETY: eight bytes that live until the call ends. If the counter is full, it is ringing already.
        unsafe { libc::write(self.bell.as_raw_fd(), one.as_ptr().cast(), one.len()) };
    }

    pub fn clients(&self) -> usize {
        self.lock().served.len()
    }

    /// Attends a connection in a thread of its own.
    pub fn attend(self: &Arc<Self>, socket: Socket) {
        let socket = Arc::new(socket);
        let id = {
            let mut s = self.lock();
            if s.stopped {
                return;
            }
            if s.greeting.len() >= GREETING {
                s.greeting[0].1.hang();
            }
            s.next += 1;
            let id = s.next;
            s.greeting.push((id, socket.clone()));
            id
        };
        let server = self.clone();
        let visit = Visit { server: self.clone(), id };
        let made = std::thread::Builder::new().stack_size(512 << 10).spawn(move || server.welcome(visit, socket));
        if let Err(e) = made {
            (self.log)(&format!("Failed to attend a connection: {}", Error::from(e)));
        }
    }

    fn welcome(self: Arc<Self>, visit: Visit, socket: Arc<Socket>) {
        let agreed = greet::greet(socket.clone(), &Hall { server: &self, visit: &visit, socket: &socket }, self.limits.greeting);
        match agreed {
            Err(Refused::Quiet) => {}
            Err(Refused::Because(why)) => {
                if !self.lock().stopped {
                    (self.log)(&format!("option negotiation failed: {why}"));
                }
            }
            Ok(agreed) => {
                {
                    let mut s = self.lock();
                    if let Some(place) = s.served.get_mut(&visit.id) {
                        place.1 = Some(agreed.export.clone());
                        s.places -= 1;
                    }
                }
                let room = self.room.clone();
                serve::serve(agreed, &room, move |why| {
                    if let Some(why) = why
                        && !self.lock().stopped
                    {
                        (self.log)(&format!("Disconnect client, due to: {why}"));
                    }
                    drop(visit);
                });
            }
        }
    }

    /// Lets in whoever comes until there is a reason to stop. `watch`: something else to look at. `alone`: it ends when the last one leaves.
    pub fn run(self: &Arc<Self>, listeners: &[Listener], watch: Option<RawFd>, alone: bool) -> Result<End> {
        listeners.iter().try_for_each(Listener::without_waiting)?;
        let look = |fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
        // A descriptor of -1 is passed over.
        let mut fds = vec![look(self.bell.as_raw_fd()), look(watch.unwrap_or(-1))];
        fds.extend(listeners.iter().map(|l| look(l.fd())));
        loop {
            {
                let s = self.lock();
                if s.stopped {
                    return Ok(End::Stopped);
                }
                if alone && s.ever && s.served.is_empty() {
                    return Ok(End::Alone);
                }
            }
            // SAFETY: the pointer and the length are those of a vector that lives until the call ends.
            if unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, -1) } < 0 {
                let e = io::Error::last_os_error();
                if e.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(e.into());
            }
            if fds[1].revents != 0 {
                return Ok(End::Told);
            }
            if fds[0].revents != 0 {
                let mut b = [0; 8];
                // SAFETY: eight bytes that live until the call ends. It only empties the bell.
                unsafe { libc::read(self.bell.as_raw_fd(), b.as_mut_ptr().cast(), b.len()) };
            }
            for (l, _) in listeners.iter().zip(&fds[2..]).filter(|(_, fd)| fd.revents != 0) {
                match l.accept() {
                    Ok(socket) => self.attend(socket),
                    // Whoever called has left, or somebody else took it.
                    Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted | io::ErrorKind::ConnectionAborted) => {}
                    Err(e) => {
                        (self.log)(&format!("Failed to accept a connection: {}", Error::from(e)));
                        // There may be no descriptors left, and then it would come back at once.
                        std::thread::sleep(Duration::from_millis(100));
                    }
                }
            }
        }
    }
}

/// A connection in the books of the server, from when it comes until it has left.
struct Visit {
    server: Arc<Server>,
    id: u64,
}

impl Drop for Visit {
    fn drop(&mut self) {
        let mut s = self.server.lock();
        s.greeting.retain(|(id, _)| *id != self.id);
        if s.served.remove(&self.id).is_some_and(|(_, export)| export.is_none()) {
            s.places -= 1;
        }
        drop(s);
        self.server.changed.notify_all();
        self.server.ring();
    }
}

/// The server as a connection that negotiates sees it.
struct Hall<'a> {
    server: &'a Server,
    visit: &'a Visit,
    socket: &'a Arc<Socket>,
}

impl House for Hall<'_> {
    fn find(&self, name: &str) -> Option<Arc<Export>> {
        self.server.lock().exports.iter().find(|e| e.name() == name).cloned()
    }

    fn list(&self) -> Vec<Arc<Export>> {
        self.server.lock().exports.clone()
    }

    fn tls(&self) -> Option<&dyn Secure> {
        self.server.tls.as_deref()
    }

    fn multi(&self) -> bool {
        self.server.limits.clients != 1
    }

    fn enter(&self) -> bool {
        let most = self.server.limits.clients;
        let mut s = self.server.lock();
        s.waiting += 1;
        // From here on it does not count as one of those that negotiate, which may be cut for others to come.
        let i = s.greeting.iter().position(|(id, _)| *id == self.visit.id);
        let mine = i.map(|i| s.greeting.remove(i));
        while !s.stopped && most != 0 && s.served.len() >= most && !self.socket.gone() {
            s = self.server.changed.wait_timeout(s, Duration::from_millis(200)).unwrap_or_else(PoisonError::into_inner).0;
        }
        s.waiting -= 1;
        if s.stopped || (most != 0 && s.served.len() >= most) || mine.is_none() {
            return false;
        }
        s.served.insert(self.visit.id, (self.socket.clone(), None));
        s.places += 1;
        s.ever = true;
        true
    }
}

/// Where a server listens if nobody says another thing.
pub const PORT: u16 = proto::PORT;
