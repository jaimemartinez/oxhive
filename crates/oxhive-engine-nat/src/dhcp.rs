// Public: RFC 951, RFC 1542, RFC 2131, RFC 2132, RFC 3397, RFC 8415, RFC 8106
//! What a guest asks when it begins: an address, the gateway, the names and the file to start from. With IPv6 it chooses its address by itself, and what is here is the rest.
use crate::config::{Config, Four, Six};
use crate::wire::Mac;
use std::net::Ipv4Addr;
use std::time::{Duration, Instant};

/// So many addresses are given.
const MANY: usize = 16;
const DAY: Duration = Duration::from_secs(86400);
/// An offer that nobody took is of anybody again.
const OFFER: Duration = Duration::from_secs(60);
/// The guest said that somebody else has it.
const TAKEN: Duration = Duration::from_secs(600);
/// Of the answer, with zeros at its end.
const LEN: usize = 548;
const MAGIC: [u8; 4] = [99, 130, 83, 99];

#[derive(Clone, Copy, Debug)]
struct Lease {
    /// `None` for one that nobody may have.
    mac: Option<Mac>,
    until: Instant,
}

pub struct Leases {
    first: u32,
    list: [Option<Lease>; MANY],
}

struct Asked<'a> {
    kind: Option<u8>,
    wants: Option<Ipv4Addr>,
    server: Option<Ipv4Addr>,
    ident: &'a [u8],
    flags: &'a [u8],
    mine: Ipv4Addr,
    relay: &'a [u8],
    mac: Mac,
}
fn asked(b: &[u8]) -> Option<Asked<'_>> {
    // A question, by Ethernet.
    if b.len() < 236 || b[..3] != [1, 1, 6] {
        return None;
    }
    let mut a = Asked { kind: None, wants: None, server: None, ident: &b[4..8], flags: &b[10..12], mine: Ipv4Addr::from(*b[12..].first_chunk::<4>()?), relay: &b[24..28], mac: *b[28..].first_chunk()? };
    let mut o = b.get(236..240).filter(|m| **m == MAGIC).map_or(&[][..], |_| &b[240..]);
    while let Some((kind, rest)) = o.split_first() {
        match kind {
            0 => o = rest,
            255 => break,
            _ => {
                let Some(one) = rest.split_first().and_then(|(len, rest)| rest.get(..usize::from(*len))) else { break };
                let address = <[u8; 4]>::try_from(one).ok().map(Ipv4Addr::from);
                match kind {
                    50 => a.wants = address,
                    53 => a.kind = one.first().copied(),
                    54 => a.server = address,
                    _ => {}
                }
                o = &rest[1 + one.len()..];
            }
        }
    }
    Some(a)
}

/// What is said to the guest, and who has now which address.
type Answer = (Vec<u8>, Option<(Ipv4Addr, Mac)>);

impl Leases {
    pub fn new(four: &Four) -> Leases {
        Leases { first: four.first.into(), list: [None; MANY] }
    }
    fn address(&self, n: usize) -> Ipv4Addr {
        self.first.wrapping_add(n as u32).into()
    }
    /// The place of an address, if it is one that is given in that net.
    fn place(&self, four: &Four, a: Ipv4Addr) -> Option<usize> {
        let n = u32::from(a).wrapping_sub(self.first) as usize;
        (n < MANY && four.has(a) && a != four.host && a != four.dns && a != four.all()).then_some(n)
    }
    fn of(&self, mac: Mac) -> Option<usize> {
        self.list.iter().position(|l| l.is_some_and(|l| l.mac == Some(mac)))
    }
    fn may_have(&self, n: usize, mac: Mac, now: Instant) -> bool {
        self.list[n].is_none_or(|l| l.mac == Some(mac) || l.until <= now)
    }
    fn some(&self, four: &Four, mac: Mac, now: Instant) -> Option<usize> {
        let good = |n: &usize| self.place(four, self.address(*n)).is_some();
        let old = self.of(mac).filter(good);
        old.or_else(|| (0..MANY).filter(good).find(|n| self.list[*n].is_none())).or_else(|| (0..MANY).filter(good).find(|n| self.may_have(*n, mac, now)))
    }
    /// It is of that one, who has no other.
    fn give(&mut self, n: usize, mac: Mac, long: Duration, now: Instant) {
        let until = now + long;
        let until = self.list[n].filter(|l| l.mac == Some(mac)).map_or(until, |l| l.until.max(until));
        for l in &mut self.list {
            *l = l.filter(|l| l.mac != Some(mac));
        }
        self.list[n] = Some(Lease { mac: Some(mac), until });
    }

