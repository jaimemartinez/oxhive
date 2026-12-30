// Spec: docs/engine-specs/command-line.md
//! The drives of the machine: `-drive`, `-blockdev` with `blockdev-add`, and which device each one is in.
mod away;
pub use away::{Seat, of_seat, seat};
use crate::bitmaps;
use crate::told::tell;
use crate::engine::Engine;
use crate::line::Values;
use oxhive_blocks::img::info;
use oxhive_blocks::file::{Access, Cache};
use oxhive_blocks::away::How;
use oxhive_blocks::limits::{self, Clock, Config, Group, Groups, Limited};
use oxhive_blocks::node::{Node, Preallocation};
use oxhive_blocks::open::{Names, Want};
use oxhive_blocks::options::{Flat, is_identifier};
use oxhive_engine_base::{Machine, Slot};
use oxhive_engine_disk::{Disk, Ends, On, Setup, Told, Trouble};
use oxhive_engine_talk::json::{Json, Object, nothing, object, text, whole};
use oxhive_engine_talk::qmp::{Fault, Order, orders};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

struct Drive {
    /// Nothing for the empty one that a CD has if it was given none.
    id: String,
    file: String,
    cache: Cache,
    /// None if there is nothing in it.
    node: Option<Arc<dyn Node>>,
    setup: Setup,
    disk: Option<Arc<Disk>>,
    /// Which device has it, if it says so.
    of: Option<Of>,
    /// The name with which its device speaks of it: it stays when the device goes to another one.
    asked: Option<String>,
    /// Which of the others its node is, if it came to it later.
    is: Option<String>,
    /// The work that uses it.
    busy: Option<&'static str>,
    /// How many others use it from outside, and how many of those write.
    shared: [u32; 2],
    /// How many want nothing new to begin.
    holds: u32,
    /// What a work has put before the node.
    front: Option<Arc<dyn Node>>,
    /// How fast it may go, with the others of its group, and what holds it back.
    group: Option<Arc<Group>>,
    limited: Option<Arc<Limited>>,
    /// It is a flash, that has it by this.
    flash: bool,
    seat: Option<Seat>,
    /// With what its node was opened. Nothing if its node is of another one, or was behind one when it got its name.
    how: Option<away::Opened>,
    /// It came by its `node-name`, which is its `id`. The names of those that it is over.
    named: bool,
    over: Vec<String>,
    /// Somebody writes in it before the machine is here.
    early: away::Early,
    /// An order opened it for itself, and it goes when nobody has it. Not yet, while that order is still at it.
    own: Option<bool>,
}

/// The device that has a drive.
#[derive(Clone, Debug)]
pub struct Of {
    /// Its name or its path.
    pub name: String,
    pub cd: bool,
}

impl Of {
    pub fn path(&self) -> String {
        if self.name.starts_with('/') { self.name.clone() } else { format!("/machine/peripheral/{}", self.name) }
    }
}

/// What a device needs of its drive.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Needs {
    Disk,
    /// It may be empty, and only for reading.
    Cd,
}

/// For a controller with several drives: where one goes, in it and in the list of drives, and whose it is there.
pub struct Joined {
    pub place: u8,
    pub drive: usize,
    pub of: Of,
}

/// The names of others that the options of one give, however deep.
fn others(tree: &Object, out: &mut Vec<String>) {
    for (key, value) in tree.iter() {
        match value {
            Json::Text(name) if matches!(key, "file" | "backing" | "image" | "data-file" | "header") => out.push(name.clone()),
            Json::Object(o) => others(o, out),
            _ => {}
        }
    }
}
/// Only what nobody may go around.
fn why_busy(all: &[Drive], id: &str) -> Option<String> {
    let who = all.iter().find(|d| d.is.as_deref() == Some(id) && (d.busy.is_some() || d.flash)).or_else(|| all.iter().find(|d| d.id == id))?;
    if who.busy.is_some() { Some(busy(who)) } else { who.flash.then(|| "a flash has it".into()) }
}
fn made_up(all: &[Drive]) -> String {
    (100..).map(|n| format!("#block{n}")).find(|n| all.iter().all(|d| d.id != *n)).unwrap_or_default()
}
fn why_in_use(all: &[Drive], id: &str) -> Option<String> {
    let d = all.iter().find(|d| d.id == id)?;
    let above = all.iter().find(|o| o.over.iter().any(|n| n == id));
    // Several may read the same one.
    match above {
        _ if d.busy.is_some() => Some(busy(d)),
        _ if d.has_device() => Some("a device has it".into()),
        Some(o) if d.writable() => Some(format!("'{}' is over it", o.id)),
        _ => None,
    }
}

fn busy(d: &Drive) -> String {
    format!("block device is in use by block job: {}", d.busy.unwrap_or("none"))
}
/// Without what a compiler may tell of two that are the same one.
pub fn same(a: &Arc<dyn Node>, b: &Arc<dyn Node>) -> bool {
    std::ptr::addr_eq(Arc::as_ptr(a), Arc::as_ptr(b))
}
/// It and those behind it, the first one first.
pub fn chain(node: &Arc<dyn Node>) -> Vec<Arc<dyn Node>> {
    std::iter::successors(Some(node.clone()), |n| n.backing()).collect()
}
pub const LATE: &str = "the drive does not end what it has under way";
/// How long what is under way may take to end when a drive has to be quiet.
pub const QUIET: Duration = Duration::from_secs(30);

fn is_node(d: &Drive, node: &Arc<dyn Node>) -> bool {
    d.node.as_ref().is_some_and(|n| same(n, node))
}
const NOTHING: &str = "there is nothing in it";
/// All of them, in the order in which they were asked for, and whether the machine goes on.
pub struct Drives(Mutex<Vec<Drive>>, AtomicBool, Groups, Mutex<away::Where>);
impl Default for Drives {
    fn default() -> Self {
        Drives(Mutex::default(), AtomicBool::new(false), Groups::new(Clock::real()), Mutex::default())
    }
}

struct Had {
    node: Option<Arc<dyn Node>>,
    file: String,
    is: Option<String>,
    over: Vec<String>,
}
/// How a drive was before it was given another node.
pub struct Before {
    id: String,
    /// It has no name of its own: what it had.
    had: Option<Had>,
    /// It has, and its device went to this one.
    to: String,
}

/// What `-drive` asks for by itself, with the drive that it is for. The rest have to come with `-device`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Alone {
    Virtio(String),
    /// Which of the flashes of the board, if it says so.
    Flash(Option<u64>, String),
}

fn on(v: &Values, key: &str, others: On) -> Result<On, String> {
    match v.get(key) {
        None => Ok(others),
        Some("report") => Ok(On::Say),
        Some("ignore") => Ok(On::Pass),
        Some("stop") => Ok(On::Stop),
        Some("enospc") => Ok(On::StopIfFull),
        Some(other) => Err(format!("'{other}' invalid {} error action", if key == "werror" { "write" } else { "read" })),
    }
}

