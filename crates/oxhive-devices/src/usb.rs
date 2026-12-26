//! The devices of USB, as the kernel tells them in /sys, and what the node does with each one.

use crate::proto::{Bus, By, Device, Id, plain};
use rustix::fs::OFlags;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

/// Where the node says things. The tests have their own.
#[derive(Clone, Debug)]
pub struct Places {
    pub sys: PathBuf,
    pub proc: PathBuf,
    pub dev: PathBuf,
    /// What udev knows of each device, from its list of makers.
    pub udev: PathBuf,
}

impl Default for Places {
    fn default() -> Self {
        Self { sys: "/sys".into(), proc: "/proc".into(), dev: "/dev".into(), udev: "/run/udev/data".into() }
    }
}

pub(crate) fn text(file: impl AsRef<Path>) -> Option<String> {
    let t = fs::read_to_string(file).ok()?;
    Some(t.trim().to_string()).filter(|t| !t.is_empty())
}

pub(crate) fn number(file: impl AsRef<Path>, radix: u32) -> Option<u32> {
    u32::from_str_radix(&text(file)?, radix).ok()
}

/// The device writes its own names: only what can be shown is kept.
pub(crate) fn clean(t: &str) -> String {
    let t: String = t.chars().map(|c| if c.is_control() || matches!(c, '\u{fffd}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}') { ' ' } else { c }).collect();
    t.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(80).collect::<String>().trim().to_string()
}

pub(crate) fn names(dir: &Path) -> Vec<String> {
    let mut l: Vec<_> = fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    l.sort();
    l
}

/// One that is plugged in.
#[derive(Clone, Debug)]
pub struct Plugged {
    /// As in /sys/bus/usb/devices: `1-3.2`.
    pub name: String,
    /// Its folder there, without links.
    pub dir: PathBuf,
    pub vendor: u16,
    pub product: u16,
    pub serial: Option<String>,
    pub port: String,
    pub bus: u32,
    pub dev: u32,
}

/// Something that the node made with it: `block`, `net`, `tty`, and its name.
pub(crate) struct Made {
    pub class: String,
    pub name: String,
    pub dir: PathBuf,
}

impl Made {
    /// Where it is inside of a device. Links are not followed.
    pub fn find(dir: &Path, classes: &[&str], depth: u32, out: &mut Vec<Self>) {
        for e in fs::read_dir(dir).into_iter().flatten().flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())) {
            let class = e.file_name().to_string_lossy().into_owned();
            if classes.contains(&class.as_str()) {
                out.extend(names(&e.path()).into_iter().map(|n| (n.clone(), e.path().join(n))).filter(|(_, d)| d.is_dir()).map(|(name, dir)| Self { class: class.clone(), name, dir }));
            } else if depth > 0 {
                Self::find(&e.path(), classes, depth - 1, out);
            }
        }
    }

    /// Why a card of the network cannot be taken.
    pub fn network(&self) -> Option<String> {
        let up = text(self.dir.join("flags")).and_then(|f| u32::from_str_radix(f.trim_start_matches("0x"), 16).ok()).is_none_or(|f| f & 1 == 1);
        (up || self.dir.join("master").exists()).then(|| format!("The node uses it for the network ({}). Turn that connection off first", self.name))
    }
}

impl Plugged {
    fn read(name: &str, dir: PathBuf) -> Option<Self> {
        let n = |f: &str, radix| number(dir.join(f), radix);
        // A hub is only a way to others.
        if n("bDeviceClass", 16)? == 9 {
            return None;
        }
        let ports = name.split_once('-')?.1;
        let root = dir.ancestors().find(|d| d.file_name().is_some_and(|f| f.to_string_lossy().starts_with("usb")))?;
        let controller = root.parent()?;
        // A controller has one for the fast ones and another for the rest, always in the same order.
        // The numbers that the kernel gives them depend on which controller was ready first.
        let mut roots: Vec<u32> = names(controller).iter().filter_map(|f| f.strip_prefix("usb")?.parse().ok()).collect();
        roots.sort();
        let mine: u32 = root.file_name()?.to_str()?.strip_prefix("usb")?.parse().ok()?;
        let port = format!("{}/{}/{ports}", controller.file_name()?.to_str()?, roots.iter().position(|r| *r == mine)?);
        // Some makers put the same in all of them, which is found out later, or nothing readable.
        let serial = text(dir.join("serial")).filter(|s| plain(s) && s.bytes().any(|b| b != b'0'));
        Some(Self { name: name.into(), vendor: n("idVendor", 16)? as u16, product: n("idProduct", 16)? as u16, serial, port, bus: n("busnum", 10)?, dev: n("devnum", 10)?, dir })
    }

