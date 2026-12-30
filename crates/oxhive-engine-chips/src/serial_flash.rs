// Spec: docs/engine-specs/spi-flash.md
// Public: the data sheets of the chips; JEDEC JESD216, Serial Flash Discoverable Parameters
//! A memory that is spoken to a byte at a time, over SPI. **It is no device: the controller that has it keeps it**, since who gives a byte takes another one at once.
//!
//! What it has is in a memory of the engine, and all is done at once. What changes is told to the controller, that has `Drive` to put it where it lasts.
//!
//! Not as the original: an erase takes the piece where its address is, never one byte beyond it, and one of a size that the model does not have, or of a protected sector, is not done.
use oxhive_engine_base::{Answer, Ask, Cx, Fifo, Memory, Part, Refused, Request, choice, state};

pub mod models;

pub struct Model {
    pub name: &'static str,
    /// What it says that it is.
    pub id: &'static [u8],
    /// In bytes.
    pub size: u32,
    /// 0: it needs no erase before a write.
    pub sector: u32,
    /// Bit 0, it erases 4 KiB; bit 1, 32 KiB.
    pub small: u8,
    /// How many chips there are inside.
    pub dies: u8,
    pub table: Option<&'static models::Table>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Maker {
    Spansion,
    Micron,
    Issi,
    Sst,
    Macronix,
    Winbond,
    Other,
}

impl Model {
    pub fn called(name: &str) -> Option<&'static Model> {
        models::MODELS.iter().find(|m| m.name == name)
    }
    fn maker(&self) -> Maker {
        match self.id.first() {
            Some(0x01) => Maker::Spansion,
            Some(0x20) => Maker::Micron,
            Some(0x9d) => Maker::Issi,
            Some(0xbf) => Maker::Sst,
            Some(0xc2) => Maker::Macronix,
            Some(0xef) => Maker::Winbond,
            _ => Maker::Other,
        }
    }
    /// It has a fourth bit of protection, and one that says from which end.
    fn from_both_ends(&self) -> bool {
        self.name == "n25q256a"
    }
    /// The parameters that it says of itself.
    fn says(&self, at: u32) -> u8 {
        let Some(t) = self.table else { return 0xff };
        let at = at % u32::from(t.len);
        let piece = t.pieces.iter().find(|(from, _)| u32::from(*from) == at & !15);
        piece.map_or(0xff, |(_, bytes)| bytes.to_be_bytes()[(at & 15) as usize])
    }
}

/// What is set in one that is soldered, before anybody speaks to it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Kept {
    /// Of Micron.
    pub config: u16,
    /// The four of Spansion.
    pub spansion: [u8; 4],
}
impl Default for Kept {
    fn default() -> Self {
        Kept { config: 0x8fff, spansion: [0, 8, 2, 0x10] }
    }
}

/// How one is made.
#[derive(Clone)]
pub struct Setup {
    pub model: &'static Model,
    pub kept: Kept,
    /// As long as its model says, or longer.
    pub contents: Memory,
    /// If not, what is written there is only lost: nobody who has the same contents sees it.
    pub writable: bool,
    /// There is a drive that has to have it too.
    pub lasts: bool,
}
impl Setup {
    /// One that nobody has written yet, and that lasts as long as the machine.
    pub fn empty(model: &'static Model) -> Result<Setup, Refused> {
        let contents = Memory::new(vec![Part { start: 0, len: model.size.into(), file: None, read_only: false }])?;
        let piece = [0xff; 4096];
        for at in (0..model.size).step_by(piece.len()) {
            contents.write(at.into(), &piece).map_err(|_| Refused::new("a flash without memory for all of it"))?;
        }
        Ok(Setup { model, kept: Kept::default(), contents, writable: true, lasts: false })
    }
}

