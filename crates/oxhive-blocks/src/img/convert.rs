// From: qemu-img.c
// Copyright (c) 2003-2008 Fabrice Bellard
//! `convert`: copies what a guest reads of one or several disks to another one, which may be of another format.
//!
//! Several threads read at once. They write in the order of the disk, unless `-W` says that it does not matter, so that the image is the same each time.

use super::disk::Disk;
use super::getopt::{Id, Long, Options};
use super::progress::Progress;
use super::sparse::{SECTOR, is_zero, worth};
use super::{HELP, IMAGE_OPTS, OBJECT, Run, SHARE, Tool, chain, create};
use crate::aligned::{PAGE, Room};
use crate::error::code::ENOMEDIUM;
use crate::error::strerror;
use crate::file::Access;
use crate::node::{Node, Zeros};
use crate::open::{Want, not_closed};
use crate::options::create::Set;
use crate::qcow2::bitmaps::Change;
use crate::qcow2::image::pack;
use crate::{Error, Result};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Sectors that are read at once.
const PIECE: u64 = (2 << 20) / SECTOR as u64;
/// And at most.
const MOST: u64 = (16 << 20) / SECTOR as u64;
const THREADS: u64 = 16;
/// What one request may have.
const REQUEST: u64 = i32::MAX as u64 / SECTOR as u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Data,
    Zero,
    /// Left as it is in the target, so that what is behind it is read.
    Behind,
}

/// `None`: it does not get smaller.
type Packed = Option<Vec<u8>>;

struct Source {
    node: Arc<dyn Node>,
    sectors: u64,
    /// A stretch does not end in the middle of so many.
    alignment: u64,
}

struct Work {
    sources: Vec<Source>,
    total: u64,
    target: Disk,
    /// Whether what is not written reads as zeros.
    zeros: bool,
    compressed: bool,
    backing: bool,
    /// How many sectors has what is behind the target, if it is known.
    backing_sectors: Option<u64>,
    in_order: bool,
    salvage: bool,
    quiet: bool,
    /// 0: everything is written.
    least: usize,
    alignment: usize,
    cluster: u64,
    piece: u64,
    /// Bytes in a second. 0: as fast as it can.
    rate: u64,
}

/// What is read next, and what is known of it.
struct Walk {
    at: u64,
    kind: Kind,
    /// Up to where that is so.
    until: u64,
}

struct State {
    walk: Walk,
    /// The place of the next write, when they go in order.
    written: u64,
    failed: bool,
    /// How much of the data was given out, each time that some was.
    done: Vec<u64>,
    said: Vec<String>,
    running: usize,
    /// How many were begun.
    threads: usize,
    /// When the next write may be done.
    free: Option<Instant>,
    /// Who waits for the turn of a write, by its first sector.
    waiting: Vec<(u64, usize)>,
    pace: Pace,
}

/// Sectors of a cluster of any usual image.
const WHOLE: u64 = 128;
/// How many stretches are done in one turn, at most.
const TOGETHER: usize = 256;

/// What is done with a stretch.
#[derive(Clone, Copy)]
enum What {
    Data,
    /// They are written, because it was asked for.
    Zeros,
    Nothing(Kind),
}

/// How long a piece takes to be read and to be written. Only one is written at a time, so more threads than what is read meanwhile would only wait, and each
/// one has memory that the processor has to go and look for.
#[derive(Default)]
struct Pace {
    read: Duration,
    written: Duration,
}

impl Pace {
    fn add(&mut self, read: Duration, written: Duration) {
        // The last ones say more than the first.
        self.read = self.read * 7 / 8 + read;
        self.written = self.written * 7 / 8 + written;
    }

    /// The one that writes, and those that read what it writes after it.
    fn threads(&self) -> usize {
        let each = self.read.as_secs_f64() / self.written.as_secs_f64().max(1e-9);
        // A little slower is not worth one more.
        1 + (each * 0.8).ceil().clamp(1.0, 1000.0) as usize
    }
}

/// Each one is woken only by what it waits for. With one for all, everybody would wake up at each piece to go back to sleep.
struct Bells {
    turns: Vec<Condvar>,
    /// For whoever tells how far the work is.
    news: Condvar,
    /// Each piece is told, and not only from time to time.
    each: bool,
}

