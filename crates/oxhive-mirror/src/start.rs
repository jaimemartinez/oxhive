//! What each drive starts with, in a partition of its own (FAT): the loaders, the kernels, and which of them is the one of now.
//!
//! The loader never looks inside of the mirror. GRUB can read one, but it takes the first half that it finds: it does not look
//! at which one is newer, nor at whether it was only half filled. So here is everything that it needs, whole, in each drive.
//!
//! Nothing that is in use is ever written over. What is new goes beside, with a name made of what it is, and is read again from
//! the drive; then one sector says that this is the one of now. A cut at any moment leaves the one of before.

use crate::disk::{Result, direct, text, tool};
use crate::half::hex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Its folder in that partition.
const OURS: &str = "oxhive";
const POINTERS: [&str; 2] = ["start.env", "start2.env"];
/// Kernels that are kept, besides the one that is running.
const KERNELS: usize = 3;
/// The numbers of GRUB have 32 bits, one of them for the sign.
const YEAR_ZERO: u64 = 1_750_000_000;

/// Which one is newer, as people read them: `6.12.9` before `6.12.10`.
pub fn by_version(a: &str, b: &str) -> Ordering {
    fn pieces(t: &str) -> Vec<(String, u64)> {
        let mut out = vec![];
        let mut rest = t;
        while !rest.is_empty() {
            let n = rest.find(|c: char| c.is_ascii_digit()).unwrap_or(rest.len());
            let (word, more) = rest.split_at(n);
            let d = more.find(|c: char| !c.is_ascii_digit()).unwrap_or(more.len());
            out.push((word.into(), more[..d].parse().unwrap_or(u64::MAX)));
            rest = &more[d..];
        }
        out
    }
    pieces(a).cmp(&pieces(b)).then_with(|| a.cmp(b))
}

/// Which menu is the one of now, in one sector.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pointer {
    pub mirror: String,
    /// Which half goes with this partition.
    pub half: String,
    /// It only grows. The drive with the highest one is the one that was in use last.
    pub life: u64,
    pub menu: String,
}

impl Pointer {
    pub fn bytes(&self) -> Vec<u8> {
        let t = format!("# GRUB Environment Block\noxhive_mirror={}\noxhive_half={}\noxhive_life={}\noxhive_menu={}\n", self.mirror, self.half, self.life, self.menu);
        let mut b = t.into_bytes();
        debug_assert!(b.len() <= 512, "it has to fit in the first sector");
        b.resize(1024, b'#');
        b
    }

    pub fn read(b: &[u8]) -> Option<Self> {
        let t = std::str::from_utf8(b).ok()?.strip_prefix("# GRUB Environment Block\n")?;
        let of = |k: &str| t.lines().find_map(|l| l.strip_prefix(k)?.strip_prefix('=').map(String::from));
        Some(Self { mirror: of("oxhive_mirror")?, half: of("oxhive_half")?, life: of("oxhive_life")?.parse().ok()?, menu: of("oxhive_menu")? })
    }
}

/// The first file that the signed loader reads.
const FIRST: &str = "# Written by oxhive-mirror: a change here is lost.\nconfigfile ($root)/oxhive/grub.cfg\n";

/// Looks in every drive for the one that was in use last, so that one that was away hands over to the newer one.
fn choice(mirror: &str) -> String {
    r#"# Written by oxhive-mirror: a change here is lost. The menus are made from /etc/default/grub and /etc/default/grub.d.
set own="($root)"
set best=""
set life=0
function oxhive_look {
  for f in start start2; do
    if [ -f "$1/oxhive/$f.env" ]; then
      set oxhive_mirror=""
      set oxhive_life=0
      set oxhive_menu=""
      set oxhive_half=""
      load_env --file "$1/oxhive/$f.env" oxhive_mirror oxhive_half oxhive_life oxhive_menu
      if [ "$oxhive_mirror" = "@MIRROR@" -a "$oxhive_life" -gt "$life" -a -f "$1/oxhive/menu-$oxhive_menu.cfg" ]; then
        set life="$oxhive_life"
        set best="$1"
        set menu="$oxhive_menu"
        set half="$oxhive_half"
      fi
    fi
  done
}
oxhive_look "$own"
for d in (hd*,gpt2); do
  oxhive_look "$d"
done
# From the best drive, and from any other that has the same if that one does not let it be read.
function oxhive_start {
  set k="$1"
  shift
  for d in "$best" (hd*,gpt2); do
    if [ -f "$d/oxhive/k/$k/vmlinuz" -a -f "$d/oxhive/k/$k/initrd" ]; then
      echo "Starting from $d ..."
      if linux "$d/oxhive/k/$k/vmlinuz" "$@" "oxhive.half=$half"; then
        if initrd "$d/oxhive/k/$k/initrd"; then
          boot
        fi
      fi
    fi
  done
  echo "No drive has this kernel whole."
  sleep 5
}
if [ -n "$best" ]; then
  source "$best/oxhive/menu-$menu.cfg"
else
  echo "No drive says which kernel is the one of now. Trying what this one has."
  set best="$own"
  for m in $own/oxhive/menu-*.cfg; do
    source "$m"
  done
fi
"#.replace("@MIRROR@", mirror)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Kernel {
    pub version: String,
    /// Its folder: the version and what both files are.
    pub id: String,
    pub files: [PathBuf; 2],
}

