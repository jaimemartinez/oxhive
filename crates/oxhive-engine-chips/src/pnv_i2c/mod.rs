// Spec: docs/engine-specs/ppc64-first.md
//! A controller of I2C of POWER9 and POWER10, among the inner registers of the chip. It has several ports, each one with a bus of its own, and does one order at a time.
//!
//! A byte goes to the bus, or comes from it, when the processor writes or takes one: there is never anything to wait for.
use crate::i2c::Bus;
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<PnvI2c>();

/// The bus of each one of its ports.
#[derive(Clone, Debug)]
pub struct Setup {
    pub ports: Vec<Bus>,
}
impl Setup {
    /// So many ports with nothing in them.
    pub fn empty(ports: usize) -> Setup {
        Setup { ports: vec![Bus::new(); ports] }
    }
}

/// How many there can be: a port is said with six bits.
pub const MOST: usize = 64;

state! {
    pub struct PnvI2cState: "pnv-i2c", version 1 {
        ports: Vec<Bus>,
        order: u64,
        mode: u64,
        levels: u64,
        mask: u64,
        state: u64,
        /// The port of the order that is being done, or that did not let go of its bus.
        holds: Option<u8>,
        /// What is left of the order on the side of the bus, and on that of the processor.
        bus_left: u16,
        processor_left: u16,
        queue: Fifo<8>,
    }
}

pub struct PnvI2c {
    made: Vec<Bus>,
    s: PnvI2cState,
}

/// Bit `n` counted from the high one.
const fn bit(n: u32) -> u64 {
    1 << (63 - n)
}

mod register {
    pub const QUEUE: u64 = 4;
    pub const ORDER: u64 = 5;
    pub const MODE: u64 = 6;
    pub const LEVELS: u64 = 7;
    pub const MASK: u64 = 8;
    pub const CAUSES: u64 = 9;
    pub const CAUSES_WITH_MASK: u64 = 0xa;
    pub const STATE: u64 = 0xb;
    pub const MORE: u64 = 0xc;
    pub const LEFT: u64 = 0xd;
    pub const BUSY: u64 = 0xe;
}
mod order {
    use super::bit;
    pub const START: u64 = bit(0);
    pub const ADDRESS: u64 = bit(1);
    pub const STOP: u64 = bit(3);
    pub const READS: u64 = bit(15);
}
mod state {
    use super::bit;
    pub const NOT_VALID: u64 = bit(0);
    pub const TOO_MUCH: u64 = bit(2);
    pub const NOTHING_LEFT: u64 = bit(3);
    pub const NOBODY: u64 = bit(5);
    pub const WANTS: u64 = bit(6);
    pub const DONE: u64 = bit(7);
    pub const ERRORS: u64 = 0xfc80_0000_0000_0000;
    /// Both wires.
    pub const HIGH: u64 = bit(20) | bit(21);
    /// Those that are kept. The rest is worked out.
    pub const KEPT: u64 = ERRORS | DONE;
}

impl PnvI2c {
    fn fresh(ports: Vec<Bus>) -> PnvI2cState {
        PnvI2cState { ports, order: 0, mode: 0, levels: 0, mask: 0, state: state::DONE, holds: None, bus_left: 0, processor_left: 0, queue: Fifo::new() }
    }
    fn reads(&self) -> bool {
        self.s.order & order::READS != 0
    }
    fn is_busy(&self) -> bool {
        self.s.state & state::DONE == 0
    }
    fn state_now(&self) -> u64 {
        let s = &self.s;
        let wants = if self.reads() { !s.queue.is_empty() } else { self.is_busy() && s.processor_left != 0 };
        s.state | if wants { state::WANTS } else { 0 } | (s.ports.len() as u64 - 1) << 48 | state::HIGH | (s.queue.len() as u64) << 32
    }
    fn causes(&self) -> u64 {
        self.state_now() >> 16 & 0xffff_ffff_0000
    }
    fn tell(&self, cx: &mut Cx) {
        cx.set(0, self.causes() & self.s.mask != 0);
    }
    fn bus(&mut self) -> Option<&mut Bus> {
        self.s.holds.and_then(|p| self.s.ports.get_mut(usize::from(p)))
    }
    fn lets_go(&mut self) {
        if let Some(bus) = self.bus() {
            bus.stop();
        }
        self.s.holds = None;
    }
    fn ends(&mut self) {
        if self.s.order & order::STOP != 0 {
            self.lets_go();
        }
        self.s.state |= state::DONE;
    }
    /// The next byte of the bus goes to the queue.
    fn fetch(&mut self) {
        if self.s.bus_left == 0 || self.s.queue.is_full() {
            return;
        }
        let byte = self.bus().map_or(0xff, Bus::read);
        self.s.queue.push(byte);
        self.s.bus_left -= 1;
        if self.s.bus_left == 0 {
            self.ends();
        }
    }
    fn begins(&mut self, order: u64) {
        let len = (order >> 32) as u16;
        let port = (self.s.mode >> 42 & 0x3f) as u8;
        let none = order & (order::START | order::ADDRESS | order::STOP) == 0 && len == 0;
        if self.is_busy() || none || usize::from(port) >= self.s.ports.len() {
            self.s.state |= state::NOT_VALID;
            return;
        }
        if self.s.holds.is_some_and(|p| p != port) {
            self.lets_go();
        }
        let s = &mut self.s;
        (s.order, s.bus_left, s.processor_left, s.queue) = (order, len, len, Fifo::new());
        s.state &= !state::DONE;
        if order & (order::START | order::ADDRESS) != 0 {
            s.holds = Some(port);
            let there = self.bus().is_some_and(|b| b.start((order >> 49 & 0x7f) as u8, order & order::READS != 0));
            if !there {
                (self.s.bus_left, self.s.processor_left) = (0, 0);
                self.s.state |= state::NOBODY;
                self.ends();
                return;
            }
        }
        if len == 0 {
            self.ends();
        } else if self.reads() {
            self.fetch();
        }
    }
    fn send(&mut self, byte: u8) {
        if self.reads() || self.s.bus_left == 0 {
            self.s.state |= state::NOTHING_LEFT;
            return;
        }
        self.s.processor_left -= 1;
        self.s.bus_left -= 1;
        if !self.bus().is_some_and(|b| b.write(byte)) {
            self.s.state |= state::NOBODY;
            (self.s.bus_left, self.s.processor_left) = (0, 0);
        }
        if self.s.bus_left == 0 {
            self.ends();
        }
    }
    fn take(&mut self) -> u8 {
        let Some(byte) = self.s.queue.pop() else {
            self.s.state |= if self.s.processor_left == 0 { state::NOTHING_LEFT } else { state::TOO_MUCH };
            return 0xff;
        };
        self.s.processor_left = self.s.processor_left.saturating_sub(1);
        self.fetch();
        byte
    }
}

