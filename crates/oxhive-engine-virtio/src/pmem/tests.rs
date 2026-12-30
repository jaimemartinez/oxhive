// Spec: docs/engine-specs/virtio-small.md
use super::*;
use crate::pci::VirtioPci;
use crate::testing::{Busy, Drive, Guest, MMIO, WAYS, Way, made, made_pci};
use oxhive_engine_base::trial;
use oxhive_engine_pci::Pci;

const SETUP: Setup = Setup { at: 4 << 30, size: 256 << 20 };

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pci<VirtioPci<Pmem, 0>>>(&made_pci(Way::NewPci, SETUP));
    for way in MMIO.into_iter().filter(|w| !w.old()) {
        trial::laws::<Mmio<Pmem>>(&made::<Pmem>(way, SETUP));
        trial::laws::<Busy<Pmem>>(&(way, SETUP));
    }
}
#[test]
fn states_of_before_are_read() {
    trial::old_states::<Mmio<Pmem>>(&made::<Pmem>(Way::New, SETUP), &[include_str!("states/1.hex")]);
}

#[test]
fn what_is_asked_to_be_safe_is_before_it_is_said() {
    for way in WAYS.into_iter().filter(|w| !w.old()) {
        let mut g = Guest::new::<Pmem>(way, SETUP, Drive { slow: true, ..Drive::default() });
        g.start(0);
        assert_eq!(g.config(0, 16), [(4u64 << 30).to_le_bytes(), (256u64 << 20).to_le_bytes()].concat());
        let put = |g: &mut Guest, kind: u32| {
            let (at, to) = (g.room(4), g.room(4));
            g.memory.write(at, &kind.to_le_bytes()).unwrap();
            g.memory.write(to, &[0xaa; 4]).unwrap();
            let place = g.put(0, &[(at, 4, false), (to, 3, true), (to + 3, 1, true)], false);
            g.ring(0);
            (place, to)
        };
        let (one, two) = (put(&mut g, 0), put(&mut g, 0));
        assert!(g.back(0).is_empty() && g.waiting() == 2, "{way:?}: both at once");
        g.answer(1);
        assert_eq!((g.back(0), g.memory.load_u32(two.1).unwrap()), (vec![(two.0, 4)], 0), "{way:?}");
        g.end.drive.lock().unwrap().fails = true;
        g.answer(0);
        assert_eq!((g.back(0), g.memory.load_u32(one.1).unwrap()), (vec![(one.0, 4)], 1), "{way:?}: it could not be");
        let other = put(&mut g, 7);
        assert_eq!((g.back(0), g.memory.load_u32(other.1).unwrap(), g.waiting()), (vec![(other.0, 4)], 1, 0), "{way:?}");
    }
}