choice! {
    /// What the next byte is.
    pub enum Phase {
        Order = 0,
        /// What the order needs before it is done.
        Needs = 1,
        /// It is told what the memory has.
        Reads = 2,
        Programs = 3,
        /// It is told what is in `answer`.
        Answers = 4,
        /// The parameters, one after the other.
        Says = 5,
        /// Nobody looks at it until it is let go.
        Nothing = 6,
    }
}

state! {
    pub struct FlashState: "m25p80", version 1 {
        chosen: bool,
        phase: Phase,
        order: u8,
        /// How many bytes come after the order, and those that have come.
        needs: u8,
        got: Fifo<16>,
        answer: Fifo<16>,
        /// The next one of the answer, and whether it begins again at its end.
        next: u8,
        again: bool,
        at: u32,
        writing: bool,
        /// Its addresses have 4 bytes.
        wide: bool,
        /// The high byte of an address of 3.
        high: u8,
        /// It speaks by four wires.
        four: bool,
        /// The bits of protection, where they are in its state, and the one that closes it.
        guards: u8,
        /// Of SST: it goes on programming byte by byte.
        goes_on: bool,
        /// Micron: the configuration that is kept, that of now and the wider one. Macronix: the second.
        kept: u16,
        config: u8,
        wider: u8,
        /// 0x66 came last.
        may_reset: bool,
        /// The line that closes it is high.
        open: bool,
    }
}

/// The bits of protection.
const GUARDS: u8 = 0x1c;
const CLOSED: u8 = 0x80;

/// One in its place.
pub struct Flash {
    pub setup: Setup,
}

