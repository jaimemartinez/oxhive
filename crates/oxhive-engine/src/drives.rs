// Spec: docs/engine-specs/command-line.md
//! The drives of the machine: `-drive`, and which device each one is in.
use crate::engine::Engine;
use crate::line::Values;
use oxhive_blocks::img::info;
use oxhive_blocks::file::{Access, Cache};
use oxhive_blocks::node::Node;
use oxhive_blocks::open::{Want, open};
use oxhive_engine_base::{Machine, Slot};
use oxhive_engine_disk::{Disk, On, Setup, Told, Trouble};
use oxhive_engine_talk::json::{Json, Object, object};
use oxhive_engine_talk::qmp::{Fault, Order, orders};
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
    disk: Option<Disk>,
    /// Which device has it, if it says so.
    of: Option<Of>,
}

/// The device that has a drive.
#[derive(Clone, Debug)]
pub struct Of {
    /// Its name or its path.
    pub name: String,
    pub cd: bool,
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

/// All of them, in the order in which they were asked for.
#[derive(Default)]
pub struct Drives(Mutex<Vec<Drive>>);

/// The device that `-drive` asks for by itself: only VirtIO is there, the rest have to come with `-device`.
pub struct Alone(pub String);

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
        let (alone, name) = match v.get("if") {
            Some("none") => (false, "none"),
            Some("virtio") => (true, "virtio"),
            other => return Err(format!("unsupported bus type '{}'", other.unwrap_or("ide"))),
        };
        if let Some((other, _)) = v.0.iter().find(|(k, _)| matches!(k.as_str(), "index" | "bus" | "unit")) {
            return Err(format!("'{other}' is only for if=ide"));
        }
        let id = self.open_as(v, |n| format!("{name}{n}"))?;
        Ok(alone.then_some(Alone(id)))
    }
    /// `name` is the one that it has if it says none, with how many there are.
    pub fn open_as(&self, v: &Values, name: impl Fn(usize) -> String) -> Result<String, String> {
        v.of_group("drive")?;
        let cd = Self::is_cd(v)?;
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
        let id = v.get("id").map_or_else(|| name(all.len()), String::from);
        if all.iter().any(|d| d.id == id) {
            return Err(format!("Duplicate ID '{id}' for drive"));
        }
        let access = Access { write: !read_only, unmap, cache, ..Access::default() };
        let want = Want { format: v.get("format").map(String::from), access, backing: true, data: true, ..Want::default() };
        let file = v.get("file").unwrap_or_default();
        let node = if file.is_empty() { None } else { Some(open(file, &want).map_err(|e| e.to_string())?) };
        all.push(Drive { id: id.clone(), file: file.into(), cache, node, setup, disk: None, of: None });
        Ok(id)
    }
    /// A drive with nothing in it and without a name, for a CD that was given none.
    pub fn empty(&self) -> usize {
        let mut all = self.all();
        all.push(Drive { id: String::new(), file: String::new(), cache: Cache::default(), node: None, setup: Setup::default(), disk: None, of: None });
        all.len() - 1
    }

    /// Whether a device of this kind may have it, and then it has it: which one it is in the list.
    pub fn take(&self, id: &str, kind: &str, needs: Needs) -> Result<usize, String> {
        let mut all = self.all();
        let n = all.iter().position(|d| !d.id.is_empty() && d.id == id).ok_or_else(|| format!("Property '{kind}.drive' can't find value '{id}'"))?;
        let d = &mut all[n];
        if d.disk.is_some() || d.of.is_some() {
            return Err(format!("Drive '{id}' is already in use by another device"));
        }
        match &d.node {
            None if needs == Needs::Disk => return Err("Device needs media, but drive is empty".into()),
            Some(node) if needs == Needs::Disk && !node.writable() => return Err("Block node is read-only".into()),
            _ => {}
        }
        d.of = Some(Of { name: String::new(), cd: needs == Needs::Cd });
        Ok(n)
    }
    /// Which device has it, if it is one of those that say so.
    pub fn of(&self, id: &str) -> Option<Of> {
        self.all().iter().find(|d| d.id == id)?.of.clone()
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
            let disk = Disk::new(d.node.clone(), d.setup, Box::new(move |t| told(&name, t))).map_err(|e| e.to_string())?;
            disk.hold(Duration::ZERO);
            (d.disk, d.of) = (Some(disk), Some(j.of));
            places.push((j.place, j.drive));
        }
        let disks = places.iter().filter_map(|(place, n)| Some((*place, all.get(*n)?.disk.as_ref()?)));
        Disk::join_all(disks, machine, slot);
        Ok(())
    }

    /// Whether a device of VirtIO may have it.
    pub fn is_free(&self, id: &str) -> Result<(), String> {
        match self.all().iter().find(|d| d.id == id) {
            None => Err(format!("Property 'virtio-blk-device.drive' can't find value '{id}'")),
            Some(d) if d.disk.is_some() || d.of.is_some() => Err(format!("Drive '{id}' is already in use by another block device")),
            Some(d) if d.node.is_none() => Err("Device needs media, but drive is empty".into()),
            Some(_) => Ok(()),
        }
    }
    /// Its device asks this drive from now on. Nothing is done until `go`.
    pub fn join(&self, id: &str, machine: &Arc<Machine>, slot: &Arc<Slot>, told: impl Fn(&str, &Trouble) + Send + Sync + 'static) -> Result<(), String> {
        self.is_free(id)?;
        let mut all = self.all();
        let Some(d) = all.iter_mut().find(|d| d.id == id) else { return Ok(()) };
        let name = d.id.clone();
        let told: Told = Box::new(move |t| told(&name, t));
        let disk = Disk::new(d.node.clone(), d.setup, told).map_err(|e| e.to_string())?;
        disk.hold(Duration::ZERO);
        disk.join(machine, slot);
        d.disk = Some(disk);
        Ok(())
    }

    pub fn go(&self) {
        self.all().iter().filter_map(|d| d.disk.as_ref()).for_each(Disk::go);
    }
    /// What was kept by an error is done again.
    pub fn again(&self) {
        self.all().iter().filter_map(|d| d.disk.as_ref()).for_each(Disk::again);
    }
    /// With the processors stopped: nothing new begins. The names of those that did not end what they had under way.
    pub fn hold(&self, most: Duration) -> Vec<String> {
        self.all().iter().filter(|d| d.disk.as_ref().is_some_and(|k| !k.hold(most))).map(|d| d.id.clone()).collect()
    }
    /// Before the program ends: everything is in the images.
    pub fn close(&self) {
        for late in self.hold(Duration::from_secs(30)) {
            eprintln!("the drive {late} does not end what it had under way");
        }
        for d in self.all().iter() {
            if let Some(node) = d.node.as_ref().filter(|n| n.writable())
                && let Err(e) = node.flush().and_then(|()| node.close())
            {
                eprintln!("the drive {}: {e}", d.id);
            }
        }
    }
}

