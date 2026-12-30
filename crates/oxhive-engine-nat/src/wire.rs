// Public: RFC 791, RFC 768, RFC 792, RFC 826, RFC 894, RFC 8200, RFC 4443, RFC 9293, RFC 1071
//! The bytes of a frame, read and written. What does not fit in what arrived is not there: each length is looked at once, and the piece that is given back is the one that is used.
use crate::tcp::{Out, Segment};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

pub type Mac = [u8; 6];
pub const ALL: Mac = [0xff; 6];
pub const ETH: usize = 14;

pub const IP4: u16 = 0x800;
pub const ARP: u16 = 0x806;
pub const IP6: u16 = 0x86dd;

pub const ICMP: u8 = 1;
pub const TCP: u8 = 6;
pub const UDP: u8 = 17;
pub const ICMP6: u8 = 58;

pub fn word(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(*b.get(at..)?.first_chunk()?))
}
pub fn long(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(*b.get(at..)?.first_chunk()?))
}

/// The sum of the Internet, without its last turn: several pieces are added one after the other, and all but the last have an even length.
#[derive(Clone, Copy, Default)]
pub struct Sum(u64);
impl Sum {
    pub fn with(mut self, data: &[u8]) -> Sum {
        let (eights, rest) = data.as_chunks::<8>();
        // By halves, so that nothing is lost above.
        self.0 += eights.iter().map(|c| u64::from_be_bytes(*c)).map(|n| (n >> 32) + (n & 0xffff_ffff)).sum::<u64>();
        self.0 += rest.chunks(2).map(|c| u64::from(c[0]) << 8 | u64::from(*c.get(1).unwrap_or(&0))).sum::<u64>();
        self
    }
    pub fn folded(self) -> u16 {
        let mut n = self.0;
        while n >> 16 != 0 {
            n = (n & 0xffff) + (n >> 16);
        }
        n as u16
    }
    pub fn end(self) -> u16 {
        !self.folded()
    }
    /// The part of the addresses, which is before that of what they carry.
    pub fn pseudo(from: IpAddr, to: IpAddr, proto: u8, len: usize) -> Sum {
        let one = |s: Sum, a: IpAddr| match a {
            IpAddr::V4(a) => s.with(&a.octets()),
            IpAddr::V6(a) => s.with(&a.octets()),
        };
        one(one(Sum::default(), from), to).with(&(len as u32).to_be_bytes()).with(&[0, proto])
    }
}

/// What a packet of IP carries.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ip<'a> {
    pub from: IpAddr,
    pub to: IpAddr,
    pub proto: u8,
    pub ttl: u8,
    pub tos: u8,
    pub data: &'a [u8],
    /// From its head on, as it came: a part of it goes in the answer that says that it did not arrive.
    pub whole: &'a [u8],
    pub piece: Option<Piece>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Piece {
    pub ident: u16,
    /// In bytes.
    pub at: usize,
    pub more: bool,
}

pub fn ip4(b: &[u8]) -> Option<Ip<'_>> {
    let head = usize::from(*b.first()? & 15) * 4;
    let len = usize::from(word(b, 2)?);
    if b[0] >> 4 != 4 || head < 20 || len < head {
        return None;
    }
    let b = b.get(..len)?;
    if Sum::default().with(&b[..head]).end() != 0 {
        return None;
    }
    let frag = word(b, 6)?;
    let (at, more) = (usize::from(frag & 0x1fff) * 8, frag & 0x2000 != 0);
    let a = |at: usize| Some(IpAddr::V4(Ipv4Addr::from(long(b, at)?)));
    let piece = (at > 0 || more).then_some(Piece { ident: word(b, 4)?, at, more });
    Some(Ip { from: a(12)?, to: a(16)?, proto: b[9], ttl: b[8], tos: b[1], data: &b[head..], whole: b, piece })
}

pub fn ip6(b: &[u8]) -> Option<Ip<'_>> {
    let first = long(b, 0)?;
    let len = usize::from(word(b, 4)?);
    let b = b.get(..40 + len)?;
    if first >> 28 != 6 {
        return None;
    }
    let a = |at: usize| Some(IpAddr::V6(Ipv6Addr::from(*b.get(at..)?.first_chunk::<16>()?)));
    Some(Ip { from: a(8)?, to: a(24)?, proto: b[6], ttl: b[7], tos: (first >> 20) as u8, data: &b[40..], whole: b, piece: None })
}

