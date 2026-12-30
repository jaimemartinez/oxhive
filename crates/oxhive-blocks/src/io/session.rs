// Own
//! Does the commands, one after another, over the disk that is open.

use super::amount::amount;
use super::command::{Change, Command, Opening, Refusal, words};
use super::disk::{Disk, Keep, LARGEST, access};
use super::out::Say;
use super::queue::{PATIENCE, Queue};
use super::table::{COMMANDS, Entry, find};
use super::work::{self, Answer};
use crate::debug::Debug;
use crate::error::code::{ENOMEDIUM, ENOTSUP};
use crate::file::Cache;
use crate::node::{Node, Preallocation};
use crate::options::{Flat, Opts};
use crate::{Error, Result};
use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Who opens the disks.
pub trait Drives {
    /// What has to be known although it is opened goes to `warn`.
    fn open(&self, how: &Opening, image_opts: bool, warn: &mut dyn FnMut(&str)) -> Result<Disk>;
}

struct Open {
    disk: Arc<Disk>,
    how: Opening,
}

/// What ended in the queue.
enum Ended {
    /// Of a request that nobody waits for.
    Sent(Answer),
    /// The one that is waited for, which keeps its answer apart.
    Awaited,
}

pub struct Session<'a> {
    pub say: Say<'a>,
    drives: &'a dyn Drives,
    image_opts: bool,
    misaligned: bool,
    open: Option<Open>,
    /// What the stops of `break` say, from the threads of the requests.
    stops: Arc<Mutex<Vec<String>>>,
    queue: Queue<Ended>,
    pub failed: bool,
    pub over: bool,
}

/// It went well or not. What had to be said has been said.
type Did = std::result::Result<(), Refusal>;

fn said(text: impl Into<String>) -> Refusal {
    Refusal::Said(text.into())
}

/// It has failed, and there is nothing more to say.
fn silent() -> Refusal {
    Refusal::Said(String::new())
}

impl<'a> Session<'a> {
    pub fn new(say: Say<'a>, drives: &'a dyn Drives, image_opts: bool, misaligned: bool) -> Self {
        Self { say, drives, image_opts, misaligned, open: None, stops: Arc::default(), queue: Queue::default(), failed: false, over: false }
    }

    /// Does what a line says.
    pub fn line(&mut self, line: &str) {
        let words = words(line);
        let Some((name, arguments)) = words.split_first() else { return };
        let Some(entry) = find(name) else {
            self.say.plain(&format!("command \"{name}\" not found"));
            self.failed = true;
            return;
        };
        if let Err(refusal) = self.command(entry, name, arguments) {
            self.failed = true;
            match refusal {
                Refusal::Said(text) if text.is_empty() => {}
                Refusal::Said(text) => self.say.line(&text),
                Refusal::Plain(text) => self.say.plain(&text),
                Refusal::Error(text) => self.say.error(&text),
                Refusal::Use(wrong) => {
                    if let Some(wrong) = wrong {
                        self.say.plain(&format!("{name}: {wrong}"));
                    }
                    self.say.line(&entry.usage());
                }
            }
        }
    }

    fn command(&mut self, entry: &Entry, name: &str, arguments: &[&str]) -> Did {
        if entry.needs_disk && self.open.is_none() {
            return Err(Refusal::Plain("no file open, try 'help open'".into()));
        }
        entry.count(name, arguments.len())?;
        if entry.writes && let Some(open) = &self.open {
            open.disk.may_write().map_err(|e| Refusal::Error(e.to_string()))?;
        }
        let command = (entry.read)(entry, arguments)?;
        self.apply(command)
    }

    fn disk(&self) -> std::result::Result<Arc<Disk>, Refusal> {
        self.open.as_ref().map(|o| o.disk.clone()).ok_or_else(silent)
    }

