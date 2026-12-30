// From: hw/ppc/mac_newworld.c
// From: hw/ppc/mac_oldworld.c
// Spec: docs/engine-specs/mac.md
//
// Release 10.0.16 of QEMU.
//
// QEMU PowerPC CHRP (currently NewWorld PowerMac) hardware System Emulator
// QEMU OldWorld PowerMac (currently ~G3 Beige) hardware System Emulator
//
// Copyright (c) 2004-2007 Fabrice Bellard
// Copyright (c) 2007 Jocelyn Mayer
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL
// THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
// THE SOFTWARE.
//! The Macs with PowerPC: `g3beige`, with Grackle, and `mac99`, with UniNorth, or with U3 if its processor is a 970. All the slow devices are in one function of PCI, Mac-IO.
//!
//! Not there yet: the controllers of disks, the screen, the network card and USB.
use crate::board::{self, Board, Buses, Firmware, On, Processor, Turns, Value, Wanted};
use crate::small::Build;
use crate::{Root, generic, program};
use oxhive_engine_base::*;
use oxhive_engine_boot::fw_cfg::{self, Item, key};
use oxhive_engine_boot::given::Kernel;
use oxhive_engine_boot::linux::Source;
use oxhive_engine_chips::cuda::{self, Cuda};
use oxhive_engine_chips::escc::{self, Escc};
use oxhive_engine_chips::heathrow::Heathrow;
use oxhive_engine_chips::mac_dbdma::{self, Dbdma};
use oxhive_engine_chips::macio_gpio::{self, MacioGpio};
use oxhive_engine_chips::macio_nvram::{self, MacioNvram};
use oxhive_engine_chips::openpic::{self, Model, Openpic};
use oxhive_engine_chips::uni_north;
use oxhive_engine_chips::via_pmu::{self, ViaPmu};
use oxhive_engine_pci::mac_pci::{self, MacPci, Which};
use oxhive_engine_pci::macio::{self, INSIDE, Macio};
use oxhive_engine_pci::{Bus, Link, Pci, Seat};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

const VIA: Opt = Opt { name: "via", kind: "text", about: "Set VIA configuration. Valid values are cuda, pmu and pmu-adb" };

pub static G3BEIGE: Board = Board {
    name: "g3beige",
    about: "Heathrow based PowerMac",
    on: &[
        On { program: "ppc", cpu: "750_v3.1-powerpc-cpu", order: Order::Big, usual: true },
        On { program: "ppc64", cpu: "750_v3.1-powerpc64-cpu", order: Order::Big, usual: false },
    ],
    ram: Some("ppc_heathrow.ram"),
    firmware: &[("ppc", "openbios-ppc"), ("ppc64", "openbios-ppc")],
    make: old,
    ..Board::PLAIN
};
pub static MAC99: Board = Board {
    name: "mac99",
    about: "Mac99 based PowerMac",
    on: &[
        On { program: "ppc", cpu: "7400_v2.9-powerpc-cpu", order: Order::Big, usual: false },
        On { program: "ppc64", cpu: "970fx_v3.1-powerpc64-cpu", order: Order::Big, usual: false },
    ],
    ram: Some("ppc_core99.ram"),
    options: &[VIA],
    firmware: &[("ppc", "openbios-ppc"), ("ppc64", "openbios-ppc")],
    make: new,
    ..Board::PLAIN
};

/// Where the number of an item is written, and after it what it holds is read.
pub(crate) const FILES: u64 = 0xf000_0510;
const NVRAM: usize = 0x2000;
/// Where that of the new ones is, inside of the firmware.
const NVRAM_AT: u64 = 0xfff0_4000;
const UNI_NORTH: u64 = 0xf800_0000;

/// How fast things go, in hertz: the time base of the processor, the processor and its bus.
struct Speeds {
    timebase: u32,
    processor: u32,
    bus: u32,
}
const OLD_SPEEDS: Speeds = Speeds { timebase: 16_600_000, processor: 266_000_000, bus: 66_000_000 };
const NEW_SPEEDS: Speeds = Speeds { timebase: 25_000_000, processor: 900_000_000, bus: 100_000_000 };

