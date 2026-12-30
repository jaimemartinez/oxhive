// Public: RFC 9293, RFC 6298, RFC 6582, RFC 7323, RFC 5961
//! The half of a connection that the guest sees. The other half is a socket of the system, which does what a real network asks for.
//!
//! **There is no congestion here.** Between this and the guest there is only memory: nothing is lost but what the guest has no room for, so the window that it says is all the limit there is. What is lost is said again as in any TCP.
//!
//! **Who waits.** What the socket does not take fills up a buffer with a limit, and the window that the guest is told gets smaller: it is the guest who waits. What the guest does not take is not read from the socket, and it is the
//! other end who waits.
use std::collections::VecDeque;
use std::io::{self, ErrorKind};
use std::time::{Duration, Instant};

pub const FIN: u8 = 1;
pub const SYN: u8 = 2;
pub const RST: u8 = 4;
pub const PSH: u8 = 8;
pub const ACK: u8 = 16;

/// The most that is kept for each way of a connection.
const MOST: usize = 512 << 10;
/// When all of them together have too much.
const LEAST: usize = 16 << 10;
/// Pieces that came before the one that goes first.
const EARLY: usize = 64;
/// What our window is multiplied by.
const SHIFT: u8 = 4;
const FIRST_WAIT: Duration = Duration::from_millis(500);
const LAST_WAIT: Duration = Duration::from_secs(60);
/// So many times without an answer, and there is nobody.
const TRIES: u8 = 12;
/// What is sent in a packet to who did not say how much it takes.
const SMALL: u16 = 536;

/// What came from the guest. Its lengths were looked at.
#[derive(Clone, Copy, Debug, Default)]
pub struct Segment<'a> {
    pub seq: u32,
    pub ack: u32,
    pub flags: u8,
    pub window: u16,
    pub size: Option<u16>,
    pub shift: Option<u8>,
    pub data: &'a [u8],
}

/// What goes to the guest. Its data is in two pieces, as it is kept.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Out<'a> {
    pub seq: u32,
    pub ack: u32,
    pub flags: u8,
    pub window: u16,
    pub size: Option<u16>,
    pub shift: Option<u8>,
    pub data: [&'a [u8]; 2],
}

/// The socket. `WouldBlock` is that it cannot be now.
pub trait Host {
    fn write(&mut self, data: &[u8]) -> io::Result<usize>;
    fn read(&mut self, room: &mut [u8]) -> io::Result<usize>;
    /// Nothing more is written.
    fn shut(&mut self) -> io::Result<()>;
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Stage {
    /// The guest called, and it is not known yet whether there is somebody.
    Asked,
    /// Our SYN has gone, or is about to: first ours, or the answer to that of the guest.
    Calling { answers: bool },
    Open,
    Dead,
}

pub struct Tcp {
    stage: Stage,
    /// The next one that is to come, and how far it was told that it may go.
    next: u32,
    edge: u32,
    /// Taken from the guest, and not by the socket yet.
    inbox: VecDeque<u8>,
    early: Vec<(u32, Box<[u8]>)>,
    guest_ended: bool,
    shut: bool,

