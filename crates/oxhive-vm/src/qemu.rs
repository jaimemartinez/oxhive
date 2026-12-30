//! Builds the QEMU command line and runs qemu-img.

use crate::agent;
use crate::confine::{Mode, Program};
use crate::manager::apart;
use crate::model::{Arch, Boot, Bus, Card, Firmware, Forward, Network, Pointer, Seat, System, VideoCard, Vm};
use crate::qmp::Endpoint;
use crate::screen::TOOLS;
use crate::serial::CHARDEV as TEXT;
use crate::{arm, reach, tpm};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::process::Command;

#[derive(Clone, Debug)]
pub struct Tools {
    pub system: PathBuf,
    pub img: PathBuf,
    /// UEFI code and variables template, if installed.
    pub uefi: Option<(PathBuf, PathBuf)>,
    /// The same with Secure Boot, its variables already with the keys of Microsoft.
    pub secure: Option<(PathBuf, PathBuf)>,
    pub swtpm: Option<PathBuf>,
    /// For machines of ARM, which most nodes do not have.
    pub arm: arm::Parts,
    pub confine: Mode,
    /// Which disks others may be made from.
    pub templates: reach::Templates,
}

pub const NO_SECURE_BOOT: &str = if cfg!(target_os = "linux") {
    "This node cannot provide Secure Boot: install the UEFI firmware with the keys of Microsoft (package ovmf or edk2-ovmf) and restart Oxhive"
} else {
    "This node cannot provide Secure Boot: here QEMU does not include firmware with the keys of Microsoft"
};

impl Tools {
    /// It comes with `qemu-img`.
    pub fn nbd(&self) -> PathBuf {
        self.img.with_file_name(format!("qemu-nbd{}", std::env::consts::EXE_SUFFIX))
    }

    /// Looks for QEMU in `dir`, or else in the PATH and then in the usual Windows location.
    pub fn find(dir: Option<&Path>) -> Result<Self> {
        let exe = |n: &str| format!("{n}{}", std::env::consts::EXE_SUFFIX);
        let dirs: Vec<PathBuf> = match dir {
            Some(d) => vec![d.to_path_buf()],
            None => std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
                .chain([PathBuf::from(r"C:\Program Files\qemu")])
                .collect(),
        };
        dirs.iter()
            .map(|d| Tools { system: d.join(exe("qemu-system-x86_64")), img: d.join(exe("qemu-img")), uefi: find_uefi(d), secure: find_secure(Path::new("/usr/share")), swtpm: tpm::find(), arm: arm::Parts::find(d, Path::new("/usr/share")), confine: Mode::default(), templates: Default::default() })
            .find(|t| t.img.is_file() && if arm::OWN == Arch::Aarch64 { t.arm.system.is_some() } else { t.system.is_file() })
            .with_context(|| format!("Cannot find qemu-system-{} and qemu-img; pass their folder with --qemu-dir", std::env::consts::ARCH))
    }

    /// Why this node cannot run machines for Intel and AMD, which only happens to one that is ARM itself.
    pub fn missing(&self) -> Option<String> {
        (!self.system.is_file() && arm::OWN == Arch::Aarch64).then(|| "This node cannot run machines for Intel and AMD (x86_64): install QEMU for them (package qemu-system-x86) and restart Oxhive".into())
    }

    /// One to read and write disks, with no machine in it: a node that is ARM itself may only have the one for ARM.
    pub fn any(&self) -> &Path {
        self.arm.system.as_deref().filter(|_| self.missing().is_some()).unwrap_or(&self.system)
    }

    /// Those that run machines for that processor. Whoever asks has already seen that they are there.
    pub fn of(&self, arch: Arch) -> Self {
        match arch {
            Arch::X86_64 if self.missing().is_none() => self.clone(),
            Arch::X86_64 => Self { arm: Default::default(), ..self.clone() },
            _ => Self { system: self.arm.system.clone().map(arm::system).unwrap_or_default(), uefi: self.arm.firmware(arch).cloned(), secure: None, ..self.clone() },
        }
    }
}

fn find_uefi(bin: &Path) -> Option<(PathBuf, PathBuf)> {
    let edk2 = ("edk2-x86_64-code.fd", "edk2-i386-vars.fd");
    [
        (bin.join("share"), edk2),
        (bin.join("../share/qemu"), edk2),
        (PathBuf::from("/usr/share/OVMF"), ("OVMF_CODE_4M.fd", "OVMF_VARS_4M.fd")),
        (PathBuf::from("/usr/share/OVMF"), ("OVMF_CODE.fd", "OVMF_VARS.fd")),
    ]
    .into_iter()
    .find_map(|(d, names)| both(&d, names).or_else(|| without_vars(&d, names)))
}

/// QEMU 11.2 for Windows forgot the variables template: `template` makes it, for firmware of that size.
fn without_vars(dir: &Path, (code, vars): (&str, &str)) -> Option<(PathBuf, PathBuf)> {
    let fits = std::fs::metadata(dir.join(code)).is_ok_and(|m| m.is_file() && m.len() == (FLASH - EMPTY_LEN) as u64);
    fits.then(|| (dir.join(code), dir.join(vars)))
}

/// The firmware of OVMF of 4 MiB with its variables, and these alone.
const FLASH: usize = 4 << 20;
const EMPTY_LEN: usize = 0x84000;

/// The variables of a new machine: those of the file, or none at all if it does not exist.
pub fn template(path: &Path) -> std::io::Result<Vec<u8>> {
    match std::fs::read(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(empty_vars()),
        r => r,
    }
}

pub fn template_len(path: &Path) -> u64 {
    match std::fs::metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => EMPTY_LEN as u64,
        r => r.map_or(0, |m| m.len()),
    }
}

/// An empty store of variables as OVMF of 4 MiB lays it out: 256 KiB of them, 4 of log, 4 of
/// control and 264 where it writes before replacing.
fn empty_vars() -> Vec<u8> {
    let mut v = vec![0xff; EMPTY_LEN];
    let mut put = |at: usize, hex: &str| {
        let hex: Vec<u8> = hex.bytes().filter(|b| *b != b' ').collect();
        for (i, b) in hex.chunks(2).enumerate() {
            v[at + i] = u8::from_str_radix(std::str::from_utf8(b).unwrap(), 16).unwrap();
        }
    };
    // Volume: zeros, type (NVRAM), length, "_FVH", attributes, header length, sum, revision, blocks.
    put(0x00, "00000000 00000000 00000000 00000000 8d2bf1ff 96768b4c a9852747 075b4f50");
    put(0x20, "00400800 00000000 5f465648 fffe0400 4800afb8 00000002 84000000 00100000 00000000 00000000");
    // Store: authenticated variables, length, formatted, healthy.
    put(0x48, "782cf3aa 7b949a43 a1802e14 4ec37792 b8ff0300 5afe0000 00000000");
    // Control: signature, sum, valid, length.
    put(0x41000, "2b29589e 687c7d49 a0ce6500 fd9f1b95 2caf2c64 feffffff e00f0000 00000000");
    v
}

fn both(dir: &Path, (code, vars): (&str, &str)) -> Option<(PathBuf, PathBuf)> {
    Some((dir.join(code), dir.join(vars))).filter(|(code, vars)| code.is_file() && vars.is_file())
}

/// Firmware without keys does not count: it would start anything while claiming to be secure.
fn find_secure(share: &Path) -> Option<(PathBuf, PathBuf)> {
    [
        // Debian and Ubuntu; the second one, older versions.
        ("OVMF", ("OVMF_CODE_4M.secboot.fd", "OVMF_VARS_4M.ms.fd")),
        ("OVMF", ("OVMF_CODE.secboot.fd", "OVMF_VARS.ms.fd")),
        // Fedora and its family.
        ("edk2/ovmf", ("OVMF_CODE.secboot.fd", "OVMF_VARS.secboot.fd")),
        ("OVMF", ("OVMF_CODE.secboot.fd", "OVMF_VARS.secboot.fd")),
    ]
    .into_iter()
    .find_map(|(d, names)| both(&share.join(d), names))
}

/// Multiples of this are what QEMU looks at quickly when it searches for changed memory.
const WHOLE: usize = 256 << 10;

/// What a machine that is about to start needs in its file of variables: with `join`, followed by
/// the firmware of this node, as in the flash memory of a real computer.
///
/// Each file on its own has an odd size, and then QEMU before 8.2.8 stops the machine for up to a
/// second when it migrates (see docs/MIGRATION.md). `old`: what it had. One of another size is left alone.
pub fn flash(old: Option<Vec<u8>>, code: &[u8], template: &[u8], join: bool) -> Vec<u8> {
    let (vars, both) = (template.len(), template.len() + code.len());
    let mut new = old.unwrap_or_else(|| template.to_vec());
    let joined = new.len() == both;
    if joined || new.len() == vars && join && both.is_multiple_of(WHOLE) {
        new.truncate(vars);
        new.extend(code);
    }
    new
}

/// What another node needs of that file: the variables alone, without the firmware that may follow them. That node adds its own.
/// `sizes`: of the firmware and of the template of its variables.
pub fn only_vars(mut file: Vec<u8>, (code, vars): (u64, u64)) -> Vec<u8> {
    if vars > 0 && file.len() as u64 == code + vars {
        file.truncate(vars as usize);
    }
    file
}

/// The variables are always smaller than the firmware.
fn is_joined(vars: &Path, code: &Path) -> bool {
    let size = |p: &Path| std::fs::metadata(p).map_or(0, |m| m.len());
    size(code) > 0 && size(vars) > size(code)
}

/// UEFI variables of each VM (boot order, keys...), and the firmware too if there is only one file.
pub fn vars_path(vm_dir: &Path) -> PathBuf {
    vm_dir.join("efi-vars.fd")
}

/// Those of ARM machines are as large as their flash memory.
pub const MAX_VARS: u64 = 64 << 20;

