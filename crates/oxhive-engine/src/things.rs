// Spec: docs/engine-specs/objects.md
//! What is made by its name and is no device (`object-add`), and the names of all that there is.
//!
//! The memory of the machine may come from one of these, so that another program has it too (`vhost-user`). That of `memory-backend-memfd` nobody can make shorter or longer.
//! With a file that a person gives and `share=on` that cannot be prevented: **if somebody makes that file shorter while the machine runs, the program ends** the next time that something is looked for there. It cannot be a copy, because it would not be shared.
//! Without `share=on` it is one: what the file has is read when the machine is made.
use crate::boards::{BOARDS, MEMORY, Piece};
use crate::engine::{Asked, Engine};
use crate::line::Values;
use crate::{chars, ciphers, filters};
use oxhive_blocks::crypto::secret;
use oxhive_blocks::options::is_identifier;
use oxhive_blocks::options::objects::{Asked as Made, read as made};
use oxhive_engine_base::{Memory, Opt, Part};
use oxhive_engine_talk::json::{Json, Object, line, nothing, object, text, whole, yes};
use oxhive_engine_talk::keys;
use oxhive_engine_talk::objects::{self, Property};
use oxhive_engine_talk::qmp::{Fault, Order, orders};
use rustix::fs::{MemfdFlags, SealFlags, SeekFrom, fcntl_add_seals, memfd_create, seek};
use rustix::io::Errno;
use std::fs::File;
use std::os::unix::fs::FileExt;
use std::sync::Arc;

/// Memory with a name, for whoever asks for it.
pub struct Ram {
    size: u64,
    held: Held,
}
/// Where it is.
enum Held {
    /// Whoever takes it makes it.
    Nowhere,
    /// In a file, and whether what is written goes to it.
    File(String, bool),
    /// In one without a name if others may have it, and whether its size is for ever.
    Unnamed { file: Option<Arc<File>>, sealed: bool },
}

const RAM: &str = "memory-backend-ram";
const FILE: &str = "memory-backend-file";
const UNNAMED: &str = "memory-backend-memfd";
/// The random numbers of the kernel, by a name. The devices take theirs from there with no name, so nothing is in it.
const RANDOM: &str = "rng-builtin";
/// Secrets, and what TLS shows of itself: those that the disks look for by their name.
const KEPT: &[&str] = &["secret", "secret_keyring", "tls-creds-x509", "tls-creds-psk", "tls-creds-anon"];
/// Those that `object-add` makes.
pub const KINDS: &[&str] = &[RAM, FILE, UNNAMED, RANDOM, ciphers::KIND, KEPT[0], KEPT[1], KEPT[2], KEPT[3], KEPT[4]];
/// The same, and those of the nets.
pub fn makes(kind: &str) -> bool {
    KINDS.contains(&kind) || filters::KINDS.contains(&kind)
}

impl objects::Object for Ram {
    fn kind(&self) -> &str {
        match self.held {
            Held::Nowhere => RAM,
            Held::File(..) => FILE,
            Held::Unnamed { .. } => UNNAMED,
        }
    }
    fn properties(&self) -> Vec<Property> {
        let own: &[(&str, &str)] = match self.held {
            Held::Nowhere => &[],
            Held::File(..) => &[("mem-path", "string"), ("share", "bool")],
            Held::Unnamed { .. } => &[("share", "bool"), ("seal", "bool")],
        };
        [("size", "int")].iter().chain(own).map(|(name, kind)| Property::new(name, kind)).collect()
    }
    fn get(&self, name: &str) -> Result<Json, Fault> {
        Ok(match (name, &self.held) {
            ("mem-path", Held::File(path, _)) => path.as_str().into(),
            ("share", Held::File(_, share)) => (*share).into(),
            ("share", Held::Unnamed { file, .. }) => file.is_some().into(),
            ("seal", Held::Unnamed { sealed, .. }) => (*sealed).into(),
            _ => self.size.into(),
        })
    }
}

struct Random;
impl objects::Object for Random {
    fn kind(&self) -> &str {
        RANDOM
    }
    fn properties(&self) -> Vec<Property> {
        Vec::new()
    }
    fn get(&self, name: &str) -> Result<Json, Fault> {
        Err(format!("Property '{RANDOM}.{name}' not found").into())
    }
}

