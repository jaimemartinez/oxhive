//! Filter representation. Both the text for `nft` and the explanations come from it,
//! so they cannot tell different stories.

use crate::model::{Cidr, Cidr6, MESH, Mac, Service, fnv};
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
    /// The same, where some network has IPv6.
    OtherThanIp,
    Ip6,
    Ip6In(Vec<Cidr6>),
    Ip6NotIn(Vec<Cidr6>),
    /// A whole message between neighbours of exactly this shape, to let it through.
    Neighbour(Talk, Told),
    /// Any of that kind, whatever comes before it or after it, to stop it.
    AnyOf(Talk),
    /// Whom the message is about.
    AboutIn(Vec<Ipv6Addr>),
    AboutNotIn(Vec<Cidr6>),
    /// Any message with which neighbours or routers change where packets go.
    AnyNeighbour,
    /// Those that a machine has to hear.
    HeardNeighbour,
    AsksRouter,
    /// Of a router, or of whoever says which block this is.
    Announces,
    /// Of a connection that began where this node could not see it. One that begins is not like this.
    Midway,
    Echo6,
    /// Of a DNS server.
    Names,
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

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Talk {
    AsksRouters,
    Asks,
    Answers,
}

impl Talk {
    fn name(self) -> &'static str {
        match self {
            Self::AsksRouters => "nd-router-solicit",
            Self::Asks => "nd-neighbor-solicit",
            Self::Answers => "nd-neighbor-advert",
        }
    }
}

/// What a message between neighbours carries at its end. Only one thing fits, so nothing can be
/// hidden before nor after it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Told {
    Nothing,
    /// That the card of the sender is this one.
    Card(Mac),
    /// A number to recognise its own question.
    Number,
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
    /// What goes over so many Mbit per second.
    DropFaster(u32),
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
            Self::OtherThanIp => "ether type != { arp, ip, 0x8035, ip6 }".into(),
            Self::Ip6 => "ether type ip6".into(),
            Self::Ip6In(c) => format!("ip6 saddr {}", set(c)),
            Self::Ip6NotIn(c) => format!("ip6 saddr != {}", set(c)),
            Self::Neighbour(talk, told) => {
                let (size, answers) = match talk {
                    Talk::AsksRouters => (8, 0),
                    Talk::Asks => (24, 0),
                    Talk::Answers => (24, 1),
                };
                let (more, end) = match told {
                    Told::Nothing => (0, String::new()),
                    Told::Card(m) => (8, format!(" @th,{},64 0x{:02x}01{}", size * 8, 1 + answers, m.to_string().replace(':', ""))),
                    Told::Number => (8, format!(" @th,{},16 0x0e01", size * 8)),
                };
                // Its name is only known where there is a list of protocols, which a small system does not have.
                format!("ip6 nexthdr 58 ip6 length {} icmpv6 type {}{end}", size + more, talk.name())
            }
            Self::AnyOf(talk) => format!("icmpv6 type {}", talk.name()),
            Self::AboutIn(a) => format!("@th,64,128 {}", set(&a.iter().map(|a| format!("0x{:032x}", u128::from(*a))).collect::<Vec<_>>())),
            Self::AboutNotIn(c) => format!("@th,64,64 != {}", set(&c.iter().map(|c| format!("0x{:016x}", u128::from(c.base()) >> 64)).collect::<Vec<_>>())),
            Self::AnyNeighbour => "icmpv6 type { nd-router-solicit, nd-router-advert, nd-neighbor-solicit, nd-neighbor-advert, nd-redirect }".into(),
            Self::HeardNeighbour => "icmpv6 type { nd-router-advert, nd-neighbor-solicit, nd-neighbor-advert }".into(),
            Self::AsksRouter => "icmpv6 type nd-router-solicit".into(),
            Self::Announces => "icmpv6 type nd-router-advert".into(),
            Self::Midway => "ct state new tcp flags & (syn | rst | ack) == ack".into(),
            Self::Echo6 => "icmpv6 type echo-request".into(),
            Self::Names => "udp sport 53".into(),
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
            Self::DropFaster(mbit) => {
                let rate = u64::from(*mbit) * 125_000;
                // To what is said here the kernel always adds a whole second: after a pause, that much goes at
                // once. So one connection to somewhere far reaches the limit too. Here, only the largest packet.
                format!("limit rate over {rate} bytes/second burst 65536 bytes counter drop")
            }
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
            // What is followed is always IPv4.
            Self::OtherThanIp | Self::Ip6 | Self::Ip6In(_) | Self::Ip6NotIn(_) | Self::Neighbour(..) | Self::AnyOf(_) | Self::AboutIn(_) | Self::AboutNotIn(_) => false,
            Self::AnyNeighbour | Self::HeardNeighbour | Self::AsksRouter | Self::Announces | Self::Midway | Self::Echo6 | Self::Names => false,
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
                    Action::ByMac(_) | Action::DropOver(_) | Action::DropFaster(_) => continue,
                    Action::ByState => continue, // always a new connection
                }
                continue 'chain;
            }
            return end(true, None, partial, stopped);
        }
    }
}
