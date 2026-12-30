//! Who may give the orders of `oxhive-ha`, and what everybody else gets.

use axum::{Router, body::{Body, to_bytes}, extract::connect_info::MockConnectInfo, http::Request};
use oxhive_vm::{api, auth, manager::Manager, modules::Modules, qemu::Tools, tasks::Tasks};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::sync::Arc;
use tower::ServiceExt;

async fn ask(app: &Router, from: &str, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> (u16, Value) {
    let mut r = Request::builder().method(method).uri(path).header("content-type", "application/json");
    for (k, v) in headers {
        r = r.header(*k, *v);
    }
    let from: SocketAddr = from.parse().unwrap();
    let res = app.clone().layer(MockConnectInfo(from)).oneshot(r.body(Body::from(body.to_string())).unwrap()).await.unwrap();
    let status = res.status().as_u16();
    (status, serde_json::from_slice(&to_bytes(res.into_body(), 1 << 20).await.unwrap()).unwrap_or_default())
}

#[tokio::test]
async fn only_the_module_of_this_computer_gives_orders() {
    let data = std::env::temp_dir().join(format!("oxhive-ha-api-{}", auth::random_hex(6).unwrap()));
    std::fs::create_dir_all(data.join("ha")).unwrap();
    let (auth, password) = auth::Auth::load(&data).unwrap();
    let manager = Manager::new(data.clone(), data.join("backups"), Tools::find(None).unwrap(), vec!["tcg".into()]).unwrap();
    let settings = serde_json::from_value(json!({ "name": "web", "cores": 2, "memory_mib": 64, "networks": [] })).unwrap();
    manager.create(Some(100), settings, vec![]).await.unwrap();
    let modules = Arc::new(Modules { cluster_dir: data.join("cluster"), supervisor: SocketAddr::from(([127, 0, 0, 1], 1)) });
    let app = api::router(api::App { manager: manager.clone(), tasks: Arc::new(Tasks::load(data.join("tasks.jsonl"))), auth: Arc::new(auth), modules });
    let (here, good) = ("127.0.0.1:9", ("authorization", "Bearer secret"));
    let list = async |from: &str, headers: &[(&str, &str)]| ask(&app, from, "GET", "/ha/machines", headers, "").await.0;

    // Without the module there is no token, and an empty one opens nothing.
    assert_eq!((list(here, &[good]).await, list(here, &[("authorization", "Bearer ")]).await), (401, 401));
    std::fs::write(data.join("ha/api.token"), "secret\n").unwrap();
    assert_eq!(list(here, &[good]).await, 503, "what was running has not been looked at yet");
    let follow = tokio::spawn(manager.clone().follow_shared());
    while list(here, &[good]).await == 503 {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!((list(here, &[]).await, list(here, &[("authorization", "Bearer other")]).await), (401, 401));
    // With the token, but from outside or through a browser or a proxy.
    assert_eq!(list("192.0.2.7:9", &[good]).await, 404);
    for h in [("origin", "http://x"), ("cookie", "a=b"), ("x-forwarded-for", "192.0.2.7"), ("sec-fetch-site", "same-origin")] {
        assert_eq!(list(here, &[good, h]).await, 404, "{h:?}");
    }
    let (_, v) = ask(&app, here, "GET", "/ha/machines", &[good], "").await;
    // What is given to this node for the cluster counts, if it was chosen.
    let given = async |mib: u64| ask(&app, here, "GET", &format!("/ha/machines?given_mib={mib}"), &[good], "").await.1["for_machines"].clone();
    assert!(v["for_machines"]["mib"].as_u64().unwrap() > 1 && v["for_machines"]["rest"].as_str().unwrap().starts_with("The rest is for the node itself"), "{v}");
    assert_eq!(given(1).await, json!({ "mib": 1, "rest": "It was given that much for the cluster" }));
    assert_eq!(manager.node()["for_machines"]["mib"], 1, "the same figure for everybody");
    assert_eq!(given(1 << 40).await, v["for_machines"]);
    let m = &v["machines"][0];
    assert!(v["now"].is_u64() && m["identity"].as_str().unwrap().len() == 32, "{v}");
    assert_eq!((&m["id"], &m["state"], &m["why"], &m["marked"], &m["epoch"]), (&json!(100), &json!("off"), &json!("idle"), &json!(false), &json!(0)));

    let order = async |what: &str, body: &str| ask(&app, here, "POST", &format!("/ha/machines/100/{what}"), &[good], body).await;
    assert_eq!(order("start", "{}").await.0, 422);
    assert_eq!(order("dance", "{}").await.0, 404);
    let (status, v) = order("start", r#"{"identity":"another","epoch":1,"until":1}"#).await;
    assert!(status == 409 && v["message"].is_string(), "{v}");
    if !cfg!(target_os = "linux") {
        assert!(order("extend", r#"{"epoch":1,"until":99999999999}"#).await.1["message"].as_str().unwrap().contains("only available on Linux"));
    }
    assert_eq!(order("stop", r#"{"epoch":4}"#).await, (200, json!({})));
    assert_eq!(order("stop", r#"{"epoch":3}"#).await.0, 409);

    // The session of a person opens nothing of this, and without the module the page says so.
    let login = json!({ "user": "admin", "password": password.unwrap() }).to_string();
    let r = Request::post("/api/login").header("x-oxhive", "1").header("content-type", "application/json").body(Body::from(login)).unwrap();
    let res = app.clone().layer(MockConnectInfo(here.parse::<SocketAddr>().unwrap())).oneshot(r).await.unwrap();
    let cookie = res.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_string();
    let session = [("cookie", cookie.as_str()), ("x-oxhive", "1")];
    assert_eq!(list(here, &session).await, 404);
    let (status, v) = ask(&app, here, "GET", "/api/ha", &session, "").await;
    assert_eq!((status, &v["ha"]["state"], &v["here"]["100"]["marked"]), (200, &json!("absent"), &json!(false)));
    assert!(v["here"]["100"]["alone"].as_str().unwrap().contains("no disks"));
    assert_eq!(v["missing"].is_null(), cfg!(target_os = "linux"));
    assert_eq!(ask(&app, here, "PUT", "/api/ha/machines/100", &session, "{}").await.0, 409);
    for (path, body) in [("places", ""), ("move", r#"{"to":2}"#), ("start-elsewhere", r#"{"node":2}"#), ("start-elsewhere", r#"{"node":2,"it_is_off_there":true}"#)] {
        let mut said = session.to_vec();
        said.push(("content-type", "application/json"));
        assert_eq!(ask(&app, here, "POST", &format!("/api/ha/machines/100/{path}"), &said, body).await.0, 409, "{path}");
    }
    assert_eq!(ask(&app, here, "DELETE", "/api/ha/machines/100/move", &session, "").await.0, 409);
    follow.abort();
    manager.disconnect().await;
    std::fs::remove_dir_all(&data).unwrap();
}
