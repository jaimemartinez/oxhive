// Own
use super::*;
use crate::pci::VirtioPci;
use crate::testing::{Busy, Drive, Guest, MMIO, WAYS, Way, made, made_pci};
use oxhive_engine_base::trial;
use oxhive_engine_pci::Pci;

const MINE: [u8; 6] = [0x52, 0x54, 0, 0x12, 0x34, 0x56];
const HERS: [u8; 6] = [0x52, 0x54, 0, 1, 2, 3];

fn several(pairs: u16) -> Setup {
    let mut setup = Setup { pairs, ..Setup::default() };
    setup.features |= feature::PAIRS;
    setup
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pci<VirtioPci<Net, 1>>>(&made_pci(Way::NewPci, several(2)));
    for way in MMIO {
        trial::laws::<Mmio<Net>>(&made::<Net>(way, several(3)));
        trial::laws::<Busy<Net>>(&(way, Setup::default()));
    }
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Mmio<Net>>(&made::<Net>(Way::New, Setup::default()), &[include_str!("states/1.hex")]);
}

/// A packet to somebody: its bytes after the addresses count up.
fn to(whom: [u8; 6], len: usize) -> Vec<u8> {
    let mut b = whom.to_vec();
    b.extend(HERS);
    b.extend([8, 0]);
    b.extend((0..len - 14).map(|n| (n % 251) as u8));
    b
}
fn packet(bytes: &[u8]) -> Packet {
    Packet { bytes: bytes.into(), work: Rest::default() }
}
/// The packets come by that pair, if it hears.
fn heard(g: &mut Guest, pair: u8, packets: &[Packet]) {
    let token = {
        let mut d = g.end.drive.lock().unwrap();
        let n = d.hears.iter().position(|h| h.1 == pair).expect("it hears");
        d.hears.remove(n).0
    };
    g.tell(token, Answer::Packets(packets.into()));
}
fn hears(g: &Guest) -> Vec<u8> {
    let mut all: Vec<u8> = g.end.drive.lock().unwrap().hears.iter().map(|h| h.1).collect();
    all.sort();
    all
}
fn read(g: &Guest, at: u64, len: usize) -> Vec<u8> {
    let mut b = vec![0; len];
    g.memory.read(at, &mut b).unwrap();
    b
}
/// What it was asked to send: by which pair, the bytes and their work.
fn sent(g: &Guest) -> Vec<(u8, Vec<u8>, Rest)> {
    let asked = std::mem::take(&mut g.end.drive.lock().unwrap().asked);
    let one = |what: Request| {
        let Request::Of { drive, what } = what else { panic!("{what:?}") };
        let Request::Transmit { bytes, work } = *what else { panic!("{what:?}") };
        let bytes = match bytes {
            Frame::Own(b) => b.to_vec(),
            Frame::Guest(pieces) => pieces.iter().flat_map(|(at, len)| read(g, *at, *len as usize)).collect(),
        };
        (drive, bytes, work)
    };
    asked.into_iter().map(one).collect()
}
/// How long the header is in this way.
fn head(way: Way, without: u64) -> usize {
    if way.old() && without & feature::MERGES != 0 { 10 } else { 12 }
}
/// An order, and whether it was done.
fn order(g: &mut Guest, queue: usize, class: u8, order: u8, data: &[u8]) -> bool {
    let at = g.room(data.len() + 3);
    g.memory.write(at, &[class, order]).unwrap();
    g.memory.write(at + 2, data).unwrap();
    let end = at + 2 + data.len() as u64;
    g.memory.write(end, &[7]).unwrap();
    let mut pieces = vec![(at, 2, false)];
    if !data.is_empty() {
        pieces.push((at + 2, data.len() as u32, false));
    }
    pieces.push((end, 1, true));
    let id = g.put(queue, &pieces, false);
    g.ring(queue);
    assert_eq!(g.back(queue), [(id, 1)]);
    match read(g, end, 1)[0] {
        0 => true,
        1 => false,
        n => panic!("it answers {n}"),
    }
}

