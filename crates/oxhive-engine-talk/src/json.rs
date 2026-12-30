// Spec: docs/engine-specs/qmp.md
//! JSON as QMP has it: more than RFC 8259 in what is taken, and less in what is sent.
use std::fmt::Write;

/// The members of an object stay in the order in which they came.
#[derive(Clone, PartialEq, Debug)]
pub enum Json {
    Null,
    Bool(bool),
    Int(i64),
    /// Only one that is over `i64::MAX`.
    Big(u64),
    Real(f64),
    Text(String),
    List(Vec<Json>),
    Object(Vec<(String, Json)>),
}

impl Json {
    pub fn object<const N: usize>(members: [(&str, Json); N]) -> Json {
        Json::Object(members.into_iter().map(|(n, v)| (n.to_string(), v)).collect())
    }
    pub fn get(&self, name: &str) -> Option<&Json> {
        match self {
            Json::Object(m) => m.iter().find(|(n, _)| n == name).map(|(_, v)| v),
            _ => None,
        }
    }
    pub fn text(&self) -> Option<&str> {
        if let Json::Text(t) = self { Some(t) } else { None }
    }
    /// On one line, or with each member on its own.
    pub fn write(&self, pretty: bool) -> String {
        let mut out = String::new();
        self.add(&mut out, pretty.then_some(0));
        out
    }

    fn add(&self, out: &mut String, level: Option<usize>) {
        let several = |out: &mut String, ends: [char; 2], n: usize, one: &dyn Fn(&mut String, usize, Option<usize>)| {
            let line = |out: &mut String, level: Option<usize>| {
                if let Some(l) = level {
                    out.push('\n');
                    (0..l * 4).for_each(|_| out.push(' '));
                }
            };
            out.push(ends[0]);
            let deeper = level.map(|l| l + 1);
            for i in 0..n {
                if i > 0 {
                    out.push_str(if level.is_some() { "," } else { ", " });
                }
                line(out, deeper);
                one(out, i, deeper);
            }
            if n > 0 {
                line(out, level);
            }
            out.push(ends[1]);
        };
        // Writing in a string never fails.
        let _ = match self {
            Json::Null => write!(out, "null"),
            Json::Bool(b) => write!(out, "{b}"),
            Json::Int(n) => write!(out, "{n}"),
            Json::Big(n) => write!(out, "{n}"),
            Json::Real(n) if *n == 0.0 => write!(out, "0"),
            Json::Real(n) if !(1e-5..1e17).contains(&n.abs()) => write!(out, "{n:e}"),
            Json::Real(n) => write!(out, "{n}"),
            Json::Text(t) => {
                quoted(out, t);
                Ok(())
            }
            Json::List(l) => {
                several(out, ['[', ']'], l.len(), &|out, i, level| l[i].add(out, level));
                Ok(())
            }
            Json::Object(m) => {
                several(out, ['{', '}'], m.len(), &|out, i, level| {
                    quoted(out, &m[i].0);
                    out.push_str(": ");
                    m[i].1.add(out, level);
                });
                Ok(())
            }
        };
    }
}
impl From<&str> for Json {
    fn from(t: &str) -> Json {
        Json::Text(t.into())
    }
}
impl From<String> for Json {
    fn from(t: String) -> Json {
        Json::Text(t)
    }
}
impl From<bool> for Json {
    fn from(b: bool) -> Json {
        Json::Bool(b)
    }
}
impl From<u64> for Json {
    fn from(n: u64) -> Json {
        i64::try_from(n).map_or(Json::Big(n), Json::Int)
    }
}

fn quoted(out: &mut String, text: &str) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ' '..='~' => out.push(c),
            _ => {
                for half in c.encode_utf16(&mut [0; 2]) {
                    let _ = write!(out, "\\u{half:04X}");
                }
            }
        }
    }
    out.push('"');
}

const MOST_BYTES: usize = 64 << 20;
const MOST_WORDS: usize = 2 << 20;
const DEEPEST: usize = 1024;

/// One word of an order. Strings are looked at when the order is whole.
enum Word {
    Sign(u8),
    Text(Vec<u8>),
    Number(Vec<u8>),
    Name(Vec<u8>),
}

#[derive(Clone, Copy, PartialEq)]
enum In {
    Nothing,
    /// The quote that ends it, and whether the last one was a `\`.
    Text(u8, bool),
    Name,
    Number(Digits),
    /// After one that cannot be there.
    Skip,
}

#[derive(Clone, Copy, PartialEq)]
enum Digits {
    Minus,
    Zero,
    Whole,
    Point,
    Part,
    E,
    Sign,
    Power,
}

