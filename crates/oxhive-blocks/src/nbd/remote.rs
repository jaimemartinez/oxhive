// From: block/nbd.c
// Copyright (c) 2019 Virtuozzo International GmbH.
// Copyright Red Hat
// Copyright (C) 2008 Bull S.A.S.
// Copyright (C) 2007 Anthony Liguori
// The whole notices are in NOTICES.md.
//! The disk of another server, as a place for bytes.
//!
//! If the connection is lost, what was asked and not answered is asked again to whoever is there then, for as long as `reconnect-delay` says. What was
//! answered and no flush had covered is written again first ([`super::kept`]), as it may have gone with the computer of the server.

use super::client::{self, Client, Fault, Wish};
use super::kept::{self, Added, Kept, What};
use super::proto::{ALLOCATION, DEPTH, MAX_TEXT, Mode, PORT, STATE_HOLE, STATE_ZERO, can, cmd, flag};
use super::stream::{Address, Secure};
use super::tls;
use crate::bytes::{Bytes, Stretch, Zeros};
use crate::crypto::secret;
use crate::door::{Leave, gone};
use crate::error::code::{EINVAL, EIO, ENOSPC, ENOTSUP, EPERM};
use crate::file::Access;
use crate::options::Flat;
use crate::options::objects::Kind;
use crate::error::warn;
use crate::{Error, Result};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock};
use std::time::{Duration, Instant};

/// The most connections to an export.
const MOST: u64 = 16;
/// For a connection more to be taken by the server.
const ROOM: Duration = Duration::from_secs(3);

pub struct Remote {
    to: Address,
    tls: Option<tls::Client>,
    export: String,
    context: String,
    name: String,
    write: bool,
    reconnect: Duration,
    /// The server said that what it answers is safe, so nothing is kept.
    safe: bool,
    kept: Kept,
    /// Only one at a time makes room in `kept`.
    full: Mutex<()>,
    /// How many changes have been begun, and how many of these there were before a flush that was good.
    begun: AtomicU64,
    flushed: AtomicU64,
    size: u64,
    link: Mutex<Link>,
    /// The same connection of `link`, for those that only want to use it.
    now: RwLock<Option<Arc<Client>>>,
    /// Other connections to the same export, if they were asked for and the server says that a flush in one is good for all. One that is lost is not
    /// made again: the disk goes on with those that there are.
    others: RwLock<Vec<Arc<Client>>>,
    /// Whoever rewrites a block to change a part of it is alone.
    blocks: RwLock<()>,
    /// The last answer about a stretch. Any write forgets it.
    known: Mutex<Option<Known>>,
    /// Another one has the disk now, so no connection is made again.
    gone: AtomicBool,
}

/// From, until, and whether something is stored there and it reads as zeros.
type Known = (u64, u64, (bool, bool));

struct Link {
    client: Option<Arc<Client>>,
    /// When it was lost.
    lost: Option<Instant>,
}

/// The object that was named, for that server. `name`: the one that its certificate has, when it is not that of the address.
fn credentials(id: &str, name: Option<String>, to: &Address) -> Result<tls::Client> {
    let object = match secret::other(id) {
        Some(o) if matches!(o.kind, Kind::Tls { .. }) => o,
        None if secret::get(id).is_err() => return Err(Error::invalid(format!("No TLS credentials with id '{id}'"))),
        _ => return Err(Error::invalid(format!("Object with id '{id}' is not TLS credentials"))),
    };
    let name = match (name, to) {
        (Some(name), _) => name,
        (None, Address::Tcp(host, _)) => host.clone(),
        (None, Address::Unix(_)) => String::new(),
    };
    tls::Client::new(&object, &name)
}

/// Whether a name is one of these.
pub fn is_name(name: &str) -> bool {
    ["nbd:", "nbd+tcp:", "nbd+unix:"].iter().any(|p| name.starts_with(p))
}

/// `%41` as A.
fn decoded(text: &str) -> Option<String> {
    let (mut out, mut b) = (Vec::new(), text.bytes());
    while let Some(c) = b.next() {
        out.push(if c == b'%' { (char::from(b.next()?).to_digit(16)? << 4 | char::from(b.next()?).to_digit(16)?) as u8 } else { c });
    }
    if out.contains(&0) { None } else { String::from_utf8(out).ok() }
}

