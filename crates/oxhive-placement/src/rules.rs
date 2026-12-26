//! Rules between machines: together, apart, only on some nodes, never on others. Everybody who
//! decides where a machine goes asks the same functions, so that a rule means one thing.
//!
//! Machines are named by identity, because two nodes may each have a machine 100, and nodes by
//! their number in the cluster, which is never used again.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Record of the cluster where they are.
pub const RECORD: &str = "rules";
pub const MAX_RULES: usize = 100;
pub const MAX_MEMBERS: usize = 64;
/// The cluster keeps records of up to 64 KiB.
const MAX_BYTES: usize = 60 << 10;
/// Work before giving up on knowing whether all can be met at once, and on finding the fewest that clash.
const EFFORT: usize = 3_000_000;
/// What a rule that must be met weighs against preferences: there are never so many of these.
const MUST: u64 = 1_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Together,
    Apart,
    /// Only on these nodes.
    Only,
    /// On any but these.
    Never,
}

/// A version that does not know a field cannot read any rule, and says so: to meet half of one would be worse.
/// Whoever adds one has to raise what the module of high availability says that it knows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub id: String,
    pub name: String,
    pub kind: Kind,
    /// Otherwise, it is met when it can be.
    #[serde(default)]
    pub must: bool,
    /// By identity, with the name that each had when it was written.
    pub machines: BTreeMap<String, String>,
    #[serde(default)]
    pub nodes: BTreeSet<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Book {
    pub rules: Vec<Rule>,
}

/// Where a machine is, if it is somewhere.
pub type At<'a> = &'a dyn Fn(&str) -> Option<u64>;

/// Whether the rules that must be met can be, without looking at how much fits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Possible,
    /// The rules that contradict each other: without any one of them the rest could be met.
    Impossible(Vec<String>),
    /// Too many to go through every way.
    Unknown,
}

impl Rule {
    fn valid(&self) -> Result<(), String> {
        let text = |s: &str, max: usize| (1..=max).contains(&s.chars().count()) && !s.chars().any(char::is_control) && s.trim() == s;
        let id = |s: &str| (1..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b));
        if !text(&self.name, 60) {
            return Err("a rule needs a name of up to 60 characters".into());
        }
        if !id(&self.id) {
            return Err(format!("the identifier of “{}” is not valid", self.name));
        }
        let least = if matches!(self.kind, Kind::Together | Kind::Apart) { 2 } else { 1 };
        if !(least..=MAX_MEMBERS).contains(&self.machines.len()) {
            return Err(format!("“{}” needs between {least} and {MAX_MEMBERS} machines", self.name));
        }
        if self.machines.iter().any(|(i, n)| !id(i) || n.len() > 255 || n.chars().any(char::is_control)) {
            return Err(format!("“{}” has a machine that is not valid", self.name));
        }
        let places = matches!(self.kind, Kind::Only | Kind::Never);
        match (places, self.nodes.len()) {
            (true, 0) => Err(format!("“{}” needs at least one node", self.name)),
            (false, 1..) => Err(format!("“{}” is about machines, not about nodes", self.name)),
            _ => Ok(()),
        }
    }

    /// Whether `who` on `node` goes against it, with the others where they are. One that is nowhere is no
    /// obstacle to anybody.
    pub fn against(&self, who: &str, node: u64, at: At) -> bool {
        if !self.machines.contains_key(who) {
            return false;
        }
        let mut others = self.machines.keys().filter(|m| *m != who).filter_map(|m| at(m));
        match self.kind {
            Kind::Together => others.any(|n| n != node),
            Kind::Apart => others.any(|n| n == node),
            Kind::Only => !self.nodes.contains(&node),
            Kind::Never => self.nodes.contains(&node),
        }
    }

    fn by_node<'a>(&'a self, at: At) -> BTreeMap<u64, Vec<&'a str>> {
        let mut by = BTreeMap::<u64, Vec<&str>>::new();
        self.machines.keys().filter_map(|m| Some((at(m)?, m.as_str()))).for_each(|(n, m)| by.entry(n).or_default().push(m));
        by
    }

    /// The machines that keep it from being met now. Of those that should be together, the fewest.
    pub fn unmet<'a>(&'a self, at: At) -> Vec<&'a str> {
        let by = self.by_node(at);
        let most = by.iter().max_by_key(|(n, l)| (l.len(), std::cmp::Reverse(**n))).map(|(n, _)| *n);
        let wrong = |n: u64, l: &[&str]| match self.kind {
            Kind::Together => Some(n) != most,
            Kind::Apart => l.len() > 1,
            Kind::Only => !self.nodes.contains(&n),
            Kind::Never => self.nodes.contains(&n),
        };
        by.into_iter().filter(|(n, l)| wrong(*n, l)).flat_map(|(_, l)| l).collect()
    }

    /// Pairs, or machines, that go against it: it goes down with each step towards meeting it.
    fn distance(&self, at: At) -> u64 {
        if self.kind != Kind::Apart {
            return self.unmet(at).len() as u64;
        }
        self.by_node(at).values().map(|l| (l.len() * (l.len() - 1) / 2) as u64).sum()
    }
}