impl Digits {
    /// `None` if it does not go on with that one.
    fn next(self, c: u8) -> Option<Digits> {
        use Digits::*;
        Some(match (self, c) {
            (Minus, b'0') => Zero,
            (Minus, b'1'..=b'9') | (Whole, b'0'..=b'9') => Whole,
            (Zero | Whole, b'.') => Point,
            (Point | Part, b'0'..=b'9') => Part,
            (Zero | Whole | Part, b'e' | b'E') => E,
            (E, b'+' | b'-') => Sign,
            (E | Sign | Power, b'0'..=b'9') => Power,
            _ => return None,
        })
    }
    fn may_end(self) -> bool {
        matches!(self, Digits::Zero | Digits::Whole | Digits::Part | Digits::Power)
    }
}

/// Takes the bytes as they come, and gives each value when it ends.
pub struct Reader {
    state: In,
    word: Vec<u8>,
    words: Vec<Word>,
    open: Vec<u8>,
    bytes: usize,
}

type Found = Result<Json, String>;

impl Default for Reader {
    fn default() -> Self {
        Self::new()
    }
}

impl Reader {
    pub fn new() -> Reader {
        Reader { state: In::Nothing, word: Vec::new(), words: Vec::new(), open: Vec::new(), bytes: 0 }
    }

    /// `found` is given each value, or the text of the fault.
    pub fn feed(&mut self, bytes: &[u8], found: &mut impl FnMut(Found)) {
        for c in bytes {
            self.one(*c, found);
        }
    }

    fn one(&mut self, c: u8, found: &mut impl FnMut(Found)) {
        // A word that ends with the beginning of the next one looks at it again.
        loop {
            match self.state {
                In::Skip => {
                    let ends = matches!(c, b'{' | b'}' | b'[' | b']' | b':' | b',' | 0xfe | 0xff | 0x7f) || (c < 0x20 && c != b'\t');
                    if !ends {
                        return;
                    }
                    self.state = In::Nothing;
                }
                In::Nothing => {
                    self.word.push(c);
                    match c {
                        b' ' | b'\t' | b'\r' | b'\n' => self.word.clear(),
                        b'{' | b'}' | b'[' | b']' | b':' | b',' => {
                            self.word.clear();
                            self.add(Word::Sign(c), found);
                        }
                        b'"' | b'\'' => self.state = In::Text(c, false),
                        b'a'..=b'z' => self.state = In::Name,
                        b'-' => self.state = In::Number(Digits::Minus),
                        b'0' => self.state = In::Number(Digits::Zero),
                        b'1'..=b'9' => self.state = In::Number(Digits::Whole),
                        _ => self.stray(found),
                    }
                    return;
                }
                In::Text(end, after) => {
                    self.word.push(c);
                    if !(0x20..0xfe).contains(&c) {
                        self.stray(found);
                        // It is also one of those on which it stops.
                        self.state = In::Nothing;
                        if c >= 0xfe {
                            continue;
                        }
                    } else if c == end && !after {
                        let mut word = std::mem::take(&mut self.word);
                        word.pop();
                        word.remove(0);
                        self.state = In::Nothing;
                        self.add(Word::Text(word), found);
                    } else {
                        self.state = In::Text(end, c == b'\\' && !after);
                        self.long(found);
                    }
                    return;
                }
                In::Name if c.is_ascii_lowercase() => {
                    self.word.push(c);
                    return self.long(found);
                }
                In::Name => {
                    let word = std::mem::take(&mut self.word);
                    self.state = In::Nothing;
                    self.add(Word::Name(word), found);
                }
                In::Number(d) => match d.next(c) {
                    Some(d) => {
                        self.word.push(c);
                        self.state = In::Number(d);
                        return self.long(found);
                    }
                    None if d.may_end() && !(d == Digits::Zero && c.is_ascii_digit()) => {
                        let word = std::mem::take(&mut self.word);
                        self.state = In::Nothing;
                        self.add(Word::Number(word), found);
                    }
                    None => {
                        self.word.push(c);
                        self.stray(found);
                        // The one that ended it may begin something.
                    }
                },
            }
        }
    }

    fn forget(&mut self) {
        // What a very long order took is given back.
        *self = Reader::new();
    }
    fn stray(&mut self, found: &mut impl FnMut(Found)) {
        let what = String::from_utf8_lossy(&self.word).into_owned();
        self.forget();
        self.state = In::Skip;
        found(Err(format!("JSON parse error, stray '{what}'")));
    }
    fn long(&mut self, found: &mut impl FnMut(Found)) {
        if self.bytes + self.word.len() > MOST_BYTES {
            self.forget();
            self.state = In::Skip;
            found(Err("JSON token size limit exceeded".into()));
        }
    }