/// Its QEMU writes them.
pub fn read_vars(vm_dir: &Path) -> std::io::Result<Vec<u8>> {
    crate::manager::read_up_to(&vars_path(vm_dir), MAX_VARS)
}

/// Nothing if it never had any. That they cannot be read is not the same.
pub fn vars_if_any(vm_dir: &Path) -> std::io::Result<Option<Vec<u8>>> {
    match read_vars(vm_dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        r => r.map(Some),
    }
}

/// Disc with the initial configuration of the guest.
pub fn seed_path(vm_dir: &Path) -> PathBuf {
    vm_dir.join("seed.iso")
}

/// In QEMU options a literal comma is written twice.
pub fn esc(p: &Path) -> String {
    p.to_string_lossy().replace(',', ",,")
}

pub fn disk_path(vm_dir: &Path, index: usize) -> PathBuf {
    vm_dir.join(disk_file(index, false))
}

/// In the folder of its machine. An encrypted one has another name, so that while a disk becomes encrypted
/// there are two files, and the configuration of the machine says which one is the disk.
pub fn disk_file(index: usize, encrypted: bool) -> String {
    format!("disk-{index}{}.qcow2", if encrypted { ".locked" } else { "" })
}

/// A disk file, ready to be opened.
#[derive(Clone, Debug, PartialEq)]
pub struct Drive {
    pub path: PathBuf,
    /// Past the cache of the host, if everything it consists of allows it.
    pub direct: bool,
    /// Its file keeps each write before it is confirmed, for which it needs all its blocks.
    pub keeps: bool,
    /// Name under which it has to ask for a replicated one.
    pub session: Option<String>,
    /// The disks of templates that it was made from.
    pub bases: Vec<PathBuf>,
    /// Where to read what it does not have yet, as an option of `-blockdev`.
    pub behind: Option<Value>,
    /// If it is encrypted.
    pub key: Option<Lock>,
}

/// The key of a disk. Two are the same only if they are the same one: nobody looks inside.
#[derive(Clone, Debug)]
pub struct Lock(std::sync::Arc<oxhive_keys::DiskKey>);

impl Lock {
    pub fn new(key: oxhive_keys::DiskKey) -> Self {
        Self(key.into())
    }
}

impl PartialEq for Lock {
    fn eq(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.0, &other.0)
    }
}

impl std::ops::Deref for Lock {
    type Target = oxhive_keys::DiskKey;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// How a disk is encrypted when it is made. The rounds are to make passwords of people slow to try:
/// ours are random, and with the usual ones each opening takes some seconds.
pub const ENCRYPTED: &str = "encrypt.format=luks,encrypt.key-secret=key,encrypt.iter-time=10";

/// On Windows the ports to control QEMU are chosen before it opens them, and in between another
/// program may take one. Its own words, for its control and disk ports; published ones say otherwise.
pub fn port_taken(error: &str) -> bool {
    error.contains("Failed to find an available port")
}

pub fn process_name(id: u32) -> String {
    format!("oxhive-{id}")
}

/// It waits for whoever controls it before it goes on. Otherwise its main thread may take the first
/// connection while that of the control prepares to do it: both read it from then on, a letter each,
/// and it obeys something else than what it was told, or ends. QEMU cured it in 10.0.8, 10.1.4 and 10.2.1.
pub fn qmp_option(e: &Endpoint) -> String {
    format!("{},wait=on", control_of(e))
}

/// The part of that option that says which one it is: older versions started theirs without waiting.
pub fn control_of(e: &Endpoint) -> String {
    match e {
        Endpoint::Tcp(port) => format!("tcp:127.0.0.1:{port},server=on"),
        Endpoint::Unix(path) => format!("unix:{},server=on", esc(Path::new(path))),
    }
}

/// What it says each time that it waits for its control, which is not news.
pub fn is_waiting(line: &str) -> bool {
    line.contains("info: QEMU waiting for connection on: ")
}

/// What a QEMU said, to be told to somebody.
pub fn said(log: &[u8]) -> String {
    crate::confine::explained(String::from_utf8_lossy(log).lines().filter(|l| !is_waiting(l)).collect::<Vec<_>>().join("\n").trim())
}

/// Its firmware waits for whoever wants its menu, instead of whatever it was going to do.
pub fn open_menu(args: &mut Vec<String>) {
    if let Some(i) = args.iter().position(|a| a == "-boot") {
        args.drain(i..i + 2);
    }
    args.extend(["-boot".into(), "menu=on,splash-time=20000".into()]);
}

/// What Windows looks for in a hypervisor, over the processor that all of them get. With any of
/// them a system believes that it is on Hyper-V, so the others do not get them.
pub const WINDOWS_HELPS: [&str; 12] = [
    "hv-relaxed", "hv-vapic", "hv-spinlocks=8191", "hv-time", "hv-vpindex", "hv-runtime", "hv-synic", "hv-stimer", "hv-frequencies", "hv-reset", "hv-tlbflush", "hv-ipi",
];

/// What a system needs to run virtual machines of its own: the first one in processors of Intel, and the other in those of AMD.
pub const NESTING: [&str; 2] = ["vmx", "svm"];

/// The value of `-cpu`. `nests`: whether virtual machines can run inside.
pub fn processor(model: &str, nests: bool, helps: &[&str]) -> String {
    let without: &[&str] = if nests { &[] } else { &["vmx=off", "svm=off"] };
    std::iter::once(model).chain(without.iter().copied()).chain(helps.iter().copied()).collect::<Vec<_>>().join(",")
}

/// Whether Linux only promises the memory that it has (`vm.overcommit_memory=2`).
pub fn strict_memory() -> bool {
    std::fs::read_to_string("/proc/sys/vm/overcommit_memory").is_ok_and(|t| t.trim() == "2")
}

/// The room to grow is only a place, and Linux is told so. Otherwise it refuses one bigger than the whole memory of the node, and a machine
/// could not move to a node smaller than the one where it began, although it uses little.
/// It promises nothing to the machine: what it has, and what it is given later, Oxhive counts before (promises.rs, hot.rs).
/// On a strict node Linux counts the place anyway and QEMU refuses to begin if it is told not to. There no machine starts with room, and one that
/// arrives with it needs that much to be free, or the move is refused. Nor does QEMU for Windows know how to.
/// It is not part of what both sides of a move have to agree on: a machine that an earlier version started arrives the same.
pub(crate) fn only_a_place(strict: bool) -> &'static str {
    if cfg!(target_os = "linux") && !strict { ",reserve=off" } else { "" }
}

