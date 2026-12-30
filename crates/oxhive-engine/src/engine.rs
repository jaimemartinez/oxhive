// Spec: docs/engine-specs/qmp.md
//! The program as those who give orders see it.
use crate::told::tell;
use crate::boards::{self, Board, Kept, Made, Wanted};
use crate::chars::{self, Char, Chars};
use crate::clock::Battery;
use crate::drives::{self, Drives, Joined};
use crate::ide::{self, Plugged};
use crate::line::Values;
use crate::moves::{self, Moves};
use crate::nets::{self, Nets};
use crate::roms::Folders;
use crate::heard::{Heard, Trouble, What};
use crate::processors::{Kvm, Processors};
use crate::exports::{self, Exports};
use crate::jobs::{self, Works};
use crate::numa::{self, Nodes, Numa};
use crate::{bitmaps, cpu, linux, models, moments, orders, people, smbios, things, tpm, tree};
use oxhive_engine_base::{Kind as Device, Machine, Opt, Options, Refused, Reset, Sink, Slot, Tell};
use crate::usb::Usb;
use oxhive_engine_boards::Pc;
use oxhive_engine_boards::board::{Buses, Processor, Thing};
use oxhive_engine_cards::NAMES;
use oxhive_engine_pci::{Function, lpc, mch, piix4pm};
use oxhive_engine_talk::json::{Json, Object, object};
use oxhive_engine_talk::objects::Tree;
use oxhive_engine_talk::qmp::{self, Event, Events, Fault, Order};
use oxhive_engine_talk::qtest::Around;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::Ordering::SeqCst;
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

pub struct Engine {
    pub board: &'static Board,
    pub wanted: Wanted,
    pub name: Option<String>,
    pub events: Arc<Events>,
    pub tree: Tree,
    pub chars: Chars,
    pub drives: Arc<Drives>,
    pub works: Works,
    pub exports: Exports,
    pub nets: Nets,
    pub moves: Moves,
    /// Which device has which one at the other end of its cable.
    pub cables: Vec<(String, Arc<Char>)>,
    /// What `-device` asks for.
    pub devices: Vec<Asked>,
    /// The drives of the controller of the board.
    pub plugged: Vec<Plugged>,
    /// Those that there are, also what was put in later.
    here: Mutex<Here>,
    /// The places that the guest let go: the number of their bus, and the device. Each one is once, however many times the guest says it.
    let_go: Arc<Mutex<BTreeSet<(u16, u8)>>>,
    pub tpm: Option<tpm::Tpm>,
    pub folders: Folders,
    /// How the processors are made. `None` if a test takes their place.
    kvm: Option<Kvm>,
    machine: Arc<OnceLock<Arc<Machine>>>,
    pc: Arc<Kept>,
    /// What is said of the nodes, and what came out when the machine was made: `None` inside if it has none.
    numa: Mutex<Numa>,
    nodes: OnceLock<Option<Nodes>>,
    /// The memories with a name that somebody has.
    pub busy: Mutex<BTreeSet<String>>,
    /// Those of the readers of smart cards.
    pub cards: Vec<Values>,
    usb: Mutex<Usb>,
    /// Of a board that has them.
    pub processors: OnceLock<Processors>,
    /// The places for processors, of a board that says them.
    pub places: OnceLock<Vec<Processor>>,
    /// What is in the memory after each reset.
    begins: OnceLock<Begins>,
    /// The line by which a person asks the guest to turn itself off, of a board that is no PC and has it.
    button: OnceLock<(Arc<Slot>, u16)>,
    /// The devices, by their whole path.
    paths: OnceLock<Vec<(String, Arc<Slot>)>>,
    /// What the guest asks for goes in by the first, and comes out by the second.
    heard: Heard,
    said: Mutex<Option<Receiver<(u64, What)>>>,
    now: Mutex<Now>,
    bell: Condvar,
    /// It waits for `cont`.
    stopped: bool,
}

pub struct Now {
    pub status: &'static str,
    /// Why it ends, once somebody asked for it: whether it was the guest, and the word of `ShutdownCause`.
    end: Option<(bool, &'static str)>,
    /// And whoever asked has its answer.
    end_said: bool,
    /// The number with which the program ends.
    code: u8,
    pub actions: Vec<(String, String)>,
}

impl Now {
    /// What a person wants to be done then.
    fn action(&self, when: &str, if_not: &'static str) -> String {
        self.actions.iter().rev().find(|(w, _)| w == when).map_or(if_not, |(_, a)| a).to_string()
    }
}

/// A device that somebody wants, before it is made.
pub struct Asked {
    pub kind: &'static Device,
    pub id: Option<String>,
    pub drive: Option<String>,
    pub netdev: Option<String>,
    /// Which of the cards of `-nic` it is.
    pub nic: Option<usize>,
    /// Who is at the other end of a console.
    pub chardev: Option<String>,
    pub options: Options,
}

#[derive(Default)]
struct Here {
    all: Vec<There>,
    /// Out of the machine, with something that they had asked of their drives under way. Their names are not free yet.
    leaving: Vec<There>,
    /// How many without a name there have been.
    nameless: usize,
}
impl Here {
    fn has(&self, id: &str) -> bool {
        self.all.iter().chain(&self.leaving).any(|d| d.id.as_deref() == Some(id))
    }
}

/// A device of the machine that somebody asked for.
struct There {
    id: Option<String>,
    /// In the tree.
    path: String,
    kind: &'static Device,
    drive: Option<String>,
    /// That was claimed for it.
    memory: Option<String>,
    /// Of a card.
    address: Option<String>,
    slot: Arc<Slot>,
    /// When the guest was asked to let it go, in the time of the machine.
    asked: Option<u64>,
    /// It is a controller with drives.
    has: bool,
}

/// Where a device is put.
enum On<'a> {
    Pc(&'a mut Pc),
    Board(&'a mut dyn Buses),
}
impl On<'_> {
    fn path_of(&self, slot: &Arc<Slot>) -> Option<String> {
        match self {
            On::Pc(pc) => pc.path_of(slot),
            On::Board(buses) => buses.path_of(slot),
        }
    }
}

/// How a device that was asked for is seen in the tree.
fn thing_of(path: &str, d: &Asked, later: bool) -> Thing {
    Thing { path: path.into(), kind: d.kind.name.into(), values: tree::of_device(&d.options, d.kind.options, later), slot: None }
}

/// Of the old bus, where nothing is put nor taken out while the machine runs.
fn is_old(kind: &Device) -> bool {
    kind.name == "ne2k_isa" || kind.name == ide::ISA
}

/// Of virtio, in the memory of a small machine: it is in no bus of PCI, and stays as long as the machine.
fn is_mapped(kind: &Device) -> bool {
    kind.name.starts_with("virtio-") && kind.name.ends_with("-device")
}

/// How long the guest has to answer behind a port, before it is asked again.
const TO_ANSWER: u64 = 5_000_000_000;

/// Notes what the guest lets go, from inside the machine.
struct LetGo {
    all: Arc<Mutex<BTreeSet<(u16, u8)>>>,
    heard: Heard,
}
impl Sink for LetGo {
    fn line(&self, _line: u16, _high: bool) {}
    fn message(&self, line: u16, at: u64, _data: u64) -> bool {
        let Ok(device) = at.try_into() else { return false };
        let mut all = lock(&self.all);
        let first = all.is_empty();
        all.insert((line, device));
        drop(all);
        // One is said for all that there are until they are looked at.
        if first {
            self.heard.say(What::Gone);
        }
        true
    }
}

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(|e| e.into_inner())
}

/// `-global TYPE.KEY=VALUE`, or with `driver=`, `property=` and `value=`.
#[derive(Clone, Debug, PartialEq)]
pub struct Global {
    of: String,
    key: String,
    value: String,
}

impl Global {
    pub fn read(text: &str) -> Result<Global, String> {
        // A type may have dots, and a property has none.
        let short = text.split_once('=').and_then(|(name, value)| Some((name.rsplit_once('.')?, value))).filter(|((of, _), _)| !of.contains(','));
        if let Some(((of, key), value)) = short {
            return Ok(Global { of: of.into(), key: key.into(), value: value.into() });
        }
        let v = Values::of(text, None);
        v.of_group("global")?;
        let one = |key: &str| v.get(key).map(String::from).ok_or_else(|| format!("Parameter '{key}' is missing"));
        Ok(Global { of: one("driver")?, key: one("property")?, value: one("value")? })
    }
    /// The way back from `parts`.
    fn of_parts((of, key, value): &(String, String, String)) -> Global {
        Global { of: of.clone(), key: key.clone(), value: value.clone() }
    }
    /// Type, name and value.
    pub fn parts(&self) -> (String, String, String) {
        (whole_name(&self.of).into(), self.key.clone(), self.value.clone())
    }
    /// What is wrong with it.
    pub fn doubt(&self) -> Option<String> {
        // Those that a board puts by itself, with the options of theirs that it reads.
        const OF_BOARDS: &[(&str, &[Opt])] = &[("ICH9-LPC", lpc::Lpc::OPTIONS), ("mch", mch::Mch::OPTIONS), ("PIIX4_PM", piix4pm::Piix4Pm::OPTIONS)];
        if OF_BOARDS.iter().any(|(of, options)| *of == self.of && options.iter().any(|o| o.name == self.key)) {
            return None;
        }
        // This one is of the whole board.
        if self.key == "acpi-pci-hotplug-with-bridge-support" && matches!(&*self.of, "ICH9-LPC" | "PIIX4_PM") {
            return None;
        }
        match kind_of(&self.of) {
            None => Some(format!("global {}.{} has invalid class name", self.of, self.key)),
            Some(k) if !k.options.iter().any(|o| o.name == self.key) => Some(format!("Property '{}.{}' not found", self.of, self.key)),
            Some(_) => None,
        }
    }
}

