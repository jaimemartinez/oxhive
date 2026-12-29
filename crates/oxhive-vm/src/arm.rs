//! What machines for ARM (aarch64) have different: the program that runs them, their firmware and
//! the devices of a computer that never was a PC. A node of another processor translates every
//! instruction, so they are much slower there: see docs/ARM.md.

use crate::model::{Pointer, Settings};
use std::path::{Path, PathBuf};

/// The processor they get when it is translated. The only place that says it. Signing pointers is most
/// of what QEMU 10 spends in calls: without it, SVE and SME, everything we measured goes as fast or
/// faster (tests/real/arm/trial.py). Models of real processors go slower once the system has started.
const TRANSLATED: &str = "max,pauth=off,sve=off,sme=off";

/// Where the first network card always is, whatever other devices there are: its name in the
/// guest comes from here. The rest are where they are in the other machines.
pub const FIRST_CARD: &str = ",addr=0xc";

/// What the node has for them.
#[derive(Clone, Debug, Default)]
pub struct Parts {
    pub system: Option<PathBuf>,
    /// Code and variables template, as large as the flash memory of the machine.
    pub uefi: Option<(PathBuf, PathBuf)>,
}

impl Parts {
    /// `bin`: the folder of QEMU. `share`: the one where packages leave their firmware.
    pub fn find(bin: &Path, share: &Path) -> Self {
        let system = bin.join(format!("qemu-system-aarch64{}", std::env::consts::EXE_SUFFIX));
        let own = ("edk2-aarch64-code.fd", "edk2-arm-vars.fd");
        let uefi = [
            (share.join("AAVMF"), ("AAVMF_CODE.fd", "AAVMF_VARS.fd")),
            // Fedora and its family.
            (share.join("edk2/aarch64"), ("QEMU_EFI-pflash.raw", "vars-template-pflash.raw")),
            // The ones that come with QEMU.
            (bin.join("share"), own),
            (bin.join("../share/qemu"), own),
        ];
        let uefi = uefi.into_iter().map(|(d, (code, vars))| (d.join(code), d.join(vars)));
        Self { system: Some(system).filter(|p| p.is_file()), uefi: uefi.into_iter().find(|(c, v)| c.is_file() && v.is_file()) }
    }

    /// Why this node cannot run them, and how to change it.
    pub fn missing(&self) -> Option<String> {
        // They may have been removed since the server started.
        let system = self.system.as_ref().filter(|p| p.is_file());
        let uefi = self.uefi.as_ref().filter(|(code, vars)| code.is_file() && vars.is_file());
        let what = match (system, uefi) {
            (Some(_), Some(_)) => return None,
            (None, Some(_)) => "QEMU for ARM (package qemu-system-arm)",
            (Some(_), None) => "the UEFI firmware for ARM (package qemu-efi-aarch64)",
            (None, None) => "QEMU and the UEFI firmware for ARM (packages qemu-system-arm and qemu-efi-aarch64)",
        };
        Some(format!("This node cannot run machines for ARM (aarch64): install {what} and restart Oxhive"))
    }
}

/// Only a node that is ARM itself can lend its own processor.
pub fn accel(node: &[String]) -> Vec<String> {
    if cfg!(target_arch = "aarch64") { node.to_vec() } else { vec!["tcg".into()] }
}

/// The options that say which computer it is.
pub fn computer(accel: &[String]) -> Vec<(&'static str, String)> {
    let own = accel.first().is_some_and(|a| a == "kvm");
    // The older interrupt controller stops at 8 processors.
    let interrupts = if own { "max" } else { "3" };
    let mut o = vec![("machine", format!("virt,gic-version={interrupts}"))];
    o.extend(accel.iter().map(|a| ("accel", a.clone())));
    o.push(("cpu", if own { "host" } else { TRANSLATED }.into()));
    // Its firmware waits 5 s for a key each time it starts, which that of a PC does not. Only asking
    // for its menu changes the time; none is left to open it: for that, `qemu::open_menu`.
    o.push(("boot", "menu=on,splash-time=0".into()));
    o
}

/// Its screen, keyboard and pointer: it has none of those of a PC.
pub fn screen(s: &Settings) -> Vec<(&'static str, String)> {
    let pointer = if s.screen.pointer == Pointer::Tablet { "usb-tablet" } else { "usb-mouse" };
    ["virtio-gpu-pci", "qemu-xhci", "usb-kbd", pointer].map(|d| ("device", d.into())).into()
}

