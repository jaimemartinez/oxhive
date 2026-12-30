//! "Can A reach B?", answered with the same filter that is loaded on the node.

use crate::compile::{NO_EXIT, NodeConfig, compile};
use crate::error::{Error, Result};
use crate::model::*;
use crate::rules::{Block, FORWARD, Packet, Trace};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv6Addr};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Query {
    /// VM, or an address of IPv4 or IPv6. With one of IPv6, it is asked about IPv6.
    pub from: String,
    pub to: String,
    pub service: Service,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Allowed,
    /// The source VM has no fixed IPs and only some of those it may use would pass.
    DependsOnIp,
    Blocked,
}

/// What happens on one particular network.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Path {
    pub network: Option<String>,
    pub verdict: Verdict,
    pub rule: Option<String>,
    /// The one that lets it leave, if its machine needs one for that.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit: Option<String>,
    /// Where it is decided.
    pub point: String,
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Explanation {
    pub verdict: Verdict,
    pub summary: String,
    pub paths: Vec<Path>,
}

enum End<'a> {
    Vm(&'a str, Vec<&'a Port>),
    Outside(IpAddr),
}

fn resolve<'a>(d: &'a Desired, s: &str) -> Result<End<'a>> {
    if let Ok(ip) = s.parse::<IpAddr>() {
        return Ok(match d.ports.iter().find(|p| has(d, p, ip)) {
            Some(p) => End::Vm(&p.vm, vec![p]),
            None => End::Outside(ip),
        });
    }
    let ports: Vec<_> = d.ports.iter().filter(|p| p.vm == s).collect();
    match ports.first() {
        Some(p) => Ok(End::Vm(&p.vm, ports)),
        None => Err(Error::invalid(format!("I do not know {s:?}: use the name of a machine with a network, or an address"))),
    }
}

/// Whether it is an address of that card and of nobody else. Those of IPv6 that a machine makes for itself are not known.
pub(crate) fn has(d: &Desired, p: &Port, ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => p.ips.contains(&ip),
        IpAddr::V6(ip) => d.network(&p.network).and_then(|n| n.ipv6.as_ref()).is_some_and(|s| s.of(p.mac).contains(&ip)),
    }
}

/// The addresses of a question, which cannot be one of each kind.
pub(crate) fn addresses(q: &Query) -> Result<[Option<IpAddr>; 2]> {
    let both = [&q.from, &q.to].map(|e| e.parse::<IpAddr>().ok());
    match both {
        [Some(a), Some(b)] if a.is_ipv4() != b.is_ipv4() => Err(Error::invalid("One of them is an address of IPv4 and the other one of IPv6: nothing goes from one to the other")),
        _ => Ok(both),
    }
}

/// One that is of the network, and that is not the one that any card was given.
pub(crate) fn invented(net: &Network, ip: Ipv6Addr) -> bool {
    net.ipv6.as_ref().is_some_and(|s| s.blocks().iter().any(|b| b.contains(ip.into())))
}

fn blocked(network: Option<&Network>, point: &str, detail: String) -> Path {
    Path { network: network.map(|n| n.name.clone()), verdict: Verdict::Blocked, rule: None, exit: None, point: point.into(), detail }
}

/// With the machines of the other nodes as if they were here: they have the same protections and
/// the same rules on every node.
pub(crate) fn joined(d: &Desired) -> Desired {
    let mut out = d.clone();
    let mut taken = Taken::default();
    d.ports.iter().for_each(|p| drop(taken.add(p)));
    for n in &d.networks {
        let there = n.shared().into_iter().flat_map(|s| &s.peers).flat_map(|p| p.ports(&n.name));
        out.ports.extend(there.filter(|p| taken.add(p).is_empty()));
    }
    for n in &mut out.networks {
        if let Kind::Shared(s) = &mut n.kind {
            s.peers.clear();
        }
    }
    out
}

pub fn explain(d: &Desired, q: &Query) -> Result<Explanation> {
    Asked::new(d)?.explain(q)
}

