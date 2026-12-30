// Own
use super::*;
use crate::bench::{Bench, packet};
use oxhive_engine_pci::{Bus, Link};

const SEAT: Seat = Seat { link: Link::Pci, ..Seat::new(Bus::ROOT, 3, 0) };
const MAC: [u8; 6] = [2, 0, 0, 0, 0, 1];
const GOES: u64 = 0x1000;
const COMES: u64 = 0x2000;
const DATA: u64 = 0x4000;

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pci<Tulip>>(&(SEAT, MAC));
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Pci<Tulip>>(&(SEAT, MAC), &[include_str!("states/1.hex")]);
}

/// Its registers are in its second BAR.
fn bench() -> Bench {
    let mut b = Bench::new(Made::of::<Pci<Tulip>>((SEAT, MAC)).unwrap(), &[1]);
    b.configure(oxhive_engine_pci::regs::BARS + 4, crate::bench::BARS as u32);
    b
}
fn descriptor(b: &Bench, at: u64, all: [u32; 4]) {
    b.put(at, &all.map(u32::to_le_bytes).concat());
}
/// Four in a ring, with two buffers of so many bytes each.
fn receives(b: &mut Bench, size: u32, mode: u32) {
    for n in 0..4 {
        let to = DATA as u32 + n * 0x1000;
        descriptor(b, COMES + 16 * u64::from(n), [OURS, size | size << 11 | if n == 3 { END } else { 0 }, to, to + 0x800]);
    }
    b.set(3 * 8, COMES as u32);
    b.set(6 * 8, RECEIVES | mode);
}
fn sets_up(b: &mut Bench, how: u32, words: &[u16; 48]) {
    b.put(0x3000, &words.map(|w| u32::from(w).to_le_bytes()).concat());
    descriptor(b, GOES, [OURS, SETUP | how | 192, 0x3000, 0]);
    descriptor(b, GOES + 16, [0; 4]);
    b.set(4 * 8, GOES as u32);
    b.set(6 * 8, SENDS);
    assert_eq!(b.long(GOES), 0x7fff_ffff);
}
/// All sixteen are that address.
fn only(mac: [u8; 6]) -> [u16; 48] {
    std::array::from_fn(|n| u16::from_le_bytes([mac[n % 3 * 2], mac[n % 3 * 2 + 1]]))
}

#[test]
fn its_registers_and_its_words() {
    let mut b = bench();
    assert_eq!([0, 5, 6, 7, 8, 12, 15].map(|n| b.get(n * 8)), [0xfe00_0000, 0xf000_0000, 0x3200_0040, 0xf3fe_0000, 0xe000_0000, 0x5000, 0x8ff0_0000]);
    b.set(4, 5);
    b.set(8 * 8, 5);
    assert_eq!((b.get(4), b.get(8 * 8)), (0, 0xe000_0000));
    let words = words(&MAC);
    assert_eq!(words[..2], [0x103c, 0x104f]);
    assert_eq!(words[10..13], [2, 0, 0x0100]);
    let wires = |b: &mut Bench, v: u32| {
        b.set(9 * 8, 1 << 11 | v);
        b.get(9 * 8) >> 3 & 1
    };
    for at in [0u32, 8, 10, 63] {
        let order = 0b110 << 6 | at;
        for n in (0..9).rev() {
            let bit = (order >> n & 1) << 2;
            wires(&mut b, 1 | bit);
            wires(&mut b, 3 | bit);
        }
        let word = (0..16).fold(0, |w, _| {
            wires(&mut b, 1);
            w << 1 | wires(&mut b, 3)
        });
        assert_eq!(word, words[at as usize].into());
        wires(&mut b, 0);
    }
}

#[test]
fn packets_that_go() {
    let mut b = bench();
    let p = packet([0xff; 6], 100);
    b.put(DATA, &p);
    b.set(7 * 8, SENT | NORMAL);
    let at = DATA as u32;
    // In two halves of one, then chained to another place in two of them, and back to the base.
    descriptor(&b, GOES, [OURS, FIRST | LAST | 40 | 60 << 11, at, at + 40]);
    descriptor(&b, GOES + 16, [OURS, FIRST | CHAINED | 30 | 99 << 11, at, GOES as u32 + 0x100]);
    descriptor(&b, GOES + 0x100, [OURS, LAST | TELL | END | 70, at + 30, 0]);
    b.set(4 * 8, GOES as u32);
    b.set(6 * 8, SENDS);
    assert!(!b.pin());
    assert_eq!(b.sent().unwrap().bytes[..], p[..]);
    assert_eq!(b.sent().unwrap().bytes[..], p[..]);
    assert!(b.sent().is_none() && b.pin());
    assert_eq!([0, 16, 0x100].map(|n| b.long(GOES + n)), [0; 3]);
    assert_eq!(b.get(5 * 8), 0xf000_0000 & !(7 << 20) | SUSPENDED | SENT | NONE_TO_SEND | NORMAL);
    b.set(5 * 8, SENT | NONE_TO_SEND | NORMAL);
    assert!(!b.pin());
    // Too long: it is given back with an error, and the next one goes.
    descriptor(&b, GOES, [OURS, 2047 | 2047 << 11, at, at]);
    descriptor(&b, GOES + 16, [OURS, FIRST | LAST | 100, at, 0]);
    b.set(8, 0);
    assert_eq!((b.long(GOES), b.sent().unwrap().bytes.len()), (0x8002, 100));
}

