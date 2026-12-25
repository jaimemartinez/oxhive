//! A machine whose server died, where nobody collects the processes that end: a container whose
//! first process is not an init, for example. With a real QEMU.
#![cfg(target_os = "linux")]

use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Server {
    process: Child,
    base: String,
    http: reqwest::Client,
    cookie: String,
}

/// Whatever happens, nothing stays behind.
struct Folder(PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        if let Some(pid) = qemu(&self.0) {
            // SAFETY: a signal to the QEMU of this test, or to nobody.
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn qemu(data: &Path) -> Option<i32> {
    let v: Value = serde_json::from_slice(&std::fs::read(data.join("vms/100/runtime.json")).ok()?).ok()?;
    v["pid"].as_i64().map(|p| p as i32)
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = (self.process.kill(), self.process.wait());
    }
}

impl Server {
    async fn start(data: &Path, password: &mut String) -> Self {
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let log = data.join("server.log");
        let process = Command::new(env!("CARGO_BIN_EXE_oxhive-vm"))
            .arg("--data").arg(data)
            .args(["serve", "--listen", &format!("127.0.0.1:{port}"), "--accel", &std::env::var("OXHIVE_TEST_ACCEL").unwrap_or("tcg".into())])
            .stdin(Stdio::null())
            .stdout(std::fs::File::create(&log).unwrap())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut s = Self { process, base: format!("http://127.0.0.1:{port}"), http: reqwest::Client::new(), cookie: String::new() };
        let begun = Instant::now();
        while s.http.get(format!("{}/healthz", s.base)).send().await.is_err() {
            assert!(begun.elapsed() < Duration::from_secs(30), "{}", std::fs::read_to_string(&log).unwrap());
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        if password.is_empty() {
            let said = std::fs::read_to_string(&log).unwrap();
            *password = said.split_once("Password: ").unwrap().1.split_whitespace().next().unwrap().into();
        }
        let r = s.send("POST", "/api/login", Some(json!({ "user": "admin", "password": password }))).await;
        s.cookie = r.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap().into();
        s
    }

    async fn send(&self, method: &str, path: &str, body: Option<Value>) -> reqwest::Response {
        let r = self.http.request(method.parse().unwrap(), format!("{}{path}", self.base)).header("x-oxhive", "1").header("cookie", &self.cookie);
        let r = match body { Some(b) => r.header("content-type", "application/json").body(b.to_string()), None => r };
        let r = r.send().await.unwrap();
        assert!(r.status().is_success(), "{path}: {}", r.status());
        r
    }

    async fn json(&self, method: &str, path: &str, body: Option<Value>) -> Value {
        serde_json::from_slice(&self.send(method, path, body).await.bytes().await.unwrap()).unwrap()
    }

    async fn task(&self, path: &str, body: Option<Value>) {
        let id = self.json("POST", path, body).await["task"].clone();
        for _ in 0..600 {
            let t = self.json("GET", &format!("/api/tasks/{id}"), None).await;
            match t["state"].as_str().unwrap() {
                "ok" => return,
                "error" => panic!("{path}: {}", t["message"]),
                _ => tokio::time::sleep(Duration::from_millis(100)).await,
            }
        }
        panic!("{path} does not finish");
    }

    async fn status(&self, wanted: &str) {
        let begun = Instant::now();
        while self.json("GET", "/api/vms/100", None).await["status"] != wanted {
            assert!(begun.elapsed() < Duration::from_secs(30), "it is never {wanted}");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
}

#[tokio::test]
async fn a_machine_that_nobody_collects_is_off_when_it_ends() {
    // What is left without a parent comes to this process, which does not collect it.
    // SAFETY: it only changes who gets them.
    assert_eq!(unsafe { libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) }, 0);
    let data = std::env::temp_dir().join(format!("oxhive-left-{}", std::process::id()));
    std::fs::create_dir_all(&data).unwrap();
    let data = Folder(data);
    let mut password = String::new();
    let zombie = |pid: i32| std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|s| s.rsplit_once(") ").unwrap().1.starts_with('Z'));

    let mut server = Server::start(&data.0, &mut password).await;
    let vm = json!({ "id": 100, "settings": { "name": "left", "cores": 1, "memory_mib": 64, "networks": [] }, "disks": [] });
    server.task("/api/vms", Some(vm)).await;
    // Once it is switched off, and once it ends by itself.
    for by_itself in [false, true] {
        server.task("/api/vms/100/power/start", None).await;
        let pid = qemu(&data.0).unwrap();
        // Without a chance to do anything, and at once another one in its place.
        drop(server);
        server = Server::start(&data.0, &mut password).await;
        server.status("running").await;
        if by_itself {
            // SAFETY: a signal to the QEMU of this test.
            unsafe { libc::kill(pid, libc::SIGTERM) };
        } else {
            server.task("/api/vms/100/power/stop", None).await;
        }
        server.status("stopped").await;
        assert!(zombie(pid), "somebody collected it, and this tried nothing");
    }
}