pub fn build_args(
    vm: &Vm,
    vm_dir: &Path,
    drives: &[Drive],
    iso_dir: &Path,
    qmp: &Endpoint,
    accel: &[String],
    uefi_code: Option<&Path>,
) -> Vec<String> {
    let s = &vm.settings;
    let arm = s.arch().is_arm();
    let mut a: Vec<String> = Vec::new();
    let mut opt = |k: &str, v: String| a.extend([format!("-{k}"), v]);
    // On Windows QEMU chooses the port, and says which when asked.
    let at = |path: PathBuf| if cfg!(unix) { format!("path={}", esc(&path)) } else { "host=127.0.0.1,port=0".into() };

    opt("name", process_name(vm.id));
    let shape = vm.shape.unwrap_or_default();
    // A new machine has only what is said here, and no old door that QEMU opens by itself for the tools of another hypervisor.
    // The others go on with what they had, which their systems have seen.
    let bare = if shape.rooted { ",vmport=off" } else { "" };
    if shape.rooted {
        a.push("-nodefaults".into());
    }
    let mut opt = |k: &str, v: String| a.extend([format!("-{k}"), v]);
    if arm {
        arm::computer(s.arch(), accel).into_iter().for_each(|(k, v)| opt(k, v));
    } else if s.secure_boot {
        // Without this the guest could write the variables directly and turn it off.
        opt("machine", format!("q35,smm=on{bare}"));
        opt("global", "driver=cfi.pflash01,property=secure,value=on".into());
        // Required by the firmware together with SMM; the guest cannot suspend to memory.
        opt("global", "ICH9-LPC.disable_s3=1".into());
    } else {
        opt("machine", format!("q35{bare}"));
    }
    // Several -accel: QEMU uses the first one that works.
    // WHPX does not emulate well the real mode used by the BIOS: the VM stops when keys are pressed.
    let bios_on_whpx = |x: &str| s.firmware == Firmware::Bios && accel.len() > 1 && x == "whpx";
    for x in accel_options(accel).into_iter().filter(|x| !arm && !bios_on_whpx(x)) {
        opt("accel", x);
    }
    if let (Firmware::Uefi, Some(code)) = (s.firmware, uefi_code) {
        let vars = vars_path(vm_dir);
        let joined = is_joined(&vars, code);
        if !joined {
            opt("drive", format!("if=pflash,unit=0,format=raw,readonly=on,file={}", esc(code)));
        }
        opt("drive", format!("if=pflash,unit={},format=raw,file={}", !joined as u8, esc(&vars)));
    }
    if s.tpm {
        opt("chardev", format!("socket,id=tpm,path={}", esc(&tpm::socket_path(vm_dir))));
        opt("tpmdev", "emulator,id=tpm0,chardev=tpm".into());
        opt("device", "tpm-crb,tpmdev=tpm0".into());
    }
    if !arm && accel.first().is_some_and(|x| x == "kvm") {
        // The processor of the node, whole, or without what a system needs to run virtual machines of its own.
        opt("cpu", processor("max", s.nests(), if s.system == System::Windows { &WINDOWS_HELPS } else { &[] }));
    }
    opt("smp", if shape.cores > 0 { format!("{},maxcpus={}", s.cores, shape.cores) } else { s.cores.to_string() });
    if shape.more_mib > 0 {
        opt("m", format!("{}M,maxmem={}M", shape.memory_mib, shape.memory_mib + shape.more_mib));
        opt("object", format!("memory-backend-ram,id=more,size={}M{}", shape.more_mib, only_a_place(strict_memory())));
        // What it had been given while it ran, for a machine that arrives from another node.
        // A Linux from before 5.16 may read what it was not given, and does not know how to say that it will not. QEMU lets it in only
        // if reading takes no memory of the node, which is so with this kind of memory.
        let reads = if shape.reads { ",unplugged-inaccessible=auto" } else { "" };
        opt("device", format!("virtio-mem-pci,id={MEMORY},memdev=more,block-size={MEMORY_BLOCK}M,requested-size={}M{reads},addr=0xb", s.memory_mib.saturating_sub(shape.memory_mib)));
    } else {
        opt("m", format!("{}M", s.memory_mib));
    }
    if shape.gives && !arm {
        // What its guest has free goes back to the node by itself. What is asked besides, it takes back rather
        // than ending one of its programs.
        opt("device", format!("virtio-balloon-pci,id={BALLOON},free-page-reporting=on,deflate-on-oom=on,addr={BALLOON_PLACE:#x}"));
    }
    opt("display", "none".into());
    // The live screen. Without a door: the connection is handed to it (`qmp.rs`).
    let sound = if s.screen.sound {
        // It sounds nowhere here: only the screen takes it.
        opt("audiodev", "none,id=sound".into());
        opt("device", "ich9-intel-hda,addr=0xd".into());
        opt("device", "hda-output,audiodev=sound".into());
        ",audiodev=sound"
    } else {
        ""
    };
    opt("vnc", format!("none,key-delay-ms=0,lock-key-sync=off{sound}"));
    if arm {
        arm::screen(s).into_iter().for_each(|(k, v)| opt(k, v));
    } else {
        // With this option all of them take the same place, so the rest of the devices do not move.
        opt("vga", match s.screen.card { VideoCard::Standard => "std", VideoCard::Virtio => "virtio", VideoCard::Cirrus => "cirrus" }.into());
        opt("device", "qemu-xhci".into());
        if s.screen.pointer == Pointer::Tablet {
            opt("device", "usb-tablet".into());
        }
    }
    opt("qmp", qmp_option(qmp));
    // Without these QEMU puts consoles of its own behind the screen, where Ctrl+Alt+2 leads.
    opt("chardev", format!("socket,id={TEXT},{},server=on,wait=off", at(text_path(vm_dir))));
    opt("serial", format!("chardev:{TEXT}"));
    opt("parallel", if shape.rooted { "none" } else { "null" }.into());
    opt("monitor", "none".into());

    for n in 0..shape.ports {
        // Eight in each place. Without room for the old way to talk to devices, which is scarce.
        let first = if n % 8 == 0 { ",multifunction=on" } else { "" };
        opt("device", format!("pcie-root-port,id=port{n},chassis={0},slot={0},addr={1:#x}.{2},io-reserve=0{first}", n + 1, PORT_SLOT + n / 8, n % 8));
    }
    for (i, drive) in drives.iter().enumerate().take(vm.disks.len()) {
        if let Some(b) = &drive.behind {
            opt("blockdev", b.to_string());
        }
        opt("drive", disk_drive(vm, i, drive));
        opt("device", disk_device(vm, i));
    }
    if s.iso.is_some() || shape.drive {
        let index = match s.boot { Boot::Cdrom => 1, Boot::Disk => 100, Boot::Device => 2000 };
        if let Some(iso) = &s.iso {
            let file = esc(&iso_dir.join(iso));
            opt("drive", format!("if=none,id=cd,media=cdrom,readonly=on,format=raw,file={file}"));
        }
        let mut dev = "ide-cd,bus=ide.5".to_string();
        if shape.drive {
            dev += &format!(",id={DISC}");
        }
        if s.iso.is_some() {
            dev += ",drive=cd";
        }
        if arm {
            arm::disc(index).into_iter().for_each(|(k, v)| opt(k, v));
        } else {
            opt("device", format!("{dev},bootindex={index}"));
        }
    }

    if s.networks.is_empty() {
        opt("nic", "none".into());
    }
    for c in &s.networks {
        opt("netdev", card_net(vm, c));
        opt("device", card_device(vm, c));
    }
    if vm.guest.is_some() {
        // VirtIO because the kernels of cloud images often lack SATA. In a slot of its own, so
        // that adding or removing it does not rename the network cards of the guest.
        opt("drive", format!("if=none,id=seed,format=raw,readonly=on,file={}", esc(&seed_path(vm_dir))));
        opt("device", format!("{},drive=seed,addr=0xf", virtio_disk(vm)));
    }
    // For the agent of the guest, whether it has one or not. It has a slot of its own for the same
    // reason. On Windows QEMU chooses the port, and says which when asked.
    opt("chardev", format!("socket,id={},{},server=on,wait=off", agent::CHARDEV, at(agent::socket_path(vm_dir))));
    opt("device", format!("virtio-serial-pci,id=serial,max_ports={},addr=0xe", 2 + s.screen.tools as u8));
    opt("device", format!("virtserialport,bus=serial.0,chardev={},name=org.qemu.guest_agent.0", agent::CHARDEV));
    if s.screen.tools {
        opt("chardev", format!("socket,id={TOOLS},{},server=on,wait=off", at(tools_path(vm_dir))));
        // The first console, which is number 0, keeps the numbers of the others as they are.
        opt("device", if s.system == System::Android { format!("virtconsole,bus=serial.0,chardev={TOOLS}") } else { format!("virtserialport,bus=serial.0,chardev={TOOLS},name=com.redhat.spice.0") });
    }
    a
}

/// The first place of the root bus with ports, eight in each.
const PORT_SLOT: u8 = 9;

/// The places of the root bus where the ports of a machine are.
pub fn port_slots(ports: u8) -> std::ops::Range<u64> {
    PORT_SLOT.into()..(PORT_SLOT + ports.div_ceil(8)).into()
}

/// The CD drive, in machines that always have one.
pub const DISC: &str = "cdrom";

/// What a guest gives its memory back through. Its place is written here because its guest knows it by it.
pub const BALLOON: &str = "balloon";
pub const BALLOON_PLACE: u8 = 0xc;

/// The memory that a machine is given while it runs.
pub const MEMORY: &str = "memory";
/// The pieces in which it is given, in MiB.
pub const MEMORY_BLOCK: u64 = 2;

/// What QEMU calls the disk in this position. Its file and its device are named after the same number.
pub fn disk_name(vm: &Vm, position: usize) -> String {
    format!("disk{}", vm.number(position))
}

/// Only in machines with ports: the others were built without names.
pub fn device_name(of: &str) -> String {
    format!("dev-{of}")
}

fn seated(vm: &Vm, seat: Option<Seat>, of: &str) -> String {
    let id = if vm.shape.is_some() { format!(",id={}", device_name(of)) } else { String::new() };
    match seat {
        None => id,
        Some(Seat::Fixed(n)) => format!("{id},addr={n:#x}"),
        Some(Seat::Port(n)) => format!("{id},bus=port{n}"),
    }
}

pub fn disk_drive(vm: &Vm, position: usize, drive: &Drive) -> String {
    // On any error the machine is paused with the request pending, instead of telling a guest
    // that would go on with a damaged file system. The reasons are in docs/STORAGE.md.
    let behind = drive.behind.as_ref().map(|b| format!(",backing={}", b["node-name"].as_str().unwrap_or_default())).unwrap_or_default();
    let key = drive.key.as_ref().map(|_| format!(",encrypt.key-secret={}", key_name(&disk_name(vm, position)))).unwrap_or_default();
    let file = if oxhive_store::api::is_disk(&drive.path) { crate::manager::file_options(&drive.path, drive.session.as_deref()) } else { format!("file={}", esc(&drive.path)) };
    format!("{},{file}{behind}{key}", drive_options(vm, position, drive.direct, drive.keeps))
}

/// What QEMU calls the key of a disk.
pub fn key_name(of: &str) -> String {
    format!("key-{of}")
}

fn drive_options(vm: &Vm, position: usize, direct: bool, keeps: bool) -> String {
    let direct = if direct { "on" } else { "off" };
    let discard = if keeps { "ignore" } else { "unmap" };
    // Open for writing from the beginning. If not, one that arrives opens each disk again when it is told to go on,
    // with its guest stopped, and in a network drive that is a third of what it asks the server.
    format!("if=none,id={},format=qcow2,file.auto-read-only=off,discard={discard},cache.direct={direct},cache.no-flush=off,werror=stop,rerror=stop", disk_name(vm, position))
}

/// The same for a machine that is running, with the files that it was handed: the disk and those
/// it was made from, in order, each with its driver.
pub fn disk_drive_live(vm: &Vm, position: usize, drive: &Drive, node: &str, files: &[(&str, String)]) -> String {
    let mut out = format!("{},node-name={node}", drive_options(vm, position, drive.direct, drive.keeps));
    if drive.key.is_some() {
        out += &format!(",encrypt.key-secret={}", key_name(node));
    }
    let mut of = String::new();
    for (i, (driver, name)) in files.iter().enumerate() {
        if i > 0 {
            of += "backing.";
            // The names that they have inside start from their folder, which QEMU is not told.
            out += &format!(",{of}driver=qcow2");
        }
        out += &format!(",{of}file.driver={driver},{of}file.filename={}", esc(Path::new(name)));
    }
    out
}

/// The place of the devices of the node in the order of start: after the disks and the CD, unless those are moved behind.
/// What holds no system, as a network card, is always the last: trying it takes a while.
/// Without one, UEFI does not look at them as soon as anything else has it, and the drive for the discs always does.
pub fn given_order(may_start: bool, slot: u8, part: usize) -> usize {
    (if may_start { 200 } else { 3000 }) + usize::from(slot) * 8 + part
}

