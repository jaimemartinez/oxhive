//! What went by in the last weeks: who called whom and on which port, only for the networks where somebody
//! turned it on. It is what rules are proposed from, so what it did not see matters as much as what it did.
//!
//! The kernel notes it in a table that comes after the filter and decides nothing. A program holds it
//! open, so it goes away with this one, however it ends. Every few minutes it goes to one file for each day.

use crate::engine::{Engine, now, read_json};
use crate::error::{Error, Result};
use crate::host::Host;
use crate::model::*;
use crate::talks::protocol;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const TABLE: &str = "oxhive_seen";
const DAY: u64 = 86_400;
/// So that something that happens every month is there once.
pub const KEPT: u32 = 35;
/// All the days together. The oldest go first.
const MOST: u64 = 100 << 20;
const PERIOD: Duration = Duration::from_secs(300);
/// Longer than two periods, so that one that is late still finds everything.
const TIMEOUT: u64 = 720;
/// Of each kind and network. With more, the rest is not noted, and that is said.
const ROOM: usize = 65_536;
const SHOWN: usize = 2000;

/// How many refused calls of one day are kept of a network: whoever tries everything would fill it.
const REFUSED: usize = 2000;

/// The name of each set, the word of nftables for its addresses and their type.
const SETS: [(&str, &str, &str); 6] = [
    ("tcp4", "ip", "ipv4_addr"), ("udp4", "ip", "ipv4_addr"), ("other4", "ip", "ipv4_addr"),
    ("tcp6", "ip6", "ipv6_addr"), ("udp6", "ip6", "ipv6_addr"), ("other6", "ip6", "ipv6_addr"),
];

/// The table, one order in each line. A key has at most five parts, so each protocol has its set, and so
/// does each network, because two of them may have the same addresses.
///
/// Of TCP, what is noted is the answer to a new connection: a scan of closed ports leaves nothing. Of the
/// others it cannot be known whether somebody answered.
///
/// What is refused is what was there before the filter (`ask_`) and not after it: for that, what calls by TCP is also
/// noted when it has passed (`pass_`). Those before are listed first, so that one that passes meanwhile is not taken for refused.
pub fn table(bridges: &[String]) -> String {
    let t = format!("bridge {TABLE}");
    let mut out = format!("add table {t} {{ flags owner; }}\n");
    for (i, _) in bridges.iter().enumerate() {
        let tcp = SETS.iter().filter(|s| s.0.starts_with("tcp")).map(|s| ("pass_", s));
        for (before, &(name, _, address)) in SETS.iter().map(|s| ("ask_", s)).chain(SETS.iter().map(|s| ("", s))).chain(tcp) {
            let last = if name.starts_with("other") { "inet_proto" } else { "inet_service" };
            out += &format!("add set {t} {before}{name}_{i} {{ type ether_addr . ether_addr . {address} . {address} . {last}; size {ROOM}; flags dynamic,timeout; timeout {TIMEOUT}s; }}\n");
        }
        out += &format!("add chain {t} n{i}\nadd chain {t} b{i}\n");
        for (name, ip, _) in SETS {
            let key = format!("ether saddr . ether daddr . {ip} saddr . {ip} daddr");
            let ether = if ip == "ip" { "ip" } else { "ip6" };
            let (which, last) = match &name[..name.len() - 1] {
                "tcp" => ("meta l4proto tcp tcp flags & (syn | ack) == syn | ack ct direction reply", "ct original proto-dst"),
                // Those that give addresses need no rule.
                "udp" => ("ct state new udp dport != { 67, 68, 546, 547 }", "udp dport"),
                _ => ("ct state new meta l4proto != { tcp, udp }", "meta l4proto"),
            };
            out += &format!("add rule {t} n{i} ether type {ether} {which} update @{name}_{i} {{ {key} . {last} }}\n");
            let (which, last) = if name.starts_with("tcp") { ("tcp flags & (fin | syn | rst | ack) == syn ct state new", "tcp dport") } else { (which, last) };
            out += &format!("add rule {t} b{i} ether type {ether} {which} update @ask_{name}_{i} {{ {key} . {last} }}\n");
            if name.starts_with("tcp") {
                out += &format!("add rule {t} n{i} ether type {ether} {which} update @pass_{name}_{i} {{ {key} . {last} }}\n");
            }
        }
    }
    for (chain, priority, to) in [("ask", -100, 'b'), ("look", 100, 'n')] {
        out += &format!("add chain {t} {chain} {{ type filter hook forward priority {priority}; policy accept; }}\n");
        out += &format!("add rule {t} {chain} ether daddr & 01:00:00:00:00:00 != 00:00:00:00:00:00 accept\n");
        for (i, b) in bridges.iter().enumerate() {
            out += &format!("add rule {t} {chain} meta ibrname \"{b}\" goto {to}{i}\n");
        }
    }
    out
}

/// One end of a conversation.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Who {
    /// Of a machine of the network. It is the same on any node and with any address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card: Option<Mac>,
    /// Its address, or the block of that of somebody outside: who exactly is not kept.
    pub ip: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Line {
    /// Who called.
    pub from: Who,
    pub to: Who,
    /// Such as `tcp/443`, or `icmp`.
    pub service: String,
    /// In how many of the times that it was looked at, every five minutes, it had been seen again.
    pub times: u32,
    pub first: u64,
    pub last: u64,
    /// It was open before it began to be looked at.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub before: bool,
}

