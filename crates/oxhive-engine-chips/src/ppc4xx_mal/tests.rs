// Own
use super::*;

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Ppc4xxMal>(&Setup { sends: 4, receives: 16 });
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Ppc4xxMal>(&Setup { sends: 4, receives: 16 }, &[include_str!("states/1.hex")]);
}

const DEVICE_CONTROL: Space = Space(5);
fn get(door: &mut Door, n: u64) -> u32 {
    let mut b = [0; 4];
    door.read(DEVICE_CONTROL, n * 4, &mut b);
    u32::from_be_bytes(b)
}
fn put(door: &mut Door, n: u64, value: u32) {
    door.write(DEVICE_CONTROL, n * 4, &value.to_be_bytes());
}
fn made() -> (std::sync::Arc<Machine>, Door) {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0, nobody: 0 });
    let slot = machine.add("it", Made::of::<Ppc4xxMal>(Setup { sends: 4, receives: 16 }).unwrap()).unwrap();
    machine.place(&slot, 0, Some((DEVICE_CONTROL, FIRST * 4)));
    machine.reset_all(Reset::On);
    let door = machine.door();
    (machine, door)
}

#[test]
fn it_keeps_what_the_channels_that_there_are_have() {
    let (_machine, mut d) = made();
    assert_eq!(get(&mut d, 0x180), CONFIG);
    (FIRST..FIRST + REGISTERS).for_each(|n| put(&mut d, n, 0x7fff_ffff));
    let said = [0x180, 0x181, 0x182, 0x184, 0x185, 0x186, 0x190, 0x1a3, 0x1a4, 0x1cf, 0x1d0, 0x1ef, 0x1f0].map(|n| get(&mut d, n));
    assert_eq!(said, [0x00ff_c087, 0, 0x1f, 0x7000_0000, 0x7000_0000, 0, 0x4000_0000, 0x7fff_ffff, 0, 0x7fff_ffff, 0, 0xff, 0]);
    // It resets itself, but for the lists.
    put(&mut d, 0x180, 1 << 31);
    assert_eq!([0x180, 0x182, 0x184, 0x1a3].map(|n| get(&mut d, n)), [0, 0, 0, 0x7fff_ffff]);
}

#[test]
fn too_many_channels() {
    assert!(Ppc4xxMal::new(Setup { sends: 33, receives: 0 }).is_err());
}
