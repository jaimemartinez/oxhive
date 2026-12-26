//! IPv6 with real machines and a neighbour that lies. As in `netns.rs`, everything is inside
//! `oxhsix-…` namespaces that are deleted at the end.
//!
//!   CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER="sudo -n" \
//!     cargo test -p oxhive-net --test ipv6_netns -- --ignored --test-threads=1
#![cfg(target_os = "linux")]

use oxhive_net::{Desired, compile};
use std::io::{Read, Write};
use std::net::{Ipv6Addr, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const DB: &str = "52:54:00:00:00:02";
const LIAR: &str = "52:54:00:00:00:03";
const DB_LINK: &str = "fe80::5054:ff:fe00:2";
const LIAR_LINK: &str = "fe80::5054:ff:fe00:3";
const NEIGHBOURS: &str = "ff02::1";

/// The module runs as in a small system, where nobody gives names to protocols, services nor routes.
/// It only changes what it sees: `ip netns exec` has mounts of its own.
const BARE: &str = "for f in /etc/protocols /etc/services; do [ ! -e $f ] || mount --bind /dev/null $f; done; \
    for d in /etc /usr/share /usr/lib; do [ ! -d $d/iproute2 ] || mount -t tmpfs none $d/iproute2; done; exec \"$0\" \"$@\"";

struct Lab {
    prefix: String,
    dir: PathBuf,
    children: Vec<Child>,
}

impl Drop for Lab {
    fn drop(&mut self) {
        for c in &mut self.children {
            let _ = c.kill();
            let _ = c.wait();
        }
        for n in ["node", "street", "web", "db", "liar", "old1", "old2"] {
            let _ = Command::new("ip").args(["netns", "delete", &self.ns(n)]).stderr(Stdio::null()).status();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn run(args: &[&str]) -> (bool, String) {
    let o = Command::new(args[0]).args(&args[1..]).stdin(Stdio::null()).output().unwrap();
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

    fn helper(&self, ns: &str, role: &str, what: &str) -> Command {
        let mut c = Command::new("ip");
        c.args(["netns", "exec", &self.ns(ns)]).arg(std::env::current_exe().unwrap());
        c.args(["--ignored", "--exact", "helper", "--nocapture"]).env("OXHSIX_ROLE", role).env("OXHSIX_WHAT", what);
        c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        c
    }

    fn listen(&mut self, ns: &str, port: u16) {
        let c = self.helper(ns, "listen", &format!("[::]:{port}")).spawn().unwrap();
        self.children.push(c);
        wait("it listens", || self.ok(ns, "ss -Hltn").contains(&format!(":{port} ")));
    }

    fn connects(&self, ns: &str, to: &str) -> bool {
        self.helper(ns, "connect", to).status().unwrap().success()
    }

    fn send(&self, ns: &str, frame: &[u8]) {
        let hex: String = frame.iter().map(|b| format!("{b:02x}")).collect();
        assert!(self.helper(ns, "send", &hex).status().unwrap().success(), "{ns} could not send");
    }

    /// Which card `web` believes that `db` has.
    fn believed(&self) -> String {
        self.ok("web", &format!("ip -6 neigh show {DB_LINK} dev eth0"))
    }

    fn rules(&self) -> String {
        self.ok("node", "nft list table bridge oxhive_net")
    }
}

/// The programs that run inside the machines.
#[test]
#[ignore = "only run by the others of this file"]
fn helper() {
    let (Ok(role), Ok(what)) = (std::env::var("OXHSIX_ROLE"), std::env::var("OXHSIX_WHAT")) else { return };
    match role.as_str() {
        "listen" => {
            for s in TcpListener::bind(&what).unwrap().incoming() {
                let _ = s.unwrap().write_all(b"here");
            }
        }
        "connect" => {
            let to: SocketAddr = what.parse().unwrap();
            let mut s = TcpStream::connect_timeout(&to, Duration::from_secs(2)).unwrap();
            s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut b = [0; 4];
            s.read_exact(&mut b).unwrap();
        }
        "send" => send(&(0..what.len()).step_by(2).map(|i| u8::from_str_radix(&what[i..i + 2], 16).unwrap()).collect::<Vec<_>>()),
        r => panic!("{r}"),
    }
}

/// A frame exactly as it is given, which no usual program would send.
fn send(frame: &[u8]) {
    unsafe extern "C" {
        fn socket(domain: i32, kind: i32, protocol: i32) -> i32;
        fn sendto(fd: i32, buf: *const u8, len: usize, flags: i32, to: *const u8, size: u32) -> isize;
    }
    let index: u32 = std::fs::read_to_string("/sys/class/net/eth0/ifindex").unwrap().trim().parse().unwrap();
    let mut to = [0u8; 20]; // sockaddr_ll
    to[..2].copy_from_slice(&17u16.to_ne_bytes());
    to[2..4].copy_from_slice(&frame[12..14]);
    to[4..8].copy_from_slice(&index.to_ne_bytes());
    // SAFETY: both buffers live through the calls and have the sizes that are given.
    let sent = unsafe { sendto(socket(17, 3, 0), frame.as_ptr(), frame.len(), 0, to.as_ptr(), 20) };
    assert_eq!(sent, frame.len() as isize, "{}", std::io::Error::last_os_error());
}

fn mac(s: &str) -> Vec<u8> {
    s.split(':').map(|b| u8::from_str_radix(b, 16).unwrap()).collect()
}

/// An ICMPv6 message in its frame. `before` goes between the header and the message.
fn icmp(card: &str, from: &str, to: &str, before: &[u8], message: &[u8]) -> Vec<u8> {
    let (from, to): (Ipv6Addr, Ipv6Addr) = (from.parse().unwrap(), to.parse().unwrap());
    let mut m = message.to_vec();
    let all = [&from.octets()[..], &to.octets(), &(m.len() as u32).to_be_bytes(), &[0, 0, 0, 58], &m].concat();
    let mut s: u32 = all.chunks(2).map(|c| u32::from(u16::from_be_bytes([c[0], *c.get(1).unwrap_or(&0)]))).sum();
    while s > 0xffff {
        s = (s & 0xffff) + (s >> 16);
    }
    m[2..4].copy_from_slice(&(!(s as u16)).to_be_bytes());
    let next = if before.is_empty() { 58 } else { 0 };
    let len = ((before.len() + m.len()) as u16).to_be_bytes();
    [&[0x33, 0x33, 0, 0, 0, 1][..], &mac(card), &[0x86, 0xdd, 0x60, 0, 0, 0], &len, &[next, 255], &from.octets(), &to.octets(), before, &m].concat()
}

/// "`about` is at `card`", replacing what was known.
fn answer(about: &str, options: &[u8]) -> Vec<u8> {
    [&[136, 0, 0, 0, 0x20, 0, 0, 0][..], &about.parse::<Ipv6Addr>().unwrap().octets(), options].concat()
}

/// "I am a router, and this network is `block`".
fn router(block: &str) -> Vec<u8> {
    let prefix = [&[3, 4, 64, 0xc0, 0, 1, 0, 0, 0, 0, 0x80, 0, 0, 0, 0, 0][..], &block.parse::<Ipv6Addr>().unwrap().octets()].concat();
    [&[134, 0, 0, 0, 64, 0, 0x07, 0x08, 0, 0, 0, 0, 0, 0, 0, 0][..], &prefix].concat()
}

#[test]
#[ignore = "needs Linux, root, iproute2 and nftables"]
fn machines_speak_ipv6_and_none_can_pass_for_another() {
    let id = format!("oxhsix-{}", std::process::id());
    let mut lab = Lab { prefix: format!("{id}-"), dir: std::env::temp_dir().join(&id), children: vec![] };
    std::fs::create_dir_all(&lab.dir).unwrap();
    for n in ["node", "street", "web", "db", "liar", "old1", "old2"] {
        assert!(run(&["ip", "netns", "add", &lab.ns(n)]).0);
        lab.ok(n, "ip link set lo up");
    }
    assert!(run(&["ip", "link", "add", "up0", "netns", &lab.ns("node"), "type", "veth", "peer", "name", "eth0", "netns", &lab.ns("street")]).0);
    lab.ok("node", "ip link set up0 up");
    lab.ok("street", "ip link set eth0 up");

    let d = Desired::from_json(
        r#"{ "nodes": [{"name":"a","ip":"0.0.0.0"}],
        "networks": [
          {"name":"lan","kind":{"vlan":{"vlan":20,"interfaces":{"a":"up0"}}},"cidrs":["10.20.0.0/24"],"ipv6":{"cidr":"2001:db8:1::/64","router":"fe80::1"}},
          {"name":"old","kind":{"local":{"node":"a"}},"cidrs":["10.30.0.0/24"]}],
        "ports": [
          {"vm":"web","network":"lan","mac":"52:54:00:00:00:01"}, {"vm":"db","network":"lan","mac":"52:54:00:00:00:02"}, {"vm":"liar","network":"lan","mac":"52:54:00:00:00:03"},
          {"vm":"old1","network":"old","mac":"52:54:00:00:00:04"}, {"vm":"old2","network":"old","mac":"52:54:00:00:00:05"}],
        "groups": [{"name":"web","vms":["web","old1"]},{"name":"db","vms":["db","old2"]}],
        "rules": [
          {"name":"web-to-db","from":{"group":"web"},"to":"db","services":["tcp/5432","icmp"]},
          {"name":"street-to-web","from":{"cidr6":"2001:db8:1::/64"},"to":"web","services":["tcp/443"]}] }"#,
    )
    .unwrap();
    let file = lab.dir.join("network.json");
    std::fs::write(&file, serde_json::to_vec(&d).unwrap()).unwrap();
    let apply = format!("{} --data {} apply --file {} --node a", env!("CARGO_BIN_EXE_oxhive-net"), lab.dir.join("data").display(), file.display());
    let node = lab.ns("node");
    let apply = || {
        let (ok, out) = run(&[&["ip", "netns", "exec", &node, "sh", "-ec", BARE][..], &apply.split_whitespace().collect::<Vec<_>>()].concat());
        assert!(ok, "{out}");
        out
    };
    println!("{}", apply());
    assert!(apply().contains("No changes."), "what is read from the node is not what was written");

    for t in compile(&d, "a").unwrap().taps {
        let p = d.ports.iter().find(|p| p.vm == t.vm).unwrap();
        assert!(run(&["ip", "link", "add", &t.name, "netns", &lab.ns("node"), "type", "veth", "peer", "name", "eth0", "netns", &lab.ns(&t.vm)]).0);
        lab.ok("node", &format!("ip link set {} master {} up", t.name, t.bridge));
        lab.ok(&t.vm, &format!("ip link set eth0 address {} up", p.mac));
    }

    // The router of the cable, which is not of Oxhive, says which network this is.
    lab.ok("street", "ip link add link eth0 name far type vlan id 20");
    lab.ok("street", "ip link set eth0 address 02:00:00:00:00:09");
    lab.ok("street", "ip link set far address 02:00:00:00:00:09 up");
    lab.ok("street", "ip addr add 2001:db8:1::9/64 dev far nodad");
    lab.ok("street", "ip addr add fe80::1/64 dev far nodad");
    let mut real = icmp("02:00:00:00:00:09", "fe80::1", NEIGHBOURS, &[], &router("2001:db8:1::"));
    real.splice(12..12, [0x81, 0x00, 0x00, 0x14]); // VLAN 20
    let has = |lab: &Lab, vm: &str, what: &str| lab.ok(vm, "ip -6 addr show dev eth0 -tentative").contains(what);
    for (vm, n) in [("web", 1), ("db", 2), ("liar", 3)] {
        wait("it makes its own address", || {
            lab.send("street", &real);
            has(&lab, vm, &format!("2001:db8:1:0:5054:ff:fe00:{n}/64"))
        });
    }
    let (web, db) = ("2001:db8:1:0:5054:ff:fe00:1", "2001:db8:1:0:5054:ff:fe00:2");

    lab.listen("db", 5432);
    lab.listen("db", 22);
    lab.listen("web", 443);
    wait("the rule lets it in", || lab.connects("web", &format!("[{db}]:5432")));
    assert!(lab.inside("web", &format!("ping -6 -c1 -W2 {db}")).0, "a ping is let in by the same rule");
    assert!(!lab.connects("web", &format!("[{db}]:22")) && !lab.connects("liar", &format!("[{db}]:5432")));
    assert!(!lab.inside("liar", &format!("ping -6 -c1 -W2 {db}")).0);
    wait("from the cable", || lab.connects("street", &format!("[{web}]:443")));
    assert!(!lab.connects("street", &format!("[{db}]:5432")));
    // One that it invents, as many systems do.
    lab.ok("web", "ip addr add 2001:db8:1::abcd:1/64 dev eth0");
    wait("with another address of the network", || has(&lab, "web", "abcd:1/64"));
    assert!(lab.inside("web", &format!("ping -6 -c1 -W2 -I 2001:db8:1::abcd:1 {db}")).0);
    let rules = lab.rules();
    for note in ["false neighbour or router", "answers for another", "claims the IPv6"] {
        let bad: Vec<_> = rules.lines().filter(|l| l.contains(note) && !l.contains("packets 0 ")).collect();
        assert!(bad.is_empty(), "honest machines were stopped: {bad:?}");
    }

    // Where there is no IPv6, there is none, not even on the same switch.
    assert!(!lab.inside("old1", "ping -6 -c1 -W2 fe80::5054:ff:fe00:5%eth0").0);

    // Addresses of others, and from outside the network.
    for (from, why) in [(db, "that of another"), ("2001:db8:2::7", "one of another network")] {
        lab.ok("liar", &format!("ip addr add {from}/128 dev eth0 nodad"));
        assert!(!lab.inside("liar", &format!("ping -6 -c1 -W1 -I {from} {web}")).0, "{why}");
        lab.ok("liar", &format!("ip addr del {from}/128 dev eth0"));
    }

    let mine = [&[2, 1][..], &mac(LIAR)].concat();
    let number = [14, 1, 1, 2, 3, 4, 5, 6];
    let lies = [
        ("it is at my card", icmp(LIAR, LIAR_LINK, NEIGHBOURS, &[], &answer(DB_LINK, &mine))),
        ("the same, from its address", icmp(LIAR, DB_LINK, NEIGHBOURS, &[], &answer(DB_LINK, &mine))),
        ("the same, with something before", icmp(LIAR, LIAR_LINK, NEIGHBOURS, &[], &answer(DB_LINK, &[&number[..], &mine].concat()))),
        ("the same, behind another header", icmp(LIAR, LIAR_LINK, NEIGHBOURS, &[58, 0, 1, 4, 0, 0, 0, 0], &answer(DB_LINK, &mine))),
    ];
    let stale = |lab: &Lab| {
        lab.ok("web", &format!("ip -6 neigh replace {DB_LINK} lladdr {DB} dev eth0 nud stale"));
        assert!(lab.believed().contains(DB));
    };
    for (what, lie) in &lies {
        stale(&lab);
        lab.send("liar", lie);
        std::thread::sleep(Duration::from_millis(300));
        assert!(lab.believed().contains(DB), "{what}: {}", lab.believed());
    }
    let false_router = icmp(LIAR, LIAR_LINK, NEIGHBOURS, &[], &router("2001:db8:bad::"));
    lab.send("liar", &false_router);
    std::thread::sleep(Duration::from_millis(500));
    assert!(!lab.ok("web", "ip -6 route").contains(LIAR_LINK) && !has(&lab, "web", "2001:db8:bad:"));
    // To say that an address is taken, so that its owner does not use it.
    lab.ok("db", "ip link set eth0 down");
    lab.ok("db", "ip link set eth0 up");
    for _ in 0..15 {
        lab.send("liar", &icmp(LIAR, LIAR_LINK, NEIGHBOURS, &[], &answer(DB_LINK, &mine)));
        std::thread::sleep(Duration::from_millis(100));
    }
    wait("it goes on with its address", || has(&lab, "db", DB_LINK));
    assert!(!lab.ok("db", "ip -6 addr show dev eth0").contains("dadfailed"));

    // Without the filter, every one of those does work: it was the filter that stopped them.
    lab.ok("node", "nft delete table bridge oxhive_net");
    for (what, lie) in &lies {
        stale(&lab);
        lab.send("liar", lie);
        std::thread::sleep(Duration::from_millis(300));
        assert!(lab.believed().contains(LIAR), "without the filter it should have worked: {what}: {}", lab.believed());
    }
    lab.send("liar", &false_router);
    wait("the false router is believed", || lab.ok("web", "ip -6 route").contains(LIAR_LINK));
}