/// To ask many things of the same declaration, which is compiled only once.
pub struct Asked {
    d: Desired,
    nodes: BTreeMap<String, NodeConfig>,
}

impl Asked {
    pub fn new(d: &Desired) -> Result<Self> {
        d.validate()?;
        let d = joined(d);
        let mut nodes = BTreeMap::new();
        for n in d.networks.iter().filter(|n| d.ports.iter().any(|p| p.network == n.name)) {
            let node = n.nodes()[0];
            if !nodes.contains_key(node) {
                nodes.insert(node.to_string(), compile(&d, node)?);
            }
        }
        Ok(Self { d, nodes })
    }

    pub fn explain(&self, q: &Query) -> Result<Explanation> {
        ways(self, q)
    }
}

fn ways(all: &Asked, q: &Query) -> Result<Explanation> {
    let d = &all.d;
    let walk = |src, dst, outside| walk(all, q, src, dst, outside);
    if !q.service.is_single() {
        return Err(Error::invalid("Ask about a single port, for example tcp/443"));
    }
    addresses(q)?;
    let (from, to) = (resolve(d, &q.from)?, resolve(d, &q.to)?);
    let mut paths = Vec::new();
    match (&from, &to) {
        (End::Vm(a, _), End::Vm(b, _)) if a == b => {
            return Err(Error::invalid("The source and the destination are the same machine"));
        }
        (End::Outside(_), End::Outside(_)) => {
            return Err(Error::invalid("Neither end is a machine: Oxhive does not filter that traffic"));
        }
        (End::Vm(_, a), End::Vm(_, b)) => {
            for src in a {
                for dst in b.iter().filter(|p| p.network == src.network) {
                    paths.push(walk(Some(src), Some(dst), None)?);
                }
            }
            if paths.is_empty() {
                paths.push(blocked(
                    None,
                    "between networks",
                    "They share no network and Oxhive does not route between networks. Connect them to a common one.".into(),
                ));
            }
        }
        (End::Outside(ip), End::Vm(_, b)) => {
            for dst in b {
                paths.push(walk(None, Some(dst), Some(*ip))?);
            }
        }
        (End::Vm(_, a), End::Outside(ip)) => {
            for src in a {
                paths.push(walk(Some(src), None, Some(*ip))?);
            }
        }
    }
    let best = |v| paths.iter().find(|p| p.verdict == v);
    let main = best(Verdict::Allowed).or(best(Verdict::DependsOnIp)).unwrap_or(&paths[0]);
    let word = match main.verdict {
        Verdict::Allowed => "YES",
        Verdict::DependsOnIp => "DEPENDS",
        Verdict::Blocked => "NO",
    };
    let summary = format!("{word}: {} → {} over {}. {} Decided at: {}.", q.from, q.to, q.service, main.detail, main.point);
    Ok(Explanation { verdict: main.verdict, summary, paths })
}

/// Follows the packet through a network. On a shared network both legs are followed
/// (source node and destination node); on a single node the result is the same.
fn walk(all: &Asked, q: &Query, src: Option<&Port>, dst: Option<&Port>, outside: Option<IpAddr>) -> Result<Path> {
    walk_in(&all.d, |node| all.nodes.get(node), q, src, dst, outside).map(|(p, _)| p)
}

/// Also with the chain where it was decided. `outside` is the end that is not a machine.
pub(crate) fn walk_to(d: &Desired, q: &Query, src: Option<&Port>, dst: Option<&Port>, outside: Option<IpAddr>) -> Result<(Path, String)> {
    let network = src.or(dst).and_then(|p| d.network(&p.network));
    let cfg = network.map(|n| compile(d, n.nodes()[0])).transpose()?;
    walk_in(d, |_| cfg.as_ref(), q, src, dst, outside)
}