impl Before {
    pub fn id(&self) -> &str {
        &self.id
    }
    /// Who has the device since then.
    pub fn holder(&self) -> &str {
        if self.to.is_empty() { &self.id } else { &self.to }
    }
    /// The node that nobody has a name for any more.
    pub fn left(&self) -> Option<&Arc<dyn Node>> {
        self.had.as_ref()?.node.as_ref()
    }
}
impl Drive {
    /// One that is called by its node, and that nobody has.
    fn new(id: &str, file: &str, cache: Cache, node: impl Into<Option<Arc<dyn Node>>>, setup: Setup) -> Drive {
        let [id, file] = [id, file].map(String::from);
        Drive { id, file, cache, node: node.into(), setup, disk: None, of: None, asked: None, is: None, busy: None, shared: [0; 2], holds: 0, front: None, group: None, limited: None, flash: false, seat: None, how: None, named: true, over: Vec::new(), early: away::Early::No, own: None }
    }
    /// What its device asks: what is before its node, or the node, and before that whoever holds it back.
    fn seen(&mut self) -> Option<Arc<dyn Node>> {
        let Some(below) = self.front.clone().or_else(|| self.node.clone()) else {
            self.limited = None;
            return None;
        };
        self.limited = self.group.as_ref().map(|g| {
            let seat = limits::Disk::new();
            seat.join(g);
            Arc::new(Limited::new(below.clone(), seat))
        });
        match &self.limited {
            Some(l) => Some(l.clone()),
            None => Some(below),
        }
    }
    fn writable(&self) -> bool {
        self.node.as_ref().is_some_and(|n| n.writable())
    }
    /// It has one, or one is being made for it.
    fn has_device(&self) -> bool {
        self.disk.is_some() || self.of.is_some() || self.flash
    }
    fn show(&mut self) {
        let seen = self.seen();
        if let Some(disk) = &self.disk {
            disk.replace(seen);
        }
    }
}

/// The device of one goes to another, with those who hold it.
fn hand(all: &mut [Drive], from: &str, to: &str) {
    let Some(d) = all.iter_mut().find(|d| d.id == from) else { return };
    let (disk, of, asked, holds, group) = (d.disk.take(), d.of.take(), d.asked.take(), std::mem::take(&mut d.holds), d.group.take());
    (d.front, d.limited) = (None, None);
    let Some(d) = all.iter_mut().find(|d| d.id == to) else { return };
    (d.disk, d.of, d.asked, d.holds, d.group) = (disk, of, asked, d.holds + holds, group);
    d.show();
}

impl Drives {
    fn all(&self) -> MutexGuard<'_, Vec<Drive>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether it is for the controller of IDE or SATA that the machine has: then its place says its name, and it is opened with `open_as`.
    pub fn is_ide(v: &Values) -> bool {
        matches!(v.get("if"), None | Some("ide"))
    }
    pub fn is_cd(v: &Values) -> Result<bool, String> {
        match v.get("media") {
            None | Some("disk") => Ok(false),
            Some("cdrom") => Ok(true),
            Some(other) => Err(format!("'{other}' invalid media")),
        }
    }
    pub fn open(&self, v: &Values) -> Result<Option<Alone>, String> {
        let bus = match v.get("if") {
            Some(bus @ ("none" | "virtio" | "pflash")) => bus,
            other => return Err(format!("unsupported bus type '{}'", other.unwrap_or("ide"))),
        };
        if let Some((other, _)) = v.0.iter().find(|(k, _)| matches!(k.as_str(), "index" | "bus")) {
            return Err(format!("'{other}' is only for if=ide"));
        }
        let unit = match v.get("unit") {
            None => None,
            Some(n) if bus == "pflash" => Some(n.parse().map_err(|_| "Parameter 'unit' expects a number")?),
            Some(_) => return Err("unit is only for if=pflash".into()),
        };
        let id = self.open_as(v, |n| format!("{bus}{n}"))?;
        Ok(match bus {
            "virtio" => Some(Alone::Virtio(id)),
            "pflash" => Some(Alone::Flash(unit, id)),
            _ => None,
        })
    }
    /// `name` is the one that it has if it says none, with how many there are.
    pub fn open_as(&self, v: &Values, name: impl Fn(usize) -> String) -> Result<String, String> {
        // What is of no drive is of its image, which says so if it is of nobody.
        let (v, rest) = v.apart("drive");
        let v = &v;
        let cd = Self::is_cd(v)?;
        let file = v.get("file").unwrap_or_default();
        let named = !file.is_empty();
        let empty = !named && !rest.iter().any(|(k, _)| k == "driver" || k.starts_with("file."));
        if empty && let Some((key, _)) = rest.first() {
            return Err(format!("'{key}' is of an image, and this drive has none"));
        }
        let read_only = v.yes("readonly")?.or(v.yes("read-only")?).unwrap_or(cd);
        let cache = match v.get("cache") {
            None => Cache::default(),
            Some(c) => Cache::parse(c).ok_or_else(|| format!("invalid cache option '{c}'"))?,
        };
        let unmap = match v.get("discard") {
            None | Some("off" | "ignore") => false,
            Some("on" | "unmap") => true,
            Some(_) => return Err("invalid discard option".into()),
        };
        // Each drive is read and written in the best way that there is here for it: a person may say one, and what the guest sees is the same.
        if let Some(way) = v.get("aio")
            && !matches!(way, "threads" | "native" | "io_uring")
        {
            return Err("invalid aio option".into());
        }
        let own = Setup::default();
        let setup = Setup { read_error: on(v, "rerror", own.read_error)?, write_error: on(v, "werror", own.write_error)?, ..own };
        let mut all = self.all();
        let id = v.get("id").map_or_else(|| name(all.iter().filter(|d| !d.named).count()), String::from);
        if all.iter().any(|d| d.id == id) {
            return Err(format!("Duplicate ID '{id}' for drive"));
        }
        let values = limits_of(v)?;
        if empty {
            all.push(Drive { named: false, ..Drive::new(&id, "", cache, None, setup) });
            drop(all);
            return match self.hold_back(&id, v.get("throttling.group").or(v.get("group")), &values) {
                Ok(()) => Ok(id),
                Err(why) => {
                    self.all().retain(|d| d.id != id);
                    Err(why)
                }
            };
        }
        let access = Access { write: !read_only, unmap, cache, said: true, ..Access::default() };
        let want = Want { format: v.get("format").map(String::from), access, backing: true, data: true, ..Want::default() };
        let mut more = Flat::new();
        for key in ["key-secret", "encrypt.format", "encrypt.key-secret"] {
            if let Some(value) = v.get(key) {
                more.set(key, value);
            }
        }
        for (key, value) in &rest {
            more.set(key, value.as_str());
        }
        // Its node has a name too, so that others can be put over it, or in its place.
        let name = match v.get("node-name") {
            None => made_up(&all),
            Some(n) if !is_identifier(n) => return Err(format!("Invalid node-name: '{n}'")),
            Some(n) if n == id || all.iter().any(|d| d.id == n) => return Err(format!("node-name={n} is conflicting with the name of another")),
            Some(n) => n.to_string(),
        };
        let how = (if named { How::With(file.into(), more) } else { How::Options(more) }, want);
        let node = self.open_one(&all, &name, &how, &[])?;
        let file = node.file().name().to_string();
        let file = if named { v.get("file").unwrap_or_default() } else { &file };
        all.push(Drive { own: Some(true), how: Some(how), ..Drive::new(&name, file, cache, node.clone(), setup) });
        all.push(Drive { named: false, is: Some(name.clone()), over: vec![name.clone()], ..Drive::new(&id, file, cache, node, setup) });
        drop(all);
        if let Err(why) = self.hold_back(&id, v.get("throttling.group").or(v.get("group")), &values) {
            self.all().retain(|d| d.id != id && d.id != name);
            return Err(why);
        }
        Ok(id)
    }
    /// A drive with nothing in it and without a name, for a CD that was given none.
    pub fn empty(&self) -> usize {
        let mut all = self.all();
        all.push(Drive { named: false, ..Drive::new("", "", Cache::default(), None, Setup::default()) });
        all.len() - 1
    }

