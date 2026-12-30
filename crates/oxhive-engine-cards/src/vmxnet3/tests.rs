// Own
use super::*;
use crate::bench::{BAR, BARS, Bench, packet, tcp};
use oxhive_engine_pci::Bus;

const MAC: [u8; 6] = [2, 0, 0, 0, 0, 1];
/// Where things are in the memory. Each ring has 8 places, and is 0x100 after the one before.
const SHARED_AT: u64 = 0x1000;
const TABLE: u64 = 0x1800;
const RINGS: u64 = 0x3000;
const DATA: u64 = 0x1_0000;
const SEND: u64 = RINGS;
const SENT: u64 = RINGS + 0x100;
const FIRSTS: u64 = RINGS + 0x200;
const RESTS: u64 = RINGS + 0x300;
const CAME: u64 = RINGS + 0x400;

fn seat(link: Link) -> Seat {
    Seat { link, ..Seat::new(Bus::ROOT, 3, 0) }
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pci<Vmxnet3>>(&(seat(Link::Port), MAC));
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Pci<Vmxnet3>>(&(seat(Link::Pci), MAC), &[include_str!("states/1.hex")]);
}

fn set(b: &mut Bench, at: u32, v: u32) {
    b.set(BAR as u32 + at, v);
}
fn order(b: &mut Bench, v: u32) -> u32 {
    set(b, 0x20, v);
    b.get(BAR as u32 + 0x20)
}
fn put(b: &Bench, at: u64, v: u64, len: usize) {
    b.put(at, &v.to_le_bytes()[..len]);
}
/// One queue of each way, whose interrupts are 1 and 2, and that of the events 0.
fn shares(b: &mut Bench, modes: u32, features: u32) {
    for (at, v, len) in [(0, MAGIC.into(), 4), (12, 1 << 2, 4), (24, features.into(), 8), (40, TABLE, 8), (56, 1500, 4), (62, 0x0101, 2), (80, 1, 1), (82, 0, 1), (120, modes.into(), 4)] {
        put(b, SHARED_AT + at, v, len);
    }
    for (at, v, len) in [(16, SEND, 8), (32, SENT, 8), (56, 8, 4), (64, 8, 4), (72, 1, 1)] {
        put(b, TABLE + at, v, len);
    }
    for (at, v, len) in [(16, FIRSTS, 8), (24, RESTS, 8), (32, CAME, 8), (56, 8, 4), (60, 8, 4), (64, 8, 4), (72, 2, 1)] {
        put(b, TABLE + 256 + at, v, len);
    }
    // 256 bytes for the first piece, and as many for each of the rest.
    for n in 0..8 {
        gives(b, FIRSTS, n, false, true);
        gives(b, RESTS, n, true, true);
    }
    set(b, 0x10, SHARED_AT as u32);
    set(b, 0x18, 0);
}
fn gives(b: &Bench, ring: u64, n: u64, rest: bool, turn: bool) {
    let to = DATA + (ring - FIRSTS) * 0x20 + n * 0x100;
    b.put(ring + n * 16, &[&to.to_le_bytes()[..], &(256 | u32::from(rest) << 14 | u32::from(turn) << 31).to_le_bytes(), &[0; 4]].concat());
}
fn bench() -> Bench {
    let mut b = Bench::new(Made::of::<Pci<Vmxnet3>>((seat(Link::Pci), MAC)).unwrap(), &[0, 1, 2]);
    for n in 0..25 {
        for (at, v) in [(0, 0xfee0_0000u32), (4, 0), (8, n), (12, 0)] {
            b.door.write(Space::MEMORY, BARS + 2 * BAR + u64::from(n * 16 + at), &v.to_le_bytes());
        }
    }
    b.configure(0x9c, 0x8000_0000);
    b
}
fn active(modes: u32, features: u32) -> Bench {
    let mut b = bench();
    shares(&mut b, modes, features);
    assert_eq!(order(&mut b, ACTIVATE), 0);
    for n in 0..3 {
        b.set(n * 8, 0);
    }
    b
}
fn sends(b: &mut Bench, first: u64, all: &[(u64, u32, u32)]) {
    for (n, (at, second, third)) in all.iter().enumerate() {
        b.put(SEND + (first + n as u64) * 16, &[&at.to_le_bytes()[..], &(second | 1 << 14).to_le_bytes(), &third.to_le_bytes()].concat());
    }
    b.set(0x600, 0);
}
fn came(b: &Bench, n: u64) -> [u32; 4] {
    [0, 4, 8, 12].map(|at| b.long(CAME + 16 * n + at))
}
const LAST: u32 = 1 << 12;

