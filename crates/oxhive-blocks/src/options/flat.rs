// Own
//! The options of a disk as one flat set of keys with dots (`file.driver`, `server.0.host`), from wherever they came. Whoever opens a disk
//! takes out what it knows, and what remains at the end is an error.

use super::{Object, Opts, Value, json, number};
use crate::{Error, Result};
use std::borrow::Cow;
use std::collections::BTreeMap;

/// The values are never objects or lists, but for the empty ones.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Flat(Object);

/// What is below a disk, as `file` or `backing`.
#[derive(Clone, Debug, PartialEq)]
pub enum Child {
    /// `file=NAME`: a disk that is already open, by its name.
    Named(String),
    /// `file.driver=...`, without the `file.`
    Options(Flat),
    /// A `null`, which for `backing` says that there is none.
    Nothing,
}

impl From<&Opts> for Flat {
    fn from(opts: &Opts) -> Self {
        Self(opts.all.iter().map(|(k, v)| (&**k, Value::from(&**v))).collect())
    }
}

/// What a value is when it is written as an option. `None`: it is not one.
fn as_text(value: &Value) -> Option<Cow<'_, str>> {
    Some(match value {
        Value::Text(t) => Cow::from(&**t),
        Value::Bool(b) => (if *b { "on" } else { "off" }).into(),
        Value::Int(n) => n.to_string().into(),
        Value::Uint(n) => n.to_string().into(),
        Value::Double(n) => json::double(*n).into(),
        Value::Null | Value::List(_) | Value::Object(_) => return None,
    })
}

/// The number of a place in a list.
fn place(key: &str) -> Option<usize> {
    (!key.is_empty() && key.bytes().all(|c| c.is_ascii_digit())).then(|| key.parse().ok()).flatten()
}

impl Flat {
    pub fn new() -> Self {
        Self::default()
    }

    /// The options inside of a name `json:{...}`. `None`: it is an ordinary name.
    pub fn of_name(name: &str) -> Result<Option<Self>> {
        let Some(text) = name.strip_prefix("json:") else { return Ok(None) };
        match json::parse(text.as_bytes()).map_err(|e| e.before("Could not parse the JSON options: "))? {
            Value::Object(tree) => Self::of_tree(&tree).map(Some),
            _ => Err(Error::invalid("Invalid JSON object given")),
        }
    }

    /// `{"a": {"b": 1}}` and `{"a.b": 1}` are the same. Both at once are an error: which one is meant is not known.
    pub fn of_tree(tree: &Object) -> Result<Self> {
        let mut flat = Self::new();
        // Of the keys, that a few long ones do not take all of the memory when many are inside of them.
        let mut room = json::BYTES;
        flat.add(tree.iter().map(|(k, v)| (Cow::from(k), v)), "", &mut room)?;
        Ok(flat)
    }