impl Bells {
    fn all(&self) {
        self.turns.iter().for_each(Condvar::notify_one);
        self.news.notify_one();
    }
}

/// Without a person who looks at it, how often it is seen whether somebody asked how far the work is.
const LOOK: Duration = Duration::from_millis(200);

impl Work {
    fn source(&self, sector: u64) -> (&Source, u64) {
        let mut from = 0;
        for s in &self.sources {
            if sector - from < s.sectors {
                return (s, from);
            }
            from += s.sectors;
        }
        unreachable!("it is before the end of all of them")
    }

    /// How many sectors from there are of one kind, and may be done at once: of data, about as many as `room`.
    fn next(&self, walk: &mut Walk, room: u64, say: &mut dyn FnMut(String)) -> Result<u64> {
        let at = walk.at;
        let mut n = (self.total - at).min(REQUEST);
        let mut beyond = false;
        match self.backing_sectors {
            Some(end) if at >= end => beyond = true,
            Some(end) => n = n.min(end - at),
            None => {}
        }
        if walk.until <= at {
            let (source, from) = self.source(at);
            let base = if self.backing { source.node.backing() } else { None };
            let offset = (at - from) * SECTOR as u64;
            let (status, len) = loop {
                match self.status(source, base.as_ref(), offset, n * SECTOR as u64) {
                    Ok(found) => break found,
                    Err(e) if !self.salvage => {
                        say(format!("error while reading block status at offset {offset}: {}", strerror(e.code)));
                        return Err(e);
                    }
                    Err(e) if n == 1 => {
                        if !self.quiet {
                            say(format!("warning: error while reading block status at offset {offset}: {}", strerror(e.code)));
                        }
                        // The data may still be read.
                        break (Kind::Data, SECTOR as u64);
                    }
                    Err(_) => n = n.div_ceil(4),
                }
            };
            n = len.div_ceil(SECTOR as u64);
            let tail = (at - from + n) % source.alignment;
            if n > tail {
                n -= tail;
            }
            walk.kind = if status == Kind::Zero && beyond { Kind::Behind } else { status };
            walk.until = at + n;
        }
        n = n.min(walk.until - at);
        if walk.kind == Kind::Data && n > room {
            // Whole clusters, or the last one would be written by two.
            let end = (at + room) / WHOLE * WHOLE;
            n = if end > at { end - at } else { room };
        }
        if self.compressed {
            // Only whole clusters can be compressed.
            if n < self.cluster {
                n = self.cluster.min(self.total - at);
                walk.kind = Kind::Data;
            } else {
                n -= n % self.cluster;
            }
        }
        Ok(n)
    }

    fn status(&self, source: &Source, base: Option<&Arc<dyn Node>>, at: u64, len: u64) -> Result<(Kind, u64)> {
        let (s, _) = chain::above(&source.node, base, at, len)?;
        let kind = if s.zero {
            Kind::Zero
        } else if s.data || !self.backing {
            Kind::Data
        } else {
            Kind::Behind
        };
        Ok((kind, s.len))
    }

    /// Of a whole number of sectors, which may be of several sources.
    fn read(&self, from: u64, buf: &mut [u8], say: &mut dyn FnMut(String)) -> Result<()> {
        let total = buf.len() / SECTOR;
        let (mut done, mut one_by_one) = (0, 0);
        while done < total {
            let sector = from + done as u64;
            let (source, begins) = self.source(sector);
            let offset = (sector - begins) * SECTOR as u64;
            let mut n = (total - done).min(usize::try_from(source.sectors - (sector - begins)).unwrap_or(usize::MAX));
            if one_by_one > done {
                n = 1;
            }
            let into = &mut buf[done * SECTOR..(done + n) * SECTOR];
            if let Err(e) = source.node.read(offset, into) {
                if !self.salvage {
                    return Err(e);
                }
                if n > 1 {
                    one_by_one = done + n;
                    continue;
                }
                if !self.quiet {
                    say(format!("warning: error while reading offset {offset}: {}", strerror(e.code)));
                }
                into.fill(0);
            }
            done += n;
        }
        Ok(())
    }

