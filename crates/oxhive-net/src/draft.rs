//! Narrow rules in the place of a wide one. They are asked about what was seen in the last weeks with the same code
//! that builds the filter, so what they would have stopped is known before anything changes. Nothing here changes
//! the rules: that is done as any other change, by whoever reads this.

use crate::engine::{Engine, now, read_json, write_atomic};
use crate::error::{Error, Result};
use crate::explain::{Asked as Ask, Query, Verdict};
use crate::host::Host;
use crate::model::*;
use crate::seen::{self, Machine, Missing, Told, Watched};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::net::{Ipv4Addr, Ipv6Addr};
use std::path::Path;

/// Days with at least half of their time looked at, before proposing anything.
const ENOUGH: usize = 7;
/// With more, the group mixes different things, and the rules would be read by nobody.
const MOST: usize = 12;
/// Whoever calls more ports than these is looking for something.
const SCAN: usize = 20;
/// With more addresses outside, whoever may call is whoever the wide rule said.
const BLOCKS: usize = 8;
const SHOWN: usize = 500;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Proposed {
    pub rule: Rule,
    /// Machines, or blocks of addresses outside, that called.
    pub seen: Vec<String>,
    /// Those that may too with this rule, and never did.
    pub never: Vec<String>,
    /// Those that may be called with this rule, and never were.
    pub uncalled: Vec<String>,
    pub days: u32,
    pub last: u64,
}

#[derive(Debug, Default, PartialEq, Serialize)]
pub struct Proposal {
    pub rules: Vec<Proposed>,
    /// Why there are none, if it is not that nothing was seen.
    pub none: Option<String>,
    /// To be chosen one by one, with the reason.
    pub left: Vec<Left>,
    pub left_more: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Left {
    pub network: String,
    pub call: Told,
    pub why: &'static str,
}

/// What the draft would have done with what was seen.
#[derive(Debug, Default, PartialEq, Serialize)]
pub struct Outcome {
    /// Those that the rules of now let in through the wide one, or through any other.
    pub calls: usize,
    pub stopped: Vec<Stopped>,
    pub stopped_more: usize,
    /// It is not known what would happen with them.
    pub unknown: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Stopped {
    pub network: String,
    pub call: Told,
}

/// How much is known of each network where the machines of the rule are.
#[derive(Debug, PartialEq, Serialize)]
pub struct Covered {
    pub network: String,
    pub on: bool,
    /// It is between nodes: its rules are written there, and not in this one.
    pub shared: bool,
    pub fault: Option<String>,
    pub days: Vec<Watched>,
    pub missing: Missing,
    pub off: Vec<Machine>,
    pub trimmed: Option<u32>,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct View {
    pub wide: Rule,
    pub networks: Vec<Covered>,
    pub proposal: Proposal,
    pub draft: Option<Vec<Rule>>,
    /// There was a draft for a rule with this name that was not as it is now.
    pub stale: bool,
    pub outcome: Option<Outcome>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Draft {
    wide: Rule,
    rules: Vec<Rule>,
}

type Drafts = BTreeMap<String, Draft>;

/// The rules that there were until a change.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Past {
    /// Until when.
    pub until: u64,
    pub rules: Vec<Rule>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exits: Vec<Exit>,
}

/// One call of those that are asked about.
struct Call<'a> {
    network: &'a str,
    told: &'a Told,
}

fn members<'a>(d: &'a Desired, group: &str) -> BTreeSet<&'a str> {
    d.groups.iter().filter(|g| g.name == group).flat_map(|g| &g.vms).map(String::as_str).collect()
}

fn ports<'a>(d: &'a Desired, vm: &'a str) -> impl Iterator<Item = &'a Port> {
    d.ports.iter().filter(move |p| p.vm == vm)
}

/// All the addresses that a machine may use are in the block, and none is of IPv6, which the block does not have.
fn inside(d: &Desired, vm: &str, c: Cidr) -> bool {
    ports(d, vm).all(|p| {
        let Some(n) = d.network(&p.network) else { return false };
        let own: Vec<Cidr> = if p.ips.is_empty() { n.cidrs.clone() } else { p.ips.iter().map(|ip| (*ip).into()).collect() };
        n.ipv6.is_none() && !p.any_address && own.iter().all(|x| c.contains(*x))
    })
}

