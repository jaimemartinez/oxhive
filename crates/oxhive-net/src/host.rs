//! Reads the node and runs the steps with iproute2 and nftables.

use crate::error::{Error, Result};
use crate::cards::Facts;
use crate::crossing::Crossing;
use crate::door::{Door, Seen};
use crate::front::Served;
use crate::model::{BOND, BRIDGE, BondMode, DOOR, FRONT, GIVER, MESH, TAP, TUNNEL, VLAN, VXLAN};
use crate::plan::{ALIAS, Filter, Joined, Link, LinkKind, Mesh, NodeState, Step};
use crate::rules::{MARK, RESET, TABLE};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::net::Ipv4Addr;
use std::path::PathBuf;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Iface {
    pub mtu: u32,
    pub master: Option<String>,
    pub up: bool,
    /// Something answers at the other end of the cable.
    pub carrier: bool,
    /// A network card or a group of them, not something made by a program.
    pub physical: bool,
}

/// What is foreign to Oxhive: consulted so as not to step on it, never modified.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Env {
    pub ifaces: BTreeMap<String, Iface>,
    /// Interface → why losing it may cut off access to the node.
    pub protected: BTreeMap<String, String>,
    pub addresses: BTreeMap<Ipv4Addr, String>,
    pub ways: crate::clash::Ways,
    /// Foreign interfaces (mostly VM taps) plugged into each of our switches.
    pub members: BTreeMap<String, Vec<String>>,
    /// Interface → whatever stands on it, such as its VLANs, ours too.
    pub uppers: BTreeMap<String, Vec<String>>,
    /// Interface → the program that keeps it as its configuration says.
    pub keepers: BTreeMap<String, String>,
    /// Our taps that a program has open: a VM is using them.
    pub in_use: BTreeSet<String>,
    /// Our bonds with some card that has a link.
    pub linked: BTreeSet<String>,
    /// There is a table with our name that we did not create.
    pub foreign_table: bool,
    pub warnings: Vec<String>,
}

pub trait Host: Send + Sync {
    /// `mine`: physical interfaces we attached and those we are creating, even if they
    /// are not marked yet.
    fn read(&self, mine: &BTreeSet<String>) -> Result<(NodeState, Env)>;
    /// Runs in order and stops at the first failure.
    fn run(&self, steps: &[Step]) -> Result<()>;
    /// What the cards of the node say of themselves. Those that are not there are left out.
    fn facts(&self, names: &BTreeSet<String>) -> BTreeMap<String, Facts>;
    /// Starts or stops counting who talks to whom.
    fn look(&self, _on: bool) -> Result<()> {
        Err(Error::Unsupported("Conversations can only be counted on Linux".into()))
    }
    /// What was counted, as nft writes it.
    fn looked(&self) -> Result<String> {
        self.look(false).map(|()| String::new())
    }
    /// What another firewall of the node does with what is ours and crosses it.
    fn crossing(&self, _services: &[Served]) -> Option<Crossing> {
        None
    }
    /// Notes what is seen in this table, or stops doing it.
    fn see(&self, _table: Option<&str>) -> Result<()> {
        Err(Error::Unsupported("What is seen can only be noted on Linux".into()))
    }
    /// The table is still there.
    fn sees(&self) -> bool {
        false
    }
    fn seen(&self) -> Result<String> {
        self.see(None).map(|()| String::new())
    }
    /// The connections that the node remembers and are open.
    fn open(&self) -> Result<Vec<crate::seen::Open>> {
        self.see(None).map(|()| vec![])
    }
    /// Lets in these devices and no other, or takes everything away. Returns what is known of them
    /// and what does not work.
    fn door(&self, _want: Option<&Door>) -> Result<(Vec<Seen>, Vec<String>)> {
        Err(Error::Unsupported("Remote access only works on Linux".into()))
    }
    /// Puts the cards of the services, who gets to them and nothing else. Returns what is not right.
    fn fronts(&self, _want: &[crate::front::Place]) -> Result<Vec<String>> {
        Ok(vec![])
    }
    /// The same as `door`, without doing anything, if it was left like this a moment ago and still looks so.
    fn door_as_left(&self, _want: &Door) -> Option<(Vec<Seen>, Vec<String>)> {
        None
    }
    /// Limits the connections of these cards and of no other. Returns what was counted until now.
    fn count(&self, _want: &BTreeMap<String, u32>) -> Result<crate::connections::Have> {
        Ok(Default::default())
    }
    /// Leaves an interface for each of these cards, joined to its bridge, and no other.
    fn outside(&self, _want: &[crate::outside::Card], _owner: u32) -> Result<crate::outside::Settled> {
        Err(Error::Unsupported("Machines can only be on a bridge of the node on Linux".into()))
    }
}

