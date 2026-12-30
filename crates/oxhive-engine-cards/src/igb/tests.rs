// Own
use super::*;
use crate::bench::{BAR, BARS, Bench, packet, tcp};
use oxhive_engine_pci::{Bus, Link};

const SEAT: Seat = Seat { link: Link::Port, ..Seat::new(Bus::ROOT, 3, 0) };
const MAC: [u8; 6] = [2, 0, 0, 0, 0, 1];
/// Where things are in the memory. Each queue has its ring 0x100 after that of the one before, and 8 KiB of buffers.
const SENDS: u64 = 0x1000;
const COMES: u64 = 0x3000;
const DATA: u64 = 0x8000;
/// Where the registers of the virtual functions are, and their tables of messages.
const VIRTUALS: u64 = 0xd000_0000;
const TABLES: u64 = 0xd100_0000;
const EACH_ONE: u64 = 0x4000;

const PACKET: u32 = super::NEW | 3 << 20 | LAST | TELL;

fn made() -> (Seat, Setup) {
    (SEAT, Setup { mac: MAC, ..Setup::default() })
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pci<Igb>>(&made());
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Pci<Igb>>(&made(), &[include_str!("states/1.hex")]);
}

/// With its messages 0 to 9, each with its number.
fn bench() -> Bench {
    let mut b = Bench::new(Made::of::<Pci<Igb>>(made()).unwrap(), &[0, 3]);
    b.configure(0x70, 0x8000_0000);
    table(&mut b, BARS + 3 * BAR, 0, 10);
    b.set(GPIE, SEVERAL | KEEPS_CAUSES);
    b
}
fn table(b: &mut Bench, at: u64, first: u32, count: u32) {
    for n in 0..count {
        for (k, v) in [(0, 0xfee0_0000u32), (4, 0), (8, first + n), (12, 0)] {
            b.door.write(Space::MEMORY, at + u64::from(n * 16 + k), &v.to_le_bytes());
        }
    }
}
/// Eight descriptors, all given but one, with buffers of 1 KiB. `at` is where the registers of the queue are.
fn receives(b: &mut Bench, at: u64, queue: u64) {
    let ring = COMES + queue * 0x100;
    for n in 0..8 {
        b.put(ring + n * 16, &[(DATA + queue * 0x2000 + n * 0x400).to_le_bytes(), [0; 8]].concat());
    }
    for (r, v) in [(0, ring as u32), (LEN, 128), (SRRCTL, 1 | 1 << 25), (CONTROL, QUEUE_ON), (TAIL, 7)] {
        write(b, at + u64::from(r), v);
    }
}
fn sends(b: &mut Bench, at: u64, queue: u64, all: &[[u32; 4]]) {
    let ring = SENDS + queue * 0x100;
    for (n, d) in all.iter().enumerate() {
        b.put(ring + n as u64 * 16, &d.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<_>>());
    }
    for (r, v) in [(CONTROL, 0), (0, ring as u32), (LEN, 128), (CONTROL, QUEUE_ON), (TAIL, all.len() as u32)] {
        write(b, at + u64::from(r), v);
    }
}
fn write(b: &mut Bench, at: u64, v: u32) {
    b.door.write(Space::MEMORY, at, &v.to_le_bytes());
}
fn read(b: &mut Bench, at: u64) -> u32 {
    let mut v = [0; 4];
    b.door.read(Space::MEMORY, at, &mut v);
    u32::from_le_bytes(v)
}
fn done(b: &Bench, queue: u64, n: u64) -> Vec<u32> {
    b.take(COMES + queue * 0x100 + n * 16, 16).as_chunks::<4>().0.iter().map(|w| u32::from_le_bytes(*w)).collect()
}

