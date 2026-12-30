// Own
use super::*;
use crate::pci::VirtioPci;
use crate::testing::{BUFFERS, Busy, Drive, Guest, MESSAGES, MMIO, SEAT, WAYS, Way, made, made_pci};
use oxhive_engine_base::{Device, Reset, trial};
use oxhive_engine_pci::{Bus, Link, Pci, Seat};
use std::sync::{Arc, Mutex};

const SIZE: usize = 1 << 20;

fn guest(way: Way) -> Guest {
    Guest::new::<Blk>(way, Setup::default(), Drive { bytes: vec![0; SIZE], ..Drive::default() })
}

#[test]
fn it_keeps_the_laws() {
    for link in [Link::Root, Link::Port] {
        let (seat, setup) = made_pci(Way::Packed, Setup::default());
        trial::laws::<Pci<VirtioPci<Blk, 1>>>(&(Seat { link, ..seat }, setup));
    }
    for way in MMIO {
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

/// What the guest said of its cache goes with it, and is obeyed from the first write on.
#[test]
fn its_cache_goes_with_it_when_it_moves() {
    for way in WAYS {
        let mut g = Guest::new::<Blk>(way, Setup::default(), Drive { bytes: vec![0; SIZE], safe: vec![0; SIZE], ..Drive::default() });
        g.start(0);
        let writes = |g: &mut Guest, seed: u8| {
            for n in 0..100u64 {
                let data = BUFFERS + 0x200000;
                g.memory.write(data, &[seed ^ n as u8; 512]).unwrap();
                ask(g, 0, 1, n, &[(data, 512, false)], false);
                g.ring(0);
                assert_eq!(g.back(0).len(), 1);
            }
        };
        let left = |g: &Guest, seed: u8| {
            let d = g.end.drive.lock().unwrap();
            assert_eq!(d.flushes, 0, "nobody flushed");
            (0..100).filter(|n| d.safe[n * 512..][..512] == [seed ^ *n as u8; 512]).count()
        };
        writes(&mut g, 0x80);
        assert_eq!(left(&g, 0x80), 0, "{way:?}: this drive loses what is not flushed");
        g.set_config(32, &[0]);
        // The other engine is made with a cache, as this one was.
        let mut g = g.moved::<Blk>(Setup::default());
        assert_eq!(g.config(32, 1), [0], "{way:?}");
        writes(&mut g, 0xc0);
        assert_eq!(left(&g, 0xc0), 100, "{way:?}");
    }
}

/// Rule 10: one that comes late, or too early, starts nothing.
#[test]
fn a_notice_counts_only_while_it_works() {
    for way in WAYS {
        let mut g = guest(way);
        let line = |g: &Guest| g.machine.message(&g.slot, 0, 0, 0);
        let done = |g: &Guest| g.end.drive.lock().unwrap().flushes;
        line(&g);
        g.start(0);
        ask(&mut g, 0, 4, 0, &[], false);
        line(&g);
        assert_eq!(done(&g), 1, "{way:?}: by its line it is as good as by its register");
        ask(&mut g, 0, 4, 0, &[], false);
        g.write(0x70, 0);
        line(&g);
        g.write(0x70, 1);
        g.write(0x70, 3);
        line(&g);
        assert_eq!(done(&g), 1, "{way:?}: it was stopped");
        g.start(0);
        line(&g);
        assert_eq!(done(&g), 1, "{way:?}: what was there before is not there");
        ask(&mut g, 0, 4, 0, &[], false);
        line(&g);
        assert_eq!(done(&g), 2, "{way:?}");
    }
}

/// While somebody looks at its queue by itself the guest does not have to ring, and before that ends it has to again.
#[test]
fn who_looks_at_a_queue_is_not_rung() {
    for (way, events) in WAYS.into_iter().flat_map(|w| [(w, true), (w, false)]) {
        let mut g = guest(way);
        g.events = events;
        g.start(0);
        let say = |g: &Guest, how| g.machine.message(&g.slot, 0, how, 0);
        assert!(g.listens(0) && !say(&g, crate::NEAR), "{way:?}: there is nothing");
        for n in 1..=300 {
            ask(&mut g, 0, 4, 0, &[], false);
            assert!(say(&g, crate::NEAR), "{way:?}: there was one");
            let ended = g.back(0).len();
            assert_eq!((g.end.drive.lock().unwrap().flushes, ended), (n, 1), "{way:?}");
            assert!(!g.listens(0) && !say(&g, crate::NEAR), "{way:?}, {events}, {n}");
            g.room = crate::testing::BUFFERS;
        }
        // One that came just before it stops looking is found then, or the guest would wait for ever.
        ask(&mut g, 0, 4, 0, &[], false);
        assert!(say(&g, 0) && g.listens(0) && g.back(0).len() == 1, "{way:?}, {events}");
        assert!(!say(&g, 0) && g.listens(0));
        g.ring(0);
        assert!(g.listens(0));
    }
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
                if !way.old() {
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
        // Of its bus: nobody waits for it, but the status says that something may still go to the memory.
        if !way.pci() {
            ask(&mut g, 0, 0, 0, &[(data, 512, true)], false);
            g.ring(0);
            g.machine.reset(&g.slot, Reset::Bus);
            assert_eq!((g.waiting(), g.read(0x70)), (1, 0x40));
            g.answer(0);
            assert_eq!((g.read(0x70), g.interrupted()), (0, 0));
            g.start(0);
        }
        // The whole machine does not wait.
        ask(&mut g, 0, 0, 0, &[(data, 512, true)], false);
        g.ring(0);
        g.machine.reset(&g.slot, Reset::Machine);
        // In a PCI bus nobody has given it its place again.
        assert_eq!((g.waiting(), g.read(0x70)), (0, if way.pci() { 0xff } else { 0 }));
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
        if way.packed() {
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

/// With the real drive: a write that waits because the node has no room left is not told, goes with the machine, and is done in the other node.
#[test]
fn one_that_waited_for_room_goes_with_the_machine() {
    use oxhive_blocks::{memory::Memory, raw::Raw};
    use oxhive_engine_disk::{Disk, Trouble};
    use std::time::{Duration, Instant};
    let until = |what: &str, good: &mut dyn FnMut() -> bool| {
        let end = Instant::now() + Duration::from_secs(20);
        while !good() {
            assert!(Instant::now() < end, "{what}");
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    for way in WAYS {
        let file = Arc::new(Memory::from_vec(&vec![0; SIZE]));
        file.ends_at(Some(64 << 10));
        let troubles = Arc::new(Mutex::new(Vec::<Trouble>::new()));
        let disk = || {
            let told = troubles.clone();
            let node = Raw::new(file.clone(), true).unwrap();
            Disk::new(Some(Arc::new(node)), Default::default(), Box::new(move |t| told.lock().unwrap().push(t.clone()))).unwrap()
        };
        let mut g = guest(way);
        let here = disk();
        here.join(&g.machine, &g.slot);
        g.start(0);
        let data = BUFFERS + 0x200000;
        g.memory.write(data, &pattern(3 * 512, 5)).unwrap();
        // The first one fits.
        let all: Vec<_> = [0, 1000, 1500].iter().zip(0..).map(|(at, n)| ask(&mut g, 0, 1, *at, &[(data + n * 512, 512, false)], false)).collect();
        g.ring(0);
        until("the first is told", &mut || byte(&g, all[0].1) == 0);
        until("two wait", &mut || troubles.lock().unwrap().len() == 2);
        assert!(troubles.lock().unwrap().iter().all(|t| t.kept && t.full && t.writing));
        until("and the first is given back", &mut || here.under_way() == 2);
        assert_eq!(g.back(0), [(all[0].0, 1)], "{way:?}");
        here.let_go(Duration::from_secs(5)).unwrap();
        assert_eq!([byte(&g, all[1].1), byte(&g, all[2].1)], [0xaa; 2]);

        // There is still no room where it goes: it waits there too, and is told to whoever stops that machine.
        let there = disk();
        let mut g = g.moved_to::<Blk>(Setup::default(), |g| there.join(&g.machine, &g.slot));
        drop(here);
        until("they wait again", &mut || troubles.lock().unwrap().len() == 4);
        assert!(g.back(0).is_empty());
        assert!(file.to_vec()[512..].iter().all(|b| *b == 0));

        file.ends_at(None);
        there.again();
        let mut back = Vec::new();
        until("they end", &mut || {
            back.extend(g.back(0));
            back.len() == 2
        });
        back.sort();
        let mut wanted = [(all[1].0, 1), (all[2].0, 1)];
        wanted.sort();
        assert_eq!(back, wanted, "each one once");
        assert_eq!([byte(&g, all[1].1), byte(&g, all[2].1)], [0; 2]);
        let (bytes, sent) = (file.to_vec(), pattern(3 * 512, 5));
        for (at, n) in [0, 1000, 1500].iter().zip(0..) {
            assert!(bytes[at * 512..][..512] == sent[n * 512..][..512], "{way:?} {at}");
        }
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
            g.set_config(32, &[u8::from(!cache)]);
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

#[test]
fn how_it_is_seen_in_the_bus() {
    let made = |options: &[(&str, &str)], n: usize| PCI[n].make(&Options(options.iter().map(|(n, v)| ((*n).into(), (*v).into())).collect())).map(|_| ()).map_err(|e| e.0.into_owned());
    assert_eq!(made(&[("disable-modern", "on"), ("disable-legacy", "on")], 0), Err("device cannot work as neither modern nor legacy mode is enabled".into()));
    assert!(made(&[("addr", "3"), ("link", "port"), ("vectors", "0"), ("page-per-vq", "on"), ("serial", "x")], 0).is_ok() && made(&[], 1).is_ok() && made(&[], 2).is_ok());
    // One without the old interface.
    let without = Options(vec![("disable-modern".into(), "on".into()), ("disable-legacy".into(), "off".into())]);
    assert!(<VirtioPci<crate::mem::Mem, 0> as oxhive_engine_pci::Function>::setup(&without).is_ok_and(|s| s.modern));
    assert!(<VirtioPci<crate::lent::Lent<{ crate::lent::FS }>, 0> as oxhive_engine_pci::Function>::setup(&without).is_err_and(|e| e.0.contains("modern-only")));
    let about = |link, old, modern| {
        let (seat, setup) = made_pci(Way::NewPci, Setup::default());
        let d = <VirtioPci<Blk, 0> as oxhive_engine_pci::Function>::new(crate::pci::Setup { old, modern, ..setup }).unwrap();
        let a = oxhive_engine_pci::Function::about(&d, &Seat { link, ..seat });
        (a.device, a.revision, a.subsystem, a.bars.iter().map(|b| (b.number, b.size)).collect::<Vec<_>>())
    };
    let old = |bars: &[(u8, u64)]| (0x1001, 0, Some((0x1af4, 2)), bars.to_vec());
    assert_eq!(about(Link::Root, None, true), old(&[(4, 0x4000), (0, 128), (1, 4096)]));
    assert_eq!(about(Link::Port, None, true), (0x1042, 1, None, vec![(4, 0x4000), (1, 4096)]));
    assert_eq!(about(Link::Root, None, false), old(&[(0, 128), (1, 4096)]));
    let mut g = guest(Way::NewPci);
    // Its capabilities, as they are found, with what each one is.
    let (mut at, mut found) = (g.seen(0x34) as u64 & 0xff, Vec::new());
    while at != 0 {
        let head = g.seen(at);
        found.push((at, head as u8, if head as u8 == 9 { (head >> 24) as u8 } else { 0 }));
        at = u64::from(head >> 8 & 0xff);
    }
    assert_eq!(found, [(0x98, 0x11, 0), (0x84, 9, 5), (0x70, 9, 2), (0x60, 9, 4), (0x50, 9, 3), (0x40, 9, 1)]);
}

#[test]
fn a_firmware_goes_through_the_window() {
    let mut g = guest(Way::NewPci);
    let through = |g: &mut Guest, offset: u32, len: u32, write: Option<u32>| {
        g.set_seen(0x88, 4);
        g.set_seen(0x8c, offset);
        g.set_seen(0x90, len);
        match write {
            Some(value) => {
                g.door.write(Bus::ROOT.config(), u64::from(SEAT.devfn) << 12 | 0x94, &value.to_le_bytes()[..len as usize]);
                0
            }
            None => g.seen(0x94) & (u32::MAX >> (32 - 8 * len)),
        }
    };
    assert_eq!(through(&mut g, 0x2000, 4, None), SIZE as u32 / 512);
    through(&mut g, 0x14, 1, Some(3));
    assert_eq!((g.read(0x70), through(&mut g, 0x14, 1, None)), (3, 3));
    // Nothing of these is there.
    for (offset, len) in [(0x4000, 4), (u32::MAX, 1), (0, 3), (0, 0)] {
        g.set_seen(0x8c, offset);
        g.set_seen(0x90, len);
        g.set_seen(0x94, 0xffff_ffff);
        g.seen(0x94);
    }
    assert_eq!(g.read(0x70), 3);
}

#[test]
fn it_tells_by_messages() {
    for way in [Way::OldPci, Way::NewPci] {
        let mut g = guest(way);
        let sent = Arc::new(Mutex::new(Vec::new()));
        let to = sent.clone();
        g.machine.set_signals(Arc::new(move |at, data| to.lock().unwrap().push((at, data))));
        g.start(0);
        for n in 0..2u32 {
            for (at, value) in [(0, 0xfee0_0000), (4, 0), (8, 0x40 + n), (12, 0)] {
                g.door.write(Bus::ROOT.memory(), MESSAGES + u64::from(n) * 16 + at, &u32::to_le_bytes(value));
            }
        }
        let flags = g.seen(0x98);
        g.set_seen(0x98, flags | 1 << 31);
        // In the old interface the numbers of the messages are before the configuration, that goes after them.
        let (space, config, queue) = if way.old() { (oxhive_engine_base::Space::PORTS, 0xc014, 0xc016) } else { (Bus::ROOT.memory(), crate::testing::AT + 0x10, crate::testing::AT + 0x1a) };
        g.write(0x30, 0);
        for (at, n, reads) in [(config, 0u16, 0u16), (queue, 7, 0xffff), (queue, 1, 1)] {
            g.door.write(space, at, &n.to_le_bytes());
            let mut b = [0; 2];
            g.door.read(space, at, &mut b);
            assert_eq!(u16::from_le_bytes(b), reads, "{way:?}");
        }
        if way.old() {
            assert_eq!(g.config(4, 4), (SIZE as u32 / 512).to_le_bytes());
        }
        ask(&mut g, 0, 0, 0, &[(BUFFERS + 0x200000, 512, true)], false);
        g.ring(0);
        assert_eq!(g.back(0).len(), 1);
        assert_eq!(*sent.lock().unwrap(), [(0xfee0_0000, 0x41)], "{way:?}");
        g.changed(2 * SIZE);
        assert_eq!(sent.lock().unwrap()[1..], [(0xfee0_0000, 0x40)], "{way:?}");
        assert_eq!(g.slot.holds().0.first(), Some(&false), "its pin is not seen");
    }
}

#[test]
fn without_the_bus_it_stops_and_goes_on() {
    for way in [Way::OldPci, Way::NewPci, Way::PackedPci] {
        let mut g = guest(way);
        g.start(0);
        let data = BUFFERS + 0x200000;
        g.set_seen(4, 3);
        let (id, _) = ask(&mut g, 0, 0, 0, &[(data, 512, true)], false);
        g.ring(0);
        assert_eq!((g.back(0).len(), g.read(0x70) & 4), (0, 0), "{way:?}");
        g.set_seen(4, 7);
        assert_eq!((g.back(0), g.read(0x70) & 0x44), (vec![(id, 513)], 4), "{way:?}");
        // The drive answers while it may not write: that one is lost, and nothing breaks.
        g.end.drive.lock().unwrap().slow = true;
        ask(&mut g, 0, 0, 0, &[(data, 512, true)], false);
        g.ring(0);
        g.set_seen(4, 3);
        g.answer(0);
        g.set_seen(4, 7);
        assert_eq!((g.back(0).len(), g.read(0x70) & 0x44), (0, 4), "{way:?}");
    }
}