impl Flash {
    pub fn new(setup: Setup) -> Result<Flash, Refused> {
        if !setup.contents.inside(0, setup.model.size.into(), setup.writable) {
            return Err(Refused::new(format!("{}: there are not {} bytes for it", setup.model.name, setup.model.size)));
        }
        Ok(Flash { setup })
    }
    fn model(&self) -> &'static Model {
        self.setup.model
    }

    /// As it is when it is turned on. What it has in its memory stays.
    pub fn new_state(&self) -> FlashState {
        let (maker, k) = (self.model().maker(), self.setup.kept);
        let mut s = FlashState {
            chosen: false,
            phase: Phase::Order,
            order: 0,
            needs: 0,
            got: Fifo::new(),
            answer: Fifo::new(),
            next: 0,
            again: false,
            at: 0,
            writing: false,
            wide: false,
            high: 0,
            four: false,
            guards: 0,
            goes_on: false,
            kept: k.config,
            config: 0,
            wider: 0,
            may_reset: false,
            open: true,
        };
        self.reset(&mut s, maker);
        s
    }
    fn reset(&self, s: &mut FlashState, maker: Maker) {
        (s.writing, s.wide, s.high, s.four, s.goes_on, s.config, s.wider) = (false, false, 0, false, false, 0, 0);
        match maker {
            Maker::Micron => {
                let kept = s.kept;
                s.config = ((kept >> 12) << 4) as u8 | 3 | if kept >> 9 & 7 == 7 { 8 } else { 0 };
                s.wider = 0x1f | ((kept >> 2 & 3) << 6) as u8;
                s.wide = kept & 1 == 0;
                if kept & 2 == 0 {
                    s.high = ((self.model().size - 1) >> 24) as u8;
                }
            }
            Maker::Macronix => s.config = 7,
            Maker::Spansion => {
                s.four = self.setup.kept.spansion[0] & 1 != 0;
                s.wide = self.setup.kept.spansion[1] & 0x80 != 0;
            }
            _ => {}
        }
    }
    /// Whether this can be, in this chip.
    pub fn check(&self, s: &FlashState) -> bool {
        usize::from(s.needs) <= 16 && s.at < self.model().size && usize::from(s.next) <= s.answer.len() && (s.phase != Phase::Answers || !s.answer.is_empty())
    }

    pub fn choose(&self, s: &mut FlashState, on: bool) {
        if on == s.chosen {
            return;
        }
        s.chosen = on;
        if !on && s.phase == Phase::Needs && s.order == 0x01 && !s.got.is_empty() {
            // A state may come with one byte or with two.
            self.write_status(s);
        }
        s.phase = Phase::Order;
        (s.got, s.answer, s.next, s.again) = (Fifo::new(), Fifo::new(), 0, false);
    }

    pub fn is_chosen(s: &FlashState) -> bool {
        s.chosen
    }

    /// By how many it speaks.
    fn wires(&self, s: &FlashState) -> u8 {
        match self.model().maker() {
            Maker::Micron if s.wider & 0x80 == 0 => 4,
            Maker::Micron if s.wider & 0x40 == 0 => 2,
            _ if s.four => 4,
            _ => 1,
        }
    }
    fn status(&self, s: &FlashState) -> u8 {
        let four = matches!(self.model().maker(), Maker::Macronix | Maker::Issi) && s.four || self.model().maker() == Maker::Sst && s.goes_on;
        s.guards | u8::from(s.writing) << 1 | u8::from(four) << 6
    }
    fn write_status(&self, s: &mut FlashState) {
        let (maker, got) = (self.model().maker(), s.got.clone());
        let got = got.as_slice();
        let Some(first) = got.first().copied() else { return };
        // With the line low, what is closed stays so.
        if !s.writing || s.guards & CLOSED != 0 && !s.open {
            return;
        }
        s.guards = first & (GUARDS | CLOSED | if self.model().from_both_ends() { 0x60 } else { 0 });
        if matches!(maker, Maker::Macronix | Maker::Issi) {
            s.four = first & 0x40 != 0;
        }
        if let Some(second) = got.get(1) {
            match maker {
                Maker::Spansion | Maker::Winbond => s.four = second & 2 != 0,
                Maker::Macronix => (s.config, s.wide) = (*second, second & 0x20 != 0),
                _ => {}
            }
        }
        s.writing = false;
    }

    /// From where to where nobody can write.
    fn guarded(&self, s: &FlashState) -> std::ops::Range<u32> {
        let m = self.model();
        let both = m.from_both_ends();
        let n = s.guards >> 2 & 7 | if both { s.guards >> 6 & 1 } else { 0 } << 3;
        if n == 0 || m.sector == 0 {
            return 0..0;
        }
        let len = u64::from(m.sector).checked_shl(u32::from(n) - 1).map_or(m.size, |l| l.min(m.size.into()) as u32);
        if both && s.guards & 0x20 != 0 { 0..len } else { m.size - len..m.size }
    }
    fn erase(&self, s: &FlashState, len: u32, drive: &mut Drive) {
        let m = self.model();
        let has = match len {
            0 => return,
            0x1000 => m.small & 1 != 0 || m.sector == len,
            0x8000 => m.small & 2 != 0 || m.sector == len,
            _ => true,
        };
        let len = len.min(m.size);
        let from = s.at / len * len;
        let guarded = self.guarded(s);
        if !s.writing || !has || from < guarded.end && guarded.start < from + len {
            return;
        }
        if self.setup.writable {
            drive.again();
            drive.changes(&self.setup, from, len);
            let clear = [0xff; 4096];
            for at in (from..from + len).step_by(clear.len()) {
                // It is inside, and a piece may be shorter.
                let _ = self.setup.contents.write(at.into(), &clear[..clear.len().min((from + len - at) as usize)]);
            }
        }
    }
    fn program(&self, s: &FlashState, byte: u8, drive: &mut Drive) {
        if !s.writing || !self.setup.writable || self.guarded(s).contains(&s.at) {
            return;
        }
        let old = self.at(s.at);
        let new = if self.model().sector == 0 { byte } else { old & byte };
        drive.again();
        if new != old {
            drive.changes(&self.setup, s.at, 1);
            // It is inside.
            let _ = self.setup.contents.write(s.at.into(), &[new]);
        }
    }
    fn at(&self, at: u32) -> u8 {
        let mut b = [0xff];
        // It is inside: `at` always is of its size.
        let _ = self.setup.contents.read(at.into(), &mut b);
        b[0]
    }

    /// How many bytes an address has with this order.
    fn address(&self, s: &FlashState, order: u8) -> u8 {
        match order {
            _ if self.model().id.is_empty() => 2,
            0x13 | 0x0c | 0x3c | 0x6c | 0xbc | 0xec | 0x12 | 0x34 | 0x3e | 0x21 | 0x5c | 0xdc => 4,
            _ if s.wide => 4,
            _ => 3,
        }
    }
    /// And how many bytes go by after it before the data.
    fn waits(&self, s: &FlashState, order: u8) -> u8 {
        let kind = match order {
            0xbb | 0xbc => 1,
            0xeb | 0xec => 2,
            _ => 0,
        };
        match self.model().maker() {
            Maker::Other => 0,
            Maker::Sst => [1, 0, 0][kind],
            Maker::Issi => [1, 1, 3][kind],
            Maker::Winbond => [8, 1, 5][kind],
            Maker::Micron => match s.config >> 4 {
                0 | 0xf if kind == 2 || self.wires(s) == 4 => 10,
                0 | 0xf => 8,
                n => n,
            },
            Maker::Macronix => match (kind, s.config >> 6) {
                (0, 1) => 6,
                (0, _) => 8,
                (1, 1) => 6,
                (1, 2) => 8,
                (1, _) => 4,
                (_, 1) => 4,
                (_, 2) => 8,
                _ => 6,
            },
            Maker::Spansion => (self.setup.kept.spansion[1] & 0xf) + u8::from(kind != 0),
        }
    }

    /// What it answers to a byte. One that nobody has chosen says nothing.
    pub fn transfer(&self, s: &mut FlashState, byte: u8, drive: &mut Drive) -> u8 {
        if !s.chosen {
            return 0;
        }
        let size = self.model().size;
        match s.phase {
            Phase::Order => {
                self.order(s, byte, drive);
                0
            }
            Phase::Needs => {
                s.got.push(byte);
                if s.got.len() >= usize::from(s.needs) {
                    self.ready(s, drive);
                }
                0
            }
            Phase::Reads => {
                let b = self.at(s.at);
                s.at = (s.at + 1) % size;
                b
            }
            Phase::Programs => {
                self.program(s, byte, drive);
                s.at = (s.at + 1) % size;
                0
            }
            Phase::Says => {
                let b = self.model().says(s.at);
                s.at = (s.at + 1) % size;
                b
            }
            Phase::Answers => {
                let b = s.answer.as_slice().get(usize::from(s.next)).copied().unwrap_or(0);
                s.next += 1;
                if usize::from(s.next) >= s.answer.len() {
                    s.next = 0;
                    if !s.again {
                        s.phase = Phase::Nothing;
                    }
                }
                b
            }
            Phase::Nothing => 0,
        }
    }
    fn say(s: &mut FlashState, bytes: &[u8], again: bool) {
        (s.phase, s.answer, s.next, s.again) = (Phase::Answers, Fifo::of(bytes), 0, again);
    }
    fn need(s: &mut FlashState, bytes: u8) {
        (s.phase, s.needs, s.got) = (Phase::Needs, bytes, Fifo::new());
    }

    fn order(&self, s: &mut FlashState, order: u8, drive: &mut Drive) {
        let maker = self.model().maker();
        let may_reset = std::mem::take(&mut s.may_reset);
        s.order = order;
        s.phase = Phase::Nothing;
        if s.goes_on && !matches!(order, 0xad | 0x04 | 0x05) {
            return;
        }
        match (order, maker) {
            (0x9f, Maker::Micron) if self.wires(s) != 1 => {}
            (0x9f, _) => {
                let mut id = [0; 6];
                self.model().id.iter().zip(&mut id).for_each(|(from, to)| *to = *from);
                Flash::say(s, &id, false);
            }
            (0x03 | 0x13 | 0x02 | 0x12 | 0xa2 | 0x32 | 0x34 | 0x3e | 0x20 | 0x21 | 0x52 | 0x5c | 0xd8 | 0xdc | 0xc4, _) => Flash::need(s, self.address(s, order)),
            (0x0b | 0x0c | 0x3b | 0x3c | 0x6b | 0x6c | 0xbb | 0xbc | 0xeb | 0xec, _) => Flash::need(s, self.address(s, order) + self.waits(s, order)),
            (0xc7 | 0x60, _) => {
                let was = std::mem::replace(&mut s.at, 0);
                self.erase(s, self.model().size, drive);
                s.at = was;
            }
            (0x06, _) => s.writing = true,
            (0x04, _) => (s.writing, s.goes_on) = (false, false),
            (0x05, _) => Flash::say(s, &[self.status(s)], true),
            (0x01, Maker::Spansion | Maker::Macronix | Maker::Winbond) => Flash::need(s, 2),
            (0x01, _) => Flash::need(s, 1),
            (0x31, Maker::Winbond) => Flash::need(s, 1),
            (0x35, Maker::Spansion | Maker::Winbond) => Flash::say(s, &[u8::from(s.four) << 1], false),
            (0x35, Maker::Macronix) => s.four = true,
            (0xf5, _) => s.four = false,
            (0x15, _) => Flash::say(s, &[s.config & !0x20 | u8::from(s.wide) << 5], false),
            (0xb7, _) => s.wide = true,
            (0xe9, _) => s.wide = false,
            (0xc8 | 0x16, _) => Flash::say(s, &[s.high], false),
            (0xc5 | 0x17, _) => Flash::need(s, 1),
            (0x70, Maker::Micron) => Flash::say(s, &[0x80 | u8::from(s.wide)], true),
            (0xb5, Maker::Micron) => Flash::say(s, &s.kept.to_le_bytes(), false),
            (0x85, Maker::Micron) => Flash::say(s, &[s.config], false),
            (0x65, Maker::Micron) => Flash::say(s, &[s.wider], false),
            (0xb1, Maker::Micron) => Flash::need(s, 2),
            (0x81 | 0x61, Maker::Micron) => Flash::need(s, 1),
            (0x66, _) => s.may_reset = true,
            (0x99, _) if may_reset => self.reset(s, maker),
            (0x5a, _) if self.model().table.is_some() => Flash::need(s, 4),
            (0x90 | 0xab, Maker::Sst) => Flash::need(s, 3),
            (0xad, Maker::Sst) => {
                if s.goes_on {
                    s.phase = Phase::Programs;
                } else {
                    Flash::need(s, 3);
                }
            }
            _ => Flash::say(s, &[0], true),
        }
    }

    /// All that the order needs has come.
    fn ready(&self, s: &mut FlashState, drive: &mut Drive) {
        let (m, order) = (self.model(), s.order);
        let got = s.got.clone();
        let got = got.as_slice();
        s.phase = Phase::Nothing;
        let number = |bytes: &[u8]| bytes.iter().fold(0_u32, |n, b| n << 8 | u32::from(*b));
        let first = got.first().copied().unwrap_or(0);
        match order {
            0x01 => return self.write_status(s),
            0x31 => {
                if s.writing {
                    (s.four, s.writing) = (first & 2 != 0, false);
                }
                return;
            }
            0xc5 | 0x17 => {
                s.high = first;
                return;
            }
            0xb1 | 0x81 | 0x61 => {
                if s.writing {
                    match order {
                        0xb1 => s.kept = u16::from_le_bytes([first, got.get(1).copied().unwrap_or(0)]),
                        0x81 => s.config = first,
                        _ => s.wider = first,
                    }
                }
                return;
            }
            0x5a => {
                (s.at, s.phase) = (number(&got[..3.min(got.len())]) % m.size, Phase::Says);
                return;
            }
            0x90 | 0xab => {
                let id = [m.id.first(), m.id.get(2)].map(|b| b.copied().unwrap_or(0));
                return Flash::say(s, &if got.last().is_some_and(|l| l & 1 != 0) { [id[1], id[0]] } else { id }, true);
            }
            _ => {}
        }
        let len = self.address(s, order);
        let mut at = number(&got[..usize::from(len).min(got.len())]);
        if len == 3 {
            at |= u32::from(s.high) << 24;
        }
        s.at = at % m.size;
        match order {
            0x20 | 0x21 => self.erase(s, 0x1000, drive),
            0x52 | 0x5c => self.erase(s, 0x8000, drive),
            0xd8 | 0xdc => self.erase(s, m.sector, drive),
            0xc4 if m.dies > 1 => self.erase(s, m.size / u32::from(m.dies), drive),
            0xc4 => {}
            0x02 | 0x12 | 0xa2 | 0x32 | 0x34 | 0x3e => s.phase = Phase::Programs,
            0xad => {
                s.goes_on = s.writing;
                s.phase = Phase::Programs;
            }
            _ => s.phase = Phase::Reads,
        }
    }
    /// The line that closes its state. High, it does nothing.
    pub fn protect(&self, s: &mut FlashState, high: bool) {
        s.open = high;
    }
    /// What is asked of it by a name: whether writing is open.
    pub fn is_writing(s: &FlashState) -> bool {
        s.writing
    }
    pub fn set_writing(s: &mut FlashState, on: bool) {
        s.writing = on;
    }
}

