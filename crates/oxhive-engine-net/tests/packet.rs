// Own
//! What the functions about a packet say, against the trials that others published and against each other.
use oxhive_engine_base::{Cut, Cutting, Work};
use oxhive_engine_net::cut::{Cutter, done, prepare};
use oxhive_engine_net::hash::{self, kinds};
use oxhive_engine_net::heads::{Heads, long, word};
use oxhive_engine_net::sum::{self, Right};

const TCP: u8 = 6;
const UDP: u8 = 17;

/// A packet with all its sums right. The header of TCP has 20 bytes.
fn packet(v6: bool, number: u8, from: (&[u8], u16), to: (&[u8], u16), data: &[u8]) -> Vec<u8> {
    let head = if number == TCP { 20 } else { 8 };
    let mut p = vec![2, 0, 0, 0, 0, 1, 2, 0, 0, 0, 0, 2];
    let len = (head + data.len()) as u16;
    if v6 {
        p.extend([0x86, 0xdd, 0x60, 0, 0, 0]);
        p.extend(len.to_be_bytes());
        p.extend([number, 64]);
    } else {
        p.extend([8, 0, 0x45, 0]);
        p.extend((len + 20).to_be_bytes());
        p.extend([0x12, 0x34, 0, 0, 64, number, 0, 0]);
    }
    p.extend(from.0);
    p.extend(to.0);
    p.extend(from.1.to_be_bytes());
    p.extend(to.1.to_be_bytes());
    if number == TCP {
        // CWR, ACK, PSH and FIN.
        p.extend([0, 0, 0x10, 0, 0, 0, 0, 9, 0x50, 0x99, 1, 0, 0, 0, 0, 0]);
    } else {
        p.extend(len.to_be_bytes());
        p.extend([0, 0]);
    }
    p.extend(data);
    let ip = Heads::of(&p).ip.unwrap();
    sum::put_v4(&mut p, &ip);
    sum::put_carried(&mut p, &ip);
    p
}
const A: &[u8] = &[10, 0, 0, 1];
const B: &[u8] = &[10, 0, 0, 2];
const A6: &[u8] = &[0xfd, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];
const B6: &[u8] = &[0xfd, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2];

fn data(len: usize) -> Vec<u8> {
    (0..len).map(|n| (n * 7 + n / 251) as u8).collect()
}
fn pieces(p: &[u8], work: &Work) -> Vec<Vec<u8>> {
    let mut all = Vec::new();
    assert!(done(p, work, |b| all.push(b.to_vec())));
    all
}
fn cut(kind: Cutting, size: u16) -> Work {
    Work { cut: Some(Cut { kind, ecn: false, head: 0, size }), ..Work::default() }
}

#[test]
fn sums_that_are_known() {
    // RFC 1071, section 3.
    assert_eq!(sum::end(sum::add(0, &[0x00, 0x01, 0xf2, 0x03, 0xf4, 0xf5, 0xf6, 0xf7])), !0xddf2);
    // One byte more counts as if a zero came after it.
    assert_eq!(sum::end(sum::add(0, &[1])), !0x0100);
    assert_eq!(!sum::crc(b"123456789"), 0xcbf4_3926);
    // The CRC-32C of "123456789" is e3069283; here it is that of a packet with its own place at zero.
    let part = [0; 32];
    assert_eq!(sum::sctp(&part), 0x8a91_36aa_u32.to_le_bytes());
}

#[test]
fn a_sum_that_was_left() {
    let whole = packet(false, UDP, (A, 1), (B, 2), &data(101));
    let mut p = whole.clone();
    let ip = Heads::of(&p).ip.unwrap();
    // What a driver leaves there: only the part of the addresses, without turning it.
    let above = !sum::end(sum::above(&p, &ip, UDP, p.len() - ip.data));
    p[ip.data + 6..ip.data + 8].copy_from_slice(&above.to_be_bytes());
    assert_eq!(Right::of(&p, &Heads::of(&p)), Right { ip: Some(true), carried: Some(false) });
    let work = Work { sum: Some((ip.data as u16, 6)), ..Work::default() };
    assert_eq!(pieces(&p, &work), std::slice::from_ref(&whole));
    assert_eq!(Right::of(&whole, &Heads::of(&whole)), Right { ip: Some(true), carried: Some(true) });
    // One that goes out of the packet is not done.
    assert!(!done(&p, &Work { sum: Some((ip.data as u16, 200)), ..Work::default() }, |_| panic!()));
}

