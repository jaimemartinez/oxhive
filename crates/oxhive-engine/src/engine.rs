// Spec: docs/engine-specs/qmp.md
//! The program as those who give orders see it.
use crate::boards::{self, Board, Kept, Made, Wanted};
use crate::chars::{self, Char, Chars};
use crate::drives::{self, Drives};
use crate::line::Values;
use crate::moves::{self, Moves};
use crate::nets::{self, Nets};
use crate::processors::{Heard, Kvm, Processors, Trouble, What};
use crate::{linux, models, orders, people, smbios, things, tree};
use oxhive_engine_base::{Kind as Device, Machine, Opt, Options, Refused, Reset, Slot, Tell};
use oxhive_engine_boards::Pc;
use oxhive_engine_cards::NAMES;
use oxhive_engine_pci::{Function, lpc, mch, piix4pm};
use oxhive_engine_talk::json::{Json, object};
use oxhive_engine_talk::objects::Tree;
use oxhive_engine_talk::qmp::{self, Event, Events, Order};
use oxhive_engine_talk::qtest::Around;
use std::sync::atomic::Ordering::SeqCst;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, Weak};
use std::time::Duration;

pub struct Engine {
    pub board: &'static Board,
    pub wanted: Wanted,
    pub name: Option<String>,
    pub events: Events,
    pub tree: Tree,
    pub chars: Chars,
    pub drives: Drives,
    pub nets: Nets,
    pub moves: Moves,
    /// Which device has which one at the other end of its cable.
    pub cables: Vec<(String, Arc<Char>)>,
    /// What `-device` asks for.
    pub devices: Vec<Asked>,
    /// How the processors are made. `None` if a test takes their place.
    kvm: Option<Kvm>,
    machine: Arc<OnceLock<Arc<Machine>>>,
    pc: Arc<Kept>,
    /// Of a board that has them.
    pub processors: OnceLock<Processors>,
    /// What the guest asks for goes in by the first, and comes out by the second.
    heard: Heard,
    said: Mutex<Option<Receiver<(u64, What)>>>,
    now: Mutex<Now>,
    bell: Condvar,
    /// It waits for `cont`.
    stopped: bool,
    /// `-incoming`: from where another machine comes, or `defer`.
    pub incoming: Option<String>,
    /// For what goes on after the order that began it.
    me: OnceLock<Weak<Engine>>,
}

