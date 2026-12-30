//! Looks at the mirror all the time and does what has to be done: lets go of a drive that failed, takes back one that was only away,
//! fills a new one, compares both now and then, and says in words what a person has to know.

use crate::array::{self, Array};
use crate::begin::{Began, began};
use crate::both::{self, KEPT, Report, Side, Way};
use crate::disk::{Disk, Places, Result};
use crate::half::{Half as Super, uuid};
use crate::other::{self, Need};
use crate::proto::*;
use oxhive_node::proto::Fault;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const STEP: Duration = Duration::from_secs(2);
/// How often what both start with is looked at, and how often it is read whole.
const LOOK: u64 = 3600;
const DEEP: u64 = 86_400;
/// How often both halves are compared.
const COMPARE: u64 = 30 * 86_400;
/// A drive that goes while it is used and comes back, more than once in this time, is not taken back by itself: a cable or the drive is failing.
/// One that was not there when the node started is another matter: somebody turned it off to look.
const AGAIN: u64 = 86_400;
/// Fewer times each second than this is the system that writes down what it does, and no machine.
const FEW: f64 = 8.0;
const QUIET: Duration = Duration::from_secs(20);

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// What a drive was, to say which one it is when it is no longer there.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Seen {
    id: String,
    model: String,
    serial: String,
    size: u64,
    place: String,
    /// Its partition to start with, by which the firmware knows it.
    start: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Job {
    change: Change,
    /// The half that it takes the place of, which still works.
    old: Option<String>,
    /// The half that it became.
    own: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Comparing {
    /// Where it goes, in sectors, and what was found until there in the parts before.
    at: u64,
    found: u64,
    /// And in this part, until the last time that it was written down.
    part: u64,
    running: bool,
    paused: bool,
    /// Making them the same, and not only looking.
    even: bool,
    last: Option<u64>,
    last_found: u64,
}

/// What has to be remembered after a restart.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Memory {
    since: u64,
    /// By the identity of its half.
    seen: BTreeMap<String, Seen>,
    /// The halves that the mirror should have.
    members: Vec<String>,
    gone: BTreeMap<String, u64>,
    again: BTreeMap<String, u64>,
    /// Those that failed while they were there, and which device it was.
    failed: BTreeMap<String, String>,
    /// Somebody said that they are not wanted.
    out: Vec<String>,
    job: Option<Job>,
    check: Comparing,
    fast: bool,
    deep: u64,
}

#[derive(Default)]
struct Cache {
    /// Names, sizes and order of arrival of every device: while it is the same, nothing came or went.
    sign: String,
    halves: Vec<(String, Super)>,
    others: Option<(Instant, Vec<Other>)>,
}

