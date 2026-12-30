//! Services that several machines give together. This program puts the address of each one and
//! decides who gets to it. The connections are shared by another, `oxhive-front`, which has no
//! privileges and does what is written in a file.
//!
//! Nothing is forwarded here: what comes from the machines ends in that program, and it opens
//! another connection to one of them. Whatever else they say to the node by this way is dropped.

use crate::engine::Engine;
use crate::error::Result;
use crate::host::Host;
use crate::manage::OURS;
use crate::model::{Cidr, Desired, FRONT_FAR, Front, Mac, Network, Port, duplicates, is_host_name};
use oxhive_front::{Before, Plan, Report, Service, Target};
use serde::Serialize;
use std::collections::BTreeSet;
use std::fmt::Write;
use std::net::Ipv4Addr;
use std::path::Path;

pub const PLAN: &str = "/run/oxhive-net/services.json";
pub const SOCKET: &str = "/run/oxhive-front/state.sock";
pub const TABLE: &str = "oxhive_front";
/// Of the routes and of their rules.
const NUMBER: u16 = 14794;
/// In a network, and in all of them.
const MOST: usize = 64;

pub(crate) fn check(d: &Desired, n: &Network, e: &mut Vec<String>) {
    let name = &n.name;
    if n.fronts.is_empty() {
        return;
    }
    // Two nodes would answer for the same address.
    if n.shared().is_some() || n.nodes().len() > 1 {
        e.push(format!("A service of several machines can only be in a network of one node, and {name} is on several"));
    }
    if d.networks.iter().map(|n| n.fronts.len()).sum::<usize>() > MOST {
        e.push(format!("There cannot be more than {MOST} services"));
    }
    for x in duplicates(n.fronts.iter().map(|f| &f.name)) {
        e.push(format!("Two services of {name} are called {x}"));
    }
    for (ip, port) in duplicates(n.fronts.iter().filter(|f| !f.address.is_unspecified()).map(|f| (f.address, f.port))) {
        e.push(format!("Two services of {name} are at {ip}, port {port}"));
    }
    for f in &n.fronts {
        let (s, ip) = (&f.name, f.address);
        if s.len() > 32 || s.contains('.') || !is_host_name(s) || s.chars().any(|c| c.is_ascii_uppercase()) {
            e.push(format!("Invalid name for a service: {s:?}. Use up to 32 lowercase letters, digits or '-'"));
        }
        if f.port == 0 || f.to_port == Some(0) {
            e.push(format!("The port of the service {s} has to be from 1 to 65535"));
        }
        for g in [Some(&f.to), f.from.as_ref()].into_iter().flatten().filter(|g| d.group(g).is_none()) {
            e.push(format!("The service {s} uses a group that does not exist: {g:?}"));
        }
        if ip.is_unspecified() {
            e.push(match n.dhcp {
                Some(_) => format!("There is no free address in {name} for the service {s}"),
                None => format!("Write an address for the service {s}: the node does not give those of {name}, so it does not know which one is free"),
            });
            continue;
        }
        if !n.cidrs.iter().any(|c| c.is_host(ip)) {
            e.push(format!("The address of the service {s}, {ip}, is not one of network {name}"));
        }
        if [n.gateway, n.giver().map(|g| g.1), n.door].contains(&Some(ip)) || d.nodes.iter().any(|m| m.ip == ip) {
            e.push(format!("{ip} is already taken in {name}: choose another one for the service {s}"));
        }
    }
}

/// One of the services of a network, for the filter.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub address: Ipv4Addr,
    pub port: u16,
    /// Cards that may call it. Without them, all.
    pub from: Option<BTreeSet<Mac>>,
}

/// What a network needs on the node for its services.
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub network: String,
    pub link: String,
    pub switch_end: String,
    pub mac: Mac,
    pub mtu: u32,
    pub cidrs: Vec<Cidr>,
    pub entries: Vec<Entry>,
}

fn members<'a>(d: &'a Desired, n: &'a Network, group: &'a str) -> impl Iterator<Item = &'a Port> {
    let g = d.group(group);
    d.ports.iter().filter(move |p| p.network == n.name && g.is_some_and(|g| g.vms.contains(&p.vm)))
}

/// Why it gets no connections, whatever its test says.
fn idle(p: &Port) -> Option<&'static str> {
    if p.any_address {
        // It is only surely of this machine if the filter ties it to its card.
        Some("It may use any address in this network, so it is not known which one is its own")
    } else if p.ips.is_empty() {
        Some("Its address in this network is not known: write it in its card")
    } else if p.vm.starts_with(OURS) && p.plug.is_none() {
        Some("It is off")
    } else {
        None
    }
}

