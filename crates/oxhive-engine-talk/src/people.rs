// Spec: docs/engine-specs/hmp.md
//! The monitor for people: orders of one line, by a terminal or by `human-monitor-command`. What there is to order is in `people.txt`; most of them are an order of QMP, whose answer is written here for a person,
//! and those that are not are given by whoever has the machine.
use crate::json::{self, Json, Object};
use crate::keys;
use crate::qmp::{Engine, Fault, call};
use std::fmt::Write as _;
use std::io::{self, Read, Write};

/// An order that is not one of QMP. What it answers is written as it is.
pub type Own<E> = (&'static str, fn(&E, &Object, &mut Look) -> Result<String, Fault>);

/// What one monitor remembers from an order to the next.
#[derive(Clone, Debug)]
pub struct Look {
    /// The processor that it looks at.
    pub cpu: i64,
    /// The letter for how, and how many bytes.
    how: char,
    size: usize,
    history: Vec<String>,
}
impl Default for Look {
    fn default() -> Self {
        Look { cpu: 0, how: 'x', size: 4, history: Vec::new() }
    }
}
impl Look {
    pub fn at(cpu: i64) -> Look {
        Look { cpu, ..Look::default() }
    }
}

/// The most that one order shows.
const MOST: i64 = 1 << 16;
/// The longest line, and how many are remembered.
const LINE: usize = 4096;
const LINES: usize = 64;

/// One of the table.
#[derive(Clone, Copy)]
struct Entry {
    names: &'static str,
    takes: &'static str,
    early: bool,
    only: &'static str,
    qmp: Option<&'static str>,
    about: &'static str,
}

fn all() -> impl Iterator<Item = Entry> {
    include_str!("people.txt").lines().filter(|l| !l.starts_with('#') && !l.is_empty()).map(|line| {
        let (rest, about) = line.split_once(" # ").unwrap_or((line, ""));
        let (rest, qmp) = rest.split_once(" = ").map_or((rest, None), |(r, q)| (r, Some(q)));
        let (rest, when) = rest.split_once(" | ").unwrap_or((rest, ""));
        // `info status` is one name.
        let end = rest.strip_prefix("info ").filter(|r| *r != "item?").map_or(0, |_| 5);
        let end = rest[end..].find(' ').map_or(rest.len(), |n| n + end);
        let (early, only) = match when.strip_prefix("early") {
            Some(o) => (true, o),
            None => (false, when),
        };
        Entry { names: &rest[..end], takes: rest[end..].trim_start(), early, only: only.trim_start().strip_prefix("only ").unwrap_or(""), qmp, about }
    })
}

impl Entry {
    fn is(&self, name: &str) -> bool {
        self.names.split(',').any(|n| n == name)
    }
    fn is_info(&self) -> bool {
        self.names.starts_with("info ")
    }
    fn is_in(&self, architecture: &str) -> bool {
        self.only.is_empty() || self.only.split(' ').any(|a| a == architecture)
    }
    /// As in the help: `block_resize device size -- ...`.
    fn said(&self) -> String {
        let mut out = self.names.replace(',', "|");
        for a in self.takes.split_whitespace() {
            let a = Takes::of(a);
            let what = match a.what {
                What::Flag => format!("-{}", a.name),
                What::FlagWith => format!("-{} {}", a.name, a.key),
                What::Format => "/format".into(),
                _ => a.name.to_string(),
            };
            let _ = if a.optional { write!(out, " [{what}]") } else { write!(out, " {what}") };
        }
        format!("{out} -- {}\n", self.about)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum What {
    Text,
    Size,
    Yes,
    I32,
    I64,
    Format,
    Index,
    Flag,
    FlagWith,
}
/// One argument, as the table says it.
struct Takes {
    name: &'static str,
    /// What QMP calls it. Empty if it is only for people.
    key: &'static str,
    optional: bool,
    what: What,
}
impl Takes {
    fn of(text: &'static str) -> Takes {
        if let Some(flag) = text.strip_prefix('-') {
            let (name, more) = flag.split_at(1);
            let what = if more.starts_with('=') { What::FlagWith } else { What::Flag };
            return Takes { name, key: more.get(1..).unwrap_or(""), optional: true, what };
        }
        let (text, optional) = text.strip_suffix('?').map_or((text, false), |t| (t, true));
        let (name, kind) = text.trim_start_matches('/').split_once(':').unwrap_or((text, ""));
        let what = match kind {
            "size" => What::Size,
            "yes" => What::Yes,
            "i32" => What::I32,
            "i64" => What::I64,
            "format" => What::Format,
            "index" => What::Index,
            _ => What::Text,
        };
        Takes { name, key: name, optional, what }
    }
}

/// What is left of a line.
struct Line<'a>(&'a str);

impl Line<'_> {
    fn skip(&mut self) -> &mut Self {
        self.0 = self.0.trim_start();
        self
    }
    fn is_over(&mut self) -> bool {
        self.skip().0.is_empty()
    }
    fn sign(&mut self, c: char) -> bool {
        let next = self.0.strip_prefix(c);
        self.0 = next.unwrap_or(self.0);
        next.is_some()
    }
    /// Up to the next space, or what is between quotes.
    fn word(&mut self) -> Result<String, String> {
        if !self.skip().sign('"') {
            let (word, rest) = self.0.split_at(self.0.find(char::is_whitespace).unwrap_or(self.0.len()));
            self.0 = rest;
            return Ok(word.to_string());
        }
        let mut out = String::new();
        let mut letters = self.0.char_indices();
        while let Some((at, c)) = letters.next() {
            match c {
                '"' => {
                    self.0 = &self.0[at + 1..];
                    return Ok(out);
                }
                '\\' => out.push(match letters.next().map(|(_, c)| c) {
                    Some('n') => '\n',
                    Some('r') => '\r',
                    Some(c @ ('\\' | '\'' | '"')) => c,
                    _ => return Err("after \\ goes n, r, \\, ' or \"".into()),
                }),
                c => out.push(c),
            }
        }
        Err("the quotes do not end".into())
    }

    /// `depth`: how many brackets and signs are open.
    fn value(&mut self, depth: u32) -> Result<i64, String> {
        let mut n = self.bits(depth)?;
        loop {
            n = match () {
                () if self.skip().sign('+') => n.wrapping_add(self.bits(depth)?),
                () if self.sign('-') => n.wrapping_sub(self.bits(depth)?),
                () => return Ok(n),
            }
        }
    }
    fn bits(&mut self, depth: u32) -> Result<i64, String> {
        let mut n = self.product(depth)?;
        loop {
            n = match () {
                () if self.skip().sign('&') => n & self.product(depth)?,
                () if self.sign('|') => n | self.product(depth)?,
                () if self.sign('^') => n ^ self.product(depth)?,
                () => return Ok(n),
            }
        }
    }
    fn product(&mut self, depth: u32) -> Result<i64, String> {
        let mut n = self.one(depth)?;
        loop {
            let how = match self.skip().0.chars().next() {
                Some(c @ ('*' | '/' | '%')) => c,
                _ => return Ok(n),
            };
            self.sign(how);
            let by = self.one(depth)?;
            n = match how {
                '*' => n.wrapping_mul(by),
                _ if by == 0 => return Err("a division by zero".into()),
                '/' => n.wrapping_div(by),
                _ => n.wrapping_rem(by),
            };
        }
    }
    fn one(&mut self, depth: u32) -> Result<i64, String> {
        let depth = depth.checked_sub(1).ok_or("too many brackets")?;
        self.skip();
        if self.sign('+') {
            return self.one(depth);
        }
        if self.sign('-') {
            return Ok(self.one(depth)?.wrapping_neg());
        }
        if self.sign('~') {
            return Ok(!self.one(depth)?);
        }
        if self.sign('(') {
            let n = self.value(depth)?;
            return if self.skip().sign(')') { Ok(n) } else { Err("a bracket does not end".into()) };
        }
        if self.sign('\'') {
            let c = self.0.chars().next().ok_or("a letter goes after '")?;
            self.sign(c);
            return if self.sign('\'') { Ok(u32::from(c).into()) } else { Err("the letter does not end".into()) };
        }
        let (word, rest) = self.0.split_at(self.0.find(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '$' | '_')).unwrap_or(self.0.len()));
        if word.starts_with('$') {
            return Err(format!("{word}: the registers cannot be asked for yet"));
        }
        let (digits, base) = match word.strip_prefix("0x").or(word.strip_prefix("0X")) {
            Some(d) => (d, 16),
            None if word.len() > 1 && word.starts_with('0') => (&word[1..], 8),
            None => (word, 10),
        };
        // The sign goes before; here all the 64 bits are of the number.
        let n = u64::from_str_radix(digits, base).ok().filter(|_| !digits.starts_with('+')).ok_or_else(|| format!("'{word}' is not a number"))?;
        self.0 = rest;
        Ok(n as i64)
    }

    /// `/3xw`
    fn format(&mut self, look: &mut Look) -> Result<i64, String> {
        if !self.skip().sign('/') {
            return Ok(1);
        }
        let word = self.word()?;
        let digits = word.len() - word.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let count = if digits == 0 { 1 } else { word[..digits].parse::<i64>().ok().filter(|n| *n <= MOST).ok_or("that is too many")? };
        for c in word[digits..].chars() {
            match c {
                'x' | 'd' | 'u' | 'o' | 'c' | 'i' => look.how = c,
                'b' => look.size = 1,
                'h' => look.size = 2,
                'w' => look.size = 4,
                'g' => look.size = 8,
                _ => return Err(format!("'{c}' is not a format: x, d, u, o, c, i, and b, h, w, g")),
            }
        }
        Ok(count)
    }
}

