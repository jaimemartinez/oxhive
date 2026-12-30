// Own
use super::*;

const SETUP: Setup = Setup { memory: 64 << 20, space: Space(8) };

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Ppc440Sdram>(&SETUP);
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Ppc440Sdram>(&SETUP, &[include_str!("states/1.hex")]);
}

#[test]
fn how_big_a_bank_says_it_is() {
    // 1024 less the pieces of 8 MiB.
    assert_eq!([64, 512, 1024, 2048].map(|m| bank(m << 20)), [0xfe01, 0xf001, 0xe001, 0xc001]);
    for memory in [32 << 20, 4 << 30, (64 << 20) + 1, 192 << 20, 0] {
        assert!(Ppc440Sdram::new(Setup { memory, ..SETUP }).is_err());
    }
}

#[test]
fn the_guest_opens_and_closes_it() {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0, nobody: 0 });
    machine.set_memory_of(Space(8), Memory::new(vec![Part { start: 0, len: SETUP.memory, file: None, read_only: false }]).unwrap());
    let slot = machine.add("sdram", Made::of::<Ppc440Sdram>(SETUP).unwrap()).unwrap();
    machine.place(&slot, INDEX, Some((Space(5), 0x40)));
    machine.place(&slot, BANKS, Some((Space(5), 0x100)));
    machine.reset_all(Reset::On);
    let mut door = machine.door();
    let mut open = |yes: bool| {
        door.write(Space(5), 0x40, &CONFIG.to_be_bytes());
        door.write(Space(5), 0x44, &(if yes { u32::MAX } else { 0 }).to_be_bytes());
        let mut b = [0; 4];
        door.read(Space(5), 0x44, &mut b);
        u32::from_be_bytes(b)
    };
    let seen = || machine.memory().write(0x1000, &[7]).is_ok();
    // It begins open, though its register does not say so.
    assert!(seen());
    assert_eq!((open(true), seen()), (OPEN, true));
    assert_eq!((open(false), seen()), (0, false));
    machine.reset_all(Reset::Machine);
    assert!(!seen());
    open(true);
    machine.reset_all(Reset::Machine);
    assert_eq!((open(false), seen()), (0, true));
}
