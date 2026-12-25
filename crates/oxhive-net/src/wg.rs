//! WireGuard, spoken to the kernel without any program: `wg` is not always there, and the private
//! key goes nowhere else. The one that the kernel gives back is never looked at.

use crate::door::Seen;
use crate::error::{Error, Result};
use crate::model::{Cidr, Key};
use crate::netlink::{DUMP, NESTED, Socket, With, attr, attrs};
use crate::plan::Mesh;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

/// The nodes call each other this often, so that a firewall in between does not forget them.
const KEEPALIVE: u16 = 10;

const CONTROL: u16 = 0x10;

fn endpoint_bytes(a: SocketAddr) -> Vec<u8> {
    let (family, port) = (if a.is_ipv4() { 2u16 } else { 10 }, a.port().to_be_bytes());
    let mut b = family.to_ne_bytes().to_vec();
    b.extend(port);
    match a.ip() {
        IpAddr::V4(ip) => {
            b.extend(ip.octets());
            b.extend([0; 8]);
        }
        IpAddr::V6(ip) => {
            b.extend([0; 4]);
            b.extend(ip.octets());
            b.extend([0; 4]);
        }
    }
    b
}

fn endpoint_from(b: &[u8]) -> Option<SocketAddr> {
    let port = u16::from_be_bytes([*b.get(2)?, *b.get(3)?]);
    let ip = match u16::from_ne_bytes([b[0], b[1]]) {
        2 => IpAddr::V4(Ipv4Addr::from(<[u8; 4]>::try_from(b.get(4..8)?).ok()?)),
        10 => IpAddr::V6(Ipv6Addr::from(<[u8; 16]>::try_from(b.get(8..24)?).ok()?)),
        _ => return None,
    };
    Some(SocketAddr::new(ip, port))
}

struct Talk {
    socket: Socket,
    family: u16,
}

impl Talk {
    fn open() -> Result<Self> {
        let mut t = Talk { socket: Socket::open(With::Modules)?, family: CONTROL };
        let found = t.ask(3, 0, &attr(2, b"wireguard\0")).map_err(|_| Error::Unsupported("This kernel has no WireGuard, which networks between nodes and remote access need".into()))?;
        let id = found.iter().flat_map(|m| attrs(m)).find(|(k, _)| *k == 1).and_then(|(_, v)| Some(u16::from_ne_bytes(v.try_into().ok()?)));
        t.family = id.ok_or_else(|| Error::internal("The kernel did not say how to talk to WireGuard"))?;
        Ok(t)
    }

    /// The answers, without their headers.
    fn ask(&mut self, command: u8, flags: u16, body: &[u8]) -> Result<Vec<Vec<u8>>> {
        let (all, _) = self.socket.ask(self.family, flags, &[&[command, 1, 0, 0], body].concat())?;
        Ok(all.iter().map(|m| m.get(4..).unwrap_or_default().to_vec()).collect())
    }
}

fn name(interface: &str) -> Vec<u8> {
    attr(2, format!("{interface}\0").as_bytes())
}

/// Without its address, which is not WireGuard's business.
pub fn read(interface: &str) -> Result<Mesh> {
    let mut mesh = Mesh::default();
    let key = |v: &[u8]| v.try_into().ok().map(Key).filter(|k| k.0 != [0; 32]);
    for m in Talk::open()?.ask(0, DUMP, &name(interface))? {
        for (k, v) in attrs(&m) {
            match k {
                4 => mesh.key = key(v),
                6 => mesh.port = v.try_into().map_or(0, u16::from_ne_bytes),
                8 => {
                    for (_, p) in attrs(v) {
                        let p = attrs(p);
                        let get = |k| p.iter().find(|(x, _)| *x == k).map(|(_, v)| *v);
                        if let Some(id) = get(1).and_then(key) {
                            mesh.peers.insert(id, get(4).and_then(endpoint_from));
                        }
                    }
                }
                _ => {}
            }
        }
    }
    Ok(mesh)
}

