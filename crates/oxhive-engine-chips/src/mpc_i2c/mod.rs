// Spec: docs/engine-specs/e500.md
// Public: NXP, "MPC8544E PowerQUICC III Integrated Processor Reference Manual", chapter "I2C Interfaces"
//! The controller of I2C of the PowerQUICC. Each byte passes at once: there is never anything to wait for.
use crate::i2c::Bus;
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<MpcI2c>();

state! {
    pub struct MpcI2cState: "mpc-i2c", version 1 {
        bus: Bus,
        /// The next byte says who is called.
        calls: bool,
        /// As the guest wrote them: its own address, the speed, and the filter.
        own: u8,
        speed: u8,
        filter: u8,
        control: u8,
        state: u8,
        data: u8,
    }
}

mod register {
    pub const OWN: u64 = 0;
    pub const SPEED: u64 = 4;
    pub const CONTROL: u64 = 8;
    pub const STATE: u64 = 0xc;
    pub const DATA: u64 = 0x10;
    pub const FILTER: u64 = 0x14;
}
mod control {
    pub const ON: u8 = 0x80;
    pub const INTERRUPTS: u8 = 0x40;
    pub const MASTER: u8 = 0x20;
    pub const SENDS: u8 = 0x10;
    pub const AGAIN: u8 = 4;
}
mod state {
    pub const DONE: u8 = 0x80;
    pub const BUSY: u8 = 0x20;
    pub const INTERRUPT: u8 = 2;
    pub const NOBODY: u8 = 1;
    /// After a reset.
    pub const BEGINS: u8 = DONE | NOBODY;
    /// The two that the guest clears by writing 0; the others are not its own.
    pub const CLEARS: u8 = 0x12;
}

pub struct MpcI2c {
    made: Bus,
    s: MpcI2cState,
}

impl MpcI2c {
    fn fresh(bus: Bus) -> MpcI2cState {
        MpcI2cState { bus, calls: false, own: 0, speed: 0, filter: 0, control: 0, state: state::BEGINS, data: 0 }
    }
    fn tell(&self, cx: &mut Cx) {
        cx.set(0, self.s.control & control::INTERRUPTS != 0 && self.s.state & state::INTERRUPT != 0);
    }
    fn master(&self) -> bool {
        self.s.control & (control::ON | control::MASTER) == control::ON | control::MASTER
    }
    fn control(&mut self, value: u8) {
        let s = &mut self.s;
        let was = std::mem::replace(&mut s.control, value & 0xfc & !control::AGAIN);
        if value & control::ON == 0 {
            s.bus.stop();
            let own = s.own;
            self.s = MpcI2c::fresh(std::mem::take(&mut self.s.bus));
            self.s.own = own;
            return;
        }
        let on = |c: u8| c & control::MASTER != 0;
        match (on(was), on(value)) {
            (_, true) if !on(was) || value & control::AGAIN != 0 => {
                s.calls = true;
                s.state |= state::BUSY;
            }
            (true, false) => {
                s.bus.stop();
                s.calls = false;
                s.state &= !state::BUSY;
            }
            _ => {}
        }
    }
    fn passed(&mut self, somebody: bool) {
        let s = &mut self.s;
        s.state = s.state & !state::NOBODY | state::DONE | state::INTERRUPT | if somebody { 0 } else { state::NOBODY };
    }
    fn send(&mut self, byte: u8) {
        if !self.master() || self.s.control & control::SENDS == 0 {
            return;
        }
        let s = &mut self.s;
        s.data = byte;
        let taken = if std::mem::take(&mut s.calls) { s.bus.start(byte >> 1, byte & 1 != 0) } else { s.bus.write(byte) };
        self.passed(taken);
    }
    /// The byte that was there; the next one comes.
    fn take(&mut self) -> u8 {
        let was = self.s.data;
        if self.master() && self.s.control & control::SENDS == 0 && !self.s.calls {
            self.s.data = self.s.bus.read();
            self.passed(true);
        }
        was
    }
}

impl Device for MpcI2c {
    const NAME: &'static str = "mpc-i2c";
    /// Its bus, with the chips.
    type Setup = Bus;
    type State = MpcI2cState;

    fn setup(_: &Options) -> Result<Bus, Refused> {
        Ok(Bus::new())
    }
    fn new(bus: Bus) -> Result<Self, Refused> {
        Ok(MpcI2c { made: bus.clone(), s: MpcI2c::fresh(bus) })
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![Area::new("mpc-i2c", 0x15).works(Size::One, Size::One)], lines_in: vec![], lines_out: vec![Lines { name: "sysbus-irq", first: 0, count: 1 }] }
    }
    fn state(&mut self) -> &mut MpcI2cState {
        &mut self.s
    }
    fn check(&self, s: &MpcI2cState) -> Result<(), Refused> {
        s.bus.check(&self.made)
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.tell(cx);
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        let mut bus = std::mem::take(&mut self.s.bus);
        bus.reset();
        self.s = MpcI2c::fresh(bus);
        self.tell(cx);
    }
    fn read(&mut self, place: Place, _: Size, cx: &mut Cx) -> u64 {
        let value = match place.at {
            register::OWN => self.s.own,
            register::SPEED => self.s.speed,
            register::CONTROL => self.s.control,
            register::STATE => self.s.state,
            register::DATA => {
                self.s.bus.date(cx.date());
                self.take()
            }
            register::FILTER => self.s.filter,
            _ => 0,
        };
        self.tell(cx);
        value.into()
    }
    fn write(&mut self, place: Place, _: Size, value: u64, cx: &mut Cx) {
        let value = value as u8;
        match place.at {
            register::OWN => self.s.own = value & 0xfe,
            register::SPEED => self.s.speed = value & 0x3f,
            register::CONTROL => self.control(value),
            register::STATE => self.s.state &= value | !state::CLEARS,
            register::DATA => {
                self.s.bus.date(cx.date());
                self.send(value);
            }
            register::FILTER => self.s.filter = value,
            _ => {}
        }
        self.tell(cx);
    }
}
