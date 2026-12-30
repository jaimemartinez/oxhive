// Spec: docs/engine-specs/virtio-small.md
use super::*;
use crate::pci::VirtioPci;
use crate::testing::{Busy, Drive, Guest, MMIO, WAYS, Way, made, made_pci};
use oxhive_engine_base::{Reset, trial};
use oxhive_engine_pci::Pci;

const AT: u64 = 4 << 30;
const BLOCK: u64 = 2 * MIB;

fn setup() -> Setup {
    Setup { at: AT, size: 1 << 30, wanted: 8 * BLOCK, ..Setup::default() }
}
fn ways() -> impl Iterator<Item = Way> {
    WAYS.into_iter().filter(|w| !w.old())
}
#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pci<VirtioPci<Mem, 0>>>(&made_pci(Way::NewPci, setup()));
    for way in MMIO.into_iter().filter(|w| !w.old()) {
        trial::laws::<Mmio<Mem>>(&made::<Mem>(way, setup()));
        trial::laws::<Busy<Mem>>(&(way, setup()));
    }
}
#[test]
fn states_of_before_are_read() {
    trial::old_states::<Mmio<Mem>>(&made::<Mem>(Way::New, setup()), &[include_str!("states/1.hex")]);
}

fn guest(way: Way, slow: bool) -> Guest {
    let mut g = Guest::new::<Mem>(way, setup(), Drive { slow, ..Drive::default() });
    g.start(0);
    g
}
fn put(g: &mut Guest, kind: u16, at: u64, count: u16) -> u64 {
    let (from, to) = (g.room(24), g.room(10));
    let mut b = [0; 24];
    b[..2].copy_from_slice(&kind.to_le_bytes());
    b[8..16].copy_from_slice(&at.to_le_bytes());
    b[16..18].copy_from_slice(&count.to_le_bytes());
    g.memory.write(from, &b).unwrap();
    g.memory.write(to, &[0xaa; 10]).unwrap();
    g.put(0, &[(from, 5, false), (from + 5, 19, false), (to, 10, true)], false);
    g.ring(0);
    to
}
fn answer(g: &Guest, at: u64) -> (u16, u16) {
    let mut b = [0; 10];
    g.memory.read(at, &mut b).unwrap();
    (u16::from_le_bytes([b[0], b[1]]), u16::from_le_bytes([b[8], b[9]]))
}
fn does(g: &mut Guest, kind: u16, block: u64, count: u16) -> (u16, u16) {
    let to = put(g, kind, AT + block * BLOCK, count);
    assert_eq!(g.back(0).len(), 1);
    answer(g, to)
}
fn word(g: &mut Guest, at: u64) -> u64 {
    u64::from_le_bytes(g.config(at, 8).try_into().unwrap())
}
const NOTHING: (u16, u16) = (0xaaaa, 0xaaaa);

#[test]
fn blocks_are_taken_and_left() {
    for way in ways() {
        let mut g = guest(way, false);
        assert_eq!([0, 16, 24, 32, 40, 48].map(|at| word(&mut g, at)), [BLOCK, AT, 1 << 30, 136 * BLOCK, 0, 8 * BLOCK], "{way:?}");
        // Taking: 6, too many, the same again, and beyond what can be asked for.
        assert_eq!(does(&mut g, 0, 2, 6), (0, 0));
        assert_eq!(does(&mut g, 0, 20, 3), (1, 0), "{way:?}: more than what a person wants");
        assert_eq!(does(&mut g, 0, 7, 2), (3, 0), "{way:?}: it has one of them");
        assert_eq!(does(&mut g, 0, 135, 2), (3, 0));
        assert_eq!(does(&mut g, 0, 135, 1), (0, 0));
        assert_eq!(word(&mut g, 40), 7 * BLOCK);
        for (block, count, is) in [(2, 6, 0), (0, 2, 1), (0, 3, 2)] {
            assert_eq!(does(&mut g, 3, block, count), (0, is), "{way:?} {block} {count}");
        }
        // Leaving: one that it has not among them, and then what it has.
        g.end.drive.lock().unwrap().asked.clear();
        assert_eq!(does(&mut g, 1, 1, 2), (3, 0));
        assert!(g.end.drive.lock().unwrap().asked.is_empty());
        assert_eq!(does(&mut g, 1, 3, 2), (0, 0));
        assert_eq!(g.end.drive.lock().unwrap().asked, [Request::Leave { pages: vec![(AT + 3 * BLOCK, 2 * BLOCK as u32)].into() }], "{way:?}");
        assert_eq!((word(&mut g, 40), does(&mut g, 3, 3, 2)), (5 * BLOCK, (0, 1)));
        assert_eq!(does(&mut g, 2, 0, 0), (0, 0));
        assert_eq!((word(&mut g, 40), does(&mut g, 2, 0, 0)), (0, (0, 0)));
        assert_eq!(g.told().last(), Some(&Tell::Left(0)));
    }
}

