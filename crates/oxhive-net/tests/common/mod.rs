//! Separately written filter simulator: it reads the text handed to `nft` and
//! shares no code with the engine. If it does not understand something, the test fails.
#![allow(dead_code)]

use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq)]
pub enum Body {
    /// (protocol, source port, destination port)
    Ip(&'static str, u16, u16),
    /// The same over IPv6, where a ping is `icmpv6`.
    Ip6(&'static str, u16, u16),
    Arp { mac: String },
    /// What a machine says when it wakes up on another node.
    Announce,
    Other,
}

#[derive(Clone, Debug)]
pub struct Frame {
    pub bridge: String,
    pub iif: String,
    pub oif: String,
    pub mac: String,
    pub ip: String,
    /// Card and address where it goes, for those tests where it matters.
    pub to: Option<(String, String)>,
    pub body: Body,
    pub state: &'static str,
}

struct Chain {
    hook: Option<String>,
    rules: Vec<Vec<String>>,
}

pub struct Nft(HashMap<(String, String), Chain>);

fn tokens(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut quoted = false;
    let mut cur = String::new();
    for c in line.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                cur.push(c);
            }
            ' ' | '\t' | ',' if !quoted => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            _ => cur.push(c),
        }
    }
    assert!(!quoted, "unclosed quotes: {line}");
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn number(ip: &str) -> u32 {
    ip.split('.').map(|p| p.parse::<u32>().unwrap()).fold(0, |a, b| a * 256 + b)
}

pub fn in_block(ip: &str, block: &str) -> bool {
    if ip.contains(':') || block.contains(':') {
        if !(ip.contains(':') && block.contains(':')) {
            return false;
        }
        let (base, len) = block.split_once('/').unwrap_or((block, "128"));
        let bits = |s: &str| format!("{:0128b}", u128::from_be_bytes(s.parse::<std::net::Ipv6Addr>().unwrap().octets()));
        let len = len.parse::<usize>().unwrap();
        return bits(ip)[..len] == bits(base)[..len];
    }
    let (base, len) = block.split_once('/').unwrap_or((block, "32"));
    let size = 1u64 << (32 - len.parse::<u32>().unwrap());
    let (ip, base) = (u64::from(number(ip)), u64::from(number(base)));
    (base..base + size).contains(&ip)
}

fn name_matches(pattern: &str, name: &str) -> bool {
    let p = pattern.trim_matches('"');
    p.strip_suffix('*').map_or(p == name, |p| name.starts_with(p))
}

/// Reads `value`, `!= value`, `{ a, b }` or `!= { a, b }`.
fn operand(t: &[String], i: &mut usize) -> (bool, Vec<String>) {
    let neg = t[*i] == "!=";
    *i += usize::from(neg);
    if t[*i] != "{" {
        *i += 1;
        return (neg, vec![t[*i - 1].clone()]);
    }
    let end = *i + t[*i..].iter().position(|x| x == "}").unwrap();
    let v = t[*i + 1..end].to_vec();
    *i = end + 1;
    assert!(!v.is_empty(), "nft does not accept empty sets");
    (neg, v)
}

/// `{ key : action …, … }` → action for the key.
fn vmap(t: &[String], i: &mut usize, key: &str) -> Option<Vec<String>> {
    assert_eq!((t[*i].as_str(), t[*i + 1].as_str()), ("vmap", "{"));
    *i += 2;
    let mut found = None;
    while t[*i] != "}" {
        let k = t[*i].clone();
        assert_eq!(t[*i + 1], ":");
        let n = if t[*i + 2] == "goto" { 2 } else { 1 };
        if k.trim_matches('"') == key {
            assert!(found.is_none(), "duplicate key");
            found = Some(t[*i + 2..*i + 2 + n].to_vec());
        }
        *i += 2 + n;
    }
    *i += 1;
    found
}

impl Nft {
    pub fn parse(text: &str) -> Nft {
        let mut chains = HashMap::new();
        let (mut family, mut chain): (String, Option<(String, Chain)>) = Default::default();
        for line in text.lines() {
            let t = tokens(line);
            let w: Vec<_> = t.iter().map(String::as_str).collect();
            match w[..] {
                [] => {}
                ["add" | "delete", "table", "bridge" | "inet", "oxhive_net"] => {}
                ["table", f, "oxhive_net", "{"] => family = f.into(),
                ["chain", c, "{"] => chain = Some((c.into(), Chain { hook: None, rules: vec![] })),
                ["type", "filter", "hook", h, "priority", "0;", "policy", "accept;"] => {
                    chain.as_mut().unwrap().1.hook = Some(h.into());
                }
                ["}"] => {
                    if let Some((n, c)) = chain.take() {
                        assert!(chains.insert((family.clone(), n), c).is_none(), "duplicate chain");
                    }
                }
                _ => chain.as_mut().expect("rule outside a chain").1.rules.push(t),
            }
        }
        Nft(chains)
    }

    /// All the way from an interface of the switch to another one.
    pub fn crosses(&self, f: &Frame) -> bool {
        self.accepts("prerouting", f) && self.accepts("forward", f)
    }

    /// Goes through every chain attached to `hook`.
    pub fn accepts(&self, hook: &str, f: &Frame) -> bool {
        self.0
            .iter()
            .filter(|((family, _), c)| family == "bridge" && c.hook.as_deref() == Some(hook))
            .all(|((_, name), _)| self.run(name, f))
    }

