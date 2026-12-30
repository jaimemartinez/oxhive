// From: hw/core/numa.c
//
// Release 10.0.16 of QEMU: what `-numa` takes, what is wrong with it and how the numbers of HMAT are made smaller.
//
// Copyright (c) 2014 Fujitsu Ltd.
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL
// THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
// THE SOFTWARE.
//! The nodes of the memory: which processors and how much of it each one has, and how far they are from each other.
use crate::cpu::{PLACES, Shape};
use crate::line::{self, Values};
use oxhive_engine_tables::machine::{Cache as CacheTold, Distances, Pc, Span, Speed as SpeedTold};
use oxhive_engine_talk::json::{Json, Object, text, whole};
use oxhive_engine_talk::qmp::orders;
use std::collections::BTreeMap;

const NODES: u16 = 128;
/// From a node to itself.
const NEAR: u8 = 10;
const LEVELS: [&str; 4] = ["memory", "first-level", "second-level", "third-level"];
const WHAT: [&str; 6] = ["access-latency", "read-latency", "write-latency", "access-bandwidth", "read-bandwidth", "write-bandwidth"];
const MIB: u64 = 1 << 20;
const NO_HMAT: &str = "ACPI Heterogeneous Memory Attribute Table (HMAT) is disabled, enable it with -machine hmat=on before using any of hmat specific options";

#[derive(Clone, Copy, Default, Debug)]
struct Node {
    memory: u64,
    /// Whose processors are next to it.
    next_to: Option<u16>,
    /// Its latency and its bandwidth were given.
    known: [bool; 2],
}
#[derive(Clone, Default, Debug)]
struct Speed {
    base: u64,
    range: u64,
    list: BTreeMap<(u16, u16), u64>,
}
#[derive(Clone, Copy, Debug)]
struct Cache {
    size: u64,
    places: u8,
    writes: u8,
    line: u16,
}

/// What the machine is, for whoever puts its processors in nodes.
pub struct Machine<'a> {
    pub shape: Shape,
    /// How many processors it may have.
    pub most: u32,
    /// The memory of a node is given by itself, as in the machines of before 5.1.
    pub old: bool,
    pub hmat: bool,
    /// A person says only the first processor of a core, and all of it goes together.
    pub cores: bool,
    /// The size of a memory by its name.
    pub memory: &'a dyn Fn(&str) -> Option<u64>,
}

impl Machine<'_> {
    /// Those that go in the same node as that one.
    fn with(&self, cpu: u32) -> std::ops::Range<u32> {
        let threads = if self.cores { self.shape.places.threads.max(1) } else { 1 };
        let first = cpu / threads * threads;
        first..first.saturating_add(threads).min(self.most)
    }
    fn has_level(&self, name: &str) -> bool {
        if self.cores { name == "core-id" } else { self.shape.has_level(name) }
    }
}

/// What is said, piece by piece.
#[derive(Clone, Default, Debug)]
pub struct Numa {
    nodes: BTreeMap<u16, Node>,
    far: BTreeMap<(u16, u16), u8>,
    /// The node of each processor.
    of: BTreeMap<u32, u16>,
    /// `mem=` was said, and `memdev=`.
    how: [bool; 2],
    speeds: BTreeMap<(u8, u8), Speed>,
    caches: BTreeMap<(u16, u8), Cache>,
}

/// What comes out of all of it.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Nodes {
    /// How much memory each one has.
    pub memory: Vec<u64>,
    /// The node of each processor that there may be.
    pub of: Vec<u32>,
    /// By rows, or nothing.
    pub distances: Vec<u8>,
    pub far: Option<Distances>,
}

impl Nodes {
    /// Puts them in what the tables tell, but for the processors. The memory goes in order, first the one under the hole.
    pub fn tell(&self, to: &mut Pc, below: u64) {
        const HIGH: u64 = 1 << 32;
        let mut at = 0u64;
        to.nodes = self.memory.iter().map(|len| {
            let end = at.saturating_add(*len);
            let low = Span::of(at, end.min(below).saturating_sub(at));
            let first = at.max(below);
            let high = Span::of((first - below).saturating_add(HIGH), end.saturating_sub(first));
            at = end;
            [low, high].into_iter().flatten().collect()
        }).collect();
        (to.distances, to.far) = (self.distances.clone(), self.far.clone());
    }
}