/// So many virtual functions, each master of the bus, with its three messages from 0x100 on, 16 from one to the next.
fn with_virtuals(b: &mut Bench, count: u32) {
    b.configure(0x184, VIRTUALS as u32);
    b.configure(0x190, TABLES as u32);
    b.configure(0x170, count);
    b.configure(0x168, 9);
    for n in 0..count {
        let its = (3 << 3 | 0x80) + 2 * u64::from(n);
        b.door.write(Bus::ROOT.config(), its << 12 | 4, &[4, 0]);
        b.door.write(Bus::ROOT.config(), its << 12 | 0x72, &[0, 0x80]);
        table(b, TABLES + EACH_ONE * u64::from(n), 0x100 + 16 * n, 3);
    }
    b.set(CTRL_EXT, READY);
}
/// The physical function lets the machine `n` have the address that ends in `last`.
fn lets(b: &mut Bench, n: u32, last: u8) {
    b.set(RA + 8 * (n + 1), 2);
    b.set(RA + 8 * (n + 1) + 4, u32::from(last) << 8 | 1 << (18 + n) | 1 << 31);
    b.set(VMOLR + 4 * n, CUTS_CRC | EVERYONE | WITHOUT_TAG);
    let (r, t) = (b.get(VFRE), b.get(VFTE));
    b.set(VFRE, r | 1 << n);
    b.set(VFTE, t | 1 << n);
}

#[test]
fn its_registers() {
    let mut b = bench();
    assert_eq!([RXPBS, TXPBS, RLPML, VMOLR, RPLOLR, SWSM, SWSM, RA].map(|r| b.get(r)), [0x40, 0x28, 0x2600, 0x8000_2600, 1 << 31, 0, 1, 2]);
    // The same ones in the places of before.
    b.set(0x2900, 0x1280);
    b.set(0xd0, LSC);
    assert_eq!((b.get(RECEIVES + EACH), b.get(CAUSES_ON), b.get(0x40)), (0x1280, LSC, 2));
    b.set(CTRL, CTRL_RST);
    assert_eq!((b.get(RECEIVES + EACH), b.get(STATUS) & STATUS_RESET_DONE), (0, STATUS_RESET_DONE));
    b.set(EERD, 11 << 2 | 1);
    assert_eq!(b.get(EERD), 0x10c9 << 16 | 11 << 2 | 2);
    b.set(MDIC, MDIC_READ | 1 << 21 | 2 << 16);
    assert_eq!(b.get(MDIC) & 0xffff, 0x02a8);
    // 16 ns each time, in units of 2^-19 ns.
    b.set(TIMINCA, 1 << 24 | 16 << 19);
    b.set(SYSTIML, 0);
    b.set(SYSTIMH, 0);
    b.wait(1600);
    assert_eq!((b.get(SYSTIML), b.get(SYSTIMH)), (1600 << 19, 0));
}

#[test]
fn it_sends() {
    let mut b = bench();
    b.set(IVAR + 4, 0x83 << 24);
    b.set(EIMS, 1 << 3);
    b.set(EIAC, 1 << 3);
    let p = tcp([0xff; 6], [2794, 1766], 1000);
    b.put(DATA, &p);
    b.set(TCTL, TCTL_EN);
    // Its headers: 14 bytes and 20. To be cut in pieces of 400, in two buffers, with a tag; and then the same without anything.
    let context = [14 << 9 | 20 | 7 << 16, 0, super::NEW | 2 << 20 | 1 << 11, 400 << 16 | 20 << 8];
    let [first, second] = [[DATA as u32, 0, PACKET & !LAST | CUT | TAGGED | 500, (SUM_IP | SUM_CARRIED) | 1000 << 14], [DATA as u32 + 500, 0, PACKET | 554, 0]];
    sends(&mut b, BARS + u64::from(super::SENDS + 9 * EACH), 9, &[context, first, second, [DATA as u32, 0, PACKET | 1054, 0]]);
    let cut = b.sent().unwrap();
    assert_eq!((cut.bytes.len(), &cut.bytes[12..18], cut.work.cut.map(|c| (c.head, c.size))), (1058, &[0x81, 0, 0, 7, 8, 0][..], Some((58, 400))));
    assert_eq!(b.sent().unwrap().bytes[..], p);
    assert!(b.sent().is_none());
    assert_eq!([1, 2, 3].map(|n| b.long(SENDS + 0x900 + n * 16 + 12)), [1; 3]);
    assert_eq!((b.messages(), b.get(super::SENDS + 9 * EACH + HEAD)), (vec![3, 3], 4));
}