/// One that the disks have in their list, until this goes.
pub struct Kept {
    pub id: String,
    kind: String,
    /// What was asked for, without the secret.
    shown: Object,
}
impl Kept {
    pub fn make(a: &Object) -> Result<Kept, Fault> {
        let Made::Make(wanted) = made(&line(&Json::Object(a.clone()))).map_err(|e| e.to_string())? else { return Err("'help' is no object".into()) };
        secret::add(&wanted).map_err(|e| e.to_string())?;
        let shown = a.iter().filter(|(k, _)| !matches!(*k, "id" | "qom-type" | "data")).map(|(k, v)| (k, v.clone())).collect();
        Ok(Kept { id: wanted.id, kind: text(a, "qom-type").into(), shown })
    }
}
impl Drop for Kept {
    fn drop(&mut self) {
        secret::remove(&self.id);
    }
}
impl objects::Object for Kept {
    fn kind(&self) -> &str {
        &self.kind
    }
    fn properties(&self) -> Vec<Property> {
        self.shown.iter().map(|(k, v)| Property::new(k, if matches!(v, Json::Bool(_)) { "bool" } else { "string" })).collect()
    }
    fn get(&self, name: &str) -> Result<Json, Fault> {
        self.shown.get(name).cloned().ok_or_else(|| format!("Property '{}.{name}' not found", self.kind).into())
    }
}
/// Whether it has to be there before the disks.
pub fn is_kept(a: &Object) -> bool {
    KEPT.contains(&text(a, "qom-type"))
}

/// As `-object` has it: JSON, or the older grammar with the types of the members.
pub fn read(value: &str) -> Result<Object, Fault> {
    let kind = &orders::OBJECT_ADD[0].takes;
    if value.starts_with('{') {
        return keys::option(value, None, kind);
    }
    let mut all: Object = Values::of(value, Some("qom-type")).0.iter().map(|(k, v)| (k.as_str(), v.as_str().into())).collect();
    // The names of what is wrong are others in this grammar.
    kind.look(&mut all, true).map_err(|f| match f.text.strip_prefix("Parameter '").and_then(|t| t.strip_suffix("' is unexpected")) {
        Some(key) => format!("Invalid parameter '{key}'").into(),
        None => f,
    })?;
    Ok(all)
}

/// It is whole before it has a name, so nothing is left of one that fails.
pub fn add(e: &Engine, a: &Object) -> Result<(), Fault> {
    let id = text(a, "id");
    if !is_identifier(id) {
        return Err("Parameter 'id' expects an identifier".into());
    }
    if is_kept(a) {
        return e.tree.add("/objects", id, Arc::new(Kept::make(a)?)).map(|_| ());
    }
    let what: Arc<dyn objects::Object> = match text(a, "qom-type") {
        RANDOM => Arc::new(Random),
        kind @ (RAM | FILE | UNNAMED) => {
            let own = |k: &str| matches!((kind, k), (FILE, "mem-path") | (FILE | UNNAMED, "share") | (UNNAMED, "seal"));
            if let Some((other, _)) = a.iter().find(|(k, _)| !matches!(*k, "id" | "qom-type" | "size") && !own(k)) {
                return Err(format!("the property '{other}' of {kind} is not there yet").into());
            }
            let size = whole(a, "size").unwrap_or(0);
            // Only to know that there can be as much: whoever takes it makes it.
            Memory::new(vec![Part { start: 0, len: size, file: None, read_only: false }]).map_err(|e| e.to_string())?;
            let held = match kind {
                FILE => Held::File(lengthened(text(a, "mem-path"), size)?, yes(a, "share") == Some(true)),
                UNNAMED => {
                    let sealed = yes(a, "seal") != Some(false);
                    let file = (yes(a, "share") != Some(false)).then(|| unnamed(size, sealed)).transpose()?;
                    Held::Unnamed { file: file.map(Arc::new), sealed }
                }
                _ => Held::Nowhere,
            };
            let made = Arc::new(Ram { size, held });
            e.tree.add("/objects", id, made.clone())?;
            e.memories.lock().unwrap_or_else(|e| e.into_inner()).insert(id.into(), made);
            return Ok(());
        }
        ciphers::KIND => {
            let made = ciphers::Ciphers::make(a)?;
            e.tree.add("/objects", id, made.clone())?;
            e.ciphers.add(id, made);
            return Ok(());
        }
        kind if filters::KINDS.contains(&kind) => {
            if e.tree.at(&format!("/objects/{id}")).is_some() {
                return Err(format!("attempt to add duplicate property '{id}' to object (type 'container')").into());
            }
            filters::make(e, kind, a)?
        }
        other => return Err(format!("invalid object type: {other}").into()),
    };
    e.tree.add("/objects", id, what).map(|_| ())
}