/// As an option has it.
pub fn read(value: &str) -> Result<Object, String> {
    let mut v = Values::of(value, Some("type"));
    let mut cpus = Vec::new();
    for (_, text) in v.0.extract_if(.., |(k, _)| k == "cpus") {
        let bad = || "Parameter 'cpus' expects an int64 value or range".to_string();
        let (a, b) = text.split_once('-').unwrap_or((&text, &text));
        let (a, b): (u16, u16) = (a.parse().map_err(|_| bad())?, b.parse().map_err(|_| bad())?);
        if b < a {
            return Err(bad());
        }
        cpus.extend((a..=b).map(|n| Json::from(u64::from(n))));
    }
    // Without a letter they are MiB, only here.
    if v.get("type") == Some("node") {
        for (_, size) in v.0.iter_mut().filter(|(k, _)| k == "mem") {
            *size = line::size(size, MIB).ok_or_else(|| format!("could not parse memory size '{size}': Invalid argument"))?.to_string();
        }
    }
    let mut all: Object = v.0.iter().map(|(k, v)| (k.as_str(), v.as_str().into())).collect();
    if !cpus.is_empty() {
        all = all.with("cpus", Json::List(cpus));
    }
    orders::SET_NUMA_NODE[0].takes.look(&mut all, true).map_err(|f| match f.text.strip_prefix("Parameter '").and_then(|t| t.strip_suffix("' is unexpected")) {
        Some(key) => format!("Invalid parameter '{key}'"),
        None => f.text,
    })?;
    Ok(all)
}

