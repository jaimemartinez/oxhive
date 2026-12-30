// Spec: docs/engine-specs/netfilters.md
//! What stands between a net of the host and its card, and sees, copies, holds or takes what passes: `-object filter-*`.
//!
//! Nobody waits here for whoever is at the other end of a character device: each one that writes has a row with an end and a thread of its own, and what does not fit is lost and counted.
use crate::chars::Char;
use crate::engine::Engine;
use oxhive_engine_base::Packet;
use oxhive_engine_net::filter::Dump;
use oxhive_engine_net::{Filter, Going, HEAD, MOST, Port, Spot, Verdict, Way, from_head, to_head};
use oxhive_engine_talk::json::{Json, Object, text, whole, yes};
use oxhive_engine_talk::objects::{self, Property};
use oxhive_engine_talk::qmp::Fault;
use std::collections::VecDeque;
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const KINDS: &[&str] = &["filter-buffer", "filter-dump", "filter-mirror", "filter-redirector", "filter-replay"];
/// What one keeps, in packets and in bytes.
const KEPT: usize = 10_000;
const KEPT_BYTES: usize = 32 << 20;
/// How long a thread takes to see that its filter has gone, or that a stopped machine goes on.
const LOOK: Duration = Duration::from_millis(20);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The filter as it is in its net: it looks first whether that packet is for it.
struct Gate {
    on: Arc<AtomicBool>,
    only: Option<Way>,
    inner: Box<dyn Filter>,
}
impl Filter for Gate {
    fn see(&mut self, packet: &Packet, way: Way) -> Verdict {
        if !self.on.load(SeqCst) || self.only.is_some_and(|w| w != way) { Verdict::Pass } else { self.inner.see(packet, way) }
    }
}

struct Pass;
impl Filter for Pass {
    fn see(&mut self, _: &Packet, _: Way) -> Verdict {
        Verdict::Pass
    }
}

/// What waits, with an end.
struct Row<T> {
    all: Mutex<(VecDeque<T>, usize)>,
    bell: Condvar,
    gone: AtomicBool,
    lost: AtomicU64,
}
impl<T> Row<T> {
    fn new() -> Arc<Row<T>> {
        Arc::new(Row { all: Mutex::default(), bell: Condvar::new(), gone: AtomicBool::new(false), lost: AtomicU64::new(0) })
    }
    fn put(&self, what: T, len: usize) -> bool {
        let mut a = lock(&self.all);
        if a.0.len() >= KEPT || a.1 + len > KEPT_BYTES {
            self.lost.fetch_add(1, SeqCst);
            return false;
        }
        a.0.push_back(what);
        a.1 += len;
        drop(a);
        self.bell.notify_one();
        true
    }
    fn go(&self) {
        self.gone.store(true, SeqCst);
        // Whoever looked before and does not sleep yet has this lock.
        drop(lock(&self.all));
        self.bell.notify_all();
    }
}

/// The interval of one that holds, and what it has.
type Held = (Arc<AtomicU64>, Arc<Row<(Packet, Way)>>);

/// Holds all, and gives it out each time that its interval ends.
struct Hold(Arc<Row<(Packet, Way)>>);
impl Filter for Hold {
    fn see(&mut self, packet: &Packet, way: Way) -> Verdict {
        self.0.put((packet.clone(), way), packet.bytes.len());
        Verdict::Taken
    }
}
/// Gives out what there is now, in its order, as far as it goes.
fn give(row: &Row<(Packet, Way)>, port: &Port, name: u64) {
    let many = lock(&row.all).0.len();
    for _ in 0..many {
        // Not with the lock: the net has its own, and calls `see` with it.
        let Some((packet, way)) = lock(&row.all).0.front().cloned() else { return };
        if !port.go_on(name, way, &packet) {
            return;
        }
        let mut a = lock(&row.all);
        a.0.pop_front();
        a.1 -= packet.bytes.len();
    }
}

