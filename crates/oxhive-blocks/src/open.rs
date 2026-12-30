// From: block.c, block/blkdebug.c, block/raw-format.c, block/bochs.c, block/cloop.c, block/dmg.c, block/qcow.c, block/vmdk.c, block/vpc.c
// The whole notices are in NOTICES.md.
//! Puts a disk together from its name: the file, its format and what is behind it.

use crate::above::{Compress, Detect};
use crate::ahead::Ahead;
use crate::bytes::{Bytes, Stretch, Zeros};
use crate::crypto::{Crypt, Luks, Stop};
use crate::debug::Debug;
use crate::error::code::*;
use crate::error::{strerror, warn};
use crate::faulty::{Faulty, Inside};
use crate::jobs::{Broken, Filter, Moment, Wish};
use crate::file::{Access, Cache, Driver, FileBytes, has_protocol, needs, place};
use crate::node::Node;
use crate::null::Null;
use crate::options::{Child, Flat, Object, Value};
use crate::qcow2::Image;
use crate::qcow2::format::{CRYPT_AES, CRYPT_NONE, Header};
use crate::qcow2::image::{Open, Parts};
use crate::qcow2::settings::{CACHE, Settings};
use crate::quorum::{Quorum, Rules};
use crate::raw::Raw;
use crate::verify::Verify;
use crate::{Error, Result};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Debug, Default)]
pub struct Want {
    pub format: Option<String>,
    pub access: Access,
    /// Also what is behind it.
    pub backing: bool,
    /// To check it: what a check can repair does not stop it.
    pub check: bool,
    /// No: only the tables will be looked at.
    pub data: bool,
    /// The option with which an encrypted disk is opened, and the name of its secret. Only for the first one.
    pub secret: Option<(&'static str, String)>,
    /// To leave the work of the passwords, which may be long, from another thread: whoever closes a disk that is still being opened says so here.
    pub stop: Stop,
    /// The disks that are open already, for those that take one by its name.
    pub names: Arc<Names>,
}

/// Disks that are open, by their `node-name`.
#[derive(Default)]
pub struct Names(pub HashMap<String, Arc<dyn Node>>);

impl std::fmt::Debug for Names {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_set().entries(self.0.keys()).finish()
    }
}
impl Names {
    fn get(&self, name: &str, write: bool) -> Result<Arc<dyn Node>> {
        let node = self.0.get(name).ok_or_else(|| Error::invalid(format!("Cannot find device='{name}' nor node-name='{name}'")))?;
        if write && !node.writable() {
            return Err(Error::new(EACCES, format!("Block node '{name}' is read-only")));
        }
        Ok(node.clone())
    }
    /// One that is taken as a file. Whoever opened it has it locked.
    fn below(&self, name: &str, write: bool) -> Result<Below> {
        let node = self.get(name, write)?;
        let path = node.file().name().to_string();
        Ok(Below { bytes: Arc::new(Inside(node)), file: None, path, alone: false })
    }
}

/// A chain that comes back to itself would never end.
const DEEPEST: u32 = 200;
const TOO_DEEP: &str = "There are too many disks one behind another";
/// What a format is looked for in.
const FIRST: usize = 512;

pub fn open(name: &str, want: &Want) -> Result<Arc<dyn Node>> {
    let mut more = Flat::new();
    if let Some((option, secret)) = &want.secret {
        more.set(option, secret.as_str());
    }
    layer(name, more, want, 0)
}

/// The same from options that were read already, as `driver=qcow2,file.filename=disk`.
pub fn from_options(options: Flat, want: &Want) -> Result<Arc<dyn Node>> {
    not_ours(&options)?;
    built(options, want, 0)
}

/// `name`, with more options for what is there.
pub fn open_with(name: &str, more: Flat, want: &Want) -> Result<Arc<dyn Node>> {
    not_ours(&more)?;
    layer(name, more, want, 0)
}

/// Nobody else says that a name was written by a person.
fn not_ours(o: &Flat) -> Result<()> {
    match o.iter().find(|(k, _)| k.rsplit('.').next() == Some(TYPED)) {
        Some((key, _)) => Err(Error::invalid(format!("Unexpected option '{key}'"))),
        None => Ok(()),
    }
}

fn layer(name: &str, mut more: Flat, want: &Want, depth: u32) -> Result<Arc<dyn Node>> {
    if let Some(mut options) = Flat::of_name(name)? {
        not_ours(&options)?;
        if want.format.is_some() {
            // What was asked for goes before what the name says.
            options.name("driver");
        }
        options.over(more);
        return built(options, want, depth);
    }
    let driver = match &want.format {
        Some(f) => Some(f.clone()),
        None => more.clone().name("driver"),
    };
    let whole = driver.as_deref().is_some_and(|d| WHOLE_DISKS.contains(&d));
    if more.has(if whole { "filename" } else { "file.filename" }) {
        return Err(Error::invalid(TWO_NAMES));
    }
    more.set(if whole { TYPED } else { FILE_TYPED }, name);
    built(more, want, depth)
}

const TWO_NAMES: &str = "Can't specify 'file' and 'filename' options at the same time";
/// The key of a name as a person writes it, that may begin with a protocol. In the option `filename` it is a path, whatever it looks like.
const TYPED: &str = "x-typed-name";
const FILE_TYPED: &str = "file.x-typed-name";
/// Those that are a disk without a format above them.
pub(crate) const WHOLE_DISKS: [&str; 9] = ["preallocate", "file", "host_device", "host_cdrom", "nbd", "null-co", "null-aio", "blkdebug", "blkverify"];

/// A file that is open, and what is between it and the format.
struct Below {
    bytes: Arc<dyn Bytes>,
    /// To say that it is in use.
    file: Option<Arc<FileBytes>>,
    path: String,
    /// Nobody else may write in the file, whatever is above.
    alone: bool,
}

fn not_said(path: &str) -> Error {
    Error::invalid(format!("The format of '{path}' has to be said, for example format=raw or format=qcow2: what a guest writes in a raw disk could be taken for another one"))
}

/// The options that every disk has. They change how what is below is opened.
fn common(o: &mut Flat, access: &mut Access) -> Result<()> {
    access.write &= !access.look;
    if let Some(name) = o.text("node-name")?
        && !crate::options::is_identifier(&name)
    {
        return Err(Error::invalid(format!("Invalid node-name: '{name}'")));
    }
    let direct = o.switch("cache.direct")?.unwrap_or(access.cache.direct());
    let never = o.switch("cache.no-flush")?.unwrap_or(access.cache == Cache::Unsafe);
    let through = o.switch("cache.writeback")?.map_or(access.cache.through(), |w| !w);
    access.cache = match (never, direct, through) {
        (true, false, _) => Cache::Unsafe,
        (_, true, false) => Cache::None,
        (_, true, true) => Cache::Directsync,
        (_, _, true) => Cache::Writethrough,
        _ => Cache::Writeback,
    };
    if o.switch("read-only")? == Some(true) {
        access.write = false;
    }
    o.switch("auto-read-only")?;
    if let Some(share) = o.switch("force-share")? {
        access.share = share;
        if share && access.write {
            return Err(Error::invalid("force-share=on can only be used with read-only images"));
        }
    }
    access.share |= access.look;
    match o.text("discard")?.as_deref() {
        None => {}
        Some("unmap" | "on") => access.unmap = true,
        Some("ignore" | "off") => access.unmap = false,
        Some(_) => return Err(Error::invalid("Invalid discard option")),
    }
    match o.text("detect-zeroes")?.as_deref() {
        None | Some("off") => Ok(()),
        // Whoever builds the disk has seen to it.
        Some("on" | "unmap") => Ok(()),
        Some(other) => Err(Error::invalid(format!("invalid parameter value: {other}"))),
    }
}

