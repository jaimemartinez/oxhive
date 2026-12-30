// Spec: docs/engine-specs/virtio-scsi.md
// Public: SCSI Block Commands - 3 (SBC-3), T10/BSR INCITS 514; SCSI Primary Commands - 3 (SPC-3), T10/1416-D; SCSI Multi-Media Commands - 6 (MMC-6), T10/1836-D
//! A SCSI disk and a SCSI CD, and the bus that they are in, for any controller: one in the PCI bus, one of VirtIO, one of USB. What a command does is in [`commands`], and how its bytes travel, whole or in portions, in
//! [`bus`]: a controller has a [`bus::Bus`] inside.
pub mod bus;
pub mod commands;
mod pages;
#[cfg(test)]
mod tests;

use crate::ata::{CD_SECTOR, Medium, SECTOR};
use oxhive_engine_base::{Opt, Options, Refused, state};

/// What went wrong or what happened: its key, its code and what is added to it. All 0 if nothing did.
pub type Sense = [u8; 3];

pub mod key {
    pub const NOT_READY: u8 = 2;
    pub const MEDIUM: u8 = 3;
    pub const HARDWARE: u8 = 4;
    pub const ILLEGAL: u8 = 5;
    pub const ATTENTION: u8 = 6;
    pub const PROTECTED: u8 = 7;
    pub const ABORTED: u8 = 0xb;
}
pub mod why {
    use super::{Sense, key};
    pub const NONE: Sense = [0; 3];
    pub const EMPTY: Sense = [key::NOT_READY, 0x3a, 0];
    pub const UNREADABLE: Sense = [key::MEDIUM, 0x11, 0];
    pub const LENGTH: Sense = [key::ILLEGAL, 0x1a, 0];
    pub const COMMAND: Sense = [key::ILLEGAL, 0x20, 0];
    pub const BEYOND: Sense = [key::ILLEGAL, 0x21, 0];
    pub const FIELD: Sense = [key::ILLEGAL, 0x24, 0];
    pub const NO_UNIT: Sense = [key::ILLEGAL, 0x25, 0];
    pub const PARAMETER: Sense = [key::ILLEGAL, 0x26, 0];
    pub const FORMAT: Sense = [key::ILLEGAL, 0x30, 0];
    pub const SAVED: Sense = [key::ILLEGAL, 0x39, 0];
    pub const LOCKED: Sense = [key::ILLEGAL, 0x53, 2];
    pub const LOCKED_EMPTY: Sense = [key::NOT_READY, 0x53, 2];
    pub const CHANGED: Sense = [key::ATTENTION, 0x28, 0];
    pub const RESET: Sense = [key::ATTENTION, 0x29, 0];
    pub const GREW: Sense = [key::ATTENTION, 0x2a, 9];
    pub const TAKEN_OUT: Sense = [key::ATTENTION, 0x3a, 0];
    pub const UNITS: Sense = [key::ATTENTION, 0x3f, 0xe];
    pub const READ_ONLY: Sense = [key::PROTECTED, 0x27, 0];
    pub const FULL: Sense = [key::PROTECTED, 0x27, 7];
    /// The drive below failed, and it does not say how.
    pub const FAILED: Sense = [key::ABORTED, 0, 6];
}
/// How a command ended.
pub mod status {
    pub const GOOD: u8 = 0;
    pub const CHECK: u8 = 2;
}

/// The 18 bytes of a sense, as REQUEST SENSE and what tells it by itself give it.
pub fn fixed(sense: Sense) -> [u8; 18] {
    let mut b = [0; 18];
    (b[0], b[2], b[7], b[12], b[13]) = (0x70, sense[0], 10, sense[1], sense[2]);
    b
}

/// What a disk or a CD is. It never changes.
#[derive(Clone, Debug)]
pub struct Setup {
    pub cd: bool,
    pub vendor: String,
    pub product: String,
    pub version: String,
    pub serial: Option<String>,
    /// Its name, which may be its serial number.
    pub id: Option<String>,
    pub wwn: u64,
    pub port_wwn: u64,
    pub port: u16,
    pub scsi: u8,
    /// The most that one command moves, and gives back, in bytes.
    pub most: u64,
    pub most_back: u64,
    pub rotation: u16,
    pub removable: bool,
    pub dpofua: bool,
    pub block: u32,
    pub physical: u32,
    pub least: u32,
    pub best: u32,
    /// What it gives back at once; 0 if it does not.
    pub grain: u32,
    pub writes_through: bool,
    pub shape: Option<(u16, u8, u8)>,
}
/// Where a unit is: its target and its number.
pub type Place = (u16, u16);

