// Spec: docs/engine-specs/objects.md
//! What the boards of the smaller architectures share: a machine being put together, that notes as it goes the names by which its parts are seen from outside (`qom-list`), and what its processors need.
use crate::board::{self, Thing, Value};
use oxhive_engine_base::{Kind, Machine, Made, Memory, Options, Part, Refused, Setup, Slot, Space, Window};
use oxhive_engine_chips::unimplemented;
use std::collections::HashSet;
use std::sync::Arc;

/// Where memory that the guest cannot write is kept; it is seen through windows.
const ROM: Space = Space(11);

/// One that is being made.
pub struct Build {
    pub made: board::Made,
    names: HashSet<String>,
    rom: Memory,
    roms: u16,
    /// How many have no place of their own in the tree.
    without: usize,
}

pub const UNATTACHED: &str = "/machine/unattached";
/// Where a chip that is not done is seen: under all the rest.
pub const UNDER: i32 = -1000;

fn owned<const N: usize>(values: [(&str, Value); N]) -> Vec<(String, Value)> {
    values.into_iter().map(|(n, v)| (n.to_string(), v)).collect()
}

impl Build {
    /// With the memory that the guest can write.
    pub fn new(ram: Vec<Part>, held: bool) -> Result<Build, Refused> {
        Build::with_ports(ram, held, 0xff)
    }
    /// And with this in each port where there is nobody.
    pub fn with_ports(ram: Vec<Part>, held: bool, nobody_in_ports: u8) -> Result<Build, Refused> {
        let machine = Machine::new(Setup { memory: Memory::new(ram)?, held, nobody_in_ports, nobody: 0 });
        let mut b = Build { made: machine.into(), names: HashSet::new(), rom: Memory::default(), roms: 0, without: 0 };
        // The whole of the addresses and of the ports, and the bus of what is always there. Every machine has them.
        b.thing(format!("{UNATTACHED}/sysbus"), "System", owned([("realized", Value::Yes(true)), ("hotplug-handler", Value::Link("hotplug-handler", String::new()))]));
        b.region_in("", UNATTACHED, "system", (0, u64::MAX), 0);
        b.region_in("", UNATTACHED, "io", (0, 0x10000), 0);
        Ok(b)
    }

    pub fn thing(&mut self, path: impl Into<String>, kind: impl Into<String>, values: Vec<(String, Value)>) {
        let path = path.into();
        self.names.insert(path.clone());
        self.made.things.push(Thing { path, kind: kind.into(), values, slot: None });
    }
    /// A piece of the addresses, under what has it. Those of one thing that have the same name are numbered.
    pub fn region(&mut self, under: &str, name: &str, at: u64, size: u64, rank: i32) {
        self.region_in(&format!("{UNATTACHED}/system[0]"), under, name, (at, size), rank);
    }
    pub(crate) fn region_in(&mut self, inside: &str, under: &str, name: &str, (at, size): (u64, u64), rank: i32) {
        // A `/` would be another step of the path.
        let name = name.replace('/', "\\x2f");
        let path = (0..).map(|n| format!("{under}/{name}[{n}]")).find(|p| !self.names.contains(p)).unwrap_or_default();
        let values = [("container", Value::Link("memory-region", inside.into())), ("addr", Value::Number("uint64", at)), ("size", Value::Number("uint64", size)), ("priority", Value::Number("uint32", rank.cast_unsigned().into()))];
        self.thing(path, "memory-region", owned(values));
    }

    /// The path of the next one without a place of its own.
    pub fn unnamed(&mut self) -> String {
        self.without += 1;
        format!("{UNATTACHED}/device[{}]", self.without - 1)
    }
    /// What every device says of itself, and then these.
    pub fn device<const N: usize>(values: [(&str, Value); N]) -> Vec<(String, Value)> {
        let mut all = owned([("parent_bus", Value::Link("bus", format!("{UNATTACHED}/sysbus"))), ("realized", Value::Yes(true)), ("hotplugged", Value::Yes(false)), ("hotpluggable", Value::Yes(false))]);
        all.extend(owned(values));
        all
    }

