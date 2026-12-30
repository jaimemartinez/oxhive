// Spec: docs/engine-specs/command-line.md
//! The drives of the machine: `-drive`, and which device each one is in.
use crate::line::Values;
use oxhive_blocks::file::{Access, Cache};
use oxhive_blocks::node::Node;
use oxhive_blocks::open::{Want, open};
use oxhive_engine_base::{Machine, Slot};
use oxhive_engine_disk::{Disk, On, Setup, Told, Trouble};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

struct Drive {
    id: String,
    node: Arc<dyn Node>,
    setup: Setup,
    disk: Option<Disk>,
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

    pub fn open(&self, v: &Values) -> Result<Option<Alone>, String> {
        v.only(&["file", "format", "if", "id", "cache", "readonly", "read-only", "discard", "werror", "rerror"])?;
        let alone = match v.get("if") {
            Some("none") => false,
            Some("virtio") => true,
            None => return Err("say if=none or if=virtio: the other buses are not there yet".into()),
            Some(other) => return Err(format!("unsupported bus type '{other}'")),
        };
        let file = v.get("file").ok_or("a drive without file is not there yet")?;
        let read_only = v.yes("readonly")?.or(v.yes("read-only")?) == Some(true);
        let cache = match v.get("cache") {
            None => Cache::default(),
            Some(c) => Cache::parse(c).ok_or_else(|| format!("invalid cache option '{c}'"))?,
        };
        let unmap = match v.get("discard") {
            None | Some("off" | "ignore") => false,
            Some("on" | "unmap") => true,
            Some(_) => return Err("invalid discard option".into()),
        };
        let own = Setup::default();
        let setup = Setup { read_error: on(v, "rerror", own.read_error)?, write_error: on(v, "werror", own.write_error)?, ..own };
        let mut all = self.all();
        let id = v.get("id").map_or_else(|| format!("virtio{}", all.len()), String::from);
        if all.iter().any(|d| d.id == id) {
            return Err(format!("Duplicate ID '{id}' for drive"));
        }
        let access = Access { write: !read_only, unmap, cache, ..Access::default() };
        let want = Want { format: v.get("format").map(String::from), access, backing: true, data: true, ..Want::default() };
        let node = open(file, &want).map_err(|e| e.to_string())?;
        all.push(Drive { id: id.clone(), node, setup, disk: None });
        Ok(alone.then_some(Alone(id)))
    }

    /// Whether a device may have it.
    pub fn is_free(&self, id: &str) -> Result<(), String> {
        match self.all().iter().find(|d| d.id == id) {
            None => Err(format!("Property 'virtio-blk-device.drive' can't find value '{id}'")),
            Some(d) if d.disk.is_some() => Err(format!("Drive '{id}' is already in use by another block device")),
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
        let disk = Disk::new(Some(d.node.clone()), d.setup, told).map_err(|e| e.to_string())?;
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
        for d in self.all().iter().filter(|d| d.node.writable()) {
            if let Err(e) = d.node.flush().and_then(|()| d.node.close()) {
                eprintln!("the drive {}: {e}", d.id);
            }
        }
    }
}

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
            ("if=none", "a drive without file is not there yet"),
            ("if=none,file=x,cache=y", "invalid cache option 'y'"),
            ("if=none,file=x,werror=y", "'y' invalid write error action"),
            ("if=none,file=x,id=a", "Duplicate ID 'a' for drive"),
            ("if=x,file=x", "unsupported bus type 'x'"),
        ] {
            assert_eq!(one(text), Err(wanted.into()), "{text}");
        }
        assert!(all.is_free("a").is_ok() && all.is_free("b").is_err());
    }
}
