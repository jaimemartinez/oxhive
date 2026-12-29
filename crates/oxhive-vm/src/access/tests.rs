use super::*;
use crate::users::User;
use crate::users_api::{Need, RULES};

fn access(role: Role, vms: Option<&[u32]>) -> Access {
    Access { role, vms: vms.map(|v| v.iter().copied().collect()) }
}

fn set<T: Ord + Clone>(l: &[T]) -> BTreeSet<T> {
    l.iter().cloned().collect()
}

fn grant(role: &str, on: Over) -> Given {
    Given { role: role.into(), on }
}

fn tag(t: &str) -> Over {
    Over::Tag { tag: t.into() }
}

fn people(names: &[&str]) -> Users {
    names.iter().map(|n| (n.to_string(), User::new("x".into(), Access::nothing()))).collect()
}

fn one(t: &Table, grants: Vec<Given>) -> Rights {
    let mut t = t.clone();
    t.set_person("ana", grants, &people(&["ana"])).unwrap();
    t.rights("ana", &Access::nothing())
}

#[test]
fn each_permission_asks_for_the_same_as_its_routes() {
    let mut seen = BTreeSet::new();
    for a in CATALOGUE {
        assert!(seen.insert(a.permission), "{:?} is twice", a.permission);
        for (m, p) in a.routes {
            let need = &RULES.iter().find(|r| r.0 == *m && r.1 == *p).unwrap_or_else(|| panic!("{m} {p} does not exist")).2;
            let (Need::Some(role) | Need::Person(role) | Need::Node(role) | Need::Create(role) | Need::Vm(role) | Need::FromVm(role) | Need::Backup(role)) = need else { panic!("{m} {p} is not given by roles") };
            assert_eq!(*role, a.least, "{m} {p}");
            // One that only counts over everything cannot open something of a single machine, nor the other way round.
            let whole = matches!(need, Need::Node(_) | Need::FromVm(_) | Need::Create(_));
            assert!(!whole || a.of == Of::Node, "{m} {p}");
        }
        let _ = a.permission.about();
    }
    let all: Vec<_> = CATALOGUE.iter().flat_map(|a| a.routes).collect();
    assert_eq!(all.iter().collect::<BTreeSet<_>>().len(), all.len(), "a route is in two");
}

#[test]
fn the_access_there_was_gives_exactly_the_same() {
    for role in [Viewer, Operator, Administrator] {
        for vms in [None, Some(&[100, 101][..]), Some(&[][..])] {
            let a = access(role, vms);
            let r = Rights::from(&a);
            assert_eq!((r.everywhere(), r.rules()), (a.everywhere(), a.everywhere() && role == Administrator));
            assert_eq!(r.summary(), a);
            for need in [Viewer, Operator, Administrator] {
                // Also for a route that no permission names.
                for p in [None, Some(NodeView), Some(VmDelete)] {
                    assert_eq!(r.pass(need, p, What::Node), a.everywhere() && role >= need);
                    assert_eq!(r.pass(need, p, What::Something), role >= need);
                    assert_eq!(r.pass(need, p, What::Machine(100)), a.sees(100) && role >= need);
                    assert!(!r.pass(need, p, What::Machine(102)) || a.everywhere());
                }
            }
        }
    }
}

#[test]
fn a_token_is_never_more_than_its_owner() {
    let mut t = Table::default();
    t.set_role("night", Some(set(&[VmPower, VmConsole]))).unwrap();
    t.tags.insert("web".into(), set(&[100, 102]));
    let owners = [
        Rights::from(access(Administrator, None)), Rights::from(access(Operator, Some(&[100, 101]))),
        one(&t, vec![grant("night", Over::All {})]), one(&t, vec![grant("administrator", tag("web")), grant("viewer", Over::Machines { machines: set(&[101]) })]),
        one(&t, vec![grant("user", Over::Network { network: "lan".into() })]),
    ];
    for owner in &owners {
        for limit in [access(Administrator, None), access(Operator, None), access(Viewer, None), access(Administrator, Some(&[100])), access(Operator, Some(&[101, 102, 999])), access(Viewer, Some(&[]))] {
            let r = owner.clone().within(&limit);
            assert!(!r.rules() || owner.rules() && limit == access(Administrator, None));
            for a in CATALOGUE {
                for what in [What::Node, What::Machine(100), What::Machine(101), What::Machine(102), What::Machine(999), What::Network("lan"), What::Location(None)] {
                    let may = r.may(a.permission, what);
                    assert!(!may || owner.may(a.permission, what), "{owner:?} {limit:?} {what:?}");
                    if let What::Machine(id) = what {
                        assert!(!may || limit.sees(id) && limit.role >= a.least || USE.contains(&a.permission), "{limit:?} {what:?} {:?}", a.permission);
                    }
                }
            }
        }
    }
    // One of its own machines, with the most it has there, and no further.
    let mixed = &owners[3];
    assert!(mixed.reaches(&access(Administrator, Some(&[100]))) && mixed.reaches(&access(Viewer, Some(&[100, 101]))));
    assert!(!mixed.reaches(&access(Administrator, Some(&[100, 101]))) && !mixed.reaches(&access(Viewer, None)) && !mixed.reaches(&access(Viewer, Some(&[103]))));
    assert!(!owners[1].reaches(&access(Administrator, Some(&[]))));
    assert!(!owners[4].reaches(&access(Viewer, Some(&[100]))));
}