#[test]
fn it_sends_what_it_is_given() {
    for way in WAYS {
        for without in [0, feature::MERGES] {
            let mut g = Guest::new::<Net>(way, Setup::default(), Drive { slow: true, ..Drive::default() });
            g.start(without);
            let n = head(way, without);
            let bytes = to(HERS, 900);
            let at = g.room(1000);
            g.memory.write(at + n as u64, &bytes).unwrap();
            // Its header goes with the rest, or apart.
            let one = g.put(1, &[(at, (n + 900) as u32, false)], false);
            let h = g.room(n);
            g.memory.write(h, &[1, 0x81, 54, 0, 0x64, 5, 34, 0, 16, 0]).unwrap();
            let two = g.put(1, &[(h, n as u32, false), (at + n as u64, 400, false), (at + n as u64 + 400, 500, false)], true);
            let odd = g.room(n);
            g.memory.write(odd, &[0, 2]).unwrap();
            let bad = g.put(1, &[(odd, n as u32, false), (at, 60, false)], false);
            g.ring(1);
            let work = Rest { sum: Some((34, 16)), cut: Some(Cut { kind: Cutting::Tcp4, ecn: true, head: 54, size: 0x564 }), good: false };
            assert_eq!(sent(&g), [(0, bytes.clone(), Rest::default()), (0, bytes, work)], "{way:?}");
            assert_eq!(g.back(1), [(bad, 0)], "of a kind that there is not: it is lost");
            g.answer(1);
            g.answer(0);
            assert_eq!(g.back(1), [(two, 0), (one, 0)]);
        }
    }
}

#[test]
fn while_it_sends_nobody_has_to_ring() {
    for way in WAYS {
        let mut g = Guest::new::<Net>(way, Setup::default(), Drive { slow: true, ..Drive::default() });
        g.start(0);
        let put = |g: &mut Guest, len: usize| {
            let at = g.room(len + 12);
            g.memory.write(at + 12, &to(HERS, len)).unwrap();
            g.put(1, &[(at, len as u32 + 12, false)], false)
        };
        let long = |g: &Guest| sent(g).iter().map(|s| s.1.len()).collect::<Vec<_>>();
        assert!(g.listens(1), "{way:?}");
        let one = put(&mut g, 100);
        g.ring(1);
        assert_eq!(long(&g), [100]);
        // Two that come without a word: with the first answer both are found.
        assert!(!g.listens(1), "{way:?}: it would be told in vain");
        let two = put(&mut g, 200);
        let three = put(&mut g, 300);
        assert!(long(&g).is_empty());
        g.answer(0);
        assert_eq!(long(&g), [200, 300]);
        assert!(!g.listens(1));
        g.answer(0);
        assert!(!g.listens(1), "one is still on its way");
        g.answer(0);
        assert_eq!(g.back(1), [(one, 0), (two, 0), (three, 0)]);
        // With nothing on its way it has to be told again, and also after one that goes nowhere.
        assert!(g.listens(1), "{way:?}");
        let odd = g.room(12);
        g.memory.write(odd, &[0, 2]).unwrap();
        let bad = g.put(1, &[(odd, 12, false), (odd, 60, false)], false);
        g.ring(1);
        assert_eq!(g.back(1), [(bad, 0)]);
        assert!(g.listens(1), "{way:?}");
        put(&mut g, 400);
        g.ring(1);
        assert_eq!(long(&g), [400]);
    }
}

#[test]
fn one_without_its_header_stops_it() {
    for pieces in [vec![(0x100000, 5, false)], vec![(0x100000, 12, false)], vec![(0x100000, 60, true)]] {
        let mut g = Guest::new::<Net>(Way::New, Setup::default(), Drive::default());
        g.start(0);
        g.put(1, &pieces, false);
        g.ring(1);
        assert_eq!(g.read(0x70) & 0x40, 0x40, "{pieces:?}");
        assert!(sent(&g).is_empty());
    }
}

