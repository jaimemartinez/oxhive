// Own
//! From a tree to values with a type, with the errors that say where: `Parameter 'a[1].b' is missing`.

use super::keyval::Read;
use super::{Object, Value, number};
use crate::{Error, Result};

/// The members of one object. Each is asked for by its name, and [`Fields::end`] says which one nobody asked for.
/// Those that say `may_` give `None` if it is not there; the others say `Parameter 'X' is missing`.
pub struct Fields<'a> {
    of: &'a Object,
    /// With its point at the end, or nothing.
    path: String,
    texts: bool,
    asked: Vec<&'a str>,
}

/// One value of a list.
pub struct Item<'a> {
    value: &'a Value,
    path: String,
    texts: bool,
}

fn missing(path: &str) -> Error {
    Error::invalid(format!("Parameter '{path}' is missing"))
}

fn not_a(path: &str, kind: &str) -> Error {
    Error::invalid(format!("Invalid parameter type for '{path}', expected: {kind}"))
}

/// Where a single value goes there is something else, or a value of another type.
fn not_one(value: &Value, path: &str, texts: bool, kind: &str) -> Error {
    match value {
        Value::Object(_) | Value::List(_) if texts => Error::invalid(format!("Parameters '{path}.*' are unexpected")),
        _ => not_a(path, kind),
    }
}

fn one_text<'a>(value: &'a Value, path: &str, texts: bool) -> Result<&'a str> {
    value.text().ok_or_else(|| not_one(value, path, texts, "string"))
}

fn one_group<'a>(value: &'a Value, path: &str, texts: bool) -> Result<Fields<'a>> {
    let of = value.object().ok_or_else(|| not_a(path, "object"))?;
    Ok(Fields { of, path: format!("{path}."), texts, asked: Vec::new() })
}

impl<'a> Fields<'a> {
    /// Values with a type, as those of a command.
    pub fn json(of: &'a Object) -> Self {
        Self { of, path: String::new(), texts: false, asked: Vec::new() }
    }
    /// All values are texts, as `--object` without JSON.
    pub fn texts(of: &'a Object) -> Self {
        Self { of, path: String::new(), texts: true, asked: Vec::new() }
    }
    pub fn of(read: &'a Read) -> Self {
        if read.json { Self::json(&read.tree) } else { Self::texts(&read.tree) }
    }
    /// The tree of a [`super::Flat`], where all are texts too.
    pub fn flat(tree: &'a Value) -> Result<Self> {
        tree.object().map(Self::texts).ok_or_else(|| not_a("<anonymous>", "object"))
    }

    pub fn has(&self, key: &str) -> bool {
        self.of.has(key)
    }

    fn path(&self, key: &str) -> String {
        format!("{}{key}", self.path)
    }

