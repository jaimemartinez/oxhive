//! The cards of the node, and which of them can be given: what the hardware keeps apart from the rest
//! (its group of the IOMMU), what the node uses, and what goes with each one.

use crate::proto::{Bus, By, Device, Id};
use crate::usb::{Made, Places, Plugged, busy, clean, names, number, text, user};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

/// The driver that hands a card over instead of using it.
pub const DRIVER: &str = "vfio-pci";

/// One of the functions of a card, which for the kernel is a device.
#[derive(Clone, Debug)]
pub struct Part {
    /// `0000:01:00.1`
    pub address: String,
    pub dir: PathBuf,
    class: u32,
    vendor: u16,
    product: u16,
    group: Option<u32>,
}

impl Part {
    fn read(address: String, dir: PathBuf) -> Option<Self> {
        let n = |f: &str| u32::from_str_radix(text(dir.join(f))?.trim_start_matches("0x"), 16).ok();
        let group = fs::read_link(dir.join("iommu_group")).ok().and_then(|g| g.file_name()?.to_str()?.parse().ok());
        Some(Self { class: n("class")?, vendor: n("vendor")? as u16, product: n("device")? as u16, group, address, dir })
    }

    pub fn driver(&self) -> Option<String> {
        Some(fs::read_link(self.dir.join("driver")).ok()?.file_name()?.to_string_lossy().into_owned())
    }

    fn slot(&self) -> &str {
        self.address.rsplit_once('.').map_or(&self.address, |(s, _)| s)
    }

    /// A way to other cards.
    fn way(&self) -> bool {
        self.class >> 8 == 0x0604
    }

    /// What the computer itself is made of.
    fn chipset(&self) -> bool {
        matches!(self.class >> 16, 0x05 | 0x06 | 0x08 | 0x0b) || matches!(self.class >> 8, 0x0c05 | 0x1101 | 0x1180)
    }

    /// In the order in which it says what a card is for.
    fn what(&self) -> (u8, &'static str) {
        match (self.class >> 16, self.class >> 8 & 0xff) {
            (0x03, _) => (1, "Graphics card"),
            (0x12, _) => (2, "Accelerator"),
            (0x01, 0x08) => (3, "NVMe drive"),
            (0x01, _) => (4, "Drive controller"),
            (0x02 | 0x0d, _) => (5, "Network card"),
            (0x0c, 0x03) => (6, "USB controller"),
            (0x04, 0x01 | 0x03) => (7, "Sound"),
            (0x04, _) => (8, "Video capture"),
            (0x07, _) => (9, "Serial port"),
            _ => (10, "Other"),
        }
    }
}

/// What is given at once: the functions of a card that the hardware does not keep apart.
#[derive(Clone, Debug)]
pub struct Card {
    pub parts: Vec<Part>,
    /// From the first bus inwards. The numbers of the others change when a card is added.
    pub port: String,
    /// The rest of its group, which would have to go with it.
    others: Vec<Part>,
}

impl Card {
    pub fn name(&self) -> &str {
        &self.parts[0].address
    }

    pub fn group(&self) -> Option<u32> {
        self.parts[0].group
    }

    /// The node that opens it, which is there while its driver is `DRIVER`.
    pub fn node(&self, at: &Places) -> Option<PathBuf> {
        self.group().map(|g| at.dev.join(format!("vfio/{g}")))
    }

    pub fn is(&self, id: &Id) -> bool {
        let p = &self.parts[0];
        (id.bus, id.vendor, id.product) == (Bus::Pci, p.vendor, p.product) && id.by == By::Port(self.port.clone())
    }

    /// The part that says what it is for.
    fn main(&self) -> &Part {
        self.parts.iter().min_by_key(|p| p.what().0).unwrap_or(&self.parts[0])
    }

    pub fn screen(&self) -> bool {
        self.parts.iter().any(|p| p.class >> 16 == 3)
    }

    fn made(&self) -> Vec<Made> {
        let mut out = vec![];
        for p in &self.parts {
            Made::find(&p.dir, &["block", "net", "tty", "drm", "graphics", "sound", "nvme"], 9, &mut out);
        }
        out
    }

