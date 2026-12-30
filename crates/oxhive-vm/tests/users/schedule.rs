//! Scheduled actions over the API: a rule outlives the session that makes it, so who asks matters.

use super::*;

fn rule(on: Value) -> Value {
    json!({ "name": "Office", "on": on, "when": { "kind": "between", "days": [1, 2, 3, 4, 5], "from": "08:00", "to": "20:00" }, "zone": "Europe/Madrid" })
}

#[tokio::test]
async fn a_rule_is_made_with_a_session_and_ends_with_its_owner() {
    let s = Server::new().await;
    let ana = s.user("ana", "operator", json!([100])).await;
    let eve = s.user("eve", "viewer", json!([100])).await;
    let bob = s.user("bob", "operator", json!([101])).await;
    let token = s.token(&ana, PASSWORD, "t", "operator", json!([100])).await.1["token"].as_str().unwrap().to_string();
    let on = || rule(json!({ "machines": [100] }));

    let (status, seen) = s.call(&ana, "POST", "/actions/preview", Some(json!({ "action": on() }))).await;
    assert_eq!((status.as_u16(), &seen["words"], seen["next"].as_array().unwrap().len()), (200, &json!("On from Monday to Friday at 08:00, off at 20:00"), 10), "{seen}");
    assert_eq!([s.status(&token, "POST", "/actions", Some(on())).await, s.status(&eve, "POST", "/actions", Some(on())).await, s.status(&bob, "POST", "/actions", Some(on())).await], [403, 403, 404]);
    let (status, made) = s.call(&ana, "POST", "/actions", Some(on())).await;
    assert_eq!(status, 200, "{made}");
    let at = |what: &str| format!("/actions/{}{what}", made["id"].as_str().unwrap());

    let list = s.get(&ana, "/actions").await;
    assert_eq!((&list["rules"][0]["owner"], &list["rules"][0]["machines"], &list["wrong"]), (&json!("ana"), &json!([100]), &json!(null)), "{list}");
    assert_eq!(s.get(&bob, "/actions").await["rules"], json!([]));
    assert_eq!(s.get(&eve, "/vms/100/actions").await["next"][0]["rule"], json!(null), "who only looks sees the hour");
    assert_eq!(s.status(&bob, "GET", "/vms/100/actions", None).await, 404);

    // With a token it can be stopped, and not go on.
    assert_eq!(s.status(&token, "POST", &at("/pause"), Some(json!({ "paused": true }))).await, 204);
    assert_eq!(s.status(&token, "POST", &at("/pause"), Some(json!({ "paused": false }))).await, 403);
    assert_eq!(s.status(&token, "PUT", &at(""), Some(on())).await, 403);
    assert_eq!(s.status(&eve, "DELETE", &at(""), None).await, 403);
    assert_eq!(s.status(&ana, "POST", &at("/pause"), Some(json!({ "paused": false }))).await, 204);

    // Their account goes, somebody gets the same name, and the rule stays without an owner.
    assert_eq!(s.status(&s.admin, "DELETE", "/users/ana", None).await, 204);
    s.user("ana", "operator", json!([100])).await;
    let left = s.get(&s.admin, "/actions").await;
    assert!(left["rules"][0]["owner"].is_null() && left["rules"][0]["stopped"].is_string(), "{left}");
    assert_eq!(s.status(&s.admin, "DELETE", &at(""), None).await, 204);
}