/// The device for the installation disc, which is the drive `cd`.
pub fn disc(boot: usize) -> Vec<(&'static str, String)> {
    vec![("device", "virtio-scsi-pci,id=scsi".into()), ("device", format!("scsi-cd,bus=scsi.0,drive=cd,bootindex={boot}"))]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Vm;
    use crate::qemu::{Drive, build_args};
    use crate::qmp::Endpoint;

    fn args(settings: &str) -> String {
        let vm: Vm = serde_json::from_str(&format!(
            r#"{{"id":100,"disks":[{{"size_gib":4}}],"settings":{{"name":"a","cores":2,"memory_mib":512,"arch":"aarch64","firmware":"uefi"{settings}}}}}"#
        ))
        .unwrap();
        vm.settings.validate().unwrap();
        let drive = Drive { path: "a".into(), direct: false, keeps: false, session: None, bases: vec![], behind: None, key: None };
        build_args(&vm, Path::new("d"), &[drive], Path::new("i"), &Endpoint::Tcp(9), &accel(&["kvm".into(), "tcg".into()]), Some(Path::new("code.fd"))).join(" ")
    }

    #[test]
    #[cfg(not(target_arch = "aarch64"))]
    fn it_is_not_a_pc() {
        let s = args(r#","iso":"x.iso","boot":"cdrom","networks":[{"slot":0,"mode":"user"},{"slot":1,"mode":"user"}]"#);
        assert!(s.contains(&format!("-machine virt,gic-version=3 -accel tcg -cpu {TRANSLATED} -boot menu=on,splash-time=0 -drive if=pflash,unit=0,format=raw,readonly=on,file=code.fd -drive if=pflash,unit=1")), "{s}");
        for pc in ["q35", "kvm", "-vga", "ide-", "smm"] {
            assert!(!s.contains(pc), "{pc}: {s}");
        }
        assert!(s.contains("-device virtio-gpu-pci -device qemu-xhci -device usb-kbd -device usb-tablet"), "{s}");
        assert_eq!(s.matches("qemu-xhci").count(), 1);
        assert!(s.contains("scsi-cd,bus=scsi.0,drive=cd,bootindex=1") && s.contains("virtio-blk-pci,drive=disk0,bootindex=2"), "{s}");
        assert!(s.contains("mac=52:54:00:00:00:64,addr=0xc") && s.contains("addr=0x10"), "{s}");
        let mut menu: Vec<String> = s.split(' ').map(Into::into).collect();
        crate::qemu::open_menu(&mut menu);
        assert_eq!(menu.join(" "), s.replace(" -boot menu=on,splash-time=0", "") + " -boot menu=on,splash-time=20000", "one or the other, and nothing else changes");
        assert!(args(r#","screen":{"pointer":"mouse"}"#).contains("usb-kbd -device usb-mouse"));
    }

    #[test]
    fn says_what_is_missing() {
        let dir = std::env::temp_dir().join(format!("oxhive-arm-{}", crate::auth::random_hex(6).unwrap()));
        let put = |f: String| {
            std::fs::create_dir_all(dir.join(&f).parent().unwrap()).unwrap();
            std::fs::write(dir.join(f), b"").unwrap();
        };
        let missing = || Parts::find(&dir.join("bin"), &dir.join("share")).missing().unwrap_or_default();
        assert!(missing().contains("packages qemu-system-arm and qemu-efi-aarch64"));
        put("share/AAVMF/AAVMF_CODE.fd".into());
        assert!(missing().contains("packages qemu-system-arm and"), "firmware without its variables is not enough");
        put("share/AAVMF/AAVMF_VARS.fd".into());
        assert!(missing().contains("package qemu-system-arm)"));
        put(format!("bin/qemu-system-aarch64{}", std::env::consts::EXE_SUFFIX));
        assert_eq!(missing(), "");
        let whole = Parts::find(&dir.join("bin"), &dir.join("share"));
        std::fs::remove_file(dir.join("share/AAVMF/AAVMF_CODE.fd")).unwrap();
        assert!(missing().contains("package qemu-efi-aarch64)"));
        assert_eq!(whole.missing(), Some(missing()), "removed while the server runs");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