/// What GRUB gives to the kernel, from the files where an administrator changes it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Given {
    pub root: String,
    pub always: Vec<String>,
    /// Not when it is started to repair it.
    pub normal: Vec<String>,
    pub wait: String,
}

fn quoted(w: &str) -> Option<String> {
    // A quote inside would end it, and everything after would be an order for the loader.
    (!w.contains('\'') && !w.chars().any(char::is_control)).then(|| format!("'{w}'"))
}

pub fn menu(kernels: &[Kernel], given: &Given) -> Result<String> {
    let all = |more: &[&[String]]| -> Result<String> {
        let words = std::iter::once(format!("root={}", given.root)).chain(["ro".into()]).chain(more.iter().flat_map(|m| m.iter().cloned()));
        Ok(words.map(|w| quoted(&w).ok_or_else(|| format!("what the kernel is given has something that cannot be written in the menu: {w}"))).collect::<Result<Vec<_>>>()?.join(" "))
    };
    let wait = if !given.wait.is_empty() && given.wait.bytes().all(|b| b.is_ascii_digit()) { &given.wait } else { "3" };
    let mut out = format!("set timeout={wait}\nset default=0\nset fallback=1\n");
    let mut add = |title: String, k: &Kernel, words: &str| out.push_str(&format!("menuentry '{title}' {{\n  oxhive_start '{}' {words}\n}}\n", k.id));
    for (n, k) in kernels.iter().enumerate() {
        let title = if n == 0 { "Oxhive".into() } else { format!("Oxhive, with the kernel {}", k.version) };
        add(title, k, &all(&[&given.always, &given.normal])?);
    }
    for k in kernels {
        add(format!("Oxhive, to repair it, with the kernel {}", k.version), k, &all(&[&given.always, &["single".into()]])?);
    }
    Ok(out)
}

/// The identity of what is written.
fn short(b: &[u8]) -> String {
    hex(&Sha256::digest(b)[..6])
}

fn whole(path: &Path) -> std::io::Result<[u8; 32]> {
    let (mut f, mut h, mut b) = (File::open(path)?, Sha256::new(), vec![0; 1 << 20]);
    loop {
        match f.read(&mut b)? {
            0 => return Ok(h.finalize().into()),
            n => h.update(&b[..n]),
        }
    }
}

/// The same, from the drive.
fn whole_direct(path: &Path) -> std::io::Result<[u8; 32]> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new().read(true).custom_flags(rustix::fs::OFlags::DIRECT.bits() as i32).open(path)?;
    let (mut h, mut b) = (Sha256::new(), crate::disk::Whole::new(1 << 20));
    loop {
        match f.read(b.all())? {
            0 => return Ok(h.finalize().into()),
            n => h.update(&b.all()[..n]),
        }
    }
}

fn id_of(version: &str, sums: &[[u8; 32]; 2]) -> String {
    format!("{version}-{}", short(&sums.concat()))
}

/// What was read of each file, so that it is only read again when it changed.
#[derive(Default, Serialize, Deserialize)]
pub struct Known(BTreeMap<String, (u64, i64, i64, u64, String)>);