    /// As deep as the tree, which its reader has limited.
    fn add<'a>(&mut self, members: impl Iterator<Item = (Cow<'a, str>, &'a Value)>, path: &str, room: &mut usize) -> Result<()> {
        for (key, value) in members {
            let key = format!("{path}{key}");
            *room = room.checked_sub(key.len()).ok_or_else(|| Error::invalid("The names of the options are too long"))?;
            match value {
                Value::Object(o) if !o.is_empty() => {
                    let all: Vec<_> = o.iter().map(|(k, v)| (Cow::from(k), v)).collect();
                    self.add(all.into_iter(), &(key + "."), room)?;
                }
                Value::List(l) if !l.is_empty() => {
                    let all: Vec<_> = l.iter().enumerate().map(|(i, v)| (Cow::from(i.to_string()), v)).collect();
                    self.add(all.into_iter(), &(key + "."), room)?;
                }
                _ if self.has(&key) => return Err(Error::invalid(format!("Option '{key}' is given twice"))),
                v => self.set(&key, v.clone()),
            }
        }
        Ok(())
    }

    /// All of `over` too, which wins where both have one.
    pub fn over(&mut self, over: Flat) {
        for (k, v) in over.iter() {
            self.set(k, v.clone());
        }
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn has(&self, key: &str) -> bool {
        self.0.has(key)
    }
    pub fn set(&mut self, key: &str, value: impl Into<Value>) {
        self.0.set(key, value.into());
    }
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = (&str, &Value)> {
        self.0.iter()
    }

    /// Takes out a text that has to be one, as the name of a driver or of a file: a number stays, and nobody will know it.
    pub fn name(&mut self, key: &str) -> Option<String> {
        self.0.get(key)?.text()?;
        match self.0.take(key) {
            Some(Value::Text(t)) => Some(t),
            _ => None,
        }
    }

    // Each of these takes the option out. The types are mixed on purpose: 42 and "42", true and "on" are the same. A `null` or an empty
    // object or list is as if it was not there.
    fn one<T>(&mut self, key: &str, read: impl Fn(&str, &str) -> Result<T>) -> Result<Option<T>> {
        let value = self.0.take(key);
        value.as_ref().and_then(as_text).map(|t| read(key, &t)).transpose()
    }
    pub fn text(&mut self, key: &str) -> Result<Option<String>> {
        self.one(key, |_, t| Ok(t.to_string()))
    }
    pub fn switch(&mut self, key: &str) -> Result<Option<bool>> {
        self.one(key, number::switch)
    }
    pub fn number(&mut self, key: &str) -> Result<Option<u64>> {
        self.one(key, number::number)
    }
    pub fn size(&mut self, key: &str) -> Result<Option<u64>> {
        self.one(key, number::size)
    }

    /// All that begin with `key.`, without it. Empty if there are none.
    pub fn group(&mut self, key: &str) -> Flat {
        let after = |k: &str| k.strip_prefix(key).and_then(|k| k.strip_prefix('.')).map(str::len);
        let all = self.0.take_all(|k| after(k).is_some());
        Self(all.iter().map(|(k, v)| (&k[key.len() + 1..], v.clone())).collect())
    }

    /// `KEY` or all of `KEY.*`; both: `Cannot reference an existing block device with additional options or a new filename`.
    pub fn child(&mut self, key: &str) -> Result<Option<Child>> {
        let own = self.0.take(key);
        let group = self.group(key);
        match own {
            Some(Value::Text(name)) if group.is_empty() => Ok(Some(Child::Named(name))),
            Some(Value::Text(_)) => Err(Error::invalid("Cannot reference an existing block device with additional options or a new filename")),
            Some(Value::Null) if group.is_empty() => Ok(Some(Child::Nothing)),
            _ => Ok((!group.is_empty()).then_some(Child::Options(group))),
        }
    }

    /// `KEY.0`, `KEY.1`..., until one is missing. What is after a hole stays.
    pub fn children(&mut self, key: &str) -> Result<Vec<Child>> {
        // An empty one says that there are none.
        if self.0.get(key).is_some_and(|v| as_text(v).is_none()) {
            self.0.take(key);
        }
        let mut places: BTreeMap<usize, Vec<(String, Value)>> = BTreeMap::new();
        let mut rest = Vec::new();
        for (k, v) in self.group(key).0.take_all(|_| true) {
            let (first, after) = k.split_once('.').map_or((&*k, None), |(a, b)| (a, Some(b)));
            match place(first).filter(|n| n.to_string() == first) {
                Some(n) => places.entry(n).or_default().push((after.map_or(String::new(), |a| format!(".{a}")), v)),
                None => rest.push((k.to_string(), v)),
            }
        }
        let mut all = Vec::new();
        for (n, members) in places {
            if n != all.len() {
                rest.extend(members.into_iter().map(|(k, v)| (format!("{n}{k}"), v)));
                continue;
            }
            // Again as `x` and `x.*`.
            let mut one = Self(members.iter().map(|(k, v)| (&**k, v.clone())).collect());
            match one.child("")? {
                Some(child) => all.push(child),
                None => return Err(Error::invalid(format!("A block device must be specified for \"{key}.{n}\""))),
            }
        }
        for (k, v) in rest {
            self.set(&format!("{key}.{k}"), v);
        }
        Ok(all)
    }

    /// Gives the value of an old name to the new one. `'NEW' and its alias 'OLD' can't be used at the same time`.
    pub fn rename(&mut self, old: &str, new: &str) -> Result<()> {
        if !self.has(old) {
            return Ok(());
        }
        if self.has(new) {
            return Err(Error::invalid(format!("'{new}' and its alias '{old}' can't be used at the same time")));
        }
        if let Some(v) = self.0.take(old) {
            self.set(new, v);
        }
        Ok(())
    }

    /// The tree again, with all values as texts, for [`super::Fields::flat`]: an object whose keys are all numbers is a list.
    /// Here two points together are one that does not separate.
    pub fn tree(self) -> Result<Value> {
        grow(self.0, super::keyval::DEEP)
    }

    /// Nothing is left. `format`: `Block format 'NAME' does not support the option 'X'`; if not, `Block protocol 'NAME' doesn't support the option 'X'`.
    pub fn done(&self, name: &str, format: bool) -> Result<()> {
        let Some((key, _)) = self.0.in_order().first().copied() else { return Ok(()) };
        Err(Error::invalid(if format {
            format!("Block format '{name}' does not support the option '{key}'")
        } else {
            format!("Block protocol '{name}' doesn't support the option '{key}'")
        }))
    }
}

