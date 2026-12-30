// Own
// Spec: docs/engine-specs/objects.md
//! What a board says of itself, what a person asks of it, and what it gives. README.md says how one is added.
use crate::{arm, avr, loongarch, riscv, s390x};
use oxhive_engine_base::{Kind, Machine, Memory, Opt, Options, Order, Refused, Slot, Space};
use oxhive_engine_boot::fw_cfg::Item;
use oxhive_engine_boot::given::{Kernel, Shared};
use std::collections::BTreeMap;
use std::sync::Arc;

/// All of them but the PCs, those with many versions all together. One more is one more line, and it counts itself.
pub static BOARDS: &[&Board] = &{
    const OF: [&[Board]; 5] = [&avr::BOARDS, std::slice::from_ref(&riscv::VIRT), std::slice::from_ref(&loongarch::VIRT), &arm::VIRT, &s390x::BOARDS];
    const HOW_MANY: usize = {
        let (mut n, mut all) = (0, 0);
        while n < OF.len() {
            all += OF[n].len();
            n += 1;
        }
        all
    };
    let mut all = [&riscv::VIRT; HOW_MANY];
    let (mut at, mut n) = (0, 0);
    while n < OF.len() {
        let mut m = 0;
        while m < OF[n].len() {
            all[at] = &OF[n][m];
            at += 1;
            m += 1;
        }
        n += 1;
    }
    all
};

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
    /// The card of a `-nic` that does not say which.
    pub card: Option<&'static str>,
    pub acpi: bool,
    pub numa: bool,
    pub hotplugs_cpus: bool,
    /// The places of a processor that `-smp` may say.
    pub levels: &'static [&'static str],
    /// Processors without a place are sockets, and not cores of one.
    pub sockets_first: bool,
    /// It has a use for the places of `-smp`, or its guest is not told of them.
    pub places: bool,
    /// What it says of itself by SMBIOS.
    pub smbios: Option<Smbios>,
    /// A drive that says no bus is one of VirtIO, and `-cdrom` too: it has no controller of its own.
    pub drives_by_virtio: bool,
    pub deprecated: bool,
    /// The file of the program that is run first if nobody says another one, by who makes the board: one of those of the system.
    pub firmware: &'static [(&'static str, &'static str)],
    /// The machine with its devices joined and in their places. The first reset comes after it.
    pub make: fn(&Wanted) -> Result<Made, Refused>,
}

fn nobody(_: &Wanted) -> Result<Made, Refused> {
    Err(Refused::new("nobody has written how this board is made"))
}

#[derive(Clone, Copy, Debug)]
pub struct Smbios {
    /// Empty: the name of the board.
    pub version: &'static str,
    /// What the processors of each program are there. Without it, others.
    pub family: &'static [(&'static str, u16)],
    /// The largest module of memory that is told.
    pub module: u64,
    /// Where its memory begins.
    pub memory: u64,
}
impl Smbios {
    pub const PLAIN: Smbios = Smbios { version: "", family: &[], module: 2047 << 40, memory: 0 };
}

