//! The groups that a machine is in, in the networks that each node has of its own, against a module of
//! networks that only answers.

use super::*;
use crate::manager::net_groups::{Names, Trust};
use crate::manager::tags::lab::follow;
use crate::networks::Net;
use std::io::{BufRead, BufReader, Read, Write};

pub(in crate::manager) type Table = Arc<Mutex<BTreeMap<String, BTreeSet<u32>>>>;

/// Does with the groups what `oxhive-net` does (`Engine::sync`), and nothing else.
pub(in crate::manager) fn module(m: &Manager, groups: &[&str]) -> Table {
    let table: Table = Arc::new(Mutex::new(groups.iter().map(|g| (g.to_string(), BTreeSet::new())).collect()));
    let (l, t) = (std::net::TcpListener::bind("127.0.0.1:0").unwrap(), table.clone());
    let token_file = m.data.join("net-token");
    std::fs::write(&token_file, "token").unwrap();
    m.use_net(Net::Tcp { addr: l.local_addr().unwrap(), token_file });
    std::thread::spawn(move || {
        for c in l.incoming() {
            let mut c = c.unwrap();
            let mut r = BufReader::new(c.try_clone().unwrap());
            let mut lines = vec![];
            loop {
                let mut line = String::new();
                if r.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
                    break;
                }
                lines.push(line.trim().to_ascii_lowercase());
            }
            let long = lines.iter().find_map(|l| l.strip_prefix("content-length:")?.trim().parse().ok()).unwrap_or(0);
            let mut body = vec![0; long];
            if lines.is_empty() || r.read_exact(&mut body).is_err() {
                continue;
            }
            let mut t = t.lock().unwrap();
            let out = if lines[0].contains("/v1/vm/state") {
                json!({ "intent": { "networks": [{ "name": "red" }], "groups": t.iter().map(|(g, vms)| json!({ "name": g, "vms": vms.iter().map(|id| format!("vm-{id}")).collect::<Vec<_>>() })).collect::<Vec<_>>() } })
            } else if lines[0].contains("/v1/vm/ports") {
                let v: Value = serde_json::from_slice(&body).unwrap();
                let ids: BTreeSet<u32> = serde_json::from_value(v["vms"].clone()).unwrap();
                let came: BTreeMap<u32, Names> = serde_json::from_value(v["came"].clone()).unwrap_or_default();
                for (name, vms) in t.iter_mut() {
                    vms.retain(|id| ids.contains(id));
                    for (id, names) in &came {
                        if names.contains(name) { vms.insert(*id) } else { vms.remove(id) };
                    }
                }
                let of = |id: u32| t.iter().filter(|(_, vms)| vms.contains(&id)).map(|(g, _)| g).collect::<Vec<_>>();
                v["cards"].as_array().unwrap().iter().map(|c| json!({ "vm": c["vm"], "network": c["network"], "tap": null, "mtu": 1500, "error": null, "groups": of(c["vm"].as_u64().unwrap() as u32) })).collect()
            } else {
                json!({})
            }.to_string();
            let _ = write!(c, "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{out}", out.len());
        }
    });
    table
}

fn has(t: &Table, group: &str) -> bool {
    t.lock().unwrap()[group].contains(&VM)
}

/// The machine is on the network `red` of the node, in its groups `db` and `web`.
fn lab(there: &[&str]) -> (Lab, Table, Table) {
    let lab = Lab::new();
    let (a, b) = (module(lab.a.m(), &["db", "web", "other"]), module(lab.b.m(), there));
    let card = json!([{ "mode": "named", "network": "red" }]);
    let settings = crate::model::Settings { networks: serde_json::from_value(card).unwrap(), ..lab.a.m().entry(VM).unwrap().vm().settings };
    lab.a.run(lab.a.m().update(VM, settings, false)).unwrap();
    for g in ["db", "web"] {
        a.lock().unwrap().get_mut(g).unwrap().insert(VM);
    }
    lab.a.run(lab.a.m().sync_ports()).unwrap();
    (lab, a, b)
}

