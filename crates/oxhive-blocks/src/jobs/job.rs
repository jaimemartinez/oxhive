// From: job.c, job-qmp.c, blockjob.c (QEMU 10.0.16)
// Copyright (c) 2011 IBM Corp.
// Copyright (c) 2012, 2018 Red Hat, Inc.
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
//! The states of the jobs: which order each one takes, what is told of it and when, and how several of them end together.
//!
//! Each job runs in a thread of its own. Whatever may change who uses which disk (the end of a job, a cancel, a dismissal) goes one at a time, under
//! `Jobs::turn`, which is what the main thread is in the original.

use super::{Answer, Control, End, Side};
use crate::error::code::{EINVAL, EPERM};
use crate::{Error, Result};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

const ECANCELED: i32 = 125;

macro_rules! names {
    ($(#[$m:meta])* $name:ident { $($one:ident = $text:literal),* $(,)? }) => {
        $(#[$m])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum $name { $($one),* }
        impl $name {
            pub fn text(self) -> &'static str {
                match self { $(Self::$one => $text),* }
            }
            pub fn parse(text: &str) -> Option<Self> {
                match text { $($text => Some(Self::$one),)* _ => None }
            }
        }
    };
}

names!(Status {
    Created = "created", Running = "running", Paused = "paused", Ready = "ready", Standby = "standby", Waiting = "waiting",
    Pending = "pending", Aborting = "aborting", Concluded = "concluded", Null = "null",
});
names!(Verb {
    Cancel = "cancel", Pause = "pause", Resume = "resume", SetSpeed = "set-speed", Complete = "complete", Finalize = "finalize",
    Dismiss = "dismiss", Change = "change",
});
names!(Kind { Stream = "stream", Commit = "commit", Mirror = "mirror", Backup = "backup" });
names!(OnError { Report = "report", Ignore = "ignore", Enospc = "enospc", Stop = "stop", Auto = "auto" });
names!(IoStatus { Ok = "ok", Failed = "failed", NoSpace = "nospace" });
names!(Action { Report = "report", Ignore = "ignore", Stop = "stop" });

impl Status {
    fn leads_to(self, next: Self) -> bool {
        use Status::*;
        match self {
            Created => matches!(next, Running | Aborting | Null),
            Running => matches!(next, Paused | Ready | Waiting | Aborting),
            Paused => next == Running,
            Ready => matches!(next, Standby | Waiting | Aborting),
            Standby => next == Ready,
            Waiting => matches!(next, Pending | Aborting),
            Pending | Aborting => matches!(next, Aborting | Concluded),
            Concluded => next == Null,
            Null => false,
        }
    }

    fn accepts(self, verb: Verb) -> bool {
        use Status::*;
        match verb {
            Verb::Cancel => !matches!(self, Aborting | Concluded | Null),
            Verb::Pause | Verb::Resume | Verb::SetSpeed | Verb::Change => matches!(self, Created | Running | Paused | Ready | Standby),
            Verb::Complete => matches!(self, Ready | Standby),
            Verb::Finalize => self == Pending,
            Verb::Dismiss => self == Concluded,
        }
    }

    /// Its engine has nothing more to do.
    fn is_over(self) -> bool {
        use Status::*;
        matches!(self, Waiting | Pending | Aborting | Concluded | Null)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Info {
    pub id: String,
    pub kind: Kind,
    pub status: Status,
    pub busy: bool,
    pub paused: bool,
    pub offset: u64,
    pub len: u64,
    pub speed: u64,
    pub io_status: IoStatus,
    pub auto_finalize: bool,
    pub auto_dismiss: bool,
    pub error: Option<String>,
}

impl Info {
    pub fn ready(&self) -> bool {
        matches!(self.status, Status::Ready | Status::Standby)
    }
}

/// `Info` is how the job was at that moment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Status { id: String, status: Status },
    Ready(Info),
    /// Only of a job that waits for `finalize`.
    Pending(Info),
    /// Also when it failed, and then it has the error.
    Completed(Info),
    Cancelled(Info),
    Error { id: String, side: Side, action: Action },
    /// For the log.
    Note { id: String, what: String },
}

/// What a job does. After `run` everything is called in the turn of the jobs, so none of it may give orders to a job.
pub trait Work: Send + Sync {
    fn kind(&self) -> Kind;
    fn run(&self, job: &Handle) -> Result<End>;
    /// The last that may fail: here the files are written that say how the disks are from now on.
    fn prepare(&self) -> Result<()> {
        Ok(())
    }
    /// It ended well, and those that end with it too.
    fn commit(&self) {}
    fn abort(&self) {}
    /// After one of those two.
    fn clean(&self) {}
    /// Someone wants it to end. Whether it stops now, or ends well what is left.
    fn cancel(&self, _force: bool) -> bool {
        true
    }
    /// `None`: this kind ends by itself.
    fn complete(&self) -> Option<Result<()>> {
        None
    }
}

/// Jobs that end together: if one of them fails, none has done anything.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Group(u64);

pub struct Spec {
    /// `None`: nobody outside hears of it.
    pub id: Option<String>,
    pub work: Arc<dyn Work>,
    pub group: Option<Group>,
    pub speed: i64,
    pub on_read_error: OnError,
    pub on_write_error: OnError,
    pub auto_finalize: bool,
    pub auto_dismiss: bool,
}

impl Spec {
    pub fn new(id: impl Into<String>, work: Arc<dyn Work>) -> Self {
        let report = OnError::Report;
        Self { id: Some(id.into()), work, group: None, speed: 0, on_read_error: report, on_write_error: report, auto_finalize: true, auto_dismiss: true }
    }
}

struct Job {
    number: u64,
    spec: Spec,
    group: u64,
    status: Status,
    started: bool,
    /// Its thread does nothing more with the disks.
    ran: bool,
    pauses: u32,
    user_paused: bool,
    under_way: usize,
    /// Asked to end.
    cancelled: bool,
    /// Now.
    forced: bool,
    error: Option<Error>,
    io_status: IoStatus,
    speed: u64,
    /// Nothing begins until then, to keep the speed.
    free_at: Option<Instant>,
    failures: u32,
    passed: u64,
    total: u64,
}

#[derive(Default)]
struct State {
    jobs: Vec<Job>,
    last: u64,
}

type Tell = Box<dyn Fn(Event) + Send + Sync>;

pub struct Jobs {
    turn: Mutex<()>,
    state: Mutex<State>,
    changed: Condvar,
    tell: Tell,
}

/// A job, for its own thread.
pub struct Handle {
    jobs: Arc<Jobs>,
    number: u64,
}

impl Job {
    fn info(&self) -> Info {
        Info {
            id: self.spec.id.clone().unwrap_or_default(),
            kind: self.spec.work.kind(),
            status: self.status,
            busy: self.under_way > 0,
            paused: self.pauses > 0,
            offset: self.passed,
            len: self.total,
            speed: self.speed,
            io_status: self.io_status,
            auto_finalize: self.spec.auto_finalize,
            auto_dismiss: self.spec.auto_dismiss,
            error: self.error.as_ref().map(|e| e.to_string()),
        }
    }

    fn tell(&self, tell: &Tell, what: impl FnOnce(Info) -> Event) {
        if self.spec.id.is_some() {
            tell(what(self.info()));
        }
    }

    fn becomes(&mut self, next: Status, tell: &Tell) {
        debug_assert!(self.status.leads_to(next), "a job goes from {:?} to {next:?}", self.status);
        let changes = self.status != next;
        self.status = next;
        if changes {
            self.tell(tell, |i| Event::Status { id: i.id, status: next });
        }
    }

    fn allow(&self, verb: Verb) -> Result<()> {
        if self.status.accepts(verb) {
            return Ok(());
        }
        let id = self.spec.id.as_deref().unwrap_or_default();
        Err(Error::new(EPERM, format!("Job '{id}' in state '{}' cannot accept command verb '{}'", self.status.text(), verb.text())))
    }

    /// Nothing of it is under way, and nothing begins while there is a pause.
    fn rest(&mut self, tell: &Tell) {
        if self.pauses > 0 && self.under_way == 0 && !self.ran && !self.forced {
            match self.status {
                Status::Running => self.becomes(Status::Paused, tell),
                Status::Ready => self.becomes(Status::Standby, tell),
                _ => {}
            }
        }
    }

    fn wake(&mut self, tell: &Tell) {
        if self.pauses == 0 || self.forced {
            match self.status {
                Status::Paused => self.becomes(Status::Running, tell),
                Status::Standby => self.becomes(Status::Ready, tell),
                _ => {}
            }
        }
    }

    fn no_user_pause(&mut self) {
        if self.user_paused {
            self.user_paused = false;
            self.io_status = IoStatus::Ok;
            self.pauses = self.pauses.saturating_sub(1);
        }
    }

    /// If it failed or was stopped, it is on its way out.
    fn settle(&mut self, tell: &Tell) -> bool {
        if self.error.is_none() && self.forced {
            self.error = Some(Error::code(ECANCELED));
        }
        if self.error.is_some() {
            self.becomes(Status::Aborting, tell);
        }
        self.error.is_none()
    }
}

/// Letters, digits, `-`, `.` and `_`, and first a letter.
fn well_formed(id: &str) -> bool {
    id.starts_with(|c: char| c.is_ascii_alphabetic()) && id.chars().all(|c| c.is_ascii_alphanumeric() || "-._".contains(c))
}

impl Jobs {
    /// `tell` gets all the events, in order. It may not call anything of the jobs.
    pub fn new(tell: impl Fn(Event) + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(Self { turn: Mutex::default(), state: Mutex::default(), changed: Condvar::new(), tell: Box::new(tell) })
    }

    fn turn(&self) -> MutexGuard<'_, ()> {
        self.turn.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn wait<'a>(&self, s: MutexGuard<'a, State>) -> MutexGuard<'a, State> {
        self.changed.wait(s).unwrap_or_else(|e| e.into_inner())
    }

    fn with<R>(&self, number: u64, f: impl FnOnce(&mut Job) -> R) -> Option<R> {
        self.lock().jobs.iter_mut().find(|j| j.number == number).map(f)
    }

    fn work(&self, number: u64) -> Option<Arc<dyn Work>> {
        self.with(number, |j| j.spec.work.clone())
    }

    fn named(&self, id: &str) -> Result<u64> {
        let s = self.lock();
        s.jobs.iter().find(|j| j.spec.id.as_deref() == Some(id)).map(|j| j.number).ok_or_else(|| Error::new(EINVAL, "Job not found"))
    }

    fn allowed(&self, id: &str, verb: Verb) -> Result<u64> {
        let number = self.named(id)?;
        self.with(number, |j| j.allow(verb)).unwrap_or(Ok(()))?;
        Ok(number)
    }

    /// Those of the same group as this one, that is with them.
    fn together(&self, number: u64) -> Vec<u64> {
        let s = self.lock();
        let group = s.jobs.iter().find(|j| j.number == number).map(|j| j.group);
        s.jobs.iter().filter(|j| Some(j.group) == group && !matches!(j.status, Status::Concluded | Status::Null)).map(|j| j.number).collect()
    }

    pub fn group(&self) -> Group {
        let mut s = self.lock();
        s.last += 1;
        Group(s.last)
    }

    /// It does nothing until `start`.
    pub fn create(&self, spec: Spec) -> Result<u64> {
        let mut s = self.lock();
        if let Some(id) = &spec.id {
            if id.is_empty() {
                return Err(Error::invalid("An explicit job ID is required"));
            }
            if !well_formed(id) {
                return Err(Error::invalid(format!("Invalid job ID '{id}'")));
            }
            if s.jobs.iter().any(|j| j.spec.id.as_ref() == Some(id)) {
                return Err(Error::invalid(format!("Job ID '{id}' already in use")));
            }
        }
        let speed = speed(spec.speed)?;
        s.last += 1;
        let number = s.last;
        let mut job = Job {
            number,
            group: spec.group.map_or(number, |g| g.0),
            spec,
            status: Status::Null,
            started: false,
            ran: false,
            pauses: 0,
            user_paused: false,
            under_way: 0,
            cancelled: false,
            forced: false,
            error: None,
            io_status: IoStatus::Ok,
            speed,
            free_at: None,
            failures: 0,
            passed: 0,
            total: 0,
        };
        job.status = Status::Created;
        job.tell(&self.tell, |i| Event::Status { id: i.id, status: Status::Created });
        s.jobs.push(job);
        Ok(number)
    }

    pub fn start(self: &Arc<Self>, number: u64) {
        let work = self.with(number, |j| {
            (j.status == Status::Created).then(|| {
                j.started = true;
                j.becomes(Status::Running, &self.tell);
                j.rest(&self.tell);
                (j.spec.work.clone(), j.spec.work.kind().text())
            })
        });
        let Some(Some((work, name))) = work else { return };
        let job = Handle { jobs: self.clone(), number };
        let run = move || {
            // It may have been paused before it began.
            let end = if job.begin() {
                job.end();
                work.run(&job)
            } else {
                Ok(End::Stopped)
            };
            job.jobs.ran(number, end);
        };
        if let Err(e) = std::thread::Builder::new().name(format!("job-{name}")).spawn(run) {
            self.ran(number, Err(e.into()));
        }
    }

    fn ran(&self, number: u64, end: Result<End>) {
        {
            let mut s = self.lock();
            loop {
                let Some(j) = s.jobs.iter_mut().find(|j| j.number == number) else { return };
                // The end changes the disks, so it also waits for a pause.
                if j.pauses == 0 || j.forced {
                    j.wake(&self.tell);
                    j.ran = true;
                    j.error = match end {
                        Ok(End::Done) => None,
                        Ok(End::Stopped) => Some(Error::code(ECANCELED)),
                        Err(e) => Some(e),
                    };
                    break;
                }
                s = self.wait(s);
            }
            self.changed.notify_all();
        }
        let _turn = self.turn();
        // If one of its group failed meanwhile, that one has already ended this one too.
        if self.with(number, |j| !j.status.is_over()) == Some(true) {
            self.completed(number);
        }
    }

    // From here on until the next line like this one, all is called in the turn.

    fn completed(&self, number: u64) {
        if self.with(number, |j| j.settle(&self.tell)) == Some(false) {
            return self.abort_group(number);
        }
        self.with(number, |j| j.becomes(Status::Waiting, &self.tell));
        let group = self.together(number);
        if group.iter().any(|&n| self.with(n, |j| !j.status.is_over()) == Some(true)) {
            return;
        }
        let mut by_hand = false;
        for &n in &group {
            self.with(n, |j| {
                j.becomes(Status::Pending, &self.tell);
                if !j.spec.auto_finalize {
                    by_hand = true;
                    j.tell(&self.tell, Event::Pending);
                }
            });
        }
        if !by_hand {
            self.finish_group(number);
        }
    }

    fn finish_group(&self, number: u64) {
        let group = self.together(number);
        for &n in &group {
            if let Some(Err(e)) = self.work(n).map(|w| w.prepare()) {
                self.with(n, |j| {
                    j.error = Some(e);
                    j.settle(&self.tell);
                });
                return self.abort_group(n);
            }
        }
        for n in group {
            self.conclude(n);
        }
    }

    fn abort_group(&self, number: u64) {
        let group = self.together(number);
        for &n in group.iter().filter(|&&n| n != number) {
            self.ask_to_end(n, true);
        }
        for n in group {
            let mut s = self.lock();
            while s.jobs.iter().any(|j| j.number == n && j.started && !j.ran) {
                s = self.wait(s);
            }
            drop(s);
            self.conclude(n);
        }
    }

    fn conclude(&self, number: u64) {
        let Some((work, well)) = self.with(number, |j| (j.spec.work.clone(), j.settle(&self.tell))) else { return };
        if well { work.commit() } else { work.abort() }
        work.clean();
        let gone = self.with(number, |j| {
            if j.started {
                j.tell(&self.tell, if j.forced { Event::Cancelled } else { Event::Completed });
            }
            j.becomes(Status::Concluded, &self.tell);
            j.spec.auto_dismiss || !j.started
        });
        if gone == Some(true) {
            self.forget(number);
        }
        self.changed.notify_all();
    }

    fn forget(&self, number: u64) {
        let mut s = self.lock();
        if let Some(at) = s.jobs.iter().position(|j| j.number == number) {
            let mut job = s.jobs.remove(at);
            job.becomes(Status::Null, &self.tell);
        }
        drop(s);
        self.changed.notify_all();
    }

    fn ask_to_end(&self, number: u64, force: bool) -> bool {
        let Some(work) = self.work(number) else { return force };
        let force = work.cancel(force);
        self.with(number, |j| {
            j.no_user_pause();
            // One that already ended well cannot do it again.
            if force || !j.ran {
                j.cancelled = true;
                j.forced |= force;
            }
            j.wake(&self.tell);
        });
        self.changed.notify_all();
        force
    }

    fn cancel_number(&self, number: u64, force: bool) {
        self.ask_to_end(number, force);
        match self.with(number, |j| (j.started, j.ran && j.forced)) {
            Some((false, _)) => self.completed(number),
            // It waits for others, or for somebody to finalize it.
            Some((true, true)) if self.with(number, |j| j.status.is_over()) == Some(true) => self.abort_group(number),
            _ => {}
        }
    }

    // Until here.

    pub fn cancel(&self, id: &str, force: bool) -> Result<()> {
        let _turn = self.turn();
        let number = self.allowed(id, Verb::Cancel)?;
        self.cancel_number(number, force);
        Ok(())
    }

    /// When it returns, nobody has a job any more.
    pub fn cancel_all(&self) {
        loop {
            let turn = self.turn();
            let Some((number, status)) = self.lock().jobs.first().map(|j| (j.number, j.status)) else { return };
            if status == Status::Concluded {
                self.forget(number);
                continue;
            }
            self.cancel_number(number, true);
            drop(turn);
            let mut s = self.lock();
            while s.jobs.iter().any(|j| j.number == number && j.status != Status::Concluded) {
                s = self.wait(s);
            }
        }
    }

    pub fn pause(&self, id: &str) -> Result<()> {
        let number = self.allowed(id, Verb::Pause)?;
        self.with(number, |j| {
            if j.user_paused {
                return Err(Error::invalid("Job is already paused"));
            }
            j.user_paused = true;
            j.pauses += 1;
            j.rest(&self.tell);
            Ok(())
        })
        .unwrap_or(Ok(()))
    }

    pub fn resume(&self, id: &str) -> Result<()> {
        let number = self.named(id)?;
        let done = self.with(number, |j| {
            if !j.user_paused {
                return Err(Error::invalid("Can't resume a job that was not paused"));
            }
            j.allow(Verb::Resume)?;
            j.no_user_pause();
            j.wake(&self.tell);
            Ok(())
        });
        self.changed.notify_all();
        done.unwrap_or(Ok(()))
    }

    /// Not of the user: someone needs the disks quiet. It returns when they are, as far as this job goes. Each one asks for its `release`.
    pub fn hold(&self, number: u64) {
        self.with(number, |j| {
            j.pauses += 1;
            j.rest(&self.tell);
        });
        let mut s = self.lock();
        while s.jobs.iter().any(|j| j.number == number && j.under_way > 0) {
            s = self.wait(s);
        }
    }

    pub fn release(&self, number: u64) {
        self.with(number, |j| {
            j.pauses = j.pauses.saturating_sub(1);
            j.wake(&self.tell);
        });
        self.changed.notify_all();
    }

    pub fn complete(&self, id: &str) -> Result<()> {
        let _turn = self.turn();
        let number = self.allowed(id, Verb::Complete)?;
        let cannot = || Error::invalid(format!("The active block job '{id}' cannot be completed"));
        if self.with(number, |j| j.cancelled) == Some(true) {
            return Err(cannot());
        }
        let done = self.work(number).and_then(|w| w.complete()).ok_or_else(cannot)?;
        self.changed.notify_all();
        done
    }

    pub fn finalize(&self, id: &str) -> Result<()> {
        let _turn = self.turn();
        let number = self.allowed(id, Verb::Finalize)?;
        self.finish_group(number);
        Ok(())
    }

    pub fn dismiss(&self, id: &str) -> Result<()> {
        let _turn = self.turn();
        let number = self.allowed(id, Verb::Dismiss)?;
        self.forget(number);
        Ok(())
    }

    pub fn set_speed(&self, id: &str, bytes: i64) -> Result<()> {
        let number = self.allowed(id, Verb::SetSpeed)?;
        let speed = speed(bytes)?;
        self.with(number, |j| (j.speed, j.free_at) = (speed, None));
        self.changed.notify_all();
        Ok(())
    }

    pub fn info(&self, id: &str) -> Result<Info> {
        let number = self.named(id)?;
        self.with(number, |j| j.info()).ok_or_else(|| Error::invalid("Job not found"))
    }

    pub fn all(&self) -> Vec<Info> {
        self.lock().jobs.iter().filter(|j| j.spec.id.is_some()).map(Job::info).collect()
    }
}

