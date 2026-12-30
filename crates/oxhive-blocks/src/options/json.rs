// Own
//! JSON: reading it, also in pieces, and writing it. Besides the standard: texts between single quotes.

use super::{Object, Value};
use crate::{Error, Result};
use std::fmt::Write;

/// Objects and lists, one inside of another.
pub const DEPTH: usize = 1024;
/// Of one value.
pub const BYTES: usize = 64 << 20;
/// Brackets, commas, colons, words, texts and numbers of one value.
pub const PIECES: usize = 2 << 20;

#[derive(Clone, Copy, Debug)]
enum Token<'a> {
    /// A bracket, a comma or a colon.
    Mark(u8),
    Word(&'a [u8]),
    Number(&'a [u8]),
    /// With its quotes.
    Text(&'a [u8]),
}

enum Seen<'a> {
    /// And how long it is.
    Token(Token<'a>, usize),
    /// So many bytes that cannot be the beginning of anything.
    Stray(usize),
    /// It cannot be known yet. Up to here it is right, and need not be looked at again.
    More(usize),
}

/// What `b` begins with: it is not empty, nor begins with space. `from`: what an earlier `More` said. `end`: nothing comes after it.
fn look(b: &[u8], from: usize, end: bool) -> Seen<'_> {
    let missing = |upto| if end { Seen::Stray(b.len()) } else { Seen::More(upto) };
    match b[0] {
        c @ (b'{' | b'}' | b'[' | b']' | b',' | b':') => Seen::Token(Token::Mark(c), 1),
        b'a'..=b'z' => match b.iter().position(|c| !c.is_ascii_lowercase()) {
            Some(n) => Seen::Token(Token::Word(&b[..n]), n),
            None if end => Seen::Token(Token::Word(b), b.len()),
            None => Seen::More(0),
        },
        quote @ (b'"' | b'\'') => {
            let mut i = from.max(1);
            loop {
                match b.get(i) {
                    None => return missing(i),
                    Some(&c) if c == quote => return Seen::Token(Token::Text(&b[..=i]), i + 1),
                    Some(b'\\') => match b.get(i + 1) {
                        None => return missing(i),
                        Some(..0x20 | 0xfe..) => return Seen::Stray(i + 2),
                        Some(_) => i += 2,
                    },
                    Some(..0x20 | 0xfe..) => return Seen::Stray(i + 1),
                    Some(_) => i += 1,
                }
            }
        }
        b'-' | b'0'..=b'9' => {
            let digit = |i: usize| b.get(i).is_some_and(u8::is_ascii_digit);
            // After a sign, a point or an exponent there has to be a digit.
            let need = |i: usize| if i < b.len() { Seen::Stray(i + 1) } else { missing(0) };
            let mut i = usize::from(b[0] == b'-');
            if !digit(i) {
                return need(i);
            }
            let zero = b[i] == b'0';
            i += 1;
            if zero && digit(i) {
                return Seen::Stray(i + 1);
            }
            while digit(i) {
                i += 1;
            }
            if b.get(i) == Some(&b'.') {
                i += 1;
                if !digit(i) {
                    return need(i);
                }
                while digit(i) {
                    i += 1;
                }
            }
            if let Some(b'e' | b'E') = b.get(i) {
                i += 1;
                if let Some(b'+' | b'-') = b.get(i) {
                    i += 1;
                }
                if !digit(i) {
                    return need(i);
                }
                while digit(i) {
                    i += 1;
                }
            }
            if i == b.len() && !end { Seen::More(0) } else { Seen::Token(Token::Number(&b[..i]), i) }
        }
        _ => Seen::Stray(1),
    }
}

fn wrong(what: impl std::fmt::Display) -> Error {
    Error::invalid(format!("JSON parse error, {what}"))
}

fn show(b: &[u8]) -> std::borrow::Cow<'_, str> {
    String::from_utf8_lossy(b)
}

