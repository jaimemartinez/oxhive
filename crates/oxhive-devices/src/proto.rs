//! What is asked and answered: one line of JSON each way, and one question per connection. The
//! device that is given goes with the answer, already open.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

pub const SOCKET: &str = "/run/oxhive-devices/vm.sock";
pub const MAX_QUESTION: u64 = 4 << 10;
pub const MAX_ANSWER: u64 = 1 << 20;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
pub enum Ask {
    /// The devices of the node, also those that cannot be given, with the reason.
    List {},
    /// Which of these are plugged in now, in the same order. It touches nothing.
    Find { ids: Vec<Id> },
    /// Take it from the node. `Given` comes with it open, and nobody else has it until it is closed.
    Give { id: Id },
}

/// How a device is known, whatever it is called today. As a text: `usb:0951:1666:serial:ABC` goes
/// with it to any port, and `usb:0951:1666:port:0000:00:14.0/0/3.2` is the one plugged in there. Cards
/// are only known by where they are: `pci:10de:2684:port:0000:00/01.0/00.0`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Id {
    pub bus: Bus,
    /// Who made it and what it is, in the numbers of its bus.
    pub vendor: u16,
    pub product: u16,
    pub by: By,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Bus {
    #[default]
    Usb,
    Pci,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum By {
    Serial(String),
    Port(String),
}

/// What can be part of an `Id`: it is shown, saved and looked for as it is.
pub(crate) fn plain(t: &str) -> bool {
    (1..=126).contains(&t.len()) && t.bytes().all(|b| b.is_ascii_graphic())
}

impl fmt::Display for Id {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (how, what) = match &self.by { By::Serial(s) => ("serial", s), By::Port(p) => ("port", p) };
        let bus = match self.bus { Bus::Usb => "usb", Bus::Pci => "pci" };
        write!(f, "{bus}:{:04x}:{:04x}:{how}:{what}", self.vendor, self.product)
    }
}

impl FromStr for Id {
    type Err = String;
    fn from_str(t: &str) -> std::result::Result<Self, String> {
        let hex = |t: &str| (t.len() == 4 && t.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))).then(|| u16::from_str_radix(t, 16).ok()).flatten();
        let read = || {
            let mut parts = t.splitn(5, ':');
            let bus = match parts.next()? { "usb" => Bus::Usb, "pci" => Bus::Pci, _ => return None };
            let (vendor, product, how, what) = (hex(parts.next()?)?, hex(parts.next()?)?, parts.next()?, parts.next()?);
            let what = plain(what).then(|| what.to_string())?;
            let by = match how { "serial" if bus == Bus::Usb => By::Serial(what), "port" => By::Port(what), _ => return None };
            Some(Id { bus, vendor, product, by })
        };
        read().ok_or_else(|| "that is not a device".into())
    }
}

impl TryFrom<String> for Id {
    type Error = String;
    fn try_from(t: String) -> std::result::Result<Self, String> {
        t.parse()
    }
}

impl From<Id> for String {
    fn from(id: Id) -> Self {
        id.to_string()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Device {
    #[serde(default)]
    pub bus: Bus,
    /// To know it by itself, in any port. Null if it has no serial number.
    pub serial: Option<Id>,
    /// Another one plugged in has the same serial number, so only the port tells them apart.
    pub twins: bool,
    /// To know it by where it is plugged in.
    pub port: Id,
    /// What its maker calls it.
    pub name: String,
    /// What it does: `Drive`, `Keyboard`...
    pub what: String,
    /// Where it is plugged in, for a person.
    pub place: String,
    /// The number that the kernel gave it when it was plugged in. Another one is another time.
    pub number: String,
    /// Why it cannot be given now. Null if it can.
    pub why: Option<String>,
    /// What the node loses with it.
    pub notes: Vec<String>,
    /// A machine has it.
    pub given: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Given {
    pub name: String,
    pub number: String,
    /// The addresses of a card, one for each of its functions, from the first. A card is not handed over: what comes
    /// with it only has to stay open until QEMU has opened the card.
    #[serde(default)]
    pub parts: Vec<String>,
    /// The group of the card, which is its number in `/dev/vfio`.
    #[serde(default)]
    pub group: Option<u32>,
}

/// `absent`: this module is not there or does not answer. `missing`: the device is not plugged in.
/// `refused`: it is, but it cannot be given now.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "why", content = "message", rename_all = "lowercase")]
pub enum Fault {
    Absent(String),
    Missing(String),
    Refused(String),
    Failed(String),
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (Self::Absent(m) | Self::Missing(m) | Self::Refused(m) | Self::Failed(m)) = self;
        f.write_str(m)
    }
}

impl std::error::Error for Fault {}

pub type Result<T> = std::result::Result<T, Fault>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_unknown_is_understood() {
        let read = |t: &str| serde_json::from_str::<Ask>(t);
        assert_eq!(read(r#"{"op":"list"}"#).unwrap(), Ask::List {});
        for id in ["pci:10de:2684:port:0000:00/01.0/00.0", "usb:0951:1666:serial:A:B/9", "usb:0951:1666:port:0000:00:14.0/0/3.2"] {
            assert_eq!(id.parse::<Id>().unwrap().to_string(), id);
            assert!(read(&format!(r#"{{"op":"give","id":"{id}"}}"#)).is_ok());
        }
        for bad in ["", "usb", "usb:0951:1666", "usb:951:1666:serial:A", "usb:0951:16F6:serial:A", "usb:0951:1666:serial:", "usb:0951:1666:serial:a b", "usb:0951:1666:serial:a\n", "usb:0951:1666:path:/dev/sda", "pci:0951:1666:serial:A", "usb:+951:1666:serial:A"] {
            assert!(bad.parse::<Id>().is_err(), "{bad}");
        }
        for bad in ["{}", r#"{"op":"give"}"#, r#"{"op":"give","id":"/dev/sda"}"#, r#"{"op":"list","all":true}"#, r#"{"op":"give","id":7}"#] {
            assert!(read(bad).is_err(), "{bad}");
        }
    }
}
