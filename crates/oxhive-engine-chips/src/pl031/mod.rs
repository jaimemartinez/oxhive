// Spec: docs/engine-specs/arm-primecell.md
// Public: ARM DDI 0224, PrimeCell Real Time Clock (PL031) Technical Reference Manual
//! The clock of the ARM boards: seconds since 1970 in 32 bits, and one alarm. Nothing in it changes when the machine starts again.
use crate::pl011::identity;
use crate::rtc::{Follows, Setup};
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Pl031>();

state! {
    pub struct Pl031State: "pl031", version 1 {
        /// How much its time is ahead of the clock that it follows, in nanoseconds.
        ahead: u64,
        wanted: u32,
        loaded: u32,
        /// Its own time when the alarm goes off, in nanoseconds.
        alarm: Option<u64>,
        mask: bool,
        rings: bool,
    }
}

mod reg {
    pub const TIME: u64 = 0x00;
    pub const WANTED: u64 = 0x04;
    pub const LOAD: u64 = 0x08;
    pub const CONTROL: u64 = 0x0c;
    pub const MASK: u64 = 0x10;
    pub const RINGS: u64 = 0x14;
    pub const SEEN: u64 = 0x18;
    pub const CLEAR: u64 = 0x1c;
}

pub struct Pl031 {
    setup: Setup,
    s: Pl031State,
}

impl Pl031 {
    fn clock(&self, cx: &mut Cx) -> u64 {
        match self.setup.follows {
            Follows::Node => cx.date().0,
            Follows::Machine => cx.now().0,
        }
    }
    fn time(&self, cx: &mut Cx) -> u64 {
        self.clock(cx).wrapping_add(self.s.ahead)
    }
    /// From now until its seconds are the wanted ones: at once if they are.
    fn arm(&mut self, cx: &mut Cx) {
        let time = self.time(cx);
        let left = self.s.wanted.wrapping_sub((time / Ns::SECOND) as u32);
        let begun = time - time % Ns::SECOND;
        self.s.alarm = Some(if left == 0 { time } else { begun.saturating_add(u64::from(left) * Ns::SECOND) });
        self.look(cx);
    }
    /// Looks whether the alarm goes off, and if not, when to look again.
    fn look(&mut self, cx: &mut Cx) {
        let mut at = None;
        if let Some(alarm) = self.s.alarm {
            let time = self.time(cx);
            if alarm <= time {
                self.s.alarm = None;
                self.s.rings = true;
            } else {
                at = Some(cx.now().after(alarm - time));
            }
        }
        cx.wake(0, at);
        cx.set(0, self.s.rings && self.s.mask);
    }
}

impl Device for Pl031 {
    const NAME: &'static str = "pl031";
    type Setup = Setup;
    type State = Pl031State;
    const OUTLIVES_RESET: bool = true;

    fn setup(_: &Options) -> Result<Setup, Refused> {
        Ok(Setup::default())
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        // Up to the year 2242, whatever is added: its time in nanoseconds has a place.
        const MOST: u64 = 1 << 33;
        if setup.offset.unsigned_abs() >= MOST || setup.start.is_some_and(|s| !(0..MOST as i64).contains(&s)) {
            return Err(Refused::new("the date at the start is too far"));
        }
        Ok(Pl031 { setup, s: Pl031State { ahead: 0, wanted: 0, loaded: 0, alarm: None, mask: false, rings: false } })
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![Area::new("pl031", 0x1000).works(Size::Four, Size::Four)], lines_in: vec![], lines_out: vec![Lines { name: "sysbus-irq", first: 0, count: 1 }] }
    }
    fn state(&mut self) -> &mut Pl031State {
        &mut self.s
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.look(cx);
    }
    fn reset(&mut self, why: Reset, cx: &mut Cx) {
        if why == Reset::On {
            let date = cx.date().0;
            let start = self.setup.start.map_or(date, |s| s as u64 * Ns::SECOND).wrapping_add_signed(self.setup.offset * Ns::SECOND as i64);
            let ahead = start.wrapping_sub(self.clock(cx));
            self.s = Pl031State { ahead, wanted: 0, loaded: 0, alarm: None, mask: false, rings: false };
        }
        self.look(cx);
    }

    fn read(&mut self, place: Place, _size: Size, cx: &mut Cx) -> u64 {
        match place.at {
            reg::TIME => (self.time(cx) / Ns::SECOND) & 0xffff_ffff,
            reg::WANTED => self.s.wanted.into(),
            reg::LOAD => self.s.loaded.into(),
            // It is always on.
            reg::CONTROL => 1,
            reg::MASK => self.s.mask.into(),
            reg::RINGS => self.s.rings.into(),
            reg::SEEN => (self.s.rings && self.s.mask).into(),
            at => identity(at, [0x31, 0x10, 0x14, 0x00]),
        }
    }
    fn write(&mut self, place: Place, _size: Size, value: u64, cx: &mut Cx) {
        match place.at {
            reg::WANTED => {
                self.s.wanted = value as u32;
                self.arm(cx);
            }
            reg::LOAD => {
                // The second that runs goes on.
                self.s.loaded = value as u32;
                let time = self.time(cx);
                let to = (value & 0xffff_ffff) * Ns::SECOND + time % Ns::SECOND;
                self.s.ahead = self.s.ahead.wrapping_add(to.wrapping_sub(time));
                let date = cx.date().0;
                cx.tell(Tell::Date { ahead: (value & 0xffff_ffff) as i64 - (date / Ns::SECOND) as i64 });
                self.arm(cx);
            }
            reg::MASK => {
                self.s.mask = value & 1 != 0;
                self.look(cx);
            }
            reg::CLEAR if value & 1 != 0 => {
                self.s.rings = false;
                self.look(cx);
            }
            _ => {}
        }
    }
    fn due(&mut self, _timer: u16, cx: &mut Cx) {
        // The date may have been put back meanwhile: then it waits again.
        self.look(cx);
    }
}
