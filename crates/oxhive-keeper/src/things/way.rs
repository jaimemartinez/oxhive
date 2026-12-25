//! The way to the node through two cards: one works and the other waits. Only over the network that Oxhive
//! itself wrote for systemd-networkd, whose file is not touched: ours go before it, and without them
//! all is as it was. The design is in docs/NETWORKS-NODE.md.

use super::{MARK, Plan, Step1, fixed, point, told, unknown};
use crate::host::{Host, value};
use crate::proto::{Arrival, Card, Cards, Point, Road, Step, Verb, gives};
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
const BONDING: &str = "/proc/net/bonding/oxnode0";
const CARDS: &str = "/sys/class/net";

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
    Card { name: l.name.clone(), mac: l.mac(), cable, speed: text("speed").trim().parse().ok().filter(|s| (1..u32::MAX).contains(s)), why_not: None }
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

/// What the kernel says of the group: the one that works, and each card with whether it has a cable.
fn group(h: &Host) -> Option<(String, Vec<(String, bool)>)> {
    let text = h.read(BONDING).ok()??;
    let (mut active, mut cards) = (String::new(), vec![]);
    for (k, v) in text.lines().filter_map(|l| l.split_once(": ")) {
        match (k.trim(), v.trim()) {
            ("Currently Active Slave", v) => active = v.into(),
            ("Slave Interface", v) => cards.push((v.to_string(), false)),
            ("MII Status", v) => if let Some(c) = cards.last_mut() { c.1 = v == "up" },
            _ => {}
        }
    }
    Some((active, cards))
}

