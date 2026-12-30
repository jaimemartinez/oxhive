// Spec: docs/engine-specs/virtio-9p.md
//! The other end of a device that asks a server (`Request::Serve`): it takes the messages out of the memory of the guest and puts the answers in it, with threads of its own.
//!
//! - Nobody who runs the guest waits for a file: there only the head of a message is read.
//! - What the device forgets is not written in the memory of the guest from then on, whatever its file does.
//! - It says with `Link` whether the guest has something of the share, and before the answer that made it so.
//! - When the device forgets that `Link` its guest begins again: it has nothing open, and what was late cannot open anything in what comes after.
use crate::server::{End as Stop, HEAD, Job, Limits, Reply, Server};
use crate::tree::Files;
use oxhive_engine_base::{Answer, Back, Machine, Memory, Outside, Pieces, Request, Slot, Token};
use std::collections::VecDeque;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// How many requests are done at once. Each one may have 8 MiB.
const THREADS: usize = 8;
/// A thread that has nothing to do for so long goes, but for one.
const REST: Duration = Duration::from_secs(10);
/// So much is copied without looking whether somebody has forgotten it.
const PART: usize = 1 << 20;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether what a thread does is still wanted. It is held while the memory of the guest is touched, and only then.
type Wanted = Arc<Mutex<bool>>;

struct One {
    server: Arc<Server>,
    token: Token,
    job: Job,
    from: Pieces,
    to: Pieces,
}
struct Work {
    server: Arc<Server>,
    queue: VecDeque<One>,
    running: Vec<(Token, Wanted, Stop)>,
    /// How many threads there are, how many wait, and how many do something that is not to cancel.
    threads: usize,
    idle: usize,
    busy: usize,
    end: bool,
    /// Who waits to know whether the guest has something of the share, and what it knows.
    link: Option<(Token, bool)>,
    /// The last one that asked it, also after its answer.
    asked: Option<Token>,
    /// What nobody wants any more, for whoever has the time to let go of it, and holds no lock.
    before: Vec<(Arc<Server>, Option<Job>)>,
}
impl Work {
    /// The next one that can be done. One that cancels goes before and has a thread more, or it would wait for those that wait for it.
    fn next(&mut self) -> Option<One> {
        let n = if self.busy < THREADS { 0 } else { self.queue.iter().position(|o| o.job.cancels())? };
        self.queue.remove(n)
    }
    fn ready(&self) -> bool {
        !self.before.is_empty() || !self.queue.is_empty() && (self.busy < THREADS || self.queue.iter().any(|o| o.job.cancels()))
    }
}

struct Shared {
    work: Mutex<Work>,
    more: Condvar,
    memory: Mutex<Memory>,
    back: Mutex<Option<Back>>,
}
/// A share for one device. When this goes nothing new begins.
pub struct Share(Arc<Shared>);

impl Share {
    pub fn new(files: Arc<dyn Files>, limits: Limits, alive: Arc<AtomicU64>, tell: Arc<dyn Fn(&str) + Send + Sync>) -> std::io::Result<Share> {
        let server = Arc::new(Server::new(files, limits, alive, tell));
        let work = Work { server, queue: VecDeque::new(), running: Vec::new(), threads: 1, idle: 0, busy: 0, end: false, link: None, asked: None, before: Vec::new() };
        let shared = Arc::new(Shared { work: Mutex::new(work), more: Condvar::new(), memory: Mutex::default(), back: Mutex::new(None) });
        // There is always one, so that nothing depends on whether there can be another later.
        Shared::thread(&shared)?;
        Ok(Share(shared))
    }
    pub fn join(&self, machine: &Arc<Machine>, slot: &Arc<Slot>) {
        let s = self.0.clone();
        machine.watch_open_memory(Arc::new(move |m| *lock(&s.memory) = m.clone()));
        let s = self.0.clone();
        machine.set_outside(slot, |back| {
            *lock(&s.back) = Some(back);
            Box::new(End(s.clone()))
        });
    }
    pub fn is_used(&self) -> bool {
        lock(&self.0.work).server.is_used()
    }
}
impl Drop for Share {
    fn drop(&mut self) {
        lock(&self.0.work).end = true;
        self.0.more.notify_all();
    }
}

/// Goes over the pieces of the guest: with each part where it is and which of the bytes it has.
fn each(pieces: &Pieces, mut skip: usize, len: usize, mut f: impl FnMut(u64, std::ops::Range<usize>) -> bool) -> bool {
    let mut done = 0;
    for (at, n) in pieces.iter() {
        let n = *n as usize;
        if skip >= n {
            skip -= n;
            continue;
        }
        let now = (n - skip).min(len - done);
        if now > 0 && !f(at + skip as u64, done..done + now) {
            return false;
        }
        (done, skip) = (done + now, 0);
    }
    done == len
}

