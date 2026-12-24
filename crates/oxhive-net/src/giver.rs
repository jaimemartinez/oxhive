//! Who gives the addresses of a network between nodes. Every node has its own, with the same
//! address and card, and it only answers the machines of its node: none depends on another.
//!
//! A pure function: a frame goes in and, if it was for us, another one comes out.

use crate::model::{Desired, Mac, Network};
use std::collections::BTreeMap;
use std::net::Ipv4Addr;

/// Long, because the address of a card is always the same.
const LEASE: u32 = 86400;
const COOKIE: [u8; 4] = [99, 130, 83, 99];

#[derive(Clone, Debug, PartialEq)]
pub struct Table {
    pub mac: Mac,
    pub ip: Ipv4Addr,
    pub mask: Ipv4Addr,
    pub router: Option<Ipv4Addr>,
    pub dns: Vec<Ipv4Addr>,
    pub mtu: u16,
    pub cards: BTreeMap<Mac, Ipv4Addr>,
}

impl Table {
    pub fn of(d: &Desired, n: &Network) -> Option<Table> {
        let ((mac, ip), s) = (n.giver()?, n.shared()?);
        let cards = d.ports.iter().filter(|p| p.network == n.name).filter_map(|p| Some((p.mac, *p.ips.first()?)));
        Some(Table {
            mac,
            ip,
            mask: Ipv4Addr::from(n.cidrs.first()?.mask()),
            router: n.gateway,
            dns: s.dns.clone(),
            mtu: d.mtu(n) as u16,
            cards: cards.collect(),
        })
    }
}

fn sum(parts: &[&[u8]]) -> u16 {
    let all = parts.concat();
    let mut s: u32 = all.chunks(2).map(|c| u32::from(u16::from_be_bytes([c[0], *c.get(1).unwrap_or(&0)]))).sum();
    while s > 0xffff {
        s = (s & 0xffff) + (s >> 16);
    }
    !(s as u16)
}

pub fn answer(frame: &[u8], t: &Table) -> Option<Vec<u8>> {
    let from = Mac(frame.get(6..12)?.try_into().ok()?);
    let to = frame.get(..6)?;
    let own = *t.cards.get(&from).filter(|_| to == [255; 6] || to == t.mac.0)?;
    let body = frame.get(14..)?;
    let reply = match frame.get(12..14)? {
        [8, 6] => arp(body, from, t)?,
        [8, 0] => dhcp(body, from, own, t)?,
        _ => return None,
    };
    Some([&from.0, &t.mac.0, &frame[12..14], &reply].concat())
}

fn arp(b: &[u8], from: Mac, t: &Table) -> Option<Vec<u8>> {
    let asks = b.get(..8)? == [0, 1, 8, 0, 6, 4, 0, 1] && b.get(24..28)? == t.ip.octets();
    asks.then(|| [&[0, 1, 8, 0, 6, 4, 0, 2], t.mac.0.as_slice(), &t.ip.octets(), &from.0, &b[14..18]].concat())
}

fn dhcp(b: &[u8], from: Mac, own: Ipv4Addr, t: &Table) -> Option<Vec<u8>> {
    let header = usize::from(b.first()? & 15) * 4;
    // Whole, UDP and from the port of a client to that of a server.
    if b[0] >> 4 != 4 || header < 20 || *b.get(9)? != 17 || b.get(6)? & 0x3f != 0 || *b.get(7)? != 0 {
        return None;
    }
    let udp = b.get(header..)?;
    let m = udp.get(8..usize::from(u16::from_be_bytes([*udp.get(4)?, *udp.get(5)?])))?;
    if udp[..4] != [0, 68, 0, 67] || m.get(..3)? != [1, 1, 6] || m.get(28..34)? != from.0 || m.get(236..240)? != COOKIE {
        return None;
    }
    let mut options = BTreeMap::new();
    let mut rest = &m[240..];
    while let Some((&code, more)) = rest.split_first() {
        match code {
            0 => rest = more,
            255 => break,
            _ => {
                let len = usize::from(*more.first()?);
                options.insert(code, more.get(1..1 + len)?);
                rest = &more[1 + len..];
            }
        }
    }
    let address = |b: &[u8]| Some(Ipv4Addr::from(<[u8; 4]>::try_from(b).ok()?));
    if options.get(&54).is_some_and(|s| address(s) != Some(t.ip)) {
        return None; // it chose another one
    }
    let current = address(&m[12..16])?;
    let wanted = options.get(&50).and_then(|b| address(b)).or(Some(current).filter(|c| !c.is_unspecified()));
    let kind = match options.get(&53)? {
        [1] => 2,
        [3] if wanted.is_none_or(|w| w == own) => 5,
        [3] => 6,
        [8] => 5,
        _ => return None,
    };
    let inform = options[&53] == [8];

    let mut r = vec![2, 1, 6, 0];
    r.extend(&m[4..8]);
    r.extend([0, 0, m[10], m[11]]);
    r.extend(if kind == 5 { current.octets() } else { [0; 4] });
    r.extend(if kind == 6 || inform { [0; 4] } else { own.octets() });
    r.extend([0; 8]);
    r.extend(&m[28..44]);
    r.resize(236, 0);
    r.extend(COOKIE);
    let mut add = |code: u8, v: &[u8]| {
        r.extend([code, v.len() as u8]);
        r.extend(v);
    };
    add(53, &[kind]);
    add(54, &t.ip.octets());
    if kind != 6 {
        if !inform {
            add(51, &LEASE.to_be_bytes());
        }
        add(1, &t.mask.octets());
        if let Some(g) = t.router.filter(|g| *g != own) {
            add(3, &g.octets());
        }
        if !t.dns.is_empty() {
            add(6, &t.dns.iter().flat_map(|d| d.octets()).collect::<Vec<_>>());
        }
        add(26, &t.mtu.to_be_bytes());
    }
    r.push(255);
    r.resize(r.len().max(300), 0);

    let to = if current.is_unspecified() || kind == 6 { Ipv4Addr::BROADCAST } else { current };
    let len = (r.len() + 8) as u16;
    let mut udp = [&[0, 67, 0, 68], len.to_be_bytes().as_slice(), &[0, 0], &r].concat();
    let check = sum(&[&t.ip.octets(), &to.octets(), &[0, 17], &len.to_be_bytes(), &udp]);
    udp[6..8].copy_from_slice(&(if check == 0 { 0xffff } else { check }).to_be_bytes());
    let mut ip = [&[0x45, 0], (len + 20).to_be_bytes().as_slice(), &[0, 0, 0, 0, 64, 17, 0, 0], &t.ip.octets(), &to.octets()].concat();
    let check = sum(&[&ip]);
    ip[10..12].copy_from_slice(&check.to_be_bytes());
    ip.extend(udp);
    Some(ip)
}
