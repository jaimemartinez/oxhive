//! "Why does this not arrive?", on a simulated node where one thing at a time is broken.

use oxhive_net::Desired;
use oxhive_net::engine::{Engine, Options};
use oxhive_net::explain::Query;
use oxhive_net::follow::{Followed, State, What};
use oxhive_net::host::{Env, Simulated};
use oxhive_net::manage::Limits;
use oxhive_net::plan::NodeState;
use oxhive_net::service::note;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

struct Node(Engine<Simulated>, PathBuf);

impl Drop for Node {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.1);
    }
}

fn mac(vm: u8) -> String {
    format!("52:54:00:00:00:{vm:02x}")
}

/// `web` and `db` on a network of the node; `web`, `loose` and `out` on one of a cable.
fn declared() -> Value {
    let port = |vm: &str, network: &str, n: u8, ips: &[&str]| json!({ "vm": vm, "network": network, "mac": mac(n), "ips": ips, "plug": { "node": "a", "owner": 990 } });
    let mut slow = port("db", "lan", 2, &["10.0.0.2"]);
    slow["limit"] = json!(50);
    json!({
        "nodes": [{ "name": "a", "ip": "0.0.0.0" }],
        "networks": [
            { "name": "lan", "kind": { "local": { "node": "a" } }, "cidrs": ["10.0.0.0/24"] },
            { "name": "cable", "kind": { "vlan": { "vlan": 7, "interfaces": { "a": "eno2" } } }, "cidrs": ["198.51.100.0/24"], "gateway": "198.51.100.1" },
        ],
        "ports": [port("web", "lan", 1, &["10.0.0.1"]), slow, port("web", "cable", 3, &["198.51.100.3"]), port("loose", "cable", 4, &[]), port("alone", "lan", 5, &["10.0.0.5"])],
        "groups": [{ "name": "front", "vms": ["web"] }, { "name": "back", "vms": ["db"] }],
        "rules": [{ "name": "data", "from": { "group": "front" }, "to": "back", "services": ["tcp/5432"] }, { "name": "world", "from": { "cidr": "0.0.0.0/0" }, "to": "front", "services": ["tcp/443"] }],
    })
}

impl Node {
    fn new(d: Value) -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!("oxhive-follow-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(&dir).unwrap();
        let e = Engine { host: Simulated::default(), dir: dir.clone(), node: "a".into() };
        let d = Desired::from_json(&d.to_string()).unwrap();
        e.apply(&d, &Options { accept_risk: true, always_confirm: false, confirm_secs: 60 }, &|_| Ok(())).unwrap();
        if e.pending().unwrap().is_some() {
            e.confirm(&e.pending().unwrap().unwrap().id).unwrap();
        }
        let n = Node(e, dir);
        n.now(|s, env| env.in_use = s.links.keys().cloned().collect());
        n
    }
    fn now(&self, f: impl FnOnce(&mut NodeState, &mut Env)) {
        let mut s = self.0.host.0.lock().unwrap();
        let (state, env) = &mut *s;
        f(state, env);
    }
    fn ask(&self, from: &str, to: &str, service: &str) -> Followed {
        self.0.follow(&Query { from: from.into(), to: to.into(), service: service.parse().unwrap() }, &Limits { owner: 990, ..Limits::default() }).unwrap()
    }
    /// How the first way ends.
    fn end(&self, from: &str, to: &str, service: &str) -> (State, What, String) {
        let f = self.ask(from, to, service);
        let s = f.ways[0].steps.iter().find(|s| s.state == f.state).unwrap();
        (f.state, s.what, s.detail.clone())
    }
}

fn tap(vm: &str, network: &str) -> String {
    Desired::from_json(&declared().to_string()).unwrap().ports.iter().find(|p| p.vm == vm && p.network == network).unwrap().tap()
}

#[test]
fn what_passes_says_what_is_left_and_not_that_it_works() {
    let n = Node::new(declared());
    let f = n.ask("web", "db", "tcp/5432");
    let steps: Vec<_> = f.ways[0].steps.iter().map(|s| (s.what, s.state)).collect();
    assert_eq!(steps, [What::Card, What::Network, What::Card, What::Address, What::Leaving, What::Arriving, What::Limit].map(|w| (w, State::Passes)), "{f:?}");
    assert_eq!(f.ways[0].steps[5].rule.as_deref(), Some("data"));
    assert!(f.ways[0].steps[6].detail.contains("50 Mbit"));
    assert!(f.summary.contains("lets it through") && f.summary.contains("system of the other machine") && !f.summary.contains("works"), "{}", f.summary);
    assert_eq!(n.ask("web", "10.0.0.2", "tcp/5432").state, State::Passes);
    assert!(n.ask("web", "203.0.113.9", "tcp/443").summary.contains("lets it out"));
}