/// Between a raw disk and the faults below it: they ask for whole blocks.
const WHOLE: &str = "x-whole-blocks";

/// What `file=...` says, or the options of a disk that is only a file.
fn below(mut o: Flat, mut access: Access, names: &Arc<Names>, depth: u32) -> Result<Below> {
    if depth > DEEPEST {
        return Err(Error::invalid(TOO_DEEP));
    }
    common(&mut o, &mut access)?;
    let mut typed = o.text(TYPED)?;
    let mut driver = o.name("driver");
    if typed.is_none() && driver.is_none() && !o.has("filename") {
        return Err(Error::invalid("Must specify either driver or file"));
    }
    if let Some(rest) = typed.as_deref().and_then(|n| n.strip_prefix("blkdebug:")).filter(|_| driver.as_deref().is_none_or(|d| d == "blkdebug")) {
        let (config, image) = rest.split_once(':').ok_or(Error::invalid("blkdebug requires both config file and image path"))?;
        if !config.is_empty() {
            o.set("config", config);
        }
        driver = Some("blkdebug".into());
        typed = Some(image.to_string());
    }
    if driver.is_none() && typed.as_deref().is_some_and(|n| n.starts_with(VERIFY)) {
        driver = Some("blkverify".into());
    }
    if let Some((null @ ("null-co" | "null-aio"), _)) = typed.as_deref().and_then(|n| n.split_once(':'))
        && driver.is_none()
    {
        driver = Some(null.into());
    }
    let done = |o: &Flat, driver: &str| o.done(driver, false);
    if driver.is_none() && typed.as_deref().is_some_and(crate::nbd::is_name) {
        driver = Some("nbd".into());
    }
    match driver.as_deref() {
        Some("nbd") => {
            let remote = crate::nbd::Remote::from_options(typed.as_deref(), &mut o, access)?;
            done(&o, "nbd")?;
            let path = remote.name().to_string();
            Ok(Below { bytes: Arc::new(remote), file: None, path, alone: false })
        }
        None | Some("file" | "host_device" | "host_cdrom") => {
            for key in ["aio", "pr-manager", "aio-max-batch"] {
                o.text(key)?;
            }
            let unguarded = match o.text("locking")?.as_deref() {
                None | Some("auto" | "on") => false,
                Some("off") => true,
                Some(other) => return Err(Error::invalid(format!("invalid parameter value: {other}"))),
            };
            for key in ["drop-cache", "x-check-cache-dropped"] {
                o.switch(key)?;
            }
            let given = driver.as_deref().and_then(Driver::parse);
            let (path, kind) = match (typed, given) {
                (Some(name), None) => place(&name)?,
                // Only its own protocol is taken off.
                (Some(name), Some(kind)) => (name.strip_prefix(&format!("{}:", kind.text())).unwrap_or(&name).to_string(), kind),
                (None, _) => {
                    let path = o.text("filename")?;
                    let path = path.ok_or_else(|| Error::invalid(format!("The '{}' block driver requires a file name", given.unwrap_or(Driver::File).text())))?;
                    let kind = given.unwrap_or_else(|| Driver::of(&path));
                    (path, kind)
                }
            };
            done(&o, kind.text())?;
            let file = Arc::new(FileBytes::open_unlocked(&path, kind, Access { resize: access.write, unguarded, ..access })?);
            Ok(Below { bytes: file.clone(), file: Some(file), path, alone: false })
        }
        Some(kind @ ("null-co" | "null-aio")) => {
            let all = format!("{kind}://");
            if typed.as_ref().is_some_and(|t| *t != all) {
                return Err(Error::invalid(format!("The only allowed filename for this driver is '{all}'")));
            }
            let null = Null::new(if kind == "null-co" { "null-co" } else { "null-aio" }, &mut o)?;
            done(&o, kind)?;
            Ok(Below { bytes: Arc::new(null), file: None, path: all, alone: false })
        }
        Some("blkdebug") => {
            let inner = match (typed, o.child("image")?) {
                (None, Some(Child::Options(image))) => below(image, access, names, depth + 1)?,
                (None, Some(Child::Named(name))) => names.below(&name, access.write)?,
                (Some(name), _) => {
                    let mut image = Flat::new();
                    image.set(TYPED, name);
                    below(image, access, names, depth + 1)?
                }
                (None, _) => return Err(Error::invalid("A block device must be specified for \"image\"")),
            };
            if o.switch(WHOLE)? == Some(true) {
                // Whoever asks for whole blocks has the rest of each read before it is written, as when it is the disk itself.
                let kind = kind_of(&*inner.bytes);
                let node = Faulty::new(Arc::new(Raw::new(inner.bytes, access.write)?.kind(kind)), &mut o)?;
                done(&o, "blkdebug")?;
                return Ok(Below { bytes: Arc::new(Inside(Arc::new(node))), file: inner.file, path: inner.path, alone: inner.alone });
            }
            let debug = Debug::new(inner.bytes, &mut o)?.flushed(access.cache != Cache::Unsafe);
            done(&o, "blkdebug")?;
            Ok(Below { bytes: Arc::new(debug), ..inner })
        }
        Some("preallocate") => {
            let inner = match o.child("file")? {
                Some(Child::Options(file)) => below(file, access, names, depth + 1)?,
                Some(Child::Named(name)) => names.below(&name, access.write)?,
                _ => return Err(Error::invalid("A block device must be specified for \"file\"")),
            };
            // Before anything of it is changed.
            lock(&inner.file, access, true)?;
            let ahead = Ahead::new(inner.bytes, &mut o, access.write)?;
            done(&o, "preallocate")?;
            Ok(Below { bytes: Arc::new(ahead), alone: true, file: inner.file, path: inner.path })
        }
        Some(several @ ("quorum" | "blkverify")) => {
            let node = if several == "blkverify" {
                verified(o, typed, access, names, depth)?
            } else {
                if let Some(name) = typed {
                    o.set("filename", name);
                }
                voted(o, access, names, depth)?
            };
            let path = node.again().name;
            Ok(Below { bytes: Arc::new(Inside(node)), file: None, path, alone: false })
        }
        // A format inside of another.
        Some(other) if FORMATS.contains(&other) => {
            if let Some(name) = typed {
                o.set(FILE_TYPED, name);
            }
            let node = built(o, &Want { format: Some(other.to_string()), access, backing: true, data: true, names: names.clone(), ..Want::default() }, depth + 1)?;
            let path = node.file().name().to_string();
            Ok(Below { bytes: Arc::new(Inside(node)), file: None, path, alone: false })
        }
        Some(other) => Err(unknown(other)),
    }
}

/// Whether this program has a driver, also if it is only written down with the others. It is asked to open a disk of zeros with it: nothing outside is touched.
pub fn is_made(driver: &str) -> bool {
    let mut o = Flat::new();
    o.set("driver", driver);
    o.set("file.driver", "null-co");
    match from_options(o, &Want::default()) {
        Ok(_) => true,
        Err(e) => e.to_string() != unknown(driver).to_string(),
    }
}

fn unknown(driver: &str) -> Error {
    if FORMATS.contains(&driver) {
        Error::new(ENOTSUP, format!("The format '{driver}' is not supported yet"))
    } else {
        Error::invalid(format!("Unknown driver '{driver}'"))
    }
}

fn built(o: Flat, want: &Want, depth: u32) -> Result<Arc<dyn Node>> {
    let mut look = o.clone();
    let detect = look.text("detect-zeroes")?.filter(|d| d == "on" || d == "unmap");
    let gives = match look.text("discard")?.as_deref() {
        None => want.access.unmap,
        Some(d) => d == "unmap" || d == "on",
    };
    let node = built_plain(o, want, depth)?;
    match detect.as_deref() {
        None => Ok(node),
        Some("unmap") if !gives => Err(Error::invalid("setting detect-zeroes to unmap is not allowed without setting discard operation to unmap")),
        Some(how) => Ok(Arc::new(Detect::new(node, how == "unmap"))),
    }
}

