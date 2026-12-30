// Spec: docs/engine-specs/arm-npcm.md
//! Thirty-two pins, as an NPCM7xx has them eight times.
use oxhive_engine_base::*;

pub static KIND: Kind = Kind::of::<Pins>();

const REGISTERS: usize = 0x80 / 4;
const LOCK: usize = 0;
const IN: usize = 0x04 / 4;
const POLARITY: usize = 0x08 / 4;
const OUT: usize = 0x0c / 4;
const DRIVE: usize = 0x10 / 4;
const OPEN_DRAIN: usize = 0x14 / 4;
const PULL_UP: usize = 0x1c / 4;
const PULL_DOWN: usize = 0x20 / 4;
const EDGES: usize = 0x28 / 4;
const BOTH: usize = 0x2c / 4;
const ALLOWED: usize = 0x40 / 4;
const EVENTS: usize = 0x4c / 4;
const MASK: usize = 0x58 / 4;
const SLEW: usize = 0x5c / 4;
const STRENGTH: usize = 0x60 / 4;
const SECOND_LOCK: usize = 0x7c / 4;
/// Those that set and clear another one by its bits: where, which, and whether it sets.
const BY_BITS: [(usize, usize, bool); 6] = [(0x44 / 4, ALLOWED, true), (0x48 / 4, ALLOWED, false), (0x68 / 4, OUT, true), (0x6c / 4, OUT, false), (0x70 / 4, DRIVE, true), (0x74 / 4, DRIVE, false)];
/// What opens it, first in the second lock and then in the first.
const KEYS: [u32; 2] = [0xc0de_1248, 0xc0de_fa73];

/// The interrupt, after the pins.
pub const INTERRUPT: u16 = 32;

/// What each of the eight has after a reset: pulls up and down, slew and strength.
pub const NEW: [[u32; 4]; 8] = [
    [0xff03_ffff, 0x00fc_0000, 0, 0],
    [0xfeff_fe07, 0x0100_01e0, 0, 0],
    [0x780f_ffff, 0x07f0_0000, 0, 0x0070_0000],
    [0x00fc_0000, 0xff00_0000, 0, 0],
    [0xffff_ffff, 0, 0, 0],
    [0xbf83_f801, 0x007c_0000, 0x0000_00f1, 0x3f9f_80f1],
    [0xfc00_f801, 0x0000_07fe, 0, 0x0000_0800],
    [0x0000_007f, 0, 0x0000_007f, 0x0000_007f],
];

state! {
    pub struct PinsState: "npcm7xx-gpio", version 1 {
        registers: [u32; 32],
        closed: bool,
        /// The first of the two keys has been given.
        half_open: bool,
        /// What is outside of each pin, and whether there is anybody.
        outside: u32,
        joined: u32,
        /// What there is at each pin.
        levels: u32,
    }
}

#[derive(Clone, Debug)]
pub struct Setup {
    /// One of `NEW`.
    pub new: [u32; 4],
}
pub struct Pins {
    setup: Setup,
    s: PinsState,
}

impl Pins {
    fn fresh(setup: &Setup) -> PinsState {
        let mut registers = [0; REGISTERS];
        for (n, value) in [PULL_UP, PULL_DOWN, SLEW, STRENGTH].into_iter().zip(setup.new) {
            registers[n] = value;
        }
        registers[MASK] = u32::MAX;
        PinsState { registers, closed: false, half_open: false, outside: 0, joined: 0, levels: 0 }
    }
    /// Works out the pins from who drives them, and what that makes happen.
    fn update(&mut self, cx: &mut Cx) {
        let r = &mut self.s.registers;
        let value = r[OUT] ^ r[POLARITY];
        // With an open drain only the low level is driven.
        let driven = r[DRIVE] & !(r[OPEN_DRAIN] & value);
        let nobody = !driven & !self.s.joined;
        // Where the two of them do not agree it is high.
        self.s.levels = value & driven | self.s.outside & self.s.joined | r[PULL_UP] & nobody;
        let before = r[IN];
        r[IN] = (self.s.levels & r[MASK]) ^ r[POLARITY];
        let (now, changed) = (r[IN], r[IN] ^ before);
        r[EVENTS] |= now & !r[EDGES] | changed & r[EDGES] & (now | r[BOTH]);
        self.hold(cx);
    }
    fn hold(&mut self, cx: &mut Cx) {
        let r = &self.s.registers;
        (0..32).for_each(|n| cx.set(n, self.s.levels >> n & 1 != 0));
        cx.set(INTERRUPT, r[EVENTS] & r[ALLOWED] != 0);
    }
}

