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
use crate::engine::Engine;
use crate::line::Values;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use oxhive_engine_base::{Answer, Back, Letters, Outside, Request, Token};
use oxhive_engine_talk::json::Json;
use oxhive_engine_talk::qmp::{Fault, Kind, Member, Order, may, must};
use rustix::net::{AddressFamily, SendFlags};
use rustix::process::{PidfdFlags, PidfdGetfdFlags};
use rustix::termios::{InputModes, LocalModes, OptionalActions, OutputModes, Termios};
use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream, ToSocketAddrs};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The kinds that there are.
pub const KINDS: &[&str] = &["file", "memory", "null", "ringbuf", "socket", "stdio"];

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
pub struct Way(Option<Arc<OwnedFd>>);
impl Read for Way {
    fn read(&mut self, to: &mut [u8]) -> io::Result<usize> {
        self.0.as_ref().map_or(Ok(0), |f| Ok(rustix::io::read(f, to)?))
    }
}
impl Write for Way {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.as_ref().map_or(Ok(bytes.len()), |f| Ok(rustix::io::write(f, bytes)?))
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

enum Listener {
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
}

/// Memory that keeps the last that was written, for whoever asks for it.
struct Ring {
    all: VecDeque<u8>,
    most: usize,
}

enum Body {
    Nobody,
    Ring(Mutex<Ring>),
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
}

fn number(v: &Values, key: &str) -> Result<Option<u64>, String> {
    v.get(key).map(|t| oxhive_engine_talk::keys::whole(t).and_then(|n| n.try_into().ok()).ok_or_else(|| format!("Parameter '{key}' expects a number"))).transpose()
}

impl Char {
    /// As in `-chardev`: its values, with its kind in `backend`. A server that waits does it here.
    pub fn open(id: &str, v: &Values) -> Result<Char, String> {
        let kind = v.get("backend").ok_or_else(|| format!("chardev: \"{id}\" missing backend"))?;
        const LOG: [&str; 4] = ["id", "backend", "logfile", "logappend"];
        let only = |more: &[&str]| v.only(&[&LOG[..], more].concat());
        let log = match v.get("logfile") {
            None => None,
            Some(path) => Some(Mutex::new(to_file(path, v.yes("logappend")? == Some(true))?)),
        };
        let mut name = kind.to_string();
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
                let to = to_file(path, v.yes("append")? == Some(true))?;
                // One with another kind of file at that name may wait.
                let how = if to.metadata().is_ok_and(|m| m.is_file()) { How::File } else { How::Waits };
                let from = v.get("input-path").map(|p| File::open(p).map_err(|e| could_not("open", p, &e))).transpose()?;
                one(Line { from: from.map(|f| Arc::new(f.into())), to: Arc::new(to.into()), how })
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
            "udp" | "pty" | "pipe" | "serial" | "parallel" | "vc" | "mux" | "hub" | "msmouse" | "testdev" | "braille" | "wctablet" | "spicevmc" | "spiceport" | "dbus" | "qemu-vdagent" => {
                return Err(format!("{kind}: that kind of character device is not there yet"));
            }
            _ => return Err(format!("'{kind}' is not a valid char driver name")),
        };
        Ok(Char { id: id.to_string(), name, body, log, busy: AtomicBool::new(false), device: Mutex::new(None) })
    }

