//! The tables of nftables, asked to the kernel without any program in between: whether one is there, who
//! deletes something of them, and how a program keeps one as its own, so that no other can change it.

use rustix::net::{AddressFamily, SocketFlags, SocketType, bind, netlink, socket_with, sockopt};
use std::collections::BTreeSet;
use std::fs::File;
use std::io::{Error, ErrorKind, Read, Result, Write};
use std::time::Duration;

/// The families, as the kernel numbers them.
pub const INET: u8 = 1;
#[allow(dead_code)]
pub const BRIDGE: u8 = 7;

/// Of whoever has the socket open that asked for it.
pub const OWNED: u32 = 2;
/// It stays when its owner ends.
pub const PERSISTS: u32 = 4;

const NFTABLES: u16 = 10;
const NEW_TABLE: u16 = NFTABLES << 8;
const GET_TABLE: u16 = NFTABLES << 8 | 1;
/// A table, a chain, a rule or a set that is gone.
const GONE: [u16; 4] = [NFTABLES << 8 | 2, NFTABLES << 8 | 5, NFTABLES << 8 | 8, NFTABLES << 8 | 11];
const BEGIN: u16 = 0x10;
const END: u16 = 0x11;
const REQUEST: u16 = 1;
const ACK: u16 = 4;
const ERROR: u16 = 2;
/// The group where the kernel tells the changes of nftables, which is the seventh one.
const CHANGES: u32 = 1 << 6;

fn open(groups: u32, wait: Duration) -> Result<File> {
    let fd = socket_with(AddressFamily::NETLINK, SocketType::RAW, SocketFlags::CLOEXEC, Some(netlink::NETFILTER))?;
    if groups != 0 {
        bind(&fd, &netlink::SocketAddrNetlink::new(0, groups))?;
    }
    sockopt::set_socket_timeout(&fd, sockopt::Timeout::Recv, Some(wait))?;
    Ok(File::from(fd))
}

fn attr(kind: u16, value: &[u8]) -> Vec<u8> {
    let mut a = [((value.len() + 4) as u16).to_ne_bytes(), kind.to_ne_bytes()].concat();
    a.extend(value);
    a.resize(a.len().next_multiple_of(4), 0);
    a
}

/// `resource` is only said by the messages that begin and end a change.
fn message(kind: u16, flags: u16, family: u8, resource: u16, attrs: &[u8]) -> Vec<u8> {
    let mut m = ((attrs.len() + 20) as u32).to_ne_bytes().to_vec();
    m.extend(kind.to_ne_bytes());
    m.extend((REQUEST | flags).to_ne_bytes());
    m.extend([0; 8]);
    m.extend([family, 0]);
    m.extend(resource.to_be_bytes());
    m.extend(attrs);
    m
}

fn named(name: &str) -> Vec<u8> {
    attr(1, &[name.as_bytes(), b"\0"].concat())
}

/// Kind and content of each message, and what does not add up is left out.
fn messages(mut b: &[u8]) -> Vec<(u16, &[u8])> {
    let mut out = vec![];
    while b.len() >= 16 {
        let len = u32::from_ne_bytes([b[0], b[1], b[2], b[3]]) as usize;
        if len < 16 || len > b.len() {
            break;
        }
        out.push((u16::from_ne_bytes([b[4], b[5]]), &b[16..len]));
        b = &b[len.next_multiple_of(4).min(b.len())..];
    }
    out
}

/// After the four bytes that say the family.
fn get(body: &[u8], kind: u16) -> Option<&[u8]> {
    let mut b = body.get(4..)?;
    while b.len() >= 4 {
        let len = usize::from(u16::from_ne_bytes([b[0], b[1]]));
        if len < 4 || len > b.len() {
            return None;
        }
        if u16::from_ne_bytes([b[2], b[3]]) & 0x3fff == kind {
            return Some(&b[4..len]);
        }
        b = &b[len.next_multiple_of(4).min(b.len())..];
    }
    None
}

fn table_of(body: &[u8]) -> Option<String> {
    let name = get(body, 1)?;
    Some(String::from_utf8_lossy(name.strip_suffix(b"\0").unwrap_or(name)).into_owned())
}