pub struct Now {
    pub status: &'static str,
    /// How it will be if its move fails, or what somebody said of how it has to be when it comes.
    after: Option<&'static str>,
    /// Why it ends, once somebody asked for it: whether it was the guest, and the word of `ShutdownCause`.
    end: Option<(bool, &'static str)>,
    /// And whoever asked has its answer.
    end_said: bool,
    /// The program ends with a fault.
    failed: bool,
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
        let now = Now { status: "prelaunch", after: None, end: None, end_said: false, failed: false, actions };
        let (to, said) = channel();
        Engine { board, wanted, name, events: Events::default(), tree: Tree::default(), chars: Chars::default(), drives: Drives::default(), nets: Nets::default(), cables: Vec::new(), devices: Vec::new(), kvm, machine: Arc::default(), pc: Arc::default(), processors: OnceLock::new(), heard: Heard::new(to), said: Mutex::new(Some(said)), now: Mutex::new(now), bell: Condvar::new(), stopped, moves: Moves::default(), incoming: None, me: OnceLock::new() }
    }
    /// From here on it is of several.
    pub fn shared(self) -> Arc<Engine> {
        let this = Arc::new(self);
        let _ = this.me.set(Arc::downgrade(&this));
        this
    }
    pub fn whole(&self) -> Result<Arc<Engine>, String> {
        self.me.get().and_then(Weak::upgrade).ok_or_else(|| "the program ends".into())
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
    pub fn has_kvm(&self) -> bool {
        self.kvm.is_some()
    }
    /// Where the device of a drive is in the tree.
    fn path_of(&self, drive: &str) -> String {
        match self.devices.iter().enumerate().find(|(_, d)| d.drive.as_deref() == Some(drive)) {
            Some((_, Asked { id: Some(id), .. })) => format!("/machine/peripheral/{id}"),
            Some((n, _)) => format!("/machine/peripheral-anon/device[{n}]"),
            None => String::new(),
        }
    }

    /// Makes the machine, turns it on, and starts it unless it was asked to wait.
    pub fn make(&self) -> Result<(), String> {
        let text = |e: Refused| e.to_string();
        let (Made { machine, mut pc, taken }, processors) = match &self.kvm {
            None => ((self.board.make)(&self.wanted, None).map_err(text)?, None),
            Some(kvm) => Processors::make(self.board, &self.wanted, kvm, &self.heard).map_err(text)?,
        };
        self.fill(&machine, pc.as_mut())?;
        if let Some(pc) = &pc {
            boards::tell(pc, &self.wanted, &self.about(processors.as_ref()).map_err(text)?, taken, Arc::downgrade(&self.pc)).map_err(text)?;
        }
        let heard = self.heard.clone();
        machine.listen(Box::new(move |name, tell| match tell {
            Tell::Said(text) => eprintln!("{name}: {text}"),
            Tell::Restart => heard.say(What::Restart),
            Tell::PowerOff => heard.say(What::PowerOff),
            Tell::Watchdog => heard.say(What::Watchdog),
            _ => {}
        }));
        machine.reset_all(Reset::On);
        if let Some(p) = processors {
            for slot in machine.slots() {
                p.hear(&machine, &slot).map_err(text)?;
            }
            let _ = self.processors.set(p);
        }
        if let Some(pc) = pc {
            let _ = self.pc.set(Mutex::new(pc));
        }
        if self.incoming.is_none() {
            self.begin().map_err(text)?;
        }
        self.machine.set(machine).map_err(|_| "it is already made")?;
        self.tree.become_("/machine", Arc::new(tree::Machine(format!("{}-machine", self.board.name)))).map_err(|e| e.text)?;
        // Whoever looked before and does not sleep yet has this lock.
        let mut now = self.now();
        self.bell.notify_all();
        crate::processors::give_back();
        if let Some(uri) = &self.incoming {
            (now.status, now.after) = ("inmigrate", self.stopped.then_some("paused"));
            drop(now);
            self.moves.will_come();
            return if uri == "defer" { Ok(()) } else { moves::wait_for(&self.whole()?, uri, true) };
        }
        drop(now);
        if !self.stopped {
            self.go(true)?;
        }
        Ok(())
    }
    /// The devices that were asked for, and the other end of each cable.
    fn fill(&self, machine: &Arc<Machine>, mut pc: Option<&mut Pc>) -> Result<(), String> {
        for (name, end) in &self.cables {
            let slot = machine.slot(name).ok_or_else(|| format!("this machine has no {name}"))?;
            machine.set_outside(&slot, |back| end.clone().outside(back));
        }
        for (n, d) in self.devices.iter().enumerate() {
            let name = d.id.clone().unwrap_or_else(|| format!("device[{n}]"));
            let bad = |e: String| format!("-device {}: {e}", d.kind.name);
            let pc = pc.as_mut().ok_or_else(|| bad(format!("No '{}' bus found for device '{}'", "PCI", d.kind.name)))?;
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
            let slot = if d.kind.name == "ne2k_isa" { old(pc, &name, d.kind, &options) } else { pc.add(&name, d.kind, options) }.map_err(|e| bad(e.to_string()))?;
            if card {
                self.nets.join(&name, d.netdev.as_deref(), machine, &slot).map_err(bad)?;
            }
            if let Some(drive) = &d.drive {
                let heard = self.heard.clone();
                let told = move |drive: &str, t: &oxhive_engine_disk::Trouble| {
                    eprintln!("the drive {drive}: {}", t.text);
                    if t.kept {
                        heard.say(What::Drive(Trouble { drive: drive.into(), writing: t.writing, full: t.full, text: t.text.clone() }));
                    }
                };
                self.drives.join(drive, machine, &slot, told).map_err(bad)?;
            }
        }
        Ok(())
    }
    /// What SMBIOS says of the processors.
    fn about(&self, p: Option<&Processors>) -> Result<smbios::Processors, Refused> {
        // Without any to ask, those of the model that a PC has if nobody chooses.
        let says = p.map_or(Ok([0x60fb1, 0x78b_fbfd]), Processors::says)?;
        Ok(smbios::Processors { shape: [1, self.wanted.cpus.max(1), 1], says })
    }
    /// After each reset, with everything stopped: a kernel without firmware is put in the memory again, as nobody else would.
    fn begin(&self) -> Result<(), Refused> {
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
            ("finish-migrate", true) => return Err("Migration is not finalized yet".into()),
            ("finish-migrate", false) => {
                now.after = Some("paused");
                return Ok(());
            }
            ("inmigrate", _) => {
                now.after = (!on).then_some("paused");
                return Ok(());
            }
            // It went to another computer: whoever says this knows that it does not run there.
            ("running", false) | ("prelaunch" | "paused" | "watchdog" | "postmigrate", true) => {}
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
            eprintln!("{e}");
        }
        now.status = status;
    }
    /// All of it as when it was turned on. It goes on if it was going.
    pub fn restart(&self, mut now: MutexGuard<'_, Now>, guest: bool, why: &'static str) -> Result<(), String> {
        let Some(machine) = self.machine() else { return Ok(()) };
        let was = now.status;
        match was {
            "running" => self.turn(false)?,
            "finish-migrate" => return Err("Migration is not finalized yet".into()),
            // It never ran, and what comes takes the place of all that it has.
            "inmigrate" => return Ok(()),
            _ => {}
        }
        machine.reset_all(Reset::Machine);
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
            let _one = self.heard.one();
            let mut now = self.now();
            if at != self.heard.at.load(SeqCst) && !matches!(what, What::NoMemory(_) | What::Net(..)) {
                continue;
            }
            match what {
                What::Restart | What::TripleFault(_) => {
                    if let What::TripleFault(why) = &what {
                        eprintln!("{why}");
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
                What::Net(id, who) => nets::told(self, &id, who.as_ref()),
                What::PowerOff => self.over(now, "guest-shutdown"),
                What::Watchdog => {
                    let action = now.action("watchdog", "reset");
                    self.events.tell("WATCHDOG", Some(object([("action", action.as_str().into())])));
                    match action.as_str() {
                        "none" => {}
                        "debug" => eprintln!("watchdog: the guest did not say in time that it goes on"),
                        "poweroff" => self.over(now, "guest-shutdown"),
                        "reset" => {
                            if let Err(why) = self.restart(now, true, "guest-reset") {
                                self.broken(self.now(), &why);
                            }
                        }
                        // The other two need a button and an interrupt that are not there yet: the machine stops, and whoever has it sees why.
                        other => {
                            if other != "pause" {
                                eprintln!("watchdog: '{other}' is not there yet: the machine stops");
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
                    now.failed = action == "exit-failure";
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
        eprintln!("{why}");
        self.halt(&mut now, "internal-error");
        self.events.tell("STOP", None);
    }

    /// Stops the machine for the last part of a move, and says how it was. What the guest asked for and nobody has done yet is done first: the other computer would not know of it.
    pub fn stops(&self) -> Result<&'static str, String> {
        loop {
            let mut now = self.now();
            if now.end.is_some() {
                return Err("the program ends".into());
            }
            let was = now.status;
            if was == "running" {
                self.turn(false)?;
            }
            if !self.heard.waits() {
                (now.status, now.after) = ("finish-migrate", None);
                if was == "running" {
                    self.events.tell("STOP", None);
                }
                return Ok(was);
            }
            if was == "running" {
                self.turn(true)?;
            }
            drop(now);
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    /// The machine did not go, and is as it was, unless somebody stopped it meanwhile.
    pub fn stays(&self, was: &'static str) {
        let mut now = self.now();
        now.status = now.after.take().filter(|_| was == "running").unwrap_or(was);
        if let Err(why) = self.moves.goes_on() {
            return self.broken(now, &why);
        }
        if now.status == "running" && now.end.is_none() {
            match self.turn(true) {
                Ok(()) => self.events.tell("RESUME", None),
                Err(why) => self.broken(now, &why),
            }
        }
    }
    /// It is of another computer now.
    pub fn went(&self) {
        let mut now = self.now();
        (now.status, now.after) = ("postmigrate", None);
    }
    /// It is here, and it was like that where it comes from. `go`: nobody else has it, and it may go on.
    pub fn came(&self, was: &str, go: bool) -> Result<(), String> {
        let mut now = self.now();
        if now.end.is_some() {
            return Err("the program ends".into());
        }
        now.status = match was {
            "running" if go && now.after != Some("paused") => {
                self.turn(true)?;
                self.events.tell("RESUME", None);
                "running"
            }
            "running" => "paused",
            other => HOW.iter().find(|h| **h == other).ok_or_else(|| format!("the machine was {other:?}, and that is not known here"))?,
        };
        now.after = None;
        Ok(())
    }
    /// The program ends, and not well.
    pub fn fails(&self) {
        self.now().failed = true;
        self.end(false, "host-error", true);
    }

    pub fn end(&self, guest: bool, why: &'static str, said: bool) {
        let mut now = self.now();
        now.end.get_or_insert((guest, why));
        now.end_said |= said;
        self.bell.notify_all();
    }
    /// Until somebody asks for the end, and has been answered. Whether it ended well.
    pub fn wait_for_the_end(&self) -> bool {
        let mut now = self.now();
        while now.end.is_none() || !now.end_said {
            now = self.bell.wait(now).unwrap_or_else(|e| e.into_inner());
        }
        let (guest, why) = now.end.unwrap_or((false, "none"));
        // Nothing of the guest goes on behind the last word.
        let _ = self.turn(false);
        let well = !now.failed;
        drop(now);
        self.wanted.firmware.settle(|name| self.machine()?.slot(name));
        self.drives.close();
        self.nets.close();
        if let Some(m) = self.machine() {
            m.end();
        }
        self.events.tell("SHUTDOWN", Some(object([("guest", guest.into()), ("reason", why.into())])));
        self.events.all_read();
        well
    }
}

/// How a machine that comes can be, besides running.
pub const HOW: &[&str] = &["prelaunch", "paused", "shutdown", "io-error", "watchdog", "guest-panicked", "internal-error"];

pub static ALL: &[&[Order<Engine>]] = &[orders::ORDERS, models::ORDERS, people::ORDERS, things::ORDERS, tree::ORDERS, chars::ORDERS, drives::ORDERS, nets::ORDERS, moves::ORDERS];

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

/// What qtest asks of the program.
pub struct Test(pub Arc<Engine>);

impl Around for Test {
    fn order(&self) -> oxhive_engine_base::Order {
        self.0.board.order
    }
    fn device(&self, path: &str) -> Option<Arc<Slot>> {
        // The names of the slots are the last part of their path until there is a tree.
        self.0.machine()?.slot(path.rsplit('/').next()?)
    }
}

#[cfg(all(test, target_arch = "x86_64"))]
mod tests {
    use super::*;
    use crate::boards::Kernel;
    use oxhive_engine_base::{Device, Made, *};
    use oxhive_engine_talk::qmp::Channel;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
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

    /// Counts at `COUNT`, in 32 bits, and writes each number in its place of the 64 KiB from `FULL` on, without rest.
    const WRITES: [u8; 25] = [0xb8, 0x00, 0x10, 0x8e, 0xc0, 0x66, 0xff, 0x06, 0x00, 0x05, 0x66, 0xa1, 0x00, 0x05, 0x89, 0xc7, 0xc1, 0xe7, 0x02, 0x26, 0x66, 0x89, 0x05, 0xeb, 0xec];
    const FULL: u64 = 0x1_0000;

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
            Some(5) => WRITES.to_vec(),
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
    static SMALL: Board = Board { name: "small", cpus: 8, make: small, ..Board::PLAIN };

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
        start_with(guest, cpus, actions, None)
    }
    fn start_with(guest: u64, cpus: u32, actions: &[(&str, &str)], from: Option<&str>) -> Option<Ran> {
        let kvm = match Kvm::find(None, Some("host".into())) {
            Ok(kvm) => kvm,
            Err(e) => {
                assert!(std::env::var_os("OXHIVE_KVM_MUST").is_none(), "{e}");
                eprintln!("left out: {e}");
                return None;
            }
        };
        let actions = actions.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
        let mut engine = Engine::new(&SMALL, Wanted { memory: Some(guest), cpus, ..Wanted::default() }, None, true, Some(kvm), actions);
        engine.incoming = from.map(String::from);
        let engine = engine.shared();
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
                assert!(r.engine.wait_for_the_end());
                r.event(after);
            }
        }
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
        assert!(r.engine.wait_for_the_end());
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
        assert!(r.engine.wait_for_the_end());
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

    impl Ran {
        /// The answer to an order with arguments, whatever is told meanwhile.
        fn say(&mut self, order: &str, with: &str) -> String {
            self.qmp.get_mut().write_all(format!("{{'execute': '{order}', 'arguments': {{{with}}}}}").as_bytes()).unwrap();
            loop {
                let l = self.line();
                if !l.contains(r#""event""#) {
                    return l;
                }
            }
        }
        fn done(&mut self, order: &str, with: &str) {
            assert_eq!(self.say(order, with), r#"{"return": {}}"#, "{order} {with}");
        }
        /// Until its move is over, well or not, and so is what goes after it.
        fn until_over(&mut self) -> String {
            for _ in 0..4000 {
                let l = self.say("query-migrate", "");
                let state = self.say("query-status", "");
                if (l.contains(r#""status": "completed""#) || l.contains(r#""status": "failed""#)) && !state.contains("finish-migrate") {
                    return l;
                }
                thread::sleep(Duration::from_millis(10));
            }
            panic!("the move never ends: {}", self.say("query-migrate", ""));
        }
        /// Until its move is so.
        fn until(&mut self, status: &str) -> String {
            let wanted = format!(r#""status": "{status}""#);
            for _ in 0..2000 {
                let l = self.say("query-migrate", "");
                if l.contains(&wanted) {
                    return l;
                }
                thread::sleep(Duration::from_millis(10));
            }
            panic!("it is never {status}: {}", self.say("query-migrate", ""));
        }
        fn is(&mut self, status: &str) {
            let l = self.say("query-status", "");
            assert!(l.contains(&format!(r#""status": "{status}""#)), "{status}: {l}");
        }
        fn all(&self) -> Vec<u8> {
            let mut all = vec![0; 1 << 20];
            self.engine.machine().unwrap().memory().read(0, &mut all).unwrap();
            all
        }
        fn number(&self) -> u32 {
            let mut n = [0; 4];
            self.engine.machine().unwrap().memory().read(COUNT, &mut n).unwrap();
            u32::from_le_bytes(n)
        }
        /// The guest is writing.
        fn goes_on(&self) {
            let before = self.number();
            for _ in 0..500 {
                if self.number() != before {
                    return;
                }
                thread::sleep(Duration::from_millis(10));
            }
            panic!("the guest does nothing after {before}");
        }
    }
    /// The last number that it wrote is in its place, or it is the one before and the next one was on its way.
    fn is_whole(all: &[u8]) {
        let word = |at: usize| u32::from_le_bytes(all[at..at + 4].try_into().unwrap());
        let last = word(COUNT as usize);
        let place = |n: u32| word(FULL as usize + ((n as usize * 4) & 0xffff));
        assert!(place(last) == last || place(last - 1) == last - 1, "{last}: {} {}", place(last), place(last - 1));
    }

    #[test]
    fn it_goes_to_another_computer_while_it_writes() {
        let at = tempfile::tempdir().unwrap();
        for turn in 0..5 {
            let uri = format!("unix:{}", at.path().join(format!("{turn}")).display());
            // The one that receives was told to stay stopped, so both can be compared.
            let Some(mut to) = start_with(5, 2, &[], Some(&uri)) else { return };
            to.is("inmigrate");
            let mut from = start(5, 2, &[]).unwrap();
            from.done("cont", "");
            from.goes_on();
            if turn == 1 {
                from.done("migrate-set-capabilities", "'capabilities': [{'capability': 'events', 'state': true}, {'capability': 'auto-converge', 'state': true}]");
                from.done("migrate-set-parameters", "'max-bandwidth': 4000000, 'downtime-limit': 1");
            }
            from.done("migrate", &format!("'uri': '{uri}'"));
            let told = from.until("completed");
            assert!(told.contains(r#""downtime""#) && told.contains(r#""total-time""#) && told.contains(r#""remaining": 0"#), "{told}");
            to.until("completed");
            from.is("postmigrate");
            to.is("paused");
            let all = from.all();
            is_whole(&all);
            assert!(from.number() > 0 && all == to.all(), "the memory is not the same");
            assert!(from.say("migrate", &format!("'uri': '{uri}'")).contains("paused due to previous migration"));
            // It goes on there, from where it was, and here it does not.
            let last = from.number();
            to.done("cont", "");
            to.goes_on();
            assert!(to.number() > last && from.number() == last);
            // And from there to another place, where it is told and cancelled as in the first one.
            to.done("migrate-set-capabilities", "'capabilities': [{'capability': 'pause-before-switchover', 'state': true}]");
            let next = format!("'uri': 'file:{}'", at.path().join(format!("{turn}-next")).display());
            to.done("migrate", &next);
            assert!(to.until("pre-switchover").contains(r#""ram""#));
            to.done("migrate_cancel", "");
            to.until("cancelled");
            to.goes_on();
            to.done("migrate-set-capabilities", "'capabilities': [{'capability': 'pause-before-switchover', 'state': false}]");
            to.done("migrate", &next);
            let told = to.until("completed");
            assert!(told.contains(r#""downtime""#) && told.contains(r#""dirty-sync-count""#), "{told}");
            is_whole(&to.all());
        }
    }

    /// It is done while the guest waits.
    #[test]
    fn to_look_at_its_memories_again_takes_next_to_nothing() {
        let Some(r) = start(5, 1, &[]) else { return };
        let is = moves::places(&moves::memories(&r.engine).unwrap());
        let began = std::time::Instant::now();
        for _ in 0..1000 {
            assert!(moves::the_same(&r.engine, &is).unwrap());
        }
        let each = began.elapsed() / 1000;
        eprintln!("the {} pieces of the memory are looked at in {each:?}", is.len());
        assert!(each < Duration::from_millis(1), "{each:?}");
    }

    #[test]
    fn a_move_that_does_not_end_well_leaves_it_as_it_was() {
        let at = tempfile::tempdir().unwrap();
        let place = |n: &str| format!("unix:{}", at.path().join(n).display());
        let Some(mut from) = start(5, 1, &[]) else { return };
        from.done("cont", "");
        // Nobody is there.
        let _ = from.say("migrate", &format!("'uri': '{}'", place("none")));
        assert!(from.until("failed").contains("Failed to connect to"));
        from.is("running");
        // One that is not the same machine.
        let mut other = start_with(5, 2, &[], Some(&place("other"))).unwrap();
        from.done("migrate", &format!("'uri': '{}'", place("other")));
        assert!(from.until("failed").contains("error-desc"));
        other.until("failed");
        assert!(!other.engine.wait_for_the_end(), "a program that waits for a machine ends if it does not come");
        from.is("running");
        from.goes_on();
        // Somebody thinks better of it when it is already stopped.
        let mut to = start_with(5, 1, &[], Some(&place("to"))).unwrap();
        from.done("migrate-set-capabilities", "'capabilities': [{'capability': 'pause-before-switchover', 'state': true}]");
        from.done("migrate", &format!("'uri': '{}'", place("to")));
        from.until("pre-switchover");
        from.is("finish-migrate");
        assert!(from.say("cont", "").contains("Migration is not finalized yet") && from.say("system_reset", "").contains("Migration is not finalized yet"));
        assert!(from.say("migrate", &format!("'uri': '{}'", place("to"))).contains("a migration process in progress"));
        from.done("migrate_cancel", "");
        from.until("cancelled");
        from.is("running");
        from.goes_on();
        to.until("failed");
        to.is("inmigrate");
        // And then it does go, when it is told that it may.
        let mut to = start_with(5, 1, &[], Some("defer")).unwrap();
        to.done("migrate-incoming", &format!("'uri': '{}'", place("last")));
        assert!(to.say("migrate-incoming", &format!("'uri': '{}'", place("last"))).contains("already been started"));
        from.done("migrate", &format!("'uri': '{}'", place("last")));
        from.until("pre-switchover");
        assert!(from.say("migrate-continue", "'state': 'device'").contains("not in expected state"));
        from.done("migrate-continue", "'state': 'pre-switchover'");
        from.until("completed");
        to.until("completed");
        assert!(from.all() == to.all());
    }

    /// Where a way breaks: after so many bytes of the one that sends, or when one of the words of the end is on its way.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Breaks {
        After(usize),
        Here,
        LetGo,
        Runs,
        Never,
    }
    /// Goes between two that move a machine, and breaks there. What it was going to pass is lost.
    fn between(ear: UnixListener, to: std::path::PathBuf, breaks: Breaks) {
        let from = ear.accept().unwrap().0;
        let to = UnixStream::connect(to).unwrap();
        let both = [from.try_clone().unwrap(), to.try_clone().unwrap()];
        let cut = move || both.iter().for_each(|s| drop(s.shutdown(std::net::Shutdown::Both)));
        let cut = Arc::new(cut);
        // How many words the one that receives has said.
        let said = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (mut a, mut b, cuts, words) = (from.try_clone().unwrap(), to.try_clone().unwrap(), cut.clone(), said.clone());
        let back = thread::spawn(move || {
            let mut one = [0];
            while b.read(&mut one).is_ok_and(|n| n == 1) {
                let word = words.fetch_add(1, SeqCst);
                if (word, breaks) == (0, Breaks::Here) || (word, breaks) == (1, Breaks::Runs) {
                    break;
                }
                if a.write_all(&one).is_err() {
                    break;
                }
            }
            cuts();
        });
        let (mut from, mut to, mut passed, mut some) = (from, to, 0, vec![0; 1 << 16]);
        while let Ok(n @ 1..) = from.read(&mut some) {
            if breaks == Breaks::LetGo && said.load(SeqCst) == 1 {
                break;
            }
            let most = if let Breaks::After(most) = breaks { (most - passed).min(n) } else { n };
            if to.write_all(&some[..most]).is_err() || most < n {
                break;
            }
            passed += most;
        }
        cut();
        back.join().unwrap();
    }

    #[test]
    fn it_never_runs_in_both_wherever_the_way_breaks() {
        let at = tempfile::tempdir().unwrap();
        // In what it says of itself and in the memory. What the stream does when it is cut in any other place is tried by itself in `moving`.
        let after = [0, 1, 7, 8, 9, 100, 5_000, 40_000, 66_000, 70_000].map(Breaks::After);
        for (n, breaks) in after.into_iter().chain([Breaks::Here, Breaks::LetGo, Breaks::Runs, Breaks::Never]).enumerate() {
            let (first, second) = (at.path().join(format!("{n}a")), at.path().join(format!("{n}b")));
            let Some(mut from) = start(5, 1, &[]) else { return };
            let mut to = start_with(5, 1, &[], Some("defer")).unwrap();
            // So it would run by itself.
            to.done("cont", "");
            to.done("migrate-incoming", &format!("'uri': 'unix:{}'", second.display()));
            from.done("cont", "");
            from.goes_on();
            while from.number() < 0x8000 {
                thread::sleep(Duration::from_millis(1));
            }
            let ear = UnixListener::bind(&first).unwrap();
            let way = thread::spawn(move || between(ear, second, breaks));
            from.done("migrate", &format!("'uri': 'unix:{}'", first.display()));
            let (here, there) = (from.until_over(), to.until_over());
            way.join().unwrap();
            let runs = |r: &mut Ran| r.say("query-status", "").contains(r#""running": true"#);
            let told = format!("{breaks:?}\n{here}\n{there}");
            assert!(!(runs(&mut from) && runs(&mut to)), "it runs in both: {told}");
            let unsure = "cont has it go on here";
            match breaks {
                Breaks::After(_) => {
                    assert!(runs(&mut from) && !runs(&mut to) && here.contains("failed") && there.contains("failed") && !there.contains(unsure), "{told}");
                    from.goes_on();
                }
                Breaks::Here => {
                    assert!(runs(&mut from) && !runs(&mut to) && here.contains("failed") && there.contains(unsure), "{told}");
                    from.goes_on();
                    assert!(to.engine.now().end.is_none(), "it has the machine, and keeps it");
                }
                Breaks::LetGo => {
                    assert!(!runs(&mut from) && !runs(&mut to) && here.contains(unsure) && there.contains(unsure), "{told}");
                    let last = from.number();
                    thread::sleep(Duration::from_millis(50));
                    assert!(from.number() == last && to.number() == last && from.all() == to.all(), "{told}");
                    // Somebody decides, and either of them can.
                    let one = if n % 2 == 0 { &mut from } else { &mut to };
                    one.done("cont", "");
                    one.goes_on();
                }
                Breaks::Runs => {
                    assert!(!runs(&mut from) && runs(&mut to) && here.contains(unsure) && there.contains("completed"), "{told}");
                    to.goes_on();
                }
                Breaks::Never => {
                    assert!(!runs(&mut from) && runs(&mut to) && here.contains("completed") && there.contains("completed"), "{told}");
                    to.goes_on();
                }
            }
        }
    }

    #[test]
    fn it_goes_to_a_file_and_comes_back() {
        let at = tempfile::tempdir().unwrap();
        let uri = format!("file:{}", at.path().join("machine").display());
        let Some(mut from) = start(5, 1, &[]) else { return };
        from.done("cont", "");
        from.goes_on();
        from.done("stop", "");
        from.done("migrate", &format!("'uri': '{uri}'"));
        from.until("completed");
        let mut to = start_with(5, 1, &[], Some(&uri)).unwrap();
        to.until("completed");
        to.is("paused");
        assert!(from.all() == to.all());
        to.done("cont", "");
        to.goes_on();
        // A file that was cut.
        let path = at.path().join("machine");
        let len = std::fs::metadata(&path).unwrap().len();
        std::fs::File::options().write(true).open(&path).unwrap().set_len(len / 2).unwrap();
        let mut to = start_with(5, 1, &[], Some(&uri)).unwrap();
        assert!(to.until("failed").contains("load of migration failed"));
        // It never runs, whatever it is told.
        to.done("cont", "");
        to.is("inmigrate");
    }

    #[test]
    fn a_drive_that_is_written_goes_by_a_file_and_not_by_a_way_that_answers() {
        let at = tempfile::tempdir().unwrap();
        let path = |n: &str| at.path().join(n).display().to_string();
        let drive = |r: &Ran, id: &str, more: &str| {
            std::fs::write(path(id), [0; 4096]).unwrap();
            r.engine.drives.open(&crate::line::Values::of(&format!("if=none,id={id},format=raw,file={}{more}", path(id)), None)).unwrap();
        };
        let socket = |n: &str| format!("'uri': 'unix:{}'", path(n));
        let Some(mut from) = start(5, 1, &[]) else { return };
        let mut to = start_with(5, 1, &[], Some("defer")).unwrap();
        for order in ["cont", "stop"] {
            from.done(order, "");
        }
        // One that is only read may be open in both.
        drive(&from, "read", ",readonly=on");
        drive(&to, "read", ",readonly=on");
        to.done("migrate-incoming", &socket("a"));
        from.done("migrate", &socket("a"));
        from.until("completed");
        to.until("completed");
        assert!(from.all() == to.all());
        // One that is written, at both ends and by an open socket too. The machine goes on.
        let mut from = start(5, 1, &[]).unwrap();
        from.done("cont", "");
        drive(&from, "disk", "");
        let (a, _b) = UnixStream::pair().unwrap();
        for uri in [socket("b"), "'uri': 'tcp:127.0.0.1:1'".into(), format!("'uri': 'fd:{}'", std::os::fd::AsRawFd::as_raw_fd(&a))] {
            let l = from.say("migrate", &uri);
            assert!(l.contains("the drive disk can be written in"), "{l}");
        }
        from.is("running");
        from.goes_on();
        let mut to = start_with(5, 1, &[], Some("defer")).unwrap();
        drive(&to, "other", "");
        let l = to.say("migrate-incoming", &socket("c"));
        assert!(l.contains("the drive other can be written in"), "{l}");
        // By a file it goes, and the same one that refused takes it.
        from.done("stop", "");
        let file = format!("'uri': 'file:{}'", path("machine"));
        from.done("migrate", &file);
        from.until("completed");
        to.done("migrate-incoming", &file);
        to.until("completed");
        assert!(from.all() == to.all());
        // One that nothing locks has to be opened when the machine is already in its file. This is no file of a disk.
        let null = || crate::line::Values::of("if=none,id=free,file=null-co://,format=raw", None);
        let mut to = start_with(5, 1, &[], Some("defer")).unwrap();
        to.engine.drives.open(&null()).unwrap();
        let l = to.say("migrate-incoming", &file);
        assert!(l.contains("the drive free can be written in and nothing keeps others out of it"), "{l}");
    }
}
