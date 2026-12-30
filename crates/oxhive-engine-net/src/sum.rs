// Public: RFC 1071, RFC 791, RFC 768, RFC 9293, RFC 8200, RFC 9260
//! The sums of a packet.
use crate::heads::{Carried, Heads, Ip, IpHead, word};

/// Adds more bytes to a sum that is not finished. They begin at an even place.
pub fn add(sum: u64, bytes: &[u8]) -> u64 {
    let (words, rest) = bytes.as_chunks::<4>();
    let mut n = sum;
    for w in words {
        // 2^32 of them would be needed to go over.
        n += u64::from(u32::from_be_bytes(*w));
    }
    let mut last = [0; 4];
    last[..rest.len()].copy_from_slice(rest);
    n + u64::from(u32::from_be_bytes(last))
}
/// What goes in the header.
pub fn end(sum: u64) -> u16 {
    let mut n = sum;
    while n > 0xffff {
        n = (n & 0xffff) + (n >> 16);
    }
    !(n as u16)
}

/// What TCP and UDP add of the header of IP.
pub fn above(p: &[u8], ip: &IpHead, number: u8, len: usize) -> u64 {
    let (from, to, size) = match ip.ip {
        Ip::V4 => (ip.at + 12, ip.at + 16, 4),
        Ip::V6 { from, to, .. } => (from, to, 16),
    };
    let of = |at: usize| p.get(at..at + size).unwrap_or(&[]);
    add(add(len as u64 + u64::from(number), of(from)), of(to))
}

/// Puts the sum of the header of IPv4.
pub fn put_v4(p: &mut [u8], ip: &IpHead) {
    if ip.ip != Ip::V4 {
        return;
    }
    if let Some(head) = p.get_mut(ip.at..ip.data) {
        head[10..12].fill(0);
        let sum = end(add(0, head));
        head[10..12].copy_from_slice(&sum.to_be_bytes());
    }
}
/// Puts the whole sum of what `ip` carries, whatever there was.
pub fn put_carried(p: &mut [u8], ip: &IpHead) {
    let (number, at) = match ip.carried {
        Carried::Tcp => (6, 16),
        Carried::Udp => (17, 6),
        Carried::Sctp | Carried::Other(_) => return,
    };
    let above = above(p, ip, number, ip.end - ip.data);
    let Some(part) = p.get_mut(ip.data..ip.end).filter(|b| b.len() >= at + 2) else { return };
    part[at..at + 2].fill(0);
    let mut sum = end(add(above, part));
    // In UDP 0 says that there is none.
    if sum == 0 && number == 17 {
        sum = 0xffff;
    }
    part[at..at + 2].copy_from_slice(&sum.to_be_bytes());
}
/// Of all from `start` to the end, at `start + at`, where there is already what the header of IP adds.
pub fn finish(p: &mut [u8], start: u16, at: u16) {
    let Some(part) = p.get_mut(usize::from(start)..) else { return };
    let at = usize::from(at);
    if at + 2 > part.len() {
        return;
    }
    let mut sum = end(add(0, part));
    // Only UDP has its sum there.
    if sum == 0 && at == 6 {
        sum = 0xffff;
    }
    part[at..at + 2].copy_from_slice(&sum.to_be_bytes());
}

/// Whether each sum is right; `None` if there is nothing to look at.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Right {
    pub ip: Option<bool>,
    pub carried: Option<bool>,
}

impl Right {
    pub fn of(p: &[u8], heads: &Heads) -> Right {
        let Some(ip) = &heads.ip else { return Right::default() };
        let head = p.get(ip.at..ip.data).filter(|_| ip.ip == Ip::V4).map(|h| end(add(0, h)) == 0);
        let part = p.get(ip.data..ip.end).unwrap_or(&[]);
        let sum = |number| end(add(above(p, ip, number, part.len()), part)) == 0;
        let carried = match ip.carried {
            _ if ip.fragment => None,
            Carried::Tcp if part.len() >= 20 => Some(sum(6)),
            // A datagram of IPv4 may have none.
            Carried::Udp if part.len() >= 8 && word(part, 6) != 0 => Some(sum(17)),
            Carried::Sctp if part.len() >= 12 => Some(sctp(part) == part[8..12]),
            _ => None,
        };
        Right { ip: head, carried }
    }
}

/// The sum of a packet of SCTP, that is a CRC-32C, as it goes in its bytes 8 to 11. They count as zeros.
pub fn sctp(part: &[u8]) -> [u8; 4] {
    let mut crc = u32::MAX;
    for (n, b) in part.iter().enumerate() {
        let b = if (8..12).contains(&n) { 0 } else { *b };
        crc = crc >> 8 ^ CASTAGNOLI[usize::from(crc as u8 ^ b)];
    }
    (!crc).to_le_bytes()
}

const fn table(polynomial: u32) -> [u32; 256] {
    let mut out = [0; 256];
    let mut n = 0;
    while n < 256 {
        let mut c = n as u32;
        let mut bit = 0;
        while bit < 8 {
            c = if c & 1 == 1 { c >> 1 ^ polynomial } else { c >> 1 };
            bit += 1;
        }
        out[n] = c;
        n += 1;
    }
    out
}
static CASTAGNOLI: [u32; 256] = table(0x82f6_3b78);
static ETHERNET: [u32; 256] = table(0xedb8_8320);

/// The CRC of Ethernet before its last turn, the lowest bit first. What goes at the end of a packet is `(!crc(p)).to_le_bytes()`.
pub fn crc(p: &[u8]) -> u32 {
    p.iter().fold(u32::MAX, |c, b| c >> 8 ^ ETHERNET[usize::from(c as u8 ^ b)])
}
/// The same with the highest bit first: its 6 highest bits are the place of a group in the tables of 64 bits of many cards.
pub fn crc_high(p: &[u8]) -> u32 {
    crc(p).reverse_bits()
}