/// Raw JSON output of the programs.
#[derive(Default)]
pub struct Raw {
    /// From `links.rs`, with the names that `ip` uses.
    pub links: String,
    pub addresses: String,
    pub routes: Vec<String>,
    pub fdb: String,
    /// User that may open each tap. `ip` gives its name, which is ambiguous.
    pub owners: BTreeMap<String, u32>,
    /// `nft -j list table` and `nft list table` of those of our tables that exist.
    pub tables: Vec<(String, String)>,
    /// What WireGuard says of the interface between nodes, without its address.
    pub mesh: Option<Mesh>,
}

/// `ip -j` may print nothing when there are no results.
fn array(s: &str) -> Result<Vec<Value>> {
    if s.trim().is_empty() {
        return Ok(vec![]);
    }
    serde_json::from_str(s).map_err(|e| Error::internal(format!("unexpected iproute2 output: {e}, at {}", around(s, e.line(), e.column()))))
}

/// What there is where a text is wrong: without it nobody can tell whose fault it is.
fn around(s: &str, line: usize, column: usize) -> String {
    let b = s.lines().nth(line.saturating_sub(1)).unwrap_or_default().as_bytes();
    let at = column.min(b.len());
    let (before, after) = (&b[at.saturating_sub(120)..at], &b[at..b.len().min(at + 40)]);
    format!("`{} >>> {}`", String::from_utf8_lossy(before), String::from_utf8_lossy(after))
}

fn text(v: &Value, key: &str) -> Option<String> {
    v[key].as_str().map(str::to_string)
}

pub fn parse(raw: &Raw, mine: &BTreeSet<String>) -> Result<(NodeState, Env)> {
    let (mut state, mut env) = (NodeState::default(), Env::default());
    let links = array(&raw.links)?;
    for l in &links {
        let Some(name) = text(l, "ifname") else { continue };
        let iface = Iface {
            mtu: l["mtu"].as_u64().unwrap_or(0) as u32,
            master: text(l, "master"),
            up: flag(l, "UP"),
            carrier: flag(l, "LOWER_UP"),
            physical: l["link_type"] == "ether" && matches!(l["linkinfo"]["info_kind"].as_str(), None | Some("bond" | "team")),
        };
        if let Some(below) = text(l, "link").filter(|_| l["linkinfo"]["info_kind"] != "veth") {
            env.uppers.entry(below).or_default().push(name.clone());
        }
        let prefixed = [BRIDGE, VLAN, VXLAN, TAP, MESH, TUNNEL, GIVER, BOND, DOOR, FRONT].iter().any(|p| name.starts_with(p));
        let owned = prefixed && (mine.contains(&name) || l["ifalias"] == ALIAS);
        match owned.then(|| link_kind(l, raw.owners.get(&name))).flatten() {
            Some(kind) => {
                if matches!(kind, LinkKind::Tap { .. } | LinkKind::Cable) && iface.carrier {
                    env.in_use.insert(name.clone());
                }
                if matches!(kind, LinkKind::Bond { .. }) && iface.carrier {
                    env.linked.insert(name.clone());
                }
                let peers = BTreeSet::new();
                // A kernel that does not say it has no such thing to turn on.
                let careful = kind == LinkKind::Bridge && l["linkinfo"]["info_data"]["careful"] != false;
                state.links.insert(name, Link { kind, mtu: iface.mtu, master: iface.master, up: iface.up, isolated: l["linkinfo"]["info_slave_data"]["isolated"] == true, careful, peers });
            }
            None => {
                state.cards.insert(name.clone(), iface.up);
                env.ifaces.insert(name, iface);
            }
        }
    }
    for f in array(&raw.fdb)? {
        if f["mac"] == "00:00:00:00:00:00"
            && let Some(l) = f["ifname"].as_str().and_then(|n| state.links.get_mut(n))
            && let Some(dst) = f["dst"].as_str().and_then(|d| d.parse().ok())
        {
            l.peers.insert(dst);
        }
    }
    // Anything plugged in by others (VM taps or the like) is never detached.
    for (name, i) in &env.ifaces {
        let Some(b) = i.master.as_ref().filter(|m| state.links.contains_key(*m)) else { continue };
        if mine.contains(name) && matches!(state.links[b].kind, LinkKind::Bond { .. }) {
            let preferred = links.iter().any(|l| l["ifname"] == **b && l["linkinfo"]["info_data"]["primary"] == **name);
            state.joined.insert(name.clone(), Joined { bond: b.clone(), preferred });
        } else if mine.contains(name) {
            state.attached.insert(name.clone(), b.clone());
        } else {
            env.members.entry(b.clone()).or_default().push(name.clone());
        }
    }
    if state.links.contains_key(MESH) {
        let addresses = array(&raw.addresses)?;
        let own = addresses.iter().filter(|a| a["ifname"] == MESH).flat_map(|a| a["addr_info"].as_array().into_iter().flatten());
        let mut mesh = raw.mesh.clone().unwrap_or_default();
        mesh.address = own.filter(|i| i["scope"] == "global").find_map(|i| i["local"].as_str()?.parse().ok());
        state.mesh = Some(mesh);
    }
    protect(raw, &links, &mut env)?;
    if state.links.contains_key(MESH) {
        env.protected.remove(MESH); // its address is not for managing the node
    }
    state.filter = parse_filter(raw, &mut env)?;
    Ok((state, env))
}

