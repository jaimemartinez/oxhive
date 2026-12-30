//! The drives that the kernel sees, and how each one is.

use crate::health::{self, Report};
use crate::proto::{Drive, Drives, Health, Kind};
use crate::run::{find, run};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const LIMIT: Duration = Duration::from_secs(15);
/// What is waited for a drive before answering without it.
const PATIENCE: Duration = Duration::from_secs(20);
/// Asking a drive all the time would do it no good, whoever asks.
const FRESH: Duration = Duration::from_secs(120);
const MAX_DRIVES: usize = 256;

/// Where things are; the tests have a node of their own.
#[derive(Clone)]
pub struct Places {
    pub sys: PathBuf,
    pub dev: PathBuf,
    pub mounts: PathBuf,
    /// Instead of the folders of the system.
    pub tools: Option<PathBuf>,
}

impl Default for Places {
    fn default() -> Self {
        Self { sys: "/sys".into(), dev: "/dev".into(), mounts: "/proc/self/mountinfo".into(), tools: None }
    }
}

/// What was last known of a drive, and whether somebody is still waiting for it.
#[derive(Default)]
struct Seen {
    asking: Option<Instant>,
    last: Option<(Report, Instant)>,
    /// The last time that it did tell its state.
    known: Option<(Report, u64)>,
}

#[derive(Default)]
struct Shelf {
    seen: Mutex<BTreeMap<String, Seen>>,
    done: Condvar,
}

pub struct Watcher {
    places: Places,
    shelf: Arc<Shelf>,
    patience: Duration,
}

/// A drive before being asked anything.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub name: String,
    pub id: String,
    pub model: Option<String>,
    pub serial: Option<String>,
    pub size: u64,
    pub kind: Kind,
}

fn text(path: PathBuf) -> Option<String> {
    let t = std::fs::read(path).ok()?;
    // They come from the drive: nothing that is not a letter goes any further.
    let t: String = String::from_utf8_lossy(&t).chars().filter(|c| !c.is_control()).take(120).collect();
    Some(t.trim().to_string()).filter(|t| !t.is_empty())
}

/// The number that identifies a SCSI or SATA drive, from the page that the kernel keeps of it.
fn vpd_serial(device: &Path) -> Option<String> {
    let page = std::fs::read(device.join("vpd_pg80")).ok()?;
    let t: String = String::from_utf8_lossy(page.get(4..)?).chars().filter(char::is_ascii_graphic).take(60).collect();
    Some(t).filter(|t| !t.is_empty())
}

fn is_virtual(name: &str, vendor: &str, model: &str) -> bool {
    let known = |t: &str| ["QEMU", "VBOX", "VMware", "Msft", "Virtual Disk", "Virtual disk", "Amazon Elastic", "PersistentDisk", "XENSRC"].iter().any(|k| t.contains(k));
    name.starts_with("vd") || name.starts_with("xvd") || known(vendor) || known(model)
}

fn describe(block: &Path, name: String) -> Option<Found> {
    let number = |f: &str| text(block.join(f)).and_then(|t| t.parse::<u64>().ok());
    // Without a device it is made by the kernel, such as LVM, RAID, loop or zram.
    let device = block.join("device");
    if !device.exists() || number("hidden") == Some(1) || ["sr", "fd", "nbd", "loop"].iter().any(|p| name.starts_with(p)) {
        return None;
    }
    // Those of `size` have always 512 bytes. A card reader without a card has none.
    let size = number("size").filter(|n| *n > 0)?.saturating_mul(512);
    let (vendor, model) = (text(device.join("vendor")).unwrap_or_default(), text(device.join("model")));
    let nvme = name.starts_with("nvme");
    let kind = match () {
        _ if is_virtual(&name, &vendor, model.as_deref().unwrap_or_default()) => Kind::Virtual,
        _ if nvme => Kind::Nvme,
        _ if number("queue/rotational") == Some(1) => Kind::Hdd,
        _ => Kind::Ssd,
    };
    let serial = text(device.join("serial")).or_else(|| text(block.join("serial"))).or_else(|| vpd_serial(&device));
    let world = text(block.join("wwid")).or_else(|| text(device.join("wwid")));
    let plain = |t: String| {
        let t: String = t.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
        let t = t.split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-");
        Some(t).filter(|t| (4..=70).contains(&t.len()))
    };
    let id = serial.clone().and_then(plain).or_else(|| world.and_then(plain)).unwrap_or_else(|| name.clone());
    Some(Found { name, id, model, serial, size, kind })
}

