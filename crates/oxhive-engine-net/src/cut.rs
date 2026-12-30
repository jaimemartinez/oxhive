// Public: RFC 791, RFC 8200, RFC 9293, RFC 768, RFC 3168; VirtIO 1.3, 5.1.6 (what is left to be done with a packet)
//! Does what is left to do with a packet, for whoever cannot: its sum, and the pieces in which it goes.
use crate::heads::{Carried, Heads, Ip, IpHead, long, put, word};
use crate::sum;
use oxhive_engine_base::{Cut, Cutting, Work};

/// A packet that is given piece by piece. Its bytes are apart, and have to be the same ones each time.
#[derive(Clone, Debug)]
pub struct Cutter(What);

#[derive(Clone, Debug)]
enum What {
    Ready,
    Sum(u16, u16),
    Pieces { ip: IpHead, kind: Cutting, head: usize, size: usize, n: usize, sum: [u8; 2] },
}

/// What takes the header of a fragment of IPv6.
const FRAGMENT: usize = 8;

impl Cutter {
    /// `None` if that cannot be done with this packet: it is lost, as the kernel would do with it.
    pub fn new(p: &[u8], work: &Work) -> Option<Cutter> {
        let Some(cut) = &work.cut else {
            return Some(Cutter(match work.sum {
                None => What::Ready,
                Some((from, at)) if usize::from(from) + usize::from(at) + 2 <= p.len() => What::Sum(from, at),
                Some(_) => return None,
            }));
        };
        let ip = Heads::of_whole(p).ip.filter(|ip| !ip.fragment)?;
        let fits = match cut.kind {
            Cutting::Tcp4 => ip.ip == Ip::V4 && ip.carried == Carried::Tcp,
            Cutting::Tcp6 => ip.ip != Ip::V4 && ip.carried == Carried::Tcp,
            Cutting::Udp | Cutting::Fragments => ip.carried == Carried::Udp,
        };
        let after = ip.after(p).filter(|_| fits)?;
        let mut size = usize::from(cut.size);
        let head = if cut.kind == Cutting::Fragments {
            size &= !7;
            ip.data
        } else {
            after
        };
        // The length of a packet of IP has 16 bits; that of IPv6 does not count its own header.
        size = size.min(0xffff_usize.saturating_sub(head - ip.at + FRAGMENT) & !7);
        if size == 0 {
            return None;
        }
        let mut whole = [0; 2];
        if cut.kind == Cutting::Fragments {
            let part = p.get(ip.data..ip.end)?;
            let len = u16::try_from(part.len()).ok()?;
            // Without what is in the place of the sum and of the length, which is said again.
            let n = sum::above(p, &ip, 17, len.into()) + u64::from(word(part, 0)) + u64::from(word(part, 2)) + u64::from(len);
            let n = sum::end(sum::add(n, &part[8..]));
            whole = (if n == 0 { 0xffff } else { n }).to_be_bytes();
        }
        Some(Cutter(What::Pieces { ip, kind: cut.kind, head, size, n: 0, sum: whole }))
    }

    /// Whether the packet goes as it is.
    pub fn is_ready(&self) -> bool {
        matches!(self.0, What::Ready)
    }

