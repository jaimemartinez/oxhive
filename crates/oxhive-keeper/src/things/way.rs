//! The way to the node through two cards: one works and the other waits, or both work at once. Only over the network that Oxhive
//! itself wrote for systemd-networkd, whose file is not touched: ours go before it, and without them
//! all is as it was. The design is in docs/NETWORKS-NODE.md.

use super::{MARK, Plan, Step1, fixed, point, told, unknown};
use crate::host::{Host, value};
use crate::proto::{Arrival, Card, Cards, Change, Dark, Mode, One, Point, Road, Step, Verb, gives};
use serde::Deserialize;
use std::net::IpAddr;
use std::time::{Duration, Instant};

pub const GROUP: &str = "oxnode0";
/// The only point, and what is asked for when there is no group yet.
pub const POINT: &str = "way.cards";
const UNIT: &str = "systemd-networkd.service";
const INSTALLED: &str = "/etc/systemd/network/10-oxhive.network";
/// In the order in which they are written. The card of today goes in the last and comes out the first: a cut
/// between two of them never leaves it waiting for a group that does not exist.
const FILES: [&str; 4] = ["/etc/systemd/network/05-oxhive-node.netdev", "/etc/systemd/network/05-oxhive-node.network", "/etc/systemd/network/04-oxhive-node-2.network", "/etc/systemd/network/04-oxhive-node-1.network"];
/// Without the one of the second card, the group has one card and is still a group.
const ALL_BUT_THE_SECOND: [&str; 3] = [FILES[0], FILES[1], FILES[3]];
const BONDING: &str = "/proc/net/bonding/oxnode0";
const CARDS: &str = "/sys/class/net";
/// A switch that speaks LACP says so in a second or two, also when it does not let the port speak yet.
pub const ANSWERS: Duration = Duration::from_secs(15);

/// A card, as systemd-networkd tells it.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
struct Link {
    name: String,
    #[serde(rename = "Type")]
    kind: String,
    hardware_address: Vec<u8>,
    permanent_hardware_address: Vec<u8>,
    network_file: Option<String>,
    addresses: Vec<Address>,
    routes: Vec<Route>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
struct Address {
    address: Vec<u8>,
    prefix_length: u8,
    config_source: String,
    scope_string: String,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
struct Route {
    destination_prefix_length: u8,
    gateway: Vec<u8>,
    config_source: String,
}

fn ip(b: &[u8]) -> Option<IpAddr> {
    <[u8; 4]>::try_from(b).map(IpAddr::from).or_else(|_| <[u8; 16]>::try_from(b).map(IpAddr::from)).ok()
}

fn mac(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(":")
}

impl Link {
    fn mac(&self) -> String {
        mac(if self.permanent_hardware_address.is_empty() { &self.hardware_address } else { &self.permanent_hardware_address })
    }

    /// The ones that others know it by. What the network makes up by itself changes, and it only counts if there is nothing else.
    fn addresses(&self) -> Vec<String> {
        let tell = |own: bool| -> Vec<String> {
            let all = self.addresses.iter().filter(|a| a.scope_string == "global" && (a.config_source == "NDisc") != own);
            all.filter_map(|a| Some(format!("{}/{}", ip(&a.address)?, a.prefix_length))).collect()
        };
        Some(tell(true)).filter(|l| !l.is_empty()).unwrap_or_else(|| tell(false))
    }

