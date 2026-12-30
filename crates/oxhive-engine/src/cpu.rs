// Spec: docs/engine-specs/cpu-models.md
//! Which processors the machine has: their model, that `-cpu` says, and their places, that `-smp` says. It is the same whoever runs them.
use crate::orders::architecture;
use oxhive_blocks::options::number::signed;
use oxhive_engine_talk::json::{Json, object};
use oxhive_engine_models::{Chip, Machine, Node, Now, Places, Processor, processor};

/// The greatest number of an APIC that an interrupt of before reaches; 255 is all of them.
const LAST: u32 = 254;
/// The names of what `Shape::place` gives.
pub const PLACES: [&str; 5] = ["socket-id", "die-id", "module-id", "core-id", "thread-id"];

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Shape {
    pub sockets: u32,
    /// Those inside of each socket.
    pub places: Places,
}

impl Default for Shape {
    fn default() -> Shape {
        Shape { sockets: 1, places: Places::ONE }
    }
}

impl Shape {
    /// The number of each processor in the interrupts, which is that of its place.
    pub fn ids(&self, cpus: u32) -> Result<Vec<u32>, String> {
        let all: Vec<u32> = (0..cpus).map(|n| self.places.apic_id(n)).collect();
        if all.last().is_some_and(|last| *last > LAST) {
            return Err(format!("with these places the last processor has the number {} in its APIC, and {LAST} is the greatest one there is yet", all[all.len() - 1]));
        }
        Ok(all)
    }
    /// The place of each one as it is told, without the levels that this machine does not have.
    pub fn props(&self, n: u32, node: Option<u32>) -> Json {
        let all = PLACES.into_iter().zip(self.place(n)).filter(|(k, _)| self.has_level(k)).map(|(k, v)| (k, v.into()));
        object(node.map(|n| ("node-id", n.into())).into_iter().chain(all))
    }
    /// Dies and modules are only told where there is more than one.
    pub fn has_level(&self, name: &str) -> bool {
        match name {
            "die-id" => self.places.dies > 1,
            "module-id" => self.places.modules > 1,
            _ => PLACES.contains(&name),
        }
    }
    /// Sockets, cores of each one and threads of each core.
    pub fn three(&self) -> [u32; 3] {
        let p = &self.places;
        [self.sockets, p.dies * p.modules * p.cores, p.threads]
    }
    /// Its socket, die, module, core and thread.
    pub fn place(&self, n: u32) -> [u32; 5] {
        let p = &self.places;
        let mut left = n;
        let mut one = |of: u32| {
            let here = left % of;
            left /= of;
            here
        };
        let [thread, core, module, die] = [p.threads, p.cores, p.modules, p.dies].map(&mut one);
        [left, die, module, core, thread]
    }
}

/// The model if nobody chooses.
pub fn by_itself() -> &'static str {
    if architecture() == "i386" { "qemu32" } else { "qemu64" }
}
pub fn machine(places: Places, small: bool) -> Machine {
    Machine { version: (10, 0), small, chip: Chip::Kernel, places, keeps_waiting: false }
}
/// Whether there is one with that name.
pub fn has(name: &str) -> bool {
    oxhive_engine_models::is_model(name, &machine(Places::ONE, false))
}
/// Where a processor is are properties of it too, and nothing of its model. A machine that has processors says them itself.
pub fn without_places(text: &str) -> Result<String, String> {
    let name = text.split(',').next().unwrap_or_default();
    let mut left = Vec::new();
    for part in text.split(',') {
        let Some((key, value)) = part.split_once('=').filter(|(k, _)| matches!(*k, "apic-id" | "node-id") || PLACES.contains(k)) else {
            left.push(part);
            continue;
        };
        // -1 in the others is that nobody has said it.
        let range = if key == "apic-id" { 0..=i64::from(u32::MAX) } else { -1..=i64::from(i32::MAX) };
        if signed(value).ok().is_none_or(|n| !range.contains(&n)) {
            return Err(format!("can't apply global {name}-{}-cpu.{part}: Parameter '{key}' expects a number that fits in 32 bits", architecture()));
        }
    }
    Ok(left.join(","))
}
/// For a machine whose processors do not run.
pub fn still(text: Option<&str>, places: Places, small: bool) -> Result<Processor, String> {
    processor(text.unwrap_or(by_itself()), &machine(places, small), &Node::translated(None))
}

/// What others tell of the processors to the guest.
pub struct About {
    pub shape: [u32; 3],
    /// EAX and EDX of their leaf 1.
    pub says: [u32; 2],
    /// What the firmware puts in the register 0x3A of each one.
    pub control: Option<u64>,
    /// How many bits an address has.
    pub bits: u32,
}

impl About {
    pub fn of(p: &Processor, shape: &Shape) -> About {
        let [eax, _, _, edx] = p.answer(0, &Now::FRESH, 1, 0);
        About { shape: shape.three(), says: [eax, edx], control: p.control(), bits: p.address_bits }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_one_has_its_place() {
        let s = Shape { sockets: 2, places: Places { threads: 2, cores: 3, modules: 1, dies: 1 } };
        assert_eq!(s.ids(12).unwrap(), [0, 1, 2, 3, 4, 5, 8, 9, 10, 11, 12, 13]);
        assert_eq!((s.three(), s.place(9)), ([2, 3, 2], [1, 0, 0, 1, 1]));
        assert!(Shape { sockets: 200, places: Places { cores: 3, ..Places::ONE } }.ids(255).is_err());
    }

    #[test]
    fn a_place_is_not_of_the_model() {
        assert_eq!(without_places("qemu64,apic-id=0,sse3=on,socket-id=0x1"), Ok("qemu64,sse3=on".into()));
        for bad in ["qemu64,apic-id=x", "qemu64,apic-id=0x100000000", "qemu64,core-id=-2"] {
            assert!(without_places(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn one_that_does_not_run_is_described() {
        let a = About::of(&still(Some("qemu64"), Places::ONE, false).unwrap(), &Shape::default());
        assert_eq!((a.says[0], a.control), (0x60fb1, None));
        assert!(still(Some("host"), Places::ONE, false).is_err() && has("host") && has("EPYC-Rome-v2") && !has("nothing"));
    }
}
