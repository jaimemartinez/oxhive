// From: qemu-img.c, block/qapi.c, util/cutils.c, block/qcow2.c
// Copyright (c) 2003-2008 Fabrice Bellard
// Copyright (C) 2011 Red Hat, Inc.
//! `info`: what an image says of itself. Also "Format specific information", for every program that prints it.

use super::getopt::{Id, Long, Options};
use super::{FORMAT, HELP, IMAGE_OPTS, OBJECT, OUTPUT, Run, SHARE, Tool};
use crate::bytes::Bytes;
use crate::crypto::Crypt;
use crate::node::Node;
use crate::open::{WHOLE_DISKS, Want, full_backing_name};
use crate::options::{Object, Value, json};
use crate::qcow2::format::{CRYPT_LUKS, CRYPT_NONE, autoclear, compatible, incompatible};
use crate::qcow2::snapshot::Snapshot;
use crate::Result;
use std::fmt::Write;

struct Info {
    name: String,
    format: String,
    size: u64,
    stored: Option<u64>,
    cluster_size: Option<u64>,
    dirty: Option<bool>,
    encrypted: bool,
    backing: Option<String>,
    full_backing: Option<String>,
    backing_format: Option<String>,
    snapshots: Vec<Snapshot>,
    /// Its kind and its data.
    specific: Option<(&'static str, Object)>,
    children: Vec<(String, Info)>,
}

/// With three digits and a power of 1024, which goes up when the number would have four.
pub fn human(bytes: u64) -> String {
    let mut power = 0;
    while power < 6 && bytes as f64 / 2f64.powi(10 * power) >= 1000.0 {
        power += 1;
    }
    let n = bytes as f64 / 2f64.powi(10 * power);
    let digits: usize = if n >= 100.0 { 0 } else if n >= 10.0 { 1 } else if n >= 1.0 || n == 0.0 { 2 } else { 3 };
    let mut text = format!("{n:.digits$}");
    // 9.999 and 99.99 get a digit more when they are rounded.
    if n >= 1.0 && text.len() > 4 && text.contains('.') {
        text = format!("{n:.*}", digits - 1);
    }
    if text.contains('.') {
        text.truncate(text.trim_end_matches('0').trim_end_matches('.').len());
    }
    if text == "1000" {
        text = "1e+03".into();
    }
    let unit = ["", "Ki", "Mi", "Gi", "Ti", "Pi", "Ei"][power as usize];
    format!("{text} {unit}B")
}

/// What only this format has: its kind and its data.
pub fn specific(node: &dyn Node) -> Result<Option<(&'static str, Object)>> {
    if let Some(disk) = node.luks().filter(|_| node.format() == "luks") {
        return Ok(Some(("luks", disk.header().info())));
    }
    let Some(image) = node.qcow2().filter(|_| node.format() == "qcow2") else { return Ok(None) };
    let h = image.header();
    let mut o = Object::new();
    let encryption = match h.crypto {
        Some((at, len)) if h.crypt_method == CRYPT_LUKS => Some(Crypt::header(&*image.file, at, len)?.info().with("format", "luks")),
        _ if h.crypt_method != CRYPT_NONE => Some(Object::new().with("format", "aes")),
        _ => None,
    };
    if let Some(e) = encryption {
        o.set("encrypt", Value::Object(e));
    }
    if h.version == 2 {
        return Ok(Some(("qcow2", o.with("compat", "0.10").with("compression-type", "zlib").with("refcount-bits", h.refcount_bits()))));
    }
    o.set("compat", "1.1".into());
    if let Some(name) = &h.data_file {
        o.set("data-file", name.as_str().into());
    }
    if h.has_data_file() {
        o.set("data-file-raw", (h.autoclear & autoclear::DATA_FILE_RAW != 0).into());
    }
    o.set("extended-l2", h.extended_l2().into());
    o.set("lazy-refcounts", (h.compatible & compatible::LAZY_REFCOUNTS != 0).into());
    o.set("corrupt", (h.incompatible & incompatible::CORRUPT != 0).into());
    o.set("refcount-bits", h.refcount_bits().into());
    let bitmaps = if h.bitmaps.is_some() { image.bitmaps()? } else { Vec::new() };
    if !bitmaps.is_empty() {
        let one = |b: crate::qcow2::bitmaps::BitmapInfo| {
            let flags = [(b.in_use, "in-use"), (b.auto, "auto")].into_iter().filter(|f| f.0).map(|f| f.1.into()).collect::<Vec<Value>>();
            Object::new().with("name", b.name).with("granularity", b.granularity).with("flags", flags).into()
        };
        o.set("bitmaps", Value::List(bitmaps.into_iter().map(one).collect()));
    }
    o.set("compression-type", if h.compression == 1 { "zstd" } else { "zlib" }.into());
    Ok(Some(("qcow2", o)))
}

fn tree(out: &mut String, value: &Value, level: usize) {
    let mut one = |head: String, v: &Value| {
        let _ = write!(out, "{:1$}{head}:", "", level * 4);
        out.push(if matches!(v, Value::Object(_) | Value::List(_)) { '\n' } else { ' ' });
        tree(out, v, level + 1);
        if !matches!(v, Value::Object(_) | Value::List(_)) {
            out.push('\n');
        }
    };
    match value {
        Value::Object(o) => o.in_order().into_iter().for_each(|(k, v)| one(k.replace('-', " "), v)),
        Value::List(l) => l.iter().enumerate().for_each(|(i, v)| one(format!("[{i}]"), v)),
        Value::Text(t) => out.push_str(t),
        other => out.push_str(&json::line(other)),
    }
}

/// The same, for a person. Nothing if there is nothing to say.
pub fn specific_text(data: &Object, level: usize) -> String {
    let mut out = String::new();
    if !data.is_empty() {
        let _ = writeln!(out, "{:1$}Format specific information:", "", level * 4);
        tree(&mut out, &Value::Object(data.clone()), level + 1);
    }
    out
}

pub const SNAPSHOT_HEAD: &str = "ID      TAG               VM_SIZE                DATE        VM_CLOCK     ICOUNT";

/// A line of the list of snapshots, without its end.
pub fn snapshot_line(s: &Snapshot) -> String {
    let seconds = s.clock / 1_000_000_000;
    let clock = format!("{:04}:{:02}:{:02}.{:03}", seconds / 3600, seconds / 60 % 60, seconds % 60, s.clock / 1_000_000 % 1000);
    let icount = s.icount.map_or("--".to_string(), |n| (n as i64).to_string());
    format!("{:<7} {:<16} {:>8} {:>19} {clock:>15} {icount:>10}", s.id, s.name, human(s.state_size), local(s.seconds))
}

/// `2026-01-31 23:59:59` where this machine is.
#[cfg(unix)]
fn local(seconds: u32) -> String {
    // SAFETY: it only fills the structure that is given to it.
    let t = unsafe {
        let mut t: libc::tm = std::mem::zeroed();
        let at = libc::time_t::from(seconds);
        libc::localtime_r(&at, &mut t);
        t
    };
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", t.tm_year + 1900, t.tm_mon + 1, t.tm_mday, t.tm_hour, t.tm_min, t.tm_sec)
}

#[cfg(not(unix))]
fn local(seconds: u32) -> String {
    seconds.to_string()
}

/// What a machine says of the image of a disk: the same as `info`, with the image behind it inside.
pub fn image(node: &dyn Node) -> Result<Object> {
    let mut o = Info::of(node)?.json();
    o.take("children");
    if let Some(behind) = node.backing() {
        o.set("backing-image", image(&*behind)?.into());
    }
    Ok(o)
}

impl Info {
    fn of_file(file: &dyn Bytes) -> Result<Self> {
        if let Some(node) = file.node() {
            return Self::of(&**node);
        }
        let again = file.again();
        let format = again.options.get("driver").and_then(|d| d.text()).unwrap_or("file").to_string();
        let mut info = Self {
            name: again.name,
            size: file.len()?.next_multiple_of(512),
            stored: file.stored(),
            cluster_size: None,
            // A disk of nothing has nothing to say of itself.
            dirty: (!format.starts_with("null-")).then_some(false),
            encrypted: false,
            backing: None,
            full_backing: None,
            backing_format: None,
            snapshots: Vec::new(),
            specific: (file.protocol() == "file").then(|| ("file", Object::new())),
            children: Vec::new(),
            format,
        };
        if let Some(image) = file.image() {
            let image = Self::of_file(&**image)?;
            (info.stored, info.specific, info.dirty) = (None, None, image.dirty);
            info.children.push(("image".into(), image));
        }
        Ok(info)
    }