    fn gateways(&self) -> Vec<String> {
        let mut l: Vec<String> = self.routes.iter().filter(|r| r.destination_prefix_length == 0 && r.config_source != "NDisc").filter_map(|r| Some(ip(&r.gateway)?.to_string())).collect();
        l.sort();
        l.dedup();
        l
    }
}

fn links(h: &Host) -> Step1<Vec<Link>> {
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct All {
        interfaces: Vec<Link>,
    }
    let text = h.ask("networkctl", &["--json=short", "list"])?;
    serde_json::from_str::<All>(&text).map(|a| a.interfaces).map_err(|e| format!("what systemd-networkd says of the cards is not understood: {e}"))
}

/// The network of the installer: the card that it is for, and all that it says of it.
fn installed(h: &Host) -> Step1<(String, String)> {
    let text = h.read(INSTALLED)?.ok_or_else(|| format!("the network of this node is not the one that the installer of Oxhive writes ({INSTALLED})"))?;
    if h.exists(&format!("{INSTALLED}.d")) {
        return Err(format!("somebody added settings in {INSTALLED}.d"));
    }
    let (mut section, mut card, mut ether, mut rest) = ("", None, false, String::new());
    for l in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with(['#', ';'])) {
        if l.starts_with('[') {
            section = l;
            match l {
                "[Match]" => {}
                "[Network]" | "[Address]" | "[Route]" | "[DHCPv4]" | "[DHCPv6]" | "[IPv6AcceptRA]" => rest += &format!("\n{l}\n"),
                _ => return Err(format!("{INSTALLED} has a part that is not carried to two cards from here: {l}")),
            }
            continue;
        }
        let key = l.split('=').next().unwrap_or_default().trim();
        match (section, key) {
            ("[Match]", "PermanentMACAddress") if card.is_none() => card = value(l, key).map(|v| v.trim().to_ascii_lowercase()),
            ("[Match]", "Type") if l == "Type=ether" => ether = true,
            ("[Match]" | "", _) => return Err(format!("{INSTALLED} was changed, and it does not say one card any more")),
            // VLANs, bridges and the rest would stay on a card that is inside a group.
            ("[Network]", k) if !["DHCP", "Address", "Gateway", "DNS", "Domains", "NTP", "IPv6AcceptRA", "LinkLocalAddressing"].contains(&k) => return Err(format!("{INSTALLED} has a setting that is not carried to two cards from here: {k}")),
            _ => rest += &format!("{l}\n"),
        }
    }
    let card = card.filter(|m| ether && m.len() == 17 && m.bytes().all(|b| b.is_ascii_hexdigit() || b == b':'));
    Ok((card.ok_or_else(|| format!("{INSTALLED} does not say which card it is for"))?, rest))
}

/// What goes on top of a card: a bridge, a group, a VLAN.
fn above(h: &Host, card: &str) -> Vec<String> {
    h.list(&format!("{CARDS}/{card}"), &[""]).iter().filter_map(|p| p.rsplit('/').next()?.strip_prefix("upper_").map(String::from)).collect()
}

fn is_card(h: &Host, l: &Link) -> bool {
    let at = |f: &str| h.exists(&format!("{CARDS}/{}/{f}", l.name));
    l.kind == "ether" && at("device") && !at("wireless")
}

fn card(h: &Host, l: &Link) -> Card {
    let text = |f: &str| h.text(&format!("{CARDS}/{}/{f}", l.name));
    // While it is off nobody knows.
    let cable = match text("carrier").trim() { "1" => Some(true), "0" => Some(false), _ => None };
    Card { name: l.name.clone(), mac: l.mac(), cable, speed: text("speed").trim().parse().ok().filter(|s| (1..u32::MAX).contains(s)), why_not: None, not_lacp: None, joined: None }
}

/// Why a card cannot be the second one.
fn why_not(h: &Host, l: &Link, c: &Card) -> Option<String> {
    let top = above(h, &l.name);
    if !top.is_empty() {
        return Some(format!("it is already used by {}", top.join(", ")));
    }
    if !l.addresses().is_empty() {
        return Some(format!("it has an address of its own, {}", l.addresses().join(", ")));
    }
    if let Some(f) = &l.network_file {
        return Some(format!("it has settings of its own, in {f}"));
    }
    if l.permanent_hardware_address.len() != 6 {
        return Some("it does not say its permanent address, so it could not be told apart after a restart".into());
    }
    (c.cable == Some(false)).then(|| "it has no cable, or what is at the other end is off".into())
}

/// Why these two cannot work at once. A group of LACP is only of cards that go equally fast, in both directions at the same time.
fn not_lacp(h: &Host, a: &Card, b: &Card) -> Option<String> {
    for c in [a, b] {
        if c.cable == Some(true) && (c.speed.is_none() || h.text(&format!("{CARDS}/{}/duplex", c.name)).trim() != "full") {
            return Some(format!("{} does not say its speed, or it does not send and receive at the same time", c.name));
        }
    }
    let (x, y) = (a.speed?, b.speed?);
    (x != y).then(|| format!("{} goes at {x} Mb/s and {} at {y} Mb/s, and they have to be equal", a.name, b.name))
}

/// What the kernel says of the group.
#[derive(Default)]
struct Group {
    mode: Mode,
    /// The one that works, if the other one waits.
    active: String,
    /// With LACP: which of the groups that the switch answers to is the one in use, and who is at the other end.
    id: String,
    partner: String,
    cards: Vec<Inside>,
}

#[derive(Default)]
struct Inside {
    name: String,
    cable: bool,
    id: String,
    /// The node and the switch, in this order: who they say that they are, and how they say that they are.
    who: Vec<String>,
    how: Vec<u16>,
}

fn group(h: &Host) -> Option<Group> {
    let (text, mut g) = (h.read(BONDING).ok()??, Group::default());
    for (k, v) in text.lines().filter_map(|l| l.split_once(':')) {
        let (k, v) = (k.trim(), v.trim());
        if k == "Slave Interface" {
            g.cards.push(Inside { name: v.into(), ..Inside::default() });
            continue;
        }
        match (k, g.cards.last_mut()) {
            ("Bonding Mode", None) => g.mode = if v.contains("802.3ad") { Mode::Lacp } else { Mode::Backup },
            ("Currently Active Slave", None) => g.active = v.into(),
            ("Aggregator ID", None) => g.id = v.into(),
            ("Partner Mac Address", None) => g.partner = v.into(),
            ("MII Status", Some(c)) => c.cable = v == "up",
            ("Aggregator ID", Some(c)) => c.id = v.into(),
            ("system mac address", Some(c)) => c.who.push(v.into()),
            ("port state", Some(c)) => c.how.extend(v.parse::<u16>()),
            _ => {}
        }
    }
    Some(g)
}

impl Inside {
    /// With LACP: nobody speaks it at the other end, and that is known. The kernel waits 3 s before it writes that it
    /// goes on with what it makes up (0x40, and not 0x80). Two cards of the node with a cable from one to the other are nobody.
    fn silent(&self) -> bool {
        let ([me, switch], [mine, _]) = (&self.who[..], &self.how[..]) else { return false };
        me == switch || mine & 0xc0 == 0x40 && nobody(switch)
    }
}

fn nobody(mac: &str) -> bool {
    mac.bytes().all(|b| matches!(b, b'0' | b':'))
}

impl Group {
    fn cable(&self, card: &str) -> bool {
        self.cards.iter().any(|c| c.name == card && c.cable)
    }

