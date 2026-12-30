//! Remote access: the devices of people get into the networks through WireGuard, each one only to
//! the machines that it was given.
//!
//! The cable to each network is part of the declaration, and changes like the rest of it. Who gets
//! in is not: it is applied at once, also while a change of the networks waits to be confirmed,
//! because taking an access away cannot wait for anything.
//!
//! Nothing here routes for the node. What comes from the devices, and from the cables, looks only at
//! a table of routes of its own that has nothing but the networks that are open; and whatever they
//! say to the node itself is dropped.

use crate::engine::{Engine, read_json, write_atomic};
use crate::error::{Error, Result};
use crate::host::Host;
use crate::manage::OURS;
use crate::model::{Cidr, DOOR_FAR, Desired, Key, MESH_PORT, Mac, PROBE_PORT, TUNNEL_PORT, VXLAN_PORT};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::net::{IpAddr, Ipv4Addr};
use std::path::PathBuf;

/// The encrypted interface of the devices.
pub const LINK: &str = "oxw-door";
pub const TABLE: &str = "oxhive_door";
/// File of its private key, beside that of the networks between nodes.
pub const KEY: &str = "door.key";
/// Of the routes, of their rules and of the connections that are followed.
const NUMBER: u16 = 14793;
const MOST: usize = 4096;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Device {
    pub key: Key,
    /// Inside the encrypted interface, where it is the only one that may use it.
    pub address: Ipv4Addr,
    pub machines: BTreeSet<u32>,
}

/// Everything that is let in: whoever is missing is out.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Open {
    pub on: bool,
    /// UDP.
    pub port: u16,
    pub range: Cidr,
    pub devices: Vec<Device>,
}

impl Open {
    fn check(&self) -> Result<()> {
        let mut e = Vec::new();
        if self.port < 1024 || [MESH_PORT, TUNNEL_PORT, PROBE_PORT, VXLAN_PORT].contains(&self.port) {
            e.push(format!("Remote access cannot use UDP port {}: choose another one from 1024 on", self.port));
        }
        let size = self.range.mask().count_ones();
        if !(16..=28).contains(&size) || !self.range.base().is_private() {
            e.push(format!("{} is not usable for the devices: it has to be a private block between /16 and /28", self.range));
        }
        if self.devices.len() > MOST {
            e.push(format!("There cannot be more than {MOST} devices"));
        }
        let (mut keys, mut addresses) = (BTreeSet::new(), BTreeSet::new());
        for d in &self.devices {
            if !keys.insert(d.key) || d.key.0 == [0; 32] {
                e.push("Two devices have the same key, or one has none".into());
            }
            if !addresses.insert(d.address) || !self.range.is_host(d.address) {
                e.push(format!("{} is not an address for one device of {}", d.address, self.range));
            }
        }
        if e.is_empty() { Ok(()) } else { Err(Error::Invalid(e)) }
    }
}

/// An open network.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Place {
    pub network: String,
    /// The one that its machines see.
    pub address: Ipv4Addr,
    pub cidrs: Vec<Cidr>,
    #[serde(skip)]
    pub mac: Mac,
    #[serde(skip)]
    pub link: String,
    #[serde(skip)]
    pub mtu: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub key: Key,
    pub address: Ipv4Addr,
    pub reaches: BTreeSet<Ipv4Addr>,
}

/// What has to be on the node.
#[derive(Clone, Debug, PartialEq)]
pub struct Door {
    pub port: u16,
    pub range: Cidr,
    pub places: Vec<Place>,
    pub devices: Vec<Entry>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Seen {
    pub key: Key,
    #[serde(skip)]
    pub address: Option<Ipv4Addr>,
    /// From where it calls.
    pub from: Option<IpAddr>,
    /// Seconds since 1970 at which it last proved its key. It does so every two minutes while it is
    /// used. Nothing if it never did since the node started.
    pub last: Option<u64>,
    pub received: u64,
    pub sent: u64,
}

/// The end that the node has of a cable to one of its switches.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Cable {
    pub link: String,
    /// The end in the switch.
    pub other: String,
    pub mac: Mac,
    pub mtu: u32,
    pub addresses: Vec<Ipv4Addr>,
    pub cidrs: Vec<Cidr>,
}