    /// Whether a device of this kind may have it, and then it has it: which one it is in the list.
    pub fn take(&self, id: &str, kind: &str, needs: Needs) -> Result<usize, String> {
        let mut all = self.all();
        let n = all.iter().position(|d| !d.id.is_empty() && d.id == id).ok_or_else(|| format!("Property '{kind}.drive' can't find value '{id}'"))?;
        let d = &all[n];
        if d.has_device() {
            return Err(format!("Drive '{id}' is already in use by another device"));
        }
        match &d.node {
            None if needs == Needs::Disk => return Err("Device needs media, but drive is empty".into()),
            Some(node) if needs == Needs::Disk && !node.writable() => return Err("Block node is read-only".into()),
            _ => {}
        }
        if all[n].writable() && let Some(why) = why_in_use(&all, id) {
            return Err(format!("Drive '{id}' is in use: {why}"));
        }
        let d = &mut all[n];
        d.of = Some(Of { name: String::new(), cd: needs == Needs::Cd });
        Ok(n)
    }
    /// Which device has it, if it is one of those that say so.
    pub fn of(&self, id: &str) -> Option<Of> {
        let all = self.all();
        all.iter().find(|d| d.asked.as_deref() == Some(id)).or_else(|| all.iter().find(|d| d.id == id))?.of.clone()
    }
    /// The name with which the device that is there asks for its drive, if it is one of those that say so.
    pub fn at(&self, path: &str) -> Option<String> {
        self.all().iter().find(|d| d.of.as_ref().is_some_and(|o| o.path() == path))?.asked.clone()
    }
    /// What its device says of the errors, over what the drive says.
    pub fn errors(&self, n: usize, v: &Values) -> Result<(), String> {
        if let Some(d) = self.all().get_mut(n) {
            d.setup = Setup { read_error: on(v, "rerror", d.setup.read_error)?, write_error: on(v, "werror", d.setup.write_error)?, ..d.setup };
        }
        Ok(())
    }
    /// Its first sector, and how many there are. Nothing if it cannot be read: whoever starts from it will say so.
    pub fn begins(&self, n: usize) -> Option<([u8; 512], u64)> {
        let node = self.all().get(n)?.node.clone()?;
        let mut first = [0; 512];
        node.read(0, &mut first).ok()?;
        Some((first, node.len() / 512))
    }
    /// What is written goes through to the drive before it is said to be done.
    pub fn goes_through(&self, n: usize) -> bool {
        self.all().get(n).is_some_and(|d| matches!(d.cache, Cache::Writethrough | Cache::Directsync))
    }
    /// A controller asks these drives from now on. Nothing is done until `go`.
    pub fn join_all(&self, which: Vec<Joined>, machine: &Arc<Machine>, slot: &Arc<Slot>, told: impl Fn(&str, &Trouble) + Clone + Send + Sync + 'static) -> Result<(), String> {
        let mut all = self.all();
        let mut places = Vec::new();
        for j in which {
            let Some(d) = all.get_mut(j.drive) else { continue };
            let (name, told) = (d.id.clone(), told.clone());
            let disk = Disk::new(d.seen(), d.setup, Box::new(move |t| told(&name, t))).map_err(|e| e.to_string())?;
            disk.hold(Duration::ZERO);
            (d.disk, d.of) = (Some(Arc::new(disk)), Some(j.of));
            // One without a name cannot be asked for by it.
            d.asked = (!d.id.is_empty()).then(|| d.id.clone());
            places.push((j.place, j.drive));
        }
        let disks = places.iter().filter_map(|(place, n)| Some((*place, all.get(*n)?.disk.as_deref()?)));
        Disk::join_all(disks, machine, slot);
        Ok(())
    }

    /// One with a name, for a device or for another over it. `tree` is what `blockdev-add` takes, already looked at.
    pub fn add(&self, tree: &Object) -> Result<(), String> {
        let id = tree.get("node-name").and_then(Json::text).ok_or("'node-name' must be specified for the root node")?;
        let mut over = Vec::new();
        others(tree, &mut over);
        // What stands before a disk may be put over one that a device has, and then the device goes to it. What looks at that moment only reads.
        let filter = matches!(tree.get("driver").and_then(Json::text), Some("copy-before-write" | "snapshot-access"));
        let below = tree.get("file").and_then(Json::text).filter(|_| filter);
        let may = |all: &[Drive]| -> Result<(), String> {
            if all.iter().any(|d| d.id == id) {
                return Err(format!("Duplicate nodes with node-name='{id}'"));
            }
            over.iter().find_map(|n| Some((n, if below == Some(n) { why_busy(all, n)? } else { why_in_use(all, n)? }))).map_or(Ok(()), |(n, why)| Err(format!("Node '{n}' is in use: {why}")))
        };
        let names = {
            let all = self.all();
            may(&all)?;
            Names(all.iter().filter_map(|d| Some((d.id.clone(), d.node.clone()?))).collect())
        };
        let access = Access { write: true, said: true, ..Access::default() };
        let want = Want { access, backing: true, data: true, names: Arc::new(names), ..Want::default() };
        let mut how = (How::Options(Flat::of_tree(tree).map_err(|e| e.to_string())?), want);
        let node = if self.are_here() {
            // A file may keep whoever opens it waiting, and the others go on meanwhile.
            self.open_one(&[], id, &how, &over)?
        } else {
            self.open_one(&self.all(), id, &how, &over)?
        };
        // Those that it is over would not go while it is there.
        how.1.names = Arc::default();
        let mut all = self.all();
        may(&all)?;
        let cache = |key: &str| tree.get("cache").and_then(|c| c.get(key)) == Some(&Json::Bool(true));
        let cache = match (cache("no-flush"), cache("direct")) {
            (true, _) => Cache::Unsafe,
            (_, true) => Cache::None,
            _ => Cache::Writeback,
        };
        let file = node.file().name().to_string();
        all.push(Drive { over, how: Some(how), ..Drive::new(id, &file, cache, node, Setup::default()) });
        Ok(())
    }
    /// Whether another may have this name.
    pub fn may_be(&self, name: &str) -> Result<(), String> {
        if !is_identifier(name) {
            return Err(format!("Invalid node-name: '{name}'"));
        }
        if self.all().iter().any(|d| d.id == name) { Err(format!("Duplicate nodes with node-name='{name}'")) } else { Ok(()) }
    }
    /// For an order that takes a file: opened as `like` is, with this name or one that is made up. It is kept until `settle`.
    pub fn bring(&self, name: Option<&str>, file: &str, format: &str, like: &str, backing: bool) -> Result<String, String> {
        let (cache, setup) = self.all().iter().find(|d| d.id == like).map(|d| (d.cache, d.setup)).unwrap_or_default();
        let access = Access { write: true, unmap: true, cache, said: true, ..Access::default() };
        let want = Want { format: Some(format.into()), access, backing, data: true, ..Want::default() };
        self.must_be_here()?;
        let how = (How::Name(file.into()), want);
        let node = self.open_one(&[], "", &how, &[])?;
        let mut all = self.all();
        let name = match name {
            Some(n) if all.iter().any(|d| d.id == n) => return Err(format!("Duplicate nodes with node-name='{n}'")),
            Some(n) => n.to_string(),
            None => made_up(&all),
        };
        all.push(Drive { own: Some(false), how: Some(how), ..Drive::new(&name, file, cache, node, setup) });
        Ok(name)
    }
    /// The order that brought it has ended with it.
    pub fn settle(&self, id: &str) {
        if let Some(d) = self.all().iter_mut().find(|d| d.id == id && d.own.is_some()) {
            d.own = Some(true);
        }
        self.tidy();
    }
    /// Those that an order brought and nobody has any more go.
    pub fn tidy(&self) {
        let mut gone = Vec::new();
        {
            let mut all = self.all();
            let kept = |all: &[Drive], d: &Drive| {
                let used = d.has_device() || d.busy.is_some() || d.shared[0] > 0;
                used || all.iter().any(|o| o.id != d.id && (o.over.contains(&d.id) || o.is.as_ref() == Some(&d.id) || o.node.as_ref().is_some_and(|n| chain(n).iter().any(|n| is_node(d, n)))))
            };
            while let Some(at) = all.iter().position(|d| d.own == Some(true) && !kept(&all, d)) {
                gone.push(all.remove(at));
            }
        }
        for d in gone {
            if self.forget(&d.id) {
                continue;
            }
            if let Some(node) = d.node.filter(|n| n.writable()) && let Err(e) = node.close() {
                tell!("{} is not closed well: {e}", d.file);
            }
        }
    }
    fn remove(&self, id: &str) -> Result<(), String> {
        let mut all = self.all();
        let at = all.iter().position(|d| d.named && d.id == id).ok_or_else(|| format!("Failed to find node with node-name='{id}'"))?;
        let above = all.iter().any(|o| o.over.iter().any(|n| n == id));
        if above || all[at].has_device() || all[at].busy.is_some() || all[at].shared[0] > 0 {
            return Err(format!("Node {id} is in use"));
        }
        let d = all.remove(at);
        drop(all);
        if self.forget(id) {
            return Ok(());
        }
        d.node.filter(|n| n.writable()).map_or(Ok(()), |n| n.close().map_err(|e| e.to_string()))
    }
    /// Takes a drive away also from the device that has it, which is left with nothing in it: `drive_del`. `path`: where that device is. If that device
    /// spoke of it by a name, it gives that name and the one by which it has to do so from now on, that no other drive can have.
    pub fn take_away(&self, id: &str, path: &str) -> Result<Option<(String, String)>, String> {
        let mut speaks = None;
        {
            let mut all = self.all();
            let at = all.iter().position(|d| !d.id.is_empty() && d.id == id).ok_or_else(|| format!("Device '{id}' not found"))?;
            let d = &mut all[at];
            if d.named {
                return Err(format!("'{id}' is a node, which blockdev-del takes away"));
            }
            if d.busy.is_some() || d.shared[0] > 0 || d.holds > 0 || d.front.is_some() || d.flash {
                return Err(format!("Node {id} is in use"));
            }
            if d.has_device() {
                // Each write would stop the machine again, and it could never go on.
                if d.setup.write_error == On::Stop || d.setup.read_error == On::Stop {
                    return Err(format!("the device of '{id}' stops the machine with any error, and it would find nothing but errors"));
                }
                // Its device stays, and what it was called is free for another.
                d.of.get_or_insert_with(|| Of { name: path.into(), cd: false });
                (d.node, d.is, d.group) = (None, None, None);
                (d.id, d.file, d.over) = Default::default();
                d.show();
                if let Some(was) = d.asked.take() {
                    // An `id` has no spaces.
                    let now = (1..).map(|n| format!("{was} (taken away {n})")).find(|now| !all.iter().any(|d| d.asked.as_ref() == Some(now)));
                    all[at].asked.clone_from(&now);
                    speaks = now.map(|now| (was, now));
                }
            } else {
                all.remove(at);
            }
        }
        // Its node goes if it was made for it.
        self.tidy();
        Ok(speaks)
    }
    /// The name of the drive and that of its node, as the events tell them.
    pub fn names(&self, id: &str) -> [Option<String>; 2] {
        let all = self.all();
        match all.iter().find(|d| d.asked.as_deref() == Some(id)) {
            Some(d) if d.named => [None, Some(d.id.clone())],
            Some(d) => [Some(d.id.clone()), d.is.clone()],
            None => [Some(id.into()), None],
        }
    }

