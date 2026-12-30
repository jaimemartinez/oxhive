// Spec: docs/engine-specs/objects.md
//! What is made by its name and is no device (`object-add`), and the names of all that there is.
use crate::boards::BOARDS;
use crate::chars;
use crate::engine::Engine;
use oxhive_blocks::options::is_identifier;
use oxhive_engine_base::{Memory, Opt, Part};
use oxhive_engine_talk::json::{Json, Object, nothing, object, text, whole, yes};
use oxhive_engine_talk::objects::{self, Property};
use oxhive_engine_talk::qmp::{Fault, Order, orders};
use std::sync::Arc;

/// Memory with a name, for whoever asks for it.
struct Ram {
    size: u64,
    /// Nobody has it yet, and it is there.
    _memory: Memory,
}

const RAM: &str = "memory-backend-ram";

impl objects::Object for Ram {
    fn kind(&self) -> &str {
        RAM
    }
    fn properties(&self) -> Vec<Property> {
        vec![Property::new("size", "int")]
    }
    fn get(&self, _: &str) -> Result<Json, Fault> {
        Ok(self.size.into())
    }
}

/// It is whole before it has a name, so nothing is left of one that fails.
pub fn add(e: &Engine, a: &Object) -> Result<(), Fault> {
    let id = text(a, "id");
    if !is_identifier(id) {
        return Err("Parameter 'id' expects an identifier".into());
    }
    let what = match text(a, "qom-type") {
        RAM => {
            if let Some((other, _)) = a.iter().find(|(k, _)| !matches!(*k, "id" | "qom-type" | "size")) {
                return Err(format!("the property '{other}' of {RAM} is not there yet").into());
            }
            let size = whole(a, "size").unwrap_or(0);
            let memory = Memory::new(vec![Part { start: 0, len: size, file: None, read_only: false }]).map_err(|e| e.to_string())?;
            Arc::new(Ram { size, _memory: memory })
        }
        other => return Err(format!("invalid object type: {other}").into()),
    };
    e.tree.add("/objects", id, what).map(|_| ())
}

fn remove(e: &Engine, id: &str) -> Result<(), Fault> {
    let path = format!("/objects/{id}");
    let what = e.tree.at(&path).filter(|_| is_identifier(id)).ok_or_else(|| format!("object '{id}' not found"))?;
    if what.in_use() {
        return Err(format!("object '{id}' is in use, can not be deleted").into());
    }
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
        of(RAM, "memory-backend", false, &[Opt { name: "size", kind: "number", about: "how much" }]),
    ];
    all.extend(chars::KINDS.iter().map(|k| one(&format!("chardev-{k}"), "chardev")));
    let boards = || BOARDS.iter().filter(|b| b.is_here());
    all.extend(boards().map(|b| one(&format!("{}-machine", b.name), "machine")));
    // Those that a person can put in a machine, where there is one that takes them.
    if boards().any(|b| !b.is_bare()) {
        all.extend([above("pci-device", "device"), above("virtio-device", "device"), above("ide-device", "device")]);
        all.extend([("ide-hd", false), ("ide-cd", true)].map(|(name, cd)| of(name, "ide-device", false, oxhive_engine_drives::ata::options_of(cd))));
        // There is no way to put one in the ISA bus yet.
        all.extend(oxhive_engine_drives::KINDS.iter().filter(|k| k.name != "isa-ide").map(|k| of(k.name, "pci-device", false, &[])));
        all.extend(oxhive_engine_pci::KINDS.iter().map(|k| of(k.name, "pci-device", false, k.options)));
        all.extend(oxhive_engine_virtio::KINDS.iter().map(|k| of(k.name, if k.name.ends_with("-device") { "virtio-device" } else { "pci-device" }, false, k.options)));
    }
    all
}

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
        let all = e.tree.all().into_iter().filter(|(_, what)| what.kind() == RAM);
        all.map(|(path, what)| {
            Ok(object([
                ("id", path.rsplit('/').next().unwrap_or_default().into()),
                ("size", what.get("size")?),
                ("merge", false.into()),
                ("dump", true.into()),
                ("prealloc", false.into()),
                ("share", false.into()),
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
    }

    #[test]
    fn types_come_from_others() {
        let all = types();
        assert!(all.iter().all(|t| is(&all, &t.name, "object")));
        assert!(is(&all, "none-machine", "machine") && !is(&all, "none-machine", "device") && !is(&all, "no", "object"));
    }
}