    /// The first one that the guest has not said that it has; the next one to go; and the greatest that has gone.
    una: u32,
    nxt: u32,
    max: u32,
    window: u32,
    /// The segment that said that window.
    by: (u32, u32),
    /// The two shifts, if both have them.
    shifts: Option<u8>,
    size: u16,
    /// From `una` on, without the SYN.
    outbox: VecDeque<u8>,
    host_ended: bool,
    fin_gone: bool,
    fin_heard: bool,
    owes: bool,
    /// Whether the first segment goes again, and up to where they were lost.
    mend: bool,
    recover: Option<u32>,
    same: u8,
    /// One byte beyond a window that is closed.
    probe: bool,
    pub at: Option<Instant>,
    wait: Duration,
    tries: u8,
}

fn before(a: u32, b: u32) -> bool {
    (a.wrapping_sub(b) as i32) < 0
}
fn far(a: u32, b: u32) -> usize {
    a.wrapping_sub(b) as usize
}

impl Tcp {
    fn new(stage: Stage, isn: u32) -> Tcp {
        Tcp {
            stage,
            next: 0,
            edge: 0,
            inbox: VecDeque::new(),
            early: Vec::new(),
            guest_ended: false,
            shut: false,
            una: isn,
            nxt: isn,
            max: isn,
            window: 0,
            by: (0, 0),
            shifts: None,
            size: SMALL,
            outbox: VecDeque::new(),
            host_ended: false,
            fin_gone: false,
            fin_heard: false,
            owes: false,
            mend: false,
            recover: None,
            same: 0,
            probe: false,
            at: None,
            wait: FIRST_WAIT,
            tries: 0,
        }
    }
    /// The guest calls. Nothing is answered until [`Tcp::is_there`].
    pub fn asked(s: &Segment, isn: u32, most: u16) -> Tcp {
        let mut t = Tcp::new(Stage::Asked, isn);
        t.greeted(s, most);
        t
    }
    /// The guest is called.
    pub fn call(isn: u32) -> Tcp {
        Tcp::new(Stage::Calling { answers: false }, isn)
    }
    fn greeted(&mut self, s: &Segment, most: u16) {
        self.next = s.seq.wrapping_add(1);
        self.edge = self.next;
        // Less than what any IP takes would only be a way to make us work.
        self.size = s.size.unwrap_or(SMALL).clamp(88, most);
        self.shifts = s.shift.map(|n| n.min(14));
        self.window = s.window.into();
        self.by = (s.seq, s.ack);
    }
    /// Who the guest called has answered.
    pub fn is_there(&mut self) {
        if self.stage == Stage::Asked {
            self.stage = Stage::Calling { answers: true };
        }
    }
    pub fn is_asked(&self) -> bool {
        self.stage == Stage::Asked
    }
    pub fn is_open(&self) -> bool {
        self.stage == Stage::Open
    }
    pub fn is_dead(&self) -> bool {
        self.stage == Stage::Dead
    }
    /// Each one has said that it ends and has heard the other, and nothing is left.
    pub fn is_over(&self) -> bool {
        self.stage == Stage::Dead || self.fin_heard && self.guest_ended && self.shut && !self.owes
    }
    /// The bytes that it keeps.
    pub fn kept(&self) -> usize {
        self.inbox.len() + self.outbox.len() + self.early.iter().map(|e| e.1.len()).sum::<usize>()
    }
    /// What waits in each way: for the socket, and for the guest.
    pub fn waits(&self) -> (usize, usize) {
        (self.inbox.len(), self.outbox.len())
    }

    /// The segment that ends it, for whoever goes on talking.
    pub fn broken(&mut self) -> Out<'static> {
        let asked = self.stage == Stage::Asked;
        self.stage = Stage::Dead;
        Out { seq: if asked { 0 } else { self.nxt }, ack: self.next, flags: RST | ACK, ..Out::default() }
    }

    fn free(&self, tight: bool) -> usize {
        (if tight { LEAST } else { MOST }).saturating_sub(self.inbox.len())
    }

