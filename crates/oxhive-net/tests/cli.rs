//! The executable, without touching the network.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const EXAMPLE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/example.json");

fn cli(args: &[&str]) -> (Option<i32>, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_oxhive-net")).args(args).stdin(Stdio::null()).output().unwrap();
    (o.status.code(), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
}

#[test]
fn explains_and_simulates_anywhere() {
    let (code, out) = cli(&["explain", "--file", EXAMPLE, "web-1", "db-1", "tcp/5432"]);
    assert!(code == Some(0) && out.starts_with("YES"), "{out}");
    let (code, out) = cli(&["explain", "--file", EXAMPLE, "db-1", "web-1", "tcp/22"]);
    assert!(code == Some(1) && out.starts_with("NO"), "{out}");
    let (code, out) = cli(&["simulate", "--file", EXAMPLE, "--node", "node-a"]);
    assert!(code == Some(0) && out.contains("link add name oxb-internal") && out.contains("not encrypted"), "{out}");
}

#[test]
fn a_group_with_a_machine_that_is_not_in_the_file_is_refused() {
    let dir = std::env::temp_dir().join(format!("oxhive-net-members-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("bad.json");
    std::fs::write(&file, std::fs::read_to_string(EXAMPLE).unwrap().replace(r#"["db-1"]"#, r#"["db-1", "db-9"]"#)).unwrap();
    for cmd in [&["validate"][..], &["simulate", "--node", "node-a"]] {
        let (code, out) = cli(&[cmd, &["--file", file.to_str().unwrap()]].concat());
        assert!(code == Some(2) && out.contains("Group db has \"db-9\""), "{out}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(not(target_os = "linux"))]
#[test]
fn applying_outside_linux_fails_clearly() {
    let dir = std::env::temp_dir().join(format!("oxhive-net-cli-{}", std::process::id()));
    for cmd in ["plan", "apply"] {
        let (code, out) = cli(&["--data", dir.to_str().unwrap(), cmd, "--file", EXAMPLE, "--node", "node-a"]);
        assert!(code == Some(2) && out.contains("only works on Linux"), "{out}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn supervised_server_answers_health_and_stops_with_stdin() {
    let dir = std::env::temp_dir().join(format!("oxhive-net-serve-{}", std::process::id()));
    let mut child = Command::new(env!("CARGO_BIN_EXE_oxhive-net"))
        .arg("--data")
        .arg(&dir)
        .args(["serve", "--node", "node-a", "--listen", "127.0.0.1:0", "--supervised"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.as_mut().unwrap()).read_line(&mut line).unwrap();
    let addr = line.split("http://").nth(1).unwrap().split_whitespace().next().unwrap().to_string();
    let request = |path: &str| {
        let mut s = TcpStream::connect(&addr).unwrap();
        write!(s, "GET {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n").unwrap();
        let mut r = String::new();
        s.read_to_string(&mut r).unwrap();
        r
    };
    assert!(request("/healthz").starts_with("HTTP/1.1 200"));
    assert!(request("/v1/plan").starts_with("HTTP/1.1 401"));
    let token = std::fs::read_to_string(dir.join("token")).unwrap();
    assert!(!line.contains(token.trim()), "the token is not shown");
    drop(child.stdin.take());
    let start = Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        if start.elapsed() > Duration::from_secs(10) {
            child.kill().unwrap();
            panic!("did not shut down");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(status.success());
    std::fs::remove_dir_all(dir).unwrap();
}