    /// For one user only.
    pub fn take(&self) -> Result<(), String> {
        if self.busy.swap(true, SeqCst) { Err(format!("chardev '{}' is already in use", self.id)) } else { Ok(()) }
    }
    pub fn is_busy(&self) -> bool {
        self.busy.load(SeqCst)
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
        *lock(now) = Some(line.clone());
        Some(line)
    }
    /// Calls it with the two ways of each one that comes, one after another, and ends when nobody else will. For a thread of its own.
    pub fn each(&self, mut serve: impl FnMut(Way, Way)) {
        let first = match &self.body {
            Body::Lines { now, .. } => lock(now).clone(),
            _ => return,
        };
        let mut line = first.or_else(|| self.next());
        while let Some(l) = line {
            serve(Way(l.from), Way(Some(l.to)));
            line = self.next();
        }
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
pub struct Chars(Mutex<Vec<Arc<Char>>>);

impl Chars {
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
        let c = self.add(Char::open(&format!("compat_{name}{n}"), &short(text)?)?)?;
        c.take()?;
        Ok(c)
    }
    pub fn get(&self, id: &str) -> Option<Arc<Char>> {
        lock(&self.0).iter().find(|c| c.id == id).cloned()
    }
    fn remove(&self, id: &str) -> Result<(), String> {
        let mut all = lock(&self.0);
        let at = all.iter().position(|c| c.id == id).ok_or_else(|| format!("Chardev '{id}' not found"))?;
        if all[at].is_busy() {
            return Err(format!("Chardev '{id}' is busy"));
        }
        all.remove(at);
        Ok(())
    }
}

fn text<'a>(all: &'a Json, name: &str) -> &'a str {
    all.get(name).and_then(Json::text).unwrap_or_default()
}
fn nothing() -> Result<Json, Fault> {
    Ok(Json::Object(Vec::new()))
}
fn ring(e: &Engine, a: &Json) -> Result<Arc<Char>, String> {
    let id = text(a, "device");
    e.chars.get(id).ok_or_else(|| format!("Device '{id}' not found"))
}
const ID: &[Member] = &[must("id", Kind::Text)];
const DEVICE: Member = must("device", Kind::Text);
const FORMAT: Member = may("format", Kind::Word(&["utf8", "base64"]));
const INFO: &[Member] = &[must("label", Kind::Text), must("filename", Kind::Text), must("frontend-open", Kind::Yes)];

pub const ORDERS: &[Order<Engine>] = &[
    Order::new("query-chardev", &[], Kind::List(&Kind::Object(INFO)), |e: &Engine, _| {
        let all = lock(&e.chars.0).clone();
        Ok(Json::List(all.iter().map(|c| Json::object([("label", c.id.as_str().into()), ("filename", c.said().as_str().into()), ("frontend-open", c.is_busy().into())])).collect()))
    })
    .early(),
    Order::new("query-chardev-backends", &[], Kind::List(&Kind::Object(&[must("name", Kind::Text)])), |_, _| Ok(Json::List(KINDS.iter().map(|k| Json::object([("name", (*k).into())])).collect()))).early(),
    Order::new("chardev-remove", ID, Kind::NOTHING, |e: &Engine, a: &Json| {
        e.chars.remove(text(a, "id"))?;
        nothing()
    })
    .early(),
    Order::new("chardev-send-break", ID, Kind::NOTHING, |e: &Engine, a: &Json| {
        let id = text(a, "id");
        e.chars.get(id).ok_or_else(|| format!("Chardev '{id}' not found"))?.send_break();
        nothing()
    })
    .early(),
    Order::new("ringbuf-read", &[DEVICE, must("size", Kind::Int), FORMAT], Kind::Text, |e: &Engine, a: &Json| {
        let c = ring(e, a)?;
        // Whether it is a ring is said before the size.
        c.ring_read(0)?;
        let most = match a.get("size") {
            Some(Json::Int(n)) if *n > 0 => usize::try_from(*n).unwrap_or(usize::MAX),
            _ => return Err("size must be greater than zero".into()),
        };
        let bytes = c.ring_read(most)?;
        Ok(if text(a, "format") == "base64" { STANDARD.encode(bytes) } else { String::from_utf8_lossy(&bytes).into_owned() }.into())
    }),
    Order::new("ringbuf-write", &[DEVICE, must("data", Kind::Text), FORMAT], Kind::NOTHING, |e: &Engine, a: &Json| {
        let c = ring(e, a)?;
        let data = text(a, "data");
        match text(a, "format") {
            "base64" => c.ring_write(&STANDARD.decode(data).map_err(|_| format!("Base64 data '{data}' is not valid"))?)?,
            _ => c.ring_write(data.as_bytes())?,
        }
        nothing()
    }),
];

fn could_not(what: &str, path: &str, e: &io::Error) -> String {
    format!("Could not {what} '{path}': {}", plain(e))
}
fn to_file(path: &str, append: bool) -> Result<File, String> {
    File::options().write(true).create(true).append(append).truncate(!append).open(path).map_err(|e| could_not("open", path, &e))
}