/// A whole disk below another, by its name or with its options, and whether nobody else has it.
fn disk_below(o: &mut Flat, key: &str, access: Access, want: &Want, depth: u32) -> Result<(Arc<dyn Node>, bool)> {
    match o.child(key)? {
        Some(Child::Named(name)) => Ok((want.names.get(&name, access.write)?, false)),
        Some(Child::Options(file)) => Ok((built(file, &Want { access, format: None, backing: true, data: true, ..want.clone() }, depth + 1)?, true)),
        _ => Err(Error::invalid(format!("A block device must be specified for \"{key}\""))),
    }
}

/// `copy-before-write`.
fn before(mut o: Flat, want: &Want, depth: u32) -> Result<Arc<dyn Node>> {
    let mut access = want.access;
    common(&mut o, &mut access)?;
    if access.look {
        // Its target would be written.
        return Err(Error::new(ENOTSUP, "copy-before-write cannot be opened only to look at it"));
    }
    let broken = match o.text("on-cbw-error")?.as_deref() {
        None | Some("break-guest-write") => Broken::Write,
        Some("break-snapshot") => Broken::Copy,
        Some(other) => return Err(Error::invalid(format!("Parameter 'on-cbw-error' does not accept value '{other}'"))),
    };
    let most = o.number("cbw-timeout")?.filter(|&s| s > 0).map(|s| Duration::from_secs(s.min(u32::MAX.into())));
    let least = o.size("min-cluster-size")?.unwrap_or(0);
    if least > 0 && !least.is_power_of_two() {
        return Err(Error::invalid("min-cluster-size needs to be a power of 2"));
    }
    if least > i64::MAX as u64 {
        return Err(Error::invalid(format!("min-cluster-size too large: {least} > {}", i64::MAX)));
    }
    let mut noted = o.group("bitmap");
    let bits = match (noted.text("node")?, noted.text("name")?) {
        (None, None) => None,
        (Some(node), Some(name)) => {
            let node = want.names.get(&node, false)?;
            let found = node.notes().and_then(|n| n.find(&name)).ok_or_else(|| Error::invalid(format!("Bitmap '{name}' could not be found")))?;
            Some(found.track.now())
        }
        _ => return Err(Error::invalid("a bitmap needs its 'node' and its 'name'")),
    };
    let (disk, own) = disk_below(&mut o, "file", access, want, depth)?;
    let (target, own_target) = disk_below(&mut o, "target", Access { write: true, ..access }, want, depth)?;
    o.done("copy-before-write", false)?;
    let filter = Filter::new(disk, target, bits.as_ref(), [own, own_target], &Wish { broken, most, least });
    Ok(Arc::new(filter.map_err(|e| e.before("Cannot create block-copy-state: "))?))
}

/// `compress` as the disk itself.
fn compress(mut o: Flat, want: &Want, depth: u32) -> Result<Arc<dyn Node>> {
    let mut access = want.access;
    common(&mut o, &mut access)?;
    let Some(Child::Options(file)) = o.child("file")? else {
        return Err(Error::invalid("A block device must be specified for \"file\""));
    };
    o.done("compress", false)?;
    let node = built(file, &Want { access, format: None, backing: true, data: true, ..want.clone() }, depth + 1)?;
    Ok(Arc::new(Compress::new(node)?))
}

/// `throttle` as the disk itself.
fn limited(mut o: Flat, want: &Want, depth: u32) -> Result<Arc<dyn Node>> {
    let mut access = want.access;
    common(&mut o, &mut access)?;
    let group = crate::limits::of_program().get(&crate::limits::group_of(&mut o, true)?)?;
    let file = o.child("file")?;
    o.done("throttle", false)?;
    let node = match file {
        Some(Child::Options(file)) => built(file, &Want { access, format: None, backing: true, data: true, ..want.clone() }, depth + 1)?,
        Some(Child::Named(name)) => want.names.get(&name, access.write)?,
        _ => return Err(Error::invalid("A block device must be specified for \"file\"")),
    };
    let disk = crate::limits::Disk::new();
    disk.join(&group);
    Ok(Arc::new(crate::limits::Limited::new(node, disk)))
}

fn built_plain(mut o: Flat, want: &Want, depth: u32) -> Result<Arc<dyn Node>> {
    if depth > DEEPEST {
        return Err(Error::invalid(TOO_DEEP));
    }
    let given = match (o.name("driver"), &want.format) {
        (Some(_), Some(_)) => return Err(Error::invalid("Driver specified twice")),
        (a, b) => a.or(b.clone()),
    };
    if let Some(f) = &given
        && !FORMATS.contains(&f.as_str())
    {
        return Err(unknown(f));
    }
    // The file is the disk, and its options are here.
    if given.as_deref() == Some("blkdebug") {
        return faulty(o, want, depth);
    }
    if given.as_deref() == Some("compress") {
        return compress(o, want, depth);
    }
    if given.as_deref() == Some("throttle") {
        return limited(o, want, depth);
    }
    if given.as_deref() == Some("copy-before-write") {
        return before(o, want, depth);
    }
    if given.as_deref() == Some("snapshot-access") {
        let mut access = want.access;
        common(&mut o, &mut access)?;
        let (node, _) = disk_below(&mut o, "file", access, want, depth)?;
        o.done("snapshot-access", false)?;
        let shield = node.shield().ok_or(Error::invalid("snapshot-access needs a copy-before-write as its 'file'"))?;
        return Ok(Moment::new(shield.clone()));
    }
    if let Some(d @ ("quorum" | "blkverify")) = given.as_deref() {
        let mut access = want.access;
        common(&mut o, &mut access)?;
        return if d == "quorum" { voted(o, access, &want.names, depth) } else { verified(o, None, access, &want.names, depth) };
    }
    if let Some(f @ ("file" | "host_device" | "host_cdrom" | "nbd" | "null-co" | "null-aio" | "preallocate")) = given.as_deref() {
        no_backing(&mut o, want, f, false)?;
        o.set("driver", f);
        let b = below(o, want.access, &want.names, depth)?;
        lock(&b.file, want.access, b.alone)?;
        let kind = kind_of(&*b.bytes);
        return Ok(Arc::new(Raw::new(b.bytes, want.access.write)?.kind(kind)));
    }
    let mut access = want.access;
    common(&mut o, &mut access)?;
    let write = access.write;
    let mut file = match o.child("file")? {
        Some(Child::Options(file)) => Ok(file),
        Some(Child::Named(name)) => Err(name),
        _ if given.is_none() => return Err(Error::invalid("Must specify either driver or file")),
        _ => return Err(Error::invalid("A block device must be specified for \"file\"")),
    };
    let said = file.as_ref().is_ok_and(|f| f.has("discard"));
    if let Ok(file) = &mut file
        && given.as_deref() == Some("raw")
        && file.has("align")
    {
        // A raw disk has its size already. A format makes its file longer, and orders its own writes in whole blocks.
        file.set(WHOLE, "on");
    }
    let b = match file {
        Ok(file) => below(file, access, &want.names, depth)?,
        Err(name) => want.names.below(&name, write)?,
    };
    let format = match &given {
        Some(f) => f.as_str(),
        // Nobody can have written another format there.
        None if access.said && ["null-co", "null-aio", "host_cdrom"].contains(&kind_of(&*b.bytes)) => "raw",
        // What is behind is written too, when what is above is brought down to it.
        None if access.said && (write || depth > 0) => return Err(not_said(&b.path)),
        None if b.bytes.len()? == 0 => "raw",
        None => {
            let mut first = [0; FIRST];
            b.bytes.read(0, &mut first).map_err(|e| e.at("Could not read image for determining its format"))?;
            match probe(&first, &b.path) {
                "raw" => "raw",
                // Only read, but a guest may have written it before.
                _ if access.said => return Err(not_said(&b.path)),
                other => other,
            }
        }
    };
    let want = Want { access, format: None, ..want.clone() };
    match format {
        "raw" => {
            let said: Object = o.iter().filter(|(k, _)| ["offset", "size"].contains(k)).map(|(k, v)| (k, v.clone())).collect();
            let part = (o.size("offset")?, o.size("size")?);
            let guessed = given.is_none() && write;
            if guessed {
                let again = b.bytes.again();
                let faults = again.options.get("driver").and_then(Value::text) == Some("blkdebug");
                warn(format!(
                    "WARNING: Image format was not specified for '{}' and probing guessed raw.\n         \
                     Automatically detecting the format is dangerous for raw images, write operations on block 0 will be restricted.\n         \
                     Specify the 'raw' format explicitly to remove the restrictions.",
                    if faults { &again.name } else { &b.path }
                ));
            }
            no_backing(&mut o, &want, "raw", true)?;
            o.done("raw", true)?;
            lock(&b.file, access, b.alone)?;
            let mut raw = Raw::new(b.bytes, write)?.with_options(said);
            if part != (None, None) {
                raw = raw.part(part.0.unwrap_or(0), part.1)?;
            }
            Ok(Arc::new(if guessed { raw.guessed() } else { raw }))
        }
        "qcow2" => {
            lock(&b.file, access, true)?;
            if let Some(file) = b.file.as_ref().filter(|_| !said) {
                file.judged();
            }
            qcow2(b, o, &want, depth)
        }
        "luks" => {
            lock(&b.file, access, true)?;
            let secret = o.text("key-secret")?;
            let apart = match o.child("header")? {
                None | Some(Child::Nothing) => None,
                Some(Child::Named(name)) => Some(want.names.below(&name, write)?.bytes),
                Some(Child::Options(header)) => {
                    let header = below(header, access, &want.names, depth + 1)?;
                    lock(&header.file, access, true)?;
                    Some(header.bytes)
                }
            };
            o.done("luks", true)?;
            Ok(Arc::new(Luks::open(b.bytes, apart, secret.as_deref(), want.data, write, &want.stop)?))
        }
        // They can only be read, and whoever wants to write is told so before the file is looked at.
        "bochs" | "cloop" | "dmg" if write => Err(Error::new(EACCES, "Image is read-only")),
        "bochs" => {
            let mut first = [0; FIRST];
            b.bytes.read(0, &mut first)?;
            Err(if probe(&first, "") == "bochs" { unknown("bochs") } else { Error::invalid("Image not in Bochs format") })
        }
        other => Err(unknown(other)),
    }
}

