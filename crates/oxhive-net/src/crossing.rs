//! What crosses the node, or ends in a service of it, and another firewall may stop. Each firewall
//! is asked about every packet, and one that says no is enough: that ours say yes does not help.
//!
//! It only reads. Its rules are followed as the kernel would with a new connection of ours and with
//! its answer. What a rule asks and is not known here is neither yes nor no, and that is what is said.

use crate::front::Served;
use crate::model::Cidr;
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::net::Ipv4Addr;

/// Of the containers behind NAT, by `oxhive-box`.
const BOXES: &str = "oxc-";
const OURS: &str = "oxhive_";

/// Something of ours that goes from some cards to others through the node. The node itself has no name.
#[derive(Clone, Debug, PartialEq)]
pub struct Way {
    pub kind: Kind,
    pub from: String,
    pub to: String,
    pub talk: Talk,
}

/// Who calls whom, and at which port. What is not known is empty: a rule that asks for it may be about this or not.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Talk {
    pub who: Vec<Cidr>,
    pub whom: Vec<Cidr>,
    pub port: Option<u16>,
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
    /// The services of several machines: they end in the node, which calls the machines.
    Front,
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

/// The names of the cards that are there, the one that leads out, the rest as it is, and the services of this node.
pub fn paths(links: &[String], out: Option<&str>, published: bool, bridged: bool, services: &[Served]) -> Paths {
    let first = |p: &str| links.iter().find(|l| l.starts_with(p)).cloned();
    let mut all = Vec::new();
    if let (Some(card), Some(out)) = (first(BOXES), out) {
        all.push(Way { kind: Kind::Boxes, from: card.clone(), to: out.into(), talk: Talk::default() });
        all.extend(published.then(|| Way { kind: Kind::Published, from: out.into(), to: card, talk: Talk::default() }));
    }
    if let (Some(door), Some(far)) = (first(crate::door::LINK), first(crate::model::DOOR_FAR)) {
        all.push(Way { kind: Kind::Door, from: door, to: far, talk: Talk::default() });
    }
    let switch = first(crate::model::BRIDGE).filter(|_| bridged);
    if let Some(b) = switch.clone() {
        all.push(Way { kind: Kind::Switch, from: b.clone(), to: b, talk: Talk::default() });
    }
    for s in services.iter().filter(|s| links.contains(&s.link)) {
        let own = vec![Cidr::from(s.address)];
        let asked = Talk { who: s.cidrs.clone(), whom: own.clone(), port: Some(s.port) };
        let asks = Talk { who: own, whom: s.cidrs.clone(), port: Some(s.to_port) };
        // Between a machine and that card there is the switch.
        for talk in [&asked, &asks] {
            all.extend(switch.clone().map(|b| Way { kind: Kind::Front, from: b.clone(), to: b, talk: talk.clone() }));
        }
        all.push(Way { kind: Kind::Front, from: s.link.clone(), to: String::new(), talk: asked });
        all.push(Way { kind: Kind::Front, from: String::new(), to: s.link.clone(), talk: asks });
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
    source: Side<'a>,
    destination: Side<'a>,
}

/// One end of a connection: its addresses, or none if they are not known, and between which ports its own is.
#[derive(Clone, Copy)]
struct Side<'a> {
    at: &'a [Cidr],
    port: Option<(u16, u16)>,
}

/// Where Linux and Windows take the one of whoever calls.
const CALLER: (u16, u16) = (32768, u16::MAX);

/// When the kernel asks.
#[derive(Clone, Copy, PartialEq)]
enum Hook {
    Forward,
    Input,
    Output,
}

impl Hook {
    fn of(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "forward" => Some(Self::Forward),
            "input" => Some(Self::Input),
            "output" => Some(Self::Output),
            _ => None,
        }
    }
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
    /// From one to another, of the end that calls or of the other one.
    Port(End, Vec<(u16, u16)>, bool),
    At(End, Vec<(u32, u32)>, bool),
    /// Of the node or of another one, as `addrtype` calls them.
    Address(Vec<String>, bool),
    /// That it is TCP, of IPv4.
    Known(bool),
    Unknown,
}

