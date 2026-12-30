// Spec: docs/engine-specs/NBD.md
// From: block/nbd.c, what is wrong with an answer. The whole notices are in NOTICES.md.
// Copyright (c) 2019 Virtuozzo International GmbH.
// Copyright Red Hat
// Copyright (C) 2008 Bull S.A.S.
// Copyright (C) 2007 Anthony Liguori
//! The client: it agrees on an export, and then many threads use the connection at once. There is no thread that only reads: of those that wait
//! for an answer one reads for all, and leaves the data in the memory of whoever asked for it.

use super::proto::{self, ALLOCATION, MAX_DATA, MAX_TEXT, Mode, Request, can, cmd, errno, flag, info, opt, part, rep};
use super::stream::{Address, Input, Secure, Socket, Stream};
use crate::error::{code, strerror};
use crate::{Error, Result};
use std::io::{self, IoSlice};
use std::os::fd::{AsFd, OwnedFd};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::Duration;

/// What the server said of an export.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Info {
    pub name: String,
    pub description: String,
    /// Not known if the server does not know how to say it.
    pub size: Option<u64>,
    pub flags: u16,
    /// The least, the preferred and the largest, if it said them.
    pub blocks: Option<[u32; 3]>,
    pub contexts: Vec<String>,
}

pub struct Wish<'a> {
    pub export: &'a str,
    /// The context that `status` asks about.
    pub context: &'a str,
    pub tls: Option<&'a dyn Secure>,
    pub most: Mode,
    /// For the negotiation.
    pub time: Option<Duration>,
}

impl Default for Wish<'_> {
    fn default() -> Self {
        Self { export: "", context: ALLOCATION, tls: None, most: Mode::Extended, time: None }
    }
}

fn wrong<T>(why: impl Into<String>) -> Result<T> {
    Err(Error::invalid(why))
}

fn failed(what: &str, e: io::Error) -> Error {
    let code = e.raw_os_error().unwrap_or(code::EIO);
    let why = match e.kind() {
        io::ErrorKind::UnexpectedEof => "Unexpected end-of-file before all data were read".to_string(),
        io::ErrorKind::TimedOut => strerror(110),
        _ => match e.raw_os_error() {
            Some(n) => format!("Unable to {} socket: {}", if what.starts_with("send") { "write to" } else { "read from" }, strerror(n)),
            None => Error::from(e).to_string(),
        },
    };
    Error::new(code, format!("Failed to {what}: {why}"))
}

pub fn connect(to: &Address) -> Result<Socket> {
    to.connect().map_err(|e| {
        let place = match to {
            Address::Unix(path) => path.display().to_string(),
            Address::Tcp(host, port) => format!("{host}:{port}"),
        };
        // The words that the library puts before those of the system.
        if let Some(why) = e.to_string().strip_prefix("failed to lookup address information: ") {
            return Error::invalid(format!("address resolution failed for {place}: {why}"));
        }
        let code = e.raw_os_error().unwrap_or(code::EIO);
        Error::new(code, format!("Failed to connect to '{place}': {}", Error::from(e)))
    })
}

struct Talk {
    stream: Arc<dyn Stream>,
    input: Input,
    /// The old style does not negotiate anything.
    old: bool,
    fixed: bool,
    zeroes: bool,
}

struct Reply {
    kind: u32,
    data: Vec<u8>,
}

impl Reply {
    fn u32(&self, at: usize) -> Option<u32> {
        Some(u32::from_be_bytes(self.data.get(at..at + 4)?.try_into().ok()?))
    }
}

impl Talk {
    fn begin(socket: Socket, tls: Option<&dyn Secure>) -> Result<Self> {
        let socket = Arc::new(socket);
        let mut t = Self { stream: socket.clone(), input: Input::default(), old: false, fixed: false, zeroes: true };
        let b = t.need(8, "initial magic")?;
        if proto::u64_at(b, 0) != proto::GREETING {
            return wrong("Bad initial magic received: 0x".to_string() + &format!("{:016x}", proto::u64_at(b, 0)));
        }
        let magic = proto::u64_at(t.need(8, "server magic")?, 0);
        if magic == proto::OLD_STYLE {
            if tls.is_some() {
                return wrong("Server does not support STARTTLS");
            }
            t.old = true;
            return Ok(t);
        }
        if magic != proto::OPTION {
            return wrong(format!("Bad server magic received: 0x{magic:016x}"));
        }
        let flags = proto::u16_at(t.need(2, "server flags")?, 0) as u32;
        t.fixed = flags & proto::FIXED != 0;
        t.zeroes = flags & proto::NO_ZEROES == 0;
        t.send(&(flags & (proto::FIXED | proto::NO_ZEROES)).to_be_bytes(), "clientflags field")?;
        if let Some(tls) = tls {
            if !t.fixed {
                return wrong("Server does not support STARTTLS");
            }
            t.ask(opt::STARTTLS, &[])?;
            let reply = t.reply(opt::STARTTLS)?;
            match reply.kind {
                rep::ACK if reply.data.is_empty() && t.input.is_empty() => {}
                rep::ACK => return wrong("Server sent data before TLS"),
                rep::UNSUP => return wrong("Server don't support STARTTLS option"),
                _ => return Err(refusal(opt::STARTTLS, &reply)),
            }
            t.stream = tls.wrap(socket).map_err(Error::invalid)?;
        }
        Ok(t)
    }