/// How many writes may wait for a drive in their order. A guest that writes faster than that loses the order, and not what it wrote.
const WAITS: usize = 256;
/// How many bytes of before may be kept for them.
const BEFORE: usize = 1 << 20;
/// The longest write that is sent.
const PIECE: u32 = 64 << 10;

state! {
    /// What still has to go to the drive of a flash, in its order: a write is not sent until the one before has been answered, and the guest does not wait for it. So what a power cut leaves is what there was at some moment before.
    pub struct Drive: "serial-flash-drive", version 1 {
        /// The first of `waiting` is on its way.
        going: Option<Ask>,
        waiting: Vec<Waits>,
        /// The drive could not be written: with the next write it is tried again.
        failed: bool,
    }
}
state! {
    pub struct Waits: "serial-flash-write", version 1 {
        at: u32,
        len: u32,
        /// What was there then, if somebody has written over it since. Empty: what there is now.
        bytes: Vec<u8>,
    }
}
impl Waits {
    fn end(&self) -> u32 {
        self.at + self.len
    }
}

impl Default for Drive {
    fn default() -> Self {
        Drive::new()
    }
}

impl Drive {
    pub const fn new() -> Drive {
        Drive { going: None, waiting: Vec::new(), failed: false }
    }
    /// These bytes are about to change. Those that wait keep what they had, if others were written after them.
    fn changes(&mut self, flash: &Setup, at: u32, len: u32) {
        if !flash.lasts || len == 0 {
            return;
        }
        let end = at + len;
        let last = self.waiting.len().wrapping_sub(1);
        let mut before: usize = self.waiting.iter().map(|w| w.bytes.len()).sum();
        let grows = |w: &Waits, n: usize| n == last && w.bytes.is_empty() && !(n == 0 && self.going.is_some());
        let mut lost = false;
        for n in 0..self.waiting.len() {
            let w = &self.waiting[n];
            if w.bytes.is_empty() && w.at < end && at < w.end() && !grows(w, n) {
                before += w.len as usize;
                lost |= before > BEFORE;
                if lost {
                    break;
                }
                let mut bytes = vec![0; w.len as usize];
                // It is inside: it was written there.
                let _ = flash.contents.read(w.at.into(), &mut bytes);
                self.waiting[n].bytes = bytes;
            }
        }
        if let Some(w) = self.waiting.last().filter(|w| grows(w, last))
            && at <= w.end()
            && w.at <= end
        {
            // One that touches the last one goes with it.
            let (from, to) = (w.at.min(at), w.end().max(end));
            self.waiting[last] = Waits { at: from, len: to - from, bytes: Vec::new() };
        } else {
            self.waiting.push(Waits { at, len, bytes: Vec::new() });
        }
        if lost || self.waiting.len() > WAITS {
            // All of it goes, after the one that is on its way.
            self.waiting.truncate(self.going.is_some().into());
            if lost && self.waiting.first().is_some_and(|w| w.bytes.is_empty()) {
                // That one would be sent again after a move: it may say what there is now, since the whole comes behind.
                self.waiting[0].len = self.waiting[0].len.min(PIECE);
            }
            self.waiting.push(Waits { at: 0, len: flash.model.size, bytes: Vec::new() });
        }
    }

