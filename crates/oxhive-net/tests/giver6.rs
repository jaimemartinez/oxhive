//! The addresses of IPv6 that a node gives: every message as a machine makes it, and odd ones.

use oxhive_net::Desired;
use oxhive_net::giver::Table;
use oxhive_net::giver6::{announce, answer};
use serde_json::json;
use std::net::Ipv6Addr;

const CARD: [u8; 6] = [0x52, 0x54, 0, 0, 0, 1];
const OWN: &str = "2001:db8:9:0:5054:ff:fe00:1";

fn table(six: bool) -> Table {
    let mut d = json!({
        "nodes": [{ "name": "a", "ip": "0.0.0.0" }],
        "networks": [{ "name": "red", "cidrs": ["10.9.0.0/24"], "kind": { "shared": { "node": "a", "key": "01".repeat(32), "port": 14790, "id": "7".repeat(32), "vni": 7 } } }],
        "ports": [{ "vm": "vm-1", "network": "red", "mac": "52:54:00:00:00:01", "ips": ["10.9.0.1"] }],
    });
    if six {
        d["networks"][0]["ipv6"] = json!({ "cidr": "2001:db8:9::/64" });
    }
    let d = Desired::from_json(&d.to_string()).unwrap();
    Table::of(&d, &d.networks[0]).unwrap()
}

fn ip(s: &str) -> [u8; 16] {
    s.parse::<Ipv6Addr>().unwrap().octets()
}

fn packet(from: &str, to: &str, next: u8, hops: u8, body: &[u8]) -> Vec<u8> {
    let len = (body.len() as u16).to_be_bytes();
    [&[0x33, 0x33, 0, 1, 0, 2][..], &CARD, &[0x86, 0xdd, 0x60, 0, 0, 0], &len, &[next, hops], &ip(from), &ip(to), body].concat()
}

fn option(code: u8, v: &[u8]) -> Vec<u8> {
    [&[0, code, 0, v.len() as u8][..], v].concat()
}

fn asks(kind: u8, options: &[Vec<u8>]) -> Vec<u8> {
    let m = [&[kind, 1, 2, 3][..], &options.concat()].concat();
    let udp = [&[2, 34, 2, 35][..], &((m.len() + 8) as u16).to_be_bytes(), &[0, 0], &m].concat();
    packet("fe80::1234", "ff02::1:2", 17, 64, &udp)
}

/// The kind of the answer and its options, once the packet itself is right.
fn told(f: &[u8], t: &Table) -> (u8, Vec<(u8, Vec<u8>)>) {
    let r = answer(f, t).expect("no answer");
    assert_eq!((&r[..6], &r[6..12], &r[22..38], &r[38..54]), (&CARD[..], &t.mac.0[..], &ip("fe80::6f:78ff:fe00:7")[..], &ip("fe80::1234")[..]));
    assert_eq!(&r[54..58], [2, 35, 2, 34]);
    whole(&r);
    assert_eq!(r[63..66], [1, 2, 3]);
    (r[62], parts(&r[66..]))
}

fn parts(mut b: &[u8]) -> Vec<(u8, Vec<u8>)> {
    let mut all = vec![];
    while !b.is_empty() {
        let len = usize::from(b[3]);
        all.push((b[1], b[4..4 + len].to_vec()));
        b = &b[4 + len..];
    }
    all
}

/// Its length and its sum.
fn whole(f: &[u8]) {
    assert_eq!(usize::from(u16::from_be_bytes([f[18], f[19]])), f.len() - 54);
    let all = [&f[22..54], &((f.len() - 54) as u32).to_be_bytes(), &[0, 0, 0, f[20]], &f[54..]].concat();
    let mut s: u32 = all.chunks(2).map(|c| u32::from(u16::from_be_bytes([c[0], *c.get(1).unwrap_or(&0)]))).sum();
    while s > 0xffff {
        s = (s & 0xffff) + (s >> 16);
    }
    assert_eq!(s, 0xffff, "the sum is wrong");
}

fn get(all: &[(u8, Vec<u8>)], code: u8) -> Option<&[u8]> {
    all.iter().find(|(c, _)| *c == code).map(|(_, v)| v.as_slice())
}

fn group(number: u8, addresses: &[&str]) -> Vec<u8> {
    let inside: Vec<_> = addresses.iter().flat_map(|a| option(5, &[&ip(a)[..], &[0; 8]].concat())).collect();
    option(3, &[&[0, 0, 0, number][..], &[0; 8], &inside].concat())
}

fn me() -> Vec<u8> {
    option(1, &[&[0, 3, 0, 1][..], &CARD].concat())
}

fn server() -> Vec<u8> {
    option(2, &[0, 3, 0, 1, 2, 0x6f, 0x78, 0, 0, 7])
}

