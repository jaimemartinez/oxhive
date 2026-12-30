// Own
// Spec: docs/engine-specs/objects.md
//! What a board says of itself, what a person asks of it, and what it gives. README.md says how one is added.
use crate::e500::{MPC8544DS, PPCE500};
use crate::amiga::{AMIGAONE, PEGASOS2};
use crate::mac::{G3BEIGE, MAC99};
use crate::powernv::{POWERNV8, POWERNV9, POWERNV10, RAINIER};
use crate::ppc4xx::{BAMBOO, SAM460EX};
use crate::prep::PREP;
use crate::pseries::VERSIONS as PSERIES;
use crate::virtex::VIRTEX_ML507;
use crate::{avr, loongarch, riscv};
use oxhive_engine_base::{Kind, Machine, Memory, Opt, Options, Order, Refused, Sink, Slot};
use oxhive_engine_boot::fw_cfg::Item;
use oxhive_engine_boot::given::{Kernel, Shared};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

/// All of them but the PCs. One more is one more line.
pub static BOARDS: &[&Board] = &[&PSERIES[0], &PSERIES[1], &PSERIES[2], &PSERIES[3], &PSERIES[4], &PSERIES[5], &PSERIES[6], &PSERIES[7], &PSERIES[8], &PSERIES[9], &PSERIES[10], &PSERIES[11], &PSERIES[12], &PSERIES[13], &PSERIES[14], &PSERIES[15], &PSERIES[16], &PSERIES[17], &PSERIES[18], &PSERIES[19], &PSERIES[20], &POWERNV8, &POWERNV9, &POWERNV10, &RAINIER, &BAMBOO, &SAM460EX, &PPCE500, &MPC8544DS, &VIRTEX_ML507, &G3BEIGE, &MAC99, &PREP, &AMIGAONE, &PEGASOS2, &avr::BOARDS[0], &avr::BOARDS[1], &avr::BOARDS[2], &avr::BOARDS[3], &riscv::VIRT, &loongarch::VIRT];

/// A program that makes this board, by the name that `query-target` gives.
#[derive(Clone, Copy, Debug)]
pub struct On {
    pub program: &'static str,
    /// The type of its processors if nobody chooses, as `rv64-riscv-cpu`. Empty if it has none.
    pub cpu: &'static str,
    pub order: Order,
    /// The one that this program makes if nobody says which.
    pub usual: bool,
}

/// A machine that can be asked for. With `..Board::PLAIN` a field that comes later touches no board.
#[derive(Clone, Copy)]
pub struct Board {
    pub name: &'static str,
    pub aliases: &'static [&'static str],
    /// One line for a person.
    pub about: &'static str,
    /// Empty: all of them.
    pub on: &'static [On],
    /// Which models it takes, by their names in `-cpu`. Empty: all those of the program.
    pub models: &'static [&'static str],
    /// How many processors: the least, the most, and if nobody says.
    pub cpus_least: u32,
    pub cpus: u32,
    pub cpus_usual: u32,
    /// How much memory if nobody says, in bytes.
    pub memory: u64,
    /// Another amount is refused.
    pub memory_fixed: bool,
    /// The name of its memory (`default-ram-id`).
    pub ram: Option<&'static str>,
    /// What can be said after `-machine NAME,`, besides what is of all of them.
    pub options: &'static [Opt],
    pub acpi: bool,
    /// The memory of a node can be said by its size alone (`numa-mem-supported`).
    pub numa: bool,
    /// It can have nodes, and by what each of its processors is put in one.
    pub nodes: Option<By>,
    pub hotplugs_cpus: bool,
    pub deprecated: bool,
    /// The file of the program that is run first if nobody says another one, by who makes the board: one of those of the system.
    pub firmware: &'static [(&'static str, &'static str)],
    /// The machine with its devices joined and in their places. The first reset comes after it.
    pub make: fn(&Wanted) -> Result<Made, Refused>,
}

fn nobody(_: &Wanted) -> Result<Made, Refused> {
    Err(Refused::new("nobody has written how this board is made"))
}

