// Own
use super::*;
use crate::testing::{BUFFERS, Busy, Drive, Guest, WAYS, Way, made};
use oxhive_engine_base::{Device, Reset, trial};

const SIZE: usize = 1 << 20;

fn guest(way: Way) -> Guest {
    Guest::new::<Blk>(way, Setup::default(), Drive { bytes: vec![0; SIZE], ..Drive::default() })
}

#[test]
fn it_keeps_the_laws() {
    for way in WAYS {
        trial::laws::<Mmio<Blk>>(&made::<Blk>(way, Setup::default()));
        trial::laws::<Busy<Blk>>(&(way, Setup { queues: 2, places: 8, ..Setup::default() }));
        trial::laws::<Busy<Blk>>(&(way, Setup { places: 8, cache: false, cache_can_change: false, ..Setup::default() }));
    }
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Mmio<Blk>>(&made::<Blk>(Way::New, Setup::default()), &[include_str!("states/1.hex")]);
}

/// A request in three pieces or more; it says where the answer comes.
fn ask(g: &mut Guest, queue: usize, kind: u32, sector: u64, data: &[(u64, u32, bool)], apart: bool) -> (u16, u64) {
    let head = g.room(16);
    let answer = g.room(1);
    g.memory.write(head, &(u128::from(kind) | u128::from(sector) << 64).to_le_bytes()).unwrap();
    g.memory.write(answer, &[0xaa]).unwrap();
    let mut all = vec![(head, 16, false)];
    all.extend(data);
    all.push((answer, 1, true));
    (g.put(queue, &all, apart), answer)
}
fn byte(g: &Guest, at: u64) -> u8 {
    g.memory.load_u8(at).unwrap()
}
fn pattern(len: usize, seed: u8) -> Vec<u8> {
    (0..len).map(|n| (n / 7) as u8 ^ seed).collect()
}

#[test]
fn what_is_written_is_read() {
    for way in WAYS {
        for apart in [false, true] {
            let mut g = guest(way);
            g.start(0);
            assert_eq!(g.config(0, 8), (SIZE as u64 / 512).to_le_bytes(), "{way:?}");
            // More times than there are places, so that everything goes round.
            for n in 0..300u64 {
                let (from, to) = (BUFFERS + 0x200000, BUFFERS + 0x210000);
                let bytes = pattern(4096, n as u8);
                g.memory.write(from, &bytes).unwrap();
                // In pieces that do not agree with anything.
                let (w, how) = ask(&mut g, 0, 1, n * 3, &[(from, 1000, false), (from + 1000, 3096, false)], apart);
                g.ring(0);
                assert_eq!((g.back(0), byte(&g, how), g.interrupted()), (vec![(w, 1)], 0, 1), "{way:?} {n}");
                let (r, how) = ask(&mut g, 0, 0, n * 3, &[(to, 1, true), (to + 1, 4095, true)], apart);
                g.ring(0);
                assert_eq!((g.back(0), byte(&g, how), g.interrupted()), (vec![(r, 4097)], 0, 1), "{way:?} {n}");
                let mut back = vec![0; 4096];
                g.memory.read(to, &mut back).unwrap();
                assert!(back == bytes, "{way:?} {n}");
            }
        }
    }
}

#[test]
fn many_at_once_and_in_any_order() {
    for way in WAYS {
        for events in [false, true] {
            let mut g = guest(way);
            g.events = events;
            g.start(0);
            g.end.drive.lock().unwrap().slow = true;
            let data = BUFFERS + 0x200000;
            for round in 0..20 {
                let mut out = Vec::new();
                for n in 0..60u64 {
                    out.push(ask(&mut g, 0, 0, n, &[(data + n * 512, 512, true)], n % 2 == 0));
                }
                g.ring(0);
                assert_eq!((g.waiting(), g.back(0).len(), g.interrupted()), (60, 0, 0));
                let mut odd = 7 + round;
                while g.waiting() > 0 {
                    odd = odd * 31 % 1009;
                    g.answer(odd % g.waiting());
                    let back = g.back(0);
                    assert_eq!((back.len(), g.interrupted()), (1, 1), "{way:?}");
                    let one = out.iter().position(|o| o.0 == back[0].0).unwrap();
                    assert_eq!(byte(&g, out.swap_remove(one).1), 0);
                }
                assert!(out.is_empty());
            }
        }
    }
}

