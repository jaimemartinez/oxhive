//! The network of the containers. Behind NAT each one has a card of its own with nobody else on it:
//! it reaches the outside, and neither the node nor another container. On a network of `oxhive-net`,
//! that module makes the card and filters it, and here it is only handed over.
//!
//! All of it is of the kernel, so traffic goes on whatever happens to this process.

use crate::config::Config;
use crate::connections;
use crate::proto::{BoxNetwork, Connections, Port, Protocol, Result, Wire, busy, failed, refused};
use crate::run::{SHORT, output, tool};
use crate::tables::{self, Heard, INET, Notices};
use rustix::io::Errno;
use rustix::process::{Pid, PidfdFlags, pidfd_open};
use rustix::thread::{ThreadNameSpaceType, move_into_thread_name_spaces};
use std::collections::BTreeMap;
use std::fmt::Write;
use std::net::{Ipv4Addr, SocketAddrV4, TcpListener, UdpSocket};
use std::os::fd::{AsFd, BorrowedFd};
use std::path::Path;
use std::time::{Duration, Instant};

/// Ports published by each container that runs behind NAT.
pub type Published = BTreeMap<u32, Vec<Port>>;

fn table(c: &Config) -> String {
    format!("oxhive_box_{}", c.prefix)
}

/// The whole filter, to be loaded in one step. `closed` is whether this node did not forward anything
/// before the containers: then it still does not, except for them.
pub fn rules(c: &Config, all: &Published, closed: bool) -> String {
    let (t, cards) = (table(c), format!("\"{}-*\"", c.prefix));
    let mut o = format!("table inet {t}\ndelete table inet {t}\ntable inet {t} {{\n");
    let (mut local, mut outside) = (String::new(), String::new());
    for (id, ports) in all {
        let to = c.addresses(*id).1;
        for p in ports {
            let (n, host, guest) = (p.protocol.name(), p.host, p.guest);
            let _ = writeln!(local, "    ip daddr 127.0.0.1 {n} dport {host} dnat ip to {to}:{guest}");
            if p.open {
                let _ = writeln!(outside, "    {n} dport {host} dnat ip to {to}:{guest}");
            }
        }
    }
    // The first two are before anything knows of connections. No packet of a container may name the
    // node's own addresses of loopback, nor use an address that is not its own.
    let _ = write!(
        o,
        "  chain first {{\n    type filter hook prerouting priority raw; policy accept;\n    iifname {cards} ip daddr 127.0.0.0/8 drop\n    iifname {cards} fib saddr . iif oif missing drop\n    iifname {cards} meta nfproto ipv6 drop\n  }}\n\
         \x20 chain arrive {{\n    type nat hook prerouting priority dstnat; policy accept;\n    iifname {cards} return\n    fib daddr type != local return\n{outside}  }}\n\
         \x20 chain depart {{\n    type nat hook output priority -100; policy accept;\n    ip daddr != 127.0.0.0/8 fib daddr type != local return\n{local}{outside}  }}\n\
         \x20 chain leave {{\n    type nat hook postrouting priority srcnat; policy accept;\n    oifname {cards} ip saddr 127.0.0.0/8 masquerade\n    ip saddr {net}/16 oifname != {cards} masquerade\n  }}\n\
         \x20 chain into {{\n    type filter hook input priority filter; policy accept;\n    iifname {cards} ct state established,related accept\n    iifname {cards} drop\n  }}\n\
         \x20 chain through {{\n    type filter hook forward priority filter; policy accept;\n    iifname {cards} oifname {cards} drop\n    oifname {cards} ct state established,related accept\n    oifname {cards} ct status dnat accept\n    oifname {cards} drop\n    iifname {cards} accept\n{rest}  }}\n}}\n",
        net = c.net,
        rest = if closed { "    drop\n" } else { "" },
    );
    o
}