/// What is known of an interface for devices: its key, its port and each one of them.
pub fn devices(interface: &str) -> Result<(Option<Key>, u16, Vec<Seen>)> {
    let (mut own, mut port, mut out) = (None, 0, Vec::<Seen>::new());
    let key = |v: &[u8]| v.try_into().ok().map(Key).filter(|k| k.0 != [0; 32]);
    let number = |v: Option<&[u8]>| v.and_then(|v| v.first_chunk::<8>()).map_or(0, |b| u64::from_ne_bytes(*b));
    for m in Talk::open()?.ask(0, DUMP, &name(interface))? {
        for (k, v) in attrs(&m) {
            match k {
                4 => own = key(v),
                6 => port = v.try_into().map_or(0, u16::from_ne_bytes),
                8 => {
                    for (_, p) in attrs(v) {
                        let p = attrs(p);
                        let get = |k| p.iter().find(|(x, _)| *x == k).map(|(_, v)| *v);
                        let Some(id) = get(1).and_then(key) else { continue };
                        // Nothing unless it is exactly one, whole: whoever asks sets it again.
                        let ranges: Vec<_> = get(9).map(attrs).unwrap_or_default().into_iter().map(|(_, r)| attrs(r)).collect();
                        let address = match &ranges[..] {
                            [r] if r.contains(&(3, &[32u8][..])) => r.iter().find(|(k, _)| *k == 2).and_then(|(_, v)| <[u8; 4]>::try_from(*v).ok()).map(Ipv4Addr::from),
                            _ => None,
                        };
                        // One with much to say comes in two parts; the second only has more ranges.
                        if let Some(before) = out.iter_mut().find(|d| d.key == id) {
                            before.address = None;
                            continue;
                        }
                        out.push(Seen { key: id, address, from: get(4).and_then(endpoint_from).map(|e| e.ip()), last: Some(number(get(6))).filter(|t| *t > 0), received: number(get(7)), sent: number(get(8)) });
                    }
                }
                _ => {}
            }
        }
    }
    Ok((own, port, out))
}

/// Lets a device in, only with its address. It is the one that calls, from wherever it is.
pub fn set_device(interface: &str, device: &Key, ip: Ipv4Addr) -> Result<()> {
    change(interface, &ranges(device, &[ip.into()]))
}

/// The side of a device, which has a program of its own for this: only for the trials.
#[doc(hidden)]
pub fn call(interface: &str, node: &Key, at: SocketAddr, to: &[Cidr]) -> Result<()> {
    change(interface, &[ranges(node, to), attr(4, &endpoint_bytes(at))].concat())
}

fn ranges(peer: &Key, to: &[Cidr]) -> Vec<u8> {
    let one = |c: &Cidr| attr(NESTED, &[attr(1, &2u16.to_ne_bytes()), attr(2, &c.base().octets()), attr(3, &[c.mask().count_ones() as u8])].concat());
    [attr(1, &peer.0), attr(3, &2u32.to_ne_bytes()), attr(9 | NESTED, &to.iter().flat_map(one).collect::<Vec<_>>())].concat()
}

pub fn set_key(interface: &str, private: &[u8; 32], port: u16) -> Result<()> {
    let body = [name(interface), attr(3, private), attr(6, &port.to_ne_bytes())].concat();
    Talk::open()?.ask(1, 0, &body).map_err(|e| Error::internal(format!("WireGuard cannot use UDP port {port}: {e}")))?;
    Ok(())
}

/// Lets a node in, only with the address that its key gives it.
pub fn set_peer(interface: &str, peer: &Key, endpoint: Option<SocketAddr>) -> Result<()> {
    let address = [attr(1, &10u16.to_ne_bytes()), attr(2, &peer.address().octets()), attr(3, &[128])].concat();
    let mut body = [attr(1, &peer.0), attr(3, &2u32.to_ne_bytes()), attr(5, &KEEPALIVE.to_ne_bytes())].concat();
    body.extend(attr(9 | NESTED, &attr(NESTED, &address)));
    body.extend(endpoint.map(|e| attr(4, &endpoint_bytes(e))).unwrap_or_default());
    change(interface, &body)
}

pub fn remove_peer(interface: &str, peer: &Key) -> Result<()> {
    change(interface, &[attr(1, &peer.0), attr(3, &1u32.to_ne_bytes())].concat())
}

fn change(interface: &str, peer: &[u8]) -> Result<()> {
    let body = [name(interface), attr(8 | NESTED, &attr(NESTED, peer))].concat();
    Talk::open()?.ask(1, 0, &body)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_come_back_as_they_went() {
        for e in ["192.0.2.1:14790", "[2001:db8::1]:9"] {
            assert_eq!(endpoint_from(&endpoint_bytes(e.parse().unwrap())), Some(e.parse().unwrap()));
        }
    }
}