impl Book {
    pub fn read(text: &str) -> Result<Self, String> {
        let book: Self = serde_json::from_str(text).map_err(|_| "the rules between machines cannot be read".to_string())?;
        book.valid().map(|()| book)
    }

    pub fn write(&self) -> Result<String, String> {
        self.valid()?;
        serde_json::to_string(self).map_err(|e| e.to_string())
    }

    /// What does not depend on the cluster.
    pub fn valid(&self) -> Result<(), String> {
        if self.rules.len() > MAX_RULES {
            return Err(format!("at most {MAX_RULES} rules"));
        }
        self.rules.iter().try_for_each(Rule::valid)?;
        let (mut ids, mut names) = (BTreeSet::new(), BTreeSet::new());
        if let Some(r) = self.rules.iter().find(|r| !ids.insert(&r.id) || !names.insert(r.name.to_lowercase())) {
            return Err(format!("there is already a rule called “{}”", r.name));
        }
        let size = serde_json::to_string(self).map_or(usize::MAX, |t| t.len());
        if size > MAX_BYTES {
            return Err(format!("the rules take {} KiB, and all of them together may take {}: fewer machines have to be named", size.div_ceil(1024), MAX_BYTES >> 10));
        }
        Ok(())
    }

    /// The rules that `who` on `node` would go against.
    pub fn against<'a>(&'a self, who: &str, node: u64, at: At) -> Vec<&'a Rule> {
        self.rules.iter().filter(|r| r.against(who, node, at)).collect()
    }

    /// Why a machine may stay off rather than start on `node`. That it must be with others is never a
    /// reason for that: both of them running apart is better than one of them off.
    pub fn forbids(&self, who: &str, node: u64, at: At) -> Option<&Rule> {
        self.rules.iter().find(|r| r.must && r.kind != Kind::Together && r.against(who, node, at))
    }

    /// How far everything is from being met. A rule that must be met counts more than all the preferences.
    pub fn distance(&self, at: At) -> u64 {
        self.rules.iter().map(|r| r.distance(at) * if r.must { MUST } else { 1 }).sum()
    }

    /// The part of `distance` of the rules that must be met.
    pub fn must_of(distance: u64) -> u64 {
        distance / MUST
    }

    /// Those that have to be on one node with `who`, itself included. With `must`, not those that only prefer it.
    pub fn company<'a>(&'a self, who: &'a str, must: bool) -> BTreeSet<&'a str> {
        let (mut all, mut next) = (BTreeSet::from([who]), vec![who]);
        while let Some(m) = next.pop() {
            for r in self.rules.iter().filter(|r| r.kind == Kind::Together && (r.must || !must) && r.machines.contains_key(m)) {
                next.extend(r.machines.keys().map(String::as_str).filter(|o| all.insert(o)));
            }
        }
        all
    }

    /// Whether some way of placing the machines meets every rule that must be met, with these nodes. It may take
    /// a moment: only for whoever writes them, never for whoever has to start a machine.
    pub fn verdict(&self, nodes: &BTreeSet<u64>) -> Verdict {
        let must: Vec<&Rule> = self.rules.iter().filter(|r| r.must).collect();
        match possible(&must, nodes, &mut EFFORT.clone()) {
            Some(true) => Verdict::Possible,
            None => Verdict::Unknown,
            Some(false) => {
                let mut left = EFFORT;
                // Often one is enough, and that is cheap to see.
                let alone = must.iter().find(|r| possible(&[**r], nodes, &mut left) == Some(false)).copied();
                let mut core = alone.map_or(must, |r| vec![r]);
                // What is still impossible without some rules does not need them to be explained. Many at once first.
                let mut size = core.len() / 2;
                while size > 0 {
                    let mut i = 0;
                    while i < core.len() {
                        let end = (i + size).min(core.len());
                        let rest = [&core[..i], &core[end..]].concat();
                        if possible(&rest, nodes, &mut left) == Some(false) { core = rest } else { i = end }
                    }
                    size /= 2;
                }
                Verdict::Impossible(core.iter().map(|r| r.name.clone()).collect())
            }
        }
    }
}

