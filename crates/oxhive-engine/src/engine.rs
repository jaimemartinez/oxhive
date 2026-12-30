// Spec: docs/engine-specs/qmp.md
//! The program as those who give orders see it.
use crate::boards::{Board, Made, Wanted};
use crate::chars::{self, Char, Chars};
use crate::drives::Drives;
use crate::line::Values;
use crate::processors::{Heard, Kvm, Processors, Trouble, What};
use crate::tree;
use oxhive_engine_base::{Kind as Device, Machine, Options, Refused, Reset, Slot, Tell};
use oxhive_engine_boards::Pc;
use oxhive_engine_talk::json::Json;
use oxhive_engine_talk::objects::Tree;
use oxhive_engine_talk::qmp::{self, Event, Events, Fault, Kind, Member, Order, may, must};
use oxhive_engine_talk::qtest::Around;
use std::sync::atomic::Ordering::SeqCst;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

pub struct Engine {
    pub board: &'static Board,
    pub wanted: Wanted,
    pub name: Option<String>,
    pub events: Events,
    pub tree: Tree,
    pub chars: Chars,
    pub drives: Drives,
    /// The cables of the serial ports, by their number.
    pub serials: Vec<Option<Arc<Char>>>,
    /// What `-device` asks for.
    pub devices: Vec<Asked>,
    /// How the processors are made. `None` if a test takes their place.
    kvm: Option<Kvm>,
    machine: OnceLock<Arc<Machine>>,
    pc: OnceLock<Mutex<Pc>>,
    /// Of a board that has them.
    processors: OnceLock<Processors>,
    /// What the guest asks for goes in by the first, and comes out by the second.
    heard: Heard,
    said: Mutex<Option<Receiver<(u64, What)>>>,
    now: Mutex<Now>,
    bell: Condvar,
    /// It waits for `cont`.
    stopped: bool,
}

struct Now {
    status: &'static str,
    /// Why it ends, once somebody asked for it: whether it was the guest, and the word of `ShutdownCause`.
    end: Option<(bool, &'static str)>,
    /// And whoever asked has its answer.
    end_said: bool,
    /// The program ends with a fault.
    failed: bool,
    actions: Vec<(String, String)>,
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
    pub options: Options,
}

impl Asked {
    /// `driver`, `id` and `drive` are of here; the others, of the device.
    pub fn read(v: &Values) -> Result<Asked, String> {
        let driver = v.get("driver").ok_or("Parameter 'driver' is missing")?;
        let all = [oxhive_engine_virtio::KINDS, oxhive_engine_pci::KINDS];
        let kind = all.iter().copied().flatten().find(|k| k.name == driver).ok_or_else(|| format!("'{driver}' is not a valid device model name"))?;
        let rest = v.0.iter().filter(|(k, _)| !matches!(k.as_str(), "driver" | "id" | "drive")).cloned().collect();
        Ok(Asked { kind, id: v.get("id").map(String::from), drive: v.get("drive").map(String::from), options: Options(rest) })
    }
}

fn nothing() -> Result<Json, Fault> {
    Ok(Json::Object(Vec::new()))
}

impl Engine {
    pub fn new(board: &'static Board, wanted: Wanted, name: Option<String>, stopped: bool, kvm: Option<Kvm>, actions: Vec<(String, String)>) -> Engine {
        let now = Now { status: "prelaunch", end: None, end_said: false, failed: false, actions };
        let (to, said) = channel();
        Engine { board, wanted, name, events: Events::default(), tree: Tree::default(), chars: Chars::default(), drives: Drives::default(), serials: Vec::new(), devices: Vec::new(), kvm, machine: OnceLock::new(), pc: OnceLock::new(), processors: OnceLock::new(), heard: Heard::new(to), said: Mutex::new(Some(said)), now: Mutex::new(now), bell: Condvar::new(), stopped }
    }
    fn now(&self) -> MutexGuard<'_, Now> {
        self.now.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn machine(&self) -> Option<&Arc<Machine>> {
        self.machine.get()
    }

