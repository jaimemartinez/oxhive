//! Virtual machine configuration and its validation.

use crate::error::{Error, Result};
use crate::seed::Guest;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

pub const MIN_ID: u32 = 100;
pub const MAX_ID: u32 = 999_999;
pub const MAX_DISKS: usize = 5;
const MAX_DISK_GIB: u64 = 16 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Bus {
    #[default]
    Virtio,
    Sata,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Boot {
    /// Disk first; if it is empty, the firmware moves on to the CD.
    #[default]
    Disk,
    Cdrom,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Firmware {
    #[default]
    Bios,
    Uefi,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Disk {
    pub size_gib: u64,
    #[serde(default)]
    pub bus: Bus,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Forward {
    pub host: u16,
    pub guest: u16,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "lowercase", deny_unknown_fields)]
pub enum Network {
    None,
    /// User-space NAT; ports are published only on 127.0.0.1.
    User {
        #[serde(default)]
        forwards: Vec<Forward>,
    },
    /// Existing host bridge (Linux only).
    Bridge { bridge: String },
}

impl Default for Network {
    fn default() -> Self {
        Network::User { forwards: vec![] }
    }
}

/// The part that can be edited while the VM is stopped.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub name: String,
    pub cores: u32,
    pub memory_mib: u64,
    #[serde(default)]
    pub iso: Option<String>,
    #[serde(default)]
    pub firmware: Firmware,
    #[serde(default)]
    pub boot: Boot,
    #[serde(default)]
    pub network: Network,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Vm {
    pub id: u32,
    pub settings: Settings,
    pub disks: Vec<Disk>,
    /// Id its network address comes from, when it is not its own: a restored machine keeps the
    /// address it had, because many systems tie their network settings to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address_of: Option<u32>,
    /// Kept still so that others can be made from it.
    #[serde(default)]
    pub template: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guest: Option<Guest>,
}

impl Vm {
    /// In QEMU's locally administered range.
    pub fn mac(&self) -> String {
        let [_, a, b, c] = self.address_of.unwrap_or(self.id).to_be_bytes();
        format!("52:54:00:{a:02x}:{b:02x}:{c:02x}")
    }
}

/// Letters, digits, dot, hyphen and underscore, starting with an alphanumeric.
/// None of these can escape a folder or alter the QEMU options.
pub fn is_safe_name(s: &str, max: usize) -> bool {
    s.len() <= max
        && s.starts_with(|c: char| c.is_ascii_alphanumeric())
        && s.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

pub fn check_iso_name(name: &str) -> Result<()> {
    if is_safe_name(name, 128) && name.to_ascii_lowercase().ends_with(".iso") {
        return Ok(());
    }
    Err(Error::bad("Invalid ISO name: use letters, digits, '.', '-' or '_' and end in .iso"))
}

impl Disk {
    pub fn validate(&self) -> Result<()> {
        if !(1..=MAX_DISK_GIB).contains(&self.size_gib) {
            return Err(Error::bad(format!("The disk must be between 1 and {MAX_DISK_GIB} GiB")));
        }
        Ok(())
    }
}

impl Settings {
    pub fn validate(&self) -> Result<()> {
        if !is_safe_name(&self.name, 63) {
            return Err(Error::bad(
                "Invalid name: up to 63 letters, digits, '.', '-' or '_', starting with a letter or digit",
            ));
        }
        if !(1..=128).contains(&self.cores) {
            return Err(Error::bad("Cores must be between 1 and 128"));
        }
        if !(64..=1024 * 1024).contains(&self.memory_mib) {
            return Err(Error::bad("Memory must be between 64 MiB and 1 TiB"));
        }
        if let Some(iso) = &self.iso {
            check_iso_name(iso)?;
        }
        match &self.network {
            Network::None => {}
            Network::User { forwards } => {
                let mut seen = HashSet::new();
                for f in forwards {
                    if f.host == 0 || f.guest == 0 {
                        return Err(Error::bad("Ports must be between 1 and 65535"));
                    }
                    if !seen.insert(f.host) {
                        return Err(Error::bad(format!("Duplicate host port: {}", f.host)));
                    }
                }
            }
            Network::Bridge { bridge } => {
                if !cfg!(target_os = "linux") {
                    return Err(Error::bad("Bridge mode is only available on Linux"));
                }
                if !is_safe_name(bridge, 15) {
                    return Err(Error::bad("Invalid bridge name"));
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> Settings {
        serde_json::from_str(r#"{"name":"web-1","cores":2,"memory_mib":1024}"#).unwrap()
    }

    #[test]
    fn defaults_are_valid() {
        let s = settings();
        s.validate().unwrap();
        assert_eq!(s.network, Network::default());
    }

    #[test]
    fn rejects_names_that_could_inject_options_or_paths() {
        for name in ["", "a,b", "../x", "a/b", "a\\b", "-x", ".x", "a b", "ñ"] {
            let s = Settings { name: name.into(), ..settings() };
            assert!(s.validate().is_err(), "{name:?}");
        }
        for iso in ["../a.iso", "a,file=x.iso", "a.img", ".iso", "c:x.iso"] {
            assert!(check_iso_name(iso).is_err(), "{iso:?}");
        }
        check_iso_name("debian-13.2_amd64.ISO").unwrap();
    }

    #[test]
    fn rejects_out_of_range_and_duplicate_ports() {
        assert!(Settings { cores: 0, ..settings() }.validate().is_err());
        assert!(Settings { memory_mib: 1, ..settings() }.validate().is_err());
        assert!(Disk { size_gib: 0, bus: Bus::Sata }.validate().is_err());
        let f = Forward { host: 2222, guest: 22 };
        let network = Network::User { forwards: vec![f.clone(), f] };
        assert!(Settings { network, ..settings() }.validate().is_err());
    }
}