impl Board {
    pub const PLAIN: Board = Board {
        name: "",
        aliases: &[],
        about: "",
        on: &[],
        models: &[],
        cpus_least: 1,
        cpus: 1,
        cpus_usual: 1,
        memory: 128 << 20,
        memory_fixed: false,
        ram: None,
        options: &[],
        acpi: false,
        numa: false,
        nodes: None,
        hotplugs_cpus: false,
        deprecated: false,
        firmware: &[],
        make: nobody,
    };

    pub fn is(&self, name: &str) -> bool {
        self.name == name || self.aliases.contains(&name)
    }
    pub fn on(&self, program: &str) -> Option<&'static On> {
        self.on.iter().find(|o| o.program == program)
    }
    pub fn is_of(&self, program: &str) -> bool {
        self.on.is_empty() || self.on(program).is_some()
    }
    pub fn firmware(&self, program: &str) -> Option<&'static str> {
        self.firmware.iter().find(|f| f.0 == program).map(|f| f.1)
    }
    pub fn order(&self, program: &str) -> Order {
        self.on(program).map_or(Order::Little, |o| o.order)
    }

    /// Looks at what is the same for all of them, and makes it.
    pub fn made(&self, w: &Wanted) -> Result<Made, Refused> {
        if w.cpus > self.cpus {
            return Err(Refused::new(format!("Invalid SMP CPUs {}. The max CPUs supported by machine '{}' is {}", w.cpus, self.name, self.cpus)));
        }
        if w.cpus < self.cpus_least {
            return Err(Refused::new(format!("Invalid SMP CPUs {}. The min CPUs supported by machine '{}' is {}", w.cpus, self.name, self.cpus_least)));
        }
        if self.memory_fixed && w.memory != self.memory {
            return Err(Refused::new(format!("Invalid RAM size, should be {}", amount(self.memory))));
        }
        if let Some(cpu) = &w.cpu
            && !self.models.is_empty()
        {
            let model = cpu.split(',').next().unwrap_or_default();
            if !self.models.contains(&model) {
                return Err(Refused::new(format!("Invalid CPU model: {model}\nThe valid models are: {}", self.models.join(", "))));
            }
        }
        (self.make)(w)
    }
}

/// In the largest unit that leaves nothing over.
fn amount(bytes: u64) -> String {
    let units = [(1 << 40, "TiB"), (1 << 30, "GiB"), (1 << 20, "MiB"), (1 << 10, "KiB")];
    units.iter().find(|(n, _)| bytes != 0 && bytes.is_multiple_of(*n)).map_or(format!("{bytes} B"), |(n, name)| format!("{} {name}", bytes / n))
}

/// The program that is run first.
#[derive(Clone, Default)]
pub enum Firmware {
    /// Nobody said anything, and it has none of its own, or its file (`Board::firmware`) is not there.
    #[default]
    Usual,
    /// `-bios none`.
    Nothing,
    /// As it is in its file, whatever that is.
    Given(Shared),
}

/// What a flash begins with. Where it is written to is for whoever has the drive.
#[derive(Clone)]
pub struct Contents {
    pub memory: Memory,
    /// In bytes.
    pub len: u64,
    pub writable: bool,
}

/// How its processors are put together: `most` is all of them, those that may come later too.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Shape {
    pub sockets: u32,
    pub cores: u32,
    pub threads: u32,
    pub most: u32,
}

/// What to start from, as letters in their order: `-boot`.
#[derive(Clone, Default)]
pub struct Turns {
    /// `None`: those of the board.
    pub order: Option<String>,
    /// Only for the first time.
    pub once: Option<String>,
    /// The firmware asks which one.
    pub menu: bool,
    /// The machine has started again: whoever starts it says so here, before its devices are reset.
    pub began: Arc<AtomicBool>,
}

