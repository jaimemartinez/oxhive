//! Machines from disk images made elsewhere.
//!
//! An image is hostile until proven otherwise. Several formats can name other files, and QEMU
//! would open them: the headers are read here first, and QEMU is always told the format.

use super::backup::{Busy, Job, blocking};
use super::origin::{Kept, is_backup_name};
use super::template::Copy;
use super::*;
use crate::model::{Bus, CardModel, startable};
use crate::seed::NewGuest;
use anyhow::{bail, ensure};
use ends::End;
use std::io::{Read, Seek, SeekFrom};

mod ends;
pub(crate) use ends::disc as disc_cut;

const KINDS: [&str; 8] = [".qcow2", ".img", ".raw", ".vmdk", ".vdi", ".vhd", ".vhdx", ".ova"];
const MAX_OVF: u64 = 1 << 20;
const MAX_FILES: usize = 64;

/// Whatever is absent comes from the image or, failing that, gets a common value.
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewImport {
    #[serde(default)]
    pub id: Option<u32>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub cores: Option<u32>,
    #[serde(default)]
    pub memory_mib: Option<u64>,
    #[serde(default)]
    pub firmware: Option<Firmware>,
    /// The processor that what is inside is for: an image does not say it.
    #[serde(default)]
    pub arch: Option<Arch>,
    /// SATA by default: a system installed elsewhere may lack the VirtIO drivers. In those for ARM, VirtIO.
    #[serde(default)]
    pub bus: Option<Bus>,
    #[serde(default)]
    pub guest: Option<NewGuest>,
    /// One for all the disks or one for each; if empty, the data folder.
    #[serde(default)]
    pub locations: Vec<Option<String>>,
    /// Only to rescue what there is of an image that is cut short: what is missing becomes zeros. Without it, it is refused.
    #[serde(default)]
    pub missing_as_zeros: bool,
    /// If nobody says it, like the image.
    #[serde(default)]
    pub encrypted: Option<bool>,
    /// Its network cards, already checked, if they were chosen.
    #[serde(skip)]
    pub networks: Option<Vec<crate::model::Card>>,
}

/// How each upload ends, while its length and its date are the same.
#[derive(Default)]
pub(super) struct Looks(Mutex<BTreeMap<String, (u64, std::time::SystemTime, Look)>>);

#[derive(Clone)]
enum Look {
    Going,
    Done(Value),
}

/// A file, or a piece of one.
#[derive(Clone, Debug)]
struct Part {
    path: PathBuf,
    at: u64,
    len: u64,
}

#[derive(Debug, Default, PartialEq)]
struct Machine {
    name: Option<String>,
    cores: Option<u32>,
    memory_mib: Option<u64>,
    uefi: bool,
    /// File that holds each disk, if any, and its declared size.
    disks: Vec<(Option<String>, u64)>,
    /// How long each file was when it was made, if it says so.
    lengths: BTreeMap<String, u64>,
    /// All the files that it names, disks or not, with the same.
    files: Vec<(String, Option<u64>)>,
    own: Own,
}

/// What our own exports say besides, which the format has no words for.
#[derive(Debug, Default, PartialEq)]
struct Own {
    arch: Option<Arch>,
    /// Of each disk. If there are more disks, the last one is for them.
    buses: Vec<Bus>,
    system: Option<crate::model::System>,
    secure_boot: bool,
    tpm: bool,
    /// Its cards were in ports. Its system calls them by their place.
    ports: bool,
    /// The one that its system knows.
    card: Option<CardModel>,
    os: Option<String>,
}

/// The same card that another platform says that it had, if there is one here. VMware, Proxmox VE, VirtualBox and libvirt have their own words.
pub(super) fn card_of(was: &str) -> Option<CardModel> {
    let was = was.to_ascii_lowercase();
    let is = |all: &[&str]| all.iter().any(|k| was.contains(k));
    Some(match () {
        _ if is(&["virtio"]) => CardModel::Virtio,
        _ if is(&["vmxnet3"]) => CardModel::Vmxnet3,
        _ if is(&["e1000e", "82574"]) => CardModel::E1000e,
        _ if is(&["e1000", "8254"]) => CardModel::E1000,
        _ if is(&["8139"]) => CardModel::Rtl8139,
        _ => return None,
    })
}

/// The card here for a system that had `was` in another platform: that one, or the nearest that its system may know. A card with a
/// driver has network from the first moment. Nothing for VirtIO, or if it is not known.
pub(super) fn card_for(was: &str) -> Option<CardModel> {
    if was.is_empty() {
        return None;
    }
    let near = || if ["sriov", "e1000", "igb", "hyperv", "synthetic", "vmxnet"].iter().any(|k| was.to_ascii_lowercase().contains(k)) { CardModel::E1000e } else { CardModel::Rtl8139 };
    Some(card_of(was).unwrap_or_else(near)).filter(|m| *m != CardModel::Virtio)
}

/// What another platform says of a machine whose disks come apart.
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Facts {
    pub name: String,
    pub cores: u32,
    pub memory_mib: u64,
    pub uefi: bool,
    pub secure_boot: bool,
    pub tpm: bool,
    pub windows: bool,
    /// For all the disks, if it does not say it of each one: what an earlier version wrote, and reads.
    pub bus: Bus,
    #[serde(default)]
    pub buses: Vec<Bus>,
    /// See `card_for`.
    #[serde(default)]
    pub card: Option<CardModel>,
    /// Of `systems`, if what it says there is one of them.
    #[serde(default)]
    pub os: Option<String>,
    /// Of each disk there, if it is known.
    pub sizes: Vec<Option<u64>>,
}

impl Facts {
    fn machine(&self) -> Machine {
        let system = self.windows.then_some(crate::model::System::Windows);
        let buses = if self.buses.is_empty() { vec![self.bus] } else { self.buses.clone() };
        let own = Own { arch: None, buses, system, secure_boot: self.secure_boot, tpm: self.tpm, ports: false, card: self.card, os: self.os.clone() };
        Machine { name: Some(self.name.clone()), cores: Some(self.cores), memory_mib: Some(self.memory_mib), uefi: self.uefi, disks: vec![], lengths: BTreeMap::new(), files: vec![], own }
    }

    /// Whether it could be a machine here.
    pub fn settings(&self, m: &Manager, new: &NewImport) -> Result<Settings> {
        m.settings_of(&self.machine(), "", new)
    }
}

