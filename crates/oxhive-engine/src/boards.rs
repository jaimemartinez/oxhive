// Own
//! The machines that can be asked for. One more is one more line in `BOARDS`.
use oxhive_engine_base::{Machine, Made as New, Memory, Options, Order, Part, Refused, Reset, Setup, Sink, Space};
use oxhive_engine_boards::Pc;
use oxhive_engine_boot::fw_cfg::{self, FwCfg, Item};
use oxhive_engine_boot::{given, pc as told};
use oxhive_engine_drives::ata;
use oxhive_engine_pci::host;
use crate::ide::Cables;
use std::collections::BTreeMap;
use std::sync::Arc;

/// What a person asks of any machine.
#[derive(Clone, Default)]
pub struct Wanted {
    /// In bytes. `None` if nothing was said.
    pub memory: Option<u64>,
    /// Its clock is moved by a test.
    pub held: bool,
    /// How many processors.
    pub cpus: u32,
    /// What `-rtc` says.
    pub clock: Option<oxhive_engine_chips::rtc::Setup>,
    /// The program that is run first.
    pub firmware: Vec<u8>,
    /// How many serial ports.
    pub serials: Option<usize>,
    pub smm: Option<bool>,
    /// No more memory than this under 4 GiB.
    pub most_below: Option<u64>,
    /// A Linux for the firmware to start. Without firmware it begins by itself (`linux`).
    pub kernel: Option<given::Kernel>,
    /// Files for the firmware, by name.
    pub files: BTreeMap<String, Item>,
    /// The port where the firmware tells what it does.
    pub debug: Option<u16>,
    /// The drives of the controller of the board, each one in its place.
    pub drives: Vec<Option<ata::Setup>>,
}

/// A machine as its board leaves it.
pub struct Made {
    pub machine: Arc<Machine>,
    /// If it is a PC, that takes more devices.
    pub pc: Option<Pc>,
}
impl From<Arc<Machine>> for Made {
    fn from(machine: Arc<Machine>) -> Made {
        Made { machine, pc: None }
    }
}

/// Where the lines of a board go when the kernel has the controllers.
pub struct Joined {
    /// The interrupts, each one by its number.
    pub lines: Arc<dyn Sink>,
    /// The line 0: a message for each SMI, as `oxhive_engine_pci::lpc` says.
    pub orders: Arc<dyn Sink>,
    /// High while the 8254 has to be quiet.
    pub quiet: Arc<dyn Sink>,
    /// The kernel uses these places of the memory: from where on, and how much.
    pub taken: Vec<(u64, u64)>,
}

/// When the kernel has the controllers of interrupts: asked for with the machine that has just been made, and with what a processor sees in SMM if it has it, it gives where the lines go. Without it the board puts controllers of ours.
pub type Kernel<'a> = Option<&'a dyn Fn(&Arc<Machine>, Option<Space>) -> Result<Joined, Refused>>;

