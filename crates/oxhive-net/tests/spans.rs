//! Networks between nodes: what the filter lets through between three of them, who gives the
//! addresses and what the VM manager can ask for. All of it on simulated nodes.

mod common;

use common::{Body, Frame, Nft};
use oxhive_net::engine::Engine;
use oxhive_net::explain::{Query, Verdict};
use oxhive_net::giver::{Table, answer};
use oxhive_net::host::{Raw, Simulated, parse};
use oxhive_net::manage::{AllAgreed, Change, Limits, Machines, Spans};
use oxhive_net::model::*;
use oxhive_net::plan::{LinkKind, NodeState};
use oxhive_net::{Desired, compile, explain, plan};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

const NODES: [&str; 3] = ["a", "b", "c"];

fn key(i: usize) -> Key {
    Key([i as u8 + 1; 32])
}

fn mac(vm: u8) -> String {
    format!("52:54:00:00:00:{vm:02x}")
}

/// Machine `i + 1` is on node `i`; the third one is a router with any address.
fn on(i: usize) -> Desired {
    let card = |j: usize| json!({ "mac": mac(j as u8 + 1), "ips": [format!("10.9.0.{}", j + 1)], "any_address": j == 2 });
    let peers: Vec<_> = (0..3).filter(|j| *j != i).map(|j| json!({ "name": NODES[j], "key": key(j), "endpoint": format!("192.0.2.{}:14790", j + 1), "cards": [card(j)] })).collect();
    let mut own = card(i);
    let extra = json!({ "vm": format!("vm-{}", i + 1), "network": "red", "plug": { "node": NODES[i], "owner": 990 } });
    own.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    let network = |name: &str, vni: u32, cidr: &str, peers: Value| json!({ "name": name, "cidrs": [cidr], "gateway": null, "kind": { "shared": {
        "node": NODES[i], "key": key(i), "port": 14790, "id": format!("{vni:032x}"), "vni": vni, "peers": peers,
        "groups": [{ "name": "web", "macs": [mac(1)] }, { "name": "db", "macs": [mac(2)] }],
        "rules": [{ "name": "web-to-db", "from": { "group": "web" }, "to": "db", "services": ["tcp/5432"] }],
    } } });
    let d = json!({
        "nodes": [{ "name": NODES[i], "ip": "0.0.0.0" }],
        "networks": [network("red", 7, "10.9.0.0/24", json!(peers)), network("blue", 8, "10.8.0.0/24", json!([]))],
        "ports": [own, { "vm": "vm-99", "network": "blue", "mac": mac(99), "ips": ["10.8.0.99"], "plug": { "node": NODES[i], "owner": 990 } }],
    });
    Desired::from_json(&d.to_string()).unwrap()
}

fn tunnel(from: usize, to: usize) -> String {
    let d = on(from);
    d.networks[0].shared().unwrap().peers.iter().find(|p| p.name == NODES[to]).unwrap().tunnel("red")
}

fn frame(iif: &str, oif: &str, mac: String, ip: &str, body: Body) -> Frame {
    Frame { bridge: "oxb-red".into(), iif: iif.into(), oif: oif.into(), mac, ip: ip.into(), to: None, body, state: "new" }
}

fn tap(d: &Desired) -> String {
    d.ports[0].tap()
}

