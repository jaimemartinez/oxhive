//! The map of the networks of this node: from its cards to its machines, with what fails in its place.
//!
//! The summary has no machine in it, only how many there are on each set of networks, which is enough to count
//! exactly who is left without network if something falls. The machines are asked for apart, by pages. The design
//! is in `docs/NETWORK-MAP.md`.
//!
//! Whoever sees only some machines gets those and the networks of those, and nothing that says that there are more.

use crate::access::{Permission::NetworkUse, Rights, What};
use crate::api::App;
use crate::error::Result;
use crate::manager::VmView;
use crate::model::Network;
use crate::users_api::me;
use axum::{Json, extract::{Query, State}};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// The faults that go in the summary. The rest are counted.
const FAULTS: usize = 50;
/// The machines of one page.
const PAGE: usize = 200;
const NAT: &str = "nat";

/// What a card is connected to: `nat`, `bridge:NAME` or `net:NAME`.
fn way(kind: &str, name: &str) -> String {
    format!("{kind}:{name}")
}

#[derive(Clone, Debug, Default)]
struct Card {
    on: String,
    mac: String,
    ips: BTreeSet<String>,
}

/// A machine or a container.
#[derive(Clone, Debug, Default)]
struct Member {
    id: u32,
    container: bool,
    name: String,
    status: String,
    tags: Vec<String>,
    cards: Vec<Card>,
    /// High availability starts it on another node.
    protected: bool,
    problems: Vec<String>,
}

impl Member {
    fn runs(&self) -> bool {
        self.status != "stopped"
    }

    fn on(&self) -> BTreeSet<&str> {
        self.cards.iter().map(|c| c.on.as_str()).collect()
    }

    fn view(&self) -> Value {
        let cards: Vec<_> = self.cards.iter().map(|c| json!({ "on": c.on, "mac": c.mac, "ips": c.ips })).collect();
        json!({ "id": self.id, "kind": if self.container { "container" } else { "machine" }, "name": self.name, "status": self.status, "tags": self.tags, "cards": cards, "protected": self.protected, "problems": self.problems })
    }
}

fn list<'a>(v: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    v[key].as_array().into_iter().flatten()
}

fn text(v: &Value, key: &str) -> String {
    v[key].as_str().unwrap_or_default().into()
}

fn words(v: &Value, key: &str) -> Vec<String> {
    list(v, key).filter_map(Value::as_str).map(String::from).collect()
}

fn of_vm(v: &VmView) -> Member {
    let s = v.settings();
    let cards = s.networks.iter().enumerate().map(|(i, c)| {
        let (on, ips) = match &c.network {
            Network::User { .. } => (NAT.into(), BTreeSet::new()),
            Network::Bridge { bridge, .. } => (way("bridge", bridge), BTreeSet::new()),
            Network::Named { network, addresses, .. } => (way("net", network), addresses.iter().map(|a| a.to_string()).collect()),
        };
        Card { on, mac: v.macs().get(i).cloned().unwrap_or_default(), ips }
    });
    let away = v.is_apart().then_some("It is a copy without its networks until somebody decides that it can be connected").or(v.isolated().map(|_| "It is isolated until somebody decides that it can be connected"));
    Member {
        id: v.id(), container: false, name: s.name.clone(), status: v.status().into(), tags: s.tags.clone(), cards: cards.collect(), protected: v.is_protected(),
        problems: away.into_iter().map(String::from).collect(),
    }
}

fn of_box(v: &Value) -> Option<Member> {
    let s = &v["settings"];
    let held = |network: &str| list(v, "held").filter(|h| h["network"] == network).filter_map(|h| h["address"].as_str()).map(String::from).collect::<Vec<_>>();
    let cards = list(s, "networks").map(|n| match n["network"].as_str() {
        Some(name) => Card { on: way("net", name), mac: text(n, "mac"), ips: n["address"].as_str().map(String::from).into_iter().chain(held(name)).collect() },
        None => Card { on: NAT.into(), mac: String::new(), ips: v["address"].as_str().map(String::from).into_iter().collect() },
    });
    Some(Member { id: v["id"].as_u64()?.try_into().ok()?, container: true, name: text(s, "name"), status: text(v, "state"), tags: words(v, "tags"), cards: cards.collect(), ..Member::default() })
}