    pub fn answer(&mut self, c: &Config, four: &Four, b: &[u8], now: Instant) -> Option<Answer> {
        let a = asked(b)?;
        let wants = a.wants.or(Some(a.mine).filter(|m| !m.is_unspecified()));
        let n = match a.kind {
            Some(1) => {
                let asked = wants.and_then(|w| self.place(four, w)).filter(|n| self.may_have(*n, a.mac, now));
                let n = asked.or_else(|| self.some(four, a.mac, now))?;
                self.give(n, a.mac, OFFER, now);
                Some(n)
            }
            Some(3) => {
                // It took that of another.
                if a.server.is_some_and(|s| s != four.host) {
                    if let Some(n) = self.of(a.mac) {
                        self.list[n] = None;
                    }
                    return None;
                }
                let n = match wants {
                    Some(w) => self.place(four, w).filter(|n| self.may_have(*n, a.mac, now)),
                    None => self.some(four, a.mac, now),
                };
                let Some(n) = n else { return Some((refusal(four, &a), None)) };
                self.give(n, a.mac, DAY, now);
                Some(n)
            }
            Some(4) => {
                if let Some(n) = wants.and_then(|w| self.place(four, w)).filter(|n| self.of(a.mac) == Some(*n)) {
                    self.list[n] = Some(Lease { mac: None, until: now + TAKEN });
                }
                return None;
            }
            Some(7) => {
                if let Some(n) = self.of(a.mac).filter(|n| self.address(*n) == a.mine) {
                    self.list[n] = None;
                }
                return None;
            }
            // It has one of its own, and asks for the rest.
            Some(8) if !a.mine.is_unspecified() => None,
            // BOOTP.
            None | Some(0) => {
                let n = self.some(four, a.mac, now)?;
                self.give(n, a.mac, DAY, now);
                Some(n)
            }
            _ => return None,
        };
        let who = n.map(|n| self.address(n));
        Some((said(c, four, &a, who), who.map(|w| (w, a.mac))))
    }

    /// What goes with the machine when it moves: whose each one is, and the seconds that are left.
    pub fn kept(&self, now: Instant) -> Vec<(Mac, Ipv4Addr, u32)> {
        let one = |(n, l): (usize, &Option<Lease>)| l.filter(|l| l.until > now).and_then(|l| Some((l.mac?, self.address(n), (l.until - now).as_secs() as u32)));
        self.list.iter().enumerate().filter_map(one).collect()
    }
    pub fn put(&mut self, four: &Four, list: &[(Mac, Ipv4Addr, u32)], now: Instant) {
        for (mac, a, left) in list.iter().take(MANY) {
            if let Some(n) = self.place(four, *a) {
                self.give(n, *mac, Duration::from_secs((*left).into()).min(DAY), now);
            }
        }
    }
}

