//! Networks between nodes: what is agreed, how two copies of it are compared and who has each
//! card. All of it is pure; `manager::shared` talks to the other nodes and to `oxhive-net`.
//!
//! Every node keeps the whole definition, so none is in charge and each works alone. A definition
//! carries the hashes of those it comes from: that tells a node that was away, which catches up,
//! from two people who changed it at the same time, which only a person can settle.

use crate::model::is_safe_name;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::net::{Ipv4Addr, Ipv6Addr};

/// Versions that a node can be behind and still catch up by itself.
const HISTORY: usize = 256;
/// Many more than anybody makes, and there is always room for the next one.
const VERSIONS: u64 = u32::MAX as u64;
pub const MAX_CARDS: usize = 4096;
/// What fits in a cable of 1500 with everything that goes around the packet.
pub const MTU: u32 = 1350;

/// As a node says that it understands it.
pub const NAMES: &str = "names";
pub const IPV6: &str = "ipv6";
pub const EXITS: &str = "rules for what leaves";
/// Instead of a block: the one of the network itself.
const AUTO: &str = "auto";

type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Member {
    /// Of its certificate.
    pub fingerprint: String,
    /// As it is called by whoever added it.
    pub name: String,
    /// Part of the range whose addresses only this node gives.
    pub share: u8,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Group {
    pub name: String,
    /// Machines have a number on each node, but always the same card.
    pub macs: BTreeSet<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Group(String),
    Cidr(String),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetworkRule {
    pub name: String,
    pub from: Source,
    pub to: String,
    pub services: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Goal {
    Group(String),
    Cidr(String),
    Cidr6(String),
    Anywhere,
    Nowhere,
}

/// What the machines of a group may begin. Those that no such rule names begin whatever they want.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Exit {
    pub name: String,
    pub from: String,
    pub to: Goal,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub services: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Definition {
    // From here to `vni` it never changes: machines would be cut off when moved.
    pub id: String,
    pub name: String,
    pub cidr: String,
    /// Parts in which the range is divided, one for each node there has ever been.
    pub shares: u8,
    pub mtu: u32,
    pub vni: u32,
    pub version: u64,
    /// Hashes of the versions it comes from, the last one at the end.
    pub history: Vec<String>,
    pub members: Vec<Member>,
    /// Those that are no longer in it, whose part is not given to anybody else.
    #[serde(default)]
    pub former: Vec<Member>,
    pub next_share: u8,
    #[serde(default)]
    pub gateway: Option<Ipv4Addr>,
    #[serde(default)]
    pub dns: Vec<Ipv4Addr>,
    /// Machines find each other as `web.red.internal`, and it is each node that asks `dns` for the
    /// rest. As every field from here on, it is left out while it is not used: see `hash`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub names: bool,
    /// Its /64, if it also has IPv6. Each card has the address there that comes from its MAC.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ipv6: Option<String>,
    #[serde(default)]
    pub groups: Vec<Group>,
    #[serde(default)]
    pub rules: Vec<NetworkRule>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exits: Vec<Exit>,
}

/// What a person may change.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedEdit {
    #[serde(default)]
    pub gateway: Option<Ipv4Addr>,
    #[serde(default)]
    pub dns: Vec<Ipv4Addr>,
    /// Without it, as it was: whoever does not know of them must not turn them off.
    #[serde(default)]
    pub names: Option<bool>,
    /// A /64, `auto` for one of its own, or empty to turn it off. Without it, as it was.
    #[serde(default)]
    pub ipv6: Option<String>,
    /// Fingerprints, with this node among them.
    pub members: Vec<String>,
    #[serde(default)]
    pub groups: Vec<Group>,
    #[serde(default)]
    pub rules: Vec<NetworkRule>,
    /// Without it, as they were.
    #[serde(default)]
    pub exits: Option<Vec<Exit>>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Order {
    Same,
    /// The other one comes from ours.
    Behind,
    /// Ours comes from the other one.
    Ahead,
    /// Both changed without knowing of each other.
    Conflict,
}

/// First address and length.
fn block(cidr: &str) -> Option<(u32, u32)> {
    let (base, len) = cidr.split_once('/')?;
    let (base, len): (Ipv4Addr, u32) = (base.parse().ok()?, len.parse().ok()?);
    let exact = (1..=32).contains(&len) && u32::from(base) & (u32::MAX >> len.min(31)) == 0;
    (exact && format!("{base}/{len}") == cidr).then_some((base.into(), len))
}

/// Start of a /64 that a network may have.
fn block6(s: &str) -> Option<Ipv6Addr> {
    let base: Ipv6Addr = s.strip_suffix("/64")?.parse().ok()?;
    let top = base.segments()[0];
    let usable = u128::from(base) as u64 == 0 && base.segments()[..4] != [0; 4] && top & 0xff00 != 0xff00 && top & 0xffc0 != 0xfe80;
    usable.then_some(base)
}

/// Any block of IPv6, written as everybody does.
fn is_block6(s: &str) -> bool {
    let (base, len) = s.split_once('/').unwrap_or((s, "128"));
    let (Ok(b), Ok(l)) = (base.parse::<Ipv6Addr>(), len.parse::<u32>()) else { return false };
    let inside = l == 0 && u128::from(b) == 0 || (1..=128).contains(&l) && u128::from(b).trailing_zeros() >= 128 - l;
    inside && b.to_string() == base && l.to_string() == len
}

/// Any address, in or out of the range.
fn is_block4(c: &str) -> bool {
    c == "0.0.0.0/0" || c.parse::<Ipv4Addr>().is_ok() || block(c).is_some()
}

pub fn is_mac(s: &str) -> bool {
    let parts: Vec<_> = s.split(':').collect();
    let hex = |p: &&str| p.len() == 2 && p.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    parts.len() == 6 && parts.iter().all(hex) && u8::from_str_radix(parts[0], 16).is_ok_and(|b| b & 1 == 0) && s != "00:00:00:00:00:00"
}

/// Of a card, written in any of the usual ways, as `aa:bb:cc:dd:ee:ff`. One of a group, or of nobody, is not of a card.
pub fn mac_of(text: &str) -> Option<String> {
    let parts: Vec<_> = text.split([':', '-']).map(|p| u8::from_str_radix(p, 16).ok().filter(|_| p.len() == 2 && !p.starts_with('+'))).collect::<Option<_>>()?;
    (parts.len() == 6 && parts[0] & 1 == 0 && parts.iter().any(|b| *b != 0)).then(|| parts.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(":"))
}

pub fn is_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn is_service(s: &str) -> bool {
    if s == "icmp" {
        return true;
    }
    let Some((proto, ports)) = s.split_once('/') else { return false };
    let (from, to) = ports.split_once('-').unwrap_or((ports, ports));
    let port = |p: &str| if p.bytes().all(|b| b.is_ascii_digit()) { p.parse::<u16>().ok().filter(|p| *p > 0) } else { None };
    ["tcp", "udp"].contains(&proto) && port(from).zip(port(to)).is_some_and(|(a, b)| a <= b)
}

fn repeated<T: Ord>(items: impl Iterator<Item = T>) -> bool {
    let mut seen = BTreeSet::new();
    !items.into_iter().all(|i| seen.insert(i))
}

impl Definition {
    pub fn hash(&self) -> String {
        let text = serde_json::to_vec(self).unwrap_or_default();
        Sha256::digest(text).iter().take(16).map(|b| format!("{b:02x}")).collect()
    }

    /// A private block that no other network has, for as long as this one exists.
    fn own_block(&self) -> Option<String> {
        let part = |i: usize| u8::from_str_radix(self.id.get(i * 2..i * 2 + 2)?, 16).ok();
        let mut a = [0; 16];
        a[0] = 0xfd;
        for (i, b) in a[1..8].iter_mut().enumerate() {
            *b = part(i)?;
        }
        Some(format!("{}/64", Ipv6Addr::from(a)))
    }

    /// As `ipv6` in a `SharedEdit`.
    pub fn with_ipv6(&mut self, wanted: &str) -> Result<()> {
        let new = match wanted.trim() {
            "" => None,
            AUTO => Some(self.own_block().ok_or("The identifier of the network is not valid")?),
            s => Some(block6(s).map(|b| format!("{b}/64")).ok_or_else(|| format!("{s:?} is not a block of IPv6 for a network, such as 2001:db8:1::/64"))?),
        };
        if self.ipv6.is_some() && new.is_some() && self.ipv6 != new {
            return Err("Its machines would lose their connections with another block. Turn IPv6 off first".into());
        }
        self.ipv6 = new;
        Ok(())
    }

    /// The only address of its block that a card may use.
    pub fn address6(&self, mac: &str) -> Option<Ipv6Addr> {
        let base = block6(self.ipv6.as_ref()?)?;
        let m: Vec<u8> = mac.split(':').map(|p| u8::from_str_radix(p, 16).ok()).collect::<Option<_>>()?;
        let [a, b, c, d, e, f] = m[..] else { return None };
        Some(Ipv6Addr::from(u128::from(base) | u128::from(u64::from_be_bytes([a ^ 2, b, c, 0xff, 0xfe, d, e, f]))))
    }

    /// What all of its nodes have to understand.
    pub fn needs(&self) -> impl Iterator<Item = &'static str> {
        self.names.then_some(NAMES).into_iter().chain(self.ipv6.as_ref().map(|_| IPV6)).chain((!self.exits.is_empty()).then_some(EXITS))
    }

    pub fn member(&self, fingerprint: &str) -> Option<&Member> {
        self.members.iter().find(|m| m.fingerprint == fingerprint)
    }

    /// Whoever gives the addresses has the last one, on every node.
    pub fn giver(&self) -> Option<Ipv4Addr> {
        let (base, len) = block(&self.cidr)?;
        Some(Ipv4Addr::from(base + ((1u64 << (32 - len)) - 2) as u32))
    }

    pub fn contains(&self, ip: Ipv4Addr) -> bool {
        let Some((base, len)) = block(&self.cidr) else { return false };
        let at = u64::from(u32::from(ip)).checked_sub(base.into());
        at.is_some_and(|at| at > 0 && at < (1 << (32 - len)) - 1) && self.giver() != Some(ip)
    }

    /// Part of the range that an address belongs to.
    pub fn share_of(&self, ip: Ipv4Addr) -> Option<u8> {
        let (base, len) = block(&self.cidr)?;
        let size = (1u64 << (32 - len)) / u64::from(self.shares.max(1));
        self.contains(ip).then(|| ((u64::from(u32::from(ip)) - u64::from(base)) / size) as u8)
    }

    /// First address of a part that nobody uses.
    pub fn free(&self, share: u8, used: impl Fn(Ipv4Addr) -> bool) -> Option<Ipv4Addr> {
        let (base, len) = block(&self.cidr)?;
        let size = (1u64 << (32 - len)) / u64::from(self.shares.max(1));
        let first = u64::from(base) + size * u64::from(share);
        (first..first + size).filter_map(|n| Some(Ipv4Addr::from(u32::try_from(n).ok()?))).find(|ip| self.contains(*ip) && self.gateway != Some(*ip) && !used(*ip))
    }

    /// It also comes from other nodes, so nothing is taken for granted.
    pub fn check(&self) -> Result<()> {
        let ok = self.name.len() <= 11 && self.name.starts_with(|c: char| c.is_ascii_lowercase()) && self.name.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-');
        if !ok {
            return Err("A network name has up to 11 lowercase letters, digits or '-', and starts with a letter".into());
        }
        let Some((base, len)) = block(&self.cidr) else { return Err(format!("{:?} is not a range of addresses such as 10.20.0.0/24", self.cidr)) };
        let first = Ipv4Addr::from(base);
        if !(8..=28).contains(&len) || first.is_multicast() || first.is_loopback() || first.is_unspecified() {
            return Err("The range has to be between /8 and /28, for machines".into());
        }
        if ![4, 8, 16, 32].contains(&self.shares) || (1u64 << (32 - len)) / u64::from(self.shares) < 4 {
            return Err("The range is divided into 4, 8, 16 or 32 parts, with at least 4 addresses each".into());
        }
        if !(576..=9066).contains(&self.mtu) || !(1..=0xff_ffff).contains(&self.vni) || !is_hex(&self.id, 32) {
            return Err("The MTU, the number or the identifier of the network is not valid".into());
        }
        if self.history.len() > HISTORY || !self.history.iter().all(|h| is_hex(h, 32)) || !(1..=VERSIONS).contains(&self.version) {
            return Err("The history of the network is not valid".into());
        }
        let all = || self.members.iter().chain(&self.former);
        if self.members.is_empty() || all().any(|m| !is_hex(&m.fingerprint, 64) || !is_safe_name(&m.name, 63) || m.share >= self.next_share) || self.next_share > self.shares {
            return Err("The nodes of the network are not valid".into());
        }
        if repeated(all().map(|m| &m.fingerprint)) || repeated(all().map(|m| m.share)) {
            return Err("A node of the network is repeated".into());
        }
        if self.gateway.is_some_and(|g| !self.contains(g)) {
            return Err(format!("The router needs an address of {}, and not the last one, {}, which is for giving the others", self.cidr, self.giver().unwrap_or(first)));
        }
        if self.dns.len() > 8 || self.groups.len() > 256 || self.rules.len() > 1024 || self.exits.len() > 1024 {
            return Err("There are too many DNS servers, groups or rules".into());
        }
        if let Some(six) = &self.ipv6 {
            if block6(six).is_none_or(|b| format!("{b}/64") != *six) {
                return Err(format!("{six:?} is not a block of IPv6 for a network"));
            }
            if self.mtu < 1280 {
                return Err("IPv6 needs an MTU of 1280 or more, and that of a network cannot be changed".into());
            }
        }
        let inside = |ip: &Ipv4Addr| u32::from(*ip) >> (32 - len) == base >> (32 - len);
        if let Some(ip) = self.dns.iter().find(|ip| self.names && inside(ip)) {
            return Err(format!("With names, each node asks the DNS servers by itself, and it cannot reach {ip}, which is a machine of this network"));
        }
        for g in &self.groups {
            if !is_safe_name(&g.name, 63) || g.macs.len() > MAX_CARDS || !g.macs.iter().all(|m| is_mac(m)) {
                return Err(format!("Group {:?} is not valid", g.name));
            }
        }
        let known = |g: &String| self.groups.iter().any(|x| x.name == *g);
        for r in &self.rules {
            let from = match &r.from {
                Source::Group(g) => known(g),
                Source::Cidr(c) => is_block4(c),
            };
            if !is_safe_name(&r.name, 63) || !from || !known(&r.to) {
                return Err(format!("Rule {:?} needs a name, a group or addresses, and the group they may reach", r.name));
            }
            if r.services.is_empty() || r.services.len() > 64 || !r.services.iter().all(|s| is_service(s)) {
                return Err(format!("Rule {} needs services such as tcp/443, udp/5000-5010 or icmp", r.name));
            }
        }
        for r in &self.exits {
            let to = match &r.to {
                Goal::Group(g) => known(g),
                Goal::Cidr(c) => is_block4(c),
                Goal::Cidr6(c) => is_block6(c),
                Goal::Anywhere | Goal::Nowhere => true,
            };
            if !is_safe_name(&r.name, 63) || !known(&r.from) || !to {
                return Err(format!("Rule {:?} needs a name, the group that it is for, and a group or addresses where it may go", r.name));
            }
            let nowhere = r.to == Goal::Nowhere;
            if nowhere != r.services.is_empty() || r.services.len() > 64 || !r.services.iter().all(|s| is_service(s)) {
                return Err(if nowhere { format!("Rule {} lets nothing leave, so it has no services", r.name) } else { format!("Rule {} needs services such as tcp/443, udp/5000-5010 or icmp", r.name) });
            }
        }
        if repeated(self.groups.iter().map(|g| &g.name)) || repeated(self.rules.iter().map(|r| &r.name).chain(self.exits.iter().map(|r| &r.name))) {
            return Err("Two groups or two rules have the same name".into());
        }
        Ok(())
    }

    /// The other one is the same network, with what never changes as it was.
    pub fn is_same_network(&self, o: &Definition) -> bool {
        let fixed = |d: &Definition| (d.id.clone(), d.name.clone(), d.cidr.clone(), d.shares, d.mtu, d.vni);
        fixed(self) == fixed(o)
    }

    fn after(mut self, before: &[&Definition]) -> Self {
        let mut history: Vec<String> = vec![];
        for h in before.iter().flat_map(|d| d.history.iter().cloned()).chain(before.iter().map(|d| d.hash())) {
            if !history.contains(&h) {
                history.push(h);
            }
        }
        self.version = before.iter().map(|d| d.version).max().unwrap_or(0) + 1;
        self.history = history.split_off(history.len().saturating_sub(HISTORY));
        self
    }

    /// `name` says how each node is called here.
    pub fn edited(&self, e: SharedEdit, name: impl Fn(&str) -> Option<String>) -> Result<Definition> {
        let mut new = self.clone();
        (new.gateway, new.dns, new.groups, new.rules) = (e.gateway, e.dns, e.groups, e.rules);
        new.names = e.names.unwrap_or(new.names);
        new.exits = e.exits.unwrap_or(new.exits);
        if let Some(six) = &e.ipv6 {
            new.with_ipv6(six)?;
        }
        let (stay, gone): (Vec<_>, Vec<_>) = new.members.into_iter().partition(|m| e.members.contains(&m.fingerprint));
        new.members = stay;
        new.former.extend(gone);
        for f in &e.members {
            if new.member(f).is_some() {
                continue;
            }
            // Whoever comes back finds its part as it left it.
            if let Some(i) = new.former.iter().position(|m| m.fingerprint == *f) {
                let back = new.former.remove(i);
                new.members.push(back);
                continue;
            }
            let name = name(f).ok_or("Pair this node with the others before putting them in the network")?;
            if new.next_share >= new.shares {
                return Err(format!("This network was made for {} nodes, counting those that left it", new.shares));
            }
            new.members.push(Member { fingerprint: f.clone(), name, share: new.next_share });
            new.next_share += 1;
        }
        let new = new.after(&[self]);
        new.check()?;
        Ok(new)
    }

    /// Its groups without those cards. A group that is left empty stays, because the rules name it.
    pub fn without(&self, macs: &BTreeSet<String>) -> Definition {
        let mut new = self.clone();
        for g in &mut new.groups {
            g.macs.retain(|m| !macs.contains(m));
        }
        new.after(&[self])
    }

    /// Ends a conflict: `self` stays, and both nodes see it as the one that follows theirs.
    pub fn settled(&self, other: &Definition) -> Definition {
        let mut new = self.clone();
        new.next_share = self.next_share.max(other.next_share);
        for m in other.members.iter().chain(&other.former) {
            let clash = new.members.iter().chain(&new.former).any(|x| x.fingerprint == m.fingerprint || x.share == m.share);
            if !clash {
                new.former.push(m.clone());
            }
        }
        new.after(&[self, other])
    }
}

pub fn compare(ours: &Definition, theirs: &Definition) -> Order {
    let (a, b) = (ours.hash(), theirs.hash());
    if a == b {
        Order::Same
    } else if theirs.history.contains(&a) {
        Order::Behind
    } else if ours.history.contains(&b) {
        Order::Ahead
    } else {
        Order::Conflict
    }
}

/// Of a machine, as its node tells it to the others.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Card {
    pub mac: String,
    pub ips: Vec<Ipv4Addr>,
    #[serde(default)]
    pub any_address: bool,
    /// Name of the machine, for people.
    pub name: String,
    /// Node to which it is moving.
    #[serde(default)]
    pub moving_to: Option<String>,
    /// Of a protected machine: each start has a higher one, and is not given until the previous
    /// one is over (docs/HA.md).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub epoch: Option<u64>,
}

impl Card {
    pub fn check(&self, d: &Definition) -> bool {
        is_mac(&self.mac) && self.ips.len() <= 16 && self.ips.iter().all(|ip| d.contains(*ip)) && is_safe_name(&self.name, 63)
    }
}

/// What a node says that it has.
pub struct Claim<'a> {
    pub node: &'a str,
    /// Lately; one that is off does not keep its machines from starting elsewhere.
    pub heard: bool,
    pub cards: &'a [Card],
}

