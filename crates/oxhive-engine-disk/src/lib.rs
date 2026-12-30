// Own
//! The outside of a device that is a disk: what the device asks is done with a [`Node`], in threads of its own. No processor and no device waits for a drive, however late it answers, or if it never does.
//!
//! - What a device forgets does not touch the memory of the guest from then on, and nothing that is asked later begins until it has ended: so an old write never comes after a new one.
//! - What goes wrong is told to the device, or kept until somebody says to try again, with the machine stopped by whoever is told ([`Trouble`]).
#![forbid(unsafe_code)]
use oxhive_blocks::error::code::{EIO, ENOMEDIUM, ENOSPC};
use oxhive_blocks::node::{Node, Zeros};
use oxhive_engine_base::{Answer, Back, Machine, Memory, Outside, Pieces, Request, Slot, Tell, Token};
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

#[cfg(test)]
mod tests;

/// The most that one thread has in its own memory at once. What is longer is done in parts.
const PART: usize = 1 << 20;
/// Where the memory of a thread begins, so that a drive without cache can use it as it is.
const ALIGN: usize = 4096;
/// The longest request whose bytes go with it, and not in the memory of the guest: what a drive gives by program, or raw from a CD, is far less.
const CARRIED: usize = 256 << 10;
/// A thread without work ends after this, if it is not the last one.
const IDLE: Duration = Duration::from_secs(10);

/// What to do with an error of the drive.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum On {
    /// The guest is told.
    #[default]
    Say,
    /// The request is kept, and done again when somebody says so.
    Stop,
    /// The second if there is no room left, and the first if it is anything else.
    StopIfFull,
    /// The guest is told that it went well.
    Pass,
}

#[derive(Clone, Copy, Debug)]
pub struct Setup {
    /// How many requests are done at once.
    pub threads: usize,
    pub read_error: On,
    pub write_error: On,
}
impl Default for Setup {
    fn default() -> Self {
        Setup { threads: 64, read_error: On::Say, write_error: On::StopIfFull }
    }
}

/// An error of the drive, for a person and for whoever stops the machine.
#[derive(Clone, Debug)]
pub struct Trouble {
    pub writing: bool,
    /// The request waits: the machine has to stop, and somebody has to call [`Disk::again`].
    pub kept: bool,
    pub full: bool,
    pub text: String,
}
/// How the device says that its tray is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tray {
    pub open: bool,
    /// The guest does not let a person open it.
    pub locked: bool,
}
/// It is called by a thread of the disk that holds no lock.
pub type Told = Box<dyn Fn(&Trouble) + Send + Sync>;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether what a thread does is still wanted. It is held while the memory of the guest is touched, and only then.
type Wanted = Arc<Mutex<bool>>;

struct Running {
    token: Token,
    wanted: Wanted,
    /// It was forgotten.
    old: bool,
}

#[derive(Default)]
struct Work {
    queue: VecDeque<(Token, Request)>,
    running: Vec<Running>,
    /// Of those, how many were forgotten. Until they end nothing else begins.
    old: usize,
    /// These wait for somebody to say what to do.
    kept: Vec<(Token, Request)>,
    threads: usize,
    idle: usize,
    /// Nothing begins until `go`.
    held: bool,
    end: bool,
    node: Option<Arc<dyn Node>>,
    change: u64,
    /// The one that waits for the drive to be another.
    medium: Option<Token>,
    tray: Tray,
}

impl Work {
    fn ready(&self) -> bool {
        !self.held && self.old == 0 && !self.queue.is_empty()
    }
    fn medium(&self) -> Answer {
        Answer::Medium { change: self.change, bytes: self.node.as_ref().map(|n| n.len()), read_only: self.node.as_ref().is_some_and(|n| !n.writable()) }
    }
}

struct Shared {
    setup: Setup,
    told: Told,
    work: Mutex<Work>,
    more: Condvar,
    /// Something ended.
    less: Condvar,
    memory: Mutex<Memory>,
    back: Mutex<Option<Back>>,
}

/// A drive with its image. When this goes nothing new begins.
pub struct Disk(Arc<Shared>);

impl Disk {
    pub fn new(node: Option<Arc<dyn Node>>, setup: Setup, told: Told) -> std::io::Result<Disk> {
        let shared = Arc::new(Shared {
            setup: Setup { threads: setup.threads.max(1), ..setup },
            told,
            work: Mutex::new(Work { node, change: 1, threads: 1, ..Work::default() }),
            more: Condvar::new(),
            less: Condvar::new(),
            memory: Mutex::default(),
            back: Mutex::new(None),
        });
        // There is always one, so that nothing depends on whether there can be another later.
        Shared::thread(&shared)?;
        Ok(Disk(shared))
    }

