// Own
//! `a.b=1,a.c.0=x`: keys with dots that make a tree, where each value is a text.

use super::{Object, Value, json, opts};
use crate::{Error, Result};

/// What was read, and what [`super::Fields`] needs to know of where it came from.
#[derive(Clone, Debug, Default)]
pub struct Read {
    pub tree: Object,
    /// It came as JSON, so its values have a type. If not, all of them are texts.
    pub json: bool,
    /// `help` or `?` was among the pieces.
    pub help: bool,
}

/// The longest piece of a key.
const LONGEST: usize = 127;
/// The most pieces of a key. The original has no limit, and no option comes near.
pub(super) const DEEP: usize = 256;

/// How long the name at the beginning of `text` is: a letter, and then letters, digits, `-` and `_`. It can have `__domain.name_` in front.
fn name(text: &str) -> Option<usize> {
    let letters = |t: &str| {
        let n = t.bytes().position(|c| !(c.is_ascii_alphanumeric() || c == b'-' || c == b'_')).unwrap_or(t.len());
        t.starts_with(|c: char| c.is_ascii_alphabetic()).then_some(n)
    };
    match text.strip_prefix("__") {
        None => letters(text),
        Some(rest) => {
            let domain = rest.bytes().position(|c| !(c.is_ascii_alphanumeric() || c == b'-' || c == b'.')).filter(|&n| rest.as_bytes()[n] == b'_')?;
            Some(domain + 3 + letters(&rest[domain + 1..])?)
        }
    }
}

/// The key in its pieces. Places in a list lose the zeros in front.
fn split(key: &str) -> Result<Vec<&str>> {
    let bad = || Error::invalid(format!("Invalid parameter '{key}'"));
    let long = |what: &str, x: &str| Error::invalid(format!("Parameter {what}'{x}' is too long"));
    let mut all = Vec::new();
    let mut rest = key;
    loop {
        let digits = rest.bytes().position(|c| !c.is_ascii_digit()).unwrap_or(rest.len());
        let len = if digits > 0 && !all.is_empty() { digits } else { name(rest).ok_or_else(bad)? };
        let (piece, after) = rest.split_at(len);
        if !(after.is_empty() || after.starts_with('.')) {
            return Err(bad());
        }
        if len > LONGEST {
            return Err(long(if len == key.len() { "" } else { "fragment " }, piece));
        }
        if all.len() == DEEP {
            return Err(long("", key));
        }
        all.push(if digits == len && len > 0 { piece.trim_start_matches('0') } else { piece });
        match after.strip_prefix('.') {
            Some(r) => rest = r,
            None => return Ok(all),
        }
    }
}

/// A place in a list is kept as a number, and as `0` what `trim_start_matches` left empty.
fn key_of(piece: &str) -> &str {
    if piece.is_empty() { "0" } else { piece }
}

fn mixed(pieces: &[&str]) -> Error {
    let path: Vec<&str> = pieces.iter().map(|p| key_of(p)).collect();
    Error::invalid(format!("Parameters '{}.*' used inconsistently", path.join(".")))
}

/// The object where the last piece goes.
fn inside<'a>(tree: &'a mut Object, pieces: &[&str]) -> Result<&'a mut Object> {
    let mut at = tree;
    let before = pieces.split_last().map_or(&[][..], |(_, before)| before);
    for (i, piece) in before.iter().enumerate() {
        let key = key_of(piece);
        if !at.has(key) {
            at.set(key, Value::Object(Object::new()));
        }
        match at.get_mut(key) {
            Some(Value::Object(o)) => at = o,
            _ => return Err(mixed(&pieces[..=i])),
        }
    }
    Ok(at)
}

fn put(tree: &mut Object, pieces: &[&str], value: String) -> Result<()> {
    let at = inside(tree, pieces)?;
    let Some(last) = pieces.last() else { return Ok(()) };
    match at.get(key_of(last)) {
        Some(Value::Object(_)) => Err(mixed(pieces)),
        _ => {
            at.set(key_of(last), Value::Text(value));
            Ok(())
        }
    }
}

/// Objects whose keys are numbers become lists. No deeper than [`DEEP`], as `split` leaves them.
fn lists(mut tree: Object, path: &str) -> Result<Value> {
    let mut all = Object::new();
    let mut places: Vec<(Box<str>, Value)> = Vec::new();
    for (key, value) in tree.take_all(|_| true) {
        let value = match value {
            Value::Object(o) => lists(o, &format!("{path}{key}."))?,
            v => v,
        };
        if key.starts_with(|c: char| c.is_ascii_digit()) {
            places.push((key, value));
        } else {
            all.set(&key, value);
        }
    }
    if places.is_empty() {
        return Ok(Value::Object(all));
    }
    if !all.is_empty() {
        return Err(Error::invalid(format!("Parameters '{path}*' used inconsistently")));
    }
    // Without zeros in front, the shorter one is smaller.
    places.sort_by(|(a, _), (b, _)| a.len().cmp(&b.len()).then(a.cmp(b)));
    match places.iter().enumerate().find(|(i, (k, _))| **k != *i.to_string()) {
        Some((i, _)) => Err(Error::invalid(format!("Parameter '{path}{i}' missing"))),
        None => Ok(Value::List(places.into_iter().map(|(_, v)| v).collect())),
    }
}

