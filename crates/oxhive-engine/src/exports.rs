// Own
// Spec: docs/engine-specs/EXPORTS.md
// Spec: docs/engine-specs/NBD.md
//! Disks that others use while the machine has them: the server of NBD, and what it gives.
use crate::bitmaps;
use crate::chars::{self, Also, Listener};
use crate::drives::Drives;
use crate::engine::Engine;
use crate::told::tell;
use oxhive_blocks::nbd::Dirty;
use oxhive_blocks::nbd::export::{Export, Setup};
use oxhive_blocks::nbd::server::{self, Limits, Server};
use oxhive_blocks::options::is_identifier;
use oxhive_engine_talk::json::{Json, Object, nothing, object, text, whole, yes};
use oxhive_engine_talk::qmp::{Events, Fault, Order, orders};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

/// The kinds that are made here.
pub const KINDS: &[&str] = &["nbd"];

struct One {
    id: String,
    /// How a client calls it.
    name: String,
    node: String,
    /// The drive that it is of, and whether it writes there.
    drive: String,
    write: bool,
    /// None: it is going away.
    here: Option<Arc<Export>>,
}
struct Serving {
    server: Arc<Server>,
    thread: std::thread::JoinHandle<()>,
    _path: Option<Also>,
}
#[derive(Default)]
struct State {
    all: Vec<One>,
    serving: Option<Serving>,
    stopping: bool,
}
struct Shared {
    events: Arc<Events>,
    drives: Arc<Drives>,
    state: Mutex<State>,
    /// One has gone.
    gone: Condvar,
}
impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn tell(&self, id: &str) {
        self.events.tell("BLOCK_EXPORT_DELETED", Some(object([("id", id.into())])));
    }
}
#[derive(Clone)]
pub struct Exports(Arc<Shared>);

impl Exports {
    pub fn new(events: Arc<Events>, drives: Arc<Drives>) -> Exports {
        Exports(Arc::new(Shared { events, drives, state: Mutex::default(), gone: Condvar::new() }))
    }

    fn start(&self, a: &Object) -> Result<(), Fault> {
        let mut s = self.0.lock();
        if s.serving.is_some() || s.stopping {
            return Err("NBD server already running".into());
        }
        if a.has("tls-creds") || a.has("tls-authz") {
            return Err("TLS is not there yet".into());
        }
        let usual = Limits::default();
        let greeting = whole::<u64>(a, "handshake-max-seconds").map_or(usual.greeting, |s| (s > 0).then(|| Duration::from_secs(s)));
        let clients = whole(a, "max-connections").unwrap_or(usual.clients);
        let (listener, path) = chars::listen(a.get("addr").and_then(Json::object).ok_or("Parameter 'addr' is missing")?)?;
        let listener = match listener {
            Listener::Unix(l) => server::Listener::Unix(l),
            Listener::Tcp(l) => server::Listener::Tcp(l),
        };
        let server = Server::new(Limits { clients, greeting, ..usual }, None, |what| tell!("the NBD server: {what}")).map_err(|e| e.to_string())?;
        let runs = server.clone();
        let thread = std::thread::Builder::new().name("nbd".into()).spawn(move || {
            if let Err(e) = runs.run(&[listener], None, false) {
                tell!("the NBD server lets nobody else in: {e}");
            }
        });
        s.serving = Some(Serving { server, thread: thread.map_err(|e| chars::plain(&e))?, _path: path });
        Ok(())
    }

    fn stop(&self) -> Result<(), Fault> {
        let gone = self.end()?;
        self.told_late(&gone);
        Ok(())
    }
    /// Said once the program has said that it ends.
    pub fn told_late(&self, gone: &[String]) {
        gone.iter().for_each(|id| self.0.tell(id));
    }
    /// Nobody uses any of them when this returns: those that have gone now, which nobody has been told.
    pub fn end(&self) -> Result<Vec<String>, Fault> {
        let serving = {
            let mut s = self.0.lock();
            let serving = s.serving.take().ok_or("NBD server not running")?;
            s.stopping = true;
            serving
        };
        serving.server.stop();
        let _ = serving.thread.join();
        let mut s = self.0.lock();
        // Those that somebody else takes away end by themselves.
        let (here, going): (Vec<_>, _) = std::mem::take(&mut s.all).into_iter().partition(|o| o.here.is_some());
        s.all = going;
        here.iter().for_each(|o| self.0.drives.unshare(&o.drive, o.write));
        while !s.all.is_empty() {
            s = self.0.gone.wait(s).unwrap_or_else(|e| e.into_inner());
        }
        s.stopping = false;
        Ok(here.into_iter().map(|o| o.id).collect())
    }

    /// `node`: as whoever asks for it calls it. `drive`: ours.
    fn add(&self, id: &str, drive: &str, node: &str, how: &Object, bitmaps: Marks) -> Result<(), Fault> {
        if !is_identifier(id) {
            return Err("Invalid block export id".into());
        }
        let mut s = self.0.lock();
        if s.all.iter().any(|o| o.id == id) {
            return Err(format!("Block export id '{id}' is already in use").into());
        }
        let Some(serving) = &s.serving else { return Err("NBD server not running".into()) };
        let write = yes(how, "writable") == Some(true);
        let name = how.get("name").and_then(Json::text).unwrap_or(node);
        let disk = self.0.drives.share(drive, write)?;
        let setup = Setup {
            writable: write,
            description: text(how, "description").into(),
            through: yes(how, "writethrough") == Some(true),
            depth: yes(how, "allocation-depth") == Some(true),
            bitmaps,
            ..Setup::new(name, disk)
        };
        let here = match Export::new(setup).and_then(|x| serving.server.add(x)) {
            Ok(x) => x,
            Err(why) => {
                self.0.drives.unshare(drive, write);
                return Err(why.to_string().into());
            }
        };
        s.all.push(One { id: id.into(), name: name.into(), node: node.into(), drive: drive.into(), write, here: Some(here) });
        Ok(())
    }