    fn need(&mut self, n: usize, what: &str) -> Result<&[u8]> {
        self.input.need(&*self.stream, n).map_err(|e| failed(&format!("read {what}"), e))
    }

    fn send(&self, b: &[u8], what: &str) -> Result<()> {
        self.stream.send(&mut [IoSlice::new(b)]).map_err(|e| failed(&format!("send {what}"), e))
    }

    fn ask(&self, option: u32, parts: &[&[u8]]) -> Result<()> {
        let len: usize = parts.iter().map(|p| p.len()).sum();
        let mut b = proto::OPTION.to_be_bytes().to_vec();
        b.extend(option.to_be_bytes());
        b.extend((len as u32).to_be_bytes());
        parts.iter().for_each(|p| b.extend(*p));
        self.send(&b, "option request")
    }

    fn reply(&mut self, option: u32) -> Result<Reply> {
        let b = self.need(20, "option reply")?;
        let (magic, to, kind, len) = (proto::u64_at(b, 0), proto::u32_at(b, 8), proto::u32_at(b, 12), proto::u32_at(b, 16));
        if magic != proto::OPTION_REPLY {
            return wrong("Unexpected option reply magic");
        }
        if to != option {
            return wrong(format!("Unexpected option type {to} ({}), expected {option} ({})", opt::name(to), opt::name(option)));
        }
        // A name and a description, with the length between them, is the longest that has a use.
        if len as usize > 2 * MAX_TEXT + 4 {
            return wrong(format!("reply {kind:#x} is too long ({len} bytes)"));
        }
        let mut data = vec![0; len as usize];
        self.input.fill(&*self.stream, &mut data, &mut || ()).map_err(|e| failed("read option reply", e))?;
        Ok(Reply { kind, data })
    }

    /// For the options that only say yes or no.
    fn agree(&mut self, option: u32) -> Result<bool> {
        self.ask(option, &[])?;
        let reply = self.reply(option)?;
        match reply.kind {
            rep::ACK if reply.data.is_empty() => Ok(true),
            k if k & rep::ERROR != 0 => Ok(false),
            k => wrong(format!("Unexpected reply type {k} to option {option} ({})", opt::name(option))),
        }
    }

    fn mode(&mut self, most: Mode) -> Result<Mode> {
        if !self.fixed || self.old {
            return Ok(Mode::Simple);
        }
        if most == Mode::Extended && self.agree(opt::EXTENDED)? {
            return Ok(Mode::Extended);
        }
        if most >= Mode::Structured && self.agree(opt::STRUCTURED)? { Ok(Mode::Structured) } else { Ok(Mode::Simple) }
    }

    /// The contexts that the server has of those asked for: number and name.
    fn contexts(&mut self, option: u32, export: &str, query: Option<&str>) -> Result<Vec<(u32, String)>> {
        let len = |t: &str| (t.len() as u32).to_be_bytes();
        let (of, count) = (len(export), (query.is_some() as u32).to_be_bytes());
        let query = query.unwrap_or_default();
        let size = len(query);
        let all: [&[u8]; 5] = [&of, export.as_bytes(), &count, &size, query.as_bytes()];
        self.ask(option, if query.is_empty() { &all[..3] } else { &all })?;
        let mut all = Vec::new();
        loop {
            let reply = self.reply(option)?;
            match reply.kind {
                rep::ACK => return Ok(all),
                rep::CONTEXT if reply.data.len() > 4 && all.len() < 65536 => {
                    all.push((reply.u32(0).unwrap_or_default(), text(&reply.data[4..])?));
                }
                k if k & rep::ERROR != 0 => return Ok(Vec::new()),
                _ => return wrong("Unexpected reply to a question about contexts"),
            }
        }
    }

