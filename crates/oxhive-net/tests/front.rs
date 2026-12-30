//! Services of several machines on a simulated node: what is declared, who gets to them, and what is said of them.

mod common;

use common::{Body, Frame, Nft};
use oxhive_front::{Report, ServiceReport, TargetReport};
use oxhive_net::Error;
use oxhive_net::compile;
use oxhive_net::engine::{Engine, Options};
use oxhive_net::front::{orders, places, rules, status};
use oxhive_net::host::Simulated;
use oxhive_net::manage::{Change, Limits};
use oxhive_net::model::{Desired, Network};
use serde_json::{Value, json};

fn declared() -> Value {
    let port = |vm: &str, net: &str, n: u8, ips: &[&str], on: bool| {
        let mut p = json!({ "vm": vm, "network": net, "mac": format!("52:54:00:00:00:{n:02x}"), "ips": ips });
        if on {
            p["plug"] = json!({ "node": "a", "owner": 0 });
        }
        p
    };
    let mut router = port("vm-6", "lan", 6, &["10.20.0.6"], true);
    router["any_address"] = true.into();
    json!({
        "nodes": [{ "name": "a", "ip": "192.0.2.11" }],
        "networks": [
            { "name": "lan", "kind": { "local": { "node": "a" } }, "cidrs": ["10.20.0.0/24"], "dhcp": { "names": true }, "fronts": [
                { "name": "web", "address": "10.20.0.50", "port": 80, "to_port": 8080, "to": "webs" },
                { "name": "db", "address": "10.20.0.51", "port": 5432, "to": "dbs", "from": "webs", "proxy": true }
            ] },
            { "name": "out", "kind": { "vlan": { "vlan": 20, "interfaces": { "a": "eno2" } } }, "cidrs": ["10.30.0.0/24"], "fronts": [
                { "name": "web", "address": "10.30.0.50", "port": 443, "to": "webs" }
            ] }
        ],
        "ports": [
            port("vm-1", "lan", 1, &["10.20.0.2"], true), port("vm-2", "lan", 2, &["10.20.0.3"], false), port("vm-3", "lan", 3, &["10.20.0.4"], true),
            port("vm-1", "out", 4, &["10.30.0.2"], true), port("vm-5", "out", 5, &[], true), router
        ],
        "groups": [{ "name": "webs", "vms": ["vm-1", "vm-2", "vm-5", "vm-6"] }, { "name": "dbs", "vms": ["vm-3"] }],
        "rules": []
    })
}

fn desired() -> Desired {
    Desired::from_json(&declared().to_string()).unwrap()
}