/// The devices of a drive and what is made with them: partitions, LVM, RAID, encryption.
fn made_with(sys: &Path, name: &str) -> BTreeSet<String> {
    let (mut out, mut left, mut met) = (BTreeSet::new(), vec![sys.join("block").join(name)], BTreeSet::new());
    while let Some(dir) = left.pop() {
        let Ok(real) = dir.canonicalize() else { continue };
        if met.len() > 4096 || !met.insert(real) {
            continue;
        }
        out.extend(text(dir.join("dev")));
        let inside = |d: &Path| std::fs::read_dir(d).into_iter().flatten().flatten().collect::<Vec<_>>();
        left.extend(inside(&dir).into_iter().map(|e| e.path()).filter(|p| p.join("partition").exists()));
        left.extend(inside(&dir.join("holders")).into_iter().map(|e| sys.join("class/block").join(e.file_name())));
    }
    out
}

/// `major:minor` and folder of each mount, from `/proc/self/mountinfo`.
fn mounts(text: &str) -> Vec<(String, String)> {
    let plain = |t: &str| t.replace("\\040", " ").replace("\\011", "\t").replace("\\012", "\n").replace("\\134", "\\");
    text.lines().filter_map(|l| {
        let mut f = l.split(' ');
        // Its number, its parent, the device, the folder inside it and where it is mounted.
        let (device, root, at) = (f.nth(2)?, f.next()?, f.next()?);
        // The others are the same thing seen from somewhere else.
        (root == "/" || root.starts_with("/@")).then(|| (device.to_string(), plain(at)))
    }).collect()
}

/// The drives that the kernel sees, without asking them anything.
pub fn list(sys: &Path) -> Result<Vec<Found>, String> {
    let block = sys.join("block");
    let mut names: Vec<String> = std::fs::read_dir(&block).map_err(|e| format!("the drives of the node cannot be listed: {e}"))?.flatten().filter_map(|e| e.file_name().into_string().ok()).collect();
    names.sort();
    let mut found: Vec<Found> = vec![];
    for mut f in names.into_iter().take(MAX_DRIVES).filter_map(|n| describe(&block.join(&n), n)) {
        // Two parts of the same NVMe drive, or cheap USB cases that all have the same number.
        if found.iter().any(|o| o.id == f.id) {
            f.id = format!("{}-{}", f.id, f.name);
        }
        found.push(f);
    }
    Ok(found)
}

