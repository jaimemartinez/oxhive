//! The drives that the folders of the backups are on. A folder is there with its drive or
//! without it, and then it is an empty one of the drive of the system: writing in it would fill
//! that one, and look like a repository.
//!
//! All this is read from texts of the system, because looking at a folder of a drive that hangs
//! hangs too.

use super::*;
use crate::manager::storage::normal;
use std::sync::Condvar;

/// How long the page waits for a drive that is mounted when somebody looks, and a backup.
const SOON: Duration = Duration::from_secs(3);
const LONG: Duration = Duration::from_secs(120);
/// When one that did not come is looked at again.
const AGAIN: Duration = Duration::from_secs(20);

const UNITS: &str = "/etc/systemd/system";

fn plain(field: &str) -> PathBuf {
    let mut out = field.to_string();
    for (code, c) in [("\\040", " "), ("\\011", "\t"), ("\\134", "\\")] {
        out = out.replace(code, c);
    }
    normal(Path::new(&out))
}

/// Where `fstab` mounts something that is not a folder of another drive.
fn in_fstab(fstab: &str) -> Vec<PathBuf> {
    let point = |line: &str| {
        let f: Vec<&str> = line.split_whitespace().collect();
        let (from, at, kind, options) = (*f.first()?, *f.get(1)?, *f.get(2)?, f.get(3).copied().unwrap_or(""));
        let bind = options.split(',').any(|o| o == "bind" || o == "rbind");
        (!from.starts_with('#') && at.starts_with('/') && at != "/" && kind != "swap" && !bind).then(|| plain(at))
    };
    fstab.lines().filter_map(point).collect()
}

/// What is not where somebody keeps things.
const OF_THE_SYSTEM: [&str; 22] = [
    "autofs", "binfmt_misc", "bpf", "cgroup", "cgroup2", "configfs", "debugfs", "devpts", "devtmpfs", "efivarfs", "fusectl", "hugetlbfs", "mqueue", "nsfs",
    "proc", "pstore", "ramfs", "rpc_pipefs", "securityfs", "squashfs", "sysfs", "tmpfs",
];

/// Where `mountinfo` has another file system, or another part of the same one, and its kind.
///
/// The folders that systemd lets a service write in are mounts too, of the very folder that is
/// already there: those say nothing of a drive. A subvolume of btrfs that nobody mounts is not
/// here, although its files have another device number.
fn mounted(mounts: &str) -> Vec<(PathBuf, String)> {
    let line = |l: &str| {
        let (left, right) = l.split_once(" - ")?;
        let left: Vec<&str> = left.split(' ').collect();
        Some((plain(left.get(4)?), left.get(2)?.to_string(), plain(left.get(3)?), right.split(' ').next()?.to_string()))
    };
    let all: Vec<_> = mounts.lines().filter_map(line).collect();
    let is_same_folder = |at: &Path, device: &str, root: &Path| {
        // Of two on the same folder, the last one hides the other.
        let around = all.iter().filter(|(p, ..)| p != at && at.starts_with(p)).max_by_key(|(p, ..)| p.components().count());
        around.is_some_and(|(p, d, r, _)| d == device && at.strip_prefix(p).is_ok_and(|rest| r.join(rest) == root))
    };
    all.iter().filter(|(at, device, root, _)| at != Path::new("/") && !is_same_folder(at, device, root)).map(|(at, _, _, kind)| (at.clone(), kind.clone())).collect()
}

/// Those where somebody may keep backups.
fn drives(mounts: &str) -> Vec<PathBuf> {
    mounted(mounts).into_iter().filter(|(_, kind)| !OF_THE_SYSTEM.contains(&kind.as_str())).map(|(p, _)| p).collect()
}

