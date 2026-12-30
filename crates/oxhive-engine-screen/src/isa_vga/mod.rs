// From: hw/display/vga-isa.c
//
// Release 10.0.16 of QEMU.
//
// Copyright (c) 2003 Fabrice Bellard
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
//! A VGA of the ISA bus. It places itself: there is only one in a machine.
use crate::card::{BIG_FIRST, CHAINED, Is, RANK_CHAINED, VGAMEM, WHOLE, legacy, read, video, window, write};
use crate::chip::{Vga, VgaState};
use oxhive_engine_base::*;
use oxhive_engine_pci::Bus;

pub static KIND: Kind = Kind::of::<IsaVga>();

/// Where all its memory is, too.
const WHOLE_AT: u64 = 0xe000_0000;

#[derive(Clone)]
pub struct How {
    video: Memory,
    size: u64,
    big_first: bool,
    /// The memory of the bus where it is: a chipset shows there what the firmware does not hide.
    bus: Space,
}

pub struct IsaVga {
    chip: Vga,
    how: How,
    areas: Vec<Is>,
}

impl IsaVga {
    fn chained(&self, cx: &mut Cx) {
        let own = cx.own();
        cx.window(CHAINED, self.chip.direct().and_then(|(at, len, from)| window(self.how.bus, at, len, RANK_CHAINED, own, from)));
    }
}

impl Device for IsaVga {
    const NAME: &'static str = "isa-vga";
    type Setup = How;
    type State = VgaState;

    const OPTIONS: &'static [Opt] = &[VGAMEM, BIG_FIRST];
    fn setup(options: &Options) -> Result<How, Refused> {
        let (video, size) = video(options, 8)?;
        Ok(How { video, size, big_first: options.yes(BIG_FIRST.name)?.unwrap_or(false), bus: Bus::ROOT.memory() })
    }
    fn new(how: How) -> Result<Self, Refused> {
        Ok(IsaVga { chip: Vga::new(how.video.clone(), how.size, how.big_first)?, how, areas: legacy().into_iter().map(|a| a.0).collect() })
    }
    fn shape(&self) -> Shape {
        Shape { areas: legacy().into_iter().map(|a| a.1).collect(), lines_in: vec![], lines_out: vec![] }
    }
    fn memory(&self) -> Option<Memory> {
        Some(self.how.video.clone())
    }
    fn apart(how: &How) -> How {
        // Only in a trial.
        How { video: how.video.copied().expect("memory for a trial"), ..how.clone() }
    }
    fn state(&mut self) -> &mut VgaState {
        &mut self.chip.s
    }
    fn check(&self, state: &VgaState) -> Result<(), Refused> {
        self.chip.check(state)
    }

    fn resume(&mut self, cx: &mut Cx) {
        for (n, (is, _, ports, at)) in (0..).zip(legacy()) {
            cx.place(n, Some((if ports { Space::PORTS } else { self.how.bus }, at)));
            if is == Is::Memory {
                cx.rank(n, 1);
            }
        }
        let own = cx.own();
        cx.window(WHOLE, window(self.how.bus, WHOLE_AT, self.how.size, 1, own, 0));
        self.chained(cx);
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        self.chip.reset();
        self.resume(cx);
    }

    fn read(&mut self, place: Place, size: Size, _: &mut Cx) -> u64 {
        self.areas.get(usize::from(place.area)).map_or(0, |is| read(&mut self.chip, *is, &[], place.at, size))
    }
    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut Cx) {
        let Some(is) = self.areas.get(usize::from(place.area)).copied() else { return };
        write(&mut self.chip, is, place.at, size, value);
        if is != Is::Memory {
            self.chained(cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn how() -> How {
        How { bus: Space::MEMORY, ..IsaVga::setup(&Options(vec![("vgamem_mb".into(), "1".into())])).unwrap() }
    }

    #[test]
    fn it_keeps_the_laws() {
        trial::laws::<IsaVga>(&how());
    }

    #[test]
    fn states_of_before_are_read() {
        trial::old_states::<IsaVga>(&how(), &[include_str!("states/1.hex")]);
    }
}
