// From: block.c, qemu-img.c, block/qcow2.c, block/file-posix.c
// Copyright (c) 2003-2008 Fabrice Bellard
// Copyright (c) 2004-2006 Fabrice Bellard
//! `create`, and the images that the other orders make.

use super::getopt::{Id, Long, Options};
use super::{HELP, OBJECT, Run, Tool};
use crate::bytes::{Bytes, Zeros};
use crate::crypto::{self, Stop, Wanted};
use crate::error::code::{EFBIG, EINVAL, ENOTSUP};
use crate::file::{Access, Driver, FileBytes, place};
use crate::nbd::{Remote, is_name};
use crate::node::Preallocation;
use crate::open::{self, Want, full_backing_name};
use crate::options::Flat;
use crate::options::create::{Kind, Known, Set, help, joined};
use crate::options::opts::wants_help;
use crate::qcow2;
use crate::{Error, Result};
use std::sync::Arc;

pub(super) const fn known(name: &'static str, kind: Kind, help: &'static str, default: Option<&'static str>) -> Known {
    Known { name, kind, help, default }
}

const SIZE: Known = known("size", Kind::Size, "Virtual disk size", None);

/// In the order in which they are printed.
const QCOW2: &[Known] = &[
    known("encryption", Kind::Switch, "Encrypt the image with format 'aes'. (Deprecated in favor of encrypt.format=aes)", None),
    known("encrypt.format", Kind::Text, "Encrypt the image, format choices: 'aes', 'luks'", None),
    known("encrypt.key-secret", Kind::Text, "ID of secret providing qcow AES key or LUKS passphrase", None),
    known("encrypt.cipher-alg", Kind::Text, "Name of encryption cipher algorithm", None),
    known("encrypt.cipher-mode", Kind::Text, "Name of encryption cipher mode", None),
    known("encrypt.ivgen-alg", Kind::Text, "Name of IV generator algorithm", None),
    known("encrypt.ivgen-hash-alg", Kind::Text, "Name of IV generator hash algorithm", None),
    known("encrypt.hash-alg", Kind::Text, "Name of encryption hash algorithm", None),
    known("encrypt.iter-time", Kind::Number, "Time to spend in PBKDF in milliseconds", None),
    known("cluster_size", Kind::Size, "qcow2 cluster size", Some("65536")),
    known("extended_l2", Kind::Switch, "Extended L2 tables", Some("off")),
    known("preallocation", Kind::Text, "Preallocation mode (allowed values: off, metadata, falloc, full)", None),
    known("compression_type", Kind::Text, "Compression method used for image cluster compression", Some("zlib")),
    SIZE,
    known("compat", Kind::Text, "Compatibility level (v2 [0.10] or v3 [1.1])", None),
    known("backing_file", Kind::Text, "File name of a base image", None),
    known("backing_fmt", Kind::Text, "Image format of the base image", None),
    known("data_file", Kind::Text, "File name of an external data file", None),
    known("data_file_raw", Kind::Switch, "The external data file must stay valid as a raw image", None),
    known("lazy_refcounts", Kind::Switch, "Postpone refcount updates", Some("off")),
    known("refcount_bits", Kind::Number, "Width of a reference count entry in bits", Some("16")),
];

const RAW: &[Known] = &[SIZE];

const LUKS: &[Known] = &[
    SIZE,
    known("key-secret", Kind::Text, "ID of the secret that provides the keyslot passphrase", None),
    known("cipher-alg", Kind::Text, "Name of encryption cipher algorithm", None),
    known("cipher-mode", Kind::Text, "Name of encryption cipher mode", None),
    known("ivgen-alg", Kind::Text, "Name of IV generator algorithm", None),
    known("ivgen-hash-alg", Kind::Text, "Name of IV generator hash algorithm", None),
    known("hash-alg", Kind::Text, "Name of encryption hash algorithm", None),
    known("iter-time", Kind::Number, "Time to spend in PBKDF in milliseconds", None),
    known("detached-header", Kind::Switch, "Create a detached LUKS header", None),
];

/// Of a file of the system.
const FILE: &[Known] = &[
    SIZE,
    known("nocow", Kind::Switch, "Turn off copy-on-write (valid only on btrfs)", None),
    known("preallocation", Kind::Text, "Preallocation mode (allowed values: off, falloc, full)", None),
    known("extent_size_hint", Kind::Size, "Extent size hint for the image file, 0 to disable", None),
];

/// Of a drive.
const DEVICE: &[Known] = &[SIZE];