fn walk_in<'a>(d: &Desired, compiled: impl Fn(&str) -> Option<&'a NodeConfig>, q: &Query, src: Option<&Port>, dst: Option<&Port>, outside: Option<IpAddr>) -> Result<(Path, String)> {
    let port = src.or(dst).ok_or_else(|| Error::internal("path without machines"))?;
    let net = d.network(&port.network).ok_or_else(|| Error::internal("port without a network"))?;
    let physical = matches!(net.kind, Kind::Vlan { .. });
    let [a, b] = addresses(q)?.map(|ip| if let Some(IpAddr::V6(ip)) = ip { Some(ip) } else { None });
    let six = a.is_some() || b.is_some();
    if six && net.ipv6.is_none() {
        return Ok((blocked(Some(net), "the network", format!("Network {} has no IPv6.", net.name)), String::new()));
    }
    if (src.is_none() || dst.is_none()) && !physical {
        if let Some(IpAddr::V6(ip)) = outside && invented(net, ip) {
            let detail = format!("No machine was given {ip} on {}. If one made it for itself, ask by the name of the machine.", net.name);
            return Ok((Path { verdict: Verdict::DependsOnIp, ..blocked(Some(net), "the address", detail) }, String::new()));
        }
        let detail = format!("Network {} is not connected to any physical network, so there is no path to the outside.", net.name);
        return Ok((blocked(Some(net), "the edge of the virtual network", detail), String::new()));
    }
    let node = net.nodes()[0];
    let cfg = compiled(node).ok_or_else(|| Error::internal("network without a filter"))?;
    let uplink = net.uplink(node);
    // A machine only calls an address of its cable from another one like it.
    let cable = [a, b].iter().flatten().any(|ip| Cidr6::LINK.contains((*ip).into()));
    let used = |p: &Port, asked: Option<Ipv6Addr>| if six { used6(net, p, asked, cable) } else { used(net, p) };
    let only = |ip: IpAddr| match ip {
        IpAddr::V4(ip) => Block::Four(ip.into()),
        IpAddr::V6(ip) => Block::Six(ip.into()),
    };
    let sources: Vec<Block> = match (outside, src) {
        (_, Some(p)) => used(p, a),
        (Some(ip), None) => vec![only(ip)],
        _ => return Err(Error::internal("path without a source")),
    };
    let targets: Vec<Block> = match (outside, dst) {
        (_, Some(p)) => used(p, b),
        (Some(ip), None) => vec![only(ip)],
        _ => return Err(Error::internal("path without a destination")),
    };
    let (input, output) = (src.map(Port::tap), dst.map(Port::tap));
    let mut hops = Vec::new();
    match (&uplink, &input, &output) {
        (Some(u), i, o) => {
            hops.extend(i.as_ref().map(|i| (i, u)));
            hops.extend(o.as_ref().map(|o| (u, o)));
        }
        (None, Some(i), Some(o)) => hops.push((i, o)),
        _ => {}
    }
    // Without an address of its own, it has none of those that are of others.
    let taken: Vec<Block> = match dst {
        Some(p) if six => {
            let router = net.ipv6.as_ref().and_then(|s| s.router).filter(|_| !p.any_address);
            let others = d.ports.iter().filter(|o| o.network == net.name && o.mac != p.mac);
            others.flat_map(|o| net.ipv6.iter().flat_map(|s| s.of(o.mac))).chain(router).map(|ip| Block::Six(ip.into())).collect()
        }
        Some(p) if p.ips.is_empty() => d.ports.iter().filter(|o| o.network == net.name && o.mac != p.mac).flat_map(|o| &o.ips).copied().chain(net.gateway.filter(|_| !p.any_address)).map(|ip| Block::Four(ip.into())).collect(),
        _ => vec![],
    };
    let mut last: Option<Trace> = None;
    let mut exit = None;
    for (i, o) in hops {
        let stopped = last.map(|t| t.stopped).unwrap_or_default();
        let p = Packet { input: i, output: o, mac: src.map(|p| p.mac), sources: &sources, stopped: &stopped, mac_to: dst.map(|p| p.mac), targets: &targets, taken: &taken, service: q.service };
        let mut t = cfg.rules.evaluate(&p);
        // Which address it has decides nothing if no rule lets it in with any of them.
        if t.note == NO_EXIT && !t.partial.is_empty() && let Some(o) = &output {
            let stopped = t.stopped.clone();
            let there = cfg.rules.evaluate_from("deliver", &Packet { output: o, stopped: &stopped, ..p });
            if !there.accepted && there.partial.is_empty() {
                t = there;
            }
        }
        let stop = !t.accepted;
        exit = exit.or(t.exit.clone());
        last = Some(t);
        if stop {
            break;
        }
    }
    let t = Trace { exit, ..last.ok_or_else(|| Error::internal("path without legs"))? };
    let chain = t.chain.clone();
    let mut path = describe(cfg, net, dst, t, six);
    if let Some(IpAddr::V6(ip)) = outside && invented(net, ip) {
        path.detail = format!("{} This is for another computer of that network: if a machine made {ip} for itself, ask by the name of the machine.", path.detail);
    }
    Ok((path, chain))
}

