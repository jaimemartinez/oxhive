// Spec: docs/engine-specs/JOBS.md
//! Long works with the disks of a machine while it goes on: which disks each one takes, what stands before them meanwhile, and what each has when it ends.
//!
//! The bytes are moved by `oxhive_blocks::jobs`, and the states are those of its `job`. Here is what those leave to others: who has which disk.
use crate::told::tell;
use crate::drives::{Drives, LATE, QUIET, chain, not_there, same};
use crate::engine::Engine;
use crate::news;
use crate::bitmaps;
use oxhive_blocks::file::Access;
use oxhive_blocks::jobs::job::{Event, Group, Handle, Info, Jobs, Kind, OnError, Spec, Work};
use oxhive_blocks::jobs::{Advance, Answer, Backup, Bitmap, Broken, Commit, Control, Echo, End, Front, Mirror, Series, Shield, Side, Start, Stream, backup, commit, mirror, relink, stream, unit_for};
use oxhive_blocks::node::Node;
use oxhive_blocks::{Error, Result as Done};
use oxhive_engine_talk::json::{Json, Object, nothing, object, text, whole, yes};
use oxhive_engine_talk::qmp::{Events, Fault, Order, orders};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

/// Pieces that a work carries at once, each with its memory of 1 MiB.
const WORKERS: usize = 8;

/// All those of a machine.
pub struct Works {
    pub jobs: Arc<Jobs>,
    /// Those that follow what the guest writes, by the name of the work.
    follow: Mutex<Vec<(String, Weak<Following>)>>,
}

impl Works {
    pub fn new(events: Arc<Events>) -> Works {
        Works { jobs: Jobs::new(move |e| tell(&events, e)), follow: Mutex::default() }
    }
    fn following(&self, id: &str) -> Option<Arc<Following>> {
        self.follow.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|f| f.0 == id && f.1.strong_count() > 0)?.1.upgrade()
    }
}

fn tell(events: &Events, e: Event) {
    let of = |i: &Info| [("type", i.kind.text().into()), ("device", i.id.as_str().into()), ("len", i.len.into()), ("offset", i.offset.into()), ("speed", i.speed.into())];
    match e {
        Event::Status { id, status } => events.tell("JOB_STATUS_CHANGE", Some(object([("id", id.into()), ("status", status.text().into())]))),
        Event::Ready(i) => events.tell("BLOCK_JOB_READY", Some(object(of(&i)))),
        Event::Pending(i) => events.tell("BLOCK_JOB_PENDING", Some(object([("type", i.kind.text().into()), ("id", i.id.into())]))),
        Event::Completed(i) => events.tell("BLOCK_JOB_COMPLETED", Some(object(of(&i).into_iter().chain(i.error.as_deref().map(|e| ("error", e.into())))))),
        Event::Cancelled(i) => events.tell("BLOCK_JOB_CANCELLED", Some(object(of(&i)))),
        Event::Error { id, side, action } => {
            let side = if side == Side::Read { "read" } else { "write" };
            events.tell("BLOCK_JOB_ERROR", Some(object([("device", id.into()), ("operation", side.into()), ("action", action.text().into())])));
        }
        Event::Note { id, what } => tell!("the work {id}: {what}"),
    }
}

/// A disk that a work has until this goes.
struct Taken {
    drives: Arc<Drives>,
    id: String,
    node: Arc<dyn Node>,
}
impl Taken {
    fn new(drives: &Arc<Drives>, id: &str, work: Kind, target: bool) -> Result<Taken, String> {
        Ok(Taken { node: drives.lend(id, work.text(), target)?, drives: drives.clone(), id: id.into() })
    }
    /// Does something while nobody uses it.
    fn alone<T>(&self, what: impl FnOnce() -> Done<T>) -> Done<T> {
        if !self.drives.quiet(&self.id, QUIET) {
            return Err(Error::invalid(LATE));
        }
        let done = what();
        self.drives.loud(&self.id);
        done
    }
    fn put_before(&self, front: Arc<dyn Node>) -> Done<()> {
        self.alone(|| {
            self.drives.put_before(&self.id, Some(front));
            Ok(())
        })
    }
    /// Whatever stands before it goes. That it is not quiet stops nothing: what is under way ends with what it began with, and the disk is the same.
    fn bare(&self) {
        let quiet = self.drives.quiet(&self.id, QUIET);
        self.drives.put_before(&self.id, None);
        if quiet {
            self.drives.loud(&self.id);
        }
    }
}
impl Drop for Taken {
    fn drop(&mut self) {
        self.drives.give_back(&self.id);
    }
}

/// What a file says of what is behind it.
type Said = (Option<String>, Option<String>);
fn said_of(base: Option<&Arc<dyn Node>>, name: Option<&str>) -> Said {
    (name.map(String::from).or_else(|| base.map(|b| b.file().name().to_string())), base.map(|b| b.format().to_string()))
}

/// It is given up at the end, whatever the end was: works live until they are dismissed, and their disks are free before.
type Held<T> = Mutex<Option<T>>;
fn give_up<T>(held: &Held<T>) {
    drop(held.lock().unwrap_or_else(|e| e.into_inner()).take());
}

/// And whatever was brought only for this work goes with it.
fn done_with(disk: &Held<Taken>) {
    let taken = disk.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(drives) = taken.map(|t| t.drives.clone()) {
        drives.tidy();
    }
}