    /// With LACP, whether the switch works with this card. With nobody at the other end one card answers all the same,
    /// and the kernel makes up what it did not hear (0x40): only what the switch said counts.
    fn joined(&self, c: &Inside) -> bool {
        let ([me, switch], [mine, theirs]) = (&c.who[..], &c.how[..]) else { return false };
        // In a group, in step, and it receives. The node sends too, and what it knows was heard and is not old.
        let agree = mine & 0xfc == 0x3c && theirs & 0x18 == 0x18;
        c.cable && agree && c.id == self.id && *switch == self.partner && switch != me && !nobody(switch)
    }
}

/// With LACP, both cards work with the same switch.
pub fn agreed(h: &Host) -> Step1<()> {
    let g = group(h).filter(|g| g.mode == Mode::Lacp).ok_or("the group of the two cards is not there")?;
    let names = |l: Vec<&Inside>| l.iter().map(|c| c.name.as_str()).collect::<Vec<_>>().join(" and ");
    let no = |f: &dyn Fn(&Inside) -> bool| Some(g.cards.iter().filter(|c| !f(c)).collect::<Vec<_>>()).filter(|l| !l.is_empty()).map(&names);
    if let Some(l) = no(&|c| c.cable) {
        return Err(format!("{l}: no cable, or what is at the other end is off"));
    }
    if let Some(l) = no(&|c| g.joined(c)) {
        return Err(format!("the switch does not work with {l} as a part of one group. Look at whether both ports are in the same group of LACP"));
    }
    if g.cards.len() == 2 { Ok(()) } else { Err(format!("{} of 2 cards are in the group", g.cards.len())) }
}

fn made(h: &Host) -> bool {
    FILES.iter().any(|f| h.exists(f))
}

/// The group has one card on purpose, and it goes on speaking LACP. Only the files tell it: after a restart they make it again.
pub fn alone(h: &Host) -> bool {
    ALL_BUT_THE_SECOND.iter().all(|f| h.exists(f)) && !h.exists(FILES[2]) && h.text(FILES[0]).contains("\nMode=802.3ad\n")
}

/// Whether the switch works with the node as with a group, or could. If it cannot be read, it could.
fn heard(h: &Host) -> bool {
    match h.read(BONDING) {
        Ok(None) => false,
        _ => group(h).is_none_or(|g| g.cards.iter().any(|c| !c.silent())),
    }
}

/// When a group of LACP is undone. A card that stops speaking it is not reached until the switch notices, and one that asks
/// slowly takes a minute and a half. So if the switch answered at any card, the one of today stays in the group and goes on
/// speaking, and only the other one comes out. It also works if the switch never answered at that one.
pub fn stays(h: &Host, steps: &[Step], restarted: bool) -> &'static [&'static str] {
    let there = |f: &str| steps.iter().any(|s| matches!(s, Step::File { path, after: Some(t), .. } if path == f && h.read(path).as_ref().is_ok_and(|is| is.as_ref() == Some(t))));
    let lacp = steps.iter().any(|s| matches!(s, Step::File { path, after: Some(t), .. } if path == FILES[0] && t.contains("\nMode=802.3ad\n")));
    // Just after a restart it is not known yet what the switch says.
    if lacp && ALL_BUT_THE_SECOND.iter().all(|f| there(f)) && (restarted || heard(h)) { &ALL_BUT_THE_SECOND } else { &[] }
}