fn here<'a>(d: &'a Desired, node: &'a str) -> impl Iterator<Item = (&'a Network, Mac)> {
    d.networks.iter().filter(move |n| n.nodes().contains(&node)).filter_map(|n| Some((n, n.front()?)))
}

pub fn places(d: &Desired, node: &str) -> Vec<Place> {
    let entry = |n: &Network, f: &Front| Entry { address: f.address, port: f.port, from: f.from.as_ref().map(|g| members(d, n, g).map(|p| p.mac).collect()) };
    here(d, node).map(|(n, mac)| Place {
        network: n.name.clone(), link: n.front_far(), switch_end: n.front_link(), mac, mtu: d.mtu(n), cidrs: n.cidrs.clone(),
        entries: n.fronts.iter().map(|f| entry(n, f)).collect(),
    }).collect()
}

/// How one is reached and what it reaches, for whoever looks at other firewalls.
#[derive(Clone, Debug, PartialEq)]
pub struct Served {
    pub link: String,
    /// Where those that call and those that answer are.
    pub cidrs: Vec<Cidr>,
    pub address: Ipv4Addr,
    pub port: u16,
    pub to_port: u16,
}

pub fn served(d: &Desired, node: &str) -> Vec<Served> {
    let one = |n: &Network, f: &Front| Served { link: n.front_far(), cidrs: n.cidrs.clone(), address: f.address, port: f.port, to_port: f.to_port.unwrap_or(f.port) };
    here(d, node).flat_map(|(n, _)| n.fronts.iter().map(move |f| one(n, f))).collect()
}

fn id(n: &Network, f: &Front) -> String {
    format!("{}/{}", n.name, f.name)
}

/// What the program that shares them has to do.
pub fn orders(d: &Desired, node: &str) -> Plan {
    let service = |n: &Network, f: &Front| Service {
        id: id(n, f),
        at: (f.address, f.port).into(),
        from: f.address.into(),
        to: members(d, n, &f.to).filter(|p| idle(p).is_none()).map(|p| Target { vm: p.vm.clone(), at: (p.ips[0], f.to_port.unwrap_or(f.port)).into() }).collect(),
        proxy: f.proxy,
    };
    Plan { services: here(d, node).flat_map(|(n, _)| n.fronts.iter().map(move |f| (n, f))).map(|(n, f)| service(n, f)).collect() }
}

/// The whole table, in one go: there is no moment without it. The kernel follows these connections
/// apart: they also go through the switch, and a refusal forgets the connection in the first place
/// where it is seen, so in the second it would be dropped and whoever calls would wait for nothing.
pub fn rules(places: &[Place]) -> String {
    let mut t = format!("add table inet {TABLE}\ndelete table inet {TABLE}\ntable inet {TABLE} {{\n");
    let addresses: BTreeSet<_> = places.iter().flat_map(|p| p.entries.iter().map(|e| e.address.to_string())).collect();
    let addresses = addresses.into_iter().collect::<Vec<_>>().join(", ");
    let _ = write!(
        t,
        " chain before {{
  type filter hook prerouting priority -300; policy accept;
  iifname \"{FRONT_FAR}*\" ct zone set {NUMBER}
 }}
 chain leaving {{
  type filter hook output priority -300; policy accept;
  oifname \"{FRONT_FAR}*\" ct zone set {NUMBER}
 }}
 chain input {{
  type filter hook input priority 0; policy accept;
  iifname \"{FRONT_FAR}*\" goto from_machines
  ip daddr {{ {addresses} }} drop comment \"only from its network\"
 }}
 chain forward {{
  type filter hook forward priority 0; policy accept;
  iifname \"{FRONT_FAR}*\" drop
  oifname \"{FRONT_FAR}*\" drop
 }}
 chain output {{
  type filter hook output priority 0; policy accept;
"
    );
    for p in places {
        let own: BTreeSet<_> = p.entries.iter().map(|e| e.address.to_string()).collect();
        let _ = writeln!(t, "  oifname \"{}\" meta l4proto tcp ip saddr {{ {} }} accept", p.link, own.into_iter().collect::<Vec<_>>().join(", "));
    }
    let _ = write!(t, "  oifname \"{FRONT_FAR}*\" drop\n }}\n chain from_machines {{\n  ct state vmap {{ established : accept, related : accept, invalid : drop }}\n");
    for p in places {
        for e in &p.entries {
            let who = match &e.from {
                None => String::new(),
                Some(m) if m.is_empty() => continue,
                Some(m) => format!("ether saddr {{ {} }} ", m.iter().map(Mac::to_string).collect::<Vec<_>>().join(", ")),
            };
            let _ = writeln!(t, "  iifname \"{}\" {who}ip daddr {} tcp dport {} accept", p.link, e.address, e.port);
        }
    }
    t + "  drop\n }\n}\n"
}