    /// The one of now, in the place of what `out` had. Asked again it gives the same.
    pub fn piece(&self, p: &[u8], out: &mut Vec<u8>) {
        out.clear();
        match &self.0 {
            What::Ready => out.extend_from_slice(p),
            What::Sum(from, at) => {
                out.extend_from_slice(p);
                sum::finish(out, *from, *at);
            }
            What::Pieces { ip, kind, head, size, n, sum: whole } => {
                let from = head + n * size;
                let to = (from + size).min(p.len());
                let (Some(heads), Some(data)) = (p.get(..*head), p.get(from..to)) else { return };
                out.extend_from_slice(heads);
                let (first, last) = (*n == 0, to == p.len());
                let mut ip = *ip;
                if *kind == Cutting::Fragments {
                    let place = (n * size) as u16;
                    if ip.ip == Ip::V4 {
                        // In units of 8 bytes, and whether there are more.
                        put(out, ip.at + 6, &(place >> 3 | if last { 0 } else { 0x2000 }).to_be_bytes());
                    } else {
                        let next = std::mem::replace(&mut out[ip.link], 44);
                        // Its number comes of what it carries: it has only to be another one for the next packet.
                        let id = long(p, ip.data).rotate_left(16) ^ u32::from(u16::from_be_bytes(*whole)) ^ long(p, head + FRAGMENT);
                        let [a, b] = (place | u16::from(!last)).to_be_bytes();
                        out.extend_from_slice(&[next, 0, a, b]);
                        out.extend_from_slice(&id.to_be_bytes());
                    }
                    let begins = out.len();
                    out.extend_from_slice(data);
                    if first {
                        put(out, begins + 4, &((p.len() - ip.data) as u16).to_be_bytes());
                        put(out, begins + 6, whole);
                    }
                } else {
                    out.extend_from_slice(data);
                }
                ip.end = out.len();
                match ip.ip {
                    Ip::V4 => {
                        put(out, ip.at + 2, &((ip.end - ip.at) as u16).to_be_bytes());
                        if *kind != Cutting::Fragments {
                            let id = word(p, ip.at + 4).wrapping_add(*n as u16);
                            put(out, ip.at + 4, &id.to_be_bytes());
                        }
                        sum::put_v4(out, &ip);
                    }
                    Ip::V6 { .. } => put(out, ip.at + 4, &((ip.end - ip.at - 40) as u16).to_be_bytes()),
                }
                match kind {
                    Cutting::Tcp4 | Cutting::Tcp6 => {
                        let number = long(p, ip.data + 4).wrapping_add((n * size) as u32);
                        put(out, ip.data + 4, &number.to_be_bytes());
                        let mut flags = p[ip.data + 13];
                        if !last {
                            // FIN and PSH.
                            flags &= !0x09;
                        }
                        // CWR is said once, also by one that does not know of it.
                        if !first {
                            flags &= !0x80;
                        }
                        out[ip.data + 13] = flags;
                        sum::put_carried(out, &ip);
                    }
                    Cutting::Udp => {
                        put(out, ip.data + 4, &((ip.end - ip.data) as u16).to_be_bytes());
                        sum::put_carried(out, &ip);
                    }
                    Cutting::Fragments => {}
                }
            }
        }
    }

    /// Goes to the next one; false if there are no more.
    pub fn step(&mut self, len: usize) -> bool {
        match &mut self.0 {
            What::Pieces { head, size, n, .. } => {
                *n += 1;
                *head + *n * *size < len
            }
            _ => false,
        }
    }
}

/// Makes a packet that a guest wants cut ready for whoever will cut it, here or in the kernel: with its whole length in its headers, the sum of the one of IP, and in the place of the other sum the part of the addresses.
/// `None` if it cannot be cut: it is not of that kind, or it is longer than IP can say.
pub fn prepare(p: &mut [u8], kind: Cutting, size: u16) -> Option<Work> {
    let ip = Heads::of_whole(p).ip.filter(|ip| !ip.fragment && size > 0)?;
    let head = ip.after(p)?;
    let (number, at) = match (kind, ip.carried) {
        (Cutting::Tcp4 | Cutting::Tcp6, Carried::Tcp) if (kind == Cutting::Tcp4) == (ip.ip == Ip::V4) => (6, 16),
        (Cutting::Udp | Cutting::Fragments, Carried::Udp) => (17, 6),
        _ => return None,
    };
    let len = p.len() - ip.data;
    match ip.ip {
        Ip::V4 => {
            put(p, ip.at + 2, &u16::try_from(p.len() - ip.at).ok()?.to_be_bytes());
            sum::put_v4(p, &ip);
        }
        Ip::V6 { .. } => {
            let len = u16::try_from(p.len() - ip.at - 40).ok()?;
            put(p, ip.at + 4, &len.to_be_bytes());
        }
    }
    if number == 17 {
        put(p, ip.data + 4, &u16::try_from(len).ok()?.to_be_bytes());
    }
    let above = !sum::end(sum::above(p, &ip, number, len));
    put(p, ip.data + at, &above.to_be_bytes());
    // The kernel wants to know of the one that is said only once.
    let ecn = number == 6 && p[ip.data + 13] & 0x80 != 0;
    Some(Work { sum: Some((ip.data as u16, at as u16)), cut: Some(Cut { kind, ecn, head: head as u16, size }), good: false })
}

/// All of it at once: each piece goes to `to`. False if it could not be done.
pub fn done(p: &[u8], work: &Work, mut to: impl FnMut(&[u8])) -> bool {
    let Some(mut cutter) = Cutter::new(p, work) else { return false };
    if cutter.is_ready() {
        to(p);
        return true;
    }
    let mut out = Vec::new();
    loop {
        cutter.piece(p, &mut out);
        to(&out);
        if !cutter.step(p.len()) {
            return true;
        }
    }
}