fn speed(bytes: i64) -> Result<u64> {
    u64::try_from(bytes).map_err(|_| Error::invalid("Parameter 'speed' expects a non-negative value"))
}

impl Handle {
    /// Someone asked it to end, now or when it can.
    pub fn cancelled(&self) -> bool {
        self.jobs.with(self.number, |j| j.cancelled).unwrap_or(true)
    }
}

impl Control for Handle {
    fn total(&self, bytes: u64) {
        self.jobs.with(self.number, |j| j.total = bytes);
    }

    fn begin(&self) -> bool {
        let mut s = self.jobs.lock();
        loop {
            let Some(j) = s.jobs.iter_mut().find(|j| j.number == self.number) else { return false };
            if j.forced {
                return false;
            }
            let now = Instant::now();
            if j.pauses == 0 {
                match j.free_at {
                    Some(at) if at > now => {
                        s = self.jobs.changed.wait_timeout(s, at - now).unwrap_or_else(|e| e.into_inner()).0;
                    }
                    _ => {
                        j.under_way += 1;
                        return true;
                    }
                }
            } else {
                s = self.jobs.wait(s);
            }
        }
    }

    fn end(&self) {
        let quiet = self.jobs.with(self.number, |j| {
            j.under_way = j.under_way.saturating_sub(1);
            j.rest(&self.jobs.tell);
            j.under_way == 0
        });
        if quiet == Some(true) {
            self.jobs.changed.notify_all();
        }
    }

