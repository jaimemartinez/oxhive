// Own
use super::*;
use crate::{Link, Pci, Seat, sample};
use std::sync::Arc;

fn setup(index: u32) -> Setup {
    Setup { bus: Bus::new(index as u16).unwrap(), index }
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<SpaprPhb>(&setup(0));
    trial::laws::<SpaprPhb>(&setup(30));
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<SpaprPhb>(&setup(0), &[include_str!("states/1.hex")]);
}

#[test]
fn its_windows_are_where_the_guest_is_told() {
    let at = |n: u32| setup(n).pieces().map(|p| p.at);
    assert_eq!(at(0), [0x2000_0000_0000, 0x2000_8000_0000, 0x2100_0000_0000]);
    assert_eq!(at(30), [0x2000_001e_0000, 0x200f_8000_0000, 0x3f00_0000_0000]);
    let mut all: Vec<_> = (0..=MOST).flat_map(|n| setup(n).pieces()).collect();
    all.sort_by_key(|p| p.at);
    assert!(all.windows(2).all(|w| w[0].at + w[0].len <= w[1].at));
    assert_eq!(setup(3).unit(), 0x800_0000_2000_0003);
    assert!(SpaprPhb::new(setup(31)).is_err() && SpaprPhb::setup(&Options::default()).is_err());
}

#[test]
fn each_bridge_shows_its_own_bus() {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
    let slots: Vec<Arc<Slot>> = [0, 1].map(|n| machine.add(&format!("bridge{n}"), Made::of::<SpaprPhb>(setup(n)).unwrap()).unwrap()).into();
    for n in 0..2u8 {
        let seat = Seat { link: Link::Pci, zero: true, ..Seat::new(Bus::new(n.into()).unwrap(), 2, 0) };
        machine.add(&format!("card{n}"), Made::of::<Pci<sample::Sample>>((seat, sample::Setup { messages: 1 })).unwrap()).unwrap();
    }
    machine.reset_all(Reset::On);
    let mut d = machine.door();
    for n in 0..2 {
        let config = Bus::new(n).unwrap().config();
        d.write(config, 2 << 15 | 0x10, &(0x8001_0000u32 + (u32::from(n) << 16)).to_le_bytes());
        d.write(config, 2 << 15 | 4, &[2]);
    }
    let mut b = [0; 4];
    d.write(Space::MEMORY, 0x2000_8001_0000, &[77]);
    d.read(Space::MEMORY, 0x2000_8001_0000, &mut b);
    assert_eq!(b[0], 77);
    d.read(Space::MEMORY, 0x2001_0002_0000, &mut b);
    assert_eq!(b[0], 0);
    d.write(Space::MEMORY, 0x2001_0002_0000, &[78]);
    d.read(Space::MEMORY, 0x2001_0002_0000, &mut b);
    assert_eq!(b[0], 78);
    // Pin A of device 2, and pin D of device 31.
    machine.set_line(&slots[1], 8, true);
    machine.set_line(&slots[1], 127, true);
    let high = |n: usize| slots[n].holds().0.iter().take(4).map(|h| *h as u8).collect::<Vec<_>>();
    assert_eq!((high(0).iter().sum::<u8>(), high(1)), (0, vec![0, 0, 1, 0]));
}
