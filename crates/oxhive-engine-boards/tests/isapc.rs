// Own
//! The PC without PCI, without a processor: the test does what one would do.
use oxhive_engine_base::{Answer, Door, Options, Outside, Part, Request, Reset, Sink, Space, Token};
use oxhive_engine_boards::{Wanted, isapc};
use oxhive_engine_chips::rtc;
use oxhive_engine_drives::ata;
use oxhive_engine_pci::sample;
use std::sync::{Arc, Mutex};

const MIB: u64 = 1 << 20;

fn wanted(kernel: bool) -> Wanted {
    let mut firmware = vec![0xf4; 128 << 10];
    firmware[(128 << 10) - 16] = 0xea;
    Wanted { memory: vec![Part { start: 0, len: 64 * MIB, file: None, read_only: false }], firmware, serials: 2, kernel, held: true, ..Wanted::default() }
}
fn read(door: &mut Door, space: Space, at: u64, len: usize) -> u64 {
    let mut b = [0; 8];
    door.read(space, at, &mut b[..len]);
    u64::from_le_bytes(b)
}
fn clock(door: &mut Door, at: u8) -> u64 {
    door.write(Space::PORTS, 0x70, &[at]);
    read(door, Space::PORTS, 0x71, 1)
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
fn what_there_is_and_where() {
    let mut pc = isapc(wanted(false), vec![7; 128 << 10].into()).unwrap();
    assert!(pc.hpet.is_none() && pc.apic.is_some() && pc.machine.slot("ioapic").is_none() && pc.seats().next().is_none());
    // There is no bus for these, neither now nor later.
    assert!(pc.add("card", &sample::KIND, Options::default()).is_err());
    pc.ready().unwrap();
    assert!(pc.plug("card", &sample::KIND, Options::default()).is_err());
    pc.machine.reset_all(Reset::On);
    let mut door = pc.machine.door();
    for (space, at, len, value) in [
        (Space::MEMORY, 0xffff_fff0, 1, 0xea),
        (Space::MEMORY, 0xe0000, 1, 7),
        (Space::MEMORY, 0xfec0_0000, 4, 0),
        (Space::MEMORY, 0xfed0_0000, 4, 0),
        (Space::PORTS, 0x3fd, 1, 0x60),
        (Space::PORTS, 0x2fd, 1, 0x60),
        (Space::PORTS, 0xcf8, 4, 0xffff_ffff),
    ] {
        assert_eq!(read(&mut door, space, at, len), value, "{at:#x}");
    }
    // 640 KiB, and 63 MiB from the first one on.
    let kept = [0x15, 0x16, 0x17, 0x18, 0x34, 0x35, 0x5f].map(|at| clock(&mut door, at));
    assert_eq!(kept, [0x80, 2, 0, 0xfc, 0, 3, 0]);
    // All that is under 1 MiB is memory, until the next reset.
    for at in [0xa0000, 0xc0000, 0xe0000, 0xffff0] {
        door.write(Space::MEMORY, at, &[1]);
        assert_eq!(read(&mut door, Space::MEMORY, at, 1), 1, "{at:#x}");
    }
    pc.machine.reset_all(Reset::Machine);
    assert_eq!([0xe0000, 0xffff0].map(|at| read(&mut door, Space::MEMORY, at, 1)), [7, 7]);
    let limit = Wanted { cpus: 2, ..wanted(true) };
    assert!(isapc(limit, Arc::default()).err().unwrap().to_string().contains("The max CPUs supported by machine 'isapc' is 1"));
}

#[test]
fn its_interrupts_without_a_kernel() {
    // One that goes on only when the trial says so.
    let clock = rtc::Setup { follows: rtc::Follows::Machine, ..rtc::Setup::default() };
    let pc = isapc(Wanted { clock: Some(clock), ..wanted(false) }, Arc::default()).unwrap();
    pc.machine.reset_all(Reset::On);
    let mut door = pc.machine.door();
    // Of the two controllers, only what they were asked is looked at.
    for (port, value) in [(0x20, 0x11), (0x21, 8), (0x21, 4), (0x21, 1), (0xa0, 0x11), (0xa1, 0x70), (0xa1, 2), (0xa1, 1), (0x43, 0x34), (0x40, 0), (0x40, 4), (0x70, 0x0a), (0x71, 0x26), (0x70, 0x0b), (0x71, 0x42)] {
        door.write(Space::PORTS, port, &[value]);
    }
    pc.machine.step(pc.machine.clock.now().after(3_000_000)).unwrap();
    // The 8254 and the clock with battery, each one in its own.
    door.write(Space::PORTS, 0x20, &[0x0a]);
    door.write(Space::PORTS, 0xa0, &[0x0a]);
    assert_eq!([0x20, 0xa0].map(|port| read(&mut door, Space::PORTS, port, 1) & 1), [1, 1]);
}

/// Two trays without a disc: until a drive knows what it has it is busy.
struct Empty;
impl Outside for Empty {
    fn ask(&mut self, _: Token, what: Request) -> Option<Answer> {
        let Request::Of { what, .. } = what else { return None };
        matches!(*what, Request::Medium { seen: 0 }).then_some(Answer::Medium { change: 1, bytes: None, read_only: true })
    }
}

#[test]
fn its_cables() {
    let cd = || Some(ata::Setup { cd: true, ..ata::Setup::default() });
    let pc = isapc(Wanted { drives: vec![cd(), None, None, cd()], ..wanted(true) }, Arc::default()).unwrap();
    assert_eq!(pc.disks.len(), 2);
    pc.disks.iter().for_each(|d| pc.machine.set_outside(d, |_| Box::new(Empty)));
    let high = Arc::new(High::default());
    pc.interrupts(high.clone());
    pc.machine.reset_all(Reset::On);
    let mut door = pc.machine.door();
    for (base, unit, irq, name) in [(0x1f0, 0xa0, 14, *b"MQ0000 1"), (0x170, 0xb0, 15, *b"MQ0000 4")] {
        door.write(Space::PORTS, base + 6, &[unit]);
        // Who are you, for a CD.
        door.write(Space::PORTS, base + 7, &[0xa1]);
        assert_eq!(*high.0.lock().unwrap(), 1 << irq);
        let words: Vec<u8> = (0..256).flat_map(|_| (read(&mut door, Space::PORTS, base, 2) as u16).to_le_bytes()).collect();
        // Each word has its letters the other way around.
        assert_eq!(words[20..28], name, "{base:#x}");
        read(&mut door, Space::PORTS, base + 7, 1);
        assert_eq!(*high.0.lock().unwrap(), 0);
    }
}
