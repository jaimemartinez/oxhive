//! What crosses the node and another firewall may stop. A packet that goes through the node is asked
//! about by every firewall there is, and one that says no is enough: that ours say yes does not help.
//!
//! It only reads. Its rules are followed as the kernel would with a new connection of ours and with
//! its answer. What a rule asks and is not known here is neither yes nor no, and that is what is said.

use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;

/// Of the containers behind NAT, by `oxhive-box`.
const BOXES: &str = "oxc-";
const OURS: &str = "oxhive_";

/// Something of ours that goes from some cards to others through the node.
#[derive(Clone, Debug, PartialEq)]
pub struct Way {
    pub kind: Kind,
    pub from: String,
    pub to: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    /// The way out of the containers behind NAT.
    Boxes,
    /// Their ports that anybody may use.
    Published,
    Door,
    /// Inside a switch, only while `br_netfilter` shows that traffic to the firewall of addresses.
    Switch,
}

/// What is looked at each time. If it is the same, nobody has to look at the firewalls again.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Paths(pub Vec<Way>);

/// For the page: once for the whole node.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Crossing {
    /// Whether it is known that it stops it, or only that it may.
    pub sure: bool,
    pub text: String,
    /// To let through what is ours, as they are typed in the node.
    pub lines: Vec<String>,
    /// To see it with one's own eyes.
    pub look: String,
}

/// The names of the cards that are there, the one that leads out, and the rest as it is.
pub fn paths(links: &[String], out: Option<&str>, published: bool, bridged: bool) -> Paths {
    let first = |p: &str| links.iter().find(|l| l.starts_with(p)).cloned();
    let mut all = Vec::new();
    if let (Some(card), Some(out)) = (first(BOXES), out) {
        all.push(Way { kind: Kind::Boxes, from: card.clone(), to: out.into() });
        all.extend(published.then(|| Way { kind: Kind::Published, from: out.into(), to: card }));
    }
    if let (Some(door), Some(far)) = (first(crate::door::LINK), first(crate::model::DOOR_FAR)) {
        all.push(Way { kind: Kind::Door, from: door, to: far });
    }
    if let Some(b) = first(crate::model::BRIDGE).filter(|_| bridged) {
        all.push(Way { kind: Kind::Switch, from: b.clone(), to: b });
    }
    Paths(all)
}

/// What each firewall answers. They are sets: with a rule that is not understood there are two.
const PASS: u8 = 1;
const STOP: u8 = 2;
/// It says nothing, and whoever called goes on.
const BACK: u8 = 4;

#[derive(Clone, Copy, PartialEq)]
enum Fits {
    Yes,
    No,
    Unknown,
}
use Fits::{No, Unknown, Yes};

impl Fits {
    fn of(b: bool) -> Self {
        if b { Yes } else { No }
    }
    fn not(self) -> Self {
        match self {
            Yes => No,
            No => Yes,
            Unknown => Unknown,
        }
    }
    fn and(self, o: Self) -> Self {
        match (self, o) {
            (No, _) | (_, No) => No,
            (Yes, Yes) => Yes,
            _ => Unknown,
        }
    }
}

/// The first of a connection of TCP, or one of its answers.
struct Packet<'a> {
    from: &'a str,
    to: &'a str,
    first: bool,
    /// Sent here by a rule that changed its destination.
    published: bool,
}

enum Then {
    Pass,
    Stop,
    Back,
    /// To a chain, and whether it comes back here.
    Go(String, bool),
    /// It writes it down, counts it or marks it, and goes on.
    On,
}

type Rule = (Vec<Test>, Then);

#[derive(Clone)]
enum Test {
    From(Vec<String>, bool),
    To(Vec<String>, bool),
    State(Vec<String>, bool),
    /// That it is TCP, of IPv4.
    Known(bool),
    Unknown,
}

fn same(pattern: &str, name: &str) -> bool {
    match pattern.strip_suffix(['+', '*']) {
        Some(p) => name.starts_with(p),
        None => pattern == name,
    }
}

