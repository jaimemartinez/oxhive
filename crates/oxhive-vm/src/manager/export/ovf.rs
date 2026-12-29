//! The description of a machine in the open format (OVF 1.1, DSP0243), and what it cannot say.

use crate::model::{Arch, Bus, Card, Firmware, Network, Seat, System, Vm};
use std::fmt::Write;

/// What only we understand goes under this name, and the others may skip it.
pub const OWN: &str = "urn:oxhive:machine:1";

/// The file of a disk in the archive.
pub struct Part {
    pub file: String,
    pub size: u64,
    pub capacity: u64,
}

fn esc(s: &str) -> String {
    s.chars().fold(String::new(), |mut o, c| {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            c => o.push(c),
        }
        o
    })
}

/// A piece of hardware. The standard wants its fields in alphabetical order.
fn item(out: &mut String, fields: &[(&str, &str)], more: &str) {
    debug_assert!(fields.is_sorted_by(|a, b| a.0 < b.0));
    out.push_str("      <Item>\n");
    for (k, v) in fields {
        let _ = writeln!(out, "        <rasd:{k}>{}</rasd:{k}>", esc(v));
    }
    out.push_str(more);
    out.push_str("      </Item>\n");
}

fn network(n: &Network) -> String {
    match n {
        Network::User { .. } => "NAT".into(),
        Network::Bridge { bridge, .. } => bridge.clone(),
        Network::Named { network, .. } => network.clone(),
    }
}