impl Numa {
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }
    pub fn set(&mut self, a: &Object, m: &Machine) -> Result<(), String> {
        match text(a, "type") {
            "node" => self.node(a, m),
            "dist" => self.distance(a),
            "cpu" => {
                let Some(node) = whole::<i64>(a, "node-id") else { return Err("Missing mandatory node-id property".into()) };
                let Some(n) = u16::try_from(node).ok().filter(|n| self.nodes.contains_key(n)) else {
                    return Err(format!("Invalid node-id={node}, NUMA node must be defined with -numa node,nodeid=ID before it's used with -numa cpu,node-id=ID"));
                };
                self.place(a, n, m)
            }
            _ if !m.hmat => Err(NO_HMAT.into()),
            "hmat-lb" => self.speed(a),
            _ => self.cache(a),
        }
    }

    fn node(&mut self, a: &Object, m: &Machine) -> Result<(), String> {
        let n = whole(a, "nodeid").unwrap_or(self.nodes.len() as u16);
        if n >= NODES {
            return Err(format!("Max number of NUMA nodes reached: {n}"));
        }
        if self.nodes.contains_key(&n) {
            return Err(format!("Duplicate NUMA nodeid: {n}"));
        }
        let mut node = Node { next_to: whole(a, "initiator"), ..Node::default() };
        if let Some(to) = node.next_to {
            if !m.hmat {
                return Err(NO_HMAT.into());
            }
            if to >= NODES {
                return Err(format!("The initiator id {to} expects an integer between 0 and {}", NODES - 1));
            }
        }
        if let Some(Json::List(cpus)) = a.get("cpus") {
            for cpu in cpus.iter().filter_map(|c| if let Json::Int(n) = c { u32::try_from(*n).ok() } else { None }) {
                if cpu >= m.most {
                    return Err(format!("CPU index ({cpu}) should be smaller than maxcpus ({})", m.most));
                }
                m.with(cpu).try_for_each(|cpu| self.has(cpu, n))?;
            }
        }
        let (own, name) = (whole::<u64>(a, "mem"), a.get("memdev").and_then(Json::text));
        self.how = [self.how[0] || own.is_some(), self.how[1] || name.is_some()];
        if self.how == [true; 2] && (own.is_some() || name.is_some()) {
            return Err("numa configuration should use either mem= or memdev=,mixing both is not allowed".into());
        }
        if let Some(own) = own {
            if !m.old {
                return Err("Parameter -numa node,mem is not supported by this machine type\nUse -numa node,memdev instead".into());
            }
            node.memory = own;
        }
        if let Some(name) = name {
            node.memory = (m.memory)(name).ok_or_else(|| format!("memdev={name} is ambiguous"))?;
        }
        self.nodes.insert(n, node);
        Ok(())
    }
    fn has(&mut self, cpu: u32, node: u16) -> Result<(), String> {
        match self.of.insert(cpu, node) {
            Some(other) if other != node => Err("CPU is already assigned to node-id: ".to_string() + &other.to_string()),
            _ => Ok(()),
        }
    }
    /// The processors that are in the places that are told.
    fn place(&mut self, a: &Object, node: u16, m: &Machine) -> Result<(), String> {
        if let Some(key) = ["drawer-id", "book-id", "cluster-id"].into_iter().chain(PLACES).find(|k| a.has(k) && !m.has_level(k)) {
            return Err(format!("{key} is not supported"));
        }
        let wants = PLACES.map(|key| whole::<i64>(a, key));
        if m.cores {
            let wants = whole::<i64>(a, "core-id");
            let there: Vec<u32> = (0..m.most).filter(|n| wants.is_none_or(|w| w == i64::from(m.with(*n).start))).collect();
            if there.is_empty() {
                return Err("no match found".into());
            }
            return there.into_iter().try_for_each(|n| self.has(n, node));
        }
        let there = (0..m.most).filter(|n| m.shape.place(*n).iter().zip(wants).all(|(is, w)| w.is_none_or(|w| w == i64::from(*is))));
        let there: Vec<u32> = there.collect();
        if there.is_empty() {
            return Err("no match found".into());
        }
        there.into_iter().try_for_each(|n| self.has(n, node))
    }
    fn distance(&mut self, a: &Object) -> Result<(), String> {
        let [from, to] = ["src", "dst"].map(|k| whole::<u16>(a, k).unwrap_or(0));
        let far: u8 = whole(a, "val").unwrap_or(0);
        if from >= NODES || to >= NODES {
            return Err(format!("Parameter '{}' expects an integer between 0 and {}", if from >= NODES { "src" } else { "dst" }, NODES - 1));
        }
        if !self.nodes.contains_key(&from) || !self.nodes.contains_key(&to) {
            return Err("Source/Destination NUMA node is missing. Please use '-numa node' option to declare it first.".into());
        }
        if far < NEAR {
            return Err(format!("NUMA distance ({far}) is invalid, it shouldn't be less than {NEAR}."));
        }
        if from == to && far != NEAR {
            return Err(format!("Local distance of node {from} should be {NEAR}."));
        }
        self.far.insert((from, to), far);
        Ok(())
    }

    fn asks(&self, node: u16) -> bool {
        self.of.values().any(|n| *n == node)
    }
    fn speed(&mut self, a: &Object) -> Result<(), String> {
        let [from, to] = ["initiator", "target"].map(|k| whole::<u16>(a, k).unwrap_or(0));
        for (name, n) in [("initiator", from), ("target", to)] {
            if usize::from(n) > self.nodes.len() {
                return Err(format!("Invalid {name}={n}, it should be less than {}", self.nodes.len()));
            }
        }
        if !self.asks(from) {
            return Err(format!("Invalid initiator={from}, it isn't an initiator proximity domain"));
        }
        if !self.nodes.contains_key(&to) {
            return Err(format!("The target={to} should point to an existing node"));
        }
        let place = |all: &[&str], key| all.iter().position(|w| *w == text(a, key)).unwrap_or(0) as u8;
        let (level, what) = (place(&LEVELS, "hierarchy"), place(&WHAT, "data-type"));
        let (late, wide) = (whole::<u64>(a, "latency"), whole::<u64>(a, "bandwidth"));
        let is_late = what < 3;
        let (name, is, other, has_other) = if is_late { ("latency", late, "bandwidth", wide.is_some()) } else { ("bandwidth", wide, "latency", late.is_some()) };
        let Some(n) = is else { return Err(format!("Missing '{name}' option")) };
        if has_other {
            return Err(format!("Invalid option '{other}' since the data type is {name}"));
        }
        if !is_late && n % MIB != 0 {
            return Err(format!("Bandwidth {n} between initiator={from} and target={to} should be 1MB aligned"));
        }
        let s = self.speeds.entry((level, what)).or_default();
        if s.list.contains_key(&(from, to)) {
            return Err(format!("Duplicate configuration of the {name} for initiator={from} and target={to}"));
        }
        // The table has 16 bits for each one, so all of them are so many times a base.
        const MOST: u64 = 0xffff;
        if is_late && n > 0 {
            let mut base = 1;
            while n / base % 10 == 0 {
                base *= 10;
            }
            let base = if s.base == 0 { base } else { base.min(s.base) };
            let most = s.list.values().copied().max().unwrap_or(0).max(n) / base;
            if most >= MOST {
                return Err(format!("Latency {n} between initiator={from} and target={to} should not differ from previously entered min or max values on more than {}", MOST - 1));
            }
            s.base = base;
        } else if n > 0 {
            let bits = s.range | n;
            let first = bits.trailing_zeros();
            if 64 - bits.leading_zeros() - first > 16 || n >> first >= MOST {
                return Err(format!("Bandwidth {n} between initiator={from} and target={to} should not differ from previously entered values on more than {}", MOST - 1));
            }
            (s.base, s.range) = (1 << first, bits);
        }
        s.list.insert((from, to), n);
        if let Some(node) = self.nodes.get_mut(&to).filter(|_| n > 0) {
            node.known[usize::from(!is_late)] = true;
        }
        Ok(())
    }
    fn cache(&mut self, a: &Object) -> Result<(), String> {
        let node: u32 = whole(a, "node-id").unwrap_or(0);
        let level: u8 = whole(a, "level").unwrap_or(0);
        let size: u64 = whole(a, "size").unwrap_or(0);
        let Some((n, its)) = u16::try_from(node).ok().and_then(|n| Some((n, self.nodes.get(&n)?))) else {
            return Err(format!("Invalid node-id={node}, it should be less than {}", self.nodes.len()));
        };
        if its.known != [true; 2] {
            return Err(format!("The latency and bandwidth information of node-id={node} should be provided before memory side cache attributes"));
        }
        if !(1..=3).contains(&level) {
            return Err(format!("Invalid level={level}, it should be larger than 0 and less than or equal to 3"));
        }
        if self.caches.contains_key(&(n, level)) {
            return Err(format!("Duplicate configuration of the side cache for node-id={node} and level={level}"));
        }
        if level > 1 {
            let Some(before) = self.caches.get(&(n, level - 1)) else { return Err(format!("Cache level={} shall be defined first", level - 1)) };
            if size <= before.size {
                return Err(format!("Invalid size={size}, the size of level={level} should be larger than the size({}) of level={}", before.size, level - 1));
            }
        }
        // One of a greater level cannot be there before.
        let word = |key, all: [&str; 3]| all.iter().position(|w| *w == text(a, key)).unwrap_or(0) as u8;
        let one = Cache { size, places: word("associativity", ["none", "direct", "complex"]), writes: word("policy", ["none", "write-back", "write-through"]), line: whole(a, "line").unwrap_or(0) };
        self.caches.insert((n, level), one);
        Ok(())
    }

    /// Everything was said: the machine has so much memory. `None` if it has no nodes. What is only strange is told.
    pub fn end(mut self, m: &Machine, memory: u64, tell: &mut dyn FnMut(String)) -> Result<Option<Nodes>, String> {
        let Some((last, _)) = self.nodes.last_key_value() else { return Ok(None) };
        if let Some(n) = (0..*last).rev().find(|n| !self.nodes.contains_key(n)) {
            return Err(format!("numa: Node ID missing: {n}"));
        }
        let many = self.nodes.len() as u16;
        let total = self.nodes.values().fold(0u64, |a, n| a.saturating_add(n.memory));
        if total != memory {
            return Err(format!("total memory for NUMA nodes (0x{total:x}) should equal RAM size (0x{memory:x})"));
        }
        let distances = self.distances(many)?;
        // By sockets if nobody says it: those of one are never in two nodes.
        if self.of.is_empty() {
            self.of = (0..m.most).map(|n| (n, (m.shape.place(n)[0] % u32::from(many)) as u16)).collect();
        }
        // A core that goes together is said once.
        let left: Vec<u32> = (0..m.most).filter(|n| !self.of.contains_key(n) && m.with(*n).start == *n).collect();
        if !left.is_empty() {
            let all = left.iter().map(|n| words(m, *n)).collect::<Vec<_>>().join(", ");
            tell(format!("warning: CPU(s) not present in any NUMA nodes: {all}"));
            tell("warning: All CPU(s) up to maxcpus should be described in NUMA config, ability to start up with partial NUMA mappings is obsoleted and will be removed in future".into());
        }
        let of = (0..m.most).map(|n| self.of.get(&n).copied().unwrap_or(0).into()).collect();
        let far = if m.hmat { Some(self.far()?) } else { None };
        Ok(Some(Nodes { memory: self.nodes.values().map(|n| n.memory).collect(), of, distances, far }))
    }
    /// If they are the same both ways, one is enough. Once a pair is not, all of them have to be told.
    fn distances(&self, many: u16) -> Result<Vec<u8>, String> {
        if self.far.is_empty() {
            return Ok(Vec::new());
        }
        let get = |a, b| self.far.get(&(a, b)).copied();
        let pairs = || (0..many).flat_map(|a| (a + 1..many).map(move |b| (a, b)));
        if let Some((a, b)) = pairs().find(|(a, b)| get(*a, *b).or(get(*b, *a)).is_none()) {
            return Err(format!("The distance between node {a} and {b} is missing, at least one distance value between each nodes should be provided."));
        }
        let uneven = pairs().any(|(a, b)| get(a, b).zip(get(b, a)).is_some_and(|(x, y)| x != y));
        if uneven && pairs().any(|(a, b)| get(a, b).is_none() || get(b, a).is_none()) {
            return Err("At least one asymmetrical pair of distances is given, please provide distances for both directions of all node pairs.".into());
        }
        Ok((0..many).flat_map(|a| (0..many).map(move |b| (a, b))).map(|(a, b)| if a == b { NEAR } else { get(a, b).or(get(b, a)).unwrap_or(NEAR) }).collect())
    }
    fn far(&self) -> Result<Distances, String> {
        let mut memories = Vec::new();
        for (n, node) in &self.nodes {
            let asks = self.asks(*n);
            // The processors of a node are next to its own memory.
            let next = match node.next_to {
                Some(to) if asks && to != *n => return Err(format!("The initiator of CPU NUMA node {n} should be itself")),
                None if asks => Some(*n),
                other => other,
            };
            if let Some(to) = next.filter(|_| !asks) {
                match self.nodes.get(&to) {
                    None => return Err(format!("NUMA node {to} is missing, use '-numa node' option to declare it first")),
                    Some(_) if !self.asks(to) => return Err(format!("The initiator of NUMA node {n} is invalid")),
                    _ => {}
                }
            }
            if node.memory > 0 {
                memories.push((u32::from(*n), next.map(u32::from)));
            }
        }
        let targets: Vec<u16> = self.nodes.keys().copied().collect();
        let initiators: Vec<u16> = targets.iter().copied().filter(|n| self.asks(*n)).collect();
        let speeds = self.speeds.iter().map(|((level, what), s)| {
            let base = s.base.max(1);
            let entries = initiators.iter().flat_map(|a| targets.iter().map(|b| (s.list.get(&(*a, *b)).copied().unwrap_or(0) / base) as u16)).collect();
            // In picoseconds, and in MiB.
            SpeedTold { level: *level, what: *what, base: if *what < 3 { s.base * 1000 } else { s.base / MIB }, entries }
        });
        let speeds = speeds.collect();
        let levels = |node: u16| self.caches.keys().filter(|k| k.0 == node).count() as u8;
        let caches = self.caches.iter().map(|((node, level), c)| CacheTold { node: (*node).into(), size: c.size, levels: levels(*node), level: *level, places: c.places, writes: c.writes, line: c.line }).collect();
        let wide = |all: Vec<u16>| all.into_iter().map(u32::from).collect();
        Ok(Distances { memories, initiators: wide(initiators), targets: wide(targets), speeds, caches })
    }
}