    fn passed(&self, bytes: u64, written: bool) {
        self.jobs.with(self.number, |j| {
            j.passed += bytes;
            if written {
                j.failures = 0;
                if j.speed > 0 {
                    let now = Instant::now();
                    let time = Duration::from_secs_f64(bytes as f64 / j.speed as f64);
                    // Too far to say is far enough.
                    j.free_at = j.free_at.map_or(now, |at| at.max(now)).checked_add(time).or(j.free_at);
                }
            }
        });
    }

    fn failed(&self, side: Side, error: &Error) -> Answer {
        let tell = &self.jobs.tell;
        let mut s = self.jobs.lock();
        let Some(j) = s.jobs.iter_mut().find(|j| j.number == self.number) else { return Answer::Fail };
        let full = error.code == crate::error::code::ENOSPC;
        let action = match if side == Side::Read { j.spec.on_read_error } else { j.spec.on_write_error } {
            OnError::Report => Action::Report,
            OnError::Ignore => Action::Ignore,
            OnError::Stop => Action::Stop,
            OnError::Enospc | OnError::Auto => if full { Action::Stop } else { Action::Report },
        };
        j.tell(tell, |i| Event::Error { id: i.id, side, action });
        match action {
            Action::Report => Answer::Fail,
            Action::Stop => {
                if !j.user_paused {
                    j.user_paused = true;
                    j.pauses += 1;
                }
                if j.io_status == IoStatus::Ok {
                    j.io_status = if full { IoStatus::NoSpace } else { IoStatus::Failed };
                }
                j.rest(tell);
                Answer::Again
            }
            Action::Ignore if j.spec.work.kind() == Kind::Stream => Answer::Skip,
            Action::Ignore => {
                // Longer each time, so that a drive that always fails does not take a whole processor.
                let until = Instant::now() + Duration::from_millis(10 << j.failures.min(7));
                j.failures += 1;
                loop {
                    let left = until.saturating_duration_since(Instant::now());
                    if left.is_zero() || s.jobs.iter().any(|j| j.number == self.number && j.forced) {
                        return Answer::Again;
                    }
                    s = self.jobs.changed.wait_timeout(s, left).unwrap_or_else(|e| e.into_inner()).0;
                }
            }
        }
    }

