//! Builds the QEMU command line and runs qemu-img.

use crate::agent;
use crate::confine::{Mode, Program};
use crate::manager::apart;
use crate::model::{Arch, Boot, Bus, Firmware, Network, Pointer, System, VideoCard, Vm};
use crate::qmp::Endpoint;
use crate::screen::TOOLS;
use crate::serial::CHARDEV as TEXT;
use crate::{arm, reach, tpm};
use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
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
            .find(|t| t.system.is_file() && t.img.is_file())
            .context("Cannot find qemu-system-x86_64 and qemu-img; pass their folder with --qemu-dir")
    }

    /// Those that run machines for that processor. Whoever asks has already seen that they are there.
    pub fn of(&self, arch: Arch) -> Self {
        match arch {
            Arch::X86_64 => self.clone(),
            Arch::Aarch64 => Self { system: self.arm.system.clone().unwrap_or_default(), uefi: self.arm.uefi.clone(), secure: None, ..self.clone() },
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

/// The variables are always smaller than the firmware.
fn is_joined(vars: &Path, code: &Path) -> bool {
    let size = |p: &Path| std::fs::metadata(p).map_or(0, |m| m.len());
    size(code) > 0 && size(vars) > size(code)
}

/// UEFI variables of each VM (boot order, keys...), and the firmware too if there is only one file.
pub fn vars_path(vm_dir: &Path) -> PathBuf {
    vm_dir.join("efi-vars.fd")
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
    vm_dir.join(format!("disk-{index}.qcow2"))
}

/// A disk file, ready to be opened.
#[derive(Clone, Debug, PartialEq)]
pub struct Drive {
    pub path: PathBuf,
    /// Past the cache of the host, if everything it consists of allows it.
    pub direct: bool,
    /// Name under which it has to ask for a replicated one.
    pub session: Option<String>,
    /// The disks of templates that it was made from.
    pub bases: Vec<PathBuf>,
    /// Where to read what it does not have yet, as an option of `-blockdev`.
    pub behind: Option<Value>,
}

/// On Windows the ports to control QEMU are chosen before it opens them, and in between another
/// program may take one. Its own words, for its control and disk ports; published ones say otherwise.
pub fn port_taken(error: &str) -> bool {
    error.contains("Failed to find an available port")
}

pub fn process_name(id: u32) -> String {
    format!("oxhive-{id}")
}

pub fn qmp_option(e: &Endpoint) -> String {
    match e {
        Endpoint::Tcp(port) => format!("tcp:127.0.0.1:{port},server=on,wait=off"),
        Endpoint::Unix(path) => format!("unix:{},server=on,wait=off", esc(Path::new(path))),
    }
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

/// The value of `-cpu`.
pub fn processor(model: &str, helps: &[&str]) -> String {
    std::iter::once(model).chain(helps.iter().copied()).collect::<Vec<_>>().join(",")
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
    let arm = s.arch() == Arch::Aarch64;
    let mut a: Vec<String> = Vec::new();
    let mut opt = |k: &str, v: String| a.extend([format!("-{k}"), v]);
    // On Windows QEMU chooses the port, and says which when asked.
    let at = |path: PathBuf| if cfg!(unix) { format!("path={}", esc(&path)) } else { "host=127.0.0.1,port=0".into() };

    opt("name", process_name(vm.id));
    if arm {
        arm::computer(accel).into_iter().for_each(|(k, v)| opt(k, v));
    } else if s.secure_boot {
        // Without this the guest could write the variables directly and turn it off.
        opt("machine", "q35,smm=on".into());
        opt("global", "driver=cfi.pflash01,property=secure,value=on".into());
        // Required by the firmware together with SMM; the guest cannot suspend to memory.
        opt("global", "ICH9-LPC.disable_s3=1".into());
    } else {
        opt("machine", "q35".into());
    }
    // Several -accel: QEMU uses the first one that works.
    // WHPX does not emulate well the real mode used by the BIOS: the VM stops when keys are pressed.
    let bios_on_whpx = |x: &str| s.firmware == Firmware::Bios && accel.len() > 1 && x == "whpx";
    for x in accel.iter().filter(|x| !arm && !bios_on_whpx(x)) {
        opt("accel", x.clone());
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
        opt("cpu", processor("max", if s.system == System::Windows { &WINDOWS_HELPS } else { &[] }));
    }
    opt("smp", s.cores.to_string());
    opt("m", format!("{}M", s.memory_mib));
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
    opt("parallel", "null".into());
    opt("monitor", "none".into());

    let (disk_base, cd_index) = match s.boot {
        Boot::Disk => (1, 100),
        Boot::Cdrom => (2, 1),
    };
    for (i, (d, drive)) in vm.disks.iter().zip(drives).enumerate() {
        // On any error the machine is paused with the request pending, instead of telling a guest
        // that would go on with a damaged file system. The reasons are in docs/STORAGE.md.
        let file = if oxhive_store::api::is_disk(&drive.path) { crate::manager::file_options(&drive.path, drive.session.as_deref()) } else { format!("file={}", esc(&drive.path)) };
        let direct = if drive.direct { "on" } else { "off" };
        let behind = match &drive.behind {
            Some(b) => {
                opt("blockdev", b.to_string());
                format!(",backing={}", b["node-name"].as_str().unwrap_or_default())
            }
            None => String::new(),
        };
        opt("drive", format!("if=none,id=disk{i},format=qcow2,discard=unmap,cache.direct={direct},cache.no-flush=off,werror=stop,rerror=stop,{file}{behind}"));
        let dev = match d.bus {
            Bus::Virtio => "virtio-blk-pci".to_string(),
            Bus::Sata => format!("ide-hd,bus=ide.{i}"),
        };
        opt("device", format!("{dev},drive=disk{i},bootindex={}", disk_base + i));
    }
    if let Some(iso) = &s.iso {
        let file = esc(&iso_dir.join(iso));
        opt("drive", format!("if=none,id=cd,media=cdrom,readonly=on,format=raw,file={file}"));
        if arm {
            arm::disc(cd_index).into_iter().for_each(|(k, v)| opt(k, v));
        } else {
            opt("device", format!("ide-cd,bus=ide.5,drive=cd,bootindex={cd_index}"));
        }
    }

    if s.networks.is_empty() {
        opt("nic", "none".into());
    }
    for c in &s.networks {
        let slot = c.slot.unwrap_or(0);
        let net = match &c.network {
            Network::User { forwards } => {
                let ports = forwards.iter().map(|f| format!(",hostfwd=tcp:127.0.0.1:{}-:{}", f.host, f.guest));
                format!("user,id=net{slot}{}", ports.collect::<String>())
            }
            Network::Bridge { bridge } => format!("bridge,id=net{slot},br={bridge}"),
            // It already exists and is connected; QEMU has no permission to create another.
            Network::Named { tap, .. } => {
                let name = tap.as_ref().map_or("unplugged", |t| &t.name);
                format!("tap,id=net{slot},ifname={name},script=no,downscript=no")
            }
        };
        // Tunnels between nodes leave less room, and larger packets would be lost silently.
        let mtu = match &c.network {
            Network::Named { tap: Some(t), .. } if t.mtu != 1500 => format!(",host_mtu={}", t.mtu),
            _ => String::new(),
        };
        opt("netdev", net);
        // Linux names its interfaces after the PCI position, so it must not depend on the other
        // cards either. The first one stays where QEMU has always put it.
        let place = match slot {
            0 if arm => arm::FIRST_CARD.into(),
            0 => String::new(),
            _ => format!(",addr={:#x}", 0xf + slot),
        };
        opt("device", format!("virtio-net-pci,netdev=net{slot},mac={}{place}{mtu}", vm.mac(c)));
    }
    if vm.guest.is_some() {
        // VirtIO because the kernels of cloud images often lack SATA. In a slot of its own, so
        // that adding or removing it does not rename the network cards of the guest.
        opt("drive", format!("if=none,id=seed,format=raw,readonly=on,file={}", esc(&seed_path(vm_dir))));
        opt("device", "virtio-blk-pci,drive=seed,addr=0xf".into());
    }
    // For the agent of the guest, whether it has one or not. It has a slot of its own for the same
    // reason. On Windows QEMU chooses the port, and says which when asked.
    opt("chardev", format!("socket,id={},{},server=on,wait=off", agent::CHARDEV, at(agent::socket_path(vm_dir))));
    opt("device", format!("virtio-serial-pci,id=serial,max_ports={},addr=0xe", 2 + s.screen.tools as u8));
    opt("device", format!("virtserialport,bus=serial.0,chardev={},name=org.qemu.guest_agent.0", agent::CHARDEV));
    if s.screen.tools {
        opt("chardev", format!("socket,id={TOOLS},{},server=on,wait=off", at(tools_path(vm_dir))));
        opt("device", format!("virtserialport,bus=serial.0,chardev={TOOLS},name=com.redhat.spice.0"));
    }
    a
}

/// Of the serial port.
pub fn text_path(vm_dir: &Path) -> PathBuf {
    vm_dir.join("serial.sock")
}

/// Of the port for the tools of the guest.
pub fn tools_path(vm_dir: &Path) -> PathBuf {
    vm_dir.join("tools.sock")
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

/// How `qemu-img create` calls a replicated disk.
const NBD: &str = "nbd+unix:///?socket=";

/// A qcow2 image as options.
pub fn image_options(path: &Path) -> String {
    format!("driver=qcow2,{}", crate::manager::file_options(path, None))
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
    let mut rest = args.into_iter().skip(1);
    while let Some(a) = rest.next() {
        if a == "-f" {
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
    let args = image_args(args);
    // Creating a replicated disk needs a connection that nobody can open for it, and reads nothing.
    let confine = if args.iter().any(|a| a.to_string_lossy().starts_with(NBD)) { crate::confine::Mode::Off } else { tools.confine };
    // The launcher creates it, because qemu-img cannot; if it fails, nothing must be left of it.
    let (reach, new) = reach::image_tool(&tools.templates, &args).await?;
    let mut cmd = Program::new(&tools.img, confine, reach);
    cmd.args(args).kill_on_drop(true);
    let out = cmd.output().await.context("could not run qemu-img");
    if !out.as_ref().is_ok_and(|o| o.status.success()) {
        apart(Duration::from_secs(5), move || new.iter().for_each(|p| drop(std::fs::remove_file(p)))).await;
    }
    let out = out?;
    if !out.status.success() {
        bail!("qemu-img: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(test)]
mod tests {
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
    fn builds_expected_arguments() {
        let vm = vm(r#"{"id":258,"disks":[{"size_gib":4},{"size_gib":1,"bus":"sata"}],"settings":{
            "name":"a","cores":3,"memory_mib":512,"iso":"x.iso","boot":"cdrom",
            "network":{"mode":"user","forwards":[{"host":2222,"guest":22}]}}}"#);
        let drives = ["a,b/0", "c/1"].map(|p| Drive { path: p.into(), direct: p == "c/1", session: None, bases: vec![], behind: None });
        let args = build_args(&vm, Path::new("x"), &drives, Path::new("iso"), &Endpoint::Tcp(9), &["tcg".into()], None);
        let s = args.join(" ");
        assert!(s.contains("-smp 3 -m 512M"));
        assert!(s.contains("file=a,,b"), "the comma in the path must be escaped: {s}");
        assert!(s.contains("cache.direct=off,cache.no-flush=off,werror=stop,rerror=stop,file=a") && s.contains("cache.direct=on,cache.no-flush=off,werror=stop,rerror=stop,file=c"));
        assert!(s.contains("virtio-blk-pci,drive=disk0,bootindex=2"));
        assert!(!s.contains("-boot"), "the firmware of a PC does not wait: {s}");
        assert!(s.contains("ide-hd,bus=ide.1,drive=disk1,bootindex=3"));
        assert!(s.contains("drive=cd,bootindex=1"));
        assert!(s.contains("hostfwd=tcp:127.0.0.1:2222-:22"));
        assert!(s.contains("mac=52:54:00:00:01:02"));
        assert!(s.contains("tcp:127.0.0.1:9,server=on"));
        assert!(s.contains("-device virtio-serial-pci,id=serial,max_ports=2,addr=0xe -device virtserialport,bus=serial.0,chardev=agent,name=org.qemu.guest_agent.0"), "{s}");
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
        assert_eq!(windows.replace(&processor("max", &WINDOWS_HELPS), "max"), args("", "kvm"), "nothing else changes");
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
        *tap = Some(crate::model::Tap { name: "oxt1".into(), mtu: 1450 });
        let s = args(&vm);
        assert!(s.contains("tap,id=net0,ifname=oxt1,script=no,downscript=no -device virtio-net-pci,netdev=net0,mac=52:54:00:00:00:64,host_mtu=1450"), "{s}");
    }

    #[test]
    fn each_card_has_its_own_network_and_place() {
        let vm = vm(r#"{"id":100,"disks":[],"settings":{"name":"a","cores":1,"memory_mib":64,"networks":[
            {"slot":1,"mode":"bridge","bridge":"br0"},{"slot":15,"mode":"user","forwards":[{"host":8000,"guest":80}]}]}}"#);
        let s = build_args(&vm, Path::new("d"), &[], Path::new("i"), &Endpoint::Tcp(9), &[], None).join(" ");
        assert!(s.contains("bridge,id=net1,br=br0 -device virtio-net-pci,netdev=net1,mac=52:54:00:10:00:64,addr=0x10"), "{s}");
        assert!(s.contains("user,id=net15,hostfwd=tcp:127.0.0.1:8000-:80 -device virtio-net-pci,netdev=net15,mac=52:54:00:f0:00:64,addr=0x1e"), "{s}");
        assert!(!s.contains("-nic"));
    }
}
