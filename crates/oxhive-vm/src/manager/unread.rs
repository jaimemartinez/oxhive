//! A machine whose files cannot be read: written by a later version, damaged, or of another machine.
//!
//! It stays on the list with its reason, and only it waits. What can be known of it still counts: its
//! number, its disks, its devices, its cards and who it is. Nothing of it is written, deleted, started nor copied, what
//! runs goes on running and can be switched off, and it comes back by itself once its files can be read.

use super::*;
use crate::devices::Held;
use crate::model::{Card, Forward, Place};
use crate::resources::Resources;
use serde::de::DeserializeOwned;
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Unread {
    file: String,
    why: String,
    /// What can be done.
    cure: String,
    /// It may have disks in other places, or devices of the node, that nobody can name now.
    #[serde(skip)]
    pub(super) unsure: bool,
}

/// The record of a move that cannot be read.
pub(super) struct Lost {
    /// Of the move.
    pub(super) id: String,
    /// The other node, if it says so.
    pub(super) node: Option<String>,
    pub(super) vm: Vm,
    pub(super) unread: Unread,
}

pub(super) const LATER: &str = "Install the version of Oxhive that wrote it";

impl Unread {
    pub(super) fn after(mut self, more: &str) -> Self {
        self.cure += &format!(", and then {more}");
        self
    }
}

impl std::fmt::Display for Unread {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({}). {}", self.why, self.file, self.cure)
    }
}

fn unread(file: &Path, why: String, cure: String, unsure: bool) -> Unread {
    Unread { file: file.display().to_string(), why, cure, unsure }
}

/// Of some errors the line is not known.
fn at(e: &serde_json::Error) -> String {
    if e.line() == 0 { String::new() } else { format!(" near line {}", e.line()) }
}

/// Without what the file says: it may have secrets, and whoever sees the machine sees this.
pub(super) fn in_words(file: &Path, e: &serde_json::Error) -> (String, String) {
    let (name, text) = (file.file_name().unwrap_or_default().to_string_lossy(), e.to_string());
    let unknown = ["unknown field `", "unknown variant `"].iter().find_map(|k| text.strip_prefix(k)?.split('`').next());
    match unknown {
        Some(what) => (format!("Another version of Oxhive wrote {name}, with something that this one does not know: {}", what.escape_debug().to_string().chars().take(60).collect::<String>()), LATER.into()),
        None if e.is_data() => (format!("Something in {name} is not as this version of Oxhive writes it{}", at(e)), format!("{LATER}, or bring the file back from a copy of this node")),
        None => (format!("{name} is damaged{}", at(e)), "Bring the file back from a copy of this node. Without one, restore its last backup as another machine: this one is not touched".into()),
    }
}

pub(super) fn of_json(file: &Path, e: &serde_json::Error, unsure: bool) -> Unread {
    let (why, cure) = in_words(file, e);
    unread(file, why, cure, unsure)
}

/// Of what had to be written when starting.
pub(super) fn unwritten(file: &Path, e: &anyhow::Error) -> Unread {
    unread(file, format!("what was decided about its migration cannot be written: {e:#}"), "Free space in the drive with the data of Oxhive".into(), true)
}

fn of_io(file: &Path, e: &std::io::Error, unsure: bool) -> Unread {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    unread(file, format!("{name} cannot be read: {e}"), "Look at the health of the drive with the data of Oxhive, and at who may read the file".into(), unsure)
}

/// What there is without the fields that are not known.
fn known<T: DeserializeOwned>(v: &Value) -> Option<T> {
    let mut v = v.clone();
    loop {
        let e = match serde_json::from_value(v.clone()) {
            Ok(t) => return Some(t),
            Err(e) => e.to_string(),
        };
        v.as_object_mut()?.remove(e.strip_prefix("unknown field `")?.split('`').next()?)?;
    }
}