#[test]
fn a_role_of_ones_own_gives_only_what_it_says() {
    let mut t = Table::default();
    t.set_role("night", Some(set(&[VmPower]))).unwrap();
    assert_eq!(t.roles["night"], set(&[VmView, VmPower]), "what is handled has to be seen");
    let over_web = one(&Table { tags: [("web".into(), set(&[100]))].into(), ..t.clone() }, vec![grant("night", tag("web"))]);
    assert!(over_web.may(VmPower, What::Machine(100)) && !over_web.may(VmPower, What::Machine(101)) && !over_web.may(VmConsole, What::Machine(100)));
    assert!(!over_web.pass(Viewer, None, What::Machine(100)), "a route that nobody declared");
    let all = one(&t, vec![grant("night", Over::All {})]);
    assert!(all.sees(999) && !all.everywhere() && !all.rules() && all.role_everywhere().is_none());
    // With every permission there is, it still does not decide what others may do.
    t.set_role("god", Some(CATALOGUE.iter().map(|a| a.permission).collect())).unwrap();
    let god = one(&t, vec![grant("god", Over::All {})]);
    assert!(god.everywhere() && !god.rules() && god.role_everywhere().is_none());
    // One about the node over a machine gives nothing of the node.
    t.set_role("auditor", Some(set(&[AuditView]))).unwrap();
    assert!(t.roles["auditor"].contains(&NodeView));
    let few = one(&t, vec![grant("auditor", Over::Machines { machines: set(&[100]) })]);
    assert!(!few.may(AuditView, What::Node) && !few.everywhere() && few.sees(100));
}

/// A line of the logs may be about any machine, and a package is run as root.
#[test]
fn some_machines_do_not_give_the_logs_and_no_role_of_ones_own_updates() {
    let mut t = Table::default();
    t.set_role("reader", Some(set(&[LogsView]))).unwrap();
    t.set_role("god", Some(CATALOGUE.iter().map(|a| a.permission).collect())).unwrap();
    for path in ["/logs", "/logs/report"] {
        assert_eq!(Permission::of("GET", path), Some(LogsView));
    }
    for over in [Over::Machines { machines: set(&[100]) }, Over::All {}] {
        let r = one(&t, vec![grant("reader", over.clone())]);
        assert_eq!((r.may(LogsView, What::Node), r.may(AuditView, What::Node)), (over == Over::All {}, false));
    }
    let god = one(&t, vec![grant("god", Over::All {})]);
    for (method, path, _) in RULES.iter().filter(|(_, p, _)| p.starts_with("/updates") || p.starts_with("/setup")) {
        assert_eq!(Permission::of(method, path), None, "{method} {path}");
        assert!(!god.pass(Administrator, None, What::Node));
    }
}

