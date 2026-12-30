// Own
use super::*;

fn setup() -> Setup {
    Setup { banks: vec![8 << 20, 4 << 20], space: Space(8) }
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Ppc4xxSdram>(&setup());
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Ppc4xxSdram>(&setup(), &[include_str!("states/1.hex")]);
}

#[test]
fn how_the_memory_is_cut() {
    assert_eq!(banks(128 << 20).unwrap(), [128 << 20]);
    assert_eq!(banks(448 << 20).unwrap(), [256 << 20, 128 << 20, 64 << 20]);
    assert_eq!(banks(1 << 30).unwrap(), [256 << 20; 4]);
    // Too much, five pieces, less than the smallest one, and none.
    for memory in [2 << 30, 0b11111 << 22, (4 << 20) + 1, 1 << 20, 0] {
        assert_eq!(banks(memory), None, "{memory}");
    }
}

#[test]
fn a_bank_goes_where_it_is_told() {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0, nobody: 0 });
    let part = Part { start: 0, len: 12 << 20, file: None, read_only: false };
    machine.set_memory_of(Space(8), Memory::new(vec![part]).unwrap());
    let slot = machine.add("sdram", Made::of::<Ppc4xxSdram>(setup()).unwrap()).unwrap();
    machine.place(&slot, 0, Some((Space(5), 0x40)));
    machine.reset_all(Reset::On);
    let mut door = machine.door();
    let mut put = |index: u32, value: u32| {
        door.write(Space(5), 0x40, &index.to_be_bytes());
        door.write(Space(5), 0x44, &value.to_be_bytes());
    };
    let mut other = machine.door();
    let mut at = |at: u64| {
        let mut b = [0];
        other.read(Space::MEMORY, at, &mut b);
        b[0]
    };
    // A mark in the second bank.
    machine.door().write(Space::MEMORY, 8 << 20, &[7]);
    assert_eq!(at(8 << 20), 7);
    put(index::BANK_1, 0x1000_0001);
    assert_eq!((at(8 << 20), at(0x1000_0000)), (0, 7));
    // There is no third one, and one of 256 MiB with 4 behind shows only those.
    put(index::BANK_2, 0x2000_0001);
    put(index::BANK_1, 0x100c_0001);
    assert_eq!((at(0x1000_0000), at(0x1040_0000), at(0x2000_0000)), (7, 0, 0));
    put(index::CONFIG, OPEN);
    assert_eq!(at(0x1000_0000), 7);
    put(index::CONFIG, 0);
    assert_eq!(at(0x1000_0000), 0);
    put(index::CONFIG, OPEN);
    machine.reset_all(Reset::Machine);
    assert_eq!(at(0x1000_0000), 7);
}
