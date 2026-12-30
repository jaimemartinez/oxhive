//! Networks between nodes with the real kernel: three nodes and their machines are network
//! namespaces. Linux and root only:
//!
//!   CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER="sudo -n" \
//!     cargo test -p oxhive-net --test spans_netns -- --ignored --test-threads=1
//!
//! Everything happens inside `oxtest-…` namespaces, deleted at the end, also on failure. The
//! machine's own network is not touched.
#![cfg(target_os = "linux")]

use rustix::thread::{LinkNameSpaceType, move_into_link_name_space};
use serde_json::{Value, json};
use std::fs::File;
use std::io::{Read, Write};
use std::net::{Ipv6Addr, SocketAddrV6, TcpListener, TcpStream, UdpSocket};
use std::os::fd::{AsFd, AsRawFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

const PREFIX: &str = "oxtest-";
const BLOCK: &str = "2001:db8:9::/64";
const NETWORKD: &str = "/usr/lib/systemd/systemd-networkd";
const NODES: [&str; 3] = ["a", "b", "c"];
/// Said by the machines: it must never be seen between the nodes.
const SECRET: &[u8] = b"nobody-may-read-this";

/// The module runs as in a small system, where nobody gives names to protocols, services nor routes.
/// It only changes what it sees: `ip netns exec` has mounts of its own.
const BARE: &str = "for f in /etc/protocols /etc/services; do [ ! -e $f ] || mount --bind /dev/null $f; done; \
    for d in /etc /usr/share /usr/lib; do [ ! -d $d/iproute2 ] || mount -t tmpfs none $d/iproute2; done; exec \"$0\" \"$@\"";

fn run(cmd: &[&str]) -> Output {
    Command::new(cmd[0]).args(&cmd[1..]).stdin(Stdio::null()).output().unwrap_or_else(|e| panic!("{cmd:?}: {e}"))
}

fn ok(cmd: &[&str]) -> String {
    let o = run(cmd);
    assert!(o.status.success(), "{cmd:?}: {}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn delete_namespaces() {
    for l in String::from_utf8_lossy(&run(&["ip", "netns", "list"]).stdout).lines() {
        if let Some(n) = l.split_whitespace().next().filter(|n| n.starts_with(PREFIX)) {
            run(&["ip", "netns", "delete", n]);
        }
    }
}

fn wait(what: &str, mut f: impl FnMut() -> bool) -> Duration {
    let start = Instant::now();
    while !f() {
        assert!(start.elapsed() < Duration::from_secs(60), "did not happen: {what}");
        std::thread::sleep(Duration::from_millis(100));
    }
    println!("{what}: after {:?}", start.elapsed());
    start.elapsed()
}

fn mac(vm: usize) -> String {
    format!("52:54:00:00:00:{vm:02x}")
}

fn tun(name: &str) -> File {
    unsafe extern "C" {
        fn ioctl(fd: i32, request: std::ffi::c_ulong, ...) -> i32;
    }
    let f = File::options().read(true).write(true).open("/dev/net/tun").unwrap();
    let mut request = [0u8; 40];
    request[..name.len()].copy_from_slice(name.as_bytes());
    request[16..18].copy_from_slice(&0x1002u16.to_ne_bytes()); // IFF_TAP | IFF_NO_PI
    // SAFETY: the descriptor is open and the request is a complete `ifreq`.
    let r = unsafe { ioctl(f.as_raw_fd(), 0x4004_54ca, request.as_mut_ptr()) };
    assert_eq!(r, 0, "{}", std::io::Error::last_os_error());
    f
}

/// Not a test: these are the programs that run inside the nodes and the machines.
#[test]
#[ignore = "only run by the others of this file"]
fn helper() {
    let get = |k: &str| std::env::var(format!("OXTEST_{k}")).unwrap_or_default();
    let seconds = |s| Some(Duration::from_secs(s));
    match get("ROLE").as_str() {
        // What QEMU is to a machine: a cable between its card and the interface of the node. Like
        // it, when the machine wakes up here it says so.
        "machine" => {
            let node = tun(&get("TAP"));
            move_into_link_name_space(File::open(get("NS")).unwrap().as_fd(), Some(LinkNameSpaceType::Network)).unwrap();
            let guest = tun("eth0");
            let m: Vec<u8> = get("MAC").split(':').map(|x| u8::from_str_radix(x, 16).unwrap()).collect();
            let mut awake = [&[0xff; 6][..], &m, &[0x80, 0x35, 0, 1, 8, 0, 6, 4, 0, 3], &m, &[0; 4], &m, &[0; 4]].concat();
            awake.resize(60, 0);
            // Five times, as QEMU: the first one can find the port still without carrier.
            let mut says = node.try_clone().unwrap();
            std::thread::spawn(move || {
                for wait in [0, 50, 150, 250, 350] {
                    std::thread::sleep(Duration::from_millis(wait));
                    let _ = says.write_all(&awake);
                }
            });
            let (n, g) = (node.try_clone().unwrap(), guest.try_clone().unwrap());
            std::thread::spawn(move || cable(n, g));
            cable(guest, node);
        }
        "listen" => {
            for s in TcpListener::bind(get("ADDR")).unwrap().incoming() {
                std::thread::spawn(move || {
                    let (mut s, mut b) = (s.unwrap(), [0; 4096]);
                    while let Ok(n @ 1..) = s.read(&mut b) {
                        if s.write_all(&b[..n]).is_err() {
                            break;
                        }
                    }
                });
            }
        }
        // One connection, over which it says things until the file appears.
        "talk" => {
            let mut s = TcpStream::connect_timeout(&get("ADDR").parse().unwrap(), Duration::from_secs(2)).unwrap();
            s.set_read_timeout(seconds(20)).unwrap();
            let say = SECRET.repeat(400);
            let mut back = vec![0; say.len()];
            loop {
                s.write_all(&say).unwrap();
                s.read_exact(&mut back).unwrap();
                assert!(back == say);
                if get("UNTIL").is_empty() || Path::new(&get("UNTIL")).exists() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        // Answers once, and not until the file appears.
        "late" => {
            let (mut s, _) = TcpListener::bind(get("ADDR")).unwrap().accept().unwrap();
            let mut b = [0; 5];
            s.read_exact(&mut b).unwrap();
            while !Path::new(&get("UNTIL")).exists() {
                std::thread::sleep(Duration::from_millis(50));
            }
            s.write_all(b"ready").unwrap();
            let _ = s.read(&mut b);
        }
        // Asks, and only waits.
        "ask" => {
            let mut s = TcpStream::connect_timeout(&get("ADDR").parse().unwrap(), Duration::from_secs(2)).unwrap();
            s.set_read_timeout(seconds(20)).unwrap();
            s.write_all(b"when?").unwrap();
            let mut b = [0; 5];
            s.read_exact(&mut b).unwrap();
            assert_eq!(&b, b"ready");
        }
        "dhcp" => {
            let s = UdpSocket::bind("0.0.0.0:68").unwrap();
            s.set_broadcast(true).unwrap();
            s.set_read_timeout(seconds(5)).unwrap();
            let m: Vec<u8> = get("MAC").split(':').map(|x| u8::from_str_radix(x, 16).unwrap()).collect();
            let ask = [&[1, 1, 6, 0, 1, 2, 3, 4][..], &[0; 20], &m, &[0; 202], &[99, 130, 83, 99, 53, 1, 1, 255], &[0; 60]].concat();
            s.send_to(&ask, "255.255.255.255:67").unwrap();
            let (mut b, mut got) = ([0; 1500], 0);
            while let Ok((n, from)) = s.recv_from(&mut b) {
                got += 1;
                println!("\nlease {}.{}.{}.{} from {} of {n}", b[16], b[17], b[18], b[19], from.ip());
                s.set_read_timeout(seconds(1)).unwrap();
            }
            println!("\nanswers {got}");
        }
        "swallow" => swallow(&get("ADDR")),
        "speed" => speed(&get("ADDR")),
        // Asks for an address over IPv6, and then renews it with whoever gave it.
        "dhcp6" => {
            let s = UdpSocket::bind("[::]:546").unwrap();
            let index = std::fs::read_to_string("/sys/class/net/eth0/ifindex").unwrap().trim().parse().unwrap();
            let to = SocketAddrV6::new("ff02::1:2".parse().unwrap(), 547, 0, index);
            s.set_read_timeout(seconds(2)).unwrap();
            let m: Vec<u8> = get("MAC").split(':').map(|x| u8::from_str_radix(x, 16).unwrap()).collect();
            let who = [&[0, 1, 0, 10, 0, 3, 0, 1][..], &m, &[0, 3, 0, 12, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0]].concat();
            let mut server = vec![];
            for (what, ask) in [("lease", &[1, 7, 7, 7][..]), ("renewed", &[5, 8, 8, 8])] {
                let quick: &[u8] = if what == "lease" { &[0, 14, 0, 0] } else { &[] };
                s.send_to(&[ask, &who, quick, &server].concat(), to).unwrap();
                let mut b = [0; 1500];
                let (n, from) = match s.recv_from(&mut b) {
                    Ok(r) => r,
                    Err(e) => return println!("\nnobody answered message {}: {e}", ask[0]),
                };
                assert!(b[0] == 7 && b[1..4] == ask[1..], "{:?}", &b[..n]);
                let mut o = &b[4..n];
                while !o.is_empty() {
                    let len = usize::from(o[3]);
                    match o[1] {
                        2 => server = o[..4 + len].to_vec(),
                        // The first thing in the group is the address.
                        3 => println!("\n{what} {} from {}", Ipv6Addr::from(<[u8; 16]>::try_from(&o[20..36]).unwrap()), from.ip()),
                        _ => {}
                    }
                    o = &o[4 + len..];
                }
            }
        }
        "shout" => {
            let s = UdpSocket::bind("0.0.0.0:0").unwrap();
            s.set_broadcast(true).unwrap();
            for _ in 0..3000 {
                let _ = s.send_to(b"hello", "10.9.0.255:9");
            }
        }
        _ => {}
    }
}

fn cable(mut from: File, mut to: File) {
    let mut b = vec![0; 1 << 16];
    loop {
        match from.read(&mut b) {
            Ok(n) => drop(to.write(&b[..n])),
            Err(_) => std::thread::sleep(Duration::from_millis(10)),
        }
    }
}

struct Lab {
    dir: PathBuf,
    id: u32,
    modules: Vec<Child>,
    machines: Vec<Option<Child>>,
    others: Vec<Child>,
    /// Node on which each machine is; the first one is not used.
    place: Vec<usize>,
    keys: Vec<Value>,
    /// The network also has IPv6.
    six: bool,
    /// Of the card of machine 1.
    limit: Option<u32>,
}

impl Drop for Lab {
    fn drop(&mut self) {
        for c in self.modules.iter_mut().chain(self.machines.iter_mut().flatten()).chain(&mut self.others) {
            let _ = c.kill();
            let _ = c.wait();
        }
        delete_namespaces();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Lab {
    fn new(place: &[usize]) -> Lab {
        delete_namespaces();
        let id = std::process::id();
        let dir = std::env::temp_dir().join(format!("{PREFIX}{id}"));
        std::fs::create_dir_all(&dir).unwrap();
        let mut lab = Lab { dir, id, modules: vec![], machines: vec![], others: vec![], place: vec![0], keys: vec![], six: false, limit: None };
        lab.add("wire");
        lab.ip("wire", "link add br0 type bridge");
        lab.ip("wire", "link set br0 up");
        for (i, n) in NODES.iter().enumerate() {
            lab.add(n);
            ok(&["ip", "link", "add", "under0", "netns", &lab.ns(n), "type", "veth", "peer", "name", n, "netns", &lab.ns("wire")]);
            lab.ip(n, "link set under0 up");
            lab.ip("wire", &format!("link set dev {n} master br0 up"));
            lab.ip(n, &format!("addr add 192.0.2.{}/24 dev under0", i + 1));
            lab.ip(n, "route add default via 192.0.2.254");
            lab.serve(i, false);
            let (status, spans) = lab.call(i, "GET", "/v1/vm/shared", Value::Null);
            assert_eq!(status, 200, "{spans}");
            lab.keys.push(spans["key"].clone());
        }
        for (i, node) in place.iter().enumerate() {
            let vm = i + 1;
            let ns = format!("vm{vm}");
            lab.add(&ns);
            lab.ip(&ns, "tuntap add dev eth0 mode tap");
            lab.ip(&ns, &format!("link set eth0 address {} mtu 1350 up", mac(vm)));
            lab.ip(&ns, &format!("addr add 10.9.0.{vm}/24 dev eth0"));
            lab.place.push(*node);
        }
        lab.machines.resize_with(place.len() + 1, || None);
        lab
    }

    fn ns(&self, n: &str) -> String {
        format!("{PREFIX}{}-{n}", self.id)
    }

    fn add(&self, n: &str) {
        ok(&["ip", "netns", "add", &self.ns(n)]);
        self.ip(n, "link set lo up");
        self.inside(n, &["sysctl", "-qw", "net.bridge.bridge-nf-call-iptables=0"]);
    }

    fn ip(&self, ns: &str, args: &str) -> String {
        let ns = self.ns(ns);
        ok(&[&["ip", "-n", &ns][..], &args.split_whitespace().collect::<Vec<_>>()].concat())
    }

    fn inside(&self, ns: &str, cmd: &[&str]) -> Output {
        run(&[&["ip", "netns", "exec", &self.ns(ns)][..], cmd].concat())
    }

    /// The node is left without its filter, and its service does not put it back: the tables with that name are now of somebody else.
    fn open(&self, node: &str) {
        // Since Linux 6.9 nobody else can delete them while they are of the service, which lets go of them when somebody is changing the networks.
        let change = File::create(self.dir.join(node).join("lock")).unwrap();
        change.lock().unwrap();
        let gone = "delete table bridge oxhive_net; delete table inet oxhive_net";
        wait("the service lets go of its filter", || self.inside(node, &["nft", &format!("{gone}; add table bridge oxhive_net; add table inet oxhive_net")]).status.success());
        drop(change);
        // It looks at it several times each second.
        std::thread::sleep(Duration::from_secs(1));
        assert!(self.is_open(node), "it touched the filter of somebody else");
    }

    fn is_open(&self, node: &str) -> bool {
        let t = self.inside(node, &["nft", "list", "table", "bridge", "oxhive_net"]);
        t.status.success() && !String::from_utf8_lossy(&t.stdout).contains("chain")
    }

    /// Without those of somebody else, the service puts its own.
    fn close(&self, node: &str) {
        assert!(self.is_open(node), "it had its filter all the time");
        assert!(self.inside(node, &["nft", "delete table bridge oxhive_net; delete table inet oxhive_net"]).status.success());
        wait("the service puts the filter back by itself", || String::from_utf8_lossy(&self.inside(node, &["nft", "list", "table", "bridge", "oxhive_net"]).stdout).contains("chain"));
    }

    fn serve(&mut self, i: usize, again: bool) {
        let (data, socket) = (self.dir.join(NODES[i]), self.socket(i));
        let mut c = Command::new("ip");
        c.args(["netns", "exec", &self.ns(NODES[i]), "sh", "-ec", BARE, env!("CARGO_BIN_EXE_oxhive-net"), "--data", data.to_str().unwrap()]);
        c.args(["serve", "--node", NODES[i], "--restore", "--vm-user", "65534", "--vm-socket", socket.to_str().unwrap()]);
        let c = c.stdin(Stdio::null()).stdout(Stdio::null()).spawn().unwrap();
        if again {
            self.modules[i] = c;
        } else {
            self.modules.push(c);
        }
        wait("the module listens", || UnixStream::connect(&socket).is_ok());
    }

    fn socket(&self, i: usize) -> PathBuf {
        self.dir.join(format!("run-{}/vm.sock", NODES[i]))
    }

    fn call(&self, i: usize, method: &str, path: &str, body: Value) -> (u16, Value) {
        let body = if body.is_null() { String::new() } else { body.to_string() };
        let mut s = UnixStream::connect(self.socket(i)).unwrap();
        write!(s, "{method} {path} HTTP/1.0\r\nHost: x\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        (out[9..12].parse().unwrap(), serde_json::from_str(out.split_once("\r\n\r\n").unwrap().1).unwrap())
    }

    /// Every node hears where every machine is. `also`: one that is coming to a node.
    fn agree(&self, only: &[usize], also: Option<(usize, usize)>) {
        for &i in only {
            let card = |vm: usize| json!({ "mac": mac(vm), "ips": [format!("10.9.0.{vm}")] });
            let on = |j: usize| (1..self.place.len()).filter(|vm| self.place[*vm] == j || also == Some((*vm, j))).map(card).collect::<Vec<_>>();
            let peers: Vec<_> = (0..3).filter(|j| *j != i).map(|j| json!({ "name": NODES[j], "key": self.keys[j], "endpoint": format!("192.0.2.{}:14790", j + 1), "cards": on(j) })).collect();
            let all: Vec<_> = (1..self.place.len()).map(mac).collect();
            let red = json!({ "id": "7".repeat(32), "name": "red", "vni": 7, "cidr": "10.9.0.0/24", "mtu": 1350, "gateway": "10.9.0.1", "peers": peers,
                "groups": [{ "name": "all", "macs": all }], "rules": [{ "name": "some", "from": { "group": "all" }, "to": "all", "services": ["icmp", "tcp/5432"] }] });
            let mut red = red;
            if self.six {
                red["ipv6"] = json!(BLOCK);
            }
            let (status, r) = self.call(i, "PUT", "/v1/vm/shared", json!({ "networks": [red] }));
            assert!(status == 200 && r["networks"][0]["problems"] == json!([]), "{r}");
        }
    }

    /// Gives a node its ports and returns the interface of each machine.
    fn plug(&self, i: usize, vms: &[usize]) -> Vec<String> {
        let card = |vm: &usize| json!({ "vm": vm, "network": "red", "mac": mac(*vm), "ips": [format!("10.9.0.{vm}")], "running": true, "limit": self.limit.filter(|_| *vm == 1) });
        let (status, r) = self.call(i, "PUT", "/v1/vm/ports", json!({ "vms": vms, "cards": vms.iter().map(card).collect::<Vec<_>>() }));
        assert_eq!(status, 200, "{r}");
        r.as_array().unwrap().iter().map(|p| p["tap"].as_str().unwrap_or_else(|| panic!("{r}")).to_string()).collect()
    }

    fn helper(&self, ns: &str, role: &str, vars: &[(&str, &str)]) -> Command {
        let mut c = Command::new("ip");
        c.args(["netns", "exec", &self.ns(ns)]).arg(std::env::current_exe().unwrap());
        c.args(["--ignored", "--exact", "helper", "--nocapture"]).env("OXTEST_ROLE", role);
        for (k, v) in vars {
            c.env(format!("OXTEST_{k}"), v);
        }
        c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        c
    }

    fn boot(&mut self, vm: usize, tap: &str) {
        let ns = format!("/run/netns/{}", self.ns(&format!("vm{vm}")));
        let c = self.helper(NODES[self.place[vm]], "machine", &[("TAP", tap), ("NS", &ns), ("MAC", &mac(vm))]).spawn().unwrap();
        self.machines[vm] = Some(c);
    }

    fn halt(&mut self, vm: usize) {
        let mut c = self.machines[vm].take().unwrap();
        c.kill().unwrap();
        c.wait().unwrap();
    }

    fn pings(&self, from: usize, to: usize, extra: &[&str]) -> bool {
        let to = format!("10.9.0.{to}");
        self.inside(&format!("vm{from}"), &[&["ping", "-nq", "-c", "1", "-W", "1"][..], extra, &[&to]].concat()).status.success()
    }

    fn contact(&self, i: usize, j: usize) -> Value {
        let (_, s) = self.call(i, "GET", "/v1/vm/shared", Value::Null);
        s["nodes"].as_array().unwrap().iter().find(|n| n["key"] == self.keys[j]).unwrap()["contact"].clone()
    }

    fn lease(&self, vm: usize) -> String {
        let ns = format!("vm{vm}");
        // As when it starts, without any address.
        self.ip(&ns, "addr flush dev eth0");
        self.ip(&ns, "route add default dev eth0");
        let o = self.helper(&ns, "dhcp", &[("MAC", &mac(vm))]).stdout(Stdio::piped()).output().unwrap();
        self.ip(&ns, "route del default");
        self.ip(&ns, &format!("addr add 10.9.0.{vm}/24 dev eth0"));
        String::from_utf8_lossy(&o.stdout).into_owned()
    }

    fn lease6(&self, vm: usize) -> String {
        let o = self.helper(&format!("vm{vm}"), "dhcp6", &[("MAC", &mac(vm))]).stdout(Stdio::piped()).stderr(Stdio::piped()).output().unwrap();
        format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
    }

    fn pings6(&self, from: usize, to: &str, extra: &[&str]) -> bool {
        self.inside(&format!("vm{from}"), &[&["ping", "-6", "-nq", "-c", "1", "-W", "1"][..], extra, &[to]].concat()).status.success()
    }

    /// One of the helpers above, with what it says of its end written down.
    fn speaker(&self, vm: &str, role: &str, vars: &[(&str, &str)]) -> (Child, PathBuf) {
        let file = self.dir.join(format!("{vm}-{role}.said"));
        (self.helper(vm, role, vars).stderr(File::create(&file).unwrap()).spawn().unwrap(), file)
    }

    /// It ended, and well.
    fn ended(&self, what: &str, (mut child, said): (Child, PathBuf)) {
        let status = child.wait().unwrap();
        assert!(status.success(), "{what}: {}", self.autopsy(&said));
    }

    /// How a connection ended, and what the first two nodes know of it.
    fn autopsy(&self, said: &Path) -> String {
        let mut out = std::fs::read_to_string(said).unwrap_or_default();
        for n in ["a", "b"] {
            for cmd in [&["sh", "-c", "conntrack -L 2>&1 || cat /proc/net/nf_conntrack"][..], &["bridge", "fdb", "show"], &["nft", "list", "table", "bridge", "oxhive_net"]] {
                let o = self.inside(n, cmd);
                out += &format!("\n== {n}: {cmd:?}\n{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
            }
        }
        for vm in 1..self.place.len() {
            out += &format!("\n== vm{vm}\n{}", String::from_utf8_lossy(&self.inside(&format!("vm{vm}"), &["ss", "-tnoi"]).stdout));
        }
        out
    }

    /// What is seen at an interface while something happens.
    fn seen(&self, ns: &str, interface: &str, filter: &str, f: impl FnOnce()) -> Vec<u8> {
        let file = self.dir.join("seen.pcap");
        let _ = std::fs::remove_file(&file);
        let mut c = Command::new("ip");
        c.args(["netns", "exec", &self.ns(ns), "tcpdump", "-Z", "root", "-U", "--immediate-mode", "-s0", "-ni", interface, "-w", file.to_str().unwrap(), filter]);
        let mut c = c.stdin(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        wait("tcpdump listens", || std::fs::metadata(&file).is_ok_and(|m| m.len() >= 24));
        f();
        std::thread::sleep(Duration::from_millis(500));
        c.kill().unwrap();
        c.wait().unwrap();
        std::fs::read(&file).unwrap()
    }
}

fn swallow(addr: &str) {
    for s in TcpListener::bind(addr).unwrap().incoming() {
        std::thread::spawn(move || std::io::copy(&mut s.unwrap(), &mut std::io::sink()));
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

fn contains(all: &[u8], part: &[u8]) -> bool {
    all.windows(part.len()).any(|w| w == part)
}

#[test]
#[ignore = "needs Linux, root, iproute2, nftables, tcpdump, ping and /dev/net/tun"]
fn a_network_between_three_nodes() {
    // Machines 1 and 4 on node a, 2 on b and 3 on c.
    let mut lab = Lab::new(&[0, 1, 2, 0]);
    lab.agree(&[0, 1, 2], None);
    let a = lab.plug(0, &[1, 4]);
    let (b, c) = (lab.plug(1, &[2]), lab.plug(2, &[3]));
    for (vm, tap) in [(1, &a[0]), (4, &a[1]), (2, &b[0]), (3, &c[0])] {
        lab.boot(vm, tap);
    }
    for (i, j) in [(0, 1), (0, 2), (1, 2), (2, 1)] {
        wait("two nodes hear each other", || lab.contact(i, j)["connected"] == true && lab.contact(i, j)["large"] == true);
    }
    for (i, j) in [(1, 2), (1, 3), (2, 3), (3, 1), (1, 4), (4, 2)] {
        wait("a machine reaches another", || lab.pings(i, j, &[]));
    }
    assert!(lab.pings(1, 2, &["-s", "1322", "-M", "do"]), "a packet as large as its card allows");

    // Between the nodes, nothing but encrypted packets.
    let server = lab.helper("vm3", "listen", &[("ADDR", "10.9.0.3:5432")]).spawn().unwrap();
    lab.others.push(server);
    let other = lab.helper("vm3", "listen", &[("ADDR", "10.9.0.3:80")]).spawn().unwrap();
    lab.others.push(other);
    let says = |lab: &Lab, vm: &str, port: &str| lab.helper(vm, "talk", &[("ADDR", port)]).status().unwrap().success();
    wait("the server answers", || says(&lab, "vm1", "10.9.0.3:5432"));
    assert!(!says(&lab, "vm1", "10.9.0.3:80"), "there is no rule for it");
    let inside = lab.seen("vm3", "eth0", "tcp", || assert!(says(&lab, "vm1", "10.9.0.3:5432")));
    assert!(contains(&inside, SECRET), "the machine does see it");
    let wire = lab.seen("wire", "br0", "", || assert!(says(&lab, "vm1", "10.9.0.3:5432")));
    assert!(wire.len() > 10_000 && !contains(&wire, SECRET) && !contains(&wire, &[10, 9, 0, 3]));
    let clear = lab.seen("wire", "br0", "not arp and not icmp6 and not (udp and src port 14790 and dst port 14790)", || assert!(says(&lab, "vm1", "10.9.0.3:5432")));
    assert_eq!(clear.len(), 24, "something else crossed: {clear:02x?}");
    // Each machine gets its own address, once, from its node.
    for vm in [1, 3] {
        let l = lab.lease(vm);
        assert!(l.contains(&format!("lease 10.9.0.{vm} from 10.9.0.254")) && l.contains("answers 1"), "{l}");
    }

    // False addresses do not leave.
    lab.ip("vm1", "addr flush dev eth0");
    lab.ip("vm1", "addr add 10.9.0.77/24 dev eth0");
    assert!(!lab.pings(1, 3, &[]));
    lab.ip("vm1", "addr flush dev eth0");
    lab.ip("vm1", "addr add 10.9.0.1/24 dev eth0");
    assert!(lab.pings(1, 3, &[]));
    // Nor get in, if a node lets them out: this one has lost its filter.
    lab.open("b");
    lab.ip("vm2", "addr flush dev eth0");
    lab.ip("vm2", "addr add 10.9.0.1/24 dev eth0");
    let false_ip = lab.seen("vm3", "eth0", "ether src 52:54:00:00:00:02", || assert!(!lab.pings(2, 3, &[])));
    assert_eq!(false_ip.len(), 24, "the address of machine 1 got in from node b");
    lab.ip("vm2", &format!("link set eth0 address {}", mac(1)));
    let false_mac = lab.seen("vm3", "eth0", "ether src 52:54:00:00:00:01", || assert!(!lab.pings(2, 3, &[])));
    assert_eq!(false_mac.len(), 24, "the card of machine 1 got in from node b");
    assert!(lab.pings(3, 1, &[]), "and nothing was diverted");
    lab.ip("vm2", &format!("link set eth0 address {}", mac(2)));
    lab.ip("vm2", "addr flush dev eth0");
    lab.ip("vm2", "addr add 10.9.0.2/24 dev eth0");
    lab.close("b");
    lab.plug(1, &[2]);
    wait("the filter is back", || lab.pings(2, 3, &[]));

    // Too many packets to everybody are cut at their own card.
    lab.helper("vm1", "shout", &[]).status().unwrap();
    let chain = lab.inside("a", &["nft", "list", "chain", "bridge", "oxhive_net", &format!("out_{}", a[0])]);
    let chain = String::from_utf8_lossy(&chain.stdout).into_owned();
    let cut: u64 = chain.lines().find(|l| l.contains("too many")).and_then(|l| l.split("packets ").nth(2)?.split(' ').next()?.parse().ok()).unwrap_or_else(|| panic!("{chain}"));
    assert!(cut > 1000, "{chain}");
    wait("it can speak again", || lab.pings(1, 3, &[]));

    // Node b is cut off: the others go on, and so do those of each node.
    let before = lab.contact(0, 1)["since"].as_u64().unwrap();
    lab.ip("wire", "link set dev b down");
    wait("node a notices", || lab.contact(0, 1)["connected"] == false);
    assert!(lab.contact(0, 1)["since"].as_u64().unwrap() > before);
    assert!(lab.pings(1, 3, &[]) && lab.pings(1, 4, &[]) && !lab.pings(1, 2, &[]));
    assert!(lab.lease(2).contains("lease 10.9.0.2"), "it needs nobody to give its addresses");
    lab.ip("wire", "link set dev b up");
    wait("they hear each other again", || lab.contact(0, 1)["connected"] == true);
    wait("and so do their machines", || lab.pings(1, 2, &[]));

    // Without any of the modules, everything goes on; and they come back to the same.
    for m in &mut lab.modules {
        m.kill().unwrap();
        m.wait().unwrap();
    }
    assert!(lab.pings(1, 3, &[]) && lab.pings(3, 2, &[]));
    for i in 0..3 {
        lab.serve(i, true);
    }
    assert!(lab.pings(1, 3, &[]) && lab.pings(3, 2, &[]));

    // Machine 1 goes from node a to node b while it talks to machine 3.
    let until = lab.dir.join("until");
    let mut talk = lab.speaker("vm1", "talk", &[("ADDR", "10.9.0.3:5432"), ("UNTIL", until.to_str().unwrap())]);
    // And while it waits, without anything more to say, for an answer of machine 4.
    let ready = lab.dir.join("ready");
    let slow = lab.helper("vm4", "late", &[("ADDR", "10.9.0.4:5432"), ("UNTIL", ready.to_str().unwrap())]).spawn().unwrap();
    lab.others.push(slow);
    let closed = lab.helper("vm1", "listen", &[("ADDR", "10.9.0.1:80")]).spawn().unwrap();
    lab.others.push(closed);
    wait("the slow one listens", || String::from_utf8_lossy(&lab.inside("vm4", &["ss", "-tln"]).stdout).contains(":5432"));
    let mut asks = lab.speaker("vm1", "ask", &[("ADDR", "10.9.0.4:5432")]);
    std::thread::sleep(Duration::from_secs(1));
    lab.agree(&[0, 1, 2], Some((1, 1)));
    let b = lab.plug(1, &[2, 1]);
    assert!(lab.pings(3, 1, &[]), "until it goes, it is where it was");
    lab.halt(1);
    lab.place[1] = 1;
    lab.boot(1, &b[1]);
    let gap = wait("machine 3 reaches it at its new node", || lab.pings(3, 1, &[]));
    assert!(gap < Duration::from_secs(4), "{gap:?}");
    assert!(lab.pings(4, 1, &[]), "those of the node it left also find it");
    lab.agree(&[0, 1, 2], None);
    lab.plug(0, &[4]);
    std::thread::sleep(Duration::from_secs(1));
    assert!(talk.0.try_wait().unwrap().is_none(), "its connection was cut: {}", lab.autopsy(&talk.1));
    std::fs::write(&until, "").unwrap();
    lab.ended("its connection was cut", talk);
    assert!(asks.0.try_wait().unwrap().is_none(), "it did not wait: {}", lab.autopsy(&asks.1));
    std::fs::write(&ready, "").unwrap();
    lab.ended("the answer that it waited for did not arrive", asks);
    assert!(!says(&lab, "vm4", "10.9.0.1:80"), "nobody may begin a connection because of that");
    assert!(lab.lease(1).contains("lease 10.9.0.1 from 10.9.0.254"));
    assert!(lab.pings(1, 2, &[]) && lab.pings(1, 4, &[]));

    // At the end nothing is left, and the node is as it was.
    lab.halt(4);
    lab.plug(0, &[]);
    assert_eq!(lab.call(0, "PUT", "/v1/vm/shared", json!({ "networks": [] })).0, 200);
    let links = lab.ip("a", "link show");
    assert!(!links.contains(": ox"), "{links}");
    assert!(lab.ip("a", "route show default").contains("192.0.2.254"));
    let tables = lab.inside("a", &["nft", "list", "tables"]);
    assert!(!String::from_utf8_lossy(&tables.stdout).contains("oxhive"));
}

fn six(vm: usize) -> String {
    format!("2001:db8:9:0:5054:ff:fe00:{vm:x}")
}

#[test]
#[ignore = "needs Linux, root, iproute2, nftables, tcpdump, ping and /dev/net/tun"]
fn ipv6_between_three_nodes() {
    // Machines 1 and 3 on node a, 2 on b and 4 on c.
    let mut lab = Lab::new(&[0, 1, 0, 2]);
    lab.agree(&[0, 1, 2], None);
    let a = lab.plug(0, &[1, 3]);
    let (b, c) = (lab.plug(1, &[2]), lab.plug(2, &[4]));
    for (vm, tap) in [(1, &a[0]), (3, &a[1]), (2, &b[0]), (4, &c[0])] {
        lab.boot(vm, tap);
    }
    wait("a machine reaches another", || lab.pings(1, 2, &[]) && lab.pings(1, 4, &[]));
    assert!(!lab.lease6(1).contains("lease"), "there is no IPv6 yet");

    // It is turned on with the machines running, and they hear of it without asking.
    lab.six = true;
    lab.agree(&[0, 1, 2], None);
    for vm in 1..=4 {
        let ns = format!("vm{vm}");
        wait("it knows the block", || lab.ip(&ns, "-6 route show dev eth0").contains(BLOCK));
        let mut l = String::new();
        wait("its node gives it an address", || {
            l = lab.lease6(vm);
            l.contains("renewed")
        });
        let giver = "from fe80::6f:78ff:fe00:7";
        assert!(l.contains(&format!("lease {} {giver}", six(vm))) && l.contains(&format!("renewed {} {giver}", six(vm))), "{l}");
        let has = lab.ip(&ns, "-6 addr show dev eth0 scope global");
        assert!(!has.contains("2001:"), "it made one by itself: {has}");
        assert!(!lab.ip(&ns, "-6 route").contains("default"), "the node said that it is a router");
        lab.ip(&ns, &format!("addr add {}/128 dev eth0", six(vm)));
    }
    for (i, j) in [(1, 2), (2, 1), (1, 3), (4, 1), (2, 4)] {
        wait("a machine reaches another by IPv6", || lab.pings6(i, &six(j), &[]));
    }
    assert!(lab.pings6(1, &six(2), &["-s", "1302", "-M", "do"]), "a packet as large as its card allows");
    let server = lab.helper("vm4", "listen", &[("ADDR", "[::]:5432")]).spawn().unwrap();
    lab.others.push(server);
    let other = lab.helper("vm4", "listen", &[("ADDR", "[::]:80")]).spawn().unwrap();
    lab.others.push(other);
    let says = |lab: &Lab, port: u16| lab.helper("vm1", "talk", &[("ADDR", &format!("[{}]:{port}", six(4)))]).status().unwrap().success();
    wait("the server answers", || says(&lab, 5432));
    assert!(!says(&lab, 80), "there is no rule for it");

    // One of the block that nobody gave it does not leave, though nobody has it.
    lab.ip("vm2", "addr add 2001:db8:9::bad/128 dev eth0 nodad");
    let out = lab.seen("vm4", "eth0", "ip6 src 2001:db8:9::bad", || assert!(!lab.pings6(2, &six(4), &["-I", "2001:db8:9::bad"])));
    assert_eq!(out.len(), 24, "an invented address got out");
    lab.ip("vm2", "addr del 2001:db8:9::bad/128 dev eth0");

    // Node b loses its filter, and its machine says that it is machine 1. It does not get in.
    lab.open("b");
    lab.ip("vm2", &format!("addr add {}/128 dev eth0 nodad", six(1)));
    let lies = |lab: &Lab| {
        lab.seen("vm4", "eth0", "ether src 52:54:00:00:00:02 and ip6", || {
            // It answers whoever asks who has it, and speaks with it.
            lab.ip("vm4", "-6 neigh flush dev eth0");
            lab.pings6(4, &six(1), &[]);
            lab.pings6(2, &six(4), &["-I", &six(1)]);
        })
    };
    let got = lies(&lab);
    assert_eq!(got.len(), 24, "the address of machine 1 got in from node b: {got:02x?}");
    assert!(lab.pings6(4, &six(1), &[]) && lab.ip("vm4", &format!("-6 neigh show {}", six(1))).contains(&mac(1)));
    // Without the filter of node c it does: it was the filter that stopped it.
    lab.open("c");
    assert!(lies(&lab).len() > 24, "the lie does not work even without a filter, so it proves nothing");
    lab.ip("vm2", &format!("addr del {}/128 dev eth0", six(1)));
    lab.close("b");
    lab.close("c");
    lab.plug(1, &[2]);
    lab.plug(2, &[4]);
    lab.ip("vm4", "-6 neigh flush dev eth0");
    wait("the filters are back", || lab.pings6(2, &six(4), &[]) && !lab.pings6(2, "fe80::6f:78ff:fe00:7%eth0", &[]));

    // Machine 1 goes from node a to node b while it talks to machine 4.
    let until = lab.dir.join("until");
    let to = format!("[{}]:5432", six(4));
    let mut talk = lab.speaker("vm1", "talk", &[("ADDR", &to), ("UNTIL", until.to_str().unwrap())]);
    std::thread::sleep(Duration::from_secs(1));
    lab.agree(&[0, 1, 2], Some((1, 1)));
    let b = lab.plug(1, &[2, 1]);
    lab.halt(1);
    lab.place[1] = 1;
    lab.boot(1, &b[1]);
    let gap = wait("machine 4 reaches it at its new node", || lab.pings6(4, &six(1), &[]));
    assert!(gap < Duration::from_secs(4), "{gap:?}");
    // It asks once, and its new node already knows it.
    let renews = |lab: &Lab, when: &str| {
        let l = lab.lease6(1);
        assert!(l.contains(&format!("renewed {} from fe80::6f:78ff:fe00:7", six(1))), "{when}: {l}{}", lab.autopsy(Path::new("")));
    };
    renews(&lab, "just arrived");
    lab.agree(&[0, 1, 2], None);
    lab.plug(0, &[3]);
    std::thread::sleep(Duration::from_secs(1));
    assert!(talk.0.try_wait().unwrap().is_none(), "its connection was cut: {}", lab.autopsy(&talk.1));
    std::fs::write(&until, "").unwrap();
    lab.ended("its connection was cut", talk);
    renews(&lab, "settled");

    // A client of others, that knows nothing of this.
    assert!(Path::new(NETWORKD).exists(), "install systemd-networkd");
    lab.ip("vm3", "-6 addr flush dev eth0 scope global");
    let dir = lab.dir.join("networkd");
    std::fs::create_dir_all(dir.join("etc")).unwrap();
    std::fs::create_dir_all(dir.join("netif")).unwrap();
    std::fs::write(dir.join("etc/10-eth0.network"), "[Match]\nName=eth0\n[Network]\nIPv6AcceptRA=yes\nLinkLocalAddressing=ipv6\nKeepConfiguration=yes\n").unwrap();
    let dir = dir.display();
    let script = format!(
        "mkdir -p /run/systemd/netif /run/systemd/network; mount --bind {dir}/netif /run/systemd/netif; chown systemd-network: {dir}/netif; \
         mount --bind {dir}/etc /run/systemd/network; mount -t tmpfs none /run/dbus; \
         i=/run/systemd/resolve.hook; if [ -d $i ]; then mount -t tmpfs none $i; chown systemd-network: $i; fi; \
         mount -t tmpfs none /run/udev; mkdir /run/udev/data; for i in /sys/class/net/*/ifindex; do echo I:1 > /run/udev/data/n$(cat $i); done; \
         mount -t tmpfs none /etc/systemd/network; mount -o remount,ro /sys; exec {NETWORKD}"
    );
    let client = Command::new("ip").args(["netns", "exec", &lab.ns("vm3"), "sh", "-ec", &script]).stdin(Stdio::null()).spawn().unwrap();
    lab.others.push(client);
    wait("systemd-networkd gets its address", || lab.ip("vm3", "-6 addr show dev eth0 scope global").contains(&six(3)));
    wait("and it works", || lab.pings6(4, &six(3), &[]));
}

/// The limit of a card goes with its machine to another node, and counts there from the beginning.
#[test]
#[ignore = "needs Linux, root, iproute2, nftables, ping and /dev/net/tun"]
fn a_limit_goes_with_the_machine() {
    let mut lab = Lab::new(&[0, 1, 2]);
    lab.agree(&[0, 1, 2], None);
    lab.limit = Some(20);
    let taps = [lab.plug(0, &[1]), lab.plug(1, &[2]), lab.plug(2, &[3])];
    for vm in 1..=3 {
        lab.boot(vm, &taps[vm - 1][0]);
    }
    for vm in [1, 3] {
        let c = lab.helper(&format!("vm{vm}"), "swallow", &[("ADDR", &format!("10.9.0.{vm}:5432"))]).spawn().unwrap();
        lab.others.push(c);
    }
    wait("a machine reaches another", || lab.pings(1, 3, &[]));
    let speed = |lab: &Lab, from: usize, to: usize| {
        let mut last = 0.0;
        wait("it sends", || {
            let o = lab.helper(&format!("vm{from}"), "speed", &[("ADDR", &format!("10.9.0.{to}:5432"))]).stdout(Stdio::piped()).output().unwrap();
            let text = String::from_utf8_lossy(&o.stdout).into_owned();
            text.split("speed ").nth(1).is_some_and(|s| { last = s.split_whitespace().next().unwrap().parse().unwrap(); true })
        });
        println!("{from} to {to}: {last} Mbit per second");
        last
    };
    let limited = |lab: &Lab| for (from, to) in [(1, 3), (3, 1)] {
        let s = speed(lab, from, to);
        assert!((12.0..24.0).contains(&s), "{from} to {to} at {s}");
    };
    limited(&lab);
    assert!(speed(&lab, 2, 3) > 40.0, "the others have none");

    lab.agree(&[0, 1, 2], Some((1, 1)));
    let b = lab.plug(1, &[2, 1]);
    lab.halt(1);
    lab.place[1] = 1;
    lab.boot(1, &b[1]);
    wait("it is reached at its new node", || lab.pings(3, 1, &[]));
    lab.agree(&[0, 1, 2], None);
    lab.plug(0, &[]);
    limited(&lab);
    let left = lab.inside("a", &["nft", "list", "ruleset"]);
    assert!(!String::from_utf8_lossy(&left.stdout).contains("over the limit of its card"));
}