#[test]
fn it_gives_what_it_hears() {
    for way in WAYS {
        let mut g = Guest::new::<Net>(way, Setup::default(), Drive::default());
        g.start(0);
        assert_eq!(hears(&g), [0], "{way:?}");
        let bytes = to(MINE, 1500);
        // Nowhere to put it yet, and then too little.
        heard(&mut g, 0, &[packet(&bytes), packet(&to(MINE, 60))]);
        assert!(hears(&g).is_empty(), "nothing more until those are given");
        let at = g.room(4096);
        let a = g.put(0, &[(at, 512, true)], false);
        let b = g.put(0, &[(at + 512, 100, true), (at + 612, 412, true)], true);
        g.ring(0);
        assert!(g.back(0).is_empty(), "{way:?}");
        let c = g.put(0, &[(at + 1024, 1024, true)], false);
        g.ring(0);
        assert_eq!(g.back(0), [(a, 512), (b, 512), (c, 488)], "{way:?}");
        assert_eq!(read(&g, at, 12), [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3, 0]);
        assert!(read(&g, at + 12, 1500) == bytes, "{way:?}");
        assert_eq!(g.interrupted() & 1, 1);
        let d = g.put(0, &[(at + 2048, 12, true), (at + 2060, 1000, true)], false);
        g.ring(0);
        assert_eq!(g.back(0), [(d, 72)]);
        assert_eq!(read(&g, at + 2058, 2), [1, 0]);
        assert_eq!(hears(&g), [0]);
    }
}

#[test]
fn without_merging_one_that_does_not_fit_is_lost() {
    for way in WAYS {
        let mut g = Guest::new::<Net>(way, Setup::default(), Drive::default());
        g.start(feature::MERGES);
        let n = head(way, feature::MERGES);
        let at = g.room(1024);
        let a = g.put(0, &[(at, 1000, true)], false);
        g.ring(0);
        heard(&mut g, 0, &[packet(&to(MINE, 1200)), packet(&to(MINE, 988))]);
        assert_eq!(g.back(0), [(a, (988 + n) as u32)], "{way:?}");
        assert!(read(&g, at + n as u64, 988) == to(MINE, 988));
        assert_eq!(hears(&g), [0]);
    }
}

#[test]
fn work_is_left_only_to_who_takes_it() {
    let sums = Packet { bytes: to(MINE, 100).into(), work: Rest { sum: Some((34, 16)), ..Rest::default() } };
    let good = Packet { bytes: to(MINE, 100).into(), work: Rest { good: true, ..Rest::default() } };
    let cut = Cut { kind: Cutting::Udp, ecn: false, head: 42, size: 1000 };
    let whole = Packet { bytes: to(MINE, 3000).into(), work: Rest { sum: Some((34, 6)), cut: Some(cut), good: false } };
    let all = [sums, good, whole];
    for (without, takes, heads) in [
        (0, (true, true), vec![vec![1, 0, 0, 0, 0, 0, 34, 0, 16, 0], vec![2, 0, 0, 0, 0, 0, 0, 0, 0, 0], vec![1, 5, 42, 0, 232, 3, 34, 0, 6, 0]]),
        (feature::GUEST_USO6, (true, false), vec![vec![1, 0, 0, 0, 0, 0, 34, 0, 16, 0], vec![2, 0, 0, 0, 0, 0, 0, 0, 0, 0]]),
        (OFFLOADS, (false, false), vec![vec![0; 10]]),
    ] {
        let mut g = Guest::new::<Net>(Way::New, Setup::default(), Drive::default());
        g.start(without);
        let asked = g.end.drive.lock().unwrap().hears[0].2;
        assert_eq!((asked.sum, asked.cut), takes);
        let at: Vec<u64> = (0..3).map(|_| g.room(4096)).collect();
        for at in &at {
            g.put(0, &[(*at, 4096, true)], false);
        }
        heard(&mut g, 0, &all);
        assert_eq!(g.back(0).len(), heads.len());
        for (at, head) in at.iter().zip(&heads) {
            assert_eq!(read(&g, *at, 10), *head);
        }
    }
}

