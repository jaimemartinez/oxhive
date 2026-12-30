// Own
//! The programs that the cards have for the firmware, with which it starts from the network. They are of others and are installed apart: here it is only said where each one is, and the bus of PCI reads it.
use oxhive_engine_base::Options;
use std::path::{Path, PathBuf};

/// The usual one of each card. The 82576 and the 21143 have none.
const USUAL: &[(&str, &str)] = &[
    ("e1000", "efi-e1000.rom"),
    ("e1000e", "efi-e1000e.rom"),
    ("eepro100", "pxe-eepro100.rom"),
    ("ne2k_pci", "efi-ne2k_pci.rom"),
    ("pcnet", "efi-pcnet.rom"),
    ("rtl8139", "efi-rtl8139.rom"),
    ("virtio-net-pci", "efi-virtio.rom"),
    ("vmxnet3", "efi-vmxnet3.rom"),
];

/// Where they are looked for, in order: `-L`, what is beside this program, and where Debian has those of the network.
pub struct Folders(Vec<PathBuf>);

impl Folders {
    pub fn new(said: Vec<String>) -> Folders {
        let beside = std::env::current_exe().ok().and_then(|me| Some(me.parent()?.parent()?.join("share/qemu")));
        Folders(said.into_iter().map(PathBuf::from).chain(beside).chain([PathBuf::from("/usr/lib/ipxe/qemu")]).collect())
    }
    fn find(&self, name: &str) -> Option<String> {
        // Whole, because one without a folder is looked for in others.
        let at = self.0.iter().map(|f| f.join(name)).find(|p| p.is_file())?;
        std::path::absolute(at).ok()?.into_os_string().into_string().ok()
    }
    /// Says to a device where its file is. One whose usual file is not installed begins without it, and that is said; one that was asked for and is not here is left as it was, for whoever reads it.
    pub fn tell(&self, kind: &str, options: &mut Options) {
        let file = |k: &str| k == "romfile";
        if let Some((_, name)) = options.0.iter_mut().rev().find(|(k, _)| file(k)) {
            if !name.is_empty() && Path::new(name.as_str()).components().count() == 1
                && let Some(at) = self.find(name)
            {
                *name = at;
            }
            return;
        }
        let Some((_, usual)) = USUAL.iter().find(|(k, _)| *k == kind) else { return };
        let at = self.find(usual).unwrap_or_else(|| {
            eprintln!("{kind}: {usual} is not installed, so it cannot start from the network");
            String::new()
        });
        options.0.push(("romfile".into(), at));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_of_each_card() {
        let at = tempfile::tempdir().unwrap();
        let of = |name: &str| at.path().join(name).to_str().unwrap().to_string();
        std::fs::write(of("efi-e1000.rom"), [1]).unwrap();
        std::fs::write(of("mine.rom"), [1]).unwrap();
        let folders = Folders(vec!["/nowhere".into(), at.path().into()]);
        let told = |kind: &str, given: &[(&str, &str)]| {
            let mut o = Options(given.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect());
            folders.tell(kind, &mut o);
            o.text("romfile").map(String::from)
        };
        assert_eq!(told("e1000", &[]), Some(of("efi-e1000.rom")));
        assert_eq!(told("e1000", &[("romfile", "")]), Some(String::new()));
        assert_eq!(told("e1000", &[("romfile", "mine.rom")]), Some(of("mine.rom")));
        assert_eq!(told("e1000", &[("romfile", "/x/y")]), Some("/x/y".into()));
        assert_eq!(told("e1000", &[("romfile", "none.rom")]), Some("none.rom".into()));
        assert_eq!((told("rtl8139", &[]), told("igb", &[])), (Some(String::new()), None));
    }
}
