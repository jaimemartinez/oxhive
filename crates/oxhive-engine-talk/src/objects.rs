// Spec: docs/engine-specs/objects.md
//! What a machine has, as a tree of named things with a type and properties: `/machine/peripheral/net0`. It is only how it is seen from outside; what each thing is keeps to itself.
use crate::json::{Json, object};
use crate::qmp::Fault;
use std::sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard};

/// A property, and its type as `qom-list` says it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Property {
    pub name: String,
    pub kind: String,
}

impl Property {
    pub fn new(name: impl Into<String>, kind: impl Into<String>) -> Property {
        Property { name: name.into(), kind: kind.into() }
    }
}

/// Something that is in the tree. None of this waits for the guest, nor touches the tree.
pub trait Object: Send + Sync {
    /// The name of its type.
    fn kind(&self) -> &str;
    /// Besides `type` and what is under it. One of `link<TYPE>` has as its value the whole path of what it points at, or `""`.
    fn properties(&self) -> Vec<Property> {
        Vec::new()
    }
    /// Only for those of `properties`.
    fn get(&self, name: &str) -> Result<Json, Fault> {
        Err(unreadable(self.kind(), name))
    }
    fn set(&self, name: &str, _value: &Json) -> Result<(), Fault> {
        Err(format!("Property '{}.{name}' is not writable", self.kind()).into())
    }
    /// Somebody uses it, so it cannot go.
    fn in_use(&self) -> bool {
        false
    }
}

fn unreadable(kind: &str, name: &str) -> Fault {
    format!("Property '{kind}.{name}' is not readable").into()
}

/// A place that only holds others.
struct Container;
impl Object for Container {
    fn kind(&self) -> &str {
        "container"
    }
}

struct Node {
    name: String,
    what: Arc<dyn Object>,
    under: Vec<Node>,
}

impl Node {
    fn new(name: &str, what: Arc<dyn Object>) -> Node {
        Node { name: name.to_string(), what, under: Vec::new() }
    }
    fn child(&self, name: &str) -> Option<usize> {
        self.under.iter().position(|n| n.name == name)
    }
    fn down(&self, way: &[usize]) -> &Node {
        way.iter().fold(self, |n, i| &n.under[*i])
    }
    fn down_mut(&mut self, way: &[usize]) -> &mut Node {
        way.iter().fold(self, |n, i| &mut n.under[*i])
    }
}

/// Links that point at each other do not hold anybody.
const LINKS: usize = 32;

pub struct Tree(RwLock<Node>);

impl Default for Tree {
    fn default() -> Self {
        let mut root = Node::new("", Arc::new(Container));
        root.under = ["machine", "objects", "chardevs", "backend"].map(|n| Node::new(n, Arc::new(Container))).into();
        root.under[0].under = ["peripheral", "peripheral-anon", "unattached"].map(|n| Node::new(n, Arc::new(Container))).into();
        Tree(RwLock::new(root))
    }
}

/// A path that does not begin at the root may be of several.
#[derive(Debug, PartialEq)]
enum Lost {
    Nothing,
    Several,
}

