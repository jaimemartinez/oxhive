// Own
// Spec: docs/engine-specs/objects.md
//! What a board says of itself, what a person asks of it, and what it gives. README.md says how one is added.
use crate::{avr, npcm7xx, or1k, riscv, tricore, xtensa};
use oxhive_engine_base::{Kind, Machine, Memory, Opt, Options, Order, Refused, Slot, Space};
use oxhive_engine_boot::fw_cfg::Item;
use oxhive_engine_boot::given::{Kernel, Shared};
use std::collections::BTreeMap;
use std::sync::Arc;

/// All of them but the PCs. One more is one more line.
pub static BOARDS: &[&Board] = &[
    &avr::BOARDS[0],
    &avr::BOARDS[1],
    &avr::BOARDS[2],
    &avr::BOARDS[3],
    &riscv::VIRT,
    &npcm7xx::BOARDS[0],
    &npcm7xx::BOARDS[1],
    &npcm7xx::BOARDS[2],
    &npcm7xx::BOARDS[3],
    &npcm7xx::BOARDS[4],
    &or1k::SIM,
    &tricore::TESTBOARD,
    &tricore::TC277,
    &xtensa::XTENSA_SIM,
    &xtensa::XTENSA_LX60,
    &xtensa::XTENSA_LX60_NOMMU,
    &xtensa::XTENSA_LX200,
    &xtensa::XTENSA_LX200_NOMMU,
    &xtensa::XTENSA_ML605,
    &xtensa::XTENSA_ML605_NOMMU,
    &xtensa::XTENSA_KC705,
    &xtensa::XTENSA_KC705_NOMMU,
    &xtensa::XTENSAEB_SIM,
    &xtensa::XTENSAEB_LX60,
    &xtensa::XTENSAEB_LX60_NOMMU,
    &xtensa::XTENSAEB_LX200,
    &xtensa::XTENSAEB_LX200_NOMMU,
    &xtensa::XTENSAEB_ML605,
    &xtensa::XTENSAEB_ML605_NOMMU,
    &xtensa::XTENSAEB_KC705,
    &xtensa::XTENSAEB_KC705_NOMMU,
];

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
    pub numa: bool,
    pub hotplugs_cpus: bool,
    pub deprecated: bool,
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
        hotplugs_cpus: false,
        deprecated: false,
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
    /// Nobody said anything: the one that the board has by custom.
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

/// What `-nic` asks for: a card of the board, or of its bus.
#[derive(Clone, Default, Debug)]
pub struct Nic {
    /// `None`: any of them.
    pub model: Option<String>,
    pub mac: Option<[u8; 6]>,
}
/// The cards that are asked for, while a board takes its own.
pub struct Nics {
    left: Vec<Option<Nic>>,
    taken: Vec<[u8; 6]>,
}
impl Nics {
    /// The address of the first card without one of its own. Those that follow it go on from there.
    const FIRST: [u8; 6] = [0x52, 0x54, 0, 0x12, 0x34, 0x56];

    pub fn of(w: &Wanted) -> Nics {
        Nics { left: w.nics.iter().cloned().map(Some).collect(), taken: w.nics.iter().filter_map(|n| n.mac).collect() }
    }
    /// For a card of the board: which one of those asked for it is, if any, and its address. `name` is only its own, and `kind` that of all like it.
    pub fn take(&mut self, name: &str, kind: &str) -> Result<(Option<usize>, [u8; 6]), Refused> {
        let find = |takes: &dyn Fn(Option<&str>) -> bool| self.left.iter().position(|n| n.as_ref().is_some_and(|n| takes(n.model.as_deref())));
        let its = find(&|m| m == Some(name)).or_else(|| find(&|m| m.is_none_or(|m| m == kind)));
        let given = its.and_then(|n| self.left[n].take()).and_then(|n| n.mac);
        let mac = match given {
            Some(mac) => mac,
            None => (Nics::FIRST[5]..=u8::MAX).map(|last| [0x52, 0x54, 0, 0x12, 0x34, last]).find(|m| !self.taken.contains(m)).ok_or_else(|| Refused::new("there are too many cards without an address of their own"))?,
        };
        self.taken.push(mac);
        Ok((its, mac))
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
    /// The cards of net, in their order.
    pub nics: Vec<Nic>,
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
            cpu: None,
            options: Options::default(),
            uuid: [0; 16],
            firmware: Firmware::Usual,
            kernel: None,
            files: BTreeMap::new(),
            serials: None,
            flashes: Vec::new(),
            nics: Vec::new(),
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
    /// One that changes while the machine goes on, and that may be written: the name of its type, `bool` or a whole number, and where its device answers for it in `BY_NAME`, in 8 bytes.
    Live(&'static str, u64),
}
/// The space of what is asked of devices by a name. No guest reaches it.
pub const BY_NAME: Space = Space(2);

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

/// What `-device` needs of a machine: buses where a device of PCI goes.
pub trait Buses: Send {
    /// In the `bus` of its options, the first one if they say none, and at its `addr` or in the first place that is free, with its pin joined.
    fn add(&mut self, name: &str, kind: &Kind, options: Options) -> Result<Arc<Slot>, Refused>;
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
    /// Its own cards of net, and which one of `Wanted::nics` each one is. Without any, its cable goes nowhere.
    pub cards: Vec<(Arc<Slot>, Option<usize>)>,
    pub processors: Vec<Processor>,
    /// When the devices of `-device` are there too: what the firmware reads (`fw_cfg`), and what is seen of those devices.
    pub ready: Option<Ready>,
    /// What is in the memory after each reset, before a processor runs, as nobody else puts it there.
    pub begins: Vec<(u64, Arc<[u8]>)>,
    /// Over that, where there are bytes of chance, and how many: others after each reset.
    pub chance: Vec<(u64, u32)>,
}

impl From<Arc<Machine>> for Made {
    fn from(machine: Arc<Machine>) -> Made {
        Made { machine, things: Vec::new(), buses: None, serials: Vec::new(), flashes: Vec::new(), cards: Vec::new(), processors: Vec::new(), ready: None, begins: Vec::new(), chance: Vec::new() }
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
    fn each_card_takes_the_one_that_is_for_it() {
        let nic = |model: Option<&str>, last: Option<u8>| Nic { model: model.map(String::from), mac: last.map(|n| [0x52, 0x54, 0, 0x12, 0x34, n]) };
        let w = Wanted { nics: vec![nic(Some("b"), None), nic(Some("a1"), Some(0x56)), nic(None, None), nic(Some("other"), None)], ..Wanted::default() };
        let mut n = Nics::of(&w);
        let mut take = |name, kind| n.take(name, kind).map(|(n, mac)| (n, mac[5])).unwrap();
        assert_eq!([take("a0", "a"), take("a1", "a"), take("b0", "b"), take("b1", "b")], [(Some(2), 0x57), (Some(1), 0x56), (Some(0), 0x58), (None, 0x59)]);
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