/// The name of a type of device from one of its short ones.
fn whole_name(name: &str) -> &str {
    const SHORT: &[(&str, &str)] = &[
        ("ahci", "ich9-ahci"),
        ("lsi", "lsi53c895a"),
        ("e1000-82540em", "e1000"),
        ("ac97", "AC97"),
        ("es1370", "ES1370"),
        ("virtio-9p", "virtio-9p-pci"),
        ("virtio-balloon", "virtio-balloon-pci"),
        ("virtio-blk", "virtio-blk-pci"),
        ("virtio-gpu", "virtio-gpu-pci"),
        ("virtio-gpu-gl", "virtio-gpu-gl-pci"),
        ("virtio-gpu-rutabaga", "virtio-gpu-rutabaga-pci"),
        ("virtio-input-host", "virtio-input-host-pci"),
        ("virtio-iommu", "virtio-iommu-pci"),
        ("virtio-keyboard", "virtio-keyboard-pci"),
        ("virtio-mouse", "virtio-mouse-pci"),
        ("virtio-net", "virtio-net-pci"),
        ("virtio-rng", "virtio-rng-pci"),
        ("virtio-scsi", "virtio-scsi-pci"),
        ("virtio-serial", "virtio-serial-pci"),
        ("virtio-sound", "virtio-sound-pci"),
        ("virtio-tablet", "virtio-tablet-pci"),
    ];
    // Where there are channels, the short names of VirtIO are of those by channel.
    const BY_CHANNEL: &[(&str, &str)] = &[
        ("virtio-9p", "virtio-9p-ccw"),
        ("virtio-balloon", "virtio-balloon-ccw"),
        ("virtio-blk", "virtio-blk-ccw"),
        ("virtio-gpu", "virtio-gpu-ccw"),
        ("virtio-keyboard", "virtio-keyboard-ccw"),
        ("virtio-mouse", "virtio-mouse-ccw"),
        ("virtio-net", "virtio-net-ccw"),
        ("virtio-rng", "virtio-rng-ccw"),
        ("virtio-scsi", "virtio-scsi-ccw"),
        ("virtio-serial", "virtio-serial-ccw"),
        ("virtio-tablet", "virtio-tablet-ccw"),
    ];
    let own: &[(&str, &str)] = if has_channels() { BY_CHANNEL } else { &[] };
    own.iter().chain(SHORT).find(|(s, _)| *s == name).map_or(name, |(_, n)| n)
}
/// Whether the machines of this program have channels: only there are the devices that go behind one.
pub fn has_channels() -> bool {
    orders::architecture() == "s390x"
}
/// Whether a kind of VirtIO is of this program.
pub fn is_here(kind: &Device) -> bool {
    has_channels() || !kind.name.ends_with("-ccw")
}

/// The consoles and the watchdog of s390x, that are in no bus that others have.
pub fn of_s390x() -> &'static [&'static Device] {
    static ALL: &[&Device] = &[&oxhive_engine_chips::sclpconsole::KIND, &oxhive_engine_chips::sclplmconsole::KIND, &oxhive_engine_chips::diag288::KIND];
    if has_channels() { ALL } else { &[] }
}

/// The type of device that a name is of, also one of a model of a card.
fn kind_of(name: &str) -> Option<&'static Device> {
    let whole = NAMES.iter().find(|(n, ..)| *n == name).map_or_else(|| whole_name(name), |(_, kind, _)| kind);
    [oxhive_engine_virtio::KINDS, oxhive_engine_pci::KINDS, oxhive_engine_cards::KINDS, oxhive_engine_drives::KINDS, of_s390x()].into_iter().flatten().copied().chain(oxhive_engine_usb::kinds()).find(|k| k.name == whole && is_here(k))
}
/// The name of the clock in the tree.
const BATTERY: &str = "rtc";

impl Asked {
    /// `-global` of its type counts less than what is said in it.
    pub fn with_before(&mut self, all: &[Global]) {
        let is_of = |name: &str| match NAMES.iter().find(|(n, ..)| *n == name) {
            // Of one of the models of a card.
            Some((_, kind, model)) => *kind == self.kind.name && self.options.0.iter().any(|(k, v)| k == "model" && v == model),
            None => whole_name(name) == self.kind.name,
        };
        let own: Vec<_> = all.iter().filter(|g| is_of(&g.of)).map(|g| (g.key.clone(), g.value.clone())).collect();
        self.options.0.splice(0..0, own);
    }
    /// `driver`, `id`, `drive` and `netdev` are of here; the others, of the device.
    pub fn read(v: &Values) -> Result<Asked, String> {
        let driver = v.get("driver").ok_or("Parameter 'driver' is missing")?;
        let kind = kind_of(driver).ok_or_else(|| format!("'{driver}' is not a valid device model name"))?;
        let mut rest: Vec<_> = v.0.iter().filter(|(k, _)| !matches!(k.as_str(), "driver" | "id" | "drive" | "netdev")).cloned().collect();
        // Some have a name for each model.
        rest.extend(NAMES.iter().find(|(name, ..)| *name == driver).map(|(.., model)| ("model".to_string(), model.to_string())));
        let of = |key: &str| v.get(key).map(String::from);
        let netdev = of("netdev");
        if netdev.is_some() && !nets::is_card(kind) {
            return Err(format!("Property '{driver}.netdev' not found"));
        }
        let mut chardev = None;
        if kind.name.starts_with("sclp") {
            chardev = of("chardev");
            rest.retain(|(k, _)| k != "chardev");
        }
        Ok(Asked { kind, id: of("id"), drive: of("drive"), netdev, nic: None, chardev, options: Options(rest) })
    }
}

/// Puts a controller of IDE in the slow bus: where its registers are, and its interrupt.
fn slow(pc: &Pc, name: &str, d: &Asked) -> Result<Arc<Slot>, String> {
    let mut options = d.options.clone();
    if let Some(bus) = options.text("bus").filter(|b| *b != "isa.0") {
        return Err(format!("Bus '{bus}' not found"));
    }
    let number = |key: &str, own: u16| options.fitting::<u16>(key).map(|n| n.unwrap_or(own)).map_err(|_| format!("Parameter '{key}' expects a number up to 65535"));
    let (registers, control, irq) = (number("iobase", 0x1f0)?, number("iobase2", 0x3f6)?, number("irq", 14)?);
    options.0.retain(|(k, _)| !matches!(k.as_str(), "bus" | "iobase" | "iobase2" | "irq"));
    if let Some((k, _)) = options.0.iter().find(|(k, _)| k != "drives") {
        return Err(format!("Property '{}.{k}' not found", d.kind.name));
    }
    pc.chip(name, d.kind, &options, &[(0, registers.into()), (1, control.into())], &[("irq", irq)]).map_err(|e| e.to_string())
}

impl Engine {
    pub fn new(board: &'static Board, wanted: Wanted, name: Option<String>, stopped: bool, kvm: Option<Kvm>, actions: Vec<(String, String)>) -> Engine {
        let now = Now { status: "prelaunch", end: None, end_said: false, code: 0, actions };
        let (to, said) = channel();
        let events = Arc::<Events>::default();
        let drives = Arc::<Drives>::default();
        let exports = Exports::new(events.clone(), drives.clone());
        Engine { board, wanted, name, events: events.clone(), tree: Tree::default(), chars: Chars::default(), drives, exports, works: Works::new(events), nets: Nets::default(), moves: Moves::default(), cables: Vec::new(), devices: Vec::new(), plugged: Vec::new(), tpm: None, folders: Folders::new(Vec::new()), cards: Vec::new(), usb: Mutex::default(), here: Mutex::default(), let_go: Arc::default(), kvm, machine: Arc::default(), pc: Arc::default(), numa: Mutex::default(), nodes: OnceLock::new(), busy: Mutex::default(), processors: OnceLock::new(), places: OnceLock::new(), begins: OnceLock::new(), button: OnceLock::new(), paths: OnceLock::new(), heard: Heard::new(to), said: Mutex::new(Some(said)), now: Mutex::new(now), bell: Condvar::new(), stopped }
    }
    pub fn now(&self) -> MutexGuard<'_, Now> {
        self.now.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn machine(&self) -> Option<&Arc<Machine>> {
        self.machine.get()
    }

    /// The time of the machine, also from before there is one.
    pub fn time(&self) -> impl Fn() -> u64 + Send + Sync + use<> {
        let machine = self.machine.clone();
        move || machine.get().map_or(0, |m| m.clock.now().0)
    }

