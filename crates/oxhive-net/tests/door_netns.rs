//! Remote access with the real kernel: the node, its machines and the devices are network
//! namespaces. Linux and root only:
//!
//!   CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER="sudo -n" \
//!     cargo test -p oxhive-net --test door_netns -- --ignored --test-threads=1
//!
//! Everything happens inside `oxhdoor-…` namespaces, deleted at the end, also on failure.
#![cfg(target_os = "linux")]

use oxhive_net::model::{Key, far_end};
use oxhive_net::wg;
use rustix::thread::{LinkNameSpaceType, move_into_link_name_space};
use serde_json::{Value, json};
use std::fs::File;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const ALL: [&str; 7] = ["node", "vm1", "vm2", "vm3", "phone", "laptop", "outside"];
const PORT: u16 = 14794;
/// The module runs as in a small system, where nobody gives names to protocols, services nor routes.
const BARE: &str = "for f in /etc/protocols /etc/services; do [ ! -e $f ] || mount --bind /dev/null $f; done; \
    for d in /etc /usr/share /usr/lib; do [ ! -d $d/iproute2 ] || mount -t tmpfs none $d/iproute2; done; exec \"$0\" \"$@\"";

struct Lab {
    prefix: String,
    dir: PathBuf,
    module: Option<Child>,
}