/// `implied`: the key of a first piece that is only a value.
pub fn parse(text: &str, implied: Option<&str>) -> Result<Read> {
    let mut read = Read::default();
    let (mut rest, mut implied) = (text, implied);
    while !rest.is_empty() {
        let end = rest.find(['=', ',']).unwrap_or(rest.len());
        let (word, after) = rest.split_at(end);
        let next = after.strip_prefix(',').unwrap_or(after);
        let implied = implied.take();
        if !after.starts_with('=') && matches!(word, "help" | "?") {
            read.help = true;
            rest = next;
        } else if let (Some(key), false, false) = (implied, after.starts_with('='), word.is_empty()) {
            put(&mut read.tree, &[key], word.to_string())?;
            rest = next;
        } else {
            let pieces = split(word)?;
            let Some(after) = after.strip_prefix('=') else {
                // Told first, if both are wrong.
                inside(&mut read.tree, &pieces)?;
                return Err(Error::invalid(format!("Expected '=' after parameter '{word}'")));
            };
            let (value, after) = opts::value(after);
            put(&mut read.tree, &pieces, value)?;
            rest = after;
        }
    }
    let tree = std::mem::take(&mut read.tree);
    if let Value::Object(o) = lists(tree, "")? {
        read.tree = o;
    }
    Ok(read)
}

/// The same, or JSON if it begins with `{`.
pub fn parse_or_json(text: &str, implied: Option<&str>) -> Result<Read> {
    if !text.starts_with('{') {
        return parse(text, implied);
    }
    match json::parse(text.as_bytes())? {
        Value::Object(tree) => Ok(Read { tree, json: true, help: false }),
        // It begins with a bracket.
        _ => Err(Error::invalid("Invalid JSON object given")),
    }
}

/// `Help is not available for this option`.
pub fn no_help() -> Error {
    Error::invalid("Help is not available for this option")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(text: &str) -> String {
        match parse(text, Some("type")) {
            Ok(r) => json::line(&Value::Object(r.tree)) + if r.help { " help" } else { "" },
            Err(e) => e.to_string(),
        }
    }

    #[test]
    fn as_the_original() {
        let long = "k".repeat(128);
        for (text, answer) in [
            ("", "{}"),
            ("x", "{\"type\": \"x\"}"),
            (",", "Invalid parameter ''"),
            ("=x", "Invalid parameter ''"),
            ("x,", "{\"type\": \"x\"}"),
            ("x,,a=1", "Invalid parameter ''"),
            ("x,data=a,,b,", "{\"type\": \"x\", \"data\": \"a,b\"}"),
            ("a.b=1,a=2", "Parameters 'a.*' used inconsistently"),
            ("a=1,a.b=2", "Parameters 'a.*' used inconsistently"),
            ("a.0=1,a.b=2", "Parameters 'a.*' used inconsistently"),
            ("a.0.b=1,a.0=2", "Parameters 'a.0.*' used inconsistently"),
            ("a.b.0=1,a.b.c=1", "Parameters 'a.b.*' used inconsistently"),
            ("a.0=1,a.2=2", "Parameter 'a.1' missing"),
            ("a.99999999999999999999=1", "Parameter 'a.0' missing"),
            ("list.01=x", "Parameter 'list.0' missing"),
            ("a.1=1,a.00=2,a.0=3", "{\"a\": [\"3\", \"1\"]}"),
            ("a=1,a=2", "{\"a\": \"2\"}"),
            ("x,a=,a.b", "Parameters 'a.*' used inconsistently"),
            ("x,a.b=,a", "Expected '=' after parameter 'a'"),
            ("an,noaus", "Expected '=' after parameter 'noaus'"),
            ("foo,1=1", "Invalid parameter '1'"),
            ("a..b=1", "Invalid parameter 'a..b'"),
            ("a.=1", "Invalid parameter 'a.'"),
            ("a.0a=1", "Invalid parameter 'a.0a'"),
            ("__a.b=1", "Invalid parameter '__a.b'"),
            ("__=1", "Invalid parameter '__'"),
            ("__org_=1", "Invalid parameter '__org_'"),
            ("__a_b=1", "{\"__a_b\": \"1\"}"),
            ("a.b.__org.x_b.c=1", "{\"a\": {\"b\": {\"__org.x_b\": {\"c\": \"1\"}}}}"),
            ("x,help", "{\"type\": \"x\"} help"),
            ("help", "{} help"),
            ("help.x", "{\"type\": \"help.x\"}"),
            ("help=on", "{\"help\": \"on\"}"),
            ("?=1", "Invalid parameter '?'"),
            ("secret,foo,help", "Expected '=' after parameter 'foo'"),
        ] {
            assert_eq!(said(text), answer, "{text}");
        }
        assert_eq!(said(&format!("{long}=1")), format!("Parameter '{long}' is too long"));
        assert_eq!(said(&format!("a.{long}=1")), format!("Parameter fragment '{long}' is too long"));
        let deep = "a".to_string() + &".a".repeat(DEEP);
        assert!(said(&format!("{deep}=1")).ends_with("is too long"));
        assert!(said(&format!("{}=1", &deep[4..])).starts_with("{\"a\": {"));
    }
}
