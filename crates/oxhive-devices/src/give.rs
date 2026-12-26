//! Takes a device from the node, hands it over open, and gives it back when nobody has it.
//!
//! Who has it is not written down anywhere: it goes with a lock that belongs to what is open, and
//! the kernel takes the lock away when the last one that has it closes it or dies. What is written,
//! before anything is touched, is what the node did with it, to put it back also after a restart.
//!
//! A card cannot be handed over open: QEMU opens it by its name. So its group lets it do it, the kernel
//! allows only one at a time, and the lock is only for the time until QEMU has it.

use crate::pci::{self, Card, DRIVER};
use crate::proto::{Bus, Device, Fault, Given, Id, Result};
use crate::usb::{self, Places, Plugged};
use rustix::fs::{FlockOperation, flock};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// The node looks at what comes back, with programs that have it open for a moment (udev, multipath).
const CALM: Duration = Duration::from_secs(4);

/// A device that was taken from the node.
#[derive(Debug, Serialize, Deserialize)]
struct Taken {
    name: String,
    /// For a person: udev is learning it again when it comes back.
    #[serde(default)]
    title: String,
    number: String,
    /// The node had a driver in some part of it.
    #[serde(default)]
    used: bool,
    /// Only of a card: its functions, with the driver that each one had.
    #[serde(default)]
    parts: Vec<(String, Option<String>)>,
    /// No machine has the card, but the node does not get it back until it restarts.
    #[serde(default)]
    kept: bool,
}

pub struct Giver {
    at: Places,
    /// Outlives this program, and not the node.
    notes: PathBuf,
    /// The group of the user that opens the cards.
    gid: u32,
    turn: Mutex<()>,
    /// When the node got back each one that it has not had for long.
    back: Mutex<BTreeMap<String, Instant>>,
}

fn failed(what: &str) -> impl Fn(std::io::Error) -> Fault + '_ {
    move |e| Fault::Failed(format!("{what}: {e}"))
}

impl Giver {
    pub fn new(at: Places, run: &Path, gid: u32) -> std::io::Result<Self> {
        let notes = run.join("taken");
        fs::create_dir_all(&notes)?;
        fs::create_dir_all(run.join("held"))?;
        Ok(Self { at, notes, gid, turn: Mutex::new(()), back: Mutex::default() })
    }