/// A file that has that size at least: it is made if it is not there, and what it has stays.
fn lengthened(path: &str, size: u64) -> Result<String, Fault> {
    let bad = |e: std::io::Error| format!("can't open backing store {path} for guest RAM: {}", chars::plain(&e));
    if std::fs::metadata(path).is_ok_and(|m| m.is_dir()) {
        return Err(format!("{path}: a memory in a file without a name is not there yet").into());
    }
    let file = File::options().read(true).write(true).create(true).truncate(false).open(path).map_err(bad)?;
    if file.metadata().map_err(bad)?.len() < size {
        file.set_len(size).map_err(bad)?;
    }
    Ok(path.into())
}

/// A file without a name, of that size. If it is sealed nobody can make it shorter or longer, not even whoever gets it from us.
fn unnamed(size: u64, sealed: bool) -> Result<File, String> {
    let make = || -> std::io::Result<File> {
        let file = File::from(memfd_create("memory of the machine", MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING)?);
        file.set_len(size)?;
        if sealed {
            fcntl_add_seals(&file, SealFlags::SHRINK | SealFlags::GROW | SealFlags::SEAL)?;
        }
        Ok(file)
    };
    make().map_err(|e| format!("a memory of {size} bytes: {}", chars::plain(&e)))
}
/// What a file has, up to that size, in one that is only of this program.
fn copied(from: &File, size: u64) -> Result<File, String> {
    let to = unnamed(size, true)?;
    let mut some = vec![0; 1 << 20];
    let mut copy = || -> std::io::Result<()> {
        let mut at = 0;
        while at < size {
            // What was never written is not read, and takes no room in the copy.
            at = match seek(from, SeekFrom::Data(at)) {
                Ok(at) if at < size => at,
                Ok(_) | Err(Errno::NXIO) => return Ok(()),
                Err(e) => return Err(e.into()),
            };
            let n = from.read_at(&mut some[..(size - at).min(1 << 20) as usize], at)?;
            if n == 0 {
                return Ok(());
            }
            to.write_all_at(&some[..n], at)?;
            at += n as u64;
        }
        Ok(())
    };
    copy().map_err(|e| format!("the memory of the machine: {}", chars::plain(&e)))?;
    Ok(to)
}

/// From now on somebody has it, and nobody else can.
fn only(e: &Engine, id: &str) -> Result<(), String> {
    if e.busy.lock().unwrap_or_else(|e| e.into_inner()).insert(id.into()) { Ok(()) } else { Err(format!("can't use already busy memdev: {id}")) }
}

/// Takes a memory for the machine itself, that from then on is only of it.
pub fn piece(e: &Engine, id: &str) -> Result<Piece, String> {
    let held = e.memories.lock().unwrap_or_else(|e| e.into_inner()).get(id).cloned().ok_or_else(|| format!("there is no memory with the name '{id}'"))?;
    only(e, id)?;
    let file = match &held.held {
        Held::Nowhere => None,
        Held::Unnamed { file, .. } => file.clone(),
        Held::File(path, share) => {
            let bad = |e: std::io::Error| format!("can't open backing store {path} for guest RAM: {}", chars::plain(&e));
            let file = File::options().read(true).write(*share).open(path).map_err(bad)?;
            if file.metadata().map_err(bad)?.len() < held.size {
                return Err(format!("{path}: it is shorter than the memory"));
            }
            Some(Arc::new(if *share { file } else { copied(&file, held.size)? }))
        }
    };
    Ok(Piece { len: held.size, file })
}

