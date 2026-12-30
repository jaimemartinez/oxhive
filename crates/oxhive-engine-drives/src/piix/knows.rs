// Own
//! A guest that knows how to give commands, for the laws.
use super::*;
use oxhive_engine_pci::{Bus, Link, regs};

pub type Three = PiixIde<false>;

pub const SEAT: Seat = Seat { bus: Bus::ROOT, devfn: 1 << 3 | 1, multifunction: true, link: Link::Root, older: oxhive_engine_pci::Older::NOTHING };

pub fn setup() -> Setup {
    let hd = ata::Setup { gives_back: true, ..ata::Setup::default() };
    let cd = ata::Setup { cd: true, ..ata::Setup::default() };
    Setup { drives: vec![Some(hd), None, Some(cd), None] }
}

pub struct Knows(Three);

impl Knows {
    fn give(&mut self, seed: u64, cx: &mut Cx) {
        let bits = |from: u32, len: u32| (seed >> from & ((1 << len) - 1)) as u8;
        let mut table = [0; 16];
        table[..4].copy_from_slice(&(0x8000 + u32::from(bits(0, 8)) * 2).to_le_bytes());
        table[4] = bits(8, 8) & !1 | 2;
        table[8..12].copy_from_slice(&0xa000u32.to_le_bytes());
        table[13] = 0x40 >> bits(16, 2);
        table[15] = 0x80;
        if let Ok(m) = cx.memory() {
            m.write(0x1000, &table).unwrap();
        }
        let second = bits(18, 2) == 0;
        let mut set = |area: u16, at: u64, size: Size, value: u64| self.0.write(Place { area, at }, size, value, cx);
        let (first, moves) = if second { (3, 8) } else { (1, 0) };
        let code = [0x20u8, 0x30, 0xc4, 0xc5, 0xc8, 0xca, 0xec, 0xe7, 0x06, 0xb0, 0x35, 0x25, 0x90, 0xa0, 0xf8, 0x08][usize::from(bits(20, 4))];
        for (at, value) in [(1, u64::from(bits(24, 1))), (2, u64::from(bits(25, 3)) + 1), (3, u64::from(bits(28, 6))), (4, 0), (5, 8), (6, 0x40)] {
            set(first, at, Size::One, value);
        }
        set(first, 7, Size::One, if second { 0xa0 } else { code.into() });
        if second {
            let packet = [0x28, 0xbe, 0x12, 0x03, 0x43, 0x46, 0x4a, 0x00][usize::from(bits(34, 3))];
            let most = u64::from(bits(37, 2)) + 1;
            set(first, 0, Size::Four, packet | 1 << 8);
            set(first, 0, Size::Four, most * 0x24 % 0x40);
            set(first, 0, Size::Four, most | if packet == 0xbe { 0xf800 } else { 0x4000 });
        }
        if bits(40, 2) != 0 {
            set(0, moves + 4, Size::Four, 0x1000);
            set(0, moves, Size::One, 0);
            set(0, moves, Size::One, 1);
        }
        if bits(42, 5) == 0 {
            set(first + 1, 0, Size::One, 4);
            set(first + 1, 0, Size::One, 0);
        }
    }
}

impl Function for Knows {
    const NAME: &'static str = Three::NAME;
    type Setup = Setup;
    type State = PiixIdeState;
    fn setup(options: &Options) -> Result<Setup, Refused> {
        Three::setup(options)
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        Ok(Knows(Three::new(setup)?))
    }
    fn about(&self, seat: &Seat) -> About {
        // The guest had turned it on, and may turn it off.
        let mut about = self.0.about(seat);
        about.begin.push((regs::COMMAND as u16, vec![7]));
        about
    }
    fn state(&mut self) -> &mut PiixIdeState {
        self.0.state()
    }
    fn check(&self, s: &PiixIdeState) -> Result<(), Refused> {
        self.0.check(s)
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.0.resume(cx);
    }
    fn reset(&mut self, why: Reset, cx: &mut Cx) {
        self.0.reset(why, cx);
    }
    fn read(&mut self, place: Place, size: Size, cx: &mut Cx) -> u64 {
        self.0.read(place, size, cx)
    }
    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut Cx) {
        if value & 3 == 3 {
            let seed = (value ^ place.at << 32).wrapping_mul(0x9e37_79b9_7f4a_7c15);
            self.give(seed ^ seed >> 29, cx);
        } else {
            self.0.write(place, size, value, cx);
        }
    }
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx) {
        self.0.answered(ask, answer, cx);
    }
}
