// Own
//! For compare/options.py: reads cases from its input, each one as `KIND\0TEXT\0`, and answers each with `ok` or `no`, what it would print, and a zero.

use oxhive_blocks::options::create::{self, Kind, Known, Set};
use oxhive_blocks::options::{Child, Flat, Object, Opts, Value, flat, json, objects, opts};
use oxhive_blocks::{Error, Result};
use std::io::{Read, Write};

const fn known(name: &'static str, kind: Kind, default: Option<&'static str>) -> Known {
    Known { name, kind, help: "", default }
}

/// Those that `create -f qcow2` prints, in its order.
const QCOW2: &[Known] = &[
    known("encryption", Kind::Switch, None),
    known("encrypt.format", Kind::Text, None),
    known("encrypt.iter-time", Kind::Number, None),
    known("cluster_size", Kind::Size, Some("65536")),
    known("extended_l2", Kind::Switch, Some("off")),
    known("preallocation", Kind::Text, None),
    known("compression_type", Kind::Text, Some("zlib")),
    known("size", Kind::Size, None),
    known("compat", Kind::Text, None),
    known("data_file", Kind::Text, None),
    known("data_file_raw", Kind::Switch, None),
    known("backing_file", Kind::Text, None),
    known("backing_fmt", Kind::Text, None),
    known("lazy_refcounts", Kind::Switch, Some("off")),
    known("refcount_bits", Kind::Number, Some("16")),
];

fn tried(text: &str) -> Result<String> {
    let text = create::joined(&[text])?;
    if opts::wants_help(&text) {
        return Ok("help".into());
    }
    let mut set = Set::new(&[QCOW2]);
    set.parse(&text).and_then(|()| set.set("size", "1048576")).map_err(|e| e.before("n: "))?;
    Ok(format!("Formatting 'n', fmt=qcow2 {}", set.line()))
}

/// Raw over a disk that is nowhere: the name that it would have.
fn opened(mut all: Flat) -> Result<String> {
    let mut name = Object::new();
    let layer = |all: &mut Flat, format: &str, sizes: &[&str]| -> Result<Object> {
        let mut o = Object::new();
        for key in sizes {
            let value = all.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone());
            all.size(key)?;
            if let Some(v) = value {
                o.set(key, v);
            }
        }
        o.set("driver", format.into());
        Ok(o)
    };
    let (Some(Child::Options(mut file)), Some("raw")) = (all.child("file")?, all.name("driver").as_deref()) else {
        return Err(Error::invalid("not for this trial"));
    };
    file.name("driver");
    let below = layer(&mut file, "null-co", &["size"])?;
    file.done("null-co", false)?;
    for (k, v) in layer(&mut all, "raw", &["offset", "size"])?.iter() {
        name.set(k, v.clone());
    }
    all.done("raw", true)?;
    name.set("file", Value::Object(below));
    Ok(flat::json_name(&name))
}

fn answer(kind: &str, text: &[u8]) -> Result<String> {
    if kind == "json" {
        return match json::parse(text)? {
            v @ Value::Object(_) => Ok(json::line(&v)),
            _ => Err(Error::invalid("Invalid JSON object given")),
        };
    }
    let text = std::str::from_utf8(text).map_err(|_| Error::invalid("not text"))?;
    match kind {
        "object" => Ok(match objects::read(text)? {
            objects::Asked::Help(t) => t,
            objects::Asked::Make(_) => String::new(),
        }),
        "create" => tried(text),
        "name" => opened(Flat::of_name(text)?.unwrap_or_default()),
        _ => {
            let o = Opts::parse(text, Some("file"))?;
            let said: String = o.warnings.iter().map(|w| format!("warning: {w}\n")).collect();
            opened(Flat::from(&o)).map(|t| said.clone() + &t).map_err(|e| e.before(&said))
        }
    }
}

fn main() -> std::io::Result<()> {
    let mut all = Vec::new();
    std::io::stdin().read_to_end(&mut all)?;
    let mut out = std::io::stdout().lock();
    let mut parts = all.split(|&c| c == 0);
    while let (Some(kind), Some(text)) = (parts.next(), parts.next()) {
        match answer(&String::from_utf8_lossy(kind), text) {
            Ok(t) => write!(out, "ok{t}\0")?,
            Err(e) => write!(out, "no{e}\n{}\0", e.hint)?,
        }
    }
    Ok(())
}