#[test]
fn what_the_shared_storage_says_puts_it_in_no_group() {
    let (lab, _a, b) = lab(&["web"]);
    let vm = lab.a.m().entry(VM).unwrap().vm();
    let m = lab.b.m();
    m.take_groups(&vm, "a", Some(&json!(["web"])), Trust::Copy);
    assert!(m.groups_that_came(&[(VM, vm.identity.clone())])[&VM].is_empty() && !has(&b, "web"));
    // Of a later version it is as if nothing came, and the rest of the luggage is still taken.
    m.take_groups(&vm, "a", Some(&json!({ "web": 1 })), Trust::Kin);
    assert!(m.groups_that_came(&[(VM, vm.identity.clone())])[&VM].is_empty());
    m.take_groups(&vm, "a", Some(&json!(["web"])), Trust::Kin);
    assert!(m.groups_that_came(&[(VM, Some("another machine".into()))]).is_empty(), "the number is of somebody else");
}

fn check(lab: &Lab) -> Value {
    lab.a.run(lab.a.m().check_migration(VM, &lab.b_print(), None, Some(Disks::Copy))).unwrap()
}

fn told(s: &Side) -> String {
    until("it is told", || s.tasks.list().iter().any(|t| t.action == "receive machine" && t.ended.is_some()));
    s.tasks.list().into_iter().find(|t| t.action == "receive machine").unwrap().message.unwrap()
}

#[test]
fn in_the_same_cluster_it_is_in_the_groups_with_the_same_name() {
    let (lab, a, b) = lab(&["web", "other"]);
    follow(lab.a.m(), Some(&["a", "b"]));
    follow(lab.b.m(), Some(&["a", "b"]));
    // Somebody had put there a machine that had this number.
    b.lock().unwrap().get_mut("other").unwrap().insert(VM);
    let v = check(&lab);
    let said = v["groups"].to_string();
    assert!(v["reasons"] == json!([]), "{v}");
    assert!(said.contains("On b it is in the group web of its networks, as here") && said.contains("It leaves the group db of its networks, because b has none with that name"), "{said}");
    let plan = lab.a.run(lab.a.m().rules_there(VM, "b"));
    assert!(plan.len() == 1 && plan[0].contains("It leaves the group db"), "{plan:?}");

    let (state, text) = lab.result(lab.launch(lab.trip()));
    assert!(state == State::Ok && std::ptr::eq(lab.settled(), &lab.b), "{text}");
    let text = told(&lab.b);
    assert!(text.contains("It is in the group web of its networks, as on ") && text.contains("It is no longer in the group db of its networks") && text.contains("this node has none with that name"), "{text}");
    assert!(has(&b, "web") && !has(&b, "other"));
    // What somebody decides here later is not undone.
    b.lock().unwrap().get_mut("web").unwrap().remove(&VM);
    lab.b.run(lab.b.m().sync_ports()).unwrap();
    assert!(!has(&b, "web"));
    lab.a.run(lab.a.m().sync_ports()).unwrap();
    assert!(!has(&a, "web"), "nothing stays where it is not");
}

#[test]
fn outside_the_cluster_it_is_in_none_and_that_is_said() {
    for old in [false, true] {
        let (lab, _a, b) = lab(&["db", "web"]);
        follow(lab.a.m(), Some(&["a", "b"]));
        follow(lab.b.m(), old.then_some(&["a", "b"][..]));
        if old {
            OLD.lock().unwrap().push(lab.b.data.clone());
        }
        let v = check(&lab);
        let said = v["groups"].to_string();
        assert!(v["reasons"] == json!([]) && said.contains("It leaves the groups db, web of its networks") && said.contains(if old { "is older" } else { "not in the same cluster" }), "{v}");
        let (state, text) = lab.result(lab.launch(Trip { lose: old, ..lab.trip() }));
        assert!(state == State::Ok && std::ptr::eq(lab.settled(), &lab.b), "{text}");
        let text = told(&lab.b);
        lab.b.run(lab.b.m().sync_ports()).unwrap();
        assert!(!has(&b, "web") && !has(&b, "db"));
        if !old {
            assert!(text.contains("It is no longer in the groups db, web of its networks") && text.contains("it is not in the same cluster"), "{text}");
        }
        OLD.lock().unwrap().retain(|d| *d != lab.b.data);
    }
}