#[test]
fn between_nodes_only_what_the_rules_say_and_nobody_as_another() {
    let nft = |d: &Desired| Nft::parse(&compile(d, &d.nodes[0].name).unwrap().rules.render());
    let (a, b) = (on(0), on(1));
    let (na, nb) = (nft(&a), nft(&b));
    let (ab, ba, bc) = (tunnel(0, 1), tunnel(1, 0), tunnel(1, 2));
    let sql = Body::Ip("tcp", 40000, 5432);

    // From the machine to the tunnel, and out of it at the other side.
    let leaves = |ip: &str, m: u8, body: &Body| na.crosses(&frame(&tap(&a), &ab, mac(m), ip, body.clone()));
    let enters = |iif: &str, ip: &str, m: u8, body: &Body| nb.crosses(&frame(iif, &tap(&b), mac(m), ip, body.clone()));
    assert!(leaves("10.9.0.1", 1, &sql) && enters(&ba, "10.9.0.1", 1, &sql));
    assert!(!enters(&ba, "10.9.0.1", 1, &Body::Ip("tcp", 40000, 22)), "no rule");
    assert!(!leaves("10.9.0.2", 1, &sql) && !leaves("10.9.0.1", 2, &sql), "false address");
    // Even if the other node let it out.
    assert!(!enters(&ba, "10.9.0.7", 1, &sql), "false IP from another node");
    assert!(!enters(&ba, "10.9.0.7", 7, &sql) && !enters(&ba, "10.9.0.3", 3, &sql), "a card it did not say it had");
    assert!(!enters(&bc, "10.9.0.1", 1, &sql), "the card of node a, coming from node c");
    assert!(enters(&ba, "10.9.0.1", 1, &Body::Arp { mac: mac(1) }) && !enters(&ba, "10.9.0.1", 1, &Body::Arp { mac: mac(3) }));

    // A router of node c may bring packets of others, but not in the name of a known card.
    let ping = Body::Arp { mac: mac(50) };
    assert!(enters(&bc, "8.8.8.8", 50, &ping) && !enters(&ba, "8.8.8.8", 50, &ping));

    // Addresses never cross between nodes, neither asked for nor given.
    for (from, to) in [(68, 67), (67, 68)] {
        assert!(!leaves("0.0.0.0", 1, &Body::Ip("udp", from, to)) && !enters(&ba, "10.9.0.1", 1, &Body::Ip("udp", from, to)));
    }
    let giver = |m: String, ip: &str, from, to| na.crosses(&frame("oxd-red", &tap(&a), m, ip, Body::Ip("udp", from, to)));
    let (gm, gi) = a.networks[0].giver().unwrap();
    assert!(giver(gm.to_string(), &gi.to_string(), 67, 68) && !giver(mac(9), &gi.to_string(), 67, 68) && !giver(gm.to_string(), &gi.to_string(), 80, 5000));
    let asks = |to: u16| na.crosses(&frame(&tap(&a), "oxd-red", mac(1), "0.0.0.0", Body::Ip("udp", 68, to)));
    assert!(asks(67) && !asks(80));

    // On waking up at another node, it is heard everywhere; with a false card, nowhere.
    assert!(leaves("", 1, &Body::Announce) && !leaves("", 9, &Body::Announce));
    assert!(!leaves("fe80::1", 1, &Body::Other));
}

/// Its own node and the one where it arrives both look at it, so one of them is enough.
#[test]
fn what_leaves_a_machine_is_looked_at_on_both_nodes() {
    let with = |i: usize, to: Value| {
        let mut d = on(i);
        let Kind::Shared(s) = &mut d.networks[0].kind else { panic!() };
        s.exits = serde_json::from_value(json!([{ "name": "x", "from": "web", "to": to, "services": ["tcp/5432"] }])).unwrap();
        s.rules.push(serde_json::from_value(json!({ "name": "all", "from": { "group": "web" }, "to": "db", "services": ["tcp/1-65535"] })).unwrap());
        d.validate().unwrap();
        d
    };
    let nft = |d: &Desired| Nft::parse(&compile(d, &d.nodes[0].name).unwrap().rules.render());
    for (to, there) in [(json!({ "group": "db" }), true), (json!({ "cidr": "10.9.0.2" }), true), (json!({ "cidr": "10.9.0.3" }), false)] {
        let (a, b) = (with(0, to.clone()), with(1, to));
        let send = |port, state| {
            let f = Frame { to: Some((mac(2), "10.9.0.2".into())), state, ..frame(&tap(&a), &tunnel(0, 1), mac(1), "10.9.0.1", Body::Ip("tcp", 40000, port)) };
            [nft(&a).crosses(&f), nft(&b).crosses(&Frame { iif: tunnel(1, 0), oif: tap(&b), ..f })]
        };
        assert_eq!(send(5432, "new"), [there; 2]);
        assert_eq!(send(22, "new"), [false; 2]);
        assert_eq!(send(22, "established"), [true; 2]);
    }
    // To the one that gives the addresses, always.
    let a = with(0, json!({ "group": "db" }));
    let (gm, gi) = a.networks[0].giver().unwrap();
    for (from, to) in [("0.0.0.0", "255.255.255.255".to_string()), ("10.9.0.1", gi.to_string())] {
        assert!(nft(&a).crosses(&Frame { to: Some((gm.to_string(), to)), ..frame(&tap(&a), "oxd-red", mac(1), from, Body::Ip("udp", 68, 67)) }));
    }
}