    /// Joins it to a device. Only one.
    pub fn join(&self, machine: &Arc<Machine>, slot: &Arc<Slot>) {
        machine.set_outside(slot, |back| Box::new(self.end(machine, back)));
    }
    /// Joins several to a device that has them all, each one by the number with which it asks for it ([`Request::Of`]).
    pub fn join_all<'a>(all: impl IntoIterator<Item = (u8, &'a Disk)>, machine: &Arc<Machine>, slot: &Arc<Slot>) {
        machine.set_outside(slot, |back| Box::new(Ends(all.into_iter().map(|(n, d)| (n, d.end(machine, back.clone()))).collect())));
    }
    fn end(&self, machine: &Arc<Machine>, back: Back) -> End {
        let s = self.0.clone();
        machine.watch_open_memory(Arc::new(move |m| *lock(&s.memory) = m.clone()));
        *lock(&self.0.back) = Some(back);
        End(self.0.clone())
    }

    /// Nothing new begins, and it waits until what is under way has ended, for so long at the most. False if something still is: then whoever takes the machine to
    /// another place has to know that this drive may still change.
    pub fn hold(&self, most: Duration) -> bool {
        let until = Instant::now() + most;
        let mut w = lock(&self.0.work);
        w.held = true;
        while !w.running.is_empty() {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            w = self.0.less.wait_timeout(w, left).unwrap_or_else(PoisonError::into_inner).0;
        }
        true
    }
    pub fn go(&self) {
        lock(&self.0.work).held = false;
        self.0.start_all();
    }

    /// What was kept by an error is done again.
    pub fn again(&self) {
        let mut w = lock(&self.0.work);
        let kept = std::mem::take(&mut w.kept);
        // Before the rest.
        for one in kept.into_iter().rev() {
            w.queue.push_front(one);
        }
        drop(w);
        self.0.start_all();
    }

    /// Another image, or none: the device is told. What is under way ends with the one from before.
    pub fn replace(&self, node: Option<Arc<dyn Node>>) {
        let mut w = lock(&self.0.work);
        let before = std::mem::replace(&mut w.node, node);
        self.0.changed(w);
        drop(before);
    }
    /// The size of its image is another one.
    pub fn resized(&self) {
        self.0.changed(lock(&self.0.work));
    }
    pub fn tray(&self) -> Tray {
        lock(&self.0.work).tray
    }
    /// How many are asked and not answered.
    pub fn under_way(&self) -> usize {
        let w = lock(&self.0.work);
        w.queue.len() + w.running.len() + w.kept.len()
    }
}

impl Drop for Disk {
    fn drop(&mut self) {
        lock(&self.0.work).end = true;
        self.0.more.notify_all();
    }
}

struct End(Arc<Shared>);

impl Outside for End {
    fn ask(&mut self, token: Token, what: Request) -> Option<Answer> {
        let mut w = lock(&self.0.work);
        match what {
            Request::Medium { seen } if seen == w.change => {
                w.medium = Some(token);
                None
            }
            Request::Medium { .. } => Some(w.medium()),
            Request::Fill { .. } | Request::Drain { .. } | Request::Read { .. } | Request::Write { .. } | Request::Zero { .. } | Request::GiveBack { .. } | Request::Flush if !w.end => {
                w.queue.push_back((token, what));
                self.0.start(w);
                None
            }
            _ => Some(Answer::Failed),
        }
    }
    fn forget(&mut self, token: Token) {
        let mut w = lock(&self.0.work);
        w.medium.take_if(|t| *t == token);
        w.queue.retain(|(t, _)| *t != token);
        w.kept.retain(|(t, _)| *t != token);
        let Some(one) = w.running.iter_mut().find(|r| r.token == token && !r.old) else { return };
        one.old = true;
        let wanted = one.wanted.clone();
        w.old += 1;
        drop(w);
        // It waits at the most for a copy of PART bytes, never for the drive.
        *lock(&wanted) = false;
    }
    fn tell(&mut self, what: Tell) {
        if let Tell::Tray { open, locked } = what {
            lock(&self.0.work).tray = Tray { open, locked };
        }
    }
}

/// Those of a device with several drives. The number of a request is one for them all.
struct Ends(Vec<(u8, End)>);

impl Outside for Ends {
    fn ask(&mut self, token: Token, what: Request) -> Option<Answer> {
        match what {
            Request::Of { drive, what } => match self.0.iter_mut().find(|(n, _)| *n == drive) {
                Some((_, end)) => end.ask(token, *what),
                None => Some(Answer::Failed),
            },
            _ => Some(Answer::Failed),
        }
    }
    fn forget(&mut self, token: Token) {
        self.0.iter_mut().for_each(|(_, end)| end.forget(token));
    }
    fn tell(&mut self, what: Tell) {
        if let Tell::Of { drive, what } = what
            && let Some((_, end)) = self.0.iter_mut().find(|(n, _)| *n == drive)
        {
            end.tell(*what);
        }
    }
}

