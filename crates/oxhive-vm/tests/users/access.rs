//! Roles of one's own, groups and tags, as somebody who wants more than they were given.

use super::*;
use oxhive_vm::access::{CATALOGUE, Of};

impl Server {
    pub(super) async fn grants(&self, name: &str, grants: Value) -> (StatusCode, Value) {
        self.call(&self.admin, "PUT", &format!("/access/people/{name}"), Some(json!({ "grants": grants }))).await
    }

    pub(super) async fn role(&self, name: &str, permissions: Value) -> u16 {
        self.status(&self.admin, "PUT", &format!("/access/roles/{name}"), Some(json!({ "permissions": permissions }))).await
    }

    async fn group(&self, name: &str, members: Value, grants: Value) -> u16 {
        self.status(&self.admin, "PUT", &format!("/access/groups/{name}"), Some(json!({ "members": members, "grants": grants }))).await
    }

    /// Changes something of the settings of a machine, as `who`.
    pub(super) async fn set(&self, who: &str, vm: u32, change: Value) -> (StatusCode, Value) {
        let mut s = self.get(&self.admin, &format!("/vms/{vm}")).await["settings"].clone();
        s.as_object_mut().unwrap().extend(change.as_object().unwrap().clone());
        let (status, body) = self.call(who, "PUT", &format!("/vms/{vm}"), Some(s)).await;
        if status == 202 {
            while self.get(&self.admin, &format!("/tasks/{}", body["task"])).await["state"] == "running" {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
        (status, body)
    }

    pub(super) async fn sees(&self, who: &str) -> Vec<u64> {
        self.get(who, "/vms").await.as_array().unwrap().iter().map(|v| v["id"].as_u64().unwrap()).collect()
    }
}

pub(super) fn on_tag(role: &str, tag: &str) -> Value {
    json!({ "role": role, "on": { "kind": "tag", "tag": tag } })
}

fn over(role: &str, machines: Value) -> Value {
    json!({ "role": role, "on": { "kind": "machines", "machines": machines } })
}

#[tokio::test]
async fn a_tag_gives_access_only_when_whoever_decides_puts_it() {
    let s = Server::new().await;
    let ana = s.user("ana", "viewer", json!([])).await;
    let bob = s.user("bob", "administrator", json!([101])).await;
    let root = s.token(&s.admin, &s.admin_password, "root", "administrator", json!(null)).await.1["token"].as_str().unwrap().to_string();
    assert_eq!(s.set(&s.admin, 100, json!({ "tags": ["web"] })).await.0, 202);
    assert_eq!(s.group("ops", json!(["ana"]), json!([on_tag("operator", "web")])).await, 204);
    assert_eq!(s.sees(&ana).await, [100], "the session that was open too");
    assert_eq!(s.status(&ana, "POST", "/vms/100/snapshots", Some(json!({ "name": "x" }))).await, 202);
    assert_eq!(s.status(&ana, "DELETE", "/vms/100", None).await, 403);

    // Whoever may change a machine gives nobody access with that, and neither does a token that may do everything.
    for who in [&bob, &root] {
        assert_eq!(s.set(who, 101, json!({ "tags": ["web"] })).await.0, 202);
        assert_eq!((s.sees(&ana).await, s.status(&ana, "GET", "/vms/101", None).await), (vec![100], 404));
        // Saving something else over it is not accepting it.
        s.set(&s.admin, 101, json!({ "memory_mib": 65 })).await;
        assert_eq!(s.sees(&ana).await, [100]);
        s.set(who, 101, json!({ "tags": [] })).await;
    }
    s.set(&bob, 101, json!({ "tags": ["web"] })).await;
    let why = s.call(&s.admin, "POST", "/access/explain", Some(json!({ "user": "ana", "machine": 101 }))).await.1;
    assert_eq!(why["waiting"], json!(["web"]));
    let accept = |tag: &str, l: Value| Some(json!({ "tag": tag, "machines": l }));
    assert_eq!(s.status(&bob, "POST", "/access/tags", accept("web", json!([101]))).await, 403);
    assert_eq!(s.status(&root, "POST", "/access/tags", accept("web", json!([101]))).await, 403);
    assert_eq!(s.status(&s.admin, "POST", "/access/tags", accept("web", json!([999]))).await, 400);
    assert_eq!(s.status(&s.admin, "POST", "/access/tags", accept("other", json!([]))).await, 404);
    assert_eq!(s.status(&s.admin, "POST", "/access/tags", accept("web", json!([101]))).await, 204);
    assert_eq!(s.sees(&ana).await, [100, 101]);
    let whose = s.get(&s.admin, "/access").await["tags"][0]["accepted"].clone();
    assert_eq!((&whose[0]["machine"], &whose[1]["machine"], &whose[1]["by"]), (&json!(100), &json!(101), &whose[0]["by"]), "{whose}");
    assert!(whose[1]["node"].is_string() && !whose[1]["by"].as_str().unwrap().is_empty());
    // Taken away by anybody who may change it, at once, and putting it back is not enough.
    s.set(&bob, 101, json!({ "tags": [] })).await;
    assert_eq!(s.sees(&ana).await, [100]);
    s.set(&bob, 101, json!({ "tags": ["web"] })).await;
    assert_eq!(s.sees(&ana).await, [100]);
    // A copy brings the tag, not the access.
    s.done(&s.admin, "POST", "/vms/100/clone", Some(json!({ "name": "copy", "id": 102 }))).await;
    assert_eq!(s.sees(&ana).await, [100]);
    // Nor does the next machine with the same number.
    s.done(&s.admin, "DELETE", "/vms/100", None).await;
    let settings = json!({ "name": "next", "cores": 1, "memory_mib": 64, "network": { "mode": "none" }, "tags": ["web"] });
    s.done(&root, "POST", "/vms", Some(json!({ "id": 100, "settings": settings }))).await;
    assert_eq!(s.sees(&ana).await, [0; 0]);
    // It is the same after a restart.
    let (app, ..) = open(&s.data);
    let cookie = send(&app, 1, "", "POST", "/login", Some(json!({ "user": "ana", "password": PASSWORD }))).await.2;
    assert_eq!(send(&app, 1, &cookie, "GET", "/vms", None).await.1, json!([]));
}

/// By the access of the user, by a role over some machines, by that of a group and by a token.
#[tokio::test]
async fn access_to_some_machines_ends_with_each_one_and_does_not_come_back_with_its_number() {
    let s = Server::new().await;
    let marta = s.user("marta", "operator", json!([100, 101])).await;
    let (role, member) = (s.user("eva", "viewer", json!([])).await, s.user("bob", "viewer", json!([])).await);
    assert_eq!(s.grants("eva", json!([over("operator", json!([100, 101]))])).await.0, 204);
    assert_eq!(s.group("ops", json!(["bob"]), json!([over("operator", json!([100, 101]))])).await, 204);
    let token = async |who: &str, password: &str, name: &str| s.token(who, password, name, "operator", json!([100, 101])).await.1["token"].as_str().unwrap().to_string();
    // Those of whoever may see everything too: only the list of the token keeps the new one out.
    let (few, all) = (token(&marta, PASSWORD, "hers").await, token(&s.admin, &s.admin_password, "of-admin").await);
    let ways = [&marta, &role, &member, &few, &all];
    let see = async |list: &[u64], when: &str| {
        for (i, who) in ways.iter().enumerate() {
            assert_eq!(s.sees(who).await, list, "{when}: {i}");
            assert_eq!(s.status(who, "GET", "/vms/101", None).await, if list.contains(&101) { 200 } else { 404 }, "{when}: {i}");
        }
    };
    see(&[100, 101], "given").await;
    s.done(&s.admin, "POST", "/vms/101/backups", None).await;
    let backup = s.get(&s.admin, "/backups").await["items"][0]["id"].as_str().unwrap().to_string();

    s.done(&s.admin, "DELETE", "/vms/101", None).await;
    see(&[100], "deleted").await;
    let settings = json!({ "name": "next", "cores": 1, "memory_mib": 64, "network": { "mode": "none" } });
    s.done(&s.admin, "POST", "/vms", Some(json!({ "id": 101, "settings": settings }))).await;
    see(&[100], "a new one with its number").await;
    s.done(&s.admin, "DELETE", "/vms/101", None).await;
    // Oxhive does not give it back either: whoever restores it decides again who has it.
    s.done(&s.admin, "POST", &format!("/backups/{backup}/restore"), Some(json!({ "id": 101 }))).await;
    assert_eq!(s.get(&s.admin, "/vms/101").await["settings"]["name"], "secret");
    see(&[100], "the same one, restored with its number").await;

    // After a restart, with what is written.
    let (app, ..) = open(&s.data);
    for who in ["marta", "eva", "bob"] {
        let cookie = send(&app, 3, "", "POST", "/login", Some(json!({ "user": who, "password": PASSWORD }))).await.2;
        let seen = send(&app, 3, &cookie, "GET", "/vms", None).await.1;
        assert_eq!(seen.as_array().unwrap().iter().map(|v| v["id"].as_u64().unwrap()).collect::<Vec<_>>(), [100], "{who}");
    }
    for token in [&few, &all] {
        assert_eq!(send(&app, 3, token, "GET", "/vms/101", None).await.0, 404);
    }
}

/// Somebody with access to machine 101 in each of the ways: the user, a role, a group, a tag and two tokens.
async fn with_all_ways(s: &Server) -> [String; 2] {
    let marta = s.user("marta", "operator", json!([100, 101])).await;
    for name in ["eva", "bob", "tom"] {
        s.user(name, "viewer", json!([])).await;
    }
    assert_eq!(s.grants("eva", json!([over("operator", json!([100, 101]))])).await.0, 204);
    assert_eq!(s.group("ops", json!(["bob"]), json!([over("operator", json!([100, 101]))])).await, 204);
    assert_eq!(s.group("web", json!(["tom"]), json!([on_tag("operator", "web")])).await, 204);
    for id in [100, 101] {
        assert_eq!(s.set(&s.admin, id, json!({ "tags": ["web"] })).await.0, 202);
    }
    let token = async |who: &str, password: &str| s.token(who, password, "one", "operator", json!([100, 101])).await.1["token"].as_str().unwrap().to_string();
    [token(&marta, PASSWORD).await, token(&s.admin, &s.admin_password).await]
}

/// What each way sees, as after signing in again.
async fn by_each_way(app: &Router, tokens: &[String; 2], list: &[u64], when: &str) {
    let mut ways = tokens.to_vec();
    for name in ["marta", "eva", "bob", "tom"] {
        ways.push(send(app, 3, "", "POST", "/login", Some(json!({ "user": name, "password": PASSWORD }))).await.2);
    }
    for (i, who) in ways.iter().enumerate() {
        let seen = send(app, 3, who, "GET", "/vms", None).await.1;
        assert_eq!(seen.as_array().unwrap().iter().map(|v| v["id"].as_u64().unwrap()).collect::<Vec<_>>(), list, "{when}: {i}");
        assert_eq!(send(app, 3, who, "GET", "/vms/101", None).await.0 == 200, list.contains(&101), "{when}: {i}");
    }
}

impl Server {
    /// Another server over the same data, with the administrator inside.
    async fn again(&mut self) {
        (self.app, self.manager, _) = open(&self.data);
        self.admin = self.login("admin", &self.admin_password).await;
    }

    /// How a task ends.
    async fn ends(&self, path: &str, body: Value) -> Value {
        let (status, body) = self.call(&self.admin, "POST", path, Some(body)).await;
        assert_eq!(status, 202, "{path}: {body}");
        loop {
            let t = self.get(&self.admin, &format!("/tasks/{}", body["task"])).await;
            if t["state"] != "running" {
                return t;
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    }
}

/// Without tags: an administrator who creates it with one gives that access.
fn a_new_one() -> Value {
    json!({ "id": 101, "settings": { "name": "next", "cores": 1, "memory_mib": 64, "network": { "mode": "none" } } })
}

/// One test for each way, so that each one is seen to fail by itself.
async fn begins_with_nobody(how: &str) {
    let mut s = Server::new().await;
    let tokens = with_all_ways(&s).await;
    by_each_way(&s.app, &tokens, &[100, 101], how).await;
    s.done(&s.admin, "POST", "/vms/101/backups", None).await;
    let backup = s.get(&s.admin, "/backups").await["items"][0]["id"].as_str().unwrap().to_string();
    std::fs::remove_dir_all(s.data.join("vms/101")).unwrap();
    s.again().await;
    let (path, body) = match how {
        "create" => ("/vms".into(), a_new_one()),
        "clone" => ("/vms/100/clone".into(), json!({ "name": "next", "id": 101 })),
        "import" => {
            std::fs::write(s.data.join("import/small.raw"), vec![1; 1 << 20]).unwrap();
            ("/imports/small.raw".into(), json!({ "name": "next", "id": 101 }))
        }
        _ => (format!("/backups/{backup}/restore"), json!({ "id": 101 })),
    };
    s.done(&s.admin, "POST", &path, Some(body)).await;
    assert_eq!(s.status(&s.admin, "GET", "/vms/101", None).await, 200);
    by_each_way(&s.app, &tokens, &[100], how).await;
    s.again().await;
    by_each_way(&s.app, &tokens, &[100], &format!("{how}, after a restart")).await;
    // It is written down, with who had it.
    let log = s.get(&s.admin, "/audit?vm=101").await.to_string();
    assert!(["marta", "eva"].iter().all(|n| log.contains(n)), "{how}: {log}");
    // Whoever is given it now has it.
    assert_eq!(s.status(&s.admin, "PUT", "/users/marta", change("operator", json!([101]), false)).await, 204);
    let marta = s.login("marta", PASSWORD).await;
    assert_eq!(s.sees(&marta).await, [101]);
}

#[tokio::test]
async fn a_new_machine_starts_with_nobody_if_it_is_created() {
    begins_with_nobody("create").await;
}

#[tokio::test]
async fn a_new_machine_starts_with_nobody_if_it_is_a_clone() {
    begins_with_nobody("clone").await;
}

#[tokio::test]
async fn a_new_machine_starts_with_nobody_if_it_is_imported() {
    begins_with_nobody("import").await;
}

#[tokio::test]
async fn a_new_machine_starts_with_nobody_if_it_is_restored() {
    begins_with_nobody("restore").await;
}

#[tokio::test]
async fn without_an_empty_start_there_is_no_new_machine() {
    let mut s = Server::new().await;
    let tokens = with_all_ways(&s).await;
    std::fs::remove_dir_all(s.data.join("vms/101")).unwrap();
    s.again().await;
    // The file of the users cannot be written.
    let (file, kept) = (s.data.join("users.json"), s.data.join("kept.json"));
    std::fs::rename(&file, &kept).unwrap();
    std::fs::create_dir_all(file.join("x")).unwrap();
    for (path, body) in [("/vms", a_new_one()), ("/vms/100/clone", json!({ "name": "next", "id": 101 }))] {
        let t = s.ends(path, body).await;
        assert_eq!(t["state"], "error", "{path}: {t}");
        assert_eq!(s.status(&s.admin, "GET", "/vms/101", None).await, 404, "{path}");
        let left: Vec<_> = std::fs::read_dir(s.data.join("vms")).unwrap().map(|f| f.unwrap().file_name()).collect();
        assert_eq!(left, ["100"], "{path}");
    }
    std::fs::remove_dir_all(&file).unwrap();
    std::fs::rename(&kept, &file).unwrap();
    s.done(&s.admin, "POST", "/vms", Some(a_new_one())).await;
    by_each_way(&s.app, &tokens, &[100], "once it can be written").await;
}

/// A drive that is late, and a backup put back over its machine.
#[cfg(unix)]
#[tokio::test]
async fn a_machine_that_was_always_this_one_keeps_its_people() {
    let mut s = Server::new().await;
    let tokens = with_all_ways(&s).await;
    s.done(&s.admin, "POST", "/vms/101/backups", None).await;
    let backup = s.get(&s.admin, "/backups").await["items"][0]["id"].as_str().unwrap().to_string();
    s.done(&s.admin, "POST", &format!("/backups/{backup}/put-back"), Some(json!({}))).await;
    by_each_way(&s.app, &tokens, &[100, 101], "with its backup over it").await;

    let (dir, drive, away) = (s.data.join("vms/101"), s.data.join("drive"), s.data.join("away"));
    std::fs::rename(&dir, &drive).unwrap();
    std::os::unix::fs::symlink(&drive, &dir).unwrap();
    std::fs::rename(&drive, &away).unwrap();
    s.again().await;
    by_each_way(&s.app, &tokens, &[100], "with its drive away").await;
    // Its number is kept, asked for or not.
    let t = s.ends("/vms", a_new_one()).await;
    assert!(t["state"] == "error" && t["message"].as_str().unwrap().contains("already in use"), "{t}");
    let mut other = a_new_one();
    (other["id"], other["settings"]["tags"]) = (Value::Null, json!([]));
    s.done(&s.admin, "POST", "/vms", Some(other)).await;
    assert_eq!(s.sees(&s.admin).await, [100, 102]);
    std::fs::rename(&away, &drive).unwrap();
    s.again().await;
    by_each_way(&s.app, &tokens, &[100, 101], "with its drive back").await;
}

/// Two people changing the tags of a machine at the same time never leave access without the tag.
#[tokio::test]
async fn a_race_over_a_tag_leaves_nothing_behind() {
    let s = Server::new().await;
    let ana = s.user("ana", "viewer", json!([])).await;
    let bob = s.user("bob", "administrator", json!([100])).await;
    s.grants("ana", json!([on_tag("operator", "web")])).await;
    for _ in 0..25 {
        tokio::join!(s.set(&s.admin, 100, json!({ "tags": ["web"] })), s.set(&bob, 100, json!({ "tags": [] })), s.set(&bob, 100, json!({ "tags": ["other"] })));
        let tagged = s.get(&s.admin, "/vms/100").await["settings"]["tags"] == json!(["web"]);
        assert!(tagged || s.sees(&ana).await.is_empty(), "she sees it without the tag");
        s.set(&bob, 100, json!({ "tags": [] })).await;
    }
}

#[tokio::test]
async fn nobody_raises_their_own_role() {
    let s = Server::new().await;
    let all: Vec<_> = CATALOGUE.iter().map(|a| json!(a.permission)).collect();
    assert_eq!(s.role("god", json!(all)).await, 204);
    let god = s.user("god", "viewer", json!([])).await;
    assert_eq!(s.grants("god", json!([{ "role": "god", "on": { "kind": "all" } }])).await.0, 204);
    let few = s.user("few", "administrator", json!([100])).await;
    let root = s.token(&s.admin, &s.admin_password, "root", "administrator", json!(null)).await.1["token"].as_str().unwrap().to_string();
    assert_eq!(s.status(&god, "GET", "/audit", None).await, 200, "it is not that it has nothing");
    let before = std::fs::read(s.data.join("access.json")).unwrap();
    let everything = json!([{ "role": "administrator", "on": { "kind": "all" } }]);
    for (name, who) in [("god", &god), ("few", &few), ("admin", &root)] {
        for (method, path, body) in [
            ("PUT", format!("/access/people/{name}"), json!({ "grants": everything })),
            ("PUT", "/access/groups/mine".into(), json!({ "members": [name], "grants": everything })),
            ("PUT", "/access/roles/god".into(), json!({ "permissions": ["vm-view"] })),
            ("DELETE", "/access/roles/god".into(), json!(null)),
            ("PUT", format!("/users/{name}"), change("administrator", json!(null), false).unwrap()),
            ("POST", "/users".into(), json!({ "name": "x", "password": PASSWORD, "access": { "role": "administrator", "vms": null } })),
            ("POST", "/access/preview".into(), json!({ "person": { "name": name, "grants": everything } })),
            ("POST", "/access/explain".into(), json!({ "user": "admin" })),
            ("GET", "/access".into(), json!(null)),
        ] {
            assert_eq!(s.status(who, method, &path, (!body.is_null()).then_some(body)).await, 403, "{name} {method} {path}");
        }
        assert!(!s.get(who, "/me").await["rules"].as_bool().unwrap() || name == "admin");
    }
    assert_eq!(std::fs::read(s.data.join("access.json")).unwrap(), before);
    // A token of theirs is not more either, whatever it asks for.
    assert_eq!(s.token(&few, PASSWORD, "t", "viewer", json!(null)).await.0, 403);
    let t = s.token(&god, PASSWORD, "t", "administrator", json!(null)).await.1["token"].as_str().unwrap().to_string();
    assert_eq!(s.status(&t, "GET", "/users", None).await, 403);
    // The built-in ones are what they are.
    for name in ["viewer", "operator", "administrator", "user"] {
        assert_eq!(s.role(name, json!(["vm-delete"])).await, 409);
    }
    assert_eq!(s.role("x", json!(["users"])).await, 422);
}

#[tokio::test]
async fn what_is_taken_away_stops_at_once_everywhere() {
    let s = Server::new().await;
    s.role("night", json!(["vm-power", "vm-snapshot"])).await;
    let ana = s.user("ana", "viewer", json!([])).await;
    let snapshot = async |who: &str| s.status(who, "POST", "/vms/100/snapshots", Some(json!({ "name": "s" }))).await;
    assert_eq!(s.group("ops", json!(["ana"]), json!([over("night", json!([100]))])).await, 204);
    let token = s.token(&ana, PASSWORD, "t", "operator", json!([100])).await.1["token"].as_str().unwrap().to_string();
    assert_eq!(s.token(&ana, PASSWORD, "more", "administrator", json!([100])).await.0, 403);
    let screen = async |who: &str| s.status(who, "GET", "/vms/100/screen", None).await;
    assert!(snapshot(&ana).await == 202 && snapshot(&token).await == 202);
    assert_eq!((screen(&ana).await, screen(&token).await), (403, 403), "the token says operator, but its owner has no console");
    // The role gives less.
    assert_eq!(s.role("night", json!(["vm-power"])).await, 204);
    assert_eq!((snapshot(&ana).await, snapshot(&token).await), (403, 403));
    // The group no longer has her.
    assert_eq!(s.role("night", json!(["vm-power", "vm-snapshot"])).await, 204);
    assert_eq!(snapshot(&ana).await, 202);
    assert_eq!(s.group("ops", json!([]), json!([over("night", json!([100]))])).await, 204);
    assert_eq!((snapshot(&ana).await, snapshot(&token).await), (404, 404));
    // A role that is given is not deleted under anybody, and one that is not may be.
    assert_eq!(s.status(&s.admin, "DELETE", "/access/roles/night", None).await, 409);
    assert_eq!(s.status(&s.admin, "DELETE", "/access/groups/ops", None).await, 204);
    assert_eq!(s.status(&s.admin, "DELETE", "/access/roles/night", None).await, 204);
}

/// An action that starts or stops a machine besides its own work.
#[tokio::test]
async fn what_an_action_does_besides_asks_for_its_own_permission() {
    let s = Server::new().await;
    s.done(&s.admin, "POST", "/vms/100/backups", None).await;
    let backup = s.get(&s.admin, "/backups").await["items"].as_array().unwrap().iter().find(|b| b["vm"] == 100).unwrap()["id"].as_str().unwrap().to_string();
    let bob = s.user("bob", "viewer", json!([])).await;
    let own = ["vm-view", "vm-snapshot", "vm-put-back", "vm-restore", "node-view", "availability-manage"];
    let give = async |all: Vec<&str>| {
        assert_eq!(s.role("keeper", json!(all)).await, 204);
        assert_eq!(s.grants("bob", json!([{ "role": "keeper", "on": { "kind": "all" } }])).await.0, 204);
    };
    let both = [
        ("/vms/100/snapshots/s/rollback?memory=true".to_string(), json!({}), "/vms/100/snapshots/s/rollback".to_string(), json!({})),
        (format!("/backups/{backup}/put-back"), json!({ "start": true }), format!("/backups/{backup}/put-back"), json!({})),
        (format!("/backups/{backup}/run"), json!({}), format!("/backups/{backup}/restore"), json!({})),
        ("/ha/machines/100/move".into(), json!({ "to": 2, "restart": true }), "/ha/machines/100/move".into(), json!({ "to": 2 })),
        ("/ha/maintenance".into(), json!({ "plan": "x", "accept_stops": true }), "/ha/maintenance".into(), json!({ "plan": "x" })),
    ];
    let alone = [("/ha/machines/100/start-elsewhere", json!({ "node": 2, "it_is_off_there": true })), ("/ha/maintenance/2/restart", json!({ "machine": 100 }))];
    give(own.to_vec()).await;
    for (path, body, less, rest) in &both {
        let (status, said) = s.call(&bob, "POST", path, Some(body.clone())).await;
        assert!(status == 403 && said.to_string().contains("Start, stop and pause"), "{path}: {status} {said}");
        assert_ne!(s.status(&bob, "POST", less, Some(rest.clone())).await, 403, "{less}");
    }
    for (path, body) in &alone {
        assert_eq!(s.status(&bob, "POST", path, Some(body.clone())).await, 403, "{path}");
    }
    give([&own[..], &["vm-power"]].concat()).await;
    for (path, body) in both.iter().map(|b| (b.0.as_str(), &b.1)).chain(alone.iter().map(|a| (a.0, &a.1))) {
        assert_ne!(s.status(&bob, "POST", path, Some(body.clone())).await, 403, "{path}");
    }
}

#[tokio::test]
async fn another_person_with_the_same_name_inherits_nothing() {
    let s = Server::new().await;
    s.user("ana", "viewer", json!([])).await;
    assert_eq!(s.grants("nobody", json!([])).await.0, 404);
    assert_eq!(s.grants("ana", json!([over("administrator", json!([100]))])).await.0, 204);
    assert_eq!(s.group("ops", json!(["ana"]), json!([{ "role": "administrator", "on": { "kind": "all" } }])).await, 204);
    // What is given apart is not what keeps the door open.
    assert_eq!(s.status(&s.admin, "DELETE", "/users/admin", None).await, 409);
    assert_eq!(s.get(&s.admin, "/access").await["groups"]["ops"]["members"], json!(["ana"]));
    let ana = s.login("ana", PASSWORD).await;
    assert_eq!(s.status(&ana, "GET", "/users", None).await, 200, "an administrator by the group");
    assert_eq!(s.status(&s.admin, "DELETE", "/users/ana", None).await, 204);
    let ana = s.user("ana", "viewer", json!([])).await;
    assert_eq!((s.sees(&ana).await, s.status(&ana, "GET", "/users", None).await), (vec![], 403));
}

/// How the copies are kept is part of what is asked for, not of the name that was given.
#[tokio::test]
async fn a_location_kept_in_several_nodes_is_the_same_with_any_number_of_copies() {
    let s = Server::new().await;
    s.role("project", json!(["vm-configure"])).await;
    let ana = s.user("ana", "viewer", json!([])).await;
    s.grants("ana", json!([over("project", json!([100])), { "role": "user", "on": { "kind": "location", "location": "safe" } }])).await;
    let to = async |l: &str| s.status(&ana, "POST", "/vms/100/disks/0/move", Some(json!({ "location": l }))).await;
    assert_ne!((to("safe").await, to("safe:3/1").await), (403, 403));
    assert_ne!(to("safe:3/1").await, 403);
    assert_eq!((to("other:3/1").await, to("safest").await), (403, 403));

    // Whoever takes care of the locations does not make, change nor forget those of several nodes.
    s.role("keeper", json!(["storage-manage", "node-view"])).await;
    let bob = s.user("bob", "viewer", json!([])).await;
    s.grants("bob", json!([{ "role": "keeper", "on": { "kind": "all" } }])).await;
    assert_eq!((s.status(&bob, "GET", "/storage/replicated", None).await, s.status(&bob, "GET", "/storage/pools", None).await), (200, 200));
    for (method, path) in [("POST", "/storage/replicated"), ("DELETE", "/storage/replicated/safe"), ("DELETE", "/storage/replicated/safe/disks/one"), ("POST", "/storage/replicated/safe/disks/one/go-on"), ("GET", "/storage/replicated/safe/disks/one/aside/file"), ("POST", "/storage/replicated/safe/disks/one/aside/discard")] {
        assert_eq!(s.status(&bob, method, path, Some(json!({}))).await, 403, "{method} {path}");
        assert_ne!(s.status(&s.admin, method, path, Some(json!({}))).await, 403, "{method} {path}");
    }
}

#[tokio::test]
async fn networks_and_locations_that_were_not_given_cannot_be_used() {
    let s = Server::new().await;
    s.role("project", json!(["vm-configure"])).await;
    let ana = s.user("ana", "viewer", json!([])).await;
    s.grants("ana", json!([over("project", json!([100]))])).await;
    let nat = json!({ "networks": [{ "mode": "user" }] });
    let named = |n: &str| json!({ "networks": [{ "mode": "named", "network": n }] });
    assert_eq!(s.set(&ana, 100, json!({ "memory_mib": 80 })).await.0, 202);
    for bad in [nat.clone(), named("lan"), json!({ "networks": [{ "mode": "bridge", "bridge": "br0" }] })] {
        assert_eq!(s.set(&ana, 100, bad.clone()).await.0, 403, "{bad}");
    }
    // Settings that say nothing of the network ask for the NAT of a new machine: it is the same.
    let mut silent = s.get(&s.admin, "/vms/100").await["settings"].clone();
    silent.as_object_mut().unwrap().remove("networks");
    assert_eq!(s.status(&ana, "PUT", "/vms/100", Some(silent.clone())).await, 403);
    // Nor is one given by its name enough for it, and who had the machine as always goes on as always.
    let bob = s.user("bob", "administrator", json!([101])).await;
    silent["name"] = json!("theirs");
    s.done(&bob, "PUT", "/vms/101", Some(silent)).await;
    s.done(&bob, "POST", "/vms/101/disks", Some(json!({ "size_gib": 1 }))).await;
    let eve = s.user("eve", "viewer", json!([101])).await;
    assert_eq!(s.get(&eve, "/storage").await.as_array().unwrap().len(), 1, "she was told before");
    let disk = Some(json!({ "size_gib": 1 }));
    assert_eq!(s.status(&ana, "POST", "/vms/100/disks", disk.clone()).await, 403);
    assert_eq!(s.status(&ana, "POST", "/vms/100/disks/0/move", Some(json!({ "location": null }))).await, 403);
    assert_eq!(s.get(&ana, "/storage").await, json!([]), "nor are they told");
    let role = over("project", json!([100]));
    s.grants("ana", json!([role, { "role": "user", "on": { "kind": "network", "network": "lan" } }, { "role": "user", "on": { "kind": "location", "location": null } }])).await;
    assert_eq!(s.set(&ana, 100, named("lan")).await.0, 202);
    for bad in [nat, named("other"), json!({ "networks": [{ "mode": "named", "network": "lan", "any_address": true }] })] {
        assert_eq!(s.set(&ana, 100, bad.clone()).await.0, 403, "{bad}");
    }
    assert_eq!(s.status(&ana, "POST", "/vms/100/disks", disk.clone()).await, 202);
    assert_eq!(s.status(&ana, "POST", "/vms/100/disks", Some(json!({ "size_gib": 1, "location": "fast" }))).await, 403);
    // To see the whole node is not to be trusted with the protections of its networks.
    s.role("watcher", json!(["node-view"])).await;
    s.grants("ana", json!([role, { "role": "watcher", "on": { "kind": "all" } }, { "role": "user", "on": { "kind": "all" } }])).await;
    assert_eq!(s.set(&ana, 100, json!({ "networks": [{ "mode": "named", "network": "lan", "any_address": true }] })).await.0, 403);
    // The location has to be said, or it would be the data folder by mistake.
    assert_eq!(s.grants("ana", json!([{ "role": "user", "on": { "kind": "location" } }])).await.0, 422);
}

/// The page that explains it says what really happens, for each permission by itself.
#[tokio::test]
async fn what_is_explained_is_what_happens() {
    let s = Server::new().await;
    let ana = s.user("ana", "viewer", json!([])).await;
    for a in CATALOGUE.iter().filter(|a| !a.routes.is_empty()) {
        assert_eq!(s.role("one", json!([a.permission])).await, 204);
        for on in [json!({ "kind": "all" }), json!({ "kind": "machines", "machines": [100] })] {
            let (status, _) = s.grants("ana", json!([{ "role": "one", "on": on }])).await;
            if status != 204 {
                continue;
            }
            for vm in [100, 101] {
                let why = async |body: Value| s.call(&s.admin, "POST", "/access/explain", Some(body)).await.1["permissions"].as_array().unwrap().clone();
                let (here, node) = (why(json!({ "user": "ana", "machine": vm })).await, why(json!({ "user": "ana" })).await);
                for b in CATALOGUE.iter().filter(|b| matches!(b.of, Of::Machine | Of::Node)) {
                    let list = if b.of == Of::Machine { &here } else { &node };
                    let said = list.iter().find(|x| x["permission"] == json!(b.permission)).unwrap()["allowed"].as_bool().unwrap();
                    for (method, path) in b.routes {
                        // Those about no machine in particular show only what is seen.
                        if b.of == Of::Machine && !path.starts_with("/vms/{id}") || path.contains("/clone/cancel") {
                            continue;
                        }
                        let boxes = path.starts_with("/containers/{id}");
                        let url = path.replace("{id}", if boxes { "1000001" } else if !path.starts_with("/vms/") { "0" } else if vm == 100 { "100" } else { "101" }).replace("{index}", "0").replace(['{', '}'], "");
                        if (*method, *path) == ("DELETE", "/vms/{id}") && said {
                            continue;
                        }
                        let status = s.status(&ana, method, &url, (*method != "GET").then(|| json!("not what it expects"))).await;
                        let hidden = status == 404 && on["kind"] != "all" && (boxes || path.starts_with("/vms/{id}") && vm != 100);
                        assert_eq!(said, status != 403 && !hidden, "{:?} over {on}: {method} {url} {status}", a.permission);
                    }
                }
            }
        }
        s.grants("ana", json!([])).await;
    }
}

/// The administrator of one machine is told that they may replicate it and start it anyway, and only it.
#[tokio::test]
async fn the_administrator_of_one_machine_decides_about_its_other_site() {
    let s = Server::new().await;
    let sol = s.user("sol", "administrator", json!([100])).await;
    let said = async |vm: u32, p: &str| s.call(&s.admin, "POST", "/access/explain", Some(json!({ "user": "sol", "machine": vm }))).await.1["permissions"].as_array().unwrap().iter().find(|x| x["permission"] == p).unwrap()["allowed"].clone();
    for (p, method, path) in [("vm-replicate", "DELETE", "replica"), ("vm-start-anyway", "POST", "start-anyway")] {
        assert_eq!((said(100, p).await, said(101, p).await), (json!(true), json!(false)), "{p}");
        assert_ne!(s.status(&sol, method, &format!("/vms/100/{path}"), Some(json!({}))).await, 403, "{p}");
        assert_eq!(s.status(&sol, method, &format!("/vms/101/{path}"), Some(json!({}))).await, 404, "{p}");
    }
}

#[tokio::test]
async fn a_change_is_looked_at_first_and_is_the_one_that_was_seen() {
    let s = Server::new().await;
    s.user("ana", "viewer", json!([])).await;
    let grants = json!([over("operator", json!([100]))]);
    let preview = async || s.call(&s.admin, "POST", "/access/preview", Some(json!({ "person": { "name": "ana", "grants": grants } }))).await;
    let (status, seen) = preview().await;
    assert_eq!((status.as_u16(), &seen["people"][0]["user"], &seen["people"][0]["gains"][0]["on"]["machines"]), (200, &json!("ana"), &json!([100])));
    assert_eq!(s.get(&s.admin, "/access").await["people"], json!({}), "nothing was changed");
    // Another administrator changes something in between.
    s.role("other", json!(["vm-view"])).await;
    let save = async |seen: &Value| s.status(&s.admin, "PUT", "/access/people/ana", Some(json!({ "grants": grants, "seen": seen["seen"] }))).await;
    assert_eq!(save(&seen).await, 409);
    assert_eq!(save(&preview().await.1).await, 204);
    // The number of a machine that does not exist would be of the next one.
    assert_eq!(s.grants("ana", json!([over("viewer", json!([500]))])).await.0, 400);
    for bad in [json!({}), json!({ "role": { "name": "a", "permissions": null }, "group": { "name": "a", "to": null } })] {
        assert_eq!(s.status(&s.admin, "POST", "/access/preview", Some(bad)).await, 400);
    }
    let left_out = json!({ "group": { "name": "a" } });
    assert_eq!(s.status(&s.admin, "POST", "/access/preview", Some(left_out)).await, 422, "deleting has to be said");
}

#[tokio::test]
async fn a_damaged_file_gives_nothing_and_is_left_as_it_is() {
    let s = Server::new().await;
    s.user("ana", "viewer", json!([101])).await;
    s.grants("ana", json!([over("operator", json!([100]))])).await;
    let file = s.data.join("access.json");
    std::fs::write(&file, "{\"people\":").unwrap();
    let (app, _, _) = open(&s.data);
    let login = async |user: &str, password: &str| send(&app, 1, "", "POST", "/login", Some(json!({ "user": user, "password": password }))).await.2;
    let (ana, admin) = (login("ana", PASSWORD).await, login("admin", &s.admin_password).await);
    let vms = send(&app, 1, &ana, "GET", "/vms", None).await.1;
    assert_eq!(vms.as_array().unwrap().iter().map(|v| v["id"].clone()).collect::<Vec<_>>(), [101], "what her user says still counts");
    assert_eq!(send(&app, 1, &admin, "GET", "/access", None).await.1["damaged"], true);
    assert_eq!(send(&app, 1, &admin, "PUT", "/access/people/ana", Some(json!({ "grants": [] }))).await.0, 409);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "{\"people\":");
}

#[tokio::test]
async fn a_newer_permission_is_not_in_the_file_that_an_earlier_version_reads() {
    let s = Server::new().await;
    s.user("ana", "viewer", json!([])).await;
    assert_eq!(s.role("media", json!(["vm-console", "folder-share"])).await, 204);
    assert_eq!(s.group("ops", json!(["ana"]), json!([{ "role": "media", "on": { "kind": "all" } }])).await, 204);
    let (file, beside) = (s.data.join("access.json"), s.data.join("access-later.json"));
    let has = |f: &std::path::Path| std::fs::read_to_string(f).unwrap().contains("folder-share");
    assert!(!has(&file) && has(&beside));
    let look = async || {
        let (app, _, _) = open(&s.data);
        let login = async |user: &str, password: &str| send(&app, 1, "", "POST", "/login", Some(json!({ "user": user, "password": password }))).await.2;
        let (ana, admin) = (login("ana", PASSWORD).await, login("admin", &s.admin_password).await);
        let all = send(&app, 1, &admin, "GET", "/access", None).await.1;
        assert_eq!(send(&app, 1, &ana, "GET", "/vms/100", None).await.0, 200, "the rest of the role stays");
        (send(&app, 1, &ana, "GET", "/vms/100/folders", None).await.0 != 403, all["lost"].clone(), all["lost_unread"].clone())
    };
    assert_eq!(look().await, (true, json!([]), json!(false)));
    // An earlier version writes it again, even if it says the same.
    let v: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    std::fs::write(&file, serde_json::to_vec_pretty(&v).unwrap()).unwrap();
    assert_eq!(look().await, (false, json!([{ "role": "media", "permissions": ["Share folders of the node with machines"] }]), json!(false)));
    std::fs::write(&beside, "x").unwrap();
    assert_eq!(look().await, (false, json!([]), json!(true)));
}

impl Server {
    pub(super) async fn limits(&self, tag: &str, machines: Value, cores: Value, memory_mib: Value, disk_gib: Value) -> u16 {
        let limits = json!({ "machines": machines, "cores": cores, "memory_mib": memory_mib, "disk_gib": disk_gib });
        self.status(&self.admin, "PUT", &format!("/projects/{tag}"), Some(json!({ "limits": limits }))).await
    }

    /// Waits for everything that was accepted.
    pub(super) async fn settled(&self) {
        while self.get(&self.admin, "/tasks").await.as_array().unwrap().iter().any(|t| t["state"] == "running") {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    pub(super) async fn used(&self, tag: &str) -> Value {
        let all = self.get(&self.admin, "/projects").await;
        all.as_array().unwrap().iter().find(|p| p["tag"] == tag).unwrap()["used"].clone()
    }
}

fn machine(name: &str, cores: u32, disk_gib: u64, tags: Value) -> Option<Value> {
    let settings = json!({ "name": name, "cores": cores, "memory_mib": 64, "networks": [], "tags": tags });
    Some(json!({ "settings": settings, "disks": [{ "size_gib": disk_gib }] }))
}

/// Everything over the tag, and the data folder for the disks.
fn whole_project(tag: &str) -> Value {
    json!([on_tag("administrator", tag), { "role": "user", "on": { "kind": "location", "location": null } }])
}

#[tokio::test]
async fn somebody_creates_machines_only_inside_their_project() {
    let s = Server::new().await;
    let ana = s.user("ana", "viewer", json!([])).await;
    let eve = s.user("eve", "viewer", json!([])).await;
    s.set(&s.admin, 101, json!({ "tags": ["other"] })).await;
    s.grants("ana", whole_project("lab")).await;
    s.grants("eve", json!([on_tag("operator", "lab")])).await;
    let new = |who: &str, body: Option<Value>| { let (s, who) = (&s, who.to_string()); async move { s.call(&who, "POST", "/vms", body).await } };
    assert_eq!(new(&ana, machine("a", 1, 1, json!(["lab"]))).await.0, 403, "a tag without limits is not a project");
    assert_eq!(s.limits("lab", json!(null), json!(null), json!(null), json!(null)).await, 400);
    assert_eq!(s.status(&s.admin, "PUT", "/projects/lab", Some(json!({ "limits": { "machines": 1 } }))).await, 422, "what has no limit has to be said");
    assert_eq!(s.limits("lab", json!(3), json!(4), json!(null), json!(10)).await, 204);
    assert_eq!(s.limits("other", json!(9), json!(null), json!(null), json!(null)).await, 204);

    s.done(&ana, "POST", "/vms", machine("a", 1, 1, json!(["lab"]))).await;
    let mine = s.sees(&ana).await;
    assert_eq!(mine.len(), 1, "accepted from the start");
    assert_eq!(s.sees(&eve).await, mine);
    assert_eq!(s.used("lab").await, json!({ "machines": 1, "cores": 1, "memory_mib": 64, "disk_gib": 1 }));
    // Neither without the tag, nor in the project of others, nor with a number of their choice, nor with a role that does not include it.
    for tags in [json!([]), json!(["other"]), json!(["Lab"])] {
        let (status, body) = new(&ana, machine("b", 1, 1, tags)).await;
        assert_eq!((status.as_u16(), names(&body, 101)), (400, false), "{body}");
        assert!(!body.to_string().contains("other"), "it would tell that there is one");
    }
    let mut chosen = machine("b", 1, 1, json!(["lab"])).unwrap();
    for id in [101, 500] {
        chosen["id"] = json!(id);
        assert_eq!(new(&ana, Some(chosen.clone())).await.0, 403);
    }
    assert_eq!(new(&eve, machine("b", 1, 1, json!(["lab"]))).await.0, 403);
    // With two tags it is only in the one that is theirs.
    s.done(&ana, "POST", "/vms", machine("both", 1, 1, json!(["lab", "other"]))).await;
    assert_eq!((s.used("lab").await["machines"].clone(), s.used("other").await["machines"].clone()), (json!(2), json!(1)));
    // Networks and locations are still given apart.
    let mut nat = machine("c", 1, 1, json!(["lab"])).unwrap();
    nat["settings"]["networks"] = json!([{ "mode": "user" }]);
    assert_eq!(new(&ana, Some(nat)).await.0, 403);
    // What is seen, and by whom. The limits are not theirs to change.
    assert_eq!(s.get(&ana, "/projects").await.as_array().unwrap().iter().map(|p| (p["tag"].clone(), p["create"].clone())).collect::<Vec<_>>(), [(json!("lab"), json!(true))]);
    assert_eq!(s.get(&eve, "/projects").await[0]["create"], false);
    for (method, body) in [("PUT", Some(json!({ "limits": { "machines": 99, "cores": null, "memory_mib": null, "disk_gib": null } }))), ("DELETE", None)] {
        assert_eq!(s.status(&ana, method, "/projects/lab", body).await, 403);
    }
    // Importing, copying and restoring go on taking the whole node.
    for path in ["/imports/x".into(), format!("/vms/{}/clone", mine[0]), format!("/vms/{}/copies", mine[0]), "/backups/x/restore".into()] {
        assert_eq!(s.status(&ana, "POST", &path, Some(json!({ "name": "x" }))).await, 403, "{path}");
    }
    // A token of some machines makes no others; one of everything is more than she has.
    let t = s.token(&ana, PASSWORD, "t", "administrator", json!(mine)).await.1["token"].as_str().unwrap().to_string();
    assert_eq!(s.status(&t, "POST", "/vms", machine("d", 1, 1, json!(["lab"]))).await, 403);
    assert_eq!(s.get(&t, "/projects").await, json!([]));
    assert_eq!(s.token(&ana, PASSWORD, "all", "administrator", json!(null)).await.0, 403);
    // Without limits nobody creates there, and what there is stays.
    assert_eq!(s.status(&s.admin, "DELETE", "/projects/lab", None).await, 204);
    assert_eq!(new(&ana, machine("e", 1, 1, json!(["lab"]))).await.0, 403);
    assert_eq!(s.sees(&ana).await.len(), 2);
}

/// Whatever comes at once, the machines never have more than the limits.
#[tokio::test]
async fn a_race_does_not_go_past_the_limits() {
    let s = Server::new().await;
    let ana = s.user("ana", "viewer", json!([])).await;
    s.grants("ana", whole_project("lab")).await;
    s.limits("lab", json!(3), json!(8), json!(null), json!(12)).await;
    let bodies: Vec<_> = (0..12).map(|i| machine(&format!("m{i}"), 1, 1, json!(["lab"]))).collect();
    let all = futures_util::future::join_all(bodies.into_iter().map(|b| s.status(&ana, "POST", "/vms", b))).await;
    assert!(all.iter().all(|c| [202, 409].contains(c)), "{all:?}");
    s.settled().await;
    let mine = s.sees(&ana).await;
    assert_eq!((mine.len(), s.used("lab").await["machines"].clone()), (3, json!(3)));
    // Each one fits alone, and not all together.
    let grow: Vec<_> = mine.iter().flat_map(|id| [("disks", json!({ "size_gib": 4 })), ("disks/0/resize", json!({ "size_gib": 5 }))].map(|(p, b)| (format!("/vms/{id}/{p}"), b))).collect();
    futures_util::future::join_all(grow.iter().map(|(p, b)| s.status(&ana, "POST", p, Some(b.clone())))).await;
    let cores = futures_util::future::join_all(mine.iter().map(|id| s.set(&ana, *id as u32, json!({ "cores": 4 }))));
    cores.await;
    s.settled().await;
    let used = s.used("lab").await;
    assert_eq!((used["disk_gib"].as_u64(), used["cores"].as_u64()), (Some(11), Some(6)), "{used}: two of 4 GiB, and one of 4 cores");
}

#[tokio::test]
async fn nobody_takes_a_machine_out_of_its_project_or_past_its_limits() {
    let s = Server::new().await;
    let bob = s.user("bob", "administrator", json!([100])).await;
    s.set(&s.admin, 100, json!({ "tags": ["lab"] })).await;
    s.set(&s.admin, 101, json!({ "tags": ["lab"], "cores": 3 })).await;
    s.limits("lab", json!(2), json!(5), json!(null), json!(5)).await;
    // Also for who has the machine by the access of the user, and without telling what the others have.
    let (status, body) = s.set(&bob, 100, json!({ "cores": 3 })).await;
    assert_eq!((status.as_u16(), body["error"].as_str().unwrap()), (409, "This does not fit in the limits of the project of this machine"));
    assert_eq!(s.get(&bob, "/projects").await, json!([]));
    assert_eq!(s.set(&bob, 100, json!({ "tags": [] })).await.0, 403);
    assert_eq!(s.set(&bob, 100, json!({ "tags": ["x"], "cores": 3 })).await.0, 403);
    assert_eq!(s.set(&bob, 100, json!({ "tags": ["lab", "x"], "cores": 2 })).await.0, 202);
    // A disk that a snapshot can make large again counts as large.
    s.done(&bob, "POST", "/vms/100/snapshots", Some(json!({ "name": "small" }))).await;
    s.done(&bob, "POST", "/vms/100/disks/0/resize", Some(json!({ "size_gib": 4 }))).await;
    s.done(&bob, "POST", "/vms/100/snapshots", Some(json!({ "name": "large" }))).await;
    s.done(&bob, "POST", "/vms/100/snapshots/small/rollback", None).await;
    assert_eq!((s.get(&bob, "/vms/100").await["disks"][0]["size_gib"].clone(), s.used("lab").await["disk_gib"].clone()), (json!(1), json!(5)));
    assert_eq!(s.status(&bob, "POST", "/vms/100/disks", Some(json!({ "size_gib": 1 }))).await, 409);
    s.done(&bob, "POST", "/vms/100/snapshots/large/rollback", None).await;
    assert_eq!(s.used("lab").await["disk_gib"], 5);
    s.done(&bob, "POST", "/vms/100/snapshots/small/rollback", None).await;
    // Nothing of that is in what an earlier version has to read.
    let config: Value = serde_json::from_slice(&std::fs::read(s.data.join("vms/100/config.json")).unwrap()).unwrap();
    assert_eq!(config["disks"], json!([{ "size_gib": 1, "bus": "virtio" }]));
    for name in ["small", "large"] {
        s.done(&bob, "DELETE", &format!("/vms/100/snapshots/{name}"), None).await;
    }
    assert_eq!(s.used("lab").await["disk_gib"], 2);
    assert!(!s.data.join("vms/100/largest-disks.json").exists());
    // What cannot be counted is refused, without naming the machine of another.
    let file = s.data.join("vms/101/largest-disks.json");
    std::fs::write(&file, "[").unwrap();
    let (status, body) = s.call(&bob, "POST", "/vms/100/disks", Some(json!({ "size_gib": 1 }))).await;
    assert_eq!((status.as_u16(), names(&body, 101)), (409, false), "{body}");
    std::fs::remove_file(&file).unwrap();
    // Whoever has everything decides, and what is past the limits can still be made smaller.
    assert_eq!(s.set(&s.admin, 100, json!({ "cores": 6 })).await.0, 202);
    assert_eq!(s.set(&bob, 100, json!({ "cores": 7 })).await.0, 409);
    assert_eq!(s.set(&bob, 100, json!({ "cores": 5 })).await.0, 202);
    // One that is deleted leaves its place, and its number nothing.
    s.done(&bob, "DELETE", "/vms/100", None).await;
    assert_eq!(s.used("lab").await, json!({ "machines": 1, "cores": 3, "memory_mib": 64, "disk_gib": 1 }));
    assert_eq!(s.set(&s.admin, 101, json!({ "tags": [] })).await.0, 202);
    assert_eq!(s.used("lab").await["machines"], 0);
}

#[tokio::test]
async fn who_begins_to_create_is_shown_before_saving() {
    let s = Server::new().await;
    s.user("ana", "viewer", json!([])).await;
    s.grants("ana", whole_project("lab")).await;
    let limits = json!({ "machines": 1, "cores": null, "memory_mib": null, "disk_gib": null });
    let seen = s.call(&s.admin, "POST", "/access/preview", Some(json!({ "project": { "tag": "lab", "limits": limits } }))).await.1;
    assert_eq!(seen["people"], json!([{ "user": "ana", "gains": [{ "on": { "kind": "project", "tag": "lab" }, "permissions": ["vm-create"] }], "loses": [], "rules": null }]));
    let why = async || s.call(&s.admin, "POST", "/access/explain", Some(json!({ "user": "ana", "project": "lab" }))).await.1["permissions"][0].clone();
    assert_eq!(why().await["allowed"], false);
    assert_eq!(s.status(&s.admin, "PUT", "/projects/lab", Some(json!({ "limits": limits, "seen": seen["seen"] }))).await, 204);
    assert_eq!((why().await["permission"].clone(), why().await["allowed"].clone()), (json!("vm-create"), json!(true)));
}

#[tokio::test]
async fn a_backup_brings_nothing_that_was_not_given() {
    let s = Server::new().await;
    let bob = s.user("bob", "administrator", json!([100])).await;
    s.done(&bob, "POST", "/vms/100/backups", None).await;
    let small = s.get(&bob, "/backups").await["items"][0]["id"].as_str().unwrap().to_string();
    s.done(&bob, "POST", "/vms/100/disks/0/resize", Some(json!({ "size_gib": 3 }))).await;
    s.done(&bob, "POST", "/vms/100/backups", None).await;
    let large = s.get(&s.admin, "/backups").await["items"].as_array().unwrap().iter().find(|b| b["vm"] == 100 && b["id"] != small.as_str()).unwrap()["id"].as_str().unwrap().to_string();
    s.set(&s.admin, 100, json!({ "tags": ["lab"] })).await;
    assert_eq!(s.limits("lab", json!(null), json!(null), json!(null), json!(3)).await, 204);
    // What was set aside can come back, so it counts until somebody decides.
    s.done(&bob, "POST", &format!("/backups/{small}/put-back"), Some(json!({}))).await;
    assert_eq!((s.get(&bob, "/vms/100").await["disks"][0]["size_gib"].clone(), s.used("lab").await["disk_gib"].clone()), (json!(1), json!(3)));
    s.done(&bob, "POST", "/vms/100/restored/keep", None).await;
    assert_eq!(s.used("lab").await["disk_gib"], 1);
    s.limits("lab", json!(null), json!(null), json!(null), json!(2)).await;
    let back = format!("/backups/{large}/put-back");
    assert_eq!(s.status(&bob, "POST", &back, Some(json!({}))).await, 409);
    assert_eq!(s.status(&bob, "POST", &back, Some(json!({ "disks": [0] }))).await, 409);
    assert_eq!(s.get(&bob, "/vms/100").await["restored"], json!(null));
    s.done(&s.admin, "POST", &back, Some(json!({}))).await;
    s.done(&bob, "POST", "/vms/100/restored/back", None).await;
    assert_eq!(s.used("lab").await["disk_gib"], 1);

    // Each thing by itself: who makes the backups does not read them, and who reads them does not put them back.
    let ana = s.user("ana", "viewer", json!([])).await;
    let files = format!("/backups/{small}/files");
    let policy = json!({ "rule": null });
    for (permission, open) in [("vm-backup", [false, false, false]), ("vm-files", [true, false, false]), ("vm-put-back", [false, true, false]), ("vm-delete-backups", [false, false, true])] {
        assert_eq!(s.role("one", json!([permission])).await, 204);
        assert_eq!(s.grants("ana", json!([over("one", json!([100]))])).await.0, 204);
        let got = [
            s.status(&ana, "GET", &files, None).await != 403,
            s.status(&ana, "POST", "/vms/100/restored/keep", None).await != 403,
            s.status(&ana, "PUT", "/vms/100/backups/policy", Some(policy.clone())).await != 403,
        ];
        assert_eq!(got, open, "{permission}");
        s.settled().await;
    }
    // One of a machine that they do not see is not there.
    s.done(&s.admin, "POST", "/vms/101/backups", None).await;
    let hidden = s.get(&s.admin, "/backups").await["items"].as_array().unwrap().iter().find(|b| b["vm"] == 101).unwrap()["id"].as_str().unwrap().to_string();
    for (method, path) in [("GET", "files"), ("POST", "put-back"), ("PUT", "protection")] {
        assert_eq!(s.status(&ana, method, &format!("/backups/{hidden}/{path}"), (method != "GET").then(|| json!({ "days": 1 }))).await, 404, "{path}");
    }
}

#[tokio::test]
async fn an_isolated_machine_only_gets_back_the_networks_that_whoever_asks_may_use() {
    let s = Server::new().await;
    let settings = json!({ "name": "natted", "cores": 1, "memory_mib": 64, "networks": [{ "mode": "user" }] });
    s.done(&s.admin, "POST", "/vms", Some(json!({ "id": 102, "settings": settings, "disks": [] }))).await;
    // As a start without network from a backup leaves it.
    let (file, cards) = (s.data.join("vms/102/config.json"), s.get(&s.admin, "/vms/102").await["settings"]["networks"].clone());
    let mut config: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    (config["isolated"], config["settings"]["networks"]) = (cards, json!([]));
    std::fs::write(&file, config.to_string()).unwrap();
    s.role("project", json!(["vm-configure"])).await;
    s.user("ana", "viewer", json!([])).await;
    s.grants("ana", json!([over("project", json!([102]))])).await;
    let (app, ..) = open(&s.data);
    let enter = async |user: &str, password: &str| send(&app, 3, "", "POST", "/login", Some(json!({ "user": user, "password": password }))).await.2;
    let (ana, admin) = (enter("ana", PASSWORD).await, enter("admin", &s.admin_password).await);
    let connect = async |who: &str| send(&app, 3, who, "POST", "/vms/102/connect", None).await.0.as_u16();
    assert_eq!((connect(&ana).await, connect(&admin).await), (403, 204));
}

#[tokio::test]
async fn what_a_machine_gets_of_the_node_is_not_up_to_whoever_has_only_that_one() {
    let s = Server::new().await;
    s.role("project", json!(["vm-configure"])).await;
    s.role("planner", json!(["vm-view", "vm-configure", "vm-priority"])).await;
    let (ana, max, few) = (s.user("ana", "viewer", json!([])).await, s.user("max", "viewer", json!([])).await, s.user("few", "administrator", json!([100])).await);
    s.grants("ana", json!([over("project", json!([100]))])).await;
    // Over one machine it gives nothing, although the role says so.
    s.grants("max", json!([over("planner", json!([100]))])).await;
    let critical = json!({ "resources": { "importance": "critical" } });
    for who in [&ana, &max, &few] {
        let (status, body) = s.set(who, 100, critical.clone()).await;
        assert!(status == 403 && body["error"].as_str().unwrap().contains("importance"), "{body}");
        assert_eq!(s.set(who, 100, json!({ "resources": {} })).await.0, 202, "as it is");
    }
    s.settled().await;
    s.grants("max", json!([{ "role": "planner", "on": { "kind": "all" } }])).await;
    assert_eq!(s.set(&max, 100, critical).await.0, 202);
    s.settled().await;
    let now = async || s.get(&s.admin, "/vms/100").await["settings"].clone();
    assert_eq!(now().await["resources"], json!({ "importance": "critical" }));
    // Whoever changes the rest neither needs it nor takes it away, saying it or not.
    let mut said = now().await;
    said["memory_mib"] = json!(80);
    assert_eq!(s.status(&ana, "PUT", "/vms/100", Some(said.clone())).await, 202);
    said.as_object_mut().unwrap().remove("resources");
    said["memory_mib"] = json!(96);
    s.settled().await;
    assert_eq!(s.status(&ana, "PUT", "/vms/100", Some(said)).await, 202);
    s.settled().await;
    let after = now().await;
    assert_eq!((&after["memory_mib"], &after["resources"]["importance"]), (&json!(96), &json!("critical")));
    assert_eq!(s.set(&ana, 100, json!({ "resources": {} })).await.0, 403, "it is not theirs to lower either");
    assert_eq!(s.set(&max, 100, json!({ "resources": { "cpu_limit": 1 } })).await.0, 400);
    // Back to normal it is not written, so that an earlier version understands the machine.
    assert_eq!(s.set(&max, 100, json!({ "resources": {} })).await.0, 202);
    s.settled().await;
    assert!(now().await.get("resources").is_none());
}

#[tokio::test]
async fn a_copy_is_no_way_to_get_what_only_others_may_give() {
    let s = Server::new().await;
    s.role("copier", json!(["vm-view", "vm-clone", "vm-restore"])).await;
    let ana = s.user("ana", "viewer", json!([])).await;
    s.grants("ana", json!([{ "role": "copier", "on": { "kind": "all" } }])).await;
    let all = json!({ "importance": "critical", "cpu_share": 900, "cpu_limit": 50, "disk_limit": 5 });
    assert_eq!(s.set(&s.admin, 100, json!({ "resources": all })).await.0, 202);
    s.settled().await;
    s.done(&s.admin, "POST", "/vms/100/backups", None).await;
    let backup = s.get(&s.admin, "/backups").await["items"][0]["id"].as_str().unwrap().to_string();
    let less = json!({ "importance": "normal", "cpu_limit": 50, "disk_limit": 5 });
    // The number of the new one, and what the answer says of it.
    let make = async |who: &str, path: &str, id: u32| {
        s.done(who, "POST", path, Some(if path.contains("clone") { json!({ "name": format!("c{id}"), "id": id }) } else { json!({ "id": id, "new_address": true }) })).await;
        let said = s.get(who, "/tasks").await[0]["message"].clone();
        (s.get(&s.admin, &format!("/vms/{id}")).await["settings"]["resources"].clone(), said)
    };
    for (i, path) in ["/vms/100/clone".to_string(), format!("/backups/{backup}/restore")].iter().enumerate() {
        let id = 200 + 10 * i as u32;
        let (has, said) = make(&ana, path, id).await;
        assert_eq!(has, less, "{path}");
        assert!(said.as_str().is_some_and(|t| t.contains("normal importance") && t.contains(&id.to_string())), "{path}: {said}");
        assert_eq!(make(&s.admin, path, id + 1).await, (all.clone(), json!(null)), "{path}");
    }
    assert_eq!(s.get(&s.admin, "/vms/100").await["settings"]["resources"], all, "the original goes on as it was");
    // What gives it less than a normal machine is no favour.
    let few = json!({ "importance": "background", "cpu_limit": 20 });
    assert_eq!(s.set(&s.admin, 100, json!({ "resources": few })).await.0, 202);
    s.settled().await;
    assert_eq!(make(&ana, "/vms/100/clone", 230).await, (few, json!(null)));
}

/// Each way there is to get a card, for somebody who has everything over a project and nothing else.
#[tokio::test]
async fn a_project_does_not_give_cards_without_protection() {
    let s = Server::new().await;
    let ana = s.user("ana", "viewer", json!([])).await;
    let mut all = whole_project("lab");
    all.as_array_mut().unwrap().push(json!({ "role": "user", "on": { "kind": "network", "network": "lan" } }));
    s.grants("ana", all).await;
    assert_eq!(s.limits("lab", json!(9), json!(null), json!(null), json!(null)).await, 204);
    let named = |more: Value| { let mut c = json!({ "mode": "named", "network": "lan" }); c.as_object_mut().unwrap().extend(more.as_object().unwrap().clone()); json!([c]) };
    let made = |cards: Value| { let mut m = machine("a", 1, 1, json!(["lab"])).unwrap(); m["settings"]["networks"] = cards; m };
    s.done(&ana, "POST", "/vms", Some(made(named(json!({}))))).await;
    let id = s.sees(&ana).await[0];
    let now = s.get(&ana, &format!("/vms/{id}")).await["settings"].clone();
    let wrong = [named(json!({ "addresses": ["192.0.2.9"] })), named(json!({ "any_address": true })), named(json!({ "dhcp_server": true })), named(json!({ "network": "other" })), json!([{ "mode": "user" }]), json!([{ "mode": "bridge", "bridge": "br0" }])];
    for cards in &wrong {
        assert_eq!(s.status(&ana, "POST", "/vms", Some(made(cards.clone()))).await, 403, "new, {cards}");
        let mut then = now.clone();
        then["networks"] = cards.clone();
        for path in ["", "?at=now", "?at=next-start"] {
            assert_eq!(s.status(&ana, "PUT", &format!("/vms/{id}{path}"), Some(then.clone())).await, 403, "{path}, {cards}");
        }
        assert_eq!(s.status(&ana, "POST", &format!("/vms/{id}/changes/check"), Some(then)).await, 403, "{cards}");
    }
    // What a change refuses, a new one too.
    for (what, value, why) in [("resources", json!({ "cpu_share": 900 }), 403), ("folders", json!([{ "name": "x" }]), 400)] {
        let mut m = made(named(json!({})));
        m["settings"][what] = value;
        assert_eq!(s.status(&ana, "POST", "/vms", Some(m)).await, why, "{what}");
    }
    // What makes one from something else takes the whole node.
    s.done(&ana, "POST", &format!("/vms/{id}/backups"), None).await;
    let b = s.get(&ana, "/backups").await["items"][0]["id"].as_str().unwrap().to_string();
    let boxed = json!({ "image": "x", "settings": { "name": "c", "cpu": 100, "memory_mib": 64, "disk_gib": 1, "networks": named(json!({ "address": "192.0.2.9" })) } });
    for (path, body) in [
        (format!("/vms/{id}/clone"), json!({ "name": "x" })), (format!("/vms/{id}/clone"), json!({ "name": "x", "linked": true })), (format!("/vms/{id}/copies"), json!({ "name": "x" })), ("/imports/x.ova".into(), json!({})),
        (format!("/backups/{b}/restore"), json!({})), (format!("/backups/{b}/run"), json!({ "isolated": true })), (format!("/backups/copy/{b}/restore"), json!({})), (format!("/backups/{b}/trial"), json!({})),
        (format!("/vms/{id}/migrate"), json!({})), ("/containers".into(), boxed),
    ] {
        assert_eq!(s.status(&ana, "POST", &path, Some(body)).await, 403, "{path}");
    }
    // Over their own machine only the disks come back.
    s.done(&ana, "POST", &format!("/backups/{b}/put-back"), Some(json!({}))).await;
    assert_eq!(s.get(&ana, &format!("/vms/{id}")).await["settings"]["networks"], now["networks"]);
    assert_eq!(s.sees(&ana).await.len(), 1);
    // Whoever has the node does all of them, and what they turned off may be kept.
    let mut then = now.clone();
    then["networks"] = wrong[1].clone();
    s.done(&s.admin, "PUT", &format!("/vms/{id}"), Some(then.clone())).await;
    then["cores"] = json!(2);
    s.done(&ana, "PUT", &format!("/vms/{id}"), Some(then)).await;
}