/// What goes to a character device: the length, that of the head if there is one, and the packet.
struct Copies {
    row: Arc<Row<Vec<u8>>>,
    to: Arc<Char>,
    with_head: bool,
    takes: bool,
}
fn frames(packet: &Packet, with_head: bool, mut call: impl FnMut(Vec<u8>)) {
    let frame = |head: &[u8], bytes: &[u8]| {
        let mut all = Vec::with_capacity(8 + head.len() + bytes.len());
        all.extend(((head.len() + bytes.len()) as u32).to_be_bytes());
        if with_head {
            all.extend((head.len() as u32).to_be_bytes());
        }
        all.extend_from_slice(head);
        all.extend_from_slice(bytes);
        all
    };
    if with_head {
        call(frame(&to_head(&packet.work), &packet.bytes));
    } else {
        // Who hears cannot know what was left to be done.
        Going::new(packet.clone()).each(|piece| call(frame(&[], piece)));
    }
}
impl Filter for Copies {
    fn see(&mut self, packet: &Packet, _: Way) -> Verdict {
        if !self.to.is_there() {
            return Verdict::Pass;
        }
        frames(packet, self.with_head, |f| {
            let len = f.len();
            self.row.put(f, len);
        });
        if self.takes { Verdict::Taken } else { Verdict::Pass }
    }
}

/// Reads what a character device brings, packet by packet, until its filter goes.
fn read(from: &Char, row: &Row<Vec<u8>>, with_head: bool, mut call: impl FnMut(Packet)) {
    from.each_while(|mut way, _| {
        // Each one that comes begins with a whole packet.
        let mut whole = |to: &mut [u8]| {
            let mut n = 0;
            while n < to.len() {
                while !way.is_ready(LOOK * 10) {
                    if row.gone.load(SeqCst) {
                        return false;
                    }
                }
                match way.read(&mut to[n..]) {
                    Ok(0) => return false,
                    Ok(more) => n += more,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(_) => return false,
                }
            }
            !row.gone.load(SeqCst)
        };
        loop {
            let mut long = [0; 4];
            if !whole(&mut long) {
                break;
            }
            let len = u32::from_be_bytes(long) as usize;
            if with_head && !whole(&mut long) {
                break;
            }
            let head = if with_head { u32::from_be_bytes(long) as usize } else { 0 };
            if len > MOST || head > len {
                eprintln!("serious error: oversized packet received,connection terminated.");
                break;
            }
            let mut bytes = vec![0; len];
            if !whole(&mut bytes) {
                break;
            }
            let rest = bytes.split_off(head);
            let work = bytes.first_chunk::<HEAD>().map(from_head).unwrap_or_default();
            if !rest.is_empty() {
                call(Packet { bytes: rest.into(), work });
            }
        }
        !row.gone.load(SeqCst)
    });
    from.leave();
}

