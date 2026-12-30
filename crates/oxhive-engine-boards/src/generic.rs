// Spec: docs/engine-specs/arm-virt.md, riscv-virt.md, loongarch-virt.md
//! What the machines that are of nobody (`virt`) have in common, with its places as each board says them: the bridge of PCI, the two flash memories, the files for the firmware, and the bus of the devices that are added without a bus.
use crate::board::{Buses, Contents, Value};
use crate::root::Root;
use crate::small::Build;
use oxhive_engine_base::{Kind, Machine, Made, Memory, Options, Part, Refused, Slot, Space};
use oxhive_engine_boot::flash::{Chips, Flash, Seen, Setup as FlashSetup};
use oxhive_engine_boot::fw_cfg::{self, FwCfg, Item, key};
use oxhive_engine_boot::given::{Kernel, Shared};
use oxhive_engine_pci::gpex::{Gpex, Setup as BridgeSetup};
use oxhive_engine_pci::{Bus, Link, Pci, Seat};
use std::sync::Arc;

/// The bridge of PCI Express, itself in the first place of its bus. Its four interrupts go to four inputs of `to` from `first` on.
pub fn bridge(b: &mut Build, setup: BridgeSetup, to: &Arc<Slot>, first: u16) -> Result<Root, Refused> {
    let path = b.unnamed();
    b.thing(&path, "gpex-pcihost", Build::device([]));
    let seat = Seat { link: Link::Root, zero: true, ..Seat::new(Bus::ROOT, 0, 0) };
    let slot = b.chip(&format!("{path}/gpex_root"), Made::of::<Pci<Gpex>>((seat, setup))?, "gpex-root", &[], [])?;
    for n in 0..4 {
        b.join(&slot, n, to, first + n);
    }
    Ok(Root::new(&b.made.machine, &slot, Link::Root)?.with_zero().having(seat, &slot))
}

/// The bytes that are erased in one go.
pub const SECTOR: u32 = 256 << 10;

/// Where a flash is.
pub struct FlashPlace {
    pub at: u64,
    pub len: u64,
    /// Where what it holds is kept, of its own.
    pub space: Space,
    /// With a drive it is as long as the drive, up to `len`.
    pub as_drive: bool,
}

/// The flash number `n`: two chips of 16 bits, one beside the other. Without a drive it has zeros, and what is written lasts as long as the machine. Gives how long it is too.
pub fn flash(b: &mut Build, n: usize, place: &FlashPlace, given: Option<&Contents>) -> Result<(Arc<Slot>, u64), Refused> {
    let needs = |c: &Contents| Refused::new(format!("device 'cfi.pflash01' requires {} bytes, pflash{n} block backend provides {} bytes", place.len, c.len));
    let (contents, len) = match given {
        Some(c) if place.as_drive && (c.len == 0 || c.len > place.len || !c.len.is_multiple_of(SECTOR.into())) => return Err(needs(c)),
        Some(c) if !place.as_drive && c.len != place.len => return Err(needs(c)),
        Some(c) => (c.memory.clone(), c.len),
        None => (Memory::new(vec![Part { start: 0, len: place.len, file: None, read_only: false }])?, place.len),
    };
    b.made.machine.set_memory_of(place.space, contents.clone());
    let setup = FlashSetup {
        contents,
        space: place.space,
        len: u32::try_from(len).map_err(|_| Refused::new("a flash is less than 4 GiB"))?,
        writable: given.is_none_or(|c| c.writable),
        chips: Chips::Two { block: SECTOR },
        orders: Some(Seen { space: Space::MEMORY, at: place.at, rank: 0 }),
        reads: None,
    };
    let number = |kind, n: u64| Value::Number(kind, n);
    let name = format!("virt.flash{n}");
    let path = format!("/machine/{name}");
    let values = [
        ("num-blocks", number("uint32", len / u64::from(SECTOR))),
        ("sector-length", number("uint64", SECTOR.into())),
        ("width", number("uint8", 4)),
        ("device-width", number("uint8", 2)),
        ("big-endian", Value::Yes(false)),
        ("id0", number("uint16", 0x89)),
        ("id1", number("uint16", 0x18)),
        ("id2", number("uint16", 0)),
        ("id3", number("uint16", 0)),
        ("name", Value::Text("str", name.clone())),
    ];
    let slot = b.chip(&path, Made::of::<Flash>(setup)?, "cfi.pflash01", &[], values)?;
    b.region(&path, &name, place.at, len, 0);
    Ok((slot, len))
}

