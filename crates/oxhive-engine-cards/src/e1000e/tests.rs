// Own
use super::*;
use crate::bench::{BAR, BARS, Bench, packet, tcp};
use crate::intel::order;
use oxhive_engine_pci::{Bus, Link};

const SEAT: Seat = Seat { link: Link::Root, ..Seat::new(Bus::ROOT, 3, 0) };
const MAC: [u8; 6] = [2, 0, 0, 0, 0, 1];
/// Where things are in the memory. Each queue has its ring 0x800 after that of the other.
const SENDS: u64 = 0x1000;
const COMES: u64 = 0x2000;
const DATA: u64 = 0x4000;

fn made() -> (Seat, Setup) {
    (SEAT, Setup { mac: MAC, ..Setup::default() })
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pci<E1000e>>(&made());
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Pci<E1000e>>(&made(), &[include_str!("states/1.hex")]);
}

fn bench() -> Bench {
    Bench::new(Made::of::<Pci<E1000e>>(made()).unwrap(), &[0, 3])
}
/// Its five messages, each with its number, and which goes to which.
fn with_messages(b: &mut Bench) {
    for n in 0..5 {
        for (at, v) in [(0, 0xfee0_0000u32), (4, 0), (8, n), (12, 0)] {
            b.door.write(Space::MEMORY, BARS + 3 * BAR + u64::from(n * 16 + at), &v.to_le_bytes());
        }
    }
    b.configure(0xa0, 0x8000_0000);
    b.set(IVAR, 0xc_ba98);
}
/// Eight descriptors in a queue, all given but one, with buffers of 2 KiB.
fn receives(b: &mut Bench, queue: u32) {
    let ring = COMES + u64::from(queue) * 0x800;
    for n in 0..8 {
        b.put(ring + n * 16, &[(DATA + u64::from(queue) * 0x4000 + n * 0x800).to_le_bytes(), [0; 8]].concat());
    }
    let at = queue * QUEUE;
    for (r, v) in [(RDBAL, ring as u32), (RDLEN, 128), (RDH, 0), (RDT, 7)] {
        b.set(r + at, v);
    }
    b.set(RCTL, RCTL_EN | RCTL_BAM);
}
fn sends(b: &mut Bench, queue: u32, all: &[(u64, u32)]) {
    let ring = SENDS + u64::from(queue) * 0x800;
    let at = queue * QUEUE;
    b.set(TCTL, 0);
    for (n, (to, low)) in all.iter().enumerate() {
        b.put(ring + n as u64 * 16, &[&to.to_le_bytes()[..], &low.to_le_bytes(), &[0; 4]].concat());
    }
    for (r, v) in [(TDBAL, ring as u32), (TDLEN, 128), (TDH, 0), (TDT, all.len() as u32)] {
        b.set(r + at, v);
    }
    b.set(TCTL, TCTL_EN);
}

#[test]
fn its_registers() {
    let mut b = bench();
    b.set(CTRL, CTRL_RST | CTRL_SLU);
    assert_eq!(b.get(STATUS) & 0x202, 0x202);
    assert_eq!([PBA, PBS, SWSM, SWSM, RXCFGL, RXUDP, VET, RA, 0x40].map(|r| b.get(r)), [0x0014_0014, 0x28, 1, 1, 0x88f7, 0x0319, 0x8100, 2, 2]);
    b.set(SWSM, 0);
    assert_eq!([b.get(SWSM), b.get(SWSM)], [0, 1]);
    // It lasts, and what is written at an old place is seen at the new one.
    b.set(PBA, 7);
    b.set(0x438, 5);
    assert_eq!(b.get(TDT), 5);
    b.set(CTRL, CTRL_RST);
    assert_eq!((b.get(PBA), b.get(TDT)), (7, 0));
    b.set(PSRCTL, 0x0101_0000);
    assert_eq!(b.get(PSRCTL), 0x0004_0402);
    b.set(CTRL, CTRL_SLU | CTRL_NO_MASTER);
    assert_eq!(b.get(STATUS) & STATUS_MASTER, 0);
    // Its clock: 40 more in each tick of 40 ns.
    b.set(TIMINCA, 1 << 24 | 40);
    b.set(SYSTIML, 0);
    b.set(SYSTIMH, 1);
    b.wait(4000);
    assert_eq!((b.get(SYSTIML), b.get(SYSTIMH)), (4000, 1));
    b.set(TIMADJL, 1000);
    b.set(TIMADJH, 1 << 31);
    assert_eq!(b.get(SYSTIML), 3000);
}