/// Who sends it and to whom, and what it carries.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Datagram<'a> {
    pub from: u16,
    pub to: u16,
    pub data: &'a [u8],
}
/// `summed` is that nobody has to look at its sum: it is still to be made, or somebody did.
pub fn udp<'a>(ip: &Ip<'a>, summed: bool) -> Option<Datagram<'a>> {
    let b = ip.data;
    let len = usize::from(word(b, 4)?);
    if len < 8 {
        return None;
    }
    let b = b.get(..len)?;
    let sum = word(b, 6)?;
    if !summed && (sum == 0 && ip.from.is_ipv6() || sum != 0 && Sum::pseudo(ip.from, ip.to, UDP, len).with(b).end() != 0) {
        return None;
    }
    Some(Datagram { from: word(b, 0)?, to: word(b, 2)?, data: &b[8..] })
}

/// Its ports and the segment.
pub fn tcp<'a>(ip: &Ip<'a>, summed: bool) -> Option<(u16, u16, Segment<'a>)> {
    let b = ip.data;
    let head = usize::from(*b.get(12)? >> 4) * 4;
    if head < 20 || !summed && Sum::pseudo(ip.from, ip.to, TCP, b.len()).with(b).end() != 0 {
        return None;
    }
    // All that is read before its options is in these.
    let mut o = b.get(20..head)?;
    let mut s = Segment { seq: long(b, 4)?, ack: long(b, 8)?, flags: b[13], window: word(b, 14)?, size: None, shift: None, data: b.get(head..)? };
    while let Some((kind, rest)) = o.split_first() {
        match kind {
            0 => break,
            1 => o = rest,
            _ => {
                let Some(one) = rest.first().and_then(|len| o.get(2..usize::from(*len))) else { break };
                match (kind, one) {
                    (2, [a, b]) => s.size = Some(u16::from_be_bytes([*a, *b])),
                    (3, [n]) => s.shift = Some(*n),
                    _ => {}
                }
                o = &o[one.len() + 2..];
            }
        }
    }
    Some((word(b, 0)?, word(b, 2)?, s))
}

/// Who asks, with its two addresses, and for whom.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Arp {
    pub asks: bool,
    pub mac: Mac,
    pub from: Ipv4Addr,
    pub to: Ipv4Addr,
}
pub fn arp(b: &[u8]) -> Option<Arp> {
    let b: &[u8; 28] = b.first_chunk()?;
    let op = word(b, 6)?;
    if b[..6] != [0, 1, 8, 0, 6, 4] || !matches!(op, 1 | 2) {
        return None;
    }
    Some(Arp { asks: op == 1, mac: *b[8..].first_chunk()?, from: long(b, 14)?.into(), to: long(b, 24)?.into() })
}

/// Who a frame goes to, who sends it, and what it carries.
#[derive(Clone, Copy, Debug)]
pub struct Ends {
    pub to: Mac,
    pub by: Mac,
    pub ip_from: IpAddr,
    pub ip_to: IpAddr,
}

pub fn frame(to: Mac, by: Mac, kind: u16) -> Vec<u8> {
    [&to[..], &by[..], &kind.to_be_bytes()].concat()
}
pub fn arp_frame(to: Mac, answers: bool, by: Mac, from: Ipv4Addr, whose: Mac, whom: Ipv4Addr) -> Vec<u8> {
    let mut out = frame(to, by, ARP);
    out.extend([0, 1, 8, 0, 6, 4, 0, 1 + u8::from(answers)]);
    out.extend(by);
    out.extend(from.octets());
    out.extend(whose);
    out.extend(whom.octets());
    out
}

/// How a packet of IP is, besides who and what.
#[derive(Clone, Copy, Debug)]
pub struct Way {
    pub proto: u8,
    pub ttl: u8,
    pub tos: u8,
    pub ident: u16,
}

/// The head of a packet with so many bytes behind, or of one of its pieces.
pub fn ip_head(out: &mut Vec<u8>, e: &Ends, w: &Way, len: usize, piece: Option<(usize, bool)>) {
    match (e.ip_from, e.ip_to) {
        (IpAddr::V4(from), IpAddr::V4(to)) => {
            let at = out.len();
            let frag = piece.map_or(0, |(at, more)| (at / 8) as u16 | u16::from(more) << 13);
            out.extend([0x45, w.tos]);
            out.extend(((20 + len) as u16).to_be_bytes());
            out.extend(w.ident.to_be_bytes());
            out.extend(frag.to_be_bytes());
            out.extend([w.ttl, w.proto, 0, 0]);
            out.extend(from.octets());
            out.extend(to.octets());
            let sum = Sum::default().with(&out[at..]).end();
            out[at + 10..at + 12].copy_from_slice(&sum.to_be_bytes());
        }
        (from, to) => {
            let six = |a: IpAddr| match a {
                IpAddr::V6(a) => a.octets(),
                IpAddr::V4(a) => a.to_ipv6_mapped().octets(),
            };
            out.extend((6 << 28 | u32::from(w.tos) << 20).to_be_bytes());
            out.extend((len as u16).to_be_bytes());
            out.extend([w.proto, w.ttl]);
            out.extend(six(from));
            out.extend(six(to));
        }
    }
}
fn kind(e: &Ends) -> u16 {
    if e.ip_from.is_ipv4() { IP4 } else { IP6 }
}

