//! The real program with a switch, a filter and two machines made of network namespaces. Root only:
//!
//!   CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER="sudo -n" \
//!     cargo test -p oxhive-trace --test node -- --ignored --test-threads=1 outside
//!
//! With `OXTTEST_UNIT`, against the one that systemd starts: see packaging/trial/traffic.sh.
//! Everything is inside `oxttest-…` namespaces, deleted at the end, also on failure.
#![cfg(target_os = "linux")]

use oxhive_trace::client;
use oxhive_trace::proto::{Card, End, Fault, Pair, Reply, Service, Tried};
use rustix::process::{Pid, Signal, kill_process, kill_process_group};
use rustix::thread::{LinkNameSpaceType, move_into_link_name_space};
use std::fs::File;
use std::io::Write;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::UnixListener;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread::{sleep, spawn};
use std::time::{Duration, Instant};

const A: &str = "oxt0000000000aa";
const B: &str = "oxt0000000000bb";
/// It has the name of a card, and is not on a switch of ours.
const LOOSE: &str = "oxt0000000000cc";
const MAC_A: [u8; 6] = [2, 0, 0, 0, 0, 0xaa];
const MAC_B: [u8; 6] = [2, 0, 0, 0, 0, 0xbb];
const INSIDE: &str = "OXTTEST";
const UNIT: &str = "OXTTEST_UNIT";

fn sh(cmd: &str) -> String {
    let o = Command::new("sh").args(["-ec", cmd]).output().unwrap();
    assert!(o.status.success(), "{cmd}: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).into_owned()
}

struct Spaces(String);

impl Drop for Spaces {
    fn drop(&mut self) {
        for n in ["node", "a", "b"] {
            let _ = Command::new("ip").args(["netns", "delete", &format!("{}{n}", self.0)]).output();
        }
    }
}

#[test]
#[ignore = "needs root"]
fn outside() {
    let s = Spaces(format!("oxttest-{}-", std::env::var(UNIT).unwrap_or_else(|_| std::process::id().to_string())));
    let p = &s.0;
    sh(&format!("for n in node a b; do ip netns add {p}$n; ip -n {p}$n link set lo up; done"));
    // `ip netns exec` gives it the /sys of its own network.
    let ok = Command::new("ip").args(["netns", "exec", &format!("{p}node")]).arg(std::env::current_exe().unwrap()).args(["--ignored", "--exact", "--nocapture", "inside"]).env(INSIDE, p).status().unwrap();
    assert!(ok.success());
}

/// Does something as one of the machines.
fn as_machine<T: Send + 'static>(name: &str, f: impl FnOnce() -> T + Send + 'static) -> std::thread::JoinHandle<T> {
    let space = File::open(format!("/run/netns/{}{name}", std::env::var(INSIDE).unwrap())).unwrap();
    spawn(move || {
        move_into_link_name_space(space.as_fd(), Some(LinkNameSpaceType::Network)).unwrap();
        f()
    })
}

struct Helper(Child, PathBuf);

impl Helper {
    fn start(name: &str, user: &str) -> Self {
        let socket = std::env::temp_dir().join(format!("oxttest-{}-{name}.sock", std::process::id()));
        let _ = std::fs::remove_file(&socket);
        let l: OwnedFd = UnixListener::bind(&socket).unwrap().into();
        Self(Command::new(env!("CARGO_BIN_EXE_oxhive-trace")).args(["serve", "--user", user]).stdin(Stdio::from(l)).process_group(0).spawn().unwrap(), socket)
    }

    fn pid(&self) -> Pid {
        Pid::from_child(&self.0)
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        let _ = kill_process_group(self.pid(), Signal::KILL);
        let _ = self.0.wait();
        let _ = std::fs::remove_file(&self.1);
    }
}

fn card(n: &str) -> Card {
    n.to_string().try_into().unwrap()
}

fn pair(to: [u8; 4], port: u16) -> Pair {
    Pair { from_card: Some(card(A)), to_card: Some(card(B)), from: Some([10, 0, 0, 1].into()), to: Some(to.into()), service: Service::Tcp(port) }
}

/// Asks, and the person repeats the connection meanwhile.
fn trying(socket: &Path, to: [u8; 4], port: u16) -> Tried {
    let caller = as_machine("a", move || {
        for _ in 0..3 {
            sleep(Duration::from_millis(700));
            let _ = TcpStream::connect_timeout(&SocketAddr::from((to, port)), Duration::from_millis(900));
        }
    });
    let t = client::try_it(socket, pair(to, port), 8).unwrap();
    caller.join().unwrap();
    t
}

fn ping(to: [u8; 4]) {
    use rustix::net::{AddressFamily, SendFlags, SocketType, ipproto, sendto, socket};
    let s = socket(AddressFamily::INET, SocketType::RAW, Some(ipproto::ICMP)).unwrap();
    // Its checksum is of these eight bytes.
    sendto(&s, &[8, 0, 0xf7, 0xfd, 0, 1, 0, 1], SendFlags::empty(), &SocketAddr::from((to, 0))).unwrap();
}