/// What will be made of an upload.
struct Plan {
    machine: Machine,
    /// Those that the disks should have, when somebody else says it.
    sizes: Vec<Option<u64>>,
    /// Driver and contents of each disk; none for an empty one.
    disks: Vec<Option<(&'static str, Part)>>,
    /// The files that the archive gives the sum of: algorithm, sum and which one.
    sums: Vec<(Sum, Vec<u8>, String, Part)>,
    /// The disks were made here for this machine: they are moved instead of copied where that is possible.
    ours: bool,
    /// The memory of the firmware that it had, for what it starts from.
    vars: Option<Vec<u8>>,
    /// One that a node of Oxhive encrypted.
    locked: Option<oxhive_keys::tag::Head>,
    /// An archive without the mark of its end, and whether it has the sums of all its disks.
    unmarked: Option<bool>,
}

/// Of a backup that was opened when it arrived.
fn opened(dir: &Path) -> anyhow::Result<Plan> {
    let facts = Kept::open(dir).context("it is not whole")?.facts;
    let one = |n| {
        let part = Part::whole(&Kept::disk(dir, n))?;
        anyhow::Ok(Some((part.driver(false, false)?, part)))
    };
    let disks = (0..facts.sizes.len()).map(one).collect::<anyhow::Result<_>>()?;
    Ok(Plan { machine: facts.machine(), sizes: facts.sizes, disks, sums: vec![], ours: true, vars: Kept::vars(dir), locked: None, unmarked: None })
}

/// Whether a file can go from one to the other without being copied.
pub(super) fn same_drive(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    return matches!((a.metadata(), b.metadata()), (Ok(a), Ok(b)) if std::os::unix::fs::MetadataExt::dev(&a) == std::os::unix::fs::MetadataExt::dev(&b));
    #[cfg(not(unix))]
    return a.components().next() == b.components().next();
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Sum {
    Sha1,
    Sha256,
    Sha512,
}

/// The lines `SHA256(name)= sum` of a manifest. What is not one is left out: it says nothing.
fn manifest(text: &str) -> Vec<(Sum, Vec<u8>, String)> {
    let one = |line: &str| {
        let (kind, rest) = line.trim().split_once('(')?;
        let (name, sum) = rest.rsplit_once(')')?;
        let (kind, len) = match kind.trim().to_ascii_uppercase().replace('-', "").as_str() {
            "SHA1" => (Sum::Sha1, 20),
            "SHA256" => (Sum::Sha256, 32),
            "SHA512" => (Sum::Sha512, 64),
            _ => return None,
        };
        let sum = sum.trim_start().strip_prefix('=')?.trim();
        if sum.len() != len * 2 || !sum.is_ascii() {
            return None;
        }
        let bytes = (0..len).map(|i| u8::from_str_radix(&sum[i * 2..i * 2 + 2], 16).ok()).collect::<Option<Vec<_>>>()?;
        Some((kind, bytes, name.to_string()))
    };
    text.lines().filter_map(one).collect()
}

/// Whether what arrived is what was sent. It is not a signature: it says nothing of who did it.
fn verify(sums: &[(Sum, Vec<u8>, String, Part)], busy: &Busy) -> anyhow::Result<()> {
    fn whole<D: sha2::Digest>(part: &Part, busy: &Busy, before: u64) -> anyhow::Result<Vec<u8>> {
        let (mut sum, mut at) = (D::new(), 0);
        let mut f = std::fs::File::open(&part.path)?;
        f.seek(SeekFrom::Start(part.at))?;
        let mut buf = vec![0; 1 << 20];
        while at < part.len {
            ensure!(!busy.cancelled(), "Import cancelled");
            let n = (part.len - at).min(buf.len() as u64) as usize;
            f.read_exact(&mut buf[..n])?;
            sum.update(&buf[..n]);
            at += n as u64;
            busy.done.store(before + at, Ordering::Relaxed);
        }
        Ok(sum.finalize().to_vec())
    }
    busy.total.store(sums.iter().map(|s| s.3.len).sum(), Ordering::Relaxed);
    let mut before = 0;
    for (kind, want, name, part) in sums {
        let got = match kind {
            Sum::Sha1 => whole::<sha1::Sha1>(part, busy, before)?,
            Sum::Sha256 => whole::<sha2::Sha256>(part, busy, before)?,
            Sum::Sha512 => whole::<sha2::Sha512>(part, busy, before)?,
        };
        ensure!(got == *want, "{name:?} is not what its manifest says: the file is damaged or was changed. Download it or export it again");
        before += part.len;
    }
    Ok(())
}

pub fn check_image_name(name: &str) -> Result<()> {
    let lower = name.to_ascii_lowercase();
    if is_safe_name(name, 128) && KINDS.iter().any(|k| lower.ends_with(k)) {
        return Ok(());
    }
    Err(Error::bad(format!("Invalid image name: use letters, digits, '.', '-' or '_' and end in {}", KINDS.join(", "))))
}

/// Uploads that the previous server did not finish.
pub(super) fn remove_partial_uploads(dir: &Path) -> std::io::Result<()> {
    for f in std::fs::read_dir(dir)? {
        let path = f?.path();
        if path.extension().is_some_and(|x| x == "part") {
            let _ = if path.is_dir() { std::fs::remove_dir_all(path) } else { std::fs::remove_file(path) };
        }
    }
    Ok(())
}

impl Part {
    fn whole(path: &Path) -> std::io::Result<Self> {
        Ok(Self { path: path.into(), at: 0, len: std::fs::metadata(path)?.len() })
    }

    /// Up to `len` bytes from `at`: fewer if it ends before.
    fn read(&self, at: u64, len: usize) -> std::io::Result<Vec<u8>> {
        let mut f = std::fs::File::open(&self.path)?;
        f.seek(SeekFrom::Start(self.at.saturating_add(at.min(self.len))))?;
        let mut out = vec![];
        f.take((len as u64).min(self.len.saturating_sub(at))).read_to_end(&mut out)?;
        Ok(out)
    }

    fn options(&self, driver: &str) -> String {
        let file = qemu::esc(&self.path);
        if self.at == 0 {
            return format!("driver={driver},file.driver=file,file.filename={file}");
        }
        // Read in place, inside the OVA. QEMU only takes whole sectors, and one that was cut may end in the middle of one: there the
        // archive goes on with zeros until the next.
        format!("driver={driver},file.driver=raw,file.offset={},file.size={},file.file.driver=file,file.file.filename={file}", self.at, self.len.next_multiple_of(512))
    }

    /// The QEMU driver for this image, once it is certain that it needs no other file.
    fn driver(&self, may_be_raw: bool, may_be_locked: bool) -> anyhow::Result<&'static str> {
        let mut head = self.read(0, 1024)?;
        if let Some(short) = ends::stub(&head, self.len) {
            bail!("{short}");
        }
        head.resize(1024, 0);
        let be32 = |at: usize| u32::from_be_bytes(head[at..at + 4].try_into().unwrap());
        let be64 = |at: usize| u64::from_be_bytes(head[at..at + 8].try_into().unwrap());
        let le64 = |at: usize| u64::from_le_bytes(head[at..at + 8].try_into().unwrap());
        const ALONE: &str = "the image depends on another file: convert it to a single one first";
        if head.starts_with(b"QFI\xfb") {
            let version = be32(4);
            ensure!((2..=3).contains(&version), "unsupported qcow2 version");
            ensure!(be64(8) == 0 && be32(16) == 0, ALONE);
            ensure!(be32(32) == 0 || may_be_locked, "the image is encrypted");
            // Dirty, compression type and extended L2. The rest, such as an external data file, is refused.
            ensure!(version == 2 || be64(72) & !(1 | 8 | 16) == 0, "the image is damaged, needs another file or uses unknown features");
            return Ok("qcow2");
        }
        if head.starts_with(b"KDMV") {
            // Without a capacity, QEMU follows the list of files in the descriptor instead.
            ensure!(le64(12) != 0, ALONE);
            let (at, len) = (le64(28).saturating_mul(512), le64(36).saturating_mul(512));
            // Where its header says that its description is, and where QEMU looks for that name whatever the header says.
            for (at, len) in [(at, len.min(64 << 10)), (512, 20 * 512)] {
                let text = String::from_utf8_lossy(&self.read(at, len as usize)?).to_ascii_lowercase();
                ensure!(!text.contains("parentfilenamehint"), ALONE);
            }
            return Ok("vmdk");
        }
        if head[64..68] == 0xbeda_107f_u32.to_le_bytes() {
            return Ok("vdi");
        }
        if head.starts_with(b"vhdxfile") {
            return Ok("vhdx");
        }
        let foot = self.read(self.len.saturating_sub(512), 512)?;
        if let Some(f) = [&head[..512], &foot[..]].into_iter().find(|f| f.len() == 512 && f.starts_with(b"conectix")) {
            ensure!([2, 3].contains(&f[63]), ALONE);
            return Ok("vpc");
        }
        for (magic, kind) in [(&b"\x1f\x8b"[..], "gzip"), (b"\xfd7zXZ", "xz"), (b"\x28\xb5\x2f\xfd", "zstd"), (b"BZh", "bzip2"), (b"PK\x03\x04", "zip")] {
            ensure!(!head.starts_with(magic), "the file is compressed with {kind}: decompress it first");
        }
        ensure!(!head.starts_with(b"# Disk DescriptorFile"), "this file only describes a disk kept in others: export it as an OVA or a single file");
        ensure!(may_be_raw, "the format is not recognised; if it is a raw image, its name must end in .img or .raw");
        ensure!(self.len > 0, "the image is empty");
        Ok("raw")
    }

    // ---- OVA ----

    /// The files of a tar archive, and whether it has the mark of its end. Nothing is written to disk, so a name is only a name.
    fn archive(&self) -> anyhow::Result<(Vec<(String, Part)>, bool)> {
        let mut out: Vec<(String, Part)> = vec![];
        let (mut at, mut more) = (0, false);
        loop {
            let h = self.read(at, 512)?;
            // VirtualBox leaves it without the empty blocks that say that it ends.
            if h.len() < 512 && h.iter().all(|b| *b == 0) && !out.is_empty() && !more {
                return Ok((out, false));
            }
            ensure!(h.len() == 512, "the OVA is incomplete: it does not have its end. The copy or the upload was probably cut: bring it again from the original");
            if h.iter().all(|b| *b == 0) {
                return Ok((out, true));
            }
            let sum: u64 = h.iter().enumerate().map(|(i, b)| if (148..156).contains(&i) { 32 } else { *b as u64 }).sum();
            ensure!(number(&h[148..156]) == Some(sum), "the OVA is damaged");
            let len = number(&h[124..136]).context("the OVA is damaged")?;
            at += 512;
            let end = at.checked_add(len).context("the OVA is damaged")?;
            ensure!(end <= self.len, "the OVA is incomplete: at least {} bytes are missing. The copy or the upload was probably cut: bring it again from the original", end - self.len);
            let part = Part { path: self.path.clone(), at: self.at + at, len };
            // Attributes are of the file that follows.
            more = h[156] == b'x';
            match h[156] {
                b'0' | 0 => {
                    let text = |b: &[u8]| String::from_utf8(b.split(|b| *b == 0).next().unwrap_or_default().to_vec());
                    let name = text(&h[..100])?;
                    let name = name.strip_prefix("./").unwrap_or(&name).to_string();
                    let long = h[257..263] == *b"ustar\0" && h[345] != 0;
                    ensure!(!long && !name.is_empty() && name != ".." && !name.contains(['/', '\\', ':']), "the OVA contains a file with a path");
                    ensure!(out.len() < MAX_FILES, "the OVA contains too many files");
                    ensure!(out.iter().all(|(n, _)| *n != name), "the OVA contains {name} twice");
                    out.push((name, part));
                }
                // Extended attributes: only those that do not change what the file is.
                b'x' | b'g' => {
                    ensure!(len <= 64 << 10, "the OVA is damaged");
                    let text = String::from_utf8_lossy(&part.read(0, len as usize)?).into_owned();
                    ensure!(!["path=", "size=", "linkpath="].iter().any(|k| text.contains(&format!(" {k}"))), "the OVA uses an unsupported tar extension");
                }
                _ => bail!("the OVA contains links or folders"),
            }
            at = end.checked_next_multiple_of(512).context("the OVA is damaged")?;
        }
    }

    fn plan(&self, name: &str) -> anyhow::Result<Plan> {
        let lower = name.to_ascii_lowercase();
        if !lower.ends_with(".ova") {
            let locked = if self.at == 0 { keys::head(&self.path)? } else { None };
            ensure!(locked.as_ref().is_none_or(|h| h.luks && h.tag.is_some()), "the image is encrypted, and not by Oxhive");
            let driver = match self.driver(lower.ends_with(".img") || lower.ends_with(".raw"), locked.is_some()) {
                // The fixed ones say what they are at the end, and nowhere else.
                Err(e) if lower.ends_with(".vhd") && self.len > 0 && e.to_string().contains("not recognised") => bail!("every VHD says what it is at its end, and this one does not: the copy or the upload was probably cut. Bring it again from the original"),
                r => r?,
            };
            return Ok(Plan { machine: Machine::default(), sizes: vec![], disks: vec![Some((driver, self.clone()))], sums: vec![], ours: false, vars: None, locked, unmarked: None });
        }
        let (files, marked) = self.archive()?;
        let mut ovf = files.iter().filter(|(n, _)| n.to_ascii_lowercase().ends_with(".ovf"));
        let (Some((title, ovf)), None) = (ovf.next(), ovf.next()) else { bail!("the OVA must contain one OVF description") };
        ensure!(ovf.len <= MAX_OVF, "the OVF description is too large");
        let machine = describe(&String::from_utf8(ovf.read(0, MAX_OVF as usize)?).context("the OVF description is not UTF-8")?)?;
        ensure!(!machine.disks.is_empty(), "the OVA has no disks");
        ensure!(machine.disks.len() <= MAX_DISKS, "the OVA has more than {MAX_DISKS} disks");
        let mut disks = vec![];
        for (href, _) in &machine.disks {
            let Some(href) = href else {
                disks.push(None);
                continue;
            };
            let (_, part) = files.iter().find(|(n, _)| n == href).with_context(|| format!("the OVA does not contain {href:?}"))?;
            disks.push(Some((part.driver(false, false).with_context(|| format!("{href:?}"))?, part.clone())));
        }
        if !marked {
            // It may have been cut just between two files. The length of the disks is looked at with their end.
            for (href, size) in &machine.files {
                let part = files.iter().find(|(n, _)| n == href).map(|(_, p)| p);
                let whole = part.is_some_and(|p| machine.disks.iter().any(|(h, _)| h.as_ref() == Some(href)) || size.is_none_or(|s| p.len >= s));
                ensure!(whole, "the OVA is incomplete: it does not have its end, and {href:?} is not whole in it. The copy or the upload was probably cut: bring it again from the original");
            }
        }
        let mut sums = vec![];
        for (_, m) in files.iter().filter(|(n, p)| n.to_ascii_lowercase().ends_with(".mf") && p.len <= MAX_OVF) {
            for (kind, sum, name) in manifest(&String::from_utf8_lossy(&m.read(0, MAX_OVF as usize)?)) {
                let used = name == *title || machine.disks.iter().any(|(h, _)| h.as_ref() == Some(&name));
                // Once for each, whatever a manifest repeats.
                if let Some((_, part)) = files.iter().find(|(n, _)| used && *n == name)
                    && !sums.iter().any(|(k, s, n, _)| (k, s, n) == (&kind, &sum, &name))
                {
                    ensure!(sums.len() < MAX_FILES, "the manifest of the OVA is too long");
                    sums.push((kind, sum, name, part.clone()));
                }
            }
        }
        let summed = machine.disks.iter().filter_map(|(h, _)| h.as_ref()).all(|h| sums.iter().any(|(_, _, n, _)| n == h));
        Ok(Plan { machine, sizes: vec![], disks, sums, ours: false, vars: None, locked: None, unmarked: (!marked).then_some(summed) })
    }
}

/// It is said in the machine: whoever opens it later was not here.
const NOT_SEEN: &str = "Made from an image that was not looked at whole when it was imported, because of its size, so a cut could not be ruled out.";

impl Plan {
    /// Whether all its disks are there: the worst that is known of any of them.
    fn end(&self, stop: &dyn Fn() -> bool) -> anyhow::Result<End> {
        let mut out = End::Whole;
        for (i, disk) in self.disks.iter().enumerate() {
            let Some((driver, part)) = disk else { continue };
            let was = self.machine.disks.get(i).and_then(|(href, _)| self.machine.lengths.get(href.as_ref()?));
            match ends::look(part, driver, stop)? {
                End::Whole | End::Unknown | End::Beyond if was.is_some_and(|w| *w > part.len) => return Ok(ends::told(part.len, *was.unwrap())),
                End::Whole => {}
                End::Beyond => out = End::Beyond,
                End::Unknown if out == End::Whole => out = End::Unknown,
                End::Unknown => {}
                short => return Ok(short),
            }
        }
        Ok(out)
    }

