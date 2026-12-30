// Spec: docs/engine-specs/ppc-amiga.md
//! MV64361 of Marvell, the bridge between a processor of PowerPC, its memory and two buses of PCI: its registers, the windows by which the buses are seen, and its interrupts. Of its network cards and its memory there is only what a system asks for before it goes on.
//!
//! | Its lines | |
//! |---|---|
//! | `gpp`, that enter | The 32 pins of general use |
//! | `sysbus-irq`, that leaves | To the processor |
use crate::Bus;
use crate::host::{CHIP, aimed};
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Mv64361>();

/// Where the south bridge says which interrupt it is.
pub const ACKNOWLEDGE: Space = Space(15);
/// How many windows there are: five for each bus, and that of the registers.
const WINDOWS: usize = 11;
const REGISTERS: usize = 10;
pub const LEN: u64 = 0x1_0000;

state! {
    pub struct Mv64361State: "mv64361", version 1 {
        /// How the processor is spoken to (0x000).
        processor: u32,
        /// The addresses in the configuration of each bus.
        chosen: [u32; 2],
        /// Of each window, as the guest writes them: its base, its size and the address in its bus, the low and the high part.
        base: [u32; 11],
        size: [u32; 11],
        low: [u32; 11],
        high: [u32; 11],
        /// Which ones are closed, by their bits.
        closed: u32,
        /// What each one took when it was opened: where, how many bytes, and from where in its bus.
        at: [u64; 11],
        len: [u64; 11],
        from: [u64; 11],
        /// Which one covers which: the highest was the last to be opened.
        over: [u8; 11],
        cause: u64,
        mask: u64,
        /// The pins of general use.
        entered: u32,
        outputs: u32,
        value: u32,
        pins_cause: u32,
        pins_mask: u32,
        inverted: u32,
        level: bool,
    }
}

/// Of each window: its bus, whether it is of ports, its bit, and where its registers are.
struct Which {
    bus: usize,
    ports: bool,
    bit: u32,
    base: u64,
    size: u64,
    low: u64,
    high: Option<u64>,
}
const fn window(bus: usize, bit: u32, base: u64, size: u64, low: u64, high: Option<u64>) -> Which {
    Which { bus, ports: high.is_none(), bit, base, size, low, high }
}
static EACH: [Which; REGISTERS] = [
    window(0, 9, 0x048, 0x050, 0x0f0, None),
    window(0, 10, 0x058, 0x060, 0x0f8, Some(0x320)),
    window(0, 11, 0x080, 0x088, 0x100, Some(0x328)),
    window(0, 12, 0x258, 0x260, 0x2f8, Some(0x330)),
    window(0, 13, 0x280, 0x288, 0x300, Some(0x338)),
    window(1, 14, 0x090, 0x098, 0x108, None),
    window(1, 15, 0x0a0, 0x0a8, 0x110, Some(0x340)),
    window(1, 16, 0x0b0, 0x0b8, 0x118, Some(0x348)),
    window(1, 17, 0x2a0, 0x2a8, 0x310, Some(0x350)),
    window(1, 18, 0x2b0, 0x2b8, 0x318, Some(0x358)),
];
const REGISTERS_BIT: u32 = 20;
const REGISTERS_BASE: u64 = 0x068;
/// What each one has in the beginning: its base, its size, and whether it begins at 0 of its bus.
const BEGIN: [(u32, u32, bool); REGISTERS] = [
    (0xf800, 0xff, true),
    (0xc000, 0x1fff, false),
    (0xf900, 0xff, true),
    (0xf400, 0x1ff, false),
    (0xf600, 0x1ff, false),
    (0xfe00, 0xff, true),
    (0x8000, 0x3fff, false),
    (0xfd00, 0xff, true),
    (0x2600, 0x1ff, false),
    (0xff80, 0x7f, false),
];
/// In a base: its bytes go as they are.
const AS_THEY_ARE: u32 = 1 << 24;
const PROCESSOR: u32 = 0x280_00ff;
/// Of that register: writing a base does not touch the address in the bus.
const KEEPS: u32 = 1 << 27;
const CLOSED: u32 = 0xf_bfff;
/// Of a base, what says where.
const WHERE: u32 = 0xf_ffff;

/// In the registers of the pins: by level.
const BY_LEVEL: u32 = 1 << 10;
/// The pin by which the south bridge interrupts.
const SOUTH: u32 = 31;
/// Which bit of the cause is the first of the four of the pins.
const PINS: u32 = 56;

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Setup {
    /// In the order of the chip.
    pub buses: [Bus; 2],
}

pub struct Mv64361 {
    setup: Setup,
    s: Mv64361State,
}

