// Own
use super::*;
use std::sync::Arc;

const RAM: Space = Space(8);
const fn setup(mib: u64) -> Setup {
    Setup { memory: mib * MIB, space: RAM }
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Rs6000Mc>(&setup(128));
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Rs6000Mc>(&setup(128), &[include_str!("states/1.hex")]);
}

fn made(mib: u64) -> (Arc<Machine>, Door) {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
    machine.set_memory_of(RAM, Memory::new(vec![Part { start: 0, len: mib * MIB, file: None, read_only: false }]).unwrap());
    let slot = machine.add("memory", Made::of::<Rs6000Mc>(setup(mib)).unwrap()).unwrap();
    for (n, at) in (0..).zip(PORTS) {
        machine.place(&slot, n, Some((Space::PORTS, at)));
    }
    machine.reset_all(Reset::On);
    let door = machine.door();
    (machine, door)
}
fn get(d: &mut Door, space: Space, at: u64) -> u8 {
    let mut b = [0];
    d.read(space, at, &mut b);
    b[0]
}

#[test]
fn how_the_sockets_are_filled() {
    for (mib, large, empty) in [(16, 0, 0xfc), (32, 0, 0xf0), (48, 0, 0xc0), (64, 3, 0xfc), (80, 3, 0xf0), (128, 0xf, 0xf0), (192, 0x3f, 0xc0)] {
        let (_machine, mut d) = made(mib);
        assert_eq!([0x803, 0x804, 0x841].map(|at| get(&mut d, Space::PORTS, at)), [large, empty, 1], "{mib}");
        // All of it is seen, and no more.
        d.write(Space::MEMORY, mib * MIB - 1, &[7]);
        assert_eq!((get(&mut d, Space::MEMORY, mib * MIB - 1), get(&mut d, Space::MEMORY, mib * MIB)), (7, 0));
    }
    for (mib, like) in [(8, 0), (100, 96), (256, 192)] {
        let why = Made::of::<Rs6000Mc>(setup(mib)).err().unwrap().to_string();
        assert!(why.ends_with(&format!("like {like} MB")), "{why}");
    }
}

#[test]
fn the_guest_moves_them() {
    let (_machine, mut d) = made(64);
    d.write(Space::MEMORY, 0, &[1]);
    d.write(Space::MEMORY, 32 * MIB, &[2]);
    // The first one has only 16 MiB now, and the second one goes after it.
    d.write(Space::PORTS, 0x820, &[1 << 5 | 2]);
    d.write(Space::PORTS, 0x820, &[2 << 5 | 6]);
    assert_eq!([0, 16 * MIB, 48 * MIB].map(|at| get(&mut d, Space::MEMORY, at)), [1, 2, 0]);
    get(&mut d, Space::PORTS, 0x804);
    assert_eq!([(); 9].map(|()| get(&mut d, Space::PORTS, 0x820)), [0, 2, 6, 0, 0, 0, 0, 0, 0]);
    // One that ends where it begins, or before, is not there, and none shows what it does not have.
    d.write(Space::PORTS, 0x820, &[1 << 5]);
    d.write(Space::PORTS, 0x820, &[2 << 5 | 0x1f]);
    assert_eq!([0, 32 * MIB].map(|at| get(&mut d, Space::MEMORY, at)), [2, 0]);
}
