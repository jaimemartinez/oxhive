// From: qemu-img.c
// Copyright (c) 2003-2008 Fabrice Bellard
//! `bench`: how fast many requests of the same size are answered.

use super::getopt::{Id, Long, Options};
use super::{HELP, IMAGE_OPTS, Run, SHARE, Tool};
use crate::Result;
use crate::error::strerror;
use crate::file::Cache;
use crate::open::Want;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::Instant;

/// More threads than this wait for each other and not for the drive.
const THREADS: u64 = 256;

const MOST: u64 = i32::MAX as u64;

/// A number for `what`.
fn whole(tool: &mut Tool, what: &str, text: &str, from: u64, to: u64) -> Run<u64> {
    match crate::options::number::whole(text) {
        Ok(n) if (from..=to).contains(&n) => Ok(n),
        _ => {
            tool.error(format_args!("Invalid {what} specified"));
            Err(1)
        }
    }
}

/// `count` requests, `depth` at once, all from this thread.
#[cfg(target_os = "linux")]
fn by_queue(queue: &crate::many::Queue, count: u64, depth: u64, write: bool, room: &dyn Fn() -> crate::aligned::Room, place: &dyn Fn(u64) -> u64) -> Result<()> {
    use crate::many::{Asked, Wait, What};
    let what = if write { What::Write { through: false } } else { What::Read };
    let mut list: Vec<Asked> = (0..depth).map(|number| Asked { number, what, at: place(number), memory: room() }).collect();
    let (mut next, mut left, mut ends) = (depth, count, Vec::new());
    while left > 0 {
        queue.submit(&mut list);
        queue.collect(&mut ends, Wait::One);
        for end in ends.drain(..) {
            end.done?;
            left -= 1;
            if next < count {
                list.push(Asked { number: next, what, at: place(next), memory: end.memory });
                next += 1;
            }
        }
    }
    Ok(())
}

pub fn run(tool: &mut Tool, words: Vec<String>) -> Run {
    const LONGS: &[Long] = &[
        HELP,
        Long { name: "flush-interval", value: true, id: Id::Name("flush-interval") },
        IMAGE_OPTS,
        Long { name: "pattern", value: true, id: Id::Name("pattern") },
        Long { name: "no-drain", value: false, id: Id::Name("no-drain") },
        SHARE,
    ];
    let mut want = Want { backing: true, data: true, ..Want::default() };
    let (mut count, mut depth, mut start, mut size, mut step, mut every) = (75000, 64, 0, 4096, 0, 0);
    let (mut pattern, mut by_options, mut write, mut through, mut drain) = (0, false, false, false, true);
    let mut options = Options::new(words, "hc:d:f:ni:o:qs:S:t:wU", LONGS);
    while let Some((id, value)) = tool.option(&mut options)? {
        match id {
            Id::Letter('c') => count = whole(tool, "request count", &value, 0, MOST)?,
            // With 0 none would ever be sent.
            Id::Letter('d') => depth = whole(tool, "queue depth", &value, 1, MOST)?,
            Id::Name("pattern") => pattern = whole(tool, "pattern byte", &value, 0, 255)? as u8,
            Id::Name("flush-interval") => every = whole(tool, "flush interval", &value, 0, MOST)?,
            Id::Letter('f') => want.format = Some(value),
            Id::Letter('i') => {
                if !["threads", "native", "io_uring"].contains(&&*value) {
                    tool.error(format_args!("Invalid aio option: {value}"));
                    return Err(1);
                }
            }
            Id::Letter('o') => start = tool.bytes("offset", &value, 0, i64::MAX as u64)?,
            Id::Letter('s') => size = tool.bytes("buffer size", &value, 0, MOST)?,
            Id::Letter('S') => step = tool.bytes("step_size", &value, 0, MOST)?,
            Id::Letter('t') => match Cache::parse(&value) {
                Some(cache) => {
                    want.access.cache = cache;
                    through = matches!(&*value, "writethrough" | "directsync");
                }
                None => {
                    tool.error("Invalid cache mode");
                    return Err(1);
                }
            },
            Id::Letter('w') => {
                want.access.write = true;
                write = true;
            }
            Id::Letter('U') => want.access.share = true,
            Id::Name("no-drain") => drain = false,
            Id::Name("image-opts") => by_options = true,
            // `-n` and `-q` change nothing here.
            _ => {}
        }
    }
    let name = tool.one_name(options)?;
    if !write && every != 0 {
        tool.error("--flush-interval is only available in write tests");
        return Err(1);
    }
    if every != 0 && every < depth {
        tool.error("Flush interval can't be smaller than depth");
        return Err(1);
    }
    let node = tool.open(by_options, &name, &want)?.node;
    let step = if step == 0 { size } else { step };
    let kind = if write { "write" } else { "read" };
    tool.say(format_args!(
        "Sending {count} {kind} requests, {size} bytes each, {depth} in parallel (starting at offset {start}, step size {step})\n"
    ));
    if every != 0 {
        tool.say(format_args!("Sending flush every {every} requests\n"));
    }
    tool.flush();

    let len = node.len();
    let place = |i: u64| match (i, len) {
        (0, _) => start,
        (_, 0) => 0,
        _ => ((u128::from(start) + u128::from(i) * u128::from(step)) % u128::from(len)) as u64,
    };
    let next = AtomicU64::new(0);
    let failed = AtomicBool::new(false);
    // Those until `end`, each thread one after the other.
    let work = |end: u64| -> Result<()> {
        let mut buf = vec![pattern; size as usize];
        while !failed.load(Relaxed) {
            let i = next.fetch_add(1, Relaxed);
            if i >= end {
                break;
            }
            let mut done = if write { node.write(place(i), &buf) } else { node.read(place(i), &mut buf) };
            if write && (through || (!drain && every != 0 && (i + 1).is_multiple_of(every))) {
                done = done.and_then(|()| node.flush());
            }
            if done.is_err() {
                failed.store(true, Relaxed);
                return done;
            }
        }
        Ok(())
    };
    // One thread for all, if that disk can. A flush in the middle needs an order among them that the threads keep.
    #[cfg(target_os = "linux")]
    let queue = if depth > 1 && every == 0 && !through { crate::many::Queue::new(&node, depth.min(1024) as usize) } else { None };
    let begun = Instant::now();
    let mut done = Ok(());
    let mut at = 0;
    #[cfg(target_os = "linux")]
    if let Some(queue) = &queue {
        done = by_queue(queue, count, depth.min(1024).min(count), write, &|| crate::aligned::Room::filled(size as usize, pattern), &place);
        at = count;
    }
    while at < count && done.is_ok() {
        // With a drain nothing of what comes after a flush is sent before it.
        let end = if every != 0 && drain { count.min(at + every) } else { count };
        next.store(at, Relaxed);
        done = std::thread::scope(|scope| {
            let all: Vec<_> = (0..depth.min(THREADS).min(end - at)).map(|_| scope.spawn(|| work(end))).collect();
            all.into_iter().map(|t| t.join().unwrap_or(Err(crate::Error::code(crate::error::code::EIO)))).fold(Ok(()), Result::and)
        });
        if every != 0 && drain && (end - at) == every {
            done = done.and_then(|()| node.flush());
        }
        at = end;
    }
    if let Err(e) = done {
        tool.error(format_args!("Failed request: {}", strerror(e.code)));
        return Err(1);
    }
    let took = begun.elapsed().as_secs_f64();
    tool.say(format_args!("Run completed in {took:.3} seconds.\n"));
    if write { tool.finish(Ok(()), &*node, "Error while closing the image") } else { Ok(()) }
}
