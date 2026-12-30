// From: net/slirp.c
//
// Release 10.0.16 of QEMU: what the options are by themselves, what is wrong with them, and how a port to be sent on is written.
//
// Copyright (c) 2003-2008 Fabrice Bellard
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL
// THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
// THE SOFTWARE.
//! What a person writes after `-netdev user`, and the net that comes out of it.
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddrV4};
use std::path::PathBuf;

/// The options as they were given, with the names of `NetdevUserOptions`.
#[derive(Clone, Default, Debug)]
pub struct Options {
    pub hostname: Option<String>,
    pub restrict: bool,
    pub ipv4: Option<bool>,
    pub ipv6: Option<bool>,
    pub ip: Option<String>,
    pub net: Option<String>,
    pub host: Option<String>,
    pub tftp: Option<String>,
    pub tftp_server_name: Option<String>,
    pub bootfile: Option<String>,
    pub dhcpstart: Option<String>,
    pub dns: Option<String>,
    pub dnssearch: Vec<String>,
    pub domainname: Option<String>,
    pub ipv6_prefix: Option<String>,
    pub ipv6_prefixlen: Option<i64>,
    pub ipv6_host: Option<String>,
    pub ipv6_dns: Option<String>,
    pub smb: Option<String>,
    pub smbserver: Option<String>,
    pub hostfwd: Vec<String>,
    pub guestfwd: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Four {
    pub net: Ipv4Addr,
    pub mask: Ipv4Addr,
    /// The gateway, which is also the computer that the program runs in.
    pub host: Ipv4Addr,
    pub dns: Ipv4Addr,
    /// The first address that is given.
    pub first: Ipv4Addr,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Six {
    pub prefix: Ipv6Addr,
    pub len: u8,
    pub host: Ipv6Addr,
    pub dns: Ipv6Addr,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Config {
    pub four: Option<Four>,
    pub six: Option<Six>,
    pub restrict: bool,
    pub hostname: Option<String>,
    pub tftp: Option<PathBuf>,
    pub tftp_name: Option<String>,
    pub bootfile: Option<String>,
    pub domain: Option<String>,
    pub search: Vec<String>,
    /// The folder, and the address where it is.
    pub smb: Option<(PathBuf, Option<Ipv4Addr>)>,
    pub forwards: Vec<Forward>,
    pub inside: Vec<Inside>,
}

/// A port of this computer that is sent on to the guest.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Forward {
    pub udp: bool,
    pub here: SocketAddrV4,
    /// Nobody in particular is `0.0.0.0`: the first one that is given an address.
    pub there: SocketAddrV4,
}

/// A port of an address of the net where the guest finds something of this computer.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Inside {
    /// `None` for the address that is chosen by itself.
    pub at: Option<Ipv4Addr>,
    pub port: u16,
    pub what: Behind,
    /// As it was written.
    pub text: String,
}
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Behind {
    /// A program for each connection, by the shell.
    Program(String),
    /// A character device, the same for all.
    Device(String),
}

/// A number as `strtol` reads it, and what is behind it. Without a base, that which its first letters say.
fn number(text: &str, base: Option<u32>) -> Option<(i64, &str)> {
    let t = text.trim_start();
    let (minus, t) = t.strip_prefix('-').map_or((false, t.strip_prefix('+').unwrap_or(t)), |t| (true, t));
    let (t, base) = match base {
        Some(base) => (t, base),
        None => match t.strip_prefix("0x").or(t.strip_prefix("0X")) {
            Some(rest) if rest.starts_with(|c: char| c.is_ascii_hexdigit()) => (rest, 16),
            _ if t.starts_with('0') => (t, 8),
            _ => (t, 10),
        },
    };
    let len = t.find(|c: char| !c.is_digit(base)).unwrap_or(t.len());
    let n = i64::from_str_radix(&t[..len], base).ok()?;
    Some((if minus { -n } else { n }, &t[len..]))
}

/// An address with one to four parts, each one in the base that it says, as `inet_aton` takes it.
pub fn address(text: &str) -> Option<Ipv4Addr> {
    let text = text.split([' ', '\t', '\n']).next()?;
    let parts: Vec<u32> = text
        .split('.')
        .map(|p| p.starts_with(|c: char| c.is_ascii_digit()).then(|| number(p, None)).flatten().filter(|n| n.1.is_empty()).and_then(|n| u32::try_from(n.0).ok()))
        .collect::<Option<_>>()?;
    let (last, first) = parts.split_last()?;
    if first.len() > 3 || first.iter().any(|p| *p > 255) || u64::from(*last) >= 1 << (32 - 8 * first.len()) {
        return None;
    }
    let high = first.iter().enumerate().fold(0, |all, (n, p)| all | p << (24 - 8 * n));
    Some((high | last).into())
}

fn six(text: &str) -> Option<Ipv6Addr> {
    text.parse().ok()
}
pub fn mask6(len: u8) -> u128 {
    if len == 0 { 0 } else { u128::MAX << (128 - u32::from(len.min(128))) }
}

impl Four {
    fn read(o: &Options) -> Result<Four, String> {
        let mut four = Four { net: [10, 0, 2, 0].into(), mask: [255, 255, 255, 0].into(), host: [10, 0, 2, 2].into(), dns: [10, 0, 2, 3].into(), first: [10, 0, 2, 15].into() };
        if let Some(text) = o.net.clone().or(o.ip.as_ref().map(|ip| format!("{ip}/24"))) {
            let (net, mask) = match text.split_once('/') {
                None => {
                    let net = address(&text).ok_or("Failed to parse netmask")?;
                    (net, u32::MAX << (32 - by_itself(net.into())))
                }
                Some((net, mask)) => {
                    let net = address(net).ok_or("Failed to parse netmask")?;
                    let bits = match number(mask, Some(10)) {
                        Some((n, "")) => Some(n),
                        None if mask.is_empty() => Some(0),
                        _ => None,
                    };
                    let mask = match bits {
                        Some(n @ 4..=32) => u32::MAX << (32 - n),
                        Some(_) => return Err("Invalid netmask provided (must be in range 4-32)".into()),
                        None => address(mask).ok_or("Failed to parse netmask (trailing chars)")?.into(),
                    };
                    (net, mask)
                }
            };
            let net = u32::from(net) & mask;
            let at = |n: u32| Ipv4Addr::from(net | n & !mask);
            four = Four { net: net.into(), mask: mask.into(), host: at(0x202), dns: at(0x203), first: at(0x20f) };
        }
        let one = |text: &Option<String>, by_itself, wrong: &str| text.as_ref().map_or(Ok(by_itself), |t| address(t).ok_or(wrong.to_string()));
        four.host = one(&o.host, four.host, "Failed to parse host")?;
        if !four.has(four.host) {
            return Err("Host doesn't belong to network".into());
        }
        four.dns = one(&o.dns, four.dns, "Failed to parse DNS")?;
        if o.restrict && !four.has(four.dns) {
            return Err("DNS doesn't belong to network".into());
        }
        if four.dns == four.host {
            return Err("DNS must be different from host".into());
        }
        four.first = one(&o.dhcpstart, four.first, "Failed to parse DHCP start address")?;
        if !four.has(four.first) {
            return Err("DHCP doesn't belong to network".into());
        }
        if four.first == four.host || four.first == four.dns {
            return Err("DHCP must be different from host and DNS".into());
        }
        Ok(four)
    }
    pub fn has(&self, a: Ipv4Addr) -> bool {
        a & self.mask == self.net
    }
    /// The address of everybody in this net.
    pub fn all(&self) -> Ipv4Addr {
        self.net | !self.mask
    }
}
/// How many bits are of the net when nobody says it.
fn by_itself(net: u32) -> u32 {
    match net {
        n if n >> 31 == 0 => 8,
        n if n & 0xfff0_0000 == 0xac10_0000 => 12,
        n if n >> 30 == 2 => 16,
        n if n & 0xffff_0000 == 0xc0a8_0000 => 16,
        n if n & 0xffff_0000 == 0xc612_0000 => 15,
        n if n >> 29 == 7 => 24,
        _ => 28,
    }
}

impl Six {
    fn read(o: &Options) -> Result<Six, String> {
        let prefix = six(o.ipv6_prefix.as_deref().unwrap_or("fec0::")).ok_or("Failed to parse IPv6 prefix")?;
        let len = match o.ipv6_prefixlen.unwrap_or(0) {
            0 => 64,
            n => u8::try_from(n).ok().filter(|n| *n <= 126).ok_or("Invalid IPv6 prefix provided (IPv6 prefix length must be between 0 and 126)")?,
        };
        let mut all = Six { prefix, len, host: (u128::from(prefix) | 2).into(), dns: (u128::from(prefix) | 3).into() };
        if let Some(host) = &o.ipv6_host {
            all.host = six(host).ok_or("Failed to parse IPv6 host")?;
            if !all.has(all.host) {
                return Err("IPv6 Host doesn't belong to network".into());
            }
        }
        if let Some(dns) = &o.ipv6_dns {
            all.dns = six(dns).ok_or("Failed to parse IPv6 DNS")?;
            if o.restrict && !all.has(all.dns) {
                return Err("IPv6 DNS doesn't belong to network".into());
            }
        }
        Ok(all)
    }
    pub fn has(&self, a: Ipv6Addr) -> bool {
        (u128::from(a) ^ u128::from(self.prefix)) & mask6(self.len) == 0
    }
}

impl Config {
    pub fn read(o: &Options) -> Result<Config, String> {
        let four = !(o.ipv6 == Some(true) && o.ipv4.is_none() || o.ipv4 == Some(false));
        let six = !(o.ipv4 == Some(true) && o.ipv6.is_none() || o.ipv6 == Some(false));
        if !four && (o.net.is_some() || o.ip.is_some() || o.host.is_some() || o.dns.is_some()) {
            return Err("IPv4 disabled but netmask/host/dns provided".into());
        }
        if !six && (o.ipv6_prefix.is_some() || o.ipv6_host.is_some() || o.ipv6_dns.is_some()) {
            return Err("IPv6 disabled but prefix/host6/dns6 provided".into());
        }
        if !four && !six {
            return Err("IPv4 and IPv6 disabled".into());
        }
        // What is wrong in one that is off is said too.
        let its = Four::read(o)?;
        let server = o.smbserver.as_ref().map(|s| address(s).ok_or("Failed to parse SMB address")).transpose()?.filter(|a| !a.is_unspecified());
        let its6 = Six::read(o)?;
        if o.domainname.as_ref().is_some_and(String::is_empty) {
            return Err("'domainname' parameter cannot be empty".into());
        }
        for (name, text) in [("domainname", &o.domainname), ("vhostname", &o.hostname), ("tftp-server-name", &o.tftp_server_name)] {
            if text.as_ref().is_some_and(|t| t.len() > 255) {
                return Err(format!("'{name}' parameter cannot exceed 255 bytes"));
            }
        }
        // The last one written is the first one done.
        let forwards = o.hostfwd.iter().rev().map(|t| Forward::read(t)).collect::<Result<_, _>>();
        let inside = o.guestfwd.iter().rev().map(|t| Inside::read(t)).collect::<Result<_, _>>();
        // Those of the guest are put before.
        let inside = inside?;
        let forwards = forwards?;
        Ok(Config {
            four: four.then_some(its),
            six: six.then_some(its6),
            restrict: o.restrict,
            hostname: o.hostname.clone(),
            tftp: o.tftp.clone().map(PathBuf::from),
            tftp_name: o.tftp_server_name.clone(),
            bootfile: o.bootfile.clone(),
            domain: o.domainname.clone(),
            search: o.dnssearch.clone(),
            smb: o.smb.clone().map(|s| (s.into(), server)),
            forwards,
            inside,
        })
    }
}

/// Up to a letter, and what is behind it.
fn cut<'a>(text: &mut &'a str, at: char) -> Option<&'a str> {
    let (one, rest) = text.split_once(at)?;
    *text = rest;
    Some(one)
}
fn address_or_any(text: &str) -> Option<Ipv4Addr> {
    if text.is_empty() { Some(Ipv4Addr::UNSPECIFIED) } else { address(text) }
}
fn port(text: &str, least: i64) -> Option<u16> {
    number(text, None).and_then(|n| u16::try_from(n.0).ok()).filter(|n| i64::from(*n) >= least)
}