/// The key of an image, as its header and the options say.
fn crypt(file: &dyn Bytes, header: &Header, format: Option<&str>, secret: Option<&str>, data: bool, stop: &Stop) -> Result<Option<Arc<Crypt>>> {
    let kind = match header.crypt_method {
        CRYPT_NONE => None,
        CRYPT_AES => Some("aes"),
        _ => Some("luks"),
    };
    match (kind, format) {
        (None, Some(asked)) => return Err(Error::invalid(format!("No encryption in image header, but options specified format '{asked}'"))),
        (Some(is), Some(asked)) if is != asked => {
            return Err(Error::invalid(format!("Header reported '{is}' encryption format but options specify '{asked}'")));
        }
        _ => {}
    }
    Ok(match (kind, header.crypto) {
        (Some("luks"), Some((at, len))) if data => Some(Arc::new(Crypt::luks(file, at, len, secret, stop)?)),
        (Some("aes"), _) if data => Some(Arc::new(Crypt::old(secret)?)),
        _ => None,
    })
}

const VERIFY: &str = "blkverify:";

/// One of several disks, with the format that is asked for or found in it. What names only a file is that file as it is.
fn member(mut o: Flat, access: Access, names: &Arc<Names>, depth: u32) -> Result<Arc<dyn Node>> {
    if !o.has("driver")
        && let Some(path) = o.name("filename")
    {
        o.set("driver", Driver::of(&path).text());
        o.set("filename", path);
    }
    built(o, &Want { access, backing: true, data: true, names: names.clone(), ..Want::default() }, depth + 1)
}

/// `quorum`. The options are looked at in the order of `docs/engine-specs/QUORUM.md`.
fn voted(mut o: Flat, access: Access, names: &Arc<Names>, depth: u32) -> Result<Arc<dyn Node>> {
    let own: Object =
        o.iter().filter(|(k, _)| ["vote-threshold", "blkverify", "rewrite-corrupted", "read-pattern"].contains(k)).map(|(k, v)| (k, v.clone())).collect();
    let not_a_list = || Error::invalid("Option children is not a valid array");
    let children = o.children("children").map_err(|_| not_a_list())?;
    if o.iter().any(|(k, _)| k.starts_with("children.")) {
        return Err(not_a_list());
    }
    if children.is_empty() {
        return Err(Error::invalid("Number of provided children must be 1 or more"));
    }
    let threshold = o.number("vote-threshold")?.unwrap_or(0);
    let verify = o.switch("blkverify")?.unwrap_or(false);
    let rewrite = o.switch("rewrite-corrupted")?.unwrap_or(false);
    let pattern = o.text("read-pattern")?;
    if threshold < 1 {
        return Err(Error::invalid("Parameter 'vote-threshold' expects a value >= 1"));
    }
    if threshold > children.len() as u64 {
        return Err(Error::invalid("threshold may not exceed children count"));
    }
    let in_order = match pattern.as_deref() {
        None | Some("quorum") => false,
        Some("fifo") => true,
        Some(_) => return Err(Error::invalid("Please set read-pattern as fifo or quorum")),
    };
    if in_order {
        // The original takes them and says nothing.
        for (name, _) in [("blkverify", verify), ("rewrite-corrupted", rewrite)].into_iter().filter(|(_, on)| *on) {
            warn(format!("warning: {name}=on does nothing with read-pattern=fifo"));
        }
    } else if verify {
        if children.len() != 2 || threshold != 2 {
            return Err(Error::invalid("blkverify=on can only be set if there are exactly two files and vote-threshold is 2"));
        }
        if rewrite {
            return Err(Error::invalid("rewrite-corrupted=on cannot be used with blkverify=on"));
        }
    }
    let rules = Rules { threshold: threshold as usize, in_order, verify: verify && !in_order, rewrite: rewrite && !in_order };
    let mut nodes = Vec::new();
    for child in children {
        let node = match child {
            Child::Options(options) => {
                // Whoever is written again has to be open for it, also when nobody writes in the whole.
                let write = access.write || rules.rewrite && !access.look && options.clone().switch("read-only")? == Some(false);
                member(options, Access { write, ..access }, names, depth)?
            }
            Child::Named(name) => names.get(&name, access.write)?,
            Child::Nothing => return Err(not_a_list()),
        };
        if rules.rewrite && !access.look && !node.writable() {
            return Err(Error::new(EPERM, "Block node is read-only"));
        }
        nodes.push(node);
    }
    let node = Quorum::new(nodes, rules, access.write, own)?;
    o.done("quorum", true)?;
    Ok(Arc::new(node))
}

