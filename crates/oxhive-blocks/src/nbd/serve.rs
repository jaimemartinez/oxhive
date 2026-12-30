// Spec: docs/engine-specs/NBD.md
//! A connection that is being served. Its threads take turns to read: the one that has just read a request gives the turn to another and
//! attends it itself, from the socket to the socket, so that nothing goes from hand to hand.

use super::export::{Export, is_zero};
use super::greet::Agreed;
use super::proto::{self, MAX_DATA, MAX_DEPTH, MAX_EXTENTS, Mode, Put, Request, cmd, errno, flag, part};
use super::room::{Guest, Lease, Room, Way};
use super::stream::{Input, Stream};
use crate::Error;
use crate::error::strerror;
use crate::node::Zeros;
use std::io::{self, IoSlice};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// A read is sent in pieces of this size, so that a long one does not need as much memory.
const PIECE: usize = 1 << 20;
/// Up to here it is cheaper to read than to ask whether there is something to read.
const SMALL: u64 = 128 << 10;
/// A thread with nothing to do for this long goes away.
const IDLE: Duration = Duration::from_secs(5);
const STACK: usize = 512 << 10;

/// It is told why, if it was not the client who said that it was leaving.
type Ended = Box<dyn FnOnce(Option<String>) + Send>;

pub struct Link {
    stream: Arc<dyn Stream>,
    export: Arc<Export>,
    mode: Mode,
    contexts: Vec<u32>,
    guest: Guest,
    /// Only who has the turn takes it.
    input: Mutex<Input>,
    /// Who has it is sending a whole message.
    output: Mutex<()>,
    crew: Mutex<Crew>,
    turn: Condvar,
    /// Called once, when there is no thread left, with what went wrong.
    ended: Mutex<Option<Ended>>,
}

#[derive(Default)]
struct Crew {
    all: usize,
    idle: usize,
    /// Somebody has the turn.
    reading: bool,
    /// No more requests are read.
    over: bool,
    why: Option<String>,
}

/// A request that was read, and is still to be attended.
struct Work<'a> {
    r: Request,
    /// The data of a write, or the contexts that are wanted of the status.
    data: Option<Lease<'a>>,
    /// It is refused already.
    refused: Option<Refusal>,
}

struct Refusal {
    code: u32,
    why: String,
}

impl Refusal {
    fn new(code: u32, why: impl Into<String>) -> Self {
        Self { code, why: why.into() }
    }

    fn disk(what: &str, e: &Error) -> Self {
        Self::new(errno::to_wire(e.code), format!("{what}: {}", strerror(e.code)))
    }
}

enum Next<'a> {
    Work(Work<'a>),
    /// To be answered, and nothing else can be read.
    Last(Work<'a>),
    End(Option<String>),
}

/// Attends the connection from this thread, and from others that it makes. It comes back when this one is not needed.
pub fn serve(agreed: Agreed, room: &Arc<Room>, ended: impl FnOnce(Option<String>) + Send + 'static) {
    let Agreed { stream, input, export, mode, contexts } = agreed;
    let link = Arc::new(Link {
        guest: room.enter(stream.clone()),
        stream,
        export,
        mode,
        contexts,
        input: Mutex::new(input),
        output: Mutex::new(()),
        crew: Mutex::new(Crew { all: 1, ..Crew::default() }),
        turn: Condvar::new(),
        ended: Mutex::new(Some(Box::new(ended))),
    });
    link.work();
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A thread of the connection. The last one closes it.
struct Member<'a>(&'a Link);

impl Drop for Member<'_> {
    fn drop(&mut self) {
        let mut crew = lock(&self.0.crew);
        crew.all -= 1;
        if std::thread::panicking() {
            crew.over = true;
            crew.why.get_or_insert_with(|| "the request made the server fail".into());
            self.0.turn.notify_all();
            self.0.stream.hang();
        }
        if crew.all > 0 {
            return;
        }
        let why = crew.why.take();
        drop(crew);
        self.0.stream.close();
        let ended = lock(&self.0.ended).take();
        if let Some(ended) = ended {
            ended(why);
        }
    }
}