#[derive(Clone, Debug, Serialize)]
pub struct Status {
    /// Why nothing is shared now, or not as it was asked.
    pub problem: Option<String>,
    /// After an update, what the program of before still has open, and until when.
    pub before: Option<Before>,
    pub fronts: Vec<FrontState>,
}

#[derive(Clone, Debug, Serialize)]
pub struct FrontState {
    pub network: String,
    #[serde(flatten)]
    pub front: Front,
    /// Its whole name, if the network has names.
    pub called: Option<String>,
    pub problem: Option<String>,
    /// Connections: open now, since it began to be shared, and those that no machine took.
    pub open: usize,
    pub total: u64,
    pub lost: u64,
    /// No machine passes the test, so all of them get connections.
    pub none: bool,
    pub machines: Vec<Member>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Member {
    pub vm: String,
    pub ip: Option<Ipv4Addr>,
    /// Nothing until it is known.
    pub good: Option<bool>,
    /// In seconds since 1970.
    pub since: Option<u64>,
    pub problem: Option<String>,
    pub open: usize,
    pub total: u64,
    /// It is not of the service any more, and what it had open goes on.
    pub leaving: bool,
}

/// With what the other program said, if it said something.
pub fn status(d: &Desired, node: &str, said: std::result::Result<Report, String>) -> Status {
    let (report, before, problem) = match said {
        Ok(r) => (r.services, r.before, r.problem),
        Err(e) => (vec![], None, Some(e)),
    };
    let one = |n: &Network, f: &Front| {
        let r = report.iter().find(|r| r.id == id(n, f));
        let mut left: Vec<_> = r.into_iter().flat_map(|r| &r.to).collect();
        let mut machines: Vec<Member> = members(d, n, &f.to).map(|p| {
            let why = idle(p).map(str::to_string);
            let t = left.iter().position(|t| t.vm == p.vm && !t.leaving).filter(|_| why.is_none()).map(|i| left.remove(i));
            Member {
                vm: p.vm.clone(), ip: p.ips.first().copied(), good: t.and_then(|t| t.good), since: t.and_then(|t| t.since), problem: why.or(t.and_then(|t| t.error.clone())),
                open: t.map_or(0, |t| t.open), total: t.map_or(0, |t| t.total), leaving: false,
            }
        }).collect();
        machines.extend(left.into_iter().filter(|t| t.open > 0).map(|t| Member {
            vm: t.vm.clone(), ip: if let std::net::IpAddr::V4(ip) = t.at.ip() { Some(ip) } else { None }, good: t.good, since: t.since, problem: None, open: t.open, total: t.total, leaving: true,
        }));
        FrontState {
            network: n.name.clone(),
            called: n.names(d).and_then(|(zone, all)| all.contains_key(&f.name).then(|| format!("{}.{zone}", f.name))),
            front: f.clone(),
            problem: match r {
                Some(r) => r.problem.clone(),
                None => problem.is_none().then(|| "It is not being shared yet".into()),
            },
            open: r.map_or(0, |r| r.open), total: r.map_or(0, |r| r.total), lost: r.map_or(0, |r| r.lost), none: r.is_some_and(|r| r.none), machines,
        }
    };
    let fronts: Vec<_> = here(d, node).flat_map(|(n, _)| n.fronts.iter().map(move |f| (n, f))).map(|(n, f)| one(n, f)).collect();
    // Without any there is nothing that may be wrong.
    Status { problem: problem.filter(|_| !fronts.is_empty()), before, fronts }
}

#[cfg(unix)]
fn ask(socket: &Path) -> std::result::Result<Report, String> {
    use std::io::Read;
    let wait = Some(std::time::Duration::from_secs(2));
    let go = || {
        let s = std::os::unix::net::UnixStream::connect(socket)?;
        s.set_read_timeout(wait)?;
        let mut text = Vec::new();
        s.take(16 << 20).read_to_end(&mut text)?;
        Ok::<_, std::io::Error>(serde_json::from_slice(&text)?)
    };
    go().map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused => "The program that shares the connections (oxhive-front) is not running on this node, so the services do not answer".into(),
        _ => format!("The program that shares the connections (oxhive-front) does not answer: {e}"),
    })
}

#[cfg(not(unix))]
fn ask(_: &Path) -> std::result::Result<Report, String> {
    Err("Services are only shared on Linux".into())
}

impl<H: Host> Engine<H> {
    pub fn fronts(&self, socket: &Path) -> Result<Status> {
        let d = self.in_effect()?.map(|s| s.desired).unwrap_or_default();
        let any = here(&d, &self.node).next().is_some();
        Ok(status(&d, &self.node, if any { ask(socket) } else { Ok(Report::default()) }))
    }