#[test]
fn networks_and_locations_are_given_one_by_one() {
    let mut t = Table::default();
    t.set_role("project", Some(set(&[VmConfigure]))).unwrap();
    let r = one(&t, vec![grant("project", Over::Machines { machines: set(&[100]) }), grant("user", Over::Network { network: "lab".into() }), grant("user", Over::Location { location: None })]);
    assert!(r.may(NetworkUse, What::Network("lab")) && !r.may(NetworkUse, What::Network("lan")) && !r.may(NetworkUse, What::Node));
    assert!(r.may(StorageUse, What::Location(None)) && !r.may(StorageUse, What::Location(Some("fast"))));
    // An administrator given over some machines gets no network with them; the access there was did.
    assert!(!one(&t, vec![grant("administrator", Over::Machines { machines: set(&[100]) })]).may(NetworkUse, What::Network("lan")));
    // The access there was did, and only for who could use it: neither the lower roles nor who has no machine.
    let was = |role, vms: &[u32]| Rights::from(access(role, Some(vms)));
    let uses = |r: &Rights| [What::Network("lan"), What::Node].map(|w| r.may(NetworkUse, w));
    assert_eq!(uses(&was(Administrator, &[100])), [true, true]);
    for r in [was(Viewer, &[100]), was(Operator, &[100]), was(Administrator, &[])] {
        assert_eq!(uses(&r), [false, false], "{r:?}");
    }
    let told = |r: &Rights| r.told(NetworkUse, What::Network("lan"));
    assert!(told(&was(Viewer, &[100])) && !told(&was(Administrator, &[])));
    // The pages take the role over everything as what it says.
    assert!(was(Administrator, &[100]).view().iter().all(|r| r["on"]["kind"] != "all" || r["role"] == USER));
    let limited = Rights::from(access(Administrator, None)).within(&access(Administrator, Some(&[100])));
    assert!(limited.view().iter().all(|r| r["on"]["kind"] != "all" || r["role"] == USER));
    // Creating machines on the whole node is using all of it.
    t.set_role("maker", Some(set(&[VmCreate]))).unwrap();
    assert!(one(&t, vec![grant("maker", Over::All {})]).may(StorageUse, What::Location(Some("fast"))));
    for (role, on) in [("viewer", Over::Network { network: "lan".into() }), ("project", Over::Location { location: None }), ("user", tag("web")), ("nobody", Over::All {}), ("viewer", tag("a/b")), ("user", Over::Network { network: "../x".into() })] {
        assert!(t.set_person("ana", vec![grant(role, on)], &people(&["ana"])).is_err(), "{role}");
    }
}

#[test]
fn a_tag_gives_nothing_until_it_is_accepted() {
    let users = people(&["ana"]);
    let mut t = Table::default();
    let tagged: Tagged = [("web".into(), set(&[100]))].into();
    t.set_person("ana", vec![grant("operator", tag("web"))], &users).unwrap();
    t.settle_tags(&tagged);
    let sees = |t: &Table, id| t.rights("ana", &Access::nothing()).sees(id);
    assert!(sees(&t, 100));
    // Another machine gets the tag, by whatever way: nothing is given.
    t.settle_tags(&[("web".into(), set(&[100, 101]))].into());
    assert!(!sees(&t, 101));
    t.accept(101, &["web".into(), "other".into()]);
    assert!(sees(&t, 101) && !t.tags.contains_key("other"));
    assert!(t.untag(101, &["other".into()]) && !sees(&t, 101));
    // A tag that nobody uses any more starts again from what has it then.
    t.set_person("ana", vec![], &users).unwrap();
    t.settle_tags(&tagged);
    assert!(t.tags.is_empty());
    t.set_person("ana", vec![grant("operator", tag("web")), grant("viewer", Over::Machines { machines: set(&[100]) })], &users).unwrap();
    t.settle_tags(&tagged);
    assert_eq!(t.who_names_vm(100), set(&["ana".to_string()]));
    t.forget_vm(100);
    assert!(!sees(&t, 100) && !t.names_vm(100));
}

#[test]
fn what_is_in_use_is_not_left_without_meaning() {
    let users = people(&["ana", "bea"]);
    let mut t = Table::default();
    for bad in ["viewer", "user", "administrator", "", "A", "a b", "../x"] {
        assert!(t.set_role(bad, Some(set(&[VmPower]))).is_err(), "{bad:?}");
    }
    assert!(t.set_role("x", Some(set(&[]))).is_err() && t.set_role("x", None).is_err());
    t.set_role("night", Some(set(&[VmPower, NetworkUse]))).unwrap();
    let group = |members: &[&str]| Some(GroupOfPeople { members: members.iter().map(|m| m.to_string()).collect(), grants: vec![grant("night", Over::Network { network: "lan".into() })] });
    assert!(t.set_group("ops", group(&["ana", "nobody"]), &users).is_err());
    t.set_group("ops", group(&["ana", "bea"]), &users).unwrap();
    assert!(t.set_role("night", None).unwrap_err().message.contains("group ops"));
    assert!(t.clone().set_role("night", Some(set(&[VmPower]))).is_err(), "it would give nothing over the network");
    t.forget_person("ana");
    assert_eq!(t.groups["ops"].members, set(&["bea".to_string()]));
    t.set_group("ops", None, &users).unwrap();
    t.set_role("night", None).unwrap();
}