/// How a person says which processor goes in a node.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum By {
    /// By its socket, its core and its thread.
    Places,
    /// By the number of the first processor of its core, with all those of it.
    Cores,
}
/// The nodes of a machine. Empty if nobody asked for them.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct Nodes {
    /// How much memory each one has, in bytes. Together they are all of it.
    pub memory: Vec<u64>,
    /// The node of each processor that there may be.
    pub of: Vec<u32>,
    /// How far each one is from each other one, by rows, or nothing.
    pub distances: Vec<u8>,
}
impl Nodes {
    pub fn of(&self, processor: u32) -> u32 {
        self.of.get(processor as usize).copied().unwrap_or(0)
    }
    /// As it was given, or 10 with itself and 20 with another.
    pub fn distance(&self, from: usize, to: usize) -> u8 {
        self.distances.get(from * self.memory.len() + to).copied().unwrap_or(if from == to { 10 } else { 20 })
    }
}

/// What a person asks for, once it is known of which board.
#[derive(Clone)]
pub struct Wanted {
    /// The name of the architecture, as `query-target` gives it.
    pub program: &'static str,
    /// In bytes.
    pub memory: u64,
    pub cpus: u32,
    /// `None`: one socket, with a core for each one.
    pub shape: Option<Shape>,
    pub nodes: Nodes,
    /// The model and its properties, as they were written. `None`: that of the board.
    pub cpu: Option<String>,
    /// Those of the board (`Board::options`), and no others.
    pub options: Options,
    pub uuid: [u8; 16],
    pub firmware: Firmware,
    pub kernel: Option<Kernel>,
    pub boot: Turns,
    /// Files for the firmware, by name.
    pub files: BTreeMap<String, Item>,
    /// How many serial ports. `None`: those of the board.
    pub serials: Option<usize>,
    /// By their number. `None`: that one begins empty.
    pub flashes: Vec<Option<Contents>>,
    pub clock: Option<oxhive_engine_chips::rtc::Setup>,
    /// The clock of the machine goes on only with `Machine::step`.
    pub held: bool,
}

impl Default for Wanted {
    fn default() -> Self {
        Wanted {
            program: "",
            memory: Board::PLAIN.memory,
            cpus: 1,
            shape: None,
            nodes: Nodes::default(),
            cpu: None,
            options: Options::default(),
            uuid: [0; 16],
            firmware: Firmware::Usual,
            kernel: None,
            boot: Turns::default(),
            files: BTreeMap::new(),
            serials: None,
            flashes: Vec::new(),
            clock: None,
            held: false,
        }
    }
}

impl Wanted {
    pub fn shape(&self) -> Shape {
        self.shape.unwrap_or(Shape { sockets: 1, cores: self.cpus, threads: 1, most: self.cpus })
    }
}