    /// The one that a person calls so: by its device, or by the name of its node.
    pub fn find(&self, name: &str) -> Option<String> {
        let all = self.all();
        all.iter().find(|d| d.is.as_deref() == Some(name)).or_else(|| all.iter().find(|d| d.id == name)).map(|d| d.id.clone())
    }
    /// Only by the name of its node.
    pub fn with_node(&self, name: &str) -> Option<String> {
        self.all().iter().find(|d| d.is.as_deref() == Some(name) || d.named && d.id == name).map(|d| d.id.clone())
    }
    /// The name that a work with it has if nobody gives one: only of those that are not called by their node.
    pub fn name_of_work(&self, id: &str) -> String {
        self.all().iter().find(|d| d.id == id && !d.named).map(|d| d.id.clone()).unwrap_or_default()
    }
    pub fn node(&self, id: &str) -> Option<Arc<dyn Node>> {
        self.all().iter().find(|d| d.id == id)?.node.clone()
    }
    /// For a work, that has it alone until it gives it back. `target`: it will write in it, so no device may have it.
    pub fn lend(&self, id: &str, work: &'static str, target: bool) -> Result<Arc<dyn Node>, String> {
        self.must_be_here()?;
        let mut all = self.all();
        let Some(at) = all.iter().position(|d| d.id == id) else { return Err(format!("Failed to find node with node-name='{id}'")) };
        if all[at].busy.is_some() {
            return Err(format!("Node '{id}' is busy: {}", busy(&all[at])));
        }
        if all[at].flash {
            return Err(format!("Node '{id}' is in use: a flash has it"));
        }
        // It would not know of what they write.
        if all[at].shared[1] > 0 {
            return Err(format!("Node '{id}' is in use: an export writes in it"));
        }
        if let Some(above) = all.iter().find(|d| d.over.iter().any(|n| n == id)) {
            return Err(format!("Node '{id}' is in use: '{}' is over it", above.id));
        }
        if target && all[at].has_device() {
            return Err(format!("Node '{id}' is in use: a device has it"));
        }
        let node = all[at].node.clone().ok_or_else(|| format!("Node '{id}': {NOTHING}"))?;
        all[at].busy = Some(work);
        Ok(node)
    }
    pub fn give_back(&self, id: &str) {
        if let Some(d) = self.all().iter_mut().find(|d| d.id == id) {
            d.busy = None;
        }
    }
    /// For somebody outside, beside whoever has it.
    pub fn share(&self, id: &str, write: bool) -> Result<Arc<dyn Node>, String> {
        let mut all = self.all();
        if !self.are_here() {
            return self.share_early(&mut all, id, write);
        }
        let d = all.iter_mut().find(|d| d.id == id).ok_or_else(|| format!("Failed to find node with node-name='{id}'"))?;
        let node = d.node.clone().ok_or_else(|| format!("Node '{id}': {NOTHING}"))?;
        if write && !node.writable() {
            return Err("Cannot export read-only node as writable".into());
        }
        if write && d.busy.is_some() {
            return Err(format!("Node '{id}' is busy: {}", busy(d)));
        }
        d.shared[0] += 1;
        d.shared[1] += u32::from(write);
        Ok(node)
    }
    pub fn unshare(&self, id: &str, write: bool) {
        if self.unshare_early(id, write) {
            return;
        }
        if let Some(d) = self.all().iter_mut().find(|d| d.id == id) {
            d.shared[0] = d.shared[0].saturating_sub(1);
            d.shared[1] = d.shared[1].saturating_sub(u32::from(write));
        }
    }
    /// Nothing new of its device begins until `loud`, and nothing is under way. No: it did not end in time, and it goes on as before.
    pub fn quiet(&self, id: &str, most: Duration) -> bool {
        let (disk, limited) = {
            let mut all = self.all();
            let Some(d) = all.iter_mut().find(|d| d.id == id) else { return true };
            d.holds += 1;
            (d.disk.clone(), d.limited.clone())
        };
        // What is held back goes on at once: it is not the drive that is slow.
        let _free = limited.as_ref().map(|l| l.disk().drain());
        // Without the lock: the others go on being asked.
        let quiet = disk.is_none_or(|d| d.hold(most));
        if !quiet {
            self.loud(id);
        }
        quiet
    }
    pub fn loud(&self, id: &str) {
        let mut all = self.all();
        let Some(d) = all.iter_mut().find(|d| d.id == id) else { return };
        d.holds = d.holds.saturating_sub(1);
        if let Some(disk) = d.disk.as_ref().filter(|_| d.holds == 0 && self.1.load(SeqCst)) {
            disk.go();
        }
    }
    /// Whether all that is written in it goes through its node, or can.
    pub fn has_way(&self, id: &str) -> Result<(), String> {
        if self.all().iter().any(|d| d.id == id && d.flash) { Err(format!("Node '{id}' is in use: a flash has it")) } else { Ok(()) }
    }
    /// Whether there is a shorter way to its file is another now. It has to be quiet.
    pub fn look_again(&self, id: &str) {
        if let Some(d) = self.all().iter_mut().find(|d| d.id == id) {
            d.show();
        }
    }
    pub fn look_again_at(&self, node: &Arc<dyn Node>) {
        self.all().iter_mut().filter(|d| is_node(d, node)).for_each(Drive::show);
    }
    /// What its device asks from now on in place of its node: something that stands before it, or the node itself again. It has to be quiet.
    pub fn put_before(&self, id: &str, node: Option<Arc<dyn Node>>) {
        if let Some(d) = self.all().iter_mut().find(|d| d.id == id) {
            d.front = node;
            d.show();
        }
    }
    /// Its device has this other node from now on. It has to be quiet. One that is called by its node stays as it was, without the device.
    pub fn pass(&self, id: &str, node: &Arc<dyn Node>) -> Before {
        let mut all = self.all();
        let known = all.iter().find(|d| d.named && is_node(d, node)).map(|d| d.id.clone());
        let file = node.file().name().to_string();
        let mut before = Before { id: id.into(), had: None, to: String::new() };
        let Some(at) = all.iter().position(|d| d.id == id) else { return before };
        if !all[at].named {
            let d = &mut all[at];
            let over = known.iter().cloned().collect();
            before.had = Some(Had {
                node: d.node.replace(node.clone()),
                file: std::mem::replace(&mut d.file, file),
                is: std::mem::replace(&mut d.is, known),
                over: std::mem::replace(&mut d.over, over),
            });
            d.front = None;
            d.show();
            return before;
        }
        let to = known.unwrap_or_else(|| {
            let name = made_up(&all);
            let (cache, setup) = (all[at].cache, all[at].setup);
            all.push(Drive { own: Some(true), ..Drive::new(&name, &file, cache, node.clone(), setup) });
            name
        });
        hand(&mut all, id, &to);
        before.to = to;
        before
    }
    /// The device that asks for `asked` goes to another disk, with whoever holds it back.
    pub fn change(&self, asked: &str, to: &str) -> Result<(), String> {
        self.must_be_here()?;
        let lost = |name: &str| format!("Cannot find device='{name}' nor node-name='{name}'");
        let (id, node) = {
            let all = self.all();
            let from = all.iter().find(|d| d.asked.as_deref() == Some(asked)).ok_or_else(|| lost(asked))?;
            let new = all.iter().find(|d| d.id == to).ok_or_else(|| lost(to))?;
            let node = new.node.clone().ok_or_else(|| format!("Node '{to}': {NOTHING}"))?;
            if is_node(from, &node) {
                return Ok(());
            }
            if from.busy.is_some() {
                return Err(format!("Node '{}' is busy: {}", from.id, busy(from)));
            }
            if let Some(why) = why_busy(&all, to) {
                return Err(format!("Node '{to}' is in use: {why}"));
            }
            // What the device has now may be over it, or beside it.
            let other = |d: &&Drive| d.id != from.id && (d.id == to || d.is.as_deref() == Some(to)) && d.has_device();
            if all.iter().any(|d| other(&d)) {
                return Err(format!("Node '{to}' is in use: a device has it"));
            }
            if from.writable() && !node.writable() {
                return Err(format!("Node '{to}' is only read"));
            }
            (from.id.clone(), node)
        };
        if !self.quiet(&id, QUIET) {
            return Err(LATE.into());
        }
        let before = self.pass(&id, &node);
        self.loud(before.holder());
        self.tidy();
        Ok(())
    }
    /// As if `pass` had not been.
    pub fn pass_back(&self, before: Before) {
        let mut all = self.all();
        match before.had {
            None if before.to.is_empty() => {}
            None => hand(&mut all, &before.to, &before.id),
            Some(had) => {
                let Some(d) = all.iter_mut().find(|d| d.id == before.id) else { return };
                (d.node, d.file, d.is, d.over) = (had.node, had.file, had.is, had.over);
                d.show();
            }
        }
    }
    /// It is over this one too, or not any more.
    pub fn is_over(&self, id: &str, below: &str, over: bool) {
        if let Some(d) = self.all().iter_mut().find(|d| d.id == id) {
            d.over.retain(|n| n != below);
            if over {
                d.over.push(below.into());
            }
        }
    }
    /// Those that were in its chain and are not in it now can be used by others.
    pub fn let_go(&self, id: &str, was: &[Arc<dyn Node>]) {
        let mut all = self.all();
        let Some(at) = all.iter().position(|d| d.id == id) else { return };
        let now = all[at].node.as_ref().map(chain).unwrap_or_default();
        let gone: Vec<String> = all.iter().filter(|d| d.named && was.iter().any(|n| is_node(d, n)) && !now.iter().any(|n| is_node(d, n))).map(|d| d.id.clone()).collect();
        all[at].over.retain(|n| !gone.contains(n));
        // What is behind now may have been behind one of those.
        let named: Vec<String> = all.iter().filter(|d| d.named && d.id != id && now.iter().any(|n| is_node(d, n))).map(|d| d.id.clone()).collect();
        for name in named {
            if !all[at].over.contains(&name) {
                all[at].over.push(name);
            }
        }
    }
    /// How fast it may go. With all at 0 it leaves its group. The last who says decides for all of the same group.
    fn hold_back(&self, id: &str, group: Option<&str>, values: &[(String, i64)]) -> Result<(), String> {
        let mut config = Config::default();
        config.apply(values).and_then(|()| config.check()).map_err(|e| e.to_string())?;
        let mut all = self.all();
        let d = all.iter_mut().find(|d| d.id == id).ok_or_else(|| format!("Failed to find node with node-name='{id}'"))?;
        let group = if config.is_limited() {
            let group = self.2.named(group.unwrap_or(id));
            group.change(|c| {
                *c = config;
                Ok(())
            })
            .map_err(|e| e.to_string())?;
            Some(group)
        } else {
            None
        };
        // What waits in the old one goes out when it is left.
        let old = d.limited.take();
        d.group = group;
        d.show();
        if let Some(old) = old {
            old.disk().leave();
        }
        Ok(())
    }