    fn ready(&self) {
        let tell = &self.jobs.tell;
        self.jobs.with(self.number, |j| {
            if j.status == Status::Running {
                j.becomes(Status::Ready, tell);
                j.tell(tell, Event::Ready);
            }
        });
    }

    fn note(&self, what: &str) {
        self.jobs.with(self.number, |j| j.tell(&self.jobs.tell, |i| Event::Note { id: i.id, what: what.into() }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Goes through ten pieces, and does what it is told at the sixth.
    struct Ten {
        kind: Kind,
        fail: Option<i32>,
        ready: bool,
        go: Mutex<bool>,
        did: Mutex<Vec<&'static str>>,
    }

    fn ten(kind: Kind) -> Ten {
        Ten { kind, fail: None, ready: false, go: Mutex::new(false), did: Mutex::default() }
    }

    impl Work for Ten {
        fn kind(&self) -> Kind {
            self.kind
        }
        fn run(&self, job: &Handle) -> Result<End> {
            job.total(10);
            let mut fail = self.fail;
            for n in 0..10 {
                loop {
                    if !job.begin() {
                        return Ok(End::Stopped);
                    }
                    if n == 5
                        && let Some(e) = fail.take()
                    {
                        job.end();
                        match job.failed(Side::Write, &Error::code(e)) {
                            Answer::Fail => return Err(Error::code(e)),
                            _ => continue,
                        }
                    }
                    job.passed(1, true);
                    job.end();
                    break;
                }
            }
            if self.ready {
                job.ready();
                while !*self.go.lock().unwrap() {
                    if !job.begin() {
                        return Ok(End::Stopped);
                    }
                    job.end();
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
            Ok(End::Done)
        }
        fn prepare(&self) -> Result<()> {
            self.did.lock().unwrap().push("prepare");
            Ok(())
        }
        fn commit(&self) {
            self.did.lock().unwrap().push("commit");
        }
        fn abort(&self) {
            self.did.lock().unwrap().push("abort");
        }
        fn clean(&self) {
            self.did.lock().unwrap().push("clean");
        }
        fn complete(&self) -> Option<Result<()>> {
            self.ready.then(|| {
                *self.go.lock().unwrap() = true;
                Ok(())
            })
        }
    }

    type Said = Arc<Mutex<Vec<String>>>;

    fn jobs() -> (Arc<Jobs>, Said) {
        let said = Said::default();
        let to = said.clone();
        let jobs = Jobs::new(move |e| {
            to.lock().unwrap().push(match e {
                Event::Status { id, status } => format!("{id} {}", status.text()),
                Event::Ready(i) => format!("{} READY", i.id),
                Event::Pending(i) => format!("{} PENDING", i.id),
                Event::Completed(i) => format!("{} COMPLETED {}/{} {}", i.id, i.offset, i.len, i.error.unwrap_or_default()),
                Event::Cancelled(i) => format!("{} CANCELLED", i.id),
                Event::Error { id, side, action } => format!("{id} ERROR {side:?} {}", action.text()),
                Event::Note { .. } => return,
            })
        });
        (jobs, said)
    }

    fn until(jobs: &Jobs, what: impl Fn(&[Info]) -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        while !what(&jobs.all()) {
            assert!(Instant::now() < end, "it does not get there: {:?}", jobs.all());
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn a_job_says_its_states_in_order() {
        let (jobs, said) = jobs();
        let work = Arc::new(ten(Kind::Commit));
        jobs.start(jobs.create(Spec::new("a", work.clone())).unwrap());
        until(&jobs, |all| all.is_empty());
        let wanted = ["a created", "a running", "a waiting", "a pending", "a COMPLETED 10/10 ", "a concluded", "a null"];
        assert_eq!(*said.lock().unwrap(), wanted);
        assert_eq!(*work.did.lock().unwrap(), ["prepare", "commit", "clean"]);
    }

    #[test]
    fn what_a_state_does_not_take_is_refused() {
        let (jobs, _) = jobs();
        let work = || Arc::new(Ten { ready: true, ..ten(Kind::Mirror) });
        let refused = |id: &str| jobs.create(Spec::new(id, work())).unwrap_err().to_string();
        assert_eq!(refused("1a"), "Invalid job ID '1a'");
        assert_eq!(refused(""), "An explicit job ID is required");
        let n = jobs.create(Spec { auto_dismiss: false, auto_finalize: false, ..Spec::new("a", work()) }).unwrap();
        assert_eq!(refused("a"), "Job ID 'a' already in use");
        assert_eq!(jobs.complete("a").unwrap_err().to_string(), "Job 'a' in state 'created' cannot accept command verb 'complete'");
        assert_eq!(jobs.resume("a").unwrap_err().to_string(), "Can't resume a job that was not paused");
        jobs.pause("a").unwrap();
        assert_eq!(jobs.pause("a").unwrap_err().to_string(), "Job is already paused");
        jobs.start(n);
        until(&jobs, |all| all[0].status == Status::Paused);
        assert_eq!(jobs.info("a").unwrap().offset, 0);
        jobs.resume("a").unwrap();
        until(&jobs, |all| all[0].ready());
        jobs.complete("a").unwrap();
        until(&jobs, |all| all[0].status == Status::Pending);
        assert_eq!(jobs.pause("a").unwrap_err().to_string(), "Job 'a' in state 'pending' cannot accept command verb 'pause'");
        jobs.finalize("a").unwrap();
        assert_eq!(jobs.info("a").unwrap().status, Status::Concluded);
        jobs.dismiss("a").unwrap();
        assert_eq!(jobs.info("a").unwrap_err().to_string(), "Job not found");
        assert_eq!(jobs.set_speed("a", 1).unwrap_err().to_string(), "Job not found");
    }

    #[test]
    fn an_error_stops_it_until_it_is_resumed() {
        let (jobs, said) = jobs();
        let work = Arc::new(Ten { fail: Some(crate::error::code::ENOSPC), ..ten(Kind::Backup) });
        jobs.start(jobs.create(Spec { on_write_error: OnError::Enospc, ..Spec::new("a", work) }).unwrap());
        until(&jobs, |all| all[0].status == Status::Paused);
        assert_eq!(jobs.info("a").unwrap().io_status, IoStatus::NoSpace);
        jobs.resume("a").unwrap();
        until(&jobs, |all| all.is_empty());
        let said = said.lock().unwrap();
        assert!(said.contains(&"a ERROR Write stop".into()) && said.contains(&"a COMPLETED 10/10 ".into()), "{said:?}");
    }

    #[test]
    fn if_one_of_a_group_fails_none_has_done_anything() {
        let (jobs, said) = jobs();
        let group = Some(jobs.group());
        let works = [None, None, Some(crate::error::code::EIO)].map(|fail| Arc::new(Ten { fail, ..ten(Kind::Backup) }));
        let make = |n: usize| jobs.create(Spec { group, ..Spec::new(["a", "b", "c"][n], works[n].clone()) }).unwrap();
        let numbers = [make(0), make(1), make(2)];
        jobs.start(numbers[0]);
        until(&jobs, |all| all[0].status == Status::Waiting);
        jobs.start(numbers[2]);
        until(&jobs, |all| all.is_empty());
        for w in &works {
            assert_eq!(*w.did.lock().unwrap(), ["abort", "clean"]);
        }
        let said = said.lock().unwrap();
        assert!(said.contains(&"a CANCELLED".into()));
        assert!(!said.iter().any(|s| s.starts_with("b C")), "it had not begun: {said:?}");
        assert!(said.iter().any(|s| s.starts_with("c COMPLETED 5/10 ") && s.len() > 17));
    }

    #[test]
    fn the_speed_is_kept_and_a_cancel_does_not_wait_for_it() {
        let (jobs, _) = jobs();
        let from = Instant::now();
        jobs.start(jobs.create(Spec { speed: 100, ..Spec::new("a", Arc::new(ten(Kind::Stream))) }).unwrap());
        until(&jobs, |all| all.is_empty());
        assert!(from.elapsed() >= Duration::from_millis(85));
        jobs.start(jobs.create(Spec { speed: 1, ..Spec::new("b", Arc::new(ten(Kind::Stream))) }).unwrap());
        until(&jobs, |all| all[0].offset > 0);
        let from = Instant::now();
        jobs.cancel_all();
        assert!(jobs.all().is_empty() && from.elapsed() < Duration::from_millis(900));
    }
}