/// Those in which the original can make an image, and this one cannot.
const NOT_YET: [&str; 10] = ["host_device", "host_cdrom", "luks", "parallels", "qcow", "qed", "vdi", "vhdx", "vmdk", "vpc"];

/// One in which an image can be made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Raw,
    Qcow2,
    Luks,
    /// Only the file, as raw.
    File,
}

impl Format {
    pub fn find(name: &str) -> Option<Self> {
        match name {
            "raw" => Some(Self::Raw),
            "qcow2" => Some(Self::Qcow2),
            "luks" => Some(Self::Luks),
            "file" => Some(Self::File),
            _ => None,
        }
    }

    /// The same, and why not. `file`: where the image would be, if it is known already.
    pub fn wanted(name: &str, file: Option<&str>) -> Result<Self> {
        if !open::FORMATS.contains(&name) {
            return Err(Error::invalid(format!("Unknown file format '{name}'")));
        }
        if let Some(file) = file.filter(|f| !is_name(f)) {
            place(file)?;
        }
        Self::find(name).ok_or_else(|| {
            if NOT_YET.contains(&name) {
                Error::new(ENOTSUP, format!("Images of format '{name}' cannot be made yet"))
            } else {
                Error::invalid(format!("Format driver '{name}' does not support image creation"))
            }
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Raw => "raw",
            Self::Qcow2 => "qcow2",
            Self::Luks => "luks",
            Self::File => "file",
        }
    }

    fn known(self) -> &'static [Known] {
        match self {
            Self::Raw => RAW,
            Self::Qcow2 => QCOW2,
            Self::Luks => LUKS,
            Self::File => FILE,
        }
    }

    /// No option yet, for an image with this name.
    pub fn options(self, name: &str) -> Result<Set> {
        Ok(Set::new(&[self.known(), of_place(name)?]))
    }
}

/// What the place adds to the options. One on another server is there already, as a device is.
fn of_place(name: &str) -> Result<&'static [Known]> {
    Ok(if is_name(name) || place(name)?.1 == Driver::Device { DEVICE } else { FILE })
}

/// `-o help`.
pub(super) fn print_help(tool: &mut Tool, format: &str, name: Option<&str>) -> Run {
    let found = tool.told(Format::wanted(format, None))?;
    match name {
        Some(name) => match of_place(name) {
            Ok(more) => {
                tool.say("Supported options:\n");
                tool.say(help(&[found.known(), more]));
            }
            Err(e) => {
                tool.fault("", &e);
                return Err(1);
            }
        },
        None => {
            tool.say(format_args!("Supported {format} options:\n"));
            tool.say(help(&[found.known()]));
            tool.say("\nThe protocol level may support further options.\nSpecify the target filename to include those options.\n");
        }
    }
    Ok(())
}

fn preallocation(set: &Set, format: Format) -> Result<Preallocation> {
    let Some(text) = set.text("preallocation") else { return Ok(Preallocation::Off) };
    Preallocation::parse(text).ok_or_else(|| match format {
        Format::Raw | Format::Luks | Format::File => Error::invalid(format!("invalid parameter value: {text}")),
        Format::Qcow2 => refused("preallocation", text),
    })
}

fn refused(name: &str, value: &str) -> Error {
    Error::invalid(format!("Parameter '{name}' does not accept value '{value}'"))
}

/// How a new image is encrypted.
pub(super) enum Encryption {
    Old(Option<String>),
    Luks(Wanted),
}

/// `iter-time` has a sign, and what is less than 0 is a very large one afterwards.
pub(super) fn time(set: &Set, prefix: &str) -> Result<()> {
    let name = format!("{prefix}iter-time");
    let large = set.number(&name).is_some_and(|n| n > i64::MAX as u64) && !set.text(&name).is_some_and(|t| t.trim_start().starts_with('-'));
    if large { Err(Error::invalid("Parameter 'iter-time' expects integer")) } else { Ok(()) }
}

pub(super) fn wanted(set: &Set, prefix: &str) -> Result<Wanted> {
    time(set, prefix)?;
    Wanted::read(prefix, &|name| {
        let name = format!("{prefix}{name}");
        if name.ends_with("iter-time") { set.number(&name).map(|n| n.to_string()) } else { set.text(&name).map(String::from) }
    })
}