pub fn describe(vm: &Vm, parts: &[Part]) -> String {
    let s = &vm.settings;
    let name = esc(&s.name);
    let windows = s.system == System::Windows;
    let mut o = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    let _ = write!(
        o,
        "<Envelope xmlns=\"http://schemas.dmtf.org/ovf/envelope/1\" xmlns:ovf=\"http://schemas.dmtf.org/ovf/envelope/1\" \
         xmlns:rasd=\"http://schemas.dmtf.org/wbem/wscim/1/cim-schema/2/CIM_ResourceAllocationSettingData\" \
         xmlns:vssd=\"http://schemas.dmtf.org/wbem/wscim/1/cim-schema/2/CIM_VirtualSystemSettingData\" \
         xmlns:vmw=\"http://www.vmware.com/schema/ovf\" xmlns:oxhive=\"{OWN}\">\n  <References>\n"
    );
    for (i, p) in parts.iter().enumerate() {
        let _ = writeln!(o, "    <File ovf:href=\"{}\" ovf:id=\"file{}\" ovf:size=\"{}\"/>", esc(&p.file), i + 1, p.size);
    }
    o.push_str("  </References>\n  <DiskSection>\n    <Info>Its disks</Info>\n");
    for (i, p) in parts.iter().enumerate() {
        let n = i + 1;
        let _ = writeln!(
            o,
            "    <Disk ovf:capacity=\"{}\" ovf:capacityAllocationUnits=\"byte\" ovf:diskId=\"disk{n}\" ovf:fileRef=\"file{n}\" \
             ovf:format=\"http://www.vmware.com/interfaces/specifications/vmdk.html#streamOptimized\"/>",
            p.capacity
        );
    }
    o.push_str("  </DiskSection>\n  <NetworkSection>\n    <Info>The networks that it was connected to</Info>\n");
    let mut networks: Vec<String> = s.networks.iter().map(|c| network(&c.network)).collect();
    let cards = networks.clone();
    networks.sort();
    networks.dedup();
    for n in &networks {
        let _ = writeln!(o, "    <Network ovf:name=\"{0}\">\n      <Description>The network {0}</Description>\n    </Network>", esc(n));
    }
    // What VMware calls Windows 10 and its servers; it has no number of its own in this version.
    let (number, kind, text) = if windows { (1, "windows9_64Guest", "Windows (64-bit)") } else { (102, "otherGuest64", "Other (64-bit)") };
    let _ = write!(
        o,
        "  </NetworkSection>\n  <VirtualSystem ovf:id=\"{name}\">\n    <Info>A virtual machine</Info>\n    <Name>{name}</Name>\n    \
         <OperatingSystemSection ovf:id=\"{number}\" vmw:osType=\"{kind}\">\n      <Info>The system that it carries</Info>\n      <Description>{text}</Description>\n    </OperatingSystemSection>\n    \
         <VirtualHardwareSection>\n      <Info>What it needs</Info>\n      <System>\n        <vssd:ElementName>Virtual Hardware Family</vssd:ElementName>\n        \
         <vssd:InstanceID>0</vssd:InstanceID>\n        <vssd:VirtualSystemIdentifier>{name}</vssd:VirtualSystemIdentifier>\n        <vssd:VirtualSystemType>vmx-13</vssd:VirtualSystemType>\n      </System>\n"
    );
    let (cores, memory) = (s.cores.to_string(), s.memory_mib.next_multiple_of(4).to_string());
    // One processor with several cores: some Windows only use two processors.
    item(&mut o, &[("AllocationUnits", "hertz * 10^6"), ("Description", "Number of virtual CPUs"), ("ElementName", &format!("{cores} virtual CPU(s)")), ("InstanceID", "1"), ("ResourceType", "3"), ("VirtualQuantity", &cores)],
        &format!("        <vmw:CoresPerSocket ovf:required=\"false\">{cores}</vmw:CoresPerSocket>\n"));
    item(&mut o, &[("AllocationUnits", "byte * 2^20"), ("Description", "Memory size"), ("ElementName", &format!("{memory} MB of memory")), ("InstanceID", "2"), ("ResourceType", "4"), ("VirtualQuantity", &memory)], "");
    // Nobody else has a VirtIO disk that all of them understand. One with a controller that VMware has goes with it.
    let kind = |i: usize| vm.disks.get(i).map(|d| d.bus).filter(|b| b.is_scsi()).unwrap_or(Bus::Sata);
    let mut last = 2;
    let mut number = || {
        last += 1;
        last.to_string()
    };
    let mut controllers = vec![];
    for (bus, name, what) in [(Bus::Sata, "SATA controller", "vmware.sata.ahci"), (Bus::Pvscsi, "PVSCSI controller", "VirtualSCSI")] {
        // An earlier version of ours looks for the first one, disks or not.
        if bus == Bus::Sata || (0..parts.len()).any(|i| kind(i) == bus) {
            let (id, address) = (number(), controllers.iter().filter(|c: &&(Bus, String)| c.0.is_scsi()).count().to_string());
            item(&mut o, &[("Address", &address), ("Description", name), ("ElementName", &format!("{name} {address}")), ("InstanceID", &id), ("ResourceSubType", what), ("ResourceType", if bus == Bus::Sata { "20" } else { "6" })], "");
            controllers.push((bus, id));
        }
    }
    for i in 0..parts.len() {
        let parent = controllers.iter().find(|c| c.0 == kind(i)).map_or("3", |c| c.1.as_str());
        let place = (0..i).filter(|k| kind(*k) == kind(i)).count().to_string();
        item(&mut o, &[("AddressOnParent", &place), ("ElementName", &format!("Hard disk {}", i + 1)), ("HostResource", &format!("ovf:/disk/disk{}", i + 1)), ("InstanceID", &number()), ("Parent", parent), ("ResourceType", "17")], "");
    }
    let card = if windows { "E1000e" } else { "E1000" };
    for (i, n) in cards.iter().enumerate() {
        item(&mut o, &[("AddressOnParent", &(7 + i).to_string()), ("AutomaticAllocation", "true"), ("Connection", n), ("Description", &format!("{card} network card on {n}")), ("ElementName", &format!("Network card {}", i + 1)),
            ("InstanceID", &number()), ("ResourceSubType", card), ("ResourceType", "10")], "");
    }
    if s.firmware == Firmware::Uefi {
        o.push_str("      <vmw:Config ovf:required=\"false\" vmw:key=\"firmware\" vmw:value=\"efi\"/>\n");
        let _ = writeln!(o, "      <vmw:Config ovf:required=\"false\" vmw:key=\"bootOptions.efiSecureBootEnabled\" vmw:value=\"{}\"/>", s.secure_boot);
    }
    o.push_str("    </VirtualHardwareSection>\n    <oxhive:MachineSection ovf:required=\"false\">\n      <Info>For another Oxhive</Info>\n");
    // An earlier version only knows the first one, and only these two words.
    let bus = if vm.disks.iter().any(|d| d.bus != Bus::Virtio) { "sata" } else { "virtio" };
    let buses = vm.disks.iter().filter_map(|d| serde_json::to_value(d.bus).ok()?.as_str().map(String::from)).collect::<Vec<_>>().join(" ");
    let arch = match s.arch() { Arch::X86_64 => "x86_64", Arch::Aarch64 => "aarch64", Arch::Arm => "arm" };
    for (k, v) in [("arch", arch), ("bus", bus), ("buses", &buses), ("system", if windows { "windows" } else { "other" }), ("secure_boot", if s.secure_boot { "true" } else { "false" }), ("tpm", if s.tpm { "true" } else { "false" }), ("ports", if s.networks.iter().any(|c| Seat::is_port(c.seat)) { "true" } else { "false" }), ("card", s.networks.first().map(Card::kind).unwrap_or_default().device().trim_end_matches("-net-pci")), ("os", s.os.as_deref().unwrap_or_default())].into_iter().filter(|(_, v)| !v.is_empty()) {
        let _ = writeln!(o, "      <oxhive:Setting oxhive:key=\"{k}\" oxhive:value=\"{v}\"/>");
    }
    o.push_str("    </oxhive:MachineSection>\n  </VirtualSystem>\n</Envelope>\n");
    o
}