const fn opt(name: &'static str, kind: &'static str, about: &'static str) -> Opt {
    Opt { name, kind, about }
}
/// What a person can say of `scsi-hd`, and of `scsi-cd` but for the last ones.
pub const OF_A_UNIT: &[Opt] = &[
    opt("vendor", "text", "who made it, of which the guest sees 8 letters"),
    opt("product", "text", "its name, of which the guest sees 16 letters"),
    opt("ver", "text", "its version, of which the guest sees 4 letters"),
    opt("serial", "text", "its number, of 36 letters at most"),
    opt("device_id", "text", "its name for the guest: its number, if it is not said"),
    opt("wwn", "number", "its number for the whole world"),
    opt("port_wwn", "number", "that of its port"),
    opt("port_index", "number", "which port of it this is"),
    opt("scsi_version", "number", "the version of SCSI that it says that it follows"),
    opt("max_io_size", "number", "the most bytes that one command moves"),
    opt("logical_block_size", "number", "its blocks"),
    opt("physical_block_size", "number", "what its drive writes at once"),
    opt("min_io_size", "number", "the least that it is good to ask for"),
    opt("opt_io_size", "number", "the best"),
    opt("discard_granularity", "number", "what it gives back at once, or 0 if the guest gives no room back"),
    opt("write-cache", "yes", "off if what is written is safe before it is said to be done"),
    opt("max_unmap_size", "number", "the most bytes that one order gives back"),
    opt("rotation_rate", "number", "1 if it does not turn"),
    opt("removable", "yes", "it can be taken out"),
    opt("dpofua", "yes", "it says that it has writes that are safe at once"),
    opt("cyls", "number", "its cylinders, up to 65535"),
    opt("heads", "number", "its heads, up to 255"),
    opt("secs", "number", "the sectors of each track, up to 255"),
];
const NOT_OF_A_CD: usize = 7;
pub fn options_of(cd: bool) -> &'static [Opt] {
    if cd { &OF_A_UNIT[..OF_A_UNIT.len() - NOT_OF_A_CD] } else { OF_A_UNIT }
}
/// The option that says the units of a controller. The drive of each one is its number in the list.
pub const OPTIONS: &[Opt] = &[Opt { name: "units", kind: "text", about: "what there is in each place, as 0.0:hd/1.0:cd, by target and number, and after each one what it is, as 0.0:hd:serial=A1" }];

/// The units that [`OPTIONS`] says, in the order of their drives, for a controller with so many targets and numbers.
pub fn setups(options: &Options, targets: u16, units: u16) -> Result<Vec<(Place, Setup)>, Refused> {
    let mut all: Vec<(Place, Setup)> = Vec::new();
    for one in options.text("units").unwrap_or("").split('/').filter(|o| !o.is_empty()) {
        let bad = |why: &str| Refused::new(format!("units={one}: {why}"));
        let mut words = one.split(':');
        let place = words.next().and_then(|p| p.split_once('.')).and_then(|(t, l)| Some((t.parse().ok()?, l.parse().ok()?)));
        let place: Place = place.filter(|(t, l)| *t < targets && *l < units).ok_or_else(|| bad("it begins with its place, and this controller has not that one"))?;
        if all.iter().any(|(p, _)| *p == place) {
            return Err(bad("there is already one there"));
        }
        // The number of a drive has 8 bits.
        if all.len() == 256 {
            return Err(bad("there are 256 already"));
        }
        let cd = match words.next() {
            Some("hd") => false,
            Some("cd") => true,
            _ => return Err(bad("it is hd or cd")),
        };
        let own = Options(words.map(|w| w.split_once('=').map(|(n, v)| (n.into(), v.into()))).collect::<Option<_>>().ok_or_else(|| bad("what it is goes as name=value"))?);
        all.push((place, Setup::of(cd, &own)?));
    }
    Ok(all)
}