/// A card of a machine in an open network.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Reach {
    pub vm: u32,
    pub network: String,
    pub ips: Vec<Ipv4Addr>,
    /// Why no device can reach it.
    pub problem: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Status {
    pub on: bool,
    pub key: Key,
    pub port: u16,
    pub range: Option<Cidr>,
    pub places: Vec<Place>,
    pub cards: Vec<Reach>,
    /// Those that the kernel lets in now.
    pub devices: Vec<Seen>,
    pub problems: Vec<String>,
}

fn places(d: &Desired, node: &str) -> Vec<Place> {
    let open = d.networks.iter().filter(|n| n.nodes().contains(&node)).filter_map(|n| Some((n, n.door()?)));
    open.map(|(n, (mac, address))| Place { network: n.name.clone(), address, cidrs: n.cidrs.clone(), mac, link: n.door_far(), mtu: d.mtu(n) }).collect()
}

fn reaches(d: &Desired, places: &[Place]) -> Vec<Reach> {
    let ours = d.ports.iter().filter(|p| places.iter().any(|x| x.network == p.network));
    ours.filter_map(|p| {
        let vm = p.vm.strip_prefix(OURS)?.parse().ok()?;
        // Its address is only surely of this machine if the filter ties it to its card.
        let problem = if p.any_address {
            Some("It may use any address in this network, so it is not known which one is its own".into())
        } else if p.ips.is_empty() {
            Some("Its address in this network is not known: write it in its card".into())
        } else {
            None
        };
        Some(Reach { vm, network: p.network.clone(), ips: if problem.is_some() { vec![] } else { p.ips.clone() }, problem })
    })
    .collect()
}

pub fn build(open: &Open, d: &Desired, node: &str) -> Door {
    let places = places(d, node);
    let mut of: BTreeMap<u32, BTreeSet<Ipv4Addr>> = BTreeMap::new();
    for r in reaches(d, &places) {
        of.entry(r.vm).or_default().extend(r.ips);
    }
    let entry = |x: &Device| Entry { key: x.key, address: x.address, reaches: x.machines.iter().filter_map(|m| of.get(m)).flatten().copied().collect() };
    Door { port: open.port, range: open.range, devices: open.devices.iter().map(entry).collect(), places }
}