impl Known {
    pub fn load(path: &Path) -> Self {
        std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    fn sum(&mut self, path: &Path) -> std::io::Result<[u8; 32]> {
        let (m, k) = (std::fs::metadata(path)?, path.to_string_lossy().into_owned());
        let now = (m.len(), m.mtime(), m.mtime_nsec(), m.ino());
        if let Some((a, b, c, d, s)) = self.0.get(&k)
            && (*a, *b, *c, *d) == now
            && s.len() == 64
        {
            let mut out = [0; 32];
            if out.iter_mut().enumerate().all(|(n, o)| u8::from_str_radix(&s[n * 2..n * 2 + 2], 16).map(|v| *o = v).is_ok()) {
                return Ok(out);
            }
        }
        let s = whole(path)?;
        self.0.insert(k, (now.0, now.1, now.2, now.3, hex(&s)));
        Ok(s)
    }
}

/// Everything that a partition to start with has to have.
#[derive(Clone, Debug, PartialEq)]
pub struct Wanted {
    pub mirror: String,
    /// Small ones, by their path in the partition. First those that any firmware looks for.
    pub files: Vec<(String, Vec<u8>)>,
    pub kernels: Vec<Kernel>,
    pub menu: String,
}

/// Where the packages of the system leave the signed loaders, and how they are called in the partition.
const LOADERS: [(&str, &str); 6] = [
    ("/usr/lib/shim/mmx64.efi.signed", "EFI/BOOT/mmx64.efi"),
    ("/usr/lib/grub/x86_64-efi-signed/grubx64.efi.signed", "EFI/BOOT/grubx64.efi"),
    ("/usr/lib/shim/shimx64.efi.signed", "EFI/BOOT/BOOTX64.EFI"),
    ("/usr/lib/shim/mmx64.efi.signed", "EFI/debian/mmx64.efi"),
    ("/usr/lib/grub/x86_64-efi-signed/grubx64.efi.signed", "EFI/debian/grubx64.efi"),
    ("/usr/lib/shim/shimx64.efi.signed", "EFI/debian/shimx64.efi"),
];

/// The system that is mounted in `/`, by its name in LVM.
fn root() -> Result<String> {
    let t = std::fs::read_to_string("/proc/self/mountinfo").map_err(|e| e.to_string())?;
    let line = t.lines().find(|l| l.split(' ').nth(4) == Some("/")).ok_or("it is not known what is mounted in /")?;
    let source = line.split(" - ").nth(1).and_then(|r| r.split(' ').nth(1)).unwrap_or_default();
    if !source.starts_with("/dev/mapper/") {
        return Err(format!("the system is on {source}, and it was expected in LVM"));
    }
    Ok(source.into())
}

pub fn given() -> Result<Given> {
    let script = r#"set -e; [ ! -f /etc/default/grub ] || . /etc/default/grub; for f in /etc/default/grub.d/*.cfg; do [ ! -f "$f" ] || . "$f"; done
printf '%s\n' "$(echo $GRUB_CMDLINE_LINUX)" "$(echo $GRUB_CMDLINE_LINUX_DEFAULT)" "$GRUB_TIMEOUT""#;
    let out = tool("sh", &["-c", script, "grub-mkconfig"], "", Duration::from_secs(20))?;
    let l: Vec<&str> = out.lines().collect();
    let words = |n: usize| l.get(n).unwrap_or(&"").split_whitespace().map(String::from).collect();
    Ok(Given { root: root()?, always: words(0), normal: words(1), wait: l.get(2).unwrap_or(&"").trim().into() })
}

impl Wanted {
    /// From the system that is running, or from the one that is being installed, which is entered first.
    pub fn now(mirror: &str, known: &mut Known) -> Result<Self> {
        let mut files = vec![];
        for (from, to) in LOADERS {
            files.push((to.into(), std::fs::read(from).map_err(|e| format!("{from}: {e}"))?));
        }
        files.push(("EFI/debian/grub.cfg".into(), FIRST.into()));
        files.push((format!("{OURS}/grub.cfg"), choice(mirror).into()));
        let mut versions: Vec<String> = std::fs::read_dir("/boot").map_err(|e| format!("/boot: {e}"))?.flatten()
            .filter_map(|e| e.file_name().to_str()?.strip_prefix("vmlinuz-").map(String::from))
            // In the middle of an update there is a kernel without what it starts with. It is not one yet.
            .filter(|v| Path::new(&format!("/boot/initrd.img-{v}")).is_file() && v.bytes().all(|b| b.is_ascii_alphanumeric() || b"._+~-".contains(&b))).collect();
        versions.sort_by(|a, b| by_version(b, a));
        let running = text("/proc/sys/kernel/osrelease").unwrap_or_default();
        let mut n = 0;
        versions.retain(|v| { n += 1; n <= KERNELS || *v == running });
        let mut kernels = vec![];
        for version in versions {
            let paths = [PathBuf::from(format!("/boot/vmlinuz-{version}")), PathBuf::from(format!("/boot/initrd.img-{version}"))];
            let mut sum = |p: &Path| known.sum(p).map_err(|e| format!("{}: {e}", p.display()));
            let sums = [sum(&paths[0])?, sum(&paths[1])?];
            kernels.push(Kernel { id: id_of(&version, &sums), version, files: paths });
        }
        if kernels.is_empty() {
            return Err("there is no kernel in /boot with what it starts with".into());
        }
        let menu = menu(&kernels, &given()?)?;
        Ok(Self { mirror: mirror.into(), files, kernels, menu })
    }

