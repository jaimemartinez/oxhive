// Spec: docs/engine-specs/qmp.md
//! The program as those who give orders see it.
use crate::told::tell;
use crate::boards::{self, Board, Kept, Made, Wanted};
use crate::chars::{self, Char, Chars};
use crate::drives::{self, Drives, Joined, Of};
use crate::ide::Plugged;
use crate::line::Values;
use crate::moves::{self, Moves};
use crate::nets::{self, Nets};
use crate::processors::{Heard, Kvm, Processors, Trouble, What};
use crate::exports::{self, Exports};
use crate::jobs::{self, Works};
use crate::{bitmaps, linux, models, moments, orders, people, smbios, things, tree};
use oxhive_engine_base::{Kind as Device, Machine, Opt, Options, Refused, Reset, Slot, Tell};
use oxhive_engine_boards::Pc;
use oxhive_engine_boards::board::{Again, Orders, Processor, Thing};
use oxhive_engine_cards::NAMES;
use oxhive_engine_pci::{Function, lpc, mch, piix4pm};
use oxhive_engine_talk::json::{Json, object};
use oxhive_engine_talk::objects::Tree;
use oxhive_engine_talk::qmp::{self, Event, Events, Order};
use oxhive_engine_talk::qtest::Around;
use std::sync::atomic::Ordering::SeqCst;
use std::sync::mpsc::{Receiver, channel};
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
    /// How the processors are made. `None` if a test takes their place.
    kvm: Option<Kvm>,
    machine: Arc<OnceLock<Arc<Machine>>>,
    pc: Arc<Kept>,
    /// Of a board that has them.
    pub processors: OnceLock<Processors>,
    /// The places for processors, of a board that says them.
    pub places: OnceLock<Vec<Processor>>,
    /// What is in the memory after each reset.
    begins: OnceLock<Begins>,
    /// The orders of a test that only its board has.
    of_board: OnceLock<Mutex<Orders>>,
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
    pub options: Options,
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
    SHORT.iter().find(|(s, _)| *s == name).map_or(name, |(_, n)| n)
}

/// The type of device that a name is of, also one of a model of a card.
fn kind_of(name: &str) -> Option<&'static Device> {
    let whole = NAMES.iter().find(|(n, ..)| *n == name).map_or_else(|| whole_name(name), |(_, kind, _)| kind);
    [oxhive_engine_virtio::KINDS, oxhive_engine_pci::KINDS, oxhive_engine_cards::KINDS].into_iter().flatten().copied().find(|k| k.name == whole)
}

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
        Ok(Asked { kind, id: of("id"), drive: of("drive"), netdev, options: Options(rest) })
    }
}