struct Bringing {
    disk: Held<Taken>,
    node: Arc<dyn Node>,
    front: Arc<Front>,
    base: Option<Arc<dyn Node>>,
    said: Said,
}
impl Work for Bringing {
    fn kind(&self) -> Kind {
        Kind::Stream
    }
    fn run(&self, job: &Handle) -> Done<End> {
        stream(&Stream { top: &self.front, base: self.base.as_ref(), workers: WORKERS }, job)
    }
    fn prepare(&self) -> Done<()> {
        let held = self.disk.lock().unwrap_or_else(|e| e.into_inner());
        let Some(disk) = &*held else { return Ok(()) };
        let was = chain(&self.node);
        disk.alone(|| relink(&*self.node, self.base.clone(), self.said.0.as_deref(), self.said.1.as_deref()))?;
        disk.drives.let_go(&disk.id, &was);
        Ok(())
    }
    fn clean(&self) {
        if let Some(d) = &*self.disk.lock().unwrap_or_else(|e| e.into_inner()) {
            d.bare();
        }
        done_with(&self.disk);
    }
}

/// Of images in the middle: the guest writes further up.
struct Lowering {
    disk: Held<Taken>,
    node: Arc<dyn Node>,
    /// The one that is over `top`.
    over: Arc<dyn Node>,
    top: Arc<dyn Node>,
    base: Arc<dyn Node>,
    said: Said,
}
/// The file of an image is written only while somebody has to.
pub fn writable(node: &Arc<dyn Node>, write: bool) -> Done<()> {
    if node.writable() == write { Ok(()) } else { node.reopen(Access { write, ..Access::default() }) }
}
impl Work for Lowering {
    fn kind(&self) -> Kind {
        Kind::Commit
    }
    fn run(&self, job: &Handle) -> Done<End> {
        commit(&Commit { top: &self.top, base: &self.base, workers: WORKERS, empty: false }, job)
    }
    fn prepare(&self) -> Done<()> {
        let held = self.disk.lock().unwrap_or_else(|e| e.into_inner());
        let Some(disk) = &*held else { return Ok(()) };
        let was = chain(&self.node);
        let written = self.over.writable();
        disk.alone(|| {
            writable(&self.over, true)?;
            let done = relink(&*self.over, Some(self.base.clone()), self.said.0.as_deref(), self.said.1.as_deref());
            done.and(writable(&self.over, written))
        })?;
        disk.drives.let_go(&disk.id, &was);
        Ok(())
    }
    fn clean(&self) {
        if let Err(e) = writable(&self.base, false) {
            tell!("{} cannot be left for reading only: {e}", self.base.file().name());
        }
        done_with(&self.disk);
    }
}

/// How a work that follows the guest is to end.
#[derive(Default)]
struct Wish {
    /// Somebody wants it to end.
    end: AtomicBool,
    /// And the machine passes to the other disk.
    pass: AtomicBool,
    /// Both have been equal.
    ready: AtomicBool,
    /// Nobody writes any more.
    quiet: AtomicBool,
    /// The guest waits for both.
    both: AtomicBool,
}
/// A copy that follows its disk: `blockdev-mirror`, and the commit of the image where the guest writes.
struct Following {
    kind: Kind,
    disk: Held<Taken>,
    /// Not of a commit: its target is behind the disk.
    target: Held<Taken>,
    node: Arc<dyn Node>,
    to: Arc<dyn Node>,
    echo: Arc<Echo>,
    /// `full`, `top` or `none`.
    sync: &'static str,
    workers: usize,
    wish: Wish,
    /// Who has the device, once it has passed.
    holder: Mutex<Option<String>>,
    /// Whoever asks the device to be quiet.
    asks: Mutex<()>,
}
impl Following {
    fn finish(&self, pass: bool) {
        self.wish.pass.store(pass, SeqCst);
        self.write_both();
        self.wish.end.store(true, SeqCst);
        self.echo.nudge();
    }
    fn write_both(&self) {
        self.wish.both.store(true, SeqCst);
        self.echo.write_both();
    }
    fn with(&self, what: impl FnOnce(&Taken) -> bool) -> bool {
        self.disk.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(what)
    }
}
/// What stands between the work and who gives it orders: it sees to it that nobody writes any more when it ends. A write that waited then would go to the disk that the
/// machine leaves, and be lost.
struct Watched<'a>(&'a Following, &'a Handle);
impl Control for Watched<'_> {
    fn total(&self, bytes: u64) {
        self.1.total(bytes);
    }
    fn begin(&self) -> bool {
        if !self.1.begin() {
            return false;
        }
        let Wish { end, ready, quiet, .. } = &self.0.wish;
        // Several copy at the same time, and only one asks for it: it would be asked twice, and given up once.
        if ready.load(SeqCst)
            && end.load(SeqCst)
            && self.0.echo.left() == 0
            && let Ok(_one) = self.0.asks.try_lock()
            && !quiet.load(SeqCst)
        {
            // If something came meanwhile it is copied with the guest waiting, and it is little: from the order to end on, it writes in both.
            quiet.store(self.0.with(|d| d.drives.quiet(&d.id, Duration::from_secs(5))), SeqCst);
        }
        true
    }
    fn end(&self) {
        self.1.end();
    }
    fn passed(&self, bytes: u64, written: bool) {
        self.1.passed(bytes, written);
    }
    fn failed(&self, side: Side, error: &Error) -> Answer {
        // It may be long until somebody mends it, and the guest does not wait for that.
        if self.0.wish.quiet.swap(false, SeqCst) {
            self.0.with(|d| {
                d.drives.loud(&d.id);
                true
            });
        }
        self.1.failed(side, error)
    }
    fn ready(&self) {
        self.0.wish.ready.store(true, SeqCst);
        self.1.ready();
    }
    fn note(&self, what: &str) {
        self.1.note(what);
    }
}
impl Work for Following {
    fn kind(&self) -> Kind {
        self.kind
    }
    fn run(&self, job: &Handle) -> Done<End> {
        let from = match (self.kind, self.sync) {
            (Kind::Commit, _) => Start::Above(&self.to),
            (_, "none") => Start::Nothing,
            (_, "top") => Start::Top,
            _ => Start::All,
        };
        let enough = || self.wish.quiet.load(SeqCst);
        mirror(&Mirror { echo: &self.echo, from, workers: self.workers, enough: &enough }, &Watched(self, job))
    }
    fn commit(&self) {
        if !self.wish.pass.load(SeqCst) {
            return;
        }
        self.with(|d| {
            let was = chain(&self.node);
            // The target is free before the device has it.
            give_up(&self.target);
            let before = d.drives.pass(&d.id, &self.to);
            d.drives.let_go(&d.id, &was);
            // Whoever has its name closes the old one. Of a copy with only what is new it goes on behind it, and nobody writes in it.
            if let Some(old) = before.left().filter(|n| n.writable() && chain(&self.to).iter().any(|c| same(c, n)))
                && let Err(e) = writable(old, false)
            {
                tell!("{} cannot be left for reading only: {e}", old.file().name());
            }
            *self.holder.lock().unwrap_or_else(|e| e.into_inner()) = Some(before.holder().into());
            true
        });
    }
    fn clean(&self) {
        let holder = self.holder.lock().unwrap_or_else(|e| e.into_inner()).take();
        let quiet = self.wish.quiet.swap(false, SeqCst);
        self.with(|d| {
            match &holder {
                Some(holder) if quiet => d.drives.loud(holder),
                Some(_) => {}
                None if quiet => {
                    d.drives.put_before(&d.id, None);
                    d.drives.loud(&d.id);
                }
                // Whoever waits to write in it goes on first.
                None => {
                    self.echo.open();
                    d.bare();
                }
            }
            true
        });
        self.echo.open();
        if self.kind == Kind::Commit
            && holder.is_none()
            && let Err(e) = writable(&self.to, false)
        {
            tell!("{} cannot be left for reading only: {e}", self.to.file().name());
        }
        give_up(&self.target);
        done_with(&self.disk);
    }
    fn cancel(&self, force: bool) -> bool {
        // Before both are equal there is nothing to end well.
        if force || !self.wish.ready.load(SeqCst) {
            return true;
        }
        self.finish(false);
        false
    }
    fn complete(&self) -> Option<Done<()>> {
        self.finish(true);
        Some(Ok(()))
    }
}

