// Spec: docs/engine-specs/interrupts.md
// Public: 82093AA I/O Advanced Programmable Interrupt Controller, Intel, May 1996; I/O Controller Hub 9 data sheet, Intel, for its version 0x20
//! The I/O APIC: 24 lines that come in, and each one leaves as the message that the guest wrote for it.
//!
//! What it sends goes with `cx.signal`, as an MSI does. The end of an interrupt comes to it as a message by the line `ends`, with the vector in `at`; or by its own register.
//!
//! A pin of level is seen as its line is now, and not as it was noted. One whose delivery is ExtINT leaves as such: the processor that takes it asks the 8259 for the vector.
//!
//! **What nobody would notice is told**: `deaf` is high for a pin that is masked and of edge, whose next edge would be lost.
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<IoApic>();

state! {
    /// What a guest can notice of it.
    pub struct IoApicState: "ioapic", version 1 {
        id: u8,
        /// Which register is seen in the window.
        select: u8,
        /// How each line is.
        level: u32,
        pins: [u64; 24],
        /// How many times each one was served again as soon as it ended.
        in_a_row: [u16; 24],
        /// Those that have to wait because of that, and until when.
        waiting: u32,
        until: Option<Ns>,
    }
}

pub const PINS: u16 = 24;
/// The line by which the end of an interrupt is told.
pub const ENDS: u16 = PINS;

/// Bits of a pin.
mod pin {
    pub const LOGICAL: u64 = 1 << 11;
    pub const SENDING: u64 = 1 << 12;
    /// It was served, and its end has not come.
    pub const REMOTE: u64 = 1 << 14;
    pub const BY_LEVEL: u64 = 1 << 15;
    pub const MASKED: u64 = 1 << 16;
    pub const ONLY_READ: u64 = SENDING | REMOTE;
}

/// A guest that does not quieten its device is served so many times without a rest.
const MANY: u16 = 10_000;
const REST: u64 = 10_000_000;

pub struct IoApic {
    setup: Setup,
    s: IoApicState,
}

#[derive(Clone, Debug)]
pub struct Setup {
    /// 0x20, or 0x11 for one that has no register for the end.
    pub version: u8,
}

impl Default for Setup {
    fn default() -> Self {
        Setup { version: 0x20 }
    }
}

fn new_state() -> IoApicState {
    IoApicState { id: 0, select: 0, level: 0, pins: [pin::MASKED; 24], in_a_row: [0; 24], waiting: 0, until: None }
}

impl IoApic {
    fn send(&self, n: usize, cx: &mut Cx) {
        let p = self.s.pins[n];
        let at = 0xfee0_0000 | p >> 48 << 4 | (p & pin::LOGICAL) >> 9;
        // The vector, the delivery and the trigger are in the same place in both.
        cx.signal(at, (p & (pin::BY_LEVEL | 0x7ff)) as u32);
    }
    /// Serves a pin of level that asks and may be served.
    fn serve(&mut self, n: usize, cx: &mut Cx) -> bool {
        let p = &mut self.s.pins[n];
        let asks = self.s.level & !self.s.waiting & 1 << n != 0;
        if !asks || *p & pin::BY_LEVEL == 0 || *p & (pin::MASKED | pin::REMOTE) != 0 {
            return false;
        }
        *p |= pin::REMOTE;
        self.send(n, cx);
        true
    }
    fn no_wait(&mut self, n: usize, cx: &mut Cx) {
        self.s.in_a_row[n] = 0;
        self.s.waiting &= !(1 << n);
        if self.s.waiting == 0 && self.s.until.take().is_some() {
            cx.wake(0, None);
        }
    }
    fn tell(&self, n: usize, cx: &mut Cx) {
        cx.set(n as u16, self.s.pins[n] & (pin::MASKED | pin::BY_LEVEL) == pin::MASKED);
    }

    /// An interrupt with that vector ended.
    fn end(&mut self, vector: u8, cx: &mut Cx) {
        for n in 0..usize::from(PINS) {
            let p = &mut self.s.pins[n];
            if *p as u8 != vector || *p & (pin::REMOTE | pin::BY_LEVEL) != pin::REMOTE | pin::BY_LEVEL {
                continue;
            }
            *p &= !pin::REMOTE;
            if self.s.in_a_row[n] + 1 >= MANY && self.s.level & 1 << n != 0 && *p & pin::MASKED == 0 {
                self.s.in_a_row[n] = 0;
                self.s.waiting |= 1 << n;
                if self.s.until.is_none() {
                    self.s.until = Some(cx.now().after(REST));
                    cx.wake(0, self.s.until);
                }
            } else if self.serve(n, cx) {
                self.s.in_a_row[n] += 1;
            } else {
                self.s.in_a_row[n] = 0;
            }
        }
    }