/// The one of a qcow2 image, if there is one.
pub(super) fn encryption(set: &Set) -> Result<Option<Encryption>> {
    let format = match (set.switch("encryption"), set.text("encrypt.format")) {
        (Some(true), Some(_)) => return Err(Error::invalid("'encrypt.format' and its alias 'encryption' can't be used at the same time")),
        (Some(true), None) => "aes",
        (_, Some(format)) => format,
        (_, None) if LUKS.iter().any(|k| set.given(&format!("encrypt.{}", k.name))) => return Err(Error::invalid("Parameter 'encrypt.format' is missing")),
        (_, None) => return Ok(None),
    };
    match format {
        "aes" => Ok(Some(Encryption::Old(set.text("encrypt.key-secret").map(String::from)))),
        "luks" => wanted(set, "encrypt.").map(|w| Some(Encryption::Luks(w))),
        other => Err(refused("format", other)),
    }
}

/// How an encrypted image that was made with these options is opened.
pub(super) fn secret(set: &Set) -> Option<(&'static str, String)> {
    ["key-secret", "encrypt.key-secret"].into_iter().find_map(|k| set.text(k).map(|s| (k, s.to_string())))
}

/// What the documentation of QMP calls `BlockdevDriver`, as far as the program of Debian knows it. What is behind an image may be of any of them.
const DRIVERS: [&str; 47] = [
    "blkdebug", "blklogwrites", "blkreplay", "blkverify", "bochs", "cloop", "compress", "copy-before-write", "copy-on-read", "dmg", "file", "snapshot-access", "ftp", "ftps", "gluster",
    "host_cdrom", "host_device", "http", "https", "iscsi", "luks", "nbd", "nfs", "null-aio", "null-co", "nvme", "parallels", "preallocate", "qcow", "qcow2", "qed", "quorum", "raw", "rbd",
    "replication", "ssh", "throttle", "vdi", "vhdx", "vmdk", "vpc", "vvfat", "io_uring", "nvme-io_uring", "virtio-blk-vfio-pci", "virtio-blk-vhost-user", "virtio-blk-vhost-vdpa",
];

fn qcow2_options(set: &Set) -> Result<qcow2::Options> {
    if let Some(f) = set.text("backing_fmt").filter(|f| !DRIVERS.contains(f)) {
        return Err(refused("backing-fmt", f));
    }
    let own = |name: &str| set.text(name).map(String::from);
    Ok(qcow2::Options {
        size: set.number("size").unwrap_or(0).checked_next_multiple_of(512).ok_or(Error::code(EFBIG))?,
        version: match set.text("compat") {
            Some("0.10" | "v2") => 2,
            None | Some("1.1" | "v3") => 3,
            Some(other) => return Err(refused("version", other)),
        },
        cluster_size: set.number("cluster_size").unwrap_or(65536),
        refcount_bits: set.number("refcount_bits").map_or(16, |n| u32::try_from(n).unwrap_or(u32::MAX)),
        lazy_refcounts: set.switch("lazy_refcounts") == Some(true),
        extended_l2: set.switch("extended_l2") == Some(true),
        compression: match set.text("compression_type") {
            None | Some("zlib") => 0,
            Some("zstd") => 1,
            Some(other) => return Err(refused("compression-type", other)),
        },
        preallocation: preallocation(set, Format::Qcow2)?,
        backing_file: own("backing_file"),
        backing_format: own("backing_fmt"),
        data_file: own("data_file"),
        data_file_raw: set.switch("data_file_raw") == Some(true),
        // It takes long, so all the rest was looked at before.
        crypt: match encryption(set)? {
            None => None,
            Some(Encryption::Old(secret)) => Some(crypto::New::old(secret.as_deref())?),
            Some(Encryption::Luks(wanted)) => Some(crypto::New::luks(&wanted, &Stop::default())?),
        },
    })
}

/// A place that is on another server cannot be made: the one that there is has to be large enough, and it loses the header that it had.
fn existing(name: &str, least: u64) -> Result<Arc<dyn Bytes>> {
    let access = Access { write: true, resize: true, unmap: true, ..Access::default() };
    let place = Remote::from_options(Some(name), &mut Flat::new(), access).map_err(|e| {
        e.before("Protocol driver 'nbd' does not support creating new images, so an existing image must be selected as the target; however, opening the given target as an existing image failed: ")
    })?;
    let size = place.len()?;
    if size < least {
        return Err(Error::new(EINVAL, "Cannot grow NBD nodes"));
    }
    let first = place.zero(0, size.min(512), Zeros { unmap: true, fast: false });
    first.map_err(|e| e.at("Failed to clear the new image's first sector"))?;
    Ok(Arc::new(place))
}

