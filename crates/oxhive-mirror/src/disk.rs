//! What the kernel knows of the drives and their partitions, and the tools of the system that change them.

use crate::half::{self, Half};
use oxhive_node::drives;
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub type Result<T> = std::result::Result<T, String>;

/// Where things are; the tests have their own.
#[derive(Clone)]
pub struct Places {
    pub sys: PathBuf,
    pub dev: PathBuf,
}

impl Default for Places {
    fn default() -> Self {
        Self { sys: "/sys".into(), dev: "/dev".into() }
    }
}

/// Runs a tool of the system, without a shell and with nothing of our environment. What it says when it fails is the error.
pub fn tool(name: &str, args: &[&str], input: &str, limit: Duration) -> Result<String> {
    let at = ["/usr/sbin", "/sbin", "/usr/bin", "/bin"].iter().map(|d| Path::new(d).join(name)).find(|p| p.is_file()).ok_or_else(|| format!("{name} is not installed"))?;
    let mut child = Command::new(at)
        .args(args)
        .env_clear()
        .envs([("PATH", "/usr/sbin:/usr/bin:/sbin:/bin"), ("LC_ALL", "C")])
        .current_dir("/")
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().map_err(|e| format!("could not run {name}: {e}"))?;
    let _ = child.stdin.take().map(|mut i| i.write_all(input.as_bytes()));
    let read = |s: Option<Box<dyn Read + Send>>| std::thread::spawn(move || {
        let (mut from, mut out) = (s.expect("asked for"), vec![]);
        let _ = from.by_ref().take(4 << 20).read_to_end(&mut out);
        let _ = std::io::copy(&mut from, &mut std::io::sink());
        String::from_utf8_lossy(&out).into_owned()
    });
    let (out, err) = (read(child.stdout.take().map(|s| Box::new(s) as _)), read(child.stderr.take().map(|s| Box::new(s) as _)));
    let since = Instant::now();
    let how = loop {
        match child.try_wait().map_err(|e| format!("lost track of {name}: {e}"))? {
            Some(how) => break how,
            None if since.elapsed() > limit => {
                let _ = child.kill();
                return Err(format!("{name} did not end in {} seconds", limit.as_secs()));
            }
            None => std::thread::sleep(Duration::from_millis(10)),
        }
    };
    let (out, err) = (out.join().unwrap_or_default(), err.join().unwrap_or_default());
    if how.success() {
        return Ok(out);
    }
    let why = if err.trim().is_empty() { out } else { err };
    let why: Vec<&str> = why.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    Err(format!("{name} failed: {}", why[why.len().saturating_sub(3)..].join("; ")))
}

pub fn text(path: impl AsRef<Path>) -> Option<String> {
    Some(std::fs::read_to_string(path).ok()?.trim().to_string()).filter(|t| !t.is_empty())
}

pub fn number(path: impl AsRef<Path>) -> Option<u64> {
    text(path)?.split_whitespace().next()?.parse().ok()
}

#[derive(Clone, Debug, PartialEq)]
pub struct Disk {
    pub name: String,
    /// As the page knows it.
    pub id: String,
    pub model: String,
    pub serial: String,
    pub size: u64,
    pub sector: u64,
    pub rotates: bool,
    pub usb: bool,
    /// Of the whole world: the same by two ways.
    pub world: String,
    /// Where to look for it in the server.
    pub place: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub name: String,
    pub number: u32,
    /// In sectors of the drive.
    pub begins: u64,
    pub size: u64,
}

impl Disk {
    /// The last characters of its serial number, which are the ones that are read on its label.
    pub fn end(&self) -> String {
        let s: Vec<char> = self.serial.chars().filter(char::is_ascii_alphanumeric).collect();
        s[s.len().saturating_sub(4)..].iter().collect()
    }

    pub fn part_name(&self, n: u32) -> String {
        let p = if self.name.ends_with(|c: char| c.is_ascii_digit()) { "p" } else { "" };
        format!("{}{p}{n}", self.name)
    }
}

