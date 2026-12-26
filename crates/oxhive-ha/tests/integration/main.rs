//! The real processes of three nodes on loopback: consensus with its encryption, this module as
//! it is started in production, and VM managers that only pretend but speak HTTP.

use oxhive_cluster::identity::{self, Identity};
use oxhive_cluster::model::{Capacity, NodeSpec};
use oxhive_cluster::node::{Node, Settings};
use oxhive_cluster::noise::{self, NoiseTransport};
use oxhive_ha::clock::{self, Ms};
use oxhive_ha::driver::{Local, Off, State};
use oxhive_ha::simulated::{Cloud, Host, Simulated, machine, router};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tokio::net::TcpListener;
use tokio::runtime::Runtime;

fn wait_until(what: &str, mut f: impl FnMut() -> bool) {
    let t = Instant::now();
    while !f() {
        assert!(t.elapsed() < Duration::from_secs(90), "not met in time: {what}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

const LEASE: Ms = 10_000;
const KILL: Ms = 1_000;

/// What became of the deadline of a machine, seen from outside.
#[derive(Default)]
struct Kept {
    /// When it was seen to change, on which node, and the new one.
    moved: Vec<(Ms, u64, Ms)>,
    ended: Vec<(Ms, u64)>,
}

impl Kept {
    fn look(&mut self, cloud: &Cloud, id: u32) {
        let hosts = cloud.hosts();
        let now = clock::now();
        for (n, h) in hosts.iter() {
            let last = self.moved.iter().rfind(|x| x.1 == *n).copied();
            match h.machines.get(&id).map(|l| &l.state) {
                Some(State::Running { until: Some(u) }) if last.is_none_or(|x| x.2 != *u) => self.moved.push((now, *n, *u)),
                Some(State::Off { .. }) if last.is_some_and(|x| self.ended.iter().all(|e| e.1 != *n || e.0 < x.0)) => self.ended.push((now, *n)),
                _ => {}
            }
        }
    }
}

struct Machine {
    /// Given by the cluster: not always 1, 2, 3.
    id: u64,
    dir: PathBuf,
    /// Each cluster module has its own, to be able to cut it off abruptly.
    cluster: Option<(Runtime, Arc<Node>)>,
    ha: Option<Child>,
    vm: String,
}

impl Drop for Machine {
    fn drop(&mut self) {
        self.kill_ha();
        self.cut();
    }
}

impl Machine {
    fn new(root: &Path, number: u64, first: Option<&Machine>, managers: &Runtime, cloud: &Arc<Cloud>, host: Host) -> Self {
        let dir = root.join(format!("n{number}"));
        let own = dir.join("cluster");
        std::fs::create_dir_all(&own).unwrap();
        let rt = Runtime::new().unwrap();
        let node = rt.block_on(async {
            let peers = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let spec = NodeSpec {
                name: format!("n{number}"),
                address: peers.local_addr().unwrap().to_string(),
                domain: "a".into(),
                capacity: Capacity { cpus: 4, memory_mib: 4096 },
            };
            let me = match first.and_then(|f| f.cluster.as_ref()) {
                None => Identity::founder(spec),
                Some((_, f)) => {
                    let mut invite = f.create_invite(Duration::from_secs(60));
                    while invite.is_err() {
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        invite = f.create_invite(Duration::from_secs(60));
                    }
                    noise::join_cluster(&invite.unwrap(), spec, 0).await.unwrap()
                }
            };
            me.save(&own, (me.id == 1).then_some(0)).unwrap();
            let me = Arc::new(me);
            let transport = Arc::new(NoiseTransport(me.clone()));
            let node = Node::open(me, &identity::log_path(&own), transport, Settings::default()).await.unwrap();
            tokio::spawn(noise::serve(peers, node.clone()));
            let http = TcpListener::bind("127.0.0.1:0").await.unwrap();
            std::fs::write(own.join("api.addr"), http.local_addr().unwrap().to_string()).unwrap();
            let token = std::fs::read_to_string(identity::token_path(&own)).unwrap();
            tokio::spawn(axum::serve(http, oxhive_cluster::api::routes(node.clone(), token.trim().into(), own.clone())).into_future());
            node
        });
        wait_until("it votes", || node.has_quorum() && node.voters() as u64 == number);
        let id = node.identity().id;
        cloud.hosts().insert(id, host);
        // Both modules have to know this token: the manager reads it from the folder of this one.
        let token = format!("{number}").repeat(40);
        std::fs::create_dir_all(dir.join("ha")).unwrap();
        std::fs::write(dir.join("ha/api.token"), &token).unwrap();
        let vm = managers.block_on(async {
            let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = l.local_addr().unwrap().to_string();
            tokio::spawn(axum::serve(l, router(Arc::new(Simulated { cloud: cloud.clone(), node: id }), token)).into_future());
            addr
        });
        let mut m = Self { id, dir, cluster: Some((rt, node)), ha: None, vm };
        m.start_ha();
        m
    }

    fn start_ha(&mut self) {
        let _ = std::fs::remove_file(self.dir.join("ha/api.addr"));
        let mut c = Command::new(env!("CARGO_BIN_EXE_oxhive-ha"));
        c.arg("serve").arg("--data").arg(&self.dir).args(["--supervised", "--listen", "127.0.0.1:0", "--vm", &self.vm]);
        c.args(["--lease-secs", &(LEASE / 1000).to_string(), "--kill-secs", &(KILL / 1000).to_string(), "--stable-secs", "1", "--shutdown-secs", "2"]);
        c.env_remove("OXHIVE_DATA").env_remove("OXHIVE_CLUSTER_DATA");
        self.ha = Some(c.stdin(Stdio::piped()).stdout(Stdio::null()).spawn().unwrap());
        wait_until("the API answers", || self.http("GET", "/healthz", None, false).is_some_and(|r| r.0 == 200));
    }

    fn kill_ha(&mut self) {
        if let Some(mut c) = self.ha.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    /// Its cluster module disappears at once; its machines go on.
    fn cut(&mut self) {
        if let Some((rt, node)) = self.cluster.take() {
            drop(node);
            rt.shutdown_background();
        }
    }

    fn http(&self, method: &str, path: &str, body: Option<Value>, with_token: bool) -> Option<(u16, Value)> {
        let addr = std::fs::read_to_string(self.dir.join("ha/api.addr")).ok()?;
        let mut s = TcpStream::connect(addr.trim()).ok()?;
        s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        let body = body.map(|c| c.to_string()).unwrap_or_default();
        let token = std::fs::read_to_string(self.dir.join("ha/api.token")).unwrap();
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
        Some((head.split(' ').nth(1)?.parse().ok()?, serde_json::from_str(rest).unwrap_or(Value::Null)))
    }

    fn api(&self, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        self.http(method, path, body, true).expect("the API does not answer")
    }

    /// On a busy machine an answer may not arrive in time, and whoever asked repeats it.
    fn insist(&self, method: &str, path: &str, body: Option<Value>) {
        wait_until(path, || match self.api(method, path, body.clone()) {
            (204, _) => true,
            (504, _) => false,
            // The previous try had been accepted.
            (409, v) => ["is not protected", "is not in maintenance"].iter().any(|w| v["message"].as_str().unwrap().contains(w)),
            r => panic!("{r:?}"),
        });
    }

    fn machine(&self, id: u32) -> Value {
        let (_, v) = self.api("GET", "/v1/ha", None);
        v["machines"].as_array().unwrap().iter().find(|m| m["id"] == id).cloned().unwrap_or_default()
    }
}

#[test]
fn three_nodes() {
    let root = tempfile::tempdir().unwrap();
    let managers = Runtime::new().unwrap();
    let cloud = Arc::new(Cloud::default());
    let on = State::Running { until: None };
    let host = |running: &[u32]| {
        // The first two can be started anywhere; the third one only has its disk where it is.
        let mut h = Host { reachable: [1, 2].map(|m| (m, machine(m, 512))).into(), ..Default::default() };
        h.machines = running.iter().map(|m| (*m, Local { state: on.clone(), ..machine(*m, 512) })).collect();
        h
    };

    // All the time, from outside: never two. And when each deadline was moved.
    let (watched, stop) = (cloud.clone(), Arc::new(AtomicBool::new(false)));
    let (stopped, kept) = (stop.clone(), Arc::new(Mutex::new(Kept::default())));
    let seen = kept.clone();
    let watch = std::thread::spawn(move || {
        while !stopped.load(Ordering::Relaxed) {
            for m in 1..=3 {
                let on: Vec<u64> = watched.hosts().iter().filter(|(_, h)| h.runs(m)).map(|(n, _)| *n).collect();
                assert!(on.len() <= 1, "machine {m} runs on {on:?}");
            }
            seen.lock().unwrap().look(&watched, 2);
            std::thread::sleep(Duration::from_millis(5));
        }
    });
    let where_is = |m: u32| cloud.hosts().iter().find(|(_, h)| h.runs(m)).map(|(n, _)| *n);

    let mut a = Machine::new(root.path(), 1, None, &managers, &cloud, Host { no_deadlines: true, ..host(&[1, 3]) });
    let b = Machine::new(root.path(), 2, Some(&a), &managers, &cloud, host(&[2]));
    let c = Machine::new(root.path(), 3, Some(&a), &managers, &cloud, host(&[]));
    let all_ready = |all: &[&Machine]| all.iter().all(|m| m.api("GET", "/readyz", None).0 == 200);
    wait_until("the three are ready", || all_ready(&[&a, &b, &c]));
    assert_eq!(a.http("GET", "/v1/ha", None, false).unwrap().0, 401);

    // Without deadlines it does not pretend to protect.
    a.insist("PUT", "/v1/machines/1", Some(json!({ "order": 1 })));
    wait_until("another node only changes its order", || b.api("PUT", "/v1/machines/1", Some(json!({ "order": 0 }))).0 == 204);
    wait_until("it says why not", || a.machine(1)["text"].as_str().is_some_and(|t| t.contains("cannot give deadlines")));
    assert_eq!(a.machine(1)["armed"], false);
    cloud.hosts().get_mut(&a.id).unwrap().no_deadlines = false;
    a.insist("PUT", "/v1/machines/3", Some(json!({})));
    b.insist("PUT", "/v1/machines/2", Some(json!({})));
    wait_until("the three are protected", || (1..=3).all(|m| c.machine(m)["armed"] == true && c.machine(m)["running"].is_u64()));
    wait_until("the third one has nowhere else to go, and it says so", || {
        let t = c.machine(3)["text"].as_str().unwrap_or_default().to_string();
        t.contains("could not start anywhere else")
    });

    // Somebody starts one and protects it at once, over and over: what it answers is not from before.
    for id in 11..=14 {
        cloud.hosts().get_mut(&b.id).unwrap().machines.insert(id, machine(id, 16));
        assert!(b.api("PUT", &format!("/v1/machines/{id}"), Some(json!({}))).1["message"].as_str().unwrap().contains("it is off"));
        cloud.hosts().get_mut(&b.id).unwrap().machines.get_mut(&id).unwrap().state = on.clone();
        let (code, v) = b.api("PUT", &format!("/v1/machines/{id}"), Some(json!({})));
        assert!(code == 204 || code == 504, "{code} {v}");
        b.insist("DELETE", &format!("/v1/machines/{id}"), None);
        wait_until("it is no longer protected", || b.machine(id) == Value::Null);
        cloud.hosts().get_mut(&b.id).unwrap().machines.remove(&id);
    }

    // The module dies and comes back before the deadline: nobody notices. If this computer is so
    // busy that it comes back later, the machine has to have ended, and it is tried again.
    let (mut b, mut c) = (b, c);
    let noticed = |m: &mut Machine| {
        let epoch = m.machine(2)["running"].clone();
        m.kill_ha();
        let died = clock::now();
        m.start_ha();
        let answers = clock::now();
        wait_until("it is ready again", || all_ready(&[m]));
        std::thread::sleep(Duration::from_secs(12));
        let k = kept.lock().unwrap();
        // The deadline that the first process left, and what became of it.
        let left = k.moved.iter().rfind(|(at, n, _)| *at <= died && *n == m.id).expect("it was protected").2;
        let next = k.moved.iter().find(|(at, n, _)| *at > died && *n == m.id).map(|x| x.0);
        let ended = k.ended.iter().find(|(at, n)| *at > died && *n == m.id).map(|x| x.0);
        println!(
            "killed {} ms after its last renewal, with {} ms left; it answers after {} ms and moves the deadline after {:?} ms",
            died + LEASE - KILL - left, left - died, answers - died, next.map(|t| t - died)
        );
        if let Some(t) = ended {
            let last = k.moved.iter().rfind(|(at, n, _)| *at <= t && *n == m.id).unwrap().2;
            assert!(t >= last, "it ended {} ms before its deadline", last - t);
            return true;
        }
        assert_eq!((where_is(2), m.machine(2)["running"].clone()), (Some(m.id), epoch));
        false
    };
    let mut tries = 1;
    while noticed(if where_is(2) == Some(b.id) { &mut b } else if where_is(2) == Some(c.id) { &mut c } else { &mut a }) {
        assert!(tries < 5, "the rules held, but this computer is too slow to restart the module in time even once in {tries} tries");
        tries += 1;
        wait_until("it runs again", || where_is(2).is_some() && c.machine(2)["armed"] == true && c.machine(2)["running"].is_u64());
    }

    // A node is left alone with its machines on: they end by themselves, and only then does the
    // one with its disk within reach start elsewhere.
    a.cut();
    wait_until("its machines end", || where_is(3).is_none() && where_is(1) != Some(a.id));
    wait_until("it starts elsewhere", || where_is(1).is_some_and(|n| n != a.id));
    assert_eq!(cloud.hosts()[&a.id].machines[&1].state, State::Off { why: Off::Ended });
    wait_until("the other one says why not", || {
        let t = b.machine(3)["text"].as_str().unwrap_or_default().to_string();
        t.contains("no node can start it") && t.contains("not reachable")
    });
    assert_eq!(a.api("GET", "/readyz", None).0, 503);

    // Maintenance of the second one: with two votes left out of three, it warns and wants a yes.
    let plan = || {
        let (code, plan) = b.api("POST", "/v1/maintenance/plan", None);
        assert_eq!(code, 200, "{plan}");
        plan
    };
    let start = |plan: &Value, risk: bool| b.api("POST", "/v1/maintenance", Some(json!({ "plan": plan["id"], "accept_risk": risk, "accept_stops": risk, "accept_power_cut": [1, 2, 3] })));
    let p = plan();
    assert!(p["accepted"] == false && p["summary"].as_str().unwrap().contains("not a majority"), "{p}");
    assert!(start(&p, false).1["message"].as_str().unwrap().contains("not a majority"));
    assert!(start(&json!({ "id": "another" }), true).1["message"].as_str().unwrap().contains("has changed"));
    // Things may still be settling, and then it asks to look at the new plan.
    wait_until("it starts", || {
        let (code, v) = start(&plan(), true);
        assert!(code == 204 || code == 504 || v["message"].as_str().is_some_and(|m| m.contains("has changed") || m.contains("already in maintenance")), "{v}");
        code == 204 || v["message"].as_str().unwrap().contains("already")
    });
    wait_until("it is empty", || b.api("GET", "/v1/ha", None).1["maintenance"][b.id.to_string()]["phase"] == "ready");
    assert_eq!((where_is(1), where_is(2)), (Some(c.id), Some(c.id)));
    c.insist("DELETE", &format!("/v1/maintenance/{}", b.id), None);
    wait_until("it receives machines again", || {
        let v = c.api("GET", "/v1/ha", None).1;
        v["maintenance"] == json!({}) && v["nodes"].as_array().unwrap().iter().any(|n| n["id"] == b.id && n["text"] == "it can receive machines")
    });

    // Without protection it goes on running, and nothing would stop it.
    c.insist("DELETE", "/v1/machines/2", None);
    wait_until("it is no longer protected", || c.machine(2) == Value::Null);
    assert_eq!(cloud.hosts()[&c.id].machines[&2].state, on);

    stop.store(true, Ordering::Relaxed);
    watch.join().unwrap();
}