#[test]
fn there_is_no_way_to_make_a_loop_nor_to_join_two_networks() {
    for (i, node) in NODES.into_iter().enumerate() {
        let s = compile(&on(i), node).unwrap().state;
        let tunnels: Vec<_> = s.links.values().filter(|l| matches!(l.kind, LinkKind::Tunnel { .. })).collect();
        assert_eq!(tunnels.len(), 2);
        assert!(tunnels.iter().all(|l| l.isolated && l.master.as_deref() == Some("oxb-red")));
        assert!(s.links.values().filter(|l| l.isolated).count() == 2 && s.links.contains_key("oxb-blue"));
        // Room for everything that goes around the packet of a machine.
        assert_eq!((s.links["oxb-red"].mtu, s.links[MESH].mtu), (1350, 1420));
        assert_eq!(s.mesh.as_ref().unwrap().peers.len(), 2);
    }
    assert_ne!(tunnel(0, 1), tunnel(0, 2));
    // The address of a node is in its key.
    assert_ne!(key(0).address(), key(1).address());
    assert!(serde_json::from_value::<Key>(json!("12")).is_err());
}

#[test]
fn a_plan_leaves_the_node_as_declared_and_then_does_nothing() {
    let want = compile(&on(0), "a").unwrap().state;
    let mut s = NodeState::default();
    for step in plan(&s, &want).steps {
        step.apply_to(&mut s);
        assert!(!step.describe().is_empty());
    }
    assert_eq!(s, want);
    assert!(plan(&s, &want).steps.is_empty());
    // Without its nodes, neither tunnels nor the encrypted interface are left.
    let mut alone = on(0);
    if let Kind::Shared(x) = &mut alone.networks[0].kind {
        x.peers.clear();
    }
    let want = compile(&alone, "a").unwrap().state;
    plan(&s, &want).steps.iter().for_each(|x| x.apply_to(&mut s));
    assert_eq!(s, want);
    assert!(s.mesh.is_none() && !s.links.contains_key(MESH) && s.links.contains_key(&tap(&alone)));
}

#[test]
fn what_iproute_says_is_understood() {
    let d = on(0);
    let want = compile(&d, "a").unwrap().state;
    let (name, l) = want.links.iter().find(|(_, l)| matches!(l.kind, LinkKind::Tunnel { .. })).unwrap();
    let LinkKind::Tunnel { vni, remote, port } = &l.kind else { unreachable!() };
    let links = json!([
        { "ifname": MESH, "mtu": 1420, "flags": ["UP"], "ifalias": "oxhive-net", "linkinfo": { "info_kind": "wireguard" } },
        { "ifname": name, "mtu": 1350, "flags": ["UP"], "ifalias": "oxhive-net", "master": "oxb-red",
          "linkinfo": { "info_kind": "geneve", "info_data": { "id": vni, "remote6": remote, "port": port }, "info_slave_data": { "isolated": true } } },
        { "ifname": "oxd-red", "mtu": 1350, "flags": ["UP"], "ifalias": "oxhive-net", "master": "oxb-red", "linkinfo": { "info_kind": "tun" } },
    ]);
    let addresses = json!([{ "ifname": MESH, "addr_info": [{ "local": key(0).address(), "scope": "global" }] }]);
    let raw = Raw { links: links.to_string(), addresses: addresses.to_string(), mesh: want.mesh.clone(), ..Raw::default() };
    let (s, env) = parse(&raw, &Default::default()).unwrap();
    assert_eq!(s.links.len(), 3);
    assert!(s.links.iter().all(|(n, l)| want.links[n] == *l), "{s:?}");
    assert_eq!(s.mesh, want.mesh);
    assert!(env.protected.is_empty(), "nobody manages the node through there");
}

