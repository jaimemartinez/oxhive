//! The table that marks the packets to follow, and what `nft monitor trace` tells of them.

use crate::proto::{Dropped, Pair, Service};
use std::collections::BTreeSet;

/// Before everything that decides, and that of Oxhive is at 0.
const FIRST: i32 = -350;

/// `switch`: the one of the card that is called, when it is not known by which one it comes in.
pub fn table(name: &str, pair: &Pair, switch: &str) -> String {
    let mut from = match &pair.from_card {
        Some(c) => format!("iifname \"{}\"", c.name()),
        None => format!("meta ibrname \"{switch}\""),
    };
    for (word, ip) in [("saddr", pair.from), ("daddr", pair.to)] {
        if let Some(ip) = ip {
            from += &format!(" ip {word} {ip}");
        }
    }
    let service = match pair.service {
        Service::Tcp(p) => format!("tcp dport {p} tcp flags & (syn | ack) == syn"),
        Service::Udp(p) => format!("udp dport {p}"),
        Service::Icmp => "icmp type echo-request".into(),
    };
    // The kernel deletes it when the program that made it ends, however it ends.
    format!(
        "table bridge {name} {{ flags owner; chain look {{ type filter hook prerouting priority {FIRST}; policy accept; ether type ip {from} {service} limit rate 5/second burst 5 packets meta nftrace set 1; }}; }}\n"
    )
}

/// The trace of others is told too, and a packet that somebody else marked also shows as going by our table: only those that
/// our rule marked count.
pub struct Follower {
    table: String,
    ours: BTreeSet<String>,
}

impl Follower {
    pub fn new(table: &str) -> Self {
        Self { table: table.into(), ours: BTreeSet::new() }
    }

    /// `trace id 8f8ff3e6 bridge oxhive_net in_b rule … drop comment "no rule allows it" (verdict drop)`
    pub fn hear(&mut self, line: &str) -> Option<Dropped> {
        let mut w = line.strip_prefix("trace id ")?.splitn(5, ' ');
        let (id, _family, table, chain, rest) = (w.next()?, w.next()?, w.next()?, w.next()?, w.next()?);
        if table == self.table {
            // A few by a second for half a minute.
            if rest.starts_with("rule ") && rest.contains(" nftrace set 1") && self.ours.len() < 1000 {
                self.ours.insert(id.into());
            }
            return None;
        }
        let rest = rest.trim_end();
        if !self.ours.contains(id) || !(rest.ends_with("(verdict drop)") || rest == "policy drop") {
            return None;
        }
        let note = rest.rsplit_once("comment \"").and_then(|(_, n)| n.split_once('"')).map_or("", |(n, _)| n);
        Some(Dropped { table: table.into(), chain: chain.into(), note: note.into() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_only_marks_that_pair_and_decides_nothing() {
        let card = |n: &str| Some(n.to_string().try_into().unwrap());
        let p = Pair { from_card: card("oxt0123456789ab"), to_card: card("oxt0123456789ac"), from: Some([10, 0, 0, 1].into()), to: Some([10, 0, 0, 2].into()), service: Service::Tcp(443) };
        let t = table("oxhive_try_1", &p, "oxb-lan");
        for part in ["flags owner", "iifname \"oxt0123456789ab\"", "ip saddr 10.0.0.1", "ip daddr 10.0.0.2", "tcp dport 443", "limit rate", "policy accept"] {
            assert!(t.contains(part), "{part}: {t}");
        }
        assert!(!t.contains("drop") && t.lines().count() == 1);
        let t = table("oxhive_try_1", &Pair { from_card: None, from: None, ..p }, "oxb-lan");
        assert!(t.contains("meta ibrname \"oxb-lan\" ip daddr"), "{t}");
    }

    #[test]
    fn only_what_it_marked_is_followed() {
        let mut f = Follower::new("oxhive_try_1");
        let drops = r#"bridge oxhive_net in_oxt1 rule counter packets 2 bytes 148 drop comment "no rule allows it" (verdict drop)"#;
        assert_eq!(f.hear(&format!("trace id aa {drops}")), None);
        // Marked by the question of another person: it goes by our table, and our rule does not take it.
        for line in ["bridge oxhive_try_2 look rule tcp dport 81 meta nftrace set 1 (verdict continue)", "bridge oxhive_try_1 look packet: iif \"oxt1\" ip saddr 10.0.0.1", "bridge oxhive_try_1 look policy accept ", drops] {
            assert_eq!(f.hear(&format!("trace id cc {line}")), None);
        }
        assert_eq!(f.hear("trace id bb bridge oxhive_try_1 look rule tcp dport 80 limit rate 5/second burst 5 packets meta nftrace set 1 (verdict continue)"), None);
        assert_eq!(f.hear("trace id bb bridge oxhive_net forward rule oifname vmap { \"a\" : goto in_a } comment \"by destination\" (verdict goto in_a)"), None);
        assert_eq!(f.hear(&format!("trace id bb {drops}")), Some(Dropped { table: "oxhive_net".into(), chain: "in_oxt1".into(), note: "no rule allows it".into() }));
        assert_eq!(f.hear("trace id bb inet filter forward policy drop ").unwrap().table, "filter");
        for odd in ["", "trace id", "trace id bb bridge", "trace id bb bridge oxhive_net in_a", "x"] {
            assert_eq!(f.hear(odd), None);
        }
    }
}