    fn menu_id(&self) -> String {
        short(self.menu.as_bytes())
    }

    /// The highest that a partition says, in any of its two copies.
    pub fn pointer(at: &Path) -> Option<Pointer> {
        POINTERS.iter().filter_map(|p| Pointer::read(&std::fs::read(at.join(OURS).join(p)).ok()?)).max_by_key(|p| p.life)
    }

    /// What is not as it should be. `deep`: everything is read from the drive.
    pub fn differs(&self, at: &Path, half: &str, deep: bool) -> Vec<String> {
        let mut out = vec![];
        for (name, what) in &self.files {
            let same = if deep { whole_direct(&at.join(name)).is_ok_and(|s| s == <[u8; 32]>::from(Sha256::digest(what))) } else { std::fs::read(at.join(name)).is_ok_and(|b| b == *what) };
            if !same {
                out.push(name.clone());
            }
        }
        for k in &self.kernels {
            if !self.has(at, k, deep) {
                out.push(format!("the kernel {}", k.version));
            }
        }
        let ours = at.join(OURS);
        if !std::fs::read(ours.join(format!("menu-{}.cfg", self.menu_id()))).is_ok_and(|b| b == self.menu.as_bytes()) {
            out.push("the menu".into());
        }
        for p in POINTERS {
            let right = std::fs::read(ours.join(p)).ok().and_then(|b| Pointer::read(&b)).is_some_and(|p| (p.mirror == self.mirror) && p.half == half && p.menu == self.menu_id());
            if !right && !out.iter().any(|o| o == "which kernel is the one of now") {
                out.push("which kernel is the one of now".into());
            }
        }
        out
    }

    fn has(&self, at: &Path, k: &Kernel, deep: bool) -> bool {
        let dir = at.join(OURS).join("k").join(&k.id);
        let its = [dir.join("vmlinuz"), dir.join("initrd")];
        if deep {
            return matches!((whole_direct(&its[0]), whole_direct(&its[1])), (Ok(a), Ok(b)) if id_of(&k.version, &[a, b]) == k.id);
        }
        its.iter().zip(&k.files).all(|(a, b)| matches!((std::fs::metadata(a), std::fs::metadata(b)), (Ok(a), Ok(b)) if a.len() == b.len()))
    }