/// The disk as it was at a moment.
struct Saving {
    disk: Held<Taken>,
    target: Held<Taken>,
    shield: Arc<Shield>,
    sync: &'static str,
    workers: usize,
    /// Of a series: until it ends.
    noted: Mutex<Option<(Arc<Bitmap>, Mode)>>,
    well: AtomicBool,
}
impl Work for Saving {
    fn kind(&self) -> Kind {
        Kind::Backup
    }
    fn run(&self, job: &Handle) -> Done<End> {
        if self.sync != "none" {
            return backup(&Backup { shield: &self.shield, workers: self.workers, top: self.sync == "top" }, job);
        }
        // Only what the guest is going to write over is copied, and whoever asked says when it is enough.
        while job.begin() {
            job.end();
            std::thread::sleep(Duration::from_millis(50));
        }
        Ok(End::Stopped)
    }
    fn commit(&self) {
        self.well.store(true, SeqCst);
    }
    fn clean(&self) {
        if let Some((b, mode)) = self.noted.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let series = Series { track: &b.track, always: mode == Mode::Always, never: mode == Mode::Never, whole: self.sync != "bitmap" };
            let _ = series.end(&self.shield, self.well.load(SeqCst));
        }
        if let Some(d) = &*self.disk.lock().unwrap_or_else(|e| e.into_inner()) {
            d.bare();
        }
        give_up(&self.target);
        done_with(&self.disk);
    }
}

/// What is not there yet is refused before anything is touched.
pub fn none_of(a: &Object, keys: &[&str]) -> Result<(), Fault> {
    let asked = |k: &&&str| a.get(k).is_some_and(|v| !matches!(v, Json::Bool(false)));
    keys.iter().find(asked).map_or(Ok(()), |k| Err(format!("'{k}' is not there yet").into()))
}
fn said<'a>(a: &'a Object, key: &str) -> Option<&'a str> {
    a.get(key).and_then(Json::text)
}
pub fn source(e: &Engine, name: &str) -> Result<String, Fault> {
    e.drives.find(name).ok_or_else(|| format!("Cannot find device='{name}' nor node-name='{name}'").into())
}
/// `on`: what says what to do with an error of reading, and with one of writing.
fn spec(e: &Engine, a: &Object, disk: &str, work: Arc<dyn Work>, on: [&str; 2]) -> Spec {
    let [on_read_error, on_write_error] = on.map(|k| said(a, k).and_then(OnError::parse).unwrap_or(OnError::Report));
    let id = said(a, "job-id").map_or_else(|| e.drives.name_of_work(disk), String::from);
    let (auto_finalize, auto_dismiss) = (yes(a, "auto-finalize") != Some(false), yes(a, "auto-dismiss") != Some(false));
    // One that is not a number of these is refused by whoever makes the work, as a negative one is.
    let speed = a.get("speed").map_or(0, |_| whole::<i64>(a, "speed").unwrap_or(-1));
    Spec { speed, on_read_error, on_write_error, auto_finalize, auto_dismiss, ..Spec::new(id, work) }
}
/// If it cannot be made, all is as it was.
fn make(e: &Engine, spec: Spec) -> Result<u64, Fault> {
    let work = spec.work.clone();
    e.works.jobs.create(spec).map_err(|why| {
        work.clean();
        why.to_string().into()
    })
}
fn text_of(e: Error) -> Fault {
    e.to_string().into()
}