    /// The disks that the node sees through it. One of NVMe with several ways has its name apart from them.
    fn blocks(&self, at: &Places) -> Vec<Made> {
        let mut out = vec![];
        for m in self.made() {
            if m.class == "block" {
                out.push(m);
            } else if m.class == "nvme" {
                for n in names(&m.dir).into_iter().filter(|n| n.starts_with("nvme") && n.contains('n')) {
                    let hidden = n.strip_prefix("nvme").and_then(|r| r.split_once('c')).and_then(|(i, r)| Some(format!("nvme{i}n{}", r.split_once('n')?.1)));
                    let name = hidden.unwrap_or_else(|| n.clone());
                    let known = at.sys.join("class/block").join(&name);
                    let dir = fs::canonicalize(&known).unwrap_or_else(|_| m.dir.join(&n));
                    if dir.join("dev").exists() {
                        out.push(Made { class: "block".into(), name, dir });
                    }
                }
            }
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        out.dedup_by(|a, b| a.name == b.name);
        out
    }

    pub fn disks(&self, at: &Places) -> Vec<PathBuf> {
        self.blocks(at).iter().map(|m| at.dev.join(&m.name)).collect()
    }

    fn title_of(p: &Part, at: &Places) -> String {
        let known: BTreeMap<_, _> = fs::read_to_string(at.udev.join(format!("+pci:{}", p.address))).unwrap_or_default()
            .lines().filter_map(|l| l.strip_prefix("E:")?.split_once('=').map(|(k, v)| (k.to_string(), clean(v)))).collect();
        let get = |k: &str| known.get(k).filter(|t| !t.is_empty());
        match (get("ID_VENDOR_FROM_DATABASE"), get("ID_MODEL_FROM_DATABASE")) {
            (Some(v), Some(m)) => format!("{v} {m}"),
            (Some(v), None) => format!("{v} (model {:04x})", p.product),
            _ => format!("Unnamed ({:04x}:{:04x})", p.vendor, p.product),
        }
    }

    pub fn title(&self, at: &Places) -> String {
        Self::title_of(self.main(), at)
    }

    fn place(&self, at: &Places) -> String {
        let slots = at.sys.join("bus/pci/slots");
        let slot = names(&slots).into_iter().find(|n| text(slots.join(n).join("address")).as_deref() == Some(self.parts[0].slot()));
        slot.map_or_else(|| "Inside the node".into(), |s| format!("Slot {} of the node", clean(&s)))
    }

    /// Why the node cannot do without it, or the hardware does not allow it. `usb` is what is plugged in the node.
    pub fn why(&self, at: &Places, usb: &[(Plugged, bool)]) -> Option<String> {
        if self.parts.iter().any(Part::chipset) {
            return Some("It is part of what the node is made of".into());
        }
        let Some(group) = self.group() else {
            return Some("The node cannot keep a card apart from its own memory: turn on the IOMMU in its firmware (VT-d or AMD-Vi). If it is already on, start its Linux with intel_iommu=on".into());
        };
        if !self.others.is_empty() {
            let l: Vec<_> = self.others.iter().map(|p| format!("{} ({})", Self::title_of(p, at), p.address)).collect();
            return Some(format!("The node cannot keep it apart from: {}. In another slot it may be possible", l.join(", ")));
        }
        if self.parts.iter().any(|p| text(p.dir.join("boot_vga")).as_deref() == Some("1")) {
            return Some("It is the screen of the node".into());
        }
        if self.parts.iter().any(|p| number(p.dir.join("sriov_numvfs"), 10).is_some_and(|n| n > 0)) {
            return Some("The node has it divided in several (SR-IOV)".into());
        }
        let blocks = self.blocks(at);
        if let Some(why) = blocks.iter().find_map(|m| busy(at, m)) {
            return Some(why);
        }
        let made = self.made();
        for m in &made {
            let why = match m.class.as_str() {
                "net" => m.network(),
                "graphics" => Some("It is the screen of the node".into()),
                "tty" if text(at.proc.join("consoles")).is_some_and(|t| t.lines().any(|l| l.split_whitespace().next() == Some(&m.name))) => Some(format!("It is the console of the node ({})", m.name)),
                _ => None,
            };
            if why.is_some() {
                return why;
            }
        }
        for (d, given) in usb.iter().filter(|(d, _)| self.parts.iter().any(|p| d.dir.starts_with(&p.dir))) {
            if let Some(why) = if *given { Some("A machine has it".into()) } else { d.why(at) } {
                return Some(format!("{} is plugged in it. {why}", d.title(at)));
            }
        }
        let mut open: BTreeMap<String, String> = made.iter().chain(&blocks).filter(|m| ["tty", "drm", "sound", "block"].contains(&m.class.as_str())).filter_map(|m| Some((text(m.dir.join("dev"))?, m.name.clone()))).collect();
        let drivers: BTreeSet<_> = self.parts.iter().filter_map(Part::driver).collect();
        if drivers.contains("nvidia") {
            // The driver of its maker does not say which one of them a program has.
            open.extend((0..255).map(|n| (format!("195:{n}"), "nvidia".to_string())));
        }
        if let Some((who, what)) = user(at, &open.iter().map(|(k, v)| (k.clone(), v.as_str())).collect()) {
            return Some(format!("The program {who} of the node is using it ({what})"));
        }
        if !at.sys.join("bus/pci/drivers").join(DRIVER).exists() {
            return Some(format!("The node has not loaded the driver that gives cards to machines ({DRIVER})"));
        }
        // Somebody else prepared it, and is using it.
        if drivers.contains(DRIVER) && self.node(at).is_some_and(|n| n.exists() && !free(&n)) {
            return Some(format!("Another program of the node has it (group {group})"));
        }
        None
    }

    fn notes(&self, at: &Places, usb: &[(Plugged, bool)]) -> Vec<String> {
        let mut out = vec!["The node sets aside all the memory of the machine from its start, whether its system uses it or not".to_string()];
        let main = self.main().address.clone();
        let more: Vec<_> = self.parts.iter().filter(|p| p.address != main).map(|p| Self::title_of(p, at)).collect();
        if !more.is_empty() {
            out.push(format!("With it goes: {}", more.join(", ")));
        }
        let inside: Vec<_> = usb.iter().filter(|(d, _)| self.parts.iter().any(|p| d.dir.starts_with(&p.dir))).map(|(d, _)| d.title(at)).collect();
        if !inside.is_empty() {
            out.push(format!("With it goes what is plugged in it: {}", inside.join(", ")));
        }
        if self.parts.iter().any(|p| fs::read_to_string(p.dir.join("reset_method")).is_ok_and(|t| t.trim().is_empty()) || !p.dir.join("reset").exists()) {
            out.push("It cannot be started afresh by itself: after the machine is switched off it may not work again until the node is restarted".into());
        }
        if self.screen() {
            out.push("The machine has to start with UEFI for the card to show anything".into());
            out.push("The node does not use it again until it is restarted, although other machines can".into());
        }
        out
    }

    pub fn device(&self, at: &Places, usb: &[(Plugged, bool)], given: bool) -> Device {
        let p = &self.parts[0];
        Device {
            bus: Bus::Pci, serial: None, twins: false, port: Id { bus: Bus::Pci, vendor: p.vendor, product: p.product, by: By::Port(self.port.clone()) },
            name: self.title(at), what: self.main().what().1.into(), place: self.place(at), number: p.address.clone(),
            why: if given { Some("A machine has it".into()) } else { self.why(at, usb) }, notes: self.notes(at, usb), given,
        }
    }
}

/// Only one program at a time can have it open.
pub fn free(node: &Path) -> bool {
    fs::File::options().read(true).write(true).open(node).is_ok()
}

/// The way from the first bus: `0000:00/01.0/00.0`.
fn port(dir: &Path) -> Option<String> {
    let mut steps = vec![];
    for step in dir.iter().filter_map(|s| s.to_str()) {
        if let Some(root) = step.strip_prefix("pci") {
            steps = vec![root.to_string()];
        } else if !steps.is_empty() {
            steps.push(step.rsplit_once(':')?.1.to_string());
        }
    }
    (steps.len() > 1).then(|| steps.join("/"))
}

pub fn all(at: &Places) -> std::io::Result<Vec<Card>> {
    let list = match fs::read_dir(at.sys.join("bus/pci/devices")) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        l => l?,
    };
    let mut parts: Vec<_> = list.flatten().filter_map(|e| Part::read(e.file_name().to_string_lossy().into_owned(), fs::canonicalize(e.path()).ok()?)).collect();
    parts.sort_by(|a, b| a.address.cmp(&b.address));
    let mut cards: Vec<Card> = vec![];
    for p in parts.iter().filter(|p| !p.way()) {
        if let Some(c) = cards.iter_mut().find(|c| c.parts[0].slot() == p.slot() && c.parts[0].group == p.group) {
            c.parts.push(p.clone());
        } else if let Some(port) = port(&p.dir) {
            cards.push(Card { parts: vec![p.clone()], port, others: vec![] });
        }
    }
    for c in &mut cards {
        let mine = c.parts[0].clone();
        c.others = parts.iter().filter(|p| mine.group.is_some() && p.group == mine.group && p.slot() != mine.slot() && !p.way()).cloned().collect();
    }
    // Nobody looks for these.
    cards.retain(|c| !c.parts.iter().all(Part::chipset));
    Ok(cards)
}