/// Whether everything that `r` allows was already allowed by `wide`. In doubt, no.
pub fn narrower(d: &Desired, wide: &Rule, r: &Rule) -> bool {
    let from = match (&wide.from, &r.from) {
        (Source::Group(a), Source::Group(b)) => members(d, b).is_subset(&members(d, a)),
        // Only the address of one of its machines, where nobody else can have it: not on a cable, nor behind a router.
        (Source::Group(a), Source::Cidr(c)) => {
            let its = |p: &Port| p.ips.contains(&c.base());
            c.base() == c.last() && d.ports.iter().any(its) && d.networks.iter().all(|n| matches!(n.kind, Kind::Local { .. }))
                && d.ports.iter().all(|p| !p.any_address && (!its(p) || members(d, a).contains(p.vm.as_str())))
        }
        (Source::Cidr(a), Source::Cidr(b)) => a.contains(*b),
        (Source::Cidr(a), Source::Group(b)) => members(d, b).iter().all(|vm| inside(d, vm, *a)),
        (Source::Cidr6(a), Source::Cidr6(b)) => a.contains(*b),
        _ => false,
    };
    from && members(d, &r.to).is_subset(&members(d, &wide.to)) && r.services.iter().all(|s| wide.services.iter().any(|w| w.covers(*s)))
}

/// The same declaration with other rules in the place of the wide one.
fn instead(d: &Desired, wide: &str, rules: &[Rule]) -> Desired {
    let mut d = d.clone();
    d.rules.retain(|r| r.name != wide);
    d.rules.extend(rules.iter().cloned());
    d
}

/// One address of whoever called: the one it has, or one of its block that is of no machine.
fn end(d: &Desired, vm: &Option<String>, w: &seen::Who) -> Option<String> {
    if let Some(vm) = vm {
        return Some(vm.clone());
    }
    if w.card.is_some() {
        return None;
    }
    if let Ok(c) = w.ip.parse::<Cidr6>() {
        // Not in the block of a network: there it could be a machine that made an address for itself.
        let ours = |ip: Ipv6Addr| d.networks.iter().flat_map(|n| &n.ipv6).any(|s| s.blocks().iter().any(|b| b.contains(ip.into())));
        let some = (0..=d.networks.len() as u128).map(|n| Ipv6Addr::from(u128::from(c.base()) + (n << 64) + 1));
        return some.into_iter().find(|ip| c.contains((*ip).into()) && !ours(*ip)).map(|ip| ip.to_string());
    }
    let c: Cidr = w.ip.parse().ok()?;
    let (a, b) = (u32::from(c.base()), u32::from(c.last()));
    (a..=b).rev().map(Ipv4Addr::from).find(|ip| c.is_host(*ip) && !d.ports.iter().any(|p| p.ips.contains(ip))).map(|ip| ip.to_string())
}

/// If the declaration lets it in. Nothing if it cannot be known.
fn enters(all: &Ask, d: &Desired, c: &Call) -> Option<bool> {
    let service: Service = c.told.service.parse().ok().filter(|s: &Service| s.is_single())?;
    let (from, mut to) = (end(d, &c.told.from_vm, &c.told.from)?, c.told.to_vm.clone()?);
    if let Ok(ip) = c.told.to.ip.parse::<Ipv6Addr>() {
        // With a name it would be asked about IPv4. The one it was given gets in as any other of its own.
        let p = ports(d, &to).find(|p| p.network == c.network)?;
        let [own, cable] = d.network(c.network)?.ipv6.as_ref()?.of(p.mac);
        to = if Cidr6::LINK.contains(ip.into()) { cable } else { own }.to_string();
    }
    let e = all.explain(&Query { from, to, service }).ok()?;
    match e.paths.iter().find(|p| p.network.as_deref() == Some(c.network))?.verdict {
        Verdict::Allowed => Some(true),
        Verdict::Blocked => Some(false),
        Verdict::DependsOnIp => None,
    }
}

/// A rule for a part of a block that is kept whole: whether it was that part is not known.
fn in_part(rules: &[Rule], c: &Call) -> bool {
    c.told.from_vm.is_none() && rules.iter().any(|r| match &r.from {
        Source::Cidr(x) => c.told.from.ip.parse::<Cidr>().is_ok_and(|b| b.contains(*x) && *x != b),
        Source::Cidr6(x) => c.told.from.ip.parse::<Cidr6>().is_ok_and(|b| b.contains(*x) && *x != b),
        Source::Group(_) => false,
    })
}