/// What stays behind, for a person to know before. First what an archive with the machine does not
/// carry, and then what its disks alone do not.
pub fn left_behind(vm: &Vm, running: bool, snapshots: bool) -> (Vec<String>, Vec<String>) {
    let s = &vm.settings;
    let (mut both, mut ova) = (vec![], vec![]);
    let windows = s.system == System::Windows;
    if s.tpm {
        both.push("The TPM does not travel, and nothing that it guards opens without it. If the system uses BitLocker, have its recovery key at hand or suspend it before exporting; a PIN of Windows Hello has to be set again".to_string());
    }
    if s.firmware == Firmware::Uefi {
        both.push("The memory of the firmware (UEFI) does not travel: its list of systems to boot and any key of your own for Secure Boot. Most systems start without it; if this one does not, choose its boot file by hand once in the firmware of the new machine".into());
    }
    if running {
        both.push("The machine is running: its disks are taken as they are at one instant, with its files at rest only if its guest agent answers. For a copy without doubts, shut it down first".into());
    }
    if snapshots {
        both.push("Its snapshots are not included, only its disks as they are now".into());
    }
    if !vm.detached.is_empty() {
        both.push("Its detached disks are not included: attach them first if they are wanted".into());
    }
    if s.nested == Some(true) {
        both.push("That it can run virtual machines inside is not included: turn it on again where it is imported".into());
    }
    if s.folders.is_some() {
        both.push("The folders of this node that it sees do not travel, nor what is in them. If its system mounts them when it starts, take that out before: some wait for them".into());
    }
    if !vm.devices.is_empty() {
        let names: Vec<_> = vm.devices.iter().map(|d| d.name.as_str()).collect();
        both.push(format!("The devices of this node that it was given do not travel: {}", names.join(", ")));
    }
    if vm.guest.is_some() {
        both.push("The initial configuration that Oxhive gave to the system is not included. What it already did inside stays".into());
    }
    if s.arch().is_arm() {
        ova.push("It is for ARM processors. The format does not say so to others, and it only starts where there is one".into());
    }
    if vm.disks.iter().any(|d| d.bus == Bus::Virtio) {
        ova.push(if windows {
            "Its disks are VirtIO here and will be SATA there. Windows only starts if it already loads the driver for SATA: if it stops with INACCESSIBLE_BOOT_DEVICE, start it once in safe mode".into()
        } else {
            "Its disks are VirtIO here and will be SATA there. Most systems find them; one that names its disks as /dev/vda, or keeps only the drivers that it uses for starting, has to be corrected before".into()
        });
    }
    if !s.networks.is_empty() {
        ova.push("Its network cards will be Intel ones with new addresses and perhaps another name inside. A fixed address given by its MAC, or by the name of the card, has to be set again".into());
    }
    if s.firmware == Firmware::Uefi {
        ova.push("VirtualBox does not read that it starts with UEFI: turn on EFI in its settings before starting it there".into());
    }
    if s.secure_boot {
        ova.push("Only VMware and Oxhive read that it uses Secure Boot; elsewhere it has to be turned on by hand".into());
    }
    if s.iso.is_some() {
        ova.push("The disc in its drive is not included".into());
    }
    ova.splice(0..0, both.iter().cloned());
    both.push("Only the disks: its processors, memory, firmware and network cards have to be set by hand where they are used".into());
    (ova, both)
}

