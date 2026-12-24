//! What the VM manager can and cannot do, on a simulated node.

use oxhive_net::engine::Engine;
use oxhive_net::host::{Env, Host, Simulated};
use oxhive_net::manage::{Change, Intent, Limits, Machines, Plugged};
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