/// `None` if it gave up.
fn possible(rules: &[&Rule], nodes: &BTreeSet<u64>, left: &mut usize) -> Option<bool> {
    // Those that go together are one thing to place.
    let mut index = BTreeMap::<&str, usize>::new();
    for m in rules.iter().flat_map(|r| r.machines.keys()) {
        let n = index.len();
        index.entry(m).or_insert(n);
    }
    let mut up: Vec<usize> = (0..index.len()).collect();
    fn top(up: &mut [usize], mut i: usize) -> usize {
        while up[i] != i {
            up[i] = up[up[i]];
            i = up[i];
        }
        i
    }
    for r in rules.iter().filter(|r| r.kind == Kind::Together) {
        let mut members = r.machines.keys().map(|m| index[m.as_str()]);
        let Some(first) = members.next() else { continue };
        for m in members {
            let (a, b) = (top(&mut up, first), top(&mut up, m));
            up[b] = a;
        }
    }
    let nodes: Vec<u64> = nodes.iter().copied().collect();
    let mut s = Search { free: vec![vec![0; nodes.len()]; index.len()], options: vec![nodes.len(); index.len()], apart: vec![BTreeSet::new(); index.len()], placed: vec![false; index.len()] };
    for r in rules {
        let members: Vec<usize> = r.machines.keys().map(|m| top(&mut up, index[m.as_str()])).collect();
        *left = left.checked_sub(members.len() * nodes.len().max(1))?;
        match r.kind {
            Kind::Together => {}
            Kind::Only | Kind::Never => {
                let bad = (0..nodes.len()).filter(|n| r.nodes.contains(&nodes[*n]) == (r.kind == Kind::Never));
                bad.for_each(|n| members.iter().for_each(|g| s.close(*g, n)));
            }
            Kind::Apart => {
                *left = left.checked_sub(members.len() * members.len())?;
                for (i, a) in members.iter().enumerate() {
                    for b in &members[i + 1..] {
                        if a == b {
                            return Some(false);
                        }
                        s.apart[*a].insert(*b);
                        s.apart[*b].insert(*a);
                    }
                }
            }
        }
    }
    let groups: BTreeSet<usize> = (0..index.len()).map(|i| top(&mut up, i)).collect();
    if groups.iter().any(|g| s.options[*g] == 0) {
        return Some(false);
    }
    // More machines than nodes for them is seen at once, and trying every way would take for ever.
    for r in rules.iter().filter(|r| r.kind == Kind::Apart) {
        let members: Vec<usize> = r.machines.keys().map(|m| top(&mut up, index[m.as_str()])).collect();
        if !s.one_each(&members, left)? {
            return Some(false);
        }
    }
    // Each lot that shares no rule with the others, on its own. One that is in no "apart" has its node already.
    let mut seen = BTreeSet::new();
    for g in groups {
        let (mut lot, mut next) = (vec![], vec![g]);
        while let Some(x) = next.pop() {
            if !s.apart[x].is_empty() && seen.insert(x) {
                lot.push(x);
                next.extend(&s.apart[x]);
            }
        }
        if !lot.is_empty() && !s.place(&lot, lot.len(), left)? {
            return Some(false);
        }
    }
    Some(true)
}

