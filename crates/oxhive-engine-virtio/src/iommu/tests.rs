// Spec: docs/engine-specs/iommus.md
use super::*;
use crate::pci::VirtioPci;
use crate::testing::{Busy, Drive, Guest, WAYS, Way, made, made_pci};
use oxhive_engine_base::{Reset, trial};
use oxhive_engine_pci::Pci;

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pci<VirtioPci<Iommu, 0>>>(&made_pci(Way::NewPci, Setup::default()));
    for way in [Way::New, Way::Packed] {
        trial::laws::<Mmio<Iommu>>(&made::<Iommu>(way, Setup::default()));
        trial::laws::<Busy<Iommu>>(&(way, Setup::default()));
    }
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Mmio<Iommu>>(&made::<Iommu>(Way::New, Setup::default()), &[include_str!("states/1.hex")]);
}

fn of(text: &str) -> Result<Setup, String> {
    let all = text.split(';').filter_map(|o| o.split_once('=')).map(|(k, v)| (k.into(), v.into())).collect();
    Iommu::setup(&Options(all)).map_err(|e| e.0.into_owned())
}
/// Only those that it can have: it does not speak the old interface.
fn ways() -> impl Iterator<Item = Way> {
    WAYS.into_iter().filter(|w| !w.old())
}
/// An order with these numbers after its kind, of 4 or 8 bytes, and room for so much. What it says, and how much was written.
fn asks(g: &mut Guest, kind: u8, numbers: &[(u64, usize)], room: u32) -> (u8, u32) {
    let mut all = vec![kind, 0, 0, 0];
    numbers.iter().for_each(|(n, len)| all.extend(&n.to_le_bytes()[..*len]));
    g.room = crate::testing::BUFFERS;
    let (from, to) = (g.room(all.len()), g.room(1024));
    g.memory.write(from, &all).unwrap();
    g.memory.write(to, &[0xaa; 1024]).unwrap();
    g.put(0, &[(from, all.len() as u32, false), (to, room, true)], false);
    g.ring(0);
    let back = g.back(0);
    assert_eq!(back.len(), 1);
    (g.memory.load_u8(to + u64::from(back[0].1) - 4).unwrap(), back[0].1)
}
fn attach(g: &mut Guest, domain: u64, card: u64, flags: u64) -> u8 {
    asks(g, 1, &[(domain, 4), (card, 4), (flags, 4), (0, 4)], 4).0
}
fn detach(g: &mut Guest, domain: u64, card: u64) -> u8 {
    asks(g, 2, &[(domain, 4), (card, 4), (0, 8)], 4).0
}
fn map(g: &mut Guest, domain: u64, first: u64, last: u64, to: u64, flags: u64) -> u8 {
    asks(g, 3, &[(domain, 4), (first, 8), (last, 8), (to, 8), (flags, 4)], 4).0
}
fn unmap(g: &mut Guest, domain: u64, first: u64, last: u64) -> u8 {
    asks(g, 4, &[(domain, 4), (first, 8), (last, 8), (0, 4)], 4).0
}

#[test]
fn what_it_says_of_itself() {
    let number = |b: &[u8]| b.iter().rev().fold(0u64, |n, b| n << 8 | u64::from(*b));
    for way in ways() {
        for (text, page, last, bypass) in [("", 4096, u64::MAX, 1), ("granule=64k;aw-bits=39;boot-bypass=off", 65536, (1 << 39) - 1, 0)] {
            let mut g = Guest::new::<Iommu>(way, of(text).unwrap(), Drive::default());
            let c = g.config(0, 40);
            assert_eq!([&c[..8], &c[8..16], &c[16..24], &c[24..28], &c[28..32], &c[32..36], &c[36..]].map(number), [!(page - 1), 0, last, 0, 0xffff_ffff, 512, bypass], "{way:?}");
            assert_eq!(g.offers() & 0xff_ffff, 0b111_0111);
            g.start(0);
            assert_eq!(g.queues(), 2);
            g.set_config(36, &[1]);
            assert_eq!(g.config(36, 1), [1]);
            g.set_config(36, &[2]);
            g.set_config(32, &[7]);
            assert_eq!(g.config(32, 5), [0, 2, 0, 0, 1], "{way:?}: only those two, and only there");
            g.set_config(36, &[0]);
            g.write(0x70, 0);
            assert_eq!(g.config(36, 1), [0], "{way:?}: with the device it stays");
            g.machine.reset(&g.slot, Reset::Machine);
            g.place();
            assert_eq!(g.config(36, 1), [bypass as u8], "{way:?}: with the machine it goes back");
        }
    }
    for (text, why) in [
        ("aw-bits=31", "aw-bits must be within [32,64]"),
        ("aw-bits=65", "aw-bits must be within [32,64]"),
        ("reserved-regions=0:1:0,2:3:2", "reserved region 1 has an invalid type"),
        ("reserved-regions=0:1", "reserved region '0:1': it has to be LOW:HIGH:KIND"),
        ("granule=2k", "Parameter 'granule' does not accept value '2k'"),
    ] {
        assert_eq!(of(text).unwrap_err(), why);
    }
}