    /// What somebody has to know of an archive that does not have its mark.
    fn unmarked(&self) -> Option<&'static str> {
        Some(match self.unmarked? {
            true => "The OVA does not have the mark of its end, as those of VirtualBox. All the files that its description names are there, and the sums of its disks are checked before the machine is made",
            false => "The OVA does not have the mark of its end, as those of VirtualBox, nor the sums of its disks. All the files that its description names are there, with their length, but the contents of the disks could not be checked",
        })
    }
}

/// Whether a machine could be made from it. With `ends` also whether it has its end, which nobody knows if there is no sum.
pub fn looks_whole(path: &Path, name: &str, ends: bool) -> anyhow::Result<()> {
    let plan = Part::whole(path)?.plan(name)?;
    match if ends { plan.end(&|| false)? } else { End::Whole } {
        End::Short(s) => bail!("{s}"),
        _ => Ok(()),
    }
}

/// For the page: whether it is whole, cut short, or something that cannot be used.
fn seen(path: &Path, name: &str) -> Value {
    match Part::whole(path).map_err(Into::into).and_then(|p| p.plan(name)).and_then(|p| Ok((p.end(&|| false)?, p))) {
        Ok((end, plan)) => {
            let mut v = end.view();
            if let Some(why) = plan.unmarked() {
                v["unmarked"] = why.into();
            }
            v
        }
        Err(e) => json!({ "state": "unusable", "problem": format!("{e:#}") }),
    }
}

/// A number of a tar header: octal, or binary when it does not fit.
pub(super) fn number(field: &[u8]) -> Option<u64> {
    if field[0] == 0x80 {
        return field[1..].iter().try_fold(0u64, |n, b| n.checked_mul(256)?.checked_add(*b as u64));
    }
    let text = std::str::from_utf8(field).ok()?.trim_matches(['\0', ' ']);
    if text.is_empty() { Some(0) } else { u64::from_str_radix(text, 8).ok() }
}

/// Bytes in a unit such as `byte * 2^20` or `MegaBytes`.
fn unit(text: &str) -> Option<u64> {
    let text: String = text.to_ascii_lowercase().split_whitespace().collect();
    match text.as_str() {
        "byte" | "bytes" => Some(1),
        "kilobytes" => Some(1 << 10),
        "megabytes" => Some(1 << 20),
        "gigabytes" => Some(1 << 30),
        _ => 1u64.checked_shl(text.strip_prefix("byte*2^")?.parse().ok()?),
    }
}

/// Reads the parts of an OVF description that we use.
fn describe(xml: &str) -> anyhow::Result<Machine> {
    use roxmltree::{Document, Node};
    // The parser refuses entities and external references by default.
    let doc = Document::parse(xml.trim_start_matches('\u{feff}')).context("the OVF description cannot be read")?;
    let attr = |n: Node, name: &str| n.attributes().find(|a| a.name() == name).map(|a| a.value().to_string());
    let all = |name: &'static str| doc.descendants().filter(move |n| n.tag_name().name() == name);
    let child = |n: Node, name: &str| n.children().find(|c| c.tag_name().name() == name).and_then(|c| c.text()).map(|t| t.trim().to_string());

    let mut systems = all("VirtualSystem");
    let (Some(system), None) = (systems.next(), systems.next()) else { bail!("the OVF must describe exactly one machine") };
    let mut m = Machine { name: child(system, "Name").or_else(|| attr(system, "id")), ..Default::default() };
    m.uefi = all("Config").any(|c| attr(c, "key").as_deref() == Some("firmware") && attr(c, "value").as_deref() == Some("efi"));
    for s in all("Setting").filter(|n| n.tag_name().namespace() == Some(super::export::OWN)) {
        let (Some(key), Some(value)) = (attr(s, "key"), attr(s, "value")) else { continue };
        let word = || Value::String(value.clone());
        match key.as_str() {
            "arch" => m.own.arch = serde_json::from_value(word()).ok(),
            "bus" if m.own.buses.is_empty() => m.own.buses = serde_json::from_value(word()).ok().into_iter().collect(),
            // A word that is not known leaves the other key, which has only the first two kinds.
            "buses" => if let Ok(all) = value.split(' ').map(|b| serde_json::from_value(json!(b))).collect() { m.own.buses = all },
            "system" => m.own.system = serde_json::from_value(word()).ok(),
            "secure_boot" => m.own.secure_boot = value == "true",
            "tpm" => m.own.tpm = value == "true",
            "ports" => m.own.ports = value == "true",
            "card" => m.own.card = serde_json::from_value(word()).ok(),
            "os" => m.own.os = Some(value.clone()).filter(|os| crate::systems::find(os).is_some()),
            _ => {}
        }
    }
    m.files = all("File").filter_map(|f| Some((attr(f, "href")?, attr(f, "size").and_then(|s| s.parse().ok())))).collect();
    let mut wanted: Vec<String> = vec![];
    // An earlier version of ours did not say which card it had: it was VirtIO, whatever the rest of the file says for others.
    let ours = m.own.arch.is_some();
    if !ours {
        // As VMware writes it, and VirtualBox.
        let kind = all("OperatingSystemSection").find_map(|s| attr(s, "osType").or_else(|| child(s, "OSType")));
        let known = kind.as_deref().and_then(crate::systems::called);
        m.own.os = known.map(|r| r.id.clone());
        m.own.system = known.map(|r| r.system);
    }
    let mut card = None;
    // What each controller is, by its number, and the one of each disk.
    let (mut controllers, mut at) = (BTreeMap::new(), vec![]);
    for item in system.descendants().filter(|n| ["Item", "StorageItem"].contains(&n.tag_name().name())) {
        let quantity = child(item, "VirtualQuantity").and_then(|q| q.parse::<u64>().ok());
        match child(item, "ResourceType").as_deref() {
            Some("3") => m.cores = quantity.and_then(|q| q.try_into().ok()),
            Some("4") => {
                let unit = child(item, "AllocationUnits").map_or(Some(1 << 20), |u| unit(&u));
                m.memory_mib = quantity.zip(unit).and_then(|(q, u)| q.checked_mul(u)).map(|b| b >> 20);
            }
            Some("10") if !ours && card.is_none() => card = child(item, "ResourceSubType").map(|was| card_for(&was)),
            Some("6" | "20") if !ours => drop(controllers.insert(child(item, "InstanceID"), Bus::brought(&child(item, "ResourceSubType").unwrap_or_default()))),
            Some("17") => at.push(child(item, "Parent")),
            _ => {}
        }
        if child(item, "ResourceType").as_deref() == Some("17") {
            wanted.extend(child(item, "HostResource").and_then(|r| r.split_once("/disk/").map(|(_, id)| id.to_string())));
        }
    }
    if m.own.buses.is_empty() && at.len() == wanted.len() {
        m.own.buses = at.iter().map(|p| controllers.get(p).copied().unwrap_or(Bus::Sata)).collect();
        startable(&mut m.own.buses, m.uefi);
    }
    m.own.card = m.own.card.or(card.flatten());
    let disks: Vec<Node> = all("Disk").collect();
    if wanted.is_empty() {
        wanted = disks.iter().filter_map(|d| attr(*d, "diskId")).collect();
    }
    for id in wanted {
        let disk = disks.iter().find(|d| attr(**d, "diskId").as_ref() == Some(&id)).context("the OVF names a disk that it does not describe")?;
        ensure!(attr(*disk, "parentRef").is_none(), "the OVA contains a disk that depends on another");
        let size = attr(*disk, "capacity").and_then(|c| c.parse::<u64>().ok());
        let unit = attr(*disk, "capacityAllocationUnits").map_or(Some(1), |u| unit(&u));
        let size = size.zip(unit).and_then(|(s, u)| s.checked_mul(u)).context("the OVF does not say the size of a disk")?;
        let href = match attr(*disk, "fileRef") {
            None => None,
            Some(r) => {
                let file = all("File").find(|f| attr(*f, "id").as_ref() == Some(&r)).context("the OVF names a file that it does not describe")?;
                ensure!(attr(file, "compression").is_none_or(|c| c == "identity") && attr(file, "chunkSize").is_none(), "the OVA uses compressed or split files");
                let href = attr(file, "href").context("the OVF describes a file without a name")?;
                m.lengths.extend(attr(file, "size").and_then(|s| s.parse().ok()).map(|s| (href.clone(), s)));
                Some(href)
            }
        };
        m.disks.push((href, size));
    }
    Ok(m)
}

/// The closest valid machine name.
fn machine_name(text: &str) -> String {
    let text: String = text.chars().map(|c| if c.is_ascii_alphanumeric() || "._-".contains(c) { c } else { '-' }).collect();
    let mut name = text.trim_start_matches(|c: char| !c.is_ascii_alphanumeric()).to_string();
    name.truncate(63);
    if name.is_empty() { "imported".into() } else { name }
}

/// While it exists, the upload cannot be deleted nor imported again.
struct Using(Arc<Manager>, String);

impl Drop for Using {
    fn drop(&mut self) {
        self.0.imports.lock().unwrap().remove(&self.1);
    }
}