impl Test {
    fn fits(&self, p: &Packet) -> Fits {
        let turn = |f: Fits, not: &bool| if *not { f.not() } else { f };
        match self {
            Self::From(all, not) => turn(Fits::of(all.iter().any(|x| same(x, p.from))), not),
            Self::To(all, not) => turn(Fits::of(all.iter().any(|x| same(x, p.to))), not),
            Self::State(all, not) => {
                let is = |s: &String| match s.to_ascii_lowercase().as_str() {
                    "new" => p.first,
                    "established" => !p.first,
                    "dnat" => p.published,
                    _ => false,
                };
                turn(Fits::of(all.iter().any(is)), not)
            }
            Self::Known(yes) => Fits::of(*yes),
            Self::Unknown => Unknown,
        }
    }
}

struct Chain {
    rules: Vec<Rule>,
    /// Only of those that the kernel calls: what it does at its end.
    end: Option<Then>,
}

/// One table of a firewall.
struct Table {
    chains: BTreeMap<String, Chain>,
}

impl Table {
    fn walk(&self, name: &str, p: &Packet, depth: u8) -> u8 {
        let Some(c) = self.chains.get(name).filter(|_| depth < 20) else { return PASS | STOP | BACK };
        let mut out = 0;
        for (tests, then) in &c.rules {
            let fits = tests.iter().fold(Yes, |f, t| f.and(t.fits(p)));
            if fits == No {
                continue;
            }
            let mut goes_on = fits == Unknown;
            match then {
                Then::Pass => out |= PASS,
                Then::Stop => out |= STOP,
                Then::Back => out |= BACK,
                Then::On => goes_on = true,
                Then::Go(to, back) => {
                    let said = self.walk(to, p, depth + 1);
                    out |= said & (PASS | STOP);
                    if said & BACK != 0 {
                        if *back { goes_on = true } else { out |= BACK }
                    }
                }
            }
            if !goes_on {
                return self.ended(c, out);
            }
        }
        self.ended(c, out | BACK)
    }

    fn ended(&self, c: &Chain, out: u8) -> u8 {
        match &c.end {
            Some(end) if out & BACK != 0 => (out & !BACK) | if matches!(end, Then::Stop) { STOP } else { PASS },
            _ => out,
        }
    }

    /// The new one and its answer have to get through.
    fn says(&self, w: &Way) -> u8 {
        let published = w.kind == Kind::Published;
        let there = Packet { from: &w.from, to: &w.to, first: true, published };
        let back = Packet { from: &w.to, to: &w.from, first: false, published };
        let of = |p: &Packet| self.chains.iter().filter(|(_, c)| c.end.is_some()).map(|(n, _)| self.walk(n, p, 0)).collect::<Vec<_>>();
        let all = [of(&there), of(&back)].concat();
        // One that surely says no is enough. If not, one that may.
        if all.contains(&STOP) { STOP } else { all.iter().fold(PASS, |a, x| a | x & STOP) }
    }
}

/// Words of a line of `iptables-save`, where what is between quotes is one.
fn words(line: &str) -> Vec<String> {
    let (mut out, mut now, mut quoted, mut some, mut chars) = (vec![], String::new(), false, false, line.chars());
    while let Some(c) = chars.next() {
        match c {
            '\\' if quoted => now.extend(chars.next()),
            '"' => (quoted, some) = (!quoted, true),
            ' ' if !quoted => {
                if some || !now.is_empty() {
                    out.push(std::mem::take(&mut now));
                }
                some = false;
            }
            c => now.push(c),
        }
    }
    if some || !now.is_empty() {
        out.push(now);
    }
    out
}

/// What `iptables-save` writes, of the tables that can say no.
fn saved(text: &str) -> Vec<(String, Table)> {
    let mut out: Vec<(String, Table)> = Vec::new();
    for line in text.lines() {
        if let Some(name) = line.strip_prefix('*') {
            out.push((name.into(), Table { chains: BTreeMap::new() }));
        }
        let Some((_, t)) = out.last_mut() else { continue };
        if let Some((name, rest)) = line.strip_prefix(':').and_then(|l| l.split_once(' ')) {
            let end = (name == "FORWARD").then(|| if rest.starts_with("DROP") { Then::Stop } else { Then::Pass });
            t.chains.insert(name.into(), Chain { rules: vec![], end });
        }
        let w = words(line);
        if w.first().is_some_and(|x| x == "-A") && w.len() > 2 {
            // The chains are all named before the first rule.
            let rule = saved_rule(&w[2..], |x| t.chains.contains_key(x));
            if let Some(c) = t.chains.get_mut(&w[1]) {
                c.rules.push(rule);
            }
        }
    }
    out.retain(|(n, t)| n != "nat" && t.chains.contains_key("FORWARD"));
    out
}

