//! How the node should be: who may change it, and what is remembered.

use super::*;
#[path = "../common/keeper.rs"]
mod keeper;
use keeper::Keeper;

async fn with_keeper() -> (Server, Keeper) {
    let s = Server::new().await;
    let k = Keeper::start(&s.data.join("k.sock"));
    s.manager.use_keeper(s.data.join("k.sock"));
    (s, k)
}

fn change(proof: Value) -> Option<Value> {
    Some(json!({ "thing": "ssh", "points": ["ssh.password"], "sum": "abc", "proof": proof }))
}

#[tokio::test]
async fn it_takes_the_browser_and_the_second_factor() {
    let (s, k) = with_keeper().await;
    let (_, made) = s.token(&s.admin, &s.admin_password, "script", "administrator", json!(null)).await;
    let token = made["token"].as_str().unwrap();
    assert_eq!(s.get(token, "/setup").await["state"], "ok");
    assert_eq!(s.status(token, "POST", "/setup/make", change(json!({}))).await, 403, "not with a token");
    assert_eq!(s.status(&s.admin, "POST", "/setup/make", change(json!({}))).await, 200, "there is no second factor");

    let (_, started) = s.call(&s.admin, "POST", "/account/totp", Some(json!({ "password": s.admin_password }))).await;
    let secret = started["secret"].as_str().unwrap();
    let (_, on) = s.call(&s.admin, "PUT", "/account/totp", Some(json!({ "code": totp::code(secret, totp::step(now())).unwrap() }))).await;
    let code = on["recovery"][0].as_str().unwrap();
    for wrong in [json!({}), json!({ "code": "000000" }), json!({ "password": s.admin_password })] {
        assert_eq!(s.status(&s.admin, "POST", "/setup/make", change(wrong.clone())).await, 403, "{wrong}");
        assert_eq!(s.status(&s.admin, "POST", "/setup/back", Some(json!({ "thing": "ssh", "sum": "abc", "proof": wrong }))).await, 403);
    }
    assert_eq!(s.status(&s.admin, "POST", "/setup/make", change(json!({ "code": code }))).await, 200);
    assert_eq!(s.status(&s.admin, "POST", "/setup/make", change(json!({ "code": code }))).await, 403, "it was spent");
    // To confirm, being able to come back is the proof.
    assert_eq!(s.status(&s.admin, "POST", "/setup/confirm", Some(json!({ "id": "1" }))).await, 204);
    assert_eq!(k.did(), [("make".into(), "admin".into()), ("make".into(), "admin".into()), ("confirm".into(), "admin".to_string())]);
    assert_eq!(s.status(&s.admin, "POST", "/setup/show", Some(json!({ "thing": "../etc", "points": [] }))).await, 400);
}

#[tokio::test]
async fn what_is_kept_has_a_reason_and_an_end() {
    let (s, k) = with_keeper().await;
    let point = async || s.get(&s.admin, "/setup").await["points"][0].clone();
    let first = point().await;
    assert!(first["since"].is_u64() && first["kept"].is_null(), "{first}");
    let keep = async |id: &str, is: &str, reason: &str| s.status(&s.admin, "PUT", &format!("/setup/kept/{id}"), Some(json!({ "is": is, "reason": reason }))).await;
    assert_eq!((keep("ssh.password", "Possible", "  ").await, keep("ssh.other", "Possible", "r").await, keep("ssh.password", "No", "r").await), (400, 404, 409));
    assert_eq!(keep("ssh.password", "Possible", "the office copies its files").await, 204);
    assert_eq!((&point().await["kept"]["holds"], &point().await["kept"]["by"]), (&json!(true), &json!("admin")));
    // It is another thing now, so the reason of before does not cover it.
    *k.is.lock().unwrap() = "Worse".into();
    let define = |dns: Value| Some(json!({ "ntp": ["time.example.com"], "dns": dns, "ksm": null }));
    assert_eq!(s.status(&s.admin, "PUT", "/setup/definition", define(json!(["192.0.2.1"]))).await, 204);
    assert_eq!(point().await["kept"]["holds"], false);
    assert_eq!(k.asked.lock().unwrap().last().unwrap()["want"]["ntp"], json!(["time.example.com"]));
    assert_eq!(s.status(&s.admin, "PUT", "/setup/definition", define(json!(["0.0.0.0"]))).await, 400);
    assert_eq!((s.status(&s.admin, "DELETE", "/setup/kept/ssh.password", None).await, s.status(&s.admin, "DELETE", "/setup/kept/ssh.password", None).await), (204, 404));
}

#[tokio::test]
async fn a_node_without_it_goes_on() {
    let s = Server::new().await;
    s.manager.use_keeper(s.data.join("none/k.sock"));
    let v = s.get(&s.admin, "/setup").await;
    assert_eq!((&v["state"], &v["points"]), (&json!("absent"), &Value::Null));
    assert_eq!(s.status(&s.admin, "POST", "/setup/make", change(json!({}))).await, 409);
    assert_eq!(s.status(&s.admin, "GET", "/vms", None).await, 200);
}
