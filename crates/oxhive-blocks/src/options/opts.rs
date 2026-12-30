// From: util/qemu-option.c
// Copyright (c) 2003-2008 Fabrice Bellard
// Copyright (c) 2009 Kevin Wolf
// The whole notices are in NOTICES.md.
//! The old options: `a=1,b=2`, where a comma of a value is written twice, `flag` is `flag=on` and `noflag` is `flag=off`.

use crate::Result;

#[derive(Clone, Debug, Default)]
pub struct Opts {
    /// In the order in which they came, also those that are repeated.
    pub all: Vec<(String, String)>,
    /// What has to be written to standard error, each one after `NAME: warning: `. It may have two lines, without the last end of line.
    pub warnings: Vec<String>,
}

/// One piece of a text of options.
pub(super) struct Piece<'a> {
    pub key: &'a str,
    pub value: String,
    /// It was only a word: with a `no` in front that `key` does not have, or without it.
    pub flag: Option<bool>,
}

impl Piece<'_> {
    fn is_help(&self) -> bool {
        self.flag == Some(true) && matches!(self.key, "help" | "?")
    }
}

/// The value at the beginning of `text`, and what comes after its comma.
pub(super) fn value(text: &str) -> (String, &str) {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find(',') {
        out.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        match rest.strip_prefix(',') {
            Some(more) => {
                out.push(',');
                rest = more;
            }
            None => return (out, rest),
        }
    }
    out.push_str(rest);
    (out, "")
}

fn piece<'a>(text: &'a str, implied: Option<&'a str>) -> (Piece<'a>, &'a str) {
    let end = text.find(['=', ',']).unwrap_or(text.len());
    let (word, rest) = text.split_at(end);
    if let Some(rest) = rest.strip_prefix('=') {
        let (value, rest) = value(rest);
        return (Piece { key: word, value, flag: None }, rest);
    }
    if let Some(key) = implied {
        let (value, rest) = value(text);
        return (Piece { key, value, flag: None }, rest);
    }
    let rest = rest.strip_prefix(',').unwrap_or(rest);
    match word.strip_prefix("no") {
        Some(key) => (Piece { key, value: "off".into(), flag: Some(false) }, rest),
        None => (Piece { key: word, value: "on".into(), flag: Some(true) }, rest),
    }
}

pub(super) fn pieces<'a>(text: &'a str, implied: Option<&'a str>) -> impl Iterator<Item = Piece<'a>> {
    let (mut rest, mut implied) = (text, implied);
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let (p, r) = piece(rest, implied.take());
        rest = r;
        Some(p)
    })
}

impl Opts {
    /// With `implied`, the first piece may be only a value: that of this key.
    pub fn parse(text: &str, implied: Option<&str>) -> Result<Self> {
        if let Some(id) = pieces(text, None).find(|p| p.key == "id")
            && !super::is_identifier(&id.value)
        {
            return Err(super::bad_identifier("id"));
        }
        let mut opts = Self::default();
        let mut id = None;
        for p in pieces(text, implied) {
            if let Some(yes) = p.flag
                && !p.is_help()
            {
                let no = if yes { "" } else { "no" };
                opts.warnings.push(format!("short-form boolean option '{no}{0}' deprecated\nPlease use {0}={1} instead", p.key, p.value));
            }
            if p.key == "id" {
                // The first one is the name of the set.
                id.get_or_insert(p.value);
            } else {
                opts.all.push((p.key.to_string(), p.value));
            }
        }
        opts.all.extend(id.map(|id| ("id".to_string(), id)));
        Ok(opts)
    }

    /// The last one wins.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.all.iter().rev().find(|(k, _)| k == key).map(|(_, v)| &**v)
    }
}

/// `help` or `?` is one of the pieces.
pub fn wants_help(text: &str) -> bool {
    pieces(text, None).any(|p| p.is_help())
}

/// With each comma twice, to go inside of a list of options.
pub fn escaped(text: &str) -> String {
    text.replace(',', ",,")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str, implied: Option<&str>) -> String {
        Opts::parse(text, implied).unwrap().all.iter().map(|(k, v)| format!("{k}={v};")).collect()
    }

    #[test]
    fn pieces_of_all_kinds() {
        for (text, first, plain) in [
            ("", "", ""),
            (",", "file=;", "=on;"),
            ("a", "file=a;", "a=on;"),
            ("a,,b,c", "file=a,b;c=on;", "a=on;=on;b=on;c=on;"),
            ("a=1,,2,b=3,", "a=1,2;b=3;", "a=1,2;b=3;"),
            ("a=1,,", "a=1,;", "a=1,;"),
            ("=x", "=x;", "=x;"),
            ("a=,,b", "a=,b;", "a=,b;"),
            ("a=1,noq,no,help", "a=1;q=off;=off;help=on;", "a=1;q=off;=off;help=on;"),
            ("a=1,id=x,b=2,id=1", "a=1;b=2;id=x;", "a=1;b=2;id=x;"),
        ] {
            assert_eq!(read(text, Some("file")), first, "{text}");
            assert_eq!(read(text, None), plain, "{text}");
        }
        assert_eq!(Opts::parse("x=1,nofoo,help", None).unwrap().warnings, ["short-form boolean option 'nofoo' deprecated\nPlease use foo=off instead"]);
        assert!(Opts::parse("a=1,id=1x", None).is_err());
    }

    #[test]
    fn help() {
        for t in ["help", "?", "a=1,help", "foo,?", "help,foo", "a=x,,help,help"] {
            assert!(wants_help(t), "{t}");
        }
        for t in ["", "help=on", "nohelp", "a=x,,help", "a=help"] {
            assert!(!wants_help(t), "{t}");
        }
    }
}
