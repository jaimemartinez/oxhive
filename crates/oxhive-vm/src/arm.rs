//! What machines for ARM, of 64 and of 32 bits, have different: the program that runs them, their firmware and
//! the devices of a computer that never was a PC. A node of another processor translates every
//! instruction, so they are much slower there: see docs/ARM.md.

use crate::model::{Arch, Pointer, Settings};
use std::path::{Path, PathBuf};

/// The processor they get when it is translated. The only place that says it. Signing pointers is most
/// of what QEMU 10 spends in calls: without it, SVE and SME, everything we measured goes as fast or
/// faster (tests/real/arm/trial.py). Models of real processors go slower once the system has started.
const TRANSLATED: &str = "max,pauth=off,sve=off,sme=off";

/// The same of 32 bits: the last one that QEMU has of those, which every system for them knows.
const TRANSLATED_SMALL: &str = "cortex-a15";

/// Where the first network card always is, whatever other devices there are: its name in the
/// guest comes from here. The rest are where they are in the other machines.
pub const FIRST_CARD: &str = ",addr=0xc";

/// The processor of this node: it runs machines for it as they are, and translates the others.
pub const OWN: Arch = if cfg!(target_arch = "aarch64") { Arch::Aarch64 } else { Arch::X86_64 };

/// What a system of 32 bits sees of its memory without tricks: the rest of its addresses are of its devices.
pub const MOST_MIB: u64 = 3072;
/// Those of its interrupt controller.
pub const MOST_CORES: u32 = 8;

/// Whether the processor of this node runs a whole machine for that one by itself. Many for ARM do not have the 32 bits any more, or
/// only for programs.
pub fn owns(of: Arch) -> bool {
    of == OWN || of == Arch::Arm && small()
}

#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
fn small() -> bool {
    use std::os::fd::AsRawFd;
    // KVM_CHECK_EXTENSION and KVM_CAP_ARM_EL1_32BIT.
    static CAN: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        // SAFETY: it only asks, with numbers, on a file that is open.
        std::fs::File::open("/dev/kvm").is_ok_and(|f| unsafe { libc::ioctl(f.as_raw_fd(), 0xae03, 105) } > 0)
    });
    *CAN
}

#[cfg(not(all(target_os = "linux", target_arch = "aarch64")))]
fn small() -> bool {
    false
}

/// Where the optional package oxhive-qemu-arm leaves a QEMU that translates faster (packaging/qemu/README.md).
const FASTER: &str = "/usr/lib/oxhive-qemu";

/// The folder of the faster QEMU, while it is made from the same version as the one that is installed, of Debian or of our image: a later
/// correction in that one goes before being fast. `status` is what dpkg knows.
fn faster(folder: &Path, status: &Path) -> Option<PathBuf> {
    let made = std::fs::read_to_string(folder.join("made-from")).ok()?;
    let status = std::fs::read_to_string(status).ok()?;
    let mut lines = status.split("\n\n").find(|p| p.lines().next() == Some("Package: qemu-system-arm"))?.lines();
    let now = lines.find_map(|l| l.strip_prefix("Version: "))?;
    (OWN == Arch::X86_64 && made.trim() == now).then(|| folder.into())
}

/// The program for a whole machine: the faster one if it can be used, or else `usual`.
pub fn system(usual: PathBuf) -> PathBuf {
    // It changes with the updates of the node, while the server runs.
    let own = usual.parent() == Some(Path::new("/usr/bin"));
    let better = own.then(|| faster(Path::new(FASTER), Path::new(STATUS))).flatten().map(|d| d.join("qemu-system-aarch64"));
    better.filter(|p| p.is_file()).unwrap_or(usual)
}

/// What translates single programs, for the disc of a machine that has them. The machine compares it with its own.
pub fn programs() -> Option<Vec<u8>> {
    std::fs::read(Path::new(FASTER).join("programs.tgz")).ok().filter(|_| OWN == Arch::X86_64)
}

const STATUS: &str = "/var/lib/dpkg/status";

/// What the node has for them.
#[derive(Clone, Debug, Default)]
pub struct Parts {
    pub system: Option<PathBuf>,
    /// Code and variables template, as large as the flash memory of the machine.
    pub uefi: Option<(PathBuf, PathBuf)>,
    /// The same for those of 32 bits.
    pub small: Option<(PathBuf, PathBuf)>,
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
        // Those that come with QEMU have the same variables for both.
        let own = ("edk2-arm-code.fd", own.1);
        let small = [(share.join("AAVMF"), ("AAVMF32_CODE.fd", "AAVMF32_VARS.fd")), (bin.join("share"), own), (bin.join("../share/qemu"), own)];
        let there = |all: Vec<(PathBuf, (&str, &str))>| all.into_iter().map(|(d, (code, vars))| (d.join(code), d.join(vars))).find(|(c, v)| c.is_file() && v.is_file());
        Self { system: Some(system).filter(|p| p.is_file()), uefi: there(uefi.into()), small: there(small.into()) }
    }

    pub fn firmware(&self, of: Arch) -> Option<&(PathBuf, PathBuf)> {
        if of == Arch::Arm { self.small.as_ref() } else { self.uefi.as_ref() }
    }

    /// Why this node cannot run them, and how to change it.
    pub fn missing(&self, of: Arch) -> Option<String> {
        // They may have been removed since the server started.
        let system = self.system.as_ref().filter(|p| p.is_file());
        let uefi = self.firmware(of).filter(|(code, vars)| code.is_file() && vars.is_file());
        let package = if of == Arch::Arm { "qemu-efi-arm" } else { "qemu-efi-aarch64" };
        let what = match (system, uefi) {
            (Some(_), Some(_)) => return None,
            (None, Some(_)) => "QEMU for ARM (package qemu-system-arm)".into(),
            (Some(_), None) => format!("the UEFI firmware for ARM (package {package})"),
            (None, None) => format!("QEMU and the UEFI firmware for ARM (packages qemu-system-arm and {package})"),
        };
        Some(format!("This node cannot run machines for {}: install {what} and restart Oxhive", of.name()))
    }
}