    /// `Err` if the socket broke: the guest has to know it.
    pub fn hear(&mut self, s: &Segment, host: &mut dyn Host, now: Instant, most: u16) -> io::Result<()> {
        match self.stage {
            Stage::Dead => return Ok(()),
            // The same call again. It is not known yet.
            Stage::Asked => {
                if s.flags & RST != 0 {
                    self.stage = Stage::Dead;
                }
                return Ok(());
            }
            Stage::Calling { answers: false } => {
                let ours = s.flags & ACK != 0 && s.ack == self.nxt && self.nxt != self.una;
                if s.flags & RST != 0 {
                    if ours {
                        self.stage = Stage::Dead;
                    }
                    return Ok(());
                }
                // Both calling at once does not happen: the guest does not know the port that we call from.
                if !ours || s.flags & SYN == 0 {
                    return Ok(());
                }
                self.greeted(s, most);
                (self.una, self.stage, self.owes) = (s.ack, Stage::Open, true);
                self.heard(now);
                return Ok(());
            }
            _ => {}
        }
        let begins = s.seq;
        let ends = s.seq.wrapping_add(s.data.len() as u32);
        // What has nothing in what is waited for is old, or is beyond.
        let room = far(self.edge, self.next).max(1);
        let old = before(ends.wrapping_add(u32::from(s.flags & FIN != 0)), self.next) || (!s.data.is_empty() && ends == self.next && s.flags & FIN == 0);
        if s.flags & RST != 0 {
            if s.seq == self.next {
                self.stage = Stage::Dead;
            } else if !before(s.seq, self.next) && far(s.seq, self.next) < room {
                self.owes = true;
            }
            return Ok(());
        }
        if s.flags & SYN != 0 {
            if matches!(self.stage, Stage::Calling { .. }) && s.seq.wrapping_add(1) == self.next {
                self.mend = true;
            } else {
                self.owes = true;
            }
            return Ok(());
        }
        if s.flags & ACK == 0 {
            return Ok(());
        }
        if !before(begins, self.next) && far(begins, self.next) > room {
            self.owes = true;
            return Ok(());
        }
        // An old one may still say what it has heard.
        self.acked(s, now);
        if self.stage != Stage::Open {
            return Ok(());
        }
        if old {
            self.owes = true;
            return Ok(());
        }
        if !s.data.is_empty() || s.flags & FIN != 0 {
            self.took(s, host)?;
        }
        Ok(())
    }

    fn acked(&mut self, s: &Segment, now: Instant) {
        if before(self.max, s.ack) {
            self.owes = true;
            return;
        }
        if before(s.ack, self.una) {
            return;
        }
        let window = u32::from(s.window) << self.shifts.unwrap_or(0);
        let greater = window > self.window;
        if s.ack != self.una {
            let mut n = far(s.ack, self.una);
            if self.stage != Stage::Open {
                n -= 1;
                self.stage = Stage::Open;
            }
            if n > self.outbox.len() {
                self.fin_heard = true;
                n = self.outbox.len();
            }
            self.outbox.drain(..n);
            if self.outbox.is_empty() && self.outbox.capacity() > LEAST {
                self.outbox = VecDeque::new();
            }
            self.una = s.ack;
            if before(self.nxt, self.una) {
                self.nxt = self.una;
            }
            self.same = 0;
            // What was lost after the first one goes now too, without waiting.
            self.recover = self.recover.filter(|r| before(self.una, *r));
            self.mend = self.recover.is_some();
            self.heard(now);
        } else if self.max != self.una && s.data.is_empty() && s.flags & (FIN | SYN) == 0 && window == self.window {
            self.same = self.same.saturating_add(1);
            if self.same == 3 && self.recover.is_none() {
                (self.mend, self.recover) = (true, Some(self.max));
            }
        }
        if !before(s.seq, self.by.0) && (s.seq != self.by.0 || !before(s.ack, self.by.1)) {
            (self.window, self.by) = (window, (s.seq, s.ack));
            if greater && self.max == self.una {
                self.heard(now);
            }
        }
    }
    /// It is there: the times begin again.
    fn heard(&mut self, now: Instant) {
        (self.wait, self.tries, self.probe) = (FIRST_WAIT, 0, false);
        self.at = (self.max != self.una).then(|| now + self.wait);
    }

