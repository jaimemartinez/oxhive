// Spec: docs/engine-specs/usb-devices.md
//! Where each device of USB is plugged. A device without `port` goes to the first one that is free, also if it is the last one: no hub is put there that nobody asked for.
use crate::chars::Chars;
use crate::fobs;
use crate::line::Values;
use oxhive_engine_base::{Machine, Options, Reset, Slot};
use oxhive_engine_usb::wire::{self, Speed};
use oxhive_engine_usb::{KNOWN, Known};
use std::fmt::Write;
use std::sync::Arc;

/// So many hubs may be one behind another.
const DEEP: usize = 5;

struct Place {
    /// The port of the controller, and then that of each hub, from 1 on.
    port: Vec<u16>,
    slot: Arc<Slot>,
    known: &'static Known,
    id: Option<String>,
    speed: Option<Speed>,
}
struct Bus {
    number: usize,
    name: String,
    /// The place of its controller.
    path: String,
    host: Arc<Slot>,
    /// The ports that it shares with a companion, and with which one.
    shared: Vec<(u16, Arc<Slot>)>,
    places: Vec<Place>,
}

/// The buses of a machine, in the order in which they were made.
#[derive(Default)]
pub struct Usb {
    buses: Vec<Bus>,
    /// How many there have been: no number is given twice.
    made: usize,
    /// The readers that have a card.
    cards: Vec<Arc<Slot>>,
}

/// One that has the cable of a `-chardev`.
fn has_cable(known: &Known) -> bool {
    matches!(known.kind.name, "usb-serial" | "usb-braille" | "usb-redir")
}
fn written(port: &[u16]) -> String {
    port.iter().map(u16::to_string).collect::<Vec<_>>().join(".")
}

impl Bus {
    /// Who has the ports of this way, if it is the controller or a hub that is there.
    fn owner(&self, way: &[u16]) -> Option<&Arc<Slot>> {
        if way.is_empty() { Some(&self.host) } else { self.places.iter().find(|p| p.port == way && p.known.is_hub).map(|p| &p.slot) }
    }
    fn is_free(&self, port: &[u16]) -> bool {
        let Some((last, way)) = port.split_last() else { return false };
        port.len() <= DEEP + 1 && self.owner(way).is_some_and(|o| (1..=wire::count(o.shape())).contains(last)) && !self.places.iter().any(|p| p.port == port)
    }
    /// The first one that is free: those of the controller, and then those of each hub.
    fn first(&self) -> Option<Vec<u16>> {
        let ways = std::iter::once(&[][..]).chain(self.places.iter().filter(|p| p.known.is_hub).map(|p| &p.port[..]));
        ways.flat_map(|way| (1..=self.owner(way).map_or(0, |o| wire::count(o.shape()))).map(move |n| [way, &[n]].concat())).find(|p| self.is_free(p))
    }
}