#[test]
fn tcp_in_pieces() {
    for v6 in [false, true] {
        let (a, b) = if v6 { (A6, B6) } else { (A, B) };
        let all = data(3001);
        let p = packet(v6, TCP, (a, 1), (b, 2), &all);
        let out = pieces(&p, &cut(if v6 { Cutting::Tcp6 } else { Cutting::Tcp4 }, 1000));
        assert_eq!(out.len(), 4);
        let mut got = Vec::new();
        for (n, o) in out.iter().enumerate() {
            let ip = Heads::of(o).ip.unwrap();
            assert_eq!(ip.end, o.len());
            assert_eq!(Right::of(o, &Heads::of(o)), Right { ip: (!v6).then_some(true), carried: Some(true) });
            assert_eq!(long(o, ip.data + 4), 0x1000 + n as u32 * 1000);
            // Only the first one says CWR, and only the last one PSH and FIN.
            assert_eq!(o[ip.data + 13], 0x10 | if n == 0 { 0x80 } else { 0 } | if n == 3 { 9 } else { 0 });
            if !v6 {
                assert_eq!(word(o, ip.at + 4), 0x1234 + n as u16);
            }
            got.extend_from_slice(&o[ip.after(o).unwrap()..]);
        }
        assert_eq!(got, all);
        // As a driver leaves it for the card to finish: without its lengths nor its sums.
        let mut raw = p.clone();
        let ip = Heads::of(&raw).ip.unwrap();
        let len = if v6 { 18 } else { 16 };
        raw[len..len + 2].fill(0);
        raw[ip.data + 16..ip.data + 18].fill(0);
        let kind = if v6 { Cutting::Tcp6 } else { Cutting::Tcp4 };
        let work = prepare(&mut raw, kind, 1000).unwrap();
        assert_eq!(work.cut, Some(Cut { kind, ecn: true, head: (ip.data + 20) as u16, size: 1000 }));
        assert_eq!(pieces(&raw, &work), out);
        // What the kernel does if nobody has to cut it: with only the sum it is the same packet.
        assert_eq!(pieces(&raw, &Work { cut: None, ..work }), std::slice::from_ref(&p));
        // One of the other version is lost.
        assert!(!done(&p, &cut(if v6 { Cutting::Tcp4 } else { Cutting::Tcp6 }, 1000), |_| panic!()));
    }
}

#[test]
fn udp_in_pieces_and_in_fragments() {
    for v6 in [false, true] {
        let (a, b) = if v6 { (A6, B6) } else { (A, B) };
        let all = data(3001);
        let p = packet(v6, UDP, (a, 1), (b, 2), &all);
        let mut got = Vec::new();
        for o in pieces(&p, &cut(Cutting::Udp, 1400)) {
            let ip = Heads::of(&o).ip.unwrap();
            assert_eq!(Right::of(&o, &Heads::of(&o)), Right { ip: (!v6).then_some(true), carried: Some(true) });
            assert_eq!(usize::from(word(&o, ip.data + 4)), o.len() - ip.data);
            got.extend_from_slice(&o[ip.data + 8..]);
        }
        assert_eq!(got, all);

        // The fragments together are what is after the header of IP, sum included.
        let out = pieces(&p, &cut(Cutting::Fragments, 1403));
        assert_eq!(out.len(), 3);
        let (mut got, head) = (Vec::new(), if v6 { 14 + 40 + 8 } else { 14 + 20 });
        for (n, o) in out.iter().enumerate() {
            let ip = Heads::of(o).ip.unwrap();
            assert!(ip.fragment);
            let place = if v6 { word(o, 14 + 40 + 2) } else { word(o, 14 + 6) };
            let (at, more) = if v6 { (usize::from(place & !7), place & 1 == 1) } else { (usize::from(place & 0x1fff) * 8, place & 0x2000 != 0) };
            assert_eq!((at, more), (got.len(), n < 2));
            got.extend_from_slice(&o[head..]);
        }
        assert_eq!(got, p[if v6 { 54 } else { 34 }..]);
    }
}

