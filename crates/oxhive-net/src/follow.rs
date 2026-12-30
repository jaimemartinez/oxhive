//! "Why does this not arrive?", step by step: the first one where it stops, by what the node knows without asking
//! any machine. What happens at the rules is said by `explain`, with the same filter that is loaded.
//!
//! A step that cannot be told is `Unknown`, and then the answer is too: nothing here says that it works.

use crate::compile::compile;
use crate::engine::Engine;
use crate::error::{Error, Result};
use crate::explain::{Query, Verdict, addresses, has, invented, joined, walk_to};
use crate::host::Host;
use crate::manage::{Limits, Overview};
use crate::model::*;
use crate::plan::NodeState;
use crate::service::{Contact, contact};
use serde::Serialize;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Passes,
    Unknown,
    Stops,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum What {
    Card,
    Network,
    Address,
    Leaving,
    Nodes,
    Arriving,
    Limit,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Step {
    pub what: What,
    pub state: State,
    pub detail: String,
    /// Whose card or protection it is, as in the ports, to go there.
    pub vm: Option<String>,
    /// The rule of a person that lets it through.
    pub rule: Option<String>,
}

/// Where a real packet of this way can be looked for on this node.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Look {
    pub from_card: Option<String>,
    pub to_card: Option<String>,
    /// Nothing if a card may use several.
    pub from: Option<Ipv4Addr>,
    pub to: Option<Ipv4Addr>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Way {
    pub network: Option<String>,
    pub state: State,
    /// The address that is called is of this network, so the machine sends it by this card and by no other.
    pub own: bool,
    /// Up to the one that stops it.
    pub steps: Vec<Step>,
    /// Nothing if none of the cards is here, if it is not known which address is called, or if it is of IPv6.
    pub look: Option<Look>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Followed {
    /// That of the way that goes furthest.
    pub state: State,
    /// What is left to look at, which is not of Oxhive.
    pub summary: String,
    pub ways: Vec<Way>,
}

/// What there is on the node, apart from what was decided.
pub struct Now<'a> {
    pub seen: &'a Overview,
    pub actual: &'a NodeState,
    /// The filter that is loaded is the one that was decided.
    pub loaded: bool,
    /// What is known of another node.
    pub contact: &'a dyn Fn(Key, Key) -> Option<Contact>,
}

struct Steps(Vec<Step>);

impl Steps {
    fn add(&mut self, what: What, state: State, vm: Option<&Port>, detail: impl Into<String>) -> &mut Step {
        self.0.push(Step { what, state, detail: detail.into(), vm: vm.map(|p| p.vm.clone()), rule: None });
        let at = self.0.len() - 1;
        &mut self.0[at]
    }
    fn way(mut self, network: Option<&Network>) -> Way {
        if let Some(i) = self.0.iter().position(|s| s.state == State::Stops) {
            self.0.truncate(i + 1);
        }
        let state = self.0.iter().map(|s| s.state).max().unwrap_or(State::Unknown);
        Way { network: network.map(|n| n.name.clone()), state, own: false, steps: self.0, look: None }
    }
}

enum End<'a> {
    Cards(Vec<&'a Port>),
    Outside(IpAddr),
}

fn find<'a>(d: &'a Desired, s: &str) -> Result<End<'a>> {
    if let Ok(ip) = s.parse::<IpAddr>() {
        // Two networks may have the same addresses.
        let cards: Vec<_> = d.ports.iter().filter(|p| has(d, p, ip)).collect();
        return Ok(if cards.is_empty() { End::Outside(ip) } else { End::Cards(cards) });
    }
    match d.ports.iter().filter(|p| p.vm == s).collect::<Vec<_>>() {
        cards if !cards.is_empty() => Ok(End::Cards(cards)),
        _ => Err(Error::invalid(format!("I do not know {s:?}: use the name of a machine with a network, or an address"))),
    }
}

fn of(n: &Network, ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => n.cidrs.iter().any(|c| c.contains(ip.into())),
        IpAddr::V6(ip) => invented(n, ip),
    }
}

/// The node of a card of another one, in a network between nodes.
fn far<'a>(net: &'a Network, p: &Port) -> Option<&'a SharedPeer> {
    net.shared()?.peers.iter().find(|x| x.cards.iter().any(|c| c.mac == p.mac))
}

fn card(s: &mut Steps, now: &Now, net: &Network, p: &Port) {
    if let Some(peer) = far(net, p) {
        s.add(What::Card, State::Unknown, None, format!("It is on node {}, and only that one knows whether it is on", peer.name));
        return;
    }
    let (state, detail) = match now.seen.ports.iter().find(|x| x.mac == p.mac && x.network == p.network) {
        Some(x) if x.in_use => (State::Passes, "It is on, with its card connected"),
        Some(x) if x.plugged => (State::Stops, "Nothing is using its card: it is off"),
        Some(_) => (State::Stops, "Its card is not connected: it is off, or it is not on this node"),
        None => (State::Unknown, "This node does not know its card"),
    };
    s.add(What::Card, state, Some(p), detail);
}

