//! Addresses and names given by the node to real machines. As in `netns.rs`, everything is inside
//! `oxhname-…` namespaces that are deleted at the end.
//!
//!   CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER="sudo -n" \
//!     cargo test -p oxhive-net --test names_netns -- --ignored --test-threads=1
#![cfg(target_os = "linux")]

use oxhive_net::{Desired, compile};
use std::net::UdpSocket;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// The module runs as in a small system, where nobody gives names to protocols, services nor routes.
/// It only changes what it sees: `ip netns exec` has mounts of its own.
const BARE: &str = "for f in /etc/protocols /etc/services; do [ ! -e $f ] || mount --bind /dev/null $f; done; \
    for d in /etc /usr/share /usr/lib; do [ ! -d $d/iproute2 ] || mount -t tmpfs none $d/iproute2; done; exec \"$0\" \"$@\"";

struct Lab {
    prefix: String,
    dir: PathBuf,
    children: Vec<Child>,
}

const ALL: [&str; 3] = ["node", "web", "db"];

impl Drop for Lab {
    fn drop(&mut self) {
        for c in &mut self.children {
            let _ = c.kill();
            let _ = c.wait();
        }
        for n in ALL {
            let _ = Command::new("ip").args(["netns", "delete", &self.ns(n)]).stderr(Stdio::null()).status();
            let _ = std::fs::remove_dir_all(format!("/etc/netns/{}", self.ns(n)));
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn run(args: &[&str]) -> (bool, String) {
    let o = Command::new(args[0]).args(&args[1..]).stdin(Stdio::null()).output().unwrap_or_else(|e| panic!("{}: {e}", args[0]));
    (o.status.success(), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
}

fn wait(what: &str, mut f: impl FnMut() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(start.elapsed() < Duration::from_secs(20), "did not happen: {what}");
        std::thread::sleep(Duration::from_millis(200));
    }
}

impl Lab {
    fn ns(&self, n: &str) -> String {
        format!("{}{n}", self.prefix)
    }

    fn inside(&self, ns: &str, cmd: &str) -> (bool, String) {
        let ns = self.ns(ns);
        run(&[&["ip", "netns", "exec", &ns][..], &cmd.split_whitespace().collect::<Vec<_>>()].concat())
    }

    fn ok(&self, ns: &str, cmd: &str) -> String {
        let (ok, out) = self.inside(ns, cmd);
        assert!(ok, "{ns}: {cmd}: {out}");
        out
    }

    fn helper(&self, ns: &str, role: &str) -> Command {
        let mut c = Command::new("ip");
        c.args(["netns", "exec", &self.ns(ns)]).arg(std::env::current_exe().unwrap());
        c.args(["--ignored", "--exact", "helper", "--nocapture"]).env("OXHNAME_ROLE", role).stdin(Stdio::null());
        c
    }

    fn serve(&mut self) {
        let mut c = Command::new("ip");
        c.args(["netns", "exec", &self.ns("node"), "sh", "-ec", BARE, env!("CARGO_BIN_EXE_oxhive-net"), "--data"]).arg(self.dir.join("data"));
        self.children.push(c.args(["serve", "--node", "a", "--restore"]).stdin(Stdio::null()).stdout(Stdio::null()).spawn().unwrap());
    }

    /// Without any address, as when it starts. What it is told: address, DNS server and ending.
    fn lease(&self, ns: &str) -> Option<String> {
        self.ok(ns, "ip addr flush dev eth0");
        self.ok(ns, "ip route add default dev eth0");
        let o = self.helper(ns, "dhcp").output().unwrap();
        self.ok(ns, "ip route del default");
        String::from_utf8_lossy(&o.stdout).lines().find_map(|l| Some(l.split_once("lease ")?.1.to_string()))
    }

    /// With the resolver of the system, as any program would.
    fn finds(&self, name: &str) -> Option<String> {
        let (ok, out) = self.inside("web", &format!("getent ahostsv4 {name}"));
        ok.then(|| out.split_whitespace().next().unwrap_or_default().to_string())
    }
}

/// The programs that run inside.
#[test]
#[ignore = "only run by the others of this file"]
fn helper() {
    let Ok(role) = std::env::var("OXHNAME_ROLE") else { return };
    match role.as_str() {
        "dhcp" => {
            let s = UdpSocket::bind("0.0.0.0:68").unwrap();
            s.set_broadcast(true).unwrap();
            s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let card = std::fs::read_to_string("/sys/class/net/eth0/address").unwrap();
            let m: Vec<u8> = card.trim().split(':').map(|x| u8::from_str_radix(x, 16).unwrap()).collect();
            let ask = [&[1, 1, 6, 0, 1, 2, 3, 4][..], &[0; 20], &m, &[0; 202], &[99, 130, 83, 99, 53, 1, 1, 255], &[0; 60]].concat();
            s.send_to(&ask, "255.255.255.255:67").unwrap();
            let mut b = [0; 1500];
            let Ok((n, _)) = s.recv_from(&mut b) else { return };
            let (mut dns, mut ending, mut o) = (String::new(), String::new(), &b[240..n]);
            while o[0] != 255 {
                let v = &o[2..2 + usize::from(o[1])];
                match o[0] {
                    6 => dns = v.iter().map(u8::to_string).collect::<Vec<_>>().join("."),
                    15 => ending = String::from_utf8_lossy(v).into(),
                    _ => {}
                }
                o = &o[2 + v.len()..];
            }
            println!("\nlease {}.{}.{}.{} {dns} {ending}", b[16], b[17], b[18], b[19]);
        }
        // Who talks to whom, as the module tells it.
        "talks" => {
            use std::io::{Read, Write};
            let token = std::fs::read_to_string(std::env::var("OXHNAME_TOKEN").unwrap()).unwrap();
            let mut s = std::net::TcpStream::connect("127.0.0.1:8084").unwrap();
            write!(s, "GET /v1/vm/talks HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nAuthorization: Bearer {}\r\n\r\n", token.trim()).unwrap();
            let mut r = String::new();
            s.read_to_string(&mut r).unwrap();
            println!("\ntalks {}", r.split_once("\r\n\r\n").unwrap().1);
        }
        // Whoever knows the names of the outside: for this one, all of them are in the same place.
        "dns" => {
            let s = UdpSocket::bind("192.0.2.53:53").unwrap();
            let mut b = [0; 1500];
            loop {
                let (n, from) = s.recv_from(&mut b).unwrap();
                let end = 12 + b[12..n].iter().position(|x| *x == 0).unwrap() + 5;
                let r = [&b[..2], &[0x81, 0x80, 0, 1, 0, 1, 0, 0, 0, 0], &b[12..end], &[0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 198, 51, 100, 7]].concat();
                s.send_to(&r, from).unwrap();
            }
        }
        r => panic!("{r}"),
    }
}

#[test]
#[ignore = "needs Linux, root, iproute2 and nftables"]
fn machines_get_their_address_from_the_node_and_find_each_other_by_name() {
    let id = format!("oxhname-{}", std::process::id());
    let mut lab = Lab { prefix: format!("{id}-"), dir: std::env::temp_dir().join(&id), children: vec![] };
    std::fs::create_dir_all(&lab.dir).unwrap();
    for n in ALL {
        assert!(run(&["ip", "netns", "add", &lab.ns(n)]).0);
        lab.ok(n, "ip link set lo up");
        let etc = format!("/etc/netns/{}", lab.ns(n));
        std::fs::create_dir_all(&etc).unwrap();
        std::fs::write(format!("{etc}/resolv.conf"), "nameserver 10.40.0.254\nsearch lan.internal\noptions timeout:2 attempts:1\n").unwrap();
        // The names of the system itself, without those of whoever runs this.
        std::fs::write(format!("{etc}/nsswitch.conf"), "hosts: dns\n").unwrap();
    }
    let d = Desired::from_json(
        r#"{ "nodes": [{"name":"a","ip":"0.0.0.0"}],
        "networks": [{"name":"lan","kind":{"local":{"node":"a"}},"cidrs":["10.40.0.0/24"],"dhcp":{"names":true,"dns":["192.0.2.54","192.0.2.53"]}}],
        "ports": [
          {"vm":"web","network":"lan","mac":"52:54:00:00:00:01","ips":["10.40.0.128"]},
          {"vm":"vm-2","name":"DB","network":"lan","mac":"52:54:00:00:00:02","ips":["10.40.0.9"]}],
        "groups": [{"name":"web","vms":["web"]},{"name":"db","vms":["vm-2"]}],
        "rules": [{"name":"web-to-db","from":{"group":"web"},"to":"db","services":["icmp"]}] }"#,
    )
    .unwrap();
    let file = lab.dir.join("network.json");
    std::fs::write(&file, serde_json::to_vec(&d).unwrap()).unwrap();
    let apply = format!("{} --data {} apply --file {} --node a", env!("CARGO_BIN_EXE_oxhive-net"), lab.dir.join("data").display(), file.display());
    println!("{}", lab.ok("node", &apply));
    assert!(lab.ok("node", &apply).contains("No changes."), "what is read from the node is not what was written");
    for t in compile(&d, "a").unwrap().taps {
        let ns = if t.vm == "web" { "web" } else { "db" };
        let mac = d.ports.iter().find(|p| p.vm == t.vm).unwrap().mac;
        assert!(run(&["ip", "link", "add", &t.name, "netns", &lab.ns("node"), "type", "veth", "peer", "name", "eth0", "netns", &lab.ns(ns)]).0);
        lab.ok("node", &format!("ip link set {} master {} up", t.name, t.bridge));
        lab.ok(ns, &format!("ip link set eth0 address {mac} up"));
    }
    lab.serve();
    lab.ok("node", "ip addr add 192.0.2.53/32 dev lo");
    let outside = lab.helper("node", "dns").stdout(Stdio::null()).spawn().unwrap();
    lab.children.push(outside);

    let mut told = None;
    wait("the node gives an address", || {
        told = lab.lease("web");
        told.is_some()
    });
    assert_eq!(told.unwrap(), "10.40.0.128 10.40.0.254 lan.internal");
    assert_eq!(lab.lease("db").unwrap(), "10.40.0.9 10.40.0.254 lan.internal");
    lab.ok("web", "ip addr add 10.40.0.128/24 dev eth0");
    lab.ok("db", "ip addr add 10.40.0.9/24 dev eth0");

    wait("a machine is found by its name", || lab.finds("db.lan.internal").as_deref() == Some("10.40.0.9"));
    assert_eq!(lab.finds("db").as_deref(), Some("10.40.0.9"), "with the ending that it was told");
    assert_eq!(lab.finds("nobody.lan.internal"), None);
    assert!(lab.inside("web", "ping -c1 -W2 db.lan.internal").0);
    // The first server does not answer, and the second one does. The machine cannot reach either.
    assert_eq!(lab.finds("www.example.com").as_deref(), Some("198.51.100.7"));
    lab.ok("web", "ip route add 192.0.2.53/32 via 10.40.0.254");
    assert!(!lab.inside("web", "ping -c1 -W1 192.0.2.53").0, "the network is no longer closed");

    // Nobody was looking, so nothing is counted until it is asked.
    let looking = |lab: &Lab| lab.ok("node", "nft list tables").contains("oxhive_look");
    assert!(!looking(&lab));
    let talks = |lab: &Lab| {
        let o = lab.helper("node", "talks").env("OXHNAME_TOKEN", lab.dir.join("data/token")).output().unwrap();
        let out = String::from_utf8_lossy(&o.stdout).into_owned();
        let line = out.lines().find_map(|l| l.strip_prefix("talks ")).unwrap_or_else(|| panic!("{out}{}", String::from_utf8_lossy(&o.stderr)));
        serde_json::from_str::<serde_json::Value>(line).unwrap_or_else(|e| panic!("{e}: {line}"))
    };
    let version = run(&["nft", "--version"]).1;
    // Those before do not take the port that was called as a part of a key. Only that is missing there.
    if (0..9).any(|n| version.contains(&format!("v1.0.{n} "))) {
        let t = talks(&lab);
        assert!(t["error"].as_str().is_some_and(|e| e.contains("needs nftables 1.0.9")) && !looking(&lab), "{t}. With {version}");
        assert!(std::env::var_os("CI").is_none(), "conversations need another nftables: {version}");
    } else {
        let first = talks(&lab);
        assert_eq!(first["talks"], serde_json::json!([]), "{first}. With {version}");
        assert!(looking(&lab));
        assert!(lab.inside("web", "ping -c2 -i0.2 -s72 10.40.0.9").0);
        assert!(!lab.inside("db", "ping -c1 -W1 10.40.0.128").0, "there is no rule for it");
        assert!(lab.finds("db.lan.internal").is_some());
        let t = talks(&lab);
        let all = t["talks"].as_array().unwrap();
        let ping = all.iter().find(|t| t["service"] == "icmp").unwrap_or_else(|| panic!("{t}"));
        assert_eq!((&ping["from"]["vm"], &ping["to"]["vm"], &ping["network"]), (&"web".into(), &"vm-2".into(), &"lan".into()), "{t}");
        // Two of 100 bytes, once each, in both ways.
        assert_eq!((&ping["sent"], &ping["received"]), (&200.into(), &200.into()), "{t}");
        assert!(all.iter().any(|t| t["service"] == "udp/53" && t["to"]["node"] == "a"), "{t}");
        assert!(!all.iter().any(|t| t["from"]["vm"] == "vm-2"), "what the filter stops is not a conversation: {t}");
    }
    // And the network is still as it was declared.
    assert!(lab.ok("node", &apply).contains("No changes."));

    // The module dies: machines go on talking, and find each other again when it is back.
    let mut module = lab.children.remove(0);
    module.kill().unwrap();
    module.wait().unwrap();
    assert!(lab.inside("web", "ping -c1 -W2 10.40.0.9").0);
    assert_eq!(lab.finds("db.lan.internal"), None);
    lab.serve();
    wait("it is found again", || lab.finds("db.lan.internal").as_deref() == Some("10.40.0.9"));
    wait("nothing is counted for nobody", || !looking(&lab));

    // A client of others.
    let script = lab.dir.join("told");
    std::fs::write(&script, "#!/bin/sh\necho \"$1 $ip $dns $domain\"\n").unwrap();
    lab.ok("web", &format!("chmod 755 {}", script.display()));
    assert!(run(&["sh", "-c", "busybox --list | grep -x udhcpc"]).0, "install a busybox with udhcpc");
    lab.ok("web", "ip addr flush dev eth0");
    let out = lab.ok("web", &format!("busybox udhcpc -i eth0 -n -q -f -s {}", script.display()));
    assert!(out.contains("bound 10.40.0.128 10.40.0.254 lan.internal"), "{out}");
    println!("Also with udhcpc.");
}
