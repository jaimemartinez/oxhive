//! The packages: what dpkg says of them, and those that are kept in a folder of root.

use crate::proto::Release;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const NAME: &str = "oxhive";
/// The field of the package with the format of its data.
const DATA: &str = "Oxhive-Data";
/// The one with what it understands in the configuration of a machine. Older ones do not have it.
const MACHINES: &str = "Oxhive-Machines";
/// The one with the newest format of the replicated disks that it reads.
const STORE: &str = "Oxhive-Store-Data";
/// Whoever changes that format writes the new one here before changing anything. Without it, it is 1.
const STORED: &str = "/var/lib/oxhive/store/data-format";

/// What it wrote, or its last words if it failed. Nothing of our environment, and never a shell.
pub fn tool(name: &str, args: &[&str]) -> Result<String, String> {
    tool_with(name, args, &[])
}

pub fn tool_with(name: &str, args: &[&str], env: &[(&str, &str)]) -> Result<String, String> {
    let mut child = Command::new(name).args(args).env_clear()
        .envs([("PATH", "/usr/sbin:/usr/bin:/sbin:/bin"), ("LC_ALL", "C"), ("DEBIAN_FRONTEND", "noninteractive")]).envs(env.iter().copied())
        .current_dir("/").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().map_err(|e| format!("could not run {name}: {e}"))?;
    let mut err = child.stderr.take().expect("asked for");
    let said = std::thread::spawn(move || {
        let mut b = vec![];
        let _ = err.read_to_end(&mut b);
        b
    });
    let mut out = vec![];
    let read = child.stdout.take().expect("asked for").read_to_end(&mut out);
    let ended = child.wait().map_err(|e| format!("lost track of {name}: {e}"))?;
    let said = said.join().unwrap_or_default();
    read.map_err(|e| e.to_string())?;
    if ended.success() {
        return Ok(String::from_utf8_lossy(&out).into_owned());
    }
    let said = String::from_utf8_lossy(&said);
    let last: Vec<&str> = said.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    Err(format!("{name}: {}", last[last.len().saturating_sub(4)..].join("; ")))
}

fn release(version: &str, data: &str, machines: &str, store: &str) -> Option<Release> {
    Some(Release { version: version.trim().to_string(), data: data.trim().parse().ok()?, machines: machines.split_whitespace().map(String::from).collect(), store: store.trim().parse().unwrap_or(0) })
}

/// Whether the data are in their place, without which nobody can tell how they are written.
pub fn data_are_there() -> Result<(), String> {
    let read = |p| std::fs::read_to_string(p).unwrap_or_default();
    if is_away(&read("/etc/fstab"), &read("/proc/self/mountinfo")) {
        return Err("the volume of /var/lib/oxhive is not mounted, so it is not known how its data are written. Mount it first".into());
    }
    Ok(())
}

/// Whether that version reads the replicated disks as they are now on this node. It is asked just before
/// installing it: they can change at any time.
pub fn reads_store(r: &Release) -> Result<(), String> {
    data_are_there()?;
    reads(r, Path::new(STORED))
}

/// Whether the data have a volume of their own that is not there: what is below is empty, and looks like a new node.
fn is_away(fstab: &str, mounted: &str) -> bool {
    const AT: &str = "/var/lib/oxhive";
    let has = |text: &str, n: usize| text.lines().filter(|l| !l.trim_start().starts_with('#')).any(|l| l.split_whitespace().nth(n) == Some(AT));
    has(fstab, 1) && !has(mounted, 4)
}

fn reads(r: &Release, file: &Path) -> Result<(), String> {
    use std::os::unix::fs::OpenOptionsExt;
    // That folder is of a user without privileges: neither a link nor something that never answers.
    let flags = rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK;
    let mut text = String::new();
    let read = File::options().read(true).custom_flags(flags.bits() as i32).open(file).and_then(|f| f.take(20).read_to_string(&mut text));
    let format = match read {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => Err(e.to_string()),
        Ok(_) => text.trim().parse::<u32>().map_err(|_| "it is damaged".to_string()),
    };
    match format {
        Ok(n) if n <= r.store.max(1) => Ok(()),
        Ok(n) => Err(format!("the replicated disks of this node have format {n}, and version {} only reads up to {}", r.version, r.store.max(1))),
        Err(e) => Err(format!("it is not known whether version {} reads the replicated disks of this node ({}: {e})", r.version, file.display())),
    }
}