/// What of a group with LACP is ours besides the second card, read from the files: a version that did not know of a group with one card
/// forgets its record when that is confirmed. Before those files there was nothing.
pub fn found(h: &Host) -> Vec<Step> {
    if !h.text(FILES[0]).contains("\nMode=802.3ad\n") {
        return vec![];
    }
    let all = ALL_BUT_THE_SECOND.iter().map(|f| Some(Step::File { path: (*f).into(), before: None, after: Some(super::ours(h, f).ok()??) }));
    all.collect::<Option<Vec<_>>>().unwrap_or_default()
}

pub fn stays_said(h: &Host) -> String {
    let name = installed(h).ok().and_then(|(mac, _)| links(h).ok()?.into_iter().find(|l| is_card(h, l) && l.mac() == mac)).map_or("the card of before".into(), |l| l.name);
    format!("The node goes through {name} alone, which stays in its group and goes on speaking LACP. If it stopped at once, some switches would not let the node answer for a minute and a half")
}

/// How it is, for its page.
pub fn road(h: &Host) -> Road {
    let mut out = Road::default();
    if let Err(e) = tell(h, &mut out) {
        out.why_not = Some(e);
    }
    out
}

fn tell(h: &Host, out: &mut Road) -> Step1<()> {
    if !h.runs(UNIT) {
        return Err("the network of this node is run by another program, not by systemd-networkd".into());
    }
    let all = links(h)?;
    if made(h) {
        let g = all.iter().find(|l| l.name == GROUP).ok_or("the group of the two cards is not there")?;
        (out.card, out.addresses) = (Some(GROUP.into()), g.addresses());
        let (g, one) = (group(h).unwrap_or_default(), alone(h));
        out.active = Some(g.active.clone()).filter(|a| !a.is_empty() && a != "None");
        out.mode = Some(g.mode);
        if one {
            out.one = Some(One { heard: heard(h), quiet: None });
        }
        for c in &g.cards {
            let l = all.iter().find(|l| l.name == c.name).ok_or_else(|| format!("nothing is known of {}", c.name))?;
            out.group.push(Card { cable: Some(c.cable), joined: (g.mode == Mode::Lacp).then(|| g.joined(c)), ..card(h, l) });
        }
        // Another one can come in, or the same one again.
        if let (true, [today]) = (one, &out.group[..]) {
            out.others = others(h, &all, today);
        }
        return Ok(());
    }
    let (mac, _) = installed(h)?;
    let l = all.iter().find(|l| is_card(h, l) && l.mac() == mac).ok_or_else(|| format!("the card of {INSTALLED}, {mac}, is not in this node"))?;
    (out.card, out.addresses) = (Some(l.name.clone()), l.addresses());
    if l.network_file.as_deref() != Some(INSTALLED) {
        return Err(format!("{} takes its settings from {}, and not from {INSTALLED}", l.name, l.network_file.as_deref().unwrap_or("another program")));
    }
    if out.addresses.is_empty() {
        return Err(format!("{} has no address now", l.name));
    }
    let top = above(h, &l.name);
    if !top.is_empty() {
        return Err(format!("{} is also used by {}, and that would have to move in the same change", l.name, top.join(", ")));
    }
    let today = card(h, l);
    out.others = others(h, &all, &today);
    Ok(())
}

