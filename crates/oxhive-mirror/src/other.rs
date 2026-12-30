//! The drives that are not of the mirror: what each one has, whether it can be put in, and making it ready.

use crate::disk::{Disk, Part, Places, Result, direct, tool};
use crate::half::hex;
use crate::proto::Other;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io::{Seek, SeekFrom, Write};
use std::time::Duration;

const MIB: u64 = 1 << 20;
/// What goes before the half in each drive: the loader for BIOS and the partition to start with. The installer makes the same.
const START: u64 = 1024;

/// What a new half needs to have.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Need {
    /// Bytes of the partition: at least, and as the good one has it.
    pub least: u64,
    pub same: u64,
    pub sector: u64,
}

impl Need {
    pub fn drive(&self) -> u64 {
        // Before the first partition, the one of BIOS, and what the table keeps at the end.
        self.least.div_ceil(MIB) * MIB + (START + 4) * MIB
    }

    /// The size of its partition in a drive: as the good one, or less if it does not fit but is enough.
    fn part(&self, drive: u64) -> u64 {
        let room = drive.saturating_sub((START + 4) * MIB) / MIB * MIB;
        self.same.min(room)
    }
}

/// As people read it, and as the installer writes it.
pub fn size(b: u64) -> String {
    let (n, unit) = [(1_000_000_000_000, "TB"), (1_000_000_000, "GB")].into_iter().find(|u| b >= u.0).unwrap_or((1_000_000, "MB"));
    let t = format!("{:.1}", b as f64 / n as f64);
    format!("{} {unit}", t.strip_suffix(".0").unwrap_or(&t))
}

fn plain(v: &Value) -> String {
    v.as_str().unwrap_or_default().chars().filter(|c| !c.is_control()).take(60).collect()
}

fn named(kind: &str) -> String {
    match kind {
        "LVM2_member" => "part of a group of LVM",
        "linux_raid_member" => "part of a RAID",
        "zfs_member" => "part of a pool of ZFS",
        "ceph_bluestore" => "part of the storage of Ceph",
        "crypto_LUKS" => "an encrypted partition",
        "swap" => "swap",
        "ntfs" => "a file system of Windows",
        "BitLocker" => "an encrypted partition of Windows",
        k => return format!("a file system {k}"),
    }.into()
}

/// From what `lsblk` says of a drive and of what is in it.
fn holds(node: &Value, whole: bool, out: &mut Vec<String>) {
    let (kind, label) = (plain(&node["fstype"]), plain(&node["label"]));
    let inside = node["children"].as_array().map_or(&[][..], |c| c);
    if !kind.is_empty() {
        out.push(if label.is_empty() { named(&kind) } else { format!("{} called '{label}'", named(&kind)) });
    } else if !whole && inside.is_empty() {
        out.push(format!("a partition of {}", size(node["size"].as_u64().unwrap_or(0))));
    }
    if whole && inside.is_empty() && node["pttype"].is_string() {
        out.push("an empty partition table".into());
    }
    inside.iter().for_each(|c| holds(c, false, out));
}