fn number(b: &[u8]) -> Result<Value> {
    // They are only digits, signs, points and `e`.
    let text = std::str::from_utf8(b).unwrap_or_default();
    if !b.iter().any(|c| matches!(c, b'.' | b'e' | b'E')) {
        if let Ok(n) = text.parse() {
            return Ok(Value::Int(n));
        }
        if let Ok(n) = text.parse() {
            return Ok(Value::Uint(n));
        }
    }
    match text.parse::<f64>() {
        Ok(n) if n.is_finite() => Ok(Value::Double(n)),
        // It could not be written again.
        _ => Err(wrong(format_args!("stray '{text}'"))),
    }
}

/// Not for texts, in any way of writing them.
fn no_character(c: u32) -> bool {
    (0xfdd0..=0xfdef).contains(&c) || c & 0xfffe == 0xfffe
}

/// Four digits at the beginning of `b`.
fn hex(b: &[u8]) -> Option<u32> {
    b.get(..4)?.iter().try_fold(0, |n, &c| Some(n << 4 | (c as char).to_digit(16)?))
}

/// What a text says. `b`: with its quotes.
fn text(b: &[u8]) -> Result<String> {
    let inner = &b[1..b.len() - 1];
    if let Ok(s) = std::str::from_utf8(inner)
        && !inner.contains(&b'\\')
        && (inner.is_ascii() || !s.chars().any(|c| no_character(c.into())))
    {
        return Ok(s.to_string());
    }
    let mut out = String::with_capacity(inner.len());
    let mut i = 1;
    let end = b.len() - 1;
    while i < end {
        let c = b[i];
        if c == b'\\' {
            i += 2;
            out.push(match b[i - 1] {
                c @ (b'"' | b'\'' | b'\\' | b'/') => c as char,
                b'b' => '\u{8}',
                b'f' => '\u{c}',
                b'n' => '\n',
                b'r' => '\r',
                b't' => '\t',
                b'u' => {
                    let bad = |upto: usize| wrong(format_args!("{} is not a valid Unicode character", show(&b[i - 2..upto.min(b.len())])));
                    let first = hex(&b[i..]).ok_or_else(|| bad(i + 4))?;
                    let mut whole = first;
                    let mut after = i + 4;
                    if (0xd800..0xdc00).contains(&first) {
                        let second = b[after..].strip_prefix(b"\\u").and_then(hex).filter(|s| (0xdc00..0xe000).contains(s));
                        whole = 0x10000 + ((first - 0xd800) << 10) + (second.ok_or_else(|| bad(after))? - 0xdc00);
                        after += 6;
                    }
                    let c = char::from_u32(whole).filter(|_| !no_character(whole)).ok_or_else(|| bad(after))?;
                    i = after;
                    c
                }
                _ => return Err(wrong("invalid escape sequence in string")),
            });
        } else if c < 0x80 {
            let n = b[i..end].iter().position(|&c| c == b'\\' || c >= 0x80).unwrap_or(end - i);
            out.push_str(&show(&b[i..i + n]));
            i += n;
        } else if b[i..end].starts_with(&[0xc0, 0x80]) {
            // A zero, as some write it.
            out.push('\0');
            i += 2;
        } else {
            let n = match c {
                ..=0xdf => 2,
                0xe0..=0xef => 3,
                _ => 4,
            };
            let one = b[i..end].get(..n).and_then(|b| std::str::from_utf8(b).ok()).and_then(|s| s.chars().next());
            out.push(one.filter(|&c| !no_character(c.into())).ok_or_else(|| wrong("invalid UTF-8 sequence in string"))?);
            i += n;
        }
    }
    Ok(out)
}

enum Open {
    /// With the key whose value comes now.
    Object(Object, Option<String>),
    List(Vec<Value>),
}

#[derive(Clone, Copy, Default)]
enum Want {
    #[default]
    Value,
    /// It has just begun, and can end as well.
    ValueOrEnd,
    Colon,
    CommaOrEnd,
}

/// One value, token by token. A fault is kept until the value ends, because a stray byte later in it is told before.
#[derive(Default)]
struct Build {
    open: Vec<Open>,
    want: Want,
    /// Still open. Below 0 if more were closed.
    braces: isize,
    brackets: isize,
    pieces: usize,
    bytes: usize,
    fault: Option<Error>,
    whole: Option<Value>,
}