    /// `None`: the server does not know this option.
    fn enter(&mut self, option: u32, export: &str) -> Result<Option<Info>> {
        self.ask(option, &[&(export.len() as u32).to_be_bytes(), export.as_bytes(), &1u16.to_be_bytes(), &info::BLOCK_SIZE.to_be_bytes()])?;
        let mut i = Info { name: export.to_string(), ..Info::default() };
        for _ in 0..1024 {
            let reply = self.reply(option)?;
            let b = &reply.data[..];
            match reply.kind {
                rep::ACK if i.size.is_some() => {
                    if i.flags & can::HAS_FLAGS == 0 {
                        return wrong("broken server omitted NBD_FLAG_HAS_FLAGS");
                    }
                    check(&i)?;
                    return Ok(Some(i));
                }
                rep::ACK => return wrong("broken server omitted NBD_INFO_EXPORT"),
                rep::UNSUP => return Ok(None),
                k if k & rep::ERROR != 0 => return Err(refusal(option, &reply)),
                rep::INFO if b.len() >= 2 => match (proto::u16_at(b, 0), b.len()) {
                    (info::EXPORT, 12) => (i.size, i.flags) = (Some(proto::u64_at(b, 2)), proto::u16_at(b, 10)),
                    (info::BLOCK_SIZE, 14) => i.blocks = Some([proto::u32_at(b, 2), proto::u32_at(b, 6), proto::u32_at(b, 10)]),
                    (info::EXPORT | info::BLOCK_SIZE, n) => return wrong(format!("invalid info of {n} bytes")),
                    (info::DESCRIPTION, _) => i.description = text(&b[2..])?,
                    _ => {}
                },
                k => return wrong(format!("Unexpected reply type {k:#x} to option {option} ({})", opt::name(option))),
            }
        }
        wrong("the server does not end its answer")
    }

    /// Names and descriptions. `None`: it does not give them.
    fn list(&mut self) -> Result<Option<Vec<(String, String)>>> {
        self.ask(opt::LIST, &[])?;
        let mut all = Vec::new();
        loop {
            let reply = self.reply(opt::LIST)?;
            match reply.kind {
                rep::ACK => return Ok(Some(all)),
                rep::SERVER if all.len() < 65536 => {
                    let len = reply.u32(0).unwrap_or(u32::MAX) as usize;
                    let Some((name, more)) = reply.data.get(4..).and_then(|b| b.split_at_checked(len)) else { return wrong("incorrect option name length") };
                    all.push((text(name)?, text(more)?));
                }
                rep::UNSUP => return Ok(None),
                k if k & rep::ERROR != 0 => return Err(refusal(opt::LIST, &reply)),
                _ => return wrong("Unexpected reply to a list"),
            }
        }
    }

    fn after_name(&mut self, name: &str, old: bool) -> Result<Info> {
        let size = proto::u64_at(self.need(8, "export length")?, 0);
        let flags = if old {
            let flags = proto::u32_at(self.need(4, "export flags")?, 0);
            u16::try_from(flags).map_err(|_| Error::invalid(format!("Unexpected export flags {flags:x}")))?
        } else {
            proto::u16_at(self.need(2, "export flags")?, 0)
        };
        if old || self.zeroes {
            self.need(124, "reserved block")?;
        }
        // Old servers do not say that they have flags, and then what they say in the others means nothing.
        let flags = if flags & can::HAS_FLAGS == 0 { 0 } else { flags };
        let i = Info { name: name.to_string(), size: Some(size), flags, ..Info::default() };
        check(&i)?;
        Ok(i)
    }

    /// If the other side still listens, it is told that nobody comes.
    fn abort(&self) {
        if self.fixed {
            let _ = self.ask(opt::ABORT, &[]);
        }
        self.stream.close();
    }
}

fn text(b: &[u8]) -> Result<String> {
    if b.len() > MAX_TEXT || b.contains(&0) {
        return wrong("the server sent a text that is not valid");
    }
    Ok(String::from_utf8_lossy(b).into_owned())
}

fn refusal(option: u32, reply: &Reply) -> Error {
    let name = opt::name(option);
    let (why, more) = match reply.kind {
        rep::POLICY => (format!("Denied by server for option {option} ({name})"), ""),
        rep::INVALID => (format!("Invalid parameters for option {option} ({name})"), ""),
        rep::PLATFORM => (format!("Server lacks support for option {option} ({name})"), ""),
        rep::TLS_REQD => (format!("TLS negotiation required before option {option} ({name})"), "Did you forget a valid tls-creds?\n"),
        rep::UNKNOWN => ("Requested export not available".to_string(), ""),
        rep::SHUTDOWN => (format!("Server shutting down before option {option} ({name})"), ""),
        rep::BLOCK_SIZE_REQD => (format!("Server requires INFO_BLOCK_SIZE for option {option} ({name})"), ""),
        _ => (format!("Unknown error code when asking for option {option} ({name})"), ""),
    };
    let e = Error::invalid(why).hint(more);
    match text(&reply.data) {
        Ok(t) if !t.is_empty() => e.hint(format!("server reported: {t}\n")),
        _ => e,
    }
}

