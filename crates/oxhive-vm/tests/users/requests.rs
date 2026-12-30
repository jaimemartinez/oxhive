//! Asking for machines of the catalogue: who may, how many come out, and who decides.

use super::access::*;
use super::*;

/// A day that many days from now, in UTC.
fn day(n: i64) -> String {
    let z = jiff::tz::TimeZone::UTC.to_datetime(jiff::Timestamp::from_second(now() as i64 + n * 86400).unwrap());
    z.date().to_string()
}

fn card(approval: bool) -> Value {
    json!({ "name": "Web server", "about": "Debian with nginx", "template": 101, "sizes": [{ "name": "small", "cores": 1, "memory_mib": 64 }, { "name": "large", "cores": 4, "memory_mib": 128 }],
        "days": 30, "zone": "UTC", "projects": { "lab": { "network": "lan", "location": null, "approval": approval } } })
}

fn wish(name: &str) -> Value {
    json!({ "offer": "web", "project": "lab", "size": "small", "name": name, "until": day(10), "why": "a demo" })
}

impl Server {
    /// Machine 101 is the template. Ana and eve ask, and max approves. None of them can create or configure anything.
    async fn shop(approval: bool) -> (Self, [String; 3]) {
        let s = Self::new().await;
        assert_eq!((s.role("asker", json!(["vm-view", "vm-power", "vm-ask"])).await, s.role("boss", json!(["vm-approve"])).await), (204, 204));
        let who = [s.user("ana", "viewer", json!([])).await, s.user("eve", "viewer", json!([])).await, s.user("max", "viewer", json!([])).await];
        for (name, role) in [("ana", "asker"), ("eve", "asker"), ("max", "boss")] {
            assert_eq!(s.grants(name, json!([on_tag(role, "lab")])).await.0, 204);
        }
        assert_eq!(s.limits("lab", json!(3), json!(null), json!(null), json!(null)).await, 204);
        s.done(&s.admin, "PUT", "/vms/101/template", Some(json!({ "active": true }))).await;
        assert_eq!(s.call(&s.admin, "PUT", "/catalogue/web", Some(card(approval))).await, (StatusCode::NO_CONTENT, json!("")));
        (s, who)
    }

    async fn stages(&self, who: &str) -> Vec<String> {
        let all = self.get(who, "/requests").await["requests"].as_array().unwrap().clone();
        all.iter().map(|r| r["stage"]["state"].as_str().unwrap().to_string()).collect()
    }
}

#[tokio::test]
async fn a_card_gives_a_whole_machine_to_somebody_who_can_create_none() {
    let (s, [ana, _, max]) = Server::shop(false).await;
    let shown = s.get(&ana, "/catalogue").await;
    assert!(shown["offers"][0]["places"].is_null() && shown["offers"][0]["template"].is_null(), "where they go is for administrators: {shown}");
    assert_eq!(shown["offers"][0]["projects"], json!([{ "tag": "lab", "approval": false }]));
    assert_eq!(s.get(&max, "/catalogue").await["offers"], json!([]), "who approves does not ask");
    let price = s.call(&ana, "POST", "/requests/price", Some(json!({ "offer": "web", "project": "lab", "size": "small" }))).await.1;
    assert_eq!((&price["price"], &price["disk_gib"], &price["no_room"]), (&json!(null), &json!(1), &json!(null)), "without the module there is no price, and not zero");

    s.done(&ana, "POST", "/requests", Some(wish("mine-1"))).await;
    let id = s.sees(&ana).await[0];
    let vm = s.get(&s.admin, &format!("/vms/{id}")).await["settings"].clone();
    let c = &vm["networks"][0];
    assert_eq!((&vm["name"], &vm["tags"], &c["network"], &c["any_address"], &c["dhcp_server"]), (&json!("mine-1"), &json!(["lab"]), &json!("lan"), &json!(false), &json!(false)));
    assert_eq!(s.used("lab").await["machines"], 1);
    let all = s.get(&ana, "/requests").await;
    assert_eq!((&all["requests"][0]["stage"]["state"], &all["requests"][0]["machine"], &all["ends"][0]["vm"], &all["ends"][0]["end"]["date"]), (&json!("done"), &json!(id), &json!(id), &json!(day(10))));
    // The card gives a machine, and no permission.
    assert_eq!(s.status(&ana, "PUT", &format!("/vms/{id}"), Some(vm)).await, 403);
    assert_eq!(s.status(&ana, "DELETE", &format!("/vms/{id}"), None).await, 403);

    let changed = |k: &str, v: Value| { let mut w = wish("x"); w[k] = v; Some(w) };
    for (k, v, code) in [("until", json!(day(0)), 400), ("until", json!(day(40)), 400), ("size", json!("huge"), 400), ("project", json!("other"), 404), ("offer", json!("none"), 404), ("name", json!("a b"), 400), ("why", json!(" "), 400), ("key", json!("ssh-ed25519 x"), 400), ("cores", json!(64), 422)] {
        assert_eq!(s.status(&ana, "POST", "/requests", changed(k, v)).await, code, "{k}");
    }
    // Neither a token nor a longer time than the one of the card.
    let token = s.token(&s.admin, &s.admin_password, "t", "administrator", json!(null)).await.1["token"].as_str().unwrap().to_string();
    assert_eq!(s.status(&token, "POST", "/requests", Some(wish("x"))).await, 403);
    let longer = |d: i64| Some(json!({ "vm": id, "until": day(d), "why": "still at it" }));
    assert_eq!([s.status(&ana, "POST", "/requests/longer", longer(31)).await, s.status(&ana, "POST", "/requests/longer", longer(9)).await], [400, 400]);
    assert_eq!(s.status(&ana, "POST", "/requests/longer", longer(20)).await, 200);
    s.settled().await;
    assert_eq!(s.get(&ana, "/requests").await["ends"][0]["end"]["date"], day(20));
    // With the machine goes its end.
    s.done(&s.admin, "DELETE", &format!("/vms/{id}"), None).await;
    let all = s.get(&ana, "/requests").await;
    assert_eq!((&all["ends"], &all["requests"][0]["machine"]), (&json!([]), &json!(null)));
}

