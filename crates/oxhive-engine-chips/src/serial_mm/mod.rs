// From: hw/char/serial-mm.c
//
// Copyright (c) 2003-2004 Fabrice Bellard
// Copyright (c) 2008 Citrix Systems, Inc.
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL
// THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
// THE SOFTWARE.
//! The serial port of a PC where it is seen in memory, as many boards that are no PC have it: the same registers, each one at `1 << regshift` bytes of the one before, and in the order of bytes of its board.
//! All the rest is `serial`, and so is its state.
use crate::serial::{self, Serial, SerialState};
use oxhive_engine_base::*;

pub static KIND: Kind = Kind::of::<SerialMm>();

/// So that its registers end somewhere: with this one they already take 32 GiB.
const MOST: u8 = 32;

#[derive(Clone, Debug)]
pub struct Setup {
    pub regshift: u8,
    pub order: Order,
    pub port: serial::Setup,
}
impl Default for Setup {
    fn default() -> Self {
        Setup { regshift: 0, order: Order::Little, port: serial::Setup::default() }
    }
}

pub struct SerialMm {
    regshift: u8,
    order: Order,
    port: Serial,
}

impl Device for SerialMm {
    const NAME: &'static str = "serial-mm";
    type Setup = Setup;
    type State = SerialState;

    const OPTIONS: &'static [Opt] = &[
        Opt { name: "regshift", kind: "number", about: "each register is at 1 << regshift bytes of the one before" },
        Opt { name: "endianness", kind: "number", about: "the order of its bytes: 1 big, 2 little" },
        Opt { name: "baudbase", kind: "number", about: "the speed with a divisor of 1" },
        Opt { name: "wakeup", kind: "yes", about: "a letter that comes wakes up a machine that sleeps" },
    ];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        let order = match options.number("endianness")? {
            Some(1) => Order::Big,
            None | Some(2) => Order::Little,
            // 0 is that of the processor, and only the board knows it.
            Some(n) => return Err(Refused::new(format!("endianness={n}: it is 1 (big) or 2 (little)"))),
        };
        Ok(Setup { regshift: options.fitting("regshift")?.unwrap_or(0), order, port: Serial::setup(options)? })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        if setup.regshift > MOST {
            return Err(Refused::new(format!("regshift={}: it is {MOST} at most", setup.regshift)));
        }
        Ok(SerialMm { regshift: setup.regshift, order: setup.order, port: Serial::new(setup.port)? })
    }
    fn shape(&self) -> Shape {
        // However wide the access is, it is of one register.
        let area = Area::new("serial", 8 << self.regshift).accepts(Size::One, Size::Eight).works(Size::One, Size::Eight).order(self.order);
        Shape { areas: vec![area], lines_in: vec![], lines_out: vec![Lines { name: "sysbus-irq", first: 0, count: 1 }] }
    }
    fn state(&mut self) -> &mut SerialState {
        self.port.state()
    }

    fn check(&self, s: &SerialState) -> Result<(), Refused> {
        self.port.check(s)
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.port.resume(cx);
    }
    fn reset(&mut self, why: Reset, cx: &mut Cx) {
        self.port.reset(why, cx);
    }
    fn read(&mut self, place: Place, _size: Size, cx: &mut Cx) -> u64 {
        self.port.read(Place { at: place.at >> self.regshift, ..place }, Size::One, cx)
    }
    fn write(&mut self, place: Place, _size: Size, value: u64, cx: &mut Cx) {
        self.port.write(Place { at: place.at >> self.regshift, ..place }, Size::One, value & 0xff, cx);
    }
    fn due(&mut self, timer: u16, cx: &mut Cx) {
        self.port.due(timer, cx);
    }
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx) {
        self.port.answered(ask, answer, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_keeps_the_laws() {
        trial::laws::<SerialMm>(&Setup::default());
        trial::laws::<SerialMm>(&Setup { regshift: 2, order: Order::Big, port: serial::Setup::default() });
    }

    #[test]
    fn states_of_before_are_read() {
        trial::old_states::<SerialMm>(&Setup::default(), &[include_str!("states/1.hex")]);
    }

    #[test]
    fn what_it_is_made_with_is_looked_at() {
        let make = |o: &[(&str, &str)]| KIND.make(&Options(o.iter().map(|(n, v)| (n.to_string(), v.to_string())).collect()));
        assert!(make(&[("regshift", "2"), ("endianness", "1"), ("baudbase", "230400")]).is_ok());
        for bad in [("regshift", "33"), ("regshift", "256"), ("endianness", "0"), ("endianness", "3"), ("baudbase", "0")] {
            assert!(make(&[bad]).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn each_register_is_at_its_distance_and_in_its_order() {
        for (regshift, order) in [(0, Order::Little), (0, Order::Big), (2, Order::Little), (2, Order::Big), (3, Order::Big)] {
            let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0xff });
            let slot = machine.add("uart", Made::of::<SerialMm>(Setup { regshift, order, port: serial::Setup::default() }).unwrap()).unwrap();
            machine.place(&slot, 0, Some((Space::MEMORY, 0x1000)));
            machine.reset_all(Reset::On);
            let mut door = machine.door();
            let at = |n: u64| 0x1000 + (n << regshift);
            for (n, value) in [0, 0, 1, 0, 8, 0x60, 0xb0, 0].into_iter().enumerate() {
                let mut b = [0];
                door.read(Space::MEMORY, at(n as u64), &mut b);
                assert_eq!(b, [value], "{n} at {regshift}");
            }
            // A wide one is one register: its number is the letter, and what is above it is lost.
            let wide = 1 << regshift;
            let mut b = vec![0; wide];
            order.bytes(0x1122_3344_5566_775a, &mut b);
            door.write(Space::MEMORY, at(7), &b);
            let mut b = vec![0xee; wide];
            door.read(Space::MEMORY, at(7), &mut b);
            assert_eq!(order.number(&b), 0x5a, "{regshift} {order:?}");
        }
    }
}
