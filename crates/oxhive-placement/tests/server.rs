use axum::body::Body;
use axum::http::{Request, StatusCode};
use oxhive_placement::api::{MAX_BODY, router};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use tower::ServiceExt;

async fn post(path: &str, body: impl Into<Body>) -> (StatusCode, Value) {
    let req = Request::post(path).header("content-type", "application/json").body(body.into()).unwrap();
    let r = router().oneshot(req).await.unwrap();
    let status = r.status();
    let bytes = axum::body::to_bytes(r.into_body(), usize::MAX).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

fn cluster() -> Value {
    json!({
        "nodes": [{ "id": "a", "cpu": 8, "memory_mib": 100 }, { "id": "b", "cpu": 8, "memory_mib": 100 }],
        "vms": [{ "id": 1, "cpu": 1, "memory_mib": 10, "intent": { "tolerate": { "failures": 1 } } }]
    })
}

#[tokio::test]
async fn endpoints_answer_and_validate() {
    let (s, r) = post("/v1/place", json!({ "cluster": cluster() }).to_string()).await;
    assert_eq!((s, &r["decisions"][0]["node"]), (StatusCode::OK, &json!("a")));
    let (s, r) = post("/v1/maintenance", json!({ "cluster": cluster(), "node": "a" }).to_string()).await;
    assert_eq!((s, &r["accepted"]), (StatusCode::OK, &json!(true)));
    let (s, r) = post("/v1/rebalance", json!({ "cluster": cluster() }).to_string()).await;
    assert_eq!((s, &r["complete"]), (StatusCode::OK, &json!(true)));

    let (s, r) = post("/v1/maintenance", json!({ "cluster": cluster(), "node": "z" }).to_string()).await;
    assert_eq!((s, &r["error"]), (StatusCode::UNPROCESSABLE_ENTITY, &json!("unknown node 'z'")));
    assert_eq!(post("/v1/place", "{").await.0, StatusCode::BAD_REQUEST);
    assert_eq!(post("/v1/place", vec![b' '; MAX_BODY + 1]).await.0, StatusCode::PAYLOAD_TOO_LARGE);
}

#[test]
fn supervised_server_stops_with_stdin() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_oxhive-placement"))
        .args(["serve", "--listen", "127.0.0.1:0", "--supervised"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
    let addr = line.trim().rsplit('/').next().unwrap();
    let mut s = std::net::TcpStream::connect(addr).unwrap();
    s.write_all(b"GET /healthz HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n").unwrap();
    let mut text = String::new();
    s.read_to_string(&mut text).unwrap();
    assert!(text.starts_with("HTTP/1.1 200"), "{text}");

    drop(child.stdin.take());
    let start = Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        if start.elapsed() > Duration::from_secs(10) {
            child.kill().unwrap();
            panic!("did not stop when stdin closed");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(status.success());
}

#[test]
fn works_as_a_filter_and_stays_local() {
    let bin = env!("CARGO_BIN_EXE_oxhive-placement");
    let mut child = Command::new(bin).arg("place").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(json!({ "cluster": cluster() }).to_string().as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    let r: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(r["decisions"][0]["placed"], json!(true));

    let out = Command::new(bin).args(["serve", "--listen", "0.0.0.0:0"]).output().unwrap();
    assert!(!out.status.success());
}