    fn run(&self, name: &str, f: &Frame) -> bool {
        let chain = &self.0[&("bridge".to_string(), name.to_string())];
        for r in &chain.rules {
            match rule(r, f).as_deref() {
                None => {}
                Some([v]) if v == "accept" => return true,
                Some([v]) if v == "drop" => return false,
                Some([g, c]) if g == "goto" => return self.run(c, f),
                other => panic!("unknown action: {other:?}"),
            }
        }
        true // base chain policy, which applies after a goto
    }
}

fn rule(t: &[String], f: &Frame) -> Option<Vec<String>> {
    let mut i = 0;
    let check = |i: &mut usize, value: Option<&str>, eq: &dyn Fn(&str, &str) -> bool| {
        let (neg, set) = operand(t, i);
        value.is_some_and(|v| set.iter().any(|s| eq(s, v)) != neg)
    };
    let exact = |a: &str, b: &str| a == b;
    let block = |a: &str, b: &str| in_block(b, a);
    let ports = |a: &str, b: &str| {
        let (lo, hi) = a.split_once('-').unwrap_or((a, a));
        (lo.parse::<u16>().unwrap()..=hi.parse().unwrap()).contains(&b.parse().unwrap())
    };
    let ether = match f.body {
        Body::Ip(..) => "ip",
        Body::Arp { .. } => "arp",
        Body::Announce => "0x8035",
        Body::Other | Body::Ip6(..) => "ip6",
    };
    let is_ip = matches!(f.body, Body::Ip(..));
    let six = if let Body::Ip6(p, ..) = f.body { Some(p) } else { None };
    while i < t.len() {
        let next = |n: usize| t.get(i + n).map_or("", String::as_str);
        let ok = match (next(0), next(1), next(2)) {
            ("meta", "ibrname" | "obrname", _) => {
                i += 2;
                check(&mut i, Some(&f.bridge), &name_matches)
            }
            ("ether", "type", _) => {
                i += 2;
                check(&mut i, Some(ether), &exact)
            }
            ("ether", "saddr", "vmap") => {
                i += 2;
                return vmap(t, &mut i, &f.mac);
            }
            ("ether", "saddr", _) => {
                i += 2;
                check(&mut i, Some(&f.mac), &exact)
            }
            ("arp", "saddr", "ether") => {
                i += 3;
                let mac = if let Body::Arp { mac } = &f.body { Some(mac.as_str()) } else { None };
                check(&mut i, mac, &exact)
            }
            ("arp", "saddr", "ip") => {
                i += 3;
                check(&mut i, (ether == "arp").then_some(&f.ip), &block)
            }
            ("ip", "saddr", _) => {
                i += 2;
                check(&mut i, is_ip.then_some(&f.ip), &block)
            }
            ("ether", "daddr", _) => {
                i += 2;
                check(&mut i, f.to.as_ref().map(|t| t.0.as_str()), &exact)
            }
            ("ip", "daddr", _) => {
                i += 2;
                check(&mut i, f.to.as_ref().filter(|_| is_ip).map(|t| t.1.as_str()), &block)
            }
            ("ip", "protocol", _) => {
                i += 2;
                let p = if let Body::Ip(p, ..) = f.body { Some(p) } else { None };
                check(&mut i, p, &exact)
            }
            (proto @ ("tcp" | "udp"), way @ ("dport" | "sport"), _) => {
                i += 2;
                let port = match f.body {
                    Body::Ip(p, s, d) | Body::Ip6(p, s, d) if p == proto => Some(if way == "dport" { d } else { s }.to_string()),
                    _ => None,
                };
                check(&mut i, port.as_deref(), &ports)
            }
            ("ip6", "saddr", _) => {
                i += 2;
                check(&mut i, six.map(|_| f.ip.as_str()), &block)
            }
            ("ip6", "daddr", _) => {
                i += 2;
                check(&mut i, f.to.as_ref().filter(|_| six.is_some()).map(|t| t.1.as_str()), &block)
            }
            ("ip6", "nexthdr", "58") => {
                i += 3;
                six == Some("icmpv6")
            }
            // A ping is longer than any of the messages between neighbours that are let through.
            ("ip6", "length", _) => {
                i += 2;
                check(&mut i, six.map(|_| "64"), &exact)
            }
            ("icmpv6", "type", _) => {
                i += 2;
                check(&mut i, six.filter(|p| *p == "icmpv6").map(|_| "echo-request"), &exact)
            }
            ("ether", "vmap", _) => panic!("vmap without a field"),
            // Nothing here is ever too much; the kernel is asked about that in tests/netns.rs.
            ("meta", "pkttype", "{") => {
                assert_eq!(t[i + 2..i + 6].join(" "), "{ broadcast multicast }");
                i += 6;
                true
            }
            ("limit", "rate", "over") => return None,
            (field @ ("iifname" | "oifname"), "vmap", _) => {
                i += 1;
                return vmap(t, &mut i, if field == "iifname" { &f.iif } else { &f.oif });
            }
            ("ct", "state", "{") => {
                i += 2;
                check(&mut i, Some(f.state), &exact)
            }
            ("ct", "state", "vmap") => {
                i += 2;
                return vmap(t, &mut i, f.state);
            }
            ("counter", "drop", _) => return Some(vec!["drop".into()]),
            ("accept", ..) => return Some(vec!["accept".into()]),
            ("goto", c, _) => return Some(vec!["goto".into(), c.into()]),
            other => panic!("cannot parse {other:?} in {t:?}"),
        };
        if !ok {
            return None;
        }
    }
    panic!("rule without an action: {t:?}")
}
