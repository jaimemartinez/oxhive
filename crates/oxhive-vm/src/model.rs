//! Virtual machine configuration and its validation.

use crate::error::{Error, Result};
use crate::resources::Resources;
use crate::seed::Guest;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error as _};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
use std::net::Ipv4Addr;

pub const MIN_ID: u32 = 100;
pub const MAX_ID: u32 = 999_999;
pub const MAX_DISKS: usize = 5;
pub const MAX_CARDS: usize = 8;
/// Twice the cards, so that a new card never has to reuse the address of one just removed.
const SLOTS: u8 = 16;
const MAX_DELAY_SECS: u32 = 3600;
pub const MAX_DISK_GIB: u64 = 16 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Bus {
    #[default]
    Virtio,
    Sata,
    /// Only for a machine that comes from another platform with it: its system has the driver from the first moment.
    /// It is a controller more that a guest can attack, so a new machine does not get it.
    Pvscsi,
}

impl Bus {
    pub fn name(self) -> &'static str {
        match self {
            Bus::Virtio => "VirtIO",
            Bus::Sata => "SATA",
            Bus::Pvscsi => "VMware PVSCSI",
        }
    }

    /// With a controller for each disk, always on the root bus.
    pub fn is_scsi(self) -> bool {
        self == Bus::Pvscsi
    }

    /// For a disk that is made here.
    pub fn check_new(self) -> Result<()> {
        if self.is_scsi() {
            return Err(Error::bad(format!("{} is only for the disks that a machine brings with it from another platform: use VirtIO or SATA", self.name())));
        }
        Ok(())
    }

    /// The controller here for a disk that had `was` in another platform, by the words of vSphere, of OVF or of Proxmox VE. SATA for
    /// the rest: `docs/BRING.md` says why for each one.
    pub fn brought(was: &str) -> Self {
        let was = was.to_ascii_lowercase();
        match () {
            // `VirtualSCSI` is what VMware calls it in an OVF.
            _ if was.contains("pvscsi") || was.contains("paravirtual") || was == "virtualscsi" => Bus::Pvscsi,
            _ => Bus::Sata,
        }
    }
}

/// What the firmware of these machines can start from: UEFI has no driver for the others in Debian 13, so there the first disk is SATA.
pub fn startable(buses: &mut [Bus], uefi: bool) {
    if let Some(first) = buses.first_mut().filter(|b| uefi && b.is_scsi()) {
        *first = Bus::Sata;
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Boot {
    /// Disk first; if it is empty, the firmware moves on to the CD.
    #[default]
    Disk,
    Cdrom,
    /// The drives of the node that it was given, then the disks and the CD. It is only accepted if it has one.
    Device,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Firmware {
    #[default]
    Bios,
    Uefi,
}

/// The processor that a machine has, which may not be the one of its node.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Arch {
    #[default]
    X86_64,
    Aarch64,
    /// Of 32 bits.
    Arm,
}

impl Arch {
    /// As people call it.
    pub fn name(self) -> &'static str {
        match self {
            Arch::X86_64 => "Intel and AMD (x86_64)",
            Arch::Aarch64 => "ARM (aarch64)",
            Arch::Arm => "ARM of 32 bits (arm)",
        }
    }

    /// Of any size: its machines are not a PC.
    pub fn is_arm(self) -> bool {
        self != Arch::X86_64
    }

    /// Its machines have no SATA controller.
    pub fn check_bus(self, bus: Bus) -> Result<()> {
        if self.is_arm() && bus != Bus::Virtio {
            return Err(Error::bad(format!("Machines for ARM have no {}: use VirtIO disks", bus.name())));
        }
        Ok(())
    }
}

/// Where a device is plugged. Recorded, because its guest names things after it, and another node
/// has to build the same machine.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Seat {
    /// On the root bus, where nothing can be plugged or unplugged while the machine runs.
    Fixed(u8),
    /// Alone in one of its ports.
    Port(u8),
}

impl Seat {
    pub fn is_port(seat: Option<Self>) -> bool {
        matches!(seat, Some(Self::Port(_)))
    }
}

/// More than disks and cards a machine can have, so that one can be replaced by another.
pub const PORTS: u8 = 16;
/// What a machine has until it needs more. Linux says about ten lines of each port on its console when it starts, also of
/// the empty ones, and each letter there has to go through QEMU: in a virtual server it is seconds.
pub const FEW_PORTS: u8 = 4;
/// Those that have to be free when it starts: with less it gets all of them.
const SPARE_PORTS: u8 = 2;
/// Disks that a machine can have, counting those that are detached.
const DISK_NUMBERS: u8 = 16;
/// The CD drive has the last one of the controller.
const SATA_NUMBERS: u8 = 5;
/// First place that QEMU gives by itself.
const FIRST_FIXED: u8 = 3;
/// The last one before those of its ports.
const LAST_FIXED: u8 = 8;
/// Where each card has its place on the root bus, if it is not the first one: this and its slot.
const CARD_PLACES: u8 = 0xf;
const LAST_CARD: u8 = CARD_PLACES + 15;

/// What its QEMU was started with, beyond what the settings say. Without it, by an older version.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Shape {
    pub ports: u8,
    /// A CD drive even without a disc.
    pub drive: bool,
    /// The most processors it can have while it runs; 0 if they cannot change.
    pub cores: u32,
    /// Queues of each VirtIO disk: the processors it started with. QEMU would give more on a node
    /// that starts it after it was given others, and it would not be the same disk. 0 if they
    /// cannot change.
    pub queues: u32,
    /// What it started with, which its guest never gives back.
    pub memory_mib: u64,
    /// How much more it can be given while it runs; 0 if it cannot.
    pub more_mib: u64,
    /// Its guest can give memory back. Here, and not only in the settings, because whoever goes on from its
    /// memory has to build the same machine, whatever was chosen since then.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub gives: bool,
    /// The room for more memory is also for a Linux from before 5.16, as that of Ubuntu 22.04. Its guest agreed on it when it
    /// started, so one from before goes on without it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub reads: bool,
    /// What it was made with is on the root bus, and its disks there also say their number inside. Those of a machine from
    /// before do not, and it goes on without it: its system would see other disks.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub rooted: bool,
}

impl Shape {
    pub fn new(ports: u8) -> Self {
        Self { ports, drive: true, ..Self::default() }
    }

    /// With room to grow: four times what it has, or a little more if that is not much, and never
    /// more than the node has.
    pub fn with_room(s: &Settings, ports: u8, cores: u32, memory_mib: u64) -> Self {
        let most = memory_mib.min((s.memory_mib * 4).max(s.memory_mib + (8 << 10)));
        // In the pieces that Linux handles: 128 MiB.
        // No system of 32 bits has a driver for the device that gives it, and Windows shows it as one that fails.
        let more_mib = if s.of_32_bits() { 0 } else { most.saturating_sub(s.memory_mib) / 128 * 128 };
        Self { cores: cores.min((s.cores * 4).max(8)).max(s.cores), queues: s.cores, memory_mib: s.memory_mib, more_mib, gives: s.gives_back(), reads: true, ..Self::new(ports) }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Disk {
    pub size_gib: u64,
    #[serde(default)]
    pub bus: Bus,
    /// Its number, if it is not its position: the others keep theirs when one is detached.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<u8>,
    /// Written in `Seats`.
    #[serde(skip)]
    pub seat: Option<Seat>,
    /// None while it is in the folder of its machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<Place>,
    /// The disk says so too, but whoever can write in its location could put another one there.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub encrypted: bool,
}

/// Where a disk is, in a storage location.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Place {
    pub location: String,
    /// Inside the folder of the location for disks, with `/`.
    pub file: String,
    /// Machine whose disk this one was made from. The disk says so too, but its location may be
    /// absent, and then nobody could tell whether that machine may change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<u32>,
    /// Largest size in GiB that the disk had, if it is smaller now: its snapshots may need it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub widest: Option<u64>,
}

/// What is asked for. Files are always chosen here, never by whoever asks.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewDisk {
    pub size_gib: u64,
    #[serde(default)]
    pub bus: Bus,
    /// None for the data folder.
    #[serde(default)]
    pub location: Option<String>,
    /// If nobody says it, like the other disks of its machine.
    #[serde(default)]
    pub encrypted: Option<bool>,
}

impl NewDisk {
    pub fn at(&self, place: Option<Place>) -> Disk {
        Disk { size_gib: self.size_gib, bus: self.bus, place, encrypted: self.encrypted.unwrap_or(false), ..Default::default() }
    }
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
    /// User-space NAT; ports are published only on 127.0.0.1.
    User {
        #[serde(default)]
        forwards: Vec<Forward>,
    },
    /// Existing host bridge (Linux only).
    Bridge {
        bridge: String,
        /// Only while starting.
        #[serde(skip)]
        tap: Option<Tap>,
    },
    /// Network of `oxhive-net`, which filters what the card may send and receive.
    Named {
        network: String,
        /// The only ones it may use. Without any, those of the network that nobody has fixed.
        #[serde(default)]
        addresses: Vec<Ipv4Addr>,
        /// Turns off the protection against false addresses: for routers and nested machines.
        #[serde(default)]
        any_address: bool,
        /// Turns off the protection against unexpected DHCP servers.
        #[serde(default)]
        dhcp_server: bool,
        /// Only while starting.
        #[serde(skip)]
        tap: Option<Tap>,
    },
}

/// Interface of the host that a card uses, already connected.
#[derive(Clone, Debug, PartialEq)]
pub struct Tap {
    pub name: String,
    pub mtu: u32,
    /// What its network has for it, if the module says so.
    pub given: Option<crate::networks::Given>,
}

impl Network {
    pub fn describe(&self) -> String {
        match self {
            Self::User { .. } => "NAT".into(),
            Self::Bridge { bridge, .. } => format!("the bridge {bridge}"),
            Self::Named { network, .. } => format!("the network {network}"),
        }
    }
}

impl Default for Network {
    fn default() -> Self {
        Network::User { forwards: vec![] }
    }
}

/// A network card.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Card {
    /// Its address comes from here and not from its position, so that it does not change when
    /// another card is removed. A new card has none until it is saved. If as many cards are saved
    /// as there were, those that come without it keep that of the card in their position.
    #[serde(default)]
    pub slot: Option<u8>,
    /// Address of its own, when it cannot come from the number of the machine. Never taken from
    /// a request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mac: Option<CardMac>,
    /// The hardware address (MAC) that it is asked to have, as `00:50:56:12:34:56`. Empty, the one that Oxhive gives it.
    /// Without it, as it was. It takes an administrator of the whole node, and is only changed with the machine off. What it
    /// has is in `mac`, or comes from the number of the machine: this is never in an answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hardware_address: Option<String>,
    /// Never taken from a request either. Without one, it has the place of its slot.
    /// Written in `Seats`.
    #[serde(skip)]
    pub seat: Option<Seat>,
    /// Without it, VirtIO in a new card, and in one that there was, the one that it is.
    /// A version that does not know it refuses the machine, instead of giving its system another card.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<CardModel>,
    #[serde(flatten)]
    pub network: Network,
}

impl Card {
    /// QEMU does what a real card did: slower than VirtIO, for systems without its driver.
    pub fn is_emulated(&self) -> bool {
        self.kind() != CardModel::Virtio
    }