#[test]
fn the_guest_is_told_once_for_many() {
    for way in WAYS {
        let mut g = guest(way);
        g.start(0);
        g.back(0);
        g.end.drive.lock().unwrap().slow = true;
        let data = BUFFERS + 0x200000;
        for n in 0..10u64 {
            ask(&mut g, 0, 0, n, &[(data, 512, true)], false);
        }
        g.ring(0);
        g.answer(0);
        assert_eq!(g.interrupted(), 1);
        for _ in 1..10 {
            g.answer(0);
        }
        // It has not looked at the first one yet, so it does not want to know of the others.
        assert_eq!((g.interrupted(), g.back(0).len()), (0, 10), "{way:?}");
    }
}

#[test]
fn what_is_wrong_is_said_and_breaks_nothing() {
    for way in WAYS {
        let mut g = guest(way);
        g.start(0);
        let data = BUFFERS + 0x200000;
        let end = SIZE as u64 / 512;
        let mut range = Vec::new();
        for (sector, sectors, flags) in [(8u64, 8u32, 0u32), (8, 8, 2), (end, 1, 0), (0, 4_194_304, 0), (8, 8, 1)] {
            let at = g.room(16);
            g.memory.write(at, &(u128::from(sector) | u128::from(sectors) << 64 | u128::from(flags) << 96).to_le_bytes()).unwrap();
            range.push((at, 16, false));
        }
        let (into, from) = ((data, 512, true), (data, 512, false));
        let cases = [
            (0, end - 1, vec![into], 0),
            (0, end, vec![into], 1),
            (0, u64::MAX, vec![into], 1),
            (0, u64::MAX / 512, vec![into], 1),
            (0, end - 1, vec![into, into], 1),
            (0, 0, vec![(data, 511, true)], 1),
            (1, end, vec![from], 1),
            (1, 0, vec![(data, 100, false)], 1),
            (0x8000_0001, 0, vec![from], 0),
            (4, 0, vec![], 0),
            (2, 0, vec![], 2),
            (99, 0, vec![into], 2),
            (8, 0, vec![(data, 20, true)], 0),
            (11, 0, vec![range[0]], 0),
            (11, 0, vec![range[1]], 2),
            (11, 0, vec![range[4]], 2),
            (11, 0, vec![range[2]], 1),
            (11, 0, vec![range[3]], 1),
            (13, 0, vec![range[4]], 0),
            (13, 0, vec![range[1]], 2),
            (13, 0, vec![range[0], range[0]], 2),
        ];
        for (kind, sector, data, answer) in cases {
            let (id, how) = ask(&mut g, 0, kind, sector, &data, false);
            g.ring(0);
            assert_eq!((g.back(0)[0].0, byte(&g, how)), (id, answer), "{way:?}: {kind} at {sector}");
        }
        assert_eq!(g.end.drive.lock().unwrap().flushes, 1);
        g.end.drive.lock().unwrap().fails = true;
        let (_, how) = ask(&mut g, 0, 0, 0, &[into], false);
        g.ring(0);
        assert_eq!(byte(&g, how), 1);
        assert_eq!(g.read(0x70) & 0x40, 0, "it still works");
    }
}