#[test]
fn its_orders_and_what_each_one_answers() {
    const OK: u8 = 0;
    const INVALID: u8 = 4;
    const RANGE: u8 = 5;
    const NOT_THERE: u8 = 6;
    for way in ways() {
        let mut g = Guest::new::<Iommu>(way, Setup::default(), Drive::default());
        g.start(0);
        let g = &mut g;
        assert_eq!([detach(g, 1, 8), attach(g, 1, 8, 2), attach(g, 1, 1 << 16, 0), attach(g, 1, 8, 0), attach(g, 1, 8, 1)], [NOT_THERE, INVALID, NOT_THERE, OK, INVALID], "{way:?}");
        assert_eq!([map(g, 2, 0, 9, 0, 1), map(g, 1, 0, 9, 0xa000, 1), map(g, 1, 9, 9, 0, 1), map(g, 1, 10, 9, 0, 1), map(g, 1, 10, 19, 0, 8)], [NOT_THERE, OK, INVALID, INVALID, INVALID], "{way:?}");
        assert_eq!([unmap(g, 2, 0, 9), unmap(g, 1, 4, 20), unmap(g, 1, 0, 4), unmap(g, 1, 20, 30), unmap(g, 1, 0, 20)], [NOT_THERE, RANGE, RANGE, OK, OK], "{way:?}");
        assert_eq!([detach(g, 2, 8), detach(g, 1, 8), detach(g, 1, 8), map(g, 1, 0, 9, 0, 1)], [INVALID, OK, NOT_THERE, NOT_THERE], "{way:?}: it went with its last card");
        // One that is not known, and those that are cut.
        assert_eq!(asks(g, 9, &[(0, 8)], 4), (2, 4));
        for kind in 1..=5 {
            assert_eq!(asks(g, kind, &[(0, 2)], 600), (INVALID, 4), "{way:?}: {kind}");
        }
    }
}

#[test]
fn what_is_told_of_a_card() {
    for way in ways() {
        let mut g = Guest::new::<Iommu>(way, of("reserved-regions=0xfee00000:0xfeefffff:1,0:4095:0").unwrap(), Drive::default());
        g.start(0);
        assert_eq!(asks(&mut g, 5, &[(8, 4), (0, 8)], 516), (0, 516), "{way:?}");
        let mut b = [0; 52];
        // The room comes after an order of 16 bytes, that takes 128.
        g.memory.read(crate::testing::BUFFERS + 128, &mut b).unwrap();
        assert_eq!(b[..24], [1, 0, 20, 0, 1, 0, 0, 0, 0, 0, 0xe0, 0xfe, 0, 0, 0, 0, 0xff, 0xff, 0xef, 0xfe, 0, 0, 0, 0]);
        assert_eq!(b[24..], [1, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0x0f, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(asks(&mut g, 5, &[(1 << 16, 4)], 516), (6, 516));
        assert_eq!(asks(&mut g, 5, &[(8, 4)], 515).0, 4);
        let many = (0..22).map(|n| format!("{n}:{n}:0")).collect::<Vec<_>>().join(",");
        let mut g = Guest::new::<Iommu>(way, of(&format!("reserved-regions={many}")).unwrap(), Drive::default());
        g.start(0);
        assert_eq!(asks(&mut g, 5, &[(8, 4)], 516), (4, 516), "{way:?}: they do not fit");
    }
}

#[test]
fn what_a_card_could_not_do_is_an_event() {
    for way in ways() {
        let mut g = Guest::new::<Iommu>(way, Setup::default(), Drive::default());
        g.start(0);
        let lines = g.queues() as u16;
        let could_not = |g: &Guest| _ = g.machine.message(&g.slot, lines, 0x1234_5678_9abc, 0x18 | 2 << 32 | 2 << 40);
        // Nobody has a buffer for it.
        could_not(&g);
        let at = g.room(64);
        let place = g.put(1, &[(at, 64, true)], false);
        g.ring(1);
        assert!(g.back(1).is_empty(), "{way:?}");
        could_not(&g);
        assert_eq!(g.back(1), [(place, 24)], "{way:?}");
        let mut b = [0; 24];
        g.memory.read(at, &mut b).unwrap();
        assert_eq!(b, [2, 0, 0, 0, 2, 1, 0, 0, 0x18, 0, 0, 0, 0, 0, 0, 0, 0xbc, 0x9a, 0x78, 0x56, 0x34, 0x12, 0, 0], "{way:?}");
    }
}

#[test]
fn it_goes_on_in_another_process() {
    let mut g = Guest::new::<Iommu>(Way::NewPci, Setup::default(), Drive::default());
    g.start(0);
    assert_eq!([attach(&mut g, 1, 8, 0), attach(&mut g, 2, 9, 1), map(&mut g, 1, 0x1000, 0x1fff, 0, 3)], [0; 3]);
    g.set_config(36, &[0]);
    let mut g = g.moved::<Iommu>(Setup::default());
    assert_eq!(g.config(36, 1), [0]);
    assert_eq!([map(&mut g, 1, 0x1800, 0x2fff, 0, 3), map(&mut g, 2, 0, 1, 0, 3), detach(&mut g, 2, 9), unmap(&mut g, 1, 0, u64::MAX)], [4, 4, 0, 0]);
}
