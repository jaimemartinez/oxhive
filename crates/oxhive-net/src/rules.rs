//! Filter representation. Both the text for `nft` and the explanations come from it,
//! so they cannot tell different stories.

use crate::model::{Cidr, MESH, Mac, Service, fnv};
use std::collections::BTreeMap;
use std::fmt::{Display, Write};
use std::net::Ipv6Addr;

/// Name of our own tables (`bridge` and `inet` families).
pub const TABLE: &str = "oxhive_net";
pub const FORWARD: &str = "forward";
/// Prefix of the empty chain that identifies the loaded version.
pub const MARK: &str = "h_";
/// Adding before deleting avoids an error if the table is missing. Same transaction.
pub const RESET: &str = "add table bridge oxhive_net\ndelete table bridge oxhive_net\nadd table inet oxhive_net\ndelete table inet oxhive_net\n";

#[derive(Clone, Debug, PartialEq)]
pub enum Cond {
    /// The packet is on a switch that is not Oxhive's.
    ForeignBridge,
    FromOurBridge,
    ToOurBridge,
    /// Neither IPv4 nor ARP nor an announcement; includes IPv6 and VLAN-tagged frames.
    OtherProtocol,
    /// To all or to many.
    Broadcast,
    MacNot(Mac),
    MacIn(Vec<Mac>),
    Arp,
    ArpMacNot(Mac),
    ArpIpNotIn(Vec<Cidr>),
    DhcpRequest,
    IpNotIn(Vec<Cidr>),
    IpIn(Vec<Cidr>),
    ArpMacIn(Vec<Mac>),
    ArpIpIn(Vec<Cidr>),
    Service(Service),
    /// Of the node itself: it came through the encrypted interface, or goes to its address there.
    FromMesh,
    ToMesh(Ipv6Addr),
    OutMesh,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Accept,
    Drop,
    Goto(String),
    /// By input interface: which chain to go to.
    ByInput(BTreeMap<String, String>),
    /// By output interface: `None` accepts.
    ByOutput(BTreeMap<String, Option<String>>),
    /// By source card: which chain to go to.
    ByMac(BTreeMap<Mac, String>),
    /// What goes over so many packets per second.
    DropOver(u32),
    /// Replies in; inconsistent packets out.
    ByState,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub conds: Vec<Cond>,
    pub action: Action,
    pub note: String,
    /// User rule it comes from.
    pub rule: Option<String>,
}

