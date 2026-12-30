// Spec: docs/engine-specs/command-line.md
//! An option with several values, in its newer grammar (`-blockdev`, `-machine`, `-audiodev`...): `a=1,b.c=x,b.d.0=y`, or JSON if it begins with `{`. What comes out is the same as if it had come by QMP.
//!
//! First [`read`], that gives what was written with every value as a text, and then [`fit`], that makes of each one what its member is.
use crate::json::{Json, Reader};
use crate::qmp::{self, Fault, Kind, Member};

/// What an option asks for.
#[derive(Debug, PartialEq)]
pub enum Said {
    /// The keys that there are, and maybe the rest of what was said.
    Help(Json),
    /// All its values are texts.
    Keys(Json),
    /// It came as JSON, with its types.
    Typed(Json),
}

const LONGEST: usize = 127;

/// `first` is the key that may be left out at the beginning, if there is one.
pub fn read(text: &str, first: Option<&str>) -> Result<Said, String> {
    if text.starts_with('{') {
        return json(text).map(Said::Typed);
    }
    let mut all = Json::Object(Vec::new());
    let (mut rest, mut help, mut begun) = (text, false, false);
    while !rest.is_empty() {
        let end = rest.find(['=', ',']);
        let alone = end.is_none_or(|e| rest.as_bytes()[e] == b',');
        let word = &rest[..end.unwrap_or(rest.len())];
        let next = (word.len() + 1).min(rest.len());
        if alone && matches!(word, "help" | "?") {
            help = true;
            rest = &rest[next..];
        } else if let (true, false, Some(first)) = (alone, begun, first) {
            put(&mut all, first, word.to_string())?;
            rest = &rest[next..];
        } else {
            path(word)?;
            if alone {
                return Err(format!("Expected '=' after parameter '{word}'"));
            }
            let (value, after) = value(&rest[next..]);
            put(&mut all, word, value)?;
            rest = after;
        }
        begun = true;
    }
    lists(&mut all, "")?;
    Ok(if help { Said::Help(all) } else { Said::Keys(all) })
}

fn json(text: &str) -> Result<Json, String> {
    let mut found = Vec::new();
    let mut reader = Reader::new();
    reader.feed(text.as_bytes(), &mut |f| found.push(f));
    // The end of a line ends whatever was open.
    reader.feed(b"\n", &mut |f| found.push(f));
    let mut found = found.into_iter();
    match (found.next(), found.next()) {
        (Some(one), None) => one,
        (None, _) => Err("JSON parse error, it is not whole".into()),
        (Some(one), Some(_)) => one.and(Err("JSON parse error, there is something after it".into())),
    }
}

/// Up to the next comma that is alone, with the double ones as one; and what is after it.
fn value(text: &str) -> (String, &str) {
    let mut out = String::new();
    let mut rest = text;
    loop {
        match rest.find(',') {
            None => {
                out.push_str(rest);
                return (out, "");
            }
            Some(n) if rest[n + 1..].starts_with(',') => {
                out.push_str(&rest[..=n]);
                rest = &rest[n + 2..];
            }
            Some(n) => {
                out.push_str(&rest[..n]);
                return (out, &rest[n + 1..]);
            }
        }
    }
}

/// Whether it can be a key.
fn path(key: &str) -> Result<(), String> {
    let several = key.contains('.');
    for (n, part) in key.split('.').enumerate() {
        let number = !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
        let name = part.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') && part.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
        if !name && (!number || n == 0) {
            return Err(format!("Invalid parameter '{key}'"));
        }
        if part.len() > LONGEST {
            return Err(if several { format!("Parameter fragment '{part}' is too long") } else { format!("Parameter '{key}' is too long") });
        }
    }
    Ok(())
}

fn put(all: &mut Json, key: &str, value: String) -> Result<(), String> {
    let mut at = all;
    let mut end = 0;
    let mut parts = key.split('.').peekable();
    while let Some(part) = parts.next() {
        let Json::Object(members) = at else { return Err(format!("Parameters '{}.*' used inconsistently", &key[..end - 1])) };
        end += part.len() + 1;
        let n = match members.iter().position(|(k, _)| k == part) {
            Some(n) => n,
            None => {
                members.push((part.to_string(), if parts.peek().is_some() { Json::Object(Vec::new()) } else { Json::Text(String::new()) }));
                members.len() - 1
            }
        };
        at = &mut members[n].1;
    }
    if let Json::Object(_) = at {
        return Err(format!("Parameters '{key}.*' used inconsistently"));
    }
    *at = Json::Text(value);
    Ok(())
}