/// Of a network in one day.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Kept {
    /// When it was looked at, from and to, in seconds since 1970.
    pub watched: Vec<(u64, u64)>,
    /// How many times there was more than fits.
    #[serde(default)]
    pub full: u32,
    /// The connections that were open at the start could not be read.
    #[serde(default)]
    pub blind: bool,
    /// The cards that were connected at some time.
    #[serde(default)]
    pub on: BTreeSet<Mac>,
    pub lines: Vec<Line>,
    /// What the filter did not let through.
    #[serde(default)]
    pub refused: Vec<Line>,
    #[serde(default)]
    pub refused_full: bool,
}

type Networks = BTreeMap<String, Kept>;

/// What was turned on, by network, and since when.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Wanted {
    networks: BTreeMap<String, u64>,
    /// Those that may have something in the files, also if it is off now.
    #[serde(default)]
    known: BTreeSet<String>,
    /// Up to this day everything was deleted because it took too much, or somebody asked for it.
    #[serde(default)]
    trimmed: Option<u32>,
}

/// Who is on a network, to know whose is what was seen.
#[derive(Clone, Debug, Default)]
pub struct Members {
    six: Option<Six>,
    cards: BTreeMap<Mac, Port>,
}

impl Members {
    pub fn of(d: &Desired, n: &Network) -> Self {
        let there = n.shared().into_iter().flat_map(|s| &s.peers).flat_map(|p| p.ports(&n.name));
        let cards = d.ports.iter().filter(|p| p.network == n.name).cloned().chain(there).map(|p| (p.mac, p)).collect();
        Self { six: n.ipv6.clone(), cards }
    }

    /// A router speaks with its card for others, and those are not it.
    fn who(&self, mac: Mac, ip: IpAddr) -> Who {
        let own = self.cards.get(&mac).is_some_and(|p| match ip {
            IpAddr::V4(ip) if !p.ips.is_empty() => p.ips.contains(&ip),
            IpAddr::V6(ip) => !p.any_address || self.six.as_ref().is_some_and(|s| s.of(mac).contains(&ip)),
            IpAddr::V4(_) => !p.any_address,
        });
        if own { Who { card: Some(mac), ip: ip.to_string() } } else { self.by_address(ip) }
    }

    /// Another machine behind a router of the node, or somebody outside.
    fn by_address(&self, ip: IpAddr) -> Who {
        let found = self.cards.values().find(|p| match ip {
            IpAddr::V4(ip) => p.ips.contains(&ip),
            IpAddr::V6(ip) => self.six.as_ref().is_some_and(|s| s.of(p.mac).contains(&ip)),
        });
        match found {
            Some(p) => Who { card: Some(p.mac), ip: ip.to_string() },
            None => Who { card: None, ip: block(ip) },
        }
    }

    fn has(&self, ip: IpAddr) -> bool {
        self.by_address(ip).card.is_some()
    }
}

/// Enough to write a rule, and not who exactly it was.
pub fn block(ip: IpAddr) -> String {
    match ip {
        IpAddr::V4(ip) => format!("{}/24", std::net::Ipv4Addr::from(u32::from(ip) & !0xff)),
        IpAddr::V6(ip) => format!("{}/48", std::net::Ipv6Addr::from(u128::from(ip) >> 80 << 80)),
    }
}

type Call = (Who, Who, String);

/// Of one network, what the table has.
#[derive(Debug, Default)]
pub struct Got {
    pub lines: Vec<Call>,
    pub refused: Vec<Call>,
    pub full: bool,
}

/// What the table has of each network, only what was seen in the last `seconds`.
pub fn read(text: &str, all: &[Members], seconds: u64) -> Result<Vec<Got>> {
    let odd = || Error::internal("unexpected nft output about what was seen");
    let v: Value = serde_json::from_str(text).map_err(|_| odd())?;
    let mut out: Vec<_> = all.iter().map(|_| (BTreeSet::new(), false)).collect();
    // What asked and what passed, as the kernel says it.
    let (mut asked, mut passed, mut lost) = (vec![], BTreeMap::new(), BTreeSet::new());
    for s in v["nftables"].as_array().ok_or_else(odd)?.iter().map(|o| &o["set"]).filter(|s| s.is_object()) {
        let (kind, i) = s["name"].as_str().and_then(|n| n.rsplit_once('_')).ok_or_else(odd)?;
        let (before, kind) = kind.split_once('_').unwrap_or(("", kind));
        let i: usize = i.parse().map_err(|_| odd())?;
        let (Some(members), Some((lines, full))) = (all.get(i), out.get_mut(i)) else { return Err(odd()) };
        let list = s["elem"].as_array().map_or(&[][..], |l| l);
        *full |= list.len() >= ROOM;
        // Of these, what is after the filter is what passed. Without room for all of it, it is not known what was refused.
        let after = before == "pass" || before.is_empty() && !kind.starts_with("tcp");
        if after && list.len() >= ROOM {
            lost.insert((kind, i));
        }
        for e in list.iter().map(|e| &e["elem"]) {
            let quiet = TIMEOUT.saturating_sub(e["expires"].as_u64().ok_or_else(odd)?);
            if after {
                passed.insert((kind, i, e["val"].to_string()), quiet);
            }
            // The others are there from an earlier time, and were counted then.
            if before == "pass" || quiet > seconds {
                continue;
            }
            let key = &e["val"]["concat"];
            let mac = |i: usize| key[i].as_str().and_then(|s| s.parse::<Mac>().ok()).ok_or_else(odd);
            let ip = |i: usize| key[i].as_str().and_then(|s| s.parse::<IpAddr>().ok()).ok_or_else(odd);
            let (one, other) = (members.who(mac(0)?, ip(2)?), members.who(mac(1)?, ip(3)?));
            let port = || key[4].as_u64().ok_or_else(odd);
            let call = match &kind[..kind.len() - 1] {
                // It was the answer.
                "tcp" if before.is_empty() => (other, one, format!("tcp/{}", port()?)),
                k @ ("tcp" | "udp") => (one, other, format!("{k}/{}", port()?)),
                _ => (one, other, protocol(&key[4]).ok_or_else(odd)?.0),
            };
            if before.is_empty() {
                lines.insert(call);
            } else {
                asked.push(((kind, i, e["val"].to_string()), quiet, call));
            }
        }
    }
    let mut out: Vec<_> = out.into_iter().map(|(l, full)| Got { lines: l.into_iter().collect(), refused: vec![], full }).collect();
    for (key, quiet, call) in asked {
        let to = &mut out[key.1].refused;
        // It may have passed until the rules were changed. Reading takes some seconds.
        let through = passed.get(&key).is_some_and(|p| *p <= quiet + 15);
        if !through && !lost.contains(&(key.0, key.1)) && !to.contains(&call) {
            to.push(call);
        }
    }
    Ok(out)
}

