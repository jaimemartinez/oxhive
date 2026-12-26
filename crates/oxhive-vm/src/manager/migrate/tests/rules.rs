//! The rules that a machine has of its own, for its backups and its snapshots, go where it goes.

use super::stay::Shared;
use super::*;
use oxhive_backup::retention::Keep;

fn backups(last: u32) -> OwnRule {
    OwnRule { keep: Keep { monthly: 6, ..Keep::last(last) }, protect_days: Some(20) }
}

fn snapshots(hours: u32) -> SnapshotRule {
    SnapshotRule { every_hours: Some(hours), keep: Keep::last(5) }
}

fn give(m: &Arc<Manager>, last: u32) {
    m.set_own_rule(VM, Some(backups(last))).unwrap();
    m.set_own_snapshot_rule(VM, Some(snapshots(last))).unwrap();
}

/// What the machine has of its own on this node.
fn own(s: &Side) -> Value {
    json!([s.m().own_rules().get(&VM), s.m().snapshot_rules_view().unwrap()["own"][VM.to_string()]])
}

fn given(last: u32) -> Value {
    json!([backups(last), snapshots(last)])
}

/// Nothing is written of any machine, whether it is here or not.
fn is_empty(s: &Side) -> bool {
    let of = |f: &str| std::fs::read(s.data.join(f)).map_or(json!({}), |b| serde_json::from_slice::<Value>(&b).unwrap()["machines"].take());
    [of("backup-rules.json"), of("snapshot-rules.json")].iter().all(|v| *v == json!({}))
}

#[test]
fn the_rules_go_with_a_running_machine() {
    let lab = Lab::new();
    give(lab.a.m(), 9);
    lab.start();
    let (state, text) = lab.result(lab.launch(lab.fast_trip()));
    assert!(state == State::Ok && std::ptr::eq(lab.settled(), &lab.b), "{text}");
    assert_eq!(own(&lab.b), given(9));
    assert!(is_empty(&lab.a), "nothing stays where it is not");
}

#[test]
fn the_rules_go_with_a_machine_that_is_off() {
    let lab = Lab::new();
    give(lab.a.m(), 9);
    let (state, text) = lab.result(lab.launch(lab.trip()));
    assert!(state == State::Ok && std::ptr::eq(lab.settled(), &lab.b), "{text}");
    assert_eq!(own(&lab.b), given(9));
    assert!(is_empty(&lab.a), "nothing stays where it is not");
}

#[test]
fn the_rules_go_when_a_node_is_emptied() {
    let s = Shared::new();
    let lab = &s.lab;
    give(lab.a.m(), 9);
    lab.start();
    lab.a.run(lab.a.m().ha_migrate(&lab.a.tasks, VM, None, 2, "b")).unwrap();
    until("it has gone", || !lab.a.has_machine());
    assert!(std::ptr::eq(lab.settled(), &lab.b));
    assert_eq!(own(&lab.b), given(9));
    assert!(is_empty(&lab.a), "nothing stays where it is not");
}

fn told(s: &Side) -> String {
    until("it is told", || s.tasks.list().iter().any(|t| t.action == "receive machine" && t.ended.is_some()));
    s.tasks.list().into_iter().find(|t| t.action == "receive machine").unwrap().message.unwrap()
}

fn check(lab: &Lab) -> Value {
    lab.a.run(lab.a.m().check_migration(VM, &lab.b_print(), None, Some(Disks::Copy))).unwrap()
}

#[test]
fn it_is_said_when_the_other_node_protects_it_less() {
    let lab = Lab::new();
    assert_eq!(check(&lab)["rules"], json!([]), "there is nothing to say");
    lab.a.m().set_backup_policy(Policy { every_hours: Some(24), keep: Keep::last(7), protect_days: None }).unwrap();
    lab.a.m().set_snapshot_rule(snapshots(2)).unwrap();
    let said = check(&lab)["rules"].to_string();
    assert!(said.contains("On b it is less protected: no automatic backups are made, and it had one every 24 hours; no automatic snapshots are made, and it had one every 2 hours"), "{said}");
    // As the plan that empties a node says it.
    let plan = lab.a.run(lab.a.m().rules_there(VM, "b"));
    assert!(plan.len() == 1 && plan[0].starts_with("lab (100): On b it is less protected"), "{plan:?}");
    assert!(lab.a.run(lab.a.m().rules_there(VM, "c")).is_empty());
    // With a rule of its own for the snapshots, nothing is missed.
    give(lab.a.m(), 9);
    lab.b.m().set_backup_policy(Policy { every_hours: Some(24), ..Default::default() }).unwrap();
    assert_eq!(check(&lab)["rules"], json!(["Its own rules for backups and snapshots go with it"]));
    // There is a rule there, but nowhere to keep what it makes.
    std::fs::remove_dir_all(lab.b.data.join("backups")).unwrap();
    let said = check(&lab)["rules"][1].to_string();
    assert!(said.contains("repository of backups cannot be used now"), "{said}");
    let (state, text) = lab.result(lab.launch(lab.trip()));
    assert!(state == State::Ok && text.contains("go with it. On b it is less protected"), "{text}");
    lab.settled();
    let text = told(&lab.b);
    assert!(text.starts_with("From a. Its own rules for backups and snapshots came with it. It is less protected here"), "{text}");
}

