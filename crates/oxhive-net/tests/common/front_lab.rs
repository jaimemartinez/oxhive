//! A node with four machines, one more in a VLAN and one computer outside, each one a network namespace.
#![allow(dead_code)]

use oxhive_net::model::far_end;
use rustix::thread::{LinkNameSpaceType, move_into_link_name_space};
use serde_json::{Value, json};
use std::fs::File;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// Four machines of `lan`, one of `out`, and one computer outside, in the same VLAN.
pub const ALL: [&str; 7] = ["node", "vm1", "vm2", "vm3", "vm4", "vm5", "outside"];
pub const WEB: &str = "10.20.0.50";
pub const FAR: &str = "10.30.0.50";

pub struct Lab {
    pub prefix: String,
    pub dir: PathBuf,
    pub module: Option<Child>,
    pub front: Option<Child>,
}

pub fn sh(script: &str) -> String {
    let o = Command::new("sh").args(["-ec", script]).stdin(Stdio::null()).output().unwrap();
    assert!(o.status.success(), "{script}: {}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).into_owned()
}

pub fn wait(what: &str, mut f: impl FnMut() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(start.elapsed() < Duration::from_secs(30), "did not happen: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
    println!("{what}: after {:?}", start.elapsed());
}

pub fn stop(c: &mut Option<Child>) {
    if let Some(mut c) = c.take() {
        let _ = c.kill();
        let _ = c.wait();
    }
}

impl Drop for Lab {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let look = format!("ip -d link; ip addr; ip rule; ip route show table all; ip neigh; nft list ruleset; cat {}/plan/services.json", self.dir.display());
            let o = Command::new("ip").args(["netns", "exec", &format!("{}node", self.prefix), "sh", "-c", &look]).output();
            o.iter().for_each(|o| eprintln!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)));
        }
        stop(&mut self.module);
        stop(&mut self.front);
        for n in ALL {
            let _ = Command::new("ip").args(["netns", "delete", &format!("{}{n}", self.prefix)]).stderr(Stdio::null()).status();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Says who it is and who it believes is calling, and then the same that it is told.
pub fn answers(l: TcpListener, name: String) {
    for mut c in l.incoming().map_while(Result::ok) {
        let name = name.clone();
        std::thread::spawn(move || {
            let from = c.peer_addr().unwrap().ip().to_string();
            let _ = c.write_all(format!("{:<32}", format!("{name} {from}")).as_bytes());
            let mut b = [0; 4096];
            while let Ok(n @ 1..) = c.read(&mut b) {
                if c.write_all(&b[..n]).is_err() {
                    break;
                }
            }
        });
    }
}

pub fn alive(c: &mut TcpStream) -> bool {
    let mut b = [0; 4];
    c.write_all(b"ping").is_ok() && c.read_exact(&mut b).is_ok()
}

impl Lab {
    pub fn new() -> Self {
        let id = format!("oxhfront-{}", std::process::id());
        let lab = Self { prefix: format!("{id}-"), dir: std::env::temp_dir().join(id), module: None, front: None };
        std::fs::create_dir_all(lab.dir.join("state")).unwrap();
        for n in ALL {
            sh(&format!("ip netns add {0}{n}; ip -n {0}{n} link set lo up", lab.prefix));
        }
        sh(&format!("ip link add card netns {0}node type veth peer name eth0 netns {0}outside", lab.prefix));
        lab.ip("node", "link set card up");
        lab.ip("node", "addr add 192.0.2.1/24 dev card");
        lab.ip("outside", "link set eth0 up");
        lab.ip("outside", "addr add 192.0.2.2/24 dev eth0");
        lab.ip("outside", "link add link eth0 name tagged type vlan id 20");
        lab.ip("outside", "addr add 10.30.0.9/24 dev tagged");
        lab.ip("outside", "link set tagged up");
        lab
    }

    pub fn ip(&self, ns: &str, args: &str) -> String {
        sh(&format!("ip -n {}{ns} {args}", self.prefix))
    }

    pub fn inside<T: Send + 'static>(&self, ns: &str, f: impl FnOnce() -> T + Send + 'static) -> T {
        let ns = File::open(format!("/run/netns/{}{ns}", self.prefix)).unwrap();
        let t = std::thread::spawn(move || {
            move_into_link_name_space(ns.as_fd(), Some(LinkNameSpaceType::Network)).unwrap();
            f()
        });
        t.join().unwrap()
    }

    pub fn listen(&self, ns: &str, port: u16) {
        let name = ns.to_string();
        self.inside(ns, move || {
            let l = TcpListener::bind(("0.0.0.0", port)).unwrap();
            std::thread::spawn(|| answers(l, name));
        });
    }

    pub fn call_to(&self, ns: &str, to: &str) -> Option<(TcpStream, String)> {
        let to: SocketAddr = to.parse().unwrap();
        self.inside(ns, move || {
            let mut c = TcpStream::connect_timeout(&to, Duration::from_millis(900)).ok()?;
            c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut b = [0; 32];
            c.read_exact(&mut b).ok()?;
            Some((c, String::from_utf8_lossy(&b).trim().to_string()))
        })
    }

    pub fn who(&self, ns: &str, to: &str) -> Option<String> {
        Some(self.call_to(ns, to)?.1)
    }

    /// At once, and not by silence.
    pub fn refused(&self, ns: &str, to: &str) -> bool {
        let to: SocketAddr = to.parse().unwrap();
        self.inside(ns, move || TcpStream::connect_timeout(&to, Duration::from_millis(900)).is_err_and(|e| e.kind() == std::io::ErrorKind::ConnectionRefused))
    }

    pub fn serve(&mut self) {
        self.serve_with(env!("CARGO_BIN_EXE_oxhive-net"), true);
    }

    /// `shares`: that version knows of services.
    pub fn serve_with(&mut self, program: &str, shares: bool) {
        let dir = self.dir.display().to_string();
        let mut c = Command::new("ip");
        c.args(["netns", "exec", &format!("{}node", self.prefix), program, "--data", &format!("{dir}/data"), "serve", "--listen", "127.0.0.1:0"]);
        c.args(["--node", "a", "--restore", "--vm-user", "0", "--vm-socket", &format!("{dir}/vm.sock"), "--uplinks", "card"]);
        if shares {
            c.args(["--front-plan", &format!("{dir}/plan/services.json"), "--front-socket", &format!("{dir}/state/state.sock")]);
        }
        self.module = Some(c.stdin(Stdio::null()).spawn().unwrap());
        let socket = self.dir.join("vm.sock");
        wait("the module listens", || UnixStream::connect(&socket).is_ok());
    }

    /// As its unit starts it: a user that is nobody, who may only listen at the first ports.
    pub fn share(&mut self) {
        let built = Path::new(env!("CARGO_BIN_EXE_oxhive-net")).with_file_name("oxhive-front");
        // That user may not be able to get to where it was built.
        let program = self.dir.join("oxhive-front");
        std::fs::copy(&built, &program).unwrap_or_else(|e| panic!("{}: {e}. Build it first: cargo build -p oxhive-front", built.display()));
        let dir = self.dir.display().to_string();
        sh(&format!("chmod 755 {dir} {dir}/oxhive-front; chown 65534:65534 {dir}/state"));
        let mut c = Command::new("ip");
        c.args(["netns", "exec", &format!("{}node", self.prefix), "setpriv", "--reuid=65534", "--regid=65534", "--clear-groups", "--no-new-privs"]);
        c.args(["--inh-caps=-all,+net_bind_service", "--ambient-caps=-all,+net_bind_service", "--bounding-set=-all,+net_bind_service"]);
        c.arg(program).args(["--plan", &format!("{dir}/plan/services.json"), "--socket", &format!("{dir}/state/state.sock")]);
        self.front = Some(c.stdin(Stdio::null()).spawn().unwrap());
        let socket = self.dir.join("state/state.sock");
        wait("the one that shares listens", || UnixStream::connect(&socket).is_ok());
    }

    pub fn call(&self, method: &str, path: &str, body: Value) -> Result<Value, String> {
        let body = if body.is_null() { String::new() } else { body.to_string() };
        let mut s = UnixStream::connect(self.dir.join("vm.sock")).unwrap();
        write!(s, "{method} {path} HTTP/1.0\r\nHost: x\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        let (head, body) = out.split_once("\r\n\r\n").unwrap();
        let v: Value = serde_json::from_str(body).unwrap();
        if head.contains(" 200 ") { Ok(v) } else { Err(v["error"].as_str().unwrap_or(body).into()) }
    }

    pub fn change(&self, f: impl FnOnce(&mut Value)) {
        let now = self.call("GET", "/v1/vm/state", Value::Null).unwrap();
        let mut intent = now["intent"].clone();
        f(&mut intent);
        let r = self.call("POST", "/v1/vm/change", json!({ "change": { "revision": now["revision"], "intent": intent }, "confirm_secs": 60 })).unwrap();
        if let Some(id) = r["pending"]["id"].as_str() {
            self.call("POST", "/v1/vm/confirm", json!({ "id": id })).unwrap();
        }
    }

    pub fn fronts(&self) -> Value {
        self.call("GET", "/v1/vm/fronts", Value::Null).unwrap()
    }

    pub fn good(&self, front: usize, vm: &str) -> Option<bool> {
        self.fronts()["fronts"][front]["machines"].as_array().unwrap().iter().find(|m| m["vm"] == vm)?["good"].as_bool()
    }

    pub fn machines(&self) {
        self.change(|i| {
            i["networks"] = json!([
                { "name": "lan", "kind": { "local": { "node": "a" } }, "cidrs": ["10.20.0.0/24"], "dhcp": {} },
                { "name": "out", "kind": { "vlan": { "vlan": 20, "interfaces": { "a": "card" } } }, "cidrs": ["10.30.0.0/24"] }
            ]);
        });
        self.plug();
        (1..=5).for_each(|i| self.listen(&format!("vm{i}"), 8080));
        // Of the node itself, and nobody may get to it through a service.
        self.listen("node", 22);
    }

    /// Says which cards there are. The first machine has that limit, in Mbit per second.
    pub fn cards(&self, limit: Option<u32>) -> (Value, Value) {
        let card = |vm: u8, net: &str, ip: &str| json!({ "vm": vm, "network": net, "mac": format!("52:54:00:00:00:{vm:02x}"), "ips": [ip], "running": true, "cable": true });
        let mut cards = json!([card(1, "lan", "10.20.0.2"), card(2, "lan", "10.20.0.3"), card(3, "lan", "10.20.0.4"), card(4, "lan", "10.20.0.5"), card(5, "out", "10.30.0.2")]);
        if limit.is_some() {
            cards[0]["limit"] = json!(limit);
        }
        let plugged = self.call("PUT", "/v1/vm/ports", json!({ "vms": [1, 2, 3, 4, 5], "cards": cards })).unwrap();
        (cards, plugged)
    }

    /// Starts the machines, each one with its card.
    pub fn plug(&self) {
        let (cards, plugged) = self.cards(None);
        for (i, p) in plugged.as_array().unwrap().iter().enumerate() {
            let (vm, far) = (format!("vm{}", i + 1), far_end(p["tap"].as_str().unwrap_or_else(|| panic!("{p}"))));
            self.ip("node", &format!("link set {far} netns {}{vm} name eth0", self.prefix));
            self.ip(&vm, &format!("link set eth0 address 52:54:00:00:00:{:02x} up", i + 1));
            self.ip(&vm, &format!("addr add {}/24 dev eth0", cards[i]["ips"][0].as_str().unwrap()));
        }
    }

    /// The card that a machine believes is at an address, after asking for it again.
    pub fn asked(&self, ns: &str, link: &str, ip: &str) -> String {
        self.ip(ns, &format!("neigh flush to {ip}"));
        let _ = self.who(ns, &format!("{ip}:80"));
        let n = self.ip(ns, &format!("neigh show {ip} dev {link}"));
        n.split_whitespace().skip_while(|w| *w != "lladdr").nth(1).unwrap_or_default().to_string()
    }
}