    /// Compresses a cluster out of the lock and out of the turn, which is what takes the time. `None`: it is written as whoever opens it does.
    fn pack(&self, buf: &[u8]) -> Result<Option<Packed>> {
        let ours = |i: &crate::qcow2::Image| !i.header().has_data_file() && i.header().compression == 0;
        if !self.compressed || (self.least != 0 && is_zero(buf)) || !self.target.node.qcow2().is_some_and(ours) {
            return Ok(None);
        }
        let cluster = self.cluster as usize * SECTOR;
        if buf.len() == cluster {
            return pack(buf).map(Some);
        }
        let mut whole = buf.to_vec();
        whole.resize(cluster, 0);
        pack(&whole).map(Some)
    }

    fn write(&self, mut sector: u64, mut count: u64, mut buf: &[u8], kind: Kind, packed: Option<Packed>) -> Result<()> {
        if let (Some(packed), Some(image)) = (packed, self.target.node.qcow2()) {
            let at = sector * SECTOR as u64;
            match packed {
                Some(p) => image.write_packed(at, &p)?,
                None => image.write(at, buf)?,
            }
            return if self.target.through { image.flush() } else { Ok(()) };
        }
        while count > 0 {
            let mut n = count;
            let mut data = false;
            if kind == Kind::Data {
                // `-S 0` wants all of it written.
                data = self.least == 0;
                if !data && self.compressed {
                    data = !is_zero(buf);
                } else if !data {
                    let (has, sectors) = worth(buf, self.least, sector, self.alignment);
                    (data, n) = (has, sectors as u64);
                }
            }
            let at = sector * SECTOR as u64;
            let bytes = n * SECTOR as u64;
            if data {
                let now = &buf[..bytes as usize];
                if self.compressed { self.target.node.write_compressed(at, now)? } else { self.target.write(at, now)? }
            } else if kind != Kind::Behind && !self.zeros {
                self.target.node.zero(at, bytes, Zeros { unmap: true, fast: false })?;
            }
            if kind == Kind::Data {
                buf = &buf[bytes as usize..];
            }
            sector += n;
            count -= n;
        }
        Ok(())
    }

    /// Until there is no more, or something fails.
    fn copy(&self, me: usize, state: &Mutex<State>, bells: &Bells) {
        let lock = || state.lock().unwrap_or_else(|e| e.into_inner());
        let mut buf = Room::default();
        let mut runs = Vec::new();
        loop {
            let mut s = lock();
            if s.failed || s.walk.at >= self.total {
                break;
            }
            // Small ones that come one after another are done together: to pass the turn takes time too.
            runs.clear();
            let first = s.walk.at;
            let mut data = 0;
            while s.walk.at < self.total && data < self.piece && runs.len() < TOGETHER {
                let State { walk, said, .. } = &mut *s;
                let Ok(mut n) = self.next(walk, self.piece - data, &mut |text| said.push(text)) else {
                    s.failed = true;
                    break;
                };
                let (sector, kind) = (s.walk.at, s.walk.kind);
                let what = match kind {
                    Kind::Zero if self.least == 0 => {
                        n = n.min(self.piece - data);
                        What::Zeros
                    }
                    Kind::Data => What::Data,
                    kind => What::Nothing(kind),
                };
                s.walk.at += n;
                if !matches!(what, What::Nothing(_)) {
                    s.done.push(n);
                    data += n;
                }
                runs.push((sector, n, what));
                // What cannot be read is told in the order in which it is found.
                if self.compressed || self.salvage {
                    break;
                }
            }
            if s.failed {
                bells.all();
                break;
            }
            let last = s.walk.at;
            if data > 0 && bells.each {
                bells.news.notify_one();
            }
            drop(s);

            let began = Instant::now();
            let mut warnings = Vec::new();
            let mut done = Ok(());
            let mut packed = Ok(None);
            let bytes = data as usize * SECTOR;
            // The first read in new memory also waits for the system to give it, page by page: it says nothing of the next ones.
            let new = buf.len() < bytes;
            if new {
                buf = Room::new(bytes, PAGE);
            }
            let mut rest = &mut buf[..bytes];
            for &(sector, n, what) in &runs {
                if matches!(what, What::Nothing(_)) {
                    continue;
                }
                let (into, after) = rest.split_at_mut(n as usize * SECTOR);
                rest = after;
                if matches!(what, What::Zeros) {
                    into.fill(0);
                } else if let Err(e) = self.read(sector, into, &mut |text| warnings.push(text)) {
                    done = Err((sector, e));
                    break;
                }
                if self.compressed {
                    packed = self.pack(into);
                }
            }
            let read = began.elapsed();
            let mut s = lock();
            if !warnings.is_empty() {
                s.said.append(&mut warnings);
                bells.news.notify_one();
            }
            if let Err((sector, e)) = done {
                s.said.push(format!("error while reading at byte {}: {}", sector * SECTOR as u64, strerror(e.code)));
                s.failed = true;
                bells.all();
            }
            if self.in_order && s.written != first && !s.failed {
                s.waiting.push((first, me));
                while s.written != first && !s.failed {
                    s = bells.turns[me].wait(s).unwrap_or_else(|e| e.into_inner());
                }
                s.waiting.retain(|w| w.1 != me);
            }
            if s.failed {
                break;
            }
            let began = Instant::now();
            let wait = self.wait(&mut s, bytes as u64);
            drop(s);
            std::thread::sleep(wait);

            let mut rest = &buf[..bytes];
            let mut done = Ok(());
            for &(sector, n, what) in &runs {
                let (data, kind) = match what {
                    What::Nothing(kind) => (&[][..], kind),
                    _ => {
                        let (now, after) = rest.split_at(n as usize * SECTOR);
                        rest = after;
                        (now, Kind::Data)
                    }
                };
                // Of compressed ones there is only one.
                let packed = std::mem::replace(&mut packed, Ok(None));
                done = packed.and_then(|p| self.write(sector, n, data, kind, p)).map_err(|e| (sector, e));
                if done.is_err() {
                    break;
                }
            }
            let mut s = lock();
            if let Err((sector, e)) = done {
                s.said.push(format!("error while writing at byte {}: {}", sector * SECTOR as u64, strerror(e.code)));
                s.failed = true;
                bells.all();
                break;
            }
            s.written = last;
            if data > 0 && !new {
                s.pace.add(read, began.elapsed());
                if s.pace.threads() > s.threads && s.threads < bells.turns.len() && s.walk.at < self.total {
                    bells.news.notify_one();
                }
            }
            let next = s.waiting.iter().find(|w| w.0 == s.written).map(|w| w.1);
            drop(s);
            if let Some(next) = next {
                bells.turns[next].notify_one();
            }
        }
        lock().running -= 1;
        bells.news.notify_one();
    }