    /// Makes the machine, turns it on, and starts it unless it was asked to wait.
    pub fn make(&self) -> Result<(), String> {
        let text = |e: Refused| e.to_string();
        let (Made { machine, mut pc }, processors) = match &self.kvm {
            None => ((self.board.make)(&self.wanted, None).map_err(text)?, None),
            Some(kvm) => Processors::make(self.board, &self.wanted, kvm, &self.heard).map_err(text)?,
        };
        self.fill(&machine, pc.as_mut())?;
        let heard = self.heard.clone();
        machine.listen(Box::new(move |_, tell| match tell {
            Tell::Restart => heard.say(What::Restart),
            Tell::PowerOff => heard.say(What::PowerOff),
            _ => {}
        }));
        machine.reset_all(Reset::On);
        if let Some(p) = processors {
            let _ = self.processors.set(p);
        }
        if let Some(pc) = pc {
            let _ = self.pc.set(Mutex::new(pc));
        }
        self.begin().map_err(text)?;
        self.machine.set(machine).map_err(|_| "it is already made")?;
        self.tree.become_("/machine", Arc::new(tree::Machine(format!("{}-machine", self.board.name)))).map_err(|e| e.text)?;
        // Whoever looked before and does not sleep yet has this lock.
        drop(self.now());
        self.bell.notify_all();
        if !self.stopped {
            self.go(true)?;
        }
        Ok(())
    }
    /// The devices that were asked for, and the other end of each cable.
    fn fill(&self, machine: &Arc<Machine>, mut pc: Option<&mut Pc>) -> Result<(), String> {
        for (n, c) in self.serials.iter().enumerate().filter_map(|(n, c)| Some((n, c.as_ref()?))) {
            let slot = pc.as_ref().and_then(|pc| pc.serials.get(n)).ok_or_else(|| format!("this machine has no serial port {n}"))?;
            machine.set_outside(slot, |back| c.clone().outside(back));
        }
        for (n, d) in self.devices.iter().enumerate() {
            let name = d.id.clone().unwrap_or_else(|| format!("device[{n}]"));
            let bad = |e: String| format!("-device {}: {e}", d.kind.name);
            let pc = pc.as_mut().ok_or_else(|| bad(format!("No '{}' bus found for device '{}'", "PCI", d.kind.name)))?;
            if let Some(drive) = &d.drive {
                self.drives.is_free(drive).map_err(bad)?;
            }
            let slot = pc.add(&name, d.kind, d.options.clone()).map_err(|e| bad(e.to_string()))?;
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
    /// After each reset, with everything stopped: a kernel without firmware is put in the memory again, as nobody else would.
    fn begin(&self) -> Result<(), Refused> {
        let Some(linux) = &self.wanted.linux else { return Ok(()) };
        let (Some(pc), Some(p)) = (self.pc.get(), self.processors.get()) else {
            return Err(Refused::new("a kernel without firmware needs a PC and its processors"));
        };
        let start = linux.load(&pc.lock().unwrap_or_else(|e| e.into_inner()), self.wanted.cpus, p.taken())?;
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
    fn turn(&self, on: bool) -> Result<(), String> {
        let Some(machine) = self.machine() else { return Ok(()) };
        if on {
            self.drives.go();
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
        }
        Ok(())
    }
    fn go(&self, on: bool) -> Result<(), String> {
        // It is held until the event is told: what the guest does next is told after it.
        let mut now = self.now();
        match (now.status, on) {
            ("running", true) => return Ok(()),
            ("running", false) | ("prelaunch" | "paused", true) => {}
            ("io-error", true) => self.drives.again(),
            (_, false) => return Ok(()),
            (_, true) => return Err("Resetting the Virtual Machine is required".into()),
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
    fn restart(&self, mut now: MutexGuard<'_, Now>, guest: bool, why: &'static str) -> Result<(), String> {
        let Some(machine) = self.machine() else { return Ok(()) };
        let was = now.status;
        if was == "running" {
            self.turn(false)?;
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
        self.events.tell("RESET", Some(Json::object([("guest", guest.into()), ("reason", why.into())])));
        Ok(())
    }
    /// Does what the guest asks for, and what happens to its processors, until the program ends.
    pub fn hear(&self) {
        let Some(said) = self.said.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
        for (at, what) in said {
            let mut now = self.now();
            if at != self.heard.at.load(SeqCst) && !matches!(what, What::NoMemory(_)) {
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
                        ("device", t.drive.as_str().into()),
                        ("operation", if t.writing { "write" } else { "read" }.into()),
                        ("action", "stop".into()),
                        ("nospace", t.full.into()),
                        ("reason", t.text.as_str().into()),
                    ];
                    self.events.tell("BLOCK_IO_ERROR", Some(Json::object(data)));
                }
                What::PowerOff => self.over(now, "guest-shutdown"),
                What::Crashed => {
                    let action = now.action("panic", "shutdown");
                    let told = match action.as_str() {
                        "none" => "run",
                        "pause" => "pause",
                        _ => "poweroff",
                    };
                    let has = Some(Json::object([("action", told.into())]));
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
        self.events.tell("SHUTDOWN", Some(Json::object([("guest", true.into()), ("reason", why.into())])));
        self.events.tell("STOP", None);
    }
    /// It cannot go on. It is not tried again: whoever has the machine decides.
    fn broken(&self, mut now: MutexGuard<'_, Now>, why: &str) {
        eprintln!("{why}");
        self.halt(&mut now, "internal-error");
        self.events.tell("STOP", None);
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
        self.drives.close();
        if let Some(m) = self.machine() {
            m.end();
        }
        self.events.tell("SHUTDOWN", Some(Json::object([("guest", guest.into()), ("reason", why.into())])));
        well
    }
}

const STATUS: Kind = Kind::Word(&[
    "debug", "inmigrate", "internal-error", "io-error", "paused", "postmigrate", "prelaunch", "finish-migrate", "restore-vm", "running", "save-vm", "shutdown", "suspended", "watchdog", "guest-panicked", "colo",
]);
const TRIPLE: Kind = Kind::Object(&[must("major", Kind::Int), must("minor", Kind::Int), must("micro", Kind::Int)]);
pub const ACTIONS: &[Member] = &[
    may("reboot", Kind::Word(&["reset", "shutdown"])),
    may("shutdown", Kind::Word(&["poweroff", "pause"])),
    may("panic", Kind::Word(&["pause", "shutdown", "exit-failure", "none"])),
    may("watchdog", Kind::Word(&["reset", "shutdown", "poweroff", "pause", "debug", "none", "inject-nmi"])),
];

/// The version of QEMU whose orders and tests are answered.
fn version() -> Json {
    let of = Json::object([("major", 10u64.into()), ("minor", 0u64.into()), ("micro", 16u64.into())]);
    Json::object([("qemu", of), ("package", concat!("Oxhive ", env!("CARGO_PKG_VERSION")).into())])
}

/// Only what is done. An order that is not here is not in the schema either.
const ORDERS: &[Order<Engine>] = &[
    Order::new("query-version", &[], Kind::Object(&[must("qemu", TRIPLE), must("package", Kind::Text)]), |_, _| Ok(version())).early(),
    Order::new("query-name", &[], Kind::Object(&[may("name", Kind::Text)]), |e: &Engine, _| Ok(Json::Object(e.name.iter().map(|n| ("name".to_string(), n.as_str().into())).collect()))),
    Order::new("query-status", &[], Kind::Object(&[must("running", Kind::Yes), must("status", STATUS)]), |e: &Engine, _| {
        let status = e.now().status;
        Ok(Json::object([("running", (status == "running").into()), ("status", status.into())]))
    })
    .early(),
    Order::new("query-cpus-fast", &[], Kind::List(&Kind::Object(CPU)), |e: &Engine, _| {
        let all = e.processors.get().map(Processors::list).unwrap_or_default();
        Ok(Json::List(all.into_iter().enumerate().map(|(n, thread)| {
            let n = n as u64;
            let place = Json::object([("socket-id", 0u64.into()), ("core-id", n.into()), ("thread-id", 0u64.into())]);
            Json::object([
                ("cpu-index", n.into()),
                ("qom-path", format!("/machine/unattached/device[{n}]").into()),
                ("thread-id", u64::from(thread).into()),
                ("props", place),
                ("target", std::env::consts::ARCH.into()),
            ])
        }).collect()))
    }),
    Order::new("stop", &[], Kind::NOTHING, |e: &Engine, _| {
        e.go(false)?;
        nothing()
    }),
    Order::new("cont", &[], Kind::NOTHING, |e: &Engine, _| {
        e.go(true)?;
        nothing()
    }),
    Order::new("system_reset", &[], Kind::NOTHING, |e: &Engine, _| {
        e.restart(e.now(), false, "host-qmp-system-reset")?;
        nothing()
    }),
    Order::new("set-action", ACTIONS, Kind::NOTHING, |e: &Engine, a| {
        if let Json::Object(given) = a {
            e.now().actions.extend(given.iter().filter_map(|(k, v)| Some((k.clone(), v.text()?.to_string()))));
        }
        nothing()
    })
    .early(),
    Order::new("x-exit-preconfig", &[], Kind::NOTHING, |e: &Engine, _| {
        if e.machine().is_some() {
            return Err("The command is permitted only before machine initialization".into());
        }
        e.make()?;
        nothing()
    })
    .early(),
    Order::new("quit", &[], Kind::NOTHING, |e: &Engine, _| {
        e.end(false, "host-qmp-quit", false);
        nothing()
    })
    .early(),
];

static ALL: &[&[Order<Engine>]] = &[ORDERS, tree::ORDERS, chars::ORDERS];

const PLACE: &[Member] = &[may("socket-id", Kind::Int), may("core-id", Kind::Int), may("thread-id", Kind::Int)];
const CPU: &[Member] = &[must("cpu-index", Kind::Int), must("qom-path", Kind::Text), must("thread-id", Kind::Int), may("props", Kind::Object(PLACE)), must("target", Kind::Text)];
const CAUSE: &[Member] = &[must("guest", Kind::Yes), must("reason", Kind::Text)];
static EVENTS: &[Event] = &[Event { name: "RESUME", has: &[] }, Event { name: "STOP", has: &[] }, Event { name: "RESET", has: CAUSE }, Event { name: "SHUTDOWN", has: CAUSE }, Event { name: "GUEST_PANICKED", has: PANIC }, Event { name: "BLOCK_IO_ERROR", has: DRIVE }];
const DRIVE: &[Member] = &[
    must("device", Kind::Text),
    may("node-name", Kind::Text),
    must("operation", Kind::Word(&["read", "write"])),
    must("action", Kind::Word(&["ignore", "report", "stop"])),
    may("nospace", Kind::Yes),
    must("reason", Kind::Text),
];
const PANIC: &[Member] = &[must("action", Kind::Word(&["pause", "poweroff", "run"]))];

impl qmp::Engine for Engine {
    fn orders(&self) -> &'static [&'static [Order<Engine>]] {
        ALL
    }
    fn events(&self) -> &'static [Event] {
        EVENTS
    }
    fn is_made(&self) -> bool {
        self.machine().is_some()
    }
    fn version(&self) -> Json {
        version()
    }
    fn answered(&self) {
        let mut now = self.now();
        if now.end.is_some() && !now.end_said {
            now.end_said = true;
            self.bell.notify_all();
        }
    }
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
    use oxhive_engine_base::*;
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
    fn small(w: &Wanted, kernel: Kernel<'_>) -> std::result::Result<Made, Refused> {
        let part = |start, len| Part { start, len, file: None, read_only: false };
        let memory = Memory::new(vec![part(0, 1 << 20), part(TOP, 4096)])?;
        let code = match w.memory {
            Some(1) => [&COUNTS[..], &FAULTS].concat(),
            Some(2) => [&COUNTS[..], &tells(2)].concat(),
            Some(3) => tells(1),
            _ => vec![0xf4, 0xeb, 0xfd],
        };
        memory.write(TOP + 0xf00, &code).map_err(|_| Refused::new("the code"))?;
        // To 0xff00 of the same segment.
        memory.write(TOP + 0xff0, &[0xe9, 0x0d, 0xff]).map_err(|_| Refused::new("the way to the code"))?;
        let machine = Machine::new(Setup { memory, held: w.held, nobody_in_ports: 0xff, nobody: 0 });
        let slot = machine.add("door", Made::of::<Way>(())?)?;
        machine.place(&slot, 0, Some((Space::PORTS, 0x600)));
        if let Some(k) = kernel {
            k(&machine)?;
        }
        Ok(machine.into())
    }
    static SMALL: Board = Board { name: "small", order: oxhive_engine_base::Order::Little, make: small };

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
                eprintln!("left out: {e}");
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
        assert!(r.ask("query-status").contains(r#""running": false, "status": "shutdown""#));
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
        assert!(r.ask("query-status").contains(r#""running": false, "status": "internal-error""#));
        assert!(r.ask("cont").contains("GenericError"));
    }

    #[test]
    fn its_processors_and_stopping() {
        let Some(mut r) = start(0, 3, &[]) else { return };
        let l = r.ask("query-cpus-fast");
        assert_eq!(l.matches("cpu-index").count(), 3, "{l}");
        assert!(l.contains(r#""qom-path": "/machine/unattached/device[2]""#) && !l.contains(r#""thread-id": 0, "props""#), "{l}");
        for _ in 0..50 {
            go(&mut r, &[]);
            assert!(r.ask("stop").contains("STOP"));
            r.line();
        }
        assert!(r.ask("query-status").contains("paused"));
    }
}
