// Spec: docs/engine-specs/command-line.md
// From: chardev/char.c
// From: chardev/char-socket.c
// From: chardev/char-file.c
// From: chardev/char-ringbuf.c
//
// QEMU System Emulator
//
// Copyright (c) 2003-2008 Fabrice Bellard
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
//! What is at the other end of a cable: a socket, a file, the input and output of the program, some memory, or nobody. It serves a device (as its [`Outside`]) or a channel of orders, one at a time.
mod mux;
use crate::told::tell;
use crate::engine::Engine;
use crate::line::Values;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use oxhive_engine_base::{Answer, Back, Letters, Outside, Request, Token};
use oxhive_blocks::options::{is_identifier, number};
use oxhive_blocks::sets;
use oxhive_engine_talk::files::{self, Brings};
use oxhive_engine_talk::json::{Json, Object, line, nothing, object, text, whole, yes};
use oxhive_engine_talk::qmp::{Kind, Order, orders};
use rustix::fs::OFlags;
use rustix::io::Errno;
use rustix::net::{AddressFamily, RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, SendFlags, SocketType};
use rustix::event::{PollFd, PollFlags, Timespec};
use rustix::process::{PidfdFlags, PidfdGetfdFlags};
use rustix::pty::OpenptFlags;
use rustix::termios::{ControlModes, InputModes, LocalModes, OptionalActions, OutputModes, Termios};
use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, IoSliceMut, Read, Write};
use std::mem::MaybeUninit;
use std::net::{TcpListener, TcpStream, ToSocketAddrs, UdpSocket};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::mpsc::{RecvTimeoutError, SyncSender, sync_channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

pub use mux::KEY;
/// Ends the program.
pub type Quit = Arc<dyn Fn() + Send + Sync>;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The kinds that there are.
pub const KINDS: &[&str] = &["file", "memory", "mux", "null", "pipe", "pty", "ringbuf", "serial", "socket", "stdio", "udp"];
/// The kinds of address of a socket.
pub const ADDRESSES: &[&str] = &["unix", "inet", "fd"];

/// Two ends that are read and written, which may be the same one.
#[derive(Clone)]
struct Line {
    from: Option<Arc<OwnedFd>>,
    to: Arc<OwnedFd>,
    how: How,
}
#[derive(Clone, Copy, PartialEq)]
enum How {
    /// It can be asked not to wait.
    Socket,
    /// Of a disk: it never waits for anybody.
    File,
    /// It may wait for whoever is there.
    Waits,
}

/// One of the two ways of a [`Line`].
pub struct Way {
    file: Option<Arc<OwnedFd>>,
    /// Whoever is there speaks Telnet: what it says to the terminal and not to the machine is taken out.
    telnet: Option<Telnet>,
    /// It asked for a break since the last time that somebody looked.
    broke: bool,
    /// Whether files may come beside the bytes, and those that did.
    files: Option<Vec<File>>,
}
impl Way {
    fn plain(file: Option<Arc<OwnedFd>>) -> Way {
        Way { file, telnet: None, broke: false, files: None }
    }
}

/// How far an order of Telnet has come (RFC 854).
#[derive(Clone, Copy, Default, PartialEq)]
enum Telnet {
    #[default]
    Text,
    Order,
    /// One that has an option after it.
    Option,
    /// What is said of an option, until its end.
    Inside,
    InsideOrder,
}
/// It echoes what it takes, waits for no turn, and all is bytes, both ways: so each key comes at once and is seen once.
const HELLO: [u8; 12] = [255, 251, 1, 255, 251, 3, 255, 251, 0, 255, 253, 0];

impl Telnet {
    /// What is left for the machine of one byte, and whether it asks for a break.
    fn take(&mut self, b: u8) -> (Option<u8>, bool) {
        let (next, out) = match (*self, b) {
            (Telnet::Text, 255) => (Telnet::Order, (None, false)),
            (Telnet::Text, b) => (Telnet::Text, (Some(b), false)),
            (Telnet::Order, 255) => (Telnet::Text, (Some(255), false)),
            (Telnet::Order, 243) => (Telnet::Text, (None, true)),
            (Telnet::Order, 250) => (Telnet::Inside, (None, false)),
            (Telnet::Order, 251..=254) => (Telnet::Option, (None, false)),
            (Telnet::Order | Telnet::Option, _) => (Telnet::Text, (None, false)),
            (Telnet::Inside, 255) => (Telnet::InsideOrder, (None, false)),
            (Telnet::InsideOrder, 240) => (Telnet::Text, (None, false)),
            (Telnet::Inside | Telnet::InsideOrder, _) => (Telnet::Inside, (None, false)),
        };
        *self = next;
        out
    }
}

impl Read for Way {
    fn read(&mut self, to: &mut [u8]) -> io::Result<usize> {
        let Some(f) = &self.file else { return Ok(0) };
        loop {
            let got = match &mut self.files {
                Some(files) => with_files(f, to, files),
                None => rustix::io::read(f, &mut *to),
            };
            match got {
                // Each datagram is alone: an empty one, or one of ours that nobody was there to take, ends nothing.
                Ok(0) | Err(Errno::CONNREFUSED) if !to.is_empty() && is_datagrams(f) => {}
                Ok(n) if n > 0 && let Some(t) = &mut self.telnet => {
                    let mut left = 0;
                    for at in 0..n {
                        let (b, broke) = t.take(to[at]);
                        self.broke |= broke;
                        if let Some(b) = b {
                            to[left] = b;
                            left += 1;
                        }
                    }
                    match left {
                        0 if self.broke => return Err(io::ErrorKind::Interrupted.into()),
                        0 => {}
                        n => return Ok(n),
                    }
                }
                got => return Ok(got?),
            }
        }
    }
}
impl Way {
    /// Whether there is something to read, or it ended, waiting so long at most.
    pub fn is_ready(&self, most: Duration) -> bool {
        use rustix::event::{PollFd, PollFlags, Timespec, poll};
        let Some(f) = &self.file else { return true };
        let most = Timespec { tv_sec: most.as_secs() as i64, tv_nsec: most.subsec_nanos().into() };
        poll(&mut [PollFd::new(f, PollFlags::IN)], Some(&most)).is_ok_and(|n| n > 0)
    }
}
impl Write for Way {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.file.as_ref().map_or(Ok(bytes.len()), |f| Ok(rustix::io::write(f, bytes)?))
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Brings for Way {
    fn files(&mut self) -> Vec<File> {
        self.files.as_mut().map(std::mem::take).unwrap_or_default()
    }
}

/// How many files may come at once. The kernel closes those that do not fit.
const FILES: usize = 16;

/// Reads from a socket of this computer, and takes the files that come beside the bytes.
fn with_files(f: &OwnedFd, to: &mut [u8], files: &mut Vec<File>) -> rustix::io::Result<usize> {
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(FILES))];
    let mut beside = RecvAncillaryBuffer::new(&mut space);
    let got = rustix::net::recvmsg(f, &mut [IoSliceMut::new(to)], &mut beside, RecvFlags::CMSG_CLOEXEC)?;
    for one in beside.drain() {
        if let RecvAncillaryMessage::ScmRights(all) = one {
            files.extend(all.map(File::from));
        }
    }
    // Nobody keeps this program full of files that no order asks for.
    let over = files.len().saturating_sub(FILES);
    files.drain(..over);
    Ok(got.bytes)
}

/// A socket of this computer: only by these files come.
fn is_of_here(f: &OwnedFd) -> bool {
    rustix::net::getsockname(f).is_ok_and(|a| a.address_family() == AddressFamily::UNIX)
}
fn is_datagrams(f: &OwnedFd) -> bool {
    rustix::net::sockopt::socket_type(f).is_ok_and(|t| t == SocketType::DGRAM)
}

pub enum Listener {
    Unix(UnixListener),
    Tcp(TcpListener),
}
#[derive(Clone)]
enum Address {
    Unix(String),
    Tcp { host: String, port: String, only: Option<bool> },
}

/// Where the next line comes from.
enum Source {
    /// There is only the one that it began with.
    None,
    Server(Listener, bool),
    /// It calls again after so long.
    Client(Address, Duration, bool),
    /// Our end of a terminal, in which another program comes and goes.
    Terminal(Arc<OwnedFd>),
}

/// Memory that keeps the last that was written, for whoever asks for it.
struct Ring {
    all: VecDeque<u8>,
    most: usize,
}

enum Body {
    Nobody,
    Ring(Mutex<Ring>),
    Mux(Arc<mux::Mux>),
    Lines { now: Mutex<Option<Line>>, source: Source },
}

pub struct Char {
    pub id: String,
    /// What `query-chardev` says of it when somebody is there.
    name: String,
    body: Body,
    /// All that is sent goes there too.
    log: Option<Mutex<File>>,
    busy: AtomicBool,
    /// Those who hear that somebody asked for a break.
    device: Mutex<Option<Arc<Wire>>>,
    telnet: bool,
    /// Another name of its terminal, that goes away with it.
    _also: Option<Also>,
}