/// What a line says, in the order of the table.
fn read(e: &Entry, line: &mut Line, look: &mut Look) -> Result<Object, String> {
    let mut out = Object::new();
    let takes: Vec<Takes> = e.takes.split_whitespace().map(Takes::of).collect();
    let mut at = 0;
    while let Some(t) = takes.get(at) {
        if matches!(t.what, What::Flag | What::FlagWith) {
            // All the options that go together come in any order.
            let end = takes[at..].iter().position(|t| !matches!(t.what, What::Flag | What::FlagWith)).map_or(takes.len(), |n| at + n);
            while let Some(t) = takes[at..end].iter().find(|t| line.skip().0.strip_prefix('-').and_then(|r| r.strip_prefix(t.name)).is_some_and(|r| !r.starts_with(|c: char| !c.is_whitespace()))) {
                line.0 = &line.0[2..];
                let value: Json = if t.what == What::Flag { true.into() } else { line.word()?.into() };
                out.set(if t.key.is_empty() { t.name } else { t.key }, value);
            }
            at = end;
            continue;
        }
        at += 1;
        if t.what == What::Format {
            let count = line.format(look)?;
            out.set("format", count.into());
            continue;
        }
        if t.what == What::Index {
            if line.skip().sign('.') {
                out.set(t.name, line.value(100)?.into());
            }
            continue;
        }
        if line.is_over() {
            if t.optional {
                continue;
            }
            return Err(format!("the argument '{}' is missing", t.name));
        }
        let wrong = |what: &str| format!("the argument '{}' has to be {what}", t.name);
        let value: Json = match t.what {
            What::Size => i64::try_from(keys::size(&line.word()?, 1 << 20).ok_or_else(|| wrong("a size, like 512M"))?).map_err(|_| wrong("smaller"))?.into(),
            What::Yes => match line.word()?.as_str() {
                "on" => true.into(),
                "off" => false.into(),
                _ => return Err(wrong("on or off")),
            },
            What::I64 => line.value(100)?.into(),
            What::I32 => {
                let n = line.value(100)?;
                // Those that have their highest bit are written without a sign.
                if !(i64::from(i32::MIN)..=i64::from(u32::MAX)).contains(&n) {
                    return Err(wrong("a number of 32 bits"));
                }
                n.into()
            }
            _ => line.word()?.into(),
        };
        out.set(t.name, value);
    }
    if line.is_over() { Ok(out) } else { Err(format!("'{}' is too much", line.0)) }
}