#[tokio::test]
async fn nobody_approves_their_own_and_a_yes_makes_one() {
    let (s, [ana, eve, max]) = Server::shop(true).await;
    // Whoever approves may also ask, and still not say yes to themselves.
    s.grants("max", json!([on_tag("boss", "lab"), on_tag("asker", "lab")])).await;
    let ask = async |who: &str, name: &str| {
        let (status, body) = s.call(who, "POST", "/requests", Some(wish(name))).await;
        assert!(status == 200 && body["waiting"] == true, "{body}");
        body["request"].as_str().unwrap().to_string()
    };
    let (one, own) = (ask(&ana, "one").await, ask(&max, "own").await);
    let approve = async |who: &str, id: &str| s.status(who, "POST", &format!("/requests/{id}/approve"), Some(json!({}))).await;
    assert_eq!([approve(&ana, &one).await, approve(&eve, &one).await, approve(&max, &own).await], [403, 403, 403]);
    assert_eq!((s.stages(&eve).await.len(), s.stages(&max).await.len()), (0, 2), "each one sees theirs, and what they decide");
    assert_eq!(s.get(&ana, "/requests").await["requests"][0]["waits_for"], json!(["admin", "max"]));
    assert_eq!(s.sees(&s.admin).await.len(), 2, "nothing was made yet");
    // Twice at once, and only one machine.
    let (a, b) = tokio::join!(approve(&max, &one), approve(&s.admin, &one));
    let mut both = [a, b];
    both.sort();
    assert_eq!(both, [202, 409]);
    s.settled().await;
    assert_eq!((s.sees(&ana).await.len(), approve(&max, &one).await), (1, 409));

    // No, with a reason that whoever asked reads. A late day is not approved, an earlier one is.
    let two = ask(&ana, "two").await;
    let say = async |id: &str, what: &str, body: Value| s.status(&max, "POST", &format!("/requests/{id}/{what}"), Some(body)).await;
    assert_eq!([say(&two, "refuse", json!({ "why": "" })).await, say(&two, "refuse", json!({ "why": "use the one of the team" })).await], [400, 204]);
    assert_eq!(s.get(&ana, "/requests").await["requests"].as_array().unwrap().iter().find(|r| r["id"] == two).unwrap()["stage"]["why"], "use the one of the team");
    let three = ask(&ana, "three").await;
    assert_eq!([say(&three, "approve", json!({ "until": day(11) })).await, say(&three, "approve", json!({ "until": day(3) })).await], [400, 202]);
    s.settled().await;
    let ends = s.get(&ana, "/requests").await["ends"].clone();
    assert_eq!((&ends[0]["name"], &ends[0]["end"]["date"]), (&json!("three"), &json!(day(3))));
    // Only whoever asked takes it back.
    let four = ask(&ana, "four").await;
    let back = async |who: &str| s.status(who, "DELETE", &format!("/requests/{four}"), None).await;
    assert_eq!([back(&eve).await, back(&ana).await, approve(&max, &four).await], [404, 204, 404]);
}