/// A name in the disks that goes away with whoever has it.
pub struct Also(pub String);
impl Drop for Also {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Whether the original has a kind, by the table of its order.
fn known(kind: &str) -> bool {
    let member = |of: &Kind, name: &str| match of {
        Kind::Object(f) => f.members.iter().find(|m| m.name == name).map(|m| m.kind),
        _ => None,
    };
    let is = member(&orders::CHARDEV_ADD[0].takes, "backend").and_then(|b| member(&b, "type"));
    matches!(is, Some(Kind::Word(all)) if all.iter().any(|w| w.name == kind))
}

fn number(v: &Values, key: &str) -> Result<Option<u64>, String> {
    v.get(key).map(|t| number::signed(t).ok().and_then(|n| n.try_into().ok()).ok_or_else(|| format!("Parameter '{key}' expects a number"))).transpose()
}

impl Char {
    /// As in `-chardev`: its values, with its kind in `backend`. A server that waits does it here.
    pub fn open(id: &str, v: &Values) -> Result<Char, String> {
        let kind = match v.get("backend").ok_or_else(|| format!("chardev: \"{id}\" missing backend"))? {
            "tty" => "serial",
            "parport" => "parallel",
            kind => kind,
        };
        if !KINDS.contains(&kind) {
            // Before the file for what is said is made.
            return Err(if known(kind) { format!("{kind}: that kind of character device is not there yet") } else { format!("'{kind}' is not a valid char driver name") });
        }
        const LOG: [&str; 4] = ["id", "backend", "logfile", "logappend"];
        let only = |more: &[&str]| v.only(&[&LOG[..], more].concat());
        let log = match v.get("logfile") {
            None => None,
            Some(path) => Some(Mutex::new(to_file(path, v.yes("logappend")? == Some(true))?)),
        };
        let (mut name, mut also) = (kind.to_string(), None);
        let one = |line: Line| Body::Lines { now: Mutex::new(Some(line)), source: Source::None };
        let body = match kind {
            "null" => {
                only(&[])?;
                Body::Nobody
            }
            "ringbuf" | "memory" => {
                only(&["size"])?;
                let most = match v.get("size") {
                    None => 1 << 16,
                    Some(t) => crate::line::size(t, 1).ok_or("Parameter 'size' expects a size value")?,
                };
                if !most.is_power_of_two() {
                    return Err("size of ringbuf chardev must be power of two".into());
                }
                Body::Ring(Mutex::new(Ring { all: VecDeque::new(), most: usize::try_from(most).map_err(|e| e.to_string())? }))
            }
            "stdio" => {
                only(&["signal"])?;
                quiet(v.yes("signal")? != Some(false))?;
                let copy = |fd: BorrowedFd<'_>| fd.try_clone_to_owned().map(Arc::new).map_err(|e| e.to_string());
                one(Line { from: Some(copy(io::stdin().as_fd())?), to: copy(io::stdout().as_fd())?, how: How::Waits })
            }
            "file" => {
                only(&["path", "input-path", "append"])?;
                let path = v.get("path").ok_or("chardev: file: no filename given")?;
                let append = v.yes("append")? == Some(true);
                // First, so that a file is not emptied for nothing.
                let from = v.get("input-path").map(|p| File::open(p).map_err(|e| could_not("open", p, &e))).transpose()?;
                let to = to_file(path, append)?;
                // One with another kind of file at that name may wait.
                let how = if to.metadata().is_ok_and(|m| m.is_file()) { How::File } else { How::Waits };
                one(Line { from: from.map(|f| Arc::new(f.into())), to: Arc::new(to.into()), how })
            }
            "pipe" => {
                only(&["path"])?;
                let path = v.get("path").ok_or("chardev: pipe: no device path given")?;
                // Both to read and to write, or it would wait here for whoever is at the other end.
                let both = |p: &str| File::options().read(true).write(true).open(p);
                let line = match (both(&format!("{path}.in")), both(&format!("{path}.out"))) {
                    (Ok(from), Ok(to)) => Line { from: Some(Arc::new(from.into())), to: Arc::new(to.into()), how: How::Waits },
                    _ => {
                        let one: Arc<OwnedFd> = Arc::new(both(path).map_err(|e| could_not("open", path, &e))?.into());
                        Line { from: Some(one.clone()), to: one, how: How::Waits }
                    }
                };
                one(line)
            }
            "pty" => {
                only(&["path"])?;
                let (ours, path) = terminal().map_err(|e| format!("a terminal cannot be made: {}", plain(&e)))?;
                if let Some(more) = v.get("path") {
                    std::os::unix::fs::symlink(&path, more).map_err(|e| could_not("create", more, &e))?;
                    also = Some(Also(more.into()));
                }
                tell!("char device redirected to {path} (label {id})");
                name = format!("pty:{path}");
                Body::Lines { now: Mutex::new(None), source: Source::Terminal(ours) }
            }
            "serial" => {
                only(&["path"])?;
                let path = v.get("path").ok_or("chardev: serial/tty: no device path given")?;
                one(cable(path).map_err(|e| could_not("open", path, &e))?)
            }
            "udp" => {
                only(&["host", "port", "localaddr", "localport", "ipv4", "ipv6"])?;
                let port = v.get("port").filter(|p| !p.is_empty()).ok_or("chardev: udp: remote port not specified")?;
                let or = |key: &str, other: &'static str| v.get(key).filter(|t| !t.is_empty()).unwrap_or(other).to_string();
                let (host, own) = (or("host", "localhost"), or("localport", "0"));
                let address = v.get("localaddr").filter(|t| !t.is_empty());
                name = "udp".into();
                one(datagrams(&host, port, address, &own, only_family(v)?)?)
            }
            "socket" => {
                only(&[
                    "path", "host", "port", "fd", "to", "ipv4", "ipv6", "server", "wait", "delay", "nodelay", "reconnect", "reconnect-ms", "telnet", "tn3270", "websocket", "tls-creds", "tls-authz", "tight",
                    "abstract",
                ])?;
                let (said, body) = socket(v)?;
                name = said;
                body
            }
            _ => return Err(format!("{kind}: that kind of character device is not there yet")),
        };
        let telnet = kind == "socket" && v.yes("telnet")? == Some(true);
        if telnet && let Some(rest) = name.strip_prefix("tcp:") {
            name = format!("telnet:{rest}");
        }
        let made = Char { id: id.to_string(), name, body, log, _also: also, telnet, busy: AtomicBool::new(false), device: Mutex::new(None) };
        if let Body::Lines { now, .. } = &made.body && let Some(line) = &*lock(now) {
            made.greet(line);
        }
        Ok(made)
    }

    /// For one user only.
    pub fn take(&self) -> Result<(), String> {
        if self.busy.swap(true, SeqCst) { Err(format!("chardev '{}' is already in use", self.id)) } else { Ok(()) }
    }
    pub fn is_busy(&self) -> bool {
        self.busy.load(SeqCst) || matches!(&self.body, Body::Mux(m) if m.is_busy())
    }
    /// The one that a user of this has: itself, or a part of it if it is of several. `person`: it is for orders written by hand.
    pub fn of_user(self: &Arc<Self>, person: bool) -> Result<Arc<Char>, String> {
        match &self.body {
            Body::Mux(m) => m.attach(&self.id, person),
            _ => self.take().map(|()| self.clone()),
        }
    }
    /// As `put_all`, for whoever does nothing if it cannot be.
    fn put(&self, bytes: &[u8]) {
        let _ = self.put_all(bytes);
    }
    /// Where its terminal is, if it is one.
    pub fn terminal(&self) -> Option<&str> {
        self.name.strip_prefix("pty:")
    }
    pub fn said(&self) -> String {
        match &self.body {
            Body::Lines { now, .. } if lock(now).is_none() => format!("disconnected:{}", self.name),
            _ => self.name.clone(),
        }
    }

    /// The next one that comes, once the one that there was has gone. `None` if nobody else will.
    fn next(&self) -> Option<Line> {
        let Body::Lines { now, source } = &self.body else { return None };
        {
            let mut now = lock(now);
            // A file and a terminal can be written also when there is nothing else to read in them.
            if matches!(source, Source::None) && now.as_ref().is_some_and(|l| l.how != How::Socket) {
                return None;
            }
            *now = None;
        }
        let line = source.next()?;
        self.greet(&line);
        *lock(now) = Some(line.clone());
        Some(line)
    }
    /// Before anything else is said there.
    fn greet(&self, line: &Line) {
        if self.telnet {
            // One that has gone already is found out when it is read.
            let _ = Way::plain(Some(line.to.clone())).write_all(&HELLO);
        }
    }
    /// Calls it with the two ways of each one that comes, one after another, and ends when nobody else will. For a thread of its own.
    pub fn each(&self, mut serve: impl FnMut(Way, Way)) {
        self.each_while(|from, to| {
            serve(from, to);
            true
        });
    }
    /// The same, until it says that it wants no more; the one that there was then stays, for whoever takes this after.
    pub fn each_while(&self, mut serve: impl FnMut(Way, Way) -> bool) {
        let first = match &self.body {
            Body::Lines { now, .. } => lock(now).clone(),
            _ => return,
        };
        let mut line = first.or_else(|| self.next());
        while let Some(l) = line {
            let files = l.from.as_ref().filter(|f| is_of_here(f)).map(|_| Vec::new());
            if !serve(Way { telnet: self.telnet.then(Telnet::default), files, ..Way::plain(l.from) }, Way::plain(Some(l.to))) {
                return;
            }
            line = self.next();
        }
    }