    /// How long a write has to wait, not to go over the rate.
    fn wait(&self, s: &mut State, bytes: u64) -> Duration {
        if self.rate == 0 || bytes == 0 {
            return Duration::ZERO;
        }
        let now = Instant::now();
        let from = s.free.filter(|t| *t > now).unwrap_or(now);
        s.free = from.checked_add(Duration::from_secs_f64(bytes as f64 / self.rate as f64));
        from - now
    }

    fn run(&self, tool: &mut Tool, progress: &mut Progress, threads: u64) -> Run {
        let mut walk = Walk { at: 0, kind: Kind::Data, until: 0 };
        let mut data = 0;
        while walk.at < self.total {
            let mut said = Vec::new();
            let n = self.next(&mut walk, self.piece, &mut |text| said.push(text));
            said.iter().for_each(|text| tool.error(text));
            let n = n.map_err(|_| 1)?;
            if walk.kind == Kind::Data || (self.least == 0 && walk.kind == Kind::Zero) {
                data += n;
            }
            walk.at += n;
        }
        let threads = threads.min(data.div_ceil(self.piece)).max(1) as usize;
        // To compress takes much longer than to write, and out of order there may be several writing: then all of them are of use from the beginning.
        let first = if self.in_order && !self.compressed { threads.min(2) } else { threads };
        let state = Mutex::new(State {
            walk: Walk { at: 0, kind: Kind::Data, until: 0 },
            written: 0,
            failed: false,
            done: Vec::new(),
            said: Vec::new(),
            running: first,
            threads: first,
            free: None,
            waiting: Vec::new(),
            pace: Pace::default(),
        });
        let bells = Bells { turns: (0..threads).map(|_| Condvar::new()).collect(), news: Condvar::new(), each: progress.shown() };
        let mut done = 0;
        std::thread::scope(|scope| {
            let begin = |me| {
                let (state, bells) = (&state, &bells);
                scope.spawn(move || self.copy(me, state, bells));
            };
            (0..first).for_each(begin);
            let mut s: MutexGuard<State> = state.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                // One at a time, so that the next pieces say whether it was enough. Without any left at work there is nothing to do.
                if s.running > 0 && s.threads < threads && s.pace.threads() > s.threads && s.walk.at < self.total && !s.failed {
                    begin(s.threads);
                    s.threads += 1;
                    s.running += 1;
                    s.pace = Pace::default();
                }
                let (parts, said) = (std::mem::take(&mut s.done), std::mem::take(&mut s.said));
                let last = s.running == 0;
                if parts.is_empty() && said.is_empty() && !last {
                    s = if bells.each { bells.news.wait(s).unwrap_or_else(|e| e.into_inner()) } else { bells.news.wait_timeout(s, LOOK).unwrap_or_else(|e| e.into_inner()).0 };
                    continue;
                }
                drop(s);
                for n in parts {
                    done += n;
                    progress.set(tool, (100.0 * done as f64 / data as f64) as f32);
                }
                said.iter().for_each(|text| tool.error(text));
                s = state.lock().unwrap_or_else(|e| e.into_inner());
                if last {
                    break s.failed;
                }
            }
        })
        .then_some(())
        .map_or(Ok(()), |()| Err(1))
    }
}