/// The first piece of a key, with its points as they are meant, and what comes after it.
fn first(key: &str) -> (String, Option<&str>) {
    let mut from = 0;
    while let Some(at) = key[from..].find('.').map(|n| n + from) {
        if key[at + 1..].starts_with('.') {
            from = at + 2;
        } else {
            return (key[..at].replace("..", "."), Some(&key[at + 1..]));
        }
    }
    (key.replace("..", "."), None)
}

fn grow(mut flat: Object, depth: usize) -> Result<Value> {
    if depth == 0 {
        return Err(Error::invalid("The names of the options are too long"));
    }
    let mut all = Object::new();
    for (key, value) in flat.take_all(|_| true) {
        let mixed = || Error::invalid("Cannot mix scalar and non-scalar keys");
        let (piece, rest) = first(&key);
        // What is still to be grown is a tree in a list, so as not to take it for an empty object that was given.
        match (rest, all.get_mut(&piece)) {
            (None, None) => {
                all.set(&piece, as_text(&value).map(|t| Value::Text(t.into_owned())).unwrap_or(value));
            }
            (Some(rest), None) => {
                all.set(&piece, Value::List(vec![Value::Object(Object::new().with(rest, value))]));
            }
            (Some(rest), Some(Value::List(l))) => match l.first_mut() {
                Some(Value::Object(o)) => _ = o.set(rest, value),
                _ => return Err(mixed()),
            },
            _ => return Err(mixed()),
        }
    }
    let mut out = Object::new();
    for (key, value) in all.take_all(|_| true) {
        let value = match value {
            Value::List(mut l) if !l.is_empty() => match l.pop() {
                Some(Value::Object(o)) => grow(o, depth - 1)?,
                _ => Value::Null,
            },
            v => v,
        };
        out.set(&key, value);
    }
    let numbers = out.iter().filter(|(k, _)| place(k).is_some()).count();
    if numbers == 0 {
        return Ok(Value::Object(out));
    }
    if numbers < out.len() {
        return Err(Error::invalid("Cannot mix list and non-list keys"));
    }
    let mut places: Vec<(usize, Value)> = out.take_all(|_| true).into_iter().map(|(k, v)| (place(&k).unwrap_or(0), v)).collect();
    places.sort_by_key(|(n, _)| *n);
    let largest = places.last().map_or(0, |(n, _)| *n);
    if largest != places.len() - 1 {
        return Err(Error::invalid(format!("List indices are not contiguous, saw {} elements but {largest} largest index", places.len())));
    }
    if let Some((n, _)) = places.iter().enumerate().find(|(i, (n, _))| i != n) {
        return Err(Error::invalid(format!("Missing list index {n}")));
    }
    Ok(Value::List(places.into_iter().map(|(_, v)| v).collect()))
}

/// `json:{...}`, the name of a disk that no ordinary name would open again.
pub fn json_name(options: &Object) -> String {
    format!("json:{}", json::line(&Value::Object(options.clone())))
}

const HIDDEN: &str = "***";

/// Whether what a key keeps is to be hidden, and not only the name of a secret.
fn hidden(key: &str) -> bool {
    let last = key.rsplit('.').next().unwrap_or(key);
    last.ends_with("password") || last == "cookie" || last == "passphrase"
}