#[derive(Clone, Copy, PartialEq)]
enum End {
    Source,
    Destination,
}

/// Whether what may be anything from `a` to `b` is one of those.
fn among<T: Ord>(all: &[(T, T)], a: &T, b: &T) -> Fits {
    if all.iter().any(|(x, y)| x <= a && b <= y) { Yes } else { Fits::of(all.iter().any(|(x, y)| x <= b && a <= y)).and(Unknown) }
}

fn same(pattern: &str, name: &str) -> bool {
    match pattern.strip_suffix(['+', '*']) {
        Some(p) => name.starts_with(p),
        None => pattern == name,
    }
}

impl Packet<'_> {
    fn end(&self, e: End) -> Side<'_> {
        if e == End::Source { self.source } else { self.destination }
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
            Self::Port(end, all, not) => p.end(*end).port.map_or(Unknown, |(a, b)| turn(among(all, &a, &b), not)),
            Self::At(end, all, not) => {
                let one = |c: &Cidr| among(all, &u32::from(c.base()), &u32::from(c.last()));
                let each: Vec<_> = p.end(*end).at.iter().map(one).collect();
                let f = if each.is_empty() { Unknown } else if each.iter().all(|f| *f == Yes) { Yes } else if each.iter().all(|f| *f == No) { No } else { Unknown };
                turn(f, not)
            }
            Self::Address(all, not) => turn(Fits::of(all.iter().any(|x| x == if p.to.is_empty() { "LOCAL" } else { "UNICAST" })), not),
            Self::Known(yes) => Fits::of(*yes),
            Self::Unknown => Unknown,
        }
    }
}

struct Chain {
    rules: Vec<Rule>,
    /// Only of those that the kernel calls: when, and what it does at its end.
    end: Option<(Hook, Then)>,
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
            Some((_, end)) if out & BACK != 0 => (out & !BACK) | if matches!(end, Then::Stop) { STOP } else { PASS },
            _ => out,
        }
    }

    /// The new one and its answer have to get through.
    fn says(&self, w: &Way) -> u8 {
        let published = w.kind == Kind::Published;
        let who = Side { at: &w.talk.who, port: w.talk.port.map(|_| CALLER) };
        let whom = Side { at: &w.talk.whom, port: w.talk.port.map(|p| (p, p)) };
        let there = Packet { from: &w.from, to: &w.to, first: true, published, source: who, destination: whom };
        let back = Packet { from: &w.to, to: &w.from, first: false, published, source: whom, destination: who };
        let hook = |p: &Packet| if p.to.is_empty() { Hook::Input } else if p.from.is_empty() { Hook::Output } else { Hook::Forward };
        let of = |p: &Packet| self.chains.iter().filter(|(_, c)| c.end.as_ref().is_some_and(|(h, _)| *h == hook(p))).map(|(n, _)| self.walk(n, p, 0)).collect::<Vec<_>>();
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
            let end = Hook::of(name).filter(|_| name == name.to_ascii_uppercase()).map(|h| (h, if rest.starts_with("DROP") { Then::Stop } else { Then::Pass }));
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
    out.retain(|(n, t)| n != "nat" && t.chains.values().any(|c| c.end.is_some()));
    out
}

/// `22`, `6000:6007` or several of them.
fn saved_ports(s: &str) -> Option<Vec<(u16, u16)>> {
    s.split(',').map(|x| { let (a, b) = x.split_once(':').unwrap_or((x, x)); Some((a.parse().ok()?, b.parse().ok()?)) }).collect()
}

