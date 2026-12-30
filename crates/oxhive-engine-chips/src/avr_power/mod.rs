// From: hw/misc/avr_power.c
//
// Copyright (c) 2019-2020 Michael Rolnik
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
//! One of the saving registers of an ATmega (PRR0, PRR1): each bit that is 1 raises the line of the part that it turns off.
use oxhive_engine_base::*;

pub static KIND: Kind = Kind::of::<Power>();

state! {
    pub struct PowerState: "avr-power", version 1 {
        value: u8,
    }
}

pub struct Power(PowerState);

impl Device for Power {
    const NAME: &'static str = "avr-power";
    type Setup = ();
    type State = PowerState;

    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new((): ()) -> Result<Self, Refused> {
        Ok(Power(PowerState { value: 0 }))
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![Area::new("avr-power", 1).accepts(Size::One, Size::One).works(Size::One, Size::One)], lines_in: vec![], lines_out: vec![Lines { name: "sysbus-irq", first: 0, count: 8 }] }
    }
    fn state(&mut self) -> &mut PowerState {
        &mut self.0
    }
    fn resume(&mut self, cx: &mut Cx) {
        for n in 0..8 {
            cx.set(n, self.0.value >> n & 1 != 0);
        }
    }
    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        self.0.value = 0;
        self.resume(cx);
    }
    fn read(&mut self, _place: Place, _size: Size, _cx: &mut Cx) -> u64 {
        self.0.value.into()
    }
    fn write(&mut self, _place: Place, _size: Size, value: u64, cx: &mut Cx) {
        self.0.value = value as u8;
        self.resume(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_keeps_the_laws() {
        trial::laws::<Power>(&());
    }

    #[test]
    fn states_of_before_are_read() {
        trial::old_states::<Power>(&(), &[include_str!("states/1.hex")]);
    }

    #[test]
    fn each_bit_is_a_line() {
        let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0xff });
        let slot = machine.add("power0", Made::of::<Power>(()).unwrap()).unwrap();
        machine.place(&slot, 0, Some((Space::MEMORY, 0x64)));
        machine.reset_all(Reset::On);
        let mut door = machine.door();
        door.write(Space::MEMORY, 0x64, &[0x8a]);
        let mut value = [0];
        door.read(Space::MEMORY, 0x64, &mut value);
        assert_eq!(value, [0x8a]);
        let levels = |n: &[usize]| (0..8).map(|l| n.contains(&l)).collect::<Vec<_>>();
        assert_eq!(slot.holds().0, levels(&[1, 3, 7]));
        machine.reset_all(Reset::Machine);
        assert_eq!(slot.holds().0, levels(&[]));
    }
}