/// The items that only the firmware of these machines has, as the original answers.
pub(crate) mod own {
    use super::key::LOCAL;
    pub const WIDTH: u16 = LOCAL;
    pub const HEIGHT: u16 = LOCAL + 1;
    pub const DEPTH: u16 = LOCAL + 2;
    pub const TIMEBASE: u16 = LOCAL + 3;
    pub const PROCESSOR: u16 = LOCAL + 4;
    /// Where the nvram is, only in the new ones.
    pub const NVRAM: u16 = LOCAL + 8;
    pub const BUS: u16 = LOCAL + 9;
    /// What the bus of input devices hangs from: 0, 1 and 2.
    pub const VIA: u16 = LOCAL + 0xb;
}
/// Which machine it is, for the firmware.
mod id {
    pub const OLD: u16 = 2;
    pub const NEW: u16 = 1;
    pub const NEW_U3: u16 = 3;
}

/// The inputs of a processor of these.
pub(crate) mod processor {
    pub const RESET: u16 = 0;
    pub const MACHINE_CHECK: u16 = 3;
    /// In a 970.
    pub const MACHINE_CHECK_970: u16 = 4;
    pub const INTERRUPT: u16 = 5;
}

/// What enters the interrupt controller, in the old ones and in the new ones.
struct Inputs {
    pci: u16,
    via: u16,
    /// Of the port B, that is the first, and of the port A.
    serial: [u16; 2],
}
const OLD: Inputs = Inputs { pci: 0x15, via: 0x12, serial: [0x10, 0xf] };
const NEW: Inputs = Inputs { pci: 0x1b, via: 0x19, serial: [0x24, 0x25] };
/// Those of two of the pins of the new ones.
const PINS: [(u16, u16); 2] = [(1, 0x2f), (9, 0x37)];

/// How its bus of input devices hangs.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Via {
    Cuda,
    Pmu,
    PmuAdb,
}

fn number(kind: &'static str, n: u64) -> Value {
    Value::Number(kind, n)
}

/// The kind of what a processor has around.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Family {
    /// 60x and the ones after them.
    Classic,
    Is970,
}
pub(crate) fn family(model: &str) -> Option<Family> {
    let name = model.split(',').next().unwrap_or_default().to_ascii_lowercase();
    if name.starts_with("970") {
        return Some(Family::Is970);
    }
    let classic = ["60", "74", "75", "g2", "mgt560", "mpc82", "mpc83", "e300", "vger", "apollo", "arthur", "goldfinger", "lonestar", "nitro", "sirocco", "typhoon", "vaillant", "conan"];
    (classic.iter().any(|c| name.starts_with(c)) || ["g3", "g4", "max", "e600"].contains(&name.as_str())).then_some(Family::Classic)
}

/// The first letter that says where to start from that this machine has.
fn first(turns: &Turns, last: char, name: &str) -> Result<u8, Refused> {
    let found = turns.order.as_deref().unwrap_or("cd").chars().find(|c| ('c'..=last).contains(c));
    found.map(|c| c as u8).ok_or_else(|| Refused::new(format!("No valid boot device for {name} machine")))
}

/// What it starts from, that may be another one after the first time.
pub(crate) struct Device {
    first: u8,
    then: u8,
    began: Arc<AtomicBool>,
}
impl Device {
    /// Only the first letter of each, as in the original.
    pub fn of(w: &Wanted, device: u8) -> Device {
        let letter = |t: &Option<String>| t.as_ref().and_then(|t| t.bytes().next());
        Device { first: letter(&w.boot.once).unwrap_or(device), then: if w.boot.once.is_some() { letter(&w.boot.order).unwrap_or(b'c') } else { device }, began: w.boot.began.clone() }
    }
}
impl Source for Device {
    fn len(&self) -> std::io::Result<u64> {
        Ok(2)
    }
    fn read(&self, at: u64, out: &mut [u8]) -> std::io::Result<()> {
        let all = [if self.began.load(Ordering::SeqCst) { self.then } else { self.first }, 0];
        for (to, n) in out.iter_mut().zip(at..) {
            *to = usize::try_from(n).ok().and_then(|n| all.get(n)).copied().unwrap_or(0);
        }
        Ok(())
    }
}