#[test]
fn its_registers() {
    let mut b = bench();
    assert_eq!([0, 8, 0x28, 0x30].map(|at| b.get(BAR as u32 + at)), [1, 1, 2, 0x0100]);
    assert_eq!([0xf00d_0002, 0xf00d_0003, 0xf00d_0004, 0xf00d_0005, 0xf00d_0006, 0xf00d_0008, 0xf00d_0009, 5].map(|o| order(&mut b, o)), [0x03e8_0001, 2, 0x0100, 0x07b0, 1, 0, 1, 0]);
    assert_eq!(order(&mut b, ACTIVATE), 1, "there is nothing shared");
    // What cannot be.
    for (at, good, bad, len) in [(0, MAGIC.into(), 5, 4), (56, 1500, 59, 4), (56, 1500, 9001, 4), (62, 1, 9, 1), (63, 1, 0, 1), (82, 0, 25, 1)] {
        shares(&mut b, 0, 0);
        put(&b, SHARED_AT + at, bad, len);
        assert_eq!(order(&mut b, ACTIVATE), 1, "{at}: {bad}");
        put(&b, SHARED_AT + at, good, len);
    }
    // A cable that went away before there was where to say it, and an address that the guest wrote.
    b.link(false);
    set(&mut b, 0x28, 0x0403_0202);
    b.set(0, 0);
    assert_eq!((order(&mut b, ACTIVATE), b.long(SHARED_AT + EVENTS_AT), b.messages()), (0, LINK, vec![0]));
    assert_eq!((b.get(0), b.get(BAR as u32 + 0x28), b.long(TABLE + 4)), (1, 0x0403_0202, 1));
    assert_eq!(order(&mut b, ACTIVATE), 1, "it is so already");
    set(&mut b, 0x40, LINK);
    assert_eq!((b.long(SHARED_AT + EVENTS_AT), order(&mut b, 0xf00d_0002)), (0, 0x03e8_0000));
    order(&mut b, RESET);
    assert_eq!(b.get(BAR as u32 + 0x28), 0x0403_0202, "the address of the guest stays");
}

#[test]
fn packets_that_go() {
    let mut b = active(0, 0);
    let p = packet([0xff; 6], 100);
    b.put(DATA, &p);
    // One in two pieces, one with a tag, one that is of no kind, and one that is not there.
    sends(&mut b, 0, &[(DATA, 40, 0), (DATA + 40, 60, LAST), (DATA, 100, LAST | 1 << 15 | 5 << 16), (DATA, 100, LAST | 1 << 10), (1 << 40, 100, LAST), (DATA, 50, 0)]);
    assert_eq!(b.sent().unwrap().bytes[..], p[..]);
    assert_eq!(b.sent().unwrap().bytes[..], [&p[..12], &[0x81, 0, 0, 5], &p[12..]].concat());
    assert!(b.sent().is_none());
    assert_eq!([0, 1, 2, 3, 4].map(|n| (b.long(SENT + n * 16), b.long(SENT + n * 16 + 12) >> 31)), [(1, 1), (2, 1), (3, 1), (4, 1), (0, 0)]);
    // It masked itself with the first one, and says it once more when it can.
    assert_eq!(b.messages(), [1]);
    b.set(8, 0);
    assert_eq!((b.messages(), b.get(8)), (vec![1], 1));
    order(&mut b, COUNTS);
    assert_eq!([TO_ALL, TO_ALL + 1, BAD].map(|n| b.long(TABLE + 88 + 8 * n as u64)), [2, 204, 2]);
    // The end of the last one, around the ring.
    sends(&mut b, 6, &[(DATA + 50, 50, LAST)]);
    assert_eq!(b.sent().unwrap().bytes[..], p[..]);
    b.put(SEND + 7 * 16, &[&DATA.to_le_bytes()[..], &(60u32 | 1 << 14).to_le_bytes(), &[0; 4]].concat());
    b.put(SEND, &[&(DATA + 60).to_le_bytes()[..], &40u32.to_le_bytes(), &LAST.to_le_bytes()].concat());
    b.set(0x600, 0);
    assert_eq!(b.sent().unwrap().bytes[..], p[..]);
    assert_eq!(b.long(SENT + 6 * 16), 0);
}