    /// By where what happens to it is said.
    pub fn heard(&self) -> &Heard {
        &self.heard
    }
    /// Whether it was asked to begin stopped.
    pub fn waits(&self) -> bool {
        self.stopped
    }
    /// The buses of USB, if there is one.
    pub fn usb(&self) -> Option<MutexGuard<'_, Usb>> {
        Some(lock(&self.usb)).filter(|u| !u.is_empty())
    }
    pub fn has_kvm(&self) -> bool {
        self.kvm.is_some()
    }
    /// The drive of the device that is there.
    pub fn drive_of(&self, path: &str) -> Option<String> {
        let here = || lock(&self.here).all.iter().find(|d| d.path == path).and_then(|d| d.drive.clone());
        self.drives.at(path).or_else(here)
    }
    /// The drive that the device with that name asked for, if it is there and has one.
    pub fn drive_by_id(&self, id: &str) -> Option<Option<String>> {
        lock(&self.here).all.iter().find(|d| d.id.as_deref() == Some(id)).map(|d| d.drive.clone())
    }
    /// Where the device of a drive is in the tree.
    pub fn path_of(&self, drive: &str) -> String {
        if let Some(of) = self.drives.of(drive) {
            return of.path();
        }
        self.paths().remove(drive).unwrap_or_default()
    }
    /// Takes a drive away from everybody, also from its device.
    pub fn take_drive(&self, id: &str) -> Result<(), String> {
        let path = self.path_of(id);
        // No device leaves between the two.
        let mut here = lock(&self.here);
        if let Some((was, now)) = self.drives.take_away(id, &path)? {
            let here = &mut *here;
            here.all.iter_mut().chain(&mut here.leaving).filter(|d| d.drive.as_ref() == Some(&was)).for_each(|d| d.drive = Some(now.clone()));
        }
        Ok(())
    }
    /// The drives that the devices asked for, each one with where its device is. Never with the drives in the hand: a device that leaves is looked at before its drive.
    pub fn paths(&self) -> BTreeMap<String, String> {
        lock(&self.here).all.iter().filter_map(|d| Some((d.drive.clone()?, d.path.clone()))).collect()
    }

    /// Does something with what is said of the nodes, that has to know the machine.
    fn with_numa<T>(&self, done: impl FnOnce(&mut Numa, &numa::Machine) -> Result<T, String>) -> Result<T, String> {
        let memory = |name: &str| match self.tree.get(&format!("/objects/{name}"), "size").ok()? {
            Json::Uint(n) => Some(n),
            Json::Int(n) => n.try_into().ok(),
            _ => None,
        };
        let m = numa::Machine { shape: self.wanted.shape, most: self.wanted.most(), old: false, hmat: self.wanted.hmat, memory: &memory };
        done(&mut self.numa.lock().unwrap_or_else(|e| e.into_inner()), &m)
    }
    /// One more node, or something of them.
    pub fn say_nodes(&self, a: &Object) -> Result<(), String> {
        if self.board.is_bare() {
            return Err("NUMA is not supported by this machine-type".into());
        }
        if !self.board.is_pc() {
            return Err("this machine does not have nodes yet".into());
        }
        if self.nodes.get().is_some() {
            return Err("The command is permitted only before machine initialization".into());
        }
        self.with_numa(|numa, m| numa.set(a, m))?;
        if let Some(name) = a.get("memdev").and_then(Json::text) {
            self.busy.lock().unwrap_or_else(|e| e.into_inner()).insert(name.into());
        }
        Ok(())
    }
    pub fn nodes(&self) -> Option<&Nodes> {
        self.nodes.get()?.as_ref()
    }

    /// Makes the machine, turns it on, and starts it unless it was asked to wait.
    pub fn make(&self) -> Result<(), String> {
        let text = |e: Refused| e.to_string();
        let nodes = self.with_numa(|numa, m| std::mem::take(numa).end(m, self.board.memory_of(&self.wanted), &mut |t| eprintln!("{t}")))?;
        self.nodes.set(nodes).map_err(|_| "it is already made")?;
        let (mut made, processors) = match &self.kvm {
            None => (self.board.build(&self.wanted, None).map_err(text)?, None),
            Some(kvm) => Processors::make(self.board, &self.wanted, kvm, &self.heard).map_err(text)?,
        };
        let own = self.fill(&mut made)?;
        let Made { all, mut pc, taken } = made;
        let machine = all.machine;
        if let Some(t) = &self.tpm {
            t.put(pc.as_ref().ok_or("this machine has no place for a TPM")?).map_err(text)?;
        }
        if let Some(ready) = all.ready {
            ready(&machine).map_err(text)?;
        }
        if let Some(pc) = &mut pc {
            pc.ready().map_err(text)?;
            let let_go: Arc<dyn Sink> = Arc::new(LetGo { all: self.let_go.clone(), heard: self.heard.clone() });
            pc.ejected(&let_go).map_err(text)?;
            boards::tell(pc, &self.wanted, self.nodes().unwrap_or(&Nodes::default()), &self.about(processors.as_ref()).map_err(text)?, taken, Arc::downgrade(&self.pc)).map_err(text)?;
        }
        let heard = self.heard.clone();
        machine.listen(Box::new(move |name, tell| match tell {
            Tell::Said(text) => tell!("{name}: {text}"),
            Tell::Restart => heard.say(What::Restart),
            Tell::PowerOff => heard.say(What::PowerOff),
            Tell::Watchdog => heard.say(What::Watchdog),
            Tell::Crashed { loaded: false } => heard.say(What::Crashed(None)),
            Tell::Crashed { loaded: true } => heard.say(What::CrashLoaded),
            Tell::Down => heard.say(What::Down),
            Tell::End(code) => heard.say(What::End(*code)),
            Tell::Date { ahead } => heard.say(What::Date(*ahead)),
            _ => {}
        }));
        self.wanted.dates.begin(&machine.clock);
        machine.reset_all(Reset::On);
        let begins = Begins { all: all.begins, chance: all.chance };
        begins.put(&machine).map_err(text)?;
        let _ = self.places.set(all.processors);
        let _ = self.begins.set(begins);
        if let Some(button) = all.button {
            let _ = self.button.set(button);
        }
        if let Some(p) = processors {
            for slot in machine.slots() {
                let drive = lock(&self.here).all.iter().find(|d| Arc::ptr_eq(&d.slot, &slot)).and_then(|d| d.drive.clone());
                p.hear(&machine, &slot, || self.drives.ends(&drive?), false).map_err(text)?;
            }
            let _ = self.processors.set(p);
        }
        if let Some(pc) = pc {
            let _ = self.pc.set(Mutex::new(pc));
        }
        if self.moves.from.is_none() {
            self.begin().map_err(text)?;
        }
        let battery = Battery::new(&machine, self.wanted.clock.clone()).map(Arc::new);
        self.machine.set(machine).map_err(|_| "it is already made")?;
        if let Some(battery) = &battery {
            self.tree.add("/machine/unattached", BATTERY, battery.clone()).map_err(|e| e.text)?;
        }
        self.tree.become_("/machine", Arc::new(tree::Machine { kind: format!("{}-machine", self.board.name), battery })).map_err(|e| e.text)?;
        let _ = self.paths.set(tree::fill(&self.tree, all.things.into_iter().chain(own)).map_err(|e| e.text)?);
        // Whoever looked before and does not sleep yet has this lock.
        let mut now = self.now();
        self.bell.notify_all();
        crate::processors::give_back();
        if let Some(from) = &self.moves.from {
            now.status = "inmigrate";
            if from == "defer" {
                return Ok(());
            }
            self.bring(from).map_err(|e| format!("-incoming {from}: {e}"))?;
            now.status = "paused";
        }
        drop(now);
        if !self.stopped {
            self.go(true)?;
        }
        Ok(())
    }
    /// Puts the devices that were asked for, that it gives as they are seen in the tree, and the other end of each cable.
    fn fill(&self, made: &mut Made) -> Result<Vec<Thing>, String> {
        let machine = &made.all.machine.clone();
        let mut own = Vec::new();
        for (name, end) in &self.cables {
            let serial = name.strip_prefix("serial").and_then(|n| made.all.serials.get(n.parse::<usize>().ok()?));
            let slot = serial.cloned().or_else(|| machine.slot(name)).ok_or_else(|| format!("this machine has no {name}"))?;
            machine.set_outside(&slot, |back| end.clone().outside(back));
        }
        if self.plugged.iter().any(|p| p.on.is_none()) {
            let disks = made.pc.as_ref().map(|pc| pc.disks.clone()).filter(|d| !d.is_empty()).ok_or("this machine has no controller of drives")?;
            // Each one has as many places as the others.
            let each = (self.board.ide.cables * self.board.ide.each / disks.len() as u8).max(1);
            for (n, slot) in (0..).zip(&disks) {
                let its = self.on(None).into_iter().filter(|j| j.place / each == n).map(|j| Joined { place: j.place % each, ..j });
                self.drives.join_all(its.collect(), machine, slot, self.told())?;
            }
        }
        for (n, d) in self.devices.iter().enumerate() {
            let bad = |e: String| format!("-device {}: {e}", d.kind.name);
            if let Some(known) = Usb::known(d.kind.name) {
                own.push(self.put_usb(machine, d, known, false).map_err(bad)?);
                continue;
            }
            // Those of virtio in the memory have no bus of PCI.
            let mapped = is_mapped(d.kind);
            let what = if mapped { "virtio-bus" } else if d.kind.name == ide::ISA { "ISA" } else { "PCI" };
            let on = match (&mut made.pc, &mut made.all.buses) {
                (Some(pc), _) if pc.small.as_ref().is_none_or(|s| s.pcie || mapped) && (what != "PCI" || pc.seats().next().is_some()) => On::Pc(pc),
                (None, Some(buses)) if !is_old(d.kind) => On::Board(&mut **buses),
                _ => return Err(bad(format!("No '{what}' bus found for device '{}'", d.kind.name))),
            };
            own.push(self.put_in(machine, on, d, Some(n), None).map_err(bad)?);
        }
        // A reader may be asked for after its card.
        for c in &self.cards {
            lock(&self.usb).card(machine, &self.chars, c).map_err(|e| format!("-device {}: {e}", c.get("driver").unwrap_or_default()))?;
        }
        // Those of the controller without a name have the numbers behind.
        lock(&self.here).nameless += self.plugged.iter().filter(|p| p.of.name.starts_with("/machine/peripheral-anon/")).count();
        Ok(own)
    }
    /// Makes one device and joins its other ends. `n` is which one it is of those that were asked for with the machine, and `runs` is said of one that comes later: whether the machine is running. If it cannot be, nothing of it is left. Gives what is seen of it in the tree.
    fn put_in(&self, machine: &Arc<Machine>, mut on: On<'_>, d: &Asked, n: Option<usize>, runs: Option<bool>) -> Result<Thing, String> {
        let number = lock(&self.here).nameless;
        let name = d.id.clone().unwrap_or_else(|| d.nic.map_or_else(|| format!("device[{number}]"), |n| format!("nic[{n}]")));
        if let Some(drive) = &d.drive {
            self.drives.is_free(drive)?;
        }
        let mut options = d.options.clone();
        // One queue for each processor: each one hears then only of what it asked for itself.
        if options.text("num-queues").is_none() && d.kind.options.iter().any(|o| o.name == "num-queues") {
            options.0.push(("num-queues".into(), self.wanted.cpus.clamp(1, 1024).to_string()));
        }
        let master = Usb::master(&mut options)?;
        if master.is_some() && runs.is_some() {
            return Err("a companion controller cannot be put in while the machine runs".into());
        }
        let card = nets::is_card(d.kind);
        if card {
            self.nets.prepare(d.kind, d.netdev.as_deref(), &mut options)?;
        }
        let memory = match options.0.iter_mut().find(|(k, _)| k == "memdev") {
            Some((_, id)) => {
                let given = things::claim(self, id)?;
                Some(std::mem::replace(id, given))
            }
            None => None,
        };
        let address = options.text("mac").filter(|_| card).map(String::from);
        if !is_old(d.kind) && !is_mapped(d.kind) {
            self.folders.tell(d.kind.name, &mut options);
        }
        let ends = |slot: &Arc<Slot>| {
            if card {
                let model = NAMES.iter().find(|(_, kind, model)| *kind == d.kind.name && d.options.text("model") == Some(*model)).map_or(d.kind.name, |(name, ..)| *name);
                let mac = address.as_deref().unwrap_or_default().to_lowercase().replace('-', ":");
                self.nets.join(&name, (d.id.as_deref(), model, &mac), d.netdev.as_deref(), machine, slot)?;
            }
            if let Some(drive) = &d.drive {
                self.drives.join(drive, machine, slot, self.told())?;
            }
            if let Some(id) = &d.chardev {
                let c = self.chars.get(id).ok_or_else(|| format!("Property '{}.chardev' can't find value '{id}'", d.kind.name))?;
                let end = c.of_user(false)?;
                machine.set_outside(slot, |back| end.outside(back));
            }
            // A controller of drives has them all.
            let those = n.map(|n| self.on(Some(n))).unwrap_or_default();
            if !those.is_empty() {
                // It was told of them when they were asked for.
                if d.options.text("drives").is_none() {
                    return Err("it is no controller of drives".into());
                }
                self.drives.join_all(those, machine, slot, self.told())?;
            }
            Ok::<_, String>(())
        };
        let made = match (runs, &mut on) {
            // One of the old bus says where it is, and the rest are asked by the guest.
            (None, On::Board(buses)) => buses.add(&name, d.kind, options).map_err(|e| e.to_string()).and_then(|slot| ends(&slot).map(|()| slot)),
            (Some(_), On::Board(_)) => Err("this machine does not take devices while it runs yet".into()),
            (None, On::Pc(pc)) => {
                let slot = if d.kind.name == ide::ISA { slow(pc, &name, d).map_err(Refused::new) } else if d.kind.name == "ne2k_isa" { old(pc, &name, d.kind, &options) } else if is_mapped(d.kind) { pc.virtio(&name, d.kind, options) } else { pc.add(&name, d.kind, options) };
                slot.map_err(|e| e.to_string()).and_then(|slot| ends(&slot).map(|()| slot))
            }
            (Some(_), On::Pc(_)) if self.board.is_old() && !is_old(d.kind) && !is_mapped(d.kind) => Err(format!("No 'PCI' bus found for device '{}'", d.kind.name)),
            (Some(_), On::Pc(_)) if is_old(d.kind) => Err("Bus 'isa.0' does not support hotplugging".into()),
            (Some(_), On::Pc(_)) if is_mapped(d.kind) => Err(format!("No 'virtio-bus' bus found for device '{}'", d.kind.name)),
            (Some(runs), On::Pc(pc)) => {
                let outside = |slot: &Arc<Slot>| {
                    ends(slot).map_err(Refused::new)?;
                    if runs {
                        self.drives.go();
                    }
                    self.processors.get().map_or(Ok(()), |p| p.hear(machine, slot, || self.drives.ends(d.drive.as_deref()?), runs))
                };
                pc.plug_with(&name, d.kind, options, outside).map_err(|e| e.to_string())
            }
        };
        let slot = made.inspect_err(|_| {
            if card {
                self.nets.leave(&name, address.as_deref());
            }
            // It is not of the machine, so nothing of it is under way.
            if let Some(drive) = &d.drive {
                self.drives.leave(drive);
            }
            if let Some(id) = &memory {
                lock(&self.busy).remove(id);
            }
        })?;
        lock(&self.usb).controller(machine, &slot, d.id.as_deref(), on.path_of(&slot).unwrap_or_default(), master)?;
        let mut here = lock(&self.here);
        let under = if d.id.is_some() { "peripheral" } else if d.nic.is_some() { "unattached" } else { "peripheral-anon" };
        let path = format!("/machine/{under}/{name}");
        here.nameless += usize::from(d.id.is_none() && d.nic.is_none());
        let thing = thing_of(&path, d, runs.is_some());
        here.all.push(There { id: d.id.clone(), path, kind: d.kind, drive: d.drive.clone(), memory, address, slot, asked: None, has: n.is_some_and(|n| self.plugged.iter().any(|p| p.on == Some(n))) });
        Ok(thing)
    }

    /// The same for a device of USB, that the guest sees at once. `later`: the machine was made before.
    fn put_usb(&self, machine: &Arc<Machine>, d: &Asked, known: &'static Known, later: bool) -> Result<Thing, String> {
        let name = d.id.clone().unwrap_or_else(|| format!("device[{}]", lock(&self.here).nameless));
        let mut options = d.options.clone();
        let card = nets::is_card(d.kind);
        if card {
            self.nets.prepare(d.kind, d.netdev.as_deref(), &mut options)?;
        }
        let address = options.text("mac").filter(|_| card).map(String::from);
        let ends = |slot: &Arc<Slot>| {
            let mac = address.as_deref().unwrap_or_default().to_lowercase().replace('-', ":");
            if card { self.nets.join(&name, (d.id.as_deref(), d.kind.name, &mac), d.netdev.as_deref(), machine, slot) } else { Ok(()) }
        };
        let made = lock(&self.usb).plug(machine, &self.chars, &name, d.id.as_deref(), known, options, ends);
        let slot = made.inspect_err(|_| {
            if card {
                self.nets.leave(&name, address.as_deref());
            }
        })?;
        let under = if d.id.is_some() { "peripheral" } else { "peripheral-anon" };
        let path = format!("/machine/{under}/{name}");
        let mut here = lock(&self.here);
        here.nameless += usize::from(d.id.is_none());
        let thing = thing_of(&path, d, later);
        here.all.push(There { id: d.id.clone(), path, kind: d.kind, drive: None, memory: None, address, slot, asked: None, has: false });
        Ok(thing)
    }

    /// Puts a device in a machine that is made, and the guest is told.
    pub fn plug(&self, mut d: Asked) -> Result<(), Fault> {
        d.with_before(&self.wanted.globals.iter().map(Global::of_parts).collect::<Vec<_>>());
        // Nobody starts nor stops the machine meanwhile.
        let now = self.now();
        let (machine, pc) = self.changes(&now, "device_add")?;
        if let Some(id) = &d.id
            && (lock(&self.here).has(id) || self.on_the_board(id).is_some())
        {
            return Err(format!("Duplicate device ID '{id}'").into());
        }
        let thing = if let Some(known) = Usb::known(d.kind.name) {
            self.put_usb(machine, &d, known, true)?
        } else {
            let pc = pc.ok_or_else(|| format!("No 'PCI' bus found for device '{}'", d.kind.name))?;
            self.put_in(machine, On::Pc(&mut lock(pc)), &d, None, Some(now.status == "running"))?
        };
        tree::fill(&self.tree, [thing].into_iter())?;
        Ok(())
    }
    /// Asks the guest to let a device go, or takes it out if the guest has no say. `DEVICE_DELETED` is told when nothing of it is left.
    pub fn take_out(&self, id: &str) -> Result<(), Fault> {
        let now = self.now();
        let (machine, pc) = self.changes(&now, "device_del")?;
        let lost = || Fault::new("DeviceNotFound", format!("Device '{id}' not found"));
        if let Some(p) = self.on_the_board(id) {
            return Err(match p.on {
                None => format!("Bus 'ide.{}' does not support hotplugging", p.place / self.board.ide.each.max(1)),
                Some(_) => format!("the bus of {id} does not support hotplugging"),
            }
            .into());
        }
        let mut pc = lock(pc.ok_or_else(lost)?);
        let time = machine.clock.now().0;
        let slot = {
            let mut here = lock(&self.here);
            let is = |d: &There| if id.starts_with('/') { d.path == id } else { d.id.as_deref() == Some(id) };
            let busy = || format!("Device {id} is already in the process of unplug").into();
            if here.leaving.iter().any(is) {
                return Err(busy());
            }
            let d = here.all.iter_mut().find(|d| is(d)).ok_or_else(lost)?;
            if pc.has_time(&d.slot) && d.asked.is_some_and(|at| time < at.saturating_add(TO_ANSWER)) {
                return Err(busy());
            }
            lock(&self.usb).can_leave(&d.slot)?;
            if d.has {
                return Err(format!("{id} has drives, and cannot be taken out with them yet").into());
            }
            d.slot.clone()
        };
        // Nobody asks the guest: the cable is pulled out.
        if lock(&self.usb).has(&slot) {
            lock(&self.usb).take_out(machine, &slot);
            self.sweep(&pc);
            return Ok(());
        }
        let gone = pc.unplug(&slot).map_err(|e| e.to_string())?;
        if gone {
            self.sweep(&pc);
            // Whoever waits for its drive has to know that there is something to wait for.
            self.heard.say(What::Gone);
        } else if let Some(d) = lock(&self.here).all.iter_mut().find(|d| Arc::ptr_eq(&d.slot, &slot)) {
            d.asked = Some(time);
        }
        Ok(())
    }
    /// What is told of the processors to the guest.
    fn about(&self, p: Option<&Processors>) -> Result<cpu::About, Refused> {
        let shape = &self.wanted.shape;
        match p {
            Some(p) => Ok(cpu::About::of(p.model(), shape)),
            None => cpu::still(self.wanted.cpu.as_deref(), shape.places, self.board.is_small()).map(|p| cpu::About::of(&p, shape)).map_err(Refused::new),
        }
    }
    /// The drives of one controller.
    fn on(&self, which: Option<usize>) -> Vec<Joined> {
        self.plugged.iter().filter(|p| p.on == which).map(|p| Joined { place: p.place, drive: p.drive, of: p.of.clone() }).collect()
    }
    /// Who hears what goes wrong with a drive.
    fn told(&self) -> impl Fn(&str, &oxhive_engine_disk::Trouble) + Clone + Send + Sync + 'static + use<> {
        let heard = self.heard.clone();
        move |drive, t| {
            tell!("the drive {drive}: {}", t.text);
            if t.kept {
                heard.say(What::Drive(Trouble { drive: drive.into(), writing: t.writing, full: t.full, text: t.text.clone() }));
            }
        }
    }
    /// A drive of the controller of the board, by its name or its path. They stay as long as the machine.
    fn on_the_board(&self, id: &str) -> Option<&Plugged> {
        self.plugged.iter().find(|p| if id.starts_with('/') { p.of.path() == id } else { p.of.name == id })
    }
    /// The machine, if what it has can be changed now.
    fn changes(&self, now: &Now, order: &str) -> Result<(&Arc<Machine>, Option<&Mutex<Pc>>), Fault> {
        match now.status {
            "inmigrate" | "postmigrate" => Err(format!("{order} not allowed while migrating").into()),
            _ => Ok((self.machine().ok_or("there is no machine yet")?, self.pc.get())),
        }
    }
    /// Takes out what the guest let go, and with `reset` also what it had been asked for: a machine that begins again finishes that.
    fn let_go(&self, reset: bool) {
        let Some(pc) = self.pc.get() else { return };
        let mut pc = lock(pc);
        let mut all = std::mem::take(&mut *lock(&self.let_go));
        if reset {
            let here = lock(&self.here);
            let asked = |slot: &Arc<Slot>| here.all.iter().any(|d| d.asked.is_some() && Arc::ptr_eq(&d.slot, slot));
            all.extend(pc.seats().filter(|(_, slot)| asked(slot)).map(|(s, _)| (s.bus.number(), s.device())));
        }
        for (bus, device) in all {
            pc.let_go(bus, device);
        }
        self.sweep(&pc);
    }
    /// What is not in the buses any more leaves what it had outside.
    fn sweep(&self, pc: &Pc) {
        let mut here = lock(&self.here);
        let has_seat = |s: &Arc<Slot>| pc.seats().any(|(_, slot)| Arc::ptr_eq(slot, s));
        let mut usb = lock(&self.usb);
        if let Some(machine) = self.machine() {
            usb.keep(machine, has_seat);
        }
        let is_in = |d: &There| is_old(d.kind) || is_mapped(d.kind) || usb.has(&d.slot) || has_seat(&d.slot);
        let mut gone: Vec<There> = here.all.extract_if(.., |d| !is_in(d)).collect();
        drop(usb);
        // What was behind a bridge came later than it, and is told before.
        gone.reverse();
        for d in &gone {
            if let Some(p) = self.processors.get() {
                p.forget(&d.slot);
            }
            if nets::is_card(d.kind) {
                self.nets.leave(d.slot.name(), d.address.as_deref());
            }
        }
        here.leaving.extend(gone);
        drop(here);
        self.finish();
    }
    /// Tells of those that are gone and have nothing under way. For the others `hear` calls again.
    fn finish(&self) {
        let mut here = lock(&self.here);
        let ended: Vec<There> = here.leaving.extract_if(.., |d| d.drive.as_ref().is_none_or(|drive| self.drives.leave(drive))).collect();
        // Whoever hears it may use the name at once.
        drop(here);
        for d in ended {
            // It may not be there yet, if the machine is still being made.
            let _ = self.tree.remove(&d.path);
            if let Some(id) = &d.memory {
                lock(&self.busy).remove(id);
            }
            if oxhive_engine_virtio::KINDS.iter().any(|k| k.name == d.kind.name) {
                self.events.tell("DEVICE_DELETED", Some(object([("path", format!("{}/virtio-backend", d.path).into())])));
            }
            let id = d.id.map(|id| ("device", id.into()));
            self.events.tell("DEVICE_DELETED", Some(object(id.into_iter().chain([("path", d.path.into())]))));
        }
    }
    /// Where each device is, and the buses where ACPI plugs: a machine that comes from another one has to have the same.
    pub fn places(&self) -> (Vec<String>, String) {
        let Some(pc) = self.pc.get() else { return Default::default() };
        let pc = lock(pc);
        let mut seats: Vec<_> = pc.seats().map(|(s, slot)| (s.bus.number(), s.devfn, slot.name().to_string())).collect();
        seats.sort();
        let buses: Vec<String> = pc.plugged_by_acpi().iter().map(u16::to_string).collect();
        (seats.into_iter().map(|(bus, devfn, name)| format!("{bus}:{:02x}.{} {name}", devfn >> 3, devfn & 7)).collect(), buses.join(" "))
    }
    /// After each reset, with everything stopped: a kernel without firmware is put in the memory again, as nobody else would.
    fn begin(&self) -> Result<(), Refused> {
        if !self.board.is_pc() {
            // It is among what the board leaves in the memory.
            return Ok(());
        }
        // Nor when a test takes the place of the processors: it reads what a firmware would.
        let Some(kernel) = self.wanted.kernel.as_ref().filter(|_| self.wanted.firmware.is_empty() && self.kvm.is_some()) else { return Ok(()) };
        let (Some(pc), Some(p)) = (self.pc.get(), self.processors.get()) else {
            return Err(Refused::new("a kernel without firmware needs a PC and its processors"));
        };
        let pc = pc.lock().unwrap_or_else(|e| e.into_inner());
        let smbios = smbios::made(&pc, &self.wanted.smbios, self.board.version, self.wanted.uuid, &self.about(Some(p))?)?;
        let start = linux::load(kernel, &pc, self.board.version.is_some_and(|v| v.q35), &self.wanted.shape.ids(self.wanted.cpus).map_err(Refused::new)?, self.nodes().unwrap_or(&Nodes::default()), p.taken(), smbios)?;
        p.begin(start)
    }
    /// Waits until it is made. `None` if the program ends first.
    pub fn made(&self) -> Option<&Arc<Machine>> {
        let mut now = self.now();
        while self.machine.get().is_none() && now.end.is_none() {
            now = self.bell.wait(now).unwrap_or_else(|e| e.into_inner());
        }
        self.machine.get()
    }

    /// The clock of the machine, with its processors if it has them.
    pub fn turn(&self, on: bool) -> Result<(), String> {
        let Some(machine) = self.machine() else { return Ok(()) };
        if on {
            self.drives.go();
        } else {
            self.nets.go(false);
        }
        match (self.processors.get(), on) {
            (Some(p), true) => p.go().map_err(|e| e.to_string())?,
            (Some(p), false) => p.stop().map_err(|e| e.to_string())?,
            (None, true) => machine.clock.start(),
            (None, false) => machine.clock.stop(),
        }
        if !on {
            // What is under way may end meanwhile, and what does not goes on by itself: nothing new begins.
            self.drives.hold(Duration::ZERO);
        } else {
            self.nets.go(true);
        }
        Ok(())
    }
    pub fn go(&self, on: bool) -> Result<(), String> {
        // It is held until the event is told: what the guest does next is told after it.
        let mut now = self.now();
        match (now.status, on) {
            ("running", true) => return Ok(()),
            ("running", false) | ("prelaunch" | "paused" | "watchdog" | "postmigrate" | "io-error", true) => {}
            ("inmigrate", true) => return Err("the machine has not come yet: migrate-incoming says from where".into()),
            (_, false) => return Ok(()),
            (_, true) => return Err("Resetting the Virtual Machine is required".into()),
        }
        if on {
            self.moves.goes_on()?;
            // Whatever the reason was: a request may have failed when the machine was stopped already, and nobody else would do it again.
            self.drives.again();
        }
        self.turn(on)?;
        now.status = if on { "running" } else { "paused" };
        self.events.tell(if on { "RESUME" } else { "STOP" }, None);
        Ok(())
    }
    /// Leaves it as it is, and why.
    fn halt(&self, now: &mut Now, status: &'static str) {
        if let Err(e) = self.turn(false) {
            tell!("{e}");
        }
        now.status = status;
    }
    /// Presses the button of power, if the machine has one. What comes of it is a matter of the guest: it may turn itself off, or not hear it.
    pub fn press(&self) {
        let power = self.pc.get().map(|pc| lock(pc).power.clone());
        let of_pc = power.and_then(|p| Some((p.shape().lines_in.iter().find(|l| l.name == "button")?.first, p))).map(|(line, p)| (p, line));
        let button = of_pc.or_else(|| self.button.get().cloned());
        self.events.tell("POWERDOWN", None);
        if let (Some(machine), Some((power, line))) = (self.machine(), button) {
            [true, false].into_iter().for_each(|down| machine.set_line(&power, line, down));
        }
    }
    /// All of it as when it was turned on. It goes on if it was going.
    pub fn restart(&self, mut now: MutexGuard<'_, Now>, guest: bool, why: &'static str) -> Result<(), String> {
        let Some(machine) = self.machine() else { return Ok(()) };
        let was = now.status;
        if was == "running" {
            self.turn(false)?;
        }
        tpm::Tpm::before_reset(machine);
        machine.reset_all(Reset::Machine);
        self.let_go(true);
        if machine.slot("rtc").is_some() {
            self.wanted.boot.again(&mut machine.door());
        }
        if let Some(begins) = self.begins.get() {
            begins.put(machine).map_err(|e| e.to_string())?;
        }
        // What was asked for before this is of a machine that is no more.
        self.heard.at.fetch_add(1, SeqCst);
        if let Some(p) = self.processors.get() {
            p.reset().map_err(|e| e.to_string())?;
        }
        self.begin().map_err(|e| e.to_string())?;
        match was {
            "running" => self.turn(true)?,
            "prelaunch" => {}
            _ => now.status = "paused",
        }
        self.events.tell("RESET", Some(object([("guest", guest.into()), ("reason", why.into())])));
        Ok(())
    }
    /// Does what the guest asks for, and what happens to its processors, until the program ends.
    pub fn hear(&self) {
        let Some(said) = self.said.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
        // A drive that has not ended is asked again.
        const AGAIN: Duration = Duration::from_millis(20);
        loop {
            let waits = !lock(&self.here).leaving.is_empty();
            let next = if waits { said.recv_timeout(AGAIN) } else { said.recv().map_err(|_| RecvTimeoutError::Disconnected) };
            let (at, what) = match next {
                Ok(next) => next,
                Err(RecvTimeoutError::Timeout) => {
                    self.finish();
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => return,
            };
            self.heard.taken();
            let mut now = self.now();
            if at != self.heard.at.load(SeqCst) && !matches!(what, What::Gone | What::NoMemory(_) | What::Net(..) | What::Move(_)) {
                continue;
            }
            match what {
                What::Restart | What::TripleFault(_) => {
                    if let What::TripleFault(why) = &what {
                        tell!("{why}");
                    }
                    if now.action("reboot", "reset") == "shutdown" {
                        self.over(now, "guest-reset");
                    } else if let Err(why) = self.restart(now, true, "guest-reset") {
                        self.broken(self.now(), &why);
                    }
                }
                What::Drive(t) => {
                    if now.status == "running" {
                        self.halt(&mut now, "io-error");
                        self.events.tell("STOP", None);
                    }
                    let data = [
                        ("qom-path", self.path_of(&t.drive).into()),
                        ("operation", if t.writing { "write" } else { "read" }.into()),
                        ("action", "stop".into()),
                        ("nospace", t.full.into()),
                        ("reason", t.text.as_str().into()),
                    ];
                    let [drive, node] = self.drives.names(&t.drive);
                    let who = [("device", drive.unwrap_or_default().into())].into_iter().chain(node.map(|n| ("node-name", n.into())));
                    self.events.tell("BLOCK_IO_ERROR", Some(object(data.into_iter().chain(who))));
                }
                What::Gone => self.let_go(false),
                What::Move(to) => {
                    drop(now);
                    self.give(&to);
                }
                What::Net(id, who) => nets::told(self, &id, who.as_ref()),
                What::PowerOff => self.over(now, "guest-shutdown"),
                What::Down => {
                    self.events.tell("GUEST_PVSHUTDOWN", None);
                    self.over(now, "guest-shutdown");
                }
                What::End(code) => {
                    // One that stays when it turns off has not ended.
                    if now.action("shutdown", "poweroff") != "pause" {
                        now.code = code;
                    }
                    self.over(now, "guest-shutdown");
                }
                What::CrashLoaded => self.events.tell("GUEST_CRASHLOADED", Some(object([("action", "run".into())]))),
                What::Date(ahead) => {
                    if let Some(machine) = self.machine() {
                        let offset = self.wanted.dates.changed(ahead, &machine.clock);
                        self.events.tell("RTC_CHANGE", Some(object([("offset", offset.into()), ("qom-path", format!("/machine/unattached/{BATTERY}").into())])));
                    }
                }
                What::Watchdog => {
                    let action = now.action("watchdog", "reset");
                    self.events.tell("WATCHDOG", Some(object([("action", action.as_str().into())])));
                    match action.as_str() {
                        "none" => {}
                        "debug" => tell!("watchdog: the guest did not say in time that it goes on"),
                        "poweroff" => self.over(now, "guest-shutdown"),
                        "shutdown" => self.press(),
                        "reset" => {
                            if let Err(why) = self.restart(now, true, "guest-reset") {
                                self.broken(self.now(), &why);
                            }
                        }
                        // The other one needs an interrupt that is not there yet: the machine stops, and whoever has it sees why.
                        other => {
                            if other != "pause" {
                                tell!("watchdog: '{other}' is not there yet: the machine stops");
                            }
                            self.halt(&mut now, "watchdog");
                            self.events.tell("STOP", None);
                        }
                    }
                }
                What::Crashed(left) => {
                    let action = now.action("panic", "shutdown");
                    let told = match action.as_str() {
                        "none" => "run",
                        "pause" => "pause",
                        _ => "poweroff",
                    };
                    let info = left.map(|all| object([("type", "hyper-v".into())].into_iter().chain(["arg1", "arg2", "arg3", "arg4", "arg5"].into_iter().zip(all.map(Json::from)))));
                    let has = Some(object([("action", told.into())].into_iter().chain(info.map(|i| ("info", i)))));
                    if action == "none" {
                        // The processor that said it waits for an answer.
                        self.events.tell("GUEST_PANICKED", has);
                        if let Err(why) = self.turn(false).and_then(|()| self.turn(true)) {
                            self.broken(now, &why);
                        }
                        continue;
                    }
                    self.halt(&mut now, "guest-panicked");
                    now.code = u8::from(action == "exit-failure");
                    self.events.tell("GUEST_PANICKED", has);
                    self.events.tell("STOP", None);
                    drop(now);
                    if action != "pause" {
                        self.end(true, "guest-panic", true);
                    }
                }
                What::Broken(why) | What::NoMemory(why) => self.broken(now, &why),
            }
        }
    }
    /// The guest is over: the program too, unless a person wants to see how it was left.
    fn over(&self, mut now: MutexGuard<'_, Now>, why: &'static str) {
        if now.action("shutdown", "poweroff") != "pause" {
            drop(now);
            return self.end(true, why, true);
        }
        self.halt(&mut now, "shutdown");
        self.events.tell("SHUTDOWN", Some(object([("guest", true.into()), ("reason", why.into())])));
        self.events.tell("STOP", None);
    }
    /// It cannot go on. It is not tried again: whoever has the machine decides.
    pub fn broken(&self, mut now: MutexGuard<'_, Now>, why: &str) {
        tell!("{why}");
        self.halt(&mut now, "internal-error");
        self.events.tell("STOP", None);
    }

    pub fn end(&self, guest: bool, why: &'static str, said: bool) {
        let mut now = self.now();
        now.end.get_or_insert((guest, why));
        now.end_said |= said;
        self.bell.notify_all();
    }
    /// Until somebody asks for the end, and has been answered. Gives the number with which the program ends: 0 if it ended well.
    pub fn wait_for_the_end(&self) -> u8 {
        let mut now = self.now();
        while now.end.is_none() || !now.end_said {
            now = self.bell.wait(now).unwrap_or_else(|e| e.into_inner());
        }
        let (guest, why) = now.end.unwrap_or((false, "none"));
        // Nothing of the guest goes on behind the last word.
        let _ = self.turn(false);
        let code = now.code;
        drop(now);
        self.works.jobs.cancel_all();
        // There may be no server.
        let gone = self.exports.end().unwrap_or_default();
        self.wanted.firmware.settle();
        self.drives.close();
        self.nets.close();
        if let Some(m) = self.machine() {
            m.end();
        }
        if let Some(t) = &self.tpm {
            t.worker.0.close();
        }
        self.events.tell("SHUTDOWN", Some(object([("guest", guest.into()), ("reason", why.into())])));
        self.exports.told_late(&gone);
        self.events.all_read();
        code
    }
}

