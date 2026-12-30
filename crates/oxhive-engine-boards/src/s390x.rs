// Spec: docs/engine-specs/s390x-first.md, s390x-machine.md, s390x-virtio-ccw.md, s390x-tree.md
//! `s390-ccw-virtio`: its devices are behind channels, its consoles behind the service processor, and nothing of it is in the memory of the guest.
use crate::board::{self, Board, Buses, On, Processor, Value, Wanted};
use crate::root::Root;
use crate::small::Build;
use oxhive_engine_base::{Kind, Machine, Made, Opt, Options, Order, Part, Refused, Slot};
use oxhive_engine_ccw::Css;
use oxhive_engine_ccw::css::{self, Id, SETS, SHARED, SPACE, says};
use oxhive_engine_ccw::subchannel::number_of;
use oxhive_engine_chips::sclp::{self, Model, Sclp, SclpSetup, ebcdic};
use oxhive_engine_chips::sclpconsole::Console;
use oxhive_engine_chips::s390_pcihost;
use oxhive_engine_pci::Link;
use std::collections::BTreeMap;
use std::sync::{Arc, Weak};

const MOST: u32 = 248;
const MIB: u64 = 1 << 20;
/// Where the instructions find what is of the whole machine, in the space of the channels.
pub const SERVICE: u64 = SHARED + 0x100;
pub const WATCHDOG: u64 = SHARED + 0x200;

/// What enters a processor from the machine, for whoever runs it.
pub mod enters {
    /// The first of the eight classes of the channels.
    pub const CLASS: u16 = 0;
    /// There is a report of the channels: a machine check.
    pub const REPORT: u16 = 8;
    pub const SERVICE: u16 = 9;
}

const OPTIONS: &[Opt] = &[
    Opt { name: "aes-key-wrap", kind: "bool", about: "enable/disable AES key wrapping using the CPACF wrapping key" },
    Opt { name: "dea-key-wrap", kind: "bool", about: "enable/disable DEA key wrapping using the CPACF wrapping key" },
    Opt { name: "loadparm", kind: "string", about: "Up to 8 chars in set of [A-Za-z0-9. ] (lower case chars converted to upper case) to pass to machine loader, boot manager, and guest kernel" },
];

/// The versions of the machine, the newest first: each one is a board, and they differ in what `make` asks of its number.
macro_rules! versions {
    ($count:literal: $newest:literal $new:expr; $($name:literal $version:expr),*) => {
        pub static BOARDS: [Board; $count] = [
            Board { aliases: &["s390-ccw-virtio"], on: &[On { usual: true, ..HERE }], ..board($newest, $new, |w| make(w, $new)) },
            $(board($name, $version, |w| make(w, $version)),)*
        ];
    };
}
versions!(25: "s390-ccw-virtio-10.0" (10, 0);
    "s390-ccw-virtio-9.2" (9, 2), "s390-ccw-virtio-9.1" (9, 1), "s390-ccw-virtio-9.0" (9, 0), "s390-ccw-virtio-8.2" (8, 2), "s390-ccw-virtio-8.1" (8, 1), "s390-ccw-virtio-8.0" (8, 0),
    "s390-ccw-virtio-7.2" (7, 2), "s390-ccw-virtio-7.1" (7, 1), "s390-ccw-virtio-7.0" (7, 0), "s390-ccw-virtio-6.2" (6, 2), "s390-ccw-virtio-6.1" (6, 1), "s390-ccw-virtio-6.0" (6, 0),
    "s390-ccw-virtio-5.2" (5, 2), "s390-ccw-virtio-5.1" (5, 1), "s390-ccw-virtio-5.0" (5, 0), "s390-ccw-virtio-4.2" (4, 2), "s390-ccw-virtio-4.1" (4, 1), "s390-ccw-virtio-4.0" (4, 0),
    "s390-ccw-virtio-3.1" (3, 1), "s390-ccw-virtio-3.0" (3, 0), "s390-ccw-virtio-2.12" (2, 12), "s390-ccw-virtio-2.11" (2, 11), "s390-ccw-virtio-2.10" (2, 10), "s390-ccw-virtio-2.9" (2, 9)
);
/// The greater one and then the lesser one.
type Version = (u8, u8);
const HERE: On = On { program: "s390x", cpu: "qemu-s390x-cpu", order: Order::Big, usual: false };