/// Of a file: that it is ours, for this computer, and which one.
pub fn read(file: &Path) -> Result<Release, String> {
    let file = file.to_str().ok_or("a strange name")?;
    let field = |f: &str| tool("dpkg-deb", &["--field", file, f]).map(|v| v.trim().to_string());
    if field("Package")? != NAME {
        return Err("it is a package of another program".into());
    }
    let (arch, ours) = (field("Architecture")?, tool("dpkg", &["--print-architecture"])?.trim().to_string());
    if arch != ours {
        return Err(format!("it is for {arch} computers, and this one is {ours}"));
    }
    release(&field("Version")?, &field(DATA)?, &field(MACHINES)?, &field(STORE)?).ok_or_else(|| "it does not say which format its data have, so it cannot be known whether it reads yours".into())
}

pub fn installed() -> Option<Release> {
    let out = tool("dpkg-query", &["-W", "-f", &format!("${{db:Status-Status}}\n${{Version}}\n${{{DATA}}}\n${{{MACHINES}}}\n${{{STORE}}}"), NAME]).ok()?;
    let mut l = out.lines();
    // Halfway it is not installed, but there is something to go back from.
    (l.next()? != "not-installed").then(|| release(l.next()?, l.next()?, l.next().unwrap_or_default(), l.next().unwrap_or_default())).flatten()
}

pub fn is_newer(a: &str, b: &str) -> bool {
    tool("dpkg", &["--compare-versions", a, "gt", b]).is_ok()
}

/// Where the ones that are kept are.
pub struct Kept(pub PathBuf);

impl Kept {
    pub fn open(dir: PathBuf) -> std::io::Result<Self> {
        use std::os::unix::fs::PermissionsExt;
        fs::create_dir_all(&dir)?;
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
        Ok(Self(dir))
    }

    /// The version goes through dpkg first, but it ends up in a name.
    pub fn file(&self, version: &str) -> PathBuf {
        let name: String = version.chars().map(|c| if c.is_ascii_alphanumeric() || ".+~-".contains(c) { c } else { '_' }).collect();
        self.0.join(format!("oxhive_{name}.deb"))
    }

    pub fn get(&self, r: &Release) -> Option<PathBuf> {
        Some(self.file(&r.version)).filter(|f| read(f).as_ref() == Ok(r))
    }

    /// Under its own name once it is whole and on the disk.
    pub fn keep(&self, part: &Path, r: &Release) -> std::io::Result<()> {
        File::open(part)?.sync_all()?;
        fs::rename(part, self.file(&r.version))?;
        File::open(&self.0)?.sync_all()
    }

    pub fn only(&self, versions: &[&Release]) {
        let names: Vec<PathBuf> = versions.iter().map(|r| self.file(&r.version)).collect();
        for f in fs::read_dir(&self.0).into_iter().flatten().flatten().map(|e| e.path()) {
            if f.extension().is_some_and(|e| e == "deb" || e == "part") && !names.contains(&f) {
                let _ = fs::remove_file(f);
            }
        }
    }