#[test]
fn nothing_else_is_done_while_the_node_takes_them() {
    for way in ways() {
        let mut g = guest(way, true);
        assert_eq!(does(&mut g, 0, 0, 4), (0, 0));
        let (one, two) = (put(&mut g, 1, AT, 4), put(&mut g, 0, AT, 4));
        assert_eq!((g.waiting(), answer(&g, one), answer(&g, two)), (1, NOTHING, NOTHING), "{way:?}");
        g.answer(0);
        let now = g.machine.clock.now();
        g.machine.step(now).unwrap();
        assert_eq!((answer(&g, one), answer(&g, two), g.back(0).len()), ((0, 0), (0, 0), 2), "{way:?}");
        // The node cannot: the guest still has them.
        g.end.drive.lock().unwrap().fails = true;
        let one = put(&mut g, 1, AT, 4);
        g.answer(0);
        assert_eq!((answer(&g, one), word(&mut g, 40)), ((2, 0), 4 * BLOCK), "{way:?}");
    }
}

#[test]
fn a_person_says_how_much() {
    for way in ways() {
        let mut g = guest(way, false);
        assert_eq!(does(&mut g, 0, 0, 8), (0, 0));
        // Its lines are after those of its queues.
        g.say(1, 0);
        assert_eq!((word(&mut g, 48), word(&mut g, 32)), (0, 136 * BLOCK), "{way:?}: it does not get smaller under it");
        assert_eq!(does(&mut g, 0, 9, 1), (1, 0));
        assert_eq!(does(&mut g, 2, 0, 0), (0, 0));
        assert_eq!(word(&mut g, 32), 0, "{way:?}");
        assert_eq!(does(&mut g, 0, 0, 1), (3, 0));
        g.say(1, u64::MAX);
        assert_eq!((word(&mut g, 48), word(&mut g, 32)), (1 << 30, 1 << 30), "{way:?}");
    }
}

#[test]
fn only_the_machine_takes_them_out() {
    for way in ways() {
        let mut g = guest(way, false);
        assert_eq!(does(&mut g, 0, 0, 8), (0, 0));
        g.start(0);
        assert_eq!(word(&mut g, 40), 8 * BLOCK, "{way:?}: the device began again");
        let mut g = g.moved::<Mem>(setup());
        assert_eq!((word(&mut g, 40), does(&mut g, 3, 0, 8)), (8 * BLOCK, (0, 0)), "{way:?}: it moved");
        g.end.drive.lock().unwrap().asked.clear();
        g.machine.reset(&g.slot, Reset::Machine);
        g.place();
        g.start(0);
        assert_eq!(word(&mut g, 40), 0, "{way:?}");
        assert_eq!(g.end.drive.lock().unwrap().asked, [Request::Leave { pages: vec![(AT, 1 << 30)].into() }], "{way:?}: all of it goes back");
    }
}

#[test]
fn a_guest_that_does_not_know_that_it_is_not_there_stays_out() {
    let mut g = Guest::new::<Mem>(Way::New, setup(), Drive::default());
    let offered = g.offers();
    assert_ne!(offered & feature::NOT_READ, 0);
    for (wanted, good) in [(offered & !feature::NOT_READ, false), (offered, true)] {
        g.write(0x70, 0);
        g.write(0x70, 3);
        for (half, word) in [(0, wanted as u32), (1, (wanted >> 32) as u32)] {
            g.write(0x24, half);
            g.write(0x20, word);
        }
        g.write(0x70, 0xb);
        assert_eq!(g.read(0x70) & 8 != 0, good);
    }
}

#[test]
fn what_cannot_be_is_said() {
    let said = |s: Setup| Mem::new(s).map(|_| ()).map_err(|e| e.0.into_owned());
    assert_eq!(said(Setup { wanted: BLOCK + 1, ..setup() }), Err("'requested-size' property has to be multiples of 'block-size' (0x200000)".into()));
    assert_eq!(said(Setup { at: 1, ..setup() }), Err("'memaddr' property has to be multiples of 'block-size' (0x200000)".into()));
    for bad in [Setup { block: 3 * MIB, ..setup() }, Setup { block: MIB / 2, ..setup() }, Setup { wanted: 2 << 30, ..setup() }, Setup { at: 0u64.wrapping_sub(BLOCK), ..setup() }, Setup { size: 1 << 50, ..setup() }] {
        assert!(said(bad).is_err());
    }
    // A request that is cut, or that nobody knows, breaks it.
    for (kind, out, into) in [(0, 23, 10), (0, 24, 9), (4, 24, 10)] {
        let mut g = guest(Way::New, false);
        let at = g.room(24);
        g.memory.write(at, &[kind, 0]).unwrap();
        g.put(0, &[(at, out, false), (at, into, true)], false);
        g.ring(0);
        assert_eq!((g.read(0x70) & 0x40, g.back(0).len()), (0x40, 0));
    }
}