    /// Puts a chip in the machine. Its areas go at these places, by their number; what it has under it in the tree comes from its shape.
    pub fn chip<const N: usize>(&mut self, path: &str, made: Made, kind: &str, at: &[Option<u64>], values: [(&str, Value); N]) -> Result<Arc<Slot>, Refused> {
        let machine = self.made.machine.clone();
        // By its path, without what all have.
        let slot = machine.add(path.trim_start_matches("/machine/"), made)?;
        let shape = slot.shape();
        let mut values = Build::device(values);
        for lines in &shape.lines_out {
            values.extend((0..lines.count).map(|n| (format!("{}[{n}]", lines.name), Value::Link("irq", String::new()))));
        }
        self.thing(path, kind, values);
        if let Some(last) = self.made.things.last_mut() {
            last.slot = Some(slot.clone());
        }
        for ((n, area), at) in (0..).zip(&shape.areas).zip(at) {
            if let Some(at) = at {
                machine.place(&slot, n, Some((Space::MEMORY, *at)));
                self.region(path, area.name, *at, area.size, 0);
            }
        }
        for lines in &shape.lines_in {
            for n in 0..lines.count {
                self.thing(format!("{path}/{}[{n}]", lines.name), "irq", Vec::new());
            }
        }
        Ok(slot)
    }
    /// One that needs no more than its kind.
    pub fn plain<const N: usize>(&mut self, path: &str, kind: &'static Kind, at: &[Option<u64>], values: [(&str, Value); N]) -> Result<Arc<Slot>, Refused> {
        self.chip(path, kind.make(&Options::default())?, kind.name, at, values)
    }
    /// One that nobody has done yet: only its name is there.
    pub fn absent(&mut self, name: &str, at: u64, size: u64, rank: i32) -> Result<(), Refused> {
        let made = Made::of::<unimplemented::Unimplemented>(unimplemented::Setup { name: name.into(), size })?;
        let path = self.unnamed();
        let slot = self.chip(&path, made, "unimplemented-device", &[], [("name", Value::Text("str", name.into())), ("size", Value::Number("uint64", size))])?;
        self.made.machine.rank(&slot, 0, rank);
        self.made.machine.place(&slot, 0, Some((Space::MEMORY, at)));
        self.region(&path, name, at, size, rank);
        Ok(())
    }

    /// Memory that the guest only reads, with these pieces in it.
    pub fn rom(&mut self, at: u64, size: u64, contents: &[(u64, &[u8])]) -> Result<(), Refused> {
        // It is kept at the same address of its own space.
        self.rom.add(Part { start: at, len: size, file: None, read_only: false })?;
        for (from, bytes) in contents {
            let fits = from.checked_sub(at).and_then(|f| size.checked_sub(f)).is_some_and(|room| bytes.len() as u64 <= room);
            if !fits || self.rom.write(*from, bytes).is_err() {
                return Err(Refused::new(format!("{} bytes at {from:#x} do not fit in the memory of {size} bytes at {at:#x}", bytes.len())));
            }
        }
        self.made.machine.set_memory_of(ROM, self.rom.clone());
        self.made.machine.window(self.roms, Some(Window { space: Space::MEMORY, at, len: size, rank: 0, shows: (ROM, at), read_only: true, written: None }));
        self.roms += 1;
        Ok(())
    }

    /// A line of a device to one of a processor.
    pub fn interrupt(&mut self, from: &Arc<Slot>, line: u16, processor: usize, enters: u16) {
        let Some(p) = self.made.processors.get_mut(processor) else { return };
        p.lines.push((from.clone(), line, enters));
        let to = format!("{}/unnamed-gpio-in[{enters}]", p.path);
        self.points(from, line, to);
    }
    /// A line of a device to one of another device.
    pub fn join(&mut self, from: &Arc<Slot>, line: u16, to: &Arc<Slot>, enters: u16) {
        self.made.machine.join(from, line, to, enters);
        let lines = to.shape().lines_in.iter().find_map(|l| enters.checked_sub(l.first).filter(|n| *n < l.count).map(|n| format!("{}[{n}]", l.name)));
        let path = self.made.things.iter().find(|t| t.slot.as_ref().is_some_and(|s| Arc::ptr_eq(s, to))).map(|t| t.path.clone());
        if let (Some(line_in), Some(path)) = (lines, path) {
            self.points(from, line, format!("{path}/{line_in}"));
        }
    }
    fn points(&mut self, from: &Arc<Slot>, line: u16, to: String) {
        let Some(name) = from.shape().lines_out.iter().find_map(|l| line.checked_sub(l.first).filter(|n| *n < l.count).map(|n| format!("{}[{n}]", l.name))) else { return };
        let thing = self.made.things.iter_mut().find(|t| t.slot.as_ref().is_some_and(|s| Arc::ptr_eq(s, from)));
        if let Some((_, value)) = thing.and_then(|t| t.values.iter_mut().find(|(n, _)| *n == name)) {
            *value = Value::Link("irq", to);
        }
    }
}