/// One that got through and goes on.
#[derive(Debug, PartialEq)]
pub struct Open {
    pub tcp: bool,
    pub from: IpAddr,
    pub to: IpAddr,
    /// Of whoever was called.
    pub port: u16,
}

/// The connections open now, from the list of the kernel, which does not say on which network each is.
/// One whose addresses could be of two networks is left out.
pub fn open(those: &[Open], all: &[(String, Members)]) -> Vec<(String, (Who, Who, String))> {
    let mut out = BTreeSet::new();
    for &Open { tcp, from, to, port } in those {
        let mine: Vec<_> = all.iter().filter(|(_, m)| m.has(from) || m.has(to)).collect();
        if let [(n, m)] = mine[..]
            && ![67, 68, 546, 547].contains(&port)
        {
            out.insert((n.clone(), (m.by_address(from), m.by_address(to), format!("{}/{port}", if tcp { "tcp" } else { "udp" }))));
        }
    }
    out.into_iter().collect()
}

impl Kept {
    fn watch(&mut self, from: u64, to: u64) {
        match self.watched.last_mut() {
            Some(l) if l.1 >= from => l.1 = l.1.max(to),
            _ => self.watched.push((from, to)),
        }
    }

    fn add(&mut self, lines: Vec<Call>, at: u64, before: bool) {
        add(&mut self.lines, lines, at, before, usize::MAX);
    }

    fn refuse(&mut self, lines: Vec<Call>, at: u64) {
        self.refused_full |= add(&mut self.refused, lines, at, false, REFUSED);
    }
}

/// Returns whether some did not fit.
fn add(to: &mut Vec<Line>, lines: Vec<Call>, at: u64, before: bool, most: usize) -> bool {
    let mut known: BTreeMap<Call, usize> = to.iter().enumerate().map(|(i, l)| ((l.from.clone(), l.to.clone(), l.service.clone()), i)).collect();
    let mut left = false;
    for l in lines {
        match known.get(&l) {
            Some(i) => {
                let k = &mut to[*i];
                (k.times, k.last) = (k.times + 1, k.last.max(at));
            }
            None if to.len() >= most => left = true,
            None => {
                known.insert(l.clone(), to.len());
                to.push(Line { from: l.0, to: l.1, service: l.2, times: 1, first: at, last: at, before });
            }
        }
    }
    left
}

// ---- The files ----

pub fn folder(dir: &Path) -> PathBuf {
    dir.join("seen")
}

fn file(dir: &Path, day: u32) -> PathBuf {
    folder(dir).join(format!("{day}.json"))
}

fn write(path: &Path, v: &impl Serialize) -> Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, serde_json::to_vec(v)?)?;
    Ok(std::fs::rename(&tmp, path)?)
}

/// The days there are, from the oldest.
fn days(dir: &Path) -> Vec<(u32, u64)> {
    let list = std::fs::read_dir(folder(dir)).into_iter().flatten().flatten();
    let mut all: Vec<_> = list.filter_map(|e| Some((e.file_name().to_str()?.strip_suffix(".json")?.parse().ok()?, e.metadata().ok()?.len()))).collect();
    all.sort();
    all
}

fn wanted(dir: &Path) -> Result<Wanted> {
    Ok(read_json(&folder(dir).join("wanted.json"))?.unwrap_or_default())
}

/// Adds one period to the file of its day. One that began yesterday counts for today: five minutes at most.
pub fn note(dir: &Path, at: u64, f: impl FnOnce(&mut Networks)) -> Result<()> {
    std::fs::create_dir_all(folder(dir))?;
    let day = (at / DAY) as u32;
    let path = file(dir, day);
    // One that cannot be read is put aside: that day is lost, and it is said as not looked at.
    let mut all: Networks = read_json(&path).unwrap_or_else(|e| {
        eprintln!("WARNING: {e}. What was seen that day begins again");
        let _ = std::fs::rename(&path, path.with_extension("damaged"));
        None
    }).unwrap_or_default();
    f(&mut all);
    write(&path, &all)?;
    trim(dir, day, MOST)
}