#[derive(Default)]
struct Asked {
    format: Option<String>,
    out_format: Option<String>,
    backing: Option<String>,
    backing_format: Option<String>,
    given: Vec<String>,
    snapshot: Option<String>,
    cache: Option<String>,
    source_cache: Option<String>,
    /// In sectors.
    least: Option<usize>,
    threads: Option<u64>,
    rate: u64,
    compressed: bool,
    offload: bool,
    shown: bool,
    quiet: bool,
    there: bool,
    any_order: bool,
    share: bool,
    by_options: bool,
    target_by_options: bool,
    salvage: bool,
    is_zero: bool,
    bitmaps: bool,
    skip_broken: bool,
}

const LONGS: &[Long] = &[
    HELP,
    OBJECT,
    IMAGE_OPTS,
    SHARE,
    Long { name: "target-image-opts", value: false, id: Id::Name("target-image-opts") },
    Long { name: "salvage", value: false, id: Id::Name("salvage") },
    Long { name: "target-is-zero", value: false, id: Id::Name("target-is-zero") },
    Long { name: "bitmaps", value: false, id: Id::Name("bitmaps") },
    Long { name: "skip-broken-bitmaps", value: false, id: Id::Name("skip-broken-bitmaps") },
];

fn read(tool: &mut Tool, options: &mut Options) -> Run<Asked> {
    let mut a = Asked::default();
    while let Some((id, value)) = tool.option(options)? {
        match id {
            Id::Letter('f') => a.format = Some(value),
            Id::Letter('O') => a.out_format = Some(value),
            Id::Letter('B') => a.backing = Some(value),
            Id::Letter('C') => a.offload = true,
            Id::Letter('c') => a.compressed = true,
            Id::Letter('F') => a.backing_format = Some(value),
            Id::Letter('o') => {
                a.given.push(value);
                tool.joined(&a.given)?;
            }
            Id::Letter('l') => a.snapshot = Some(which_snapshot(tool, value)?),
            Id::Letter('S') => {
                let n = tool.bytes("buffer size for sparse output", &value, 0, i64::MAX as u64)?;
                if !n.is_multiple_of(SECTOR as u64) || n / SECTOR as u64 > MOST {
                    tool.error(format_args!(
                        "Invalid buffer size for sparse output specified. Valid sizes are multiples of {SECTOR} up to {}. Select 0 to disable sparse \
                         detection (fully allocates output).",
                        MOST * SECTOR as u64
                    ));
                    return Err(1);
                }
                a.least = Some((n / SECTOR as u64) as usize);
            }
            Id::Letter('p') => a.shown = true,
            Id::Letter('t') => a.cache = Some(value),
            Id::Letter('T') => a.source_cache = Some(value),
            Id::Letter('q') => a.quiet = true,
            Id::Letter('n') => a.there = true,
            Id::Letter('m') => match crate::options::number::whole(&value) {
                Ok(n) if (1..=THREADS).contains(&n) => a.threads = Some(n),
                _ => {
                    tool.error(format_args!("Invalid number of coroutines. Allowed number of coroutines is between 1 and {THREADS}"));
                    return Err(1);
                }
            },
            Id::Letter('W') => a.any_order = true,
            Id::Letter('U') => a.share = true,
            Id::Letter('r') => a.rate = tool.bytes("rate limit", &value, 0, i64::MAX as u64)?,
            Id::Name("object") => tool.object(&value, 1)?,
            Id::Name("image-opts") => a.by_options = true,
            Id::Name("target-image-opts") => a.target_by_options = true,
            Id::Name("salvage") => a.salvage = true,
            Id::Name("target-is-zero") => a.is_zero = true,
            Id::Name("bitmaps") => a.bitmaps = true,
            _ => a.skip_broken = true,
        }
    }
    Ok(a)
}

