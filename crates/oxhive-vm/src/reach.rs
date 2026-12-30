//! What each program may touch, worked out from the definition of its machine. Nothing else says
//! it: a file that a machine needs and is not here does not exist for it.

use crate::confine::Reach;
use crate::manager::{apart, backing, is_replicated, normal, read_up_to};
use crate::model::{Network, Vm};
use crate::qemu::{Drive, seed_path, vars_path};
use anyhow::Context;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

const PATIENCE: Duration = Duration::from_secs(15);

/// Contents set aside during a backup, in the folder of the machine. They are created after it
/// starts, so it is the folder that is within its reach.
pub fn aside(vm_dir: &Path) -> PathBuf {
    vm_dir.join("aside")
}

pub fn screen(vm_dir: &Path) -> PathBuf {
    vm_dir.join("screen.png")
}

/// More than the largest screen takes without compressing.
const PICTURE: u64 = 128 << 20;

/// What QEMU wrote there, if it is a picture.
pub fn picture(file: &Path) -> std::io::Result<Vec<u8>> {
    let bytes = read_up_to(file, PICTURE)?;
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") { Ok(bytes) } else { Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "what QEMU drew is not a picture")) }
}

/// The QEMU of a machine.
pub fn machine(vm: &Vm, dir: &Path, drives: &[Drive], iso_dir: &Path, uefi_code: Option<&Path>, accel: &[String]) -> std::io::Result<Reach> {
    std::fs::create_dir_all(aside(dir))?;
    // Nothing is asked here of the drives where they are, which may not answer.
    let mut r = Reach {
        read: drives.iter().flat_map(|d| d.bases.clone()).collect(),
        write: drives.iter().map(|d| d.path.clone()).filter(|p| !is_replicated(p)).chain([aside(dir)]).collect(),
        new: vec![screen(dir)],
        ..Default::default()
    };
    if let Some(code) = uefi_code {
        r.read.push(code.into());
        r.write.push(vars_path(dir));
    }
    r.read.extend(vm.settings.iso.iter().map(|iso| iso_dir.join(iso)));
    r.read.extend(vm.guest.iter().map(|_| seed_path(dir)));
    r.usb = true;
    r.kvm = accel.iter().any(|a| a.starts_with("kvm"));
    if vm.settings.networks.iter().any(|c| matches!(c.network, Network::User { .. })) {
        r.nat = Some(vm.settings.forwards().map(|f| f.host).collect());
    }
    Ok(r)
}

/// A QEMU that opens these disks, and those they were made from.
pub async fn images(templates: &Templates, disks: Vec<PathBuf>, write: bool) -> anyhow::Result<Reach> {
    let t = templates.clone();
    apart(PATIENCE, move || within(&t, &disks, write)).await.context("the storage location does not answer")
}

fn within(templates: &Templates, disks: &[PathBuf], write: bool) -> Reach {
    // The replicated ones are not files, and depend on no other.
    let disks: Vec<PathBuf> = disks.iter().filter(|d| !is_replicated(d)).cloned().collect();
    let bases = disks.iter().flat_map(|d| bases(templates, d)).collect();
    let (read, write) = if write { (bases, disks.to_vec()) } else { ([bases, disks.to_vec()].concat(), vec![]) };
    Reach { read, write, ..Default::default() }
}

/// The swtpm of a machine. Its folder holds nothing else.
pub fn tpm(dir: &Path) -> Reach {
    Reach { own: vec![dir.join("tpm")], new: vec![dir.join("tpm.pid")], ..Default::default() }
}

/// What qemu-img is told to use, and which of those files are not there yet. Its arguments are
/// always ours; what the images say inside is not.
pub async fn image_tool(templates: &Templates, args: &[impl AsRef<OsStr>]) -> anyhow::Result<(Reach, Vec<PathBuf>)> {
    let args: Vec<OsString> = args.iter().map(|a| a.as_ref().to_owned()).collect();
    let t = templates.clone();
    let look = move || {
        let r = named(&t, &args.iter().map(OsString::as_os_str).collect::<Vec<_>>());
        let missing = r.new.iter().filter(|p| !crate::manager::is_volume(p) && !p.exists()).cloned().collect();
        (r, missing)
    };
    apart(PATIENCE, look).await.context("the storage location does not answer")
}