    /// Makes one partition as it should be. `deep`: what is there is not taken for good because of its size.
    pub fn write(&self, at: &Path, half: &str, life: u64, deep: bool) -> Result<()> {
        let ours = at.join(OURS);
        let said = |p: &Path, e: std::io::Error| format!("{}: {e}", p.strip_prefix(at).unwrap_or(p).display());
        std::fs::create_dir_all(ours.join("k")).map_err(|e| said(&ours, e))?;
        // What a cut left halfway, and what neither the one of now nor the new one use.
        let now = Self::pointer(at).map(|p| p.menu).unwrap_or_default();
        let old = std::fs::read_to_string(ours.join(format!("menu-{now}.cfg"))).unwrap_or_default();
        self.sweep(&ours, &[&old, &self.menu]);
        for k in self.kernels.iter().filter(|k| !self.has(at, k, deep)) {
            let (dir, new) = (ours.join("k").join(&k.id), ours.join("k").join("new"));
            let _ = std::fs::remove_dir_all(&new);
            std::fs::create_dir_all(&new).map_err(|e| said(&new, e))?;
            for (from, to) in k.files.iter().zip(["vmlinuz", "initrd"]) {
                let to = new.join(to);
                let copy = || -> std::io::Result<()> {
                    let mut f = File::create(&to)?;
                    std::io::copy(&mut File::open(from)?, &mut f)?;
                    f.sync_all()
                };
                copy().map_err(|e| said(&to, e))?;
            }
            let read = |n: &str| whole_direct(&new.join(n)).map_err(|e| said(&new.join(n), e));
            if id_of(&k.version, &[read("vmlinuz")?, read("initrd")?]) != k.id {
                return Err(format!("the kernel {} is not what was written", k.version));
            }
            // One that is there is damaged: the rest of the drives have it, and this one is written again.
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::rename(&new, &dir).map_err(|e| said(&dir, e))?;
            settle(&ours.join("k")).map_err(|e| said(&dir, e))?;
        }
        let mut last = "";
        for (name, what) in &self.files {
            // One folder of loaders whole, and only then the other one.
            let folder = name.rsplit_once('/').map_or("", |f| f.0);
            if folder != last {
                rustix::fs::syncfs(File::open(at).map_err(|e| said(at, e))?).map_err(|e| said(at, e.into()))?;
                last = folder;
            }
            keep(&at.join(name), what).map_err(|e| said(&at.join(name), e))?;
        }
        let menu = ours.join(format!("menu-{}.cfg", self.menu_id()));
        keep(&menu, self.menu.as_bytes()).map_err(|e| said(&menu, e))?;
        rustix::fs::syncfs(File::open(at).map_err(|e| said(at, e))?).map_err(|e| said(at, e.into()))?;
        let p = Pointer { mirror: self.mirror.clone(), half: half.into(), life, menu: self.menu_id() }.bytes();
        for name in POINTERS {
            point(&ours.join(name), &p).map_err(|e| said(&ours.join(name), e))?;
        }
        self.sweep(&ours, &[&self.menu]);
        rustix::fs::syncfs(File::open(at).map_err(|e| said(at, e))?).map_err(|e| said(at, e.into()))
    }

    /// Leaves only the menus that are given, and the kernels that they name.
    fn sweep(&self, ours: &Path, menus: &[&str]) {
        let keep: Vec<String> = menus.iter().map(|m| format!("menu-{}.cfg", short(m.as_bytes()))).collect();
        for e in std::fs::read_dir(ours).into_iter().flatten().flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if n.ends_with(".new") || n.starts_with("menu-") && !keep.contains(&n) {
                let _ = std::fs::remove_file(e.path());
            }
        }
        for e in std::fs::read_dir(ours.join("k")).into_iter().flatten().flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if !menus.iter().any(|m| m.contains(&format!("'{n}'"))) {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }
}

/// Only what is in this folder goes to the drive before what comes next.
fn settle(dir: &Path) -> std::io::Result<()> {
    File::open(dir)?.sync_all()
}

/// A small file, whole or not at all, and read again.
fn keep(path: &Path, what: &[u8]) -> std::io::Result<()> {
    let sum: [u8; 32] = Sha256::digest(what).into();
    if whole_direct(path).is_ok_and(|s| s == sum) {
        return Ok(());
    }
    let dir = path.parent().expect("it has a folder");
    std::fs::create_dir_all(dir)?;
    let new = path.with_extension("new");
    let mut f = File::create(&new)?;
    f.write_all(what)?;
    f.sync_all()?;
    if whole_direct(&new)? != sum {
        return Err(std::io::Error::other("it is not what was written"));
    }
    // FAT frees the room of the one of before at once, and that can get to the drive before the new name does: after a cut there would be neither.
    // While it is open it is not freed.
    let before = File::open(path).ok();
    std::fs::rename(&new, path)?;
    f.sync_all()?;
    settle(dir)?;
    drop(before);
    Ok(())
}

/// In its place, without a new one: it is one sector, and a drive writes a sector whole or leaves it as it was.
fn point(path: &Path, what: &[u8]) -> std::io::Result<()> {
    if std::fs::metadata(path).is_ok_and(|m| m.len() == what.len() as u64) {
        let mut f = std::fs::OpenOptions::new().write(true).open(path)?;
        f.write_all(what)?;
        f.sync_all()?;
    } else {
        keep(path, what)?;
    }
    if direct_small(path)? != what {
        return Err(std::io::Error::other("it is not what was written"));
    }
    Ok(())
}

fn direct_small(path: &Path) -> std::io::Result<Vec<u8>> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new().read(true).custom_flags(rustix::fs::OFlags::DIRECT.bits() as i32).open(path)?;
    let mut b = crate::disk::Whole::new(4096);
    let n = f.read(b.all())?;
    Ok(b.all()[..n].to_vec())
}