impl Usb {
    pub fn known(kind: &str) -> Option<&'static Known> {
        KNOWN.iter().find(|k| k.kind.name == kind)
    }
    pub fn is_empty(&self) -> bool {
        self.buses.is_empty()
    }
    /// Which one it is, by its bus and its place there.
    fn at(&self, slot: &Arc<Slot>) -> Option<(usize, usize)> {
        self.buses.iter().enumerate().find_map(|(n, b)| Some((n, b.places.iter().position(|p| Arc::ptr_eq(&p.slot, slot))?)))
    }
    /// Whether it is a device that is plugged here.
    pub fn has(&self, slot: &Arc<Slot>) -> bool {
        self.at(slot).is_some()
    }
    /// Whether this device, or controller, and what is behind it can be taken out. Those with a cable of a `-chardev` keep it: nothing takes it from them yet.
    pub fn can_leave(&self, slot: &Arc<Slot>) -> Result<(), String> {
        let (bus, way) = match self.at(slot) {
            Some((bus, n)) => (&self.buses[bus], &self.buses[bus].places[n].port[..]),
            None => match self.buses.iter().find(|b| Arc::ptr_eq(&b.host, slot)) {
                Some(bus) => (bus, &[][..]),
                None => return Ok(()),
            },
        };
        let tied = |p: &&Place| p.port.starts_with(way) && (has_cable(p.known) || self.cards.iter().any(|c| Arc::ptr_eq(c, &p.slot)));
        bus.places.iter().find(tied).map_or(Ok(()), |p| Err(format!("{} has a chardev, and cannot be taken out with it yet", p.slot.name())))
    }
    /// Takes a device out, with all that is behind it. The farthest ones go first.
    pub fn take_out(&mut self, machine: &Machine, slot: &Arc<Slot>) {
        if let Some((bus, n)) = self.at(slot) {
            let way = self.buses[bus].places[n].port.clone();
            self.empty(machine, bus, &way);
        }
    }
    fn empty(&mut self, machine: &Machine, bus: usize, way: &[u16]) {
        let mut gone: Vec<Place> = self.buses[bus].places.extract_if(.., |p| p.port.starts_with(way)).collect();
        gone.sort_by_key(|p| std::cmp::Reverse(p.port.len()));
        for p in gone {
            self.cards.retain(|c| !Arc::ptr_eq(c, &p.slot));
            machine.remove(&p.slot);
        }
    }
    /// The controllers that are not in the machine any more leave with all that they had.
    pub fn keep(&mut self, machine: &Machine, is_in: impl Fn(&Arc<Slot>) -> bool) {
        for n in (0..self.buses.len()).rev() {
            self.buses[n].shared.retain(|(_, companion)| is_in(companion));
            if !is_in(&self.buses[n].host) {
                self.empty(machine, n, &[]);
                self.buses.remove(n);
            }
        }
    }
    /// A card may be a controller of USB: then there is one bus more.
    pub fn controller(&mut self, machine: &Machine, slot: &Arc<Slot>, id: Option<&str>, path: String, with: Option<(String, u16)>) -> Result<(), String> {
        let count = wire::count(slot.shape());
        let Some((master, first)) = with else {
            if count != 0 {
                let number = self.made;
                self.made += 1;
                let name = id.map_or_else(|| format!("usb-bus.{number}"), |id| format!("{id}.0"));
                self.buses.push(Bus { number, name, path, host: slot.clone(), shared: Vec::new(), places: Vec::new() });
            }
            return Ok(());
        };
        let bus = self.buses.iter_mut().find(|b| b.name == master).ok_or_else(|| format!("USB bus '{master}' not found"))?;
        let all = wire::count(bus.host.shape());
        if !wire::has_companions(bus.host.shape()) {
            return Err(format!("Can't use USB bus '{master}' as masterbus, it doesn't support companion controllers"));
        }
        if first >= all || count > all {
            return Err(format!("firstport must be between 0 and {}", all.saturating_sub(count)));
        }
        let last = first + count - 1;
        let wrong = |port: u16, why: &str| Err(format!("firstport {first} asks for ports {first}-{last}, but port {port} {why}"));
        if last >= all {
            return wrong(all, "is not there");
        }
        for port in first..=last {
            if bus.shared.iter().any(|s| s.0 == port) {
                return wrong(port, "has a companion assigned already");
            }
        }
        for n in 0..count {
            wire::accompany(machine, &bus.host, first + n, slot, n).map_err(|e| e.to_string())?;
            bus.shared.push((first + n, slot.clone()));
        }
        Ok(())
    }
    /// The options of a companion that say whose it is.
    pub fn master(options: &mut Options) -> Result<Option<(String, u16)>, String> {
        let first = options.fitting("firstport").map_err(|e| e.to_string())?.unwrap_or(0);
        let master = options.text("masterbus").map(Into::into);
        options.0.retain(|(n, _)| n != "masterbus" && n != "firstport");
        Ok(master.map(|m| (m, first)))
    }

    /// Makes a device and puts it where its options say. `ends` joins what else it has outside, before the guest sees it. If it cannot be, nothing of it is left here.
    #[expect(clippy::too_many_arguments, reason = "all that a device is made of")]
    pub fn plug(&mut self, machine: &Arc<Machine>, chars: &Chars, name: &str, id: Option<&str>, known: &'static Known, mut options: Options, ends: impl FnOnce(&Arc<Slot>) -> Result<(), String>) -> Result<Arc<Slot>, String> {
        // The other end of those that have a cable.
        let has_cable = has_cable(known);
        let is_far = known.kind.name == "usb-redir";
        let end = match options.text("chardev").filter(|_| has_cable) {
            Some(c) => Some(chars.get(c).ok_or_else(|| format!("Property '{}.chardev' can't find value '{c}'", known.kind.name))?),
            None if is_far => return Err("Parameter 'chardev' is missing".into()),
            None if has_cable => return Err("Property chardev is required".into()),
            None => None,
        };
        let key = fobs::outside(known.kind.name, &mut options)?;
        let bus = match options.text("bus") {
            Some(b) => self.buses.iter_mut().find(|x| x.name == b).ok_or_else(|| format!("Bus '{b}' not found"))?,
            None => {
                let n = self.buses.iter().position(|b| b.first().is_some()).unwrap_or(0);
                self.buses.get_mut(n).ok_or_else(|| format!("No 'usb-bus' bus found for device '{}'", known.kind.name))?
            }
        };
        let port = match options.text("port") {
            Some(p) => {
                let all: Option<Vec<u16>> = p.split('.').map(|n| n.parse().ok()).collect();
                all.filter(|all| bus.is_free(all)).ok_or_else(|| format!("usb port {p} (bus {}) not found (in use?)", bus.name))?
            }
            None => bus.first().ok_or_else(|| format!("tried to attach usb device {} to a bus with no free ports", known.product))?,
        };
        options.0.retain(|(n, _)| !matches!(n.as_str(), "bus" | "port" | "place") && !(has_cable && n == "chardev"));
        // Its serial number is made of this, so that Windows takes it for the same one the next time.
        options.0.push(("place".into(), format!("{}-{}", bus.path, written(&port))));
        let owner = port.split_last().and_then(|(last, way)| Some((bus.owner(way)?.clone(), *last))).ok_or("there is no such port")?;
        let slot = known.kind.make(&options).and_then(|made| machine.add(name, made)).map_err(|e| e.to_string())?;
        let out = |why: String| {
            machine.remove(&slot);
            why
        };
        wire::plug(machine, &owner.0, owner.1 - 1, &slot).map_err(|e| out(e.to_string()))?;
        ends(&slot).map_err(out)?;
        if let Some(end) = end {
            let end = end.of_user(false).map_err(out)?;
            machine.set_outside(&slot, |back| if is_far { crate::pieces::outside(end, back) } else { end.outside(back) });
        }
        if let Some(key) = key {
            machine.set_outside(&slot, key);
        }
        machine.reset(&slot, Reset::On);
        let mut has = wire::admits(owner.0.shape());
        if port.len() == 1 && bus.shared.iter().any(|s| s.0 == port[0] - 1) {
            has |= Speed::Low.bit() | Speed::Full.bit();
        }
        let speed = Speed::best(wire::speeds(&slot), has);
        // One that is somewhere else comes later, at its speed.
        if speed.is_none() && !is_far {
            let names = |mask: u8| Speed::ALL.into_iter().filter(|s| mask & s.bit() != 0).map(Speed::name).collect::<Vec<_>>().join("+");
            let text = format!("speed mismatch trying to attach usb device \"{}\" ({} speed) to bus \"{}\", port \"{}\" ({} speed)", known.product, names(wire::speeds(&slot)), bus.name, written(&port), names(has));
            return Err(out(text));
        }
        bus.places.push(Place { speed, port, slot: slot.clone(), known, id: id.map(Into::into) });
        Ok(slot)
    }

    /// Puts a card in a reader: `ccid-card-passthru`.
    pub fn card(&mut self, machine: &Arc<Machine>, chars: &Chars, v: &Values) -> Result<(), String> {
        if v.get("driver") != Some("ccid-card-passthru") {
            return Err("this build does not have it".into());
        }
        v.only(&["driver", "id", "bus", "slot", "chardev", "debug"])?;
        // The bus of a reader has its name, as those of all the devices that have one.
        let mut readers = self.buses.iter().flat_map(|b| &b.places).filter(|p| p.known.kind.name == "usb-ccid");
        let reader = match v.get("bus") {
            Some(b) => readers.find(|p| p.id.as_deref().is_some_and(|id| b.strip_prefix(id) == Some(".0"))).ok_or_else(|| format!("Bus '{b}' not found"))?,
            None => readers.next().ok_or("No 'ccid-bus' bus found for device 'ccid-card-passthru'")?,
        };
        if let Some(n) = v.get("slot").filter(|n| *n != "0") {
            return Err(format!("usb-ccid supports one slot, can't add {n}"));
        }
        let c = v.get("chardev").ok_or("missing chardev")?;
        let end = chars.get(c).ok_or_else(|| format!("Property 'ccid-card-passthru.chardev' can't find value '{c}'"))?;
        if self.cards.iter().any(|s| Arc::ptr_eq(s, &reader.slot)) {
            return Err("usb-ccid card already full, not adding".into());
        }
        let end = end.of_user(false)?;
        machine.set_outside(&reader.slot, |back| end.outside(back));
        machine.message(&reader.slot, oxhive_engine_usb::CARD_CABLE, 0, 1);
        self.cards.push(reader.slot.clone());
        Ok(())
    }

    /// What `info usb` prints.
    pub fn told(&self, machine: &Machine) -> Result<String, String> {
        let mut out = String::new();
        for bus in &self.buses {
            for p in &bus.places {
                let (speed, address) = p.known.seen(&machine.take_one(&p.slot)).ok_or_else(|| format!("the state of {} cannot be read", p.slot.name()))?;
                // Before the guest looks at it, the one that it is going to have.
                let speed = speed.or(p.speed).ok_or("a device of USB without a speed")?;
                let id = p.id.as_ref().map_or(String::new(), |id| format!(", ID: {id}"));
                let _ = writeln!(out, "  Device {}.{address}, Port {}, Speed {} Mb/s, Product {}{id}", bus.number, written(&p.port), speed.megabits(), p.known.product);
            }
        }
        Ok(out)
    }
}
