// Spec: docs/engine-specs/objects.md
//! What the boards of the smaller architectures share: a machine being put together, that notes as it goes the names by which its parts are seen from outside (`qom-list`), and what its processors need.
use crate::board::{self, BY_NAME, Processor, Thing, Value};
use crate::program::Piece;
use oxhive_engine_base::{Kind, Machine, Made, Memory, Options, Part, Refused, Setup, Slot, Space, Window};
use oxhive_engine_chips::unimplemented;
use std::collections::HashSet;
use std::sync::Arc;

/// Where memory is kept that the guest cannot write, or that it sees at several places: it is seen through windows.
const APART: Space = Space(11);
/// Of a board that has its devices in a piece of addresses of their own, that piece.
pub const DEVICES: Space = Space(12);

/// One that is being made.
pub struct Build {
    pub made: board::Made,
    names: HashSet<String>,
    apart: Memory,
    windows: u16,
    /// Where the chips are put from now on, and the path of who has that piece in the tree.
    inside: (Space, String),
    /// From where on the places are counted in the tree.
    from: u64,
    /// How many have no place of their own in the tree.
    without: usize,
    /// The name of the lines that enter each processor.
    enters: Vec<&'static str>,
    /// Who is on the bus of what is always there: the type, and the path.
    bus: Vec<(&'static str, String)>,
    /// How many devices answer by a name.
    named: u64,
}

/// The name of the line by which a chip is told how fast it goes, and of those that tell it.
const CLOCK: &str = "clock";
const CLOCKS: &str = "clocks";
pub const UNATTACHED: &str = "/machine/unattached";
/// Where a chip that is not done is seen: under all the rest.
pub const UNDER: i32 = -1000;

fn owned<const N: usize>(values: [(&str, Value); N]) -> Vec<(String, Value)> {
    values.into_iter().map(|(n, v)| (n.to_string(), v)).collect()
}

impl Build {
    /// With the memory that the guest can write.
    pub fn new(ram: Vec<Part>, held: bool) -> Result<Build, Refused> {
        let machine = Machine::new(Setup { memory: Memory::new(ram)?, held, nobody_in_ports: 0xff, nobody: 0 });
        let mut b = Build { made: machine.into(), names: HashSet::new(), apart: Memory::default(), windows: 0, inside: (Space::MEMORY, format!("{UNATTACHED}/system[0]")), from: 0, without: 0, enters: Vec::new(), bus: Vec::new(), named: 0 };
        // The whole of the addresses and of the ports, and the bus of what is always there. Every machine has them.
        b.thing(format!("{UNATTACHED}/sysbus"), "System", owned([("realized", Value::Yes(false)), ("hotplug-handler", Value::Link("hotplug-handler", String::new()))]));
        b.region_in("", UNATTACHED, "system", (0, u64::MAX), 0);
        b.region_in("", UNATTACHED, "io", (0, 0x10000), 0);
        Ok(b)
    }

    pub fn thing(&mut self, path: impl Into<String>, kind: impl Into<String>, values: Vec<(String, Value)>) {
        let path = path.into();
        self.names.insert(path.clone());
        self.made.things.push(Thing { path, kind: kind.into(), values, slot: None });
    }
    /// One that is on the bus of what is always there, with the values that `device` gives.
    pub fn on_bus(&mut self, path: &str, kind: &'static str, values: Vec<(String, Value)>) {
        self.bus.push((kind, path.into()));
        self.thing(path, kind, values);
    }
    /// A piece of the addresses, under what has it. Those of one thing that have the same name are numbered.
    pub fn region(&mut self, under: &str, name: &str, at: u64, size: u64, rank: i32) {
        self.region_in(&self.inside.1.clone(), under, name, (at.wrapping_sub(self.from), size), rank);
    }
    pub fn region_in(&mut self, inside: &str, under: &str, name: &str, (at, size): (u64, u64), rank: i32) {
        // A `/` would be another step of the path, and a bracket another number.
        let name = name.replace('/', "\\x2f").replace('[', "\\x5b").replace(']', "\\x5d");
        let path = (0..).map(|n| format!("{under}/{name}[{n}]")).find(|p| !self.names.contains(p)).unwrap_or_default();
        let values = [("container", Value::Link("memory-region", inside.into())), ("addr", Value::Number("uint64", at)), ("size", Value::Number("uint64", size)), ("priority", Value::Number("uint32", rank.cast_unsigned().into()))];
        self.thing(path, "memory-region", owned(values));
    }

    /// The machine, when all is in it: the bus says who is on it.
    pub fn done(mut self) -> board::Made {
        let bus = format!("{UNATTACHED}/sysbus");
        let all: Vec<_> = self.bus.into_iter().enumerate().map(|(n, (kind, path))| (format!("child[{n}]"), Value::Link(kind, path))).collect();
        if let Some(b) = self.made.things.iter_mut().find(|t| t.path == bus) {
            b.values.extend(all);
        }
        self.made
    }

