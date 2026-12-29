//! The program itself, started when nothing more can be written: every file, also its log, refuses more bytes.
//! It is done with the limit of the size of files of the process, which needs neither root nor a drive.
#![cfg(target_os = "linux")]

use reqwest::{Client, Method, StatusCode};
use serde_json::{Value, json};
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Lab {
    dir: PathBuf,
    ports: (u16, u16),
    child: Option<Child>,
}

impl Drop for Lab {
    fn drop(&mut self) {
        if let Some(c) = &mut self.child {
            let _ = c.kill();
            let _ = c.wait();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

async fn until<T>(what: &str, seconds: u64, mut f: impl AsyncFnMut() -> Option<T>) -> T {
    let begun = Instant::now();
    loop {
        if let Some(v) = f().await {
            return v;
        }
        assert!(begun.elapsed() < Duration::from_secs(seconds), "not in time: {what}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

impl Lab {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("oxhive-full-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        for p in ["qemu-system-x86_64", "qemu-system-aarch64", "qemu-img"] {
            File::create(dir.join("bin").join(p)).unwrap();
        }
        Self { dir, ports: (free_port(), free_port()), child: None }
    }

    fn data(&self, file: &str) -> PathBuf {
        self.dir.join("data").join(file)
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.dir.join("log")).unwrap_or_default()
    }

    fn start(&mut self, full: bool) {
        // Only the soft limit, to give room again without starting it again.
        let first = if full { "trap '' XFSZ; ulimit -S -f 0; exec \"$0\" \"$@\"" } else { "exec \"$0\" \"$@\"" };
        let log = OpenOptions::new().create(true).append(true).open(self.dir.join("log")).unwrap();
        let mut c = Command::new("sh");
        c.args(["-c", first, env!("CARGO_BIN_EXE_oxhive-vm"), "--data"]).arg(self.dir.join("data")).args(["serve", "--supervised", "--qemu-dir"]).arg(self.dir.join("bin"));
        c.args(["--listen", &format!("127.0.0.1:{}", self.ports.0), "--https", &format!("127.0.0.1:{}", self.ports.1)]);
        self.child = Some(c.stdin(Stdio::piped()).stdout(log.try_clone().unwrap()).stderr(log).spawn().unwrap());
    }

    async fn stop(&mut self) {
        let mut c = self.child.take().unwrap();
        drop(c.stdin.take());
        until("it ends", 30, async || c.try_wait().unwrap()).await;
    }

    async fn ask(&self, method: Method, path: &str, cookie: &str, body: Value) -> Option<(StatusCode, String, String)> {
        let r = Client::new().request(method, format!("http://127.0.0.1:{}/api{path}", self.ports.0)).header("x-oxhive", "1").header("cookie", cookie).header("content-type", "application/json").body(body.to_string());
        let r = r.send().await.ok()?;
        let cookie = r.headers().get("set-cookie").and_then(|c| c.to_str().ok()?.split(';').next().map(String::from)).unwrap_or_default();
        Some((r.status(), cookie, r.text().await.ok()?))
    }

    /// Saves the settings of the machine, which is a task. Why not, if it is refused.
    async fn save(&self, cookie: &str, settings: &Value) -> Result<(), String> {
        let (s, _, text) = self.ask(Method::PUT, "/vms/100", cookie, settings.clone()).await.ok_or("no answer")?;
        if s != StatusCode::ACCEPTED {
            return if s.is_success() { Ok(()) } else { Err(text) };
        }
        let id = serde_json::from_str::<Value>(&text).unwrap()["task"].clone();
        let task = until("the task ends", 30, async || {
            let (_, _, t) = self.ask(Method::GET, &format!("/tasks/{id}"), cookie, Value::Null).await?;
            serde_json::from_str::<Value>(&t).ok().filter(|t| t["state"] == "ok" || t["state"] == "error")
        }).await;
        if task["state"] == "ok" { Ok(()) } else { Err(task.to_string()) }
    }

    async fn enter(&mut self, password: &str) -> String {
        until("it lets people in", 30, async || {
            if let Some(s) = self.child.as_mut().unwrap().try_wait().unwrap() {
                panic!("it ended with {s}: {}", std::fs::read_to_string(self.dir.join("log")).unwrap());
            }
            let (s, cookie, _) = self.ask(Method::POST, "/login", "", json!({ "user": "admin", "password": password })).await?;
            (s == 200).then_some(cookie)
        }).await
    }
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap()
}

#[tokio::test]
async fn it_starts_with_its_drive_full_and_lets_people_in() {
    let mut lab = Lab::new();
    lab.start(false);
    let password = until("the first password", 30, async || lab.log().split_once("Password: ").and_then(|(_, r)| Some(r.split_once('\n')?.0.trim().to_string()))).await;
    lab.enter(&password).await;
    lab.stop().await;
    let machine = json!({ "id": 100, "settings": { "name": "one", "cores": 1, "memory_mib": 64, "networks": [] }, "disks": [] }).to_string();
    std::fs::create_dir_all(lab.data("vms/100")).unwrap();
    std::fs::write(lab.data("vms/100/config.json"), &machine).unwrap();
    // The certificate is one of the things that are made when starting.
    std::fs::remove_dir_all(lab.data("tls")).unwrap();
    let said = lab.log();

    lab.start(true);
    let cookie = lab.enter(&password).await;
    assert_eq!(lab.log(), said, "its log is full too, or this proves nothing");
    let (s, _, vm) = lab.ask(Method::GET, "/vms/100", &cookie, Value::Null).await.unwrap();
    let vm: Value = serde_json::from_str(&vm).unwrap();
    assert!(s == 200 && vm["settings"]["name"] == "one", "{vm}");
    until("HTTPS answers with a certificate that is nowhere", 20, async || tokio::net::TcpStream::connect(("127.0.0.1", lab.ports.1)).await.ok()).await;
    assert!(!lab.data("tls/cert.pem").exists());
    // What has to be written is refused, and nothing changes.
    let mut other = vm["settings"].clone();
    other["name"] = json!("two");
    let why = lab.save(&cookie, &other).await.expect_err("it cannot be written");
    assert!(why.contains("File too large"), "for another reason: {why}");
    assert_eq!(read(&lab.data("vms/100/config.json")), machine);
    until("it says what is missing", 30, async || {
        let (_, _, t) = lab.ask(Method::GET, "/storage", &cookie, Value::Null).await?;
        t.contains("Nothing can be saved in the data folder").then_some(())
    }).await;

    // With room again, it goes on without starting again.
    let pid = lab.child.as_ref().unwrap().id().to_string();
    assert!(Command::new("prlimit").args(["--pid", &pid, "--fsize=unlimited"]).status().unwrap().success());
    until("the settings are saved", 30, async || lab.save(&cookie, &other).await.ok()).await;
    assert!(read(&lab.data("vms/100/config.json")).contains("two"));
    lab.stop().await;
}