impl Door {
    /// The whole table, in one go: there is no moment without it.
    ///
    /// Each packet of a connection is looked at, not only the first one, so an access that is taken
    /// away also cuts what is open. The connections are followed apart from those of the node.
    ///
    /// When a packet does not fit, the node says so to whoever sent it, and would do it by its own
    /// routes, which lead somewhere else: the mark sends it back where it came from.
    pub fn rules(&self) -> String {
        let all: Vec<_> = self.devices.iter().flat_map(|d| d.reaches.iter().map(move |ip| format!("{} . {ip}", d.address))).collect();
        let elements = if all.is_empty() { String::new() } else { format!("  elements = {{ {} }}\n", all.join(", ")) };
        let mut t = format!("add table inet {TABLE}\ndelete table inet {TABLE}\ntable inet {TABLE} {{\n set reach {{\n  type ipv4_addr . ipv4_addr\n{elements} }}\n");
        let _ = write!(
            t,
            " chain before {{
  type filter hook prerouting priority -300; policy accept;
  iifname \"{LINK}\" ct zone set {NUMBER}
  iifname \"{DOOR_FAR}*\" ct zone set {NUMBER}
 }}
 chain forward {{
  type filter hook forward priority 0; policy accept;
  iifname \"{LINK}\" goto from_devices
  iifname \"{DOOR_FAR}*\" goto to_devices
  oifname \"{LINK}\" drop
  oifname \"{DOOR_FAR}*\" drop
 }}
 chain from_devices {{
  oifname != \"{DOOR_FAR}*\" drop
  ct state invalid drop
  tcp flags syn tcp option maxseg size set rt mtu
  ip saddr . ip daddr @reach accept
  drop
 }}
 chain to_devices {{
  oifname != \"{LINK}\" drop
  tcp flags syn tcp option maxseg size set rt mtu
  ct state established,related ip daddr . ip saddr @reach accept
  drop
 }}
 chain input {{
  type filter hook input priority 0; policy accept;
  iifname \"{LINK}\" drop
  iifname \"{DOOR_FAR}*\" drop
 }}
 chain output {{
  type filter hook output priority 0; policy accept;
  oifname \"{DOOR_FAR}*\" icmp type destination-unreachable accept
  oifname \"{LINK}\" icmp type destination-unreachable accept
  oifname \"{LINK}\" drop
  oifname \"{DOOR_FAR}*\" drop
 }}
 chain told {{
  type route hook output priority -150; policy accept;
  icmp type destination-unreachable ct zone {NUMBER} meta mark set {NUMBER}
 }}
 chain after {{
  type nat hook postrouting priority 100; policy accept;
"
        );
        for p in &self.places {
            let _ = writeln!(t, "  ip saddr {} oifname \"{}\" snat ip to {}", self.range, p.link, p.address);
        }
        t + " }\n}\n"
    }

    /// Where each destination goes: the devices, the networks, and nothing else.
    pub fn routes(&self) -> Vec<(Cidr, String)> {
        let networks = self.places.iter().flat_map(|p| p.cidrs.iter().map(|c| (*c, p.link.clone())));
        networks.chain([(self.range, LINK.into())]).collect()
    }

    fn doubts(&self, d: &Desired) -> Vec<String> {
        let clash = d.networks.iter().filter(|n| n.cidrs.iter().any(|c| c.overlaps(self.range)));
        clash.map(|n| format!("The addresses of the devices, {}, are also those of network {}: change one of them", self.range, n.name)).collect()
    }
}

impl<H: Host> Engine<H> {
    fn door_file(&self) -> PathBuf {
        self.dir.join("door.json")
    }

    fn door_lock(&self) -> Result<std::fs::File> {
        let f = std::fs::File::create(self.dir.join("door.lock"))?;
        f.lock()?;
        Ok(f)
    }

    /// From now on, these and no others.
    pub fn open_door(&self, open: &Open) -> Result<Status> {
        open.check()?;
        let _lock = self.door_lock()?;
        // Whoever is out is so from this moment, even if it cannot be written down.
        let saved = write_atomic(&self.door_file(), open);
        let done = self.settle_door(Some(open.clone()), true);
        saved?;
        done
    }

    /// Puts it as it was last asked, and says how it is.
    pub fn door(&self) -> Result<Status> {
        let _lock = self.door_lock()?;
        self.settle_door(read_json(&self.door_file())?, true)
    }

    /// Only says how it is, unless it is not as it was asked. Pages ask this every few seconds.
    pub fn see_door(&self) -> Result<Status> {
        let _lock = self.door_lock()?;
        self.settle_door(read_json(&self.door_file())?, false)
    }

    fn settle_door(&self, open: Option<Open>, again: bool) -> Result<Status> {
        let key = Self::key_at(&self.dir.join(KEY))?;
        let d = self.in_effect()?.map(|s| s.desired).unwrap_or_default();
        let places = places(&d, &self.node);
        let on = open.as_ref().is_some_and(|o| o.on);
        let want = open.as_ref().filter(|o| o.on).map(|o| build(o, &d, &self.node));
        let left = want.as_ref().filter(|_| !again).and_then(|w| self.host.door_as_left(w));
        let (devices, mut problems) = match left {
            Some(l) => l,
            None if open.is_some() => self.host.door(want.as_ref())?,
            None => Default::default(),
        };
        problems.extend(want.iter().flat_map(|w| w.doubts(&d)));
        Ok(Status { on, key, port: open.as_ref().map_or(0, |o| o.port), range: open.map(|o| o.range), cards: reaches(&d, &places), places, devices, problems })
    }
}