#[test]
fn its_words_and_its_phy() {
    let mut b = bench();
    let read = |b: &mut Bench, n: u32| {
        b.set(EERD, n << 2 | 1);
        let v = b.get(EERD);
        assert_eq!(v & 0xffff, n << 2 | 2);
        (v >> 16) as u16
    };
    assert_eq!((0..64).fold(0u16, |a, n| a.wrapping_add(read(&mut b, n))), 0xbaba);
    assert_eq!([read(&mut b, 0), read(&mut b, 2), read(&mut b, 11)], [2, 0x0100, 0x10d3]);
    b.set(EEWR, 0x1234 << 16 | 20 << 2 | 1);
    b.set(CTRL, CTRL_RST);
    assert_eq!(read(&mut b, 20), 0x1234);
    let phy = |b: &mut Bench, how: u32, n: u32, v: u32| {
        b.set(MDIC, how | 1 << 21 | n << 16 | v);
        b.get(MDIC)
    };
    assert_eq!([2, 3, 17].map(|n| phy(&mut b, MDIC_READ, n, 0) & 0xffff), [0x0141, 0x0cb1, 0xac08]);
    phy(&mut b, MDIC_WRITE, 22, 2);
    assert_eq!(phy(&mut b, MDIC_READ, 21, 0) & 0xffff, 0x1046);
    assert_eq!(phy(&mut b, MDIC_READ, 2, 0) & 0xffff, 0x0141);
    assert!(phy(&mut b, MDIC_READ, 17, 0) & MDIC_ERROR != 0 && phy(&mut b, MDIC_WRITE, 2, 5) & MDIC_ERROR != 0);
    // It agrees again.
    phy(&mut b, MDIC_WRITE, 0, 0x1340);
    assert_eq!(b.get(STATUS) & STATUS_LU, 0);
    b.wait(TO_AGREE);
    assert_eq!((b.get(STATUS) & STATUS_LU, b.get(ICR) & LSC), (STATUS_LU, LSC));
}

#[test]
fn two_queues_that_send() {
    let mut b = bench();
    with_messages(&mut b);
    b.set(IMS, 3 << 22);
    b.set(EIAC, 0x1f << 20);
    let (p, q) = (packet([0xff; 6], 100), packet([0xff; 6], 64));
    b.put(DATA, &p);
    b.put(DATA + 0x800, &q);
    sends(&mut b, 0, &[(DATA, order::LAST | order::TELL | 100), (DATA, order::LAST | 100)]);
    sends(&mut b, 1, &[(DATA + 0x800, order::LAST | order::TELL | 64)]);
    let mut all: Vec<_> = std::iter::from_fn(|| b.sent()).map(|p| p.bytes.to_vec()).collect();
    all.sort();
    let mut wanted = [p.clone(), p, q];
    wanted.sort();
    assert_eq!(all, wanted);
    assert_eq!([0, 0x10, 0x800].map(|at| b.take(SENDS + at + 12, 1)[0]), [1, 0, 1]);
    let mut m = b.messages();
    m.sort();
    assert_eq!((m, b.get(ICR) & 3 << 22), (vec![2, 3], 0), "each queue has its own, and it goes off by itself");
    assert!(!b.pin());
}