/// Which cards and addresses are whose. Whoever had one keeps it until it lets go of it, says that
/// it is on its way to the other, or is not heard: nobody takes the traffic of a machine by saying
/// that it is theirs. A protected machine that was started again elsewhere does not wait for that
/// silence: its card says a higher epoch than the one that its holder said.
#[derive(Clone, Debug, Default)]
pub struct Holders {
    macs: BTreeMap<String, String>,
    ips: BTreeMap<Ipv4Addr, String>,
}

impl Holders {
    /// The cards that are taken as good of each node.
    pub fn settle(&mut self, claims: &[Claim]) -> BTreeMap<String, Vec<Card>> {
        let mut by_mac: BTreeMap<&str, Vec<(&Claim, &Card)>> = BTreeMap::new();
        for c in claims {
            for card in c.cards {
                by_mac.entry(&card.mac).or_default().push((c, card));
            }
        }
        self.macs.retain(|m, _| by_mac.contains_key(m.as_str()));
        let mut good: Vec<(&Claim, &Card)> = vec![];
        for (mac, who) in &mut by_mac {
            let last = who.iter().filter_map(|(_, c)| c.epoch).max();
            let over = who.iter().any(|(_, c)| c.epoch.is_some() && c.epoch < last);
            who.retain(|(_, c)| c.epoch.is_none() || c.epoch == last);
            let of = |node: &str| who.iter().find(|(c, _)| c.node == node);
            let first = who.iter().find(|(_, card)| card.moving_to.as_deref().is_some_and(|to| of(to).is_some())).or(who.first());
            let known = self.macs.get(*mac).and_then(|n| of(n));
            let first = who.iter().find(|(_, c)| over && c.epoch == last).or(first);
            let holder = match known {
                Some(h) if h.0.heard => h,
                // Not heard: another one that is takes over, if there is one.
                Some(h) => who.iter().find(|(c, _)| c.heard).unwrap_or(h),
                None => match first {
                    Some(f) => f,
                    None => continue,
                },
            };
            self.macs.insert(mac.to_string(), holder.0.node.into());
            good.extend(who.iter().filter(|(c, _)| c.node == holder.0.node || !c.heard || holder.1.moving_to.as_deref() == Some(c.node)));
        }
        // The same for addresses, between different cards.
        let has = |ip: &Ipv4Addr, mac: &str| good.iter().any(|(_, c)| c.mac == mac && c.ips.contains(ip));
        self.ips.retain(|ip, mac| has(ip, mac));
        for (_, card) in &good {
            for ip in &card.ips {
                self.ips.entry(*ip).or_insert_with(|| card.mac.clone());
            }
        }
        let mut out: BTreeMap<String, Vec<Card>> = BTreeMap::new();
        for (c, card) in good {
            let mut card = card.clone();
            card.ips.retain(|ip| self.ips.get(ip) == Some(&card.mac));
            if !card.ips.is_empty() || card.any_address {
                out.entry(c.node.into()).or_default().push(card);
            }
        }
        out
    }