/// One of the chain of a disk, by the name of its file or by its own.
fn in_chain(e: &Engine, chain: &[Arc<dyn Node>], file: Option<&str>, name: Option<&str>) -> Result<Option<usize>, Fault> {
    let lost = |what: &str| Fault::from(format!("Can't find '{what}' in the backing chain"));
    if let Some(name) = name {
        let node = e.drives.node(name).ok_or_else(|| lost(name))?;
        return chain.iter().position(|n| same(n, &node)).map(Some).ok_or_else(|| lost(name));
    }
    file.map(|f| chain.iter().position(|n| n.file().name() == f).ok_or_else(|| lost(f))).transpose()
}

fn block_stream(e: &Engine, a: &Object) -> Result<Json, Fault> {
    none_of(a, &["filter-node-name", "backing-mask-protocol"])?;
    let [base, base_node, bottom] = ["base", "base-node", "bottom"].map(|k| said(a, k));
    for (one, other, text) in [(base, base_node, "'base' and 'base-node'"), (base, bottom, "'base' and 'bottom'"), (bottom, base_node, "'bottom' and 'base-node'")] {
        if one.is_some() && other.is_some() {
            return Err(format!("{text} cannot be specified at the same time").into());
        }
    }
    let id = source(e, text(a, "device"))?;
    let disk = Taken::new(&e.drives, &id, Kind::Stream, false)?;
    let node = disk.node.clone();
    if !node.writable() {
        return Err("a disk that is only read cannot be brought up yet".into());
    }
    let all = chain(&node);
    let base = match bottom {
        Some(b) => in_chain(e, &all, None, Some(b))?.and_then(|n| all.get(n + 1)),
        None => match in_chain(e, &all, base, base_node)? {
            Some(0) => return Err(format!("Node '{}' is not a backing image of '{id}'", base_node.or(base).unwrap_or_default()).into()),
            at => at.and_then(|n| all.get(n)),
        },
    };
    let name = said(a, "backing-file");
    if base.is_none() && name.is_some() {
        return Err("backing file specified, but streaming the entire chain".into());
    }
    let front = Front::new(node.clone());
    disk.put_before(front.clone()).map_err(text_of)?;
    let work = Bringing { disk: Mutex::new(Some(disk)), node, front, base: base.cloned(), said: said_of(base, name) };
    let number = make(e, spec(e, a, &id, Arc::new(work), ["on-error"; 2]))?;
    e.works.jobs.start(number);
    Ok(nothing())
}

/// The unit in which what is left to copy is written down.
fn unit(target: &Arc<dyn Node>) -> u64 {
    target.cluster_size().map_or(1 << 16, |c| c.clamp(1 << 12, 1 << 16))
}
fn follow(e: &Engine, a: &Object, id: &str, work: Following, on: [&str; 2]) -> Result<Json, Fault> {
    let work = Arc::new(work);
    let spec = spec(e, a, id, work.clone(), on);
    let name = spec.id.clone().unwrap_or_default();
    let number = make(e, spec)?;
    {
        let mut all = e.works.follow.lock().unwrap_or_else(|e| e.into_inner());
        all.retain(|f| f.0 != name && f.1.strong_count() > 0);
        all.push((name, Arc::downgrade(&work)));
    }
    e.works.jobs.start(number);
    Ok(nothing())
}

fn block_commit(e: &Engine, a: &Object) -> Result<Json, Fault> {
    let device = text(a, "device");
    // Whoever wants to know whether this is there asks with a device that is not.
    let id = e.drives.find(device).ok_or_else(|| not_there(device))?;
    none_of(a, &["filter-node-name", "backing-mask-protocol"])?;
    let [top, top_node, base, base_node, name] = ["top", "top-node", "base", "base-node", "backing-file"].map(|k| said(a, k));
    if top.is_some() && top_node.is_some() {
        return Err("'top-node' and 'top' are mutually exclusive".into());
    }
    if base.is_some() && base_node.is_some() {
        return Err("'base-node' and 'base' are mutually exclusive".into());
    }
    let disk = Taken::new(&e.drives, &id, Kind::Commit, false)?;
    let node = disk.node.clone();
    let all = chain(&node);
    let top = in_chain(e, &all, top, top_node)?.unwrap_or(0);
    let base = in_chain(e, &all, base, base_node)?.unwrap_or(all.len() - 1);
    if all.len() == 1 {
        return Err("There is no backimg image".into());
    }
    if base == top {
        return Err("cannot commit an image into itself".into());
    }
    if base < top {
        return Err(format!("'{}' is not in this backing file chain", all[base].file().name()).into());
    }
    let (top, base, over) = (&all[top], &all[base], top.checked_sub(1).map(|n| &all[n]));
    if over.is_none() && name.is_some() {
        return Err("'backing-file' specified, but 'top' is the active layer".into());
    }
    writable(base, true).map_err(text_of)?;
    let Some(over) = over else {
        let front = Echo::new(node.clone(), base.clone(), unit(base), false).and_then(|echo| disk.put_before(echo.clone()).map(|()| echo));
        let echo = front.map_err(|why| {
            let _ = writable(base, false);
            text_of(why)
        })?;
        let (disk, target) = (Mutex::new(Some(disk)), Mutex::new(None));
        let work = Following { kind: Kind::Commit, disk, target, node, to: base.clone(), echo, sync: "full", workers: WORKERS, wish: Wish::default(), holder: Mutex::default(), asks: Mutex::default() };
        return follow(e, a, &id, work, ["on-error"; 2]);
    };
    let work = Lowering { disk: Mutex::new(Some(disk)), node: node.clone(), over: over.clone(), top: top.clone(), base: base.clone(), said: said_of(Some(base), name) };
    let number = make(e, spec(e, a, &id, Arc::new(work), ["on-error"; 2]))?;
    e.works.jobs.start(number);
    Ok(nothing())
}