/// Those whose keys are places are lists.
fn lists(of: &mut Json, at: &str) -> Result<(), String> {
    let Json::Object(members) = of else { return Ok(()) };
    for (key, value) in members.iter_mut() {
        lists(value, &if at.is_empty() { key.clone() } else { format!("{at}.{key}") })?;
    }
    let places = members.iter().filter(|(k, _)| k.starts_with(|c: char| c.is_ascii_digit())).count();
    if places == 0 {
        return Ok(());
    }
    if places < members.len() {
        return Err(format!("Parameters '{at}.*' used inconsistently"));
    }
    let mut all: Vec<Option<Json>> = vec![None; places];
    for (key, value) in std::mem::take(members) {
        // One that is over them leaves a gap somewhere, and so does one that comes twice, as 1 and 01.
        if let Some(to) = key.parse::<usize>().ok().and_then(|n| all.get_mut(n)) {
            *to = Some(value);
        }
    }
    if let Some(n) = all.iter().position(Option::is_none) {
        return Err(format!("Parameter '{at}.{n}' missing"));
    }
    *of = Json::List(all.into_iter().flatten().collect());
    Ok(())
}

/// The values as what their members are, and all of it as it should be.
pub fn fit(said: Said, members: &'static [Member]) -> Result<Json, Fault> {
    match said {
        Said::Help(_) => Err("Help is not available for this option".into()),
        Said::Typed(all) => qmp::check(members, &all, "").map(|()| all),
        Said::Keys(all) => object(members, all, ""),
    }
}

fn object(members: &'static [Member], value: Json, at: &str) -> Result<Json, Fault> {
    let members = qmp::having(members, &value);
    let Json::Object(given) = value else { return Err(format!("Invalid parameter type for '{at}', expected: object").into()) };
    let way = |name: &str| if at.is_empty() { name.to_string() } else { format!("{at}.{name}") };
    let mut out = Vec::new();
    let mut given: Vec<_> = given.into_iter().map(Some).collect();
    for m in members {
        match given.iter_mut().find(|g| g.as_ref().is_some_and(|(n, _)| n == m.name)).and_then(Option::take) {
            Some((name, v)) => out.push((name, one(&m.kind, v, &way(m.name))?)),
            None if m.optional => {}
            None => return Err(format!("Parameter '{}' is missing", way(m.name)).into()),
        }
    }
    match given.into_iter().flatten().next() {
        Some((name, _)) => Err(format!("Parameter '{}' is unexpected", way(&name)).into()),
        None => Ok(Json::Object(out)),
    }
}

fn one(kind: &Kind, value: Json, at: &str) -> Result<Json, Fault> {
    let other = |wanted: &str| Err(format!("Invalid parameter type for '{at}', expected: {wanted}").into());
    let expects = |what: &str| -> Fault { format!("Parameter '{at}' expects {what}").into() };
    match (kind, value) {
        (Kind::Any | Kind::Cases(..), v) => Ok(v),
        (Kind::List(of), Json::List(all)) => all.into_iter().enumerate().map(|(n, v)| one(of, v, &format!("{at}.{n}"))).collect::<Result<_, _>>().map(Json::List),
        (Kind::List(_), _) => other("array"),
        (Kind::Object(members), v) => object(*members, v, at),
        (_, Json::List(_) | Json::Object(_)) => other(match kind {
            Kind::Yes => "boolean",
            Kind::Int | Kind::Short(..) | Kind::Size => "integer",
            Kind::Number => "number",
            Kind::Null => "null",
            _ => "string",
        }),
        (kind, Json::Text(t)) => Ok(match kind {
            Kind::Yes => Json::Bool(yes(&t).ok_or_else(|| expects("'on' or 'off'"))?),
            Kind::Int => Json::Int(whole(&t).and_then(|n| n.try_into().ok()).ok_or_else(|| expects("integer"))?),
            Kind::Short(name, least, most) => {
                let n = whole(&t).ok_or_else(|| expects(if *least < 0 { "integer" } else { "uint64" }))?;
                Json::Int(i64::try_from(n).ok().filter(|n| (least..=most).contains(&n)).ok_or_else(|| expects(name))?)
            }
            Kind::Size => size(&t, 1).ok_or_else(|| expects("size"))?.into(),
            Kind::Number => Json::Real(t.parse().ok().filter(|n: &f64| n.is_finite()).ok_or_else(|| expects("number"))?),
            Kind::Null if t.is_empty() => Json::Null,
            Kind::Null => return Err(expects("null")),
            Kind::Word(words) if !words.contains(&t.as_str()) => return Err(format!("Parameter '{at}' does not accept value '{t}'").into()),
            _ => Json::Text(t),
        }),
        (_, v) => Ok(v),
    }
}

