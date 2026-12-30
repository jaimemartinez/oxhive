// Public: what a QEMU that runs answers to anybody who asks it
//! The models of the architectures that are not x86 (`others.txt`): their names, their properties, and what is said of each one to who manages it. What each one does is of its translator, which finds here by which names it is
//! asked for things, and says with [`Others::said`] what a person sees.
use std::collections::BTreeMap;

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Model {
    pub name: &'static str,
    /// The one that it is another name of.
    pub of: Option<&'static str>,
    pub old: bool,
    /// Nothing of the computer nor of the version changes it.
    pub fixed: bool,
    /// A guest that has it can go to another computer. Where it is not said it is not known.
    pub moves: bool,
    /// Besides those of every one: places in `Others::properties`.
    has: Vec<usize>,
}

/// What a person can give to one, `-cpu NAME,PROPERTY=VALUE`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Property {
    pub name: &'static str,
    /// `bool`, `uint32`, `string`... as the program says it.
    pub kind: &'static str,
    /// What it has if nobody gives it, when that is said.
    pub has: Option<&'static str>,
}

/// What a property of a model has.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Has {
    Yes(bool),
    /// A number or a word.
    Text(&'static str),
}
/// What is said of a model.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Said {
    /// The name that it is told by, if it is not its own: the one that it is built on.
    pub name: Option<&'static str>,
    pub has: BTreeMap<&'static str, Has>,
}
/// The two ways of `query-cpu-model-expansion`.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum How {
    Full,
    Static,
}

