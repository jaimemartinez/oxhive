//! Reads the headers of a frame and nothing else. They come from machines, so nothing is believed of their sizes.

use crate::proto::{Pair, Reply, Service};
use std::net::Ipv4Addr;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Said {
    /// One that begins, from who calls to whom is called.
    Call,
    Answer(Reply),
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn ip_at(b: &[u8], at: usize) -> Option<Ipv4Addr> {
    Some(<[u8; 4]>::try_from(b.get(at..at + 4)?).ok()?.into())
}

/// Where what is inside of Ethernet begins, and its type, after up to two labels of VLAN.
fn inside(b: &[u8]) -> Option<(usize, u16)> {
    let mut at = 12;
    for _ in 0..3 {
        match u16_at(b, at)? {
            0x8100 | 0x88a8 => at += 4,
            t => return Some((at + 2, t)),
        }
    }
    None
}

struct Packet<'a> {
    from: Ipv4Addr,
    to: Ipv4Addr,
    protocol: u8,
    body: &'a [u8],
}

fn ipv4(b: &[u8]) -> Option<Packet<'_>> {
    let first = *b.first()?;
    let size = usize::from(first & 15) * 4;
    // Only the first part of one that was divided has ports.
    if first >> 4 != 4 || size < 20 || u16_at(b, 6)? & 0x1fff != 0 {
        return None;
    }
    Some(Packet { from: ip_at(b, 12)?, to: ip_at(b, 16)?, protocol: *b.get(9)?, body: b.get(size..)? })
}

/// What a frame is for this pair, if it is anything.
pub fn read(frame: &[u8], pair: &Pair) -> Option<Said> {
    let (at, 0x0800) = inside(frame)? else { return None };
    let p = ipv4(&frame[at..])?;
    let is = |want: Option<Ipv4Addr>, ip| want.is_none_or(|w| w == ip);
    let (goes, comes) = (is(pair.from, p.from) && is(pair.to, p.to), is(pair.from, p.to) && is(pair.to, p.from));
    match (pair.service, p.protocol) {
        (Service::Tcp(port), 6) => {
            let flags = *p.body.get(13)?;
            let (syn, rst, ack) = (flags & 2 != 0, flags & 4 != 0, flags & 16 != 0);
            if goes && syn && !ack && u16_at(p.body, 2)? == port {
                Some(Said::Call)
            } else if comes && u16_at(p.body, 0)? == port && (rst || syn && ack) {
                Some(Said::Answer(if rst { Reply::Refused } else { Reply::Yes }))
            } else {
                None
            }
        }
        (Service::Udp(port), 17) if goes && u16_at(p.body, 2)? == port => Some(Said::Call),
        (Service::Udp(port), 17) if comes && u16_at(p.body, 0)? == port => Some(Said::Answer(Reply::Yes)),
        // Unreachable, with the beginning of what was sent.
        (Service::Udp(port), 1) if comes && p.body.first() == Some(&3) => {
            let sent = ipv4(p.body.get(8..)?)?;
            (sent.protocol == 17 && is(pair.to, sent.to) && u16_at(sent.body, 2)? == port).then_some(Said::Answer(Reply::Refused))
        }
        (Service::Icmp, 1) if goes && p.body.first() == Some(&8) => Some(Said::Call),
        (Service::Icmp, 1) if comes && p.body.first() == Some(&0) => Some(Said::Answer(Reply::Yes)),
        _ => None,
    }
}

/// Asks a machine whether an address is its own as whoever is about to take one does (RFC 5227), with no address of
/// origin, so nobody learns anything false from it.
pub fn who_has(from: [u8; 6], ip: Ipv4Addr) -> [u8; 42] {
    let mut f = [0; 42];
    f[..6].fill(0xff);
    f[6..12].copy_from_slice(&from);
    f[12..22].copy_from_slice(&[8, 6, 0, 1, 8, 0, 6, 4, 0, 1]);
    f[22..28].copy_from_slice(&from);
    f[38..].copy_from_slice(&ip.octets());
    f
}

pub fn has_it(frame: &[u8], ip: Ipv4Addr) -> bool {
    inside(frame).is_some_and(|(at, t)| t == 0x0806 && u16_at(frame, at + 6) == Some(2) && ip_at(frame, at + 14) == Some(ip))
}

/// Whether it is of the machine with that address: a switch also sends to every card what is for one that it has not
/// heard yet, and that is of others. What is for everybody it was going to see anyway.
pub fn is_of(frame: &[u8], mac: [u8; 6]) -> bool {
    frame.len() >= 14 && (frame[..6] == mac || frame[6..12] == mac || frame[0] & 1 == 1)
}