    /// The installed one made into a package again, if it did not come through here. What the administrator
    /// changed in /etc goes in as it is.
    pub fn keep_installed(&self, r: &Release) -> Result<(), String> {
        if self.get(r).is_some() {
            return Ok(());
        }
        let work = self.0.join("repack");
        let _ = fs::remove_dir_all(&work);
        let io = |e: std::io::Error| format!("could not keep the installed version: {e}");
        let control = work.join("DEBIAN");
        fs::create_dir_all(&control).map_err(io)?;
        let status = tool("dpkg-query", &["-s", NAME])?;
        let mut text = String::new();
        let mut skip = false;
        for l in status.lines() {
            // The lines of a field that takes several begin with a space.
            if !l.starts_with(' ') { skip = ["Status:", "Conffiles:", "Config-Version:"].iter().any(|f| l.starts_with(f)) }
            if !skip && !l.is_empty() { text += l; text.push('\n') }
        }
        fs::write(control.join("control"), text).map_err(io)?;
        for part in ["preinst", "postinst", "prerm", "postrm", "md5sums"] {
            let from = PathBuf::from(format!("/var/lib/dpkg/info/{NAME}.{part}"));
            if from.exists() { fs::copy(from, control.join(part)).map_err(io)?; }
        }
        let conffiles = fs::read_to_string(format!("/var/lib/dpkg/info/{NAME}.conffiles")).unwrap_or_default();
        let there: String = conffiles.lines().filter(|f| Path::new(f).exists()).map(|f| format!("{f}\n")).collect();
        fs::write(control.join("conffiles"), there).map_err(io)?;
        for path in tool("dpkg-query", &["-L", NAME])?.lines().filter(|l| l.starts_with('/') && *l != "/.") {
            let to = work.join(&path[1..]);
            match fs::symlink_metadata(path) {
                Ok(m) if m.is_dir() => fs::create_dir_all(&to).map_err(io)?,
                Ok(_) => {
                    if let Some(d) = to.parent() { fs::create_dir_all(d).map_err(io)? }
                    tool("cp", &["-a", "--", path, to.to_str().ok_or("a strange name")?])?;
                }
                Err(_) if conffiles.lines().any(|c| c == path) => {}
                Err(e) => return Err(format!("the installed version is not whole ({path}: {e}), so it could not be returned to")),
            }
        }
        let part = self.0.join("repack.part");
        // Whoever asked for the update waits for this, and it never leaves the node: fast is better than small.
        tool("dpkg-deb", &["-Zgzip", "-z1", "--root-owner-group", "--build", work.to_str().ok_or("a strange name")?, part.to_str().ok_or("a strange name")?])?;
        let _ = fs::remove_dir_all(&work);
        if read(&part)? != *r {
            return Err("the installed version could not be kept: what came out is not it".into());
        }
        self.keep(&part, r).map_err(io)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_volume_that_is_not_mounted_is_not_a_node_without_data() {
        let fstab = "# UUID=1 /var/lib/oxhive ext4\nUUID=2 / ext4 errors=remount-ro 0 1\n";
        let apart = format!("{fstab}UUID=3 /var/lib/oxhive ext4 defaults,nofail 0 2\n");
        let root = "28 1 253:0 / / rw,relatime shared:1 - ext4 /dev/mapper/a rw\n";
        let both = format!("{root}40 28 253:1 / /var/lib/oxhive rw,relatime shared:9 - ext4 /dev/mapper/b rw\n");
        assert!(!is_away(fstab, root), "without a volume apart nothing changes");
        assert!(is_away(&apart, root) && !is_away(&apart, &both));
    }

    #[test]
    fn a_version_that_does_not_read_the_replicated_disks_is_not_installed() {
        let dir = std::env::temp_dir().join(format!("oxhive-format-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let (file, of) = (dir.join("data-format"), |store| Release { version: "1.0.0".into(), data: 1, store, ..Default::default() });
        assert!(reads(&of(0), &file).is_ok(), "a node without replicated disks");
        for (text, store, good) in [("1", 0, true), ("2\n", 0, false), ("2", 1, false), ("2", 2, true), ("2", 3, true), ("", 3, false), ("x", 3, false), ("99999999999999999999999", 3, false)] {
            fs::write(&file, text).unwrap();
            assert_eq!(reads(&of(store), &file).is_ok(), good, "{text:?} with {store}");
        }
        fs::remove_file(&file).unwrap();
        std::os::unix::fs::symlink("/etc/hostname", &file).unwrap();
        assert!(reads(&of(3), &file).unwrap_err().starts_with("it is not known"));
        fs::remove_file(&file).unwrap();
        tool("mkfifo", &[file.to_str().unwrap()]).unwrap();
        assert!(reads(&of(3), &file).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }
}