#[test]
fn the_preview_says_who_gains_and_who_loses() {
    let mut users = people(&["ana", "bea", "off"]);
    users.get_mut("bea").unwrap().access = access(Operator, None);
    users.get_mut("off").unwrap().disabled = true;
    let old = Table::default();
    let mut new = old.clone();
    new.set_group("ops", Some(GroupOfPeople { members: set(&["ana".into(), "bea".into(), "off".into()]), grants: vec![grant("operator", tag("web"))] }), &users).unwrap();
    new.settle_tags(&[("web".into(), set(&[100, 102]))].into());
    let v = preview((&users, &old), (&users, &new), &[100, 101, 102]);
    assert_eq!(v.len(), 1, "bea had it already and the other is disabled: {v:?}");
    assert_eq!((&v[0]["user"], &v[0]["loses"], &v[0]["gains"][0]["on"]), (&json!("ana"), &json!([]), &json!({ "kind": "machines", "machines": [100, 102] })));
    assert!(v[0]["gains"][0]["permissions"].as_array().unwrap().contains(&json!("vm-console")));
    let mut next = users.clone();
    next.get_mut("bea").unwrap().access = access(Operator, Some(&[101]));
    let v = preview((&users, &new), (&next, &new), &[100, 101, 102]);
    assert_eq!((v.len(), &v[0]["loses"][0]["on"], &v[0]["loses"][0]["still"]), (1, &json!({ "kind": "all" }), &json!([100, 101, 102])), "one by her access and two by the group: {v:?}");
    next.get_mut("ana").unwrap().access = access(Administrator, None);
    assert_eq!(preview((&users, &new), (&next, &new), &[100])[0]["rules"], true);
}

#[test]
fn the_reason_is_the_one_that_decides() {
    let users = people(&["ana"]);
    let mut t = Table::default();
    t.set_role("night", Some(set(&[VmPower]))).unwrap();
    t.set_group("ops", Some(GroupOfPeople { members: set(&["ana".into()]), grants: vec![grant("night", tag("web"))] }), &users).unwrap();
    t.settle_tags(&[("web".into(), set(&[100]))].into());
    let rights = t.rights("ana", &Access::nothing());
    for what in [What::Node, What::Machine(100), What::Machine(101), What::Network("lan"), What::Location(None)] {
        for v in explain(&t, &rights, what) {
            let p: Permission = serde_json::from_value(v["permission"].clone()).unwrap();
            assert_eq!(v["allowed"], rights.may(p, what), "{v}");
            assert!(!v["roles"].as_array().unwrap().is_empty(), "somebody can be given it: {v}");
        }
    }
    let v = explain(&t, &rights, What::Machine(100)).into_iter().find(|v| v["permission"] == "vm-power").unwrap();
    assert_eq!((&v["because"][0]["group"], &v["because"][0]["role"], &v["because"][0]["on"]["tag"]), (&json!("ops"), &json!("night"), &json!("web")));
    let v = explain(&t, &rights, What::Machine(101)).into_iter().find(|v| v["permission"] == "vm-power").unwrap();
    assert_eq!((&v["allowed"], &v["elsewhere"], &v["roles"]), (&json!(false), &json!(true), &json!(["operator", "administrator", "night"])));
}

/// The pages only hide what the server refuses, so they have to call it the same.
#[test]
fn the_pages_name_permissions_that_exist() {
    let mut found = 0;
    for file in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/ui")).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|x| x == "js")) {
        let text = std::fs::read_to_string(&file).unwrap();
        let mut names: Vec<&str> = vec![];
        for (call, at) in [("everywhere(", 1), ("can(", 1), ("lacks(", 1), ("less(", 1), ("lessHere(", 1), ("may(", 0), ("acts(", 0)] {
            for rest in text.split(call).skip(1) {
                let args = rest.split([')', '{']).next().unwrap();
                names.extend(args.split(',').nth(at).and_then(|a| a.trim().strip_prefix('"')?.strip_suffix('"')));
            }
        }
        if let Some((_, map)) = text.split_once("const PERMISSION = {") {
            names.extend(map.split('}').next().unwrap().split('"').skip(1).step_by(2));
        }
        for n in names {
            found += 1;
            assert!(serde_json::from_value::<Permission>(json!(n)).is_ok(), "{}: {n}", file.display());
        }
    }
    assert!(found > 30, "{found}");
}