#[test]
fn the_hash_of_microsoft() {
    const KEY: [u8; 40] = [
        0x6d, 0x5a, 0x56, 0xda, 0x25, 0x5b, 0x0e, 0xc2, 0x41, 0x67, 0x25, 0x3d, 0x43, 0xa3, 0x8f, 0xb0, 0xd0, 0xca, 0x2b, 0xcb, 0xae, 0x7b, 0x30, 0xb4, 0x77, 0xcb, 0x2d, 0xa3, 0x80, 0x30, 0xf2, 0x0c, 0x6a, 0x42, 0xb7, 0x3b,
        0xbe, 0xac, 0x01, 0xfa,
    ];
    let of = |p: &[u8], wanted| hash::of(p, &Heads::of(p), &KEY, wanted);
    for (from, to, ip, tcp) in [
        (([66, 9, 149, 187], 2794), ([161, 142, 100, 80], 1766), 0x323e_8fc2, 0x51cc_c178),
        (([199, 92, 111, 2], 14230), ([65, 69, 140, 83], 4739), 0xd718_262a, 0xc626_b0ea),
    ] {
        let p = packet(false, TCP, (&from.0, from.1), (&to.0, to.1), b"x");
        assert_eq!(of(&p, kinds::IP4 | kinds::TCP4), Some((tcp, kinds::TCP4)));
        assert_eq!(of(&p, kinds::IP4 | kinds::UDP4), Some((ip, kinds::IP4)));
        assert_eq!(of(&p, kinds::UDP4 | kinds::IP6), None);
    }
    let from = "3ffe:2501:200:1fff::7".parse::<std::net::Ipv6Addr>().unwrap().octets();
    let to = "3ffe:2501:200:3::1".parse::<std::net::Ipv6Addr>().unwrap().octets();
    let p = packet(true, TCP, (&from, 2794), (&to, 1766), b"x");
    assert_eq!(of(&p, kinds::TCP6), Some((0x4020_7d3d, kinds::TCP6)));
    assert_eq!(of(&p, kinds::IP6), Some((0x2cc1_8cd5, kinds::IP6)));
}

/// Whatever a guest writes, everything ends, in as many pieces as there can be, and nothing falls.
#[test]
fn packets_that_nobody_should_send() {
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut any = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let bases = [
        packet(false, TCP, (A, 1), (B, 2), &data(300)),
        packet(true, TCP, (A6, 1), (B6, 2), &data(300)),
        packet(false, UDP, (A, 1), (B, 2), &data(300)),
        packet(true, UDP, (A6, 1), (B6, 2), &data(300)),
    ];
    let mut cuts = 0;
    for _ in 0..200_000 {
        let mut p = bases[any() as usize % 4].clone();
        // A few bytes of the headers, and maybe an end that comes too early.
        for _ in 0..any() % 4 {
            let at = 12 + any() as usize % 60;
            p[at] = any() as u8;
        }
        if any() % 4 == 0 {
            p.truncate(any() as usize % (p.len() + 1));
        }
        let kind = [Cutting::Tcp4, Cutting::Tcp6, Cutting::Udp, Cutting::Fragments][any() as usize % 4];
        let cut = (any() % 4 != 0).then(|| Cut { kind, ecn: any() % 2 == 0, head: any() as u16, size: (any() >> (any() % 64)) as u16 });
        let work = Work { sum: (any() % 2 == 0).then(|| (any() as u16 % 400, any() as u16 % 400)), cut, good: false };
        let heads = Heads::of(&p);
        Right::of(&p, &heads);
        hash::of(&p, &heads, &[1, 2, 3], u16::MAX);
        let Some(mut c) = Cutter::new(&p, &work) else { continue };
        let (mut out, mut n) = (Vec::new(), 1);
        c.piece(&p, &mut out);
        while c.step(p.len()) {
            c.piece(&p, &mut out);
            assert!(out.len() <= p.len() + 8);
            n += 1;
            assert!(n <= p.len());
        }
        cuts += u32::from(n > 1);
    }
    assert!(cuts > 1000, "it has to get to where things are cut: {cuts}");
}