/// What a disk says inside that it is, if it says it: those of older machines on the root bus do not, and giving them
/// a serial number now would make them another disk for a system that knows them.
pub fn disk_serial(vm: &Vm, position: usize) -> Option<String> {
    let d = &vm.disks[position];
    (Seat::is_port(d.seat) || d.bus == Bus::Virtio && vm.shape.is_some_and(|s| s.rooted)).then(|| disk_name(vm, position))
}

/// All of them with the queues that they started with, also the one of the first configuration: whoever goes on from the memory
/// of a machine that was given more processors would otherwise build another disk, and QEMU would not take that memory.
fn virtio_disk(vm: &Vm) -> String {
    match vm.shape.map_or(0, |s| s.queues) {
        0 => "virtio-blk-pci".into(),
        n => format!("virtio-blk-pci,num-queues={n}"),
    }
}

pub fn disk_device(vm: &Vm, position: usize) -> String {
    let (d, number, name) = (&vm.disks[position], vm.number(position), disk_name(vm, position));
    let first = match vm.settings.boot { Boot::Disk => 1, Boot::Cdrom => 2, Boot::Device => 1000 };
    let dev = match d.bus {
        Bus::Virtio => virtio_disk(vm),
        Bus::Sata => format!("ide-hd,bus=ide.{number}"),
    };
    // So that the guest and whoever looks inside it can tell which one it is.
    let serial = disk_serial(vm, position).map_or(String::new(), |s| format!(",serial={s}"));
    format!("{dev},drive={name},bootindex={}{}{serial}", first + number, seated(vm, d.seat, &name))
}

pub fn card_name(c: &Card) -> String {
    format!("net{}", c.slot.unwrap_or(0))
}

/// The cards stay, and their cables seem to work, but nothing is at the other end.
pub fn connect_to_nothing(args: &mut [String]) {
    for i in 1..args.len() {
        if args[i - 1] == "-netdev" && let Some((n, name)) = args[i].split(',').find_map(|p| Some((p.strip_prefix("id=net")?, p))) {
            args[i] = format!("hubport,{name},hubid={}", n.parse::<u32>().unwrap_or(0) + 1);
        }
    }
}

/// A port of this computer that leads to one of the machine. QEMU takes for granted that the machine has the
/// first address that it gives, and nobody would answer there in one that was set up with another.
pub fn forward(vm: &Vm, c: &Card, f: &Forward) -> String {
    let first = vm.settings.networks.first().is_some_and(|x| x.slot == c.slot);
    let fixed = vm.guest.as_ref().filter(|_| first).and_then(|g| g.fixed_v4()).filter(|a| a.octets()[..3] == [10, 0, 2]);
    format!("tcp:127.0.0.1:{}-{}:{}", f.host, fixed.map_or(String::new(), |a| a.to_string()), f.guest)
}

fn card_net(vm: &Vm, c: &Card) -> String {
    let name = card_name(c);
    match &c.network {
        Network::User { forwards } => {
            let ports = forwards.iter().map(|f| format!(",hostfwd={}", forward(vm, c, f)));
            format!("user,id={name}{}", ports.collect::<String>())
        }
        // It already exists and is connected; QEMU has no permission to create another.
        Network::Bridge { tap, .. } | Network::Named { tap, .. } => {
            let tap = tap.as_ref().map_or("unplugged", |t| &t.name);
            format!("tap,id={name},ifname={tap},script=no,downscript=no,vhost=off")
        }
    }
}

/// The same for a machine that is running.
pub fn card_net_live(vm: &Vm, c: &Card) -> Value {
    let id = card_name(c);
    match &c.network {
        Network::User { forwards } => {
            let ports: Vec<_> = forwards.iter().map(|f| json!({ "str": forward(vm, c, f) })).collect();
            json!({ "type": "user", "id": id, "hostfwd": ports })
        }
        Network::Bridge { tap, .. } | Network::Named { tap, .. } => {
            json!({ "type": "tap", "id": id, "ifname": tap.as_ref().map_or("unplugged", |t| &t.name), "script": "no", "downscript": "no", "vhost": false })
        }
    }
}

/// The room for the program with which a card starts a machine from the network. By itself QEMU gives it what the file of its package needs, 256 or
/// 512 KiB, and one with another package refuses the memory of the machine: it could not go there while it runs, nor wake up after an update.
const CARD_ROM: u32 = 512 << 10;

pub fn card_device(vm: &Vm, c: &Card) -> String {
    let (slot, name) = (c.slot.unwrap_or(0), card_name(c));
    // Tunnels between nodes leave less room, and larger packets would be lost silently.
    let mtu = match &c.network {
        Network::Named { tap: Some(t), .. } if t.mtu != 1500 => format!(",host_mtu={}", t.mtu),
        _ => String::new(),
    };
    // Linux names its interfaces after the PCI position, so it must not depend on the other
    // cards either. The first one stays where QEMU has always put it.
    let place = match slot {
        _ if c.seat.is_some() => String::new(),
        0 if vm.settings.arch().is_arm() => arm::FIRST_CARD.into(),
        0 => String::new(),
        _ => format!(",addr={:#x}", 0xf + slot),
    };
    // The others cannot be told of a smaller size of packet: their system learns it by DHCP, or somebody writes it there.
    let mtu = if c.is_emulated() { String::new() } else { mtu };
    format!("{},romsize={CARD_ROM},netdev={name},mac={}{place}{mtu}{}", c.kind().device(), vm.mac(c), seated(vm, c.seat, &name))
}

/// The options of a device as QMP takes them. None of ours has a comma inside.
pub fn as_command(device: &str) -> Value {
    let mut parts = device.split(',');
    let mut out = json!({ "driver": parts.next() });
    for (k, v) in parts.filter_map(|p| p.split_once('=')) {
        out[k] = v.parse::<u64>().map_or_else(|_| json!(v), |n| json!(n));
    }
    out
}

/// A word of the text console of QEMU, whatever it has inside.
pub fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Of the serial port.
pub fn text_path(vm_dir: &Path) -> PathBuf {
    vm_dir.join("serial.sock")
}

/// Of the port for the tools of the guest.
pub fn tools_path(vm_dir: &Path) -> PathBuf {
    vm_dir.join("tools.sock")
}

/// How a QEMU translates that may not write to memory and run it by the same address (docs/CONFINEMENT.md): it is told to keep two
/// addresses for what it translates, one to write to and one to run. One that is told nothing translates too, if it has no KVM.
/// A machine that lives from it is told this only where that costs it nothing: see [`splits`].
pub const TRANSLATES: &str = if cfg!(target_os = "linux") { "tcg,split-wx=on" } else { "tcg" };

/// Whether the kernel gives huge pages to the shared memory of who asks for them, by what it says of it. Two addresses for one memory need
/// that it is shared, and what is translated runs slower in small pages. `oxhive.service` asks the kernel for it when it starts.
fn splits(said: &str) -> bool {
    ["[always]", "[within_size]", "[advise]", "[force]"].iter().any(|w| said.contains(w))
}

/// What each `-accel` of a machine is told. Translating as the last resort of one that has KVM is not worth a wall less.
pub fn accel_options(accel: &[String]) -> Vec<String> {
    let kvm = accel.iter().any(|a| a == "kvm") && std::fs::File::options().read(true).write(true).open("/dev/kvm").is_ok();
    let apart = kvm || splits(&std::fs::read_to_string(SHARED_PAGES).unwrap_or_default());
    accel.iter().map(|a| if apart && a == "tcg" { TRANSLATES.into() } else { a.clone() }).collect()
}

pub const SHARED_PAGES: &str = "/sys/kernel/mm/transparent_hugepage/shmem_enabled";

/// Whether a machine with these arguments writes to the memory that it runs.
pub fn runs_what_it_writes(args: &[String]) -> bool {
    cfg!(target_os = "linux") && args.windows(2).any(|a| a[0] == "-accel" && a[1] == "tcg")
}

/// Prevents a console window from opening and Ctrl+C on the server from reaching the VMs.
pub fn detach(cmd: &mut Command) {
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000 | 0x0000_0200); // CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP
    #[cfg(unix)]
    cmd.process_group(0);
}

/// Prevents VMs from inheriting the server's output: on Windows they would keep it open
/// after the server closes and block whoever is reading it.
pub fn keep_stdio_private() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};
        use windows_sys::Win32::System::Console::{GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE};
        for id in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
            // SAFETY: only changes a flag on our own handle; if it is invalid, the call fails with no effect.
            unsafe { SetHandleInformation(GetStdHandle(id), HANDLE_FLAG_INHERIT, 0) };
        }
    }
}

/// Whether the format of all that qemu-img opens is said. If not, it looks at the contents and chooses: a damaged
/// qcow2 would be a raw image, and a raw one with the header of a qcow2 would open the files that it names.
fn says_format(args: &[&OsStr]) -> bool {
    let has = |o: &str| args.iter().any(|a| *a == o);
    let named = args.iter().filter_map(|a| a.to_str()).any(|a| a.starts_with("driver=") || a.starts_with("json:{") && a.contains("\"driver\":\"qcow2\""));
    let below = !has("-b") || has("-F") || args.windows(2).any(|w| w[0] == "-b" && w[1].is_empty());
    // Of two, each one says its own.
    let all = args.iter().filter_map(|a| a.to_str()).filter(|a| a.starts_with("driver=")).count() == 2;
    (has("-f") || named) && below && (!has("compare") || has("-F") || all)
}

/// Before any `qemu-img` starts, whoever starts it.
fn require_format(args: &[impl AsRef<OsStr>]) -> Result<()> {
    let given: Vec<&OsStr> = args.iter().map(AsRef::as_ref).collect();
    ensure!(says_format(&given), "internal failure: qemu-img {} was not told the format of an image", given.first().unwrap_or(&OsStr::new("")).display());
    Ok(())
}

/// How `qemu-img create` calls a replicated disk.
const NBD: &str = "nbd+unix:///?socket=";