#[cfg(test)]
mod tests {
    use super::*;
    use roxmltree::{Document, Node};
    use serde_json::json;

    pub fn machine() -> Vm {
        serde_json::from_value(json!({ "id": 100, "settings": { "name": "web-1", "cores": 3, "memory_mib": 1022, "firmware": "uefi", "secure_boot": true, "tpm": true, "iso": "x.iso", "system": "windows",
            "networks": [{ "mode": "user" }, { "mode": "named", "network": "lan" }, { "mode": "user" }] }, "disks": [{ "size_gib": 1 }, { "size_gib": 2, "bus": "sata" }] })).unwrap()
    }

    #[test]
    fn a_disk_goes_with_the_controller_that_vmware_has() {
        let mut vm = machine();
        vm.disks = [Bus::Pvscsi, Bus::Virtio, Bus::Sata, Bus::Pvscsi].map(|bus| crate::model::Disk { size_gib: 1, bus, ..Default::default() }).into();
        let parts: Vec<Part> = (0..4).map(|i| Part { file: format!("{i}.vmdk"), size: 1, capacity: 1 << 30 }).collect();
        let xml = describe(&vm, &parts);
        let doc = Document::parse(&xml).unwrap();
        let get = |n: Node, k: &str| n.children().find(|c| c.tag_name().name() == k).and_then(|c| c.text()).map(String::from);
        let items: Vec<_> = doc.descendants().filter(|n| n.tag_name().name() == "Item").collect();
        let of = |disk: &Node| items.iter().find(|n| get(**n, "InstanceID") == get(*disk, "Parent")).and_then(|n| get(*n, "ResourceSubType")).unwrap();
        let disks: Vec<_> = items.iter().filter(|n| get(**n, "ResourceType").as_deref() == Some("17")).map(|n| (of(n), get(*n, "AddressOnParent").unwrap())).collect();
        assert_eq!(disks.iter().map(|d| (d.0.as_str(), d.1.as_str())).collect::<Vec<_>>(), [("VirtualSCSI", "0"), ("vmware.sata.ahci", "0"), ("vmware.sata.ahci", "1"), ("VirtualSCSI", "1")]);
        assert!(xml.contains("oxhive:key=\"buses\" oxhive:value=\"pvscsi virtio sata pvscsi\"") && xml.contains("oxhive:key=\"bus\" oxhive:value=\"sata\""));
    }

