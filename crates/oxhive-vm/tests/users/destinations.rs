//! Who may say who is told of the alerts, with the real module behind.

use super::*;
use oxhive_watch::{api::{Watch, notices_router, router}, config::Config, engine::Engine};

impl Server {
    /// Puts the module of the alerts behind.
    pub(super) async fn watched(&self) -> Arc<Watch> {
        let dir = self.data.join("watch");
        std::fs::create_dir_all(&dir).unwrap();
        let watch = Watch::open(Engine::new(Config::default(), false), dir.join("state.json"));
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        std::fs::write(dir.join("api.addr"), l.local_addr().unwrap().to_string()).unwrap();
        std::fs::write(dir.join("api.token"), "own").unwrap();
        std::fs::write(dir.join("notice.token"), "notices").unwrap();
        let app = router(watch.clone(), "own", "reader").merge(notices_router(watch.clone(), "notices"));
        tokio::spawn(async move { axum::serve(l, app).await });
        watch
    }
}

#[tokio::test]
async fn only_an_administrator_with_a_second_factor_says_who_is_told() {
    let s = Server::new().await;
    let new = |name: &str, proof: Value| Some(json!({ "destination": { "kind": "webhook", "name": name, "url": "http://127.0.0.1:1/T0KEN", "secret": "0123456789-S3CRET", "inside": true }, "proof": proof }));
    let add = async |who: &str, body: Option<Value>| s.call(who, "POST", "/alerts/destinations", body).await;
    // Even with the password of the administrator.
    let (status, why) = add(&s.admin, new("mine", json!({ "password": s.admin_password }))).await;
    assert!(status == 403 && why["error"].as_str().unwrap().contains("second factor"), "{status} {why}");
    let (_, token) = s.token(&s.admin, &s.admin_password, "robot", "administrator", json!(null)).await;
    let token = token["token"].as_str().unwrap();

    let (_, started) = s.call(&s.admin, "POST", "/account/totp", Some(json!({ "password": s.admin_password }))).await;
    let code = totp::code(started["secret"].as_str().unwrap(), totp::step(now())).unwrap();
    let (_, on) = s.call(&s.admin, "PUT", "/account/totp", Some(json!({ "code": code }))).await;
    let mut codes = on["recovery"].as_array().unwrap().iter();
    let mut proof = || json!({ "password": s.admin_password, "code": codes.next().unwrap() });
    assert_eq!(add(token, new("mine", proof())).await.0, 403, "not with a token");
    for bad in [json!({}), json!({ "password": s.admin_password }), json!({ "password": s.admin_password, "code": "000000" }), json!({ "password": "wrong", "code": "000000" })] {
        assert_eq!(add(&s.admin, new("mine", bad)).await.0, 403);
    }
    assert_eq!(add(&s.admin, new("mine", proof())).await.0, 404, "the module is not running");

    let watch = s.watched().await;

    let (status, reply) = add(&s.admin, new("mine", proof())).await;
    assert_eq!((status.as_u16(), reply), (200, json!({ "name": "mine", "target": "127.0.0.1" })));
    let (status, why) = add(&s.admin, new("mine", proof())).await;
    assert!(status == 400 && why["error"].as_str().unwrap().contains("already"), "{why}");
    let seen = s.get(&s.admin, "/alerts").await;
    assert_eq!((&seen["data"]["destinations"][0]["name"], &seen["data"]["destinations"][0]["page"], &seen["data"]["from_page"]), (&json!("mine"), &json!(true), &json!(true)));
    let record = s.get(&s.admin, "/audit?limit=200").await.to_string();
    assert!(record.contains("alert.destination_add") && record.contains("127.0.0.1"), "{record}");
    for text in [seen.to_string(), record, std::fs::read_to_string(s.data.join("tasks.jsonl")).unwrap()] {
        assert!(!text.contains("S3CRET") && !text.contains("T0KEN"), "{text}");
    }

    assert_eq!(s.status(token, "DELETE", "/alerts/destinations/mine", None).await, 403);
    assert_eq!(s.status(&s.admin, "DELETE", "/alerts/destinations/other", None).await, 404);
    assert_eq!(s.status(&s.admin, "DELETE", "/alerts/destinations/mine", None).await, 204);
    assert!(watch.engine().destinations().is_empty());
}
