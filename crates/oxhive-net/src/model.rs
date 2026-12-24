//! What the user declares, and its validation.

use crate::error::{Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::net::Ipv4Addr;
use std::str::FromStr;

/// IP (20), UDP (8), VXLAN (8) and inner Ethernet (14) headers.
pub const VXLAN_OVERHEAD: u32 = 50;
/// Deliberately not the standard 4789, so the input filter never affects foreign VXLANs.
pub const VXLAN_PORT: u16 = 14789;
pub const BRIDGE: &str = "oxb-";
pub const VLAN: &str = "oxv-";
pub const VXLAN: &str = "oxx-";
pub const TAP: &str = "oxt";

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

/// IPv4 block with its host bits set to zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Cidr {
    base: Ipv4Addr,
    len: u8,
}
as_string!(Cidr);

impl Cidr {
    fn mask(self) -> u32 {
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
}

/// Where a port is plugged in now, and the only user that may open its interface.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plug {
    pub node: String,
    pub owner: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Port {
    pub vm: String,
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
}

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

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Desired {
    pub nodes: Vec<Node>,
    #[serde(default)]
    pub networks: Vec<Network>,
    #[serde(default)]
    pub ports: Vec<Port>,
    #[serde(default)]
    pub groups: Vec<Group>,
    #[serde(default)]
    pub rules: Vec<Rule>,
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

impl Port {
    /// Name of the tap that connects the VM to the switch.
    pub fn tap(&self) -> String {
        format!("{TAP}{:012x}", fnv(&[&self.vm, &self.network]) >> 16)
    }
}

impl Network {
    pub fn bridge(&self) -> String {
        format!("{BRIDGE}{}", self.name)
    }

    pub fn nodes(&self) -> Vec<&str> {
        match &self.kind {
            Kind::Local { node } => vec![node],
            Kind::Vxlan { nodes, .. } => nodes.iter().map(String::as_str).collect(),
            Kind::Vlan { interfaces, .. } => interfaces.keys().map(String::as_str).collect(),
        }
    }

    /// Interface through which the switch leaves the node.
    pub fn uplink(&self, node: &str) -> Option<String> {
        match &self.kind {
            Kind::Local { .. } => None,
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
            e.push("Two ports would get the same interface name; rename one of the VMs".into());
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

fn duplicates<T: Ord + Clone>(items: impl Iterator<Item = T>) -> Vec<T> {
    let mut seen = BTreeSet::new();
    items.filter(|i| !seen.insert(i.clone())).collect()
}

impl Desired {
    pub fn from_json(s: &str) -> Result<Self> {
        let d: Self = serde_json::from_str(s)?;
        d.validate()?;
        Ok(d)
    }

    pub fn network(&self, name: &str) -> Option<&Network> {
        self.networks.iter().find(|n| n.name == name)
    }

    pub fn group(&self, name: &str) -> Option<&Group> {
        self.groups.iter().find(|g| g.name == name)
    }

    /// Highest MTU the network supports on all its nodes.
    fn max_mtu(&self, net: &Network) -> u32 {
        let nodes = net.nodes();
        let base = self.nodes.iter().filter(|n| nodes.contains(&n.name.as_str())).map(|n| n.mtu).min();
        match net.kind {
            Kind::Local { .. } => 9216,
            Kind::Vlan { .. } => base.unwrap_or(1500),
            Kind::Vxlan { .. } => base.unwrap_or(1500).saturating_sub(VXLAN_OVERHEAD),
        }
    }

    pub fn mtu(&self, net: &Network) -> u32 {
        net.mtu.unwrap_or(match net.kind {
            Kind::Local { .. } => 1500,
            _ => self.max_mtu(net),
        })
    }

    /// Reports every error at once.
    pub fn validate(&self) -> Result<()> {
        let mut e = Vec::new();
        self.check_nodes(&mut e);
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

    fn check_networks(&self, e: &mut Vec<String>) {
        let mut vnis = BTreeMap::new();
        let mut physical = BTreeMap::new();
        for n in &self.networks {
            let name = &n.name;
            let ok = name.len() <= 11
                && name.starts_with(|c: char| c.is_ascii_lowercase())
                && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
            if !ok {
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
                        if !is_safe_name(i, 15) || i == "lo" || [BRIDGE, VLAN, VXLAN, TAP].iter().any(|p| i.starts_with(p)) {
                            e.push(format!("Invalid physical interface in network {name}: {i:?}"));
                        }
                        if let Some(other) = physical.insert((node, i, vlan), name) {
                            e.push(format!("Networks {other} and {name} use the same VLAN of {i} on node {node}"));
                        }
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
            for c in &n.cidrs {
                if !(8..=30).contains(&c.len) || c.base.is_multicast() || c.base.is_loopback() || c.base.is_unspecified() {
                    e.push(format!("CIDR {c} of {name} is not usable for a VM network"));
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

    /// What is wrong with a port by itself.
    pub fn port_problems(&self, p: &Port) -> Vec<String> {
        let mut e = Vec::new();
        let id = format!("{} in {}", p.vm, p.network);
        if !is_safe_name(&p.vm, 63) || p.vm.parse::<Ipv4Addr>().is_ok() {
            e.push(format!("Invalid VM name: {:?}", p.vm));
        }
        if p.mac.0[0] & 1 == 1 || p.mac.0 == [0; 6] {
            e.push(format!("MAC {} of {id} does not identify a single machine", p.mac));
        }
        let Some(net) = self.network(&p.network) else {
            e.push(format!("{} uses a network that does not exist: {:?}", p.vm, p.network));
            return e;
        };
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
                e.push(format!("Invalid VM name: {vm:?}"));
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
        for r in duplicates(self.rules.iter().map(|r| &r.name)) {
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
        for r in &self.rules {
            if let Source::Group(g) = &r.from
                && nets(g).is_disjoint(&nets(&r.to))
            {
                out.push(format!("Rule {} has no effect: {g} and {} share no network", r.name, r.to));
            }
        }
        out
    }
}