impl Forward {
    /// `[tcp|udp]:[address]:port-[guest]:port`
    pub fn read(text: &str) -> Result<Forward, String> {
        let one = || {
            let mut t = text;
            let udp = match cut(&mut t, ':').ok_or("No : separators")? {
                "tcp" | "" => false,
                "udp" => true,
                _ => return Err("Bad protocol name"),
            };
            let here = address_or_any(cut(&mut t, ':').ok_or("Missing : separator")?).ok_or("Bad host address")?;
            let here = SocketAddrV4::new(here, port(cut(&mut t, '-').ok_or("Bad host port separator")?, 0).ok_or("Bad host port")?);
            let there = address_or_any(cut(&mut t, ':').ok_or("Missing guest address")?).ok_or("Bad guest address")?;
            Ok(Forward { udp, here, there: SocketAddrV4::new(there, port(t, 1).ok_or("Bad guest port")?) })
        };
        one().map_err(|why| format!("Invalid host forwarding rule '{text}' ({why})"))
    }
    /// The one that is to be taken away, `[tcp|udp]:[address]:port`: whether it is of UDP, and where it is.
    pub fn read_gone(text: &str) -> Option<(bool, SocketAddrV4)> {
        let mut t = text;
        let udp = match cut(&mut t, ':')? {
            "tcp" | "" => false,
            "udp" => true,
            _ => return None,
        };
        let here = address_or_any(cut(&mut t, ':')?)?;
        let port = number(t, Some(10)).filter(|n| n.1.is_empty())?.0;
        Some((udp, SocketAddrV4::new(here, port as u16)))
    }
}