pub static ALL: &[&[Order<Engine>]] = &[orders::ORDERS, models::ORDERS, people::ORDERS, things::ORDERS, tpm::ORDERS, tree::ORDERS, chars::ORDERS, drives::ORDERS, jobs::ORDERS, moments::ORDERS, bitmaps::ORDERS, exports::ORDERS, nets::ORDERS, moves::ORDERS, crate::sgx::ORDERS];

impl qmp::Engine for Engine {
    fn orders(&self) -> &'static [&'static [Order<Engine>]] {
        ALL
    }
    fn events(&self) -> &'static [Event] {
        orders::EVENTS
    }
    fn architecture(&self) -> &str {
        orders::architecture()
    }
    fn is_made(&self) -> bool {
        self.machine().is_some()
    }
    fn version(&self) -> Json {
        orders::version()
    }
    fn answered(&self) {
        let mut now = self.now();
        if now.end.is_some() && !now.end_said {
            now.end_said = true;
            self.bell.notify_all();
        }
    }
}

/// Puts a card in the old bus.
fn old(pc: &Pc, name: &str, kind: &Device, options: &Options) -> Result<Arc<Slot>, Refused> {
    let port = options.fitting::<u16>("iobase")?.unwrap_or(0x300);
    let interrupt = options.fitting::<u16>("irq")?.unwrap_or(9);
    pc.chip(name, kind, options, &[(0, port.into())], &[("sysbus-irq", interrupt)])
}