/// Takes a memory for a device, that from then on is only of it, and says which one it is as `acpi-erst` reads it.
pub fn claim(e: &Engine, id: &str) -> Result<String, String> {
    let get = |name: &str| e.tree.get(&format!("/objects/{id}"), name);
    let size = get("size").ok().filter(|_| is_identifier(id)).ok_or_else(|| format!("Device '{id}' not found"))?;
    only(e, id)?;
    Ok(match get("mem-path") {
        Ok(Json::Text(path)) => format!("{} {} {path}", line(&size), if get("share") == Ok(true.into()) { "shared" } else { "own" }),
        _ => line(&size),
    })
}

/// Puts a device in a machine that is made, by its properties as texts.
pub fn plug(e: &Engine, all: Vec<(String, String)>) -> Result<(), Fault> {
    let v = Values(all);
    let driver = v.get("driver").ok_or("Parameter 'driver' is missing")?;
    if types().iter().any(|t| t.name == driver && t.only) {
        return Err("Parameter 'driver' expects a non-abstract device type".into());
    }
    let one = Asked::read(&v)?;
    if one.id.as_ref().is_some_and(|id| !is_identifier(id)) {
        return Err("Parameter 'id' expects an identifier".into());
    }
    e.plug(one)
}

pub fn remove(e: &Engine, id: &str) -> Result<(), Fault> {
    let path = format!("/objects/{id}");
    let what = e.tree.at(&path).filter(|_| is_identifier(id)).ok_or_else(|| format!("object '{id}' not found"))?;
    if what.in_use() || e.busy.lock().unwrap_or_else(|e| e.into_inner()).contains(id) {
        return Err(format!("object '{id}' is in use, can not be deleted").into());
    }
    e.nets.remove_filter(id);
    e.ciphers.remove(id);
    e.memories.lock().unwrap_or_else(|e| e.into_inner()).remove(id);
    e.tree.remove(&path).map(|_| ())
}

struct Type {
    name: String,
    /// What it comes from, or nothing.
    parent: &'static str,
    /// It is only for others to come from.
    only: bool,
    options: &'static [Opt],
}

fn types() -> Vec<Type> {
    let of = |name: &str, parent, only, options| Type { name: name.to_string(), parent, only, options };
    let one = |name: &str, parent| of(name, parent, false, &[]);
    let above = |name: &str, parent| of(name, parent, true, &[]);
    let mut all = vec![
        above("object", ""),
        one("container", "object"),
        above("machine", "object"),
        above("device", "object"),
        above("chardev", "object"),
        above("memory-backend", "object"),
        above("netfilter", "object"),
        above("tls-creds", "object"),
        above("rng-backend", "object"),
        one(RANDOM, "rng-backend"),
        above("cryptodev-backend", "object"),
        of(ciphers::KIND, "cryptodev-backend", false, &[Opt { name: "queues", kind: "number", about: "1" }, Opt { name: "throttle-bps", kind: "number", about: "the most bytes in a second, 0 for no limit" }, Opt { name: "throttle-ops", kind: "number", about: "the most operations in a second, 0 for no limit" }]),
        one("secret", "object"),
        one("secret_keyring", "object"),
        one("tls-creds-x509", "tls-creds"),
        one("tls-creds-psk", "tls-creds"),
        one("tls-creds-anon", "tls-creds"),
        of(RAM, "memory-backend", false, &[Opt { name: "size", kind: "number", about: "how much" }]),
        of(FILE, "memory-backend", false, &[Opt { name: "size", kind: "number", about: "how much" }, Opt { name: "mem-path", kind: "text", about: "its file" }, Opt { name: "share", kind: "yes", about: "what is written goes to the file. If somebody makes it shorter while the machine runs, the machine ends" }]),
        of(UNNAMED, "memory-backend", false, &[Opt { name: "size", kind: "number", about: "how much" }, Opt { name: "share", kind: "yes", about: "another program may have it too, as with vhost-user" }, Opt { name: "seal", kind: "yes", about: "nobody can change its size" }]),
    ];
    all.extend(filters::KINDS.iter().map(|k| one(k, "netfilter")));
    all.extend(chars::KINDS.iter().map(|k| one(&format!("chardev-{k}"), "chardev")));
    let boards = || BOARDS.iter().filter(|b| b.is_here());
    all.extend(boards().map(|b| one(&format!("{}-machine", b.name), "machine")));
    // Those that a person can put in a machine, where there is one that takes them.
    if boards().any(|b| !b.is_bare()) {
        all.extend([above("pci-device", "device"), above("virtio-device", "device"), above("ide-device", "device")]);
        all.push(of("vmgenid", "device", false, &[Opt { name: "guid", kind: "text", about: "what changes when the machine goes back in time: `auto`, or 32 digits in sixteens with their dashes" }]));
        all.extend(crate::tpm::kinds().map(|k| of(k.name, "device", false, k.options)));
        all.extend(oxhive_engine_pci::KINDS.iter().chain(oxhive_engine_cards::KINDS).map(|k| of(k.name, if k.name == "ne2k_isa" { "device" } else { "pci-device" }, false, k.options)));
        for (name, kind, _) in oxhive_engine_cards::NAMES {
            all.extend(oxhive_engine_cards::KINDS.iter().find(|k| k.name == *kind).map(|k| of(name, "pci-device", false, k.options)));
        }
        all.extend([("ide-hd", false), ("ide-cd", true)].map(|(name, cd)| of(name, "ide-device", false, oxhive_engine_drives::ata::options_of(cd))));
        all.extend([above("isa-device", "device"), of("isa-ide", "isa-device", false, ISA_IDE)]);
        all.extend(oxhive_engine_drives::KINDS.iter().filter(|k| k.name != "isa-ide").map(|k| of(k.name, "pci-device", false, &[])));
        all.extend(oxhive_engine_virtio::KINDS.iter().map(|k| of(k.name, if k.name.ends_with("-device") { "virtio-device" } else { "pci-device" }, false, k.options)));
    }
    all
}