    fn add(&mut self, word: Word, found: &mut impl FnMut(Found)) {
        self.bytes += match &word {
            Word::Sign(_) => 1,
            Word::Text(w) | Word::Number(w) | Word::Name(w) => w.len(),
        };
        let mut ended = false;
        match word {
            Word::Sign(c @ (b'{' | b'[')) => self.open.push(c),
            Word::Sign(c @ (b'}' | b']')) => ended = self.open.pop() != Some(if c == b'}' { b'{' } else { b'[' }),
            _ => {}
        }
        self.words.push(word);
        let over = if self.open.len() > DEEPEST {
            Some("JSON nesting depth limit exceeded")
        } else if self.words.len() > MOST_WORDS {
            Some("JSON token count limit exceeded")
        } else if self.bytes > MOST_BYTES {
            Some("JSON token size limit exceeded")
        } else {
            None
        };
        if let Some(why) = over {
            self.forget();
            return found(Err(why.into()));
        }
        if ended || self.open.is_empty() {
            let words = std::mem::take(&mut self.words);
            self.forget();
            let mut p = Parser { words: &words, at: 0 };
            found(p.value().map_err(|e| format!("JSON parse error, {e}")));
        }
    }
}

struct Parser<'a> {
    words: &'a [Word],
    at: usize,
}

impl<'a> Parser<'a> {
    fn next(&mut self) -> Option<&'a Word> {
        self.at += 1;
        self.words.get(self.at - 1)
    }
    fn is(&mut self, sign: u8) -> bool {
        let yes = matches!(self.words.get(self.at), Some(Word::Sign(s)) if *s == sign);
        self.at += usize::from(yes);
        yes
    }

    /// It is never deeper than `DEEPEST`.
    fn value(&mut self) -> Result<Json, String> {
        match self.next() {
            Some(Word::Text(t)) => text(t).map(Json::Text),
            Some(Word::Number(n)) => Ok(number(n)),
            Some(Word::Name(n)) => match &n[..] {
                b"null" => Ok(Json::Null),
                b"true" => Ok(Json::Bool(true)),
                b"false" => Ok(Json::Bool(false)),
                _ => Err(format!("invalid keyword '{}'", String::from_utf8_lossy(n))),
            },
            Some(Word::Sign(b'[')) => {
                let mut list = Vec::new();
                if self.is(b']') {
                    return Ok(Json::List(list));
                }
                loop {
                    list.push(self.value()?);
                    if self.is(b']') {
                        return Ok(Json::List(list));
                    }
                    if !self.is(b',') {
                        return Err("expected separator in list".into());
                    }
                }
            }
            Some(Word::Sign(b'{')) => {
                let mut members = Vec::new();
                // With many members it is not looked for one by one.
                let mut names = std::collections::HashSet::new();
                if self.is(b'}') {
                    return Ok(Json::Object(members));
                }
                loop {
                    let name = match self.value()? {
                        Json::Text(name) => name,
                        _ => return Err("key is not a string in object".into()),
                    };
                    if !self.is(b':') {
                        return Err("missing : in object pair".into());
                    }
                    let value = self.value()?;
                    if !names.insert(name.clone()) {
                        return Err("duplicate key".into());
                    }
                    members.push((name, value));
                    if self.is(b'}') {
                        return Ok(Json::Object(members));
                    }
                    if !self.is(b',') {
                        return Err("expected separator in dict".into());
                    }
                }
            }
            _ => Err("expecting value".into()),
        }
    }
}

fn number(digits: &[u8]) -> Json {
    // They are only digits, signs, a point and an e.
    let digits = std::str::from_utf8(digits).unwrap_or("0");
    if let Ok(n) = digits.parse::<i64>() {
        return Json::Int(n);
    }
    digits.parse::<u64>().map_or_else(|_| Json::Real(digits.parse().map_or(0.0, |n: f64| n.clamp(f64::MIN, f64::MAX))), Json::Big)
}

/// Those that Unicode keeps for never.
fn is_character(c: char) -> bool {
    !(0xfdd0..=0xfdef).contains(&(c as u32)) && c as u32 & 0xfffe != 0xfffe
}

