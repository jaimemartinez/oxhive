//! What is recommended for each system that a machine may carry: the only place where it is written. The page, the API and the
//! trials (`packaging/trial`) read it from here. Where each value comes from is told in docs/SYSTEMS.md.

use crate::model::{Arch, Bus, CardModel, Firmware, Pointer, Settings, System, VideoCard};
use serde::{Deserialize, Deserializer, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::sync::LazyLock;

/// In the file, what is not said is what most systems use.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Recommended {
    pub id: String,
    pub group: String,
    pub name: String,
    /// Other words that somebody may look for it with.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    words: String,
    /// How its disc is called, or what its guest agent says that it is: a regular expression, in lower case. The page uses it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    disc: String,
    #[serde(default = "two")]
    pub cores: u32,
    #[serde(default = "two_gib")]
    pub memory_mib: u64,
    #[serde(default = "usual_disk")]
    pub disk_gib: u64,
    /// With less than this it does not install, or its authors do not want it: cores, MiB of memory and GiB of disk.
    pub least: (u32, u64, u64),
    /// 32 if it is not of 64: it starts only with BIOS, because the UEFI of a machine is of 64 bits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bits: Option<u8>,
    /// It cannot use more memory than this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub most_mib: Option<u64>,
    #[serde(default)]
    pub bus: Bus,
    #[serde(default)]
    pub card: CardModel,
    #[serde(default = "virtio")]
    pub video: VideoCard,
    /// With BIOS, if another one is better then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video_bios: Option<VideoCard>,
    #[serde(default)]
    pub pointer: Pointer,
    #[serde(default = "yes")]
    pub tools: bool,
    #[serde(default)]
    pub sound: bool,
    #[serde(default = "uefi")]
    pub firmware: Firmware,
    #[serde(default)]
    pub secure_boot: bool,
    #[serde(default)]
    pub tpm: bool,
    #[serde(default)]
    pub system: System,
    #[serde(default)]
    pub clock: Clock,
    /// It is better with VirtIO in everything, but only once its drivers are inside.
    #[serde(default)]
    pub later: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    note: String,
    pub tried: Tried,
    sources: Vec<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Clock {
    #[default]
    Utc,
    /// Those of Microsoft keep the hour of the place where they are.
    Local,
}

/// By us, in the trials of this repository.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Tried {
    Yes,
    /// Not all of it, or not with all these values.
    Part,
    No,
}

fn two() -> u32 {
    2
}

fn two_gib() -> u64 {
    2048
}

fn usual_disk() -> u64 {
    32
}

fn virtio() -> VideoCard {
    VideoCard::Virtio
}

fn uefi() -> Firmware {
    Firmware::Uefi
}

fn yes() -> bool {
    true
}

static ALL: LazyLock<Vec<Recommended>> = LazyLock::new(|| serde_json::from_str(include_str!("systems.json")).expect("systems.json is checked by a test"));

pub fn all() -> &'static [Recommended] {
    &ALL
}

pub fn find(id: &str) -> Option<&'static Recommended> {
    ALL.iter().find(|r| r.id == id)
}