struct Search {
    /// For each group and node, how many reasons there are against it.
    free: Vec<Vec<u32>>,
    /// Nodes without any.
    options: Vec<usize>,
    apart: Vec<BTreeSet<usize>>,
    placed: Vec<bool>,
}

impl Search {
    fn close(&mut self, g: usize, n: usize) {
        self.options[g] -= usize::from(self.free[g][n] == 0);
        self.free[g][n] += 1;
    }

    fn open(&mut self, g: usize, n: usize) {
        self.free[g][n] -= 1;
        self.options[g] += usize::from(self.free[g][n] == 0);
    }

    /// Whether each of them can have a node of its own.
    fn one_each(&self, members: &[usize], left: &mut usize) -> Option<bool> {
        fn give(s: &Search, g: usize, of: &mut [Option<usize>], tried: &mut [bool], left: &mut usize) -> Option<bool> {
            *left = left.checked_sub(of.len())?;
            // Without moving anybody, if it can be: almost always, and moving all of them each time is what takes long.
            if let Some(n) = (0..of.len()).find(|n| s.free[g][*n] == 0 && of[*n].is_none()) {
                of[n] = Some(g);
                return Some(true);
            }
            for n in 0..of.len() {
                if s.free[g][n] == 0 && !std::mem::replace(&mut tried[n], true) {
                    let free = match of[n] {
                        Some(o) => give(s, o, of, tried, left)?,
                        None => true,
                    };
                    if free {
                        of[n] = Some(g);
                        return Some(true);
                    }
                }
            }
            Some(false)
        }
        let n = self.free.first().map_or(0, Vec::len);
        let mut of = vec![None; n];
        for g in members {
            if !give(self, *g, &mut of, &mut vec![false; n], left)? {
                return Some(false);
            }
        }
        Some(true)
    }