#[test]
fn a_long_list() {
    let mut b = bench();
    b.put(DATA, &packet([0xff; 6], 100));
    for n in 0..200 {
        // None has bytes but the last one.
        descriptor(&b, GOES + 16 * n, [OURS, if n == 199 { FIRST | LAST | 100 } else { 0 }, DATA as u32, 0]);
    }
    descriptor(&b, GOES + 16 * 200, [0; 4]);
    b.set(4 * 8, GOES as u32);
    b.set(6 * 8, SENDS);
    assert!(b.sent().is_none());
    b.wait(10 * REST);
    assert_eq!(b.sent().unwrap().bytes.len(), 100);
}

#[test]
fn packets_that_come() {
    let mut b = bench();
    sets_up(&mut b, 0, &only(MAC));
    receives(&mut b, 100, 0);
    b.set(7 * 8, CAME | NO_ROOM | NORMAL | ABNORMAL);
    b.set(5 * 8, !0);
    let p = packet(MAC, 300);
    // In two of them, and the first one is for nobody here.
    assert!(b.come(&[packet([2, 0, 0, 0, 0, 7], 80), p.clone()]));
    assert_eq!([0, 16].map(|n| b.long(COMES + n)), [1 << 9, 1 << 8 | 304 << 16]);
    assert_eq!([b.take(DATA, 100), b.take(DATA + 0x800, 100), b.take(DATA + 0x1000, 100)].concat(), p);
    assert_eq!(b.take(DATA + 0x1800, 4), (!sum::crc(&p)).to_le_bytes());
    assert_eq!(b.get(5 * 8) & 0x1_ffff, NORMAL | CAME);
    b.set(5 * 8, !0);
    // There is room for one more, and the other waits for the guest.
    assert!(b.come(&[p.clone(), packet([0xff; 6], 90)]));
    b.wait(REST);
    assert_eq!(b.get(5 * 8) & 0x1_ffff, NORMAL | ABNORMAL | CAME | NO_ROOM);
    assert!(!b.come(std::slice::from_ref(&p)));
    b.set(5 * 8, !0);
    b.wait(10 * LOOKS);
    assert!(!b.pin(), "it is said once");
    b.put(COMES, &OURS.to_le_bytes());
    b.wait(LOOKS);
    assert_eq!((b.long(COMES), b.take(DATA, 90)), (3 << 8 | 94 << 16, packet([0xff; 6], 90)));
    // One that would not fit in the whole ring is lost, and those after it go on.
    receives(&mut b, 100, 0);
    assert!(b.come(&[packet(MAC, 1000), packet(MAC, 60)]));
    assert_eq!(b.long(COMES), 3 << 8 | 64 << 16);
}

#[test]
fn which_packets_are_for_it() {
    let mut b = bench();
    let other = [2, 0, 0, 0, 0, 7];
    let group = [1, 0, 0x5e, 0, 0, 9];
    let comes = |b: &mut Bench, to: [u8; 6], mode: u32| {
        receives(b, 200, mode);
        assert!(b.come(&[packet(to, 60)]));
        b.long(COMES)
    };
    let whole = 3 << 8 | 64 << 16;
    sets_up(&mut b, 0, &only(MAC));
    assert_eq!([comes(&mut b, MAC, 0), comes(&mut b, other, 0), comes(&mut b, group, 0)], [whole, OURS, OURS]);
    assert_eq!([comes(&mut b, other, 1 << 6), comes(&mut b, group, ALL_GROUPS)], [whole | 1 << 30, whole | 1 << 10]);
    sets_up(&mut b, INVERTS, &only(MAC));
    assert_eq!([comes(&mut b, MAC, 0), comes(&mut b, other, 0)], [OURS, whole]);
    // By the table, with one address alone.
    let mut table = [0; 48];
    let n = sum::crc(&group) as usize & 511;
    table[n >> 4] = 1 << (n & 15);
    table[39..42].copy_from_slice(&only(MAC)[..3]);
    sets_up(&mut b, TABLE, &table);
    assert_eq!([comes(&mut b, MAC, 0), comes(&mut b, group, 0), comes(&mut b, other, 0), comes(&mut b, [1, 0, 0x5e, 0, 0, 10], 0)], [whole, whole, OURS, OURS]);
}

/// Chains that go around without end, and descriptors over the buffers and out of the memory.
#[test]
fn a_guest_that_does_harm() {
    let mut b = bench();
    descriptor(&b, GOES, [OURS, CHAINED | FIRST | 1, DATA as u32, GOES as u32]);
    descriptor(&b, COMES, [OURS, CHAINED, COMES as u32, COMES as u32]);
    b.set(3 * 8, COMES as u32);
    b.set(4 * 8, GOES as u32);
    b.set(6 * 8, SENDS | RECEIVES | 1 << 6);
    assert!(b.come(&[packet(MAC, 60)]));
    b.wait(LOOKS);
    for base in [0xffff_fffc, 0x3_fff8] {
        b.set(3 * 8, base);
        b.set(4 * 8, base);
        b.come(&[packet(MAC, 60)]);
        b.wait(LOOKS);
    }
    b.set(0, 1);
    assert_eq!(b.get(6 * 8), 0x3200_0040);
}