/// One that is in its place.
struct Placed {
    kind: &'static str,
    /// As it was asked for, with what was left out.
    all: Vec<(&'static str, Json)>,
    on: Arc<AtomicBool>,
    port: Port,
    name: u64,
    /// The interval that it has now, and what it holds.
    held: Option<Held>,
    rows: Vec<Arc<Row<Vec<u8>>>>,
}

impl objects::Object for Placed {
    fn kind(&self) -> &str {
        self.kind
    }
    fn properties(&self) -> Vec<Property> {
        let kind = |v: &Json| match v {
            Json::Bool(_) => "bool",
            Json::Text(_) => "string",
            _ => "uint32",
        };
        self.all.iter().map(|(name, v)| Property::new(*name, kind(v))).chain([Property::new("status", "string")]).collect()
    }
    fn get(&self, name: &str) -> Result<Json, Fault> {
        if name == "status" {
            return Ok(if self.on.load(SeqCst) { "on" } else { "off" }.into());
        }
        self.all.iter().find(|p| p.0 == name).map(|p| p.1.clone()).ok_or_else(|| format!("Property '{}.{name}' not found", self.kind).into())
    }
    fn set(&self, name: &str, value: &Json) -> Result<(), Fault> {
        if name != "status" {
            return Err(format!("Property '{}.{name}' cannot be changed any more", self.kind).into());
        }
        self.on.store(status(value.text())?, SeqCst);
        if let Some((_, row)) = &self.held {
            // The interval begins again; and what it has goes out if it is off.
            row.bell.notify_all();
        }
        Ok(())
    }
}
impl Drop for Placed {
    fn drop(&mut self) {
        self.on.store(false, SeqCst);
        if let Some((_, row)) = &self.held {
            row.go();
            give(row, &self.port, self.name);
        }
        self.port.remove_filter(self.name);
        self.rows.iter().for_each(|r| r.go());
    }
}

fn status(text: Option<&str>) -> Result<bool, String> {
    match text {
        None | Some("on") => Ok(true),
        Some("off") => Ok(false),
        _ => Err("Invalid value for netfilter status, should be 'on' or 'off'".into()),
    }
}

/// Date of the clock of the machine: that of the host now, and since then what the machine has run.
fn date(time: impl Fn() -> u64 + Send + 'static) -> Box<dyn Fn() -> (u32, u32) + Send> {
    let (start, first) = (SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default(), time());
    Box::new(move || {
        let now = start + Duration::from_nanos(time().saturating_sub(first));
        // The format has 32 bits.
        (now.as_secs() as u32, now.subsec_micros())
    })
}

/// A character device for one of these only.
fn char_of(e: &Engine, name: &str, side: &str) -> Result<Arc<Char>, Fault> {
    let c = e.chars.get(name).ok_or_else(|| Fault::new("DeviceNotFound", format!("{side}Device '{name}' not found")))?;
    c.take()?;
    Ok(c)
}

/// Those that were taken, until all is right.
#[derive(Default)]
struct Taken(Vec<Arc<Char>>);
impl Drop for Taken {
    fn drop(&mut self) {
        self.0.iter().for_each(|c| c.leave());
    }
}

pub fn make(e: &Engine, kind: &str, a: &Object) -> Result<Arc<dyn objects::Object>, Fault> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let kind = *KINDS.iter().find(|k| **k == kind).ok_or("there is no such filter")?;
    let (id, netdev) = (text(a, "id"), text(a, "netdev"));
    let given = |name: &str| a.get(name).and_then(Json::text);
    if netdev.is_empty() {
        return Err("Parameter 'netdev' is required".into());
    }
    let port = e.nets.filtered(netdev)?;
    let on = Arc::new(AtomicBool::new(status(given("status"))?));
    let before = match given("insert") {
        None | Some("behind") => false,
        Some("before") => true,
        _ => return Err("Invalid value for netfilter insert, should be 'before' or 'behind'".into()),
    };
    let spot = match given("position") {
        None | Some("tail") => Spot::Last,
        Some("head") => Spot::First,
        Some(other) => {
            let other = other.strip_prefix("id=").ok_or("Parameter 'position' expects 'head', 'tail' or 'id=<id>'")?;
            let n = e.nets.filter(other, netdev)?;
            if before { Spot::Before(n) } else { Spot::Behind(n) }
        }
    };
    let only = match given("queue") {
        Some("tx") => Some(Way::Out),
        Some("rx") => Some(Way::In),
        _ => None,
    };
    let name = NEXT.fetch_add(1, SeqCst);
    let mut all: Vec<(&'static str, Json)> = vec![
        ("netdev", netdev.into()),
        ("queue", given("queue").unwrap_or("all").into()),
        ("position", given("position").unwrap_or("tail").into()),
        ("insert", given("insert").unwrap_or("behind").into()),
    ];
    let (mut held, mut rows, mut taken) = (None, Vec::new(), Taken::default());
    let with_head = yes(a, "vnet_hdr_support") == Some(true);
    let mut out = None;
    let mut enters = None;
    let inner: Box<dyn Filter> = match kind {
        "filter-replay" => Box::new(Pass),
        "filter-dump" => {
            let file = given("file").filter(|f| !f.is_empty()).ok_or("dump filter needs 'file' property set!")?;
            let most: u32 = whole(a, "maxlen").unwrap_or(65536);
            if most == 0 {
                return Err("Property 'filter-dump.maxlen' doesn't take value '0'".into());
            }
            all.extend([("file", file.into()), ("maxlen", most.into())]);
            Box::new(Dump::new(Path::new(file), most, date(e.time()))?)
        }
        "filter-buffer" => {
            let every: u32 = whole(a, "interval").unwrap_or(0);
            if every == 0 {
                return Err("Property 'filter-buffer.interval' requires a positive value".into());
            }
            all.push(("interval", every.into()));
            let row = Row::new();
            held = Some((Arc::new(AtomicU64::new(u64::from(every) * 1000)), row.clone()));
            Box::new(Hold(row))
        }
        _ => {
            let (to, from) = (given("outdev").filter(|n| !n.is_empty()), given("indev").filter(|n| !n.is_empty()));
            let takes = kind == "filter-redirector";
            if !takes && to.is_none() {
                return Err("filter-mirror parameter 'outdev' cannot be empty".into());
            }
            if to.is_none() && from.is_none() {
                return Err("filter redirector needs 'indev' or 'outdev' at least one property set".into());
            }
            if to == from {
                return Err("'indev' and 'outdev' could not be same for filter redirector".into());
            }
            if let Some(n) = from {
                let c = char_of(e, n, "IN ")?;
                taken.0.push(c.clone());
                enters = Some(c);
                all.push(("indev", n.into()));
            }
            if let Some(n) = to {
                let c = char_of(e, n, if takes { "OUT " } else { "" })?;
                taken.0.push(c.clone());
                out = Some(c);
                all.push(("outdev", n.into()));
            }
            all.push(("vnet_hdr_support", with_head.into()));
            match &out {
                Some(to) => {
                    let row = Row::new();
                    rows.push(row.clone());
                    Box::new(Copies { row, to: to.clone(), with_head, takes })
                }
                None => Box::new(Pass),
            }
        }
    };
    if !port.add_filter(name, Box::new(Gate { on: on.clone(), only, inner }), spot) {
        return Err("the filter beside which it was to be has just gone".into());
    }
    // From here on nothing fails.
    taken.0.clear();
    e.nets.add_filter(id, netdev, name);
    if let (Some(to), Some(row)) = (out, rows.first().cloned()) {
        let (reads, r) = (to.clone(), row.clone());
        // Nobody wants what comes from there, but whoever goes away is seen by reading.
        thread::spawn(move || read_away(&reads, &r));
        thread::spawn(move || {
            loop {
                let mut a = lock(&row.all);
                while a.0.is_empty() && !row.gone.load(SeqCst) {
                    a = row.bell.wait(a).unwrap_or_else(PoisonError::into_inner);
                }
                let Some(frame) = a.0.pop_front() else { return };
                a.1 -= frame.len();
                drop(a);
                // Whoever broke in the middle of one is found by whoever reads, and the next one begins with a whole one.
                let _ = to.put_all(&frame);
            }
        });
    }
    if let Some(from) = enters {
        let row = Row::new();
        rows.push(row.clone());
        let (port, on) = (port.clone(), on.clone());
        thread::spawn(move || {
            read(&from, &row, with_head, |packet| {
                if !on.load(SeqCst) {
                    return;
                }
                for way in [Way::Out, Way::In].into_iter().filter(|w| only.is_none_or(|o| o == *w)) {
                    // Here waiting is right: what is not read yet stays with whoever sends it.
                    while !port.go_on(name, way, &packet) && !row.gone.load(SeqCst) {
                        thread::sleep(Duration::from_millis(1));
                    }
                }
            });
        });
    }
    if let Some((every, row)) = held.clone() {
        let (port, on, time) = (port.clone(), on.clone(), e.time());
        thread::spawn(move || {
            let (mut next, mut was) = (time() + every.load(SeqCst), true);
            while !row.gone.load(SeqCst) {
                let (now, is) = (time(), on.load(SeqCst));
                if is && !was {
                    next = now + every.load(SeqCst);
                }
                was = is;
                if now >= next || !is {
                    give(&row, &port, name);
                    next = now + every.load(SeqCst);
                }
                // A machine that is stopped has a clock that does not go.
                let rest = Duration::from_nanos(next - now).clamp(Duration::from_micros(50), LOOK);
                let a = lock(&row.all);
                if !row.gone.load(SeqCst) {
                    drop(row.bell.wait_timeout(a, rest));
                }
            }
        });
    }
    Ok(Arc::new(Placed { kind, all, on, port, name, held, rows }))
}