/// Carries out a line, and says all that comes out of it.
pub fn run<E: Engine>(engine: &E, own: &[Own<E>], line: &str, look: &mut Look) -> String {
    let mut line = Line(line);
    if line.is_over() {
        return String::new();
    }
    look.history.push(line.0.trim_end().chars().take(LINE).collect());
    if look.history.len() > LINES {
        look.history.remove(0);
    }
    let known = |name: &str| all().find(|e| e.is(name) && e.is_in(engine.architecture()));
    // The format may go joined to the name.
    let (word, rest) = line.0.split_at(line.0.find(|c: char| c.is_whitespace() || c == '/').unwrap_or(line.0.len()));
    let mut name = word.to_string();
    line.0 = rest;
    if name == "info" {
        match line.word() {
            Ok(item) if item.is_empty() => return help(engine.architecture(), "info", ""),
            Ok(item) => name = format!("info {item}"),
            Err(e) => return format!("{e}\n"),
        }
    }
    let Some(e) = known(&name) else { return format!("unknown command: '{name}'\n") };
    if !e.early && !engine.is_made() {
        return format!("{name}: it is not available until the machine is made\n");
    }
    let name = e.names.split(',').next().unwrap_or_default();
    if name == "help" {
        // `help info status` has two.
        let (of, rest) = line.skip().0.split_once(char::is_whitespace).unwrap_or((line.0, ""));
        return help(engine.architecture(), of, rest);
    }
    let mut arguments = match read(&e, &mut line, look) {
        Ok(a) => a,
        Err(why) => return format!("{name}: {why}. Try \"help {name}\"\n"),
    };
    let result = match name {
        "info history" => return look.history.iter().zip(0..).fold(String::new(), |out, (l, n)| out + &format!("{n}: '{l}'\n")),
        "print" => Ok(format!("{}\n", shown(json::whole::<i64>(&arguments, "val").unwrap_or(0) as u64, look.how, 8))),
        "qom-set" => qom_set(engine, arguments),
        "qom-list" => call(engine, "qom-list", Object::new().with("path", arguments.get("path").and_then(Json::text).unwrap_or("/")), false).map(|a| {
            let all = a.list().unwrap_or_default().iter().filter_map(Json::object);
            all.fold(String::new(), |out, o| out + &format!("{} ({})\n", json::text(o, "name"), json::text(o, "type")))
        }),
        _ => match (own.iter().find(|(n, _)| *n == name), e.qmp) {
            (Some((_, does)), _) => does(engine, &arguments, look),
            (None, Some(qmp)) => {
                // Only what QMP has a name for goes to it.
                for t in e.takes.split_whitespace().map(Takes::of).filter(|t| t.what == What::Flag && t.key.is_empty()) {
                    arguments.take(t.name);
                }
                let one = if name == "info block" { arguments.take("device") } else { None };
                call(engine, qmp, arguments, false).map(|answer| match answer {
                    Json::List(all) if one.is_some() => Json::List(all.into_iter().filter(|d| d.get("device") == one.as_ref()).collect()),
                    a => a,
                }).map(|answer| {
                    let mut out = String::new();
                    show(&mut out, &answer, 0);
                    if out.is_empty() && e.is_info() { "there is nothing\n".into() } else { out }
                })
            }
            _ => Err(Fault::new("CommandNotFound", "")),
        },
    };
    match result {
        Ok(text) => text,
        Err(f) if f.class == "CommandNotFound" => format!("{name}: that is not there yet\n"),
        Err(f) => format!("Error: {}\n", f.text),
    }
}

