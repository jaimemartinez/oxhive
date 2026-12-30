// From: block.c, block/blkdebug.c, block/raw-format.c, block/bochs.c, block/cloop.c, block/dmg.c, block/qcow.c, block/vmdk.c, block/vpc.c
// The whole notices are in NOTICES.md.
//! Puts a disk together from its name: the file, its format and what is behind it.

use crate::above::{Compress, Detect};
use crate::bytes::{Bytes, Stretch, Zeros};
use crate::crypto::{Crypt, Luks};
use crate::debug::Debug;
use crate::error::code::*;
use crate::error::{strerror, warn};
use crate::faulty::{Faulty, Inside};
use crate::file::{Access, Cache, Driver, FileBytes, has_protocol, needs, place};
use crate::node::Node;
use crate::null::Null;
use crate::options::flat::json_name;
use crate::options::{Child, Flat, Object, Value, json};
use crate::qcow2::Image;
use crate::qcow2::format::{CRYPT_AES, CRYPT_NONE, Header};
use crate::qcow2::image::{Open, Parts};
use crate::qcow2::settings::{CACHE, Settings};
use crate::raw::Raw;
use crate::{Error, Result};
use std::collections::HashMap;
use std::sync::Arc;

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
        Ok(Below { bytes: Arc::new(Inside(node)), file: None, path })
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
    built(options, want, 0)
}

/// `name`, with more options for what is there.
fn layer(name: &str, mut more: Flat, want: &Want, depth: u32) -> Result<Arc<dyn Node>> {
    if let Some(mut options) = Flat::of_name(name)? {
        if want.format.is_some() {
            // What was asked for goes before what the name says.
            options.name("driver");
        }
        options.over(more);
        return built(options, want, depth);
    }
    more.set("file.filename", name);
    built(more, want, depth)
}

/// A file that is open, and what is between it and the format.
struct Below {
    bytes: Arc<dyn Bytes>,
    /// To say that it is in use.
    file: Option<Arc<FileBytes>>,
    path: String,
}

