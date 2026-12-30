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
//!
//! Nothing in what comes out has an address inside: a name is a place in one text, and a type a place in its table. With addresses each machine would write in all of it when it starts, and have its own
//! copy; so it is in the file only, and shared by all.
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write;
use std::path::Path;

/// A type as it is written.
#[derive(Clone, PartialEq)]
enum Kind {
    /// As it is called in the program.
    Plain(&'static str),
    Words(Vec<(String, Vec<String>)>),
    List(Box<Kind>),
    /// Its place among the objects.
    Object(usize),
    Either(String, Vec<Kind>),
    /// What it is is known when all have been read.
    Named(String),
}

#[derive(Default, PartialEq)]
struct Fields {
    members: Vec<(String, Kind, bool, Vec<String>)>,
    by: Option<(String, Vec<(String, Kind)>)>,
    is: Vec<String>,
}

struct Shape {
    takes: Kind,
    gives: Kind,
    at_once: bool,
    early: bool,
    more: bool,
    is: Vec<String>,
    only: Vec<String>,
}

#[derive(Default)]
struct Read {
    /// The first has nothing.
    objects: Vec<Fields>,
    named: BTreeMap<String, Kind>,
    orders: BTreeMap<String, Vec<Shape>>,
    events: Vec<(String, Kind)>,
}

struct Reader<'a> {
    words: Vec<&'a str>,
    at: usize,
    objects: &'a mut Vec<Fields>,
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
    fn marks(&mut self) -> Vec<String> {
        let mut all = Vec::new();
        while self.is("@") {
            all.push(self.next());
        }
        all
    }
    /// After its first bracket. Those that are the same are there only once.
    fn object(&mut self) -> Kind {
        let f = self.fields();
        Kind::Object(self.objects.iter().position(|o| *o == f).unwrap_or_else(|| {
            self.objects.push(f);
            self.objects.len() - 1
        }))
    }
    fn fields(&mut self) -> Fields {
        let mut f = Fields::default();
        while !self.is("}") {
            let name = self.next();
            if name == "by" && !matches!(self.see(), ":" | "?") {
                let tag = self.next();
                self.must("(");
                let mut cases = Vec::new();
                while !self.is(")") {
                    let word = self.next();
                    let what = if self.is("{") { self.object() } else { Kind::Named(self.next()) };
                    cases.push((word, what));
                    self.is(",");
                }
                f.by = Some((tag, cases));
            } else {
                let optional = self.is("?");
                self.must(":");
                let kind = self.kind();
                f.members.push((name, kind, optional, self.marks()));
            }
            self.is(",");
        }
        f.is = self.marks();
        f
    }
    fn kind(&mut self) -> Kind {
        Kind::Plain(match self.next().as_str() {
            "str" => "Text",
            "bool" => "Yes",
            "int" => "Int",
            "u8" => "U8",
            "u16" => "U16",
            "u32" => "U32",
            "u64" => "Size",
            "i16" => "I16",
            "i32" => "I32",
            "number" => "Number",
            "null" => "Null",
            "any" => "Any",
            "[" => {
                let of = self.kind();
                self.must("]");
                return Kind::List(of.into());
            }
            "(" => {
                let mut words = Vec::new();
                while !self.is(")") {
                    let name = self.next();
                    words.push((name, self.marks()));
                }
                return Kind::Words(words);
            }
            "<" => return self.either("a value"),
            "{" => return self.object(),
            name => {
                assert!(name.starts_with(|c: char| c.is_ascii_uppercase()), "{name} is no type");
                return Kind::Named(name.into());
            }
        })
    }
    /// The name is said when what comes fits with none.
    fn either(&mut self, name: &str) -> Kind {
        let mut all = vec![self.kind()];
        while self.is("|") {
            all.push(self.kind());
        }
        self.must(">");
        Kind::Either(name.into(), all)
    }
    fn rest(&mut self) -> Vec<String> {
        let mut all = Vec::new();
        while !matches!(self.see(), "" | "only") {
            all.push(self.next());
        }
        all
    }
}