/// The value of a property. With the name of its type where that does not follow from it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Yes(bool),
    Number(&'static str, u64),
    Text(&'static str, String),
    /// The type that is there, and the whole path of what it points at, or nothing.
    Link(&'static str, String),
}

/// Something of a machine that has a name in the tree of objects.
#[derive(Clone)]
pub struct Thing {
    /// From the root: `/machine/soc0/plic`. A last name that ends in `[*]` takes the first number that is free.
    pub path: String,
    pub kind: String,
    pub values: Vec<(String, Value)>,
    /// If it is a device, for whoever wants to reach it by its path.
    pub slot: Option<Arc<Slot>>,
}

/// What a processor is given by its board.
#[derive(Clone)]
pub struct Processor {
    pub path: String,
    /// Its model, by the name with which it is asked for.
    pub model: String,
    /// What it is made with, as `init-sp` and its value.
    pub options: Vec<(&'static str, u64)>,
    /// Its interrupts: which line of which device goes to which one of its own.
    pub lines: Vec<(Arc<Slot>, u16, u16)>,
}

/// What is done with a device between its place and its first reset.
pub type Outside<'a> = dyn FnMut(&Arc<Slot>) -> Result<(), Refused> + 'a;

/// The kind of bus that a device needs, as QEMU calls it.
pub fn bus_of(kind: &Kind) -> &'static str {
    match kind.name {
        "ne2k_isa" | "isa-ide" => "ISA",
        // Of virtio, in the memory: it is in no bus of PCI, and stays as long as the machine.
        name if name.starts_with("virtio-") && name.ends_with("-device") => "virtio-bus",
        "25csm04" => "SSI",
        _ => "PCI",
    }
}

/// What `-device` needs of a machine: buses where a device of PCI goes.
///
/// Whoever has it holds a lock of its own, and nothing that is called here waits for the engine.
pub trait Buses: Send {
    /// If it has a bus where such a device goes.
    fn takes(&self, kind: &Kind) -> bool {
        !matches!(bus_of(kind), "ISA" | "SSI")
    }
    /// In the `bus` of its options, the first one if they say none, and at its `addr` or in the first place that is free, with its pin joined.
    fn add(&mut self, name: &str, kind: &Kind, options: Options) -> Result<Arc<Slot>, Refused>;
    /// One that comes while the machine runs. `outside` is what has to be done once it is in its place, and before it is turned on and the guest is told; if that fails nothing of it is left.
    fn plug(&mut self, name: &str, _kind: &Kind, _options: Options, _outside: &mut Outside<'_>) -> Result<Arc<Slot>, Refused> {
        Err(Refused::new(format!("{name}: nothing can be put in this machine while it runs")))
    }
    /// The guest is asked to let it go. True if it had nothing to say, and it has gone already.
    fn unplug(&mut self, _slot: &Arc<Slot>) -> Result<bool, Refused> {
        Err(Refused::new("nothing can be taken out of this machine while it runs"))
    }
    /// Those that have gone since the last time, that are out of the machine too: each one is said once. It is asked when what `hear` was given says so, after `unplug`, and after each reset.
    fn gone(&mut self) -> Vec<Arc<Slot>> {
        Vec::new()
    }
    /// Who has to know that the guest let something go, by `Sink::message`: what it says comes back in `let_go`. It is called from inside the machine, so whoever hears it does the rest later.
    fn hear(&mut self, _to: &Arc<dyn Sink>) -> Result<(), Refused> {
        Ok(())
    }
    /// The guest let go what is in that place. A bus that knows it by itself has nothing to do.
    fn let_go(&mut self, _bus: u16, _device: u8) {}
    /// After a reset, with those that the guest had been asked for: a machine that begins again finishes that.
    fn begins(&mut self, _asked: &[Arc<Slot>]) {}
    /// Whether the guest has some seconds to answer, in which it is not asked again.
    fn has_time(&self, _slot: &Arc<Slot>) -> bool {
        false
    }
    /// Where a card is, bridge after bridge: `0000:00:02.0:00.0`.
    fn path_of(&self, _slot: &Arc<Slot>) -> Option<String> {
        None
    }
}

/// Where a core can be, as `query-hotpluggable-cpus` says it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CorePlace {
    /// Its type for `device_add`.
    pub kind: String,
    pub processors: u32,
    /// What `device_add` has to be told, in order.
    pub props: Vec<(&'static str, u64)>,
    /// Of the one that is there.
    pub path: Option<String>,
}
/// The cores of a machine that come and go while it runs.
pub trait Cores: Send {
    fn places(&self) -> Vec<CorePlace>;
    /// Puts one in, that is seen at that path, and the guest is told. What is seen of it, and its processors, that begin stopped.
    fn plug(&mut self, kind: &str, path: &str, options: &Options) -> Result<(Vec<Thing>, Vec<Processor>), Refused>;
    /// As in [`Buses::unplug`].
    fn unplug(&mut self, path: &str) -> Result<bool, Refused>;
    /// As in [`Buses::gone`], by their paths.
    fn gone(&mut self) -> Vec<String>;
}

/// What a board still does once it has all its devices.
pub type Ready = Box<dyn FnOnce(&Arc<Machine>) -> Result<(), Refused> + Send>;

/// The orders of qtest that only this machine has, as `rtas`: from its words, the answer without the end of the line. `None` if it is another one.
pub type Orders = Box<dyn FnMut(&[&str]) -> Option<String> + Send>;

/// What a processor asks of the machine itself, where this is the hypervisor of its guest: which processor, the number of the call, and its registers with the arguments, where the results go. It gives the answer, or `None` if the processor
/// has to make the same call again, with what the registers have then.
pub type Calls = Box<dyn FnMut(u32, u64, &mut [u64; 9]) -> Option<i64> + Send>;

/// What a board does after each reset, the first one too, before a processor runs: what is in the memory by what the machine is then. It gives where bytes of chance have to be, as in [`Made::chance`].
pub type Again = Box<dyn FnMut(&Arc<Machine>) -> Result<Vec<(u64, u32)>, Refused> + Send>;

/// A machine as its board leaves it.
pub struct Made {
    pub machine: Arc<Machine>,
    /// In the order in which they were made: what holds others comes before them.
    pub things: Vec<Thing>,
    pub buses: Option<Box<dyn Buses>>,
    pub cores: Option<Box<dyn Cores>>,
    /// The other end of each one is for `-serial`, by their order.
    pub serials: Vec<Arc<Slot>>,
    /// And that of each of these is a drive, by the number of the flash.
    pub flashes: Vec<Arc<Slot>>,
    pub processors: Vec<Processor>,
    /// When the devices of `-device` are there too: what the firmware reads (`fw_cfg`), and what is seen of those devices.
    pub ready: Option<Ready>,
    /// What is in the memory after each reset, before a processor runs, as nobody else puts it there.
    pub begins: Vec<(u64, Arc<[u8]>)>,
    /// Over that, where there are bytes of chance, and how many: others after each reset.
    pub chance: Vec<(u64, u32)>,
    pub again: Option<Again>,
    pub orders: Option<Orders>,
    pub calls: Option<Calls>,
}

impl From<Arc<Machine>> for Made {
    fn from(machine: Arc<Machine>) -> Made {
        Made { machine, things: Vec::new(), buses: None, cores: None, serials: Vec::new(), flashes: Vec::new(), processors: Vec::new(), ready: None, begins: Vec::new(), chance: Vec::new(), again: None, orders: None, calls: None }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_the_same_for_all() {
        const B: Board = Board {
            name: "b",
            aliases: &["a"],
            cpus: 4,
            cpus_least: 2,
            memory: 2 << 10,
            memory_fixed: true,
            models: &["x"],
            on: &[On { program: "rx", cpu: "x-rx-cpu", order: Order::Big, usual: true }],
            ..Board::PLAIN
        };
        assert!(B.is("a") && B.is("b") && !B.is("") && B.is_of("rx") && !B.is_of("avr") && Board::PLAIN.is_of("avr"));
        assert_eq!((B.order("rx"), B.order("avr")), (Order::Big, Order::Little));
        let no = |cpus, memory, cpu: &str| B.made(&Wanted { cpus, memory, cpu: Some(cpu.into()), ..Wanted::default() }).err().map(|e| e.to_string()).unwrap_or_default();
        assert_eq!(no(5, 2048, "x"), "Invalid SMP CPUs 5. The max CPUs supported by machine 'b' is 4");
        assert_eq!(no(1, 2048, "x"), "Invalid SMP CPUs 1. The min CPUs supported by machine 'b' is 2");
        assert_eq!(no(2, 4096, "x"), "Invalid RAM size, should be 2 KiB");
        assert_eq!(no(2, 2048, "y,z=1"), "Invalid CPU model: y\nThe valid models are: x");
        assert!(no(2, 2048, "x,z=1").contains("nobody has written"));
    }

    #[test]
    fn the_boards_are_told_apart() {
        for (n, b) in BOARDS.iter().enumerate() {
            assert!(!b.name.is_empty() && !b.about.is_empty() && !b.on.is_empty() && b.cpus_least <= b.cpus_usual && b.cpus_usual <= b.cpus, "{}", b.name);
            for o in b.on {
                let same = |c: &&&Board| c.is_of(o.program) && (c.is(b.name) || b.aliases.iter().any(|a| c.is(a)) || o.usual && c.on(o.program).is_some_and(|c| c.usual));
                assert!(BOARDS[..n].iter().find(same).is_none(), "{} {}", b.name, o.program);
            }
        }
    }
}