/// A whole packet with what is given, whose sum is `sum` bytes after its beginning and has the part of the addresses if it is not of ICMP version 4.
pub fn packet(e: &Ends, w: &Way, body: &[u8], sum: Option<usize>) -> Vec<u8> {
    let mut out = Vec::with_capacity(ETH + 40 + body.len());
    out.extend(frame(e.to, e.by, kind(e)));
    ip_head(&mut out, e, w, body.len(), None);
    let at = out.len();
    out.extend(body);
    if let Some(place) = sum.map(|s| at + s).filter(|p| p + 2 <= out.len()) {
        out[place..place + 2].fill(0);
        let first = if w.proto == ICMP { Sum::default() } else { Sum::pseudo(e.ip_from, e.ip_to, w.proto, body.len()) };
        let n = first.with(&out[at..]).end();
        // In UDP nothing is that there is no sum.
        let n = if n == 0 && w.proto == UDP { 0xffff } else { n };
        out[place..place + 2].copy_from_slice(&n.to_be_bytes());
    }
    out
}

/// A datagram, in as many packets as it needs. One of version 6 that does not fit is lost: nobody but the first who sends one may cut it, and those are cut before.
pub fn datagram(e: &Ends, w: &Way, from: u16, to: u16, data: &[u8], most: usize) -> Vec<Vec<u8>> {
    let mut body = Vec::with_capacity(8 + data.len());
    body.extend(from.to_be_bytes());
    body.extend(to.to_be_bytes());
    body.extend(((8 + data.len()) as u16).to_be_bytes());
    body.extend([0, 0]);
    body.extend(data);
    let all = packet(e, w, &body, Some(6));
    let head = if e.ip_from.is_ipv4() { 20 } else { 40 };
    if head + body.len() <= most {
        return vec![all];
    }
    let body = &all[ETH + head..];
    if head == 40 {
        // RFC 8200, 4.5: a head of its own before each piece.
        let step = (most - 48) & !7;
        let pieces = body.chunks(step).enumerate().map(|(n, part)| {
            let mut out = frame(e.to, e.by, IP6);
            ip_head(&mut out, e, &Way { proto: 44, ..*w }, 8 + part.len(), None);
            out.extend([w.proto, 0]);
            out.extend(((n * step) as u16 | u16::from((n + 1) * step < body.len())).to_be_bytes());
            out.extend(u32::from(w.ident).to_be_bytes());
            out.extend(part);
            out
        });
        return pieces.collect();
    }
    let step = (most - 20) & !7;
    let pieces = body.chunks(step).enumerate().map(|(n, part)| {
        let mut out = frame(e.to, e.by, IP4);
        ip_head(&mut out, e, w, part.len(), Some((n * step, (n + 1) * step < body.len())));
        out.extend(part);
        out
    });
    pieces.collect()
}