fn others(h: &Host, all: &[Link], today: &Card) -> Vec<Card> {
    all.iter().filter(|o| o.name != today.name && is_card(h, o)).map(|o| {
        let c = card(h, o);
        Card { why_not: why_not(h, o, &c), not_lacp: not_lacp(h, today, &c), ..c }
    }).collect()
}

/// Nothing while there is one card, also if it is in a group: that is as good as it was, and it is offered apart.
pub fn look(h: &Host) -> Vec<Point> {
    if !made(h) || alone(h) {
        return vec![];
    }
    let r = road(h);
    let both = r.mode == Some(Mode::Lacp);
    let p = point(POINT, "Cards of the way to the node", if both { "Both working at once with the switch" } else { "Both with a cable, and one of them working" }, "With one of them out, the node has only one way left, and nobody notices until that one fails too.");
    if let Some(e) = r.why_not {
        return vec![unknown(p, e)];
    }
    let without: Vec<&str> = r.group.iter().filter(|c| c.cable != Some(true)).map(|c| c.name.as_str()).collect();
    let alone: Vec<&str> = r.group.iter().filter(|c| c.joined == Some(false)).map(|c| c.name.as_str()).collect();
    let is = match (&r.active, r.group.len()) {
        (_, 2) if both && without.is_empty() => if alone.is_empty() { "Both work".into() } else { format!("The switch does not work with {}", alone.join(" and ")) },
        (Some(a), 2) if without.is_empty() => format!("{a} works, {} waits", r.group.iter().find(|c| c.name != *a).map_or("the other", |c| &c.name)),
        (_, 2) if !without.is_empty() => format!("Without a cable: {}", without.join(", ")),
        (_, n) => format!("{n} of 2 cards are in the group"),
    };
    let good = r.group.len() == 2 && without.is_empty() && if both { alone.is_empty() } else { r.active.is_some() };
    vec![fixed(told(p, is, good), Some("look at the cable, the switch and the card".into()))]
}