    /// The size of a disk that nobody else uses, which its device is told.
    fn resize(&self, id: &str, size: u64) -> Result<(), String> {
        let node = self.lend(id, "resize", false)?;
        let done = if self.quiet(id, QUIET) {
            let done = node.resize(size, Preallocation::Off).map_err(|e| e.to_string());
            if let Some(disk) = self.all().iter().find(|d| d.id == id).and_then(|d| d.disk.clone()) {
                disk.resized();
            }
            self.loud(id);
            done
        } else {
            Err(LATE.into())
        };
        self.give_back(id);
        done
    }

    /// Whether a device may have it.
    pub fn is_free(&self, id: &str) -> Result<(), String> {
        let all = self.all();
        match all.iter().find(|d| d.id == id) {
            None => Err(format!("Property 'virtio-blk-device.drive' can't find value '{id}'")),
            Some(d) if d.has_device() => Err(format!("Drive '{id}' is already in use by another block device")),
            Some(d) if d.node.is_none() => Err("Device needs media, but drive is empty".into()),
            Some(d) if d.writable() && let Some(why) = why_in_use(&all, id) => Err(format!("Drive '{id}' is in use: {why}")),
            Some(_) => Ok(()),
        }
    }
    /// For a flash, that has it from now on.
    pub fn flash(&self, id: &str) -> Result<Seat, String> {
        let mut all = self.all();
        let d = all.iter().find(|d| d.id == id).ok_or_else(|| format!("Property 'cfi.pflash01.drive' can't find value '{id}'"))?;
        if d.has_device() {
            return Err(format!("Drive '{id}' is already in use by another block device"));
        }
        let mut node = d.node.clone().ok_or("Device needs media, but drive is empty")?;
        if !node.writable() && !self.are_here() {
            // The machine is made with what the program has, also before its drives are here.
            let its = d.is.clone().unwrap_or_else(|| id.into());
            node = self.to_read(&all, &its)?;
        }
        let seat = seat(node);
        if let Some(d) = all.iter_mut().find(|d| d.id == id) {
            (d.flash, d.seat) = (true, Some(seat.clone()));
        }
        Ok(seat)
    }
    /// Its device asks this drive from now on. Nothing is done until `go`.
    pub fn join(&self, id: &str, machine: &Arc<Machine>, slot: &Arc<Slot>, told: impl Fn(&str, &Trouble) + Send + Sync + 'static) -> Result<(), String> {
        self.is_free(id)?;
        let mut all = self.all();
        let Some(d) = all.iter_mut().find(|d| d.id == id) else { return Ok(()) };
        let name = d.id.clone();
        let told: Told = Box::new(move |t| told(&name, t));
        let disk = Disk::new(d.seen(), d.setup, told).map_err(|e| e.to_string())?;
        disk.hold(Duration::ZERO);
        disk.join(machine, slot);
        (d.disk, d.asked) = (Some(Arc::new(disk)), Some(d.id.clone()));
        Ok(())
    }