impl Build {
    fn begun(&self) -> bool {
        self.pieces > 0
    }

    /// Puts a value where it goes.
    fn put(&mut self, value: Value) -> Result<()> {
        self.want = Want::CommaOrEnd;
        match self.open.last_mut() {
            None => self.whole = Some(value),
            Some(Open::List(l)) => l.push(value),
            Some(Open::Object(o, key)) => match (key.take(), value) {
                (None, Value::Text(k)) => {
                    *key = Some(k);
                    self.want = Want::Colon;
                }
                (None, _) => return Err(wrong("key is not a string in object")),
                (Some(k), _) if o.has(&k) => return Err(wrong("duplicate key")),
                (Some(k), v) => {
                    o.set(&k, v);
                }
            },
        }
        Ok(())
    }

    fn close(&mut self) -> Result<()> {
        match self.open.pop() {
            Some(Open::Object(o, _)) => self.put(Value::Object(o)),
            Some(Open::List(l)) => self.put(Value::List(l)),
            None => Err(wrong("expecting value")),
        }
    }

    fn step(&mut self, token: Token) -> Result<()> {
        let list = matches!(self.open.last(), Some(Open::List(_)));
        let end = matches!(token, Token::Mark(c) if c == if list { b']' } else { b'}' });
        match self.want {
            Want::Colon => match token {
                Token::Mark(b':') => self.want = Want::Value,
                _ => return Err(wrong("missing : in object pair")),
            },
            Want::CommaOrEnd => match token {
                Token::Mark(b',') => self.want = Want::Value,
                _ if end => return self.close(),
                _ => return Err(wrong(if list { "expected separator in list" } else { "expected separator in dict" })),
            },
            Want::ValueOrEnd if end => return self.close(),
            Want::Value | Want::ValueOrEnd => {
                let value = match token {
                    Token::Mark(b'{') => {
                        self.open.push(Open::Object(Object::new(), None));
                        self.want = Want::ValueOrEnd;
                        return Ok(());
                    }
                    Token::Mark(b'[') => {
                        self.open.push(Open::List(Vec::new()));
                        self.want = Want::ValueOrEnd;
                        return Ok(());
                    }
                    Token::Mark(_) => return Err(wrong("expecting value")),
                    Token::Word(b"null") => Value::Null,
                    Token::Word(b"true") => Value::Bool(true),
                    Token::Word(b"false") => Value::Bool(false),
                    Token::Word(w) => return Err(wrong(format_args!("invalid keyword '{}'", show(w)))),
                    Token::Number(n) => number(n)?,
                    Token::Text(t) => Value::Text(text(t)?),
                };
                return self.put(value);
            }
        }
        Ok(())
    }

    /// `Some`: the value has ended, well or badly.
    fn token(&mut self, token: Token, len: usize) -> Option<Result<Value>> {
        self.pieces += 1;
        self.bytes += len;
        match token {
            Token::Mark(b'{') => self.braces += 1,
            Token::Mark(b'}') => self.braces -= 1,
            Token::Mark(b'[') => self.brackets += 1,
            Token::Mark(b']') => self.brackets -= 1,
            _ => {}
        }
        let over = if self.bytes > BYTES {
            "JSON token size limit exceeded"
        } else if self.pieces > PIECES {
            "JSON token count limit exceeded"
        } else if self.braces.max(0) + self.brackets.max(0) > DEPTH as isize {
            "JSON nesting depth limit exceeded"
        } else {
            ""
        };
        if !over.is_empty() {
            return Some(Err(Error::invalid(over)));
        }
        if self.fault.is_none()
            && let Err(e) = self.step(token)
        {
            self.fault = Some(e);
            self.open = Vec::new();
        }
        let ended = self.braces < 0 || self.brackets < 0 || (self.braces == 0 && self.brackets == 0);
        ended.then(|| self.end())
    }

    /// Nothing more comes.
    fn end(&mut self) -> Result<Value> {
        match self.fault.take() {
            Some(e) => Err(e),
            None => self.whole.take().ok_or_else(|| wrong("premature EOI")),
        }
    }
}

fn space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\r' | b'\n')
}