    fn ask(&mut self, key: &str) -> Option<&'a Value> {
        let of = self.of;
        let (key, value) = of.member(key)?;
        self.asked.push(key);
        Some(value)
    }

    pub fn may_text(&mut self, key: &str) -> Result<Option<&'a str>> {
        self.ask(key).map(|v| one_text(v, &self.path(key), self.texts)).transpose()
    }
    pub fn text(&mut self, key: &str) -> Result<&'a str> {
        self.may_text(key)?.ok_or_else(|| missing(&self.path(key)))
    }

    /// `kind`: its name in JSON. `said`: what is said of a text that does not convert.
    fn convert<T>(&mut self, key: &str, kind: &str, said: &str, typed: impl Fn(&Value) -> Option<T>, read: impl Fn(&str) -> Option<T>) -> Result<Option<T>> {
        let Some(value) = self.ask(key) else { return Ok(None) };
        let path = self.path(key);
        let found = match value {
            Value::Text(t) if self.texts => read(t).ok_or_else(|| match said {
                "" => not_a(&path, kind),
                _ => Error::invalid(format!("Parameter '{path}' expects {said}")),
            })?,
            _ if self.texts => return Err(not_one(value, &path, true, kind)),
            _ => typed(value).ok_or_else(|| not_a(&path, kind))?,
        };
        Ok(Some(found))
    }

    pub fn may_switch(&mut self, key: &str) -> Result<Option<bool>> {
        self.convert(key, "boolean", "'on' or 'off'", |v| if let Value::Bool(b) = v { Some(*b) } else { None }, number::yes)
    }
    pub fn may_int(&mut self, key: &str) -> Result<Option<i64>> {
        self.convert(key, "integer", "integer", |v| if let Value::Int(n) = v { Some(*n) } else { None }, |t| number::signed(t).ok())
    }
    /// One of fewer bits, that `kind` names: `uint16_t`, `int32_t`...
    pub fn may_within(&mut self, key: &str, kind: &str, from: i64, to: i64) -> Result<Option<i64>> {
        match self.may_int(key)? {
            Some(n) if !(from..=to).contains(&n) => Err(Error::invalid(format!("Parameter '{}' expects {kind}", self.path(key)))),
            n => Ok(n),
        }
    }
    /// A negative one is its complement to 2^64, for those who send a -1 as a mark.
    pub fn may_uint(&mut self, key: &str) -> Result<Option<u64>> {
        self.convert(key, "integer", "uint64", unsigned, |t| number::whole(t).ok())
    }
    pub fn may_size(&mut self, key: &str) -> Result<Option<u64>> {
        self.convert(key, "integer", "size", unsigned, |t| number::bytes(t).ok())
    }
    pub fn may_double(&mut self, key: &str) -> Result<Option<f64>> {
        let typed = |v: &Value| match v {
            Value::Int(n) => Some(*n as f64),
            Value::Uint(n) => Some(*n as f64),
            Value::Double(n) => Some(*n),
            _ => None,
        };
        self.convert(key, "number", "", typed, |t| t.trim_start().parse().ok().filter(|n: &f64| n.is_finite()))
    }

    /// Its place in `names`. `Parameter 'X' does not accept value 'Y'`, where X is only its name and not where it is.
    pub fn may_choice(&mut self, key: &str, names: &[&str]) -> Result<Option<usize>> {
        let Some(text) = self.may_text(key)? else { return Ok(None) };
        let place = names.iter().position(|n| *n == text);
        place.map(Some).ok_or_else(|| Error::invalid(format!("Parameter '{key}' does not accept value '{text}'")))
    }
    pub fn choice(&mut self, key: &str, names: &[&str]) -> Result<usize> {
        self.may_choice(key, names)?.ok_or_else(|| missing(&self.path(key)))
    }

    pub fn may_group(&mut self, key: &str) -> Result<Option<Fields<'a>>> {
        self.ask(key).map(|v| one_group(v, &self.path(key), self.texts)).transpose()
    }
    pub fn may_list(&mut self, key: &str) -> Result<Option<Vec<Item<'a>>>> {
        let Some(value) = self.ask(key) else { return Ok(None) };
        let path = self.path(key);
        let list = value.list().ok_or_else(|| not_a(&path, "array"))?;
        let texts = self.texts;
        let place = |i: usize| if texts { format!("{path}.{i}") } else { format!("{path}[{i}]") };
        Ok(Some(list.iter().enumerate().map(|(i, value)| Item { value, path: place(i), texts }).collect()))
    }
    /// Whatever it is.
    pub fn may_any(&mut self, key: &str) -> Option<&'a Value> {
        self.ask(key)
    }

    /// `Parameter 'X' is unexpected` for one that nobody asked for.
    pub fn end(self) -> Result<()> {
        match self.of.iter().find(|(k, _)| !self.asked.contains(k)) {
            Some((k, _)) => Err(Error::invalid(format!("Parameter '{}' is unexpected", self.path(k)))),
            None => Ok(()),
        }
    }
}

fn unsigned(v: &Value) -> Option<u64> {
    match v {
        Value::Int(n) => Some(*n as u64),
        Value::Uint(n) => Some(*n),
        _ => None,
    }
}

impl<'a> Item<'a> {
    pub fn fields(&self) -> Result<Fields<'a>> {
        one_group(self.value, &self.path, self.texts)
    }
    pub fn text(&self) -> Result<&'a str> {
        one_text(self.value, &self.path, self.texts)
    }
}