#[test]
fn packets_that_come() {
    let mut b = bench();
    b.set(IMS, RXT0);
    receives(&mut b, 0);
    let mut bad = tcp(MAC, [2794, 1766], 100);
    bad[80] ^= 1;
    assert!(b.come(&[tcp(MAC, [2794, 1766], 100), bad, packet([2, 0, 0, 0, 0, 7], 80), packet([0xff; 6], 60)]));
    // The old form: the sums are looked at, and what is wrong is said.
    let seen = |b: &Bench, n: u64| b.take(COMES + n * 16 + 8, 6);
    assert_eq!([seen(&b, 0), seen(&b, 1), seen(&b, 2)], [[158, 0, 0, 0, 0x63, 0], [158, 0, 0, 0, 0x63, 0x20], [64, 0, 0, 0, 3, 0]]);
    assert_eq!(b.take(DATA, 154), tcp(MAC, [2794, 1766], 100));
    assert!(b.pin());
    assert_eq!(b.get(ICR) & (ASSERTED | RXT0), ASSERTED | RXT0);
    assert!(!b.pin());
    // There is room for 4 more, and the others wait.
    let many: Vec<_> = (0..6).map(|n| packet(MAC, 70 + n)).collect();
    assert!(b.come(&many) && !b.come(&many));
    assert_eq!(b.get(RDH), 7);
    b.set(RDT, 2);
    assert_eq!((b.get(RDH), b.take(DATA, 75)), (1, many[5].clone()));

    // The long form, with the headers apart.
    b.set(RCTL, 0);
    for n in 0..4 {
        let to = [0, 0x1000, 0x2000, 0x3000].map(|k| (DATA + n * 0x400 + k).to_le_bytes());
        b.put(COMES + n * 32, &to.concat());
    }
    for (r, v) in [(RDH, 0), (RDT, 6), (RFCTL, LONG_DESCRIPTORS), (PSRCTL, 1 << 16 | 1 << 8 | 2), (RCTL, RCTL_EN | RCTL_BAM | 1 << 10 | RCTL_SECRC)] {
        b.set(r, v);
    }
    let p = tcp(MAC, [2794, 1766], 1400);
    assert!(b.come(&[p.clone(), packet(MAC, 300)]));
    assert_eq!([b.take(DATA, 54), b.take(DATA + 0x1000, 1024), b.take(DATA + 0x2000, 376)].concat(), p);
    assert_eq!(b.take(COMES + 8, 16), [0x63, 0, 0, 0, 54, 0, 0, 0, 54, 0x80, 0, 4, 0x78, 1, 0, 0]);
    // One without headers goes one buffer after another.
    assert_eq!([b.take(DATA + 0x400, 256), b.take(DATA + 0x1400, 44)].concat(), packet(MAC, 300));
    assert_eq!((b.take(COMES + 32 + 8, 12), b.get(RDH)), (vec![3, 0, 0, 0, 0, 1, 0, 0, 0, 0, 44, 0], 4));
}

