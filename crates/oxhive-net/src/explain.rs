//! "Can A reach B?", answered with the same filter that is loaded on the node.

use crate::compile::{NodeConfig, compile};
use crate::error::{Error, Result};
use crate::model::*;
use crate::rules::{FORWARD, Packet, Trace};
use serde::{Deserialize, Serialize};
use std::net::Ipv4Addr;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Query {
    /// VM or IPv4 address.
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
    Outside(Ipv4Addr),
}

fn resolve<'a>(d: &'a Desired, s: &str) -> Result<End<'a>> {
    if let Ok(ip) = s.parse::<Ipv4Addr>() {
        return Ok(match d.ports.iter().find(|p| p.ips.contains(&ip)) {
            Some(p) => End::Vm(&p.vm, vec![p]),
            None => End::Outside(ip),
        });
    }
    let ports: Vec<_> = d.ports.iter().filter(|p| p.vm == s).collect();
    match ports.first() {
        Some(p) => Ok(End::Vm(&p.vm, ports)),
        None => Err(Error::invalid(format!("I do not know {s:?}: use the name of a machine with a network, or an IPv4 address"))),
    }
}

fn blocked(network: Option<&Network>, point: &str, detail: String) -> Path {
    Path { network: network.map(|n| n.name.clone()), verdict: Verdict::Blocked, rule: None, point: point.into(), detail }
}

/// With the machines of the other nodes as if they were here: they have the same protections and
/// the same rules on every node.
fn joined(d: &Desired) -> Desired {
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
    d.validate()?;
    let d = &joined(d);
    if !q.service.is_single() {
        return Err(Error::invalid("Ask about a single port, for example tcp/443"));
    }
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
                    paths.push(walk(d, q, Some(src), Some(dst), None)?);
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
                paths.push(walk(d, q, None, Some(dst), Some(*ip))?);
            }
        }
        (End::Vm(_, a), End::Outside(_)) => {
            for src in a {
                paths.push(walk(d, q, Some(src), None, None)?);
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
fn walk(d: &Desired, q: &Query, src: Option<&Port>, dst: Option<&Port>, outside: Option<Ipv4Addr>) -> Result<Path> {
    let port = src.or(dst).ok_or_else(|| Error::internal("path without machines"))?;
    let net = d.network(&port.network).ok_or_else(|| Error::internal("port without a network"))?;
    let physical = matches!(net.kind, Kind::Vlan { .. });
    if (src.is_none() || dst.is_none()) && !physical {
        return Ok(blocked(
            Some(net),
            "the edge of the virtual network",
            format!("Network {} is not connected to any physical network, so there is no path to the outside.", net.name),
        ));
    }
    let node = net.nodes()[0];
    let cfg = compile(d, node)?;
    let uplink = net.uplink(node);
    let sources: Vec<Cidr> = match (outside, src) {
        (Some(ip), _) => vec![ip.into()],
        (_, Some(p)) if !p.ips.is_empty() => p.ips.iter().map(|ip| (*ip).into()).collect(),
        _ => net.cidrs.clone(),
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
    let mut last: Option<Trace> = None;
    for (i, o) in hops {
        let stopped = last.map(|t| t.stopped).unwrap_or_default();
        let p = Packet { input: i, output: o, mac: src.map(|p| p.mac), sources: &sources, stopped: &stopped, service: q.service };
        let t = cfg.rules.evaluate(&p);
        let stop = !t.accepted;
        last = Some(t);
        if stop {
            break;
        }
    }
    let t = last.ok_or_else(|| Error::internal("path without legs"))?;
    Ok(describe(&cfg, net, dst, t))
}

fn describe(cfg: &NodeConfig, net: &Network, dst: Option<&Port>, t: Trace) -> Path {
    let vm = cfg.taps.iter().find(|x| t.chain.ends_with(&x.name)).map(|x| x.vm.as_str()).unwrap_or("?");
    let point = match t.chain.as_str() {
        c if c.starts_with("in_") => format!("the entrance to {vm} (network {})", net.name),
        c if c.starts_with("out_") => format!("the exit from {vm} (network {})", net.name),
        FORWARD => format!("switch {}", net.bridge()),
        _ => format!("the exit from switch {}", net.bridge()),
    };
    let (verdict, detail) = match (&t.rule, t.accepted) {
        (Some(r), true) => (Verdict::Allowed, format!("Rule '{r}' allows it.")),
        (None, true) if dst.is_none() => {
            (Verdict::Allowed, "Oxhive does not limit traffic leaving for the physical network; from there on, that network decides.".into())
        }
        (None, true) => (Verdict::Allowed, format!("The filter allows it ({}).", t.note)),
        (_, false) if !t.partial.is_empty() => (
            Verdict::DependsOnIp,
            format!("Rule '{}' covers only some of the IPs the source may use; give it fixed IPs.", t.partial.join("', '")),
        ),
        (_, false) if t.chain.starts_with("out_") => {
            (Verdict::Blocked, format!("The protection of the card stops it ({}).", t.note))
        }
        (_, false) => (Verdict::Blocked, "No rule allows it and inbound traffic is denied by default.".into()),
    };
    Path { network: Some(net.name.clone()), verdict, rule: t.rule, point, detail }
}
