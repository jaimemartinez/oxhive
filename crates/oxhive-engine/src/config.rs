// Spec: docs/engine-specs/command-line.md
//! `-readconfig`: a file where each group is an option, and each line below it one of its keys.
use crate::line::{self, Given};
use std::fs::File;
use std::io::Read;

/// The groups that are not called as their option.
const OTHERS: &[(&str, &str)] = &[("memory", "m"), ("smp-opts", "smp"), ("boot-opts", "boot")];
const LONGEST_LINE: usize = 1022;
const LONGEST_NAME: usize = 63;

pub fn read(from: &str) -> Result<Vec<Given>, String> {
    let bad = |e: std::io::Error| format!("-readconfig {from}: {}", crate::chars::plain(&e));
    let mut file = match from.strip_prefix("fd:") {
        Some(fd) => File::from(crate::chars::given(fd)?),
        None => File::open(from).map_err(bad)?,
    };
    let mut text = String::new();
    file.read_to_string(&mut text).map_err(bad)?;
    options(from, &text)
}

fn options(from: &str, text: &str) -> Result<Vec<Given>, String> {
    let mut out: Vec<Given> = Vec::new();
    for (n, line) in (1..).zip(text.lines()) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let bad = |what: &str| format!("{from}:{n}: {what}");
        if line.len() > LONGEST_LINE {
            return Err(bad("parse error"));
        }
        if let Some((name, id)) = group(line) {
            let known = OTHERS.iter().find(|(g, _)| *g == name).map_or(name, |(_, o)| *o);
            let name = line::with_value(known).ok_or_else(|| bad(&format!("There is no option group '{name}'")))?;
            let value = id.map(|id| format!("id={}", id.replace(',', ",,"))).unwrap_or_default();
            out.push(Given { name, value, from: Some(format!("{from}:{n}")) });
        } else {
            let (key, value) = key(line).ok_or_else(|| bad("parse error"))?;
            let group = out.last_mut().ok_or_else(|| bad("no group defined"))?;
            if !group.value.is_empty() {
                group.value.push(',');
            }
            group.value.push_str(&format!("{key}={}", value.replace(',', ",,")));
        }
    }
    Ok(out)
}

fn name(text: &str) -> Option<&str> {
    (!text.is_empty() && text.len() <= LONGEST_NAME && !text.contains([' ', '\t', '"', ']', '=', ','])).then_some(text)
}
/// `[device "net0"]`, or `[machine]`.
fn group(line: &str) -> Option<(&str, Option<&str>)> {
    let inside = line.strip_prefix('[')?.trim_end().strip_suffix(']')?;
    match inside.split_once(' ') {
        None => Some((name(inside)?, None)),
        Some((group, id)) => Some((name(group)?, Some(name(id.trim().strip_prefix('"')?.strip_suffix('"')?)?))),
    }
}
/// `  addr = "1d.7"`.
fn key(line: &str) -> Option<(&str, &str)> {
    let (key, value) = line.split_once('=')?;
    let value = value.trim().strip_prefix('"')?.strip_suffix('"')?;
    if value.contains('"') {
        return None;
    }
    Some((name(key.trim())?, value))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_are_options() {
        let all = options("f", "# one\n[machine]\n  type = \"q35\"\n\n[device \"a.0\"]\n  driver = \"x\"\n\taddr=\"1,2\"\n[memory]\nsize = \"\"\n").unwrap();
        let got: Vec<_> = all.iter().map(|g| (g.name, g.value.as_str(), g.said())).collect();
        assert_eq!(got, [("machine", "type=q35", "f:2".to_string()), ("device", "id=a.0,driver=x,addr=1,,2", "f:5".into()), ("m", "size=", "f:8".into())]);
        for (text, wanted) in [
            ("a = \"1\"", "f:1: no group defined"),
            ("\n[nothing]", "f:2: There is no option group 'nothing'"),
            ("[machine]\n \n", "f:2: parse error"),
            ("[machine]\n #", "f:2: parse error"),
            ("[machine]\na = b", "f:2: parse error"),
            ("[machine]\na = \"b\"c\"", "f:2: parse error"),
            ("[device \"a b\"]", "f:1: parse error"),
        ] {
            assert_eq!(options("f", text), Err(wanted.into()), "{text}");
        }
    }
}
