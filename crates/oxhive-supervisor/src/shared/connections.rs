//! How many connections each card may have open at once in the node, which follows all of them in one table.
//!
//! It is a table of nftables of its own, that comes after the filter. For each card there is a set with its
//! connections. A set cannot hold more than its size, finding one in it costs the same whether it is empty or
//! full, and the kernel takes out by itself those that ended. Only the first packet of a connection is counted.

use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

pub const LEAST: u32 = 100;
pub const MOST: u32 = 4_000_000;
/// How long the node remembers a TCP connection that has ended. The usual two minutes are not needed for a packet that comes late.
const REST: u32 = 10;
/// And how long one that is not remembered any more may take up its place, because the kernel looks for them once a minute.
const SWEPT: u32 = 60;

/// For whoever has no limit chosen: the eighth part of what the node can follow, so that one card alone never fills it.
/// What it takes up is, at most and in limits: 1 that are open, 1 of TCP that began at once and ended, 2.3 that began in
/// the time of `rate`, and 2.3 of UDP, which is forgotten after 30 seconds. A node has room for 262144 with more than 4 GiB of memory.
pub fn usual(node: Option<u32>) -> u32 {
    (node.unwrap_or(65536) / 8).clamp(1024, 262_144)
}

/// What the node can follow, if it follows any.
pub fn room() -> Option<u32> {
    std::fs::read_to_string("/proc/sys/net/netfilter/nf_conntrack_max").ok()?.trim().parse().ok()
}

/// What there is already in the table.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Have {
    pub chains: BTreeSet<String>,
    pub sets: BTreeSet<String>,
    /// How many were refused, by counter.
    pub counters: BTreeMap<String, u64>,
}

impl Have {
    /// From `nft -j -t list table`.
    pub fn read(text: &str) -> Option<Self> {
        let v: Value = serde_json::from_str(text).ok()?;
        let mut h = Self::default();
        for o in v["nftables"].as_array()? {
            let name = |k: &str| o[k]["name"].as_str().map(str::to_string);
            h.chains.extend(name("chain"));
            h.sets.extend(name("set"));
            h.counters.extend(name("counter").map(|n| (n, o["counter"]["packets"].as_u64().unwrap_or(0))));
        }
        Some(h)
    }

    pub fn refused(&self, card: &str) -> u64 {
        self.counters.get(&counter(card)).copied().unwrap_or(0)
    }
}

/// How many of TCP may begin each second, after as many at once as the limit. The kernel does not count those that ended, although
/// they take up a place for a while.
fn rate(limit: u32, quick: bool) -> u32 {
    let gone = SWEPT + if quick { REST } else { 120 };
    ((u64::from(limit) * 7 / 3) / u64::from(gone)).max(20) as u32
}

fn counter(card: &str) -> String {
    format!("refused_{}", card.replace('-', "_"))
}

fn named(card: &str, limit: u32) -> String {
    format!("{}_{limit}", card.replace('-', "_"))
}

fn chains(want: &BTreeMap<String, u32>, hooks: &[&str]) -> BTreeSet<String> {
    want.iter().map(|(c, l)| format!("of_{}", named(c, *l))).chain(hooks.iter().map(|h| h.to_string())).collect()
}

/// Nothing has to be loaded. Loading it again would forget how fast each card was going.
pub fn same(have: &Have, want: &BTreeMap<String, u32>, hooks: &[&str]) -> bool {
    have.chains == chains(want, hooks)
}

/// What takes the table from what there is to what has to be, in one step. A card that stays keeps its
/// connections. `quick`: this kernel can forget sooner those that ended.
pub fn script(family: &str, table: &str, have: &Have, want: &BTreeMap<String, u32>, hooks: &[&str], quick: bool) -> String {
    let at = format!("{family} {table}");
    let mut o = format!("add table {at}\n");
    if want.is_empty() {
        return o + &format!("delete table {at}\n");
    }
    let _ = writeln!(o, "flush table {at}");
    let keep = chains(want, hooks);
    let sets: BTreeSet<_> = want.iter().map(|(c, l)| format!("open_{}", named(c, *l))).collect();
    let counters: BTreeSet<_> = want.keys().map(|c| counter(c)).collect();
    for c in have.chains.iter().filter(|c| !keep.contains(*c)) {
        let _ = writeln!(o, "delete chain {at} {c}");
    }
    for s in have.sets.iter().filter(|s| !sets.contains(*s)) {
        let _ = writeln!(o, "delete set {at} {s}");
    }
    for c in have.counters.keys().filter(|c| !counters.contains(*c)) {
        let _ = writeln!(o, "delete counter {at} {c}");
    }
    let _ = writeln!(o, "table {at} {{");
    if quick {
        let _ = writeln!(o, "\tct timeout ended {{\n\t\tprotocol tcp\n\t\tl3proto ip\n\t\tpolicy = {{ time_wait : {REST}, close : {REST} }}\n\t}}");
    }
    let mut cards = vec![];
    for (card, limit) in want {
        let (name, refused) = (named(card, *limit), counter(card));
        let rate = rate(*limit, quick);
        let _ = writeln!(o, "\tcounter {refused} {{\n\t}}\n\tset open_{name} {{\n\t\ttypeof ct id\n\t\tsize {limit}\n\t\tflags dynamic\n\t}}\n\tchain of_{name} {{");
        let _ = writeln!(o, "\t\tmeta l4proto tcp limit rate over {rate}/second burst {limit} packets counter name \"{refused}\" drop");
        if quick {
            let _ = writeln!(o, "\t\tmeta l4proto tcp ct timeout set \"ended\"");
        }
        // Each one of the set is a connection, and it leaves when the connection does.
        let _ = writeln!(o, "\t\tadd @open_{name} {{ ct id ct count 4 }} accept\n\t\tcounter name \"{refused}\" drop\n\t}}");
        cards.push(format!("\"{card}\" : goto of_{name}"));
    }
    let cards = cards.join(", ");
    for h in hooks {
        // One between two cards of the node is of the card that began it, so nobody uses up what another one has.
        let _ = writeln!(o, "\tchain {h} {{\n\t\ttype filter hook {h} priority 1; policy accept;\n\t\tct state != new accept\n\t\tiifname vmap {{ {cards} }}");
        if *h == "forward" {
            let _ = writeln!(o, "\t\toifname vmap {{ {cards} }}");
        }
        o.push_str("\t}\n");
    }
    o + "}\n"
}