/// `blkverify`. `name`: as a person writes it, of both disks or only of the one that is tried.
fn verified(mut o: Flat, name: Option<String>, access: Access, names: &Arc<Names>, depth: u32) -> Result<Arc<dyn Node>> {
    let mut name = name.or(o.name(TYPED));
    if let Some(rest) = name.as_deref().and_then(|n| n.strip_prefix(VERIFY)) {
        let (raw, test) = rest.split_once(':').ok_or(Error::invalid("blkverify requires raw copy and original image path"))?;
        if o.has("raw") || o.has("raw.filename") {
            return Err(Error::invalid(TWO_NAMES));
        }
        o.set("raw.filename", raw);
        name = Some(test.to_string());
    }
    let given = |o: &mut Flat, key: &str| match o.child(key)? {
        Some(Child::Options(options)) => member(options, access, names, depth),
        Some(Child::Named(name)) => names.get(&name, access.write),
        _ => Err(Error::invalid(format!("A block device must be specified for \"{key}\""))),
    };
    let raw = given(&mut o, "raw")?;
    let test = match name {
        None => given(&mut o, "test")?,
        Some(name) => {
            let more = match o.child("test")? {
                Some(Child::Options(more)) => more,
                Some(_) => return Err(Error::invalid("Cannot reference an existing block device with additional options or a new filename")),
                None => Flat::new(),
            };
            layer(&name, more, &Want { access, backing: true, data: true, names: names.clone(), ..Want::default() }, depth + 1)?
        }
    };
    o.done("blkverify", false)?;
    if raw.len() != test.len() {
        warn(format!("warning: the disk that is tried has {} bytes, and the one that it is compared with {}", test.len(), raw.len()));
    }
    Ok(Arc::new(Verify::new(raw, test)))
}

/// `blkdebug` as the disk itself: what is below it is a disk too, with its own format.
fn faulty(mut o: Flat, want: &Want, depth: u32) -> Result<Arc<dyn Node>> {
    let mut name = None;
    for key in [TYPED, "x-image"] {
        name = name.or(o.name(key));
    }
    if let Some(rest) = name.as_deref().and_then(|n| n.strip_prefix("blkdebug:")) {
        let (config, image) = rest.split_once(':').ok_or(Error::invalid("blkdebug requires both config file and image path"))?;
        if !config.is_empty() {
            o.set("config", config);
        }
        name = Some(image.to_string());
    }
    let mut access = want.access;
    common(&mut o, &mut access)?;
    let want = Want { access, format: None, backing: true, data: true, ..want.clone() };
    let node = match (name, o.child("image")?) {
        (None, Some(Child::Options(mut image))) => {
            // Without a driver it is a plain file, and nobody looks for a format in it.
            if !image.has("driver")
                && let Some(path) = image.name("filename")
            {
                image.set("driver", Driver::of(&path).text());
                image.set("filename", path);
            }
            built(image, &want, depth + 1)?
        }
        (None, Some(Child::Named(name))) => want.names.get(&name, access.write)?,
        (Some(_), Some(Child::Named(_))) => return Err(Error::invalid("Cannot reference an existing block device with additional options or a new filename")),
        // The name is of the disk that the options say.
        (Some(name), Some(Child::Options(image))) if image.has("driver") => layer(&name, image, &want, depth + 1)?,
        (Some(name), image) => {
            let mut image = if let Some(Child::Options(image)) = image { image } else { Flat::new() };
            if image.has("filename") {
                return Err(Error::invalid(TWO_NAMES));
            }
            image.set(TYPED, name);
            let b = below(image, want.access, &want.names, depth + 1)?;
            lock(&b.file, want.access, b.alone)?;
            let kind = kind_of(&*b.bytes);
            Arc::new(Raw::new(b.bytes, want.access.write)?.kind(kind))
        }
        (None, _) => return Err(Error::invalid("A block device must be specified for \"image\"")),
    };
    let node = Faulty::new(node, &mut o)?;
    o.done("blkdebug", false)?;
    Ok(Arc::new(node))
}

/// The name of an image in what is told of its closing or of its emptying: that of its file, also with options of its own.
pub(crate) fn file_name(node: &dyn Node) -> String {
    node.qcow2().map_or_else(|| node.file().again(), |q| q.file.again()).name
}

/// What the original says when an image cannot be flushed as it closes: of the disk, if it is flushed once more before (`twice`), of its tables, and of the
/// file. The order is that of `bdrv_close` in block.c and of `qcow2_inactivate` in block/qcow2.c, both of 10.0.16: it was read there, and not seen in a
/// program, because the 10.0.13 of Debian does not say the lines of the disk and of the file. Ours writes all the tables together, so none of them is
/// known to be there. Of an image that was given up there is only the file.
pub(crate) fn not_closed(node: &dyn Node, e: &Error, twice: bool) -> Vec<String> {
    let why = strerror(e.code);
    let file = format!("Failed flush for '{}' during close: {why}", file_name(node));
    let mut lines = Vec::new();
    // Only what is kept apart: there it is the file of the data that says it, by the name that it was given or by the one that it gets alone.
    if let Some(q) = node.qcow2()
        && let Some(data) = &q.data
        && data.sync().is_err()
        && q.file.sync().is_ok()
    {
        let name = data.again().name;
        return vec![format!("Failed flush for '{}' during close: {why}", if name.starts_with("json:") { "#block001" } else { &name })];
    }
    if let Some((l2, refcounts)) = node.qcow2().and_then(|q| q.held_back()) {
        // Nothing went to the drive, so nothing is wrong with it.
        lines.push(file);
        if l2 {
            lines.push(format!("Failed to flush the L2 table cache: {why}"));
        }
        if refcounts {
            lines.push(format!("Failed to flush the refcount block cache: {why}"));
        }
        return lines;
    }
    if twice {
        lines.push(file.clone());
    }
    if node.qcow2().is_some() && e.code != ENOMEDIUM {
        lines.push(format!("Failed to flush the L2 table cache: {why}"));
        lines.push(format!("Failed to flush the refcount block cache: {why}"));
    }
    lines.push(file);
    lines
}

/// The driver of a disk that is only a file.
fn kind_of(file: &dyn Bytes) -> &'static str {
    let options = file.again().options;
    let driver = options.get("driver").and_then(Value::text).unwrap_or("file");
    WHOLE_DISKS.into_iter().find(|d| *d == driver).unwrap_or("file")
}

/// `tables`: they cannot change under whoever reads them.
fn lock(file: &Option<Arc<FileBytes>>, access: Access, tables: bool) -> Result<()> {
    let Some(file) = file else { return Ok(()) };
    let (does, lets) = needs(access, tables);
    file.lock(does, lets)
}

/// Takes out the options of what is behind, for a disk that can have something there. Only of one that is opened with it.
fn behind(o: &mut Flat, want: &Want, name: &str, format: bool) -> Result<Option<Child>> {
    if o.iter().any(|(k, v)| k == "backing" && v.text() == Some("")) {
        let program = std::env::args().next().unwrap_or_default();
        let program = program.rsplit('/').next().unwrap_or_default();
        warn(format!("{program}: warning: Use of \"backing\": \"\" is deprecated; use \"backing\": null instead"));
        o.set("backing", Value::Null);
    }
    if !want.backing {
        // Nobody would look at it. Without a file behind there is nothing to look at either.
        let left: Object = o.iter().filter(|(k, v)| (*k == "backing" && **v != Value::Null) || k.starts_with("backing.")).map(|(k, v)| (k, v.clone())).collect();
        Flat::of_tree(&left)?.done(name, format)?;
    }
    o.child("backing")
}

fn no_backing(o: &mut Flat, want: &Want, name: &str, format: bool) -> Result<()> {
    match behind(o, want, name, format)? {
        None | Some(Child::Nothing) => Ok(()),
        _ => Err(Error::invalid("Driver doesn't support backing files")),
    }
}