    /// The ends of the requests of the drive that a device asked for by this name, for the thread that hears its bells.
    pub fn ends(&self, id: &str) -> Option<Ends> {
        self.all().iter().find(|d| d.asked.as_deref() == Some(id))?.disk.as_ref()?.hear()
    }

    /// Its device has gone. True if the drive is free: false while something that it had asked for is under way, and it has to be asked again.
    pub fn leave(&self, id: &str) -> bool {
        let mut all = self.all();
        // It may have gone to another node since it was asked for.
        let Some(at) = all.iter().position(|d| d.asked.as_deref() == Some(id)) else { return true };
        let d = &mut all[at];
        if d.disk.as_ref().is_some_and(|k| !k.hold(Duration::ZERO)) {
            return false;
        }
        (d.disk, d.asked) = (None, None);
        if d.id.is_empty() {
            // It was taken away from this device before, and there is nobody else.
            all.remove(at);
        }
        true
    }

    pub fn go(&self) {
        let all = self.all();
        self.1.store(true, SeqCst);
        all.iter().filter(|d| d.holds == 0).filter_map(|d| d.disk.as_ref()).for_each(|d| d.go());
    }
    /// What was kept by an error is done again.
    pub fn again(&self) {
        self.all().iter().filter_map(|d| d.disk.as_ref()).for_each(|d| d.again());
    }
    /// With the processors stopped: nothing new begins. The names of those that did not end what they had under way.
    pub fn hold(&self, most: Duration) -> Vec<String> {
        let all = self.all();
        self.1.store(false, SeqCst);
        let limited: Vec<_> = all.iter().filter_map(|d| d.limited.clone()).collect();
        let _free: Vec<_> = limited.iter().map(|l| l.disk().drain()).collect();
        all.iter().filter(|d| d.disk.as_ref().is_some_and(|k| !k.hold(most))).map(|d| d.id.clone()).collect()
    }
    /// With nothing under way: what the images have is on their drives.
    pub fn flush(&self) -> Result<(), String> {
        self.all().iter().filter_map(|d| Some((d, d.node.as_ref().filter(|n| n.writable())?))).try_for_each(|(d, n)| n.flush().map_err(|e| format!("the drive {}: {e}", d.id)))
    }
    /// Before the program ends: everything is in the images.
    pub fn close(&self) {
        for late in self.hold(Duration::from_secs(30)) {
            tell!("the drive {late} does not end what it had under way");
        }
        if !self.are_here() {
            // They are of the other computer.
            return;
        }
        // First those that are over others. One that came to the node of another leaves it to that one.
        for d in self.all().iter().rev().filter(|d| d.is.is_none()) {
            if let Some(node) = d.node.as_ref().filter(|n| n.writable()) && let Err(e) = node.flush().and_then(|()| node.close()) {
                tell!("the drive {}: {e}", d.id);
            }
        }
    }
}

/// Those of a line, which may say each one in two ways.
fn limits_of(v: &Values) -> Result<Vec<(String, i64)>, String> {
    let mut out = Vec::new();
    if v.get("group").is_some() && v.get("throttling.group").is_some() {
        return Err("'throttling.group' and its alias 'group' can't be used at the same time".into());
    }
    for (old, new) in limits_of_old() {
        let long = format!("throttling.{new}");
        // The lengths have no other name here.
        let short = v.get(&old).filter(|_| !old.ends_with("_length"));
        let (name, text) = match (v.get(&long), short) {
            (Some(_), Some(_)) => return Err(format!("'{long}' and its alias '{old}' can't be used at the same time")),
            (Some(t), None) => (&long, t),
            (None, Some(t)) => (&old, t),
            (None, None) => continue,
        };
        out.push((new, text.parse::<i64>().map_err(|_| format!("Parameter '{name}' expects a number"))?));
    }
    Ok(out)
}

impl Drive {
    /// What there is in it.
    fn told(&self, here: bool) -> Result<Option<Object>, String> {
        let Some(node) = &self.node else { return Ok(None) };
        let image = if here {
            info::image(&**node).map_err(|e| e.to_string())?
        } else {
            // Another computer writes in it: this is all that is known of it here.
            Object::new().with("filename", self.file.as_str()).with("format", node.format()).with("virtual-size", node.len())
        };
        let depth = std::iter::successors(node.backing(), |n| n.backing()).count() as u64;
        let mut out = Object::new()
            .with("file", self.file.as_str())
            .with("ro", !node.writable())
            .with("drv", node.format())
            .with("backing_file_depth", depth)
            .with("active", true)
            .with("encrypted", image.has("encrypted"))
            .with("detect_zeroes", "off")
            .with("write_threshold", 0);
        if self.named {
            out.set("node-name", self.id.as_str().into());
        } else if let Some(is) = &self.is {
            out.set("node-name", is.as_str().into());
        }
        let config = self.group.as_ref().map(|g| g.config()).unwrap_or_default();
        for (old, new) in limits_of_old() {
            let n = config.get(&new).unwrap_or(0);
            // A burst is told if there is one, and how long it is, with it.
            let rate = !old.contains("_max") && old != "iops_size";
            if rate || n > 0 && (!old.ends_with("_length") || config.get(new.trim_end_matches("-length")) > Some(0)) {
                out.set(&old, n.into());
            }
        }
        if let Some(g) = &self.group {
            out.set("group", g.name().into());
        }
        if let Some(all) = bitmaps::told(node) {
            out.set("dirty-bitmaps", all);
        }
        if let Some(name) = image.get("backing-filename") {
            out.set("backing_file", name.clone());
        }
        let through = matches!(self.cache, Cache::Writethrough | Cache::Directsync);
        let cache = [("writeback", !through), ("direct", self.cache.direct()), ("no-flush", self.cache == Cache::Unsafe)];
        Ok(Some(out.with("cache", object(cache.map(|(k, v)| (k, v.into())))).with("image", image)))
    }
    /// As `query-block` says it.
    fn as_block(&self, here: bool, path: impl Fn(&str) -> String) -> Result<Json, String> {
        let cd = self.of.as_ref().is_some_and(|o| o.cd);
        let tray = self.disk.as_ref().map(|d| d.tray()).unwrap_or_default();
        let mut out = Object::new().with("device", if self.named { "" } else { self.id.as_str() }).with("type", "unknown").with("removable", cd).with("locked", tray.locked);
        // As the original: the name of the device if it was given one, and if not, its path.
        let device = match &self.of {
            Some(of) => Some(of.name.clone()).filter(|n| !n.is_empty()),
            None => self.asked.as_deref().map(path),
        };
        if let Some(device) = device {
            out.set("qdev", device.into());
        }
        if cd {
            out.set("tray_open", tray.open.into());
        }
        if let Some(told) = self.told(here)? {
            out.set("inserted", told.into());
        }
        Ok(out.into())
    }
}