impl Device for PnvI2c {
    const NAME: &'static str = "pnv-i2c";
    type Setup = Setup;
    type State = PnvI2cState;

    const OPTIONS: &'static [Opt] = &[Opt { name: "num-busses", kind: "number", about: "how many ports it has" }];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        let ports = options.number("num-busses")?.unwrap_or(1);
        Ok(Setup::empty(usize::try_from(ports).unwrap_or(usize::MAX).min(MOST + 1)))
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        if setup.ports.is_empty() || setup.ports.len() > MOST {
            return Err(Refused::new(format!("it has between 1 and {MOST} ports")));
        }
        Ok(PnvI2c { s: PnvI2c::fresh(setup.ports.clone()), made: setup.ports })
    }
    fn shape(&self) -> Shape {
        Shape {
            areas: vec![Area::new("xscom-i2c", 0x1000).accepts(Size::Eight, Size::Eight).works(Size::Eight, Size::Eight).order(Order::Big)],
            lines_in: vec![],
            lines_out: vec![Lines { name: "psi-irq", first: 0, count: 1 }],
        }
    }
    fn state(&mut self) -> &mut PnvI2cState {
        &mut self.s
    }
    fn check(&self, s: &PnvI2cState) -> Result<(), Refused> {
        if s.ports.len() != self.made.len() {
            return Err(Refused::new("it has another number of ports"));
        }
        for (a, b) in s.ports.iter().zip(&self.made) {
            a.check(b)?;
        }
        let busy = s.state & state::DONE == 0;
        let reads = s.order & order::READS != 0;
        let queued = s.queue.len();
        let left = if reads { usize::from(s.processor_left) == usize::from(s.bus_left) + queued } else { s.processor_left == s.bus_left && queued == 0 };
        let good = s.state & !state::KEPT == 0 && busy == (s.bus_left != 0) && left && s.holds.is_none_or(|p| usize::from(p) < s.ports.len());
        if good { Ok(()) } else { Err(Refused::new("what is left of its order does not agree with its queue")) }
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.tell(cx);
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        let mut ports = std::mem::take(&mut self.s.ports);
        ports.iter_mut().for_each(Bus::reset);
        self.s = PnvI2c::fresh(ports);
        self.tell(cx);
    }

    fn read(&mut self, place: Place, _: Size, cx: &mut Cx) -> u64 {
        let s = &self.s;
        let value = match place.at >> 3 {
            register::QUEUE => u64::from(self.take()) << 56,
            register::ORDER => s.order,
            register::MODE => s.mode,
            register::LEVELS => s.levels,
            register::MASK => s.mask,
            register::CAUSES => self.causes(),
            register::CAUSES_WITH_MASK => self.causes() & s.mask,
            register::STATE => self.state_now(),
            register::MORE => {
                let queued = s.queue.len() as u64;
                let over = queued > s.levels >> 44 & 0xf;
                let under = queued < s.levels >> 36 & 0xf;
                let busy = if s.holds.is_some() { bit(24) | bit(25) } else { 0 };
                8 << 56 | u64::from(over) << 41 | u64::from(under) << 40 | busy | 23 << 32
            }
            register::LEFT => u64::from(s.bus_left) << 48 | u64::from(s.processor_left) << 32,
            register::BUSY => s.holds.map_or(0, |p| 1 << (p & 63)),
            _ => u64::MAX,
        };
        self.tell(cx);
        value
    }
    fn write(&mut self, place: Place, _: Size, value: u64, cx: &mut Cx) {
        match place.at >> 3 {
            register::QUEUE => self.send((value >> 56) as u8),
            register::ORDER => self.begins(value),
            register::MODE => self.s.mode = value,
            register::LEVELS => self.s.levels = value,
            register::MASK => self.s.mask = value,
            register::CAUSES => self.s.mask |= value,
            register::CAUSES_WITH_MASK => self.s.mask &= value,
            register::STATE => {
                self.lets_go();
                let ports = std::mem::take(&mut self.s.ports);
                self.s = PnvI2c::fresh(ports);
            }
            register::MORE => {
                let s = &mut self.s;
                // An order that was going ends here.
                s.state = state::DONE;
                (s.queue, s.bus_left, s.processor_left) = (Fifo::new(), 0, 0);
            }
            _ => {}
        }
        self.tell(cx);
    }
}