#[test]
fn what_it_takes_can_change() {
    let mut g = Guest::new::<Net>(Way::New, Setup::default(), Drive::default());
    g.start(0);
    assert!(order(&mut g, 2, 5, 0, &[0; 8]));
    g.machine.step(g.machine.clock.now()).unwrap();
    let takes: Vec<_> = g.end.drive.lock().unwrap().hears.iter().map(|h| (h.2.sum, h.2.cut)).collect();
    assert_eq!(takes, [(false, false)]);
    assert!(order(&mut g, 2, 5, 0, &feature::GUEST_SUM.to_le_bytes()));
    assert!(!order(&mut g, 2, 5, 0, &feature::MAC.to_le_bytes()), "that is none of them");
    assert!(!order(&mut g, 2, 5, 0, &[0; 4]));
}

#[test]
fn only_what_is_for_it_passes() {
    let group = [1, 0, 0x5e, 0, 0, 1];
    let other = [2, 0, 0, 0, 0, 9];
    let vlan = |id: u8| {
        let mut b = to(MINE, 100);
        b[12..16].copy_from_slice(&[0x81, 0, 0x20, id]);
        b
    };
    let all = [to(MINE, 101), to(HERS, 102), to(group, 103), to([0xff; 6], 104), to(other, 105), vlan(5)].map(|b| packet(&b));
    let mut g = Guest::new::<Net>(Way::New, Setup::default(), Drive::default());
    g.start(0);
    let pass = |g: &mut Guest| -> Vec<u32> {
        for _ in 0..all.len() {
            let at = g.room(256);
            g.put(0, &[(at, 256, true)], false);
        }
        heard(g, 0, &all);
        let back = g.back(0);
        // The rest of the buffers stay for the next ones.
        back.into_iter().map(|(_, len)| len - 12).collect()
    };
    assert_eq!(pass(&mut g), [101, 102, 103, 104, 105, 100], "until it says otherwise, all");
    assert!(order(&mut g, 2, 0, 0, &[0]));
    assert_eq!(pass(&mut g), [101, 104]);
    assert!(order(&mut g, 2, 2, 0, &[5, 0]));
    assert_eq!(pass(&mut g), [101, 104, 100]);
    assert!(order(&mut g, 2, 2, 1, &[5, 0]));
    let mut table = vec![1, 0, 0, 0];
    table.extend(HERS);
    table.extend([1, 0, 0, 0]);
    table.extend(group);
    assert!(order(&mut g, 2, 1, 0, &table));
    assert_eq!(pass(&mut g), [101, 102, 103, 104]);
    assert!(!order(&mut g, 2, 1, 0, &table[..13]), "it says more than there is");
    assert!(order(&mut g, 2, 0, 5, &[1]));
    assert!(order(&mut g, 2, 0, 3, &[1]));
    assert_eq!(pass(&mut g), [101, 102]);
    assert!(order(&mut g, 2, 1, 1, &other));
    assert_eq!(pass(&mut g), [102, 105]);
    assert_eq!(g.config(0, 6), other);
    // More than it keeps: all of its kind pass.
    let mut many = vec![65, 0, 0, 0];
    many.extend([2; 6 * 65]);
    many.extend([0; 4]);
    assert!(order(&mut g, 2, 1, 0, &many));
    assert_eq!(pass(&mut g), [101, 102, 105]);
    assert!(!order(&mut g, 2, 9, 0, &[0]));
    assert!(!order(&mut g, 2, 0, 6, &[0]));
    assert!(!order(&mut g, 2, 0, 0, &[]));
}