pub fn run(tool: &mut Tool, words: Vec<String>) -> Run {
    let mut options = Options::new(words, "hf:O:B:CcF:o:l:S:pt:T:qnm:WUr:", LONGS);
    let mut a = read(tool, &mut options)?;
    if a.out_format.is_none() && !a.target_by_options {
        a.out_format = Some("raw".to_string());
    }
    let wrong = [
        (a.skip_broken && !a.bitmaps, "Use of --skip-broken-bitmaps requires --bitmaps"),
        (a.compressed && a.offload, "Cannot enable copy offloading when -c is used"),
        (a.least.is_some() && a.offload, "Cannot enable copy offloading when -S is used"),
        (a.offload && a.salvage, "Cannot use copy offloading in salvaging mode"),
        (a.target_by_options && !a.there, "--target-image-opts requires use of -n flag"),
        (a.there && !a.given.is_empty(), "-o has no effect when skipping image creation"),
        (a.is_zero && !a.there, "--target-is-zero requires use of -n flag"),
    ];
    if let Some((_, text)) = wrong.into_iter().find(|w| w.0) {
        tool.error(text);
        return Err(1);
    }
    let mut names = options.others();
    let target = if names.len() > 1 { names.pop() } else { None };
    let given = tool.joined(&a.given)?;
    if given.as_deref().is_some_and(crate::options::opts::wants_help) {
        let format = a.out_format.unwrap_or_default();
        return create::print_help(tool, &format, target.as_deref());
    }
    let Some(target) = target else {
        tool.error("Must specify image file name");
        return Err(1);
    };
    let cache = a.source_cache.clone().unwrap_or("writeback".into());
    let cache = tool.cache(&cache, "source cache")?;
    let mut progress = Progress::new(a.shown && !a.quiet, 1.0);
    progress.set(tool, 0.0);
    let done = convert(tool, &mut progress, &a, given.as_deref(), &names, &target, cache);
    if done.is_ok() {
        progress.set(tool, 100.0);
    }
    progress.end(tool);
    done
}

/// Tells it, and ends the order.
fn stop<T>(tool: &mut Tool, text: impl std::fmt::Display) -> Run<T> {
    tool.error(text);
    Err(1)
}

fn fails<T>(tool: &mut Tool, before: &str, done: Result<T>) -> Run<T> {
    done.map_err(|e| {
        tool.fault(before, &e);
        1
    })
}