fn saved_rule(w: &[String], chain: impl Fn(&str) -> bool) -> Rule {
    let (mut tests, mut then, mut not, mut i) = (vec![], Then::On, false, 0);
    let list = |s: &String| s.split(',').map(String::from).collect::<Vec<_>>();
    while i < w.len() {
        let value = w.get(i + 1).cloned().unwrap_or_default();
        i += 2;
        match w[i - 2].as_str() {
            "!" => {
                not = true;
                i -= 1;
                continue;
            }
            "-i" => tests.push(Test::From(vec![value], not)),
            "-o" => tests.push(Test::To(vec![value], not)),
            "-p" => tests.push(Test::Known(["tcp", "all"].contains(&value.as_str()) != not)),
            "--ctstate" | "--state" => tests.push(Test::State(list(&value), not)),
            "-m" | "--comment" => {}
            "-s" | "-d" if value == "0.0.0.0/0" => {}
            "-j" | "-g" => {
                then = match value.as_str() {
                    "ACCEPT" => Then::Pass,
                    "DROP" | "REJECT" => Then::Stop,
                    "RETURN" => Then::Back,
                    x if chain(x) => Then::Go(x.into(), w[i - 2] == "-j"),
                    // A program decides, and what it will answer is not written here.
                    "NFQUEUE" | "QUEUE" => Then::Go(String::new(), true),
                    _ => Then::On,
                };
                // The rest are its own settings.
                break;
            }
            // How it is asked is not known, nor how many words it takes: from here on it may be anything.
            _ => {
                tests.push(Test::Unknown);
                i -= 1;
            }
        }
        not = false;
    }
    (tests, then)
}

/// The tables of `nft -j list ruleset` that are of others and look at what crosses.
fn native(v: &Value, skip: impl Fn(&str, &str) -> bool) -> Vec<((String, String), Table)> {
    let mut all: BTreeMap<(String, String), Table> = BTreeMap::new();
    let key = |x: &Value| Some((x["family"].as_str()?.to_string(), x["table"].as_str()?.to_string()));
    for o in v["nftables"].as_array().into_iter().flatten() {
        if let Some((k, name)) = key(&o["chain"]).zip(o["chain"]["name"].as_str()) {
            let forward = o["chain"]["hook"] == "forward";
            let end = forward.then(|| if o["chain"]["policy"] == "drop" { Then::Stop } else { Then::Pass });
            all.entry(k).or_insert_with(|| Table { chains: BTreeMap::new() }).chains.insert(name.into(), Chain { rules: vec![], end });
        } else if let Some((k, name)) = key(&o["rule"]).zip(o["rule"]["chain"].as_str())
            && let Some(c) = all.get_mut(&k).and_then(|t| t.chains.get_mut(name))
        {
            c.rules.extend(native_rules(o["rule"]["expr"].as_array().map_or(&[][..], |x| &x[..])));
        }
    }
    let mine = |(family, table): &(String, String)| ["ip", "inet"].contains(&family.as_str()) && !table.starts_with(OURS) && !skip(family, table);
    all.into_iter().filter(|(k, t)| mine(k) && t.chains.values().any(|c| c.end.is_some())).collect()
}

/// Names, if that is what there is: a set with a name of its own, or ranges, are not.
fn names(v: &Value) -> Option<Vec<String>> {
    match v {
        Value::String(s) if !s.starts_with('@') => Some(vec![s.clone()]),
        Value::Array(a) => a.iter().map(|x| x.as_str().map(String::from)).collect(),
        Value::Object(o) => names(o.get("set")?),
        _ => None,
    }
}

/// What a comparison looks at, if it is something that is known of the packet.
fn looks(left: &Value, right: &Value, not: bool) -> Test {
    let Some(all) = names(right) else { return Test::Unknown };
    match (left["meta"]["key"].as_str(), left["ct"]["key"].as_str()) {
        (Some("iifname" | "iif"), _) => Test::From(all, not),
        (Some("oifname" | "oif"), _) => Test::To(all, not),
        (Some("l4proto"), _) => Test::Known(all.iter().any(|x| x == "tcp") != not),
        (Some("nfproto"), _) => Test::Known(all.iter().any(|x| x == "ipv4") != not),
        (_, Some("state" | "status")) => Test::State(all, not),
        _ => Test::Unknown,
    }
}