/// How much of a frame is headers: what comes after them is what people say. Of what is not known, only its Ethernet.
pub fn headers(frame: &[u8]) -> usize {
    let Some((at, kind)) = inside(frame) else { return frame.len().min(14) };
    let transport = |protocol: u8, start: usize| match protocol {
        6 => start + frame.get(start + 12).map_or(20, |b| usize::from(b >> 4).max(5) * 4),
        17 | 1 | 58 => start + 8,
        _ => start,
    };
    let end = match kind {
        0x0800 => {
            let size = frame.get(at).map_or(20, |b| usize::from(b & 15).max(5) * 4);
            let later = u16_at(frame, at + 6).is_none_or(|f| f & 0x1fff != 0);
            if later { at + size } else { transport(frame.get(at + 9).copied().unwrap_or(0), at + size) }
        }
        0x86dd => transport(frame.get(at + 6).copied().unwrap_or(0), at + 40),
        0x0806 => at + 28,
        _ => at,
    };
    end.min(frame.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(from: [u8; 4], to: [u8; 4], protocol: u8, body: &[u8]) -> Vec<u8> {
        let mut f = vec![0; 12];
        f.extend([8, 0, 0x45, 0, 0, 0, 0, 0, 0, 0, 64, protocol, 0, 0]);
        f.extend(from);
        f.extend(to);
        f.extend(body);
        f
    }

    fn tcp(from: u16, to: u16, flags: u8) -> Vec<u8> {
        let mut b = vec![0; 20];
        b[..2].copy_from_slice(&from.to_be_bytes());
        b[2..4].copy_from_slice(&to.to_be_bytes());
        (b[12], b[13]) = (0x50, flags);
        b.extend(b"secret");
        b
    }

    const A: [u8; 4] = [10, 0, 0, 1];
    const B: [u8; 4] = [10, 0, 0, 2];

    fn pair(service: Service) -> Pair {
        Pair { from_card: None, to_card: None, from: Some(A.into()), to: Some(B.into()), service }
    }

    #[test]
    fn a_call_and_what_is_answered_are_told_apart() {
        let p = pair(Service::Tcp(80));
        assert_eq!(read(&frame(A, B, 6, &tcp(4000, 80, 2)), &p), Some(Said::Call));
        assert_eq!(read(&frame(B, A, 6, &tcp(80, 4000, 18)), &p), Some(Said::Answer(Reply::Yes)));
        assert_eq!(read(&frame(B, A, 6, &tcp(80, 4000, 20)), &p), Some(Said::Answer(Reply::Refused)));
        // Of a connection that had begun, of another port, and the other way round.
        for f in [frame(A, B, 6, &tcp(4000, 80, 16)), frame(A, B, 6, &tcp(4000, 81, 2)), frame(B, A, 6, &tcp(4000, 80, 2)), frame([10, 0, 0, 3], B, 6, &tcp(4000, 80, 2))] {
            assert_eq!(read(&f, &p), None);
        }
        let anyone = Pair { from: None, ..p };
        assert_eq!(read(&frame([10, 0, 0, 3], B, 6, &tcp(4000, 80, 2)), &anyone), Some(Said::Call));
        let u = pair(Service::Udp(53));
        assert_eq!(read(&frame(A, B, 17, &[1, 1, 0, 53, 0, 8, 0, 0]), &u), Some(Said::Call));
        let sent = &frame(A, B, 17, &[1, 1, 0, 53, 0, 8, 0, 0])[14..];
        assert_eq!(read(&frame(B, A, 1, &[&[3, 3, 0, 0, 0, 0, 0, 0], sent].concat()), &u), Some(Said::Answer(Reply::Refused)));
        assert_eq!(read(&frame(B, A, 1, &[0; 8]), &pair(Service::Icmp)), Some(Said::Answer(Reply::Yes)));
    }

    #[test]
    fn only_headers_are_kept() {
        let f = frame(A, B, 6, &tcp(4000, 80, 24));
        assert_eq!(&f[headers(&f)..], b"secret");
        let f = frame(A, B, 17, b"\x01\x01\x00\x35\x00\x0e\x00\x00secret");
        assert_eq!(&f[headers(&f)..], b"secret");
        // What nobody here understands could be anything.
        let f = frame(A, B, 200, b"secret");
        assert_eq!(&f[headers(&f)..], b"secret");
        let mut later = frame(A, B, 6, b"secret and more of what was being said");
        later[21] = 9;
        assert_eq!(headers(&later), 34);
        assert_eq!(headers(&[&[0; 12][..], &[0x12, 0x34], b"secret"].concat()), 14);
    }

    #[test]
    fn who_has_an_address_is_asked_without_saying_anything_false() {
        let q = who_has([2, 0, 0, 0, 0, 9], B.into());
        assert_eq!((&q[28..32], &q[38..]), (&[0; 4][..], &B[..]));
        assert!(!has_it(&q, B.into()));
        let mut a = q;
        a[21] = 2;
        a[28..32].copy_from_slice(&B);
        assert!(has_it(&a, B.into()) && !has_it(&a, A.into()));
    }

    #[test]
    fn what_is_of_others_is_told_apart() {
        let f = |to: u8, from: u8| [&[to, 0, 0, 0, 0, 1, from, 0, 0, 0, 0, 1][..], &[8, 0]].concat();
        let me = [2, 0, 0, 0, 0, 1];
        assert!(is_of(&f(2, 4), me) && is_of(&f(4, 2), me) && is_of(&f(1, 4), me));
        assert!(!is_of(&f(4, 6), me) && !is_of(&f(2, 4)[..13], me));
    }

    #[test]
    fn no_frame_however_short_breaks_it() {
        let p = [Service::Tcp(80), Service::Udp(53), Service::Icmp].map(pair);
        for protocol in [1, 6, 17, 58] {
            for first in [0x40, 0x45, 0x4f, 0x65] {
                let mut f = frame(A, B, protocol, &tcp(80, 80, 255));
                f[14] = first;
                for n in 0..=f.len() {
                    for p in &p {
                        let _ = read(&f[..n], p);
                    }
                    assert!(headers(&f[..n]) <= n && !has_it(&f[..n], B.into()));
                }
            }
        }
    }
}
