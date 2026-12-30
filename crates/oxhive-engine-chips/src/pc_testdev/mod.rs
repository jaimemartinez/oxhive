// From: hw/misc/pc-testdev.c
//
// Copyright (c) 2012 Avi Kivity, Gerd Hoffmann, Marcelo Tosatti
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
//! What the small programs that test a processor of a PC ask of the machine: ports and memory where something is written and read back, and lines of interrupt that go up and down by a write.
use oxhive_engine_base::*;

pub static KIND: Kind = Kind::of::<PcTestdev>();

const MEMORY: usize = 0x10000;
/// Where each area goes: that of memory is the last one.
pub const PLACES: [(Space, u64); 5] = [(Space::PORTS, 0xe0), (Space::PORTS, 0xe4), (Space::PORTS, 0xe8), (Space::PORTS, 0x2000), (Space::MEMORY, 0xff00_0000)];
/// The lines that a PC has for its cards.
const LINES: u16 = 16;

state! {
    pub struct PcTestdevState: "pc-testdev", version 1 {
        /// Seen by two areas: whole, and byte by byte.
        ports: [u8; 4],
        lines: u16,
        memory: Buffer,
    }
}

pub struct PcTestdev {
    s: PcTestdevState,
}

impl Device for PcTestdev {
    const NAME: &'static str = "pc-testdev";
    type Setup = ();
    type State = PcTestdevState;

    /// Nothing of it changes when the machine starts again.
    const OUTLIVES_RESET: bool = true;
    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new((): ()) -> Result<Self, Refused> {
        Ok(PcTestdev { s: PcTestdevState { ports: [0; 4], lines: 0, memory: Buffer::new(MEMORY) } })
    }
    fn shape(&self) -> Shape {
        let bytes = |name, size| Area::new(name, size).works(Size::One, Size::One);
        let areas = vec![
            bytes("pc-testdev-ioport", 4),
            Area::new("pc-testdev-flush-page", 4).accepts(Size::Four, Size::Four),
            bytes("pc-testdev-ioport-byte", 4),
            bytes("pc-testdev-irq-line", 24).accepts(Size::One, Size::One),
            bytes("pc-testdev-iomem", MEMORY as u64),
        ];
        Shape { areas, lines_in: vec![], lines_out: vec![Lines { name: "irq", first: 0, count: LINES }] }
    }
    fn state(&mut self) -> &mut PcTestdevState {
        &mut self.s
    }
    fn check(&self, s: &PcTestdevState) -> Result<(), Refused> {
        if s.memory.as_slice().len() == MEMORY { Ok(()) } else { Err(Refused::new("pc-testdev: its memory has another size")) }
    }
    fn resume(&mut self, cx: &mut Cx) {
        (0..LINES).for_each(|n| cx.set(n, self.s.lines >> n & 1 != 0));
    }
    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        self.resume(cx);
    }
    fn read(&mut self, place: Place, _size: Size, _cx: &mut Cx) -> u64 {
        let from = match place.area {
            0 | 2 => &self.s.ports[..],
            4 => self.s.memory.as_slice(),
            _ => &[],
        };
        from.get(place.at as usize).copied().unwrap_or(0).into()
    }
    fn write(&mut self, place: Place, _size: Size, value: u64, cx: &mut Cx) {
        let at = place.at as usize;
        let to = match place.area {
            0 | 2 => self.s.ports.get_mut(at..at + 1),
            3 if place.at < LINES.into() => {
                self.s.lines = self.s.lines & !(1 << at) | u16::from(value != 0) << at;
                cx.set(at as u16, value != 0);
                None
            }
            4 => self.s.memory.piece(at, 1),
            // The page whose address is written would be seen anew by the processor, that never sees an old one here.
            _ => None,
        };
        if let Some(to) = to {
            to[0] = value as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_keeps_the_laws() {
        trial::laws::<PcTestdev>(&());
    }

    #[test]
    fn states_of_before_are_read() {
        // Its memory comes last and is all zeros: the file has only what goes before it.
        let head = include_str!("states/1.hex").trim();
        let whole = if head.is_empty() { String::new() } else { format!("{head}{}", "00".repeat(MEMORY)) };
        trial::old_states::<PcTestdev>(&(), &[&whole]);
    }

    #[test]
    fn it_gives_back_what_is_written_and_moves_the_lines() {
        let machine = Machine::new(Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
        let slot = machine.add("testdev", KIND.make(&Options::default()).unwrap()).unwrap();
        for (n, place) in PLACES.into_iter().enumerate() {
            machine.place(&slot, n as u16, Some(place));
        }
        machine.reset_all(Reset::On);
        let mut door = machine.door();
        let mut b = [0; 4];
        door.write(Space::PORTS, 0xe0, &0x1234_5678_u32.to_le_bytes());
        door.write(Space::PORTS, 0xe9, &[0xab]);
        door.read(Space::PORTS, 0xe8, &mut b);
        assert_eq!(u32::from_le_bytes(b), 0x1234_ab78);
        door.write(Space::MEMORY, 0xff00_fffc, &[1, 2, 3, 4]);
        door.read(Space::MEMORY, 0xff00_fffc, &mut b);
        assert_eq!(b, [1, 2, 3, 4]);
        door.write(Space::PORTS, 0x2005, &[1]);
        // A PC has no such line for a card.
        door.write(Space::PORTS, 0x2017, &[1]);
        assert_eq!(slot.holds().0.iter().position(|l| *l), Some(5));
        door.write(Space::PORTS, 0x2005, &[0]);
        assert!(!slot.holds().0.contains(&true));
    }
}