    /// Puts what is declared. Nothing is asked from the node if there never was a service.
    pub fn settle_fronts(&self, plan: &Path) -> Result<Vec<String>> {
        let d = self.in_effect()?.map(|s| s.desired).unwrap_or_default();
        let places = places(&d, &self.node);
        let mark = self.dir.join("fronts.on");
        if places.is_empty() && !mark.exists() {
            return Ok(vec![]);
        }
        std::fs::write(&mark, "")?;
        let problems = self.host.fronts(&places)?;
        // After the filter, so that nothing is ever shared before knowing who may call.
        write(plan, &serde_json::to_vec_pretty(&orders(&d, &self.node))?)?;
        if places.is_empty() {
            std::fs::remove_file(&mark)?;
        }
        Ok(problems)
    }
}

/// Another program reads it at any moment, so it is never half written.
fn write(path: &Path, text: &[u8]) -> std::io::Result<()> {
    if std::fs::read(path).is_ok_and(|b| b == text) {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let new = path.with_extension("new");
    std::fs::write(&new, text)?;
    // Whoever reads it is another user, whatever this one was started with.
    #[cfg(unix)]
    std::fs::set_permissions(&new, std::os::unix::fs::PermissionsExt::from_mode(0o644))?;
    std::fs::rename(new, path)
}

/// Keeps it as it was declared: machines come and go, and when the node starts there is nothing.
#[cfg(target_os = "linux")]
pub fn watch<H: Host + 'static>(engine: std::sync::Arc<Engine<H>>, plan: std::path::PathBuf) {
    use std::time::{Duration, Instant};
    std::thread::spawn(move || {
        let mut last = None;
        let mut said = String::new();
        loop {
            let missed = crate::guard::missed();
            let now = (engine.stamp(), linux::there(), missed);
            if last.as_ref().is_none_or(|(seen, at): &(_, Instant)| *seen != now || at.elapsed() > Duration::from_secs(60)) {
                let trouble = match engine.settle_fronts(&plan) {
                    Ok(p) => p.join("; "),
                    Err(e) => e.to_string(),
                };
                if !trouble.is_empty() && trouble != said {
                    eprintln!("WARNING: services: {trouble}");
                }
                said = trouble;
                last = Some((now, Instant::now()));
            }
            crate::guard::nap(missed, Duration::from_millis(500));
        }
    });
}

#[cfg(target_os = "linux")]
pub(crate) mod linux {
    use super::*;
    use crate::door::Cable;
    use crate::door::linux::{connect, directions, exists, ways};
    use crate::host::linux::exec;

    pub fn there() -> BTreeSet<String> {
        let all = std::fs::read_dir("/sys/class/net").into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned());
        all.filter(|n| n.starts_with(FRONT_FAR)).collect()
    }

    pub fn settle(want: &[Place]) -> Result<Vec<String>> {
        if want.is_empty() {
            let batch = directions(NUMBER, &BTreeSet::new()) + &ways(NUMBER, &[]) + &format!("route del unreachable default table {NUMBER}\n");
            exec("ip", &["-batch", "-"], &batch)?;
            crate::guard::expect(TABLE, false);
            exec("nft", &["-f", "-"], &format!("add table inet {TABLE}\ndelete table inet {TABLE}\n"))?;
            return Ok(vec![]);
        }
        exec("nft", &["-f", "-"], &rules(want))?;
        crate::guard::expect(TABLE, true);
        let (here, gone): (Vec<_>, Vec<_>) = want.iter().partition(|p| exists(&p.link));
        let mut problems: Vec<_> = gone.iter().map(|p| format!("Network {} is not working on this node; look at it in Networks", p.network)).collect();
        let routes: Vec<_> = here.iter().flat_map(|p| p.cidrs.iter().map(|c| (*c, p.link.clone()))).collect();
        // The node only answers for an address, and only takes what is sent to it, if its routes lead
        // back to whoever calls. Its own do not, so what leaves from there looks at a table apart.
        let looks = here.iter().flat_map(|p| p.entries.iter().map(|e| format!("from {} iif lo", e.address))).collect();
        exec("ip", &["-batch", "-"], &(ways(NUMBER, &routes) + &directions(NUMBER, &looks)))?;
        for p in here {
            let addresses: BTreeSet<_> = p.entries.iter().map(|e| e.address).collect();
            let cable = Cable { link: p.link.clone(), other: p.switch_end.clone(), mac: p.mac, mtu: p.mtu, addresses: addresses.into_iter().collect(), cidrs: p.cidrs.clone() };
            problems.extend(connect(&cable, NUMBER, false).err().map(|e| format!("The services of {} do not work: {e}", p.network)));
        }
        Ok(problems)
    }
}