    fn apply(&mut self, command: Command) -> Did {
        match command {
            Command::Abort => std::process::abort(),
            Command::Quit => self.over = true,
            Command::Help(name) => self.help(name)?,
            Command::Signal(number) => {
                self.say.out.let_out();
                raise(number);
            }
            Command::Sleep(milliseconds) => {
                let until = Instant::now().checked_add(Duration::from_millis(milliseconds));
                self.sleep(until);
            }
            Command::Open(how) => {
                if self.open.is_some() {
                    // The lists are read all the same.
                    for list in &how.options {
                        let read = Opts::parse(list, None).map_err(|e| Refusal::Error(e.to_string()))?;
                        read.warnings.iter().for_each(|w| self.say.error(&format!("warning: {w}")));
                    }
                    return Err(Refusal::Error("file open already, try 'help close'".into()));
                }
                if self.image_opts && !how.options.is_empty() {
                    return Err(said("--image-opts and 'open -o' are mutually exclusive"));
                }
                if !self.open(how) {
                    return Err(silent());
                }
            }
            Command::Close => self.close(),
            Command::Reopen(change) => self.reopen(change)?,
            Command::Settle => self.settle(),
            Command::Inject(what) => self.say.line(&format!("injecting invalid {what} request")),
            Command::Read(read) => {
                let (disk, misaligned) = (self.disk()?, self.misaligned);
                self.wait_for(move || work::read(&disk, &read, misaligned, Instant::now()))?;
            }
            Command::Write(write) => {
                let disk = self.disk()?;
                let buffer = work::prepare(&write, self.misaligned).map_err(Refusal::Plain)?;
                self.wait_for(move || work::write(&disk, &write, buffer, if write.pieces { "writev" } else { "write" }, Instant::now()))?;
            }
            Command::Discard(discard) => {
                let disk = self.disk()?;
                self.wait_for(move || work::discard(&disk, &discard, false, Instant::now()))?;
            }
            Command::SendRead(read) => {
                let (disk, misaligned, start) = (self.disk()?, self.misaligned, Instant::now());
                let name = work::read_name(&read);
                self.send(name, read.at, read.len, &disk.clone(), move || work::read(&disk, &read, misaligned, start));
            }
            Command::SendWrite(write) => {
                let (disk, start) = (self.disk()?, Instant::now());
                let buffer = work::prepare(&write, self.misaligned).map_err(Refusal::Plain)?;
                self.send("aio_write", write.at, write.len, &disk.clone(), move || work::write(&disk, &write, buffer, "aio_write", start));
            }
            Command::SendDiscard(discard) => {
                let (disk, start) = (self.disk()?, Instant::now());
                self.send("aio_discard", discard.at, discard.len, &disk.clone(), move || work::discard(&disk, &discard, true, start));
            }
            // Its failure is only known by the status of the program.
            Command::Flush => self.disk()?.flush().map_err(|_| silent())?,
            Command::Truncate { len, preallocation } => self.truncate(len, preallocation)?,
            Command::Length => {
                let len = self.disk()?.node().len();
                self.say.line(&amount(len as f64));
            }
            Command::Info => self.info()?,
            Command::Allocated { at, len } => self.allocated(at, len)?,
            Command::Map => self.map()?,
            Command::Break { event, tag } => self.debug(|d| d.stop_at(&event, &tag)).map_err(|e| said(format!("Could not set breakpoint: {e}")))?,
            Command::Resume(tag) => self.debug(|d| d.resume(&tag)).map_err(|e| said(format!("Could not resume request: {e}")))?,
            Command::RemoveBreak(tag) => self.debug(|d| d.remove_stop(&tag)).map_err(|e| said(format!("Could not remove breakpoint {tag}: {e}")))?,
            Command::WaitBreak(tag) => self.wait_break(&tag)?,
            Command::ZoneReport { at, .. } => self.disk()?.zones(at.min(self.disk()?.node().len()), 0).map_err(|e| said(format!("zone report failed: {e}")))?,
            Command::Zone { what, at, len } => self.disk()?.zones(at, len).map_err(|e| said(format!("zone {} failed: {e}", what.name())))?,
            Command::ZoneAppend { at, len, .. } => {
                let failed = |e: Error| said(format!("zone append failed: {e}"));
                self.disk()?.zones(at, len).map_err(failed)?;
            }
        }
        Ok(())
    }

    fn help(&mut self, name: Option<String>) -> Did {
        let Some(name) = name else {
            for entry in COMMANDS {
                self.say.line(&entry.usage());
            }
            self.say.line("\nUse 'help commandname' for extended help.");
            return Ok(());
        };
        let entry = find(&name).ok_or_else(|| said(format!("command {name} not found")))?;
        self.say.line(&entry.usage());
        if !entry.more.is_empty() {
            self.say.line(&format!("\n{}\n", entry.more));
        }
        Ok(())
    }