/// Host and port, where the host may be in square brackets.
fn host_port(text: &str) -> Option<(&str, Option<&str>)> {
    if let Some(rest) = text.strip_prefix('[') {
        let (host, rest) = rest.split_once(']')?;
        return if rest.is_empty() { Some((host, None)) } else { Some((host, Some(rest.strip_prefix(':')?))) };
    }
    Some(text.split_once(':').map_or((text, None), |(h, p)| (h, Some(p))))
}

fn from_url(name: &str, o: &mut Flat) -> Option<()> {
    let (scheme, rest) = name.split_once("://")?;
    let rest = rest.split('#').next()?;
    let (rest, query) = rest.split_once('?').map_or((rest, None), |(r, q)| (r, Some(q)));
    let (server, path) = rest.split_once('/').map_or((rest, ""), |(s, p)| (s, p));
    let server = server.rsplit_once('@').map_or(server, |(_, s)| s);
    let export = decoded(path)?;
    if !export.is_empty() {
        o.set("export", export);
    }
    let mut asked = query.unwrap_or_default().split('&').filter(|q| !q.is_empty());
    let first = asked.next();
    if asked.next().is_some() {
        return None;
    }
    match scheme {
        "nbd+unix" => {
            let path = first?.strip_prefix("socket=")?;
            if !server.is_empty() {
                return None;
            }
            o.set("server.type", "unix");
            o.set("server.path", decoded(path)?);
        }
        "nbd" | "nbd+tcp" => {
            let (host, port) = host_port(server)?;
            if host.is_empty() || first.is_some() {
                return None;
            }
            let port = match port {
                None | Some("") => PORT,
                Some(p) => p.parse().ok()?,
            };
            o.set("server.type", "inet");
            o.set("server.host", decoded(host)?);
            o.set("server.port", if port == 0 { PORT } else { port }.to_string());
        }
        _ => return None,
    }
    Some(())
}

/// What a name says, as options.
fn from_name(name: &str, o: &mut Flat) -> Result<()> {
    if let Some((key, _)) = o.iter().find(|(k, _)| matches!(*k, "host" | "port" | "path" | "export") || k.starts_with("server.")) {
        return Err(Error::invalid(format!("Option '{key}' cannot be used with a file name")));
    }
    if name.contains("://") {
        return from_url(name, o).ok_or_else(|| Error::invalid("No valid URL specified"));
    }
    let (place, export) = match name.split_once(":exportname=") {
        Some((_, "")) => return Ok(()),
        Some((place, export)) => (place, Some(export)),
        None => (name, None),
    };
    if let Some(export) = export {
        o.set("export", export);
    }
    let Some(place) = place.strip_prefix("nbd:") else { return Err(Error::invalid("File name string for NBD must start with 'nbd:'")) };
    if place.is_empty() {
        return Ok(());
    }
    if let Some(path) = place.strip_prefix("unix:") {
        o.set("server.type", "unix");
        o.set("server.path", path);
    } else {
        let (host, port) = host_port(place)
            .and_then(|(h, p)| Some((h, p?)))
            .ok_or_else(|| Error::invalid(format!("error parsing address '{place}'")))?;
        o.set("server.type", "inet");
        o.set("server.host", host);
        o.set("server.port", port);
    }
    Ok(())
}