impl Device for Pins {
    const NAME: &'static str = "npcm7xx-gpio";
    type Setup = Setup;
    type State = PinsState;

    const OPTIONS: &'static [Opt] = &[
        Opt { name: "reset-pu", kind: "number", about: "the pins that are pulled up after a reset" },
        Opt { name: "reset-pd", kind: "number", about: "the pins that are pulled down after a reset" },
        Opt { name: "reset-osrc", kind: "number", about: "the slew of the pins after a reset" },
        Opt { name: "reset-odsc", kind: "number", about: "the strength of the pins after a reset" },
    ];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        let number = |name| Ok(options.fitting(name)?.unwrap_or(0));
        Ok(Setup { new: [number("reset-pu")?, number("reset-pd")?, number("reset-osrc")?, number("reset-odsc")?] })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        Ok(Pins { s: Pins::fresh(&setup), setup })
    }
    fn shape(&self) -> Shape {
        Shape {
            areas: vec![Area::new("regs", 0x1000).accepts(Size::Four, Size::Four).works(Size::Four, Size::Four)],
            lines_in: vec![Lines { name: "unnamed-gpio-in", first: 0, count: 32 }],
            lines_out: vec![Lines { name: "unnamed-gpio-out", first: 0, count: 32 }, Lines { name: "sysbus-irq", first: INTERRUPT, count: 1 }],
        }
    }
    fn state(&mut self) -> &mut PinsState {
        &mut self.s
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.hold(cx);
    }
    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        self.s = Pins::fresh(&self.setup);
        self.update(cx);
    }

    fn line(&mut self, line: u16, high: bool, cx: &mut Cx) {
        let bit = 1_u32.checked_shl(line.into()).unwrap_or(0);
        self.s.joined |= bit;
        self.s.outside = self.s.outside & !bit | if high { bit } else { 0 };
        self.update(cx);
    }

    fn read(&mut self, place: Place, _size: Size, _cx: &mut Cx) -> u64 {
        match place.at as usize / 4 {
            LOCK => self.s.closed.into(),
            n => self.s.registers.get(n).copied().unwrap_or(0).into(),
        }
    }
    fn write(&mut self, place: Place, _size: Size, value: u64, cx: &mut Cx) {
        let (n, value) = (place.at as usize / 4, value as u32);
        if self.s.closed {
            // Only the two keys, one after the other.
            let half = std::mem::take(&mut self.s.half_open);
            match n {
                SECOND_LOCK => self.s.half_open = value == KEYS[0],
                LOCK if half && value == KEYS[1] => self.s.closed = false,
                _ => {}
            }
            return;
        }
        if let Some((_, which, sets)) = BY_BITS.iter().find(|(at, ..)| *at == n) {
            let r = &mut self.s.registers[*which];
            *r = if *sets { *r | value } else { *r & !value };
            return self.update(cx);
        }
        match n {
            LOCK | SECOND_LOCK => self.s.closed = true,
            EVENTS => self.s.registers[EVENTS] &= !value,
            // Nobody can write what there is at the pins, and at two of the places nobody is.
            IN | 0x19 | 0x1e | REGISTERS.. => {}
            _ => self.s.registers[n] = value,
        }
        self.update(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    const SETUP: Setup = Setup { new: NEW[0] };

    #[test]
    fn it_keeps_the_laws() {
        NEW.iter().for_each(|new| trial::laws::<Pins>(&Setup { new: *new }));
    }

    #[test]
    fn states_of_before_are_read() {
        trial::old_states::<Pins>(&SETUP, &[include_str!("states/1.hex")]);
    }

    struct Chip {
        machine: Arc<Machine>,
        slot: Arc<Slot>,
        door: Door,
    }
    fn chip(new: [u32; 4]) -> Chip {
        let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
        let slot = machine.add("gpio", Made::of::<Pins>(Setup { new }).unwrap()).unwrap();
        machine.place(&slot, 0, Some((Space::MEMORY, 0)));
        machine.reset_all(Reset::On);
        Chip { door: machine.door(), machine, slot }
    }
    impl Chip {
        fn set(&mut self, at: u64, value: u32) {
            self.door.write(Space::MEMORY, at, &value.to_le_bytes());
        }
        fn get(&mut self, at: u64) -> u32 {
            let mut b = [0xee; 4];
            self.door.read(Space::MEMORY, at, &mut b);
            u32::from_le_bytes(b)
        }
        fn interrupts(&self) -> bool {
            self.slot.holds().0.get(usize::from(INTERRUPT)).copied().unwrap_or(false)
        }
    }

    #[test]
    fn a_pin_is_as_who_drives_it_or_as_it_is_pulled() {
        let mut c = chip([0xf0, 0x0f, 0, 0]);
        // Those that are pulled up have already happened, and do not interrupt.
        assert_eq!([c.get(4), c.get(0x1c), c.get(0x20), c.get(0x4c)], [0xf0, 0xf0, 0x0f, 0xf0]);
        assert!(!c.interrupts());
        // By the guest: one low that is pulled up, and one high.
        c.set(0x0c, 1);
        c.set(0x70, 0x81);
        assert_eq!((c.get(4), c.get(0x10)), (0x71, 0x81));
        // With an open drain the high one is left to who pulls.
        c.set(0x14, 1);
        assert_eq!(c.get(4), 0x70);
        c.set(0x68, 0x80);
        c.set(0x6c, 1);
        assert_eq!((c.get(4), c.get(0x0c)), (0xf0, 0x80));
        // From outside.
        c.machine.set_line(&c.slot, 8, true);
        assert_eq!(c.get(4), 0x1f0);
        c.machine.set_line(&c.slot, 8, false);
        c.set(0x08, 0x100);
        assert_eq!(c.get(4), 0x1f0);
        c.set(0x58, 0xff);
        assert_eq!(c.get(4), 0x1f0);
    }

    #[test]
    fn what_happens_in_a_pin_interrupts() {
        let mut c = chip([0; 4]);
        // Going up in the first, any change in the second, and high in the third.
        c.set(0x28, 3);
        c.set(0x2c, 2);
        c.set(0x44, 7);
        assert_eq!(c.get(0x40), 7);
        for (pin, high, events) in [(0, true, 1), (0, false, 0), (1, true, 2), (1, false, 2), (2, true, 4)] {
            c.machine.set_line(&c.slot, pin, high);
            assert_eq!((c.get(0x4c), c.interrupts()), (events, events != 0), "{pin} {high}");
            c.set(0x4c, 3);
        }
        // As long as it is high it happens again.
        c.set(0x4c, 4);
        assert_eq!(c.get(0x4c), 4);
        c.set(0x48, 4);
        assert!(!c.interrupts());
        c.machine.set_line(&c.slot, 2, false);
        c.set(0x4c, 4);
        assert_eq!(c.get(0x4c), 0);
    }

    #[test]
    fn closed_it_takes_nothing_but_its_keys() {
        let mut c = chip([0; 4]);
        c.set(0x0c, 5);
        c.set(0x7c, 1);
        assert_eq!((c.get(0), c.get(0x7c)), (1, 0));
        for wrong in [[(0x7c, KEYS[1]), (0, KEYS[0])], [(0, KEYS[1]), (0x7c, KEYS[0])], [(0x0c, 7), (0, KEYS[1])], [(0x7c, 0), (0, KEYS[1])]] {
            wrong.iter().for_each(|(at, value)| c.set(*at, *value));
            assert_eq!((c.get(0), c.get(0x0c)), (1, 5));
        }
        c.set(0x7c, KEYS[0]);
        c.set(0, KEYS[1]);
        c.set(0x0c, 7);
        assert_eq!((c.get(0), c.get(0x0c)), (0, 7));
    }
}