impl Manager {
    pub fn import_dir(&self) -> PathBuf {
        self.data.join("import")
    }

    /// How it ends. It may have large tables in a slow drive: nobody waits long for it, and it is there the next time.
    async fn look_of(self: &Arc<Self>, name: &str, path: PathBuf, meta: &std::fs::Metadata, until: tokio::time::Instant) -> Value {
        let (len, at) = (meta.len(), meta.modified().unwrap_or(std::time::UNIX_EPOCH));
        {
            let mut all = self.looks.0.lock().unwrap();
            match all.get(name) {
                Some((l, a, Look::Done(v))) if (*l, *a) == (len, at) => return v.clone(),
                Some((l, a, Look::Going)) if (*l, *a) == (len, at) => return Value::Null,
                _ => all.insert(name.into(), (len, at, Look::Going)),
            };
        }
        let (m, name) = (self.clone(), name.to_string());
        let work = tokio::task::spawn_blocking(move || {
            // Also if it panics: what is left is another try.
            let v = std::panic::catch_unwind(|| seen(&path, &name)).unwrap_or_else(|_| json!({ "state": "unusable", "problem": "the image is damaged" }));
            m.looks.0.lock().unwrap().insert(name, (len, at, Look::Done(v.clone())));
            v
        });
        tokio::time::timeout_at(until, work).await.ok().and_then(|r| r.ok()).unwrap_or_default()
    }

    pub async fn images(self: &Arc<Self>) -> Result<Vec<Value>> {
        let busy = self.imports.lock().unwrap().clone();
        // For all of them together.
        let until = tokio::time::Instant::now() + Duration::from_secs(1);
        let mut out = BTreeMap::new();
        for f in std::fs::read_dir(self.import_dir())? {
            let f = f?;
            let name = f.file_name().to_string_lossy().into_owned();
            // It may have just been deleted.
            if let (Ok(()), Ok(meta)) = (check_image_name(&name), f.metadata()) {
                let end = self.look_of(&name, f.path(), &meta, until).await;
                let value = json!({ "name": name, "size": meta.len(), "progress": busy.get(&name).map(|b| b.view()), "end": end });
                out.insert(name, value);
            } else if is_backup_name(&name)
                && let Some(backup) = Self::backup_view(&f.path())
            {
                let size: u64 = std::fs::read_dir(f.path())?.flatten().filter_map(|d| d.metadata().ok()).map(|m| m.len()).sum();
                out.insert(name.clone(), json!({ "name": name, "size": size, "progress": busy.get(&name).map(|b| b.view()), "backup": backup }));
            }
        }
        self.looks.0.lock().unwrap().retain(|n, _| out.contains_key(n));
        Ok(out.into_values().collect())
    }

    pub(super) fn image(&self, name: &str) -> Result<PathBuf> {
        check_image_name(name)?;
        let path = self.import_dir().join(name);
        if path.is_file() { Ok(path) } else { Err(Error::not_found("That image does not exist")) }
    }

    /// An image, or the folder of a backup.
    fn upload(&self, name: &str) -> Result<PathBuf> {
        if !is_backup_name(name) {
            return self.image(name);
        }
        let path = self.import_dir().join(name);
        if path.is_dir() { Ok(path) } else { Err(Error::not_found("That backup does not exist")) }
    }

    pub fn delete_image(&self, name: &str) -> Result<()> {
        let path = self.upload(name)?;
        let busy = self.imports.lock().unwrap();
        if busy.contains_key(name) {
            return Err(Error::conflict("A machine is being made from that image: wait for it or cancel it"));
        }
        if path.is_dir() { std::fs::remove_dir_all(path)? } else { std::fs::remove_file(path)? }
        Ok(())
    }

    pub fn cancel_import(&self, name: &str) -> Result<()> {
        match self.imports.lock().unwrap().get(name) {
            Some(b) => b.cancel(),
            None => return Err(Error::conflict("That image is not being imported")),
        }
        Ok(())
    }

    /// Makes a machine from an uploaded image, which is deleted once it is no longer needed.
    pub async fn import_image(self: &Arc<Self>, name: String, new: NewImport) -> Result<u32> {
        self.import_one(name, new, false).await
    }

    /// The same, and the image stays for another one.
    pub(crate) async fn import_kept(self: &Arc<Self>, name: String, new: NewImport) -> Result<u32> {
        self.import_one(name, new, true).await
    }

    async fn import_one(self: &Arc<Self>, name: String, new: NewImport, stays: bool) -> Result<u32> {
        let path = self.upload(&name)?;
        let busy = Busy::new(Job::Import);
        {
            let mut list = self.imports.lock().unwrap();
            if list.contains_key(&name) {
                return Err(Error::conflict("That image is already being imported"));
            }
            list.insert(name.clone(), busy.clone());
        }
        busy.follow(format!("POST /imports/{name}/cancel"));
        let _using = Using(self.clone(), name.clone());
        let _turn = crate::tasks::waited(self.copy_turn.lock(), super::ONE_COPY).await;
        if let Some(id) = new.id {
            self.pick_id(Some(id))?;
        }
        let (file, stem) = (path.clone(), name.rsplit_once('.').map_or(name.as_str(), |(s, _)| s).to_string());
        let waits = busy.clone();
        let plan = blocking(move || {
            let mut plan = if file.is_dir() { opened(&file)? } else { Part::whole(&file)?.plan(&name)? };
            // Sums that are right leave no doubt.
            let unmarked = plan.unmarked().filter(|_| plan.unmarked == Some(false)).map(|w| format!("{w}. If something is missing, compare the size of the image with the original."));
            let (plan, mut note, keep) = match plan.end(&|| waits.cancelled())? {
                End::Short(s) if !new.missing_as_zeros => bail!("{s}"),
                // It is said in the machine too: whoever opens it later was not here.
                End::Short(s) => {
                    // What is cut cannot have the sum of the whole one.
                    plan.sums.clear();
                    (plan, format!("Made from an image that was not whole, with zeros for what was missing. When it was imported: {s}."), false)
                }
                // If it was cut, the image is all that there is to compare with, so it is not deleted.
                End::Beyond => (plan, format!("{NOT_SEEN} The image was kept."), true),
                End::Whole | End::Unknown => (plan, String::new(), false),
            };
            if let Some(w) = unmarked {
                note = [note, w].join("\n").trim_start().into();
            }
            Ok((plan, note, keep))
        });
        let (plan, note, keep) = plan.await.map_err(|e| Error::bad(format!("Cannot import it: {e:#}")))?;

        let id = self.make_of(plan, &stem, new, note, &busy).await?;
        if !keep && !stays {
            let _ = if path.is_dir() { std::fs::remove_dir_all(path) } else { std::fs::remove_file(path) };
        }
        Ok(id)
    }

    /// The same with the images of each disk of a machine that another platform described. They are deleted at the end,
    /// except those that were not looked at whole.
    pub(super) async fn import_disks(self: &Arc<Self>, names: Vec<String>, facts: Facts, new: NewImport, busy: Arc<Busy>) -> Result<u32> {
        let mut files = vec![];
        for n in &names {
            if n.to_ascii_lowercase().ends_with(".ova") {
                return Err(Error::bad(format!("{n} is a whole machine and not a disk: import it by itself")));
            }
            files.push(self.image(n)?);
        }
        let mut using = vec![];
        for n in names {
            let mut list = self.imports.lock().unwrap();
            if list.contains_key(&n) {
                return Err(Error::conflict(format!("{n} is already being imported, or was chosen twice")));
            }
            list.insert(n.clone(), busy.clone());
            using.push(Using(self.clone(), n));
        }
        let (id, unseen) = self.import_files(files.clone(), facts, new, &busy).await?;
        files.iter().filter(|f| !unseen.contains(f)).for_each(|f| drop(std::fs::remove_file(f)));
        Ok(id)
    }

    /// From files that nobody else touches, one for each disk. Also returns those that were not looked at whole.
    pub(super) async fn import_files(self: &Arc<Self>, files: Vec<PathBuf>, facts: Facts, new: NewImport, busy: &Arc<Busy>) -> Result<(u32, Vec<PathBuf>)> {
        let count = facts.sizes.len();
        if files.len() != count {
            return Err(Error::bad(format!("That machine has {count} disks: choose an image for each one")));
        }
        let _turn = crate::tasks::waited(self.copy_turn.lock(), super::ONE_COPY).await;
        if let Some(id) = new.id {
            self.pick_id(Some(id))?;
        }
        let waits = busy.clone();
        let (disks, unseen) = blocking(move || {
            let mut unseen = vec![];
            let one = |f: &PathBuf| {
                let raw = f.extension().is_some_and(|e| e.eq_ignore_ascii_case("img") || e.eq_ignore_ascii_case("raw"));
                let part = Part::whole(f)?;
                let driver = part.driver(raw, false)?;
                match ends::look(&part, driver, &|| waits.cancelled())? {
                    End::Short(s) => bail!("{}: {s}", f.file_name().unwrap_or_default().to_string_lossy()),
                    End::Beyond => unseen.push(f.clone()),
                    End::Whole | End::Unknown => {}
                }
                anyhow::Ok(Some((driver, part)))
            };
            let disks = files.iter().map(one).collect::<anyhow::Result<Vec<_>>>()?;
            Ok((disks, unseen))
        }).await.map_err(|e| Error::bad(format!("Cannot import it: {e:#}")))?;
        busy.done.store(0, Ordering::Relaxed);
        busy.total.store(0, Ordering::Relaxed);
        let note = if unseen.is_empty() { String::new() } else { NOT_SEEN.into() };
        let id = self.make_of(Plan { machine: facts.machine(), sizes: facts.sizes, disks, sums: vec![], ours: false, vars: None, locked: None, unmarked: None }, "", new, note, busy).await?;
        Ok((id, unseen))
    }

    /// With its disks empty: they arrive while it runs. See `arrive.rs`.
    pub(super) async fn import_arriving(self: &Arc<Self>, there: origin::There, facts: Facts, new: NewImport) -> Result<u32> {
        if let Some(id) = new.id {
            self.pick_id(Some(id))?;
        }
        let settings = facts.settings(self, &new)?;
        let count = there.disks.len();
        let mut buses: Vec<_> = (0..count).map(|i| facts.buses.get(i).copied().unwrap_or(facts.bus)).collect();
        startable(&mut buses, settings.firmware == Firmware::Uefi);
        storage::check_choice(&new.locations, count)?;
        let dir = self.building()?;
        let (mut disks, mut files) = (vec![], vec![]);
        for (i, (d, bus)) in there.disks.iter().zip(buses).enumerate() {
            let location = storage::choice(&new.locations, i).cloned().flatten();
            let site = self.storage.site(location.as_deref())?;
            if site.is_replicated() {
                let name = site.name().unwrap_or_default();
                return Err(Error::conflict(format!("{name} keeps its disks in several nodes, and there they cannot arrive while the machine runs. Bring it without starting it meanwhile, or choose another location: it can move to {name} later without stopping")));
            }
            let disk = NewDisk { size_gib: d.size.div_ceil(1 << 30), bus, location, encrypted: Some(false) };
            disk.at(None).validate()?;
            let file = self.allot(&dir.0, i, &settings.name, disk.size_gib, disk.location.as_deref(), false).await?;
            self.create_image(&file.path, Some(disk.size_gib << 30), None, None).await?;
            disks.push(disk.at(file.place.clone()));
            files.push(file);
        }
        self.promise_far(&dir.0, there, files.iter().map(|f| f.path.clone()).collect()).await?;
        let mut vm = Vm { id: 0, identity: None, settings, disks, detached: vec![], shape: None, address_of: None, template: false, guest: None, next: None, isolated: None, devices: vec![], clock: None, controllers: vec![] };
        vm.seat_new();
        vm.shape = self.shape_for(&vm);
        self.adopt_new(dir, vm, new.id).await
    }