#[test]
fn sums_and_pieces() {
    let mut b = active(0, 0);
    let p = tcp([2, 0, 0, 0, 0, 5], [1, 2], 3000);
    b.put(DATA, &p);
    let len = p.len() as u32;
    sends(&mut b, 0, &[(DATA, len | 1448 << 18, LAST | 3 << 10 | 54), (DATA, 200 | 50 << 18, LAST | 2 << 10 | 34), (DATA, 200 | 199 << 18, LAST | 2 << 10 | 34), (DATA, 200 | 10 << 18, LAST | 2 << 10 | 34)]);
    let cut = b.sent().unwrap();
    assert_eq!(cut.work.cut.map(|c| (c.kind, c.head, c.size)), Some((Cutting::Tcp4, 54, 1448)));
    assert_eq!(b.sent().unwrap().work, Work { sum: Some((34, 16)), ..Work::default() });
    assert!(b.sent().is_none(), "their sums have no place");
    order(&mut b, COUNTS);
    assert_eq!([CUT, CUT + 1, SINGLE, BAD].map(|n| b.long(TABLE + 88 + 8 * n as u64)), [1, len, 1, 2]);
}

#[test]
fn packets_that_come() {
    let mut b = active(OWN | BROADCAST, SUMS);
    let p = tcp(MAC, [1, 2], 500);
    let mut bad = p.clone();
    bad[100] ^= 1;
    assert!(b.come(&[p.clone(), packet([2, 0, 0, 0, 0, 7], 60), packet([0xff; 6], 60), bad]));
    let known = 1 << 31 | 1 << 23 | 1 << 21 | 1 << 19 | 1 << 18;
    assert_eq!([0, 1, 2].map(|n| came(&b, n)), [[1 << 15, 0, 256, 1 << 31], [1 << 16, 0, 256, 1 << 31], [1 << 14 | 1 << 16 | 1, 0, 42, known | 1 << 16]]);
    assert_eq!((came(&b, 3), came(&b, 6)[3]), ([1 | 3 << 14 | 1 << 30, 0, 60, 1 << 31], known));
    assert_eq!([b.take(DATA, 256), b.take(DATA + 0x2000, 256), b.take(DATA + 0x2100, 42)].concat(), p);
    assert_eq!(b.messages(), [2]);
    // Five places are left of the first ones: the sixth packet waits, and those after it.
    let all: Vec<_> = (0..7).map(|n| packet(MAC, 60 + n)).collect();
    assert!(b.come(&all));
    assert!(!b.come(&all));
    assert_eq!((came(&b, 7)[2], came(&b, 3)[2], came(&b, 4)[2]), (60, 64, 256), "around its ring");
    assert_eq!((came(&b, 0)[3] >> 31, b.take(TABLE + 256, 1)), (0, vec![1]), "and it asks to be told");
    gives(&b, FIRSTS, 0, false, false);
    gives(&b, FIRSTS, 1, false, false);
    b.set(0x800, 1);
    assert_eq!((came(&b, 4)[2], came(&b, 5)[2], b.take(TABLE + 256, 1)), (65, 66, vec![0]));
    order(&mut b, COUNTS);
    assert_eq!([SINGLE, TO_ALL, NO_ROOM, LOST].map(|n| b.long(TABLE + 256 + 88 + 8 * n as u64)), [9, 1, 1, 0]);
}

