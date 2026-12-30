// Spec: docs/engine-specs/pc-machines.md
//! The versions of the two PCs. A guest is given for ever the one that it was made with, so that it sees the same devices: `pc-q35-9.2`, `pc-i440fx-8.1`; `q35` and `pc` are the last one.
//!
//! What a version changes in the devices is in `versions.tsv`, that QEMU itself says. What it changes in the machine is asked with the functions of [`Version`].
use oxhive_engine_base::Refused;
use std::fmt;

const TABLE: &str = include_str!("versions.tsv");

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Version {
    pub q35: bool,
    /// 4.0.1 is the only one with three.
    pub number: (u8, u8, u8),
}

/// One of the machines that there are.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Listed {
    pub version: Version,
    pub most_cpus: u32,
    pub deprecated: bool,
}

impl Listed {
    /// The short name, that only the last one of each board has.
    pub fn alias(&self) -> Option<&'static str> {
        match self.version {
            Version::LAST_Q35 => Some("q35"),
            Version::LAST_PC => Some("pc"),
            _ => None,
        }
    }
}

fn number(text: &str) -> Option<(u8, u8, u8)> {
    let mut parts = text.split('.').map(|p| p.parse().ok());
    let n = (parts.next()??, parts.next()??, parts.next().unwrap_or(Some(0))?);
    parts.next().is_none().then_some(n)
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let (a, b, c) = self.number;
        write!(f, "pc-{}-{a}.{b}", if self.q35 { "q35" } else { "i440fx" })?;
        if c != 0 { write!(f, ".{c}") } else { Ok(()) }
    }
}

impl Version {
    pub const LAST_Q35: Version = Version { q35: true, number: (10, 0, 0) };
    pub const LAST_PC: Version = Version { q35: false, number: (10, 0, 0) };

    /// All of them, the newest first.
    pub fn all() -> impl Iterator<Item = Listed> {
        TABLE.lines().filter_map(|l| {
            let mut cells = l.strip_prefix("=\t")?.split('\t');
            let (q35, n) = cells.next().and_then(split)?;
            Some(Listed { version: Version { q35, number: number(n)? }, most_cpus: cells.next()?.parse().ok()?, deprecated: cells.next()? == "deprecated" })
        })
    }
    pub fn named(name: &str) -> Result<Version, Refused> {
        match name {
            "q35" => return Ok(Version::LAST_Q35),
            "pc" => return Ok(Version::LAST_PC),
            _ => {}
        }
        let version = split(name).and_then(|(q35, n)| Some(Version { q35, number: number(n)? }));
        version.filter(|v| v.to_string() == name && Version::all().any(|l| l.version == *v)).ok_or_else(|| Refused::new(format!("there is no machine {name}")))
    }

    /// What it changes in a device that is all of `types`: its own name, and those of what it is made from. The value of one that comes farther on counts over one of before.
    pub fn changes<'a>(self, types: &'a [&str]) -> impl Iterator<Item = (&'static str, &'static str)> + 'a {
        TABLE.lines().filter_map(move |l| {
            let mut cells = l.split('\t');
            let family = match cells.next()? {
                "*" => true,
                "q35" => self.q35,
                "pc" => !self.q35,
                _ => false,
            };
            let from = number(cells.next().filter(|_| family)?)?;
            let kind = cells.next()?;
            let change = (cells.next()?, cells.next()?);
            (from >= self.number && types.contains(&kind)).then_some(change)
        })
    }

    fn until(self, a: u8, b: u8) -> bool {
        self.number <= (a, b, u8::MAX)
    }
    /// The `_UID` of the root of PCI in the tables.
    pub fn root_uid(self) -> u8 {
        self.until(5, 1).into()
    }
    /// With more than 1 TiB, an AMD guest has the memory over the hole that is before it.
    pub fn amd_hole(self) -> bool {
        !self.until(7, 0)
    }
    /// The entry of SMBIOS that it has if nobody asks for one: `None` is the one that is needed, and the others are of 32 or 64 bits.
    pub fn smbios(self) -> Option<u8> {
        if self.until(8, 0) {
            Some(32)
        } else if self.until(8, 2) {
            Some(64)
        } else {
            None
        }
    }
    /// The biggest piece in which SMBIOS tells the memory.
    pub fn smbios_piece(self) -> Option<u64> {
        self.until(9, 0).then_some(16 << 30)
    }
    /// Processors that are not told how they go are in as many sockets, and not in as many cores.
    pub fn sockets_first(self) -> bool {
        self.until(6, 1)
    }
    /// What is seen of the firmware under 1 MiB is the firmware itself and not a copy.
    pub fn firmware_alias(self) -> bool {
        !self.until(9, 0)
    }
    /// The clock of KVM is there whatever the processor says.
    pub fn clock_always(self) -> bool {
        !self.until(5, 1)
    }
    /// The controllers of interrupts are in part of the engine if nobody says otherwise.
    pub fn split(self) -> bool {
        self.q35 && self.number == (4, 0, 0)
    }
    /// A kernel can be started by its entry for PVH.
    pub fn pvh(self) -> bool {
        !self.until(3, 1)
    }
    /// The first version of each model of processor, and not the last one that is right for all.
    pub fn first_models(self) -> bool {
        self.until(4, 0)
    }
    pub fn network_card(self) -> &'static str {
        if self.q35 && !self.until(2, 11) { "e1000e" } else { "e1000" }
    }
    /// The registers of plugging processors are those of before.
    pub fn old_cpu_plugging(self) -> bool {
        self.until(2, 6)
    }
    pub fn fw_cfg_dma(self) -> bool {
        !self.until(2, 6)
    }
    /// The files of `fw_cfg` go in the order of before.
    pub fn old_fw_cfg_order(self) -> bool {
        self.until(2, 5)
    }
}

