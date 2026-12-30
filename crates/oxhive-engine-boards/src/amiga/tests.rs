// Own
use super::*;
use crate::said::says;

fn wanted(memory: u64) -> Wanted {
    Wanted { program: "ppc", memory: memory << 20, held: true, ..Wanted::default() }
}

#[test]
fn it_answers_as_the_original() {
    says(&AMIGAONE, &wanted(512), include_str!("said/amigaone.txt"));
    says(&PEGASOS2, &wanted(512), include_str!("said/pegasos2.txt"));
}

#[test]
fn an_interrupt_of_the_clock_reaches_the_processor() {
    let made = AMIGAONE.made(&wanted(512)).unwrap();
    made.machine.reset_all(Reset::On);
    let (from, line, enters) = made.processors[0].lines[0].clone();
    assert_eq!(enters, INTERRUPT);
    let mut door = made.machine.door();
    let port = |door: &mut Door, at: u64, value: u8| door.write(Space::MEMORY, 0xfe00_0000 + at, &[value]);
    // The first controller, with its vectors from 0x40, and only the line 0. Then the counter 0, that ends once.
    for (at, value) in [(0x20, 0x11), (0x21, 0x40), (0x21, 4), (0x21, 1), (0x21, 0xfe), (0x43, 0x30), (0x40, 100), (0x40, 0)] {
        port(&mut door, at, value);
    }
    assert!(!from.holds().0[usize::from(line)]);
    made.machine.step(Ns(1_000_000)).unwrap();
    assert!(from.holds().0[usize::from(line)]);
    // And whoever acknowledges it gets its vector.
    let mut b = [0];
    door.read(Space::MEMORY, map::ACKNOWLEDGE, &mut b);
    assert_eq!(b[0], 0x40);
    assert!(!from.holds().0[usize::from(line)]);
}

#[test]
fn how_much_memory() {
    for bad in [100, 4096, 2] {
        assert!(AMIGAONE.made(&wanted(bad)).is_err(), "{bad}");
    }
    // The other memory is there while the first one does not reach it.
    for (memory, last) in [(512, 0x4000_7ffc), (1024, 0x4000_7ffc), (2048, 0x7fff_fffc)] {
        let made = AMIGAONE.made(&wanted(memory)).unwrap();
        made.machine.reset_all(Reset::On);
        let mut door = made.machine.door();
        let mut b = [0; 4];
        door.write(Space::MEMORY, last, &[1, 2, 3, 4]);
        door.read(Space::MEMORY, last, &mut b);
        assert_eq!(b, [1, 2, 3, 4], "{memory}");
    }
    let made = AMIGAONE.made(&Wanted { cpu: Some("440ep".into()), ..wanted(512) });
    assert!(made.err().unwrap().to_string().contains("only 6xx bus"));
}

#[test]
fn where_there_is_no_firmware() {
    let made = AMIGAONE.made(&wanted(512)).unwrap();
    made.machine.reset_all(Reset::On);
    let mut b = [0; 12];
    made.machine.door().read(Space::MEMORY, 0xfff7_ff80, &mut b);
    assert_eq!(b, *b"\x54\x63\xc2\x3e\x7c\x63\x18\xf8\x4e\x80\x00\x20");
}

#[test]
fn an_interrupt_through_the_other_bridge() {
    let mut made = PEGASOS2.made(&wanted(512)).unwrap();
    // The second time as the first.
    for turn in 1..=2 {
        made.machine.reset_all(Reset::On);
        made.again.as_mut().unwrap()(&made.machine).unwrap();
        let (from, line, enters) = made.processors[0].lines[0].clone();
        assert_eq!(enters, INTERRUPT);
        let mut door = made.machine.door();
        for (at, value) in [(0x20, 0x11), (0x21, 0x40), (0x21, 4), (0x21, 1), (0x21, 0xfe), (0x43, 0x30), (0x40, 100), (0x40, 0)] {
            door.write(Space::MEMORY, 0xfe00_0000 + at, &[value]);
        }
        assert!(!from.holds().0[usize::from(line)]);
        made.machine.step(Ns(turn * 1_000_000)).unwrap();
        assert!(from.holds().0[usize::from(line)]);
        let mut b = [0; 4];
        door.read(Space::MEMORY, REGISTERS + 0xcb4, &mut b);
        assert_eq!(b, [0x40, 0, 0, 0]);
        assert!(!from.holds().0[usize::from(line)]);
        door.read(Space::MEMORY, REGISTERS + 0xcb4, &mut b);
        assert_eq!(b, [0; 4]);
    }
}

#[test]
fn a_card_in_each_bus() {
    use crate::board::Buses;
    use oxhive_engine_pci::sample;
    let mut made = PEGASOS2.made(&wanted(512)).unwrap();
    let buses: &mut Box<dyn Buses> = made.buses.as_mut().unwrap();
    buses.add("one", &sample::KIND, Options::default()).unwrap();
    buses.add("other", &sample::KIND, Options(vec![("bus".into(), "1".into())])).unwrap();
    assert!(buses.add("none", &sample::KIND, Options(vec![("bus".into(), "2".into())])).is_err());
    made.machine.reset_all(Reset::On);
    let mut door = made.machine.door();
    // That of the slot 1, by the registers of each bus.
    for at in [0xc78, 0xcf8] {
        let mut b = [0; 4];
        door.write(Space::MEMORY, REGISTERS + at, &0x8000_0800u32.to_le_bytes());
        door.read(Space::MEMORY, REGISTERS + at + 4, &mut b);
        assert_eq!(u32::from_le_bytes(b), 0x10ff_1af4, "{at:#x}");
    }
}