    /// What the standard asks for with "shall".
    #[test]
    fn keeps_to_the_standard() {
        let parts: Vec<Part> = (1..3).map(|i| Part { file: format!("web-1-disk{i}.vmdk"), size: 1000 * i, capacity: i << 30 }).collect();
        let xml = describe(&machine(), &parts);
        println!("{xml}");
        let doc = Document::parse(&xml).unwrap();
        const OVF: &str = "http://schemas.dmtf.org/ovf/envelope/1";
        let all = |n: &'static str| doc.descendants().filter(move |x| x.tag_name().name() == n && x.tag_name().namespace() == Some(OVF)).collect::<Vec<_>>();
        let root = doc.root_element();
        assert!(root.tag_name().name() == "Envelope" && root.tag_name().namespace() == Some(OVF));
        let order: Vec<_> = root.children().filter(Node::is_element).map(|n| n.tag_name().name()).collect();
        assert_eq!(order, ["References", "DiskSection", "NetworkSection", "VirtualSystem"]);
        // Every section and machine explains itself first.
        for n in ["DiskSection", "NetworkSection", "VirtualSystem", "OperatingSystemSection", "VirtualHardwareSection"].into_iter().flat_map(all).chain(doc.descendants().filter(|n| n.tag_name().name() == "MachineSection")) {
            assert_eq!(n.first_element_child().unwrap().tag_name().name(), "Info");
        }
        let files: Vec<_> = all("File").iter().map(|f| (f.attribute((OVF, "id")).unwrap(), f.attribute((OVF, "href")).unwrap(), f.attribute((OVF, "size")).unwrap())).collect();
        assert_eq!(files, [("file1", "web-1-disk1.vmdk", "1000"), ("file2", "web-1-disk2.vmdk", "2000")]);
        let networks: Vec<_> = all("Network").iter().map(|n| n.attribute((OVF, "name")).unwrap()).collect();
        assert_eq!(networks, ["NAT", "lan"]);
        let (mut ids, mut disks) = (vec![], 0);
        for i in all("Item") {
            let fields: Vec<_> = i.children().filter(|c| c.tag_name().namespace().is_some_and(|n| n.ends_with("CIM_ResourceAllocationSettingData"))).map(|c| (c.tag_name().name(), c.text().unwrap())).collect();
            assert!(fields.is_sorted_by(|a, b| a.0 < b.0), "{fields:?}");
            let get = |k: &str| fields.iter().find(|f| f.0 == k).map(|f| f.1);
            assert!(get("ElementName").is_some() && get("ResourceType").is_some());
            ids.push(get("InstanceID").unwrap());
            assert!(get("Parent").is_none_or(|p| ids.contains(&p)));
            assert!(get("Connection").is_none_or(|c| networks.contains(&c)));
            if let Some(r) = get("HostResource") {
                let id = r.strip_prefix("ovf:/disk/").unwrap();
                assert!(all("Disk").iter().any(|d| d.attribute((OVF, "diskId")) == Some(id)));
                disks += 1;
            }
            // Anything of others inside may be skipped.
            assert!(i.children().filter(|c| c.is_element() && c.tag_name().namespace() == Some("http://www.vmware.com/schema/ovf")).all(|c| c.attribute((OVF, "required")) == Some("false")));
        }
        let count = ids.len();
        ids.sort();
        ids.dedup();
        assert_eq!((ids.len(), disks, count), (count, 2, 8));
        assert!(xml.contains(">1024</rasd:VirtualQuantity>"), "VMware only takes multiples of 4 MB");
    }

    #[test]
    fn names_cannot_break_it() {
        let mut vm = machine();
        vm.settings.name = "a\"/><x>&".into();
        let xml = describe(&vm, &[]);
        let doc = Document::parse(&xml).unwrap();
        assert!(doc.descendants().all(|n| n.tag_name().name() != "x") && doc.descendants().any(|n| n.text() == Some("a\"/><x>&")));
    }

    #[test]
    fn says_what_stays_behind() {
        let has = |list: &[String], what: &str| list.iter().any(|t| t.contains(what));
        let (ova, disks) = left_behind(&machine(), true, true);
        for what in ["TPM", "BitLocker", "firmware (UEFI)", "running", "snapshots", "INACCESSIBLE_BOOT_DEVICE", "new addresses", "VirtualBox", "Secure Boot", "disc in its drive"] {
            assert!(has(&ova, what), "{what}");
        }
        assert!(has(&disks, "TPM") && has(&disks, "by hand") && !has(&disks, "network cards will"));
        let plain: Vm = serde_json::from_value(json!({ "id": 100, "settings": { "name": "a", "cores": 1, "memory_mib": 64, "networks": [] }, "disks": [{ "size_gib": 1, "bus": "sata" }] })).unwrap();
        assert!(left_behind(&plain, false, false).0.is_empty(), "nothing to say of one that travels whole");
    }
}