/// Where the program of the firmware goes: each piece of it with its address.
pub(crate) fn firmware(w: &Wanted, at: u64, size: u64) -> Result<Vec<(u64, Vec<u8>)>, Refused> {
    let bad = |name: &str, why: &str| Refused::new(format!("could not load PowerPC bios '{name}'{why}"));
    let file = match &w.firmware {
        Firmware::Given(file) => file,
        // To look at the board nothing has to run.
        Firmware::Usual if w.held => return Ok(Vec::new()),
        Firmware::Usual => return Err(bad("openbios-ppc", ": it is not there")),
        Firmware::Nothing => return Err(bad("none", ": this machine does not begin without it")),
    };
    // More than the memory where it goes, for what a file has besides.
    let bytes = program::whole(file.as_ref(), size * 4)?;
    if !program::is_elf(&bytes) {
        if bytes.len() as u64 > size {
            return Err(bad("given", &format!(": it has {} bytes and there is room for {size}", bytes.len())));
        }
        return Ok(vec![(at, bytes)]);
    }
    let elf = program::elf(&bytes)?;
    if elf.machine != PPC || elf.order != Order::Big {
        return Err(bad("given", ": it is not of this processor"));
    }
    // In a file of 32 bits the address may come with its sign.
    Ok(elf.pieces.iter().map(|p| (p.at & 0xffff_ffff, p.bytes.to_vec())).collect())
}
/// The processor of a program of 32 bits.
const PPC: u16 = 20;

/// Where a kernel goes, and what is left between the things after it.
const KERNEL: u64 = 0x100_0000;
const GAP: u64 = 0x10_0000;
const PAGE: u64 = 0x1000;

/// Where the pieces of a start are, for the firmware. All of them 0 without a kernel.
#[derive(Default)]
struct Start {
    kernel: (u32, u32),
    disk: (u32, u32),
    line: u32,
}

/// Puts a kernel in the memory, with its disk and its line.
fn start(given: &Kernel, memory: u64, begins: &mut Vec<(u64, Arc<[u8]>)>) -> Result<Start, Refused> {
    let no_room = || Refused::new("the kernel does not fit in the memory");
    let room = memory.checked_sub(KERNEL).ok_or_else(no_room)?;
    let bytes = program::whole(given.kernel.as_ref(), room)?;
    let mut put = |at: u64, bytes: Vec<u8>| {
        if at.checked_add(bytes.len() as u64).is_none_or(|end| end > memory) {
            return Err(no_room());
        }
        begins.push((at, bytes.into()));
        Ok(())
    };
    let len = if program::is_elf(&bytes) {
        let elf = program::elf(&bytes)?;
        if elf.machine != PPC || elf.order != Order::Big {
            return Err(Refused::new("the kernel is not of this processor"));
        }
        let (mut low, mut high) = (u64::MAX, 0);
        for p in &elf.pieces {
            let at = (p.at & 0x0fff_ffff) + KERNEL;
            let end = at.checked_add(p.len).filter(|end| *end <= memory).ok_or_else(no_room)?;
            (low, high) = (low.min(at), high.max(end));
            put(at, p.bytes.to_vec())?;
        }
        high.saturating_sub(low)
    } else if matches!(bytes.get(..4), Some([_, _, 1, 7 | 8 | 0xb])) {
        return Err(Refused::new("a kernel in the older format a.out is not there yet"));
    } else {
        let len = bytes.len() as u64;
        put(KERNEL, bytes)?;
        len
    };
    let after = |from: u64| from.next_multiple_of(PAGE);
    let mut free = after(KERNEL + len + GAP);
    let mut disk = (0, 0);
    if let Some(file) = &given.disk {
        let bytes = program::whole(file.as_ref(), memory.saturating_sub(free))?;
        disk = (free as u32, bytes.len() as u32);
        put(free, bytes)?;
        free = after(free + u64::from(disk.1));
    }
    let mut line = given.line.clone().into_bytes();
    line.truncate(PAGE as usize - 1);
    line.push(0);
    put(free, line)?;
    Ok(Start { kernel: (KERNEL as u32, len as u32), disk, line: free as u32 })
}

/// Several buses, of which the first is the one of who says none.
pub(crate) struct Several(pub Vec<Root>);
impl Buses for Several {
    fn add(&mut self, name: &str, kind: &Kind, options: Options) -> Result<Arc<Slot>, Refused> {
        let bus = options.fitting::<u16>("bus")?.unwrap_or(0);
        let root = self.0.iter_mut().find(|r| r.bus().number() == bus).ok_or_else(|| Refused::new(format!("{name}: there is no such bus")))?;
        root.add(name, kind, options)
    }
}

