//! Three real processes on loopback, driven only through the command line and the API.

use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

fn binary() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_oxhive-cluster"));
    c.env_remove("OXHIVE_CLUSTER_DATA");
    c
}

struct Process {
    dir: PathBuf,
    child: Option<Child>,
}

impl Drop for Process {
    fn drop(&mut self) {
        self.kill();
    }
}

fn wait_until(what: &str, mut f: impl FnMut() -> bool) {
    let t = Instant::now();
    while !f() {
        assert!(t.elapsed() < Duration::from_secs(20), "not met in time: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

impl Process {
    fn create(root: &Path, name: &str, invite: Option<&str>) -> (Self, Output) {
        let dir = root.join(name);
        // Port that is free right now, picked by the system.
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let mut c = binary();
        c.arg("--data").arg(&dir);
        match invite {
            None => c.arg("init"),
            Some(_) => c.args(["join", "-"]),
        };
        c.args(["--name", name, "--address", &format!("127.0.0.1:{port}"), "--memory-mib", "1024"]);
        c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut h = c.spawn().unwrap();
        let _ = writeln!(h.stdin.take().unwrap(), "{}", invite.unwrap_or_default());
        (Self { dir, child: None }, h.wait_with_output().unwrap())
    }

    fn start(&mut self) {
        let _ = std::fs::remove_file(self.dir.join("api.addr"));
        let mut c = binary();
        c.arg("--data").arg(&self.dir).args(["serve", "--supervised", "--api", "127.0.0.1:0"]);
        self.child = Some(c.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
        wait_until("the API answers", || self.http("GET", "/healthz", None, false).is_some_and(|r| r.0 == 200));
    }

    fn kill(&mut self) {
        if let Some(mut h) = self.child.take() {
            let _ = h.kill();
            let _ = h.wait();
        }
    }

    fn http(&self, method: &str, path: &str, body: Option<Value>, with_token: bool) -> Option<(u16, Value)> {
        let addr = std::fs::read_to_string(self.dir.join("api.addr")).ok()?;
        let mut s = TcpStream::connect(addr.trim()).ok()?;
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let body = body.map(|c| c.to_string()).unwrap_or_default();
        let token = std::fs::read_to_string(self.dir.join("api.token")).unwrap();
        let auth = if with_token { format!("Authorization: Bearer {token}\r\n") } else { String::new() };
        write!(
            s,
            "{method} {path} HTTP/1.1\r\nHost: x\r\n{auth}Content-Type: application/json\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .ok()?;
        let mut r = String::new();
        s.read_to_string(&mut r).ok()?;
        let (head, rest) = r.split_once("\r\n\r\n")?;
        let status = head.split(' ').nth(1)?.parse().ok()?;
        Some((status, serde_json::from_str(rest).unwrap_or(Value::Null)))
    }

    fn api(&self, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        self.http(method, path, body, true).expect("the API does not answer")
    }

    fn status(&self) -> Value {
        let (code, v) = self.api("GET", "/v1/cluster", None);
        assert_eq!(code, 200);
        v
    }

    fn ready(&self, voters: u64) -> bool {
        let e = self.status();
        e["quorum"] == true && e["voters"] == voters
    }

    fn create_invite(&self) -> String {
        let r = binary().arg("--data").arg(&self.dir).arg("invite").output().unwrap();
        assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
        String::from_utf8(r.stdout).unwrap().trim().into()
    }
}

/// What the cluster knows of each protected machine is asked for apart: the state is read every second and a half.
#[test]
fn the_records_of_the_machines_do_not_weigh_on_the_state() {
    let root = tempfile::tempdir().unwrap();
    let (mut a, r) = Process::create(root.path(), "a", None);
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    a.start();
    wait_until("a has quorum", || a.ready(1) && a.status()["nodes"][0]["id"] == 1);
    let put = |key: &str, value: &str| {
        wait_until("it is written", || match a.api("PUT", &format!("/v1/records/{key}"), Some(json!({"value": value, "expect": 0}))) {
            (200, _) => true,
            (504, _) => false,
            other => panic!("{other:?}"),
        });
    };
    let took = |path: &str| {
        let t = Instant::now();
        for _ in 0..20 {
            assert_eq!(a.api("GET", path, None).0, 200);
        }
        t.elapsed() / 20
    };
    put("ha-vm-1", "{}");
    // Those that the cluster writes by itself when it begins.
    wait_until("it has its own records", || ["cluster-log", "memory-1"].iter().all(|k| !a.api("GET", "/v1/state", None).1["records"][k].is_null()));
    let (state, before) = (a.api("GET", "/v1/state", None).1.to_string().len(), took("/v1/state"));
    let one = "x".repeat(4096);
    (0..200).for_each(|i| put(&format!("copy-{}", 100 + i), &one));
    let (after, all) = (took("/v1/state"), took("/v1/records?prefix=copy-&names=true"));
    println!("state: {before:?} without records, {after:?} with 200; their names: {all:?}; one: {:?}", took("/v1/records?prefix=copy-150"));

    let s = a.api("GET", "/v1/state", None).1;
    assert!(s["records"].as_object().unwrap().keys().eq(["cluster-log", "ha-vm-1", "memory-1"]) && s.to_string().len() < state + 200, "{s}");
    let v = a.api("GET", "/v1/records?prefix=copy-15&names=false", None).1;
    assert_eq!((&v["count"], &v["bytes"], &v["older"], &v["alone"], &v["id"]), (&json!(200), &json!(200 * 4096), &json!(true), &json!(0), &json!(1)));
    assert!(v["records"].as_object().unwrap().len() == 10 && v["records"]["copy-150"]["value"] == json!(one), "{}", v["records"]["copy-150"]);
    let names = a.api("GET", "/v1/records?prefix=copy-&names=true", None).1;
    assert!(names["records"].as_object().unwrap().len() == 200 && names["records"]["copy-150"]["value"] == "" && names["records"]["copy-150"]["version"] == v["records"]["copy-150"]["version"]);
    put("copy-knows-1", "1");
    // What is read is what this node has applied, which may be an instant behind the answer.
    wait_until("it is known that it knows", || a.api("GET", "/v1/records?prefix=ha-", None).1["older"] == false);
    assert_eq!(a.http("GET", "/v1/records?prefix=copy-", None, false).unwrap().0, 401);
}

#[test]
fn three_processes() {
    let root = tempfile::tempdir().unwrap();
    let (mut a, r) = Process::create(root.path(), "a", None);
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    // An existing cluster is not overwritten.
    assert!(!Process::create(root.path(), "a", None).1.status.success());
    a.start();
    wait_until("a has quorum and is listed as a member", || a.ready(1) && a.status()["nodes"][0]["id"] == 1);

    // Without the token there is no reading or writing.
    assert_eq!(a.http("GET", "/v1/cluster", None, false).unwrap().0, 401);
    assert_eq!(a.http("POST", "/v1/invites", Some(json!({"minutes": 5})), false).unwrap().0, 401);

    let inv = a.create_invite();
    let (mut b, r) = Process::create(root.path(), "b", Some(&inv));
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    assert!(String::from_utf8_lossy(&r.stderr).contains("2 voters"), "must warn");
    // Admitted but not started: it neither votes nor reduces fault tolerance.
    std::thread::sleep(Duration::from_millis(1500));
    assert!(a.ready(1));
    // The invite no longer works.
    assert!(!Process::create(root.path(), "x", Some(&inv)).1.status.success());
    b.start();
    wait_until("two voters", || a.ready(2) && b.ready(2));
    assert!(a.status()["warnings"][0].as_str().unwrap().contains("2 voters"));
    let (mut c, r) = Process::create(root.path(), "c", Some(&b.create_invite()));
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    c.start();
    wait_until("three voters", || [&a, &b, &c].iter().all(|p| p.ready(3)));

    // Write on one, see it on another.
    let c_id = c.status()["id"].as_u64().unwrap();
    let path = format!("/v1/nodes/{c_id}/maintenance");
    // On a slow disk the answer may be "uncertain" (504), which asks to look and repeat.
    wait_until("the maintenance is accepted", || match b.api("PUT", &path, Some(json!({"active": true}))).0 {
        204 => true,
        504 => false,
        other => panic!("{other}"),
    });
    let in_maintenance = |p: &Process| {
        let e = p.status();
        e["nodes"].as_array().unwrap().iter().any(|n| n["id"] == c_id && n["maintenance"] == true)
    };
    wait_until("it replicates", || in_maintenance(&a) && in_maintenance(&c));

    // Lease: acquire, renew, exclusivity and release.
    let (code, v) = a.api("POST", "/v1/leases/web", Some(json!({"duration_ms": 60000})));
    assert_eq!(code, 200, "{v}");
    let epoch = v["epoch"].as_u64().unwrap();
    assert_eq!(b.api("POST", "/v1/leases/web", Some(json!({"duration_ms": 60000}))).0, 409);
    assert_eq!(a.api("PUT", "/v1/leases/web", Some(json!({"epoch": epoch}))).0, 200);
    assert_eq!(a.api("DELETE", &format!("/v1/leases/web?epoch={epoch}"), None).0, 204);
    let (code, v) = b.api("POST", "/v1/leases/web", Some(json!({"duration_ms": 60000})));
    assert_eq!(code, 200, "{v}");
    assert!(v["epoch"].as_u64().unwrap() > epoch);

    // Its memory: what was given when it was made, until somebody changes it, and the others see it.
    let memory = |p: &Process, n: usize| p.status()["nodes"][n]["capacity"]["memory_mib"].as_u64().unwrap();
    assert_eq!((memory(&b, 0), a.status()["memory"].clone()), (1024, json!("chosen")));
    let change = |to: &str| binary().arg("--data").arg(&a.dir).args(["memory", to]).output().unwrap();
    assert!(change("automatic").status.success() && !change("0").status.success() && !change("much").status.success());
    assert_eq!(a.status()["memory"], "automatic");
    // It is looked at once a minute.
    a.kill();
    a.start();
    wait_until("the others see what it has", || memory(&b, 0) == oxhive_cluster::memory::total_mib() && a.ready(3));
    // One that a version of before put there.
    std::fs::remove_file(a.dir.join("memory.json")).unwrap();
    assert_eq!((a.status()["memory"].clone(), a.api("GET", "/v1/state", None).1["memory"].clone()), (json!("before"), json!("before")));

    // Shared records: seen elsewhere with the leases, and never overwritten blindly.
    let (code, v) = a.api("PUT", "/v1/records/note", Some(json!({"value": "{\"a\":1}", "expect": 0})));
    assert_eq!(code, 200, "{v}");
    let version = v["version"].as_u64().unwrap();
    assert_eq!(b.api("PUT", "/v1/records/note", Some(json!({"value": "x", "expect": 0}))).0, 409);
    wait_until("c sees the record", || {
        let (_, s) = c.api("GET", "/v1/state", None);
        s["records"]["note"]["version"] == version && s["leases"][0]["vm"] == "web" && s["applied"].as_u64() >= Some(version)
    });
    assert_eq!(b.api("PUT", "/v1/records/note", Some(json!({"value": null, "expect": version}))).0, 200);

    // One dies abruptly: writes go on.
    a.kill();
    wait_until("b keeps writing", || b.api("PUT", "/v1/nodes/1/maintenance", Some(json!({"active": true}))).0 == 204);
    wait_until("b and c carry on", || b.ready(3) && c.ready(3));
    // Another dies: the one left stays up, reads, and reports no quorum.
    b.kill();
    wait_until("c loses quorum", || c.status()["quorum"] == false);
    assert_eq!(c.http("GET", "/healthz", None, false).unwrap().0, 200);
    assert_eq!(c.status()["nodes"].as_array().unwrap().len(), 3);
    let (code, v) = c.api("PUT", "/v1/nodes/1/maintenance", Some(json!({"active": false})));
    assert!(code == 503 || code == 504, "{code} {v}");
    // They come back and recover their state from disk.
    a.start();
    b.start();
    wait_until("quorum is back", || [&a, &b, &c].iter().all(|p| p.ready(3)));
    wait_until("a catches up", || in_maintenance(&a) && a.status()["leases"][0]["vm"] == "web");

    // With --supervised, closing stdin shuts it down cleanly.
    let mut h = b.child.take().unwrap();
    drop(h.stdin.take());
    let t = Instant::now();
    let exit = loop {
        match h.try_wait().unwrap() {
            Some(s) => break Some(s),
            None if t.elapsed() > Duration::from_secs(10) => break None,
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    if exit.is_none() {
        let _ = h.kill();
        let _ = h.wait();
    }
    assert!(exit.expect("it does not exit").success());
}

/// The two that a dead leader leaves may have never needed each other before, and one of them was
/// already killed and started again. A lease lasts 20 s: they have to agree well before.
#[test]
fn a_node_that_came_back_counts_when_the_leader_dies() {
    let root = tempfile::tempdir().unwrap();
    let (mut a, r) = Process::create(root.path(), "a", None);
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    a.start();
    wait_until("a has quorum and is listed as a member", || a.ready(1) && a.status()["nodes"][0]["id"] == 1);
    let mut all = vec![a];
    for name in ["b", "c"] {
        let (mut p, r) = Process::create(root.path(), name, Some(&all[0].create_invite()));
        assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
        p.start();
        all.push(p);
    }
    wait_until("three voters", || all.iter().all(|p| p.ready(3)));
    // Twice, so that also the leader that came back is the one needed.
    for round in 0..2 {
        let leader = all[0].status()["leader"].as_u64().unwrap();
        let at = all.iter().position(|p| p.status()["id"] == leader).unwrap();
        let other = (at + 1) % 3;
        all[other].kill();
        std::thread::sleep(Duration::from_secs(3));
        assert!(all[at].ready(3), "round {round}: it lost quorum with two of three");
        all[other].start();
        wait_until("it is back", || all.iter().all(|p| p.ready(3)));
        let leader = all[0].status()["leader"].as_u64().unwrap();
        let at = all.iter().position(|p| p.status()["id"] == leader).unwrap();
        all[at].kill();
        let t = Instant::now();
        let left: Vec<usize> = (0..3).filter(|i| *i != at).collect();
        // Until they notice, both still say that there is quorum: only a new leader counts.
        let agreed = |i: &usize| {
            let e = all[*i].status();
            e["quorum"] == true && e["leader"].as_u64().is_some_and(|l| l != leader)
        };
        while !left.iter().all(agreed) {
            let told: Vec<Value> = left.iter().map(|i| all[*i].status()).collect();
            assert!(t.elapsed() < Duration::from_secs(10), "round {round}: two of three without quorum: {told:?}");
            std::thread::sleep(Duration::from_millis(50));
        }
        all[at].start();
        wait_until("the old leader is back", || all.iter().all(|p| p.ready(3)));
    }
}