/// Each number of the limits with the name that `block_set_io_throttle` gives to it, and the one that all the rest give.
fn limits_of_old() -> Vec<(String, String)> {
    let six = [("bps", "bps-total"), ("bps_rd", "bps-read"), ("bps_wr", "bps-write"), ("iops", "iops-total"), ("iops_rd", "iops-read"), ("iops_wr", "iops-write")];
    let with = |a: &'static str, b: &'static str| six.iter().map(move |(old, new)| (format!("{old}{a}"), format!("{new}{b}")));
    with("", "").chain(with("_max", "-max")).chain(with("_max_length", "-max-length")).chain([("iops_size".into(), "iops-size".into())]).collect()
}
/// A drive by its name or by the device that has it.
fn of_device(e: &Engine, a: &Object) -> Result<String, Fault> {
    match (a.get("device").and_then(Json::text), a.get("id").and_then(Json::text)) {
        (Some(name), None) => e.drives.find(name).ok_or_else(|| not_there(name)),
        (None, Some(id)) => {
            // One of the controller of the board may have no name.
            if let Some(d) = e.drives.all().iter().find(|d| d.of.as_ref().is_some_and(|of| of.name == id)) {
                return if d.id.is_empty() { Err(format!("the device '{id}' has no drive").into()) } else { Ok(d.id.clone()) };
            }
            let name = e.drive_by_id(id).ok_or_else(|| not_there(id))?.ok_or_else(|| format!("the device '{id}' has no drive"))?;
            // It may have gone to another node since then.
            Ok(e.drives.all().iter().find(|d| d.asked.as_ref() == Some(&name)).map_or_else(|| name.clone(), |d| d.id.clone()))
        }
        _ => Err("Need exactly one of 'device' and 'id'".into()),
    }
}

/// Of a machine without drives this is true; what those that there are do is not told yet.
fn if_none(e: &Engine, answer: Json) -> Result<Json, Fault> {
    if e.drives.all().is_empty() { Ok(answer) } else { Err("what the drives of this machine do is not told yet".into()) }
}

pub fn not_there(name: &str) -> Fault {
    Fault::new("DeviceNotFound", format!("Device '{name}' not found"))
}

