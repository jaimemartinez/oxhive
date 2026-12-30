// Own
//! The small machine, without a processor: the test does what one would do.
use oxhive_engine_base::{Door, Options, Part, Reset, Sink, Space};
use oxhive_engine_boards::microvm::{How, microvm};
use oxhive_engine_boards::{Pc, Wanted};
use oxhive_engine_chips::ged;
use oxhive_engine_pci::sample;
use std::sync::{Arc, Mutex};

const MIB: u64 = 1 << 20;

fn wanted(kernel: bool) -> Wanted {
    let mut firmware = vec![0xf4; 128 << 10];
    firmware[(128 << 10) - 16] = 0xea;
    Wanted { memory: vec![Part { start: 0, len: 128 * MIB, file: None, read_only: false }], firmware, serials: 1, kernel, held: true, ..Wanted::default() }
}
fn options(all: &[(&str, &str)]) -> Options {
    Options(all.iter().map(|(n, v)| (n.to_string(), v.to_string())).collect())
}
fn read(door: &mut Door, space: Space, at: u64, len: usize) -> u64 {
    let mut b = [0; 8];
    door.read(space, at, &mut b[..len]);
    u64::from_le_bytes(b)
}

#[derive(Default)]
struct High(Mutex<u64>);
impl Sink for High {
    fn line(&self, n: u16, high: bool) {
        let mut all = self.0.lock().unwrap();
        *all = if high { *all | 1 << n } else { *all & !(1 << n) };
    }
}

/// Any device with one area and one line, in the place of one of virtio.
fn put(pc: &mut Pc, name: &str, bus: Option<&str>) -> Result<(), String> {
    let options = options(&bus.map(|b| ("bus", b)).into_iter().collect::<Vec<_>>());
    pc.virtio(name, &ged::KIND, options).map(|_| ()).map_err(|e| e.to_string())
}

#[test]
fn what_there_is_and_where() {
    let mut pc = microvm(wanted(false), How::default(), vec![7; 128 << 10].into()).unwrap();
    put(&mut pc, "a", None).unwrap();
    put(&mut pc, "b", Some("virtio-mmio-bus.3")).unwrap();
    put(&mut pc, "c", None).unwrap();
    assert!(put(&mut pc, "d", Some("virtio-mmio-bus.3")).unwrap_err().contains("is full"));
    assert!(put(&mut pc, "d", Some("virtio-mmio-bus.24")).unwrap_err().contains("not found"));
    assert_eq!(pc.small.as_ref().unwrap().taken().collect::<Vec<_>>(), [3, 22, 23]);
    assert!(pc.add("card", &sample::KIND, Options::default()).is_err());
    pc.ready().unwrap();
    pc.machine.reset_all(Reset::On);
    let mut door = pc.machine.door();
    // A place with nothing, the end of the firmware in its two places, the serial port, the two I/O APICs and no bus.
    for (space, at, len, value) in [
        (Space::MEMORY, 0xfeb0_0000, 4, 0x7472_6976),
        (Space::MEMORY, 0xfeb0_0008, 4, 0),
        (Space::MEMORY, 0xffff_fff0, 1, 0xea),
        (Space::MEMORY, 0xffff0, 1, 7),
        (Space::PORTS, 0x3fd, 1, 0x60),
        (Space::MEMORY, 0xfec0_0000, 4, 0),
        (Space::MEMORY, 0xfec1_0000, 4, 0),
        (Space::PORTS, 0xcf8, 4, 0xffff_ffff),
    ] {
        assert_eq!(read(&mut door, space, at, len), value, "{at:#x}");
    }
    // Here that memory is as any other, until the next reset.
    door.write(Space::MEMORY, 0xffff0, &[1]);
    assert_eq!(read(&mut door, Space::MEMORY, 0xffff0, 1), 1);
    pc.machine.reset_all(Reset::Machine);
    assert_eq!(read(&mut door, Space::MEMORY, 0xffff0, 1), 7);
}

#[test]
fn the_interrupts() {
    for (how, line) in [(How { second: Some(false), ..How::default() }, 16 + 7), (How { acpi: false, ..How::default() }, 5 + 7)] {
        let mut pc = microvm(wanted(true), how, Arc::default()).unwrap();
        put(&mut pc, "a", None).unwrap();
        let high = Arc::new(High::default());
        pc.interrupts(high.clone());
        pc.ready().unwrap();
        pc.machine.reset_all(Reset::On);
        let south = &pc.south;
        let first = south.shape().lines_in.iter().find(|l| l.name == "virtio").unwrap().first;
        pc.machine.set_line(south, first + 7, true);
        assert_eq!(*high.0.lock().unwrap(), 1 << line);
    }
    assert!(microvm(wanted(true), How { second: Some(true), ..How::default() }, Arc::default()).is_err());
}

#[test]
fn with_pci_express() {
    let mut pc = microvm(wanted(false), How { pcie: true, ..How::default() }, Arc::default()).unwrap();
    pc.add("card", &sample::KIND, Options::default()).unwrap();
    pc.port("port", options(&[("chassis", "1")])).unwrap();
    pc.ready().unwrap();
    pc.machine.reset_all(Reset::On);
    let mut door = pc.machine.door();
    let names = [0, 1, 2, 3].map(|n| read(&mut door, Space::MEMORY, 0xe000_0000 + (n << 15), 4));
    assert_eq!(names, [0x0008_1b36, 0x10ff_1af4, 0x000c_1b36, 0xffff_ffff]);
}
