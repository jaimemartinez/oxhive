// Own
//! The other end of a cable, which is out of the program.
use crate::cut::Cutter;
use oxhive_engine_base::{APART, Lent, Packet, Takes, Work};
use std::io;
use std::os::fd::BorrowedFd;
use std::time::Duration;

/// A packet that `receive_lent` has put where it was told.
pub struct Got {
    /// Its first bytes, which are only here. Of a shorter one, zeros after its end.
    pub first: [u8; APART],
    /// All of it.
    pub len: usize,
    pub work: Work,
}

/// It never waits: what cannot be done now is said, and it is called again when its file says that it can.
pub trait Far: Send {
    /// What is waited for. `None` if there is nothing to wait for now.
    fn fd(&self) -> Option<BorrowedFd<'_>>;
    /// Whether there is somebody. What is sent to nobody is lost, as in a cable that goes nowhere.
    fn is_up(&self) -> bool {
        true
    }
    /// It takes packets with work still to be done.
    fn takes_work(&self) -> bool {
        false
    }
    /// The whole packet or nothing: false if there is no room for it now.
    fn send(&mut self, bytes: &[u8], work: &Work) -> io::Result<bool>;
    /// The same with one that is still in the memory of a guest, in pieces, which nobody copies before. `None` if it cannot be so.
    fn send_lent(&mut self, _bytes: &[Lent], _work: &Work) -> Option<io::Result<bool>> {
        None
    }
    /// The next one, with no more work left than what is said. `None` if there is none now.
    fn receive(&mut self, takes: Takes) -> io::Result<Option<Packet>>;
    /// The next one, straight to the memory of a guest from `skip` bytes after the beginning of `to`, but for its first `APART`. What does not fit there goes to `over`, which has room for the longest. What was written is noted
    /// (`Lent::wrote`) before it returns. `None` if it cannot be so.
    fn receive_lent(&mut self, _takes: Takes, _to: &[Lent], _skip: usize, _over: &mut [u8]) -> Option<io::Result<Option<Got>>> {
        None
    }
    /// There is somebody at the other end who may go, and that is only known by reading.
    fn is_connection(&self) -> bool {
        false
    }
    /// It has a whole packet that was already read from its file.
    fn has_more(&self) -> bool {
        false
    }
    /// It has taken more than what has gone.
    fn is_behind(&self) -> bool {
        false
    }
    /// Its file says that it can be written. What was left of a packet goes out; false if there is still some.
    fn flush(&mut self) -> io::Result<bool> {
        Ok(true)
    }
    /// Its file ended or gave an error, somebody came, or its time has come. It begins again if it knows how; `Some` is how long until it is to be called once more.
    fn again(&mut self) -> Option<Duration> {
        None
    }
    /// How it is, for `info network`.
    fn info(&self) -> String {
        String::new()
    }
    /// It waits for somebody to come or to answer: what its file says is for `again`.
    fn is_waiting(&self) -> bool {
        false
    }
}

/// A packet on its way, and which of its pieces goes next.
pub struct Going {
    pub packet: Packet,
    cutter: Option<Cutter>,
}

impl Going {
    pub fn new(packet: Packet) -> Going {
        Going { packet, cutter: None }
    }
    /// The bytes of the piece that goes now; `None` if it cannot be cut, and then it is lost.
    pub fn piece<'a>(&'a mut self, out: &'a mut Vec<u8>) -> Option<&'a [u8]> {
        if self.cutter.is_none() {
            self.cutter = Some(Cutter::new(&self.packet.bytes, &self.packet.work)?);
        }
        let cutter = self.cutter.as_ref()?;
        if cutter.is_ready() {
            return Some(&self.packet.bytes);
        }
        cutter.piece(&self.packet.bytes, out);
        Some(out)
    }
    /// What it carries, without work for anybody.
    pub fn each(mut self, mut call: impl FnMut(&[u8])) {
        let mut out = Vec::new();
        while let Some(p) = self.piece(&mut out) {
            call(p);
            if !self.step() {
                break;
            }
        }
    }
    /// That piece has gone. False if it was the last one.
    pub fn step(&mut self) -> bool {
        let len = self.packet.bytes.len();
        self.cutter.as_mut().is_some_and(|c| c.step(len))
    }
}