fn settings(id: u32, v: &Value) -> Settings {
    let mut good = json!({ "name": format!("machine-{id}"), "cores": 1, "memory_mib": 64, "networks": [] });
    for (k, x) in v.as_object().into_iter().flatten().filter(|(k, _)| !k.starts_with("network")) {
        let mut more = good.clone();
        more[k] = x.clone();
        if serde_json::from_value::<Settings>(more.clone()).is_ok() {
            good = more;
        }
    }
    let mut s: Settings = serde_json::from_value(good).expect("each part was tried");
    s.networks = v["networks"].as_array().or(v["network"].as_array()).into_iter().flatten().filter_map(known::<Card>).collect();
    if !is_safe_name(&s.name, 64) {
        s.name = format!("machine-{id}");
    }
    (s.cores, s.memory_mib) = (s.cores.max(1), s.memory_mib.max(1));
    // It asks to be started, and whoever looks has to know that it was not.
    if s.autostart.is_none() && v["autostart"].is_object() {
        s.autostart = Some(known(&v["autostart"]).unwrap_or_default());
    }
    s
}

/// With the device it is enough to know that nobody else may have it.
fn device(v: &Value) -> Option<Held> {
    known(v).or_else(|| {
        let device = serde_json::from_value(v["device"].clone()).ok()?;
        let text = |k: &str| v[k].as_str().unwrap_or("Unknown").to_string();
        Some(Held { slot: v["slot"].as_u64().and_then(|n| n.try_into().ok()).unwrap_or(0), device, name: text("name"), what: text("what"), optional: false })
    })
}

/// What can be known of it, and whether that is all of its disks and devices.
pub(super) fn guess(id: u32, dir: &Path, v: Option<&Value>) -> (Vm, bool) {
    let v = v.unwrap_or(&Value::Null);
    let mut sure = v["disks"].is_array();
    let mut one = |d: &Value| {
        known(d).unwrap_or_else(|| {
            let place = known::<Place>(&d["place"]);
            sure &= place.is_some() || d.is_object() && d["place"].is_null();
            Disk { size_gib: d["size_gib"].as_u64().unwrap_or(0), place, encrypted: d["encrypted"] == true, number: d["number"].as_u64().and_then(|n| n.try_into().ok()), ..Default::default() }
        })
    };
    let disks: Vec<Disk> = v["disks"].as_array().into_iter().flatten().map(&mut one).collect();
    let detached: Vec<Detached> = v["detached"].as_array().into_iter().flatten().map(|d| Detached { disk: one(&d["disk"]), since: d["since"].as_u64().unwrap_or(0) }).collect();
    let held = v["devices"].as_array();
    let devices: Vec<Held> = held.into_iter().flatten().filter_map(device).collect();
    let all = held.map_or(v["devices"].is_null(), |l| l.len() == devices.len());
    let mut vm = Vm {
        id,
        identity: v["identity"].as_str().filter(|i| !i.is_empty()).map(String::from),
        settings: settings(id, &v["settings"]),
        next: v["next"].is_object().then(|| settings(id, &v["next"])),
        disks,
        detached,
        shape: known(&v["shape"]),
        address_of: v["address_of"].as_u64().and_then(|n| n.try_into().ok()),
        template: v["template"] == true,
        guest: None,
        isolated: v["isolated"].as_array().map(|l| l.iter().filter_map(known::<Card>).collect()),
        devices,
        clock: known(&v["clock"]),
        generation: known(&v["generation"]),
        uuid: known(&v["uuid"]),
    };
    if !sure {
        // Those that are in its folder, at least.
        let files = std::fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|f| {
            let name = f.file_name();
            let name = name.to_str()?.strip_prefix("disk-")?.strip_suffix(".qcow2")?;
            Some((name.strip_suffix(".locked").unwrap_or(name).parse::<u8>().ok()?, name.ends_with(".locked")))
        });
        let mut files: Vec<(u8, bool)> = files.filter(|(n, _)| vm.every_disk().all(|(k, _)| k != usize::from(*n))).collect();
        files.sort_unstable();
        vm.disks.extend(files.into_iter().map(|(n, encrypted)| Disk { number: Some(n), encrypted, ..Default::default() }));
    }
    (vm, sure && all)
}

