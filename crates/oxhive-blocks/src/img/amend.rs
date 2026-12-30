// From: qemu-img.c, block/qcow2.c
// Copyright (c) 2003-2008 Fabrice Bellard
// Copyright (c) 2004-2006 Fabrice Bellard
//! `amend`: changes the options of an image that is already there.

use super::disk::finish;
use super::create::{Format, known};
use super::getopt::{Id, Long, Options};
use super::progress::Progress;
use super::{HELP, IMAGE_OPTS, OBJECT, Run, Tool};
use crate::crypto::{self, Stop};
use crate::error::{code::ENOMEDIUM, strerror};
use crate::file::Access;
use crate::open::{FORMATS, Want};
use crate::options::create::{Kind, Known, Set, help};
use crate::options::opts::wants_help;
use crate::qcow2::amend::Change;
use crate::{Error, Result};

const LUKS: &[Known] = &[
    known("state", Kind::Text, "Select new state of affected keyslots (active/inactive)", None),
    known("keyslot", Kind::Number, "Select a single keyslot to modify explicitly", None),
    known("old-secret", Kind::Text, "Select all keyslots that match this password", None),
    known("new-secret", Kind::Text, "New secret to set in the matching keyslots. Empty string to erase", None),
    known("iter-time", Kind::Number, "Time to spend in PBKDF in milliseconds", None),
];

const QCOW2: &[Known] = &[
    known("encrypt.state", Kind::Text, "Select new state of affected keyslots (active/inactive)", None),
    known("encrypt.keyslot", Kind::Number, "Select a single keyslot to modify explicitly", None),
    known("encrypt.old-secret", Kind::Text, "Select all keyslots that match this password", None),
    known("encrypt.new-secret", Kind::Text, "New secret to set in the matching keyslots. Empty string to erase", None),
    known("encrypt.iter-time", Kind::Number, "Time to spend in PBKDF in milliseconds", None),
    known("size", Kind::Size, "Virtual disk size", None),
    known("compat", Kind::Text, "Compatibility level (v2 [0.10] or v3 [1.1])", None),
    known("backing_file", Kind::Text, "File name of a base image", None),
    known("backing_fmt", Kind::Text, "Image format of the base image", None),
    known("data_file", Kind::Text, "File name of an external data file", None),
    known("data_file_raw", Kind::Switch, "The external data file must stay valid as a raw image", None),
    known("lazy_refcounts", Kind::Switch, "Postpone refcount updates", None),
    known("refcount_bits", Kind::Number, "Width of a reference count entry in bits", None),
];

fn print_help(tool: &mut Tool, format: &str) -> Run {
    match Format::find(format) {
        Some(found @ (Format::Qcow2 | Format::Luks)) => {
            tool.say(format_args!("Amend options for '{format}':\n"));
            tool.say(help(&[if found == Format::Luks { LUKS } else { QCOW2 }]));
            Ok(())
        }
        Some(_) => {
            tool.error(format_args!("Format driver '{format}' does not support option amendment"));
            Err(1)
        }
        None => {
            if FORMATS.contains(&format) {
                tool.error(format_args!("Format driver '{format}' does not support option amendment"));
            } else {
                tool.error(format_args!("Unknown file format '{format}'"));
            }
            Err(1)
        }
    }
}

/// What was given, for a format whose images are changed with `known`.
fn read(format: Format, text: &str) -> Result<Set> {
    let mut set = Set::new(&[if format == Format::Luks { LUKS } else { QCOW2 }]);
    match set.parse(text) {
        Ok(()) => Ok(set),
        Err(e) => {
            // Perhaps it is right for a new one.
            let new = format.options("x").and_then(|mut s| s.parse(text));
            Err(if new.is_ok() { e.hint("This option is only supported for image creation\n") } else { e })
        }
    }
}

/// Of the passwords, if there is any.
fn keys(set: &Set, prefix: &str) -> Result<Option<crypto::Change>> {
    let full = |k: &str| format!("{prefix}{k}");
    if !crypto::OPTIONS.iter().any(|k| set.given(&full(k))) {
        return Ok(None);
    }
    super::create::time(set, prefix)?;
    let get = |k: &str| if matches!(k, "keyslot" | "iter-time") { set.number(&full(k)).map(|n| n.to_string()) } else { set.text(&full(k)).map(String::from) };
    crypto::Change::read(&get).map(Some)
}