fn named(templates: &Templates, args: &[&OsStr]) -> Reach {
    let creates = args.first().is_some_and(|a| *a == "create" || *a == "convert");
    let only_read = args.first().is_some_and(|a| ["info", "measure", "map", "compare", "check"].iter().any(|r| a == r)) && !args.iter().any(|a| *a == "-r");
    let mut r = Reach::default();
    let mut add = |read: bool, path: PathBuf| {
        let more = within(templates, &[path], !read);
        r.read.extend(more.read);
        r.write.extend(more.write);
    };
    let target = args.iter().rev().map(Path::new).find(|p| p.is_absolute());
    let (mut before, mut new) = (OsStr::new(""), vec![]);
    for a in args {
        // The second one of a comparison does not have that before it.
        if before == "--image-opts" || a.as_encoded_bytes().starts_with(b"driver=") {
            for o in a.to_string_lossy().replace(",,", "\0").split(',') {
                if let Some(path) = o.strip_prefix("file.filename=").or(o.strip_prefix("filename=")).or(o.strip_prefix("file.file.filename=")) {
                    // One that is written over is the only one of those that a copy changes.
                    add(only_read || creates && before != "--target-image-opts", path.replace('\0', ",").into());
                }
            }
        } else if let Some(o) = a.to_str().and_then(|a| a.strip_prefix("json:")) {
            let o: serde_json::Value = serde_json::from_str(o).unwrap_or_default();
            if let Some(path) = o["file"]["filename"].as_str() {
                add(only_read, path.into());
            }
        } else if before == "-b" && a.is_empty() {
            // From now on it is not made from any other.
        } else if before == "-b" {
            // Named from the folder of the new disk.
            let folder = target.and_then(Path::parent).unwrap_or(Path::new("."));
            add(true, folder.join(a));
        } else if creates && Some(Path::new(a)) == target {
            new.push(a.into());
        } else if Path::new(a).is_absolute() {
            add(only_read, a.into());
        }
        before = a;
    }
    Reach { new, ..r }
}

/// The disks that a disk was made from. It is written in the disk, where a machine that took
/// control of its QEMU could name any file. So only disks of templates count, which are not
/// secret to whoever can make machines from them; QEMU cannot open anything else.
fn bases(templates: &Templates, disk: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = vec![];
    let mut disk = disk.to_path_buf();
    while let Some(base) = backing(&disk).ok().flatten().map(|b| normal(&b)) {
        if out.contains(&base) || !templates.have(&base) {
            break;
        }
        out.push(base.clone());
        disk = base;
    }
    out
}

type Which = dyn Fn(&Path) -> bool + Send + Sync;

/// Tells the disks of templates from any other file.
#[derive(Clone, Default)]
pub struct Templates(Option<Arc<Which>>);

impl Templates {
    pub fn new(have: impl Fn(&Path) -> bool + Send + Sync + 'static) -> Self {
        Self(Some(Arc::new(have)))
    }

    fn have(&self, disk: &Path) -> bool {
        self.0.as_ref().is_some_and(|f| f(disk))
    }
}