/// Whether there are only zeros where something would be. Data without a header would show in the samples.
fn blank(p: &Places, d: &Disk) -> std::io::Result<bool> {
    let dev = p.dev.join(&d.name);
    for n in 0..65 {
        let at = (n * (d.size / 64)).min(d.size.saturating_sub(MIB)) / 4096 * 4096;
        if direct(&dev, at, (MIB as usize).min((d.size - at) as usize / 4096 * 4096))?.iter().any(|b| *b != 0) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// `ours`: the drives that the mirror uses, which are compared with it.
pub fn look(p: &Places, d: &Disk, need: Need, set: &[u8; 16], ours: &[Disk]) -> Other {
    let used = p.used_by(d);
    let mut has = vec![];
    // One in use is not looked into: it will not be put in.
    let refused = if ours.iter().any(|o| !d.serial.is_empty() && o.serial == d.serial || !d.world.is_empty() && o.world == d.world) {
        "it is the same drive as one of the mirror, seen in another way".into()
    } else if !used.is_empty() {
        "it is in use".into()
    } else if d.usb {
        "it is connected by USB, which lets go of a drive now and then".to_string()
    } else if d.size < need.drive() {
        format!("it is too small: {} are needed", size(need.drive()))
    } else if d.sector != need.sector {
        format!("its sectors are of {} bytes, and those of the other one of {}: what one writes in one step, the other does not", d.sector, need.sector)
    } else if crate::disk::number(p.sys.join("block").join(&d.name).join("ro")) == Some(1) {
        "it only lets itself be read".into()
    } else {
        let all = tool("lsblk", &["-Jbo", "NAME,SIZE,FSTYPE,LABEL,PTTYPE", &p.dev.join(&d.name).to_string_lossy()], "", Duration::from_secs(20)).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok());
        if let Some(n) = all.as_ref().and_then(|a| a["blockdevices"].get(0)) {
            holds(n, true, &mut has);
        }
        if p.parts(d).iter().any(|x| p.half(&x.name).is_some_and(|h| h.set == *set)) {
            has.retain(|h| !h.starts_with("part of a RAID"));
            has.insert(0, "an old half of this same mirror".into());
        }
        match blank(p, d) {
            Ok(false) if has.is_empty() => { has.push("something that is not recognised".into()); String::new() }
            Ok(_) => String::new(),
            Err(e) => format!("it cannot be read: {e}"),
        }
    };
    let mut once = std::collections::BTreeSet::new();
    has.retain(|h| once.insert(h.clone()));
    let mut seal = Sha256::new();
    for t in [&d.id, &d.serial, &d.size.to_string(), &d.sector.to_string(), &refused].into_iter().chain(&has) {
        seal.update((t.len() as u64).to_le_bytes());
        seal.update(t);
    }
    let asks_for = (!has.is_empty()).then(|| if d.end().len() == 4 { "serial" } else { "size" }.to_string());
    Other { id: d.id.clone(), name: d.name.clone(), model: d.model.clone(), serial: d.serial.clone(), size: d.size, place: d.place.clone(), refused, holds: has, asks_for, written: size(d.size), seal: hex(&seal.finalize()[..16]) }
}

/// Whether somebody looked at it before accepting that what it has is lost.
pub fn accepted(o: &Other, d: &Disk, words: &str) -> bool {
    match o.asks_for.as_deref() {
        None => true,
        Some("serial") => words.trim().eq_ignore_ascii_case(&d.end()),
        Some(_) => words.split_whitespace().collect::<String>().replace(',', ".").eq_ignore_ascii_case(&size(d.size).replace(' ', "")),
    }
}

/// Some drives say that they are larger than they are, and lose what is written beyond, or put it over what was before. A mark of its
/// own in many places, and all of them read when the last one is written. The installer does the same.
fn keeps(p: &Places, d: &Disk) -> Result<()> {
    const BLOCK: u64 = 4096;
    let dev = p.dev.join(&d.name);
    let own = std::fs::read("/proc/sys/kernel/random/uuid").unwrap_or_default();
    let mark = |at: u64| {
        let one = Sha256::new().chain_update(&own).chain_update(at.to_le_bytes()).finalize();
        one.iter().copied().cycle().take(BLOCK as usize).collect::<Vec<u8>>()
    };
    // What they really have is usually a power of two.
    let mut places: Vec<u64> = (0..64).map(|k| k * (d.size / 64)).chain((26..63).map(|k| 1 << k)).chain([d.size - BLOCK]).filter(|at| *at <= d.size - BLOCK).map(|at| at / BLOCK * BLOCK).collect();
    places.sort();
    places.dedup();
    let write = || -> std::io::Result<()> {
        let mut f = std::fs::OpenOptions::new().write(true).open(&dev)?;
        for at in &places {
            f.seek(SeekFrom::Start(*at))?;
            f.write_all(&mark(*at))?;
        }
        f.sync_all()
    };
    write().map_err(|e| format!("the drive cannot be written: {e}"))?;
    for at in places {
        let b = direct(&dev, at, BLOCK as usize).map_err(|e| format!("the drive cannot be read {} from its beginning: {e}", size(at)))?;
        if b != mark(at) {
            return Err(format!("the drive says that it has {}, but it did not keep what was written {} from its beginning. It is failing, or it is smaller than it says", size(d.size), size(at)));
        }
    }
    Ok(())
}

const SOON: Duration = Duration::from_secs(120);

/// Erases a drive and makes its partitions. It returns the one of the half.
pub fn prepare(p: &Places, d: &Disk, need: Need) -> Result<Part> {
    let dev = format!("/dev/{}", d.name);
    for x in p.parts(d).iter().rev() {
        let _ = tool("wipefs", &["-af", &format!("/dev/{}", x.name)], "", SOON);
    }
    tool("wipefs", &["-af", &dev], "", SOON)?;
    // It fails if the table was damaged, and erases it all the same.
    let _ = tool("sgdisk", &["--zap-all", &dev], "", SOON);
    keeps(p, d)?;
    let half = need.part(d.size) / MIB;
    tool("sgdisk", &["-n1:0:+1M", "-t1:ef02", &format!("-n2:0:+{START}M"), "-t2:ef00", &format!("-n3:0:+{half}M"), "-t3:fd00", &dev], "", SOON)?;
    let _ = tool("partprobe", &[&dev], "", SOON);
    let _ = tool("udevadm", &["settle", "--timeout=30"], "", SOON);
    let parts = p.parts(d);
    let of = |n: u32| parts.iter().find(|p| p.number == n).cloned().ok_or("the new partitions of the drive did not appear");
    let (start, half) = (of(2)?, of(3)?);
    if half.size * d.sector < need.least {
        return Err("the partition for the mirror came out too small".into());
    }
    for x in [&start, &half] {
        tool("wipefs", &["-af", &format!("/dev/{}", x.name)], "", SOON)?;
    }
    crate::both::make_fat(&p.dev.join(&start.name))?;
    Ok(half)
}

/// Takes away what says that it is of the mirror, so that it is never taken for a half again.
pub fn forget(part: &str) -> Result<()> {
    crate::array::mdadm(&["--zero-superblock", &format!("/dev/{part}")]).map(drop)
}

pub fn need(p: &Places, side: &crate::both::Side) -> Need {
    let same = p.parts(&side.disk).iter().find(|x| x.name == side.part).map_or(0, |x| x.size * side.disk.sector);
    Need { least: (side.half.begins + side.half.size) * 512, same, sector: side.disk.sector }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn what_a_drive_has_is_said() {
        let say = |v: Value| { let mut o = vec![]; holds(&v, true, &mut o); o };
        assert!(say(json!({"name": "sda", "size": 1000, "fstype": null, "label": null, "pttype": null})).is_empty());
        assert_eq!(say(json!({"name": "sda", "pttype": "gpt", "children": [{"size": 500_000_000_000u64, "fstype": "ntfs", "label": "Old\u{7}"}, {"size": 1_500_000_000, "fstype": null}]})), ["a file system of Windows called 'Old'", "a partition of 1.5 GB"]);
        assert_eq!(say(json!({"name": "sda", "pttype": "dos"})), ["an empty partition table"]);
        assert_eq!((size(4_000_787_030_016), size(500_107_862_016), size(512 << 20)), ("4 TB".into(), "500.1 GB".into(), "536.9 MB".into()));
    }

    fn disk(serial: &str, size: u64) -> Disk {
        Disk { name: "sdb".into(), id: "x".into(), model: "M".into(), serial: serial.into(), size, sector: 512, rotates: false, usb: false, world: "".into(), place: "".into() }
    }

    #[test]
    fn only_who_looked_at_it_can_erase_it() {
        let o = |asks: Option<&str>| Other { id: "x".into(), name: "sdb".into(), model: "".into(), serial: "".into(), size: 0, place: "".into(), refused: "".into(), holds: vec![], asks_for: asks.map(Into::into), written: "".into(), seal: "".into() };
        let d = disk("WD-ab12", 4_000_787_030_016);
        assert!(accepted(&o(Some("serial")), &d, " AB12 ") && !accepted(&o(Some("serial")), &d, "") && !accepted(&o(Some("serial")), &d, "WD-AB12"));
        assert!(accepted(&o(Some("size")), &d, "4 TB") && !accepted(&o(Some("size")), &d, "4"));
        assert!(accepted(&o(None), &d, ""));
    }

    #[test]
    fn a_drive_a_bit_smaller_fits_and_a_smaller_one_does_not() {
        // As the installer leaves it in one of 500.1 GB, with a hundredth free.
        let drive = 500_107_862_016u64;
        let same = (drive - drive / 100 - 1028 * MIB) / MIB * MIB;
        let need = Need { least: same - 3 * MIB, same, sector: 512 };
        assert!(need.drive() <= drive - drive / 100 + MIB && need.part(drive) == same);
        let small = need.drive();
        assert!(need.part(small) >= need.least && need.part(small) <= need.same);
    }
}
