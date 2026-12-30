// Spec: docs/engine-specs/vhost-user-front.md
//! What the machine says to the process that serves a device, and in which order. It holds the talk of one connection: when that breaks, everything here is thrown away and another one begins.
//!
//! The addresses that the other one is given are those of the guest, and not where the memory is in this program: it does not need to know that.
use crate::log::Log;
use crate::wire::{Body, Broken, Message, NOTES, PROTOCOL, Reading, Wire, ask, can, says, wait};
use oxhive_engine_base::Shared;
use rustix::event::{EventfdFlags, eventfd};
use rustix::fs::fstat;
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A piece of the memory of the guest that the other one may see: from which address on, how much, and of which file and from where in it. Never what is not memory of the guest.
#[derive(Clone, Debug)]
pub struct Room {
    pub start: u64,
    pub len: u64,
    pub file: Arc<OwnedFd>,
    pub from: u64,
}
impl PartialEq for Room {
    fn eq(&self, o: &Room) -> bool {
        (self.start, self.len, self.from) == (o.start, o.len, o.from) && Arc::ptr_eq(&self.file, &o.file)
    }
}

/// So many pieces fit in the message that has all of them.
const TABLE: usize = 8;
/// What is agreed on, if the other one has it. Neither the bells inside of the messages, nor the number that is of Xen, nor what this program would not know how to answer.
const AGREES: u64 = can::QUEUES | can::LOG | can::ANSWERS | can::SAYS | can::CONFIG | can::UNDER_WAY | can::PIECES | can::STATUS;

/// The two files of a queue: with one it is told that the guest rang, and with the other one it says that it gave something back.
pub struct Bells {
    pub rang: File,
    pub gave: File,
}
impl Bells {
    pub fn new() -> std::io::Result<Bells> {
        let one = || -> std::io::Result<File> { Ok(File::from(eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK)?)) };
        Ok(Bells { rang: one()?, gave: one()? })
    }
    pub fn ring(mut file: &File) {
        // One that is full says it already.
        let _ = file.write(&1u64.to_ne_bytes());
    }
    pub fn hush(mut file: &File) -> bool {
        file.read(&mut [0; 8]).is_ok()
    }
}

/// Where the other one notes what it has under way, so that another one after it knows. It is not looked at here.
#[derive(Clone)]
pub struct UnderWay {
    file: Arc<OwnedFd>,
    len: u64,
    from: u64,
    queues: u16,
    size: u16,
}

pub struct Front {
    wire: Wire,
    /// By where it says things by itself.
    says: Option<Wire>,
    /// What it offers of the device, and what was agreed on of the protocol.
    pub features: u64,
    protocol: u64,
    /// It takes so many pieces of memory.
    pieces: u64,
    rooms: Vec<Room>,
    /// The queues that it has, by number.
    running: Vec<u16>,
    /// Its configuration may be another one now.
    pub changed: bool,
    /// How long it has for each answer.
    time: Duration,
}

impl Front {
    /// Gets to know the other one. `queues`: how many the device has.
    pub fn new(stream: UnixStream, queues: u16, time: Duration) -> Result<Front, Broken> {
        let mut f = Front { wire: Wire::new(stream), says: None, features: 0, protocol: 0, pieces: TABLE as u64, rooms: Vec::new(), running: Vec::new(), changed: false, time };
        f.features = f.number(ask::GET_FEATURES)?;
        if f.features & PROTOCOL != 0 {
            let protocol = f.number(ask::GET_PROTOCOL_FEATURES)? & AGREES;
            f.say(ask::SET_PROTOCOL_FEATURES, &Body::default().u64(protocol), &[])?;
            f.protocol = protocol;
        }
        let has = if f.can(can::QUEUES) { f.number(ask::GET_QUEUE_NUM)? } else { 1.max(u64::from(queues)) };
        if has < queues.into() {
            return Err(Broken::Wrong(format!("The maximum number of queues supported by the backend is {has}")));
        }
        if f.can(can::PIECES) {
            f.pieces = f.number(ask::GET_MAX_MEM_SLOTS)?.min(512);
        }
        if f.can(can::SAYS) {
            let (ours, theirs) = UnixStream::pair()?;
            f.say(ask::SET_BACKEND_REQ_FD, &Body::default(), &[theirs.as_fd()])?;
            f.says = Some(Wire::new(ours));
        }
        f.say(ask::SET_OWNER, &Body::default(), &[])?;
        Ok(f)
    }
    pub fn can(&self, what: u64) -> bool {
        self.protocol & what != 0
    }
    /// It can note what it writes.
    pub fn notes(&self) -> bool {
        self.can(can::LOG) && self.features & NOTES != 0
    }
    /// What has to be looked at while nothing is asked: it said something, or it went away.
    pub fn files(&self) -> (BorrowedFd<'_>, Option<BorrowedFd<'_>>) {
        (self.wire.as_fd(), self.says.as_ref().map(|s| s.as_fd()))
    }
    pub fn stream(&self) -> &UnixStream {
        self.wire.stream()
    }