fn ask(places: &Places, name: &str, nvme: bool) -> Report {
    let device = places.dev.join(name);
    #[cfg(target_os = "linux")]
    if nvme {
        return match crate::nvme::read(&device) {
            Ok(page) => health::nvme(&page),
            Err(e) => Report::silent(e),
        };
    }
    let _ = nvme;
    let Some(tool) = find(places.tools.as_deref(), "smartctl") else {
        return Report::silent("smartctl, which reads this kind of drive, is not installed. It is in the package smartmontools");
    };
    let device = device.to_string_lossy();
    // It does not wake the drive up, and none of this writes to it.
    match run(&tool, &["--json", "--all", "--log=devstat", "--nocheck=standby", "--", &device], LIMIT, 4 << 20) {
        Ok(out) => serde_json::from_slice(&out).map_or_else(|_| Report::silent("The answer of smartctl is not understood. It has to be version 7 or later"), |v| health::smartctl(&v)),
        Err(e) => Report::silent(e),
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

impl Watcher {
    pub fn new(places: Places) -> Self {
        Self { places, shelf: Arc::default(), patience: PATIENCE }
    }

    /// Asks each drive in a thread of its own. One that hangs is not asked again until it answers,
    /// and does not hold up the others.
    fn ask_all(&self, found: &[Found]) {
        let mut seen = self.shelf.seen.lock().unwrap_or_else(|e| e.into_inner());
        seen.retain(|id, s| s.asking.is_some() || found.iter().any(|f| f.id == *id));
        for f in found {
            let s = seen.entry(f.id.clone()).or_default();
            if s.asking.is_some() || s.last.as_ref().is_some_and(|(_, at)| at.elapsed() < FRESH) {
                continue;
            }
            s.asking = Some(Instant::now());
            let (places, shelf, name, id) = (self.places.clone(), self.shelf.clone(), f.name.clone(), f.id.clone());
            std::thread::spawn(move || {
                let r = std::panic::catch_unwind(|| ask(&places, &name, name.starts_with("nvme"))).unwrap_or_else(|_| Report::silent("Its answer is not understood"));
                let mut seen = shelf.seen.lock().unwrap_or_else(|e| e.into_inner());
                let s = seen.entry(id).or_default();
                if r.health() != Health::Unknown {
                    s.known = Some((r.clone(), now()));
                }
                (s.asking, s.last) = (None, Some((r, Instant::now())));
                drop(seen);
                shelf.done.notify_all();
            });
        }
        let since = Instant::now();
        while found.iter().any(|f| seen.get(&f.id).is_some_and(|s| s.asking.is_some())) {
            let Some(left) = self.patience.checked_sub(since.elapsed()) else { break };
            seen = self.shelf.done.wait_timeout(seen, left).unwrap_or_else(|e| e.into_inner()).0;
        }
    }

    pub fn look(&self) -> Result<Drives, String> {
        let found = list(&self.places.sys)?;
        self.ask_all(&found);
        let mounts = mounts(&std::fs::read_to_string(&self.places.mounts).unwrap_or_default());
        let seen = self.shelf.seen.lock().unwrap_or_else(|e| e.into_inner());
        let drives = found.into_iter().map(|f| {
            let s = seen.get(&f.id);
            let hung = s.and_then(|s| s.asking).is_some_and(|t| t.elapsed() >= self.patience);
            let last = if hung { None } else { s.and_then(|s| s.last.as_ref()).map(|(r, _)| r) };
            let known = s.and_then(|s| s.known.as_ref());
            let asleep = last.is_some_and(|r| r.silent.as_deref() == Some(health::ASLEEP));
            // One that sleeps is as it was when it was awake.
            let (report, read) = match (last, known) {
                (Some(_), Some((r, at))) if asleep => (r.clone(), Some(*at)),
                (Some(r), k) => (r.clone(), k.filter(|_| r.health() != Health::Unknown).map(|k| k.1)),
                (None, _) => (Report::silent("It does not answer. A drive that hangs is often about to fail"), None),
            };
            self.tell(f, report, read, asleep && read.is_some(), &mounts)
        });
        let drives = drives.collect();
        Ok(Drives { drives, smartctl: find(self.places.tools.as_deref(), "smartctl").is_some() })
    }

    fn tell(&self, f: Found, r: Report, read: Option<u64>, asleep: bool, mounts: &[(String, String)]) -> Drive {
        let devices = made_with(&self.places.sys, &f.name);
        let on: BTreeSet<String> = mounts.iter().filter(|(d, _)| devices.contains(d)).map(|(_, at)| at.clone()).collect();
        let (mut health, mut why, mut notes) = (r.health(), r.why(), r.notes);
        if asleep {
            notes.push(format!("{}. This is how it was the last time", health::ASLEEP));
        }
        // Whoever makes it up says that all is well: only a fault is worth believing.
        if f.kind == Kind::Virtual && matches!(health, Health::Good | Health::Unknown) {
            (health, why) = (Health::Unknown, vec!["It is a drive given by a hypervisor. The health of the real one is only known there".into()]);
        }
        Drive {
            name: f.name, id: f.id, model: f.model, serial: f.serial, size: f.size, kind: f.kind, health, why, notes, read,
            celsius: r.celsius, hours: r.hours, used: r.used, written: r.written, replaced: r.replaced, waiting: r.waiting, errors: r.errors,
            mounts: on.into_iter().collect(), devices: devices.into_iter().collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    /// A node made of files, with a smartctl that answers what is in `NAME.json`.
    struct Lab(PathBuf);

    impl Lab {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("oxhive-node-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            for d in ["sys/block", "sys/class/block", "dev", "tools"] {
                std::fs::create_dir_all(dir.join(d)).unwrap();
            }
            std::fs::write(dir.join("mounts"), "").unwrap();
            Self(dir)
        }

        fn write(&self, file: &str, text: &str) {
            let p = self.0.join(file);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }

        fn drive(&self, name: &str, model: &str, serial: &str, dev: &str) {
            for (f, t) in [("dev", dev), ("size", "2000000"), ("queue/rotational", "1"), ("device/model", model), ("device/serial", serial)] {
                self.write(&format!("sys/block/{name}/{f}"), t);
            }
        }

        fn smartctl(&self, script: &str) {
            let p = self.0.join("tools/smartctl");
            // One that is running cannot be written.
            let new = self.0.join("tools/new");
            std::fs::write(&new, format!("#!/bin/sh\nfor d; do :; done\nn=${{d##*/}}\n{script}\n")).unwrap();
            std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755)).unwrap();
            std::fs::rename(new, p).unwrap();
        }

        fn watcher(&self, patience: Duration) -> Watcher {
            let places = Places { sys: self.0.join("sys"), dev: self.0.join("dev"), mounts: self.0.join("mounts"), tools: Some(self.0.join("tools")) };
            Watcher { places, shelf: Arc::default(), patience }
        }
    }

    impl Drop for Lab {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const GOOD: &str = r#"{"smartctl":{"exit_status":0},"smart_status":{"passed":true},"ata_smart_attributes":{"table":[{"id":197,"raw":{"string":"0"}}]}}"#;
    const ASLEEP: &str = r#"{"smartctl":{"exit_status":2,"messages":[{"string":"Device is in STANDBY mode, exit(2)"}]}}"#;
    const LONG: Duration = Duration::from_secs(20);

    #[test]
    fn finds_the_drives_and_what_is_on_them() {
        let lab = Lab::new("find");
        lab.drive("sda", "ACME 4000", "A 1/B", "8:0");
        lab.write("sys/block/sda/sda1/partition", "1");
        lab.write("sys/block/sda/sda1/dev", "8:1");
        std::fs::create_dir_all(lab.0.join("sys/block/sda/sda1/holders")).unwrap();
        lab.write("sys/block/dm-0/dev", "253:0");
        lab.write("sys/block/dm-0/size", "100");
        symlink(lab.0.join("sys/block/dm-0"), lab.0.join("sys/class/block/dm-0")).unwrap();
        symlink(lab.0.join("sys/block/dm-0"), lab.0.join("sys/block/sda/sda1/holders/dm-0")).unwrap();
        lab.drive("sdb", "QEMU HARDDISK", "virt1", "8:16");
        lab.drive("sr0", "DVD", "dvd00", "11:0");
        lab.drive("sdc", "EMPTY READER", "read1", "8:32");
        lab.write("sys/block/sdc/size", "0");
        // The same number twice.
        lab.drive("sdd", "ACME 4000", "A 1/B", "8:48");
        lab.write("mounts", "1 0 253:0 / / rw - ext4 /dev/dm-0 rw\n2 1 8:1 / /mnt/my\\040disks rw - ext4 /dev/sda1 rw\n3 1 0:40 / /mnt/nas rw - nfs a:/b rw\n4 1 253:0 /var/x /mnt/again rw - ext4 /dev/dm-0 rw\n");
        lab.smartctl(&format!("echo '{GOOD}'"));
        let d = lab.watcher(LONG).look().unwrap();
        assert!(d.smartctl);
        let [a, b, c] = &d.drives[..] else { panic!("{d:?}") };
        assert_eq!((a.name.as_str(), a.id.as_str(), a.size, a.kind, a.health), ("sda", "A-1-B", 1_024_000_000, Kind::Hdd, Health::Good));
        assert_eq!((a.mounts.as_slice(), a.devices.as_slice()), (&["/".to_string(), "/mnt/my disks".into()][..], &["253:0".to_string(), "8:0".into(), "8:1".into()][..]));
        // What a hypervisor says of its drives is not a fact about any drive.
        assert_eq!((b.kind, b.health), (Kind::Virtual, Health::Unknown));
        assert!(b.why[0].contains("hypervisor"));
        assert_eq!(c.id, "A-1-B-sdd");
    }

    #[test]
    fn without_smartctl_nothing_is_said_to_be_good() {
        let lab = Lab::new("none");
        lab.drive("sda", "ACME 4000", "A1234", "8:0");
        let d = lab.watcher(LONG).look().unwrap();
        assert_eq!((d.smartctl, d.drives[0].health, d.drives[0].read), (false, Health::Unknown, None));
        assert!(d.drives[0].why[0].contains("smartmontools"));
        for bad in ["exit 1", "echo '{'", "echo '[]'", "echo 'smartctl 6.6'"] {
            lab.smartctl(bad);
            assert_eq!(lab.watcher(LONG).look().unwrap().drives[0].health, Health::Unknown, "{bad}");
        }
    }

    #[test]
    fn one_that_hangs_holds_nobody_up_and_is_asked_only_once() {
        let lab = Lab::new("hang");
        lab.drive("sda", "ACME", "AAAA", "8:0");
        lab.drive("sdb", "ACME", "BBBB", "8:16");
        let count = lab.0.join("count");
        lab.smartctl(&format!("if [ $n = sda ]; then echo x >> {}; exec sleep 3; fi; echo '{GOOD}'", count.display()));
        let w = lab.watcher(Duration::from_millis(700));
        for _ in 0..3 {
            let begun = Instant::now();
            let d = w.look().unwrap().drives;
            assert!(begun.elapsed() < Duration::from_secs(2));
            assert_eq!((d[0].health, d[1].health), (Health::Unknown, Health::Good));
            assert!(d[0].why[0].contains("does not answer"), "{:?}", d[0].why);
        }
        assert_eq!(std::fs::read_to_string(count).unwrap().lines().count(), 1);
    }

    #[test]
    fn one_that_sleeps_is_as_it_was() {
        let lab = Lab::new("sleep");
        lab.drive("sda", "ACME", "AAAA", "8:0");
        lab.smartctl(&format!("echo '{ASLEEP}'"));
        let w = lab.watcher(LONG);
        let again = |w: &Watcher| {
            w.shelf.seen.lock().unwrap().values_mut().for_each(|s| s.last = None);
            w.look().unwrap().drives.remove(0)
        };
        // Never seen awake: nothing is known.
        let d = again(&w);
        assert_eq!((d.health, d.read), (Health::Unknown, None));
        assert!(d.why[0].contains("asleep"));
        lab.smartctl(&format!("echo '{GOOD}'"));
        assert_eq!(again(&w).health, Health::Good);
        lab.smartctl(&format!("echo '{ASLEEP}'"));
        let d = again(&w);
        assert!(d.health == Health::Good && d.read.is_some() && d.notes[0].contains("the last time"));
        // Awake and silent is another matter.
        lab.smartctl("exit 1");
        assert_eq!(again(&w).health, Health::Unknown);
    }
}