    pub fn number(&self) -> String {
        format!("{}:{}", self.bus, self.dev)
    }

    pub fn is(&self, id: &Id) -> bool {
        (id.bus, id.vendor, id.product) == (Bus::Usb, self.vendor, self.product) && match &id.by {
            By::Serial(s) => self.serial.as_ref() == Some(s),
            By::Port(p) => self.port == *p,
        }
    }

    pub fn node(&self, at: &Places) -> PathBuf {
        at.dev.join(format!("bus/usb/{:03}/{:03}", self.bus, self.dev))
    }

    /// Its parts, each with its own driver: `1-3.2:1.0`.
    pub fn interfaces(&self) -> Vec<(String, PathBuf)> {
        names(&self.dir).into_iter().filter(|f| f.strip_prefix(&self.name).is_some_and(|r| r.starts_with(':'))).map(|f| (f.clone(), self.dir.join(f))).collect()
    }

    /// The driver of each part that has one.
    pub fn drivers(&self) -> Vec<(String, PathBuf)> {
        self.interfaces().into_iter().filter_map(|(name, dir)| Some((name, fs::canonicalize(dir.join("driver")).ok()?))).collect()
    }

    fn made(&self) -> Vec<Made> {
        let mut out = vec![];
        for (_, dir) in self.interfaces() {
            // A serial port is one level deeper, inside another folder with its name.
            Made::find(&dir, &["block", "net", "tty", "input", "video4linux", "bluetooth"], 6, &mut out);
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        out
    }

    /// The disks that the node sees in it.
    pub fn disks(&self, at: &Places) -> Vec<PathBuf> {
        self.made().iter().filter(|m| m.class == "block").map(|m| at.dev.join(&m.name)).collect()
    }

    fn what(&self, made: &[Made]) -> &'static str {
        let has = |c: &str| made.iter().any(|m| m.class == c);
        let mut parts = BTreeSet::new();
        for (_, dir) in self.interfaces() {
            let n = |f: &str| number(dir.join(f), 16).unwrap_or(0);
            let fido = names(&dir).iter().any(|f| fs::read(dir.join(f).join("report_descriptor")).is_ok_and(|d| d.starts_with(&[0x06, 0xd0, 0xf1])));
            parts.insert(match (n("bInterfaceClass"), n("bInterfaceSubClass"), n("bInterfaceProtocol")) {
                _ if fido => 1,
                (0x0b, ..) => 2,
                (0xe0, 1, 1) => 3,
                (0x0e, ..) => 4,
                (0x07, ..) => 5,
                (0x08, ..) => 6,
                (0x06, ..) => 7,
                (0x01, ..) => 8,
                (0x03, _, 1) => 11,
                (0x03, _, 2) => 12,
                (0x03, ..) => 13,
                _ => 14,
            });
        }
        match parts.first() {
            Some(1) => "Security key",
            Some(2) => "Smart card reader",
            Some(3) => "Bluetooth",
            Some(4) => "Camera",
            Some(5) => "Printer",
            Some(6) => "Drive",
            Some(7) => "Phone or camera",
            _ if has("net") => "Network card",
            Some(8) => "Sound",
            _ if has("tty") => "Serial port",
            Some(11) => "Keyboard",
            Some(12) => "Mouse",
            Some(13) => "Input device",
            _ => "Other",
        }
    }

    /// Its own words or, without them, what the list of makers says.
    pub fn title(&self, at: &Places) -> String {
        let known: BTreeMap<_, _> = fs::read_to_string(at.udev.join(format!("c189:{}", (self.bus - 1) * 128 + self.dev - 1))).unwrap_or_default()
            .lines().filter_map(|l| l.strip_prefix("E:")?.split_once('=').map(|(k, v)| (k.to_string(), clean(v)))).collect();
        let get = |file: &str, key: &str| text(self.dir.join(file)).map(|t| clean(&t)).filter(|t| !t.is_empty()).or_else(|| known.get(key).cloned().filter(|t| !t.is_empty()));
        match (get("manufacturer", "ID_VENDOR_FROM_DATABASE"), get("product", "ID_MODEL_FROM_DATABASE")) {
            (Some(m), Some(p)) if !p.to_lowercase().starts_with(&m.to_lowercase()) => format!("{m} {p}"),
            (_, Some(p)) => p,
            (Some(m), None) => format!("{m} (model {:04x})", self.product),
            (None, None) => format!("Unnamed ({:04x}:{:04x})", self.vendor, self.product),
        }
    }

