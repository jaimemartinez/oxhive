// Own
//! The requests that nobody waits for.
//!
//! They are done one after another in the order in which they were sent, so that they end in it too. Only when the one that is under way takes long, or has been
//! stopped by a `break`, another thread goes on with the next: most of the times there is one thread, and if nothing is sent there is none.

use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// For how long a request keeps the next one waiting.
pub const PATIENCE: Duration = Duration::from_millis(5);
const MOST_THREADS: usize = 64;

type Work<T> = Box<dyn FnOnce() -> T + Send>;

struct State<T> {
    waiting: VecDeque<Work<T>>,
    threads: usize,
    idle: usize,
    running: usize,
    /// When a thread last took something, or was made to.
    moved: Instant,
    done: VecDeque<std::thread::Result<T>>,
    over: bool,
}

struct Shared<T> {
    state: Mutex<State<T>>,
    work: Condvar,
    ended: Condvar,
}

pub struct Queue<T: Send + 'static>(Arc<Shared<T>>);

impl<T: Send + 'static> Default for Queue<T> {
    fn default() -> Self {
        let state = State { waiting: VecDeque::new(), threads: 0, idle: 0, running: 0, moved: Instant::now(), done: VecDeque::new(), over: false };
        Self(Arc::new(Shared { state: Mutex::new(state), work: Condvar::new(), ended: Condvar::new() }))
    }
}

impl<T: Send + 'static> Queue<T> {
    fn lock(&self) -> MutexGuard<'_, State<T>> {
        lock(&self.0.state)
    }

    pub fn send(&self, work: impl FnOnce() -> T + Send + 'static) {
        let mut s = self.lock();
        s.waiting.push_back(Box::new(work));
        if s.idle > 0 {
            self.0.work.notify_one();
        } else if s.threads == 0 {
            self.another(s);
        }
    }

    /// One that ended before it began.
    pub fn finish(&self, one: T) {
        self.lock().done.push_back(Ok(one));
    }

    /// One more thread. If the system gives none, the work is done here.
    fn another(&self, mut s: MutexGuard<'_, State<T>>) {
        s.moved = Instant::now();
        s.threads += 1;
        drop(s);
        let shared = self.0.clone();
        if std::thread::Builder::new().name("request".into()).spawn(move || work(&shared)).is_ok() {
            return;
        }
        let mut s = self.lock();
        s.threads -= 1;
        if s.threads == 0 && let Some(one) = s.waiting.pop_front() {
            drop(s);
            let done = catch_unwind(AssertUnwindSafe(one));
            self.lock().done.push_back(done);
        }
    }

    /// Lets the next request go on if the ones before it take too long. To be called now and then by whoever waits.
    pub fn attend(&self) {
        let s = self.lock();
        if !s.waiting.is_empty() && s.idle == 0 && s.threads < MOST_THREADS && s.moved.elapsed() >= PATIENCE {
            self.another(s);
        }
    }

    /// One that has ended, if there is one.
    pub fn ended(&self) -> Option<T> {
        let one = self.lock().done.pop_front()?;
        Some(one.unwrap_or_else(|panic| resume_unwind(panic)))
    }

    /// Some are not known to have ended.
    pub fn busy(&self) -> bool {
        let s = self.lock();
        !s.waiting.is_empty() || s.running > 0 || !s.done.is_empty()
    }

    /// Waits until one ends, or `until`. None: it is that time, or there was nothing to wait for.
    pub fn wait(&self, until: Option<Instant>) -> Option<T> {
        loop {
            if let Some(one) = self.ended() {
                return Some(one);
            }
            self.attend();
            let s = self.lock();
            if !s.done.is_empty() {
                continue;
            }
            if s.waiting.is_empty() && s.running == 0 {
                return None;
            }
            let mut time = if s.waiting.is_empty() { Duration::from_secs(3600) } else { PATIENCE };
            if let Some(until) = until {
                let left = until.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return None;
                }
                time = time.min(left);
            }
            drop(self.0.ended.wait_timeout(s, time));
        }
    }
}

impl<T: Send + 'static> Drop for Queue<T> {
    fn drop(&mut self) {
        self.lock().over = true;
        self.0.work.notify_all();
    }
}

fn lock<T>(state: &Mutex<State<T>>) -> MutexGuard<'_, State<T>> {
    state.lock().unwrap_or_else(|e| e.into_inner())
}

fn work<T: Send>(shared: &Shared<T>) {
    let mut s = lock(&shared.state);
    loop {
        if let Some(one) = s.waiting.pop_front() {
            s.running += 1;
            s.moved = Instant::now();
            drop(s);
            let done = catch_unwind(AssertUnwindSafe(one));
            s = lock(&shared.state);
            s.running -= 1;
            s.done.push_back(done);
            shared.ended.notify_all();
        } else if s.over {
            return;
        } else {
            s.idle += 1;
            s = shared.work.wait(s).unwrap_or_else(|e| e.into_inner());
            s.idle -= 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn they_end_in_the_order_in_which_they_were_sent() {
        let q = Queue::default();
        for n in 0..200 {
            q.send(move || n);
        }
        let ended: Vec<i32> = std::iter::from_fn(|| q.wait(None)).collect();
        assert_eq!(ended, (0..200).collect::<Vec<_>>());
        assert!(!q.busy());
        assert_eq!(q.lock().threads, 1);
    }

    #[test]
    fn one_that_is_stopped_does_not_stop_the_rest() {
        let q = Queue::default();
        let (go, stopped) = mpsc::channel::<()>();
        q.send(move || {
            let _ = stopped.recv();
            1
        });
        q.send(|| 2);
        q.send(|| 3);
        assert_eq!((q.wait(None), q.wait(None)), (Some(2), Some(3)));
        assert_eq!(q.wait(Some(Instant::now() + Duration::from_millis(20))), None);
        assert!(q.busy());
        go.send(()).unwrap();
        assert_eq!((q.wait(None), q.wait(None)), (Some(1), None));
    }
}