/// The options that every disk has. They change how what is below is opened.
fn common(o: &mut Flat, access: &mut Access) -> Result<()> {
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
    let mut name = o.text("filename")?;
    let mut driver = o.name("driver");
    if let Some(rest) = name.as_deref().and_then(|n| n.strip_prefix("blkdebug:")).filter(|_| driver.as_deref().is_none_or(|d| d == "blkdebug")) {
        let (config, image) = rest.split_once(':').ok_or(Error::invalid("blkdebug requires both config file and image path"))?;
        if !config.is_empty() {
            o.set("config", config);
        }
        driver = Some("blkdebug".into());
        name = Some(image.to_string());
    }
    if let Some(null @ ("null-co" | "null-aio")) = name.as_deref().and_then(|n| n.strip_suffix("://"))
        && driver.as_deref().is_none_or(|d| d == null)
    {
        driver = Some(null.into());
    }
    let done = |o: &Flat, driver: &str| o.done(driver, false);
    if driver.is_none() && name.as_deref().is_some_and(crate::nbd::is_name) {
        driver = Some("nbd".into());
    }
    match driver.as_deref() {
        Some("nbd") => {
            let remote = crate::nbd::Remote::from_options(name.as_deref(), &mut o, access)?;
            done(&o, "nbd")?;
            let path = remote.name().to_string();
            Ok(Below { bytes: Arc::new(remote), file: None, path })
        }
        None | Some("file" | "host_device" | "host_cdrom") => {
            for key in ["aio", "locking", "pr-manager", "aio-max-batch"] {
                o.text(key)?;
            }
            for key in ["drop-cache", "x-check-cache-dropped"] {
                o.switch(key)?;
            }
            let given = driver.as_deref().and_then(Driver::parse);
            let name = name.ok_or_else(|| Error::invalid(format!("The '{}' block driver requires a file name", given.unwrap_or(Driver::File).text())))?;
            // With its driver said, the name is a path, whatever it looks like.
            let (path, kind) = match given {
                Some(kind) => (name, kind),
                None => place(&name)?,
            };
            done(&o, kind.text())?;
            let file = Arc::new(FileBytes::open_unlocked(&path, kind, Access { resize: access.write, ..access })?);
            Ok(Below { bytes: file.clone(), file: Some(file), path })
        }
        Some("null-co" | "null-aio") => {
            let null = Null::new(&mut o)?;
            done(&o, driver.as_deref().unwrap_or_default())?;
            Ok(Below { bytes: Arc::new(null), file: None, path: name.unwrap_or_default() })
        }
        Some("blkdebug") => {
            let inner = match (name, o.child("image")?) {
                (None, Some(Child::Options(image))) => below(image, access, names, depth + 1)?,
                (None, Some(Child::Named(name))) => names.below(&name, access.write)?,
                (Some(name), _) => {
                    let mut image = Flat::new();
                    image.set("filename", name);
                    below(image, access, names, depth + 1)?
                }
                (None, _) => return Err(Error::invalid("A block device must be specified for \"image\"")),
            };
            if o.switch(WHOLE)? == Some(true) {
                // Whoever asks for whole blocks has the rest of each read before it is written, as when it is the disk itself.
                let node = Faulty::new(Arc::new(Raw::new(inner.bytes, access.write)?), &mut o)?;
                done(&o, "blkdebug")?;
                return Ok(Below { bytes: Arc::new(Inside(Arc::new(node))), file: inner.file, path: inner.path });
            }
            let debug = Debug::new(inner.bytes, &mut o)?.flushed(access.cache != Cache::Unsafe);
            done(&o, "blkdebug")?;
            Ok(Below { bytes: Arc::new(debug), ..inner })
        }
        // A format inside of another.
        Some(other) if FORMATS.contains(&other) => {
            if let Some(name) = name {
                o.set("file.filename", name);
            }
            let node = built(o, &Want { format: Some(other.to_string()), access, backing: true, data: true, names: names.clone(), ..Want::default() }, depth + 1)?;
            let path = node.file().name().to_string();
            Ok(Below { bytes: Arc::new(Inside(node)), file: None, path })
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

/// `compress` as the disk itself.
fn compress(mut o: Flat, want: &Want, depth: u32) -> Result<Arc<dyn Node>> {
    let mut access = want.access;
    common(&mut o, &mut access)?;
    let Some(Child::Options(file)) = o.child("file")? else {
        return Err(Error::invalid("A block device must be specified for \"file\""));
    };
    o.done("compress", false)?;
    let node = built(file, &Want { access, format: None, ..want.clone() }, depth + 1)?;
    Ok(Arc::new(Compress::new(node)?))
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
    // The file is the disk: its options are here, or in `file` if only a name was given.
    if given.as_deref() == Some("blkdebug") {
        return faulty(o, want, depth);
    }
    if given.as_deref() == Some("compress") {
        return compress(o, want, depth);
    }
    if let Some(f @ ("file" | "host_device" | "host_cdrom" | "nbd" | "null-co" | "null-aio")) = given.as_deref() {
        if let Some(Child::Options(file)) = o.child("file")? {
            o.over(file);
        }
        o.set("driver", f);
        let b = below(o, want.access, &want.names, depth)?;
        lock(&b.file, want.access, false)?;
        let kind = match f {
            "null-aio" => "null-aio",
            _ if f.starts_with("null") => "null-co",
            _ => Driver::parse(f).map_or("file", Driver::text),
        };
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
        None if b.bytes.len()? == 0 => "raw",
        None => {
            let mut first = [0; FIRST];
            b.bytes.read(0, &mut first).map_err(|e| e.at("Could not read image for determining its format"))?;
            probe(&first, &b.path)
        }
    };
    let want = Want { access, format: None, ..want.clone() };
    match format {
        "raw" => {
            let said: Object = o.iter().filter(|(k, _)| ["offset", "size"].contains(k)).map(|(k, v)| (k, v.clone())).collect();
            let part = (o.size("offset")?, o.size("size")?);
            let guessed = given.is_none() && write;
            if guessed {
                warn(format!(
                    "WARNING: Image format was not specified for '{}' and probing guessed raw.\n         \
                     Automatically detecting the format is dangerous for raw images, write operations on block 0 will be restricted.\n         \
                     Specify the 'raw' format explicitly to remove the restrictions.",
                    b.path
                ));
            }
            o.done("raw", true)?;
            lock(&b.file, access, false)?;
            let name = raw_name(&*b.bytes, said);
            let mut raw = Raw::new(b.bytes, write)?.named(name);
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
            Ok(Arc::new(Luks::open(b.bytes, apart, secret.as_deref(), want.data, write)?))
        }
        other => Err(unknown(other)),
    }
}

/// The key of an image, as its header and the options say.
fn crypt(file: &dyn Bytes, header: &Header, format: Option<&str>, secret: Option<&str>, data: bool) -> Result<Option<Arc<Crypt>>> {
    let kind = match header.crypt_method {
        CRYPT_NONE => None,
        CRYPT_AES => Some("aes"),
        _ => Some("luks"),
    };
    match (kind, format) {
        (None, Some(asked)) => return Err(Error::invalid(format!("No encryption in image header, but options specified format '{asked}'"))),
        // Whoever gives a password thinks that nobody else can read it.
        (None, None) if secret.is_some() => return Err(Error::invalid("No encryption in image header, but options specified a secret")),
        (Some(is), Some(asked)) if is != asked => {
            return Err(Error::invalid(format!("Header reported '{is}' encryption format but options specify '{asked}'")));
        }
        _ => {}
    }
    Ok(match (kind, header.crypto) {
        (Some("luks"), Some((at, len))) if data => Some(Arc::new(Crypt::luks(file, at, len, secret)?)),
        (Some("aes"), _) if data => Some(Arc::new(Crypt::old(secret)?)),
        _ => None,
    })
}

/// `blkdebug` as the disk itself: what is below it is a disk too, with its own format.
fn faulty(mut o: Flat, want: &Want, depth: u32) -> Result<Arc<dyn Node>> {
    let mut name = None;
    for key in ["filename", "file.filename", "x-image"] {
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
    let want = Want { access, format: None, ..want.clone() };
    let node = match (name, o.child("image")?) {
        (None, Some(Child::Options(mut image))) => {
            if !image.has("driver") {
                image.rename("filename", "file.filename")?;
            }
            built(image, &want, depth + 1)?
        }
        (None, Some(Child::Named(name))) => want.names.get(&name, access.write)?,
        (Some(name), _) => layer(&name, Flat::new(), &want, depth + 1)?,
        (None, _) => return Err(Error::invalid("A block device must be specified for \"image\"")),
    };
    let node = Faulty::new(node, &mut o)?;
    o.done("blkdebug", false)?;
    Ok(Arc::new(node))
}

/// What opens a file again: its driver, and the rest of its options.
pub(crate) fn options_of(file: &dyn Bytes) -> Object {
    let name = file.name();
    if name == "null-co://" {
        return Object::new().with("driver", "null-co");
    }
    match name.strip_prefix("json:").map(|text| json::parse(text.as_bytes())) {
        Some(Ok(Value::Object(o))) => o,
        _ => {
            let driver = if file.protocol() == "file" { Driver::of(name).text() } else { file.protocol() };
            Object::new().with("driver", driver).with("filename", name)
        }
    }
}

/// The name of a raw disk with these options. `None`: that of its file is enough.
fn raw_name(file: &dyn Bytes, mut said: Object) -> Option<String> {
    if said.is_empty() && !file.name().starts_with("json:") {
        return None;
    }
    said.set("driver", "raw".into());
    said.set("file", options_of(file).into());
    Some(json_name(&said))
}

/// `tables`: they cannot change under whoever reads them.
fn lock(file: &Option<Arc<FileBytes>>, access: Access, tables: bool) -> Result<()> {
    let Some(file) = file else { return Ok(()) };
    let (does, lets) = needs(access, tables);
    file.lock(does, lets)
}

fn qcow2(b: Below, mut o: Flat, want: &Want, depth: u32) -> Result<Arc<dyn Node>> {
    let settings = Settings::take(&mut o)?;
    if !want.backing {
        // Nobody would look at it. Without a file behind there is nothing to look at either.
        let mut left: Object = o.iter().filter(|(k, _)| *k == "backing" || k.starts_with("backing.")).map(|(k, v)| (k, v.clone())).collect();
        if left.get("backing").is_some_and(|v| *v == Value::Null || v.text() == Some("")) {
            left.take("backing");
        }
        let left: Flat = Flat::of_tree(&left)?;
        left.done("qcow2", true)?;
    }
    let mut backing = o.child("backing")?;
    if backing == Some(Child::Named(String::new())) {
        let program = std::env::args().next().unwrap_or_default();
        let program = program.rsplit('/').next().unwrap_or_default();
        warn(format!("{program}: warning: Use of \"backing\": \"\" is deprecated; use \"backing\": null instead"));
        backing = Some(Child::Nothing);
    }
    let data = o.child("data-file")?;
    let mut encrypt = o.group("encrypt");
    let given = encrypt.clone();
    let (encryption, secret) = (encrypt.text("format")?, encrypt.text("key-secret")?);
    if let Some((key, _)) = encrypt.iter().next() {
        return Err(Error::invalid(format!("Parameter '{key}' is unexpected")));
    }
    o.done("qcow2", true)?;
    let file = b.bytes.clone();
    let write = want.access.write;
    let how = Open { write, check: want.check, cache: CACHE, unmap: want.access.unmap };
    let below_data = |mut options: Flat, header: &Header| -> Result<Arc<dyn Bytes>> {
        if !options.has("filename") && !options.has("driver") {
            let name = header.data_file.as_deref().ok_or(Error::invalid("'data-file' is required for this image"))?;
            options.set("filename", name);
        }
        let d = below(options, want.access, &want.names, depth + 1)?;
        lock(&d.file, Access { still: false, resize: true, ..want.access }, false)?;
        Ok(d.bytes)
    };
    let mut image = Image::open(b.bytes, how, &|header| {
        let mut parts = Parts { crypt: crypt(&*file, header, encryption.as_deref(), secret.as_deref(), want.data)?, ..Parts::default() };
        match (&data, header.has_data_file()) {
            (Some(Child::Options(_) | Child::Named(_)), false) => return Err(Error::invalid("'data-file' can only be set for images with an external data file")),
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
            (Some(Child::Named(name)), _) => Some(want.names.get(name, false)?),
            (Some(Child::Options(options)), name) => Some(open_backing(&b.path, name.as_deref(), options.clone(), header, want, depth)?),
            (None, name) => Some(open_backing(&b.path, name.as_deref(), Flat::new(), header, want, depth)?),
        };
        Ok(parts)
    })?;
    image.used_as(want.access, settings)?;
    for (key, value) in given.iter() {
        image.asked.set(&format!("encrypt.{key}"), value.clone());
    }
    Ok(Arc::new(image))
}

fn open_backing(of: &str, name: Option<&str>, mut options: Flat, header: &Header, want: &Want, depth: u32) -> Result<Arc<dyn Node>> {
    // Options that name a file are of another disk, and the name of the header is not looked at.
    let other = ["file", "file.filename", "file.driver", "filename"].iter().any(|k| options.has(k));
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
pub(crate) const FORMATS: [&str; 22] =
    ["compress", "host_cdrom", "nbd", "null-co", "null-aio", "raw", "qcow2", "file", "host_device", "blkdebug", "bochs", "cloop", "dmg", "luks", "parallels", "qcow", "qed", "vdi", "vhdx", "vmdk", "vpc", "vvfat"];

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
    let after_protocol = if has_protocol(of) { of.find(':').map_or(0, |at| at + 1) } else { 0 };
    let directory = of.rfind('/').map_or(0, |at| at + 1).max(after_protocol);
    Ok(format!("{}{backing}", &of[..directory]))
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

    #[test]
    fn formats_from_their_first_bytes() {
        assert_eq!(probe(b"QFI\xfb\0\0\0\x03", "x"), "qcow2");
        assert_eq!(probe(b"QFI\xfb\0\0\0\x01", "x"), "qcow");
        assert_eq!(probe(b"# Disk\n  \nversion=1\n", "x"), "vmdk");
        assert_eq!(probe(b"# Disk\nversion=4\n", "x"), "raw");
        assert_eq!(probe(&[], "x"), "raw");
    }
}