/// Keeps it as it was asked: a network may be opened later, a machine may get another address, and
/// when the node starts there is nothing of this.
#[cfg(target_os = "linux")]
pub fn watch<H: Host + 'static>(engine: std::sync::Arc<Engine<H>>) {
    use std::time::{Duration, Instant};
    std::thread::spawn(move || {
        let there = linux::there;
        let mut last = None;
        let mut said = String::new();
        loop {
            let missed = crate::guard::missed();
            let now = (engine.stamp(), there(), missed);
            let due = last.as_ref().is_none_or(|(seen, at): &(_, Instant)| *seen != now || at.elapsed() > Duration::from_secs(60));
            if due && engine.door_file().exists() {
                let trouble = match engine.door() {
                    Ok(s) => s.problems.join("; "),
                    Err(e) => e.to_string(),
                };
                if !trouble.is_empty() && trouble != said {
                    eprintln!("WARNING: remote access: {trouble}");
                }
                said = trouble;
                // What was made just now is not a change.
                last = Some(((now.0, there(), missed), Instant::now()));
            }
            crate::guard::nap(missed, Duration::from_secs(1));
        }
    });
}

#[cfg(target_os = "linux")]
pub(crate) mod linux {
    use super::*;
    use crate::host::linux::{exec, ipv6};
    use crate::model::DOOR;
    use crate::plan::ALIAS;
    use crate::wg;
    use serde_json::Value;
    use std::path::Path;
    use std::time::{Duration, Instant};

    /// What fits in a packet of 1500 with IPv6 outside.
    const MTU: u32 = 1420;

    fn of(link: &str, what: &str) -> Option<String> {
        std::fs::read_to_string(format!("/sys/class/net/{link}/{what}")).ok().map(|s| s.trim().to_string())
    }