/// Reads from `at` until a value ends. `from`: of an unfinished token, how much was already looked at.
fn run(build: &mut Build, b: &[u8], at: &mut usize, from: &mut usize, end: bool) -> Option<Result<Value>> {
    loop {
        *at += b[*at..].iter().position(|&c| !space(c)).unwrap_or(b.len() - *at);
        let rest = &b[*at..];
        if rest.is_empty() {
            return (end && build.begun()).then(|| build.end());
        }
        match look(rest, *from, end) {
            Seen::Token(token, len) => {
                (*at, *from) = (*at + len, 0);
                if let Some(done) = build.token(token, len) {
                    return Some(done);
                }
            }
            Seen::Stray(len) => {
                (*at, *from) = (*at + len, 0);
                return Some(Err(if build.bytes + len > BYTES {
                    Error::invalid("JSON token size limit exceeded")
                } else {
                    wrong(format_args!("stray '{}'", show(&rest[..len])))
                }));
            }
            Seen::More(n) => {
                *from = n;
                return (build.bytes + rest.len() > BYTES).then(|| {
                    (*at, *from) = (b.len(), 0);
                    Err(Error::invalid("JSON token size limit exceeded"))
                });
            }
        }
    }
}

/// One value, and only space after it. The text of the error is that of the original.
pub fn parse(text: &[u8]) -> Result<Value> {
    let mut at = 0;
    match run(&mut Build::default(), text, &mut at, &mut 0, true) {
        None => Err(Error::invalid("Expecting a JSON value")),
        Some(Ok(_)) if text[at..].iter().any(|&c| !space(c)) => Err(Error::invalid("Expecting at most one JSON value")),
        Some(done) => done,
    }
}

/// Values that come one after another, in pieces of any size, as in the conversation with a machine.
/// What was pushed is kept until [`Reader::next`] looks at it: ask for all that there is after each push.
#[derive(Default)]
pub struct Reader {
    bytes: Vec<u8>,
    at: usize,
    from: usize,
    end: bool,
    /// After a stray byte, until something where a value may begin or end.
    skip: bool,
    build: Build,
}

impl Reader {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, bytes: &[u8]) {
        if self.at > 0 {
            self.bytes.drain(..self.at);
            self.at = 0;
        }
        if self.bytes.is_empty() {
            // After a large value its room is given back.
            self.bytes.shrink_to(1 << 16);
        }
        self.bytes.extend_from_slice(bytes);
    }

    /// No more will come.
    pub fn end(&mut self) {
        self.end = true;
    }

    /// The next whole value, or what was wrong; after an error it goes on where the original would. `None`: more bytes are needed.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Option<Result<Value>> {
        if self.skip {
            let rest = &self.bytes[self.at..];
            let stop = rest.iter().position(|&c| matches!(c, b'{' | b'}' | b'[' | b']' | b',' | b':' | 0xfe..) || (c < 0x20 && c != b'\t'));
            self.at += stop.unwrap_or(rest.len());
            // A bracket, a comma or a colon is read; the others were only to stop here.
            let c = *self.bytes.get(self.at)?;
            self.at += usize::from(!(0x20..0xfe).contains(&c));
            self.skip = false;
        }
        let before = self.at;
        let done = run(&mut self.build, &self.bytes, &mut self.at, &mut self.from, self.end)?;
        // Told apart by where it stopped: a fault in a whole value ends with the value.
        let stray = done.is_err() && !self.ended();
        if stray {
            let last = self.bytes[before..self.at].last().copied().unwrap_or(0);
            self.skip = (0x20..0xfe).contains(&last) || last == b'\t';
        }
        self.build = Build::default();
        Some(done)
    }

    /// After asking for all that there is: nothing of another value has come yet.
    pub fn is_between(&self) -> bool {
        !self.build.begun() && self.bytes[self.at..].iter().all(|&c| space(c))
    }

    /// The brackets of the value were closed, or it had none.
    fn ended(&self) -> bool {
        let b = &self.build;
        b.begun() && (b.braces < 0 || b.brackets < 0 || (b.braces == 0 && b.brackets == 0))
    }
}

