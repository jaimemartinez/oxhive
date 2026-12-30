// Spec: docs/engine-specs/virtio-crypto.md
//! The other end of the card: it takes the requests out of the memory of the guest, one after another in a thread of its own, and puts the answers in it. Nobody who runs the guest waits for a cipher.
//!
//! - What the device forgets is not written in the memory of the guest from then on.
//! - It says with `Link` whether the guest has a session. When the device forgets that `Link` its guest begins again: its sessions and their keys go.
//! - The requests of the queue of control come as those of the drive 1, and the others as those of the drive 0.
use crate::keeper::{Counts, Keeper, MOST, Reply};
use crate::pace::{Most, Pace};
use oxhive_engine_base::{Answer, Back, Machine, Memory, Outside, Pieces, Request, Slot, Token};
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Instant;
use zeroize::Zeroizing;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}
/// Whether what the thread does is still wanted. It is held while the memory of the guest is touched, and only then.
type Wanted = Arc<Mutex<bool>>;

struct One {
    keeper: Arc<Keeper>,
    token: Token,
    control: bool,
    from: Pieces,
    to: Pieces,
}
struct Work {
    keeper: Arc<Keeper>,
    queue: VecDeque<One>,
    now: Option<(Token, Wanted)>,
    pace: Pace,
    end: bool,
    /// Who waits to know whether there is a session, and what it knows; and the last one that asked, also after its answer.
    link: Option<(Token, bool)>,
    asked: Option<Token>,
}
struct All {
    work: Mutex<Work>,
    more: Condvar,
    memory: Mutex<Memory>,
    back: Mutex<Option<Back>>,
    counts: Arc<Counts>,
}
/// Who ciphers for one card. When this goes nothing new begins.
pub struct Crypto(Arc<All>);

impl Crypto {
    /// `counts` goes on from what it has.
    pub fn new(most: Most, counts: Arc<Counts>) -> std::io::Result<Crypto> {
        let work = Work {
            keeper: Arc::new(Keeper::new(counts.clone())),
            queue: VecDeque::new(),
            now: None,
            pace: Pace { most, ..Pace::default() },
            end: false,
            link: None,
            asked: None,
        };
        let all = Arc::new(All { work: Mutex::new(work), more: Condvar::new(), memory: Mutex::default(), back: Mutex::default(), counts });
        let s = all.clone();
        std::thread::Builder::new().name("crypto".into()).spawn(move || s.serve())?;
        Ok(Crypto(all))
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
    pub fn counts(&self) -> &Counts {
        &self.0.counts
    }
    pub fn most(&self) -> Most {
        lock(&self.0.work).pace.most
    }
    /// Those that wait already go on waiting their time.
    pub fn set_most(&self, most: Most) {
        lock(&self.0.work).pace.most = most;
    }
}
impl Drop for Crypto {
    fn drop(&mut self) {
        let mut w = lock(&self.0.work);
        w.end = true;
        w.queue.clear();
        self.0.more.notify_all();
    }
}

struct End(Arc<All>);
impl Outside for End {
    fn ask(&mut self, token: Token, what: Request) -> Option<Answer> {
        let mut w = lock(&self.0.work);
        match what {
            Request::Of { drive, what } => {
                let Request::Serve { from, to } = *what else { return Some(Answer::Failed) };
                if w.end || from.len_all() > MOST as u64 || to.len_all() > MOST as u64 {
                    return Some(Answer::Failed);
                }
                let keeper = w.keeper.clone();
                w.queue.push_back(One { keeper, token, control: drive == 1, from, to });
                self.0.more.notify_all();
                None
            }
            Request::Link { seen } => {
                w.asked = Some(token);
                let used = w.keeper.is_used();
                w.link = (seen == used).then_some((token, seen));
                (seen != used).then_some(Answer::Link(used))
            }
            _ => Some(Answer::Failed),
        }
    }
    fn forget(&mut self, token: Token) {
        let mut w = lock(&self.0.work);
        if w.asked == Some(token) {
            (w.link, w.asked) = (None, None);
            w.keeper = Arc::new(Keeper::new(self.0.counts.clone()));
        } else if let Some((_, wanted)) = w.now.take_if(|n| n.0 == token) {
            drop(w);
            // It waits at the most for the copy of one request, never for a cipher.
            *lock(&wanted) = false;
            // It may be waiting for its time.
            self.0.more.notify_all();
        } else {
            w.queue.retain(|o| o.token != token);
        }
    }
}

fn read(memory: &Memory, pieces: &Pieces) -> Option<Zeroizing<Vec<u8>>> {
    let mut all = Zeroizing::new(vec![0; pieces.len_all() as usize]);
    let mut at = 0;
    for (from, len) in pieces.iter() {
        let end = at + *len as usize;
        memory.read(*from, &mut all[at..end]).ok()?;
        at = end;
    }
    Some(all)
}
fn write(memory: &Memory, pieces: &Pieces, all: &[u8]) -> bool {
    let mut rest = all;
    pieces.iter().all(|(to, len)| {
        let (now, after) = rest.split_at(rest.len().min(*len as usize));
        rest = after;
        memory.write(*to, now).is_ok()
    })
}

impl All {
    fn serve(&self) {
        let mut w = lock(&self.work);
        while !w.end {
            let Some(one) = w.queue.pop_front() else {
                w = self.more.wait(w).unwrap_or_else(PoisonError::into_inner);
                continue;
            };
            let wanted: Wanted = Arc::new(Mutex::new(true));
            w.now = Some((one.token, wanted.clone()));
            drop(w);
            // One that fails in the middle stops its card, and no other.
            let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.one(&one, &wanted))).unwrap_or(Answer::Failed);
            w = lock(&self.work);
            if w.now.take_if(|n| n.0 == one.token).is_none() {
                continue;
            }
            let used = w.keeper.is_used();
            let link = w.link.take_if(|(_, seen)| *seen != used).map(|(t, _)| (t, Answer::Link(used)));
            drop(w);
            if let Some(back) = lock(&self.back).clone() {
                back.answer_all(link.into_iter().chain([(one.token, done)]));
            }
            w = lock(&self.work);
        }
    }
    /// Until its time comes. `false` if nobody wants it any more.
    fn wait(&self, one: &One, bytes: u64) -> bool {
        let mut w = lock(&self.work);
        let now = Instant::now();
        let time = w.pace.wait(now, bytes);
        loop {
            if w.end || w.now.as_ref().is_none_or(|n| n.0 != one.token) {
                return false;
            }
            let left = time.saturating_sub(now.elapsed());
            if left.is_zero() {
                return true;
            }
            w = self.more.wait_timeout(w, left).unwrap_or_else(PoisonError::into_inner).0;
        }
    }
    fn one(&self, one: &One, wanted: &Wanted) -> Answer {
        let memory = lock(&self.memory).clone();
        let from = {
            let wanted = lock(wanted);
            if !*wanted {
                return Answer::Failed;
            }
            read(&memory, &one.from)
        };
        let Some(from) = from else { return Answer::Failed };
        if !one.control && !self.wait(one, Keeper::len(&from)) {
            return Answer::Failed;
        }
        let room = one.to.len_all() as usize;
        let done = if one.control { one.keeper.control(&from, room) } else { one.keeper.data(&from, room) };
        let Ok(Reply { bytes, used }) = done else { return Answer::Failed };
        // What was deciphered is of the guest, and of nobody else later.
        let bytes = Zeroizing::new(bytes);
        let wanted = lock(wanted);
        if *wanted && write(&memory, &one.to, &bytes) { Answer::Filled(used) } else { Answer::Failed }
    }
}
