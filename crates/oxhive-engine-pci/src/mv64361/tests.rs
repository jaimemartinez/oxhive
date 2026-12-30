// Own
use super::*;
use std::sync::Arc;

fn setup() -> super::Setup {
    super::Setup { buses: [Bus::new(1).unwrap(), Bus::ROOT] }
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Mv64361>(&setup());
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Mv64361>(&setup(), &[include_str!("states/1.hex")]);
}

fn machine() -> (Arc<Machine>, Arc<Slot>) {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0, nobody: 0 });
    let slot = machine.add("bridge", Made::of::<Mv64361>(setup()).unwrap()).unwrap();
    machine.reset_all(Reset::On);
    (machine, slot)
}
const AT: u64 = 0xf100_0000;
fn read(d: &mut Door, at: u64) -> u32 {
    let mut b = [0; 4];
    d.read(Space::MEMORY, AT + at, &mut b);
    u32::from_le_bytes(b)
}
fn write(d: &mut Door, at: u64, value: u32) {
    d.write(Space::MEMORY, AT + at, &value.to_le_bytes());
}

#[test]
fn a_window_takes_its_numbers_when_it_opens() {
    let (machine, slot) = machine();
    let mut d = machine.door();
    // In the beginning, only the ports of the second bus and the registers.
    assert_eq!(slot.windows().iter().flatten().count(), 1);
    assert_eq!((read(&mut d, 0), read(&mut d, 0x278), read(&mut d, 0x0a0), read(&mut d, 0x110)), (0x280_00ff, 0xf_bfff, 0x100_8000, 0x8000));
    // Its base takes the address in the bus with it, but not if it is told not to.
    write(&mut d, 0x0a0, 0x100_9000);
    write(&mut d, 0x0a8, 0xf);
    assert_eq!(read(&mut d, 0x110), 0x9000);
    write(&mut d, 0, 0x280_00ff | KEEPS);
    write(&mut d, 0x0a0, 0x100_a000);
    write(&mut d, 0x340, 1);
    assert_eq!(read(&mut d, 0x110), 0x9000);
    write(&mut d, 0x278, 0x7_3fff);
    let open = |slot: &Slot| slot.windows()[6].map(|w| (w.at, w.len, w.shows));
    assert_eq!(open(&slot), Some((0xa000_0000, 0x10_0000, (Bus::ROOT.memory(), 0x1_9000_0000))));
    write(&mut d, 0x0a0, 0x100_b000);
    assert_eq!(open(&slot).unwrap().0, 0xa000_0000);
    write(&mut d, 0x278, 0xf_bfff);
    assert_eq!(open(&slot), None);
    write(&mut d, 0x278, 0x7_3fff);
    assert_eq!(open(&slot).unwrap().0, 0xb000_0000);
}

#[test]
fn the_last_to_open_covers_the_others() {
    let (machine, slot) = machine();
    let mut d = machine.door();
    write(&mut d, 0x278, 0xf_3fff);
    write(&mut d, 0x278, 0xd_3fff);
    let rank = |n: usize| slot.windows()[n].unwrap().rank;
    assert!(rank(8) > rank(6) && rank(6) > rank(5));
    write(&mut d, 0x278, 0xd_bfff);
    write(&mut d, 0x278, 0xd_3fff);
    assert!(rank(6) > rank(8));
}

#[test]
fn the_configuration_of_each_bus() {
    let (machine, _) = machine();
    let mut d = machine.door();
    // Without the bit that allows it there is nobody.
    write(&mut d, 0xcf8, 0x0000_0800);
    assert_eq!((read(&mut d, 0xcf8), read(&mut d, 0xcfc)), (0x800, !0));
    write(&mut d, 0xc78, 0x8000_0000);
    // Nothing is there in this machine, that answers 0.
    assert_eq!((read(&mut d, 0xc7c), read(&mut d, 0xcfc)), (0, !0));
}

#[test]
fn the_pins_and_the_interrupt() {
    let (machine, slot) = machine();
    let mut d = machine.door();
    let up = || slot.holds().0[0];
    // By edge: 12 to 15 are of the second group.
    write(&mut d, 0x01c, 1 << 25);
    write(&mut d, 0xf10c, 1 << 12);
    machine.set_line(&slot, 13, true);
    assert_eq!((up(), read(&mut d, 0xf108)), (false, 1 << 13));
    machine.set_line(&slot, 12, true);
    assert!(up());
    assert_eq!((read(&mut d, 0x00c), read(&mut d, 0x024), read(&mut d, 0xf104)), (1 << 25, 1 << 25 | 1 << 30, 3 << 12));
    machine.set_line(&slot, 12, false);
    assert!(up());
    write(&mut d, 0xf108, 0);
    assert!(!up());
    // By level it goes down by itself, and one that is turned over is up when it is low.
    write(&mut d, 0xf300, BY_LEVEL);
    write(&mut d, 0xf110, 1 << 12);
    machine.set_line(&slot, 13, false);
    machine.set_line(&slot, 12, true);
    assert!(!up());
    machine.set_line(&slot, 12, false);
    assert!(up());
    machine.set_line(&slot, 12, true);
    assert!(!up());
    // What goes out is of the guest.
    write(&mut d, 0xf100, 0xf0);
    write(&mut d, 0xf104, 0xff);
    write(&mut d, 0xf11c, 0x11);
    assert_eq!(read(&mut d, 0xf104) & 0xff, 0xe0);
    write(&mut d, 0xf118, 0x1f);
    assert_eq!((read(&mut d, 0xf104) & 0xff, read(&mut d, 0xf118)), (0xf0, 0));
}

#[test]
fn parts_of_a_register() {
    let (machine, _) = machine();
    let mut d = machine.door();
    d.write(Space::MEMORY, AT + 0xf10d, &[0x5a]);
    assert_eq!(read(&mut d, 0xf114), 0x5a00);
    let mut b = [0; 2];
    d.read(Space::MEMORY, AT + 0xf10d, &mut b[..1]);
    d.read(Space::MEMORY, AT + 2, &mut b[1..]);
    assert_eq!(b, [0x5a, 0x80]);
}
