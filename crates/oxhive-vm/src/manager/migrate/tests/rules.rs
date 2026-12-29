//! The rules that a machine has of its own, for its backups and its snapshots, go where it goes.

use super::stay::Shared;
use super::*;
use crate::manager::tags::lab::{accept, counts, follow, people};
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
    let (state, text) = lab.result(lab.launch(Trip { lose: true, ..lab.trip() }));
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

fn tag(lab: &Lab) {
    let settings = crate::model::Settings { tags: vec!["web".into()], ..lab.a.m().entry(VM).unwrap().vm().settings };
    lab.a.run(lab.a.m().update(VM, settings, false)).unwrap();
}

#[test]
fn an_accepted_tag_stays_so_in_the_same_cluster_even_past_the_limit() {
    let lab = Lab::new();
    let (a, b) = (follow(lab.a.m(), Some(&["A", "b"])), follow(lab.b.m(), Some(&["A", "b"])));
    tag(&lab);
    assert_eq!(check(&lab)["tags"], json!(null), "nobody has accepted it");
    lab.a.run(async { accept(lab.a.m(), &a, VM, "ana") });
    let said = check(&lab)["tags"].to_string();
    assert!(said.contains("Its tag web stays accepted on b"), "{said}");
    // A machine that is there already has the only place of the project.
    let settings = json!({ "name": "other", "cores": 1, "memory_mib": 64, "networks": [], "tags": ["web"] });
    let other = lab.b.run(lab.b.m().create(Some(101), serde_json::from_value(settings).unwrap(), vec![])).unwrap();
    b.accept(other, &["web".into()]).unwrap();
    let (state, text) = lab.result(lab.launch(lab.trip()));
    assert!(state == State::Ok && std::ptr::eq(lab.settled(), &lab.b), "{text}");
    assert!(counts(&b, VM));
    let text = told(&lab.b);
    assert!(text.contains("Its tag web counts here, accepted in") && text.contains("by ana. The project web is past the limit here: 2 machines and containers of 1"), "{text}");
}

#[test]
fn one_that_nobody_accepted_is_not_by_moving() {
    let lab = Lab::new();
    let (_a, b) = (follow(lab.a.m(), Some(&["a", "b"])), follow(lab.b.m(), Some(&["a", "b"])));
    tag(&lab);
    let (state, text) = lab.result(lab.launch(lab.trip()));
    assert!(state == State::Ok && std::ptr::eq(lab.settled(), &lab.b), "{text}");
    assert!(!counts(&b, VM));
    let text = told(&lab.b);
    assert!(text.contains("Its tag web has to be accepted here before giving access to anybody"), "{text}");
}

/// Each side with what it says of the other: the one that receives decides.
#[test]
fn outside_the_cluster_and_in_an_older_node_it_has_to_be_accepted() {
    for (there, old) in [(None, false), (Some(&["b", "c"][..]), false), (Some(&["a", "b"][..]), true)] {
        let lab = Lab::new();
        let (a, b) = (follow(lab.a.m(), Some(&["a", "b"])), follow(lab.b.m(), there));
        tag(&lab);
        lab.a.run(async { accept(lab.a.m(), &a, VM, "ana") });
        if old {
            OLD.lock().unwrap().push(lab.b.data.clone());
        }
        let v = check(&lab);
        let said = v["tags"].to_string();
        assert!(v["reasons"] == json!([]) && said.contains("Its tag web has to be accepted there") && said.contains("is older") == old, "{v}");
        let (state, text) = lab.result(lab.launch(Trip { lose: old, ..lab.trip() }));
        assert!(state == State::Ok && std::ptr::eq(lab.settled(), &lab.b), "{text}");
        assert!(!counts(&b, VM), "{there:?} {old}");
        OLD.lock().unwrap().retain(|d| *d != lab.b.data);
    }
}

/// The table of who has access is by number, and that number is of nobody.
#[test]
fn a_move_that_fails_leaves_no_access_there() {
    let lab = Lab::new();
    let (a, b) = (follow(lab.a.m(), Some(&["a", "b"])), follow(lab.b.m(), Some(&["a", "b"])));
    tag(&lab);
    lab.a.run(async { accept(lab.a.m(), &a, VM, "ana") });
    let gate = lab.a.gate("source copying");
    let id = lab.launch(lab.trip());
    lab.reaches(&gate, id);
    assert!(counts(&b, VM));
    lab.a.run(async { lab.a.m().cancel_migration(VM) }).unwrap();
    gate.open.send_replace(true);
    let (state, text) = lab.result(id);
    assert!(state != State::Ok, "{text}");
    until("it is forgotten there", || !counts(&b, VM));
    assert!(counts(&a, VM));
}