/// `user:password@` of an address.
fn shown_address(text: &str) -> Cow<'_, str> {
    let found = (|| {
        let host = text.find("://")? + 3;
        let end = text[host..].find(['/', '?', '#']).map_or(text.len(), |n| n + host);
        let at = text[host..end].rfind('@')? + host;
        let colon = text[host..at].find(':')? + host;
        Some((colon, at))
    })();
    match found {
        Some((colon, at)) => format!("{}:{HIDDEN}{}", &text[..colon], &text[at..]).into(),
        None => text.into(),
    }
}

/// Hides what has to be hidden. Whether there was anything.
fn hide(value: &mut Value, key: &str) -> bool {
    match value {
        Value::Object(o) => {
            let keys: Vec<String> = o.iter().map(|(k, _)| k.to_string()).collect();
            // A number inside of a list goes on with the name of the list.
            keys.iter().fold(false, |any, k| any | o.get_mut(k).is_some_and(|v| hide(v, k)))
        }
        Value::List(l) => l.iter_mut().fold(false, |any, v| any | hide(v, key)),
        Value::Null => false,
        v if hidden(key) => {
            *v = HIDDEN.into();
            true
        }
        Value::Text(t) => match shown_address(t) {
            Cow::Owned(new) => {
                *t = new;
                true
            }
            Cow::Borrowed(_) => false,
        },
        _ => false,
    }
}

/// The same name, to be shown or kept in a record: passwords and cookies inside of a `json:` or of an address are `***`.
pub fn shown(name: &str) -> String {
    let Some(text) = name.strip_prefix("json:") else { return shown_address(name).into_owned() };
    match json::parse(text.as_bytes()) {
        Ok(mut v) => {
            if hide(&mut v, "") {
                format!("json:{}", json::line(&v))
            } else {
                name.to_string()
            }
        }
        // It cannot be known where the value ends.
        Err(_) if ["password", "cookie", "passphrase", "@", "\\u"].iter().any(|k| name.contains(k)) => format!("json:{HIDDEN}"),
        Err(_) => name.to_string(),
    }
}