impl Setup {
    /// From the words of `scsi-hd` and `scsi-cd`.
    pub fn of(cd: bool, options: &Options) -> Result<Setup, Refused> {
        fn refused<T>(text: String) -> Result<T, Refused> {
            Err(Refused::new(text))
        }
        if let Some((other, _)) = options.0.iter().find(|(n, _)| !options_of(cd).iter().any(|o| o.name == n)) {
            return refused(format!("Property '{}.{other}' not found", if cd { "scsi-cd" } else { "scsi-hd" }));
        }
        let text = |name: &str| match options.text(name) {
            Some(t) if !t.is_ascii() => refused(format!("{name}={t}: it has only plain letters")),
            t => Ok(t.map(str::to_string)),
        };
        let number = |name: &str| match options.number(name) {
            Err(_) => refused(format!("Parameter '{name}' expects integer")),
            n => n,
        };
        let within = |name: &str, most: u64, or: u64| match number(name)? {
            Some(n) if n > most => refused(format!("{name}={n}: it goes up to {most}")),
            n => Ok(n.unwrap_or(or)),
        };
        let serial = text("serial")?;
        let id = text("device_id")?;
        if serial.as_ref().is_some_and(|s| s.len() > 36) {
            return refused("The serial number can't be longer than 36 characters".into());
        }
        if id.is_none() && serial.as_ref().is_some_and(|s| s.len() > 20) {
            return refused("The serial number can't be longer than 20 characters when it is also used as the default for device_id".into());
        }
        if id.as_ref().is_some_and(|i| i.len() > 247) {
            return refused("device_id: it has 247 letters at most".into());
        }
        let own = if cd { CD_SECTOR } else { SECTOR };
        let block = number("logical_block_size")?.unwrap_or(own);
        let physical = number("physical_block_size")?.unwrap_or(own.max(block));
        for (name, n) in [("logical_block_size", block), ("physical_block_size", physical)] {
            if !n.is_power_of_two() || !(SECTOR..=1 << 21).contains(&n) {
                return refused(format!("parameter {name} must be a power of 2 between 512 and 2097152"));
            }
        }
        if block > physical {
            return refused("logical_block_size > physical_block_size not supported".into());
        }
        let mut sizes = [0; 3];
        for (name, here) in ["min_io_size", "opt_io_size", "discard_granularity"].iter().zip(&mut sizes) {
            let most = if *name == "min_io_size" { u64::from(u16::MAX) * block } else { 1 << 31 };
            let n = number(name)?.filter(|n| *n != 0xffff_ffff);
            *here = n.unwrap_or(if *name == "discard_granularity" { block.max(4096) } else { 0 });
            if !here.is_multiple_of(block) {
                return refused(format!("{name} must be a multiple of logical_block_size"));
            }
            if *here > most {
                return refused(format!("{name}={here}: it goes up to {most}"));
            }
        }
        let says = [("cyls", 65535), ("heads", 255), ("secs", 255)];
        let mut shape = [0; 3];
        if says.iter().any(|(n, _)| options.text(n).is_some()) {
            for ((name, most), here) in says.iter().zip(&mut shape) {
                *here = number(name)?.unwrap_or(0);
                if !(1..=*most).contains(here) {
                    return refused(format!("{name} must be between 1 and {most}"));
                }
            }
        }
        let yes = |name: &str| options.yes(name).map(|y| y == Some(true));
        Ok(Setup {
            cd,
            vendor: text("vendor")?.unwrap_or_else(|| "QEMU".into()),
            product: text("product")?.unwrap_or_else(|| if cd { "QEMU CD-ROM" } else { "QEMU HARDDISK" }.into()),
            version: text("ver")?.unwrap_or_else(|| "2.5+".into()),
            id: id.or_else(|| serial.clone()),
            serial,
            wwn: number("wwn")?.unwrap_or(0),
            port_wwn: number("port_wwn")?.unwrap_or(0),
            port: within("port_index", u16::MAX.into(), 0)? as u16,
            scsi: within("scsi_version", u8::MAX.into(), 5)? as u8,
            most: number("max_io_size")?.unwrap_or(0x7fff_ffff),
            most_back: number("max_unmap_size")?.unwrap_or(1 << 30),
            rotation: within("rotation_rate", u16::MAX.into(), 0)? as u16,
            removable: cd || yes("removable")?,
            dpofua: yes("dpofua")?,
            block: block as u32,
            physical: physical as u32,
            least: sizes[0] as u32,
            best: sizes[1] as u32,
            grain: sizes[2] as u32,
            writes_through: options.yes("write-cache")? == Some(false),
            shape: (shape[0] != 0).then_some((shape[0] as u16, shape[1] as u8, shape[2] as u8)),
        })
    }
}

state! {
    /// All that a guest can notice of a unit but what is on its way.
    pub struct UnitState: "scsi-unit", version 1 {
        /// Not known until whoever serves it has said it.
        pub medium: Option<Medium>,
        /// How many blocks it had when the guest asked for them last: with more, the new ones are of no use until it asks again.
        pub blocks: u64,
        /// The guest may turn this off: from then on what is written is safe before it is told that it is done. It goes with the machine.
        pub keeps_writes: bool,
        /// Of the last command that failed, until it is asked for or another command comes.
        pub sense: [u8; 3],
        /// The guest was told that one with the end of its command.
        pub knows: bool,
        /// What is to be told to the guest instead of doing its next command.
        pub attention: [u8; 3],
        /// The disc is another one, and the guest does not know yet.
        pub changed: bool,
        pub open: bool,
        pub locked: bool,
        /// Whether to tell that there is a new disc, and that a person wants it out, to a guest that asks what happened.
        pub news: bool,
        pub wants_out: bool,
    }
}

impl UnitState {
    pub fn new(setup: &Setup) -> UnitState {
        UnitState { medium: None, blocks: 0, keeps_writes: !setup.writes_through, sense: why::NONE, knows: false, attention: why::RESET, changed: false, open: false, locked: false, news: false, wants_out: false }
    }
    pub fn check(&self) -> Result<(), Refused> {
        let good = self.blocks <= 1 << 54 && self.medium.as_ref().is_none_or(|m| m.sectors <= 1 << 54);
        if good { Ok(()) } else { Err(Refused::new("a SCSI unit has more than what any has")) }
    }
}
