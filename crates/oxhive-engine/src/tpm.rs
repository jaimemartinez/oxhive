// Spec: docs/engine-specs/tpm.md
//! The TPM of the machine: the one that `-tpmdev` says, behind the registers that `-device tpm-crb` or `tpm-tis` puts.
use crate::chars::Chars;
use crate::engine::Engine;
use crate::line::Values;
use crate::moves::Goes;
use oxhive_blocks::options::is_identifier;
use oxhive_engine_base::{Device, Kind, Machine, Made, Memory, Options, Refused, Slot, Space};
use oxhive_engine_boards::Pc;
use oxhive_engine_boot::fw_cfg::Item;
use oxhive_engine_tables::machine as about;
use oxhive_engine_talk::json::{Json, object};
use oxhive_engine_talk::qmp::{Order, orders};
use oxhive_engine_tpm::{KINDS, Version, Worker, crb, emulator, passthrough, ppi, tis};
use std::path::Path;
use std::sync::Arc;
use zeroize::Zeroizing;

/// Where it is.
#[derive(Debug, PartialEq)]
enum Way {
    /// A program with a channel of control.
    Emulator(String),
    /// The one of the node, and the file that cancels.
    Passthrough(Option<String>, Option<String>),
}

/// What `-tpmdev` says.
#[derive(Debug, PartialEq)]
pub struct Wanted {
    id: String,
    way: Way,
}

impl Wanted {
    pub fn read(v: &Values) -> Result<Wanted, String> {
        let id = v.get("id").ok_or("Parameter 'id' is missing")?;
        if !is_identifier(id) {
            return Err("Parameter 'id' expects an identifier".into());
        }
        let way = match v.get("type").ok_or("Parameter 'type' is missing")? {
            "emulator" => {
                v.only(&["id", "type", "chardev"])?;
                Way::Emulator(v.get("chardev").ok_or("tpm-emulator: parameter 'chardev' is missing")?.into())
            }
            "passthrough" => {
                v.only(&["id", "type", "path", "cancel-path"])?;
                Way::Passthrough(v.get("path").map(String::from), v.get("cancel-path").map(String::from))
            }
            _ => return Err("Parameter 'type' expects a TPM backend type".into()),
        };
        Ok(Wanted { id: id.into(), way })
    }
}

/// The registers that the guest sees.
#[derive(Clone, Debug)]
pub struct Registers {
    kind: &'static Kind,
    name: String,
    /// The guest can leave orders for its firmware.
    ppi: bool,
    of: String,
    options: Options,
}

/// Whether a type of `-device` is one of these.
pub fn is_one(driver: &str) -> bool {
    [crb::KIND.name, tis::KIND.name].contains(&driver)
}
/// Those that `-device` takes.
pub fn kinds() -> impl Iterator<Item = &'static Kind> {
    KINDS.iter().copied().filter(|k| is_one(k.name))
}

impl Registers {
    pub fn read(v: &Values) -> Result<Registers, String> {
        let driver = v.get("driver").unwrap_or_default();
        let kind = kinds().find(|k| k.name == driver).ok_or_else(|| format!("'{driver}' is not a valid device model name"))?;
        let of = v.get("tpmdev").ok_or("'tpmdev' property is required")?.to_string();
        let ppi = v.yes("ppi")? != Some(false);
        let options = Options(v.0.iter().filter(|(k, _)| !matches!(k.as_str(), "driver" | "id")).cloned().collect());
        // What is wrong is said before anybody speaks with the TPM.
        kind.make(&options).map_err(|e| e.to_string())?;
        Ok(Registers { kind, name: v.get("id").unwrap_or(kind.name).into(), ppi, of, options })
    }
}

/// What it holds goes with the machine.
pub struct Goer(pub Worker);
impl Goes for Goer {
    fn take(&self) -> Result<Zeroizing<Vec<u8>>, String> {
        self.0.take().map(|s| Zeroizing::new(s.as_slice().to_vec()))
    }
    fn put(&self, state: &[u8]) -> Result<(), String> {
        self.0.put(state)
    }
    fn goes_on(&self) -> Result<(), String> {
        self.0.goes_on()
    }
}