fn head(four: &Four, a: &Asked, who: Ipv4Addr) -> Vec<u8> {
    let mut b = vec![0; 236];
    b[..3].copy_from_slice(&[2, 1, 6]);
    b[4..8].copy_from_slice(a.ident);
    b[10..12].copy_from_slice(a.flags);
    if matches!(a.kind, Some(3 | 8)) {
        b[12..16].copy_from_slice(&a.mine.octets());
    }
    b[16..20].copy_from_slice(&who.octets());
    b[20..24].copy_from_slice(&four.host.octets());
    b[24..28].copy_from_slice(a.relay);
    b[28..34].copy_from_slice(&a.mac);
    b.extend(MAGIC);
    b
}
fn put(b: &mut Vec<u8>, kind: u8, data: &[u8]) {
    // What there is no room for is not said: the first ones are those that matter.
    if !data.is_empty() && data.len() < 256 && b.len() + 2 + data.len() < LEN {
        b.extend([kind, data.len() as u8]);
        b.extend(data);
    }
}
fn done(mut b: Vec<u8>) -> Vec<u8> {
    b.push(255);
    b.resize(LEN, 0);
    b
}
fn refusal(four: &Four, a: &Asked) -> Vec<u8> {
    let mut b = head(four, a, Ipv4Addr::UNSPECIFIED);
    b[12..16].fill(0);
    b[20..24].fill(0);
    put(&mut b, 53, &[6]);
    put(&mut b, 54, &four.host.octets());
    put(&mut b, 56, b"requested address not available");
    done(b)
}
fn said(c: &Config, four: &Four, a: &Asked, who: Option<Ipv4Addr>) -> Vec<u8> {
    let mut b = head(four, a, who.unwrap_or(Ipv4Addr::UNSPECIFIED));
    let file = c.bootfile.as_deref().unwrap_or_default().as_bytes();
    let whole = file.len() < 128;
    if whole {
        b[108..108 + file.len()].copy_from_slice(file);
    }
    let dhcp = matches!(a.kind, Some(1..));
    if dhcp {
        put(&mut b, 53, &[if a.kind == Some(1) { 2 } else { 5 }]);
        put(&mut b, 54, &four.host.octets());
    }
    put(&mut b, 1, &four.mask.octets());
    put(&mut b, 3, &four.host.octets());
    put(&mut b, 6, &four.dns.octets());
    if dhcp && who.is_some() {
        put(&mut b, 51, &(DAY.as_secs() as u32).to_be_bytes());
    }
    for (kind, text) in [(12, &c.hostname), (15, &c.domain), (66, &c.tftp_name)] {
        put(&mut b, kind, text.as_deref().unwrap_or_default().as_bytes());
    }
    if !whole {
        put(&mut b, 67, file);
    }
    let names = search(&c.search, true);
    // One that is longer goes in several, that are one (RFC 3396). Half of it is worse than nothing.
    if b.len() + names.len() + 2 * names.len().div_ceil(255) < LEN {
        names.chunks(255).for_each(|part| put(&mut b, 119, part));
    }
    done(b)
}

/// The names as DNS writes them. With `short`, an ending that is already there is only said where.
fn search(list: &[String], short: bool) -> Vec<u8> {
    let (mut out, mut there): (Vec<u8>, Vec<(String, usize)>) = (Vec::new(), Vec::new());
    'each: for name in list {
        let labels: Vec<&str> = name.trim_end_matches('.').split('.').collect();
        if name.len() > 253 || labels.iter().any(|l| l.is_empty() || l.len() > 63) {
            continue;
        }
        for n in 0..labels.len() {
            let rest = labels[n..].join(".").to_ascii_lowercase();
            if let Some((_, at)) = there.iter().find(|t| short && t.0 == rest) {
                out.extend((0xc000 | *at as u16).to_be_bytes());
                continue 'each;
            }
            if out.len() < 0x4000 {
                there.push((rest, out.len()));
            }
            out.push(labels[n].len() as u8);
            out.extend(labels[n].as_bytes());
        }
        out.push(0);
    }
    out
}

