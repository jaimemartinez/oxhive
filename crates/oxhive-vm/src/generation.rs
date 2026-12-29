//! What tells the system of a machine that it was put back in time or doubled: a number that it sees in a device of ACPI, as Microsoft
//! describes it (VM Generation ID). It stays while the machine only goes on, and is another one when its disks went back or are a copy.
//!
//! Whoever puts disks back or copies them leaves the machine without one, and it gets another before anything of it runs
//! (`Manager::bring_up`). So whatever is forgotten, or cut halfway, tells its system once too often and never once too few.

use crate::model::Settings;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// The systems that have no driver for it, and show it as a device that they do not know, or ask for its driver.
const DEAF: [&str; 8] = ["windows-7-32", "windows-7", "windows-vista", "windows-xp", "windows-2000", "windows-98", "windows-server-2008-r2", "windows-server-2003"];

/// This one, and the one that a machine has from its first day (`Vm::uuid`). Read as a number and written by us: it goes in the options of QEMU, and may come from another node.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Guid(u128);

impl Guid {
    pub fn new() -> anyhow::Result<Self> {
        let random = u128::from_str_radix(&crate::auth::random_hex(16)?, 16)?;
        // Of version 4, as any random one.
        Ok(Self((random & !(0xf << 76) & !(0b11 << 62)) | (4 << 76) | (0b10 << 62)))
    }

    /// As another platform writes it. Without anything set, or with everything, it is of nobody.
    pub fn told(text: &str) -> Option<Self> {
        text.trim().to_ascii_lowercase().parse().ok().filter(|g: &Self| ![0, u128::MAX].contains(&g.0))
    }

    /// In the order of Windows and of the tables of the firmware: its first three parts from the smallest byte. VMware writes the
    /// bytes in the order in which its machine has them, so there it is this that has to be said for them to be the same.
    pub fn swapped(self) -> Self {
        let mut b = self.0.to_be_bytes();
        b[..4].reverse();
        b[4..6].reverse();
        b[6..8].reverse();
        Self(u128::from_be_bytes(b))
    }

    /// Its bytes in the memory of a guest.
    #[cfg(test)]
    pub fn inside(self) -> [u8; 16] {
        self.swapped().0.to_be_bytes()
    }
}

impl std::fmt::Display for Guid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let n = self.0;
        write!(f, "{:08x}-{:04x}-{:04x}-{:04x}-{:012x}", n >> 96, n >> 80 & 0xffff, n >> 64 & 0xffff, n >> 48 & 0xffff, n & 0xffff_ffff_ffff)
    }
}

impl std::str::FromStr for Guid {
    type Err = &'static str;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let n = u128::from_str_radix(&s.replace('-', ""), 16).map(Self).map_err(|_| "not a GUID")?;
        if n.to_string() == s { Ok(n) } else { Err("not a GUID") }
    }
}

impl Serialize for Guid {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        to.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Guid {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        String::deserialize(from)?.parse().map_err(serde::de::Error::custom)
    }
}

/// The device. With its shape saying that it has it, it is always there: without it, its memory would not fit.
pub fn device(g: Option<Guid>) -> String {
    format!("vmgenid,id=generation,guid={}", g.unwrap_or(Guid(0)))
}

/// Whether its system does something with it, or at least takes it without a word. QEMU only has it for x86.
pub fn is_heard(s: &Settings) -> bool {
    !s.arch().is_arm() && !s.os.as_deref().is_some_and(|os| DEAF.contains(&os))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_one_is_another_and_is_read_only_as_it_is_written() {
        let (a, b) = (Guid::new().unwrap(), Guid::new().unwrap());
        assert_ne!(a, b);
        let text = a.to_string();
        assert_eq!((text.len(), &text[14..15], text.parse()), (36, "4", Ok(a)));
        assert!("89ab".contains(&text[19..20]), "{text}");
        assert_eq!(serde_json::from_value::<Guid>(serde_json::json!(a)).unwrap(), a);
        let fixed = "324e6eaf-d1d1-4bf6-bf41-b9bb6c91fb87";
        assert_eq!(fixed.parse::<Guid>().unwrap().to_string(), fixed);
        for bad in ["", "auto", "324e6eafd1d14bf6bf41b9bb6c91fb87", "324E6EAF-d1d1-4bf6-bf41-b9bb6c91fb87", "324e6eaf-d1d1-4bf6-bf41-b9bb6c91fb87,x=y"] {
            assert!(bad.parse::<Guid>().is_err(), "{bad}");
        }
    }

    #[test]
    fn what_another_platform_says() {
        let g = Guid::told(" 564D1234-5678-9abc-def0-112233445566 ").unwrap();
        assert_eq!((g.swapped().to_string().as_str(), g.swapped().swapped()), ("34124d56-7856-bc9a-def0-112233445566", g));
        for nobody in ["", "no", "00000000-0000-0000-0000-000000000000", "FFFFFFFF-FFFF-FFFF-FFFF-FFFFFFFFFFFF"] {
            assert_eq!(Guid::told(nobody), None, "{nobody}");
        }
    }

    #[test]
    fn the_systems_without_a_driver_are_in_the_list_of_systems() {
        assert!(DEAF.iter().all(|os| crate::systems::find(os).is_some()));
        let s = |more: &str| serde_json::from_str::<Settings>(&format!(r#"{{"name":"a","cores":1,"memory_mib":64{more}}}"#)).unwrap();
        assert!(is_heard(&s("")) && is_heard(&s(r#","os":"windows-server-2012-r2""#)) && is_heard(&s(r#","os":"one of a later version""#)));
        assert!(!is_heard(&s(r#","os":"windows-7""#)) && !is_heard(&s(r#","arch":"aarch64""#)));
    }
}