/// A bridge, and how it is called with its host.
struct Bridge {
    which: Which,
    bus: u16,
    host: &'static str,
    name: &'static str,
    /// The beginning of the names of its pieces.
    pieces: &'static str,
    config: (u64, u64),
    /// Where its memory and its ports are seen.
    shows: Option<((u64, u64), (u64, u64))>,
}
const GRACKLE: Bridge =
    Bridge { which: Which::Grackle, bus: 0, host: "grackle-pcihost", name: "grackle", pieces: "pci", config: (0xfec0_0000, 0xfee0_0000), shows: Some(((0x8000_0000, 0x7e00_0000), (0xfe00_0000, 0x20_0000))) };
const U3: Bridge =
    Bridge { which: Which::U3, bus: 0, host: "u3-agp-pcihost", name: "u3-agp", pieces: "unin-pci", config: (0xf080_0000, 0xf0c0_0000), shows: Some(((0x8000_0000, 0x7000_0000), (0xf200_0000, 0x80_0000))) };
/// The one of the cards is the last that is made, and the first for who says no bus.
const NORTH: [Bridge; 3] = [
    Bridge { which: Which::Graphics, bus: 1, host: "uni-north-agp-pcihost", name: "uni-north-agp", pieces: "unin-agp", config: (0xf080_0000, 0xf0c0_0000), shows: None },
    Bridge { which: Which::Inside, bus: 2, host: "uni-north-internal-pci-pcihost", name: "uni-north-internal-pci", pieces: "unin-pci", config: (0xf480_0000, 0xf4c0_0000), shows: None },
    Bridge { which: Which::Cards, bus: 0, host: "uni-north-pci-pcihost", name: "uni-north-pci", pieces: "unin-pci", config: (0xf280_0000, 0xf2c0_0000), shows: Some(((0x8000_0000, 0x1000_0000), (0xf200_0000, 0x80_0000))) },
];

impl Bridge {
    /// With its number among those of the machine.
    fn put(&self, b: &mut Build, n: usize) -> Result<(Arc<Slot>, Root), Refused> {
        let host = b.unnamed();
        let address = match self.which {
            Which::Grackle => Some(0x8000_0000),
            Which::Cards => Some(0xf200_0000),
            _ => None,
        };
        let mut values = Build::device([]);
        values.extend(address.map(|at| ("ofw-addr".to_string(), number("uint32", at))));
        b.thing(&host, self.host, values);
        b.thing(format!("{host}/pci.{n}"), "PCI", Vec::new());
        // Grackle has only a register in each place, and the others are seen over and over in a page.
        let (index, data) = if self.which == Which::Grackle { ("pci-conf-idx", "pci-data-idx") } else { ("conf-idx", "conf-data") };
        let named = |piece: &str| if self.which == Which::Grackle { piece.to_string() } else { format!("{}-{piece}", self.pieces) };
        b.region(&host, &named(index), self.config.0, PAGE, 0);
        b.region(&host, &named(data), self.config.1, PAGE, 0);
        if let Some((memory, ports)) = self.shows {
            let name = |piece: &str| format!("{}-{piece}", self.pieces);
            b.region(&host, &name("hole"), memory.0, memory.1, 0);
            b.region(&host, &name("isa-mmio"), ports.0, ports.1, 0);
        }
        let bus = Bus::new(self.bus)?;
        let seat = Seat { bus, devfn: self.which.devfn(), link: Link::Pci, zero: true, ..Seat::new(Bus::ROOT, 0, 0) };
        let setup = mac_pci::Setup { which: self.which, config: self.config, memory: self.shows.map(|s| s.0), ports: self.shows.map(|s| s.1) };
        let path = b.unnamed();
        let slot = b.chip(&path, Made::of::<Pci<MacPci>>((seat, setup))?, self.name, &[], [])?;
        let root = Root::new(&b.made.machine, &slot, Link::Pci)?.of(bus).with_zero().having(seat, &slot);
        Ok((slot, root))
    }
}

/// Everything that is the same in both.
struct Common<'a> {
    b: Build,
    w: &'a Wanted,
    family: Family,
}