pub fn plan(h: &Host, points: &[String], cards: Option<&Cards>) -> Step1<Plan> {
    if points != [POINT] {
        return Err("that is not one of the things that are looked at".into());
    }
    let one = alone(h);
    if made(h) && !one {
        return Err("the node already has its files for two cards. Undo that first".into());
    }
    let cards = cards.ok_or("it does not say which cards")?;
    let r = road(h);
    if let Some(e) = r.why_not {
        return Err(e);
    }
    // In its group, the one of today is the only one that is there.
    let today = if one { r.group.first().filter(|_| r.group.len() == 1).map(|c| &c.name) } else { r.card.as_ref() };
    if today != Some(&cards.card) {
        return Err(format!("the way to the node is not {} any more. Look at it again", cards.card));
    }
    let other = r.others.iter().find(|c| c.name == cards.with).ok_or_else(|| format!("{} is not a card of this node that could be used", cards.with))?;
    if let Some(e) = &other.why_not {
        return Err(format!("{} cannot be the second card: {e}", other.name));
    }
    let both = cards.mode == Mode::Lacp;
    if one && !both {
        return Err(format!("{} is in a group that speaks LACP, so another card can only work at once with it. For one that waits, take the group away first", cards.card));
    }
    if let Some(e) = other.not_lacp.as_ref().filter(|_| both) {
        return Err(format!("the two cards cannot work at once: {e}"));
    }
    let (mac, rest) = installed(h)?;
    let mut p = Plan { guarded: true, ..Plan::default() };
    let inside = |mac: &str, more: &str| format!("# {MARK}\n[Match]\nPermanentMACAddress={mac}\nType=ether\n\n[Network]\nBond={GROUP}\n{more}");
    // The same as the groups of the networks of the machines have.
    let mode = if both { "802.3ad\nLACPTransmitRate=fast\nTransmitHashPolicy=layer3+4" } else { "active-backup" };
    // The new one works from the start: whoever confirms proves that it leads somewhere, and the one of today was proved already.
    let texts = [
        format!("# {MARK}\n[NetDev]\nName={GROUP}\nKind=bond\nMACAddress={mac}\n\n[Bond]\nMode={mode}\nMIIMonitorSec=100ms\n"),
        format!("# {MARK}\n[Match]\nName={GROUP}\n{rest}"),
        inside(&other.mac, if both { "" } else { "PrimarySlave=yes\n" }),
        inside(&mac, ""),
    ];
    for (path, text) in FILES.into_iter().zip(texts).filter(|(path, _)| !one || *path == FILES[2]) {
        p.file(path, None, text);
    }
    p.wake.push((Verb::Reload, UNIT.into()));
    let l = links(h)?;
    let l = l.iter().find(|l| l.name == if one { GROUP } else { &cards.card }).ok_or("the card of today is gone")?;
    p.arrival = Some(Arrival { link: GROUP.into(), through: (!both).then(|| other.name.clone()), both, addresses: r.addresses, gateways: l.gateways() });
    p.warnings = vec![
        format!("The node keeps its address and answers through {} from then on. {} waits, and takes over if the other one loses its cable.", other.name, cards.card),
        "Both have to reach the same network. The switch needs no settings for this.".into(),
        "The node does not answer for a second or two. Some switches take half a minute to let a card that was off speak.".into(),
    ];
    if both {
        p.warnings[0] = format!("The node keeps its address and answers through {} and {} at once. If one of them fails, it goes on through the other.", cards.card, other.name);
        p.warnings[1] = format!("The switch needs those two ports in one group of LACP before this. If it does not answer to LACP on both within {} seconds, all is put back.", ANSWERS.as_secs());
        p.warnings[2] = "The node does not answer for some seconds, while the switch and the node agree.".into();
        p.warnings.push(ALONE.into());
    }
    if one {
        p.warnings[2] = format!("The node goes on answering through {} meanwhile.", cards.card);
    } else if gives(&rest) {
        p.warnings[2] = "The node does not answer until it is given its address again through the new card. It takes seconds, or a minute if the switch waits to let a card speak. If it does not get the same address, all is put back.".into();
    }
    if other.cable.is_none() {
        p.warnings.push(format!("{} is off, so it is not known whether it has a cable. If it does not, all is put back.", other.name));
    }
    Ok(p)
}

/// Many switches turn off a port of a group on which nobody speaks LACP, and no node can know whether this one does.
const ALONE: &str = "With one card the node does not speak LACP. The switch has to let its port work also then, or the node is not reached if this is undone.";