    /// The firmware of some computers says on which side of the case each port is.
    fn place(&self, at: &Places) -> String {
        let ports: Vec<_> = self.name.split_once('-').map_or(vec![], |(_, p)| p.split('.').collect());
        let hub = self.dir.parent().unwrap_or(&self.dir);
        let port = |dir: &Path, n: &str| {
            let file = dir.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
            let (hub, port) = if let Some(bus) = file.strip_prefix("usb") { (format!("{bus}-0:1.0"), format!("usb{bus}-port{n}")) } else { (format!("{file}:1.0"), format!("{file}-port{n}")) };
            dir.join(hub).join(port)
        };
        let first = at.sys.join(format!("bus/usb/devices/usb{}", self.bus));
        let first = fs::canonicalize(first).unwrap_or_else(|_| hub.to_path_buf());
        let outer = port(&first, ports.first().unwrap_or(&"0"));
        let side = text(outer.join("physical_location/panel")).filter(|s| ["top", "bottom", "left", "right", "front", "back"].contains(&s.as_str()));
        let fixed = text(port(hub, ports.last().unwrap_or(&"0")).join("connect_type")).is_some_and(|t| t == "hardwired");
        let through = if ports.len() > 1 { " through a hub" } else { "" };
        match side {
            _ if fixed => "Inside the node".into(),
            Some(s) => format!("Port {}, {s} of the node{through}", ports.join(".")),
            None => format!("Port {} of bus {}{through}", ports.join("."), self.bus),
        }
    }

    /// Why the node cannot do without it now. What it says of others, it says from what the kernel knows.
    pub fn why(&self, at: &Places) -> Option<String> {
        let made = self.made();
        for m in &made {
            match m.class.as_str() {
                "block" => {
                    if let Some(why) = busy(at, m) {
                        return Some(why);
                    }
                }
                "net" => {
                    if let Some(why) = m.network() {
                        return Some(why);
                    }
                }
                "tty" if text(at.proc.join("consoles")).is_some_and(|t| t.lines().any(|l| l.split_whitespace().next() == Some(&m.name))) => {
                    return Some(format!("It is the console of the node ({})", m.name));
                }
                _ => {}
            }
        }
        if self.drivers().iter().any(|(_, d)| d.file_name().is_some_and(|n| n == "usbfs")) {
            return Some("A program of the node is using it".into());
        }
        self.program(at)
    }

    /// Which program has it open.
    pub fn program(&self, at: &Places) -> Option<String> {
        user(at, &self.made().iter().filter(|m| ["tty", "video4linux", "block"].contains(&m.class.as_str())).flat_map(numbers).collect())
    }

    pub fn device(&self, at: &Places, all: &[Self], given: bool) -> Device {
        let made = self.made();
        let id = |by| Id { bus: Bus::Usb, vendor: self.vendor, product: self.product, by };
        let serial = self.serial.clone().map(|s| id(By::Serial(s)));
        let twins = serial.as_ref().is_some_and(|id| all.iter().filter(|d| d.is(id)).count() > 1);
        let mut notes = vec![];
        let what = self.what(&made);
        if made.iter().any(|m| m.class == "input") && ["Keyboard", "Mouse", "Input device"].contains(&what) {
            notes.push("Whoever sits at the node cannot use it there while the machine has it".into());
        }
        Device {
            bus: Bus::Usb, serial, twins, port: id(By::Port(self.port.clone())), name: self.title(at), what: what.into(), place: self.place(at), number: self.number(),
            why: if given { Some("A machine has it".into()) } else { self.why(at) }, notes, given,
        }
    }
}

/// Whether the node has a disk of it in use: mounted, in a pool, as swap or part of another.
/// A disk with its partitions, or whatever it is.
fn with_parts(m: &Made) -> Vec<PathBuf> {
    let mut out = vec![m.dir.clone()];
    out.extend(names(&m.dir).into_iter().map(|n| m.dir.join(n)).filter(|d| d.join("partition").exists()));
    out
}

