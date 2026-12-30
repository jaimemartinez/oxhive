//! Containers with programs for ARM on a node with an Intel or AMD processor. The kernel gives each of those programs to QEMU,
//! which translates it as one more process of the container, with its user, its limits and its list of calls.
//!
//! Who translates is said only inside the container: since version 6.7 of Linux, each group of users has its own list. That of the
//! node is never touched, and nothing of it runs differently.

use crate::platform::Platform;
use rustix::fs::{Mode, OFlags, ResolveFlags};
use rustix::mount::{FsMountFlags, FsOpenFlags, MountAttrFlags, MoveMountFlags};
use std::fs::File;
use std::io::{Error, Read, Result, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

/// Where the kernel looks at it. No process of the container reaches it afterwards: it is covered when it starts.
pub const PLACE: &str = "/proc/sys/fs/binfmt_misc";
/// Of the optional package oxhive-qemu-arm (packaging/qemu/README.md).
const FASTER: &str = "/usr/lib/oxhive-qemu";
const PROC: i64 = 0x9fa0;

/// What the kernel sees in the first bytes of each program: the class of the file and the machine.
fn of(p: &Platform) -> Option<(&'static str, u8, u8)> {
    match p.architecture {
        "arm64" => Some(("aarch64", 2, 0xb7)),
        "arm" => Some(("arm", 1, 0x28)),
        _ => None,
    }
}

/// It has to carry all it needs: inside there is none of the libraries of the node.
fn alone(path: &Path) -> bool {
    let read = || -> Result<bool> {
        let mut f = File::open(path)?;
        let mut h = [0; 64];
        f.read_exact(&mut h)?;
        let long = |b: &[u8]| u64::from_le_bytes(b.try_into().expect("8 bytes"));
        let short = |at: usize| u16::from_le_bytes([h[at], h[at + 1]]);
        // Of 64 bits, with its parts described in 56 bytes each.
        if h[..5] != *b"\x7fELF\x02" || short(54) != 56 || short(56) > 64 {
            return Ok(false);
        }
        f.seek(SeekFrom::Start(long(&h[32..40])))?;
        let mut parts = vec![0; 56 * usize::from(short(56))];
        f.read_exact(&mut parts)?;
        // The third kind is the name of who loads its libraries.
        Ok(!parts.chunks(56).any(|p| p[..4] == [3, 0, 0, 0]))
    };
    read().unwrap_or(false)
}

/// The faster ones are of the same version as those of the distribution, or a later correction in these goes before being fast.
fn faster(folder: &Path, status: &str) -> bool {
    let Ok(made) = std::fs::read_to_string(folder.join("made-from")) else { return false };
    status.split("\n\n").all(|p| {
        let of = |k: &str| p.lines().find_map(|l| l.strip_prefix(k)).unwrap_or_default();
        !["qemu-user", "qemu-user-static", "qemu-system-arm"].contains(&of("Package: ")) || !of("Status: ").ends_with(" installed") || of("Version: ") == made.trim()
    })
}

fn translator(p: &Platform) -> Option<PathBuf> {
    let (name, ..) = of(p)?;
    let own = faster(Path::new(FASTER), &std::fs::read_to_string("/var/lib/dpkg/status").unwrap_or_default()).then(|| format!("{FASTER}/qemu-{name}"));
    own.into_iter().chain([format!("/usr/bin/qemu-{name}"), format!("/usr/bin/qemu-{name}-static")]).map(PathBuf::from).find(|p| alone(p))
}

fn since(release: &str, wanted: (u32, u32)) -> bool {
    let mut n = release.split(|c: char| !c.is_ascii_digit()).map(|n| n.parse().unwrap_or(0));
    (n.next().unwrap_or(0), n.next().unwrap_or(0)) >= wanted
}

/// What this node lacks for it.
pub fn missing(p: &Platform) -> Option<String> {
    let release = std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
    if !since(&release, (6, 7)) {
        return Some(format!("it needs Linux 6.7 or later, which can say who translates its programs only inside a container, and this node has {}", release.trim()));
    }
    translator(p).is_none().then(|| "nothing here translates its programs. Install qemu-user, or oxhive-qemu-arm, which is faster".into())
}

/// What the runtime runs inside a container of this platform, before its programs begin.
pub fn hook(p: &Platform, exe: &Path, root: &Path) -> Option<serde_json::Value> {
    let (name, ..) = of(p)?;
    let with = translator(p)?;
    Some(serde_json::json!({ "createContainer": [{ "path": exe, "args": [exe, "translate", root, name, with], "env": [], "timeout": 30 }] }))
}

/// The line of the kernel's list. It keeps the file open (F), so inside nobody sees it nor needs it; P: the program is told the
/// name that it was called by; O: also those that may be run and not read. Without C, which would give a program the user of its file.
fn line(name: &str, with: &Path) -> Option<String> {
    let (_, class, machine) = ["linux/arm64", "linux/arm/v7"].iter().filter_map(|p| of(&crate::platform::parse(p).ok()?)).find(|(n, ..)| *n == name)?;
    let with = with.to_str().filter(|w| w.starts_with('/') && !w.contains(':'))?;
    let (zeros, any) = (r"\x00".repeat(8), r"\xff".repeat(7));
    Some(format!(r":oxhive:M::\x7fELF\x0{class}\x01\x01\x00{zeros}\x02\x00\x{machine:02x}\x00:{any}\x00{any}\xff\xfe\xff\xff\xff:{with}:POF"))
}

/// Already with the users of the container and in its folders, and still with nothing of it running.
pub fn enter(root: &Path, name: &str, with: &Path) -> Result<()> {
    let line = line(name, with).ok_or_else(|| Error::other("there is no such translator"))?;
    // This also brings the part of the kernel that does it, if it was not there.
    let fs = rustix::mount::fsopen("binfmt_misc", FsOpenFlags::FSOPEN_CLOEXEC)?;
    rustix::mount::fsconfig_create(&fs)?;
    let list = rustix::mount::fsmount(&fs, FsMountFlags::FSMOUNT_CLOEXEC, MountAttrFlags::MOUNT_ATTR_NOSUID | MountAttrFlags::MOUNT_ATTR_NODEV | MountAttrFlags::MOUNT_ATTR_NOEXEC)?;
    let register = rustix::fs::openat(&list, "register", OFlags::WRONLY | OFlags::CLOEXEC, Mode::empty())?;
    File::from(register).write_all(line.as_bytes())?;
    rustix::mount::fsconfig_set_flag(&fs, "ro")?;
    rustix::mount::fsconfig_reconfigure(&fs)?;
    // The folders are of the image: no link of it is followed, and the place has to be of the kernel.
    let root = File::open(root)?;
    let at = rustix::fs::openat2(&root, &PLACE[1..], OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC, Mode::empty(), ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS)?;
    if rustix::fs::fstatfs(&at)?.f_type as i64 != PROC {
        return Err(Error::other("its /proc is not that of the kernel"));
    }
    rustix::mount::move_mount(&list, "", &at, "", MoveMountFlags::MOVE_MOUNT_F_EMPTY_PATH | MoveMountFlags::MOVE_MOUNT_T_EMPTY_PATH)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::parse;

    #[test]
    fn the_kernel_is_told_which_programs_and_who() {
        let l = line("aarch64", Path::new("/usr/bin/qemu-aarch64")).unwrap();
        assert_eq!(l, r":oxhive:M::\x7fELF\x02\x01\x01\x00\x00\x00\x00\x00\x00\x00\x00\x00\x02\x00\xb7\x00:\xff\xff\xff\xff\xff\xff\xff\x00\xff\xff\xff\xff\xff\xff\xff\xff\xfe\xff\xff\xff:/usr/bin/qemu-aarch64:POF");
        assert!(line("arm", Path::new("/q")).unwrap().contains(r"ELF\x01") && line("arm", Path::new("/q")).unwrap().contains(r"\x02\x00\x28\x00:"));
        for (name, with) in [("x86_64", "/q"), ("arm", "q"), ("arm", "/a:b")] {
            assert_eq!(line(name, Path::new(with)), None);
        }
        assert!(hook(&parse("linux/amd64").unwrap(), Path::new("/x"), Path::new("/r")).is_none() && hook(&parse("linux/386").unwrap(), Path::new("/x"), Path::new("/r")).is_none());
    }

    #[test]
    fn only_from_the_kernel_that_keeps_it_inside() {
        for (r, good) in [("6.12.57+deb13-amd64\n", true), ("6.7.0", true), ("6.6.99", false), ("6.1.0-41-amd64", false), ("7.0", true), ("10.1.2", true), ("", false)] {
            assert_eq!(since(r, (6, 7)), good, "{r}");
        }
    }

    #[test]
    fn a_correction_goes_before_being_fast() {
        let dir = std::env::temp_dir().join(format!("oxhive-translate-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!faster(&dir, ""));
        std::fs::write(dir.join("made-from"), "1:10.0.13\n").unwrap();
        let with = |state: &str, v: &str| faster(&dir, &format!("Package: a\nStatus: install ok installed\nVersion: 2\n\nPackage: qemu-user\nStatus: {state}\nVersion: {v}\n"));
        assert!(faster(&dir, "") && with("install ok installed", "1:10.0.13") && !with("install ok installed", "1:10.0.14") && with("deinstall ok config-files", "1:10.0.2"));
        std::fs::write(dir.join("text"), "#!/bin/sh\n").unwrap();
        assert!(!alone(&dir.join("text")) && !alone(&dir.join("absent")));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
