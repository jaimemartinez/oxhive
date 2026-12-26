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

/// An address of this very machine, whatever its kind: only those can be taken.
fn ours(ip: IpAddr) -> bool {
    std::net::UdpSocket::bind((ip.to_canonical(), 0)).is_ok()
}

/// This node or a private network: what nobody reaches from outside, but this node does.
pub fn is_inside(ip: IpAddr) -> bool {
    !allowed(ip, false) && allowed(ip, true) || allowed(ip, false) && ours(ip)
}

/// What a destination may reach.
#[derive(Clone, Copy, Debug)]
pub enum Reach {
    /// As root wrote it.
    File { private: bool },
    /// Of whoever adds it from the page. `inside` was accepted, and without encryption (`plain`) it never goes outside.
    Page { inside: bool, plain: bool },
}

impl Reach {
    pub fn fits(self, ip: IpAddr) -> bool {
        match self {
            Self::File { private } => allowed(ip, private),
            Self::Page { inside, plain } => allowed(ip, inside) && if is_inside(ip) { inside } else { !plain },
        }
    }
}

/// `host` may be an address, also between brackets.
pub async fn addresses(host: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
    Ok(tokio::net::lookup_host((host.trim_matches(['[', ']']), port)).await?.collect())
}

/// The very addresses to connect to.
pub async fn reachable(host: &str, port: u16, reach: Reach) -> Result<Vec<SocketAddr>, Box<dyn std::error::Error + Send + Sync>> {
    let good: Vec<_> = addresses(host, port).await?.into_iter().filter(|a| reach.fits(a.ip())).collect();
    if good.is_empty() {
        return Err(match reach {
            Reach::File { .. } => "the name leads to an address that is not allowed (see allow_private)",
            Reach::Page { .. } => "it leads to an address that is not allowed, or that nobody accepted: remove it and add it again",
        }
        .into());
    }
    Ok(good)
}

pub struct Resolver {
    pub reach: Reach,
}

impl Resolve for Resolver {
    fn resolve(&self, name: Name) -> Resolving {
        let reach = self.reach;
        Box::pin(async move { Ok(Box::new(reachable(name.as_str(), 0, reach).await?.into_iter()) as Addrs) })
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
        for ip in never {
            assert!(!is_inside(ip.parse().unwrap()) && !Reach::Page { inside: true, plain: false }.fits(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn from_the_page_nothing_goes_inside_or_unencrypted_by_itself() {
        let fits = |ip: &str, inside, plain| Reach::Page { inside, plain }.fits(ip.parse().unwrap());
        assert!(ours("127.0.0.1".parse().unwrap()) && !ours("1.1.1.1".parse().unwrap()));
        for ip in ["127.0.0.1", "10.0.0.1", "::ffff:127.0.0.1"] {
            assert!(!fits(ip, false, false) && fits(ip, true, false) && fits(ip, true, true), "{ip}");
        }
        assert!(fits("1.1.1.1", false, false) && fits("1.1.1.1", true, false) && !fits("1.1.1.1", true, true));
    }
}