pub fn apply(c: &Config, all: &Published) -> Result<()> {
    // It is written down the first time, because afterwards it always says yes.
    let mark = c.run.join("was-closed");
    if !mark.exists() {
        let forward = "/proc/sys/net/ipv4/ip_forward";
        let closed = std::fs::read_to_string(forward)?.trim() == "0";
        std::fs::write(&mark, if closed { "yes" } else { "no" })?;
    }
    let closed = std::fs::read_to_string(&mark)?.trim() == "yes";
    let d = output(c, "nft", &["-f", "-"], &rules(c, all, closed), SHORT)?;
    if d.code != Some(0) {
        return Err(failed(format!("the filter of the containers could not be loaded: {}", d.err.trim().chars().take(400).collect::<String>())));
    }
    // Only now, so that there is no instant without the filter.
    let forward = "/proc/sys/net/ipv4/ip_forward";
    if std::fs::read_to_string(forward)?.trim() == "0" {
        std::fs::write(forward, "1")?;
    }
    Ok(())
}

/// The limits of the connections, and when each card last reached its own.
#[derive(Default)]
pub struct Crowds {
    seen: BTreeMap<String, (u64, Option<Instant>)>,
    said: String,
}

impl Crowds {
    pub fn settle(&mut self, c: &Config, cards: BTreeMap<String, Option<u32>>) -> BTreeMap<String, Connections> {
        // Nothing of ours was ever loaded.
        if cards.is_empty() && self.seen.is_empty() && !c.run.join("was-closed").exists() {
            return BTreeMap::new();
        }
        let usual = connections::usual(connections::room());
        let want: BTreeMap<_, _> = cards.into_iter().map(|(n, l)| (n, l.unwrap_or(usual))).collect();
        self.seen.retain(|n, _| want.contains_key(n));
        let nft = |args: &[&str], input: &str| match output(c, "nft", args, input, SHORT) {
            Ok(d) if d.code == Some(0) => Ok(d.out),
            Ok(d) => Err(d.err.trim().chars().take(400).collect()),
            Err(e) => Err(e.message),
        };
        // Whatever comes from them or goes to them crosses the node, and the rest of the table lets nothing else in.
        let have = match connections::settle(nft, "inet", &counting(c), &want, &["forward"]) {
            Ok(h) => h,
            Err(e) => {
                if e != self.said {
                    eprintln!("The connections of the containers have no limit: {e}");
                    self.said = e;
                }
                return BTreeMap::new();
            }
        };
        self.said.clear();
        want.into_iter().map(|(n, limit)| {
            let refused = have.refused(&n);
            let had = self.seen.entry(n.clone()).or_insert((refused, None));
            if refused > had.0 {
                had.1 = Some(Instant::now());
            }
            had.0 = refused;
            (n, Connections { limit, refused, ago: had.1.map(|t| t.elapsed().as_secs()) })
        }).collect()
    }
}

/// Apart, because the other one is written anew each time a container starts or ends.
fn counting(c: &Config) -> String {
    format!("{}_count", table(c))
}

/// Takes everything away, for the tests and for whoever uninstalls it.
pub fn clear(c: &Config) {
    let closed = std::fs::read_to_string(c.run.join("was-closed")).is_ok_and(|t| t.trim() == "yes");
    // First, or whoever looks after the table would put it back.
    let _ = std::fs::remove_file(c.run.join("was-closed"));
    let _ = tool(c, "nft", &["delete", "table", "inet", &table(c)], SHORT);
    let _ = tool(c, "nft", &["delete", "table", "inet", &counting(c)], SHORT);
    if closed {
        let _ = std::fs::write("/proc/sys/net/ipv4/ip_forward", "0");
    }
}