/// Seventeen digits, without zeros at the end: enough to read the same number again.
pub(super) fn double(n: f64) -> String {
    if !n.is_finite() {
        // Never a word that nobody can read.
        return "null".into();
    }
    let text = format!("{n:.16e}");
    let (digits, power) = text.split_once('e').unwrap_or((&text, "0"));
    let power: i32 = power.parse().unwrap_or(0);
    let trim = |s: &str| if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s.to_string() };
    if !(-4..17).contains(&power) {
        return format!("{}e{}{:02}", trim(digits), if power < 0 { '-' } else { '+' }, power.abs());
    }
    let (minus, digits) = digits.strip_prefix('-').map_or(("", digits), |d| ("-", d));
    let digits = digits.replace('.', "");
    let point = power + 1;
    minus.to_string()
        + &trim(&if point <= 0 {
            format!("0.{}{digits}", "0".repeat(point.unsigned_abs() as usize))
        } else {
            let (whole, part) = digits.split_at(point as usize);
            format!("{whole}.{part}")
        })
}

fn write_text(out: &mut String, text: &str) {
    out.push('"');
    let mut rest = text;
    while let Some(at) = rest.find(|c: char| !(' '..='~').contains(&c) || c == '"' || c == '\\') {
        out.push_str(&rest[..at]);
        let Some(c) = rest[at..].chars().next() else { break };
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ => {
                for unit in c.encode_utf16(&mut [0; 2]) {
                    // Writing in a String does not fail.
                    let _ = write!(out, "\\u{unit:04X}");
                }
            }
        }
        rest = &rest[at + c.len_utf8()..];
    }
    out.push_str(rest);
    out.push('"');
}

/// `level`: how many levels it is in, or `None` in one line.
fn write_value(out: &mut String, value: &Value, level: Option<usize>) {
    let inner = level.map(|l| l + 1);
    let line = |out: &mut String, level: Option<usize>| {
        if let Some(l) = level {
            out.push('\n');
            out.extend(std::iter::repeat_n("    ", l));
        }
    };
    let comma = |out: &mut String, first: bool| {
        if !first {
            out.push_str(if inner.is_some() { "," } else { ", " });
        }
        line(out, inner);
    };
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Int(n) => _ = write!(out, "{n}"),
        Value::Uint(n) => _ = write!(out, "{n}"),
        Value::Double(n) => out.push_str(&double(*n)),
        Value::Text(t) => write_text(out, t),
        Value::List(l) => {
            out.push('[');
            for (i, v) in l.iter().enumerate() {
                comma(out, i == 0);
                write_value(out, v, inner);
            }
            line(out, level);
            out.push(']');
        }
        Value::Object(o) => {
            out.push('{');
            for (i, (k, v)) in o.in_order().into_iter().enumerate() {
                comma(out, i == 0);
                write_text(out, k);
                out.push_str(": ");
                write_value(out, v, inner);
            }
            line(out, level);
            out.push('}');
        }
    }
}

/// `{"a": 1, "b": [1, 2]}`, in one line and in the order of the original.
pub fn line(value: &Value) -> String {
    let mut out = String::new();
    write_value(&mut out, value, None);
    out
}

