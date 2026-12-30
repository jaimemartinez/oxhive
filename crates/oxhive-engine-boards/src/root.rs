// Own
//! The first bus of PCI of a board that is no PC, and who is in each of its places.
use crate::board::Buses;
use crate::pc::line;
use oxhive_engine_base::{Kind, Machine, Options, Refused, Slot};
use oxhive_engine_pci::{Bus, FunctionLines, Link, Seat};
use std::sync::Arc;

pub struct Root {
    machine: Arc<Machine>,
    /// The bridge to the processors. Its lines `pins` are four for each of the 32 devices.
    bridge: Arc<Slot>,
    link: Link,
    /// Address 0 is good for a BAR.
    zero: bool,
    seats: Vec<(Seat, Arc<Slot>)>,
}

impl Root {
    pub fn new(machine: &Arc<Machine>, bridge: &Arc<Slot>, link: Link) -> Result<Root, Refused> {
        line(&bridge.shape().lines_in, "pins")?;
        Ok(Root { machine: machine.clone(), bridge: bridge.clone(), link, zero: false, seats: Vec::new() })
    }
    /// In this machine a BAR can be at address 0.
    pub fn with_zero(self) -> Root {
        Root { zero: true, ..self }
    }
    /// Somebody is there already.
    pub fn having(mut self, seat: Seat, slot: &Arc<Slot>) -> Root {
        self.seats.push((seat, slot.clone()));
        self
    }
}

impl Buses for Root {
    fn add(&mut self, name: &str, kind: &Kind, mut options: Options) -> Result<Arc<Slot>, Refused> {
        if Bus::new(options.fitting("bus")?.unwrap_or(0))? != Bus::ROOT {
            return Err(Refused::new(format!("{name}: there is no such bus")));
        }
        if options.text("addr").is_none() {
            let free = (0..32).find(|d| !self.seats.iter().any(|(s, _)| s.device() == *d)).ok_or_else(|| Refused::new(format!("{name}: there is no place left in the bus")))?;
            options.0.push(("addr".into(), format!("{free:x}")));
        }
        let link = if self.link == Link::Root { "root" } else { "pci" };
        options.0.push(("link".into(), link.into()));
        if self.zero {
            options.0.push(("zero".into(), "on".into()));
        }
        let seat = Seat::of(&options)?;
        if self.seats.iter().any(|(s, _)| s.devfn == seat.devfn) {
            return Err(Refused::new(format!("{name}: {:02x}.{} is taken", seat.device(), seat.function())));
        }
        let made = kind.make(&options)?;
        let lines = FunctionLines::of(made.shape()).ok_or_else(|| Refused::new(format!("{name}: it is not of PCI")))?;
        let pins = line(&self.bridge.shape().lines_in, "pins")? + u16::from(seat.device()) * 4;
        let slot = self.machine.add(name, made)?;
        self.machine.join(&slot, lines.out, &self.bridge, pins + u16::from(lines.pin));
        self.seats.push((seat, slot.clone()));
        Ok(slot)
    }
    fn path_of(&self, slot: &Arc<Slot>) -> Option<String> {
        self.seats.iter().find(|(_, s)| Arc::ptr_eq(s, slot)).map(|(s, _)| format!("0000:00:{:02x}.{:x}", s.device(), s.function()))
    }
}