fn blockdev_mirror(e: &Engine, a: &Object) -> Result<Json, Fault> {
    none_of(a, &["filter-node-name", "replaces"])?;
    let sync = match text(a, "sync") {
        "full" => "full",
        "top" => "top",
        "none" => "none",
        other => return Err(format!("Sync mode '{other}' not supported").into()),
    };
    let buffer = a.get("buf-size").map_or(Some(16 << 20), |_| whole::<u64>(a, "buf-size")).ok_or("Invalid parameter 'buf-size'")?;
    let granularity = whole::<u64>(a, "granularity").unwrap_or(0);
    if granularity != 0 && !(512..=64 << 20).contains(&granularity) {
        return Err("Parameter 'granularity' expects a value in range [512B, 64MB]".into());
    }
    if granularity != 0 && !granularity.is_power_of_two() {
        return Err("Parameter 'granularity' expects a power of 2".into());
    }
    let (id, to) = (source(e, text(a, "device"))?, source(e, text(a, "target"))?);
    if id == to {
        return Err("Can't mirror node into itself".into());
    }
    let disk = Taken::new(&e.drives, &id, Kind::Mirror, false)?;
    let target = Taken::new(&e.drives, &to, Kind::Mirror, true)?;
    let both = said(a, "copy-mode") == Some("write-blocking");
    let unit = if granularity == 0 { unit(&target.node) } else { granularity };
    let echo = Echo::new(disk.node.clone(), target.node.clone(), unit, both).map_err(text_of)?;
    disk.put_before(echo.clone()).map_err(text_of)?;
    let (node, to) = (disk.node.clone(), target.node.clone());
    let wish = Wish { both: AtomicBool::new(both), ..Wish::default() };
    let workers = (buffer >> 20).clamp(1, 16) as usize;
    let (disk, target) = (Mutex::new(Some(disk)), Mutex::new(Some(target)));
    let work = Following { kind: Kind::Mirror, disk, target, node, to, echo, sync, workers, wish, holder: Mutex::default(), asks: Mutex::default() };
    follow(e, a, &id, work, ["on-source-error", "on-target-error"])
}