/// Where it is, from the way that the kernel follows to it.
fn place(sys: &Path, name: &str) -> String {
    let real = sys.join("block").join(name).join("device").canonicalize().unwrap_or_default();
    let steps: Vec<String> = real.iter().map(|s| s.to_string_lossy().into_owned()).collect();
    let pci = |s: &&String| s.len() == 12 && s.as_bytes()[4] == b':' && s.as_bytes()[7] == b':' && s.as_bytes()[10] == b'.';
    // The enclosure of a server says the number that is written on it.
    for box_ in std::fs::read_dir(sys.join("class/enclosure")).into_iter().flatten().flatten() {
        for slot in std::fs::read_dir(box_.path()).into_iter().flatten().flatten() {
            if slot.path().join("device").canonicalize().is_ok_and(|d| d == real) {
                return format!("bay {}", slot.file_name().to_string_lossy().trim());
            }
        }
    }
    if let Some(ata) = steps.iter().find(|s| s.strip_prefix("ata").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))) {
        let port = number(sys.join("class/ata_port").join(ata).join("port_no")).map_or_else(|| ata.clone(), |n| n.to_string());
        return format!("SATA port {port}");
    }
    let Some(card) = steps.iter().rev().find(pci) else { return String::new() };
    for slot in std::fs::read_dir(sys.join("bus/pci/slots")).into_iter().flatten().flatten() {
        if text(slot.path().join("address")).is_some_and(|a| card.starts_with(&a)) {
            return format!("slot {}", slot.file_name().to_string_lossy());
        }
    }
    let far = steps.iter().rev().find(|s| s.split(':').count() == 4).map(|s| format!(", place {}", s.split(':').skip(1).collect::<Vec<_>>().join(":")));
    format!("PCI {card}{}", far.filter(|_| name.starts_with("sd")).unwrap_or_default())
}

impl Places {
    pub fn disks(&self) -> Vec<Disk> {
        drives::list(&self.sys).unwrap_or_default().into_iter().map(|f| {
            let at = self.sys.join("block").join(&f.name);
            let way = at.canonicalize().unwrap_or_default();
            Disk {
                sector: number(at.join("queue/logical_block_size")).unwrap_or(512),
                rotates: number(at.join("queue/rotational")) == Some(1),
                usb: way.iter().any(|s| s.to_string_lossy().starts_with("usb")),
                world: text(at.join("wwid")).or_else(|| text(at.join("device/wwid"))).unwrap_or_default(),
                place: place(&self.sys, &f.name),
                name: f.name, id: f.id, model: f.model.unwrap_or_default(), serial: f.serial.unwrap_or_default(), size: f.size,
            }
        }).collect()
    }

    pub fn parts(&self, disk: &Disk) -> Vec<Part> {
        let at = self.sys.join("block").join(&disk.name);
        let mut out: Vec<Part> = std::fs::read_dir(&at).into_iter().flatten().flatten().filter_map(|e| {
            let p = e.path();
            // The kernel counts them always by 512 bytes.
            let of = |f: &str| number(p.join(f)).map(|n| n * 512 / disk.sector);
            Some(Part { number: number(p.join("partition"))? as u32, begins: of("start")?, size: of("size")?, name: e.file_name().into_string().ok()? })
        }).collect();
        out.sort_by_key(|p| p.number);
        out
    }

    /// The drive that has a partition.
    pub fn disk_of(&self, part: &str) -> Option<String> {
        let real = self.sys.join("class/block").join(part).canonicalize().ok()?;
        if real.join("partition").exists() {
            return real.parent()?.file_name()?.to_str().map(Into::into);
        }
        Some(part.into())
    }

