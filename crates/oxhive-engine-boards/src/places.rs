// Spec: docs/engine-specs/riscv-virt.md
//! The places for devices of VirtIO in memory that a board without PCI, or besides it, has: how many there are is known before any device is there.
use crate::board::Buses;
use oxhive_engine_base::{Kind, Machine, Options, Refused, Slot, Space};
use std::sync::Arc;

struct Place {
    at: u64,
    /// The input of the interrupt controller.
    line: (Arc<Slot>, u16),
    free: bool,
}

/// Those places, and the buses that the board has besides them.
pub struct Places {
    machine: Arc<Machine>,
    all: Vec<Place>,
    others: Option<Box<dyn Buses>>,
}

/// Over whoever says that nobody is there.
const OVER: i32 = 1;

impl Places {
    pub fn new(machine: &Arc<Machine>) -> Places {
        Places { machine: machine.clone(), all: Vec::new(), others: None }
    }
    pub fn beside(self, others: impl Buses + 'static) -> Places {
        Places { others: Some(Box::new(others)), ..self }
    }
    /// The next one, by its number.
    pub fn place(&mut self, at: u64, to: &Arc<Slot>, line: u16) {
        self.all.push(Place { at, line: (to.clone(), line), free: true });
    }

    /// By the name of its bus, or the last one that is free, as these boards have always done.
    fn choose(&mut self, name: &str, bus: Option<&str>) -> Result<&mut Place, Refused> {
        let place = match bus {
            Some(bus) => {
                let n = bus.strip_prefix("virtio-mmio-bus.").and_then(|n| n.parse::<usize>().ok());
                let place = n.and_then(|n| self.all.get_mut(n)).ok_or_else(|| Refused::new(format!("Bus '{bus}' not found")))?;
                if !place.free {
                    return Err(Refused::new(format!("Bus '{bus}' is full")));
                }
                Some(place)
            }
            None => self.all.iter_mut().rev().find(|p| p.free),
        };
        place.ok_or_else(|| Refused::new(format!("No 'virtio-bus' bus found for device '{name}'")))
    }
}

impl Buses for Places {
    fn add(&mut self, name: &str, kind: &Kind, mut options: Options) -> Result<Arc<Slot>, Refused> {
        // Those of PCI have another name.
        if !(kind.name.starts_with("virtio-") && kind.name.ends_with("-device")) {
            let others = self.others.as_mut().ok_or_else(|| Refused::new(format!("No 'PCI' bus found for device '{}'", kind.name)))?;
            return others.add(name, kind, options);
        }
        let bus = options.text("bus").map(String::from);
        options.0.retain(|(n, _)| n != "bus");
        // It is made before the place is taken.
        let made = kind.make(&options)?;
        let machine = self.machine.clone();
        let place = self.choose(kind.name, bus.as_deref())?;
        let slot = machine.add(name, made)?;
        machine.rank(&slot, 0, OVER);
        machine.place(&slot, 0, Some((Space::MEMORY, place.at)));
        machine.join(&slot, 0, &place.line.0, place.line.1);
        place.free = false;
        Ok(slot)
    }
}
