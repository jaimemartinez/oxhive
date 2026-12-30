// Own
use super::*;
use crate::pci::VirtioPci;
use crate::testing::{Busy, Drive, Guest, MMIO, WAYS, Way, made, made_pci};
use oxhive_engine_base::trial;
use oxhive_engine_pci::Pci;

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pci<VirtioPci<Rng, 1>>>(&made_pci(Way::NewPci, Setup::default()));
    for way in MMIO {
        trial::laws::<Mmio<Rng>>(&made::<Rng>(way, Setup::default()));
        trial::laws::<Busy<Rng>>(&(way, Setup { most: 3000, period: 1 }));
    }
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Mmio<Rng>>(&made::<Rng>(Way::New, Setup::default()), &[include_str!("states/1.hex")]);
}

#[test]
fn it_gives_what_is_asked_up_to_its_limit() {
    let numbers: Vec<u8> = (0..1 << 16).map(|n| (n % 251) as u8).collect();
    for way in WAYS {
        let mut g = Guest::new::<Rng>(way, Setup { most: 250, period: 10 }, Drive { bytes: numbers.clone(), ..Drive::default() });
        g.start(0);
        let at = g.room(400);
        let now = g.machine.clock.now();
        let first = g.put(0, &[(at, 60, true), (at + 100, 40, true)], false);
        let second = g.put(0, &[(at + 200, 200, true)], true);
        let third = g.put(0, &[(at, 10, true)], false);
        g.ring(0);
        assert_eq!(g.back(0), [(first, 100), (second, 150)], "{way:?}");
        let mut b = [0; 40];
        g.memory.read(at + 100, &mut b).unwrap();
        assert_eq!(b, numbers[60..100]);
        g.machine.step(now.after(9_000_000)).unwrap();
        assert!(g.back(0).is_empty());
        g.machine.step(now.after(20_000_000)).unwrap();
        assert_eq!(g.back(0), [(third, 10)], "{way:?}");
    }
}