impl Tree {
    fn read(&self) -> RwLockReadGuard<'_, Node> {
        self.0.read().unwrap_or_else(|e| e.into_inner())
    }
    fn write(&self) -> RwLockWriteGuard<'_, Node> {
        self.0.write().unwrap_or_else(|e| e.into_inner())
    }

    /// What is in this place takes another thing as its own: `/machine` when the machine is made. What is under it stays.
    pub fn become_(&self, path: &str, what: Arc<dyn Object>) -> Result<(), Fault> {
        let mut root = self.write();
        let way = find(&root, path).map_err(|_| nobody(path))?;
        root.down_mut(&way).what = what;
        Ok(())
    }
    /// Puts something under a place. A name that ends in `[*]` takes the first number that is free. It gives its whole path.
    pub fn add(&self, under: &str, name: &str, what: Arc<dyn Object>) -> Result<String, Fault> {
        let mut root = self.write();
        let way = find(&root, under).map_err(|_| nobody(under))?;
        let node = root.down_mut(&way);
        let name = match name.strip_suffix("[*]") {
            Some(first) => (0..).map(|n| format!("{first}[{n}]")).find(|n| node.child(n).is_none()).unwrap_or_default(),
            None => name.to_string(),
        };
        if node.child(&name).is_some() || node.what.properties().iter().any(|p| p.name == name) {
            return Err(format!("attempt to add duplicate property '{name}' to object (type '{}')", node.what.kind()).into());
        }
        node.under.push(Node::new(&name, what));
        Ok(format!("{}/{name}", whole(&root, &way)))
    }
    /// Takes it out, with all that is under it.
    pub fn remove(&self, path: &str) -> Result<Arc<dyn Object>, Fault> {
        let mut root = self.write();
        let mut way = find(&root, path).map_err(|_| nobody(path))?;
        let last = way.pop().ok_or_else(|| Fault::from("the root cannot go"))?;
        Ok(root.down_mut(&way).under.remove(last).what)
    }
    /// The thing itself, for whoever knows what it is.
    pub fn at(&self, path: &str) -> Option<Arc<dyn Object>> {
        let root = self.read();
        let way = find(&root, path).ok()?;
        Some(root.down(&way).what.clone())
    }
    /// From the root on.
    pub fn whole(&self, path: &str) -> Option<String> {
        let root = self.read();
        let way = find(&root, path).ok()?;
        Some(whole(&root, &way)).map(|p| if p.is_empty() { "/".into() } else { p })
    }
    /// All that is there: the path and the thing, first what is above and in the order in which it came.
    pub fn all(&self) -> Vec<(String, Arc<dyn Object>)> {
        fn add(node: &Node, path: &str, out: &mut Vec<(String, Arc<dyn Object>)>) {
            out.push((if path.is_empty() { "/".into() } else { path.to_string() }, node.what.clone()));
            node.under.iter().for_each(|n| add(n, &format!("{path}/{}", n.name), out));
        }
        let mut out = Vec::new();
        add(&self.read(), "", &mut out);
        out
    }

    /// `qom-list`.
    pub fn list(&self, path: &str) -> Result<Json, Fault> {
        let root = self.read();
        let way = find(&root, path).map_err(|e| match e {
            Lost::Several => format!("Path '{path}' is ambiguous").into(),
            Lost::Nothing => nobody(path),
        })?;
        let node = root.down(&way);
        let one = |name: &str, kind: &str| object([("name", name.into()), ("type", kind.into())]);
        let mut out = vec![one("type", "string")];
        out.extend(node.what.properties().iter().map(|p| one(&p.name, &p.kind)));
        out.extend(node.under.iter().map(|n| one(&n.name, &format!("child<{}>", n.what.kind()))));
        Ok(Json::List(out))
    }
    /// `qom-get`.
    pub fn get(&self, path: &str, name: &str) -> Result<Json, Fault> {
        let what = {
            let root = self.read();
            let way = find(&root, path).map_err(|_| nobody(path))?;
            let node = root.down(&way);
            if name == "type" {
                return Ok(node.what.kind().into());
            }
            if node.child(name).is_some() {
                return Ok(format!("{}/{name}", whole(&root, &way)).into());
            }
            node.what.clone()
        };
        known(&*what, name)?;
        what.get(name)
    }
    /// `qom-set`.
    pub fn set(&self, path: &str, name: &str, value: &Json) -> Result<(), Fault> {
        let what = {
            let root = self.read();
            let node = root.down(&find(&root, path).map_err(|_| nobody(path))?);
            if name == "type" || node.child(name).is_some() {
                return Err(format!("Property '{}.{name}' is not writable", node.what.kind()).into());
            }
            node.what.clone()
        };
        known(&*what, name)?;
        what.set(name, value)
    }
}

fn known(what: &dyn Object, name: &str) -> Result<(), Fault> {
    if what.properties().iter().any(|p| p.name == name) { Ok(()) } else { Err(format!("Property '{}.{name}' not found", what.kind()).into()) }
}

fn nobody(path: &str) -> Fault {
    Fault::new("DeviceNotFound", format!("Device '{path}' not found"))
}

fn whole(root: &Node, way: &[usize]) -> String {
    let mut node = root;
    let mut out = String::new();
    for n in way {
        node = &node.under[*n];
        out.push('/');
        out.push_str(&node.name);
    }
    out
}

fn find(root: &Node, path: &str) -> Result<Vec<usize>, Lost> {
    if path.starts_with('/') {
        return from_root(root, path, LINKS).ok_or(Lost::Nothing);
    }
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    if parts.is_empty() {
        return Err(Lost::Nothing);
    }
    let mut found = Vec::new();
    everywhere(root, &parts, &mut Vec::new(), &mut found);
    match found.len() {
        0 => Err(Lost::Nothing),
        1 => Ok(found.remove(0)),
        _ => Err(Lost::Several),
    }
}

fn from_root(root: &Node, path: &str, links: usize) -> Option<Vec<usize>> {
    let mut way = Vec::new();
    for part in path.split('/').filter(|p| !p.is_empty()) {
        let node = root.down(&way);
        match node.child(part) {
            Some(n) => way.push(n),
            None => {
                let link = node.what.properties().into_iter().any(|p| p.name == part && p.kind.starts_with("link<"));
                let to = if link { node.what.get(part).ok()? } else { return None };
                way = from_root(root, to.text().filter(|t| t.starts_with('/'))?, links.checked_sub(1)?)?;
            }
        }
    }
    Some(way)
}