#[test]
fn a_machine_gets_the_address_of_its_card_and_no_other() {
    let t = table(true);
    let own = |g: &[u8]| {
        let inside = parts(&g[12..]);
        assert_eq!(get(&inside, 5).unwrap()[..16], ip(OWN));
        assert_eq!(get(&inside, 5).unwrap()[20..24], 86400u32.to_be_bytes());
        inside
    };
    let (kind, r) = told(&asks(1, &[me(), group(9, &[])]), &t);
    assert_eq!((kind, get(&r, 1).unwrap(), get(&r, 2).unwrap(), get(&r, 7).unwrap()), (2, &me()[4..], &server()[4..], &[255][..]));
    assert_eq!(get(&r, 3).unwrap()[..4], [0, 0, 0, 9]);
    own(get(&r, 3).unwrap());
    // At once, if it is asked so; and in two steps, renewed or looked for again.
    let (kind, r) = told(&asks(1, &[me(), group(9, &[]), option(14, &[])]), &t);
    assert!(kind == 7 && get(&r, 14).is_some() && get(&r, 7).is_none());
    for (what, with) in [(3, true), (5, true), (6, false)] {
        let mut o = vec![me(), group(9, &[OWN])];
        o.extend(with.then(server));
        let (kind, r) = told(&asks(what, &o), &t);
        assert_eq!((kind, own(get(&r, 3).unwrap()).len()), (7, 1), "{what}");
    }
    // One from another network is taken away, and a second one for the same card is not given.
    let (_, r) = told(&asks(5, &[me(), server(), group(1, &["2001:db8:1::5"]), group(2, &[])]), &t);
    let first = own(&r[2].1);
    assert_eq!((&first[1].1[..16], &first[1].1[16..]), (&ip("2001:db8:1::5")[..], &[0; 8][..]));
    assert_eq!(parts(&r[3].1[12..]), [(13, vec![0, 2])]);
    // A block for itself neither.
    let (_, r) = told(&asks(1, &[me(), option(25, &[0; 12])]), &t);
    assert_eq!(parts(&get(&r, 25).unwrap()[12..]), [(13, vec![0, 6])]);

    // Whether it is still where it was.
    for (address, code) in [(OWN, 0), ("2001:db8:1::5", 4)] {
        let (kind, r) = told(&asks(4, &[me(), group(1, &[address])]), &t);
        assert_eq!((kind, get(&r, 13).unwrap()), (7, &[0, code][..]));
    }
    assert!(answer(&asks(4, &[me(), group(1, &[])]), &t).is_none());
    for what in [8, 9] {
        assert_eq!(get(&told(&asks(what, &[me(), server(), group(1, &[OWN])]), &t).1, 13).unwrap(), [0, 0]);
    }
    assert_eq!(told(&asks(11, &[]), &t).0, 7);
}

#[test]
fn it_says_which_block_it_is_and_that_it_is_not_a_router() {
    let t = table(true);
    let ask = [133, 0, 0, 0, 0, 0, 0, 0];
    for (from, to) in [("fe80::1234", "fe80::1234"), ("::", "ff02::1")] {
        let r = answer(&packet(from, "ff02::2", 58, 255, &ask), &t).unwrap();
        whole(&r);
        assert_eq!((&r[..6], &r[38..54], r[21]), (&CARD[..], &ip(to)[..], 255));
        assert_eq!((r[54], r[59], &r[60..62]), (134, 0xc0, &[0, 0][..]), "by DHCPv6, and not a router");
    }
    let r = announce(&t).unwrap();
    whole(&r);
    assert_eq!((&r[..6], &r[38..54]), (&[0x33, 0x33, 0, 0, 0, 1][..], &ip("ff02::1")[..]));
    let block = &r[r.len() - 32..];
    assert_eq!((&block[..4], &block[16..]), (&[3, 4, 64, 0x80][..], &ip("2001:db8:9::")[..]), "on the cable, and not to make addresses");
    // From farther away, or a network without it.
    assert!(answer(&packet("fe80::1234", "ff02::2", 58, 64, &ask), &t).is_none() && answer(&packet("2001:db8:9::7", "ff02::2", 58, 255, &ask), &t).is_none());
    let without = table(false);
    assert!(announce(&without).is_none() && answer(&packet("fe80::1234", "ff02::2", 58, 255, &ask), &without).is_none());
}

#[test]
fn whoever_is_not_of_this_node_or_asks_another_gets_nothing_and_nothing_odd_breaks_it() {
    let t = table(true);
    let good = asks(3, &[me(), server(), group(1, &[OWN]), option(25, &[0; 12]), option(6, &[0, 23])]);
    assert!(answer(&good, &t).is_some());
    let mut other = good.clone();
    other[11] = 9;
    assert!(answer(&other, &t).is_none(), "a card that it does not know");
    let elsewhere = option(2, &[0, 3, 0, 1, 2, 0, 0, 0, 0, 9]);
    assert!(answer(&asks(3, &[me(), elsewhere, group(1, &[])]), &t).is_none(), "it chose another server");
    assert!(answer(&asks(3, &[me(), group(1, &[])]), &t).is_none() && answer(&asks(1, &[me(), server(), group(1, &[])]), &t).is_none());
    assert!(answer(&asks(1, &[group(1, &[])]), &t).is_none(), "without saying who it is");
    for n in 0..good.len() {
        let _ = answer(&good[..n], &t);
        for x in [0, 1, 0x7f, 0xff] {
            let mut b = good.clone();
            b[n] = x;
            let _ = answer(&b, &t);
        }
    }
}