    fn of(node: &dyn Node) -> Result<Self> {
        let qcow2 = node.qcow2().filter(|_| node.format() == "qcow2");
        // Only the tables were wanted, so what keeps the data of some images is not told of.
        let file = qcow2.map_or_else(|| &**node.file(), |q| &*q.file);
        let several = node.several();
        if !several.is_empty() {
            let children = several.iter().map(|(name, n)| Ok((name.clone(), Self::of(&**n)?))).collect::<Result<Vec<_>>>()?;
            return Ok(Self {
                name: node.again().name,
                format: node.format().to_string(),
                size: node.len(),
                // The original does not count the room of two that are compared.
                stored: if node.format() == "blkverify" { None } else { children.iter().map(|c| c.1.stored).sum() },
                cluster_size: None,
                // Of two that are compared, that of the one that is tried.
                dirty: children.last().filter(|_| node.format() == "blkverify").and_then(|c| c.1.dirty),
                encrypted: false,
                backing: None,
                full_backing: None,
                backing_format: None,
                snapshots: Vec::new(),
                specific: None,
                // The last that was opened goes first.
                children: children.into_iter().rev().collect(),
            });
        }
        let child = match node.below() {
            Some((key, below)) => (key.to_string(), Self::of(&**below)?),
            None => ("file".to_string(), Self::of_file(file)?),
        };
        if WHOLE_DISKS.contains(&node.format()) && node.below().is_none() {
            // The file is the disk, and there is nothing below it.
            return Ok(child.1);
        }
        let mut info = Self {
            name: node.again().name,
            format: node.format().to_string(),
            size: node.len(),
            stored: if node.format() == "blkdebug" { None } else { child.1.stored },
            cluster_size: node.cluster_size(),
            dirty: child.1.dirty,
            encrypted: node.luks().is_some(),
            backing: None,
            full_backing: None,
            backing_format: None,
            snapshots: Vec::new(),
            specific: specific(node)?,
            children: Vec::new(),
        };
        // Only a format inside of another is opened with what is behind it.
        if let Some(behind) = node.backing().filter(|_| qcow2.is_some()) {
            info.children.push(("backing".into(), Self::of(&*behind)?));
        }
        if let Some(header) = node.luks().and_then(|l| l.apart()) {
            let header = Self::of_file(header)?;
            info.stored = info.stored.zip(header.stored).map(|(a, b)| a + b);
            info.children.push(("header".into(), header));
        }
        info.children.push(child);
        let Some(image) = qcow2 else { return Ok(info) };
        let h = image.header();
        info.dirty = Some(h.incompatible & incompatible::DIRTY != 0);
        info.encrypted = h.crypt_method != 0;
        info.full_backing = h.backing_file.as_deref().and_then(|b| full_backing_name(file.name(), b).ok());
        info.backing = h.backing_file;
        info.backing_format = h.backing_format;
        info.snapshots = image.snapshots();
        Ok(info)
    }

