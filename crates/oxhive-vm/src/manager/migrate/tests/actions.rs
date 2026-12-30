//! The scheduled actions of a machine that moves.

use super::*;
use crate::auth::{Auth, Standing};
use crate::manager::actions::Asker;
use crate::users::{Access, Company, Role, Users};

/// Users with an account of the same company; the name in each node may be another one.
fn people(s: &Side, all: &[(&str, Option<&str>)]) -> Arc<Auth> {
    let (file, auth) = (crate::users::file(&s.data), Auth::load(&s.data).unwrap().0);
    all.iter().for_each(|(n, _)| auth.create_user(n, "only for these tests", Access { role: Role::Administrator, vms: None }).unwrap());
    let mut users: Users = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    for (n, subject) in all {
        users.get_mut(*n).unwrap().company = subject.map(|x| Company { issuer: "https://id.example.com".into(), subject: x.into(), label: "somebody".into() });
    }
    crate::users::save(&file, &users).unwrap();
    let auth = Arc::new(Auth::load(&s.data).unwrap().0);
    s.m().use_people(&auth);
    auth
}

fn asking<T>(auth: &Auth, name: &str, f: impl FnOnce(&Asker) -> T) -> T {
    let Standing::Has(rights) = auth.standing(name) else { panic!("{name} may do nothing") };
    f(&Asker { name, rights: &rights, here: true })
}

fn office(s: &Side, auth: &Auth) {
    let new = json!({ "name": "Office", "on": { "machines": [VM] }, "when": { "kind": "between", "days": [1, 2, 3, 4, 5], "from": "08:00", "to": "20:00" }, "zone": "UTC" });
    asking(auth, "ana", |a| s.m().add_action(&serde_json::from_value(new).unwrap(), a)).unwrap();
}

fn rules(s: &Side, auth: &Auth, who: &str) -> Value {
    asking(auth, who, |a| s.m().actions_view(a))["rules"].clone()
}

fn changes(lab: &Lab) -> Value {
    lab.a.run(lab.a.m().check_migration(VM, &lab.b_print(), None, Some(Disks::Copy))).unwrap()["changes"].clone()
}

#[test]
fn a_rule_goes_with_its_machine_to_the_same_person() {
    let lab = Lab::new();
    let (a, b) = (people(&lab.a, &[("ana", Some("7"))]), people(&lab.b, &[("ana", Some("8")), ("ana-maria", Some("7"))]));
    office(&lab.a, &a);
    let id = rules(&lab.a, &a, "ana")[0]["id"].clone();
    assert_eq!(changes(&lab), json!([]));
    let (state, text) = lab.result(lab.launch(lab.fast_trip()));
    assert!(state == State::Ok && std::ptr::eq(lab.settled(), &lab.b), "{text}");
    assert_eq!(rules(&lab.a, &a, "ana"), json!([]));
    let there = rules(&lab.b, &b, "ana-maria");
    assert_eq!((&there[0]["id"], &there[0]["owner"], &there[0]["machines"], there.as_array().unwrap().len()), (&id, &json!("ana-maria"), &json!([VM]), 1), "{there}");
    assert_eq!(there[0]["when"]["from"], "08:00");
}

#[test]
fn a_rule_of_somebody_who_is_not_known_there_stops_and_it_is_said_before() {
    let lab = Lab::new();
    // The same name is not the same person.
    let (a, b) = (people(&lab.a, &[("ana", None)]), people(&lab.b, &[("ana", None)]));
    office(&lab.a, &a);
    let said = changes(&lab);
    assert!(said[0].as_str().is_some_and(|t| t.contains("On from Monday to Friday at 08:00") && t.contains("company account")), "{said}");
    let (state, text) = lab.result(lab.launch(lab.fast_trip()));
    assert!(state == State::Ok && std::ptr::eq(lab.settled(), &lab.b), "{text}");
    assert_eq!(rules(&lab.b, &b, "ana"), json!([]));
    let left = rules(&lab.a, &a, "ana");
    assert!(left[0]["left"][0]["why"].as_str().unwrap().contains("not on this node"), "{left}");
}