/// Calls `put` as soon as another program deletes the table, as restarting the service `nftables` does.
pub fn guard(c: &Config, put: impl Fn() -> Result<()>) {
    let (name, wait) = (table(c), Duration::from_secs(5));
    let mut said = String::new();
    loop {
        let mut notices = match Notices::open(wait) {
            Ok(n) => n,
            Err(e) => {
                eprintln!("The kernel does not tell when the filter of the containers is deleted: {e}");
                return;
            }
        };
        let mut look = true;
        loop {
            match notices.next() {
                Ok(Heard::Nothing) => {}
                Ok(Heard::Lost) => look = true,
                Ok(Heard::Less(t)) => look |= t.contains(&name),
                Err(_) => break,
            }
            if !std::mem::take(&mut look) || !c.run.join("was-closed").exists() || !matches!(tables::there(INET, &name), Ok(None)) {
                continue;
            }
            let now = match put() {
                Ok(()) => "Another program deleted the filter of the containers. It is there again".to_string(),
                Err(e) => {
                    look = true;
                    format!("The filter of the containers is not there: {}", e.message)
                }
            };
            if now != said {
                eprintln!("{now}");
                said = now;
            }
        }
        std::thread::sleep(wait);
    }
}

/// A program of the node that already has the port would stop receiving without knowing why.
pub fn check_free(ports: &[Port]) -> Result<()> {
    for p in ports {
        let at = SocketAddrV4::new(if p.open { Ipv4Addr::UNSPECIFIED } else { Ipv4Addr::LOCALHOST }, p.host);
        let taken = match p.protocol {
            Protocol::Tcp => TcpListener::bind(at).err(),
            Protocol::Udp => UdpSocket::bind(at).err(),
        };
        if let Some(e) = taken {
            return Err(busy(format!("Port {} of the node cannot be published: {}", p.host, if e.kind() == std::io::ErrorKind::AddrInUse { "another program uses it".into() } else { e.to_string() })));
        }
    }
    Ok(())
}

fn inside(c: &Config, pid: u32, lines: &str) -> Result<()> {
    let d = output(c, "nsenter", &["-t", &pid.to_string(), "-n", "ip", "-batch", "-"], lines, SHORT)?;
    if d.code == Some(0) { Ok(()) } else { Err(failed(format!("the network of the container could not be prepared: {}", d.err.trim().chars().take(400).collect::<String>()))) }
}

/// Gives the cards to a container that is made and has not started yet. Without `wires`, only that of NAT.
pub fn attach(c: &Config, id: u32, pid: u32, networks: &[BoxNetwork], wires: Option<&[Wire]>) -> Result<()> {
    let run = |lines: &str| {
        let d = output(c, "ip", &["-batch", "-"], lines, SHORT)?;
        if d.code == Some(0) { Ok(()) } else { Err(failed(format!("the network of the container could not be prepared: {}", d.err.trim().chars().take(400).collect::<String>()))) }
    };
    let (mut lines, mut late, mut routed, mut cards) = (String::from("link set lo up\n"), String::new(), false, vec![]);
    for (n, net) in networks.iter().enumerate() {
        match net {
            BoxNetwork::Nat { .. } => {
                let (name, (node, own)) = (c.name(id), c.addresses(id));
                let _ = tool(c, "ip", &["link", "del", &name], SHORT);
                run(&format!("link add {name} type veth peer name eth{n} netns {pid}\naddr add {node}/30 dev {name}\nlink set {name} up\n"))?;
                // For ports that are only of the node: what arrives by them comes from its own loopback.
                std::fs::write(format!("/proc/sys/net/ipv4/conf/{name}/route_localnet"), "1")?;
                let _ = std::fs::write(format!("/proc/sys/net/ipv6/conf/{name}/disable_ipv6"), "1");
                let _ = write!(lines, "addr add {own}/30 dev eth{n}\nlink set eth{n} up\n");
                if !routed {
                    routed = true;
                    let _ = writeln!(lines, "route add default via {node}");
                }
            }
            BoxNetwork::Named { network, .. } => {
                let Some(wires) = wires else { continue };
                let w = wires.iter().find(|w| w.network == *network).ok_or_else(|| refused(format!("There is no card for the network {network}")))?;
                run(&format!("link set {} netns {pid} name eth{n}\n", w.inner))?;
                let _ = write!(lines, "link set eth{n} address {} mtu {}\naddr add {}/{} dev eth{n}\nlink set eth{n} up\n", w.mac, w.mtu, w.address, w.prefix);
                cards.push((n, w.mac.clone()));
                if let Some(a) = w.address6 {
                    six(c, pid, n)?;
                    // The one of its cable comes from its MAC, and is the only one that the network lets through.
                    let _ = write!(late, "addr add {a}/64 dev eth{n} nodad\n{}", w.router6.map_or(String::new(), |r| format!("route add default via {r} dev eth{n} metric {}\n", 1024 + n)));
                }
                if let Some(g) = w.gateway.filter(|_| !routed) {
                    routed = true;
                    let _ = writeln!(lines, "route add default via {g}");
                }
            }
        }
    }
    inside(c, pid, &(lines + &late))?;
    announce(c, pid, &cards);
    Ok(())
}

