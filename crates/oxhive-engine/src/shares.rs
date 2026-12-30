// Spec: docs/engine-specs/virtio-9p.md
//! The folders of the host that a guest mounts: `-fsdev`, and `-virtfs` with its device.
use crate::line::Values;
use oxhive_engine_base::{Machine, Slot};
use oxhive_engine_share::end::Share;
#[cfg(target_os = "linux")]
use oxhive_engine_share::local::Local;
use oxhive_engine_share::options::{self, Asked, KIND, What};
use oxhive_engine_share::synth::Synth;
use oxhive_engine_share::tree::Files;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex, PoisonError};

/// What serves the files, that all the devices of a share have, and the count of the attributes that are open.
type Open = (Arc<dyn Files>, Arc<AtomicU64>);

struct One {
    asked: Asked,
    open: Mutex<Option<Open>>,
    devices: Mutex<Vec<(String, Share)>>,
}

/// All of them, in the order in which they were asked for.
#[derive(Default)]
pub struct Shares {
    all: Vec<One>,
    /// The machine is one of a test: what is only in memory has what the tests look for.
    pub tested: bool,
}

/// What is said once, with the name of who says it.
fn tell(id: &str) -> impl Fn(&str) + Send + Sync + use<> {
    let id = id.to_string();
    move |text: &str| eprintln!("the folder {id}: {text}")
}

fn open(asked: &Asked, tested: bool) -> Result<Open, String> {
    let alive = Arc::new(AtomicU64::new(0));
    let files: Arc<dyn Files> = match &asked.what {
        What::Memory => Arc::new(Synth::new(alive.clone(), tested)),
        #[cfg(target_os = "linux")]
        What::Folder(path, setup) => {
            let shown = path.display();
            let about = std::fs::metadata(path).map_err(|_| format!("share path {shown} does not exist"))?;
            if !about.is_dir() {
                return Err(format!("share path {shown} is not a directory"));
            }
            let local = Local::new(path, *setup, Box::new(tell(&asked.id))).map_err(|e| format!("cannot initialize fsdev '{}': failed to open '{shown}': {e}", asked.id))?;
            Arc::new(local)
        }
        #[cfg(not(target_os = "linux"))]
        What::Folder(..) => return Err("a folder of the host is only for Linux".into()),
    };
    Ok((files, alive))
}

impl Shares {
    pub fn add(&mut self, v: &Values) -> Result<(), String> {
        let asked = options::read(&v.0)?;
        if self.all.iter().any(|o| o.asked.id == asked.id) {
            return Err(format!("duplicate or invalid fsdev id: {}", asked.id));
        }
        self.all.push(One { asked, open: Mutex::default(), devices: Mutex::default() });
        Ok(())
    }
    /// `-virtfs`: the share, and the options of the device that it gives, as `-device` would say them.
    pub fn both(&mut self, v: &Values) -> Result<Values, String> {
        let (Some(_), Some(tag)) = (v.get(KIND), v.get("mount_tag")) else { return Err("Usage: -virtfs fsdriver,mount_tag=tag".into()) };
        let id = v.get("id").unwrap_or(tag);
        let mut own: Vec<_> = v.0.iter().filter(|(k, _)| !matches!(k.as_str(), "mount_tag" | "id")).cloned().collect();
        own.push(("id".into(), id.into()));
        self.add(&Values(own))?;
        Ok(Values([("driver", "virtio-9p-pci"), ("fsdev", id), ("mount_tag", tag)].map(|(k, v)| (k.into(), v.into())).into()))
    }
    /// Before the device is made. `tag` is the name that it says, if it says any.
    pub fn is_good(&self, id: &str, tag: Option<&str>) -> Result<(), String> {
        if !self.all.iter().any(|o| o.asked.id == id) {
            return Err(format!("9pfs device couldn't find fsdev with the id = {id}"));
        }
        if tag.is_none() { Err(format!("fsdev with id {id} needs mount_tag arguments")) } else { Ok(()) }
    }
    pub fn join(&self, id: &str, machine: &Arc<Machine>, slot: &Arc<Slot>) -> Result<(), String> {
        let one = self.all.iter().find(|o| o.asked.id == id).ok_or("it is not there")?;
        let (files, alive) = {
            let mut there = one.open.lock().unwrap_or_else(PoisonError::into_inner);
            match &*there {
                Some(open) => open.clone(),
                None => there.insert(open(&one.asked, self.tested)?).clone(),
            }
        };
        let share = Share::new(files, one.asked.limits, alive, Arc::new(tell(id))).map_err(|e| format!("cannot initialize fsdev '{id}': {e}"))?;
        share.join(machine, slot);
        one.devices.lock().unwrap_or_else(PoisonError::into_inner).push((slot.name().into(), share));
        Ok(())
    }
    /// The device is not there any more, and what its guest had open closes with it.
    pub fn leave(&self, id: &str, device: &str) {
        if let Some(one) = self.all.iter().find(|o| o.asked.id == id) {
            one.devices.lock().unwrap_or_else(PoisonError::into_inner).retain(|(name, _)| name != device);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_and_its_device_in_one_option() {
        let of = |text: &str| Values::of(text, Some(KIND));
        let mut s = Shares::default();
        let d = s.both(&of("synth,mount_tag=x,,y")).unwrap();
        assert_eq!((d.get("driver"), d.get("fsdev"), d.get("mount_tag")), (Some("virtio-9p-pci"), Some("x,y"), Some("x,y")));
        assert_eq!(s.both(&of("synth,mount_tag=x,,y")).unwrap_err(), "duplicate or invalid fsdev id: x,y");
        assert_eq!(s.both(&of("synth,mount_tag=z,id=other")).unwrap().get("fsdev"), Some("other"));
        assert_eq!(s.both(&of("synth")).unwrap_err(), "Usage: -virtfs fsdriver,mount_tag=tag");
        assert_eq!(s.both(&of("synth,mount_tag=a,path=/")).unwrap_err(), "'path' is invalid for fsdriver 'synth'");
        assert_eq!(s.is_good("no", Some("t")).unwrap_err(), "9pfs device couldn't find fsdev with the id = no");
        assert_eq!(s.is_good("other", None).unwrap_err(), "fsdev with id other needs mount_tag arguments");
        s.is_good("other", Some("t")).unwrap();
    }
}
