// Spec: docs/engine-specs/loongarch-virt.md
// Public: Loongson 7A1000 Bridge User Manual, chapter 5 (interrupt controller)
//! The interrupt controller of the bridge of a LoongArch (7A, "PCH-PIC"): up to 32 inputs, by level or by edge, and each one goes to the input of the extended controller that the guest says.
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Pic>();

state! {
    pub struct PicState: "loongarch_pch_pic", version 1 {
        mask: u64,
        messages: u64,
        edge: u64,
        /// The last level of each input.
        level: u64,
        /// Those that ask, and of them those that are told on.
        asks: u64,
        serves: u64,
        polarity: u64,
        route: [u8; 64],
        vector: [u8; 64],
    }
}

/// How many inputs it can have. Its lines out are as many: the first inputs of the extended controller.
pub const MOST: u16 = 32;

mod reg {
    pub const IDENTITY: u64 = 0x000;
    pub const MASK: u64 = 0x020;
    pub const MESSAGES: u64 = 0x040;
    pub const EDGE: u64 = 0x060;
    pub const CLEAR: u64 = 0x080;
    pub const ROUTE: u64 = 0x100;
    pub const ROUTE_END: u64 = 0x140;
    pub const VECTOR: u64 = 0x200;
    pub const VECTOR_END: u64 = 0x240;
    pub const SERVES: u64 = 0x3a0;
    pub const POLARITY: u64 = 0x3e0;
}

#[derive(Clone, Copy, Debug)]
pub struct PicSetup {
    pub inputs: u16,
}

pub struct Pic {
    inputs: u16,
    s: PicState,
}

fn new_state() -> PicState {
    PicState { mask: u64::MAX, messages: 0, edge: 0, level: 0, asks: 0, serves: 0, polarity: 0, route: [1; 64], vector: [0; 64] }
}

impl Pic {
    /// The bits that are of an input.
    fn there(&self) -> u64 {
        (1 << self.inputs) - 1
    }
    fn tell(&self, cx: &mut Cx) {
        let mut high = 0u32;
        let mut left = self.s.serves;
        while left != 0 {
            let vector = self.s.vector[left.trailing_zeros() as usize];
            // From 32 on it goes nowhere.
            high |= 1u32.checked_shl(vector.into()).unwrap_or(0);
            left &= left - 1;
        }
        (0..MOST).for_each(|n| cx.set(n, high >> n & 1 != 0));
    }
    /// The register of 64 bits that begins there.
    fn get(&self, at: u64) -> u64 {
        match at {
            reg::IDENTITY => (u64::from(self.inputs - 1) << 16 | 1) << 32 | 0x0700_0000,
            reg::MASK => self.s.mask,
            reg::MESSAGES => self.s.messages,
            reg::EDGE => self.s.edge,
            reg::SERVES => self.s.serves,
            reg::POLARITY => self.s.polarity,
            _ => 0,
        }
    }
    /// Only the bits of `has` are written.
    fn put(&mut self, at: u64, value: u64, has: u64, cx: &mut Cx) {
        let with = |old: u64| old & !has | value & has;
        let s = &mut self.s;
        match at {
            reg::MASK => {
                s.mask = with(s.mask);
                s.serves = s.asks & !s.mask;
            }
            reg::MESSAGES => s.messages = with(s.messages),
            reg::EDGE => s.edge = with(s.edge),
            reg::CLEAR => {
                let gone = value & has & s.edge;
                s.asks &= !gone;
                s.serves &= !gone;
            }
            // Nobody makes one ask by writing here.
            reg::SERVES => s.serves &= with(s.serves),
            reg::POLARITY => s.polarity = with(s.polarity),
            _ => return,
        }
        self.tell(cx);
    }
    fn byte(&mut self, at: u64) -> Option<&mut u8> {
        match at {
            reg::ROUTE..reg::ROUTE_END => self.s.route.get_mut((at - reg::ROUTE) as usize),
            reg::VECTOR..reg::VECTOR_END => self.s.vector.get_mut((at - reg::VECTOR) as usize),
            _ => None,
        }
    }
}

impl Device for Pic {
    const NAME: &'static str = "loongarch_pic";
    type Setup = PicSetup;
    type State = PicState;

    const OPTIONS: &'static [Opt] = &[Opt { name: "pch_pic_irq_num", kind: "number", about: "how many inputs: 1 to 32" }];
    fn setup(options: &Options) -> Result<PicSetup, Refused> {
        Ok(PicSetup { inputs: options.fitting("pch_pic_irq_num")?.unwrap_or(MOST) })
    }
    fn new(setup: PicSetup) -> Result<Self, Refused> {
        if !(1..=MOST).contains(&setup.inputs) {
            return Err(Refused::new(format!("pch_pic_irq_num={}: it has 1 to {MOST}", setup.inputs)));
        }
        Ok(Pic { inputs: setup.inputs, s: new_state() })
    }
    fn shape(&self) -> Shape {
        Shape {
            areas: vec![Area::new("loongarch_pch_pic", 0x400).accepts(Size::One, Size::Eight).works(Size::One, Size::Eight)],
            lines_in: vec![Lines { name: "unnamed-gpio-in", first: 0, count: self.inputs }],
            lines_out: vec![Lines { name: "unnamed-gpio-out", first: 0, count: MOST }],
        }
    }
    fn state(&mut self) -> &mut PicState {
        &mut self.s
    }
    fn check(&self, s: &PicState) -> Result<(), Refused> {
        if (s.level | s.asks) & !self.there() == 0 && s.serves & !(s.asks & !s.mask) == 0 { Ok(()) } else { Err(Refused::new("an input that there is not asks, or one that does not ask is served")) }
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.tell(cx);
    }
    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        self.s = new_state();
        self.tell(cx);
    }

    fn read(&mut self, place: Place, size: Size, _cx: &mut Cx) -> u64 {
        if self.byte(place.at).is_some() {
            let mut all = [0; 8];
            for (at, b) in (place.at..).zip(&mut all[..size.bytes()]) {
                *b = self.byte(at).copied().unwrap_or(0);
            }
            return u64::from_le_bytes(all);
        }
        self.get(place.at & !7) >> (8 * (place.at & 7)) & size.mask()
    }
    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut Cx) {
        if self.byte(place.at).is_some() {
            for (at, value) in (place.at..).zip(&value.to_le_bytes()[..size.bytes()]) {
                if let Some(b) = self.byte(at) {
                    *b = *value;
                }
            }
            return self.tell(cx);
        }
        let bits = 8 * (place.at & 7);
        self.put(place.at & !7, value << bits, size.mask() << bits, cx);
    }
    fn line(&mut self, line: u16, high: bool, cx: &mut Cx) {
        let bit = 1u64.checked_shl(line.into()).unwrap_or(0) & self.there();
        if bit == 0 || (self.s.level & bit != 0) == high {
            return;
        }
        self.s.level ^= bit;
        if high {
            self.s.asks |= bit;
            self.s.serves |= bit & !self.s.mask;
        } else if self.s.edge & bit == 0 {
            self.s.asks &= !bit;
            self.s.serves &= !bit;
        }
        self.tell(cx);
    }
}
