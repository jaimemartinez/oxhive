// Own
use super::*;
use crate::{Bus, Link, sample};

fn setup() -> (Seat, Setup) {
    (Seat { link: Link::Pci, zero: true, ..Seat::new(Bus::ROOT, 0, 0) }, Setup { registers: 0xe000_8000, board: (0xe000_0000, 1 << 20) })
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pci<E500Pci>>(&setup());
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Pci<E500Pci>>(&setup(), &[include_str!("states/1.hex")]);
}

#[test]
fn nothing_of_the_bus_is_seen_until_a_window_is_open() {
    let memory = Memory::new(vec![Part { start: 0, len: 1 << 20, file: None, read_only: false }]).unwrap();
    let machine = Machine::new(oxhive_engine_base::Setup { memory, held: true, nobody_in_ports: 0, nobody: 0 });
    let slot = machine.add("bridge", Made::of::<Pci<E500Pci>>(setup()).unwrap()).unwrap();
    let options = Options(vec![("addr".into(), "11".into()), ("link".into(), "pci".into()), ("zero".into(), "on".into())]);
    machine.add("card", sample::KIND.make(&options).unwrap()).unwrap();
    machine.reset_all(Reset::On);
    let mut door = machine.door();
    let config = |door: &mut Door, at: u32, value: Option<u32>| {
        door.write(Space::MEMORY, 0xe000_8000, &(0x8000_0000 | at).to_be_bytes());
        if let Some(v) = value {
            door.write(Space::MEMORY, 0xe000_8004, &v.to_le_bytes());
        }
        let mut b = [0; 4];
        door.read(Space::MEMORY, 0xe000_8004, &mut b);
        u32::from_le_bytes(b)
    };
    let register = |door: &mut Door, at: u64, value: Option<u32>| {
        if let Some(v) = value {
            door.write(Space::MEMORY, 0xe000_8000 + at, &v.to_be_bytes());
        }
        let mut b = [0; 4];
        door.read(Space::MEMORY, 0xe000_8000 + at, &mut b);
        u32::from_be_bytes(b)
    };
    assert_eq!((config(&mut door, 0, None), config(&mut door, 0x8800, None)), (0x0030_1957, 0x10ff_1af4));
    // The registers of the board are in its first BAR, and are seen through a window of 1 MiB.
    config(&mut door, 0x10, Some(0x4000_0000));
    config(&mut door, 4, Some(2));
    let all = [(0xc20, 0x4_0000), (0xc24, 7), (0xc28, 0xc_0000), (0xc30, 0x8004_4000 | 19)];
    let mut seen = [0; 4];
    door.read(Space::MEMORY, 0xc000_8000, &mut seen);
    assert_eq!(seen, [0; 4]);
    assert_eq!(all.map(|(at, v)| register(&mut door, at, Some(v))), all.map(|(_, v)| v));
    door.read(Space::MEMORY, 0xc000_8000, &mut seen);
    assert_eq!(u32::from_be_bytes(seen), 0x8000_0004);
    // Those that come in, with their high part in another place, and what is only kept.
    for (at, v) in [(0xda0, 1), (0xdac, 2), (0xdf0, 3), (0xe20, 4)] {
        assert_eq!(register(&mut door, at, Some(v)), v);
    }
    assert_eq!([0xda4, 0xc00, 0xc2c, 0xffc].map(|at| register(&mut door, at, Some(9))), [0; 4]);
    // The greatest window there can be, and one that is turned off.
    register(&mut door, 0xc30, Some(0x8000_003f));
    register(&mut door, 0xc30, Some(0));
    door.read(Space::MEMORY, 0xc000_8000, &mut seen);
    assert_eq!(seen, [0; 4]);
}