#[test]
fn several_pairs() {
    for way in WAYS {
        let mut g = Guest::new::<Net>(way, several(3), Drive::default());
        g.start(0);
        assert_eq!(g.config(8, 2), [3, 0]);
        assert_eq!(hears(&g), [0], "{way:?}: one, until it asks for more");
        assert!(!order(&mut g, 6, 4, 0, &[0, 0]));
        assert!(!order(&mut g, 6, 4, 0, &[4, 0]));
        assert!(order(&mut g, 6, 4, 0, &[3, 0]));
        g.machine.step(g.machine.clock.now()).unwrap();
        assert_eq!(hears(&g), [0, 1, 2]);
        let at = g.room(512);
        let id = g.put(4, &[(at, 512, true)], false);
        heard(&mut g, 2, &[packet(&to(MINE, 70))]);
        assert_eq!(g.back(4), [(id, 82)]);
        let at = g.room(512);
        g.put(3, &[(at, 112, false)], false);
        g.ring(3);
        assert_eq!(sent(&g)[0].0, 1);
        assert!(order(&mut g, 6, 4, 0, &[1, 0]));
        assert_eq!(hears(&g), [0]);
        // A guest that knows only one has its orders in the third queue.
        g.start(feature::PAIRS);
        assert!(order(&mut g, 2, 0, 0, &[1]), "{way:?}");
    }
}

#[test]
fn its_cable_is_taken_out() {
    let mut g = Guest::new::<Net>(Way::New, Setup { speed: Some(10_000), full_duplex: Some(true), mtu: Some(9000), ..Setup::default() }, Drive::default());
    g.start(0);
    assert_eq!(g.config(0, 17), [0x52, 0x54, 0, 0x12, 0x34, 0x56, 1, 0, 1, 0, 0x28, 0x23, 0x10, 0x27, 0, 0, 1]);
    for up in [false, true] {
        let token = g.end.drive.lock().unwrap().link.take().expect("it waits for it");
        g.tell(token, Answer::Link(up));
        assert_eq!((g.interrupted(), g.config(6, 2)), (2, vec![u8::from(up), 0]));
    }
}

#[test]
fn it_goes_on_in_another_engine() {
    for way in WAYS {
        let mut g = Guest::new::<Net>(way, Setup::default(), Drive { slow: true, ..Drive::default() });
        g.start(0);
        let at = g.room(4096);
        let one = g.put(1, &[(at, 112, false)], false);
        g.ring(1);
        assert_eq!(sent(&g).len(), 1);
        heard(&mut g, 0, &[packet(&to(MINE, 80)), packet(&to(MINE, 90))]);
        let mut g = g.moved::<Net>(Setup::default());
        assert!(sent(&g).is_empty(), "{way:?}: it is not sent twice");
        assert_eq!(g.back(1), [(one, 0)]);
        let two = [g.put(0, &[(at + 1024, 256, true)], false), g.put(0, &[(at + 2048, 256, true)], false)];
        g.ring(0);
        assert_eq!(g.back(0), [(two[0], 92), (two[1], 102)], "{way:?}");
        assert_eq!(hears(&g), [0]);
        // It says where it is now, and asks the guest to do it too.
        g.interrupted();
        g.say(3, 1);
        let all = sent(&g);
        assert_eq!(all.len(), 1);
        assert_eq!((&all[0].1[..12], all[0].1.len()), (&[[0xff; 6], MINE].concat()[..], 60));
        assert_eq!((g.interrupted() & 2, g.config(6, 1)[0]), (2, 3));
        assert!(order(&mut g, 2, 3, 0, &[]));
        assert_eq!(g.config(6, 1), [1]);
        assert!(!order(&mut g, 2, 3, 0, &[]), "nobody asked");
    }
}

#[test]
fn it_begins_again_with_nothing_of_before() {
    let mut g = Guest::new::<Net>(Way::New, several(2), Drive::default());
    g.start(0);
    assert!(order(&mut g, 4, 4, 0, &[2, 0]));
    assert!(order(&mut g, 4, 1, 1, &HERS));
    heard(&mut g, 0, &[packet(&to(HERS, 80))]);
    g.write(0x70, 0);
    assert!(hears(&g).is_empty());
    assert_eq!(g.config(0, 6), MINE);
    g.start(0);
    assert_eq!(hears(&g), [0]);
    let at = g.room(256);
    g.put(0, &[(at, 256, true)], false);
    g.ring(0);
    assert!(g.back(0).is_empty());
}