fn qcow2(b: Below, mut o: Flat, want: &Want, depth: u32) -> Result<Arc<dyn Node>> {
    let settings = Settings::take(&mut o)?;
    let backing = behind(&mut o, want, "qcow2", true)?;
    // Whoever does not want the data does not look at what is said of it.
    let data = o.child("data-file")?.filter(|_| want.data);
    let mut encrypt = o.group("encrypt");
    let (encryption, secret) = (encrypt.text("format")?, encrypt.text("key-secret")?);
    o.done("qcow2", true)?;
    let file = b.bytes.clone();
    let write = want.access.write;
    let how = Open { write, check: want.check, cache: CACHE, unmap: want.access.unmap };
    let below_data = |mut options: Flat, header: &Header| -> Result<Arc<dyn Bytes>> {
        if !options.has("filename") && !options.has("driver") {
            let name = header.data_file.as_deref().ok_or(Error::invalid("'data-file' is required for this image"))?;
            options.set(TYPED, name);
        }
        let d = below(options, want.access, &want.names, depth + 1)?;
        lock(&d.file, Access { still: false, resize: true, ..want.access }, false)?;
        Ok(d.bytes)
    };
    let mut image = Image::open(b.bytes, how, &|header| {
        // In an image that is not encrypted, nobody looks at them.
        if let Some((key, _)) = encrypt.iter().next().filter(|_| header.crypt_method != CRYPT_NONE) {
            return Err(Error::invalid(format!("Parameter '{key}' is unexpected")));
        }
        let mut parts = Parts { crypt: crypt(&*file, header, encryption.as_deref(), secret.as_deref(), want.data, &want.stop)?, ..Parts::default() };
        match (&data, header.has_data_file()) {
            (Some(Child::Named(name)), false) => {
                want.names.get(name, false)?;
                return Err(Error::invalid("'data-file' can only be set for images with an external data file"));
            }
            (Some(Child::Options(d)), false) => {
                below(d.clone(), want.access, &want.names, depth + 1)?;
                return Err(Error::invalid("'data-file' can only be set for images with an external data file"));
            }
            (_, true) if !want.data => parts.data = Some(Arc::new(NotOpened)),
            (Some(Child::Named(name)), true) => parts.data = Some(want.names.below(name, write)?.bytes),
            (Some(Child::Options(d)), true) => parts.data = Some(below_data(d.clone(), header)?),
            (_, true) => parts.data = Some(below_data(Flat::new(), header)?),
            (_, false) => {}
        }
        if !want.backing {
            return Ok(parts);
        }
        parts.backing = match (&backing, &header.backing_file) {
            (Some(Child::Nothing), _) | (None, None) => None,
            (Some(Child::Named(name)), _) => Some(want.names.get(name, false).map_err(|e| e.before("Could not open backing file: "))?),
            (Some(Child::Options(options)), name) => Some(open_backing(&b.path, name.as_deref(), options.clone(), header, want, depth)?),
            (None, name) => Some(open_backing(&b.path, name.as_deref(), Flat::new(), header, want, depth)?),
        };
        Ok(parts)
    })?;
    image.used_as(want.access, settings)?;
    if let Some(secret) = secret {
        image.asked.set("encrypt.key-secret", secret.into());
    }
    let header = image.header();
    if want.backing && backing == Some(Child::Nothing) && header.backing_file.is_some() {
        image.asked.set("backing", Value::Null);
    } else if let (Some(Child::Options(_)), Some(behind)) = (&backing, image.backing()) {
        // The same as in the header needs no saying.
        let again = behind.again();
        if header.backing_file.as_deref().and_then(|name| full_backing_name(&b.path, name).ok()).as_deref() != Some(&*again.name) {
            image.asked.set("backing", again.options.into());
        }
    }
    Ok(Arc::new(image))
}

fn open_backing(of: &str, name: Option<&str>, mut options: Flat, header: &Header, want: &Want, depth: u32) -> Result<Arc<dyn Node>> {
    // Options that name a file are of another disk, and the name of the header is not looked at.
    let other = options.has("file") || options.has("file.filename");
    let full = match name {
        Some(name) if !other => Some(full_backing_name(of, name)?),
        _ => None,
    };
    if !options.has("driver")
        && let Some(f) = &header.backing_format
    {
        options.set("driver", f.as_str());
    }
    let want = Want { format: None, access: Access { write: false, resize: false, ..want.access }, check: false, ..want.clone() };
    let opened = match &full {
        Some(full) => layer(full, options, &want, depth + 1),
        None => built(options, &want, depth + 1),
    };
    opened.map_err(|e| {
        let plain = e.to_string() == strerror(e.code);
        let e = if plain { e.at(format!("Could not open '{}'", full.as_deref().unwrap_or_default())) } else { e };
        let mut e = e.before("Could not open backing file: ");
        e.code = EINVAL;
        e
    })
}

/// All the formats of QEMU, also those that are not written here yet.
pub(crate) const FORMATS: [&str; 28] =
    ["throttle", "preallocate", "copy-before-write", "snapshot-access", "compress", "host_cdrom", "nbd", "null-co", "null-aio", "raw", "qcow2", "file", "host_device", "blkdebug", "bochs", "cloop", "dmg", "luks", "parallels", "qcow", "qed", "vdi", "vhdx", "vmdk", "vpc", "vvfat", "quorum", "blkverify"];

/// Those of `FORMATS` that no disk is opened with yet.
const WAITING: [&str; 11] = ["bochs", "cloop", "dmg", "parallels", "qcow", "qed", "vdi", "vhdx", "vmdk", "vpc", "vvfat"];

/// Those that a disk is opened with, in the order in which they are shown.
pub(crate) fn opened() -> Vec<&'static str> {
    let mut all: Vec<_> = FORMATS.into_iter().filter(|f| !WAITING.contains(f)).collect();
    all.sort_unstable();
    all
}

#[test]
fn what_is_shown_is_what_opens() {
    let file = std::env::temp_dir().join(format!("oxhive-formats-{}", std::process::id()));
    std::fs::write(&file, [1; 4096]).unwrap();
    for f in FORMATS {
        let e = open(file.to_str().unwrap(), &Want { format: Some(f.into()), data: true, ..Want::default() }).err().map_or(String::new(), |e| e.to_string());
        let waits = e.contains("is not supported yet") || (f == "bochs" && !e.is_empty());
        assert_eq!(waits, !opened().contains(&f), "{f}: {e}");
    }
    std::fs::remove_file(&file).unwrap();
}

/// The format of an image from its first bytes: `raw` if no other is known in them.
pub fn probe(first: &[u8], name: &str) -> &'static str {
    let first = &first[..first.len().min(FIRST)];
    let word = |at: usize| first.get(at..at + 4).map(|b| u32::from_be_bytes(b.try_into().expect("four bytes")));
    let begins = |text: &[u8]| first.starts_with(text);
    // Text that ends with a zero, as in a header of C.
    let text = |at: usize, t: &[u8]| first.get(at..).is_some_and(|b| b.starts_with(t) && b.get(t.len()) == Some(&0));
    if begins(b"QFI\xfb") {
        match word(4) {
            Some(1) => return "qcow",
            Some(2..) => return "qcow2",
            _ => {}
        }
    }
    if begins(b"KDMV") || begins(b"COWD") || is_vmdk_text(first) {
        return "vmdk";
    }
    if begins(b"conectix") {
        return "vpc";
    }
    if begins(b"QED\0") {
        return "qed";
    }
    if begins(b"vhdxfile") {
        return "vhdx";
    }
    if word(64) == Some(0x7f10_dabe) {
        return "vdi";
    }
    if begins(b"LUKS\xba\xbe") && first.get(6..8) == Some(&[0, 1]) {
        return "luks";
    }
    if (begins(b"WithoutFreeSpace") || begins(b"WithouFreSpacExt")) && first.get(16..20) == Some(&[2, 0, 0, 0]) {
        return "parallels";
    }
    if text(0, b"Bochs Virtual HD Image") && text(32, b"Redolog") && text(48, b"Growing") && matches!(first.get(64..68), Some([0, 0, 1 | 2, 0])) {
        return "bochs";
    }
    if begins(b"#!/bin/sh\n#V2.0 Format\nmodprobe cloop file=$0 && mount -r -t iso9660 /dev/cloop $1\n") {
        return "cloop";
    }
    if name.len() > 4 && name.ends_with(".dmg") {
        return "dmg";
    }
    "raw"
}