#[test]
fn which_packets_are_for_it() {
    let mut b = active(0, TAKES_TAGS);
    let group = [1, 0, 0x5e, 0, 0, 9];
    let mut tagged = packet(MAC, 80);
    tagged.splice(12..12, [0x81, 0, 0x20, 5]);
    let mut n = 0;
    let mut comes = |b: &mut Bench, p: &[u8], modes: u32| {
        put(b, SHARED_AT + 120, modes.into(), 4);
        order(b, MODES);
        assert!(b.come(&[p.to_vec()]));
        let is = came(b, n)[3] >> 31 == 1;
        n += u64::from(is);
        is
    };
    assert!(!comes(&mut b, &packet(MAC, 60), LISTED | BROADCAST) && !comes(&mut b, &packet(group, 60), OWN | LISTED));
    assert!(comes(&mut b, &packet(MAC, 60), OWN) && comes(&mut b, &packet(group, 60), ALL_GROUPS) && comes(&mut b, &packet([2; 6], 60), EVERYTHING));
    b.put(0x2800, &group);
    put(&b, SHARED_AT + 124, 6, 2);
    put(&b, SHARED_AT + 128, 0x2800, 8);
    order(&mut b, GROUPS);
    assert!(comes(&mut b, &packet(group, 60), LISTED));
    assert!(!comes(&mut b, &tagged, OWN));
    put(&b, SHARED_AT + 136, 1 << 5, 4);
    order(&mut b, VLANS);
    assert!(comes(&mut b, &tagged, OWN));
    assert_eq!((came(&b, 4)[2], b.take(DATA + 0x400, 80)), (80 | 1 << 15 | 0x2005 << 16, packet(MAC, 80)));
}

#[test]
fn the_pin() {
    let mut b = bench();
    b.configure(0x9c, 0);
    shares(&mut b, OWN, 0);
    for at in [TABLE + 72, TABLE + 256 + 72] {
        put(&b, at, 0, 1);
    }
    assert_eq!(order(&mut b, ACTIVATE), 0);
    assert!(b.come(&[packet(MAC, 60)]) && !b.pin());
    b.set(0, 0);
    assert!(b.pin());
    assert_eq!([0, 1].map(|_| b.get(BAR as u32 + 0x38)), [1, 0]);
    assert!(!b.pin());
}

/// Rings of no size, out of the memory, whose packets have no end, and one that is all of the card.
#[test]
fn a_guest_that_does_harm() {
    let mut b = active(EVERYTHING, SUMS | TAKES_TAGS);
    sends(&mut b, 0, &[(DATA, 0, 0); 8]);
    assert!(b.sent().is_none());
    assert!(b.come(&[packet(MAC, 9000), packet(MAC, 60)]));
    assert_eq!(came(&b, 0)[2], 60, "the one that never fits is lost");
    for (at, v) in [(TABLE + 56, 0), (TABLE + 64, 0), (TABLE + 16, u64::MAX - 3), (TABLE + 256 + 16, u64::MAX - 3), (TABLE + 256 + 56, 0), (TABLE + 256 + 64, 0xffff_ffff), (SHARED_AT + 40, u64::MAX)] {
        order(&mut b, RESET);
        put(&b, at, v, if at % 256 == 16 || at == SHARED_AT + 40 { 8 } else { 4 });
        order(&mut b, ACTIVATE);
        b.set(0x600, 0);
        b.come(&[packet(MAC, 60)]);
        b.wait(LOOKS);
    }
}