fn fresh() -> Mv64361State {
    let mut s = Mv64361State {
        processor: PROCESSOR,
        chosen: [0; 2],
        base: [0; WINDOWS],
        size: [0; WINDOWS],
        low: [0; WINDOWS],
        high: [0; WINDOWS],
        closed: 0x1f_ffff,
        at: [0; WINDOWS],
        len: [0; WINDOWS],
        from: [0; WINDOWS],
        over: std::array::from_fn(|n| n as u8),
        cause: 0,
        mask: 0,
        entered: 0,
        outputs: 0,
        value: 0,
        pins_cause: 0,
        pins_mask: 0,
        inverted: 0,
        level: false,
    };
    for (n, (base, size, zero)) in BEGIN.into_iter().enumerate() {
        (s.base[n], s.size[n], s.low[n]) = (AS_THEY_ARE | base, size, if zero { 0 } else { base });
    }
    s.base[REGISTERS] = AS_THEY_ARE | 0xf100;
    s.close(CLOSED);
    s
}
/// Puts 32 bits in one of the halves of 64.
fn half(all: &mut u64, high: bool, value: u32) {
    let at = if high { 32 } else { 0 };
    *all = *all & !(0xffff_ffff << at) | u64::from(value) << at;
}

impl Mv64361State {
    /// These are closed and the others are open. One that opens takes now what the guest has written of it, and covers the others.
    fn close(&mut self, closed: u32) {
        let opens = self.closed & !closed;
        self.closed = closed;
        for n in 0..WINDOWS {
            if opens >> EACH.get(n).map_or(REGISTERS_BIT, |w| w.bit) & 1 == 0 {
                continue;
            }
            self.at[n] = u64::from(self.base[n] & WHERE) << 16;
            self.len[n] = match EACH.get(n) {
                Some(_) => (u64::from(self.size[n] & 0xffff) + 1) << 16,
                None => LEN,
            };
            self.from[n] = u64::from(self.high[n]) << 32 | u64::from(self.low[n] & 0xffff) << 16;
            let was = std::mem::replace(&mut self.over[n], WINDOWS as u8);
            for o in &mut self.over {
                *o -= u8::from(*o > was);
            }
        }
    }
    fn is_open(&self, n: usize) -> bool {
        self.closed >> EACH.get(n).map_or(REGISTERS_BIT, |w| w.bit) & 1 == 0
    }

    fn read(&self, at: u64) -> u32 {
        for (n, w) in EACH.iter().enumerate() {
            match at {
                _ if at == w.base => return self.base[n],
                _ if at == w.size => return self.size[n],
                _ if at == w.low => return self.low[n],
                _ if Some(at) == w.high => return self.high[n],
                _ => {}
            }
        }
        match at {
            0 => self.processor,
            REGISTERS_BASE => self.base[REGISTERS],
            0x278 => self.closed,
            0xc78 => self.chosen[1],
            0xcf8 => self.chosen[0],
            0x004 => self.cause as u32,
            0x00c => (self.cause >> 32) as u32,
            0x014 => self.mask as u32,
            0x01c => (self.mask >> 32) as u32,
            0x024 => {
                let up = self.cause & self.mask;
                let (low, high) = (up as u32, (up >> 32) as u32);
                match (low, high) {
                    (0, 1..) => (self.cause >> 32) as u32 | 1 << 30,
                    (_, 0) => self.cause as u32,
                    _ => self.cause as u32 | 1 << 31,
                }
            }
            // What its network cards would say, for whoever waits for them.
            0x2000 => 0x98,
            0x2004 => 0x0800_0000,
            0xf100 => self.outputs,
            0xf104 => self.value,
            0xf108 => self.pins_cause,
            0xf10c | 0xf114 => self.pins_mask,
            0xf110 => self.inverted,
            0xf300 => 0x11ff_0000 | if self.level { BY_LEVEL } else { 0 },
            _ => 0,
        }
    }
    /// Only `bits` of it are written. Whether the windows have changed.
    fn write(&mut self, at: u64, value: u32, bits: u32) -> bool {
        // What is between registers, or only told, begins from what it reads.
        let all = self.read(at) & !bits | value & bits;
        for (n, w) in EACH.iter().enumerate() {
            match at {
                _ if at == w.base => {
                    self.base[n] = all & if w.ports { 0x30f_ffff } else { 0x70f_ffff };
                    if self.processor & KEEPS == 0 {
                        self.low[n] = self.base[n] & 0xffff;
                    }
                }
                _ if at == w.size => self.size[n] = all & 0xffff,
                _ if at == w.low => self.low[n] = all & 0xffff,
                _ if Some(at) == w.high => self.high[n] = all,
                _ => continue,
            }
            return false;
        }
        match at {
            0 => self.processor = all & 0x0e4e_3bff | 1 << 23,
            REGISTERS_BASE => self.base[REGISTERS] = all & WHERE,
            0x278 => {
                self.close(all & 0x1f_ffff);
                return true;
            }
            0xc78 => self.chosen[1] = all,
            0xcf8 => self.chosen[0] = all,
            0x014 => half(&mut self.mask, false, all),
            0x01c => half(&mut self.mask, true, all),
            0xf100 => self.outputs = all,
            0xf104 => self.value = self.value & !self.outputs | all & self.outputs,
            0xf118 => self.value |= value & bits & self.outputs,
            0xf11c => self.value &= !(value & bits & self.outputs),
            0xf108 => {
                self.pins_cause = all;
                if !self.level {
                    (0..4).filter(|g| all >> (g * 8) & 0xff == 0).for_each(|g| self.cause &= !(1 << (PINS + g)));
                }
            }
            0xf10c | 0xf114 => self.pins_mask = all,
            0xf110 => self.inverted = all,
            0xf300 => self.level = all & BY_LEVEL != 0,
            _ => {}
        }
        false
    }
    fn pin(&mut self, n: u32, high: bool) {
        let bit = 1u32 << (n % 32);
        self.entered = if high { self.entered | bit } else { self.entered & !bit };
        let group = n % 32 / 8;
        if high != (self.inverted & bit != 0) {
            self.value |= bit;
            self.pins_cause |= bit;
            if self.pins_mask & bit != 0 {
                self.cause |= 1 << (PINS + group);
            }
        } else {
            self.value &= !bit;
            if self.level && self.value >> (group * 8) & 0xff == 0 {
                self.cause &= !(1 << (PINS + group));
            }
        }
    }
}