    fn settings_of(&self, machine: &Machine, stem: &str, new: &NewImport) -> Result<Settings> {
        let own = &machine.own;
        let arch = new.arch.or(own.arch);
        let arm = arch.is_some_and(Arch::is_arm);
        let firmware = new.firmware.unwrap_or(if machine.uefi || arm { Firmware::Uefi } else { Firmware::Bios });
        let mut settings: Settings = serde_json::from_value(json!({
            "name": new.name.clone().unwrap_or_else(|| machine_name(machine.name.as_deref().unwrap_or(stem))),
            "cores": new.cores.or(machine.cores).unwrap_or(2),
            "memory_mib": new.memory_mib.or(machine.memory_mib).unwrap_or(2048),
            "firmware": firmware,
            "arch": arch.filter(|_| arm),
        }))?;
        settings.system = own.system.unwrap_or_default();
        settings.os = own.os.clone().filter(|_| !arm);
        match &new.networks {
            Some(chosen) => settings.networks = chosen.clone(),
            None => settings.networks.iter_mut().for_each(|c| c.model = own.card.filter(|m| *m != CardModel::Virtio && !arm)),
        }
        // Ours had them; without them it is still a machine, and whoever imports it is told.
        for (wanted, what) in [(own.secure_boot, "Secure Boot"), (own.tpm, "a TPM, which would be a new one")] {
            let mut with = settings.clone();
            if what.starts_with('S') { with.secure_boot = wanted } else { with.tpm = wanted }
            if wanted && with.validate().is_ok() && self.check_security(&with).is_ok() && with.check_secure_memory(None).is_ok() {
                settings = with;
            } else if wanted {
                settings.note += &format!("{}Where this machine was exported it had {what}. It could not be given here.", if settings.note.is_empty() { "" } else { "\n" });
            }
        }
        settings.validate()?;
        self.check_security(&settings)?;
        settings.settle_give_back(None, self.without_returns().is_empty())?;
        settings.settle_nested(None);
        settings.settle_processor(None);
        Ok(settings)
    }

    /// With the turn of the copies.
    async fn make_of(self: &Arc<Self>, mut plan: Plan, stem: &str, new: NewImport, note: String, busy: &Arc<Busy>) -> Result<u32> {
        let mut settings = self.settings_of(&plan.machine, stem, &new)?;
        if !note.is_empty() {
            settings.note = [note, std::mem::take(&mut settings.note)].join("\n").trim_end().into();
            settings.validate()?;
        }
        let arm = settings.arch().is_arm();
        let opens = self.key_of(0, plan.locked.take())?;
        let encrypted = new.encrypted.unwrap_or(opens.is_some());
        let sums = plan.sums;
        { let busy = busy.clone(); blocking(move || verify(&sums, &busy)).await.map_err(|e| Error::bad(format!("Cannot import it: {e:#}")))?; }
        let (usual, own) = (if arm { Bus::Virtio } else { Bus::Sata }, &plan.machine.own.buses);
        let buses: Vec<_> = (0..plan.disks.len()).map(|i| new.bus.or(own.get(i).or(own.last()).copied()).unwrap_or(usual)).collect();
        buses.iter().try_for_each(|b| settings.arch().check_bus(*b))?;
        let mut good = buses.clone();
        startable(&mut good, settings.firmware == Firmware::Uefi);
        if good != buses && new.bus.is_some() {
            return Err(Error::bad(format!("The firmware (UEFI) has no driver for {}, and could not start from its first disk: choose SATA", buses[0].name())));
        }
        let buses = good;
        let guest = match new.guest {
            Some(g) => Some(blocking(move || Ok(g.build(None))).await??),
            None => None,
        };
        storage::check_choice(&new.locations, plan.disks.len())?;
        let dir = self.building()?;
        let (mut copies, mut disks, mut files, mut moves) = (vec![], vec![], vec![], vec![]);
        let here = plan.ours && same_drive(&self.import_dir(), &dir.0);
        for (i, d) in plan.disks.iter().enumerate() {
            let source = d.as_ref().map(|(driver, part)| part.options(driver));
            let size = match &source {
                None => plan.machine.disks[i].1,
                Some(source) => self.image_size(source, opens.is_some()).await?,
            };
            if let Some(there) = plan.sizes.get(i).copied().flatten()
                && there.div_ceil(1 << 30) != size.div_ceil(1 << 30)
            {
                let gib = |n: u64| (n as f64 / (1u64 << 30) as f64 * 100.).round() / 100.;
                return Err(Error::bad(format!("The image chosen for disk {} has {} GiB and that disk has {}: it is of another disk", i + 1, gib(size), gib(there))));
            }
            // Our disks are measured in whole GiB: it grows up to the next one.
            let location = storage::choice(&new.locations, i).cloned().flatten();
            let disk = NewDisk { size_gib: size.div_ceil(1 << 30), bus: buses[i], location, encrypted: Some(encrypted) };
            disk.at(None).validate()?;
            let file = self.allot(&dir.0, i, &settings.name, disk.size_gib, disk.location.as_deref(), encrypted).await?;
            let key = if encrypted { Some(self.new_key(disk.location.as_deref()).await?) } else { None };
            // What is encrypted is written again: as it is, it has no key.
            if let (true, false, None, Some((_, part))) = (here, encrypted, &disk.location, d) {
                moves.push(part.path.clone());
            } else {
                moves.push(file.path.clone());
                match source {
                    Some(source) => copies.push(Copy { to: file.path.clone(), source, size, whole: false, opens: opens.clone(), key }),
                    None => self.create_image(&file.path, Some(disk.size_gib << 30), None, key).await?,
                }
            }
            disks.push(disk.at(file.place.clone()));
            files.push(file);
        }

        self.copy_images(&copies, &dir.0, busy).await?;
        // What was uploaded is deleted afterwards.
        self.compare_images(&copies, &dir.0, busy).await?;
        for ((from, disk), now) in plan.disks.iter().zip(&disks).zip(&moves) {
            if from.is_none() {
                continue;
            }
            let (drive, size) = (self.drive(0, now.clone()).await?, format!("{}G", disk.size_gib));
            self.img_kept(&drive, ["resize".as_ref(), "-q".as_ref(), "-f".as_ref(), "qcow2".as_ref(), drive.path.as_os_str(), size.as_ref()]).await?;
        }
        if let Some(vars) = plan.vars.filter(|_| settings.firmware == Firmware::Uefi && !arm) {
            let mut new = qemu::template(&self.firmware(&settings)?.1)?;
            if boot_entries::carry(&vars, &mut new) {
                write_atomic(&qemu::vars_path(&dir.0), &new)?;
            }
        }
        if let Some(id) = new.id {
            self.pick_id(Some(id))?;
        }
        // The last thing: up to here, whatever fails leaves the backup as it was.
        for (now, file) in moves.iter().zip(&files).filter(|(now, file)| **now != file.path) {
            std::fs::rename(now, &file.path)?;
        }
        let mut vm = Vm { id: 0, identity: None, settings, disks, detached: vec![], shape: None, address_of: None, template: false, guest, next: None, isolated: None, devices: vec![], clock: None, controllers: vec![] };
        if plan.machine.own.ports { vm.seat_in_ports()? } else { vm.seat_new() }
        vm.shape = self.shape_for(&vm);
        self.adopt_new(dir, vm, new.id).await
    }