/// The key and the first trials of Microsoft.
#[test]
fn two_queues_that_receive() {
    const KEY: [u8; 40] = [
        0x6d, 0x5a, 0x56, 0xda, 0x25, 0x5b, 0x0e, 0xc2, 0x41, 0x67, 0x25, 0x3d, 0x43, 0xa3, 0x8f, 0xb0, 0xd0, 0xca, 0x2b, 0xcb, 0xae, 0x7b, 0x30, 0xb4, 0x77, 0xcb, 0x2d, 0xa3, 0x80, 0x30, 0xf2, 0x0c, 0x6a, 0x42, 0xb7, 0x3b, 0xbe, 0xac, 0x01,
        0xfa,
    ];
    let mut b = bench();
    with_messages(&mut b);
    b.set(IMS, 3 << 20);
    for (n, k) in KEY.as_chunks::<4>().0.iter().enumerate() {
        b.set(RSSRK + 4 * n as u32, u32::from_le_bytes(*k));
    }
    // Only that hash goes to the second queue: 0x51ccc178, by its lowest 7.
    b.set(RETA + 0x78, 0x80);
    for (r, v) in [(RFCTL, LONG_DESCRIPTORS), (RXCSUM, HASH_AND_NOT_SUM | LOOKS_IP | LOOKS_CARRIED), (MRQC, 3 << 16 | 1)] {
        b.set(r, v);
    }
    receives(&mut b, 0);
    receives(&mut b, 1);
    assert!(b.come(&[tcp(MAC, [2794, 1766], 10), packet(MAC, 60)]));
    assert_eq!((b.long(COMES + 0x800), b.long(COMES + 0x804), b.long(COMES + 0x808) & 0xff), (0x101, 0x51cc_c178, 0x63));
    assert_eq!((b.long(COMES), b.long(COMES + 4), b.long(COMES + 8)), (0, 0, 3));
    let mut m = b.messages();
    m.sort();
    assert_eq!(m, [0, 1]);
    // It has room in one, and not in the other: that one waits, and then nothing is lost.
    let all: Vec<_> = (0..8).map(|n| tcp(MAC, [2794, 1766], 10 + n)).collect();
    assert!(b.come(&all));
    assert_eq!((b.get(RDH), b.get(RDH + QUEUE)), (1, 7));
    b.set(RDT + QUEUE, 4);
    assert_eq!(b.get(RDH + QUEUE), 1);
}

#[test]
fn messages_are_not_too_near() {
    let mut b = bench();
    with_messages(&mut b);
    b.set(IMS, OTHER | LSC);
    b.set(IAM, OTHER);
    b.set(CTRL_EXT, MASKS_AT_MESSAGE);
    b.set(ICS, LSC);
    assert_eq!((b.messages(), b.get(IMS)), (vec![4], LSC), "it masked itself");
    b.set(ICR, OTHER);
    assert_eq!(b.get(ICS), 0, "and with it go those of its group");
    b.set(IMS, OTHER);
    b.set(ICS, LSC);
    b.wait(127_999);
    assert_eq!(b.messages(), []);
    b.wait(1);
    assert_eq!(b.messages(), [4]);

    // With a single message, and looking at the causes masks them.
    let mut b = bench();
    b.configure(0xd4, 0xfee0_0000);
    b.configure(0xdc, 77);
    b.configure(0xd0, 1 << 16);
    b.set(IMS, LSC);
    b.set(IAM, !0);
    b.set(CTRL_EXT, MASKS_AT_READ);
    b.set(ICS, LSC);
    assert_eq!((b.messages(), b.pin()), (vec![77], false));
    assert_eq!((b.get(ICR), b.get(IMS), b.get(ICR)), (ASSERTED | OTHER | LSC, 0, 0));
}

/// Rings that end nowhere, buffers with no size, and descriptors that point at the card itself.
#[test]
fn a_guest_that_does_harm() {
    let mut b = bench();
    receives(&mut b, 0);
    b.put(COMES, &(BARS).to_le_bytes());
    assert!(b.come(&[packet(MAC, 60)]));
    sends(&mut b, 0, &[(BARS + u64::from(TDT), order::LAST | 100), (u64::MAX - 5, order::LAST | order::NEW | 1 << 20 | 0xf_ffff)]);
    assert!(b.sent().is_none());
    for (r, v) in [(RDBAH, !0), (RDLEN, !0), (RDT, !0), (TDLEN, !0), (TDT, !0), (RSSRK, !0), (RCTL, !0), (PSRCTL, !0), (RFCTL, !0), (MRQC, !0), (IVAR, !0), (IMS, !0)] {
        b.set(r, v);
    }
    b.come(&[packet(MAC, 60), vec![0xff; 16384], Vec::new()]);
    b.wait(10_000_000);
}