/// Takes the address out of the options.
fn address(o: &mut Flat) -> Result<Address> {
    let mut server = o.group("server");
    let (path, host, port) = (o.text("path")?, o.text("host")?, o.text("port")?);
    let number = |p: &str| p.parse().map_err(|_| Error::invalid(format!("address resolution failed for port '{p}'")));
    if path.is_some() || host.is_some() || port.is_some() {
        if !server.is_empty() {
            return Err(Error::invalid("Cannot use 'server' and path/host/port at the same time"));
        }
        return match (path, host, port) {
            (Some(_), Some(_), _) => Err(Error::invalid("path and host may not be used at the same time")),
            (_, None, Some(_)) => Err(Error::invalid("port may not be used without host")),
            (Some(path), ..) => Ok(Address::Unix(path.into())),
            (_, Some(host), port) => Ok(Address::Tcp(host, port.as_deref().map_or(Ok(PORT), number)?)),
            _ => Err(Error::invalid("NBD server address missing")),
        };
    }
    if server.is_empty() {
        return Err(Error::invalid("NBD server address missing"));
    }
    let missing = |what: &str| Error::invalid(format!("Parameter 'server.{what}' is missing"));
    let kind = server.text("type")?.ok_or_else(|| missing("type"))?;
    // The way that old names wrote it.
    let mut server = if server.iter().any(|(k, _)| k.starts_with("data.")) { server.group("data") } else { server };
    let to = match kind.as_str() {
        "unix" => {
            server.switch("abstract")?;
            Address::Unix(server.text("path")?.ok_or_else(|| missing("path"))?.into())
        }
        "inet" => {
            let host = server.text("host")?.ok_or_else(|| missing("host"))?;
            let port = server.text("port")?.ok_or_else(|| missing("port"))?;
            Address::Tcp(host, number(&port)?)
        }
        other => return Err(Error::invalid(format!("Parameter 'server.type' does not accept value '{other}'"))),
    };
    match server.iter().next() {
        Some((key, _)) => Err(Error::invalid(format!("Parameter 'server.{key}' is unexpected"))),
        None => Ok(to),
    }
}

impl Remote {
    /// Takes out of the options those that it knows, and connects.
    pub fn from_options(name: Option<&str>, o: &mut Flat, access: Access) -> Result<Self> {
        if let Some(name) = name {
            from_name(name, o)?;
        }
        let export = o.text("export")?;
        let to = address(o)?;
        let context = o.text("x-dirty-bitmap")?;
        for (text, why) in [(&export, "export name too long to send to server"), (&context, "x-dirty-bitmap query too long to send to server")] {
            if text.as_ref().is_some_and(|t| t.len() > MAX_TEXT) {
                return Err(Error::invalid(why));
            }
        }
        let shown = match (&to, &export) {
            (Address::Unix(path), Some(e)) => format!("nbd+unix:///{e}?socket={}", path.display()),
            (Address::Unix(path), None) => format!("nbd+unix://?socket={}", path.display()),
            (Address::Tcp(host, port), Some(e)) => format!("nbd://{host}:{port}/{e}"),
            (Address::Tcp(host, port), None) => format!("nbd://{host}:{port}"),
        };
        let seconds = |n: Option<u64>| Duration::from_secs(n.unwrap_or(0));
        let (reconnect, patience) = (seconds(o.number("reconnect-delay")?), seconds(o.number("open-timeout")?));
        let safe = o.switch("safe-answers")?.unwrap_or(false);
        let name = o.text("tls-hostname")?;
        let connections = o.number("connections")?.unwrap_or(1);
        if !(1..=MOST).contains(&connections) {
            return Err(Error::invalid(format!("'connections' has to be between 1 and {MOST}")));
        }
        let tls = o.text("tls-creds")?.map(|id| credentials(&id, name, &to)).transpose()?;
        let mut r = Self {
            to,
            tls,
            export: export.unwrap_or_default(),
            context: context.clone().unwrap_or_else(|| ALLOCATION.into()),
            name: shown,
            write: access.write,
            reconnect,
            safe,
            kept: Kept::new((!reconnect.is_zero()).then_some(kept::MOST)),
            full: Mutex::default(),
            begun: AtomicU64::new(0),
            flushed: AtomicU64::new(0),
            size: 0,
            link: Mutex::new(Link { client: None, lost: None }),
            now: RwLock::default(),
            others: RwLock::default(),
            blocks: RwLock::default(),
            known: Mutex::default(),
            gone: AtomicBool::new(false),
        };
        let client = r.first(patience)?;
        if context.is_some() && !client.has_status() {
            client.leave();
            return Err(Error::invalid("Could not open image: Invalid argument"));
        }
        if access.write && client.info.flags & can::READ_ONLY != 0 {
            client.leave();
            return Err(Error::new(EPERM, "NBD export is read-only"));
        }
        r.size = client.info.size.unwrap_or_default();
        let client = Arc::new(client);
        r.link().client = Some(client.clone());
        r.set(Some(client.clone()));
        if connections > 1 {
            r.add_others(&client, connections as usize - 1)?;
        }
        Ok(r)
    }

