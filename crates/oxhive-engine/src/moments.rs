// Spec: docs/engine-specs/JOBS.md
//! What is done with several disks at the same instant: all of it, or nothing.
use crate::told::tell;
use crate::drives::{Before, LATE, QUIET};
use crate::engine::Engine;
use crate::jobs::save;
use crate::news;
use crate::bitmaps;
use oxhive_blocks::file::Access;
use oxhive_blocks::img::info;
use oxhive_blocks::jobs::job::Group;
use oxhive_blocks::node::Node;
use oxhive_engine_talk::json::{Json, Object, nothing, text};
use oxhive_engine_talk::qmp::{Fault, Order, orders};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

/// What one of them has done, to go on with it or to undo it.
enum Did {
    /// A moment that the image itself keeps.
    Inside(Arc<dyn Node>, String, String),
    /// The disk goes on in another image, over the one that it had.
    Over { overlay: Arc<dyn Node>, below: Arc<dyn Node>, name: String, before: Before },
    Save(u64, String),
    Bitmap(bitmaps::Undo),
}

fn disk(e: &Engine, name: &str) -> Result<String, Fault> {
    e.drives.find(name).ok_or_else(|| format!("Cannot find device='{name}' nor node-name='{name}'").into())
}

fn inside(e: &Engine, a: &Object) -> Result<Did, Fault> {
    let (device, name) = (text(a, "device"), text(a, "name"));
    let id = disk(e, device)?;
    // Nobody else changes its tables meanwhile, and a work that brings data to it does.
    let node = e.drives.lend(&id, "snapshot", false)?;
    let done = keep(&node, device, name);
    e.drives.give_back(&id);
    Ok(Did::Inside(node, done?, name.into()))
}
/// The number that the image gives to it.
fn keep(node: &Arc<dyn Node>, device: &str, name: &str) -> Result<String, Fault> {
    let image = node.qcow2().ok_or_else(|| format!("the format '{}' of '{device}' keeps no snapshots inside", node.format()))?;
    if name.is_empty() || name.len() > 255 {
        return Err("a snapshot needs a name of 1 to 255 bytes".into());
    }
    if image.snapshots().iter().any(|s| s.name == name) {
        return Err(format!("'{device}' already has a snapshot '{name}'").into());
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    image.snapshot_create(name, now.as_secs() as u32, now.subsec_nanos()).map_err(|e| e.to_string())?;
    let made = image.snapshots().into_iter().find(|s| s.name == name);
    Ok(made.map(|s| s.id).unwrap_or_default())
}

fn over(e: &Engine, a: &Object) -> Result<Did, Fault> {
    let (id, name) = (disk(e, text(a, "node"))?, text(a, "overlay"));
    // Neither may be of a work, and nobody else may have the new one.
    let below = e.drives.lend(&id, "snapshot", false)?;
    let done = (|| {
        let overlay = e.drives.lend(name, "snapshot", true)?;
        e.drives.give_back(name);
        if !overlay.writable() {
            return Err(Fault::from(format!("'{name}' is only read")));
        }
        if overlay.backing().is_some() {
            return Err(format!("'{name}' is already over another image").into());
        }
        // What was answered to the guest is in the one that nobody writes any more.
        below.flush().map_err(|e| e.to_string())?;
        overlay.set_behind(Some(below.clone())).map_err(|e| e.to_string())?;
        Ok(overlay)
    })();
    e.drives.give_back(&id);
    let overlay = done?;
    let before = e.drives.pass(&id, &overlay);
    if before.holder() != id {
        e.drives.is_over(name, &id, true);
    }
    Ok(Did::Over { overlay, below, name: name.into(), before })
}

fn one(e: &Engine, kind: &str, a: &Object, group: Option<Group>) -> Result<Did, Fault> {
    match kind {
        "abort" => Err("Transaction aborted using Abort action".into()),
        "blockdev-snapshot-internal-sync" => inside(e, a),
        "blockdev-snapshot" => over(e, a),
        "blockdev-snapshot-sync" => {
            let (all, name) = news::overlay(e, a)?;
            let done = over(e, &all);
            if done.is_err() {
                e.drives.settle(&name);
            }
            done
        }
        "drive-backup" => {
            let (all, name) = news::target(e, a, None)?;
            let done = save(e, &all, group);
            e.drives.settle(&name);
            done.map(|(number, id)| Did::Save(number, id))
        }
        "blockdev-backup" => save(e, a, group).map(|(number, id)| Did::Save(number, id)),
        kind if bitmaps::KINDS.contains(&kind) => bitmaps::one(e, kind, a).map(Did::Bitmap),
        _ => Err(not_yet(kind)),
    }
}
fn not_yet(kind: &str) -> Fault {
    format!("the action '{kind}' is not there yet").into()
}

/// The disk of an action, which is quiet until all of them are done.
fn of(e: &Engine, kind: &str, a: &Object) -> Option<String> {
    if kind == "blockdev-snapshot-sync" {
        return news::of(e, a).ok();
    }
    e.drives.find(text(a, if kind == "blockdev-snapshot" || bitmaps::KINDS.contains(&kind) { "node" } else { "device" }))
}

/// The actions that are there.
pub fn is_there(kind: &str) -> bool {
    THERE.contains(&kind) || bitmaps::KINDS.contains(&kind)
}
const THERE: [&str; 6] = ["abort", "blockdev-snapshot-internal-sync", "blockdev-snapshot", "blockdev-snapshot-sync", "blockdev-backup", "drive-backup"];

/// All or none. The guest writes nothing meanwhile, so all the disks are of the same instant.
pub fn together(e: &Engine, all: &[(&str, &Object)], grouped: bool) -> Result<(), Fault> {
    if let Some((kind, _)) = all.iter().find(|(k, _)| !is_there(k)) {
        return Err(not_yet(kind));
    }
    if let Some((kind, _)) = all.iter().find(|(k, _)| grouped && !matches!(*k, "blockdev-backup" | "drive-backup")) {
        return Err(format!("Action '{kind}' does not support transaction property completion-mode = grouped").into());
    }
    let mut quiet: Vec<String> = Vec::new();
    for (kind, a) in all {
        let Some(id) = of(e, kind, a).filter(|id| !quiet.contains(id)) else { continue };
        if !e.drives.quiet(&id, QUIET) {
            quiet.iter().for_each(|id| e.drives.loud(id));
            return Err(LATE.into());
        }
        quiet.push(id);
    }
    let group = grouped.then(|| e.works.jobs.group());
    let mut did = Vec::new();
    let mut failed = None;
    for (kind, a) in all {
        match one(e, kind, a, group) {
            Ok(d) => did.push(d),
            Err(why) => {
                failed = Some(why);
                break;
            }
        }
    }
    // The device of one that is called by its node may be of another one now, and whoever holds it goes with it.
    let holder = |id: &String| did.iter().rev().find_map(|d| if let Did::Over { before, .. } = d { (before.id() == id).then(|| before.holder().to_string()) } else { None }).unwrap_or_else(|| id.clone());
    let held: Vec<String> = if failed.is_none() { quiet.iter().map(holder).collect() } else { quiet };
    let well = failed.is_none();
    if well { did.into_iter().for_each(|d| go_on(e, d)) } else { did.into_iter().rev().for_each(|d| undo(e, d)) }
    held.iter().for_each(|id| e.drives.loud(id));
    failed.map_or(Ok(()), Err)
}

fn go_on(e: &Engine, did: Did) {
    match did {
        Did::Inside(..) => {}
        // Whoever else reads it sees that nobody writes it now.
        Did::Over { below, name, .. } => {
            e.drives.settle(&name);
            if below.writable()
                && let Err(why) = below.reopen(Access::default())
            {
                tell!("{} cannot be left for reading only: {why}", below.file().name());
            }
        }
        Did::Save(number, _) => e.works.jobs.start(number),
        Did::Bitmap(what) => bitmaps::go_on(what),
    }
}
fn undo(e: &Engine, did: Did) {
    let bad = |what: &str, why: String| tell!("a transaction that failed left {what}: {why}");
    match did {
        Did::Inside(node, id, name) => {
            if let Some(Err(why)) = node.qcow2().map(|i| i.snapshot_delete(&id, &name)) {
                bad(&format!("the snapshot '{name}'"), why.to_string());
            }
        }
        Did::Over { overlay, name, before, .. } => {
            if before.holder() != before.id() {
                e.drives.is_over(&name, before.id(), false);
            }
            e.drives.pass_back(before);
            if let Err(why) = overlay.set_behind(None) {
                bad(&format!("'{name}' over another image"), why.to_string());
            }
            e.drives.settle(&name);
        }
        Did::Bitmap(what) => bitmaps::undo(e, what),
        Did::Save(_, id) => {
            if let Err(why) = e.works.jobs.cancel(&id, true) {
                bad(&format!("the work '{id}'"), why.to_string());
            }
        }
    }
}

pub const ORDERS: &[Order<Engine>] = &[
    Order::new(orders::BLOCKDEV_SNAPSHOT_INTERNAL_SYNC, |e, a| together(e, &[("blockdev-snapshot-internal-sync", a)], false).map(|()| nothing())),
    Order::new(orders::BLOCKDEV_SNAPSHOT, |e, a| together(e, &[("blockdev-snapshot", a)], false).map(|()| nothing())),
    Order::new(orders::BLOCKDEV_SNAPSHOT_SYNC, |e, a| together(e, &[("blockdev-snapshot-sync", a)], false).map(|()| nothing())),
    Order::new(orders::BLOCKDEV_SNAPSHOT_DELETE_INTERNAL_SYNC, |e, a| {
        let (id, name) = (a.get("id").and_then(Json::text), a.get("name").and_then(Json::text));
        if id.is_none() && name.is_none() {
            return Err("say the 'id' or the 'name' of the snapshot".into());
        }
        let device = text(a, "device");
        let disk = disk(e, device)?;
        let node = e.drives.lend(&disk, "snapshot", false)?;
        let done = (|| {
            let image = node.qcow2().ok_or_else(|| Fault::from(format!("the format '{}' of '{device}' keeps no snapshots inside", node.format())))?;
            let is = |i: &str, n: &str| id.is_none_or(|id| id == i) && name.is_none_or(|name| name == n);
            let found = image.snapshots().into_iter().find(|s| is(&s.id, &s.name)).ok_or_else(|| Fault::from(format!("'{device}' has no such snapshot")))?;
            // As it was: it is what the order answers.
            let told = info::image(&*node).map_err(|e| e.to_string())?;
            let told = told.get("snapshots").and_then(Json::list).and_then(|l| l.iter().find(|s| s.get("id").and_then(Json::text) == Some(&found.id)).cloned());
            image.snapshot_delete(&found.id, &found.name).map_err(|e| e.to_string())?;
            told.ok_or_else(|| "the snapshot is gone, and how it was is not known".into())
        })();
        e.drives.give_back(&disk);
        done
    }),
    Order::new(orders::TRANSACTION, |e, a| {
        let empty = Object::new();
        let list = a.get("actions").and_then(Json::list).unwrap_or_default();
        let all: Vec<_> = list.iter().filter_map(Json::object).map(|o| (text(o, "type"), o.get("data").and_then(Json::object).unwrap_or(&empty))).collect();
        let grouped = a.get("properties").and_then(|p| p.get("completion-mode")).and_then(Json::text) == Some("grouped");
        together(e, &all, grouped).map(|()| nothing())
    }),
];