fn flag(l: &Value, name: &str) -> bool {
    l["flags"].as_array().is_some_and(|f| f.iter().any(|x| x == name))
}

fn link_kind(l: &Value, owner: Option<&u32>) -> Option<LinkKind> {
    let info = &l["linkinfo"];
    let data = &info["info_data"];
    match info["info_kind"].as_str()? {
        "bridge" => Some(LinkKind::Bridge),
        "vlan" => Some(LinkKind::Vlan {
            parent: text(l, "link").unwrap_or_default(),
            id: data["id"].as_u64()?.try_into().ok()?,
        }),
        "vxlan" => Some(LinkKind::Vxlan {
            vni: data["id"].as_u64()?.try_into().ok()?,
            local: data["local"].as_str().and_then(|s| s.parse().ok()).unwrap_or(Ipv4Addr::UNSPECIFIED),
            port: data["port"].as_u64()?.try_into().ok()?,
        }),
        "bond" => match data["mode"].as_str()? {
            "active-backup" => Some(LinkKind::Bond { mode: BondMode::Backup }),
            "802.3ad" => Some(LinkKind::Bond { mode: BondMode::Lacp }),
            _ => None,
        },
        "wireguard" => Some(LinkKind::Mesh),
        "geneve" => Some(LinkKind::Tunnel {
            vni: data["id"].as_u64()?.try_into().ok()?,
            remote: data["remote6"].as_str()?.parse().ok()?,
            port: data["port"].as_u64()?.try_into().ok()?,
        }),
        "tun" if l["ifname"].as_str()?.starts_with(GIVER) => Some(LinkKind::Giver),
        "tun" => Some(LinkKind::Tap { owner: *owner? }),
        "veth" if l["ifname"].as_str()?.starts_with(TAP) => Some(LinkKind::Cable),
        "veth" if l["ifname"].as_str()?.starts_with(DOOR) => Some(LinkKind::Door),
        "veth" if l["ifname"].as_str()?.starts_with(FRONT) => Some(LinkKind::Front),
        _ => None,
    }
}