fn network(s: &mut Steps, now: &Now, net: &Network, outside: bool) {
    let name = &net.name;
    let problems = now.seen.networks.iter().find(|h| h.name == *name).map_or(&[][..], |h| &h.problems);
    let (state, detail) = if !now.actual.links.get(&net.bridge()).is_some_and(|l| l.up) {
        (State::Stops, format!("The switch of {name} is not on this node"))
    } else if outside && net.uplink(&now.seen.node).is_some_and(|_| cable(now, net).is_some()) {
        (State::Stops, cable(now, net).unwrap_or_default())
    } else if !problems.is_empty() {
        (State::Unknown, format!("The network {name} is not as it was decided: {}", problems.join(". ")))
    } else {
        (State::Passes, format!("The network {name} is as it was decided"))
    };
    s.add(What::Network, state, None, detail);
}

/// Why nothing goes out through the card of the node that a network uses.
fn cable(now: &Now, net: &Network) -> Option<String> {
    let Kind::Vlan { interfaces, .. } = &net.kind else { return None };
    let name = interfaces.get(&now.seen.node)?;
    let Some(i) = now.seen.interfaces.iter().find(|i| i.name == *name || i.group.as_ref() == Some(name)) else {
        return Some(format!("There is no interface {name} on this node"));
    };
    match (i.up, i.carrier) {
        (false, _) => Some(format!("{name} is turned off")),
        (_, false) => Some(format!("{name} has no link: look at its cable")),
        _ => None,
    }
}

fn between(s: &mut Steps, now: &Now, net: &Network, a: Option<&Port>, b: Option<&Port>) {
    let Some(us) = net.shared().map(|s| s.key) else { return };
    let peers: Vec<_> = [a, b].into_iter().flatten().filter_map(|p| far(net, p)).collect();
    if let [_, _] = peers[..] {
        s.add(What::Nodes, State::Unknown, None, "Neither of them is on this node: ask on one that has one of them");
        return;
    }
    let Some(p) = peers.first() else { return };
    let (state, detail) = match (now.contact)(us, p.key) {
        None => (State::Unknown, format!("Node {} has not been heard yet since the network module started", p.name)),
        // It is this program that hears, and the packets are taken by the kernel, also without it.
        Some(c) if !c.connected => (State::Unknown, format!("This node and {0} do not hear each other. If the network between them is cut, nothing arrives. If only the network module of {0} is stopped, everything goes on", p.name)),
        Some(c) if !c.large => (State::Unknown, format!("Small packets reach node {} and large ones do not, so a connection may begin and then hang", p.name)),
        Some(_) => (State::Passes, format!("This node and {} hear each other", p.name)),
    };
    s.add(What::Nodes, state, None, detail);
}

/// The same of IPv6, where each card has one that it was given, and the machine may make others for itself.
fn address6(s: &mut Steps, net: &Network, called: Option<Ipv6Addr>, dst: Option<&Port>) -> bool {
    let physical = matches!(net.kind, Kind::Vlan { .. });
    match (called, dst, &net.ipv6) {
        (_, _, None) => {
            s.add(What::Address, State::Stops, None, format!("The network {} has no IPv6", net.name));
            return false;
        }
        (Some(ip), Some(p), _) => drop(s.add(What::Address, State::Passes, Some(p), format!("{ip} is of this card"))),
        (None, Some(p), Some(six)) => {
            let own = six.cidr.of(p.mac);
            let (state, detail) = match net.shared() {
                Some(_) if !p.any_address => (State::Passes, format!("Its address on {} is {own}. With another one it does not arrive", net.name)),
                _ => (State::Unknown, format!("Its address on {} is usually {own}, and it may have made others for itself", net.name)),
            };
            s.add(What::Address, state, Some(p), detail);
        }
        (Some(ip), None, _) if invented(net, ip) => {
            s.add(What::Address, State::Unknown, None, format!("No machine was given {ip} on {}. If one made it for itself, ask by the name of the machine", net.name));
            return physical;
        }
        (Some(ip), None, _) if !physical => {
            s.add(What::Address, State::Stops, None, format!("{ip} is not of {}, and this network is not connected to anything outside", net.name));
            return false;
        }
        (Some(ip), None, Some(six)) => drop(match six.router {
            Some(r) => s.add(What::Address, State::Passes, None, format!("{ip} is not of {}, so it goes to its router, {r}", net.name)),
            None => s.add(What::Address, State::Unknown, None, format!("{ip} is not of {}, and which router it has is not written here", net.name)),
        }),
        (None, None, _) => {}
    }
    true
}

