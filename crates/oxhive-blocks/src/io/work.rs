// Own
//! The transfers: each one is done, measured and turned into what has to be said of it. They run where they are called, also in the thread of a request
//! that nobody waits for.

use super::amount::{dump, report};
use super::command::{Discard, Read, Tell, What, Write};
use super::disk::Disk;
use super::memory::Buffer;
use crate::node::Zeros;
use crate::{Error, Result};
use std::io::Read as _;
use std::time::{Duration, Instant};

/// What is said of a transfer once it has ended.
#[derive(Default)]
pub struct Answer {
    text: String,
    /// What was read, and its place.
    dump: Option<(Buffer, u64)>,
    report: String,
    pub good: bool,
}

impl Answer {
    pub fn failed(what: &str, error: &Error) -> Self {
        Self { text: format!("{what} failed: {}\n", crate::error::strerror(error.code)), ..Self::default() }
    }

    fn new(word: &str, at: u64, len: u64, time: Duration, tell: Tell) -> Self {
        let report = if tell.quiet { String::new() } else { report(word, at, len, time, tell.compact) };
        Self { report, good: true, ..Self::default() }
    }

    pub fn say(mut self, out: &mut dyn std::io::Write) {
        let _ = out.write_all(self.text.as_bytes());
        if let Some((buffer, at)) = &mut self.dump {
            dump(buffer.bytes(), *at, out);
        }
        let _ = out.write_all(self.report.as_bytes());
    }
}

/// The name with which a failure of a read is told.
pub fn read_name(read: &Read) -> &'static str {
    if read.pieces { "readv" } else { "read" }
}

pub fn read(disk: &Disk, read: &Read, misaligned: bool, start: Instant) -> Answer {
    let mut buffer = Buffer::new(read.len as usize, misaligned);
    let done = if read.state { disk.node().read_state(read.at, buffer.bytes()) } else { disk.read(read.at, buffer.bytes()) };
    if let Err(e) = done {
        return Answer::failed(read_name(read), &e);
    }
    let mut answer = Answer::new("read", read.at, read.len, start.elapsed(), read.tell);
    if let Some(expect) = read.expect {
        let compared = &buffer.bytes()[expect.from as usize..(expect.from + expect.len) as usize];
        if !all_are(compared, expect.byte) {
            answer.text = format!("Pattern verification failed at offset {}, {} bytes\n", read.at + expect.from, expect.len);
            answer.good = false;
        }
    }
    if read.tell.dump && !read.tell.quiet {
        answer.dump = Some((buffer, read.at));
    }
    answer
}

/// In pieces that the processor compares at once.
fn all_are(bytes: &[u8], byte: u8) -> bool {
    let (pieces, rest) = bytes.as_chunks::<64>();
    pieces.iter().all(|p| *p == [byte; 64]) && rest.iter().all(|&b| b == byte)
}

/// The memory to write. None: zeros need none.
pub fn prepare(write: &Write, misaligned: bool) -> std::result::Result<Option<Buffer>, String> {
    let len = write.len as usize;
    Ok(match &write.what {
        What::Zeros { .. } => None,
        What::Byte(byte) => Some(Buffer::filled(len, misaligned, *byte)),
        What::File(name) => {
            let mut has = vec![];
            // More than what is written is not needed, but an empty file is told also when nothing is.
            let read = std::fs::File::open(name).and_then(|f| f.take(write.len.max(1)).read_to_end(&mut has));
            read.map_err(|e| format!("{name}: {}", Error::from(e)))?;
            if has.is_empty() {
                return Err(format!("{name}: file is empty"));
            }
            Some(Buffer::repeated(len, misaligned, &has))
        }
    })
}

/// `name` is the one with which a failure is told.
pub fn write(disk: &Disk, write: &Write, buffer: Option<Buffer>, name: &str, start: Instant) -> Answer {
    let done: Result<()> = match (&write.what, buffer) {
        (What::Zeros { unmap, fast }, _) => disk.zero(write.at, write.len, Zeros { unmap: *unmap, fast: *fast }, write.kept),
        (_, Some(mut buffer)) => {
            let bytes = &*buffer.bytes();
            if write.state {
                disk.write_state(write.at, bytes)
            } else if write.compressed {
                disk.write_compressed(write.at, bytes)
            } else {
                disk.write(write.at, bytes, write.kept)
            }
        }
        (_, None) => Ok(()),
    };
    match done {
        Ok(()) => Answer::new("wrote", write.at, write.len, start.elapsed(), write.tell),
        Err(e) => Answer::failed(name, &e),
    }
}

pub fn discard(disk: &Disk, discard: &Discard, sent: bool, start: Instant) -> Answer {
    let (name, word) = if sent { ("aio_discard", "discarded ") } else { ("discard", "discard") };
    match disk.discard(discard.at, discard.len) {
        Ok(()) => Answer::new(word, discard.at, discard.len, start.elapsed(), discard.tell),
        Err(e) => Answer::failed(name, &e),
    }
}
