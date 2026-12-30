//! The interfaces of the node, as the kernel tells them.
//!
//! `ip -d -j link` says the same, but writes everything it knows of each one, also what each
//! distribution adds of its own, and one of those additions leaves the whole text unreadable: with
//! the `ip` of Ubuntu, a VXLAN in some kernels says `"id":100fan-map ,"local":…`. Here only what is
//! needed is looked at, and it is given with the names that `ip` uses.

use crate::error::{Error, Result};
use crate::netlink::{DUMP, Socket, With, attr, attrs};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::net::{Ipv4Addr, Ipv6Addr};

const GET: u16 = 18;

pub fn read() -> Result<Value> {
    let mut s = Socket::open(With::Links)?;
    // Without the counters of each one, which are the largest part.
    let body = [vec![0; 16], attr(29, &8u32.to_ne_bytes())].concat();
    for _ in 0..20 {
        let (all, whole) = s.ask(GET, DUMP, &body)?;
        if whole {
            return Ok(told(&all));
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    Err(Error::internal("The interfaces of this node change all the time and cannot be read at once: try again"))
}

type Attrs<'a> = BTreeMap<u16, &'a [u8]>;

fn inside(b: Option<&&[u8]>) -> BTreeMap<u16, Vec<u8>> {
    b.map(|b| attrs(b)).unwrap_or_default().into_iter().map(|(k, v)| (k, v.to_vec())).collect()
}

fn word(b: Option<&[u8]>) -> Option<String> {
    let b = b?;
    Some(String::from_utf8_lossy(b.split(|c| *c == 0).next().unwrap_or_default()).into_owned())
}

fn number(b: Option<&[u8]>) -> Option<u32> {
    match *b? {
        [a] => Some(a.into()),
        [a, b] => Some(u16::from_ne_bytes([a, b]).into()),
        [a, b, c, d] => Some(u32::from_ne_bytes([a, b, c, d])),
        _ => None,
    }
}

/// Ports go in the order of the network.
fn port(b: Option<&[u8]>) -> Option<u16> {
    Some(u16::from_be_bytes(b?.try_into().ok()?))
}

fn told(messages: &[Vec<u8>]) -> Value {
    let at = |m: &[u8], i: usize| m.get(i..i + 4).and_then(|b| b.try_into().ok()).map_or(0, u32::from_ne_bytes);
    let all: Vec<(&[u8], Attrs)> = messages.iter().filter_map(|m| Some((m.get(..16)?, attrs(m.get(16..)?).into_iter().collect()))).collect();
    let names: BTreeMap<u32, String> = all.iter().filter_map(|(h, a)| Some((at(h, 4), word(a.get(&3).copied())?))).collect();
    let mut out = Vec::new();
    for (head, a) in &all {
        let get = |k: u16| a.get(&k).copied();
        let Some(name) = names.get(&at(head, 4)) else { continue };
        let named = |n: Option<u32>| n.and_then(|n| names.get(&n));
        let mut l = Map::new();
        let mut say = |k: &str, v: Option<Value>| drop(v.map(|v| l.insert(k.into(), v)));
        say("ifindex", Some(at(head, 4).into()));
        say("ifname", Some(name.as_str().into()));
        let flags = at(head, 8);
        say("flags", Some([(1, "UP"), (1 << 16, "LOWER_UP")].iter().filter(|(bit, _)| flags & bit != 0).map(|(_, n)| *n).collect()));
        let kind = u16::from_ne_bytes([head[2], head[3]]);
        say("link_type", Some(match kind { 1 => "ether".into(), 772 => "loopback".into(), other => other.to_string().into() }));
        say("mtu", number(get(4)).map(Value::from));
        // The other end may be in another space of names, where the numbers are others.
        say("link", named(number(get(5))).filter(|_| get(37).is_none()).map(|n| n.as_str().into()));
        say("master", named(number(get(10))).map(|n| n.as_str().into()));
        say("ifalias", word(get(20)).map(Value::from));
        let info = inside(get(18).as_ref());
        let mut about = Map::new();
        if let Some(kind) = word(info.get(&1).map(Vec::as_slice)) {
            let data = inside(info.get(&2).map(Vec::as_slice).as_ref());
            let d = |k: u16| data.get(&k).map(Vec::as_slice);
            let known = match kind.as_str() {
                "vlan" => json!({ "id": number(d(1)) }),
                "vxlan" => json!({ "id": number(d(1)), "local": d(4).and_then(|b| b.first_chunk::<4>()).map(|b| Ipv4Addr::from(*b)), "port": port(d(15)) }),
                "geneve" => json!({ "id": number(d(1)), "remote6": d(7).and_then(|b| b.first_chunk::<16>()).map(|b| Ipv6Addr::from(*b)), "port": port(d(5)) }),
                "bond" => {
                    let mode = match number(d(1)) { Some(1) => "active-backup", Some(4) => "802.3ad", _ => "other" };
                    json!({ "mode": mode, "primary": named(number(d(11))) })
                }
                // Whether it is among the ones that the kernel has, and whether it is on.
                "bridge" => match (number(d(46).and_then(|b| b.get(..4))), number(d(46).and_then(|b| b.get(4..8)))) {
                    (Some(on), Some(there)) if there & 1 != 0 => json!({ "careful": on & 1 != 0 }),
                    _ => Value::Null,
                },
                _ => Value::Null,
            };
            about.insert("info_kind".into(), kind.into());
            about.insert("info_data".into(), known);
        }
        if word(info.get(&4).map(Vec::as_slice)).as_deref() == Some("bridge") {
            let isolated = inside(info.get(&5).map(Vec::as_slice).as_ref()).get(&33).is_some_and(|b| b[..] == [1]);
            about.insert("info_slave_data".into(), json!({ "isolated": isolated }));
        }
        if !about.is_empty() {
            l.insert("linkinfo".into(), about.into());
        }
        out.push(Value::Object(l));
    }
    Value::Array(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::netlink::NESTED;

    fn link(index: u32, flags: u32, more: &[Vec<u8>]) -> Vec<u8> {
        let head = [&[0, 0][..], &1u16.to_ne_bytes(), &index.to_ne_bytes(), &flags.to_ne_bytes(), &[0; 4]].concat();
        [head, more.concat()].concat()
    }

    /// The one of which `ip` writes `"info_data":{"id":100fan-map ,"local":"192.0.2.1","port_range"…`.
    #[test]
    fn a_vxlan_with_what_ubuntu_adds_is_read_the_same() {
        let of = |data: &[Vec<u8>]| {
            let info = [attr(1, b"vxlan\0"), attr(2 | NESTED, &data.concat()), attr(4, b"bridge\0"), attr(5 | NESTED, &attr(33, &[1]))].concat();
            let vxlan = link(7, 0x10001, &[attr(3, b"oxx-lan\0"), attr(4, &1450u32.to_ne_bytes()), attr(10, &3u32.to_ne_bytes()), attr(20, b"oxhive-net\0"), attr(18 | NESTED, &info)]);
            told(&[link(3, 1, &[attr(3, b"oxb-lan\0")]), vxlan])
        };
        let plain = [attr(1, &100u32.to_ne_bytes()), attr(4, &[192, 0, 2, 1]), attr(10, &[0; 4]), attr(15, &14789u16.to_be_bytes())];
        let mut added = plain.to_vec();
        added.insert(1, attr(33 | NESTED, &[]));
        added.push(attr(33, &attr(1, &[10, 0, 0, 0, 192, 0, 2, 0, 8, 0, 0, 0])));
        let want = json!({ "ifindex": 7, "ifname": "oxx-lan", "flags": ["UP", "LOWER_UP"], "link_type": "ether", "mtu": 1450, "master": "oxb-lan", "ifalias": "oxhive-net",
            "linkinfo": { "info_kind": "vxlan", "info_data": { "id": 100, "local": "192.0.2.1", "port": 14789 }, "info_slave_data": { "isolated": true } } });
        assert_eq!(of(&plain)[1], want);
        assert_eq!(of(&added)[1], want);
    }

    #[test]
    fn a_switch_says_how_it_learns_if_the_kernel_knows() {
        let of = |data: &[u8]| {
            let info = [attr(1, b"bridge\0"), attr(2 | NESTED, data)].concat();
            told(&[link(3, 1, &[attr(3, b"oxb-lan\0"), attr(18 | NESTED, &info)])])[0]["linkinfo"]["info_data"].clone()
        };
        let said = |on: u32, there: u32| of(&attr(46, &[on.to_ne_bytes(), there.to_ne_bytes()].concat()));
        assert_eq!([said(1, 7), said(6, 7), said(0, 6)], [json!({ "careful": true }), json!({ "careful": false }), Value::Null]);
        assert_eq!([of(&[]), of(&attr(46, &[1]))], [Value::Null, Value::Null]);
    }

    #[test]
    fn what_does_not_add_up_is_not_invented() {
        let info = [attr(1, b"vxlan\0"), attr(2, &[attr(1, &[1, 2, 3]), attr(15, &[1])].concat())].concat();
        let all = told(&[vec![0; 5], link(9, 0, &[]), link(2, 0, &[attr(3, b"x\0"), attr(5, &44u32.to_ne_bytes()), attr(18, &info)])]);
        assert_eq!(all.as_array().unwrap().len(), 1, "one without a name is not there");
        assert!(all[0]["link"].is_null() && all[0]["linkinfo"]["info_data"]["id"].is_null() && all[0]["linkinfo"]["info_data"]["port"].is_null());
        // A number of another space of names is not the interface that has it here.
        let there = told(&[link(4, 1, &[attr(3, b"eno1\0")]), link(5, 1, &[attr(3, b"oxt1\0"), attr(5, &4u32.to_ne_bytes()), attr(37, &0u32.to_ne_bytes())])]);
        assert!(there[1]["link"].is_null());
    }
}