impl Line {
    pub fn new(conds: Vec<Cond>, action: Action, note: &str) -> Self {
        Line { conds, action, note: note.into(), rule: None }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Chain {
    pub family: &'static str,
    pub name: String,
    pub hook: Option<&'static str>,
    pub lines: Vec<Line>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ruleset(pub Vec<Chain>);

fn set<T: Display>(items: &[T]) -> String {
    let v: Vec<_> = items.iter().map(T::to_string).collect();
    format!("{{ {} }}", v.join(", "))
}

impl Cond {
    fn render(&self) -> String {
        match self {
            Self::ForeignBridge => "meta ibrname != \"oxb-*\"".into(),
            Self::FromOurBridge => "meta ibrname \"oxb-*\"".into(),
            Self::ToOurBridge => "meta obrname \"oxb-*\"".into(),
            Self::OtherProtocol => "ether type != { arp, ip, 0x8035 }".into(),
            Self::MacNot(m) => format!("ether saddr != {m}"),
            Self::MacIn(m) => format!("ether saddr {}", set(m)),
            Self::Arp => "ether type arp".into(),
            Self::ArpMacNot(m) => format!("arp saddr ether != {m}"),
            Self::ArpIpNotIn(c) => format!("arp saddr ip != {}", set(c)),
            Self::DhcpRequest => "ip saddr 0.0.0.0 udp sport 68 udp dport 67".into(),
            Self::IpNotIn(c) => format!("ip saddr != {}", set(c)),
            Self::IpIn(c) if c.len() == 1 => format!("ip saddr {}", c[0]),
            Self::IpIn(c) => format!("ip saddr {}", set(c)),
            Self::ArpMacIn(m) => format!("arp saddr ether {}", set(m)),
            Self::ArpIpIn(c) => format!("arp saddr ip {}", set(c)),
            Self::Service(Service::Icmp) => "ip protocol icmp".into(),
            Self::Service(s) => s.to_string().replace('/', " dport "),
            Self::Broadcast => "meta pkttype { broadcast, multicast }".into(),
            Self::FromMesh => format!("iifname \"{MESH}\""),
            Self::OutMesh => format!("oifname \"{MESH}\""),
            Self::ToMesh(ip) => format!("ip6 daddr {ip}"),
        }
    }
}

impl Action {
    fn render(&self) -> String {
        let map = |field: &str, items: Vec<String>| format!("{field} vmap {}", set(&items));
        match self {
            Self::Accept => "accept".into(),
            Self::Drop => "counter drop".into(),
            Self::Goto(c) => format!("goto {c}"),
            Self::ByInput(m) => map("iifname", m.iter().map(|(i, c)| format!("\"{i}\" : goto {c}")).collect()),
            Self::ByMac(m) => map("ether saddr", m.iter().map(|(m, c)| format!("{m} : goto {c}")).collect()),
            Self::DropOver(n) => format!("limit rate over {n}/second burst {n} packets counter drop"),
            Self::ByOutput(m) => map(
                "oifname",
                m.iter()
                    .map(|(i, c)| match c {
                        Some(c) => format!("\"{i}\" : goto {c}"),
                        None => format!("\"{i}\" : accept"),
                    })
                    .collect(),
            ),
            Self::ByState => "ct state vmap { established : accept, related : accept, invalid : drop }".into(),
        }
    }
}

impl Ruleset {
    fn body(&self, mark: Option<&str>) -> String {
        let mut out = String::new();
        for family in ["bridge", "inet"] {
            if !self.0.iter().any(|c| c.family == family) {
                continue;
            }
            let _ = writeln!(out, "table {family} {TABLE} {{");
            if let (Some(m), "bridge") = (mark, family) {
                let _ = writeln!(out, "\tchain {MARK}{m} {{\n\t}}");
            }
            for c in self.0.iter().filter(|c| c.family == family) {
                let _ = writeln!(out, "\tchain {} {{", c.name);
                if let Some(h) = c.hook {
                    let _ = writeln!(out, "\t\ttype filter hook {h} priority 0; policy accept;");
                }
                for l in &c.lines {
                    out.push_str("\t\t");
                    for cond in &l.conds {
                        let _ = write!(out, "{} ", cond.render());
                    }
                    let _ = writeln!(out, "{} comment \"{}\"", l.action.render(), l.note);
                }
                out.push_str("\t}\n");
            }
            out.push_str("}\n");
        }
        out
    }

    pub fn fingerprint(&self) -> String {
        format!("{:016x}", fnv(&[&self.body(None)]))
    }

    /// Complete file for `nft -f`: replaces our tables in one go.
    pub fn render(&self) -> String {
        format!("{RESET}{}", self.body(Some(&self.fingerprint())))
    }
}

/// First IPv4 packet of a connection. The source may be a set of addresses.
#[derive(Clone, Debug)]
pub struct Packet<'a> {
    pub input: &'a str,
    pub output: &'a str,
    /// `None`: a machine outside, whose MAC we do not know.
    pub mac: Option<Mac>,
    pub sources: &'a [Cidr],
    /// Those of `sources` that did not get this far.
    pub stopped: &'a [Cidr],
    pub service: Service,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Trace {
    pub accepted: bool,
    pub chain: String,
    pub note: String,
    pub rule: Option<String>,
    /// Rules that would accept it only from some of the possible IPs.
    pub partial: Vec<String>,
    /// Source addresses that do not get past here, for the next leg.
    pub stopped: Vec<Cidr>,
}

#[derive(PartialEq)]
enum Match {
    Yes,
    No,
    Some,
}

fn within(sources: &[Cidr], allowed: &[Cidr]) -> Match {
    if sources.iter().all(|s| allowed.iter().any(|a| a.contains(*s))) {
        Match::Yes
    } else if sources.iter().any(|s| allowed.iter().any(|a| a.overlaps(*s))) {
        Match::Some
    } else {
        Match::No
    }
}

impl Cond {
    fn check(&self, p: &Packet) -> Match {
        let yes = match self {
            Self::FromOurBridge | Self::ToOurBridge => true,
            Self::ForeignBridge | Self::OtherProtocol | Self::Arp | Self::ArpMacNot(_) | Self::ArpIpNotIn(_) | Self::DhcpRequest => false,
            Self::ArpMacIn(_) | Self::ArpIpIn(_) | Self::Broadcast | Self::FromMesh | Self::ToMesh(_) | Self::OutMesh => false,
            Self::MacNot(m) => p.mac != Some(*m),
            Self::MacIn(v) => p.mac.is_some_and(|m| v.contains(&m)),
            Self::IpIn(c) => return within(p.sources, c),
            Self::IpNotIn(c) => within(p.sources, c) != Match::Yes,
            Self::Service(s) => s.covers(p.service),
        };
        if yes { Match::Yes } else { Match::No }
    }
}

impl Ruleset {
    /// Walks the forward filter as the kernel would.
    pub fn evaluate(&self, p: &Packet) -> Trace {
        let mut partial = Vec::new();
        let mut stopped = p.stopped.to_vec();
        let mut name = FORWARD;
        'chain: loop {
            let end = |accepted, l: Option<&Line>, partial, stopped| Trace {
                accepted,
                chain: name.to_string(),
                note: l.map(|l| l.note.clone()).unwrap_or_default(),
                rule: l.and_then(|l| l.rule.clone()),
                partial,
                stopped,
            };
            let Some(chain) = self.0.iter().find(|c| c.family == "bridge" && c.name == name) else {
                return end(true, None, partial, stopped); // no filter of our own: accept policy
            };
            for l in &chain.lines {
                let m: Vec<_> = l.conds.iter().map(|c| c.check(p)).collect();
                if m.contains(&Match::No) {
                    continue;
                }
                if m.contains(&Match::Some) {
                    let blocks = l.conds.iter().filter_map(|c| if let Cond::IpIn(v) = c { Some(v) } else { None }).flatten();
                    if l.action == Action::Drop {
                        stopped.extend(blocks);
                    } else if !blocks.clone().all(|b| stopped.iter().any(|s| s.contains(*b))) {
                        partial.extend(l.rule.clone());
                    }
                    continue;
                }
                match &l.action {
                    Action::Accept => return end(true, Some(l), partial, stopped),
                    Action::Drop => return end(false, Some(l), partial, stopped),
                    Action::Goto(c) => name = c,
                    Action::ByInput(m) => match m.get(p.input) {
                        Some(c) => name = c,
                        None => continue,
                    },
                    Action::ByOutput(m) => match m.get(p.output) {
                        Some(Some(c)) => name = c,
                        Some(None) => return end(true, Some(l), partial, stopped),
                        None => continue,
                    },
                    // Neither is on the way that `explain` follows.
                    Action::ByMac(_) | Action::DropOver(_) => continue,
                    Action::ByState => continue, // always a new connection
                }
                continue 'chain;
            }
            return end(true, None, partial, stopped);
        }
    }
}
