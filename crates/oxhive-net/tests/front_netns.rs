//! Services of several machines with the real kernel and the real programs: the node, its machines
//! and whoever is outside are network namespaces. Linux and root only:
//!
//!   cargo build -p oxhive-front
//!   CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER="sudo -n" \
//!     cargo test -p oxhive-net --test front_netns -- --ignored --test-threads=1
//!
//! Everything happens inside `oxhfront-…` namespaces, deleted at the end, also on failure.
#![cfg(target_os = "linux")]

#[path = "common/front_lab.rs"]
mod lab;

use lab::*;
use serde_json::json;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};

#[test]
#[ignore = "needs Linux, root, iproute2, nftables, setpriv and oxhive-front already built"]
fn a_service_is_shared_and_nothing_else_is_open() {
    let mut lab = Lab::new();
    lab.serve();
    lab.machines();
    lab.share();
    lab.change(|i| {
        i["groups"] = json!([{ "name": "webs", "vms": ["vm-1", "vm-2"] }, { "name": "far", "vms": ["vm-5"] }, { "name": "friends", "vms": ["vm-3"] }]);
        i["networks"][0]["fronts"] = json!([
            { "name": "web", "address": WEB, "port": 80, "to_port": 8080, "to": "webs" },
            { "name": "inner", "address": "10.20.0.51", "port": 81, "to_port": 8080, "to": "webs", "from": "friends" },
            { "name": "dead", "address": "10.20.0.52", "port": 82, "to_port": 9999, "to": "webs" }
        ]);
        i["networks"][1]["fronts"] = json!([{ "name": "web", "address": FAR, "port": 80, "to_port": 8080, "to": "far" }]);
    });
    let web = format!("{WEB}:80");
    wait("all are tested", || [(0, "vm-1"), (0, "vm-2"), (1, "vm-1"), (3, "vm-5")].iter().all(|(f, vm)| lab.good(*f, vm) == Some(true)));
    let s = lab.fronts();
    assert!(s["problem"].is_null() && s["fronts"][0]["problem"].is_null(), "{s}");

    // Half to each one, that sees the address of the service.
    let mut open: Vec<_> = (0..6).map(|_| lab.call_to("vm3", &web).expect("the service does not answer")).collect();
    let mut who: Vec<_> = open.iter().map(|(_, w)| w.as_str()).collect();
    who.sort();
    assert_eq!(who, [format!("vm1 {WEB}"), format!("vm1 {WEB}"), format!("vm1 {WEB}"), format!("vm2 {WEB}"), format!("vm2 {WEB}"), format!("vm2 {WEB}")]);
    assert_eq!(lab.fronts()["fronts"][0]["open"], 6);
    // Also a machine that gives it.
    assert!(lab.who("vm1", &web).is_some());
    let mut large = lab.call_to("vm3", &web).unwrap().0;
    let big = vec![7u8; 5_000_000];
    let (mut w, sent, mut back) = (large.try_clone().unwrap(), big.clone(), vec![0; big.len()]);
    let t = std::thread::spawn(move || w.write_all(&sent).unwrap());
    large.read_exact(&mut back).unwrap();
    t.join().unwrap();
    assert!(back == big);
    drop(large);

    // Nothing else of the node, and nothing else of the machines.
    assert_eq!(lab.who("vm3", &format!("{WEB}:22")), None, "the node is open at the address of the service");
    assert_eq!(lab.who("vm3", &format!("{WEB}:81")), None, "a service at the address of another");
    assert_eq!(lab.who("vm3", "10.20.0.2:8080"), None, "straight to a machine");
    assert!(lab.who("vm3", "10.20.0.51:81").is_some());
    assert_eq!(lab.who("vm4", "10.20.0.51:81"), None, "somebody that is not of the group");
    lab.ip("vm3", "route add 192.0.2.0/24 via 10.20.0.50");
    assert_eq!(lab.who("vm3", "192.0.2.1:22"), None, "the node is a router for the machines");
    lab.ip("outside", &format!("route add {WEB}/32 via 192.0.2.1"));
    assert_eq!(lab.who("outside", &web), None, "from outside of its network");

    // From the physical network.
    assert_eq!(lab.who("outside", &format!("{FAR}:80")), Some(format!("vm5 {FAR}")));
    assert_eq!(lab.who("outside", &format!("{FAR}:22")), None);

    // Whoever says to be it, inside and outside, is not believed.
    let mac = |net: &str| sh(&format!("ip netns exec {}node cat /sys/class/net/oxg-{net}/address", lab.prefix)).trim().to_string();
    lab.ip("vm4", &format!("addr add {WEB}/24 dev eth0"));
    lab.ip("outside", &format!("addr add {FAR}/24 dev tagged"));
    for _ in 0..5 {
        assert_eq!(lab.asked("vm3", "eth0", WEB), mac("lan"));
        assert_eq!(lab.asked("vm5", "eth0", FAR), mac("out"));
    }
    lab.ip("vm4", &format!("addr del {WEB}/24 dev eth0"));
    lab.ip("outside", &format!("addr del {FAR}/24 dev tagged"));

    // One that is turned off without saying so gets no more, and what is open with the other goes on.
    lab.ip("vm1", "link set eth0 down");
    let start = Instant::now();
    let mut slow = Duration::ZERO;
    wait("a machine is out", || {
        let t = Instant::now();
        assert!(lab.inside("vm3", { let w: SocketAddr = web.parse().unwrap(); move || TcpStream::connect_timeout(&w, Duration::from_secs(1)).is_ok_and(|mut c| { c.set_read_timeout(Some(Duration::from_secs(10))).unwrap(); c.read_exact(&mut [0; 32]).is_ok() }) }), "somebody was not attended to");
        slow = slow.max(t.elapsed());
        lab.good(0, "vm-1") == Some(false)
    });
    println!("out after {:?}; the longest wait of whoever called meanwhile: {slow:?}", start.elapsed());
    for _ in 0..4 {
        assert_eq!(lab.who("vm3", &web), Some(format!("vm2 {WEB}")));
    }
    let kept = open.iter_mut().filter(|(_, w)| w.starts_with("vm2")).filter_map(|(c, _)| alive(c).then_some(())).count();
    assert_eq!(kept, 3, "what was open was cut");
    lab.ip("vm1", "link set eth0 up");
    wait("it is back", || lab.good(0, "vm-1") == Some(true));

    // Nobody listens at its port in the machines, and that is known at once.
    let began = Instant::now();
    assert!(lab.who("vm3", "10.20.0.52:82").is_none());
    println!("a service whose programs are stopped says so in {:?}", began.elapsed());
    assert!(began.elapsed() < Duration::from_millis(1500));

    // Without the module everything goes on, also what is new. And it is found again as it was.
    stop(&mut lab.module);
    assert!(alive(&mut open.iter_mut().find(|(_, w)| w.starts_with("vm2")).unwrap().0));
    assert!(lab.who("vm3", &web).is_some());
    lab.serve();
    assert!(alive(&mut open.iter_mut().find(|(_, w)| w.starts_with("vm2")).unwrap().0));
    // Without the one that shares there is no service, and it is said.
    stop(&mut lab.front);
    assert!(lab.refused("vm3", &web), "whoever calls waits for nothing");
    assert!(lab.fronts()["problem"].as_str().unwrap().contains("oxhive-front"));
    lab.share();
    wait("it is shared again", || lab.who("vm3", &web).is_some());

    // When there is none, nothing is left.
    lab.change(|i| i["networks"].as_array_mut().unwrap().iter_mut().for_each(|n| n["fronts"] = json!([])));
    let left = |what: &str| sh(&format!("ip netns exec {}node sh -c '{what}'", lab.prefix));
    wait("nothing is left", || !left("ip rule; ip addr; ip route show table all; nft list tables; ip link").contains("10.20.0.50") && !left("nft list tables").contains("oxhive_front") && !left("ip -N rule").contains("14794") && !left("ip link").contains("oxg-"));
    assert!(lab.who("vm3", &web).is_none());
}
