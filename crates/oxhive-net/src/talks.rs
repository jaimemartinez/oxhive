//! Who talks to whom, and how much, while somebody is looking.
//!
//! The kernel counts it in a table of its own, that comes after the filter and decides nothing. It
//! exists from the first question until a minute after the last one: the rest of the time, packets
//! are not looked at once more.

use crate::engine::Engine;
use crate::error::{Error, Result};
use crate::host::Host;
use crate::model::Mac;
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const TABLE: &str = "oxhive_look";
/// It goes away after this long without questions, and so does each conversation that is silent.
const IDLE: Duration = Duration::from_secs(60);
/// Of each kind. With more, the rest is not counted, and that is said.
const ROOM: usize = 4096;
const SHOWN: usize = 200;

/// Those of the one who began and the answers, with IPv4 and IPv6. A key of nftables has at most five
/// parts: the card, both addresses, the protocol and the port that was called. The other port is left
/// out, so a thousand connections to the same service are one line.
const SETS: [(&str, &str, &str, &str); 4] =
    [("sent4", "ip", "ipv4_addr", "original"), ("got4", "ip", "ipv4_addr", "reply"), ("sent6", "ip6", "ipv6_addr", "original"), ("got6", "ip6", "ipv6_addr", "reply")];

fn cannot(e: Error) -> Error {
    Error::conflict(format!("This node cannot count the conversations, which needs nftables 1.0.9 or newer: {e}"))
}

/// When it began, and the last question.
static LOOKING: Mutex<Option<(Instant, Instant)>> = Mutex::new(None);

