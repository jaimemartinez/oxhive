// Spec: docs/engine-specs/microvm.md
//! The small machine: no chipset, and all that it has is in the memory at places that never change. A device of virtio takes one of `Small::places`.
use crate::pc::{self, Pc, Wanted, line};
use crate::slow::{APIC, TAKE};
use oxhive_engine_base::{Device, Kind, Made, Options, Refused, Slot, Space, Window};
use oxhive_engine_chips::{ged, ioapic, lapic, pic, pit, rtc, serial, wires};
use oxhive_engine_pci::{Bus, Link, Pci, Seat, gpex, host};
use std::sync::Arc;

const GIB: u64 = 1 << 30;
const CONFIG: (u64, u64) = (0xe000_0000, 256 << 20);
const EVENTS: u64 = 0xfea0_0000;
const POWER: u64 = 0xfea0_0200;
const VIRTIO: u64 = 0xfeb0_0000;
const IOAPICS: [u64; 2] = [0xfec0_0000, 0xfec1_0000];
/// How many interrupts each I/O APIC has.
const EACH: u16 = 24;
/// The window of the board where the configuration of PCI Express is seen.
const W_CONFIG: u16 = 8;

/// What a person can choose of it.
#[derive(Clone, Copy, Debug)]
pub struct How {
    /// The tables are there, and the device of events.
    pub acpi: bool,
    pub pcie: bool,
    /// `None`: if it can be.
    pub second: Option<bool>,
    /// `None`: if the processors are not of KVM, that has a clock of its own for the guest.
    pub clock: Option<bool>,
    pub pic: bool,
    pub pit: bool,
}
impl Default for How {
    fn default() -> How {
        How { acpi: true, pcie: false, second: None, clock: None, pic: true, pit: true }
    }
}

pub struct Small {
    pub acpi: bool,
    pub pcie: bool,
    pub second: bool,
    pub clock: bool,
    /// The interrupt of its first place for virtio.
    pub first: u16,
    pub places: Vec<Option<Arc<Slot>>>,
}
impl Small {
    /// Where a place is seen in the memory, and its interrupt.
    pub fn place(&self, n: usize) -> (u64, u16) {
        (VIRTIO + n as u64 * wires::EACH, self.first + n as u16)
    }
    /// The number of those that have something in them, from the lowest.
    pub fn taken(&self) -> impl DoubleEndedIterator<Item = usize> {
        self.places.iter().enumerate().filter(|p| p.1.is_some()).map(|p| p.0)
    }
}

/// `low` is the end of the firmware, that is also in the memory under 1 MiB.
pub fn microvm(mut wanted: Wanted, how: How, low: Arc<[u8]>) -> Result<Pc, Refused> {
    let (acpi, pcie) = (how.acpi, how.pcie && how.acpi);
    let second = acpi && how.second.unwrap_or(!wanted.kernel);
    if second && wanted.kernel {
        return Err(Refused::new("ioapic2=on is not there yet with the controllers of KVM"));
    }
    let clock = how.clock.unwrap_or(!wanted.kernel);
    let (machine, below, above) = pc::begin(&mut wanted, |_, most| most.map_or(3 * GIB, |m| m.min(3 * GIB)))?;
    let (places, first, pci) = match (acpi, second) {
        (false, _) => (8, 5, 12),
        (true, false) => (8, 16, 12),
        (true, true) => (24, 24, 16),
    };
    let south = machine.add("wires", Made::of::<wires::Wires>(wires::Setup { places, first, pci, low })?)?;
    machine.place(&south, 0, Some((Space::MEMORY, VIRTIO)));
    let north = if pcie {
        let seat = Seat { link: Link::Root, ..Seat::new(Bus::ROOT, 0, 0) };
        machine.window(W_CONFIG, Some(Window { space: Space::MEMORY, at: CONFIG.0, len: CONFIG.1, rank: host::OVER, shows: (Bus::ROOT.config(), 0), read_only: false, written: None }));
        Some((seat, Made::of::<Pci<gpex::Gpex>>((seat, ()))?))
    } else {
        None
    };
    let power = machine.add("acpi-ged", Made::of::<ged::Ged>(())?)?;
    if acpi {
        machine.place(&power, ged::EVENTS, Some((Space::MEMORY, EVENTS)));
        machine.place(&power, ged::POWER, Some((Space::MEMORY, POWER)));
        machine.join(&power, 0, &south, line(&south.shape().lines_in, "isa")? + 9);
    }
    let mut pc = Pc::small(machine, (below, above), &wanted, north, south, power)?;
    if wanted.serials > 1 {
        return Err(Refused::new("this machine has one serial port at most"));
    }
    if wanted.serials == 1 {
        pc.serials = vec![pc.chip("serial0", &serial::KIND, &Options::default(), &[(0, 0x3f8)], &[("irq", 4)])?];
    }
    if clock {
        let setup = wanted.clock.clone().unwrap_or(rtc::Setup { base_year: 2000, ..rtc::Setup::default() });
        pc.chip_made("rtc", Made::of::<rtc::Rtc>(setup)?, &[(0, 0x70)], &[(0, 8)])?;
    }
    if !wanted.kernel {
        controllers(&mut pc, wanted.cpus.max(1), second, how)?;
    }
    pc.small = Some(Small { acpi, pcie, second, clock, first, places: vec![None; places.into()] });
    Ok(pc)
}