#[test]
fn it_explains_what_happens_between_nodes() {
    let ask = |from: &str, to: &str, service: &str| {
        explain(&on(0), &Query { from: from.into(), to: to.into(), service: service.parse().unwrap() }).unwrap().verdict
    };
    assert_eq!(ask("vm-1", "10.9.0.2", "tcp/5432"), Verdict::Allowed);
    assert_eq!(ask("vm-1", "10.9.0.2", "tcp/22"), Verdict::Blocked);
    assert_eq!(ask("10.9.0.2", "vm-1", "tcp/5432"), Verdict::Blocked);
}

#[test]
fn what_makes_no_sense_is_refused() {
    let bad = |f: &dyn Fn(&mut Value)| {
        let mut v = serde_json::to_value(on(0)).unwrap();
        f(&mut v);
        Desired::from_json(&v.to_string()).unwrap_err().to_string()
    };
    let shared = "/networks/0/kind/shared";
    let set = |path: &str, x: Value| {
        let path = format!("{shared}{path}");
        bad(&move |v| *v.pointer_mut(&path).unwrap() = x.clone())
    };
    assert!(set("/peers/0/key", json!(key(0))).contains("same key"));
    assert!(set("/vni", json!(8)).contains("same number"));
    assert!(set("/peers/0/name", json!("b; rm")).contains("node name"));
    assert!(set("/peers/0/endpoint", json!("0.0.0.0:1")).contains("Invalid address"));
    assert!(set("/peers/0/cards/0/ips", json!(["10.9.0.254"])).contains("not valid"), "that of whoever gives the addresses");
    assert!(set("/peers/0/cards/0/ips", json!(["10.7.0.1"])).contains("not valid"));
    assert!(set("/rules/0/to", json!("nobody")).contains("not valid"));
    assert!(bad(&|v| v["networks"][0]["gateway"] = json!("10.9.0.254")).contains("choose another"));
    assert!(bad(&|v| v["ports"][0]["dhcp_server"] = json!(true)).contains("given by Oxhive"));
    assert!(bad(&|v| v["ports"][0]["ips"] = json!([])).contains("no address"));
    assert!(bad(&|v| v["networks"][0]["mtu"] = json!(9200)).contains("MTU"));
}

// ---- Who gives the addresses ----

fn table() -> Table {
    let mut d = on(0);
    d.networks[0].gateway = Some("10.9.0.3".parse().unwrap());
    Table::of(&d, &d.networks[0]).unwrap()
}

fn sum(b: &[u8]) -> u32 {
    let s: u32 = b.chunks(2).map(|c| u32::from(u16::from_be_bytes([c[0], *c.get(1).unwrap_or(&0)]))).sum();
    (s & 0xffff) + (s >> 16)
}

/// A request as a machine makes it: with the kind, the address it already has and its options.
fn asks(vm: u8, kind: u8, current: [u8; 4], options: &[u8]) -> Vec<u8> {
    let m = [0x52, 0x54, 0, 0, 0, vm];
    let mut b = [&[1, 1, 6, 0, 9, 9, 9, 9, 0, 0, 0, 0], &current[..], &[0; 12], &m, &[0; 202], &[99, 130, 83, 99, 53, 1, kind], options, &[255]].concat();
    b.resize(b.len().max(300), 0);
    let udp = [&[0, 68, 0, 67], &((b.len() + 8) as u16).to_be_bytes()[..], &[0, 0], &b].concat();
    let ip = [&[0x45, 0], &((udp.len() + 20) as u16).to_be_bytes()[..], &[0, 0, 0, 0, 64, 17, 0, 0], &current, &[255; 4], &udp].concat();
    [&[255; 6], &m[..], &[8, 0], &ip].concat()
}