/// What the module and the rest say of this node. Without `whole`, only `machines` is of whoever asks.
struct Known {
    whole: bool,
    /// As `GET /networks` answers it.
    net: Value,
    fronts: Value,
    shared: Value,
    /// What each bridge that was made outside goes out by.
    ports: BTreeMap<String, Vec<String>>,
    machines: Vec<Member>,
}

impl Known {
    /// Puts in each machine what the module knows of its cards.
    fn look(&mut self) {
        if !self.whole || self.net["state"] != "ok" {
            return;
        }
        let data = &self.net["data"];
        let names: BTreeSet<_> = list(data, "networks").map(|n| way("net", n["name"].as_str().unwrap_or_default())).collect();
        let ports: BTreeMap<_, _> = list(data, "ports").map(|p| ((text(p, "vm"), way("net", p["network"].as_str().unwrap_or_default())), p)).collect();
        let mut wrong: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for f in list(&self.fronts, "fronts") {
            for m in list(f, "machines").filter(|m| m["good"] == false && m["leaving"] != true) {
                wrong.entry(text(m, "vm")).or_default().push(format!("It does not answer in the service {}: {}", text(f, "name"), m["problem"].as_str().unwrap_or("it is not known why")));
            }
        }
        for m in &mut self.machines {
            // What was taken from its networks has no card there, and that is already said.
            let (vm, away) = (format!("vm-{}", m.id), !m.problems.is_empty());
            for c in m.cards.iter_mut().filter(|c| c.on.starts_with("net:")) {
                let name = c.on["net:".len()..].to_string();
                if !names.contains(&c.on) {
                    m.problems.push(format!("The network {name} of its card is not on this node"));
                    continue;
                }
                let port = ports.get(&(vm.clone(), c.on.clone()));
                c.ips.extend(port.into_iter().flat_map(|p| words(p, "ips")));
                if m.status == "running" && !away && port.is_none_or(|p| p["plugged"] != true) {
                    m.problems.push(format!("It runs, and its card on {name} is not connected to the network"));
                }
            }
            m.problems.extend(wrong.remove(&vm).unwrap_or_default());
        }
    }

    /// `told` says whether whoever asks may know that there is that network.
    fn summary(&self, told: impl Fn(&str) -> bool) -> Value {
        let mut sets: BTreeMap<BTreeSet<&str>, [usize; 4]> = BTreeMap::new();
        for m in &self.machines {
            let n = sets.entry(m.on()).or_default();
            for (n, more) in n.iter_mut().zip([true, m.runs(), m.protected, !m.problems.is_empty()]) {
                *n += usize::from(more);
            }
        }
        let ways: Vec<_> = sets.iter().map(|(on, n)| {
            let mut w = json!({ "on": on, "machines": n[0], "running": n[1] });
            for (key, n) in [("protected", n[2]), ("faults", n[3])] {
                if n > 0 {
                    w[key] = n.into();
                }
            }
            w
        }).collect();
        let mut out = json!({ "state": self.net["state"], "ways": ways });
        if self.net["state"] == "error" {
            out["message"] = if self.whole { self.net["message"].clone() } else { "The network module is not answering".into() };
        }
        let mut faults = vec![];
        if self.whole {
            self.pieces(&mut out, &mut faults);
        }
        out["networks"] = self.networks(told, &mut faults).into();
        for m in &self.machines {
            faults.extend(m.problems.iter().map(|p| json!({ "what": "machine", "name": m.name, "id": m.id, "on": m.on(), "text": p })));
        }
        out["more_faults"] = faults.len().saturating_sub(FAULTS).into();
        faults.truncate(FAULTS);
        out["faults"] = faults.into();
        out
    }