/// Tells the others of its networks which card has its addresses now. Whoever talked to another container with the same address,
/// as with one that was restored, would go on calling the card of that one for half a minute.
///
/// The kernel says it when a card is given its MAC, also the same one. More than once and a little later, because the bridge
/// takes up to a second to see that there is somebody at the other end of the cable, and any message can be lost.
fn announce(c: &Config, pid: u32, cards: &[(usize, String)]) {
    if cards.is_empty() {
        return;
    }
    // It is of that process and of no other one with its number: whatever ends meanwhile, nobody speaks from another place.
    let Some(Ok(process)) = Pid::from_raw(pid as i32).map(|p| pidfd_open(p, PidfdFlags::empty())) else { return };
    let (c, cards) = (c.clone(), cards.to_vec());
    std::thread::spawn(move || {
        for wait in [200, 1000, 2000] {
            // Outside: whoever waits inside keeps the cards of one that has ended, and its address with them, so it could not start again.
            std::thread::sleep(Duration::from_millis(wait));
            // Each time in a thread of its own, because it does not come back from there.
            let said = std::thread::scope(|s| s.spawn(|| say_where(&c, process.as_fd(), &cards)).join());
            match said {
                Ok(Ok(true)) => {}
                Ok(Ok(false)) | Err(_) => return,
                Ok(Err(e)) => eprintln!("A container could not say where it is to its networks: {e}"),
            }
        }
    });
}

/// From inside of the network of that process, where this thread stays. `false` if it has ended.
fn say_where(c: &Config, process: BorrowedFd<'_>, cards: &[(usize, String)]) -> Result<bool> {
    match move_into_thread_name_spaces(process, ThreadNameSpaceType::NETWORK) {
        Err(Errno::SRCH) => return Ok(false),
        done => done.map_err(std::io::Error::from)?,
    }
    let mut lines = String::new();
    for (n, mac) in cards {
        let _ = std::fs::write(format!("/proc/sys/net/ipv4/conf/eth{n}/arp_notify"), "1");
        let _ = std::fs::write(format!("/proc/sys/net/ipv6/conf/eth{n}/ndisc_notify"), "1");
        let _ = writeln!(lines, "link set eth{n} address {mac}");
    }
    output(c, "ip", &["-batch", "-"], &lines, SHORT)?;
    Ok(true)
}

/// IPv6 in one card, which is off in all of them. It has what it is given and does not listen to
/// whoever announces more.
fn six(c: &Config, pid: u32, n: usize) -> Result<()> {
    let set = format!("cd /proc/sys/net/ipv6/conf && echo 0 > eth{n}/accept_ra && echo 0 > eth{n}/autoconf && echo 0 > eth{n}/addr_gen_mode && echo 0 > eth{n}/disable_ipv6 && echo 0 > lo/disable_ipv6");
    let d = output(c, "nsenter", &["-t", &pid.to_string(), "-n", "sh", "-c", &set], "", SHORT)?;
    if d.code == Some(0) { Ok(()) } else { Err(failed(format!("the container could not be given IPv6: {}", d.err.trim().chars().take(400).collect::<String>()))) }
}