/// The same address, on the card of before. With LACP it is done in two steps, because a card that stops speaking it is not reached
/// until the switch notices: first the other card comes out, which nobody feels, and the group goes when the switch does not
/// speak LACP with it any more. `quiet` is what was measured when the group was made.
pub fn back(h: &Host, mut c: Change, quiet: Option<u64>) -> Step1<Change> {
    let one = alone(h);
    let g = group(h).unwrap_or_default();
    let lacp = g.mode == Mode::Lacp;
    c.warnings = vec!["The node keeps its address and goes through one card, as before.".into()];
    // With some file gone already, somebody took it apart.
    if c.steps.len() != FILES.len() && !one {
        if lacp {
            c.warnings.push(ALONE.into());
        }
        return Ok(c);
    }
    let (mac, _) = installed(h)?;
    let all = links(h)?;
    let (Some(l), Some(now)) = (all.iter().find(|l| is_card(h, l) && l.mac() == mac), all.iter().find(|l| l.name == GROUP)) else { return Err(format!("the card of {INSTALLED}, {mac}, is not in this node, so the node would be left without a network")) };
    let name = &l.name;
    if !g.cable(name) {
        return Err(format!("{name} has no cable now, and it would be the only way to the node"));
    }
    let mut to = Arrival { link: name.clone(), through: None, both: false, addresses: now.addresses(), gateways: now.gateways() };
    if lacp && !one && heard(h) {
        c.steps.retain(|s| matches!(s, Step::File { path, .. } if path == FILES[2]));
        to.link = GROUP.into();
        c.points = vec!["way.one.back".into()];
        c.warnings = vec![
            format!("The node keeps its address and goes on through {name} alone, which goes on speaking LACP with the switch. Nothing has to be changed in the switch, and it can stay so."),
            "The group is not taken away yet. That is another step, for when the switch does not speak LACP with that card any more.".into(),
        ];
        if !g.cards.iter().any(|x| x.name == *name && g.joined(x)) {
            c.warnings.push(format!("The switch does not work with {name} as a part of the group now. If the node does not answer through it, all is put back."));
        }
        c.arrival = Some(to);
        return Ok(c);
    }
    if one && heard(h) {
        return Err(format!("the switch still speaks LACP with {name}, and without the group the node would not be reached until the switch notices. Take that port out of its group in the switch first"));
    }
    let top = above(h, GROUP);
    if !top.is_empty() {
        return Err(format!("the group is also used by {}", top.join(", ")));
    }
    if lacp {
        c.dark = Some(Dark { quiet });
        c.warnings.push("The switch does not speak LACP with the node any more, so nobody waits for it.".into());
        c.warnings.push(format!("The light of {name} goes and comes. Some switches take half a minute to let a card speak after that{}.", quiet.map_or(". It is not known how long this one takes".into(), |s| format!(". When the group was made, the node did not answer for {}", if s == 0 { "less than a second".into() } else { format!("some {s} s") }))));
    }
    c.arrival = Some(to);
    Ok(c)
}

/// Whether the node is where it had to be, with what it had. That somebody reaches it is for whoever confirms.
pub fn arrived(h: &Host, a: &Arrival) -> Step1<()> {
    // Before the address, because without a switch that answers nobody gives it.
    if a.both {
        agreed(h)?;
    }
    let all = links(h)?;
    let l = all.iter().find(|l| l.name == a.link).ok_or_else(|| format!("{} is not there", a.link))?;
    let (has, out) = (l.addresses(), l.gateways());
    if let Some(m) = a.addresses.iter().find(|x| !has.contains(x)) {
        return Err(format!("{} does not have the address {m} of the node", a.link));
    }
    if let Some(m) = a.gateways.iter().find(|x| !out.contains(x)) {
        return Err(format!("{} does not have the way out of before, {m}", a.link));
    }
    // The card of before alone, in the same group.
    if a.link == GROUP && !a.both && a.through.is_none() && group(h).is_none_or(|g| g.cards.len() != 1) {
        return Err("the other card did not come out of the group".into());
    }
    if let Some(t) = &a.through {
        let g = group(h).unwrap_or_default();
        if g.cards.iter().any(|c| c.name == *t && !c.cable) {
            return Err(format!("{t} has no cable, or what is at the other end is off"));
        }
        if g.active != *t {
            return Err(format!("{t} is not the one that works"));
        }
    }
    Ok(())
}

/// A card that just got light can lose what it asks for the address with, and systemd-networkd asks again some 4 seconds later:
/// too late for a node that has to be back in its cluster in 5. Asking anew loses what the card already has, so it is only
/// done while it has nothing, and with time for a server that is slow.
pub fn ask_again(h: &Host, a: &Arrival, since: Duration, last: Duration) -> bool {
    let wait = Duration::from_millis(if since < Duration::from_secs(4) { 1500 } else { 5000 });
    if since < last + wait || (a.both && agreed(h).is_err()) {
        return false;
    }
    if !links(h).is_ok_and(|all| all.iter().any(|l| l.name == a.link && l.addresses().is_empty())) {
        return false;
    }
    if let Err(e) = h.ask("networkctl", &["reconfigure", &a.link]) {
        eprintln!("The address of {} was not asked for again: {e}", a.link);
    }
    true
}