fn qom_set<E: Engine>(engine: &E, mut a: Object) -> Result<String, Fault> {
    if a.take("j").is_some() {
        let value = json::parse(json::text(&a, "value").as_bytes()).map_err(|e| e.to_string())?;
        a.set("value", value);
    }
    call(engine, "qom-set", a, false).map(|_| String::new())
}

fn help(architecture: &str, of: &str, rest: &str) -> String {
    let rest = rest.trim();
    let all = all().filter(|e| e.is_in(architecture));
    let lines = |found: &mut dyn Iterator<Item = Entry>| found.map(|e| e.said()).collect::<String>();
    let text = match (of, rest) {
        ("", _) => lines(&mut all.filter(|e| !e.is_info())),
        ("info", "") => lines(&mut all.filter(|e| e.is_info())),
        ("info", item) => lines(&mut all.filter(|e| e.names.strip_prefix("info ") == Some(item))),
        (name, _) => lines(&mut all.filter(|e| e.is(name))),
    };
    if text.is_empty() { format!("unknown command: '{}'\n", format!("{of} {rest}").trim_end()) } else { text }
}

/// An answer of QMP for a person: a line for each thing, and what is inside of another further in.
fn show(out: &mut String, what: &Json, deep: usize) {
    let one = |v: &Json| match v {
        Json::Text(t) => t.clone(),
        v => json::line(v),
    };
    let empty = |v: &Json| v.list().is_some_and(|l| l.is_empty()) || v.object().is_some_and(|o| o.iter().next().is_none());
    let simple = |v: &Json| v.list().is_none() && v.object().is_none();
    match what {
        Json::Object(o) if deep == 0 && o.has("human-readable-text") => out.push_str(json::text(o, "human-readable-text")),
        Json::Object(o) => {
            for (k, v) in o.iter() {
                let _ = write!(out, "{:deep$}{k}:", "");
                if simple(v) {
                    let _ = writeln!(out, " {}", one(v));
                } else if empty(v) {
                    out.push_str(" none\n");
                } else {
                    out.push('\n');
                    show(out, v, deep + 2);
                }
            }
        }
        Json::List(all) => {
            for v in all {
                if simple(v) || empty(v) {
                    let _ = writeln!(out, "{:deep$}{}", "", one(v));
                    continue;
                }
                // The first line of each one has a mark.
                let from = out.len();
                show(out, v, deep + 2);
                if out.len() > from + deep {
                    out.replace_range(from + deep..=from + deep, "-");
                }
            }
        }
        v => {
            let text = one(v);
            let _ = write!(out, "{text}{}", if text.is_empty() || text.ends_with('\n') { "" } else { "\n" });
        }
    }
}