/// The judge gives one of these, with nothing in its second half.
#[test]
fn it_sends_what_old_descriptors_say() {
    let mut b = bench();
    let p = packet(MAC, 64);
    b.put(DATA, &p);
    b.set(TCTL, TCTL_EN);
    let summed = super::OLD_SUM | 50 << 16;
    sends(&mut b, BARS + u64::from(super::SENDS), 0, &[[DATA as u32, 0, LAST | TELL | 1 << 20 | 64, 0], [DATA as u32, 0, LAST | summed | TAGGED | 64, 7 << 16 | 34 << 8]]);
    assert_eq!(b.sent().unwrap().bytes[..], p);
    let mut with = p.clone();
    with[50..52].copy_from_slice(&sum::end(sum::add(0, &p[34..])).to_be_bytes());
    with.splice(12..12, [0x81, 0, 0, 7]);
    assert_eq!(b.sent().unwrap().bytes[..], with);
    assert_eq!(b.long(SENDS + 12), 1);
}

#[test]
fn it_receives() {
    let mut b = bench();
    b.set(IVAR, 0x81);
    b.set(EIMS, 2);
    b.set(RCTL, RCTL_EN | RCTL_BAM | RCTL_SECRC);
    receives(&mut b, BARS + u64::from(RECEIVES), 0);
    let p = tcp(MAC, [2794, 1766], 1100);
    let mut bad = tcp(MAC, [2794, 1766], 100);
    bad[80] ^= 1;
    assert!(b.come(&[p.clone(), bad, packet([2, 0, 0, 0, 0, 7], 80)]));
    // In two pieces, and what it is is only in the last one.
    assert_eq!([b.take(DATA, 1024), b.take(DATA + 0x400, 130)].concat(), p);
    assert_eq!((done(&b, 0, 0)[2..].to_vec(), done(&b, 0, 1)[2..].to_vec()), (vec![1, 1024], vec![0x63, 130]));
    assert_eq!((done(&b, 0, 1)[0] >> 4 & 0x1fff, done(&b, 0, 2)[2]), (0x11, 0x2000_0063));
    assert_eq!((b.messages(), b.get(RECEIVES + HEAD)), (vec![1, 1], 3));
    // There is room for 4, and the others wait: with one queue there is nobody whom that stops.
    let many: Vec<_> = (0..6).map(|n| packet(MAC, 70 + n)).collect();
    assert!(b.come(&many) && !b.come(&many));
    assert_eq!(b.get(RECEIVES + HEAD), 7);
    b.set(RECEIVES + TAIL, 4);
    assert_eq!(b.get(RECEIVES + HEAD), 1);

    // With the headers apart.
    b.set(RECEIVES + CONTROL, 0);
    receives(&mut b, BARS + u64::from(RECEIVES), 0);
    b.put(COMES + 8, &0x3_0000u64.to_le_bytes());
    b.set(RECEIVES + SRRCTL, 1 | 2 << 8 | 2 << 25);
    assert!(b.come(&[tcp(MAC, [2794, 1766], 200)]));
    assert_eq!([b.take(0x3_0000, 54), b.take(DATA, 200)].concat(), tcp(MAC, [2794, 1766], 200));
    assert_eq!((done(&b, 0, 0)[0] >> 21, done(&b, 0, 0)[3]), (1 << 10 | 54, 200));
}

