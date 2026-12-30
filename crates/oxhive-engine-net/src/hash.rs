// Public: Microsoft, "RSS hashing functions" (the hash of Toeplitz, its kinds and its trials); VirtIO 1.3, 5.1.6.4.3
//! The hash that says to which queue a packet goes, so that those of one conversation go together.
use crate::heads::{Carried, Heads, Ip};

/// What may enter in it. The bits are those of VirtIO.
pub mod kinds {
    pub const IP4: u16 = 1 << 0;
    pub const TCP4: u16 = 1 << 1;
    pub const UDP4: u16 = 1 << 2;
    pub const IP6: u16 = 1 << 3;
    pub const TCP6: u16 = 1 << 4;
    pub const UDP6: u16 = 1 << 5;
    /// With the address of the home and that of the last route.
    pub const IP6_EXTENDED: u16 = 1 << 6;
    pub const TCP6_EXTENDED: u16 = 1 << 7;
    pub const UDP6_EXTENDED: u16 = 1 << 8;
}

/// The bytes of the key that are not there are zeros.
pub fn toeplitz(key: &[u8], input: &[u8]) -> u32 {
    let at = |n: usize| key.get(n).copied().unwrap_or(0);
    let mut window = u32::from_be_bytes([at(0), at(1), at(2), at(3)]);
    let mut hash = 0;
    for (n, b) in input.iter().enumerate() {
        let next = at(n + 4);
        for bit in (0..8).rev() {
            if b >> bit & 1 == 1 {
                hash ^= window;
            }
            window = window << 1 | u32::from(next >> bit & 1);
        }
    }
    hash
}

/// The hash of a packet and which kind it was of those that are `wanted`. `None` if it is of none.
pub fn of(p: &[u8], heads: &Heads, key: &[u8], wanted: u16) -> Option<(u32, u16)> {
    let ip = heads.ip.as_ref()?;
    // The ports are at the beginning of both.
    let ports = p.get(ip.data..ip.data + 4).filter(|_| !ip.fragment && ip.after(p).is_some());
    let one = |kind: u16| Some(kind).filter(|k| wanted & k != 0);
    let with = |tcp: u16, udp: u16| match ip.carried {
        Carried::Tcp => one(tcp).filter(|_| ports.is_some()),
        Carried::Udp => one(udp).filter(|_| ports.is_some()),
        _ => None,
    };
    let (kind, from, to, size) = match ip.ip {
        Ip::V4 => (with(kinds::TCP4, kinds::UDP4).or(one(kinds::IP4))?, ip.at + 12, ip.at + 16, 4),
        Ip::V6 { from, to, extended } => {
            let more = || with(kinds::TCP6_EXTENDED, kinds::UDP6_EXTENDED).or(one(kinds::IP6_EXTENDED));
            match Some(()).filter(|()| extended).and_then(|()| more()) {
                Some(kind) => (kind, from, to, 16),
                None => (with(kinds::TCP6, kinds::UDP6).or(one(kinds::IP6))?, ip.at + 8, ip.at + 24, 16),
            }
        }
    };
    let mut input = [0; 36];
    input[..size].copy_from_slice(p.get(from..from + size)?);
    input[size..2 * size].copy_from_slice(p.get(to..to + size)?);
    let mut len = 2 * size;
    if kind & (kinds::IP4 | kinds::IP6 | kinds::IP6_EXTENDED) == 0 {
        input[len..len + 4].copy_from_slice(ports?);
        len += 4;
    }
    Some((toeplitz(key, &input[..len]), kind))
}