fn change(set: &Set) -> Result<Change> {
    let own = |name: &str| set.text(name).map(String::from);
    Ok(Change {
        version: match set.text("compat") {
            None => None,
            Some("0.10" | "v2") => Some(2),
            Some("1.1" | "v3") => Some(3),
            Some(other) => return Err(Error::invalid(format!("Unknown compatibility level {other}"))),
        },
        size: set.number("size"),
        backing_file: own("backing_file"),
        backing_format: own("backing_fmt"),
        lazy_refcounts: set.switch("lazy_refcounts"),
        refcount_bits: set.number("refcount_bits").map(|n| u32::try_from(n).unwrap_or(u32::MAX)),
        data_file: own("data_file"),
        data_file_raw: set.switch("data_file_raw"),
    })
}

pub fn run(tool: &mut Tool, words: Vec<String>) -> Run {
    const LONGS: &[Long] = &[HELP, OBJECT, IMAGE_OPTS, Long { name: "force", value: false, id: Id::Name("force") }];
    let (mut given, mut format, mut cache) = (Vec::new(), None, "writeback".to_string());
    let (mut shown, mut quiet, mut by_options, mut force) = (false, false, false, false);
    let mut options = Options::new(words, "ho:f:t:pq", LONGS);
    while let Some((id, value)) = tool.option(&mut options)? {
        match id {
            Id::Letter('o') => {
                given.push(value);
                tool.joined(&given)?;
            }
            Id::Letter('f') => format = Some(value),
            Id::Letter('t') => cache = value,
            Id::Letter('p') => shown = true,
            Id::Letter('q') => quiet = true,
            Id::Name("object") => tool.object(&value, 1)?,
            Id::Name("image-opts") => by_options = true,
            // About passwords that would be lost.
            _ => force = true,
        }
    }
    let Some(text) = tool.joined(&given)? else { return tool.usage("Must specify options (-o)") };
    let mut progress = Progress::new(shown && !quiet, 1.0);
    let done = amend(tool, &mut progress, options.others(), &text, format, &cache, [by_options, force]);
    progress.end(tool);
    done
}

fn amend(tool: &mut Tool, progress: &mut Progress, names: Vec<String>, text: &str, format: Option<String>, cache: &str, [by_options, force]: [bool; 2]) -> Run {
    if let Some(format) = &format
        && wants_help(text)
    {
        return print_help(tool, format);
    }
    let Ok([name]) = <[String; 1]>::try_from(names) else {
        tool.error("Expecting one image file name");
        return Err(1);
    };
    let access = Access { write: true, resize: true, cache: tool.cache(cache, "cache")?, ..Access::default() };
    let node = tool.open(by_options, &name, &Want { format, access, backing: true, data: true, ..Want::default() })?.node;
    if wants_help(text) {
        return print_help(tool, node.format());
    }
    if let Some(disk) = node.luks() {
        let set = tool.told(read(Format::Luks, text))?;
        progress.set(tool, 0.0);
        // Without any of them, it is told which one is missing.
        let done = keys(&set, "").and_then(|k| disk.change_keys(&k.ok_or(Error::invalid("Parameter 'state' is missing"))?, force, &Stop::default()));
        progress.set(tool, 100.0);
        return tool.told(done.and(node.close()));
    }
    let Some(image) = node.qcow2() else {
        tool.error(format_args!("Format driver '{}' does not support option amendment", node.format()));
        return Err(1);
    };
    let set = tool.told(read(Format::Qcow2, text))?;
    progress.set(tool, 0.0);
    let done = change(&set).and_then(|c| {
        if image.header().crypt_method == 0 && crypto::OPTIONS.iter().any(|k| set.given(&format!("encrypt.{k}"))) {
            return Err(Error::invalid("Can't amend encryption options - encryption not present"));
        }
        if let Some(keys) = keys(&set, "encrypt.")? {
            image.change_keys(&keys, force, &Stop::default())?;
        }
        image.amend(&c, &mut |done, all| {
            progress.set(tool, (100.0 * done as f64 / all.max(1) as f64) as f32);
        })
    });
    progress.set(tool, 100.0);
    let closed = finish(&*node).map_err(|e| {
        if e.code != ENOMEDIUM || done.is_ok() {
            tool.not_closed(&*node, &e);
        }
        Error::invalid(format!("Error while closing the image: {}", strerror(e.code)))
    });
    tool.told(done.and(closed))
}
