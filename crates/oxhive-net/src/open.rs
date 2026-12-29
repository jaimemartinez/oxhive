//! The connections that are open, as the kernel tells them. The file that says the same,
//! `/proc/net/nf_conntrack`, is not there in Debian nor in Ubuntu.

use crate::error::Result;
use crate::netlink::{DUMP, Socket, With, attrs};
use crate::seen::Open;
use std::net::IpAddr;

/// Of the part of the firewall that follows connections, the question for all of them.
const GET: u16 = 1 << 8 | 1;
const ASSURED: u32 = 1 << 2;
const ESTABLISHED: u8 = 3;

pub fn read() -> Result<Vec<Open>> {
    // Some may come and go meanwhile. Those that stay, which are the ones that matter, are in the answer.
    // A kernel without nf_conntrack_netlink answers with an error, and never with an empty list.
    let (all, _) = Socket::open(With::Filter)?.ask(GET, DUMP, &[0; 4])?;
    Ok(all.iter().filter_map(|m| told(m.get(4..)?)).collect())
}

/// Nothing if it did not get through yet, is ending or has no ports.
fn told(b: &[u8]) -> Option<Open> {
    fn get(b: &[u8], kind: u16) -> Option<&[u8]> {
        attrs(b).into_iter().find(|a| a.0 == kind).map(|a| a.1)
    }
    if u32::from_be_bytes(get(b, 3)?.try_into().ok()?) & ASSURED == 0 {
        return None;
    }
    let first = get(b, 1)?;
    let (ip, ports) = (get(first, 1)?, get(first, 2)?);
    let address = |four: u16, six: u16| -> Option<IpAddr> {
        match get(ip, four) {
            Some(a) => Some(<[u8; 4]>::try_from(a).ok()?.into()),
            None => Some(<[u8; 16]>::try_from(get(ip, six)?).ok()?.into()),
        }
    };
    let tcp = match get(ports, 1)? {
        [6] if get(get(get(b, 4)?, 1)?, 1)? == [ESTABLISHED] => true,
        [17] => false,
        _ => return None,
    };
    Some(Open { tcp, from: address(1, 3)?, to: address(2, 4)?, port: u16::from_be_bytes(get(ports, 3)?.try_into().ok()?) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::netlink::{NESTED, attr};

    fn one(ips: &[Vec<u8>], proto: u8, state: Option<u8>, status: u32) -> Vec<u8> {
        let ports = [attr(1, &[proto]), attr(2, &40000u16.to_be_bytes()), attr(3, &5432u16.to_be_bytes())].concat();
        let way = [attr(1 | NESTED, &ips.concat()), attr(2 | NESTED, &ports)].concat();
        let state = state.map_or(vec![], |s| attr(4 | NESTED, &attr(1 | NESTED, &attr(1, &[s]))));
        [attr(1 | NESTED, &way), attr(2 | NESTED, &way), attr(3, &status.to_be_bytes()), state].concat()
    }

    #[test]
    fn only_those_that_are_really_open() {
        let four = [attr(1, &[10, 9, 0, 2]), attr(2, &[10, 9, 0, 3])];
        let want = |tcp| Some(Open { tcp, from: "10.9.0.2".parse().unwrap(), to: "10.9.0.3".parse().unwrap(), port: 5432 });
        assert_eq!(told(&one(&four, 6, Some(3), 0x18e)), want(true));
        assert_eq!(told(&one(&four, 17, None, 0x18e)), want(false));
        assert_eq!(told(&one(&four, 6, Some(7), 0x18e)), None, "ending");
        assert_eq!(told(&one(&four, 6, Some(3), 0x188)), None, "nobody answered");
        assert_eq!(told(&one(&four, 1, None, 0x18e)), None);
        let (a, b) = ("fd00::2".parse::<std::net::Ipv6Addr>().unwrap(), "fd00::3".parse::<std::net::Ipv6Addr>().unwrap());
        assert_eq!(told(&one(&[attr(3, &a.octets()), attr(4, &b.octets())], 6, Some(3), 4)), Some(Open { tcp: true, from: a.into(), to: b.into(), port: 5432 }));
        // Cut anywhere, it is not invented.
        let whole = one(&four, 6, Some(3), 0x18e);
        for n in 0..whole.len() {
            assert!(told(&whole[..n]).is_none_or(|o| Some(o) == want(true)));
        }
    }
}
