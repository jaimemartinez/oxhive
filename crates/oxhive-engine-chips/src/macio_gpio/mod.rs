// From: hw/misc/macio/gpio.c
// From: include/hw/misc/macio/gpio.h
//
// Release 10.0.16 of QEMU.
//
// PowerMac NewWorld MacIO GPIO emulation
//
// Copyright (c) 2016 Benjamin Herrenschmidt
// Copyright (c) 2018 Mark Cave-Ayland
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
//! The pins of the newer Macs, that are only there with the chip of the power. Two of them interrupt: that of this chip, and the button that stops a program.
use oxhive_engine_base::*;

pub static KIND: Kind = Kind::of::<MacioGpio>();

const PINS: usize = 36;
const OUT: u8 = 1;
const IN: u8 = 2;
const GOES_OUT: u8 = 4;
/// Its lines, that come in and go out. The first one asks when the pin is low.
pub const POWER: u16 = 1;
pub const STOP: u16 = 9;
const LINES: u16 = 10;
/// Before the pins are their levels, that nobody says.
const LEVELS: u64 = 8;

state! {
    pub struct MacioGpioState: "macio_gpio", version 1 {
        pins: [u8; 36],
    }
}

pub struct MacioGpio(MacioGpioState);

impl MacioGpio {
    fn lines(&self, cx: &mut Cx) {
        cx.set(POWER, self.0.pins[usize::from(POWER)] & IN == 0);
        cx.set(STOP, self.0.pins[usize::from(STOP)] & IN != 0);
    }
}

impl Device for MacioGpio {
    const NAME: &'static str = "macio-gpio";
    type Setup = ();
    type State = MacioGpioState;

    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new((): ()) -> Result<Self, Refused> {
        let mut pins = [0; PINS];
        pins[usize::from(POWER)] = IN;
        Ok(MacioGpio(MacioGpioState { pins }))
    }
    fn shape(&self) -> Shape {
        Shape {
            areas: vec![Area::new("gpio", 0x30).accepts(Size::One, Size::Four).works(Size::One, Size::One)],
            lines_in: vec![Lines { name: "pin", first: 0, count: LINES }],
            lines_out: vec![Lines { name: "sysbus-irq", first: 0, count: LINES }],
        }
    }
    fn state(&mut self) -> &mut MacioGpioState {
        &mut self.0
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.lines(cx);
    }
    /// The others stay as they were, as in the original.
    fn reset(&mut self, why: Reset, cx: &mut Cx) {
        if why == Reset::On {
            self.0.pins = [0; PINS];
        }
        self.0.pins[usize::from(POWER)] |= IN;
        self.lines(cx);
    }
    fn line(&mut self, line: u16, high: bool, cx: &mut Cx) {
        let up = match line {
            POWER => !high,
            STOP => high,
            _ => return,
        };
        let pin = &mut self.0.pins[usize::from(line)];
        *pin = if up { *pin | IN } else { *pin & !IN };
        self.lines(cx);
    }
    fn read(&mut self, place: Place, _: Size, _: &mut Cx) -> u64 {
        place.at.checked_sub(LEVELS).and_then(|n| self.0.pins.get(n as usize)).map_or(0, |p| (*p).into())
    }
    fn write(&mut self, place: Place, _: Size, value: u64, _: &mut Cx) {
        let Some(pin) = place.at.checked_sub(LEVELS).and_then(|n| self.0.pins.get_mut(n as usize)) else { return };
        let value = value as u8 & !IN;
        // One that goes out is seen as it is put.
        *pin = value | if value & GOES_OUT != 0 { (value & OUT) << 1 } else { *pin & IN };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_keeps_the_laws() {
        trial::laws::<MacioGpio>(&());
    }

    #[test]
    fn states_of_before_are_read() {
        trial::old_states::<MacioGpio>(&(), &[include_str!("states/1.hex")]);
    }

    #[test]
    fn its_pins() {
        let machine = Machine::new(Setup { memory: Memory::default(), held: true, nobody_in_ports: 0, nobody: 0 });
        let slot = machine.add("gpio", Made::of::<MacioGpio>(()).unwrap()).unwrap();
        machine.place(&slot, 0, Some((Space::MEMORY, 0)));
        machine.reset_all(Reset::On);
        let mut door = machine.door();
        let mut see = |at: u64| {
            let mut b = [0];
            door.read(Space::MEMORY, at, &mut b);
            (b[0], slot.holds().0[1], slot.holds().0[9])
        };
        assert_eq!((see(0), see(9), see(0x11)), ((0, false, false), (IN, false, false), (0, false, false)));
        machine.set_line(&slot, POWER, true);
        assert_eq!(see(9), (0, true, false));
        machine.set_line(&slot, POWER, false);
        machine.set_line(&slot, STOP, true);
        assert_eq!((see(9), see(0x11)), ((IN, false, true), (IN, false, true)));
        let mut door = machine.door();
        for (value, seen) in [(0xff, 0xff), (0xfe, 0xfc), (0x85, 0x87), (0x81, 0x83)] {
            door.write(Space::MEMORY, 0x2b, &[value]);
            let mut b = [0];
            door.read(Space::MEMORY, 0x2b, &mut b);
            assert_eq!(b, [seen], "{value:x}");
        }
        door.write(Space::MEMORY, 0x2c, &[0xff]);
        let mut b = [0];
        door.read(Space::MEMORY, 0x2c, &mut b);
        assert_eq!(b, [0]);
    }
}