    /// Each one takes a place of the server, which may have few: that is why they are only made if somebody asks.
    fn add_others(&self, first: &Client, more: usize) -> Result<()> {
        if first.info.flags & can::MULTI == 0 {
            warn(format_args!("{}: the server does not say that several connections see the same disk, so there is only one", self.name));
            return Ok(());
        }
        // A server that has no room for more may leave them waiting without a word.
        let one = || self.connect(Some(ROOM));
        let made: Vec<_> = std::thread::scope(|s| {
            let all: Vec<_> = (0..more).map(|_| s.spawn(one)).collect();
            all.into_iter().filter_map(|t| t.join().ok()?.ok()).collect()
        });
        let same = |c: &Client| (c.info.size, c.info.flags, c.info.blocks, c.mode, c.has_status());
        if made.iter().any(|c| same(c) != same(first)) {
            made.iter().for_each(Client::leave);
            return Err(Error::invalid("The server gives another disk in another connection"));
        }
        if made.len() < more {
            warn(format_args!("{}: the server took {} connections of {}", self.name, made.len() + 1, more + 1));
        }
        *self.others.write().unwrap_or_else(PoisonError::into_inner) = made.into_iter().map(Arc::new).collect();
        Ok(())
    }

    /// The one that has least to do.
    fn lightest(&self) -> Result<Arc<Client>> {
        let first = self.client()?;
        let others = self.others.read().unwrap_or_else(PoisonError::into_inner);
        let best = others.iter().filter(|c| !c.is_broken()).min_by_key(|c| c.load());
        Ok(best.filter(|c| c.load() < first.load()).cloned().unwrap_or(first))
    }

    fn connect(&self, time: Option<Duration>) -> Result<Client> {
        let wish = Wish { export: &self.export, context: &self.context, tls: self.tls.as_ref().map(|t| t as &dyn Secure), most: Mode::Extended, time };
        Client::new(client::connect(&self.to)?, &wish)
    }

    fn first(&self, patience: Duration) -> Result<Client> {
        let (began, mut step) = (Instant::now(), 1);
        loop {
            match self.connect(None) {
                Ok(c) => return Ok(c),
                Err(e) if patience.is_zero() => return Err(e),
                Err(e) => {
                    let left = patience.saturating_sub(began.elapsed());
                    if left.is_zero() {
                        return Err(e);
                    }
                    std::thread::sleep(left.min(Duration::from_secs(step)));
                    step = (step * 2).min(16);
                }
            }
        }
    }

    #[cfg(test)]
    pub(super) fn kept(&self) -> usize {
        self.kept.bytes()
    }

    fn set(&self, c: Option<Arc<Client>>) {
        *self.now.write().unwrap_or_else(PoisonError::into_inner) = c;
    }

    fn link(&self) -> MutexGuard<'_, Link> {
        self.link.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The connection, made again if it was lost. While one thread makes it, the others wait for the lock.
    fn client(&self) -> Result<Arc<Client>> {
        if let Some(c) = &*self.now.read().unwrap_or_else(PoisonError::into_inner)
            && !c.is_broken()
        {
            return Ok(c.clone());
        }
        let mut l = self.link();
        self.here()?;
        if let Some(c) = l.client.take_if(|c| c.is_broken()) {
            l.lost.get_or_insert_with(Instant::now);
            self.set(None);
            drop(c);
        }
        if let Some(c) = &l.client {
            return Ok(c.clone());
        }
        let lost = *l.lost.get_or_insert_with(Instant::now);
        let mut step = 1;
        // They were of the server that there was.
        let others = std::mem::take(&mut *self.others.write().unwrap_or_else(PoisonError::into_inner));
        others.iter().for_each(|c| c.leave());
        let mut why = Error::code(EIO);
        loop {
            let c = self.connect(None).ok().filter(|c| {
                let same = c.info.size == Some(self.size) && !(self.write && c.info.flags & can::READ_ONLY != 0);
                if !same {
                    why = Error::new(EIO, "The server came back with another disk");
                    c.leave();
                }
                same
            });
            if let Some(c) = c
                && self.kept.replay(&c).is_ok()
            {
                self.forget();
                l.lost = None;
                let c = l.client.insert(Arc::new(c)).clone();
                self.set(Some(c.clone()));
                return Ok(c);
            }
            let left = self.reconnect.saturating_sub(lost.elapsed());
            if left.is_zero() {
                return Err(why);
            }
            std::thread::sleep(left.min(Duration::from_secs(step)));
            step = (step * 2).min(16);
        }
    }