/// Leaves the table as it has to be, and says how many each card was refused. `nft` gets its arguments and what it reads.
pub fn settle(nft: impl Fn(&[&str], &str) -> Result<String, String>, family: &str, table: &str, want: &BTreeMap<String, u32>, hooks: &[&str]) -> Result<Have, String> {
    let have = nft(&["-j", "-t", "list", "table", family, table], "").ok().and_then(|t| Have::read(&t));
    if want.is_empty() && have.is_none() {
        return Ok(Have::default());
    }
    let have = have.unwrap_or_default();
    if same(&have, want, hooks) {
        return Ok(have);
    }
    let load = |quick| nft(&["-f", "-"], &script(family, table, &have, want, hooks, quick)).map(drop);
    load(true).or_else(|e| load(false).map_err(|_| e))?;
    Ok(have)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn want(all: &[(&str, u32)]) -> BTreeMap<String, u32> {
        all.iter().map(|(c, l)| (c.to_string(), *l)).collect()
    }

    #[test]
    fn one_card_never_fills_the_node() {
        assert_eq!([Some(262_144), Some(65_536), None, Some(1000), Some(4_000_000)].map(usual), [32_768, 8192, 8192, 1024, 262_144]);
        for quick in [true, false] {
            let (limit, gone) = (32_768, if quick { 70 } else { 180 });
            assert!(limit * 2 + rate(limit, quick) * gone + limit * 70 / 30 < 262_144 * 7 / 8, "{quick}");
        }
        assert_eq!([rate(32_768, true), rate(8192, true), rate(4_000_000, false), rate(100, true)], [1092, 273, 51_851, 20]);
    }

    #[test]
    fn a_card_that_stays_keeps_what_it_has() {
        let nothing = Have::default();
        let first = script("bridge", "t", &nothing, &want(&[("oxt1", 1000)]), &["forward", "input"], true);
        assert!(first.starts_with("add table bridge t\nflush table bridge t\ntable bridge t {\n"), "{first}");
        for l in ["size 1000", "limit rate over 33/second burst 1000 packets", "add @open_oxt1_1000 { ct id ct count 4 } accept", "iifname vmap { \"oxt1\" : goto of_oxt1_1000 }", "hook input priority 1"] {
            assert!(first.contains(l), "{l}: {first}");
        }
        assert_eq!(first.matches("oifname vmap").count(), 1);
        let have = Have {
            chains: ["forward", "input", "of_oxt1_1000", "of_oxt2_500"].map(String::from).into(),
            sets: ["open_oxt1_1000", "open_oxt2_500"].map(String::from).into(),
            counters: [("refused_oxt1".to_string(), 3), ("refused_oxt2".to_string(), 0)].into(),
        };
        assert!(same(&have, &want(&[("oxt1", 1000), ("oxt2", 500)]), &["forward", "input"]));
        let next = script("bridge", "t", &have, &want(&[("oxt1", 1000), ("oxt2", 700)]), &["forward", "input"], false);
        assert!(!next.contains("delete set bridge t open_oxt1_1000") && next.contains("delete set bridge t open_oxt2_500") && next.contains("delete chain bridge t of_oxt2_500"), "{next}");
        assert!(!next.contains("delete counter") && !next.contains("ended"), "{next}");
        assert_eq!((have.refused("oxt1"), have.refused("oxt9")), (3, 0));
        assert_eq!(script("inet", "t", &have, &want(&[]), &["forward"], true), "add table inet t\ndelete table inet t\n");
    }

    #[test]
    fn what_nft_says_is_read() {
        let h = Have::read(r#"{"nftables":[{"metainfo":{}},{"table":{"name":"t"}},{"counter":{"name":"refused_oxt1","packets":7,"bytes":420}},{"set":{"name":"open_oxt1_1000","size":1000}},{"chain":{"name":"forward"}},{"rule":{"chain":"forward"}}]}"#).unwrap();
        assert_eq!((h.refused("oxt1"), h.chains.len(), h.sets.len()), (7, 1, 1));
        assert!(Have::read("").is_none());
    }
}