impl Inside {
    /// `[tcp]:server:port-device` or `[tcp]:server:port-cmd:program`
    pub fn read(text: &str) -> Result<Inside, String> {
        let one = || {
            let mut t = text;
            if !matches!(cut(&mut t, ':')?, "tcp" | "") {
                return None;
            }
            let at = address_or_any(cut(&mut t, ':')?)?;
            let (port, rest) = number(cut(&mut t, '-')?, Some(10))?;
            let port = u16::try_from(port).ok().filter(|n| *n > 0 && rest.is_empty())?;
            let what = t.strip_prefix("cmd:").map_or_else(|| Behind::Device(t.into()), |c| Behind::Program(c.into()));
            Some(Inside { at: Some(at).filter(|a| !a.is_unspecified()), port, what, text: text.into() })
        };
        one().ok_or_else(|| format!("Invalid guest forwarding rule '{text}'"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn four(o: Options) -> [String; 5] {
        let f = Config::read(&o).unwrap().four.unwrap();
        [f.net, f.mask, f.host, f.dns, f.first].map(|a| a.to_string())
    }
    fn wrong(o: Options) -> String {
        Config::read(&o).unwrap_err()
    }
    fn s(text: &str) -> Option<String> {
        Some(text.into())
    }

    #[test]
    fn addresses() {
        for (text, is) in [("10.0.2.15", "10.0.2.15"), ("10.1", "10.0.0.1"), ("1.2.772", "1.2.3.4"), ("0x7f000001", "127.0.0.1"), ("010.0.0.1", "8.0.0.1"), ("0", "0.0.0.0")] {
            assert_eq!(address(text).unwrap().to_string(), is, "{text}");
        }
        for text in ["", "x", "1.2.3.4.5", "256.1.1.1", "1.2.3.256", "1..2", "-1", "1.2.3.4x", "4294967296", "1.2.3."] {
            assert_eq!(address(text), None, "{text}");
        }
    }

    #[test]
    fn nets() {
        assert_eq!(four(Options::default()), ["10.0.2.0", "255.255.255.0", "10.0.2.2", "10.0.2.3", "10.0.2.15"]);
        assert_eq!(four(Options { net: s("192.168.5.0"), ..Default::default() }), ["192.168.0.0", "255.255.0.0", "192.168.2.2", "192.168.2.3", "192.168.2.15"]);
        assert_eq!(four(Options { net: s("172.20.0.0"), ..Default::default() })[1], "255.240.0.0");
        assert_eq!(four(Options { ip: s("10.0.5.0"), ..Default::default() }), ["10.0.5.0", "255.255.255.0", "10.0.5.2", "10.0.5.3", "10.0.5.15"]);
        assert_eq!(four(Options { net: s("10.0.0.0/255.255.0.0"), ..Default::default() })[2], "10.0.2.2");
        assert_eq!(wrong(Options { net: s("10.0.0.0/99"), ..Default::default() }), "Invalid netmask provided (must be in range 4-32)");
        assert_eq!(wrong(Options { net: s("10.0.0.0/8x"), ..Default::default() }), "Failed to parse netmask (trailing chars)");
        assert_eq!(wrong(Options { dns: s("10.0.2.2"), ..Default::default() }), "DNS must be different from host");
        assert_eq!(wrong(Options { dhcpstart: s("10.0.2.3"), ..Default::default() }), "DHCP must be different from host and DNS");
        // Of one address there is no room for all.
        assert!(Config::read(&Options { net: s("10.0.0.0/32"), ..Default::default() }).is_err());
    }

    #[test]
    fn which_there_are() {
        let both = |ipv4, ipv6| Config::read(&Options { ipv4, ipv6, ..Default::default() }).map(|c| (c.four.is_some(), c.six.is_some()));
        assert_eq!(both(None, None), Ok((true, true)));
        assert_eq!((both(Some(true), None), both(None, Some(true))), (Ok((true, false)), Ok((false, true))));
        assert_eq!((both(Some(false), None), both(Some(true), Some(true))), (Ok((false, true)), Ok((true, true))));
        assert_eq!(both(Some(false), Some(false)).unwrap_err(), "IPv4 and IPv6 disabled");
        assert_eq!(wrong(Options { ipv6_prefixlen: Some(127), ..Default::default() }), "Invalid IPv6 prefix provided (IPv6 prefix length must be between 0 and 126)");
        assert_eq!(wrong(Options { ipv6_host: s("1::1"), ..Default::default() }), "IPv6 Host doesn't belong to network");
    }

    #[test]
    fn ports() {
        let f = Forward::read("tcp:127.0.0.1:2222-:22").unwrap();
        assert_eq!((f.udp, f.here.to_string(), f.there.to_string()), (false, "127.0.0.1:2222".into(), "0.0.0.0:22".into()));
        assert!(Forward::read("udp::0x35-10.0.2.20:53").is_ok_and(|f| f.udp && f.here.port() == 53));
        for (text, why) in [("x", "No : separators"), ("sctp::1-:2", "Bad protocol name"), ("tcp:1", "Missing : separator"), ("tcp:x:1-:2", "Bad host address"), ("tcp::1", "Bad host port separator"), ("tcp::70000-:2", "Bad host port"), ("tcp::1-2", "Missing guest address"), ("tcp::1-:0", "Bad guest port")] {
            assert_eq!(Forward::read(text).unwrap_err(), format!("Invalid host forwarding rule '{text}' ({why})"));
        }
        assert_eq!(Forward::read_gone("udp::53"), Some((true, "0.0.0.0:53".parse().unwrap())));
        assert_eq!((Forward::read_gone("tcp:1"), Forward::read_gone("tcp::1x")), (None, None));
        assert_eq!(Inside::read("tcp:10.0.2.100:80-cmd:cat -n").unwrap().what, Behind::Program("cat -n".into()));
        assert!(Inside::read("udp:10.0.2.100:80-x").is_err() && Inside::read("tcp:10.0.2.100:0-x").is_err());
    }
}