fn empty(name: &str) -> Result<Arc<dyn Bytes>> {
    if is_name(name) {
        return existing(name, 0);
    }
    FileBytes::create(name, 0, Preallocation::Off)?;
    FileBytes::open(name, Access { write: true, resize: true, ..Access::default() }).map(|f| Arc::new(f) as Arc<dyn Bytes>)
}

/// Makes the image. One that could not be finished is taken away.
pub(super) fn make(format: Format, name: &str, set: &Set) -> Result<()> {
    if matches!(format, Format::Raw | Format::File) {
        // Only the name of the format is taken off, and what is left is a name of a file.
        let name = name.strip_prefix("raw:").unwrap_or(name);
        if is_name(name) {
            if let Some(mode) = set.text("preallocation").filter(|m| *m != "off") {
                return Err(Error::new(ENOTSUP, format!("Unsupported preallocation mode '{mode}'")));
            }
            let place = existing(name, set.number("size").unwrap_or(0))?;
            return place.sync();
        }
        return FileBytes::create(name, set.number("size").unwrap_or(0), preallocation(set, format)?);
    }
    let mut made = Vec::new();
    let done = (|| {
        let file = empty(name)?;
        made.push(name.to_string());
        if format == Format::Luks {
            let (wanted, how) = (wanted(set, "")?, preallocation(set, format)?);
            if set.switch("detached-header") == Some(true) {
                return crypto::create_apart(&*file, &wanted.make(true, &Stop::default())?);
            }
            let size = set.number("size").unwrap_or(0).checked_next_multiple_of(512).ok_or(Error::code(EFBIG))?;
            return crypto::create(&*file, &wanted.make(false, &Stop::default())?, size, how);
        }
        let data = match set.text("data_file") {
            Some(data) => {
                let bytes = empty(data)?;
                made.push(data.to_string());
                Some(bytes)
            }
            None => None,
        };
        qcow2::create(file, data, &qcow2_options(set)?)
    })();
    if done.is_err() {
        for (path, driver) in made.iter().filter_map(|n| place(n).ok()) {
            if driver == Driver::File && std::fs::metadata(&path).is_ok_and(|m| m.is_file()) {
                // What matters is the error that there was already.
                let _ = std::fs::remove_file(path);
            }
        }
    }
    done
}

/// Whether what was not written in an image that has just been made reads as zeros.
pub(super) fn reads_as_zeros(node: &dyn crate::node::Node, set: &Set) -> bool {
    let whole = set.text("preallocation").is_none_or(|p| p == "off") && set.switch("data_file_raw") != Some(true);
    let file = |name: &str| place(name).is_ok_and(|(path, _)| std::fs::metadata(path).is_ok_and(|m| m.is_file()));
    match node.qcow2() {
        // Its tables say that nothing is there.
        Some(_) if whole => true,
        // Of an encrypted disk, what was set apart and not written reads as noise.
        Some(i) if i.header().crypt_method != 0 => false,
        None if node.luks().is_some() => false,
        _ => file(node.file().name()),
    }
}

/// One with nothing in it, for whoever is not this tool. `from`: the name and the format of what is behind it, which is not looked at.
pub fn new(format: &str, name: &str, size: u64, from: Option<(&str, &str)>) -> Result<()> {
    let format = Format::wanted(format, Some(name))?;
    let mut set = format.options(name)?;
    set.set("size", &size.to_string())?;
    behind(format, &mut set, from.map(|f| f.0), from.map(|f| f.1))?;
    make(format, name, &set)
}

pub fn run(tool: &mut Tool, words: Vec<String>) -> Run {
    const LONGS: &[Long] = &[HELP, OBJECT];
    let mut options = Options::new(words, "F:b:f:ho:qu", LONGS);
    let (mut format, mut backing, mut backing_format, mut given) = ("raw".to_string(), None, None, Vec::new());
    let (mut quiet, mut alone) = (false, false);
    while let Some((id, value)) = tool.option(&mut options)? {
        match id {
            Id::Letter('F') => backing_format = Some(value),
            Id::Letter('b') => backing = Some(value),
            Id::Letter('f') => format = value,
            Id::Letter('o') => {
                given.push(value);
                tool.joined(&given)?;
            }
            Id::Letter('q') => quiet = true,
            Id::Letter('u') => alone = true,
            _ => tool.object(&value, 1)?,
        }
    }
    let given = tool.joined(&given)?;
    let mut names = options.others().into_iter();
    let name = names.next();
    if given.as_deref().is_some_and(wants_help) {
        return print_help(tool, &format, name.as_deref());
    }
    let Some(name) = name else { return tool.usage("Expecting image file name") };
    let size = match names.next() {
        Some(size) => Some(tool.bytes("image size", &size, 0, i64::MAX as u64)?),
        None => None,
    };
    if let Some(more) = names.next() {
        return tool.usage(format_args!("Unexpected argument: {more}"));
    }
    let asked = Asked { format: &format, name: &name, backing: backing.as_deref(), backing_format: backing_format.as_deref(), given: given.as_deref(), size, alone, quiet };
    create(tool, &asked).map_err(|e| {
        tool.fault(format_args!("{name}: "), &e);
        1
    })
}