impl Drive {
    /// What there is in it.
    fn told(&self) -> Result<Option<Object>, String> {
        let Some(node) = &self.node else { return Ok(None) };
        let image = info::image(&**node).map_err(|e| e.to_string())?;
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
        // Nobody slows it down.
        for limit in ["bps", "bps_rd", "bps_wr", "iops", "iops_rd", "iops_wr"] {
            out.set(limit, 0.into());
        }
        if let Some(name) = image.get("backing-filename") {
            out.set("backing_file", name.clone());
        }
        let through = matches!(self.cache, Cache::Writethrough | Cache::Directsync);
        let cache = [("writeback", !through), ("direct", self.cache.direct()), ("no-flush", self.cache == Cache::Unsafe)];
        Ok(Some(out.with("cache", object(cache.map(|(k, v)| (k, v.into())))).with("image", image)))
    }
    /// As `query-block` says it.
    fn as_block(&self) -> Result<Json, String> {
        let cd = self.of.as_ref().is_some_and(|o| o.cd);
        let tray = self.disk.as_ref().map(Disk::tray).unwrap_or_default();
        let mut out = Object::new().with("device", self.id.as_str()).with("type", "unknown").with("removable", cd).with("locked", tray.locked);
        if let Some(of) = self.of.as_ref().filter(|o| !o.name.is_empty()) {
            out.set("qdev", of.name.as_str().into());
        }
        if cd {
            out.set("tray_open", tray.open.into());
        }
        if let Some(told) = self.told()? {
            out.set("inserted", told.into());
        }
        Ok(out.into())
    }
}