#[test]
fn the_first_step_that_stops_it_is_the_last_one_told() {
    let n = Node::new(declared());
    let (state, what, why) = n.end("web", "db", "tcp/22");
    assert!(state == State::Stops && what == What::Arriving && why.contains("No rule allows it"), "{why}");
    // Off: neither the rules nor the limit matter.
    n.now(|_, env| assert!(env.in_use.remove(&tap("db", "lan"))));
    let f = n.ask("web", "db", "tcp/22");
    let last = f.ways[0].steps.last().unwrap();
    assert_eq!(f.ways[0].look.as_ref().and_then(|l| l.to_card.clone()), None);
    assert!(last.what == What::Card && last.vm.as_deref() == Some("db") && last.detail.contains("is off"), "{f:?}");
    n.now(|s, _| drop(s.links.remove(&tap("db", "lan"))));
    assert!(n.end("web", "db", "tcp/22").2.contains("not connected"));
    n.now(|s, _| drop(s.links.remove("oxb-lan")));
    assert_eq!(n.end("web", "db", "tcp/5432").1, What::Network);
    // They share nothing.
    let (state, what, why) = n.end("loose", "db", "tcp/22");
    assert!(state == State::Stops && what == What::Network && why.contains("share no network"), "{why}");
}

#[test]
fn from_outside_and_to_outside() {
    let n = Node::new(declared());
    let f = n.ask("203.0.113.9", "web", "tcp/443");
    // By the network of the node it does not get in, and by the cable it does.
    assert_eq!((f.state, f.ways[0].network.as_deref(), f.ways[1].state), (State::Passes, Some("cable"), State::Stops), "{f:?}");
    assert_eq!(f.ways[0].steps.iter().find(|s| s.what == What::Arriving).unwrap().rule.as_deref(), Some("world"));
    let look = f.ways[0].look.as_ref().unwrap();
    assert_eq!((&look.from_card, &look.to_card, look.from), (&None, &Some(tap("web", "cable")), Some([203, 0, 113, 9].into())));
    // Only an address of the network says that no other card is used.
    let own = |to| n.ask("web", to, "tcp/443").ways.iter().map(|w| w.own).collect::<Vec<_>>();
    assert_eq!((own("10.0.0.2"), own("10.0.0.77"), own("db"), own("203.0.113.9")), (vec![true], vec![true], vec![true], vec![false; 2]));
    assert!(n.end("alone", "203.0.113.9", "tcp/443").2.contains("not connected to anything outside"));
    n.now(|_, env| env.ifaces.get_mut("eno2").unwrap().carrier = false);
    let (state, what, why) = n.end("203.0.113.9", "web", "tcp/443");
    assert!(state == State::Stops && (what == What::Network) && !why.is_empty(), "{why}");
    assert!(n.end("loose", "203.0.113.9", "tcp/443").2.contains("look at its cable"));
}

#[test]
fn what_is_not_known_is_said() {
    let n = Node::new(declared());
    let (state, what, why) = n.end("web", "loose", "tcp/443");
    assert!(state == State::Stops && what == What::Arriving, "{why}");
    let (state, what, why) = n.end("web", "10.0.0.77", "tcp/443");
    assert!(state == State::Unknown && what == What::Address && why.contains("No machine has 10.0.0.77"), "{why}");
    let (state, what, why) = n.end("2001:db8::1", "web", "tcp/443");
    assert!(state == State::Stops && what == What::Address && why.contains("has no IPv6"), "{why}");
    // What is loaded is not what was decided: not even what would stop it is believed.
    n.now(|s, _| s.filter = None);
    let (state, _, why) = n.end("web", "db", "tcp/22");
    assert!(state == State::Unknown && (why.contains("not the ones that were decided") || why.contains("not as it was decided")), "{why}");
    assert!(n.ask("web", "db", "tcp/5432").summary.contains("does not know everything"));
}

#[test]
fn a_machine_that_is_the_router_decides_what_leaves() {
    let mut d = declared();
    d["networks"][0]["gateway"] = json!("10.0.0.5");
    d["ports"][4]["any_address"] = json!(true);
    let n = Node::new(d);
    let (state, what, why) = n.end("web", "203.0.113.9", "tcp/443");
    // By the cable it leaves; only by the other one it goes through the machine.
    assert_eq!((state, what), (State::Passes, What::Card), "{why}");
    let f = n.ask("db", "203.0.113.9", "tcp/443");
    let last = f.ways[0].steps.last().unwrap();
    assert!(f.state == State::Unknown && last.vm.as_deref() == Some("alone") && last.detail.contains("its router"), "{f:?}");
}