fn socket(v: &Values) -> Result<(String, Body), String> {
    let (path, host, port, fd) = (v.get("path"), v.get("host"), v.get("port"), v.get("fd"));
    if [path, host, fd].iter().flatten().count() > 1 {
        return Err("None or one of 'path', 'fd' or 'host' option required.".into());
    }
    if v.get("delay").is_some() && v.get("nodelay").is_some() {
        return Err("'delay' and 'nodelay' are mutually exclusive".into());
    }
    for key in ["telnet", "tn3270", "websocket"] {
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
            let only = match (v.yes("ipv4")?, v.yes("ipv6")?) {
                (Some(true), Some(true)) | (None, None) => None,
                (Some(true), _) | (_, Some(false)) => Some(false),
                _ => Some(true),
            };
            Some(Address::Tcp { host: h.to_string(), port, only })
        }
        _ => None,
    };
    let (source, first);
    if server {
        let listener = match (&address, fd) {
            (Some(Address::Unix(p)), _) => {
                let _ = std::fs::remove_file(p);
                Listener::Unix(UnixListener::bind(p).map_err(|e| format!("Failed to bind socket to {p}: {}", plain(&e)))?)
            }
            (Some(Address::Tcp { host, port, only }), _) => {
                let first: u16 = port.parse().map_err(|_| format!("address resolution failed for {host}:{port}: Servname not supported for ai_socktype"))?;
                let last = number(v, "to")?.map_or(first, |t| t.min(u16::MAX.into()) as u16).max(first);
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
        };
        let name = match &listener {
            Listener::Unix(_) => format!("unix:{}", path.unwrap_or_default()),
            Listener::Tcp(l) => format!("tcp:{}", l.local_addr().map(|a| a.to_string()).unwrap_or_default()),
        };
        source = Source::Server(listener, quick);
        first = if wait != Some(false) {
            eprintln!("info: QEMU waiting for connection on: disconnected:{name}{end}");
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

fn addresses(host: &str, port: &str, only: Option<bool>, server: bool) -> Result<Vec<std::net::SocketAddr>, String> {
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

/// A file that whoever started the program left open for it.
pub fn given(text: &str) -> Result<OwnedFd, String> {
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
        let mut bytes = [0; 32];
        loop {
            let most = {
                let mut a = lock(&self.asked);
                loop {
                    match a.listens {
                        Some((_, most)) if a.left.is_empty() => break most.clamp(1, bytes.len()),
                        _ => a = self.bell.wait(a).unwrap_or_else(|e| e.into_inner()),
                    }
                }
            };
            match from.read(&mut bytes[..most]) {
                Ok(0) => return,
                Ok(n) => self.give(bytes[..n].to_vec(), false),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => return,
            }
        }
    }
}

struct End {
    char: Arc<Char>,
    wire: Arc<Wire>,
    /// Whoever writes what could not be written at once.
    slow: Option<Sender<(Token, Letters, usize)>>,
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
                let _ = Way(Some(line.to)).write_all(letters.as_slice());
                return Some(Answer::Done);
            }
            How::Waits => 0,
        };
        if done == letters.len() {
            return Some(Answer::Done);
        }
        let (char, back) = (self.char.clone(), self.wire.back.clone());
        let slow = self.slow.get_or_insert_with(|| {
            let (to, all) = channel::<(Token, Letters, usize)>();
            std::thread::spawn(move || {
                for (token, letters, from) in all {
                    let Body::Lines { now, .. } = &char.body else { return };
                    let line = lock(now).clone();
                    if let Some(l) = line {
                        let _ = Way(Some(l.to)).write_all(&letters.as_slice()[from..]);
                    }
                    back.answer(token, Answer::Done);
                }
            });
            to
        });
        let _ = slow.send((token, letters, done));
        None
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

    #[test]
    fn letters_go_to_a_file() {
        let at = tempfile::tempdir().unwrap();
        let path = at.path().join("f");
        let (m, _c) = port(&format!("file,path={},logfile={}", path.display(), at.path().join("l").display()));
        m.door().write(Space::PORTS, 0x3f8, b"x");
        assert_eq!((std::fs::read(&path).unwrap(), std::fs::read(at.path().join("l")).unwrap()), (b"x".to_vec(), b"x".to_vec()));
    }
}