fn begin<'a>(w: &'a Wanted, model: &str, bus: &str) -> Result<Common<'a>, Refused> {
    let mut b = Build::new(vec![Part { start: 0, len: w.memory, file: None, read_only: false }], w.held)?;
    let model = w.cpu.clone().unwrap_or_else(|| model.into());
    let family = family(&model).ok_or_else(|| Refused::new(format!("Bus model not supported on {bus}")))?;
    let kind = format!("{}-{}-cpu", model.split(',').next().unwrap_or_default(), if w.program == "ppc" { "powerpc" } else { "powerpc64" });
    let path = b.unnamed();
    b.thing(&path, kind, Build::device([]));
    for n in 0..if family == Family::Is970 { 7 } else { 8 } {
        b.thing(format!("{path}/unnamed-gpio-in[{n}]"), "irq", Vec::new());
    }
    b.made.processors.push(Processor { path, model, options: Vec::new(), lines: Vec::new() });
    Ok(Common { b, w, family })
}

impl Common<'_> {
    /// Mac-IO, with those of its devices that both have. Gives its path too.
    fn macio(&mut self, root: &mut Root, place: u8, new: bool, speeds: &Speeds, via: Via) -> Result<String, Refused> {
        let b = &mut self.b;
        let seat = Seat { link: Link::Pci, zero: true, ..Seat::new(root.bus(), place, 0) };
        let path = b.unnamed();
        let name = if new { "macio-newworld" } else { "macio-oldworld" };
        let mut values = vec![("frequency".to_string(), number("uint64", speeds.timebase.into()))];
        if new {
            values.push(("has-pmu".into(), Value::Yes(via != Via::Cuda)));
            values.push(("has-adb".into(), Value::Yes(via != Via::Pmu)));
        }
        let slot = b.chip(&path, Made::of::<Pci<Macio>>((seat, macio::Setup { new }))?, name, &[], [])?;
        if let Some(last) = b.made.things.iter_mut().find(|t| t.path == path) {
            last.values.extend(values);
        }
        root.has(seat, &slot)?;
        b.thing(format!("{path}/macio.0"), "macio-bus", Vec::new());
        Ok(path)
    }
    /// One of its devices, at this place of its area.
    fn inside<const N: usize>(&mut self, path: &str, made: Made, kind: &str, at: &[u64], values: [(&str, Value); N]) -> Result<Arc<Slot>, Refused> {
        let slot = self.b.chip(path, made, kind, &[], values)?;
        for (n, at) in (0..).zip(at) {
            self.b.made.machine.place(&slot, n, Some((INSIDE, *at)));
        }
        Ok(slot)
    }
    /// The DMA, the serial ports, and Cuda or the PMU.
    fn devices(&mut self, macio: &str, pic: &Arc<Slot>, to: &Inputs, speeds: &Speeds, via: Via) -> Result<(), Refused> {
        // Nobody has a channel until the controllers of disks are there.
        self.inside(&format!("{macio}/dbdma"), Made::of::<Dbdma>(mac_dbdma::Setup { used: 0 })?, "mac-dbdma", &[macio::at::DMA], [])?;
        let setup = escc::Setup { shift: 4, swapped: false, disabled: false, legacy: true };
        let values = [("disabled", number("uint32", 0)), ("frequency", number("uint32", 3_686_400)), ("it_shift", number("uint32", 4)), ("bit_swap", Value::Yes(false)), ("chnBtype", number("uint32", 0)), ("chnAtype", number("uint32", 0))];
        let serial = self.inside(&format!("{macio}/escc"), Made::of::<Escc>(setup)?, "escc", &[macio::at::SERIAL, macio::at::SERIAL_BEFORE], values)?;
        for (line, enters) in (0..).zip(to.serial) {
            self.b.join(&serial, line, pic, enters);
        }
        // The first of the ports is A, and both have the same device.
        for _ in 0..self.w.serials.unwrap_or(1).min(2) {
            self.b.made.serials.push(serial.clone());
        }
        let timebase = u64::from(speeds.timebase);
        let (path, slot) = if via == Via::Cuda {
            let path = format!("{macio}/cuda");
            let slot = self.inside(&path, Made::of::<Cuda>(cuda::Setup { timebase })?, "cuda", &[macio::at::VIA], [("timebase-frequency", number("uint64", timebase))])?;
            (path, slot)
        } else {
            let path = format!("{macio}/pmu");
            let slot = self.inside(&path, Made::of::<ViaPmu>(via_pmu::Setup { bus: via == Via::PmuAdb })?, "via-pmu", &[macio::at::VIA], [("has-adb", Value::Yes(via == Via::PmuAdb))])?;
            (path, slot)
        };
        self.b.join(&slot, 0, pic, to.via);
        if via != Via::Cuda {
            let pins = self.inside(&format!("{macio}/gpio"), Made::of::<MacioGpio>(())?, "macio-gpio", &[macio::at::PINS], [])?;
            for (line, enters) in PINS {
                self.b.join(&pins, line, pic, enters);
            }
            self.b.join(&slot, via_pmu::PIN, &pins, macio_gpio::POWER);
        }
        if via != Via::Pmu {
            // Both are inside of what has their bus.
            input_devices(&mut self.b, &path);
        }
        Ok(())
    }
    /// The files for the firmware, and the firmware.
    fn end(mut self, machine: u16, speeds: &Speeds, device: impl FnOnce() -> Result<u8, Refused>, rom: (u64, u64, &str), more: &[(u16, u32)], buses: Vec<Root>) -> Result<board::Made, Refused> {
        let w = self.w;
        let (start, device) = match &w.kernel {
            Some(k) => (start(k, w.memory, &mut self.b.made.begins)?, b'm'),
            None => (Start::default(), device()?),
        };
        let mut items = fw_cfg::Setup { dma: false, width: Size::One, files: w.files.clone(), ..fw_cfg::Setup::default() };
        items.items.insert(key::UUID, Item::bytes(w.uuid));
        items.number(key::RAM_SIZE, w.memory.to_le_bytes());
        for (key, n) in [
            (key::NB_CPUS, w.cpus as u16),
            (key::MAX_CPUS, w.shape().most as u16),
            (key::MACHINE_ID, machine),
            (own::WIDTH, 800),
            (own::HEIGHT, 600),
            (own::DEPTH, 32),
        ] {
            items.number(key, n.to_le_bytes());
        }
        items.number(key::BOOT_MENU, u16::from(w.boot.menu).to_le_bytes());
        items.items.insert(key::BOOT_DEVICE, Item::Fixed(Arc::new(Device::of(w, device))));
        let numbers = [
            (key::KERNEL_ADDR, start.kernel.0),
            (key::KERNEL_SIZE, start.kernel.1),
            (key::KERNEL_CMDLINE, start.line),
            (key::INITRD_ADDR, start.disk.0),
            (key::INITRD_SIZE, start.disk.1),
            (own::TIMEBASE, speeds.timebase),
            (own::PROCESSOR, speeds.processor),
            (own::BUS, speeds.bus),
        ];
        for (key, n) in numbers.iter().chain(more) {
            items.number(*key, n.to_le_bytes());
        }
        generic::files_by_letters(&mut self.b, FILES, items)?;
        let (at, size, name) = rom;
        let pieces = firmware(w, at, size)?;
        self.b.rom(at, size, &pieces.iter().map(|(at, bytes)| (*at, &bytes[..])).collect::<Vec<_>>())?;
        self.b.region("/machine/unattached", name, at, size, 0);
        self.b.made.buses = Some(Box::new(Several(buses)));
        Ok(self.b.made)
    }
}
/// The keyboard and the mouse of a desktop bus.
fn input_devices(b: &mut Build, path: &str) {
    b.thing(format!("{path}/adb.0"), "apple-desktop-bus", Vec::new());
    for kind in ["adb-keyboard", "adb-mouse"] {
        let own = b.unnamed();
        b.thing(own, kind, Build::device([("parent_bus", Value::Link("bus", format!("{path}/adb.0")))]));
    }
}

