//! Remote access on a simulated node: who gets in, and what the filter lets through.

mod common;

use common::{Body, Frame, Nft};
use oxhive_net::Error;
use oxhive_net::compile;
use oxhive_net::door::{Door, Open, build};
use oxhive_net::engine::Engine;
use oxhive_net::host::Simulated;
use oxhive_net::manage::{Change, Limits, Machines};
use oxhive_net::model::Desired;
use serde_json::{Value, json};
use std::path::PathBuf;

const ONE: &str = "1111111111111111111111111111111111111111111111111111111111111111";
const TWO: &str = "2222222222222222222222222222222222222222222222222222222222222222";

fn desired() -> Desired {
    let port = |vm: &str, net: &str, n: u8, ips: &[&str]| json!({ "vm": vm, "network": net, "mac": format!("52:54:00:00:00:{n:02x}"), "ips": ips });
    let d = json!({
        "nodes": [{ "name": "a", "ip": "192.0.2.11" }],
        "networks": [
            { "name": "lan", "kind": { "local": { "node": "a" } }, "cidrs": ["10.20.0.0/24"], "dhcp": {}, "door": "10.20.0.200" },
            { "name": "out", "kind": { "vlan": { "vlan": 20, "interfaces": { "a": "eno2" } } }, "cidrs": ["10.30.0.0/24"], "door": "10.30.0.200" },
            { "name": "shut", "kind": { "local": { "node": "a" } }, "cidrs": ["10.40.0.0/24"], "dhcp": {} }
        ],
        "ports": [
            port("vm-1", "lan", 1, &["10.20.0.2"]), port("vm-2", "lan", 2, &["10.20.0.3"]), port("vm-2", "out", 3, &["10.30.0.3"]),
            port("vm-3", "shut", 4, &["10.40.0.4"]), port("vm-4", "out", 5, &[]), port("other", "lan", 6, &["10.20.0.6"])
        ],
        "groups": [], "rules": []
    });
    Desired::from_json(&d.to_string()).unwrap()
}

fn open(devices: Value) -> Open {
    serde_json::from_value(json!({ "on": true, "port": 14794, "range": "10.213.0.0/20", "devices": devices })).unwrap()
}

fn two() -> Value {
    json!([{ "key": ONE, "address": "10.213.0.2", "machines": [1, 3, 4, 77] }, { "key": TWO, "address": "10.213.0.3", "machines": [2] }])
}

fn reached(d: &Door) -> Vec<Vec<String>> {
    d.devices.iter().map(|x| x.reaches.iter().map(|i| i.to_string()).collect()).collect()
}

#[test]
fn a_device_only_reaches_what_it_was_given() {
    let d = build(&open(two()), &desired(), "a");
    // Neither a network that is not open, nor a machine whose address is not known, nor one that is not of the manager.
    assert_eq!(reached(&d), [vec!["10.20.0.2"], vec!["10.20.0.3", "10.30.0.3"]]);
    let t = d.rules();
    assert!(t.contains("elements = { 10.213.0.2 . 10.20.0.2, 10.213.0.3 . 10.20.0.3, 10.213.0.3 . 10.30.0.3 }"), "{t}");
    assert!(t.contains("oifname \"oxs-lan\" snat ip to 10.20.0.200") && t.contains("oifname \"oxs-out\" snat ip to 10.30.0.200"), "{t}");
    assert!(!t.contains("shut"));
    let routes: Vec<_> = d.routes().into_iter().map(|(c, l)| format!("{c} {l}")).collect();
    assert_eq!(routes, ["10.20.0.0/24 oxs-lan", "10.30.0.0/24 oxs-out", "10.213.0.0/20 oxw-door"]);
    assert!(!build(&open(json!([])), &desired(), "a").rules().contains("elements"));
}

#[test]
fn on_the_switch_the_door_is_only_itself_and_only_calls_machines() {
    let d = desired();
    let f = Nft::parse(&compile(&d, "a").unwrap().rules.render());
    let tap = |vm: &str, net: &str| d.ports.iter().find(|p| p.vm == vm && p.network == net).unwrap().tap();
    let (lan, out) = (d.network("lan").unwrap(), d.network("out").unwrap());
    let from = |n: &oxhive_net::model::Network, oif: String| Frame {
        bridge: n.bridge(), iif: n.door_link(), oif, mac: n.door().unwrap().0.to_string(), ip: n.door().unwrap().1.to_string(), to: None, body: Body::Ip("tcp", 40000, 22), state: "new",
    };
    assert!(f.crosses(&from(lan, tap("vm-1", "lan"))));
    assert!(f.crosses(&from(out, tap("vm-2", "out"))));
    assert!(!f.crosses(&Frame { ip: "10.20.0.3".into(), ..from(lan, tap("vm-1", "lan")) }));
    assert!(!f.crosses(&Frame { mac: "52:54:00:00:00:02".into(), ..from(lan, tap("vm-1", "lan")) }));
    assert!(!f.crosses(&from(out, "oxv-out".into())), "to what is outside");
    assert!(!f.crosses(&from(lan, "oxd-lan".into())), "to whoever gives the addresses");
    // From outside, nobody is the door.
    assert!(!f.crosses(&Frame { iif: "oxv-out".into(), ..from(out, tap("vm-2", "out")) }));

    // A machine only answers.
    let back = |state| Frame { iif: tap("vm-1", "lan"), oif: lan.door_link(), mac: "52:54:00:00:00:01".into(), ip: "10.20.0.2".into(), to: None, body: Body::Ip("tcp", 22, 40000), state, bridge: lan.bridge() };
    assert!(f.crosses(&back("established")) && !f.crosses(&back("new")));
    // And none may say that it is the door, not even one without a fixed address.
    let liar = Frame { iif: tap("vm-4", "out"), oif: tap("vm-2", "out"), mac: "52:54:00:00:00:05".into(), ip: "10.30.0.200".into(), to: None, body: Body::Arp { mac: "52:54:00:00:00:05".into() }, state: "new", bridge: out.bridge() };
    assert!(!f.crosses(&liar) && f.crosses(&Frame { ip: "10.30.0.9".into(), ..liar.clone() }));
}