fn split(name: &str) -> Option<(bool, &str)> {
    name.strip_prefix("pc-q35-").map(|n| (true, n)).or_else(|| name.strip_prefix("pc-i440fx-").map(|n| (false, n)))
}

/// What a device of PCI is made from, by the names that the table uses.
pub(crate) fn types(name: &str) -> Vec<String> {
    let mut all = vec![name.to_string(), "pci-device".into()];
    if name.starts_with("virtio-") {
        all.push("virtio-pci".into());
    }
    if let Some(part) = name.strip_suffix("-pci") {
        all.push(format!("{part}-device"));
    }
    if matches!(name, "pcie-root-port" | "ioh3420" | "pci-bridge" | "pcie-pci-bridge" | "i82801b11-bridge") {
        all.push("base-pci-bridge".into());
    }
    if matches!(name, "pcie-root-port" | "ioh3420") {
        all.push("pcie-root-port-base".into());
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn their_names() {
        assert_eq!(Version::named("q35").unwrap().to_string(), "pc-q35-10.0");
        for l in Version::all() {
            assert_eq!(Version::named(&l.version.to_string()).unwrap(), l.version);
        }
        let of = |q35| Version::all().filter(|l| l.version.q35 == q35).count();
        assert_eq!((of(true), of(false)), (31, 30));
        assert_eq!(Version::all().map(|l| l.version).filter(|v| v.number.2 != 0).map(|v| v.to_string()).collect::<Vec<_>>(), ["pc-q35-4.0.1"]);
        let short: Vec<_> = Version::all().filter_map(|l| Some((l.version.to_string(), l.alias()?))).collect();
        assert_eq!(short.len(), 2);
        assert!(short.contains(&("pc-q35-10.0".into(), "q35")) && short.contains(&("pc-i440fx-10.0".into(), "pc")));
        for bad in ["", "pc-q35-", "pc-q35-10", "pc-q35-10.1", "pc-q35-09.2", "pc-q35-4.0.0", "pc-i440fx-4.0.1", "q36", "pc-q35-9.2.0.0", "pc-q35-999.0"] {
            assert!(Version::named(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn what_each_one_changes() {
        let of = |name: &str, kind: &str, what: &str| Version::named(name).unwrap().changes(&[kind]).filter(|(n, _)| *n == what).last().map(|c| c.1);
        assert_eq!((of("pc-q35-9.2", "pci-device", "x-pcie-ext-tag"), of("pc-q35-9.1", "pci-device", "x-pcie-ext-tag"), of("pc-i440fx-2.4", "pci-device", "x-pcie-ext-tag")), (None, Some("false"), Some("false")));
        // One of 2.9 lost its controller, and those before had it.
        assert_eq!((of("pc-q35-2.10", "pci-bridge", "shpc"), of("pc-q35-2.9", "pci-bridge", "shpc"), of("pc-q35-2.8", "pci-bridge", "shpc")), (None, Some("off"), Some("on")));
        assert_eq!((of("q35", "virtio-iommu-pci", "aw-bits"), of("pc", "virtio-iommu-pci", "aw-bits")), (Some("39"), None));
        let plugs = |name: &str, said: &[&str]| {
            let version = Version::named(name).unwrap();
            let globals = said.iter().map(|v| ("ICH9-LPC".into(), "acpi-pci-hotplug-with-bridge-support".into(), v.to_string())).collect();
            crate::Wanted { version: Some(version), globals, ..Default::default() }.plugs_by_acpi(version.q35).unwrap()
        };
        assert_eq!((plugs("q35", &[]), plugs("pc-q35-6.1", &[]), plugs("pc-q35-6.0", &[]), plugs("pc-i440fx-2.4", &[])), (true, true, false, true));
        assert_eq!((plugs("q35", &["off"]), plugs("pc-q35-6.0", &["on"])), (false, true));
        assert!(types("pcie-root-port").contains(&"base-pci-bridge".to_string()));
    }
}