/// What a router says of its net: who it is, the first half of the addresses, and who knows the names. Something else is asked by DHCP.
pub fn router(c: &Config, six: &Six, mac: Mac) -> Vec<u8> {
    let mut b = vec![134, 0, 0, 0, 64, 0x40];
    b.extend(1800u16.to_be_bytes());
    b.extend([0; 8]);
    b.extend([1, 1]);
    b.extend(mac);
    b.extend([3, 4, six.len, 0xc0]);
    b.extend(86400u32.to_be_bytes());
    b.extend(14400u32.to_be_bytes());
    b.extend([0; 4]);
    b.extend((u128::from(six.prefix) & crate::config::mask6(six.len)).to_be_bytes());
    b.extend([25, 3, 0, 0]);
    b.extend(1800u32.to_be_bytes());
    b.extend(six.dns.octets());
    let mut names = search(&c.search, false);
    names.resize(names.len().next_multiple_of(8), 0);
    if !names.is_empty() && names.len() <= 1024 {
        b.extend([31, 1 + (names.len() / 8) as u8, 0, 0]);
        b.extend(1800u32.to_be_bytes());
        b.extend(names);
    }
    b
}

/// Only what it asks for without an address: those are not given here.
pub fn six(c: &Config, six: &Six, b: &[u8], mac: Mac) -> Option<Vec<u8>> {
    let (head, mut o) = b.split_at_checked(4)?;
    if head[0] != 11 {
        return None;
    }
    let mut out = vec![7, head[1], head[2], head[3]];
    let mut say = |kind: u16, data: &[u8]| {
        out.extend(kind.to_be_bytes());
        out.extend((data.len() as u16).to_be_bytes());
        out.extend(data);
    };
    // Who we are: our own address of Ethernet.
    let us = [&[0, 3, 0, 1][..], &mac].concat();
    let mut wants: &[u8] = &[];
    while !o.is_empty() {
        let kind = crate::wire::word(o, 0)?;
        let one = o.get(4..4 + usize::from(crate::wire::word(o, 2)?))?;
        match kind {
            1 if one.len() <= 130 => say(1, one),
            // It asks somebody else.
            2 if one != us => return None,
            // With an address, it is not this question.
            3..=5 => return None,
            6 => wants = one,
            _ => {}
        }
        o = &o[4 + one.len()..];
    }
    say(2, &us);
    let wants = |kind: u16| wants.as_chunks::<2>().0.contains(&kind.to_be_bytes());
    if wants(23) {
        say(23, &six.dns.octets());
    }
    let names = search(&c.search, false);
    if wants(24) && !names.is_empty() && names.len() <= 1024 {
        say(24, &names);
    }
    if let Some(file) = c.bootfile.as_ref().filter(|f| wants(59) && f.len() <= 1024) {
        say(59, format!("tftp://[{}]/{file}", six.host).as_bytes());
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Options;

    fn net(o: Options) -> (Config, Four, Leases) {
        let c = Config::read(&o).unwrap();
        let four = c.four.unwrap();
        (c, four, Leases::new(&four))
    }
    fn ask(kind: Option<u8>, mac: u8, wants: Option<[u8; 4]>, server: Option<[u8; 4]>, mine: [u8; 4]) -> Vec<u8> {
        let mut b = vec![0; 236];
        b[..3].copy_from_slice(&[1, 1, 6]);
        b[4..12].copy_from_slice(&[1, 2, 3, 4, 0, 0, 0x80, 0]);
        b[12..16].copy_from_slice(&mine);
        b[33] = mac;
        b.extend(MAGIC);
        if let Some(k) = kind {
            b.extend([53, 1, k]);
        }
        for (kind, a) in [(50, wants), (54, server)] {
            if let Some(a) = a {
                b.extend([kind, 4]);
                b.extend(a);
            }
        }
        b.push(255);
        b
    }
    /// The kind of the answer, and the end of the address.
    fn is(a: Option<Answer>) -> Option<(u8, u8)> {
        let b = a?.0;
        assert_eq!((b.len(), b[4..12].to_vec()), (LEN, vec![1, 2, 3, 4, 0, 0, 0x80, 0]));
        Some((if b[240] == 53 { b[242] } else { 0 }, b[19]))
    }

    #[test]
    fn addresses_are_given() {
        let (c, four, mut l) = net(Options::default());
        let t = Instant::now();
        let mut say = |kind, mac, wants: Option<u8>, server: Option<u8>, mine: u8, t| is(l.answer(&c, &four, &ask(kind, mac, wants.map(|w| [10, 0, 2, w]), server.map(|w| [10, 0, 2, w]), if mine == 0 { [0; 4] } else { [10, 0, 2, mine] }), t));
        assert_eq!(say(Some(1), 1, None, None, 0, t), Some((2, 15)));
        assert_eq!(say(Some(3), 1, Some(15), Some(2), 0, t), Some((5, 15)));
        assert_eq!(say(Some(3), 1, None, None, 15, t), Some((5, 15)));
        assert_eq!(say(Some(1), 2, None, None, 0, t), Some((2, 16)));
        assert_eq!(say(Some(3), 2, Some(15), None, 0, t), Some((6, 0)));
        assert_eq!(say(Some(3), 2, Some(100), None, 0, t), Some((6, 0)));
        assert_eq!(say(Some(3), 2, Some(20), None, 0, t), Some((5, 20)));
        // The one that it had is free again.
        assert_eq!(say(Some(1), 3, None, None, 0, t), Some((2, 16)));
        assert_eq!(say(Some(3), 3, Some(16), Some(9), 0, t), None);
        assert_eq!(say(None, 4, None, None, 0, t), Some((0, 16)));
        assert_eq!(say(Some(8), 5, None, None, 40, t), Some((5, 0)));
        assert_eq!(say(Some(7), 1, None, None, 15, t), None);
        assert_eq!(say(Some(1), 6, None, None, 0, t), Some((2, 15)));
        for mac in 10..23 {
            assert!(say(Some(3), mac, None, None, 0, t).is_some_and(|a| a.0 == 5), "{mac}");
        }
        assert_eq!(say(Some(1), 30, None, None, 0, t), None);
        // The offer that nobody took.
        assert_eq!(say(Some(1), 30, None, None, 0, t + OFFER), Some((2, 15)));
        assert_eq!((l.kept(t).len(), l.kept(t + DAY * 2).len()), (16, 0));
        let mut other = Leases::new(&four);
        other.put(&four, &l.kept(t), t);
        assert_eq!(other.of([0, 0, 0, 0, 0, 2]), Some(5));
    }

    #[test]
    fn names_and_files() {
        let s = |t: &str| Some(t.to_string());
        let (c, four, mut l) = net(Options { hostname: s("guest"), bootfile: s("boot/pxe.0"), dnssearch: ["a.inside.test", "b.inside.test", "other.test", "bad..name"].map(String::from).into(), ..Options::default() });
        let b = l.answer(&c, &four, &ask(Some(1), 1, None, None, [0; 4]), Instant::now()).unwrap().0;
        assert_eq!(&b[108..119], b"boot/pxe.0\0");
        let names = b"\x01a\x06inside\x04test\x00\x01b\xc0\x02\x05other\xc0\x09";
        let all = [&[12, 5][..], b"guest", &[119, names.len() as u8], names, &[255, 0]].concat();
        assert!(b.windows(all.len()).any(|w| w == all));
        for bad in [&b[..100], &[], &[1; 236]] {
            assert!(l.answer(&c, &four, bad, Instant::now()).is_none());
        }
        // An option that says more than there is.
        let mut a = ask(Some(1), 1, None, None, [0; 4]);
        a.truncate(243);
        a.extend([12, 255]);
        assert!(l.answer(&c, &four, &a, Instant::now()).is_some());
        let its = c.six.unwrap();
        assert_eq!(router(&c, &its, [2; 6]).len() % 8, 0);
        let got = six(&c, &its, &[11, 1, 2, 3, 0, 1, 0, 2, 7, 7, 0, 6, 0, 4, 0, 23, 0, 59], [2; 6]).unwrap();
        assert_eq!(got[..10], [7, 1, 2, 3, 0, 1, 0, 2, 7, 7]);
        assert!(got.ends_with(b"tftp://[fec0::2]/boot/pxe.0"));
        assert!(six(&c, &its, &[11, 1, 2, 3, 0, 1, 0x7f, 0], [2; 6]).is_none() && six(&c, &its, &[1, 1, 2, 3], [2; 6]).is_none());
    }
}