impl Engine {
    pub fn new(board: &'static Board, wanted: Wanted, name: Option<String>, stopped: bool, kvm: Option<Kvm>, actions: Vec<(String, String)>) -> Engine {
        let now = Now { status: "prelaunch", end: None, end_said: false, code: 0, actions };
        let (to, said) = channel();
        let events = Arc::<Events>::default();
        let drives = Arc::<Drives>::default();
        let exports = Exports::new(events.clone(), drives.clone());
        Engine { board, wanted, name, events: events.clone(), tree: Tree::default(), chars: Chars::default(), drives, exports, works: Works::new(events), nets: Nets::default(), moves: Moves::default(), cables: Vec::new(), devices: Vec::new(), plugged: Vec::new(), kvm, machine: Arc::default(), pc: Arc::default(), processors: OnceLock::new(), places: OnceLock::new(), begins: OnceLock::new(), of_board: OnceLock::new(), paths: OnceLock::new(), heard: Heard::new(to), said: Mutex::new(Some(said)), now: Mutex::new(now), bell: Condvar::new(), stopped }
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
    pub fn has_kvm(&self) -> bool {
        self.kvm.is_some()
    }
    /// The drive of the device that is there.
    pub fn drive_of(&self, path: &str) -> Option<&str> {
        self.devices.iter().filter_map(|d| d.drive.as_deref()).find(|d| self.path_of(d) == path)
    }
    /// Where the device of a drive is in the tree.
    pub fn path_of(&self, drive: &str) -> String {
        self.path_of_drive(drive, self.drives.of(drive).as_ref())
    }
    /// The same, for whoever has the drives in the hand: this asks them nothing.
    pub fn path_of_drive(&self, drive: &str, of: Option<&Of>) -> String {
        if let Some(of) = of {
            return of.path();
        }
        self.devices.iter().position(|d| d.drive.as_deref() == Some(drive)).map(|n| self.path(n)).unwrap_or_default()
    }
    /// Where the device that was asked for in that order is. Those without a name are numbered apart.
    fn path(&self, n: usize) -> String {
        match &self.devices[n].id {
            Some(id) => format!("/machine/peripheral/{id}"),
            None => format!("/machine/peripheral-anon/device[{}]", self.devices[..n].iter().filter(|d| d.id.is_none()).count()),
        }
    }

    /// Makes the machine, turns it on, and starts it unless it was asked to wait.
    pub fn make(&self) -> Result<(), String> {
        let text = |e: Refused| e.to_string();
        let (mut made, processors) = match &self.kvm {
            None => (self.board.build(&self.wanted, None).map_err(text)?, None),
            Some(kvm) => Processors::make(self.board, &self.wanted, kvm, &self.heard).map_err(text)?,
        };
        let own = self.fill(&mut made)?;
        let Made { all, pc, taken } = made;
        let machine = all.machine;
        if let Some(ready) = all.ready {
            ready(&machine).map_err(text)?;
        }
        if let Some(pc) = &pc {
            boards::tell(pc, &self.wanted, &self.about(processors.as_ref()).map_err(text)?, taken, Arc::downgrade(&self.pc)).map_err(text)?;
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
            _ => {}
        }));
        machine.reset_all(Reset::On);
        let begins = Begins { all: all.begins, chance: all.chance, again: all.again.map(Mutex::new) };
        begins.put(&machine).map_err(text)?;
        let _ = self.places.set(all.processors);
        let _ = self.begins.set(begins);
        if let Some(orders) = all.orders {
            let _ = self.of_board.set(Mutex::new(orders));
        }
        if let Some(p) = processors {
            for slot in machine.slots() {
                p.hear(&machine, &slot).map_err(text)?;
            }
            let _ = self.processors.set(p);
        }
        if let Some(pc) = pc {
            let _ = self.pc.set(Mutex::new(pc));
        }
        if self.moves.from.is_none() {
            self.begin().map_err(text)?;
        }
        self.machine.set(machine).map_err(|_| "it is already made")?;
        self.tree.become_("/machine", Arc::new(tree::Machine(format!("{}-machine", self.board.name)))).map_err(|e| e.text)?;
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
        if !self.plugged.is_empty() {
            let disks = made.pc.as_ref().and_then(|pc| pc.disks.clone()).ok_or("this machine has no controller of drives")?;
            let which = self.plugged.iter().map(|p| Joined { place: p.place, drive: p.drive, of: p.of.clone() }).collect();
            self.drives.join_all(which, machine, &disks, self.told())?;
        }
        for (n, d) in self.devices.iter().enumerate() {
            let name = d.id.clone().unwrap_or_else(|| format!("device[{n}]"));
            let bad = |e: String| format!("-device {}: {e}", d.kind.name);
            if let Some(drive) = &d.drive {
                self.drives.is_free(drive).map_err(bad)?;
            }
            let mut options = d.options.clone();
            // One queue for each processor: each one hears then only of what it asked for itself.
            if options.text("num-queues").is_none() && d.kind.options.iter().any(|o| o.name == "num-queues") {
                options.0.push(("num-queues".into(), self.wanted.cpus.clamp(1, 1024).to_string()));
            }
            let card = nets::is_card(d.kind);
            if card {
                self.nets.prepare(d.kind, d.netdev.as_deref(), &mut options).map_err(bad)?;
            }
            // One of the old bus says where it is, and the rest are asked by the guest.
            let no_bus = |bus: &str| bad(format!("No '{bus}' bus found for device '{}'", d.kind.name));
            let slot = if d.kind.name == "ne2k_isa" { old(made.pc.as_ref().ok_or_else(|| no_bus("ISA"))?, &name, d.kind, &options) } else { made.buses().ok_or_else(|| no_bus("PCI"))?.add(&name, d.kind, options) }.map_err(|e| bad(e.to_string()))?;
            if card {
                self.nets.join(&name, d.netdev.as_deref(), machine, &slot).map_err(bad)?;
            }
            if let Some(drive) = &d.drive {
                self.drives.join(drive, machine, &slot, self.told()).map_err(bad)?;
            }
            own.push(Thing { path: self.path(n), kind: d.kind.name.into(), values: tree::of_device(&d.options, d.kind.options), slot: Some(slot) });
        }
        Ok(own)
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
    /// What SMBIOS says of the processors.
    fn about(&self, p: Option<&Processors>) -> Result<smbios::Processors, Refused> {
        // Without any to ask, those of the model that a PC has if nobody chooses.
        let says = p.map_or(Ok([0x60fb1, 0x78b_fbfd]), Processors::says)?;
        Ok(smbios::Processors { shape: [1, self.wanted.cpus.max(1), 1], says })
    }
    /// After each reset, with everything stopped: a kernel without firmware is put in the memory again, as nobody else would.
    fn begin(&self) -> Result<(), Refused> {
        if !self.board.is_pc() {
            // It is among what the board leaves in the memory.
            return Ok(());
        }
        let Some(kernel) = self.wanted.kernel.as_ref().filter(|_| self.wanted.firmware.is_empty()) else { return Ok(()) };
        let (Some(pc), Some(p)) = (self.pc.get(), self.processors.get()) else {
            return Err(Refused::new("a kernel without firmware needs a PC and its processors"));
        };
        let pc = pc.lock().unwrap_or_else(|e| e.into_inner());
        let smbios = smbios::made(&pc, &self.wanted.smbios, self.wanted.uuid, &self.about(Some(p))?)?;
        let start = linux::load(kernel, &pc, self.board.version.is_some_and(|v| v.q35), self.wanted.cpus, p.taken(), smbios)?;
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
            ("running", false) | ("prelaunch" | "paused" | "watchdog" | "postmigrate", true) => {}
            ("inmigrate", true) => return Err("the machine has not come yet: migrate-incoming says from where".into()),
            ("io-error", true) => self.drives.again(),
            (_, false) => return Ok(()),
            (_, true) => return Err("Resetting the Virtual Machine is required".into()),
        }
        if on {
            self.moves.goes_on()?;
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
    /// All of it as when it was turned on. It goes on if it was going.
    pub fn restart(&self, mut now: MutexGuard<'_, Now>, guest: bool, why: &'static str) -> Result<(), String> {
        let Some(machine) = self.machine() else { return Ok(()) };
        let was = now.status;
        if was == "running" {
            self.turn(false)?;
        }
        machine.reset_all(Reset::Machine);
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
        for (at, what) in said {
            let mut now = self.now();
            if at != self.heard.at.load(SeqCst) && !matches!(what, What::NoMemory(_) | What::Net(..) | What::Move(_)) {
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
                What::Watchdog => {
                    let action = now.action("watchdog", "reset");
                    self.events.tell("WATCHDOG", Some(object([("action", action.as_str().into())])));
                    match action.as_str() {
                        "none" => {}
                        "debug" => tell!("watchdog: the guest did not say in time that it goes on"),
                        "poweroff" => self.over(now, "guest-shutdown"),
                        "reset" => {
                            if let Err(why) = self.restart(now, true, "guest-reset") {
                                self.broken(self.now(), &why);
                            }
                        }
                        // The other two need a button and an interrupt that are not there yet: the machine stops, and whoever has it sees why.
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
        self.events.tell("SHUTDOWN", Some(object([("guest", guest.into()), ("reason", why.into())])));
        self.exports.told_late(&gone);
        self.events.all_read();
        code
    }
}

pub static ALL: &[&[Order<Engine>]] = &[orders::ORDERS, models::ORDERS, people::ORDERS, things::ORDERS, tree::ORDERS, chars::ORDERS, drives::ORDERS, jobs::ORDERS, moments::ORDERS, bitmaps::ORDERS, exports::ORDERS, nets::ORDERS, moves::ORDERS];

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
    again: Option<Mutex<Again>>,
}
impl Begins {
    fn put(&self, machine: &Arc<Machine>) -> Result<(), Refused> {
        let memory = machine.memory();
        let write = |at: u64, bytes: &[u8]| memory.write(at, bytes).map_err(|_| Refused::new(format!("{} bytes at {at:#x} do not fit in the memory", bytes.len())));
        self.all.iter().try_for_each(|(at, bytes)| write(*at, bytes))?;
        let more = match &self.again {
            Some(again) => (*again.lock().unwrap_or_else(|e| e.into_inner()))(machine)?,
            None => Vec::new(),
        };
        self.chance.iter().chain(&more).try_for_each(|(at, len)| {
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
    fn other(&mut self, words: &[&str]) -> Option<String> {
        let mut orders = self.0.of_board.get()?.lock().unwrap_or_else(|e| e.into_inner());
        (*orders)(words)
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
        let kvm = match Kvm::find(None, Some("host".into())) {
            Ok(kvm) => kvm,
            Err(e) => {
                assert!(std::env::var_os("OXHIVE_KVM_MUST").is_none(), "{e}");
                tell!("left out: {e}");
                return None;
            }
        };
        let actions = actions.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
        let engine = Arc::new(Engine::new(&SMALL, Wanted { memory: Some(guest), cpus, ..Wanted::default() }, None, true, Some(kvm), actions));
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