fn outcome(d: &Desired, wide: &Rule, rules: &[Rule], calls: &[Call]) -> Result<Outcome> {
    let before = Ask::new(d)?;
    let next = instead(d, &wide.name, rules);
    let after = Ask::new(&next)?;
    let mut o = Outcome::default();
    for c in calls {
        match (enters(&before, d, c), enters(&after, &next, c)) {
            // It would not get in now either: the rules or the machines were others.
            (Some(false), _) if !in_part(std::slice::from_ref(wide), c) => {}
            (Some(true), Some(true)) => o.calls += 1,
            (Some(true), Some(false)) if !in_part(rules, c) => {
                o.calls += 1;
                o.stopped.push(Stopped { network: c.network.into(), call: c.told.clone() });
            }
            _ => o.unknown += 1,
        }
    }
    o.stopped_more = o.stopped.len().saturating_sub(SHOWN);
    o.stopped.truncate(SHOWN);
    Ok(o)
}

/// Few rules, from what was seen, that let in what the wide one did and nothing else.
fn propose(d: &Desired, wide: &Rule, calls: &[Call]) -> Result<Proposal> {
    let mut out = Proposal::default();
    let before = Ask::new(d)?;
    let without = instead(d, &wide.name, &[]);
    let after = Ask::new(&without)?;
    let mut tried: BTreeMap<&seen::Who, BTreeSet<&str>> = BTreeMap::new();
    for c in calls {
        tried.entry(&c.told.from).or_default().insert(&c.told.service);
    }
    // What nobody else would let in.
    let mut need: BTreeMap<Service, Vec<&Call>> = BTreeMap::new();
    for c in calls.iter().filter(|c| in_part(std::slice::from_ref(wide), c) && enters(&before, d, c) == Some(false)) {
        out.left.push(Left { network: c.network.into(), call: c.told.clone(), why: "The rule has only a part of its block" });
    }
    for c in calls.iter().filter(|c| enters(&before, d, c) == Some(true) && enters(&after, &without, c) == Some(false)) {
        let t = c.told;
        let why = if tried[&t.from].len() > SCAN {
            "It called more than 20 ports"
        } else if t.times <= 1 && !t.before {
            "Seen only once"
        } else {
            need.entry(t.service.parse().map_err(Error::internal)?).or_default().push(c);
            continue;
        };
        out.left.push(Left { network: c.network.into(), call: t.clone(), why });
    }

    let good = |r: &Rule| narrower(d, wide, r);
    let mut found: BTreeMap<(String, String), Proposed> = BTreeMap::new();
    for (service, calls) in need {
        // The smallest group that has all those that were called.
        let called: BTreeSet<&str> = calls.iter().filter_map(|c| c.told.to_vm.as_deref()).collect();
        let whole = members(d, &wide.to);
        let to = d.groups.iter().map(|g| (members(d, &g.name), &g.name)).filter(|(m, _)| called.is_subset(m) && m.is_subset(&whole)).min_by_key(|(m, n)| (m.len(), **n != wide.to));
        let to = to.map_or(wide.to.clone(), |(_, n)| n.clone());
        let rule = |from: Source| Rule { name: String::new(), from, to: to.clone(), services: vec![service] };

        let mut left: BTreeSet<&str> = calls.iter().filter_map(|c| c.told.from_vm.as_deref()).collect();
        let mut sources: Vec<(Source, Vec<&Call>, Vec<String>)> = vec![];
        loop {
            // One where at least half of them were seen: the others get in too, and that is said.
            let best = d.groups.iter().map(|g| (g, members(d, &g.name))).filter(|(g, m)| {
                let hits = m.intersection(&left).count();
                hits > 0 && hits * 2 >= m.len() && good(&rule(Source::Group(g.name.clone())))
            }).max_by_key(|(_, m)| (m.intersection(&left).count(), std::cmp::Reverse(m.len())));
            let Some((g, m)) = best else { break };
            let of: Vec<_> = calls.iter().copied().filter(|c| c.told.from_vm.as_deref().is_some_and(|v| m.contains(v))).collect();
            let never = m.iter().filter(|v| !of.iter().any(|c| c.told.from_vm.as_deref() == Some(**v))).map(|v| v.to_string()).collect();
            left.retain(|v| !m.contains(v));
            sources.push((Source::Group(g.name.clone()), of, never));
        }
        let (mut outside, mut blocks) = (vec![], BTreeSet::new());
        for &c in &calls {
            match &c.told.from_vm {
                Some(vm) if left.contains(vm.as_str()) => {
                    // The address it called from, if it is really its own.
                    let own = c.told.from.ip.parse::<Ipv4Addr>().ok().filter(|ip| ports(d, vm).any(|p| p.ips.contains(ip))).map(|ip| Source::Cidr(ip.into())).filter(|s| good(&rule(s.clone())));
                    match own {
                        Some(s) => match sources.iter_mut().find(|x| x.0 == s) {
                            Some(x) => x.1.push(c),
                            None => sources.push((s, vec![c], vec![])),
                        },
                        None => out.left.push(Left { network: c.network.into(), call: c.told.clone(), why: "Its machine needs a group" }),
                    }
                }
                Some(_) => {}
                None => {
                    outside.push(c);
                    blocks.insert(c.told.from.ip.as_str());
                }
            }
        }
        if blocks.len() > BLOCKS {
            sources.push((wide.from.clone(), outside, vec![]));
        } else {
            for b in blocks {
                let of = outside.iter().copied().filter(|c| c.told.from.ip == b).collect();
                // If the wide one had less than the block, the part it had.
                let s = b.parse().map(Source::Cidr).or_else(|_| b.parse().map(Source::Cidr6)).ok().filter(|s| good(&rule(s.clone()))).unwrap_or(wide.from.clone());
                sources.push((s, of, vec![]));
            }
        }
        for (from, of, never) in sources {
            let r = rule(from);
            let key = (serde_json::to_string(&r.from)?, r.to.clone());
            let p = found.entry(key).or_insert_with(|| Proposed { rule: Rule { services: vec![], ..r }, seen: vec![], never: vec![], uncalled: vec![], days: 0, last: 0 });
            if !p.rule.services.contains(&service) {
                p.rule.services.push(service);
            }
            p.seen.extend(of.iter().map(|c| c.told.from_vm.clone().unwrap_or(c.told.from.ip.clone())));
            p.never.extend(never);
            // Until the end, those that were called.
            p.uncalled.extend(of.iter().filter_map(|c| c.told.to_vm.clone()));
            p.days = p.days.max(of.iter().map(|c| c.told.days).max().unwrap_or(0));
            p.last = p.last.max(of.iter().map(|c| c.told.last).max().unwrap_or(0));
        }
    }
    out.left_more = out.left.len().saturating_sub(SHOWN);
    out.left.truncate(SHOWN);
    if found.len() > MOST {
        out.none = Some(format!("It would take {} rules: these machines do different things. Make smaller groups first", found.len()));
        return Ok(out);
    }
    let mut taken: BTreeSet<String> = d.rules.iter().map(|r| r.name.clone()).chain(d.exits.iter().map(|x| x.name.clone())).collect();
    for mut p in found.into_values() {
        let who = if let Source::Group(g) = &p.rule.from { g.as_str() } else { "addresses" };
        let base: String = format!("{who}-to-{}", p.rule.to).chars().take(28).collect();
        p.rule.name = (1..).map(|n| if n == 1 { base.clone() } else { format!("{base}-{n}") }).find(|n| !taken.contains(n)).unwrap_or_default();
        taken.insert(p.rule.name.clone());
        p.uncalled = members(d, &p.rule.to).into_iter().filter(|m| !p.uncalled.iter().any(|x| x == m)).map(String::from).collect();
        let seen: BTreeSet<_> = p.seen.into_iter().collect();
        p.never.retain(|n| !seen.contains(n));
        p.never.sort();
        p.never.dedup();
        p.seen = seen.into_iter().collect();
        out.rules.push(p);
    }
    Ok(out)
}