/// Takes what there is of some networks away from every day.
fn forget(dir: &Path, networks: &BTreeSet<String>) -> Result<()> {
    for (day, _) in days(dir) {
        let path = file(dir, day);
        // One that cannot be read cannot be shown either, and goes away whole.
        let Ok(all) = read_json::<Networks>(&path) else {
            std::fs::remove_file(&path)?;
            continue;
        };
        let mut all = all.unwrap_or_default();
        let before = all.len();
        all.retain(|n, _| !networks.contains(n));
        if all.len() != before {
            write(&path, &all)?;
        }
    }
    // What was put aside for being damaged may have something of them.
    for e in std::fs::read_dir(folder(dir)).into_iter().flatten().flatten().filter(|e| e.path().extension().is_some_and(|x| x == "damaged")) {
        std::fs::remove_file(e.path())?;
    }
    Ok(())
}

fn trim(dir: &Path, today: u32, most: u64) -> Result<()> {
    let all = days(dir);
    let mut size: u64 = all.iter().map(|d| d.1).sum();
    for (day, len) in all {
        let (old, large) = (day + KEPT < today, size > most && day < today);
        if !old && !large {
            continue;
        }
        std::fs::remove_file(file(dir, day))?;
        size -= len;
        if !old {
            let mut w = wanted(dir)?;
            w.trimmed = w.trimmed.max(Some(day));
            write(&folder(dir).join("wanted.json"), &w)?;
        }
    }
    Ok(())
}

// ---- What is told ----

