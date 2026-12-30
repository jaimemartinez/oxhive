// From: hw/i386/port92.c
//
// Copyright (c) 2003-2004 Fabrice Bellard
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
//! The port 0x92 of a PC, the quick way to open the line 20 of the addresses and to start the machine again.
use oxhive_engine_base::*;

pub static KIND: Kind = Kind::of::<Port92>();

state! {
    pub struct Port92State: "port92", version 1 {
        value: u8,
    }
}

const RESTART: u8 = 1;
const A20: u8 = 2;

pub struct Port92(Port92State);

impl Device for Port92 {
    const NAME: &'static str = "port92";
    type Setup = ();
    type State = Port92State;

    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new((): ()) -> Result<Self, Refused> {
        Ok(Port92(Port92State { value: 0 }))
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![Area::new("port92", 1).works(Size::One, Size::One)], lines_in: vec![], lines_out: vec![Lines { name: "a20", first: 0, count: 1 }] }
    }
    fn state(&mut self) -> &mut Port92State {
        &mut self.0
    }
    fn resume(&mut self, cx: &mut Cx) {
        cx.set(0, self.0.value & A20 != 0);
    }
    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        self.0.value = 0;
        self.resume(cx);
    }
    fn read(&mut self, _place: Place, _size: Size, _cx: &mut Cx) -> u64 {
        self.0.value.into()
    }
    fn write(&mut self, _place: Place, _size: Size, value: u64, cx: &mut Cx) {
        let before = std::mem::replace(&mut self.0.value, value as u8);
        cx.set(0, self.0.value & A20 != 0);
        if self.0.value & !before & RESTART != 0 {
            cx.tell(Tell::Restart);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_keeps_the_laws() {
        trial::laws::<Port92>(&());
    }

    #[test]
    fn states_of_before_are_read() {
        trial::old_states::<Port92>(&(), &[include_str!("states/1.hex")]);
    }
}