/// Memory of a thread, that begins where a drive wants it.
#[derive(Default)]
struct Room(Vec<u8>);
impl Room {
    fn of(&mut self, len: usize) -> &mut [u8] {
        if self.0.len() < len + ALIGN {
            self.0 = vec![0; len + ALIGN];
        }
        let from = self.0.as_ptr().align_offset(ALIGN).min(ALIGN);
        &mut self.0[from..from + len]
    }
}

/// Goes over the pieces of the guest.
struct Cursor<'a> {
    pieces: &'a [(u64, u32)],
    inside: u32,
}
impl Cursor<'_> {
    /// With each piece of the memory of the guest that goes with `len` more bytes: where it is, and which of those bytes.
    fn each(&mut self, len: usize, mut f: impl FnMut(u64, std::ops::Range<usize>) -> bool) -> bool {
        let mut done = 0;
        while done < len {
            let Some((at, n)) = self.pieces.first() else { return false };
            let now = (len - done).min((n - self.inside) as usize);
            if now > 0 && !f(at + u64::from(self.inside), done..done + now) {
                return false;
            }
            done += now;
            self.inside += now as u32;
            if self.inside == *n {
                (self.pieces, self.inside) = (&self.pieces[1..], 0);
            }
        }
        true
    }
}

/// How one went.
enum How {
    Well,
    /// And these are the bytes that were asked for.
    Bytes(Box<[u8]>),
    /// Nobody wants it any more, or there is no such memory in the guest: it is not of the drive.
    Beyond,
    Wrong(oxhive_blocks::Error),
}
impl From<oxhive_blocks::Result<()>> for How {
    fn from(r: oxhive_blocks::Result<()>) -> How {
        r.map_or_else(How::Wrong, |()| How::Well)
    }
}

impl Shared {
    fn thread(s: &Arc<Self>) -> std::io::Result<()> {
        let s = s.clone();
        std::thread::Builder::new().name("disk".into()).spawn(move || s.serve()).map(drop)
    }
    /// Wakes a thread, or makes one, if there is something for it.
    fn start(self: &Arc<Self>, mut w: MutexGuard<'_, Work>) {
        if !w.ready() {
            return;
        }
        let more = w.idle < w.queue.len() && w.threads < self.setup.threads;
        w.threads += usize::from(more);
        drop(w);
        if !more {
            self.more.notify_one();
        } else if Shared::thread(self).is_err() {
            // Those that there are do it.
            lock(&self.work).threads -= 1;
            self.more.notify_one();
        }
    }
    fn start_all(self: &Arc<Self>) {
        self.more.notify_all();
        self.start(lock(&self.work));
    }

    fn serve(self: Arc<Self>) {
        let mut room = Room::default();
        let mut w = lock(&self.work);
        while !w.end {
            if !w.ready() {
                w.idle += 1;
                let (again, late) = self.more.wait_timeout(w, IDLE).unwrap_or_else(PoisonError::into_inner);
                w = again;
                w.idle -= 1;
                if late.timed_out() && !w.ready() && w.threads > 1 {
                    break;
                }
                continue;
            }
            let Some((token, what)) = w.queue.pop_front() else { continue };
            let wanted: Wanted = Arc::new(Mutex::new(true));
            w.running.push(Running { token, wanted: wanted.clone(), old: false });
            let node = w.node.clone();
            // If there is more, somebody else sees to it meanwhile.
            self.start(w);

            let work = std::panic::AssertUnwindSafe(|| match &node {
                Some(node) => self.one(&**node, &what, &wanted, &mut room),
                None => How::Wrong(oxhive_blocks::Error::code(ENOMEDIUM)),
            });
            let how = std::panic::catch_unwind(work).unwrap_or_else(|_| How::Wrong(oxhive_blocks::Error::new(EIO, "the image failed inside")));
            drop(node);
            let (answer, trouble) = self.judge(&what, how);

            w = lock(&self.work);
            let old = w.running.iter().position(|r| r.token == token).is_none_or(|n| w.running.swap_remove(n).old);
            if old {
                w.old -= 1;
                if w.old == 0 {
                    self.more.notify_all();
                }
            } else if answer.is_none() {
                w.kept.push((token, what));
            }
            drop(w);
            self.less.notify_all();
            if !old {
                if let Some(trouble) = trouble {
                    (self.told)(&trouble);
                }
                let back = lock(&self.back).clone();
                if let (Some(answer), Some(back)) = (answer, back) {
                    back.answer(token, answer);
                }
            }
            w = lock(&self.work);
        }
        w.threads -= 1;
    }