    /// For a program that is spoken to with files beside the bytes: the socket that there is now, and how to call another one when that has gone.
    pub fn control(self: &Arc<Self>) -> Result<(UnixStream, impl FnMut() -> io::Result<UnixStream> + Send + use<>), String> {
        fn of(line: &Line) -> io::Result<UnixStream> {
            if !is_of_here(&line.to) {
                return Err(io::Error::other("it has to be a socket of this computer"));
            }
            line.to.try_clone().map(UnixStream::from)
        }
        let Body::Lines { now, .. } = &self.body else { return Err("it has to be a socket of this computer".into()) };
        let first = lock(now).as_ref().map(of).ok_or("nobody is there")?.map_err(|e| plain(&e))?;
        let me = self.clone();
        let again = move || match &me.body {
            // Only one that is called can be called again without a wait for nobody knows how long.
            Body::Lines { now, source: Source::Client(address, _, quick) } => {
                let line = address.call(*quick)?;
                let new = of(&line);
                *lock(now) = Some(line);
                new
            }
            _ => Err(io::ErrorKind::NotConnected.into()),
        };
        Ok((first, again))
    }

    /// It is free for another user.
    pub fn leave(&self) {
        self.busy.store(false, SeqCst);
    }
    /// Whether there is where to write.
    pub fn is_there(&self) -> bool {
        match &self.body {
            Body::Lines { now, .. } => lock(now).is_some(),
            _ => true,
        }
    }
    /// Writes all of it, waiting for whoever is there. For a thread of its own.
    pub fn put_all(&self, bytes: &[u8]) -> io::Result<()> {
        if let Some(log) = &self.log {
            let _ = lock(log).write_all(bytes);
        }
        match &self.body {
            Body::Nobody => Ok(()),
            Body::Ring(_) => self.ring_write(bytes).map_err(io::Error::other),
            // What several share is not for one alone.
            Body::Mux(_) => Err(io::ErrorKind::Unsupported.into()),
            Body::Lines { now, .. } => {
                let line = lock(now).clone();
                line.map_or(Ok(()), |l| Way::plain(Some(l.to)).write_all(bytes))
            }
        }
    }

    /// The plain streams of a socket of this computer, one after another, for who sends files with them: from now on only for it. Each call gives the next one, or says that nobody has come yet; it waits a tenth of a second at most. The one before has to be shut first.
    pub fn streams(self: Arc<Self>) -> Result<impl FnMut() -> io::Result<UnixStream> + Send + use<>, String> {
        let no = |why: &str| Err(format!("chardev '{}': {why}", self.id));
        let Body::Lines { now, source } = &self.body else { return no("it is not a socket") };
        let first = lock(now).clone();
        let of_here = match source {
            Source::Server(Listener::Unix(_), _) | Source::Client(Address::Unix(_), ..) => true,
            Source::None => first.as_ref().is_some_and(|l| l.how == How::Socket && is_of_here(&l.to) && !is_datagrams(&l.to)),
            _ => false,
        };
        if !of_here {
            return no("it has to be a unix socket, by which files can be sent");
        }
        if self.telnet || self.log.is_some() {
            return no("neither telnet nor a log can be with a socket for files");
        }
        self.take()?;
        // Whoever waits for the next one is a thread, because it may never come.
        let (wants, wanted) = sync_channel::<()>(1);
        let (to, comes) = sync_channel::<Line>(1);
        std::thread::spawn(move || {
            for () in wanted {
                let Some(line) = self.next() else { return };
                if to.send(line).is_err() {
                    return;
                }
            }
        });
        let (mut first, mut waits) = (first, false);
        Ok(move || {
            let line = match first.take() {
                Some(line) => line,
                None => {
                    if !waits {
                        wants.try_send(()).map_err(|_| io::ErrorKind::NotConnected)?;
                        waits = true;
                    }
                    let line = comes.recv_timeout(Duration::from_millis(100)).map_err(|e| match e {
                        RecvTimeoutError::Timeout => io::ErrorKind::WouldBlock,
                        RecvTimeoutError::Disconnected => io::ErrorKind::NotConnected,
                    })?;
                    waits = false;
                    line
                }
            };
            Ok(line.to.try_clone()?.into())
        })
    }

    /// For a device. A thread reads what comes, only when the device wants it.
    pub fn outside(self: Arc<Self>, back: Back) -> Box<dyn Outside> {
        let wire = Arc::new(Wire { asked: Mutex::default(), bell: Condvar::new(), back });
        *lock(&self.device) = Some(wire.clone());
        if let Body::Lines { .. } = self.body {
            let (me, w) = (self.clone(), wire.clone());
            std::thread::spawn(move || me.each(|from, _| w.bring(from)));
        }
        Box::new(End { char: self, wire, slow: None })
    }

