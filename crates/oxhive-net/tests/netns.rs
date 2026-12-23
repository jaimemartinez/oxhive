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
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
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
#[ignore]
fn helper() {
    let (Ok(role), Ok(addr)) = (std::env::var("OXHTEST_ROLE"), std::env::var("OXHTEST_ADDR")) else { return };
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
    assert!(lab.apply("a", &empty, &[]).1.contains("has VMs connected"));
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
