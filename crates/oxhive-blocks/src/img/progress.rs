// From: util/qemu-progress.c
// Copyright (C) 2011 Jes Sorensen <Jes.Sorensen@redhat.com>
//! How far a long work is, in one line that is written over. Without it, a SIGUSR1 asks for it once.

use super::Tool;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

static ASKED: AtomicBool = AtomicBool::new(false);

pub struct Progress {
    shown: bool,
    current: f32,
    last: f32,
    step: f32,
}

#[cfg(unix)]
fn listen() {
    extern "C" fn asked(_: libc::c_int) {
        ASKED.store(true, Relaxed);
    }
    // SAFETY: the function only stores to an atomic, which a signal may do.
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = asked as extern "C" fn(libc::c_int) as usize;
        action.sa_flags = libc::SA_RESTART;
        libc::sigfillset(&mut action.sa_mask);
        libc::sigaction(libc::SIGUSR1, &action, std::ptr::null_mut());
    }
}

#[cfg(not(unix))]
fn listen() {}

impl Progress {
    pub fn new(shown: bool, step: f32) -> Self {
        if !shown {
            listen();
        }
        Self { shown, current: 0.0, last: 0.0, step }
    }

    /// A person looks at it all the time.
    pub fn shown(&self) -> bool {
        self.shown
    }

    /// So much of the whole is done.
    pub fn set(&mut self, tool: &mut Tool, percent: f32) {
        self.current = percent.min(100.0);
        let far = self.current > self.last + self.step || self.current < self.last - self.step;
        if !(far || self.current == 100.0 || self.current == 0.0) {
            return;
        }
        self.last = self.current;
        if self.shown {
            tool.say(format_args!("    ({:.2}/100%)\r", self.current));
            tool.flush();
        } else if ASKED.swap(false, Relaxed) {
            let _ = writeln!(tool.err, "    ({:.2}/100%)", self.current);
        }
    }

    /// So much more.
    pub fn add(&mut self, tool: &mut Tool, percent: f32) {
        self.set(tool, self.current + percent / 100.0 * 100.0);
    }

    pub fn end(self, tool: &mut Tool) {
        if self.shown {
            tool.say("\n");
        }
    }
}
