// Spec: docs/engine-specs/gdb.md
// Public: GDB's manual, appendix "Remote Protocol": "Packets", "Stop Reply Packets", "General Query Packets", "File-I/O Remote Protocol Extension"
//! What is said with a debugger, from when it joins until it leaves.

use crate::machine::{Kind, Machine, Move, NO_INTERRUPTS, NO_TIME, Processor, Refused, STEP, Stop, Watched};
use crate::packet::{Came, MOST, Reader, hex, unhex, wrap};
use std::collections::{BTreeSet, VecDeque};

/// The most of memory that is read at once: twice this, in digits, is a packet.
const MOST_READ: u64 = 2048;
/// The most of a description at once. All of it could have to be hidden, which takes the double.
const MOST_TEXT: usize = 2045;
/// More is not to debug. Each takes room here and in the machine.
const MOST_BREAKS: usize = 4096;
/// What is over of what the monitor says is left out.
const MOST_SAID: usize = 1 << 20;
/// With more than this to be sent, nothing more is heard.
const MOST_OUT: usize = 256 << 10;

const WRONG: &str = "E22";
const NOT_THERE: &str = "E14";

/// Who a packet speaks of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Who {
    All,
    /// All of one process.
    Process(u32),
    One(usize),
}

pub struct Door {
    reader: Reader,
    /// Packets that wait for the one before to be taken.
    queue: VecDeque<Vec<u8>>,
    /// The last one, until it is taken.
    sent: Option<Vec<u8>>,
    out: Vec<u8>,
    several: bool,
    joined: BTreeSet<u32>,
    /// The one that is looked at, and the one that goes on.
    looks: usize,
    goes: usize,
    /// The next one that `qsThreadInfo` tells.
    listed: usize,
    breaks: BTreeSet<(Kind, u64, u64)>,
    /// Something was asked that is answered with a stop.
    waits: bool,
    physical: bool,
    step: u8,
    /// A request for a file, and whether GDB has it already.
    file: Option<(String, bool)>,
}

fn number(text: &[u8]) -> Option<u64> {
    if text.is_empty() || !text.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    u64::from_str_radix(std::str::from_utf8(text).ok()?, 16).ok()
}

fn halves(text: &[u8], by: u8) -> Option<(&[u8], &[u8])> {
    let at = text.iter().position(|b| *b == by)?;
    Some((&text[..at], &text[at + 1..]))
}

/// An address and a length.
fn place(text: &[u8]) -> Option<(u64, u64)> {
    halves(text, b',').and_then(|(a, b)| number(a).zip(number(b)))
}

fn fits(at: u64, len: u64) -> bool {
    len == 0 || at.checked_add(len - 1).is_some()
}

impl Door {
    /// Somebody has joined: the machine stops, and the first process is theirs.
    pub fn new(m: &mut dyn Machine) -> Self {
        let first = m.processors().iter().map(|p| p.process).find(|p| *p != 0).unwrap_or(1);
        if m.is_running() {
            m.stop();
        }
        Self {
            reader: Reader::default(),
            queue: VecDeque::new(),
            sent: None,
            out: Vec::new(),
            several: false,
            joined: BTreeSet::from([first]),
            looks: 0,
            goes: 0,
            listed: 0,
            breaks: BTreeSet::new(),
            waits: false,
            physical: false,
            step: m.step_bits() & (STEP | NO_INTERRUPTS | NO_TIME),
            file: None,
        }
    }