#[tokio::test]
async fn a_yes_does_not_outlive_what_it_was_said_about() {
    let (s, [ana, eve, max]) = Server::shop(true).await;
    let ask = async |who: &str, name: &str| s.call(who, "POST", "/requests", Some(wish(name))).await.1["request"].as_str().unwrap().to_string();
    let approve = async |id: &str| s.call(&max, "POST", &format!("/requests/{id}/approve"), Some(json!({}))).await;
    // The card says something else now.
    let old = ask(&ana, "old").await;
    let mut other = card(true);
    other["sizes"][0]["memory_mib"] = json!(96);
    let revision = s.get(&s.admin, "/catalogue").await["offers"][0]["revision"].as_str().unwrap().to_string();
    assert_eq!(s.status(&s.admin, "PUT", "/catalogue/web?revision=0", Some(other.clone())).await, 409, "somebody else changed it");
    assert_eq!(s.status(&s.admin, "PUT", &format!("/catalogue/web?revision={revision}"), Some(other)).await, 204);
    assert_eq!((approve(&old).await.0.as_u16(), s.stages(&ana).await), (409, vec!["lapsed".to_string()]));
    // She may not ask there any more, and eve is not a user.
    let (hers, his) = (ask(&ana, "hers").await, ask(&eve, "his").await);
    s.grants("ana", json!([])).await;
    assert_eq!(s.status(&s.admin, "DELETE", "/users/eve", None).await, 204);
    assert_eq!([approve(&hers).await.0.as_u16(), approve(&his).await.0.as_u16()], [409, 409]);
    s.user("eve", "viewer", json!([])).await;
    s.grants("eve", json!([on_tag("asker", "lab")])).await;
    let again = s.login("eve", PASSWORD).await;
    assert!(s.stages(&again).await.is_empty(), "somebody else with the same name asked for nothing");
    // The template is not what the administrator saw.
    let last = ask(&again, "last").await;
    s.done(&s.admin, "PUT", "/vms/101/template", Some(json!({ "active": false }))).await;
    s.set(&s.admin, 101, json!({ "memory_mib": 80 })).await;
    s.done(&s.admin, "PUT", "/vms/101/template", Some(json!({ "active": true }))).await;
    let (status, body) = approve(&last).await;
    assert!(status == 409 && body["error"].as_str().unwrap().contains("template was changed"), "{body}");
    assert_eq!((s.stages(&again).await, s.sees(&s.admin).await.len()), (vec!["waiting".to_string()], 2));
}

#[tokio::test]
async fn twelve_at_once_do_not_go_past_the_limits() {
    let (s, [ana, eve, max]) = Server::shop(true).await;
    let mut ids = vec![];
    for i in 0..12 {
        let r = s.call(if i % 2 == 0 { &ana } else { &eve }, "POST", "/requests", Some(wish(&format!("m{i}")))).await.1;
        ids.push(r["request"].as_str().unwrap().to_string());
    }
    let mut work = tokio::task::JoinSet::new();
    for id in ids {
        let (app, max) = (s.app.clone(), max.clone());
        work.spawn(async move { send(&app, 1, &max, "POST", &format!("/requests/{id}/approve"), Some(json!({}))).await.0.as_u16() });
    }
    let said = work.join_all().await;
    assert!(said.iter().all(|c| [202, 409].contains(c)), "{said:?}");
    s.settled().await;
    assert_eq!((s.sees(&ana).await.len(), s.used("lab").await["machines"].clone()), (3, json!(3)));
    let stages = s.stages(&max).await;
    assert_eq!((stages.iter().filter(|x| *x == "done").count(), stages.iter().filter(|x| *x == "making").count()), (3, 0), "{stages:?}");
}

#[tokio::test]
async fn what_was_being_made_when_it_ended_is_said_and_not_repeated() {
    let (s, [ana, ..]) = Server::shop(true).await;
    s.call(&ana, "POST", "/requests", Some(wish("one"))).await;
    let file = s.data.join("requests.json");
    let mut all: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    let id = all.as_object().unwrap().keys().next().unwrap().clone();
    all[&id]["now"] = json!({ "state": "making", "at": 1, "by": "max" });
    std::fs::write(&file, all.to_string()).unwrap();
    let (app, ..) = open(&s.data);
    let admin = send(&app, 5, "", "POST", "/login", Some(json!({ "user": "admin", "password": s.admin_password }))).await.2;
    let seen = send(&app, 5, &admin, "GET", "/requests", None).await.1;
    assert_eq!(seen["requests"][0]["stage"]["state"], "failed");
    assert_eq!(send(&app, 5, &admin, "POST", &format!("/requests/{id}/approve"), Some(json!({}))).await.0, 409);
    // Nobody decided for a week: it is not a yes.
    all[&id]["now"] = json!({ "state": "waiting" });
    all[&id]["asked"] = json!(now() - 8 * 86400);
    std::fs::write(&file, all.to_string()).unwrap();
    assert_eq!(send(&app, 5, &admin, "POST", &format!("/requests/{id}/approve"), Some(json!({}))).await.0, 409);
    // A damaged file approves nothing, and nobody loses what is in it.
    std::fs::write(&file, "{").unwrap();
    assert_eq!(send(&app, 5, &admin, "POST", &format!("/requests/{id}/approve"), Some(json!({}))).await.0, 409);
    assert_eq!(std::fs::read(&file).unwrap(), b"{");
}
