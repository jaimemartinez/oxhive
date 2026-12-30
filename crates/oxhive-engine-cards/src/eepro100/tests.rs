// Own
use super::*;
use crate::bench::{BARS, Bench, packet};
use oxhive_engine_pci::{Bus, Link};

const SEAT: Seat = Seat { link: Link::Pci, ..Seat::new(Bus::ROOT, 3, 0) };
const MAC: [u8; 6] = [2, 0, 0, 0, 0, 1];
const ORDERS: u32 = 0x1000;
const PLACES: u32 = 0x4000;
const DATA: u32 = 0x3000;

fn made(model: u8) -> (Seat, Setup) {
    (SEAT, Setup { mac: MAC, model })
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pci<Eepro100>>(&made(0));
    trial::laws::<Pci<Eepro100>>(&made(4));
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Pci<Eepro100>>(&made(0), &[include_str!("states/1.hex")]);
}

fn bench(model: u8) -> Bench {
    let mut b = Bench::new(Made::of::<Pci<Eepro100>>(made(model)).unwrap(), &[0]);
    // All may be told.
    byte(&mut b, MASK, 0);
    b
}
fn byte(b: &mut Bench, at: usize, v: u8) {
    b.door.write(Space::MEMORY, BARS + at as u64, &[v]);
}
fn causes(b: &mut Bench) -> u8 {
    let all = (b.get(0) >> 8) as u8;
    byte(b, CAUSES, all);
    all
}
fn state(b: &mut Bench) -> u8 {
    b.get(0) as u8
}
fn command(b: &mut Bench, v: u8, pointer: u32) {
    b.set(POINTER as u32, pointer);
    byte(b, COMMAND, v);
}
fn block(b: &Bench, at: u32, order: u16, next: u32, rest: &[u8]) {
    b.put(at.into(), &[&[0, 0], &order.to_le_bytes()[..], &next.to_le_bytes(), rest].concat());
}
/// Three places in a row, the last one with the end.
fn receives(b: &mut Bench, room: u16) {
    for n in 0..3 {
        let end = if n == 2 { LAST } else { 0 };
        block(b, PLACES + n * 0x800, end, PLACES + (n + 1) % 3 * 0x800, &[&[0xff; 4][..], &[0, 0], &room.to_le_bytes()].concat());
    }
    command(b, 1, PLACES);
}
fn came(b: &Bench, n: u32) -> (u32, u16) {
    let at = u64::from(PLACES + n * 0x800);
    (b.long(at) & 0xffff, b.long(at + 12) as u16)
}

#[test]
fn its_registers() {
    let mut b = bench(9);
    assert_eq!((b.get(0), b.get(16), b.get(28)), (0, 0x1020_0000, 0x0700));
    b.set(MDI as u32, 2 << 26 | 1 << 29 | 1 << 21 | 1 << 16);
    assert_eq!((b.get(MDI as u32) & 0x1000_ffff, b.pin()), (0x1000_782d, true));
    assert_eq!((causes(&mut b), b.pin()), (PHY, false));
    // One that does not want to be told, and one of another PHY.
    b.set(MDI as u32, 2 << 26 | 2 << 21 | 1 << 16);
    assert_eq!((b.get(MDI as u32) as u16, b.pin(), causes(&mut b)), (0, false, PHY));
    b.link(false);
    b.set(MDI as u32, 2 << 26 | 1 << 21 | 1 << 16);
    assert_eq!((b.get(MDI as u32) as u16, b.get(28)), (0x7809, 0x0600));
    // By software, and held.
    byte(&mut b, MASK, 3);
    assert!(!b.pin());
    byte(&mut b, MASK, 0);
    assert_eq!((b.pin(), b.get(0)), (true, 0x0c00));
    // It tries itself.
    b.set(PORT as u32, 0x2000 | 1);
    assert_eq!((b.long(0x2000), b.long(0x2004)), (!0, 0));
    b.set(PORT as u32, 0);
    assert!(!b.pin());
    b.door.write(Bus::ROOT.config(), 3 << 15 | 0xe0, &[3]);
    assert_eq!(b.get(28), 0x0600, "asleep it goes on");
}