/// Its `major:minor`, and those of its partitions.
pub(crate) fn numbers(m: &Made) -> Vec<(String, String)> {
    with_parts(m).iter().filter_map(|d| Some((text(d.join("dev"))?, m.name.clone()))).collect()
}

pub(crate) fn busy(at: &Places, m: &Made) -> Option<String> {
    let parts = with_parts(m);
    let numbers: Vec<_> = parts.iter().filter_map(|d| text(d.join("dev"))).collect();
    // The first process sees the whole node, and this one may not.
    let mounts = fs::read_to_string(at.proc.join("1/mountinfo")).unwrap_or_default();
    let mounted = mounts.lines().map(|l| l.split(' ').collect::<Vec<_>>()).find(|f| f.len() > 4 && numbers.iter().any(|n| n == f[2]));
    if let Some(f) = mounted {
        return Some(format!("The node has it in use, in the folder {}. Unmount it first", clean(&f[4].replace("\\040", " "))));
    }
    if parts.iter().any(|d| !names(&d.join("holders")).is_empty()) {
        return Some(format!("The node has it in use, as part of another disk ({})", m.name));
    }
    match alone(&at.dev.join(&m.name)) {
        Err(e) if e.raw_os_error() == Some(rustix::io::Errno::BUSY.raw_os_error()) => Some(format!("The node has it in use ({})", m.name)),
        _ => None,
    }
}

/// Opens a disk so that nobody can mount it meanwhile.
pub fn alone(disk: &Path) -> std::io::Result<File> {
    File::options().read(true).custom_flags((OFlags::EXCL | OFlags::NONBLOCK).bits() as i32).open(disk)
}

/// udev looks at each disk for a moment when it appears, also with other programs (multipath) that it runs and
/// ends. That is not to use it. Only its own children count, whatever they are called: the same program run by a
/// person or by a service uses the disk, and one that udev started and stays has another parent.
fn of_udev(at: &Places, pid: &str) -> bool {
    let mut pid = pid.to_string();
    for _ in 0..4 {
        if text(at.proc.join(&pid).join("comm")).is_some_and(|c| ["systemd-udevd", "(udev-worker)"].contains(&c.as_str())) {
            return true;
        }
        let Some(up) = text(at.proc.join(&pid).join("status")).and_then(|s| Some(s.lines().find_map(|l| l.strip_prefix("PPid:"))?.trim().to_string())) else { return false };
        pid = up;
    }
    false
}

/// A program that has one of these open, by its `major:minor`.
pub(crate) fn user(at: &Places, devices: &BTreeMap<String, String>) -> Option<String> {
    if devices.is_empty() {
        return None;
    }
    let me = std::process::id().to_string();
    for pid in names(&at.proc).into_iter().filter(|n| n.bytes().all(|b| b.is_ascii_digit()) && *n != me) {
        for e in fs::read_dir(at.proc.join(&pid).join("fd")).into_iter().flatten().flatten() {
            // Only those: asking about a file of a network drive that is gone never ends.
            if !fs::read_link(e.path()).is_ok_and(|l| l.starts_with("/dev")) { continue }
            let Ok(m) = fs::metadata(e.path()) else { continue };
            let Some(name) = devices.get(&format!("{}:{}", rustix::fs::major(m.rdev()), rustix::fs::minor(m.rdev()))) else { continue };
            let who = text(at.proc.join(&pid).join("comm")).map_or(pid.clone(), |c| clean(&c));
            if !of_udev(at, &pid) {
                return Some(format!("The program {who} of the node is using it ({name})"));
            }
        }
    }
    None
}

pub fn all(at: &Places) -> std::io::Result<Vec<Plugged>> {
    let bus = at.sys.join("bus/usb/devices");
    let list = match fs::read_dir(&bus) {
        // This node has no USB.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        l => l?,
    };
    let mut out: Vec<_> = list.flatten().filter_map(|e| {
        let name = e.file_name().to_string_lossy().into_owned();
        // `usb1` is a controller, and `1-3:1.0` a part of a device.
        (name.contains('-') && !name.contains(':')).then(|| Plugged::read(&name, fs::canonicalize(e.path()).ok()?)).flatten()
    }).collect();
    out.sort_by(|a, b| a.port.cmp(&b.port));
    Ok(out)
}