/// The one of the list that another platform calls so: `guestId` and `osType` of VMware, `OSType` of VirtualBox and `ostype` of Proxmox VE. Nothing if
/// there it means several, as `win10` of Proxmox VE, which is Windows Server 2019 too.
pub fn called(there: &str) -> Option<&'static Recommended> {
    let all = there.to_ascii_lowercase();
    let (large, name) = (all.contains("64"), all.replace("_64", "").replace("64guest", "").replace("64", "").replace("guest", ""));
    // The name of a release is after the name of the system: debian12, rhel9.
    let word = name.trim_end_matches(|c: char| c.is_ascii_digit() || "._-".contains(c));
    let id = match name.as_str() {
        "windows11" => "windows-11",
        "windows9" | "windows10" => "windows-10",
        "windows8" | "windows81" => "windows-8.1",
        "windows7" => "windows-7",
        "winvista" | "windowsvista" | "wvista" => "windows-vista",
        "winxppro" | "winxphome" | "windowsxp" | "wxp" => "windows-xp",
        "win2000pro" | "win2000serv" | "win2000advserv" | "windows2000" | "w2k" => "windows-2000",
        "win95" | "win98" | "winme" | "winnt" | "windows95" | "windows98" | "windowsme" | "windowsnt4" => "windows-98",
        "winnetenterprise" | "winnetdatacenter" | "winnetstandard" | "winnetweb" | "winnetbusiness" | "windows2003" | "w2k3" => "windows-server-2003",
        "windows7server" => "windows-server-2008-r2",
        "windows8server" | "windows2012" => "windows-server-2012-r2",
        "windows9server" | "windows2016" => "windows-server-2016",
        "windows2019srv" | "windows2019" => "windows-server-2019",
        "windows2019srvnext" | "windows2022" => "windows-server-2022",
        "windows2022srvnext" | "windows2025" => "windows-server-2025",
        "l24" => "linux-old",
        _ => match word {
            "debian" => "debian",
            "ubuntu" => "ubuntu-server",
            "fedora" => "fedora-server",
            "rhel" | "redhat" => "rhel",
            "almalinux" => "almalinux",
            "rockylinux" => "rocky",
            "centos" => "centos-stream",
            "oraclelinux" | "oracle" => "oracle-linux",
            "opensuse" => "opensuse",
            "sles" | "suse" => "sles",
            "freebsd" => "freebsd",
            "openbsd" => "openbsd",
            "netbsd" => "netbsd",
            "solaris" | "opensolaris" => "illumos",
            "dos" => "dos",
            _ => return None,
        },
    };
    // Proxmox VE does not say how many bits.
    let short = ["wxp", "wvista", "w2k", "w2k3", "l24", "solaris"].contains(&name.as_str());
    let one = find(id)?;
    if large || short {
        return Some(one);
    }
    // A Linux without its own row for 32 bits is still one of them.
    find(&format!("{}-32", id.trim_end_matches("-server"))).or_else(|| find(if one.group == "Linux" { "linux-32" } else { id }))
}

/// A machine that would never start is not made.
pub fn check_new(s: &Settings) -> crate::error::Result<()> {
    match s.os.as_deref().and_then(find) {
        Some(r) if r.bits == Some(32) && s.firmware == Firmware::Uefi && s.arch() == Arch::X86_64 => Err(crate::error::Error::bad(format!("{} is of 32 bits and starts only with BIOS: the UEFI of a machine is of 64 bits", r.name))),
        _ => Ok(()),
    }
}

impl Recommended {
    /// Windows always does; the rest, by the table.
    pub fn local_clock(&self) -> bool {
        self.system == System::Windows || self.clock == Clock::Local
    }

    /// Puts in what somebody asks for a new machine all that they did not say.
    fn fill(&self, body: &mut Value) {
        let Some(s) = body.get_mut("settings").and_then(Value::as_object_mut) else { return };
        let arm = s.get("arch").and_then(|a| serde_json::from_value::<Arch>(a.clone()).ok()).is_some_and(Arch::is_arm);
        let bios = s.get("firmware").map_or(self.firmware == Firmware::Bios, |f| *f == json!(Firmware::Bios)) && !arm;
        let video = if arm { VideoCard::Virtio } else { self.video_bios.filter(|_| bios).unwrap_or(self.video) };
        let model = if arm { CardModel::Virtio } else { self.card };
        let own = json!({
            "cores": self.cores, "memory_mib": self.memory_mib, "firmware": if bios { Firmware::Bios } else { Firmware::Uefi },
            "secure_boot": self.secure_boot && !bios && !arm, "tpm": self.tpm && !bios && !arm, "system": self.system,
            "screen": { "card": video, "pointer": self.pointer, "tools": self.tools, "sound": self.sound },
        });
        for (k, v) in own.as_object().into_iter().flatten() {
            s.entry(k.as_str()).or_insert_with(|| v.clone());
        }
        // An earlier name of the same.
        let key = if s.contains_key("network") { "network" } else { "networks" };
        let cards = s.entry(key).or_insert_with(|| json!([{ "mode": "user" }]));
        let cards = match cards {
            Value::Array(l) => l.iter_mut().collect(),
            one => vec![one],
        };
        for c in cards.into_iter().filter_map(Value::as_object_mut) {
            c.entry("model").or_insert_with(|| json!(model));
        }
        let Some(body) = body.as_object_mut() else { return };
        let disks = body.entry("disks").or_insert_with(|| json!([{ "size_gib": self.disk_gib }]));
        for d in disks.as_array_mut().into_iter().flatten().filter_map(Value::as_object_mut) {
            d.entry("bus").or_insert_with(|| json!(if arm { Bus::Virtio } else { self.bus }));
        }
    }
}