/// Before the card of today comes out, the other one does. If not, for a moment both speak with the same MAC, and the kernel
/// takes the IPv6 address of the card for one that somebody else has: it stays without IPv6 until it is turned off and on.
/// It is not worth failing for, because the way itself does not depend on it.
/// When only the other one goes, systemd-networkd forgets it inside.
pub fn aside(h: &Host) {
    let Some(g) = group(h).filter(|_| !made(h) || alone(h)) else { return };
    let (Ok((mac, _)), Ok(all)) = (installed(h), links(h)) else { return };
    let Some(today) = all.iter().find(|l| is_card(h, l) && l.mac() == mac) else { return };
    // Without a cable it would be the last way that is left.
    if !g.cable(&today.name) {
        return;
    }
    for c in g.cards.iter().filter(|c| c.name != today.name) {
        if let Err(e) = h.ask("ip", &["link", "set", "dev", &c.name, "nomaster"]) {
            eprintln!("{} did not come out of the group before the other one: {e}", c.name);
        }
    }
}

/// Takes away a group of ours that is not used any more, and says whether there is none. The mode of one that exists does
/// not change, so the next one begins anew. systemd-networkd lets go of the card of today and leaves the other one
/// inside, where it speaks with the address of the first through another port of the switch.
pub fn tidy(h: &Host) -> Step1<bool> {
    if !h.exists(&format!("{CARDS}/{GROUP}")) {
        return Ok(true);
    }
    let Some(Group { cards: inside, .. }) = group(h) else { return Ok(false) };
    let all = links(h)?;
    if !inside.is_empty() {
        let (mac, _) = installed(h)?;
        if all.iter().any(|l| l.mac() == mac && inside.iter().any(|c| c.name == l.name)) {
            return Ok(false);
        }
    }
    if !above(h, GROUP).is_empty() || all.iter().any(|l| l.name == GROUP && !l.addresses().is_empty()) {
        return Ok(false);
    }
    h.ask("ip", &["link", "delete", "dev", GROUP, "type", "bond"])?;
    Ok(true)
}

/// systemd-networkd does not notice that `aside` took a card out of its group (seen in 255, of Ubuntu 24.04, and not in 257, of Debian 13). When
/// that card has its file again it takes it for one that is inside already, says that all is done and leaves it out.
/// So one that does not come in by itself is put in here. The kernel only takes one that is off, and turns it on itself.
fn let_in(h: &Host) {
    if !FILES.iter().all(|f| h.exists(f)) || !h.text(FILES[0]).contains("\nMode=802.3ad\n") {
        return;
    }
    let (since, inside) = (Instant::now(), || group(h).map_or(0, |g| g.cards.len()));
    while inside() < 2 && since.elapsed() < Duration::from_secs(8) {
        std::thread::sleep(Duration::from_millis(200));
        // Coming in by itself takes it much less than this.
        if since.elapsed() < Duration::from_secs(2) || inside() != 1 {
            continue;
        }
        let (text, all) = (h.text(FILES[2]), links(h).unwrap_or_default());
        let Some(l) = all.iter().find(|l| is_card(h, l) && Some(l.mac().as_str()) == value(&text, "PermanentMACAddress")) else { return };
        let put = |more: &[&str]| h.ask("ip", &[&["link", "set", "dev", &l.name], more].concat());
        if let Err(e) = put(&["down"]).and_then(|_| put(&["master", GROUP])) {
            eprintln!("{} did not come into the group: {e}", l.name);
        }
    }
}

/// When systemd-networkd was already told. It is not worth failing for: `tend` tries again.
pub fn settled(h: &Host) {
    let_in(h);
    let since = Instant::now();
    while alone(h) && group(h).is_some_and(|g| g.cards.len() > 1) && since.elapsed() < Duration::from_secs(5) {
        aside(h);
        std::thread::sleep(Duration::from_millis(200));
    }
    while !made(h) && since.elapsed() < Duration::from_secs(5) {
        match tidy(h) {
            Ok(true) => return,
            Ok(false) => {}
            Err(e) => eprintln!("The group of cards was not taken away yet: {e}"),
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

pub fn tend(h: &Host) -> Step1<()> {
    // Its card had no cable when the other one had to come out.
    if alone(h) {
        aside(h);
    }
    if made(h) { Ok(()) } else { tidy(h).map(drop) }
}