/// The address that is called, when it is not the one that a card has fixed here.
fn address(s: &mut Steps, d: &Desired, net: &Network, to: &str, dst: Option<&Port>) -> bool {
    let called = to.parse::<Ipv4Addr>().ok();
    match (called, dst) {
        (Some(ip), Some(p)) => drop(s.add(What::Address, State::Passes, Some(p), format!("{ip} is of this card"))),
        (None, Some(p)) if !p.ips.is_empty() => {
            let ips: Vec<_> = p.ips.iter().map(Ipv4Addr::to_string).collect();
            s.add(What::Address, State::Passes, Some(p), format!("Its address on {} is {}. With another one it does not arrive", net.name, ips.join(", ")));
        }
        (None, Some(p)) => drop(s.add(What::Address, State::Unknown, Some(p), format!("It has no fixed address on {}, so this node does not know which one it uses", net.name))),
        (Some(ip), None) if net.cidrs.iter().any(|c| c.contains(ip.into())) => {
            s.add(What::Address, State::Unknown, None, format!("No machine has {ip} fixed on {}. If one took it by itself, ask by the name of the machine", net.name));
            // Without a card out there is nowhere to follow it to.
            return matches!(net.kind, Kind::Vlan { .. });
        }
        (Some(ip), None) => {
            let router = net.gateway.map(|g| (g, d.ports.iter().find(|p| p.network == net.name && p.ips.contains(&g))));
            match router {
                Some((g, Some(p))) => {
                    s.add(What::Address, State::Unknown, Some(p), format!("{ip} is not of {}, so it goes to its router, {g}, which is a machine, and what it does with it is not known here", net.name));
                    return false;
                }
                _ if !matches!(net.kind, Kind::Vlan { .. }) => {
                    s.add(What::Address, State::Stops, None, format!("{ip} is not of {}, and this network is not connected to anything outside", net.name));
                    return false;
                }
                Some((g, None)) => drop(s.add(What::Address, State::Passes, None, format!("{ip} is not of {}, so it goes to its router, {g}", net.name))),
                None => drop(s.add(What::Address, State::Unknown, None, format!("{ip} is not of {}, and which router it has is not written here", net.name))),
            }
        }
        (None, None) => {}
    }
    true
}

fn filter(s: &mut Steps, now: &Now, d: &Desired, q: &Query, src: Option<&Port>, dst: Option<&Port>, outside: Option<IpAddr>) -> Result<()> {
    if !now.loaded {
        s.add(What::Arriving, State::Unknown, None, "The rules that are loaded are not the ones that were decided, so what they do is not known");
        return Ok(());
    }
    let (path, chain) = walk_to(d, q, src, dst, outside)?;
    let leaving = chain.starts_with("out_") || chain.starts_with("mac_");
    if path.verdict != Verdict::Allowed && leaving {
        s.add(What::Leaving, if path.verdict == Verdict::Blocked { State::Stops } else { State::Unknown }, src, path.detail);
        return Ok(());
    }
    if let Some(p) = src {
        let own = if p.any_address { "It may use any address" } else { "It uses its own card and address, or it would not leave" };
        let own = path.exit.as_ref().map_or_else(|| own.into(), |x| format!("Rule {x} lets it leave. {own}"));
        s.add(What::Leaving, State::Passes, Some(p), own).rule = path.exit;
    }
    let state = match path.verdict {
        Verdict::Allowed => State::Passes,
        Verdict::DependsOnIp => State::Unknown,
        Verdict::Blocked => State::Stops,
    };
    s.add(What::Arriving, state, dst, path.detail).rule = path.rule;
    Ok(())
}

fn limit(s: &mut Steps, p: Option<&Port>) {
    if let Some((p, most)) = p.and_then(|p| Some((p, p.limit?))) {
        s.add(What::Limit, State::Passes, Some(p), format!("Its card has a limit of {most} Mbit per second. What goes over it is thrown away, and is sent again more slowly"));
    }
}