#[test]
fn between_nodes_it_depends_on_whether_they_hear_each_other() {
    let key = |i: u8| oxhive_net::model::Key([i + 60; 32]);
    let d = json!({
        "nodes": [{ "name": "a", "ip": "0.0.0.0" }],
        "networks": [{ "name": "red", "cidrs": ["10.9.0.0/24"], "kind": { "shared": { "node": "a", "key": key(0), "port": 14790, "id": format!("{:032x}", 7), "vni": 7,
            "peers": [{ "name": "b", "key": key(1), "endpoint": "192.0.2.2:14790", "cards": [{ "mac": mac(2), "ips": ["10.9.0.2"] }] }],
            "groups": [{ "name": "db", "macs": [mac(2)] }, { "name": "web", "macs": [mac(1)] }],
            "rules": [{ "name": "data", "from": { "group": "web" }, "to": "db", "services": ["tcp/5432"] }] } } }],
        "ports": [{ "vm": "web", "network": "red", "mac": mac(1), "ips": ["10.9.0.1"], "plug": { "node": "a", "owner": 990 } }],
    });
    let n = Node::new(d);
    let nodes = |service| { let f = n.ask("web", "10.9.0.2", service); (f.state, f.ways[0].steps.iter().find(|s| s.what == What::Nodes).cloned().unwrap()) };
    assert!(nodes("tcp/5432").1.detail.contains("not been heard yet"));
    note(key(0), key(1), false, false);
    // Its module may be stopped with everything passing.
    let (state, step) = nodes("tcp/5432");
    assert!((state, step.state) == (State::Unknown, State::Unknown) && step.detail.contains("do not hear each other"), "{step:?}");
    note(key(0), key(1), true, false);
    assert!(nodes("tcp/5432").1.detail.contains("large ones do not"));
    note(key(0), key(1), true, true);
    let (state, step) = nodes("tcp/5432");
    // The card of the other one is known by its node.
    assert_eq!((state, step.state), (State::Unknown, State::Passes));
    let f = n.ask("web", "10.9.0.2", "tcp/22");
    assert_eq!(f.state, State::Stops, "{f:?}");
}

#[test]
fn an_address_of_ipv6_is_followed_too() {
    let mut d = declared();
    d["networks"][0]["ipv6"] = json!({ "cidr": "2001:db8:1::/64" });
    let n = Node::new(d.clone());
    let db = "2001:db8:1:0:5054:ff:fe00:2";
    let f = n.ask("web", db, "tcp/5432");
    assert!(f.state == State::Passes && f.ways[0].steps.iter().any(|s| s.rule.as_deref() == Some("data")), "{f:?}");
    // A real packet is only looked for by its address of IPv4.
    assert!(f.ways.iter().all(|w| w.look.is_none()));
    let (state, what, why) = n.end("web", db, "tcp/22");
    assert!(state == State::Stops && what == What::Arriving && why.contains("No rule allows it"), "{why}");
    let (state, what, why) = n.end("2001:db8:1:0:5054:ff:fe00:1", "db", "tcp/5432");
    assert!(state == State::Unknown && what == What::Address && why.contains("is usually 2001:db8:1:0:5054:ff:fe00:2"), "{why}");
    let (state, what, why) = n.end("web", "2001:db8:1::77", "tcp/5432");
    assert!(state == State::Unknown && what == What::Address && why.contains("ask by the name"), "{why}");
    let q = Query { from: "10.0.0.1".into(), to: db.into(), service: "tcp/5432".parse().unwrap() };
    assert!(n.0.follow(&q, &Limits { owner: 990, ..Limits::default() }).unwrap_err().to_string().contains("nothing goes from one to the other"));
}

/// Where it goes outside is looked at by the rules for what leaves.
#[test]
fn what_leaves_for_outside_is_followed_with_its_address() {
    let mut d = declared();
    d["exits"] = json!([{ "name": "office", "from": "front", "to": { "cidr": "192.0.2.0/24" }, "services": ["tcp/443"] }]);
    let n = Node::new(d);
    assert_eq!(n.ask("web", "192.0.2.9", "tcp/443").state, State::Passes);
    let f = n.ask("web", "203.0.113.9", "tcp/443");
    assert!(f.state == State::Stops && f.ways.iter().any(|w| w.steps.last().unwrap().what == What::Leaving), "{f:?}");
}