#[test]
fn a_node_from_before_this_gets_the_machine_and_not_its_rules() {
    let lab = Lab::new();
    give(lab.a.m(), 9);
    OLD.lock().unwrap().push(lab.b.data.clone());
    let v = check(&lab);
    assert!(v["reasons"] == json!([]) && v["rules"][0].as_str().unwrap().contains("do not go: the Oxhive of b is older"), "{v}");
    let (state, text) = lab.result(lab.launch(lab.trip()));
    assert!(state == State::Ok && text.contains("do not go: the Oxhive of b is older"), "{text}");
    assert!(std::ptr::eq(lab.settled(), &lab.b));
    assert!(is_empty(&lab.b));
    assert!(!is_empty(&lab.a), "nobody else has them");
    // The other side of the same: what comes says nothing of them.
    let text = told(&lab.b);
    assert!(text.contains("a did not say whether it had rules of its own"), "{text}");
    OLD.lock().unwrap().retain(|d| *d != lab.b.data);
}

#[test]
fn what_comes_back_is_what_it_had_last() {
    let lab = Lab::new();
    give(lab.a.m(), 9);
    let (state, text) = lab.result(lab.launch(lab.trip()));
    assert!(state == State::Ok && std::ptr::eq(lab.settled(), &lab.b), "{text}");
    // As an earlier version left it.
    let uid = lab.b.m().uid_of(VM).unwrap();
    std::fs::write(lab.a.data.join("backup-rules.json"), json!({ "machines": { uid: backups(9) } }).to_string()).unwrap();
    let (b, node) = (lab.b.m(), lab.a.m().nodes.fingerprint.clone());
    b.set_own_rule(VM, None).unwrap();
    b.set_own_snapshot_rule(VM, Some(snapshots(3))).unwrap();
    b.nodes.pair(Peer { name: "a".into(), fingerprint: node.clone(), address: Some(format!("127.0.0.1:{}", lab.a.port)) }).unwrap();
    lab.b.run(b.migrate(VM, Trip { node, ..lab.trip() })).unwrap();
    assert!(std::ptr::eq(lab.settled(), &lab.a));
    assert_eq!(own(&lab.a), json!([null, snapshots(3)]));
    assert!(is_empty(&lab.b));
}

#[test]
fn a_move_that_is_undone_leaves_them_where_they_were() {
    let lab = Lab::new();
    give(lab.a.m(), 9);
    let gate = lab.a.gate("source copying");
    let id = lab.launch(lab.trip());
    lab.reaches(&gate, id);
    assert!(!is_empty(&lab.b), "they are there before the machine");
    // What would be decided now would stay behind.
    let (one, two) = (lab.a.m().set_own_rule(VM, None), lab.a.m().set_own_snapshot_rule(VM, None));
    assert!(one.unwrap_err().message.contains("being moved") && two.unwrap_err().message.contains("being moved"));
    lab.a.m().cancel_migration(VM).unwrap();
    gate.open.send_replace(true);
    assert!(lab.result(id).0 != State::Ok);
    assert!(std::ptr::eq(lab.settled(), &lab.a));
    assert_eq!(own(&lab.a), given(9));
    assert!(is_empty(&lab.b));
}

#[test]
fn it_does_not_leave_while_nobody_knows_its_rules() {
    let lab = Lab::new();
    std::fs::write(lab.a.data.join("snapshot-rules.json"), b"{").unwrap();
    let v = check(&lab);
    assert!(v["reasons"][0].as_str().unwrap().contains("snapshot-rules.json is damaged"), "{v}");
    assert!(lab.a.run(lab.a.m().migrate(VM, lab.trip())).unwrap_err().message.contains("damaged"));
    std::fs::remove_file(lab.a.data.join("snapshot-rules.json")).unwrap();
    // Nor to where they cannot be written.
    std::fs::write(lab.b.data.join("backup-rules.json"), b"{").unwrap();
    give(lab.a.m(), 9);
    let v = check(&lab);
    assert!(v["reasons"][0].as_str().unwrap().contains("On b: backup-rules.json is damaged"), "{v}");
    let (state, text) = lab.result(lab.launch(lab.trip()));
    assert!(state != State::Ok && text.contains("backup-rules.json is damaged"), "{text}");
    assert!(std::ptr::eq(lab.settled(), &lab.a));
    assert_eq!(own(&lab.a), given(9));
}