fn no_flash(w: &Wanted) -> Result<(), Refused> {
    if w.flashes.iter().any(Option::is_some) { Err(Refused::new("a drive for the nvram is not there yet in this board")) } else { Ok(()) }
}

fn old(w: &Wanted) -> Result<board::Made, Refused> {
    if w.memory > 2047 << 20 {
        return Err(Refused::new(format!("Too much memory for this machine: {} MB, maximum 2047 MB", w.memory >> 20)));
    }
    no_flash(w)?;
    const BUS: &str = "OldWorld Mac machine";
    let mut c = begin(w, "750_v3.1", BUS)?;
    if c.family != Family::Classic {
        return Err(Refused::new(format!("Bus model not supported on {BUS}")));
    }
    let (bridge, mut root) = GRACKLE.put(&mut c.b, 0)?;
    let macio = c.macio(&mut root, 16, false, &OLD_SPEEDS, Via::Cuda)?;
    let pic = c.inside(&format!("{macio}/pic"), Made::of::<Heathrow>(())?, "heathrow", &[macio::at::HEATHROW], [])?;
    c.b.interrupt(&pic, 0, 0, processor::INTERRUPT);
    for n in 0..4 {
        c.b.join(&bridge, n, &pic, OLD.pci + n);
    }
    c.devices(&macio, &pic, &OLD, &OLD_SPEEDS, Via::Cuda)?;
    let setup = macio_nvram::Setup { shift: 4, contents: macio_nvram::partitions(NVRAM, &[])? };
    let values = [("size", number("uint32", NVRAM as u64)), ("it_shift", number("uint32", 4))];
    c.inside(&format!("{macio}/nvram"), Made::of::<MacioNvram>(setup)?, "macio-nvram", &[macio::at::NVRAM], values)?;
    c.end(id::OLD, &OLD_SPEEDS, || first(&w.boot, 'd', "G3 Beige"), (0xffc0_0000, 4 << 20, "ppc_heathrow.bios"), &[], vec![root])
}

