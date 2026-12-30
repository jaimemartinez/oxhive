//! What the user declares, and its validation.

use crate::error::{Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::str::FromStr;

/// IP (20), UDP (8), VXLAN (8) and inner Ethernet (14) headers.
pub const VXLAN_OVERHEAD: u32 = 50;
/// Deliberately not the standard 4789, so the input filter never affects foreign VXLANs.
pub const VXLAN_PORT: u16 = 14789;
pub const BRIDGE: &str = "oxb-";
pub const VLAN: &str = "oxv-";
pub const VXLAN: &str = "oxx-";
pub const TAP: &str = "oxt";
/// The end of a cable that goes into a container.
const FAR: &str = "oxq";
/// Several cards of the node as one.
pub const BOND: &str = "oxn-";
/// Of the networks between nodes: the encrypted interface, only one for all of them; the tunnel to
/// each node in each network; and the port of whoever gives the addresses.
pub const MESH: &str = "oxw-nodes";
pub const TUNNEL: &str = "oxp";
pub const GIVER: &str = "oxd-";
/// Cable by which the devices of people get into a network: its end in the switch, and that of the node.
pub const DOOR: &str = "oxr-";
pub const DOOR_FAR: &str = "oxs-";
/// The same for whoever shares the connections to a service among its machines.
pub const FRONT: &str = "oxf-";
pub const FRONT_FAR: &str = "oxg-";
/// Interface of a card on a bridge that is not of Oxhive.
pub const OUTSIDE: &str = "oxe";
/// The only one that the nodes have to open to each other, UDP.
pub const MESH_PORT: u16 = 14790;
/// These two only exist inside the encrypted interface.
pub const TUNNEL_PORT: u16 = 14791;
pub const PROBE_PORT: u16 = 14792;
/// Ethernet (14), Geneve (8), UDP (8) and IPv6 (40) headers.
pub const TUNNEL_OVERHEAD: u32 = 70;
/// WireGuard (32), UDP (8) and IPv6 (40) headers; with IPv4, 20 less.
pub const MESH_OVERHEAD: u32 = 80;

macro_rules! as_string {
    ($t:ty) => {
        impl TryFrom<String> for $t {
            type Error = String;
            fn try_from(s: String) -> std::result::Result<Self, String> {
                s.parse()
            }
        }
        impl From<$t> for String {
            fn from(v: $t) -> String {
                v.to_string()
            }
        }
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Mac(pub [u8; 6]);
as_string!(Mac);

impl FromStr for Mac {
    type Err = String;
    fn from_str(s: &str) -> std::result::Result<Self, String> {
        let bad = || format!("Invalid MAC: {s:?}");
        let mut out = [0; 6];
        let mut parts = s.split(':');
        for b in &mut out {
            let p = parts.next().filter(|p| p.len() == 2 && p.bytes().all(|c| c.is_ascii_hexdigit()));
            *b = u8::from_str_radix(p.ok_or_else(bad)?, 16).map_err(|_| bad())?;
        }
        if parts.next().is_some() { Err(bad()) } else { Ok(Mac(out)) }
    }
}

impl fmt::Display for Mac {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [a, b, c, d, e, g] = self.0;
        write!(f, "{a:02x}:{b:02x}:{c:02x}:{d:02x}:{e:02x}:{g:02x}")
    }
}

/// Public key of WireGuard, in hexadecimal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Key(pub [u8; 32]);
as_string!(Key);

impl FromStr for Key {
    type Err = String;
    fn from_str(s: &str) -> std::result::Result<Self, String> {
        let mut out = [0; 32];
        if s.len() != 64 || !s.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err("A key has 64 hexadecimal digits".into());
        }
        for (i, b) in out.iter_mut().enumerate() {
            *b = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).map_err(|e| e.to_string())?;
        }
        Ok(Key(out))
    }
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|b| write!(f, "{b:02x}"))
    }
}

impl Key {
    /// Address of the node inside the encrypted interface. It is part of the key, so nobody hands
    /// it out and nobody can have that of another node.
    pub fn address(&self) -> Ipv6Addr {
        let mut a = [0xfd, 0x6f, 0x78, 0x68, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        a[4..].copy_from_slice(&self.0[..12]);
        a.into()
    }
}

/// IPv4 block with its host bits set to zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Cidr {
    base: Ipv4Addr,
    len: u8,
}
as_string!(Cidr);

impl Cidr {
    pub fn mask(self) -> u32 {
        u32::MAX.checked_shl(32 - u32::from(self.len)).unwrap_or(0)
    }
    pub fn base(self) -> Ipv4Addr {
        self.base
    }
    pub fn last(self) -> Ipv4Addr {
        Ipv4Addr::from(u32::from(self.base) | !self.mask())
    }
    pub fn contains(self, o: Cidr) -> bool {
        o.len >= self.len && u32::from(o.base) & self.mask() == u32::from(self.base)
    }
    /// Neither outside the block, nor its network or broadcast address.
    pub fn is_host(self, ip: Ipv4Addr) -> bool {
        self.contains(ip.into()) && ip != self.base && ip != self.last()
    }
    pub fn overlaps(self, o: Cidr) -> bool {
        self.contains(o) || o.contains(self)
    }
}

impl From<Ipv4Addr> for Cidr {
    fn from(base: Ipv4Addr) -> Self {
        Cidr { base, len: 32 }
    }
}

impl FromStr for Cidr {
    type Err = String;
    fn from_str(s: &str) -> std::result::Result<Self, String> {
        let bad = || format!("Invalid IPv4 CIDR: {s:?}");
        let (ip, len) = s.split_once('/').unwrap_or((s, "32"));
        if len.is_empty() || !len.bytes().all(|c| c.is_ascii_digit()) {
            return Err(bad());
        }
        let c = Cidr { base: ip.parse().map_err(|_| bad())?, len: len.parse().map_err(|_| bad())? };
        if c.len > 32 {
            return Err(bad());
        }
        let base = Ipv4Addr::from(u32::from(c.base) & c.mask());
        if base != c.base {
            return Err(format!("{s} is not the start of the block; did you mean {base}/{}?", c.len));
        }
        Ok(c)
    }
}

impl fmt::Display for Cidr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.len == 32 { self.base.fmt(f) } else { write!(f, "{}/{}", self.base, self.len) }
    }
}

/// IPv6 block with its host bits set to zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Cidr6 {
    base: Ipv6Addr,
    len: u8,
}
as_string!(Cidr6);