impl Tool<'_> {
    /// Several `-o` as one.
    pub(super) fn joined(&mut self, given: &[String]) -> Run<Option<String>> {
        if given.is_empty() {
            return Ok(None);
        }
        joined(given).map(Some).map_err(|e| {
            self.fault("", &e);
            1
        })
    }
}

struct Asked<'a> {
    format: &'a str,
    name: &'a str,
    backing: Option<&'a str>,
    backing_format: Option<&'a str>,
    given: Option<&'a str>,
    size: Option<u64>,
    /// What is behind it is not looked at.
    alone: bool,
    quiet: bool,
}

fn create(tool: &mut Tool, asked: &Asked) -> Result<()> {
    let format = Format::wanted(asked.format, Some(asked.name))?;
    let mut set = format.options(asked.name)?;
    if let Some(given) = asked.given {
        set.parse(given)?;
    }
    if let Some(size) = asked.size {
        if set.given("size") {
            return Err(Error::invalid("The image size must be specified only once"));
        }
        set.set("size", &size.to_string())?;
    }
    let mut size = set.number("size").filter(|_| set.given("size"));
    behind(format, &mut set, asked.backing, asked.backing_format)?;
    let backing = set.text("backing_file").map(String::from);
    if let Some(backing) = &backing {
        if backing == asked.name {
            return Err(Error::invalid("Error: Trying to create an image with the same filename as the backing file"));
        }
        if backing.is_empty() {
            return Err(Error::invalid("Expected backing file name, got empty string"));
        }
        let format = set.text("backing_fmt").map(String::from);
        let without = Error::invalid("Backing file specified without backing format");
        if asked.alone {
            if format.is_none() {
                return Err(without);
            }
        } else {
            let access = Access { share: true, ..Access::default() };
            let want = Want { format: format.clone(), access, backing: true, ..Want::default() };
            let node = open::open(&full_backing_name(asked.name, backing)?, &want).map_err(|e| e.hint("Could not open backing image.\n"))?;
            if format.is_none() {
                return Err(without.hint(format!("Detected format of {}.\n", node.format())));
            }
            if size.is_none() {
                size = Some(node.len());
                set.set("size", &node.len().to_string())?;
            }
        }
    }
    if size.is_none() && format == Format::Luks && set.switch("detached-header") == Some(true) {
        // It is that of the data, wherever it is. This is shown as -1.
        set.set("size", &u64::MAX.to_string())?;
        size = Some(0);
    }
    if size.is_none() {
        return Err(Error::invalid("Image creation needs a size parameter"));
    }
    if !asked.quiet {
        tool.say(format_args!("Formatting '{}', fmt={} {}\n", asked.name, asked.format, set.line()));
        tool.flush();
    }
    make(format, asked.name, &set).map_err(|e| {
        if e.code != EFBIG {
            return e;
        }
        let hint = if set.number("cluster_size").is_some_and(|n| n != 0) { " (try using a larger cluster size)" } else { "" };
        Error::new(EFBIG, format!("The image size is too large for file format '{}'{hint}", asked.format))
    })
}

/// `-b` and `-F`, for the formats that can have something behind.
pub(super) fn behind(format: Format, set: &mut Set, backing: Option<&str>, backing_format: Option<&str>) -> Result<()> {
    let name = format.name();
    if let Some(b) = backing {
        set.set("backing_file", b).map_err(|_| Error::invalid(format!("Backing file not supported for file format '{name}'")))?;
    }
    if let Some(f) = backing_format {
        set.set("backing_fmt", f).map_err(|_| Error::invalid(format!("Backing file format not supported for file format '{name}'")))?;
    }
    Ok(())
}
