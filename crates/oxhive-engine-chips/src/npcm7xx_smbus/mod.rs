// Spec: docs/engine-specs/arm-npcm.md
//! The controller of a bus of I2C, as an NPCM7xx has it sixteen times. It is only the master: nobody can call it.
use crate::i2c::Bus;
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Master>();

/// The area of what the chips of the bus are asked for by name (`Bus::by_name`).
pub const BY_NAME: u16 = 1;
/// How many bytes wait in the queue.
const ROOM: usize = 16;

mod status {
    pub const STOPPED: u8 = 0x80;
    pub const DATA: u8 = 0x40;
    pub const ERROR: u8 = 0x20;
    pub const REFUSED: u8 = 0x10;
    pub const HALTED: u8 = 8;
    pub const MASTER: u8 = 2;
    pub const SENDS: u8 = 1;
    /// Those that a 1 clears.
    pub const CLEARS: u8 = STOPPED | ERROR | REFUSED | HALTED;
}
mod control {
    pub const START: u8 = 1;
    pub const STOP: u8 = 2;
    pub const INTERRUPT: u8 = 4;
    pub const OF_FREE: u8 = 8;
    /// The next byte is the last one that is wanted.
    pub const REFUSE: u8 = 0x10;
    /// To halt after the start.
    pub const HALT: u8 = 0x80;
}
/// Of the state of the control.
const BUSY: u8 = 1;
const TAKEN: u8 = 2;
/// Of the third state of the control: the bus is free again.
const FREE: u8 = 0x80;
/// Of the second control.
const ON: u8 = 1;
/// Of the third one: which registers are seen from 0x10 to 0x1e.
const OF_QUEUE: u8 = 0x20;
/// Of that of the queue.
const QUEUE: u8 = 0x10;
/// Of the states of the queue: that the threshold has been arrived at. The bit that asks for its interrupt is the same.
const ARRIVED: u8 = 0x40;
const EMPTY: u8 = 2;
const EMPTY_INTERRUPT: u8 = 8;
const CLEAR: u8 = 0x40;
/// Of the threshold of receiving: the byte that ends it is the last one.
const LAST: u8 = 0x20;

choice! {
    /// What it does as the master.
    pub enum Phase {
        Idle = 0,
        /// It has the bus, and the next byte that is written is the address.
        Address = 1,
        Sends = 2,
        Receives = 3,
        /// The same, and it stops when what has come is taken.
        Ends = 4,
    }
}

state! {
    pub struct MasterState: "npcm7xx-smbus", version 1 {
        phase: Phase,
        /// The last byte that came, or that was written.
        data: u8,
        status: u8,
        control_status: u8,
        free: bool,
        /// The five controls.
        controls: [u8; 5],
        addresses: [u8; 10],
        /// Low and high.
        times: [u8; 2],
        queue_control: u8,
        queue_status: u8,
        /// Of sending and of receiving.
        thresholds: [u8; 2],
        time_out: u8,
        /// The thresholds that have been arrived at.
        arrived: [bool; 2],
        queue: Fifo<16>,
        /// The last one was refused to the chip: no more come.
        last: bool,
        bus: Bus,
    }
}

#[derive(Clone, Debug, Default)]
pub struct Setup {
    pub bus: Bus,
}
pub struct Master {
    setup: Setup,
    s: MasterState,
}

fn new_state(bus: Bus) -> MasterState {
    MasterState {
        phase: Phase::Idle,
        data: 0,
        status: 0,
        control_status: 0x10,
        free: false,
        controls: [0, 0, 0xc0, 7, 0],
        addresses: [0; 10],
        times: [0; 2],
        queue_control: 0,
        queue_status: 0,
        thresholds: [0, 1],
        time_out: 0x3f,
        arrived: [false; 2],
        queue: Fifo::new(),
        last: false,
        bus,
    }
}

impl Master {
    fn has_queue(&self) -> bool {
        self.s.queue_control & QUEUE != 0
    }
    fn interrupts(&self) -> bool {
        let s = &self.s;
        let c = s.controls[0];
        if c & control::INTERRUPT == 0 || s.controls[1] & ON == 0 {
            return false;
        }
        let queue = self.has_queue() && ((0..2).any(|n| s.arrived[n] && s.thresholds[n] & ARRIVED != 0) || s.queue_status & EMPTY != 0 && s.queue_status & EMPTY_INTERRUPT != 0);
        s.status & (status::DATA | status::REFUSED | status::ERROR | status::HALTED) != 0 || s.free && c & control::OF_FREE != 0 || queue
    }