    /// Opens it and says why not.
    pub fn open(&mut self, how: Opening) -> bool {
        let say = &mut self.say;
        match self.drives.open(&how, self.image_opts, &mut |line| say.error(&format!("warning: {line}"))) {
            Ok(disk) => {
                if let Some(debug) = disk.node().debug() {
                    let stops = self.stops.clone();
                    debug.tell(Box::new(move |line| stops.lock().unwrap_or_else(|e| e.into_inner()).push(line.to_string())));
                }
                self.open = Some(Open { disk: Arc::new(disk), how });
                true
            }
            Err(e) => {
                match &how.name {
                    _ if e.message() == super::files::CONFLICT => self.say.error(super::files::CONFLICT),
                    Some(name) if !self.image_opts => self.say.error(&format!("can't open device {name}: {e}")),
                    _ => self.say.error(&format!("can't open: {e}")),
                }
                if !e.hint.is_empty() {
                    self.say.plain(e.hint.trim_end_matches('\n'));
                }
                false
            }
        }
    }

    /// Finishes what is pending and closes the image, if there is one.
    pub fn close(&mut self) {
        self.settle();
        let Some(open) = self.open.take() else { return };
        if let Err(e) = open.disk.close() {
            // Of a damaged image it was said when it was found, and that it is not used any more.
            if e.code != ENOMEDIUM {
                for line in crate::open::not_closed(&**open.disk.node(), &e, false) {
                    self.say.error(&line);
                }
            }
            self.failed = true;
        }
    }

    fn reopen(&mut self, change: Change) -> Did {
        self.settle();
        let Some(open) = &mut self.open else { return Err(silent()) };
        let mut how = open.how.clone();
        let mut options = Flat::new();
        for text in &change.options {
            let read = Opts::parse(text, None).map_err(refused)?;
            for warning in &read.warnings {
                self.say.error(&format!("warning: {warning}"));
            }
            options.over(Flat::from(&read));
        }
        if change.write.is_some() && options.has("read-only") {
            return Err(Refusal::Error("Cannot set both -r/-w and 'read-only'".into()));
        }
        if change.cache.is_some() && ["cache.direct", "cache.no-flush", "cache.writeback"].iter().any(|k| options.has(k)) {
            return Err(Refusal::Error("Cannot set both -c and the cache options".into()));
        }
        change_how(&mut how, options, &**open.disk.node()).map_err(refused)?;
        how.cache = change.cache.unwrap_or(how.cache);
        how.read_only = change.write.map_or(how.read_only, |write| !write);
        if how.copy_on_read && how.read_only && !open.how.read_only {
            return Err(Refusal::Error("Can't set node '#block1' to r/o with copy-on-read enabled".into()));
        }
        if open.how != how {
            open.disk.node().reopen(access(&how)).map_err(refused)?;
            open.disk = Arc::new(Disk::new(open.disk.node().clone(), Keep::of(&how)));
            open.how = how;
        }
        Ok(())
    }

    fn tell(&mut self, answer: Answer) {
        self.heard();
        answer.say(&mut self.say.out);
    }

    /// What a stop said: from any thread, and told by this one.
    fn heard(&mut self) {
        let heard = std::mem::take(&mut *self.stops.lock().unwrap_or_else(|e| e.into_inner()));
        for line in heard {
            self.say.line(&line);
        }
    }

    fn debug(&mut self, what: impl FnOnce(&Debug) -> Result<()>) -> Result<()> {
        let disk = self.open.as_ref().map(|o| o.disk.clone());
        let done = disk.as_ref().and_then(|d| d.node().debug()).map_or(Err(Error::code(ENOTSUP)), what);
        self.heard();
        done
    }

    /// Where nothing can be stopped, or nothing is, it never ends but by a signal.
    fn wait_break(&mut self, tag: &str) -> Did {
        let disk = self.disk()?;
        while !disk.node().debug().is_some_and(|d| d.is_stopped(tag)) {
            self.sleep(Some(Instant::now() + Duration::from_millis(1)));
        }
        self.heard();
        Ok(())
    }

    /// Says what of what was sent has already ended.
    pub fn attend(&mut self) {
        self.queue.attend();
        self.heard();
        while let Some(ended) = self.queue.ended() {
            if let Ended::Sent(answer) = ended {
                self.tell(answer);
            }
        }
    }

    pub fn busy(&self) -> bool {
        self.queue.busy()
    }