fn protect(raw: &Raw, links: &[Value], env: &mut Env) -> Result<()> {
    for a in array(&raw.addresses)? {
        let Some(name) = text(&a, "ifname").filter(|n| n != "lo") else { continue };
        for i in a["addr_info"].as_array().into_iter().flatten().filter(|i| i["scope"] == "global") {
            let Some(ip) = i["local"].as_str() else { continue };
            if let Ok(v4) = ip.parse() {
                env.addresses.insert(v4, name.clone());
            }
            env.protected.entry(name.clone()).or_insert_with(|| format!("has IP {ip}"));
        }
    }
    for r in &raw.routes {
        for r in array(r)?.iter().filter(|r| r["dst"] == "default") {
            let hops = r["nexthops"].as_array().into_iter().flatten();
            for dev in hops.chain([r]).filter_map(|h| text(h, "dev")).filter(|d| d != "lo") {
                env.protected.insert(dev, "carries the default route".into());
            }
        }
    }
    for r in &raw.routes {
        ways(&array(r)?, &mut env.ways);
    }
    // Whatever supports a protected interface (the parent of a VLAN, the ports of a
    // bond) is protected too.
    loop {
        let mut more = BTreeMap::new();
        for l in links {
            let (Some(name), lower, master) = (text(l, "ifname"), text(l, "link"), text(l, "master")) else { continue };
            if let Some(lower) = lower.filter(|x| env.protected.contains_key(&name) && !env.protected.contains_key(x)) {
                more.insert(lower, format!("supports {name}"));
            }
            if let Some(m) = master.filter(|m| env.protected.contains_key(m) && !env.protected.contains_key(&name)) {
                more.insert(name, format!("supports {m}"));
            }
        }
        if more.is_empty() {
            return Ok(());
        }
        env.protected.extend(more);
    }
}

/// Of the table that everybody uses. Remote access has one of its own, and nobody else looks at it.
fn ways(routes: &[Value], w: &mut crate::clash::Ways) {
    let ours = |dev: &str| [BRIDGE, VLAN, VXLAN, TAP, MESH, TUNNEL, GIVER, DOOR].iter().any(|p| dev.starts_with(p));
    for r in routes.iter().filter(|r| r["table"].is_null() && r["type"].as_str().is_none_or(|t| t == "unicast")) {
        let hops: Vec<_> = r["nexthops"].as_array().into_iter().flatten().chain([r]).collect();
        if r["dst"] == "default" {
            let routers = hops.iter().filter_map(|h| h["gateway"].as_str()?.parse().ok());
            w.needed.extend(routers.map(|ip| (ip, "is the router of this node".to_string())));
            continue;
        }
        let (Some(dst), Some(dev)) = (r["dst"].as_str(), hops.iter().find_map(|h| text(h, "dev"))) else { continue };
        if dev == "lo" || ours(&dev) {
            continue;
        }
        if let Ok(b) = dst.parse() {
            w.blocks.push((b, dev));
        } else if let Ok(b) = dst.parse::<crate::model::Cidr6>()
            && !b.overlaps(crate::model::Cidr6::LINK)
        {
            w.blocks6.push((b, dev));
        }
    }
}

fn parse_filter(raw: &Raw, env: &mut Env) -> Result<Option<Filter>> {
    if raw.tables.is_empty() {
        return Ok(None);
    }
    let mut f = Filter { fingerprint: String::new(), counts: BTreeMap::new(), text: RESET.into() };
    for (json, dump) in &raw.tables {
        let v: Value = serde_json::from_str(json).map_err(|e| Error::internal(format!("unexpected nft output: {e}")))?;
        for o in v["nftables"].as_array().into_iter().flatten() {
            if let Some(name) = o["chain"]["name"].as_str() {
                match name.strip_prefix(MARK) {
                    Some(m) => f.fingerprint = m.into(),
                    None => {
                        let family = o["chain"]["family"].as_str().unwrap_or_default();
                        f.counts.entry(format!("{family}/{name}")).or_default();
                    }
                }
            }
            if let (Some(family), Some(chain)) = (o["rule"]["family"].as_str(), o["rule"]["chain"].as_str()) {
                *f.counts.entry(format!("{family}/{chain}")).or_default() += 1;
            }
        }
        f.text.push_str(&crate::guard::plain(dump));
    }
    if f.fingerprint.is_empty() {
        env.foreign_table = true;
        env.warnings.push(format!("There is an nftables table {TABLE} that Oxhive did not create"));
        return Ok(None);
    }
    Ok(Some(f))
}