fn made(h: &Host) -> bool {
    FILES.iter().any(|f| h.exists(f))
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
        let (active, inside) = group(h).unwrap_or_default();
        out.active = Some(active).filter(|a| !a.is_empty() && a != "None");
        for (name, up) in inside {
            let l = all.iter().find(|l| l.name == name).ok_or_else(|| format!("nothing is known of {name}"))?;
            out.group.push(Card { cable: Some(up), ..card(h, l) });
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
    for o in all.iter().filter(|o| o.name != l.name && is_card(h, o)) {
        let mut c = card(h, o);
        c.why_not = why_not(h, o, &c);
        out.others.push(c);
    }
    Ok(())
}

/// Nothing while there is one card: that is as good as it was, and it is offered apart.
pub fn look(h: &Host) -> Vec<Point> {
    if !made(h) {
        return vec![];
    }
    let p = point(POINT, "Cards of the way to the node", "Both with a cable, and one of them working", "With one of them out, the node has only one way left, and nobody notices until that one fails too.");
    let r = road(h);
    if let Some(e) = r.why_not {
        return vec![unknown(p, e)];
    }
    let without: Vec<&str> = r.group.iter().filter(|c| c.cable != Some(true)).map(|c| c.name.as_str()).collect();
    let is = match (&r.active, r.group.len()) {
        (Some(a), 2) if without.is_empty() => format!("{a} works, {} waits", r.group.iter().find(|c| c.name != *a).map_or("the other", |c| &c.name)),
        (_, 2) if !without.is_empty() => format!("Without a cable: {}", without.join(", ")),
        (_, n) => format!("{n} of 2 cards are in the group"),
    };
    let good = r.group.len() == 2 && without.is_empty() && r.active.is_some();
    vec![fixed(told(p, is, good), Some("look at the cable, the switch and the card".into()))]
}

pub fn plan(h: &Host, points: &[String], cards: Option<&Cards>) -> Step1<Plan> {
    if points != [POINT] {
        return Err("that is not one of the things that are looked at".into());
    }
    if made(h) {
        return Err("the node already has its files for two cards. Undo that first".into());
    }
    let cards = cards.ok_or("it does not say which cards")?;
    let r = road(h);
    if let Some(e) = r.why_not {
        return Err(e);
    }
    if r.card.as_ref() != Some(&cards.card) {
        return Err(format!("the way to the node is not {} any more. Look at it again", cards.card));
    }
    let other = r.others.iter().find(|c| c.name == cards.with).ok_or_else(|| format!("{} is not a card of this node that could be used", cards.with))?;
    if let Some(e) = &other.why_not {
        return Err(format!("{} cannot be the second card: {e}", other.name));
    }
    let (mac, rest) = installed(h)?;
    let mut p = Plan { guarded: true, ..Plan::default() };
    let inside = |mac: &str, more: &str| format!("# {MARK}\n[Match]\nPermanentMACAddress={mac}\nType=ether\n\n[Network]\nBond={GROUP}\n{more}");
    // The new one works from the start: whoever confirms proves that it leads somewhere, and the one of today was proved already.
    let texts = [
        format!("# {MARK}\n[NetDev]\nName={GROUP}\nKind=bond\nMACAddress={mac}\n\n[Bond]\nMode=active-backup\nMIIMonitorSec=100ms\n"),
        format!("# {MARK}\n[Match]\nName={GROUP}\n{rest}"),
        inside(&other.mac, "PrimarySlave=yes\n"),
        inside(&mac, ""),
    ];
    for (path, text) in FILES.into_iter().zip(texts) {
        p.file(path, None, text);
    }
    p.wake.push((Verb::Reload, UNIT.into()));
    let l = links(h)?;
    let l = l.iter().find(|l| l.name == cards.card).ok_or("the card of today is gone")?;
    p.arrival = Some(Arrival { link: GROUP.into(), through: Some(other.name.clone()), addresses: r.addresses, gateways: l.gateways() });
    p.warnings = vec![
        format!("The node keeps its address and answers through {} from then on. {} waits, and takes over if the other one loses its cable.", other.name, cards.card),
        "Both have to reach the same network. The switch needs no settings for this.".into(),
        "The node does not answer for a second or two. Some switches take half a minute to let a card that was off speak.".into(),
    ];
    if gives(&rest) {
        p.warnings[2] = "The node does not answer until it is given its address again through the new card. It takes seconds, or a minute if the switch waits to let a card speak. If it does not get the same address, all is put back.".into();
    }
    if other.cable.is_none() {
        p.warnings.push(format!("{} is off, so it is not known whether it has a cable. If it does not, all is put back.", other.name));
    }
    Ok(p)
}

/// The same address, on the card of before.
pub fn back(h: &Host, steps: &[Step]) -> Step1<Option<Arrival>> {
    // With some file gone already, somebody took it apart.
    if steps.len() != FILES.len() {
        return Ok(None);
    }
    let (mac, _) = installed(h)?;
    let all = links(h)?;
    let (Some(l), Some(g)) = (all.iter().find(|l| is_card(h, l) && l.mac() == mac), all.iter().find(|l| l.name == GROUP)) else { return Err(format!("the card of {INSTALLED}, {mac}, is not in this node, so the node would be left without a network")) };
    if !group(h).is_some_and(|(_, c)| c.contains(&(l.name.clone(), true))) {
        return Err(format!("{} has no cable now, and it would be the only way to the node", l.name));
    }
    let top = above(h, GROUP);
    if !top.is_empty() {
        return Err(format!("the group is also used by {}", top.join(", ")));
    }
    Ok(Some(Arrival { link: l.name.clone(), through: None, addresses: g.addresses(), gateways: g.gateways() }))
}

/// Whether the node is where it had to be, with what it had. That somebody reaches it is for whoever confirms.
pub fn arrived(h: &Host, a: &Arrival) -> Step1<()> {
    let all = links(h)?;
    let l = all.iter().find(|l| l.name == a.link).ok_or_else(|| format!("{} is not there", a.link))?;
    let (has, out) = (l.addresses(), l.gateways());
    if let Some(m) = a.addresses.iter().find(|x| !has.contains(x)) {
        return Err(format!("{} does not have the address {m} of the node", a.link));
    }
    if let Some(m) = a.gateways.iter().find(|x| !out.contains(x)) {
        return Err(format!("{} does not have the way out of before, {m}", a.link));
    }
    if let Some(t) = &a.through {
        let (active, inside) = group(h).unwrap_or_default();
        if inside.contains(&(t.clone(), false)) {
            return Err(format!("{t} has no cable, or what is at the other end is off"));
        }
        if active != *t {
            return Err(format!("{t} is not the one that works"));
        }
    }
    Ok(())
}

/// Takes away a group of ours that is not used any more, and says whether there is none. The mode of one that exists does
/// not change, so the next one begins anew. systemd-networkd lets go of the card of today and leaves the other one
/// inside, where it speaks with the address of the first through another port of the switch.
pub fn tidy(h: &Host) -> Step1<bool> {
    if !h.exists(&format!("{CARDS}/{GROUP}")) {
        return Ok(true);
    }
    let Some((_, inside)) = group(h) else { return Ok(false) };
    let all = links(h)?;
    if !inside.is_empty() {
        let (mac, _) = installed(h)?;
        if all.iter().any(|l| l.mac() == mac && inside.iter().any(|(n, _)| *n == l.name)) {
            return Ok(false);
        }
    }
    if !above(h, GROUP).is_empty() || all.iter().any(|l| l.name == GROUP && !l.addresses().is_empty()) {
        return Ok(false);
    }
    h.ask("ip", &["link", "delete", "dev", GROUP, "type", "bond"])?;
    Ok(true)
}

/// When systemd-networkd was already told. It is not worth failing for: `tend` tries again.
pub fn settled(h: &Host) {
    let since = Instant::now();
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
    if made(h) { Ok(()) } else { tidy(h).map(drop) }
}