fn text(bytes: &[u8]) -> Result<String, String> {
    let text = std::str::from_utf8(bytes).ok().filter(|t| t.chars().all(is_character)).ok_or("invalid UTF-8 sequence in string")?;
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('\\') {
        out.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        let Some(c) = rest.chars().next() else { return Err("invalid escape sequence in string".into()) };
        let from = rest;
        rest = &rest[c.len_utf8()..];
        out.push(match c {
            '"' | '\'' | '\\' | '/' => c,
            'b' => '\x08',
            'f' => '\x0c',
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            'u' => {
                let half = |t: &str| t.get(..4).filter(|h| h.bytes().all(|b| b.is_ascii_hexdigit())).and_then(|h| u16::from_str_radix(h, 16).ok());
                let first = half(rest).ok_or("invalid escape sequence in string")?;
                rest = &rest[4..];
                let mut len = 5;
                let mut halves = vec![first];
                if (0xd800..0xdc00).contains(&first)
                    && let Some(second) = rest.strip_prefix("\\u").and_then(half).filter(|h| (0xdc00..0xe000).contains(h))
                {
                    halves.push(second);
                    rest = &rest[6..];
                    len = 11;
                }
                match char::decode_utf16(halves).next() {
                    Some(Ok(c)) if is_character(c) => c,
                    _ => return Err(format!("\\{} is not a valid Unicode character", &from[..len])),
                }
            }
            _ => return Err("invalid escape sequence in string".into()),
        });
    }
    out.push_str(rest);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(bytes: &[u8]) -> Vec<Found> {
        let mut out = Vec::new();
        Reader::new().feed(bytes, &mut |f| out.push(f));
        out
    }

    #[test]
    fn what_is_taken_and_how_it_is_said() {
        let got = all(b"{'execute': 'query-name', 'id': [9223372036854775807, 18446744073709551615, -9223372036854775808, -0, 1.5, '\\u00e9\\ud83d\\ude00\\'\\u0000\x7f/\"']}null\n5 -1e3 true\"a\"[]{}");
        let got: Vec<String> = got.into_iter().map(|g| g.unwrap().write(false)).collect();
        let long = r#"{"execute": "query-name", "id": [9223372036854775807, 18446744073709551615, -9223372036854775808, 0, 1.5, "\u00E9\uD83D\uDE00'\u0000\u007F/\""]}"#;
        assert_eq!(got, [long, "null", "5", "-1000", "true", "\"a\"", "[]", "{}"]);
        assert_eq!(all(b"18446744073709551616 ")[0], Ok(Json::Real(18446744073709551616.0)));
        assert_eq!(Json::Real(1e300).write(false), "1e300");
        let pretty = all(b"{'a': [1, {}], 'b': {'c': null}}")[0].clone().unwrap().write(true);
        assert_eq!(pretty, "{\n    \"a\": [\n        1,\n        {}\n    ],\n    \"b\": {\n        \"c\": null\n    }\n}");
    }

    #[test]
    fn what_is_bad_has_one_answer_and_then_it_goes_on() {
        let deep = b"[".repeat(1025);
        for (bad, text) in [
            (&b"%%p\n"[..], "JSON parse error, stray '%'"),
            (b"{'a' 1}", "JSON parse error, missing : in object pair"),
            (b"{'a': 1 'b': 2}", "JSON parse error, expected separator in dict"),
            (b"[1 2]", "JSON parse error, expected separator in list"),
            (b"{1: 2}", "JSON parse error, key is not a string in object"),
            (b"{'a': }", "JSON parse error, expecting value"),
            (b"{'a': 1, 'a': 2}", "JSON parse error, duplicate key"),
            (b"[tru]", "JSON parse error, invalid keyword 'tru'"),
            (b"['\\q']", "JSON parse error, invalid escape sequence in string"),
            (b"['\\ud800']", "JSON parse error, \\ud800 is not a valid Unicode character"),
            (b"['\\uffff']", "JSON parse error, \\uffff is not a valid Unicode character"),
            (b"['\xc3(']", "JSON parse error, invalid UTF-8 sequence in string"),
            (b"{'a': 'b\n", "JSON parse error, stray ''b\n'"),
            (b"-x\n", "JSON parse error, stray '-x'"),
            (b"01\n", "JSON parse error, stray '01'"),
            (b"\xff", "JSON parse error, stray '\u{fffd}'"),
            (&deep, "JSON nesting depth limit exceeded"),
        ] {
            let mut bytes = bad.to_vec();
            bytes.extend(b"{'a': 1}");
            let got = all(&bytes);
            assert_eq!(got, [Err(text.to_string()), Ok(Json::object([("a", Json::Int(1))]))], "{text}");
        }
    }

    #[test]
    fn nothing_that_comes_ends_it() {
        let mut odd = 0x2545_f491_4f6c_dd1du64;
        let some = b"{}[]:,'\"\\u0d8e9-+.tfn \n\xff\xc3a";
        for _ in 0..20_000 {
            let bytes: Vec<u8> = (0..odd % 60)
                .map(|_| {
                    odd ^= odd << 13;
                    odd ^= odd >> 7;
                    odd ^= odd << 17;
                    some[(odd >> 20) as usize % some.len()]
                })
                .collect();
            odd = odd.wrapping_add(1);
            for good in all(&bytes).into_iter().flatten() {
                // What is sent is taken again as the same.
                let said = good.write(false);
                let again: Vec<String> = all((said.clone() + "\n").as_bytes()).into_iter().map(|g| g.unwrap().write(false)).collect();
                assert_eq!(again, [said]);
            }
        }
    }
}
