//! What the VM manager can and cannot do, on a simulated node.

use oxhive_net::engine::Engine;
use oxhive_net::host::{Env, Host, Simulated};
use oxhive_net::manage::{Answers, Change, Intent, Limits, Machines, Plugged};
use oxhive_net::model::*;
use oxhive_net::plan::{LinkKind, NodeState, Step};
use oxhive_net::{Error, Result};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

#[derive(Clone, Default)]
struct Shared(Arc<Simulated>);

impl Host for Shared {
    fn read(&self, mine: &BTreeSet<String>) -> Result<(NodeState, Env)> {
        self.0.read(mine)
    }
    fn run(&self, steps: &[Step]) -> Result<()> {
        self.0.run(steps)
    }
    fn facts(&self, names: &BTreeSet<String>) -> std::collections::BTreeMap<String, oxhive_net::cards::Facts> {
        self.0.facts(names)
    }
}

struct Lab {
    dir: PathBuf,
    host: Shared,
    limits: Limits,
}

impl Drop for Lab {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn vlan(id: Option<u16>, interface: &str) -> Value {
    json!({ "vlan": { "vlan": id, "interfaces": { "a": interface } } })
}

impl Lab {
    fn new() -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!("oxhive-manage-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(&dir).unwrap();
        Self { dir, host: Shared::default(), limits: Limits { owner: 990, uplinks: None, ..Limits::default() } }
    }

    /// As after a restart: nothing is kept in memory.
    fn engine(&self) -> Engine<Shared> {
        Engine { host: self.host.clone(), dir: self.dir.clone(), node: "a".into() }
    }

    fn state<T>(&self, f: impl FnOnce(&mut NodeState, &mut Env) -> T) -> T {
        let mut s = self.host.0.0.lock().unwrap();
        let (state, env) = &mut *s;
        f(state, env)
    }

    fn taps(&self) -> Vec<String> {
        self.state(|s, _| s.links.iter().filter(|(_, l)| matches!(l.kind, LinkKind::Tap { .. })).map(|(n, _)| n.clone()).collect())
    }

    fn edit(&self, f: impl FnOnce(&mut Intent)) -> Change {
        let o = self.engine().overview(&self.limits).unwrap();
        let mut c = Change { revision: o.revision, intent: o.intent };
        f(&mut c.intent);
        c
    }

    fn apply(&self, c: &Change, risk: bool) -> Result<oxhive_net::engine::Applied> {
        self.engine().change(c, &self.limits, risk, 60, &|_| Ok(()))
    }

    fn done(&self, c: &Change) {
        if let Some(p) = self.apply(c, false).unwrap().pending {
            self.engine().confirm(&p.id).unwrap();
        }
    }

    /// With the networks `lan` and `dmz`.
    fn with_networks() -> Self {
        let lab = Self::new();
        lab.done(&lab.edit(|i| {
            i.networks.push(network("lan", json!({ "local": { "node": "a" } }), "10.1.0.0/24"));
            i.networks.push(network("dmz", vlan(Some(20), "eno2"), "10.2.0.0/24"));
        }));
        lab
    }

