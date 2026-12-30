// Own
//! What each order takes and gives, from the tables in `orders`, as data that is only in the file of the program. A table is written like this:
//!
//! ```text
//! # A remark. A line that begins with a space goes on with the one before.
//! order NAME TYPE -> TYPE at-once early and-more is MARK... only ARCHITECTURE...
//! event NAME TYPE
//! Name = TYPE
//! ```
//!
//! All but the name may be left out. `at-once`: it may be given out of its turn. `early`: also before the machine is made. `and-more`: it takes others that are not here, as a device does with its properties. `is`: `deprecated`, `unstable` or a word that says what it can do.
//! `only`: the others do not have it; the same order may be there twice, each one for its own.
//!
//! A type is `str`, `bool`, `number`, `null`, `any`, `int` (of 64 bits with a sign), `u8` to `u64`, `i16`, `i32`, a name of the tables, or
//!
//! | | |
//! |---|---|
//! | `[TYPE]` | A list |
//! | `(one two@deprecated)` | One of these words |
//! | `<TYPE \| TYPE>` | The one that fits with what comes |
//! | `{ a: TYPE, b?: TYPE@unstable, by a (one TYPE, two TYPE) }` | An object; `?` may be left out; and what else it has with each word of `a` |
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write;
use std::path::Path;

struct Reader<'a> {
    words: Vec<&'a str>,
    at: usize,
    made: &'a mut Made,
}

#[derive(Default)]
struct Made {
    /// The statics of the types that have no name, by what they are.
    known: HashMap<String, usize>,
    out: String,
}

/// Each sign, and each word.
fn cut(text: &str) -> Vec<&str> {
    let word = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-');
    let mut out = Vec::new();
    let mut rest = text.trim_start();
    while let Some(first) = rest.chars().next() {
        let len = if rest.starts_with("->") {
            2
        } else if word(first) {
            rest.find(|c| !word(c)).unwrap_or(rest.len())
        } else {
            1
        };
        out.push(&rest[..len]);
        rest = rest[len..].trim_start();
    }
    out
}

/// The name that a type or an order has in the program.
fn upper(name: &str) -> String {
    name.to_uppercase().replace(['-', '.'], "_")
}

impl Reader<'_> {
    fn see(&self) -> &str {
        self.words.get(self.at).copied().unwrap_or("")
    }
    fn next(&mut self) -> String {
        let w = self.see().to_string();
        assert!(!w.is_empty(), "it ends too soon: {:?}", self.words);
        self.at += 1;
        w
    }
    fn is(&mut self, sign: &str) -> bool {
        let yes = self.see() == sign;
        self.at += usize::from(yes);
        yes
    }
    fn must(&mut self, sign: &str) {
        assert!(self.is(sign), "{sign} is missing before {:?}", &self.words[self.at..]);
    }
    fn marks(&mut self) -> String {
        let mut all = Vec::new();
        while self.is("@") {
            all.push(self.next());
        }
        format!("&{all:?}")
    }
    /// The same thing is there only once, and the schema knows it by its place.
    fn place(&mut self, kind: &str, what: String) -> String {
        let made = &mut *self.made;
        let next = made.known.len();
        let n = *made.known.entry(what.clone()).or_insert(next);
        if n == next {
            writeln!(made.out, "static T{n}: {kind} = {what};").unwrap();
        }
        format!("&T{n}")
    }
    fn fields(&mut self) -> String {
        let mut members = String::new();
        let mut by = "None".to_string();
        while !self.is("}") {
            let name = self.next();
            if name == "by" && !matches!(self.see(), ":" | "?") {
                let tag = self.next();
                self.must("(");
                let mut cases = String::new();
                while !self.is(")") {
                    let word = self.next();
                    let what = if self.is("{") {
                        let f = self.fields();
                        self.place("Fields", f)
                    } else {
                        format!("&N_{}", upper(&self.next()))
                    };
                    write!(cases, "({word:?}, {what}), ").unwrap();
                    self.is(",");
                }
                by = format!("Some(({tag:?}, &[{cases}]))");
            } else {
                let optional = self.is("?");
                self.must(":");
                let kind = self.kind();
                write!(members, "Member {{ name: {name:?}, kind: {kind}, optional: {optional}, is: {} }}, ", self.marks()).unwrap();
            }
            self.is(",");
        }
        format!("Fields {{ members: &[{members}], by: {by}, is: {} }}", self.marks())
    }
    fn kind(&mut self) -> String {
        match self.next().as_str() {
            "str" => "Kind::Text".into(),
            "bool" => "Kind::Yes".into(),
            "int" => "Kind::Int".into(),
            "u8" => "Kind::U8".into(),
            "u16" => "Kind::U16".into(),
            "u32" => "Kind::U32".into(),
            "u64" => "Kind::Size".into(),
            "i16" => "Kind::I16".into(),
            "i32" => "Kind::I32".into(),
            "number" => "Kind::Number".into(),
            "null" => "Kind::Null".into(),
            "any" => "Kind::Any".into(),
            "[" => {
                let of = self.kind();
                self.must("]");
                format!("Kind::List({})", self.place("Kind", of))
            }
            "(" => {
                let (mut words, mut many) = (String::new(), 0);
                while !self.is(")") {
                    let name = self.next();
                    many += 1;
                    write!(words, "Word {{ name: {name:?}, is: {} }}, ", self.marks()).unwrap();
                }
                format!("Kind::Word({})", self.place(&format!("[Word; {many}]"), format!("[{words}]")))
            }
            "<" => self.either("a value"),
            "{" => {
                let fields = self.fields();
                format!("Kind::Object({})", self.place("Fields", fields))
            }
            name => {
                assert!(name.starts_with(|c: char| c.is_ascii_uppercase()), "{name} is no type");
                // What it is is known when all have been read.
                format!("@{name}@")
            }
        }
    }
    /// The name is said when what comes fits with none.
    fn either(&mut self, name: &str) -> String {
        let mut all = vec![self.kind()];
        while self.is("|") {
            all.push(self.kind());
        }
        self.must(">");
        format!("Kind::Either({name:?}, {})", self.place(&format!("[Kind; {}]", all.len()), format!("[{}]", all.join(", "))))
    }
}