impl Host for Box<dyn Host> {
    fn crossing(&self, services: &[Served]) -> Option<Crossing> {
        (**self).crossing(services)
    }
    fn read(&self, mine: &BTreeSet<String>) -> Result<(NodeState, Env)> {
        (**self).read(mine)
    }
    fn run(&self, steps: &[Step]) -> Result<()> {
        (**self).run(steps)
    }
    fn facts(&self, names: &BTreeSet<String>) -> BTreeMap<String, Facts> {
        (**self).facts(names)
    }
    fn look(&self, on: bool) -> Result<()> {
        (**self).look(on)
    }
    fn looked(&self) -> Result<String> {
        (**self).looked()
    }
    fn see(&self, table: Option<&str>) -> Result<()> {
        (**self).see(table)
    }
    fn sees(&self) -> bool {
        (**self).sees()
    }
    fn seen(&self) -> Result<String> {
        (**self).seen()
    }
    fn open(&self) -> Result<Vec<crate::seen::Open>> {
        (**self).open()
    }
    fn door(&self, want: Option<&Door>) -> Result<(Vec<Seen>, Vec<String>)> {
        (**self).door(want)
    }
    fn fronts(&self, want: &[crate::front::Place]) -> Result<Vec<String>> {
        (**self).fronts(want)
    }
    fn door_as_left(&self, want: &Door) -> Option<(Vec<Seen>, Vec<String>)> {
        (**self).door_as_left(want)
    }
    fn count(&self, want: &BTreeMap<String, u32>) -> Result<crate::connections::Have> {
        (**self).count(want)
    }
    fn outside(&self, want: &[crate::outside::Card], owner: u32) -> Result<crate::outside::Settled> {
        (**self).outside(want, owner)
    }
}

/// A node that only exists in memory, with three network cards, to try everything without
/// touching a network. The first card is the one the node is managed through.
pub struct Simulated(pub std::sync::Mutex<(NodeState, Env)>);

impl Default for Simulated {
    fn default() -> Self {
        let mut env = Env::default();
        for name in ["eno1", "eno2", "eno3"] {
            env.ifaces.insert(name.into(), Iface { mtu: 1500, master: None, up: true, carrier: true, physical: true });
        }
        env.addresses.insert(Ipv4Addr::new(192, 0, 2, 11), "eno1".into());
        env.protected.insert("eno1".into(), "carries the default route".into());
        env.warnings.push("This node is simulated: nothing is really connected".into());
        Self(std::sync::Mutex::new((NodeState::default(), env)))
    }
}

impl Host for Simulated {
    fn read(&self, _: &BTreeSet<String>) -> Result<(NodeState, Env)> {
        let (state, mut env) = self.0.lock().unwrap_or_else(|e| e.into_inner()).clone();
        for (card, j) in &state.joined {
            if let Some(i) = env.ifaces.get_mut(card) {
                i.master = Some(j.bond.clone());
                env.linked.extend(i.carrier.then(|| j.bond.clone()));
            }
        }
        Ok((state, env))
    }
    fn run(&self, steps: &[Step]) -> Result<()> {
        let mut s = self.0.lock().unwrap_or_else(|e| e.into_inner());
        steps.iter().for_each(|x| x.apply_to(&mut s.0));
        Ok(())
    }
    fn facts(&self, names: &BTreeSet<String>) -> BTreeMap<String, Facts> {
        names.iter().map(|n| (n.clone(), Facts { speed: Some(1000), full_duplex: Some(true), ..Facts::default() })).collect()
    }
    fn look(&self, _: bool) -> Result<()> {
        Ok(())
    }
    fn looked(&self) -> Result<String> {
        Ok(r#"{"nftables":[]}"#.into())
    }
    fn see(&self, _: Option<&str>) -> Result<()> {
        Ok(())
    }
    fn sees(&self) -> bool {
        true
    }
    fn seen(&self) -> Result<String> {
        self.looked()
    }
    fn open(&self) -> Result<Vec<crate::seen::Open>> {
        Ok(vec![])
    }
    fn door(&self, want: Option<&Door>) -> Result<(Vec<Seen>, Vec<String>)> {
        let seen = |d: &crate::door::Entry| Seen { key: d.key, address: Some(d.address), from: None, last: None, received: 0, sent: 0 };
        Ok((want.into_iter().flat_map(|w| &w.devices).map(seen).collect(), vec![]))
    }
    /// Its bridges are the interfaces that are not cards and are called `br` something.
    fn outside(&self, want: &[crate::outside::Card], _: u32) -> Result<crate::outside::Settled> {
        let mut s = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let env = &mut s.1;
        let (names, open): (Vec<_>, _) = (want.iter().map(|c| c.tap()).collect(), env.in_use.clone());
        env.ifaces.retain(|n, _| !n.starts_with(crate::model::OUTSIDE) || names.contains(n) || open.contains(n));
        let left = env.ifaces.keys().filter(|n| n.starts_with(crate::model::OUTSIDE) && !names.contains(n)).count();
        let done = want.iter().map(|c| {
            let mtu = env.ifaces.get(&c.bridge).filter(|i| !i.physical && c.bridge.starts_with("br")).map(|i| i.mtu).ok_or(crate::outside::MISSING)?;
            env.ifaces.insert(c.tap(), Iface { mtu, master: Some(c.bridge.clone()), up: true, carrier: false, physical: false });
            Ok(mtu)
        }).collect();
        Ok((done, left))
    }
}

/// The real node.
pub struct SystemHost {
    /// File with the private key of the node; only read when it has to go to the kernel.
    pub key: PathBuf,
    /// The last time that the firewalls were read.
    pub crossed: std::sync::Mutex<Option<crate::crossing::Known>>,
    #[cfg(target_os = "linux")]
    left: std::sync::Mutex<Option<crate::door::linux::Left>>,
}

impl SystemHost {
    pub fn new(key: PathBuf) -> Self {
        Self {
            key,
            crossed: Default::default(),
            #[cfg(target_os = "linux")]
            left: Default::default(),
        }
    }
}

#[cfg(not(target_os = "linux"))]
impl Host for SystemHost {
    fn read(&self, _: &BTreeSet<String>) -> Result<(NodeState, Env)> {
        Err(unsupported())
    }
    fn run(&self, _: &[Step]) -> Result<()> {
        Err(unsupported())
    }
    fn facts(&self, _: &BTreeSet<String>) -> BTreeMap<String, Facts> {
        BTreeMap::new()
    }
}

#[cfg(not(target_os = "linux"))]
fn unsupported() -> Error {
    Error::Unsupported(
        "Reading or changing the node's network only works on Linux. On this system you can use validate, explain and simulate."
            .into(),
    )
}

#[cfg(target_os = "linux")]
pub(crate) mod linux {
    use super::*;
    use crate::plan::Tool;
    use crate::wg;
    use std::io::{Read, Write};
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    const TIMEOUT: Duration = Duration::from_secs(20);
    /// Whoever holds the table of what is seen.
    static HOLDER: std::sync::Mutex<Option<std::process::Child>> = std::sync::Mutex::new(None);