    fn settle(&mut self) {
        while let Some(ended) = self.queue.wait(None) {
            if let Ended::Sent(answer) = ended {
                self.tell(answer);
            }
        }
    }

    fn sleep(&mut self, until: Option<Instant>) {
        loop {
            while let Some(ended) = self.queue.wait(until) {
                if let Ended::Sent(answer) = ended {
                    self.tell(answer);
                }
            }
            let left = until.map_or(Duration::from_secs(3600), |u| u.saturating_duration_since(Instant::now()));
            if left.is_zero() {
                return;
            }
            std::thread::sleep(if self.queue.busy() { left.min(PATIENCE) } else { left });
        }
    }

    fn send(&mut self, name: &str, at: u64, len: u64, disk: &Disk, work: impl FnOnce() -> Answer + Send + 'static) {
        match disk.inside(at, len) {
            Ok(()) => self.queue.send(|| Ended::Sent(work())),
            Err(e) => self.queue.finish(Ended::Sent(Answer::failed(name, &e))),
        }
    }

    /// Does it and says what came out. With requests under way it takes its turn behind them, and they are told as they end.
    fn wait_for(&mut self, work: impl FnOnce() -> Answer + Send + 'static) -> Did {
        let answer = if self.queue.busy() {
            let place = Arc::new(Mutex::new(None));
            let there = place.clone();
            self.queue.send(move || {
                let answer = work();
                *there.lock().unwrap_or_else(|e| e.into_inner()) = Some(answer);
                Ended::Awaited
            });
            while let Some(Ended::Sent(answer)) = self.queue.wait(None) {
                self.tell(answer);
            }
            place.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_default()
        } else {
            work()
        };
        let good = answer.good;
        self.tell(answer);
        if good { Ok(()) } else { Err(silent()) }
    }

    fn truncate(&mut self, len: u64, preallocation: Preallocation) -> Did {
        if len > LARGEST {
            return Err(Refusal::Error(format!("offset({len}) exceeds maximum({LARGEST})")));
        }
        self.disk()?.resize(len, preallocation).map_err(|e| Refusal::Error(e.to_string()))
    }

    fn info(&mut self) -> Did {
        let disk = self.disk()?;
        let node = disk.node();
        let name = node.format();
        self.say.line(&format!("format name: {name}"));
        // Those that are a file and a format at once say both.
        if ["file", "host_device", "host_cdrom", "nbd", "null-co", "null-aio", "blkdebug", "preallocate"].contains(&name) {
            self.say.line(&format!("format name: {name}"));
        }
        // It has nothing more to say of itself, nor has what is above it.
        if node.qcow2().is_none() && node.file().protocol().starts_with("null") {
            return Err(Refusal::Said(String::new()));
        }
        self.say.line(&format!("cluster size: {}", amount(node.cluster_size().unwrap_or(0) as f64)));
        self.say.line(&format!("vm state offset: {}", amount(node.state_at().unwrap_or(0) as f64)));
        if let Some((_, data)) = crate::img::info::specific(&**node).map_err(|e| said(e.to_string()))? {
            let _ = self.say.out.write_all(crate::img::info::specific_text(&data, 0).as_bytes());
        }
        Ok(())
    }

    fn allocated(&mut self, at: u64, len: u64) -> Did {
        let disk = self.disk()?;
        let end = at.saturating_add(len).min(disk.node().len());
        let (mut place, mut sum) = (at, 0);
        while place < end {
            let (len, here) = disk.stretch(place, end).map_err(|e| said(format!("is_allocated failed: {e}")))?;
            if len == 0 {
                break;
            }
            sum += if here { len } else { 0 };
            place += len;
        }
        self.say.line(&format!("{sum}/{} bytes allocated at offset {}", end.saturating_sub(at), amount(at as f64)));
        Ok(())
    }

    fn map(&mut self) -> Did {
        let disk = self.disk()?;
        let (mut at, end) = (0, disk.node().len());
        while at < end {
            let (len, here) = disk.stretch(at, end).map_err(|e| Refusal::Error(format!("Failed to get allocation status: {e}")))?;
            if len == 0 {
                return Err(Refusal::Error("Unexpected end of image".into()));
            }
            let word = if here { "    allocated" } else { "not allocated" };
            self.say.line(&format!("{} ({len:#x}) bytes {word} at offset {} ({at:#x})", amount(len as f64), amount(at as f64)));
            at += len;
        }
        Ok(())
    }
}