fn check(d: &Desired, wide: &Rule, rules: &[Rule]) -> Result<()> {
    if rules.len() > 100 {
        return Err(Error::invalid("There are too many rules in the draft"));
    }
    if let Some(r) = rules.iter().find(|r| !narrower(d, wide, r)) {
        return Err(Error::invalid(format!("Rule {} would let in something that {} does not. A draft only closes: write that one as any other rule", r.name, wide.name)));
    }
    instead(d, &wide.name, rules).validate()
}

fn drafts(dir: &Path) -> Result<Drafts> {
    Ok(read_json(&seen::folder(dir).join("drafts.json"))?.unwrap_or_default())
}

/// The rules of other days, from the last ones, without those that are the same as now.
fn past(dir: &Path, d: &Desired, at: u64) -> Result<Vec<Past>> {
    let all: Vec<Past> = read_json(&seen::folder(dir).join("rules.json"))?.unwrap_or_default();
    let long = u64::from(seen::KEPT) * 86_400;
    Ok(all.into_iter().rev().filter(|p| p.until + long >= at && (&p.rules, &p.exits) != (&d.rules, &d.exits)).collect())
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Asked {
    /// The wide one.
    pub rule: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Write {
    pub rule: String,
    /// Without them, the draft is thrown away.
    pub rules: Option<Vec<Rule>>,
}

static FILE: std::sync::Mutex<()> = std::sync::Mutex::new(());

impl<H: Host> Engine<H> {
    pub fn draft(&self, a: &Asked) -> Result<View> {
        let d = self.in_effect()?.map(|s| s.desired).unwrap_or_default();
        let wide = d.rules.iter().find(|r| r.name == a.rule).ok_or_else(|| Error::invalid("There is no such rule"))?.clone();
        let kept = drafts(&self.dir)?.remove(&a.rule);
        let stale = kept.as_ref().is_some_and(|k| k.wide != wide || check(&d, &wide, &k.rules).is_err());
        let to = members(&d, &wide.to);
        let names: BTreeSet<_> = to.iter().flat_map(|vm| ports(&d, vm)).map(|p| p.network.as_str()).collect();
        let (mut networks, mut told) = (vec![], vec![]);
        for n in names.iter().filter_map(|n| d.network(n)) {
            let s = self.seen_whole(&d, &n.name, (now() / 86_400) as u32)?;
            let shared = n.shared().is_some();
            networks.push(Covered { network: n.name.clone(), on: s.on, shared, fault: s.fault, days: s.days, missing: s.missing, off: s.off, trimmed: s.trimmed });
            if !shared {
                told.push((n.name.as_str(), s.lines));
            }
        }
        let calls: Vec<_> = told.iter().flat_map(|(network, l)| l.iter().map(move |told| Call { network, told })).filter(|c| c.told.to_vm.as_deref().is_some_and(|v| to.contains(v))).collect();
        let good = |c: &Covered| c.days.iter().filter(|d| d.seconds >= 43_200).count();
        let least = networks.iter().filter(|c| !c.shared).map(good).min().unwrap_or(0);
        let proposal = if least < ENOUGH {
            Proposal { none: Some(format!("Rules are proposed after {ENOUGH} days, and there are {least} of all the networks of these machines")), ..Proposal::default() }
        } else {
            propose(&d, &wide, &calls)?
        };
        let draft = kept.filter(|_| !stale).map(|k| k.rules);
        let outcome = draft.as_ref().map(|r| outcome(&d, &wide, r, &calls)).transpose()?;
        Ok(View { wide, networks, proposal, draft, stale, outcome })
    }

    pub fn write_draft(&self, w: &Write) -> Result<View> {
        let d = self.in_effect()?.map(|s| s.desired).unwrap_or_default();
        let wide = d.rules.iter().find(|r| r.name == w.rule).ok_or_else(|| Error::invalid("There is no such rule"))?;
        {
            let _file = FILE.lock().unwrap_or_else(|e| e.into_inner());
            let mut all = drafts(&self.dir)?;
            // Those of rules that are gone are of nobody.
            all.retain(|n, _| d.rules.iter().any(|r| r.name == *n));
            match &w.rules {
                Some(rules) => {
                    check(&d, wide, rules)?;
                    all.insert(w.rule.clone(), Draft { wide: wide.clone(), rules: rules.clone() });
                }
                None => drop(all.remove(&w.rule)),
            }
            std::fs::create_dir_all(seen::folder(&self.dir))?;
            write_atomic(&seen::folder(&self.dir).join("drafts.json"), &all)?;
        }
        self.draft(&Asked { rule: w.rule.clone() })
    }

    pub fn past_rules(&self) -> Result<Vec<Past>> {
        let d = self.in_effect()?.map(|s| s.desired).unwrap_or_default();
        past(&self.dir, &d, now())
    }

    /// Keeps the rules that there were, to go back to them. A change is not stopped by this.
    pub(crate) fn keep_rules(&self, before: &Desired) {
        let keep = || {
            let _file = FILE.lock().unwrap_or_else(|e| e.into_inner());
            let path = seen::folder(&self.dir).join("rules.json");
            let mut all: Vec<Past> = read_json(&path).unwrap_or_else(|e| {
                eprintln!("WARNING: {e}. The rules of other days begin again");
                None
            }).unwrap_or_default();
            let (at, long) = (now(), u64::from(seen::KEPT) * 86_400);
            all.retain(|p| p.until + long >= at);
            all.push(Past { until: at, rules: before.rules.clone(), exits: before.exits.clone() });
            let many = all.len().saturating_sub(200);
            all.drain(..many);
            std::fs::create_dir_all(seen::folder(&self.dir))?;
            write_atomic(&path, &all)
        };
        if let Err(e) = keep() {
            eprintln!("WARNING: the rules of before cannot be kept, so it will not be possible to go back to them: {e}");
        }
    }
}

/// For the tests that go through every declaration.
#[doc(hidden)]
pub fn try_out(d: &Desired, rule: &str, told: &[(String, Told)], draft: Option<&[Rule]>) -> Result<(Proposal, Outcome)> {
    let wide = d.rules.iter().find(|r| r.name == rule).ok_or_else(|| Error::invalid("There is no such rule"))?;
    let calls: Vec<_> = told.iter().map(|(network, told)| Call { network, told }).collect();
    let p = propose(d, wide, &calls)?;
    let rules: Vec<_> = draft.map(<[Rule]>::to_vec).unwrap_or_else(|| p.rules.iter().map(|p| p.rule.clone()).collect());
    check(d, wide, &rules)?;
    let o = outcome(d, wide, &rules, &calls)?;
    Ok((p, o))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::seen::Who;
    use serde_json::json;

    fn desired() -> Desired {
        let vms = ["web-1", "web-2", "web-3", "old", "db-1", "db-2", "loose"];
        let ports: Vec<_> = vms.iter().enumerate().map(|(i, vm)| json!({ "vm": vm, "network": "lan", "mac": Mac([0x52, 0x54, 0, 0, 0, i as u8]), "ips": if *vm == "loose" { vec![] } else { vec![format!("10.0.0.{}", i + 1)] } })).collect();
        Desired::from_json(&json!({
            "nodes": [{ "name": "a", "ip": "0.0.0.0" }],
            "networks": [{ "name": "lan", "kind": { "vlan": { "vlan": 7, "interfaces": { "a": "eno2" } } }, "cidrs": ["10.0.0.0/24"] }],
            "ports": ports,
            "groups": [{ "name": "all", "vms": vms }, { "name": "web", "vms": ["web-1", "web-2", "web-3"] }, { "name": "db", "vms": ["db-1", "db-2"] }],
            "rules": [{ "name": "wide", "from": { "cidr": "0.0.0.0/0" }, "to": "all", "services": ["tcp/1-65535", "udp/1-65535", "icmp"] }],
        }).to_string()).unwrap_or_else(|e| panic!("{e}"))
    }

    fn call(from: &str, to: &str, service: &str, days: u32) -> (String, Told) {
        let who = |s: &str| match s.contains('/') {
            true => (Who { card: None, ip: s.into() }, None),
            false => {
                let d = desired();
                let p = d.ports.iter().find(|p| p.vm == s).unwrap().clone();
                (Who { card: Some(p.mac), ip: p.ips.first().map_or("10.0.0.99".into(), |i| i.to_string()) }, Some(p.vm))
            }
        };
        let ((from, from_vm), (to, to_vm)) = (who(from), who(to));
        ("lan".into(), Told { from, to, from_vm, to_vm, service: service.into(), days, times: days * 9, first: 5, last: 1000 + u64::from(days), before: false })
    }

    fn text(p: &Proposal) -> Vec<String> {
        p.rules.iter().map(|p| format!("{}: {} > {} {}", p.rule.name, serde_json::to_string(&p.rule.from).unwrap().replace(['"', '{', '}'], ""), p.rule.to, p.rule.services.iter().map(|s| s.to_string()).collect::<Vec<_>>().join(" "))).collect()
    }

    #[test]
    fn few_rules_are_proposed_and_each_says_why() {
        let mut seen = vec![
            call("web-1", "db-1", "tcp/5432", 9), call("web-2", "db-1", "tcp/5432", 3), call("web-1", "db-1", "tcp/5433", 9), call("web-2", "db-1", "tcp/5433", 9),
            call("old", "db-1", "tcp/3306", 4), call("198.51.100.0/24", "web-1", "tcp/443", 9),
            call("loose", "db-2", "tcp/22", 9),
        ];
        // Once, and everything.
        let mut once = call("old", "web-1", "tcp/8080", 1);
        once.1.times = 1;
        seen.push(once);
        seen.extend((1..=21).map(|p| call("203.0.113.0/24", "web-2", &format!("tcp/{p}"), 5)));
        let (p, o) = try_out(&desired(), "wide", &seen, None).unwrap();
        assert_eq!(text(&p), [
            "addresses-to-db: cidr:10.0.0.4 > db tcp/3306", "addresses-to-web: cidr:198.51.100.0/24 > web tcp/443", "web-to-db: group:web > db tcp/5432 tcp/5433",
        ]);
        let web = &p.rules[2];
        assert_eq!((&web.seen[..], &web.never[..], &web.uncalled[..], web.days), (&["web-1".to_string(), "web-2".into()][..], &["web-3".to_string()][..], &["db-2".to_string()][..], 9));
        let mut why: BTreeMap<_, usize> = BTreeMap::new();
        p.left.iter().for_each(|l| *why.entry(l.why).or_default() += 1);
        assert_eq!(why, [("It called more than 20 ports", 21), ("Seen only once", 1), ("Its machine needs a group", 1)].into());
        // What was left out is what would be stopped, and it is said.
        assert_eq!((o.calls, o.stopped.len(), o.unknown), (seen.len(), 23, 0));
    }

    #[test]
    fn ipv6_is_asked_as_any_other() {
        let mut d = desired();
        d.networks[0].ipv6 = serde_json::from_value(json!({ "cidr": "2001:db8:1::/64" })).unwrap();
        d.rules[0].from = Source::Group("all".into());
        let own = |vm: &str| {
            let p = d.ports.iter().find(|p| p.vm == vm).unwrap();
            d.networks[0].ipv6.as_ref().unwrap().of(p.mac)
        };
        let six = |mut c: (String, Told), from: String, to: String| {
            (c.1.from.ip, c.1.to.ip) = (from, to);
            c
        };
        let ip = |vm: &str| own(vm)[0].to_string();
        let seen = [
            six(call("web-1", "db-1", "tcp/5432", 9), ip("web-1"), ip("db-1")),
            // With addresses that they made for themselves, and with those of the cable.
            six(call("web-2", "db-1", "tcp/5432", 9), "2001:db8:1::1234".into(), "2001:db8:1::5678".into()),
            six(call("web-3", "db-2", "tcp/5432", 9), own("web-3")[1].to_string(), own("db-2")[1].to_string()),
        ];
        let (p, o) = try_out(&d, "wide", &seen, None).unwrap();
        assert_eq!(text(&p), ["web-to-db: group:web > db tcp/5432"]);
        assert_eq!((o.calls, o.stopped.len(), o.unknown), (3, 0, 0));
        let other = Rule { name: "n".into(), from: Source::Group("web".into()), to: "db".into(), services: vec!["tcp/5433".parse().unwrap()] };
        let (_, o) = try_out(&d, "wide", &seen, Some(&[other])).unwrap();
        assert_eq!((o.calls, o.stopped.len(), o.unknown), (3, 3, 0));

        // From outside, also with a block that has the one of the network.
        d.rules[0].from = Source::Cidr6("::/0".parse().unwrap());
        let seen: Vec<_> = ["2001:db8:1::/48", "2001:db8:7::/48"].map(|b| six(call(b, "web-1", "tcp/443", 9), b.into(), own("web-1")[0].to_string())).into();
        let (p, o) = try_out(&d, "wide", &seen, None).unwrap();
        assert_eq!(text(&p), ["addresses-to-web: cidr6:2001:db8:1::/48 > web tcp/443", "addresses-to-web-2: cidr6:2001:db8:7::/48 > web tcp/443"]);
        assert_eq!((o.calls, o.stopped.len(), o.unknown), (2, 0, 0));
        // A block of IPv4 lets none of them in, and of a part of one it is not known.
        let part = Rule { name: "n".into(), from: Source::Cidr6("2001:db8:7:1::/64".parse().unwrap()), to: "web".into(), services: vec!["tcp/443".parse().unwrap()] };
        let (_, o) = try_out(&d, "wide", &seen, Some(std::slice::from_ref(&part))).unwrap();
        assert_eq!((o.calls, o.stopped.len(), o.unknown), (1, 1, 1));
        d.rules[0] = Rule { name: "wide".into(), ..part };
        let (p, o) = try_out(&d, "wide", &seen, None).unwrap();
        assert_eq!((p.rules.len(), p.left.len(), o.calls, o.unknown), (0, 1, 0, 1));
        assert_eq!(p.left[0].why, "The rule has only a part of its block");
    }

    #[test]
    fn many_from_outside_are_anybody_and_too_many_rules_are_none() {
        let seen: Vec<_> = (0..200).map(|i| call(&format!("198.18.{i}.0/24"), "web-1", "tcp/443", 9)).collect();
        let (p, o) = try_out(&desired(), "wide", &seen, None).unwrap();
        assert_eq!(text(&p), ["addresses-to-web: cidr:0.0.0.0/0 > web tcp/443"]);
        assert_eq!((o.calls, o.stopped.len()), (200, 0));

        // Every one calls each machine from its own block.
        let mut d = desired();
        d.groups.extend(["web-1", "web-2", "web-3", "old"].map(|v| Group { name: format!("g-{v}"), vms: [v.to_string()].into() }));
        let seen: Vec<_> = (0..16).map(|i| call(&format!("198.18.{i}.0/24"), ["web-1", "web-2", "web-3", "old"][i % 4], &format!("tcp/{}", 80 + i), 9)).collect();
        let (p, _) = try_out(&d, "wide", &seen, None).unwrap();
        assert!(p.rules.is_empty() && p.none.as_ref().is_some_and(|n| n.contains("16 rules")), "{p:?}");
    }

    #[test]
    fn a_draft_only_closes_and_what_it_cannot_know_it_says() {
        let d = desired();
        let rule = |from: serde_json::Value, to: &str, s: &str| Rule { name: "n".into(), from: serde_json::from_value(from).unwrap(), to: to.into(), services: vec![s.parse().unwrap()] };
        let seen = [call("198.51.100.0/24", "web-1", "tcp/443", 9), call("web-1", "db-1", "tcp/5432", 9), ("lan".to_string(), Told { service: "gre".into(), ..call("web-1", "db-1", "icmp", 2).1 })];
        // Part of a block: whether it was that part is not known.
        let (_, o) = try_out(&d, "wide", &seen, Some(&[rule(json!({ "cidr": "198.51.100.8/32" }), "web", "tcp/443")])).unwrap();
        assert_eq!((o.calls, o.stopped.len(), o.unknown), (1, 1, 2));
        let mut narrow = d.clone();
        narrow.rules = vec![Rule { name: "wide".into(), ..rule(json!({ "group": "web" }), "db", "tcp/5000-6000") }];
        for (r, good) in [
            (rule(json!({ "group": "web" }), "db", "tcp/5432"), true),
            // On a cable, anybody could say that it has that address.
            (rule(json!({ "cidr": "10.0.0.1/32" }), "db", "tcp/5432"), false),
            (rule(json!({ "group": "all" }), "db", "tcp/5432"), false), (rule(json!({ "group": "web" }), "all", "tcp/5432"), false),
            (rule(json!({ "group": "web" }), "db", "tcp/22"), false), (rule(json!({ "group": "web" }), "db", "udp/5432"), false),
            (rule(json!({ "cidr": "10.0.0.5/32" }), "db", "tcp/5432"), false), (rule(json!({ "cidr": "10.0.0.0/30" }), "db", "tcp/5432"), false),
        ] {
            assert_eq!(try_out(&narrow, "wide", &[], Some(std::slice::from_ref(&r))).is_ok(), good, "{r:?}");
        }
        narrow.networks[0].kind = Kind::Local { node: "a".into() };
        assert!(narrower(&narrow, &narrow.rules[0], &rule(json!({ "cidr": "10.0.0.1/32" }), "db", "tcp/5432")));
        assert!(!narrower(&narrow, &narrow.rules[0], &rule(json!({ "cidr": "10.0.0.5/32" }), "db", "tcp/5432")));
        // A group also has IPv6, and a block of IPv4 did not let it in.
        let mut six = d.clone();
        six.networks[0].ipv6 = serde_json::from_value(json!({ "cidr": "2001:db8:1::/64" })).unwrap();
        assert!(!narrower(&six, &six.rules[0], &rule(json!({ "group": "web" }), "db", "tcp/5432")));
        assert!(narrower(&six, &six.rules[0], &rule(json!({ "cidr": "10.0.0.1/32" }), "db", "tcp/5432")));
    }

    #[test]
    fn the_rules_of_other_days_are_there_and_the_same_ones_are_not() {
        let dir = std::env::temp_dir().join(format!("oxhive-past-{}", std::process::id()));
        std::fs::create_dir_all(seen::folder(&dir)).unwrap();
        let d = desired();
        let old = Past { until: 5_000_000, rules: vec![], exits: vec![] };
        let list = [Past { until: 100, ..old.clone() }, Past { until: 4_000_000, rules: d.rules.clone(), exits: vec![] }, old.clone()];
        write_atomic(&seen::folder(&dir).join("rules.json"), &list).unwrap();
        assert_eq!(past(&dir, &d, 5_000_100).unwrap(), [old]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
