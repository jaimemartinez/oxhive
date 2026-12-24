//! Terminals in the containers, for the page. They end with whoever looks at them.

use crate::proto::{Piece, Result, busy, failed, missing};
use base64::{Engine, prelude::BASE64_STANDARD};
use rustix::termios::{Winsize, tcsetwinsize};
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Write};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

const KEEP: usize = 512 << 10;
const MOST: usize = 64;
const MOST_EACH: usize = 6;
const WAIT: Duration = Duration::from_secs(20);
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
        size(&tty, rows, cols)?;
        let mut name = [0; 16];
        File::open("/dev/urandom")?.read_exact(&mut name)?;
        let name = crate::unpack::hex(&name);
        let mut from = tty.try_clone()?;
        let t = Arc::new(Term { of, tty, said: Mutex::new(Said { base: 0, data: vec![], ended: false, asked: Instant::now() }), more: Condvar::new() });
        self.0.lock().unwrap().insert(name.clone(), t.clone());
        std::thread::spawn(move || {
            let mut buf = vec![0; 32 << 10];
            loop {
                let n = from.read(&mut buf).unwrap_or(0);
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
        let mut s = t.more.wait_timeout_while(s, WAIT, |s| s.base + s.data.len() as u64 <= at && !s.ended).unwrap().0;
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
        Ok((&self.get(of, name)?.tty).write_all(&data)?)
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
