// From: hw/xtensa/xtfpga.c
//
// Copyright (c) 2011, Max Filippov, Open Source and Linux Lab.
// All rights reserved.
//
// Redistribution and use in source and binary forms, with or without
// modification, are permitted provided that the following conditions are met:
//     * Redistributions of source code must retain the above copyright
//       notice, this list of conditions and the following disclaimer.
//     * Redistributions in binary form must reproduce the above copyright
//       notice, this list of conditions and the following disclaimer in the
//       documentation and/or other materials provided with the distribution.
//     * Neither the name of the Open Source and Linux Lab nor the
//       names of its contributors may be used to endorse or promote products
//       derived from this software without specific prior written permission.
//
// THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS"
// AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
// IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE
// ARE DISCLAIMED. IN NO EVENT SHALL THE AUTHOR BE LIABLE FOR ANY
// DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES
// (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES;
// LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND
// ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT
// (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF THIS
// SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
//! What a board of Tensilica with an FPGA says of itself: its date, how quick its processor is, its lights and its switches; and by it the board starts again.
use oxhive_engine_base::*;

pub static KIND: Kind = Kind::of::<XtFpga>();

/// How much there is for all the devices of such a board. Where nobody is it reads 0: that is the second area.
pub const DEVICES: u64 = 224 << 20;
const DATE: u64 = 0x0927_2011;
/// What has to be written to start again.
const AGAIN: u64 = 0xdead;

#[derive(Clone, Debug)]
pub struct Setup {
    /// Of the processor, in a second.
    pub frequency: u32,
    /// That of the processor.
    pub order: Order,
}

state! {
    pub struct XtFpgaState: "xtfpga", version 1 {
        lights: u32,
    }
}

pub struct XtFpga {
    setup: Setup,
    s: XtFpgaState,
}

impl Device for XtFpga {
    const NAME: &'static str = "xtfpga";
    type Setup = Setup;
    type State = XtFpgaState;

    const OPTIONS: &'static [Opt] = &[Opt { name: "frequency", kind: "number", about: "how quick the processor is, in Hz" }, Opt { name: "big", kind: "yes", about: "the processor puts first the highest byte" }];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        let order = if options.yes("big")? == Some(true) { Order::Big } else { Order::Little };
        Ok(Setup { frequency: options.fitting("frequency")?.unwrap_or(10_000_000), order })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        Ok(XtFpga { setup, s: XtFpgaState { lights: 0 } })
    }
    fn shape(&self) -> Shape {
        let area = |name, size| Area::new(name, size).order(self.setup.order);
        Shape { areas: vec![area("xtfpga.fpga", 0x10000), area("xtfpga.io", DEVICES)], lines_in: vec![], lines_out: vec![] }
    }
    fn state(&mut self) -> &mut XtFpgaState {
        &mut self.s
    }
    fn resume(&mut self, _cx: &mut Cx) {}
    fn reset(&mut self, _why: Reset, _cx: &mut Cx) {
        self.s.lights = 0;
    }
    fn read(&mut self, place: Place, _size: Size, _cx: &mut Cx) -> u64 {
        match (place.area, place.at) {
            (0, 0) => DATE,
            (0, 4) => self.setup.frequency.into(),
            (0, 8) => self.s.lights.into(),
            // The switches, at 0xc, are all off.
            _ => 0,
        }
    }
    fn write(&mut self, place: Place, _size: Size, value: u64, cx: &mut Cx) {
        match (place.area, place.at) {
            (0, 8) => self.s.lights = value as u32,
            (0, 0x10) if value == AGAIN => cx.tell(Tell::Restart),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn it_keeps_the_laws() {
        for order in [Order::Little, Order::Big] {
            trial::laws::<XtFpga>(&Setup { frequency: 40_000_000, order });
        }
    }

    #[test]
    fn states_of_before_are_read() {
        trial::old_states::<XtFpga>(&Setup { frequency: 1, order: Order::Little }, &[include_str!("states/1.hex")]);
    }

    #[test]
    fn it_says_what_the_board_is_and_starts_it_again() {
        let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
        let slot = machine.add("fpga", KIND.make(&Options(vec![("frequency".into(), "40000000".into())])).unwrap()).unwrap();
        machine.place(&slot, 0, Some((Space::MEMORY, 0)));
        machine.reset_all(Reset::On);
        let told = Arc::new(Mutex::new(Vec::new()));
        let to = told.clone();
        machine.listen(Box::new(move |_, what| to.lock().unwrap().push(what.clone())));
        let mut door = machine.door();
        door.write(Space::MEMORY, 8, &0x55_u32.to_le_bytes());
        let mut get = |at| {
            let mut b = [0; 4];
            door.read(Space::MEMORY, at, &mut b);
            u32::from_le_bytes(b)
        };
        assert_eq!([0, 4, 8, 12, 16].map(&mut get), [0x0927_2011, 40_000_000, 0x55, 0, 0]);
        let mut door = machine.door();
        door.write(Space::MEMORY, 0x10, &1_u32.to_le_bytes());
        assert!(told.lock().unwrap().is_empty());
        door.write(Space::MEMORY, 0x10, &0xdead_u32.to_le_bytes());
        assert_eq!(*told.lock().unwrap(), [Tell::Restart]);
    }
}