    /// The cards and groups of cards, and by which of them the node itself goes out.
    fn pieces(&self, out: &mut Value, faults: &mut Vec<Value>) {
        let data = &self.net["data"];
        let all: Vec<_> = list(data, "interfaces").collect();
        let names: BTreeSet<_> = all.iter().filter_map(|i| i["name"].as_str()).collect();
        let needed = |why: &str| all.iter().filter(|i| i["needed"].as_str().is_some_and(|n| n.starts_with(why))).map(|i| i["name"].clone()).collect::<Vec<_>>();
        // The one with the route, or what is under it.
        out["out"] = ["carries", "supports", "has"].into_iter().map(needed).find(|l| !l.is_empty()).unwrap_or_default().into();
        let bond = |i: &Value| list(&data["intent"], "bonds").find(|b| i["group"].is_string() && b["name"] == i["group"]);
        let pieces: Vec<_> = all.iter().map(|i| {
            let (name, link, facts) = (text(i, "name"), i["carrier"] == true && i["up"] == true, &i["facts"]);
            let within = list(i, "users").filter_map(Value::as_str).find(|u| names.contains(u));
            let grouped = i["group"].is_string() || facts["group"].is_object() || all.iter().any(|o| list(o, "users").any(|u| *u == i["name"]));
            let mut p = json!({ "name": name, "kind": if grouped { "group" } else { "card" }, "link": link });
            let mut set = |k: &str, v: Value| {
                if !v.is_null() {
                    p[k] = v;
                }
            };
            set("speed", if link { facts["speed"].clone() } else { Value::Null });
            set("label", i["group"].clone());
            set("in", within.into());
            set("mode", bond(i).map_or(Value::Null, |b| b["mode"].clone()));
            set("working", facts["member"]["working"].clone());
            set("node", i["needed"].clone());
            let mut problems = words(i, "problems");
            if problems.is_empty() && !link && within.is_none() && (list(i, "users").next().is_some() || !i["needed"].is_null()) {
                problems.push(if i["up"] == true { "It has no link: look at its cable" } else { "It is turned off" }.into());
            }
            faults.extend(problems.iter().map(|t| json!({ "what": if grouped { "group" } else { "card" }, "name": name, "text": t })));
            if !problems.is_empty() {
                p["problems"] = problems.into();
            }
            p
        }).collect();
        out["pieces"] = pieces.into();
        // Those of a machine that is not here now have no other place.
        let used: BTreeSet<_> = self.machines.iter().flat_map(|m| m.on()).filter_map(|o| o.strip_prefix("bridge:")).collect();
        out["bridges"] = used.iter().map(|b| json!({ "name": b, "over": self.ports.get(*b).map(|l| l.iter().filter(|p| names.contains(p.as_str())).collect::<Vec<_>>()) })).collect();
        let node = |t: &str| json!({ "what": "node", "text": t });
        faults.extend(list(data, "problems").chain([&data["crossing"]["text"]]).filter_map(Value::as_str).map(node));
        if self.net["state"] == "error" {
            faults.push(node(self.net["message"].as_str().unwrap_or("The network module is not answering")));
        } else if self.net["state"] == "absent" && self.machines.iter().any(|m| m.on().iter().any(|o| o.starts_with("net:"))) {
            // A node without the module is right as it is, unless something there needs it.
            faults.push(node("The network module is not running: machines on its networks keep their traffic, and cannot start"));
        }
    }