impl Read {
    fn file(&mut self, file: &Path) {
        let text = std::fs::read_to_string(file).unwrap();
        let mut lines: Vec<String> = Vec::new();
        for l in text.lines().map(str::trim_end).filter(|l| !l.is_empty() && !l.starts_with('#')) {
            match l.strip_prefix(' ') {
                Some(more) => *lines.last_mut().unwrap() += &format!(" {}", more.trim_start()),
                None => lines.push(l.to_string()),
            }
        }
        for l in &lines {
            let mut r = Reader { words: cut(l), at: 0, objects: &mut self.objects };
            let first = r.next();
            if !matches!(first.as_str(), "order" | "event") {
                r.must("=");
                let kind = if r.is("{") {
                    // One with a name is apart, also if another has the same.
                    let f = r.fields();
                    r.objects.push(f);
                    Kind::Object(r.objects.len() - 1)
                } else if r.is("<") {
                    r.either(&first)
                } else {
                    r.kind()
                };
                assert_eq!(r.see(), "", "after {first} in {}", file.display());
                assert!(self.named.insert(first.clone(), kind).is_none(), "{first} is there twice");
                continue;
            }
            let name = r.next();
            let has = r.see() == "{" || r.see().starts_with(|c: char| c.is_ascii_uppercase());
            let takes = if has { r.kind() } else { Kind::Object(0) };
            if first == "event" {
                assert_eq!(r.see(), "", "after {name} in {}", file.display());
                self.events.push((name, takes));
                continue;
            }
            let gives = if r.is("->") { r.kind() } else { Kind::Object(0) };
            let (at_once, early, more) = (r.is("at-once"), r.is("early"), r.is("and-more"));
            let is = if r.is("is") { r.rest() } else { Vec::new() };
            let only = if r.is("only") { r.rest() } else { Vec::new() };
            assert_eq!(r.see(), "", "after {name} in {}", file.display());
            self.orders.entry(name).or_default().push(Shape { takes, gives, at_once, early, more, is, only });
        }
    }
}

/// Things of one type, one after another. Several lists may be the same piece.
#[derive(Default)]
struct Table {
    all: Vec<String>,
    known: HashMap<Vec<String>, usize>,
}

impl Table {
    fn put(&mut self, some: Vec<String>) -> String {
        if some.is_empty() {
            return "List::new(0, 0)".into();
        }
        let len = some.len();
        let at = *self.known.entry(some).or_insert_with_key(|some| {
            self.all.extend_from_slice(some);
            self.all.len() - len
        });
        format!("List::new({at}, {len})")
    }
    fn write(&self, out: &mut String, name: &str, of: &str) {
        writeln!(out, "static {name}: [{of}; {}] = [{}];", self.all.len(), self.all.join(", ")).unwrap();
    }
}

struct Made<'a> {
    named: &'a BTreeMap<String, Kind>,
    names: String,
    marks: Table,
    words: Table,
    kinds: Table,
    members: Table,
    cases: Table,
}

impl Made<'_> {
    fn name(&mut self, name: &str) -> String {
        let at = self.names.find(name).unwrap_or_else(|| {
            self.names += name;
            self.names.len() - name.len()
        });
        format!("Name::new({at}, {})", name.len())
    }
    fn marks(&mut self, all: &[String]) -> String {
        let all = all.iter().map(|n| self.name(n)).collect();
        self.marks.put(all)
    }
    fn object<'k>(&'k self, mut kind: &'k Kind) -> String {
        while let Kind::Named(n) = kind {
            kind = &self.named[n];
        }
        let Kind::Object(n) = kind else { panic!("what is added to an object is not one") };
        format!("Fields({n})")
    }
    fn kind(&mut self, kind: &Kind) -> String {
        match kind {
            Kind::Plain(name) => format!("Kind::{name}"),
            Kind::Words(all) => {
                let all = all.iter().map(|(n, is)| format!("Word {{ name: {}, is: {} }}", self.name(n), self.marks(is))).collect();
                format!("Kind::Word({})", self.words.put(all))
            }
            Kind::List(of) => {
                let of = self.kind(of);
                format!("Kind::List(One({}))", self.kinds.put(vec![of]))
            }
            Kind::Object(_) => format!("Kind::Object({})", self.object(kind)),
            Kind::Either(name, all) => {
                let all = all.iter().map(|k| self.kind(k)).collect();
                format!("Kind::Either({}, {})", self.name(name), self.kinds.put(all))
            }
            Kind::Named(name) => {
                let named = self.named;
                self.kind(named.get(name).unwrap_or_else(|| panic!("nobody says what {name} is")))
            }
        }
    }
    fn fields(&mut self, f: &Fields) -> String {
        let members = f.members.iter().map(|(name, kind, optional, is)| format!("Member {{ name: {}, kind: {}, optional: {optional}, is: {} }}", self.name(name), self.kind(kind), self.marks(is))).collect();
        let by = f.by.as_ref().map_or("None".into(), |(tag, cases)| {
            let cases = cases.iter().map(|(word, what)| format!("({}, {})", self.name(word), self.object(what))).collect();
            format!("Some(({}, {}))", self.name(tag), self.cases.put(cases))
        });
        format!("Has {{ members: {}, by: {by}, is: {} }}", self.members.put(members), self.marks(&f.is))
    }
}

