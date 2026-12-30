// Spec: docs/engine-specs/e500.md
// Public: NXP, "MPC8569E PowerQUICC III Integrated Processor Reference Manual", chapter "General Purpose I/O"
//! The 32 pins of the PowerQUICC. The first one is the highest bit of its registers.
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Gpio>();

state! {
    pub struct GpioState: "mpc8xxx_gpio", version 1 {
        /// Those with 1 go out.
        goes_out: u32,
        open_drain: u32,
        data: u32,
        events: u32,
        mask: u32,
        /// Those with 1 have an event only when they fall.
        falls: u32,
    }
}

const PINS: u16 = 32;
/// The one after the pins.
pub const INTERRUPT: u16 = PINS;

pub struct Gpio(GpioState);

impl Gpio {
    fn tell(&self, cx: &mut Cx) {
        (0..PINS).for_each(|n| cx.set(n, self.0.data & self.0.goes_out & bit(n) != 0));
        cx.set(INTERRUPT, self.0.events & self.0.mask != 0);
    }
}
fn bit(pin: u16) -> u32 {
    0x8000_0000u32.checked_shr(pin.into()).unwrap_or(0)
}

impl Device for Gpio {
    const NAME: &'static str = "mpc8xxx_gpio";
    type Setup = ();
    type State = GpioState;

    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new((): ()) -> Result<Self, Refused> {
        Ok(Gpio(GpioState { goes_out: 0, open_drain: 0, data: 0, events: 0, mask: 0, falls: 0 }))
    }
    fn shape(&self) -> Shape {
        Shape {
            areas: vec![Area::new("mpc8xxx_gpio", 0x1000).works(Size::Four, Size::Four).order(Order::Big)],
            lines_in: vec![Lines { name: "unnamed-gpio-in", first: 0, count: PINS }],
            lines_out: vec![Lines { name: "unnamed-gpio-out", first: 0, count: PINS }, Lines { name: "sysbus-irq", first: INTERRUPT, count: 1 }],
        }
    }
    fn state(&mut self) -> &mut GpioState {
        &mut self.0
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.tell(cx);
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        self.0 = GpioState { goes_out: 0, open_drain: 0, data: 0, events: 0, mask: 0, falls: 0 };
        self.tell(cx);
    }
    fn read(&mut self, place: Place, _: Size, _: &mut Cx) -> u64 {
        let s = &self.0;
        [s.goes_out, s.open_drain, s.data, s.events, s.mask, s.falls].get(place.at as usize / 4).copied().unwrap_or(0).into()
    }
    fn write(&mut self, place: Place, _: Size, value: u64, cx: &mut Cx) {
        let (s, value) = (&mut self.0, value as u32);
        match place.at / 4 {
            0 => s.goes_out = value,
            1 => s.open_drain = value,
            // What comes in stays as it is.
            2 => s.data = s.data & !s.goes_out | value & s.goes_out,
            3 => s.events &= !value,
            4 => s.mask = value,
            5 => s.falls = value,
            _ => {}
        }
        self.tell(cx);
    }
    fn line(&mut self, line: u16, high: bool, cx: &mut Cx) {
        let (s, bit) = (&mut self.0, bit(line));
        // One that goes out is not moved from outside.
        if s.goes_out & bit != 0 || (s.data & bit != 0) == high {
            return;
        }
        s.data ^= bit;
        if !high || s.falls & bit == 0 {
            s.events |= bit;
        }
        self.tell(cx);
    }
}