    /// The path of the next one without a place of its own.
    #[allow(clippy::should_implement_trait, reason = "the names have no end")]
    pub fn next(&mut self) -> String {
        self.without += 1;
        format!("{UNATTACHED}/device[{}]", self.without - 1)
    }
    /// What a device of the bus of what is always there says of itself, and then these.
    pub fn device<const N: usize>(values: [(&str, Value); N]) -> Vec<(String, Value)> {
        Build::on(&format!("{UNATTACHED}/sysbus"), values)
    }
    /// The same of one on that bus, or on none.
    pub fn on<const N: usize>(bus: &str, values: [(&str, Value); N]) -> Vec<(String, Value)> {
        // Nobody takes out a part of a board.
        let mut all = owned([("parent_bus", Value::Link("bus", bus.into())), ("realized", Value::Yes(true)), ("hotplugged", Value::Yes(false)), ("hotpluggable", Value::Yes(bus.is_empty()))]);
        all.extend(owned(values));
        all
    }

    /// Puts a chip in the machine. Its areas go at these places, by their number; what it has under it in the tree comes from its shape.
    pub fn chip<const N: usize>(&mut self, path: &str, made: Made, kind: &'static str, at: &[Option<u64>], values: [(&str, Value); N]) -> Result<Arc<Slot>, Refused> {
        let machine = self.made.machine.clone();
        // By its path, without what all have.
        let slot = machine.add(path.trim_start_matches("/machine/"), made)?;
        let shape = slot.shape();
        let mut values = Build::device(values);
        for lines in shape.lines_out.iter().filter(|l| l.name != CLOCKS) {
            values.extend((0..lines.count).map(|n| (format!("{}[{n}]", lines.name), Value::Link("irq", String::new()))));
        }
        self.on_bus(path, kind, values);
        if let Some(last) = self.made.things.last_mut() {
            last.slot = Some(slot.clone());
        }
        for ((n, area), at) in (0..).zip(&shape.areas).zip(at) {
            if let Some(at) = at {
                machine.place(&slot, n, Some((self.inside.0, *at)));
                self.region(path, area.name, *at, area.size, 0);
            }
        }
        for lines in &shape.lines_in {
            // By this one it is told how fast it goes.
            if lines.name == CLOCK {
                self.thing(format!("{path}/{CLOCK}"), CLOCK, Vec::new());
                continue;
            }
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
    /// What a device says and takes by a name while the machine goes on: each name with its type and its place in that area of the device.
    pub fn by_name(&mut self, slot: &Arc<Slot>, area: u16, names: impl IntoIterator<Item = (String, &'static str, u64)>) {
        let at = self.door(slot, area);
        self.says(slot, names.into_iter().map(|(name, kind, from)| (name, Value::Live(kind, at + from))));
    }
    /// More that a device says of itself.
    pub fn says(&mut self, slot: &Arc<Slot>, more: impl IntoIterator<Item = (String, Value)>) {
        if let Some(t) = self.made.things.iter_mut().find(|t| t.slot.as_ref().is_some_and(|s| Arc::ptr_eq(s, slot))) {
            t.values.extend(more);
        }
    }
    /// Where that area of a device is from now on, for `Value::Live`.
    pub fn door(&mut self, slot: &Arc<Slot>, area: u16) -> u64 {
        /// More than any of those areas.
        const EACH: u64 = 1 << 20;
        self.named += 1;
        let at = self.named * EACH;
        self.made.machine.place(slot, area, Some((BY_NAME, at)));
        at
    }
    /// One that nobody has done yet: only its name is there.
    pub fn absent(&mut self, name: &str, at: u64, size: u64, rank: i32) -> Result<(), Refused> {
        let path = self.next();
        self.absent_at(&path, name, at, size, rank)
    }
    /// The same of one that has a place in the tree.
    pub fn absent_at(&mut self, path: &str, name: &str, at: u64, size: u64, rank: i32) -> Result<(), Refused> {
        let made = Made::of::<unimplemented::Unimplemented>(unimplemented::Setup { name: name.into(), size })?;
        let slot = self.chip(path, made, "unimplemented-device", &[], [("name", Value::Text("str", name.into())), ("size", Value::Number("uint64", size))])?;
        self.made.machine.rank(&slot, 0, rank);
        self.made.machine.place(&slot, 0, Some((self.inside.0, at)));
        self.region(path, name, at, size, rank);
        Ok(())
    }

    /// With all this memory of the board, each piece by its name, where it is and how much it is. One of nothing is not there.
    pub fn with(memory: &[(&str, u64, u64)], held: bool) -> Result<Build, Refused> {
        let there = || memory.iter().filter(|(_, _, len)| *len > 0);
        let mut b = Build::new(there().map(|(_, start, len)| Part { start: *start, len: *len, file: None, read_only: false }).collect(), held)?;
        there().for_each(|(name, at, len)| b.region(UNATTACHED, name, *at, *len, 0));
        Ok(b)
    }
    /// The chips that come are put in `space`, that is seen by the processors only through windows; `path` is what has it in the tree.
    pub fn enter(&mut self, space: Space, path: &str) {
        self.inside = (space, path.into());
    }
    /// What comes is under another part of the tree, that begins at `from`; in the machine nothing changes. It gives who had it, for `under` again.
    pub fn under(&mut self, path: impl Into<String>, from: u64) -> (String, u64) {
        (std::mem::replace(&mut self.inside.1, path.into()), std::mem::replace(&mut self.from, from))
    }
    /// A piece of another space is seen in that of the processors.
    pub fn window(&mut self, at: u64, len: u64, shows: (Space, u64), read_only: bool) {
        self.made.machine.window(self.windows, Some(Window { space: Space::MEMORY, at, len, rank: 0, shows, read_only, written: None }));
        self.windows += 1;
    }
    /// Memory that is seen at each of these places.
    pub fn mirrored(&mut self, size: u64, places: &[u64], read_only: bool) -> Result<(), Refused> {
        let Some(kept) = places.first() else { return Ok(()) };
        // It is kept at the first of them in its own space.
        self.apart.add(Part { start: *kept, len: size, file: None, read_only: false })?;
        self.made.machine.set_memory_of(APART, self.apart.clone());
        places.iter().for_each(|at| self.window(*at, size, (APART, *kept), read_only));
        Ok(())
    }
    /// Memory that the guest only reads, with these pieces in it.
    pub fn rom(&mut self, at: u64, size: u64, contents: &[(u64, &[u8])]) -> Result<(), Refused> {
        self.mirrored(size, &[at], true)?;
        for (from, bytes) in contents {
            let fits = from.checked_sub(at).and_then(|f| size.checked_sub(f)).is_some_and(|room| bytes.len() as u64 <= room);
            if !fits || self.apart.write(*from, bytes).is_err() {
                return Err(Refused::new(format!("{} bytes at {from:#x} do not fit in the memory of {size} bytes at {at:#x}", bytes.len())));
            }
        }
        Ok(())
    }

    /// These pieces of a program are in the memory after each reset.
    pub fn begins(&mut self, pieces: &[Piece]) -> Result<(), Refused> {
        /// All of them together: they may be one over another.
        const MOST: u64 = 1 << 30;
        let memory = self.made.machine.memory();
        let mut total: u64 = 0;
        for p in pieces {
            // Only once it is known that all of it fits is there room made for its zeros.
            total = total.saturating_add(p.len);
            let fits = total <= MOST && memory.inside(p.at, p.len, true);
            if !fits {
                return Err(Refused::new(format!("{} bytes of the program at {:#x} do not fit in the memory", p.len, p.at)));
            }
            let mut all = p.bytes.to_vec();
            all.resize(p.len as usize, 0);
            self.made.begins.push((p.at, all.into()));
        }
        Ok(())
    }

    /// A processor of this model, whose type is seen as `MODEL-OF-cpu`. `lines` are those that enter it: their name and how many.
    pub fn processor(&mut self, path: &str, model: &str, of: &str, lines: (&'static str, u16), options: &[(&'static str, u64)]) {
        let mut values = Build::on("", [("memory", Value::Link("memory-region", format!("{UNATTACHED}/system[0]"))), ("start-powered-off", Value::Yes(false))]);
        values.extend(options.iter().map(|(name, n)| (name.to_string(), Value::Number("uint32", *n))));
        self.thing(path, format!("{model}-{of}-cpu"), values);
        for n in 0..lines.1 {
            self.thing(format!("{path}/{}[{n}]", lines.0), "irq", Vec::new());
        }
        self.made.processors.push(Processor { path: path.into(), model: model.into(), options: options.to_vec(), lines: Vec::new() });
        self.enters.push(lines.0);
    }
    /// A line of a device to one of a processor. If several go to the same one, it is high while any of them is.
    pub fn interrupt(&mut self, from: &Arc<Slot>, line: u16, processor: usize, enters: u16) {
        let (Some(p), Some(name)) = (self.made.processors.get_mut(processor), self.enters.get(processor)) else { return };
        p.lines.push((from.clone(), line, enters));
        let to = format!("{}/{name}[{enters}]", p.path);
        self.points(from, line, to);
    }
    /// The same, to one that has no name of its own there: it is seen apart.
    pub fn interrupt_apart(&mut self, from: &Arc<Slot>, line: u16, processor: usize, enters: u16) {
        let Some(p) = self.made.processors.get_mut(processor) else { return };
        p.lines.push((from.clone(), line, enters));
        let to = (0..).map(|n| format!("{UNATTACHED}/non-qdev-gpio[{n}]")).find(|p| !self.names.contains(p)).unwrap_or_default();
        self.thing(to.clone(), "irq", Vec::new());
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
    /// Where it is seen that a line of a device goes.
    pub fn points(&mut self, from: &Arc<Slot>, line: u16, to: String) {
        let Some(name) = from.shape().lines_out.iter().find_map(|l| line.checked_sub(l.first).filter(|n| *n < l.count).map(|n| format!("{}[{n}]", l.name))) else { return };
        let thing = self.made.things.iter_mut().find(|t| t.slot.as_ref().is_some_and(|s| Arc::ptr_eq(s, from)));
        if let Some((_, value)) = thing.and_then(|t| t.values.iter_mut().find(|(n, _)| *n == name)) {
            *value = Value::Link("irq", to);
        }
    }
}