fn convert(tool: &mut Tool, progress: &mut Progress, a: &Asked, given: Option<&str>, names: &[String], target: &str, cache: crate::file::Cache) -> Run {
    let mut sources = Vec::with_capacity(names.len());
    let mut total = 0u64;
    for name in names {
        let access = Access { share: a.share, still: true, cache, ..Access::default() };
        let want = Want { format: a.format.clone(), access, backing: true, data: true, ..Want::default() };
        let node = tool.open(a.by_options, name, &want)?.node;
        let sectors = node.len().div_ceil(SECTOR as u64);
        let alignment = (node.cluster_size().unwrap_or(0) / SECTOR as u64).max(1);
        total = match total.checked_add(sectors) {
            Some(t) if t <= i64::MAX as u64 / SECTOR as u64 => t,
            _ => return stop(tool, format_args!("Could not get size of {name}: {}", strerror(crate::error::code::EFBIG))),
        };
        sources.push(Source { node, sectors, alignment });
    }
    if let Some(name) = &a.snapshot {
        if sources.len() > 1 && !name.starts_with("snapshot.") {
            return stop(tool, "No support for concatenating multiple snapshot");
        }
        let loaded = snapshot(&*sources[0].node, name);
        fails(tool, "Failed to load snapshot: ", loaded)?;
        let sectors = sources[0].node.len().div_ceil(SECTOR as u64);
        // It keeps the size that was asked first: one of another size would not fit in what was counted.
        if sectors != sources[0].sectors {
            total = total - sources[0].sectors + sectors;
            sources[0].sectors = sectors;
        }
    }

    let out_format = a.out_format.as_deref().unwrap_or_default();
    let format = create::Format::find(out_format);
    let mut set = Set::default();
    if !a.there {
        let format = tool.told(create::Format::wanted(out_format, Some(target)))?;
        let options = format.options(target);
        set = fails(tool, "", options)?;
        let read = given.map_or(Ok(()), |g| set.parse(g)).and_then(|()| set.set("size", &(total * SECTOR as u64).to_string()));
        fails(tool, "", read)?;
        let read = create::behind(format, &mut set, a.backing.as_deref(), a.backing_format.as_deref());
        fails(tool, "", read)?;
    }
    let named = if a.there { None } else { set.text("backing_file").map(String::from) };
    let backing = named.is_some() || a.backing.is_some();
    if a.is_zero && backing {
        return stop(tool, "Cannot use --target-is-zero when the destination image has a backing file");
    }
    if sources.len() > 1 && backing {
        return stop(tool, "Having a backing file for the target makes no sense when concatenating multiple input images");
    }
    if named.is_some() && set.text("backing_fmt").is_none() {
        return stop(tool, "Use of backing file requires explicit backing format");
    }
    const NO_COMPRESSION: &str = "Compression not supported for this file format";
    if a.compressed && !a.there {
        if format != Some(create::Format::Qcow2) {
            return stop(tool, NO_COMPRESSION);
        }
        if set.switch("encryption") == Some(true) || set.given("encrypt.format") {
            return stop(tool, "Compression and encryption not supported at the same time");
        }
        if set.text("preallocation").is_some_and(|p| p != "off") {
            return stop(tool, "Compression and preallocation not supported at the same time");
        }
    }
    if a.bitmaps {
        if sources.len() > 1 {
            return stop(tool, "Copying bitmaps only possible with single source");
        }
        check_bitmaps(tool, &*sources[0].node, a.skip_broken)?;
    }
    if let (false, Some(format)) = (a.there, format) {
        let made = create::make(format, target, &set);
        fails(tool, &format!("{target}: error while converting {out_format}: "), made)?;
    }

    let least = a.least.unwrap_or(8);
    let cache = tool.cache(a.cache.as_deref().unwrap_or("unsafe"), "cache")?;
    let access = Access { write: true, resize: cache.direct(), cache, unmap: least != 0, ..Access::default() };
    let want = Want { format: a.out_format.clone(), access, backing: true, data: true, secret: create::secret(&set), ..Want::default() };
    let target = tool.open(a.target_by_options, target, &want)?;
    let node = target.node.clone();
    if a.bitmaps && node.qcow2().is_none_or(|q| q.header().version < 3) {
        return stop(tool, format_args!("Format driver '{}' does not support bitmaps", node.format()));
    }
    if a.compressed && node.qcow2().is_none() {
        return stop(tool, NO_COMPRESSION);
    }
    if a.there && node.len().div_ceil(SECTOR as u64) < total {
        return stop(tool, "output file is smaller than input file");
    }
    let cluster = node.cluster_size().unwrap_or(0) / SECTOR as u64;
    let mut piece = PIECE;
    if a.compressed {
        if cluster == 0 || cluster > piece {
            return stop(tool, "invalid cluster size");
        }
        piece = cluster;
    }
    let backing_sectors = if backing && !a.there { node.backing().map(|b| b.len().div_ceil(SECTOR as u64)) } else { None };
    let work = Work {
        sources,
        total,
        zeros: a.is_zero || (!a.there && least != 0 && !backing && create::reads_as_zeros(&*node, &set)),
        target,
        compressed: a.compressed,
        backing,
        backing_sectors,
        in_order: !a.any_order,
        salvage: a.salvage,
        quiet: a.quiet,
        least,
        // The power of two below it.
        alignment: if least == 0 { 1 } else { 1 << least.ilog2() },
        cluster,
        piece,
        rate: a.rate,
    };
    let mut done = work.run(tool, progress, a.threads.unwrap_or(8));
    if a.bitmaps && done.is_ok() {
        done = copy_bitmaps(tool, &*work.sources[0].node, &*node, a.skip_broken);
    }
    // Also after a failure: what was copied may be worth something, and whether it is kept has to be known.
    if let Err(e) = node.flush()
        && (done.is_ok() || e.code != ENOMEDIUM)
    {
        tool.error(format_args!("Failed to flush target image: {}", strerror(e.code)));
        done = Err(1);
    }
    if let Err(e) = node.close() {
        for line in not_closed(&*node, &e, true) {
            tool.error(line);
        }
        done = Err(1);
    }
    done
}

