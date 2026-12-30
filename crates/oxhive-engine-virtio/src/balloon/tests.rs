// Own
use super::*;
use crate::pci::VirtioPci;
use crate::testing::{BUFFERS, Busy, Drive, Guest, MMIO, WAYS, Way, made, made_pci};
use oxhive_engine_base::trial;
use oxhive_engine_pci::Pci;

fn reports() -> Setup {
    Setup { reports: true, on_need: true, ..Setup::default() }
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pci<VirtioPci<Balloon, 1>>>(&made_pci(Way::NewPci, reports()));
    for way in MMIO {
        trial::laws::<Mmio<Balloon>>(&made::<Balloon>(way, reports()));
        trial::laws::<Busy<Balloon>>(&(way, Setup::default()));
    }
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Mmio<Balloon>>(&made::<Balloon>(Way::New, Setup::default()), &[include_str!("states/1.hex")]);
}

fn asked(g: &Guest) -> Vec<Request> {
    std::mem::take(&mut g.end.drive.lock().unwrap().asked)
}
fn left(pages: &[(u64, u32)]) -> Request {
    Request::Leave { pages: pages.to_vec().into() }
}

#[test]
fn the_guest_leaves_memory_and_takes_it_back() {
    for way in WAYS {
        let mut g = Guest::new::<Balloon>(way, Setup::default(), Drive { slow: true, ..Drive::default() });
        g.start(0);
        g.say(3, 40 << 20);
        assert_eq!((g.interrupted(), g.config(0, 8)), (2, vec![0, 0x28, 0, 0, 0, 0, 0, 0]), "{way:?}");
        // Upwards, downwards, one alone, and one that is no memory.
        let at = g.room(64);
        let pages: Vec<u8> = [0x300u32, 0x301, 0x310, 0x30f, 0x30e, 0x320, 0xffff_ffff].iter().flat_map(|p| p.to_le_bytes()).collect();
        g.memory.write(at, &pages).unwrap();
        let id = g.put(0, &[(at, 6, false), (at + 6, 22, false)], false);
        g.ring(0);
        assert_eq!(asked(&g), [left(&[(0x30_0000, 0x2000), (0x30_e000, 0x3000), (0x32_0000, 0x1000)])], "{way:?}");
        assert!(g.back(0).is_empty(), "it is not told until the node has them");
        g.answer(0);
        assert_eq!(g.back(0), [(id, 0)]);
        g.set_config(4, &7u32.to_le_bytes());
        assert_eq!(g.config(4, 4), [7, 0, 0, 0]);
        let id = g.put(1, &[(at, 28, false)], false);
        g.ring(1);
        assert_eq!((g.back(1), asked(&g).len()), (vec![(id, 0)], 0), "what it takes back it has already");
    }
}

#[test]
fn what_is_free_is_reported() {
    for poison in [0u32, 0xaa] {
        let mut g = Guest::new::<Balloon>(Way::New, reports(), Drive::default());
        g.start(0);
        g.set_config(12, &poison.to_le_bytes());
        let id = g.put(3, &[(BUFFERS + 0x20_0000, 0x1_0000, true)], false);
        g.ring(3);
        assert_eq!(g.back(3), [(id, 0)]);
        assert_eq!(asked(&g), if poison == 0 { vec![left(&[(BUFFERS + 0x20_0000, 0x1_0000)])] } else { vec![] });
    }
}

#[test]
fn it_says_how_much_it_uses() {
    for way in WAYS {
        let mut g = Guest::new::<Balloon>(way, Setup::default(), Drive::default());
        g.start(0);
        let at = g.room(64);
        let mut b = 4u16.to_le_bytes().to_vec();
        b.extend(123_456u64.to_le_bytes());
        g.memory.write(at, &b).unwrap();
        g.put(2, &[(at, 10, false)], false);
        g.ring(2);
        g.end.drive.lock().unwrap().told.retain(|t| matches!(t, Tell::Figures(_)));
        assert_eq!(g.told(), [Tell::Figures(vec![(4, 123_456)].into())], "{way:?}");
        assert!(g.back(2).is_empty(), "it is kept until new ones are wanted");
        g.say(4, 5);
        assert_eq!(g.back(2).len(), 1);
        // From here on, every 5 s after the last ones.
        let now = g.machine.clock.now();
        g.put(2, &[(at, 10, false)], false);
        g.ring(2);
        g.machine.step(now.after(4_999_999_999)).unwrap();
        assert!(g.back(2).is_empty());
        g.machine.step(now.after(5_000_000_000)).unwrap();
        assert_eq!(g.back(2).len(), 1, "{way:?}");
        // The time goes on in another engine.
        g.put(2, &[(at, 10, false)], false);
        g.ring(2);
        let mut g = g.moved::<Balloon>(Setup::default());
        g.machine.step(now.after(11_000_000_000)).unwrap();
        assert_eq!(g.back(2).len(), 1);
    }
}

#[test]
fn a_guest_that_begins_again_has_all_its_memory() {
    let mut g = Guest::new::<Balloon>(Way::New, Setup::default(), Drive::default());
    g.start(0);
    g.told();
    g.say(3, 8192);
    g.set_config(4, &2u32.to_le_bytes());
    assert_eq!(g.told(), [Tell::Left(8192)]);
    g.write(0x70, 0);
    assert_eq!(g.told(), [Tell::Left(0)]);
    assert_eq!(g.config(0, 8), [2, 0, 0, 0, 0, 0, 0, 0], "what is wanted of it is the same");
}