    fn turn(&self) -> MutexGuard<'_, ()> {
        self.turn.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Switching a machine off and on is quicker than what the node does with a device that comes back. That is not to
    /// use it, so it is waited for.
    fn calm(&self, name: &str, why: impl Fn() -> Option<String>) {
        let mut back = self.back.lock().unwrap_or_else(PoisonError::into_inner);
        back.retain(|_, t| t.elapsed() < CALM);
        let Some(until) = back.get(name).map(|t| *t + CALM) else { return };
        while why().is_some() {
            if Instant::now() >= until {
                // Whoever still has it is using it.
                back.remove(name);
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn is_away(&self, name: &str) {
        self.back.lock().unwrap_or_else(PoisonError::into_inner).remove(name);
    }

    fn is_back(&self, name: &str) {
        self.back.lock().unwrap_or_else(PoisonError::into_inner).insert(name.into(), Instant::now());
    }

    fn all(&self) -> Result<Vec<Plugged>> {
        usb::all(&self.at).map_err(failed("the devices of USB cannot be read"))
    }

    fn cards(&self) -> Result<Vec<Card>> {
        pci::all(&self.at).map_err(failed("the cards cannot be read"))
    }

    /// Whether a machine has each one.
    fn with(&self, all: Vec<Plugged>) -> Vec<(Plugged, bool)> {
        let taken = self.taken();
        all.into_iter().map(|d| { let given = taken.iter().any(|(_, t)| t.name == d.name && t.number == d.number()); (d, given) }).collect()
    }

    pub fn list(&self) -> Result<Vec<Device>> {
        let _turn = self.turn();
        self.look_back();
        let all = self.all()?;
        let given: Vec<_> = self.taken().into_iter().filter(|(_, t)| !t.kept).map(|(_, t)| (t.name, t.number)).collect();
        let with = self.with(all);
        let cards = self.cards()?;
        with.iter().filter(|(_, given)| !given).for_each(|(d, _)| self.calm(&d.name, || d.why(&self.at)));
        cards.iter().for_each(|c| self.calm(c.name(), || c.why(&self.at, &with)));
        let all: Vec<_> = with.iter().map(|(d, _)| d.clone()).collect();
        let mut out: Vec<_> = with.iter().map(|(d, given)| d.device(&self.at, &all, *given)).collect();
        out.extend(cards.iter().map(|c| c.device(&self.at, &with, given.iter().any(|(n, _)| n == c.name()))));
        Ok(out)
    }

    pub fn find(&self, ids: &[Id]) -> Result<Vec<Option<String>>> {
        let all = self.all()?;
        let cards = if ids.iter().any(|id| id.bus == Bus::Pci) { self.cards()? } else { vec![] };
        Ok(ids.iter().map(|id| match id.bus {
            Bus::Usb => one(&all, id).ok().map(Plugged::number),
            Bus::Pci => cards.iter().find(|c| c.is(id)).map(|c| c.name().to_string()),
        }).collect())
    }

    pub fn give(&self, id: &Id) -> Result<(Given, File)> {
        let _turn = self.turn();
        self.look_back();
        let all = self.all()?;
        if id.bus == Bus::Pci {
            return self.give_card(id, all);
        }
        let d = one(&all, id)?;
        let node = d.node(&self.at);
        let open = File::options().read(true).write(true).open(&node).map_err(failed("the device cannot be opened"))?;
        if !lock(&open).map_err(failed("the device cannot be reserved"))? {
            return Err(Fault::Refused("A machine has it".into()));
        }
        self.calm(&d.name, || d.why(&self.at));
        if let Some(why) = d.why(&self.at) {
            return Err(Fault::Refused(why));
        }
        // From here nobody can mount its disks, until its drivers are gone and the disks with them.
        let alone = close(d.disks(&self.at))?;
        // Whoever opened it while it was looked at counts too. From here nobody can mount it or make another disk of it.
        if let Some(why) = d.program(&self.at) {
            return Err(Fault::Refused(why));
        }
        // It may have been changed for another in the same port while this was looked at.
        if number(&d.dir) != Some(d.number()) {
            return Err(Fault::Missing("It has just been unplugged".into()));
        }
        let drivers = d.drivers();
        let taken = Taken { name: d.name.clone(), title: d.title(&self.at), number: d.number(), used: !drivers.is_empty(), parts: vec![], kept: false };
        let note = self.note(&d.name);
        write(&note, &taken).map_err(failed("what the node does with the device cannot be written down"))?;
        for (part, driver) in &drivers {
            match fs::write(driver.join("unbind"), part) {
                Ok(()) => {}
                // The driver of another part took this one with it.
                Err(e) if e.kind() == ErrorKind::NotFound || e.raw_os_error() == Some(rustix::io::Errno::NODEV.raw_os_error()) => {}
                Err(e) => {
                    put_back(&self.at, d);
                    let _ = fs::remove_file(&note);
                    return Err(Fault::Failed(format!("the node does not let it go ({part}): {e}")));
                }
            }
        }
        drop(alone);
        self.is_away(&d.name);
        Ok((Given { name: d.title(&self.at), number: d.number(), parts: vec![], group: None }, open))
    }

    /// The name of the lock that is handed over with a card, and stays closed for nobody else.
    fn held(&self, name: &str) -> PathBuf {
        self.notes.with_file_name("held").join(name)
    }

    fn give_card(&self, id: &Id, usb: Vec<Plugged>) -> Result<(Given, File)> {
        let cards = self.cards()?;
        let c = cards.iter().find(|c| c.is(id)).ok_or_else(|| Fault::Missing("It is not in the node, or not in the same slot".into()))?;
        let before = self.taken().into_iter().map(|(_, t)| t).find(|t| t.name == c.name());
        if before.as_ref().is_some_and(|t| !t.kept) {
            return Err(Fault::Refused("A machine has it".into()));
        }
        let usb = self.with(usb);
        self.calm(c.name(), || c.why(&self.at, &usb));
        if let Some(why) = c.why(&self.at, &usb) {
            return Err(Fault::Refused(why));
        }
        let (Some(group), Some(node)) = (c.group(), c.node(&self.at)) else { return Err(Fault::Refused("It has no group".into())) };
        let open = File::options().read(true).write(true).create(true).truncate(false).open(self.held(c.name())).map_err(failed("the card cannot be reserved"))?;
        if !lock(&open).map_err(failed("the card cannot be reserved"))? {
            return Err(Fault::Refused("A machine has it".into()));
        }
        let alone = close(c.disks(&self.at))?;
        // As with USB.
        if let Some(why) = c.program(&self.at) {
            return Err(Fault::Refused(why));
        }
        // What the node did with it the first time is what counts.
        let parts = before.map_or_else(|| c.parts.iter().map(|p| (p.address.clone(), p.driver())).collect(), |t| t.parts);
        let taken = Taken { name: c.name().into(), title: c.title(&self.at), number: c.name().into(), used: false, parts, kept: false };
        write(&self.note(c.name()), &taken).map_err(failed("what the node does with the card cannot be written down"))?;
        let took = || -> std::io::Result<()> {
            for p in &c.parts {
                fs::write(p.dir.join("driver_override"), DRIVER)?;
                if p.driver().as_deref() == Some(DRIVER) { continue }
                if p.driver().is_some() {
                    fs::write(p.dir.join("driver/unbind"), &p.address)?;
                }
                fs::write(self.at.sys.join("bus/pci/drivers_probe"), &p.address)?;
                if p.driver().as_deref() != Some(DRIVER) {
                    return Err(std::io::Error::other(format!("{DRIVER} does not want {}", p.address)));
                }
            }
            // The rest of its group has no driver that would keep it, or it would not open.
            if !pci::free(&node) {
                return Err(std::io::Error::other(format!("its group {group} does not open")));
            }
            allow(&node, self.gid)
        };
        if let Err(e) = took() {
            self.back(&taken);
            let _ = fs::remove_file(self.note(c.name()));
            return Err(Fault::Failed(format!("the node does not let it go: {e}")));
        }
        drop(alone);
        self.is_away(c.name());
        Ok((Given { name: taken.title.clone(), number: c.name().into(), parts: c.parts.iter().map(|p| p.address.clone()).collect(), group: Some(group) }, open))
    }

    /// Each function to the driver that it had.
    fn back(&self, t: &Taken) {
        for (address, driver) in &t.parts {
            let dir = self.at.sys.join("bus/pci/devices").join(address);
            let now = || fs::read_link(dir.join("driver")).ok().and_then(|d| Some(d.file_name()?.to_string_lossy().into_owned()));
            let r = fs::write(dir.join("driver_override"), "\n").and_then(|_| {
                if now() == *driver { return Ok(()) }
                if now().is_some() {
                    fs::write(dir.join("driver/unbind"), address)?;
                }
                if driver.is_some() { fs::write(self.at.sys.join("bus/pci/drivers_probe"), address) } else { Ok(()) }
            });
            if let Err(e) = r {
                eprintln!("The node did not take {address} back: {e}");
            }
        }
    }

    /// False if a machine has it.
    fn card_is_back(&self, note: &Path, t: &Taken, cards: &[Card]) -> bool {
        let Some(c) = cards.iter().find(|c| c.name() == t.name) else {
            return true;
        };
        // Nobody has it, and nobody is about to.
        let Ok(f) = File::options().read(true).write(true).create(true).truncate(false).open(self.held(&t.name)) else { return false };
        if !lock(&f).unwrap_or(false) {
            return false;
        }
        let node = c.node(&self.at).filter(|n| n.exists());
        if node.as_ref().is_some_and(|n| !pci::free(n)) {
            return false;
        }
        if c.screen() && t.parts.iter().any(|(_, d)| d.is_some()) {
            // Drivers of screens fail often when they get a card that was already in use, and the whole node with them.
            if let Some(n) = node && let Err(e) = allow(&n, 0) {
                eprintln!("{} can still be opened by the VM manager: {e}", n.display());
            }
            let kept = Taken { name: t.name.clone(), title: t.title.clone(), number: t.number.clone(), used: false, parts: t.parts.clone(), kept: true };
            if let Err(e) = write(note, &kept) {
                eprintln!("It cannot be written down that {} is free: {e}", t.name);
            } else {
                println!("{} is free for another machine, and is of the node again when it restarts", t.title);
            }
            return false;
        }
        self.back(t);
        self.is_back(&t.name);
        println!("{} is of the node again", t.title);
        true
    }

    fn note(&self, name: &str) -> PathBuf {
        self.notes.join(name)
    }

    fn taken(&self) -> Vec<(PathBuf, Taken)> {
        fs::read_dir(&self.notes).into_iter().flatten().flatten().filter_map(|e| {
            let t = serde_json::from_slice(&fs::read(e.path()).ok()?).ok()?;
            Some((e.path(), t))
        }).collect()
    }

    /// Also counting what could not be read: it is better to stay than to forget it.
    pub fn nothing_given(&self) -> bool {
        let _turn = self.turn();
        self.look_back();
        fs::read_dir(&self.notes).is_ok_and(|mut d| d.next().is_none())
    }

    /// Gives back to the node what no machine has any more.
    pub fn sweep(&self) {
        let _turn = self.turn();
        self.look_back();
    }

    fn look_back(&self) {
        let taken = self.taken();
        if taken.is_empty() {
            return;
        }
        let Ok(all) = self.all() else { return };
        let cards = if taken.iter().any(|(_, t)| !t.parts.is_empty()) { self.cards().ok() } else { Some(vec![]) };
        for (note, t) in taken {
            if !t.parts.is_empty() {
                if !t.kept && cards.as_ref().is_some_and(|c| self.card_is_back(&note, &t, c)) {
                    let _ = fs::remove_file(note);
                }
                continue;
            }
            // Unplugged: whatever comes back, the node has already met it again.
            if let Some(d) = all.iter().find(|d| d.name == t.name && d.number() == t.number) {
                match File::open(d.node(&self.at)).and_then(|f| Ok((lock(&f)?, f))) {
                    Ok((true, _held)) => {
                        if t.used {
                            put_back(&self.at, d);
                            self.is_back(&t.name);
                        }
                        println!("{} is of the node again", t.title);
                    }
                    Ok((false, _)) => continue,
                    // It is going away at this moment.
                    Err(_) => continue,
                }
            }
            let _ = fs::remove_file(note);
        }
    }
}

fn number(dir: &Path) -> Option<String> {
    let n = |f: &str| fs::read_to_string(dir.join(f)).ok().map(|t| t.trim().to_string());
    Some(format!("{}:{}", n("busnum")?, n("devnum")?))
}

fn one<'a>(all: &'a [Plugged], id: &Id) -> Result<&'a Plugged> {
    let mut l = all.iter().filter(|d| d.is(id));
    match (l.next(), l.next()) {
        (Some(d), None) => Ok(d),
        (None, _) => Err(Fault::Missing("It is not plugged in".into())),
        (Some(_), Some(_)) => Err(Fault::Refused("There are two with the same serial number, and it is not known which one it is. Choose it by its port".into())),
    }
}

/// From here nobody can mount them.
fn close(disks: Vec<PathBuf>) -> Result<Vec<File>> {
    let mut out = vec![];
    for disk in disks {
        match usb::alone(&disk) {
            Ok(f) => out.push(f),
            Err(e) if e.raw_os_error() == Some(rustix::io::Errno::BUSY.raw_os_error()) => return Err(Fault::Refused("The node has just begun to use it".into())),
            // A card reader without a card.
            Err(_) => {}
        }
    }
    Ok(out)
}

/// Only root and this group can open it.
fn allow(node: &Path, gid: u32) -> std::io::Result<()> {
    std::os::unix::fs::chown(node, None, Some(gid))?;
    fs::set_permissions(node, std::os::unix::fs::PermissionsExt::from_mode(if gid == 0 { 0o600 } else { 0o660 }))
}

/// False if somebody else has it.
fn lock(f: &File) -> std::io::Result<bool> {
    match flock(f, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(true),
        Err(rustix::io::Errno::WOULDBLOCK) => Ok(false),
        Err(e) => Err(e.into()),
    }
}

/// Lets the kernel look again for a driver for each part that has none.
fn put_back(at: &Places, d: &Plugged) {
    for (part, dir) in d.interfaces() {
        if !dir.join("driver").exists() && let Err(e) = fs::write(at.sys.join("bus/usb/drivers_probe"), &part) {
            eprintln!("The node did not take {part} back: {e}");
        }
    }
}

/// Whole or not at all.
fn write(file: &Path, t: &Taken) -> std::io::Result<()> {
    // Beside the folder, or it would be read as another device.
    let new = file.parent().and_then(Path::parent).unwrap_or(Path::new("/")).join("taken.new");
    fs::write(&new, serde_json::to_vec(t)?)?;
    fs::rename(new, file)
}