/// The files for the firmware, by memory: what is read at `at`, which one 8 bytes after it, and the DMA after 16.
pub fn files(b: &mut Build, at: u64, mut items: fw_cfg::Setup) -> Result<Arc<Slot>, Refused> {
    items.in_memory = true;
    let made = Made::of::<FwCfg>(items)?;
    b.chip("/machine/fw_cfg", made, "fw_cfg_mem", &[Some(at), Some(at + 16), Some(at + 8)], [("dma_enabled", Value::Yes(true)), ("data_width", Value::Number("uint32", 8))])
}

/// A kernel for the firmware to start: whole, as it came.
pub fn kernel(items: &mut fw_cfg::Setup, k: &Kernel) -> Result<(), Refused> {
    let len = |what: &Shared| what.len().ok().and_then(|n| u32::try_from(n).ok()).ok_or_else(|| Refused::new("the kernel or its first disk is too long, or cannot be read"));
    items.number(key::KERNEL_SIZE, len(&k.kernel)?.to_le_bytes());
    items.items.insert(key::KERNEL_DATA, Item::Fixed(k.kernel.clone()));
    if let Some(disk) = &k.disk {
        items.number(key::INITRD_SIZE, len(disk)?.to_le_bytes());
        items.items.insert(key::INITRD_DATA, Item::Fixed(disk.clone()));
    }
    let line = [k.line.as_bytes(), &[0]].concat();
    items.number(key::CMDLINE_SIZE, (line.len() as u32).to_le_bytes());
    items.number(key::CMDLINE_DATA, line);
    Ok(())
}

/// An option that is `on`, `off`, or `auto`: what the machine chooses.
pub fn asked(o: &Options, name: &str, by_itself: bool) -> Result<bool, Refused> {
    match o.text(name) {
        Some("auto") => Ok(by_itself),
        _ => Ok(o.yes(name)?.unwrap_or(by_itself)),
    }
}

/// A piece of the addresses where the devices of `-device` that are of no bus go, with some interrupts.
pub struct Platform {
    machine: Arc<Machine>,
    /// The next place that is free, and the end.
    free: (u64, u64),
    /// The next input that is free, and how many are left.
    lines: (Arc<Slot>, u16, u16),
    /// Those that this board takes.
    takes: &'static [&'static str],
    others: Box<dyn Buses>,
}

impl Platform {
    pub fn new(b: &mut Build, (at, len): (u64, u64), (to, first, count): (&Arc<Slot>, u16, u16), takes: &'static [&'static str], others: impl Buses + 'static) -> Platform {
        let path = b.unnamed();
        b.thing(&path, "platform-bus-device", Build::device([("num_irqs", Value::Number("uint32", count.into())), ("mmio_size", Value::Number("uint32", len))]));
        b.region(&path, "platform bus", at, len, 0);
        Platform { machine: b.made.machine.clone(), free: (at, at + len), lines: (to.clone(), first, count), takes, others: Box::new(others) }
    }
}

impl Buses for Platform {
    fn add(&mut self, name: &str, kind: &Kind, options: Options) -> Result<Arc<Slot>, Refused> {
        if !self.takes.contains(&kind.name) {
            return self.others.add(name, kind, options);
        }
        let made = kind.make(&options)?;
        // All of it is looked at before anything is taken.
        let mut at = self.free.0;
        let mut places = Vec::new();
        for area in &made.shape().areas {
            let len = area.size.checked_next_multiple_of(0x1000).ok_or_else(|| Refused::new(format!("{name}: it is too big")))?;
            let step = len.checked_next_power_of_two().unwrap_or(len);
            let place = at.checked_next_multiple_of(step).filter(|p| p.checked_add(len).is_some_and(|end| end <= self.free.1));
            let place = place.ok_or_else(|| Refused::new(format!("{name}: there is no place left in the platform bus")))?;
            places.push(place);
            at = place + len;
        }
        let interrupts = made.shape().lines_out.iter().find(|l| l.name == "sysbus-irq").map(|l| (l.first, l.count));
        let (first, count) = interrupts.unwrap_or((0, 0));
        if count > self.lines.2 {
            return Err(Refused::new(format!("{name}: there is no interrupt left in the platform bus")));
        }
        let slot = self.machine.add(name, made)?;
        for (n, place) in (0..).zip(places) {
            self.machine.place(&slot, n, Some((Space::MEMORY, place)));
        }
        for n in 0..count {
            self.machine.join(&slot, first + n, &self.lines.0, self.lines.1 + n);
        }
        self.free.0 = at;
        (self.lines.1, self.lines.2) = (self.lines.1 + count, self.lines.2 - count);
        Ok(slot)
    }
}