/// What is done with a bitmap when the backup that used it ends.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    IfWell,
    Always,
    Never,
}
/// `full`, `top`, `none` or `bitmap`, and the bitmap with what is done with it at the end.
pub type Part = (&'static str, Option<(Arc<Bitmap>, Mode)>);
/// What of a disk is copied, and with which bitmap, if that can be.
pub fn look(a: &Object, node: &Arc<dyn Node>) -> Result<Part, Fault> {
    let mode = said(a, "bitmap-mode").map(|m| match m {
        "never" => Mode::Never,
        "always" => Mode::Always,
        _ => Mode::IfWell,
    });
    let name = said(a, "bitmap");
    let (sync, mode) = match (text(a, "sync"), name, mode) {
        (other @ ("incremental" | "bitmap"), None, _) => return Err(format!("must provide a valid bitmap name for '{other}' sync mode").into()),
        ("incremental", _, Some(Mode::Always | Mode::Never)) => return Err("Bitmap sync mode must be 'on-success' when using sync mode 'incremental'".into()),
        ("incremental", ..) => ("bitmap", Mode::IfWell),
        (_, Some(_), None) => return Err("Bitmap sync mode must be given when providing a bitmap".into()),
        (_, None, Some(_)) => return Err("Cannot specify bitmap sync mode without a bitmap".into()),
        ("none", Some(_), _) => return Err("sync mode 'none' does not produce meaningful bitmap outputs".into()),
        (sync @ ("full" | "top"), Some(_), Some(Mode::Never)) => return Err(format!("Bitmap sync mode 'never' has no meaningful effect when combined with sync mode '{sync}'").into()),
        ("bitmap", _, mode) => ("bitmap", mode.unwrap_or(Mode::IfWell)),
        ("top", _, mode) => ("top", mode.unwrap_or(Mode::IfWell)),
        ("none", ..) => ("none", Mode::IfWell),
        (_, _, mode) => ("full", mode.unwrap_or(Mode::IfWell)),
    };
    Ok((sync, name.map(|n| bitmaps::free(node, n)).transpose()?.map(|b| (b, mode))))
}

/// It is made and has not begun: nothing that is written in the disk from now on is in it. `group`: those that end with it.
pub fn save(e: &Engine, a: &Object, group: Option<Group>) -> Result<(u64, String), Fault> {
    none_of(a, &["filter-node-name", "compress", "discard-source", "x-perf"])?;
    let (id, to) = (source(e, text(a, "device"))?, source(e, text(a, "target"))?);
    if id == to {
        return Err("Source and target cannot be the same".into());
    }
    let disk = Taken::new(&e.drives, &id, Kind::Backup, false)?;
    let (sync, noted) = look(a, &disk.node)?;
    let target = Taken::new(&e.drives, &to, Kind::Backup, true)?;
    if disk.node.len() != target.node.len() {
        return Err("Source and target image have different sizes".into());
    }
    if !target.node.writable() {
        return Err(format!("Node '{to}' is only read").into());
    }
    let unit = unit_for(&*target.node, 1 << 16);
    let shield = disk
        .alone(|| {
            let marked = noted.as_ref().map(|(b, _)| b.track.freeze()).transpose()?;
            let shield = Shield::new(disk.node.clone(), target.node.clone(), unit, marked.as_ref().filter(|_| sync == "bitmap"), Broken::Write).inspect_err(|_| {
                if let Some((b, _)) = &noted {
                    b.track.end(Advance::No, None, false);
                }
            })?;
            disk.drives.put_before(&disk.id, Some(shield.clone()));
            Ok(shield)
        })
        .map_err(text_of)?;
    let work = Saving { disk: Mutex::new(Some(disk)), target: Mutex::new(Some(target)), shield, sync, workers: WORKERS, noted: Mutex::new(noted), well: AtomicBool::new(false) };
    let spec = Spec { group, ..spec(e, a, &id, Arc::new(work), ["on-source-error", "on-target-error"]) };
    let id = spec.id.clone().unwrap_or_default();
    Ok((make(e, spec)?, id))
}

/// The orders with this name speak of works that use a disk, and have an error of their own for one that is not there.
fn on_disk(e: &Engine, id: &str, what: impl FnOnce(&Jobs) -> Done<()>) -> Result<Json, Fault> {
    if e.works.jobs.info(id).is_err() {
        return Err(Fault::new("DeviceNotActive", format!("Block job '{id}' not found")));
    }
    any(e, what)
}
fn any(e: &Engine, what: impl FnOnce(&Jobs) -> Done<()>) -> Result<Json, Fault> {
    what(&e.works.jobs).map(|()| nothing()).map_err(text_of)
}

pub const ORDERS: &[Order<Engine>] = &[
    Order::lacking(orders::BLOCK_STREAM, "filter-node-name, backing-mask-protocol, and disks that are only read", block_stream),
    Order::lacking(orders::BLOCK_COMMIT, "filter-node-name and backing-mask-protocol", block_commit),
    Order::lacking(orders::BLOCKDEV_MIRROR, "filter-node-name and replaces", blockdev_mirror),
    Order::lacking(orders::BLOCKDEV_BACKUP, "filter-node-name, compress, discard-source and x-perf", |e, a| {
        let (number, _) = save(e, a, None)?;
        e.works.jobs.start(number);
        Ok(nothing())
    }),
    Order::lacking(orders::DRIVE_MIRROR, "replaces, and unmap=false", |e, a| {
        if let mode @ ("incremental" | "bitmap") = text(a, "sync") {
            return Err(format!("Sync mode '{mode}' not supported").into());
        }
        let (all, name) = news::target(e, a, said(a, "node-name"))?;
        let done = blockdev_mirror(e, &all);
        e.drives.settle(&name);
        done
    }),
    Order::lacking(orders::DRIVE_BACKUP, "filter-node-name, compress, discard-source and x-perf", |e, a| {
        let (all, name) = news::target(e, a, None)?;
        let done = save(e, &all, None);
        e.drives.settle(&name);
        e.works.jobs.start(done?.0);
        Ok(nothing())
    }),
    Order::new(orders::CHANGE_BACKING_FILE, |e, a| news::rename(e, a).map(|()| nothing())),
    Order::new(orders::BLOCK_JOB_CANCEL, |e, a| {
        let (id, force) = (text(a, "device"), yes(a, "force") == Some(true));
        on_disk(e, id, |j| {
            if !force && j.info(id)?.paused {
                return Err(Error::invalid(format!("The block job for device '{id}' is currently paused")));
            }
            j.cancel(id, force)
        })
    }),
    Order::new(orders::BLOCK_JOB_PAUSE, |e, a| on_disk(e, text(a, "device"), |j| j.pause(text(a, "device")))),
    Order::new(orders::BLOCK_JOB_RESUME, |e, a| on_disk(e, text(a, "device"), |j| j.resume(text(a, "device")))),
    Order::new(orders::BLOCK_JOB_COMPLETE, |e, a| on_disk(e, text(a, "device"), |j| j.complete(text(a, "device")))),
    Order::new(orders::BLOCK_JOB_FINALIZE, |e, a| on_disk(e, text(a, "id"), |j| j.finalize(text(a, "id")))),
    Order::new(orders::BLOCK_JOB_DISMISS, |e, a| on_disk(e, text(a, "id"), |j| j.dismiss(text(a, "id")))),
    Order::new(orders::BLOCK_JOB_SET_SPEED, |e, a| on_disk(e, text(a, "device"), |j| j.set_speed(text(a, "device"), whole(a, "speed").unwrap_or(-1)))),
    Order::new(orders::BLOCK_JOB_CHANGE, |e, a| {
        let id = text(a, "id");
        on_disk(e, id, |j| {
            let kind = j.info(id)?.kind;
            let Some(one) = e.works.following(id).filter(|_| kind == Kind::Mirror) else {
                return Err(Error::invalid(format!("the work '{id}' is a {}, and has nothing that can be changed", kind.text())));
            };
            match text(a, "copy-mode") {
                "write-blocking" => one.write_both(),
                mode if one.wish.both.load(SeqCst) => return Err(Error::invalid(format!("Change to copy mode '{mode}' is not implemented"))),
                _ => {}
            }
            Ok(())
        })
    }),
    Order::new(orders::JOB_CANCEL, |e, a| any(e, |j| j.cancel(text(a, "id"), true))),
    Order::new(orders::JOB_PAUSE, |e, a| any(e, |j| j.pause(text(a, "id")))),
    Order::new(orders::JOB_RESUME, |e, a| any(e, |j| j.resume(text(a, "id")))),
    Order::new(orders::JOB_COMPLETE, |e, a| any(e, |j| j.complete(text(a, "id")))),
    Order::new(orders::JOB_FINALIZE, |e, a| any(e, |j| j.finalize(text(a, "id")))),
    Order::new(orders::JOB_DISMISS, |e, a| any(e, |j| j.dismiss(text(a, "id")))),
    Order::new(orders::QUERY_JOBS, |e, _| {
        let one = |i: Info| {
            let has = [("id", i.id.into()), ("type", i.kind.text().into()), ("status", i.status.text().into()), ("current-progress", i.offset.into()), ("total-progress", i.len.into())];
            object(has.into_iter().chain(i.error.map(|e| ("error", e.into()))))
        };
        Ok(Json::List(e.works.jobs.all().into_iter().map(one).collect()))
    }),
    Order::new(orders::QUERY_BLOCK_JOBS, |e, _| {
        let one = |i: Info| {
            let ready = i.ready();
            let mirror = (i.kind == Kind::Mirror).then(|| ("actively-synced", e.works.following(&i.id).is_some_and(|f| f.echo.is_equal()).into()));
            let has = [
                ("type", i.kind.text().into()),
                ("device", i.id.into()),
                ("len", i.len.into()),
                ("offset", i.offset.into()),
                ("busy", i.busy.into()),
                ("paused", i.paused.into()),
                ("speed", i.speed.into()),
                ("io-status", i.io_status.text().into()),
                ("ready", ready.into()),
                ("status", i.status.text().into()),
                ("auto-finalize", i.auto_finalize.into()),
                ("auto-dismiss", i.auto_dismiss.into()),
            ];
            object(has.into_iter().chain(i.error.map(|e| ("error", e.into()))).chain(mirror))
        };
        Ok(Json::List(e.works.jobs.all().into_iter().map(one).collect()))
    }),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boards::{BOARDS, Wanted};
    use crate::line::Values;
    use oxhive_blocks::open::{Want, open};
    use oxhive_engine_base::{Answer as Told, Ask, Cx, Device, Lines, Machine, Made, Memory, Opt, Options, Part, Pieces, Place, Refused, Request, Reset, Setup, Shape, Size, state};
    use std::path::Path;
    use std::time::Instant;

    state! {
        struct GuestState: "guest", version 1 { asked: u64 }
    }
    /// It writes the page of a number where it is told to, and says there when it is done.
    struct Guest(GuestState);
    const HOW: u64 = 0x100;
    const PAGE: usize = 1024;
    impl Device for Guest {
        const NAME: &'static str = "guest";
        type Setup = ();
        type State = GuestState;
        const OPTIONS: &'static [Opt] = &[];
        fn setup(_: &Options) -> Result<(), Refused> {
            Ok(())
        }
        fn new((): ()) -> Result<Self, Refused> {
            Ok(Guest(GuestState { asked: 0 }))
        }
        fn shape(&self) -> Shape {
            Shape { areas: vec![], lines_in: vec![Lines { name: "ask", first: 0, count: 1 }], lines_out: vec![] }
        }
        fn state(&mut self) -> &mut GuestState {
            &mut self.0
        }
        fn resume(&mut self, _: &mut Cx<'_>) {}
        fn reset(&mut self, _: Reset, _: &mut Cx<'_>) {}
        fn read(&mut self, _: Place, _: Size, _: &mut Cx<'_>) -> u64 {
            0
        }
        fn write(&mut self, _: Place, _: Size, _: u64, _: &mut Cx<'_>) {}
        fn message(&mut self, _: u16, at: u64, n: u64, cx: &mut Cx<'_>) {
            cx.ask(Ask(n), Request::Drain { at, from: Pieces::from(vec![(n * 4096, PAGE as u32)]), safe: false });
        }
        fn answered(&mut self, ask: Ask, answer: &Told, cx: &mut Cx<'_>) {
            let _ = cx.memory().write(HOW + ask.0, &[if *answer == Told::Done { 1 } else { 2 }]);
        }
    }

    const LEN: usize = 8 << 20;
    fn make_image(path: &Path, over: Option<&Path>) {
        let path = path.display().to_string();
        let mut words = vec!["img".to_string(), "create".into(), "-q".into(), "-f".into(), "qcow2".into()];
        if let Some(b) = over {
            words.extend(["-F".into(), "qcow2".into(), "-b".into(), b.display().to_string()]);
        }
        words.extend([path, LEN.to_string()]);
        let words: Vec<_> = words.into_iter().map(std::ffi::OsString::from).collect();
        assert_eq!(oxhive_blocks::img::main(&words, &mut Vec::new(), &mut std::io::stderr()), 0);
    }
    fn image(path: &Path, write: bool) -> Arc<dyn Node> {
        let want = Want { access: Access { write, share: !write, ..Access::default() }, backing: true, data: true, ..Want::default() };
        open(&path.display().to_string(), &want).unwrap()
    }
    fn all(path: &Path) -> Vec<u8> {
        let mut out = vec![0; LEN];
        image(path, false).read(0, &mut out).unwrap();
        out
    }
    fn until(what: &str, mut good: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(60);
        while !good() {
            assert!(Instant::now() < end, "{what}");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// If something fails here the guest has to stop too, or nobody would hear of it.
    struct Stops<'a>(&'a AtomicBool);
    impl Drop for Stops<'_> {
        fn drop(&mut self) {
            self.0.store(true, SeqCst);
        }
    }

    /// The guest writes in many places at once and never stops. What it was told that is written has to be in the disk that it has at the end, and a backup has nothing of it.
    #[test]
    fn nothing_that_the_guest_writes_is_lost() {
        const HANDS: u64 = 16;
        for (how, named) in [("mirror", false), ("mirror", true), ("both", false), ("commit", false), ("commit", true), ("stream", false), ("backup", true)] {
            let dir = tempfile::tempdir().unwrap();
            let [a, b, t] = ["a", "b", "t"].map(|n| dir.path().join(n));
            make_image(&a, None);
            let below = image(&a, true);
            below.write(0, &vec![1; LEN / 2]).unwrap();
            below.close().unwrap();
            drop(below);
            make_image(&b, Some(&a));
            make_image(&t, None);
            let mut wanted = all(&b);
            let before = wanted.clone();

            let e = Engine::new(BOARDS.iter().find(|b| b.is_bare()).unwrap(), Wanted { cpus: 1, held: true, ..Wanted::default() }, None, true, None, Vec::new());
            let add = |name: &str, path: &Path| {
                let file = Object::new().with("driver", "file").with("filename", path.display().to_string());
                e.drives.add(&Object::new().with("driver", "qcow2").with("node-name", name).with("file", file)).unwrap();
            };
            if named {
                add("disk", &b);
            } else {
                assert!(e.drives.open(&Values::of(&format!("file={},format=qcow2,if=none,id=disk", b.display()), None)).unwrap().is_none());
            }
            add("t", &t);
            let memory = Memory::new(vec![Part { start: 0, len: 1 << 20, file: None, read_only: false }]).unwrap();
            let machine = Machine::new(Setup { memory: memory.clone(), held: false, nobody_in_ports: 0xff, nobody: 0xff });
            let slot = machine.add("guest", Made::of::<Guest>(()).unwrap()).unwrap();
            e.drives.join("disk", &machine, &slot, |_, t| panic!("{}", t.text)).unwrap();
            e.drives.go();

            let stop = AtomicBool::new(false);
            let wrote = std::thread::scope(|s| {
                let guest = s.spawn(|| {
                    let mut now = [const { None::<(usize, u8)> }; HANDS as usize];
                    let (mut done, mut n) = (0u64, 0u64);
                    let mut heard = Instant::now();
                    loop {
                        let mut idle = 0;
                        for hand in 0..HANDS {
                            let one = &mut now[hand as usize];
                            if let Some((at, value)) = *one {
                                match memory.load_u8(HOW + hand + 1).unwrap() {
                                    0 => {
                                        assert!(heard.elapsed() < Duration::from_secs(60), "{how} {named}: nobody answers the guest, and it had written {done}");
                                        continue;
                                    }
                                    1 => wanted[at..at + PAGE].fill(value),
                                    _ => panic!("{how}: a write of the guest failed"),
                                }
                                (*one, done, heard) = (None, done + 1, Instant::now());
                            }
                            if stop.load(SeqCst) {
                                idle += 1;
                                continue;
                            }
                            // Each one has places of its own, so what is written last is known.
                            n = n.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                            let at = ((n >> 33) as usize % (LEN / PAGE / HANDS as usize) * HANDS as usize + hand as usize) * PAGE;
                            let value = (n >> 20) as u8;
                            memory.write((hand + 1) * 4096, &[value; PAGE]).unwrap();
                            memory.write(HOW + hand + 1, &[0]).unwrap();
                            *one = Some((at, value));
                            machine.message(&slot, 0, at as u64, hand + 1);
                        }
                        if idle == HANDS {
                            return done;
                        }
                        std::thread::yield_now();
                    }
                });
                let _stops = Stops(&stop);
                std::thread::sleep(Duration::from_millis(30));
                let of = Object::new().with("device", "disk").with("job-id", "j");
                match how {
                    "mirror" => blockdev_mirror(&e, &of.with("target", "t").with("sync", "full")),
                    "both" => blockdev_mirror(&e, &of.with("target", "t").with("sync", "full").with("copy-mode", "write-blocking")),
                    "commit" => block_commit(&e, &of),
                    "stream" => block_stream(&e, &of),
                    _ => {
                        // Its moment is one in which nobody writes.
                        stop.store(true, SeqCst);
                        Ok(nothing())
                    }
                }
                .map_err(|f| f.text)
                .unwrap();
                if ["mirror", "both", "commit"].contains(&how) {
                    until(&format!("{how} {named}: both are equal"), || e.works.jobs.info("j").unwrap().ready());
                    std::thread::sleep(Duration::from_millis(50));
                    e.works.jobs.complete("j").unwrap();
                }
                until(&format!("{how} {named}: it ends"), || e.works.jobs.all().iter().all(|i| i.error.is_none()) && e.works.jobs.all().is_empty());
                std::thread::sleep(Duration::from_millis(50));
                stop.store(true, SeqCst);
                guest.join().unwrap()
            });
            assert!(wrote > 100, "{how}: {wrote}");
            if how == "backup" {
                let moment = wanted.clone();
                let (number, _) = save(&e, &Object::new().with("device", "disk").with("job-id", "j").with("target", "t").with("sync", "full"), None).map_err(|f| f.text).unwrap();
                // Before it begins: only what stands before the disk can keep what was there.
                let new = [0xee; PAGE];
                memory.write(4096, &new).unwrap();
                for n in 0..200 {
                    memory.write(HOW + 1, &[0]).unwrap();
                    machine.message(&slot, 0, n * 40960, 1);
                    until("it is written", || memory.load_u8(HOW + 1).unwrap() == 1);
                    if n == 100 {
                        e.works.jobs.start(number);
                    }
                }
                until("it ends", || e.works.jobs.all().is_empty());
                e.drives.close();
                assert!(all(&t) == moment, "the backup has what was written later");
                assert!(all(&b) != moment);
                continue;
            }
            e.drives.close();
            // Of one that has a name of its own the program still has the old one.
            drop(e);
            let (now, old) = match how {
                "commit" => (&a, None),
                "stream" => (&b, None),
                _ => (&t, Some(&b)),
            };
            assert!(all(now) == wanted, "{how} {named}: something is lost");
            assert!(wanted != before && old.is_none_or(|o| all(o) != wanted), "{how} {named}: nothing was written after it passed");
        }
    }
}
