// Own
//! The thread that speaks with a TPM. What a device asks waits in a row, and is done one thing after another; the processors of the guest never wait for it.
use oxhive_engine_base::{Answer, Back, Outside, Request, Secret, Tell, Token, Tpm};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::os::fd::BorrowedFd;
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{RecvTimeoutError, SyncSender, sync_channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

/// A TPM that is apart. Each call may take what it needs.
pub(crate) trait Far: Send {
    /// It starts again. Whether the start was measured by the hardware.
    fn begin(&mut self, most: u32) -> Result<bool, String>;
    /// `None` if there is no answer, or no good one.
    fn order(&mut self, place: u8, most: u32, bytes: &Secret, wait: &mut Wait) -> Option<Secret>;
    fn not_measured(&mut self, place: u8) -> bool;
    /// All that it holds.
    fn take(&mut self) -> Result<Secret, String>;
    fn put(&mut self, state: &[u8]) -> Result<(), String>;
    /// After `take`, the machine goes on here.
    fn goes_on(&mut self) -> Result<(), String>;
    fn close(&mut self);
}

/// What came while an order runs.
pub(crate) enum Woken {
    /// There is something to read, or whoever is there has gone.
    Answer,
    /// Nobody waits for the answer any more. It is said once.
    Hurry,
}
/// To wait for an answer, and for somebody who wants it sooner.
pub(crate) struct Wait {
    bell: UnixStream,
    /// If nobody else has the other end.
    _ring: Option<UnixStream>,
}
impl Wait {
    /// Nobody will ring.
    pub(crate) fn alone() -> io::Result<Wait> {
        let (ring, bell) = UnixStream::pair()?;
        Ok(Wait { bell, _ring: Some(ring) })
    }
    pub(crate) fn wait(&mut self, fd: BorrowedFd<'_>, limit: Option<Duration>) -> io::Result<Woken> {
        let limit = limit.map(|l| Timespec { tv_sec: l.as_secs() as _, tv_nsec: 0 });
        loop {
            let mut fds = [PollFd::new(&fd, PollFlags::IN), PollFd::new(&self.bell, PollFlags::IN)];
            match poll(&mut fds, limit.as_ref()) {
                Ok(0) => return Err(io::ErrorKind::TimedOut.into()),
                Ok(_) => {}
                Err(rustix::io::Errno::INTR) => continue,
                Err(e) => return Err(e.into()),
            }
            let [answer, rung] = fds.map(|f| !f.revents().is_empty());
            if answer {
                return Ok(Woken::Answer);
            }
            if rung {
                let mut one = [0];
                self.bell.read_exact(&mut one)?;
                return Ok(Woken::Hurry);
            }
        }
    }
    /// What was rung for an order that has ended is not for the next one.
    fn quiet(&mut self) {
        let mut some = [0; 16];
        while matches!(self.look(), Ok(true)) && matches!(self.bell.read(&mut some), Ok(1..)) {}
    }
    fn look(&self) -> rustix::io::Result<bool> {
        let mut fds = [PollFd::new(&self.bell, PollFlags::IN)];
        poll(&mut fds, Some(&Timespec { tv_sec: 0, tv_nsec: 0 })).map(|n| n > 0)
    }
}

/// How long a TPM may go on with an order that nobody wants.
pub(crate) const AFTER_HURRY: Duration = Duration::from_secs(30);
/// A key of the largest kind takes seconds.
const LONG: Duration = Duration::from_secs(60);

type Reply<T> = SyncSender<Result<T, String>>;
enum Job {
    Asked(Token, Tpm),
    Take(Reply<Secret>),
    Put(Secret, Reply<()>),
    GoesOn(Reply<()>),
    Close(Reply<()>),
}

#[derive(Default)]
struct Row {
    jobs: VecDeque<Job>,
    /// The order that runs, and whether somebody rang for it.
    running: Option<(Token, bool)>,
    back: Option<Back>,
    ended: bool,
}
struct Shared {
    row: Mutex<Row>,
    more: Condvar,
    /// The bell of `Wait`.
    ring: UnixStream,
}
impl Shared {
    fn row(&self) -> MutexGuard<'_, Row> {
        self.row.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn hurry(&self, running: &mut (Token, bool)) {
        if !running.1 {
            running.1 = true;
            // One letter for each order at most, so there is room.
            let _ = (&self.ring).write(&[1]);
        }
    }
}

/// A TPM with its thread. The program keeps it, and gives `outside` to the device.
pub struct Worker(Arc<Shared>);

impl Worker {
    pub(crate) fn new(far: impl Far + 'static) -> io::Result<Worker> {
        let (ring, bell) = UnixStream::pair()?;
        ring.set_nonblocking(true)?;
        let shared = Arc::new(Shared { row: Mutex::default(), more: Condvar::new(), ring });
        let its = shared.clone();
        std::thread::Builder::new().name("tpm".into()).spawn(move || work(&its, far, Wait { bell, _ring: None }))?;
        Ok(Worker(shared))
    }
    pub fn outside(&self, back: Back) -> Box<dyn Outside> {
        self.0.row().back = Some(back);
        Box::new(End(self.0.clone()))
    }

    /// All that the TPM holds: keys, registers, sessions. First the processors are stopped, then this is called, and only then the states of the devices are taken: when it returns the device has the answer of all that it had asked for.
    pub fn take(&self) -> Result<Secret, String> {
        self.ask(Job::Take, LONG)
    }
    /// Puts back what `take` gave, before the states of the devices. The TPM has to be the same program, or a newer one.
    pub fn put(&self, state: &[u8]) -> Result<(), String> {
        let state = Secret::of(state);
        self.ask(|to| Job::Put(state, to), Duration::MAX)
    }
    /// After `take`, if the machine does not go to another node, or came back: the TPM takes its files again.
    pub fn goes_on(&self) -> Result<(), String> {
        self.ask(Job::GoesOn, LONG)
    }
    /// The TPM writes what it has to write and ends.
    pub fn close(&self) {
        if let Some(running) = &mut self.0.row().running {
            self.0.hurry(running);
        }
        let _ = self.ask(Job::Close, Duration::from_secs(5));
    }

    #[cfg(test)]
    pub(crate) fn waiting(&self) -> usize {
        self.0.row().jobs.len()
    }
    fn ask<T>(&self, job: impl FnOnce(Reply<T>) -> Job, limit: Duration) -> Result<T, String> {
        let gone = || String::from("the TPM is no longer there");
        let (to, said) = sync_channel(1);
        {
            let mut row = self.0.row();
            if row.ended {
                return Err(gone());
            }
            row.jobs.push_back(job(to));
        }
        self.0.more.notify_all();
        said.recv_timeout(limit).map_err(|e| if e == RecvTimeoutError::Timeout { "the TPM does not answer in time".into() } else { gone() })?
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.close();
    }
}

struct End(Arc<Shared>);

impl Outside for End {
    fn ask(&mut self, token: Token, what: Request) -> Option<Answer> {
        let Request::Tpm(what) = what else { return Some(Answer::Failed) };
        {
            let mut row = self.0.row();
            if row.ended {
                return Some(Answer::Failed);
            }
            row.jobs.push_back(Job::Asked(token, what));
        }
        self.0.more.notify_all();
        None
    }
    /// One that has not begun is not done. So a guest that restarts without rest does not fill the row.
    fn forget(&mut self, token: Token) {
        let mut row = self.0.row();
        row.jobs.retain(|j| !matches!(j, Job::Asked(t, _) if *t == token));
        if let Some(r) = row.running.as_mut().filter(|r| r.0 == token) {
            self.0.hurry(r);
        }
    }
    fn tell(&mut self, what: Tell) {
        if let Tell::Hurry(ask) = what {
            let mut row = self.0.row();
            if let Some(r) = row.running.as_mut().filter(|r| r.0.ask == ask) {
                self.0.hurry(r);
            }
        }
    }
}
fn work(shared: &Shared, mut far: impl Far, mut wait: Wait) {
    /// Also if something here panics nobody waits for ever.
    struct Ended<'a>(&'a Shared);
    impl Drop for Ended<'_> {
        fn drop(&mut self) {
            let mut row = self.0.row();
            row.ended = true;
            let left = std::mem::take(&mut row.jobs);
            let running = row.running.take().map(|r| r.0);
            let back = row.back.clone();
            drop(row);
            if let Some(back) = back {
                let asked = left.iter().filter_map(|j| if let Job::Asked(t, _) = j { Some(*t) } else { None });
                back.answer_all(running.into_iter().chain(asked).map(|t| (t, Answer::Failed)).collect::<Vec<_>>());
            }
        }
    }
    let _ended = Ended(shared);
    loop {
        let mut row = shared.row();
        let job = loop {
            match row.jobs.pop_front() {
                Some(job) => break job,
                None => row = shared.more.wait(row).unwrap_or_else(|e| e.into_inner()),
            }
        };
        if let Job::Asked(token, _) = &job {
            row.running = Some((*token, false));
        }
        drop(row);
        match job {
            Job::Asked(token, what) => {
                let answer = match what {
                    Tpm::Begin { most } => match far.begin(most) {
                        Ok(measured) => Answer::Began { measured },
                        Err(why) => {
                            eprintln!("the TPM: {why}");
                            Answer::Failed
                        }
                    },
                    Tpm::Order { place, most, bytes } => far.order(place, most, &bytes, &mut wait).map_or(Answer::Failed, Answer::Secret),
                    Tpm::NotMeasured { place } if far.not_measured(place) => Answer::Done,
                    Tpm::NotMeasured { .. } => Answer::Failed,
                };
                let back = {
                    let mut row = shared.row();
                    row.running = None;
                    row.back.clone()
                };
                wait.quiet();
                if let Some(back) = back {
                    back.answer(token, answer);
                }
            }
            Job::Take(to) => _ = to.send(far.take()),
            Job::Put(state, to) => _ = to.send(far.put(state.as_slice())),
            Job::GoesOn(to) => _ = to.send(far.goes_on()),
            Job::Close(to) => {
                far.close();
                let _ = to.send(Ok(()));
                return;
            }
        }
    }
}
