//! What is asked of the kernel without any program in between.

use crate::error::{Error, Result};
use rustix::net::{AddressFamily, SocketFlags, SocketType, netlink, socket_with, sockopt};
use std::fs::File;
use std::io::{Read, Write};
use std::time::Duration;

const REQUEST: u16 = 1;
const ACK: u16 = 4;
pub const DUMP: u16 = 0x300;
pub const NESTED: u16 = 0x8000;
const ERROR: u16 = 2;
const DONE: u16 = 3;
const OVERRUN: u16 = 4;
/// In an answer: something changed while it was being given.
const HALFWAY: u16 = 0x10;

pub fn attr(kind: u16, value: &[u8]) -> Vec<u8> {
    let mut a = ((value.len() + 4) as u16).to_ne_bytes().to_vec();
    a.extend(kind.to_ne_bytes());
    a.extend(value);
    a.resize(a.len().next_multiple_of(4), 0);
    a
}

/// What does not add up is left out: it comes from the kernel, but its size is still checked.
pub fn attrs(mut b: &[u8]) -> Vec<(u16, &[u8])> {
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

pub struct Socket(File);

pub enum With {
    Links,
    Modules,
    Filter,
}

impl Socket {
    pub fn open(with: With) -> Result<Self> {
        let fail = |e| Error::internal(format!("The kernel does not answer about its networks: {e}"));
        let protocol = match with {
            With::Links => None, // it is the first one, NETLINK_ROUTE
            With::Modules => Some(netlink::GENERIC),
            With::Filter => Some(netlink::NETFILTER),
        };
        let fd = socket_with(AddressFamily::NETLINK, SocketType::RAW, SocketFlags::CLOEXEC, protocol).map_err(fail)?;
        sockopt::set_socket_timeout(&fd, sockopt::Timeout::Recv, Some(Duration::from_secs(5))).map_err(fail)?;
        Ok(Self(File::from(fd)))
    }

    /// The answers without their headers, and whether they are all of the same moment.
    pub fn ask(&mut self, kind: u16, flags: u16, body: &[u8]) -> Result<(Vec<Vec<u8>>, bool)> {
        let mut m = ((body.len() + 16) as u32).to_ne_bytes().to_vec();
        m.extend(kind.to_ne_bytes());
        m.extend((REQUEST | ACK | flags).to_ne_bytes());
        m.extend([0; 8]);
        m.extend(body);
        self.0.write_all(&m)?;
        let (mut out, mut whole, mut buffer) = (Vec::new(), true, vec![0; 1 << 17]);
        loop {
            let n = self.0.read(&mut buffer)?;
            let mut b = &buffer[..n];
            while b.len() >= 16 {
                let len = u32::from_ne_bytes([b[0], b[1], b[2], b[3]]) as usize;
                if len < 16 || len > b.len() {
                    return Err(Error::internal("The kernel gave half an answer about its networks"));
                }
                whole &= flags & DUMP == 0 || u16::from_ne_bytes([b[6], b[7]]) & HALFWAY == 0;
                match u16::from_ne_bytes([b[4], b[5]]) {
                    ERROR | DONE => {
                        let code = b[16..len].first_chunk::<4>().map_or(0, |c| i32::from_ne_bytes(*c));
                        return if code == 0 { Ok((out, whole)) } else { Err(std::io::Error::from_raw_os_error(-code).into()) };
                    }
                    OVERRUN => return Err(Error::internal("The kernel lost a part of its answer about its networks")),
                    _ => out.push(b[16..len].to_vec()),
                }
                b = &b[len.next_multiple_of(4).min(b.len())..];
            }
        }
    }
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
    }
}