    fn until(&self) -> Instant {
        Instant::now() + self.time
    }
    /// The answer to what was just asked. What it says by itself meanwhile is heard too, or both would wait for each other.
    fn answer(&mut self, kind: u32, until: Instant) -> Result<Message, Broken> {
        loop {
            let there = wait(&[Some(self.wire.as_fd()), self.says.as_ref().map(|s| s.as_fd())].into_iter().flatten().collect::<Vec<_>>(), Some(until))?;
            if there.get(1) == Some(&true) {
                self.hear();
            }
            if !there[0] {
                if Instant::now() >= until {
                    return Err(Broken::Late);
                }
                continue;
            }
            let m = self.wire.take(until)?;
            if !m.is_answer() {
                return Err(Broken::Wrong(format!("Failed to read msg header. Flags {:#x} instead of 0x5.", m.flags)));
            }
            if m.kind != kind {
                return Err(Broken::Wrong(format!("Received unexpected msg type. Expected {kind} received {}", m.kind)));
            }
            return Ok(m);
        }
    }
    fn asks(&mut self, kind: u32, body: &Body, until: Instant) -> Result<Message, Broken> {
        self.wire.send(kind, false, false, body, &[], until)?;
        self.answer(kind, until)
    }
    fn number(&mut self, kind: u32) -> Result<u64, Broken> {
        let until = self.until();
        let m = self.asks(kind, &Body::default(), until)?;
        if m.body.len() != 8 {
            return Err(Broken::Wrong("Received bad msg size.".into()));
        }
        Reading(&m.body).u64()
    }
    fn say(&mut self, kind: u32, body: &Body, files: &[BorrowedFd<'_>]) -> Result<(), Broken> {
        self.wire.send(kind, false, false, body, files, self.until())
    }
    /// The same, and it has been done when this ends.
    fn sure(&mut self, kind: u32, body: &Body, files: &[BorrowedFd<'_>]) -> Result<(), Broken> {
        let (until, wants) = (self.until(), self.can(can::ANSWERS));
        self.wire.send(kind, false, wants, body, files, until)?;
        if !wants {
            // It reads them in their order, so the answer to this one comes after.
            return self.number(ask::GET_FEATURES).map(|_| ());
        }
        let m = self.answer(kind, until)?;
        match Reading(&m.body).u64()? {
            0 => Ok(()),
            n => Err(Broken::Wrong(format!("it refused the message {kind}, with the number {n}"))),
        }
    }

    /// Hears what it says by itself. Only that its configuration changed is of interest.
    pub fn hear(&mut self) {
        let until = self.until();
        let Some(way) = &self.says else { return };
        let good = way.take(until).and_then(|m| {
            let known = m.kind == says::CONFIG_CHANGE;
            self.changed |= known;
            if m.wants_answer() { way.send(m.kind, true, false, &Body::default().u64((!known).into()), &[], until) } else { Ok(()) }
        });
        if good.is_err() {
            // The device goes on without it.
            self.says = None;
        }
    }

    /// `len` bytes of its configuration. `None` if it has none to give.
    pub fn config(&mut self, len: u32) -> Result<Option<Vec<u8>>, Broken> {
        self.changed = false;
        if !self.can(can::CONFIG) {
            return Ok(None);
        }
        let until = self.until();
        let m = self.asks(ask::GET_CONFIG, &Body::default().u32(0).u32(len).u32(0).bytes(&vec![0; len as usize]), until)?;
        // It has the same head, and nothing after it if it could not.
        match m.body.len() {
            n if n == 12 + len as usize => Ok(Some(m.body[12..].to_vec())),
            0 | 12 => Ok(None),
            _ => Err(Broken::Wrong("Received bad msg size.".into())),
        }
    }
    pub fn write_config(&mut self, at: u32, bytes: &[u8]) -> Result<(), Broken> {
        if !self.can(can::CONFIG) {
            return Err(Broken::Wrong("it has no configuration".into()));
        }
        self.sure(ask::SET_CONFIG, &Body::default().u32(at).u32(bytes.len() as u32).u32(0).bytes(bytes), &[])
    }

    fn piece(r: &Room) -> Body {
        Body::default().u64(r.start).u64(r.len).u64(r.start).u64(r.from)
    }
    /// The memory of the guest. Only with no queue running.
    fn memory(&mut self, rooms: &[Room]) -> Result<(), Broken> {
        if self.rooms == rooms {
            return Ok(());
        }
        if rooms.is_empty() || rooms.len() as u64 > self.pieces {
            return Err(Broken::Wrong(format!("the guest has {} pieces of memory, and it takes {}", rooms.len(), self.pieces)));
        }
        if !self.can(can::PIECES) {
            let head = Body::default().u32(rooms.len() as u32).u32(0);
            let body = rooms.iter().fold(head, |all, r| all.bytes(&Self::piece(r).0));
            let files: Vec<_> = rooms.iter().map(|r| r.file.as_fd()).collect();
            self.sure(ask::SET_MEM_TABLE, &body, &files)?;
        } else {
            for old in std::mem::take(&mut self.rooms) {
                if !rooms.contains(&old) {
                    self.sure(ask::REM_MEM_REG, &Body::default().u64(0).bytes(&Self::piece(&old).0), &[])?;
                } else {
                    self.rooms.push(old);
                }
            }
            for new in rooms {
                if !self.rooms.contains(new) {
                    self.sure(ask::ADD_MEM_REG, &Body::default().u64(0).bytes(&Self::piece(new).0), &[new.file.as_fd()])?;
                }
            }
        }
        self.rooms = rooms.to_vec();
        Ok(())
    }

    /// Whether each part of the queues is whole in one piece of what is shared: the guest chose where they are.
    fn good(rooms: &[Room], packed: bool, q: &Shared) -> bool {
        let n = u64::from(q.size);
        let inside = |at: u64, len: u64| rooms.iter().any(|r| at >= r.start && len <= r.len && at - r.start <= r.len - len);
        let (driver, device) = if packed { (4, 4) } else { (6 + 2 * n, 6 + 8 * n) };
        n > 0 && q.table.is_multiple_of(16) && inside(q.table, 16 * n) && inside(q.driver, driver) && inside(q.device, device)
    }

    /// Gives it the queues. `under_way`: what the one before it had, or nothing; then it is asked for a new one, if it has that. What it writes is noted in `log`, if there is one.
    pub fn start(&mut self, features: u64, queues: &[Shared], bells: &[Bells], rooms: &[Room], log: Option<&Log>, under_way: &mut Option<UnderWay>) -> Result<(), Broken> {
        let packed = features >> 34 & 1 == 1;
        if let Some(q) = queues.iter().find(|q| !Self::good(rooms, packed, q) || usize::from(q.number) >= bells.len()) {
            return Err(Broken::Wrong(format!("the queue {} is not whole in the memory of the guest", q.number)));
        }
        if self.can(can::UNDER_WAY) {
            self.area(bells.len() as u16, queues.iter().map(|q| q.size).max().unwrap_or(0), under_way)?;
        }
        let own = if self.features & PROTOCOL != 0 { PROTOCOL } else { 0 } | if log.is_some() { NOTES } else { 0 };
        self.say(ask::SET_FEATURES, &Body::default().u64(features | own), &[])?;
        self.memory(rooms)?;
        if let Some(log) = log {
            let (until, body) = (self.until(), Body::default().u64(log.len()).u64(0));
            self.wire.send(ask::SET_LOG_BASE, false, false, &body, &[log.as_fd()], until)?;
            self.answer(ask::SET_LOG_BASE, until)?;
        }
        for q in queues {
            let (n, b) = (u32::from(q.number), &bells[usize::from(q.number)]);
            let two = |value: u32| Body::default().u32(n).u32(value);
            self.say(ask::SET_VRING_NUM, &two(q.size.into()), &[])?;
            self.say(ask::SET_VRING_BASE, &two(q.next), &[])?;
            // The place for its own notes is the one that it writes.
            let at = two(log.is_some().into()).u64(q.table).u64(q.device).u64(q.driver).u64(if log.is_some() { q.device } else { 0 });
            self.say(ask::SET_VRING_ADDR, &at, &[])?;
            // From this one on it may begin.
            self.running.push(q.number);
            self.say(ask::SET_VRING_CALL, &Body::default().u64(n.into()), &[b.gave.as_fd()])?;
            self.say(ask::SET_VRING_KICK, &Body::default().u64(n.into()), &[b.rang.as_fd()])?;
        }
        if self.features & PROTOCOL != 0 {
            for q in queues {
                self.sure(ask::SET_VRING_ENABLE, &Body::default().u32(q.number.into()).u32(1), &[])?;
            }
        }
        if self.can(can::STATUS) {
            self.say(ask::SET_STATUS, &Body::default().u64(0xf), &[])?;
        }
        self.sure_of_all()?;
        // There may be something in them already, and the guest may be waiting for what was given back before.
        for q in queues {
            Bells::ring(&bells[usize::from(q.number)].rang);
            Bells::ring(&bells[usize::from(q.number)].gave);
        }
        Ok(())
    }
    fn sure_of_all(&mut self) -> Result<(), Broken> {
        self.number(ask::GET_FEATURES).map(|_| ())
    }
    fn area(&mut self, queues: u16, size: u16, under_way: &mut Option<UnderWay>) -> Result<(), Broken> {
        let of = |u: &UnderWay| Body::default().u64(u.len).u64(u.from).u16(u.queues).u16(u.size).u32(0);
        if under_way.is_none() {
            let (until, none) = (self.until(), Body::default().u64(0).u64(0).u16(queues).u16(size).u32(0));
            let mut m = self.asks(ask::GET_INFLIGHT_FD, &none, until)?;
            let mut r = Reading(&m.body);
            let (len, from) = (r.u64()?, r.u64()?);
            let file = m.files.pop().ok_or_else(|| Broken::Wrong("it gave no file for what is under way".into()))?;
            let there = fstat(&file)?.st_size as u64;
            if len == 0 || from.checked_add(len).is_none_or(|end| end > there) {
                return Err(Broken::Wrong("the memory for what is under way is shorter than it says".into()));
            }
            *under_way = Some(UnderWay { file: file.into(), len, from, queues, size });
        }
        let Some(u) = under_way.as_ref() else { return Ok(()) };
        let (body, file) = (of(u), u.file.clone());
        self.say(ask::SET_INFLIGHT_FD, &body, &[file.as_fd()])
    }

    /// Takes the queues back: it has finished what it took, and touches nothing more. How far each one got, in the order in which they were given.
    pub fn stop(&mut self, limit: Duration) -> Result<Vec<u32>, Broken> {
        let until = Instant::now() + limit;
        if self.features & PROTOCOL != 0 {
            for n in self.running.clone() {
                self.say(ask::SET_VRING_ENABLE, &Body::default().u32(n.into()).u32(0), &[])?;
            }
        }
        let mut places = Vec::new();
        for n in self.running.clone() {
            let m = self.asks(ask::GET_VRING_BASE, &Body::default().u32(n.into()).u32(0), until)?;
            let mut r = Reading(&m.body);
            if r.u32()? != u32::from(n) {
                return Err(Broken::Wrong("it told the place of another queue".into()));
            }
            places.push(r.u32()?);
        }
        self.running.clear();
        if self.can(can::STATUS) {
            self.say(ask::SET_STATUS, &Body::default().u64(0), &[])?;
        }
        Ok(places)
    }
    /// It has some queue, and may be writing.
    pub fn runs(&self) -> bool {
        !self.running.is_empty()
    }
}