#[test]
fn its_words() {
    let mut b = bench(3);
    let wires = |b: &mut Bench, v: u8| {
        byte(b, EEPROM, v);
        b.get(12) >> 19 & 1
    };
    let order = |b: &mut Bench, bits: u32, n: u32| {
        let out = (0..n).rev().fold(0, |out, k| {
            let bit = (bits >> k & 1) as u8 * 4;
            wires(b, 2 | bit);
            out << 1 | wires(b, 3 | bit)
        });
        wires(b, 0);
        out as u16
    };
    let read = |b: &mut Bench, at: u32| order(b, (0b110 << 6 | at) << 16, 25);
    let all: Vec<_> = (0..64).map(|n| read(&mut b, n)).collect();
    assert_eq!((&all[..7], all.iter().fold(0u16, |a, w| a.wrapping_add(*w))), (&[2, 0, 0x0100, 0, 0, 0x0100, 1][..], 0xbaba));
}

#[test]
fn orders() {
    let mut b = bench(0);
    let p = packet([0xff; 6], 100);
    b.put(DATA.into(), &p);
    // An address, two groups, and what goes in the block itself.
    command(&mut b, 0x60, 0x800);
    let at = |n: u32| ORDERS + n * 0x100;
    let there = |n: u32| at(n) - 0x800;
    block(&b, at(0), 1, there(1), &[2, 0, 0, 0, 0, 5]);
    block(&b, at(1), 3 | TELL, there(2), &[12, 0, 1, 0, 0x5e, 0, 0, 9, 1, 0, 0x5e, 0, 0, 10]);
    block(&b, at(2), 4, there(3), &[&[0xff; 4][..], &[100, 0x80, 0, 0], &p].concat());
    // From two places, the second one marked, with a third that is not looked at.
    let pieces = [DATA, 40, DATA + 40, 60 | 1 << 16, 0xffff_0000, 5].map(u32::to_le_bytes).concat();
    b.put(0x2000, &pieces);
    block(&b, at(3), 4 | PIECES | SUSPEND, there(4), &[&0x2000u32.to_le_bytes()[..], &[0, 0, 0, 3]].concat());
    block(&b, at(4), 6 | LAST | TELL, 0, &[]);
    command(&mut b, 0x10, there(0));
    assert_eq!([0, 1, 2].map(|n| b.long(at(n).into()) & 0xffff), [0xa000; 3]);
    assert_eq!((state(&mut b), causes(&mut b)), (ACTIVE << 6, DONE));
    assert_eq!(b.sent().unwrap().bytes[..], p[..]);
    assert_eq!((state(&mut b), causes(&mut b)), (SUSPENDED << 6, STOPPED));
    assert_eq!(b.sent().unwrap().bytes[..], p[..]);
    command(&mut b, 0x20, 0);
    assert_eq!((b.long(at(4).into()) & 0xffff, state(&mut b), causes(&mut b)), (0x8000, IDLE, STOPPED | DONE));
    // The counts, and what the guest has said is seen in what comes.
    command(&mut b, 0x40, 0x2803);
    receives(&mut b, 1000);
    assert!(b.come(&[packet([2, 0, 0, 0, 0, 5], 60), packet([1, 0, 0x5e, 0, 0, 10], 60), packet(MAC, 60)]));
    assert_eq!([0, 1, 2].map(|n| came(&b, n)), [(0xa000, 60), (0xa002, 60), (0, 0)]);
    byte(&mut b, COMMAND, 0x70);
    assert_eq!([0, 36, 64].map(|n| b.long(0x2800 + n)), [2, 2, 0xa007]);
    byte(&mut b, COMMAND, 0x50);
    assert_eq!([0, 36, 64].map(|n| b.long(0x2800 + n)), [0, 0, 0xa005]);
}