const fn board(name: &'static str, version: Version, make: fn(&Wanted) -> Result<board::Made, Refused>) -> Board {
    Board {
        name,
        about: "Virtual s390x machine",
        on: &[HERE],
        cpus: MOST,
        ram: Some("s390.ram"),
        options: OPTIONS,
        hotplugs_cpus: true,
        drives_by_virtio: true,
        // As with those of a PC of the same release.
        deprecated: version.0 < 7 || version.0 == 7 && version.1 == 0,
        make,
        ..Board::PLAIN
    }
}

fn make(w: &Wanted, version: Version) -> Result<board::Made, Refused> {
    if !w.memory.is_multiple_of(MIB) || w.memory == 0 {
        return Err(Refused::new("ram size must be multiples of 1 MiB"));
    }
    let loadparm = loadparm(w.options.text("loadparm").unwrap_or(""))?;
    let wraps = |name: &str| w.options.yes(name).map(|on| on.unwrap_or(false));
    // They are of the processors, and nobody asks for them yet.
    wraps("aes-key-wrap")?;
    wraps("dea-key-wrap")?;
    let (piece, memory) = pieces(w.memory, version);
    if memory != w.memory {
        eprintln!("Ram size {}MB was fixed up to {}MB to match machine restrictions. Consider updating the guest definition.", w.memory / MIB, memory / MIB);
    }
    let loaded = start::load(&w.firmware, w.kernel.as_ref(), memory)?;
    let mut b = Build::new(vec![Part { start: 0, len: memory, file: None, read_only: false }], w.held)?;
    let machine = b.made.machine.clone();

    let setup = SclpSetup { memory, piece, processors: vec![true; w.cpus as usize], loadparm, model: Model::default(), short_masks: version <= (2, 11) };
    let service = b.chip("/machine/sclp", Made::of::<Sclp>(setup)?, "sclp", &[], [])?;
    machine.place(&service, 0, Some((SPACE, SERVICE)));
    let css = b.chip("/machine/virtual-css-bridge", Made::of::<Css>(())?, "virtual-css-bridge", &[], [])?;
    machine.place(&css, 0, Some((SPACE, SHARED)));
    b.thing("/machine/virtual-css-bridge/virtual-css", "virtual-css-bus", vec![]);
    // Those that are inside of others here, or of the processors, have their place in the tree all the same.
    const FACILITY: &str = "/machine/sclp/s390-sclp-event-facility";
    b.thing(FACILITY, "s390-sclp-event-facility", Build::device([("allow_all_mask_sizes", Value::Yes(true))]));
    // The first two of `-serial`, and no other one has a port.
    let ports = w.serials.unwrap_or(1).min(CONSOLES.len());
    static EVENTS: [&str; 2] = ["sclpquiesce", "sclp-cpu-hotplug"];
    // The bus has only links to them, and what has them is the facility.
    let links = EVENTS.iter().chain(&CONSOLES[..ports]).copied().enumerate().map(|(n, name)| (format!("child[{n}]"), Value::Link(name, format!("{FACILITY}/{name}"))));
    b.thing(format!("{FACILITY}/s390-sclp-events-bus.0"), "s390-sclp-events-bus", links.collect());
    for name in EVENTS {
        b.thing(format!("{FACILITY}/{name}"), name, Build::device([]));
    }
    let who = if w.held { "qemu" } else { "kvm" };
    b.thing(format!("/machine/s390-flic-{who}"), format!("s390-flic-{who}"), Build::device([("migration-enabled", Value::Yes(true))]));
    b.thing("/machine/s390-skeys", format!("s390-skeys-{who}"), Build::device([]));
    b.thing("/machine/s390-storage_attributes", format!("s390-storage_attributes-{who}"), Build::device([("migration-enabled", Value::Yes(true))]));
    b.thing("/machine/s390-tod", format!("s390-tod-{who}"), Build::device([]));
    b.thing("/machine/s390-ipl", "s390-ipl", Build::device([("enforce_bios", Value::Yes(true))]));

    let model = w.cpu.clone().unwrap_or_else(|| "qemu".into());
    let kind = format!("{}-s390x-cpu", model.split(',').next().unwrap_or_default().trim_end_matches("-s390x-cpu"));
    for n in 0..w.cpus {
        let path = b.unnamed();
        b.thing(&path, &kind, Build::device([("core-id", Value::Number("uint32", n.into()))]));
        b.made.processors.push(Processor { path, model: model.clone(), options: vec![("core-id", n.into())], lines: Vec::new() });
        for class in 0..8 {
            b.interrupt(&css, class, n as usize, enters::CLASS + class);
        }
        b.interrupt(&css, css::REPORTS, n as usize, enters::REPORT);
        b.interrupt(&service, sclp::SERVICE, n as usize, enters::SERVICE);
    }

    let bridge = b.chip("/machine/s390-pcihost", s390_pcihost::KIND.make(&Options::default())?, "s390-pcihost", &[], [])?;
    b.thing("/machine/s390-pcihost/pci.0", "PCI", vec![]);
    b.thing("/machine/s390-pcihost/s390-pcibus.0", "s390-pcibus", vec![]);
    let cards = Root::new(&machine, &bridge, Link::Pci)?.with_zero();
    let mut channels = Channels { machine, css, service, numbers: BTreeMap::new(), places: BTreeMap::new(), consoles: [Weak::new(), Weak::new()], watchdog: Weak::new(), cards };
    for (n, made) in [Made::of::<Console<false>>(true)?, Made::of::<Console<true>>(true)?].into_iter().enumerate().take(ports) {
        let kind = CONSOLES[n];
        let slot = b.chip(&format!("{FACILITY}/{kind}"), made, kind, &[], [])?;
        channels.console(n, &slot);
        b.made.serials.push(slot);
    }
    b.made.buses = Some(Box::new(channels));
    b.made.begins = loaded.begins;
    // The others have no place to begin: they are stopped until the first one calls them.
    if let (Some(first), Some(entry)) = (b.made.processors.first_mut(), loaded.entry) {
        first.options.push(("start", entry));
    }
    Ok(b.made)
}