/// A segment. With `later`, its sum has only the part of the addresses, and somebody else puts the rest. Gives where the TCP begins, and where its data does.
pub fn segment(e: &Ends, w: &Way, from: u16, to: u16, s: &Out, size: u16, later: bool) -> (Vec<u8>, usize, usize) {
    let len: usize = s.data.iter().map(|d| d.len()).sum();
    let mut options = Vec::with_capacity(8);
    if s.size.is_some() {
        options.extend([2, 4]);
        options.extend(size.to_be_bytes());
    }
    if let Some(n) = s.shift {
        options.extend([1, 3, 3, n]);
    }
    let head = 20 + options.len();
    let mut out = Vec::with_capacity(ETH + 40 + head + len);
    out.extend(frame(e.to, e.by, kind(e)));
    ip_head(&mut out, e, w, head + len, None);
    let at = out.len();
    out.extend(from.to_be_bytes());
    out.extend(to.to_be_bytes());
    out.extend(s.seq.to_be_bytes());
    out.extend(s.ack.to_be_bytes());
    out.extend([(head as u8 / 4) << 4, s.flags]);
    out.extend(s.window.to_be_bytes());
    out.extend([0; 4]);
    out.extend(options);
    out.extend(s.data[0]);
    out.extend(s.data[1]);
    let first = Sum::pseudo(e.ip_from, e.ip_to, TCP, head + len);
    let sum = if later { first.folded() } else { first.with(&out[at..]).end() };
    out[at + 16..at + 18].copy_from_slice(&sum.to_be_bytes());
    (out, at, at + head)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ends(six: bool) -> Ends {
        let a = |n: u8| if six { IpAddr::V6(Ipv6Addr::from(0xfec0 << 112 | u128::from(n))) } else { IpAddr::V4([10, 0, 2, n].into()) };
        Ends { to: [1; 6], by: [2; 6], ip_from: a(2), ip_to: a(15) }
    }
    const WAY: Way = Way { proto: UDP, ttl: 64, tos: 0, ident: 9 };

    #[test]
    fn sums() {
        // The example of RFC 1071.
        assert_eq!(Sum::default().with(&[0, 1, 0xf2, 3, 0xf4, 0xf5, 0xf6, 0xf7]).folded(), 0xddf2);
        let all: Vec<u8> = (0..=255).cycle().take(1001).collect();
        let slow = all.chunks(2).map(|c| u64::from(c[0]) << 8 | u64::from(*c.get(1).unwrap_or(&0))).sum();
        assert_eq!(Sum::default().with(&all).folded(), Sum(slow).folded());
        assert_eq!(Sum::default().with(&[0xff; 65536]).folded(), 0xffff);
    }

    #[test]
    fn datagrams_go_and_come() {
        for six in [false, true] {
            let e = ends(six);
            let all = datagram(&e, &WAY, 53, 1000, b"hello", 1500);
            let ip = if six { ip6(&all[0][ETH..]) } else { ip4(&all[0][ETH..]) }.unwrap();
            assert_eq!((ip.from, ip.to, ip.ttl, ip.piece), (e.ip_from, e.ip_to, 64, None));
            assert_eq!(udp(&ip, false), Some(Datagram { from: 53, to: 1000, data: b"hello" }));
            let mut bad = all[0].clone();
            *bad.last_mut().unwrap() ^= 1;
            let ip = if six { ip6(&bad[ETH..]) } else { ip4(&bad[ETH..]) }.unwrap();
            assert!(udp(&ip, false).is_none() && udp(&ip, true).is_some());
            let many = datagram(&e, &WAY, 53, 1000, &[7; 4000], 1500);
            assert!(many.len() == 3 && many.iter().all(|p| p.len() <= 1514));
        }
        let many = datagram(&ends(false), &WAY, 1, 2, &[7; 4000], 1500);
        let at: Vec<_> = many.iter().map(|p| ip4(&p[ETH..]).unwrap().piece.unwrap()).map(|p| (p.at, p.more, p.ident)).collect();
        assert_eq!(at, [(0, true, 9), (1480, true, 9), (2960, false, 9)]);
    }

    #[test]
    fn segments_go_and_come() {
        for six in [false, true] {
            let e = ends(six);
            let out = Out { seq: 5, ack: 6, flags: 18, window: 77, size: Some(0), shift: Some(4), data: [b"ab", b"cde"] };
            let (all, at, data) = segment(&e, &Way { proto: TCP, ..WAY }, 80, 2000, &out, 1460, false);
            assert_eq!(&all[data..], b"abcde");
            let ip = if six { ip6(&all[ETH..]) } else { ip4(&all[ETH..]) }.unwrap();
            let (a, b, s) = tcp(&ip, false).unwrap();
            assert_eq!((a, b, s.seq, s.ack, s.flags, s.window, s.size, s.shift, s.data), (80, 2000, 5, 6, 18, 77, Some(1460), Some(4), &b"abcde"[..]));
            // One whose sum is left for later: what is missing is that of the rest.
            let (mut later, ..) = segment(&e, &Way { proto: TCP, ..WAY }, 80, 2000, &out, 1460, true);
            let sum = Sum::default().with(&later[at..]).end();
            later[at + 16..at + 18].copy_from_slice(&sum.to_be_bytes());
            assert_eq!(later, all);
        }
    }

    /// Whatever comes, it is read without going beyond.
    #[test]
    fn anything_comes() {
        let e = ends(false);
        let good = segment(&e, &Way { proto: TCP, ..WAY }, 80, 2000, &Out { size: Some(0), shift: Some(4), data: [b"abc", b""], ..Out::default() }, 1460, false).0;
        let mut n = 1u32;
        for len in 0..good.len() {
            let _ = (ip4(&good[ETH.min(len)..len]), ip6(&good[ETH.min(len)..len]), arp(&good[ETH.min(len)..len]));
        }
        for _ in 0..200_000 {
            let mut b = good[ETH..].to_vec();
            for _ in 0..3 {
                n = n.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let at = (n >> 8) as usize % b.len();
                b[at] = n as u8;
            }
            b.truncate((n >> 4) as usize % (b.len() + 1));
            // With its sum right, more of it is looked at.
            if b.len() >= 20 {
                b[10..12].fill(0);
                let head = (usize::from(b[0] & 15) * 4).clamp(20, b.len());
                let sum = Sum::default().with(&b[..head]).end();
                b[10..12].copy_from_slice(&sum.to_be_bytes());
            }
            for ip in [ip4(&b), ip6(&b)].into_iter().flatten() {
                let _ = (tcp(&ip, true), udp(&ip, true), tcp(&ip, false));
            }
        }
    }
}