fn main() {
    println!("cargo::rerun-if-changed=orders");
    println!("cargo::rerun-if-changed=build.rs");
    let mut files: Vec<_> = std::fs::read_dir("orders").unwrap().map(|f| f.unwrap().path()).collect();
    files.sort();
    let mut made = Made::default();
    let mut names = String::new();
    let mut kinds: Vec<(String, String)> = Vec::new();
    let mut orders: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut events = String::new();
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap();
        let mut lines: Vec<String> = Vec::new();
        for l in text.lines().map(str::trim_end).filter(|l| !l.is_empty() && !l.starts_with('#')) {
            match l.strip_prefix(' ') {
                Some(more) => *lines.last_mut().unwrap() += &format!(" {}", more.trim_start()),
                None => lines.push(l.to_string()),
            }
        }
        for l in &lines {
            let mut r = Reader { words: cut(l), at: 0, made: &mut made };
            let first = r.next();
            if !matches!(first.as_str(), "order" | "event") {
                r.must("=");
                let kind = if r.is("{") {
                    let (name, fields) = (upper(&first), r.fields());
                    writeln!(names, "static N_{name}: Fields = {fields};").unwrap();
                    format!("Kind::Object(&N_{name})")
                } else if r.is("<") {
                    r.either(&first)
                } else {
                    r.kind()
                };
                assert!(kinds.iter().all(|(n, _)| *n != first), "{first} is there twice");
                kinds.push((first.clone(), kind));
                assert_eq!(r.see(), "", "after {first} in {}", file.display());
                continue;
            }
            let name = r.next();
            let has = r.see() == "{" || r.see().starts_with(|c: char| c.is_ascii_uppercase());
            let takes = if has { r.kind() } else { "Kind::NOTHING".into() };
            if first == "event" {
                assert_eq!(r.see(), "", "after {name} in {}", file.display());
                writeln!(events, "    pub static {name}: Event = Event {{ name: {name:?}, has: {takes} }};").unwrap();
                continue;
            }
            let gives = if r.is("->") { r.kind() } else { "Kind::NOTHING".into() };
            let (at_once, early, more) = (r.is("at-once"), r.is("early"), r.is("and-more"));
            let mut is = Vec::new();
            if r.is("is") {
                while !matches!(r.see(), "" | "only") {
                    is.push(r.next());
                }
            }
            let mut only = Vec::new();
            if r.is("only") {
                while r.see() != "" {
                    only.push(r.next());
                }
            }
            assert_eq!(r.see(), "", "after {name} in {}", file.display());
            orders
                .entry(name.clone())
                .or_default()
                .push(format!("Shape {{ name: {name:?}, takes: {takes}, gives: {gives}, at_once: {at_once}, early: {early}, more: {more}, is: &{is:?}, only: &{only:?} }}"));
        }
    }
    let mut out = format!("{}{names}", made.out);
    out += "/// What each order takes and gives, by its name in capitals.\npub mod orders {\n    use super::*;\n";
    for (name, shapes) in &orders {
        writeln!(out, "    pub static {}: &[Shape] = &[{}];", upper(name), shapes.join(", ")).unwrap();
    }
    writeln!(out, "    pub static ALL: &[&[Shape]] = &[{}];", orders.keys().map(|n| upper(n)).collect::<Vec<_>>().join(", ")).unwrap();
    out += "}\n/// The events, by their names.\npub mod events {\n    use super::*;\n";
    out += &events;
    writeln!(out, "    pub static ALL: &[&Event] = &[{}];", events.lines().map(|l| format!("&{}", l["    pub static ".len()..].split(':').next().unwrap())).collect::<Vec<_>>().join(", ")).unwrap();
    out += "}\n";
    // What each name is. One may be made of others.
    while out.contains('@') {
        let before = out.len();
        for (name, kind) in &kinds {
            out = out.replace(&format!("@{name}@"), kind);
        }
        assert_ne!(before, out.len(), "a name that nobody says what it is: {:?}", out.split('@').nth(1));
    }
    std::fs::write(Path::new(&std::env::var_os("OUT_DIR").unwrap()).join("orders.rs"), out).unwrap();
}