pub struct Others {
    /// What the name of its type ends in.
    pub ending: &'static str,
    /// It answers to `query-cpu-definitions`.
    pub told: bool,
    /// The ways in which it answers to `query-cpu-model-expansion`.
    pub ways: Vec<How>,
    pub models: Vec<Model>,
    properties: Vec<Property>,
    /// Those of every model: the first ones.
    common: usize,
    said: BTreeMap<(How, &'static str), Said>,
}

/// Those of an architecture, by the name that `query-target` gives it. `None` for x86, that has its own, and for one that there is not.
pub fn others(architecture: &str) -> Option<Others> {
    let text = include_str!("others.txt");
    let mut lines = text.lines().skip_while(|l| !l.strip_prefix("@ ").is_some_and(|l| l.split(" | ").next().unwrap_or("").split(' ').any(|a| a == architecture)));
    let mut head = lines.next()?.split(" |").skip(1).map(str::trim);
    let ending = head.next()?;
    let words: Vec<&str> = head.next()?.split_whitespace().collect();
    let mut out = Others { ending, told: words.contains(&"told"), ways: Vec::new(), models: Vec::new(), properties: Vec::new(), common: 0, said: BTreeMap::new() };
    out.ways = [("full", How::Full), ("static", How::Static)].into_iter().filter(|w| words.contains(&w.0)).map(|w| w.1).collect();
    // What the lines without a head go on with.
    let mut now = Part::Names;
    for line in lines.take_while(|l| !l.starts_with('@')) {
        let mut words = line;
        if !line.starts_with(' ') {
            let (head, rest) = line.split_once(" :").unwrap_or((line, ""));
            words = rest;
            let (kind, name) = head.split_once(' ').unwrap_or((head, ""));
            now = match kind {
                ":" => Part::Properties(name),
                "full" => Part::Said(How::Full, name),
                _ => Part::Said(How::Static, name),
            };
        }
        out.read(now, words);
    }
    Some(out)
}

#[derive(Clone, Copy)]
enum Part {
    Names,
    /// Of which ones, or `all`.
    Properties(&'static str),
    Said(How, &'static str),
}

impl Others {
    fn read(&mut self, part: Part, line: &'static str) {
        let mut words = line.split_whitespace();
        match part {
            Part::Names => self.models.extend(words.map(|word| {
                let name = word.trim_end_matches(['!', '*', '~']);
                let marks = &word[name.len()..];
                let (name, of) = name.split_once('=').map_or((name, None), |(n, of)| (n, Some(of)));
                Model { name, of, old: marks.contains('!'), fixed: marks.contains('*'), moves: !marks.contains('~'), has: Vec::new() }
            })),
            Part::Properties(whose) => {
                let first = self.properties.len();
                self.properties.extend(words.filter_map(|w| {
                    let (name, rest) = w.split_once('/')?;
                    let (kind, has) = rest.split_once('=').map_or((rest, None), |(k, h)| (k, Some(h)));
                    Some(Property { name, kind, has })
                }));
                if whose == "all" {
                    self.common = self.properties.len();
                    return;
                }
                let new = first..self.properties.len();
                self.models.iter_mut().filter(|m| whose.split(' ').any(|w| w == m.name)).for_each(|m| m.has.extend(new.clone()));
            }
            Part::Said(how, name) => {
                let mut said = self.said.remove(&(how, name)).unwrap_or_default();
                while let Some(word) = words.next() {
                    match word.split_at(1) {
                        ("<", _) => said.has = words.next().and_then(|of| self.said.get(&(how, of))).map(|s| s.has.clone()).unwrap_or_default(),
                        ("^", gone) => drop(said.has.remove(gone)),
                        ("*", of) => said.name = Some(of.trim_start_matches('=')),
                        ("-", off) => drop(said.has.insert(off, Has::Yes(false))),
                        _ => {
                            let (name, has) = word.split_once('=').map_or((word, Has::Yes(true)), |(n, v)| (n, Has::Text(v)));
                            said.has.insert(name, has);
                        }
                    }
                }
                self.said.insert((how, name), said);
            }
        }
    }
    /// The one with that name, or the one that it is another name of.
    pub fn model(&self, name: &str) -> Option<&Model> {
        let one = self.models.iter().find(|m| m.name == name)?;
        one.of.map_or(Some(one), |of| self.models.iter().find(|m| m.name == of))
    }
    /// What can be given to it.
    pub fn properties<'a>(&'a self, model: &'a Model) -> impl Iterator<Item = &'a Property> {
        self.properties[..self.common].iter().chain(model.has.iter().map(|n| &self.properties[*n]))
    }
    /// What is said of it if nobody changes anything.
    pub fn said(&self, how: How, name: &str) -> Option<&Said> {
        self.said.iter().find(|((h, n), _)| *h == how && *n == name).map(|s| s.1)
    }
    /// The first thing that is asked of a model and that it does not have, in the words of the program.
    pub fn wrong(&self, model: &Model, name: &str) -> Option<String> {
        (!self.properties(model).any(|p| p.name == name)).then(|| format!("Property '{}{}.{name}' not found", model.name, self.ending))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [&str; 27] = [
        "aarch64", "alpha", "arm", "avr", "hppa", "loongarch64", "m68k", "microblaze", "microblazeel", "mips", "mips64", "mips64el", "mipsel", "or1k", "ppc", "ppc64", "riscv32", "riscv64", "rx", "s390x", "sh4", "sh4eb",
        "sparc", "sparc64", "tricore", "xtensa", "xtensaeb",
    ];

    /// The program that the table comes from answers with an error to what these have: it says that their extensions do not go together.
    const UNSAID: [&str; 5] = ["rv64", "rv64e", "rva22s64", "rva23s64", "tt-ascalon"];

    #[test]
    fn every_architecture_is_read_whole() {
        assert!(others("x86_64").is_none() && others("").is_none());
        for a in ALL {
            let o = others(a).unwrap();
            assert!(!o.models.is_empty(), "{a}");
            for m in &o.models {
                // Each name is there once, and one that is of another is of one that is there.
                assert_eq!(o.models.iter().filter(|n| n.name == m.name).count(), 1, "{a} {}", m.name);
                assert!(m.of.is_none_or(|of| o.models.iter().any(|n| n.name == of)), "{a} {}", m.name);
                for how in &o.ways {
                    // What is said of one can be given to it. RISC-V says also names of several extensions together, that are not its properties.
                    let Some(said) = o.said(*how, m.name) else {
                        assert!(a == "riscv64" && UNSAID.contains(&m.name), "{a} {}", m.name);
                        continue;
                    };
                    assert!(a != "riscv64" || !UNSAID.contains(&m.name), "{a} {}: it is said now", m.name);
                    assert!(said.name.is_none_or(|n| o.model(n).is_some()), "{a} {}", m.name);
                    for p in said.has.keys().filter(|_| !a.starts_with("riscv")) {
                        assert_eq!(o.wrong(m, p), None, "{a} {}", m.name);
                    }
                }
            }
        }
    }

    #[test]
    fn what_is_said_of_some() {
        let arm = others("aarch64").unwrap();
        let fx = arm.said(How::Full, "a64fx").unwrap();
        assert_eq!((fx.has["sve512"], fx.has["sve2048"], fx.has.contains_key("pauth")), (Has::Yes(true), Has::Yes(false), false));
        let a710 = arm.said(How::Full, "cortex-a710").unwrap();
        assert_eq!((a710.has["sve256"], a710.has["pauth"], a710.has["sve1024"]), (Has::Yes(false), Has::Yes(true), Has::Yes(false)));
        assert_eq!(arm.wrong(arm.model("cortex-a57").unwrap(), "sve").unwrap(), "Property 'cortex-a57-arm-cpu.sve' not found");
        let ppc = others("ppc64").unwrap();
        assert_eq!((ppc.model("405").unwrap().name, ppc.ending, ppc.told), ("405d4", "-powerpc64-cpu", true));
        let z = others("s390x").unwrap();
        assert!(z.model("gen15a-base").unwrap().fixed && !z.model("max").unwrap().moves);
        assert_eq!(z.said(How::Static, "gen15a").unwrap().name, Some("gen15a-base"));
    }
}