fn everywhere(node: &Node, parts: &[&str], way: &mut Vec<usize>, found: &mut Vec<Vec<usize>>) {
    let mut to = node;
    let mut more = way.clone();
    let there = parts.iter().all(|p| {
        let n = to.child(p);
        if let Some(n) = n {
            to = &to.under[n];
            more.push(n);
        }
        n.is_some()
    });
    if there {
        found.push(more);
    }
    for (n, under) in node.under.iter().enumerate() {
        way.push(n);
        everywhere(under, parts, way, found);
        way.pop();
    }
}

/// Whether it can be the name that somebody gives to a thing.
pub fn is_name(id: &str) -> bool {
    id.starts_with(|c: char| c.is_ascii_alphabetic()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

    struct Lamp(AtomicBool, &'static str);
    impl Object for Lamp {
        fn kind(&self) -> &str {
            "lamp"
        }
        fn properties(&self) -> Vec<Property> {
            vec![Property::new("on", "bool"), Property::new("plug", "link<bus>"), Property::new("secret", "string")]
        }
        fn get(&self, name: &str) -> Result<Json, Fault> {
            match name {
                "on" => Ok(self.0.load(Relaxed).into()),
                "plug" => Ok(self.1.into()),
                _ => Err(unreadable("lamp", name)),
            }
        }
        fn set(&self, _: &str, value: &Json) -> Result<(), Fault> {
            self.0.store(value == &Json::Bool(true), Relaxed);
            Ok(())
        }
    }
    fn lamp(plug: &'static str) -> Arc<Lamp> {
        Arc::new(Lamp(AtomicBool::new(false), plug))
    }

    #[test]
    fn a_path_is_found() {
        let t = Tree::default();
        assert_eq!(t.add("/machine/peripheral", "a", lamp("")).unwrap(), "/machine/peripheral/a");
        assert_eq!(t.add("peripheral-anon", "device[*]", lamp("/machine/peripheral/a")).unwrap(), "/machine/peripheral-anon/device[0]");
        assert_eq!(t.add("peripheral-anon", "device[*]", lamp("/machine/peripheral-anon/device[1]/plug")).unwrap(), "/machine/peripheral-anon/device[1]");
        for path in ["a", "peripheral/a", "//machine//peripheral/a", "/machine/peripheral-anon/device[0]/plug", "machine/peripheral/a/"] {
            assert_eq!(t.whole(path).as_deref(), Some("/machine/peripheral/a"), "{path}");
        }
        for path in ["", "b", "/a", "machine/a", "device[0]/plug", "/machine/peripheral-anon/device[1]/plug", "/machine/peripheral/a/plug"] {
            assert_eq!(t.whole(path), None, "{path}");
        }
        assert_eq!(t.whole("/").as_deref(), Some("/"));
        t.add("/objects", "a", lamp("")).unwrap();
        assert_eq!(t.list("a").unwrap_err().text, "Path 'a' is ambiguous");
        assert_eq!(t.get("a", "on").unwrap_err(), Fault::new("DeviceNotFound", "Device 'a' not found"));
        assert_eq!(t.add("/objects", "a", lamp("")).unwrap_err().text, "attempt to add duplicate property 'a' to object (type 'container')");
        t.remove("/objects/a").unwrap();
        assert_eq!(t.whole("a").as_deref(), Some("/machine/peripheral/a"));
        assert_eq!(t.all().len(), 11);
    }

    #[test]
    fn properties_are_read_and_written() {
        let t = Tree::default();
        t.add("/objects", "a", lamp("")).unwrap();
        let wanted = crate::json::parse(br#"[{"name": "type", "type": "string"}, {"name": "a", "type": "child<lamp>"}]"#).unwrap();
        assert_eq!(t.list("/objects").unwrap(), wanted);
        t.set("a", "on", &true.into()).unwrap();
        assert_eq!((t.get("a", "on"), t.get("a", "type"), t.get("/objects", "a"), t.get("a", "plug")), (Ok(true.into()), Ok("lamp".into()), Ok("/objects/a".into()), Ok("".into())));
        let text = |r: Result<Json, Fault>| r.unwrap_err().text;
        assert_eq!(text(t.get("a", "no")), "Property 'lamp.no' not found");
        assert_eq!(text(t.get("a", "secret")), "Property 'lamp.secret' is not readable");
        assert_eq!(t.set("a", "type", &"x".into()).unwrap_err().text, "Property 'lamp.type' is not writable");
        assert_eq!(t.set("/objects", "x", &"x".into()).unwrap_err().text, "Property 'container.x' not found");
        assert!(is_name("a-1._") && !is_name("1a") && !is_name("") && !is_name("a/b"));
    }
}
