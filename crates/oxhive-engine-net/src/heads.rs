// Public: IEEE 802.3; RFC 791, RFC 8200, RFC 9293, RFC 768; IEEE 802.1Q
//! Where the headers of a packet are. Whoever wrote the packet is not trusted: every length is looked at, and what does not fit is not there.

/// What goes inside of IP.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Carried {
    Tcp,
    Udp,
    Sctp,
    /// Another one, or a fragment that is not the first.
    Other(u8),
}

/// The header of IP, by its version.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ip {
    V4,
    V6 {
        /// Where the source and the destination are that count with extensions: that of the home and that of the last route, if they are there.
        from: usize,
        to: usize,
        /// It has headers between its own and what it carries.
        extended: bool,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Heads {
    /// After the tags of VLAN.
    pub kind: u16,
    pub tags: u8,
    /// Where what goes after the addresses, the tags and the kind begins.
    pub inside: usize,
    pub ip: Option<IpHead>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct IpHead {
    pub ip: Ip,
    pub at: usize,
    /// Where its header ends, with its extensions, and the packet of IP. What is after `end` only fills.
    pub data: usize,
    pub end: usize,
    pub carried: Carried,
    /// A piece of a bigger one.
    pub fragment: bool,
    /// Where the number of what it carries is written.
    pub link: usize,
}

pub const TAG: u16 = 0x8100;
pub const DOUBLE: u16 = 0x88a8;
pub const IPV4: u16 = 0x0800;
pub const IPV6: u16 = 0x86dd;

/// Two bytes, the highest first. What is out of the packet is 0.
pub fn word(p: &[u8], at: usize) -> u16 {
    match p.get(at..).and_then(|p| p.first_chunk::<2>()) {
        Some(b) => u16::from_be_bytes(*b),
        None => 0,
    }
}
pub fn long(p: &[u8], at: usize) -> u32 {
    u32::from(word(p, at)) << 16 | u32::from(word(p, at.saturating_add(2)))
}
/// Nothing, if it does not fit.
pub fn put(p: &mut [u8], at: usize, bytes: &[u8]) {
    if let Some(to) = at.checked_add(bytes.len()).and_then(|end| p.get_mut(at..end)) {
        to.copy_from_slice(bytes);
    }
}

fn carried(n: u8) -> Carried {
    match n {
        6 => Carried::Tcp,
        17 => Carried::Udp,
        132 => Carried::Sctp,
        n => Carried::Other(n),
    }
}

impl Heads {
    pub fn of(p: &[u8]) -> Heads {
        Heads::read(p, false)
    }
    /// Of one that is still to be cut: its length is that of the packet, whatever it says.
    pub fn of_whole(p: &[u8]) -> Heads {
        Heads::read(p, true)
    }
    fn read(p: &[u8], whole: bool) -> Heads {
        let (mut at, mut tags) = (12, 0);
        // More than two tags are of nobody.
        while tags < 2 && matches!(word(p, at), TAG | DOUBLE) {
            at += 4;
            tags += 1;
        }
        let kind = word(p, at);
        let inside = at + 2;
        let ip = match kind {
            IPV4 => v4(p, inside, whole),
            IPV6 => v6(p, inside, whole),
            _ => None,
        };
        Heads { kind, tags, inside, ip }
    }
}

/// A packet of IPv4 that begins at `at`.
fn v4(p: &[u8], at: usize, whole: bool) -> Option<IpHead> {
    let head = p.get(at..)?;
    let first = *head.first()?;
    let len = usize::from(first & 15) * 4;
    if first >> 4 != 4 || len < 20 || head.len() < len {
        return None;
    }
    let all = usize::from(word(head, 2));
    // One that says 0 is of whoever left it to be cut: it goes to the end.
    let all = if all == 0 || whole { head.len() } else { all };
    if all < len || all > head.len() {
        return None;
    }
    let piece = word(head, 6);
    let inner = if piece & 0x1fff == 0 { carried(head[9]) } else { Carried::Other(head[9]) };
    Some(IpHead { ip: Ip::V4, at, data: at + len, end: at + all, carried: inner, fragment: piece & 0x3fff != 0, link: at + 9 })
}

fn v6(p: &[u8], at: usize, whole: bool) -> Option<IpHead> {
    let head = p.get(at..)?;
    if head.len() < 40 || head[0] >> 4 != 6 {
        return None;
    }
    let all = match usize::from(word(head, 4)) {
        n if n == 0 || whole => head.len(),
        n => n + 40,
    };
    let head = head.get(..all)?;
    let (mut from, mut to) = (at + 8, at + 24);
    let (mut next, mut here, mut fragment, mut later) = (head[6], 40, false, false);
    let mut link = 6;
    // Each one takes 8 bytes at least, so this ends with the packet.
    while let Some(e) = head.get(here..).filter(|e| e.len() >= 8) {
        let len = match next {
            0 | 43 | 60 | 135 => (usize::from(e[1]) + 1) * 8,
            44 => 8,
            51 => (usize::from(e[1]) + 2) * 4,
            _ => break,
        };
        let e = e.get(..len)?;
        match next {
            // The route to a home (RFC 6275): one address, still to be reached.
            43 if e[2] == 2 && e[3] == 1 && len == 24 => to = at + here + 8,
            60 => from = home(e).map_or(from, |n| at + here + n),
            44 => {
                fragment |= word(e, 2) & 0xfff9 != 0;
                later |= word(e, 2) & 0xfff8 != 0;
            }
            _ => {}
        }
        next = e[0];
        link = here;
        here += len;
    }
    let inner = if later { Carried::Other(next) } else { carried(next) };
    Some(IpHead { ip: Ip::V6 { from, to, extended: here > 40 }, at, data: at + here, end: at + all, carried: inner, fragment, link: at + link })
}

/// Where the address of its home is, among the options for the destination.
fn home(e: &[u8]) -> Option<usize> {
    let mut at = 2;
    while at + 1 < e.len() {
        match (e[at], usize::from(e[at + 1])) {
            (0, _) => at += 1,
            (0xc9, 16) if at + 18 <= e.len() => return Some(at + 2),
            (_, len) => at += 2 + len,
        }
    }
    None
}

impl IpHead {
    /// The first byte after the header of what it carries, if all of that header is there.
    pub fn after(&self, p: &[u8]) -> Option<usize> {
        let end = self.data
            + match self.carried {
                Carried::Udp => 8,
                Carried::Sctp => 12,
                Carried::Tcp => {
                    let n = usize::from(p.get(self.data + 12)? >> 4) * 4;
                    if n < 20 {
                        return None;
                    }
                    n
                }
                Carried::Other(_) => return None,
            };
        (end <= self.end).then_some(end)
    }
}