fn verdict(e: &Value) -> Option<Then> {
    let (k, v) = e.as_object()?.iter().next()?;
    let to = || v["target"].as_str().unwrap_or_default().to_string();
    Some(match k.as_str() {
        "accept" => Then::Pass,
        "drop" | "reject" => Then::Stop,
        "return" => Then::Back,
        "jump" => Then::Go(to(), true),
        "goto" => Then::Go(to(), false),
        "queue" => Then::Go(String::new(), true),
        _ => return None,
    })
}

/// A map gives one for each of its entries.
fn native_rules(exprs: &[Value]) -> Vec<Rule> {
    let one = |e: &Value| -> Option<Test> {
        if let Some(m) = e.get("match") {
            let six = m["left"]["payload"]["protocol"] == "ip6";
            return Some(if six { Test::Known(false) } else { looks(&m["left"], &m["right"], m["op"] == "!=") });
        }
        // These let every packet go on.
        let silent = ["counter", "log", "mangle"].iter().any(|k| e.get(k).is_some());
        (!silent).then_some(Test::Unknown)
    };
    let before = |n: usize| exprs[..n].iter().filter_map(one).collect::<Vec<_>>();
    for (n, e) in exprs.iter().enumerate() {
        if let Some(then) = verdict(e) {
            return vec![(before(n), then)];
        }
        if let Some(map) = e.get("vmap") {
            let Some(all) = map["data"]["set"].as_array() else { return vec![(vec![Test::Unknown], Then::Go(String::new(), true))] };
            let entry = |x: &Value| Some(([before(n), vec![looks(&map["key"], &x[0], false)]].concat(), verdict(&x[1])?));
            return all.iter().filter_map(entry).collect();
        }
    }
    vec![]
}

/// Everything that was read, as the programs wrote it.
#[derive(Clone, Debug, Default)]
pub struct Read {
    /// `nft -j list ruleset`.
    pub ruleset: String,
    /// `iptables-nft-save`, if the node has it.
    pub iptables: Option<String>,
    /// There is a table of the iptables of before, which `nft` does not see. With what it says, if it could be read.
    pub legacy: Option<Option<String>>,
}