/// A new machine, with what is recommended for the system that it says and nothing more than that if it says none.
pub struct Filled<T>(pub T);

impl<'de, T: DeserializeOwned> Deserialize<'de> for Filled<T> {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        let mut body = Value::deserialize(from)?;
        if let Some(r) = body.pointer("/settings/os").and_then(Value::as_str).and_then(find) {
            r.fill(&mut body);
        }
        serde_json::from_value(body).map(Self).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{NewDisk, Vm};
    use std::collections::HashSet;

    #[derive(Deserialize)]
    struct New {
        settings: Settings,
        #[serde(default)]
        disks: Vec<NewDisk>,
    }

    fn of(body: Value) -> New {
        serde_json::from_value::<Filled<New>>(body).unwrap().0
    }

    #[test]
    fn each_system_gives_a_machine_that_a_node_accepts() {
        let mut seen = HashSet::new();
        for r in all() {
            assert!(seen.insert(&r.id), "{} is twice", r.id);
            let two = [json!({}), json!({ "firmware": "bios" }), json!({ "arch": "aarch64" })];
            for (i, more) in two.into_iter().enumerate() {
                let mut settings = json!({ "name": "a", "os": r.id });
                settings.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
                let mut new = of(json!({ "settings": settings }));
                let s = &mut new.settings;
                s.validate().unwrap_or_else(|e| panic!("{} {i}: {}", r.id, e.message));
                s.check_secure_memory(None).unwrap_or_else(|e| panic!("{}: {}", r.id, e.message));
                s.number_cards(&[]);
                assert_eq!(new.disks.len(), 1);
                let disks: Vec<_> = new.disks.iter().map(|d| d.at(None)).collect();
                disks.iter().try_for_each(|d| s.arch().check_bus(d.bus).and_then(|_| d.validate())).unwrap_or_else(|e| panic!("{}: {}", r.id, e.message));
                if i == 0 {
                    assert_eq!((s.cores, s.memory_mib, disks[0].size_gib, disks[0].bus, s.networks[0].kind(), s.system), (r.cores, r.memory_mib, r.disk_gib, r.bus, r.card, r.system), "{}", r.id);
                }
                let mut vm: Vm = serde_json::from_value(json!({ "id": 100, "disks": [], "settings": s })).unwrap();
                vm.disks = disks;
                vm.seat_new();
                // A SATA disk has no place of its own, and in a machine for ARM nothing does.
                let placed = vm.settings.arch() == Arch::X86_64;
                assert_eq!((vm.settings.networks[0].seat.is_some(), vm.disks[0].seat.is_some()), (placed, placed && vm.disks[0].bus == Bus::Virtio), "{}", r.id);
            }
            assert!(r.cores >= r.least.0 && r.memory_mib >= r.least.1 && r.disk_gib >= r.least.2, "{} is given less than it needs", r.id);
            assert!(r.bits.is_none_or(|b| b == 32 && r.firmware == Firmware::Bios) && r.most_mib.is_none_or(|m| r.memory_mib <= m), "{}", r.id);
            assert!(!r.later || r.system == System::Windows, "{}", r.id);
            assert!(r.tried == Tried::No || r.sources.iter().any(|s| s.ends_with(".md")), "{} does not say where it was tried", r.id);
        }
    }

