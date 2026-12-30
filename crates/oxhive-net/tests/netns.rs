//! Real connectivity and blocking with network namespaces. Linux and root only:
//!
//!   CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER="sudo -n" \
//!     cargo test -p oxhive-net --test netns -- --ignored --test-threads=1
//!
//! Everything happens inside `oxhtest-…` namespaces, deleted at the end, also on failure;
//! those left by an interrupted run are cleaned up at the start. The machine's own network
//! is not touched.
#![cfg(target_os = "linux")]

use oxhive_net::{Desired, compile};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Output, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

const PREFIX: &str = "oxhtest-";
const PAYLOAD: usize = 200_000; // several full packets: tests the MTU too

struct Lab {
    prefix: String,
    dir: PathBuf,
    children: Vec<Child>,
}

fn run(cmd: &[&str]) -> Output {
    Command::new(cmd[0]).args(&cmd[1..]).stdin(Stdio::null()).output().unwrap_or_else(|e| panic!("{cmd:?}: {e}"))
}

fn ok(cmd: &[&str]) -> String {
    let o = run(cmd);
    assert!(o.status.success(), "{cmd:?}: {}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn delete_namespaces(prefix: &str) {
    let list = run(&["ip", "netns", "list"]);
    for l in String::from_utf8_lossy(&list.stdout).lines() {
        if let Some(n) = l.split_whitespace().next().filter(|n| n.starts_with(prefix)) {
            run(&["ip", "netns", "delete", n]);
        }
    }
}

impl Drop for Lab {
    fn drop(&mut self) {
        for c in &mut self.children {
            let _ = c.kill();
            let _ = c.wait();
        }
        delete_namespaces(&self.prefix);
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Lab {
    fn new() -> Lab {
        delete_namespaces(PREFIX);
        let id = std::process::id();
        let dir = std::env::temp_dir().join(format!("{PREFIX}{id}"));
        let lab = Lab { prefix: format!("{PREFIX}{id}-"), dir, children: vec![] };
        std::fs::create_dir_all(&lab.dir).unwrap();
        for n in ["a", "b", "lan", "web", "db", "other"] {
            ok(&["ip", "netns", "add", &lab.ns(n)]);
            lab.ip(n, "link set lo up");
        }
        lab
    }

    fn ns(&self, n: &str) -> String {
        format!("{}{n}", self.prefix)
    }

    fn ip(&self, ns: &str, args: &str) -> String {
        let ns = self.ns(ns);
        let mut c = vec!["ip", "-n", &ns];
        c.extend(args.split_whitespace());
        ok(&c)
    }

    fn inside(&self, ns: &str, cmd: &[&str]) -> Output {
        let ns = self.ns(ns);
        let mut c = vec!["ip", "netns", "exec", &ns];
        c.extend(cmd);
        run(&c)
    }

    fn cable(&self, a: (&str, &str), b: (&str, &str)) {
        let (na, nb) = (self.ns(a.0), self.ns(b.0));
        ok(&["ip", "link", "add", a.1, "netns", &na, "type", "veth", "peer", "name", b.1, "netns", &nb]);
        self.ip(a.0, &format!("link set {} up", a.1));
        self.ip(b.0, &format!("link set {} up", b.1));
    }

    fn net(&self, node: &str, args: &[&str]) -> (Option<i32>, String) {
        let data = self.dir.join(node);
        let mut c = vec![env!("CARGO_BIN_EXE_oxhive-net"), "--data", data.to_str().unwrap()];
        c.extend(args);
        let o = self.inside(node, &c);
        let text = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        println!("[{node}] {args:?}\n{text}");
        (o.status.code(), text)
    }

    fn apply(&self, node: &str, d: &Desired, extra: &[&str]) -> (Option<i32>, String) {
        let file = self.dir.join("network.json");
        std::fs::write(&file, serde_json::to_vec(d).unwrap()).unwrap();
        let name = format!("node-{node}");
        let mut args = vec!["apply", "--file", file.to_str().unwrap(), "--node", &name];
        args.extend(extra);
        self.net(node, &args)
    }

    /// The machines of `lan`, each one in its namespace.
    fn plug(&self, d: &Desired) {
        for tap in compile(d, "node-a").unwrap().taps {
            let p = d.ports.iter().find(|p| p.vm == tap.vm).unwrap();
            self.cable(("a", &tap.name), (&tap.vm, "eth0"));
            self.ip(&tap.vm, "link set eth0 down");
            self.ip(&tap.vm, &format!("link set eth0 address {}", p.mac));
            self.ip(&tap.vm, "link set eth0 up");
            self.ip(&tap.vm, &format!("addr add {}/24 dev eth0", p.ips[0]));
            self.ip(&tap.vm, &format!("addr add fd00:1::5054:ff:fe00:{}/64 dev eth0 nodad", p.ips[0].octets()[3] - 10));
            self.ip("a", &format!("link set {} master {}", tap.name, tap.bridge));
        }
    }

    fn helper(&self, ns: &str, role: &str, addr: &str) -> Command {
        let mut c = Command::new("ip");
        c.args(["netns", "exec", &self.ns(ns)]).arg(std::env::current_exe().unwrap());
        c.args(["--ignored", "--exact", "helper", "--nocapture"]);
        c.env("OXHTEST_ROLE", role).env("OXHTEST_ADDR", addr);
        c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        c
    }

    fn listen(&mut self, ns: &str, addr: &str) {
        let c = self.helper(ns, "listen", addr).spawn().unwrap();
        self.children.push(c);
        let port = addr.rsplit(':').next().unwrap();
        wait(&format!("listening on {addr}"), || {
            String::from_utf8_lossy(&self.inside(ns, &["ss", "-Hltn"]).stdout).contains(&format!(":{port} "))
        });
    }

    fn connects(&self, ns: &str, addr: &str) -> bool {
        self.helper(ns, "connect", addr).status().unwrap().success()
    }

    fn reaches(&self, ns: &str, addr: &str) {
        wait(&format!("{ns} reaches {addr}"), || self.connects(ns, addr));
    }

    fn cannot_reach(&self, ns: &str, addr: &str) {
        assert!(!self.connects(ns, addr), "{ns} should not reach {addr}");
    }
}

fn wait(what: &str, mut f: impl FnMut() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(start.elapsed() < Duration::from_secs(15), "did not happen: {what}");
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Not a test: this is the program that runs inside each "VM".
#[test]
#[ignore = "only run by the others of this file"]
fn helper() {
    let (Ok(role), Ok(addr)) = (std::env::var("OXHTEST_ROLE"), std::env::var("OXHTEST_ADDR")) else { return };
    match role.as_str() {
        "call" => return call(&addr),
        "tap" => return tap(&addr),
        "swallow" => return swallow(&addr),
        "speed" => return speed(&addr),
        "echo" => return echo(&addr),
        "keep" => return keep(&addr),
        "reserved" => return reserved(&addr),
        _ => {}
    }
    let mut buf = vec![7; PAYLOAD];
    if role == "listen" {
        for s in TcpListener::bind(&addr).unwrap().incoming() {
            let mut s = s.unwrap();
            let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
            let _ = s.read_exact(&mut buf).and_then(|()| s.write_all(&buf));
        }
    }
    let mut s = TcpStream::connect_timeout(&addr.parse().unwrap(), Duration::from_secs(2)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    s.set_write_timeout(Some(Duration::from_secs(5))).unwrap();
    s.write_all(&buf).unwrap();
    s.read_exact(&mut buf).unwrap();
}

fn swallow(addr: &str) {
    for s in TcpListener::bind(addr).unwrap().incoming() {
        std::thread::spawn(move || std::io::copy(&mut s.unwrap(), &mut std::io::sink()));
    }
}

fn echo(addr: &str) {
    for s in TcpListener::bind(addr).unwrap().incoming() {
        std::thread::spawn(move || {
            let s = s.unwrap();
            std::io::copy(&mut s.try_clone().unwrap(), &mut &s)
        });
    }
}

/// A connection that stays open. It ends if it goes 3 seconds without an answer.
fn keep(addr: &str) {
    let mut s = TcpStream::connect_timeout(&addr.parse().unwrap(), Duration::from_secs(2)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    println!("open");
    loop {
        s.write_all(b"x").unwrap();
        s.read_exact(&mut [0]).unwrap();
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// One frame to each of the addresses that a switch keeps for itself, from `mac`.
fn reserved(mac: &str) {
    unsafe extern "C" {
        fn socket(domain: i32, kind: i32, protocol: i32) -> i32;
        fn sendto(fd: i32, data: *const u8, len: usize, flags: i32, to: *const u8, to_len: u32) -> isize;
    }
    let mac: Vec<u8> = mac.split(':').map(|b| u8::from_str_radix(b, 16).unwrap()).collect();
    let card: u32 = std::fs::read_to_string("/sys/class/net/eth0/ifindex").unwrap().trim().parse().unwrap();
    // SAFETY: a new descriptor, which ends with this program.
    let fd = unsafe { socket(17, 3, 0) }; // AF_PACKET, SOCK_RAW
    assert!(fd >= 0, "{}", std::io::Error::last_os_error());
    let mut to = [0u8; 20];
    to[..2].copy_from_slice(&17u16.to_ne_bytes());
    to[4..8].copy_from_slice(&card.to_ne_bytes());
    for last in 0..16 {
        let mut frame = [&[1, 0x80, 0xc2, 0, 0, last][..], &mac, &[0x88, 0xb5]].concat();
        frame.resize(60, 0);
        // SAFETY: both are whole and are only read.
        let n = unsafe { sendto(fd, frame.as_ptr(), frame.len(), 0, to.as_ptr(), 20) };
        assert_eq!(n, 60, "{}", std::io::Error::last_os_error());
    }
}

/// Mbit per second that arrive, once it has settled.
fn speed(addr: &str) {
    let mut s = TcpStream::connect_timeout(&addr.parse().unwrap(), Duration::from_secs(2)).unwrap();
    s.set_write_timeout(Some(Duration::from_secs(10))).unwrap();
    // What waits in this end is little, and it is the same at the beginning and at the end.
    rustix::net::sockopt::set_socket_send_buffer_size(&s, 128 << 10).unwrap();
    let (buf, start, mut sent) = (vec![7; 16 << 10], Instant::now(), 0);
    while start.elapsed() < Duration::from_secs(6) {
        s.write_all(&buf).unwrap();
        if start.elapsed() > Duration::from_secs(2) {
            sent += buf.len();
        }
    }
    println!("speed {}", sent as f64 * 8.0 / 4e6);
}

fn desired() -> Desired {
    Desired::from_json(
        r#"{
        "nodes": [{"name":"node-a","ip":"192.0.2.1"},{"name":"node-b","ip":"192.0.2.2"}],
        "networks": [{"name":"internal","kind":{"vxlan":{"vni":100,"nodes":["node-a","node-b"]}},"cidrs":["10.10.0.0/24"]}],
        "ports": [
          {"vm":"web","network":"internal","mac":"52:54:00:00:00:01","ips":["10.10.0.11"]},
          {"vm":"db","network":"internal","mac":"52:54:00:00:00:02","ips":["10.10.0.12"]},
          {"vm":"other","network":"internal","mac":"52:54:00:00:00:03","ips":["10.10.0.13"]}],
        "groups": [{"name":"web","vms":["web"]},{"name":"db","vms":["db"]},{"name":"other","vms":["other"]}],
        "rules": [
          {"name":"web-to-db","from":{"group":"web"},"to":"db","services":["tcp/5432"]},
          {"name":"other-to-web","from":{"group":"other"},"to":"web","services":["tcp/443"]}]
        }"#,
    )
    .unwrap()
}

/// Everything that is read of each interface, beside what `ip` says of the same ones.
#[test]
#[ignore = "needs Linux, root, iproute2 and nftables"]
fn interfaces_are_read_as_they_are() {
    let lab = Lab::new();
    lab.cable(("a", "card0"), ("b", "card0"));
    lab.cable(("a", "card1"), ("a", "card2"));
    for c in [
        "link set card0 mtu 1400 alias mine", "link add sw0 type bridge", "link add v5 link card1 type vlan id 5",
        "link add x0 type vxlan id 100 local 192.0.2.1 dstport 14789 nolearning", "link add g0 type geneve id 77 remote 2001:db8::7 dstport 14791",
        "link set x0 master sw0", "link set g0 master sw0", "link set g0 type bridge_slave isolated on", "link set x0 up",
        "link add bo0 type bond mode active-backup", "link set card2 down", "link set card2 master bo0", "link set bo0 type bond primary card2",
        "link add bo1 type bond mode 802.3ad", "link add bo2 type bond mode balance-rr",
    ] {
        lab.ip("a", c);
    }
    let there = std::fs::File::open(format!("/run/netns/{}", lab.ns("a"))).unwrap();
    let ours = std::thread::spawn(move || {
        rustix::thread::move_into_link_name_space(std::os::fd::AsFd::as_fd(&there), Some(rustix::thread::LinkNameSpaceType::Network)).unwrap();
        oxhive_net::links::read().unwrap()
    });
    let ours = ours.join().unwrap();
    let theirs: serde_json::Value = serde_json::from_str(&lab.ip("a", "-j link show")).unwrap();
    assert_eq!(ours.as_array().unwrap().len(), theirs.as_array().unwrap().len(), "{ours}");
    for (o, t) in ours.as_array().unwrap().iter().zip(theirs.as_array().unwrap()) {
        for k in ["ifindex", "ifname", "mtu", "link", "master"] {
            assert_eq!(o[k], t[k], "{k} of {o}, and ip says {t}");
        }
        assert_eq!(o["link_type"] == "ether", t["link_type"] == "ether", "{o}, and ip says {t}");
        for f in ["UP", "LOWER_UP"] {
            let has = |l: &serde_json::Value| l["flags"].as_array().unwrap().iter().any(|x| x == f);
            assert_eq!(has(o), has(t), "{f} of {o}, and ip says {t}");
        }
    }
    let of = |name: &str| ours.as_array().unwrap().iter().find(|l| l["ifname"] == name).unwrap().clone();
    let info = |name: &str| of(name)["linkinfo"].clone();
    assert_eq!(of("card0")["ifalias"], "mine");
    assert_eq!(info("v5"), serde_json::json!({ "info_kind": "vlan", "info_data": { "id": 5 } }));
    assert_eq!(info("x0"), serde_json::json!({ "info_kind": "vxlan", "info_data": { "id": 100, "local": "192.0.2.1", "port": 14789 }, "info_slave_data": { "isolated": false } }));
    assert_eq!(info("g0"), serde_json::json!({ "info_kind": "geneve", "info_data": { "id": 77, "remote6": "2001:db8::7", "port": 14791 }, "info_slave_data": { "isolated": true } }));
    assert_eq!(info("bo0")["info_data"], serde_json::json!({ "mode": "active-backup", "primary": "card2" }));
    assert_eq!(info("bo1")["info_data"]["mode"], "802.3ad");
    assert_eq!(info("bo2")["info_data"]["mode"], "other");
}

#[test]
#[ignore = "needs Linux, root, iproute2 and nftables"]
fn real_connectivity_and_blocking() {
    let mut lab = Lab::new();
    lab.cable(("a", "under0"), ("b", "under0"));
    lab.ip("a", "addr add 192.0.2.1/24 dev under0");
    lab.ip("b", "addr add 192.0.2.2/24 dev under0");
    lab.cable(("a", "mgmt0"), ("lan", "lan0"));
    lab.ip("a", "addr add 198.51.100.1/24 dev mgmt0");
    lab.ip("a", "route add default via 198.51.100.2");
    for n in ["a", "b"] {
        // If the machine has br_netfilter, keep the IP firewall out of the way.
        lab.inside(n, &["sysctl", "-qw", "net.bridge.bridge-nf-call-iptables=0"]);
    }
    // Foreign things must be unchanged at the end.
    lab.ip("a", "link add foreign0 type bridge");
    assert!(lab.inside("a", &["nft", "add table inet foreign; add chain inet foreign c"]).status.success());
    let foreign = |lab: &Lab| {
        let nft = lab.inside("a", &["nft", "list", "table", "inet", "foreign"]);
        nft.status.success() && lab.ip("a", "link show").contains("foreign0")
    };

    let d = desired();
    for n in ["a", "b"] {
        let (code, text) = lab.apply(n, &d, &[]);
        assert!(code == Some(0) && text.contains("Applied.") && text.contains("not encrypted"), "{text}");
        assert!(lab.apply(n, &d, &[]).1.contains("No changes."), "applying twice must do nothing");
    }

    for (tap, p) in compile(&d, "node-a").unwrap().taps.iter().zip([("db", "b", 12), ("other", "a", 13), ("web", "a", 11)]) {
        let (vm, node, host) = p;
        assert_eq!(tap.vm, vm);
        let mac = d.ports.iter().find(|x| x.vm == vm).unwrap().mac;
        lab.cable((node, &tap.name), (vm, "eth0"));
        lab.ip(vm, &format!("link set eth0 down address {mac} mtu {}", tap.mtu));
        lab.ip(vm, "link set eth0 up");
        lab.ip(vm, &format!("addr add 10.10.0.{host}/24 dev eth0"));
        lab.ip(node, &format!("link set {} mtu {} master {}", tap.name, tap.mtu, tap.bridge));
    }
    for (vm, addr) in [("db", "10.10.0.12:5432"), ("db", "10.10.0.12:22"), ("web", "10.10.0.11:443"), ("web", "10.10.0.11:80")] {
        lab.listen(vm, addr);
    }

    // Across nodes and within one node. No Oxhive process is running any more.
    lab.reaches("web", "10.10.0.12:5432");
    lab.reaches("other", "10.10.0.11:443");
    lab.cannot_reach("web", "10.10.0.12:22");
    lab.cannot_reach("other", "10.10.0.12:5432");
    lab.cannot_reach("other", "10.10.0.11:80");
    lab.cannot_reach("db", "10.10.0.11:443");

    // Spoofing: `other` first tries an IP that is not its own, then the MAC of `web`.
    lab.ip("other", "addr flush dev eth0");
    lab.ip("other", "addr add 10.10.0.111/24 dev eth0");
    lab.cannot_reach("other", "10.10.0.11:443");
    lab.ip("other", "addr flush dev eth0");
    lab.ip("other", "addr add 10.10.0.13/24 dev eth0");
    lab.reaches("other", "10.10.0.11:443");
    lab.ip("other", "link set eth0 down address 52:54:00:00:00:01");
    lab.ip("other", "link set eth0 up");
    lab.cannot_reach("other", "10.10.0.12:5432");
    lab.ip("other", "link set eth0 down address 52:54:00:00:00:03");
    lab.ip("other", "link set eth0 up");
    lab.reaches("other", "10.10.0.11:443");

    // What a switch keeps for itself does not go through its rules, so it learns nothing from it.
    let port = compile(&d, "node-a").unwrap().taps.into_iter().find(|t| t.vm == "other").unwrap().name;
    let nobody = "52:54:00:00:00:77";
    assert!(lab.helper("other", "reserved", nobody).status().unwrap().success());
    std::thread::sleep(Duration::from_millis(300));
    let known = String::from_utf8(lab.inside("a", &["bridge", "fdb", "show", "dev", &port]).stdout).unwrap();
    assert!(known.contains("52:54:00:00:00:03") && !known.contains(nobody), "{known}");
    // One that an earlier version made is put right, and once.
    let careful = |lab: &Lab| lab.ip("a", "-d link show dev oxb-internal").contains("no_linklocal_learn 1");
    assert!(careful(&lab));
    lab.ip("a", "link set oxb-internal type bridge no_linklocal_learn 0");
    let (code, text) = lab.apply("a", &d, &[]);
    assert!(code == Some(0) && text.contains("Applied.") && careful(&lab), "{text}");
    assert!(lab.apply("a", &d, &[]).1.contains("No changes."));
    lab.reaches("web", "10.10.0.12:5432");

    // A VM cannot reach the node even if the switch has an IP.
    lab.ip("a", "addr add 10.10.0.200/24 dev oxb-internal");
    lab.listen("a", "10.10.0.200:443");
    lab.cannot_reach("web", "10.10.0.200:443");
    lab.ip("a", "addr del 10.10.0.200/24 dev oxb-internal");

    // The management interface: refused without consent; unconfirmed, it reverts by itself.
    let mut risky = d.clone();
    risky.networks.push(
        serde_json::from_str(r#"{"name":"lan","kind":{"vlan":{"interfaces":{"node-a":"mgmt0"}}},"cidrs":["198.51.100.0/24"]}"#).unwrap(),
    );
    let attached = |lab: &Lab| lab.ip("a", "link show dev mgmt0").contains("master oxb-lan");
    let (code, text) = lab.apply("a", &risky, &[]);
    assert!(code == Some(2) && text.contains("default route") && !attached(&lab), "{text}");
    let accept = ["--accept-risk", "--confirm-secs", "4"];
    let (code, text) = lab.apply("a", &risky, &accept);
    assert!(code == Some(0) && attached(&lab), "{text}");
    wait("automatic revert", || !attached(&lab) && !lab.ip("a", "link show").contains("oxb-lan"));
    lab.reaches("web", "10.10.0.12:5432");
    let (_, text) = lab.apply("a", &risky, &accept);
    let id = text.lines().find_map(|l| l.split("confirm ").nth(1)).unwrap().trim();
    assert_eq!(lab.net("a", &["confirm", id]).0, Some(0));
    std::thread::sleep(Duration::from_secs(6));
    assert!(attached(&lab), "a confirmed change is not undone");
    lab.reaches("web", "10.10.0.12:5432");

    // Removal: refused with VMs connected, and afterwards it leaves no trace.
    let empty = Desired { nodes: d.nodes.clone(), ..Desired::default() };
    assert!(lab.apply("a", &empty, &[]).1.contains("has machines connected"));
    for t in compile(&d, "node-a").unwrap().taps.iter().filter(|t| t.vm != "db") {
        lab.ip("a", &format!("link delete {}", t.name));
    }
    let (code, text) = lab.apply("a", &empty, &[]);
    assert_eq!(code, Some(0), "{text}");
    let links = lab.ip("a", "link show");
    assert!(!links.contains("oxb-") && !links.contains("oxx-"), "{links}");
    let tables = lab.inside("a", &["nft", "list", "tables"]);
    assert!(!String::from_utf8_lossy(&tables.stdout).contains("oxhive"));
    assert!(foreign(&lab), "foreign things must stay intact");
}

/// Each way, between two machines of the same node, and without disturbing the other cards.
#[test]
#[ignore = "needs Linux, root, iproute2 and nftables"]
fn a_card_goes_no_faster_than_its_limit() {
    let mut lab = Lab::new();
    let mut d = Desired::from_json(
        r#"{
        "nodes": [{"name":"node-a","ip":"0.0.0.0"}],
        "networks": [{"name":"lan","kind":{"local":{"node":"node-a"}},"cidrs":["10.10.0.0/24"]}],
        "ports": [
          {"vm":"web","network":"lan","mac":"52:54:00:00:00:01","ips":["10.10.0.11"]},
          {"vm":"db","network":"lan","mac":"52:54:00:00:00:02","ips":["10.10.0.12"]},
          {"vm":"other","network":"lan","mac":"52:54:00:00:00:03","ips":["10.10.0.13"]}],
        "groups": [{"name":"all","vms":["web","db","other"]}],
        "rules": [{"name":"all","from":{"group":"all"},"to":"all","services":["tcp/5000"]}]
        }"#,
    )
    .unwrap();
    assert_eq!(lab.apply("a", &d, &[]).0, Some(0));
    for tap in compile(&d, "node-a").unwrap().taps {
        let p = d.ports.iter().find(|p| p.vm == tap.vm).unwrap();
        lab.cable(("a", &tap.name), (&tap.vm, "eth0"));
        lab.ip(&tap.vm, &format!("link set eth0 address {}", p.mac));
        lab.ip(&tap.vm, &format!("addr add {}/24 dev eth0", p.ips[0]));
        lab.ip("a", &format!("link set {} master {}", tap.name, tap.bridge));
    }
    for (vm, ip) in [("web", 11), ("db", 12)] {
        let c = lab.helper(vm, "swallow", &format!("10.10.0.{ip}:5000")).spawn().unwrap();
        lab.children.push(c);
    }
    let speed = |lab: &Lab, from: &str, to: u8| {
        let mut last = 0.0;
        wait(&format!("{from} sends to {to}"), || {
            let o = lab.helper(from, "speed", &format!("10.10.0.{to}:5000")).stdout(Stdio::piped()).output().unwrap();
            let text = String::from_utf8_lossy(&o.stdout).into_owned();
            text.split("speed ").nth(1).is_some_and(|s| { last = s.split_whitespace().next().unwrap().parse().unwrap(); true })
        });
        println!("{from} to {to}: {last} Mbit per second");
        last
    };
    assert!(speed(&lab, "web", 12) > 100.0);
    d.ports[0].limit = Some(20);
    let (code, text) = lab.apply("a", &d, &[]);
    assert_eq!(code, Some(0), "{text}");
    for (from, to) in [("web", 12), ("other", 11)] {
        let s = speed(&lab, from, to);
        assert!((14.0..24.0).contains(&s), "{from} to {to} at {s}");
    }
    assert!(speed(&lab, "other", 12) > 100.0, "the other cards have none");
    d.ports[0].limit = None;
    assert_eq!(lab.apply("a", &d, &[]).0, Some(0));
    assert!(speed(&lab, "web", 12) > 100.0);
}

/// With IPv4 and IPv6, beginning with a connection that was open before there was any rule.
#[test]
#[ignore = "needs Linux, root, iproute2 and nftables"]
fn only_what_the_rules_say_leaves_and_what_is_open_goes_on() {
    let mut lab = Lab::new();
    let mut d = Desired::from_json(
        r#"{
        "nodes": [{"name":"node-a","ip":"0.0.0.0"}],
        "networks": [{"name":"lan","kind":{"local":{"node":"node-a"}},"cidrs":["10.10.0.0/24"],"ipv6":{"cidr":"fd00:1::/64"}}],
        "ports": [
          {"vm":"web","network":"lan","mac":"52:54:00:00:00:01","ips":["10.10.0.11"]},
          {"vm":"db","network":"lan","mac":"52:54:00:00:00:02","ips":["10.10.0.12"]},
          {"vm":"other","network":"lan","mac":"52:54:00:00:00:03","ips":["10.10.0.13"]}],
        "groups": [{"name":"all","vms":["web","db","other"]},{"name":"web","vms":["web"]},{"name":"db","vms":["db"]}],
        "rules": [{"name":"all","from":{"group":"all"},"to":"all","services":["tcp/5000-5002"]}]
        }"#,
    )
    .unwrap();
    assert_eq!(lab.apply("a", &d, &[]).0, Some(0));
    lab.plug(&d);
    let (web, db, other) = (["10.10.0.11", "[fd00:1::5054:ff:fe00:1]"], ["10.10.0.12", "[fd00:1::5054:ff:fe00:2]"], ["10.10.0.13", "[fd00:1::5054:ff:fe00:3]"]);
    for (vm, port) in [("web", 5000), ("db", 5000), ("db", 5001), ("other", 5000)] {
        lab.listen(vm, &format!("[::]:{port}"));
    }
    let c = lab.helper("db", "echo", "[::]:5002").spawn().unwrap();
    lab.children.push(c);
    for ip in db.iter().chain(&other) {
        lab.reaches("web", &format!("{ip}:5000"));
    }
    let mut open: Vec<Child> = db.iter().map(|ip| {
        let mut c = lab.helper("web", "keep", &format!("{ip}:5002")).stdout(Stdio::piped()).spawn().unwrap();
        let mut said = BufReader::new(c.stdout.take().unwrap()).lines().map_while(std::io::Result::ok);
        assert!(said.any(|l| l.contains("open")), "a connection that stays open");
        c
    }).collect();

    let exits = |v: serde_json::Value| serde_json::from_value(v).unwrap();
    d.exits = exits(serde_json::json!([{ "name": "to-db", "from": "web", "to": { "group": "db" }, "services": ["tcp/5000"] }]));
    let (code, text) = lab.apply("a", &d, &[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(lab.apply("a", &d, &[]).1.contains("No changes."), "the kernel says it as it was written");
    // Its neighbours have to be found again with the rules on.
    lab.ip("web", "neigh flush all");
    for i in 0..2 {
        lab.reaches("web", &format!("{}:5000", db[i]));
        lab.cannot_reach("web", &format!("{}:5001", db[i]));
        lab.cannot_reach("web", &format!("{}:5000", other[i]));
        // It answers whoever may call it, and the others go on as before.
        lab.reaches("other", &format!("{}:5000", web[i]));
        lab.reaches("other", &format!("{}:5001", db[i]));
    }
    std::thread::sleep(Duration::from_secs(4));
    for c in &mut open {
        assert!(c.try_wait().unwrap().is_none(), "what was open goes on");
    }

    d.exits = exits(serde_json::json!([{ "name": "none", "from": "web", "to": "nowhere" }]));
    assert_eq!(lab.apply("a", &d, &[]).0, Some(0));
    for ip in &db {
        lab.cannot_reach("web", &format!("{ip}:5000"));
    }
    for (to, i) in [(serde_json::json!({ "cidr": "10.10.0.13" }), 0), (serde_json::json!({ "cidr6": "fd00:1::5054:ff:fe00:3" }), 1)] {
        d.exits = exits(serde_json::json!([{ "name": "one", "from": "web", "to": to, "services": ["tcp/5000"] }]));
        assert_eq!(lab.apply("a", &d, &[]).0, Some(0));
        lab.reaches("web", &format!("{}:5000", other[i]));
        lab.cannot_reach("web", &format!("{}:5000", other[1 - i]));
        lab.cannot_reach("web", &format!("{}:5000", db[i]));
    }
    // Without rules, as before there were any.
    d.exits.clear();
    assert_eq!(lab.apply("a", &d, &[]).0, Some(0));
    for ip in db.iter().chain(&other) {
        lab.reaches("web", &format!("{ip}:5000"));
    }
    for mut c in open {
        assert!(c.try_wait().unwrap().is_none(), "and until the end");
        let _ = c.kill();
        let _ = c.wait();
    }
}

#[test]
#[ignore = "needs Linux, root, iproute2 and nftables"]
fn what_is_seen_is_written_down_and_changes_nothing() {
    let mut lab = Lab::new();
    let d = Desired::from_json(
        r#"{
        "nodes": [{"name":"node-a","ip":"0.0.0.0"}],
        "networks": [{"name":"lan","kind":{"local":{"node":"node-a"}},"cidrs":["10.10.0.0/24"],"ipv6":{"cidr":"fd00:1::/64"}}],
        "ports": [
          {"vm":"web","network":"lan","mac":"52:54:00:00:00:01","ips":["10.10.0.11"]},
          {"vm":"db","network":"lan","mac":"52:54:00:00:00:02","ips":["10.10.0.12"]}],
        "groups": [{"name":"all","vms":["web","db"]}],
        "rules": [{"name":"all","from":{"group":"all"},"to":"all","services":["tcp/5000-5002"]}]
        }"#,
    )
    .unwrap();
    assert_eq!(lab.apply("a", &d, &[]).0, Some(0));
    lab.plug(&d);
    lab.listen("db", "[::]:5000");
    let c = lab.helper("db", "echo", "[::]:5001").spawn().unwrap();
    lab.children.push(c);
    lab.reaches("web", "10.10.0.12:5000");
    // Open before anybody looks, and quiet: it will never look new.
    let mut open = lab.helper("web", "keep", "10.10.0.12:5001").stdout(Stdio::piped()).spawn().unwrap();
    let mut said = BufReader::new(open.stdout.take().unwrap()).lines().map_while(std::io::Result::ok);
    assert!(said.any(|l| l.contains("open")), "a connection that stays open");

    lab.serve();
    let there = |lab: &Lab| lab.inside("a", &["nft", "list", "table", "bridge", "oxhive_seen"]).status.success();
    let body = serde_json::json!({ "network": "lan" });
    assert_eq!(lab.call("GET", "/v1/vm/seen", serde_json::Value::Null), serde_json::json!([]));
    std::thread::sleep(Duration::from_secs(6));
    assert!(!there(&lab), "off until somebody asks");
    lab.call("PUT", "/v1/vm/seen", serde_json::json!({ "network": "lan", "on": true }));
    wait("the table", || there(&lab));
    std::thread::sleep(Duration::from_secs(1));
    for ip in ["10.10.0.12", "[fd00:1::5054:ff:fe00:2]"] {
        lab.reaches("web", &format!("{ip}:5000"));
        // Allowed, but nobody listens; and one that is not allowed.
        lab.cannot_reach("web", &format!("{ip}:5002"));
        lab.cannot_reach("web", &format!("{ip}:5003"));
    }
    println!("{}", String::from_utf8_lossy(&lab.inside("a", &["nft", "list", "table", "bridge", "oxhive_seen"]).stdout));
    // When it ends well, the last minutes are written.
    let mut c = lab.children.pop().unwrap();
    ok(&["kill", "-TERM", &c.id().to_string()]);
    c.wait().unwrap();
    wait("the table goes away", || !there(&lab));
    lab.reaches("web", "10.10.0.12:5000");
    lab.serve();
    let seen = lab.call("POST", "/v1/vm/seen/read", body.clone());
    println!("{seen}");
    let mut lines: Vec<_> = seen["lines"].as_array().unwrap().iter().map(|l| format!("{} {} > {} {} {}{}", l["from_vm"].as_str().unwrap(), l["from"]["ip"].as_str().unwrap(), l["to_vm"].as_str().unwrap(), l["to"]["ip"].as_str().unwrap(), l["service"].as_str().unwrap(), if l["before"] == true { " before" } else { "" })).collect();
    lines.sort();
    assert_eq!(lines, [
        "web 10.10.0.11 > db 10.10.0.12 tcp/5000", "web 10.10.0.11 > db 10.10.0.12 tcp/5001 before",
        "web fd00:1::5054:ff:fe00:1 > db fd00:1::5054:ff:fe00:2 tcp/5000",
    ], "neither what nobody answered nor what was refused");
    assert_eq!(seen["fault"], serde_json::Value::Null);
    let mut refused: Vec<_> = seen["refused"].as_array().unwrap().iter().map(|l| format!("{} > {} {}", l["from"]["ip"].as_str().unwrap(), l["to"]["ip"].as_str().unwrap(), l["service"].as_str().unwrap())).collect();
    refused.sort();
    assert_eq!(refused, ["10.10.0.11 > 10.10.0.12 tcp/5003", "fd00:1::5054:ff:fe00:1 > fd00:1::5054:ff:fe00:2 tcp/5003"], "what the rules stopped, and not what nobody listens to");

    // Killed at once: the kernel takes the table away, and it begins again.
    wait("the table again", || there(&lab));
    lab.kill_last();
    wait("the table goes away with it", || !there(&lab));
    lab.reaches("web", "10.10.0.12:5000");
    lab.serve();
    wait("the table once more", || there(&lab));
    lab.call("POST", "/v1/vm/seen/forget", body.clone());
    let lines = |lab: &Lab| lab.call("POST", "/v1/vm/seen/read", serde_json::json!({ "network": "lan" }))["lines"].as_array().unwrap().iter().map(|l| l["service"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    wait("only what is open is left after deleting it", || lines(&lab) == ["tcp/5001"]);
    lab.call("PUT", "/v1/vm/seen", serde_json::json!({ "network": "lan", "on": false }));
    wait("the table goes away when it is turned off", || !there(&lab));
    assert!(open.try_wait().unwrap().is_none(), "what was open goes on");
    let _ = open.kill();
    let _ = open.wait();
}

// ---- The ports of the VM manager ----

/// Stand-ins for the user of the VM manager and for any other one. No account is needed.
const MANAGER: u32 = 65534;
const STRANGER: u32 = 65533;

/// Sends what is in OXHTEST_REQUEST through the socket and prints the reply.
fn call(socket: &str) {
    let mut s = UnixStream::connect(socket).unwrap();
    s.write_all(std::env::var("OXHTEST_REQUEST").unwrap().as_bytes()).unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).unwrap();
    println!("{out}");
}

/// Opens an interface as QEMU does. Sends the frames read from standard input, in hexadecimal,
/// and prints those that arrive.
fn tap(name: &str) {
    unsafe extern "C" {
        fn ioctl(fd: i32, request: std::ffi::c_ulong, ...) -> i32;
    }
    const TUNSETIFF: std::ffi::c_ulong = 0x4004_54ca;
    let mut tun = std::fs::File::options().read(true).write(true).open("/dev/net/tun").unwrap();
    let mut request = [0u8; 40];
    request[..name.len()].copy_from_slice(name.as_bytes());
    request[16..18].copy_from_slice(&0x1002u16.to_ne_bytes()); // IFF_TAP | IFF_NO_PI
    // SAFETY: the descriptor is open and the request is a complete `ifreq`.
    let r = unsafe { ioctl(tun.as_raw_fd(), TUNSETIFF, request.as_mut_ptr()) };
    assert_eq!(r, 0, "{}", std::io::Error::last_os_error());
    println!("ready");
    let mut out = tun.try_clone().unwrap();
    std::thread::spawn(move || {
        for l in std::io::stdin().lines() {
            let l = l.unwrap();
            let frame: Vec<u8> = (0..l.len()).step_by(2).map(|i| u8::from_str_radix(&l[i..i + 2], 16).unwrap()).collect();
            let _ = out.write_all(&frame);
        }
        std::process::exit(0);
    });
    let mut buf = [0; 2000];
    loop {
        let n = tun.read(&mut buf).unwrap();
        println!("frame {}", hex(&buf[..n]));
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

/// A machine that holds its interface open.
struct Guest {
    input: ChildStdin,
    frames: Receiver<String>,
}

impl Guest {
    fn sends(&mut self, frame: &[u8]) {
        writeln!(self.input, "{}", hex(frame)).unwrap();
    }
    fn gets(&self, frame: &[u8]) -> bool {
        let (want, start) = (format!("frame {}", hex(frame)), Instant::now());
        while let Some(left) = Duration::from_secs(1).checked_sub(start.elapsed()) {
            // Frames shorter than the minimum may arrive padded.
            if self.frames.recv_timeout(left).is_ok_and(|f| f.starts_with(&want)) {
                return true;
            }
        }
        false
    }
}

fn mac(vm: u8) -> [u8; 6] {
    [0x52, 0x54, 0, 0, 0, vm]
}

fn arp(source: [u8; 6], ip: [u8; 4]) -> Vec<u8> {
    let mut f = [&[0xff; 6][..], &source, &[8, 6, 0, 1, 8, 0, 6, 4, 0, 1], &source, &ip, &[0; 6], &[10, 10, 0, 99]].concat();
    f.resize(60, 0);
    f
}

fn udp(source: [u8; 6], ip: [u8; 4], from: u16, to: u16) -> Vec<u8> {
    let mut head = [&[0x45, 0, 0, 48, 0, 1, 0, 0, 64, 17, 0, 0][..], &ip, &[255; 4]].concat();
    let sum: u32 = head.chunks(2).map(|c| u32::from(u16::from_be_bytes([c[0], c[1]]))).sum();
    let sum = !((sum % 0xffff) as u16);
    head[10..12].copy_from_slice(&sum.to_be_bytes());
    [&[0xff; 6][..], &source, &[8, 0], &head, &from.to_be_bytes(), &to.to_be_bytes(), &[0, 28, 0, 0], &[1; 20]].concat()
}

impl Lab {
    /// As an unprivileged user. Its copy of this program is in a folder that anyone can read.
    fn as_user(&self, uid: u32, role: &str, addr: &str, inside: Option<&str>) -> Command {
        let program = self.dir.join("helper");
        if !program.exists() {
            std::fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
            ok(&["chmod", "755", self.dir.to_str().unwrap(), program.to_str().unwrap()]);
        }
        let mut c = match inside {
            Some(ns) => {
                let (mut c, id) = (Command::new("ip"), uid.to_string());
                c.args(["netns", "exec", &self.ns(ns), "setpriv", "--reuid", &id, "--regid", &id, "--clear-groups"]).arg(&program);
                c
            }
            None => {
                let mut c = Command::new(&program);
                c.uid(uid).gid(uid);
                c
            }
        };
        c.args(["--ignored", "--exact", "helper", "--nocapture"]).current_dir("/");
        c.env("OXHTEST_ROLE", role).env("OXHTEST_ADDR", addr).stderr(Stdio::null());
        c
    }

    fn socket(&self) -> String {
        self.dir.join("run/vm.sock").to_str().unwrap().into()
    }

    fn call_as(&self, uid: u32, method: &str, path: &str, body: &serde_json::Value) -> (u16, serde_json::Value) {
        let body = if body.is_null() { String::new() } else { body.to_string() };
        let request = format!("{method} {path} HTTP/1.0\r\nHost: x\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len());
        let o = self.as_user(uid, "call", &self.socket(), None).env("OXHTEST_REQUEST", request).output().unwrap();
        let text = String::from_utf8_lossy(&o.stdout);
        let reply = &text.split_once("HTTP/1.").unwrap_or_else(|| panic!("no reply to {path}: {text}")).1[2..];
        let json = reply.split_once("\r\n\r\n").unwrap().1;
        // The report of the test harness follows.
        let json = serde_json::Deserializer::from_str(json).into_iter().next().and_then(|v| v.ok()).unwrap_or_default();
        (reply[..3].parse().unwrap(), json)
    }

    fn call(&self, method: &str, path: &str, body: serde_json::Value) -> serde_json::Value {
        let (status, reply) = self.call_as(MANAGER, method, path, &body);
        assert_eq!(status, 200, "{path}: {reply}");
        reply
    }

    fn serve(&mut self) {
        let data = self.dir.join("a");
        let mut c = Command::new("ip");
        c.args(["netns", "exec", &self.ns("a"), env!("CARGO_BIN_EXE_oxhive-net"), "--data", data.to_str().unwrap()]);
        c.args(["serve", "--node", "node-a", "--restore", "--vm-user", &MANAGER.to_string(), "--vm-socket", &self.socket()]);
        self.children.push(c.stdin(Stdio::null()).spawn().unwrap());
        let ready = || UnixStream::connect(self.socket()).is_ok();
        wait("oxhive-net listens", ready);
    }

    /// Without giving it time to clean up.
    fn kill_last(&mut self) {
        let mut c = self.children.pop().unwrap();
        c.kill().unwrap();
        c.wait().unwrap();
    }

    fn boot(&mut self, tap: &str) -> Guest {
        let mut c = self.as_user(MANAGER, "tap", tap, Some("a")).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let (input, output) = (c.stdin.take().unwrap(), c.stdout.take().unwrap());
        self.children.push(c);
        let (tx, frames) = channel();
        std::thread::spawn(move || BufReader::new(output).lines().map_while(Result::ok).for_each(|l| drop(tx.send(l))));
        let g = Guest { input, frames };
        // The harness may have written on the same line.
        let start = Instant::now();
        while !g.frames.recv_timeout(Duration::from_secs(10)).expect("the interface could not be opened").ends_with("ready") {
            assert!(start.elapsed() < Duration::from_secs(10));
        }
        g
    }

    fn links(&self) -> String {
        self.ip("a", "link show")
    }
}

#[test]
#[ignore = "needs Linux, root, iproute2, nftables and /dev/net/tun"]
fn ports_for_an_unprivileged_vm_manager() {
    use serde_json::{Value, json};
    let mut lab = Lab::new();
    lab.serve();

    // Only for that user, and only what it needs.
    assert_eq!(lab.call_as(STRANGER, "GET", "/v1/vm/state", &Value::Null).0, 403);
    assert_eq!(lab.call_as(MANAGER, "POST", "/v1/apply", &json!({})).0, 404);

    let now = lab.call("GET", "/v1/vm/state", Value::Null);
    let mut intent = now["intent"].clone();
    intent["networks"] = json!([{ "name": "lan", "kind": { "local": { "node": "node-a" } }, "cidrs": ["10.10.0.0/24"] }]);
    let change = json!({ "change": { "revision": now["revision"], "intent": intent }, "confirm_secs": 60 });
    let done = lab.call("POST", "/v1/vm/change", change);
    lab.call("POST", "/v1/vm/confirm", json!({ "id": done["pending"]["id"] }));

    let card = |vm: u8, server: bool| json!({ "vm": vm, "network": "lan", "mac": format!("52:54:00:00:00:{vm:02x}"), "ips": [format!("10.10.0.{vm}")], "dhcp_server": server, "running": true });
    let cards = json!({ "vms": [1, 2], "cards": [card(1, false), card(2, true)] });
    let ports = lab.call("PUT", "/v1/vm/ports", cards.clone());
    let taps = [0, 1].map(|i| ports[i]["tap"].as_str().unwrap_or_else(|| panic!("{ports}")).to_string());
    let stranger = lab.as_user(STRANGER, "tap", &taps[0], Some("a")).stdin(Stdio::null()).stdout(Stdio::null()).status().unwrap();
    assert!(!stranger.success(), "another user could open the interface");

    let (mut a, mut b) = (lab.boot(&taps[0]), lab.boot(&taps[1]));
    let mine = arp(mac(1), [10, 10, 0, 1]);
    wait("the first frame arrives", || {
        a.sends(&mine);
        b.gets(&mine)
    });
    for (what, frame) in [
        ("the MAC of another", arp(mac(2), [10, 10, 0, 1])),
        ("the IP of another", arp(mac(1), [10, 10, 0, 2])),
        ("a rogue DHCP server", udp(mac(1), [10, 10, 0, 1], 67, 68)),
        ("traffic without a rule", udp(mac(1), [10, 10, 0, 1], 5000, 5000)),
    ] {
        a.sends(&frame);
        assert!(!b.gets(&frame), "{what} got through");
    }
    // The VLANs of a card are of its network, and not of the machine: with a mark or without it at the other end.
    for vlan in [0, 20] {
        a.sends(&[&mine[..12], &[0x81, 0, 0, vlan], &mine[12..]].concat());
        std::thread::sleep(Duration::from_secs(1));
        assert!(!b.frames.try_iter().any(|f| f.contains(&hex(&mine[14..42]))), "a frame of the VLAN {vlan} got through");
    }
    let ask = udp(mac(1), [0; 4], 68, 67);
    a.sends(&ask);
    assert!(b.gets(&ask), "the DHCP server is not asked");
    let offer = udp(mac(2), [10, 10, 0, 2], 67, 68);
    b.sends(&offer);
    assert!(a.gets(&offer), "the DHCP server does not reach its clients");

    // The module dies and comes back, and meanwhile nothing is cut. It is the first child.
    lab.children.swap(0, 2);
    lab.kill_last();
    a.sends(&mine);
    assert!(b.gets(&mine), "traffic stopped with the module");
    lab.serve();
    lab.call("PUT", "/v1/vm/ports", cards);
    a.sends(&mine);
    assert!(b.gets(&mine), "traffic stopped when the module came back");
    lab.call("PUT", "/v1/vm/ports", json!({ "vms": [], "cards": [] }));
    assert!(taps.iter().all(|t| lab.links().contains(t.as_str())), "an interface in use was deleted");
    a.sends(&mine);
    assert!(b.gets(&mine));

    // QEMU itself, if there is one: it opens the interface and keeps running until stopped.
    drop(a);
    let released = |lab: &Lab, tap: &str| {
        lab.call("PUT", "/v1/vm/ports", json!({ "vms": [], "cards": [] }));
        !lab.links().contains(tap)
    };
    wait("the port is released", || released(&lab, &taps[0]));
    assert!(lab.links().contains(&taps[1]));
    lab.call("PUT", "/v1/vm/ports", json!({ "vms": [1], "cards": [card(1, false)] }));
    assert!(Command::new("qemu-system-x86_64").arg("--version").output().is_ok(), "install qemu-system-x86");
    let (id, netdev) = (MANAGER.to_string(), format!("tap,id=net0,ifname={},script=no,downscript=no", taps[0]));
    let qemu = ["timeout", "3", "qemu-system-x86_64", "-machine", "none", "-nodefaults", "-display", "none", "-netdev", &netdev];
    let o = lab.inside("a", &[&["setpriv", "--reuid", &id, "--regid", &id, "--clear-groups"][..], &qemu].concat());
    assert_eq!(o.status.code(), Some(124), "{}", String::from_utf8_lossy(&o.stderr));
    drop(b);
    wait("every port is released", || released(&lab, &taps[0]) && released(&lab, &taps[1]));
}