#[test]
fn the_mailbox_of_a_virtual_function() {
    let mut b = bench();
    with_virtuals(&mut b, 2);
    b.messages();
    // They have just begun, and the driver of the physical one hears it.
    assert_eq!((b.get(VFLRE), b.get(STATUS) >> 14 & 0x1f), (3, 0x12));
    b.set(VFLRE, 3);
    b.set(IVAR_MISC, 0x82 << 8);
    b.set(EIMS, 1 << 2);
    b.set(CAUSES_ON, MAILBOX);
    b.set(MBVFIMR, 0xff);
    b.get(CAUSES);
    b.set(CAUSES, !0);
    let one = VIRTUALS + EACH_ONE;
    write(&mut b, one + u64::from(IVAR_MISC), 0x80);
    write(&mut b, one + u64::from(EIMS), 1);
    write(&mut b, one + u64::from(V2PMAILBOX), ITS);
    assert_eq!(read(&mut b, one + u64::from(V2PMAILBOX)) & ITS, ITS);
    write(&mut b, one + u64::from(VMBMEM), 0x1234);
    write(&mut b, one + u64::from(V2PMAILBOX), ASKS);
    assert_eq!((b.messages(), b.get(MBVFICR), b.get(VMBMEM + 0x40), b.get(VMBMEM)), (vec![2], 2, 0x1234, 0));
    // The answer, and only that one gets it.
    b.set(P2VMAILBOX + 4, OURS);
    write(&mut b, one + u64::from(V2PMAILBOX), ITS);
    assert_eq!(read(&mut b, one + u64::from(V2PMAILBOX)) & (ITS | OURS), OURS, "one at a time");
    b.set(VMBMEM + 0x40, 0x5678);
    b.set(P2VMAILBOX + 4, ASKS);
    assert_eq!((b.messages(), read(&mut b, one + u64::from(VMBMEM))), (vec![0x110], 0x5678));
    assert_eq!([0, 1].map(|n| read(&mut b, VIRTUALS + n * EACH_ONE + u64::from(V2PMAILBOX)) & PF_SAID), [0, PF_SAID]);
    assert_eq!(read(&mut b, one + u64::from(V2PMAILBOX)) & PF_SAID, 0, "it is seen once");
    // What is of the physical one is not seen from there.
    assert_eq!([RCTL, RA, VFRE, MBVFICR, 0x3ffc].map(|r| read(&mut b, one + u64::from(r))), [0; 5]);
}

#[test]
fn machines_that_talk_inside() {
    let mut b = bench();
    with_virtuals(&mut b, 2);
    b.set(MRQC, 3);
    b.set(DTXSWC, 1 << 31);
    b.set(VT_CTL, COPIES | NO_DEFAULT);
    lets(&mut b, 0, 0x10);
    lets(&mut b, 1, 0x11);
    b.set(RCTL, RCTL_EN | RCTL_BAM);
    b.set(TCTL, TCTL_EN);
    b.messages();
    let of = |n: u64, at: u32| VIRTUALS + n * EACH_ONE + u64::from(at);
    for n in 0..2 {
        receives(&mut b, of(n, 0x2800), n);
        write(&mut b, of(n, IVAR), 0x8180);
        write(&mut b, of(n, EIMS), 7);
        write(&mut b, of(n, EIAC), 7);
    }
    let (to_first, to_all, away) = (packet([2, 0, 0, 0, 0, 0x10], 100), packet([0xff; 6], 90), packet([2, 0, 0, 0, 0, 0x55], 80));
    for (n, p) in [&to_first, &to_all, &away].into_iter().enumerate() {
        b.put(0x2_0000 + 0x400 * n as u64, p);
    }
    let d = |n: u32, len: u32| [0x2_0000 + 0x400 * n, 0, PACKET | len, len << 14];
    sends(&mut b, of(1, 0x3800), 9, &[d(0, 100), d(1, 90), d(2, 80)]);
    // To the other one it goes inside only, to all in both ways, and to nobody of here only outside. None comes back to whoever sent it.
    assert_eq!((b.sent().map(|p| p.bytes.to_vec()), b.sent().map(|p| p.bytes.to_vec())), (Some(to_all.clone()), Some(away)));
    assert!(b.sent().is_none());
    assert_eq!((b.take(DATA, 100), b.take(DATA + 0x400, 90), b.take(DATA + 0x2000, 90)), (to_first, to_all, vec![0; 90]));
    let mut m = b.messages();
    m.sort();
    m.dedup();
    assert_eq!(m, [0x100, 0x111]);
    // One whose bus is closed gets nothing, and what it had asked for is not done by the card in its place.
    b.door.write(Bus::ROOT.config(), (3 << 3 | 0x80) << 12 | 4, &[0, 0]);
    let before = b.take(DATA, 0x2000);
    sends(&mut b, of(0, 0x3800), 8, &[d(0, 100)]);
    b.come(&[packet([2, 0, 0, 0, 0, 0x10], 70)]);
    assert_eq!((b.sent().is_none(), b.take(DATA, 0x2000) == before), (true, true));
    // And one that is reset has no queues.
    b.door.write(Bus::ROOT.config(), (3 << 3 | 0x82) << 12 | 0xa8, &[0, 0x80]);
    assert_eq!((b.get(RECEIVES + EACH + CONTROL), b.get(VFRE) & 3, b.get(VFLRE) & 2), (0, 1, 2));
}