/// Those of the engine, when the kernel does not have them.
fn controllers(pc: &mut Pc, cpus: u32, second: bool, how: How) -> Result<(), Refused> {
    let m = pc.machine.clone();
    let add = |name: &str, made| m.add(name, made);
    let apic = add("apic", Made::of::<lapic::Apics>(lapic::Setup { ids: (0..cpus).collect(), external: (TAKE, 0), ..lapic::Setup::default() })?)?;
    for (area, space) in (0..).zip(APIC) {
        m.place(&apic, area, Some((space, 0)));
    }
    m.signals_to(&apic, lapic::MESSAGES);
    let mut ioapics = Vec::new();
    for (name, at) in ["ioapic", "ioapic2"].into_iter().zip(IOAPICS).take(1 + usize::from(second)) {
        let slot = add(name, Made::of::<ioapic::IoApic>(ioapic::Setup::default())?)?;
        m.place(&slot, 0, Some((Space::MEMORY, at)));
        m.rank(&slot, 0, host::CHIP);
        m.join(&apic, line(&apic.shape().lines_out, "ends")?, &slot, ioapic::ENDS);
        ioapics.push(slot);
    }
    let ours = if how.pic { Some(add("pic", Made::of::<pic::Pic>(())?)?) } else { None };
    if let Some(pic) = &ours {
        for (area, port) in [(0, 0x20), (1, 0xa0), (2, 0x4d0)] {
            m.place(pic, area, Some((Space::PORTS, port)));
        }
        m.place(pic, 3, Some((TAKE, 0)));
        m.join(pic, line(&pic.shape().lines_out, "unnamed-gpio-out")?, &apic, lapic::EXTERNAL);
    }
    for (from, out, gsi) in pc.lines() {
        if let Some(pic) = ours.as_ref().filter(|_| gsi < 16) {
            m.join(&from, out, pic, gsi);
        }
        if let Some(to) = ioapics.get(usize::from(gsi / EACH)) {
            m.join(&from, out, to, gsi % EACH);
        }
    }
    if how.pit {
        let listeners = 1 + u8::from(ours.is_some());
        let pit = add("pit", Made::of::<pit::Pit>(pit::Setup { listeners })?)?;
        for (area, port) in [(0, 0x40), (1, 0x61)] {
            m.place(&pit, area, Some((Space::PORTS, port)));
        }
        let (tick, deaf) = (line(&pit.shape().lines_out, "unnamed-gpio-out")?, line(&pit.shape().lines_in, "deaf")?);
        m.join(&pit, tick, &ioapics[0], 2);
        m.join(&ioapics[0], line(&ioapics[0].shape().lines_out, "deaf")? + 2, &pit, deaf);
        if let Some(pic) = &ours {
            m.join(&pit, tick, pic, 0);
            m.join(pic, line(&pic.shape().lines_out, "deaf")?, &pit, deaf + 1);
        }
    }
    pc.apic = Some(apic);
    Ok(())
}

impl Pc {
    /// Puts a device of virtio in the memory: in the place that `bus` says (`virtio-mmio-bus.N`), or in the last one that is free.
    pub fn virtio(&mut self, name: &str, kind: &Kind, mut options: Options) -> Result<Arc<Slot>, Refused> {
        let none = |bus: &str| Refused::new(format!("Bus '{bus}' not found"));
        let small = self.small.as_ref().ok_or_else(|| Refused::new(format!("No 'virtio-bus' bus found for device '{}'", kind.name)))?;
        let n = match options.text("bus") {
            Some(bus) => {
                let n = bus.strip_prefix("virtio-mmio-bus.").and_then(|n| n.parse::<usize>().ok()).filter(|n| *n < small.places.len()).ok_or_else(|| none(bus))?;
                if small.places[n].is_some() {
                    return Err(Refused::new(format!("Bus '{bus}' is full")));
                }
                n
            }
            None => small.places.iter().rposition(Option::is_none).ok_or_else(|| Refused::new(format!("No 'virtio-bus' bus found for device '{}'", kind.name)))?,
        };
        let (at, _) = small.place(n);
        options.0.retain(|(k, _)| k != "bus");
        self.older(kind, &mut options);
        let slot = self.machine.add(name, kind.make(&options)?)?;
        self.machine.place(&slot, 0, Some((Space::MEMORY, at)));
        // Over what is seen in a place with nothing.
        self.machine.rank(&slot, 0, 1);
        self.machine.join(&slot, 0, &self.south, line(&self.south.shape().lines_in, "virtio")? + n as u16);
        if let Some(small) = &mut self.small {
            small.places[n] = Some(slot.clone());
        }
        Ok(slot)
    }
}
