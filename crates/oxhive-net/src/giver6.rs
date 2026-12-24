//! The same as `giver`, with IPv6: it announces the block and gives each card the address that
//! comes from its MAC. There is nothing to write down, and a machine that moves finds the same.
//!
//! It is not a router and says so: the way out, if there is one, announces itself.

use crate::giver::{Table, sum};
use crate::model::{Cidr6, Mac};
use std::net::Ipv6Addr;

const LEASE: u32 = 86400;
const EVERYBODY: Ipv6Addr = Ipv6Addr::new(0xff02, 0, 0, 0, 0, 0, 0, 1);
const SERVERS: Ipv6Addr = Ipv6Addr::new(0xff02, 0, 0, 0, 0, 0, 1, 2);
const ICMP: u8 = 58;
const UDP: u8 = 17;

// Messages and options of DHCPv6 (RFC 8415).
const SOLICIT: u8 = 1;
const ADVERTISE: u8 = 2;
const REQUEST: u8 = 3;
const CONFIRM: u8 = 4;
const RENEW: u8 = 5;
const REBIND: u8 = 6;
const REPLY: u8 = 7;
const RELEASE: u8 = 8;
const DECLINE: u8 = 9;
const INFORM: u8 = 11;
const CLIENT: u16 = 1;
const SERVER: u16 = 2;
const ADDRESSES: u16 = 3;
const ADDRESS: u16 = 5;
const PREFERENCE: u16 = 7;
const STATUS: u16 = 13;
const RAPID: u16 = 14;
const PREFIXES: u16 = 25;
const NO_ADDRESS: u16 = 2;
const NOT_HERE: u16 = 4;
const NO_PREFIX: u16 = 6;

fn frame(from: Mac, to: Mac, src: Ipv6Addr, dst: Ipv6Addr, next: u8, mut body: Vec<u8>) -> Vec<u8> {
    let (hops, check_at) = if next == ICMP { (255, 2) } else { (64, 6) };
    let check = sum(&[&src.octets(), &dst.octets(), &(body.len() as u32).to_be_bytes(), &[0, 0, 0, next], &body]);
    body[check_at..check_at + 2].copy_from_slice(&(if check == 0 { 0xffff } else { check }).to_be_bytes());
    let len = (body.len() as u16).to_be_bytes();
    [&to.0[..], &from.0, &[0x86, 0xdd, 0x60, 0, 0, 0], &len, &[next, hops], &src.octets(), &dst.octets(), &body].concat()
}

/// "This is the block, it is all on this cable, and addresses are asked for." To one, or to all.
fn announcement(t: &Table, block: Cidr6, to: Mac, dst: Ipv6Addr) -> Vec<u8> {
    let body = [
        // Addresses and the rest by DHCPv6, and zero seconds as a router.
        &[134, 0, 0, 0, 64, 0xc0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0][..],
        &[1, 1],
        &t.mac.0,
        &[5, 1, 0, 0],
        &u32::from(t.mtu).to_be_bytes(),
        // On the cable, and not to make addresses with it.
        &[3, 4, 64, 0x80],
        &[0xff; 8],
        &[0; 4],
        &block.base().octets(),
    ]
    .concat();
    frame(t.mac, to, Cidr6::LINK.of(t.mac), dst, ICMP, body)
}

/// For those that were there before, which do not ask.
pub fn announce(t: &Table) -> Option<Vec<u8>> {
    Some(announcement(t, t.six?, Mac([0x33, 0x33, 0, 0, 0, 1]), EVERYBODY))
}

pub fn answer(f: &[u8], t: &Table) -> Option<Vec<u8>> {
    let block = t.six?;
    let from = Mac(f.get(6..12)?.try_into().ok()?);
    let known = t.cards.contains_key(&from) && (f[..2] == [0x33, 0x33] || f[..6] == t.mac.0);
    let ip = f.get(14..54).filter(|_| known && f[12..14] == [0x86, 0xdd])?;
    let address = |at: usize| Some(Ipv6Addr::from(<[u8; 16]>::try_from(ip.get(at..at + 16)?).ok()?));
    let (src, dst) = (address(8)?, address(24)?);
    let body = f.get(54..54 + usize::from(u16::from_be_bytes([ip[4], ip[5]])))?;
    let near = Cidr6::LINK.contains(src.into());
    match ip[6] {
        // It looks for a router.
        ICMP if ip[7] == 255 && body.len() >= 8 && body[..2] == [133, 0] && (near || src.is_unspecified()) => {
            let to = if near { src } else { EVERYBODY };
            Some(announcement(t, block, from, to))
        }
        UDP if near && (dst == SERVERS || dst == Cidr6::LINK.of(t.mac)) => {
            let m = body.get(8..usize::from(u16::from_be_bytes([*body.get(4)?, *body.get(5)?])))?;
            let reply = dhcp(m, block.of(from), t.mac).filter(|_| body[..4] == [2, 34, 2, 35])?;
            let len = ((reply.len() + 8) as u16).to_be_bytes();
            Some(frame(t.mac, from, Cidr6::LINK.of(t.mac), src, UDP, [&[2, 35, 2, 34], &len[..], &[0, 0], &reply].concat()))
        }
        _ => None,
    }
}