/// That of `-l`, if it is well written. It is looked at when it is read, before what is wrong in the rest.
pub(super) fn which_snapshot(tool: &mut Tool, which: String) -> Run<String> {
    if which.starts_with("snapshot.") {
        let read = tool.told(crate::options::Opts::parse(&which, None))?;
        for warning in &read.warnings {
            tool.warn(warning);
        }
        if let Some((name, _)) = read.all.iter().find(|(name, _)| !["snapshot.id", "snapshot.name", "id"].contains(&&**name)) {
            tool.error(format_args!("Invalid parameter '{name}'"));
            tool.error(format_args!("Failed in parsing snapshot param '{which}'"));
            return Err(1);
        }
    }
    Ok(which)
}

/// `ID_OR_NAME`, or `snapshot.id=ID,snapshot.name=NAME`.
pub(super) fn snapshot(node: &dyn Node, which: &str) -> Result<()> {
    let Some(image) = node.qcow2() else {
        return Err(Error::invalid(format!("Block format '{}' used by device '' does not support temporarily loading internal snapshots", node.format())));
    };
    let missing = || Error::new(crate::error::code::ENOENT, "Can't find snapshot");
    let all = image.snapshots();
    let found = if which.starts_with("snapshot.") {
        let read = crate::options::Opts::parse(which, None)?;
        let (id, name) = (read.get("snapshot.id"), read.get("snapshot.name"));
        all.iter().find(|s| (id.is_some() || name.is_some()) && id.is_none_or(|i| i == s.id) && name.is_none_or(|n| n == s.name))
    } else {
        all.iter().find(|s| s.id == which).or_else(|| all.iter().find(|s| s.name == which))
    };
    image.snapshot_open(&found.ok_or_else(missing)?.id)
}

fn copy_bitmaps(tool: &mut Tool, from: &dyn Node, to: &dyn Node, skip_broken: bool) -> Run {
    let (Some(from), Some(to)) = (from.qcow2(), to.qcow2()) else { return stop(tool, "Source lacks bitmap support") };
    let all = from.bitmaps();
    for b in fails(tool, "", all)? {
        if b.in_use && skip_broken {
            tool.warn(format_args!("Skipping inconsistent bitmap '{}'", b.name));
            continue;
        }
        let made = to.bitmap_change(&b.name, &Change::Add { granularity: Some(b.granularity) });
        fails(tool, &format!("Failed to create bitmap {}: ", b.name), made)?;
        let done = to.bitmap_merge(&b.name, from, &b.name).and_then(|()| if b.auto { Ok(()) } else { to.bitmap_change(&b.name, &Change::Disable) });
        if let Err(e) = done {
            tool.fault(format_args!("Failed to populate bitmap {}: ", b.name), &e);
            // One that is half done would be believed.
            if let Err(e) = to.bitmap_change(&b.name, &Change::Remove) {
                tool.fault("", &e);
            }
            return Err(1);
        }
    }
    Ok(())
}

fn check_bitmaps(tool: &mut Tool, node: &dyn Node, skip_broken: bool) -> Run {
    let Some(image) = node.qcow2().filter(|q| q.header().version >= 3) else { return stop(tool, "Source lacks bitmap support") };
    let bitmaps = image.bitmaps();
    let bitmaps = fails(tool, "", bitmaps)?;
    match bitmaps.iter().find(|b| b.in_use && !skip_broken) {
        None => Ok(()),
        Some(b) => {
            tool.error(format_args!("Cannot copy inconsistent bitmap '{}'", b.name));
            let _ = writeln!(tool.err, "Try --skip-broken-bitmaps, or use 'qemu-img bitmap --remove' to delete it");
            Err(1)
        }
    }
}