/// The node can lend its processor only to a machine for the same one.
pub fn accel(of: Arch, node: &[String]) -> Vec<String> {
    if owns(of) { node.to_vec() } else { vec!["tcg".into()] }
}

/// The options that say which computer it is.
pub fn computer(of: Arch, accel: &[String]) -> Vec<(&'static str, String)> {
    let own = accel.first().is_some_and(|a| a == "kvm");
    let small = of == Arch::Arm;
    // The older interrupt controller stops at 8 processors. That of 32 bits has everything where its systems see it without tricks.
    let interrupts = if own { "max" } else if small { "2" } else { "3" };
    let mut o = vec![("machine", format!("virt,gic-version={interrupts}{}", if small { ",highmem=off" } else { "" }))];
    o.extend(accel.iter().map(|a| ("accel", a.clone())));
    let cpu = match (own, small) {
        (true, false) => "host",
        (true, true) => "host,aarch64=off",
        (false, false) => TRANSLATED,
        (false, true) => TRANSLATED_SMALL,
    };
    o.push(("cpu", cpu.into()));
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
        build_args(&vm, Path::new("d"), &[drive], Path::new("i"), &Endpoint::Tcp(9), &accel(Arch::Aarch64, &["kvm".into(), "tcg".into()]), Some(Path::new("code.fd"))).join(" ")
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
    #[cfg(target_arch = "aarch64")]
    fn a_node_that_is_arm_lends_its_processor() {
        let s = args("");
        assert!(s.contains("-machine virt,gic-version=max -accel kvm -accel tcg -cpu host "), "{s}");
    }

    #[test]
    #[cfg(target_arch = "x86_64")]
    fn the_faster_one_goes_only_with_the_same_version() {
        let dir = std::env::temp_dir().join(format!("oxhive-faster-{}", crate::auth::random_hex(6).unwrap()));
        std::fs::create_dir_all(&dir).unwrap();
        let status = dir.join("status");
        assert_eq!(faster(&dir, &status), None);
        for (made, version, used) in [
            ("1:10.0.13+ds-0+deb13u1", "1:10.0.13+ds-0+deb13u1", true), ("1:10.0.13+ds-0+deb13u1", "1:10.0.13+ds-0+deb13u2", false),
            // Those of our image, and that of Debian that came later.
            ("1:10.0.16+ds-0+deb13u1+oxhive1", "1:10.0.16+ds-0+deb13u1+oxhive1", true), ("1:10.0.16+ds-0+deb13u1+oxhive1", "1:10.0.16+ds-0+deb13u2", false),
            ("1:10.0.13+ds-0+deb13u1", "1:10.0.16+ds-0+deb13u1+oxhive1", false),
        ] {
            std::fs::write(dir.join("made-from"), format!("{made}\n")).unwrap();
            std::fs::write(&status, format!("Package: qemu-system-arm-more\nVersion: 1\n\nPackage: qemu-system-arm\nStatus: install ok installed\nVersion: {version}\n\nPackage: z\nVersion: 2\n")).unwrap();
            assert_eq!(faster(&dir, &status).is_some(), used, "{version}");
        }
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(system("/opt/qemu/qemu-system-aarch64".into()), Path::new("/opt/qemu/qemu-system-aarch64"), "whoever chose a folder has it");
    }

    #[test]
    fn only_the_same_processor_is_lent() {
        let node = ["kvm".to_string(), "tcg".into()];
        let other = if OWN == Arch::X86_64 { Arch::Aarch64 } else { Arch::X86_64 };
        assert_eq!((accel(OWN, &node), accel(other, &node)), (node.to_vec(), vec!["tcg".to_string()]));
    }

    #[test]
    fn says_what_is_missing() {
        let dir = std::env::temp_dir().join(format!("oxhive-arm-{}", crate::auth::random_hex(6).unwrap()));
        let put = |f: String| {
            std::fs::create_dir_all(dir.join(&f).parent().unwrap()).unwrap();
            std::fs::write(dir.join(f), b"").unwrap();
        };
        let missing = || Parts::find(&dir.join("bin"), &dir.join("share")).missing(Arch::Aarch64).unwrap_or_default();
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
        assert_eq!(whole.missing(Arch::Aarch64), Some(missing()), "removed while the server runs");
        put("share/AAVMF/AAVMF_CODE.fd".into());
        let small = || Parts::find(&dir.join("bin"), &dir.join("share")).missing(Arch::Arm).unwrap_or_default();
        assert!(small().contains("package qemu-efi-arm)"), "each has its own");
        put("share/AAVMF/AAVMF32_CODE.fd".into());
        put("share/AAVMF/AAVMF32_VARS.fd".into());
        assert_eq!((small(), missing()), (String::new(), String::new()));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    #[cfg(not(target_arch = "aarch64"))]
    fn that_of_32_bits_is_another_computer() {
        let c = computer(Arch::Arm, &accel(Arch::Arm, &["kvm".into(), "tcg".into()]));
        assert_eq!(c[..3], [("machine", "virt,gic-version=2,highmem=off".into()), ("accel", "tcg".into()), ("cpu", "cortex-a15".to_string())]);
    }
}
