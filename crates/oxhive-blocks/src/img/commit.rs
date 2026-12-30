// From: qemu-img.c
// Copyright (c) 2003-2008 Fabrice Bellard
//! `commit`: takes what an image has down to one of those behind it.

use super::chain::find_behind;
use super::disk::finish;
use super::getopt::{Id, Long, Options};
use super::progress::Progress;
use super::{HELP, IMAGE_OPTS, OBJECT, Run, Tool};
use crate::error::code::ENOTSUP;
use crate::error::strerror;
use crate::file::Access;
use crate::jobs::{Commit, Control, Reins, commit};
use crate::node::Node;
use crate::open::{Want, file_name};
use crate::{Error, Result};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

/// How far it is, and no faster than what was asked.
struct Limit {
    reins: Reins,
    /// Bytes for each second. 0: as fast as it can.
    rate: u64,
    free: Mutex<Option<Instant>>,
}

impl Control for Limit {
    fn total(&self, bytes: u64) {
        self.reins.total(bytes);
    }

    fn begin(&self) -> bool {
        let free = *self.free.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(wait) = free.and_then(|t| t.checked_duration_since(Instant::now())) {
            std::thread::sleep(wait);
        }
        self.reins.begin()
    }

    fn end(&self) {
        self.reins.end();
    }

    fn passed(&self, bytes: u64, written: bool) {
        self.reins.passed(bytes, written);
        if self.rate != 0 && written {
            let mut free = self.free.lock().unwrap_or_else(|e| e.into_inner());
            let now = Instant::now();
            let from = free.filter(|t| *t > now).unwrap_or(now);
            *free = from.checked_add(Duration::from_secs_f64(bytes as f64 / self.rate as f64));
        }
    }
}

pub fn run(tool: &mut Tool, words: Vec<String>) -> Run {
    const LONGS: &[Long] = &[HELP, OBJECT, IMAGE_OPTS];
    let (mut format, mut cache, mut base, mut rate) = (None, "writeback".to_string(), None, 0);
    let (mut drop, mut shown, mut quiet, mut by_options) = (false, false, false, false);
    let mut options = Options::new(words, "f:ht:b:dpqr:", LONGS);
    while let Some((id, value)) = tool.option(&mut options)? {
        match id {
            Id::Letter('f') => format = Some(value),
            Id::Letter('t') => cache = value,
            // The images in between are no longer good, and emptying this one would show them.
            Id::Letter('b') => (base, drop) = (Some(value), true),
            Id::Letter('d') => drop = true,
            Id::Letter('p') => shown = true,
            Id::Letter('q') => quiet = true,
            Id::Letter('r') => rate = tool.bytes("rate limit", &value, 0, i64::MAX as u64)?,
            Id::Name("object") => tool.object(&value, 1)?,
            _ => by_options = true,
        }
    }
    let name = tool.one_name(options)?;
    let cache = tool.cache(&cache, "cache")?;
    let access = Access { write: true, unmap: true, cache, ..Access::default() };
    let top = tool.open(by_options, &name, &Want { format, access, backing: true, data: true, ..Want::default() })?.node;
    let mut progress = Progress::new(shown && !quiet, 1.0);
    progress.set(tool, 0.0);
    let done = (|| -> Result<(Arc<dyn Node>, Result<()>)> {
        let base = match &base {
            Some(b) => find_behind(&top, b).ok_or_else(|| Error::invalid(format!("Did not find '{b}' in the backing chain of '{name}'")))?,
            None => top.backing().ok_or_else(|| Error::invalid("Image does not have a backing file"))?,
        };
        base.reopen(Access { resize: true, ..access })?;
        let limit = Limit { reins: Reins::new(), rate, free: Mutex::new(None) };
        let what = Commit { top: &top, base: &base, workers: 8, empty: false };
        let (told, ended) = mpsc::channel();
        let done = std::thread::scope(|scope| {
            let (what, limit) = (&what, &limit);
            scope.spawn(move || {
                // The other side waits for it to the end.
                let _ = told.send(commit(what, limit));
            });
            loop {
                match ended.recv_timeout(Duration::from_millis(100)) {
                    Ok(done) => return done,
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        let (passed, total) = limit.reins.progress();
                        if total != 0 {
                            progress.set(tool, (100.0 * passed as f64 / total as f64) as f32);
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => return Err(Error::code(crate::error::code::EIO)),
                }
            }
        });
        // Nobody tells it to stop, so what is not an error is the end.
        let _end = done.map_err(|e| Error::new(e.code, format!("Block job failed: {}", strerror(e.code))))?;
        progress.set(tool, 100.0);
        // The job has flushed the base, so nothing of this one is needed any more. One that cannot be emptied is left as it is.
        let emptied = match if drop { Ok(()) } else { top.empty() } {
            Err(e) if e.code != ENOTSUP => Err(Error::new(e.code, format!("Failed to empty {}: {}", file_name(&*top), strerror(e.code)))),
            _ => Ok(()),
        };
        Ok((base, emptied))
    })();
    progress.end(tool);
    // They close whatever happened, and what is said of that comes before the error.
    let mut closed = Ok(());
    for (node, whole) in done.iter().map(|(base, _)| (base, true)).chain([(&top, !matches!(done, Ok((_, Err(_)))))]) {
        if let Err(e) = finish(&**node) {
            if whole {
                tool.not_closed(&**node, &e);
            } else {
                // The original gives up an image that it could not empty, and only its file is left to close.
                tool.error(format_args!("Failed flush for '{}' during close: {}", file_name(&**node), strerror(e.code)));
            }
            closed = closed.and(Err(Error::invalid(format!("Error while closing the image: {}", strerror(e.code)))));
        }
    }
    tool.told(done.and_then(|(_, emptied)| emptied).and(closed))?;
    if !quiet {
        tool.say("Image committed.\n");
    }
    Ok(())
}