fn config(id: u32, dir: &Path) -> (Vm, Option<Unread>) {
    let file = dir.join("config.json");
    let bytes = match std::fs::read(&file) {
        Ok(b) => b,
        Err(e) => return (guess(id, dir, None).0, Some(of_io(&file, &e, true))),
    };
    let e = match serde_json::from_slice::<Vm>(&bytes) {
        Ok(vm) if vm.id == id => return (vm, None),
        Ok(vm) => {
            // Its disks may be those of the other one, whose identity is not this one's.
            let (mine, of) = (Vm { id, identity: None, ..vm.clone() }, vm.id);
            return (mine, Some(unread(&file, format!("config.json is the one of machine {of}, and this is the folder of machine {id}"), format!("Put the one of machine {id} in its place"), true)));
        }
        Err(e) => e,
    };
    let v = serde_json::from_slice::<Value>(&bytes).ok();
    let (vm, sure) = guess(id, dir, v.as_ref());
    (vm, Some(of_json(&file, &e, !sure)))
}

/// Everything that has to be read of a machine before anything is done with it.
pub(super) fn read(id: u32, dir: &Path, ha: &ha::Ha, moves: &[Lost]) -> (Vm, Option<Unread>) {
    let lost = moves.iter().find(|l| l.vm.id == id);
    let (mut vm, mut why) = match lost {
        // It was arriving, and what it is is only in the record.
        Some(l) if !dir.join("config.json").exists() => (l.vm.clone(), Some(l.unread.clone())),
        _ => config(id, dir),
    };
    if why.is_some() && vm.identity.is_none() {
        vm.identity = ha.identity(id);
    }
    if let Some((file, e)) = put_back::unreadable(dir) {
        let more = of_json(&file, &e, true);
        why = Some(why.map_or(more, |w| Unread { unsure: true, ..w }));
    }
    let why = why.or_else(|| lost.map(|l| l.unread.clone())).or_else(|| ha.lost(id)).or_else(|| ran(dir));
    (vm, why)
}

/// It may be running, and nobody could tell.
pub(super) fn ran(dir: &Path) -> Option<Unread> {
    let file = dir.join("runtime.json");
    let bytes = match std::fs::read(&file) {
        Ok(b) => b,
        Err(e) => return (e.kind() != std::io::ErrorKind::NotFound).then(|| of_io(&file, &e, false)),
    };
    let e = serde_json::from_slice::<Runtime>(&bytes).err()?;
    // Nothing outlives a boot of the node. That moment changes when the clock of the node is set, but a guard
    // that listens is of now.
    let written = file.metadata().and_then(|m| m.modified()).ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    if written < System::boot_time() && !listens(&dir.join("guard.sock")) {
        return None;
    }
    let why = format!("It is not known whether it runs. {}", in_words(&file, &e).0);
    Some(unread(&file, why, "Restart the node once its other machines can be off: after that it is known that it does not run".into(), false))
}

#[cfg(unix)]
fn listens(socket: &Path) -> bool {
    std::os::unix::net::UnixStream::connect(socket).is_ok()
}

#[cfg(not(unix))]
fn listens(_: &Path) -> bool {
    false
}

impl Entry {
    pub(super) fn unread(&self) -> Option<Unread> {
        self.unread.read().unwrap().clone()
    }

    /// Whether what is known of it is what it is.
    pub(super) fn require_read(&self) -> Result<()> {
        match &*self.unread.read().unwrap() {
            Some(u) => Err(Error::conflict(format!("{}. {}. Until then this machine stays as it is", u.why, u.cure))),
            None => Ok(()),
        }
    }
}

impl Manager {
    fn unsure(&self) -> Option<Vm> {
        self.entries().iter().find(|e| e.unread().is_some_and(|u| u.unsure)).map(|e| e.vm())
    }

    /// Why any device of the node may be of a machine without anybody being able to tell.
    pub(super) fn unsure_of_devices(&self) -> Option<String> {
        self.unsure().map(|vm| format!("It is not known which devices machine {} ({}) has, because its files cannot be read", vm.id, vm.settings.name))
    }

    /// Why there may be disks in use that nobody can name.
    pub(super) fn unsure_of_disks(&self) -> Option<String> {
        let one = self.unsure().or_else(|| self.lost.iter().find(|l| self.entry(l.vm.id).is_err()).map(|l| l.vm.clone()))?;
        Some(format!("It is not known which disks machine {} ({}) has, because its files cannot be read", one.id, one.settings.name))
    }