pub const ORDERS: &[Order<Engine>] = &[
    Order::new(orders::QUERY_BLOCK, |e, _| {
        let paths = e.paths();
        let here = e.drives.are_here();
        let one = |d: &Drive| Ok(d.as_block(here, |name| paths.get(name).cloned().unwrap_or_default())?);
        e.drives.all().iter().filter(|d| !d.named || d.disk.is_some()).map(one).collect::<Result<_, Fault>>().map(Json::List)
    }),
    Order::new(orders::BLOCKDEV_ADD, |e, a| {
        e.drives.add(a)?;
        Ok(nothing())
    }),
    Order::new(orders::BLOCKDEV_DEL, |e, a| {
        e.drives.remove(text(a, "node-name"))?;
        Ok(nothing())
    }),
    Order::new(orders::QUERY_NAMED_BLOCK_NODES, |e, _| {
        let here = e.drives.are_here();
        Ok(e.drives.all().iter().filter(|d| d.named).filter_map(|d| d.told(here).transpose()).map(|t| Ok(t?.into())).collect::<Result<_, String>>().map(Json::List)?)
    }),
    Order::lacking(orders::QUERY_BLOCKSTATS, "a machine with drives refuses it", |e, _| if_none(e, Json::List(Vec::new()))),
    Order::lacking(orders::X_DEBUG_QUERY_BLOCK_GRAPH, "a machine with drives refuses it", |e, _| if_none(e, object([("nodes", Json::List(Vec::new())), ("edges", Json::List(Vec::new()))]))),
    Order::new(orders::BLOCK_RESIZE, |e, a| {
        let name = match (a.get("device").and_then(Json::text), a.get("node-name").and_then(Json::text)) {
            (Some(name), None) | (None, Some(name)) => name,
            _ => return Err("Need exactly one of 'device' and 'node-name'".into()),
        };
        let id = e.drives.find(name).ok_or_else(|| not_there(name))?;
        let size = whole::<u64>(a, "size").ok_or("Parameter 'size' expects a size that is not negative")?;
        e.drives.resize(&id, size)?;
        Ok(nothing())
    }),
    Order::new(orders::BLOCK_SET_IO_THROTTLE, |e, a| {
        let id = of_device(e, a)?;
        // What does not fit in this is far above the most that there may be, and it says that.
        let values: Vec<(String, i64)> = limits_of_old().into_iter().filter(|(old, _)| a.has(old)).map(|(old, new)| (new, whole(a, &old).unwrap_or(i64::MAX))).collect();
        if e.drives.node(&id).is_none() {
            return Err("Device has no medium".into());
        }
        // Without a name for the group, it is the text that named the drive here, whatever the group that it was in.
        let group = ["group", "device", "id"].iter().find_map(|k| a.get(k).and_then(Json::text));
        e.drives.hold_back(&id, group, &values)?;
        Ok(nothing())
    }),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_wrong_in_a_drive_is_said() {
        let at = tempfile::tempdir().unwrap();
        let path = at.path().join("d");
        std::fs::write(&path, [0; 4096]).unwrap();
        let path = path.display();
        let all = Drives::default();
        let one = |text: &str| all.open(&Values::of(text, None));
        assert_eq!(one(&format!("file={path},format=raw,if=virtio")), Ok(Some(Alone::Virtio("virtio0".into()))));
        assert_eq!(one(&format!("file={path},format=raw,if=none,id=a,readonly=on")), Ok(None));
        assert_eq!(one(&format!("file={path},format=raw,if=pflash,unit=1,readonly=on")), Ok(Some(Alone::Flash(Some(1), "pflash2".into()))));
        assert!(all.flash("pflash2").is_ok() && all.flash("pflash2").is_err() && all.is_free("pflash2").is_err() && all.flash("x").is_err());
        for (text, wanted) in [
            ("if=none,file=x,cache=y", "invalid cache option 'y'"),
            ("if=none,file=x,werror=y", "'y' invalid write error action"),
            ("if=none,file=x,id=a", "Duplicate ID 'a' for drive"),
            ("if=none,read-zeroes=on", "'read-zeroes' is of an image, and this drive has none"),
            ("if=none,index=1,file=x", "'index' is only for if=ide"),
            ("if=none,unit=1,file=x", "unit is only for if=pflash"),
            ("if=x,file=x", "unsupported bus type 'x'"),
            (&format!("file={path},format=raw,if=none,id=c,bps=1,throttling.bps-read=1"), "bps/iops/max total values and read/write values cannot be used at the same time"),
            (&format!("file={path},format=raw,if=none,id=c,bps=1,throttling.bps-total=1"), "'throttling.bps-total' and its alias 'bps' can't be used at the same time"),
        ] {
            assert_eq!(one(text), Err(wanted.into()), "{text}");
        }
        assert!(all.is_free("a").is_ok() && all.is_free("b").is_err() && all.is_free("c").is_err());
        // Of the same group both have what the last one says.
        assert_eq!(one(&format!("file={path},format=raw,if=none,id=d,readonly=on,iops=100,throttling.iops-total-max=200,group=g")), Ok(None));
        assert_eq!(all.hold_back("a", Some("g"), &[("bps-read".into(), 7)]), Ok(()));
        let told = |id: &str| all.all().iter().find(|d| d.id == id).unwrap().told(true).unwrap().unwrap();
        for id in ["a", "d"] {
            let t = told(id);
            assert_eq!([t.get("bps_rd"), t.get("iops"), t.get("iops_max"), t.get("group")], [Some(&7.into()), Some(&0.into()), None, Some(&"g".into())], "{id}");
        }
        assert_eq!(all.hold_back("d", None, &[]), Ok(()));
        assert!(told("d").get("group").is_none() && told("a").get("group").is_some());
        // One for a CD may be empty, and one for reading only is for nothing else.
        assert_eq!(one("if=none,id=e"), Ok(None));
        assert_eq!(all.take("e", "ide-hd", Needs::Disk), Err("Device needs media, but drive is empty".into()));
        assert_eq!(all.take("a", "ide-hd", Needs::Disk), Err("Block node is read-only".into()));
        assert_eq!((all.take("e", "ide-cd", Needs::Cd).is_ok(), all.take("a", "ide-cd", Needs::Cd).is_ok()), (true, true));
        assert_eq!(all.take("e", "ide-cd", Needs::Cd), Err("Drive 'e' is already in use by another device".into()));
        assert_eq!(all.take("", "ide-cd", Needs::Cd), Err("Property 'ide-cd.drive' can't find value ''".into()));
        assert!(all.is_free("a").is_err() && all.flash("e").is_err());
    }

    /// What it was called and its image are free, and its device is left with nothing.
    #[test]
    fn a_drive_is_taken_from_its_device() {
        let at = tempfile::tempdir().unwrap();
        let path = at.path().join("d");
        std::fs::write(&path, [0; 4096]).unwrap();
        let all = Drives::default();
        let open = |more: &str| all.open(&Values::of(&format!("file={},format=raw,if=none,id=d{more}", path.display()), None)).unwrap();
        open("");
        let n = all.take("d", "ide-hd", Needs::Disk).unwrap();
        let disk = Arc::new(Disk::new(all.all()[n].seen(), Setup::default(), Box::new(|_| {})).unwrap());
        all.all()[n].disk = Some(disk.clone());
        assert!(all.lend("d", "a trial", false).is_ok() && all.take_away("d", "").unwrap_err().contains("in use"));
        all.give_back("d");
        // Its device goes on finding it, also when another one is called as it was.
        all.all()[n].asked = Some("d".into());
        let (was, now) = all.take_away("d", "/machine/x").unwrap().unwrap();
        assert!(was == "d" && all.all().iter().any(|d| d.asked.as_ref() == Some(&now)));
        {
            let left = all.all();
            assert!(left.len() == 1 && left[0].node.is_none() && left[0].of.is_some() && left[0].has_device());
        }
        assert!(all.take_away("d", "").is_err() && all.take_away("", "").is_err());
        open("");
        let m = all.take("d", "ide-hd", Needs::Disk).unwrap();
        all.all()[m].asked = Some("d".into());
        assert!(all.leave(&now) && all.node("d").is_some());
        assert!(all.all().iter().all(|d| !d.id.is_empty()) && all.all().iter().any(|d| d.asked.as_deref() == Some("d")), "the first device left, and only what it had went with it");
        assert!(all.leave("d") && all.take_away("d", "").is_ok_and(|s| s.is_none()));
        // One that stops the machine with any error keeps its drive.
        open(",werror=stop");
        all.take("d", "ide-hd", Needs::Disk).unwrap();
        assert!(all.take_away("d", "").unwrap_err().contains("stops the machine") && all.node("d").is_some());
    }
    /// As a copy of a machine that goes on does it.
    #[test]
    fn a_device_goes_to_what_keeps_a_moment_and_back() {
        let at = tempfile::tempdir().unwrap();
        let file = |n: &str| at.path().join(n).to_str().unwrap().to_string();
        std::fs::write(file("disk"), vec![1; 1 << 20]).unwrap();
        std::fs::write(file("aside"), vec![0; 1 << 20]).unwrap();
        let all = Drives::default();
        // What can be written says its format, and what is only read may be raw.
        let without = |more: &str| all.open(&Values::of(&format!("file={},if=none,id=x{more}", file("disk")), None));
        assert!(without("").unwrap_err().contains("has to be said"));
        assert_eq!(without(",readonly=on"), Ok(None));
        all.all().clear();
        // What is of the image goes to it.
        assert_eq!(all.open(&Values::of("if=none,id=z,driver=null-co,read-zeroes=on,size=1M,auto-read-only=off", None)), Ok(None));
        assert!(all.open(&Values::of(&format!("file={},if=none,id=y,format=raw,readonly=on,file.nothing=1", file("disk")), None)).is_err());
        assert!(all.open(&Values::of("file=null-co://,if=none,id=y,format=raw,file.read-zeroes=on,auto-read-only=off", None)).is_ok());
        all.all().clear();
        all.open(&Values::of(&format!("file={},if=none,id=d,format=raw", file("disk")), None)).unwrap();
        let node = all.all()[1].is.clone().unwrap();
        // It has a device, that asks for it by this name.
        all.all()[1].asked = Some("d".into());
        let add = |tree: &str| all.add(oxhive_blocks::options::json::parse(tree.as_bytes()).unwrap().object().unwrap());
        add(&format!(r#"{{"driver": "raw", "node-name": "aside", "file": {{"driver": "file", "filename": "{}"}}}}"#, file("aside"))).unwrap();
        assert!(add(r#"{"driver": "snapshot-access", "node-name": "no", "file": "aside"}"#).unwrap_err().contains("needs a copy-before-write"));
        add(&format!(r#"{{"driver": "copy-before-write", "node-name": "filter", "file": "{node}", "target": "aside", "on-cbw-error": "break-snapshot", "cbw-timeout": 45}}"#)).unwrap();
        assert!(all.change("d", "nobody").is_err() && all.change("other", "filter").is_err());
        all.change("d", "filter").unwrap();
        let device = || all.all().iter_mut().find(|d| d.id == "d").unwrap().seen().unwrap();
        // The guest writes before anybody looks.
        device().write(65536, &[2; 4096]).unwrap();
        add(r#"{"driver": "snapshot-access", "node-name": "frozen", "file": "filter"}"#).unwrap();
        device().write(300 << 10, &[3; 100 << 10]).unwrap();
        let mut seen = vec![0; 1 << 20];
        all.node("frozen").unwrap().read(0, &mut seen).unwrap();
        assert!(seen.iter().all(|&b| b == 1), "it is that of the moment");
        device().read(0, &mut seen).unwrap();
        assert!(seen[65536] == 2 && seen[300 << 10] == 3 && seen[0] == 1);
        // It cannot go while somebody is over it, and then it does.
        assert!(all.remove("filter").is_err());
        all.remove("frozen").unwrap();
        all.change("d", &node).unwrap();
        assert_eq!(all.all().iter().find(|d| d.id == "d").unwrap().is, Some(node));
        for id in ["filter", "aside"] {
            all.remove(id).unwrap();
        }
        assert_eq!(all.all().len(), 2);
        device().write(0, &[4; 512]).unwrap();
        all.close();
        assert_eq!(std::fs::read(file("disk")).unwrap()[0], 4);
    }
}