fn wrong(f: impl FnOnce(&mut Value)) -> String {
    let mut d = declared();
    f(&mut d);
    match Desired::from_json(&d.to_string()) {
        Err(Error::Invalid(e)) => e.join("\n"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn what_cannot_work_is_refused_with_the_reason() {
    let at = |d: &mut Value, i: usize, what: &str, v: Value| d["networks"][0]["fronts"][i][what] = v;
    for (what, v, says) in [
        ("address", json!("10.20.0.4"), "10.20.0.4 is taken in lan: it is the address of the service web"),
        ("address", json!("10.20.0.254"), "already taken"),
        ("address", json!("10.99.0.1"), "not one of network lan"),
        ("port", json!(0), "from 1 to 65535"),
        ("to_port", json!(0), "from 1 to 65535"),
        ("name", json!("Web"), "Invalid name for a service"),
        ("name", json!("a.b"), "Invalid name for a service"),
        ("name", json!("db"), "Two services of lan are called db"),
        ("to", json!("nobody"), "a group that does not exist"),
        ("from", json!("nobody"), "a group that does not exist"),
    ] {
        let e = wrong(|d| at(d, 0, what, v.clone()));
        assert!(e.contains(says), "{what} {v}: {e}");
    }
    // The same address serves for two of them, at different ports.
    let mut d = declared();
    at(&mut d, 0, "address", json!("10.20.0.51"));
    assert!(Desired::from_json(&d.to_string()).is_ok());
    let e = wrong(|d| {
        at(d, 0, "address", json!("10.20.0.51"));
        at(d, 0, "port", json!(5432));
    });
    assert!(e.contains("Two services of lan are at 10.20.0.51"), "{e}");
    let e = wrong(|d| d["networks"][1]["fronts"][0]["address"] = json!("0.0.0.0"));
    assert!(e.contains("Write an address for the service web"), "{e}");
    let e = wrong(|d| {
        d["nodes"].as_array_mut().unwrap().push(json!({ "name": "b", "ip": "192.0.2.12" }));
        d["networks"][1]["kind"]["vlan"]["interfaces"]["b"] = json!("eno2");
    });
    assert!(e.contains("only be in a network of one node"), "{e}");
}

#[test]
fn it_is_shared_among_those_that_are_on_and_known() {
    let p = orders(&desired(), "a");
    let text = serde_json::to_value(&p).unwrap();
    assert_eq!(text, json!({ "services": [
        { "id": "lan/web", "at": "10.20.0.50:80", "from": "10.20.0.50", "to": [{ "vm": "vm-1", "at": "10.20.0.2:8080" }], "proxy": false },
        { "id": "lan/db", "at": "10.20.0.51:5432", "from": "10.20.0.51", "to": [{ "vm": "vm-3", "at": "10.20.0.4:5432" }], "proxy": true },
        { "id": "out/web", "at": "10.30.0.50:443", "from": "10.30.0.50", "to": [{ "vm": "vm-1", "at": "10.30.0.2:443" }], "proxy": false }
    ] }));
    assert!(orders(&desired(), "b").services.is_empty());
}

#[test]
fn on_the_node_only_the_services_are_open_and_only_to_who_may_call() {
    let t = rules(&places(&desired(), "a"));
    let mine: Vec<_> = t.lines().map(str::trim).filter(|l| l.contains("tcp dport")).collect();
    assert_eq!(mine, [
        "iifname \"oxg-lan\" ip daddr 10.20.0.50 tcp dport 80 accept",
        "iifname \"oxg-lan\" ether saddr { 52:54:00:00:00:01, 52:54:00:00:00:02, 52:54:00:00:00:06 } ip daddr 10.20.0.51 tcp dport 5432 accept",
        "iifname \"oxg-out\" ip daddr 10.30.0.50 tcp dport 443 accept",
    ]);
    assert!(t.contains("ip daddr { 10.20.0.50, 10.20.0.51, 10.30.0.50 } drop"), "{t}");
    // Without anybody in the group, nobody; never everybody.
    let mut d = desired();
    d.groups[0].vms.clear();
    assert!(!rules(&places(&d, "a")).contains("dport 5432"));
}

#[test]
fn on_the_switch_nobody_passes_for_a_service() {
    let d = desired();
    let f = Nft::parse(&compile(&d, "a").unwrap().rules.render());
    let tap = |vm: &str, net: &str| d.ports.iter().find(|p| p.vm == vm && p.network == net).unwrap().tap();
    let (lan, out) = (d.network("lan").unwrap(), d.network("out").unwrap());
    let from = |n: &Network, oif: String, port| Frame {
        bridge: n.bridge(), iif: n.front_link(), oif, mac: n.front().unwrap().to_string(), ip: n.fronts[0].address.to_string(), to: None, body: Body::Ip("tcp", 40000, port), state: "new",
    };
    assert!(f.crosses(&from(lan, tap("vm-1", "lan"), 8080)));
    assert!(!f.crosses(&from(lan, tap("vm-1", "lan"), 80)), "to a port that is not of the service");
    assert!(!f.crosses(&from(lan, tap("vm-3", "lan"), 8080)), "to a machine that is not of the service");
    assert!(f.crosses(&Frame { state: "established", ..from(lan, tap("vm-3", "lan"), 50000) }), "an answer to whoever calls");
    assert!(!f.crosses(&Frame { ip: "10.20.0.9".into(), ..from(lan, tap("vm-1", "lan"), 8080) }));
    assert!(!f.crosses(&from(lan, "oxd-lan".into(), 53)), "to whoever gives the addresses");
    assert!(!f.crosses(&from(out, "oxv-out".into(), 443)), "it calls nobody outside");
    assert!(f.crosses(&Frame { state: "established", ..from(out, "oxv-out".into(), 50000) }));

    let call = |port, state| Frame { iif: tap("vm-3", "lan"), oif: lan.front_link(), mac: "52:54:00:00:00:03".into(), ip: "10.20.0.4".into(), to: None, body: Body::Ip("tcp", 40000, port), state, bridge: lan.bridge() };
    assert!(f.crosses(&call(80, "new")) && !f.crosses(&call(22, "new")) && f.crosses(&call(22, "established")));

    // Not one without a fixed address, nor a router, nor anybody outside.
    let arp = |ip: &str, mac: &str| (ip.to_string(), Body::Arp { mac: mac.into() });
    let says = |n: &Network, iif: String, oif: String, mac: &str, ip: &str| {
        let (ip, body) = arp(ip, mac);
        f.crosses(&Frame { bridge: n.bridge(), iif, oif, mac: mac.into(), ip, to: None, body, state: "new" })
    };
    assert!(says(out, tap("vm-5", "out"), tap("vm-1", "out"), "52:54:00:00:00:05", "10.30.0.9"));
    assert!(!says(out, tap("vm-5", "out"), tap("vm-1", "out"), "52:54:00:00:00:05", "10.30.0.50"));
    assert!(!says(lan, tap("vm-6", "lan"), tap("vm-1", "lan"), "52:54:00:00:00:06", "10.20.0.50"));
    assert!(says(out, "oxv-out".into(), tap("vm-1", "out"), "52:54:00:00:00:77", "10.30.0.9"));
    assert!(!says(out, "oxv-out".into(), tap("vm-1", "out"), "52:54:00:00:00:77", "10.30.0.50"));
    assert!(!says(out, "oxv-out".into(), tap("vm-1", "out"), &out.front().unwrap().to_string(), "10.30.0.9"));
}

#[test]
fn it_gets_a_free_address_and_a_name_and_no_machine_takes_it() {
    let dir = std::env::temp_dir().join(format!("oxfronts-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let e = Engine { host: Simulated::default(), dir: dir.clone(), node: "a".into() };
    let limits = Limits::default();
    let change = |f: &dyn Fn(&mut Value)| {
        let o = serde_json::to_value(e.overview(&limits).unwrap()).unwrap();
        let mut intent = o["intent"].clone();
        f(&mut intent);
        let c: Change = serde_json::from_value(json!({ "revision": o["revision"], "intent": intent })).unwrap();
        let a = e.change(&c, &limits, false, 60, &|_| Ok(()))?;
        a.pending.map_or(Ok(()), |p| e.confirm(&p.id))
    };
    change(&|i| i["networks"] = json!([{ "name": "lan", "kind": { "local": { "node": "a" } }, "cidrs": ["10.20.0.0/24"], "dhcp": { "names": true } }])).unwrap();
    let card = |vm: u32| json!({ "vm": vm, "name": format!("m{vm}"), "network": "lan", "mac": format!("52:54:00:00:00:{vm:02x}"), "running": true });
    let sync = |cards: Vec<Value>| e.sync(&serde_json::from_value(json!({ "vms": [1, 2], "cards": cards })).unwrap(), &limits).unwrap();
    sync(vec![card(1)]);
    change(&|i| {
        i["groups"] = json!([{ "name": "webs", "vms": ["vm-1", "vm-2"] }]);
        i["networks"][0]["fronts"] = json!([{ "name": "web", "port": 80, "to": "webs" }]);
    })
    .unwrap();
    sync(vec![card(1), card(2)]);
    let d = e.current().unwrap().unwrap().desired;
    let n = &d.networks[0];
    let (web, machines): (_, Vec<_>) = (n.fronts[0].address, d.ports.iter().map(|p| p.ips[0]).collect());
    assert!(n.cidrs[0].is_host(web) && !machines.contains(&web) && machines[0] != machines[1], "{web} {machines:?}");
    assert_eq!(n.names(&d).unwrap().1["web"], web);
    // One that is written by hand is refused with the reason, and the others go on.
    let mut taken = card(2);
    taken["ips"] = json!([web]);
    let r = serde_json::to_value(sync(vec![card(1), taken])).unwrap();
    assert!(r[1]["error"].as_str().unwrap().contains("address of the service web") && r[0]["error"].is_null(), "{r}");
    // Its group cannot go away under it.
    let e = change(&|i| i["groups"] = json!([])).unwrap_err().to_string();
    assert!(e.contains("a group that does not exist"), "{e}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn what_is_said_of_each_machine() {
    let d = desired();
    let t = |vm: &str, good, leaving, open| TargetReport { vm: vm.into(), at: "10.20.0.2:8080".parse().unwrap(), good, since: Some(7), error: None, open, total: 9, leaving };
    let r = ServiceReport { id: "lan/web".into(), problem: None, open: 3, total: 10, lost: 1, none: false, to: vec![t("vm-1", Some(true), false, 2), t("vm-9", None, true, 1)] };
    let s = serde_json::to_value(status(&d, "a", Ok(Report { services: vec![r], ..Default::default() }))).unwrap();
    let web = &s["fronts"][0];
    assert_eq!((web["name"].as_str(), web["called"].as_str(), web["open"].as_u64(), web["lost"].as_u64()), (Some("web"), Some("web.lan.internal"), Some(3), Some(1)));
    let said: Vec<_> = web["machines"].as_array().unwrap().iter().map(|m| (m["vm"].as_str().unwrap(), m["good"].as_bool(), m["problem"].as_str().map(|p| p.split(':').next().unwrap()), m["leaving"].as_bool().unwrap())).collect();
    assert_eq!(said, [
        ("vm-1", Some(true), None, false), ("vm-2", None, Some("It is off"), false),
        ("vm-6", None, Some("It may use any address in this network, so it is not known which one is its own"), false), ("vm-9", None, None, true),
    ]);
    assert_eq!(s["fronts"][1]["problem"], "It is not being shared yet");
    let s = status(&d, "a", Err("no answer".into()));
    assert_eq!((s.problem.as_deref(), s.fronts.len(), s.fronts[0].problem.as_deref()), (Some("no answer"), 3, None));
    assert!(status(&Desired::default(), "a", Err("no answer".into())).problem.is_none());
}

/// A node on disk, that can be read again as when the program starts.
struct Kept(std::path::PathBuf);

impl Kept {
    fn new(name: &str) -> (Self, Engine<Simulated>) {
        let dir = std::env::temp_dir().join(format!("oxkept-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let k = Self(dir);
        let e = k.engine();
        e.apply(&desired(), &Options::default(), &|_| Ok(())).unwrap();
        (k, e)
    }
    fn engine(&self) -> Engine<Simulated> {
        Engine { host: Simulated::default(), dir: self.0.clone(), node: "a".into() }
    }
    fn read(&self, file: &str) -> Value {
        serde_json::from_slice(&std::fs::read(self.0.join(file)).unwrap()).unwrap()
    }
    fn write(&self, file: &str, v: &Value) {
        std::fs::write(self.0.join(file), serde_json::to_vec_pretty(v).unwrap()).unwrap();
    }
    /// What a version without services does: it writes its file and knows nothing of the other.
    fn older(&self, f: impl FnOnce(&mut Value)) {
        let mut v = self.read("applied.json");
        f(&mut v["desired"]);
        self.write("applied.json", &v);
    }
}

impl Drop for Kept {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn now(e: &Engine<Simulated>) -> Desired {
    e.current().unwrap().unwrap().desired
}

fn why(d: &Desired) -> Vec<(String, String)> {
    d.broken.iter().map(|b| (format!("{}/{}", b.network, b.front["name"].as_str().unwrap()), b.why.clone())).collect()
}

fn change(e: &Engine<Simulated>, f: impl FnOnce(&mut Value)) -> oxhive_net::Result<()> {
    let limits = Limits::default();
    let o = serde_json::to_value(e.overview(&limits)?).unwrap();
    let mut intent = o["intent"].clone();
    f(&mut intent);
    let c: Change = serde_json::from_value(json!({ "revision": o["revision"], "intent": intent })).unwrap();
    e.change(&c, &limits, false, 60, &|_| Ok(()))?.pending.map_or(Ok(()), |p| e.confirm(&p.id))
}

/// Every field that the first published version reads. It refuses the whole file for any other, and
/// then the node has no networks: what is new goes in another file, as the services do.
#[test]
fn what_is_kept_can_be_read_by_the_version_of_before() {
    fn only(v: &Value, fields: &[&str], at: &str) {
        for k in v.as_object().unwrap().keys() {
            assert!(fields.contains(&k.as_str()), "{at}.{k} is not known to the versions of before: keep it in a file of its own");
        }
    }
    fn declared(d: &Value) {
        only(d, &["nodes", "bonds", "networks", "ports", "groups", "rules"], "desired");
        for (list, fields) in [
            ("nodes", &["name", "ip", "mtu"][..]), ("bonds", &["name", "node", "cards", "mode", "preferred", "mtu"]),
            ("networks", &["name", "kind", "cidrs", "mtu", "gateway", "ipv6", "dhcp", "door"]),
            ("ports", &["name", "vm", "network", "mac", "ips", "any_address", "dhcp_server", "plug", "moved"]),
            ("groups", &["name", "vms"]), ("rules", &["name", "from", "to", "services"]),
        ] {
            d[list].as_array().into_iter().flatten().for_each(|x| only(x, fields, list));
        }
    }
    let (k, e) = Kept::new("before");
    declared(&k.read("applied.json")["desired"]);
    assert_eq!(now(&e), desired(), "and nothing is missing");
    // Also what waits for a confirmation, with the services in what there was before.
    let o = Options { always_confirm: true, confirm_secs: 60, ..Options::default() };
    let mut next = desired();
    next.networks[1].fronts.clear();
    let id = e.apply(&next, &o, &|_| Ok(())).unwrap().pending.unwrap().id;
    let j = k.read("change.json");
    declared(&j["next"]["desired"]);
    let text = j["previous"].to_string();
    assert!(!text.contains("\"front\"") && text.contains("oxb-lan") && j["front_links"]["oxf-out"].is_object(), "{j}");
    assert!(e.revert().unwrap(), "{id}");
    assert_eq!(now(&e), desired());
    assert!(e.preview(&desired()).unwrap().steps.is_empty(), "its card is back too");
}

#[test]
fn what_stands_on_something_that_is_gone_says_so_and_stops_nothing_else() {
    let (k, e) = Kept::new("gone");
    k.older(|d| {
        d["networks"].as_array_mut().unwrap().remove(1);
        d["ports"].as_array_mut().unwrap().retain(|p| p["network"] == "lan");
        d["groups"].as_array_mut().unwrap().remove(1);
        d["ports"][0]["ips"] = json!(["10.20.0.50"]);
    });
    let e2 = k.engine();
    e2.restore().unwrap();
    let d = now(&e2);
    assert!(d.networks[0].fronts.is_empty() && d.ports.len() == 4);
    let said = why(&d);
    assert_eq!(said.iter().map(|s| s.0.as_str()).collect::<Vec<_>>(), ["lan/web", "lan/db", "out/web"]);
    assert!(said[0].1.contains("10.20.0.50 is taken") && said[1].1.contains("a group that does not exist") && said[2].1.contains("does not exist any more"), "{said:?}");
    // It does not come back by itself, even if there is something with that name again.
    change(&e, |i| i["groups"].as_array_mut().unwrap().push(json!({ "name": "dbs", "vms": ["vm-1"] }))).unwrap();
    assert_eq!(why(&now(&e)), said);
    // Whoever looks at it repairs one, deletes another, and declares none.
    let mut db = d.broken[1].front.clone();
    db["port"] = 5433.into();
    change(&e, |i| {
        i["broken"].as_array_mut().unwrap().drain(1..);
        i["networks"][0]["fronts"] = json!([db]);
    })
    .unwrap();
    let d = now(&e);
    assert_eq!((d.networks[0].fronts[0].port, d.broken.len(), d.broken[0].network.as_str()), (5433, 1, "lan"));
    let bad = change(&e, |i| i["broken"][0]["why"] = "x".into()).unwrap_err().to_string();
    assert!(bad.contains("repaired or deleted"), "{bad}");
    // Nor does a declaration made by hand take them out without saying so.
    e.apply(&Desired { broken: vec![], ..d.clone() }, &Options::default(), &|_| Ok(())).unwrap();
    assert_eq!(now(&e), d);
}

#[test]
fn an_older_version_that_touches_nothing_of_it_leaves_all_of_it() {
    let (k, e) = Kept::new("back");
    k.older(|d| d["rules"] = json!([{ "name": "ping", "from": { "group": "dbs" }, "to": "webs", "services": ["icmp"] }]));
    let d = now(&e);
    assert_eq!((d.networks, d.broken.len(), d.rules.len()), (desired().networks, 0, 1));
    // Nor does a limit of a card that is not there.
    let mut applied = k.read("applied.json");
    applied["limits"] = json!({ "oxt000000000001": 100 });
    k.write("applied.json", &applied);
    assert_eq!((now(&e).networks, now(&e).broken.len()), (desired().networks, 0));
    // One of a version of after waits, and comes back by itself.
    let mut parts = k.read("fronts.json");
    let good = parts.clone();
    parts["now"]["fronts"][0]["front"]["colour"] = "red".into();
    k.write("fronts.json", &parts);
    let d = now(&e);
    assert!(d.broken.len() == 1 && d.broken[0].newer && d.broken[0].why.contains("colour") && d.networks[0].fronts.len() == 1, "{:?}", d.broken);
    change(&e, |i| i["rules"] = json!([])).unwrap();
    let mut kept = k.read("fronts.json");
    let row = kept["now"]["fronts"].as_array_mut().unwrap().iter_mut().find(|r| r["newer"] == true).unwrap();
    assert_eq!(row["front"]["colour"], "red");
    row["front"].as_object_mut().unwrap().remove("colour");
    k.write("fronts.json", &kept);
    assert!(now(&e).broken.is_empty() && now(&e).networks[0].fronts.len() == 2);
    // And a file that is damaged takes away the services, and neither the networks nor what it had.
    std::fs::write(k.0.join("fronts.json"), &good.to_string()[..40]).unwrap();
    let d = now(&e);
    assert!(d.networks.len() == 2 && d.networks.iter().all(|n| n.fronts.is_empty()) && d.broken[0].why.contains("cannot be read"));
    change(&e, |i| i["rules"] = json!([])).unwrap();
    assert!(std::fs::read_dir(&k.0).unwrap().flatten().any(|f| f.file_name().to_string_lossy().starts_with("fronts.json.damaged-")));
    assert_eq!(now(&e).broken.len(), 1);
    change(&e, |i| i["broken"] = json!([])).unwrap();
    assert!(!k.0.join("fronts.json").exists(), "without services there is no file");
}

/// The limits are inside `applied.json`, beside what the versions of before know, and the services know their file by its sum.
#[test]
fn a_limit_and_the_services_are_kept_together() {
    let (k, e) = Kept::new("limits");
    let services = k.read("fronts.json")["now"]["fronts"].clone();
    let mut d = desired();
    let limit = |d: &mut Desired, l| {
        d.ports[0].limit = l;
        e.apply(d, &Options::default(), &|_| Ok(())).unwrap();
        assert_eq!(now(&k.engine()), *d);
        let applied = k.read("applied.json");
        assert!(applied["desired"]["ports"].as_array().unwrap().iter().all(|p| p.get("limit").is_none()), "{applied}");
        assert_eq!(applied["limits"], json!({ (d.ports[0].tap()): l }));
        assert_eq!(k.read("fronts.json")["now"]["fronts"], services);
    };
    limit(&mut d, Some(100));
    let old = std::fs::read(k.0.join("applied.json")).unwrap();
    // Only the limit changes, and a cut between the two files leaves both as they were.
    let before = d.clone();
    limit(&mut d, Some(50));
    let new = std::fs::read(k.0.join("applied.json")).unwrap();
    std::fs::write(k.0.join("applied.json"), old).unwrap();
    assert_eq!(now(&e), before);
    std::fs::write(k.0.join("applied.json"), new).unwrap();
    assert_eq!(now(&e), d);
    // A version that knows of neither writes its file: the limit is lost, and the services are not.
    let mut applied = k.read("applied.json");
    applied.as_object_mut().unwrap().remove("limits").unwrap();
    applied["desired"]["rules"] = json!([{ "name": "ping", "from": { "group": "dbs" }, "to": "webs", "services": ["icmp"] }]);
    k.write("applied.json", &applied);
    let back = now(&k.engine());
    assert_eq!((back.ports[0].limit, &back.networks, back.broken.len(), back.rules.len()), (None, &d.networks, 0, 1));
    // And it is chosen again, with what that one changed.
    d = back;
    limit(&mut d, Some(50));
}

/// The two files are one change: with the power gone between them, it is the one of before, whole.
#[test]
fn a_cut_between_the_two_files_leaves_one_whole_change() {
    let (k, e) = Kept::new("cut");
    let old = std::fs::read(k.0.join("applied.json")).unwrap();
    change(&e, |i| {
        i["networks"].as_array_mut().unwrap()[0]["fronts"].as_array_mut().unwrap().remove(1);
        i["groups"].as_array_mut().unwrap().remove(1);
    })
    .unwrap();
    let after = now(&e);
    assert_eq!((after.networks[0].fronts.len(), after.groups.len(), after.broken.len()), (1, 1, 0));
    let new = std::fs::read(k.0.join("applied.json")).unwrap();
    std::fs::write(k.0.join("applied.json"), old).unwrap();
    assert_eq!(now(&e), desired());
    std::fs::write(k.0.join("applied.json"), new).unwrap();
    assert_eq!(now(&e), after);
}