    /// An old copy of a configuration may have a disk that was given to another machine since. Both
    /// writing on it would destroy it.
    fn shares_a_disk(&self, vm: &Vm) -> Option<Unread> {
        let given = self.being_given();
        // Those in its own folder are nobody else's.
        let mine: Vec<_> = Self::spots_of(vm).filter(|s| s.location.is_some() && !given.contains(s)).collect();
        let other = self.entries().iter().map(|e| e.vm()).find(|o| o.id != vm.id && Self::spots_of(o).any(|s| mine.contains(&s)))?;
        let why = format!("Its config.json and the one of machine {} ({}) have the same disk", other.id, other.settings.name);
        Some(unread(&self.vm_dir(vm.id).join("config.json"), why, "One of them is an old copy: take that disk out of it, or bring a newer one back".into(), false))
    }

    /// When the server starts. Neither of them is touched until it is known whose it is.
    pub(super) fn look_for_shared_disks(&self) {
        let shared: Vec<_> = self.entries().into_iter().filter(|e| e.unread().is_none()).filter_map(|e| Some((self.shares_a_disk(&e.vm())?, e))).collect();
        for (why, e) in shared {
            eprintln!("Warning: machine {} stays as it is: {why}", e.vm().id);
            *e.unread.write().unwrap() = Some(why);
        }
    }

    /// The record of that move cannot be read: neither yes nor no can be answered about it.
    pub(super) fn is_lost(&self, id: &str) -> bool {
        self.lost.iter().any(|l| l.id == id)
    }

    /// Whether the files of those that wait can be read now.
    pub(super) async fn read_again(self: &Arc<Self>) {
        for e in self.entries().into_iter().filter(|e| e.unread().is_some()) {
            let (id, Ok(_op)) = (e.vm().id, e.op.try_lock()) else { continue };
            if !self.is_current(&e) {
                continue;
            }
            let dir = self.vm_dir(id);
            self.ha.read_again(id);
            self.look_for_hidden(&e).await;
            // What a restore left halfway goes first, as when the server starts.
            if e.runtime().is_none()
                && ran(&dir).is_none()
                && !self.is_hidden(&e)
                && let Err(err) = put_back::finish(&dir)
                && !e.said.swap(true, Ordering::Relaxed)
            {
                eprintln!("Warning: the restore of machine {id} could not be finished: {err:#}");
            }
            let (vm, why) = read(id, &dir, &self.ha, &self.lost);
            // While its process goes on, it is not enough that the file is gone.
            let why = why.or_else(|| self.shares_a_disk(&vm)).or_else(|| e.unread().filter(|_| self.is_hidden(&e)));
            if e.runtime().is_none() {
                *e.runtime.write().unwrap() = runtime(&dir);
            }
            let name = vm.settings.name.clone();
            *e.vm.write().unwrap() = vm;
            let back = why.is_none();
            if back {
                let (restored, arriving) = (put_back::read(&dir), arrive::read(&dir));
                *e.restored.write().unwrap() = restored;
                e.know_memory(&dir);
                let mut now = e.arriving.write().unwrap();
                if now.is_none() {
                    *now = arriving;
                }
                drop(now);
                e.ha.follow(&self.ha.of(id, e.vm().identity.as_deref()));
            }
            *e.unread.write().unwrap() = why;
            drop(_op);
            if back {
                println!("Machine {id} ({name}) can be read again");
                self.check_ports();
                self.adopt_one(&e).await;
                // A disk may have been waiting for it halfway to another machine.
                if let Some(why) = self.settle_handing().await.err().map(|e| e.message).or_else(|| self.waiting_gift()) {
                    eprintln!("Warning: a disk that was being given to another machine is still halfway: {why}");
                }
            }
        }
    }

    /// The suspended ones, which a version that knows nothing of that would start from their disks. Not those
    /// that it would not read: they wait there, and their memory with them.
    pub fn lost_by(&self, words: &[String]) -> Vec<Value> {
        if words.iter().any(|w| w == SUSPENDED) {
            return vec![];
        }
        let unread = if words.is_empty() { vec![] } else { self.too_new_for(words) };
        let mine = self.entries().into_iter().filter(|e| e.is_suspended()).map(|e| e.vm());
        mine.filter(|vm| unread.iter().all(|u| u["id"] != vm.id)).map(|vm| json!({ "id": vm.id, "name": vm.settings.name })).collect()
    }