    fn networks(&self, told: impl Fn(&str) -> bool, faults: &mut Vec<Value>) -> Vec<Value> {
        let data = &self.net["data"];
        let mut tags: BTreeMap<String, BTreeMap<&str, usize>> = BTreeMap::new();
        for m in &self.machines {
            for on in m.on() {
                let of = tags.entry(on.into()).or_default();
                m.tags.iter().for_each(|t| *of.entry(t).or_default() += 1);
            }
        }
        // Whoever has a machine there already reads the name in its settings, and not what else the network has.
        let used: BTreeSet<_> = self.machines.iter().flat_map(|m| m.on()).filter_map(|o| o.strip_prefix("net:")).collect();
        let mut names: BTreeSet<_> = used.iter().map(|n| n.to_string()).collect();
        let declared: BTreeMap<_, _> = list(&data["intent"], "networks").chain(list(data, "shared")).map(|n| (text(n, "name"), n)).collect();
        let health: BTreeMap<_, _> = list(data, "networks").map(|n| (text(n, "name"), n)).collect();
        if self.whole {
            names.extend(health.iter().filter(|(_, h)| h["here"] == true).map(|(n, _)| n.clone()));
        } else {
            names.extend(declared.keys().filter(|n| told(n)).cloned());
        }
        // What may leave is said of groups, and here it is of the networks where these have a card.
        let groups: BTreeMap<_, _> = list(&data["intent"], "groups").filter_map(|g| Some((g["name"].as_str()?, words(g, "vms")))).collect();
        let mut on: BTreeMap<String, Vec<String>> = BTreeMap::new();
        list(data, "ports").for_each(|p| on.entry(text(p, "network")).or_default().push(text(p, "vm")));
        let shared: BTreeMap<_, _> = list(&self.shared, "networks").filter(|n| n["accepted"] == true && n["member"] == true).map(|n| (text(&n["definition"], "name"), n)).collect();
        let down: BTreeSet<_> = list(data, "interfaces").filter(|i| i["carrier"] != true || i["up"] != true).map(|i| text(i, "name")).collect();
        let mut silent: BTreeMap<String, (String, Vec<String>)> = BTreeMap::new();
        let out = names.iter().map(|name| {
            let mut n = Map::from_iter([("name".to_string(), Value::from(name.as_str()))]);
            let mut set = |k: &str, v: Value| {
                if !(v.is_null() || v == json!([]) || v == json!({})) {
                    n.insert(k.into(), v);
                }
            };
            set("tags", json!(tags.get(&way("net", name))));
            let def = declared.get(name);
            if self.whole || told(name) {
                set("cidrs", def.map_or(Value::Null, |d| d["cidrs"].clone()));
            }
            if !self.whole {
                return Value::Object(n);
            }
            let mut problems = health.get(name).map(|h| words(h, "problems")).unwrap_or_default();
            if let Some(d) = def {
                let me = data["node"].as_str().unwrap_or_default();
                for kind in ["local", "vlan", "vxlan"].into_iter().filter(|k| d["kind"].get(*k).is_some()) {
                    let k = &d["kind"][kind];
                    set("kind", kind.into());
                    set("vlan", k["vlan"].clone());
                    set("nodes", k["nodes"].as_array().map(Vec::len).into());
                    set("over", k["interfaces"][me].clone());
                }
                for k in ["gateway", "door"] {
                    set(k, d[k].clone());
                }
                set("exits", list(&data["intent"], "exits").filter(|e| e["from"].as_str().and_then(|g| groups.get(g)).is_some_and(|vms| on.get(name).is_some_and(|o| o.iter().any(|v| vms.contains(v))))).map(|e| e["name"].clone()).collect());
            }
            if let Some(s) = shared.get(name) {
                set("kind", "shared".into());
                set("id", s["id"].clone());
                let others = || list(s, "members").filter(|m| m["me"] != true && m["accepted"] == true);
                // How many, and not which: with many nodes and networks the names would be most of the answer.
                set("nodes", list(s, "members").filter(|m| m["accepted"] == true).count().into());
                for m in others().filter(|m| m["paired"] == true && m["contact"]["connected"] != true) {
                    let why = if m["contact"].is_null() { "It has never answered through the tunnel" } else { "It does not answer through the tunnel" };
                    silent.entry(text(m, "name")).or_insert_with(|| (why.into(), vec![])).1.push(name.clone());
                }
                problems.extend(words(s, "problems").into_iter().filter(|p| !health.get(name).is_some_and(|h| list(h, "problems").any(|h| h == p.as_str()))).collect::<Vec<_>>());
            }
            let services: Vec<_> = list(&self.fronts, "fronts").filter(|f| f["network"] == name.as_str()).map(|f| {
                let machines: Vec<_> = list(f, "machines").collect();
                json!({ "name": f["name"], "address": f["address"], "port": f["port"], "good": machines.iter().filter(|m| m["good"] == true).count(), "machines": machines.len(), "problem": f["problem"].as_str().or((f["none"] == true).then_some("None of its machines answers, so all of them get the connections")) })
            }).collect();
            let place = |what: &str, name: &str, t: &str, on: &str| json!({ "what": what, "name": name, "network": on, "text": t });
            faults.extend(services.iter().filter_map(|s| Some(place("service", s["name"].as_str()?, s["problem"].as_str()?, name))));
            // The card that has no link says it once, and not once for each of its networks.
            let over = def.map(|d| text(&d["kind"]["vlan"]["interfaces"], data["node"].as_str().unwrap_or_default())).unwrap_or_default();
            faults.extend(problems.iter().filter(|p| !(down.contains(&over) && p.contains("link"))).map(|p| place("network", name, p, name)));
            set("services", services.into());
            set("problems", problems.into());
            Value::Object(n)
        }).collect();
        faults.extend(silent.into_iter().map(|(node, (why, on))| json!({ "what": "tunnel", "name": node, "networks": on, "text": why })));
        out
    }