pub fn table(on: bool) -> String {
    // So that it can be deleted whether it is there or not.
    let mut t = format!("table bridge {TABLE}\ndelete table bridge {TABLE}\n");
    if on {
        t += &format!("table bridge {TABLE} {{\n");
        for (name, _, address, _) in SETS {
            t += &format!(
                " set {name} {{\n  type ether_addr . {address} . {address} . inet_proto . inet_service\n  size {ROOM}\n  flags dynamic,timeout\n  timeout {}s\n  counter\n }}\n",
                IDLE.as_secs()
            );
        }
        t += " chain look {\n  type filter hook forward priority 100; policy accept;\n  meta ibrname != \"oxb-*\" accept\n  ether daddr & 01:00:00:00:00:00 != 00:00:00:00:00:00 accept\n";
        for (name, ip, _, way) in SETS {
            t += &format!("  ether type {ip} ct direction {way} update @{name} {{ ether saddr . {ip} saddr . {ip} daddr . meta l4proto . ct original proto-dst }}\n");
        }
        t += " }\n}\n";
    }
    t
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct End {
    pub ip: IpAddr,
    /// If it is a machine of this node, as in the ports.
    pub vm: Option<String>,
    /// If it is one of another node, or the way out of a network.
    pub node: Option<String>,
    pub name: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Talk {
    pub network: Option<String>,
    /// Who called.
    pub from: End,
    pub to: End,
    /// Such as `tcp/443`, or `icmp`.
    pub service: String,
    /// Bytes from the one who called, and back.
    pub sent: u64,
    pub received: u64,
}

#[derive(Debug, Serialize)]
pub struct Talks {
    /// Since when it is counted.
    pub seconds: u64,
    /// There were more than can be counted at once.
    pub full: bool,
    /// Those that are not in the list, which carried less.
    pub more: usize,
    pub talks: Vec<Talk>,
}

/// Whose is a card.
#[derive(Clone, Debug, Default)]
pub struct Owner {
    pub network: String,
    pub vm: Option<String>,
    pub node: Option<String>,
    pub name: Option<String>,
}

/// Its name, and whether it has ports. Numbers are asked for, but not every nft gives them: with
/// names, they are those that the system has in a list, if it has one.
pub(crate) fn protocol(v: &Value) -> Option<(String, bool)> {
    let known = [
        (1, "icmp", "icmp", false),
        (2, "igmp", "igmp", false),
        (6, "tcp", "tcp", true),
        (17, "udp", "udp", true),
        (33, "dccp", "dccp", true),
        (47, "gre", "gre", false),
        (50, "esp", "esp", false),
        (51, "ah", "ah", false),
        (58, "ipv6-icmp", "icmp", false),
        (58, "icmpv6", "icmp", false),
        (132, "sctp", "sctp", true),
        (136, "udplite", "udplite", true),
    ];
    let number = v.as_u64().or_else(|| v.as_str()?.parse().ok());
    let found = known.iter().find(|(n, name, ..)| number == Some(*n) || v.as_str() == Some(*name));
    match (found, number, v.as_str()) {
        (Some((_, _, shown, ports)), ..) => Some((shown.to_string(), *ports)),
        (None, Some(n), _) => Some((format!("protocol {n}"), false)),
        (None, None, name) => Some((name?.into(), false)),
    }
}

pub fn read(text: &str, owners: &BTreeMap<Mac, Owner>) -> Result<Talks> {
    let odd = || Error::internal("unexpected nft output about the conversations");
    let v: Value = serde_json::from_str(text).map_err(|_| odd())?;
    let mut all: Vec<Talk> = vec![];
    let mut found: BTreeMap<(IpAddr, IpAddr, String), Vec<usize>> = BTreeMap::new();
    let mut full = false;
    let sets: Vec<&Value> = v["nftables"].as_array().ok_or_else(odd)?.iter().map(|o| &o["set"]).collect();
    // First who called, and then the answers, that look for theirs.
    for (called, prefix) in [(true, "sent"), (false, "got")] {
        for s in sets.iter().filter(|s| s["name"].as_str().is_some_and(|n| n.starts_with(prefix))) {
            let list = s["elem"].as_array().map_or(&[][..], |l| l);
            full |= list.len() >= ROOM;
            for e in list {
                let (key, bytes) = (&e["elem"]["val"]["concat"], e["elem"]["counter"]["bytes"].as_u64().ok_or_else(odd)?);
                let ip = |i: usize| key[i].as_str().and_then(|s| s.parse::<IpAddr>().ok()).ok_or_else(odd);
                let mac: Mac = key[0].as_str().ok_or_else(odd)?.parse().map_err(|_| odd())?;
                let (own, other) = (ip(1)?, ip(2)?);
                let (protocol, ports) = protocol(&key[3]).ok_or_else(odd)?;
                let service = if ports { format!("{protocol}/{}", key[4].as_u64().ok_or_else(odd)?) } else { protocol };
                let owner = owners.get(&mac);
                let network = owner.map(|o| o.network.clone());
                let (from, to) = if called { (own, other) } else { (other, own) };
                // Two networks may have the same addresses.
                let same = found.entry((from, to, service.clone())).or_default();
                let at = same.iter().copied().find(|i| all[*i].network.is_none() || network.is_none() || all[*i].network == network).unwrap_or_else(|| {
                    let end = |ip| End { ip, vm: None, node: None, name: None };
                    all.push(Talk { network: None, from: end(from), to: end(to), service, sent: 0, received: 0 });
                    same.push(all.len() - 1);
                    all.len() - 1
                });
                let t = &mut all[at];
                t.network = t.network.take().or(network);
                *(if called { &mut t.sent } else { &mut t.received }) += bytes;
                if let Some(o) = owner {
                    let ip = own;
                    *(if called { &mut t.from } else { &mut t.to }) = End { ip, vm: o.vm.clone(), node: o.node.clone(), name: o.name.clone() };
                }
            }
        }
    }
    all.sort_by_key(|t| std::cmp::Reverse(t.sent + t.received));
    let more = all.len().saturating_sub(SHOWN);
    all.truncate(SHOWN);
    Ok(Talks { seconds: 0, full, more, talks: all })
}

impl<H: Host> Engine<H> {
    /// The first question starts the count, so its answer is empty.
    pub fn talks(&self) -> Result<Talks> {
        let mut owners = BTreeMap::new();
        if let Some(s) = self.current()? {
            let d = s.desired;
            for n in &d.networks {
                let owner = |vm, node, name| Owner { network: n.name.clone(), vm, node, name };
                if let Some((mac, _)) = n.giver() {
                    owners.insert(mac, owner(None, Some(self.node.clone()), None));
                }
                for (mac, _) in n.own_cards() {
                    owners.insert(mac, owner(None, Some(self.node.clone()), None));
                }
                for p in n.shared().into_iter().flat_map(|s| &s.peers) {
                    owners.extend(p.cards.iter().map(|c| (c.mac, owner(None, Some(p.name.clone()), c.name.clone()))));
                }
            }
            owners.extend(d.ports.iter().map(|p| (p.mac, Owner { network: p.network.clone(), vm: Some(p.vm.clone()), node: None, name: p.name.clone() })));
        }
        let mut looking = LOOKING.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        let began = match *looking {
            Some((began, _)) => began,
            None => {
                self.host.look(true).map_err(cannot)?;
                now
            }
        };
        *looking = Some((began, now));
        // Somebody may have deleted it: the next question starts again.
        let text = self.host.looked().map_err(cannot).inspect_err(|_| *looking = None)?;
        Ok(Talks { seconds: began.elapsed().as_secs(), ..read(&text, &owners)? })
    }

    pub fn stop_looking(&self) {
        let mut looking = LOOKING.lock().unwrap_or_else(|e| e.into_inner());
        *looking = None;
        if let Err(e) = self.host.look(false) {
            eprintln!("WARNING: the count of conversations goes on: {e}");
        }
    }

    /// Also at the start, for what another process left when it was killed.
    pub fn watch_looking(&self) {
        self.stop_looking();
        loop {
            std::thread::sleep(Duration::from_secs(5));
            let idle = LOOKING.lock().unwrap_or_else(|e| e.into_inner()).is_some_and(|(_, last)| last.elapsed() > IDLE);
            if idle {
                self.stop_looking();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// As nft 1.0.9 writes them.
    fn set(name: &str, of: &[(&str, &str, &str, &str, u64, u64)]) -> Value {
        let elem: Vec<_> = of.iter().map(|(mac, from, to, proto, port, bytes)| {
            json!({ "elem": { "val": { "concat": [mac, from, to, proto, port] }, "timeout": 60, "expires": 59, "counter": { "packets": 2, "bytes": bytes } } })
        }).collect();
        let mut s = json!({ "set": { "family": "bridge", "name": name, "table": TABLE, "size": ROOM } });
        if !elem.is_empty() {
            s["set"]["elem"] = json!(elem);
        }
        s
    }

    const A: &str = "52:54:00:00:00:01";
    const B: &str = "52:54:00:00:00:02";
    const C: &str = "52:54:00:00:00:03";

    fn owners() -> BTreeMap<Mac, Owner> {
        let of = |mac: &str, network: &str, vm: &str| (mac.parse().unwrap(), Owner { network: network.into(), vm: Some(vm.into()), ..Owner::default() });
        [of(A, "lan", "vm-1"), of(B, "lan", "vm-2"), of(C, "other", "vm-3")].into()
    }

    #[test]
    fn both_ways_are_one_conversation() {
        let text = json!({ "nftables": [{ "metainfo": {} },
            set("got4", &[(B, "10.0.0.2", "10.0.0.1", "tcp", 5432, 9000), ("02:00:00:00:00:09", "192.0.2.7", "10.0.0.1", "udp", 53, 80)]),
            set("sent4", &[(A, "10.0.0.1", "10.0.0.2", "tcp", 5432, 100), (A, "10.0.0.1", "10.0.0.2", "icmp", 2048, 20), (A, "10.0.0.1", "192.0.2.7", "udp", 53, 60),
                // The same addresses in another network.
                (C, "10.0.0.1", "10.0.0.2", "tcp", 5432, 7)]),
            set("sent6", &[(A, "2001:db8::1", "2001:db8::2", "icmpv6", 32768, 5)]), set("got6", &[])] });
        let t = read(&text.to_string(), &owners()).unwrap();
        let line = |t: &Talk| format!("{} {}:{} > {}:{} {} {} {}", t.network.as_deref().unwrap_or("-"), t.from.vm.as_deref().unwrap_or("-"), t.from.ip, t.to.vm.as_deref().unwrap_or("-"), t.to.ip, t.service, t.sent, t.received);
        assert_eq!(t.talks.iter().map(line).collect::<Vec<_>>(), [
            "lan vm-1:10.0.0.1 > vm-2:10.0.0.2 tcp/5432 100 9000",
            "lan vm-1:10.0.0.1 > -:192.0.2.7 udp/53 60 80",
            "lan vm-1:10.0.0.1 > -:10.0.0.2 icmp 20 0",
            "other vm-3:10.0.0.1 > -:10.0.0.2 tcp/5432 7 0",
            "lan vm-1:2001:db8::1 > -:2001:db8::2 icmp 5 0",
        ]);
        assert!(!t.full && t.more == 0);
    }

    /// A small system has no list of protocols, so nft only knows their numbers.
    #[test]
    fn protocols_are_understood_by_name_and_by_number() {
        for (all, service) in [
            (&[json!("icmp"), json!(1), json!("1"), json!("ipv6-icmp"), json!("icmpv6"), json!(58)][..], "icmp"),
            (&[json!("tcp"), json!(6), json!("6")], "tcp/443"),
            (&[json!("udp"), json!(17)], "udp/443"),
            (&[json!("sctp"), json!(132)], "sctp/443"),
            (&[json!("gre"), json!(47)], "gre"),
            (&[json!(99)], "protocol 99"),
            (&[json!("ospf")], "ospf"),
        ] {
            for p in all {
                let mut s = set("sent4", &[(A, "10.0.0.1", "10.0.0.2", "", 443, 7)]);
                s["set"]["elem"][0]["elem"]["val"]["concat"][3] = p.clone();
                assert_eq!(read(&json!({ "nftables": [s] }).to_string(), &owners()).unwrap().talks[0].service, service, "{p}");
            }
        }
    }

    #[test]
    fn what_does_not_fit_is_said_and_what_is_odd_is_an_error() {
        let many: Vec<_> = (0..ROOM as u64).map(|i| (A, "10.0.0.1", "10.0.0.2", "tcp", i, i)).collect();
        let t = read(&json!({ "nftables": [set("sent4", &many)] }).to_string(), &owners()).unwrap();
        assert!(t.full && t.talks.len() == SHOWN && t.more == ROOM - SHOWN);
        assert_eq!(t.talks[0].sent, ROOM as u64 - 1, "those that carry the most come first");
        for bad in ["", "{}", r#"{"nftables":[{"set":{"name":"sent4","elem":[{"elem":{"val":"x"}}]}}]}"#] {
            assert!(read(bad, &owners()).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_table_decides_nothing() {
        let t = table(true);
        assert!(!t.contains("drop") && t.contains("policy accept") && t.contains("size 4096"));
        assert!(table(false).ends_with("delete table bridge oxhive_look\n"));
    }
}