/// A descriptor in text: comments and empty lines, and then its version.
fn is_vmdk_text(mut b: &[u8]) -> bool {
    loop {
        match b.first() {
            Some(b'#') => match b.iter().position(|&c| c == b'\n') {
                Some(end) => b = &b[end + 1..],
                None => return false,
            },
            Some(b' ') => {
                b = &b[b.iter().take_while(|&&c| c == b' ').count()..];
                b = b.strip_prefix(b"\r").unwrap_or(b);
                match b.strip_prefix(b"\n") {
                    Some(rest) => b = rest,
                    None => return false,
                }
            }
            _ => break,
        }
    }
    b.strip_prefix(b"version=")
        .and_then(|b| b.strip_prefix(b"1").or(b.strip_prefix(b"2")).or(b.strip_prefix(b"3")))
        .is_some_and(|b| b.starts_with(b"\n") || b.starts_with(b"\r\n"))
}

/// The name of what is behind `of`, whose header calls it `backing`: from the directory of `of` if it is relative.
pub fn full_backing_name(of: &str, backing: &str) -> Result<String> {
    if has_protocol(backing) || backing.starts_with('/') {
        return Ok(backing.to_string());
    }
    if of.is_empty() || of.starts_with("json:") {
        return Err(Error::invalid(format!("Cannot use relative backing file names for '{of}'")));
    }
    if of.starts_with(VERIFY) {
        return Err(Error::invalid("Cannot generate a base directory for blkverify nodes"));
    }
    let after_protocol = if has_protocol(of) { of.find(':').map_or(0, |at| at + 1) } else { 0 };
    let directory = of.rfind('/').map_or(0, |at| at + 1).max(after_protocol);
    Ok(format!("{}{backing}", &of[..directory]))
}

/// The same for an image that is open in `file`. What several disks hold together is in no directory.
pub fn full_backing_name_in(file: &dyn Bytes, backing: &str) -> Result<String> {
    let relative = !has_protocol(backing) && !backing.starts_with('/');
    let mut node = file.node();
    while let Some(n) = node.filter(|_| relative) {
        if !n.several().is_empty() {
            return Err(Error::invalid(format!("Cannot generate a base directory for {} nodes", n.format())));
        }
        node = n.below().map_or_else(|| n.file().node(), |(_, below)| Some(below));
    }
    full_backing_name(file.name(), backing)
}

/// The file with the data of an image of which only the tables are wanted: an image that nobody trusts could name any file.
struct NotOpened;