fn sh(script: &str) -> String {
    let o = Command::new("sh").args(["-ec", script]).stdin(Stdio::null()).output().unwrap();
    assert!(o.status.success(), "{script}: {}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn wait(what: &str, mut f: impl FnMut() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(start.elapsed() < Duration::from_secs(20), "did not happen: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
    println!("{what}: after {:?}", start.elapsed());
}

impl Drop for Lab {
    fn drop(&mut self) {
        if let Some(c) = &mut self.module {
            let _ = c.kill();
            let _ = c.wait();
        }
        if std::thread::panicking() {
            let look = "ip -d link; ip addr; ip rule; ip route show table all; ip neigh; nft list ruleset";
            let o = Command::new("ip").args(["netns", "exec", &format!("{}node", self.prefix), "sh", "-c", look]).output();
            o.iter().for_each(|o| eprintln!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)));
        }
        for n in ALL {
            let _ = Command::new("ip").args(["netns", "delete", &format!("{}{n}", self.prefix)]).stderr(Stdio::null()).status();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn answers(l: TcpListener) {
    for c in l.incoming().map_while(Result::ok) {
        std::thread::spawn(move || {
            let mut c = c;
            // First who it believes is calling, and then the same that it is told.
            let from = c.peer_addr().unwrap().ip().to_string();
            let _ = c.write_all(format!("{from:<16}").as_bytes());
            let mut b = [0; 4096];
            while let Ok(n @ 1..) = c.read(&mut b) {
                if c.write_all(&b[..n]).is_err() {
                    break;
                }
            }
        });
    }
}

/// Whether it still answers.
fn alive(c: &mut TcpStream) -> bool {
    let mut b = [0; 4];
    c.write_all(b"ping").is_ok() && c.read_exact(&mut b).is_ok()
}

impl Lab {
    fn new(name: &str) -> Self {
        let id = format!("oxhdoor-{}-{name}", std::process::id());
        let lab = Self { prefix: format!("{id}-"), dir: std::env::temp_dir().join(id), module: None };
        std::fs::create_dir_all(&lab.dir).unwrap();
        for n in ALL {
            sh(&format!("ip netns add {0}{n}; ip -n {0}{n} link set lo up", lab.prefix));
        }
        // The world: each device has a cable to the node, which also has an address inside.
        for (n, net) in [("phone", "192.0.2"), ("laptop", "198.51.100")] {
            sh(&format!("ip link add {n} netns {0}node type veth peer name eth0 netns {0}{n}", lab.prefix));
            lab.ip("node", &format!("addr add {net}.1/24 dev {n}"));
            lab.ip("node", &format!("link set {n} up"));
            lab.ip(n, &format!("addr add {net}.2/24 dev eth0"));
            lab.ip(n, "link set eth0 up");
        }
        lab.ip("node", "addr add 203.0.113.1/32 dev lo");
        lab
    }

    /// Other computers that the node may route for, and whether it does. A new namespace takes what
    /// the computer of the tests has, so it is always said here.
    fn around(&self, routes: bool) {
        let n = u8::from(routes);
        sh(&format!("ip netns exec {}node sh -ec 'echo {n} > /proc/sys/net/ipv4/ip_forward; echo {n} > /proc/sys/net/ipv6/conf/all/forwarding'", self.prefix));
        sh(&format!("ip link add outside netns {0}node type veth peer name eth0 netns {0}outside", self.prefix));
        for (ns, link, addresses) in [
            ("node", "outside", ["203.0.113.129/25", "2001:db8:99::1/64"]), ("outside", "eth0", ["203.0.113.130/25", "2001:db8:99::2/64"]),
        ] {
            self.ip(ns, &format!("link set {link} up"));
            self.ip(ns, &format!("addr add {} dev {link}", addresses[0]));
            self.ip(ns, &format!("addr add {} dev {link} nodad", addresses[1]));
        }
        self.ip("node", "addr add 2001:db8:98::1/64 dev phone nodad");
        self.ip("phone", "addr add 2001:db8:98::2/64 dev eth0 nodad");
        for (ns, by) in [("phone", "192.0.2.1"), ("laptop", "198.51.100.1"), ("outside", "203.0.113.129"), ("phone", "2001:db8:98::1"), ("outside", "2001:db8:99::1")] {
            self.ip(ns, &format!("route add default via {by}"));
        }
        self.ip("node", "route add default via 203.0.113.130");
        for ns in ["phone", "laptop", "outside"] {
            self.listen(ns);
        }
    }

    /// The node goes on routing for the others, or not, as it did before.
    fn routes(&self) -> String {
        sh(&format!("ip netns exec {}node cat /proc/sys/net/ipv4/ip_forward /proc/sys/net/ipv6/conf/all/forwarding", self.prefix)).split_whitespace().collect()
    }

    /// Whether what `from` sends to `at` arrives at `to`, even if no answer could come back.
    fn hears(&self, from: &str, to: &str, at: &str) -> bool {
        let any = if at.contains(':') { "[::]:0" } else { "0.0.0.0:0" };
        let l = self.inside(to, move || UdpSocket::bind(any).unwrap());
        l.set_read_timeout(Some(Duration::from_millis(400))).unwrap();
        let to = SocketAddr::new(at.parse().unwrap(), l.local_addr().unwrap().port());
        self.inside(from, move || {
            let s = UdpSocket::bind(any).unwrap();
            for _ in 0..3 {
                let _ = s.send_to(b"x", to);
                std::thread::sleep(Duration::from_millis(30));
            }
        });
        l.recv_from(&mut [0; 4]).is_ok()
    }

    fn ip(&self, ns: &str, args: &str) -> String {
        sh(&format!("ip -n {}{ns} {args}", self.prefix))
    }

    fn inside<T: Send + 'static>(&self, ns: &str, f: impl FnOnce() -> T + Send + 'static) -> T {
        let ns = File::open(format!("/run/netns/{}{ns}", self.prefix)).unwrap();
        let t = std::thread::spawn(move || {
            move_into_link_name_space(ns.as_fd(), Some(LinkNameSpaceType::Network)).unwrap();
            f()
        });
        t.join().unwrap()
    }

    fn listen(&self, ns: &str) {
        self.inside(ns, || {
            let l = TcpListener::bind("0.0.0.0:80").unwrap();
            std::thread::spawn(|| answers(l));
        });
    }

    fn call_to(&self, ns: &str, to: &str) -> Option<(TcpStream, String)> {
        let to: SocketAddr = format!("{to}:80").parse().unwrap();
        self.inside(ns, move || {
            let mut c = TcpStream::connect_timeout(&to, Duration::from_millis(700)).ok()?;
            c.set_read_timeout(Some(Duration::from_millis(700))).unwrap();
            let mut b = [0; 16];
            c.read_exact(&mut b).ok()?;
            Some((c, String::from_utf8_lossy(&b).trim().to_string()))
        })
    }

    fn reaches(&self, ns: &str, to: &str) -> bool {
        self.call_to(ns, to).is_some()
    }

    fn serve(&mut self) {
        let (dir, program) = (self.dir.display().to_string(), env!("CARGO_BIN_EXE_oxhive-net"));
        let mut c = Command::new("ip");
        c.args(["netns", "exec", &format!("{}node", self.prefix), "sh", "-c", BARE, program, "--data", &format!("{dir}/data"), "serve", "--listen", "127.0.0.1:0"]);
        c.args(["--node", "a", "--restore", "--vm-user", "0", "--vm-socket", &format!("{dir}/vm.sock")]).stdin(Stdio::null());
        self.module = Some(c.spawn().unwrap());
        let socket = self.dir.join("vm.sock");
        wait("the module listens", || UnixStream::connect(&socket).is_ok());
    }

    fn kill(&mut self) {
        let mut c = self.module.take().unwrap();
        c.kill().unwrap();
        c.wait().unwrap();
    }

    fn call(&self, method: &str, path: &str, body: Value) -> Result<Value, String> {
        let body = if body.is_null() { String::new() } else { body.to_string() };
        let mut s = UnixStream::connect(self.dir.join("vm.sock")).unwrap();
        write!(s, "{method} {path} HTTP/1.0\r\nHost: x\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        let (head, body) = out.split_once("\r\n\r\n").unwrap();
        let v: Value = serde_json::from_str(body).unwrap();
        if head.contains(" 200 ") { Ok(v) } else { Err(v["error"].as_str().unwrap_or(body).into()) }
    }

    fn change(&self, f: impl FnOnce(&mut Value)) -> String {
        let now = self.call("GET", "/v1/vm/state", Value::Null).unwrap();
        let mut intent = now["intent"].clone();
        f(&mut intent);
        let r = self.call("POST", "/v1/vm/change", json!({ "change": { "revision": now["revision"], "intent": intent }, "confirm_secs": 60 })).unwrap();
        r["pending"]["id"].as_str().unwrap().into()
    }

    fn keep(&self, id: &str) {
        self.call("POST", "/v1/vm/confirm", json!({ "id": id })).unwrap();
    }

    /// With a limit, or none, for the card of the first one.
    fn plug(&self, limit: Option<u32>) -> (Value, Value) {
        let card = |vm: u8, net: &str, ip: &str| json!({ "vm": vm, "network": net, "mac": format!("52:54:00:00:00:{vm:02x}"), "ips": [ip], "running": true, "cable": true });
        let mut cards = json!([card(1, "lan", "10.20.0.2"), card(2, "lan", "10.20.0.3"), card(3, "other", "10.30.0.4")]);
        cards[0]["limit"] = json!(limit);
        let plugged = self.call("PUT", "/v1/vm/ports", json!({ "vms": [1, 2, 3], "cards": cards })).unwrap();
        (cards, plugged)
    }

    /// Two networks that are open, with their machines inside.
    fn machines(&self) {
        let net = |name: &str, n: u8| json!({ "name": name, "kind": { "local": { "node": "a" } }, "cidrs": [format!("10.{n}.0.0/24")], "dhcp": {}, "door": format!("10.{n}.0.200") });
        self.keep(&self.change(|i| i["networks"] = json!([net("lan", 20), net("other", 30)])));
        let (cards, plugged) = self.plug(None);
        for (i, p) in plugged.as_array().unwrap().iter().enumerate() {
            let (vm, far) = (format!("vm{}", i + 1), far_end(p["tap"].as_str().unwrap_or_else(|| panic!("{p}"))));
            self.ip("node", &format!("link set {far} netns {}{vm} name eth0", self.prefix));
            self.ip(&vm, &format!("link set eth0 address 52:54:00:00:00:{:02x} up", i + 1));
            self.ip(&vm, &format!("addr add {}/24 dev eth0", cards[i]["ips"][0].as_str().unwrap()));
            self.listen(&vm);
        }
        self.listen("node");
    }

    /// Makes its key and calls the node, to which it would send everything.
    fn device(&self, ns: &str, private: u8, address: &str) -> String {
        self.ip(ns, "link add wg0 type wireguard");
        self.ip(ns, &format!("addr add {address}/32 dev wg0"));
        self.inside(ns, move || {
            wg::set_key("wg0", &[private; 32], 40000).unwrap();
            wg::devices("wg0").unwrap().0.unwrap().to_string()
        })
    }

    fn connect(&self, ns: &str, node: &Value, at: &str) {
        let (node, at): (Key, SocketAddr) = (node.as_str().unwrap().parse().unwrap(), format!("{at}:{PORT}").parse().unwrap());
        self.inside(ns, move || wg::call("wg0", &node, at, &["10.0.0.0/8".parse().unwrap(), "203.0.113.0/24".parse().unwrap()]).unwrap());
        self.ip(ns, "link set wg0 up");
        self.ip(ns, "route add 10.0.0.0/8 dev wg0");
        self.ip(ns, "route add 203.0.113.0/24 dev wg0");
    }

    fn open(&self, devices: Value) -> Value {
        let s = self.call("PUT", "/v1/vm/door", json!({ "on": true, "port": PORT, "range": "10.213.0.0/20", "devices": devices })).unwrap();
        assert_eq!(s["problems"], json!([]), "{s}");
        s
    }
}

fn device(key: &str, address: &str, machines: &[u8]) -> Value {
    json!({ "key": key, "address": address, "machines": machines })
}

#[test]
#[ignore = "needs Linux, root, iproute2, nftables and WireGuard"]
fn devices_reach_their_machines_and_nothing_else() {
    only_their_machines("reach", false);
}

/// As with Docker, or with whatever else made the node a router.
#[test]
#[ignore = "needs Linux, root, iproute2, nftables and WireGuard"]
fn a_node_that_is_a_router_is_not_one_for_the_devices_nor_for_the_machines() {
    only_their_machines("router", true);
}

fn only_their_machines(name: &str, routes: bool) {
    let mut lab = Lab::new(name);
    println!("this computer routes: {}, and a new namespace: {}", std::fs::read_to_string("/proc/sys/net/ipv4/ip_forward").unwrap().trim(), lab.routes());
    lab.around(routes);
    let as_it_was = if routes { "11" } else { "00" };
    // What the node does for the others, so that a silence further on is because of us.
    let others = |lab: &Lab| {
        assert_eq!(lab.routes(), as_it_was);
        assert_eq!((lab.reaches("phone", "198.51.100.2"), lab.hears("phone", "laptop", "198.51.100.2"), lab.hears("phone", "outside", "2001:db8:99::2")), (routes, routes, routes));
    };
    if routes {
        wait("the node routes for the others", || lab.hears("phone", "outside", "2001:db8:99::2"));
    }
    others(&lab);
    lab.serve();
    lab.machines();
    others(&lab);
    let (phone, laptop) = (lab.device("phone", 7, "10.213.0.2"), lab.device("laptop", 9, "10.213.0.3"));
    let both = |a: &[u8], b: &[u8]| json!([device(&phone, "10.213.0.2", a), device(&laptop, "10.213.0.3", b)]);
    let s = lab.open(both(&[1], &[2, 3]));
    lab.connect("phone", &s["key"], "192.0.2.1");
    lab.connect("laptop", &s["key"], "198.51.100.1");

    wait("the phone reaches its machine", || lab.reaches("phone", "10.20.0.2"));
    let (mut held, from) = lab.call_to("phone", "10.20.0.2").unwrap();
    assert_eq!(from, "10.20.0.200", "machines need no route: they see the door");
    assert_eq!(lab.call_to("laptop", "10.30.0.4").unwrap().1, "10.30.0.200");
    assert!(lab.reaches("laptop", "10.20.0.3"));
    let nowhere = |lab: &Lab| {
        for (ns, to) in [
            ("phone", "10.20.0.3"), ("phone", "10.30.0.4"), ("laptop", "10.20.0.2"), // machines of the other one
            ("phone", "10.213.0.3"), ("laptop", "10.213.0.2"), // the other device
            ("phone", "203.0.113.1"), ("phone", "10.20.0.200"), ("phone", "10.20.0.254"), // the node
            ("vm1", "10.20.0.200"), ("vm1", "10.213.0.2"), ("vm3", "10.20.0.2"), // from the machines
        ] {
            assert!(!lab.reaches(ns, to), "{ns} reaches {to}");
        }
    };
    nowhere(&lab);
    // A route by hand changes nothing: the node does not carry packets for its machines.
    lab.ip("vm1", "route add default via 10.20.0.200");
    nowhere(&lab);
    assert!(!lab.reaches("vm1", "10.30.0.4") && !lab.reaches("vm1", "198.51.100.1"));
    others(&lab);
    // Nothing goes even one way, also with routes in the node that would take it there.
    assert!(lab.hears("phone", "vm1", "10.20.0.2"), "this is how it is when it arrives");
    lab.ip("vm1", "addr add 2001:db8:20::2/64 dev eth0 nodad");
    let mac = sh(&format!("ip netns exec {}node cat /sys/class/net/oxs-lan/address", lab.prefix));
    lab.ip("vm1", &format!("neigh add fe80::1 lladdr {} dev eth0", mac.trim()));
    lab.ip("vm1", "route add default via fe80::1 dev eth0");
    lab.ip("node", "route add 10.20.0.0/24 dev oxs-lan");
    lab.ip("node", "route add 10.213.0.0/20 dev oxw-door");
    for (from, to, at) in [
        ("vm1", "outside", "203.0.113.130"), ("vm1", "outside", "2001:db8:99::2"), ("vm1", "laptop", "198.51.100.2"), ("vm1", "phone", "10.213.0.2"), ("vm1", "node", "10.20.0.200"),
        ("vm1", "node", "203.0.113.1"), ("phone", "outside", "203.0.113.130"), ("phone", "node", "203.0.113.1"), ("phone", "laptop", "10.213.0.3"), ("phone", "vm2", "10.20.0.3"),
        ("phone", "vm3", "10.30.0.4"), ("outside", "vm1", "10.20.0.2"), ("outside", "phone", "10.213.0.2"),
    ] {
        assert!(!lab.hears(from, to, at), "{from} sends to {to} at {at}");
    }
    assert!(!lab.reaches("outside", "10.20.0.2") && !lab.reaches("outside", "10.213.0.2"));
    let six = "cat /proc/sys/net/ipv6/conf/oxw-door/disable_ipv6 /proc/sys/net/ipv6/conf/oxs-*/disable_ipv6 /proc/sys/net/ipv6/conf/oxr-*/disable_ipv6";
    let six = sh(&format!("ip netns exec {}node sh -c '{six}'", lab.prefix));
    assert_eq!(six.split_whitespace().collect::<Vec<_>>(), ["1"; 5], "neither the devices nor the cables have IPv6");
    lab.ip("node", "route del 10.20.0.0/24 dev oxs-lan");
    lab.ip("node", "route del 10.213.0.0/20 dev oxw-door");
    // Large packets, both ways.
    let big = vec![7u8; 300_000];
    let (mut a, mut b) = (held.try_clone().unwrap(), vec![0; big.len()]);
    let sent = big.clone();
    let t = std::thread::spawn(move || a.write_all(&sent).unwrap());
    held.read_exact(&mut b).unwrap();
    t.join().unwrap();
    assert!(b == big);

    // A machine that sends more than what fits is told, and cuts it: the first one is lost.
    let (m, p) = (lab.inside("vm1", || UdpSocket::bind("0.0.0.0:0").unwrap()), lab.inside("phone", || UdpSocket::bind("0.0.0.0:0").unwrap()));
    for s in [&m, &p] {
        s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    }
    let mut b = [0; 2000];
    p.send_to(b"x", ("10.20.0.2", m.local_addr().unwrap().port())).unwrap();
    let (_, back) = m.recv_from(&mut b).unwrap();
    for _ in 0..3 {
        m.send_to(&[7; 1472], back).unwrap();
        std::thread::sleep(Duration::from_millis(50));
    }
    let got = p.recv_from(&mut b).map(|(n, _)| n);
    assert_eq!(got.ok(), Some(1472), "nobody told the machine: {}", lab.ip("vm1", "route get 10.20.0.200"));

    // A machine that forgets where the door is asks, and is told.
    let door = || lab.ip("vm1", "neigh show 10.20.0.200");
    lab.ip("vm1", "neigh flush to 10.20.0.200");
    assert!(alive(&mut held), "what was open stops when the machine forgets the door: {}", door());
    assert!(door().contains(mac.trim()), "{}", door());

    // Another machine says that it is the door, and even so the answers go where they should.
    lab.ip("vm2", "addr add 10.20.0.200/24 dev eth0");
    lab.ip("vm1", "neigh flush to 10.20.0.200");
    let _ = Command::new("ip").args(["netns", "exec", &format!("{}vm2", lab.prefix), "ping", "-c2", "-W1", "-I", "10.20.0.200", "10.20.0.2"]).stdout(Stdio::null()).status();
    println!("what the machine knows while another one says that it is the door: {}", door());
    assert!(alive(&mut held), "what was open stops: {}", door());
    assert!(lab.reaches("phone", "10.20.0.2"), "nothing new begins: {}", door());
    assert!(door().contains(mac.trim()), "it believes the other one: {}", door());
    lab.ip("vm2", "addr del 10.20.0.200/24 dev eth0");

    // Without the machine, what was open is cut, and it is back when it is given again.
    lab.open(both(&[], &[2, 3]));
    assert!(!alive(&mut held), "a connection that was open goes on");
    assert!(!lab.reaches("phone", "10.20.0.2") && lab.reaches("laptop", "10.20.0.3"));
    lab.open(both(&[1], &[2, 3]));
    wait("it is back", || lab.reaches("phone", "10.20.0.2"));

    // The device is cut also while a change of the networks waits to be confirmed.
    let (mut held, _) = lab.call_to("phone", "10.20.0.2").unwrap();
    let id = lab.change(|i| i["networks"].as_array_mut().unwrap().push(json!({ "name": "new", "kind": { "local": { "node": "a" } }, "cidrs": ["10.50.0.0/24"] })));
    let start = Instant::now();
    let s = lab.open(json!([device(&laptop, "10.213.0.3", &[2, 3])]));
    println!("a device is cut in {:?}", start.elapsed());
    assert_eq!(s["devices"].as_array().unwrap().len(), 1);
    assert!(!alive(&mut held) && !lab.reaches("phone", "10.20.0.2") && lab.reaches("laptop", "10.30.0.4"));
    assert!(s["devices"][0]["last"].is_number() && s["devices"][0]["from"] == "198.51.100.2" && s["devices"][0]["received"].as_u64() > Some(0), "{s}");
    lab.keep(&id);
    assert!(lab.reaches("laptop", "10.30.0.4"));

    // Without the module, everything stays as it is.
    let (mut held, _) = lab.call_to("laptop", "10.30.0.4").unwrap();
    lab.kill();
    assert!(alive(&mut held) && lab.reaches("laptop", "10.20.0.3") && !lab.reaches("phone", "10.20.0.2"));
    // As when the node starts: nothing is left, and it all comes back by itself.
    let gone = "nft flush ruleset; ip link delete oxw-door; ip link delete oxr-lan; ip link delete oxr-other; ip rule flush; ip rule add from all lookup main pref 32766";
    sh(&format!("ip netns exec {}node sh -ec '{gone}'", lab.prefix));
    lab.serve();
    wait("the laptop is back after the node started", || lab.reaches("laptop", "10.20.0.3"));
    // And with the drive full: nothing can be written, so no file says that the networks are back.
    lab.kill();
    let blocked = ["applied.tmp", "change.tmp", "fronts.tmp"].map(|f| lab.dir.join("data").join(f));
    blocked.iter().for_each(|b| std::fs::create_dir(b).unwrap());
    sh(&format!("ip netns exec {}node sh -ec '{gone}'", lab.prefix));
    lab.serve();
    wait("the laptop is back after the node started with its drive full", || lab.reaches("laptop", "10.20.0.3"));
    blocked.iter().for_each(|b| std::fs::remove_dir(b).unwrap());
    assert!(!lab.reaches("phone", "10.20.0.2"));

    // Something of it breaks while nobody asks.
    lab.ip("node", "link delete oxw-door");
    wait("it is mended", || lab.reaches("laptop", "10.20.0.3"));

    // A network that is closed, and all of it.
    lab.keep(&lab.change(|i| drop(i["networks"][1].as_object_mut().unwrap().remove("door"))));
    assert!(!lab.reaches("laptop", "10.30.0.4") && lab.reaches("laptop", "10.20.0.3"));
    lab.call("PUT", "/v1/vm/door", json!({ "on": false, "port": PORT, "range": "10.213.0.0/20", "devices": [] })).unwrap();
    assert!(!lab.reaches("laptop", "10.20.0.3"));
    let left = sh(&format!("ip netns exec {}node sh -ec 'ip link; ip rule; ip route show table all; nft list tables'", lab.prefix));
    others(&lab);
    assert!(!left.contains("oxw-door") && !left.contains("14793") && !left.contains("oxhive_door"), "{left}");
}

/// What comes from a device does not go through the rules of the machine, and has the limit all the same.
#[test]
#[ignore = "needs Linux, root, iproute2, nftables and WireGuard"]
fn a_device_does_not_go_past_the_limit_of_a_card() {
    let mut lab = Lab::new("limit");
    lab.serve();
    lab.machines();
    let phone = lab.device("phone", 7, "10.213.0.2");
    let s = lab.open(json!([device(&phone, "10.213.0.2", &[1, 2])]));
    lab.connect("phone", &s["key"], "192.0.2.1");
    wait("the phone reaches its machine", || lab.reaches("phone", "10.20.0.2"));
    let (mut held, _) = lab.call_to("phone", "10.20.0.2").unwrap();
    // There and back.
    let takes_to = |lab: &Lab, to: &str| {
        let (mut c, _) = lab.call_to("phone", to).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let (mut a, big, start) = (c.try_clone().unwrap(), vec![7u8; 5_000_000], Instant::now());
        let mut back = vec![0; big.len()];
        let t = std::thread::spawn(move || a.write_all(&big).unwrap());
        c.read_exact(&mut back).unwrap();
        t.join().unwrap();
        println!("5 MB to {to} and back in {:?}", start.elapsed());
        start.elapsed()
    };
    let (quick, takes) = (Duration::from_secs(1), |lab: &Lab| takes_to(lab, "10.20.0.2"));
    assert!(takes(&lab) < quick);
    let tap = lab.plug(Some(10)).1[0]["tap"].as_str().unwrap().to_string();
    // Another machine for the same device, and the node itself, are as before.
    let slow = |lab: &Lab| {
        assert!(takes(lab) > Duration::from_secs(2));
        assert!(takes_to(lab, "10.20.0.3") < quick && takes_to(lab, "192.0.2.1") < quick);
    };
    slow(&lab);
    assert!(alive(&mut held), "what was open is cut");
    // Of what was sent to it, and not only of what it answered.
    let chain = sh(&format!("ip netns exec {}node nft list chain bridge oxhive_net to_{tap}", lab.prefix));
    assert!(chain.contains("limit rate over") && !chain.contains("packets 0 "), "{chain}");
    // Without the module, when it comes back, and when the node starts with nothing left.
    lab.kill();
    slow(&lab);
    lab.serve();
    slow(&lab);
    lab.kill();
    sh(&format!("ip netns exec {}node nft flush ruleset", lab.prefix));
    lab.serve();
    wait("the phone is back", || lab.reaches("phone", "10.20.0.2"));
    slow(&lab);
    lab.plug(None);
    assert!(takes(&lab) < quick && alive(&mut held));
}

#[test]
#[ignore = "needs Linux, root, iproute2, nftables and WireGuard"]
fn what_is_of_others_is_left_alone_and_said() {
    let mut lab = Lab::new("others");
    lab.serve();
    lab.machines();
    let phone = lab.device("phone", 7, "10.213.0.2");
    let ask = |port: u16, on: bool| json!({ "on": on, "port": port, "range": "10.213.0.0/20", "devices": [device(&phone, "10.213.0.2", &[1])] });
    let taken = lab.inside("node", || std::net::UdpSocket::bind("0.0.0.0:14794").unwrap());
    let e = lab.call("PUT", "/v1/vm/door", ask(PORT, true)).unwrap_err();
    assert!(e.contains("another program uses UDP port 14794"), "{e}");
    drop(taken);
    let s = lab.call("PUT", "/v1/vm/door", ask(PORT, true)).unwrap();
    lab.connect("phone", &s["key"], "192.0.2.1");
    wait("the phone reaches its machine", || lab.reaches("phone", "10.20.0.2"));

    lab.call("PUT", "/v1/vm/door", ask(PORT, false)).unwrap();
    lab.ip("node", "link add oxw-door type wireguard");
    lab.ip("node", "link set oxw-door alias mine up");
    let e = lab.call("PUT", "/v1/vm/door", ask(PORT, true)).unwrap_err();
    assert!(e.contains("did not create"), "{e}");
    assert!(lab.ip("node", "link show oxw-door").contains("alias mine"));
}