/// A qcow2 image as options.
pub fn image_options(path: &Path) -> String {
    format!("driver=qcow2,{}", crate::manager::file_options(path, None))
}

/// The same without what is behind it, which may not be there.
pub fn image_alone(path: &Path) -> String {
    format!("{},backing=", image_options(path))
}

/// The arguments of `qemu-img` when some path may be of a replicated disk, which is not a file.
pub fn image_args(args: impl IntoIterator<Item = impl AsRef<OsStr>>) -> Vec<std::ffi::OsString> {
    let args: Vec<_> = args.into_iter().map(|a| a.as_ref().to_owned()).collect();
    let replicated = |a: &std::ffi::OsString| oxhive_store::api::is_disk(Path::new(a));
    if !args.iter().any(replicated) {
        return args;
    }
    if args[0] == "create" {
        let name = |p: std::ffi::OsString| -> String { p.to_string_lossy().bytes().map(|b| if b.is_ascii_alphanumeric() || b"/-_.".contains(&b) { char::from(b).to_string() } else { format!("%{b:02X}") }).collect() };
        return args.into_iter().map(|a| if replicated(&a) { format!("{NBD}{}", name(a)).into() } else { a }).collect();
    }
    let mut out = vec![args[0].clone(), "--image-opts".into()];
    // What convert creates is a file with a name, whatever the others are.
    let creates = args[0] == "convert" && !args.iter().any(|a| a == "-n");
    let compares = args[0] == "compare";
    let mut rest = args.into_iter().skip(1);
    while let Some(a) = rest.next() {
        if a == "-f" || a == "-F" && compares {
            rest.next();
        } else if Path::new(&a).is_absolute() && !(creates && rest.len() == 0) {
            out.push(image_options(Path::new(&a)).into());
        } else {
            out.push(a);
        }
    }
    out
}

/// The paths of images may be given as they are.
pub async fn img<S: AsRef<OsStr>>(tools: &Tools, args: impl IntoIterator<Item = S>) -> Result<String> {
    img_with(tools, &[], args).await
}

/// Something that qemu-img does with a disk, whose path is one of the arguments, after its format.
pub async fn img_of<S: AsRef<OsStr>>(tools: &Tools, disk: &Drive, args: impl IntoIterator<Item = S>) -> Result<String> {
    let (keys, args) = args_of(disk, args)?;
    img_with(tools, &keys, args).await
}

type Keyed<'a> = (Vec<(&'static str, &'a oxhive_keys::DiskKey)>, Vec<OsString>);

/// The same arguments for one that may be encrypted, with its key.
pub fn args_of<S: AsRef<OsStr>>(disk: &Drive, args: impl IntoIterator<Item = S>) -> Result<Keyed<'_>> {
    let mut args: Vec<OsString> = args.into_iter().map(|a| a.as_ref().to_owned()).collect();
    if disk.key.is_some() {
        let at = args.iter().position(|a| *a == disk.path).context("that disk is not among the arguments")?;
        // The options say it, and qemu-img refuses to be told twice.
        args.splice(at..=at, ["--image-opts".into(), format!("driver=qcow2,encrypt.key-secret=key,file.driver={},file.filename={}", crate::manager::driver_of(&disk.path), esc(&disk.path)).into()]);
        if let Some(i) = args.iter().position(|a| a == "-f") {
            args.drain(i..i + 2);
        }
    }
    Ok((disk.key.iter().map(|k| ("key", &**k)).collect(), args))
}

/// The keys go after the first one, which says what to do.
pub fn img_args<S: AsRef<OsStr>>(cmd: &mut Program, keys: &[(&str, &oxhive_keys::DiskKey)], args: Vec<S>) -> Result<()> {
    require_format(&args)?;
    let mut args = args.into_iter();
    cmd.args(args.next());
    for (name, k) in keys {
        let file = cmd.secret(k)?;
        cmd.args(["--object".into(), format!("secret,id={name},file={file}")]);
    }
    cmd.args(args);
    Ok(())
}

/// What qemu-img still has in memory of the tables of a disk is written when it closes it. If that fails, because there is no room or
/// the drive refuses it, it only says so, and ends as if all had gone well.
pub fn lost_its_end(said: &str) -> bool {
    said.contains("Failed to flush the ")
}

