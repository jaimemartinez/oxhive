// Spec: docs/engine-specs/arm-primecell.md
// Public: ARM DDI 0190, PrimeCell General Purpose Input/Output (PL061) Technical Reference Manual; LM3S6965 data sheet, chapter 8, GPIO
//! Eight lines that a guest reads or moves one by one, each of which can interrupt.
use crate::pl011::identity;
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Pl061>();

state! {
    pub struct Pl061State: "pl061", version 1 {
        /// What the guest has written, and what comes from outside.
        written: u8,
        outside: u8,
        /// How they were when it last looked for an edge.
        seen: u8,
        /// What each line gives outside.
        gives: u8,
        out: u8,
        level: u8,
        both: u8,
        rise: u8,
        mask: u8,
        /// The edges that came.
        edges: u8,
        alternate: u8,
        /// Only in that of Luminary: the strength of each one, whether it floats, and how it is pulled.
        strength: [u8; 3],
        open: u8,
        up: u8,
        down: u8,
        slope: u8,
        digital: u8,
        analog: u8,
        commit: u8,
        shut: bool,
    }
}

mod reg {
    pub const DATA_END: u64 = 0x3ff;
    pub const OUT: u64 = 0x400;
    pub const LEVEL: u64 = 0x404;
    pub const BOTH: u64 = 0x408;
    pub const RISE: u64 = 0x40c;
    pub const MASK: u64 = 0x410;
    pub const RAW: u64 = 0x414;
    pub const SEEN: u64 = 0x418;
    pub const CLEAR: u64 = 0x41c;
    pub const ALTERNATE: u64 = 0x420;
    /// From here on, only in that of Luminary: 2, 4 and 8 mA.
    pub const STRENGTH: u64 = 0x500;
    pub const STRENGTH_END: u64 = 0x508;
    pub const OPEN: u64 = 0x50c;
    pub const UP: u64 = 0x510;
    pub const DOWN: u64 = 0x514;
    pub const SLOPE: u64 = 0x518;
    pub const DIGITAL: u64 = 0x51c;
    pub const LOCK: u64 = 0x520;
    pub const COMMIT: u64 = 0x524;
    pub const ANALOG: u64 = 0x528;
}
/// What opens the lock: the one that everybody uses, and the one of the data sheet.
const KEYS: [u32; 2] = [0x0acc_e551, 0x1acc_e551];
const IRQ: u16 = 0;
/// The first of the eight.
const OUT: u16 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pl061Setup {
    pub luminary: bool,
    /// Which lines are 1, or 0, when nobody moves them.
    pub up: u8,
    pub down: u8,
}

impl Default for Pl061Setup {
    fn default() -> Self {
        Pl061Setup { luminary: false, up: 0xff, down: 0 }
    }
}

pub struct Pl061 {
    setup: Pl061Setup,
    s: Pl061State,
}

fn new_state() -> Pl061State {
    Pl061State {
        written: 0,
        outside: 0,
        seen: 0,
        gives: 0,
        out: 0,
        level: 0,
        both: 0,
        rise: 0,
        mask: 0,
        edges: 0,
        alternate: 0,
        strength: [0xff, 0, 0],
        open: 0,
        up: 0,
        down: 0,
        slope: 0,
        digital: 0,
        analog: 0,
        commit: 0xff,
        shut: true,
    }
}

impl Pl061 {
    /// How each line is.
    fn data(&self) -> u8 {
        self.s.written & self.s.out | self.s.outside & !self.s.out
    }
    fn raw(&self) -> u8 {
        self.s.edges & !self.s.level | !(self.data() ^ self.s.rise) & self.s.level
    }
    /// Looks at how the lines are now: which ones have moved, what goes out, and whether it interrupts.
    fn look(&mut self, cx: &mut Cx) {
        let now = self.data();
        let s = &mut self.s;
        let moved = (std::mem::replace(&mut s.seen, now) ^ now) & !s.out;
        s.edges |= moved & !s.level & (s.both | !(now ^ s.rise));
        // Without anybody that moves it, a line stays as it was unless it is pulled.
        let (up, down) = if self.setup.luminary { (s.up, s.down) } else { (self.setup.up, self.setup.down) };
        let free = !s.out;
        s.gives = s.gives & free & !down | free & up | now & s.out;
        for n in 0..8 {
            cx.set(OUT + n, s.gives >> n & 1 != 0);
        }
        cx.set(IRQ, self.raw() & self.s.mask != 0);
    }
}

impl Device for Pl061 {
    const NAME: &'static str = "pl061";
    type Setup = Pl061Setup;
    type State = Pl061State;