const ISA_IDE: &[Opt] = &[
    Opt { name: "iobase", kind: "number", about: "the port of its registers, 0x1f0 if nothing is said" },
    Opt { name: "iobase2", kind: "number", about: "the port of its register of control, 0x3f6" },
    Opt { name: "irq", kind: "number", about: "its interrupt, 14" },
];

/// Whether a type is another one, or comes from it.
fn is(all: &[Type], name: &str, other: &str) -> bool {
    let mut now = Some(name);
    while let Some(n) = now {
        if n == other {
            return true;
        }
        now = all.iter().find(|t| t.name == n).map(|t| t.parent);
    }
    false
}

/// Those that are of another one and can be made.
pub fn names(of: &str) -> Vec<String> {
    let all = types();
    all.iter().filter(|t| !t.only && is(&all, &t.name, of)).map(|t| t.name.clone()).collect()
}

fn property(name: &str, kind: &str) -> Json {
    object([("name", name.into()), ("type", kind.into())])
}
/// Those that are its own.
fn options(t: &Type) -> impl Iterator<Item = Json> {
    t.options.iter().map(|o| {
        let kind = match o.kind {
            "yes" => "bool",
            "number" => "uint64",
            _ => "str",
        };
        object([("name", o.name.into()), ("type", kind.into()), ("description", o.about.into())])
    })
}

