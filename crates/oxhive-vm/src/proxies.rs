//! Who is behind a proxy. Only the ones on the list are believed, and only about the step before them: whoever is not on it
//! could write anything there, so for the others the address is the one of the connection.

use axum::http::{HeaderMap, header};
use std::net::{IpAddr, SocketAddr};
use std::str::FromStr;
use std::sync::Arc;

/// More steps than any company has.
const MOST: usize = 32;

/// An address, or a network like `192.0.2.0/24`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Net(IpAddr, u8);

fn bits(ip: IpAddr) -> (u128, u8) {
    match ip.to_canonical() {
        IpAddr::V4(a) => (u128::from(a.to_bits()) << 96, 32),
        IpAddr::V6(a) => (a.to_bits(), 128),
    }
}

impl Net {
    fn has(&self, ip: IpAddr) -> bool {
        let ((a, long), (b, other)) = (bits(self.0), bits(ip));
        long == other && (self.1 == 0 || (a ^ b) >> (128 - u32::from(self.1)) == 0)
    }
}

impl FromStr for Net {
    type Err = String;
    fn from_str(t: &str) -> Result<Self, String> {
        let bad = || format!("{t} is not an address, like 192.0.2.1, or a network, like 192.0.2.0/24");
        let (ip, len) = t.trim().split_once('/').map_or((t.trim(), None), |(a, l)| (a, Some(l)));
        let ip = ip.parse::<IpAddr>().map_err(|_| bad())?.to_canonical();
        let whole = bits(ip).1;
        let len = len.map_or(Ok(whole), str::parse).map_err(|_| bad())?;
        if len > whole {
            return Err(bad());
        }
        if len == 0 {
            return Err("That would believe everybody about who they are".into());
        }
        Ok(Self(ip, len))
    }
}

#[derive(Clone, Default)]
pub struct Proxies(Arc<Vec<Net>>);

impl Proxies {
    pub fn new(all: Vec<Net>) -> Self {
        Self(all.into())
    }

    pub fn has(&self, ip: IpAddr) -> bool {
        self.0.iter().any(|n| n.has(ip))
    }

    /// Who makes the request, that came from `peer`. The port of somebody else's connection is not known.
    pub fn client(&self, peer: SocketAddr, h: &HeaderMap) -> SocketAddr {
        if !self.has(peer.ip()) {
            return peer;
        }
        let all = |name| h.get_all(name).iter().map(|v| v.to_str().unwrap_or("?")).collect::<Vec<_>>().join(",");
        let old = h.contains_key("x-forwarded-for").then(|| self.walk(peer.ip(), all("x-forwarded-for").split(',').map(address)));
        let new = h.contains_key(header::FORWARDED).then(|| self.walk(peer.ip(), all("forwarded").split(',').map(for_of)));
        let client = match (old, new) {
            // A proxy writes one of the two and may let the other through as the client sent it.
            (Some(a), Some(b)) if a != b => peer.ip(),
            (a, b) => a.or(b).unwrap_or(peer.ip()),
        };
        if client == peer.ip() { peer } else { SocketAddr::new(client, 0) }
    }

    /// From the last step to the first: each one is said by the next, so it ends at the first that is not on the list.
    fn walk(&self, peer: IpAddr, steps: impl DoubleEndedIterator<Item = Option<IpAddr>>) -> IpAddr {
        let mut last = peer;
        for step in steps.rev().take(MOST) {
            let Some(ip) = step else { break };
            last = ip;
            if !self.has(ip) {
                break;
            }
        }
        last
    }
}

/// With or without a port.
fn address(t: &str) -> Option<IpAddr> {
    let t = t.trim();
    let bare = t.strip_prefix('[').and_then(|t| t.strip_suffix(']')).unwrap_or(t);
    let ip = bare.parse::<IpAddr>().or_else(|_| t.parse::<SocketAddr>().map(|a| a.ip()));
    ip.ok().map(|ip| ip.to_canonical())
}