pub fn judge(ways: &Paths, read: &Read) -> Option<Crossing> {
    if ways.0.is_empty() {
        return None;
    }
    let mut tables: Vec<(String, String, Table)> = vec![];
    let ours_too = |name: &str| ["filter", "mangle", "raw", "security", "nat"].contains(&name);
    for (text, program) in [(read.iptables.as_deref(), "iptables"), (read.legacy.as_ref().and_then(|l| l.as_deref()), "iptables-legacy")] {
        for (name, t) in saved(text.unwrap_or_default()) {
            tables.push((program.into(), format!("sudo {program} -t {name} -vnL FORWARD"), t));
        }
    }
    let v = serde_json::from_str(&read.ruleset).unwrap_or(Value::Null);
    for ((family, name), t) in native(&v, |family, name| family == "ip" && ours_too(name) && read.iptables.is_some()) {
        tables.push((name.clone(), format!("sudo nft list table {family} {name}"), t));
    }

    let mut stopped: Vec<(Kind, bool)> = vec![];
    let mut who: Vec<(&'static str, &str)> = vec![];
    for (name, look, t) in &tables {
        for w in &ways.0 {
            let said = t.says(w);
            if said & STOP == 0 {
                continue;
            }
            stopped.push((w.kind, said == STOP));
            let has = |p: &str| t.chains.keys().any(|c| c.starts_with(p));
            let one = match name.as_str() {
                "firewalld" => "firewalld",
                _ if has("DOCKER-USER") => "Docker",
                _ if has("ufw-") => "ufw",
                _ => "another firewall",
            };
            if !who.iter().any(|(_, l)| *l == look.as_str()) {
                who.push((one, look.as_str()));
            }
        }
    }
    // One that is there and says nothing that can be read may say no.
    let hidden = read.legacy == Some(None);
    if stopped.is_empty() && !hidden {
        return None;
    }
    let sure = stopped.iter().any(|(_, sure)| *sure);
    let mut kinds: Vec<Kind> = stopped.iter().filter(|(_, s)| *s == sure).map(|(k, _)| *k).collect();
    if stopped.is_empty() {
        kinds = ways.0.iter().map(|w| w.kind).collect();
    }
    kinds.sort();
    kinds.dedup();
    let what: Vec<&str> = kinds.iter().map(|k| match k {
        Kind::Boxes => "the way out of the containers with NAT",
        Kind::Published => "their published ports",
        Kind::Door => "remote access",
        Kind::Switch => "the traffic between the machines of a network",
    }).collect();
    let mut by: Vec<&str> = who.iter().map(|(w, _)| *w).collect();
    by.dedup();
    let named = by.iter().any(|w| *w != "another firewall");
    let by = if who.is_empty() { "The iptables of before (iptables-legacy)".into() } else if named { by.join(" and ") } else { "Another firewall of this node".to_string() };
    let mut text = format!("{by} {} {}. Oxhive does not change it", if sure { "stops" } else { "may stop" }, list(&what));
    if hidden && !who.is_empty() {
        text += ". There are also rules in iptables-legacy, which cannot be read from here";
    }
    let lines = who.iter().map(|(w, _)| *w).collect::<std::collections::BTreeSet<_>>().into_iter().flat_map(|w| lines(w, &kinds)).collect();
    let look = who.first().map_or("sudo iptables-legacy -vnL FORWARD".to_string(), |(_, l)| l.to_string());
    Some(Crossing { sure, text, lines, look })
}

/// What was found, and with what.
#[derive(Debug)]
pub struct Known {
    of: (Vec<String>, Option<String>, bool, Option<u32>, String),
    at: std::time::Instant,
    found: Option<Crossing>,
}

/// The iptables of before does not tell when it changes, so it is read again after this.
#[cfg(target_os = "linux")]
const AGAIN: std::time::Duration = std::time::Duration::from_secs(60);

/// It only starts programs when the cards or the rules are no longer those of the last time.
#[cfg(target_os = "linux")]
pub(crate) fn now(last: &std::sync::Mutex<Option<Known>>) -> Option<Crossing> {
    use crate::host::linux::exec;
    use std::fs::read_to_string;
    let mut links: Vec<String> = std::fs::read_dir("/sys/class/net").ok()?.flatten().filter_map(|e| e.file_name().into_string().ok()).filter(|n| n.starts_with("ox")).collect();
    links.sort();
    let out = read_to_string("/proc/net/route").ok().and_then(|t| way_out(&t));
    let bridged = read_to_string("/proc/sys/net/bridge/bridge-nf-call-iptables").is_ok_and(|s| s.trim() == "1");
    let before = read_to_string("/proc/net/ip_tables_names").unwrap_or_default();
    let of = (links, out, bridged, generation(), before);
    let mut last = last.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(k) = last.as_ref().filter(|k| k.of == of && of.3.is_some() && (of.4.is_empty() || k.at.elapsed() < AGAIN)) {
        return k.found.clone();
    }
    let (links, out, bridged, _, before) = &of;
    let mut found = None;
    if !paths(links, out.as_deref(), true, *bridged).0.is_empty() {
        // One that cannot be read is not one that lets everything through.
        let ruleset = exec("nft", &["-j", "list", "ruleset"], "").ok()?;
        let published = ruleset.contains("dnat") && serde_json::from_str(&ruleset).is_ok_and(|v| opens(&v));
        let old = before.lines().any(|l| ["filter", "mangle", "security"].contains(&l.trim()));
        let read = Read {
            iptables: exec("iptables-nft-save", &[], "").ok(),
            legacy: old.then(|| exec("iptables-legacy-save", &[], "").ok()),
            ruleset,
        };
        found = judge(&paths(links, out.as_deref(), published, *bridged), &read);
    }
    *last = Some(Known { of, at: std::time::Instant::now(), found: found.clone() });
    found
}

/// A number that the kernel changes with each change of its rules.
#[cfg(target_os = "linux")]
fn generation() -> Option<u32> {
    use crate::netlink::{Socket, With, attrs};
    // NFT_MSG_GETGEN, with the header that all of them have.
    let (answers, _) = Socket::open(With::Filter).ok()?.ask(10 << 8 | 16, 0, &[0; 4]).ok()?;
    let id = answers.first()?.get(4..)?;
    attrs(id).into_iter().find(|(k, _)| *k == 1).and_then(|(_, v)| Some(u32::from_be_bytes(v.try_into().ok()?)))
}

/// The card of the way out, as `/proc/net/route` says it.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn way_out(text: &str) -> Option<String> {
    let rows = text.lines().skip(1).map(|l| l.split_whitespace().collect::<Vec<_>>());
    rows.filter(|r| r.len() > 7 && r[1] == "00000000" && r[7] == "00000000").min_by_key(|r| r[6].parse().unwrap_or(u32::MAX)).map(|r| r[0].into())
}