/// A TPM that has answered, with the registers for it.
pub struct Tpm {
    wanted: Wanted,
    registers: Registers,
    version: Version,
    pub worker: Arc<Goer>,
}

impl Tpm {
    pub fn open(wanted: Wanted, registers: Registers, chars: &Chars, comes: bool) -> Result<Tpm, String> {
        let (worker, version) = match &wanted.way {
            Way::Emulator(name) => {
                let c = chars.get(name).ok_or_else(|| format!("tpm-emulator: tpm chardev '{name}' not found"))?;
                c.take()?;
                let (now, again) = c.control().map_err(|e| format!("tpm-emulator: '{name}': {e}"))?;
                emulator(now, Some(Box::new(again)), comes).map_err(|e| if e.contains("tpm-emulator") { e } else { format!("tpm-emulator: '{name}': {e}") })?
            }
            Way::Passthrough(path, cancel) => passthrough(Path::new(path.as_deref().unwrap_or("/dev/tpm0")), cancel.as_deref().map(Path::new))?,
        };
        if registers.of != wanted.id {
            return Err(format!("Property '{}.tpmdev' can't find value '{}'", registers.kind.name, registers.of));
        }
        if version == Version::Old && registers.kind.name == crb::KIND.name {
            return Err("tpm-crb is only for a TPM of version 2: this one is of 1.2, and tpm-tis has it".into());
        }
        Ok(Tpm { wanted, registers, version, worker: Arc::new(Goer(worker)) })
    }

    /// In its place of the machine.
    pub fn put(&self, pc: &Pc) -> Result<Arc<Slot>, Refused> {
        let r = &self.registers;
        let machine = &pc.machine;
        let slot = if r.kind.name == crb::KIND.name {
            let slot = pc.chip(&r.name, r.kind, &r.options, &[], &[])?;
            machine.place(&slot, 0, Some((Space::MEMORY, crb::AT)));
            machine.place(&slot, 1, Some((Space::MEMORY, crb::AT + crb::BUFFER_AT)));
            slot
        } else {
            let setup = tis::Setup { version: self.version, ..tis::Tis::setup(&r.options)? };
            let irq = u16::from(setup.irq);
            let slot = machine.add(&r.name, Made::of::<tis::Tis>(setup)?)?;
            machine.place(&slot, 0, Some((Space::MEMORY, tis::AT)));
            let isa = pc.south.shape().lines_in.iter().find(|l| l.name == "isa").map(|l| l.first).ok_or_else(|| Refused::new("this machine has no interrupts of ISA"))?;
            machine.join(&slot, tis::IRQ, &pc.south, isa + irq);
            slot
        };
        if r.ppi {
            let memory = machine.add(ppi::KIND.name, Made::of::<ppi::Ppi>(())?)?;
            machine.place(&memory, 0, Some((Space::MEMORY, ppi::AT)));
        }
        machine.set_outside(&slot, |back| self.worker.0.outside(back));
        Ok(slot)
    }

    /// For the tables.
    pub fn about(&self) -> about::Tpm {
        let kind = match self.version {
            Version::Old => about::TpmKind::Old,
            Version::Two if self.registers.kind.name == crb::KIND.name => about::TpmKind::Crb,
            Version::Two => about::TpmKind::Tis,
        };
        about::Tpm { kind, asks: self.registers.ppi }
    }
    /// For the firmware.
    pub fn file(&self) -> Option<(String, Item)> {
        self.registers.ppi.then(|| ("etc/tpm/config".into(), Item::bytes(ppi::config(self.version))))
    }

    /// Before the machine starts again, with everything stopped: if the guest asked for it, nobody finds in its memory what it had there.
    pub fn before_reset(machine: &Arc<Machine>) {
        if ppi::wants_memory_cleared(machine) {
            clear(&machine.memory());
        }
    }