    /// In the order in which the schema has them, on which that of the output depends.
    fn json(&self) -> Object {
        let mut o = Object::new().with("filename", self.name.as_str()).with("format", self.format.as_str());
        let mut put = |key: &str, value: Option<Value>| {
            if let Some(value) = value {
                o.set(key, value);
            }
        };
        put("dirty-flag", self.dirty.map(Value::from));
        put("actual-size", self.stored.map(Value::from));
        put("virtual-size", Some(self.size.into()));
        put("cluster-size", self.cluster_size.map(Value::from));
        put("encrypted", self.encrypted.then_some(true.into()));
        put("backing-filename", self.backing.as_deref().map(Value::from));
        put("full-backing-filename", self.full_backing.as_deref().map(Value::from));
        put("backing-filename-format", self.backing_format.as_deref().map(Value::from));
        let snapshot = |s: &Snapshot| -> Value {
            let mut o = Object::new()
                .with("id", s.id.as_str())
                .with("name", s.name.as_str())
                .with("vm-state-size", s.state_size)
                .with("date-sec", s.seconds)
                .with("date-nsec", s.nanoseconds)
                .with("vm-clock-sec", s.clock / 1_000_000_000)
                .with("vm-clock-nsec", s.clock % 1_000_000_000);
            if let Some(n) = s.icount {
                o.set("icount", n.into());
            }
            o.into()
        };
        put("snapshots", (!self.snapshots.is_empty()).then(|| Value::List(self.snapshots.iter().map(snapshot).collect())));
        put("format-specific", self.specific.as_ref().map(|(kind, data)| Object::new().with("type", *kind).with("data", data.clone()).into()));
        let child = |(name, info): &(String, Info)| Object::new().with("name", name.as_str()).with("info", info.json()).into();
        put("children", Some(Value::List(self.children.iter().map(child).collect())));
        o
    }