fn write(read: &Read, to: &str) {
    let mut made = Made { named: &read.named, names: String::new(), marks: Table::default(), words: Table::default(), kinds: Table::default(), members: Table::default(), cases: Table::default() };
    let objects: Vec<String> = read.objects.iter().map(|f| made.fields(f)).collect();
    let mut shapes = Table::default();
    let mut orders = String::new();
    for (name, all) in &read.orders {
        let all = all.iter().map(|s| {
            let (takes, gives, is, only) = (made.kind(&s.takes), made.kind(&s.gives), made.marks(&s.is), made.marks(&s.only));
            let Shape { at_once, early, more, .. } = s;
            format!("Shape {{ name: {}, takes: {takes}, gives: {gives}, at_once: {at_once}, early: {early}, more: {more}, is: {is}, only: {only} }}", made.name(name))
        });
        let all = shapes.put(all.collect());
        writeln!(orders, "    pub const {}: List<Shape> = {all};", upper(name)).unwrap();
    }
    let mut events = String::new();
    for (name, has) in &read.events {
        writeln!(events, "    pub const {name}: Event = Event {{ name: {}, has: {} }};", made.name(name), made.kind(has)).unwrap();
    }
    let mut out = format!("const NAMES: &str = {:?};\n", made.names);
    made.marks.write(&mut out, "MARKS", "Name");
    made.words.write(&mut out, "WORDS", "Word");
    made.kinds.write(&mut out, "KINDS", "Kind");
    made.members.write(&mut out, "MEMBERS", "Member");
    made.cases.write(&mut out, "CASES", "(Name, Fields)");
    shapes.write(&mut out, "SHAPES", "Shape");
    writeln!(out, "static OBJECTS: [Has; {}] = [{}];", objects.len(), objects.join(", ")).unwrap();
    let names = |all: &mut dyn Iterator<Item = String>| all.collect::<Vec<_>>().join(", ");
    writeln!(out, "/// What each order takes and gives, by its name in capitals.\npub mod orders {{\n    use super::*;\n{orders}").unwrap();
    writeln!(out, "    pub static ALL: [List<Shape>; {}] = [{}];\n}}", read.orders.len(), names(&mut read.orders.keys().map(|n| upper(n)))).unwrap();
    writeln!(out, "/// The events, by their names.\npub mod events {{\n    use super::*;\n{events}").unwrap();
    writeln!(out, "    pub static ALL: [Event; {}] = [{}];\n}}", read.events.len(), names(&mut read.events.iter().map(|(n, _)| n.clone()))).unwrap();
    std::fs::write(Path::new(&std::env::var_os("OUT_DIR").unwrap()).join(to), out).unwrap();
}

fn main() {
    println!("cargo::rerun-if-changed=orders");
    println!("cargo::rerun-if-changed=orders-of-tests.txt");
    println!("cargo::rerun-if-changed=build.rs");
    let mut files: Vec<_> = std::fs::read_dir("orders").unwrap().map(|f| f.unwrap().path()).collect();
    files.sort();
    let mut read = Read { objects: vec![Fields::default()], ..Default::default() };
    files.iter().for_each(|f| read.file(f));
    write(&read, "orders.rs");
    read.file(Path::new("orders-of-tests.txt"));
    write(&read, "orders-of-tests.rs");
}