/// Nothing of what the server says of an export is used before this.
fn check(i: &Info) -> Result<()> {
    let size = i.size.unwrap_or_default();
    if size > i64::MAX as u64 {
        return wrong(format!("export length {size} is too large"));
    }
    if let Some([least, preferred, largest]) = i.blocks {
        // As much as that has to be read to have one byte.
        if least > proto::MAX_DATA {
            return wrong(format!("server minimum block size {least} is too large"));
        }
        if !least.is_power_of_two() {
            return wrong(format!("server minimum block size {least} is not a power of two"));
        }
        if !preferred.is_power_of_two() || preferred < least {
            return wrong(format!("server preferred block size {preferred} is not valid"));
        }
        if largest < least {
            return wrong(format!("server maximum block size {largest} is not valid"));
        }
        if !size.is_multiple_of(least as u64) {
            return wrong(format!("export size {size} is not multiple of minimum block size {least}"));
        }
    }
    Ok(())
}

/// All that a server tells of its exports, and whether its answers can be extended.
pub fn list(socket: Socket, tls: Option<&dyn Secure>) -> Result<(Vec<Info>, Mode)> {
    let mut t = Talk::begin(socket, tls)?;
    if t.old {
        let i = t.after_name("", true)?;
        t.stream.close();
        return Ok((vec![i], Mode::Simple));
    }
    if !t.fixed {
        t.stream.hang();
        return wrong("Server does not support export lists");
    }
    let made = (|| {
        let mode = t.mode(Mode::Extended)?;
        let Some(names) = t.list()? else { return wrong("Server does not support export lists") };
        let mut all = Vec::new();
        for (name, description) in names {
            let contexts = if mode >= Mode::Structured { t.contexts(opt::LIST_CONTEXTS, &name, None)? } else { Vec::new() };
            let mut i = t.enter(opt::INFO, &name)?.unwrap_or_else(|| Info { name, ..Info::default() });
            i.description = description;
            i.contexts = contexts.into_iter().map(|(_, name)| name).collect();
            all.push(i);
        }
        Ok((all, mode))
    })();
    t.abort();
    made
}

/// How many requests may be waiting for their answer. A server that takes fewer leaves the others in the socket.
const PLACES: usize = 64;
/// Until here, a request goes with those of others if the socket is busy.
const SMALL: usize = 4096;

/// A connection that is in use.
pub struct Client {
    pub info: Info,
    pub mode: Mode,
    /// The number of the context, if there is one.
    context: Option<u32>,
    stream: Arc<dyn Stream>,
    input: Mutex<Input>,
    /// Who has it sends. What is in it has left already: it is only kept for its room.
    output: Mutex<Vec<u8>>,
    /// Whole requests of those that found somebody sending.
    queue: Mutex<Vec<u8>>,
    state: Mutex<State>,
    /// One for each place: whoever is in it waits here.
    woken: [Condvar; PLACES],
    /// For a place.
    free: Condvar,
}

struct State {
    places: [Option<Place>; PLACES],
    turns: u64,
    /// Somebody is reading what comes.
    reading: bool,
    /// This one was woken to read, and nobody has begun yet.
    called: Option<usize>,
    broken: Option<String>,
}

/// Where the data of a read go.
#[derive(Clone, Copy)]
struct Target(*mut u8);

// SAFETY: it is only used by who reads, one at a time, while the owner of the memory waits in `Client::ask`, which does not come back before.
unsafe impl Send for Target {}

struct Place {
    cookie: u64,
    kind: u16,
    at: u64,
    len: u64,
    target: Target,
    /// What of it has come, in order and without touching each other.
    come: Vec<(u64, u64)>,
    extent: Option<(u64, u32)>,
    failed: Option<Error>,
    done: bool,
}

/// What went wrong with a request.
#[derive(Debug)]
pub enum Fault {
    /// The server said so, and the connection goes on.
    Said(Error),
    /// The connection is of no use any more. It is not known whether it was done.
    Broken(String),
}

