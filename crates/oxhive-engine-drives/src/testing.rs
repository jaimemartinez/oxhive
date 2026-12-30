// Own
//! Drives in memory for the tests of the controllers. They answer at once, or hold what is asked until the test says.
use oxhive_engine_base::*;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub struct Drives {
    pub all: HashMap<u8, Vec<u8>>,
    pub change: u64,
    /// What would be there after a power cut, once somebody asks for that (`loses`).
    safe: Option<HashMap<u8, Vec<u8>>>,
    /// Those that came and were done, in their order.
    pub done: Vec<(u8, Request)>,
    pub held: Vec<(Token, Request)>,
    /// Those that ask what medium there is, that wait for a change.
    looks: Vec<(Token, u8, u64)>,
    pub told: Vec<Tell>,
    pub hold: bool,
    /// What medium there is, is not said until the test does it.
    pub late: bool,
    /// Whatever begins there fails, with this.
    pub bad: Option<(u64, Answer)>,
    memory: Memory,
    back: Option<Back>,
}

impl Drives {
    pub fn back(&self) -> Back {
        self.back.clone().unwrap()
    }
    pub fn medium(&self, drive: u8) -> Answer {
        let bytes = self.all.get(&drive).map(|d| d.len() as u64);
        Answer::Medium { change: self.change, bytes, read_only: false }
    }
    /// From now on what is written is lost in a power cut, if nobody made it safe.
    pub fn loses(&mut self) {
        self.safe = Some(self.all.clone());
    }
    pub fn power_cut(&mut self) {
        self.all = self.safe.clone().unwrap();
    }
    pub fn serve(&mut self, drive: u8, what: &Request) -> Answer {
        let answer = self.serve_it(drive, what);
        if let (Some(safe), Some(now), Answer::Done) = (&mut self.safe, self.all.get(&drive), &answer) {
            let safe = safe.entry(drive).or_default();
            match what {
                Request::Flush => safe.clone_from(now),
                Request::Drain { at, from, safe: true } => {
                    let range = *at as usize..*at as usize + from.len_all() as usize;
                    safe[range.clone()].copy_from_slice(&now[range]);
                }
                _ => {}
            }
        }
        answer
    }
    fn serve_it(&mut self, drive: u8, what: &Request) -> Answer {
        self.done.push((drive, what.clone()));
        let begins = match what {
            Request::Fill { at, .. } | Request::Drain { at, .. } | Request::Read { at, .. } | Request::Write { at, .. } | Request::GiveBack { at, .. } | Request::Zero { at, .. } => Some(*at),
            _ => None,
        };
        if let Some((at, answer)) = &self.bad
            && begins == Some(*at)
        {
            return answer.clone();
        }
        let Some(disk) = self.all.get_mut(&drive) else { return Answer::Failed };
        match what {
            Request::Fill { at, to } => {
                let mut at = *at as usize;
                for (g, len) in to.iter() {
                    self.memory.write(*g, &disk[at..at + *len as usize]).unwrap();
                    at += *len as usize;
                }
                Answer::Done
            }
            Request::Drain { at, from, .. } => {
                let mut at = *at as usize;
                for (g, len) in from.iter() {
                    self.memory.read(*g, &mut disk[at..at + *len as usize]).unwrap();
                    at += *len as usize;
                }
                Answer::Done
            }
            Request::Read { at, len } => Answer::Bytes(disk[*at as usize..*at as usize + *len as usize].into()),
            Request::Write { at, bytes } => {
                disk[*at as usize..*at as usize + bytes.len()].copy_from_slice(bytes);
                Answer::Done
            }
            Request::GiveBack { at, len } | Request::Zero { at, len, .. } => {
                disk[*at as usize..(at + len) as usize].fill(0);
                Answer::Done
            }
            Request::Flush => Answer::Done,
            other => panic!("nobody asks a drive for {other:?}"),
        }
    }
}

#[derive(Clone)]
pub struct Shared(pub Arc<Mutex<Drives>>);

impl Outside for Shared {
    fn ask(&mut self, token: Token, what: Request) -> Option<Answer> {
        let mut d = self.0.lock().unwrap();
        let (drive, what) = match what {
            Request::Of { drive, what } => (drive, *what),
            what => (0, what),
        };
        if let Request::Medium { seen } = what {
            if d.late || seen == d.change {
                d.looks.push((token, drive, seen));
                return None;
            }
            return Some(d.medium(drive));
        }
        if d.hold {
            d.held.push((token, Request::Of { drive, what: Box::new(what) }));
            return None;
        }
        Some(d.serve(drive, &what))
    }
    fn forget(&mut self, token: Token) {
        let mut d = self.0.lock().unwrap();
        d.held.retain(|h| h.0 != token);
        d.looks.retain(|h| h.0 != token);
    }
    fn tell(&mut self, what: Tell) {
        self.0.lock().unwrap().told.push(what);
    }
}

impl Shared {
    /// Serves a device of that machine.
    pub fn join(machine: &Machine, slot: &Arc<Slot>, all: impl IntoIterator<Item = (u8, Vec<u8>)>) -> Shared {
        let drives = Drives { all: all.into_iter().collect(), change: 1, memory: machine.memory(), ..Drives::default() };
        let shared = Shared(Arc::new(Mutex::new(drives)));
        shared.go_on(machine, slot);
        shared
    }
    /// The same drives for another machine.
    pub fn go_on(&self, machine: &Machine, slot: &Arc<Slot>) {
        machine.set_outside(slot, |back| {
            let mut d = self.0.lock().unwrap();
            d.back = Some(back);
            d.memory = machine.memory();
            d.held.clear();
            d.looks.clear();
            Box::new(self.clone())
        });
    }
    pub fn with<R>(&self, f: impl FnOnce(&mut Drives) -> R) -> R {
        f(&mut self.0.lock().unwrap())
    }
    pub fn hold(&self, hold: bool) {
        self.with(|d| d.hold = hold);
    }
    /// Does one of those that are held.
    pub fn let_go(&self, n: usize) {
        let (back, token, answer) = self.with(|d| {
            let (token, what) = d.held.remove(n);
            let Request::Of { drive, what } = what else { unreachable!() };
            (d.back.clone().unwrap(), token, d.serve(drive, &what))
        });
        back.answer(token, answer);
    }
    /// A person changes the disc, or takes it out.
    pub fn change(&self, drive: u8, disc: Option<Vec<u8>>) {
        let answer = self.with(|d| {
            d.change += 1;
            match disc {
                Some(disc) => d.all.insert(drive, disc),
                None => d.all.remove(&drive),
            };
            d.medium(drive)
        });
        self.say(drive, answer);
    }
    pub fn say(&self, drive: u8, answer: Answer) {
        let (back, token) = self.with(|d| {
            let n = d.looks.iter().position(|l| l.1 == drive).expect("the device looks at each of its drives");
            (d.back.clone().unwrap(), d.looks.remove(n).0)
        });
        back.answer(token, answer);
    }
    /// What was done since the last time.
    pub fn done(&self) -> Vec<(u8, Request)> {
        self.with(|d| std::mem::take(&mut d.done))
    }
}

/// Bytes that are different in each sector.
pub fn filled(sectors: usize) -> Vec<u8> {
    (0..sectors * 512).map(|n| (n / 512 * 7 + n % 251) as u8).collect()
}
