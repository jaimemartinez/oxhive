// Own
//! A character device for one that speaks by large pieces and wants to know when the other end goes: `usb-redir`. What it asks: `Link`, `Hear` (what came, whole as it came, and `Failed` when that connection closed) and `Write`
//! (all of it, in its order).
//!
//! One connection is attended after another, and a new one only when the device has heard that the last one closed: so the bytes of two never mix.
use crate::chars::{Char, Way};
use oxhive_engine_base::{Answer, Back, Outside, Packet, Request, Token, Work};
use std::io::{ErrorKind, Read, Write};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

/// The most that is read at once.
const MOST: usize = 1 << 16;

#[derive(Default)]
struct Now {
    /// Which connection there is, if there is one. They are counted from 1.
    is: Option<u64>,
    count: u64,
    hears: Option<Token>,
    looks: Option<(Token, bool)>,
    /// It closed, and the device does not know it.
    closed: bool,
}
struct Between {
    now: Mutex<Now>,
    bell: Condvar,
    back: Back,
}
impl Between {
    fn lock(&self) -> MutexGuard<'_, Now> {
        self.now.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// Waits until the device wants to hear.
    fn wanted(&self) {
        let mut now = self.lock();
        while now.hears.is_none() {
            now = self.bell.wait(now).unwrap_or_else(|e| e.into_inner());
        }
    }
    fn come(&self) {
        let mut now = self.lock();
        now.count += 1;
        now.is = Some(now.count);
        let looks = now.looks.take();
        drop(now);
        if let Some((token, _)) = looks {
            self.back.answer(token, Answer::Link(true));
        }
    }
    /// Tells what came to whoever hears, waiting until somebody does.
    fn says(&self, bytes: Option<&[u8]>) {
        self.wanted();
        let token = {
            let mut now = self.lock();
            if bytes.is_none() {
                now.is = None;
            }
            now.hears.take()
        };
        let Some(token) = token else { return };
        self.back.answer(token, bytes.map_or(Answer::Failed, |b| Answer::Packets([Packet { bytes: b.into(), work: Work::default() }].into())));
    }
    /// All that comes by one connection.
    fn attends(&self, mut from: Way) {
        self.come();
        let mut bytes = vec![0; MOST];
        loop {
            // Whoever writes there waits while the device does not hear.
            self.wanted();
            match from.read(&mut bytes) {
                Ok(0) => break,
                Ok(n) => self.says(Some(&bytes[..n])),
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        self.says(None);
    }
}

struct End {
    between: Arc<Between>,
    writes: Sender<(Token, u64, Box<[u8]>)>,
}

/// For a device. Two threads: one for what comes, and one for what goes, that may have to wait for whoever reads it.
pub fn outside(char: Arc<Char>, back: Back) -> Box<dyn Outside> {
    let between = Arc::new(Between { now: Mutex::default(), bell: Condvar::new(), back });
    let line: Arc<Mutex<Option<(u64, Way)>>> = Arc::default();
    let (writes, all) = channel::<(Token, u64, Box<[u8]>)>();
    let (b, l) = (between.clone(), line.clone());
    std::thread::spawn(move || {
        for (token, of, bytes) in all {
            // It is taken out, so that a new one can come while the old one waits for nobody.
            let mut way = l.lock().unwrap_or_else(|e| e.into_inner()).take_if(|w| w.0 == of);
            let good = way.as_mut().is_some_and(|w| w.1.write_all(&bytes).is_ok());
            if let Some(w) = way {
                l.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert(w);
            }
            b.back.answer(token, if good { Answer::Done } else { Answer::Failed });
        }
    });
    let b = between.clone();
    std::thread::spawn(move || {
        char.each(|from, to| {
            let next = b.lock().count + 1;
            *line.lock().unwrap_or_else(|e| e.into_inner()) = Some((next, to));
            b.attends(from);
        });
    });
    Box::new(End { between, writes })
}

impl Outside for End {
    fn ask(&mut self, token: Token, what: Request) -> Option<Answer> {
        match what {
            Request::Hear { .. } => {
                let mut now = self.between.lock();
                if now.is.is_none() {
                    return Some(Answer::Failed);
                }
                now.hears = Some(token);
                drop(now);
                self.between.bell.notify_all();
                None
            }
            Request::Link { seen } => {
                let mut now = self.between.lock();
                let is = now.is.is_some();
                if is != seen {
                    return Some(Answer::Link(is));
                }
                now.looks = Some((token, seen));
                None
            }
            Request::Write { bytes, .. } => {
                let Some(of) = self.between.lock().is else { return Some(Answer::Failed) };
                self.writes.send((token, of, bytes)).err().map(|_| Answer::Failed)
            }
            what if !what.is_work() => None,
            _ => Some(Answer::Failed),
        }
    }
    fn forget(&mut self, token: Token) {
        let mut now = self.between.lock();
        now.hears.take_if(|t| *t == token);
        now.looks.take_if(|l| l.0 == token);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxhive_engine_base::{Machine, Memory, Options, Reset, Setup, Slot};
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    fn until(what: impl Fn() -> bool) {
        for _ in 0..2000 {
            if what() {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("it did not come");
    }

    #[test]
    fn a_device_comes_and_goes_with_its_connection() {
        let at = tempfile::tempdir().unwrap();
        let path = at.path().join("s");
        let text = format!("socket,path={},server=on,wait=off", path.display());
        let c = Arc::new(Char::open("x", &crate::chars::short(&text).unwrap()).unwrap());
        let m = Machine::new(Setup { memory: Memory::new(vec![]).unwrap(), held: true, nobody_in_ports: 0xff, nobody: 0 });
        let kind = oxhive_engine_usb::KNOWN.iter().find(|k| k.kind.name == "usb-redir").unwrap().kind;
        let slot = m.add("far", kind.make(&Options::default()).unwrap()).unwrap();
        m.set_outside(&slot, |back| outside(c, back));
        m.reset(&slot, Reset::On);
        let is_there = |s: &Slot| oxhive_engine_usb::wire::speeds(s) != 0;
        for _ in 0..2 {
            let mut s = UnixStream::connect(&path).unwrap();
            s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
            let mut hello = [0; 80];
            s.read_exact(&mut hello).unwrap();
            assert_eq!((hello[..12].to_vec(), &hello[12..18]), (vec![0, 0, 0, 0, 68, 0, 0, 0, 0, 0, 0, 0], &b"oxhive"[..]));
            // It knows nothing of what may be known, and has a mouse of low speed without interfaces: its word is taken.
            let mut b = [0u32, 68, 0].map(u32::to_le_bytes).concat();
            b.resize(80, 0);
            b.extend([4u32, 132, 0].map(u32::to_le_bytes).concat());
            b.resize(b.len() + 132, 0);
            b.extend([1u32, 8, 0].map(u32::to_le_bytes).concat());
            b.extend([0, 0, 0, 0, 1, 0, 1, 0]);
            for some in b.chunks(50) {
                s.write_all(some).unwrap();
            }
            until(|| is_there(&slot));
            drop(s);
            until(|| !is_there(&slot));
        }
    }
}