    fn sync(&self, vms: &[u32], cards: Value) -> Result<Vec<Plugged>> {
        let m: Machines = serde_json::from_value(json!({ "vms": vms, "cards": cards })).unwrap();
        self.engine().sync(&m, &self.limits)
    }
}

fn network(name: &str, kind: Value, cidr: &str) -> Network {
    serde_json::from_value(json!({ "name": name, "kind": kind, "cidrs": [cidr] })).unwrap()
}

fn card(vm: u32, network: &str, running: bool) -> Value {
    json!({ "vm": vm, "network": network, "mac": format!("52:54:00:00:00:{:02x}", vm % 256), "running": running })
}

#[test]
fn ports_follow_the_machines_and_survive_restarts() {
    let lab = Lab::with_networks();
    let out = lab.sync(&[100, 101], json!([card(100, "lan", true), card(101, "dmz", false)])).unwrap();
    let tap = out[0].tap.clone().unwrap();
    assert_eq!((out[0].mtu, &out[1].tap, &out[1].error), (1500, &None, &None));
    assert_eq!(lab.taps(), [tap.as_str()]);
    lab.state(|s, _| {
        let l = &s.links[&tap];
        assert_eq!((&l.kind, l.master.as_deref(), l.up), (&LinkKind::Tap { owner: 990 }, Some("oxb-lan"), true));
    });

    // Another process, before and after hearing from the VM manager: nothing is touched.
    let before = lab.state(|s, _| s.clone());
    assert!(!lab.engine().restore().unwrap().unwrap().changed);
    lab.sync(&[100, 101], json!([card(100, "lan", true), card(101, "dmz", false)])).unwrap();
    assert_eq!(lab.state(|s, _| s.clone()), before);

    // While a program has it open it stays, even if the VM manager forgot about the machine.
    lab.state(|_, env| env.in_use.insert(tap.clone()));
    for cards in [json!([]), json!([card(100, "lan", false)]), json!([card(100, "dmz", false)])] {
        lab.sync(&[], cards).unwrap();
        assert_eq!(lab.taps(), [tap.as_str()]);
        assert!(lab.engine().overview(&lab.limits).unwrap().ports.iter().any(|p| p.in_use && p.network == "lan"));
    }
    lab.state(|_, env| env.in_use.clear());
    lab.sync(&[], json!([])).unwrap();
    assert!(lab.taps().is_empty());
    assert!(lab.engine().overview(&lab.limits).unwrap().ports.is_empty());
}

#[test]
fn a_card_with_a_limit_has_it_both_ways() {
    let lab = Lab::with_networks();
    let with = |limit: Value| { let mut c = card(100, "lan", true); c["limit"] = limit; json!([c, card(101, "lan", true)]) };
    let filter = || lab.state(|s, _| s.filter.clone());
    let out = lab.sync(&[100, 101], with(json!(10))).unwrap();
    let (tap, limited) = (out[0].tap.clone().unwrap(), filter());
    let d = lab.engine().current().unwrap().unwrap().desired;
    let text = oxhive_net::compile(&d, "a").unwrap().rules.render();
    let line = "limit rate over 1250000 bytes/second burst 65536 bytes counter drop";
    for way in ["in", "out", "to"] {
        assert!(text.contains(&format!("chain {way}_{tap} {{\n\t\t{line}")), "{way}: {text}");
    }
    assert_eq!(text.matches(line).count(), 3, "the other one has none: {text}");
    lab.sync(&[100, 101], with(Value::Null)).unwrap();
    assert_ne!(filter(), limited, "it is taken off");
    assert!(!serde_json::to_string(&lab.engine().current().unwrap().unwrap().desired).unwrap().contains("limit"), "an earlier version reads what has none");
    let out = lab.sync(&[100, 101], with(json!(0))).unwrap();
    assert!(out[0].error.as_ref().unwrap().contains("goes from 1") && out[1].error.is_none());
}

#[test]
fn a_container_gets_a_cable_with_the_same_filter() {
    let lab = Lab::with_networks();
    let mut c = card(1_000_001, "lan", true);
    c["cable"] = true.into();
    let out = lab.sync(&[100, 1_000_001], json!([card(100, "lan", true), c])).unwrap();
    let name = out[1].tap.clone().unwrap();
    lab.state(|s, _| {
        assert_eq!((&s.links[&name].kind, s.links[&name].master.as_deref()), (&LinkKind::Cable, Some("oxb-lan")));
        let filter = &s.filter.as_ref().unwrap().text;
        assert!(filter.contains(&format!("in_{name}")) && filter.contains(&format!("out_{name}")));
    });
    // It goes away with its container, and comes back the next time that it starts.
    lab.state(|s, _| s.links.remove(&name));
    lab.sync(&[100, 1_000_001], json!([card(100, "lan", true), c])).unwrap();
    assert!(lab.state(|s, _| s.links.contains_key(&name)));
    c["running"] = false.into();
    lab.sync(&[100, 1_000_001], json!([card(100, "lan", true), c])).unwrap();
    assert!(!lab.state(|s, _| s.links.contains_key(&name)));
}

/// Nobody asks for them from inside a container, so it is told the same that a machine is given.
#[test]
fn a_container_is_told_what_the_network_gives() {
    let lab = Lab::with_networks();
    let cards = |ips: Value, name: &str| {
        let mut c = card(1_000_001, "lan", true);
        (c["cable"], c["ips"], c["name"]) = (true.into(), ips, name.into());
        let mut m = card(100, "lan", true);
        m["name"] = "web".into();
        json!([m, c])
    };
    let given = |c: Value| { lab.sync(&[100, 1_000_001], c).unwrap().remove(1).given.unwrap() };
    // Nobody gives them here.
    let g = given(cards(json!([]), "shop"));
    assert_eq!((g.address, g.prefix, g.address6, g.zone), (None, 24, None, None));
    let g = given(cards(json!(["10.1.0.7"]), "shop"));
    assert_eq!((g.address.unwrap().to_string(), g.dns.len()), ("10.1.0.7".into(), 0));
    lab.done(&lab.edit(|i| {
        i.networks[0].dhcp = Some(Dhcp { names: true, dns: vec!["192.0.2.53".parse().unwrap()] });
        i.networks[0].gateway = Some("10.1.0.1".parse().unwrap());
        i.networks[0].ipv6 = Some(Six { cidr: "2001:db8:1::/64".parse().unwrap(), router: Some("fe80::1".parse().unwrap()) });
    }));
    let g = given(cards(json!([]), "shop"));
    let a = g.address.unwrap();
    assert!("10.1.0.0/24".parse::<Cidr>().unwrap().is_host(a) && g.router == Some("10.1.0.1".parse().unwrap()));
    // The node answers about names, and asks the others itself.
    assert!(g.dns.len() == 1 && g.dns[0] != "192.0.2.53".parse::<std::net::Ipv4Addr>().unwrap(), "{g:?}");
    assert_eq!((g.zone.as_deref(), g.name.as_deref()), (Some("lan.internal"), Some("shop.lan.internal")));
    assert_eq!((g.address6.unwrap().to_string(), g.router6.unwrap().to_string()), ("2001:db8:1:0:5054:ff:fe00:41".into(), "fe80::1".into()));
    // It is always the same, and with a repeated name it has none.
    let g = given(cards(json!([]), "web"));
    assert_eq!((g.address, g.name), (Some(a), None));
}

/// The first start of a machine asks for an address only where somebody answers.
#[test]
fn a_machine_is_told_who_answers_it() {
    let lab = Lab::with_networks();
    let given = |cards: Value| lab.sync(&[100, 101], cards).unwrap().remove(0).given.unwrap();
    assert_eq!(given(json!([card(100, "lan", true)])).asked, Answers::Never);
    let mut router = card(101, "lan", false);
    router["dhcp_server"] = true.into();
    assert_eq!(given(json!([card(100, "lan", true), router])).asked, Answers::Perhaps);
    assert!(lab.sync(&[100], json!([card(100, "lan", false)])).unwrap()[0].given.is_none(), "it is not about to start");
    lab.done(&lab.edit(|i| i.networks[0].dhcp = Some(Dhcp::default())));
    let g = given(json!([card(100, "lan", true)]));
    assert!(g.asked == Answers::Always && g.address.is_some() && g.router.is_none(), "{g:?}");
    // Any address: nobody gives it one.
    let mut free = card(100, "lan", true);
    free["any_address"] = true.into();
    assert_eq!(given(json!([free])).asked, Answers::Never);
}

#[test]
fn a_bad_card_does_not_spoil_the_others() {
    let lab = Lab::with_networks();
    let mut same_mac = card(102, "lan", false);
    same_mac["mac"] = card(100, "lan", true)["mac"].clone();
    let mut outside = card(103, "lan", true);
    outside["ips"] = json!(["10.9.0.1"]);
    let out = lab.sync(&[100, 101, 102, 103], json!([card(100, "lan", true), card(101, "gone", true), same_mac, outside])).unwrap();
    let errors: Vec<_> = out.iter().map(|p| p.error.clone().unwrap_or_default()).collect();
    assert!(out[0].tap.is_some() && errors[0].is_empty());
    assert!(errors[1].contains("does not exist") && errors[2].contains("Duplicate MAC") && errors[3].contains("outside"), "{errors:?}");
    assert_eq!(lab.taps().len(), 1);

    // Nor does an uplink that broke later, which only stops its own network.
    lab.state(|s, env| {
        env.ifaces.remove("eno2");
        s.links.retain(|n, _| n == "oxb-lan");
    });
    let out = lab.sync(&[100, 101], json!([card(100, "lan", true), card(101, "dmz", true)])).unwrap();
    assert!(out[0].tap.is_some() && out[1].error.as_ref().unwrap().contains("not working on this node"), "{out:?}");
    let o = lab.engine().overview(&lab.limits).unwrap();
    let of = |n: &str| o.networks.iter().find(|h| h.name == n).unwrap().problems.join("; ");
    assert!(of("lan").is_empty() && of("dmz").contains("no interface eno2") && of("dmz").contains("Create the switch oxb-dmz"), "{o:?}");
}

#[test]
fn an_address_in_use_is_not_taken_by_another_that_is_given_it() {
    // Told by its open interface, and also before its program has opened it.
    for open in [true, false] {
        let lab = Lab::with_networks();
        let at = |vm: u32, ip: &str, running| {
            let mut c = card(vm, "lan", running);
            c["ips"] = json!([ip]);
            c
        };
        let sync = |cards: Value| lab.sync(&[1, 2], cards).unwrap();
        let ips = || {
            let all = lab.engine().current().unwrap().unwrap().desired.ports;
            all.iter().map(|p| (p.vm.clone(), p.ips[0].to_string())).collect::<std::collections::BTreeMap<_, _>>()
        };
        let are = |l: &[(&str, &str)]| l.iter().map(|(v, i)| (v.to_string(), i.to_string())).collect::<std::collections::BTreeMap<_, _>>();
        let refused = |p: &Plugged| p.tap.is_none() && p.error.as_ref().is_some_and(|e| e.contains("Duplicate IP: 10.1.0.20") && e.contains("is running has that address"));

        // One that is off has it written, and it is the first of the list: the one that starts gets it.
        let out = sync(json!([at(1, "10.1.0.20", false), at(2, "10.1.0.20", true)]));
        assert_eq!((out[0].vm, out[1].vm), (1, 2), "in the order of the question");
        assert!(out[0].error.as_ref().unwrap().contains("Duplicate IP: 10.1.0.20") && out[1].tap.is_some(), "{out:?}");
        let tap = out[1].tap.clone().unwrap();
        if open {
            lab.state(|_, env| env.in_use.insert(tap.clone()));
        }
        // It starts later, and is refused with the reason. The other one goes on as it was.
        let before = lab.state(|s, _| s.links[&tap].clone());
        let out = sync(json!([at(1, "10.1.0.20", true), at(2, "10.1.0.20", true)]));
        assert!(refused(&out[0]) && out[1].error.is_none() && out[1].tap.as_ref() == Some(&tap), "{out:?}");
        assert_eq!((ips(), lab.state(|s, _| s.links[&tap].clone())), (are(&[("vm-2", "10.1.0.20")]), before));

        // With another address both run, and one that changes to the address of the other keeps what it had.
        let out = sync(json!([at(1, "10.1.0.10", true), at(2, "10.1.0.20", true)]));
        let first = out[0].tap.clone().unwrap();
        lab.state(|_, env| env.in_use.extend([first.clone(), tap.clone()]));
        let out = sync(json!([at(1, "10.1.0.20", true), at(2, "10.1.0.20", true)]));
        assert!(refused(&out[0]) && out[1].error.is_none(), "{out:?}");
        assert_eq!(ips(), are(&[("vm-1", "10.1.0.10"), ("vm-2", "10.1.0.20")]));
        // One that is free is given, also while it runs.
        sync(json!([at(1, "10.1.0.30", true), at(2, "10.1.0.20", true)]));
        assert_eq!(ips(), are(&[("vm-1", "10.1.0.30"), ("vm-2", "10.1.0.20")]));
    }
}

#[test]
fn permissions_are_not_inherited_by_number_and_manual_ports_are_left_alone() {
    let lab = Lab::with_networks();
    lab.sync(&[100, 101], json!([card(100, "lan", true)])).unwrap();
    let e = lab.engine();
    let mut d = e.current().unwrap().unwrap().desired;
    let by_hand = Port { vm: "router".into(), mac: Mac([2, 0, 0, 0, 0, 1]), plug: None, ..d.ports[0].clone() };
    d.ports.push(by_hand.clone());
    d.groups.push(Group { name: "web".into(), vms: ["vm-100", "vm-101", "router"].map(String::from).into() });
    e.apply(&d, &Default::default(), &|_| Ok(())).unwrap();

    lab.sync(&[101], json!([])).unwrap();
    let d = lab.engine().current().unwrap().unwrap().desired;
    assert_eq!(d.ports, [by_hand]);
    assert_eq!(d.groups[0].vms, ["vm-101", "router"].map(String::from).into());
}

#[test]
fn a_machine_that_comes_is_in_the_groups_with_the_name_of_those_it_had() {
    let lab = Lab::with_networks();
    let e = lab.engine();
    let mut d = e.current().unwrap().unwrap().desired;
    let group = |name: &str, vms: &[&str]| Group { name: name.into(), vms: vms.iter().map(|v| v.to_string()).collect() };
    d.groups = vec![group("web", &["vm-101"]), group("db", &["vm-100"])];
    e.apply(&d, &Default::default(), &|_| Ok(())).unwrap();
    let sync = |came: Value| {
        let m: Machines = serde_json::from_value(json!({ "vms": [100, 101], "cards": [card(100, "lan", true), card(101, "lan", false)], "came": came })).unwrap();
        let out = lab.engine().sync(&m, &lab.limits).unwrap();
        let vms: Vec<_> = lab.engine().current().unwrap().unwrap().desired.groups.iter().map(|g| g.vms.iter().cloned().collect::<Vec<_>>().join(" ")).collect();
        (out.iter().map(|p| p.groups.iter().cloned().collect::<Vec<_>>().join(" ")).collect::<Vec<_>>(), vms)
    };
    // One that this node does not have is not made, and one of a machine that is not here is nothing.
    let after = (vec!["web".to_string(), "web".into()], vec!["vm-100 vm-101".to_string(), String::new()]);
    assert_eq!(sync(json!({ "100": ["web", "cache"], "102": ["db"] })), after);
    // Without them nothing changes.
    assert_eq!(sync(json!({})), after);
}

#[test]
fn changes_respect_the_limits_and_what_others_did() {
    let lab = Lab::with_networks();
    let add = |kind: Value| lab.edit(|i| i.networks.push(network("new", kind, "10.3.0.0/24")));
    let refused = |c: &Change| {
        let e = lab.apply(c, true).unwrap_err().to_string();
        assert_eq!(lab.engine().preview_change(c, &lab.limits).unwrap_err().to_string(), e);
        e
    };
    // The interface the node is managed through: only tagged, unless its administrator says so.
    assert!(refused(&add(vlan(None, "eno1"))).contains("carries the default route"));
    let c = add(vlan(Some(30), "eno1"));
    let p = lab.engine().preview_change(&c, &lab.limits).unwrap();
    assert!(p.risks.is_empty() && p.steps.contains(&"Create oxv-new: VLAN 30 of eno1".to_string()), "{p:?}");
    let only = Limits { uplinks: Some(["eno1".to_string()].into()), ..lab.limits.clone() };
    lab.engine().preview_change(&c, &only).unwrap();
    assert!(lab.engine().preview_change(&add(vlan(Some(30), "eno2")), &only).is_err());
    assert_eq!(lab.engine().preview_change(&add(vlan(None, "eno1")), &only).unwrap().risks.len(), 1);

    let stale = add(json!({ "local": { "node": "a" } }));
    lab.done(&lab.edit(|i| i.networks[0].gateway = Some([10, 1, 0, 1].into())));
    assert!(refused(&stale).contains("Somebody changed"));

    lab.sync(&[100], json!([card(100, "lan", false)])).unwrap();
    assert!(refused(&lab.edit(|i| i.networks.retain(|n| n.name != "lan"))).contains("cards of vm-100"));
    // Ports do not change the revision: machines start and stop all the time.
    let c = lab.edit(|i| i.networks.retain(|n| n.name != "dmz"));
    lab.sync(&[100], json!([card(100, "lan", true)])).unwrap();
    lab.done(&c);
    assert_eq!(lab.taps().len(), 1);
}

#[test]
fn an_unconfirmed_change_goes_back_and_holds_the_ports_meanwhile() {
    let lab = Lab::with_networks();
    lab.sync(&[100], json!([card(100, "lan", true)])).unwrap();
    let before = lab.state(|s, _| s.clone());
    let c = lab.edit(|i| i.networks.push(network("new", json!({ "local": { "node": "a" } }), "10.3.0.0/24")));
    let p = lab.engine().change(&c, &lab.limits, false, 2, &|_| Ok(())).unwrap().pending.unwrap();
    let o = lab.engine().overview(&lab.limits).unwrap();
    assert_eq!(o.pending.unwrap().id, p.id);
    // What is seen meanwhile is what there is.
    assert!(o.problems.is_empty() && o.networks.len() == 3 && o.networks.iter().all(|n| n.problems.is_empty()));
    assert!(lab.engine().preview_change(&c, &lab.limits).unwrap_err().to_string().contains("unconfirmed"));
    assert!(matches!(lab.sync(&[], json!([])), Err(Error::Conflict(m)) if m.contains("unconfirmed")));
    lab.engine().watch(&p.id).unwrap();
    assert_eq!(lab.state(|s, _| s.clone()), before);
    lab.sync(&[], json!([])).unwrap();

    // The filter alone cannot cut the node off, so it does not wait for anybody.
    let c = lab.edit(|i| {
        i.groups.push(Group { name: "web".into(), vms: ["vm-100".to_string()].into() });
        i.rules.push(serde_json::from_value(json!({ "name": "r", "from": { "cidr": "10.1.0.0/24" }, "to": "web", "services": ["tcp/443"] })).unwrap());
    });
    let a = lab.apply(&c, false).unwrap();
    assert!(a.changed || lab.engine().current().unwrap().unwrap().desired.rules.len() == 1);
    assert!(a.pending.is_none());
}

#[test]
fn without_networks_there_is_nothing_to_prepare() {
    let lab = Lab::new();
    let out = lab.sync(&[100], json!([card(100, "lan", true)])).unwrap();
    assert!(out[0].error.as_ref().unwrap().contains("does not exist"));
    assert!(lab.engine().current().unwrap().is_none());
    assert_eq!(lab.state(|s, _| s.clone()), NodeState::default());
}

#[test]
fn groups_of_cards_from_the_page() {
    let lab = Lab::with_networks();
    let group = |cards: &[&str]| -> Bond { serde_json::from_value(json!({ "name": "up", "node": "a", "cards": cards, "mode": "backup" })).unwrap() };
    let refused = |c: &Change| lab.apply(c, true).unwrap_err().to_string();
    assert!(refused(&lab.edit(|i| i.bonds.push(group(&["eno1", "eno3"])))).contains("eno1 carries the default route"));
    assert!(refused(&lab.edit(|i| i.bonds.push(group(&["eno2", "eno3"])))).contains("used by network dmz"));

    let c = lab.edit(|i| {
        i.bonds.push(group(&["eno2", "eno3"]));
        let Kind::Vlan { interfaces, .. } = &mut i.networks[1].kind else { panic!() };
        interfaces.insert("a".into(), "oxn-up".into());
    });
    let p = lab.engine().preview_change(&c, &lab.limits).unwrap();
    assert!(p.confirm && p.risks.is_empty() && p.steps.iter().any(|s| s == "Put the card eno3 in the group oxn-up"), "{p:?}");
    lab.done(&c);
    let seen = |name: &str| lab.engine().overview(&lab.limits).unwrap().interfaces.into_iter().find(|i| i.name == name).unwrap();
    let (up, card) = (seen("oxn-up"), seen("eno2"));
    assert!(up.group.as_deref() == Some("up") && up.users == ["dmz"] && up.problems.is_empty() && up.carrier, "{up:?}");
    assert!(card.users == ["oxn-up"] && !card.whole && !card.tagged && card.problems.is_empty(), "{card:?}");

    // One cable less is told of the card, and the network goes on without problems.
    let problems = || lab.engine().overview(&lab.limits).unwrap().networks.iter().flat_map(|n| n.problems.clone()).collect::<Vec<_>>();
    lab.state(|_, env| env.ifaces.get_mut("eno2").unwrap().carrier = false);
    assert!(seen("eno2").problems[0].contains("one card less") && seen("oxn-up").problems.is_empty() && problems().is_empty());
    lab.state(|_, env| env.ifaces.get_mut("eno3").unwrap().carrier = false);
    assert!(seen("oxn-up").problems[0].contains("None of its cards") && problems()[0].contains("oxn-up has a link"), "{:?}", problems());
    // A card that is no longer there.
    lab.state(|s, env| {
        env.ifaces.remove("eno3");
        s.joined.remove("eno3");
    });
    assert!(seen("oxn-up").problems.iter().any(|p| p.contains("eno3 of the group oxn-up is not on this node")));
    lab.done(&lab.edit(|i| i.bonds[0].cards = ["eno2".to_string()].into()));

    assert!(refused(&lab.edit(|i| i.bonds.clear())).contains("which does not exist on a"));
    lab.done(&lab.edit(|i| {
        i.bonds.clear();
        i.networks.pop();
    }));
    assert!(lab.state(|s, _| s.joined.is_empty() && !s.links.contains_key("oxn-up")));
    // Without groups, what is declared is the same as before there were any.
    assert!(!serde_json::to_string(&lab.edit(|_| {}).intent).unwrap().contains("bonds"));
}

#[test]
fn addresses_that_the_node_gives_stay_with_their_card() {
    let lab = Lab::with_networks();
    let on = |vm: u32, running| {
        let mut c = card(vm, "lan", running);
        c["name"] = json!(format!("m{vm}"));
        c
    };
    let fixed = |vm: u32, ip: &str, running| {
        let mut c = on(vm, running);
        c["ips"] = json!([ip]);
        c
    };
    let sync = |cards: &[Value]| lab.sync(&[1, 2, 3], json!(cards)).unwrap();
    let ip = |vm: u32| {
        let o = lab.engine().overview(&lab.limits).unwrap();
        o.ports.iter().find(|p| p.vm == format!("vm-{vm}")).map(|p| p.ips.iter().map(ToString::to_string).collect::<Vec<_>>().join(" "))
    };
    // Before, a machine has whatever it wrote inside. Turning it on says what will change.
    sync(&[on(1, true)]);
    assert_eq!(ip(1).unwrap(), "");
    let c = lab.edit(|i| i.networks[0].dhcp = Some(Dhcp { names: true, dns: vec![] }));
    let p = lab.engine().preview_change(&c, &lab.limits).unwrap();
    assert!(p.warnings.iter().any(|w| w.contains("vm-1 may only use 10.1.0.128 in lan")), "{p:?}");
    assert!(p.steps.iter().any(|s| s.contains("oxd-lan, where addresses are given")), "{p:?}");
    lab.done(&c);
    assert_eq!(ip(1).unwrap(), "10.1.0.128");
    let o = lab.engine().overview(&lab.limits).unwrap();
    assert!(o.problems.is_empty() && o.networks.iter().all(|n| n.problems.is_empty()), "{o:?}");

    sync(&[on(1, false), on(2, true)]);
    assert_eq!((ip(1).unwrap(), ip(2).unwrap()), ("10.1.0.128".into(), "10.1.0.129".into()));
    let o = lab.engine().overview(&lab.limits).unwrap();
    assert_eq!(o.ports[0].name.as_deref(), Some("m1.lan.internal"));
    // In another order and after a restart, the same.
    sync(&[on(3, true), on(2, true), on(1, true)]);
    assert_eq!((ip(1).unwrap(), ip(2).unwrap(), ip(3).unwrap()), ("10.1.0.128".into(), "10.1.0.129".into(), "10.1.0.130".into()));

    // Somebody chooses the one that another has: not while it runs, and otherwise that one moves.
    let out = sync(&[fixed(3, "10.1.0.129", true), on(2, true), on(1, true)]);
    assert!(out[0].error.as_ref().unwrap().contains("Another machine that is running was given 10.1.0.129") && out[1].error.is_none(), "{out:?}");
    let out = sync(&[fixed(3, "10.1.0.129", true), on(2, false), on(1, true)]);
    assert!(out.iter().all(|p| p.error.is_none()), "{out:?}");
    assert_eq!((ip(3).unwrap(), ip(1).unwrap()), ("10.1.0.129".into(), "10.1.0.128".into()));
    assert!(!["10.1.0.128", "10.1.0.129"].contains(&ip(2).unwrap().as_str()));
    // The address of whoever gives them, and a machine that serves its own.
    let out = sync(&[fixed(3, "10.1.0.254", true)]);
    assert!(out[0].error.as_ref().unwrap().contains("where machines ask for their addresses"));
    let mut server = on(1, true);
    server["dhcp_server"] = json!(true);
    assert!(sync(&[server])[0].error.as_ref().unwrap().contains("turn off serving DHCP"));

    // Two with the same name have none.
    let mut twin = on(2, true);
    twin["name"] = json!("M1");
    sync(&[on(1, true), twin]);
    let o = lab.engine().overview(&lab.limits).unwrap();
    assert!(o.ports.iter().all(|p| p.name.is_none()) && o.warnings.iter().any(|w| w.contains("are called m1")), "{o:?}");

    let refused = |f: &dyn Fn(&mut Intent)| lab.apply(&lab.edit(f), true).unwrap_err().to_string();
    assert!(refused(&|i| i.networks[1].dhcp = Some(Dhcp::default())).contains("does not leave it, and dmz does"));
    assert!(refused(&|i| i.networks[0].dhcp = Some(Dhcp { names: true, dns: vec!["10.1.0.5".parse().unwrap()] })).contains("inside a network of machines"));
    assert!(refused(&|i| i.networks[0].dhcp = Some(Dhcp { names: false, dns: vec!["127.0.0.53".parse().unwrap()] })).contains("not valid"));

    // And back: what is saved can be read again by a version from before.
    lab.done(&lab.edit(|i| i.networks[0].dhcp = None));
    sync(&[on(1, true)]);
    assert_eq!(ip(1).unwrap(), "");
    assert!(!lab.state(|s, _| s.links.contains_key("oxd-lan")));
    let d = lab.engine().current().unwrap().unwrap().desired;
    let kept = serde_json::to_string(&d).unwrap();
    assert!(!kept.contains("\"dhcp\"") && !kept.contains("m1"), "{kept}");
}

#[test]
fn a_small_network_runs_out_and_says_so() {
    let lab = Lab::new();
    lab.done(&lab.edit(|i| {
        let mut n = network("lan", json!({ "local": { "node": "a" } }), "10.1.0.0/28");
        (n.dhcp, n.gateway) = (Some(Dhcp::default()), Some("10.1.0.14".parse().unwrap()));
        i.networks.push(n);
    }));
    let all: Vec<u32> = (1..=13).collect();
    let out = lab.sync(&all, all.iter().map(|vm| card(*vm, "lan", true)).collect()).unwrap();
    // 14 addresses, without that of the router and that of whoever gives them.
    let good = out.iter().filter(|p| p.error.is_none()).count();
    assert!(good == 12 && out[12].error.as_ref().unwrap().contains("no free addresses"), "{out:?}");
    let ips: BTreeSet<_> = lab.engine().overview(&lab.limits).unwrap().ports.iter().flat_map(|p| p.ips.clone()).map(|ip| ip.octets()[3]).collect();
    assert_eq!(ips, (1..=12).collect());
}

#[test]
fn a_network_does_not_take_what_the_node_needs() {
    let lab = Lab::with_networks();
    lab.state(|_, env| {
        env.addresses.insert("10.9.0.7".parse().unwrap(), "eno1".into());
        env.ways.blocks = vec![("10.9.0.0/24".parse().unwrap(), "eno1".into())];
        env.ways.blocks6 = vec![("2001:db8:9::/64".parse().unwrap(), "eno1".into())];
        env.ways.needed = [("10.9.0.1".parse().unwrap(), "is the router of this node".into()), ("192.0.2.53".parse().unwrap(), "this node asks for names".into())].into();
    });
    let add = |kind: Value, cidr: &str, door: Option<&str>| {
        lab.edit(|i| {
            let mut n = network("new", kind, cidr);
            n.door = door.map(|d| d.parse().unwrap());
            i.networks.push(n);
        })
    };
    let local = || json!({ "local": { "node": "a" } });
    // The same block takes nothing from the node, and it is said why it is a bad idea.
    let seen = |c: &Change| lab.engine().preview_change(c, &lab.limits).unwrap().warnings.join("; ");
    let said = seen(&add(local(), "10.9.0.0/16", None));
    assert!(said.contains("10.9.0.0/16 (new) is also what this node reaches through eno1"), "{said}");
    // In a network that is that same cable it is what has to be.
    assert!(!seen(&add(vlan(None, "eno2"), "10.9.0.0/24", None)).contains("reach"));
    assert!(!seen(&add(local(), "10.8.0.0/24", Some("10.8.0.9"))).contains("reach"));
    let mut six = add(local(), "10.8.0.0/24", None);
    six.intent.networks.last_mut().unwrap().ipv6 = Some(Six { cidr: "2001:db8:9::/64".parse().unwrap(), router: None });
    assert!(seen(&six).contains("2001:db8:9::/64 (new) is also"));

    // The address of remote access is of the node itself: whoever has it elsewhere is lost.
    for (cidr, door, why) in [("10.9.0.0/24", "10.9.0.1", "is the router of this node"), ("10.9.0.0/24", "10.9.0.7", "is of this node, in eno1"), ("192.0.2.0/24", "192.0.2.53", "this node asks for names")] {
        for kind in [local(), vlan(None, "eno2")] {
            let c = add(kind, cidr, Some(door));
            for e in [lab.engine().preview_change(&c, &lab.limits).unwrap_err(), lab.apply(&c, true).unwrap_err()] {
                assert!(e.to_string().contains(why), "{e}");
            }
        }
    }
    // That of a service too.
    let service = |ip: &str| {
        let mut c = add(vlan(None, "eno2"), "10.9.0.0/24", None);
        c.intent.groups.push(Group { name: "web".into(), vms: ["vm-100".to_string()].into() });
        c.intent.networks.last_mut().unwrap().fronts = vec![serde_json::from_value(json!({ "name": "shop", "address": ip, "port": 80, "to": "web" })).unwrap()];
        c
    };
    for (ip, why) in [("10.9.0.1", "is the router of this node"), ("10.9.0.7", "is of this node, in eno1")] {
        for e in [lab.engine().preview_change(&service(ip), &lab.limits).unwrap_err(), lab.apply(&service(ip), true).unwrap_err()] {
            assert!(e.to_string().contains(why) && e.to_string().contains("The service shop of new"), "{e}");
        }
    }
    assert!(seen(&service("10.9.0.9")).contains("The service shop of new is at 10.9.0.9: if a computer"));

    let c = add(vlan(None, "eno2"), "10.9.0.0/24", Some("10.9.0.9"));
    assert!(seen(&c).contains("has that address, the node no longer reaches it"));

    // The node got that router later: neither another change nor its start is stopped.
    lab.done(&c);
    lab.state(|_, env| env.ways.needed.insert("10.9.0.9".parse().unwrap(), "is the router of this node".into()));
    lab.done(&lab.edit(|i| i.networks.retain(|n| n.name != "dmz")));
    lab.engine().restore().unwrap();
    let o = lab.engine().overview(&lab.limits).unwrap();
    assert!(o.warnings.iter().any(|w| w.contains("by 10.9.0.9, which is the router")), "{:?}", o.warnings);
}

/// Of `a` and of `b`, on a network of the node.
fn two_groups(lab: &Lab) {
    lab.done(&lab.edit(|i| i.networks.push(network("lan", json!({ "local": { "node": "a" } }), "10.20.0.0/24"))));
    lab.sync(&[1, 2], json!([card(1, "lan", true), card(2, "lan", true)])).unwrap();
    lab.done(&lab.edit(|i| {
        i.groups = ["one", "two"].iter().enumerate().map(|(n, g)| Group { name: g.to_string(), vms: [format!("vm-{}", n + 1)].into() }).collect();
    }));
}

fn exits(l: Value) -> Option<Vec<Exit>> {
    Some(serde_json::from_value(l).unwrap())
}

#[test]
fn rules_for_what_leaves_are_said_before_and_do_not_go_away_in_silence() {
    let lab = Lab::new();
    two_groups(&lab);
    let before = lab.engine().overview(&lab.limits).unwrap();
    assert!(!serde_json::to_string(&before.intent).unwrap().contains("exits"), "as always while there are none");

    let c = lab.edit(|i| i.exits = exits(json!([{ "name": "x", "from": "one", "to": { "group": "two" }, "services": ["tcp/22"] }])));
    let p = lab.engine().preview_change(&c, &lab.limits).unwrap();
    assert!(!p.confirm && p.risks.is_empty(), "{p:?}");
    assert!(p.warnings.iter().any(|w| w.contains("only begin what the rules let them: vm-1.")), "{:?}", p.warnings);
    assert!(p.warnings.iter().any(|w| w.contains("udp/53") && w.contains("vm-1") && !w.contains("vm-2")), "{:?}", p.warnings);
    lab.done(&c);
    assert_ne!(lab.engine().overview(&lab.limits).unwrap().revision, before.revision);

    // Somebody who does not know of them.
    let c = lab.edit(|i| i.exits = None);
    assert!(lab.apply(&c, false).unwrap_err().to_string().contains("says nothing of them"));
    let c = lab.edit(|i| i.exits = exits(json!([])));
    let p = lab.engine().preview_change(&c, &lab.limits).unwrap();
    assert!(p.warnings.iter().any(|w| w.contains("may begin anything: vm-1")), "{:?}", p.warnings);
    lab.done(&c);
    assert_eq!(lab.engine().overview(&lab.limits).unwrap().revision, before.revision, "nothing is left");
}

/// The version before them reads the file, and goes on without them.
#[test]
fn an_earlier_version_reads_what_is_saved() {
    let lab = Lab::new();
    two_groups(&lab);
    lab.done(&lab.edit(|i| i.exits = exits(json!([{ "name": "x", "from": "one", "to": "nowhere" }]))));
    let file = lab.dir.join("applied.json");
    let mut v: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert!(!v["desired"].to_string().contains("exits"), "{v}");
    assert_eq!(v["exits"][0]["name"], "x");
    // They come back whole, and the machines keep their ports.
    lab.sync(&[1, 2], json!([card(1, "lan", true), card(2, "lan", true)])).unwrap();
    assert_eq!(lab.engine().current().unwrap().unwrap().desired.exits.len(), 1);
    // What the other version would write.
    v.as_object_mut().unwrap().remove("exits");
    std::fs::write(&file, v.to_string()).unwrap();
    assert!(lab.engine().overview(&lab.limits).unwrap().intent.exits.is_none());
}