impl std::fmt::Debug for Templates {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Templates")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("oxhive-reach-{}", crate::auth::random_hex(6).unwrap()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::canonicalize(dir).unwrap()
    }

    /// The header of a disk made from another one.
    fn disk(path: &Path, base: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut d = b"QFI\xfb\0\0\0\x03".to_vec();
        d.extend(104u64.to_be_bytes());
        d.extend((base.len() as u32).to_be_bytes());
        d.resize(104, 0);
        d.extend(base.bytes());
        std::fs::write(path, d).unwrap();
    }

    #[test]
    fn a_disk_only_brings_along_those_of_templates() {
        let vms = folder();
        let at = |id: u32| crate::qemu::disk_path(&vms.join(id.to_string()), 0);
        // On another drive, so its whole path is written.
        let far = vms.join("drive/server/base-0.qcow2");
        let all = [far.clone(), at(101)];
        let t = Templates::new(move |f| all.iter().any(|a| a == f));
        disk(&far, "");
        disk(&at(101), &far.to_string_lossy());
        disk(&at(102), "../101/disk-0.qcow2");
        assert_eq!(bases(&t, &at(102)), [at(101), far.clone()]);
        assert!(bases(&Templates::default(), &at(102)).is_empty());
        // What a machine that controls its QEMU would write in its own disk.
        for name in ["../102/disk-0.qcow2", "../../users.json", "../101/config.json", "json:{\"driver\":\"file\"}", "../103/disk-0.qcow2"] {
            disk(&at(103), name);
            assert!(bases(&t, &at(103)).is_empty(), "{name}");
        }
        std::fs::remove_dir_all(vms).unwrap();
    }

    #[test]
    fn a_machine_reaches_its_own_files() {
        let dir = folder();
        let vm: Vm = serde_json::from_value(serde_json::json!({ "id": 100, "disks": [{ "size_gib": 1 }], "settings": {
            "name": "a", "cores": 1, "memory_mib": 64, "iso": "x.iso", "networks": [{ "slot": 0, "mode": "user", "forwards": [{ "host": 2222, "guest": 22 }] }] } })).unwrap();
        // Of a location only its file, never the folder.
        let drive = Drive { path: "/far/oxhive-disks/me/a.qcow2".into(), direct: true, keeps: false, session: None, bases: vec!["/other/oxhive-disks/me/base.qcow2".into()], behind: None, key: None };
        let r = machine(&vm, &dir, std::slice::from_ref(&drive), Path::new("/iso"), Some(Path::new("/code.fd")), &["kvm".into()]).unwrap();
        assert_eq!(r.read, [&drive.bases[0], Path::new("/code.fd"), &Path::new("/iso").join("x.iso")]);
        assert_eq!((r.write, r.new), (vec![drive.path.clone(), aside(&dir), vars_path(&dir)], vec![screen(&dir)]));
        assert_eq!((r.kvm, r.nat, r.own), (true, Some(vec![2222]), vec![]));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn qemu_img_reaches_what_it_is_told_to_use() {
        let image_tool = |args: &[&str]| named(&Templates::new(|f| f == Path::new("/v/100/disk-0.qcow2")), &args.iter().map(OsStr::new).collect::<Vec<_>>());
        let r = image_tool(&["info", "--output=json", "/a/disk-0.qcow2"]);
        assert_eq!((r.read, r.write), (vec!["/a/disk-0.qcow2".into()], vec![]));
        let r = image_tool(&["snapshot", "-c", "a", "--image-opts", "driver=qcow2,file.driver=file,file.filename=/a/disk-0.qcow2"]);
        assert!(r.read.is_empty() && r.write == [PathBuf::from("/a/disk-0.qcow2")]);
        let r = image_tool(&["create", "-q", "-f", "qcow2", "-b", "../100/disk-0.qcow2", "-F", "qcow2", "/v/x/disk-0.qcow2"]);
        assert_eq!((r.read, r.write, r.new), (vec!["/v/x/../100/disk-0.qcow2".into()], vec![], vec!["/v/x/disk-0.qcow2".into()]));
        let r = image_tool(&["convert", "-O", "qcow2", "--image-opts", "driver=raw,file.driver=file,file.filename=/i/a,,b.img", "/v/x/disk-0.qcow2"]);
        assert_eq!((r.read, r.write, r.new), (vec!["/i/a,b.img".into()], vec![], vec!["/v/x/disk-0.qcow2".into()]));
        let r = image_tool(&["convert", "-n", "--image-opts", "driver=qcow2,file.driver=file,file.filename=/i/a.qcow2", "--target-image-opts", "driver=qcow2,file.driver=file,file.filename=/v/x/disk-0.qcow2"]);
        assert_eq!((r.read, r.write, r.new), (vec!["/i/a.qcow2".into()], vec!["/v/x/disk-0.qcow2".into()], vec![]), "over one that is there");
        let r = image_tool(&["compare", "-p", "--image-opts", "driver=raw,file.driver=file,file.filename=/i/a.img", "driver=qcow2,file.driver=file,file.filename=/v/x/disk-0.qcow2"]);
        assert_eq!((r.read, r.write, r.new), (vec!["/i/a.img".into(), "/v/x/disk-0.qcow2".into()], vec![], vec![]));
        let r = image_tool(&["resize", "-q", "-f", "qcow2", "/v/x/disk-0.qcow2", "9G"]);
        assert_eq!((r.read, r.write, r.new), (vec![], vec!["/v/x/disk-0.qcow2".into()], vec![]), "one that is gone is not made up");
        let r = image_tool(&["map", "-U", "--output=json", r#"json:{"driver":"qcow2","backing":null,"file":{"driver":"file","filename":"/a/disk-0.qcow2"}}"#]);
        assert_eq!((r.read, r.write), (vec!["/a/disk-0.qcow2".into()], vec![]));
        // An encrypted one, that has to be told everything.
        let r = image_tool(&["resize", "--object", "secret,id=key,file=/dev/fd/9", "-q", "--image-opts", "driver=qcow2,encrypt.key-secret=key,file.driver=file,file.filename=/v/x/disk-0.qcow2", "9G"]);
        assert_eq!((r.read, r.write, r.new), (vec![], vec!["/v/x/disk-0.qcow2".into()], vec![]));
        let r = image_tool(&["rebase", "-u", "-f", "qcow2", "-b", "", "/v/x/disk-0.qcow2"]);
        assert_eq!((r.read, r.write, r.new), (vec![], vec!["/v/x/disk-0.qcow2".into()], vec![]), "not the folder either");
        let r = image_tool(&["map", "--output=json", "--image-opts", "driver=nbd,server.type=unix,server.path=/v/nbd.sock,export=disk0"]);
        assert_eq!(r, Reach::default());
        let r = image_tool(&["map", "-U", r#"json:{"driver":"qcow2","file":{"driver":"file","filename":"/a/disk-0.qcow2"}}"#]);
        assert_eq!((r.read, r.write), (vec!["/a/disk-0.qcow2".into()], vec![]));
        let r = image_tool(&["rebase", "-u", "-f", "qcow2", "-b", "", "/a/disk-0.qcow2"]);
        assert_eq!((r.read, r.write), (vec![], vec!["/a/disk-0.qcow2".into()]));
    }
}