    fn start(&mut self) {
        let s = &mut self.s;
        s.phase = Phase::Address;
        s.last = false;
        s.queue = Fifo::new();
        s.control_status |= BUSY | TAKEN;
        // What it waits for is the address.
        s.status = s.status & !status::REFUSED | status::MASTER | status::SENDS | status::DATA;
    }
    /// The bus is free.
    fn stop(&mut self) {
        let s = &mut self.s;
        s.bus.stop();
        s.phase = Phase::Idle;
        s.last = false;
        s.control_status &= !(BUSY | TAKEN);
        s.status &= !(status::MASTER | status::SENDS | status::DATA | status::HALTED);
        s.free = true;
    }
    fn address(&mut self, byte: u8) {
        let reads = byte & 1 != 0;
        let there = self.s.bus.start(byte >> 1, reads);
        let s = &mut self.s;
        s.status &= !status::DATA;
        if !there {
            s.phase = Phase::Sends;
            s.status |= status::REFUSED;
            return;
        }
        s.phase = if reads { Phase::Receives } else { Phase::Sends };
        if reads {
            s.status &= !status::SENDS;
        }
        if s.controls[0] & control::HALT != 0 {
            s.status |= status::HALTED;
        } else {
            self.goes_on();
        }
    }
    /// After the address.
    fn goes_on(&mut self) {
        match self.s.phase {
            Phase::Sends => self.sent(),
            Phase::Receives => self.receive(),
            _ => {}
        }
    }
    /// It can take another byte to send, at once.
    fn sent(&mut self) {
        self.s.status |= status::DATA;
        if self.has_queue() {
            self.s.arrived[0] = true;
            self.s.queue_status |= EMPTY;
        }
    }
    fn send(&mut self, byte: u8) {
        if self.s.bus.write(byte) {
            self.sent();
        } else {
            self.s.status = self.s.status & !status::DATA | status::REFUSED;
        }
    }

    /// Brings the next byte, or as many as the threshold of the queue says.
    fn receive(&mut self) {
        if self.s.phase != Phase::Receives || self.s.last || self.s.status & status::HALTED != 0 {
            return;
        }
        if !self.has_queue() {
            self.s.data = self.s.bus.read();
            self.s.status |= status::DATA;
            // It is said for one byte.
            self.s.last = self.s.controls[0] & control::REFUSE != 0;
            self.s.controls[0] &= !control::REFUSE;
            return;
        }
        let threshold = usize::from(self.s.thresholds[1] & 0x1f).min(ROOM);
        if threshold == 0 {
            return;
        }
        while self.s.queue.len() < threshold {
            let byte = self.s.bus.read();
            self.s.queue.push(byte);
        }
        self.s.last = self.s.thresholds[1] & LAST != 0;
        self.s.arrived[1] = true;
        self.s.queue_status &= !EMPTY;
        self.s.status |= status::DATA;
    }
    /// The guest takes a byte that has come.
    fn take(&mut self) -> u8 {
        if !matches!(self.s.phase, Phase::Receives | Phase::Ends) {
            return self.s.data;
        }
        if !self.has_queue() {
            let byte = self.s.data;
            self.s.status &= !status::DATA;
            if self.s.phase == Phase::Ends {
                self.stop();
            } else {
                self.receive();
            }
            return byte;
        }
        match self.s.queue.pop() {
            Some(byte) => {
                self.s.data = byte;
                if self.s.queue.is_empty() {
                    self.s.status &= !status::DATA;
                    self.s.queue_status |= EMPTY;
                    if self.s.phase == Phase::Ends {
                        self.stop();
                    }
                }
            }
            // The last one again, and then there are more.
            None => self.receive(),
        }
        self.s.data
    }
    fn set_control(&mut self, value: u8) {
        self.s.controls[0] = value & !(control::START | control::STOP);
        if self.s.controls[1] & ON == 0 {
            return;
        }
        if value & control::START != 0 {
            self.start();
        }
        if value & control::STOP != 0 {
            match self.s.phase {
                Phase::Idle => {}
                Phase::Receives if self.s.status & status::DATA != 0 => self.s.phase = Phase::Ends,
                Phase::Ends => {}
                _ => self.stop(),
            }
        }
    }
    fn turn_off(&mut self) {
        let s = &mut self.s;
        s.bus.stop();
        s.phase = Phase::Idle;
        s.last = false;
        (s.controls[0], s.status, s.control_status, s.free, s.queue_status) = (0, 0, 0x10, false, 0);
        (s.arrived, s.queue) = ([false; 2], Fifo::new());
    }