/// `192.0.2.0/24`, or a mask that is written whole.
fn block(s: &str) -> Option<Vec<(u32, u32)>> {
    let c: Cidr = s.parse().ok()?;
    Some(vec![(c.base().into(), c.last().into())])
}

fn number(s: &str) -> Option<u32> {
    s.parse::<Ipv4Addr>().ok().map(u32::from)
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
            x @ ("--dport" | "--dports" | "--sport" | "--sports") => {
                let end = if x.starts_with("--d") { End::Destination } else { End::Source };
                tests.push(saved_ports(&value).map_or(Test::Unknown, |all| Test::Port(end, all, not)));
            }
            "--dst-type" => tests.push(Test::Address(list(&value), not)),
            "-m" | "--comment" => {}
            "-s" | "-d" if value == "0.0.0.0/0" => {}
            x @ ("-s" | "-d") => tests.push(block(&value).map_or(Test::Unknown, |all| Test::At(if x == "-d" { End::Destination } else { End::Source }, all, not))),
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

/// The tables of `nft -j list ruleset` that are of others and look at what crosses the node, enters it or leaves it.
fn native(v: &Value, skip: impl Fn(&str, &str) -> bool) -> Vec<((String, String), Table)> {
    let mut all: BTreeMap<(String, String), Table> = BTreeMap::new();
    let key = |x: &Value| Some((x["family"].as_str()?.to_string(), x["table"].as_str()?.to_string()));
    for o in v["nftables"].as_array().into_iter().flatten() {
        if let Some((k, name)) = key(&o["chain"]).zip(o["chain"]["name"].as_str()) {
            let end = o["chain"]["hook"].as_str().and_then(Hook::of).map(|h| (h, if o["chain"]["policy"] == "drop" { Then::Stop } else { Then::Pass }));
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

fn native_ports(v: &Value) -> Option<Vec<(u16, u16)>> {
    let port = |v: &Value| u16::try_from(v.as_u64()?).ok();
    match v {
        Value::Number(_) => port(v).map(|p| vec![(p, p)]),
        Value::Array(a) => a.iter().map(native_ports).collect::<Option<Vec<_>>>().map(|x| x.concat()),
        Value::Object(o) => match o.get("range") {
            Some(r) => Some(vec![(port(&r[0])?, port(&r[1])?)]),
            None => native_ports(o.get("set")?),
        },
        _ => None,
    }
}

/// Addresses as they are, a block, from one to another, or several of those.
fn native_addresses(v: &Value) -> Option<Vec<(u32, u32)>> {
    match v {
        Value::String(s) => block(s),
        Value::Array(a) => a.iter().map(native_addresses).collect::<Option<Vec<_>>>().map(|x| x.concat()),
        Value::Object(o) => match (o.get("prefix"), o.get("range")) {
            (Some(p), _) => block(&format!("{}/{}", p["addr"].as_str()?, p["len"].as_u64()?)),
            (_, Some(r)) => Some(vec![(number(r[0].as_str()?)?, number(r[1].as_str()?)?)]),
            _ => native_addresses(o.get("set")?),
        },
        _ => None,
    }
}

/// What a comparison looks at, if it is something that is known of the packet.
fn looks(left: &Value, right: &Value, not: bool) -> Test {
    if let (Some(of), Some(field)) = (left["payload"]["protocol"].as_str(), left["payload"]["field"].as_str()) {
        let end = if field.starts_with('d') { End::Destination } else { End::Source };
        return match (of, field) {
            ("tcp", "dport" | "sport") => native_ports(right).map_or(Test::Unknown, |all| Test::Port(end, all, not)),
            ("ip", "daddr" | "saddr") => native_addresses(right).map_or(Test::Unknown, |all| Test::At(end, all, not)),
            ("ip", "protocol") => names(right).map_or(Test::Unknown, |all| Test::Known(all.iter().any(|x| x == "tcp") != not)),
            // To look inside another protocol is to ask for it.
            ("ip6" | "udp" | "icmp" | "icmpv6" | "igmp" | "sctp", _) => Test::Known(false),
            _ => Test::Unknown,
        };
    }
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
            // Greater, less, or a part of the bits.
            let plain = ["==", "!=", "in"].iter().any(|o| m["op"] == *o);
            return Some(if plain { looks(&m["left"], &m["right"], m["op"] == "!=") } else { Test::Unknown });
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

    // Which way, whether it is sure, who, and how it is seen.
    let mut stopped: Vec<(Kind, bool, &'static str, String)> = vec![];
    for (name, look, t) in &tables {
        for w in &ways.0 {
            let said = t.says(w);
            if said & STOP == 0 {
                continue;
            }
            // What Docker lets its users write is only asked about what crosses.
            let ends = w.from.is_empty() || w.to.is_empty();
            let has = |p: &str| t.chains.keys().any(|c| c.starts_with(p));
            let one = match name.as_str() {
                "firewalld" => "firewalld",
                _ if has("DOCKER-USER") && !ends => "Docker",
                _ if has("ufw-") => "ufw",
                _ => "another firewall",
            };
            stopped.push((w.kind, said == STOP, one, if ends { look.trim_end_matches(" FORWARD").into() } else { look.clone() }));
        }
    }
    // One that is there and says nothing that can be read may say no.
    let hidden = read.legacy == Some(None);
    if stopped.is_empty() && !hidden {
        return None;
    }
    let sure = stopped.iter().any(|(_, sure, ..)| *sure);
    // Whoever only may is not mixed with those that do: it is told when these are solved.
    stopped.retain(|(_, s, ..)| *s == sure);
    let mut kinds: Vec<Kind> = stopped.iter().map(|(k, ..)| *k).collect();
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
        Kind::Front => "the services of several machines",
    }).collect();
    let mut by: Vec<&str> = vec![];
    for (_, _, w, _) in &stopped {
        if !by.contains(w) {
            by.push(w);
        }
    }
    let named = by.iter().any(|w| *w != "another firewall");
    let does = if by.len() > 1 { "stop" } else { "stops" };
    let by = if by.is_empty() { "The iptables of before (iptables-legacy)".into() } else if named { by.join(" and ") } else { "Another firewall of this node".to_string() };
    let mut text = format!("{by} {} {}. Oxhive does not change it", if sure { does } else { "may stop" }, list(&what));
    if hidden && !stopped.is_empty() {
        text += ". There are also rules in iptables-legacy, which cannot be read from here";
    }
    let of = |who: &str| stopped.iter().filter(|(_, _, w, _)| *w == who).map(|(k, ..)| *k).collect::<Vec<_>>();
    let lines = stopped.iter().map(|(_, _, w, _)| *w).collect::<std::collections::BTreeSet<_>>().into_iter().flat_map(|w| lines(w, &of(w))).collect();
    let look = stopped.first().map_or("sudo iptables-legacy -vnL FORWARD".to_string(), |(.., l)| l.clone());
    Some(Crossing { sure, text, lines, look })
}

/// What was found, and with what.
#[derive(Debug)]
pub struct Known {
    of: (Vec<String>, Option<String>, bool, Option<u32>, String),
    services: Vec<Served>,
    at: std::time::Instant,
    found: Option<Crossing>,
}

/// The iptables of before does not tell when it changes, so it is read again after this.
#[cfg(target_os = "linux")]
const AGAIN: std::time::Duration = std::time::Duration::from_secs(60);

/// It only starts programs when the cards or the rules are no longer those of the last time.
#[cfg(target_os = "linux")]
pub(crate) fn now(last: &std::sync::Mutex<Option<Known>>, services: &[Served]) -> Option<Crossing> {
    use crate::host::linux::exec;
    use std::fs::read_to_string;
    let mut links: Vec<String> = std::fs::read_dir("/sys/class/net").ok()?.flatten().filter_map(|e| e.file_name().into_string().ok()).filter(|n| n.starts_with("ox")).collect();
    links.sort();
    let out = read_to_string("/proc/net/route").ok().and_then(|t| way_out(&t));
    let bridged = read_to_string("/proc/sys/net/bridge/bridge-nf-call-iptables").is_ok_and(|s| s.trim() == "1");
    let before = read_to_string("/proc/net/ip_tables_names").unwrap_or_default();
    let of = (links, out, bridged, generation(), before);
    let mut last = last.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(k) = last.as_ref().filter(|k| k.of == of && k.services == services && of.3.is_some() && (of.4.is_empty() || k.at.elapsed() < AGAIN)) {
        return k.found.clone();
    }
    let (links, out, bridged, _, before) = &of;
    let mut found = None;
    if !paths(links, out.as_deref(), true, *bridged, services).0.is_empty() {
        // One that cannot be read is not one that lets everything through.
        let ruleset = exec("nft", &["-j", "-t", "list", "ruleset"], "").ok()?;
        let v = serde_json::from_str(&ruleset).unwrap_or(Value::Null);
        let old = before.lines().any(|l| ["filter", "mangle", "security"].contains(&l.trim()));
        let read = Read {
            iptables: exec("iptables-nft-save", &[], "").ok(),
            legacy: old.then(|| exec("iptables-legacy-save", &[], "").ok()),
            ruleset,
        };
        found = judge(&paths(links, out.as_deref(), opens(&v), *bridged, services), &read);
    }
    *last = Some(Known { of, services: services.to_vec(), at: std::time::Instant::now(), found: found.clone() });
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
            // Who gets to them, and to nothing else of the node, is of our own filter.
            if has(Kind::Front) {
                out.push("sudo ufw allow in on oxg-+".into());
            }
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
            let cards = [(boxes || published, "oxc-+"), (has(Kind::Door), "oxw-door"), (has(Kind::Switch), "oxb-+")];
            if cards.iter().any(|(yes, _)| *yes) {
                one("--new-zone=oxhive".into());
                cards.iter().filter(|(yes, _)| *yes).for_each(|(_, card)| one(format!("--zone=oxhive --add-interface={card}")));
                for x in ["--new-policy=oxhive-through", "--policy=oxhive-through --add-ingress-zone=oxhive", "--policy=oxhive-through --add-egress-zone=ANY", "--policy=oxhive-through --set-target=ACCEPT"] {
                    one(x.into());
                }
            }
            // From those cards our own filter only lets in what is for a service.
            if has(Kind::Front) {
                for x in ["--new-zone=oxhive-services", "--zone=oxhive-services --add-interface=oxg-+", "--zone=oxhive-services --set-target=ACCEPT"] {
                    one(x.into());
                }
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
        paths(&links, Some("eth0"), true, true, &[])
    }

    fn served(port: u16) -> Served {
        Served { link: "oxg-lan".into(), cidrs: vec!["10.20.0.0/24".parse().unwrap()], address: [10, 20, 0, 50].into(), port, to_port: 8000 }
    }

    /// A service at the port 80, with or without `br_netfilter`.
    fn service(bridged: bool) -> Paths {
        paths(&["oxb-lan", "oxg-lan"].map(String::from), Some("eth0"), false, bridged, &[served(80)])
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
        assert_eq!(judge(&paths(&["oxb-lan".into()], Some("eth0"), false, false, &[]), &with(UFW)), None);
        assert_eq!(judge(&paths(&["oxw-door".into()], Some("eth0"), false, false, &[]), &with(UFW)), None, "without the other end there is no way");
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
    fn ufw_stops_the_services_until_its_line_is_typed() {
        let c = judge(&service(false), &with(UFW)).unwrap();
        assert_eq!((c.sure, c.text.as_str()), (true, "ufw stops the services of several machines. Oxhive does not change it"));
        assert_eq!((c.lines, c.look.as_str()), (vec!["sudo ufw allow in on oxg-+".to_string()], "sudo iptables -t filter -vnL"));
        assert_eq!(judge(&service(false), &with(&typed(UFW, "ufw-user-input", &["-i oxg-+"]))), None);
        // Another port that is open changes nothing. That one for everybody is enough.
        let open = |port: &str| judge(&service(false), &with(&typed(UFW, "ufw-user-input", &[port])));
        assert!(open("-p tcp -m tcp --dport 22").unwrap().sure);
        assert!(open("-p tcp -m multiport --dports 22,8000:8100").unwrap().sure);
        assert!(open("-p tcp -m tcp ! --dport 80").unwrap().sure);
        assert_eq!(open("-p tcp -m tcp --dport 80"), None);
        assert_eq!(open("-p tcp -m multiport --dports 22,79:81"), None);
        // One of two is not all of them.
        let two = paths(&["oxg-lan".into()], None, false, false, &[served(80), served(5432)]);
        assert!(judge(&two, &with(&typed(UFW, "ufw-user-input", &["-p tcp -m tcp --dport 80"]))).unwrap().sure);
        // The node also calls the machines.
        assert!(judge(&service(false), &with("*filter\n:INPUT ACCEPT [0:0]\n:OUTPUT DROP [0:0]\n-A OUTPUT -m conntrack --ctstate ESTABLISHED -j ACCEPT\nCOMMIT\n")).unwrap().sure);
    }

    /// What a cloud leaves in the nodes that run in it: its own address is only for the system. And what an administrator closes.
    #[test]
    fn a_rule_for_another_address_or_port_says_nothing_of_a_service() {
        let cloud = "*security\n:INPUT ACCEPT [0:0]\n:FORWARD ACCEPT [0:0]\n:OUTPUT ACCEPT [0:0]\n-A OUTPUT -d 192.0.2.16/32 -p tcp -m tcp --dport 53 -j ACCEPT\n\
            -A OUTPUT -d 192.0.2.16/32 -p tcp -m owner --uid-owner 0 -j ACCEPT\n-A OUTPUT -d 192.0.2.16/32 -p tcp -m conntrack --ctstate INVALID,NEW -j DROP\nCOMMIT\n";
        assert_eq!(judge(&service(false), &with(cloud)), None);
        assert_eq!(judge(&service(true), &with(cloud)), None);
        let rule = |chain: &str, rule: &str| judge(&service(false), &with(&format!("*filter\n:INPUT ACCEPT [0:0]\n:OUTPUT ACCEPT [0:0]\n-A {chain} {rule} -j DROP\nCOMMIT\n"))).map(|c| c.sure);
        for (chain, other) in [("OUTPUT", "-d 192.0.2.0/24"), ("OUTPUT", "-p tcp -m tcp --dport 25"), ("OUTPUT", "-p tcp -m tcp --sport 22"), ("INPUT", "-s 192.0.2.0/24 -m set --match-set bad src"),
            ("INPUT", "-d 10.20.0.51/32"), ("INPUT", "-p tcp -m multiport --dports 22,8443"), ("INPUT", "! -s 10.20.0.0/16 -d 10.20.0.50/32"), ("INPUT", "-d 10.20.0.50/32 -p tcp -m tcp --dport 81")] {
            assert_eq!(rule(chain, other), None, "{chain} {other}");
        }
        // One that is about it, whole.
        for (chain, own) in [("INPUT", "-d 10.20.0.50/32 -p tcp -m tcp --dport 80"), ("INPUT", "-s 10.0.0.0/8"), ("INPUT", "! -d 192.0.2.16/32"), ("OUTPUT", "-d 10.20.0.0/24"), ("OUTPUT", "-p tcp -m tcp --dport 8000 -s 10.20.0.50/32"), ("OUTPUT", "-p tcp -m tcp --sport 80")] {
            assert_eq!(rule(chain, own), Some(true), "{chain} {own}");
        }
        // And one that is about some of its machines, or that is not understood.
        for (chain, some) in [("INPUT", "-s 10.20.0.7/32"), ("OUTPUT", "-d 10.20.0.0/28"), ("INPUT", "-d 10.20.0.50/32 -m set --match-set bad src"), ("INPUT", "-d 10.20.0.0/255.255.0.255")] {
            assert_eq!(rule(chain, some), Some(false), "{chain} {some}");
        }
    }

    /// The same, written for nft.
    #[test]
    fn a_table_of_nft_for_another_address_says_nothing_of_a_service() {
        let rule = |hook: &str, op: &str, protocol: &str, field: &str, right: Value| {
            let all = json!([{ "chain": { "family": "inet", "table": "own", "name": "c", "hook": hook, "policy": "accept" } }, { "rule": { "family": "inet", "table": "own", "chain": "c",
                "expr": [{ "match": { "op": op, "left": { "payload": { "protocol": protocol, "field": field } }, "right": right } }, { "drop": null }] } }]);
            judge(&service(false), &Read { ruleset: json!({ "nftables": all }).to_string(), ..Read::default() }).map(|c| c.sure)
        };
        let block = |a: &str, len: u8| json!({ "prefix": { "addr": a, "len": len } });
        assert_eq!(rule("output", "==", "ip", "daddr", json!("192.0.2.16")), None);
        assert_eq!(rule("output", "==", "ip", "daddr", json!({ "set": ["192.0.2.16", block("198.51.100.0", 24)] })), None);
        assert_eq!(rule("input", "!=", "ip", "saddr", block("10.0.0.0", 8)), None);
        assert_eq!(rule("input", "==", "ip", "protocol", json!("udp")), None);
        assert_eq!(rule("input", "==", "tcp", "dport", json!(22)), None);
        assert_eq!(rule("input", "==", "ip", "daddr", json!("10.20.0.50")), Some(true));
        assert_eq!(rule("output", "==", "ip", "daddr", json!({ "range": ["10.20.0.0", "10.20.0.255"] })), Some(true));
        assert_eq!(rule("input", "==", "ip", "saddr", json!({ "range": ["10.20.0.4", "10.20.0.9"] })), Some(false));
        assert_eq!(rule("input", "==", "ip", "saddr", json!("@bad")), Some(false));
        assert_eq!(rule("input", "<", "tcp", "dport", json!(22)), Some(false));
    }

    /// To a service one goes through the switch, and there it is Docker who may say no.
    #[test]
    fn each_one_is_told_what_it_stops() {
        assert_eq!(judge(&service(false), &with(DOCKER)), None);
        let c = judge(&service(true), &with(DOCKER)).unwrap();
        assert_eq!(c.text, "Docker stops the traffic between the machines of a network and the services of several machines. Oxhive does not change it");
        assert_eq!(c.lines, ["sudo iptables -I DOCKER-USER -i oxb-+ -o oxb-+ -j ACCEPT"]);
        assert_eq!(judge(&service(true), &with(&typed(DOCKER, "DOCKER-USER", &["-i oxb-+ -o oxb-+"]))), None);
        // Both write in the same table.
        let both = DOCKER.replace(":INPUT ACCEPT", ":ufw-user-input - [0:0]\n:INPUT DROP");
        let both = typed(&both, "INPUT", &["-m conntrack --ctstate ESTABLISHED"]);
        let c = judge(&service(true), &with(&both)).unwrap();
        assert!(c.sure && c.text.contains("Docker") && c.text.contains("ufw") && c.text.contains(" stop the traffic"), "{c:?}");
        assert_eq!(c.lines, ["sudo iptables -I DOCKER-USER -i oxb-+ -o oxb-+ -j ACCEPT", "sudo ufw allow in on oxg-+"]);
        let half = typed(&both, "DOCKER-USER", &["-i oxb-+ -o oxb-+"]);
        let c = judge(&service(true), &with(&half)).unwrap();
        assert_eq!((c.text.as_str(), c.lines.len()), ("ufw stops the services of several machines. Oxhive does not change it", 1));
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

    /// What enters the node, as firewalld has it: what is of no zone goes to the one by default, where SSH is open.
    #[test]
    fn a_zone_for_the_services_lets_them_in() {
        let chain = |name: &str, hook: Option<&str>| {
            let mut c = json!({ "family": "inet", "table": "firewalld", "name": name });
            if let Some(h) = hook {
                c["hook"] = h.into();
                c["policy"] = "accept".into();
            }
            json!({ "chain": c })
        };
        let rule = |chain: &str, expr: Value| json!({ "rule": { "family": "inet", "table": "firewalld", "chain": chain, "expr": expr } });
        let is = |left: Value, right: Value| json!({ "match": { "op": "==", "left": left, "right": right } });
        let to = |protocol: &str| json!({ "payload": { "protocol": protocol, "field": "dport" } });
        let set = |zone: bool, port: Value| {
            let mut all = vec![chain("filter_INPUT", Some("input")), chain("filter_OUTPUT", Some("output")), chain("zones", None), chain("public", None), chain("services", None),
                rule("filter_INPUT", json!([is(json!({ "ct": { "key": "state" } }), json!({ "set": ["established", "related"] })), { "accept": null }])),
                rule("filter_INPUT", json!([is(json!({ "meta": { "key": "iifname" } }), json!("lo")), { "accept": null }])),
                rule("filter_INPUT", json!([{ "jump": { "target": "zones" } }])),
                rule("filter_INPUT", json!([{ "reject": { "type": "icmpx", "expr": "admin-prohibited" } }])),
                rule("public", json!([is(to("tcp"), port), { "accept": null }])),
                rule("public", json!([is(to("udp"), json!(5353)), { "accept": null }])),
                rule("services", json!([{ "accept": null }]))];
            all.extend(zone.then(|| rule("zones", json!([is(json!({ "meta": { "key": "iifname" } }), json!("oxg-*")), { "goto": { "target": "services" } }]))));
            all.push(rule("zones", json!([{ "goto": { "target": "public" } }])));
            judge(&service(false), &Read { ruleset: json!({ "nftables": all }).to_string(), ..Read::default() })
        };
        let c = set(false, json!(22)).unwrap();
        assert_eq!((c.sure, c.text.as_str()), (true, "firewalld stops the services of several machines. Oxhive does not change it"));
        let typed = ["--permanent --new-zone=oxhive-services", "--permanent --zone=oxhive-services --add-interface=oxg-+", "--permanent --zone=oxhive-services --set-target=ACCEPT", "--reload"];
        assert_eq!(c.lines, typed.map(|x| format!("sudo firewall-cmd {x}")));
        assert_eq!(set(true, json!(22)), None);
        assert!(set(false, json!({ "set": [22, { "range": [8000, 8100] }] })).unwrap().sure);
        assert_eq!(set(false, json!({ "set": [22, { "range": [79, 81] }] })), None);
    }

    #[test]
    fn the_way_out_is_the_one_that_counts_first() {
        let t = "Iface\tDestination\tGateway\tFlags\tRefCnt\tUse\tMetric\tMask\tMTU\tWindow\tIRTT\nwlan0\t00000000\t0100000A\t0003\t0\t0\t600\t00000000\t0\t0\t0\neth0\t00000000\t0100000A\t0003\t0\t0\t100\t00000000\t0\t0\t0\neth0\t0000000A\t00000000\t0001\t0\t0\t100\t00FFFFFF\t0\t0\t0\n";
        assert_eq!(way_out(t).as_deref(), Some("eth0"));
        assert_eq!(way_out(""), None);
    }
}