/// In how many MiB the memory is told, and how much of it there is: the old machines had only so many pieces.
fn pieces(memory: u64, version: Version) -> (u32, u64) {
    const MOST: u64 = 1020;
    let mut piece = 1u32;
    while version <= (4, 2) && memory / MIB / u64::from(piece) > MOST && piece < 1 << 31 {
        piece *= 2;
    }
    let of = u64::from(piece) * MIB;
    (piece, memory / of * of)
}

/// In EBCDIC and with spaces after it; nothing at all if it is empty.
fn loadparm(text: &str) -> Result<[u8; 8], Refused> {
    let good = |b: u8| b.is_ascii_alphanumeric() || b == b'.' || b == b' ';
    if text.len() > 8 || !text.bytes().all(good) {
        return Err(Refused::new(format!("LOADPARM: '{text}' has to be up to 8 letters, digits, dots and spaces")));
    }
    let mut out = [ebcdic::to(b' '); 8];
    for (to, from) in out.iter_mut().zip(text.bytes()) {
        *to = ebcdic::to(from.to_ascii_uppercase());
    }
    Ok(out)
}

static CONSOLES: [&str; 2] = ["sclpconsole", "sclplmconsole"];

/// Where the devices of `-device` go: behind a channel, in the service processor, or in the bus of PCI. The watchdog is of none.
struct Channels {
    machine: Arc<Machine>,
    css: Arc<Slot>,
    service: Arc<Slot>,
    /// Who has each number of device, and each subchannel. One that was taken out leaves both.
    numbers: BTreeMap<Id, Weak<Slot>>,
    places: BTreeMap<Id, Weak<Slot>>,
    consoles: [Weak<Slot>; 2],
    watchdog: Weak<Slot>,
    cards: Root,
}

