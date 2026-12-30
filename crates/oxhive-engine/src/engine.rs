// Spec: docs/engine-specs/qmp.md
//! The program as those who give orders see it.
use crate::boards::{Board, Wanted};
use oxhive_engine_base::{Machine, Reset, Slot};
use oxhive_engine_talk::json::Json;
use oxhive_engine_talk::qmp::{self, Event, Events, Fault, Kind, Member, Order, may, must};
use oxhive_engine_talk::qtest::Around;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};

pub struct Engine {
    pub board: &'static Board,
    pub wanted: Wanted,
    pub name: Option<String>,
    pub events: Events,
    machine: OnceLock<Arc<Machine>>,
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
    actions: Vec<(String, String)>,
}

fn nothing() -> Result<Json, Fault> {
    Ok(Json::Object(Vec::new()))
}

impl Engine {
    pub fn new(board: &'static Board, wanted: Wanted, name: Option<String>, stopped: bool) -> Engine {
        let now = Now { status: "prelaunch", end: None, end_said: false, actions: Vec::new() };
        Engine { board, wanted, name, events: Events::default(), machine: OnceLock::new(), now: Mutex::new(now), bell: Condvar::new(), stopped }
    }
    fn now(&self) -> MutexGuard<'_, Now> {
        self.now.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn machine(&self) -> Option<&Arc<Machine>> {
        self.machine.get()
    }

    /// Makes the machine, turns it on, and starts it unless it was asked to wait.
    pub fn make(&self) -> Result<(), String> {
        let machine = (self.board.make)(&self.wanted, None).map_err(|e| e.to_string())?;
        machine.reset_all(Reset::On);
        self.machine.set(machine).map_err(|_| "it is already made")?;
        // Whoever looked before and does not sleep yet has this lock.
        drop(self.now());
        self.bell.notify_all();
        if !self.stopped {
            self.go(true);
        }
        Ok(())
    }
    /// Waits until it is made. `None` if the program ends first.
    pub fn made(&self) -> Option<&Arc<Machine>> {
        let mut now = self.now();
        while self.machine.get().is_none() && now.end.is_none() {
            now = self.bell.wait(now).unwrap_or_else(|e| e.into_inner());
        }
        self.machine.get()
    }

    fn go(&self, on: bool) {
        let Some(machine) = self.machine() else { return };
        {
            let mut now = self.now();
            let status = if on { "running" } else { "paused" };
            if now.status == status || (!on && now.status != "running") {
                return;
            }
            now.status = status;
            if on { machine.clock.start() } else { machine.clock.stop() }
        }
        self.events.tell(if on { "RESUME" } else { "STOP" }, None);
    }

    pub fn end(&self, guest: bool, why: &'static str, said: bool) {
        let mut now = self.now();
        now.end.get_or_insert((guest, why));
        now.end_said |= said;
        self.bell.notify_all();
    }
    /// Until somebody asks for the end, and has been answered.
    pub fn wait_for_the_end(&self) {
        let mut now = self.now();
        while now.end.is_none() || !now.end_said {
            now = self.bell.wait(now).unwrap_or_else(|e| e.into_inner());
        }
        let (guest, why) = now.end.unwrap_or((false, "none"));
        drop(now);
        if let Some(m) = self.machine() {
            m.end();
        }
        self.events.tell("SHUTDOWN", Some(Json::object([("guest", guest.into()), ("reason", why.into())])));
    }
}

const STATUS: Kind = Kind::Word(&[
    "debug", "inmigrate", "internal-error", "io-error", "paused", "postmigrate", "prelaunch", "finish-migrate", "restore-vm", "running", "save-vm", "shutdown", "suspended", "watchdog", "guest-panicked", "colo",
]);
const TRIPLE: Kind = Kind::Object(&[must("major", Kind::Int), must("minor", Kind::Int), must("micro", Kind::Int)]);
const ACTIONS: &[Member] = &[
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
static ORDERS: &[Order<Engine>] = &[
    Order::new("query-version", &[], Kind::Object(&[must("qemu", TRIPLE), must("package", Kind::Text)]), |_, _| Ok(version())).early(),
    Order::new("query-name", &[], Kind::Object(&[may("name", Kind::Text)]), |e: &Engine, _| Ok(Json::Object(e.name.iter().map(|n| ("name".to_string(), n.as_str().into())).collect()))),
    Order::new("query-status", &[], Kind::Object(&[must("running", Kind::Yes), must("status", STATUS)]), |e: &Engine, _| {
        let status = e.now().status;
        Ok(Json::object([("running", (status == "running").into()), ("status", status.into())]))
    })
    .early(),
    Order::new("query-cpus-fast", &[], Kind::List(&Kind::Any), |_, _| Ok(Json::List(Vec::new()))),
    Order::new("stop", &[], Kind::NOTHING, |e: &Engine, _| {
        e.go(false);
        nothing()
    }),
    Order::new("cont", &[], Kind::NOTHING, |e: &Engine, _| {
        e.go(true);
        nothing()
    }),
    Order::new("system_reset", &[], Kind::NOTHING, |e: &Engine, _| {
        if let Some(m) = e.machine() {
            m.reset_all(Reset::Machine);
        }
        e.events.tell("RESET", Some(Json::object([("guest", false.into()), ("reason", "host-qmp-system-reset".into())])));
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

const CAUSE: &[Member] = &[must("guest", Kind::Yes), must("reason", Kind::Text)];
static EVENTS: &[Event] = &[Event { name: "RESUME", has: &[] }, Event { name: "STOP", has: &[] }, Event { name: "RESET", has: CAUSE }, Event { name: "SHUTDOWN", has: CAUSE }];

impl qmp::Engine for Engine {
    fn orders(&self) -> &'static [Order<Engine>] {
        ORDERS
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