    /// Sends the next one, if none is on its way. `which`: of which drive of its device, if it has several; `next`: the number of the next thing that the device asks.
    pub fn send(&mut self, flash: &Setup, which: Option<u8>, next: &mut Ask, cx: &mut Cx) {
        if self.going.is_none() && !self.failed && !self.waiting.is_empty() {
            self.going = Some(next.take());
            self.ask(flash, which, cx);
        }
    }
    fn ask(&self, flash: &Setup, which: Option<u8>, cx: &mut Cx) {
        let (Some(ask), Some(w)) = (self.going, self.waiting.first()) else { return };
        let mut bytes = vec![0; w.len.min(PIECE) as usize];
        match w.bytes.get(..bytes.len()) {
            Some(before) => bytes.copy_from_slice(before),
            None => _ = flash.contents.read(w.at.into(), &mut bytes),
        }
        let what = Request::Write { at: w.at.into(), bytes: bytes.into() };
        cx.ask(ask, if let Some(drive) = which { Request::Of { drive, what: Box::new(what) } } else { what });
    }
    /// What was on its way is asked again: that writes the same, before what comes after it.
    pub fn resume(&self, flash: &Setup, which: Option<u8>, cx: &mut Cx) {
        self.ask(flash, which, cx);
    }
    /// The machine begins again. What the guest wrote still goes to the drive.
    pub fn reset(&mut self, flash: &Setup, which: Option<u8>, next: &mut Ask, cx: &mut Cx) {
        if let Some(before) = self.going {
            cx.forget(before);
            self.going = Some(next.take());
        }
        self.ask(flash, which, cx);
    }
    /// Whether it was of this one.
    pub fn answered(&mut self, ask: Ask, answer: &Answer) -> bool {
        if self.going != Some(ask) {
            return false;
        }
        self.going = None;
        match answer {
            Answer::Done => {
                if let Some(w) = self.waiting.first_mut() {
                    let sent = w.len.min(PIECE);
                    (w.at, w.len) = (w.at + sent, w.len - sent);
                    w.bytes.drain(..(sent as usize).min(w.bytes.len()));
                    if w.len == 0 {
                        self.waiting.remove(0);
                    }
                }
            }
            Answer::Unknown => {}
            _ => self.failed = true,
        }
        true
    }
    /// The guest writes again, so the drive is tried again.
    fn again(&mut self) {
        self.failed = false;
    }
    pub fn is_idle(&self) -> bool {
        self.waiting.is_empty()
    }
    pub fn check(&self, flash: &Setup) -> bool {
        let size = flash.model.size;
        let good = |w: &Waits| w.at < size && w.len > 0 && w.len <= size - w.at && (w.bytes.is_empty() || w.bytes.len() == w.len as usize);
        self.waiting.len() <= WAITS + 1 && self.waiting.iter().all(good) && self.waiting.iter().map(|w| w.bytes.len()).sum::<usize>() <= BEFORE && (self.going.is_none() || !self.waiting.is_empty()) && (flash.lasts || self.waiting.is_empty())
    }
}

#[cfg(test)]
mod tests;