pub const ORDERS: &[Order<Engine>] = &[
    Order::new(orders::OBJECT_ADD, |e, a| add(e, a).map(|()| nothing())),
    Order::new(orders::OBJECT_DEL, |e, a| remove(e, text(a, "id")).map(|()| nothing())),
    Order::lacking(orders::DEVICE_ADD, "a property with others inside is refused", |e, a| {
        let one = |v: &Json| match v {
            Json::Text(t) => Ok(t.clone()),
            Json::Bool(b) => Ok(if *b { "on" } else { "off" }.to_string()),
            Json::Int(_) | Json::Uint(_) | Json::Double(_) => Ok(line(v)),
            _ => Err(Fault::from("a property with others inside is not there yet")),
        };
        plug(e, a.iter().map(|(k, v)| Ok((k.to_string(), one(v)?))).collect::<Result<_, Fault>>()?).map(|()| nothing())
    }),
    Order::new(orders::DEVICE_DEL, |e, a| e.take_out(text(a, "id")).map(|()| nothing())),
    Order::new(orders::QOM_LIST_TYPES, |_, a| {
        let all = types();
        let (of, only) = (a.get("implements").and_then(Json::text), yes(a, "abstract") == Some(true));
        let wanted = all.iter().filter(|t| (only || !t.only) && of.is_none_or(|of| is(&all, &t.name, of)));
        let one = |t: &Type| {
            let parent = (!t.parent.is_empty()).then(|| ("parent", t.parent.into()));
            object([("name", t.name.as_str().into())].into_iter().chain(t.only.then(|| ("abstract", true.into()))).chain(parent))
        };
        Ok(Json::List(wanted.map(one).collect()))
    }),
    Order::new(orders::QOM_LIST_PROPERTIES, |_, a| {
        let name = text(a, "typename");
        let all = types();
        let t = all.iter().find(|t| t.name == name).ok_or_else(|| Fault::new("DeviceNotFound", format!("Class '{name}' not found")))?;
        let every = is(&all, name, "device").then_some([("realized", "bool"), ("hotpluggable", "bool"), ("hotplugged", "bool"), ("parent_bus", "link<bus>")]);
        let own = [("type", "string")].into_iter().chain(every.into_iter().flatten()).map(|(n, k)| property(n, k));
        Ok(Json::List(own.chain(options(t)).collect()))
    }),
    Order::new(orders::DEVICE_LIST_PROPERTIES, |_, a| {
        let name = text(a, "typename");
        let all = types();
        let t = all.iter().find(|t| t.name == name).ok_or_else(|| Fault::new("DeviceNotFound", format!("Device '{name}' not found")))?;
        if t.only || !is(&all, name, "device") {
            return Err("Parameter 'typename' expects a non-abstract device type".into());
        }
        Ok(Json::List(options(t).collect()))
    }),
    Order::new(orders::QUERY_MEMDEV, |e, _| {
        let all = e.tree.all().into_iter().filter(|(_, what)| matches!(what.kind(), RAM | FILE | UNNAMED));
        // One that comes from an object is told with it.
        let own = e.wanted.memory.or((!e.board.is_bare()).then_some(MEMORY)).filter(|_| e.wanted.memdev.is_none()).map(|size| Ok((if e.board.is_bare() { "ram" } else { "pc.ram" }.to_string(), size.into(), false)));
        let named = all.map(|(path, what)| Ok((path.rsplit('/').next().unwrap_or_default().to_string(), what.get("size")?, what.get("share") == Ok(true.into()))));
        own.into_iter().chain(named).map(|one: Result<(String, Json, bool), Fault>| {
            let (id, size, share) = one?;
            Ok(object([
                ("id", id.into()),
                ("size", size),
                ("merge", false.into()),
                ("dump", true.into()),
                ("prealloc", false.into()),
                ("share", share.into()),
                ("host-nodes", Json::List(Vec::new())),
                ("policy", "default".into()),
            ]))
        })
        .collect::<Result<_, Fault>>()
        .map(Json::List)
    }),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boards::Wanted;

    #[test]
    fn an_object_comes_and_goes() {
        let e = Engine::new(&BOARDS[0], Wanted::default(), None, true, None, Vec::new());
        let new = |kind: &str, id: &str, size: u64| add(&e, &Object::new().with("qom-type", kind).with("id", id).with("size", size)).map_err(|f| f.text);
        assert_eq!(new(RAM, "a", 1 << 20), Ok(()));
        assert!(new(RAM, "a", 1 << 20).unwrap_err().contains("duplicate property 'a'"));
        assert_eq!(new(RAM, "1", 1), Err("Parameter 'id' expects an identifier".into()));
        assert_eq!(new("rx", "b", 1), Err("invalid object type: rx".into()));
        assert!(new(RAM, "b", 0).is_err() && new(RAM, "b", u64::MAX).is_err());
        assert_eq!(e.tree.get("/objects/a", "size"), Ok((1u64 << 20).into()));
        assert_eq!(remove(&e, "a"), Ok(()));
        for id in ["a", "", "../machine", "b"] {
            assert_eq!(remove(&e, id).map_err(|f| f.text), Err(format!("object '{id}' not found")));
        }
        assert_eq!(new(RAM, "a", 4096), Ok(()));
        add(&e, &read("rng-builtin,id=r").unwrap()).map_err(|f| f.text).unwrap();
        assert_eq!(remove(&e, "r"), Ok(()));
    }

    #[test]
    fn a_secret_is_not_told() {
        let e = Engine::new(&BOARDS[0], Wanted::default(), None, true, None, Vec::new());
        let one = read("secret,id=hidden0,data=rosebud,format=raw").unwrap();
        assert!(is_kept(&one));
        add(&e, &one).map_err(|f| f.text).unwrap();
        assert_eq!(&secret::password("hidden0").unwrap()[..], b"rosebud");
        assert_eq!(e.tree.get("/objects/hidden0", "format"), Ok("raw".into()));
        assert!(e.tree.get("/objects/hidden0", "data").is_err());
        assert!(!add(&e, &one).unwrap_err().text.contains("rosebud"));
        assert_eq!(remove(&e, "hidden0"), Ok(()));
        assert!(secret::get("hidden0").is_err());
        // One that fails leaves nothing.
        assert!(add(&e, &read("secret,id=hidden1").unwrap()).is_err() && secret::get("hidden1").is_err());
        assert!(add(&e, &read("secret,id=hidden1,data=rose*,format=base64").unwrap()).is_err_and(|f| !f.text.contains("rose")));
    }

    #[test]
    fn the_memory_of_a_machine_from_an_object() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("ram");
        let e = Engine::new(&BOARDS[0], Wanted::default(), None, true, None, Vec::new());
        let new = |kind: &str, id: &str, more: Object| add(&e, &more.with("qom-type", kind).with("id", id).with("size", 1u64 << 20)).map_err(|f| f.text);
        let text = path.to_str().unwrap();
        new(UNNAMED, "m", Object::new()).unwrap();
        new(UNNAMED, "own", Object::new().with("share", false)).unwrap();
        new(UNNAMED, "free", Object::new().with("seal", false)).unwrap();
        new(FILE, "f", Object::new().with("mem-path", text).with("share", true)).unwrap();
        new(FILE, "copy", Object::new().with("mem-path", text)).unwrap();
        assert!(new(RAM, "r", Object::new().with("seal", true)).unwrap_err().contains("'seal'"));

        let file = |id: &str| piece(&e, id).unwrap().file;
        // Neither we nor whoever has it can change its size, nor take the seal away.
        let m = file("m").unwrap();
        assert!([0, 4096, 2 << 20].iter().all(|n| m.set_len(*n).is_err()));
        assert!(fcntl_add_seals(&*m, SealFlags::WRITE).is_err());
        assert_eq!(m.metadata().unwrap().len(), 1 << 20);
        assert!(file("own").is_none());
        file("free").unwrap().set_len(2 << 20).unwrap();

        let of_path = File::options().read(true).write(true).open(&path).unwrap();
        of_path.write_all_at(b"here", 0x80000).unwrap();
        let read = |f: &File| {
            let mut b = [0; 4];
            f.read_exact_at(&mut b, 0x80000).unwrap();
            b
        };
        let [shared, copy] = ["f", "copy"].map(|id| file(id).unwrap());
        assert_eq!([read(&shared), read(&copy)], [*b"here"; 2]);
        shared.write_all_at(b"both", 0x80000).unwrap();
        assert_eq!([read(&of_path), read(&copy)], [*b"both", *b"here"]);

        assert_eq!(piece(&e, "m").err().unwrap(), "can't use already busy memdev: m");
        assert!(piece(&e, "no").is_err() && remove(&e, "m").is_err());
        // It was made shorter before the machine was made.
        new(FILE, "short", Object::new().with("mem-path", text).with("share", true)).unwrap();
        of_path.set_len(4096).unwrap();
        assert!(piece(&e, "short").err().unwrap().contains("shorter"));
        let w = Wanted { pieces: vec![Piece { len: 1 << 20, file: Some(m.clone()) }], ..Wanted::default() };
        let made = (BOARDS[0].make)(&w, None).unwrap();
        made.machine.memory().write(0x1000, b"seen").unwrap();
        let mut b = [0; 4];
        m.read_exact_at(&mut b, 0x1000).unwrap();
        assert_eq!(&b, b"seen");
    }

    #[test]
    fn types_come_from_others() {
        let all = types();
        assert!(all.iter().all(|t| is(&all, &t.name, "object")));
        assert!(is(&all, "none-machine", "machine") && !is(&all, "none-machine", "device") && !is(&all, "no", "object"));
    }
}