/// With keys, each one with the name that the arguments give it.
pub async fn img_with<S: AsRef<OsStr>>(tools: &Tools, keys: &[(&str, &oxhive_keys::DiskKey)], args: impl IntoIterator<Item = S>) -> Result<String> {
    let args = image_args(args);
    // Before anything is created for it.
    require_format(&args)?;
    // Creating a replicated disk needs a connection that nobody can open for it, and reads nothing.
    let confine = if args.iter().any(|a| a.to_string_lossy().starts_with(NBD)) { crate::confine::Mode::Off } else { tools.confine };
    // The launcher creates it, because qemu-img cannot; if it fails, nothing must be left of it.
    let (reach, new) = reach::image_tool(&tools.templates, &args).await?;
    let mut cmd = Program::new(&tools.img, confine, reach);
    img_args(&mut cmd, keys, args)?;
    cmd.kill_on_drop(true);
    let out = cmd.output().await.context("could not run qemu-img");
    let fine = |o: &std::process::Output| o.status.success() && !lost_its_end(&String::from_utf8_lossy(&o.stderr));
    if !out.as_ref().is_ok_and(fine) {
        apart(Duration::from_secs(5), move || new.iter().for_each(|p| drop(std::fs::remove_file(p)))).await;
    }
    let out = out?;
    if !fine(&out) {
        bail!("qemu-img: {}", crate::confine::explained(String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Every area that `qemu-img map` finds, one by one: a disk in small pieces has millions, and their text
/// is not kept.
pub async fn map<A: serde::de::DeserializeOwned, S: AsRef<OsStr>>(tools: &Tools, args: impl IntoIterator<Item = S>, mut each: impl FnMut(A)) -> Result<()> {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
    let args: Vec<S> = args.into_iter().collect();
    require_format(&args)?;
    let (reach, _) = reach::image_tool(&tools.templates, &args).await?;
    let mut cmd = Program::new(&tools.img, tools.confine, reach);
    cmd.args(args).kill_on_drop(true).stdout(Stdio::piped()).stderr(Stdio::piped());
    let (mut child, _) = cmd.spawn().await.context("could not run qemu-img")?;
    let (out, err) = (child.stdout.take().context("qemu-img has no output")?, child.stderr.take().context("qemu-img has no output")?);
    let areas = async {
        let (mut lines, mut line, mut last) = (BufReader::new(out), String::new(), String::new());
        while { line.clear(); lines.read_line(&mut line).await? > 0 } {
            // A list with an area in each line.
            let text = line.trim().trim_start_matches('[').trim_end_matches([',', ']']).trim();
            if !text.is_empty() {
                each(serde_json::from_str(text).with_context(|| format!("qemu-img said something else: {}", text.chars().take(200).collect::<String>()))?);
            }
            std::mem::swap(&mut last, &mut line);
        }
        Ok::<_, anyhow::Error>(last.trim_end().ends_with(']'))
    };
    let mut why = String::new();
    let mut err = err.take(64 << 10);
    let (whole, _) = tokio::join!(areas, err.read_to_string(&mut why));
    drop(err);
    let whole = match whole {
        Ok(w) => w,
        Err(e) => { let _ = child.kill().await; return Err(e) }
    };
    if !child.wait().await?.success() {
        bail!("qemu-img: {}", crate::confine::explained(why.trim()));
    }
    if !whole {
        bail!("qemu-img did not say all of the disk");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn two_addresses_only_where_they_cost_nothing() {
        for (said, yes) in [("always within_size [advise] never deny force\n", true), ("[always] within_size advise never deny force\n", true), ("always within_size advise [never] deny force\n", false),
            ("always within_size advise never [deny] force\n", false), ("", false)] {
            assert_eq!(super::splits(said), yes, "{said}");
        }
        assert!(super::runs_what_it_writes(&["-accel".into(), "tcg".into()]) == cfg!(target_os = "linux") && !super::runs_what_it_writes(&["-accel".into(), "tcg,split-wx=on".into()]));
    }

    use super::*;

    #[cfg(unix)]
    #[test]
    fn replicated_disks_have_their_own_names() {
        let disk = "/a b/store/disks/p1/00000000004d.nbd";
        let args = |a: &[&str]| image_args(a).into_iter().map(|a| a.into_string().unwrap()).collect::<Vec<_>>().join(" ");
        let opts = "driver=qcow2,file.driver=nbd,file.reconnect-delay=300,file.server.path=/a b/store/disks/p1/00000000004d.nbd,file.server.type=unix";
        assert_eq!(args(&["create", "-f", "qcow2", disk, "9"]), "create -f qcow2 nbd+unix:///?socket=/a%20b/store/disks/p1/00000000004d.nbd 9");
        assert_eq!(args(&["resize", "-q", "-f", "qcow2", disk, "9G"]), format!("resize --image-opts -q {opts} 9G"));
        assert_eq!(args(&["convert", "-O", "raw", disk, "/x.raw"]), format!("convert --image-opts -O raw {opts} /x.raw"));
        assert_eq!(args(&["compare", "/x.qcow2", disk]), format!("compare --image-opts driver=qcow2,file.driver=file,file.filename=/x.qcow2 {opts}"));
        assert_eq!(args(&["info", "-f", "qcow2", "/x.qcow2"]), "info -f qcow2 /x.qcow2");
    }

    fn vm(json: &str) -> Vm {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn qemu_img_never_chooses_a_format() {
        let says = |args: &str| says_format(&args.split(' ').map(OsStr::new).collect::<Vec<_>>());
        for good in ["info -f qcow2 a", "create -q -f qcow2 a 1G", "create -f qcow2 -F qcow2 -b b a", "rebase -u -f qcow2 -b  a", "compare -f raw -F qcow2 a b", "compare --image-opts driver=raw,file.filename=a driver=qcow2,file.filename=b",
            "measure -O qcow2 --image-opts driver=raw,file.filename=a", r#"map json:{"backing":null,"driver":"qcow2"}"#] {
            assert!(says(good), "{good}");
        }
        for bad in ["info a", "info --output=json a", "convert -O raw a b", "compare a b", "compare -f qcow2 a b", "create -f qcow2 -b b a", "compare --image-opts driver=raw,file.filename=a b", "snapshot -c a b", "info --image-opts file.filename=a", r#"map json:{"file":"a"}"#] {
            assert!(!says(bad), "{bad}");
        }
    }

    /// With `raw` straight on a file, the QEMU of Debian 13 answers a write that has to be kept before it is, when the guest has turned
    /// off the cache of its disk. With `qcow2` in between it does not. See "Every disk is qcow2" in docs/STORAGE.md.
    #[test]
    fn what_a_machine_writes_goes_through_qcow2() {
        let vm = vm(r#"{"id":100,"disks":[{"size_gib":4},{"size_gib":1,"bus":"sata"}],"settings":{"name":"a","cores":1,"memory_mib":512,"iso":"x.iso","networks":[]}}"#);
        let drive = || Drive { path: "a".into(), direct: true, keeps: false, session: None, bases: vec![], behind: None, key: None };
        let args = build_args(&vm, Path::new("x"), &[drive(), drive()], Path::new("iso"), &Endpoint::Tcp(9), &["tcg".into()], None);
        let drives: Vec<_> = args.windows(2).filter(|w| w[0] == "-drive").map(|w| w[1].clone()).collect();
        // The variables of UEFI are not a disk: they have no way to ask for this.
        let written: Vec<_> = drives.iter().filter(|d| !["readonly=on", "read-only=on", "if=pflash"].iter().any(|w| d.contains(w))).collect();
        assert_eq!(written.len(), 2, "{drives:?}");
        let live = disk_drive_live(&vm, 0, &drive(), "n", &[("host_device", "/dev/a".into())]);
        for d in written.into_iter().chain([&live]) {
            assert!(d.contains(",format=qcow2,") && d.contains(",cache.no-flush=off,"), "{d}");
        }
    }

    #[test]
    fn what_was_given_starts_after_the_rest_unless_it_goes_first() {
        for (boot, given_first) in [("disk", false), ("cdrom", false), ("device", true)] {
            let vm = vm(&format!(r#"{{"id":100,"disks":[{{"size_gib":4}},{{"size_gib":1,"bus":"sata"}}],"settings":{{"name":"a","cores":1,"memory_mib":512,"iso":"x.iso","boot":"{boot}","networks":[]}}}}"#));
            let drives = ["a", "b"].map(|p| Drive { path: p.into(), direct: false, keeps: false, session: None, bases: vec![], behind: None, key: None });
            let s = build_args(&vm, Path::new("x"), &drives, Path::new("iso"), &Endpoint::Tcp(9), &["tcg".into()], None).join(" ");
            let all: Vec<usize> = s.split("bootindex=").skip(1).map(|t| t.split([',', ' ']).next().unwrap().parse().unwrap()).collect();
            assert_eq!(all.len(), 3, "{s}");
            let of = |may| (2..=4).map(move |slot| given_order(may, slot, 0)).chain((11..=14).flat_map(move |slot| (0..8).map(move |i| given_order(may, slot, i)))).collect::<Vec<usize>>();
            let (given, last) = (of(true), of(false));
            assert!(all.iter().all(|i| given.iter().all(|g| (g < i) == given_first && g != i)), "{boot}: {all:?}");
            assert!(last.iter().all(|l| all.iter().chain(&given).all(|i| i < l)), "{boot}: {all:?}");
            assert_eq!(given.iter().collect::<std::collections::BTreeSet<_>>().len(), given.len());
        }
    }

    #[test]
    fn builds_expected_arguments() {
        let vm = vm(r#"{"id":258,"disks":[{"size_gib":4},{"size_gib":1,"bus":"sata"}],"settings":{
            "name":"a","cores":3,"memory_mib":512,"iso":"x.iso","boot":"cdrom",
            "network":{"mode":"user","forwards":[{"host":2222,"guest":22}]}}}"#);
        let drives = ["a,b/0", "c/1"].map(|p| Drive { path: p.into(), direct: p == "c/1", keeps: p == "c/1", session: None, bases: vec![], behind: None, key: None });
        let args = build_args(&vm, Path::new("x"), &drives, Path::new("iso"), &Endpoint::Tcp(9), &["tcg".into()], None);
        let s = args.join(" ");
        assert!(s.contains("-smp 3 -m 512M"));
        assert!(s.contains("file=a,,b"), "the comma in the path must be escaped: {s}");
        assert!(s.contains("discard=unmap,cache.direct=off,cache.no-flush=off,werror=stop,rerror=stop,file=a") && s.contains("discard=ignore,cache.direct=on,cache.no-flush=off,werror=stop,rerror=stop,file=c"));
        assert!(s.contains("virtio-blk-pci,drive=disk0,bootindex=2"));
        assert!(!s.contains("-boot"), "the firmware of a PC does not wait: {s}");
        assert!(s.contains("ide-hd,bus=ide.1,drive=disk1,bootindex=3"));
        assert!(s.contains("drive=cd,bootindex=1"));
        assert!(s.contains("hostfwd=tcp:127.0.0.1:2222-:22"));
        assert!(s.contains("mac=52:54:00:00:01:02"));
        assert!(s.contains("tcp:127.0.0.1:9,server=on,wait=on"));
        assert!(s.contains("-device virtio-serial-pci,id=serial,max_ports=2,addr=0xe -device virtserialport,bus=serial.0,chardev=agent,name=org.qemu.guest_agent.0"), "{s}");
    }

    #[test]
    fn waiting_for_its_control_is_not_a_reason() {
        let waits = "qemu-system-x86_64: info: QEMU waiting for connection on: disconnected:unix:/a/qmp.sock,server=on\n";
        assert_eq!(said(waits.as_bytes()), "");
        assert_eq!(said(format!("one\n{waits}two\n").as_bytes()), "one\ntwo");
    }

    /// Otherwise the published ports of a machine with a fixed address lead to nobody.
    #[test]
    fn a_published_port_leads_to_the_address_that_the_machine_was_given() {
        let of = |address: &str| {
            let vm = vm(&format!(r#"{{"id":100,"disks":[],"guest":{{"instance_id":"a","hostname":"a","user":"a","ssh_keys":[],"network":{address}}},"settings":{{"name":"a","cores":1,"memory_mib":64,
                "networks":[{{"mode":"user","slot":0,"forwards":[{{"host":2222,"guest":22}}]}},{{"mode":"user","slot":1,"forwards":[{{"host":2223,"guest":22}}]}}]}}}}"#));
            [0, 1].map(|i| card_net(&vm, &vm.settings.networks[i]))
        };
        let usual = ["user,id=net0,hostfwd=tcp:127.0.0.1:2222-:22", "user,id=net1,hostfwd=tcp:127.0.0.1:2223-:22"];
        assert_eq!(of(r#"{"mode":"dhcp"}"#), usual);
        assert_eq!(of(r#"{"mode":"static","address":"10.0.2.77/24"}"#), ["user,id=net0,hostfwd=tcp:127.0.0.1:2222-10.0.2.77:22", usual[1]], "only the first card has it");
        // There is no way to it from here.
        assert_eq!(of(r#"{"mode":"static","address":"192.0.2.7/24"}"#), usual);
    }

    #[test]
    fn gives_back_only_where_it_was_chosen() {
        let args = |give: &str| {
            let vm = vm(&format!(r#"{{"id":100,"disks":[],"settings":{{"name":"a","cores":1,"memory_mib":64}},"shape":{{"ports":0{give}}}"#));
            assert_eq!(serde_json::to_value(&vm).unwrap()["settings"].get("give_back"), None, "an earlier version would refuse it");
            assert_eq!(serde_json::from_value::<Vm>(serde_json::to_value(&vm).unwrap()).unwrap().settings, vm.settings);
            build_args(&vm, Path::new("d"), &[], Path::new("i"), &Endpoint::Tcp(9), &["tcg".into()], None)
        };
        let (old, mut new) = (args("}"), args(r#","gives":true}"#));
        assert_eq!(old, args(r#"},"later":{"now":{"give_back":true}}"#), "chosen after its memory was kept");
        let at = new.iter().position(|a| a == "virtio-balloon-pci,id=balloon,free-page-reporting=on,deflate-on-oom=on,addr=0xc").unwrap();
        new.drain(at - 1..=at);
        assert_eq!(old, new, "nothing else moves");
    }

    #[test]
    fn the_screen_is_the_one_chosen() {
        let args = |screen: &str| {
            let vm = vm(&format!(r#"{{"id":100,"disks":[],"settings":{{"name":"a","cores":1,"memory_mib":64{screen}}}}}"#));
            // What is not said stays as it was, also for nodes that do not know of it.
            assert_eq!(serde_json::to_string(&vm).unwrap().contains("screen"), screen.contains("card"));
            build_args(&vm, Path::new("d"), &[], Path::new("i"), &Endpoint::Tcp(9), &["tcg".into()], None).join(" ")
        };
        let plain = args("");
        assert!(plain.contains("-vga std") && plain.contains("usb-tablet") && !plain.contains("spice"));
        assert_eq!(plain, args(r#","screen":{}"#));
        let new = args(r#","screen":{"card":"virtio","tools":true}"#);
        assert!(new.contains("-vga virtio") && new.contains("usb-tablet"));
        assert!(new.contains("max_ports=3,addr=0xe") && new.contains("virtserialport,bus=serial.0,chardev=tools,name=com.redhat.spice.0"), "{new}");
        let android = args(r#","system":"android","screen":{"card":"virtio","tools":true}"#);
        assert!(android.contains("max_ports=3,addr=0xe") && android.contains("virtconsole,bus=serial.0,chardev=tools") && !android.contains("spice"), "{android}");
        assert!(!new.contains("audiodev"));
        let loud = args(r#","screen":{"card":"virtio","sound":true}"#);
        assert!(loud.contains("-audiodev none,id=sound") && loud.contains("lock-key-sync=off,audiodev=sound"), "{loud}");
        let old = args(r#","screen":{"card":"cirrus","pointer":"mouse"}"#);
        assert!(old.contains("-vga cirrus") && !old.contains("usb-tablet") && old.contains("max_ports=2"));
    }

    #[test]
    fn whpx_only_with_uefi() {
        let mut vm = vm(r#"{"id":100,"disks":[],"settings":{"name":"a","cores":1,"memory_mib":64}}"#);
        let args = |vm: &Vm, accel: &[&str]| {
            let accel: Vec<String> = accel.iter().map(|x| x.to_string()).collect();
            build_args(vm, Path::new("d"), &[], Path::new("i"), &Endpoint::Tcp(9), &accel, Some(Path::new("code.fd"))).join(" ")
        };
        let bios = args(&vm, &["whpx", "tcg"]);
        assert!(!bios.contains("whpx") && bios.contains("-accel tcg") && !bios.contains("pflash"));
        assert!(args(&vm, &["whpx"]).contains("-accel whpx"), "if it is the only one requested, it is honoured");
        vm.settings.firmware = Firmware::Uefi;
        let uefi = args(&vm, &["whpx", "tcg"]);
        assert!(uefi.contains("-accel whpx -accel tcg"));
        assert!(uefi.contains("readonly=on,file=code.fd") && uefi.contains("efi-vars.fd"));
    }

    #[test]
    fn only_windows_is_told_where_it_runs() {
        let args = |extra: &str, accel: &str| {
            let vm = vm(&format!(r#"{{"id":100,"disks":[],"settings":{{"name":"a","cores":2,"memory_mib":64{extra}}}}}"#));
            build_args(&vm, Path::new("d"), &[], Path::new("i"), &Endpoint::Tcp(9), &[accel.into()], None).join(" ") + " "
        };
        assert!(args("", "kvm").contains("-cpu max "));
        assert_eq!(args("", "kvm"), args(r#","system":"other""#, "kvm"));
        let windows = args(r#","system":"windows""#, "kvm");
        assert!(windows.contains(&format!("-cpu max,{} ", WINDOWS_HELPS.join(","))), "{windows}");
        assert_eq!(windows.replace(&processor("max", true, &WINDOWS_HELPS), "max"), args("", "kvm"), "nothing else changes");
        assert!(!args(r#","system":"windows""#, "tcg").contains("hv-"));
        for accel in ["kvm", "tcg"] {
            let arm = args(r#","system":"windows","arch":"aarch64","firmware":"uefi""#, accel);
            assert!(arm.contains("-cpu ") && !arm.contains("hv-"), "{arm}");
            assert_eq!(arm, args(r#","arch":"aarch64","firmware":"uefi""#, accel));
        }
        assert!(serde_json::from_str::<System>(r#""windows,hv-evmcs""#).is_err());
        // One that says nothing is written as before, for nodes that do not know it.
        let v = serde_json::to_value(vm(r#"{"id":100,"disks":[],"settings":{"name":"a","cores":1,"memory_mib":64}}"#).settings).unwrap();
        assert!(v.get("system").is_none(), "{v}");
    }

    #[test]
    fn firmware_and_variables_in_one_file() {
        let (code, new_code, template) = (vec![1; WHOLE * 14 - 9], vec![2; WHOLE * 14 - 9], vec![0; WHOLE * 2 + 9]);
        let first = flash(None, &code, &template, true);
        assert!(first.len() == WHOLE * 16 && first.starts_with(&template) && first.ends_with(&code));
        // What the machine wrote stays, and the firmware is the one of the node.
        let mut used = first.clone();
        used[7] = 9;
        for join in [true, false] {
            let next = flash(Some(used.clone()), &new_code, &template, join);
            assert!(next[..template.len()] == used[..template.len()] && next.ends_with(&new_code) && next.len() == used.len());
        }
        // Another node gets the variables, and makes the same of them.
        let sizes = (code.len() as u64, template.len() as u64);
        let sent = only_vars(used.clone(), sizes);
        assert!(sent == used[..template.len()] && only_vars(sent.clone(), sizes) == sent && flash(Some(sent), &code, &template, true) == used);
        assert_eq!(only_vars(vec![3; 77], sizes), [3; 77]);
        // From before, on its own; and it stays so where nobody asks for the other.
        let alone = used[..template.len()].to_vec();
        assert_eq!(flash(Some(alone.clone()), &code, &template, true).len(), used.len());
        assert!(flash(Some(alone.clone()), &code, &template, false) == alone && flash(None, &code, &template, false) == template);
        // Of another firmware, or with sizes that gain nothing.
        assert_eq!(flash(Some(vec![3; 77]), &code, &template, true), vec![3; 77]);
        assert_eq!(flash(None, &code[1..], &template, true), template);

        let dir = std::env::temp_dir().join(format!("oxhive-flash-{}", crate::auth::random_hex(6).unwrap()));
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("code.fd"), &code).unwrap();
        let vm = vm(r#"{"id":100,"disks":[],"settings":{"name":"a","cores":1,"memory_mib":64,"firmware":"uefi"}}"#);
        let args = || build_args(&vm, &dir, &[], Path::new("i"), &Endpoint::Tcp(9), &["kvm".into()], Some(&dir.join("code.fd"))).join(" ");
        std::fs::write(vars_path(&dir), &alone).unwrap();
        assert!(args().contains("unit=0,format=raw,readonly=on") && args().contains("unit=1"));
        std::fs::write(vars_path(&dir), &first).unwrap();
        assert!(args().contains("unit=0,format=raw,file=") && !args().contains("unit=1") && !args().contains("code.fd"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn secure_boot_protects_its_variables() {
        let mut vm = vm(r#"{"id":100,"disks":[],"settings":{"name":"a","cores":1,"memory_mib":64,"firmware":"uefi"}}"#);
        let args = |vm: &Vm| build_args(vm, Path::new("d,e"), &[], Path::new("i"), &Endpoint::Tcp(9), &["kvm".into()], Some(Path::new("code.fd"))).join(" ");
        let plain = args(&vm);
        assert!(plain.contains("-machine q35 ") && !plain.contains("smm") && !plain.contains("tpm"));
        (vm.settings.secure_boot, vm.settings.tpm) = (true, true);
        let s = args(&vm);
        assert!(s.contains("-machine q35,smm=on -global driver=cfi.pflash01,property=secure,value=on"), "{s}");
        assert!(s.contains("-tpmdev emulator,id=tpm0,chardev=tpm -device tpm-crb,tpmdev=tpm0") && s.contains("path=d,,e"), "{s}");
    }

    #[test]
    fn makes_the_variables_that_qemu_forgot() {
        let v = empty_vars();
        let sum = |b: &[u8]| b.chunks(2).fold(0u16, |a, x| a.wrapping_add(u16::from_le_bytes([x[0], x[1]])));
        assert_eq!((v.len(), sum(&v[..0x48])), (EMPTY_LEN, 0));
        // Where QEMU brings it, it is the same.
        if let Some((_, vars)) = Tools::find(None).unwrap().uefi.filter(|(_, v)| v.ends_with("edk2-i386-vars.fd") && v.exists()) {
            assert!(std::fs::read(vars).unwrap() == v);
        }
        let bin = std::env::temp_dir().join(format!("oxhive-qemu-{}", crate::auth::random_hex(6).unwrap()));
        std::fs::create_dir_all(bin.join("share")).unwrap();
        let code = std::fs::File::create(bin.join("share/edk2-x86_64-code.fd")).unwrap();
        // Of another size, its variables are not these.
        code.set_len(100).unwrap();
        assert!(find_uefi(&bin).is_none_or(|(c, _)| !c.starts_with(&bin)));
        code.set_len((FLASH - EMPTY_LEN) as u64).unwrap();
        let (_, vars) = find_uefi(&bin).unwrap();
        assert!(template(&vars).unwrap() == v && template_len(&vars) == EMPTY_LEN as u64);
        std::fs::remove_dir_all(bin).unwrap();
    }

    #[test]
    fn finds_the_secure_firmware_of_each_system() {
        let share = std::env::temp_dir().join(format!("oxhive-share-{}", crate::auth::random_hex(6).unwrap()));
        let put = |f: &str| {
            let p = share.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, b"").unwrap();
        };
        let found = || find_secure(&share).map(|(c, v)| (c.strip_prefix(&share).unwrap().to_owned(), v.strip_prefix(&share).unwrap().to_owned()));
        put("OVMF/OVMF_CODE_4M.secboot.fd");
        put("OVMF/OVMF_VARS_4M.fd");
        assert_eq!(found(), None, "variables without keys are not enough");
        put("edk2/ovmf/OVMF_CODE.secboot.fd");
        put("edk2/ovmf/OVMF_VARS.secboot.fd");
        assert_eq!(found().unwrap().1, Path::new("edk2/ovmf/OVMF_VARS.secboot.fd"));
        put("OVMF/OVMF_VARS_4M.ms.fd");
        assert_eq!(found().unwrap(), ("OVMF/OVMF_CODE_4M.secboot.fd".into(), "OVMF/OVMF_VARS_4M.ms.fd".into()));
        std::fs::remove_dir_all(share).unwrap();
    }

    #[test]
    fn no_network_adds_no_card() {
        let vm = vm(r#"{"id":100,"disks":[],"settings":{"name":"a","cores":1,"memory_mib":64,"network":{"mode":"none"}}}"#);
        let s = build_args(&vm, Path::new("d"), &[], Path::new("i"), &Endpoint::Tcp(9), &[], None).join(" ");
        assert!(s.contains("-nic none") && !s.contains("netdev") && !s.contains("seed"));
    }

    #[test]
    fn a_named_network_uses_the_interface_it_was_given() {
        let mut vm = vm(r#"{"id":100,"disks":[],"settings":{"name":"a","cores":1,"memory_mib":64,"networks":[{"slot":0,"mode":"named","network":"lan"}]}}"#);
        let args = |vm: &Vm| build_args(vm, Path::new("d"), &[], Path::new("i"), &Endpoint::Tcp(9), &[], None).join(" ");
        assert!(args(&vm).contains("ifname=unplugged"));
        let Network::Named { tap, .. } = &mut vm.settings.networks[0].network else { panic!() };
        *tap = Some(crate::model::Tap { name: "oxt1".into(), mtu: 1450, given: None });
        let s = args(&vm);
        assert!(s.contains("tap,id=net0,ifname=oxt1,script=no,downscript=no,vhost=off -device virtio-net-pci,romsize=524288,netdev=net0,mac=52:54:00:00:00:64,host_mtu=1450"), "{s}");
        for model in ["e1000e", "e1000", "rtl8139", "vmxnet3"] {
            vm.settings.networks[0].model = Some(serde_json::from_value(json!(model)).unwrap());
            let s = args(&vm);
            assert!(s.contains(&format!("vhost=off -device {model},romsize=524288,netdev=net0,mac=52:54:00:00:00:64 ")) && !s.contains("host_mtu"), "{s}");
        }
    }

    #[test]
    fn each_card_has_its_own_network_and_place() {
        let vm = vm(r#"{"id":100,"disks":[],"settings":{"name":"a","cores":1,"memory_mib":64,"networks":[
            {"slot":1,"mode":"bridge","bridge":"br0"},{"slot":15,"mode":"user","forwards":[{"host":8000,"guest":80}]}]}}"#);
        let s = build_args(&vm, Path::new("d"), &[], Path::new("i"), &Endpoint::Tcp(9), &[], None).join(" ");
        assert!(s.contains("tap,id=net1,ifname=unplugged,script=no,downscript=no,vhost=off -device virtio-net-pci,romsize=524288,netdev=net1,mac=52:54:00:10:00:64,addr=0x10"), "{s}");
        assert!(s.contains("user,id=net15,hostfwd=tcp:127.0.0.1:8000-:80 -device virtio-net-pci,romsize=524288,netdev=net15,mac=52:54:00:f0:00:64,addr=0x1e"), "{s}");
        assert!(!s.contains("-nic"));
    }

    /// Its packets go through QEMU, which is confined, and it is the board that says when a card leaves its port.
    #[test]
    fn the_cards_are_driven_by_qemu_and_not_by_the_kernel() {
        let mut vm = vm(r#"{"id":100,"disks":[],"settings":{"name":"a","cores":1,"memory_mib":64,"networks":[
            {"slot":0,"mode":"bridge","bridge":"br0"},{"slot":1,"mode":"user"},{"slot":2,"mode":"named","network":"lan"}]}}"#);
        vm.shape = Some(crate::model::Shape::new(crate::model::PORTS));
        let s = build_args(&vm, Path::new("d"), &[], Path::new("i"), &Endpoint::Tcp(9), &[], None).join(" ");
        assert_eq!(s.matches("-netdev ").count(), 3, "{s}");
        assert!((s.matches("vhost").count(), s.matches("vhost=off").count()) == (2, 2) && !s.contains("hotplug"), "{s}");
        for c in &vm.settings.networks {
            let live = card_net_live(&vm, c);
            assert_eq!(live.get("vhost"), (live["type"] == "tap").then_some(&json!(false)), "{live}");
        }
    }

    /// What there were go on as they were: their systems know what they have.
    #[test]
    fn a_new_machine_has_only_what_is_said() {
        let of = |rooted: bool, more: &str| {
            let mut vm = vm(&format!(r#"{{"id":100,"disks":[],"settings":{{"name":"a","cores":1,"memory_mib":64{more}}}}}"#));
            vm.shape = Some(crate::model::Shape { rooted, ..crate::model::Shape::new(crate::model::FEW_PORTS) });
            build_args(&vm, Path::new("d"), &[], Path::new("i"), &Endpoint::Tcp(9), &["kvm".into()], None).join(" ")
        };
        let (new, old) = (of(true, ""), of(false, ""));
        assert!(new.contains("-nodefaults -machine q35,vmport=off ") && new.contains("-parallel none "), "{new}");
        assert_eq!(new.replace("-nodefaults ", "").replace(",vmport=off", "").replace("-parallel none", "-parallel null"), old);
        assert!(of(true, r#","firmware":"uefi","secure_boot":true"#).contains("q35,smm=on,vmport=off "));
        // The processor goes by its settings, and not by when it was made.
        assert!(new.contains("-cpu max ") && of(false, r#","nested":true"#) == old);
        let inside = of(true, r#","nested":false,"system":"windows""#);
        assert!(inside.contains(&format!("-cpu max,vmx=off,svm=off,{} ", WINDOWS_HELPS.join(","))), "{inside}");
    }

    #[test]
    fn with_ports_each_device_has_its_name_and_its_place() {
        let mut vm = vm(r#"{"id":100,"disks":[{"size_gib":1},{"size_gib":1,"number":4}],"seats":{"disks":{"0":{"fixed":3},"4":{"port":2}},"cards":{"0":{"port":0}}},"settings":{"name":"a","cores":1,"memory_mib":64,
            "networks":[{"slot":0,"mode":"user"},{"slot":1,"mode":"user"}]}}"#);
        let args = |vm: &Vm| {
            let drives = ["a", "b"].map(|p| Drive { path: p.into(), direct: false, keeps: false, session: None, bases: vec![], behind: None, key: None });
            build_args(vm, Path::new("d"), &drives, Path::new("i"), &Endpoint::Tcp(9), &[], None).join(" ")
        };
        assert!(!args(&vm).contains("pcie-root-port") && !args(&vm).contains("ide-cd"), "one started before stays the same");
        vm.shape = Some(crate::model::Shape::new(crate::model::PORTS));
        let s = args(&vm);
        assert_eq!(s.matches("pcie-root-port").count(), 16);
        assert!(s.contains("id=port15,chassis=16,slot=16,addr=0xa.7"), "{s}");
        assert!(s.contains("virtio-blk-pci,drive=disk0,bootindex=1,id=dev-disk0,addr=0x3"), "{s}");
        assert!(s.contains("virtio-blk-pci,drive=disk4,bootindex=5,id=dev-disk4,bus=port2,serial=disk4"), "{s}");
        assert!(s.contains("netdev=net0,mac=52:54:00:00:00:64,id=dev-net0,bus=port0"), "{s}");
        assert!(s.contains("netdev=net1,mac=52:54:00:10:00:64,addr=0x10,id=dev-net1"), "{s}");
        assert!(s.contains("ide-cd,bus=ide.5,id=cdrom,bootindex=100"), "{s}");
        // What it was given while it ran changes neither its disks nor what it started with.
        let started = crate::model::Shape::with_room(&vm.settings, 16, 16, 64 << 10);
        (vm.shape, vm.settings.cores, vm.settings.memory_mib) = (Some(started), 3, 192);
        let grown = args(&vm);
        assert!(grown.contains("-smp 3,maxcpus=8 -m 64M,maxmem=") && grown.contains("requested-size=128M,unplugged-inaccessible=auto,"), "{grown}");
        // Its guest agreed on what there was when it started: one from before goes on, or arrives, without it.
        vm.shape = Some(crate::model::Shape { reads: false, ..started });
        assert!(args(&vm).contains("requested-size=128M,addr=0xb"), "{}", args(&vm));
        vm.shape = Some(started);
        assert_eq!(only_a_place(true), "", "a strict node counts the place, and QEMU does not begin if it is told not to");
        assert_eq!(grown.contains(",reserve=off "), cfg!(target_os = "linux") && !strict_memory(), "{grown}");
        assert_eq!(grown.matches("virtio-blk-pci,num-queues=1,").count(), 2, "{grown}");
        vm.guest = Some(serde_json::from_str(r#"{"instance_id":"a","hostname":"a","user":"a","ssh_keys":[],"network":{"mode":"dhcp"}}"#).unwrap());
        assert!(args(&vm).contains("virtio-blk-pci,num-queues=1,drive=seed,addr=0xf"), "{}", args(&vm));
        vm.guest = None;
        // One started by an earlier version has no record and cannot change its processors: QEMU
        // gives its disks the same queues wherever it goes.
        vm.shape = None;
        let old = args(&vm);
        assert!(old.contains("-smp 3 ") && !old.contains("num-queues"), "{old}");
        // The ports have to be there before what goes in them.
        assert!(s.rfind("pcie-root-port") < s.find("bus=port"));
        let files = [("file", "/dev/fdset/3".to_string()), ("file", "/dev/fdset/4".into()), ("host_device", "/dev/fdset/5".into())];
        let live = disk_drive_live(&vm, 1, &Drive { path: "x".into(), direct: true, keeps: false, session: None, bases: vec![], behind: None, key: None }, "disk4-ab", &files);
        assert!(live.ends_with(",node-name=disk4-ab,file.driver=file,file.filename=/dev/fdset/3,backing.driver=qcow2,backing.file.driver=file,backing.file.filename=/dev/fdset/4,backing.backing.driver=qcow2,backing.backing.file.driver=host_device,backing.backing.file.filename=/dev/fdset/5"), "{live}");
        assert_eq!(as_command("a-b,id=x,bootindex=5,mac=52:54:00:00:00:64"), json!({ "driver": "a-b", "id": "x", "bootindex": 5, "mac": "52:54:00:00:00:64" }));
        assert_eq!(quoted(r#"C:\a "b""#), r#""C:\\a \"b\"""#);
    }
}