/// Of a machine without drives this is true; what those that there are do is not told yet.
fn if_none(e: &Engine, answer: Json) -> Result<Json, Fault> {
    if e.drives.all().is_empty() { Ok(answer) } else { Err("what the drives of this machine do is not told yet".into()) }
}
fn empty(_: &Engine, _: &Object) -> Result<Json, Fault> {
    Ok(Json::List(Vec::new()))
}

pub const ORDERS: &[Order<Engine>] = &[
    Order::new(orders::QUERY_BLOCK, |e, _| {
        Ok(e.drives.all().iter().map(Drive::as_block).collect::<Result<_, String>>().map(Json::List)?)
    }),
    Order::new(orders::QUERY_NAMED_BLOCK_NODES, |e, _| Ok(e.drives.all().iter().filter_map(|d| d.told().transpose()).map(|t| Ok(t?.into())).collect::<Result<_, String>>().map(Json::List)?)),
    Order::new(orders::QUERY_BLOCKSTATS, |e, _| if_none(e, Json::List(Vec::new()))),
    Order::new(orders::X_DEBUG_QUERY_BLOCK_GRAPH, |e, _| if_none(e, object([("nodes", Json::List(Vec::new())), ("edges", Json::List(Vec::new()))]))),
    // Nothing of this is begun by this program yet.
    Order::new(orders::QUERY_BLOCK_JOBS, empty),
    Order::new(orders::QUERY_JOBS, empty),
    Order::new(orders::QUERY_BLOCK_EXPORTS, empty),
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
        let one = |text: &str| all.open(&Values::of(text, None)).map(|a| a.map(|a| a.0));
        assert_eq!(one(&format!("file={path},format=raw,if=virtio")), Ok(Some("virtio0".into())));
        assert_eq!(one(&format!("file={path},format=raw,if=none,id=a,readonly=on")), Ok(None));
        for (text, wanted) in [
            ("if=none,file=x,cache=y", "invalid cache option 'y'"),
            ("if=none,file=x,werror=y", "'y' invalid write error action"),
            ("if=none,file=x,id=a", "Duplicate ID 'a' for drive"),
            ("if=x,file=x", "unsupported bus type 'x'"),
        ] {
            assert_eq!(one(text), Err(wanted.into()), "{text}");
        }
        assert!(all.is_free("a").is_ok() && all.is_free("b").is_err());
        // One for a CD may be empty, and one for reading only is for nothing else.
        assert_eq!(one("if=none,id=e"), Ok(None));
        assert_eq!(all.take("e", "ide-hd", Needs::Disk), Err("Device needs media, but drive is empty".into()));
        assert_eq!(all.take("a", "ide-hd", Needs::Disk), Err("Block node is read-only".into()));
        assert_eq!((all.take("e", "ide-cd", Needs::Cd), all.take("a", "ide-cd", Needs::Cd)), (Ok(2), Ok(1)));
        assert_eq!(all.take("e", "ide-cd", Needs::Cd), Err("Drive 'e' is already in use by another device".into()));
        assert_eq!(all.take("", "ide-cd", Needs::Cd), Err("Property 'ide-cd.drive' can't find value ''".into()));
    }
}