fn marks() -> usize {
    sh("nft list tables").matches("oxhive_try_").count()
}

fn until(what: &str, f: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(5);
    while !f() {
        assert!(Instant::now() < end, "{what}");
        sleep(Duration::from_millis(50));
    }
}

/// How fast one sends to the other, in MiB each second.
fn speed() -> u128 {
    let began = Instant::now();
    as_machine("a", || {
        let mut s = TcpStream::connect("10.0.0.2:90").unwrap();
        let some = vec![7; 1 << 20];
        (0..2048).for_each(|_| s.write_all(&some).unwrap());
    })
    .join()
    .unwrap();
    2048 * 1000 / began.elapsed().as_millis()
}

#[test]
#[ignore = "only by the other one"]
fn inside() {
    let Ok(p) = std::env::var(INSIDE) else { return };
    sh(&format!(
        "ip link add oxb-lan type bridge; ip link set oxb-lan up
        ip link add {A} type veth peer name eth0 address 02:00:00:00:00:aa netns {p}a; ip link add {B} type veth peer name eth0 address 02:00:00:00:00:bb netns {p}b
        ip link add {LOOSE} type veth peer name loose; ip link set {LOOSE} up
        for t in {A} {B}; do ip link set $t master oxb-lan up; done
        ip -n {p}a addr add 10.0.0.1/24 dev eth0; ip -n {p}b addr add 10.0.0.2/24 dev eth0
        ip -n {p}a link set eth0 up; ip -n {p}b link set eth0 up
        nft 'table bridge oxhive_net {{ chain in_b {{ tcp dport 81 counter drop comment \"no rule allows it\"; }}; chain forward {{ type filter hook forward priority 0; policy accept; oifname \"{B}\" jump in_b; }}; }}'"
    ));
    as_machine("b", || {
        for port in [80u16, 81, 90] {
            let l = TcpListener::bind(("0.0.0.0", port)).unwrap();
            spawn(move || {
                for mut s in l.incoming().flatten() {
                    spawn(move || std::io::copy(&mut s, &mut std::io::sink()));
                }
            });
        }
    })
    .join()
    .unwrap();
    let unit = std::env::var(UNIT).ok();
    let h = unit.is_none().then(|| Helper::start("one", "root"));
    let at = match &h {
        Some(h) => h.1.clone(),
        None => format!("/run/{}/vm.sock", unit.as_ref().unwrap()).into(),
    };

    let t = trying(&at, [10, 0, 0, 2], 80);
    assert_eq!((t.left, &t.dropped, t.arrived, t.has_address, t.reply), (Some(true), &None, Some(true), Some(true), Some(Reply::Yes)), "{t:?}");
    let t = trying(&at, [10, 0, 0, 2], 82);
    assert_eq!((t.arrived, t.reply), (Some(true), Some(Reply::Refused)), "{t:?}");
    let t = trying(&at, [10, 0, 0, 9], 80);
    assert_eq!((t.left, t.arrived, t.has_address, t.reply), (Some(false), Some(false), Some(false), None), "{t:?}");

    // The same without connections: one that takes it, one that nobody listens to, and a ping.
    as_machine("b", || {
        let u = std::net::UdpSocket::bind("0.0.0.0:53").unwrap();
        spawn(move || while let Ok((n, from)) = u.recv_from(&mut [0; 64]) { let _ = u.send_to(&[1][..n.min(1)], from); });
    })
    .join()
    .unwrap();
    for (service, reply) in [(Service::Udp(53), Reply::Yes), (Service::Udp(54), Reply::Refused), (Service::Icmp, Reply::Yes)] {
        let caller = as_machine("a", move || {
            for _ in 0..3 {
                sleep(Duration::from_millis(700));
                match service {
                    Service::Udp(p) => drop(std::net::UdpSocket::bind("10.0.0.1:0").unwrap().send_to(b"x", ("10.0.0.2", p))),
                    _ => ping([10, 0, 0, 2]),
                }
            }
        });
        let t = client::try_it(&at, Pair { service, ..pair([10, 0, 0, 2], 0) }, 8).unwrap();
        caller.join().unwrap();
        assert_eq!((t.left, &t.dropped, t.arrived, t.has_address, t.reply), (Some(true), &None, Some(true), Some(true), Some(reply)), "{service:?}: {t:?}");
    }

    // Two people at once do not cut each other.
    let other = at.clone();
    let second = spawn(move || trying(&other, [10, 0, 0, 2], 80));
    let t = trying(&at, [10, 0, 0, 2], 81);
    let d = t.dropped.as_ref().expect("it says which rule");
    assert_eq!((d.table.as_str(), d.chain.as_str(), d.note.as_str(), t.left, t.arrived), ("oxhive_net", "in_b", "no rule allows it", Some(true), Some(false)), "{t:?}");
    let t = second.join().unwrap();
    assert_eq!((t.dropped, t.reply), (None, Some(Reply::Yes)));
    until("nothing is left of the questions", || marks() == 0);

    // Headers only, and whole.
    for whole in [false, true] {
        let path = std::env::temp_dir().join(format!("oxttest-{}.pcap", std::process::id()));
        let f = File::options().read(true).write(true).create(true).truncate(true).open(&path).unwrap();
        let doing = client::capture(&at, card(A), MAC_A, 60, 1, whole, &f).unwrap();
        let stop = doing.stopper().unwrap();
        let end = spawn(move || client::captured(doing));
        sleep(Duration::from_millis(700));
        as_machine("a", || TcpStream::connect("10.0.0.2:80").unwrap().write_all(b"the password").unwrap()).join().unwrap();
        sleep(Duration::from_millis(700));
        stop.stop();
        let c = end.join().unwrap().unwrap();
        let text = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!((c.end, c.bytes, text.windows(12).any(|w| w == b"the password")), (End::Asked, text.len() as u64, whole));
        assert!(c.packets >= 4, "{c:?}");
    }
    // What the switch sends to every card because it does not know whose it is, is of others.
    let path = std::env::temp_dir().join(format!("oxttest-{}.pcap", std::process::id()));
    let f = File::create(&path).unwrap();
    let doing = client::capture(&at, card(B), MAC_B, 3, 1, true, &f).unwrap();
    sleep(Duration::from_millis(500));
    sh(&format!("ip -n {p}a neigh replace 10.0.0.7 lladdr 02:00:00:00:00:77 dev eth0"));
    as_machine("a", || std::net::UdpSocket::bind("10.0.0.1:0").unwrap().send_to(b"for another one", "10.0.0.7:9").unwrap()).join().unwrap();
    client::captured(doing).unwrap();
    assert!(!std::fs::read(&path).unwrap().windows(15).any(|w| w == b"for another one"));
    // It never passes its size, however much goes by.
    let f = File::create(&path).unwrap();
    let doing = client::capture(&at, card(B), MAC_B, 60, 1, true, &f).unwrap();
    sleep(Duration::from_millis(500));
    speed();
    let c = client::captured(doing).unwrap();
    assert!(c.end == End::Size && c.bytes <= 1 << 20 && c.bytes == std::fs::metadata(&path).unwrap().len(), "{c:?}");
    std::fs::remove_file(&path).unwrap();

    // Only cards on a switch of ours, and only for its user.
    let refused = |r: Result<_, _>| assert!(matches!(r, Err(Fault::Refused(_))), "{r:?}");
    refused(client::try_it(&at, Pair { from_card: None, to_card: Some(card(LOOSE)), ..pair([10, 0, 0, 2], 80) }, 1));
    refused(client::try_it(&at, Pair { from_card: None, to_card: None, ..pair([10, 0, 0, 2], 80) }, 1));
    refused(client::capture(&at, card(LOOSE), MAC_A, 1, 1, false, &File::open("/dev/null").unwrap()).and_then(client::captured).map(|_| Tried::default()));
    refused(client::capture(&at, card(A), MAC_A, 4000, 1, false, &File::open("/dev/null").unwrap()).and_then(client::captured).map(|_| Tried::default()));
    let strange = Helper::start("two", "nobody");
    assert!(matches!(client::try_it(&strange.1, pair([10, 0, 0, 2], 80), 1), Err(Fault::Absent(_))));

    // How much it slows the others while somebody looks at the same port.
    let free = speed();
    for whole in [false, true] {
        let f = File::create(&path).unwrap();
        let doing = client::capture(&at, card(B), MAC_B, 60, 100, whole, &f).unwrap();
        let stop = doing.stopper().unwrap();
        let end = spawn(move || client::captured(doing));
        sleep(Duration::from_millis(500));
        let slow = speed();
        stop.stop();
        println!("{free} MiB/s, and {slow} while it is captured, whole: {whole}, {:?}", end.join().unwrap().unwrap());
        std::fs::remove_file(&path).unwrap();
    }
    let (one, two) = (at.clone(), at.clone());
    let looking = [spawn(move || client::try_it(&one, Pair { from: Some([10, 0, 0, 7].into()), ..pair([10, 0, 0, 2], 90) }, 8)), spawn(move || client::try_it(&two, pair([10, 0, 0, 2], 91), 8))];
    until("both are looking", || marks() == 2);
    println!("{free} MiB/s, and {} while two people look", speed());

    // Killed in the middle, it leaves no rule.
    match &h {
        Some(h) => kill_process(h.pid(), Signal::KILL).unwrap(),
        None => drop(sh(&format!("systemctl kill --kill-whom=main -s KILL {}.service", unit.unwrap()))),
    }
    until("the kernel deletes what it made", || marks() == 0);
    for l in looking {
        assert!(matches!(l.join().unwrap(), Err(Fault::Absent(_))));
    }
    assert!(sh("nft list tables").contains("oxhive_net"));
}
