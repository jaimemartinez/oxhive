// Spec: docs/engine-specs/microvm.md
// Public: virtio 1.2, chapter 4.2.2 (the registers of a device in memory)
//! What the small machine has where a PC has its bridge to the slow chips: the interrupts of these and those of PCI, the places of virtio that have nothing in them, and the end of the firmware, which is there again in the memory under 1 MiB after each reset.
use oxhive_engine_base::*;
use std::sync::Arc;

pub static KIND: Kind = Kind::of::<Wires>();

state! {
    pub struct WiresState: "wires", version 1 {
        /// The level of each pin of the 32 devices of PCI, 4 for each.
        pins: [u32; 4],
        isa: u16,
        virtio: u64,
    }
}
const NEW: WiresState = WiresState { pins: [0; 4], isa: 0, virtio: 0 };

const ISA: u16 = 128;
const VIRTIO: u16 = ISA + 16;
/// How many interrupts there are.
pub const MOST: u16 = 48;
/// How long the registers of a device of virtio are.
pub const EACH: u64 = 0x200;
const TOP: u64 = 1 << 20;

#[derive(Clone, Default)]
pub struct Setup {
    /// How many places of virtio.
    pub places: u16,
    /// The interrupt of the first one.
    pub first: u16,
    /// The first of the four interrupts of PCI.
    pub pci: u16,
    /// What ends at 1 MiB.
    pub low: Arc<[u8]>,
}

impl Setup {
    /// Those of one I/O APIC or of two.
    fn out(&self) -> u16 {
        if self.first + self.places > MOST / 2 || self.pci + 4 > MOST / 2 { MOST } else { MOST / 2 }
    }
}

pub struct Wires {
    setup: Setup,
    s: WiresState,
}

impl Wires {
    fn tell(&self, cx: &mut Cx) {
        let mut high = u64::from(self.s.isa) | self.s.virtio << self.setup.first;
        for (word, pins) in (0u16..).zip(self.s.pins) {
            for n in (0..32u16).filter(|n| pins >> n & 1 != 0) {
                // The pins go around by device.
                let (device, pin) = (word * 8 + n / 4, n % 4);
                high |= 1 << (self.setup.pci + (device + pin) % 4);
            }
        }
        for n in 0..self.setup.out() {
            cx.set(n, high >> n & 1 != 0);
        }
    }
}

impl Device for Wires {
    const NAME: &'static str = "wires";
    type Setup = Setup;
    type State = WiresState;

    fn setup(_: &Options) -> Result<Setup, Refused> {
        Ok(Setup { places: 24, first: 24, pci: 16, ..Setup::default() })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        if setup.pci > MOST - 4 || setup.first > MOST || setup.places > MOST - setup.first || setup.low.len() as u64 > TOP {
            return Err(Refused::new("wires: there are not so many"));
        }
        Ok(Wires { setup, s: NEW })
    }
    fn shape(&self) -> Shape {
        let size = u64::from(self.setup.places.max(1)) * EACH;
        Shape {
            areas: vec![Area::new("virtio-mmio", size).accepts(Size::Four, Size::Four).works(Size::Four, Size::Four)],
            lines_in: vec![Lines { name: "pins", first: 0, count: ISA }, Lines { name: "isa", first: ISA, count: 16 }, Lines { name: "virtio", first: VIRTIO, count: self.setup.places }],
            lines_out: vec![Lines { name: "gsi", first: 0, count: self.setup.out() }],
        }
    }
    fn state(&mut self) -> &mut WiresState {
        &mut self.s
    }
    fn check(&self, s: &WiresState) -> Result<(), Refused> {
        if s.virtio >> self.setup.places == 0 { Ok(()) } else { Err(Refused::new("wires: it has more places than there are")) }
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.tell(cx);
    }
    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        self.s = NEW;
        if !self.setup.low.is_empty() {
            // With less memory than that there is no machine.
            let _ = cx.memory().write(TOP - self.setup.low.len() as u64, &self.setup.low);
        }
        self.tell(cx);
    }
    fn read(&mut self, place: Place, _size: Size, _cx: &mut Cx) -> u64 {
        // "virt", the version of before, and a device that is none.
        match place.at % EACH {
            0 => 0x7472_6976,
            4 => 1,
            0xc => 0x554d_4551,
            _ => 0,
        }
    }
    fn write(&mut self, _place: Place, _size: Size, _value: u64, _cx: &mut Cx) {}
    fn line(&mut self, line: u16, high: bool, cx: &mut Cx) {
        if line < ISA {
            let (word, bit) = (&mut self.s.pins[usize::from(line / 32)], 1 << (line % 32));
            *word = if high { *word | bit } else { *word & !bit };
        } else if line < VIRTIO {
            let bit = 1 << (line - ISA);
            self.s.isa = if high { self.s.isa | bit } else { self.s.isa & !bit };
        } else {
            let bit = 1 << (line - VIRTIO);
            self.s.virtio = if high { self.s.virtio | bit } else { self.s.virtio & !bit };
        }
        self.tell(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn it_keeps_the_laws() {
        trial::laws::<Wires>(&Wires::setup(&Options::default()).unwrap());
    }

    #[test]
    fn states_of_before_are_read() {
        trial::old_states::<Wires>(&Wires::setup(&Options::default()).unwrap(), &[include_str!("states/1.hex")]);
    }

    #[derive(Default)]
    struct High(Mutex<u64>);
    impl Sink for High {
        fn line(&self, n: u16, high: bool) {
            let mut all = self.0.lock().unwrap();
            *all = if high { *all | 1 << n } else { *all & !(1 << n) };
        }
    }

    #[test]
    fn where_each_one_goes() {
        let memory = Memory::new(vec![Part { start: 0, len: 2 << 20, file: None, read_only: false }]).unwrap();
        let machine = Machine::new(oxhive_engine_base::Setup { memory: memory.clone(), held: true, nobody_in_ports: 0xff, nobody: 0 });
        let slot = machine.add("wires", Made::of::<Wires>(Setup { places: 8, first: 16, pci: 12, low: (*b"end.").into() }).unwrap()).unwrap();
        machine.place(&slot, 0, Some((Space::MEMORY, 0xfeb0_0000)));
        let high = Arc::new(High::default());
        for n in 0..24 {
            machine.join_sink(&slot, n, high.clone(), n);
        }
        let mut b = [0; 4];
        for _ in 0..2 {
            memory.write(TOP - 4, b"gone").unwrap();
            machine.reset_all(Reset::On);
            memory.read(TOP - 4, &mut b).unwrap();
            assert_eq!(&b, b"end.");
        }
        // The first pin of device 1 and the second of device 0 have the same interrupt.
        for (line, level, all) in [(4, true, 1 << 13), (1, true, 1 << 13), (4, false, 1 << 13), (1, false, 0), (ISA + 4, true, 1 << 4), (127, true, 1 << 4 | 1 << 14), (VIRTIO + 7, true, 1 << 4 | 1 << 14 | 1 << 23)] {
            machine.set_line(&slot, line, level);
            assert_eq!(*high.0.lock().unwrap(), all, "{line} {level}");
        }
        let mut door = machine.door();
        door.read(Space::MEMORY, 0xfeb0_0e00, &mut b);
        assert_eq!(&b, b"virt");
        door.read(Space::MEMORY, 0xfeb0_0e08, &mut b);
        assert_eq!(b, [0; 4]);
    }
}