    /// `chardev-send-break`: whoever listens hears it.
    pub fn send_break(&self) {
        if let Body::Mux(m) = &self.body {
            return m.send_break();
        }
        let wire = lock(&self.device).clone();
        if let Some(w) = wire {
            w.give(Vec::new(), true);
        }
    }
    pub fn ring_read(&self, most: usize) -> Result<Vec<u8>, String> {
        let Body::Ring(r) = &self.body else { return Err(format!("{} is not a ringbuf device", self.id)) };
        let mut r = lock(r);
        let n = most.min(r.all.len());
        Ok(r.all.drain(..n).collect())
    }
    pub fn ring_write(&self, bytes: &[u8]) -> Result<(), String> {
        let Body::Ring(r) = &self.body else { return Err(format!("{} is not a ringbuf device", self.id)) };
        let r = &mut *lock(r);
        r.all.extend(&bytes[bytes.len().saturating_sub(r.most)..]);
        let over = r.all.len().saturating_sub(r.most);
        r.all.drain(..over);
        Ok(())
    }
}

/// The terminal as it was, and that somebody has it.
static TERMINAL: Mutex<(bool, Option<Termios>)> = Mutex::new((false, None));

/// Each key goes to whoever listens, and the terminal does nothing with it. With `signal`, Ctrl+C still ends the program.
fn quiet(signal: bool) -> Result<(), String> {
    let mut all = lock(&TERMINAL);
    if std::mem::replace(&mut all.0, true) {
        return Err("cannot use stdio by multiple character devices".into());
    }
    let input = io::stdin();
    if let Ok(old) = rustix::termios::tcgetattr(&input) {
        let mut t = old.clone();
        t.input_modes -= InputModes::IGNBRK | InputModes::BRKINT | InputModes::PARMRK | InputModes::ISTRIP | InputModes::INLCR | InputModes::IGNCR | InputModes::ICRNL | InputModes::IXON;
        t.output_modes |= OutputModes::OPOST;
        t.local_modes -= LocalModes::ECHO | LocalModes::ECHONL | LocalModes::ICANON | LocalModes::IEXTEN;
        if !signal {
            t.local_modes -= LocalModes::ISIG;
        }
        rustix::termios::tcsetattr(&input, OptionalActions::Now, &t).map_err(|e| plain(&e.into()))?;
        all.1 = Some(old);
    }
    Ok(())
}
/// Before the program ends.
pub fn leave_terminal() {
    if let Some(old) = lock(&TERMINAL).1.take() {
        let _ = rustix::termios::tcsetattr(io::stdin(), OptionalActions::Now, &old);
    }
}

/// Those of the program, by their names.
#[derive(Default)]
pub struct Chars(Mutex<Vec<Arc<Char>>>, OnceLock<Quit>);

impl Chars {
    /// Makes one as `-chardev` says it. With `mux=on` they are two: the one with the name is of several, and the other end is of that one.
    pub fn open(&self, id: &str, v: &Values) -> Result<Arc<Char>, String> {
        let shared = v.yes("mux")? == Some(true);
        let v = Values(v.0.iter().filter(|(k, _)| k != "mux").cloned().collect());
        let base = if v.get("backend") == Some("mux") {
            v.only(&["id", "backend", "chardev"])?;
            let name = v.get("chardev").ok_or("chardev: mux: no chardev given")?;
            self.get(name).ok_or_else(|| format!("mux: base chardev {name} not found"))?
        } else if shared {
            if self.get(id).is_some() {
                return Err(format!("Chardev with id '{id}' already exists"));
            }
            self.add(Char::open(&format!("{id}-base"), &v)?)?
        } else {
            return self.add(Char::open(id, &v)?);
        };
        if matches!(base.body, Body::Mux(_)) {
            return Err(format!("'{}' is of several already", base.id));
        }
        base.take()?;
        let mux = mux::Mux::new(base.clone());
        let made = Char { id: id.into(), name: "mux".into(), body: Body::Mux(mux.clone()), log: None, busy: AtomicBool::new(false), device: Mutex::new(None), telnet: false, _also: None };
        let made = self.add(made).inspect_err(|_| base.busy.store(false, SeqCst))?;
        if let Some(quit) = self.1.get() {
            mux.begin(quit.clone());
        }
        Ok(made)
    }
    /// Once the command line is read: those of several begin to hear.
    pub fn begin(&self, quit: Quit) {
        let _ = self.1.set(quit.clone());
        for c in lock(&self.0).iter() {
            if let Body::Mux(m) = &c.body {
                m.begin(quit.clone());
            }
        }
    }
    pub fn add(&self, c: Char) -> Result<Arc<Char>, String> {
        let mut all = lock(&self.0);
        if all.iter().any(|o| o.id == c.id) {
            return Err(format!("Chardev with id '{}' already exists", c.id));
        }
        let c = Arc::new(c);
        all.push(c.clone());
        Ok(c)
    }
    /// One without a name of its own, as in `-qmp unix:PATH`.
    pub fn short(&self, name: &str, text: &str) -> Result<Arc<Char>, String> {
        let n = lock(&self.0).len();
        self.open(&format!("compat_{name}{n}"), &short(text)?)?.of_user(false)
    }
    /// The same, where `mon:` before it puts the monitor in the same terminal. The second one is that of the monitor.
    pub fn short_and_monitor(&self, name: &str, text: &str) -> Result<(Arc<Char>, Option<Arc<Char>>), String> {
        let Some(text) = text.strip_prefix("mon:") else { return Ok((self.short(name, text)?, None)) };
        let mut v = short(text)?;
        if text == "stdio" {
            // The guest takes Ctrl+C.
            v.0.push(("signal".into(), "off".into()));
        }
        v.0.push(("mux".into(), "on".into()));
        let n = lock(&self.0).len();
        let c = self.open(&format!("compat_{name}{n}"), &v)?;
        let monitor = c.of_user(true)?;
        Ok((c.of_user(false)?, Some(monitor)))
    }
    pub fn get(&self, id: &str) -> Option<Arc<Char>> {
        lock(&self.0).iter().find(|c| c.id == id).cloned()
    }
    fn remove(&self, id: &str) -> Result<(), String> {
        let mut all = lock(&self.0);
        let at = all.iter().position(|c| c.id == id).ok_or_else(|| format!("Chardev '{id}' not found"))?;
        if let Body::Mux(_) = all[at].body {
            return Err(format!("Chardev '{id}': one of several is not taken out yet"));
        }
        if all[at].is_busy() {
            return Err(format!("Chardev '{id}' is busy"));
        }
        all.remove(at);
        Ok(())
    }
}

fn ring(e: &Engine, a: &Object) -> Result<Arc<Char>, String> {
    let id = text(a, "device");
    e.chars.get(id).ok_or_else(|| format!("Device '{id}' not found"))
}

/// What `chardev-add` says, as an option would.
fn as_option(backend: &Object) -> Result<Values, String> {
    let kind = text(backend, "type");
    let mut out = vec![("backend".to_string(), kind.to_string())];
    let mut put = |key: &str, v: &Json| {
        let v = match v {
            Json::Text(t) => t.clone(),
            Json::Bool(b) => if *b { "on" } else { "off" }.into(),
            Json::Int(_) | Json::Uint(_) => line(v),
            _ => return Err(format!("{key}: that is not there yet")),
        };
        out.push((key.to_string(), v));
        Ok(())
    };
    let data = backend.get("data").and_then(Json::object);
    for (key, v) in data.into_iter().flat_map(Object::iter) {
        match (kind, key, v.object()) {
            ("socket", "addr", Some(address)) => {
                let is = text(address, "type");
                if !ADDRESSES.contains(&is) {
                    return Err(format!("addresses of {is} are not there yet"));
                }
                for (key, v) in address.get("data").and_then(Json::object).into_iter().flat_map(Object::iter) {
                    put(if is == "fd" { "fd" } else { key }, v)?;
                }
            }
            ("file", "in", _) => put("input-path", v)?,
            ("udp", "remote" | "local", Some(address)) => {
                if text(address, "type") != "inet" {
                    return Err(format!("addresses of {} are not there yet", text(address, "type")));
                }
                for (name, v) in address.get("data").and_then(Json::object).into_iter().flat_map(Object::iter) {
                    match (key, name) {
                        ("local", "host") => put("localaddr", v)?,
                        ("local", "port") => put("localport", v)?,
                        (_, name) => put(name, v)?,
                    }
                }
            }
            ("file", "out", _) | ("pipe" | "serial", "device", _) => put("path", v)?,
            _ => put(key, v)?,
        }
    }
    // Whoever gives orders is not kept waiting unless it asks for it.
    if data.is_some_and(|d| kind == "socket" && !d.has("wait") && yes(d, "server") != Some(false)) {
        put("wait", &false.into())?;
    }
    Ok(Values(out))
}
/// Makes one while the program runs.
pub fn add(e: &Engine, id: &str, v: &Values) -> Result<Arc<Char>, String> {
    if !is_identifier(id) {
        return Err("Parameter 'id' expects an identifier".into());
    }
    if e.chars.get(id).is_some() {
        return Err(format!("Chardev with id '{id}' already exists"));
    }
    e.chars.open(id, v)
}

const NO_FILE: &str = "No file descriptor supplied via SCM_RIGHTS";

pub const ORDERS: &[Order<Engine>] = &[
    Order::new(orders::CHARDEV_ADD, |e, a| {
        let backend = a.get("backend").and_then(Json::object).ok_or("Parameter 'backend' is missing")?;
        let made = add(e, text(a, "id"), &as_option(backend)?)?;
        Ok(object(made.terminal().map(|path| ("pty", path.into()))))
    }),
    Order::new(orders::ADD_FD, |_, a| {
        let file = files::next().ok_or(NO_FILE)?;
        let set = whole(a, "fdset-id");
        let (set, fd) = sets::add(file, set, a.get("opaque").and_then(Json::text).map(String::from))?;
        Ok(object([("fdset-id", set.into()), ("fd", fd.into())]))
    }),
    Order::new(orders::REMOVE_FD, |_, a| {
        sets::remove(whole(a, "fdset-id").unwrap_or(-1), whole(a, "fd"))?;
        Ok(nothing())
    }),
    Order::new(orders::QUERY_FDSETS, |_, _| {
        let one = |(fd, note): (i32, Option<String>)| object([("fd", fd.into())].into_iter().chain(note.map(|n| ("opaque", n.into()))));
        Ok(Json::List(sets::told().into_iter().map(|(n, all)| object([("fdset-id", n.into()), ("fds", Json::List(all.into_iter().map(one).collect()))])).collect()))
    }),
    Order::new(orders::GETFD, |_, a| {
        let (file, name) = (files::next().ok_or(NO_FILE)?, text(a, "fdname"));
        if name.starts_with(|c: char| c.is_ascii_digit()) {
            return Err("Parameter 'fdname' expects a name not starting with a digit".into());
        }
        files::name(name, file);
        Ok(nothing())
    }),
    Order::new(orders::CLOSEFD, |_, a| {
        let name = text(a, "fdname");
        files::take(name).map(|_| nothing()).ok_or_else(|| format!("File descriptor named '{name}' not found").into())
    }),
    Order::new(orders::QUERY_CHARDEV, |e, _| {
        let all = lock(&e.chars.0).clone();
        Ok(Json::List(all.iter().map(|c| object([("label", c.id.as_str().into()), ("filename", c.said().into()), ("frontend-open", c.is_busy().into())])).collect()))
    }),
    Order::new(orders::QUERY_CHARDEV_BACKENDS, |_, _| Ok(Json::List(KINDS.iter().map(|k| object([("name", (*k).into())])).collect()))),
    Order::new(orders::CHARDEV_REMOVE, |e, a| {
        e.chars.remove(text(a, "id"))?;
        Ok(nothing())
    }),
    Order::new(orders::CHARDEV_SEND_BREAK, |e, a| {
        let id = text(a, "id");
        e.chars.get(id).ok_or_else(|| format!("Chardev '{id}' not found"))?.send_break();
        Ok(nothing())
    }),
    Order::new(orders::RINGBUF_READ, |e, a| {
        let c = ring(e, a)?;
        // Whether it is a ring is said before the size.
        c.ring_read(0)?;
        let most = whole::<i64>(a, "size").filter(|n| *n > 0).ok_or("size must be greater than zero")?;
        let bytes = c.ring_read(usize::try_from(most).unwrap_or(usize::MAX))?;
        Ok(if text(a, "format") == "base64" { STANDARD.encode(bytes) } else { String::from_utf8_lossy(&bytes).into_owned() }.into())
    }),
    Order::new(orders::RINGBUF_WRITE, |e, a| {
        let c = ring(e, a)?;
        let data = text(a, "data");
        match text(a, "format") {
            "base64" => c.ring_write(&STANDARD.decode(data).map_err(|_| format!("Base64 data '{data}' is not valid"))?)?,
            _ => c.ring_write(data.as_bytes())?,
        }
        Ok(nothing())
    }),
];

/// Whether only addresses of one kind are wanted: `true` for the long ones.
fn only_family(v: &Values) -> Result<Option<bool>, String> {
    Ok(match (v.yes("ipv4")?, v.yes("ipv6")?) {
        (Some(true), Some(true)) | (None, None) => None,
        (Some(true), _) | (_, Some(false)) => Some(false),
        _ => Some(true),
    })
}

/// A cable of this computer, which passes every byte as it is, at the usual speed.
fn cable(path: &str) -> io::Result<Line> {
    // Without waiting for whoever is at the other end to be ready.
    let f = File::options().read(true).write(true).custom_flags((OFlags::NOCTTY | OFlags::NONBLOCK).bits() as i32).open(path)?;
    let mut t = rustix::termios::tcgetattr(&f)?;
    t.make_raw();
    t.control_modes |= ControlModes::CLOCAL | ControlModes::CREAD;
    t.set_speed(115_200)?;
    rustix::termios::tcsetattr(&f, OptionalActions::Now, &t)?;
    rustix::fs::fcntl_setfl(&f, rustix::fs::fcntl_getfl(&f)? - OFlags::NONBLOCK)?;
    let f: Arc<OwnedFd> = Arc::new(f.into());
    Ok(Line { from: Some(f.clone()), to: f, how: How::Waits })
}

/// Each thing that is sent goes alone to that place, and only what comes from there is read.
fn datagrams(host: &str, port: &str, own: Option<&str>, own_port: &str, family: Option<bool>) -> Result<Line, String> {
    let own_port: u16 = own_port.parse().map_err(|_| format!("'{own_port}' is no number of a port"))?;
    let mut last = String::new();
    for to in addresses(host, port, family, false)? {
        let own = own.unwrap_or(if to.is_ipv6() { "::" } else { "0.0.0.0" });
        match UdpSocket::bind((own, own_port)).and_then(|s| s.connect(to).map(|()| s)) {
            Ok(s) => {
                let s: Arc<OwnedFd> = Arc::new(s.into());
                return Ok(Line { from: Some(s.clone()), to: s, how: How::Socket });
            }
            Err(e) => last = format!("Failed to connect to '{host}:{port}': {}", plain(&e)),
        }
    }
    Err(last)
}

/// Our end of a new terminal, and the path of the other one, which does nothing with what goes by it.
fn terminal() -> io::Result<(Arc<OwnedFd>, String)> {
    let ours = rustix::pty::openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC)?;
    rustix::pty::grantpt(&ours)?;
    rustix::pty::unlockpt(&ours)?;
    let path = rustix::pty::ptsname(&ours, Vec::new())?.into_string().map_err(io::Error::other)?;
    // Once it was opened and closed, it is told from ours whether somebody has it.
    let theirs = File::options().read(true).write(true).custom_flags(OFlags::NOCTTY.bits() as i32).open(&path)?;
    let mut t = rustix::termios::tcgetattr(&theirs)?;
    t.make_raw();
    rustix::termios::tcsetattr(&theirs, OptionalActions::Now, &t)?;
    Ok((Arc::new(ours), path))
}

