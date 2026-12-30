// Spec: docs/engine-specs/arm-gicv2.md
// Public: Arm Server Base System Architecture, DEN 0029, appendix E, "GICv2m Architecture"
//! A page where a message of a card becomes an interrupt of a GIC of version 2: the number that is written there is the interrupt, that goes up and down again.
use oxhive_engine_base::*;

pub static KIND: Kind = Kind::of::<Frame>();

state! {
    /// It keeps nothing.
    pub struct FrameState: "arm-gicv2m", version 1 {
        none: u8,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameSetup {
    /// Of the common interrupts: 0 is the interrupt 32.
    pub base: u16,
    pub count: u16,
}

pub const LEN: u64 = 0x1000;
/// The interrupts of each processor, that go before.
const BEFORE: u32 = 32;
const MOST: u32 = 1020;

pub struct Frame {
    setup: FrameSetup,
    s: FrameState,
}

impl Frame {
    fn told(&self, at: u64, value: u64, cx: &mut Cx) {
        let first = u32::from(self.setup.base) + BEFORE;
        let own = (value as u32 & 0x3ff).checked_sub(first).and_then(|n| u16::try_from(n).ok()).filter(|n| *n < self.setup.count);
        if let (0x040, Some(line)) = (at, own) {
            cx.set(line, true);
            cx.set(line, false);
        }
    }
}

impl Device for Frame {
    const NAME: &'static str = "arm-gicv2m";
    type Setup = FrameSetup;
    type State = FrameState;

    const OPTIONS: &'static [Opt] = &[Opt { name: "base-spi", kind: "number", about: "the first of its interrupts, of the common ones" }, Opt { name: "num-spi", kind: "number", about: "how many it has, up to 128" }];
    fn setup(options: &Options) -> Result<FrameSetup, Refused> {
        Ok(FrameSetup { base: options.fitting("base-spi")?.unwrap_or(0), count: options.fitting("num-spi")?.unwrap_or(64) })
    }
    fn new(setup: FrameSetup) -> Result<Self, Refused> {
        if setup.count > 128 {
            return Err(Refused::new(format!("requested {} SPIs exceeds GICv2m frame maximum 128", setup.count)));
        }
        if u32::from(setup.base) + u32::from(setup.count) + BEFORE > MOST {
            return Err(Refused::new(format!("requested base SPI {}+{} exceeds max. number {MOST}", setup.base, setup.count)));
        }
        Ok(Frame { setup, s: FrameState { none: 0 } })
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![Area::new("gicv2m", LEN).accepts(Size::Two, Size::Four).works(Size::Two, Size::Four)], lines_in: vec![Lines { name: "messages", first: 0, count: 1 }], lines_out: vec![Lines { name: "sysbus-irq", first: 0, count: self.setup.count }] }
    }
    fn state(&mut self) -> &mut FrameState {
        &mut self.s
    }
    fn check(&self, s: &FrameState) -> Result<(), Refused> {
        if s.none == 0 { Ok(()) } else { Err(Refused::new("it has no state")) }
    }
    fn resume(&mut self, _: &mut Cx) {}
    fn reset(&mut self, _: Reset, _: &mut Cx) {}
    fn read(&mut self, place: Place, size: Size, _: &mut Cx) -> u64 {
        match place.at {
            // Only whole.
            _ if size != Size::Four => 0,
            0x008 => u64::from(u32::from(self.setup.base) + BEFORE) << 16 | u64::from(self.setup.count),
            0xfcc => 0x0510_0000,
            _ => 0,
        }
    }
    fn write(&mut self, place: Place, _: Size, value: u64, cx: &mut Cx) {
        self.told(place.at, value, cx);
    }
    /// One of a card, that says how far from its beginning it is written.
    fn message(&mut self, _: u16, at: u64, data: u64, cx: &mut Cx) {
        self.told(at, data, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::arm_gic::{Gic, GicSetup};

    const SETUP: FrameSetup = FrameSetup { base: 48, count: 64 };

    #[test]
    fn it_keeps_the_laws() {
        trial::laws::<Frame>(&SETUP);
        trial::laws::<Frame>(&FrameSetup { base: 0, count: 0 });
    }

    #[test]
    fn states_of_before_are_read() {
        trial::old_states::<Frame>(&SETUP, &[include_str!("states/1.hex")]);
    }

    #[test]
    fn what_cannot_be() {
        let no = |base, count| Frame::new(FrameSetup { base, count }).err().map(|e| e.to_string()).unwrap_or_default();
        assert_eq!(no(0, 129), "requested 129 SPIs exceeds GICv2m frame maximum 128");
        assert_eq!(no(u16::MAX, 64), "requested base SPI 65535+64 exceeds max. number 1020");
        assert_eq!((no(860, 128), no(861, 128).is_empty()), (String::new(), false));
    }

    #[test]
    fn a_message_is_an_interrupt() {
        const AT: u64 = 0x802_0000;
        let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
        let of = GicSetup { irqs: 128, revision: 2, ..GicSetup::default() };
        let gic = machine.add("gic", Made::of::<Gic>(of).unwrap()).unwrap();
        machine.place(&gic, 0, Some((Space::MEMORY, 0)));
        let frame = machine.add("v2m", Made::of::<Frame>(SETUP).unwrap()).unwrap();
        machine.place(&frame, 0, Some((Space::MEMORY, AT)));
        for n in 0..SETUP.count.min(of.irqs - 32 - SETUP.base) {
            machine.join(&frame, n, &gic, of.line(32 + SETUP.base + n, 0));
        }
        machine.reset_all(Reset::On);
        let mut door = machine.door();
        // By edge, as a kernel says of them.
        (0..32).for_each(|n| door.write(Space::MEMORY, 0xc00 + n, &[0xaa]));
        let mut word = |at: u64| {
            let mut b = [0; 4];
            door.read(Space::MEMORY, at, &mut b);
            u32::from_le_bytes(b)
        };
        assert_eq!([word(AT + 8), word(AT + 0xfcc), word(AT + 0xfd0), word(AT + 0x40)], [80 << 16 | 64, 0x0510_0000, 0, 0]);
        let mut door = machine.door();
        // The first one, the last one of this GIC, and three that are of nobody here.
        for irq in [80u32, 127, 79, 144, 0] {
            door.write(Space::MEMORY, AT + 0x40, &irq.to_le_bytes());
        }
        door.write(Space::MEMORY, AT + 0x40, &81u16.to_le_bytes());
        door.write(Space::MEMORY, AT + 0x44, &82u32.to_le_bytes());
        machine.message(&frame, 0, 0x40, 83);
        machine.message(&frame, 0, 0x44, 84);
        let mut waits = [0; 16];
        door.read(Space::MEMORY, 0x200, &mut waits[..4]);
        (1..4).for_each(|n| door.read(Space::MEMORY, 0x200 + 4 * n as u64, &mut waits[4 * n..4 * n + 4]));
        assert_eq!(u128::from_le_bytes(waits), 1 << 80 | 1 << 81 | 1 << 83 | 1 << 127);
    }
}
