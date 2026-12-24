//! The cards of the node: what they say of themselves, and which program keeps each one.

use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Facts {
    pub mac: Option<String>,
    pub driver: Option<String>,
    /// Megabits per second. Nothing without a link, or if the card does not say.
    pub speed: Option<u32>,
    pub full_duplex: Option<bool>,
    pub received: u64,
    pub sent: u64,
    /// Since the card was found, in both directions.
    pub errors: u64,
    /// Lately, for as long as it has been watched and at most an hour.
    pub recent: Option<Recent>,
    /// Of a card in a group.
    pub member: Option<Member>,
    /// Of a group.
    pub group: Option<Group>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Recent {
    pub seconds: u64,
    pub errors: u64,
    pub link_losses: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Member {
    /// It carries traffic now, instead of waiting.
    pub working: bool,
    pub link: bool,
    /// Those with the same number agreed with the switch on working together.
    pub aggregator: Option<u32>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Group {
    /// With LACP: whether the switch answers, and how many cards work with it.
    pub partner: Option<bool>,
    pub aggregator: Option<u32>,
}

/// What `/sys/class/net` says of each one.
pub fn read(sys: &Path, names: &BTreeSet<String>) -> BTreeMap<String, Facts> {
    let one = |name: &String| {
        let dir = sys.join(name);
        let text = |f: &str| std::fs::read_to_string(dir.join(f)).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        let number = |f: &str| text(f).and_then(|s| s.parse::<u64>().ok());
        let count = |f: &str| number(&format!("statistics/{f}")).unwrap_or(0);
        if !dir.exists() {
            return None;
        }
        let errors = count("rx_errors") + count("tx_errors");
        // By its own address: in a group, all of them use that of one.
        let mac = text("bonding_slave/perm_hwaddr").or_else(|| text("address"));
        Some(Facts {
            mac,
            driver: std::fs::read_link(dir.join("device/driver")).ok().and_then(|p| Some(p.file_name()?.to_string_lossy().into_owned())),
            // Without a link it is an error, -1 or the largest number, as the driver likes.
            speed: text("speed").and_then(|s| s.parse::<u32>().ok()).filter(|s| (1..10_000_000).contains(s)),
            full_duplex: text("duplex").and_then(|d| match d.as_str() { "full" => Some(true), "half" => Some(false), _ => None }),
            received: count("rx_bytes"),
            sent: count("tx_bytes"),
            errors,
            recent: number("carrier_down_count").map(|losses| recent(name, number("ifindex").unwrap_or(0), errors, losses, Instant::now())),
            member: text("bonding_slave/state").map(|s| Member {
                working: s == "active",
                link: text("bonding_slave/mii_status").as_deref() == Some("up"),
                aggregator: number("bonding_slave/ad_aggregator_id").map(|n| n as u32),
            }),
            group: dir.join("bonding").exists().then(|| Group {
                partner: text("bonding/ad_partner_mac").map(|m| m != "00:00:00:00:00:00"),
                aggregator: number("bonding/ad_aggregator").map(|n| n as u32),
            }),
        })
    };
    names.iter().filter_map(|n| Some((n.clone(), one(n)?))).collect()
}

const EVERY: Duration = Duration::from_secs(60);
const WATCHED: Duration = Duration::from_secs(3600);

struct Past {
    /// Another card may come with the same name.
    index: u64,
    samples: VecDeque<(Instant, u64, u64)>,
}

static PAST: Mutex<BTreeMap<String, Past>> = Mutex::new(BTreeMap::new());

/// Errors since a card was found say nothing of today: this compares with what there was.
fn recent(name: &str, index: u64, errors: u64, losses: u64, now: Instant) -> Recent {
    let mut all = PAST.lock().unwrap_or_else(PoisonError::into_inner);
    let past = all.entry(name.into()).or_insert(Past { index, samples: VecDeque::new() });
    if past.index != index || past.samples.back().is_some_and(|(_, e, l)| errors < *e || losses < *l) {
        *past = Past { index, samples: VecDeque::new() };
    }
    if past.samples.back().is_none_or(|(t, ..)| now.duration_since(*t) >= EVERY) {
        past.samples.push_back((now, errors, losses));
    }
    while past.samples.front().is_some_and(|(t, ..)| now.duration_since(*t) > WATCHED) {
        past.samples.pop_front();
    }
    let (t, e, l) = past.samples.front().copied().unwrap_or((now, errors, losses));
    Recent { seconds: now.duration_since(t).as_secs(), errors: errors - e, link_losses: losses - l }
}

/// So that there is something to compare with when somebody looks.
#[cfg(target_os = "linux")]
pub fn watch() {
    std::thread::spawn(|| {
        let sys = Path::new("/sys/class/net");
        loop {
            let all = std::fs::read_dir(sys).into_iter().flatten().flatten();
            let cards = all.filter(|d| d.path().join("device").exists()).map(|d| d.file_name().to_string_lossy().into_owned());
            read(sys, &cards.collect());
            std::thread::sleep(EVERY);
        }
    });
}

/// Which program keeps each interface as its own configuration says: what is done to those behind
/// its back lasts until it looks at them again. `numbers` are the indexes that the kernel gives.
pub fn keepers(root: &Path, numbers: &BTreeMap<String, u64>) -> BTreeMap<String, String> {
    let mut out = ifupdown(root);
    out.retain(|n, _| numbers.contains_key(n));
    for (name, index) in numbers {
        let read = |dir: &str| std::fs::read_to_string(root.join(dir).join(index.to_string())).unwrap_or_default();
        if let Some(k) = networkd(&read("run/systemd/netif/links")).or_else(|| network_manager(&read("run/NetworkManager/devices"))) {
            out.insert(name.clone(), k);
        }
    }
    out
}

fn value<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix('=')).filter(|v| !v.is_empty())
}

fn networkd(state: &str) -> Option<String> {
    let file = value(state, "NETWORK_FILE")?;
    if matches!(value(state, "ADMIN_STATE")?, "unmanaged" | "linger") {
        return None;
    }
    let name = file.rsplit('/').next().unwrap_or(file);
    Some(match name.contains("-netplan-") {
        true => "netplan, in /etc/netplan".into(),
        false => format!("systemd-networkd, in {file}"),
    })
}

fn network_manager(state: &str) -> Option<String> {
    value(state, "connection-uuid")?;
    Some("NetworkManager".into())
}

/// Those in `/etc/network/interfaces`. One that is only named there, without anything to do with
/// it, is free: installers write all of them.
fn ifupdown(root: &Path) -> BTreeMap<String, String> {
    let mut files = vec![root.join("etc/network/interfaces")];
    if let Ok(dir) = std::fs::read_dir(root.join("etc/network/interfaces.d")) {
        files.extend(dir.flatten().map(|d| d.path()));
    }
    files.sort();
    let mut out = BTreeMap::new();
    for f in files {
        let text = std::fs::read_to_string(&f).unwrap_or_default().replace("\\\n", " ");
        let mut keep = |name: &str| drop(out.insert(name.to_string(), format!("ifupdown, in /{}", f.strip_prefix(root).unwrap_or(&f).display())));
        for l in text.lines() {
            let words: Vec<_> = l.split_whitespace().collect();
            match words[..] {
                ["iface", name, _, method, ..] if method != "manual" => keep(name),
                ["bridge-ports" | "bridge_ports" | "bond-slaves" | "bond_slaves" | "slaves" | "ovs_ports" | "ovs_bonds", ref cards @ ..] => cards.iter().for_each(|c| keep(c)),
                _ => {}
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_are_those_of_the_last_hour() {
        let t = Instant::now();
        let at = |s| t + Duration::from_secs(s);
        assert_eq!(recent("t0", 1, 500, 3, t), Recent { seconds: 0, errors: 0, link_losses: 0 });
        assert_eq!(recent("t0", 1, 507, 4, at(30)), Recent { seconds: 30, errors: 7, link_losses: 1 });
        for m in 1..=70 {
            recent("t0", 1, 507, 4, at(60 * m));
        }
        let r = recent("t0", 1, 509, 4, at(60 * 70));
        assert!(r.errors == 2 && r.link_losses == 0 && (3500..=3600).contains(&r.seconds), "{r:?}");
        // Another card, and one whose counters began again.
        assert_eq!(recent("t0", 2, 900, 9, at(4300)).errors, 0);
        assert_eq!(recent("t0", 2, 5, 0, at(4400)), Recent::default());
    }

    #[test]
    fn who_keeps_each_card() {
        let root = std::env::temp_dir().join(format!("oxhive-cards-{}", std::process::id()));
        let put = |f: &str, text: &str| {
            let f = root.join(f);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, text).unwrap();
        };
        put("run/systemd/netif/links/2", "# Do not parse.\nADMIN_STATE=configured\nNETWORK_FILE=/run/systemd/network/10-netplan-eno1.network\n");
        put("run/systemd/netif/links/3", "ADMIN_STATE=unmanaged\nOPER_STATE=off\n");
        put("run/systemd/netif/links/4", "ADMIN_STATE=configuring\nNETWORK_FILE=/etc/systemd/network/lan.network\n");
        put("run/NetworkManager/devices/5", "[device]\nmanaged=true\nconnection-uuid=0c2f\n");
        put("run/NetworkManager/devices/6", "[device]\nmanaged=true\n");
        put("etc/network/interfaces", "auto lo\niface lo inet loopback\niface eno7 inet manual\niface eno8 inet manual\nauto br0\niface br0 inet static\n\taddress 192.0.2.4/24\n\tbridge-ports eno8 \\\n\t eno9\n");
        put("etc/network/interfaces.d/more", "iface eno10 inet dhcp\n");
        let numbers = (1..=10).map(|n| (format!("eno{n}"), n + 1)).collect();
        let k = keepers(&root, &numbers);
        std::fs::remove_dir_all(&root).unwrap();
        let names: Vec<_> = k.keys().map(String::as_str).collect();
        assert_eq!(names, ["eno1", "eno10", "eno3", "eno4", "eno8", "eno9"], "{k:?}");
        assert_eq!(k["eno1"], "netplan, in /etc/netplan");
        assert!(k["eno3"].contains("/etc/systemd/network/lan.network") && k["eno4"] == "NetworkManager");
        assert!(k["eno9"].ends_with("in /etc/network/interfaces") && k["eno10"].ends_with("interfaces.d/more"), "{k:?}");
    }

    #[test]
    fn what_a_card_says() {
        let sys = std::env::temp_dir().join(format!("oxhive-sys-{}", std::process::id()));
        let put = |f: &str, text: &str| {
            let f = sys.join(f);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, text).unwrap();
        };
        for (f, text) in [("speed", "10000\n"), ("duplex", "full\n"), ("address", "02:00:00:00:00:01\n"), ("statistics/rx_errors", "3\n"), ("statistics/tx_errors", "1\n"), ("statistics/rx_bytes", "700\n")] {
            put(&format!("eno1/{f}"), text);
        }
        put("eno2/speed", "-1\n");
        put("eno2/duplex", "unknown\n");
        put("eno2/address", "02:00:00:00:00:01\n");
        put("eno2/bonding_slave/perm_hwaddr", "02:00:00:00:00:02\n");
        put("eno2/bonding_slave/state", "backup\n");
        put("eno2/bonding_slave/mii_status", "down\n");
        put("oxn-up/bonding/ad_partner_mac", "00:00:00:00:00:00\n");
        let all = read(&sys, &["eno1", "eno2", "oxn-up", "gone"].map(String::from).into());
        std::fs::remove_dir_all(&sys).unwrap();
        assert_eq!(all.len(), 3);
        let (a, b) = (&all["eno1"], &all["eno2"]);
        assert_eq!((a.speed, a.full_duplex, a.errors, a.received), (Some(10000), Some(true), 4, 700));
        assert_eq!((b.speed, b.full_duplex, b.mac.as_deref()), (None, None, Some("02:00:00:00:00:02")));
        assert_eq!(b.member, Some(Member { working: false, link: false, aggregator: None }));
        assert_eq!(all["oxn-up"].group.as_ref().unwrap().partner, Some(false));
    }
}