/// The unit that mounts a folder, named as `systemd-escape --path` does.
fn unit_of(point: &Path) -> String {
    let text = point.to_string_lossy();
    let mut out = String::new();
    for (i, b) in text.trim_matches('/').bytes().enumerate() {
        match b {
            b'/' => out.push('-'),
            b'.' if i == 0 => out.push_str("\\x2e"),
            b if b.is_ascii_alphanumeric() || b":_.".contains(&b) => out.push(b as char),
            b => out.push_str(&format!("\\x{b:02x}")),
        }
    }
    format!("{out}.mount")
}

fn deepest<'a>(points: &'a [PathBuf], dir: &Path) -> Option<&'a PathBuf> {
    points.iter().filter(|p| dir.starts_with(p)).max_by_key(|p| p.components().count())
}

fn read(file: &str) -> String {
    std::fs::read_to_string(file).unwrap_or_default()
}

fn table() -> String {
    read("/proc/self/mountinfo")
}

/// Whether something is mounted in `point`. One that is mounted when somebody looks counts: the
/// system answers there, and without the drive it gives an error and has nowhere to write.
fn is_mounted(mounts: &str, point: &Path) -> bool {
    mounted(mounts).iter().any(|(p, _)| p == point)
}

/// The place of a drive that is mounted when somebody looks in `dir`, if nobody has.
fn asleep(mounts: &str, dir: &Path) -> Option<PathBuf> {
    let line = |l: &str| {
        let (left, right) = l.split_once(" - ")?;
        Some((plain(left.split(' ').nth(4)?), right.split(' ').next()? == "autofs"))
    };
    // Of two on the same folder, the last one is on top.
    let top = mounts.lines().filter_map(line).filter(|(p, _)| dir.starts_with(p)).max_by_key(|(p, _)| p.components().count())?;
    top.1.then_some(top.0)
}

#[derive(Default)]
struct Look {
    going: bool,
    failed: Option<Instant>,
}

/// Looking for such a drive takes as long as the system waits for it, by default a minute and a
/// half. So one thread looks at each folder, and once it has not come in time nobody waits for
/// it: they know at once that it is not there, and somebody goes on looking now and then.
#[derive(Default)]
struct Looks {
    all: Mutex<BTreeMap<PathBuf, Look>>,
    done: Condvar,
}

static LOOKS: Looks = Looks { all: Mutex::new(BTreeMap::new()), done: Condvar::new() };

impl Looks {
    /// Whether it came. `insist` waits also for one that others gave up waiting for.
    fn ask(&'static self, dir: &Path, insist: bool, patience: Duration, see: impl FnOnce() -> bool + Send + 'static) -> bool {
        let mut all = self.all.lock().unwrap();
        let l = all.entry(dir.to_path_buf()).or_default();
        let failed = l.failed;
        if !l.going && failed.is_none_or(|t| t.elapsed() >= AGAIN) {
            l.going = true;
            let dir = dir.to_path_buf();
            let look = move || {
                let came = see();
                self.all.lock().unwrap().insert(dir, Look { going: false, failed: (!came).then(Instant::now) });
                self.done.notify_all();
            };
            // Without a thread to give, it is tried again later like one that did not come.
            if std::thread::Builder::new().spawn(look).is_err() {
                *l = Look { going: false, failed: Some(Instant::now()) };
            }
        }
        if failed.is_some() && !(insist && l.going) {
            return false;
        }
        let (mut all, _) = self.done.wait_timeout_while(all, patience, |all| all.get(dir).is_some_and(|l| l.going)).unwrap();
        match all.get_mut(dir) {
            Some(l) if l.going => {
                l.failed = Some(Instant::now());
                false
            }
            Some(l) => l.failed.is_none(),
            None => true,
        }
    }

    fn forget(&self, dir: &Path) {
        let mut all = self.all.lock().unwrap();
        if all.get(dir).is_some_and(|l| !l.going) {
            all.remove(dir);
        }
    }
}