    fn page(&self, q: &Ask) -> Value {
        let on: BTreeSet<_> = q.on.iter().flat_map(|o| o.split(',')).filter(|o| !o.is_empty()).collect();
        let word = q.q.as_deref().unwrap_or_default().trim().to_lowercase();
        let fits = |m: &&Member| {
            (on.is_empty() || m.on().iter().any(|o| on.contains(o)) || m.cards.is_empty() && on.contains("none")) && q.id.is_none_or(|id| id == m.id) && (q.faults != Some(true) || !m.problems.is_empty())
                && q.tag.as_ref().is_none_or(|t| m.tags.contains(t))
                && (word.is_empty() || m.id.to_string() == word || m.name.to_lowercase().contains(&word) || m.tags.iter().any(|t| t.to_lowercase() == word) || m.cards.iter().any(|c| c.mac == word || c.ips.contains(&word)))
        };
        let mut found: Vec<_> = self.machines.iter().filter(fits).collect();
        found.sort_by_cached_key(|m| (m.problems.is_empty(), m.name.to_lowercase(), m.id));
        let faults = found.iter().filter(|m| !m.problems.is_empty()).count();
        let machines: Vec<_> = found.iter().skip(q.from.unwrap_or(0)).take(q.limit.unwrap_or(PAGE).min(PAGE)).map(|m| m.view()).collect();
        json!({ "total": found.len(), "faults": faults, "machines": machines })
    }
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Ask {
    /// Only those with a card on one of these, with commas: `nat`, `net:NAME`, `bridge:NAME`, or `none` for those without cards.
    on: Option<String>,
    /// Part of its name, or its whole number, tag or address.
    q: Option<String>,
    /// Only those with this tag.
    tag: Option<String>,
    /// Only this one.
    id: Option<u32>,
    /// `true`: only those with a fault.
    faults: Option<bool>,
    /// How many are left out at the beginning.
    from: Option<usize>,
    /// 200 at most.
    limit: Option<usize>,
}

/// The ports of a bridge that somebody else made.
fn under(bridge: &str) -> Option<Vec<String>> {
    // What is written in the settings of a machine does not choose another folder.
    if bridge.is_empty() || bridge.starts_with('.') || bridge.contains('/') {
        return None;
    }
    let l = std::fs::read_dir(std::path::Path::new("/sys/class/net").join(bridge).join("brif")).ok()?;
    Some(l.flatten().filter_map(|e| e.file_name().into_string().ok()).collect())
}

async fn known(app: &App, access: &Rights) -> Known {
    let m = &app.manager;
    let whole = access.everywhere();
    let mut machines: Vec<_> = m.list().iter().filter(|v| access.sees(v.id()) && !v.is_template()).map(of_vm).collect();
    let boxes = m.boxes_view(|id| access.sees(id), false);
    machines.extend(list(&boxes, "data").filter_map(of_box));
    let net = crate::networks::state(app).await;
    let working = whole && net["state"] == "ok";
    let has = |k: &str| list(&net["data"]["intent"], "networks").any(|n| list(n, k).next().is_some());
    // Each of these is another question to the module, so only where there is something to ask.
    let fronts = match m.net().filter(|_| working && has("fronts")) {
        Some(n) => n.call("GET", "/v1/vm/fronts", &Value::Null, 15).await.unwrap_or_default(),
        None => Value::Null,
    };
    let shared = if working && list(&net["data"], "shared").next().is_some() { m.shared_view().await } else { Value::Null };
    let used: BTreeSet<_> = machines.iter().flat_map(|m| m.on()).filter_map(|o| o.strip_prefix("bridge:")).map(String::from).collect();
    let ports = used.into_iter().filter_map(|b| under(&b).map(|l| (b, l))).collect();
    let mut k = Known { whole, net, fronts, shared, ports, machines };
    k.look();
    k
}

pub async fn summary(State(app): State<App>) -> Json<Value> {
    let access = &me().access;
    Json(known(&app, access).await.summary(|n| access.told(NetworkUse, What::Network(n))))
}

pub async fn machines(State(app): State<App>, Query(q): Query<Ask>) -> Result<Json<Value>> {
    Ok(Json(known(&app, &me().access).await.page(&q)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member(id: u32, on: &[&str]) -> Member {
        let cards = on.iter().enumerate().map(|(i, on)| Card { on: on.to_string(), mac: format!("52:54:00:00:{:02x}:{i:02x}", id % 256), ips: BTreeSet::new() }).collect();
        Member { id, name: format!("m{id}"), status: "running".into(), cards, tags: vec!["web".into()], ..Member::default() }
    }

    /// Two cards in a group, one of them without its cable, with `lan` on it, and `far` between nodes.
    fn node(machines: Vec<Member>) -> Known {
        let ports: Vec<_> = machines.iter().flat_map(|m| m.cards.iter().filter_map(move |c| Some(json!({ "vm": format!("vm-{}", m.id), "network": c.on.strip_prefix("net:")?, "mac": c.mac, "ips": ["10.0.0.9"], "plugged": true })))).collect();
        let net = json!({ "state": "ok", "data": {
            "node": "a", "problems": ["The filter is not as it was decided"], "crossing": null,
            "intent": {
                "networks": [{ "name": "lan", "kind": { "vlan": { "vlan": 20, "interfaces": { "a": "oxn-up", "b": "eth9" } } }, "cidrs": ["10.0.0.0/24"] }, { "name": "inner", "kind": { "local": { "node": "a" } }, "cidrs": ["10.9.0.0/24"] },
                    { "name": "elsewhere", "kind": { "local": { "node": "b" } }, "cidrs": [] }],
                "bonds": [{ "name": "up", "node": "a", "cards": ["eno1", "eno2"], "mode": "lacp" }],
                "groups": [{ "name": "webs", "vms": ["vm-100"] }], "exits": [{ "name": "out", "from": "webs", "to": "internet" }],
            },
            "networks": [{ "name": "lan", "here": true, "problems": [] }, { "name": "inner", "here": true, "problems": [] }, { "name": "elsewhere", "here": false, "problems": [] }, { "name": "far", "here": true, "problems": [] }],
            "shared": [{ "name": "far", "cidrs": ["10.8.0.0/24"] }],
            "interfaces": [
                { "name": "eno1", "up": true, "carrier": true, "users": ["oxn-up"], "facts": { "speed": 1000, "member": { "working": true } }, "problems": [], "needed": "supports oxn-up", "group": null },
                { "name": "eno2", "up": true, "carrier": false, "users": ["oxn-up"], "facts": {}, "problems": ["It has no link, so the group up has one card less: look at its cable"], "group": null },
                { "name": "eno3", "up": true, "carrier": false, "users": ["vmbr0"], "facts": {}, "problems": [], "group": null },
                { "name": "eno4", "up": true, "carrier": false, "users": [], "facts": {}, "problems": [], "group": null },
                { "name": "oxn-up", "up": true, "carrier": true, "users": ["lan"], "facts": { "speed": 1000 }, "problems": [], "needed": "carries the default route", "group": "up" }],
            "ports": ports,
        } });
        let shared = json!({ "networks": [{ "id": "f1", "accepted": true, "member": true, "definition": { "name": "far" }, "problems": [], "members": [
            { "name": "a", "me": true, "accepted": true, "paired": true, "contact": null }, { "name": "b", "me": false, "accepted": true, "paired": true, "contact": { "connected": true } },
            { "name": "c", "me": false, "accepted": true, "paired": true, "contact": { "connected": false } }, { "name": "d", "me": false, "accepted": false, "paired": true, "contact": null }] }] });
        let mut k = Known { whole: true, net, fronts: Value::Null, shared, ports: BTreeMap::from([("vmbr0".into(), vec!["eno3".into(), "tap1".into()])]), machines };
        k.look();
        k
    }

    #[test]
    fn each_fault_is_in_its_place_and_is_said_once() {
        let mut off = member(103, &["net:gone"]);
        off.status = "stopped".into();
        let v = node(vec![member(100, &["net:lan", "net:far"]), member(101, &["net:lan"]), member(102, &["bridge:vmbr0", "nat"]), off]).summary(|_| true);
        let faults: Vec<_> = list(&v, "faults").map(|f| (text(f, "what"), text(f, "name"), text(f, "text"))).collect();
        assert!(faults.contains(&("card".into(), "eno2".into(), "It has no link, so the group up has one card less: look at its cable".into())), "{faults:?}");
        assert!(faults.contains(&("card".into(), "eno3".into(), "It has no link: look at its cable".into())), "a bridge that somebody else made uses it: {faults:?}");
        assert!(!faults.iter().any(|f| f.1 == "eno4"), "nobody uses it: {faults:?}");
        assert!(faults.contains(&("tunnel".into(), "c".into(), "It does not answer through the tunnel".into())), "{faults:?}");
        assert!(faults.contains(&("machine".into(), "m103".into(), "The network gone of its card is not on this node".into())), "{faults:?}");
        assert!(faults.contains(&("node".into(), String::new(), "The filter is not as it was decided".into())), "{faults:?}");
        assert_eq!(faults.len(), 5, "{faults:?}");
        assert_eq!(v["out"], json!(["oxn-up"]));
        assert_eq!(v["bridges"], json!([{ "name": "vmbr0", "over": ["eno3"] }]));
        let piece = |n: &str| list(&v, "pieces").find(|p| p["name"] == n).unwrap().clone();
        assert_eq!((piece("oxn-up")["kind"].clone(), piece("oxn-up")["mode"].clone(), piece("eno1")["in"].clone()), (json!("group"), json!("lacp"), json!("oxn-up")));
        let network = |n: &str| list(&v, "networks").find(|p| p["name"] == n).cloned();
        assert_eq!(network("lan").unwrap()["over"], "oxn-up");
        assert_eq!(network("lan").unwrap()["exits"], json!(["out"]));
        assert_eq!(network("far").unwrap()["nodes"], 3);
        assert!(network("elsewhere").is_none());
    }

    #[test]
    fn the_network_of_a_card_without_link_does_not_say_it_again() {
        let mut k = node(vec![]);
        k.net["data"]["intent"]["networks"][0]["kind"]["vlan"]["interfaces"]["a"] = "eno4".into();
        k.net["data"]["interfaces"][3]["users"] = json!(["lan"]);
        k.net["data"]["networks"][0]["problems"] = json!(["eno4 has no link: look at its cable"]);
        let v = k.summary(|_| true);
        assert_eq!(list(&v, "faults").filter(|f| f["name"] == "eno4" || f["name"] == "lan").count(), 1, "{}", v["faults"]);
        assert!(!list(&v, "networks").find(|n| n["name"] == "lan").unwrap()["problems"].is_null());
    }

    #[test]
    fn whoever_sees_some_machines_is_told_nothing_of_the_rest() {
        let mut k = node(vec![member(100, &["net:lan"])]);
        k.whole = false;
        let (v, page) = (k.summary(|n| n == "inner").to_string(), k.page(&Ask::default()).to_string());
        for hidden in ["eno", "oxn", "far", "elsewhere", "10.0.0.0/24", "filter", "tunnel", "pieces", "vlan", "webs"] {
            assert!(!v.contains(hidden) && !page.contains(hidden), "{hidden}: {v} {page}");
        }
        assert!(v.contains("\"lan\"") && v.contains("10.9.0.0/24"), "its own network by name, and the one that they may use: {v}");
        k.net = json!({ "state": "error", "message": "eno1 broke" });
        assert!(!k.summary(|_| false).to_string().contains("eno1"));
    }

    #[test]
    fn a_module_that_is_stopped_is_a_fault_only_where_it_is_needed() {
        let faults = |on: &[&str]| {
            let mut k = node(vec![member(100, on)]);
            k.net = json!({ "state": "absent" });
            k.summary(|_| true)["faults"].as_array().unwrap().iter().map(|f| f["what"].clone()).collect::<Vec<_>>()
        };
        assert_eq!(faults(&["net:lan", "nat"]), ["node"]);
        assert!(faults(&["nat"]).is_empty());
    }

    #[test]
    fn a_big_node_fits_in_a_small_answer() {
        let sets = [vec!["net:lan"], vec!["net:lan", "net:far"], vec!["nat"], vec!["net:inner"]];
        let k = node((100..2100).map(|i| member(i, &sets[i as usize % 4])).collect());
        let v = k.summary(|_| true);
        assert_eq!(list(&v, "ways").map(|w| w["machines"].as_u64().unwrap()).collect::<Vec<_>>(), [500; 4]);
        assert!(v.to_string().len() < 4000, "{}", v.to_string().len());
        let p = k.page(&Ask { on: Some("net:lan,net:far".into()), from: Some(990), ..Ask::default() });
        assert_eq!((p["total"].clone(), list(&p, "machines").count()), (json!(1000), 10));
        assert_eq!(list(&k.page(&Ask { limit: Some(5000), ..Ask::default() }), "machines").count(), PAGE);
        assert_eq!(k.page(&Ask { q: Some("m2099".into()), ..Ask::default() })["machines"][0]["id"], 2099);
    }

    #[test]
    fn a_machine_with_a_fault_comes_first() {
        let mut k = node(vec![member(100, &["net:lan"]), member(101, &["net:lan"])]);
        k.net["data"]["ports"][1]["plugged"] = false.into();
        k.look();
        let p = k.page(&Ask::default());
        assert_eq!((p["faults"].clone(), p["machines"][0]["id"].clone()), (json!(1), json!(101)));
        assert_eq!(k.page(&Ask { faults: Some(true), ..Ask::default() })["total"], 1);
    }

    #[test]
    fn a_bridge_does_not_lead_to_another_folder() {
        for wrong in ["", ".", "..", "../lo", "a/b"] {
            assert_eq!(under(wrong), None);
        }
    }
}