    pub fn kind(&self) -> CardModel {
        self.model.unwrap_or_default()
    }
}

/// What the system inside sees. The rules, the limits and the counts of its network are the same with all of them. All but
/// VirtIO are only connected and taken out with the machine off, and are not in machines for ARM. Which one for what, and how
/// safe each is, in docs/NETWORKS.md.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CardModel {
    /// The fast one. Its system needs the driver, which Linux and the BSDs have.
    #[default]
    Virtio,
    /// Intel 82574L, of 2008. Windows has its driver since 8.
    E1000e,
    /// Intel PRO/1000 MT, the 82540EM of 2002.
    E1000,
    /// Realtek, of 100 Mbit per second. Windows has its driver since 2000.
    Rtl8139,
    /// The own one of VMware. For a machine that comes from there with its driver.
    Vmxnet3,
}

impl CardModel {
    /// Its name in QEMU.
    pub fn device(self) -> &'static str {
        match self {
            Self::Virtio => "virtio-net-pci",
            Self::E1000e => "e1000e",
            Self::E1000 => "e1000",
            Self::Rtl8139 => "rtl8139",
            Self::Vmxnet3 => "vmxnet3",
        }
    }

    /// Its name for people, the same as in the page.
    pub fn name(self) -> &'static str {
        match self {
            Self::Virtio => "VirtIO",
            Self::E1000e => "Intel e1000e",
            Self::E1000 => "Intel e1000",
            Self::Rtl8139 => "Realtek RTL8139",
            Self::Vmxnet3 => "VMware vmxnet3",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CardMac {
    /// Number that the addresses of the machine come from: a copy, which has another one, does not
    /// inherit it.
    pub of: u32,
    pub address: String,
}

impl CardMac {
    /// Brought from another platform with its machine, which has no number here yet.
    pub const KEPT: u32 = 0;

    /// Given by Oxhive when it cannot come from the number of the machine. All the others were chosen by somebody.
    const GIVEN: &str = "56:6f:";

    pub fn is_chosen(&self) -> bool {
        !self.address.starts_with(Self::GIVEN)
    }

    pub fn random(of: u32) -> Option<Self> {
        let mut b = [0; 4];
        getrandom::fill(&mut b).ok()?;
        Some(Self { of, address: format!("{}{:02x}:{:02x}:{:02x}:{:02x}", Self::GIVEN, b[0], b[1], b[2], b[3]) })
    }
}

fn one_card() -> Vec<Card> {
    vec![Card { slot: Some(0), mac: None, hardware_address: None, seat: None, model: None, network: Network::default() }]
}

/// Accepts a list of cards or, as before there could be several, a single network.
fn cards<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<Vec<Card>, D::Error> {
    let v = Value::deserialize(d)?;
    if v == json!({ "mode": "none" }) {
        return Ok(vec![]);
    }
    if v.is_array() {
        return serde_json::from_value(v).map_err(D::Error::custom);
    }
    let network = serde_json::from_value(v).map_err(D::Error::custom)?;
    Ok(vec![Card { slot: Some(0), mac: None, hardware_address: None, seat: None, model: None, network }])
}

/// Start together with the node.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Autostart {
    /// Lowest first. Those with the same one start together, except after one with a wait; then by id.
    #[serde(default)]
    pub order: u32,
    /// Wait before starting the next one.
    #[serde(default)]
    pub delay_secs: u32,
}

/// What a machine is seen and used with. Without it, what machines had before it could be chosen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Seen {
    pub card: VideoCard,
    pub pointer: Pointer,
    /// A port for the tools that systems have for the clipboard and the size of the screen.
    pub tools: bool,
    /// A sound card, heard in the page by whoever asks.
    pub sound: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VideoCard {
    /// Any system shows something with it.
    #[default]
    Standard,
    /// Takes the size of the window. Linux has its driver; Windows, in the VirtIO disc.
    Virtio,
    /// For systems older than 2000.
    Cirrus,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Pointer {
    /// Knows where it is, over USB.
    #[default]
    Tablet,
    /// Only knows how much it moves. For systems without USB.
    Mouse,
}

impl Seen {
    pub fn is_plain(&self) -> bool {
        *self == Self::default()
    }
}

/// What system it carries, as far as its virtual processor has to know.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum System {
    /// Linux, BSD, or not known.
    #[default]
    Other,
    /// It is told that it runs on a hypervisor, in the words that it understands.
    Windows,
    /// One made for machines, with its shell in the first console: from there it is given our tools.
    Android,
}

impl System {
    pub fn is_other(&self) -> bool {
        *self == Self::Other
    }
}

const MAX_TAGS: usize = 16;
const MAX_NOTE: usize = 2000;

/// The part that can be edited while the VM is stopped (`name`, `autostart`, `tags`, `note` and `resources`, at any time).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub name: String,
    pub cores: u32,
    pub memory_mib: u64,
    /// Fixed when it is created. It is only written if it is not x86_64: thus the machines there were
    /// do not change, and a node too old to know about others refuses them instead of starting them wrong.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arch: Option<Arch>,
    #[serde(default)]
    pub iso: Option<String>,
    #[serde(default)]
    pub firmware: Firmware,
    #[serde(default)]
    pub boot: Boot,
    /// Firmware that only starts signed systems, with the keys of Microsoft.
    #[serde(default)]
    pub secure_boot: bool,
    /// TPM 2.0, with its own identity and state.
    #[serde(default)]
    pub tpm: bool,
    #[serde(default = "one_card", alias = "network", deserialize_with = "cards")]
    pub networks: Vec<Card>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub autostart: Option<Autostart>,
    #[serde(default, skip_serializing_if = "Seen::is_plain")]
    pub screen: Seen,
    /// What it carries: Windows waits and keeps the time with less work if it knows where it is.
    #[serde(default, skip_serializing_if = "System::is_other")]
    pub system: System,
    /// Which system it carries, by its id in `GET /systems`: what is recommended for it comes from there. If it does not come, it stays
    /// as it was. In a new machine, what is not said of the rest is what is recommended for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os: Option<String>,
    /// Words to find it and to group it with others. One that gives access to people only counts once
    /// an administrator of everything accepts it for this machine.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// What whoever looks after it should know.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// What it gets of the node when others want the same. If it does not come, it stays as it was; `{}` is a
    /// normal machine without limits. It takes a permission of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resources: Option<Resources>,
    /// Whether the memory that its guest has free goes back to the node. New machines do, if every paired
    /// node could receive them while they run; those from before have to be asked to, because it is one device more. If it
    /// does not come, it stays as it was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub give_back: Option<bool>,
    /// Whether its system can run virtual machines of its own, as Hyper-V, WSL 2 or the memory integrity of Windows
    /// do. It opens one more part of the kernel of the node to it. New machines do not have it unless it is asked for; those
    /// from before do. If it does not come, it stays as it was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nested: Option<bool>,
    /// What its processor has, each time that it is switched on: `shared`, the best that all the nodes of the cluster
    /// have, so that it can go to any of them while it runs; `node`, all that its node has, and then it only goes to
    /// one with the same processor and the same QEMU; or one of those of `GET /processors`, by its `id`. New machines have the first one, and
    /// those from before the second. If it does not come, it stays as it was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub processor: Option<String>,
    /// Folders of the node that it sees. If they do not come, they stay as they were. They are changed in a
    /// place of their own, with their own permission. An older node refuses the machine instead of starting it without them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folders: Option<Vec<SharedFolder>>,
}

/// By the name that the administrator of the node gave it, which is also what the guest mounts.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedFolder {
    pub name: String,
    /// Without it, the machine can only read it.
    #[serde(default)]
    pub write: bool,
}

/// The functions of a single place.
const MAX_FOLDERS: usize = 8;

pub fn check_folders(list: &[SharedFolder]) -> Result<()> {
    if list.len() > MAX_FOLDERS {
        return Err(Error::bad(format!("At most {MAX_FOLDERS} folders of the node")));
    }
    let mut seen = HashSet::new();
    for f in list {
        if !oxhive_folders::proto::is_name(&f.name) {
            return Err(Error::bad("Invalid name of a folder: up to 32 lower case letters, digits or hyphens"));
        }
        if !seen.insert(&f.name) {
            return Err(Error::bad(format!("The folder {} is repeated", f.name)));
        }
    }
    Ok(())
}

/// A disk that was taken out of its machine. It keeps its file and its number until somebody
/// attaches it again or deletes it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Detached {
    pub disk: Disk,
    /// Unix seconds.
    pub since: u64,
}

/// The place of each device: of the disks by their number, of the cards by their slot. An earlier
/// version refuses a machine with something it does not know inside a disk or a card, and it has to
/// be possible to go back to one. Beside them it ignores it. The numbers are text, because inside a
/// question between nodes nothing else can be a key.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Seats {
    disks: BTreeMap<String, Seat>,
    cards: BTreeMap<String, Seat>,
    /// Those of the ones that are not VirtIO, apart: a card may be VirtIO in a port now, and another thing in another place from its next start.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    emulated: BTreeMap<String, Seat>,
}

impl Seats {
    fn is_empty(&self) -> bool {
        self.disks.is_empty() && self.cards.is_empty() && self.emulated.is_empty()
    }
}