#[test]
fn what_it_is_told_to_be() {
    let setup = |text: &str| Net::setup(&Options(text.split(',').map(|o| o.split_once('=').unwrap()).map(|(n, v)| (n.into(), v.into())).collect()));
    let s = setup("mac=52:54:00:aa:bb:cc,mq=on,queues=4,rx_queue_size=1024,gso=off,duplex=half").unwrap();
    assert_eq!((s.mac, s.pairs, s.receive, s.send, s.full_duplex), ([0x52, 0x54, 0, 0xaa, 0xbb, 0xcc], 4, 1024, 256, Some(false)));
    let net = Net::new(s).unwrap();
    assert_eq!(net.queues(), [1024, 256, 1024, 256, 1024, 256, 1024, 256, 64]);
    assert_eq!(net.offers(true) & (feature::TSO4 | feature::PAIRS), feature::PAIRS);
    let few = Net::new(setup("ctrl_vq=off,csum=off,guest_csum=off,mq=on").unwrap()).unwrap().offers(true);
    assert_eq!(few, feature::MAC | feature::MERGES | feature::STATUS);
    for bad in ["mac=52:54", "mac=52:54:00:12:34:5g", "mac=52:54:00:12:34:+5", "queues=0,mq=on", "queues=256", "rx_queue_size=300", "tx_queue_size=128", "duplex=both", "speed=4294967295"] {
        assert!(setup(bad).is_err(), "{bad}");
    }
}

/// Shorter than its first header, as those of a test: they are given as they come to who takes everything, and are for nobody else.
#[test]
fn a_short_one_comes_as_it_is() {
    for way in WAYS {
        let mut g = Guest::new::<Net>(way, Setup::default(), Drive::default());
        g.start(0);
        let head = head(way, 0) as u32;
        let at = g.room(256);
        let a = g.put(0, &[(at, 128, true)], false);
        let b = g.put(0, &[(at + 128, 128, true)], false);
        g.ring(0);
        heard(&mut g, 0, &[packet(b"TEST\0"), packet(&[]), packet(&[7])]);
        assert_eq!(g.back(0), [(a, head + 5), (b, head + 1)], "{way:?}");
        assert_eq!(read(&g, at + u64::from(head), 5), b"TEST\0");
        // Class 0, order 0: whether it takes everything.
        assert!(order(&mut g, 2, 0, 0, &[0]));
        let at = g.room(256);
        g.put(0, &[(at, 128, true)], false);
        g.ring(0);
        heard(&mut g, 0, &[packet(b"TEST\0"), packet(&[0xff; 13])]);
        assert!(g.back(0).is_empty(), "{way:?}");
    }
}

/// Rule 6: a packet that is joined in buffers of every size near its own. What is written is what there is, and each buffer says how much of it is its own.
#[test]
fn no_more_than_what_came() {
    for way in WAYS {
        let mut g = Guest::new::<Net>(way, Setup::default(), Drive::default());
        g.start(0);
        let at = g.room(8192);
        for len in [14usize, 15, 60, 61, 1500] {
            let bytes = to(MINE, len);
            for size in [13, 14, 25, 26, 27, 28, 72, 73, 74, 511, 1511, 1512, 1513].into_iter().filter(|s| len / s < 100) {
                g.memory.write(at, &[0xa5; 8192]).unwrap();
                let count = (len + 12).div_ceil(size);
                // Each one has a piece of 5 bytes and the rest, and a space behind.
                let step = size + 8;
                let ids: Vec<u16> = (0..count).map(|n| at + (n * step) as u64).map(|a| g.put(0, &[(a, 5, true), (a + 5, size as u32 - 5, true)], false)).collect();
                g.ring(0);
                heard(&mut g, 0, &[packet(&bytes)]);
                let what = format!("{way:?}, {len} bytes in buffers of {size}");
                let back = g.back(0);
                assert_eq!(back.iter().map(|b| b.0).collect::<Vec<_>>(), ids, "{what}");
                assert_eq!(back.iter().map(|b| b.1 as usize).sum::<usize>(), len + 12, "{what}");
                let mut whole = Vec::new();
                for (n, (_, had)) in back.iter().enumerate() {
                    let all = read(&g, at + (n * step) as u64, step);
                    whole.extend(&all[..*had as usize]);
                    assert!(all[*had as usize..].iter().all(|b| *b == 0xa5), "{what}: more in the buffer {n}");
                }
                assert!(whole[12..] == bytes && whole[10..12] == (count as u16).to_le_bytes(), "{what}");
            }
        }
    }
}