    fn judge(&self, what: &Request, how: How) -> (Option<Answer>, Option<Trouble>) {
        let e = match how {
            How::Well => return (Some(Answer::Done), None),
            How::Bytes(all) => return (Some(Answer::Bytes(all)), None),
            How::Beyond => return (Some(Answer::Failed), None),
            How::Wrong(e) => e,
        };
        let writing = !matches!(what, Request::Fill { .. } | Request::Read { .. });
        let full = e.code == ENOSPC;
        let answer = match if writing { self.setup.write_error } else { self.setup.read_error } {
            On::Stop => None,
            On::StopIfFull if full => None,
            On::Pass => Some(match what {
                Request::Read { len, .. } => Answer::Bytes(vec![0; (*len as usize).min(CARRIED)].into()),
                _ => Answer::Done,
            }),
            On::Say | On::StopIfFull => Some(Answer::Failed),
        };
        let kept = answer.is_none();
        (answer, Some(Trouble { writing, kept, full, text: e.to_string() }))
    }

    fn one(&self, node: &dyn Node, what: &Request, wanted: &Wanted, room: &mut Room) -> How {
        let whole = |at: u64, len: u64| at.checked_add(len).is_some_and(|end| end <= node.len());
        match what {
            Request::Fill { at, to } if whole(*at, to.len_all()) => self.copy(*at, to, wanted, room, true, |at, part| node.read(at, part)),
            Request::Drain { at, from, safe } if whole(*at, from.len_all()) => {
                let at_once = *safe && from.len_all() <= PART as u64;
                match self.copy(*at, from, wanted, room, false, |at, part| if at_once { node.write_through(at, part) } else { node.write(at, part) }) {
                    How::Well if *safe && !at_once => node.flush().into(),
                    how => how,
                }
            }
            Request::Read { at, len } if whole(*at, u64::from(*len)) && *len as usize <= CARRIED => {
                let mut all = vec![0; *len as usize];
                let mut done = 0;
                for part in all.chunks_mut(PART) {
                    let from = room.of(part.len());
                    if let Err(e) = node.read(at + done, from) {
                        return How::Wrong(e);
                    }
                    part.copy_from_slice(from);
                    done += part.len() as u64;
                }
                How::Bytes(all.into())
            }
            Request::Write { at, bytes } if whole(*at, bytes.len() as u64) => {
                let mut done = 0;
                for part in bytes.chunks(PART) {
                    let to = room.of(part.len());
                    to.copy_from_slice(part);
                    if let Err(e) = node.write(at + done, to) {
                        return How::Wrong(e);
                    }
                    done += part.len() as u64;
                }
                How::Well
            }
            Request::Zero { at, len, unmap } if whole(*at, *len) => node.zero(*at, *len, Zeros { unmap: *unmap, fast: false }).into(),
            Request::GiveBack { at, len } if whole(*at, *len) => node.discard(*at, *len).into(),
            Request::Flush => node.flush().into(),
            _ => How::Wrong(oxhive_blocks::Error::code(EIO)),
        }
    }

    /// Between the drive and the guest, by parts.
    fn copy(&self, mut at: u64, pieces: &Pieces, wanted: &Wanted, room: &mut Room, to_guest: bool, mut drive: impl FnMut(u64, &mut [u8]) -> oxhive_blocks::Result<()>) -> How {
        let memory = lock(&self.memory).clone();
        let mut cursor = Cursor { pieces, inside: 0 };
        let mut left = pieces.len_all();
        while left > 0 {
            let part = room.of(left.min(PART as u64) as usize);
            if to_guest && let Err(e) = drive(at, part) {
                return How::Wrong(e);
            }
            {
                let wanted = lock(wanted);
                let good = *wanted && cursor.each(part.len(), |at, range| if to_guest { memory.write(at, &part[range]) } else { memory.read(at, &mut part[range]) }.is_ok());
                if !good {
                    return How::Beyond;
                }
            }
            if !to_guest && let Err(e) = drive(at, part) {
                return How::Wrong(e);
            }
            at += part.len() as u64;
            left -= part.len() as u64;
        }
        How::Well
    }

    fn changed(&self, mut w: MutexGuard<'_, Work>) {
        w.change += 1;
        let (medium, answer) = (w.medium.take(), w.medium());
        drop(w);
        let back = lock(&self.back).clone();
        if let (Some(token), Some(back)) = (medium, back) {
            back.answer(token, answer);
        }
    }
}