#[test]
fn a_guest_that_breaks_the_rules_stops_only_its_disk() {
    let data = BUFFERS + 0x200000;
    let bad: [&[(u64, u32, bool)]; 7] = [
        // Without a head, or without room for the answer; short; the wrong way around; where there is no memory; of nothing; the head to be written.
        &[(data, 512, true)],
        &[(data, 16, false)],
        &[(data, 15, false), (data, 1, true)],
        &[(data, 16, false), (data, 1, true), (data, 512, false)],
        &[(data, 16, false), (0xfff0_0000, 512, true), (data, 1, true)],
        &[(data, 16, false), (data, 0, true), (data, 1, true)],
        &[(data, 16, false), (data, u32::MAX, true), (data, 1, true)],
    ];
    for way in WAYS {
        for pieces in bad {
            for apart in [false, true] {
                let mut g = guest(way);
                g.start(0);
                g.put(0, pieces, apart);
                g.ring(0);
                assert!(g.back(0).is_empty());
                if way != Way::Old {
                    assert_eq!((g.read(0x70), g.interrupted()), (0x4f, 2), "{way:?} {pieces:?}");
                }
                // It answers no more until it begins again.
                ask(&mut g, 0, 0, 0, &[(data, 512, true)], false);
                g.ring(0);
                assert!(g.back(0).is_empty() && g.waiting() == 0);
                g.start(0);
                let (id, _) = ask(&mut g, 0, 0, 0, &[(data, 512, true)], false);
                g.ring(0);
                assert_eq!(g.back(0), [(id, 513)], "{way:?} {pieces:?}");
                assert_eq!(g.slot.spent().failures, 0);
            }
        }
    }
}

#[test]
fn a_drive_that_does_not_answer_stops_nobody() {
    for way in WAYS {
        let mut g = guest(way);
        g.start(0);
        g.end.drive.lock().unwrap().slow = true;
        let data = BUFFERS + 0x200000;
        ask(&mut g, 0, 0, 0, &[(data, 512, true)], false);
        g.ring(0);
        // Its registers answer meanwhile, and a reset is not told until nothing can touch the memory.
        assert_eq!(g.read(8), 2);
        g.write(0x70, 0);
        assert_eq!(g.read(0x70), 0x40);
        g.answer(0);
        assert_eq!((g.read(0x70), g.interrupted()), (0, 0));
        // A driver that does not wait for that: what it asks waits.
        g.start(0);
        ask(&mut g, 0, 0, 0, &[(data, 512, true)], false);
        g.ring(0);
        assert_eq!(g.waiting(), 1);
        g.start(0);
        let (id, _) = ask(&mut g, 0, 0, 1, &[(data, 512, true)], false);
        g.ring(0);
        assert_eq!(g.waiting(), 1, "only the one from before");
        g.answer(0);
        let now = g.machine.clock.now();
        g.machine.step(now.after(1)).unwrap();
        assert_eq!(g.waiting(), 1, "and now the new one");
        g.answer(0);
        assert_eq!(g.back(0), [(id, 513)], "{way:?}");
        // The whole machine does not wait.
        ask(&mut g, 0, 0, 0, &[(data, 512, true)], false);
        g.ring(0);
        g.machine.reset(&g.slot, Reset::Machine);
        assert_eq!((g.waiting(), g.read(0x70)), (0, 0));
    }
}

#[test]
fn one_queue_begins_again() {
    let mut g = Guest::new::<Blk>(Way::New, Setup { queues: 2, ..Setup::default() }, Drive { bytes: vec![0; SIZE], slow: true, ..Drive::default() });
    g.start(0);
    let data = BUFFERS + 0x200000;
    for q in [0, 1] {
        ask(&mut g, q, 0, 0, &[(data, 512, true)], false);
        g.ring(q);
    }
    g.write(0x30, 1);
    g.write(0xc0, 1);
    assert_eq!((g.read(0xc0), g.read(0x44)), (1, 0));
    g.answer(1);
    assert_eq!((g.read(0xc0), g.back(1).len()), (0, 0));
    g.answer(0);
    assert_eq!(g.back(0).len(), 1, "the other one goes on");
    g.open(1, 64);
    let (id, _) = ask(&mut g, 1, 0, 0, &[(data, 512, true)], false);
    g.ring(1);
    g.answer(0);
    assert_eq!(g.back(1), [(id, 513)]);
}