/// Whether some container has a port for everybody.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn opens(v: &Value) -> bool {
    let rules = v["nftables"].as_array().into_iter().flatten().map(|o| &o["rule"]);
    let mut arrive = rules.filter(|r| r["chain"] == "arrive" && r["table"].as_str().is_some_and(|t| t.starts_with("oxhive_box")));
    arrive.any(|r| r["expr"].as_array().into_iter().flatten().any(|e| e.get("dnat").is_some()))
}

fn list(all: &[&str]) -> String {
    match all {
        [first @ .., last] if !first.is_empty() => format!("{} and {last}", first.join(", ")),
        _ => all.concat(),
    }
}

/// For each firewall, how it is told to let through what is ours. The trial of `other-firewalls` types them on real ones.
fn lines(who: &str, kinds: &[Kind]) -> Vec<String> {
    let has = |k: Kind| kinds.contains(&k);
    let (boxes, published) = (has(Kind::Boxes), has(Kind::Published));
    let mut out = vec![];
    match who {
        "Docker" => {
            let mut one = |x: &str| out.push(format!("sudo iptables -I DOCKER-USER {x} -j ACCEPT"));
            if boxes || published {
                one("-i oxc-+");
                one("-o oxc-+");
            }
            if has(Kind::Door) {
                one("-i oxw-door");
                one("-o oxw-door");
            }
            if has(Kind::Switch) {
                one("-i oxb-+ -o oxb-+");
            }
        }
        "ufw" => {
            let mut one = |x: &str| out.push(format!("sudo ufw route allow {x}"));
            if boxes {
                one("in on oxc-+");
            }
            if published {
                one("out on oxc-+");
            }
            if has(Kind::Door) {
                one("in on oxw-door");
            }
            if has(Kind::Switch) {
                one("in on oxb-+ out on oxb-+");
            }
        }
        "firewalld" => {
            // A zone of their own only opens the way through. The trusted one would open the node to them.
            let mut one = |x: String| out.push(format!("sudo firewall-cmd --permanent {x}"));
            one("--new-zone=oxhive".into());
            let cards = [(boxes || published, "oxc-+"), (has(Kind::Door), "oxw-door"), (has(Kind::Switch), "oxb-+")];
            cards.iter().filter(|(yes, _)| *yes).for_each(|(_, card)| one(format!("--zone=oxhive --add-interface={card}")));
            for x in ["--new-policy=oxhive-through", "--policy=oxhive-through --add-ingress-zone=oxhive", "--policy=oxhive-through --add-egress-zone=ANY", "--policy=oxhive-through --set-target=ACCEPT"] {
                one(x.into());
            }
            out.push("sudo firewall-cmd --reload".into());
        }
        _ => {}
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Taken from a real node with `ufw enable` and nothing else.
    const UFW: &str = include_str!("../tests/firewalls/ufw.txt");
    /// In the shape in which Docker leaves its own.
    const DOCKER: &str = "*filter\n:INPUT ACCEPT [0:0]\n:FORWARD DROP [0:0]\n:OUTPUT ACCEPT [0:0]\n:DOCKER - [0:0]\n:DOCKER-BRIDGE - [0:0]\n:DOCKER-CT - [0:0]\n:DOCKER-FORWARD - [0:0]\n:DOCKER-USER - [0:0]\n\
        -A FORWARD -j DOCKER-USER\n-A FORWARD -j DOCKER-FORWARD\n-A DOCKER ! -i docker0 -o docker0 -j DROP\n-A DOCKER-BRIDGE -o docker0 -j DOCKER\n\
        -A DOCKER-CT -o docker0 -m conntrack --ctstate RELATED,ESTABLISHED -j ACCEPT\n-A DOCKER-FORWARD -j DOCKER-CT\n-A DOCKER-FORWARD -j DOCKER-BRIDGE\n-A DOCKER-FORWARD -i docker0 -j ACCEPT\nCOMMIT\n";

    fn all() -> Paths {
        let links = ["oxb-lan", "oxc-7", "oxs-home", "oxw-door"].map(String::from);
        paths(&links, Some("eth0"), true, true)
    }

    fn with(iptables: &str) -> Read {
        Read { ruleset: "{}".into(), iptables: Some(iptables.into()), legacy: None }
    }

    /// The same firewall with rules that let through at the end of a chain.
    fn typed(text: &str, chain: &str, rules: &[&str]) -> String {
        let new: String = rules.iter().map(|r| format!("-A {chain} {r} -j ACCEPT\n")).collect();
        text.replacen("COMMIT", &format!("{new}COMMIT"), 1)
    }

    #[test]
    fn it_is_only_told_if_something_of_ours_crosses() {
        assert_eq!(judge(&paths(&["oxb-lan".into()], Some("eth0"), false, false), &with(UFW)), None);
        assert_eq!(judge(&paths(&["oxw-door".into()], Some("eth0"), false, false), &with(UFW)), None, "without the other end there is no way");
        assert_eq!(judge(&all(), &with("*filter\n:FORWARD ACCEPT [0:0]\nCOMMIT\n")), None);
        assert_eq!(judge(&all(), &Read::default()), None);
    }

    #[test]
    fn ufw_stops_it_until_its_lines_are_typed() {
        let c = judge(&all(), &with(UFW)).unwrap();
        assert!(c.sure, "{c:?}");
        assert_eq!(c.text, "ufw stops the way out of the containers with NAT, their published ports, remote access and the traffic between the machines of a network. Oxhive does not change it");
        assert_eq!(c.lines, ["in on oxc-+", "out on oxc-+", "in on oxw-door", "in on oxb-+ out on oxb-+"].map(|x| format!("sudo ufw route allow {x}")));
        // This is what each of them leaves.
        let mut open = vec!["-i oxc-+", "-o oxc-+", "-i oxw-door", "-i oxb-+ -o oxb-+"];
        assert_eq!(judge(&all(), &with(&typed(UFW, "ufw-user-forward", &open))), None);
        open.remove(2);
        let c = judge(&all(), &with(&typed(UFW, "ufw-user-forward", &open))).unwrap();
        assert_eq!((c.sure, c.lines), (true, vec!["sudo ufw route allow in on oxw-door".to_string()]));
    }

    #[test]
    fn docker_stops_it_until_its_lines_are_typed() {
        let c = judge(&all(), &with(DOCKER)).unwrap();
        assert!(c.sure && c.text.starts_with("Docker stops the way out"), "{c:?}");
        assert_eq!(c.look, "sudo iptables -t filter -vnL FORWARD");
        let rules: Vec<_> = c.lines.iter().map(|l| l.strip_prefix("sudo iptables -I DOCKER-USER ").unwrap().strip_suffix(" -j ACCEPT").unwrap()).collect();
        assert_eq!(judge(&all(), &with(&typed(DOCKER, "DOCKER-USER", &rules))), None);
        // Only the way there is not enough: the answers do not come back.
        assert!(judge(&all(), &with(&typed(DOCKER, "DOCKER-USER", &["-i oxc-+"]))).unwrap().sure);
    }

    #[test]
    fn what_is_not_understood_is_only_that_it_may() {
        let maybe = |rule: &str| judge(&all(), &with(&format!("*filter\n:FORWARD DROP [0:0]\n-A FORWARD {rule}\nCOMMIT\n"))).unwrap();
        assert!(!maybe("-m set --match-set good src -j ACCEPT").sure);
        assert!(!maybe("-s 192.0.2.0/24 -j ACCEPT").sure);
        assert!(!maybe("-j NFQUEUE --queue-num 0").sure);
        // Of others, or that decides nothing: it changes nothing.
        assert!(maybe("-i eth7 -m set --match-set good src -j ACCEPT").sure);
        assert!(maybe("-m comment --comment \"-j ACCEPT\" -j LOG --log-prefix \"in ACCEPT \"").sure);
        assert!(maybe("-p udp -m udp --dport 53 -j ACCEPT").sure);
        let c = maybe("-s 192.0.2.0/24 -j ACCEPT");
        assert!(c.text.starts_with("Another firewall of this node may stop") && c.lines.is_empty(), "{c:?}");
    }

    #[test]
    fn the_iptables_of_before_is_told_even_if_it_cannot_be_read() {
        let mut r = Read { legacy: Some(None), ..with("") };
        let c = judge(&all(), &r).unwrap();
        assert!(!c.sure && c.text.contains("iptables-legacy") && c.look.contains("iptables-legacy"), "{c:?}");
        r.legacy = Some(Some(DOCKER.into()));
        assert!(judge(&all(), &r).unwrap().sure);
        r.legacy = Some(Some("*filter\n:FORWARD ACCEPT [0:0]\nCOMMIT\n".into()));
        assert_eq!(judge(&all(), &r), None);
    }

    /// The final `reject` of a chain whose policy is to accept, as in firewalld.
    #[test]
    fn the_tables_of_nft_are_followed_too() {
        let chain = |name: &str, hook: bool| if hook { json!({ "chain": { "family": "inet", "table": "firewalld", "name": name, "hook": "forward", "policy": "accept" } }) } else { json!({ "chain": { "family": "inet", "table": "firewalld", "name": name } }) };
        let rule = |chain: &str, expr: Value| json!({ "rule": { "family": "inet", "table": "firewalld", "chain": chain, "expr": expr } });
        let is = |left: Value, right: Value| json!({ "match": { "op": "==", "left": left, "right": right } });
        let (state, status, from) = (json!({ "ct": { "key": "state" } }), json!({ "ct": { "key": "status" } }), json!({ "meta": { "key": "iifname" } }));
        let set = |open: Option<&str>| {
            let mut all = vec![chain("filter_FORWARD", true), chain("zones", false),
                rule("filter_FORWARD", json!([is(state.clone(), json!({ "set": ["established", "related"] })), { "accept": null }])),
                rule("filter_FORWARD", json!([is(status.clone(), json!("dnat")), { "accept": null }])),
                rule("filter_FORWARD", json!([{ "vmap": { "key": state.clone(), "data": { "set": [["invalid", { "drop": null }]] } } }])),
                rule("filter_FORWARD", json!([{ "jump": { "target": "zones" } }])),
                rule("filter_FORWARD", json!([{ "reject": { "type": "icmpx", "expr": "admin-prohibited" } }]))];
            all.extend(open.map(|o| rule("zones", json!([is(from.clone(), json!(o)), { "accept": null }]))));
            Read { ruleset: json!({ "nftables": all }).to_string(), ..Read::default() }
        };
        let c = judge(&all(), &set(None)).unwrap();
        assert!(c.sure && c.text.starts_with("firewalld stops the way out of the containers with NAT, remote access"), "{c:?}");
        assert_eq!(c.look, "sudo nft list table inet firewalld");
        assert_eq!(judge(&all(), &set(Some("oxc-*"))).unwrap().text.matches("containers").count(), 0);
        assert_eq!(judge(&all(), &set(Some("ox*"))), None);
        // Ours never are another firewall.
        let ours = set(None).ruleset.replace("firewalld", "oxhive_door");
        assert_eq!(judge(&all(), &Read { ruleset: ours, ..Read::default() }), None);
    }

    #[test]
    fn the_way_out_is_the_one_that_counts_first() {
        let t = "Iface\tDestination\tGateway\tFlags\tRefCnt\tUse\tMetric\tMask\tMTU\tWindow\tIRTT\nwlan0\t00000000\t0100000A\t0003\t0\t0\t600\t00000000\t0\t0\t0\neth0\t00000000\t0100000A\t0003\t0\t0\t100\t00000000\t0\t0\t0\neth0\t0000000A\t00000000\t0001\t0\t0\t100\t00FFFFFF\t0\t0\t0\n";
        assert_eq!(way_out(t).as_deref(), Some("eth0"));
        assert_eq!(way_out(""), None);
    }
}