    /// Those that are in the same place in both groups.
    fn read_same(&mut self, at: u64) -> u8 {
        match at {
            0x00 => self.take(),
            0x02 => self.s.status,
            0x04 => self.s.control_status,
            0x06 | 0x0a | 0x0e => self.s.controls[(at as usize - 6) / 4],
            0x08 | 0x0c => self.s.addresses[(at as usize - 8) / 4],
            0x18 if self.interrupts() => 0x80,
            0x19 if self.s.free => FREE,
            // Its version.
            0x1f => 0x81,
            _ => 0,
        }
    }
    fn write_same(&mut self, at: u64, value: u8) {
        match at {
            0x00 => {
                match self.s.phase {
                    Phase::Address => self.address(value),
                    Phase::Sends if self.s.status & (status::HALTED | status::REFUSED) == 0 => self.send(value),
                    _ => {}
                }
                if !matches!(self.s.phase, Phase::Receives | Phase::Ends) {
                    self.s.data = value;
                }
            }
            0x02 => {
                let halted = self.s.status & status::HALTED != 0;
                self.s.status &= !(value & status::CLEARS);
                if halted && self.s.status & status::HALTED == 0 {
                    self.goes_on();
                }
            }
            0x04 => self.s.control_status &= !(value & TAKEN),
            0x06 => self.set_control(value),
            0x0a => {
                self.s.controls[1] = value;
                if value & ON == 0 {
                    self.turn_off();
                }
            }
            0x0e => self.s.controls[2] = value,
            0x08 | 0x0c => self.s.addresses[(at as usize - 8) / 4] = value,
            0x19 if value & FREE != 0 => self.s.free = false,
            _ => {}
        }
    }
    fn read_queue(&self, at: u64) -> u8 {
        let s = &self.s;
        let bit = |n: usize| if s.arrived[n] { ARRIVED } else { 0 };
        match at {
            0x10 => s.queue_status,
            0x12 => s.thresholds[0],
            0x14 => s.time_out,
            // There is always room to send.
            0x1a => bit(0),
            0x1c => bit(1) | s.queue.len() as u8,
            0x1e => s.thresholds[1],
            _ => 0,
        }
    }
    fn write_queue(&mut self, at: u64, value: u8) {
        match at {
            0x10 => {
                let left = self.s.queue_status & EMPTY & !value;
                self.s.queue_status = value & !(EMPTY | CLEAR) | left;
                if value & CLEAR != 0 {
                    self.s.queue = Fifo::new();
                    self.s.arrived = [false; 2];
                }
            }
            0x12 => self.s.thresholds[0] = value,
            0x14 => self.s.time_out = value,
            0x1a if value & ARRIVED != 0 => self.s.arrived[0] = false,
            0x1c if value & ARRIVED != 0 => {
                self.s.arrived[1] = false;
                // It goes on up to the threshold.
                self.receive();
            }
            0x1e => self.s.thresholds[1] = value,
            _ => {}
        }
    }
    /// Which one of the addresses from the third on.
    fn which(at: u64) -> usize {
        [2, 6, 3, 7, 4, 8, 5, 9][(at & 7) as usize]
    }
    fn hold(&mut self, cx: &mut Cx) {
        cx.set(0, self.interrupts());
    }
}

impl Device for Master {
    const NAME: &'static str = "npcm7xx-smbus";
    type Setup = Setup;
    type State = MasterState;
    /// What its chips have.
    const OUTLIVES_RESET: bool = true;

    fn setup(_: &Options) -> Result<Setup, Refused> {
        Ok(Setup::default())
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        Ok(Master { s: new_state(setup.bus.clone()), setup })
    }
    fn shape(&self) -> Shape {
        Shape {
            areas: vec![Area::new("regs", 0x1000).accepts(Size::One, Size::One).works(Size::One, Size::One), Bus::by_name()],
            lines_in: vec![],
            lines_out: vec![Lines { name: "sysbus-irq", first: 0, count: 1 }],
        }
    }
    fn state(&mut self) -> &mut MasterState {
        &mut self.s
    }
    fn check(&self, s: &MasterState) -> Result<(), Refused> {
        s.bus.check(&self.setup.bus)
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.hold(cx);
    }
    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        let mut bus = std::mem::take(&mut self.s.bus);
        bus.reset();
        self.s = new_state(bus);
        self.hold(cx);
    }

    fn read(&mut self, place: Place, _size: Size, cx: &mut Cx) -> u64 {
        if place.area == BY_NAME {
            return self.s.bus.get(place.at);
        }
        let of_queue = self.s.controls[2] & OF_QUEUE != 0;
        let value = match place.at {
            0x10..0x18 | 0x1a..0x1f if of_queue => self.read_queue(place.at),
            0x10..0x18 => self.s.addresses[Master::which(place.at)],
            0x1a | 0x1b => self.s.controls[place.at as usize - 0x1a + 3],
            0x1c => self.s.times[0],
            0x1d => self.s.queue_control,
            0x1e => self.s.times[1],
            _ => self.read_same(place.at),
        };
        self.hold(cx);
        value.into()
    }
    fn write(&mut self, place: Place, _size: Size, value: u64, cx: &mut Cx) {
        if place.area == BY_NAME {
            return self.s.bus.set(place.at, value);
        }
        let (of_queue, value) = (self.s.controls[2] & OF_QUEUE != 0, value as u8);
        match place.at {
            0x10..0x18 | 0x1a..0x1f if of_queue => self.write_queue(place.at, value),
            0x10..0x18 => self.s.addresses[Master::which(place.at)] = value,
            0x1a | 0x1b => self.s.controls[place.at as usize - 0x1a + 3] = value,
            0x1c => self.s.times[0] = value,
            0x1d => self.s.queue_control = value,
            0x1e => self.s.times[1] = value,
            _ => self.write_same(place.at, value),
        }
        self.hold(cx);
    }
}
