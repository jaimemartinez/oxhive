//! WireGuard, spoken to the kernel without any program: `wg` is not always there, and the private
//! key goes nowhere else. The one that the kernel gives back is never looked at.

use crate::error::{Error, Result};
use crate::model::Key;
use crate::plan::Mesh;
use rustix::net::{AddressFamily, SocketFlags, SocketType, netlink, socket_with, sockopt};
use std::fs::File;
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

/// The nodes call each other this often, so that a firewall in between does not forget them.
const KEEPALIVE: u16 = 10;

const REQUEST: u16 = 1;
const ACK: u16 = 4;
const DUMP: u16 = 0x300;
const NESTED: u16 = 0x8000;
const ERROR: u16 = 2;
const DONE: u16 = 3;
const CONTROL: u16 = 0x10;

fn attr(kind: u16, value: &[u8]) -> Vec<u8> {
    let mut a = ((value.len() + 4) as u16).to_ne_bytes().to_vec();
    a.extend(kind.to_ne_bytes());
    a.extend(value);
    a.resize(a.len().next_multiple_of(4), 0);
    a
}

/// What does not add up is left out: it comes from the kernel, but its size is still checked.
fn attrs(mut b: &[u8]) -> Vec<(u16, &[u8])> {
    let mut out = Vec::new();
    while b.len() >= 4 {
        let len = usize::from(u16::from_ne_bytes([b[0], b[1]]));
        if len < 4 || len > b.len() {
            break;
        }
        out.push((u16::from_ne_bytes([b[2], b[3]]) & 0x3fff, &b[4..len]));
        b = &b[len.next_multiple_of(4).min(b.len())..];
    }
    out
}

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
    socket: File,
    family: u16,
}

impl Talk {
    fn open() -> Result<Self> {
        let fail = |e| Error::internal(format!("The kernel does not answer about WireGuard: {e}"));
        let fd = socket_with(AddressFamily::NETLINK, SocketType::RAW, SocketFlags::CLOEXEC, Some(netlink::GENERIC)).map_err(fail)?;
        sockopt::set_socket_timeout(&fd, sockopt::Timeout::Recv, Some(Duration::from_secs(5))).map_err(fail)?;
        let mut t = Talk { socket: File::from(fd), family: CONTROL };
        let found = t.ask(3, 0, &attr(2, b"wireguard\0")).map_err(|_| Error::Unsupported("This kernel has no WireGuard, which networks between nodes need".into()))?;
        let id = found.iter().flat_map(|m| attrs(m)).find(|(k, _)| *k == 1).and_then(|(_, v)| Some(u16::from_ne_bytes(v.try_into().ok()?)));
        t.family = id.ok_or_else(|| Error::internal("The kernel did not say how to talk to WireGuard"))?;
        Ok(t)
    }

    /// The answers, without their headers.
    fn ask(&mut self, command: u8, flags: u16, body: &[u8]) -> Result<Vec<Vec<u8>>> {
        let mut m = ((body.len() + 20) as u32).to_ne_bytes().to_vec();
        m.extend(self.family.to_ne_bytes());
        m.extend((REQUEST | ACK | flags).to_ne_bytes());
        m.extend([0; 8]);
        m.extend([command, 1, 0, 0]);
        m.extend(body);
        self.socket.write_all(&m)?;
        let (mut out, mut buffer) = (Vec::new(), vec![0; 1 << 17]);
        loop {
            let n = self.socket.read(&mut buffer)?;
            let mut b = &buffer[..n];
            while b.len() >= 16 {
                let len = u32::from_ne_bytes([b[0], b[1], b[2], b[3]]) as usize;
                if len < 16 || len > b.len() {
                    return Err(Error::internal("The kernel gave half an answer about WireGuard"));
                }
                match u16::from_ne_bytes([b[4], b[5]]) {
                    ERROR | DONE => {
                        let code = b[16..len].first_chunk::<4>().map_or(0, |c| i32::from_ne_bytes(*c));
                        return if code == 0 { Ok(out) } else { Err(std::io::Error::from_raw_os_error(-code).into()) };
                    }
                    _ => out.push(b.get(20..len).unwrap_or_default().to_vec()),
                }
                b = &b[len.next_multiple_of(4).min(b.len())..];
            }
        }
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
    fn attributes_come_back_as_they_went() {
        let b = [attr(1, b"abc"), attr(8 | NESTED, &attr(2, b"x"))].concat();
        let a = attrs(&b);
        assert_eq!(a[0], (1, b"abc".as_slice()));
        assert_eq!((a[1].0, attrs(a[1].1)), (8, vec![(2, b"x".as_slice())]));
        assert!(attrs(&[200, 0, 1, 0, 9]).is_empty() && attrs(&[0; 7]).is_empty());
        for e in ["192.0.2.1:14790", "[2001:db8::1]:9"] {
            assert_eq!(endpoint_from(&endpoint_bytes(e.parse().unwrap())), Some(e.parse().unwrap()));
        }
    }
}