impl Link {
    fn work(self: &Arc<Self>) {
        let _member = Member(self);
        while self.wait_turn() {
            let next = self.read(&mut lock(&self.input));
            match next {
                Next::Work(work) => {
                    self.pass_turn();
                    self.attend(work);
                }
                Next::Last(work) => {
                    let why = work.refused.as_ref().map(|r| r.why.clone());
                    self.attend(work);
                    self.end(why);
                }
                Next::End(why) => self.end(why),
            }
        }
    }

    /// False: this thread is not needed any more.
    fn wait_turn(&self) -> bool {
        let mut crew = lock(&self.crew);
        loop {
            if crew.over {
                return false;
            }
            if !crew.reading {
                crew.reading = true;
                return true;
            }
            crew.idle += 1;
            let (c, late) = self.turn.wait_timeout(crew, IDLE).unwrap_or_else(PoisonError::into_inner);
            crew = c;
            crew.idle -= 1;
            // Whoever has the turn is waiting for a request, and will be able to make others.
            if late.timed_out() && crew.reading && !crew.over {
                if crew.idle == 0 {
                    self.guest.room().trim();
                }
                return false;
            }
        }
    }

    fn pass_turn(self: &Arc<Self>) {
        let mut crew = lock(&self.crew);
        crew.reading = false;
        if crew.idle > 0 {
            drop(crew);
            self.turn.notify_one();
        } else if crew.all < MAX_DEPTH {
            crew.all += 1;
            drop(crew);
            let link = self.clone();
            // If the system gives no more threads, this one goes on reading when it has answered.
            if std::thread::Builder::new().stack_size(STACK).spawn(move || link.work()).is_err() {
                lock(&self.crew).all -= 1;
            }
        }
    }

    fn end(&self, why: Option<String>) {
        let mut crew = lock(&self.crew);
        crew.over = true;
        if crew.why.is_none() {
            crew.why = why;
        }
        drop(crew);
        self.turn.notify_all();
    }