/// As it is written in an option.
pub fn yes(text: &str) -> Option<bool> {
    match text {
        "on" | "yes" | "true" | "y" => Some(true),
        "off" | "no" | "false" | "n" => Some(false),
        _ => None,
    }
}

/// A whole number in tens, in eights with `0` or in sixteens with `0x`, that fits in 64 bits with a sign or without it.
pub fn whole(text: &str) -> Option<i128> {
    let (less, digits) = match text.as_bytes().first()? {
        b'-' => (true, &text[1..]),
        b'+' => (false, &text[1..]),
        _ => (false, text),
    };
    let (base, digits) = match digits.strip_prefix("0x").or_else(|| digits.strip_prefix("0X")) {
        Some(d) => (16, d),
        None if digits.len() > 1 && digits.starts_with('0') => (8, &digits[1..]),
        None => (10, digits),
    };
    // The library would take a second sign.
    let n = Some(digits).filter(|d| d.bytes().all(|b| b.is_ascii_hexdigit())).and_then(|d| u64::from_str_radix(d, base).ok())?;
    if less { Some(-i128::from(n)).filter(|n| *n >= i64::MIN.into()) } else { Some(n.into()) }
}

/// A size; a number without a letter is of `unit` bytes.
pub fn size(text: &str, unit: u64) -> Option<u64> {
    if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        return Some(hex).filter(|h| h.bytes().all(|b| b.is_ascii_hexdigit())).and_then(|h| u64::from_str_radix(h, 16).ok())?.checked_mul(unit);
    }
    let end = text.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(text.len());
    let (number, letter) = text.split_at(end);
    let times = match letter.to_ascii_uppercase().as_str() {
        "" => unit,
        l @ ("B" | "K" | "M" | "G" | "T" | "P" | "E") => 1 << (10 * "BKMGTPE".find(l)?),
        _ => return None,
    };
    let (whole, part) = number.split_once('.').unwrap_or((number, ""));
    if (whole.is_empty() && part.is_empty()) || part.contains('.') || (number.contains('.') && times == 1) {
        return None;
    }
    let whole = if whole.is_empty() { 0 } else { whole.parse::<u64>().ok()? }.checked_mul(times)?;
    // What is after the point is less than one: 18 digits of it say all that 64 bits can.
    let digits = &part[..part.len().min(18)];
    let part = if digits.is_empty() { 0 } else { digits.parse::<u128>().ok()? * u128::from(times) };
    let ten = 10u128.pow(digits.len() as u32);
    whole.checked_add(u64::try_from((part + ten / 2) / ten).ok()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::qmp::{by, may, must};

    const ALL: &[Member] = &[
        must("driver", Kind::Text),
        may("on", Kind::Yes),
        may("n", Kind::Int),
        may("b", Kind::U8),
        may("s", Kind::Size),
        may("w", Kind::Word(&["x", "y"])),
        may("l", Kind::List(&Kind::Object(&[must("p", Kind::Int)]))),
        may("o", Kind::Object(&[may("a", Kind::Text), may("c", Kind::Object(&[may("d", Kind::Yes)]))])),
        by("driver", &[("cow", &[must("of", Kind::Int)])]),
    ];
    fn all(text: &str) -> Result<String, String> {
        fit(read(text, Some("driver"))?, ALL).map(|j| j.write(false)).map_err(|f| f.text)
    }

    #[test]
    fn keys_go_down_and_values_are_what_they_should() {
        assert_eq!(all("file,on=y,n=-0x10,b=010,s=1.5k,w=y").unwrap(), r#"{"driver": "file", "on": true, "n": -16, "b": 8, "s": 1536, "w": "y"}"#);
        assert_eq!(all("driver=a,,b,o.c.d=off,l.1.p=2,l.0.p=1,o.a=,").unwrap(), r#"{"driver": "a,b", "l": [{"p": 1}, {"p": 2}], "o": {"a": "", "c": {"d": false}}}"#);
        assert_eq!(all("cow,of=3").unwrap(), r#"{"driver": "cow", "of": 3}"#);
        assert_eq!(all("a,driver=b").unwrap(), r#"{"driver": "b"}"#, "the last one counts");
        assert_eq!(all(r#"{"driver": "x", "n": 5}"#).unwrap(), r#"{"driver": "x", "n": 5}"#);
    }

    #[test]
    fn what_is_wrong_is_said() {
        for (text, wanted) in [
            ("a,=x", "Invalid parameter ''"),
            ("a,b..c=x", "Invalid parameter 'b..c'"),
            ("a,on", "Expected '=' after parameter 'on'"),
            ("a,o=1,o.a=2", "Parameters 'o.*' used inconsistently"),
            ("a,o.a=2,o=1", "Parameters 'o.*' used inconsistently"),
            ("a,o.c.d=on,o.c=1", "Parameters 'o.c.*' used inconsistently"),
            ("a,l.0.p=1,l.x=2", "Parameters 'l.*' used inconsistently"),
            ("a,l.0.p=1,l.2.p=2", "Parameter 'l.1' missing"),
            ("a,on=1", "Parameter 'on' expects 'on' or 'off'"),
            ("a,n=1k", "Parameter 'n' expects integer"),
            ("a,l.0.p=--1", "Parameter 'l.0.p' expects integer"),
            ("a,b=256", "Parameter 'b' expects uint8_t"),
            ("a,s=-1", "Parameter 's' expects size"),
            ("a,w=z", "Parameter 'w' does not accept value 'z'"),
            ("a,l=1", "Invalid parameter type for 'l', expected: array"),
            ("a,n.0=1", "Invalid parameter type for 'n', expected: integer"),
            ("cow", "Parameter 'of' is missing"),
            ("a,of=3", "Parameter 'of' is unexpected"),
            ("a,z=1", "Parameter 'z' is unexpected"),
            ("on=on", "Parameter 'driver' is missing"),
            ("a,help", "Help is not available for this option"),
            (r#"{"driver": 1}"#, "Invalid parameter type for 'driver', expected: string"),
        ] {
            assert_eq!(all(text), Err(wanted.to_string()), "{text}");
        }
        let long = "a".repeat(128);
        assert_eq!(all(&format!("{long}=1")), Err(format!("Parameter '{long}' is too long")));
        assert_eq!(all(&format!("a.{long}=1")), Err(format!("Parameter fragment '{long}' is too long")));
        assert_eq!(read("?", None), Ok(Said::Help(Json::Object(Vec::new()))));
        assert!(all("{'driver': 'a'").is_err() && all("{'driver': 'a'} 1").is_err());
    }

    #[test]
    fn whole_numbers() {
        for (text, wanted) in [("0", Some(0)), ("07", Some(7)), ("08", None), ("0x", None), ("+5", Some(5)), ("+-5", None), ("", None), ("18446744073709551615", Some(u64::MAX.into())), ("-9223372036854775809", None)] {
            assert_eq!(whole(text), wanted, "{text}");
        }
    }

    #[test]
    fn sizes() {
        const M: u64 = 1 << 20;
        for (text, wanted) in [
            ("64", Some(64 * M)),
            ("1.5", Some(M + M / 2)),
            (".5G", Some(512 * M)),
            ("1.k", Some(1024)),
            ("2b", Some(2)),
            ("0x10", Some(16 * M)),
            ("0x1E", Some(30 * M)),
            ("1e", Some(1 << 60)),
            ("1.5b", None),
            ("-1", None),
            ("-0", None),
            ("", None),
            (".", None),
            ("1.2.3k", None),
            ("16E", None),
            ("1kk", None),
        ] {
            assert_eq!(size(text, M), wanted, "{text}");
        }
        assert_eq!(size("1.5", 1), None);
    }
}
