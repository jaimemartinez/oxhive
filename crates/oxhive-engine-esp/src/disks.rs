// Own
//! For the trials: drives in memory, that answer at once or when the test says.
use oxhive_engine_base::*;
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub(crate) struct Inner {
    pub all: Vec<(u8, Vec<u8>)>,
    pub hold: bool,
    pub held: Vec<(Token, u8, Request)>,
    back: Option<Back>,
}
#[derive(Clone, Default)]
pub(crate) struct Disks(pub Arc<Mutex<Inner>>);

impl Inner {
    fn serve(&mut self, drive: u8, what: &Request) -> Answer {
        let Some((_, disk)) = self.all.iter_mut().find(|d| d.0 == drive) else { return Answer::Failed };
        match what {
            Request::Read { at, len } => Answer::Bytes(disk[*at as usize..*at as usize + *len as usize].into()),
            Request::Write { at, bytes } => {
                disk[*at as usize..*at as usize + bytes.len()].copy_from_slice(bytes);
                Answer::Done
            }
            Request::Flush => Answer::Done,
            other => panic!("nobody asks this for {other:?}"),
        }
    }
}
impl Outside for Disks {
    fn ask(&mut self, token: Token, what: Request) -> Option<Answer> {
        let Request::Of { drive, what } = what else { return Some(Answer::Failed) };
        let mut d = self.0.lock().unwrap();
        if let Request::Medium { seen } = *what {
            let bytes = d.all.iter().find(|a| a.0 == drive).map(|a| a.1.len() as u64);
            return (seen == 0).then_some(Answer::Medium { change: 1, bytes, read_only: false });
        }
        if d.hold {
            d.held.push((token, drive, *what));
            return None;
        }
        Some(d.serve(drive, &what))
    }
    fn forget(&mut self, token: Token) {
        self.0.lock().unwrap().held.retain(|h| h.0 != token);
    }
    fn tell(&mut self, _: Tell) {}
}
impl Disks {
    pub(crate) fn join(&self, machine: &Machine, slot: &Arc<Slot>) {
        machine.set_outside(slot, |back| {
            self.0.lock().unwrap().back = Some(back);
            Box::new(self.clone())
        });
    }
    /// Does the first one of those that are held.
    pub(crate) fn let_go(&self) {
        let mut d = self.0.lock().unwrap();
        let (token, drive, what) = d.held.remove(0);
        let answer = d.serve(drive, &what);
        let back = d.back.clone().unwrap();
        drop(d);
        back.answer(token, answer);
    }
}
#[derive(Default)]
pub(crate) struct Pin(Mutex<bool>);
impl Sink for Pin {
    fn line(&self, _: u16, high: bool) {
        *self.0.lock().unwrap() = high;
    }
}
impl Pin {
    pub(crate) fn high(&self) -> bool {
        *self.0.lock().unwrap()
    }
}
/// Bytes that are different in each sector.
pub(crate) fn filled(sectors: usize) -> Vec<u8> {
    (0..sectors * 512).map(|n| (n / 512 * 7 + n % 251) as u8).collect()
}