pub fn next_life(before: u64) -> u64 {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    // The clock can be wrong. What there is says at least where it was.
    now.saturating_sub(YEAR_ZERO).max(before + 1).min(i32::MAX as u64 - 1)
}

const MODULES: [&str; 20] = ["biosdisk", "part_gpt", "fat", "normal", "configfile", "linux", "test", "loadenv", "regexp", "echo", "ls", "cat", "search", "all_video", "minicmd", "sleep", "halt", "reboot", "serial", "terminal"];
const PC: &str = "/usr/lib/grub/i386-pc";

/// The loader for BIOS, that looks in the partition to start with of its own drive, and its first sector.
pub fn bios(tmp: &Path) -> Result<(Vec<u8>, Vec<u8>)> {
    let out = tmp.join("core.img");
    let mut a = vec!["-d", PC, "-O", "i386-pc", "-p", "(,gpt2)/oxhive", "-o", out.to_str().ok_or("a folder with a strange name")?];
    a.extend(MODULES);
    tool("grub-mkimage", &a, "", Duration::from_secs(60))?;
    let image = std::fs::read(&out).map_err(|e| e.to_string());
    let _ = std::fs::remove_file(&out);
    Ok((std::fs::read(format!("{PC}/boot.img")).map_err(|e| format!("{PC}/boot.img: {e}"))?, image?))
}

