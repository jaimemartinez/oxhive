//! Terminals in the containers, for the page. They end with whoever looks at them.

use crate::proto::{Piece, Result, busy, failed, missing};
use base64::{Engine, prelude::BASE64_STANDARD};
use rustix::event::{PollFd, PollFlags, poll};
use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
use rustix::termios::{Winsize, tcsetwinsize};
use rustix::time::Timespec;
use std::collections::HashMap;
use std::fs::File;
use std::io::{ErrorKind, Read, Write};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

const KEEP: usize = 512 << 10;
const MOST: usize = 64;
const MOST_EACH: usize = 6;
const WAIT: Duration = Duration::from_secs(20);
/// For the program inside to take what was typed. One that never reads must not keep whoever types waiting for ever.
const TYPING: Duration = Duration::from_secs(5);
/// Of those that read one terminal at once, how many may wait, and how many may type in it. A page is one of each.
/// The service answers a limited number of questions at once, and those of one terminal must not be all of them.
const AT_ONCE: usize = 2;
/// A page asks all the time: this long without it and nobody is there.
const ALONE: Duration = Duration::from_secs(90);

struct Said {
    /// How many bytes went before the first one kept.
    base: u64,
    data: Vec<u8>,
    ended: bool,
    asked: Instant,
}

struct Term {
    of: u32,
    tty: File,
    said: Mutex<Said>,
    more: Condvar,
    readers: AtomicUsize,
    writers: AtomicUsize,
}

/// One of those that may be at something at once.
struct Turn<'a>(&'a AtomicUsize);