fn could_not(what: &str, path: &str, e: &io::Error) -> String {
    format!("Could not {what} '{path}': {}", plain(e))
}
fn to_file(path: &str, append: bool) -> Result<File, String> {
    File::options().write(true).create(true).append(append).truncate(!append).open(path).map_err(|e| could_not("open", path, &e))
}

/// Whoever waits for others there. `to`: the last port that may be tried.
fn hear(address: Option<&Address>, fd: Option<&str>, to: Option<u64>) -> Result<Listener, String> {
    Ok(match (address, fd) {
        (Some(Address::Unix(p)), _) => {
            let _ = std::fs::remove_file(p);
            Listener::Unix(UnixListener::bind(p).map_err(|e| format!("Failed to bind socket to {p}: {}", plain(&e)))?)
        }
        (Some(Address::Tcp { host, port, only }), _) => {
            let first: u16 = port.parse().map_err(|_| format!("address resolution failed for {host}:{port}: Servname not supported for ai_socktype"))?;
            let last = to.map_or(first, |t| t.min(u16::MAX.into()) as u16).max(first);
            let mut found = Err("no address".to_string());
            for port in first..=last {
                let all = addresses(host, &port.to_string(), *only, true)?;
                found = TcpListener::bind(&all[..]).map_err(|e| format!("Failed to bind socket: {}", plain(&e)));
                if found.is_ok() {
                    break;
                }
            }
            Listener::Tcp(found?)
        }
        (None, Some(fd)) => {
            let fd = given(fd)?;
            match rustix::net::getsockname(&fd).map(|a| a.address_family()) {
                Ok(AddressFamily::UNIX) => Listener::Unix(fd.into()),
                Ok(AddressFamily::INET | AddressFamily::INET6) => Listener::Tcp(fd.into()),
                _ => return Err("that file is not a socket that listens".into()),
            }
        }
        (None, None) => return Err("None or one of 'path', 'fd' or 'host' option required.".into()),
    })
}
/// The same, from the address that an order gives.
pub fn listen(address: &Object) -> Result<(Listener, Option<Also>), String> {
    let data = address.get("data").and_then(Json::object).ok_or("Parameter 'data' is missing")?;
    let family = |key: &str| yes(data, key);
    match text(address, "type") {
        "unix" => {
            if yes(data, "abstract") == Some(true) {
                return Err("abstract sockets are not there yet".into());
            }
            let path = text(data, "path").to_string();
            let l = hear(Some(&Address::Unix(path.clone())), None, None)?;
            Ok((l, Some(Also(path))))
        }
        "inet" => {
            if let Some(what) = ["keep-alive", "mptcp"].into_iter().find(|k| yes(data, k) == Some(true)) {
                return Err(format!("'{what}' is not there yet"));
            }
            let only = match (family("ipv4"), family("ipv6")) {
                (Some(true), Some(true)) | (None, None) => None,
                (Some(true), _) | (_, Some(false)) => Some(false),
                _ => Some(true),
            };
            let to = Address::Tcp { host: text(data, "host").into(), port: text(data, "port").into(), only };
            Ok((hear(Some(&to), None, whole(data, "to"))?, None))
        }
        "fd" => Ok((hear(None, Some(text(data, "str")), None)?, None)),
        other => Err(format!("an address of kind '{other}' is not there yet")),
    }
}

fn socket(v: &Values) -> Result<(String, Body), String> {
    let (path, host, port, fd) = (v.get("path"), v.get("host"), v.get("port"), v.get("fd"));
    if [path, host, fd].iter().flatten().count() > 1 {
        return Err("None or one of 'path', 'fd' or 'host' option required.".into());
    }
    if v.get("delay").is_some() && v.get("nodelay").is_some() {
        return Err("'delay' and 'nodelay' are mutually exclusive".into());
    }
    v.yes("telnet")?;
    for key in ["tn3270", "websocket"] {
        if v.yes(key)? == Some(true) {
            return Err(format!("{key} is not there yet"));
        }
    }
    for key in ["tls-creds", "tls-authz"] {
        if v.get(key).is_some() {
            return Err(format!("{key} is not there yet"));
        }
    }
    if v.yes("abstract")? == Some(true) {
        return Err("abstract sockets are not there yet".into());
    }
    let quick = v.yes("delay")? == Some(false) || v.yes("nodelay")? == Some(true);
    let server = v.yes("server")? == Some(true);
    let wait = v.yes("wait")?;
    if !server && wait.is_some() {
        return Err("'wait' option is incompatible with socket in client connect mode".into());
    }
    let again = match (number(v, "reconnect")?, number(v, "reconnect-ms")?) {
        (Some(_), Some(_)) => return Err("'reconnect' and 'reconnect-ms' are mutually exclusive".into()),
        (Some(s), None) => Duration::from_secs(s),
        (None, ms) => Duration::from_millis(ms.unwrap_or(0)),
    };
    if server && !again.is_zero() {
        return Err("'reconnect' option is incompatible with socket in server listen mode".into());
    }
    let mut end = if server { ",server=on" } else { "" }.to_string();
    let address = match (path, host, fd) {
        (Some(p), ..) => Some(Address::Unix(p.to_string())),
        (_, Some(h), _) => {
            let port = port.ok_or("chardev: socket: no port given")?.to_string();
            let only = only_family(v)?;
            Some(Address::Tcp { host: h.to_string(), port, only })
        }
        _ => None,
    };
    let (source, first);
    if server {
        let listener = hear(address.as_ref(), fd, number(v, "to")?)?;
        let name = match &listener {
            Listener::Unix(_) => format!("unix:{}", path.unwrap_or_default()),
            Listener::Tcp(l) => format!("tcp:{}", l.local_addr().map(|a| a.to_string()).unwrap_or_default()),
        };
        source = Source::Server(listener, quick);
        first = if wait != Some(false) {
            tell!("info: QEMU waiting for connection on: disconnected:{name}{end}");
            source.next()
        } else {
            None
        };
        end.insert_str(0, &name);
    } else if let Some(address) = address {
        end.insert_str(0, &address.said());
        first = match address.call(quick) {
            Ok(l) => Some(l),
            Err(_) if !again.is_zero() => None,
            Err(e) => return Err(format!("Failed to connect to '{}': {}", address.place(), plain(&e))),
        };
        source = if again.is_zero() { Source::None } else { Source::Client(address, again, quick) };
    } else {
        let fd = fd.ok_or("None or one of 'path', 'fd' or 'host' option required.")?;
        end.insert_str(0, "fd:");
        first = Some(Line::socket(given(fd)?));
        source = Source::None;
    }
    Ok((end, Body::Lines { now: Mutex::new(first), source }))
}

