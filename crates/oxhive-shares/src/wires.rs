//! Whether the server of a drive went away and came back. The kernel connects again by itself and says nothing, but a server that
//! lost its power also lost what it had confirmed and not kept, and it answers well to the flush that comes after.
//! See "Does the server keep what it confirms?" in docs/STORAGE.md.
//!
//! NFS does not need this: its server gives another number when it starts again, and the kernel sends everything once more.

use crate::proto::What;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::Path;

/// The connections of this node with a server, by the port that each one has here. A new one always has another.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Wires {
    far: SocketAddr,
    ours: BTreeSet<u16>,
}

impl Wires {
    /// None if it cannot be known: it is of another kind, or it has no connection now.
    pub fn of(what: &What, folder: &Path) -> Option<Self> {
        let far = match what {
            What::Nfs { .. } => return None,
            What::Smb { .. } => SocketAddr::new(smb_server(&std::fs::read_to_string("/proc/self/mountinfo").ok()?, folder)?, what.server().1),
            _ => crate::block::far(what)?,
        };
        Some(Self { far, ours: now(far) }).filter(|w| !w.ours.is_empty())
    }

    /// Whether all of them ended. Another drive of the same server may have shared this list and left, and that is not the end of this one.
    pub fn cut(&self) -> bool {
        self.ours.is_disjoint(&now(self.far))
    }
}

/// What is mounted there from a server of SMB says its address in its options.
fn smb_server(mountinfo: &str, folder: &Path) -> Option<IpAddr> {
    let line = mountinfo.lines().rev().find(|l| l.split(' ').nth(4).is_some_and(|f| Path::new(&f.replace("\\040", " ")) == folder))?;
    line.split_once(" - ")?.1.rsplit(' ').next()?.split(',').find_map(|o| o.strip_prefix("addr="))?.parse().ok()
}

fn now(far: SocketAddr) -> BTreeSet<u16> {
    ["/proc/net/tcp", "/proc/net/tcp6"].iter().filter_map(|f| std::fs::read_to_string(f).ok()).flat_map(|t| ports(&t, far)).collect()
}

/// Of the list of the kernel, those that are established with that server.
fn ports(list: &str, far: SocketAddr) -> Vec<u16> {
    let one = |l: &str| {
        let mut words = l.split_whitespace().skip(1);
        let (ours, theirs, state) = (place(words.next()?)?, place(words.next()?)?, words.next()?);
        (state == "01" && theirs == (far.ip().to_canonical(), far.port())).then_some(ours.1)
    };
    list.lines().skip(1).filter_map(one).collect()
}

/// `0100007F:0CBC`. Each four bytes are a number as this computer has it in its memory.
fn place(text: &str) -> Option<(IpAddr, u16)> {
    let (ip, port) = text.split_once(':')?;
    let mut bytes = vec![];
    for at in (0..ip.len()).step_by(8) {
        bytes.extend(u32::from_str_radix(ip.get(at..at + 8)?, 16).ok()?.to_ne_bytes());
    }
    let ip = match *bytes.as_slice() {
        [a, b, c, d] => IpAddr::V4(Ipv4Addr::new(a, b, c, d)),
        _ => IpAddr::V6(Ipv6Addr::from(<[u8; 16]>::try_from(bytes).ok()?)),
    };
    Some((ip.to_canonical(), u16::from_str_radix(port, 16).ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{TcpListener, TcpStream};

    /// With real connections, as the kernel lists them.
    #[test]
    fn a_server_that_went_away_is_noticed_and_another_drive_that_leaves_is_not() {
        for address in ["127.0.0.1:0", "[::1]:0"] {
            let Ok(server) = TcpListener::bind(address) else {
                assert!(address.contains("::1"), "there is no 127.0.0.1");
                continue;
            };
            let far = server.local_addr().unwrap();
            let connect = || (TcpStream::connect(far).unwrap(), server.accept().unwrap());
            let (mine, other) = (connect(), connect());
            let wires = Wires { far, ours: now(far) };
            assert!(wires.ours.contains(&mine.0.local_addr().unwrap().port()) && wires.ours.len() == 2, "{wires:?}");
            drop(other);
            assert!(!wires.cut(), "the one of another drive");
            drop(mine);
            assert!(wires.cut());
            // It came back before anybody looked.
            let _new = connect();
            assert!(wires.cut() && now(far).len() == 1);
        }
    }

    #[test]
    fn the_server_of_a_shared_folder_is_the_one_that_the_kernel_uses() {
        let all = "36 1 8:1 / / rw - ext4 /dev/sda1 rw\n90 36 0:51 / /at/n\\040s rw shared:5 - cifs //nas/m rw,vers=3.1.1,addr=192.0.2.5,file_mode=0600\n91 36 0:52 / /at/six rw - cifs //six/m rw,addr=2001:db8::5\n";
        assert_eq!(smb_server(all, Path::new("/at/n s")), Some("192.0.2.5".parse().unwrap()));
        assert_eq!(smb_server(all, Path::new("/at/six")), Some("2001:db8::5".parse().unwrap()));
        assert_eq!(smb_server(all, Path::new("/")), None);
    }
}