/// The same for the text of `--image-opts`.
pub fn shown_options(text: &str) -> String {
    let Ok(opts) = Opts::parse(text, Some("file")) else { return text.to_string() };
    if !opts.all.iter().any(|(k, v)| hidden(k) || matches!(shown_address(v), Cow::Owned(_))) {
        return text.to_string();
    }
    let one = |(k, v): &(String, String)| format!("{k}={}", if hidden(k) { HIDDEN.into() } else { super::opts::escaped(&shown_address(v)) });
    opts.all.iter().map(one).collect::<Vec<_>>().join(",")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(text: &str) -> Flat {
        Flat::of_name(&format!("json:{text}")).unwrap().unwrap()
    }
    fn back(f: Flat) -> String {
        f.tree().map_or_else(|e| e.to_string(), |v| json::line(&v))
    }

    #[test]
    fn names() {
        assert_eq!(Flat::of_name("json").unwrap(), None);
        assert_eq!(flat(r#"{"file": {"driver": "file"}, "x": [1, {"y": []}]}"#), flat(r#"{"file.driver": "file", "x.0": 1, "x.1.y": []}"#));
        for (text, said) in [
            ("{", "Could not parse the JSON options: JSON parse error, premature EOI"),
            ("[]", "Invalid JSON object given"),
            (r#"{"a.b": 1, "a": {"b": 2}}"#, "Option 'a.b' is given twice"),
        ] {
            assert_eq!(Flat::of_name(&format!("json:{text}")).unwrap_err().to_string(), said);
        }
        let long = "a".repeat(1 << 20);
        assert!(Flat::of_name(&format!("json:{{\"{long}\": [{}1]}}", "1,".repeat(100))).is_err());
    }

    #[test]
    fn values() {
        let mut f = flat(r#"{"a": 42, "b": true, "c": "1k", "d": null, "e": 0.42, "f": 1e3, "driver": 1, "g": {}}"#);
        assert_eq!((f.text("a").unwrap(), f.switch("b").unwrap(), f.size("c").unwrap(), f.size("d").unwrap()), (Some("42".into()), Some(true), Some(1024), None));
        assert_eq!(f.number("e").unwrap_err().to_string(), "Parameter 'e' expects a number");
        assert_eq!((f.number("f").unwrap(), f.name("driver"), f.switch("g").unwrap()), (Some(1000), None, None));
        assert_eq!(f.done("raw", true).unwrap_err().to_string(), "Block format 'raw' does not support the option 'driver'");
        assert_eq!(f.done("file", false).unwrap_err().to_string(), "Block protocol 'file' doesn't support the option 'driver'");
        assert_eq!(f.text("driver").unwrap(), Some("1".into()));
        f.done("raw", true).unwrap();
        let mut f = flat(r#"{"bps": 1, "iops": 1, "throttling.iops": 2}"#);
        f.rename("bps", "throttling.bps").unwrap();
        assert_eq!(f.rename("iops", "throttling.iops").unwrap_err().to_string(), "'throttling.iops' and its alias 'iops' can't be used at the same time");
        assert_eq!(f.group("throttling"), flat(r#"{"iops": 2, "bps": 1}"#));
        f.over(flat(r#"{"iops": 3, "z": 1}"#));
        assert_eq!(f, flat(r#"{"iops": 3, "z": 1}"#));
    }

    #[test]
    fn children() {
        let mut f = flat(r#"{"file": "a", "x.driver": "raw", "y": "a", "y.b": 1, "backing": null, "empty": {}, "c": ["n", {"driver": "raw"}], "c.3": "m", "c.x": 1}"#);
        assert_eq!(f.child("file").unwrap(), Some(Child::Named("a".into())));
        assert_eq!(f.child("x").unwrap(), Some(Child::Options(flat(r#"{"driver": "raw"}"#))));
        assert!(f.child("y").is_err());
        assert_eq!((f.child("backing").unwrap(), f.child("empty").unwrap(), f.child("none").unwrap()), (Some(Child::Nothing), None, None));
        assert_eq!(f.children("c").unwrap(), [Child::Named("n".into()), Child::Options(flat(r#"{"driver": "raw"}"#))]);
        assert_eq!(f, flat(r#"{"c.3": "m", "c.x": 1}"#));
        assert_eq!(f.children("none").unwrap(), []);
    }

    #[test]
    fn trees() {
        for (text, tree) in [
            (r#"{"a.b.c": 1, "a.b.d": true, "e": "x", "f": {}}"#, r#"{"a": {"b": {"c": "1", "d": "on"}}, "e": "x", "f": {}}"#),
            (r#"{"0": 1, "2": 3, "01": 2}"#, r#"["1", "2", "3"]"#),
            (r#"{"a..b": 1, "a.c..d.e": 2}"#, r#"{"a": {"c.d": {"e": "2"}}, "a.b": "1"}"#),
            (r#"{"0": 1, "b": 1}"#, "Cannot mix list and non-list keys"),
            (r#"{"0": 1, "2": 1}"#, "List indices are not contiguous, saw 2 elements but 2 largest index"),
            (r#"{"1": 1, "01": 1}"#, "Missing list index 0"),
            (r#"{"a": 1, "a.b": 1}"#, "Cannot mix scalar and non-scalar keys"),
            (r#"{"a.b": 1, "a": 1}"#, "Cannot mix scalar and non-scalar keys"),
            (r#"{"a": [], "a.b": 1}"#, "Cannot mix scalar and non-scalar keys"),
        ] {
            assert_eq!(back(flat(text)), tree, "{text}");
        }
        let mut deep = Flat::new();
        deep.set(&"a.".repeat(100_000), 1);
        assert!(deep.tree().is_err());
    }

    #[test]
    fn hides() {
        for (name, out) in [
            ("a.qcow2", "a.qcow2"),
            ("json:{'file.password-secret':'sec0'}", "json:{'file.password-secret':'sec0'}"),
            ("json:{'file.password':'x'}", "json:{\"file.password\": \"***\"}"),
            ("json:{'file':{'proxy-password':1,'url':'http://u:p@h/x'}}", "json:{\"file\": {\"url\": \"http://u:***@h/x\", \"proxy-password\": \"***\"}}"),
            ("json:{'password':'x", "json:***"),
            ("json:{'a':'x", "json:{'a':'x"),
            ("http://u:p@h/x", "http://u:***@h/x"),
            ("http://h/x:y@z", "http://h/x:y@z"),
            ("nbd://u@h:1/x", "nbd://u@h:1/x"),
        ] {
            assert_eq!(shown(name), out);
        }
        assert_eq!(shown_options("a=1,b"), "a=1,b");
        assert_eq!(shown_options("raw,x.password=a,,b,c=d,,e"), "file=raw,x.password=***,c=d,,e");
    }
}