/// What a version already published does not know of the settings that count and of those that wait. It would
/// refuse the machine with it, and with it every other one: beside them it is lost if somebody goes back, and nothing else.
/// Whoever asks another node whether it can take a machine has to ask for this too (`migrate.rs`).
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Later {
    #[serde(skip_serializing_if = "New::is_empty")]
    now: New,
    #[serde(skip_serializing_if = "New::is_empty")]
    next: New,
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct New {
    #[serde(flatten)]
    resources: crate::resources::Later,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    give_back: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    nested: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    os: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    processor: Option<String>,
    /// `Boot::Device`. In its place goes what such a version does: the disk first.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    given_first: bool,
}

impl Later {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

impl New {
    fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    fn take(s: &mut Settings) -> Self {
        let give_back = s.give_back.take() == Some(true);
        let resources = s.resources.as_mut().map(Resources::take_later).unwrap_or_default();
        s.resources = s.resources.filter(|r| !r.is_plain());
        let given_first = s.boot == Boot::Device;
        if given_first {
            s.boot = Boot::Disk;
        }
        Self { resources, give_back, nested: s.nested.take(), os: s.os.take(), processor: s.processor.take(), given_first }
    }

    fn put(self, s: &mut Settings) {
        s.give_back = s.give_back.or(self.give_back.then_some(true));
        s.nested = s.nested.or(self.nested);
        s.os = s.os.take().or(self.os);
        s.processor = s.processor.take().or(self.processor);
        if self.resources != Default::default() {
            s.resources.get_or_insert_default().put_later(self.resources);
        }
        // An older version may have changed it since, and then that is what counts.
        if self.given_first && s.boot == Boot::Disk {
            s.boot = Boot::Device;
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Written {
    #[serde(flatten, with = "Vm")]
    vm: Vm,
    #[serde(default, skip_serializing_if = "Seats::is_empty")]
    seats: Seats,
    #[serde(default, skip_serializing_if = "Later::is_empty")]
    later: Later,
}

/// For files and for other nodes. A page gets it whole: see `VmView`.
impl Serialize for Vm {
    fn serialize<S: Serializer>(&self, to: S) -> std::result::Result<S::Ok, S::Error> {
        let mut vm = self.clone();
        let later = vm.take_later();
        self.write(vm, later, to)
    }
}

impl Vm {
    pub fn later(&self) -> Later {
        let mut vm = self.clone();
        vm.take_later()
    }

    pub fn take_later(&mut self) -> Later {
        Later { now: New::take(&mut self.settings), next: self.next.as_mut().map(New::take).unwrap_or_default() }
    }

    /// What it has already stays.
    pub fn put_later(&mut self, l: Later) {
        l.now.put(&mut self.settings);
        if let Some(n) = &mut self.next {
            l.next.put(n);
        }
    }

    /// With its settings as whoever chose them knows them.
    pub fn whole<S: Serializer>(&self, to: S) -> std::result::Result<S::Ok, S::Error> {
        self.write(self.clone(), Later::default(), to)
    }

    fn write<S: Serializer>(&self, mut vm: Vm, later: Later, to: S) -> std::result::Result<S::Ok, S::Error> {
        let cards = |emulated: bool| self.all_cards().filter(|c| c.is_emulated() == emulated).filter_map(|c| Some((c.slot?.to_string(), c.seat?))).collect();
        let seats = Seats {
            disks: self.every_disk().filter_map(|(n, d)| Some((n.to_string(), d.seat?))).collect(),
            cards: cards(false),
            emulated: cards(true),
        };
        // With one that is not its position, an earlier version would use the file of another disk:
        // that machine it has to refuse.
        for (i, d) in vm.disks.iter_mut().enumerate() {
            d.number = d.number.filter(|n| usize::from(*n) != i);
        }
        Written { vm, seats, later }.serialize(to)
    }
}

impl<'de> Deserialize<'de> for Vm {
    fn deserialize<D: Deserializer<'de>>(from: D) -> std::result::Result<Self, D::Error> {
        let Written { mut vm, seats, later } = Written::deserialize(from)?;
        vm.put_later(later);
        for i in 0..vm.disks.len() {
            vm.disks[i].seat = seats.disks.get(&vm.number(i).to_string()).copied();
        }
        for d in &mut vm.detached {
            d.disk.seat = d.disk.number.and_then(|n| seats.disks.get(&n.to_string()).copied());
        }
        let cards = vm.settings.networks.iter_mut().chain(vm.next.iter_mut().flat_map(|n| &mut n.networks)).chain(vm.isolated.iter_mut().flatten());
        cards.for_each(|c| {
            let of = if c.is_emulated() { &seats.emulated } else { &seats.cards };
            c.seat = c.slot.and_then(|s| of.get(&s.to_string()).copied());
            // It is only of a request, whoever wrote the file.
            c.hardware_address = None;
        });
        Ok(vm)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(remote = "Self")]
pub struct Vm {
    pub id: u32,
    /// Random, and the same wherever the machine goes; a copy of it gets its own. Its number is
    /// used again when it is deleted, and other servers have the same ones.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<String>,
    pub settings: Settings,
    /// The ones it will have from its next start, if they were changed while it was running.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<Settings>,
    pub disks: Vec<Disk>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub detached: Vec<Detached>,
    /// Of the QEMU it has, or will have if it is off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shape: Option<Shape>,
    /// Id its network addresses come from, when it is not its own: a restored machine keeps the
    /// ones it had, because many systems tie their network settings to them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address_of: Option<u32>,
    /// Kept still so that others can be made from it.
    #[serde(default)]
    pub template: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guest: Option<Guest>,
    /// The network cards that were taken away from it until somebody says that it can have them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub isolated: Option<Vec<Card>>,
    /// Those of this node that it has. They do not go with it to any other place.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub devices: Vec<crate::devices::Held>,
    /// How far its system keeps the clock of the computer from UTC, in seconds, once it is known (`manager/clock.rs`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clock: Option<i32>,
    /// The kinds of controller that it brought from another platform and that a disk of it no longer has: one can only go back to these.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub controllers: Vec<Bus>,
}

impl Vm {
    /// What the disk in this position is called: its file, inside QEMU and for people.
    pub fn number(&self, position: usize) -> usize {
        self.disks.get(position).and_then(|d| d.number).map_or(position, usize::from)
    }

    pub fn position(&self, number: usize) -> Result<usize> {
        (0..self.disks.len()).find(|i| self.number(*i) == number).ok_or_else(|| Error::not_found("That disk does not exist"))
    }

    /// Also the detached ones, with their numbers.
    pub fn every_disk(&self) -> impl Iterator<Item = (usize, &Disk)> {
        let here = self.disks.iter().enumerate().map(|(i, d)| (self.number(i), d));
        here.chain(self.detached.iter().map(|d| (d.disk.number.unwrap_or(0).into(), &d.disk)))
    }

    /// Whether it has an encrypted disk. All of them are, or none, but while they are being encrypted one by one.
    /// None if it has no disks.
    pub fn encrypted(&self) -> Option<bool> {
        self.every_disk().map(|(_, d)| d.encrypted).reduce(|a, b| a || b)
    }

    /// For what does not know yet what to do with an encrypted disk.
    pub fn require_open(&self, what: &str) -> Result<()> {
        match self.encrypted() {
            Some(true) => Err(Error::conflict(format!("The disks of this machine are encrypted, and {what}"))),
            _ => Ok(()),
        }
    }

    /// For what writes its memory down, or brings it back: the keys of its open disks are in it.
    pub fn require_memory_not_kept(&self) -> Result<()> {
        self.require_open("its memory has their keys, so it cannot be written to a drive")
    }

    /// From here on their numbers do not depend on how many there are.
    pub fn fix_numbers(&mut self) {
        for i in 0..self.disks.len() {
            self.disks[i].number = Some(self.number(i) as u8);
        }
    }

    pub fn free_number(&self, bus: Bus) -> Result<u8> {
        let last = if bus == Bus::Sata { SATA_NUMBERS } else { DISK_NUMBERS };
        let free = (0..last).find(|n| self.every_disk().all(|(used, _)| used != usize::from(*n)));
        free.ok_or_else(|| Error::conflict("There is no number left for another disk: attach or delete some of the detached ones"))
    }

    /// Without what only matters to QEMU, for whoever looks at the machine.
    pub fn hide_places(&mut self) {
        (self.shape, self.clock) = (None, None);
        self.disks.iter_mut().chain(self.detached.iter_mut().map(|d| &mut d.disk)).for_each(|d| d.seat = None);
        self.settings.networks.iter_mut().chain(self.next.iter_mut().flat_map(|n| &mut n.networks)).chain(self.isolated.iter_mut().flatten()).for_each(|c| c.seat = None);
    }

    /// Puts a disk in its place among the others: they are always in the order of their numbers.
    pub fn insert_disk(&mut self, disk: Disk) -> usize {
        self.fix_numbers();
        let at = self.disks.iter().take_while(|d| d.number < disk.number).count();
        self.disks.insert(at, disk);
        at
    }

    /// The cards it has and those it will have.
    pub fn all_cards(&self) -> impl Iterator<Item = &Card> {
        self.settings.networks.iter().chain(self.next.iter().flat_map(|n| &n.networks)).chain(self.isolated.iter().flatten())
    }

    /// How many it will start with. Never less than it had, because its system would see others go away, and the most as soon
    /// as it has any reason to: they only come once. The place of each one does not depend on how many there are.
    pub fn ports(&self) -> u8 {
        let had = self.shape.map_or(0, |s| s.ports);
        let seats = self.every_disk().filter_map(|(_, d)| d.seat).chain(self.all_cards().filter_map(|c| c.seat));
        let used = seats.filter_map(|s| if let Seat::Port(n) = s { Some(n + 1) } else { None }).max().unwrap_or(0);
        // Those of the cards of the node are after these, and Linux may name what is behind them by their order.
        if had > FEW_PORTS || used + SPARE_PORTS > FEW_PORTS || !self.devices.is_empty() { PORTS } else { FEW_PORTS }
    }

    /// Whether something can be put there now that it runs.
    pub fn has_port(&self, seat: Option<Seat>) -> bool {
        matches!(seat, Some(Seat::Port(n)) if self.shape.is_some_and(|s| n < s.ports))
    }

    /// Those for ARM have none yet: what they have only changes when they start.
    pub fn free_port(&self) -> Option<Seat> {
        if self.settings.arch().is_arm() {
            return None;
        }
        let used: HashSet<u8> = self.every_disk().filter_map(|(_, d)| d.seat).chain(self.all_cards().filter_map(|c| c.seat))
            .filter_map(|s| if let Seat::Port(n) = s { Some(n) } else { None }).collect();
        (0..PORTS).find(|n| !used.contains(n)).map(Seat::Port)
    }

    /// An old machine with many disks may have one where the balloon goes.
    pub fn check_place_to_give(&self, new: &Settings) -> Result<()> {
        let taken = |s: Option<Seat>| s == Some(Seat::Fixed(crate::qemu::BALLOON_PLACE));
        if new.gives_back() && !self.settings.gives_back() && (self.every_disk().any(|(_, d)| taken(d.seat)) || self.all_cards().any(|c| taken(c.seat))) {
            return Err(Error::conflict("This machine cannot give its free memory back: one of its disks or cards has the place that it takes"));
        }
        Ok(())
    }

    /// Writes down where QEMU was putting by itself what has no place yet, in the same order, so
    /// that it stays there when something else is removed.
    pub fn settle_seats(&mut self) -> bool {
        if self.settings.arch().is_arm() {
            return false;
        }
        let mut changed = false;
        let rooted = self.shape.is_some_and(|s| s.rooted);
        let mut used: HashSet<u8> = self.disks.iter().filter_map(|d| d.seat).chain(self.all_cards().filter_map(|c| c.seat))
            .filter_map(|s| if let Seat::Fixed(n) = s { Some(n) } else { None }).collect();
        let disks = self.disks.iter_mut().filter(|d| d.bus != Bus::Sata).map(|d| &mut d.seat);
        let first = self.settings.networks.iter_mut().filter(|c| c.slot == Some(0)).map(|c| &mut c.seat);
        for seat in disks.chain(first).filter(|s| s.is_none()) {
            let free = Self::root_places().filter(|_| rooted).chain(FIRST_FIXED..).find(|n| !used.contains(n)).unwrap_or(FIRST_FIXED);
            used.insert(free);
            *seat = Some(Seat::Fixed(free));
            changed = true;
        }
        changed
    }

    /// Connects a disk in another way, from its next start. What it is called stays the same: its file, its turn to start,
    /// its backups and its alerts go by it.
    pub fn change_bus(&mut self, position: usize, bus: Bus) -> Result<()> {
        let number = self.number(position);
        if self.disks[position].bus == bus {
            return Ok(());
        }
        self.settings.arch().check_bus(bus)?;
        if let Some(Err(e)) = self.next.as_ref().map(|n| n.arch().check_bus(bus)) {
            return Err(Error::conflict(format!("The settings that wait for its next start do not allow it: {}", e.message)));
        }
        if bus == Bus::Sata && number >= SATA_NUMBERS.into() {
            return Err(Error::conflict(format!("Only disks 0 to {} have a place as SATA, and this one is disk {number}", SATA_NUMBERS - 1)));
        }
        if bus.is_scsi() && !self.controllers.contains(&bus) && self.every_disk().all(|(_, d)| d.bus != bus) {
            bus.check_new()?;
        }
        if bus.is_scsi() && position == 0 && self.settings.firmware == Firmware::Uefi {
            return Err(Error::conflict(format!("Its firmware (UEFI) has no driver for {}, and could not start from this disk", bus.name())));
        }
        // The others keep the place that QEMU was giving them with this one as it was.
        self.settle_seats();
        // A VirtIO disk in a port is another model for its system than one on the root bus. The first one goes where the
        // oldest systems start from, unless there is another in a port: that is the one whose driver is known to be there.
        let ports = self.disks.iter().any(|d| d.bus == Bus::Virtio && Seat::is_port(d.seat));
        let was = self.disks[position].bus;
        if was.is_scsi() && !self.controllers.contains(&was) {
            self.controllers.push(was);
        }
        self.disks[position].bus = bus;
        self.disks[position].seat = None;
        self.disks[position].seat = match bus {
            Bus::Virtio if position > 0 || ports => self.free_port(),
            Bus::Virtio | Bus::Sata => None,
            _ => Some(self.root_for_disk()?),
        };
        self.settle_seats();
        Ok(())
    }

    /// For the controller of a disk that is not VirtIO nor SATA.
    pub fn root_for_disk(&self) -> Result<Seat> {
        self.free_root(None).ok_or_else(|| Error::conflict("This machine has no place left for the controller of that disk: take out one of its disks or network cards first"))
    }

    /// Moves the disks that would be in the place of a card, when they come from another moment.
    pub fn part_seats(&mut self) {
        let mut used: Vec<Seat> = self.all_cards().filter_map(|c| c.seat).collect();
        for i in 0..self.disks.len() {
            let Some(seat) = self.disks[i].seat else { continue };
            if used.contains(&seat) {
                self.disks[i].seat = None;
                // Without a free port it gets a fixed place when it starts.
                self.disks[i].seat = Some(seat).filter(|s| matches!(s, Seat::Port(_))).and_then(|_| self.free_port());
            }
            used.extend(self.disks[i].seat);
        }
    }

    /// The places of the root bus that nothing else takes: the usual ones, and then those of the cards from the last one, which
    /// few machines have.
    fn root_places() -> impl Iterator<Item = u8> {
        (FIRST_FIXED..=LAST_FIXED).chain((CARD_PLACES + 1..=LAST_CARD).rev())
    }

    /// For a new machine: what it is made with goes on the root bus, where its system has no way to take it out while QEMU
    /// uses it. The ports are for what comes later. What does not fit goes to a port too.
    pub fn seat_new(&mut self) {
        if self.settings.arch().is_arm() {
            return;
        }
        self.shape = Some(Shape { rooted: true, ..Shape::default() });
        for c in &mut self.settings.networks {
            c.seat = c.slot.filter(|s| *s > 0).map(|s| Seat::Fixed(CARD_PLACES + s));
        }
        let taken: Vec<_> = self.settings.networks.iter().filter_map(|c| c.seat).collect();
        let mut free = Self::root_places().map(Seat::Fixed).filter(move |s| !taken.contains(s));
        // Those with a controller of another platform all before the cards: its system may find them in the order of their places.
        let first = self.disks.iter().rposition(|d| d.bus.is_scsi()).map_or(1, |i| i + 1);
        let mut disks = (0..self.disks.len()).filter(|i| self.disks[*i].bus != Bus::Sata).collect::<Vec<_>>().into_iter().peekable();
        // The first disk where the oldest systems start from.
        let mut before = true;
        while let Some(i) = disks.next_if(|i| std::mem::take(&mut before) || *i < first) {
            self.disks[i].seat = free.next();
        }
        for c in self.settings.networks.iter_mut().filter(|c| c.seat.is_none()) {
            c.seat = free.next();
        }
        for i in disks {
            self.disks[i].seat = free.next().or_else(|| self.free_port());
        }
    }

    /// For one that comes from a machine that had its cards in ports, which its system knows them by: everything in a port,
    /// except the first disk and the cards that are not VirtIO.
    pub fn seat_in_ports(&mut self) -> Result<()> {
        for i in 1..self.disks.len() {
            if self.disks[i].bus == Bus::Virtio {
                self.disks[i].seat = self.free_port();
            }
        }
        for i in 0..self.disks.len() {
            if self.disks[i].bus.is_scsi() {
                self.disks[i].seat = Some(self.root_for_disk()?);
            }
        }
        let mut settings = self.settings.clone();
        self.settings.networks.clear();
        self.seat_cards(&mut settings)?;
        self.settings = settings;
        self.settle_seats();
        Ok(())
    }

    /// Gives a port to the cards of `new` that were not there before. One that is not VirtIO goes on the root bus: the ports give
    /// nothing of what it needs, and a system could take it out by itself while QEMU works with it.
    pub fn seat_cards(&self, new: &mut Settings) -> Result<()> {
        let mut taken = self.clone();
        for c in &mut new.networks {
            let had: Vec<_> = self.all_cards().filter(|b| b.slot == c.slot).collect();
            let old = had.iter().find(|b| b.is_emulated() == c.is_emulated()).or(had.first());
            c.seat = match old.map(|b| b.seat) {
                Some(seat) if !c.is_emulated() || !Seat::is_port(seat) => seat,
                _ if c.is_emulated() => Some(taken.free_root(c.slot).ok_or_else(|| Error::conflict("This machine has no place left for a network card that is not VirtIO: take out one of its disks or another card first"))?),
                _ => taken.free_port(),
            };
            // So that the next one does not get the same.
            taken.settings.networks.push(c.clone());
        }
        Ok(())
    }

    /// A place of the root bus for a card, the one of its slot if it can be.
    fn free_root(&self, slot: Option<u8>) -> Option<Seat> {
        let own = |s: Option<u8>| s.filter(|s| *s > 0).map(|s| CARD_PLACES + s);
        let fixed = |s: Option<Seat>| if let Some(Seat::Fixed(n)) = s { Some(n) } else { None };
        // Without a place written down, a card has that of its slot.
        let cards = self.all_cards().filter_map(|c| if c.seat.is_none() { own(c.slot) } else { fixed(c.seat) });
        let used: HashSet<u8> = self.every_disk().filter_map(|(_, d)| fixed(d.seat)).chain(cards).collect();
        own(slot).into_iter().chain((CARD_PLACES + 1..=LAST_CARD).rev()).chain(FIRST_FIXED..=LAST_FIXED).find(|n| !used.contains(n)).map(Seat::Fixed)
    }

    /// In QEMU's locally administered range. Ids fit in 20 bits: the other 4 hold the slot.
    pub fn mac(&self, card: &Card) -> String {
        let of = self.address_of.unwrap_or(self.id);
        if let Some(m) = card.mac.as_ref().filter(|m| m.of == of) {
            return m.address.clone();
        }
        let slot = u32::from(card.slot.unwrap_or(0));
        let [_, a, b, c] = (of | slot << 20).to_be_bytes();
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

pub fn check_tags(tags: &[String]) -> Result<()> {
    if tags.len() > MAX_TAGS {
        return Err(Error::bad(format!("At most {MAX_TAGS} tags")));
    }
    let mut seen = HashSet::new();
    for t in tags {
        if !is_tag(t) {
            return Err(Error::bad("Invalid tag: up to 32 letters, digits, spaces, '.', ':', '-' or '_'"));
        }
        if !seen.insert(t.to_lowercase()) {
            return Err(Error::bad(format!("The tag {t} is repeated")));
        }
    }
    Ok(())
}

pub fn is_tag(t: &str) -> bool {
    !t.is_empty() && t.chars().count() <= 32 && t.trim() == t && t.chars().all(|c| c.is_alphanumeric() || " ._:-".contains(c))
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

/// With less, the firmware of Secure Boot ends the machine before it shows anything: that of 2025
/// needs from 80 to 96 MiB, and the next one may need more.
pub const SECURE_MIB: u64 = 128;

impl Settings {
    pub fn arch(&self) -> Arch {
        self.arch.unwrap_or_default()
    }

    /// Whoever changes something else does not need to repeat it, but cannot change it either.
    pub fn keep_arch_of(&mut self, before: &Settings) -> Result<()> {
        if self.arch.is_some_and(|a| a != before.arch()) {
            return Err(Error::conflict(format!("This machine is for {}, and that cannot change: create another one", before.arch().name())));
        }
        self.arch = before.arch;
        Ok(())
    }

    pub fn gives_back(&self) -> bool {
        self.give_back == Some(true)
    }

    /// `before`: none for a new machine, which has it if nobody says otherwise and `everywhere` it can go knows it.
    pub fn settle_give_back(&mut self, before: Option<&Settings>, everywhere: bool) -> Result<()> {
        // Only Linux takes back what a guest has left free, and those for ARM do not have it yet.
        let can = cfg!(target_os = "linux") && !self.arch().is_arm();
        if self.gives_back() && !can && before.is_none_or(|b| !b.gives_back()) {
            return Err(Error::bad("This machine cannot give its free memory back: it takes a node with Linux and a machine that is not for ARM"));
        }
        self.give_back = match before {
            None => Some(self.give_back.unwrap_or(can && everywhere)),
            Some(b) => self.give_back.or(b.give_back),
        }
        .filter(|on| *on);
        Ok(())
    }

    /// Those from before it could be chosen have it.
    pub fn nests(&self) -> bool {
        !self.arch().is_arm() && self.nested != Some(false)
    }

    /// `before`: none for a new machine.
    pub fn settle_nested(&mut self, before: Option<&Settings>) {
        self.nested = match before {
            _ if self.arch().is_arm() => None,
            None => Some(self.nested == Some(true)),
            // Said in another way it is still the same.
            Some(b) => self.nested.filter(|n| *n != b.nests()).or(b.nested),
        };
    }

    /// Its system, as it was chosen in the list.
    pub fn of_32_bits(&self) -> bool {
        self.os.as_deref().and_then(crate::systems::find).is_some_and(|r| r.bits == Some(32))
    }

    /// `before`: none for a new machine. One that a later version wrote stays, although it is not known here.
    pub fn settle_os(&mut self, before: Option<&Settings>) -> Result<()> {
        let had = before.and_then(|b| b.os.clone());
        if let Some(os) = self.os.as_ref().filter(|os| had.as_ref() != Some(os) && crate::systems::find(os).is_none()) {
            return Err(Error::bad(format!("There is no system called {}: GET /systems says which ones there are", os.escape_debug())));
        }
        self.os = self.os.take().or(had);
        Ok(())
    }

    /// Those from before it could be chosen have all that their node has.
    pub fn processor(&self) -> &str {
        self.processor.as_deref().unwrap_or(crate::cpu::NODE)
    }

    /// `before`: none for a new machine.
    pub fn settle_processor(&mut self, before: Option<&Settings>) {
        self.processor = match before {
            _ if self.arch().is_arm() => None,
            None => Some(self.processor.take().unwrap_or_else(|| crate::cpu::SHARED.into())),
            Some(b) => self.processor.take().filter(|p| p != b.processor()).or_else(|| b.processor.clone()),
        };
    }

    /// Whoever changes something else does not need to repeat them. Those of a normal machine are not written
    /// down: an earlier version would refuse it.
    pub fn settle_resources(&mut self, before: Option<Resources>) {
        self.resources = self.resources.or(before).filter(|r| !r.is_plain());
    }

    /// Whether something was taken away. See `Resources::without_favours`.
    pub fn drop_favours(&mut self) -> bool {
        let before = self.resources;
        self.resources = before.map(Resources::without_favours).filter(|r| !r.is_plain());
        self.resources != before
    }

    /// Whether it could not start with its firmware. One that was already so stays as it was.
    pub fn check_secure_memory(&self, before: Option<&Settings>) -> Result<()> {
        let short = |s: &Settings| s.secure_boot && s.memory_mib < SECURE_MIB;
        if short(self) && !before.is_some_and(|b| short(b) && b.memory_mib == self.memory_mib) {
            return Err(Error::bad(format!("Secure Boot needs at least {SECURE_MIB} MiB of memory: with less, its firmware stops the machine before it starts")));
        }
        Ok(())
    }

    /// These, with what does not concern QEMU taken from `other`.
    pub fn with_labels_of(&self, other: &Settings) -> Settings {
        Settings { name: other.name.clone(), autostart: other.autostart, tags: other.tags.clone(), note: other.note.clone(), os: other.os.clone(), resources: other.resources, ..self.clone() }
    }

    /// Gives a slot to the new cards, avoiding those of the cards there were `before`: the guest
    /// would take the new card for the removed one. With as many cards as before, those without a
    /// slot are the ones there were, sent by somebody who does not know about slots.
    pub fn number_cards(&mut self, before: &[Card]) {
        if before.len() == self.networks.len() {
            for (i, old) in before.iter().enumerate() {
                if self.networks[i].slot.is_none() && self.networks.iter().all(|c| c.slot != old.slot) {
                    self.networks[i].slot = old.slot;
                }
            }
        }
        let taken: HashSet<u8> = before.iter().chain(&self.networks).filter_map(|c| c.slot).collect();
        let mut free = (0..SLOTS).filter(|s| !taken.contains(s));
        for c in self.networks.iter_mut().filter(|c| c.slot.is_none()) {
            c.slot = free.next();
        }
        for c in &mut self.networks {
            let old = before.iter().find(|b| b.slot == c.slot);
            c.mac = old.and_then(|b| b.mac.clone());
            // As it was, if nothing is said. The usual one is not written, so that earlier versions read it.
            c.model = c.model.or(old.and_then(|b| b.model)).filter(|m| *m != CardModel::Virtio);
        }
    }

    /// Ports published on the host by any of the cards.
    pub fn forwards(&self) -> impl Iterator<Item = &Forward> {
        self.networks.iter().flat_map(|c| match &c.network {
            Network::User { forwards } => forwards.as_slice(),
            Network::Bridge { .. } | Network::Named { .. } => &[],
        })
    }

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
        if self.processor.as_deref().is_some_and(|p| ![crate::cpu::SHARED, crate::cpu::NODE].contains(&p) && crate::cpu::generation(p).is_none()) {
            return Err(Error::bad("This version of Oxhive does not know that processor: choose one of those of its list"));
        }
        if let Some(r) = &self.resources {
            r.validate()?;
        }
        check_folders(self.folders.as_deref().unwrap_or_default())?;
        // It comes from other nodes too.
        if self.os.as_ref().is_some_and(|os| !is_safe_name(os, 40)) {
            return Err(Error::bad("Invalid name of a system"));
        }
        if self.autostart.is_some_and(|a| a.delay_secs > MAX_DELAY_SECS) {
            return Err(Error::bad(format!("The wait before the next machine is at most {MAX_DELAY_SECS} seconds")));
        }
        check_tags(&self.tags)?;
        if self.note.chars().count() > MAX_NOTE || self.note.chars().any(|c| c.is_control() && !"\n\t".contains(c)) {
            return Err(Error::bad(format!("The note must be plain text of up to {MAX_NOTE} characters")));
        }
        if (self.secure_boot || self.tpm) && self.firmware != Firmware::Uefi {
            return Err(Error::bad("Secure Boot and the TPM need UEFI firmware"));
        }
        if self.arch().is_arm() {
            if self.firmware != Firmware::Uefi {
                return Err(Error::bad("Machines for ARM only start with UEFI firmware"));
            }
            if self.secure_boot || self.tpm {
                return Err(Error::bad("Secure Boot and the TPM are not available yet in machines for ARM"));
            }
            if self.arch() == Arch::Arm && self.memory_mib > crate::arm::MOST_MIB {
                return Err(Error::bad(format!("A machine for ARM of 32 bits has {} GiB of memory at most", crate::arm::MOST_MIB >> 10)));
            }
            if self.arch() == Arch::Arm && self.cores > crate::arm::MOST_CORES {
                return Err(Error::bad(format!("A machine for ARM of 32 bits has {} processors at most", crate::arm::MOST_CORES)));
            }
            if self.screen.card == VideoCard::Cirrus {
                return Err(Error::bad("The Cirrus screen card is only for old systems of Intel and AMD: machines for ARM use VirtIO"));
            }
            if self.networks.iter().any(Card::is_emulated) {
                return Err(Error::bad("Machines for ARM (aarch64) only have VirtIO network cards"));
            }
        }
        if self.networks.len() > MAX_CARDS {
            return Err(Error::bad(format!("At most {MAX_CARDS} network cards")));
        }
        let (mut slots, mut named) = (HashSet::new(), HashSet::new());
        for c in &self.networks {
            if c.slot.is_some_and(|s| s >= SLOTS || !slots.insert(s)) {
                return Err(Error::bad("Network cards need different slots, from 0 to 15"));
            }
            if c.mac.as_ref().is_some_and(|m| !crate::shared::is_mac(&m.address)) {
                return Err(Error::bad("Invalid address of a network card"));
            }
            if c.hardware_address.as_ref().is_some_and(|a| !a.is_empty() && crate::shared::mac_of(a).is_none()) {
                return Err(Error::bad("Write the hardware address of a card as 00:50:56:12:34:56: six pairs of hexadecimal digits, not all zeros, and the first pair even, because the odd ones are of groups"));
            }
            if let Network::Named { network, addresses, .. } = &c.network {
                // The module checks the rest; this is enough for the name to be harmless.
                if !is_safe_name(network, 11) || network.contains(['.', '_']) {
                    return Err(Error::bad("Invalid network name"));
                }
                if !named.insert(network) {
                    return Err(Error::bad(format!("Two cards on the network {network}: a machine can only have one on each")));
                }
                if addresses.len() > 16 {
                    return Err(Error::bad("At most 16 addresses per card"));
                }
            }
            if let Network::Bridge { bridge, .. } = &c.network {
                if !cfg!(target_os = "linux") {
                    return Err(Error::bad("Bridge mode is only available on Linux"));
                }
                if !is_safe_name(bridge, 15) {
                    return Err(Error::bad("Invalid bridge name"));
                }
            }
        }
        let mut seen = HashSet::new();
        for f in self.forwards() {
            if f.host == 0 || f.guest == 0 {
                return Err(Error::bad("Ports must be between 1 and 65535"));
            }
            if !seen.insert(f.host) {
                return Err(Error::bad(format!("Duplicate host port: {}", f.host)));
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

    /// What the first published version reads, copied from it: it refuses what it does not know, and
    /// a machine whose configuration is refused is not on the list. To go back a version, nothing new
    /// may be written inside these. It is ignored beside `settings` and `disks`, and in a file of its own.
    mod published {
        use super::{Bus, Firmware, Ipv4Addr, Value};
        use serde::Deserialize;

        #[derive(Debug, Deserialize)]
        #[allow(dead_code)]
        pub struct Vm {
            id: u32,
            pub settings: Settings,
            #[serde(default)]
            pub next: Option<Settings>,
            pub disks: Vec<Disk>,
            #[serde(default)]
            address_of: Option<u32>,
            #[serde(default)]
            template: bool,
            #[serde(default)]
            guest: Option<Value>,
        }

        #[derive(Debug, Deserialize)]
        #[serde(deny_unknown_fields)]
        #[allow(dead_code)]
        pub struct Settings {
            pub name: String,
            cores: u32,
            memory_mib: u64,
            iso: Option<String>,
            firmware: Firmware,
            pub boot: Boot,
            secure_boot: bool,
            tpm: bool,
            pub networks: Vec<Card>,
            autostart: Option<Autostart>,
            #[serde(default)]
            tags: Vec<String>,
            #[serde(default)]
            note: String,
        }

        #[derive(Debug, Deserialize)]
        #[serde(deny_unknown_fields)]
        #[allow(dead_code)]
        pub struct Disk {
            size_gib: u64,
            bus: Bus,
            #[serde(default)]
            place: Option<Place>,
        }

        #[derive(Debug, Deserialize)]
        #[allow(dead_code)]
        struct Place {
            location: String,
            file: String,
        }

        #[derive(Debug, Deserialize)]
        #[allow(dead_code)]
        pub struct Card {
            slot: Option<u8>,
            #[serde(flatten)]
            network: Network,
        }

        #[derive(Debug, Deserialize)]
        #[serde(tag = "mode", rename_all = "lowercase", deny_unknown_fields)]
        #[allow(dead_code)]
        enum Network {
            User { forwards: Vec<Forward> },
            Bridge { bridge: String },
            Named { network: String, addresses: Vec<Ipv4Addr>, any_address: bool, dhcp_server: bool },
        }

        #[derive(Debug, Deserialize)]
        #[serde(deny_unknown_fields)]
        #[allow(dead_code)]
        struct Forward {
            host: u16,
            guest: u16,
        }

        #[derive(Debug, PartialEq, Deserialize)]
        #[serde(rename_all = "lowercase")]
        pub enum Boot {
            Disk,
            Cdrom,
        }

        #[derive(Debug, Deserialize)]
        #[serde(deny_unknown_fields)]
        #[allow(dead_code)]
        struct Autostart {
            order: u32,
            delay_secs: u32,
        }
    }

    /// Everything filled in and written out: a new field does not compile until somebody thinks of this.
    #[test]
    fn the_published_version_reads_what_this_one_writes() {
        let newest = Resources { importance: Default::default(), cpu_share: None, cpu_limit: None, disk_limit: Some(1), disk_operations: Some(50), network_limit: Some(2), cpu_guaranteed: Some(10), memory_guaranteed: Some(64), connection_limit: Some(5000) };
        let card = |slot, network| Card { slot: Some(slot), mac: None, hardware_address: None, seat: Some(Seat::Port(slot)), model: None, network };
        let settings = Settings {
            name: "web-1".into(),
            cores: 2,
            memory_mib: 1024,
            // None of the first three is written unless it is chosen, and that version has to refuse a machine with them.
            arch: None,
            screen: Seen::default(),
            system: System::default(),
            // What came later is written beside, and is only lost there.
            resources: Some(newest),
            give_back: Some(true),
            nested: Some(false),
            os: Some("debian".into()),
            processor: Some("shared".into()),
            folders: None,
            iso: Some("a.iso".into()),
            firmware: Firmware::Uefi,
            boot: Boot::Cdrom,
            secure_boot: true,
            tpm: true,
            networks: vec![
                card(0, Network::User { forwards: vec![Forward { host: 2222, guest: 22 }] }),
                card(1, Network::Bridge { bridge: "br0".into(), tap: None }),
                card(2, Network::Named { network: "lan".into(), addresses: vec![Ipv4Addr::new(192, 0, 2, 7)], any_address: true, dhcp_server: true, tap: None }),
            ],
            autostart: Some(Autostart { order: 1, delay_secs: 2 }),
            tags: vec!["web".into()],
            note: "x".into(),
        };
        let place = Place { location: "fast".into(), file: "100/disk0.qcow2".into(), base: Some(101), widest: Some(9) };
        let vm = Vm {
            id: 100,
            identity: Some("0123".into()),
            settings: settings.clone(),
            next: Some(settings),
            disks: vec![
                Disk { size_gib: 8, bus: Bus::Sata, number: Some(0), seat: None, place: Some(place), encrypted: false },
                Disk { size_gib: 1, bus: Bus::Virtio, number: Some(1), seat: Some(Seat::Fixed(3)), place: None, encrypted: false },
            ],
            detached: vec![Detached { disk: Disk { size_gib: 1, bus: Bus::Virtio, number: Some(2), seat: None, place: None, encrypted: false }, since: 1 }],
            shape: Some(Shape::new(PORTS)),
            address_of: Some(101),
            template: true,
            guest: None,
            isolated: None,
            devices: vec![],
            clock: Some(-28_800),
            controllers: vec![],
        };
        let read: published::Vm = serde_json::from_slice(&serde_json::to_vec(&vm).unwrap()).unwrap();
        assert_eq!((read.settings.name.as_str(), read.settings.networks.len(), read.disks.len(), read.next.is_some()), ("web-1", 3, 2, true));
        let again: Vm = serde_json::from_slice(&serde_json::to_vec(&vm).unwrap()).unwrap();
        let seats = |v: &Vm| (v.disks.iter().map(|d| d.seat).collect::<Vec<_>>(), v.all_cards().map(|c| c.seat).collect::<Vec<_>>());
        assert_eq!((seats(&again), again.shape, &again.detached), (seats(&vm), vm.shape, &vm.detached));
        assert_eq!((&again.settings, &again.next), (&vm.settings, &vm.next));
        // The version after that one knew the importance and the processor, and refuses the rest.
        let mut both = vm.clone();
        both.settings.resources = Some(Resources { cpu_limit: Some(150), ..newest });
        let text = serde_json::to_value(&both).unwrap();
        assert_eq!(text["settings"]["resources"], json!({ "importance": "normal", "cpu_limit": 150 }));
        assert_eq!(text["next"].get("resources"), None);
        assert_eq!(serde_json::from_value::<Vm>(text).unwrap().settings, both.settings);
        #[derive(Serialize)]
        struct Page<'a>(#[serde(serialize_with = "Vm::whole")] &'a Vm);
        let page = serde_json::to_value(Page(&vm)).unwrap();
        assert_eq!((&page["settings"]["resources"]["network_limit"], &page["next"]["give_back"], page.get("later")), (&json!(2), &json!(true), None));
        // It starts from its disk, as if nobody had chosen what it does not know, and coming back it is still chosen.
        let mut first = vm.clone();
        (first.settings.boot, first.next.as_mut().unwrap().boot) = (Boot::Device, Boot::Device);
        let text = serde_json::to_value(&first).unwrap();
        let read: published::Vm = serde_json::from_value(text.clone()).unwrap();
        assert!(read.settings.boot == published::Boot::Disk && read.next.unwrap().boot == published::Boot::Disk);
        let again: Vm = serde_json::from_value(text.clone()).unwrap();
        assert_eq!((again.settings, again.next), (first.settings.clone(), first.next.clone()));
        // Unless something else was chosen there.
        let mut other = text;
        other["settings"]["boot"] = json!("cdrom");
        assert_eq!(serde_json::from_value::<Vm>(other).unwrap().settings.boot, Boot::Cdrom);
        let page = serde_json::to_value(Page(&first)).unwrap();
        assert_eq!((&page["settings"]["boot"], &page["next"]["boot"], page.get("later")), (&json!("device"), &json!("device"), None));
        assert_eq!(serde_json::to_value(&vm).unwrap()["later"]["now"].get("given_first"), None);
        // It would take disk 1 for the one that was detached.
        let mut gone = vm.clone();
        gone.disks.remove(0);
        assert!(serde_json::from_value::<published::Vm>(json!(gone)).is_err());
        assert_eq!(serde_json::from_value::<Vm>(json!(gone)).unwrap().disks[0], gone.disks[0]);
        // It would notice.
        let mut more = serde_json::to_value(&vm).unwrap();
        more["disks"][0]["new"] = json!(1);
        assert!(serde_json::from_value::<published::Vm>(more).is_err());
    }

    #[test]
    fn a_system_of_32_bits_has_no_room_for_memory_while_it_runs() {
        let room = |os: &str| Shape::with_room(&Settings { os: Some(os.into()), ..settings() }, 16, 16, 64 << 10);
        assert!(room("debian").more_mib > 0 && room("debian-32").more_mib == 0 && room("debian-32").cores == room("debian").cores);
    }

    #[test]
    fn defaults_are_valid() {
        let s = settings();
        s.validate().unwrap();
        assert_eq!(s.networks, one_card());
        assert_eq!(s.autostart, None);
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
        assert!(NewDisk::default().at(None).validate().is_err());
        assert!(Settings { tpm: true, ..settings() }.validate().is_err());
        assert!(Settings { secure_boot: true, ..settings() }.validate().is_err());
        Settings { tpm: true, secure_boot: true, firmware: Firmware::Uefi, ..settings() }.validate().unwrap();
        let of = |secure_boot, memory_mib| Settings { secure_boot, memory_mib, firmware: Firmware::Uefi, ..settings() };
        assert!(of(true, 127).check_secure_memory(None).unwrap_err().message.contains("at least 128 MiB"));
        assert!(of(true, 128).check_secure_memory(None).is_ok() && of(false, 64).check_secure_memory(None).is_ok());
        // One from before can still be renamed, but not turned into that nor given another size as short.
        assert!(of(true, 64).check_secure_memory(Some(&of(true, 64))).is_ok());
        assert!(of(true, 96).check_secure_memory(Some(&of(true, 64))).is_err() && of(true, 64).check_secure_memory(Some(&of(false, 64))).is_err());
        let f = Forward { host: 2222, guest: 22 };
        let nat = |forwards| Card { slot: None, mac: None, hardware_address: None, seat: None, model: None, network: Network::User { forwards } };
        assert!(Settings { networks: vec![nat(vec![f.clone(), f.clone()])], ..settings() }.validate().is_err());
        let e = Settings { networks: vec![nat(vec![f.clone()]), nat(vec![f])], ..settings() }.validate().unwrap_err();
        assert!(e.message.contains("2222"), "also across cards: {}", e.message);
        let autostart = Some(Autostart { order: 0, delay_secs: MAX_DELAY_SECS + 1 });
        assert!(Settings { autostart, ..settings() }.validate().is_err());
        let tags = |t: &[&str]| Settings { tags: t.iter().map(|t| t.to_string()).collect(), ..settings() }.validate().is_ok();
        assert!(tags(&["web", "Planta 2", "año:2026"]));
        for bad in [&["a", "A"] as &[&str], &[""], &[" a"], &["a,b"], &["<b>"], &["a\n"]] {
            assert!(!tags(bad), "{bad:?}");
        }
        assert!(Settings { note: "Ask Ana.\nThen restart it".into(), ..settings() }.validate().is_ok());
        assert!(Settings { note: "a\u{1b}[2J".into(), ..settings() }.validate().is_err());
        assert!(!serde_json::to_string(&settings()).unwrap().contains("tags"), "an older node understands a machine that has none");
    }

    #[test]
    fn the_processor_is_said_only_when_it_is_another_one_and_never_changes() {
        let read = |more: &str| serde_json::from_str::<Settings>(&format!(r#"{{"name":"a","cores":1,"memory_mib":64{more}}}"#));
        let pc = read("").unwrap();
        assert_eq!(pc.arch(), Arch::X86_64);
        assert!(!serde_json::to_string(&pc).unwrap().contains("arch"), "an older node understands it");
        let arm = read(r#","arch":"aarch64","firmware":"uefi""#).unwrap();
        arm.validate().unwrap();
        assert_eq!(serde_json::to_value(&arm).unwrap()["arch"], "aarch64");
        let small = read(r#","arch":"arm","firmware":"uefi""#).unwrap();
        assert!(small.validate().is_ok() && small.arch().is_arm() && !pc.arch().is_arm());
        assert!(Settings { memory_mib: 4096, ..small }.validate().is_err(), "it does not see so much");
        assert!(read(r#","arch":"x86""#).is_err());
        for bad in [r#","arch":"aarch64""#, r#","arch":"aarch64","firmware":"uefi","tpm":true"#, r#","arch":"aarch64","firmware":"uefi","secure_boot":true"#] {
            assert!(read(bad).unwrap().validate().is_err(), "{bad}");
        }
        let said = Settings { arch: Some(Arch::X86_64), ..pc.clone() };
        for (mut new, old, want) in [(pc.clone(), &pc, Some(None)), (said.clone(), &pc, Some(None)), (arm.clone(), &pc, None), (pc.clone(), &arm, Some(Some(Arch::Aarch64))), (said, &arm, None)] {
            assert_eq!(new.keep_arch_of(old).ok().map(|_| new.arch), want);
        }
    }

    fn with(networks: &str) -> serde_json::Result<Settings> {
        serde_json::from_str(&format!(r#"{{"name":"a","cores":1,"memory_mib":64,{networks}}}"#))
    }

    #[test]
    fn reads_configurations_with_a_single_network() {
        let old = r#"{"id":258,"disks":[],"address_of":4660,"settings":{"name":"a","cores":1,"memory_mib":64,
            "network":{"mode":"user","forwards":[{"host":2222,"guest":22}]}}}"#;
        let vm: Vm = serde_json::from_str(old).unwrap();
        assert_eq!(vm.mac(&vm.settings.networks[0]), "52:54:00:00:12:34");
        assert_eq!(vm.settings.forwards().count(), 1);
        let again: Vm = serde_json::from_value(serde_json::to_value(&vm).unwrap()).unwrap();
        assert_eq!(again.settings, vm.settings);

        assert_eq!(with(r#""network":{"mode":"none"}"#).unwrap().networks, []);
        let bridge = with(r#""network":{"mode":"bridge","bridge":"br0"}"#).unwrap().networks;
        assert_eq!(bridge, [Card { slot: Some(0), mac: None, hardware_address: None, seat: None, model: None, network: Network::Bridge { bridge: "br0".into(), tap: None } }]);
        for bad in [
            r#""network":{"mode":"none"},"networks":[]"#,
            r#""networks":[{"mode":"none"}]"#,
            r#""networks":[{"mode":"user","script":"/x"}]"#,
            r#""networks":[{"mode":"user","slot":300}]"#,
            r#""networks":null"#,
        ] {
            assert!(with(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn named_networks() {
        let s = with(r#""networks":[{"mode":"named","network":"lan"},{"mode":"named","network":"dmz","addresses":["10.0.0.5"],"dhcp_server":true}]"#).unwrap();
        s.validate().unwrap();
        let text = serde_json::to_string(&s).unwrap();
        assert!(!text.contains("tap") && serde_json::from_str::<Settings>(&text).unwrap() == s, "{text}");
        for bad in [
            r#""networks":[{"mode":"named","network":"lan"},{"mode":"named","network":"lan"}]"#,
            r#""networks":[{"mode":"named","network":"a,b"}]"#,
            r#""networks":[{"mode":"named","network":""}]"#,
            r#""networks":[{"mode":"named","network":"a_much_longer"}]"#,
        ] {
            assert!(with(bad).unwrap().validate().is_err(), "{bad}");
        }
        assert!(with(r#""networks":[{"mode":"named","network":"lan","tap":{"name":"eth0","mtu":1}}]"#).is_err(), "it is not for the user to say");
    }

    #[test]
    fn a_card_keeps_its_address_when_others_come_and_go() {
        let mut s = with(r#""networks":[{"mode":"user"},{"mode":"user"},{"mode":"user"}]"#).unwrap();
        s.number_cards(&[]);
        s.validate().unwrap();
        let mut vm = Vm { id: MAX_ID, identity: None, settings: s, disks: vec![], detached: vec![], shape: None, address_of: None, template: false, guest: None, next: None, isolated: None, devices: vec![], clock: None, controllers: vec![] };
        let macs = |vm: &Vm| vm.settings.networks.iter().map(|c| vm.mac(c)).collect::<Vec<_>>();
        let before = macs(&vm);
        assert_eq!(before, ["52:54:00:0f:42:3f", "52:54:00:1f:42:3f", "52:54:00:2f:42:3f"]);

        // One is removed and another added in the same change.
        let old = vm.settings.networks.clone();
        vm.settings.networks.remove(0);
        vm.settings.networks.push(Card { slot: None, mac: None, hardware_address: None, seat: None, model: None, network: Network::default() });
        vm.settings.number_cards(&old);
        let after = macs(&vm);
        assert_eq!(after[..2], before[1..]);
        assert!(!before.contains(&after[2]));

        // Even replacing all of them there are enough slots.
        let new = Card { slot: None, mac: None, hardware_address: None, seat: None, model: None, network: Network::default() };
        let mut s = Settings { networks: vec![new.clone(); MAX_CARDS], ..settings() };
        s.number_cards(&[]);
        let old = std::mem::replace(&mut s.networks, vec![new.clone(); MAX_CARDS]);
        s.number_cards(&old);
        s.validate().unwrap();
        assert_eq!(s.networks, old, "the same cards, sent without their slots");
        s.networks = vec![new.clone(); MAX_CARDS - 1];
        s.number_cards(&old);
        assert!(s.networks.iter().all(|c| c.slot.is_some() && old.iter().all(|o| o.slot != c.slot)));
        s.networks.resize(MAX_CARDS + 1, new);
        assert!(s.validate().is_err(), "too many");
        assert!(with(r#""networks":[{"mode":"user","slot":1},{"mode":"user","slot":1}]"#).unwrap().validate().is_err());
        assert!(with(r#""networks":[{"mode":"user","slot":16}]"#).unwrap().validate().is_err());
    }

    #[test]
    fn a_new_machine_runs_no_others_inside_unless_it_is_asked_for() {
        let of = |nested: Option<bool>| Settings { nested, ..serde_json::from_str(r#"{"name":"a","cores":1,"memory_mib":64}"#).unwrap() };
        let settled = |new: Option<bool>, before: Option<Option<bool>>| {
            let mut s = of(new);
            s.settle_nested(before.map(of).as_ref());
            (s.nested, s.nests())
        };
        assert_eq!([settled(None, None), settled(Some(false), None), settled(Some(true), None)], [(Some(false), false), (Some(false), false), (Some(true), true)]);
        // Those that there were go on as they were, also if somebody saves them without touching it.
        assert_eq!([settled(None, Some(None)), settled(Some(true), Some(None)), settled(Some(false), Some(None))], [(None, true), (None, true), (Some(false), false)]);
        assert_eq!([settled(None, Some(Some(false))), settled(Some(true), Some(Some(false)))], [(Some(false), false), (Some(true), true)]);
    }

    #[test]
    fn only_new_machines_have_the_processor_that_all_the_nodes_share() {
        let of = |p: Option<&str>| Settings { processor: p.map(String::from), ..serde_json::from_str(r#"{"name":"a","cores":1,"memory_mib":64}"#).unwrap() };
        let settled = |new: Option<&str>, before: Option<Option<&str>>| {
            let mut s = of(new);
            s.settle_processor(before.map(of).as_ref());
            (s.processor.clone(), s.processor().to_string())
        };
        let is = |written: Option<&str>, has: &str| (written.map(String::from), has.to_string());
        assert_eq!([settled(None, None), settled(Some("node"), None), settled(Some("icelake"), None)], [is(Some("shared"), "shared"), is(Some("node"), "node"), is(Some("icelake"), "icelake")]);
        // Those that there were go on as they were, also if somebody saves them without touching it.
        assert_eq!([settled(None, Some(None)), settled(Some("node"), Some(None)), settled(Some("shared"), Some(None))], [is(None, "node"), is(None, "node"), is(Some("shared"), "shared")]);
        assert_eq!([settled(None, Some(Some("shared"))), settled(Some("node"), Some(Some("shared")))], [is(Some("shared"), "shared"), is(Some("node"), "node")]);
        assert!(of(Some("epyc-rome")).validate().is_ok() && of(Some("max,enforce")).validate().is_err());
        let mut arm = Settings { arch: Some(Arch::Aarch64), ..of(None) };
        arm.settle_processor(None);
        assert_eq!(arm.processor, None);
    }

    /// What a version from before this wrote, letter by letter.
    #[test]
    fn a_file_from_before_the_levels_is_read_the_same() {
        let old = r#"{"id":100,"settings":{"name":"web","cores":2,"memory_mib":1024,"iso":null,"firmware":"bios","boot":"disk","secure_boot":false,"tpm":false,"networks":[],"autostart":null},"disks":[],"later":{"now":{"nested":false}}}"#;
        let vm: Vm = serde_json::from_str(old).unwrap();
        assert_eq!((vm.settings.processor.clone(), vm.settings.processor(), vm.settings.nests()), (None, "node", false));
        let again = serde_json::to_string(&vm).unwrap();
        assert!(!again.contains("processor"), "{again}");
        let args = crate::qemu::processor("max", vm.settings.nests(), &[]);
        assert_eq!(args, "max,vmx=off,svm=off");
        // With a level, it goes beside what that version reads.
        let mut new = vm.clone();
        new.settings.processor = Some("shared".into());
        let v = serde_json::to_value(&new).unwrap();
        assert!(v["settings"].get("processor").is_none() && v["later"]["now"]["processor"] == "shared", "{v}");
        assert!(serde_json::from_value::<Vm>(v).unwrap().settings == new.settings);
    }

    #[test]
    fn a_new_machine_has_what_it_is_made_with_on_the_root_bus() {
        let new = |disks: usize, cards: usize| {
            let mut vm: Vm = serde_json::from_str(r#"{"id":100,"disks":[],"settings":{"name":"a","cores":1,"memory_mib":64,"networks":[]}}"#).unwrap();
            vm.disks = vec![Disk { size_gib: 1, ..Disk::default() }; disks];
            vm.settings.networks = vec![Card { slot: None, mac: None, hardware_address: None, seat: None, model: None, network: Network::default() }; cards];
            vm.settings.number_cards(&[]);
            vm.seat_new();
            vm
        };
        let seats = |vm: &Vm| (vm.disks.iter().map(|d| d.seat).collect::<Vec<_>>(), vm.settings.networks.iter().map(|c| c.seat).collect::<Vec<_>>());
        let at = |n: &[u8]| n.iter().map(|n| Some(Seat::Fixed(*n))).collect::<Vec<_>>();
        assert_eq!(seats(&new(3, 2)), (at(&[3, 5, 6]), at(&[4, 0x10])));
        assert_eq!(new(3, 2).ports(), FEW_PORTS, "all of them empty");
        for (disks, cards) in [(1, 1), (6, 1), (16, 1), (16, 16)] {
            let vm = new(disks, cards);
            let (d, c) = seats(&vm);
            let all: Vec<_> = d.into_iter().chain(c).collect();
            // Those of the ports and of the rest of the devices are of others.
            let good = |s: &Option<Seat>| matches!(s, Some(Seat::Fixed(3..=8 | 0x10..=0x1e))) || Seat::is_port(*s);
            assert!(all.iter().all(good) && (0..all.len()).all(|i| !all[..i].contains(&all[i])), "{all:?}");
            assert_eq!(all.iter().filter(|s| Seat::is_port(**s)).count(), (disks + cards).saturating_sub(21));
        }
        // What comes later goes to a port, and what goes leaves its place to the next one that needs it there.
        let mut vm = new(6, 1);
        let mut more = vm.settings.clone();
        more.networks.push(Card { slot: Some(1), mac: None, hardware_address: None, seat: None, model: None, network: Network::default() });
        vm.seat_cards(&mut more).unwrap();
        assert_eq!((more.networks[0].seat, more.networks[1].seat), (Some(Seat::Fixed(4)), Some(Seat::Port(0))));
        vm.change_bus(0, Bus::Sata).unwrap();
        vm.change_bus(0, Bus::Virtio).unwrap();
        assert_eq!(vm.disks[0].seat, Some(Seat::Fixed(3)));
        assert!(!vm.settle_seats());
        // One that comes from ports stays in them.
        let mut vm = new(2, 1);
        (vm.shape, vm.disks[0].seat, vm.disks[1].seat, vm.settings.networks[0].seat) = (None, None, None, None);
        vm.seat_in_ports().unwrap();
        assert_eq!(seats(&vm), (vec![Some(Seat::Fixed(3)), Some(Seat::Port(0))], vec![Some(Seat::Port(1))]));
    }

    #[test]
    fn a_controller_of_another_platform_is_only_for_who_brought_it() {
        for (was, bus) in [("ParaVirtualSCSIController", Bus::Pvscsi), ("VirtualSCSI", Bus::Pvscsi), ("pvscsi", Bus::Pvscsi), ("VirtualLsiLogicSASController", Bus::Sata), ("lsilogicsas", Bus::Sata),
            ("VirtualLsiLogicController", Bus::Sata), ("lsi", Bus::Sata), ("lsilogic", Bus::Sata), ("megasas", Bus::Sata), ("VirtualBusLogicController", Bus::Sata), ("VirtualNVMEController", Bus::Sata), ("virtio-scsi-single", Bus::Sata), ("", Bus::Sata)]
        {
            assert_eq!(Bus::brought(was), bus, "{was}");
        }
        let mut two = [Bus::Pvscsi; 2];
        startable(&mut two, false);
        assert_eq!(two, [Bus::Pvscsi; 2]);
        startable(&mut two, true);
        assert_eq!(two, [Bus::Sata, Bus::Pvscsi]);

        let mut vm: Vm = serde_json::from_str(r#"{"id":100,"disks":[{"size_gib":1,"bus":"pvscsi"},{"size_gib":1}],"settings":{"name":"a","cores":1,"memory_mib":64,"networks":[{"mode":"user"}]}}"#).unwrap();
        vm.seat_new();
        let seat = |vm: &Vm, i: usize| vm.disks[i].seat;
        assert_eq!((seat(&vm, 0), seat(&vm, 1), vm.settings.networks[0].seat), (Some(Seat::Fixed(3)), Some(Seat::Fixed(5)), Some(Seat::Fixed(4))));
        let mut other: Vm = serde_json::from_str(r#"{"id":101,"disks":[{"size_gib":1}],"settings":{"name":"b","cores":1,"memory_mib":64}}"#).unwrap();
        assert!(other.change_bus(0, Bus::Pvscsi).unwrap_err().message.contains("only for the disks that a machine brings"));
        vm.change_bus(0, Bus::Virtio).unwrap();
        assert_eq!((vm.controllers.as_slice(), seat(&vm, 0)), ([Bus::Pvscsi].as_slice(), Some(Seat::Fixed(3))));
        // It is known also after it is written down and read.
        let mut vm: Vm = serde_json::from_str(&serde_json::to_string(&vm).unwrap()).unwrap();
        vm.change_bus(0, Bus::Pvscsi).unwrap();
        assert!(matches!(seat(&vm, 0), Some(Seat::Fixed(n)) if n != 4 && n != 5));
        vm.settings.firmware = Firmware::Uefi;
        vm.change_bus(0, Bus::Sata).unwrap();
        assert!(vm.change_bus(0, Bus::Pvscsi).unwrap_err().message.contains("UEFI"));
        vm.change_bus(1, Bus::Pvscsi).unwrap();
        assert!(Bus::Pvscsi.check_new().is_err() && Arch::Aarch64.check_bus(Bus::Pvscsi).is_err());
    }

    #[test]
    fn a_card_that_is_not_virtio_is_always_on_the_root_bus() {
        let emulated = |slot| Card { slot, mac: None, hardware_address: None, seat: None, model: Some(CardModel::E1000), network: Network::default() };
        let mut vm: Vm = serde_json::from_str(r#"{"id":100,"disks":[{"size_gib":1},{"size_gib":1}],"settings":{"name":"a","cores":1,"memory_mib":64,"networks":[{"mode":"user"}]}}"#).unwrap();
        vm.settings.networks.push(emulated(None));
        vm.settings.number_cards(&[]);
        vm.seat_new();
        let seats = |s: &Settings| s.networks.iter().map(|c| c.seat).collect::<Vec<_>>();
        assert_eq!(seats(&vm.settings), [Some(Seat::Fixed(4)), Some(Seat::Fixed(0x10))]);
        let save = |vm: &Vm, s: &mut Settings| { s.number_cards(&vm.settings.networks); vm.seat_cards(s).unwrap(); };
        // One of each that come later: only VirtIO goes to a port.
        let mut more = vm.settings.clone();
        more.networks.extend([emulated(None), Card { model: Some(CardModel::Virtio), ..emulated(None) }]);
        save(&vm, &mut more);
        assert_eq!(seats(&more)[2..], [Some(Seat::Fixed(0x11)), Some(Seat::Port(0))]);
        assert_eq!(more.networks.iter().map(|c| c.model).collect::<Vec<_>>(), [None, Some(CardModel::E1000), Some(CardModel::E1000), None], "the usual one is not written");
        // The one of the port changes at its next start, and each has its place, also once written and read.
        vm.settings = more.clone();
        let mut next = more.clone();
        (next.networks[3].model, next.networks[0].model) = (Some(CardModel::E1000), Some(CardModel::E1000));
        save(&vm, &mut next);
        assert_eq!((seats(&next)[0], seats(&next)[3]), (Some(Seat::Fixed(4)), Some(Seat::Fixed(0x12))));
        vm.next = Some(next.clone());
        let again: Vm = serde_json::from_slice(&serde_json::to_vec(&vm).unwrap()).unwrap();
        assert_eq!((&again.settings, &again.next), (&vm.settings, &vm.next));
        // Saved again without a word of it, it is as it was now.
        let mut quiet = next.clone();
        quiet.networks.iter_mut().for_each(|c| c.model = None);
        save(&vm, &mut quiet);
        assert_eq!(quiet, more);
        save(&vm, &mut next);
        assert_eq!(vm.next.as_ref(), Some(&next), "the place that it was going to have");
        // Back to VirtIO it stays where it is: its system sees another card, but not another place.
        (vm.settings, vm.next) = (next, None);
        let mut back = vm.settings.clone();
        back.networks[3].model = Some(CardModel::Virtio);
        save(&vm, &mut back);
        assert_eq!((back.networks[3].model, back.networks[3].seat), (None, Some(Seat::Fixed(0x12))));
        // With everything taken, it is said.
        vm.disks = (3..=0x1e).map(|n| Disk { size_gib: 1, seat: Some(Seat::Fixed(n)), ..Disk::default() }).collect();
        let mut full = vm.settings.clone();
        full.networks.push(emulated(None));
        full.number_cards(&vm.settings.networks);
        assert!(vm.seat_cards(&mut full).unwrap_err().message.contains("no place left"));
        let arm = Settings { arch: Some(Arch::Aarch64), firmware: Firmware::Uefi, networks: vec![emulated(Some(0))], ..settings() };
        assert!(arm.validate().unwrap_err().message.contains("only have VirtIO"));
        // An earlier version refuses the machine, instead of starting it with another card.
        vm.disks.clear();
        let old = serde_json::from_slice::<published::Vm>(&serde_json::to_vec(&vm).unwrap()).unwrap_err().to_string();
        assert!(old.contains("unknown field `model`"), "{old}");
    }

    #[test]
    fn what_goes_leaves_the_rest_where_it_was() {
        let mut vm: Vm = serde_json::from_str(r#"{"id":100,"disks":[{"size_gib":1},{"size_gib":1,"bus":"sata"},{"size_gib":1}],
            "settings":{"name":"a","cores":1,"memory_mib":64,"networks":[{"slot":0,"mode":"user"},{"slot":1,"mode":"user"}]}}"#).unwrap();
        // As QEMU was doing it: the disks, and then the first card. The others have the place of their slot.
        assert!(vm.settle_seats() && !vm.settle_seats());
        assert_eq!(vm.disks.iter().map(|d| d.seat).collect::<Vec<_>>(), [Some(Seat::Fixed(3)), None, Some(Seat::Fixed(4))]);
        assert_eq!(vm.settings.networks.iter().map(|c| c.seat).collect::<Vec<_>>(), [Some(Seat::Fixed(5)), None]);

        vm.fix_numbers();
        let disk = vm.disks.remove(1);
        assert_eq!((vm.number(1), vm.position(2).unwrap(), vm.free_number(Bus::Virtio).unwrap()), (2, 1, 1));
        assert!(vm.position(1).is_err());
        vm.detached.push(Detached { disk: disk.clone(), since: 0 });
        assert_eq!(vm.free_number(Bus::Virtio).unwrap(), 3, "a detached one keeps its number");
        vm.detached.clear();
        assert_eq!((vm.insert_disk(disk), vm.number(2)), (1, 2));

        // Connected in another way, a disk keeps its number and nothing else moves.
        let mut other = vm.clone();
        other.change_bus(1, Bus::Virtio).unwrap();
        assert_eq!((other.number(1), other.disks[1].seat), (1, Some(Seat::Port(0))));
        other.change_bus(0, Bus::Sata).unwrap();
        assert_eq!((other.disks[0].seat, other.disks[2].seat, other.settings.networks[0].seat), (None, vm.disks[2].seat, vm.settings.networks[0].seat));
        other.change_bus(0, Bus::Virtio).unwrap();
        assert_eq!(other.disks[0].seat, Some(Seat::Port(1)), "like the other one");
        other.change_bus(1, Bus::Sata).unwrap();
        assert_eq!(other.disks[1], vm.disks[1], "as it was");
        other.change_bus(0, Bus::Sata).unwrap();
        // Nor where a card is that was taken away for a while.
        other.isolated = Some(vec![Card { slot: Some(0), mac: None, hardware_address: None, seat: Some(Seat::Fixed(3)), model: None, network: Network::default() }]);
        other.change_bus(0, Bus::Virtio).unwrap();
        assert_eq!(other.disks[0].seat, Some(Seat::Fixed(6)));
        other.disks[2].number = Some(5);
        assert!(other.change_bus(2, Bus::Sata).unwrap_err().message.contains("this one is disk 5") && other.disks[2].bus == Bus::Virtio);
        other.next = Some(Settings { arch: Some(Arch::Aarch64), ..other.settings.clone() });
        assert!(other.change_bus(0, Bus::Sata).unwrap_err().message.contains("wait for its next start"));

        // New cards go to ports, each one to its own, and what a request says of them does not count.
        let mut new = vm.settings.clone();
        new.networks[0].seat = Some(Seat::Port(9));
        new.networks.push(Card { slot: Some(2), mac: None, hardware_address: None, seat: Some(Seat::Fixed(1)), model: None, network: Network::default() });
        new.networks.push(Card { slot: Some(3), mac: None, hardware_address: None, seat: None, model: None, network: Network::default() });
        vm.seat_cards(&mut new).unwrap();
        assert_eq!(new.networks.iter().map(|c| c.seat).collect::<Vec<_>>(), [Some(Seat::Fixed(5)), None, Some(Seat::Port(0)), Some(Seat::Port(1))]);
        // Also those that wait for the next start.
        vm.next = Some(new);
        assert_eq!(vm.free_port(), Some(Seat::Port(2)));
        // Few places while two are left, also counting what waits; the most from then on, or if it already had them.
        let ports = |f: &dyn Fn(&mut Vm)| { let mut v = vm.clone(); (v.shape, v.devices) = (None, vec![]); f(&mut v); v.ports() };
        let had = |n| move |v: &mut Vm| v.shape = Some(Shape::new(n));
        assert_eq!((ports(&|_| ()), ports(&had(FEW_PORTS)), ports(&had(PORTS))), (FEW_PORTS, FEW_PORTS, PORTS));
        assert_eq!(ports(&|v| v.disks[0].seat = Some(Seat::Port(2))), PORTS);
        let card = crate::devices::Held { slot: 11, device: "usb:0951:1666:serial:X".parse().unwrap(), name: "x".into(), what: "x".into(), optional: false };
        assert_eq!(ports(&|v| v.devices = vec![card.clone()]), PORTS);
        // Written and read again, it is the same, also inside what one node asks another.
        #[derive(Serialize, Deserialize)]
        #[serde(tag = "ask")]
        enum Asked {
            Vm { vm: Vm },
        }
        let Asked::Vm { vm: mut again } = serde_json::from_str(&serde_json::to_string(&Asked::Vm { vm: vm.clone() }).unwrap()).unwrap();
        again.fix_numbers();
        assert_eq!((again.disks, again.next), (vm.disks, vm.next));
    }
}