/// A number of so many bytes, with the letter that says how.
fn shown(n: u64, how: char, size: usize) -> String {
    let bits = size as u32 * 8;
    let n = n & (u64::MAX >> (64 - bits));
    match how {
        'd' => ((n << (64 - bits)) as i64 >> (64 - bits)).to_string(),
        'u' => n.to_string(),
        'o' => format!("0{n:o}"),
        'c' => match char::from(n as u8) {
            c @ ' '..='~' => format!("'{c}'"),
            _ => format!("'\\x{:02x}'", n as u8),
        },
        _ => format!("{n:#0wide$x}", wide = size * 2 + 2),
    }
}

/// The memory from an address on, as the last `/format` says. `take` fills with what is there, or says that there is nothing. The number of the lowest address is `low` or high.
pub fn memory(look: &Look, count: i64, from: u64, low: bool, mut take: impl FnMut(u64, &mut [u8]) -> bool) -> Result<String, Fault> {
    if look.how == 'i' {
        return Err("the instructions are not taken apart yet".into());
    }
    let mut out = String::new();
    let row = if look.how == 'c' { 8 } else { 16 / look.size as i64 };
    let mut bytes = [0; 8];
    for n in 0..count.clamp(0, MOST) {
        let at = from.wrapping_add(n as u64 * look.size as u64);
        let bytes = &mut bytes[..look.size];
        if n % row == 0 {
            let _ = write!(out, "{}{at:016x}:", if n == 0 { "" } else { "\n" });
        }
        if !take(at, bytes) {
            out.push_str(" there is no memory");
            break;
        }
        let number = |n: u64, b: &u8| n << 8 | u64::from(*b);
        let value = if low { bytes.iter().rev().fold(0, number) } else { bytes.iter().fold(0, number) };
        let _ = write!(out, " {}", shown(value, look.how, look.size));
    }
    out.push('\n');
    Ok(out)
}