fn option(reply: &[u8], code: u8) -> Option<Vec<u8>> {
    let mut b = &reply[14 + 28 + 240..];
    while b[0] != 255 {
        let len = usize::from(b[1]);
        if b[0] == code {
            return Some(b[2..2 + len].to_vec());
        }
        b = &b[2 + len..];
    }
    None
}

#[test]
fn each_machine_gets_its_own_address_and_only_from_its_node() {
    let t = table();
    for (kind, reply) in [(1, 2), (3, 5)] {
        let r = answer(&asks(1, kind, [0; 4], &[]), &t).unwrap();
        assert_eq!((&r[..6], &r[6..12]), (&[0x52, 0x54, 0, 0, 0, 1][..], &t.mac.0[..]));
        assert_eq!(&r[14 + 28 + 16..][..4], [10, 9, 0, 1]);
        assert_eq!(option(&r, 53).unwrap(), [reply]);
        assert_eq!(option(&r, 1).unwrap(), [255, 255, 255, 0]);
        assert_eq!(option(&r, 3).unwrap(), [10, 9, 0, 3]);
        assert_eq!(option(&r, 26).unwrap(), 1350u16.to_be_bytes());
        assert_eq!(sum(&r[14..34]), 0xffff, "IP header");
        let len = &r[38..40];
        assert_eq!(sum(&[&r[26..34], &[0, 17], len, &r[34..]].concat()), 0xffff, "UDP");
    }
    // Neither the machines of another node nor unknown ones.
    assert!(answer(&asks(2, 1, [0; 4], &[]), &t).is_none() && answer(&asks(9, 1, [0; 4], &[]), &t).is_none());
    // One that remembers an address from another network is told to forget it.
    let r = answer(&asks(1, 3, [0; 4], &[50, 4, 192, 168, 1, 5]), &t).unwrap();
    assert_eq!((option(&r, 53).unwrap(), option(&r, 51)), (vec![6], None));
    assert!(answer(&asks(1, 3, [0; 4], &[54, 4, 10, 9, 0, 9]), &t).is_none(), "it chose another server");
    // It renews by asking directly, also on the node where it is now.
    let mut renew = asks(1, 3, [10, 9, 0, 1], &[]);
    renew[..6].copy_from_slice(&t.mac.0);
    assert_eq!(&answer(&renew, &t).unwrap()[30..34], [10, 9, 0, 1]);

    let arp = [&[255; 6][..], &[0x52, 0x54, 0, 0, 0, 1], &[8, 6, 0, 1, 8, 0, 6, 4, 0, 1], &[0x52, 0x54, 0, 0, 0, 1], &[10, 9, 0, 1], &[0; 6], &t.ip.octets()].concat();
    let r = answer(&arp, &t).unwrap();
    assert_eq!((r[21], &r[22..28], &r[28..32]), (2, &t.mac.0[..], &t.ip.octets()[..]));
    let mut other = arp.clone();
    other[41] = 2;
    assert!(answer(&other, &t).is_none());
}

#[test]
fn no_frame_however_odd_breaks_it() {
    let (t, good) = (table(), asks(1, 3, [0; 4], &[50, 4, 10, 9, 0, 1, 55, 2, 1, 3]));
    for n in 0..good.len() {
        let _ = answer(&good[..n], &t);
        for x in [0, 1, 0x7f, 0xff] {
            let mut b = good.clone();
            b[n] = x;
            let _ = answer(&b, &t);
        }
    }
}

// ---- What the VM manager may ask for ----

struct Lab {
    dir: PathBuf,
    engine: Engine<Simulated>,
    limits: Limits,
}

impl Drop for Lab {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn agreed(name: &str, vni: u32, cidr: &str, peers: Value) -> Value {
    json!({ "id": format!("{vni:032x}"), "name": name, "vni": vni, "cidr": cidr, "mtu": 1350, "peers": peers })
}

impl Lab {
    fn new() -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!("oxhive-spans-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(&dir).unwrap();
        Lab { engine: Engine { host: Simulated::default(), dir: dir.clone(), node: "a".into() }, dir, limits: Limits { owner: 990, ..Limits::default() } }
    }

