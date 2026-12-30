// From: util/qemu-option.c, qemu-img.c
// Copyright (c) 2003-2008 Fabrice Bellard
// Copyright (c) 2009 Kevin Wolf
// The whole notices are in NOTICES.md.
//! The options with which a disk is created (`-o`): which ones a format knows, and what was given.

use super::{number, opts};
use crate::{Error, Result};
use std::borrow::Cow;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    Switch,
    Number,
    Size,
}

/// One that a format knows. Each format has a list of them, in the order in which they are printed.
#[derive(Clone, Copy, Debug)]
pub struct Known {
    pub name: &'static str,
    pub kind: Kind,
    /// Empty: none.
    pub help: &'static str,
    /// What is used and printed when it is not given.
    pub default: Option<&'static str>,
}

/// Several `-o` as one. `Invalid option list: X` for one that is empty, begins with a comma or ends with one alone.
pub fn joined<S: AsRef<str>>(texts: &[S]) -> Result<String> {
    let mut all = String::new();
    for text in texts {
        let text = text.as_ref();
        let commas = text.len() - text.trim_end_matches(',').len();
        if text.is_empty() || text.starts_with(',') || commas % 2 == 1 {
            return Err(Error::invalid(format!("Invalid option list: {text}")));
        }
        if !all.is_empty() {
            all.push(',');
        }
        all.push_str(text);
    }
    Ok(all)
}

/// One of each name: the first that says it.
fn once(lists: &[&[Known]]) -> Vec<Known> {
    let mut all: Vec<Known> = Vec::new();
    for k in lists.iter().copied().flatten() {
        if !all.iter().any(|a| a.name == k.name) {
            all.push(*k);
        }
    }
    all
}

/// `  name=<type>  - description`, one for each line, in alphabetical order.
pub fn help(known: &[&[Known]]) -> String {
    let mut lines: Vec<String> = once(known)
        .iter()
        .map(|k| {
            let kind = match k.kind {
                Kind::Text => "str",
                Kind::Switch => "bool (on/off)",
                Kind::Number => "num",
                Kind::Size => "size",
            };
            let line = format!("  {}=<{kind}>", k.name);
            if k.help.is_empty() { line + "\n" } else { format!("{line:<24} - {}\n", k.help) }
        })
        .collect();
    lines.sort();
    lines.concat()
}

#[derive(Clone, Debug)]
struct Given {
    text: String,
    /// Of a number or a size; 0 or 1 for a switch.
    number: u64,
}

fn read(k: &Known, text: &str) -> Result<Given> {
    let number = match k.kind {
        Kind::Text => 0,
        Kind::Switch => number::switch(k.name, text)?.into(),
        Kind::Number => number::number(k.name, text)?,
        Kind::Size => number::size(k.name, text)?,
    };
    Ok(Given { text: text.to_string(), number })
}

/// What was given for a disk, checked.
#[derive(Clone, Debug, Default)]
pub struct Set {
    known: Vec<Known>,
    given: Vec<Option<Given>>,
}

impl Set {
    /// `known`: the lists of the format and of what keeps its file, one after the other.
    pub fn new(known: &[&[Known]]) -> Self {
        let known = once(known);
        Self { given: vec![None; known.len()], known }
    }

    fn place(&self, name: &str) -> Option<usize> {
        self.known.iter().position(|k| k.name == name)
    }

    /// `text` as [`joined`] gives it. `Invalid parameter 'X'` for one that nobody knows. Repeated: the last one wins, but all have to be right.
    pub fn parse(&mut self, text: &str) -> Result<()> {
        // `id` was the name of the set, and nobody looks at it.
        opts::pieces(text, None).filter(|p| p.key != "id").try_for_each(|p| self.set(p.key, &p.value))
    }

    /// Sets one from another place, as `-b` or the size.
    pub fn set(&mut self, name: &str, text: &str) -> Result<()> {
        let at = self.place(name).ok_or_else(|| Error::invalid(format!("Invalid parameter '{name}'")))?;
        self.given[at] = Some(read(&self.known[at], text)?);
        Ok(())
    }