    /// Once it was let go of, no is the answer to all, also to what would ask nothing of the server.
    fn here(&self) -> Result<()> {
        if self.gone.load(SeqCst) {
            return Err(gone());
        }
        Ok(())
    }

    /// `f` changes the disk. What it did is kept until a flush covers it.
    fn change(&self, at: u64, what: What, mut f: impl FnMut(&Client) -> std::result::Result<(), Fault>) -> Result<()> {
        self.begun.fetch_add(1, SeqCst);
        loop {
            let (era, flushes) = self.run(|c| {
                let era = self.kept.era();
                f(c)?;
                Ok((era, c.info.flags & can::FLUSH != 0))
            })?;
            // Nobody would flush it any more.
            self.here()?;
            if self.safe || !flushes {
                return Ok(());
            }
            match self.kept.add(era, at, what) {
                Added::Yes => {
                    self.flush_early();
                    return Ok(());
                }
                Added::Again => continue,
                Added::Full => {}
            }
            let _one = self.full.lock().unwrap_or_else(PoisonError::into_inner);
            match self.kept.add(era, at, what) {
                Added::Yes => return Ok(()),
                Added::Again => continue,
                Added::Full => {}
            }
            // This one has its answer too, so if the same server flushes now it does not have to be kept.
            let mark = self.kept.mark();
            match self.run(|c| c.order(cmd::FLUSH, 0, 0, 0)) {
                Ok(()) if mark.0 == era && self.kept.cover(mark) => return Ok(()),
                Ok(()) => {}
                Err(e) if self.now.read().unwrap_or_else(PoisonError::into_inner).as_ref().is_none_or(|c| c.is_broken()) => return Err(e),
                Err(_) => {
                    self.kept.lose();
                    return Ok(());
                }
            }
        }
    }

    /// Begins to make room before it is needed, so that the others go on meanwhile.
    fn flush_early(&self) {
        if !self.kept.is_half() {
            return;
        }
        let Ok(_one) = self.full.try_lock() else { return };
        let now = self.now.read().unwrap_or_else(PoisonError::into_inner).clone();
        // Whoever had the lock may have done it.
        if let Some(c) = now.filter(|_| self.kept.is_half()) {
            let mark = self.kept.mark();
            match c.order(cmd::FLUSH, 0, 0, 0) {
                Ok(()) => {
                    self.kept.cover(mark);
                }
                Err(Fault::Said(_)) => self.kept.lose(),
                // The next request sees it, and all is still kept.
                Err(Fault::Broken(_)) => {}
            }
        }
    }

    fn run<T>(&self, mut f: impl FnMut(&Client) -> std::result::Result<T, Fault>) -> Result<T> {
        loop {
            match f(&*self.lightest()?) {
                Ok(t) => return Ok(t),
                Err(Fault::Said(e)) => return Err(e),
                Err(Fault::Broken(_)) if self.reconnect.is_zero() => return Err(Error::code(EIO)),
                // `client` gives up when it has been too long.
                Err(Fault::Broken(_)) => {}
            }
        }
    }

    /// The least that can be asked for, and the largest.
    fn blocks(&self) -> Result<(u64, u64)> {
        let c = self.client()?;
        let least = c.info.blocks.map_or(if self.size.is_multiple_of(512) && !c.has_status() { 512 } else { 1 }, |b| b[0]) as u64;
        Ok((least, c.most() as u64 / least * least))
    }