    /// `hard`: whoever uses it is cut. It answers before it has gone.
    fn remove(&self, id: &str, hard: bool) -> Result<(), Fault> {
        let mut s = self.0.lock();
        let server = s.serving.as_ref().map(|r| r.server.clone());
        let one = s.all.iter_mut().find(|o| o.id == id).ok_or_else(|| format!("Export '{id}' is not found"))?;
        let Some(here) = &one.here else { return Err(format!("Export '{id}' is already shutting down").into()) };
        // The server has it, and this list; the rest are those who use it.
        if !hard && Arc::strong_count(here) > 2 {
            return Err(format!("export '{id}' still in use").into());
        }
        let (me, id, name) = (self.0.clone(), id.to_string(), one.name.clone());
        let go = move || {
            if let Some(server) = server {
                server.remove(&name);
            }
            let mut s = me.lock();
            if let Some(at) = s.all.iter().position(|o| o.id == id) {
                let o = s.all.remove(at);
                me.drives.unshare(&o.drive, o.write);
                me.tell(&o.id);
            }
            me.gone.notify_all();
        };
        std::thread::Builder::new().name("nbd-end".into()).spawn(go).map_err(|e| chars::plain(&e))?;
        // The thread waits for this lock before it looks for it.
        one.here = None;
        Ok(())
    }

    fn told(&self) -> Json {
        let one = |o: &One| object([("id", o.id.as_str().into()), ("type", "nbd".into()), ("node-name", o.node.as_str().into()), ("shutting-down", o.here.is_none().into())]);
        Json::List(self.0.lock().all.iter().map(one).collect())
    }
}

/// The bitmaps that go with an export, by their names. Each one is held while the export is there.
type Marks = Vec<(String, Arc<dyn Dirty>)>;
fn shown(e: &Engine, drive: &str, all: &[Json]) -> Result<Marks, Fault> {
    let node = e.drives.node(drive).ok_or("the disk is gone")?;
    let mut out = Marks::new();
    for one in all {
        let b = bitmaps::listed(e, &node, one)?;
        if b.track.now().len() != node.len() {
            return Err(format!("the bitmap '{}' is of a disk with another size", b.name).into());
        }
        if out.iter().any(|(name, _)| *name == b.name) {
            return Err(format!("there are two bitmaps '{}'", b.name).into());
        }
        out.push((b.name.clone(), Arc::new(b.lend())));
    }
    Ok(out)
}

fn no_node(device: &str, node: &str) -> Fault {
    format!("Cannot find device='{device}' nor node-name='{node}'").into()
}

pub const ORDERS: &[Order<Engine>] = &[
    Order::lacking(orders::NBD_SERVER_START, "TLS", |e, a| {
        e.exports.start(a)?;
        Ok(nothing())
    }),
    Order::new(orders::NBD_SERVER_STOP, |e, _| {
        e.exports.stop()?;
        Ok(nothing())
    }),
    // The old way: it is called as its name, also here.
    Order::new(orders::NBD_SERVER_ADD, |e, a| {
        let device = text(a, "device");
        let name = a.get("name").and_then(Json::text).unwrap_or(device);
        let drive = e.drives.find(device).ok_or_else(|| no_node(device, device))?;
        let marks = a.get("bitmap").map(|b| shown(e, &drive, std::slice::from_ref(b))).transpose()?.unwrap_or_default();
        e.exports.add(name, &drive, device, a, marks)?;
        Ok(nothing())
    }),
    Order::new(orders::NBD_SERVER_REMOVE, |e, a| {
        e.exports.remove(text(a, "name"), text(a, "mode") == "hard")?;
        Ok(nothing())
    }),
    Order::lacking(orders::BLOCK_EXPORT_ADD, "another thread", |e, a| {
        let (id, node, kind) = (text(a, "id"), text(a, "node-name"), text(a, "type"));
        if !KINDS.contains(&kind) {
            return Err(format!("the export '{kind}' is not there yet").into());
        }
        // Nothing is left out in silence.
        if let Some(what) = ["iothread"].into_iter().find(|k| a.has(k)) {
            return Err(format!("'{what}' is not there yet").into());
        }
        let drive = e.drives.with_node(node).ok_or_else(|| no_node("", node))?;
        let marks = shown(e, &drive, a.get("bitmaps").and_then(Json::list).map_or(&[], |l| &l[..]))?;
        e.exports.add(id, &drive, node, a, marks)?;
        Ok(nothing())
    }),
    Order::new(orders::BLOCK_EXPORT_DEL, |e, a| {
        e.exports.remove(text(a, "id"), text(a, "mode") == "hard")?;
        Ok(nothing())
    }),
    Order::new(orders::QUERY_BLOCK_EXPORTS, |e, _| Ok(e.exports.told())),
];