#[test]
fn an_address_for_the_door_has_to_be_free() {
    let bad = |f: fn(&mut Desired)| {
        let mut d = desired();
        f(&mut d);
        let Err(Error::Invalid(e)) = d.validate() else { panic!("accepted") };
        e.join("\n")
    };
    assert!(bad(|d| d.networks[0].door = Some([10, 20, 0, 2].into())).contains("it is the address of remote access"));
    assert!(bad(|d| d.networks[0].door = Some([10, 20, 0, 254].into())).contains("already taken"));
    assert!(bad(|d| d.networks[0].door = Some([10, 21, 0, 2].into())).contains("is not one of network lan"));
    assert!(bad(|d| {
        d.nodes.push(serde_json::from_value(json!({ "name": "b", "ip": "192.0.2.12" })).unwrap());
        d.networks[1].kind = serde_json::from_value(json!({ "vlan": { "vlan": 20, "interfaces": { "a": "eno2", "b": "eno2" } } })).unwrap();
    })
    .contains("only reaches networks of one node"));
    let d = desired();
    assert!(!(1..255).any(|n| d.networks[0].free(&(1..n).map(|i| [10, 20, 0, i].into()).collect()) == d.networks[0].door));
}

struct Lab(PathBuf);

impl Drop for Lab {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn an_access_is_taken_away_also_while_a_change_waits() {
    let lab = Lab(std::env::temp_dir().join(format!("oxhive-door-{}", std::process::id())));
    std::fs::create_dir_all(&lab.0).unwrap();
    let e = Engine { host: Simulated::default(), dir: lab.0.clone(), node: "a".into() };
    let limits = Limits { owner: 990, ..Limits::default() };
    let edit = |f: &dyn Fn(&mut Value)| {
        let o = e.overview(&limits).unwrap();
        let mut i = serde_json::to_value(&o.intent).unwrap();
        f(&mut i);
        Change { revision: o.revision, intent: serde_json::from_value(i).unwrap() }
    };
    let s = e.door().unwrap();
    assert!(!s.on && s.places.is_empty() && s.devices.is_empty());

    let id = e.change(&edit(&|i| i["networks"] = json!([{ "name": "lan", "kind": { "local": { "node": "a" } }, "cidrs": ["10.20.0.0/24"], "dhcp": {} }])), &limits, false, 60, &|_| Ok(())).unwrap().pending.unwrap().id;
    e.confirm(&id).unwrap();
    let card = json!({ "vm": 1, "network": "lan", "mac": "52:54:00:00:00:01", "running": true });
    let m: Machines = serde_json::from_value(json!({ "vms": [1], "cards": [card] })).unwrap();
    e.sync(&m, &limits).unwrap();
    assert!(e.door().unwrap().cards.is_empty(), "it is not open");
    let id = e.change(&edit(&|i| i["networks"][0]["door"] = "10.20.0.9".into()), &limits, false, 60, &|_| Ok(())).unwrap().pending.unwrap().id;
    e.confirm(&id).unwrap();
    assert!(e.host.0.lock().unwrap().0.links.contains_key("oxr-lan"));

    let s = e.open_door(&open(two())).unwrap();
    assert!(s.on && s.devices.len() == 2 && s.problems.is_empty(), "{s:?}");
    assert_eq!((s.cards[0].vm, s.cards[0].ips.len(), s.cards[0].problem.clone()), (1, 1, None));
    // The ports of the machines go on being changed with it open.
    e.sync(&m, &limits).unwrap();
    assert!(e.host.0.lock().unwrap().0.links.contains_key("oxr-lan"));

    e.change(&edit(&|i| i["networks"].as_array_mut().unwrap().push(json!({ "name": "same", "kind": { "local": { "node": "a" } }, "cidrs": ["10.213.8.0/24"] }))), &limits, false, 60, &|_| Ok(())).unwrap();
    assert!(e.sync(&m, &limits).is_err());
    let s = e.open_door(&open(json!([two()[1]]))).unwrap();
    assert_eq!(s.devices.iter().map(|d| d.key.to_string()).collect::<Vec<_>>(), [TWO]);
    assert!(s.problems[0].contains("are also those of network same"), "{:?}", s.problems);
    e.revert().unwrap();
    // It is remembered, and what is refused changes nothing.
    for wrong in [
        json!([two()[0], two()[0]]),
        json!([{ "key": ONE, "address": "10.214.0.2", "machines": [] }]),
        json!([{ "key": ONE, "address": "10.213.0.0", "machines": [] }]),
        json!([{ "key": "0".repeat(64), "address": "10.213.0.9", "machines": [] }]),
    ] {
        assert!(matches!(e.open_door(&open(wrong)), Err(Error::Invalid(_))));
    }
    assert!(e.open_door(&Open { port: 14790, ..open(json!([])) }).is_err() && e.open_door(&Open { range: "8.8.0.0/20".parse().unwrap(), ..open(json!([])) }).is_err());
    assert_eq!(e.door().unwrap().devices.len(), 1);
    assert!(!e.open_door(&Open { on: false, ..open(two()) }).unwrap().on);
    assert!(e.door().unwrap().devices.is_empty());
}