struct Chunk {
    kind: u16,
    done: bool,
    cookie: u64,
    len: u64,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Client {
    pub fn new(socket: Socket, wish: &Wish) -> Result<Self> {
        socket.limit(wish.time)?;
        let mut t = Talk::begin(socket, wish.tls)?;
        match Self::agree(&mut t, wish) {
            Ok((info, mode, context)) => {
                t.stream.socket().limit(None)?;
                Ok(Self {
                    info,
                    mode,
                    context,
                    stream: t.stream,
                    input: Mutex::new(t.input),
                    output: Mutex::default(),
                    queue: Mutex::default(),
                    state: Mutex::new(State { places: [const { None }; PLACES], turns: 0, reading: false, called: None, broken: None }),
                    woken: [const { Condvar::new() }; PLACES],
                    free: Condvar::new(),
                })
            }
            Err(e) => {
                t.abort();
                Err(e)
            }
        }
    }

    fn agree(t: &mut Talk, wish: &Wish) -> Result<(Info, Mode, Option<u32>)> {
        if t.old {
            if !wish.export.is_empty() {
                return wrong("Server does not support non-empty export names");
            }
            return Ok((t.after_name("", true)?, Mode::Simple, None));
        }
        let mode = t.mode(wish.most)?;
        if t.fixed {
            let mut context = None;
            if mode >= Mode::Structured {
                let got = t.contexts(opt::SET_CONTEXTS, wish.export, Some(wish.context))?;
                context = match &got[..] {
                    [] => None,
                    [(number, name)] if name == wish.context => Some(*number),
                    _ => return wrong(format!("Server gave other contexts than '{}'", wish.context)),
                };
            }
            if let Some(info) = t.enter(opt::GO, wish.export)? {
                return Ok((info, mode, context));
            }
            if mode == Mode::Extended {
                return wrong("Server does not know GO with extended headers");
            }
            // An empty list may only mean that it does not tell.
            if let Some(names) = t.list()?
                && !names.is_empty()
                && !names.iter().any(|(n, _)| n == wish.export)
            {
                return wrong(format!("No export with name '{}' available", wish.export));
            }
            t.ask(opt::EXPORT_NAME, &[wish.export.as_bytes()])?;
            return Ok((t.after_name(wish.export, false)?, mode, context));
        }
        t.ask(opt::EXPORT_NAME, &[wish.export.as_bytes()])?;
        Ok((t.after_name(wish.export, false)?, mode, None))
    }

    pub fn has_status(&self) -> bool {
        self.context.is_some()
    }

    pub fn is_broken(&self) -> bool {
        lock(&self.state).broken.is_some()
    }

    pub fn socket(&self) -> &Socket {
        self.stream.socket()
    }

    /// The largest data of a request.
    pub fn most(&self) -> u32 {
        self.info.blocks.map_or(MAX_DATA, |[least, _, largest]| largest.min(MAX_DATA) / least * least).max(1)
    }

    pub fn read(&self, at: u64, into: &mut [u8]) -> std::result::Result<(), Fault> {
        let r = Request { flags: 0, kind: cmd::READ, cookie: 0, at, len: into.len() as u64 };
        self.ask(r, &[], Target(into.as_mut_ptr())).map(|_| ())
    }

    pub fn write(&self, at: u64, from: &[u8], flags: u16) -> std::result::Result<(), Fault> {
        let flags = if self.mode == Mode::Extended { flags | flag::PAYLOAD } else { flags };
        let r = Request { flags, kind: cmd::WRITE, cookie: 0, at, len: from.len() as u64 };
        self.ask(r, from, Target(std::ptr::null_mut())).map(|_| ())
    }

    /// A request that has no data either way.
    pub fn order(&self, kind: u16, at: u64, len: u64, flags: u16) -> std::result::Result<(), Fault> {
        self.ask(Request { flags, kind, cookie: 0, at, len }, &[], Target(std::ptr::null_mut())).map(|_| ())
    }

    /// The first stretch from `at`: no longer than `len`, and its flags.
    pub fn status(&self, at: u64, len: u64) -> std::result::Result<(u64, u32), Fault> {
        let r = Request { flags: flag::ONE, kind: cmd::STATUS, cookie: 0, at, len };
        self.ask(r, &[], Target(std::ptr::null_mut()))?.ok_or_else(|| Fault::Said(Error::new(code::EIO, "Server did not reply with any status extents")))
    }

    fn ask(&self, mut r: Request, data: &[u8], target: Target) -> std::result::Result<Option<(u64, u32)>, Fault> {
        let mine = {
            let mut s = lock(&self.state);
            loop {
                if let Some(why) = &s.broken {
                    return Err(Fault::Broken(why.clone()));
                }
                if let Some(i) = s.places.iter().position(Option::is_none) {
                    s.turns += 1;
                    r.cookie = s.turns << 8 | i as u64;
                    s.places[i] =
                        Some(Place { cookie: r.cookie, kind: r.kind, at: r.at, len: r.len, target, come: Vec::new(), extent: None, failed: None, done: false });
                    break i;
                }
                s = self.free.wait(s).unwrap_or_else(PoisonError::into_inner);
            }
        };
        let (head, size) = r.write(self.mode);
        if let Err(e) = self.send(&head[..size], data) {
            self.give_up(&mut lock(&self.state), failed("send request", e).to_string());
        }
        self.wait(mine)
    }

    /// Nobody can use the connection from now on, and whoever is reading comes back.
    fn give_up(&self, s: &mut State, why: String) {
        s.broken.get_or_insert(why);
        self.stream.hang();
        self.woken.iter().for_each(Condvar::notify_all);
        self.free.notify_all();
    }

    fn send(&self, head: &[u8], data: &[u8]) -> io::Result<()> {
        let mut left = false;
        let mut out = match self.output.try_lock() {
            Ok(out) => out,
            Err(TryLockError::Poisoned(e)) => e.into_inner(),
            Err(TryLockError::WouldBlock) if data.len() <= SMALL => {
                let mut q = lock(&self.queue);
                q.extend_from_slice(head);
                q.extend_from_slice(data);
                drop(q);
                left = true;
                // Whoever has it looks at the queue after letting it go, so if it is still busy this request will be seen.
                match self.output.try_lock() {
                    Ok(out) => out,
                    Err(TryLockError::Poisoned(e)) => e.into_inner(),
                    Err(TryLockError::WouldBlock) => return Ok(()),
                }
            }
            Err(TryLockError::WouldBlock) => lock(&self.output),
        };
        if !left {
            self.stream.send(&mut [IoSlice::new(head), IoSlice::new(data)])?;
        }
        loop {
            loop {
                out.clear();
                std::mem::swap(&mut *out, &mut *lock(&self.queue));
                if out.is_empty() {
                    break;
                }
                self.stream.send(&mut [IoSlice::new(&out)])?;
            }
            drop(out);
            if lock(&self.queue).is_empty() {
                return Ok(());
            }
            out = match self.output.try_lock() {
                Ok(out) => out,
                Err(TryLockError::Poisoned(e)) => e.into_inner(),
                // It is of this one now to look.
                Err(TryLockError::WouldBlock) => return Ok(()),
            };
        }
    }

    /// Somebody that waits has to read now, unless one was called already.
    fn call(&self, s: &mut State, mine: usize) -> Option<&Condvar> {
        if s.reading || s.called.is_some_and(|i| i != mine) {
            return None;
        }
        s.called = s.places.iter().position(|p| p.as_ref().is_some_and(|p| !p.done));
        s.called.map(|i| &self.woken[i])
    }

    fn wait(&self, mine: usize) -> std::result::Result<Option<(u64, u32)>, Fault> {
        let mut s = lock(&self.state);
        loop {
            let done = s.places[mine].as_ref().is_some_and(|p| p.done);
            // While somebody reads, it could be writing in the memory of this one.
            if done || (s.broken.is_some() && !s.reading) {
                let place = s.places[mine].take();
                let next = self.call(&mut s, mine);
                let why = if done { None } else { s.broken.clone() };
                drop(s);
                self.free.notify_one();
                if let Some(next) = next {
                    next.notify_one();
                }
                return match place {
                    Some(p) if done => p.result(),
                    _ => Err(Fault::Broken(why.unwrap_or_default())),
                };
            }
            if s.reading {
                s = self.woken[mine].wait(s).unwrap_or_else(PoisonError::into_inner);
                continue;
            }
            (s.reading, s.called) = (true, None);
            drop(s);
            let mut input = lock(&self.input);
            // Those of others that have come together are given at once: each change of who reads costs more than all of them.
            let (mut own, mut others) = (false, 0u64);
            let got = loop {
                match self.receive(&mut input) {
                    Ok(Some(i)) if i == mine => own = true,
                    Ok(Some(i)) => others |= 1 << i,
                    Ok(None) => {}
                    Err(why) => break Err(why),
                }
                if !input.is_whole_part() && (own || others != 0) {
                    break Ok(());
                }
            };
            drop(input);
            s = lock(&self.state);
            s.reading = false;
            if let Err(why) = got {
                self.give_up(&mut s, why);
                continue;
            }
            if !own {
                // This one goes on reading.
                s.called = Some(mine);
            }
            drop(s);
            (0..PLACES).filter(|i| others & 1 << i != 0).for_each(|i| self.woken[i].notify_one());
            s = lock(&self.state);
        }
    }

    /// Reads one message. `Some`: that place has all its answer.
    fn receive(&self, input: &mut Input) -> std::result::Result<Option<usize>, String> {
        let stream = &*self.stream;
        let cut = |e: io::Error| format!("Connection closed: {e}");
        let Some(b) = input.next(stream, 4).map_err(cut)? else { return Err("server dropped connection".into()) };
        let magic = proto::u32_at(b, 0);
        let c = match magic {
            proto::SIMPLE_REPLY => {
                let b = input.need(stream, 12).map_err(cut)?;
                let (error, cookie) = (proto::u32_at(b, 0), proto::u64_at(b, 4));
                return self.simple(input, error, cookie);
            }
            proto::PART if self.mode >= Mode::Structured => {
                let b = input.need(stream, 16).map_err(cut)?;
                Chunk { done: proto::u16_at(b, 0) & part::DONE != 0, kind: proto::u16_at(b, 2), cookie: proto::u64_at(b, 4), len: proto::u32_at(b, 12) as u64 }
            }
            proto::LONG_PART if self.mode >= Mode::Structured => {
                let b = input.need(stream, 28).map_err(cut)?;
                Chunk { done: proto::u16_at(b, 0) & part::DONE != 0, kind: proto::u16_at(b, 2), cookie: proto::u64_at(b, 4), len: proto::u64_at(b, 20) }
            }
            _ => return Err(format!("invalid reply magic 0x{magic:x}")),
        };
        if c.len > MAX_DATA as u64 + 8 {
            return Err("Payload too large".into());
        }
        self.part(input, &c)
    }

    /// Which place a cookie is of, and what is needed to go on without the lock.
    fn place(&self, cookie: u64) -> std::result::Result<(usize, u16, u64, u64, Target), String> {
        let s = lock(&self.state);
        let i = (cookie & 0xff) as usize;
        match s.places.get(i).and_then(Option::as_ref) {
            Some(p) if p.cookie == cookie && !p.done => Ok((i, p.kind, p.at, p.len, p.target)),
            _ => Err("unexpected cookie value".into()),
        }
    }

    fn update(&self, i: usize, f: impl FnOnce(&mut Place)) {
        if let Some(p) = &mut lock(&self.state).places[i] {
            f(p);
        }
    }

    /// Data of a read, straight to the memory of whoever asked.
    fn data(&self, input: &mut Input, target: Target, from: u64, len: u64) -> std::result::Result<(), String> {
        // SAFETY: `from + len` is within the length of the request, as each caller has checked, and that is the length of the memory of `target`. Its
        // owner waits in `wait`, which does not come back while somebody reads, and there is only one who reads.
        let into = unsafe { std::slice::from_raw_parts_mut(target.0.add(from as usize), len as usize) };
        input.fill(&*self.stream, into, &mut || ()).map_err(|e| format!("Connection closed: {e}"))
    }

    fn simple(&self, input: &mut Input, error: u32, cookie: u64) -> std::result::Result<Option<usize>, String> {
        let (i, kind, _, len, target) = self.place(cookie)?;
        if kind == cmd::READ && error == 0 {
            if self.mode != Mode::Simple {
                return Err("Protocol error: simple reply when structured reply chunk was expected".into());
            }
            self.data(input, target, 0, len)?;
        }
        self.update(i, |p| {
            if error != 0 {
                p.failed = Some(Error::code(errno::from_wire(error)));
            }
            p.come = vec![(0, len)];
            p.done = true;
        });
        Ok(Some(i))
    }

    fn part(&self, input: &mut Input, c: &Chunk) -> std::result::Result<Option<usize>, String> {
        let stream = &*self.stream;
        let cut = |e: io::Error| format!("Connection closed: {e}");
        let (i, kind, at, len, target) = self.place(c.cookie)?;
        let inside = |from: u64, n: u64| from.checked_sub(at).filter(|f| *f <= len && n <= len - f);
        match c.kind {
            part::NONE if c.done && c.len == 0 => {}
            part::DATA if kind == cmd::READ && c.len > 8 => {
                let from = proto::u64_at(input.need(stream, 8).map_err(cut)?, 0);
                let n = c.len - 8;
                let Some(from) = inside(from, n) else { return Err("Protocol error: server sent chunk exceeding requested region".into()) };
                self.data(input, target, from, n)?;
                self.update(i, |p| p.come(from, n));
            }
            part::HOLE if kind == cmd::READ && c.len == 12 => {
                let b = input.need(stream, 12).map_err(cut)?;
                let (from, n) = (proto::u64_at(b, 0), proto::u32_at(b, 8) as u64);
                let Some(from) = inside(from, n).filter(|_| n > 0) else { return Err("Protocol error: server sent chunk exceeding requested region".into()) };
                // SAFETY: as in `data`.
                unsafe { std::ptr::write_bytes(target.0.add(from as usize), 0, n as usize) };
                self.update(i, |p| p.come(from, n));
            }
            part::STATUS | part::LONG_STATUS if kind == cmd::STATUS => {
                let (head, each) = if c.kind == part::STATUS { (4, 8) } else { (8, 16) };
                if c.len < head + each || !(c.len - head).is_multiple_of(each) {
                    return Err("Protocol error: invalid payload for NBD_REPLY_TYPE_BLOCK_STATUS".into());
                }
                let b = input.need(stream, (head + each) as usize).map_err(cut)?;
                if Some(proto::u32_at(b, 0)) != self.context {
                    return Err("Protocol error: unexpected context id for NBD_REPLY_TYPE_BLOCK_STATUS".into());
                }
                let (n, flags) = if each == 8 { (proto::u32_at(b, 4) as u64, proto::u32_at(b, 8)) } else { (proto::u64_at(b, 8), proto::u64_at(b, 16) as u32) };
                if n == 0 {
                    return Err("Protocol error: server sent status chunk with zero length".into());
                }
                input.skip(stream, c.len - head - each).map_err(cut)?;
                self.update(i, |p| p.extent = p.extent.or(Some((n.min(len), flags))));
            }
            k if k & 1 << 15 != 0 => {
                if c.len < 6 {
                    return Err("Protocol error: invalid payload for structured error".into());
                }
                let b = input.need(stream, 6).map_err(cut)?;
                let (error, size) = (proto::u32_at(b, 0), proto::u16_at(b, 4) as u64);
                if error == 0 {
                    return Err("Protocol error: server sent structured error chunk with error = 0".into());
                }
                if size > c.len - 6 || size > MAX_TEXT as u64 {
                    return Err("Protocol error: server sent structured error chunk with incorrect message size".into());
                }
                input.skip(stream, c.len - 6).map_err(cut)?;
                self.update(i, |p| {
                    p.failed.get_or_insert(Error::code(errno::from_wire(error)));
                });
            }
            k => return Err(format!("Unexpected reply type: {k} for {}", cmd::name(kind))),
        }
        if c.done {
            self.update(i, |p| p.done = true);
        }
        Ok(c.done.then_some(i))
    }

    /// Agrees on an export and gives the connection to somebody else, who goes on from there.
    pub(super) fn enter(socket: Socket, wish: &Wish) -> Result<(Info, OwnedFd)> {
        let c = Self::new(socket, wish)?;
        let own = c.stream.socket().as_fd().try_clone_to_owned()?;
        Ok((c.info.clone(), own))
    }

    /// Tells the server that this is the end, once nobody uses it.
    pub fn leave(&self) {
        if !self.is_broken() {
            let (head, size) = Request { flags: 0, kind: cmd::DISC, cookie: 0, at: 0, len: 0 }.write(self.mode);
            let _whole = lock(&self.output);
            let _ = self.stream.send(&mut [IoSlice::new(&head[..size])]);
        }
        self.stream.close();
    }
}

impl Place {
    fn come(&mut self, from: u64, n: u64) {
        let end = from + n;
        match self.come.iter().position(|r| r.0 > from) {
            // What came twice makes the answer a bad one, and it is seen at the end.
            _ if self.come.iter().any(|r| from < r.1 && r.0 < end) => self.failed = Some(Error::code(code::EIO)),
            None => match self.come.last_mut() {
                Some(l) if l.1 == from => l.1 = end,
                _ => self.come.push((from, end)),
            },
            Some(i) => self.come.insert(i, (from, end)),
        }
        // A server that sends a byte each time does not take all the memory.
        if self.come.len() > 1024 {
            let mut joined: Vec<(u64, u64)> = Vec::new();
            for r in std::mem::take(&mut self.come) {
                match joined.last_mut() {
                    Some(l) if l.1 == r.0 => l.1 = r.1,
                    _ => joined.push(r),
                }
            }
            self.come = joined;
        }
    }

    fn result(self) -> std::result::Result<Option<(u64, u32)>, Fault> {
        if let Some(e) = self.failed {
            return Err(Fault::Said(e));
        }
        if self.kind == cmd::READ {
            let mut end = 0;
            for r in &self.come {
                if r.0 != end {
                    break;
                }
                end = r.1;
            }
            if end != self.len {
                return Err(Fault::Said(Error::new(code::EIO, "the server did not send all the data")));
            }
        }
        Ok(self.extent)
    }
}