/// Whether both places of the loader of BIOS are as they should be. If not, and `write`, it is written: where nobody looks now first.
pub fn bios_on(dev: &Path, begins: u64, boot: &[u8], image: &[u8], write: bool) -> Result<bool> {
    use crate::bios::{PLACES, core, first, place};
    let said = |e: std::io::Error| format!("the loader for BIOS: {e}");
    let head = |n: usize| direct(dev, 0, n).map_err(said);
    let now = head(4096)?[..512].to_vec();
    let used = place(&now, begins);
    let good = |at: u64| -> Result<bool> {
        let want = core(image, at)?;
        let size = want.len().div_ceil(4096) * 4096;
        Ok(direct(dev, at * 512, size).is_ok_and(|b| b[..want.len()] == want[..]))
    };
    if let Some(p) = used
        && good(begins + PLACES[p])?
        && first(&now, boot, begins + PLACES[p])? == now
    {
        return Ok(true);
    }
    if !write {
        return Ok(false);
    }
    let at = begins + PLACES[used.map_or(0, |p| 1 - p)];
    let put = |at: u64, what: &[u8]| -> std::io::Result<()> {
        use std::io::Seek;
        let mut f = std::fs::OpenOptions::new().write(true).open(dev)?;
        f.seek(std::io::SeekFrom::Start(at * 512))?;
        f.write_all(what)?;
        f.sync_all()
    };
    put(at, &core(image, at)?).map_err(said)?;
    if !good(at)? {
        return Err("the loader for BIOS is not what was written".into());
    }
    put(0, &first(&now, boot, at)?).map_err(said)?;
    bios_on(dev, begins, boot, image, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_go_as_people_read_them() {
        let mut v = vec!["6.12.9+deb13-amd64", "6.12.10+deb13-amd64", "6.12.10+deb13.1-amd64", "7.0.1-amd64", "6.9-amd64"];
        v.sort_by(|a, b| by_version(b, a));
        assert_eq!(v, ["7.0.1-amd64", "6.12.10+deb13.1-amd64", "6.12.10+deb13-amd64", "6.12.9+deb13-amd64", "6.9-amd64"]);
    }

    #[test]
    fn the_pointer_fits_in_one_sector() {
        let p = Pointer { mirror: crate::half::uuid(&[0xab; 16]), half: crate::half::uuid(&[0xcd; 16]), life: i32::MAX as u64, menu: "0123456789ab".into() };
        let b = p.bytes();
        assert_eq!(b.len(), 1024);
        assert!(b[512..].iter().all(|c| *c == b'#') && b[511] == b'#');
        assert_eq!(Pointer::read(&b), Some(p));
        assert_eq!(Pointer::read(b"nothing"), None);
        assert!(next_life(5) > 5 && next_life(i32::MAX as u64) < i32::MAX as u64);
    }

    #[test]
    fn nothing_that_is_given_to_the_kernel_is_an_order_for_the_loader() {
        let k = |v: &str| Kernel { version: v.into(), id: format!("{v}-0123"), files: Default::default() };
        let g = Given { root: "/dev/mapper/oxhive1-system".into(), always: vec!["console=ttyS0,115200".into(), "a=$b;c".into()], normal: vec!["quiet".into()], wait: "7".into() };
        let m = menu(&[k("6.12.10"), k("6.12.9")], &g).unwrap();
        assert!(m.starts_with("set timeout=7\n"));
        let titles: Vec<_> = m.lines().filter(|l| l.starts_with("menuentry")).collect();
        assert_eq!(titles.len(), 4);
        assert!(titles[0].contains("'Oxhive'") && titles[1].contains("6.12.9") && titles[2].contains("repair"));
        assert!(m.contains("oxhive_start '6.12.10-0123' 'root=/dev/mapper/oxhive1-system' 'ro' 'console=ttyS0,115200' 'a=$b;c' 'quiet'\n"));
        assert!(!titles[2].contains("quiet") && m.contains("'single'"));
        assert!(menu(&[k("1")], &Given { always: vec!["a='b".into()], ..g.clone() }).is_err());
        assert!(menu(&[k("1")], &Given { wait: "3; halt".into(), ..g }).unwrap().starts_with("set timeout=3\n"));
    }

    /// In a folder, without FAT: what is there after each step is the same.
    #[test]
    fn a_partition_is_made_kept_and_repaired() {
        // Not where temporary files usually go: that can be memory, and there nothing can be read past the memory.
        let dir = std::path::Path::new("/var/tmp").join(format!("oxhive-start-{}", std::process::id()));
        let (boot, at) = (dir.join("boot"), dir.join("at"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&boot).unwrap();
        std::fs::create_dir_all(&at).unwrap();
        let mut known = Known::default();
        let mut kernel = |v: &str, what: &str| {
            let files = [boot.join(format!("vmlinuz-{v}")), boot.join(format!("initrd.img-{v}"))];
            std::fs::write(&files[0], format!("kernel {what}")).unwrap();
            std::fs::write(&files[1], format!("initrd {what}")).unwrap();
            let s = [known.sum(&files[0]).unwrap(), known.sum(&files[1]).unwrap()];
            Kernel { version: v.into(), id: id_of(v, &s), files }
        };
        let want = |k: Vec<Kernel>| Wanted { mirror: "m".into(), files: vec![("EFI/BOOT/BOOTX64.EFI".into(), b"shim".to_vec()), ("oxhive/grub.cfg".into(), choice("m").into())], menu: menu(&k, &Given { root: "/dev/mapper/a".into(), ..Given::default() }).unwrap(), kernels: k };
        let one = want(vec![kernel("1", "a")]);
        assert!(one.differs(&at, "h", false).len() >= 4);
        one.write(&at, "h", 5, false).unwrap();
        assert!(one.differs(&at, "h", true).is_empty(), "{:?}", one.differs(&at, "h", true));
        assert_eq!(one.differs(&at, "other", false).len(), 1, "it is of another half");
        let two = want(vec![kernel("2", "b"), one.kernels[0].clone()]);
        assert_eq!(two.differs(&at, "h", false), ["the kernel 2", "the menu", "which kernel is the one of now"]);
        two.write(&at, "h", 6, false).unwrap();
        assert!(two.differs(&at, "h", true).is_empty());
        assert_eq!(Wanted::pointer(&at).unwrap().life, 6);
        // What a drive changed by itself is only seen by reading it all, and then it is written again.
        let hurt = at.join("oxhive/k").join(&two.kernels[0].id).join("initrd");
        std::fs::write(&hurt, "initrd x").unwrap();
        assert!(two.differs(&at, "h", false).is_empty());
        assert_eq!(two.differs(&at, "h", true), ["the kernel 2"]);
        two.write(&at, "h", 7, true).unwrap();
        assert!(two.differs(&at, "h", true).is_empty());
        // The one before goes away with its folder and its menu.
        let last = want(vec![two.kernels[0].clone()]);
        last.write(&at, "h", 8, false).unwrap();
        assert_eq!(std::fs::read_dir(at.join("oxhive/k")).unwrap().count(), 1);
        assert_eq!(std::fs::read_dir(at.join("oxhive")).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("menu-")).count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