    /// No shell, fixed environment and a time limit.
    pub(crate) fn exec(program: &str, args: &[&str], input: &str) -> Result<String> {
        let fail = |m: String| Error::internal(format!("{program}: {m}"));
        let mut child = Command::new(program)
            .args(args)
            .env_clear()
            .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
            .env("LC_ALL", "C")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| fail(format!("could not run ({e}). Are iproute2 and nftables installed?")))?;
        let reader = |r: Option<Box<dyn Read + Send>>| {
            std::thread::spawn(move || {
                let mut s = Vec::new();
                r.map(|mut r| r.read_to_end(&mut s));
                String::from_utf8_lossy(&s).into_owned()
            })
        };
        let out = reader(child.stdout.take().map(|r| Box::new(r) as _));
        let err = reader(child.stderr.take().map(|r| Box::new(r) as _));
        let (stdin, input) = (child.stdin.take(), input.to_string());
        std::thread::spawn(move || stdin.map(|mut s| s.write_all(input.as_bytes())));
        let start = Instant::now();
        let status = loop {
            if let Some(s) = child.try_wait()? {
                break s;
            }
            if start.elapsed() > TIMEOUT {
                let _ = child.kill();
                let _ = child.wait();
                return Err(fail("did not finish in time".into()));
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        let (out, err) = (out.join().unwrap_or_default(), err.join().unwrap_or_default());
        if status.success() { Ok(out) } else { Err(fail(err.trim().to_string())) }
    }

    fn our_tables() -> Result<Vec<(String, String)>> {
        let mut out = vec![];
        let all: Value = serde_json::from_str(&exec("nft", &["-j", "list", "tables"], "")?)?;
        for t in all["nftables"].as_array().into_iter().flatten().map(|o| &o["table"]) {
            if let (Some(family @ ("bridge" | "inet")), Some(TABLE)) = (t["family"].as_str(), t["name"].as_str()) {
                let args = ["-j", "list", "table", family, TABLE];
                out.push((exec("nft", &args, "")?, exec("nft", &args[1..], "")?));
            }
        }
        Ok(out)
    }

    /// Only the filter, and whether there is one with its name that is not ours.
    pub(crate) fn filter() -> Result<(Option<Filter>, bool)> {
        let mut env = Env::default();
        let f = parse_filter(&Raw { tables: our_tables()?, ..Raw::default() }, &mut env)?;
        Ok((f, env.foreign_table))
    }

    /// Without it, the node does not take an address, nor a way out, from whoever offers them on a
    /// cable that is only for the machines.
    pub(crate) fn ipv6(iface: &str, on: bool) -> Result<()> {
        match std::fs::write(format!("/proc/sys/net/ipv6/conf/{iface}/disable_ipv6"), if on { "0\n" } else { "1\n" }) {
            // This kernel has none.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            r => r.map_err(|e| Error::internal(format!("{iface}: could not keep the node without addresses there: {e}"))),
        }
    }

    impl Host for SystemHost {
        fn read(&self, mine: &BTreeSet<String>) -> Result<(NodeState, Env)> {
            let mut raw = Raw {
                links: crate::links::read()?.to_string(),
                addresses: exec("ip", &["-j", "addr", "show"], "")?,
                fdb: exec("bridge", &["-j", "fdb", "show"], "")?,
                ..Raw::default()
            };
            for family in ["-4", "-6"] {
                // Without IPv6 in the kernel the second query fails and there is nothing to protect.
                match exec("ip", &["-j", family, "route", "show", "table", "all"], "") {
                    Ok(r) => raw.routes.push(r),
                    Err(e) if family == "-4" => return Err(e),
                    Err(_) => {}
                }
            }
            raw.tables = our_tables()?;
            for l in array(&raw.links)? {
                let Some(name) = text(&l, "ifname").filter(|n| n.starts_with(TAP)) else { continue };
                let owner = std::fs::read_to_string(format!("/sys/class/net/{name}/owner"));
                if let Some(uid) = owner.ok().and_then(|o| o.trim().parse().ok()) {
                    raw.owners.insert(name, uid);
                }
            }
            if array(&raw.links)?.iter().any(|l| l["ifname"] == MESH && l["linkinfo"]["info_kind"] == "wireguard") {
                raw.mesh = Some(wg::read(MESH)?);
            }
            let (state, mut env) = parse(&raw, mine)?;
            let numbers = array(&raw.links)?.iter().filter_map(|l| Some((text(l, "ifname")?, l["ifindex"].as_u64()?))).collect();
            for f in ["/etc/resolv.conf", "/run/systemd/resolve/resolv.conf"] {
                let asked = crate::clash::servers(&std::fs::read_to_string(f).unwrap_or_default());
                for ip in asked {
                    env.ways.needed.entry(ip).or_insert_with(|| "this node asks for names".into());
                }
            }
            env.keepers = crate::cards::keepers(std::path::Path::new("/"), &numbers);
            Ok((state, env))
        }

        fn crossing(&self, services: &[Served]) -> Option<Crossing> {
            crate::crossing::now(&self.crossed, services)
        }

        fn run(&self, steps: &[Step]) -> Result<()> {
            let mut batches: Vec<(Tool, String)> = Vec::new();
            let flush = |batches: &mut Vec<(Tool, String)>| -> Result<()> {
                for (tool, input) in batches.drain(..) {
                    match tool {
                        Tool::Ip => exec("ip", &["-batch", "-"], &input)?,
                        Tool::Bridge => exec("bridge", &["-batch", "-"], &input)?,
                        Tool::Nft => crate::guard::load(&input).map(|()| String::new())?,
                        Tool::WireGuard | Tool::Kernel => String::new(),
                    };
                }
                Ok(())
            };
            for step in steps {
                let (tool, input) = step.command();
                match step {
                    Step::Turn { iface, on } => {
                        flush(&mut batches)?;
                        ipv6(iface, !on)?;
                    }
                    Step::Leave { iface } => {
                        flush(&mut batches)?;
                        ipv6(iface, false)?;
                    }
                    Step::Prefer { bond, card } => {
                        flush(&mut batches)?;
                        std::fs::write(format!("/sys/class/net/{bond}/bonding/primary"), format!("{}\n", card.as_deref().unwrap_or("")))
                            .map_err(|e| Error::internal(format!("{bond}: could not choose the preferred card: {e}")))?;
                        continue;
                    }
                    _ => {}
                }
                if tool == Tool::WireGuard {
                    flush(&mut batches)?;
                    match step {
                        Step::MeshKey { key, port } => {
                            let (private, public) = crate::engine::read_key(&self.key)?;
                            if public != *key {
                                return Err(Error::internal("The key of this node is not the one that was asked for"));
                            }
                            wg::set_key(MESH, &private, *port)?;
                        }
                        Step::MeshPeer { key, endpoint } => wg::set_peer(MESH, key, *endpoint)?,
                        Step::MeshForget { key } => wg::remove_peer(MESH, key)?,
                        _ => {}
                    }
                    continue;
                }
                match batches.last_mut() {
                    // Each nft load is its own transaction.
                    Some((t, text)) if *t == tool && tool != Tool::Nft => text.push_str(&input),
                    _ => batches.push((tool, input)),
                }
                if let Step::Create { name, kind: LinkKind::Bond { .. } } = step {
                    flush(&mut batches)?;
                    ipv6(name, false)?;
                }
            }
            flush(&mut batches)
        }

        fn facts(&self, names: &BTreeSet<String>) -> BTreeMap<String, Facts> {
            crate::cards::read(std::path::Path::new("/sys/class/net"), names)
        }

        fn look(&self, on: bool) -> Result<()> {
            exec("nft", &["-f", "-"], &crate::talks::table(on)).map(drop)
        }

        fn looked(&self) -> Result<String> {
            exec("nft", &["-j", "-p", "list", "table", "bridge", crate::talks::TABLE], "")
        }

        /// A program that waits holds the table: when it ends, whoever ends it, the kernel deletes it.
        fn see(&self, table: Option<&str>) -> Result<()> {
            let mut held = HOLDER.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(mut c) = held.take() {
                let _ = c.kill();
                let _ = c.wait();
            }
            let Some(table) = table else { return Ok(()) };
            let mut c = Command::new("nft").arg("-i").stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
            let sent = c.stdin.as_mut().map(|p| std::io::Write::write_all(p, table.as_bytes()).and_then(|()| std::io::Write::flush(p)));
            *held = Some(c);
            drop(held);
            let last = table.lines().last().unwrap_or_default().split("goto ").nth(1).unwrap_or_default().to_string();
            let ready = || self.seen().is_ok_and(|t| t.split_whitespace().collect::<String>().contains(&format!("\"goto\":{{\"target\":\"{last}\"}}")));
            for _ in 0..100 {
                if ready() {
                    return Ok(());
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            self.see(None)?;
            Err(Error::internal(match sent {
                Some(Err(e)) => format!("nft did not take the table: {e}"),
                _ => "nftables or the kernel does not take a table that belongs to a program. It needs nftables 1.0.9 and Linux 5.12".into(),
            }))
        }

        fn sees(&self) -> bool {
            HOLDER.lock().unwrap_or_else(|e| e.into_inner()).as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None)))
        }

        fn seen(&self) -> Result<String> {
            exec("nft", &["-j", "-p", "list", "table", "bridge", crate::seen::TABLE], "")
        }

        fn open(&self) -> Result<Vec<crate::seen::Open>> {
            crate::open::read()
        }

        fn door(&self, want: Option<&Door>) -> Result<(Vec<Seen>, Vec<String>)> {
            // Forgotten first: if it is only half done, it is not as it was left.
            *self.left.lock().unwrap() = None;
            let (devices, problems) = crate::door::linux::settle(want, &self.key.with_file_name(crate::door::KEY))?;
            *self.left.lock().unwrap() = want.map(|w| crate::door::linux::Left::now(w, &problems));
            Ok((devices, problems))
        }

        fn fronts(&self, want: &[crate::front::Place]) -> Result<Vec<String>> {
            crate::front::linux::settle(want)
        }

        fn door_as_left(&self, want: &Door) -> Option<(Vec<Seen>, Vec<String>)> {
            self.left.lock().unwrap().as_ref()?.still(want)
        }

        fn count(&self, want: &BTreeMap<String, u32>) -> Result<crate::connections::Have> {
            crate::connections::settle(want)
        }

        fn outside(&self, want: &[crate::outside::Card], owner: u32) -> Result<crate::outside::Settled> {
            crate::outside::linux::settle(want, owner)
        }
    }
}