impl Cidr6 {
    /// Where every card has an address without asking for it, valid only on its own cable.
    pub const LINK: Cidr6 = Cidr6 { base: Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 0), len: 64 };

    fn mask(self) -> u128 {
        u128::MAX.checked_shl(128 - u32::from(self.len)).unwrap_or(0)
    }
    pub fn base(self) -> Ipv6Addr {
        self.base
    }
    pub fn contains(self, o: Cidr6) -> bool {
        o.len >= self.len && u128::from(o.base) & self.mask() == u128::from(self.base)
    }
    pub fn overlaps(self, o: Cidr6) -> bool {
        self.contains(o) || o.contains(self)
    }
    /// The address that a card makes for itself in a /64, from its MAC.
    pub fn of(self, mac: Mac) -> Ipv6Addr {
        let [a, b, c, d, e, f] = mac.0;
        let own = u64::from_be_bytes([a ^ 2, b, c, 0xff, 0xfe, d, e, f]);
        Ipv6Addr::from(u128::from(self.base) | u128::from(own))
    }
}

impl From<Ipv6Addr> for Cidr6 {
    fn from(base: Ipv6Addr) -> Self {
        Cidr6 { base, len: 128 }
    }
}

impl FromStr for Cidr6 {
    type Err = String;
    fn from_str(s: &str) -> std::result::Result<Self, String> {
        let bad = || format!("Invalid IPv6 block: {s:?}");
        let (ip, len) = s.split_once('/').unwrap_or((s, "128"));
        if len.is_empty() || !len.bytes().all(|c| c.is_ascii_digit()) {
            return Err(bad());
        }
        let c = Cidr6 { base: ip.parse().map_err(|_| bad())?, len: len.parse().map_err(|_| bad())? };
        if c.len > 128 {
            return Err(bad());
        }
        let base = Ipv6Addr::from(u128::from(c.base) & c.mask());
        if base != c.base {
            return Err(format!("{s} is not the start of the block; did you mean {base}/{}?", c.len));
        }
        Ok(c)
    }
}

impl fmt::Display for Cidr6 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.len == 128 { self.base.fmt(f) } else { write!(f, "{}/{}", self.base, self.len) }
    }
}

/// `tcp/443`, `udp/5000-5010` or `icmp`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum Service {
    Tcp(u16, u16),
    Udp(u16, u16),
    Icmp,
}
as_string!(Service);

impl Service {
    pub fn covers(self, o: Service) -> bool {
        match (self, o) {
            (Self::Tcp(a, b), Self::Tcp(c, d)) | (Self::Udp(a, b), Self::Udp(c, d)) => a <= c && d <= b,
            (Self::Icmp, Self::Icmp) => true,
            _ => false,
        }
    }
    pub fn is_single(self) -> bool {
        !matches!(self, Self::Tcp(a, b) | Self::Udp(a, b) if a != b)
    }
}

impl FromStr for Service {
    type Err = String;
    fn from_str(s: &str) -> std::result::Result<Self, String> {
        let bad = || format!("Invalid service: {s:?}. Use tcp/443, udp/5000-5010 or icmp");
        if s == "icmp" {
            return Ok(Self::Icmp);
        }
        let (proto, ports) = s.split_once('/').ok_or_else(bad)?;
        let (a, b) = ports.split_once('-').unwrap_or((ports, ports));
        let port = |p: &str| p.parse::<u16>().ok().filter(|n| *n > 0 && !p.starts_with('+')).ok_or_else(bad);
        let (a, b) = (port(a)?, port(b)?);
        match proto {
            _ if a > b => Err(bad()),
            "tcp" => Ok(Self::Tcp(a, b)),
            "udp" => Ok(Self::Udp(a, b)),
            _ => Err(bad()),
        }
    }
}

