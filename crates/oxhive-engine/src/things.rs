// Spec: docs/engine-specs/objects.md
//! What is made by its name and is no device (`object-add`), and the names of all that there is.
use crate::boards::BOARDS;
use crate::engine::{Asked, Engine};
use crate::line::Values;
use crate::{chars, filters};
use oxhive_blocks::crypto::secret;
use oxhive_blocks::options::is_identifier;
use oxhive_blocks::options::objects::{Asked as Made, read as made};
use oxhive_engine_base::{Kind, Memory, Opt, Options, Part};
use oxhive_engine_talk::json::{Json, Object, line, nothing, object, text, whole, yes};
use oxhive_engine_talk::keys;
use oxhive_engine_talk::objects::{self, Property};
use oxhive_engine_talk::qmp::{Fault, Order, orders};
use std::sync::Arc;

/// Memory with a name, for whoever asks for it.
struct Ram {
    size: u64,
    /// The one of a file, and whether what is written goes to it.
    file: Option<(String, bool)>,
}

const RAM: &str = "memory-backend-ram";
const FILE: &str = "memory-backend-file";
/// The random numbers of the kernel, by a name. The devices take theirs from there with no name, so nothing is in it.
const RANDOM: &str = "rng-builtin";
/// Secrets, and what TLS shows of itself: those that the disks look for by their name.
const KEPT: &[&str] = &["secret", "secret_keyring", "tls-creds-x509", "tls-creds-psk", "tls-creds-anon"];
/// Those that `object-add` makes.
pub const KINDS: &[&str] = &[RAM, FILE, RANDOM, KEPT[0], KEPT[1], KEPT[2], KEPT[3], KEPT[4]];
/// The same, and those of the nets.
pub fn makes(kind: &str) -> bool {
    KINDS.contains(&kind) || filters::KINDS.contains(&kind)
}

impl objects::Object for Ram {
    fn kind(&self) -> &str {
        if self.file.is_some() { FILE } else { RAM }
    }
    fn properties(&self) -> Vec<Property> {
        let of_file = self.file.is_some().then(|| [Property::new("mem-path", "string"), Property::new("share", "bool")]);
        [Property::new("size", "int")].into_iter().chain(of_file.into_iter().flatten()).collect()
    }
    fn get(&self, name: &str) -> Result<Json, Fault> {
        Ok(match (name, &self.file) {
            ("mem-path", Some((path, _))) => path.as_str().into(),
            ("share", Some((_, share))) => (*share).into(),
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
        kind @ (RAM | FILE) => {
            let of_file = |k: &str| kind == FILE && matches!(k, "mem-path" | "share");
            if let Some((other, _)) = a.iter().find(|(k, _)| !matches!(*k, "id" | "qom-type" | "size") && !of_file(k)) {
                return Err(format!("the property '{other}' of {kind} is not there yet").into());
            }
            let size = whole(a, "size").unwrap_or(0);
            // Only to know that there can be as much: whoever takes it makes it.
            Memory::new(vec![Part { start: 0, len: size, file: None, read_only: false }]).map_err(|e| e.to_string())?;
            let file = if kind == FILE { Some((lengthened(text(a, "mem-path"), size)?, yes(a, "share") == Some(true))) } else { None };
            Arc::new(Ram { size, file })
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
    let file = std::fs::File::options().read(true).write(true).create(true).truncate(false).open(path).map_err(bad)?;
    if file.metadata().map_err(bad)?.len() < size {
        file.set_len(size).map_err(bad)?;
    }
    Ok(path.into())
}

/// Takes a memory for a device, that from then on is only of it, and says which one it is as `acpi-erst` reads it.
pub fn claim(e: &Engine, id: &str) -> Result<String, String> {
    let get = |name: &str| e.tree.get(&format!("/objects/{id}"), name);
    let size = get("size").ok().filter(|_| is_identifier(id)).ok_or_else(|| format!("Device '{id}' not found"))?;
    if !e.busy.lock().unwrap_or_else(|e| e.into_inner()).insert(id.into()) {
        return Err(format!("can't use already busy memdev: {id}"));
    }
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
    // The cores of a board are no devices of a bus.
    if e.cores().is_some() && (driver.ends_with("-cpu-core") || driver.ends_with("-cpu")) {
        let id = v.get("id").map(String::from);
        if id.as_ref().is_some_and(|id| !is_identifier(id)) {
            return Err("Parameter 'id' expects an identifier".into());
        }
        let driver = driver.to_string();
        let rest = v.0.into_iter().filter(|(k, _)| !matches!(k.as_str(), "driver" | "id")).collect();
        return e.plug_core(&driver, id, &Options(rest));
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
        one("secret", "object"),
        one("secret_keyring", "object"),
        one("tls-creds-x509", "tls-creds"),
        one("tls-creds-psk", "tls-creds"),
        one("tls-creds-anon", "tls-creds"),
        of(RAM, "memory-backend", false, &[Opt { name: "size", kind: "number", about: "how much" }]),
        of(FILE, "memory-backend", false, &[Opt { name: "size", kind: "number", about: "how much" }, Opt { name: "mem-path", kind: "text", about: "its file" }, Opt { name: "share", kind: "yes", about: "what is written goes to the file" }]),
    ];
    all.extend(filters::KINDS.iter().map(|k| one(k, "netfilter")));
    all.extend(chars::KINDS.iter().map(|k| one(&format!("chardev-{k}"), "chardev")));
    let boards = || BOARDS.iter().filter(|b| b.is_here());
    all.extend(boards().map(|b| of(&format!("{}-machine", b.name), "machine", false, b.options)));
    // Those that a person can put in a machine, where there is one that takes them.
    if boards().any(|b| !b.is_bare()) {
        all.extend([above("pci-device", "device"), above("virtio-device", "device"), above("ide-device", "device"), above("usb-device", "device")]);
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
        let plugs = |k: &Kind| oxhive_engine_usb::KNOWN.iter().any(|u| u.kind.name == k.name);
        all.extend(oxhive_engine_usb::kinds().map(|k| of(k.name, if plugs(k) { "usb-device" } else { "pci-device" }, false, k.options)));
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
        let all = e.tree.all().into_iter().filter(|(_, what)| matches!(what.kind(), RAM | FILE));
        let own = e.board.ram.map(|name| (name, e.board.memory_of(&e.wanted))).filter(|(_, size)| *size > 0).map(|(name, size)| Ok((name.to_string(), size.into(), false)));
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
    fn types_come_from_others() {
        let all = types();
        assert!(all.iter().all(|t| is(&all, &t.name, "object")));
        assert!(is(&all, "none-machine", "machine") && !is(&all, "none-machine", "device") && !is(&all, "no", "object"));
    }
}