/// A name that goes to a line of `resolv.conf` as it is.
fn is_dns(n: &str) -> bool {
    !n.is_empty() && n.len() <= 253 && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
}

/// A name that goes to a line of `ip` as it is.
pub fn check_wires(wires: &[Wire]) -> Result<()> {
    let plain = |n: &str| n.starts_with("ox") && n.len() <= 15 && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    for w in wires {
        // Nothing else of the node can be named from outside: only a card that oxhive-net has made.
        let marked = std::fs::read_to_string(Path::new("/sys/class/net").join(&w.link).join("ifalias")).is_ok_and(|a| a.trim() == "oxhive-net");
        if !plain(&w.link) || !plain(&w.inner) || !marked || !crate::proto::is_mac(&w.mac) || !(1..=30).contains(&w.prefix) || !(576..=9216).contains(&w.mtu) || w.dns.len() > 3 || [&w.zone, &w.name].into_iter().flatten().any(|z| !is_dns(z)) {
            return Err(refused(format!("The card for the network {} is not valid", w.network)));
        }
        let peer = |n: &str, f: &str| std::fs::read_to_string(Path::new("/sys/class/net").join(n).join(f)).ok().map(|t| t.trim().to_string());
        if peer(&w.link, "iflink").is_none() || peer(&w.link, "iflink") != peer(&w.inner, "ifindex") {
            return Err(refused(format!("The card for the network {} is not there", w.network)));
        }
    }
    Ok(())
}

/// Name servers for a container: those of its networks, or those that the node uses itself.
pub fn resolvers(wires: &[Wire], nat: bool) -> Vec<Ipv4Addr> {
    let mut out: Vec<Ipv4Addr> = wires.iter().flat_map(|w| w.dns.clone()).collect();
    if nat {
        // The second one is what is really behind the first where systemd answers for all.
        for f in ["/etc/resolv.conf", "/run/systemd/resolve/resolv.conf"] {
            let text = std::fs::read_to_string(f).unwrap_or_default();
            out.extend(text.lines().filter_map(|l| l.strip_prefix("nameserver")?.trim().parse::<Ipv4Addr>().ok()).filter(|a| !a.is_loopback()));
            if !out.is_empty() {
                break;
            }
        }
    }
    let mut seen = std::collections::HashSet::new();
    out.retain(|a| seen.insert(*a));
    out.truncate(3);
    out
}

/// Received and sent by the container, over all its cards.
pub fn traffic(pid: u32) -> (u64, u64) {
    let text = std::fs::read_to_string(format!("/proc/{pid}/net/dev")).unwrap_or_default();
    text.lines().filter_map(|l| l.split_once(':')).filter(|(n, _)| n.trim() != "lo").fold((0, 0), |t, (_, r)| {
        let f: Vec<u64> = r.split_whitespace().map(|v| v.parse().unwrap_or(0)).collect();
        (t.0 + f.first().unwrap_or(&0), t.1 + f.get(8).unwrap_or(&0))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::FIRST_ID;

    #[test]
    fn a_port_is_only_open_if_it_was_asked_for() {
        let c = Config::new("/d".into(), "/r".into(), 1, "/x".into());
        let port = |host, open| Port { host, guest: 80, protocol: Protocol::Tcp, open };
        let r = rules(&c, &[(FIRST_ID, vec![port(8081, false), port(8082, true)])].into(), true);
        let arrive = r.split("chain arrive").nth(1).unwrap().split('}').next().unwrap();
        assert!(arrive.contains("dport 8082") && !arrive.contains("8081"));
        assert!(r.contains("ip daddr 127.0.0.1 tcp dport 8081 dnat ip to 10.213.0.2:80"));
        assert!(r.contains("iifname \"oxc-*\" drop"));
        // A node that did not forward still does not, for anybody else.
        assert!(r.trim_end().ends_with("drop\n  }\n}") && !rules(&c, &Published::new(), false).trim_end().ends_with("drop\n  }\n}"));
    }
}