    /// What is to be sent.
    pub fn out(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.out)
    }

    /// What has come. It takes all of it, unless too much that it has said is still in `out`: then it says how much it took, and the rest is given again.
    pub fn take(&mut self, bytes: &[u8], m: &mut dyn Machine) -> usize {
        for (i, &b) in bytes.iter().enumerate() {
            if self.out.len() > MOST_OUT {
                return i;
            }
            // What is still to be said of the last answer is not a byte that stops it: after a detach it has to go on.
            if m.is_running() && !(self.sent.is_some() && matches!(b, b'+' | b'-')) {
                // Any other byte stops it. Only this one waits to be told.
                self.waits |= b == 3;
                m.stop();
                continue;
            }
            match self.reader.take(b) {
                None | Some(Came::Interrupt) => {}
                Some(Came::Taken) => {
                    self.sent = None;
                    self.next();
                }
                Some(Came::Again) => {
                    if let Some(p) = &self.sent {
                        self.out.extend(p);
                    }
                }
                Some(Came::Bad) => self.out.push(b'-'),
                Some(came) => {
                    // Who asks for another thing has what was before.
                    self.sent = None;
                    self.out.extend(self.queue.drain(..).flatten());
                    self.out.push(b'+');
                    let answer = if let Came::Packet(p) = came { self.answer(&p, m) } else { Some(WRONG.into()) };
                    if let Some(answer) = answer {
                        self.say(answer.as_bytes());
                    }
                }
            }
        }
        bytes.len()
    }

    /// How much there is in `out`.
    pub fn waiting(&self) -> usize {
        self.out.len()
    }

    fn say(&mut self, what: &[u8]) {
        self.queue.push_back(wrap(what));
        self.next();
    }

    fn next(&mut self) {
        if self.sent.is_none()
            && let Some(p) = self.queue.pop_front()
        {
            self.out.extend(&p);
            self.sent = Some(p);
        }
    }

    /// The machine has stopped.
    pub fn stopped(&mut self, why: Stop, m: &mut dyn Machine) {
        if let Some((request, sent @ false)) = &mut self.file {
            *sent = true;
            let request = request.clone();
            self.say(request.as_bytes());
            return;
        }
        if why == Stop::Saving {
            return;
        }
        let all = m.processors();
        if let Stop::Break(n) | Stop::Watch(n, ..) = why
            && all.get(n).is_some_and(|p| self.joined.contains(&p.process))
        {
            (self.looks, self.goes) = (n, n);
        }
        if !std::mem::take(&mut self.waits) {
            return;
        }
        let said = match why {
            Stop::Break(n) => format!("T05thread:{};", self.name(&all, n)),
            Stop::Watch(n, kind, at) => {
                let kind = match kind {
                    Watched::Write => "watch",
                    Watched::Read => "rwatch",
                    Watched::Access => "awatch",
                };
                format!("T05thread:{};{kind}:{at:x};", self.name(&all, n))
            }
            Stop::Asked => "T02".into(),
            Stop::PoweredOff => "T03".into(),
            Stop::Disk => "T11".into(),
            Stop::Watchdog => "T0e".into(),
            Stop::Fault => "T06".into(),
            Stop::Moving => "T18".into(),
            Stop::Saving | Stop::Other => "T8f".into(),
        };
        self.say(said.as_bytes());
    }

    /// The program ends.
    pub fn ended(&mut self, code: u8) {
        self.say(format!("W{code:02x}").as_bytes());
    }

    /// The guest wants a file of the person that debugs. `request` is as GDB reads it, from its `F`. The machine has to stop, and it is sent then.
    pub fn file(&mut self, request: String, m: &mut dyn Machine) -> bool {
        // Hidden, it could take the double.
        if self.file.is_some() || request.len() > MOST / 2 - 4 {
            return false;
        }
        self.file = Some((request, false));
        m.stop();
        true
    }

    /// Whoever joined went away. The machine stays as it was, without the breakpoints of who is not there.
    pub fn left(&mut self, m: &mut dyn Machine) {
        self.clear(m);
        if self.file.take().is_some() {
            m.file_done(-1, Some(5));
        }
    }

    fn clear(&mut self, m: &mut dyn Machine) {
        if !std::mem::take(&mut self.breaks).is_empty() {
            m.clear_breaks();
        }
    }

    fn name(&self, all: &[Processor], n: usize) -> String {
        match all.get(n) {
            Some(p) if self.several => format!("p{:02x}.{:02x}", p.process, n + 1),
            _ => format!("{:02x}", n + 1),
        }
    }

    /// `None`: it is ill made, or there is no such thing among those that are joined.
    fn who(&self, all: &[Processor], text: &[u8]) -> Option<Who> {
        let there = |n: usize| all.get(n).filter(|p| self.joined.contains(&p.process));
        let first = |process: Option<u32>| (0..all.len()).find(|n| there(*n).is_some_and(|p| process.is_none_or(|w| w == p.process)));
        let (process, thread) = match text.strip_prefix(b"p") {
            None => (None, text),
            Some(rest) => {
                let (process, thread) = halves(rest, b'.').unwrap_or((rest, b"-1"));
                match process {
                    b"-1" if thread == b"-1" => return Some(Who::All),
                    b"-1" => return None,
                    // Any of them.
                    _ => (Some(u32::try_from(number(process)?).ok()?).filter(|p| *p != 0), thread),
                }
            }
        };
        if thread == b"-1" {
            return match process {
                None => Some(Who::All),
                Some(p) => first(process).map(|_| Who::Process(p)),
            };
        }
        let n = match usize::try_from(number(thread)?).ok()? {
            0 => first(process)?,
            n => n - 1,
        };
        there(n).filter(|p| process.is_none_or(|w| w == p.process)).map(|_| Who::One(n))
    }

    fn go(&mut self, m: &mut dyn Machine, moves: &[Move]) {
        if moves.iter().any(|m| *m != Move::Stay) {
            self.waits = true;
            m.go(moves, self.step);
        }
    }

    /// `c`, `s` and `C`: with an address, from there.
    fn go_from(&mut self, m: &mut dyn Machine, at: &[u8], how: Move) -> Option<String> {
        if !at.is_empty() {
            let Some(at) = number(at) else { return Some(WRONG.into()) };
            m.go_from(self.goes, at);
        }
        let one = |n| if how == Move::Go || n == self.goes { how } else { Move::Stay };
        let moves: Vec<_> = (0..m.processors().len()).map(one).collect();
        self.go(m, &moves);
        None
    }

    fn each_goes(&mut self, m: &mut dyn Machine, all: &[Processor], text: &[u8]) -> Option<String> {
        let mut moves = vec![None; all.len()];
        for one in text.split(|b| *b == b';') {
            let (what, who) = halves(one, b':').map_or((one, None), |(a, b)| (a, Some(b)));
            let how = match what {
                b"c" => Move::Go,
                b"s" => Move::Step,
                [b'C', signal @ ..] if number(signal).is_some() => Move::Go,
                [b'S', signal @ ..] if number(signal).is_some() => Move::Step,
                _ => return Some(WRONG.into()),
            };
            let Some(who) = who.map_or(Some(Who::All), |w| self.who(all, w)) else { return Some(WRONG.into()) };
            for (n, p) in all.iter().enumerate() {
                let named = match who {
                    Who::All => self.joined.contains(&p.process),
                    Who::Process(w) => w == p.process,
                    Who::One(w) => w == n,
                };
                if named {
                    moves[n].get_or_insert(how);
                }
            }
        }
        let moves: Vec<_> = moves.into_iter().map(|m| m.unwrap_or(Move::Stay)).collect();
        self.go(m, &moves);
        None
    }

    fn answer(&mut self, packet: &[u8], m: &mut dyn Machine) -> Option<String> {
        let all = m.processors();
        for n in [&mut self.looks, &mut self.goes] {
            // The one that was chosen may have gone.
            if all.get(*n).is_none_or(|p| p.process == 0) {
                let joined = all.iter().position(|p| self.joined.contains(&p.process));
                let Some(other) = joined.or_else(|| all.iter().position(|p| p.process != 0)) else {
                    // There is nothing to look at.
                    return Some(NOT_THERE.into());
                };
                *n = other;
            }
        }
        let ok = || Some("OK".to_string());
        let wrong = || Some(WRONG.to_string());
        let Some((&what, rest)) = packet.split_first() else { return Some(String::new()) };
        match what {
            b'?' => {
                self.clear(m);
                Some(format!("T05thread:{};", self.name(&all, self.looks)))
            }
            b'!' => ok(),
            b'g' => {
                let main: Vec<_> = m.description(self.looks).main().iter().map(|r| (r.number, r.bytes)).collect();
                let mut text = String::new();
                for (number, bytes) in main {
                    let mut b = vec![0; bytes];
                    if !m.register(self.looks, number, &mut b) {
                        b.fill(0);
                    }
                    text += &hex(&b);
                }
                Some(text)
            }
            b'G' => {
                let Some(data) = unhex(rest) else { return wrong() };
                let (mut left, mut now) = (&data[..], Vec::new());
                for r in m.description(self.looks).main() {
                    if left.is_empty() {
                        break;
                    }
                    // Half a register is nothing.
                    let Some((one, rest)) = left.split_at_checked(r.bytes) else { return wrong() };
                    now.push((r.number, one));
                    left = rest;
                }
                for (number, one) in now {
                    m.set_register(self.looks, number, one);
                }
                ok()
            }
            b'p' => {
                let there = number(rest).and_then(|n| m.description(self.looks).register(usize::try_from(n).ok()?).map(|r| (r.number, r.bytes)));
                let Some((n, bytes)) = there else { return Some(NOT_THERE.into()) };
                let mut b = vec![0; bytes];
                Some(if m.register(self.looks, n, &mut b) { hex(&b) } else { NOT_THERE.into() })
            }
            b'P' => {
                let Some((n, data)) = halves(rest, b'=').and_then(|(n, d)| number(n).zip(unhex(d))) else { return wrong() };
                let there = usize::try_from(n).ok().and_then(|n| m.description(self.looks).register(n)).map(|r| (r.number, r.bytes));
                if let Some((n, bytes)) = there {
                    if data.len() != bytes {
                        return wrong();
                    }
                    m.set_register(self.looks, n, &data);
                }
                ok()
            }
            b'm' => {
                let Some((at, len)) = place(rest).filter(|(_, len)| *len <= MOST_READ) else { return wrong() };
                let mut b = vec![0; len as usize];
                let there = fits(at, len) && (len == 0 || m.read(self.looks, self.physical, at, &mut b));
                Some(if there { hex(&b) } else { NOT_THERE.into() })
            }
            b'M' => {
                let Some((head, data)) = halves(rest, b':') else { return wrong() };
                let Some(((at, len), data)) = place(head).zip(unhex(data)) else { return wrong() };
                if data.len() as u64 != len {
                    return wrong();
                }
                if fits(at, len) && (len == 0 || m.write(self.looks, self.physical, at, &data)) { ok() } else { Some(NOT_THERE.into()) }
            }
            b'Z' | b'z' => self.set_break(what == b'Z', rest, m),
            b'c' => self.go_from(m, rest, Move::Go),
            b's' => self.go_from(m, rest, Move::Step),
            b'C' => {
                let (signal, at) = halves(rest, b';').unwrap_or((rest, b""));
                // No processor takes a signal, so whichever it is it goes on.
                if number(signal).is_none() { wrong() } else { self.go_from(m, at, Move::Go) }
            }
            b'H' => {
                let Some((&of, id)) = rest.split_first() else { return wrong() };
                match (of, self.who(&all, id)) {
                    (b'c' | b'g', Some(Who::All | Who::Process(_))) => {}
                    (b'c', Some(Who::One(n))) => self.goes = n,
                    (b'g', Some(Who::One(n))) => self.looks = n,
                    _ => return wrong(),
                }
                ok()
            }
            b'T' => {
                if matches!(self.who(&all, rest), Some(Who::One(_))) {
                    ok()
                } else {
                    wrong()
                }
            }
            b'D' => {
                let process = match rest {
                    [] => Some(all[self.looks].process),
                    [b';', n @ ..] => number(n).and_then(|n| u32::try_from(n).ok()),
                    _ => None,
                };
                if !process.is_some_and(|p| self.joined.remove(&p)) {
                    return wrong();
                }
                if let Some(first) = all.iter().position(|p| self.joined.contains(&p.process)) {
                    for n in [&mut self.looks, &mut self.goes] {
                        if process == Some(all[*n].process) {
                            *n = first;
                        }
                    }
                } else {
                    self.clear(m);
                    m.go(&vec![Move::Go; all.len()], self.step);
                }
                ok()
            }
            b'k' => {
                m.end();
                None
            }
            b'b' => match rest {
                b"s" | b"c" => {
                    if !m.goes_back() {
                        return wrong();
                    }
                    self.waits = true;
                    if m.back(rest == b"c") {
                        return None;
                    }
                    self.waits = false;
                    wrong()
                }
                _ => Some(String::new()),
            },
            b'F' => self.file_came(rest, m),
            b'v' => self.long(rest, m, &all),
            b'q' | b'Q' => self.asked(packet, m, &all),
            _ => Some(String::new()),
        }
    }

    fn set_break(&mut self, set: bool, text: &[u8], m: &mut dyn Machine) -> Option<String> {
        let wrong = || Some(WRONG.to_string());
        let Some((kind, rest)) = halves(text, b',') else { return wrong() };
        // After a `;` come conditions, which nobody was told that we have.
        let Some((at, len)) = place(rest).filter(|(at, len)| fits(*at, *len)) else { return wrong() };
        let kind = match kind {
            b"0" => Kind::Program,
            b"1" => Kind::Hardware,
            b"2" => Kind::Write,
            b"3" => Kind::Read,
            b"4" => Kind::Access,
            _ => return Some(String::new()),
        };
        let one = (kind, at, len);
        // To ask twice is the same as once.
        let done = if set == self.breaks.contains(&one) {
            Ok(())
        } else if !set {
            self.breaks.remove(&one);
            m.clear_break(kind, at, len)
        } else if self.breaks.len() >= MOST_BREAKS {
            Err(Refused::Failed)
        } else {
            m.set_break(self.looks, kind, at, len).inspect(|()| {
                self.breaks.insert(one);
            })
        };
        match done {
            Ok(()) => Some("OK".into()),
            Err(Refused::Unknown) => Some(String::new()),
            Err(Refused::Failed) => wrong(),
        }
    }

    fn long(&mut self, text: &[u8], m: &mut dyn Machine, all: &[Processor]) -> Option<String> {
        if text == b"Cont?" {
            return Some("vCont;c;C;s;S".into());
        }
        if let Some(rest) = text.strip_prefix(b"Cont;") {
            return self.each_goes(m, all, rest);
        }
        if let Some(process) = text.strip_prefix(b"Attach;") {
            let process = number(process).and_then(|p| u32::try_from(p).ok()).filter(|p| *p != 0);
            let Some(first) = process.and_then(|w| all.iter().position(|p| p.process == w)) else { return Some(WRONG.into()) };
            self.joined.insert(all[first].process);
            (self.looks, self.goes) = (first, first);
            return Some(format!("T05thread:{};", self.name(all, first)));
        }
        if text.starts_with(b"Kill;") {
            m.end();
            return Some("OK".into());
        }
        Some(String::new())
    }

    fn asked(&mut self, text: &[u8], m: &mut dyn Machine, all: &[Processor]) -> Option<String> {
        let is = |name: &[u8]| text.strip_prefix(name).filter(|rest| rest.is_empty() || rest[0] == b':');
        let ok = || Some("OK".to_string());
        let wrong = || Some(WRONG.to_string());
        if let Some(rest) = is(b"qSupported") {
            self.several = rest.get(1..).unwrap_or_default().split(|b| *b == b';').any(|f| f == b"multiprocess+");
            let back = if m.goes_back() { ";ReverseStep+;ReverseContinue+" } else { "" };
            return Some(format!("PacketSize={MOST:x};qXfer:features:read+{back};vContSupported+;multiprocess+"));
        }
        if text == b"qfThreadInfo" || text == b"qsThreadInfo" {
            let from = if text[1] == b'f' { 0 } else { self.listed };
            let next = (from..all.len()).find(|n| self.joined.contains(&all[*n].process));
            self.listed = next.map_or(all.len(), |n| n + 1);
            return Some(next.map_or("l".into(), |n| format!("m{}", self.name(all, n))));
        }
        if text == b"qC" {
            let process = all[self.looks].process;
            let first = all.iter().position(|p| p.process == process).unwrap_or(self.looks);
            return Some(format!("QC{}", self.name(all, first)));
        }
        if let Some(id) = text.strip_prefix(b"qThreadExtraInfo,") {
            let Some(Who::One(n)) = self.who(all, id) else { return wrong() };
            let p = &all[n];
            let halted = if p.halted { "halted " } else { "running" };
            let several = all.iter().any(|o| o.process != 0 && o.process != p.process);
            let said = if several { format!("{} {} [{halted}]", p.model, p.name) } else { format!("CPU#{n} [{halted}]") };
            return Some(hex(said.as_bytes()));
        }
        if is(b"qAttached").is_some() {
            return Some("1".into());
        }
        if let Some(order) = text.strip_prefix(b"qRcmd,") {
            let Some(order) = unhex(order).and_then(|o| String::from_utf8(o).ok()) else { return wrong() };
            let said = m.order(&order);
            for piece in said.as_bytes()[..said.len().min(MOST_SAID)].chunks(MOST_TEXT) {
                self.say(format!("O{}", hex(piece)).as_bytes());
            }
            return ok();
        }
        if let Some(rest) = text.strip_prefix(b"qXfer:features:read:") {
            let Some((name, rest)) = halves(rest, b':') else { return wrong() };
            let Some(text) = std::str::from_utf8(name).ok().and_then(|n| m.description(self.looks).text(n)) else { return Some("E00".into()) };
            let Some((from, len)) = place(rest) else { return wrong() };
            let Some(left) = usize::try_from(from).ok().and_then(|f| text.as_bytes().get(f..)) else { return wrong() };
            let now = &left[..left.len().min(MOST_TEXT).min(usize::try_from(len).unwrap_or(MOST_TEXT))];
            // They have no more than ASCII, or they would not have been taken as a description.
            return Some(format!("{}{}", if now.len() < left.len() { 'm' } else { 'l' }, String::from_utf8_lossy(now)));
        }
        let bits = m.step_bits() & (STEP | NO_INTERRUPTS | NO_TIME);
        // GDB's own way to write it has a colon, and that of people an equals sign.
        let value = |name: &[u8]| {
            let rest = text.strip_prefix(name).filter(|r| matches!(r.first(), Some(b'=' | b':')))?;
            number(rest[1..].strip_prefix(b"0x").unwrap_or(&rest[1..]))
        };
        match text {
            b"qqemu.sstepbits" => {
                let all = [("ENABLE", STEP), ("NOIRQ", NO_INTERRUPTS), ("NOTIMER", NO_TIME)];
                let has: Vec<_> = all.iter().filter(|(_, b)| bits & b != 0).map(|(n, b)| format!("{n}={b:x}")).collect();
                Some(has.join(","))
            }
            b"qqemu.sstep" => Some(format!("0x{:x}", self.step)),
            b"qqemu.PhyMemMode" => Some(u8::from(self.physical).to_string()),
            b"qqemu.Supported" => Some("sstepbits;sstep;PhyMemMode".into()),
            _ if text.starts_with(b"Qqemu.sstep") => match value(b"Qqemu.sstep") {
                Some(v) if v & !u64::from(bits) == 0 => {
                    self.step = v as u8;
                    ok()
                }
                _ => wrong(),
            },
            _ if text.starts_with(b"Qqemu.PhyMemMode") => match value(b"Qqemu.PhyMemMode") {
                Some(v) => {
                    self.physical = v != 0;
                    ok()
                }
                None => wrong(),
            },
            _ => Some(String::new()),
        }
    }

    /// `RESULT[,ERROR[,C]]`
    fn file_came(&mut self, text: &[u8], m: &mut dyn Machine) -> Option<String> {
        if !matches!(self.file, Some((_, true))) {
            return Some(WRONG.into());
        }
        let mut parts = text.split(|b| *b == b',');
        let first = parts.next().unwrap_or_default();
        let (minus, digits) = first.strip_prefix(b"-").map_or((false, first), |d| (true, d));
        let Some(result) = number(digits).and_then(|n| i64::try_from(n).ok()) else { return Some(WRONG.into()) };
        let (error, stops) = match (parts.next(), parts.next()) {
            (None, _) => (None, false),
            (Some(b"C"), None) => (None, true),
            (Some(e), c) => match number(e).and_then(|e| u32::try_from(e).ok()) {
                Some(e) => (Some(e).filter(|e| *e != 0), c.is_some_and(|c| c.starts_with(b"C"))),
                None => return Some(WRONG.into()),
            },
        };
        self.file = None;
        m.file_done(if minus { -result } else { result }, error);
        if stops {
            self.waits = false;
            return Some("T02".into());
        }
        // Whoever said that it goes on still waits for its stop.
        let moves = vec![Move::Go; m.processors().len()];
        self.go(m, &moves);
        None
    }
}

#[cfg(test)]
mod tests;