/// The addresses that a card has, or those that it may have.
fn used(net: &Network, p: &Port) -> Vec<Block> {
    if p.ips.is_empty() { net.cidrs.iter().map(|c| Block::Four(*c)).collect() } else { p.ips.iter().map(|ip| Block::Four((*ip).into())).collect() }
}

/// The same of IPv6, where a machine may make others for itself, except between nodes. `cable`: those that are only
/// valid on its own cable.
fn used6(net: &Network, p: &Port, asked: Option<Ipv6Addr>, cable: bool) -> Vec<Block> {
    let Some(s) = &net.ipv6 else { return vec![] };
    let block = if cable { Cidr6::LINK } else { s.cidr };
    vec![Block::Six(match asked {
        Some(ip) => ip.into(),
        None if net.shared().is_some() && !p.any_address => block.of(p.mac).into(),
        None => block,
    })]
}

fn describe(cfg: &NodeConfig, net: &Network, dst: Option<&Port>, t: Trace, six: bool) -> Path {
    let vm = cfg.taps.iter().find(|x| t.chain.ends_with(&x.name)).map(|x| x.vm.as_str()).unwrap_or("?");
    let point = match t.chain.as_str() {
        c if c.starts_with("in_") => format!("the entrance to {vm} (network {})", net.name),
        c if c.starts_with("out_") => format!("the exit from {vm} (network {})", net.name),
        FORWARD => format!("switch {}", net.bridge()),
        _ => format!("the exit from switch {}", net.bridge()),
    };
    let (verdict, detail) = match (&t.rule, t.accepted) {
        (Some(r), true) => (Verdict::Allowed, match &t.exit {
            Some(x) => format!("Rule '{x}' lets it leave, and rule '{r}' allows it."),
            None => format!("Rule '{r}' allows it."),
        }),
        (None, true) if dst.is_none() && t.exit.is_some() => {
            (Verdict::Allowed, format!("Rule '{}' lets it leave; from there on, the physical network decides.", t.exit.as_deref().unwrap_or_default()))
        }
        (None, true) if dst.is_none() => {
            (Verdict::Allowed, "Oxhive does not limit traffic leaving for the physical network; from there on, that network decides.".into())
        }
        (None, true) => (Verdict::Allowed, format!("The filter allows it ({}).", t.note)),
        (_, false) if !t.partial.is_empty() => (
            Verdict::DependsOnIp,
            match six {
                true => format!("Rule '{}' covers only some of the addresses of IPv6 the machine may use; write it with a group.", t.partial.join("', '")),
                false => format!("Rule '{}' covers only some of the IPs the machine may use; give it fixed IPs.", t.partial.join("', '")),
            },
        ),
        (_, false) if t.note == NO_EXIT => {
            (Verdict::Blocked, "There are rules for what may leave this machine, and none of them lets this out.".into())
        }
        (_, false) if t.chain.starts_with("out_") => {
            (Verdict::Blocked, format!("The protection of the card stops it ({}).", t.note))
        }
        (_, false) => (Verdict::Blocked, "No rule allows it and inbound traffic is denied by default.".into()),
    };
    Path { network: Some(net.name.clone()), verdict, rule: t.rule, exit: t.exit, point, detail }
}