fn option(code: u16, v: &[u8]) -> Vec<u8> {
    [&code.to_be_bytes()[..], &(v.len() as u16).to_be_bytes(), v].concat()
}

fn status(code: u16) -> Vec<u8> {
    option(STATUS, &code.to_be_bytes())
}

/// All of them, or nothing if one is cut.
fn options(mut b: &[u8]) -> Option<Vec<(u16, &[u8])>> {
    let mut all = vec![];
    while !b.is_empty() {
        let len = usize::from(u16::from_be_bytes([*b.get(2)?, *b.get(3)?]));
        all.push((u16::from_be_bytes([b[0], b[1]]), b.get(4..4 + len)?));
        b = &b[4 + len..];
    }
    Some(all)
}

fn lifetimes(seconds: u32) -> Vec<u8> {
    seconds.to_be_bytes().repeat(2)
}

fn dhcp(m: &[u8], own: Ipv6Addr, mac: Mac) -> Option<Vec<u8>> {
    let (kind, asked) = (*m.first()?, options(m.get(4..)?)?);
    let get = |code| asked.iter().find(|(c, _)| *c == code).map(|(_, v)| *v);
    // The same on every node, so that whoever moves renews as if nothing had happened.
    let me = [&[0, 3, 0, 1][..], &mac.0].concat();
    let client = get(CLIENT).filter(|c| (3..=130).contains(&c.len()));
    let named = match kind {
        SOLICIT | CONFIRM | REBIND => get(SERVER).is_none() && client.is_some(),
        REQUEST | RENEW | RELEASE | DECLINE => get(SERVER) == Some(&me[..]) && client.is_some(),
        INFORM => get(SERVER).is_none_or(|s| s == me),
        _ => false,
    };
    if !named {
        return None;
    }
    let quick = kind == SOLICIT && get(RAPID).is_some();
    let mut r = vec![if kind == SOLICIT && !quick { ADVERTISE } else { REPLY }];
    r.extend(&m[1..4]);
    if let Some(c) = client {
        r.extend(option(CLIENT, c));
    }
    r.extend(option(SERVER, &me));
    /// The addresses that a group of them names.
    fn within(v: &[u8]) -> Option<Vec<Ipv6Addr>> {
        let of = |v: &[u8]| Some(Ipv6Addr::from(<[u8; 16]>::try_from(v.get(..16)?).ok()?));
        options(v.get(12..)?)?.into_iter().filter(|(c, _)| *c == ADDRESS).map(|(_, v)| of(v)).collect()
    }
    let groups = || asked.iter().filter(|(c, _)| *c == ADDRESSES).map(|(_, v)| *v);
    match kind {
        INFORM => {}
        CONFIRM => {
            let all: Vec<_> = groups().map(within).collect::<Option<Vec<_>>>()?.concat();
            if all.is_empty() {
                return None;
            }
            r.extend(status(if all.iter().all(|a| *a == own) { 0 } else { NOT_HERE }));
        }
        // It goes on being of its card.
        RELEASE | DECLINE => r.extend(status(0)),
        _ => {
            for (i, v) in groups().enumerate() {
                let known = within(v)?;
                let mut g = [&v[..4], &(LEASE / 2).to_be_bytes(), &(LEASE / 5 * 4).to_be_bytes()].concat();
                if i == 0 {
                    g.extend(option(ADDRESS, &[&own.octets()[..], &lifetimes(LEASE)].concat()));
                } else {
                    // One for each card: it is the only one that the filter lets it use.
                    g.extend(status(NO_ADDRESS));
                }
                for old in known.iter().filter(|a| i > 0 || **a != own).take(8) {
                    g.extend(option(ADDRESS, &[&old.octets()[..], &lifetimes(0)].concat()));
                }
                r.extend(option(ADDRESSES, &g));
            }
            for (_, v) in asked.iter().filter(|(c, v)| *c == PREFIXES && v.len() >= 12) {
                r.extend(option(PREFIXES, &[&v[..4], &[0; 8], &status(NO_PREFIX)].concat()));
            }
            if quick {
                r.extend(option(RAPID, &[]));
            } else if kind == SOLICIT {
                r.extend(option(PREFERENCE, &[255])); // nobody else gives any
            }
        }
    }
    Some(r)
}
