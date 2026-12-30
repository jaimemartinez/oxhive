// Spec: docs/engine-specs/JOBS.md
//! Orders that make the image that they need, or open it by the name of its file: `drive-mirror`, `drive-backup`, `blockdev-snapshot-sync`. From there on each one does the same as the one that
//! takes a disk that is open already.
use crate::drives::chain;
use crate::engine::Engine;
use crate::jobs::{look, none_of, source};
use oxhive_blocks::img;
use oxhive_blocks::node::Node;
use oxhive_engine_talk::json::{Json, Object, text};
use oxhive_engine_talk::qmp::Fault;
use std::path::Path;
use std::sync::Arc;

/// A file by its whole name, as whoever is over it may be in another place. One that is not a file of here stays as it is.
fn whole(name: &str) -> String {
    let plain = !name.contains(':') && !name.is_empty();
    plain.then(|| std::path::absolute(Path::new(name)).ok()?.to_str().map(String::from)).flatten().unwrap_or_else(|| name.into())
}

struct New<'a> {
    file: &'a str,
    format: &'a str,
    name: Option<&'a str>,
    /// Not made: it is there.
    exists: bool,
    size: u64,
    behind: Option<Arc<dyn Node>>,
}
impl New<'_> {
    /// The name with which it is open. The file stays if something fails later.
    fn open(self, e: &Engine, like: &str, behind: bool) -> Result<String, Fault> {
        if let Some(name) = self.name {
            e.drives.may_be(name)?;
        }
        if !self.exists {
            let from = self.behind.as_ref().map(|n| (whole(n.file().name()), n.format()));
            img::new(self.format, self.file, self.size, from.as_ref().map(|(n, f)| (n.as_str(), *f))).map_err(|e| e.to_string())?;
        }
        let name = e.drives.bring(self.name, self.file, self.format, like, self.exists && behind)?;
        if behind && let Some(from) = self.behind {
            let done = e.drives.node(&name).map_or(Ok(()), |n| n.set_behind(Some(from)));
            if let Err(why) = done {
                e.drives.settle(&name);
                return Err(why.to_string().into());
            }
        }
        Ok(name)
    }
}

/// The rest of the options, as the order that takes an open disk has them.
fn rest(a: &Object, without: &[&str], target: &str) -> Object {
    a.iter().filter(|(k, _)| !without.contains(k)).map(|(k, v)| (k, v.clone())).collect::<Object>().with("target", target)
}

/// The target of a copy, with what it needs behind to be the same as the disk.
pub fn target(e: &Engine, a: &Object, name: Option<&str>) -> Result<(Object, String), Fault> {
    const OWN: &[&str] = &["target", "format", "mode", "node-name", "unmap"];
    if a.get("unmap") == Some(&Json::Bool(false)) {
        return Err("'unmap' that is false is not there yet".into());
    }
    none_of(a, &["filter-node-name", "replaces", "compress", "discard-source", "x-perf"])?;
    let id = source(e, text(a, "device"))?;
    let node = e.drives.node(&id).ok_or("the disk is gone")?;
    let (sync, _) = look(a, &node)?;
    let exists = text(a, "mode") == "existing";
    let behind = match sync {
        _ if exists => None,
        "none" => Some(node.clone()),
        "top" => node.backing(),
        _ => None,
    };
    let format = a.get("format").and_then(Json::text).unwrap_or(node.format());
    let new = New { file: text(a, "target"), format, name, exists, size: node.len(), behind };
    let name = new.open(e, &id, true)?;
    Ok((rest(a, OWN, &name), name))
}

/// The image where a disk goes on. Nothing is behind it yet, whatever it says.
pub fn overlay(e: &Engine, a: &Object) -> Result<(Object, String), Fault> {
    let id = of(e, a)?;
    let name = a.get("snapshot-node-name").and_then(Json::text);
    if a.has("node-name") && name.is_none() {
        return Err("New overlay node-name missing".into());
    }
    let node = e.drives.node(&id).ok_or("the disk is gone")?;
    let format = a.get("format").and_then(Json::text).unwrap_or("qcow2");
    let new = New { file: text(a, "snapshot-file"), format, name, exists: text(a, "mode") == "existing", size: node.len(), behind: Some(node) };
    let name = new.open(e, &id, false)?;
    Ok((Object::new().with("node", id.as_str()).with("overlay", name.as_str()), name))
}
/// The disk of which one of these speaks.
pub fn of(e: &Engine, a: &Object) -> Result<String, Fault> {
    match (a.get("device").and_then(Json::text), a.get("node-name").and_then(Json::text)) {
        (Some(name), None) | (None, Some(name)) => source(e, name),
        _ => Err("Need exactly one of 'device' and 'node-name'".into()),
    }
}

/// What the file of an image says of what is behind it, and nothing else.
pub fn rename(e: &Engine, a: &Object) -> Result<(), Fault> {
    let id = source(e, text(a, "device"))?;
    let name = text(a, "image-node-name");
    let image = e.drives.with_node(name).and_then(|n| e.drives.node(&n)).ok_or("image file not found")?;
    let Some(behind) = image.backing() else { return Err("not allowing backing file change on an image without a backing file".into()) };
    let top = e.drives.lend(&id, "change-backing-file", false)?;
    let done = if chain(&top).iter().any(|n| crate::drives::same(n, &image)) {
        let written = image.writable();
        crate::jobs::writable(&image, true)
            .and_then(|()| image.set_backing(Some(text(a, "backing-file")), Some(behind.format())).and(crate::jobs::writable(&image, written)))
            .map_err(|why| format!("Could not change backing file to '{}': {why}", text(a, "backing-file")).into())
    } else {
        Err(format!("'{name}' and image file are not in the same chain").into())
    };
    e.drives.give_back(&id);
    done
}