    /// The document has the same table, for whoever reads it there.
    #[test]
    fn the_document_says_the_same() {
        let page = include_str!("../../../docs/SYSTEMS.md").replace("\r\n", "\n");
        let size = |m: u64| if m < 1024 { format!("{m} MiB") } else { format!("{} GiB", m as f64 / 1024.0) };
        let video = |v| match v {
            VideoCard::Virtio => "VirtIO",
            VideoCard::Standard => "Standard",
            VideoCard::Cirrus => "Cirrus",
        };
        for r in all() {
            let mut screen = video(r.video).to_string();
            r.video_bios.iter().for_each(|v| screen += &format!(" ({} with BIOS)", video(*v)));
            let row = [
                r.name.clone(),
                r.cores.to_string(),
                size(r.memory_mib) + &r.most_mib.map_or(String::new(), |m| format!(", at most {}", size(m))),
                format!("{} GiB, {}", r.disk_gib, if r.bus == Bus::Virtio { "VirtIO" } else { "SATA" }),
                format!("{}, {}, {} GiB", r.least.0, size(r.least.1), r.least.2),
                match r.card {
                    CardModel::Virtio => "VirtIO",
                    CardModel::E1000e => "e1000e",
                    CardModel::E1000 => "e1000",
                    CardModel::Rtl8139 => "RTL8139",
                    CardModel::Vmxnet3 => "vmxnet3",
                }
                .into(),
                screen,
                [Some(if r.firmware == Firmware::Bios { "BIOS" } else { "UEFI" }), r.secure_boot.then_some("Secure Boot"), r.tpm.then_some("TPM")].into_iter().flatten().collect::<Vec<_>>().join(", "),
                match r.tried {
                    Tried::Yes => "Yes",
                    Tried::Part => "In part",
                    Tried::No => "Not tried",
                }
                .into(),
            ];
            let row = format!("| {} |", row.join(" | "));
            assert!(page.contains(&row), "docs/SYSTEMS.md does not have this row:\n{row}");
        }
    }

    #[test]
    fn one_that_comes_keeps_its_system() {
        for (there, here) in [
            ("windows9_64Guest", "windows-10"),
            ("windows9Guest", "windows-10-32"),
            ("windows7Guest", "windows-7-32"),
            ("winXPProGuest", "windows-xp"),
            ("windows9Server64Guest", "windows-server-2016"),
            ("windows2019srvNext_64Guest", "windows-server-2022"),
            ("debian12_64Guest", "debian"),
            ("debian10Guest", "debian-32"),
            ("ubuntu64Guest", "ubuntu-server"),
            ("ubuntuGuest", "ubuntu-32"),
            ("rhel9_64Guest", "rhel"),
            ("rhel6Guest", "linux-32"),
            ("freebsd14Guest", "freebsd-32"),
            ("freebsd14_64Guest", "freebsd"),
            ("Windows10_64", "windows-10"),
            ("Debian12", "debian-32"),
            ("dosGuest", "dos"),
            ("wxp", "windows-xp"),
            ("solaris", "illumos"),
        ] {
            assert_eq!(called(there).map(|r| r.id.as_str()), Some(here), "{there}");
        }
        assert!(["", "other", "otherGuest", "other3xLinux64Guest", "l26", "win10", "win11", "w2k8", "64", "_64Guest"].iter().all(|there| called(there).is_none()));
    }

    #[test]
    fn what_somebody_says_is_never_changed() {
        let new = of(json!({ "settings": { "name": "a", "os": "windows-11", "cores": 1, "memory_mib": 2048, "firmware": "bios", "networks": [{ "mode": "user", "model": "virtio" }, { "mode": "user" }] }, "disks": [{ "size_gib": 5, "bus": "virtio" }, { "size_gib": 6 }] }));
        let s = new.settings;
        assert_eq!((s.cores, s.memory_mib, s.firmware, s.secure_boot, s.tpm), (1, 2048, Firmware::Bios, false, false));
        assert_eq!(s.networks.iter().map(|c| c.kind()).collect::<Vec<_>>(), [CardModel::Virtio, CardModel::E1000e]);
        assert_eq!(new.disks.iter().map(|d| (d.size_gib, d.bus)).collect::<Vec<_>>(), [(5, Bus::Virtio), (6, Bus::Sata)]);
        // Without a system it is as it always was.
        let new = of(json!({ "settings": { "name": "a", "cores": 1, "memory_mib": 64 } }));
        assert!(new.disks.is_empty() && new.settings.networks[0].model.is_none() && new.settings.firmware == Firmware::Bios);
        assert!(serde_json::from_value::<Filled<New>>(json!({ "settings": { "name": "a" } })).is_err());
    }
}