/// A machine that has a virtual function, against the others: whatever it writes, nothing of theirs changes.
#[test]
fn a_machine_that_does_harm() {
    let mut b = bench();
    with_virtuals(&mut b, 2);
    lets(&mut b, 0, 0x10);
    lets(&mut b, 1, 0x11);
    b.set(MRQC, 3);
    b.set(RCTL, RCTL_EN);
    b.set(TCTL, TCTL_EN);
    receives(&mut b, BARS + u64::from(RECEIVES), 0);
    let its = |at: u32| matches!(at, 0xc0 | 0xc8 | 0x2900..0x2940 | 0x3900..0x3940) || (0xc00..0xca0).contains(&at) || matches!(at, 0x1500..0x1750 | 0x4000..0x5000) || (0xc000..0x1_1000).contains(&at) && of_machine_one(at);
    let all = |b: &mut Bench| (0..0xf000).step_by(4).filter(|at| !(0x840..0x880).contains(at) && !its(*at)).map(|at| (at, b.get(at))).collect::<Vec<_>>();
    b.get(SWSM);
    let before = all(&mut b);
    for at in (0..EACH_ONE).step_by(4) {
        for v in [!0, 0, CTRL_RST, 1 << 25] {
            write(&mut b, VIRTUALS + EACH_ONE + at, v);
        }
    }
    let after = all(&mut b);
    // Its own reset takes its two bits of these.
    let differs: Vec<_> = before.iter().zip(&after).filter(|(a, b)| a != b).map(|(a, _)| a.0).filter(|at| !matches!(*at, FRTIMER | VFRE | VFTE | VFLRE | 0x5484)).collect();
    assert_eq!(differs, []);
    b.wait(10_000_000);
}
/// Whether a register of the queues is of the machine 1. The queues of the first four are also in the places of before.
fn of_machine_one(at: u32) -> bool {
    matches!((at & 0x3ff) / EACH, 1 | 9)
}

/// Rings that end nowhere, sizes of nothing, a ring that the card sends to itself without end, and everything written with ones.
#[test]
fn a_guest_that_does_harm() {
    let mut b = bench();
    b.set(RCTL, RCTL_EN | RCTL_LBM | RCTL_BAM);
    receives(&mut b, BARS + u64::from(RECEIVES), 0);
    for n in 0..500 {
        b.put(SENDS + n * 16, &[DATA as u32, 0, PACKET | 100, 100 << 14].map(u32::to_le_bytes).concat());
    }
    for (r, v) in [(0, SENDS as u32), (LEN, 0xf_ff80), (CONTROL, QUEUE_ON), (TAIL, 0xfff0)] {
        b.set(super::SENDS + r, v);
    }
    b.set(TCTL, TCTL_EN);
    assert_eq!(b.get(GPTC), 256, "not all at once");
    b.wait(10_000_000);
    assert_eq!(b.get(GPTC), 244);
    for at in (0..SPACE).step_by(4).filter(|at| *at != CTRL && *at != CTRL_DUP) {
        b.set(at, !0);
        b.get(at);
    }
    b.come(&[packet(MAC, 60), vec![0xff; 16384], Vec::new()]);
    b.wait(10_000_000);
}