/// What the board leaves in the memory, that a guest may have written over: where, and what.
struct Begins {
    all: Vec<(u64, Arc<[u8]>)>,
    chance: Vec<(u64, u32)>,
}
impl Begins {
    fn put(&self, machine: &Arc<Machine>) -> Result<(), Refused> {
        let memory = machine.memory();
        let write = |at: u64, bytes: &[u8]| memory.write(at, bytes).map_err(|_| Refused::new(format!("{} bytes at {at:#x} do not fit in the memory", bytes.len())));
        self.all.iter().try_for_each(|(at, bytes)| write(*at, bytes))?;
        self.chance.iter().try_for_each(|(at, len)| {
            let mut bytes = vec![0; *len as usize];
            let mut done = 0;
            while done < bytes.len() {
                done += rustix::rand::getrandom(&mut bytes[done..], rustix::rand::GetRandomFlags::empty()).map_err(|e| Refused::new(format!("the system gives no bytes of chance: {e}")))?;
            }
            write(*at, &bytes)
        })
    }
}

/// What qtest asks of the program.
pub struct Test(pub Arc<Engine>);

impl Around for Test {
    fn order(&self) -> oxhive_engine_base::Order {
        self.0.board.order_here()
    }
    fn device(&self, path: &str) -> Option<Arc<Slot>> {
        let by_path = self.0.paths.get().and_then(|all| all.iter().find(|(p, _)| p == path));
        // Those of a PC have no path yet: the name of the slot is its last part.
        by_path.map(|(_, s)| s.clone()).or_else(|| self.0.machine()?.slot(path.rsplit('/').next()?))
    }
}