/// Of `for=192.0.2.60;proto=http;by=203.0.113.43`. A comma inside quotes gives nothing that is an address.
fn for_of(t: &str) -> Option<IpAddr> {
    let mut found = t.split(';').filter_map(|p| p.split_once('=')).filter(|(k, _)| k.trim().eq_ignore_ascii_case("for"));
    let (_, v) = found.next()?;
    let v = v.trim();
    found.next().is_none().then(|| address(v.strip_prefix('"').and_then(|v| v.strip_suffix('"')).unwrap_or(v)))?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn from(peer: &str, trusted: &[&str], headers: &[(&'static str, &str)]) -> String {
        let mut h = HeaderMap::new();
        for (k, v) in headers {
            h.append(*k, v.parse().unwrap());
        }
        let all = Proxies::new(trusted.iter().map(|t| t.parse().unwrap()).collect());
        all.client(SocketAddr::new(peer.parse().unwrap(), 7), &h).ip().to_string()
    }

    #[test]
    fn only_the_ones_on_the_list_are_believed() {
        let told = [("x-forwarded-for", "198.51.100.7")];
        assert_eq!(from("192.0.2.1", &[], &told), "192.0.2.1");
        assert_eq!(from("192.0.2.1", &["192.0.2.2", "2001:db8::/32"], &told), "192.0.2.1");
        assert_eq!(from("192.0.2.1", &["192.0.2.0/24"], &told), "198.51.100.7");
        assert_eq!(from("::ffff:192.0.2.1", &["192.0.2.1"], &told), "198.51.100.7");
        assert_eq!(from("192.0.2.1", &["192.0.2.1"], &[]), "192.0.2.1");
    }

    #[test]
    fn what_the_client_wrote_before_the_proxy_does_not_count() {
        let mine = ["192.0.2.1", "10.0.0.0/8"];
        for (steps, who) in [
            ("203.0.113.9, 198.51.100.7", "198.51.100.7"),
            ("203.0.113.9, 198.51.100.7, 10.1.1.1", "198.51.100.7"),
            ("203.0.113.9, unknown, 10.1.1.1", "10.1.1.1"),
            ("nothing", "192.0.2.1"),
            ("", "192.0.2.1"),
            ("198.51.100.7:4711", "198.51.100.7"),
            ("[2001:db8::7]:4711", "2001:db8::7"),
            ("2001:db8::7", "2001:db8::7"),
        ] {
            assert_eq!(from("192.0.2.1", &mine, &[("x-forwarded-for", steps)]), who, "{steps}");
        }
        assert_eq!(from("192.0.2.1", &mine, &[("x-forwarded-for", "203.0.113.9"), ("x-forwarded-for", "198.51.100.7")]), "198.51.100.7", "in two lines");
        for (steps, who) in [
            ("for=203.0.113.9, For=\"[2001:db8::7]:4711\";proto=https;by=10.1.1.1", "2001:db8::7"),
            ("for=198.51.100.7;for=203.0.113.9", "192.0.2.1"),
            ("for=_hidden", "192.0.2.1"),
            ("proto=https", "192.0.2.1"),
            ("for=\"a,for=203.0.113.9\"", "192.0.2.1"),
        ] {
            assert_eq!(from("192.0.2.1", &mine, &[("forwarded", steps)]), who, "{steps}");
        }
        let both = |a, b| from("192.0.2.1", &mine, &[("x-forwarded-for", a), ("forwarded", b)]);
        assert_eq!(both("198.51.100.7", "for=198.51.100.7"), "198.51.100.7");
        assert_eq!(both("198.51.100.7", "for=203.0.113.9"), "192.0.2.1", "one of them is of the client, and nobody knows which");
    }

    #[test]
    fn a_list_is_read_whole_or_not_at_all() {
        for bad in ["", "proxy", "192.0.2.1/33", "0.0.0.0/0", "::/0", "192.0.2.1/x"] {
            assert!(bad.parse::<Net>().is_err(), "{bad}");
        }
        assert!("2001:db8::/32".parse::<Net>().unwrap().has("2001:db8:1::1".parse().unwrap()));
        assert!(!"1.0.0.0/8".parse::<Net>().unwrap().has("100::1".parse().unwrap()), "one of IPv6 is never one of IPv4");
    }
}