impl fmt::Display for Service {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (proto, a, b) = match self {
            Self::Icmp => return f.write_str("icmp"),
            Self::Tcp(a, b) => ("tcp", a, b),
            Self::Udp(a, b) => ("udp", a, b),
        };
        if a == b { write!(f, "{proto}/{a}") } else { write!(f, "{proto}/{a}-{b}") }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Node {
    pub name: String,
    /// Address the other nodes send VXLAN traffic to; `0.0.0.0` if it is in no VXLAN network.
    pub ip: Ipv4Addr,
    /// MTU of the physical network joining the nodes.
    #[serde(default = "default_mtu")]
    pub mtu: u32,
}

fn default_mtu() -> u32 {
    1500
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase", deny_unknown_fields)]
pub enum Kind {
    /// Single-node switch with no way out.
    Local { node: String },
    /// Overlay between nodes. NOT encrypted.
    Vxlan { vni: u32, nodes: Vec<String> },
    /// Physical network. Without `vlan`, the whole interface becomes a switch port.
    Vlan {
        #[serde(default)]
        vlan: Option<u16>,
        /// Node → physical interface.
        interfaces: BTreeMap<String, String>,
    },
    /// Between paired nodes that accepted it, encrypted. This is what one node knows of it.
    Shared(Shared),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shared {
    /// This node, its public key and the UDP port where the others find it.
    pub node: String,
    pub key: Key,
    pub port: u16,
    pub id: String,
    pub vni: u32,
    #[serde(default)]
    pub dns: Vec<Ipv4Addr>,
    /// As in `Dhcp`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub names: bool,
    /// The same on every node: machines are known by their cards, not by their numbers.
    #[serde(default)]
    pub groups: Vec<CardGroup>,
    #[serde(default)]
    pub rules: Vec<Rule>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exits: Vec<Exit>,
    #[serde(default)]
    pub peers: Vec<SharedPeer>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CardGroup {
    pub name: String,
    pub macs: BTreeSet<Mac>,
}

/// Another node of the network.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedPeer {
    pub name: String,
    pub key: Key,
    /// Without one, it is the other that has to call.
    #[serde(default)]
    pub endpoint: Option<SocketAddr>,
    /// Those it said to have: nothing else that comes from it gets in.
    #[serde(default)]
    pub cards: Vec<RemoteCard>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoteCard {
    pub mac: Mac,
    pub ips: Vec<Ipv4Addr>,
    #[serde(default)]
    pub any_address: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl SharedPeer {
    pub fn tunnel(&self, network: &str) -> String {
        format!("{TUNNEL}{:012x}", fnv(&[network, &self.key.to_string()]) >> 16)
    }

    /// Its cards, as if they were ports of this node.
    pub fn ports<'a>(&'a self, network: &'a str) -> impl Iterator<Item = Port> + 'a {
        self.cards.iter().map(move |c| Port {
            name: c.name.clone(),
            vm: format!("{:.40}.{}", self.name, c.mac.to_string().replace(':', "")),
            network: network.into(),
            mac: c.mac,
            ips: c.ips.clone(),
            any_address: c.any_address,
            dhcp_server: false,
            plug: None,
            moved: None,
            limit: None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Network {
    pub name: String,
    pub kind: Kind,
    pub cidrs: Vec<Cidr>,
    #[serde(default)]
    pub mtu: Option<u32>,
    /// The router of the network. No VM may use its address unless it is declared as its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gateway: Option<Ipv4Addr>,
    /// Without it, nothing of IPv6 gets in or out of its machines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ipv6: Option<Six>,
    /// The node gives the addresses of its machines. Only for a network that does not leave it:
    /// on the others somebody else already does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dhcp: Option<Dhcp>,
    /// The devices of people may be let in, and its machines see them all at this address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub door: Option<Ipv4Addr>,
    /// Services that several machines give together, each one at an address of its own. On disk they
    /// are in another file, and so has to be whatever is added here from now on: see `kept`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fronts: Vec<Front>,
}

/// Whoever calls `address:port` gets one of the machines of the group `to`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Front {
    /// By which it is found, as if it were a machine.
    pub name: String,
    /// One is given if none is written, where the node gives those of the machines.
    #[serde(default = "nowhere")]
    pub address: Ipv4Addr,
    /// TCP.
    pub port: u16,
    pub to: String,
    /// The one of the machines, if it is not the same.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_port: Option<u16>,
    /// Group that may call it. Without one, the whole network.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// The machines are told who calls, with the PROXY protocol. They have to understand it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub proxy: bool,
}

fn nowhere() -> Ipv4Addr {
    Ipv4Addr::UNSPECIFIED
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Dhcp {
    /// Machines find each other as `web.lan.internal`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub names: bool,
    /// DNS servers. With `names` it is the node that asks them, from its own network, for whatever
    /// is not of this one; without it, they are told to the machines.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dns: Vec<Ipv4Addr>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Six {
    /// A /64, as machines need to make their own addresses.
    pub cidr: Cidr6,
    /// As `gateway`. It is usually one of its cable, `fe80::…`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub router: Option<Ipv6Addr>,
}

impl Six {
    pub fn blocks(&self) -> Vec<Cidr6> {
        vec![self.cidr, Cidr6::LINK]
    }
    /// Those of a card and of nobody else, whatever other ones it uses.
    pub fn of(&self, mac: Mac) -> [Ipv6Addr; 2] {
        [self.cidr.of(mac), Cidr6::LINK.of(mac)]
    }
}

/// Where a port is plugged in now, and the only user that may open its interface.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plug {
    pub node: String,
    pub owner: u32,
    /// For a container instead of a program.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cable: bool,
}

/// Name of the other end of the cable `tap`.
pub fn far_end(tap: &str) -> String {
    format!("{FAR}{}", tap.strip_prefix(TAP).unwrap_or(tap))
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Port {
    pub vm: String,
    /// By which the others find it. Without one, that of the VM.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub network: String,
    pub mac: Mac,
    /// Empty: any address of the network, but none from outside it nor fixed for another VM.
    #[serde(default)]
    pub ips: Vec<Ipv4Addr>,
    /// For routers and nested VMs: any MAC and IP, except those of other ports.
    #[serde(default, skip_serializing_if = "is_false")]
    pub any_address: bool,
    /// It may answer DHCP requests.
    #[serde(default, skip_serializing_if = "is_false")]
    pub dhcp_server: bool,
    /// With it, this module creates the tap. Without it, the VM manager has to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plug: Option<Plug>,
    /// It came running from another node, and until when that was seen, in seconds since 1970.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moved: Option<u64>,
    /// The most that it may send, and the most that it may be sent, in Mbit per second.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

/// In Mbit per second.
const MOST_LIMIT: u32 = 100_000;

fn is_false(b: &bool) -> bool {
    !b
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Group {
    pub name: String,
    pub vms: BTreeSet<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Group(String),
    /// Source addresses, whether they belong to VMs or not.
    Cidr(Cidr),
    Cidr6(Cidr6),
}

/// "`from` can reach `to` over `services`".
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub name: String,
    pub from: Source,
    pub to: String,
    pub services: Vec<Service>,
}

/// Where a machine may go.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Goal {
    Group(String),
    Cidr(Cidr),
    Cidr6(Cidr6),
    Anywhere,
    /// The only one without services: with it alone, the group begins nothing.
    Nowhere,
}

/// "`from` may begin connections with `to` over `services`". A machine that no such rule names begins
/// whatever it wants; from the first one that does, only what they say.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Exit {
    pub name: String,
    pub from: String,
    pub to: Goal,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub services: Vec<Service>,
}

impl Exit {
    /// What is wrong with it, given the groups there are.
    fn check(&self, known: impl Fn(&str) -> bool) -> Option<String> {
        let to = if let Goal::Group(g) = &self.to { Some(g) } else { None };
        if !is_safe_name(&self.name, 63) {
            return Some(format!("Invalid rule name: {:?}", self.name));
        }
        if let Some(g) = [Some(&self.from), to].into_iter().flatten().find(|g| !known(g)) {
            return Some(format!("Rule {} uses a group that does not exist: {g:?}", self.name));
        }
        match (&self.to, self.services.is_empty()) {
            (Goal::Nowhere, false) => Some(format!("Rule {} lets nothing leave, so it has no services", self.name)),
            (Goal::Nowhere, true) | (_, false) => None,
            (_, true) => Some(format!("Rule {} does not say over which services; for example, tcp/443", self.name)),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BondMode {
    /// One card works and the others wait. Any switch will do.
    Backup,
    /// All of them at once (802.3ad). The switch has to be set for it.
    Lacp,
}

/// Cards of a node that work as one, so that a cable, a card or a switch may fail.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bond {
    pub name: String,
    pub node: String,
    pub cards: BTreeSet<String>,
    pub mode: BondMode,
    /// The one that works whenever it can. Only where one works at a time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preferred: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mtu: Option<u32>,
}

impl Bond {
    /// Its interface. Networks use it like that of any card.
    pub fn link(&self) -> String {
        format!("{BOND}{}", self.name)
    }
    pub fn mtu(&self) -> u32 {
        self.mtu.unwrap_or(1500)
    }
}

/// Of networks and bonds. Linux allows 15 letters, and the prefix takes 4.
fn is_link_name(s: &str) -> bool {
    s.len() <= 11 && s.starts_with(|c: char| c.is_ascii_lowercase()) && s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// Could be the name of a card of the node, and is none of ours.
fn is_card_name(s: &str) -> bool {
    is_safe_name(s, 15) && s != "lo" && ![BRIDGE, VLAN, VXLAN, TAP, FAR, BOND, "oxw-", TUNNEL, GIVER, DOOR, DOOR_FAR, FRONT, FRONT_FAR, OUTSIDE].iter().any(|p| s.starts_with(p))
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Desired {
    pub nodes: Vec<Node>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bonds: Vec<Bond>,
    #[serde(default)]
    pub networks: Vec<Network>,
    #[serde(default)]
    pub ports: Vec<Port>,
    #[serde(default)]
    pub groups: Vec<Group>,
    #[serde(default)]
    pub rules: Vec<Rule>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exits: Vec<Exit>,
    /// Not part of a declaration: see `Broken`.
    #[serde(skip)]
    pub broken: Vec<Broken>,
}

/// A service that is declared and is not given, because what it stands on is gone or because this
/// version does not understand it. It stays here until somebody repairs it or deletes it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Broken {
    pub network: String,
    /// As it was written.
    pub front: serde_json::Value,
    pub why: String,
    /// Another version wrote it. With that one it works again by itself.
    #[serde(default, skip_serializing_if = "is_false")]
    pub newer: bool,
}

/// Same rule as VM names: it cannot alter commands, paths or filter rules.
pub fn is_safe_name(s: &str, max: usize) -> bool {
    s.len() <= max
        && s.starts_with(|c: char| c.is_ascii_alphanumeric())
        && s.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

pub(crate) fn fnv(parts: &[&str]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for p in parts {
        for b in p.bytes().chain([0]) {
            h = (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3);
        }
    }
    h
}

/// Labels of letters, digits and hyphens.
pub(crate) fn is_host_name(s: &str) -> bool {
    let label = |l: &str| (1..=63).contains(&l.len()) && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') && !l.starts_with('-') && !l.ends_with('-');
    s.len() <= 200 && s.split('.').all(label)
}

impl Port {
    /// Name of the tap that connects the VM to the switch.
    pub fn tap(&self) -> String {
        format!("{TAP}{:012x}", fnv(&[&self.vm, &self.network]) >> 16)
    }

    pub fn host_name(&self) -> String {
        self.name.as_ref().unwrap_or(&self.vm).to_ascii_lowercase()
    }
}

impl Network {
    pub fn shared(&self) -> Option<&Shared> {
        if let Kind::Shared(s) = &self.kind { Some(s) } else { None }
    }

    /// Who gives the addresses: the last one, with a card that never changes. In a network between
    /// nodes it is the same on all of them, so that a machine that is moved goes on finding it.
    pub fn giver(&self) -> Option<(Mac, Ipv4Addr)> {
        let ip = |back| Some(Ipv4Addr::from(u32::from(self.cidrs.first()?.last()).saturating_sub(back)));
        if let Some(s) = self.shared() {
            let [_, a, b, c] = s.vni.to_be_bytes();
            return Some((Mac([2, 0x6f, 0x78, a, b, c]), ip(1)?));
        }
        self.dhcp.as_ref()?;
        let [.., a, b, c] = fnv(&[&self.name]).to_be_bytes();
        // Many routers are at the last one.
        Some((Mac([2, 0x6f, 0x79, a, b, c]), ip(if self.gateway == ip(1) { 2 } else { 1 })?))
    }

    /// The first one that nobody has. From the middle on, so that the first half is left for those
    /// that somebody chooses.
    pub fn free(&self, taken: &BTreeSet<Ipv4Addr>) -> Option<Ipv4Addr> {
        let block = self.cidrs.first()?;
        let (first, last) = (u32::from(block.base), u32::from(block.last()));
        let middle = first + (last - first) / 2 + 1;
        (middle..last).chain(first + 1..middle).map(Ipv4Addr::from).find(|ip| !taken.contains(ip) && !self.is_own(*ip))
    }

    /// Of the network itself, and so of no machine.
    pub fn is_own(&self, ip: Ipv4Addr) -> bool {
        [self.gateway, self.giver().map(|g| g.1), self.door].contains(&Some(ip)) || self.fronts.iter().any(|f| f.address == ip)
    }

    /// The cards that the node has in it beside whoever gives the addresses, and what they answer for.
    pub fn own_cards(&self) -> Vec<(Mac, Vec<Ipv4Addr>)> {
        let front = self.front().map(|mac| (mac, self.fronts.iter().map(|f| f.address).collect::<BTreeSet<_>>().into_iter().collect()));
        self.door().map(|(mac, ip)| (mac, vec![ip])).into_iter().chain(front).collect()
    }

    /// The card at which its services answer. It never changes either.
    pub fn front(&self) -> Option<Mac> {
        let [.., a, b, c] = fnv(&[&self.name]).to_be_bytes();
        (!self.fronts.is_empty()).then_some(Mac([2, 0x6f, 0x7b, a, b, c]))
    }

    pub fn front_link(&self) -> String {
        format!("{FRONT}{}", self.name)
    }

    pub fn front_far(&self) -> String {
        format!("{FRONT_FAR}{}", self.name)
    }

    /// The card and the address of the door. The card never changes, so machines find it at once.
    pub fn door(&self) -> Option<(Mac, Ipv4Addr)> {
        let [.., a, b, c] = fnv(&[&self.name]).to_be_bytes();
        Some((Mac([2, 0x6f, 0x7a, a, b, c]), self.door?))
    }

    pub fn door_link(&self) -> String {
        format!("{DOOR}{}", self.name)
    }

    pub fn door_far(&self) -> String {
        format!("{DOOR_FAR}{}", self.name)
    }

    pub fn has_names(&self) -> bool {
        self.dhcp.as_ref().is_some_and(|d| d.names) || self.shared().is_some_and(|s| s.names)
    }

    /// Also those of the machines of other nodes.
    fn called(&self, d: &Desired) -> Vec<(String, Ipv4Addr)> {
        let there = self.shared().into_iter().flat_map(|s| &s.peers).flat_map(|p| p.ports(&self.name)).filter(|p| p.name.is_some());
        let all = d.ports.iter().filter(|p| p.network == self.name).cloned().chain(there);
        // On its way from one node to another, a machine is on both.
        let machines = all.filter_map(|p| Some((p.mac, (p.host_name(), *p.ips.first()?)))).collect::<BTreeMap<_, _>>().into_values();
        machines.chain(self.fronts.iter().map(|f| (f.name.clone(), f.address))).collect()
    }

    /// The ending of its names and who has each one. Two machines with the same one have none:
    /// otherwise whoever called theirs like another would get its visits.
    pub fn names(&self, d: &Desired) -> Option<(String, BTreeMap<String, Ipv4Addr>)> {
        if !self.has_names() {
            return None;
        }
        let all = self.called(d);
        let twice: BTreeSet<_> = duplicates(all.iter().map(|(n, _)| n.clone())).into_iter().collect();
        let names = all.into_iter().filter(|(n, _)| !twice.contains(n)).collect();
        Some((format!("{}.{}", self.name, crate::names::ENDING), names))
    }

    pub fn giver_tap(&self) -> String {
        format!("{GIVER}{}", self.name)
    }

    pub fn bridge(&self) -> String {
        format!("{BRIDGE}{}", self.name)
    }

    pub fn nodes(&self) -> Vec<&str> {
        match &self.kind {
            Kind::Local { node } => vec![node],
            Kind::Vxlan { nodes, .. } => nodes.iter().map(String::as_str).collect(),
            Kind::Vlan { interfaces, .. } => interfaces.keys().map(String::as_str).collect(),
            Kind::Shared(s) => vec![&s.node],
        }
    }

    /// Interface through which the switch leaves the node.
    pub fn uplink(&self, node: &str) -> Option<String> {
        match &self.kind {
            // To each of the other nodes there is a tunnel.
            Kind::Local { .. } | Kind::Shared(_) => None,
            Kind::Vxlan { .. } => Some(format!("{VXLAN}{}", self.name)),
            Kind::Vlan { vlan: Some(_), .. } => Some(format!("{VLAN}{}", self.name)),
            Kind::Vlan { vlan: None, interfaces } => interfaces.get(node).cloned(),
        }
    }
}

/// What the ports seen so far use, and no other port may.
#[derive(Default)]
pub struct Taken {
    ids: BTreeSet<(String, String)>,
    macs: BTreeSet<Mac>,
    ips: BTreeSet<Ipv4Addr>,
    taps: BTreeSet<String>,
}

impl Taken {
    /// Notes the port down only if it clashes with none, so that one bad port spoils no other.
    pub fn add(&mut self, p: &Port) -> Vec<String> {
        let mut e = Vec::new();
        let id = (p.vm.clone(), p.network.clone());
        if self.ids.contains(&id) {
            e.push(format!("{} has two ports in {}", p.vm, p.network));
        } else if self.taps.contains(&p.tap()) {
            e.push("Two ports would get the same interface name; rename one of the machines".into());
        }
        if self.macs.contains(&p.mac) {
            e.push(format!("Duplicate MAC: {}", p.mac));
        }
        let mut own = BTreeSet::new();
        for ip in p.ips.iter().filter(|ip| !own.insert(**ip) || self.ips.contains(ip)) {
            e.push(format!("Duplicate IP: {ip}"));
        }
        if e.is_empty() {
            self.ids.insert(id);
            self.macs.insert(p.mac);
            self.ips.append(&mut own);
            self.taps.insert(p.tap());
        }
        e
    }
}

pub(crate) fn duplicates<T: Ord + Clone>(items: impl Iterator<Item = T>) -> Vec<T> {
    let mut seen = BTreeSet::new();
    items.filter(|i| !seen.insert(i.clone())).collect()
}

fn check_shared(n: &Network, s: &Shared, e: &mut Vec<String>) {
    let name = &n.name;
    if s.id.len() != 32 || !s.id.bytes().all(|b| b.is_ascii_hexdigit()) {
        e.push(format!("Invalid identifier of network {name}"));
    }
    if !(1..=0xff_ffff).contains(&s.vni) || s.port == 0 {
        e.push(format!("Invalid number or port of network {name}"));
    }
    if n.cidrs.len() != 1 || n.cidrs[0].len > 28 {
        e.push(format!("Network {name} needs one block of addresses, of /28 or larger"));
        return;
    }
    if n.gateway.is_some() && n.gateway == n.giver().map(|g| g.1) {
        e.push(format!("The last address of {name} is for giving the others: choose another one for the router"));
    }
    if s.names && s.dns.iter().any(|ip| n.cidrs[0].contains((*ip).into()) || ip.is_unspecified() || ip.is_multicast() || ip.is_broadcast()) {
        e.push(format!("With names, each node asks the DNS servers of {name} by itself, so they cannot be machines of that network"));
    }
    if s.peers.len() > 63 || s.dns.len() > 8 || s.groups.len() > 256 || s.rules.len() > 1024 || s.exits.len() > 1024 {
        e.push(format!("Network {name} is too large"));
    }
    for k in duplicates(s.peers.iter().map(|p| p.key).chain([s.key])) {
        e.push(format!("Two nodes of {name} have the same key, {:.8}", k.to_string()));
    }
    for x in duplicates(s.peers.iter().map(|p| &p.name)) {
        e.push(format!("Network {name} lists node {x} twice"));
    }
    let unicast = |m: &Mac| m.0[0] & 1 == 0 && m.0 != [0; 6];
    for p in &s.peers {
        if !is_safe_name(&p.name, 63) {
            e.push(format!("Invalid node name: {:?}", p.name));
        }
        if p.endpoint.is_some_and(|a| a.port() == 0 || a.ip().is_unspecified() || a.ip().is_multicast()) {
            e.push(format!("Invalid address of node {}", p.name));
        }
        if p.cards.len() > 4096 || !duplicates(p.cards.iter().map(|c| c.mac)).is_empty() {
            e.push(format!("The cards of node {} in {name} are too many or repeated", p.name));
        }
        for c in &p.cards {
            let good = |ip: &Ipv4Addr| n.cidrs[0].is_host(*ip) && n.giver().is_none_or(|g| g.1 != *ip);
            if c.name.as_ref().is_some_and(|n| !is_host_name(n)) || !unicast(&c.mac) || c.ips.len() > 16 || !c.ips.iter().all(good) || (c.ips.is_empty() && !c.any_address) {
                e.push(format!("Card {} of node {} in {name} is not valid", c.mac, p.name));
            }
        }
    }
    let known = |g: &str| s.groups.iter().any(|x| x.name == g);
    for g in &s.groups {
        if !is_safe_name(&g.name, 63) || !g.macs.iter().all(unicast) {
            e.push(format!("Invalid group in {name}: {:?}", g.name));
        }
    }
    for x in duplicates(s.groups.iter().map(|g| &g.name)).into_iter().chain(duplicates(s.rules.iter().map(|r| &r.name).chain(s.exits.iter().map(|r| &r.name)))) {
        e.push(format!("Repeated name in {name}: {x}"));
    }
    for r in &s.rules {
        let from = if let Source::Group(g) = &r.from { known(g) } else { true };
        if !is_safe_name(&r.name, 63) || !from || !known(&r.to) || r.services.is_empty() {
            e.push(format!("Rule {:?} of {name} is not valid", r.name));
        }
    }
    e.extend(s.exits.iter().filter_map(|r| r.check(known)).map(|w| format!("{name}: {w}")));
}

impl Desired {
    pub fn from_json(s: &str) -> Result<Self> {
        let d: Self = crate::error::read(s)?;
        d.validate()?;
        Ok(d)
    }

    /// What somebody writes whole has all its machines. Those of the VM manager are told by itself, also while they
    /// have no card, so here they are not known.
    pub fn check_members(&self) -> Result<()> {
        let all = self.groups.iter().flat_map(|g| g.vms.iter().map(move |vm| (g, vm)));
        let missing = all.filter(|(_, vm)| !vm.starts_with(crate::manage::OURS) && !self.ports.iter().any(|p| p.vm == **vm));
        let e: Vec<_> = missing.map(|(g, vm)| format!("Group {} has {vm:?}, which is not among the machines of `ports`", g.name)).collect();
        if e.is_empty() { Ok(()) } else { Err(Error::Invalid(e)) }
    }

    pub fn network(&self, name: &str) -> Option<&Network> {
        self.networks.iter().find(|n| n.name == name)
    }

    pub fn group(&self, name: &str) -> Option<&Group> {
        self.groups.iter().find(|g| g.name == name)
    }

    /// The bond that an interface of a node is, if it is one.
    pub fn bond(&self, node: &str, link: &str) -> Option<&Bond> {
        self.bonds.iter().find(|b| b.node == node && b.link() == link)
    }

    /// Highest MTU the network supports on all its nodes.
    fn max_mtu(&self, net: &Network) -> u32 {
        let nodes = net.nodes();
        let base = self.nodes.iter().filter(|n| nodes.contains(&n.name.as_str())).map(|n| n.mtu).min();
        match net.kind {
            Kind::Local { .. } => 9216,
            // The same on every node, whatever it has below: a machine cannot change it on the move.
            Kind::Shared(_) => 9216 - TUNNEL_OVERHEAD - MESH_OVERHEAD,
            Kind::Vlan { ref interfaces, .. } => {
                let bonds = interfaces.iter().filter_map(|(n, i)| Some(self.bond(n, i)?.mtu())).min();
                base.unwrap_or(1500).min(bonds.unwrap_or(u32::MAX))
            }
            Kind::Vxlan { .. } => base.unwrap_or(1500).saturating_sub(VXLAN_OVERHEAD),
        }
    }

    pub fn mtu(&self, net: &Network) -> u32 {
        net.mtu.unwrap_or(match net.kind {
            Kind::Local { .. } => 1500,
            Kind::Shared(_) => 1500 - TUNNEL_OVERHEAD - MESH_OVERHEAD,
            _ => self.max_mtu(net),
        })
    }

    /// Reports every error at once.
    pub fn validate(&self) -> Result<()> {
        let mut e = Vec::new();
        self.check_nodes(&mut e);
        self.check_bonds(&mut e);
        self.check_networks(&mut e);
        self.check_ports(&mut e);
        self.check_rules(&mut e);
        if e.is_empty() { Ok(()) } else { Err(Error::Invalid(e)) }
    }

    fn check_nodes(&self, e: &mut Vec<String>) {
        for n in &self.nodes {
            if !is_safe_name(&n.name, 63) {
                e.push(format!("Invalid node name: {:?}", n.name));
            }
            let tunnels = self.networks.iter().any(|x| matches!(&x.kind, Kind::Vxlan { nodes, .. } if nodes.contains(&n.name)));
            if (n.ip.is_unspecified() && tunnels) || n.ip.is_loopback() || n.ip.is_multicast() || n.ip.is_broadcast() {
                e.push(format!("Node {} needs an IP the others can reach, not {}", n.name, n.ip));
            }
            if !(626..=9216).contains(&n.mtu) {
                e.push(format!("The MTU of node {} must be between 626 and 9216", n.name));
            }
        }
        for n in duplicates(self.nodes.iter().map(|n| &n.name)) {
            e.push(format!("Duplicate node: {n}"));
        }
        for ip in duplicates(self.nodes.iter().map(|n| n.ip).filter(|ip| !ip.is_unspecified())) {
            e.push(format!("Two nodes use IP {ip}"));
        }
    }

    fn check_bonds(&self, e: &mut Vec<String>) {
        let mut taken: BTreeMap<(&str, &str), String> = BTreeMap::new();
        for n in &self.networks {
            let Kind::Vlan { interfaces, .. } = &n.kind else { continue };
            taken.extend(interfaces.iter().map(|(node, i)| ((node.as_str(), i.as_str()), format!("network {}", n.name))));
        }
        for b in &self.bonds {
            let name = &b.name;
            if !is_link_name(name) {
                e.push(format!("Invalid name for a group of cards: {name:?}. Use up to 11 lowercase letters, digits or '-', starting with a letter"));
            }
            if !self.nodes.iter().any(|n| n.name == b.node) {
                e.push(format!("Group of cards {name} is on a node that does not exist: {:?}", b.node));
            }
            if b.cards.is_empty() || b.cards.len() > 8 {
                e.push(format!("Group of cards {name} needs between 1 and 8 cards"));
            }
            for c in &b.cards {
                if !is_card_name(c) {
                    e.push(format!("Invalid card in the group {name}: {c:?}"));
                }
                if let Some(other) = taken.insert((&b.node, c), format!("the group {name}")) {
                    e.push(format!("{c} is used by {other} and cannot also be in the group {name}"));
                }
            }
            if b.preferred.as_ref().is_some_and(|p| !b.cards.contains(p) || b.mode != BondMode::Backup) {
                e.push(format!("The preferred card of {name} has to be one of its cards, and only makes sense if they work one at a time"));
            }
            if !(1280..=9216).contains(&b.mtu()) {
                e.push(format!("The MTU of the group {name} must be between 1280 and 9216"));
            }
        }
        for (_, n) in duplicates(self.bonds.iter().map(|b| (&b.node, &b.name))) {
            e.push(format!("Two groups of cards are called {n}"));
        }
    }

    fn check_networks(&self, e: &mut Vec<String>) {
        let mut vnis = BTreeMap::new();
        let mut physical = BTreeMap::new();
        let mut shared = BTreeMap::new();
        for n in &self.networks {
            let name = &n.name;
            if !is_link_name(name) {
                e.push(format!(
                    "Invalid network name: {name:?}. Use up to 11 lowercase letters, digits or '-', starting with a letter (Linux allows 15 and the prefix takes 4)"
                ));
            }
            if n.nodes().is_empty() {
                e.push(format!("Network {name} is not on any node"));
            }
            for x in duplicates(n.nodes().into_iter()) {
                e.push(format!("Network {name} lists node {x} twice"));
            }
            for x in n.nodes() {
                if !self.nodes.iter().any(|m| m.name == x) {
                    e.push(format!("Network {name} uses a node that does not exist: {x:?}"));
                }
            }
            match &n.kind {
                Kind::Local { .. } => {}
                Kind::Vxlan { vni, .. } => {
                    if !(1..=0xff_ffff).contains(vni) {
                        e.push(format!("The VNI of {name} must be between 1 and 16777215"));
                    }
                    if let Some(other) = vnis.insert(*vni, name) {
                        e.push(format!("Networks {other} and {name} use the same VNI ({vni})"));
                    }
                }
                Kind::Vlan { vlan, interfaces } => {
                    if vlan.is_some_and(|v| !(1..=4094).contains(&v)) {
                        e.push(format!("The VLAN of {name} must be between 1 and 4094"));
                    }
                    for (node, i) in interfaces {
                        if let Some(b) = i.strip_prefix(BOND) {
                            if self.bond(node, i).is_none() {
                                e.push(format!("Network {name} uses the group of cards {b}, which does not exist on {node}"));
                            }
                        } else if !is_card_name(i) {
                            e.push(format!("Invalid physical interface in network {name}: {i:?}"));
                        }
                        if let Some(other) = physical.insert((node, i, vlan), name) {
                            e.push(format!("Networks {other} and {name} use the same VLAN of {i} on node {node}"));
                        }
                    }
                }
                Kind::Shared(s) => {
                    check_shared(n, s, e);
                    if let Some(other) = shared.insert(s.vni, name) {
                        e.push(format!("Networks {other} and {name} got the same number ({}): create one of them again", s.vni));
                    }
                }
            }
            let (mtu, max) = (self.mtu(n), self.max_mtu(n));
            if !(576..=max).contains(&mtu) {
                let why = if matches!(n.kind, Kind::Vxlan { .. }) {
                    format!(" (VXLAN adds {VXLAN_OVERHEAD} bytes to each packet)")
                } else {
                    String::new()
                };
                e.push(format!("The MTU of {name} is {mtu} and must be between 576 and {max}{why}"));
            }
            if let Some(g) = n.gateway
                && !n.cidrs.iter().any(|c| c.is_host(g))
            {
                e.push(format!("The gateway {g} is not an address of network {name}"));
            }
            if n.cidrs.is_empty() {
                e.push(format!("Network {name} needs at least one CIDR"));
            }
            if let Some(ip) = n.door {
                // Two nodes would answer for the same address.
                if n.shared().is_some() || n.nodes().len() > 1 {
                    e.push(format!("Remote access only reaches networks of one node, and {name} is on several"));
                }
                if !n.cidrs.iter().any(|c| c.is_host(ip)) {
                    e.push(format!("The address for remote access, {ip}, is not one of network {name}"));
                }
                if n.gateway == Some(ip) || n.giver().is_some_and(|g| g.1 == ip) {
                    e.push(format!("{ip} is already taken in {name}: choose another one for remote access"));
                }
                if self.nodes.iter().any(|m| m.ip == ip) {
                    e.push(format!("{ip} is the address of the node: choose another one for the remote access of {name}"));
                }
            }
            crate::front::check(self, n, e);
            if let Some(s) = &n.ipv6 {
                if s.cidr.len != 64 || s.cidr.base.is_multicast() || s.cidr.base.is_unspecified() || s.cidr.overlaps(Cidr6::LINK) || u128::from(s.cidr.base) >> 64 == 0 {
                    e.push(format!("{} is not usable for the IPv6 of {name}: it has to be a /64 of its own", s.cidr));
                }
                if s.router.is_some_and(|r| !s.blocks().iter().any(|b| b.contains(r.into())) || s.blocks().iter().any(|b| b.base == r)) {
                    e.push(format!("The IPv6 router of {name} has to be an address of {} or of {}", s.cidr, Cidr6::LINK));
                }
                if self.mtu(n) < 1280 {
                    e.push(format!("IPv6 needs an MTU of 1280 or more on {name}"));
                }
            }
            if let Some(d) = &n.dhcp {
                if !matches!(n.kind, Kind::Local { .. }) {
                    e.push(format!("The node only gives addresses on a network that does not leave it, and {name} does"));
                }
                if n.cidrs.len() != 1 || n.cidrs[0].len > 28 {
                    e.push(format!("To give addresses, {name} needs one block of them, of /28 or larger"));
                }
                let usable = |ip: &Ipv4Addr| !ip.is_unspecified() && !ip.is_multicast() && !ip.is_broadcast() && (d.names || !ip.is_loopback());
                if d.dns.len() > 4 || !d.dns.iter().all(usable) {
                    e.push(format!("The DNS servers of {name} are not valid: write up to 4 addresses"));
                }
                if let Some(ip) = d.dns.iter().find(|ip| d.names && self.networks.iter().any(|n| !matches!(n.kind, Kind::Vlan { .. }) && n.cidrs.iter().any(|c| c.contains((**ip).into())))) {
                    e.push(format!("The node asks the DNS servers of {name} by itself, and it cannot reach {ip}, which is inside a network of machines"));
                }
            }
            for c in &n.cidrs {
                if !(8..=30).contains(&c.len) || c.base.is_multicast() || c.base.is_loopback() || c.base.is_unspecified() {
                    e.push(format!("CIDR {c} of {name} is not usable for a network of machines"));
                }
                if !matches!(n.kind, Kind::Vlan { .. })
                    && let Some(m) = self.nodes.iter().find(|m| c.contains(m.ip.into()))
                {
                    e.push(format!("CIDR {c} of {name} contains the IP of node {}", m.name));
                }
            }
        }
        for n in duplicates(self.networks.iter().map(|n| &n.name)) {
            e.push(format!("Duplicate network: {n}"));
        }
        let six: Vec<_> = self.networks.iter().filter_map(|n| Some((n, n.ipv6.as_ref()?.cidr))).collect();
        for (i, (n, a)) in six.iter().enumerate() {
            for (m, _) in six[i + 1..].iter().filter(|(_, b)| a.overlaps(*b)) {
                e.push(format!("{} and {} have the same IPv6 block, {a}", n.name, m.name));
            }
        }
        let all: Vec<_> = self.networks.iter().flat_map(|n| n.cidrs.iter().map(move |c| (n, *c))).collect();
        for (i, (n, a)) in all.iter().enumerate() {
            for (m, b) in &all[i + 1..] {
                if a.overlaps(*b) {
                    e.push(format!("{a} ({}) and {b} ({}) overlap", n.name, m.name));
                }
            }
        }
    }

    fn check_ports(&self, e: &mut Vec<String>) {
        let mut taken = Taken::default();
        for p in &self.ports {
            e.extend(self.port_problems(p));
            e.extend(taken.add(p));
        }
    }

    /// Gives an address to each port that needs one and has none.
    pub fn give(&mut self) {
        let mut taken: BTreeSet<_> = self.ports.iter().flat_map(|p| p.ips.iter().copied()).collect();
        for n in self.networks.iter_mut().filter(|n| n.dhcp.is_some()) {
            for i in 0..n.fronts.len() {
                if n.fronts[i].address.is_unspecified() {
                    n.fronts[i].address = n.free(&taken).unwrap_or(Ipv4Addr::UNSPECIFIED);
                }
            }
        }
        for p in self.ports.iter_mut().filter(|p| p.ips.is_empty() && !p.any_address) {
            let Some(n) = self.networks.iter().find(|n| n.name == p.network && n.dhcp.is_some()) else { continue };
            p.ips.extend(n.free(&taken));
            taken.extend(&p.ips);
        }
    }

    /// What is wrong with a port by itself.
    pub fn port_problems(&self, p: &Port) -> Vec<String> {
        let mut e = Vec::new();
        let id = format!("{} in {}", p.vm, p.network);
        if p.name.as_ref().is_some_and(|n| !is_host_name(n)) {
            e.push(format!("Invalid name for {id}: {:?}", p.name.as_deref().unwrap_or_default()));
        }
        if !is_safe_name(&p.vm, 63) || p.vm.parse::<Ipv4Addr>().is_ok() {
            e.push(format!("Invalid machine name: {:?}", p.vm));
        }
        if p.mac.0[0] & 1 == 1 || p.mac.0 == [0; 6] {
            e.push(format!("MAC {} of {id} does not identify a single machine", p.mac));
        }
        if p.limit.is_some_and(|l| !(1..=MOST_LIMIT).contains(&l)) {
            e.push(format!("The limit of {id} goes from 1 to {MOST_LIMIT} Mbit per second"));
        }
        let Some(net) = self.network(&p.network) else {
            e.push(format!("{} uses a network that does not exist: {:?}", p.vm, p.network));
            return e;
        };
        if net.giver().is_some() {
            if p.dhcp_server {
                e.push(format!("On {} the addresses are given by Oxhive: turn off serving DHCP on this card", net.name));
            }
            if p.ips.is_empty() && !p.any_address {
                e.push(format!("{id} has no address yet"));
            }
            if let Some((mac, ip)) = net.giver()
                && (p.ips.contains(&ip) || p.mac == mac)
            {
                e.push(format!("{ip} is taken in {}: it is where machines ask for their addresses", net.name));
            }
        }
        if let Some((mac, ip)) = net.door()
            && (p.ips.contains(&ip) || p.mac == mac)
        {
            e.push(format!("{ip} is taken in {}: it is the address of remote access", net.name));
        }
        if let Some(f) = net.fronts.iter().find(|f| p.ips.contains(&f.address)) {
            e.push(format!("{} is taken in {}: it is the address of the service {}", f.address, net.name, f.name));
        }
        if net.front() == Some(p.mac) {
            e.push(format!("MAC {} of {id} is that of the services of the network", p.mac));
        }
        for ip in &p.ips {
            match net.cidrs.iter().find(|c| c.contains((*ip).into())) {
                None => e.push(format!("IP {ip} of {id} is outside the network")),
                Some(c) if !c.is_host(*ip) => e.push(format!("IP {ip} of {id} is the network or broadcast address")),
                _ => {}
            }
        }
        e
    }

    fn check_rules(&self, e: &mut Vec<String>) {
        for g in &self.groups {
            if !is_safe_name(&g.name, 63) {
                e.push(format!("Invalid group name: {:?}", g.name));
            }
            for vm in g.vms.iter().filter(|vm| !is_safe_name(vm, 63)) {
                e.push(format!("Invalid machine name: {vm:?}"));
            }
        }
        for g in duplicates(self.groups.iter().map(|g| &g.name)) {
            e.push(format!("Duplicate group: {g}"));
        }
        for r in &self.rules {
            if !is_safe_name(&r.name, 63) {
                e.push(format!("Invalid rule name: {:?}", r.name));
            }
            let from = if let Source::Group(g) = &r.from { Some(g) } else { None };
            for g in from.into_iter().chain([&r.to]) {
                if self.group(g).is_none() {
                    e.push(format!("Rule {} uses a group that does not exist: {g:?}", r.name));
                }
            }
            if r.services.is_empty() {
                e.push(format!("Rule {} does not say over which services; for example, tcp/443", r.name));
            }
        }
        e.extend(self.exits.iter().filter_map(|r| r.check(|g| self.group(g).is_some())));
        for r in duplicates(self.rules.iter().map(|r| &r.name).chain(self.exits.iter().map(|r| &r.name))) {
            e.push(format!("Duplicate rule: {r}"));
        }
    }

    /// Valid declarations that probably do not do what is expected.
    pub fn warnings(&self) -> Vec<String> {
        let nets = |g: &str| -> BTreeSet<&str> {
            let vms = self.group(g).map(|g| &g.vms);
            self.ports.iter().filter(|p| vms.is_some_and(|v| v.contains(&p.vm))).map(|p| p.network.as_str()).collect()
        };
        let mut out = Vec::new();
        // Not an error: a VM may lose its last port, or get its first one later.
        for (g, vm) in self.groups.iter().flat_map(|g| g.vms.iter().map(move |vm| (g, vm))) {
            if !self.ports.iter().any(|p| &p.vm == vm) {
                out.push(format!("Group {} includes {vm:?}, which has no ports", g.name));
            }
        }
        for n in &self.networks {
            let twice: BTreeSet<_> = duplicates(n.called(self).into_iter().map(|c| c.0)).into_iter().filter(|_| n.has_names()).collect();
            for name in twice {
                out.push(format!("Several machines or services of {} are called {name}, so nobody finds them by that name", n.name));
            }
        }
        for r in &self.rules {
            if let Source::Group(g) = &r.from
                && nets(g).is_disjoint(&nets(&r.to))
            {
                out.push(format!("Rule {} has no effect: {g} and {} share no network", r.name, r.to));
            }
        }
        for r in &self.exits {
            let from = nets(&r.from);
            match &r.to {
                Goal::Group(g) if from.is_disjoint(&nets(g)) => {
                    out.push(format!("Rule {} lets nothing leave: {} and {g} share no network. For machines behind a router, write their addresses", r.name, r.from));
                }
                Goal::Cidr6(_) if !self.networks.iter().any(|n| n.ipv6.is_some() && from.contains(n.name.as_str())) => {
                    out.push(format!("Rule {} lets nothing leave: no network of {} has IPv6", r.name, r.from));
                }
                _ => {}
            }
        }
        out
    }
}
