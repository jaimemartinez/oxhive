//! Groups of cards with real interfaces and a real `systemd-networkd` beside them, and what the node
//! itself needs of its cards. As in
//! `netns.rs`, everything is inside `oxhcard-…` namespaces that are deleted at the end.
//!
//!   CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER="sudo -n" \
//!     cargo test -p oxhive-net --test cards_netns -- --ignored --test-threads=1
#![cfg(target_os = "linux")]

use serde_json::{Value, json};
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::time::{Duration, Instant};

const NETWORKD: &str = "/usr/lib/systemd/systemd-networkd";

struct Lab {
    prefix: String,
    dir: PathBuf,
    module: Option<Child>,
    others: Vec<Child>,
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
        std::thread::sleep(Duration::from_millis(200));
    }
}

impl Drop for Lab {
    fn drop(&mut self) {
        for c in self.others.iter_mut().chain(&mut self.module) {
            let _ = c.kill();
            let _ = c.wait();
        }
        for n in ["node", "switch", "vm"] {
            let _ = Command::new("ip").args(["netns", "delete", &format!("{}{n}", self.prefix)]).stderr(Stdio::null()).status();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Lab {
    /// A node with the cards `c1`, `c2` and `c3`, whose cables go to the ports `p1`… of a switch.
    fn new(name: &str) -> Self {
        let id = format!("oxhcard-{}-{name}", std::process::id());
        let lab = Self { prefix: format!("{id}-"), dir: std::env::temp_dir().join(id), module: None, others: vec![] };
        std::fs::create_dir_all(lab.dir.join("netif")).unwrap();
        for n in ["node", "switch", "vm"] {
            sh(&format!("ip netns add {0}{n}; ip -n {0}{n} link set lo up", lab.prefix));
        }
        for i in 1..=3 {
            sh(&format!("ip link add c{i} netns {0}node type veth peer name p{i} netns {0}switch; ip -n {0}switch link set p{i} up", lab.prefix));
        }
        // `c1` is found turned on, and the rest are not.
        lab.ip("node", "link set c1 up");
        lab
    }

    fn ip(&self, ns: &str, args: &str) -> String {
        sh(&format!("ip -n {}{ns} {args}", self.prefix))
    }

    /// Where the kernel numbers interfaces from 1, what other programs of this machine say of the
    /// numbers is of others: they are hidden, and replaced by what is in `netif`.
    fn command(&self, script: &str) -> Command {
        let mut c = Command::new("ip");
        let dir = self.dir.display();
        c.args(["netns", "exec", &format!("{}node", self.prefix), "sh", "-ec"]);
        c.arg(format!("mkdir -p /run/systemd/netif; mount --bind {dir}/netif /run/systemd/netif; [ ! -e {dir}/resolv.conf ] || mount --bind {dir}/resolv.conf /etc/resolv.conf; {script}")).stdin(Stdio::null());
        c
    }

    fn serve(&mut self) {
        self.serve_with("c1,c2,c3");
    }

    fn serve_with(&mut self, uplinks: &str) {
        let (dir, program) = (self.dir.display(), env!("CARGO_BIN_EXE_oxhive-net"));
        let script = format!("exec {program} --data {dir}/data serve --listen 127.0.0.1:0 --node a --restore --vm-user 0 --vm-socket {dir}/vm.sock --uplinks {uplinks}");
        self.module = Some(self.command(&script).spawn().unwrap());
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

    fn state(&self) -> Value {
        self.call("GET", "/v1/vm/state", Value::Null).unwrap()
    }

    fn change(&self, secs: u64, f: impl FnOnce(&mut Value)) -> Result<Value, String> {
        let now = self.state();
        let mut intent = now["intent"].clone();
        f(&mut intent);
        self.call("POST", "/v1/vm/change", json!({ "change": { "revision": now["revision"], "intent": intent }, "confirm_secs": secs }))
    }

    fn keep(&self, r: Result<Value, String>) {
        self.call("POST", "/v1/vm/confirm", json!({ "id": r.unwrap()["pending"]["id"] })).unwrap();
    }

    fn card(&self, name: &str) -> Value {
        self.state()["interfaces"].as_array().unwrap().iter().find(|i| i["name"] == name).cloned().unwrap_or_else(|| panic!("{name}: {}", self.state()))
    }

    /// Whether a card is turned on, and where it is.
    fn found(&self) -> Vec<(bool, Option<String>)> {
        let all: Value = serde_json::from_str(&self.ip("node", "-j link show")).unwrap();
        let of = |n: &str| all.as_array().unwrap().iter().find(|l| l["ifname"] == n).unwrap().clone();
        ["c1", "c2", "c3"].map(of).iter().map(|l| (l["flags"].as_array().unwrap().iter().any(|f| f == "UP"), l["master"].as_str().map(String::from))).collect()
    }

    /// A machine at 10.20.0.2, on the network `lan`.
    fn plug(&self) {
        let card = json!({ "vm": 1, "network": "lan", "mac": "52:54:00:00:00:01", "ips": ["10.20.0.2"], "running": false });
        self.call("PUT", "/v1/vm/ports", json!({ "vms": [1], "cards": [card] })).unwrap();
        let tap = oxhive_net::model::Port { vm: "vm-1".into(), name: None, network: "lan".into(), mac: "52:54:00:00:00:01".parse().unwrap(), ips: vec![], any_address: false, dhcp_server: false, plug: None, moved: None, limit: None }.tap();
        let p = &self.prefix;
        sh(&format!("ip link add {tap} netns {p}node type veth peer name eth0 netns {p}vm; ip -n {p}node link set {tap} master oxb-lan up; ip -n {p}vm link set eth0 address 52:54:00:00:00:01 up; ip -n {p}vm addr add 10.20.0.2/24 dev eth0"));
    }

    fn pings(&self) -> bool {
        Command::new("ip").args(["netns", "exec", &format!("{}vm", self.prefix), "ping", "-c1", "-W1", "10.20.0.1"]).stdout(Stdio::null()).status().unwrap().success()
    }

    /// The machine reaches the other end. If not, everything that a packet goes through is said, and
    /// whether it was only late.
    fn reaches(&self, what: &str) {
        let start = Instant::now();
        while !self.pings() {
            if start.elapsed() < Duration::from_secs(20) {
                continue;
            }
            let look = |ns: &str, script: &str| {
                let o = Command::new("ip").args(["netns", "exec", &format!("{}{ns}", self.prefix), "sh", "-c", script]).output().unwrap();
                eprintln!("==== {ns}: {script}\n{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
            };
            let all = "ip -d -s link; ip addr; ip neigh; bridge -d link; bridge fdb";
            look("node", "cat /proc/net/bonding/*; nft list ruleset");
            ["node", "switch", "vm"].iter().for_each(|ns| look(ns, all));
            eprintln!("==== module: {}", self.state());
            let healed = (0..40).any(|_| self.pings());
            look("node", "nft list ruleset | grep counter; ip -s link");
            panic!("did not happen: {what}. Later it {}, after {:?}", if healed { "did" } else { "did not either" }, start.elapsed());
        }
        eprintln!("{what}: after {:?}", start.elapsed());
    }

    /// The other end, on VLAN 20 of `over`.
    fn answer(&self, over: &str) {
        self.ip("switch", &format!("link set {over} up"));
        self.ip("switch", &format!("link add link {over} name far type vlan id 20"));
        self.ip("switch", "addr add 10.20.0.1/24 dev far");
        self.ip("switch", "link set far up");
    }
}

/// A machine on a bridge that the owner of the node made: what is joined to it comes and goes, and the bridge
/// stays as it was.
#[test]
#[ignore = "needs Linux, root, iproute2 and nftables"]
fn a_bridge_of_the_node_is_only_joined() {
    let mut lab = Lab::new("bridge");
    lab.ip("node", "link add br0 mtu 1400 type bridge");
    lab.ip("node", "link set c1 mtu 1400 master br0");
    lab.ip("node", "addr add 192.0.2.5/24 dev br0");
    lab.ip("node", "link set br0 up");
    lab.serve_with("c2,br0");
    let look = |name: &str| -> Option<Value> {
        let all: Value = serde_json::from_str(&lab.ip("node", "-j link show")).unwrap();
        all.as_array().unwrap().iter().find(|l| l["ifname"] == name).cloned()
    };
    let bridge = || look("br0").map(|b| (b["address"].clone(), b["mtu"].clone(), b["ifindex"].clone()));
    let as_it_was = bridge();
    let on = |bridge: &str| json!({ "vm": 7, "mac": "52:54:00:00:00:07", "bridge": bridge });
    let put = |cards: Value| lab.call("PUT", "/v1/vm/outside", json!({ "cards": cards })).unwrap();

    let r = put(json!([on("br0"), on("br9"), on("oxb-lan"), on("c3")]));
    let of = |i: usize| r["cards"][i].clone();
    let tap = of(0)["tap"].as_str().unwrap().to_string();
    assert_eq!((&of(0)["mtu"], &of(0)["error"], &r["left"]), (&json!(1400), &Value::Null, &json!(0)), "{r}");
    let why: Vec<_> = r["cards"].as_array().unwrap().iter().filter_map(|c| c["error"].as_str()).collect();
    assert_eq!(why.len(), 3, "{r}");
    assert!(why.iter().any(|w| w.contains("made for a network")) && why.iter().filter(|w| w.contains("--uplinks")).count() == 2, "{r}");
    let found = look(&tap).unwrap();
    assert!(found["master"] == "br0" && found["mtu"] == 1400, "{found}");
    assert_eq!(lab.ip("node", &format!("-6 addr show dev {tap}")).trim(), "", "the node takes no address there");
    assert_eq!(bridge(), as_it_was, "it keeps its address and its MTU");
    assert_eq!(put(json!([on("br0")]))["cards"][0]["tap"], *tap, "asking again changes nothing");

    // Somebody that has it open, as QEMU.
    let open = format!("import fcntl,struct,os,time; f=os.open('/dev/net/tun',os.O_RDWR); fcntl.ioctl(f,0x400454ca,struct.pack('16sH22x',b'{tap}',0x5002)); time.sleep(100)");
    let mut machine = Command::new("ip").args(["netns", "exec", &format!("{}node", lab.prefix), "python3", "-c", &open]).spawn().unwrap();
    let carrier = || look(&tap).is_some_and(|l| l["flags"].as_array().unwrap().iter().any(|f| f == "LOWER_UP"));
    wait("it is open", carrier);
    assert_eq!(put(json!([]))["left"], 1, "one in use is never taken away");
    assert!(look(&tap).is_some());
    lab.ip("node", "link del br0");
    assert_eq!(put(json!([on("br0")]))["cards"][0]["error"], Value::Null, "a machine that runs is not disturbed");
    lab.ip("node", "link add br0 type bridge");
    put(json!([on("br0")]));
    assert_eq!(look(&tap).unwrap()["master"], "br0", "it comes back to a bridge that was made again");
    machine.kill().unwrap();
    machine.wait().unwrap();
    wait("it is closed", || !carrier());
    assert_eq!(put(json!([]))["left"], 0);
    assert!(look(&tap).is_none() && look("br0").is_some());

    // It is there no more, and neither is what was begun.
    lab.ip("node", "link del br0");
    let r = put(json!([on("br0")]));
    assert!(r["cards"][0]["error"].as_str().unwrap().contains("no bridge with that name") && look(&tap).is_none(), "{r}");
}

fn group(mode: &str, cards: &[&str]) -> Value {
    json!([{ "name": "up", "node": "a", "cards": cards, "mode": mode }])
}

fn lan(over: &str) -> Value {
    json!([{ "name": "lan", "kind": { "vlan": { "vlan": 20, "interfaces": { "a": over } } }, "cidrs": ["10.20.0.0/24"] }])
}

#[test]
#[ignore = "needs Linux, root, iproute2 and nftables"]
fn a_cable_is_pulled_and_the_machine_does_not_notice() {
    let mut lab = Lab::new("backup");
    // With an address of its own. Otherwise it takes the lowest of its ports, and when that port
    // goes away the machine goes on calling the old one for up to a minute.
    lab.ip("switch", "link set p3 address 02:00:00:00:00:01");
    lab.ip("switch", "link add br0 address 02:00:00:00:00:02 type bridge");
    for p in ["p1", "p2", "p3"] {
        lab.ip("switch", &format!("link set {p} master br0"));
    }
    lab.answer("br0");
    lab.serve();
    let before = lab.found();
    assert_eq!(before, [(true, None), (false, None), (false, None)]);

    // Nobody keeps it, and the module dies in the meantime: every card goes back to how it was.
    lab.change(4, |i| (i["bonds"], i["networks"]) = (group("backup", &["c1", "c2"]), lan("oxn-up"))).unwrap();
    assert_eq!(lab.found()[1], (true, Some("oxn-up".into())));
    lab.kill();
    // Not by the cards: one that leaves a group is off for a moment, with the group still there.
    let journal = lab.dir.join("data/change.json");
    assert!(journal.exists());
    wait("the change undoes itself without the module", || !journal.exists());
    assert_eq!(lab.found(), before);
    let left = lab.ip("node", "link show");
    assert!(!left.contains("oxn-up") && !left.contains("oxv-lan") && !left.contains("oxb-lan"), "{left}");
    lab.serve();
    assert_eq!(lab.state()["intent"]["networks"], json!([]));

    lab.keep(lab.change(60, |i| (i["bonds"], i["networks"]) = (group("backup", &["c1", "c2"]), lan("oxn-up"))));
    lab.plug();
    lab.reaches("the machine reaches the other end");
    assert!(!lab.ip("node", "-6 addr show dev oxn-up").contains("inet6"), "the node took an address on a cable of the machines");
    for (pulled, left) in [("1", "2"), ("2", "1")] {
        lab.ip("switch", &format!("link set p{pulled} down"));
        lab.reaches("the other card takes over");
        let (p, l) = (lab.card(&format!("c{pulled}")), lab.card(&format!("c{left}")));
        assert!(p["problems"][0].as_str().unwrap().contains("one card less") && l["facts"]["member"]["working"] == true, "{p} {l}");
        assert_eq!(lab.state()["networks"][0]["problems"], json!([]));
        lab.ip("switch", &format!("link set p{pulled} up"));
        wait("the cable is back", || lab.card(&format!("c{pulled}"))["problems"] == json!([]));
    }

    // Another card, a preferred one, and none of them any more; the machine goes on.
    lab.keep(lab.change(60, |i| {
        i["bonds"] = group("backup", &["c1", "c3"]);
        i["bonds"][0]["preferred"] = "c3".into();
    }));
    wait("the preferred one works", || lab.card("c3")["facts"]["member"]["working"] == true && lab.pings());
    assert_eq!(lab.found()[1], (true, None), "it can be used for something else");
    lab.keep(lab.change(60, |i| i["bonds"] = group("backup", &["c1", "c3"])));
    assert_eq!(sh(&format!("ip netns exec {}node cat /sys/class/net/oxn-up/bonding/primary", lab.prefix)).trim(), "");

    // Everything that was made is lost, as when the node starts, and one card did not come back.
    lab.kill();
    sh(&format!("ip netns exec {0}node nft flush ruleset; for i in oxv-lan oxn-up; do ip -n {0}node link delete $i; done; ip -n {0}node link delete c3", lab.prefix));
    lab.serve();
    lab.reaches("the machine works with one card");
    let up = lab.card("oxn-up");
    assert!(up["problems"][0].as_str().unwrap().contains("c3 of the group oxn-up is not on this node"), "{up}");
}

#[test]
#[ignore = "needs Linux, root, iproute2 and nftables"]
fn cards_that_work_at_once_need_the_switch() {
    let mut lab = Lab::new("lacp");
    lab.serve();
    lab.keep(lab.change(60, |i| (i["bonds"], i["networks"]) = (group("lacp", &["c1", "c2"]), lan("oxn-up"))));
    wait("it is seen that the switch does not answer", || lab.card("oxn-up")["problems"][0].as_str().is_some_and(|p| p.contains("does not answer to LACP")));

    lab.ip("switch", "link add agg type bond mode 802.3ad miimon 100 lacp_rate fast");
    for p in ["p1", "p2"] {
        lab.ip("switch", &format!("link set {p} down"));
        lab.ip("switch", &format!("link set {p} master agg"));
    }
    lab.answer("agg");
    lab.plug();
    wait("both agree", || lab.card("oxn-up")["problems"] == json!([]) && lab.pings());
    let together = |c: &str| lab.card(c)["facts"]["member"]["aggregator"].clone();
    wait("both cards work together", || together("c1") == together("c2") && together("c1").is_number());
    lab.ip("switch", "link set p1 down");
    lab.reaches("one is enough");
}

/// A real one, that only sees the cards of this node.
#[test]
#[ignore = "needs Linux, root, iproute2, nftables and systemd-networkd"]
fn beside_networkd() {
    if !std::path::Path::new(NETWORKD).exists() {
        println!("Without systemd-networkd: not tried.");
        return;
    }
    let mut lab = Lab::new("networkd");
    let dir = lab.dir.display().to_string();
    std::fs::create_dir_all(lab.dir.join("etc")).unwrap();
    std::fs::write(lab.dir.join("etc/10-mine.network"), "[Match]\nName=c3\n[Network]\nAddress=198.51.100.7/24\n").unwrap();
    // Without its bus nor its devices, which are those of the whole machine.
    let script = format!(
        "chown systemd-network: {dir}/netif; mkdir -p /run/systemd/network; mount --bind {dir}/etc /run/systemd/network; mount -t tmpfs none /run/dbus; \
         i=/run/systemd/resolve.hook; if [ -d $i ]; then mount -t tmpfs none $i; chown systemd-network: $i; fi; \
         mount -t tmpfs none /run/udev; mkdir /run/udev/data; for i in /sys/class/net/*/ifindex; do echo I:1 > /run/udev/data/n$(cat $i); done; \
         mount -t tmpfs none /etc/systemd/network; mount -o remount,ro /sys; export SYSTEMD_LOG_LEVEL=info; exec {NETWORKD}"
    );
    let start = |lab: &mut Lab| {
        let c = lab.command(&script).spawn().unwrap();
        lab.others.push(c);
    };
    start(&mut lab);
    wait("networkd gives its address", || lab.ip("node", "addr show dev c3").contains("198.51.100.7"));
    lab.serve();
    wait("it is seen who keeps the card", || lab.card("c3")["keeper"].as_str().is_some_and(|k| k.starts_with("systemd-networkd")));
    assert!(lab.card("c1")["keeper"].is_null());
    let refused = lab.change(60, |i| i["bonds"] = group("backup", &["c1", "c3"])).unwrap_err();
    assert!(refused.contains("c3") && refused.contains("198.51.100.7"), "{refused}");
    // Without an address yet, it is still of others.
    lab.ip("node", "addr flush dev c3");
    let refused = lab.change(60, |i| i["bonds"] = group("backup", &["c1", "c3"])).unwrap_err();
    assert!(refused.contains("kept by systemd-networkd"), "{refused}");

    lab.keep(lab.change(60, |i| (i["bonds"], i["networks"]) = (group("backup", &["c1", "c2"]), lan("oxn-up"))));
    let ours = lab.found();
    let mut old = lab.others.pop().unwrap();
    old.kill().unwrap();
    old.wait().unwrap();
    start(&mut lab);
    wait("networkd gives its address again", || lab.ip("node", "addr show dev c3").contains("198.51.100.7"));
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(lab.found(), ours, "networkd undid the group");
    assert!(lab.state()["problems"] == json!([]) && lab.card("oxn-up")["problems"] == json!([]), "{}", lab.state());
}

/// The way of the node is read from the real kernel: nothing that is made here takes it away.
#[test]
#[ignore = "needs Linux, root, iproute2 and nftables"]
fn the_node_keeps_its_way_out() {
    let mut lab = Lab::new("way");
    std::fs::write(lab.dir.join("resolv.conf"), "nameserver 192.0.2.53\n").unwrap();
    lab.ip("node", "addr add 10.9.0.7/24 dev c1");
    lab.ip("node", "addr add 2001:db8:9::7/64 dev c1 nodad");
    lab.ip("switch", "addr add 10.9.0.1/24 dev p1");
    lab.ip("switch", "addr add 192.0.2.53/32 dev lo");
    lab.ip("node", "route add default via 10.9.0.1");
    lab.serve();
    let out = |lab: &Lab| {
        for ip in ["10.9.0.1", "192.0.2.53"] {
            sh(&format!("ip netns exec {}node ping -c1 -W5 {ip}", lab.prefix));
        }
    };
    out(&lab);
    let with = |cidr: &str, door: Option<&str>| {
        let mut n = json!({ "name": "new", "kind": { "local": { "node": "a" } }, "cidrs": [cidr] });
        door.iter().for_each(|d| n["door"] = (*d).into());
        json!([n])
    };
    for (cidr, door, why) in [("10.9.0.0/24", "10.9.0.1", "is the router of this node"), ("10.9.0.0/24", "10.9.0.7", "is of this node, in c1"), ("192.0.2.0/24", "192.0.2.53", "this node asks for names")] {
        let e = lab.change(60, |i| i["networks"] = with(cidr, Some(door))).unwrap_err();
        assert!(e.contains(why), "{e}");
        assert_eq!(lab.state()["intent"]["networks"], json!([]));
        out(&lab);
    }
    // The same block, by itself, only costs its machines those computers.
    let r = lab.change(60, |i| {
        i["networks"] = with("10.9.0.0/24", None);
        i["networks"][0]["ipv6"] = json!({ "cidr": "2001:db8:9::/64" });
    });
    lab.keep(r);
    out(&lab);
    let said = lab.state()["warnings"].to_string();
    for block in ["10.9.0.0/24", "2001:db8:9::/64"] {
        assert!(said.contains(&format!("{block} (new) is also what this node reaches through c1")), "{said}");
    }
}

/// What a check answers is what the filter of the kernel does at that moment.
#[test]
#[ignore = "needs Linux, root, iproute2 and nftables"]
fn a_check_says_what_the_filter_does() {
    let mut lab = Lab::new("check");
    lab.answer("p1");
    lab.serve();
    lab.keep(lab.change(60, |i| i["networks"] = lan("c1")));
    lab.plug();
    lab.reaches("the machine reaches the other end");
    let same = |lab: &Lab, enters: bool| {
        let v = lab.call("POST", "/v1/vm/explain", json!({ "from": "10.20.0.1", "to": "vm-1", "service": "icmp" })).unwrap();
        assert_eq!(v["verdict"], if enters { "allowed" } else { "blocked" }, "{v}");
        let ping = Command::new("ip").args(["netns", "exec", &format!("{}switch", lab.prefix), "ping", "-c2", "-W2", "10.20.0.2"]).stdout(Stdio::null()).status().unwrap();
        assert_eq!(ping.success(), enters);
    };
    same(&lab, false);
    let look = |i: &mut Value| {
        i["groups"] = json!([{ "name": "db", "vms": ["vm-1"] }]);
        i["rules"] = json!([{ "name": "look", "from": { "cidr": "10.20.0.1/32" }, "to": "db", "services": ["icmp"] }]);
    };
    // Only the filter: it stays at once, and it is taken away with another change.
    assert!(lab.change(60, look).unwrap()["pending"].is_null());
    same(&lab, true);
    assert!(lab.change(60, |i| i["rules"] = json!([])).unwrap()["pending"].is_null());
    same(&lab, false);

    // With a network too it waits for somebody to keep it. Nobody has yet, and it already counts.
    let r = lab.change(60, |i| {
        look(i);
        i["networks"].as_array_mut().unwrap().push(json!({ "name": "more", "kind": { "local": { "node": "a" } }, "cidrs": ["10.30.0.0/24"] }));
    });
    assert!(r.unwrap()["pending"]["id"].is_string());
    same(&lab, true);
    // Asked without a pause while it is undone: once the kernel no longer lets it in, nor does the answer.
    let filter = || sh(&format!("ip netns exec {}node nft list ruleset", lab.prefix)).contains("10.20.0.1");
    assert!(filter());
    let over = AtomicBool::new(false);
    std::thread::scope(|s| {
        let asked = s.spawn(|| {
            let mut after = 0;
            while !over.load(SeqCst) || after == 0 {
                let there = filter();
                let v = lab.call("POST", "/v1/vm/explain", json!({ "from": "10.20.0.1", "to": "vm-1", "service": "icmp" })).unwrap();
                if !there {
                    after += 1;
                    assert_eq!(v["verdict"], "blocked", "the filter no longer has the rule: {v}");
                }
            }
            after
        });
        let undone = lab.call("POST", "/v1/vm/revert", json!({}));
        over.store(true, SeqCst);
        assert_eq!(undone.unwrap()["reverted"], true);
        println!("asked {} times after it was gone", asked.join().unwrap());
    });
    same(&lab, false);
}
