// Spec: docs/engine-specs/migration.md
//! The drives of a machine that goes to another computer, or that comes from one.
//!
//! One program has them at a time. The one that sends closes all of them, whole, before it says that it lets go of the machine; the one that receives had only looked at what they are, and opens them when it hears that:
//! locked first, and then read from the drive. If something fails, the one that let go of them opens them again before the machine goes on there. Their bitmaps are in memory, so they go beside.
use super::{Drive, Drives, busy, is_node, same};
use oxhive_blocks::Result as Done;
use oxhive_blocks::away::{Asked, Away, Disks, How, Refused};
use oxhive_blocks::door::Leave;
use oxhive_blocks::file::Access;
use oxhive_blocks::jobs::{Bits, Noted};
use oxhive_blocks::node::Node;
use oxhive_blocks::open::{Names, Want, from_options, open, open_with};
use oxhive_blocks::options::{Flat, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// Where the drives are.
#[derive(Default)]
pub(super) enum Where {
    #[default]
    Here,
    /// Another program has them, or had them: they are opened when the machine is here. And the bitmaps that came for them.
    Waits(Away, Vec<Marks>),
    /// It was let go of them.
    Gone(Away),
    /// Somebody is taking them, or letting go of them.
    Between,
}

/// Without a storage that both computers see, the one that receives gives its disk by NBD, and the other one writes a copy there before it lets go of the machine.
#[derive(Default)]
pub(super) enum Early {
    #[default]
    No,
    /// It is open, locked, and so many write in it.
    Open(Arc<dyn Node>, u32),
    /// The last one has gone, and what it wrote is being kept.
    Closing,
    /// What it wrote may not be there.
    Lost(String),
}
/// How long the last requests are waited for. What the drive takes to keep it all is not cut short.
const LAST: Duration = Duration::from_secs(30);

/// A bitmap that goes to another computer.
#[derive(Debug, PartialEq)]
pub(super) struct Marks {
    /// The name of the `-drive`, or of the node if none has it.
    drive: String,
    name: String,
    on: bool,
    bits: Bits,
}

/// A drive for something that is not a [`oxhive_engine_disk::Disk`]: it may be another node after the machine went and came back.
pub type Seat = Arc<Mutex<Arc<dyn Node>>>;
pub fn seat(node: Arc<dyn Node>) -> Seat {
    Arc::new(Mutex::new(node))
}
pub fn of_seat(seat: &Seat) -> Arc<dyn Node> {
    seat.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

/// With what one of them was opened.
pub(super) type Opened = (How, Want);

const ELSEWHERE: &str = "another computer has the drives of this machine, or may have them";

fn open_it(how: &How, want: &Want) -> Done<Arc<dyn Node>> {
    match how {
        How::Name(name) => open(name, want),
        How::With(name, more) => open_with(name, more.clone(), want),
        How::Options(o) => from_options(o.clone(), want),
    }
}

/// Those that were opened by themselves: a `-drive` has the node of another one.
fn owners(all: &[Drive]) -> Vec<(&Drive, &Arc<dyn Node>)> {
    all.iter().filter(|d| d.is.is_none()).filter_map(|d| Some((d, d.node.as_ref()?))).collect()
}

/// `over`, and what those are over.
fn all_below(all: &[Drive], over: &[String]) -> Vec<String> {
    let mut found = over.to_vec();
    let mut n = 0;
    while let Some(id) = found.get(n).cloned() {
        n += 1;
        for below in all.iter().filter(|d| d.id == id).flat_map(|d| &d.over) {
            if !found.contains(below) {
                found.push(below.clone());
            }
        }
    }
    found
}

/// What opens one as it is now, and the names of those that it needs. What is behind it may be another than when it was opened.
fn as_it_is(d: &Drive, node: &Arc<dyn Node>, owners: &[(&Drive, &Arc<dyn Node>)]) -> Done<(Opened, Vec<String>)> {
    let again = node.again().options;
    let (how, mut want) = match &d.how {
        Some((how, want)) => (how.clone(), want.clone()),
        None => {
            let access = Access { unmap: true, cache: d.cache, said: true, ..Access::default() };
            (How::Options(Flat::of_tree(&again)?), Want { access, backing: true, data: true, ..Want::default() })
        }
    };
    want.access.write = node.writable();
    let mut needs = d.over.clone();
    if again.get("driver").and_then(Value::text) != Some("qcow2") {
        return Ok(((how, want), needs));
    }
    let (name, mut more) = match how {
        How::Name(name) => (Some(name), Flat::new()),
        How::With(name, more) => (Some(name), more),
        How::Options(o) => (None, o),
    };
    if !want.backing {
        // It was opened without what is behind it, and was given it later, or never.
        want.backing = true;
        if node.backing().is_none() {
            more.set("backing", Value::Null);
        }
    }
    let said = more.iter().find(|(k, _)| *k == "backing").map(|(_, v)| v.clone());
    let behind = node.backing();
    if let Some((o, _)) = behind.as_ref().and_then(|b| owners.iter().find(|(o, _)| is_node(o, b))) {
        more.child("backing")?;
        more.set("backing", o.id.as_str());
        // Those that it was opened over and are not behind it any more are of nobody, or of others.
        needs.retain(|n| said.as_ref().and_then(Value::text) != Some(n.as_str()));
        needs.push(o.id.clone());
    } else if let Some(was) = said
        && (behind.is_some() || was != Value::Null)
    {
        // It was another one then, and the image says which one it is now.
        more.child("backing")?;
        needs.retain(|n| was.text() != Some(n.as_str()));
    }
    needs.sort();
    needs.dedup();
    Ok(((name.map_or_else(|| How::Options(more.clone()), |name| How::With(name, more.clone())), want), needs))
}

/// What opens all of them as they are now, each one after those that it is over.
fn as_they_are(all: &[Drive]) -> Result<Vec<(Asked, Arc<dyn Node>)>, String> {
    let owners = owners(all);
    let mut left = Vec::new();
    for (d, node) in &owners {
        if matches!(node.format(), "copy-before-write" | "snapshot-access") {
            return Err(format!("the drive {} keeps a moment of another one, and that does not go to another computer", d.id));
        }
        let ((how, want), needs) = as_it_is(d, node, &owners).map_err(|e| format!("the drive {}: {e}", d.id))?;
        if let Some(name) = needs.iter().find(|n| !owners.iter().any(|(o, _)| o.id == **n)) {
            return Err(format!("the drive {} is over '{name}', that is not the name of a node: it could not be opened again", d.id));
        }
        left.push((Asked { id: d.id.clone(), how, want }, (*node).clone(), needs));
    }
    let mut sorted: Vec<(Asked, Arc<dyn Node>)> = Vec::new();
    while !left.is_empty() {
        let at = left.iter().position(|(_, _, needs)| needs.iter().all(|n| sorted.iter().any(|(a, _)| a.id == *n))).ok_or("the drives are over each other")?;
        let (asked, node, _) = left.remove(at);
        sorted.push((asked, node));
    }
    Ok(sorted)
}

impl Drives {
    fn place(&self) -> MutexGuard<'_, Where> {
        self.3.lock().unwrap_or_else(PoisonError::into_inner)
    }
    /// The machine comes from another program: from here on they are only looked at. It is said before the first one is opened.
    pub fn will_wait(&self) {
        let mut place = self.place();
        if matches!(*place, Where::Here) {
            *place = Where::Waits(Away::default(), Vec::new());
        }
    }
    pub(super) fn are_here(&self) -> bool {
        matches!(*self.place(), Where::Here)
    }
    /// For whoever changes something in them.
    pub fn must_be_here(&self) -> Result<(), String> {
        if self.are_here() { Ok(()) } else { Err(ELSEWHERE.into()) }
    }
    /// It is not of the machine any more. True if it is not here, and there is nothing to close.
    pub(super) fn forget(&self, id: &str) -> bool {
        match &mut *self.place() {
            Where::Here => false,
            Where::Waits(away, _) | Where::Gone(away) => {
                away.remove(id);
                true
            }
            Where::Between => true,
        }
    }

    /// Opens one, or looks at what it is if the machine is still in another place. `over`: the names that its options say.
    pub(super) fn open_one(&self, all: &[Drive], id: &str, opened: &Opened, over: &[String]) -> Result<Arc<dyn Node>, String> {
        let (how, want) = opened;
        match &mut *self.place() {
            Where::Waits(away, _) => {
                let asked = Asked { id: id.into(), how: how.clone(), want: want.clone() };
                return away.add(asked, &all_below(all, over)).map_err(|e| e.to_string());
            }
            Where::Here => {}
            Where::Gone(_) | Where::Between => return Err(ELSEWHERE.into()),
        }
        open_it(how, want).map(Noted::over).map_err(|e| e.to_string())
    }
    /// One that is only read, open also if the machine is not here yet.
    pub(super) fn to_read(&self, all: &[Drive], id: &str) -> Result<Arc<dyn Node>, String> {
        let d = all.iter().find(|d| d.id == id).ok_or("it is gone")?;
        let Some((how, want)) = &d.how else { return d.node.clone().ok_or_else(|| "it is empty".into()) };
        // None is over itself: each one was opened after those that it is over.
        let below = d.over.iter().map(|n| Ok((n.clone(), self.to_read(all, n)?))).collect::<Result<HashMap<_, _>, String>>()?;
        let access = Access { write: false, ..want.access };
        open_it(how, &Want { access, names: Arc::new(Names(below)), ..want.clone() }).map_err(|e| e.to_string())
    }

    /// For somebody outside while the machine is not here: to write, it is opened as it will be, with its lock.
    pub(super) fn share_early(&self, all: &mut [Drive], id: &str, write: bool) -> Result<Arc<dyn Node>, String> {
        if !matches!(&*self.place(), Where::Waits(..)) {
            return Err(ELSEWHERE.into());
        }
        let d = all.iter().find(|d| d.id == id).ok_or_else(|| format!("Failed to find node with node-name='{id}'"))?;
        let id = d.is.clone().unwrap_or_else(|| d.id.clone());
        if !write {
            return self.to_read(all, &id);
        }
        let at = all.iter().position(|d| d.id == id).ok_or("it is gone")?;
        let (node, many) = match &all[at].early {
            Early::Open(node, many) => (node.clone(), *many),
            Early::Closing => return Err(format!("Node '{id}' is busy: what somebody else wrote is being kept")),
            // Whoever begins anew writes all of it.
            Early::No | Early::Lost(_) => {
                if !all[at].how.as_ref().is_some_and(|(_, want)| want.access.write) {
                    return Err("Cannot export read-only node as writable".into());
                }
                (Self::to_use(all, &id)?, 0)
            }
        };
        all[at].early = Early::Open(node.clone(), many + 1);
        Ok(node)
    }
    /// As it was asked for, with those that it is over.
    fn to_use(all: &[Drive], id: &str) -> Result<Arc<dyn Node>, String> {
        let d = all.iter().find(|d| d.id == id).ok_or("it is gone")?;
        let (how, want) = d.how.as_ref().ok_or("it is empty")?;
        let below = d.over.iter().map(|n| Ok((n.clone(), Self::to_use(all, n)?))).collect::<Result<HashMap<_, _>, String>>()?;
        let access = Access { fresh: true, ..want.access };
        open_it(how, &Want { access, names: Arc::new(Names(below)), ..want.clone() }).map(Noted::over).map_err(|e| e.to_string())
    }
    /// True if there is nothing else to do. When the last one that writes has gone it is closed, and it can be opened by whoever gets the machine.
    pub(super) fn unshare_early(&self, id: &str, write: bool) -> bool {
        if self.are_here() {
            return false;
        }
        let (id, node) = {
            let mut all = self.all();
            let Some(id) = all.iter().find(|d| d.id == id).map(|d| d.is.clone().unwrap_or_else(|| d.id.clone())) else { return true };
            let Some(d) = all.iter_mut().find(|d| d.id == id && write) else { return true };
            let Early::Open(node, many) = &mut d.early else { return true };
            *many -= 1;
            if *many > 0 {
                return true;
            }
            let node = node.clone();
            d.early = Early::Closing;
            (id, node)
        };
        // Without the lock: a slow drive does not keep the others from being asked.
        let until = Instant::now() + LAST;
        let kept = node.let_go(Leave::Shut(until)).and_then(|()| node.let_go(Leave::Wait(until)));
        let done = kept.and(node.let_go(Leave::Go));
        if let Some(d) = self.all().iter_mut().find(|d| d.id == id) {
            d.early = done.map_or_else(|e| Early::Lost(e.to_string()), |()| Early::No);
        }
        true
    }
    /// The disks are whole, for who opens them now.
    fn nobody_early(&self) -> Result<(), String> {
        self.all().iter().try_for_each(|d| match &d.early {
            Early::No => Ok(()),
            Early::Open(..) | Early::Closing => Err(format!("the drives cannot be taken: somebody else still writes in the drive {}", d.id)),
            Early::Lost(why) => Err(format!("the drives cannot be taken: what was written in the drive {} could not be kept: {why}", d.id)),
        })
    }

    /// Why they cannot go to another computer, if they cannot. `now`: the machine is stopped, and nobody else may be using them.
    pub fn may_go(&self, now: bool) -> Result<(), String> {
        if !self.are_here() {
            // Whoever goes asks for that apart.
            return Ok(());
        }
        let all = self.all();
        if now {
            for d in all.iter() {
                if d.busy.is_some() {
                    return Err(format!("the drive {}: {}", d.id, busy(d)));
                }
                if d.front.is_some() || d.shared[0] > 0 {
                    return Err(format!("the drive {} is in use by somebody else than the machine", d.id));
                }
            }
        }
        as_they_are(&all).map(|_| ())
    }
    /// All that was written is in them, and another program can take them. With the devices held. If one cannot, none goes, and the machine can go on here.
    pub fn go_away(&self, most: Duration) -> Result<(), String> {
        self.must_be_here()?;
        self.may_go(true)?;
        let disks = as_they_are(&self.all())?;
        if disks.is_empty() {
            return Ok(());
        }
        *self.place() = Where::Between;
        let (place, done) = match Away::let_go(disks, most) {
            Ok(away) => (Where::Gone(away), Ok(())),
            Err(Refused::Here(why, disks)) => {
                self.install(disks, &[]);
                (Where::Here, Err(format!("the drives do not go: {why}")))
            }
            Err(Refused::Lost(why, away)) => (Where::Gone(away), Err(format!("the drives do not go, and are not here either: {why}"))),
        };
        *self.place() = place;
        done
    }
    /// They are opened, if they were not. It can be asked again after an error, and then none is open.
    pub fn come_back(&self) -> Result<(), String> {
        self.nobody_early()?;
        let was = {
            let mut place = self.place();
            match std::mem::replace(&mut *place, Where::Between) {
                Where::Here => {
                    *place = Where::Here;
                    return Ok(());
                }
                Where::Between => return Err("somebody is taking the drives already".into()),
                was => was,
            }
        };
        let taken = match &was {
            Where::Waits(away, marks) => away.take().map(|disks| self.install(disks, marks)),
            Where::Gone(away) => away.take().map(|disks| self.install(disks, &[])),
            _ => Ok(()),
        };
        *self.place() = if taken.is_ok() { Where::Here } else { was };
        taken.map_err(|e| format!("the drives cannot be taken: {e}"))
    }
    /// Each one has this other node, with the bitmaps of the one before, and whoever used that one uses this. No guest sees it: it is the same disk.
    fn install(&self, disks: Disks, marks: &[Marks]) {
        let new: HashMap<String, Arc<dyn Node>> = disks.into_iter().collect();
        let mut all = self.all();
        for d in all.iter().filter(|d| d.is.is_none()) {
            if let (Some(old), Some(node)) = (&d.node, new.get(&d.id))
                && !same(old, node)
                && let (Some(from), Some(to)) = (old.notes(), node.notes())
            {
                // It is new, and has none: there is room for all.
                from.all().into_iter().for_each(|b| drop(to.put(b)));
            }
        }
        for m in marks {
            let its = all.iter().find(|d| d.id == m.drive).and_then(|d| new.get(d.is.as_ref().unwrap_or(&d.id)));
            let done = its.and_then(|n| n.notes()).map(|n| {
                n.add(&m.name, m.bits.len(), m.bits.unit(), m.on)?;
                n.find(&m.name).iter().for_each(|b| b.track.add(&m.bits));
                Ok::<_, oxhive_blocks::Error>(())
            });
            if !matches!(done, Some(Ok(()))) {
                crate::told::tell!("the drive {} is here without its bitmap '{}'", m.drive, m.name);
            }
        }
        for d in all.iter_mut().filter(|d| d.node.is_some()) {
            let Some(node) = new.get(d.is.as_ref().unwrap_or(&d.id)) else { continue };
            d.node = Some(node.clone());
            if let Some(seat) = &d.seat {
                *seat.lock().unwrap_or_else(PoisonError::into_inner) = node.clone();
            }
            let seen = d.seen();
            if let Some(disk) = &d.disk {
                disk.turned(seen);
            }
        }
    }

    /// For whoever decides in which computer the machine goes on: the drives that are written and that no lock, or none that is known, keeps from being open in both.
    pub fn may_be_in_both(&self) -> String {
        let all = self.all();
        let place = self.place();
        let (Where::Waits(away, _) | Where::Gone(away)) = &*place else { return String::new() };
        let written = |id: &str| all.iter().any(|d| d.id == id && d.how.as_ref().is_none_or(|(_, want)| want.access.write));
        let name = |id: &str| all.iter().find(|d| d.is.as_deref() == Some(id)).map_or(id, |d| &d.id).to_string();
        let names: Vec<_> = away.locks_reach().filter(|(id, reach)| *reach != Some(true) && written(id)).map(|(id, _)| name(id)).collect();
        if names.is_empty() { String::new() } else { format!(". Say it in one computer only: nothing is known to keep both out of the drive {}", names.join(" nor of the drive ")) }
    }

    /// The bitmaps that are here, for the other computer. What was written while a work used one is in it.
    pub fn marks(&self) -> Vec<u8> {
        let all = self.all();
        let mut out = Vec::new();
        for (d, node) in owners(&all) {
            // The other program knows it by the name that a person gave it.
            let drive = all.iter().find(|o| o.is.as_ref() == Some(&d.id)).map_or(&d.id, |o| &o.id);
            for b in node.notes().map(|n| n.all()).unwrap_or_default() {
                Marks { drive: drive.clone(), name: b.name.clone(), on: b.is_on(), bits: b.track.now() }.write(&mut out);
            }
        }
        out
    }
    /// Those of the other computer, looked at here: they are put when the drives are open.
    pub fn marks_came(&self, bytes: &[u8]) -> Result<(), String> {
        let mut left = bytes;
        let mut came: Vec<Marks> = Vec::new();
        while !left.is_empty() {
            let one = Marks::read(&mut left, |drive| self.node(drive).map(|n| n.len()))?;
            if came.iter().any(|o| (&o.drive, &o.name) == (&one.drive, &one.name)) {
                return Err(format!("the bitmap {:?} of the drive {:?} came twice", one.name, one.drive));
            }
            came.push(one);
        }
        match &mut *self.place() {
            Where::Waits(_, marks) => *marks = came,
            _ if came.is_empty() => {}
            _ => return Err("there came bitmaps for drives that are open already".into()),
        }
        Ok(())
    }
}

/// The longest name that a bitmap has.
const NAME: usize = 1023;
impl Marks {
    fn write(&self, out: &mut Vec<u8>) {
        for name in [&self.drive, &self.name] {
            out.extend((name.len() as u32).to_le_bytes());
            out.extend(name.as_bytes());
        }
        out.push(self.on.into());
        for n in [self.bits.len(), self.bits.unit()].iter().chain(self.bits.words()) {
            out.extend(n.to_le_bytes());
        }
    }
    /// `is`: how long the drive with that name is here. Nothing of what is said is believed before it is looked at.
    fn read(from: &mut &[u8], is: impl Fn(&str) -> Option<u64>) -> Result<Marks, String> {
        const CUT: &str = "what came of the bitmaps is cut";
        fn some<'a>(from: &mut &'a [u8], len: usize) -> Result<&'a [u8], String> {
            let (one, rest) = from.split_at_checked(len).ok_or(CUT)?;
            *from = rest;
            Ok(one)
        }
        fn number(from: &mut &[u8]) -> Result<u64, String> {
            some(from, 8)?.try_into().map(u64::from_le_bytes).map_err(|_| CUT.into())
        }
        let mut name = || -> Result<String, String> {
            let len = some(from, 4)?.try_into().map(u32::from_le_bytes).map_err(|_| CUT)? as usize;
            if len > NAME {
                return Err("a bitmap came with a name that is too long".into());
            }
            String::from_utf8(some(from, len)?.to_vec()).map_err(|_| "a bitmap came with a name that is no text".into())
        };
        let (drive, name) = (name()?, name()?);
        let on = match some(from, 1)? {
            [0] => false,
            [1] => true,
            _ => return Err(CUT.into()),
        };
        let [len, unit] = [number(from)?, number(from)?];
        let bad = |why: &str| Err(format!("the bitmap {name:?} of the drive {drive:?} came, and {why}"));
        match is(&drive) {
            None => return bad("there is no such drive here"),
            Some(here) if here != len => return bad(&format!("it is of a disk of {len} bytes, and here it has {here}")),
            _ => {}
        }
        if name.is_empty() || !unit.is_power_of_two() || unit < 512 {
            return bad("what it says of itself cannot be");
        }
        // No memory is taken for what did not come.
        let words = usize::try_from(len.div_ceil(unit).div_ceil(64)).ok().and_then(|n| n.checked_mul(8)).ok_or(CUT)?;
        let words: Vec<u64> = some(from, words)?.as_chunks().0.iter().map(|w| u64::from_le_bytes(*w)).collect();
        let mut bits = Bits::new(len, unit).map_err(|e| e.to_string())?;
        if !bits.put(&words) {
            return bad("it speaks of what is outside of the disk");
        }
        Ok(Marks { drive, name, on, bits })
    }
}

#[cfg(test)]
mod tests;