pub struct Keeper {
    places: Places,
    set: [u8; 16],
    memory: Mutex<Memory>,
    cache: Mutex<Cache>,
    /// Whoever changes the mirror.
    hands: Mutex<()>,
    began: Began,
    /// Those that were used since this service began.
    used: Mutex<BTreeSet<String>>,
    /// Somebody is reading or writing.
    wanted: AtomicBool,
    blinking: AtomicBool,
    /// What both start with has to be looked at now.
    look: AtomicBool,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn memory_at() -> PathBuf {
    Path::new(KEPT).join("memory.json")
}

/// `Example 980, serial number X, 1 TB (SATA port 1)`.
fn name_of(model: &str, serial: &str, size: u64, place: &str) -> String {
    let model = if model.is_empty() { "A drive of an unknown maker" } else { model };
    let serial = if serial.is_empty() { "not known" } else { serial };
    format!("{model}, serial number {serial}, {}{}", other::size(size), if place.is_empty() { String::new() } else { format!(" ({place})") })
}

fn long(secs: u64) -> String {
    match secs {
        0..=90 => "about a minute".into(),
        91..=5400 => format!("about {} minutes", secs.div_ceil(60)),
        _ => format!("about {} hours", secs.div_ceil(3600)),
    }
}

/// In words, from what is known.
fn says(s: &State) -> Vec<Said> {
    let mut out = vec![];
    let mut say = |what: &str, of: &str, grave, text: String| out.push(Said { what: what.into(), of: of.into(), grave, text });
    let who = |h: &Half| name_of(&h.model, &h.serial, h.size, &h.place);
    let filling = s.halves.iter().find(|h| h.how == How::Filling);
    if s.places > 1 && filling.is_none() && s.halves.iter().filter(|h| h.how == How::Good).count() < 2 {
        let gone: Vec<String> = s.halves.iter().filter(|h| h.how == How::Gone).map(who).collect();
        let which = if gone.is_empty() && s.halves.iter().any(|h| matches!(h.how, How::Apart | How::Old)) { "One of the two drives of the system is there, but it is not used".into() } else if gone.is_empty() { "One of the two drives of the system is not there".into() } else { format!("A drive of the system failed or is not there: {}", gone.join("; ")) };
        say("gone", "", Grave::Critical, format!("{which}. The node goes on with only one. If that one fails too, the node and the machines that are only on it are lost. {}", if gone.is_empty() { "Fill it again, or put another drive in its place" } else { "Put another drive in its place, or connect it again" }));
    }
    if let (Some(h), Some(w)) = (filling, &s.work) {
        let left = w.left.map_or(String::new(), |l| format!(", {} left", long(l)));
        say("filling", &h.serial, Grave::Note, format!("{} is being filled: {}%{left}. Until it ends, only the other drive has everything", who(h), w.done * 100 / w.of.max(1)));
    }
    for h in s.halves.iter().filter(|h| matches!(h.how, How::Good | How::Filling)) {
        if !h.start.is_empty() {
            say("start", &h.serial, Grave::Warning, format!("The node may not start from {}: {}", who(h), h.start.join("; ")));
        } else if h.entry == Some(false) {
            say("start", &h.serial, Grave::Warning, format!("The firmware of the server does not keep an entry to start from {}. It may still start from it by itself, or it may have to be chosen in its menu", who(h)));
        }
    }
    let used: Vec<&Half> = s.halves.iter().filter(|h| matches!(h.how, How::Good | How::Filling)).collect();
    // The kernel writes down the same places for all of them when nobody had what was in them.
    let nowhere = used.iter().map(|h| h.lost).min().unwrap_or(0);
    if nowhere > 0 {
        say("lost", "", Grave::Critical, format!("{nowhere} places of 512 bytes of the system could not be read from the only drive that had them. What was in them is lost, and reading it gives an error: look at the machines, and restore from a backup what is damaged"));
    }
    for h in used.iter().filter(|h| h.lost > nowhere) {
        say("weak", &h.serial, Grave::Warning, format!("{} places of 512 bytes of {} could not be written. What goes in them is only in the other drive: replace this one", h.lost - nowhere, who(h)));
    }
    for h in &s.halves {
        match h.how {
            How::Apart => say("apart", &h.serial, Grave::Critical, format!("The two drives of the system were used one without the other, so each one has things that the other does not. The node goes on with the one that was used last. {} is as it was, and nothing is written to it. If nothing of it is needed, put it in the mirror again: it will be erased", who(h))),
            How::Old => say("old", &h.serial, Grave::Warning, format!("{} is an old half of the mirror, and it is not used. Put it in the mirror again if it is good: it will be erased and filled", who(h))),
            _ => {}
        }
    }
    if s.check.found > 0 {
        say("differs", "", Grave::Warning, format!("The two drives of the system are not the same in {} places of 512 bytes. It can be harmless, from something that was no longer needed when it was written, or a drive that changes what it keeps. Look at the health of both, make them the same and compare them again", s.check.found));
    }
    if let Some(c) = s.change.as_ref().filter(|c| c.step == "stopped" && !s.safe) {
        say("stopped", "", Grave::Warning, format!("The change of a drive of the system did not end: {}", c.why));
    }
    out
}

impl Keeper {
    pub fn new(places: Places, set: [u8; 16]) -> Self {
        let mut memory: Memory = std::fs::read(memory_at()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        if memory.since == 0 {
            memory.since = now();
        }
        Self { places, set, memory: Mutex::new(memory), cache: Mutex::default(), hands: Mutex::new(()), began: began(), used: Mutex::default(), wanted: AtomicBool::new(true), blinking: AtomicBool::new(false), look: AtomicBool::new(false) }
    }

    /// Changes what is remembered, and writes it if it is something else.
    fn remember<T>(&self, change: impl FnOnce(&mut Memory) -> T) -> T {
        let mut m = lock(&self.memory);
        let before = m.clone();
        let out = change(&mut m);
        if *m != before && let Err(e) = both::put_file(&memory_at(), &serde_json::to_vec(&*m).unwrap_or_default()) {
            eprintln!("What is known of the mirror could not be written: {e}");
        }
        out
    }

    fn known(&self) -> Memory {
        lock(&self.memory).clone()
    }

    /// Every half that is in the node, read again only if a device came or went, or if `again`: reading wakes up a drive that sleeps.
    fn halves(&self, again: bool) -> Vec<(String, Super)> {
        let mut names: Vec<String> = std::fs::read_dir(self.places.sys.join("class/block")).into_iter().flatten().flatten().map(|e| {
            let read = |f: &str| crate::disk::text(e.path().join(f)).unwrap_or_default();
            format!("{} {} {}", e.file_name().to_string_lossy(), read("size"), read("diskseq"))
        }).collect();
        names.sort();
        let sign = names.join("\n");
        let mut c = lock(&self.cache);
        if again || c.sign != sign {
            *c = Cache { sign, halves: self.places.halves(&self.set), others: None };
        }
        c.halves.clone()
    }

    fn sides(&self) -> Vec<Side> {
        both::sides_of(&self.places, self.halves(false))
    }

    /// Which device it is this time: another one after it was taken out and put back, or after a restart.
    fn time_of(&self, part: &str) -> String {
        let disk = self.places.disk_of(part).unwrap_or_default();
        let read = |f: PathBuf| crate::disk::text(f).unwrap_or_default();
        format!("{} {}", read("/proc/sys/kernel/random/boot_id".into()), read(self.places.sys.join("block").join(disk).join("diskseq")))
    }

    fn others(&self, sides: &[Side]) -> (u64, Vec<Other>) {
        let Some(good) = sides.first() else { return (0, vec![]) };
        let need = other::need(&self.places, good);
        self.halves(false);
        if let Some((at, o)) = &lock(&self.cache).others
            && at.elapsed() < Duration::from_secs(300)
        {
            return (need.drive(), o.clone());
        }
        let ours: Vec<Disk> = sides.iter().map(|s| s.disk.clone()).collect();
        let all: Vec<Other> = self.places.disks().iter().filter(|d| !ours.iter().any(|o| o.name == d.name)).map(|d| other::look(&self.places, d, need, &self.set, &ours)).collect();
        lock(&self.cache).others = Some((Instant::now(), all.clone()));
        (need.drive(), all)
    }

    pub fn state(&self) -> Result<State> {
        let a = Array::now(&self.places).ok_or("the mirror of the system is not running")?;
        let (m, halves, sides, report, from) = (self.known(), self.halves(false), self.sides(), both::report(), both::started_from());
        let mut out = vec![];
        for s in &sides {
            let Some(member) = a.members.iter().find(|x| x.part == s.part) else { continue };
            let f = report.get(&s.own()).cloned().unwrap_or_default();
            out.push(Half {
                id: s.disk.id.clone(), name: Some(s.disk.name.clone()), model: s.disk.model.clone(), serial: s.disk.serial.clone(), size: s.disk.size, place: s.disk.place.clone(),
                how: if member.good { How::Good } else { How::Filling }, start: f.start, entry: f.entry, lost: member.lost, since: None, started: from.as_ref() == Some(&s.own()),
            });
        }
        let disks = self.places.disks();
        // Those that are there and are not used.
        for (part, h) in halves.iter().filter(|h| !sides.iter().any(|s| s.part == h.0)) {
            let Some(d) = self.places.disk_of(part).and_then(|n| disks.iter().find(|d| d.name == n)) else { continue };
            let own = uuid(&h.own);
            if m.job.as_ref().is_some_and(|j| j.change.ended.is_none() && j.change.id == d.id) || out.iter().any(|o: &Half| o.id == d.id) {
                continue;
            }
            let how = if h.whole() && !h.counts_on_all() { How::Apart } else if m.failed.get(&own) == Some(&self.time_of(part)) { How::Gone } else { How::Old };
            out.push(Half { id: d.id.clone(), name: Some(d.name.clone()), model: d.model.clone(), serial: d.serial.clone(), size: d.size, place: d.place.clone(), how, start: vec![], entry: None, lost: 0, since: m.gone.get(&own).copied(), started: false });
        }
        for (own, since) in &m.gone {
            let Some(s) = m.seen.get(own).filter(|s| !out.iter().any(|o| o.id == s.id)) else { continue };
            out.push(Half { id: s.id.clone(), name: None, model: s.model.clone(), serial: s.serial.clone(), size: s.size, place: s.place.clone(), how: How::Gone, start: vec![], entry: None, lost: 0, since: Some(*since), started: false });
        }
        let doing = match a.action.as_str() {
            "recover" | "reshape" => Some(Doing::Filling),
            "check" => Some(Doing::Comparing),
            "resync" | "repair" => Some(Doing::Evening),
            _ => None,
        };
        let work = doing.zip(a.done).map(|(doing, (done, of))| {
            let left = (of.saturating_sub(done) * 512).checked_div(a.speed);
            Work { doing, done: done * 512, of: of * 512, speed: a.speed, left, fast: m.fast }
        });
        let (least, others) = self.others(&sides);
        let right = |h: &&Half| h.how == How::Good && h.start.is_empty() && h.entry != Some(false) && h.lost == 0;
        let safe = a.places > 1 && out.iter().filter(right).count() > 1;
        let mut s = State {
            places: a.places, size: a.size, safe, halves: out, others, least, work, change: m.job.map(|j| j.change),
            check: Checked { last: m.check.last, found: m.check.last_found.max(m.check.found), paused: m.check.paused }, says: vec![],
        };
        s.says = says(&s);
        Ok(s)
    }

    // ---- What is asked ----

    pub fn answer(self: &Arc<Self>, ask: Ask) -> oxhive_node::proto::Result<serde_json::Value> {
        let no = |t: &str| Err(Fault::Refused(t.into()));
        let failed = |e: String| Fault::Failed(e);
        match ask {
            Ask::State {} => return serde_json::to_value(self.state().map_err(failed)?).map_err(|e| Fault::Failed(e.to_string())),
            Ask::Put { id, seal, words, old } => {
                let _hands = lock(&self.hands);
                if self.known().job.is_some_and(|j| j.change.ended.is_none()) {
                    return no("a drive is being changed already. Wait until it ends");
                }
                let (a, sides) = (Array::now(&self.places).ok_or_else(|| failed("the mirror of the system is not running".into()))?, self.sides());
                let Some(good) = sides.iter().find(|s| a.members.iter().any(|m| m.part == s.part && m.good)) else { return no("there is no good half to copy from") };
                let disks = self.places.disks();
                let Some(d) = disks.iter().find(|d| d.id == id) else { return no("that drive is no longer there. Look again") };
                if sides.iter().any(|s| s.disk.name == d.name) {
                    return no("that drive is of the mirror already");
                }
                let ours: Vec<Disk> = sides.iter().map(|s| s.disk.clone()).collect();
                let o = other::look(&self.places, d, other::need(&self.places, good), &self.set, &ours);
                if !o.refused.is_empty() {
                    return no(&format!("that drive cannot be used: {}", o.refused));
                }
                if o.seal != seal {
                    lock(&self.cache).others = None;
                    return no("that drive is not as it was shown: what is on it has changed. Look again");
                }
                if !other::accepted(&o, d, &words) {
                    return no("that is not what was asked for. Nothing was erased");
                }
                let old = match old {
                    None if a.places > 1 && sides.len() > 1 => return no("the mirror has its two drives. Say which one it takes the place of"),
                    None => None,
                    Some(old) => match sides.iter().find(|s| s.disk.id == old) {
                        Some(_) if a.places < 2 || sides.len() < 2 || a.good() < 2 => return no("only one drive has everything, so it cannot be changed yet. First let the other one be filled"),
                        Some(s) => Some(s.own()),
                        None => return no("the drive that it takes the place of is not one that the mirror uses now"),
                    },
                };
                let change = Change { id: d.id.clone(), model: d.model.clone(), serial: d.serial.clone(), step: "prepare".into(), why: "".into(), began: now(), ended: None };
                println!("{} is put in the mirror", name_of(&d.model, &d.serial, d.size, &d.place));
                self.remember(|m| m.job = Some(Job { change, old, own: None }));
                self.go_on();
            }
            Ask::Out { id } => {
                let _hands = lock(&self.hands);
                let (a, sides) = (Array::now(&self.places).ok_or_else(|| failed("the mirror of the system is not running".into()))?, self.sides());
                let Some(s) = sides.iter().find(|s| s.disk.id == id) else { return no("that drive is not one that the mirror uses now") };
                let member = a.members.iter().find(|m| m.part == s.part);
                if member.is_none_or(|m| m.good) && a.good() < 2 {
                    return no("it is the only drive that has everything. Without it nothing is left");
                }
                if self.known().job.is_some_and(|j| j.change.ended.is_none()) {
                    return no("a drive is being changed. Wait until it ends");
                }
                array::fail(&s.part).and_then(|()| array::remove(&s.part)).map_err(failed)?;
                println!("{} is no longer used, because somebody asked for it", name_of(&s.disk.model, &s.disk.serial, s.disk.size, &s.disk.place));
                let own = s.own();
                self.remember(|m| { m.gone.insert(own.clone(), now()); m.out.push(own); });
                self.halves(true);
                self.look.store(true, Ordering::SeqCst);
            }
            Ask::Check { on } => {
                let _hands = lock(&self.hands);
                let a = Array::now(&self.places).ok_or_else(|| failed("the mirror of the system is not running".into()))?;
                if on {
                    if a.good() < 2 {
                        return no("there is only one whole drive, and nothing to compare it with");
                    }
                    if a.action != "idle" {
                        return no("the mirror is doing something else. Wait until it ends");
                    }
                    self.compare(false).map_err(failed)?;
                } else if a.action == "check" {
                    self.remember(|m| (m.check.running, m.check.paused, m.check.found, m.check.part) = (false, true, m.check.found + a.differs, 0));
                    array::set(&self.places, "sync_action", "idle").map_err(failed)?;
                }
            }
            Ask::Even {} => {
                let _hands = lock(&self.hands);
                let a = Array::now(&self.places).ok_or_else(|| failed("the mirror of the system is not running".into()))?;
                if a.good() < 2 || a.action != "idle" {
                    return no("the mirror is not whole, or it is doing something else. Wait until it ends");
                }
                self.remember(|m| m.check.at = 0);
                self.compare(true).map_err(failed)?;
            }
            Ask::Pace { fast } => {
                self.remember(|m| m.fast = fast);
                self.pace();
            }
            Ask::Blink { id } => {
                let disks = self.places.disks();
                let Some(d) = disks.into_iter().find(|d| d.id == id) else { return no("that drive is not there") };
                if self.blinking.swap(true, Ordering::SeqCst) {
                    return no("another drive is blinking. Wait until it ends");
                }
                let me = self.clone();
                std::thread::spawn(move || {
                    me.blink(&d);
                    me.blinking.store(false, Ordering::SeqCst);
                });
            }
        }
        Ok(serde_json::Value::Null)
    }

    /// On and off, so that it is told apart from a drive that works.
    fn blink(&self, d: &Disk) {
        let light = self.places.sys.join("block").join(&d.name).join("device").canonicalize().ok().and_then(|real| {
            std::fs::read_dir(self.places.sys.join("class/enclosure")).ok()?.flatten().flat_map(|e| std::fs::read_dir(e.path()).into_iter().flatten().flatten()).map(|s| s.path()).find(|s| s.join("device").canonicalize().is_ok_and(|x| x == real))
        }).map(|s| s.join("locate"));
        let lit = light.as_ref().is_some_and(|l| std::fs::write(l, "1").is_ok());
        let (since, dev, mut at) = (Instant::now(), self.places.dev.join(&d.name), 0u64);
        while since.elapsed() < Duration::from_secs(30) {
            let on = Instant::now();
            while on.elapsed() < Duration::from_millis(700) {
                at = (at + 977 * (1 << 20)) % (d.size.saturating_sub(1 << 20).max(1)) / 4096 * 4096;
                let _ = crate::disk::direct(&dev, at, 1 << 18);
            }
            std::thread::sleep(Duration::from_millis(700));
        }
        if lit {
            let _ = light.map(|l| std::fs::write(l, "0"));
        }
    }

    // ---- What it does by itself ----

    fn pace(&self) {
        let Some(a) = Array::now(&self.places) else { return };
        let (sides, fast) = (self.sides(), lock(&self.memory).fast);
        let filling = !matches!(a.action.as_str(), "check" | "repair" | "idle") || a.members.iter().any(|m| !m.good && !m.failed);
        let (low, high) = array::how_fast(filling, fast, self.wanted.load(Ordering::SeqCst), sides.iter().any(|s| s.disk.rotates), a.size);
        if let Err(e) = array::pace(&self.places, low, high) {
            eprintln!("{e}");
        }
    }

    /// While something is copied or compared: slower as soon as somebody uses the drives, and quicker once nobody has for a while.
    fn feel(&self, felt: &mut (u64, Instant, Instant)) {
        let (n, at) = (array::asked(&self.places), Instant::now());
        let each = n.saturating_sub(felt.0) as f64 / at.duration_since(felt.1).as_secs_f64().max(0.1);
        let last = if each >= FEW { at } else { felt.2 };
        *felt = (n, at, last);
        let wanted = at.duration_since(last) < QUIET;
        if self.wanted.swap(wanted, Ordering::SeqCst) != wanted {
            self.pace();
        }
    }

    fn compare(&self, even: bool) -> Result<()> {
        let at = self.known().check.at;
        array::set(&self.places, "sync_max", "max")?;
        array::set(&self.places, "sync_min", &at.to_string())?;
        array::set(&self.places, "sync_action", if even { "repair" } else { "check" })?;
        println!("{} both drives{}", if even { "Making the same" } else { "Comparing" }, if at > 0 { ", from where it was left" } else { "" });
        self.remember(|m| {
            (m.check.running, m.check.paused, m.check.even) = (true, false, even);
            (m.check.found, m.check.part) = (if at == 0 { 0 } else { m.check.found + m.check.part }, 0);
        });
        self.pace();
        Ok(())
    }

    fn compared(&self, a: &Array) {
        let c = self.known().check;
        if !c.running {
            // Every so often, and never while something else is going on.
            let due = now().saturating_sub(c.last.unwrap_or(self.known().since)) > COMPARE;
            if due && !c.paused && a.good() > 1 && a.action == "idle" && self.known().job.is_none_or(|j| j.change.ended.is_some()) {
                let _hands = lock(&self.hands);
                if let Err(e) = self.compare(false) {
                    eprintln!("{e}");
                }
            }
            return;
        }
        if matches!(a.action.as_str(), "check" | "repair") {
            // Back to a place that is before any that was not looked at, and now and then, not to write all the time.
            let at = a.done.map_or(0, |d| d.0 / 2048 * 2048);
            if at >= c.at + (64 << 21) {
                self.remember(|m| (m.check.at, m.check.part) = (at, a.differs));
            }
            return;
        }
        if a.good() < 2 {
            self.remember(|m| (m.check.running, m.check.at) = (false, 0));
            return;
        }
        if a.action != "idle" {
            return;
        }
        // Idle: it ended, or the node was started again in the middle. Then the kernel knows of none.
        if !self.ended() {
            let _hands = lock(&self.hands);
            if let Err(e) = self.compare(c.even) {
                eprintln!("{e}");
            }
            return;
        }
        let found = c.found + a.differs;
        println!("Both drives were {}: {}", if c.even { "made the same" } else { "compared" }, if found == 0 { "there was no difference".into() } else { format!("{found} places were not the same") });
        self.remember(|m| m.check = Comparing { last: Some(now()), last_found: if c.even { 0 } else { found }, ..Comparing::default() });
        let _ = array::set(&self.places, "sync_min", "0");
        // That it is so now is only known by looking.
        if c.even {
            let _hands = lock(&self.hands);
            let _ = self.compare(false);
        }
    }

    fn ended(&self) -> bool {
        crate::disk::text(self.places.sys.join("block").join(array::NAME).join("md/last_sync_action")).is_some_and(|t| matches!(t.as_str(), "check" | "repair"))
    }

    fn see(&self, sides: &[Side]) {
        lock(&self.used).extend(sides.iter().map(Side::own));
        self.remember(|m| {
            for s in sides {
                let start = self.places.part_id(&s.disk, 2).unwrap_or_default();
                m.seen.insert(s.own(), Seen { id: s.disk.id.clone(), model: s.disk.model.clone(), serial: s.disk.serial.clone(), size: s.disk.size, place: s.disk.place.clone(), start });
                m.gone.remove(&s.own());
                if !m.members.contains(&s.own()) {
                    m.members.push(s.own());
                }
            }
        });
    }

    /// Lets go of what failed, and takes back what was only away.
    fn mend(&self, a: &Array) -> Result<bool> {
        let _hands = lock(&self.hands);
        let mut changed = false;
        let m = self.known();
        let own_of = |part: &str| self.halves(false).into_iter().find(|h| h.0 == part).map(|h| uuid(&h.1.own));
        // The one that another took the place of ends so, and that is no fault.
        let changed_for = m.job.filter(|j| j.change.ended.is_none()).and_then(|j| j.old);
        let bad: Vec<&array::Member> = a.members.iter().filter(|m| m.away || m.failed && (changed_for.is_none() || own_of(&m.part) != changed_for)).collect();
        if !bad.is_empty() {
            for m in bad {
                if let Some(own) = own_of(&m.part).filter(|_| !m.away) {
                    let time = self.time_of(&m.part);
                    self.remember(|k| k.failed.insert(own, time));
                }
                eprintln!("/dev/{} {}. The mirror goes on without it", m.part, if m.away { "is no longer there" } else { "failed" });
            }
            // Its last write may still be on its way.
            for _ in 0..10 {
                let _ = array::forget_gone();
                if Array::now(&self.places).is_none_or(|a| !a.members.iter().any(|m| m.away || m.failed && changed_for.is_none())) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(500));
            }
            changed = true;
        }
        let sides = self.sides();
        let here: Vec<String> = sides.iter().map(Side::own).collect();
        let m = self.known();
        if a.places > 1 && sides.len() < 2 {
            for own in m.members.iter().filter(|o| !here.contains(o) && !m.gone.contains_key(*o)) {
                self.remember(|m| m.gone.insert(own.clone(), now()));
            }
        }
        if changed {
            return Ok(true);
        }
        let changing = m.job.as_ref().is_some_and(|j| j.change.ended.is_none());
        if a.places < 2 || sides.len() > 1 || changing {
            return Ok(false);
        }
        for (part, h) in self.halves(false) {
            let own = uuid(&h.own);
            // Only one that never knew of a time alone, which nobody took out, and which does not come and go.
            let back = h.counts_on_all() && h.whole() && !here.contains(&own) && !self.began.apart.contains(&own) && !m.out.contains(&own) && m.failed.get(&own) != Some(&self.time_of(&part)) && (!lock(&self.used).contains(&own) || m.again.get(&own).is_none_or(|t| now().saturating_sub(*t) > AGAIN));
            if !back || m.members.len() > 1 && !m.members.contains(&own) {
                continue;
            }
            if lock(&self.used).contains(&own) {
                self.remember(|m| m.again.insert(own.clone(), now()));
            }
            println!("/dev/{part} was away, and it is brought up to date");
            // If the map of what changed is of no use, everything is copied again. What it has is only an old copy.
            let r = array::again(&part).or_else(|e| {
                println!("{e}. It is filled whole");
                other::forget(&part)?;
                array::add(&self.places, &part, None)
            });
            self.halves(true);
            if let Some(now_) = self.places.half(&part) {
                self.remember(|m| { m.gone.remove(&own); m.members.retain(|o| *o != own); m.members.push(uuid(&now_.own)); });
            }
            r?;
            return Ok(true);
        }
        Ok(false)
    }

