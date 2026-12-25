//! Networks that want what the node already uses. Virtual networks give the node neither addresses
//! nor routes, so the same block in two places does not cut it off. The address by which remote access
//! comes in and those of the services of several machines are the exception: the node has them, and stops looking for them
//! anywhere else.

use crate::host::Env;
use crate::model::{Cidr, Cidr6, Desired, Kind};
use std::collections::BTreeMap;
use std::net::Ipv4Addr;

/// Where the node goes by itself, without what Oxhive made.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ways {
    /// Block → the interface that leads to it.
    pub blocks: Vec<(Cidr, String)>,
    pub blocks6: Vec<(Cidr6, String)>,
    /// Without these the node loses something: its router, whom it asks for names.
    pub needed: BTreeMap<Ipv4Addr, String>,
}

/// By network: what cannot be, and what somebody should know.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Clashes {
    pub errors: Vec<(String, String)>,
    pub warnings: Vec<String>,
}

pub fn clashes(d: &Desired, node: &str, env: &Env) -> Clashes {
    let (mut out, w) = (Clashes::default(), &env.ways);
    for n in d.networks.iter().filter(|n| n.nodes().contains(&node)) {
        let door = n.door().map(|(_, ip)| (ip, format!("Remote access would come into {} by {ip}", n.name), format!("Remote access comes into {} by {ip}", n.name)));
        // One that did not get an address is told by itself.
        let fronts = n.fronts.iter().filter(|f| !f.address.is_unspecified()).map(|f| (f.address, format!("The service {} of {} would be at {}", f.name, n.name, f.address), format!("The service {} of {} is at {}", f.name, n.name, f.address)));
        for (ip, would, is) in door.into_iter().chain(fronts) {
            let why = w.needed.get(&ip).cloned().or_else(|| env.addresses.get(&ip).map(|i| format!("is of this node, in {i}")));
            if let Some(why) = why {
                out.errors.push((n.name.clone(), format!("{would}, which {why}: choose another address, or another block for the network")));
            } else if let Some((_, i)) = w.blocks.iter().find(|(b, _)| b.contains(ip.into())) {
                out.warnings.push(format!("{is}: if a computer that this node reaches through {i} has that address, the node no longer reaches it"));
            }
        }
        // There the same block is what is expected: it is the same network.
        if matches!(n.kind, Kind::Vlan { .. }) {
            continue;
        }
        let four = n.cidrs.iter().flat_map(|c| w.blocks.iter().filter(|(b, _)| b.overlaps(*c)).map(move |(_, i)| (c.to_string(), i)));
        let six = n.ipv6.iter().flat_map(|s| w.blocks6.iter().filter(|(b, _)| b.overlaps(s.cidr)).map(move |(_, i)| (s.cidr.to_string(), i)));
        for (block, i) in four.chain(six) {
            let text = format!("{block} ({}) is also what this node reaches through {i}: the machines of {} do not reach the computers that have those addresses there", n.name, n.name);
            if !out.warnings.contains(&text) {
                out.warnings.push(text);
            }
        }
    }
    out
}

/// Those that a file like `/etc/resolv.conf` says.
pub fn servers(text: &str) -> Vec<Ipv4Addr> {
    let all = text.lines().filter_map(|l| l.trim().strip_prefix("nameserver")?.trim().parse().ok());
    all.filter(|ip: &Ipv4Addr| !ip.is_loopback() && !ip.is_unspecified()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whom_the_node_asks_for_names() {
        let text = "# by a program\nnameserver 192.0.2.1\n nameserver\t192.0.2.2\nnameserver 127.0.0.53\nnameserver ::1\nsearch example.com\n";
        assert_eq!(servers(text), [Ipv4Addr::new(192, 0, 2, 1), Ipv4Addr::new(192, 0, 2, 2)]);
    }

    #[test]
    fn where_the_node_goes_by_itself() {
        let four = r#"[{"dst":"default","gateway":"192.0.2.1","dev":"eno1"},{"dst":"192.0.2.0/24","dev":"eno1","scope":"link"},{"dst":"198.51.100.7","via":"x","dev":"eno2"},
            {"dst":"10.20.0.0/24","dev":"oxs-lan","table":"14793"},{"type":"local","dst":"192.0.2.9","dev":"eno1","table":"local"},{"type":"blackhole","dst":"10.0.0.0/8"}]"#;
        let six = r#"[{"dst":"fe80::/64","dev":"eno1"},{"dst":"2001:db8:1::/64","dev":"eno1"},{"dst":"2001:db8:2::/64","dev":"oxw-nodes"},{"dst":"default","gateway":"fe80::1","dev":"eno1"}]"#;
        let raw = crate::host::Raw { links: "[]".into(), addresses: "[]".into(), routes: vec![four.into(), six.into()], ..Default::default() };
        let w = crate::host::parse(&raw, &Default::default()).unwrap().1.ways;
        assert_eq!(w.blocks, [("192.0.2.0/24".parse().unwrap(), "eno1".to_string()), ("198.51.100.7/32".parse().unwrap(), "eno2".to_string())]);
        assert_eq!(w.blocks6, [("2001:db8:1::/64".parse().unwrap(), "eno1".to_string())]);
        assert_eq!(w.needed.into_iter().collect::<Vec<_>>(), [(Ipv4Addr::new(192, 0, 2, 1), "is the router of this node".to_string())]);
    }
}
