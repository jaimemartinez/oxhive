//! Rules that wait for something to happen, over the API and with the real module of the alerts behind.

use super::*;
use oxhive_watch::config::Webhook;

fn rule(event: &str, how: &str, on: Value, then: Value) -> Value {
    json!({ "name": "Tell us", "on": on, "when": { "kind": "event", "event": event, "how": how }, "zone": "UTC", "then": then })
}

#[tokio::test]
async fn an_administrator_says_who_may_be_told_by_a_rule() {
    let s = Server::new().await;
    let ana = s.user("ana", "operator", json!([100])).await;
    let tell = |to: &str| rule("backup", "failed", json!({ "machines": [100] }), json!({ "what": "tell", "destination": to }));
    let list = s.get(&ana, "/actions").await;
    assert_eq!((&list["alerts"], &list["destinations"]), (&json!("absent"), &json!([])), "{list}");
    assert!(list["events"].as_array().unwrap().iter().any(|e| e["event"] == "sign_in_failed" && e["only_tells"] == true));

    let watch = s.watched().await;
    for name in ["team", "boss"] {
        let hook: Webhook = serde_json::from_value(json!({ "name": name, "url": "https://alerts.example.com/T0KEN", "secret_file": "none" })).unwrap();
        watch.engine().config.webhooks.push(hook);
    }
    assert_eq!(s.status(&ana, "POST", "/actions", Some(tell("team"))).await, 403);
    assert_eq!(s.status(&ana, "PUT", "/alerts/destinations/team/everyone", Some(json!({ "everyone": true }))).await, 403);
    assert_eq!(s.status(&s.admin, "PUT", "/alerts/destinations/team/everyone", Some(json!({ "everyone": true }))).await, 204);
    let list = s.get(&ana, "/actions").await;
    assert_eq!((&list["alerts"], &list["destinations"]), (&json!("ok"), &json!([{ "name": "team", "kind": "Webhook", "everyone": true }])), "without where it goes");
    assert_eq!(s.get(&s.admin, "/actions").await["destinations"].as_array().unwrap().len(), 2);
    assert_eq!([s.status(&ana, "POST", "/actions", Some(tell("boss"))).await, s.status(&s.admin, "POST", "/actions", Some(tell("nobody"))).await], [403, 400]);

    let (status, made) = s.call(&ana, "POST", "/actions", Some(tell("team"))).await;
    assert_eq!(status, 200, "{made}");
    let at = |what: &str| format!("/actions/{}{what}", made["id"].as_str().unwrap());
    let seen = s.get(&ana, "/actions").await["rules"][0].clone();
    assert_eq!((&seen["words"], &seen["over"], &seen["then"]["what"], &seen["times"]), (&json!("When a backup of mine fails, tell team"), &json!(false), &json!("tell"), &json!([])), "{seen}");
    // Trying it only sends a message, to that one alone.
    let (status, said) = s.call(&ana, "POST", &at("/try"), None).await;
    assert_eq!((status.as_u16(), &said["said"]), (200, &json!("team was told")), "{said}");
    let queued = |name: &str| watch.engine().delivery(name).1;
    assert_eq!((queued("team"), queued("boss")), (1, 0));
    let token = s.token(&ana, PASSWORD, "t", "operator", json!([100])).await.1["token"].as_str().unwrap().to_string();
    assert_eq!([s.status(&token, "POST", &at("/try"), None).await, s.status(&token, "PUT", &at(""), Some(tell("team"))).await, s.status(&token, "POST", "/actions", Some(tell("team"))).await], [403; 3]);

    // One that touches a machine is not tried, and what anybody can cause never touches one.
    let (_, start) = s.call(&ana, "POST", "/actions", Some(rule("shut_down", "ok", json!({ "machines": [100] }), json!({ "what": "start" })))).await;
    assert_eq!(s.status(&ana, "POST", &format!("/actions/{}/try", start["id"].as_str().unwrap()), None).await, 400);
    assert_eq!(s.status(&s.admin, "POST", "/actions", Some(rule("sign_in_failed", "happens", json!({ "all": true }), json!({ "what": "stop", "machine": 100 })))).await, 400);
    let record = s.get(&s.admin, "/audit?limit=200").await.to_string();
    assert!(record.contains("rule.tell") && record.contains("alert.destination_share") && !record.contains("T0KEN") && !record.contains("S3CRET"), "{record}");
    // It is taken back: the rule stays and may not tell.
    assert_eq!(s.status(&s.admin, "PUT", "/alerts/destinations/team/everyone", Some(json!({ "everyone": false }))).await, 204);
    let (status, why) = s.call(&ana, "POST", &at("/try"), None).await;
    assert!(status == 502 && why["error"].as_str().unwrap().contains("may not use"), "{status} {why}");
}