/// In several lines, with four spaces for each level. Without an end of line at the end.
pub fn lines(value: &Value) -> String {
    let mut out = String::new();
    write_value(&mut out, value, Some(0));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(text: &[u8]) -> String {
        match parse(text) {
            Ok(v) => line(&v),
            Err(e) => e.to_string(),
        }
    }

    /// What the original answers, without `JSON parse error, ` in front.
    const FAULTS: &[(&str, &str)] = &[
        ("{", "premature EOI"),
        ("x", "invalid keyword 'x'"),
        ("{\"a\":1,\"a\":2}", "duplicate key"),
        ("{\"a\"}", "missing : in object pair"),
        ("{\"a\":}", "expecting value"),
        ("{\"a\":1,}", "expecting value"),
        ("{\"a\":1 \"b\"}", "expected separator in dict"),
        ("{1:1}", "key is not a string in object"),
        ("{[1,2]:1}", "key is not a string in object"),
        ("{[1 2]:1}", "expected separator in list"),
        ("[1,]", "expecting value"),
        ("[1 2]", "expected separator in list"),
        ("{\"a\":[}", "expecting value"),
        ("[nul]", "invalid keyword 'nul'"),
        ("[True]", "stray 'T'"),
        ("[-]", "stray '-]'"),
        ("[01]", "stray '01'"),
        ("[1.]", "stray '1.]'"),
        ("1e-", "stray '1e-'"),
        ("[.1]", "stray '.'"),
        ("[0x1]", "expected separator in list"),
        ("[\"\\x\"]", "invalid escape sequence in string"),
        ("[\"\\u12\"]", "\\u12\" is not a valid Unicode character"),
        ("[\"\\uD800\\u0041\"]", "\\uD800 is not a valid Unicode character"),
        ("[\"\\uDC00\"]", "\\uDC00 is not a valid Unicode character"),
        ("[\"\\uD83F\\uDFFF\"]", "\\uD83F\\uDFFF is not a valid Unicode character"),
        ("[\"\\uFDD0\"]", "\\uFDD0 is not a valid Unicode character"),
        ("\"abc", "stray '\"abc'"),
        ("\"a\tb\"", "stray '\"a\t'"),
        ("\"\\", "stray '\"\\'"),
        ("}@", "expecting value"),
        ("{\"a\" 1", "missing : in object pair"),
        ("{\"a\" 1]@", "missing : in object pair"),
        ("[[1}@", "expected separator in list"),
        ("[\"\\q\" @]", "stray '@'"),
        ("[\"\\q\", x]", "invalid escape sequence in string"),
        ("{\"a\":1,\"a\":2 3}", "duplicate key"),
        ("[x_]", "stray '_'"),
        ("[1e999]", "stray '1e999'"),
    ];

    #[test]
    fn faults() {
        for (text, fault) in FAULTS {
            assert_eq!(said(text.as_bytes()), format!("JSON parse error, {fault}"), "{text}");
        }
        for (text, fault) in [("", "Expecting a JSON value"), (" \n", "Expecting a JSON value"), ("{} @", "Expecting at most one JSON value"), ("1 2", "Expecting at most one JSON value")] {
            assert_eq!(said(text.as_bytes()), fault);
        }
        for b in [&b"\"\xc3\""[..], b"\"\xed\xa0\x80\"", b"\"\xc0\xaf\"", b"\"\xef\xbf\xbe\"", b"\"\xf5\x80\x80\x80\"", b"\"\x80\"", b"\"\xe2\x82\""] {
            assert_eq!(said(b), "JSON parse error, invalid UTF-8 sequence in string", "{b:?}");
        }
    }

    #[test]
    fn values() {
        for (text, out) in [
            ("[1,-0,18446744073709551615,18446744073709551616,-9223372036854775809]", "[1, 0, 18446744073709551615, 1.8446744073709552e+19, -9.2233720368547758e+18]"),
            ("[-32.12313,1.0,0.5,1e16,1e17,0.0001,0.00001,5e-324,2.98023223876953125e-8]", "[-32.123130000000003, 1, 0.5, 10000000000000000, 1e+17, 0.0001, 1.0000000000000001e-05, 4.9406564584124654e-324, 2.9802322387695312e-08]"),
            ("['a\"\\'',\"'\",\"\\/\\b\\f\\n\\r\\t\\u0000\\u00e9\\ud834\\udd1e\u{7f}\"]", "[\"a\\\"'\", \"'\", \"/\\b\\f\\n\\r\\t\\u0000\\u00E9\\uD834\\uDD1E\\u007F\"]"),
            (" { \"a\" : { } , \"b\" : [ ] , \"c\" : [true,false,null] } ", "{\"a\": {}, \"b\": [], \"c\": [true, false, null]}"),
        ] {
            assert_eq!(said(text.as_bytes()), out);
            assert_eq!(said(out.as_bytes()), out);
        }
        assert_eq!(parse(b"\"\xc0\x80\"").unwrap(), Value::Text("\0".into()));
        assert_eq!(lines(&parse(b"{\"a\":{},\"b\":[1,[]]}").unwrap()), "{\n    \"a\": {\n    },\n    \"b\": [\n        1,\n        [\n        ]\n    ]\n}");
        assert_eq!(line(&Value::Double(f64::NAN)), "null");
        assert_eq!(line(&Value::Double(-0.0)), "-0");
    }

    #[test]
    fn limits() {
        let deep = |n: usize| "[".repeat(n) + &"]".repeat(n);
        assert_eq!(said(deep(DEPTH).as_bytes()), deep(DEPTH));
        assert_eq!(said("[".repeat(DEPTH + 1).as_bytes()), "JSON nesting depth limit exceeded");
        assert_eq!(said(format!("[{}1]", "1,".repeat(PIECES / 2)).as_bytes()), "JSON token count limit exceeded");
        assert_eq!(said(b"\""), "JSON parse error, stray '\"'");
        let mut r = Reader::new();
        r.push(b"\"");
        let part = vec![b'a'; 1 << 20];
        let mut n = 0;
        let e = loop {
            r.push(&part);
            n += 1;
            if let Some(e) = r.next() {
                break e;
            }
        };
        assert_eq!((n, e.unwrap_err().to_string()), (64, "JSON token size limit exceeded".to_string()));
        r.push(b"aaa\n{}");
        assert_eq!(r.next().unwrap().unwrap(), Value::Object(Object::new()));
    }

    #[test]
    fn in_pieces() {
        let text = "{'a':[1.5e3,tru\u{e9}} {\"b\": \"x\\\"\u{e9}\"} 12 [1 2] \"s\" @ junk \n[] {\"a\"";
        let read = |size: usize| {
            let mut r = Reader::new();
            let mut all = Vec::new();
            for part in text.as_bytes().chunks(size) {
                r.push(part);
                while let Some(v) = r.next() {
                    all.push(v.map_or_else(|e| e.to_string(), |v| line(&v)));
                }
            }
            r.end();
            while let Some(v) = r.next() {
                all.push(v.map_or_else(|e| e.to_string(), |v| line(&v)));
            }
            all
        };
        let whole = read(1000);
        assert_eq!(whole.last().unwrap(), "JSON parse error, premature EOI");
        assert!(whole.contains(&"{\"b\": \"x\\\"\\u00E9\"}".to_string()) && whole.contains(&"[]".to_string()), "{whole:?}");
        for size in 1..20 {
            assert_eq!(read(size), whole, "{size}");
        }
    }

    /// Any tree that is written is read again as it was, and nothing that is cut or changed makes it fail in another way than with an error.
    #[test]
    fn there_and_back() {
        let mut seed = 1u64;
        let mut next = |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        fn make(next: &mut dyn FnMut(u64) -> u64, depth: u32) -> Value {
            match next(if depth > 5 { 6 } else { 8 }) {
                0 => Value::Null,
                1 => Value::Bool(next(2) == 1),
                2 => (next(u64::MAX) as i64 >> next(64)).into(),
                3 => next(u64::MAX).into(),
                4 => Value::Double(f64::from_bits(next(u64::MAX))),
                5 => Value::Text((0..next(12)).filter_map(|_| char::from_u32((next(0x110000) >> next(20)) as u32)).filter(|c| !no_character(*c as u32)).collect()),
                6 => Value::List((0..next(6)).map(|_| make(next, depth + 1)).collect()),
                _ => {
                    let mut o = Object::new();
                    for _ in 0..next(25) {
                        let k = next(1000).to_string();
                        o.set(&k, make(next, depth + 1));
                    }
                    Value::Object(o)
                }
            }
        }
        for _ in 0..3000 {
            let v = make(&mut next, 0);
            let text = lines(&v);
            // A double that is a whole number comes back as one, and what is not finite as nothing: written once, it stays.
            let again = parse(text.as_bytes()).unwrap();
            assert_eq!(lines(&again), text);
            assert_eq!(line(&parse(line(&v).as_bytes()).unwrap()), line(&v));
            let mut bytes = text.into_bytes();
            let at = next(bytes.len() as u64) as usize;
            bytes[at] = next(256) as u8;
            _ = parse(&bytes);
            bytes.truncate(at);
            _ = parse(&bytes);
        }
    }
}