pub fn plain(e: &io::Error) -> String {
    let e = e.to_string();
    e.split(" (os error").next().unwrap_or(&e).to_string()
}

pub fn addresses(host: &str, port: &str, only: Option<bool>, server: bool) -> Result<Vec<std::net::SocketAddr>, String> {
    let bad = |e: &str| format!("address resolution failed for {host}:{port}: {e}");
    let n: u16 = port.parse().map_err(|_| bad("Servname not supported for ai_socktype"))?;
    // Without a name a server hears everybody.
    let host = match host {
        "" if server => "0.0.0.0",
        "" => "localhost",
        h => h.trim_start_matches('[').trim_end_matches(']'),
    };
    let all: Vec<_> = (host, n).to_socket_addrs().map_err(|e| bad(&plain(&e)))?.filter(|a| only.is_none_or(|six| a.is_ipv6() == six)).collect();
    if all.is_empty() { Err(bad("Name or service not known")) } else { Ok(all) }
}

/// A file that whoever started the program left open for it, or that has come since.
pub fn given(text: &str) -> Result<OwnedFd, String> {
    // One that came by the channel of whoever asks this now has a name, which does not begin with a digit.
    if let Some(f) = files::take(text) {
        return Ok(f.into());
    }
    let n: i32 = text.parse().map_err(|_| format!("File descriptor named '{text}' has not been found"))?;
    // Asked of the system as if it were of another program: it says whether it is there, and nobody can close it under us.
    let me = rustix::process::pidfd_open(rustix::process::getpid(), PidfdFlags::empty());
    me.and_then(|me| rustix::process::pidfd_getfd(me, n, PidfdGetfdFlags::empty())).map_err(|e| format!("The file descriptor {n} cannot be used: {}", plain(&e.into())))
}

impl Address {
    fn said(&self) -> String {
        match self {
            Address::Unix(p) => format!("unix:{p}"),
            Address::Tcp { .. } => format!("tcp:{}", self.place()),
        }
    }
    fn place(&self) -> String {
        match self {
            Address::Unix(p) => p.clone(),
            Address::Tcp { host, port, .. } => format!("{host}:{port}"),
        }
    }
    fn call(&self, quick: bool) -> io::Result<Line> {
        match self {
            Address::Unix(p) => UnixStream::connect(p).map(|s| Line::socket(s.into())),
            Address::Tcp { host, port, only } => {
                let s = TcpStream::connect(&addresses(host, port, *only, false).map_err(io::Error::other)?[..])?;
                s.set_nodelay(quick)?;
                Ok(Line::socket(s.into()))
            }
        }
    }
}

impl Line {
    fn socket(fd: OwnedFd) -> Line {
        let fd = Arc::new(fd);
        Line { from: Some(fd.clone()), to: fd, how: How::Socket }
    }
}

impl Source {
    fn next(&self) -> Option<Line> {
        loop {
            let got = match self {
                Source::None => return None,
                Source::Server(Listener::Unix(l), _) => l.accept().map(|(s, _)| Line::socket(s.into())),
                Source::Server(Listener::Tcp(l), quick) => l.accept().and_then(|(s, _)| s.set_nodelay(*quick).map(|()| Line::socket(s.into()))),
                Source::Client(address, after, quick) => {
                    std::thread::sleep(*after);
                    address.call(*quick)
                }
                Source::Terminal(ours) => {
                    let mut look = [PollFd::new(ours, PollFlags::empty())];
                    match rustix::event::poll(&mut look, Some(&Timespec { tv_sec: 0, tv_nsec: 0 })) {
                        Ok(_) if !look[0].revents().contains(PollFlags::HUP) => return Some(Line { from: Some(ours.clone()), to: ours.clone(), how: How::Waits }),
                        // Nobody has opened it, and nothing tells when somebody does.
                        _ => Err(io::ErrorKind::NotConnected.into()),
                    }
                }
            };
            match got {
                Ok(l) => return Some(l),
                // Too many files open, or one that went before it was attended: the next one may be better.
                Err(_) => std::thread::sleep(Duration::from_millis(100)),
            }
        }
    }
}

/// Between a device and what is read for it.
struct Wire {
    asked: Mutex<Asked>,
    bell: Condvar,
    back: Back,
}
#[derive(Default)]
struct Asked {
    listens: Option<(Token, usize)>,
    /// What came and nobody listened to any more.
    left: VecDeque<u8>,
    left_break: bool,
}

impl Asked {
    /// What there is for whoever listens.
    fn answer(&mut self) -> Option<(Token, Answer)> {
        let (token, most) = self.listens?;
        let what = if self.left_break {
            self.left_break = false;
            Answer::Break
        } else if !self.left.is_empty() {
            let n = most.min(self.left.len()).min(32);
            Answer::Letters(Letters::of(&self.left.drain(..n).collect::<Vec<u8>>()))
        } else {
            return None;
        };
        self.listens = None;
        Some((token, what))
    }
}

impl Wire {
    fn give(&self, bytes: Vec<u8>, is_break: bool) {
        let mut a = lock(&self.asked);
        a.left.extend(bytes);
        a.left_break |= is_break;
        let answer = a.answer();
        drop(a);
        if let Some((token, what)) = answer {
            self.back.answer(token, what);
        }
    }
    /// Reads until it closes, and never before somebody listens: whoever writes there waits then.
    fn bring(&self, mut from: Way) {
        // What does not fit of a datagram is lost, and of the rest no more is taken than can be given.
        let datagrams = from.file.as_ref().is_some_and(|f| is_datagrams(f));
        let mut bytes = vec![0; if datagrams { 1 << 16 } else { 32 }];
        loop {
            let most = {
                let mut a = lock(&self.asked);
                loop {
                    match a.listens {
                        Some((_, most)) if a.left.is_empty() => break if datagrams { bytes.len() } else { most.clamp(1, bytes.len()) },
                        _ => a = self.bell.wait(a).unwrap_or_else(|e| e.into_inner()),
                    }
                }
            };
            match from.read(&mut bytes[..most]) {
                Ok(0) => return,
                Ok(n) => self.give(bytes[..n].to_vec(), std::mem::take(&mut from.broke)),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {
                    if std::mem::take(&mut from.broke) {
                        self.give(Vec::new(), true);
                    }
                }
                Err(_) => return,
            }
        }
    }
}

/// How many wait to be written, when nobody reads at the other end.
const SLOW: usize = 16;

struct End {
    char: Arc<Char>,
    wire: Arc<Wire>,
    /// Whoever writes what could not be written at once.
    slow: Option<SyncSender<(Token, Letters, usize)>>,
}

impl End {
    fn send(&mut self, token: Token, letters: Letters) -> Option<Answer> {
        if let Some(log) = &self.char.log {
            let _ = lock(log).write_all(letters.as_slice());
        }
        let Body::Lines { now, .. } = &self.char.body else {
            if let Body::Ring(_) = self.char.body {
                let _ = self.char.ring_write(letters.as_slice());
            }
            return Some(Answer::Done);
        };
        // With nobody there they are lost, as in a cable that goes nowhere.
        let Some(line) = lock(now).clone() else { return Some(Answer::Done) };
        let done = match line.how {
            // Those before go first.
            _ if self.slow.is_some() => 0,
            How::Socket => match rustix::net::send(&line.to, letters.as_slice(), SendFlags::DONTWAIT | SendFlags::NOSIGNAL) {
                Ok(n) => n,
                Err(rustix::io::Errno::AGAIN | rustix::io::Errno::INTR) => 0,
                // Whoever reads it finds that it has closed.
                Err(_) => return Some(Answer::Done),
            },
            How::File => {
                let _ = Way::plain(Some(line.to)).write_all(letters.as_slice());
                return Some(Answer::Done);
            }
            How::Waits => 0,
        };
        if done == letters.len() {
            return Some(Answer::Done);
        }
        let (char, back) = (self.char.clone(), self.wire.back.clone());
        let slow = self.slow.get_or_insert_with(|| {
            let (to, all) = sync_channel::<(Token, Letters, usize)>(SLOW);
            std::thread::spawn(move || {
                for (token, letters, from) in all {
                    let Body::Lines { now, .. } = &char.body else { return };
                    let line = lock(now).clone();
                    if let Some(l) = line {
                        let _ = Way::plain(Some(l.to)).write_all(&letters.as_slice()[from..]);
                    }
                    back.answer(token, Answer::Done);
                }
            });
            to
        });
        // A device waits for each one, but it may be reset meanwhile, and again. Then what does not fit is lost, and nothing grows.
        slow.try_send((token, letters, done)).err().map(|_| Answer::Done)
    }
}