    fn took(&mut self, s: &Segment, host: &mut dyn Host) -> io::Result<()> {
        self.owes = true;
        if self.guest_ended {
            return Ok(());
        }
        let fin = s.flags & FIN != 0;
        if before(self.next, s.seq) {
            // The end of one that comes early is not kept: it comes again with nothing else.
            if !s.data.is_empty() && self.early.len() < EARLY {
                let room = far(self.edge, s.seq).min(s.data.len());
                let at = self.early.partition_point(|e| before(e.0, s.seq));
                if room > 0 && self.early.get(at).is_none_or(|e| e.0 != s.seq || e.1.len() < room) {
                    self.early.insert(at, (s.seq, s.data[..room].into()));
                }
            }
            return Ok(());
        }
        let skip = far(self.next, s.seq);
        let new = s.data.get(skip..).unwrap_or_default();
        let room = far(self.edge, self.next).min(new.len());
        self.give(&new[..room], host)?;
        while let Some((seq, _)) = self.early.first().filter(|e| !before(self.next, e.0)) {
            let skip = far(self.next, *seq);
            let (_, data) = self.early.remove(0);
            self.give(data.get(skip..).unwrap_or_default(), host)?;
        }
        if fin && room == new.len() && self.next == s.seq.wrapping_add(s.data.len() as u32) {
            self.next = self.next.wrapping_add(1);
            self.edge = if before(self.edge, self.next) { self.next } else { self.edge };
            self.guest_ended = true;
            self.early.clear();
            self.empty(host)?;
        }
        Ok(())
    }
    /// In order, straight to the socket if nothing waits before.
    fn give(&mut self, data: &[u8], host: &mut dyn Host) -> io::Result<()> {
        self.next = self.next.wrapping_add(data.len() as u32);
        let mut gone = 0;
        while self.inbox.is_empty() && gone < data.len() {
            match host.write(&data[gone..]) {
                Ok(n) => gone += n.min(data.len() - gone),
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) => return Err(e),
            }
        }
        self.inbox.extend(&data[gone..]);
        Ok(())
    }
    /// The socket has room.
    pub fn empty(&mut self, host: &mut dyn Host) -> io::Result<()> {
        if matches!(self.stage, Stage::Asked | Stage::Dead) {
            return Ok(());
        }
        while !self.inbox.is_empty() {
            match host.write(self.inbox.as_slices().0) {
                Ok(n) => drop(self.inbox.drain(..n.min(self.inbox.len()))),
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) => return Err(e),
            }
        }
        if self.inbox.is_empty() {
            if self.inbox.capacity() > LEAST {
                self.inbox = VecDeque::new();
            }
            if self.guest_ended && !self.shut {
                self.shut = true;
                // One that has gone meanwhile is seen on reading.
                let _ = host.shut();
            }
        }
        // Whoever waits for a window has to know that there is one.
        let had = far(self.edge, self.next);
        if !self.guest_ended && had < MOST / 4 && self.free(false) >= had + MOST / 4 {
            self.owes = true;
        }
        Ok(())
    }

    /// Reads from the socket what the guest may take soon. False if there is nothing more now.
    pub fn fill(&mut self, host: &mut dyn Host, room: &mut [u8], tight: bool) -> io::Result<bool> {
        if self.stage != Stage::Open || self.host_ended {
            return Ok(false);
        }
        let most = if tight { LEAST } else { (self.window as usize * 2).clamp(LEAST, MOST) };
        while self.outbox.len() < most {
            let n = room.len().min(most - self.outbox.len());
            match host.read(&mut room[..n]) {
                Ok(0) => {
                    self.host_ended = true;
                    return Ok(false);
                }
                Ok(n) => self.outbox.extend(room.get(..n).unwrap_or_default()),
                Err(e) if e.kind() == ErrorKind::WouldBlock => return Ok(false),
                Err(e) => return Err(e),
            }
        }
        Ok(true)
    }
    /// It would read more if there were.
    pub fn wants(&self, tight: bool) -> bool {
        let most = if tight { LEAST } else { (self.window as usize * 2).clamp(LEAST, MOST) };
        self.stage == Stage::Open && !self.host_ended && self.outbox.len() < most
    }

    /// Its time has come. False if there is nobody.
    pub fn late(&mut self, now: Instant) -> bool {
        if self.at.is_none_or(|at| at > now) {
            return true;
        }
        self.at = None;
        if self.tries >= TRIES {
            return false;
        }
        if self.max != self.una {
            (self.mend, self.recover) = (true, Some(self.max));
        } else if !self.outbox.is_empty() {
            self.probe = true;
        }
        true
    }
    fn waits_again(&mut self, now: Instant) {
        self.tries += 1;
        self.at = Some(now + self.wait);
        self.wait = (self.wait * 2).min(LAST_WAIT);
    }

    /// The next segment for the guest, with up to so many bytes: a guest that cuts packets by itself takes several at once. `None` if there is none now.
    pub fn talk(&mut self, now: Instant, most: usize, tight: bool) -> Option<Out<'_>> {
        let begins = match self.stage {
            Stage::Asked | Stage::Dead => return None,
            Stage::Calling { answers } => {
                if self.nxt != self.una && !std::mem::take(&mut self.mend) {
                    return None;
                }
                self.recover = None;
                self.nxt = self.una.wrapping_add(1);
                self.max = self.nxt;
                self.waits_again(now);
                Some(answers)
            }
            Stage::Open => None,
        };
        // The window that is told never goes back.
        let free = self.free(tight).min(if self.shifts.is_some() { 0xffff << SHIFT } else { 0xffff });
        let mut edge = self.next.wrapping_add(free as u32);
        if before(edge, self.edge) || self.guest_ended {
            edge = self.edge;
        }
        if let Some(answers) = begins {
            // The window of a SYN has no shift.
            let window = far(edge, self.next).min(0xffff) as u16;
            if answers {
                self.edge = self.next.wrapping_add(window.into());
            }
            let shift = (!answers || self.shifts.is_some()).then_some(SHIFT);
            let (flags, ack, window) = if answers { (SYN | ACK, self.next, window) } else { (SYN, 0, 0xffff) };
            return Some(Out { seq: self.una, ack, flags, window, size: Some(0), shift, data: [&[]; 2] });
        }
        let one = usize::from(self.size);
        let whole = self.outbox.len();
        let again = std::mem::take(&mut self.mend);
        let (from, len) = if again {
            self.waits_again(now);
            (0, whole.min(one).min(far(self.max, self.una)))
        } else if std::mem::take(&mut self.probe) {
            self.waits_again(now);
            (0, 1.min(whole))
        } else {
            let gone = far(self.nxt, self.una).min(whole);
            let may = (self.window as usize).saturating_sub(gone);
            let left = whole - gone;
            let len = left.min(may).min((most / one).max(1) * one);
            // A little one waits for the answer of those that are on their way, if more goes behind it.
            (gone, if len < one && len < left && gone > 0 { 0 } else { len })
        };
        let last = self.host_ended && from + len == whole && !self.fin_heard;
        let fin = last && (!self.fin_gone || again);
        if len == 0 && !fin && !self.owes {
            // It is told nothing while its window is closed: somebody has to ask.
            if whole > 0 && self.max == self.una && self.at.is_none() {
                self.at = Some(now + self.wait);
            }
            return None;
        }
        self.owes = false;
        self.edge = edge;
        let window = far(edge, self.next);
        let window = if self.shifts.is_some() { window >> SHIFT } else { window }.min(0xffff) as u16;
        let seq = self.una.wrapping_add(from as u32);
        let after = seq.wrapping_add(len as u32).wrapping_add(fin.into());
        if len > 0 || fin {
            if before(self.nxt, after) {
                self.nxt = after;
            }
            if before(self.max, after) {
                self.max = after;
            }
            self.fin_gone |= fin;
            if self.at.is_none() {
                self.at = Some(now + self.wait);
            }
        }
        let flags = ACK | if fin { FIN } else { 0 } | if len > 0 && from + len == whole { PSH } else { 0 };
        let (a, b) = self.outbox.as_slices();
        let data = if from >= a.len() { [&b[from - a.len()..from - a.len() + len], &[]] } else { [&a[from..a.len().min(from + len)], &b[..(from + len).saturating_sub(a.len())]] };
        Some(Out { seq: if len == 0 && !fin { self.nxt } else { seq }, ack: self.next, flags, window, size: None, shift: None, data })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A socket that takes and gives what it is told.
    #[derive(Default)]
    struct Here {
        took: Vec<u8>,
        room: usize,
        gives: VecDeque<u8>,
        ended: bool,
        shut: bool,
    }
    impl Host for Here {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            let n = data.len().min(self.room);
            if n == 0 {
                return Err(ErrorKind::WouldBlock.into());
            }
            self.room -= n;
            self.took.extend(&data[..n]);
            Ok(n)
        }
        fn read(&mut self, room: &mut [u8]) -> io::Result<usize> {
            if self.gives.is_empty() {
                return if self.ended { Ok(0) } else { Err(ErrorKind::WouldBlock.into()) };
            }
            let n = room.len().min(self.gives.len());
            self.gives.drain(..n).zip(room).for_each(|(b, r)| *r = b);
            Ok(n)
        }
        fn shut(&mut self) -> io::Result<()> {
            self.shut = true;
            Ok(())
        }
    }

    fn seg(seq: u32, ack: u32, flags: u8, data: &[u8]) -> Segment<'_> {
        Segment { seq, ack, flags, window: 0xffff, data, ..Default::default() }
    }
    fn said(o: Option<Out>) -> Option<(u32, u32, u8, Vec<u8>)> {
        o.map(|o| (o.seq, o.ack, o.flags, o.data.concat()))
    }
    /// One that is open: the guest is at 101 and we are at 1001.
    fn open(now: Instant) -> (Tcp, Here) {
        let mut h = Here { room: 1 << 20, ..Default::default() };
        let mut t = Tcp::asked(&Segment { seq: 100, flags: SYN, window: 0xffff, size: Some(1000), ..Default::default() }, 1000, 1460);
        assert_eq!(t.talk(now, 1460, false), None);
        t.is_there();
        let o = t.talk(now, 1460, false).unwrap();
        assert_eq!((o.seq, o.ack, o.flags, o.window), (1000, 101, SYN | ACK, 0xffff));
        t.hear(&seg(101, 1001, ACK, b""), &mut h, now, 1460).unwrap();
        assert!(t.is_open());
        assert_eq!(t.talk(now, 1460, false), None);
        (t, h)
    }

    #[test]
    fn it_goes_and_comes() {
        let now = Instant::now();
        let (mut t, mut h) = open(now);
        let mut room = [0; 4096];
        t.hear(&seg(101, 1001, ACK | PSH, b"hello"), &mut h, now, 1460).unwrap();
        assert_eq!(h.took, b"hello");
        assert_eq!(said(t.talk(now, 1460, false)), Some((1001, 106, ACK, vec![])));
        h.gives.extend([7; 2500]);
        assert!(!t.fill(&mut h, &mut room, false).unwrap());
        assert_eq!(said(t.talk(now, 1460, false)), Some((1001, 106, ACK, vec![7; 1000])));
        // One that cuts them takes several.
        assert_eq!(said(t.talk(now, 65000, false)), Some((2001, 106, ACK | PSH, vec![7; 1500])));
        assert_eq!(t.talk(now, 1460, false), None);
        t.hear(&seg(106, 3501, ACK, b""), &mut h, now, 1460).unwrap();
        assert_eq!((t.waits(), t.at), ((0, 0), None));
        // The other end goes first.
        h.ended = true;
        t.fill(&mut h, &mut room, false).unwrap();
        assert_eq!(said(t.talk(now, 1460, false)), Some((3501, 106, ACK | FIN, vec![])));
        assert_eq!(t.talk(now, 1460, false), None);
        t.hear(&seg(106, 3502, ACK | FIN, b"bye"), &mut h, now, 1460).unwrap();
        assert!(h.shut && h.took == b"hellobye" && !t.is_over());
        assert_eq!(said(t.talk(now, 1460, false)), Some((3502, 110, ACK, vec![])));
        assert!(t.is_over());
    }

    #[test]
    fn what_comes_out_of_its_turn() {
        let now = Instant::now();
        let (mut t, mut h) = open(now);
        for (seq, data) in [(111, "kkkkk"), (106, "ffffff"), (103, "xx"), (200, "never")] {
            t.hear(&seg(seq, 1001, ACK, data.as_bytes()), &mut h, now, 1460).unwrap();
            assert_eq!(said(t.talk(now, 1460, false)), Some((1001, 101, ACK, vec![])));
        }
        t.hear(&seg(101, 1001, ACK, b"abcde"), &mut h, now, 1460).unwrap();
        assert_eq!(h.took, b"abcdeffffffkkkk");
        assert_eq!(said(t.talk(now, 1460, false)).unwrap().1, 116);
        // Again, and a part.
        t.hear(&seg(101, 1001, ACK, b"abcde"), &mut h, now, 1460).unwrap();
        t.hear(&seg(114, 1001, ACK, b"kkNEW"), &mut h, now, 1460).unwrap();
        assert_eq!(h.took, b"abcdeffffffkkkkNEW");
    }

    #[test]
    fn who_does_not_take_makes_the_other_wait() {
        let now = Instant::now();
        let (mut t, mut h) = open(now);
        h.room = 0;
        let (mut seq, piece) = (101u32, [1; 1000]);
        loop {
            t.hear(&seg(seq, 1001, ACK, &piece), &mut h, now, 1460).unwrap();
            let o = t.talk(now, 1460, false).unwrap();
            let took = o.ack.wrapping_sub(seq);
            seq = o.ack;
            if took < 1000 {
                break;
            }
        }
        assert_eq!(t.waits().0, MOST);
        // More than what was told is not kept.
        t.hear(&seg(seq, 1001, ACK, &piece), &mut h, now, 1460).unwrap();
        assert_eq!((t.waits().0, t.talk(now, 1460, false).unwrap().window), (MOST, 0));
        h.room = MOST;
        t.empty(&mut h).unwrap();
        assert_eq!(t.talk(now, 1460, false).unwrap().window, 0xffff);
        // And the guest that closes its window.
        let shut = Segment { window: 0, ..seg(seq, 1001, ACK, b"") };
        t.hear(&shut, &mut h, now, 1460).unwrap();
        h.gives.extend(*b"later");
        t.fill(&mut h, &mut [0; 64], false).unwrap();
        assert_eq!(t.talk(now, 1460, false), None);
        let at = t.at.unwrap();
        assert!(t.late(at));
        assert_eq!(said(t.talk(at, 1460, false)).unwrap().3, b"l");
        t.hear(&seg(seq, 1001, ACK, b""), &mut h, at, 1460).unwrap();
        // The byte that asked was not taken: it goes again with the rest when its time comes.
        assert_eq!(said(t.talk(at, 1460, false)).unwrap().3, b"ater");
        t.hear(&seg(seq, 1006, ACK, b""), &mut h, at, 1460).unwrap();
        assert_eq!(t.waits(), (0, 0));
    }

    #[test]
    fn what_is_lost_goes_again() {
        let now = Instant::now();
        let (mut t, mut h) = open(now);
        h.gives.extend((0..5000).map(|n| (n / 1000) as u8));
        t.fill(&mut h, &mut [0; 8192], false).unwrap();
        for _ in 0..5 {
            t.talk(now, 1000, false).unwrap();
        }
        // The first and the third are lost.
        for _ in 0..3 {
            t.hear(&seg(101, 1001, ACK, b""), &mut h, now, 1460).unwrap();
        }
        assert_eq!(said(t.talk(now, 65000, false)), Some((1001, 101, ACK, vec![0; 1000])));
        assert_eq!(t.talk(now, 65000, false), None);
        t.hear(&seg(101, 3001, ACK, b""), &mut h, now, 1460).unwrap();
        assert_eq!(said(t.talk(now, 65000, false)), Some((3001, 101, ACK, vec![2; 1000])));
        t.hear(&seg(101, 6001, ACK, b""), &mut h, now, 1460).unwrap();
        assert_eq!((t.waits().1, t.at), (0, None));
        // Nobody answers.
        h.gives.push_back(9);
        t.fill(&mut h, &mut [0; 64], false).unwrap();
        t.talk(now, 1000, false).unwrap();
        let mut times = 0;
        while let Some(at) = t.at {
            if !t.late(at) {
                break;
            }
            assert_eq!(said(t.talk(at, 1000, false)).unwrap().3, [9]);
            times += 1;
        }
        assert_eq!(times, TRIES);
    }

    #[test]
    fn the_guest_is_called() {
        let now = Instant::now();
        let mut h = Here { room: 100, ..Default::default() };
        let mut t = Tcp::call(5000);
        let o = t.talk(now, 1460, false).unwrap();
        assert_eq!((o.seq, o.flags, o.shift), (5000, SYN, Some(SHIFT)));
        // Of another call.
        t.hear(&seg(1, 77, ACK | RST, b""), &mut h, now, 1460).unwrap();
        assert!(!t.is_dead());
        t.hear(&Segment { shift: Some(7), size: Some(1460), ..seg(900, 5001, ACK | SYN, b"") }, &mut h, now, 1460).unwrap();
        let o = t.talk(now, 1460, false).unwrap();
        assert_eq!((o.seq, o.ack, o.flags, usize::from(o.window) << SHIFT), (5001, 901, ACK, MOST));
        t.hear(&seg(901, 5001, RST, b""), &mut h, now, 1460).unwrap();
        assert!(t.is_dead());
        let mut t = Tcp::call(5000);
        t.talk(now, 1460, false).unwrap();
        t.hear(&seg(0, 5001, ACK | RST, b""), &mut h, now, 1460).unwrap();
        assert!(t.is_dead());
    }

    /// Whatever a guest says, it neither stops us nor makes us keep more than the limits.
    #[test]
    fn a_guest_that_says_anything() {
        let mut n = 0x1234_5678_9abc_def1u64;
        let mut any = move || {
            n ^= n << 13;
            n ^= n >> 7;
            n ^= n << 17;
            n
        };
        let mut now = Instant::now();
        let piece = [5; 3000];
        for round in 0..300 {
            let (mut t, mut h) = open(now);
            for _ in 0..200 {
                let r = any();
                let near = |base: u32, r: u64| match r % 4 {
                    0 => base,
                    1 => base.wrapping_add((r >> 8) as u32 % 4000),
                    2 => base.wrapping_sub((r >> 8) as u32 % 4000),
                    _ => (r >> 8) as u32,
                };
                let s = Segment { seq: near(t.next, any()), ack: near(t.nxt, any()), flags: if r % 40 == 0 { r as u8 >> 2 } else { ACK | (r >> 5) as u8 & 8 }, window: (r >> 16) as u16, size: None, shift: None, data: &piece[..(r >> 32) as usize % 3000] };
                h.room = (r >> 40) as usize % 5000;
                if r % 3 == 0 {
                    h.gives.extend(&piece);
                }
                h.ended |= r % 101 == 0;
                t.hear(&s, &mut h, now, 1460).unwrap();
                t.empty(&mut h).unwrap();
                t.fill(&mut h, &mut [0; 4096], round % 2 == 0).unwrap();
                now += Duration::from_millis(r >> 50);
                if !t.late(now) {
                    t.broken();
                }
                let mut most = 0;
                while let Some(o) = t.talk(now, if round % 3 == 0 { 60000 } else { 1460 }, false) {
                    assert!(o.data.concat().len() <= 60000);
                    most += 1;
                    assert!(most < 2000);
                }
                assert!(t.kept() <= MOST * 2 + EARLY * 3000 && !before(t.nxt, t.una) && !before(t.max, t.nxt) && far(t.edge, t.next) <= MOST);
            }
        }
    }
}