struct End(Arc<Shared>);
impl Outside for End {
    fn ask(&mut self, token: Token, what: Request) -> Option<Answer> {
        let s = &self.0;
        match what {
            Request::Serve { from, to } => {
                let memory = lock(&s.memory).clone();
                let mut head = [0; HEAD];
                if !each(&from, 0, HEAD, |at, range| memory.read(at, &mut head[range]).is_ok()) {
                    return Some(Answer::Failed);
                }
                let mut w = lock(&s.work);
                if w.end {
                    return Some(Answer::Failed);
                }
                let server = w.server.clone();
                let Ok(job) = server.begin(&head, from.len_all() as usize, to.len_all() as usize) else { return Some(Answer::Failed) };
                w.queue.push_back(One { server, token, job, from, to });
                s.start(w);
                None
            }
            Request::Link { seen } => {
                let mut w = lock(&s.work);
                w.asked = Some(token);
                let used = w.server.is_used();
                w.link = (seen == used).then_some((token, seen));
                (seen != used).then_some(Answer::Link(used))
            }
            _ => Some(Answer::Failed),
        }
    }
    fn forget(&mut self, token: Token) {
        let s = &self.0;
        let mut w = lock(&s.work);
        if w.asked == Some(token) {
            (w.link, w.asked) = (None, None);
            let next = Arc::new(w.server.another());
            let before = std::mem::replace(&mut w.server, next);
            w.before.push((before, None));
            return s.start(w);
        }
        if let Some(n) = w.queue.iter().position(|o| o.token == token) {
            let Some(one) = w.queue.remove(n) else { return };
            // Not here: somebody may wait for it to answer, and it may be the last one that has the files of a guest of before.
            w.before.push((one.server, Some(one.job)));
            return s.start(w);
        }
        let Some(n) = w.running.iter().position(|(t, ..)| *t == token) else { return };
        let (_, wanted, stop) = w.running.swap_remove(n);
        drop(w);
        stop.now();
        // It waits at the most for a copy of PART bytes, never for a file.
        *lock(&wanted) = false;
    }
}

impl Shared {
    fn thread(s: &Arc<Self>) -> std::io::Result<()> {
        let s = s.clone();
        std::thread::Builder::new().name("share".into()).spawn(move || s.serve()).map(drop)
    }
    /// Wakes a thread, or makes one, if there is something for it.
    fn start(self: &Arc<Self>, mut w: MutexGuard<'_, Work>) {
        if !w.ready() {
            return;
        }
        let more = w.idle == 0 && w.threads <= THREADS;
        w.threads += usize::from(more);
        drop(w);
        if !more {
            self.more.notify_one();
        } else if Shared::thread(self).is_err() {
            // Those that there are do it.
            lock(&self.work).threads -= 1;
        }
    }
    fn serve(self: Arc<Self>) {
        let mut w = lock(&self.work);
        while !w.end {
            if let Some((server, job)) = w.before.pop() {
                drop(w);
                job.iter().for_each(|job| server.leave(job));
                drop(server);
                w = lock(&self.work);
                continue;
            }
            let Some(one) = w.next() else {
                w.idle += 1;
                let late = if w.threads == 1 {
                    w = self.more.wait(w).unwrap_or_else(PoisonError::into_inner);
                    false
                } else {
                    let (again, how) = self.more.wait_timeout(w, REST).unwrap_or_else(PoisonError::into_inner);
                    w = again;
                    how.timed_out()
                };
                w.idle -= 1;
                if late && !w.ready() && w.threads > 1 {
                    break;
                }
                continue;
            };
            let wanted: Wanted = Arc::new(Mutex::new(true));
            w.running.push((one.token, wanted.clone(), one.job.end()));
            let busy = !one.job.cancels();
            w.busy += usize::from(busy);
            // If there is more, somebody else sees to it meanwhile.
            self.start(w);
            let token = one.token;
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.one(one, wanted))).is_err() {
                self.end(token, Answer::Failed);
            }
            w = lock(&self.work);
            w.busy -= usize::from(busy);
        }
        w.threads -= 1;
    }
    fn one(self: &Arc<Self>, one: One, wanted: Wanted) {
        let One { server, token, job, from, to } = one;
        let memory = lock(&self.memory).clone();
        let mut body = vec![0; job.rest()];
        let there = body.chunks_mut(PART).enumerate().all(|(n, part)| {
            let wanted = lock(&wanted);
            *wanted && each(&from, HEAD + n * PART, part.len(), |at, range| memory.read(at, &mut part[range]).is_ok())
        });
        if !there {
            server.leave(&job);
            return self.end(token, Answer::Failed);
        }
        let s = self.clone();
        let say = move |reply| {
            let answer = match reply {
                Reply::Broken => Answer::Failed,
                Reply::Nothing => Answer::Filled(0),
                Reply::Bytes(bytes) => {
                    let good = bytes.chunks(PART).enumerate().all(|(n, part)| {
                        let wanted = lock(&wanted);
                        *wanted && each(&to, n * PART, part.len(), |at, range| memory.write(at, &part[range]).is_ok())
                    });
                    if good { Answer::Filled(bytes.len() as u32) } else { Answer::Failed }
                }
            };
            s.end(token, answer);
        };
        server.run(job, &body, Box::new(say));
    }
    /// Nothing is said of one that was forgotten.
    fn end(&self, token: Token, answer: Answer) {
        let mut w = lock(&self.work);
        let Some(n) = w.running.iter().position(|(t, ..)| *t == token) else { return };
        w.running.swap_remove(n);
        let used = w.server.is_used();
        let link = w.link.take_if(|(_, seen)| *seen != used).map(|(t, _)| (t, Answer::Link(used)));
        drop(w);
        if let Some(back) = lock(&self.back).clone() {
            back.answer_all(link.into_iter().chain([(token, answer)]));
        }
    }
}