impl Outside for End {
    fn ask(&mut self, token: Token, what: Request) -> Option<Answer> {
        match what {
            Request::Send(letters) => self.send(token, letters),
            Request::Listen { most } => {
                let mut a = lock(&self.wire.asked);
                a.listens = Some((token, most.into()));
                let answer = a.answer();
                drop(a);
                self.wire.bell.notify_all();
                answer.map(|(_, what)| what)
            }
            what if !what.is_work() => None,
            _ => Some(Answer::Failed),
        }
    }
    fn forget(&mut self, token: Token) {
        let mut a = lock(&self.wire.asked);
        if a.listens.is_some_and(|(t, _)| t == token) {
            a.listens = None;
        }
    }
}

/// What the short form of a character device says in the long one: `unix:PATH,server=on`, `tcp:HOST:PORT`, `file:PATH`, `stdio`...
pub fn short(text: &str) -> Result<Values, String> {
    let of = |kind: &str, more: &[(&str, &str)]| Values([("backend", kind)].iter().chain(more).map(|(k, v)| (k.to_string(), v.to_string())).collect());
    let bad = || format!("'{text}' is not a valid char driver");
    let with = |mut v: Values, rest: &str, first: Option<&str>| {
        v.0.extend(Values::of(rest, first).0);
        v
    };
    if matches!(text, "null" | "pty" | "msmouse" | "wctablet" | "braille" | "testdev" | "stdio" | "vc") {
        return Ok(of(text, &[]));
    }
    let place = |t: &str| t.split_once(':').filter(|(h, p)| h.len() <= 64 && !p.is_empty() && p.len() <= 32).map(|(h, p)| (h.to_string(), p.to_string()));
    let (kind, rest) = match text.split_once(':') {
        Some(k) => k,
        None if text.starts_with("/dev/parport") => return Ok(of("parallel", &[("path", text)])),
        None if text.starts_with("/dev/") => return Ok(of("serial", &[("path", text)])),
        None => return Err(bad()),
    };
    match kind {
        "file" | "pipe" | "pty" => Ok(of(kind, &[("path", rest)])),
        "unix" => Ok(with(of("socket", &[]), rest, Some("path"))),
        "tcp" | "telnet" | "tn3270" | "websocket" => {
            let (at, more) = rest.split_once(',').unwrap_or((rest, ""));
            let (host, port) = place(at).ok_or_else(bad)?;
            let mut v = with(of("socket", &[("host", &host), ("port", &port)]), more, None);
            if kind != "tcp" {
                v.0.push((kind.into(), "on".into()));
            }
            Ok(v)
        }
        "udp" => {
            let (to, own) = rest.split_once('@').map_or((rest, None), |(a, b)| (a, Some(b)));
            let (host, port) = place(to).ok_or_else(bad)?;
            let mut v = of("udp", &[("host", &host), ("port", &port)]);
            if let Some(own) = own {
                let (host, port) = place(own).ok_or_else(bad)?;
                v.0.extend([("localaddr".into(), host), ("localport".into(), port)]);
            }
            Ok(v)
        }
        "vc" => Ok(of("vc", &[])),
        "mon" => Err("mon: isn't supported in this context".into()),
        _ => Err(bad()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxhive_engine_base::{Machine, Memory, Setup, Space};
    use oxhive_engine_chips::serial::Serial;

    fn long(text: &str) -> String {
        short(text).map(|v| v.0.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(",")).unwrap_or_else(|e| e)
    }

    #[test]
    fn the_short_form_and_the_long_one() {
        for (text, wanted) in [
            ("null", "backend=null"),
            ("unix:/a,,b,server=on,nowait", "backend=socket,path=/a,b,server=on,wait=off"),
            ("tcp::4444,server=on", "backend=socket,host=,port=4444,server=on"),
            ("telnet:h:1", "backend=socket,host=h,port=1,telnet=on"),
            ("udp:h:1@:2", "backend=udp,host=h,port=1,localaddr=,localport=2"),
            ("file:/x:y", "backend=file,path=/x:y"),
            ("/dev/ttyS0", "backend=serial,path=/dev/ttyS0"),
            ("tcp:h", "'tcp:h' is not a valid char driver"),
            ("what", "'what' is not a valid char driver"),
        ] {
            assert_eq!(long(text), wanted, "{text}");
        }
    }
    fn open(text: &str) -> Result<Char, String> {
        Char::open("c", &Values::of(text, Some("backend")))
    }

    #[test]
    fn faults_are_said() {
        for (text, wanted) in [
            ("x", "'x' is not a valid char driver name"),
            ("null,x=1", "Invalid parameter 'x'"),
            ("ringbuf,size=3", "size of ringbuf chardev must be power of two"),
            ("file", "chardev: file: no filename given"),
            ("socket", "None or one of 'path', 'fd' or 'host' option required."),
            ("socket,host=a", "chardev: socket: no port given"),
            ("socket,path=a,host=b,port=1", "None or one of 'path', 'fd' or 'host' option required."),
        ] {
            assert_eq!(open(text).err().as_deref(), Some(wanted), "{text}");
        }
    }

    #[test]
    fn a_ring_keeps_the_last() {
        let c = open("ringbuf,size=4").unwrap();
        c.ring_write(b"abcdef").unwrap();
        c.ring_write(b"g").unwrap();
        assert_eq!((c.ring_read(2).unwrap(), c.ring_read(9).unwrap()), (b"de".to_vec(), b"fg".to_vec()));
        assert!(open("null").unwrap().ring_read(1).is_err());
    }

    /// A machine with a serial port, whose cable goes to `text`.
    fn port(text: &str) -> (Arc<Machine>, Arc<Char>) {
        let m = Machine::new(Setup { memory: Memory::new(vec![]).unwrap(), held: true, nobody_in_ports: 0xff, nobody: 0 });
        let slot = m.add("serial0", oxhive_engine_base::Made::of::<Serial>(Default::default()).unwrap()).unwrap();
        m.place(&slot, 0, Some((Space::PORTS, 0x3f8)));
        let c = Arc::new(open(text).unwrap());
        m.set_outside(&slot, |back| c.clone().outside(back));
        m.reset_all(oxhive_engine_base::Reset::On);
        (m, c)
    }

    #[test]
    fn letters_go_and_come_by_a_socket_also_after_it_was_closed() {
        let at = tempfile::tempdir().unwrap();
        let path = at.path().join("s");
        let (m, c) = port(&format!("socket,path={},server=on,wait=off", path.display()));
        let mut door = m.door();
        let mut one = [0];
        for round in 0..2 {
            let mut s = UnixStream::connect(&path).unwrap();
            s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
            s.write_all(b"in").unwrap();
            for wanted in b"in" {
                for _ in 0..2000 {
                    door.read(Space::PORTS, 0x3fd, &mut one);
                    if one[0] & 1 == 1 {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                door.read(Space::PORTS, 0x3f8, &mut one);
                assert_eq!(one[0], *wanted, "round {round}");
            }
            assert_eq!(c.said(), format!("unix:{},server=on", path.display()));
            door.write(Space::PORTS, 0x3f8, b"o");
            s.read_exact(&mut one).unwrap();
            assert_eq!(&one, b"o");
            drop(s);
            for _ in 0..2000 {
                if c.said().starts_with("disconnected:") {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(c.said().starts_with("disconnected:"));
        }
    }

    /// Rules 13 and 20 of what ours must not do: a guest that sends and resets without rest, to somebody who does not read.
    #[test]
    fn what_waits_for_whoever_does_not_read_has_an_end() {
        let at = tempfile::tempdir().unwrap();
        let path = at.path().join("s");
        let (m, c) = port(&format!("socket,path={},server=on,wait=off", path.display()));
        let mut s = UnixStream::connect(&path).unwrap();
        while c.said().starts_with("disconnected:") {
            std::thread::sleep(Duration::from_millis(5));
        }
        let mut door = m.door();
        // Until the port says that it could not send, and it stays so.
        let mut sent = 0;
        let full = |door: &mut oxhive_engine_base::Door| {
            let mut one = [0];
            for _ in 0..200 {
                door.read(Space::PORTS, 0x3fd, &mut one);
                if one[0] & 0x20 != 0 {
                    return false;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            true
        };
        while !full(&mut door) {
            door.write(Space::PORTS, 0x3f8, b"o");
            sent += 1;
            assert!(sent < 1 << 20, "it never fills");
        }
        for _ in 0..500 {
            m.reset_all(oxhive_engine_base::Reset::On);
            door.write(Space::PORTS, 0x3f8, b"x");
        }
        s.set_read_timeout(Some(Duration::from_millis(500))).unwrap();
        let mut got = Vec::new();
        let _ = s.read_to_end(&mut got);
        let late = got.iter().filter(|b| **b == b'x').count();
        assert!(late <= SLOW + 1, "{late} waited");
        assert!(got.len() >= sent, "{} of {sent}", got.len());
    }
    /// Rule 21: nothing to write is done, also after one that had to wait.
    #[test]
    fn writing_nothing_is_no_fault() {
        let (ours, _theirs) = UnixStream::pair().unwrap();
        ours.set_nonblocking(true).unwrap();
        let mut way = Way::plain(Some(Arc::new(ours.into())));
        while way.write(&[0; 4096]).is_ok() {}
        assert_eq!(way.write(&[0; 4096]).unwrap_err().kind(), io::ErrorKind::WouldBlock);
        assert_eq!(way.write(b"").unwrap(), 0);
        way.write_all(b"").unwrap();
    }

    /// Reads what comes to the port until all of it is there.
    fn comes(m: &Arc<Machine>, wanted: &[u8]) {
        let (mut door, mut one, mut got) = (m.door(), [0], Vec::new());
        for _ in 0..4000 {
            door.read(Space::PORTS, 0x3fd, &mut one);
            if one[0] & 1 == 0 {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
            door.read(Space::PORTS, 0x3f8, &mut one);
            got.push(one[0]);
            if got.len() == wanted.len() {
                break;
            }
        }
        assert_eq!(got, wanted);
    }

    #[test]
    fn letters_go_and_come_by_a_terminal() {
        let (m, c) = port("pty");
        let path = c.terminal().unwrap().to_string();
        // With nobody there they are lost, and nobody waits.
        m.door().write(Space::PORTS, 0x3f8, b"l");
        for _ in 0..2 {
            let mut t = File::options().read(true).write(true).open(&path).unwrap();
            t.write_all(b"in").unwrap();
            comes(&m, b"in");
            assert_eq!(c.said(), format!("pty:{path}"));
            m.door().write(Space::PORTS, 0x3f8, b"o");
            let mut one = [0];
            t.read_exact(&mut one).unwrap();
            assert_eq!(&one, b"o");
            drop(t);
            for _ in 0..2000 {
                if c.said().starts_with("disconnected:") {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(c.said().starts_with("disconnected:"));
        }
    }

    #[test]
    fn letters_go_and_come_by_two_pipes() {
        let at = tempfile::tempdir().unwrap();
        let path = at.path().join("p").display().to_string();
        for end in ["in", "out"] {
            assert!(std::process::Command::new("mkfifo").arg(format!("{path}.{end}")).status().unwrap().success());
        }
        let (m, _c) = port(&format!("pipe,path={path}"));
        std::fs::write(format!("{path}.in"), "a").unwrap();
        comes(&m, b"a");
        let mut out = File::open(format!("{path}.out")).unwrap();
        m.door().write(Space::PORTS, 0x3f8, b"o");
        let mut one = [0];
        out.read_exact(&mut one).unwrap();
        assert_eq!(&one, b"o");
        assert!(open(&format!("pipe,path={path}.x")).is_err());
    }

    #[test]
    fn letters_go_and_come_in_datagrams() {
        let there = UdpSocket::bind("127.0.0.1:0").unwrap();
        there.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        let (m, _c) = port(&format!("udp,host=127.0.0.1,port={}", there.local_addr().unwrap().port()));
        m.door().write(Space::PORTS, 0x3f8, b"o");
        let mut bytes = [0; 9];
        let (n, who) = there.recv_from(&mut bytes).unwrap();
        assert_eq!(&bytes[..n], b"o");
        // An empty one ends nothing, and one that is longer than what the device takes at once is not cut.
        let long: Vec<u8> = (0..100).collect();
        for one in [&b""[..], &long, b"z"] {
            there.send_to(one, who).unwrap();
        }
        comes(&m, &[&long[..], b"z"].concat());
        assert!(open("udp,host=127.0.0.1").is_err());
    }

    #[test]
    fn telnet_is_taken_out_of_what_comes() {
        let mut t = Telnet::default();
        let mut breaks = 0;
        let mut got = Vec::new();
        for b in [b"a\xff\xfb\x01b\xff\xffc\xff\xf3d\xff\xfa\x18\xff\xff\x01\xff\xf0e\xff\xf1f".as_slice()].concat() {
            let (one, broke) = t.take(b);
            got.extend(one);
            breaks += u32::from(broke);
        }
        assert_eq!((&got[..], breaks), (&b"ab\xffcdef"[..], 1));
        let (m, c) = port("socket,host=127.0.0.1,port=0,server=on,wait=off,telnet=on");
        let place = c.said().strip_prefix("disconnected:telnet:").and_then(|t| t.strip_suffix(",server=on")).unwrap().to_string();
        let mut s = TcpStream::connect(place).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        let mut hello = [0; 12];
        s.read_exact(&mut hello).unwrap();
        assert_eq!(hello, HELLO);
        s.write_all(b"\xff\xfd\x01x\xff\xfd\x03y").unwrap();
        comes(&m, b"xy");
    }

    /// A terminal is also a cable for this.
    #[test]
    fn letters_go_and_come_by_a_cable() {
        let at = tempfile::tempdir().unwrap();
        let path = at.path().join("t").display().to_string();
        let ours = open(&format!("pty,path={path}")).unwrap();
        let (m, _c) = port(&format!("serial,path={path}"));
        let (to, heard) = std::sync::mpsc::channel();
        let ours = Arc::new(ours);
        let other = ours.clone();
        std::thread::spawn(move || {
            other.each(|mut from, mut out| {
                let mut one = [0];
                while from.read(&mut one).is_ok_and(|n| n > 0) {
                    let _ = to.send(one[0]);
                    let _ = out.write_all(&[one[0] + 1]);
                }
            });
        });
        m.door().write(Space::PORTS, 0x3f8, b"\r");
        assert_eq!(heard.recv_timeout(Duration::from_secs(20)), Ok(b'\r'));
        comes(&m, b"\x0e");
        assert!(open("tty,path=/dev/null").is_err());
    }

    #[test]
    fn plain_streams_one_after_another() {
        let at = tempfile::tempdir().unwrap();
        let path = at.path().join("s").display().to_string();
        let come = |next: &mut dyn FnMut() -> io::Result<UnixStream>| {
            let end = std::time::Instant::now() + Duration::from_secs(20);
            loop {
                match next() {
                    Ok(s) => return s,
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock && std::time::Instant::now() < end => {}
                    Err(e) => panic!("{e}"),
                }
            }
        };
        let same = |mut a: &UnixStream, mut b: &UnixStream| {
            a.write_all(b"x").unwrap();
            let mut one = [0];
            b.read_exact(&mut one).unwrap();
            assert_eq!(&one, b"x");
        };
        // It listens. With nobody there it is said soon.
        let c = Arc::new(open(&format!("socket,path={path},server=on,wait=off")).unwrap());
        let mut next = c.clone().streams().unwrap();
        assert_eq!(next().unwrap_err().kind(), io::ErrorKind::WouldBlock);
        assert!(c.clone().streams().err().unwrap().contains("already in use"));
        for _ in 0..3 {
            let theirs = UnixStream::connect(&path).unwrap();
            let ours = come(&mut next);
            same(&theirs, &ours);
            ours.shutdown(std::net::Shutdown::Both).unwrap();
        }
        // It calls, and again when the other one has gone.
        let path = at.path().join("t").display().to_string();
        let there = UnixListener::bind(&path).unwrap();
        let c = Arc::new(open(&format!("socket,path={path},reconnect-ms=1")).unwrap());
        let mut next = c.streams().unwrap();
        for _ in 0..3 {
            let ours = come(&mut next);
            same(&ours, &there.accept().unwrap().0);
        }
        // Only once, if nothing says that it calls again.
        let c = Arc::new(open(&format!("socket,path={path}")).unwrap());
        let mut next = c.streams().unwrap();
        next().unwrap();
        while next().unwrap_err().kind() == io::ErrorKind::WouldBlock {}
        for (text, why) in [
            ("null".to_string(), "it is not a socket"),
            ("socket,host=127.0.0.1,port=0,server=on,wait=off".into(), "unix socket"),
            (format!("socket,path={path}.a,server=on,wait=off,logfile={path}.log"), "log"),
            (format!("socket,path={path}.b,server=on,wait=off,telnet=on"), "telnet"),
        ] {
            let c = Arc::new(open(&text).unwrap());
            assert!(c.clone().streams().err().unwrap().contains(why), "{text}");
            assert!(!c.is_busy(), "it is left for another");
        }
    }

    #[test]
    fn letters_go_to_a_file() {
        let at = tempfile::tempdir().unwrap();
        let path = at.path().join("f");
        let (m, _c) = port(&format!("file,path={},logfile={}", path.display(), at.path().join("l").display()));
        m.door().write(Space::PORTS, 0x3f8, b"x");
        assert_eq!((std::fs::read(&path).unwrap(), std::fs::read(at.path().join("l")).unwrap()), (b"x".to_vec(), b"x".to_vec()));
    }
}
