// Spec: docs/engine-specs/JOBS.md, section 6
//! The orders with bitmaps: which places of a disk were written since some moment. They are in memory, with the disk, and only while it is open.
use crate::engine::Engine;
use crate::jobs::source;
use crate::moments::together;
use oxhive_blocks::jobs::{Bitmap, Bits, Notes};
use oxhive_blocks::node::Node;
use oxhive_engine_talk::json::{Json, Object, nothing, object, text, whole, yes};
use oxhive_engine_talk::qmp::{Fault, Order, orders};
use std::sync::Arc;

/// What one of them did, to undo it.
pub enum Undo {
    Added(Arc<dyn Node>, String),
    Removed(Arc<dyn Node>, Arc<Bitmap>),
    /// Something was put in it, or taken out.
    Was(Arc<Bitmap>, Bits),
    Turned(Arc<Bitmap>, bool),
}

const OTHER: &str = "the disk keeps no bitmaps";
fn notes(node: &Arc<dyn Node>) -> Result<&Notes, Fault> {
    node.notes().ok_or_else(|| OTHER.into())
}
fn node(e: &Engine, name: &str) -> Result<Arc<dyn Node>, Fault> {
    e.drives.node(&source(e, name)?).ok_or_else(|| "the disk is gone".into())
}
/// One of a disk, by its name.
pub fn find(node: &Arc<dyn Node>, name: &str) -> Result<Arc<Bitmap>, Fault> {
    notes(node)?.find(name).ok_or_else(|| format!("Bitmap '{name}' could not be found").into())
}
/// The same, if nobody uses it.
pub fn free(node: &Arc<dyn Node>, name: &str) -> Result<Arc<Bitmap>, Fault> {
    let one = find(node, name)?;
    if one.is_busy() { Err(format!("the bitmap '{name}' is in use").into()) } else { Ok(one) }
}
/// One of a list: its name, of the disk that is spoken of, or also the disk.
pub fn listed(e: &Engine, own: &Arc<dyn Node>, one: &Json) -> Result<Arc<Bitmap>, Fault> {
    match one {
        Json::Object(o) => find(&node(e, text(o, "node"))?, text(o, "name")),
        _ => find(own, one.text().unwrap_or_default()),
    }
}

/// Those that `together` knows. Its last word says which.
pub const KINDS: [&str; 6] =
    ["block-dirty-bitmap-add", "block-dirty-bitmap-remove", "block-dirty-bitmap-clear", "block-dirty-bitmap-enable", "block-dirty-bitmap-disable", "block-dirty-bitmap-merge"];

/// With the disk quiet.
pub fn one(e: &Engine, kind: &str, a: &Object) -> Result<Undo, Fault> {
    let (id, name) = (source(e, text(a, "node"))?, text(a, "name"));
    let disk = node(e, text(a, "node"))?;
    let change = |one: Arc<Bitmap>, what: &dyn Fn(&Bitmap)| -> Result<Undo, Fault> {
        let before = one.track.remember().map_err(|e| e.to_string())?;
        what(&one);
        Ok(Undo::Was(one, before))
    };
    match kind.rsplit('-').next().unwrap_or_default() {
        "add" => {
            if yes(a, "persistent") == Some(true) {
                return Err("a bitmap that stays in its image is not there yet".into());
            }
            if name.is_empty() {
                return Err("a bitmap needs a name".into());
            }
            let unit = whole::<u64>(a, "granularity").unwrap_or_else(|| disk.cluster_size().unwrap_or(1 << 16).clamp(1 << 12, 1 << 16));
            // What a flash writes does not come this way.
            e.drives.has_way(&id)?;
            notes(&disk)?.add(name, disk.len(), unit, yes(a, "disabled") != Some(true)).map_err(|e| e.to_string())?;
            e.drives.look_again(&id);
            Ok(Undo::Added(disk, name.into()))
        }
        "remove" => {
            free(&disk, name)?;
            let gone = notes(&disk)?.take(name).ok_or(OTHER)?;
            e.drives.look_again(&id);
            Ok(Undo::Removed(disk, gone))
        }
        "clear" => change(free(&disk, name)?, &|b| b.track.clear()),
        "merge" => {
            let into = free(&disk, text(a, "target"))?;
            let empty = Vec::new();
            let all = a.get("bitmaps").and_then(Json::list).unwrap_or(&empty);
            let from: Vec<Bits> = all.iter().map(|one| listed(e, &disk, one).map(|b| b.track.now())).collect::<Result<_, _>>()?;
            if from.iter().any(|b| b.len() != disk.len()) {
                return Err("the bitmaps are of disks with other sizes".into());
            }
            change(into, &|b| from.iter().for_each(|f| b.track.add(f)))
        }
        way => {
            let one = free(&disk, name)?;
            let was = one.turn(way == "enable");
            Ok(Undo::Turned(one, was))
        }
    }
}

pub fn undo(e: &Engine, what: Undo) {
    match what {
        Undo::Added(node, name) => {
            if let Some(n) = node.notes() {
                n.take(&name);
            }
            e.drives.look_again_at(&node);
        }
        Undo::Removed(node, one) => {
            let name = one.name.clone();
            if let Some(Err(why)) = node.notes().map(|n| n.put(one)) {
                crate::told::tell!("a transaction that failed left a disk without the bitmap '{name}': {why}");
            }
            // It is quiet still, and it has to come this way again.
            e.drives.look_again_at(&node);
        }
        Undo::Was(one, before) => one.track.back(before),
        Undo::Turned(one, was) => {
            one.turn(was);
        }
    }
}
pub fn go_on(what: Undo) {
    if let Undo::Was(one, _) = what {
        one.track.done();
    }
}

/// Those of a disk, as they are told with it.
pub fn told(node: &Arc<dyn Node>) -> Option<Json> {
    let all = node.notes()?.all();
    let one = |b: &Arc<Bitmap>| {
        let bits = b.track.now();
        object([
            ("name", b.name.as_str().into()),
            ("recording", b.is_on().into()),
            ("persistent", false.into()),
            ("busy", b.is_busy().into()),
            ("granularity", bits.unit().into()),
            ("count", bits.count().into()),
        ])
    };
    (!all.is_empty()).then(|| Json::List(all.iter().map(one).collect()))
}

fn alone(e: &Engine, kind: usize, a: &Object) -> Result<Json, Fault> {
    together(e, &[(KINDS[kind], a)], false).map(|()| nothing())
}
pub const ORDERS: &[Order<Engine>] = &[
    Order::lacking(orders::BLOCK_DIRTY_BITMAP_ADD, "persistent", |e, a| alone(e, 0, a)),
    Order::new(orders::BLOCK_DIRTY_BITMAP_REMOVE, |e, a| alone(e, 1, a)),
    Order::new(orders::BLOCK_DIRTY_BITMAP_CLEAR, |e, a| alone(e, 2, a)),
    Order::new(orders::BLOCK_DIRTY_BITMAP_ENABLE, |e, a| alone(e, 3, a)),
    Order::new(orders::BLOCK_DIRTY_BITMAP_DISABLE, |e, a| alone(e, 4, a)),
    Order::new(orders::BLOCK_DIRTY_BITMAP_MERGE, |e, a| alone(e, 5, a)),
];