    /// Our interfaces, of those that there have to be.
    pub fn there() -> BTreeSet<String> {
        let all = std::fs::read_dir("/sys/class/net").into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned());
        all.filter(|n| n == LINK || n.starts_with(DOOR_FAR)).collect()
    }

    /// How it was left, and when.
    pub struct Left {
        want: Door,
        links: BTreeSet<String>,
        problems: Vec<String>,
        at: Instant,
    }

    impl Left {
        pub fn now(want: &Door, problems: &[String]) -> Self {
            Self { want: want.clone(), links: there(), problems: problems.to_vec(), at: Instant::now() }
        }

        /// Whoever is let in is always looked at, never remembered.
        pub fn still(&self, want: &Door) -> Option<(Vec<Seen>, Vec<String>)> {
            if self.want != *want || self.links != there() || self.at.elapsed() > Duration::from_secs(60) {
                return None;
            }
            let (_, port, seen) = wg::devices(LINK).ok()?;
            let in_there: BTreeSet<_> = seen.iter().map(|s| (s.key, s.address)).collect();
            let asked = want.devices.iter().map(|d| (d.key, Some(d.address))).collect();
            (port == want.port && in_there == asked).then(|| (seen, self.problems.clone()))
        }
    }

    pub(crate) fn exists(link: &str) -> bool {
        Path::new("/sys/class/net").join(link).exists()
    }

    fn list(args: &[&str]) -> Vec<Value> {
        // A table of routes that has none does not exist, and that is an error for `ip`.
        exec("ip", args, "").ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }

    /// Rules of ours that look at the table, and those that are too many.
    pub(crate) fn directions(which: u16, wanted: &BTreeSet<String>) -> String {
        let number = which.to_string();
        let mut missing = wanted.clone();
        let mut batch = String::new();
        for r in list(&["-j", "-N", "-4", "rule", "show"]) {
            let ours = r["priority"] == which && r["table"].as_str().map(str::to_string).or_else(|| r["table"].as_u64().map(|n| n.to_string())).as_ref() == Some(&number);
            let (Some(from), Some(i), true) = (r["src"].as_str(), r["iif"].as_str(), ours) else { continue };
            let mark = r["fwmark"].as_str().map(|m| format!(" fwmark {m}")).unwrap_or_default();
            let rule = format!("from {from}{mark} iif {i}");
            if !missing.remove(&rule) {
                batch += &format!("rule del pref {number} {rule} lookup {number}\n");
            }
        }
        batch + &missing.iter().map(|rule| format!("rule add pref {number} {rule} lookup {number}\n")).collect::<String>()
    }

    pub(crate) fn ways(which: u16, want: &[(Cidr, String)]) -> String {
        let table = which.to_string();
        let mut batch = String::new();
        for r in list(&["-j", "-N", "-4", "route", "show", "table", &table]) {
            let (Some(dst), dev) = (r["dst"].as_str(), r["dev"].as_str().unwrap_or_default()) else { continue };
            if dst != "default" && !want.iter().any(|(c, l)| c.to_string() == dst && l == dev) {
                batch += &format!("route del {dst} table {table}\n");
            }
        }
        // So that nothing that is not of the networks goes on to the routes of the node.
        batch + &format!("route replace unreachable default table {table}\n")
    }

    fn remove() -> Result<()> {
        if exists(LINK) {
            own(LINK)?;
            exec("ip", &["-batch", "-"], &format!("link delete dev {LINK}\n"))?;
        }
        let batch = directions(NUMBER, &BTreeSet::new()) + &ways(NUMBER, &[]) + &format!("route del unreachable default table {NUMBER}\n");
        exec("ip", &["-batch", "-"], &batch)?;
        crate::guard::expect(TABLE, false);
        exec("nft", &["-f", "-"], &format!("add table inet {TABLE}\ndelete table inet {TABLE}\n")).map(drop)
    }

    /// One without a mark is what was left when it could only be half made.
    fn own(link: &str) -> Result<()> {
        match of(link, "ifalias").as_deref() {
            Some(ALIAS) => Ok(()),
            None | Some("") if of(link, "operstate").as_deref() == Some("down") => Ok(()),
            _ => Err(Error::conflict(format!("There is already an interface {link} that Oxhive did not create; leaving it alone"))),
        }
    }

    fn set(link: &str, what: &str, value: u8) -> Result<()> {
        std::fs::write(format!("/proc/sys/net/ipv4/conf/{link}/{what}"), format!("{value}\n")).map_err(|e| Error::internal(format!("{link}: could not set {what}: {e}")))
    }

    fn settings(link: &str, forwards: bool) -> Result<()> {
        ipv6(link, false)?;
        // Only of these two, whatever the node does with the others.
        for (what, value) in [("forwarding", u8::from(forwards)), ("rp_filter", 1), ("arp_ignore", 1), ("accept_redirects", 0), ("send_redirects", 0), ("accept_source_route", 0)] {
            set(link, what, value)?;
        }
        Ok(())
    }

    /// Its routes go to the table `which`.
    pub(crate) fn connect(p: &Cable, which: u16, forwards: bool) -> Result<()> {
        let link = &p.link;
        settings(link, forwards)?;
        // The end in the switch, where the node must not have an address that nobody asked for.
        ipv6(&p.other, false)?;
        let mut batch = String::new();
        // Even the same one again would make it forget where the machines are.
        if of(link, "address") != Some(p.mac.to_string()) {
            batch += &format!("link set dev {link} address {}\n", p.mac);
        }
        if of(link, "mtu") != Some(p.mtu.to_string()) {
            batch += &format!("link set dev {link} mtu {}\n", p.mtu);
        }
        for a in list(&["-j", "-4", "addr", "show", "dev", link]).iter().flat_map(|l| l["addr_info"].as_array().into_iter().flatten()) {
            if let Some(ip) = a["local"].as_str().filter(|ip| !p.addresses.iter().any(|a| a.to_string() == *ip)) {
                batch += &format!("addr del {ip}/{} dev {link}\n", a["prefixlen"]);
            }
        }
        // By number, since not every system has a name for it: only of this cable (link).
        batch.extend(p.addresses.iter().map(|a| format!("addr replace {a}/32 dev {link} scope 253 noprefixroute\n")));
        batch += &format!("link set dev {link} up\n");
        batch.extend(p.cidrs.iter().map(|c| format!("route replace {c} dev {link} table {which}\n")));
        exec("ip", &["-batch", "-"], &batch).map(drop)
    }

    pub fn settle(want: Option<&Door>, key: &Path) -> Result<(Vec<Seen>, Vec<String>)> {
        let Some(w) = want else { return remove().map(|()| Default::default()) };
        if exists(LINK) {
            own(LINK)?;
            // Before anything that may fail.
            for d in wg::devices(LINK)?.2 {
                if !w.devices.iter().any(|x| x.key == d.key && Some(x.address) == d.address) {
                    wg::remove_peer(LINK, &d.key)?;
                }
            }
        }
        if let Err(e) = exec("nft", &["-f", "-"], &w.rules()) {
            // What is loaded may let in more than what was asked.
            if exists(LINK) {
                exec("ip", &["-batch", "-"], &format!("link set dev {LINK} down\n"))?;
            }
            return Err(e);
        }
        crate::guard::expect(TABLE, true);
        if !exists(LINK) {
            exec("ip", &["-batch", "-"], &format!("link add name {LINK} type wireguard\n"))?;
        }
        exec("ip", &["-batch", "-"], &format!("link set dev {LINK} alias {ALIAS}\nlink set dev {LINK} mtu {MTU}\n"))?;
        settings(LINK, true)?;
        let mut problems = Vec::new();
        let (there, gone): (Vec<_>, Vec<_>) = w.places.iter().partition(|p| exists(&p.link));
        problems.extend(gone.iter().map(|p| format!("Network {} is not working on this node; look at it in Networks", p.network)));
        let routes: Vec<_> = w.routes().into_iter().filter(|(_, l)| exists(l)).collect();
        let mut looks: BTreeSet<_> = there.iter().map(|p| format!("from all iif {}", p.link)).chain([format!("from all iif {LINK}")]).collect();
        // A machine asks who has the address of the door, and the node only answers if its own routes
        // lead back to that machine. They do not, so what leaves from that address looks here as well.
        looks.extend(there.iter().map(|p| format!("from {} iif lo", p.address)));
        looks.insert(format!("from all fwmark {NUMBER:#x} iif lo"));
        exec("ip", &["-batch", "-"], &(ways(NUMBER, &routes) + &directions(NUMBER, &looks)))?;
        for p in there {
            let cable = Cable { link: p.link.clone(), other: format!("{DOOR}{}", p.network), mac: p.mac, mtu: p.mtu, addresses: vec![p.address], cidrs: p.cidrs.clone() };
            problems.extend(connect(&cable, NUMBER, true).err().map(|e| format!("Remote access does not reach {}: {e}", p.network)));
        }
        let (private, public) = crate::engine::read_key(key)?;
        let (now, port, known) = wg::devices(LINK)?;
        if (now, port) != (Some(public), w.port) {
            wg::set_key(LINK, &private, w.port)?;
        }
        for d in w.devices.iter().filter(|d| !known.iter().any(|k| k.key == d.key)) {
            wg::set_device(LINK, &d.key, d.address)?;
        }
        exec("ip", &["-batch", "-"], &format!("link set dev {LINK} up\nroute replace {} dev {LINK} table {NUMBER}\n", w.range))
            .map_err(|e| Error::conflict(format!("Remote access could not begin. If another program uses UDP port {}, choose another one: {e}", w.port)))?;
        Ok((wg::devices(LINK)?.2, problems))
    }
}