#[test]
fn longer_blocks_and_a_long_chain() {
    let mut b = bench(1);
    let p = packet([0xff; 6], 120);
    b.put(DATA.into(), &p);
    // The first two are in the block, and the others where it says.
    let mut config = [0; 22];
    (config[0], config[6]) = (22, 0x20);
    block(&b, ORDERS, 2, ORDERS + 0x100, &config);
    b.put(0x2000, &[DATA + 80, 40].map(u32::to_le_bytes).concat());
    let within = [0x2000, 3 << 24, DATA, 30, DATA + 30, 50].map(u32::to_le_bytes).concat();
    block(&b, ORDERS + 0x100, 4 | PIECES, 0x8000, &within);
    // 200 that do nothing, and the last one tells.
    for n in 0..200 {
        block(&b, 0x8000 + n * 16, if n == 199 { LAST | TELL } else { 0 }, 0x8000 + (n + 1) * 16, &[]);
    }
    command(&mut b, 0x10, ORDERS);
    assert_eq!(b.sent().unwrap().bytes[..], p[..]);
    assert_eq!(causes(&mut b), 0);
    b.wait(10 * REST);
    assert_eq!((causes(&mut b), state(&mut b)), (DONE | STOPPED, IDLE));
}

#[test]
fn packets_that_come() {
    let mut b = bench(0);
    let p = packet(MAC, 200);
    assert!(!b.come(std::slice::from_ref(&p)));
    receives(&mut b, 150);
    assert!(b.come(&[p.clone(), packet([2, 0, 0, 0, 0, 7], 60), packet([0xff; 6], 60)]));
    assert_eq!([0, 1, 2].map(|n| came(&b, n)), [(0xa000, 150), (0xa002, 60), (0, 0)]);
    assert_eq!((b.take(u64::from(PLACES) + 16, 150), b.long(u64::from(PLACES) + 8)), (p[..150].to_vec(), !0));
    assert_eq!((state(&mut b), causes(&mut b)), (READY << 2, CAME));
    // The end comes with the third one, and the fourth waits.
    assert!(b.come(&[packet(MAC, 61), packet(MAC, 62)]));
    assert_eq!((came(&b, 2), state(&mut b), causes(&mut b)), ((0xa000, 61), NO_PLACE << 2, CAME | NO_ROOM));
    assert!(!b.come(std::slice::from_ref(&p)));
    receives(&mut b, 1000);
    assert_eq!((came(&b, 0), causes(&mut b)), ((0xa000, 62), CAME));
    // An end of no size holds its place.
    block(&b, PLACES, LAST, 0, &[0; 8]);
    command(&mut b, 1, PLACES);
    assert!(b.come(std::slice::from_ref(&p)));
    assert_eq!((came(&b, 0), causes(&mut b)), ((0, 0), NO_ROOM));
    b.put(PLACES.into(), &[&[0; 14][..], &[0xe8, 3]].concat());
    command(&mut b, 2, 0);
    assert_eq!(came(&b, 0), (0xa000, 200));
}

/// Chains that go around without end, out of the memory, and over themselves.
#[test]
fn a_guest_that_does_harm() {
    let mut b = bench(0);
    block(&b, ORDERS, TELL, ORDERS, &[]);
    command(&mut b, 0x10, ORDERS);
    b.wait(20 * REST);
    assert_eq!(state(&mut b), ACTIVE << 6);
    block(&b, PLACES, 0, PLACES, &[0xff; 8]);
    command(&mut b, 1, PLACES);
    assert!(b.come(&[packet(MAC, 60), packet(MAC, 1500)]));
    for order in [1, 2, 3, 4, 4 | PIECES, 7] {
        block(&b, 0x3_fff0, order, 0xffff_fff0, &[0xff; 8]);
        b.set(PORT as u32, 0);
        command(&mut b, 0x11, 0x3_fff0);
        b.come(&[packet(MAC, 60)]);
        b.wait(REST);
        b.sent();
    }
    command(&mut b, 0x40, !0);
    byte(&mut b, COMMAND, 0x70);
}