    fn text(&self, out: &mut String, level: usize, path: &str) {
        // Below an image that is not the first of the list, a leaf is only a store of bytes.
        let store = level != 0 && self.children.is_empty();
        let (name, format, size) = if store { ("filename", "protocol type", "file length") } else { ("image", "file format", "virtual size") };
        let mut line = |text: std::fmt::Arguments| {
            let _ = writeln!(out, "{:1$}{text}", "", level * 4);
        };
        line(format_args!("{name}: {}", self.name));
        line(format_args!("{format}: {}", self.format));
        line(format_args!("{size}: {} ({} bytes)", human(self.size), self.size));
        line(format_args!("disk size: {}", self.stored.map_or("unavailable".to_string(), human)));
        if self.encrypted {
            line(format_args!("encrypted: yes"));
        }
        if let Some(n) = self.cluster_size {
            line(format_args!("cluster_size: {n}"));
        }
        if self.dirty == Some(true) {
            line(format_args!("cleanly shut down: no"));
        }
        if let Some(backing) = &self.backing {
            match &self.full_backing {
                None => line(format_args!("backing file: {backing} (cannot determine actual path)")),
                Some(full) if full != backing => line(format_args!("backing file: {backing} (actual path: {full})")),
                _ => line(format_args!("backing file: {backing}")),
            }
            if let Some(format) = &self.backing_format {
                line(format_args!("backing file format: {format}"));
            }
        }
        if !self.snapshots.is_empty() {
            line(format_args!("Snapshot list:"));
            line(format_args!("{SNAPSHOT_HEAD}"));
            self.snapshots.iter().for_each(|s| line(format_args!("{}", snapshot_line(s))));
        }
        if let Some((_, data)) = &self.specific {
            out.push_str(&specific_text(data, level));
        }
        for (name, info) in &self.children {
            let path = format!("{path}{name}");
            let _ = writeln!(out, "{:1$}Child node '{path}':", "", level * 4);
            info.text(out, level + 1, &(path + "/"));
        }
    }
}

pub fn run(tool: &mut Tool, words: Vec<String>) -> Run {
    const LONGS: &[Long] =
        &[HELP, FORMAT, OUTPUT, Long { name: "backing-chain", value: false, id: Id::Name("backing-chain") }, OBJECT, IMAGE_OPTS, SHARE];
    let mut want = Want::default();
    let (mut output, mut whole, mut by_options) = (None, false, false);
    let mut options = Options::new(words, "f:hU", LONGS);
    while let Some((id, value)) = tool.option(&mut options)? {
        match id {
            Id::Letter('f') => want.format = Some(value),
            Id::Letter('U') => want.access.share = true,
            Id::Name("output") => output = Some(value),
            Id::Name("backing-chain") => whole = true,
            Id::Name("object") => tool.object(&value, 1)?,
            _ => by_options = true,
        }
    }
    let name = tool.one_name(options)?;
    let json = tool.json(output.as_deref())?;
    let list = collect(tool, name, want, by_options, whole)?;
    if json {
        let mut list: Vec<Value> = list.iter().map(|i| i.json().into()).collect();
        let value = if whole { Value::List(list) } else { list.remove(0) };
        tool.say(format_args!("{}\n", json::lines(&value)));
    } else {
        let mut out = String::new();
        for (i, info) in list.iter().enumerate() {
            if i != 0 {
                out.push('\n');
            }
            info.text(&mut out, 0, "/");
        }
        tool.say(out);
    }
    Ok(())
}

/// Each image by itself, following the names that they have. The first one is always there.
fn collect(tool: &mut Tool, mut name: String, mut want: Want, mut by_options: bool, whole: bool) -> Run<Vec<Info>> {
    let mut list: Vec<Info> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    loop {
        if !seen.insert(name.clone()) {
            tool.error(format_args!("Backing file '{name}' creates an infinite loop."));
            return Err(1);
        }
        let disk = tool.open(by_options, &name, &want)?;
        let info = Info::of(&*disk.node).map_err(|e| {
            tool.fault("", &e);
            1
        })?;
        let next = (info.full_backing.clone(), info.backing.clone());
        want.format = info.backing_format.clone();
        by_options = false;
        list.push(info);
        match next {
            (Some(full), _) if whole => name = full,
            (None, Some(backing)) if whole => {
                tool.error(format_args!("Could not determine absolute backing filename, but backing filename '{backing}' present"));
                return Err(1);
            }
            _ => return Ok(list),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        for (n, text) in [
            (0, "0 B"),
            (1, "1 B"),
            (999, "999 B"),
            (1000, "0.977 KiB"),
            (1023, "0.999 KiB"),
            (1024, "1 KiB"),
            (196608, "192 KiB"),
            (10 << 20, "10 MiB"),
            (1000 << 10, "0.977 MiB"),
            (10_200_000, "9.73 MiB"),
            (1 << 30, "1 GiB"),
            (1_023_590, "1e+03 KiB"),
            (u64::MAX, "16 EiB"),
        ] {
            assert_eq!(human(n), text);
        }
    }

    #[test]
    fn a_snapshot() {
        let s = Snapshot { id: "1".into(), name: "s1".into(), clock: 3_723_004_000_000, ..Snapshot::default() };
        let line = snapshot_line(&s);
        assert!(line.starts_with("1       s1                    0 B "), "{line}");
        assert!(line.ends_with(":00  0001:02:03.004         --"), "{line}");
        assert_eq!(line.len(), SNAPSHOT_HEAD.len());
    }
}