/// An error with the lines that it has for a person.
fn refused(e: Error) -> Refusal {
    Refusal::Error(format!("{e}\n{}", e.hint).trim_end().to_string())
}

/// What `reopen -o` says. Only what does not change what is read can be changed.
fn change_how(how: &mut Opening, mut options: Flat, node: &dyn Node) -> Result<()> {
    if let Some(read_only) = options.switch("read-only")? {
        if read_only && !how.read_only {
            return Err(Error::invalid("Read-only block node '#block1' cannot support read-write users"));
        }
        how.read_only = read_only;
    }
    let direct = options.switch("cache.direct")?.unwrap_or(how.cache.direct());
    let never = options.switch("cache.no-flush")?.unwrap_or(how.cache == Cache::Unsafe);
    // That each write waits is of whoever writes, and not of the disk: `-c` changes it.
    if options.switch("cache.writeback")? == Some(false) {
        return Err(Error::invalid("Cannot change the option 'cache.writeback'"));
    }
    how.cache = match (never, direct, how.cache.through()) {
        (true, false, _) => Cache::Unsafe,
        (_, true, true) => Cache::Directsync,
        (_, true, false) => Cache::None,
        (_, false, true) => Cache::Writethrough,
        _ => Cache::Writeback,
    };
    if options.has("driver") && options.text("driver")?.as_deref() != Some(node.format()) {
        return Err(Error::invalid("Cannot change the option 'driver'"));
    }
    // It is only of how a file is opened, and that has been done.
    options.switch("auto-read-only")?;
    match options.text("discard")?.as_deref() {
        None => {}
        Some("unmap" | "on") => how.unmap = true,
        Some("ignore" | "off") => how.unmap = false,
        Some(_) => return Err(Error::invalid("Invalid discard option")),
    }
    // LATER(detect-zeroes): finding the zeros in what is written. Without it the image only takes more room.
    match options.text("detect-zeroes")?.as_deref() {
        None | Some("off" | "on") => {}
        Some("unmap") if how.unmap => {}
        Some("unmap") => return Err(Error::invalid("setting detect-zeroes to unmap is not allowed without setting discard operation to unmap")),
        Some(other) => return Err(Error::invalid(format!("invalid parameter value: {other}"))),
    }
    // Of an image that is not encrypted there is nothing to open with a secret.
    if node.qcow2().is_some_and(|q| q.header().crypt_method == 0)
        && let Some(format) = options.group("encrypt").text("format")?
    {
        return Err(Error::invalid(format!("No encryption in image header, but options specified format '{format}'")));
    }
    node.change(&mut options)?;
    let mut opened = Flat::new();
    for text in &how.options {
        opened.over(Flat::from(&Opts::parse(text, None)?));
    }
    // What it says already is no change.
    let left: Vec<String> = options.iter().filter(|(key, value)| !opened.iter().any(|(k, v)| k == *key && v == *value)).map(|(key, _)| key.to_string()).collect();
    for key in left {
        if key == "backing" {
            let name = options.text("backing")?.unwrap_or_default();
            return Err(Error::invalid(format!("Cannot find device='' nor node-name='{name}'")));
        }
        // Of what is below, the name is the one that it has there.
        let nothing = key.starts_with("backing.") && node.backing().is_none();
        let (below, own) = match key.rsplit_once('.').filter(|_| !nothing) {
            Some((below, own)) if below.split('.').all(|k| k == "file" || k == "backing") => (below, own),
            _ => ("", key.as_str()),
        };
        let is = match below {
            "file" => Some("file"),
            "backing" => node.backing().map(|b| b.format()),
            _ => None,
        };
        if own != "driver" || is.is_none() || options.text(&key)?.as_deref() != is {
            return Err(Error::invalid(format!("Cannot change the option '{own}'")));
        }
    }
    Ok(())
}

/// Sends that signal to this thread, so that it has come before this returns. What it does is of the system.
#[cfg(unix)]
fn raise(number: i32) {
    // The original uses this one for itself, so there it does nothing.
    if number == libc::SIGUSR1 {
        return;
    }
    // SAFETY: it takes a number and touches no memory. A number that is no signal is only an error.
    unsafe { libc::raise(number) };
}

#[cfg(not(unix))]
fn raise(number: i32) {
    if number != 0 {
        std::process::exit(128 + number);
    }
}