    /// A format knows it.
    pub fn knows(&self, name: &str) -> bool {
        self.place(name).is_some()
    }

    /// It was given, and is not only the default.
    pub fn given(&self, name: &str) -> bool {
        self.place(name).is_some_and(|i| self.given[i].is_some())
    }

    pub fn text(&self, name: &str) -> Option<&str> {
        let i = self.place(name)?;
        self.given[i].as_ref().map(|g| &*g.text).or(self.known[i].default)
    }

    pub fn switch(&self, name: &str) -> Option<bool> {
        self.number(name).map(|n| n != 0)
    }

    /// A number or a size.
    pub fn number(&self, name: &str) -> Option<u64> {
        let i = self.place(name)?;
        match (&self.given[i], self.known[i].default) {
            (Some(g), _) => Some(g.number),
            (None, Some(d)) => read(&self.known[i], d).ok().map(|g| g.number),
            _ => None,
        }
    }

    /// `cluster_size=65536 extended_l2=off ...`, as `create` says it.
    pub fn line(&self) -> String {
        let mut all: Vec<String> = Vec::new();
        for (k, g) in self.known.iter().zip(&self.given) {
            let value: Cow<str> = match (g, k.default) {
                (Some(g), _) => match k.kind {
                    Kind::Text => opts::escaped(&g.text).into(),
                    Kind::Switch => (&*g.text).into(),
                    // With a sign, as others print it.
                    _ => (g.number as i64).to_string().into(),
                },
                (None, Some(d)) => d.into(),
                _ => continue,
            };
            all.push(format!("{}={value}", k.name));
        }
        all.join(" ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KNOWN: &[Known] = &[
        Known { name: "cluster_size", kind: Kind::Size, help: "Of a cluster", default: Some("65536") },
        Known { name: "extended_l2", kind: Kind::Switch, help: "Tables", default: Some("off") },
        Known { name: "backing_file", kind: Kind::Text, help: "", default: None },
        Known { name: "bits", kind: Kind::Number, help: "Bits", default: Some("16") },
    ];

    #[test]
    fn what_was_given() {
        let mut s = Set::new(&[KNOWN, KNOWN]);
        assert_eq!(s.line(), "cluster_size=65536 extended_l2=off bits=16");
        assert_eq!((s.number("cluster_size"), s.switch("extended_l2"), s.given("bits")), (Some(65536), Some(false), false));
        s.parse("cluster_size=4k,extended_l2,backing_file=a,,b,id=1,bits=-1,cluster_size=8E").unwrap();
        assert_eq!(s.line(), "cluster_size=-9223372036854775808 extended_l2=on backing_file=a,,b bits=-1");
        assert_eq!((s.text("backing_file"), s.switch("extended_l2"), s.given("bits")), (Some("a,b"), Some(true), true));
        for (text, said) in [
            ("foo", "Invalid parameter 'foo'"),
            ("nofoo", "Invalid parameter 'foo'"),
            ("=", "Invalid parameter ''"),
            ("bits=1k,foo", "Parameter 'bits' expects a number"),
            ("cluster_size=x,cluster_size=4k", "Parameter 'cluster_size' expects a non-negative number below 2^64"),
            ("extended_l2=1", "Parameter 'extended_l2' expects 'on' or 'off'"),
        ] {
            assert_eq!(s.parse(text).unwrap_err().to_string(), said);
        }
    }

    #[test]
    fn lists() {
        for bad in ["", ",", ",a", "a,", "a,,,"] {
            assert_eq!(joined(&["b", bad]).unwrap_err().to_string(), format!("Invalid option list: {bad}"));
        }
        assert_eq!(joined(&["a=1", "b,,"]).unwrap(), "a=1,b,,");
        assert_eq!(help(&[KNOWN]), "  backing_file=<str>\n  bits=<num>             - Bits\n  cluster_size=<size>    - Of a cluster\n  extended_l2=<bool (on/off)> - Tables\n");
    }
}