/// The same place, after looking there so that the system mounts it.
pub(super) fn does_not_come(dir: &Path, insist: bool) -> Option<PathBuf> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let dir = normal(dir);
    let Some(point) = asleep(&table(), &dir) else {
        LOOKS.forget(&dir);
        return None;
    };
    let at = dir.clone();
    let came = LOOKS.ask(&dir, insist, if insist { LONG } else { SOON }, move || {
        drop(std::fs::read_dir(&at));
        asleep(&table(), &at).is_none()
    });
    (!came).then_some(point)
}

/// The place of a drive that the system mounts for `dir`, if it is not mounted now.
pub(super) fn not_mounted(dir: &Path) -> Option<PathBuf> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let points = in_fstab(&read("/etc/fstab"));
    deepest(&points, &normal(dir)).filter(|p| !is_mounted(&table(), p)).cloned()
}

/// Where the drive that `dir` is on is mounted. None if it is the one of the system.
pub(super) fn drive_of(dir: &Path) -> Option<PathBuf> {
    deepest(&drives(&table()), &normal(dir)).cloned()
}

pub(super) fn is_there(point: &Path) -> bool {
    is_mounted(&table(), point)
}

fn points() -> Vec<PathBuf> {
    let mut all = in_fstab(&read("/etc/fstab"));
    all.extend(drives(&table()));
    all.sort();
    all.dedup();
    all
}

/// The service that this is part of, from its control group.
fn service(cgroup: &str) -> Option<String> {
    cgroup.lines().filter_map(|l| l.splitn(3, ':').nth(2)).find_map(|p| p.split('/').find(|s| s.ends_with(".service"))).map(Into::into)
}

/// The lines of a unit that keep it from starting without the drive of one of `dirs`, each with
/// the one to write in its place, which may be none.
fn hard_lines(unit: &str, dirs: &[PathBuf], data: &Path, points: &[PathBuf]) -> Vec<(String, String)> {
    let ours = |w: &str| {
        let p = Path::new(w);
        !data.starts_with(p) && dirs.iter().any(|d| d.starts_with(p) || p.starts_with(d))
    };
    let mut out = vec![];
    let mut section = "";
    for line in unit.lines().map(str::trim) {
        if line.starts_with('[') {
            section = line;
            continue;
        }
        let Some((key, value)) = line.split_once('=').map(|(k, v)| (k.trim(), v.trim())) else { continue };
        let words: Vec<&str> = value.split_whitespace().collect();
        let then = match (section, key) {
            ("[Unit]", "RequiresMountsFor") if words.iter().any(|w| ours(w)) => {
                let (gone, stay): (Vec<&str>, Vec<&str>) = words.into_iter().partition(|w| ours(w));
                let mut units: Vec<String> = gone.iter().filter_map(|w| deepest(points, Path::new(w))).map(|p| unit_of(p)).collect();
                units.dedup();
                let stay = (!stay.is_empty()).then(|| format!("RequiresMountsFor={}", stay.join(" ")));
                let after = (!units.is_empty()).then(|| format!("After={}", units.join(" ")));
                [stay, after].into_iter().flatten().collect::<Vec<_>>().join("\n")
            }
            ("[Service]", "ReadWritePaths") if words.iter().any(|w| ours(w)) => {
                // Where it is mounted: with a folder inside, the service goes on seeing the drive
                // that was pulled out after it is connected again.
                let place = |w: &str| deepest(points, Path::new(w)).map_or_else(|| w.to_string(), |p| p.display().to_string());
                let words: Vec<String> = words.iter().map(|w| if ours(w) { format!("-{}", place(w)) } else { w.to_string() }).collect();
                format!("ReadWritePaths={}", words.join(" "))
            }
            _ => continue,
        };
        out.push((line.to_string(), then));
    }
    out
}