/// One that is read from a port or written in it, with how many bytes each one has.
pub fn port(look: &Look) -> usize {
    look.size.min(4)
}
/// What was read, as the last `/format` says.
pub fn number(look: &Look, n: u64) -> String {
    shown(n, look.how, look.size)
}

/// Serves a person in a terminal, or a program that acts as one, until the other end closes. What is typed is written back.
pub fn serve<E: Engine>(engine: &E, own: &[Own<E>], from: impl Read, mut to: impl Write) -> io::Result<()> {
    const ASKS: &str = "(oxhive) ";
    let mut look = Look::default();
    let (mut line, mut key, mut behind) = (Vec::<u8>::new(), Vec::<u8>::new(), 0);
    write!(to, "Oxhive engine {}. \"help\" says what can be ordered.\r\n{ASKS}", env!("CARGO_PKG_VERSION"))?;
    to.flush()?;
    let again = |to: &mut dyn Write, line: &[u8]| -> io::Result<()> {
        write!(to, "\r{ASKS}")?;
        to.write_all(line)?;
        to.write_all(b"\x1b[K")
    };
    let mut last = 0;
    for byte in io::BufReader::new(from).bytes() {
        let byte = byte?;
        if !key.is_empty() {
            key.push(byte);
            // ESC [ ... LETTER. The arrows up and down go by what was ordered before.
            if key.len() == 2 && byte == b'[' || (key.len() > 2 && !(0x40..=0x7e).contains(&byte)) {
                key.truncate(8);
                continue;
            }
            let most = look.history.len();
            behind = match (key.len(), byte) {
                (3, b'A') => most.min(behind + 1),
                (3, b'B') => behind.saturating_sub(1),
                _ => behind,
            };
            if key.len() == 3 && matches!(byte, b'A' | b'B') {
                line = most.checked_sub(behind).and_then(|n| look.history.get(n)).map(|l| l.clone().into_bytes()).unwrap_or_default();
                again(&mut to, &line)?;
            }
            key.clear();
            to.flush()?;
            continue;
        }
        match byte {
            0x1b => key.push(byte),
            // The two of an end of line are one.
            b'\n' if last == b'\r' => {}
            b'\r' | b'\n' => {
                to.write_all(b"\r\n")?;
                let said = run(engine, own, &String::from_utf8_lossy(&line), &mut look);
                line.clear();
                behind = 0;
                to.write_all(said.replace('\n', "\r\n").as_bytes())?;
                to.write_all(ASKS.as_bytes())?;
                to.flush()?;
                engine.answered();
            }
            0x08 | 0x7f => {
                // A letter may be of several bytes.
                while line.pop().is_some_and(|b| b & 0xc0 == 0x80) {}
                again(&mut to, &line)?;
            }
            0x15 => {
                line.clear();
                again(&mut to, &line)?;
            }
            b' '.. if line.len() < LINE => {
                line.push(byte);
                to.write_all(&[byte])?;
            }
            _ => {}
        }
        last = byte;
        to.flush()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::qmp::{Event, Order, orders};
    use std::sync::{Arc, Mutex};

    struct Toy(bool);
    fn told(a: &Object) -> String {
        a.iter().map(|(k, v)| format!("{k}={} ", json::line(v))).collect()
    }
    static ORDERS: &[&[Order<Toy>]] = &[&[
        Order::new(orders::QUERY_NAME, |_, _| Ok(Object::new().with("name", "a b").into())),
        Order::new(orders::QUERY_STATUS, |_, _| Err("no\nstatus".into())),
        Order::new(orders::BLOCK_RESIZE, |_, a| Err(told(a).into())),
        Order::new(orders::EJECT, |_, a| Err(told(a).into())),
    ]];
    impl Engine for Toy {
        fn orders(&self) -> &'static [&'static [Order<Self>]] {
            ORDERS
        }
        fn events(&self) -> &'static [&'static Event] {
            &[]
        }
        fn architecture(&self) -> &str {
            "rx"
        }
        fn is_made(&self) -> bool {
            self.0
        }
        fn version(&self) -> Json {
            1.into()
        }
    }
    static OWN: &[Own<Toy>] = &[
        ("cpu", |_, a, look| {
            look.cpu = json::whole(a, "index").unwrap_or(0);
            Ok(format!("{}\n", look.cpu))
        }),
        ("xp", |_, a, look| {
            memory(look, json::whole(a, "format").unwrap_or(1), json::whole::<i64>(a, "addr").unwrap_or(0) as u64, true, |at, b| {
                b.iter_mut().zip(at..).for_each(|(b, n)| *b = n as u8);
                at < 0x40
            })
        }),
        ("change", |_, a, _| Ok(told(a))),
        ("i", |_, a, _| Ok(told(a))),
    ];
    fn say(look: &mut Look, line: &str) -> String {
        run(&Toy(true), OWN, line, look)
    }

    #[test]
    fn the_table_holds() {
        for e in all() {
            assert!(!e.about.is_empty() && !e.names.is_empty(), "{}", e.names);
            // Nothing that has to be there goes after what may not.
            let takes: Vec<Takes> = e.takes.split_whitespace().map(Takes::of).filter(|t| !matches!(t.what, What::Flag | What::FlagWith | What::Format)).collect();
            assert!(takes.is_sorted_by_key(|t| t.optional), "{}", e.names);
        }
        let help = say(&mut Look::default(), "help info");
        assert!(help.lines().count() > 50 && help.lines().all(|l| l.starts_with("info ") && l.split(' ').nth(1).is_some_and(|n| !n.is_empty())), "{help}");
        assert_eq!(help, say(&mut Look::default(), "info"));
        // Each one of them answers something, with nothing after it.
        for name in help.lines().filter_map(|l| l.split(' ').nth(1)) {
            assert!(say(&mut Look::default(), &format!("info {name}")).ends_with('\n'), "{name}");
        }
        assert!(!help.contains("info lapic") && all().any(|e| e.is("info lapic")));
    }

    #[test]
    fn a_line_and_what_it_says() {
        let look = &mut Look::default();
        for (line, wanted) in [
            ("", ""),
            ("  info   name ", "name: a b\n"),
            ("info status", "Error: no\nstatus\n"),
            ("nothing", "unknown command: 'nothing'\n"),
            ("info nothing", "unknown command: 'info nothing'\n"),
            ("nmi", "nmi: that is not there yet\n"),
            ("info lapic", "unknown command: 'info lapic'\n"),
            ("block_resize \"a \\\"b\" 2", "Error: device=\"a \\\"b\" size=2097152 \n"),
            ("block_resize a 1.5G", "Error: device=\"a\" size=1610612736 \n"),
            ("block_resize a x", "block_resize: the argument 'size' has to be a size, like 512M. Try \"help block_resize\"\n"),
            ("block_resize a", "block_resize: the argument 'size' is missing. Try \"help block_resize\"\n"),
            ("eject -f a", "Error: force=true device=\"a\" \n"),
            ("eject a b", "eject: 'b' is too much. Try \"help eject\"\n"),
            ("change d -f t", "device=\"d\" f=true target=\"t\" "),
            ("i/hx 0x70.3", "format=1 addr=112 index=3 "),
            ("i /hx 0x70 . 3", "format=1 addr=112 index=3 "),
            ("cpu 0x100000000", "cpu: the argument 'index' has to be a number of 32 bits. Try \"help cpu\"\n"),
            ("cpu -1", "-1\n"),
            ("help quit", "quit|q -- Ends the program, and the machine with it\n"),
            ("help info name", "info name -- Its name\n"),
            ("help nothing", "unknown command: 'nothing'\n"),
            ("help eject", "eject [-f] device -- Takes the disc out\n"),
        ] {
            assert_eq!(say(look, line), wanted, "{line}");
        }
        assert_eq!(run(&Toy(false), OWN, "stop", look), "stop: it is not available until the machine is made\n");
        assert!(say(look, "info history").starts_with("0: 'info   name'\n1: 'info status'\n"));
    }

    #[test]
    fn it_reckons() {
        let look = &mut Look::default();
        for (line, wanted) in [
            ("print 1", "0x0000000000000001"),
            ("p /d 2 + 3 * 4", "14"),
            ("p 1 | 2 + 4", "7"),
            ("p 7 & 3 - 1", "2"),
            ("p - ( 010 + 'A' ) % 10", "-3"),
            ("p ~0", "-1"),
            ("p 0xffffffffffffffff", "-1"),
            ("p -9223372036854775808 / -1", "-9223372036854775808"),
            ("p /c 'z'", "'z'"),
            ("p /o 8", "010"),
        ] {
            assert_eq!(say(look, line), format!("{wanted}\n"), "{line}");
        }
        for line in ["p 1 / 0", "p 1 % (2-2)", "p (1", "p 'ab'", "p $pc", "p 0x", "p +", "p 1 2", "p /zz 1", "p 99999999999999999999", &format!("p {}1", "(".repeat(5000)), &format!("p {}1", "-".repeat(5000))] {
            assert!(say(look, line).starts_with("print: "), "{line}");
        }
    }

    #[test]
    fn memory_is_shown() {
        let look = &mut Look::default();
        assert_eq!(say(look, "xp 0"), "0000000000000000: 0x03020100\n");
        assert_eq!(say(look, "xp /3xg 0x20"), "0000000000000020: 0x2726252423222120 0x2f2e2d2c2b2a2928\n0000000000000030: 0x3736353433323130\n");
        // The format is that of the last one.
        assert_eq!(say(look, "xp /2 0x38"), "0000000000000038: 0x3f3e3d3c3b3a3938 there is no memory\n");
        assert!(say(look, "xp /99999999 0").contains("too many"));
        assert!(say(look, "xp /i 0").starts_with("Error: "));
    }

    #[test]
    fn a_terminal_is_served() {
        #[derive(Clone, Default)]
        struct Said(Arc<Mutex<Vec<u8>>>);
        impl Write for Said {
            fn write(&mut self, b: &[u8]) -> io::Result<usize> {
                self.0.lock().unwrap().extend(b);
                Ok(b.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let said = Said::default();
        serve(&Toy(true), OWN, &b"cpu 3x\x7f\r\ncpu 4\n\x1b[A\x1b[A\r\x1b[1;5C\x15info name\n\xff\n"[..], said.clone()).unwrap();
        let text = String::from_utf8_lossy(&said.0.lock().unwrap()).into_owned();
        let answers: Vec<&str> = text.split("\r\n").filter(|l| !l.contains("(oxhive)")).collect();
        assert_eq!(answers[1..], ["3", "4", "3", "name: a b", "unknown command: '\u{fffd}'"], "{text}");
    }
}