#[derive(Debug, PartialEq, Serialize)]
pub struct Seen {
    pub on: bool,
    pub since: Option<u64>,
    /// Why it is not being looked at, if it should be.
    pub fault: Option<String>,
    pub days: Vec<Watched>,
    /// What never fell in it.
    pub missing: Missing,
    /// Machines that were never connected in all these days.
    pub off: Vec<Machine>,
    pub trimmed: Option<u32>,
    pub lines: Vec<Told>,
    /// What the filter did not let through, the last first.
    pub refused: Vec<Told>,
    /// There was more than is kept.
    pub refused_more: bool,
    /// Those that are not in the list, which were seen on fewer days.
    pub more: usize,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Watched {
    /// Since 1970, in UTC.
    pub day: u32,
    pub seconds: u64,
    /// The times in between when it was not looked at.
    pub gaps: Vec<(u64, u64)>,
    pub full: bool,
    pub blind: bool,
}

#[derive(Debug, Default, PartialEq, Serialize)]
pub struct Missing {
    pub first_of_month: bool,
    pub end_of_month: bool,
    /// From Monday, which is 0.
    pub weekdays: Vec<u32>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Machine {
    pub card: Mac,
    /// Nothing if it is of another node, or it is no longer there.
    pub vm: Option<String>,
    pub name: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Told {
    pub from: Who,
    pub to: Who,
    pub from_vm: Option<String>,
    pub to_vm: Option<String>,
    pub service: String,
    /// On how many days.
    pub days: u32,
    pub times: u32,
    pub first: u64,
    pub last: u64,
    pub before: bool,
}

/// Of a day since 1970: which one of the month, and whether it is the last.
fn of_month(day: u32) -> (u32, bool) {
    // From the days of the civil calendar, with years that begin in March.
    let part = |day: u32| {
        let z = u64::from(day) + 719_468;
        let doe = z % 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        (doy - (153 * ((5 * doy + 2) / 153) + 2) / 5 + 1) as u32
    };
    (part(day), part(day + 1) == 1)
}

/// Days with less than half of their time looked at do not count.
fn missing(days: &[Watched]) -> Missing {
    let good: Vec<_> = days.iter().filter(|d| d.seconds >= DAY / 2).map(|d| d.day).collect();
    Missing {
        first_of_month: !good.iter().any(|d| of_month(*d).0 == 1),
        end_of_month: !good.iter().any(|d| of_month(*d).1),
        // The first of January of 1970 was a Thursday.
        weekdays: (0..7).filter(|w| !good.iter().any(|d| (d + 3) % 7 == *w)).collect(),
    }
}

/// The same call of several days, as one.
#[derive(Default)]
struct Sum(BTreeMap<Call, Told>);

impl Sum {
    fn add(&mut self, l: Line, vm: &impl Fn(&Option<Mac>) -> Option<String>) {
        let t = self.0.entry((l.from.clone(), l.to.clone(), l.service.clone())).or_insert_with(|| Told {
            from_vm: vm(&l.from.card), to_vm: vm(&l.to.card), from: l.from, to: l.to, service: l.service, days: 0, times: 0, first: l.first, last: l.last, before: l.before,
        });
        (t.days, t.times, t.last) = (t.days + 1, t.times + l.times, t.last.max(l.last));
    }
}

/// What the files say of one network.
pub fn told(dir: &Path, d: &Desired, network: &str, today: u32) -> Result<Seen> {
    let mut s = whole(dir, d, network, today)?;
    s.more = s.lines.len().saturating_sub(SHOWN);
    s.lines.truncate(SHOWN);
    s.refused_more |= s.refused.len() > SHOWN;
    s.refused.truncate(SHOWN);
    Ok(s)
}

/// Also the lines that are too many to show.
pub(crate) fn whole(dir: &Path, d: &Desired, network: &str, today: u32) -> Result<Seen> {
    let w = wanted(dir)?;
    let vm = |c: &Option<Mac>| c.and_then(|c| d.ports.iter().find(|p| p.mac == c && p.network == network)).map(|p| p.vm.clone());
    let (mut list, mut on, mut all) = (vec![], BTreeSet::new(), Sum::default());
    let (mut refused, mut refused_more) = (Sum::default(), false);
    for (day, _) in days(dir).into_iter().filter(|x| x.0 + KEPT >= today) {
        // What cannot be read was not seen.
        let Some(k) = read_json::<Networks>(&file(dir, day)).ok().flatten().and_then(|mut n| n.remove(network)) else { continue };
        list.push(Watched {
            day, seconds: k.watched.iter().map(|(a, b)| b.saturating_sub(*a)).sum(),
            gaps: k.watched.windows(2).map(|w| (w[0].1, w[1].0)).collect(), full: k.full > 0, blind: k.blind,
        });
        on.extend(k.on);
        k.lines.into_iter().for_each(|l| all.add(l, &vm));
        k.refused.into_iter().for_each(|l| refused.add(l, &vm));
        refused_more |= k.refused_full;
    }
    let mut refused: Vec<_> = refused.0.into_values().collect();
    refused.sort_by_key(|t| std::cmp::Reverse(t.last));
    let mut lines: Vec<_> = all.0.into_values().collect();
    lines.sort_by_key(|t| std::cmp::Reverse((t.days, t.times)));
    let off = d.ports.iter().filter(|p| p.network == network && !on.contains(&p.mac)).map(|p| Machine { card: p.mac, vm: Some(p.vm.clone()), name: p.name.clone() }).collect();
    let since = w.networks.get(network).copied();
    Ok(Seen { on: since.is_some(), since, fault: None, missing: missing(&list), days: list, off, trimmed: w.trimmed, lines, refused, refused_more, more: 0 })
}

// ---- While it is looked at ----

struct Looking {
    networks: Vec<String>,
    /// The last time that everything until then was written down.
    last: u64,
    at: Instant,
}

static LOOKING: Mutex<Option<Looking>> = Mutex::new(None);
static FAULT: Mutex<Option<String>> = Mutex::new(None);
/// Between whoever changes the files from the page and whoever writes in them.
static FILES: Mutex<()> = Mutex::new(());

fn hold<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Since when it was really looked at. `ran` does not count the time asleep, nor what the clock was put forward: that is a gap.
fn looked(last: u64, to: u64, ran: u64) -> u64 {
    // The seconds are rounded, and the clock is put right little by little.
    if to - last > ran + 10 { to - ran } else { last }
}

fn exists<'a>(d: &'a Desired, network: &str) -> Result<&'a Network> {
    d.network(network).ok_or_else(|| Error::invalid("There is no such network"))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Turn {
    pub network: String,
    pub on: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Asked {
    pub network: String,
}

impl<H: Host> Engine<H> {
    fn declared(&self) -> Result<Desired> {
        Ok(self.in_effect()?.map(|s| s.desired).unwrap_or_default())
    }

    /// The networks where it is on.
    pub fn seen_where(&self) -> Result<Vec<String>> {
        Ok(wanted(&self.dir)?.networks.into_keys().collect())
    }

    pub fn seen(&self, a: &Asked) -> Result<Seen> {
        let d = self.declared()?;
        exists(&d, &a.network)?;
        let _files = hold(&FILES);
        let told = told(&self.dir, &d, &a.network, (now() / DAY) as u32)?;
        Ok(Seen { fault: hold(&FAULT).clone().filter(|_| told.on), ..told })
    }

    /// With every line, and not only those that are shown.
    pub(crate) fn seen_whole(&self, d: &Desired, network: &str, today: u32) -> Result<Seen> {
        let _files = hold(&FILES);
        let s = whole(&self.dir, d, network, today)?;
        Ok(Seen { fault: hold(&FAULT).clone().filter(|_| s.on), ..s })
    }

    /// Off, what there is stays until its days pass or somebody deletes it.
    pub fn turn_seen(&self, t: &Turn) -> Result<Vec<String>> {
        let d = self.declared()?;
        if t.on {
            exists(&d, &t.network)?;
        }
        {
            let _files = hold(&FILES);
            std::fs::create_dir_all(folder(&self.dir))?;
            let mut w = wanted(&self.dir)?;
            if t.on {
                w.known.insert(t.network.clone());
            }
            match t.on {
                true => drop(w.networks.entry(t.network.clone()).or_insert_with(now)),
                false => drop(w.networks.remove(&t.network)),
            }
            write(&folder(&self.dir).join("wanted.json"), &w)?;
        }
        self.seen_where()
    }

    pub fn forget_seen(&self, a: &Asked) -> Result<Vec<String>> {
        // In the order of whoever writes: first what is looked at, then the files.
        let mut looking = hold(&LOOKING);
        // What the kernel has of the other networks is not lost for this one.
        if let Some(l) = looking.as_mut().filter(|l| l.last > 0) {
            self.note_seen(l)?;
        }
        let _files = hold(&FILES);
        forget(&self.dir, &[a.network.clone()].into())?;
        // What the kernel still has is of what was deleted.
        if let Some(l) = looking.as_mut() {
            l.networks.clear();
            l.last = 0;
        }
        Ok(wanted(&self.dir)?.networks.into_keys().collect())
    }

    /// Writes down what was seen since the last time.
    fn note_seen(&self, l: &mut Looking) -> Result<()> {
        let d = self.declared()?;
        let to = now();
        let members: Vec<_> = l.networks.iter().map(|n| d.network(n).map(|n| Members::of(&d, n)).unwrap_or_default()).collect();
        // One second more for what was rounded. Seen twice is better than never.
        let got = read(&self.host.seen()?, &members, l.at.elapsed().as_secs() + 1)?;
        let taps = self.host.read(&BTreeSet::new()).map(|x| x.1.in_use).unwrap_or_default();
        let _files = hold(&FILES);
        note(&self.dir, to, |all| {
            for ((n, m), got) in l.networks.iter().zip(&members).zip(got) {
                let k = all.entry(n.clone()).or_default();
                // With the clock put back, what was between is not known.
                if l.last < to {
                    k.watch(looked(l.last, to, l.at.elapsed().as_secs()), to);
                }
                k.full += u32::from(got.full);
                k.on.extend(m.cards.values().filter(|p| taps.contains(&p.tap())).map(|p| p.mac));
                k.add(got.lines, to, false);
                k.refuse(got.refused, to);
            }
        })?;
        (l.last, l.at) = (to, Instant::now());
        Ok(())
    }

    /// The conversations open before the first look would never seem new.
    fn begin_seen(&self, networks: Vec<String>, d: &Desired) -> Result<Looking> {
        let bridges: Vec<_> = networks.iter().filter_map(|n| Some(d.network(n)?.bridge())).collect();
        self.host.see(Some(&table(&bridges)))?;
        let l = Looking { networks, last: now(), at: Instant::now() };
        let everywhere: Vec<_> = d.networks.iter().map(|n| (n.name.clone(), Members::of(d, n))).collect();
        let open = self.host.open().map(|t| open(&t, &everywhere));
        let _files = hold(&FILES);
        note(&self.dir, l.last, |all| {
            for n in &l.networks {
                let k = all.entry(n.clone()).or_default();
                match &open {
                    Ok(o) => k.add(o.iter().filter(|(x, _)| x == n).map(|(_, l)| l.clone()).collect(), l.last, true),
                    Err(e) => {
                        eprintln!("WARNING: the connections that are already open cannot be read: {e}");
                        k.blind = true;
                    }
                }
            }
        })?;
        Ok(l)
    }

    /// One turn of the loop. Returns whether it is looking.
    pub fn look_seen(&self) -> Result<bool> {
        let d = self.declared()?;
        let on = {
            let _files = hold(&FILES);
            let mut w = wanted(&self.dir)?;
            let gone: BTreeSet<_> = w.known.iter().filter(|n| d.network(n).is_none()).cloned().collect();
            // Another network with the same name is not the same one. While the change can be undone, it may come back.
            if !gone.is_empty() && self.pending()?.is_none() {
                forget(&self.dir, &gone)?;
                w.known.retain(|n| !gone.contains(n));
                w.networks.retain(|n, _| !gone.contains(n));
                write(&folder(&self.dir).join("wanted.json"), &w)?;
            }
            w.networks.into_keys().filter(|n| d.network(n).is_some()).collect::<Vec<_>>()
        };
        let mut looking = hold(&LOOKING);
        let alive = self.host.sees();
        if let Some(l) = looking.as_mut() {
            let changed = l.networks != on;
            // If the table is gone, so is what it had since the last time, and that stays as a gap.
            if alive && l.last > 0 && (changed || l.at.elapsed() >= PERIOD) {
                self.note_seen(l)?;
            }
            if changed || !alive {
                *looking = None;
                self.host.see(None)?;
            }
        }
        if looking.is_none() && !on.is_empty() {
            *looking = Some(self.begin_seen(on, &d)?);
        }
        Ok(looking.is_some())
    }

    /// Before ending, what was seen in the last minutes.
    pub fn stop_seen(&self) {
        let mut looking = hold(&LOOKING);
        if let Some(l) = looking.as_mut().filter(|l| l.last > 0)
            && let Err(e) = self.note_seen(l)
        {
            eprintln!("WARNING: what was seen in the last minutes is lost: {e}");
        }
        *looking = None;
        let _ = self.host.see(None);
    }

    pub fn watch_seen(&self) {
        loop {
            let fault = self.look_seen().err().map(|e| format!("This node cannot note what is seen: {e}"));
            let wait = if fault.is_some() { 60 } else { 5 };
            let mut said = hold(&FAULT);
            if *said != fault {
                if let Some(f) = &fault {
                    eprintln!("WARNING: {f}");
                }
                *said = fault;
            }
            drop(said);
            std::thread::sleep(Duration::from_secs(wait));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn mac(i: u8) -> Mac {
        Mac([0x52, 0x54, 0, 0, 0, i])
    }

    /// `red` and `blue` have the same addresses. No declaration lets them, so it is not read as one: nothing here may
    /// take one for the other even so. The third machine of `red` is a router.
    fn desired() -> Desired {
        let net = |name: &str| json!({ "name": name, "kind": { "local": { "node": "a" } }, "cidrs": ["10.9.0.0/24"], "ipv6": { "cidr": "2001:db8:1::/64" } });
        let port = |vm: u8, net: &str, ip: u8| json!({ "vm": format!("vm-{vm}"), "network": net, "mac": mac(vm), "ips": [format!("10.9.0.{ip}")], "any_address": vm == 3 });
        serde_json::from_value(json!({
            "nodes": [{ "name": "a", "ip": "0.0.0.0" }], "networks": [net("red"), net("blue")],
            "ports": [port(1, "red", 1), port(2, "red", 2), port(3, "red", 3), port(4, "blue", 1)],
        })).unwrap()
    }

    fn members(n: &str) -> Members {
        let d = desired();
        Members::of(&d, d.network(n).unwrap())
    }

    fn set(name: &str, of: &[(u8, u8, &str, &str, Value, u64)]) -> Value {
        let elem: Vec<_> = of.iter().map(|(a, b, from, to, port, left)| json!({ "elem": { "val": { "concat": [mac(*a), mac(*b), from, to, port] }, "timeout": TIMEOUT, "expires": left } })).collect();
        json!({ "set": { "family": "bridge", "name": name, "table": TABLE, "elem": elem } })
    }

    #[test]
    fn the_time_asleep_was_not_looked_at() {
        assert_eq!((looked(1000, 1300, 300), looked(1000, 1302, 300), looked(1000, 1298, 300)), (1000, 1000, 1000));
        // Eight hours asleep, with five minutes awake after them.
        let from = looked(1000, 30_100, 300);
        assert_eq!(from, 29_800);
        let mut k = Kept { watched: vec![(400, 1000)], ..Kept::default() };
        k.watch(from, 30_100);
        assert_eq!(k.watched, [(400, 1000), (29_800, 30_100)]);
    }

    fn line(l: &(Who, Who, String)) -> String {
        let who = |w: &Who| w.card.map_or(w.ip.clone(), |c| format!("{}@{}", c.0[5], w.ip));
        format!("{} > {} {}", who(&l.0), who(&l.1), l.2)
    }

    #[test]
    fn who_called_whom_is_read_and_strangers_are_only_a_block() {
        let text = json!({ "nftables": [{ "metainfo": {} }, { "table": { "name": TABLE } },
            // The answer of 2 to 1; that of somebody outside through the router; and one from before.
            set("tcp4_0", &[(2, 1, "10.9.0.2", "10.9.0.1", json!(5432), 700), (3, 1, "198.51.100.77", "10.9.0.1", json!(443), 600), (2, 1, "10.9.0.2", "10.9.0.1", json!(22), 100)]),
            set("udp4_0", &[(1, 3, "10.9.0.1", "10.9.0.3", json!(53), 719)]), set("other4_0", &[(1, 2, "10.9.0.1", "10.9.0.2", json!("icmp"), 719)]),
            set("tcp6_0", &[(2, 1, "2001:db8:1::77", "2001:db8:1::5054:ff:fe00:1", json!(80), 719), (3, 2, "2001:db8:9:9::1", "2001:db8:1::2", json!(80), 719)]),
            // One that asked and passed, one that did not, and one of an earlier time.
            set("ask_tcp4_0", &[(1, 2, "10.9.0.1", "10.9.0.2", json!(5432), 700), (1, 2, "10.9.0.1", "10.9.0.2", json!(23), 700), (1, 2, "10.9.0.1", "10.9.0.2", json!(24), 100), (1, 2, "10.9.0.1", "10.9.0.2", json!(25), 700)]),
            set("pass_tcp4_0", &[(1, 2, "10.9.0.1", "10.9.0.2", json!(5432), 690), (1, 2, "10.9.0.1", "10.9.0.2", json!(25), 600)]),
            set("ask_udp4_0", &[(1, 3, "10.9.0.1", "10.9.0.3", json!(53), 719), (3, 2, "198.51.100.77", "10.9.0.2", json!(161), 719)]),
            set("tcp4_1", &[(4, 9, "10.9.0.1", "192.0.2.9", json!(25), 719)]),
        ] }).to_string();
        let got = read(&text, &[members("red"), members("blue")], 301).unwrap();
        assert_eq!(got[0].lines.iter().map(line).collect::<Vec<_>>(), [
            "1@10.9.0.1 > 198.51.100.0/24 tcp/443", "1@10.9.0.1 > 2@10.9.0.2 icmp", "1@10.9.0.1 > 2@10.9.0.2 tcp/5432", "1@10.9.0.1 > 3@10.9.0.3 udp/53",
            "1@2001:db8:1:0:5054:ff:fe00:1 > 2@2001:db8:1::77 tcp/80", "2@2001:db8:1::2 > 2001:db8:9::/48 tcp/80",
        ]);
        assert_eq!(got[1].lines.iter().map(line).collect::<Vec<_>>(), ["192.0.2.0/24 > 4@10.9.0.1 tcp/25"]);
        assert_eq!(got[0].refused.iter().map(line).collect::<Vec<_>>(), ["1@10.9.0.1 > 2@10.9.0.2 tcp/23", "1@10.9.0.1 > 2@10.9.0.2 tcp/25", "198.51.100.0/24 > 2@10.9.0.2 udp/161"]);
        assert!(got[1].refused.is_empty());
        for bad in ["", "{}", r#"{"nftables":[{"set":{"name":"tcp4_7"}}]}"#, r#"{"nftables":[{"set":{"name":"tcp4_0","elem":[{"elem":{"expires":700,"val":7}}]}}]}"#] {
            assert!(read(bad, &[members("red")], 301).is_err(), "{bad}");
        }
    }

    #[test]
    fn what_was_open_is_only_taken_when_it_is_known_where() {
        let l = |tcp: bool, from: &str, to: &str, port: u16| Open { tcp, from: from.parse().unwrap(), to: to.parse().unwrap(), port };
        // The last two, of the node itself, and of an address that two networks have.
        let those = [l(true, "10.9.0.2", "10.9.0.3", 5432), l(false, "10.9.0.2", "192.0.2.53", 53), l(false, "10.9.0.2", "10.9.0.3", 67), l(true, "192.0.2.1", "192.0.2.2", 443), l(true, "10.9.0.1", "192.0.2.2", 443)];
        let got = open(&those, &[("red".into(), members("red")), ("blue".into(), members("blue"))]);
        assert_eq!(got.iter().map(|(n, l)| format!("{n}: {}", line(l))).collect::<Vec<_>>(), ["red: 2@10.9.0.2 > 192.0.2.0/24 udp/53", "red: 2@10.9.0.2 > 3@10.9.0.3 tcp/5432"]);
    }

    struct Dir(PathBuf);
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn dir(name: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("oxhive-seen-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }

    #[test]
    fn days_add_up_and_what_was_not_seen_is_said() {
        let t = dir("days");
        let d = desired();
        let one = |s: &str| (Who { card: Some(mac(1)), ip: "10.9.0.1".into() }, Who { card: None, ip: "192.0.2.0/24".into() }, s.to_string());
        // Monday 30 November 2026 and the two days after it.
        let first = 20_787;
        for day in first..first + 3 {
            let start = u64::from(day) * DAY;
            // The last one, only for a while.
            for (from, to) in [(0, 40_000), (43_000, if day == first + 2 { 43_300 } else { DAY - 1 })] {
                note(&t.0, start + to, |all| {
                    let k = all.entry("red".into()).or_default();
                    k.watch(start + from, start + to);
                    k.on.insert(mac(1));
                    k.add(vec![one("tcp/443")], start + to, false);
                    if day == first {
                        k.add(vec![one("tcp/22")], start + to, true);
                    }
                }).unwrap();
            }
        }
        let s = told(&t.0, &d, "red", first + 2).unwrap();
        assert_eq!(s.days.iter().map(|x| (x.day - first, x.seconds, x.gaps.len())).collect::<Vec<_>>(), [(0, 83_399, 1), (1, 83_399, 1), (2, 40_300, 1)]);
        assert_eq!(s.lines.iter().map(|l| (l.service.as_str(), l.days, l.times, l.before)).collect::<Vec<_>>(), [("tcp/443", 3, 6, false), ("tcp/22", 1, 2, true)]);
        assert_eq!(s.lines[0].from_vm.as_deref(), Some("vm-1"));
        assert_eq!(s.missing, Missing { first_of_month: false, end_of_month: false, weekdays: vec![2, 3, 4, 5, 6] });
        assert_eq!(s.off.iter().map(|m| m.vm.clone().unwrap()).collect::<Vec<_>>(), ["vm-2", "vm-3"]);
        assert!(!s.on);
        // Only one day of the middle of a month.
        assert!(missing(&[Watched { day: 20_800, seconds: DAY, gaps: vec![], full: false, blind: false }]).first_of_month);

        // A file that a cut left in halves is a day that was not seen, and does not stop the rest.
        std::fs::write(file(&t.0, first + 1), "{\"red\":").unwrap();
        assert_eq!(told(&t.0, &d, "red", first + 2).unwrap().days.len(), 2);
        note(&t.0, u64::from(first + 1) * DAY + 9, |_| ()).unwrap();
        assert!(folder(&t.0).join(format!("{}.damaged", first + 1)).exists());
    }

    #[test]
    fn the_old_goes_away_and_so_does_what_takes_too_much() {
        let t = dir("trim");
        for day in 100..140 {
            note(&t.0, day * DAY, |all| { all.entry("red".into()).or_default(); }).unwrap();
        }
        let left = |t: &Dir| days(&t.0).iter().map(|d| d.0).collect::<Vec<_>>();
        assert_eq!(left(&t), (104..140).collect::<Vec<_>>());
        assert_eq!(wanted(&t.0).unwrap().trimmed, None);
        let each = days(&t.0)[0].1;
        trim(&t.0, 139, each * 3).unwrap();
        assert_eq!(left(&t), [137, 138, 139]);
        assert_eq!(wanted(&t.0).unwrap().trimmed, Some(136));
        trim(&t.0, 139, 0).unwrap();
        assert_eq!(left(&t), [139], "today stays");
    }

    #[test]
    fn the_table_decides_nothing_and_goes_with_whoever_holds_it() {
        let t = table(&["oxb-red".into(), "oxb-blue".into()]);
        assert!(!t.contains("drop") && !t.contains("reject") && t.contains("flags owner") && t.contains("policy accept"));
        assert!(t.lines().all(|l| l.starts_with("add ") && l.contains(TABLE)));
        assert_eq!(t.matches("add set").count(), 28);
        let at = |s: &str| t.find(s).unwrap();
        assert!(at("add set bridge oxhive_seen ask_udp4_0") < at("add set bridge oxhive_seen udp4_0") && at("ask_tcp4_0 {") < at("pass_tcp4_0 {"), "those before are read first");
    }
}