    /// Virtual size, once QEMU also agrees that the image needs no other file.
    async fn image_size(&self, source: &str, locked: bool) -> Result<u64> {
        let info = qemu::img(&self.tools, ["info", "--output=json", "--image-opts", source]);
        // A malicious header could keep it busy for a long time.
        let out = tokio::time::timeout(Duration::from_secs(60), info).await.map_err(|_| Error::bad("Reading the image takes too long"))??;
        let info: Value = serde_json::from_str(&out)?;
        let external = !info["backing-filename"].is_null() || !info["format-specific"]["data"]["data-file"].is_null();
        if external || (info["encrypted"] == true) != locked {
            return Err(Error::bad("Cannot import it: the image is encrypted or depends on another file"));
        }
        match info["virtual-size"].as_u64() {
            Some(size) if size > 0 => Ok(size),
            _ => Err(Error::bad("Cannot import it: the image is empty")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{backup::tests::Lab, storage::tests::message};
    use super::*;

    const MIB: usize = 1 << 20;

    fn header(name: &str, size: usize, kind: u8) -> Vec<u8> {
        let mut h = vec![0; 512];
        h[..name.len()].copy_from_slice(name.as_bytes());
        h[124..135].copy_from_slice(format!("{size:011o}").as_bytes());
        h[156] = kind;
        h[257..263].copy_from_slice(b"ustar\0");
        h[148..156].fill(b' ');
        let sum: u32 = h.iter().map(|b| *b as u32).sum();
        h[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
        h
    }

    fn tar(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = vec![];
        for (name, body) in files {
            out.extend(header(name, body.len(), b'0'));
            out.extend(*body);
            out.resize(out.len().next_multiple_of(512), 0);
        }
        out.resize(out.len() + 1024, 0);
        out
    }

    const OVF: &str = r#"<?xml version="1.0"?>
        <Envelope xmlns="http://schemas.dmtf.org/ovf/envelope/1" xmlns:ovf="http://schemas.dmtf.org/ovf/envelope/1" xmlns:rasd="r" xmlns:vmw="v">
          <References><File ovf:id="file1" ovf:href="old server-disk1.vmdk" ovf:size="1"/></References>
          <DiskSection><Info/>
            <Disk ovf:diskId="data" ovf:capacity="2" ovf:capacityAllocationUnits="byte * 2^30"/>
            <Disk ovf:diskId="system" ovf:fileRef="file1" ovf:capacity="67108864"/>
          </DiskSection>
          <VirtualSystem ovf:id="vm"><Name>Old server (2)</Name><VirtualHardwareSection>
            <Item><rasd:ResourceType>3</rasd:ResourceType><rasd:VirtualQuantity>3</rasd:VirtualQuantity></Item>
            <Item><rasd:AllocationUnits>byte * 2^20</rasd:AllocationUnits><rasd:ResourceType>4</rasd:ResourceType><rasd:VirtualQuantity>512</rasd:VirtualQuantity></Item>
            <Item><rasd:HostResource>ovf:/disk/system</rasd:HostResource><rasd:ResourceType>17</rasd:ResourceType></Item>
            <Item><rasd:HostResource>ovf:/disk/data</rasd:HostResource><rasd:ResourceType>17</rasd:ResourceType></Item>
            <vmw:Config ovf:required="false" vmw:key="firmware" vmw:value="efi"/>
          </VirtualHardwareSection></VirtualSystem>
        </Envelope>"#;

    struct Images(Lab);

    impl Images {
        /// With `sample.raw`: 64 MiB with something written in it.
        async fn new() -> Self {
            let lab = Lab::new().await;
            let mut raw = vec![0; 64 * MIB];
            raw[3 * MIB..5 * MIB].fill(7);
            std::fs::write(lab.1.join("sample.raw"), raw).unwrap();
            Self(lab)
        }

        fn upload(&self, name: &str) -> PathBuf {
            self.0.0.import_dir().join(name)
        }

        async fn img(&self, args: &[&str]) {
            // Free to make images that name any other file.
            let tools = Tools { confine: crate::confine::Mode::Off, ..self.0.0.tools.clone() };
            qemu::img(&tools, args).await.unwrap();
        }

        async fn convert(&self, options: &[&str], name: &str) -> PathBuf {
            let (from, to) = (self.0.1.join("sample.raw"), self.upload(name));
            self.img(&[&["convert", "-f", "raw"], options, &[from.to_str().unwrap(), to.to_str().unwrap()]].concat()).await;
            to
        }

        async fn import(&self, name: &str, v: Value) -> Result<u32> {
            self.0.0.import_image(name.into(), serde_json::from_value(v).unwrap()).await
        }

        async fn refused(&self, name: &str) -> String {
            let count = || std::fs::read_dir(self.0.1.join("vms")).unwrap().count();
            let before = count();
            let e = self.import(name, json!({})).await.err().unwrap_or_else(|| panic!("{name} must be refused")).message;
            assert_eq!(count(), before, "{name} left something behind");
            std::fs::remove_file(self.upload(name)).unwrap();
            e
        }

        /// The first disk of the machine has the contents of the sample.
        async fn check(&self, id: u32) {
            let (a, b) = (self.0.1.join("sample.raw"), disk_path(&self.0.0.vm_dir(id), 0));
            self.img(&["compare", "-f", "raw", "-F", "qcow2", a.to_str().unwrap(), b.to_str().unwrap()]).await;
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn imports_every_format() {
        let lab = Images::new().await;
        for (options, name) in [
            (&["-O", "qcow2", "-c"][..], "a.qcow2"),
            (&["-O", "qcow2"], "cloud.img"),
            (&["-O", "raw"], "b.raw"),
            (&["-O", "vmdk"], "c.vmdk"),
            (&["-O", "vmdk", "-o", "subformat=streamOptimized"], "d.vmdk"),
            (&["-O", "vdi"], "e.vdi"),
            (&["-O", "vpc", "-o", "force_size=on"], "f.vhd"),
            (&["-O", "vpc", "-o", "subformat=fixed,force_size=on"], "g.vhd"),
            (&["-O", "vhdx"], "h.vhdx"),
        ] {
            let path = lab.convert(options, name).await;
            let id = lab.import(name, json!({})).await.unwrap_or_else(|e| panic!("{name}: {e}"));
            lab.check(id).await;
            let vm = lab.0.0.entry(id).unwrap().vm();
            assert_eq!((vm.settings.name.as_str(), &vm.disks[0]), (name.rsplit_once('.').unwrap().0, &Disk { size_gib: 1, bus: Bus::Sata, ..Default::default() }));
            assert!(!path.exists(), "the upload is no longer needed");
            assert_eq!(vm.settings.gives_back(), cfg!(target_os = "linux"), "as any other new one");
            lab.0.0.delete(id).await.unwrap();
        }
    }

    #[test]
    fn the_card_is_one_that_its_system_knows() {
        let (e1000, vmxnet3) = (Some(CardModel::E1000), Some(CardModel::Vmxnet3));
        for (was, card) in [("virtio", None), ("VmxNet3", vmxnet3), ("E1000e", Some(CardModel::E1000e)), ("VirtualE1000", e1000), ("82540EM", e1000), ("e1000-82545em", e1000), ("rtl8139", Some(CardModel::Rtl8139)),
            ("PCNet32", Some(CardModel::Rtl8139)), ("VmxNet2", Some(CardModel::E1000e)), ("", None)] {
            assert_eq!(card_for(was), card, "{was}");
        }
        let with = |more: &str| describe(&OVF.replace("<vmw:Config", &format!("{more}<vmw:Config"))).unwrap().own.card;
        let item = |kind: &str| format!("<Item><rasd:ResourceSubType>{kind}</rasd:ResourceSubType><rasd:ResourceType>10</rasd:ResourceType></Item>");
        assert_eq!((with(""), with(&item("E1000")), with(&item("VmxNet3")), with(&(item("VmxNet3") + &item("E1000")))), (None, e1000, vmxnet3, vmxnet3));
        // Ours say it apart, and those of before had VirtIO and wrote another one for the others.
        let ours = |more: &str| with(&format!("{}<o:Setting xmlns:o=\"{}\" o:key=\"arch\" o:value=\"x86_64\"/>{more}", item("E1000"), super::super::export::OWN));
        assert_eq!(ours(""), None);
        assert_eq!(ours(&format!("<o:Setting xmlns:o=\"{}\" o:key=\"card\" o:value=\"e1000\"/>", super::super::export::OWN)), e1000);
    }

    #[test]
    fn one_of_32_bits_keeps_its_system_and_its_firmware() {
        let with = |section: &str| describe(&OVF.replace("<VirtualHardwareSection>", &format!("{section}<VirtualHardwareSection>"))).unwrap();
        let m = with("<OperatingSystemSection ovf:id=\"1\" vmw:osType=\"windows9Guest\"><Info>x</Info></OperatingSystemSection>");
        assert_eq!((m.own.os.as_deref(), m.own.system), (Some("windows-10-32"), Some(crate::model::System::Windows)));
        let m = with("<OperatingSystemSection ovf:id=\"1\"><Info>x</Info><b:OSType xmlns:b=\"http://www.virtualbox.org/ovf/machine\">Debian12</b:OSType></OperatingSystemSection>");
        assert_eq!((m.own.os.as_deref(), m.uefi), (Some("debian-32"), with("").uefi));
        assert_eq!(with("").own.os, None);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn imports_an_ova() {
        let lab = Images::new().await;
        let vmdk = lab.convert(&["-O", "vmdk", "-o", "subformat=streamOptimized"], "x.vmdk").await;
        let disk = std::fs::read(&vmdk).unwrap();
        std::fs::remove_file(vmdk).unwrap();
        let ova = tar(&[("old.ovf", OVF.as_bytes()), ("old server-disk1.vmdk", &disk)]);
        std::fs::write(lab.upload("old.ova"), &ova).unwrap();
        let id = lab.import("old.ova", json!({ "cores": 1 })).await.unwrap();
        lab.check(id).await;
        let vm = lab.0.0.entry(id).unwrap().vm();
        let s = &vm.settings;
        assert_eq!((s.name.as_str(), s.cores, s.memory_mib, s.firmware), ("Old-server--2-", 1, 512, Firmware::Uefi));
        assert_eq!(vm.disks.iter().map(|d| d.size_gib).collect::<Vec<_>>(), [1, 2], "in the order of the machine, not of the list");
        lab.0.0.start(id).await.unwrap();
        assert_eq!(lab.0.0.entry(id).unwrap().qmp("query-balloon", None).await.is_ok(), cfg!(target_os = "linux"));
        lab.0.0.stop(id).await.unwrap();
        // As VirtualBox writes it, without the mark of its end.
        std::fs::write(lab.upload("box.ova"), &ova[..ova.len() - 1024]).unwrap();
        let id = lab.import("box.ova", json!({ "name": "box" })).await.unwrap();
        let v = lab.0.0.entry(id).unwrap().vm();
        assert!(v.settings.note.contains("does not have the mark of its end") && v.settings.note.contains("could not be checked"), "{}", v.settings.note);
        // One that could not be moved running to a node with an earlier version is made without it.
        lab.0.0.nodes.pair(crate::nodes::Peer { name: "older".into(), fingerprint: "a".repeat(64), address: None }).unwrap();
        std::fs::write(lab.upload("again.ova"), &ova).unwrap();
        let id = lab.import("again.ova", json!({ "name": "again" })).await.unwrap();
        assert!(!lab.0.0.entry(id).unwrap().vm().settings.gives_back());
        // As VirtualBox writes them, with nothing after the last file. Cut between two files it is noticed all the same.
        std::fs::write(lab.upload("box.ova"), &ova[..ova.len() - 1024]).unwrap();
        let id = lab.import("box.ova", json!({ "name": "box" })).await.unwrap();
        lab.check(id).await;
        let only = tar(&[("old.ovf", OVF.as_bytes())]);
        std::fs::write(lab.upload("part.ova"), &only[..only.len() - 1024]).unwrap();
        assert!(lab.refused("part.ova").await.contains("does not contain"));

        let ovf = |from: &str, to: &str| {
            assert!(OVF.contains(from), "{from}");
            tar(&[("old.ovf", OVF.replace(from, to).as_bytes()), ("old server-disk1.vmdk", &disk)])
        };
        let link = [header("old.ovf", 0, b'2'), ova.clone()].concat();
        let entity = format!("<!DOCTYPE x [<!ENTITY e SYSTEM \"file:///etc/passwd\">]>{}", OVF.trim_start_matches("<?xml version=\"1.0\"?>"));
        let deep = "<a>".repeat(200_000);
        let flat = b"# Disk DescriptorFile\ncreateType=\"monolithicFlat\"\nRW 2048 FLAT \"/etc/passwd\" 0\n";
        for (why, bytes) in [
            ("path", tar(&[("../old.ovf", OVF.as_bytes())])),
            ("path", tar(&[("C:\\old.ovf", OVF.as_bytes())])),
            ("path", tar(&[("/old.ovf", OVF.as_bytes())])),
            ("links", link),
            ("twice", tar(&[("a.ovf", b"1"), ("a.ovf", b"2")])),
            ("one OVF", tar(&[("a", b"1")])),
            ("one OVF", tar(&[("a.ovf", b"1"), ("b.ovf", b"2")])),
            ("incomplete", ova[..ova.len() / 2].to_vec()),
            ("incomplete", vec![]),
            ("incomplete", [&ova[..ova.len() - 1024], &header("next", 1, b'0')[..100]].concat()),
            // Cut just where the disk begins.
            ("does not contain", tar(&[("old.ovf", OVF.as_bytes())]).split_last_chunk::<1024>().unwrap().0.to_vec()),
            ("damaged", vec![b'x'; 4096]),
            ("does not contain", ovf("old server-disk1.vmdk", "/etc/passwd")),
            ("does not describe", ovf("fileRef=\"file1\"", "fileRef=\"file2\"")),
            ("depends on another", ovf("ovf:fileRef=\"file1\"", "ovf:fileRef=\"file1\" ovf:parentRef=\"data\"")),
            ("cannot be read", tar(&[("a.ovf", entity.as_bytes())])),
            ("cannot be read", tar(&[("a.ovf", deep.as_bytes())])),
            ("only describes", tar(&[("old.ovf", OVF.as_bytes()), ("old server-disk1.vmdk", flat)])),
            ("not recognised", tar(&[("old.ovf", OVF.as_bytes()), ("old server-disk1.vmdk", b"root:x:0:0")])),
            ("Memory", ovf(">512<", ">9999999999<")),
            ("between 1 and", ovf("capacity=\"2\"", "capacity=\"99999\"")),
        ] {
            std::fs::write(lab.upload("bad.ova"), bytes).unwrap();
            let e = lab.refused("bad.ova").await;
            assert!(e.contains(why), "{why}: {e}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn refuses_images_that_reach_for_other_files() {
        let lab = Images::new().await;
        let secret = lab.0.1.join("sample.raw");
        let secret = secret.to_str().unwrap();
        let path = |n: &str| lab.upload(n).to_str().unwrap().to_string();
        lab.img(&["create", "-q", "-f", "qcow2", "-b", secret, "-F", "raw", &path("a.qcow2")]).await;
        assert!(lab.refused("a.qcow2").await.contains("depends on another"));
        // Under any name.
        lab.img(&["create", "-q", "-f", "qcow2", "-b", secret, "-F", "raw", &path("a.raw")]).await;
        assert!(lab.refused("a.raw").await.contains("depends on another"));
        lab.img(&["create", "-q", "-f", "qcow2", "-o", &format!("data_file={},data_file_raw=on", path("data.bin")), &path("b.qcow2"), "64M"]).await;
        assert!(lab.refused("b.qcow2").await.contains("another file"));
        lab.img(&["create", "-q", "-f", "vmdk", &path("base.vmdk"), "64M"]).await;
        lab.img(&["create", "-q", "-f", "vmdk", "-b", &path("base.vmdk"), "-F", "vmdk", &path("c.vmdk")]).await;
        // One whose header says that its description is somewhere else. Our own look has to be enough.
        let mut moved = std::fs::read(path("c.vmdk")).unwrap();
        moved[28..36].copy_from_slice(&40u64.to_le_bytes());
        std::fs::write(path("moved.vmdk"), &moved).unwrap();
        assert!(Part::whole(&lab.upload("moved.vmdk")).unwrap().driver(false, false).unwrap_err().to_string().contains("depends on another"));
        // QEMU sees it too, if our own look at the header ever missed it.
        let source = Part::whole(&lab.upload("c.vmdk")).unwrap().options("vmdk");
        assert!(lab.0.0.image_size(&source, false).await.unwrap_err().message.contains("depends on another"));
        assert!(lab.refused("c.vmdk").await.contains("depends on another"));
        std::fs::write(path("d.vmdk"), format!("# Disk DescriptorFile\nversion=1\ncreateType=\"monolithicFlat\"\nRW 131072 FLAT \"{secret}\" 0\n")).unwrap();
        assert!(lab.refused("d.vmdk").await.contains("only describes"));

        // A VMDK whose header sends QEMU to a list of files.
        let mut trick = std::fs::read(path("base.vmdk")).unwrap();
        trick[12..20].fill(0);
        std::fs::write(path("e.vmdk"), &trick).unwrap();
        assert!(lab.refused("e.vmdk").await.contains("depends on another"));
        // A differencing VHD.
        let mut trick = std::fs::read(lab.convert(&["-O", "vpc"], "f.vhd").await).unwrap();
        trick[63] = 4;
        std::fs::write(path("f.vhd"), &trick).unwrap();
        assert!(lab.refused("f.vhd").await.contains("depends on another"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_machine_of_another_platform_does_not_come_with_a_disk_that_is_cut() {
        let lab = Images::new().await;
        let facts = Facts { name: "there".into(), cores: 1, memory_mib: 64, uefi: false, secure_boot: false, tpm: false, windows: false, bus: Bus::Sata, buses: vec![], card: None, os: None, sizes: vec![None, None] };
        let (one, two) = (lab.convert(&["-O", "qcow2"], "one.qcow2").await, lab.convert(&["-O", "qcow2"], "two.qcow2").await);
        let whole = std::fs::read(&two).unwrap();
        std::fs::write(&two, &whole[..whole.len() / 2]).unwrap();
        let bring = async || lab.0.0.clone().import_disks(vec!["one.qcow2".into(), "two.qcow2".into()], facts.clone(), serde_json::from_value(json!({})).unwrap(), Default::default()).await;
        let e = bring().await.err().unwrap().message;
        assert!(e.contains("two.qcow2: ") && e.contains("probably cut"), "{e}");
        assert!(one.exists() && two.exists(), "they stay, to bring the other one again");
        std::fs::write(&two, &whole).unwrap();
        lab.check(bring().await.unwrap()).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_disk_that_is_not_equal_to_its_image_is_not_taken_for_good() {
        let lab = Images::new().await;
        let m = &lab.0.0;
        let (from, to, dir) = (lab.0.1.join("sample.raw"), lab.0.1.join("made.qcow2"), lab.0.1.clone());
        let copy = [Copy { to: to.clone(), source: format!("driver=raw,file.driver=file,file.filename={}", qemu::esc(&from)), size: from.metadata().unwrap().len(), whole: false, opens: None, key: None }];
        let busy = Busy::new(Job::Import);
        m.copy_images(&copy, &dir, &busy).await.unwrap();
        assert_eq!(busy.view()["comparing"], Value::Null);
        m.compare_images(&copy, &dir, &busy).await.unwrap();
        let v = busy.view();
        assert!(v["comparing"] == true && v["done"] == v["total"], "{v}");
        busy.cancel();
        assert!(message(m.compare_images(&copy, &dir, &busy)).await.contains("cancelled"));
        // One that has something else.
        std::fs::remove_file(&to).unwrap();
        m.create_image(&to, Some(copy[0].size), None, None).await.unwrap();
        assert!(message(m.compare_images(&copy, &dir, &Busy::new(Job::Import))).await.contains("not equal"));
        assert!(from.exists() && !dir.join("copy.pid").exists());
    }

    /// Every image that is imported is written again, so the disk is of the kind of all of ours.
    #[tokio::test(flavor = "multi_thread")]
    async fn one_that_notes_its_places_late_does_not_make_a_disk_that_does() {
        let lab = Images::new().await;
        let path = lab.convert(&["-O", "qcow2", "-o", "lazy_refcounts=on"], "late.qcow2").await;
        assert!(qcow2::is_lazy(&path), "the image is not what this needs");
        let id = lab.import("late.qcow2", json!({})).await.unwrap();
        lab.check(id).await;
        assert!(!qcow2::is_lazy(&disk_path(&lab.0.0.vm_dir(id), 0)));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn one_that_is_not_looked_at_whole_is_kept_and_it_is_said() {
        let lab = Images::new().await;
        // Many small tables, so that the limit comes in the middle of them.
        let small = &["-O", "qcow2", "-o", "cluster_size=512"][..];
        let limited = async |name: &str| {
            let path = lab.convert(small, name).await;
            let limit = ends::work(&path, "qcow2") / 2;
            ends::LIMITS.lock().unwrap().insert(path.clone(), limit);
            (path, limit)
        };
        let (path, limit) = limited("a.qcow2").await;
        let image = std::fs::read(&path).unwrap();
        assert_eq!(lab.0.0.images().await.unwrap()[0]["end"]["state"], "beyond");
        let id = lab.import("a.qcow2", json!({})).await.unwrap();
        lab.check(id).await;
        let note = lab.0.0.entry(id).unwrap().vm().settings.note;
        assert!(note.contains("was not looked at whole") && note.contains("a cut could not be ruled out. The image was kept."), "{note}");
        assert!(std::fs::read(&path).unwrap() == image, "it is all that there is to compare with");

        // What is missing is seen in the first tables, although the limit comes before the end.
        std::fs::write(&path, &image[..image.len() * 3 / 4]).unwrap();
        assert!(ends::work(&path, "qcow2") > limit, "it would have been looked at whole");
        assert!(lab.refused("a.qcow2").await.contains("the image is cut short"));

        // The same with the disks of a machine of another platform, each by itself.
        let (one, _) = limited("one.qcow2").await;
        let two = lab.convert(small, "two.qcow2").await;
        let facts = Facts { name: "there".into(), cores: 1, memory_mib: 64, uefi: false, secure_boot: false, tpm: false, windows: false, bus: Bus::Sata, buses: vec![], card: None, os: None, sizes: vec![None, None] };
        let id = lab.0.0.clone().import_disks(vec!["one.qcow2".into(), "two.qcow2".into()], facts, serde_json::from_value(json!({})).unwrap(), Default::default()).await.unwrap();
        assert!(lab.0.0.entry(id).unwrap().vm().settings.note.contains("was not looked at whole"));
        assert!(one.exists() && !two.exists());

        // One that was looked at whole says nothing.
        let path = lab.convert(small, "b.qcow2").await;
        let id = lab.import("b.qcow2", json!({})).await.unwrap();
        assert!(lab.0.0.entry(id).unwrap().vm().settings.note.is_empty() && !path.exists());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn one_that_is_cut_short_is_refused_unless_it_is_asked_for() {
        let lab = Images::new().await;
        let cut = async |options: &[&str], name: &str, by: &dyn Fn(&[u8]) -> usize| {
            let path = lab.convert(options, name).await;
            let all = std::fs::read(&path).unwrap();
            std::fs::write(&path, &all[..by(&all)]).unwrap();
        };
        let end = async || lab.0.0.images().await.unwrap()[0]["end"].clone();
        for (options, name) in [(&["-O", "qcow2"][..], "a.qcow2"), (&["-O", "qcow2"], "a.img"), (&["-O", "qcow2", "-c"], "b.qcow2"), (&["-O", "vmdk"], "c.vmdk"), (&["-O", "vmdk", "-o", "subformat=streamOptimized"], "d.vmdk"),
            (&["-O", "vdi"], "e.vdi"), (&["-O", "vpc", "-o", "force_size=on"], "f.vhd"), (&["-O", "vpc", "-o", "subformat=fixed,force_size=on"], "g.vhd"), (&["-O", "vhdx"], "h.vhdx")] {
            cut(options, name, &|b| b.len() / 2).await;
            let seen = end().await;
            assert!(seen["state"] == "short" || name == "g.vhd" && seen["state"] == "unusable", "{name}: {seen}");
            let e = lab.refused(name).await;
            assert!(e.starts_with("Cannot import it: ") && e.contains("probably cut"), "{name}: {e}");
        }
        // The disk of an OVA that was already cut when it was packed.
        cut(&["-O", "vmdk"], "x.vmdk", &|b| b.len() - 70_000).await;
        let disk = std::fs::read(lab.upload("x.vmdk")).unwrap();
        std::fs::remove_file(lab.upload("x.vmdk")).unwrap();
        let ova = tar(&[("old.ovf", OVF.as_bytes()), ("old server-disk1.vmdk", &disk)]);
        std::fs::write(lab.upload("old.ova"), &ova).unwrap();
        assert!(lab.refused("old.ova").await.contains("the image is cut short"));
        // And one that is cut itself, with how much.
        std::fs::write(lab.upload("old.ova"), &ova[..ova.len() - 5000]).unwrap();
        assert!(lab.refused("old.ova").await.contains("bytes are missing"));
        // Or whole, but not as long as the description says that it was.
        let _ = lab.convert(&["-O", "vmdk"], "x.vmdk").await;
        let disk = std::fs::read(lab.upload("x.vmdk")).unwrap();
        std::fs::remove_file(lab.upload("x.vmdk")).unwrap();
        for (more, good) in [(0, true), (4096, false)] {
            let ovf = OVF.replace("ovf:size=\"1\"", &format!("ovf:size=\"{}\"", disk.len() + more));
            std::fs::write(lab.upload("old.ova"), tar(&[("old.ovf", ovf.as_bytes()), ("old server-disk1.vmdk", &disk)])).unwrap();
            assert_eq!(looks_whole(&lab.upload("old.ova"), "old.ova", true).is_ok(), good);
        }
        assert!(lab.refused("old.ova").await.contains("at least 4 KiB of"));
        // Of a raw one only its sectors are known.
        std::fs::write(lab.upload("r.raw"), vec![7; MIB]).unwrap();
        assert_eq!(end().await, json!({ "state": "unknown" }));
        std::fs::write(lab.upload("r.raw"), vec![7; MIB - 1]).unwrap();
        assert_eq!(end().await["missing"], 1);
        assert!(lab.refused("r.raw").await.contains("1 byte of 1.0 MiB"));

        // Asked for in so many words, what is there is rescued, and the machine says it.
        cut(&["-O", "qcow2"], "a.qcow2", &|b| b.len() - MIB).await;
        assert!(lab.import("a.qcow2", json!({})).await.unwrap_err().message.contains("at least 1.0 MiB"));
        let id = lab.import("a.qcow2", json!({ "missing_as_zeros": true })).await.unwrap();
        let vm = lab.0.0.entry(id).unwrap().vm();
        assert!(vm.settings.note.starts_with("Made from an image that was not whole"), "{}", vm.settings.note);
        let out = lab.0.1.join("out.raw");
        lab.img(&["convert", "-f", "qcow2", "-O", "raw", disk_path(&lab.0.0.vm_dir(id), 0).to_str().unwrap(), out.to_str().unwrap()]).await;
        let out = Part::whole(&out).unwrap().read(0, 5 * MIB).unwrap();
        assert!(out[3 * MIB..4 * MIB].iter().all(|b| *b == 7) && out[4 * MIB..5 * MIB].iter().all(|b| *b == 0));
        // Also of an OVA: its sums are of the whole one, and what comes after the disk in it is not taken for the disk.
        cut(&["-O", "vmdk"], "x.vmdk", &|b| b.len() - 70_000).await;
        let disk = std::fs::read(lab.upload("x.vmdk")).unwrap();
        std::fs::remove_file(lab.upload("x.vmdk")).unwrap();
        assert!(!disk.len().is_multiple_of(512));
        let sums = format!("SHA256(old server-disk1.vmdk)= {}\n", "0".repeat(64));
        let ova = tar(&[("old.ovf", OVF.as_bytes()), ("old.mf", sums.as_bytes()), ("old server-disk1.vmdk", &disk), ("notes.txt", &[9; MIB])]);
        std::fs::write(lab.upload("old.ova"), &ova).unwrap();
        assert!(lab.import("old.ova", json!({})).await.unwrap_err().message.contains("the image is cut short"));
        let id = lab.import("old.ova", json!({ "missing_as_zeros": true })).await.unwrap();
        assert!(lab.0.0.entry(id).unwrap().vm().settings.note.starts_with("Made from an image that was not whole"));
        let out = lab.0.1.join("ova.raw");
        lab.img(&["convert", "-f", "qcow2", "-O", "raw", disk_path(&lab.0.0.vm_dir(id), 0).to_str().unwrap(), out.to_str().unwrap()]).await;
        let out = Part::whole(&out).unwrap().read(0, 6 * MIB).unwrap();
        assert!(out[3 * MIB..5 * MIB - (128 << 10)].iter().all(|b| *b == 7) && out[5 * MIB - (64 << 10)..].iter().all(|b| *b == 0));
        assert!(out.iter().all(|b| [0, 7].contains(b)), "something of the next file is in the disk");
        // One that is whole says nothing, whoever asks for it.
        lab.convert(&["-O", "qcow2"], "b.qcow2").await;
        assert_eq!(end().await, json!({ "state": "whole" }));
        let id = lab.import("b.qcow2", json!({ "missing_as_zeros": true })).await.unwrap();
        assert_eq!(lab.0.0.entry(id).unwrap().vm().settings.note, "");
        lab.check(id).await;
    }

    #[test]
    fn an_archive_without_the_mark_of_its_end_has_all_that_its_description_names() {
        let path = std::env::temp_dir().join(format!("oxhive-tar-{}", crate::auth::random_hex(6).unwrap()));
        let disk = [7; 700];
        let sums = |n: &str| format!("SHA256({n})= {}\n", "0".repeat(64));
        let named = OVF.replace("</References>", "<File ovf:id=\"n\" ovf:href=\"old.nvram\" ovf:size=\"600\"/></References>");
        let mf = sums("old server-disk1.vmdk");
        let look = |bytes: &[u8]| {
            std::fs::write(&path, bytes).unwrap();
            let p = Part::whole(&path).unwrap();
            let (files, marked) = p.archive().map_err(|e| e.to_string())?;
            Ok::<_, String>((files.len(), marked))
        };
        let plan = |files: &[(&str, &[u8])]| {
            let all = tar(files);
            std::fs::write(&path, &all[..all.len() - 1024]).unwrap();
            Part::whole(&path).unwrap().plan("a.ova").map(|p| p.unmarked).map_err(|e| format!("{e:#}"))
        };
        let head = [&b"KDMV"[..], &[1; 508]].concat();
        let (ovf, d, m, n) = (("old.ovf", named.as_bytes()), ("old server-disk1.vmdk", &head[..]), ("old.mf", mf.as_bytes()), ("old.nvram", &[3u8; 600][..]));
        // Cut at each place between two files, with the sums before and after.
        assert_eq!(plan(&[ovf, d, n, m]), Ok(Some(true)));
        assert_eq!(plan(&[ovf, d, n]), Ok(Some(false)));
        assert_eq!(plan(&[ovf, m, d, n]), Ok(Some(true)));
        for (files, why) in [(&[ovf, d][..], "old.nvram"), (&[ovf], "disk1"), (&[ovf, m, d], "old.nvram"), (&[ovf, m], "disk1"), (&[ovf, d, ("old.nvram", &[3; 599])], "old.nvram")] {
            let e = plan(files).unwrap_err();
            assert!(e.contains(why), "{e}");
        }
        let all = tar(&[("a", &disk), ("b", &disk)]);
        let end = all.len() - 1024;
        assert_eq!(look(&all), Ok((2, true)));
        // One empty block is enough, and less than one is as nothing. The last file may lack what fills its last block.
        assert_eq!(look(&all[..end + 512]), Ok((2, true)));
        for cut in [end + 511, end + 1, end, end - 1, end - 324] {
            assert_eq!(look(&all[..cut]), Ok((2, false)), "{cut}");
        }
        for bad in [all[..end - 325].to_vec(), [&all[..end], &all[..300]].concat(), [&all[..end], &header("x", 10, b'x')[..], &[b' '; 512]].concat(), vec![], vec![0; 100]] {
            assert!(look(&bad).unwrap_err().contains("incomplete"));
        }
        std::fs::remove_file(&path).unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn refuses_damaged_and_oversized_images() {
        let lab = Images::new().await;
        let path = |n: &str| lab.upload(n).to_str().unwrap().to_string();
        lab.img(&["create", "-q", "-f", "qcow2", &path("a.qcow2"), "17T"]).await;
        assert!(lab.refused("a.qcow2").await.contains("between 1 and"));
        for (name, bytes, why) in [
            ("b.qcow2", &b"QFI\xfb\0\0\0\x03"[..], ""),
            ("c.img", b"", "empty"),
            ("d.qcow2", b"hello", "not recognised"),
            ("e.raw", b"\x1f\x8b\x08", "gzip"),
            ("f.vmdk", b"KDMV", ""),
            ("g.vhdx", b"vhdxfile", ""),
        ] {
            std::fs::write(path(name), bytes).unwrap();
            let e = lab.refused(name).await;
            assert!(e.contains(why), "{name}: {e}");
        }
        for bad in ["../x.img", "a/b.img", "x.iso", "x", ".img", "a,b.img", "x.img.part"] {
            assert!(check_image_name(bad).is_err() && lab.import(bad, json!({})).await.is_err(), "{bad}");
        }
        assert!(lab.import("gone.img", json!({})).await.unwrap_err().message.contains("does not exist"));

        // Cancelling keeps the upload, to try again.
        lab.convert(&["-O", "qcow2"], "x.qcow2").await;
        let turn = lab.0.0.copy_turn.lock().await;
        let m = lab.0.0.clone();
        let task = tokio::spawn(async move { m.import_image("x.qcow2".into(), serde_json::from_value(json!({})).unwrap()).await });
        while lab.0.0.cancel_import("x.qcow2").is_err() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(lab.0.0.delete_image("x.qcow2").unwrap_err().message.contains("being made"));
        assert!(lab.import("x.qcow2", json!({})).await.unwrap_err().message.contains("already"));
        drop(turn);
        assert!(task.await.unwrap().unwrap_err().message.contains("cancelled"));
        assert_eq!(lab.0.0.images().await.unwrap()[0]["name"], "x.qcow2");
        std::fs::write(path("y.img.part"), b"x").unwrap();
        Lab::open(&lab.0.1);
        assert!(!lab.upload("y.img.part").exists() && lab.upload("x.qcow2").exists());
    }
}