    fn register(&self) -> u32 {
        match self.s.select {
            0 | 2 => u32::from(self.s.id) << 24,
            1 => u32::from(self.setup.version) | u32::from(PINS - 1) << 16,
            n => match n.checked_sub(0x10).and_then(|n| Some((self.s.pins.get(usize::from(n / 2))?, n & 1))) {
                Some((p, high)) => (p >> (32 * high)) as u32,
                None => 0,
            },
        }
    }
    fn set_register(&mut self, value: u32, cx: &mut Cx) {
        match self.s.select {
            0 => self.s.id = (value >> 24) as u8 & 15,
            n @ 0x10..0x40 => {
                let (n, high) = (usize::from((n - 0x10) / 2), n & 1 != 0);
                let p = &mut self.s.pins[n];
                if high {
                    *p = *p & 0xffff_ffff | u64::from(value) << 32;
                } else {
                    let stays = 0xffff_ffff << 32 | pin::ONLY_READ;
                    *p = *p & stays | u64::from(value) & !stays;
                    // This is how one without a register for it is told of the end.
                    if *p & pin::BY_LEVEL == 0 {
                        *p &= !pin::REMOTE;
                    }
                }
                self.no_wait(n, cx);
                self.tell(n, cx);
                self.serve(n, cx);
            }
            _ => {}
        }
    }
}

impl Device for IoApic {
    const NAME: &'static str = "ioapic";
    type Setup = Setup;
    type State = IoApicState;

    const OPTIONS: &'static [Opt] = &[Opt { name: "version", kind: "number", about: "0x11 or 0x20" }];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        Ok(Setup { version: options.fitting("version")?.unwrap_or(0x20) })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        if !matches!(setup.version, 0x11 | 0x20) {
            return Err(Refused::new("IOAPIC only supports version 0x11 or 0x20 (default: 0x20)."));
        }
        Ok(IoApic { setup, s: new_state() })
    }
    fn shape(&self) -> Shape {
        Shape {
            areas: vec![Area::new("ioapic", 0x1000)],
            lines_in: vec![Lines { name: "unnamed-gpio-in", first: 0, count: PINS }, Lines { name: "ends", first: ENDS, count: 1 }],
            lines_out: vec![Lines { name: "deaf", first: 0, count: PINS }],
        }
    }
    fn state(&mut self) -> &mut IoApicState {
        &mut self.s
    }

    fn check(&self, s: &IoApicState) -> Result<(), Refused> {
        let of_level = |p: &u64| *p & (pin::REMOTE | pin::BY_LEVEL) != pin::REMOTE;
        let good = s.id < 16 && s.level >> PINS == 0 && s.waiting >> PINS == 0 && (s.waiting != 0) == s.until.is_some() && s.in_a_row.iter().all(|n| *n < MANY) && s.pins.iter().all(of_level);
        if good { Ok(()) } else { Err(Refused::new("a pin has what it cannot have")) }
    }
    fn resume(&mut self, cx: &mut Cx) {
        for n in 0..usize::from(PINS) {
            self.tell(n, cx);
        }
        cx.wake(0, self.s.until);
    }
    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        self.s = new_state();
        self.resume(cx);
    }

    fn read(&mut self, place: Place, size: Size, _cx: &mut Cx) -> u64 {
        match place.at & 0xff {
            0 => self.s.select.into(),
            0x10 if size == Size::Four => self.register().into(),
            _ => 0,
        }
    }
    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut Cx) {
        match place.at & 0xff {
            0 => self.s.select = value as u8,
            0x10 if size == Size::Four => self.set_register(value as u32, cx),
            0x40 if size == Size::Four && self.setup.version == 0x20 => self.end(value as u8, cx),
            _ => {}
        }
    }

    fn line(&mut self, line: u16, high: bool, cx: &mut Cx) {
        if line >= PINS {
            return;
        }
        let n = usize::from(line);
        let before = self.s.level;
        self.s.level = before & !(1 << n) | u32::from(high) << n;
        if self.s.level == before {
            return;
        }
        if !high {
            self.no_wait(n, cx);
        } else if self.s.pins[n] & (pin::BY_LEVEL | pin::MASKED) == 0 {
            self.send(n, cx);
        } else {
            self.serve(n, cx);
        }
    }
    fn message(&mut self, line: u16, at: u64, _data: u64, cx: &mut Cx) {
        if let (ENDS, Ok(vector)) = (line, u8::try_from(at)) {
            self.end(vector, cx);
        }
    }
    fn due(&mut self, _timer: u16, cx: &mut Cx) {
        self.s.until = None;
        let waited = std::mem::take(&mut self.s.waiting);
        for n in (0..usize::from(PINS)).filter(|n| waited & 1 << n != 0) {
            self.serve(n, cx);
        }
    }
}