fn read_away(from: &Char, row: &Row<Vec<u8>>) {
    from.each_while(|mut way, _| {
        let mut room = [0; 4096];
        while !row.gone.load(SeqCst) {
            if way.is_ready(LOOK * 10) && !matches!(way.read(&mut room), Ok(1..)) {
                break;
            }
        }
        !row.gone.load(SeqCst)
    });
    from.leave();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packets_with_their_lengths() {
        let bytes: Vec<u8> = (0..22).collect();
        let p = Packet { bytes: bytes[..].into(), work: oxhive_engine_base::Work::default() };
        let of = |head| {
            let mut all = Vec::new();
            frames(&p, head, |f| all.push(f));
            all
        };
        assert_eq!(of(false), [[&[0, 0, 0, 22][..], &bytes].concat()]);
        assert_eq!(of(true), [[&[0, 0, 0, 32, 0, 0, 0, 10][..], &[0; 10], &bytes].concat()]);
    }

    #[test]
    fn a_row_has_an_end() {
        let r = Row::new();
        assert!((0..KEPT).all(|n| r.put(n, 1)));
        assert!(!r.put(0, 1));
        let r = Row::new();
        assert!(r.put(0, KEPT_BYTES) && !r.put(1, 1));
        assert_eq!(r.lost.load(SeqCst), 1);
    }
}