    fn read_blocks(&self, mut at: u64, mut into: &mut [u8], most: u64) -> Result<()> {
        while !into.is_empty() {
            let (now, rest) = into.split_at_mut(into.len().min(most as usize));
            self.run(|c| c.read(at, now))?;
            at += now.len() as u64;
            into = rest;
        }
        Ok(())
    }

    fn write_blocks(&self, mut at: u64, from: &[u8], most: u64) -> Result<()> {
        for now in from.chunks(most as usize) {
            self.change(at, What::Data(now), |c| c.write(at, now, 0))?;
            at += now.len() as u64;
        }
        Ok(())
    }

    fn may_write(&self, at: u64, len: u64) -> Result<()> {
        self.here()?;
        if !self.write {
            return Err(Error::code(EPERM));
        }
        if at > self.size || len > self.size - at {
            return Err(Error::code(ENOSPC));
        }
        Ok(())
    }

    fn forget(&self) {
        *self.known.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }

    /// `kind` over all of it, in pieces that the server takes.
    fn order(&self, kind: u16, mut at: u64, mut len: u64, flags: u16) -> Result<()> {
        let long = self.client()?.mode == Mode::Extended;
        while len > 0 {
            let now = if long { len } else { len.min(1 << 30) };
            self.change(at, What::Order { kind, len: now, flags }, |c| c.order(kind, at, now, flags))?;
            at += now;
            len -= now;
        }
        Ok(())
    }

    fn write_zeros(&self, mut at: u64, len: u64) -> Result<()> {
        let zeros = vec![0; len.min(1 << 20) as usize];
        let end = at + len;
        while at < end {
            let now = zeros.len().min((end - at) as usize);
            self.write_any(at, &zeros[..now])?;
            at += now as u64;
        }
        Ok(())
    }

    fn write_any(&self, at: u64, from: &[u8]) -> Result<()> {
        let (least, most) = self.blocks()?;
        let end = at + from.len() as u64;
        if at.is_multiple_of(least) && end.is_multiple_of(least) {
            let _others = self.blocks.read().unwrap_or_else(PoisonError::into_inner);
            return self.write_blocks(at, from, most);
        }
        let _alone = self.blocks.write().unwrap_or_else(PoisonError::into_inner);
        let (first, last) = (at / least * least, end.next_multiple_of(least));
        let mut all = vec![0; (last - first) as usize];
        self.read_blocks(first, &mut all, most)?;
        all[(at - first) as usize..][..from.len()].copy_from_slice(from);
        self.write_blocks(first, &all, most)
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        if let Some(c) = &self.link().client {
            c.leave();
        }
        self.others.read().unwrap_or_else(PoisonError::into_inner).iter().for_each(|c| c.leave());
    }
}

impl Bytes for Remote {
    fn locks_reach(&self) -> Option<bool> {
        Some(false)
    }
    fn len(&self) -> Result<u64> {
        self.here()?;
        Ok(self.size)
    }

    fn read(&self, at: u64, into: &mut [u8]) -> Result<()> {
        self.here()?;
        let there = self.size.saturating_sub(at).min(into.len() as u64) as usize;
        let (into, beyond) = into.split_at_mut(there);
        beyond.fill(0);
        if into.is_empty() {
            return Ok(());
        }
        let (least, most) = self.blocks()?;
        let end = at + there as u64;
        if at.is_multiple_of(least) && end.is_multiple_of(least) {
            return self.read_blocks(at, into, most);
        }
        let first = at / least * least;
        let mut all = vec![0; (end.next_multiple_of(least) - first) as usize];
        self.read_blocks(first, &mut all, most)?;
        into.copy_from_slice(&all[(at - first) as usize..][..there]);
        Ok(())
    }

    fn write(&self, at: u64, from: &[u8]) -> Result<()> {
        self.may_write(at, from.len() as u64)?;
        let done = self.write_any(at, from);
        self.forget();
        done
    }