#[cfg(all(test, target_arch = "x86_64"))]
mod tests {
    use super::*;
    use crate::boards::Kernel;
    use oxhive_engine_base::{Device, Made, *};
    use oxhive_engine_talk::qmp::Channel;
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixStream;

    /// Rule 13 of what ours must not do.
    #[test]
    fn what_a_guest_lets_go_without_rest_takes_no_memory() {
        let (to, said) = channel();
        let of = LetGo { all: Arc::default(), heard: Heard::new(to) };
        for n in 0..100_000u64 {
            assert!(of.message((n % 7) as u16, n % 32, 0));
        }
        assert!(!of.message(0, 256, 0) && lock(&of.all).len() == 7 * 32 && said.try_iter().count() == 1);
        lock(&of.all).clear();
        assert!(of.message(1, 1, 0) && said.try_iter().count() == 1);
    }
    use std::thread;
    use std::time::Duration;

    state! {
        struct DoorState: "door", version 1 {
            /// The last thing that was written in it.
            last: u8,
        }
    }
    /// By its port a guest asks for its end or to start again.
    struct Way(DoorState);
    impl Device for Way {
        const NAME: &'static str = "door";
        type Setup = ();
        type State = DoorState;
        fn setup(_: &Options) -> std::result::Result<(), Refused> {
            Ok(())
        }
        fn new((): ()) -> std::result::Result<Self, Refused> {
            Ok(Way(DoorState { last: 0 }))
        }
        fn shape(&self) -> Shape {
            Shape { areas: vec![Area::new("port", 1).accepts(Size::One, Size::One).works(Size::One, Size::One)], lines_in: vec![], lines_out: vec![] }
        }
        fn state(&mut self) -> &mut DoorState {
            &mut self.0
        }
        fn resume(&mut self, _: &mut Cx) {}
        fn reset(&mut self, _: Reset, _: &mut Cx) {
            self.0.last = 0;
        }
        fn read(&mut self, _: Place, _: Size, _: &mut Cx) -> u64 {
            self.0.last.into()
        }
        fn write(&mut self, _: Place, _: Size, value: u64, cx: &mut Cx) {
            self.0.last = value as u8;
            match value {
                1 => cx.tell(Tell::PowerOff),
                2 => cx.tell(Tell::Restart),
                3 => cx.tell(Tell::Watchdog),
                4 => cx.tell(Tell::Crashed { loaded: false }),
                5 => cx.tell(Tell::Crashed { loaded: true }),
                6 => cx.tell(Tell::Down),
                7 => cx.tell(Tell::End(0x55)),
                _ => {}
            }
        }
    }

