// Spec: docs/engine-specs/command-line.md
//! An option with several values, in its newer grammar (`-blockdev`, `-object`, `-audiodev`...): `a=1,b.c=x,b.d.0=y`, or JSON if it begins with `{`. What comes out is the same as if it had come by QMP.
use crate::json::Object;
use crate::qmp::{Fault, Kind};
use oxhive_blocks::options::{keyval, number};
pub use number::yes;

/// `first` is the key that may be left out at the beginning, if there is one. `kind`: what the order that does the same takes.
pub fn option(text: &str, first: Option<&str>, kind: &Kind) -> Result<Object, Fault> {
    let mut read = keyval::parse_or_json(text, first).map_err(|e| e.to_string())?;
    if read.help {
        return Err(keyval::no_help().to_string().into());
    }
    kind.look(&mut read.tree, !read.json)?;
    Ok(read.tree)
}

/// A size; a number without a letter is of `unit` bytes, which is what a letter says.
pub fn size(text: &str, unit: u64) -> Option<u64> {
    if text.starts_with("0x") || text.starts_with("0X") {
        return number::bytes(text).ok()?.checked_mul(unit);
    }
    if text.ends_with(|c: char| c.is_ascii_digit() || c == '.') {
        let letter = *b"BKMGTPE".get(unit.checked_ilog2()? as usize / 10)?;
        return number::bytes(&format!("{text}{}", char::from(letter))).ok();
    }
    number::bytes(text).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::{Json, line};
    use crate::qmp::{Fields, Member, Word};

    const fn may(name: &'static str, kind: Kind) -> Member {
        Member { name, kind, optional: true, is: &[] }
    }
    const fn must(name: &'static str, kind: Kind) -> Member {
        Member { name, kind, optional: false, is: &[] }
    }
    const fn all(members: &'static [Member]) -> Fields {
        Fields { members, by: None, is: &[] }
    }
    static PLACE: Fields = all(&[must("p", Kind::Int)]);
    static DEEP: Fields = all(&[may("d", Kind::Yes)]);
    static GROUP: Fields = all(&[may("a", Kind::Text), may("c", Kind::Object(&DEEP))]);
    static COW: Fields = all(&[must("of", Kind::Int)]);
    static WORDS: [Word; 2] = [Word { name: "x", is: &[] }, Word { name: "y", is: &[] }];
    static EITHER: [Kind; 2] = [Kind::Object(&DEEP), Kind::Text];
    static ALL: Fields = Fields {
        by: Some(("driver", &[("cow", &COW)])),
        ..all(&[
            must("driver", Kind::Text),
            may("on", Kind::Yes),
            may("n", Kind::Int),
            may("b", Kind::U8),
            may("s", Kind::Size),
            may("w", Kind::Word(&WORDS)),
            may("l", Kind::List(&Kind::Object(&PLACE))),
            may("o", Kind::Object(&GROUP)),
            may("e", Kind::Either("ThisOrThat", &EITHER)),
        ])
    };
    fn read(text: &str) -> Result<Json, String> {
        option(text, Some("driver"), &Kind::Object(&ALL)).map(Json::Object).map_err(|f| f.text)
    }

    #[test]
    fn keys_go_down_and_values_are_what_they_should() {
        for (text, wanted) in [
            ("file,on=y,n=-0x10,b=010,s=1.5k,w=y", r#"{"driver": "file", "on": true, "n": -16, "b": 8, "s": 1536, "w": "y"}"#),
            ("driver=a,,b,o.c.d=off,l.1.p=2,l.0.p=1,o.a=,", r#"{"driver": "a,b", "l": [{"p": 1}, {"p": 2}], "o": {"a": "", "c": {"d": false}}}"#),
            ("cow,of=3", r#"{"driver": "cow", "of": 3}"#),
            ("a,e.d=on", r#"{"driver": "a", "e": {"d": true}}"#),
            ("a,e=on", r#"{"driver": "a", "e": "on"}"#),
            // The last one counts.
            ("a,driver=b", r#"{"driver": "b"}"#),
            (r#"{"driver": "x", "n": 5}"#, r#"{"driver": "x", "n": 5}"#),
        ] {
            assert_eq!(read(text), Ok(crate::json::parse(wanted.as_bytes()).unwrap()), "{text}");
        }
    }

    #[test]
    fn what_is_wrong_is_said() {
        for (text, wanted) in [
            ("a,on", "Expected '=' after parameter 'on'"),
            ("a,on=1", "Parameter 'on' expects 'on' or 'off'"),
            ("a,n=1k", "Parameter 'n' expects integer"),
            ("a,l.0.p=--1", "Parameter 'l.0.p' expects integer"),
            ("a,b=256", "Parameter 'b' expects uint8_t"),
            ("a,b=x", "Parameter 'b' expects uint64"),
            ("a,w=z", "Parameter 'w' does not accept value 'z'"),
            ("a,l=1", "Invalid parameter type for 'l', expected: array"),
            ("a,n.0=1", "Parameters 'n.*' are unexpected"),
            ("a,e.0=1", "Invalid parameter type for 'e', expected: ThisOrThat"),
            ("cow", "Parameter 'of' is missing"),
            ("a,of=3", "Parameter 'of' is unexpected"),
            ("a,o.z=1", "Parameter 'o.z' is unexpected"),
            ("on=on", "Parameter 'driver' is missing"),
            ("a,help", "Help is not available for this option"),
            (r#"{"driver": 1}"#, "Invalid parameter type for 'driver', expected: string"),
            (r#"{"driver": "a", "l": [{"p": true}]}"#, "Invalid parameter type for 'l[0].p', expected: integer"),
        ] {
            assert_eq!(read(text).map(|j| line(&j)), Err(wanted.to_string()), "{text}");
        }
        assert!(read("{'driver': 'a'").is_err() && read("{'driver': 'a'} 1").is_err());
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