/// For the page: the drives and their units, and what an earlier version told to write that keeps
/// every machine from starting when the drive of the backups is missing.
pub(super) fn for_the_page(dirs: &[PathBuf], data: &Path) -> Value {
    if !cfg!(target_os = "linux") {
        return Value::Null;
    }
    let points = points();
    let mut hard = vec![];
    if let Some(name) = service(&read("/proc/self/cgroup")) {
        let own = std::fs::read_dir(format!("{UNITS}/{name}.d")).into_iter().flatten().flatten().map(|f| f.path());
        let mut files: Vec<PathBuf> = own.filter(|f| f.extension().is_some_and(|e| e == "conf")).collect();
        files.sort();
        files.push(format!("{UNITS}/{name}").into());
        for f in files {
            let lines = hard_lines(&std::fs::read_to_string(&f).unwrap_or_default(), dirs, data, &points);
            hard.extend(lines.into_iter().map(|(now, then)| json!({ "file": f, "now": now, "then": then })));
        }
    }
    let points: Vec<Value> = points.iter().map(|p| json!({ "point": p, "unit": unit_of(p) })).collect();
    json!({ "points": points, "hard_lines": hard })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(list: &[&str]) -> Vec<PathBuf> {
        list.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn reads_which_drives_the_system_mounts() {
        let fstab = "# <file system> <mount point>\nUUID=1 / ext4 defaults 0 1\n/swap.img none swap sw 0 0\n\
            UUID=2 /mnt/backups ext4 defaults,nofail 0 2\n/srv/a /srv/b none bind 0 0\nnas:/x /mnt/two\\040words nfs4 nofail 0 0\n#UUID=3 /mnt/old ext4 defaults 0 2\n";
        assert_eq!(in_fstab(fstab), paths(&["/mnt/backups", "/mnt/two words"]));
        let info = "22 1 8:1 / / rw - ext4 /dev/sda1 rw\n\
            30 22 8:1 /mnt/backups /mnt/backups rw - ext4 /dev/sda1 rw\n\
            31 22 8:17 / /mnt/disks rw - ext4 /dev/sdb1 rw\n\
            34 31 8:17 /oxhive /mnt/disks/oxhive rw - ext4 /dev/sdb1 rw\n\
            32 22 0:5 / /proc rw - proc proc rw\n\
            33 22 0:50 /export /mnt/nas rw - nfs4 nas:/export rw\n\
            35 22 0:51 / /mnt/usb rw - autofs systemd-1 rw\n";
        assert_eq!(drives(info), paths(&["/mnt/disks", "/mnt/nas"]), "what a service may write in is no drive");
        assert!(!is_mounted(info, Path::new("/mnt/backups")));
        assert!(is_mounted(info, Path::new("/mnt/usb")), "it is mounted when somebody looks");
    }

    #[test]
    fn a_part_of_the_drive_of_the_system_is_one_only_if_it_is_mounted() {
        // The system in the subvolume @, another one mounted, and one inside @ in which the
        // service may write. This last is there with its folder, wherever it is moved to.
        let btrfs = "22 1 0:30 /@ / rw - btrfs /dev/sda2 rw\n\
            30 22 0:30 /@backups /mnt/backups rw - btrfs /dev/sda2 rw\n\
            31 22 0:30 /@/srv/inside /srv/inside rw - btrfs /dev/sda2 rw\n";
        assert_eq!(drives(btrfs), paths(&["/mnt/backups"]));
        let zfs = "22 1 0:30 / / rw - zfs rpool/root rw\n30 22 0:31 / /srv/backups rw - zfs rpool/backups rw\n";
        assert_eq!(drives(zfs), paths(&["/srv/backups"]));
    }

    #[test]
    fn knows_the_drives_that_nobody_has_looked_at() {
        let one = "22 1 8:1 / / rw - ext4 /dev/sda1 rw\n35 22 0:51 / /mnt/usb rw - autofs systemd-1 rw\n36 22 0:52 / /net rw - autofs auto.net rw\n";
        let both = format!("{one}40 35 8:17 / /mnt/usb rw - ext4 /dev/sdb1 rw\n");
        assert_eq!(asleep(one, Path::new("/mnt/usb/oxhive")).as_deref(), Some(Path::new("/mnt/usb")));
        assert_eq!(asleep(one, Path::new("/net/nas/backups")).as_deref(), Some(Path::new("/net")));
        assert_eq!(asleep(one, Path::new("/srv/backups")), None);
        assert_eq!(asleep(&both, Path::new("/mnt/usb/oxhive")), None);
    }

    #[test]
    fn nobody_waits_twice_for_a_drive_that_does_not_come() {
        let looks: &'static Looks = Box::leak(Box::default());
        let dir = Path::new("/mnt/usb");
        let (tell, told) = std::sync::mpsc::channel();
        let short = Duration::from_millis(50);
        assert!(!looks.ask(dir, false, short, move || told.recv().unwrap()), "it does not answer in time");
        let begun = Instant::now();
        assert!(!looks.ask(dir, false, LONG, || panic!("one is already looking")));
        assert!(begun.elapsed() < Duration::from_secs(10), "the next one is told at once");
        tell.send(true).unwrap();
        assert!(looks.ask(dir, true, LONG, || true), "a backup waits for the one that is looking");
        assert!(looks.ask(dir, false, LONG, || true));
        // One that fails is not looked at again at once, not even for a backup.
        assert!(!looks.ask(dir, false, LONG, || false));
        assert!(!looks.ask(dir, true, LONG, || panic!("it has just failed")));
        looks.forget(dir);
        assert!(looks.ask(dir, false, LONG, || true));
    }

    #[test]
    fn names_the_units_as_systemd() {
        for (path, unit) in [("/mnt/backups", "mnt-backups.mount"), ("/mnt/second-copy", "mnt-second\\x2dcopy.mount"), ("/srv/a b/c.d", "srv-a\\x20b-c.d.mount"), ("/.x", "\\x2ex.mount")] {
            assert_eq!(unit_of(Path::new(path)), unit);
        }
        assert_eq!(service("0::/system.slice/oxhive.service/manager\n").as_deref(), Some("oxhive.service"));
        assert_eq!(service("0::/user.slice/user-1000.slice/session-2.scope\n"), None);
    }

    #[test]
    fn finds_the_lines_that_stop_every_machine_for_a_missing_drive() {
        let data = Path::new("/var/lib/oxhive/vm");
        let points = paths(&["/mnt/backups", "/mnt/second-copy"]);
        let dirs = paths(&["/mnt/backups/oxhive", "/mnt/second-copy"]);
        let find = |text: &str| hard_lines(text, &dirs, data, &points);
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(
            find("### Editing\n[Unit]\nRequiresMountsFor=/mnt/backups/oxhive\n[Service]\nReadWritePaths=/mnt/backups/oxhive\n"),
            [pair("RequiresMountsFor=/mnt/backups/oxhive", "After=mnt-backups.mount"), pair("ReadWritePaths=/mnt/backups/oxhive", "ReadWritePaths=-/mnt/backups")]
        );
        assert_eq!(
            find("[Unit]\nRequiresMountsFor=/mnt/second-copy /srv/keys\n"),
            [pair("RequiresMountsFor=/mnt/second-copy /srv/keys", "RequiresMountsFor=/srv/keys\nAfter=mnt-second\\x2dcopy.mount")]
        );
        // Without a drive that the system knows, there is nothing to wait for.
        assert_eq!(hard_lines("[Unit]\nRequiresMountsFor=/mnt/second-copy", &dirs, data, &[]), [pair("RequiresMountsFor=/mnt/second-copy", "")]);
        assert!(find("[Unit]\nRequiresMountsFor=/var/lib/oxhive\nAfter=mnt-backups.mount\n[Service]\nReadWritePaths=-/mnt/backups/oxhive\nReadWritePaths=/srv/other\n#RequiresMountsFor=/mnt/backups\n").is_empty());
    }
}