    pub fn holder(&self, mac: &str) -> Option<&str> {
        self.macs.get(mac).map(String::as_str)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn print(n: usize) -> String {
        format!("{n:064x}")
    }

    fn definition() -> Definition {
        let member = |n: usize| Member { fingerprint: print(n), name: format!("node-{n}"), share: n as u8 };
        Definition {
            id: "7".repeat(32), name: "red".into(), cidr: "10.9.0.0/24".into(), shares: 4, mtu: MTU, vni: 7, version: 1, history: vec![],
            members: vec![member(0), member(1)], former: vec![], next_share: 2, gateway: None, dns: vec![], names: false, ipv6: None, groups: vec![], rules: vec![], exits: vec![],
        }
    }

    fn edit(d: &Definition) -> SharedEdit {
        SharedEdit { gateway: d.gateway, dns: d.dns.clone(), names: None, ipv6: None, exits: None, members: d.members.iter().map(|m| m.fingerprint.clone()).collect(), groups: d.groups.clone(), rules: d.rules.clone() }
    }

    fn change(d: &Definition, f: impl FnOnce(&mut SharedEdit)) -> Result<Definition> {
        let mut e = edit(d);
        f(&mut e);
        d.edited(e, |f| Some(format!("n{}", &f[62..])))
    }

    #[test]
    fn a_network_can_always_have_a_next_version() {
        let at = |version| Definition { version, ..definition() };
        assert!(at(VERSIONS).check().is_ok());
        for bad in [0, VERSIONS + 1, u64::MAX] {
            assert!(at(bad).check().unwrap_err().contains("history"), "{bad}");
        }
    }

    #[test]
    fn a_node_that_was_away_catches_up_and_two_changes_at_once_are_seen() {
        let one = definition();
        let two = change(&one, |e| e.dns = vec!["10.9.0.2".parse().unwrap()]).unwrap();
        let three = change(&two, |e| e.dns = vec![]).unwrap();
        assert_eq!((two.version, three.version), (2, 3));
        assert_eq!(compare(&one, &one.clone()), Order::Same);
        assert_eq!((compare(&one, &three), compare(&three, &one)), (Order::Behind, Order::Ahead));
        // What it says is as at first, but it is not the same version.
        assert_eq!(compare(&one, &Definition { version: 3, ..one.clone() }), Order::Conflict);

        let other = change(&one, |e| e.gateway = Some("10.9.0.1".parse().unwrap())).unwrap();
        assert_eq!((compare(&three, &other), compare(&other, &three)), (Order::Conflict, Order::Conflict));
        let end = other.settled(&three);
        assert_eq!((end.gateway, end.version), (other.gateway, 4));
        assert_eq!((compare(&three, &end), compare(&other, &end), compare(&one, &end)), (Order::Behind, Order::Behind, Order::Behind));

        let mut last = one.clone();
        for _ in 0..HISTORY + 20 {
            last = change(&last, |_| ()).unwrap();
        }
        assert_eq!(last.history.len(), HISTORY);
        assert_eq!(compare(&one, &last), Order::Conflict, "too far behind to know");
    }

    /// Nodes compare their versions by it, also those that are not updated yet: a new field that is
    /// empty is left out (`skip_serializing_if`), or every network would seem to be changed.
    #[test]
    fn the_hash_of_what_there_is_today_never_changes() {
        assert_eq!(definition().hash(), "b388e9ff9fe767fb16603cc3adb26a1d");
        let named = change(&definition(), |e| e.names = Some(true)).unwrap();
        assert_eq!((named.needs().collect::<Vec<_>>(), definition().needs().count()), (vec!["names"], 0));
        let without = Definition { names: false, ..named.clone() };
        assert_ne!(named.hash(), without.hash());
        let with = |ip: &str| change(&named, |e| e.dns = vec![ip.parse().unwrap()]);
        assert!(with("10.9.0.7").unwrap_err().contains("cannot reach 10.9.0.7") && with("192.0.2.53").is_ok());
    }

    #[test]
    fn what_leaves_is_only_said_when_there_are_rules_for_it() {
        let grouped = change(&definition(), |e| e.groups = vec![Group { name: "web".into(), macs: ["52:54:00:00:00:01".into()].into() }]).unwrap();
        assert!(!serde_json::to_string(&grouped).unwrap().contains("exits"));
        let with = |to: serde_json::Value, services: &[&str]| {
            let r = serde_json::from_value(serde_json::json!({ "name": "x", "from": "web", "to": to, "services": services })).unwrap();
            change(&grouped, |e| e.exits = Some(vec![r]))
        };
        let g = |kind: &str, v: &str| serde_json::json!({ kind: v });
        let one = with(g("cidr", "192.0.2.0/24"), &["tcp/443"]).unwrap();
        assert_eq!(one.needs().collect::<Vec<_>>(), [EXITS]);
        assert!(EXITS.len() <= 32, "or the other nodes would not keep it");
        // Whoever does not know of them does not take them away.
        assert_eq!(change(&one, |e| e.dns = vec!["192.0.2.53".parse().unwrap()]).unwrap().exits, one.exits);
        assert!(change(&one, |e| e.exits = Some(vec![])).unwrap().needs().next().is_none());
        for (to, s) in [(g("group", "web"), &["icmp"][..]), (g("cidr6", "2001:db8::/32"), &["tcp/1-65535"]), (g("cidr6", "::/0"), &["icmp"]), (g("cidr6", "2001:db8::1"), &["icmp"]), ("anywhere".into(), &["udp/53"]), ("nowhere".into(), &[])] {
            with(to.clone(), s).unwrap_or_else(|e| panic!("{to}: {e}"));
        }
        for (to, s) in [(g("group", "no"), &["icmp"][..]), (g("cidr", "192.0.2.1/24"), &["icmp"]), (g("cidr6", "2001:db8::1/32"), &["icmp"]), (g("cidr6", "2001:DB8::/32"), &["icmp"]), ("anywhere".into(), &[]), ("nowhere".into(), &["icmp"]), ("anywhere".into(), &["gre"])] {
            assert!(with(to.clone(), s).is_err(), "{to} {s:?}");
        }
    }

    #[test]
    fn each_card_has_one_ipv6_address_and_the_block_does_not_change_under_it() {
        let plain = definition();
        let with = |d: &Definition, six: &str| change(d, |e| e.ipv6 = Some(six.into()));
        let own = with(&plain, "auto").unwrap();
        assert_eq!(own.ipv6.as_deref(), Some("fd77:7777:7777:7777::/64"));
        assert_eq!(own.needs().collect::<Vec<_>>(), ["ipv6"]);
        assert_eq!(own.address6("52:54:00:00:00:01").unwrap().to_string(), "fd77:7777:7777:7777:5054:ff:fe00:1");
        assert_eq!(plain.address6("52:54:00:00:00:01"), None);
        // Other changes leave it, and the same block again is no change.
        assert_eq!(change(&own, |_| ()).unwrap().ipv6, own.ipv6);
        assert!(with(&own, "auto").is_ok() && with(&own, "2001:db8:1::/64").unwrap_err().contains("Turn IPv6 off first"));
        let off = with(&own, "").unwrap();
        assert!(off.ipv6.is_none() && !serde_json::to_string(&off).unwrap().contains("ipv6"));
        assert_eq!(with(&off, "2001:DB8:1:0::/64").unwrap().ipv6.as_deref(), Some("2001:db8:1::/64"));
        for bad in ["2001:db8::/48", "2001:db8::1/64", "fe80::/64", "ff02::/64", "::/64", "10.0.0.0/64", "x"] {
            assert!(with(&plain, bad).is_err(), "{bad}");
        }
        assert!(with(&Definition { mtu: 1200, ..plain }, "auto").unwrap_err().contains("1280"));
    }

    #[test]
    fn no_part_of_the_range_is_ever_given_twice() {
        let d = definition();
        let three = change(&d, |e| e.members.push(print(2))).unwrap();
        assert_eq!(three.member(&print(2)).unwrap().share, 2);
        let without = change(&three, |e| e.members.retain(|m| *m != print(1))).unwrap();
        let four = change(&without, |e| e.members.push(print(3))).unwrap();
        assert_eq!(four.member(&print(3)).unwrap().share, 3);
        assert!(change(&four, |e| e.members.push(print(4))).unwrap_err().contains("4 nodes"));
        let back = change(&four, |e| e.members.push(print(1))).unwrap();
        assert_eq!(back.member(&print(1)).unwrap().share, 1, "it finds its part as it left it");

        // Each side put a different node in, with the same part.
        let (a, b) = (change(&d, |e| e.members.push(print(5))).unwrap(), change(&d, |e| e.members.push(print(6))).unwrap());
        let end = a.settled(&b);
        end.check().unwrap();
        let end = change(&end, |e| e.members.push(print(6))).unwrap();
        assert_ne!(end.member(&print(5)).unwrap().share, end.member(&print(6)).unwrap().share);

        // The parts do not touch, and neither the router nor the giver nor the ends are given.
        let d = Definition { gateway: Some("10.9.0.1".parse().unwrap()), ..d };
        let mut all = BTreeSet::new();
        for share in 0..4 {
            while let Some(ip) = d.free(share, |ip| all.contains(&ip)) {
                assert_eq!(d.share_of(ip), Some(share));
                all.insert(ip);
            }
        }
        assert_eq!(all.len(), 256 - 4);
        for ip in ["10.9.0.0", "10.9.0.1", "10.9.0.254", "10.9.0.255"] {
            assert!(!all.contains(&ip.parse().unwrap()));
        }
        assert_eq!(d.share_of("10.8.255.255".parse().unwrap()), None);
        assert_eq!(d.share_of("10.10.0.0".parse().unwrap()), None);
    }

    #[test]
    fn what_makes_no_sense_is_refused() {
        let good = definition();
        good.check().unwrap();
        let bad = |f: &dyn Fn(&mut Definition)| {
            let mut d = good.clone();
            f(&mut d);
            assert!(d.check().is_err(), "{d:?}");
        };
        for cidr in ["10.9.0.1/24", "10.9.0.0/29", "10.9.0.0/07", "10.9.0.0", "0.0.0.0/8", "127.0.0.0/8", "224.0.0.0/8", "x/24", "10.9.0.0/33"] {
            bad(&|d| d.cidr = cidr.into());
        }
        for name in ["", "Red", "a-name-too-long", "a.b", "1a", "a b"] {
            bad(&|d| d.name = name.into());
        }
        bad(&|d| d.shares = 0);
        bad(&|d| d.shares = 5);
        bad(&|d| (d.cidr, d.shares) = ("10.9.0.0/28".into(), 8));
        bad(&|d| d.members[1].share = 0);
        bad(&|d| d.members[1].share = 2);
        bad(&|d| d.members[1].fingerprint = print(0));
        bad(&|d| d.members.clear());
        bad(&|d| d.gateway = d.giver());
        bad(&|d| d.history = vec!["x".into()]);
        bad(&|d| d.groups = vec![Group { name: "g".into(), macs: ["52:54:00:00:00:0G".into()].into() }]);
        let rule = |to: &str, from: Source, service: &str| NetworkRule { name: "r".into(), from, to: to.into(), services: vec![service.into()] };
        let with = |r: NetworkRule| Definition { groups: vec![Group { name: "g".into(), macs: ["52:54:00:00:00:01".into()].into() }], rules: vec![r], ..good.clone() };
        for s in ["icmp", "tcp/1", "udp/5-6"] {
            with(rule("g", Source::Group("g".into()), s)).check().unwrap();
        }
        for s in ["", "tcp", "tcp/0", "tcp/6-5", "tcp/70000", "tcp/+1", "sctp/1", "icmp/1"] {
            assert!(with(rule("g", Source::Cidr("0.0.0.0/0".into()), s)).check().is_err(), "{s}");
        }
        assert!(with(rule("h", Source::Group("g".into()), "icmp")).check().is_err());
        assert!(with(rule("g", Source::Cidr("10.0.0.1/8".into()), "icmp")).check().is_err());
        assert!(is_mac("52:54:00:00:00:01") && !is_mac("53:54:00:00:00:01") && !is_mac("52:54:00:00:00:1") && !is_mac("52:54:00:00:00:0A"));
    }

    fn card(mac: u8, ip: u8, to: Option<&str>) -> Card {
        Card { mac: format!("52:54:00:00:00:{mac:02x}"), ips: vec![[10, 9, 0, ip].into()], any_address: false, name: "m".into(), moving_to: to.map(Into::into), epoch: None }
    }

    #[test]
    fn nobody_takes_the_traffic_of_a_machine_by_saying_that_it_is_theirs() {
        let mut h = Holders::default();
        let mut who = |a: (bool, &[Card]), b: (bool, &[Card])| -> Vec<&'static str> {
            let out = h.settle(&[Claim { node: "a", heard: a.0, cards: a.1 }, Claim { node: "b", heard: b.0, cards: b.1 }]);
            ["a", "b"].into_iter().filter(|n| out.contains_key(*n)).collect()
        };
        let (mine, going, other) = ([card(1, 1, None)], [card(1, 1, Some("b"))], [card(2, 1, None)]);
        assert_eq!(who((true, &[]), (true, &mine)), ["b"]);
        assert_eq!(who((true, &mine), (true, &mine)), ["b"], "even if the other one comes first");
        assert_eq!(who((true, &mine), (true, &[])), ["a"], "it let go of it");
        assert_eq!(who((true, &mine), (true, &mine)), ["a"]);
        // On its way, both; then only where it arrived.
        assert_eq!(who((true, &going), (true, &mine)), ["a", "b"]);
        assert_eq!(who((true, &[]), (true, &mine)), ["b"]);
        // Its node went off and the machine was started on the other one.
        assert_eq!(who((true, &mine), (false, &mine)), ["a", "b"]);
        assert_eq!(who((true, &mine), (true, &mine)), ["a"], "it came back and no longer has it");
        // A protected one that was started again: the last start counts, whoever is heard.
        let told = |epoch| [Card { epoch: Some(epoch), ..card(1, 1, None) }];
        assert_eq!(who((true, &told(5)), (true, &[])), ["a"]);
        assert_eq!(who((true, &told(5)), (true, &told(6))), ["b"], "without waiting for the silence of the other one");
        assert_eq!(who((true, &told(5)), (true, &told(6))), ["b"], "it woke up and does not know yet");
        assert_eq!(who((true, &mine), (true, &told(9))), ["b"], "and it stays there");
        assert_eq!(who((true, &mine), (true, &[])), ["a"]);
        assert_eq!(who((true, &mine), (true, &told(9))), ["a"], "one that is not protected is never taken");
        // The address of another machine is not taken either.
        assert_eq!(who((true, &mine), (true, &other)), ["a"]);
        assert_eq!(who((true, &[]), (true, &other)), ["b"]);
    }
}