    /// Who uses a drive or one of its partitions: what is mounted, and what is made on it.
    pub fn used_by(&self, disk: &Disk) -> Vec<String> {
        let at = self.sys.join("block").join(&disk.name);
        let mounted = std::fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
        let swaps = std::fs::read_to_string("/proc/swaps").unwrap_or_default();
        let mut out = vec![];
        for (dir, name) in std::iter::once((at.clone(), disk.name.clone())).chain(self.parts(disk).into_iter().map(|p| (at.join(&p.name), p.name))) {
            let dev = text(dir.join("dev")).unwrap_or_default();
            out.extend(mounted.lines().filter(|l| l.split(' ').nth(2) == Some(&dev)).filter_map(|l| l.split(' ').nth(4)).map(String::from));
            out.extend(std::fs::read_dir(dir.join("holders")).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()));
            if swaps.lines().any(|l| l.split_whitespace().next() == Some(&format!("/dev/{name}"))) {
                out.push("swap".into());
            }
        }
        // What has no name here, such as a pool of ZFS, does not share it either.
        let alone = std::fs::OpenOptions::new().read(true).custom_flags(rustix::fs::OFlags::EXCL.bits() as i32).open(self.dev.join(&disk.name));
        if out.is_empty() && alone.is_err() {
            out.push("something else".into());
        }
        out.sort();
        out.dedup();
        out
    }

    pub fn half(&self, part: &str) -> Option<Half> {
        // The kernel writes it while it is read, and then it is half of the one before and half of the new one.
        for wait in [0, 20, 100, 400] {
            std::thread::sleep(std::time::Duration::from_millis(wait));
            let b = direct(&self.dev.join(part), half::AT, half::SIZE).ok()?;
            if let Some(h) = Half::read(&b) {
                return Some(h);
            }
            if !half::begins_as_one(&b) {
                return None;
            }
        }
        None
    }

    /// Every partition that says that it is of that mirror, with what it says. Only of drives: what a file or the disk of a
    /// machine has in it is written by others.
    pub fn halves(&self, set: &[u8; 16]) -> Vec<(String, Half)> {
        let mut names: Vec<String> = std::fs::read_dir(self.sys.join("class/block")).into_iter().flatten().flatten()
            .filter(|e| e.path().join("partition").exists()).filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| !["loop", "nbd", "dm-", "md", "rbd", "drbd", "zram", "ram"].iter().any(|x| n.starts_with(x))).collect();
        names.sort();
        names.into_iter().filter_map(|n| self.half(&n).filter(|h| h.set == *set).map(|h| (n, h))).collect()
    }

    /// The identity of a partition, from the table of the drive.
    pub fn part_id(&self, disk: &Disk, n: u32) -> Option<String> {
        let dev = self.dev.join(&disk.name);
        let head = direct(&dev, disk.sector, 4096).ok()?;
        if &head[..8] != b"EFI PART" || n == 0 {
            return None;
        }
        let w = |b: &[u8], at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap()) as u64;
        let table = u64::from_le_bytes(head[72..80].try_into().unwrap());
        let (many, long) = (w(&head, 80), w(&head, 84));
        if n as u64 > many || !(128..=4096).contains(&long) {
            return None;
        }
        let at = table.checked_mul(disk.sector)? + (n as u64 - 1) * long;
        let all = direct(&dev, at / 4096 * 4096, 8192).ok()?;
        let b = &all[(at % 4096) as usize..][16..32];
        let h = |v: &[usize]| v.iter().map(|n| format!("{:02x}", b[*n])).collect::<String>();
        b.iter().any(|b| *b != 0).then(|| [h(&[3, 2, 1, 0]), h(&[5, 4]), h(&[7, 6]), h(&[8, 9]), h(&[10, 11, 12, 13, 14, 15])].join("-"))
    }
}

/// Memory that begins where a drive can write in it by itself.
pub struct Whole(Vec<u8>, usize, usize);

impl Whole {
    pub fn new(size: usize) -> Self {
        let v = vec![0u8; size + 4096];
        let at = v.as_ptr().align_offset(4096);
        Self(v, at, size)
    }
    pub fn all(&mut self) -> &mut [u8] {
        &mut self.0[self.1..self.1 + self.2]
    }
}

/// Read from the drive, and not from the memory of the system. `size` in blocks of 4096.
pub fn direct(path: &Path, at: u64, size: usize) -> std::io::Result<Vec<u8>> {
    let mut f = std::fs::OpenOptions::new().read(true).custom_flags(rustix::fs::OFlags::DIRECT.bits() as i32).open(path)?;
    f.seek(SeekFrom::Start(at))?;
    let mut b = Whole::new(size);
    let mut done = 0;
    while done < size {
        match f.read(&mut b.all()[done..])? {
            0 => break,
            n => done += n,
        }
    }
    if done < size {
        return Err(std::io::ErrorKind::UnexpectedEof.into());
    }
    Ok(b.all().to_vec())
}