fn new(w: &Wanted) -> Result<board::Made, Refused> {
    if w.memory > 2 << 30 {
        return Err(Refused::new("RAM size more than 2 GiB is not supported"));
    }
    no_flash(w)?;
    let via = match w.options.text("via") {
        None | Some("cuda") => Via::Cuda,
        Some("pmu") => Via::Pmu,
        Some("pmu-adb") => Via::PmuAdb,
        Some(_) => return Err(Refused::new("Invalid via value\nValid values are cuda, pmu, pmu-adb.")),
    };
    let mut c = begin(w, if w.program == "ppc" { "7400_v2.9" } else { "970fx_v3.1" }, "mac99 machine")?;
    let path = c.b.unnamed();
    c.b.plain(&path, &uni_north::KIND, &[Some(UNI_NORTH)], [])?;
    let bridges: &[Bridge] = if c.family == Family::Is970 { &[U3] } else { &NORTH };
    let mut all = Vec::new();
    for (n, bridge) in bridges.iter().enumerate() {
        all.push(bridge.put(&mut c.b, n)?);
    }
    // The first one is that of the cards.
    all.reverse();
    let (hosts, mut roots): (Vec<_>, Vec<_>) = all.into_iter().unzip();
    let Some(root) = roots.first_mut() else { return Err(Refused::new("this machine has no bus")) };
    // The bridge is in 11, and this one goes in the first place that is free.
    let macio = c.macio(root, 12, true, &NEW_SPEEDS, via)?;
    let setup = openpic::Setup { model: Model::KeyLargo, processors: 1 };
    let pic = c.inside(&format!("{macio}/pic"), Made::of::<Openpic>(setup)?, "openpic", &[macio::at::OPENPIC, macio::at::OPENPIC], [("model", number("uint32", Model::KeyLargo as u64)), ("nb_cpus", number("uint32", 1))])?;
    // What a processor sees as its own is over the registers of all.
    c.b.made.machine.rank(&pic, 1, 1);
    let check = if c.family == Family::Is970 { processor::MACHINE_CHECK_970 } else { processor::MACHINE_CHECK };
    for (line, enters) in
        [(openpic::output::ORDINARY, processor::INTERRUPT), (openpic::output::CRITICAL, processor::INTERRUPT), (openpic::output::MACHINE_CHECK, check), (openpic::output::RESET, processor::RESET)]
    {
        c.b.interrupt(&pic, line.into(), 0, enters);
    }
    for host in &hosts {
        for n in 0..4 {
            c.b.join(host, n, &pic, NEW.pci + n);
        }
    }
    c.devices(&macio, &pic, &NEW, &NEW_SPEEDS, via)?;
    let path = c.b.unnamed();
    let setup = macio_nvram::Setup { shift: 1, contents: macio_nvram::partitions(NVRAM, &[])? };
    let nvram = c.b.chip(&path, Made::of::<MacioNvram>(setup)?, "macio-nvram", &[Some(NVRAM_AT)], [("size", number("uint32", NVRAM as u64)), ("it_shift", number("uint32", 1))])?;
    c.b.made.machine.rank(&nvram, 0, 1);
    let machine = if c.family == Family::Is970 { id::NEW_U3 } else { id::NEW };
    let more = [(own::NVRAM, NVRAM_AT as u32), (own::VIA, via as u32)];
    c.end(machine, &NEW_SPEEDS, || first(&w.boot, 'f', "Mac99"), (0xfff0_0000, 1 << 20, "ppc_core99.bios"), &more, roots)
}

#[cfg(test)]
mod tests;