/// The packets come straight to the buffers that were lent: so many buffers for each one, and as long as it says.
fn poured(g: &mut Guest, packets: &[(&[u8], u16, u32)]) {
    let (token, pieces, counts) = {
        let mut d = g.end.drive.lock().unwrap();
        let one = d.lent.pop().expect("it lends");
        d.hears.retain(|h| h.0 != one.0);
        one
    };
    let (mut n, mut at) = (0, 0);
    let mut all = Vec::new();
    for (bytes, buffers, len) in packets {
        let to = (at + counts[n..].iter().take((*buffers).into()).map(|c| usize::from(*c)).sum::<usize>()).min(pieces.len());
        let mut there = pieces[at..to].to_vec();
        skip(&mut there, (HEAD + APART) as u64);
        scatter(&g.memory, &there, bytes.get(APART..).unwrap_or_default()).unwrap();
        let mut first = [0; APART];
        first.iter_mut().zip(*bytes).for_each(|(to, b)| *to = *b);
        all.push(Arrived { first, len: *len, buffers: *buffers, work: Rest::default() });
        (n, at) = ((n + usize::from(*buffers)).min(counts.len()), to);
    }
    g.tell(token, Answer::Went(all.into()));
}
fn lent(g: &Guest) -> Vec<(u64, u32)> {
    g.end.drive.lock().unwrap().lent.last().map(|l| l.1.to_vec()).unwrap_or_default()
}
/// It hears a first one, that came before there were any buffers, and from then on it lends them.
fn begun(way: Way, buffers: &[Vec<(u64, u32, bool)>]) -> (Guest, Vec<u16>) {
    let mut g = Guest::new::<Net>(way, Setup::default(), Drive::default());
    g.start(0);
    let at = g.room(128);
    let one = g.put(0, &[(at, 128, true)], false);
    let ids = buffers.iter().map(|b| g.put(0, b, b.len() > 1)).collect();
    g.ring(0);
    heard(&mut g, 0, &[packet(&to(MINE, 60))]);
    assert_eq!(g.back(0), [(one, 72)], "{way:?}");
    (g, ids)
}

#[test]
fn straight_to_the_buffers_that_it_lends() {
    for way in WAYS {
        let at = |n: u64| 0x200000 + n * 0x1000;
        // The first bytes of the second one are over its two pieces.
        let (mut g, ids) = begun(way, &[vec![(at(0), 512, true)], vec![(at(1), 20, true), (at(2), 492, true)], vec![(at(3), 512, true)], vec![(at(4), 512, true)], vec![(at(5), 512, true)]]);
        assert_eq!(lent(&g), [(at(0), 512), (at(1), 20), (at(2), 492), (at(3), 512), (at(4), 512), (at(5), 512)]);
        assert!(order(&mut g, 2, 0, 0, &[0]), "only what is for it");
        let (one, other, long) = (to(MINE, 100), to(HERS, 300), to(MINE, 800));
        g.interrupted();
        poured(&mut g, &[(&one[..], 1, 100), (&other[..], 1, 300), (&long[..], 2, 800)]);
        // The one in the middle is not for it: its buffer is not given back, and goes first in what is lent next.
        assert_eq!(g.back(0), [(ids[0], 112), (ids[2], 512), (ids[3], 300)], "{way:?}");
        assert_eq!(g.interrupted() & 1, 1);
        assert_eq!(lent(&g), [(at(1), 20), (at(2), 492), (at(5), 512)]);
        assert_eq!(read(&g, at(0), 12), [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0]);
        assert!(read(&g, at(0) + 12, 100) == one);
        assert_eq!(read(&g, at(3) + 10, 2), [2, 0]);
        assert!([read(&g, at(3) + 12, 500), read(&g, at(4), 300)].concat() == long);
        // Now over the two pieces.
        poured(&mut g, &[(&one[..], 1, 100)]);
        assert_eq!(g.back(0), [(ids[1], 112)]);
        assert!([read(&g, at(1) + 12, 8), read(&g, at(2), 92)].concat() == one, "{way:?}");
        // In another engine it asks for the same, and one that had to come here goes there too.
        let mut g = g.moved::<Net>(Setup::default());
        assert_eq!(lent(&g), [(at(5), 512)], "{way:?}");
        g.end.drive.lock().unwrap().lent.clear();
        heard(&mut g, 0, &[packet(&one)]);
        assert_eq!(g.back(0), [(ids[4], 112)]);
        assert!(lent(&g).is_empty());
        assert_eq!(hears(&g), [0]);
    }
}