    /// In a thread of its own: it takes hours.
    pub fn go_on(self: &Arc<Self>) {
        let me = self.clone();
        std::thread::spawn(move || {
            let r = me.change();
            me.remember(|m| if let Some(j) = &mut m.job {
                j.change.ended = Some(now());
                match &r {
                    Ok(()) => j.change.step = "done".into(),
                    Err(e) => (j.change.step, j.change.why) = ("stopped".into(), e.clone()),
                }
            });
            match r {
                Ok(()) => println!("The change of the drive ended: both have everything, and the node can start with any of them"),
                Err(e) => eprintln!("The change of the drive stopped: {e}"),
            }
            me.halves(true);
            me.look.store(true, Ordering::SeqCst);
        });
    }

    fn step(&self, step: &str) {
        self.remember(|m| if let Some(j) = &mut m.job { j.change.step = step.into() });
    }

    /// Each step can be begun again after a cut.
    fn change(&self) -> Result<()> {
        let job = self.known().job.ok_or("there is nothing to change")?;
        let disk = || self.places.disks().into_iter().find(|d| d.id == job.change.id).ok_or("the new drive is no longer there".to_string());
        let part_of = |own: &str| self.sides().into_iter().find(|s| s.own() == own);
        let own = match &job.own {
            Some(own) => own.clone(),
            None => {
                self.step("prepare");
                let d = disk()?;
                let sides = self.sides();
                // After a cut: it was put in, and there was no time to write it down.
                if let Some(s) = sides.iter().find(|s| s.disk.name == d.name) {
                    s.own()
                } else {
                    let good = sides.first().ok_or("there is no half to copy from")?;
                    if !self.places.used_by(&d).is_empty() {
                        return Err("the new drive is in use".into());
                    }
                    let need: Need = other::need(&self.places, good);
                    let part = other::prepare(&self.places, &d, need)?;
                    self.step("join");
                    let _hands = lock(&self.hands);
                    let old = job.old.as_ref().and_then(|o| part_of(o)).map(|s| s.part);
                    array::add(&self.places, &part.name, old.as_deref())?;
                    let own = self.places.half(&part.name).map(|h| uuid(&h.own)).ok_or("the new half does not say what it is")?;
                    let was: Vec<String> = sides.iter().map(Side::own).collect();
                    self.remember(|m| {
                        if let Some(j) = &mut m.job {
                            j.own = Some(own.clone());
                        }
                        m.members = was.iter().cloned().chain([own.clone()]).collect();
                    });
                    own
                }
            }
        };
        self.step("fill");
        self.halves(true);
        self.pace();
        array::patience(&self.places, &disk()?.name);
        // What it starts with goes first: it takes seconds, and if the node is cut now it can start from any of the two.
        both::look(&self.places, &self.set, Way { write: true, mark: true, ..Way::default() })?;
        let (mut still, mut unseen, mut part) = (0, 0, part_of(&own).map(|s| s.part));
        loop {
            let a = Array::now(&self.places).ok_or("the mirror is not running")?;
            // How it goes is asked to the kernel, that never stops knowing it. What the drive says of itself is only to find which one it is.
            if part.is_none() {
                self.halves(true);
                part = part_of(&own).map(|s| s.part);
            }
            let m = part.as_ref().and_then(|p| a.members.iter().find(|m| m.part == *p));
            match m {
                Some(m) if m.failed || m.away => return Err("the new drive failed while it was being filled".into()),
                Some(m) if m.good => break,
                None if unseen < 5 => unseen += 1,
                None => return Err("the new drive is no longer there".into()),
                Some(_) if a.action == "idle" => still += 1,
                Some(_) => still = 0,
            }
            if still > 60 {
                return Err("the new drive is not being filled. The messages of the kernel say why".into());
            }
            std::thread::sleep(STEP);
        }
        self.step("start");
        let m = self.known();
        // The one that was changed, whether it is still there or not.
        let left: Vec<String> = m.seen.keys().filter(|o| **o != own && !self.sides().iter().any(|s| s.own() == **o) || Some(*o) == job.old.as_ref()).cloned().collect();
        if let Some(old) = &job.old {
            let _hands = lock(&self.hands);
            let part = self.places.halves(&self.set).into_iter().find(|h| uuid(&h.1.own) == *old).map(|h| h.0);
            if let Some(part) = part {
                if Array::now(&self.places).is_some_and(|a| a.members.iter().any(|m| m.part == part)) {
                    array::remove(&part)?;
                }
                other::forget(&part)?;
            }
        }
        let gone: Vec<String> = left.iter().filter_map(|o| m.seen.get(o)).map(|s| s.start.clone()).filter(|s| !s.is_empty()).collect();
        let r: Report = both::look(&self.places, &self.set, Way { write: true, deep: true, mark: true, gone: &gone })?;
        let good: Vec<String> = self.sides().iter().map(Side::own).collect();
        self.remember(|m| {
            m.members = good.clone();
            m.seen.retain(|o, _| good.contains(o));
            m.gone.clear();
            m.failed.clear();
            m.out.clear();
            m.fast = false;
        });
        self.pace();
        match r.get(&own) {
            Some(f) if f.start.is_empty() => Ok(()),
            Some(f) => Err(format!("it has everything of the mirror, but the node may not start from it: {}", f.start.join("; "))),
            None => Err("it was not found when what it starts with was looked at".into()),
        }
    }