    fn read(&self, input: &mut Input) -> Next<'_> {
        let stream = &*self.stream;
        let r = match input.next(stream, Request::size(self.mode)) {
            Ok(None) => return Next::End(None),
            Ok(Some(b)) => match Request::read(self.mode, b) {
                Ok(r) => r,
                Err(magic) => return Next::End(Some(format!("invalid magic (got 0x{magic:x}, expected 0x{:x})", Request::magic(self.mode)))),
            },
            Err(e) => return Next::End(lost("read", e)),
        };
        if r.kind == cmd::DISC {
            return Next::End(None);
        }
        let write = r.kind == cmd::WRITE;
        let carries = write || (self.mode == Mode::Extended && r.flags & flag::PAYLOAD != 0);
        let mut work = Work { r, data: None, refused: None };
        if (matches!(r.kind, cmd::READ | cmd::WRITE | cmd::CACHE) || carries) && r.len > MAX_DATA as u64 {
            work.refused = Some(Refusal::new(errno::EINVAL, format!("len ({}) is larger than max len ({MAX_DATA})", r.len)));
            return if carries { Next::Last(work) } else { Next::Work(work) };
        }
        if !carries || r.len == 0 {
            return Next::Work(work);
        }
        // Of the status, no more than one number for each context.
        let wanted = write || (r.kind == cmd::STATUS && r.len <= 8 + 4 * self.contexts.len() as u64);
        let got = if wanted {
            let mut data = self.guest.take(r.len as usize);
            self.guest.waits(Way::In);
            let got = input.fill(stream, &mut data, &mut || self.guest.waits(Way::In));
            self.guest.goes_on(Way::In);
            work.data = Some(data);
            got
        } else {
            input.skip(stream, r.len)
        };
        match got {
            Ok(()) => Next::Work(work),
            Err(e) => Next::End(lost("read", e)),
        }
    }

    fn attend(&self, mut work: Work) {
        let r = work.r;
        let refused = work.refused.take().or_else(|| self.check(&r).err());
        let done = match refused {
            Some(no) => self.refuse(&r, &no),
            None => match r.kind {
                cmd::READ => self.send_data(&r),
                cmd::STATUS => self.send_status(&r, work.data.as_deref()),
                _ => {
                    let result = self.change(&r, work.data.as_deref().unwrap_or(&[]));
                    // The others can use its memory while this is on its way.
                    drop(work.data.take());
                    match result {
                        Ok(()) => self.part(&r, part::DONE, part::NONE, &[], &[]),
                        Err(no) => self.refuse(&r, &no),
                    }
                }
            },
        };
        self.export.served.fetch_add(1, Relaxed);
        if let Err(e) = done {
            // The other side has gone, or takes nothing: nobody waits for what is left.
            self.end(lost("send reply", e));
            self.stream.hang();
        }
    }

    /// Whether it can be done at all.
    fn check(&self, r: &Request) -> Result<(), Refusal> {
        let (size, extended) = (self.export.size(), self.mode == Mode::Extended);
        let allowed = match r.kind {
            cmd::READ if self.mode >= Mode::Structured => flag::DF,
            cmd::WRITE if extended => flag::PAYLOAD,
            cmd::READ | cmd::WRITE | cmd::FLUSH | cmd::TRIM | cmd::CACHE => 0,
            cmd::ZEROES => flag::NO_HOLE | flag::FAST,
            cmd::STATUS if extended && !self.contexts.is_empty() => flag::ONE | flag::PAYLOAD,
            cmd::STATUS => flag::ONE,
            n => return Err(Refusal::new(errno::EINVAL, format!("invalid request type ({n}) received"))),
        } | flag::FUA;
        let writes = matches!(r.kind, cmd::WRITE | cmd::TRIM | cmd::ZEROES);
        if writes && !self.export.writable() {
            return Err(Refusal::new(errno::EPERM, "Export is read-only"));
        }
        let listed = r.kind == cmd::STATUS && extended && r.flags & flag::PAYLOAD != 0;
        if r.kind != cmd::FLUSH && !listed && (r.at > size || r.len > size - r.at) {
            let code = if matches!(r.kind, cmd::WRITE | cmd::ZEROES) { errno::ENOSPC } else { errno::EINVAL };
            return Err(Refusal::new(code, past_end(r.at, r.len, size)));
        }
        if r.flags & !allowed != 0 {
            return Err(Refusal::new(errno::EINVAL, format!("unsupported flags for command {} (got 0x{:x})", cmd::name(r.kind), r.flags)));
        }
        Ok(())
    }

    fn change(&self, r: &Request, data: &[u8]) -> Result<(), Refusal> {
        let (e, fua) = (&*self.export, r.flags & flag::FUA != 0);
        let (what, result) = match r.kind {
            cmd::WRITE => ("writing to file failed", if data.is_empty() { Ok(()) } else { e.write(r.at, data, fua) }),
            cmd::FLUSH => ("flush failed", e.flush()),
            cmd::ZEROES => ("writing to file failed", if r.len == 0 { Ok(()) } else { {
                let how = Zeros { unmap: r.flags & flag::NO_HOLE == 0, fast: r.flags & flag::FAST != 0 };
                e.zero(r.at, r.len, how, fua)
            } }),
            cmd::TRIM => ("discard failed", if r.len == 0 { Ok(()) } else { e.discard(r.at, r.len, fua) }),
            _ => ("caching data failed", self.read_ahead(r)),
        };
        result.map_err(|e| Refusal::disk(what, &e))
    }

    fn read_ahead(&self, r: &Request) -> crate::Result<()> {
        if r.len == 0 {
            return Ok(());
        }
        let mut into = self.guest.take((r.len as usize).min(256 << 10));
        let (mut at, end) = (r.at, r.at + r.len);
        while at < end {
            let n = into.len().min((end - at) as usize);
            self.export.read(at, &mut into[..n])?;
            at += n as u64;
        }
        Ok(())
    }

    fn send_data(&self, r: &Request) -> io::Result<()> {
        let failed = |e: Error| Refusal::disk("reading from file failed", &e);
        if r.flags & flag::FUA != 0
            && let Err(e) = self.export.flush()
        {
            return self.refuse(r, &Refusal::disk("flush failed", &e));
        }
        if r.len == 0 {
            return self.part(r, part::DONE, part::NONE, &[], &[]);
        }
        if self.mode == Mode::Simple {
            let mut into = self.guest.take(r.len as usize);
            return match self.export.read(r.at, &mut into) {
                Ok(()) => self.simple(r, 0, &into),
                Err(e) => self.refuse(r, &failed(e)),
            };
        }
        let whole = r.flags & flag::DF != 0;
        let (mut at, end) = (r.at, r.at + r.len);
        let mut into: Option<Lease> = None;
        // Until where it is known that there is data.
        let mut data = if whole || r.len <= SMALL { end } else { at };
        while at < end {
            if at == data {
                // If it cannot be known, reading will tell what is wrong.
                let (zero, len) = self.export.zeros(at, end - at).unwrap_or((false, end - at));
                data += len;
                if zero {
                    self.hole(r, at, len, data == end)?;
                    at = data;
                    continue;
                }
            }
            let n = if whole { r.len } else { (data - at).min(PIECE as u64) };
            let size = if whole { r.len } else { r.len.min(PIECE as u64) } as usize;
            let into = &mut into.get_or_insert_with(|| self.guest.take(size))[..n as usize];
            // The parts that went before are good, and the client is told of this one.
            if let Err(e) = self.export.read(at, into) {
                return self.refuse(r, &failed(e));
            }
            if !whole && is_zero(into) {
                self.hole(r, at, n, at + n == end)?;
            } else {
                self.part(r, if at + n == end { part::DONE } else { 0 }, part::DATA, &at.to_be_bytes(), into)?;
            }
            at += n;
        }
        Ok(())
    }

    fn hole(&self, r: &Request, at: u64, len: u64, last: bool) -> io::Result<()> {
        let mut b = Put::<12>::default();
        b.u64(at).u32(len as u32);
        self.part(r, if last { part::DONE } else { 0 }, part::HOLE, b.done(), &[])
    }

    fn send_status(&self, r: &Request, list: Option<&[u8]>) -> io::Result<()> {
        let bad = |why: &str| Refusal::new(errno::EINVAL, why);
        let mut len = r.len;
        let mut chosen = None;
        if self.mode == Mode::Extended && r.flags & flag::PAYLOAD != 0 {
            let Some((of, ids)) = list.and_then(|b| b.split_at_checked(8)).filter(|(_, ids)| ids.len() % 4 == 0) else {
                return self.refuse(r, &bad("CMD_BLOCK_STATUS payload not valid"));
            };
            len = proto::u64_at(of, 0);
            let ids: Vec<u32> = ids.as_chunks::<4>().0.iter().map(|b| u32::from_be_bytes(*b)).collect();
            if ids.iter().enumerate().any(|(i, id)| ids[..i].contains(id) || !self.contexts.contains(id)) {
                return self.refuse(r, &bad("CMD_BLOCK_STATUS payload not valid"));
            }
            let size = self.export.size();
            if r.at > size || len > size - r.at {
                return self.refuse(r, &bad(&past_end(r.at, len, size)));
            }
            chosen = Some(self.contexts.iter().copied().filter(|c| ids.contains(c)).collect::<Vec<_>>());
        }
        if len == 0 {
            return self.refuse(r, &bad("need non-zero length"));
        }
        let contexts = chosen.as_ref().unwrap_or(&self.contexts);
        if contexts.is_empty() {
            return self.refuse(r, &bad("CMD_BLOCK_STATUS not negotiated"));
        }
        let long = self.mode == Mode::Extended;
        let each = if long { 16 } else { 8 };
        // Whoever asks for very little cannot get many. The one more is for the place where a stretch is cut.
        let most = if r.flags & flag::ONE != 0 { 1 } else { MAX_EXTENTS.min((len / self.export.align() as u64).min(MAX_EXTENTS as u64) as usize).max(1) };
        let mut into = self.guest.take(most * each);
        for (i, &context) in contexts.iter().enumerate() {
            let mut count = 0;
            let result = self.export.extents(context, r.at, len, most, &mut |(len, flags)| {
                let place = &mut into[count * each..(count + 1) * each];
                if long {
                    place[..8].copy_from_slice(&len.to_be_bytes());
                    place[8..].copy_from_slice(&(flags as u64).to_be_bytes());
                } else {
                    place[..4].copy_from_slice(&(len as u32).to_be_bytes());
                    place[4..].copy_from_slice(&flags.to_be_bytes());
                }
                count += 1;
            });
            // An error is the end: nothing goes after the last part.
            if let Err(e) = result {
                return self.refuse(r, &Refusal::disk("can't get block status", &e));
            }
            let mut head = Put::<8>::default();
            head.u32(context);
            if long {
                head.u32(count as u32);
            }
            let flags = if i + 1 == contexts.len() { part::DONE } else { 0 };
            self.part(r, flags, if long { part::LONG_STATUS } else { part::STATUS }, head.done(), &into[..count * each])?;
        }
        Ok(())
    }

    fn refuse(&self, r: &Request, no: &Refusal) -> io::Result<()> {
        if self.mode == Mode::Simple {
            return self.simple(r, no.code, &[]);
        }
        let mut b = Put::<6>::default();
        b.u32(no.code).u16(no.why.len() as u16);
        self.part(r, part::DONE, part::ERROR, b.done(), no.why.as_bytes())
    }

    fn simple(&self, r: &Request, code: u32, data: &[u8]) -> io::Result<()> {
        let mut b = Put::<16>::default();
        b.u32(proto::SIMPLE_REPLY).u32(code).u64(r.cookie);
        self.send(&mut [IoSlice::new(b.done()), IoSlice::new(data)])
    }

    fn part(&self, r: &Request, flags: u16, kind: u16, head: &[u8], data: &[u8]) -> io::Result<()> {
        if self.mode == Mode::Simple {
            return self.simple(r, 0, &[]);
        }
        let len = (head.len() + data.len()) as u32;
        let mut b = Put::<48>::default();
        if self.mode == Mode::Extended {
            b.u32(proto::LONG_PART).u16(flags).u16(kind).u64(r.cookie).u64(r.at).u64(len as u64);
        } else {
            b.u32(proto::PART).u16(flags).u16(kind).u64(r.cookie).u32(len);
        }
        b.all(head);
        self.send(&mut [IoSlice::new(b.done()), IoSlice::new(data)])
    }

    fn send(&self, parts: &mut [IoSlice]) -> io::Result<()> {
        let _whole = lock(&self.output);
        self.guest.waits(Way::Out);
        let sent = self.stream.send_with(parts, &mut || self.guest.waits(Way::Out));
        self.guest.goes_on(Way::Out);
        sent
    }
}

fn past_end(at: u64, len: u64, size: u64) -> String {
    format!("operation past EOF; From: {at}, Len: {len}, Size: {size}")
}

/// What is told of a connection that broke. One that was cut on purpose is not told.
fn lost(what: &str, e: io::Error) -> Option<String> {
    use io::ErrorKind::*;
    match e.kind() {
        ConnectionReset | BrokenPipe | NotConnected => None,
        UnexpectedEof => Some(format!("Failed to {what}: Unexpected end-of-file before all data were read")),
        _ => Some(format!("Failed to {what}: {}", Error::from(e))),
    }
}