    const TOP: u64 = 0xffff_f000;
    /// The first byte is how many times it has started.
    const COUNT: u64 = 0x500;
    /// Starts one more, and from the third time on it sleeps.
    const COUNTS: [u8; 14] = [0xfe, 0x06, 0x00, 0x05, 0x80, 0x3e, 0x00, 0x05, 0x03, 0x72, 0x03, 0xf4, 0xeb, 0xfd];
    /// A table of interrupts without room for any, and an interrupt.
    const FAULTS: [u8; 6] = [0x0f, 0x01, 0x1e, 0x10, 0x05, 0xcc];

    fn tells(what: u8) -> Vec<u8> {
        // In the port 0x600, and then it sleeps.
        vec![0xba, 0x00, 0x06, 0xb0, what, 0xee, 0xf4, 0xeb, 0xfd]
    }

    /// The memory that is asked for says which guest it is.
    fn small(w: &Wanted, kernel: Kernel<'_>) -> std::result::Result<crate::boards::Made, Refused> {
        let part = |start, len| Part { start, len, file: None, read_only: false };
        let memory = Memory::new(vec![part(0, 1 << 20), part(TOP, 4096)])?;
        let code = match w.memory {
            Some(1) => [&COUNTS[..], &FAULTS].concat(),
            Some(2) => [&COUNTS[..], &tells(2)].concat(),
            Some(3) => tells(1),
            Some(4) => tells(3),
            Some(n @ 5..=8) => tells(n as u8 - 1),
            _ => vec![0xf4, 0xeb, 0xfd],
        };
        memory.write(TOP + 0xf00, &code).map_err(|_| Refused::new("the code"))?;
        // To 0xff00 of the same segment.
        memory.write(TOP + 0xff0, &[0xe9, 0x0d, 0xff]).map_err(|_| Refused::new("the way to the code"))?;
        let machine = Machine::new(Setup { memory, held: w.held, nobody_in_ports: 0xff, nobody: 0 });
        let slot = machine.add("door", Made::of::<Way>(())?)?;
        machine.place(&slot, 0, Some((Space::PORTS, 0x600)));
        if let Some(k) = kernel {
            k(&machine, None)?;
        }
        Ok(machine.into())
    }
    static SMALL: Board = Board::own(&oxhive_engine_boards::Board { name: "small", cpus: 8, ..oxhive_engine_boards::Board::PLAIN }, small);