fn free(all: &BTreeMap<Id, Weak<Slot>>, id: Id) -> bool {
    all.get(&id).is_none_or(|s| s.strong_count() == 0)
}
/// The first one that is free from there on, in a set.
fn first(all: &BTreeMap<Id, Weak<Slot>>, set: u8, from: u16) -> Option<Id> {
    (from..=u16::MAX).filter_map(|n| Id::new(set, n)).find(|id| free(all, *id))
}
fn written(id: Id) -> String {
    format!("{:x}.{:x}.{:04x}", css::SYSTEM, id.set(), id.number())
}

impl Channels {
    fn console(&mut self, n: usize, slot: &Arc<Slot>) {
        self.machine.join(&self.service, n as u16, slot, 0);
        self.machine.join(slot, 0, &self.service, n as u16);
        self.consoles[n] = Arc::downgrade(slot);
    }

    /// Its subchannel and its number.
    fn place(&self, options: &Options) -> Result<(Id, Id), Refused> {
        if let Some(text) = options.text("devno").filter(|t| !t.is_empty()) {
            let (_, set, number) = number_of(text)?;
            let number = Id::new(set, number).ok_or_else(|| Refused::new("there are only four sets"))?;
            if !free(&self.numbers, number) {
                return Err(Refused::new(format!("Device {} already exists", written(number))));
            }
            let at = first(&self.places, set, 0).ok_or_else(|| Refused::new(format!("No free subchannel found for {}", written(number))))?;
            return Ok((at, number));
        }
        let mut both = (0..SETS).filter_map(|set| {
            let at = first(&self.places, set, 0)?;
            // The same number, or the next one that nobody has.
            let number = first(&self.numbers, set, at.number()).or_else(|| first(&self.numbers, set, 0))?;
            Some((at, number))
        });
        both.next().ok_or_else(|| Refused::new("Virtual channel subsystem is full!"))
    }
}

impl Buses for Channels {
    fn add(&mut self, name: &str, kind: &Kind, mut options: Options) -> Result<Arc<Slot>, Refused> {
        if let Some(n) = CONSOLES.iter().position(|c| *c == kind.name) {
            if self.consoles[n].strong_count() > 0 {
                let which = ["VT220", "line-mode"][n];
                return Err(Refused::new(format!("Multiple {which} operator consoles are not supported\nSCLP event initialization failed.")));
            }
            let slot = self.machine.add(name, kind.make(&options)?)?;
            self.console(n, &slot);
            return Ok(slot);
        }
        if kind.name == "diag288" {
            // The processors speak with one, by its instruction.
            if self.watchdog.strong_count() > 0 {
                return Err(Refused::new("there is a watchdog already"));
            }
            let slot = self.machine.add(name, kind.make(&options)?)?;
            self.machine.place(&slot, 0, Some((SPACE, WATCHDOG)));
            self.watchdog = Arc::downgrade(&slot);
            return Ok(slot);
        }
        if !kind.options.iter().any(|o| o.name == "subchannel") {
            return self.cards.add(name, kind, options);
        }
        let (at, number) = self.place(&options)?;
        options.0.retain(|(n, _)| n != "devno" && n != "subchannel");
        options.0.extend([("devno".into(), written(number)), ("subchannel".into(), written(at))]);
        let slot = self.machine.add(name, kind.make(&options)?)?;
        self.machine.join(&slot, 0, &self.css, 0);
        self.places.insert(at, Arc::downgrade(&slot));
        self.numbers.insert(number, Arc::downgrade(&slot));
        // Before the machine begins it says nothing: the first reset takes it away.
        self.machine.message(&self.css, 0, css::message(says::CHANGED, at), 0);
        Ok(slot)
    }
}

mod start;
#[cfg(test)]
mod tests;