impl Bytes for NotOpened {
    fn len(&self) -> Result<u64> {
        Err(Error::code(EIO))
    }
    fn read(&self, _at: u64, _into: &mut [u8]) -> Result<()> {
        Err(Error::code(EIO))
    }
    fn write(&self, _at: u64, _from: &[u8]) -> Result<()> {
        Err(Error::code(EIO))
    }
    fn zero(&self, _at: u64, _len: u64, _how: Zeros) -> Result<()> {
        Err(Error::code(EIO))
    }
    fn discard(&self, _at: u64, _len: u64) -> Result<()> {
        Ok(())
    }
    fn set_len(&self, _len: u64) -> Result<()> {
        Err(Error::code(EIO))
    }
    fn reserve(&self, _from: u64, _len: u64, _written: bool) -> Result<()> {
        Err(Error::code(EIO))
    }
    /// Nothing was written in it.
    fn sync(&self) -> Result<()> {
        Ok(())
    }
    fn stretch(&self, _at: u64, len: u64) -> Result<(Stretch, u64)> {
        Ok((Stretch::Data, len))
    }
    fn stored(&self) -> Option<u64> {
        None
    }
    fn name(&self) -> &str {
        ""
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With files, because of the locks: a qcow2 image with its room made ahead, which goes when it is only read, and when it is closed.
    #[test]
    fn a_file_that_is_made_ahead_of_its_image() {
        let path = std::env::temp_dir().join(format!("oxhive-ahead-{}", std::process::id()));
        let name = path.to_str().unwrap().to_string();
        let file: Arc<dyn Bytes> = {
            FileBytes::create(&name, 0, crate::node::Preallocation::Off).unwrap();
            Arc::new(FileBytes::open(&name, Access { write: true, resize: true, ..Access::default() }).unwrap())
        };
        crate::qcow2::create(file, None, &crate::qcow2::Options { size: 10 << 20, ..Default::default() }).unwrap();
        let want = Want { access: Access { write: true, ..Access::default() }, backing: true, data: true, ..Want::default() };
        let above = format!(r#"json:{{"driver": "qcow2", "file": {{"driver": "preallocate", "file": {{"driver": "file", "filename": "{name}"}}}}}}"#);
        let long = || std::fs::metadata(&path).unwrap().len();
        let n = open(&above, &want).unwrap();
        n.write(0, &[7; 1 << 20]).unwrap();
        n.flush().unwrap();
        assert!(long() > 100 << 20);
        assert!(open(&name, &want).is_err(), "it is of this one alone");
        assert!(n.file().ahead().is_some());
        n.reopen(Access::default()).unwrap();
        assert!(long() < 10 << 20);
        n.reopen(want.access).unwrap();
        n.write(1 << 20, &[8; 1 << 20]).unwrap();
        assert!(long() > 100 << 20);
        n.close().unwrap();
        drop(n);
        assert!(long() < 10 << 20);
        let n = open(&name, &want).unwrap();
        let mut b = vec![0; 3 << 20];
        n.read(0, &mut b).unwrap();
        assert!(b[..1 << 20] == [7; 1 << 20] && b[1 << 20..2 << 20] == [8; 1 << 20] && b[2 << 20..] == [0; 1 << 20]);
        drop(n);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn names_from_the_directory_of_the_image() {
        for (of, backing, full) in [
            ("a/b.qcow2", "base", "a/base"),
            ("b.qcow2", "base", "base"),
            ("/x/b", "/y/base", "/y/base"),
            ("file:b", "base", "file:base"),
            ("file:/x/b", "base", "file:/x/base"),
            ("a/b", "nbd:x", "nbd:x"),
        ] {
            assert_eq!(full_backing_name(of, backing).unwrap(), full);
        }
        assert!(full_backing_name("json:{}", "base").is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn who_asks_for_no_locks_has_none() {
        let path = std::env::temp_dir().join(format!("oxhive-unguarded-{}", std::process::id()));
        std::fs::write(&path, [0; 512]).unwrap();
        let name = path.to_str().unwrap();
        // Who lets nobody else write.
        let want = Want { access: Access { write: true, still: true, ..Access::default() }, backing: true, data: true, ..Want::default() };
        let named = |locking: &str| open(&format!(r#"json:{{"driver": "raw", "file": {{"driver": "file", "filename": "{name}", "locking": "{locking}"}}}}"#), &want);
        let first = named("on").unwrap();
        assert!(named("auto").is_err_and(|e| e.message().contains("lock")));
        // Alone, also against who only reads and does not mind that others write, and back.
        let reads = Want { backing: true, data: true, ..Want::default() };
        first.file().alone(true).unwrap();
        first.file().alone(true).unwrap();
        assert!(open(name, &reads).is_err_and(|e| e.message().contains("consistent read")));
        first.file().alone(false).unwrap();
        let reader = open(name, &reads).unwrap();
        assert!(first.file().alone(true).is_err_and(|e| e.message().contains(r#"shared "consistent read""#)));
        // Nothing was kept of what was asked for.
        drop((open(name, &reads).unwrap(), reader));
        first.file().alone(true).unwrap();
        first.file().alone(false).unwrap();
        // In the way of nobody either.
        let second = named("off").unwrap();
        drop(first);
        let third = named("on").unwrap();
        assert!(named("yes").is_err_and(|e| e.message().contains("invalid parameter value: yes")));
        drop((second, third));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_disk_with_limits_by_its_options() {
        use crate::crypto::secret;
        use crate::options::objects::{Asked, read};
        let path = std::env::temp_dir().join(format!("oxhive-limited-{}", std::process::id()));
        std::fs::write(&path, [3; 8192]).unwrap();
        let (file, id) = (path.to_str().unwrap(), "open-limited");
        let asked = |group: &str| {
            let mut o = Flat::new();
            for (k, v) in [("driver", "throttle"), ("throttle-group", group), ("file.driver", "raw"), ("file.file.driver", "file"), ("file.file.filename", file)] {
                if !v.is_empty() {
                    o.set(k, v);
                }
            }
            from_options(o, &Want { access: Access { write: true, ..Access::default() }, backing: true, data: true, ..Want::default() })
        };
        let said = |r: Result<Arc<dyn Node>>| r.err().unwrap().to_string();
        assert_eq!(said(asked("")), "Please specify a throttle group");
        assert_eq!(said(asked(id)), format!("Throttle group '{id}' does not exist"));
        // The first one goes at once, and each of the others waits for what it is over the limit.
        let Asked::Make(w) = read(&format!("throttle-group,id={id},limits.bps-total=8192")).unwrap() else { panic!() };
        secret::add(&w).unwrap();
        assert!(secret::add(&w).is_err());
        let n = asked(id).unwrap();
        let begun = std::time::Instant::now();
        let mut b = [0; 4096];
        for _ in 0..3 {
            n.read(0, &mut b).unwrap();
        }
        assert!(b == [3; 4096] && begun.elapsed().as_millis() > 500, "{:?}", begun.elapsed());
        let name = n.again().name;
        assert!(name.starts_with("json:") && name.contains(r#""driver": "throttle""#) && name.contains(&format!(r#""throttle-group": "{id}""#)), "{name}");
        assert!(!secret::remove(id), "a disk is in it");
        n.close().unwrap();
        drop(n);
        assert!(secret::remove(id) && !secret::remove(id));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn the_file_that_could_not_be_flushed_is_named() {
        let dir = std::env::temp_dir().join(format!("oxhive-flush-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (image, data) = (dir.join("i"), dir.join("d"));
        let (image, data) = (image.to_str().unwrap(), data.to_str().unwrap());
        let args: Vec<std::ffi::OsString> = ["img", "create", "-f", "qcow2", "-o", &format!("data_file={data}"), image, "1M"].map(Into::into).into();
        assert_eq!(crate::img::main(&args, &mut Vec::new(), &mut Vec::new()), 0);
        let want = Want { access: Access { write: true, ..Access::default() }, backing: true, data: true, ..Want::default() };
        let faults = format!(r#"{{"driver": "blkdebug", "inject-error": [{{"event": "none", "iotype": "flush"}}], "image": {{"driver": "file", "filename": "{data}"}}}}"#);
        let node = open(&format!(r#"json:{{"driver": "qcow2", "file": {{"driver": "file", "filename": "{image}"}}, "data-file": {faults}}}"#), &want).unwrap();
        node.write(0, &[1; 512]).unwrap();
        let e = node.close().unwrap_err();
        assert_eq!(not_closed(&*node, &e, false), ["Failed flush for '#block001' during close: Input/output error"]);
        drop(node);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn formats_from_their_first_bytes() {
        assert_eq!(probe(b"QFI\xfb\0\0\0\x03", "x"), "qcow2");
        assert_eq!(probe(b"QFI\xfb\0\0\0\x01", "x"), "qcow");
        assert_eq!(probe(b"# Disk\n  \nversion=1\n", "x"), "vmdk");
        assert_eq!(probe(b"# Disk\nversion=4\n", "x"), "raw");
        assert_eq!(probe(&[], "x"), "raw");
    }

    /// Rule 24 of `docs/engine-specs/must-not.md`: whoever opens says the format, and what a guest writes at the beginning of its disk changes nothing.
    #[test]
    fn a_raw_disk_is_raw_whatever_it_begins_with() {
        let path = std::env::temp_dir().join(format!("oxhive-raw-{}", std::process::id()));
        let name = path.to_str().unwrap();
        let raw = Want { format: Some("raw".into()), access: Access { write: true, ..Access::default() }, backing: true, data: true, ..Want::default() };
        let mut vdi = [0; 68];
        vdi[64..].copy_from_slice(&0x7f10_dabeu32.to_be_bytes());
        let mut parallels = *b"WithoutFreeSpace\x02\0\0\0";
        parallels[16] = 2;
        let all: [(&str, &[u8]); 10] = [
            ("qcow", b"QFI\xfb\0\0\0\x01"),
            ("qcow2", b"QFI\xfb\0\0\0\x03"),
            ("vmdk", b"KDMV\x01\0\0\0"),
            ("vmdk", b"# Disk\nversion=1\n"),
            ("vpc", b"conectix"),
            ("qed", b"QED\0"),
            ("vhdx", b"vhdxfile"),
            ("vdi", &vdi),
            ("luks", b"LUKS\xba\xbe\0\x01"),
            ("parallels", &parallels),
        ];
        for (format, begins) in all {
            assert_eq!(probe(begins, name), format);
            // Written by the guest while it is open, and there when it is opened again.
            std::fs::write(&path, [7; 8192]).unwrap();
            open(name, &raw).unwrap().write(0, begins).unwrap();
            let disk = open(name, &raw).unwrap();
            assert_eq!((disk.format(), disk.len()), ("raw", 8192), "{format}");
            let mut b = [0; 128];
            disk.read(0, &mut b).unwrap();
            assert!(b.starts_with(begins) && b[begins.len()..].iter().all(|&b| b == 7), "{format}");
        }
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn nothing_is_guessed_for_a_machine() {
        let dir = std::env::temp_dir().join(format!("oxhive-said-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = |n: &str| dir.join(n).to_str().unwrap().to_string();
        std::fs::write(path("base"), [7; 65536]).unwrap();
        for (name, format) in [("sure", Some("raw".to_string())), ("unsure", None)] {
            std::fs::write(path(name), []).unwrap();
            let file = FileBytes::open(&path(name), Access { write: true, resize: true, ..Access::default() });
            let o = crate::qcow2::create::Options { size: 65536, backing_file: Some("base".into()), backing_format: format, ..Default::default() };
            crate::qcow2::create::create(Arc::new(file.unwrap()), None, &o).unwrap();
        }
        let want = |format: Option<&str>, said, write| Want { format: format.map(String::from), access: Access { said, write, ..Access::default() }, backing: true, data: true, ..Want::default() };
        // As it is written, and only read.
        for (name, format, good) in [
            ("base", Some("raw"), [true, true]),
            ("base", None, [false, true]),
            ("sure", Some("qcow2"), [true, true]),
            ("sure", Some("raw"), [true, true]),
            ("sure", None, [false, false]),
            ("unsure", Some("qcow2"), [false, false]),
        ] {
            for (write, good) in [true, false].into_iter().zip(good) {
                assert!(open(&path(name), &want(format, false, write)).is_ok(), "{name}");
                let sure = open(&path(name), &want(format, true, write));
                assert_eq!(sure.as_ref().map(|_| ()).map_err(|e| e.to_string().contains("has to be said")), if good { Ok(()) } else { Err(true) }, "{name} as {format:?}, {write}");
            }
        }
        for null in ["null-co://", "null-aio://"] {
            assert!(open(null, &want(None, true, true)).is_ok(), "{null}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