/// Whatever the other node says of itself, what counts is how it is called here.
#[test]
fn a_node_that_calls_itself_like_one_of_the_cluster_gets_nothing_accepted() {
    // Another link with the name of one of the cluster leaves none of them trusted.
    for (link, twin) in [("guest", false), ("a", true)] {
        let lab = Lab::new();
        let (a, b) = (follow(lab.a.m(), Some(&["a", "b"])), follow(lab.b.m(), Some(&["a", "b"])));
        let of = |name: &str, fingerprint: String| Peer { name: name.into(), fingerprint, address: None };
        lab.b.m().nodes.pair(of(link, lab.a.m().nodes.fingerprint.clone())).unwrap();
        if twin {
            lab.b.m().nodes.pair(of("A", "ab".repeat(32))).unwrap();
        }
        tag(&lab);
        lab.a.run(async { accept(lab.a.m(), &a, VM, "ana") });
        // It says that it was accepted in a node of the cluster, with the highest revision there is.
        let uid = lab.a.m().uid_of(VM).unwrap();
        let lie = json!({ uid: { "web": { "rev": u64::MAX, "on": true, "by": "ana", "node": "a", "at": 1 } } });
        std::fs::write(lab.a.data.join("accepted-tags.json"), lie.to_string()).unwrap();
        let said = check(&lab)["tags"].to_string();
        assert!(said.contains("Its tag web has to be accepted there") && said.contains("is not in the same cluster"), "{said}");
        let (state, text) = lab.result(lab.launch(lab.trip()));
        assert!(state == State::Ok && std::ptr::eq(lab.settled(), &lab.b), "{text}");
        assert!(!counts(&b, VM), "{link}");
        assert!(lab.b.m().accepted_tags().is_empty());
    }
}

/// The names of who has the protected machines are told to the nodes of the cluster, and to nobody else.
#[test]
fn who_has_a_protected_machine_is_told_inside_the_cluster() {
    for kin in [true, false] {
        let lab = Lab::new();
        people(lab.a.m(), &[("root", None, "administrator", None), ("ana", None, "operator", Some(VM))]);
        let (_a, _b) = (follow(lab.a.m(), Some(&["a", "b"])), follow(lab.b.m(), Some(if kin { &["a", "b"] } else { &["b"] })));
        let file = lab.b.data.join("names-of-others.json");
        let say = |names: &BTreeMap<String, Vec<String>>| lab.a.run(async { lab.a.m().names_go(&lab.a.m().nodes.peer(&lab.b_print()).unwrap(), names).await });
        let uid = lab.a.m().uid_of(VM).unwrap();
        assert_eq!(say(&[(uid.clone(), vec!["ana".to_string()])].into()), kin);
        assert_eq!(file.exists(), kin);
        // What is no longer so goes away, and nothing is told of one that is not protected.
        lab.a.run(async { lab.a.m().tell_names() });
        if kin {
            until("told", || !std::fs::read_to_string(&file).unwrap().contains("ana"));
        }
    }
}

/// Before it is moved it is known who would not have it there, whatever the names say.
#[test]
fn whoever_moves_it_knows_who_loses_it() {
    let root = ("root", None, "administrator", None);
    let look = |lab: &Lab| lab.a.run(lab.a.m().left_if_moved(VM, &lab.b_print())).unwrap();
    let lab = Lab::new();
    people(lab.a.m(), &[root, ("ana", None, "operator", Some(VM)), ("eva", Some("e1"), "operator", Some(VM)), ("leo", Some("l1"), "viewer", Some(VM)), ("all", None, "operator", None)]);
    // One with fewer rights, and one that was given that number there: it would be of another machine.
    people(lab.b.m(), &[root, ("ana", None, "administrator", None), ("eva.b", Some("e1"), "viewer", None), ("leo", Some("l1"), "viewer", Some(VM))]);
    let (_a, _b) = (follow(lab.a.m(), Some(&["a", "b"])), follow(lab.b.m(), Some(&["a", "b"])));
    let left = look(&lab).unwrap();
    assert_eq!(left.tell(true), "ana, eva and leo would lose it, or part of what they may do with it, on b");
    assert_eq!(left.tell(false), "3 people would lose it, or part of what they may do with it, on b");
    assert_eq!(lab.a.run(lab.a.m().left_there(VM, "b", false)).unwrap(), format!("{} ({VM}): {}", lab.a.m().entry(VM).unwrap().vm().settings.name, left.tell(false)));
    // A node that does not know the question: nobody can say that they would have it.
    OLD.lock().unwrap().push(lab.b.data.clone());
    let said = look(&lab).unwrap().tell(true);
    assert!(said.starts_with("it is not known whether ana, eva and leo would have it on b: "), "{said}");
}

#[test]
fn nobody_loses_what_they_also_have_there() {
    let root = ("root", None, "administrator", None);
    let look = |lab: &Lab| lab.a.run(lab.a.m().left_if_moved(VM, &lab.b_print())).unwrap().map(|l| l.tell(true));
    // By their company account, and with what the tag gives in the same cluster.
    for kin in [true, false] {
        let lab = Lab::new();
        let us: &[(&str, Option<&str>, &str, Option<u32>)] = &[root, ("eva", Some("e1"), "viewer", Some(0))];
        people(lab.a.m(), us);
        people(lab.b.m(), us);
        let names: &[&str] = if kin { &["a", "b"] } else { &["b"] };
        let (a, b) = (follow(lab.a.m(), Some(names)), follow(lab.b.m(), Some(names)));
        for auth in [&a, &b] {
            let g = serde_json::from_value(json!({ "person": { "name": "eva", "grants": [{ "role": "operator", "on": { "kind": "tag", "tag": "web" } }] } })).unwrap();
            auth.change_grants(g, &Default::default(), None).unwrap();
        }
        tag(&lab);
        assert_eq!(look(&lab), None, "it is of nobody until the tag is accepted");
        lab.a.run(async { accept(lab.a.m(), &a, VM, "root") });
        assert_eq!(look(&lab).is_none(), kin, "{:?}", look(&lab));
        let (state, text) = lab.result(lab.launch(lab.trip()));
        assert!(state == State::Ok && std::ptr::eq(lab.settled(), &lab.b), "{text}");
        assert_eq!(counts(&b, VM), kin, "what was said is what happened");
    }
}