#[test]
fn another_engine_goes_on_with_what_was_under_way() {
    for way in WAYS {
        let mut g = guest(way);
        g.start(0);
        g.end.drive.lock().unwrap().slow = true;
        let data = BUFFERS + 0x200000;
        g.memory.write(data, &pattern(30 * 512, 9)).unwrap();
        let mut out = Vec::new();
        for n in 0..30u64 {
            out.push(ask(&mut g, 0, 1, n, &[(data + n * 512, 512, false)], n % 2 == 0));
        }
        g.ring(0);
        for _ in 0..10 {
            g.answer(3);
        }
        // The rest is asked again, although the guest changes its descriptors meanwhile.
        let mut g = g.moved::<Blk>(Setup::default());
        g.memory.write(0x10000, &vec![0xff; 16 * 100]).unwrap();
        assert_eq!(g.waiting(), 20, "{way:?}");
        if way == Way::Packed {
            // There the descriptors are also where it answers.
            continue;
        }
        for _ in 0..20 {
            g.answer(0);
        }
        assert_eq!(g.back(0).len(), 30);
        assert!(out.iter().all(|(_, how)| byte(&g, *how) == 0));
        assert!(g.end.drive.lock().unwrap().bytes[..30 * 512] == pattern(30 * 512, 9));
    }
}

#[test]
fn its_size_changes() {
    let mut g = guest(Way::New);
    g.start(0);
    let before = g.read(0xfc);
    g.changed(2 * SIZE);
    assert_eq!((g.interrupted(), g.config(0, 8)), (2, (2 * SIZE as u64 / 512).to_le_bytes().to_vec()));
    assert_ne!(g.read(0xfc), before);
    let mut g = Guest::new::<Blk>(Way::New, Setup::default(), Drive { bytes: vec![0; SIZE], read_only: true, ..Drive::default() });
    assert!(g.start(0).has(feature::READ_ONLY));
    let data = BUFFERS + 0x200000;
    let (_, how) = ask(&mut g, 0, 1, 0, &[(data, 512, false)], false);
    g.ring(0);
    assert_eq!(byte(&g, how), 1);
}

#[test]
fn when_a_write_is_safe() {
    // What the driver took, the cache of the setup, and whether each write has to be safe.
    for (without, cache, safe) in [(0, true, false), (0, false, true), (feature::CACHE, true, false), (feature::CACHE | feature::FLUSH, true, true)] {
        let mut g = Guest::new::<Blk>(Way::New, Setup { cache, ..Setup::default() }, Drive { bytes: vec![0; SIZE], ..Drive::default() });
        g.start(without);
        let data = BUFFERS + 0x200000;
        ask(&mut g, 0, 1, 0, &[(data, 512, false)], false);
        g.ring(0);
        let last = g.end.drive.lock().unwrap().asked.last().cloned();
        assert_eq!(last, Some(Request::Drain { at: 0, from: vec![(data, 512)].into(), safe }), "{without:#x} {cache}");
        g.back(0);
        if safe {
            let at = g.room(16);
            g.memory.write(at, &(8u128 << 64).to_le_bytes()).unwrap();
            ask(&mut g, 0, 13, 0, &[(at, 16, false)], false);
            g.ring(0);
            assert_eq!((g.back(0).len(), g.end.drive.lock().unwrap().flushes), (1, 1), "zeros too");
        }
        if without == 0 {
            // The guest changes it.
            g.door.write(oxhive_engine_base::Space::MEMORY, crate::testing::AT + 0x120, &[u8::from(!cache)]);
            assert_eq!(g.config(32, 1), [u8::from(!cache)]);
        }
    }
}

#[test]
fn options_that_cannot_be() {
    let says = |name: &str, value: &str| Blk::setup(&Options(vec![(name.into(), value.into())])).map(|_| ()).map_err(|e| e.0.into_owned());
    assert_eq!(says("queue-size", "3"), Err("invalid queue-size property (3), must be a power of 2 (max 1024)".into()));
    assert_eq!(says("queue-size", "2"), Err("invalid queue-size property (2), must be > 2".into()));
    assert_eq!(says("num-queues", "0"), Err("num-queues property must be larger than 0".into()));
    assert_eq!(says("max-discard-sectors", "0"), Err("invalid max-discard-sectors property (0), must be between 1 and 4194303".into()));
    assert!(says("logical_block_size", "4096").is_ok() && says("logical_block_size", "1000").is_err() && says("opt_io_size", "100").is_err());
    assert!(<Mmio<Blk> as Device>::OPTIONS.iter().any(|o| o.name == "force-legacy") && <Mmio<Blk> as Device>::OPTIONS.iter().all(|o| !o.name.is_empty()));
}
