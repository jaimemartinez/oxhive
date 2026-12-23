//! Construcción de la línea de órdenes de QEMU y llamadas a qemu-img.

use crate::model::{Boot, Bus, Network, Vm};
use crate::qmp::Endpoint;
use anyhow::{Context, Result, bail};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::process::Command;

#[derive(Clone, Debug)]
pub struct Tools {
    pub system: PathBuf,
    pub img: PathBuf,
}

impl Tools {
    /// Busca QEMU en `dir`, después en el PATH y por último en la ruta habitual de Windows.
    pub fn find(dir: Option<&Path>) -> Result<Self> {
        let exe = |n: &str| format!("{n}{}", std::env::consts::EXE_SUFFIX);
        let dirs: Vec<PathBuf> = match dir {
            Some(d) => vec![d.to_path_buf()],
            None => std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
                .chain([PathBuf::from(r"C:\Program Files\qemu")])
                .collect(),
        };
        dirs.iter()
            .map(|d| Tools { system: d.join(exe("qemu-system-x86_64")), img: d.join(exe("qemu-img")) })
            .find(|t| t.system.is_file() && t.img.is_file())
            .context("No encuentro qemu-system-x86_64 y qemu-img; indica su carpeta con --qemu-dir")
    }
}

/// En las opciones de QEMU una coma literal se escribe doble.
fn esc(p: &Path) -> String {
    p.to_string_lossy().replace(',', ",,")
}

pub fn disk_path(vm_dir: &Path, index: usize) -> PathBuf {
    vm_dir.join(format!("disk-{index}.qcow2"))
}

pub fn process_name(id: u32) -> String {
    format!("oxhive-{id}")
}

pub fn build_args(vm: &Vm, vm_dir: &Path, iso_dir: &Path, qmp: &Endpoint, accel: &[String]) -> Vec<String> {
    let s = &vm.settings;
    let mut a: Vec<String> = Vec::new();
    let mut opt = |k: &str, v: String| a.extend([format!("-{k}"), v]);

    opt("name", process_name(vm.id));
    opt("machine", "q35".into());
    // Varias -accel: QEMU usa la primera que funcione.
    for x in accel {
        opt("accel", x.clone());
    }
    if accel.first().is_some_and(|x| x == "kvm") {
        opt("cpu", "max".into());
    }
    opt("smp", s.cores.to_string());
    opt("m", format!("{}M", s.memory_mib));
    opt("display", "none".into());
    opt("vga", "std".into());
    opt("device", "qemu-xhci".into());
    opt("device", "usb-tablet".into());
    opt(
        "qmp",
        match qmp {
            Endpoint::Tcp(port) => format!("tcp:127.0.0.1:{port},server=on,wait=off"),
            Endpoint::Unix(path) => format!("unix:{},server=on,wait=off", esc(Path::new(path))),
        },
    );

    let (disk_base, cd_index) = match s.boot {
        Boot::Disk => (1, 100),
        Boot::Cdrom => (2, 1),
    };
    for (i, d) in vm.disks.iter().enumerate() {
        let file = esc(&disk_path(vm_dir, i));
        opt("drive", format!("if=none,id=disk{i},format=qcow2,discard=unmap,file={file}"));
        let dev = match d.bus {
            Bus::Virtio => "virtio-blk-pci".to_string(),
            Bus::Sata => format!("ide-hd,bus=ide.{i}"),
        };
        opt("device", format!("{dev},drive=disk{i},bootindex={}", disk_base + i));
    }
    if let Some(iso) = &s.iso {
        let file = esc(&iso_dir.join(iso));
        opt("drive", format!("if=none,id=cd,media=cdrom,readonly=on,format=raw,file={file}"));
        opt("device", format!("ide-cd,bus=ide.5,drive=cd,bootindex={cd_index}"));
    }

    // MAC estable derivada del id, en el rango localmente administrado de QEMU.
    let [_, b1, b2, b3] = vm.id.to_be_bytes();
    let nic = format!("virtio-net-pci,netdev=net0,mac=52:54:00:{b1:02x}:{b2:02x}:{b3:02x}");
    match &s.network {
        Network::None => opt("nic", "none".into()),
        Network::User { forwards } => {
            let mut n = "user,id=net0".to_string();
            for f in forwards {
                n += &format!(",hostfwd=tcp:127.0.0.1:{}-:{}", f.host, f.guest);
            }
            opt("netdev", n);
            opt("device", nic);
        }
        Network::Bridge { bridge } => {
            opt("netdev", format!("bridge,id=net0,br={bridge}"));
            opt("device", nic);
        }
    }
    a
}

/// Evita que se abra una consola y que Ctrl+C en el servidor llegue a las VMs.
pub fn detach(cmd: &mut Command) {
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000 | 0x0000_0200); // CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP
    #[cfg(unix)]
    cmd.process_group(0);
}

/// Impide que las VMs hereden la salida del servidor: en Windows la mantendrían abierta
/// después de cerrarlo y bloquearían a quien la esté leyendo.
pub fn keep_stdio_private() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};
        use windows_sys::Win32::System::Console::{GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE};
        for id in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
            // SAFETY: solo cambia un indicador del descriptor propio; si no es válido, la llamada falla sin efecto.
            unsafe { SetHandleInformation(GetStdHandle(id), HANDLE_FLAG_INHERIT, 0) };
        }
    }
}

pub async fn img<S: AsRef<OsStr>>(tools: &Tools, args: impl IntoIterator<Item = S>) -> Result<String> {
    let mut cmd = Command::new(&tools.img);
    cmd.args(args).stdin(Stdio::null());
    detach(&mut cmd);
    let out = cmd.output().await.context("no se pudo ejecutar qemu-img")?;
    if !out.status.success() {
        bail!("qemu-img: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vm(json: &str) -> Vm {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn builds_expected_arguments() {
        let vm = vm(r#"{"id":258,"disks":[{"size_gib":4},{"size_gib":1,"bus":"sata"}],"settings":{
            "name":"a","cores":3,"memory_mib":512,"iso":"x.iso","boot":"cdrom",
            "network":{"mode":"user","forwards":[{"host":2222,"guest":22}]}}}"#);
        let args = build_args(&vm, Path::new("a,b"), Path::new("iso"), &Endpoint::Tcp(9), &["tcg".into()]);
        let s = args.join(" ");
        assert!(s.contains("-smp 3 -m 512M"));
        assert!(s.contains("file=a,,b"), "la coma de la ruta debe ir escapada: {s}");
        assert!(s.contains("virtio-blk-pci,drive=disk0,bootindex=2"));
        assert!(s.contains("ide-hd,bus=ide.1,drive=disk1,bootindex=3"));
        assert!(s.contains("drive=cd,bootindex=1"));
        assert!(s.contains("hostfwd=tcp:127.0.0.1:2222-:22"));
        assert!(s.contains("mac=52:54:00:00:01:02"));
        assert!(s.contains("tcp:127.0.0.1:9,server=on"));
    }

    #[test]
    fn no_network_adds_no_card() {
        let vm = vm(r#"{"id":100,"disks":[],"settings":{"name":"a","cores":1,"memory_mib":64,"network":{"mode":"none"}}}"#);
        let s = build_args(&vm, Path::new("d"), Path::new("i"), &Endpoint::Tcp(9), &[]).join(" ");
        assert!(s.contains("-nic none") && !s.contains("netdev"));
    }
}