    /// The most constrained first.
    fn place(&mut self, lot: &[usize], still: usize, left: &mut usize) -> Option<bool> {
        if still == 0 {
            return Some(true);
        }
        *left = left.checked_sub(lot.len())?;
        let g = *lot.iter().filter(|g| !self.placed[**g]).min_by_key(|g| (self.options[**g], std::cmp::Reverse(self.apart[**g].len())))?;
        let others: Vec<usize> = self.apart[g].iter().copied().filter(|o| !self.placed[*o]).collect();
        self.placed[g] = true;
        for n in 0..self.free[g].len() {
            if self.free[g][n] > 0 {
                continue;
            }
            *left = left.checked_sub(others.len() + 1)?;
            others.iter().for_each(|o| self.close(*o, n));
            if others.iter().all(|o| self.options[*o] > 0) && self.place(lot, still - 1, left)? {
                return Some(true);
            }
            others.iter().for_each(|o| self.open(*o, n));
        }
        self.placed[g] = false;
        Some(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Kind::*;

    fn rule(name: &str, kind: Kind, must: bool, machines: &[&str], nodes: &[u64]) -> Rule {
        Rule { id: name.into(), name: name.into(), kind, must, machines: machines.iter().map(|m| (m.to_string(), m.to_uppercase())).collect(), nodes: nodes.iter().copied().collect() }
    }

    fn book(rules: Vec<Rule>) -> Book {
        Book { rules }
    }

    #[test]
    fn each_kind_says_who_goes_against_it() {
        let places = BTreeMap::from([("a", 1), ("b", 1), ("c", 2)]);
        let at = |m: &str| places.get(m).copied();
        let b = book(vec![rule("t", Together, true, &["a", "b", "c"], &[]), rule("s", Apart, false, &["a", "b"], &[]), rule("o", Only, true, &["c", "gone"], &[1]), rule("n", Never, true, &["a"], &[2])]);
        assert_eq!(b.rules.iter().map(|r| r.unmet(&at)).collect::<Vec<_>>(), [vec!["c"], vec!["a", "b"], vec!["c"], vec![]]);
        assert_eq!((b.distance(&at), Book::must_of(b.distance(&at))), (2 * MUST + 1, 2));
        assert_eq!(b.against("c", 1, &at).len(), 0);
        assert_eq!(b.against("a", 2, &at).iter().map(|r| &r.id[..]).collect::<Vec<_>>(), ["t", "n"]);
        // Being together never keeps a machine off, even if it must be.
        assert_eq!(b.forbids("a", 3, &at), None);
        assert_eq!(b.forbids("a", 2, &at).map(|r| &r.id[..]), Some("n"));
        assert_eq!(b.company("a", true), ["a", "b", "c"].into());
        // One that no rule names.
        assert!(b.against("other", 1, &at).is_empty());
    }

    #[test]
    fn what_cannot_be_is_said_with_the_rules_that_clash() {
        let nodes = BTreeSet::from([1, 2, 3]);
        let says = |r: Vec<Rule>| book(r).verdict(&nodes);
        let clash = |names: &[&str]| Verdict::Impossible(names.iter().map(|n| n.to_string()).collect());
        assert_eq!(says(vec![rule("x", Apart, true, &["a", "b", "c"], &[])]), Verdict::Possible);
        assert_eq!(says(vec![rule("x", Apart, true, &["a", "b", "c", "d"], &[]), rule("y", Only, true, &["a"], &[1])]), clash(&["x"]));
        assert_eq!(says(vec![rule("x", Together, true, &["a", "b"], &[]), rule("z", Never, true, &["q"], &[1]), rule("y", Together, true, &["b", "c"], &[]), rule("w", Apart, true, &["a", "c"], &[])]), clash(&["x", "y", "w"]));
        assert_eq!(says(vec![rule("x", Only, true, &["a", "b"], &[1]), rule("y", Apart, true, &["a", "b"], &[])]), clash(&["x", "y"]));
        assert_eq!(says(vec![rule("x", Only, true, &["a"], &[1]), rule("y", Never, true, &["a"], &[1])]), clash(&["x", "y"]));
        // A node that is no longer there.
        assert_eq!(says(vec![rule("x", Only, true, &["a"], &[9])]), clash(&["x"]));
        // Preferences never clash.
        assert_eq!(says(vec![rule("x", Only, false, &["a"], &[1]), rule("y", Never, false, &["a"], &[1])]), Verdict::Possible);
    }

    #[test]
    fn it_agrees_with_trying_every_way() {
        let mut seed = 7u64;
        let mut roll = |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        let names = ["a", "b", "c", "d", "e"];
        let (mut yes, mut no) = (0, 0);
        for _ in 0..3000 {
            let rules = (0..1 + roll(5)).map(|i| {
                let kind = [Together, Apart, Only, Never][roll(4) as usize];
                let mut who: Vec<&str> = names.iter().copied().filter(|_| roll(2) == 0).collect();
                if who.len() < 2 {
                    who = vec!["a", "b"];
                }
                let nodes = if matches!(kind, Only | Never) { vec![1 + roll(3)] } else { vec![] };
                rule(&format!("r{i}"), kind, true, &who, &nodes)
            });
            let b = book(rules.collect());
            assert_eq!(b.valid(), Ok(()));
            let any = (0..3u64.pow(5)).any(|c| {
                let at = |m: &str| names.iter().position(|n| *n == m).map(|i| c / 3u64.pow(i as u32) % 3 + 1);
                b.distance(&at) == 0
            });
            match b.verdict(&[1, 2, 3].into()) {
                Verdict::Possible => assert!(any, "{b:?}"),
                Verdict::Impossible(_) => assert!(!any, "{b:?}"),
                Verdict::Unknown => panic!("too small to give up"),
            }
            if any { yes += 1 } else { no += 1 }
        }
        assert!(yes > 300 && no > 300, "{yes} {no}");
    }

    #[test]
    fn what_makes_no_sense_is_refused() {
        for (bad, why) in [
            (vec![rule("x", Apart, true, &["a"], &[])], "between 2"),
            (vec![rule("x", Only, true, &["a"], &[])], "at least one node"),
            (vec![rule("x", Together, true, &["a", "b"], &[1])], "not about nodes"),
            (vec![rule("", Apart, true, &["a", "b"], &[])], "needs a name"),
            (vec![rule("x", Apart, true, &["a", "b"], &[]), rule("x", Apart, true, &["a", "b"], &[])], "already"),
        ] {
            assert!(book(bad).valid().unwrap_err().contains(why), "{why}");
        }
        assert!(Book::read(r#"{"rules":[{"id":"x","later":1}]}"#).is_err());
        // What was not written by us is not trusted either.
        assert!(Book::read(r#"{"rules":[{"id":"x","name":"x","kind":"together","must":true,"machines":{}}]}"#).is_err());
        for bad in ["a\nb", "a\u{85}b"] {
            assert!(book(vec![rule(bad, Apart, true, &["a", "b"], &[])]).write().is_err());
            let mut b = book(vec![rule("x", Apart, true, &["a", "b"], &[])]);
            b.rules[0].machines.insert("c".into(), bad.into());
            assert!(b.write().is_err());
        }
    }

    /// As many machines as fit in the record, in rules of `size` that share some of them.
    fn largest(kind: Kind, size: usize, share: usize) -> Book {
        let mut b = Book::default();
        loop {
            let i = b.rules.len();
            let names: Vec<String> = (i * (size - share)..).take(size).map(|m| format!("{m:036}")).collect();
            let mut r = rule(&format!("r{i}"), kind, true, &names.iter().map(String::as_str).collect::<Vec<_>>(), &[]);
            r.machines.values_mut().for_each(|n| *n = "m".into());
            b.rules.push(r);
            if b.valid().is_err() {
                b.rules.pop();
                return b;
            }
        }
    }

    #[test]
    fn what_does_not_fit_in_a_record_is_refused_and_the_largest_is_judged_soon() {
        let mut b = largest(Apart, 64, 0);
        assert!(b.write().unwrap().len() <= 60 << 10);
        b.rules.push(Rule { id: "last".into(), name: "last".into(), ..b.rules[0].clone() });
        assert!(b.valid().unwrap_err().contains("60"));
        let nodes = |n: u64| (1..=n).collect::<BTreeSet<_>>();
        let mut slowest = std::time::Duration::ZERO;
        for (book, n, want) in [
            (largest(Apart, 64, 0), 64, Some(true)), (largest(Apart, 64, 32), 64, Some(true)), (largest(Apart, 64, 1), 63, Some(false)),
            (largest(Apart, 12, 6), 11, Some(false)), (largest(Apart, 13, 6), 13, Some(true)), (largest(Together, 64, 1), 64, Some(true)), (largest(Apart, 2, 1), 2, Some(true)),
        ] {
            let start = std::time::Instant::now();
            let v = book.verdict(&nodes(n));
            slowest = slowest.max(start.elapsed());
            println!("{} rules, {n} nodes: {:?}, {v:?}", book.rules.len(), start.elapsed());
            match want {
                Some(true) => assert_eq!(v, Verdict::Possible),
                // One is enough to see it.
                _ => assert!(matches!(&v, Verdict::Impossible(l) if l.len() == 1), "{v:?}"),
            }
        }
        // Worst of all, what takes for ever to find: each pair of a ring of rules, with too few nodes.
        let mut b = largest(Apart, 20, 10);
        for (i, r) in b.rules.clone().iter().enumerate().take(40) {
            let first = r.machines.keys().next().unwrap().clone();
            b.rules.push(Rule { id: format!("n{i}"), name: format!("n{i}"), kind: Never, machines: [(first, "m".to_string())].into(), nodes: nodes(18), ..r.clone() });
        }
        while b.valid().is_err() {
            b.rules.remove(0);
        }
        let start = std::time::Instant::now();
        println!("{} rules: {:?}, {:?}", b.rules.len(), b.verdict(&nodes(20)), start.elapsed());
        assert!(slowest.max(start.elapsed()) < std::time::Duration::from_secs(10), "{slowest:?}");
    }
}