    fn zero(&self, at: u64, len: u64, how: Zeros) -> Result<()> {
        self.may_write(at, len)?;
        let (least, _) = self.blocks()?;
        let flags = self.client()?.info.flags;
        let whole = at.is_multiple_of(least) && len.is_multiple_of(least);
        if flags & can::ZEROES == 0 || !whole {
            if how.fast {
                return Err(Error::code(ENOTSUP));
            }
            let done = self.write_zeros(at, len);
            self.forget();
            return done;
        }
        if how.fast && flags & can::FAST_ZERO == 0 {
            return Err(Error::code(ENOTSUP));
        }
        let asked = if how.unmap { 0 } else { flag::NO_HOLE } | if how.fast { flag::FAST } else { 0 };
        let done = self.order(cmd::ZEROES, at, len, asked);
        self.forget();
        done
    }

    fn discard(&self, at: u64, len: u64) -> Result<()> {
        self.may_write(at, len)?;
        let (least, _) = self.blocks()?;
        let (from, to) = (at.next_multiple_of(least), (at + len) / least * least);
        if self.client()?.info.flags & can::TRIM == 0 || from >= to {
            return Ok(());
        }
        let done = self.order(cmd::TRIM, from, to - from, 0);
        self.forget();
        done
    }

    fn set_len(&self, len: u64) -> Result<()> {
        self.here()?;
        if len == self.size { Ok(()) } else { Err(Error::new(ENOTSUP, "Cannot resize NBD nodes")) }
    }

    fn reserve(&self, _from: u64, len: u64, _written: bool) -> Result<()> {
        self.here()?;
        if len <= self.size { Ok(()) } else { Err(Error::new(EINVAL, "Cannot grow NBD nodes")) }
    }

    fn let_go(&self, how: Leave) -> Result<()> {
        // Whoever is above has waited and flushed. What follows only has something to do if they did not.
        let Leave::Go = how else { return Ok(()) };
        // Most of the wait for the drive is here, while others can still use it.
        if self.kept.is_wanting() {
            self.sync()?;
        }
        let mut l = self.link();
        self.gone.store(true, SeqCst);
        self.set(None);
        // Out of there, because who has a connection already may still look for a better one.
        let others = std::mem::take(&mut *self.others.write().unwrap_or_else(PoisonError::into_inner));
        // Those that had begun end, and none begins.
        while l.client.iter().chain(&others).any(|c| Arc::strong_count(c) > 1) {
            std::thread::sleep(Duration::from_millis(1));
        }
        // Whoever has it afterwards has to find all in it. If it cannot be, it is not let go of.
        if self.kept.is_wanting() {
            let mark = self.kept.mark();
            if l.client.as_ref().is_some_and(|c| c.order(cmd::FLUSH, 0, 0, 0).is_ok()) {
                self.kept.cover(mark);
            }
            if self.kept.is_wanting() {
                *self.others.write().unwrap_or_else(PoisonError::into_inner) = others;
                self.set(l.client.clone().filter(|c| !c.is_broken()));
                self.gone.store(false, SeqCst);
                return Err(Error::code(EIO));
            }
        }
        l.client.take().into_iter().chain(others).for_each(|c| c.leave());
        Ok(())
    }

    fn sync(&self) -> Result<()> {
        self.here()?;
        // A server that cannot flush has said that there is nothing to flush.
        if !self.write {
            return Ok(());
        }
        // Who asks for it has the answer of all that it wrote, on whatever connection, and that is what the server promises to take to its disk.
        let (begun, mut said) = (self.begun.load(SeqCst), false);
        let asked = self.run(|c| {
            if c.info.flags & can::FLUSH == 0 {
                return Ok(None);
            }
            let mark = self.kept.mark();
            let done = c.order(cmd::FLUSH, 0, 0, 0);
            said = matches!(done, Err(Fault::Said(_)));
            if said && self.kept.is_wanting() {
                self.kept.lose();
            }
            done.map(|()| Some(mark))
        });
        let mark = match asked {
            // The connection is lost, and nothing was written that could have gone with it.
            Err(_) if !said && begun == self.flushed.load(SeqCst) && !self.kept.is_wanting() => return Ok(()),
            r => r?,
        };
        self.flushed.fetch_max(begun, SeqCst);
        if let Some(mark) = mark {
            // If it is of the connection of before, all has been made safe in the new one.
            self.kept.cover(mark);
        }
        if self.kept.is_lost() { Err(kept::error()) } else { Ok(()) }
    }

