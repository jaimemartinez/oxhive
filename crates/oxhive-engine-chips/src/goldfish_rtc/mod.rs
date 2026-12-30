// Spec: docs/engine-specs/riscv-virt.md
//! The clock of the goldfish: 64 bits of nanoseconds since 1970, and one alarm.
use crate::sifive_test::order;
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<GoldfishRtc>();

state! {
    pub struct GoldfishRtcState: "goldfish_rtc", version 1 {
        /// How much the guest has put it ahead of the date.
        ahead: u64,
        /// The high half, as it was when the low one was read.
        high: u32,
        alarm: u64,
        waits: bool,
        rings: bool,
        enabled: bool,
    }
}

mod reg {
    pub const TIME_LOW: u64 = 0x00;
    pub const TIME_HIGH: u64 = 0x04;
    pub const ALARM_LOW: u64 = 0x08;
    pub const ALARM_HIGH: u64 = 0x0c;
    pub const ENABLED: u64 = 0x10;
    pub const CLEAR_ALARM: u64 = 0x14;
    pub const WAITS: u64 = 0x18;
    pub const CLEAR_INTERRUPT: u64 = 0x1c;
}

pub struct GoldfishRtc {
    order: Order,
    s: GoldfishRtcState,
}

fn new_state() -> GoldfishRtcState {
    GoldfishRtcState { ahead: 0, high: 0, alarm: 0, waits: false, rings: false, enabled: false }
}

impl GoldfishRtc {
    fn time(&self, cx: &mut Cx) -> u64 {
        cx.date().0.wrapping_add(self.s.ahead)
    }
    fn tell(&self, cx: &mut Cx) {
        cx.set(0, self.s.rings && self.s.enabled);
    }
    /// Looks whether the alarm goes off, and if not, when to look again.
    fn look(&mut self, cx: &mut Cx) {
        let mut at = None;
        if self.s.waits {
            let time = self.time(cx);
            if self.s.alarm <= time {
                self.s.waits = false;
                self.s.rings = true;
            } else {
                at = Some(cx.now().after(self.s.alarm - time));
            }
        }
        cx.wake(0, at);
        self.tell(cx);
    }
}

fn low(of: u64, half: u64) -> u64 {
    of & !0xffff_ffff | half & 0xffff_ffff
}
fn high(of: u64, half: u64) -> u64 {
    of & 0xffff_ffff | half << 32
}

impl Device for GoldfishRtc {
    const NAME: &'static str = "goldfish_rtc";
    type Setup = Order;
    type State = GoldfishRtcState;

    const OPTIONS: &'static [Opt] = &[Opt { name: "endianness", kind: "number", about: "1, its highest byte goes first; 2, the lowest" }];
    fn setup(options: &Options) -> Result<Order, Refused> {
        order(options)
    }
    fn new(order: Order) -> Result<Self, Refused> {
        Ok(GoldfishRtc { order, s: new_state() })
    }
    fn shape(&self) -> Shape {
        let area = Area::new("goldfish_rtc", 0x24).accepts(Size::Four, Size::Four).works(Size::Four, Size::Four).order(self.order);
        Shape { areas: vec![area], lines_in: vec![], lines_out: vec![Lines { name: "sysbus-irq", first: 0, count: 1 }] }
    }
    fn state(&mut self) -> &mut GoldfishRtcState {
        &mut self.s
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.look(cx);
    }
    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        self.s = new_state();
        self.look(cx);
    }

    fn read(&mut self, place: Place, _size: Size, cx: &mut Cx) -> u64 {
        match place.at {
            reg::TIME_LOW => {
                let time = self.time(cx);
                self.s.high = (time >> 32) as u32;
                time & 0xffff_ffff
            }
            reg::TIME_HIGH => self.s.high.into(),
            reg::ALARM_LOW => self.s.alarm & 0xffff_ffff,
            reg::ALARM_HIGH => self.s.alarm >> 32,
            reg::ENABLED => self.s.enabled.into(),
            reg::WAITS => self.s.waits.into(),
            _ => 0,
        }
    }
    fn write(&mut self, place: Place, _size: Size, value: u64, cx: &mut Cx) {
        match place.at {
            reg::TIME_LOW | reg::TIME_HIGH => {
                let time = self.time(cx);
                let now = if place.at == reg::TIME_LOW { low(time, value) } else { high(time, value) };
                self.s.ahead = self.s.ahead.wrapping_add(now.wrapping_sub(time));
                self.look(cx);
            }
            reg::ALARM_LOW => {
                self.s.alarm = low(self.s.alarm, value);
                self.s.waits = true;
                self.look(cx);
            }
            reg::ALARM_HIGH => {
                self.s.alarm = high(self.s.alarm, value);
                self.look(cx);
            }
            reg::ENABLED => {
                self.s.enabled = value & 1 != 0;
                self.tell(cx);
            }
            reg::CLEAR_ALARM => {
                self.s.waits = false;
                self.look(cx);
            }
            reg::CLEAR_INTERRUPT => {
                self.s.rings = false;
                self.tell(cx);
            }
            _ => {}
        }
    }
    fn due(&mut self, _timer: u16, cx: &mut Cx) {
        // The date may have been put back meanwhile: then it waits again.
        self.look(cx);
    }
}