    fn share(&self, networks: Value) -> oxhive_net::Result<Spans> {
        let all: AllAgreed = serde_json::from_value(json!({ "networks": networks })).unwrap();
        self.engine.share(&all, &self.limits)
    }

    fn sync(&self, cards: Value) -> Vec<oxhive_net::manage::Plugged> {
        let m: Machines = serde_json::from_value(json!({ "vms": [1, 2], "cards": cards })).unwrap();
        self.engine.sync(&m, &self.limits).unwrap()
    }

    fn links(&self) -> Vec<String> {
        self.engine.host.0.lock().unwrap().0.links.keys().cloned().collect()
    }
}

#[test]
fn the_networks_agreed_on_appear_and_disappear_without_touching_the_rest() {
    let lab = Lab::new();
    assert!(lab.share(json!([])).unwrap().networks.is_empty());
    let now = lab.engine.overview(&lab.limits).unwrap();
    let mut c = Change { revision: now.revision, intent: now.intent };
    c.intent.networks.push(serde_json::from_value(json!({ "name": "lan", "kind": { "local": { "node": "a" } }, "cidrs": ["10.1.0.0/24"] })).unwrap());
    let id = lab.engine.change(&c, &lab.limits, false, 60, &|_| Ok(())).unwrap().pending.unwrap().id;
    // While a change waits for an answer, nothing else moves.
    assert!(lab.share(json!([])).is_err());
    lab.engine.confirm(&id).unwrap();

    let peer = json!([{ "name": "b", "key": key(1), "endpoint": "192.0.2.2:14790", "cards": [{ "mac": mac(9), "ips": ["10.9.0.9"] }] }]);
    let revision = lab.engine.overview(&lab.limits).unwrap().revision;
    // One that clashes does not spoil the other.
    let r = lab.share(json!([agreed("red", 7, "10.9.0.0/24", peer.clone()), agreed("bad", 8, "10.1.0.0/16", json!([]))])).unwrap();
    assert!(r.networks[0].problems.is_empty() && r.networks[1].problems[0].contains("overlap"), "{r:?}");
    assert_eq!((r.port, r.nodes.len(), r.key), (14790, 1, lab.engine.key().unwrap()));
    assert!(lab.links().contains(&MESH.to_string()) && lab.links().contains(&"oxd-red".to_string()));
    let o = lab.engine.overview(&lab.limits).unwrap();
    assert_eq!((o.revision, o.intent.networks.len()), (revision, 1), "it is not among those declared by hand");
    assert!(lab.engine.spanning(&lab.limits).unwrap().networks[0].problems.is_empty());

    let card = |vm: u8, network: &str| json!({ "vm": vm, "network": network, "mac": mac(vm), "ips": [if network == "red" { format!("10.9.0.{vm}") } else { format!("10.1.0.{vm}") }], "running": true });
    let out = lab.sync(json!([card(1, "red"), card(2, "lan")]));
    assert!(out.iter().all(|p| p.tap.is_some()), "{out:?}");
    assert_eq!((out[0].mtu, out[1].mtu), (1350, 1500));
    // A change by hand keeps it; and it cannot be declared by hand.
    let now = lab.engine.overview(&lab.limits).unwrap();
    let mut c = Change { revision: now.revision, intent: now.intent };
    c.intent.networks[0].mtu = Some(1400);
    let id = lab.engine.change(&c, &lab.limits, false, 60, &|_| Ok(())).unwrap().pending.unwrap().id;
    lab.engine.confirm(&id).unwrap();
    assert!(lab.links().contains(&"oxb-red".to_string()));
    c.intent.networks.push(on(0).networks.remove(0));
    c.revision = lab.engine.overview(&lab.limits).unwrap().revision;
    assert!(lab.engine.preview_change(&c, &lab.limits).unwrap_err().to_string().contains("not declared here"));

    // Taken away with a machine on it: the machine keeps its switch, alone.
    lab.share(json!([])).unwrap();
    assert!(lab.links().contains(&"oxb-red".to_string()) && !lab.links().contains(&MESH.to_string()));
    lab.sync(json!([card(2, "lan")]));
    lab.share(json!([])).unwrap();
    assert!(!lab.links().contains(&"oxb-red".to_string()) && lab.links().contains(&"oxb-lan".to_string()));
}

/// Whoever waits for an answer while it is moved has nothing to say again: it is the other end that
/// insists, and the filter of the new node did not see the connection begin.
#[test]
fn the_answers_of_a_machine_that_arrives_are_let_in_for_a_while() {
    let lab = Lab::new();
    let there = |vms: &[u8]| {
        let cards: Vec<_> = vms.iter().map(|vm| json!({ "mac": mac(*vm), "ips": [format!("10.9.0.{vm}")] })).collect();
        lab.share(json!([agreed("red", 7, "10.9.0.0/24", json!([{ "name": "b", "key": key(1), "cards": cards }]))])).unwrap();
    };
    let sync = |vms: &[u8]| {
        let cards: Vec<_> = vms.iter().map(|vm| json!({ "vm": vm, "network": "red", "mac": mac(*vm), "ips": [format!("10.9.0.{vm}")], "running": true })).collect();
        assert!(lab.sync(json!(cards)).iter().all(|p| p.error.is_none()));
    };
    let current = || lab.engine.current().unwrap().unwrap().desired;
    let lets = |vm: u8| {
        let d = current();
        let port = d.ports.iter().find(|p| p.vm == format!("vm-{vm}")).unwrap();
        let rules = compile(&d, "a").unwrap().rules;
        let chain = rules.0.iter().find(|c| c.name == format!("in_{}", port.tap())).unwrap();
        chain.lines.iter().any(|l| l.note == "of a connection that came with it")
    };
    // Machine 2 begins here, and machine 1 arrives from node b.
    there(&[1]);
    sync(&[2, 1]);
    assert!(lets(1) && !lets(2));
    there(&[]);
    sync(&[2, 1]);
    assert!(lets(1), "it has just arrived");
    // Machine 2 is being sent there: here nothing changes for it.
    there(&[2]);
    sync(&[2, 1]);
    assert!(!lets(2));
    there(&[]);

    let file = lab.dir.join("applied.json");
    let mut saved: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    let port = saved["desired"]["ports"].as_array_mut().unwrap().iter_mut().find(|p| p["vm"] == "vm-1").unwrap();
    port["moved"] = json!(port["moved"].as_u64().unwrap() - 121);
    std::fs::write(&file, saved.to_string()).unwrap();
    sync(&[2, 1]);
    assert!(!lets(1) && current().ports.iter().all(|p| p.moved.is_none()), "two minutes later it is like the others");
}

#[test]
fn the_private_key_is_only_for_its_owner() {
    let lab = Lab::new();
    let public = lab.engine.key().unwrap();
    assert_eq!(lab.engine.key().unwrap(), public, "it lasts");
    let file = Engine::<Simulated>::key_file(&lab.dir);
    let private: String = std::fs::read(&file).unwrap().iter().map(|b| format!("{b:02x}")).collect();
    #[cfg(unix)]
    assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&file).unwrap().permissions()) & 0o777, 0o600);
    lab.share(json!([agreed("red", 7, "10.9.0.0/24", json!([{ "name": "b", "key": key(1), "cards": [] }]))])).unwrap();
    assert_eq!(std::fs::read_dir(&lab.dir).unwrap().count(), 3, "applied, lock and key");
    for f in std::fs::read_dir(&lab.dir).unwrap().map(|f| f.unwrap().path()).filter(|f| *f != file) {
        assert!(!String::from_utf8_lossy(&std::fs::read(f).unwrap()).contains(&private));
    }
    let said = serde_json::to_string(&lab.engine.spanning(&lab.limits).unwrap()).unwrap() + &serde_json::to_string(&lab.engine.overview(&lab.limits).unwrap()).unwrap();
    assert!(said.contains(&public.to_string()) && !said.contains(&private));
}
