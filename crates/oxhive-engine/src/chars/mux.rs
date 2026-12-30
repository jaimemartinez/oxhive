// Spec: docs/engine-specs/command-line.md
// From: chardev/char-mux.c
//
// QEMU System Emulator
//
// Copyright (c) 2003-2008 Fabrice Bellard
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
//! One terminal for several: what is written there goes to one of them, and Ctrl+A and a letter say which.
use super::{Body, Char, Line, Quit, Source, Way, lock};
use std::io::{self, Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// How many may have the same one.
const MOST: usize = 4;
/// The key that has a letter after it (`-echr`).
pub static KEY: AtomicU8 = AtomicU8::new(1);

/// One of those that have it. Between them there is a pair of sockets, so that each one sees a line of its own.
struct Front {
    char: Arc<Char>,
    ours: Arc<OwnedFd>,
    /// It is for a person: nothing of it is shown before it is looked at for the first time.
    person: bool,
    shown: bool,
}
#[derive(Default)]
struct Now {
    all: Vec<Front>,
    focus: usize,
    begun: bool,
}
#[derive(Default)]
struct Times {
    /// When they began to be written.
    since: Option<Instant>,
    /// The next letter begins a line.
    first: bool,
}

pub struct Mux {
    base: Arc<Char>,
    now: Mutex<Now>,
    /// Whoever has it writes.
    out: Mutex<Times>,
}

impl Mux {
    pub fn new(base: Arc<Char>) -> Arc<Mux> {
        Arc::new(Mux { base, now: Mutex::default(), out: Mutex::default() })
    }
    pub fn is_busy(&self) -> bool {
        !lock(&self.now).all.is_empty()
    }

    /// One more has it, and then the terminal is of that one. A person who gives orders only has it first if nobody else is there.
    pub fn attach(self: &Arc<Self>, id: &str, person: bool) -> Result<Arc<Char>, String> {
        let mut now = lock(&self.now);
        if now.all.len() == MOST {
            return Err(format!("too many uses of multiplexed chardev '{id}' (maximum is {MOST})"));
        }
        let (ours, theirs) = UnixStream::pair().map_err(|e| super::plain(&e))?;
        let body = Body::Lines { now: Mutex::new(Some(Line::socket(theirs.into()))), source: Source::None };
        let char = Arc::new(Char { id: id.into(), name: "mux".into(), body, log: None, busy: AtomicBool::new(true), device: Mutex::new(None), telnet: false, _also: None });
        now.all.push(Front { char: char.clone(), ours: Arc::new(ours.into()), person, shown: false });
        if !person {
            now.focus = now.all.len() - 1;
        }
        self.show(&mut now);
        Ok(char)
    }
    /// Once all those of the command line are there.
    pub fn begin(self: &Arc<Self>, end: Quit) {
        {
            let mut now = lock(&self.now);
            if std::mem::replace(&mut now.begun, true) {
                return;
            }
            self.show(&mut now);
        }
        let me = self.clone();
        std::thread::spawn(move || me.base.each(|from, _| me.hear(from, &end)));
    }
    /// What those that may be seen say goes out from now on.
    fn show(self: &Arc<Self>, now: &mut Now) {
        let (begun, focus) = (now.begun, now.focus);
        for (n, f) in now.all.iter_mut().enumerate() {
            if begun && !f.shown && (!f.person || n == focus) {
                f.shown = true;
                let (me, mut from) = (self.clone(), Way::plain(Some(f.ours.clone())));
                std::thread::spawn(move || {
                    let mut bytes = [0; 4096];
                    while let Ok(n @ 1..) = from.read(&mut bytes) {
                        me.say(&bytes[..n]);
                    }
                });
            }
        }
    }

    fn say(&self, bytes: &[u8]) {
        let mut out = lock(&self.out);
        let Some(since) = out.since else { return self.base.put(bytes) };
        let mut all = Vec::with_capacity(bytes.len() + 16);
        for &b in bytes {
            if std::mem::replace(&mut out.first, b == b'\n') {
                let t = since.elapsed();
                let s = t.as_secs();
                let _ = write!(all, "[{:02}:{:02}:{:02}.{:03}] ", s / 3600, s / 60 % 60, s % 60, t.subsec_millis());
            }
            all.push(b);
        }
        self.base.put(&all);
    }

    /// Whom the terminal is of.
    fn focused(&self) -> Option<(Arc<Char>, Arc<OwnedFd>)> {
        let now = lock(&self.now);
        now.all.get(now.focus).map(|f| (f.char.clone(), f.ours.clone()))
    }
    /// What is written there, until it closes.
    fn hear(self: &Arc<Self>, mut from: Way, end: &Quit) {
        let mut bytes = [0; 256];
        let mut pressed = false;
        loop {
            let got = from.read(&mut bytes);
            if std::mem::take(&mut from.broke) {
                self.send_break();
            }
            let n = match got {
                Ok(0) => return,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => return,
            };
            let key = KEY.load(SeqCst);
            let mut left = Vec::with_capacity(n);
            for &b in &bytes[..n] {
                match (std::mem::take(&mut pressed), b == key) {
                    (false, true) => pressed = true,
                    // Twice, it is the key itself.
                    (true, true) | (false, false) => left.push(b),
                    (true, false) => {
                        // Those before are of whoever had it.
                        self.give(&mut left);
                        self.asked(b, end);
                    }
                }
            }
            self.give(&mut left);
        }
    }
    fn give(&self, bytes: &mut Vec<u8>) {
        if !bytes.is_empty() && let Some((_, to)) = self.focused() {
            // It waits when nobody takes them.
            let _ = Way::plain(Some(to)).write_all(bytes);
        }
        bytes.clear();
    }
    pub fn send_break(&self) {
        if let Some((char, _)) = self.focused() {
            char.send_break();
        }
    }
    fn asked(self: &Arc<Self>, letter: u8, end: &Quit) {
        match letter {
            b'c' => {
                let mut now = lock(&self.now);
                now.focus = (now.focus + 1) % now.all.len().max(1);
                self.show(&mut now);
            }
            b'b' => self.send_break(),
            b'x' => {
                self.say(b"\r\nThe machine ends here\r\n");
                end();
            }
            b't' => {
                let mut out = lock(&self.out);
                *out = Times { since: if out.since.is_none() { Some(Instant::now()) } else { None }, first: false };
            }
            b'h' | b'?' => {
                let key = match KEY.load(SeqCst) {
                    k @ 1..=26 => format!("Ctrl+{}", char::from(k + 64)),
                    k => format!("The key {k}"),
                };
                let all = [("c", "goes to the next one that has this terminal"), ("b", "sends a break"), ("t", "writes the time before each line, or not"), ("x", "ends the machine"), ("h", "writes this")];
                let lines: String = all.iter().map(|(l, what)| format!("{l}  {what}\r\n")).collect();
                self.say(format!("\r\n{key}, and then:\r\n{lines}Twice, it is sent as it is\r\n").as_bytes());
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chars::{Chars, short};
    use std::sync::atomic::AtomicUsize;
    use std::time::Duration;

    /// Reads until all of that has come.
    fn comes(from: &mut UnixStream, wanted: &str) -> String {
        from.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        let (mut all, mut b) = (Vec::new(), [0; 64]);
        while !String::from_utf8_lossy(&all).contains(wanted) {
            let n = from.read(&mut b).unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&all)));
            assert!(n > 0, "closed: {}", String::from_utf8_lossy(&all));
            all.extend(&b[..n]);
        }
        String::from_utf8(all).unwrap()
    }
    /// Says all that comes to one with its name before it, as `a<x>`.
    fn echo(c: Arc<Char>, name: char) {
        std::thread::spawn(move || {
            c.each(|mut from, mut to| {
                let mut b = [0; 64];
                while let Ok(n @ 1..) = from.read(&mut b) {
                    let _ = b[..n].iter().try_for_each(|b| write!(to, "{name}<{b}>"));
                }
            })
        });
    }

    #[test]
    fn one_terminal_is_of_several() {
        let at = tempfile::tempdir().unwrap();
        let path = at.path().join("s");
        let all = Chars::default();
        let mut v = short(&format!("unix:{},server=on,wait=off", path.display())).unwrap();
        v.0.push(("mux".into(), "on".into()));
        let c = all.open("m", &v).unwrap();
        assert!(all.open("m", &v).is_err() && all.get("m-base").unwrap().of_user(false).is_err() && c.said() == "mux");
        // The monitor is there first, and the terminal is of the other one.
        let monitor = c.of_user(true).unwrap();
        {
            // Nobody sees this before it is looked at.
            let Body::Lines { now, .. } = &monitor.body else { unreachable!() };
            let line = lock(now).clone().unwrap();
            Way::plain(Some(line.to)).write_all(b"(hello)").unwrap();
        }
        echo(monitor, 'm');
        echo(c.of_user(false).unwrap(), 's');
        let ends = Arc::new(AtomicUsize::new(0));
        let n = ends.clone();
        all.begin(Arc::new(move || {
            n.fetch_add(1, SeqCst);
        }));
        let mut s = UnixStream::connect(&path).unwrap();
        s.write_all(b"1").unwrap();
        assert_eq!(comes(&mut s, "s<49>"), "s<49>");
        // In one piece: some for one, the key and its letter, and the rest for the other.
        s.write_all(b"2\x01c3").unwrap();
        let seen = comes(&mut s, "m<51>");
        assert!(seen.contains("(hello)"), "{seen}");
        // The key twice is the key, also when the second one comes later.
        s.write_all(b"\x01").unwrap();
        std::thread::sleep(Duration::from_millis(50));
        s.write_all(b"\x01").unwrap();
        comes(&mut s, "m<1>");
        s.write_all(b"\x01h").unwrap();
        comes(&mut s, "Twice, it is sent as it is");
        s.write_all(b"\x01c4").unwrap();
        comes(&mut s, "s<52>");
        s.write_all(b"\x01x").unwrap();
        comes(&mut s, "The machine ends here");
        for _ in 0..200 {
            if ends.load(SeqCst) == 1 {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(ends.load(SeqCst), 1);
        assert!(c.of_user(false).is_ok() && c.of_user(false).is_ok());
        assert!(c.of_user(false).err().unwrap().contains("maximum is 4"));
        // Another one that comes finds it as it was: of the last one, and after it the first.
        drop(s);
        let mut s = UnixStream::connect(&path).unwrap();
        s.write_all(b"\x01c5").unwrap();
        comes(&mut s, "m<53>");
    }
}