    pub fn run(self: Arc<Self>) {
        if self.known().job.is_some_and(|j| j.change.ended.is_none()) {
            println!("The change of a drive goes on");
            self.go_on();
        }
        let (mut looked, mut first, mut were) = (0, true, String::new());
        let mut felt = (array::asked(&self.places), Instant::now(), Instant::now());
        loop {
            if let Some(a) = Array::now(&self.places) {
                match self.mend(&a) {
                    Ok(true) => { self.halves(true); self.look.store(true, Ordering::SeqCst); self.pace(); }
                    Ok(false) => {}
                    Err(e) => eprintln!("{e}"),
                }
                self.compared(&a);
                self.feel(&mut felt);
                let sides = self.sides();
                let are = sides.iter().map(|s| s.own() + &s.disk.name).collect::<Vec<_>>().join(" ");
                if are != were {
                    self.see(&sides);
                    sides.iter().for_each(|s| array::patience(&self.places, &s.disk.name));
                    self.pace();
                    were = are;
                }
                let asked = self.look.swap(false, Ordering::SeqCst);
                if first || asked || now().saturating_sub(looked) >= LOOK {
                    let deep = now().saturating_sub(self.known().deep) >= DEEP;
                    match both::look(&self.places, &self.set, Way { write: true, deep, mark: first || asked, ..Way::default() }) {
                        Ok(_) if deep => self.remember(|m| m.deep = now()),
                        Ok(_) => {}
                        Err(e) => eprintln!("What the drives start with: {e}"),
                    }
                    (looked, first) = (now(), false);
                }
            }
            std::thread::sleep(STEP);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn half(how: How, serial: &str) -> Half {
        Half { id: serial.into(), name: Some("sda".into()), model: "Example 980".into(), serial: serial.into(), size: 1_000_204_886_016, place: "SATA port 2".into(), how, start: vec![], entry: Some(true), lost: 0, since: None, started: false }
    }

    fn state(places: u32, halves: Vec<Half>) -> State {
        State { places, size: 0, safe: false, halves, others: vec![], least: 0, work: None, change: None, check: Checked::default(), says: vec![] }
    }

    #[test]
    fn it_says_which_drive_and_what_to_do() {
        let whats = |s: &State| says(s).into_iter().map(|s| (s.what, s.grave)).collect::<Vec<_>>();
        assert!(says(&state(1, vec![half(How::Good, "A1")])).is_empty(), "with one drive there is no mirror to speak of");
        assert!(says(&state(2, vec![half(How::Good, "A1"), half(How::Good, "B2")])).is_empty());
        let s = state(2, vec![half(How::Good, "A1"), half(How::Gone, "B2")]);
        assert_eq!(whats(&s), [("gone".into(), Grave::Critical)]);
        let t = &says(&s)[0].text;
        assert!(t.contains("Example 980, serial number B2, 1 TB (SATA port 2)") && !t.contains("A1"), "{t}");
        let mut s = state(2, vec![half(How::Good, "A1"), half(How::Filling, "C3")]);
        s.work = Some(Work { doing: Doing::Filling, done: 25, of: 100, speed: 1, left: Some(7200), fast: false });
        assert_eq!(whats(&s), [("filling".into(), Grave::Note)]);
        assert!(says(&s)[0].text.contains("25%, about 2 hours left"));
        let mut b = half(How::Good, "B2");
        (b.entry, b.lost) = (Some(false), 8);
        let mut s = state(2, vec![half(How::Good, "A1"), b]);
        s.check.found = 128;
        assert_eq!(whats(&s).into_iter().map(|w| w.0).collect::<Vec<_>>(), ["start", "weak", "differs"]);
        // Nobody had it.
        s.halves[0].lost = 8;
        assert_eq!(whats(&s).into_iter().map(|w| w.0).collect::<Vec<_>>(), ["start", "lost", "differs"]);
        assert_eq!(whats(&state(2, vec![half(How::Good, "A1"), half(How::Apart, "B2")])), [("gone".into(), Grave::Critical), ("apart".into(), Grave::Critical)]);
    }

    #[test]
    fn what_was_remembered_by_an_older_one_is_understood() {
        let m: Memory = serde_json::from_str(r#"{"since":5,"another":1}"#).unwrap();
        assert_eq!((m.since, m.fast), (5, false));
        assert_eq!(crate::half::uuid(&[0; 16]).len(), 35);
    }
}