impl<'a> Turn<'a> {
    fn take(all: &'a AtomicUsize) -> Option<Self> {
        let turn = Self(all);
        (all.fetch_add(1, Ordering::SeqCst) < AT_ONCE).then_some(turn)
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Until something can be read from it or written to it, or for that long.
fn ready(tty: &File, what: PollFlags, limit: Duration) {
    let time = Timespec { tv_sec: limit.as_secs() as i64, tv_nsec: limit.subsec_nanos().into() };
    let _ = poll(&mut [PollFd::new(tty, what)], Some(&time));
}

/// The side of the terminal that is of whoever looks at it. Nothing else that is handed over is taken for one.
pub fn is_terminal(tty: &File) -> bool {
    rustix::pty::ptsname(tty, vec![]).is_ok()
}

fn type_in(mut tty: &File, mut data: &[u8], limit: Duration) -> Result<()> {
    let until = Instant::now() + limit;
    while !data.is_empty() {
        match tty.write(data) {
            Ok(0) => return Err(missing("That terminal is closed")),
            Ok(n) => data = &data[n..],
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                if Instant::now() >= until {
                    return Err(busy("The program in that terminal does not read what is typed"));
                }
                ready(tty, PollFlags::OUT, Duration::from_millis(50));
            }
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

#[derive(Default)]
pub struct Terms(Mutex<HashMap<String, Arc<Term>>>);

fn size(tty: &File, rows: u16, cols: u16) -> Result<()> {
    let (rows, cols) = (rows.clamp(2, 500), cols.clamp(2, 1000));
    tcsetwinsize(tty, Winsize { ws_row: rows, ws_col: cols, ws_xpixel: 0, ws_ypixel: 0 }).map_err(|e| failed(e.to_string()))
}

impl Terms {
    pub fn room(&self, id: u32) -> Result<()> {
        let all = self.0.lock().unwrap();
        if all.len() >= MOST || all.values().filter(|t| t.of == id).count() >= MOST_EACH {
            return Err(busy("There are too many terminals open: close one of them"));
        }
        Ok(())
    }

    pub fn add(&self, of: u32, tty: File, rows: u16, cols: u16) -> Result<String> {
        if !is_terminal(&tty) {
            return Err(failed("what the runtime gave is not a terminal"));
        }
        size(&tty, rows, cols)?;
        // Nothing that the container does or stops doing with it may hold this service.
        fcntl_setfl(&tty, fcntl_getfl(&tty).map_err(|e| failed(e.to_string()))? | OFlags::NONBLOCK).map_err(|e| failed(e.to_string()))?;
        let mut name = [0; 16];
        File::open("/dev/urandom")?.read_exact(&mut name)?;
        let name = crate::unpack::hex(&name);
        let mut from = tty.try_clone()?;
        let t = Arc::new(Term { of, tty, said: Mutex::new(Said { base: 0, data: vec![], ended: false, asked: Instant::now() }), more: Condvar::new(), readers: AtomicUsize::new(0), writers: AtomicUsize::new(0) });
        self.0.lock().unwrap().insert(name.clone(), t.clone());
        std::thread::spawn(move || {
            let mut buf = vec![0; 32 << 10];
            loop {
                let n = match from.read(&mut buf) {
                    Ok(n) => n,
                    Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                    Err(e) if e.kind() == ErrorKind::WouldBlock => {
                        if t.said.lock().unwrap().ended {
                            return;
                        }
                        ready(&from, PollFlags::IN, Duration::from_secs(1));
                        continue;
                    }
                    Err(_) => 0,
                };
                let mut s = t.said.lock().unwrap();
                s.ended = s.ended || n == 0;
                s.data.extend(&buf[..n]);
                if s.data.len() > KEEP {
                    let gone = s.data.len() - KEEP / 2;
                    s.data.drain(..gone);
                    s.base += gone as u64;
                }
                let over = s.ended;
                drop(s);
                t.more.notify_all();
                if over {
                    return;
                }
            }
        });
        Ok(name)
    }

    fn get(&self, of: u32, name: &str) -> Result<Arc<Term>> {
        self.0.lock().unwrap().get(name).filter(|t| t.of == of).cloned().ok_or_else(|| missing("That terminal is closed"))
    }

    pub fn read(&self, of: u32, name: &str, at: u64) -> Result<Piece> {
        let t = self.get(of, name)?;
        let mut s = t.said.lock().unwrap();
        s.asked = Instant::now();
        let turn = Turn::take(&t.readers);
        let wait = if turn.is_some() { WAIT } else { Duration::ZERO };
        let mut s = t.more.wait_timeout_while(s, wait, |s| s.base + s.data.len() as u64 <= at && !s.ended).unwrap().0;
        s.asked = Instant::now();
        let end = s.base + s.data.len() as u64;
        let from = at.clamp(s.base, end);
        let piece = Piece { data: BASE64_STANDARD.encode(&s.data[(from - s.base) as usize..]), next: end, cut: at < s.base, ended: s.ended };
        let over = s.ended;
        drop(s);
        if over && from == end {
            self.0.lock().unwrap().remove(name);
        }
        Ok(piece)
    }

    pub fn write(&self, of: u32, name: &str, data: &str) -> Result<()> {
        let data = BASE64_STANDARD.decode(data).map_err(|_| crate::proto::refused("that is not base64"))?;
        let t = self.get(of, name)?;
        let _turn = Turn::take(&t.writers).ok_or_else(|| busy("The program in that terminal has not read yet what was typed before"))?;
        type_in(&t.tty, &data, TYPING)
    }

    pub fn size(&self, of: u32, name: &str, rows: u16, cols: u16) -> Result<()> {
        size(&self.get(of, name)?.tty, rows, cols)
    }

    fn end(&self, which: impl Fn(&Term) -> bool) {
        self.0.lock().unwrap().retain(|_, t| {
            let ends = which(t);
            if ends {
                // Its thread has the terminal open until this: whoever is in there is told to leave.
                let _ = rustix::termios::tcgetpgrp(&t.tty).map(|p| rustix::process::kill_process_group(p, rustix::process::Signal::HUP));
                t.said.lock().unwrap().ended = true;
                t.more.notify_all();
            }
            !ends
        });
    }

    pub fn close(&self, of: u32, name: &str) -> Result<()> {
        let t = self.get(of, name)?;
        self.end(|x| std::ptr::eq(x, &*t));
        Ok(())
    }

    pub fn close_all(&self, of: u32) {
        self.end(|t| t.of == of);
    }

    pub fn forget_lonely(&self) {
        self.end(|t| t.said.lock().unwrap().asked.elapsed() > ALONE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::Why;
    use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
    use rustix::termios::{OptionalActions, tcgetattr, tcgetwinsize, tcsetattr};

    /// The side of whoever looks, and that of the program.
    fn pair() -> (File, File) {
        let ours = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC).unwrap();
        grantpt(&ours).unwrap();
        unlockpt(&ours).unwrap();
        let name = ptsname(&ours, vec![]).unwrap().into_string().unwrap();
        let flags = OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC;
        let theirs = rustix::fs::open(name.as_str(), flags, rustix::fs::Mode::empty()).unwrap();
        // What is written goes as it is, both ways.
        let mut how = tcgetattr(&theirs).unwrap();
        how.make_raw();
        tcsetattr(&theirs, OptionalActions::Now, &how).unwrap();
        (ours.into(), theirs.into())
    }

    #[test]
    fn any_size_ends_within_what_a_screen_can_have() {
        let (ours, theirs) = pair();
        let terms = Terms::default();
        let name = terms.add(1, ours, u16::MAX, 0).unwrap();
        let now = || tcgetwinsize(&theirs).map(|w| (w.ws_row, w.ws_col, w.ws_xpixel, w.ws_ypixel)).unwrap();
        assert_eq!(now(), (500, 2, 0, 0));
        for (rows, cols, then) in [(0, 0, (2, 2)), (1, u16::MAX, (2, 1000)), (u16::MAX, u16::MAX, (500, 1000)), (40, 120, (40, 120))] {
            terms.size(1, &name, rows, cols).unwrap();
            assert_eq!(now(), (then.0, then.1, 0, 0), "{rows} x {cols}");
        }
        assert_eq!(terms.size(2, &name, 40, 80).unwrap_err().why, Why::Missing, "it is of another container");
    }

    #[test]
    fn it_carries_both_ways_and_any_place_can_be_asked_for() {
        let (ours, mut theirs) = pair();
        let terms = Terms::default();
        let name = terms.add(1, ours, 24, 80).unwrap();
        terms.write(1, &name, &BASE64_STANDARD.encode("typed")).unwrap();
        let mut got = [0; 5];
        theirs.read_exact(&mut got).unwrap();
        assert_eq!(&got, b"typed");
        theirs.write_all(b"said").unwrap();
        let p = terms.read(1, &name, 0).unwrap();
        assert_eq!((p.data, p.next, p.cut, p.ended), (BASE64_STANDARD.encode("said"), 4, false, false));
        // One that is further than anything said waits until there is an end, and gives nothing.
        drop(theirs);
        let p = terms.read(1, &name, u64::MAX).unwrap();
        assert_eq!((p.data.as_str(), p.next, p.ended), ("", 4, true));
        assert_eq!(terms.write(1, &name, "not base64!").unwrap_err().why, Why::Refused);
    }

    #[test]
    fn a_program_that_never_reads_does_not_hold_whoever_types() {
        let (ours, theirs) = pair();
        let terms = Arc::new(Terms::default());
        let name = terms.add(1, ours, 24, 80).unwrap();
        let much = BASE64_STANDARD.encode(vec![b'a'; 180 << 10]);
        let (done, end) = std::sync::mpsc::channel();
        let all: Vec<_> = (0..4).map(|_| (terms.clone(), name.clone(), much.clone(), done.clone())).collect();
        for (terms, name, much, done) in all {
            std::thread::spawn(move || done.send(terms.write(1, &name, &much)).unwrap());
        }
        for _ in 0..4 {
            let r = end.recv_timeout(TYPING * 3).expect("somebody still waits");
            assert_eq!(r.unwrap_err().why, Why::Busy);
        }
        // It still reads what the program says.
        (&theirs).write_all(b"here").unwrap();
        assert_eq!(terms.read(1, &name, 0).unwrap().next, 4);
    }

    #[test]
    fn only_some_wait_at_the_same_terminal() {
        let (ours, theirs) = pair();
        let terms = Arc::new(Terms::default());
        let name = terms.add(1, ours, 24, 80).unwrap();
        let waiting: Vec<_> = (0..AT_ONCE).map(|_| (terms.clone(), name.clone())).map(|(t, n)| std::thread::spawn(move || t.read(1, &n, 0).unwrap().next)).collect();
        let t = terms.get(1, &name).unwrap();
        while t.readers.load(Ordering::SeqCst) < AT_ONCE {
            std::thread::sleep(Duration::from_millis(10));
        }
        let since = Instant::now();
        assert_eq!(terms.read(1, &name, 0).unwrap().next, 0);
        assert!(since.elapsed() < WAIT / 2, "it waited too");
        (&theirs).write_all(b"x").unwrap();
        assert!(waiting.into_iter().all(|w| w.join().unwrap() == 1));
    }

    #[test]
    fn only_a_terminal_is_taken_for_one() {
        let (ours, theirs) = pair();
        let terms = Terms::default();
        assert!(is_terminal(&ours) && !is_terminal(&theirs));
        for other in [theirs, File::open("/dev/null").unwrap(), File::open("/proc/self/exe").unwrap(), std::os::fd::OwnedFd::from(std::io::pipe().unwrap().0).into()] {
            assert!(terms.add(1, other, 24, 80).is_err());
        }
        assert!(terms.0.lock().unwrap().is_empty());
    }

    #[test]
    fn one_that_nobody_uses_is_closed_without_telling_anybody_else() {
        let (ours, _theirs) = pair();
        let terms = Terms::default();
        let name = terms.add(1, ours, 24, 80).unwrap();
        // No program has it as its own: nobody can be told, and least of all this process.
        assert!(rustix::termios::tcgetpgrp(&terms.get(1, &name).unwrap().tty).is_err());
        terms.close(1, &name).unwrap();
        assert_eq!(terms.close(1, &name).unwrap_err().why, Why::Missing);
    }
}