    /// The copies that still need the original, or pass for it.
    pub fn copies_lost_by(&self, words: &[String]) -> Vec<Value> {
        if words.iter().any(|w| w == COPIED) {
            return vec![];
        }
        let unread = if words.is_empty() { vec![] } else { self.too_new_for(words) };
        let mine = self.entries().into_iter().filter(|e| e.shared_with().is_some() || e.is_apart()).map(|e| e.vm());
        mine.filter(|vm| unread.iter().all(|u| u["id"] != vm.id)).map(|vm| json!({ "id": vm.id, "name": vm.settings.name })).collect()
    }

    /// The rules for what leaves the machines that a version would not apply, by the network between
    /// nodes that has them or none if it is this node. Nothing if it cannot be known.
    pub async fn exits_lost_by(&self, words: &[String]) -> Option<Vec<String>> {
        if words.iter().any(|w| w == EXITS) {
            return Some(vec![]);
        }
        let mut all = self.shared_exits();
        if let Some(net) = self.net() {
            let v = net.call("GET", "/v1/vm/state", &Value::Null, 15).await.ok()?;
            all.extend(v["intent"]["exits"].as_array().into_iter().flatten().filter_map(|r| r["name"].as_str().map(String::from)));
        }
        Some(all)
    }

    /// The machines with something that a version which only understands `words` could not read.
    pub fn too_new_for(&self, words: &[String]) -> Vec<Value> {
        let knows: BTreeSet<&str> = words.iter().map(String::as_str).collect();
        self.entries().iter().filter_map(|e| {
            let vm = e.vm();
            // What this version does not read either is only in the file.
            let v = if e.unread().is_none() { serde_json::to_value(&vm).ok() } else { std::fs::read(self.vm_dir(vm.id).join("config.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()) };
            let new: Vec<String> = v.map(|v| said_by(&v)).unwrap_or_default().into_iter().filter(|w| !knows.contains(w.as_str())).collect();
            let mut one = json!({ "id": vm.id, "name": vm.settings.name });
            if !knows.contains(SUSPENDED) && e.is_suspended() {
                one["suspended"] = json!(true);
            }
            (!new.is_empty()).then_some(one)
        }).collect()
    }

    /// The machines with limits or guarantees that a version which only understands `words` would leave out.
    pub fn plainer_for(&self, words: &[String]) -> Vec<Value> {
        self.entries().iter().filter(|e| e.unread().is_none()).filter_map(|e| {
            let vm = e.vm();
            // Written whole, not as in the file.
            let said = said_by(&json!({ "settings": vm.settings, "next": vm.next }));
            let lost = said.iter().any(|w| w.starts_with("resources.") && !w.contains('=') && !words.contains(w)) && !vm.later().is_empty();
            lost.then(|| json!({ "id": vm.id, "name": vm.settings.name }))
        }).collect()
    }

    /// The machines whose QEMU has a device or a processor that such a version does not make, so it could not move them while they run.
    pub fn held_by(&self, words: &[String]) -> Vec<Value> {
        let knows = |what: &str| words.iter().any(|w| w == what);
        self.entries().iter().filter_map(|e| Some((e, e.runtime()?))).filter_map(|(e, rt)| {
            let vm = e.vm();
            (!knows("give_back") && vm.shape.is_some_and(|s| s.gives) || !knows("processor") && rt.level.is_some() || !knows(GENERATION) && vm.shape.is_some_and(|s| s.tells)).then(|| json!({ "id": vm.id, "name": vm.settings.name }))
        }).collect()
    }
}

pub(super) fn runtime(dir: &Path) -> Option<Runtime> {
    serde_json::from_slice(&std::fs::read(dir.join("runtime.json")).ok()?).ok()
}

// ---- What each version understands ----

/// Where a value is one of a few words, and a later version may have another.
const CHOICES: [&str; 10] = ["arch", "firmware", "boot", "system", "screen.card", "screen.pointer", "resources.importance", "networks.mode", "networks.model", "disks.bus"];

/// That there may be rules for what leaves the machines.
const EXITS: &str = "network-exits";

/// That a machine may have its memory in its folder, to go on with it.
const SUSPENDED: &str = "suspended";
/// That a machine may be on the disks of another, or without its networks because it still passes for it.
const COPIED: &str = "copied";
/// That a machine may have the device that tells its system that it went back in time.
const GENERATION: &str = "generation";

/// The fields of the configuration of a machine that a version refuses if it does not know them, as
/// `networks.mode` or `networks.mode=user`.
fn said_by(vm: &Value) -> BTreeSet<String> {
    fn walk(path: &str, v: &Value, out: &mut BTreeSet<String>) {
        match v {
            Value::Array(l) => l.iter().for_each(|x| walk(path, x, out)),
            Value::Object(o) => for (k, x) in o {
                let p = if path.is_empty() { k.clone() } else { format!("{path}.{k}") };
                if let Some(word) = x.as_str().filter(|_| CHOICES.contains(&p.as_str())) {
                    out.insert(format!("{p}={word}"));
                }
                // Inside these, what is not known is passed over.
                if !["disks.place", "networks.mac"].contains(&p.as_str()) {
                    walk(&p, x, out);
                }
                out.insert(p);
            },
            _ => {}
        }
    }
    let mut out = BTreeSet::new();
    for s in [&vm["settings"], &vm["next"]] {
        walk("", s, &mut out);
    }
    walk("disks", &vm["disks"], &mut out);
    walk("networks", &vm["isolated"], &mut out);
    vm["detached"].as_array().into_iter().flatten().for_each(|d| walk("disks", &d["disk"], &mut out));
    out
}

/// It gives the services of several machines. Not a setting of a machine, hence the sign.
pub const SERVICES: &str = "node:services";

/// All that this version understands, asked of the code that reads it. It goes in the package, so that a
/// later version can say what is lost by going back to this one.
pub fn understood() -> BTreeSet<String> {
    fn expected<T: DeserializeOwned>(v: Value) -> Vec<String> {
        let e = serde_json::from_value::<T>(v).err().map(|e| e.to_string()).unwrap_or_default();
        e.split_once("expected").map(|(_, l)| l.split('`').skip(1).step_by(2).map(String::from).collect()).unwrap_or_default()
    }
    let strange = || json!({ "?": 0 });
    let mut all: BTreeSet<String> = expected::<Settings>(strange()).into_iter().chain([SUSPENDED, EXITS, SERVICES, COPIED, GENERATION].map(String::from)).collect();
    all.extend(crate::access::CATALOGUE.iter().map(|a| format!("permission={}", a.permission.word())));
    let mut add = |path: &str, sign: char, words: Vec<String>| all.extend(words.into_iter().map(|w| format!("{path}{sign}{w}")));
    add("autostart", '.', expected::<crate::model::Autostart>(strange()));
    add("screen", '.', expected::<crate::model::Seen>(strange()));
    add("resources", '.', expected::<Resources>(strange()));
    add("disks", '.', expected::<Disk>(strange()));
    add("folders", '.', expected::<crate::model::SharedFolder>(strange()));
    add("networks.forwards", '.', expected::<Forward>(strange()));
    add("networks", '.', ["slot", "mac", "model", "mode"].map(String::from).into());
    for mode in expected::<Network>(json!({ "mode": "?" })) {
        add("networks", '.', expected::<Network>(json!({ "mode": mode, "?": 0 })));
    }
    for c in CHOICES {
        let word = json!("?");
        add(c, '=', match c {
            "arch" => expected::<Arch>(word),
            "firmware" => expected::<Firmware>(word),
            "boot" => expected::<crate::model::Boot>(word),
            "system" => expected::<crate::model::System>(word),
            "screen.card" => expected::<crate::model::VideoCard>(word),
            "screen.pointer" => expected::<crate::model::Pointer>(word),
            "resources.importance" => expected::<crate::resources::Importance>(word),
            "networks.mode" => expected::<Network>(json!({ "mode": "?" })),
            "networks.model" => expected::<crate::model::CardModel>(word),
            _ => expected::<crate::model::Bus>(word),
        });
    }
    all
}

#[cfg(test)]
mod tests;