fn way(d: &Desired, now: &Now, q: &Query, net: &Network, src: Option<&Port>, dst: Option<&Port>, ends: [&End; 2]) -> Result<Way> {
    let mut s = Steps(vec![]);
    let physical = matches!(net.kind, Kind::Vlan { .. });
    if let Some(p) = src {
        card(&mut s, now, net, p);
    }
    network(&mut s, now, net, src.is_none() || dst.is_none());
    let six = addresses(q)?.map(|ip| if let Some(IpAddr::V6(ip)) = ip { Some(ip) } else { None });
    let is_six = six.iter().any(Option::is_some);
    let mut goes = true;
    // Without IPv6 that is what stops it, wherever it comes from.
    if src.is_none() && !physical && !(is_six && net.ipv6.is_none()) {
        s.add(What::Network, State::Stops, None, format!("The network {} is not connected to anything outside, so nobody gets in from there", net.name));
    }
    if let Some(p) = dst {
        card(&mut s, now, net, p);
    }
    goes &= if is_six { address6(&mut s, net, six[1], dst) } else { address(&mut s, d, net, &q.to, dst) };
    between(&mut s, now, net, src, dst);
    if goes && !s.0.iter().any(|s| s.state == State::Stops) {
        filter(&mut s, now, d, q, src, dst, ends.iter().find_map(|e| if let End::Outside(ip) = e { Some(*ip) } else { None }))?;
        limit(&mut s, src);
        limit(&mut s, dst);
    }
    let here = |p: Option<&Port>| p.filter(|p| far(net, p).is_none() && now.seen.ports.iter().any(|x| x.mac == p.mac && x.network == p.network && x.in_use)).map(Port::tap);
    let only = |p: &Port| if p.any_address { None } else { <[Ipv4Addr; 1]>::try_from(&p.ips[..]).ok().map(|[ip]| ip) };
    let from = match ends[0] { End::Outside(IpAddr::V4(ip)) => Some(*ip), End::Outside(_) => None, End::Cards(_) => src.and_then(only) };
    let to = if is_six { None } else { q.to.parse().ok().or_else(|| dst.and_then(only)) };
    let (from_card, to_card) = (here(src), here(dst));
    let look = (to.is_some() && (from_card.is_some() || to_card.is_some())).then_some(Look { from_card, to_card, from, to });
    Ok(Way { look, own: dst.is_some() || matches!(ends[1], End::Outside(ip) if of(net, *ip)), ..s.way(Some(net)) })
}

pub fn follow(d: &Desired, now: &Now, q: &Query) -> Result<Followed> {
    if !q.service.is_single() {
        return Err(Error::invalid("Ask about a single port, for example tcp/443"));
    }
    addresses(q)?;
    let all = &joined(d);
    let (from, to) = (find(all, &q.from)?, find(all, &q.to)?);
    let net = |p: &Port| d.network(&p.network).ok_or_else(|| Error::internal("port without a network"));
    let mut ways = vec![];
    match (&from, &to) {
        (End::Outside(_), End::Outside(_)) => return Err(Error::invalid("Neither end is a machine: Oxhive does not filter that traffic")),
        (End::Cards(a), End::Cards(b)) => {
            if a.iter().any(|a| b.iter().any(|b| a.vm == b.vm)) {
                return Err(Error::invalid("The source and the destination are the same machine"));
            }
            for (x, y) in a.iter().flat_map(|x| b.iter().filter(|y| y.network == x.network).map(move |y| (x, y))) {
                ways.push(way(all, now, q, net(x)?, Some(x), Some(y), [&from, &to])?);
            }
            if ways.is_empty() {
                let mut s = Steps(vec![]);
                s.add(What::Network, State::Stops, None, "They share no network, and Oxhive does not take anything from one to another. Connect them to a common one, or have a machine as a router");
                ways.push(s.way(None));
            }
        }
        // One with a card on the network of that address sends it there, and not to its router by another card.
        (End::Cards(a), End::Outside(ip)) => for x in a {
            let own = |p: &&Port| d.network(&p.network).is_some_and(|n| of(n, *ip));
            if a.iter().any(own) && !own(x) {
                continue;
            }
            ways.push(way(all, now, q, net(x)?, Some(x), None, [&from, &to])?);
        },
        (End::Outside(_), End::Cards(b)) => for y in b {
            ways.push(way(all, now, q, net(y)?, None, Some(y), [&from, &to])?);
        },
    }
    // The one that goes furthest first.
    ways.sort_by_key(|w| w.state);
    let state = ways[0].state;
    let summary = match (state, &to) {
        (State::Stops, _) => "It stops here".into(),
        (State::Unknown, _) => "Nothing that Oxhive knows stops it, but it does not know everything".to_string(),
        (State::Passes, End::Cards(_)) => "Oxhive lets it through. What is left is the system of the other machine, with its own firewall, and its program".into(),
        (State::Passes, End::Outside(_)) => "Oxhive lets it out. What is left is the network outside and whoever has that address".into(),
    };
    Ok(Followed { state, summary, ways })
}

impl<H: Host> Engine<H> {
    pub fn follow(&self, q: &Query, limits: &Limits) -> Result<Followed> {
        let d = self.in_effect()?.ok_or_else(|| Error::conflict("There are no networks yet"))?.desired;
        let seen = self.overview(limits)?;
        let cfg = compile(&d, &self.node)?;
        let actual = self.read_for(&cfg)?.0;
        let now = Now { seen: &seen, actual: &actual, loaded: actual.filter == cfg.state.filter, contact: &contact };
        follow(&d, &now, q)
    }
}
