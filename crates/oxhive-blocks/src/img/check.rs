// From: qemu-img.c
// Copyright (c) 2003-2008 Fabrice Bellard
//! `check`: whether the tables of an image agree, and their repair.
//!
//! It ends with 0 if all is right, 1 if it could not be known, 2 if something is wrong, 3 if there is only room that nobody uses, and 63 if the
//! format has nothing to check.

use super::disk::finish;
use super::getopt::{Id, Long, Options};
use super::{FORMAT, HELP, IMAGE_OPTS, OBJECT, OUTPUT, Run, SHARE, Tool};
use crate::error::{code::ENOTSUP, strerror};
use crate::open::Want;
use crate::options::{Object, Value, json};
use crate::qcow2::{Fix, Report};

/// What the check of an image finds. A table of snapshots that cannot be read is an error of the program too, and says its name.
fn told(tool: &mut Tool, text: &str) {
    let table = text.strip_prefix("ERROR snapshot table ").is_some_and(|rest| !rest.starts_with("entry "));
    if table || text.starts_with("ERROR failed to read the snapshot table: ") {
        tool.error(text);
    } else {
        let _ = writeln!(tool.err, "{text}");
    }
}

fn tree(r: &Report, name: &str, format: &str) -> Value {
    let mut o = Object::new().with("filename", name).with("format", format).with("check-errors", r.check_errors);
    for (key, n) in [
        ("image-end-offset", r.end),
        ("corruptions", r.corruptions),
        ("leaks", r.leaks),
        ("corruptions-fixed", r.corruptions_fixed),
        ("leaks-fixed", r.leaks_fixed),
        ("total-clusters", r.total),
        ("allocated-clusters", r.allocated),
        ("fragmented-clusters", r.fragmented),
        ("compressed-clusters", r.compressed),
    ] {
        if n != 0 {
            o.set(key, n.into());
        }
    }
    o.into()
}

fn text(r: &Report) -> String {
    let mut out = String::new();
    if r.corruptions == 0 && r.leaks == 0 && r.check_errors == 0 {
        out += "No errors were found on the image.\n";
    }
    if r.corruptions != 0 {
        out += &format!(
            "\n{} errors were found on the image.\nData may be corrupted, or further writes to the image may corrupt it.\n",
            r.corruptions
        );
    }
    if r.leaks != 0 {
        out += &format!("\n{} leaked clusters were found on the image.\nThis means waste of disk space, but no harm to data.\n", r.leaks);
    }
    if r.check_errors != 0 {
        out += &format!("\n{} internal errors have occurred during the check.\n", r.check_errors);
    }
    if r.total != 0 && r.allocated != 0 {
        let of = |n: u64, total: u64| n as f64 * 100.0 / total as f64;
        out += &format!(
            "{}/{} = {:.2}% allocated, {:.2}% fragmented, {:.2}% compressed clusters\n",
            r.allocated,
            r.total,
            of(r.allocated, r.total),
            of(r.fragmented, r.allocated),
            of(r.compressed, r.allocated)
        );
    }
    if r.end != 0 {
        out += &format!("Image end offset: {}\n", r.end);
    }
    out
}

pub fn run(tool: &mut Tool, words: Vec<String>) -> Run {
    const LONGS: &[Long] = &[HELP, FORMAT, Long { name: "repair", value: true, id: Id::Letter('r') }, OUTPUT, OBJECT, IMAGE_OPTS, SHARE];
    let mut want = Want { backing: true, check: true, data: true, ..Want::default() };
    let (mut output, mut by_options, mut quiet, mut fix, mut cache) = (None, false, false, Fix::No, "writeback".to_string());
    let mut options = Options::new(words, "hf:r:T:qU", LONGS);
    while let Some((id, value)) = tool.option(&mut options)? {
        match id {
            Id::Letter('f') => want.format = Some(value),
            Id::Letter('r') => {
                want.access.write = true;
                fix = match &*value {
                    "leaks" => Fix::Leaks,
                    "all" => Fix::All,
                    _ => return tool.usage(format_args!("Unknown option value for -r (expecting 'leaks' or 'all'): {value}")),
                };
            }
            Id::Letter('T') => cache = value,
            Id::Letter('q') => quiet = true,
            Id::Letter('U') => want.access.share = true,
            Id::Name("output") => output = Some(value),
            Id::Name("object") => tool.object(&value, 1)?,
            _ => by_options = true,
        }
    }
    let name = tool.one_name(options)?;
    let json = tool.json(output.as_deref())?;
    want.access.cache = tool.cache(&cache, "source cache")?;
    let node = tool.open(by_options, &name, &want)?.node;
    let mut done = node.check(fix, &mut |text| {
        told(tool, text);
    });
    if let Ok(first) = &done
        && (first.corruptions_fixed != 0 || first.leaks_fixed != 0)
    {
        let (corruptions, leaks) = (first.corruptions_fixed, first.leaks_fixed);
        if !json && !quiet {
            tool.say(format_args!(
                "The following inconsistencies were found and repaired:\n\n    {leaks} leaked clusters\n    {corruptions} corruptions\n\n\
                 Double checking the fixed image now...\n"
            ));
        }
        // The repair looked again by itself. Only if something is still wrong it is gone through once more, to say what.
        done = match &first.after {
            Some(after) if after.is_clean() => Ok((**after).clone()),
            _ => node.check(Fix::No, &mut |text| {
                told(tool, text);
            }),
        };
        if let Ok(r) = &mut done {
            (r.corruptions_fixed, r.leaks_fixed) = (corruptions, leaks);
        }
    }
    if matches!(&done, Err(e) if e.code == ENOTSUP) {
        tool.error("This image format does not support checks");
        return Err(63);
    }
    if want.access.write {
        done = done.and_then(|r| finish(&*node).map(|()| r));
    }
    let report = done.map_err(|e| {
        tool.error(format_args!("Check failed: {}", strerror(e.code)));
        1
    })?;
    if !quiet {
        tool.say(if json { json::lines(&tree(&report, &name, node.format())) + "\n" } else { text(&report) });
    }
    if report.check_errors != 0 {
        tool.error("Check failed");
        return Err(1);
    }
    match (report.corruptions, report.leaks) {
        (0, 0) => Ok(()),
        (0, _) => Err(3),
        _ => Err(2),
    }
}