/// The place of a processor, for a person.
fn words(m: &Machine, n: u32) -> String {
    if m.cores {
        return format!("CPU {} [core-id: {n}]", n / m.shape.places.threads.max(1));
    }
    let all = PLACES.into_iter().zip(m.shape.place(n)).filter(|(k, _)| m.shape.has_level(k));
    format!("CPU {n} [{}]", all.map(|(k, v)| format!("{k}: {v}")).collect::<Vec<_>>().join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxhive_engine_models::Places;

    fn made(cpus: u32, sockets: u32, hmat: bool, all: &[&str]) -> Result<Nodes, String> {
        let shape = Shape { sockets, places: Places { cores: cpus / sockets, ..Places::ONE } };
        let m = Machine { shape, most: cpus, old: true, hmat, cores: false, memory: &|n| (n == "m").then_some(64 << 20) };
        let mut numa = Numa::default();
        for one in all {
            numa.set(&read(one)?, &m)?;
        }
        Ok(numa.end(&m, 128 << 20, &mut |_| {})?.unwrap_or_default())
    }

    #[test]
    fn cores_that_go_together() {
        let shape = Shape { sockets: 1, places: Places { cores: 3, threads: 2, ..Places::ONE } };
        let m = Machine { shape, most: 6, old: false, hmat: false, cores: true, memory: &|n| (n == "m").then_some(64 << 20) };
        let made = |all: &[&str], told: &mut Vec<String>| {
            let mut numa = Numa::default();
            all.iter().try_for_each(|one| numa.set(&read(one)?, &m))?;
            Ok::<_, String>(numa.end(&m, 128 << 20, &mut |t| told.push(t))?.unwrap_or_default().of)
        };
        let two = ["node,memdev=m", "node,memdev=m"];
        let mut told = Vec::new();
        let all = |more: &[&'static str]| [&two[..], more].concat();
        assert_eq!(made(&all(&["cpu,node-id=1,core-id=0", "cpu,node-id=0,core-id=2", "cpu,node-id=1,core-id=4"]), &mut told), Ok(vec![1, 1, 0, 0, 1, 1]));
        assert!(told.is_empty());
        assert_eq!(made(&all(&["cpu,node-id=1,core-id=2"]), &mut told), Ok(vec![0, 0, 1, 1, 0, 0]));
        assert!(told[0].ends_with("nodes: CPU 0 [core-id: 0], CPU 2 [core-id: 4]"), "{told:?}");
        for (bad, why) in [("cpu,node-id=1,core-id=1", "no match found"), ("cpu,node-id=1,socket-id=0", "socket-id is not supported"), ("cpu,node-id=1,core-id=0,thread-id=0", "thread-id is not supported")] {
            assert_eq!(made(&all(&[bad]), &mut told), Err(why.into()));
        }
    }

    #[test]
    fn nodes_and_who_is_in_them() {
        let two = made(4, 2, false, &["node,cpus=0-1,mem=64", "node,cpus=2,cpus=3,mem=64M"]).unwrap();
        assert_eq!((two.memory, two.of, two.distances, two.far), (vec![64 << 20; 2], vec![0, 0, 1, 1], vec![], None));
        assert_eq!(made(4, 2, false, &["node,memdev=m", "node,memdev=m"]).unwrap().of, [0, 0, 1, 1]);
        assert_eq!(made(4, 2, false, &["node,memdev=m", "node,memdev=m", "cpu,node-id=1,socket-id=0", "cpu,node-id=0,socket-id=1,core-id=1", "cpu,node-id=1,socket-id=1,core-id=0"]).unwrap().of, [1, 1, 1, 0]);
        let far = made(2, 2, false, &["node,memdev=m", "node,memdev=m", "dist,src=0,dst=1,val=21"]).unwrap();
        assert_eq!(far.distances, [10, 21, 21, 10]);
        assert_eq!(made(1, 1, false, &[]).unwrap(), Nodes::default());
    }

    #[test]
    fn what_is_wrong() {
        for (all, why) in [
            (&["node,nodeid=128"][..], "Max number of NUMA nodes reached: 128"),
            (&["node", "node,nodeid=0"], "Duplicate NUMA nodeid: 0"),
            (&["node,nodeid=2,mem=128M"], "Node ID missing: 1"),
            (&["node,mem=1M"], "total memory for NUMA nodes (0x100000) should equal RAM size (0x8000000)"),
            (&["node,cpus=4"], "CPU index (4) should be smaller than maxcpus (2)"),
            (&["node,mem=64M", "node,memdev=m"], "either mem= or memdev="),
            (&["node,initiator=0"], "(HMAT) is disabled"),
            (&["cpu,node-id=0,socket-id=0"], "Invalid node-id=0, NUMA node must be"),
            (&["node", "cpu,socket-id=0"], "Missing mandatory node-id"),
            (&["node", "dist,src=0,dst=1,val=20"], "NUMA node is missing"),
            (&["node", "dist,src=0,dst=0,val=11"], "Local distance of node 0 should be 10."),
            (&["node,colour=1"], "Invalid parameter 'colour'"),
            (&["node,cpus=3-1"], "'cpus'"),
            (&["x"], "does not accept value 'x'"),
        ] {
            let said = made(2, 2, false, all).unwrap_err();
            assert!(said.contains(why), "{all:?}: {said}");
        }
    }

    #[test]
    fn how_far_it_is() {
        let lb = |to: u8, rest: &str| format!("hmat-lb,initiator=0,target={to},hierarchy=memory,data-type={rest}");
        let begins = ["node,memdev=m", "node,memdev=m,initiator=0", "cpu,node-id=0,socket-id=0"].map(String::from);
        let with = |more: &[String]| {
            let all: Vec<&str> = begins.iter().chain(more).map(String::as_str).collect();
            made(1, 1, true, &all)
        };
        let good = [lb(0, "access-latency,latency=5"), lb(1, "access-latency,latency=70"), lb(0, "access-bandwidth,bandwidth=4G"), lb(1, "access-bandwidth,bandwidth=1536M"), "hmat-cache,node-id=1,size=10K,level=1,associativity=direct,policy=write-back,line=8".into()];
        let far = with(&good).unwrap().far.unwrap();
        assert_eq!((far.memories, far.initiators, far.targets), (vec![(0, Some(0)), (1, Some(0))], vec![0], vec![0, 1]));
        assert_eq!(far.speeds, [SpeedTold { level: 0, what: 0, base: 1000, entries: vec![5, 70] }, SpeedTold { level: 0, what: 3, base: 512, entries: vec![8, 3] }]);
        assert_eq!(far.caches, [CacheTold { node: 1, size: 10240, levels: 1, level: 1, places: 1, writes: 1, line: 8 }]);
        for (more, why) in [
            (vec![lb(0, "access-latency")], "Missing 'latency' option"),
            (vec![lb(0, "access-bandwidth,bandwidth=1K")], "should be 1MB aligned"),
            (vec![lb(0, "access-latency,latency=1"), lb(0, "access-latency,latency=2")], "Duplicate configuration of the latency"),
            (vec![lb(0, "access-latency,latency=1"), lb(1, "access-latency,latency=65535")], "on more than 65534"),
            (vec![lb(9, "access-latency,latency=1")], "Invalid target=9, it should be less than 2"),
            (vec![good[4].clone()], "should be provided before memory side cache"),
            ([&good[..], &["hmat-cache,node-id=1,size=5K,level=2,associativity=none,policy=none,line=8".into()]].concat(), "should be larger than the size(10240) of level=1"),
        ] {
            let said = with(&more).unwrap_err();
            assert!(said.contains(why), "{more:?}: {said}");
        }
    }
}