impl Mv64361 {
    fn show(&self, cx: &mut Cx) {
        for (n, w) in EACH.iter().enumerate() {
            let bus = self.setup.buses[w.bus];
            // Of the ports there are no more than 64 KiB.
            let (space, most) = if w.ports { (bus.ports(), 0x1_0000) } else { (bus.memory(), u64::MAX) };
            let shows = Window { space: Space::MEMORY, at: self.s.at[n], len: self.s.len[n].min(most), rank: CHIP + i32::from(self.s.over[n]), shows: (space, self.s.from[n]), read_only: false, written: None };
            cx.window(n as u16, self.s.is_open(n).then_some(shows));
        }
        cx.rank(0, CHIP + i32::from(self.s.over[REGISTERS]));
        cx.place(0, self.s.is_open(REGISTERS).then_some((Space::MEMORY, self.s.at[REGISTERS])));
    }
    /// Whose data that place is, if its address says that there is any.
    fn data(&self, at: u64) -> Option<(Space, u64)> {
        let n = match at & !3 {
            0xc7c => 1,
            0xcfc => 0,
            _ => return None,
        };
        let chosen = self.s.chosen[n];
        (chosen >> 31 != 0).then(|| (self.setup.buses[n].config(), aimed(chosen, at)))
    }
    fn interrupt(&self, cx: &mut Cx) {
        cx.set(0, self.s.cause & self.s.mask != 0);
    }
}

impl Device for Mv64361 {
    const NAME: &'static str = "mv64361";
    type Setup = Setup;
    type State = Mv64361State;

    fn setup(_: &Options) -> Result<Setup, Refused> {
        Ok(Setup { buses: [Bus::new(1)?, Bus::ROOT] })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        Ok(Mv64361 { setup, s: fresh() })
    }
    fn shape(&self) -> Shape {
        Shape {
            areas: vec![Area::new("mv64361", LEN).works(Size::One, Size::Four)],
            lines_in: vec![Lines { name: "gpp", first: 0, count: 32 }],
            lines_out: vec![Lines { name: "sysbus-irq", first: 0, count: 1 }],
        }
    }
    fn state(&mut self) -> &mut Mv64361State {
        &mut self.s
    }
    fn check(&self, s: &Mv64361State) -> Result<(), Refused> {
        if (0..WINDOWS as u8).any(|n| !s.over.contains(&n)) {
            return Err(Refused::new("two of its windows are as high"));
        }
        // As the registers can give them.
        let fits = |n: usize| s.at[n] <= u64::from(WHERE) << 16 && s.at[n].is_multiple_of(LEN) && s.from[n].is_multiple_of(LEN);
        let long = |n: usize| (1..=1 << 32).contains(&s.len[n]) && s.len[n].is_multiple_of(LEN);
        if (0..WINDOWS).any(|n| s.is_open(n) && !(fits(n) && long(n))) {
            return Err(Refused::new("a window is where it cannot be"));
        }
        Ok(())
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.show(cx);
        self.interrupt(cx);
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        self.s = fresh();
        self.resume(cx);
    }
    fn read(&mut self, place: Place, _: Size, cx: &mut Cx) -> u64 {
        if let Some((space, at)) = self.data(place.at) {
            cx.pass(space, at);
            return 0;
        }
        match place.at & !3 {
            0xc7c | 0xcfc => u64::MAX,
            0xcb4 => {
                if self.s.level && self.s.value >> SOUTH & 1 != 0 {
                    cx.pass(ACKNOWLEDGE, place.at & 3);
                }
                0
            }
            at => u64::from(self.s.read(at)) >> (8 * (place.at & 3)),
        }
    }
    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut Cx) {
        if let Some((space, at)) = self.data(place.at) {
            cx.pass(space, at);
            return;
        }
        let shift = 8 * (place.at & 3) as u32;
        let bits = (size.mask() << shift) as u32;
        if self.s.write(place.at & !3, (value << shift) as u32, bits) {
            self.show(cx);
        }
        self.interrupt(cx);
    }
    fn line(&mut self, line: u16, high: bool, cx: &mut Cx) {
        self.s.pin(line.into(), high);
        self.interrupt(cx);
    }
}