fn code(body: &[u8]) -> Result<()> {
    match body.first_chunk::<4>().map_or(0, |c| i32::from_ne_bytes(*c)) {
        0 => Ok(()),
        n => Err(Error::from_raw_os_error(-n)),
    }
}

/// Its flags, or nothing if there is no such table.
pub fn there(family: u8, name: &str) -> Result<Option<u32>> {
    let mut s = open(0, Duration::from_secs(5))?;
    s.write_all(&message(GET_TABLE, ACK, family, 0, &named(name)))?;
    let (mut buffer, mut flags) = (vec![0; 1 << 14], None);
    loop {
        let n = s.read(&mut buffer)?;
        for (kind, body) in messages(&buffer[..n]) {
            match kind {
                ERROR => match code(body) {
                    Ok(()) => return Ok(flags),
                    Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
                    Err(e) => return Err(e),
                },
                NEW_TABLE => flags = Some(get(body, 2).and_then(|f| f.first_chunk::<4>()).map_or(0, |f| u32::from_be_bytes(*f))),
                _ => {}
            }
        }
    }
}

/// Whoever has this has those tables: until it is dropped, or its process ends in any way, nobody else can
/// change them, and `flush ruleset` passes over them. They stay afterwards.
#[allow(dead_code)]
pub struct Hold(File);

#[allow(dead_code)]
impl Hold {
    /// They have to be there already, made with `flags persist`.
    pub fn take(tables: &[(u8, &str)]) -> Result<Self> {
        let mut s = open(0, Duration::from_secs(5))?;
        let mut m = message(BEGIN, 0, 0, NFTABLES, &[]);
        for (family, name) in tables {
            m.extend(message(NEW_TABLE, ACK, *family, 0, &[named(name), attr(2, &(OWNED | PERSISTS).to_be_bytes())].concat()));
        }
        m.extend(message(END, 0, 0, NFTABLES, &[]));
        s.write_all(&m)?;
        let (mut buffer, mut left) = (vec![0; 1 << 14], tables.len());
        while left > 0 {
            let n = s.read(&mut buffer)?;
            for (_, body) in messages(&buffer[..n]).into_iter().filter(|(k, _)| *k == ERROR) {
                code(body)?;
                left = left.saturating_sub(1);
            }
        }
        Ok(Self(s))
    }
}

#[derive(Debug, PartialEq)]
pub enum Heard {
    Nothing,
    /// There were so many that some were lost.
    Lost,
    /// The tables that lost something, or that are gone.
    Less(BTreeSet<String>),
}

pub struct Notices(File, Vec<u8>);

impl Notices {
    pub fn open(wait: Duration) -> Result<Self> {
        Ok(Self(open(CHANGES, wait)?, vec![0; 1 << 17]))
    }

    /// The next ones, or nothing after a while.
    pub fn next(&mut self) -> Result<Heard> {
        let n = match self.0.read(&mut self.1) {
            Ok(n) => n,
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => return Ok(Heard::Nothing),
            Err(e) if e.raw_os_error() == Some(rustix::io::Errno::NOBUFS.raw_os_error()) => return Ok(Heard::Lost),
            Err(e) => return Err(e),
        };
        let less: BTreeSet<_> = messages(&self.1[..n]).into_iter().filter(|(k, _)| GONE.contains(k)).filter_map(|(_, b)| table_of(b)).collect();
        Ok(if less.is_empty() { Heard::Nothing } else { Heard::Less(less) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_kernel_says_is_read_and_never_invented() {
        let one = message(GONE[0], 0, BRIDGE, 0, &named("oxhive_net"));
        let two = message(GONE[2], 0, INET, 0, &[named("filter"), attr(2, b"input\0")].concat());
        let all = [one, two].concat();
        let names = |b: &[u8]| messages(b).into_iter().filter_map(|(_, b)| table_of(b)).collect::<Vec<_>>();
        assert_eq!(names(&all), ["oxhive_net", "filter"]);
        for n in 0..all.len() {
            assert!(names(&all[..n]).iter().all(|t| t == "oxhive_net"), "cut at {n}");
        }
        assert!(code(&0i32.to_ne_bytes()).is_ok());
        assert_eq!(code(&(-2i32).to_ne_bytes()).unwrap_err().kind(), ErrorKind::NotFound);
    }
}