    struct Ran {
        engine: Arc<Engine>,
        qmp: BufReader<UnixStream>,
    }
    impl Ran {
        fn line(&mut self) -> String {
            let mut l = String::new();
            self.qmp.read_line(&mut l).unwrap();
            l.trim_end().into()
        }
        /// The next event has this in it.
        fn event(&mut self, has: &[&str]) {
            let l = self.line();
            assert!(has.iter().all(|h| l.contains(h)), "{has:?} in {l}");
        }
        fn ask(&mut self, order: &str) -> String {
            self.qmp.get_mut().write_all(format!("{{'execute': '{order}'}}").as_bytes()).unwrap();
            self.line()
        }
        fn count(&self) -> u8 {
            let mut n = [0];
            self.engine.machine().unwrap().memory().read(COUNT, &mut n).unwrap();
            n[0]
        }
    }

    fn start(guest: u64, cpus: u32, actions: &[(&str, &str)]) -> Option<Ran> {
        let kvm = match Kvm::find(None) {
            Ok(kvm) => kvm,
            Err(e) => {
                assert!(std::env::var_os("OXHIVE_KVM_MUST").is_none(), "{e}");
                tell!("left out: {e}");
                return None;
            }
        };
        let actions = actions.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
        let engine = Arc::new(Engine::new(&SMALL, Wanted { memory: Some(guest), cpus, cpu: Some("host".into()), ..Wanted::default() }, None, true, Some(kvm), actions));
        engine.make().unwrap();
        let (ours, its) = UnixStream::pair().unwrap();
        ours.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        let e = engine.clone();
        thread::spawn(move || Channel::serve(&*e, &e.events, its.try_clone().unwrap(), its, false));
        let e = engine.clone();
        thread::spawn(move || e.hear());
        let mut ran = Ran { engine, qmp: BufReader::new(ours) };
        assert!(ran.line().contains("QMP"));
        assert_eq!(ran.ask("qmp_capabilities"), r#"{"return": {}}"#);
        Some(ran)
    }
    /// The answer to `cont` and what happens after it come in any order.
    fn go(r: &mut Ran, has: &[&[&str]]) {
        r.qmp.get_mut().write_all(b"{'execute': 'cont'}").unwrap();
        r.event(&["RESUME"]);
        let mut left = has.iter();
        let mut answered = false;
        while !answered || left.len() > 0 {
            let l = r.line();
            if l.contains("return") {
                answered = true;
            } else {
                let has = left.next().unwrap_or_else(|| panic!("and {l}"));
                assert!(has.iter().all(|h| l.contains(h)), "{has:?} in {l}");
            }
        }
    }

    #[test]
    fn a_guest_that_its_watchdog_ends() {
        for (action, after) in [("pause", &["STOP"][..]), ("none", &[]), ("poweroff", &["SHUTDOWN", "guest-shutdown"])] {
            let Some(mut r) = start(4, 1, &[("watchdog", action)]) else { return };
            let told = format!(r#""action": "{action}""#);
            let said: &[&str] = &["WATCHDOG", &told];
            if after.is_empty() {
                go(&mut r, &[said]);
                assert!(r.ask("query-status").contains(r#""status": "running""#));
            } else if action == "pause" {
                go(&mut r, &[said, after]);
                assert!(r.ask("query-status").contains(r#""status": "watchdog""#));
            } else {
                go(&mut r, &[said]);
                assert_eq!(r.engine.wait_for_the_end(), 0);
                r.event(after);
            }
        }
    }

    #[test]
    fn a_guest_that_says_by_a_device_that_it_has_crashed() {
        for (action, told, after) in [("none", "run", "running"), ("pause", "pause", "guest-panicked"), ("shutdown", "poweroff", ""), ("exit-failure", "poweroff", "")] {
            let Some(mut r) = start(5, 1, &[("panic", action)]) else { return };
            let told = format!(r#""action": "{told}""#);
            let said: &[&str] = &["GUEST_PANICKED", &told];
            if action == "none" {
                go(&mut r, &[said]);
            } else {
                go(&mut r, &[said, &["STOP"]]);
            }
            if after.is_empty() {
                assert_eq!(r.engine.wait_for_the_end(), u8::from(action == "exit-failure"));
                r.event(&["SHUTDOWN", "guest-panic"]);
            } else {
                assert!(r.ask("query-status").contains(&format!(r#""status": "{after}""#)));
            }
        }
        // One that looks after it itself goes on.
        let Some(mut r) = start(6, 1, &[("panic", "shutdown")]) else { return };
        go(&mut r, &[&["GUEST_CRASHLOADED", r#""action": "run""#]]);
        assert!(r.ask("query-status").contains(r#""status": "running""#));
    }

    #[test]
    fn a_guest_that_says_how_it_ends() {
        for (guest, code, says) in [(7, 0, true), (8, 0x55, false)] {
            let Some(mut r) = start(guest, 1, &[]) else { return };
            r.qmp.get_mut().write_all(b"{'execute': 'cont'}").unwrap();
            assert_eq!(r.engine.wait_for_the_end(), code);
            let mut lines = Vec::new();
            while !lines.last().is_some_and(|l: &String| l.contains("SHUTDOWN") && l.contains("guest-shutdown")) {
                lines.push(r.line());
                assert!(!lines.last().unwrap().is_empty(), "{lines:?}");
            }
            assert_eq!(lines.iter().any(|l| l.contains("GUEST_PVSHUTDOWN")), says, "{lines:?}");
        }
        // It stays, as was asked: that number is of a program that ended.
        let Some(mut r) = start(8, 1, &[("shutdown", "pause")]) else { return };
        go(&mut r, &[&["SHUTDOWN", "guest-shutdown"], &["STOP"]]);
        assert!(r.ask("query-status").contains(r#""status": "shutdown""#));
        r.engine.end(false, "host-qmp-quit", true);
        assert_eq!(r.engine.wait_for_the_end(), 0);
    }

    #[test]
    fn a_guest_that_starts_again() {
        for guest in [1, 2] {
            let Some(mut r) = start(guest, 1, &[]) else { return };
            let again: &[&str] = &["RESET", r#""guest": true"#, "guest-reset"];
            go(&mut r, &[again, again]);
            // It is the third time, and it sleeps.
            assert!(r.ask("query-status").contains(r#""status": "running""#));
            for _ in 0..200 {
                if r.count() == 3 {
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
            assert_eq!(r.count(), 3);
            assert!(r.ask("system_reset").contains("host-qmp-system-reset"));
            assert_eq!(r.line(), r#"{"return": {}}"#);
        }
    }

    #[test]
    fn a_guest_that_ends() {
        let Some(mut r) = start(3, 1, &[]) else { return };
        r.qmp.get_mut().write_all(b"{'execute': 'cont'}").unwrap();
        assert_eq!(r.engine.wait_for_the_end(), 0);
        assert_eq!(r.engine.now().end, Some((true, "guest-shutdown")));

        let mut r = start(3, 1, &[("shutdown", "pause")]).unwrap();
        go(&mut r, &[&["SHUTDOWN", "guest-shutdown"], &["STOP"]]);
        let l = r.ask("query-status");
        assert!(l.contains(r#""running": false"#) && l.contains(r#""status": "shutdown""#), "{l}");
        assert!(r.ask("cont").contains("Resetting the Virtual Machine is required"));
        assert!(r.ask("system_reset").contains("RESET"));
        r.line();
        go(&mut r, &[&["SHUTDOWN"], &["STOP"]]);

        let mut r = start(1, 1, &[("reboot", "shutdown")]).unwrap();
        r.qmp.get_mut().write_all(b"{'execute': 'cont'}").unwrap();
        assert_eq!(r.engine.wait_for_the_end(), 0);
        assert_eq!(r.engine.now().end, Some((true, "guest-reset")));
    }

    #[test]
    fn a_guest_that_cannot_go_on() {
        let Some(mut r) = start(0, 2, &[]) else { return };
        go(&mut r, &[]);
        r.engine.heard.say(What::Broken("a trial: it cannot go on".into()));
        r.event(&["STOP"]);
        let l = r.ask("query-status");
        assert!(l.contains(r#""running": false"#) && l.contains(r#""status": "internal-error""#), "{l}");
        assert!(r.ask("cont").contains("GenericError"));
    }

    #[test]
    fn its_processors_and_stopping() {
        let Some(mut r) = start(0, 3, &[]) else { return };
        let l = r.ask("query-cpus-fast");
        assert_eq!(l.matches("cpu-index").count(), 3, "{l}");
        assert!(l.contains(r#""qom-path": "/machine/unattached/device[2]""#), "{l}");
        assert!(r.engine.processors.get().unwrap().list().iter().all(|thread| *thread != 0));
        for _ in 0..50 {
            go(&mut r, &[]);
            assert!(r.ask("stop").contains("STOP"));
            r.line();
        }
        assert!(r.ask("query-status").contains("paused"));
    }
}