#[test]
fn what_is_said_of_them_has_to_be_so() {
    let at = |n: u64| 0x200000 + n * 0x1000;
    let one = to(MINE, 100);
    let buffers = [vec![(at(0), 512, true)], vec![(at(1), 512, true)]];
    // More buffers than there are, than it needs, or none; longer than they are, or nothing; and one after one that cannot be.
    for (all, good) in [
        (vec![(&one[..], 3, 100)], 0),
        (vec![(&one[..], 2, 100)], 0),
        (vec![(&one[..], 0, 100)], 0),
        (vec![(&one[..], 1, 501)], 0),
        (vec![(&one[..], 2, u32::MAX)], 0),
        (vec![(&one[..], 1, 0)], 0),
        (vec![(&one[..], 1, 100), (&one[..], 2, 600)], 1),
        (vec![(&one[..], 1, 100), (&one[..], 1, 100), (&one[..], 1, 100)], 2),
        (vec![], 0),
    ] {
        let (mut g, ids) = begun(Way::New, &buffers);
        poured(&mut g, &all);
        assert_eq!(g.back(0), ids[..good].iter().map(|id| (*id, 112)).collect::<Vec<_>>(), "{all:?}");
        // The others are lent once more.
        assert_eq!(lent(&g), (good as u64..2).map(|n| (at(n), 512)).collect::<Vec<_>>());
        assert_eq!(hears(&g), [0]);
        assert_eq!(g.read(0x70) & 0x40, 0);
    }
}

#[test]
fn short_ones_straight() {
    let at = |n: u64| 0x200000 + n * 0x1000;
    let mut tagged = to(MINE, 17);
    tagged[12..16].copy_from_slice(&[0x81, 0, 0, 5]);
    let (mut g, ids) = begun(Way::New, &[vec![(at(0), 512, true)], vec![(at(1), 512, true)], vec![(at(2), 512, true)], vec![(at(3), 512, true)]]);
    // Whoever takes everything has them as they are; what is behind the end is not touched.
    g.memory.write(at(0), &[9; 40]).unwrap();
    poured(&mut g, &[(&tagged[..], 1, 17), (&tagged[..5], 1, 5)]);
    assert_eq!(g.back(0), [(ids[0], 29), (ids[1], 17)]);
    assert_eq!(read(&g, at(0) + 12, 18), [&tagged[..], &[9]].concat());
    // With filters: that tag is not wanted, then it is, and one without its first header is for nobody.
    assert!(order(&mut g, 2, 0, 0, &[0]));
    poured(&mut g, &[(&tagged[..], 1, 17), (&tagged[..13], 1, 13)]);
    assert!(g.back(0).is_empty());
    assert!(order(&mut g, 2, 2, 0, &[5, 0]));
    poured(&mut g, &[(&tagged[..], 1, 17)]);
    assert_eq!(g.back(0), [(ids[2], 29)]);
}

#[test]
fn nothing_is_lent_by_who_begins_again() {
    let at = |n: u64| 0x200000 + n * 0x1000;
    let (mut g, _) = begun(Way::New, &[vec![(at(0), 512, true)]]);
    assert_eq!(lent(&g).len(), 1);
    g.write(0x70, 0);
    assert!(lent(&g).is_empty() && hears(&g).is_empty());
    g.start(0);
    assert_eq!((lent(&g).len(), hears(&g)), (0, vec![0]));
}