pub struct Board {
    pub name: &'static str,
    /// How many processors it can have.
    pub cpus: u32,
    pub order: Order,
    /// The controller of drives that it has.
    pub ide: Cables,
    /// The machine with its devices joined and in their places. The first reset and the processors come after it.
    pub make: fn(&Wanted, Kernel<'_>) -> Result<Made, Refused>,
}

impl Board {
    /// It has nothing but its memory, and any architecture has it.
    pub fn is_bare(&self) -> bool {
        self.name == "none"
    }
    /// Whether this program, with the name that it was called by, makes it.
    pub fn is_here(&self) -> bool {
        self.is_bare() || matches!(crate::orders::architecture(), "x86_64" | "i386")
    }
}

/// What a PC has if nobody says how much.
pub const MEMORY: u64 = 128 << 20;

pub static BOARDS: &[Board] = &[
    Board { name: "none", cpus: 1, order: Order::Little, ide: Cables { cables: 0, each: 0, path: "" }, make: none },
    Board { name: "q35", cpus: 255, order: Order::Little, ide: Cables { cables: 6, each: 1, path: "/pci@i0cf8/pci8086,2922@1f,2" }, make: q35 },
    Board { name: "pc", cpus: 255, order: Order::Little, ide: Cables { cables: 2, each: 2, path: "/pci@i0cf8/ide@1,1" }, make: i440fx },
];

/// The two PCs.
fn q35(w: &Wanted, kernel: Kernel<'_>) -> Result<Made, Refused> {
    pc(oxhive_engine_boards::q35, w, kernel)
}
fn i440fx(w: &Wanted, kernel: Kernel<'_>) -> Result<Made, Refused> {
    pc(oxhive_engine_boards::i440fx, w, kernel)
}
fn pc(make: fn(oxhive_engine_boards::Wanted) -> Result<Pc, Refused>, w: &Wanted, kernel: Kernel<'_>) -> Result<Made, Refused> {
    let part = Part { start: 0, len: w.memory.unwrap_or(MEMORY), file: None, read_only: false };
    let smm = w.smm.unwrap_or(true);
    let pc = make(oxhive_engine_boards::Wanted {
        memory: vec![part],
        most_below: w.most_below,
        firmware: w.firmware.clone(),
        serials: w.serials.unwrap_or(1),
        smm,
        cpus: w.cpus,
        clock: w.clock.clone(),
        kernel: kernel.is_some(),
        held: w.held,
        drives: w.drives.clone(),
        ..Default::default()
    })?;
    let mut taken = Vec::new();
    if let Some(kernel) = kernel {
        if w.firmware.is_empty() && w.kernel.is_none() {
            return Err(Refused::new("there is no firmware: -bios has to be given, or a -kernel that begins without it"));
        }
        let to = kernel(&pc.machine, smm.then_some(host::SMM))?;
        pc.interrupts(to.lines);
        pc.orders(to.orders)?;
        if let Some(hpet) = &pc.hpet
            && let Some(l) = hpet.shape().lines_out.iter().find(|l| l.name == "replaces")
        {
            pc.machine.join_sink(hpet, l.first, to.quiet, 0);
        }
        taken = to.taken;
    }
    if let Some(port) = w.debug {
        pc.chip("debugcon", &oxhive_engine_chips::debugcon::KIND, &Options::default(), &[(0, port.into())], &[])?;
    }
    if !w.firmware.is_empty() {
        tell(&pc, w, taken)?;
    }
    Ok(Made { machine: pc.machine.clone(), pc: Some(pc) })
}

/// What the firmware reads of the machine.
fn tell(pc: &Pc, w: &Wanted, taken: Vec<(u64, u64)>) -> Result<(), Refused> {
    let mut door = pc.machine.door();
    let hpet = pc.hpet.is_some().then(|| {
        let mut can = [0; 4];
        door.read(Space::MEMORY, HPET, &mut can);
        (u32::from_le_bytes(can), HPET)
    });
    let told = told::Told { below: pc.below, above: pc.above, taken, cpus: w.cpus.max(1).try_into().map_err(|_| Refused::new("there are too many processors"))?, hpet, ..Default::default() };
    let mut items = fw_cfg::Setup { files: w.files.clone(), ..Default::default() };
    told::tell(&mut items, &told);
    if let Some(kernel) = &w.kernel {
        // Under 4 GiB, so it fits.
        given::give(&mut items, kernel, pc.below.saturating_sub(told::FOR_TABLES) as u32)?;
    }
    let slot = pc.machine.add("fw_cfg", New::of::<FwCfg>(items)?)?;
    for (area, port) in told::PORTS {
        pc.machine.place(&slot, area, Some((Space::PORTS, port)));
    }
    // The memory of the clock lasts over a reset, also the first one.
    if let Some(clock) = pc.machine.slot("rtc") {
        pc.machine.reset(&clock, Reset::On);
        told::write_clock(&told, &mut pc.machine.door());
    }
    Ok(())
}
const HPET: u64 = 0xfed0_0000;

/// Memory if it is asked for, and nothing else.
fn none(w: &Wanted, _: Kernel<'_>) -> Result<Made, Refused> {
    if w.cpus > 1 {
        return Err(Refused::new(format!("Invalid SMP CPUs {}. The max CPUs supported by machine 'none' is 1", w.cpus)));
    }
    let parts = w.memory.filter(|m| *m > 0).map(|len| Part { start: 0, len, file: None, read_only: false });
    Ok(Machine::new(Setup { memory: Memory::new(parts.into_iter().collect())?, held: w.held, nobody_in_ports: 0xff, nobody: 0 }).into())
}