    const OPTIONS: &'static [Opt] = &[
        Opt { name: "pullups", kind: "number", about: "a bit for each line that is 1 when nobody moves it" },
        Opt { name: "pulldowns", kind: "number", about: "a bit for each line that is 0 when nobody moves it" },
        Opt { name: "luminary", kind: "yes", about: "the one of Luminary, that has registers for it" },
    ];
    fn setup(options: &Options) -> Result<Pl061Setup, Refused> {
        let byte = |name: &str, usual: u8| match options.number(name)? {
            None => Ok(usual),
            Some(n) => u8::try_from(n).map_err(|_| Refused::new(format!("{name} property must be between 0 and 0xff"))),
        };
        let usual = Pl061Setup::default();
        Ok(Pl061Setup { luminary: options.yes("luminary")?.unwrap_or(false), up: byte("pullups", usual.up)?, down: byte("pulldowns", usual.down)? })
    }
    fn new(setup: Pl061Setup) -> Result<Self, Refused> {
        if setup.up & setup.down != 0 {
            return Err(Refused::new("no bit may be set both in pullups and pulldowns"));
        }
        Ok(Pl061 { setup, s: new_state() })
    }
    fn shape(&self) -> Shape {
        Shape {
            areas: vec![Area::new("pl061", 0x1000).works(Size::Four, Size::Four)],
            lines_in: vec![Lines { name: "unnamed-gpio-in", first: 0, count: 8 }],
            lines_out: vec![Lines { name: "sysbus-irq", first: IRQ, count: 1 }, Lines { name: "unnamed-gpio-out", first: OUT, count: 8 }],
        }
    }
    fn state(&mut self) -> &mut Pl061State {
        &mut self.s
    }
    fn check(&self, s: &Pl061State) -> Result<(), Refused> {
        let seen = s.written & s.out | s.outside & !s.out;
        if s.seen == seen { Ok(()) } else { Err(Refused::new("its lines do not agree with each other")) }
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.look(cx);
    }
    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        // What comes from outside is of who holds it, and is no edge.
        let outside = self.s.outside;
        self.s = Pl061State { outside, seen: outside, ..new_state() };
        self.look(cx);
    }

    fn read(&mut self, place: Place, _size: Size, _cx: &mut Cx) -> u64 {
        let s = &self.s;
        let more = |value: u8| if self.setup.luminary { value } else { 0 };
        let byte = match place.at {
            // The address says which lines.
            at @ 0..=reg::DATA_END => self.data() & (at >> 2) as u8,
            reg::OUT => s.out,
            reg::LEVEL => s.level,
            reg::BOTH => s.both,
            reg::RISE => s.rise,
            reg::MASK => s.mask,
            reg::RAW => self.raw(),
            reg::SEEN => self.raw() & s.mask,
            reg::ALTERNATE => s.alternate,
            at @ reg::STRENGTH..=reg::STRENGTH_END => more(s.strength[(at - reg::STRENGTH) as usize / 4]),
            reg::OPEN => more(s.open),
            reg::UP => more(s.up),
            reg::DOWN => more(s.down),
            reg::SLOPE => more(s.slope),
            reg::DIGITAL => more(s.digital),
            reg::LOCK => more(s.shut.into()),
            reg::COMMIT => more(s.commit),
            reg::ANALOG => more(s.analog),
            at => return identity(at, if self.setup.luminary { [0x61, 0x00, 0x18, 0x01] } else { [0x61, 0x10, 0x04, 0x00] }),
        };
        byte.into()
    }
    fn write(&mut self, place: Place, _size: Size, value: u64, cx: &mut Cx) {
        let (s, byte) = (&mut self.s, value as u8);
        match place.at {
            at @ 0..=reg::DATA_END => {
                let which = (at >> 2) as u8 & s.out;
                s.written = s.written & !which | byte & which;
            }
            reg::OUT => {
                s.out = byte;
                // It is no edge that a line is now of another.
                s.seen = s.written & s.out | s.outside & !s.out;
            }
            reg::LEVEL => {
                s.level = byte;
                s.edges &= !byte;
            }
            reg::BOTH => s.both = byte,
            reg::RISE => s.rise = byte,
            reg::MASK => s.mask = byte,
            reg::CLEAR => s.edges &= !byte,
            reg::ALTERNATE => {
                let which = if self.setup.luminary { s.commit } else { 0xff };
                s.alternate = s.alternate & !which | byte & which;
            }
            _ if !self.setup.luminary => {}
            at @ reg::STRENGTH..=reg::STRENGTH_END => {
                // Each line has one strength.
                s.strength.iter_mut().for_each(|n| *n &= !byte);
                s.strength[(at - reg::STRENGTH) as usize / 4] |= byte;
            }
            reg::OPEN => s.open = byte,
            reg::UP => (s.up, s.down) = (byte, s.down & !byte),
            reg::DOWN => (s.down, s.up) = (byte, s.up & !byte),
            reg::SLOPE => s.slope = byte,
            reg::DIGITAL => s.digital = byte,
            reg::LOCK => s.shut = !KEYS.contains(&(value as u32)),
            reg::COMMIT if !s.shut => s.commit = byte,
            reg::ANALOG => s.analog = byte,
            _ => {}
        }
        self.look(cx);
    }
    fn line(&mut self, line: u16, high: bool, cx: &mut Cx) {
        if line < 8 {
            self.s.outside = self.s.outside & !(1 << line) | u8::from(high) << line;
            self.look(cx);
        }
    }
}
