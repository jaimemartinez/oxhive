//! Which addresses a webhook may reach. The check is made on the very addresses the connection
//! uses, so a name that changes its answer in between gains nothing.

use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Public,
    /// This machine or its networks: only if the configuration says so.
    Private,
    /// Link-local (where clouds keep their credentials), multicast and reserved: never.
    Never,
}

fn v4(ip: Ipv4Addr) -> Kind {
    let [a, b, c, _] = ip.octets();
    match (a, b, c) {
        (0, ..) | (169, 254, _) | (224.., ..) => Kind::Never,
        (192, 0, 2) | (198, 51, 100) | (203, 0, 113) => Kind::Never,
        (10 | 127, ..) | (172, 16..=31, _) | (192, 168, _) | (100, 64..=127, _) | (192, 0, 0) | (198, 18 | 19, _) => Kind::Private,
        _ => Kind::Public,
    }
}

fn v6(ip: Ipv6Addr) -> Kind {
    if let Some(ip) = ip.to_ipv4_mapped() {
        return v4(ip);
    }
    let s = ip.segments();
    let inner = |a: u16, b: u16| v4(Ipv4Addr::from((u32::from(a) << 16) | u32::from(b)));
    match s {
        _ if ip.is_loopback() => Kind::Private,
        [0xfc00..=0xfdff, ..] => Kind::Private,
        // Translated IPv4: what counts is where it ends up.
        [0x64, 0xff9b, 0, 0, 0, 0, a, b] => inner(a, b),
        [0x2002, a, b, ..] => inner(a, b),
        [0x2001, 0 | 0xdb8, ..] => Kind::Never,
        [0x2000..=0x3fff, ..] => Kind::Public,
        _ => Kind::Never,
    }
}

pub fn allowed(ip: IpAddr, private: bool) -> bool {
    let kind = match ip {
        IpAddr::V4(ip) => v4(ip),
        IpAddr::V6(ip) => v6(ip),
    };
    kind == Kind::Public || (private && kind == Kind::Private)
}

pub struct Resolver {
    pub private: bool,
}

impl Resolve for Resolver {
    fn resolve(&self, name: Name) -> Resolving {
        let private = self.private;
        Box::pin(async move {
            let found = tokio::net::lookup_host((name.as_str(), 0)).await?;
            let good: Vec<SocketAddr> = found.filter(|a| allowed(a.ip(), private)).collect();
            if good.is_empty() {
                return Err("the name leads to an address that is not allowed (see allow_private)".into());
            }
            Ok(Box::new(good.into_iter()) as Addrs)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        let check = |private, list: &[&str], want| {
            for a in list {
                assert_eq!(allowed(a.parse().unwrap(), private), want, "{a} with private={private}");
            }
        };
        let public = ["1.1.1.1", "172.32.0.1", "2606:4700::1", "64:ff9b::101:101"];
        let private = ["127.0.0.1", "10.0.0.1", "172.16.0.1", "192.168.1.1", "100.64.0.1", "::1", "fd00::1", "::ffff:127.0.0.1", "64:ff9b::7f00:1", "2002:a00:1::"];
        let never = ["0.0.0.0", "169.254.169.254", "224.0.0.1", "255.255.255.255", "::", "fe80::1", "ff02::1", "::ffff:169.254.169.254", "2001:db8::1", "2002:a9fe:a9fe::"];
        check(false, &public, true);
        check(true, &public, true);
        check(false, &private, false);
        check(true, &private, true);
        check(false, &never, false);
        check(true, &never, false);
    }
}
