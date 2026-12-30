// Public: Advanced Configuration and Power Interface Specification 3.0, September 2004, 4.7
// Spec: docs/engine-specs/acpi-devices.md
//! The registers of power of the two south bridges: events, sleep and the clock of ACPI.
use crate::function::Cx;
use oxhive_engine_base::{Ns, Tell, state};

state! {
    pub struct Power: "acpi-power", version 1 {
        /// Without the bit of the clock, which is worked out.
        status: u16,
        pub(crate) enable: u16,
        pub(crate) control: u16,
        /// When the highest bit of the clock changes for the first time since the guest cleared its bit of the state. After a reset that is at once: the bit is on until it is cleared.
        turn: Ns,
        pub(crate) gpe_status: u64,
        pub(crate) gpe_enable: u64,
    }
}

const CLOCK: u16 = 1;
const BUTTON: u16 = 0x100;
/// Those that interrupt: clock, lock of the firmware, button and clock with battery.
const ACT: u16 = CLOCK | 0x20 | BUTTON | 0x400;
/// ACPI is on.
pub(crate) const ON: u16 = 1;
const SLEEP: u16 = 0x2000;

const HZ: u128 = 3_579_545;
const HALF: u128 = 1 << 23;

fn ticks(now: Ns) -> u128 {
    u128::from(now.0) * HZ / u128::from(Ns::SECOND)
}
fn next_turn(now: Ns) -> Ns {
    let at = (ticks(now) / HALF + 1) * HALF;
    Ns(u64::try_from((at * u128::from(Ns::SECOND)).div_ceil(HZ)).unwrap_or(u64::MAX))
}

/// What the guest asked for by going to sleep.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Sleep {
    Off,
    /// The memory stays.
    Suspend,
    ToDisk,
}

impl Power {
    pub fn new(on: bool, now: Ns) -> Power {
        Power { status: 0, enable: 0, control: u16::from(on), turn: now, gpe_status: 0, gpe_enable: 0 }
    }
    pub fn status(&self, now: Ns) -> u16 {
        self.status | if now >= self.turn { CLOCK } else { 0 }
    }
    pub fn clock(&self, now: Ns) -> u32 {
        (ticks(now) & 0xff_ffff) as u32
    }
    /// Those with a 1 go off.
    pub fn clear(&mut self, bits: u16, now: Ns) {
        if bits & CLOCK != 0 && now >= self.turn {
            self.turn = next_turn(now);
        }
        self.status &= !bits;
    }
    /// The button is only heard by who has it enabled. It says whether it was.
    pub fn button(&mut self) -> bool {
        let heard = self.enable & BUTTON != 0;
        if heard {
            self.status |= BUTTON;
        }
        heard
    }
    /// Writes the register of control: it stays without the order to sleep.
    pub fn control(&mut self, value: u16, to_disk: u8) -> Option<Sleep> {
        self.control = value & !SLEEP;
        let kind = (value >> 10 & 7) as u8;
        match kind {
            _ if value & SLEEP == 0 => None,
            0 => Some(Sleep::Off),
            1 => Some(Sleep::Suspend),
            k if k == to_disk => Some(Sleep::ToDisk),
            _ => None,
        }
    }

    /// Whether its interrupt is on now.
    pub fn interrupt(&self, now: Ns) -> bool {
        self.status(now) & self.enable & ACT != 0 || self.gpe_status & self.gpe_enable & 0xff != 0
    }
    /// When it has to be looked at again.
    pub fn next(&self, now: Ns) -> Option<Ns> {
        (self.enable & CLOCK != 0 && now < self.turn).then_some(self.turn)
    }
}

/// Reads a byte or two of the four of the events. A single byte is only of the low halves.
pub(crate) fn read_events(p: &Power, at: u64, now: Ns) -> u64 {
    match at {
        0 => p.status(now).into(),
        2 => p.enable.into(),
        _ => 0,
    }
}
pub(crate) fn write_events(p: &mut Power, at: u64, value: u16, now: Ns) {
    match at {
        0 => p.clear(value, now),
        2 => p.enable = value,
        _ => {}
    }
}
/// What a byte or two written in the register of control leave in it.
pub(crate) fn joined(control: u16, at: u64, value: u16) -> u16 {
    if at == 1 { control & 0xff | value << 8 } else { value }
}

/// `suspend` is said for a machine that is to stop with its memory kept.
pub(crate) fn sleep(how: Option<Sleep>, suspend: u16, cx: &mut Cx) {
    match how {
        Some(Sleep::Off | Sleep::ToDisk) => cx.tell(Tell::PowerOff),
        Some(Sleep::Suspend) => cx.send(suspend, 0, 0),
        None => {}
    }
}