    fn stretch(&self, at: u64, len: u64) -> Result<(Stretch, u64)> {
        // What is not stored and is not said to be zeros has to be read.
        self.status(at, len).map(|(_, zero, len)| (if zero { Stretch::Hole } else { Stretch::Data }, len))
    }

    fn status(&self, at: u64, len: u64) -> Result<(bool, bool, u64)> {
        self.here()?;
        if at >= self.size {
            return Ok((false, true, len));
        }
        let left = len.min(self.size - at);
        if !self.client()?.has_status() {
            return Ok((true, false, left));
        }
        if let Some((from, end, what)) = *self.known.lock().unwrap_or_else(PoisonError::into_inner)
            && from <= at
            && at < end
        {
            return Ok((what.0, what.1, left.min(end - at)));
        }
        let (least, _) = self.blocks()?;
        let first = at / least * least;
        let long = self.client()?.mode == Mode::Extended;
        // More than was asked: the next question will be about what follows. But no more than what a server finds at once.
        let most = if long { 1 << 40 } else { 1 << 30 };
        let ask = (self.size - first).min(left.next_multiple_of(least).max(1 << 30)).min(most);
        let (n, flags) = self.run(|c| c.status(first, ask))?;
        // One that is not whole blocks is not good, but there are servers that send it at the end.
        let (n, flags) = if n.is_multiple_of(least) { (n, flags) } else if n > least { (n / least * least, flags) } else { (least, 0) };
        // How deep something is, is in the same numbers: 1 is this layer, and 2 one below.
        let flags = if self.context == DEPTH { flags.min(2) } else { flags };
        let what = (flags & STATE_HOLE == 0, flags & STATE_ZERO != 0);
        let end = first + n;
        *self.known.lock().unwrap_or_else(PoisonError::into_inner) = Some((first, end, what));
        Ok((what.0, what.1, left.min(end - at)))
    }

    fn stored(&self) -> Option<u64> {
        None
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn protocol(&self) -> &'static str {
        "nbd"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(name: &str) -> std::result::Result<(Address, Option<String>), String> {
        let mut o = Flat::new();
        from_name(name, &mut o).map_err(|e| e.to_string())?;
        let export = o.text("export").unwrap();
        address(&mut o).map(|a| (a, export)).map_err(|e| e.to_string())
    }

    #[test]
    fn names_in_all_their_ways() {
        let unix = |p: &str, e: Option<&str>| Ok((Address::Unix(p.into()), e.map(String::from)));
        let tcp = |h: &str, p, e: Option<&str>| Ok((Address::Tcp(h.into(), p), e.map(String::from)));
        assert_eq!(read("nbd:unix:/a/b"), unix("/a/b", None));
        assert_eq!(read("nbd:unix:/a/b:exportname=x y"), unix("/a/b", Some("x y")));
        assert_eq!(read("nbd:h:1"), tcp("h", 1, None));
        assert_eq!(read("nbd:[::1]:22:exportname=e"), tcp("::1", 22, Some("e")));
        assert_eq!(read("nbd://h"), tcp("h", PORT, None));
        assert_eq!(read("nbd://h:7/a%20b/c"), tcp("h", 7, Some("a b/c")));
        assert_eq!(read("nbd+unix:///e?socket=/s%3f"), unix("/s?", Some("e")));
        assert_eq!(read("nbd+unix://?socket=/s"), unix("/s", None));
        for bad in ["nbd+unix:///e", "nbd://", "nbd://h/x?socket=/s", "nbd+unix://h/e?socket=/s", "nbd://h/%zz", "nbd://h/%00", "nbd+foo://h"] {
            assert_eq!(read(bad), Err("No valid URL specified".into()), "{bad}");
        }
        assert_eq!(read("nbd:"), Err("NBD server address missing".into()));
        assert!(read("nbd:h").is_err() && read("nbd:h:x").is_err());
    }
}