/// The places of the processors, as `-smp` says them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Topology {
    pub sockets: u32,
    /// Of each socket, if somebody spoke of them.
    pub clusters: Option<u32>,
    /// Of each cluster.
    pub cores: u32,
    pub threads: u32,
}
impl Topology {
    /// The socket, cluster, core and thread of a processor, each one inside of the one before.
    pub fn place(&self, n: u32) -> [u32; 4] {
        let (threads, cores, clusters) = (self.threads.max(1), self.cores.max(1), self.clusters.unwrap_or(1).max(1));
        let (core, cluster) = (n / threads, n / threads / cores);
        [cluster / clusters, cluster % clusters, core % cores, n % threads]
    }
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
        card: None,
        acpi: false,
        numa: false,
        hotplugs_cpus: false,
        levels: &["sockets", "cores", "threads"],
        sockets_first: false,
        places: false,
        smbios: None,
        drives_by_virtio: false,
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

/// What a person asks for, once it is known of which board.
#[derive(Clone)]
pub struct Wanted {
    /// The name of the architecture, as `query-target` gives it.
    pub program: &'static str,
    /// In bytes.
    pub memory: u64,
    pub cpus: u32,
    /// `None`: all of them are cores of one socket.
    pub topology: Option<Topology>,
    /// The model and its properties, as they were written. `None`: that of the board.
    pub cpu: Option<String>,
    /// Those of the board (`Board::options`), and no others.
    pub options: Options,
    pub uuid: [u8; 16],
    pub firmware: Firmware,
    pub kernel: Option<Kernel>,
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
            topology: None,
            cpu: None,
            options: Options::default(),
            uuid: [0; 16],
            firmware: Firmware::Usual,
            kernel: None,
            files: BTreeMap::new(),
            serials: None,
            flashes: Vec::new(),
            clock: None,
            held: false,
        }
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

/// Some of the physical addresses, that for one processor are those of another space.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Seen {
    pub at: u64,
    pub len: u64,
    pub to: (Space, u64),
    /// Only from this side of security. `None`: from any.
    pub secure: Option<bool>,
}

/// Where a processor starts in each reset, when no firmware takes it there.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct First {
    pub at: u64,
    /// Its first registers. The rest are 0.
    pub registers: [u64; 4],
    /// How privileged it is: the exception level of ARM.
    pub level: u8,
}

/// What a processor is given by its board.
#[derive(Clone, Default)]
pub struct Processor {
    pub path: String,
    /// Its model, by the name with which it is asked for.
    pub model: String,
    /// What it is made with, as `init-sp` and its value.
    pub options: Vec<(&'static str, u64)>,
    /// Its interrupts: which line of which device goes to which one of its own.
    pub lines: Vec<(Arc<Slot>, u16, u16)>,
    /// Those that it raises itself, by their number, and where each one goes. In ARM, 0 is that of its counters of events.
    pub out: Vec<(Arc<Slot>, u16)>,
    /// What it sees in another way than the devices do. It does not change while the machine runs.
    pub sees: Vec<Seen>,
    pub first: Option<First>,
}

/// What `-device` needs of a machine: buses where a device of PCI goes.
pub trait Buses: Send {
    /// In the `bus` of its options, the first one if they say none, and at its `addr` or in the first place that is free, with its pin joined.
    fn add(&mut self, name: &str, kind: &Kind, options: Options) -> Result<Arc<Slot>, Refused>;
    /// Where a card is, bridge after bridge: `0000:00:02.0:00.0`.
    fn path_of(&self, _: &Arc<Slot>) -> Option<String> {
        None
    }
}

/// What a board still does once it has all its devices.
pub type Ready = Box<dyn FnOnce(&Arc<Machine>) -> Result<(), Refused> + Send>;

/// A machine as its board leaves it.
pub struct Made {
    pub machine: Arc<Machine>,
    /// In the order in which they were made: what holds others comes before them.
    pub things: Vec<Thing>,
    pub buses: Option<Box<dyn Buses>>,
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
    /// The line of a device that is raised for a moment when a person presses the button to turn the machine off.
    pub button: Option<(Arc<Slot>, u16)>,
}

impl From<Arc<Machine>> for Made {
    fn from(machine: Arc<Machine>) -> Made {
        Made { machine, things: Vec::new(), buses: None, serials: Vec::new(), flashes: Vec::new(), processors: Vec::new(), ready: None, begins: Vec::new(), chance: Vec::new(), button: None }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_place_is_inside_of_the_one_before() {
        let t = Topology { sockets: 2, clusters: Some(2), cores: 3, threads: 2 };
        assert_eq!([0, 1, 2, 6, 11, 12, 23].map(|n| t.place(n)), [[0, 0, 0, 0], [0, 0, 0, 1], [0, 0, 1, 0], [0, 1, 0, 0], [0, 1, 2, 1], [1, 0, 0, 0], [1, 1, 2, 1]]);
        assert_eq!(Topology { sockets: 0, clusters: None, cores: 0, threads: 0 }.place(3), [3, 0, 0, 0]);
    }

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