    fn said(&self) -> Json {
        let (kind, data) = match &self.wanted.way {
            Way::Emulator(name) => ("emulator", object([("chardev", name.as_str().into())])),
            Way::Passthrough(path, cancel) => {
                let all = [("path", path), ("cancel-path", cancel)];
                ("passthrough", object(all.into_iter().filter_map(|(k, v)| Some((k, v.as_deref()?.into())))))
            }
        };
        object([("id", self.wanted.id.as_str().into()), ("model", self.registers.kind.name.into()), ("options", object([("type", kind.into()), ("data", data)]))])
    }
}

/// Zeros in all that can be written. What has them already is only read, so that memory that nobody has used yet takes no room.
fn clear(memory: &Memory) {
    const ZEROS: [u8; 4096] = [0; 4096];
    let mut page = vec![0; ZEROS.len()];
    for (at, piece, read_only) in memory.pieces() {
        if read_only {
            continue;
        }
        let end = at + piece.len() as u64;
        for at in (at..end).step_by(ZEROS.len()) {
            let n = (end - at).min(ZEROS.len() as u64) as usize;
            // They are inside of it.
            if memory.read(at, &mut page[..n]).is_ok() && page[..n] != ZEROS[..n] {
                let _ = memory.write(at, &ZEROS[..n]);
            }
        }
    }
    oxhive_engine_base::secret::wipe(&mut page);
}

fn names(all: impl IntoIterator<Item = &'static str>) -> Json {
    Json::List(all.into_iter().map(Json::from).collect())
}

pub const ORDERS: &[Order<Engine>] = &[
    Order::new(orders::QUERY_TPM, |e, _| Ok(Json::List(e.tpm.iter().map(Tpm::said).collect()))),
    Order::new(orders::QUERY_TPM_MODELS, |_, _| Ok(names(kinds().map(|k| k.name)))),
    Order::new(orders::QUERY_TPM_TYPES, |_, _| Ok(names(["passthrough", "emulator"]))),
];

#[cfg(test)]
mod tests {
    use super::*;
    use oxhive_engine_base::Part;

    fn dev(text: &str) -> Result<Wanted, String> {
        Wanted::read(&Values::of(text, Some("type")))
    }
    fn registers(text: &str) -> Result<Registers, String> {
        Registers::read(&Values::of(text, Some("driver")))
    }

    #[test]
    fn what_is_wrong_is_said() {
        assert_eq!(dev("emulator,id=a,chardev=c").unwrap(), Wanted { id: "a".into(), way: Way::Emulator("c".into()) });
        assert_eq!(dev("emulator,id=a").unwrap_err(), "tpm-emulator: parameter 'chardev' is missing");
        assert!(dev("emulator,chardev=c").is_err() && dev("other,id=a").is_err() && dev("passthrough,id=a,chardev=c").is_err());
        assert_eq!(registers("tpm-crb").unwrap_err(), "'tpmdev' property is required");
        assert_eq!(registers("tpm-tis,tpmdev=a,irq=16").unwrap_err(), "IRQ 16 is outside valid range of 0 to 15");
        assert!(registers("tpm-crb,tpmdev=a,irq=5").is_err() && registers("tpm-crb,tpmdev=a,ppi=maybe").is_err());
        assert!(!registers("tpm-tis,tpmdev=a,ppi=off").unwrap().ppi && registers("tpm-crb,tpmdev=a").unwrap().ppi);
        let none = Tpm::open(dev("emulator,id=a,chardev=c").unwrap(), registers("tpm-crb,tpmdev=a").unwrap(), &Chars::default(), false);
        assert_eq!(none.err().unwrap(), "tpm-emulator: tpm chardev 'c' not found");
    }

    #[test]
    fn all_the_memory_is_cleared() {
        let part = |start, len| Part { start, len, file: None, read_only: false };
        let memory = Memory::new(vec![part(0, 0x5000), part(0x10_0000, 0x3000)]).unwrap();
        let all = [0, 0xfff, 0x4ffe, 0x10_0000, 0x10_2ffe];
        all.iter().for_each(|at| memory.write(*at, &[7, 7]).unwrap());
        clear(&memory);
        for at in all {
            let mut b = [1; 2];
            memory.read(at, &mut b).unwrap();
            assert_eq!(b, [0; 2]);
        }
    }
}
