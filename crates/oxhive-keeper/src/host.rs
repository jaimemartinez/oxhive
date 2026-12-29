//! The files, tools and services of the node.

use crate::proto::On;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const PLACES: [&str; 4] = ["/usr/sbin", "/sbin", "/usr/bin", "/bin"];
const LIMIT: Duration = Duration::from_secs(30);
const MOST: u64 = 1 << 20;

pub struct Host {
    /// `/`, but in the tests.
    pub root: PathBuf,
    pub tools: Option<PathBuf>,
}

impl Default for Host {
    fn default() -> Self {
        Self { root: "/".into(), tools: None }
    }
}

pub struct Out {
    pub ok: bool,
    pub text: String,
    /// The first line that it wrote of what went wrong.
    pub error: String,
}

/// A service, as systemd has it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Unit {
    pub on: On,
    /// It can be made to start with the node, or not to.
    pub settable: bool,
}

pub fn first_line(text: &str) -> String {
    text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default().chars().take(300).collect()
}

impl Host {
    pub fn at(&self, path: &str) -> PathBuf {
        self.root.join(path.trim_start_matches('/'))
    }

    pub fn exists(&self, path: &str) -> bool {
        self.at(path).exists()
    }

    /// None if there is no such file. What cannot be read is an error, which is not the same.
    pub fn read(&self, path: &str) -> Result<Option<String>, String> {
        let bad = |e: std::io::Error| format!("{path} cannot be read: {e}");
        let f = match std::fs::File::open(self.at(path)) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(bad(e)),
        };
        let mut out = vec![];
        f.take(MOST).read_to_end(&mut out).map_err(bad)?;
        if out.len() as u64 == MOST {
            return Err(format!("{path} is too long"));
        }
        String::from_utf8(out).map(Some).map_err(|_| format!("{path} is not text"))
    }

    /// For what is only looked at.
    pub fn text(&self, path: &str) -> String {
        self.read(path).ok().flatten().unwrap_or_default()
    }

    /// The files of a folder with that ending, in the order in which programs read them.
    pub fn list(&self, folder: &str, ends: &[&str]) -> Vec<String> {
        let mut out: Vec<String> = std::fs::read_dir(self.at(folder)).into_iter().flatten().flatten().filter_map(|e| e.file_name().into_string().ok()).filter(|n| ends.iter().any(|x| n.ends_with(x))).map(|n| format!("{folder}/{n}")).collect();
        out.sort();
        out
    }

    /// When a file was put where it is, in seconds since 1970. Its own date is the one of whoever made it.
    pub fn placed(&self, path: &str) -> Option<i64> {
        std::fs::metadata(self.at(path)).ok().map(|m| std::os::unix::fs::MetadataExt::ctime(&m))
    }

    /// Whole or not at all, also after a power cut. Null deletes it.
    pub fn write(&self, path: &str, text: Option<&str>) -> Result<(), String> {
        let bad = |e: std::io::Error| format!("{path} cannot be written: {e}");
        let at = self.at(path);
        // Through a link it would be another file.
        if at.symlink_metadata().is_ok_and(|m| !m.is_file()) {
            return Err(format!("{path} is not a plain file"));
        }
        let Some(text) = text else {
            return match std::fs::remove_file(&at) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(bad(e)),
                Err(_) => Ok(()),
                Ok(()) => sync_folder(&at).map_err(bad),
            };
        };
        let write = || {
            use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
            std::fs::DirBuilder::new().recursive(true).mode(0o755).create(at.parent().unwrap_or(&self.root))?;
            // The programs that read those folders pass over a name that begins with a dot.
            let part = at.with_file_name(format!(".{}.part", at.file_name().unwrap_or_default().to_string_lossy()));
            let _ = std::fs::remove_file(&part);
            let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o644).open(&part)?;
            f.write_all(text.as_bytes())?;
            // Whatever the umask was: they are read by programs without privileges too.
            std::fs::set_permissions(&part, std::os::unix::fs::PermissionsExt::from_mode(0o644))?;
            f.sync_all()?;
            std::fs::rename(&part, &at)?;
            sync_folder(&at)
        };
        write().map_err(bad)
    }

    /// Whether it is on something that this process may only read. That is not the same as having no permission.
    pub fn closed(&self, path: &str) -> bool {
        let at = self.at(path);
        at.ancestors().find(|p| p.exists()).is_some_and(|p| rustix::fs::access(p, rustix::fs::Access::WRITE_OK) == Err(rustix::io::Errno::ROFS))
    }

    /// A value of the kernel is written in its place.
    pub fn set(&self, path: &str, value: &str) -> Result<(), String> {
        std::fs::OpenOptions::new().write(true).truncate(true).open(self.at(path)).and_then(|mut f| f.write_all(value.as_bytes())).map_err(|e| format!("{path} cannot be changed: {e}"))
    }

    pub fn find(&self, tool: &str) -> Option<PathBuf> {
        let at = |d: &Path| Some(d.join(tool)).filter(|p| p.is_file());
        match &self.tools {
            Some(d) => at(d),
            None => PLACES.iter().find_map(|d| at(Path::new(d))),
        }
    }

    /// Never through a shell, with nothing of our environment, and with limits of time and output.
    pub fn run(&self, tool: &str, args: &[&str]) -> Result<Out, String> {
        self.run_for(tool, args, LIMIT)
    }

    pub fn run_for(&self, tool: &str, args: &[&str], limit: Duration) -> Result<Out, String> {
        let path = self.find(tool).ok_or_else(|| format!("{tool} is not installed"))?;
        let mut child = Command::new(path)
            .args(args)
            .env_clear()
            .envs([("PATH", "/usr/sbin:/usr/bin:/sbin:/bin"), ("LC_ALL", "C"), ("SYSTEMD_PAGER", ""), ("SYSTEMD_COLORS", "0")])
            .current_dir("/")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("could not run {tool}: {e}"))?;
        // Each in a thread of its own, so that a full pipe holds nobody up.
        let reader = |mut from: Box<dyn Read + Send>| std::thread::spawn(move || {
            let mut out = vec![];
            let whole = from.by_ref().take(MOST).read_to_end(&mut out).is_ok() && (out.len() as u64) < MOST;
            let _ = std::io::copy(&mut from, &mut std::io::sink());
            whole.then(|| String::from_utf8_lossy(&out).into_owned())
        });
        let out = reader(Box::new(child.stdout.take().expect("asked for")));
        let err = reader(Box::new(child.stderr.take().expect("asked for")));
        let since = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(s)) => break s,
                Ok(None) if since.elapsed() > limit => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("{tool} did not end in {} seconds", limit.as_secs()));
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(5)),
                Err(e) => return Err(format!("lost track of {tool}: {e}")),
            }
        };
        let text = out.join().ok().flatten().ok_or_else(|| format!("{tool} wrote too much"))?;
        Ok(Out { ok: status.success(), text, error: first_line(&err.join().ok().flatten().unwrap_or_default()) })
    }

    /// What it wrote, if it went well.
    pub fn ask(&self, tool: &str, args: &[&str]) -> Result<String, String> {
        let o = self.run(tool, args)?;
        if o.ok { Ok(o.text) } else { Err(format!("{tool} failed: {}", if o.error.is_empty() { "it does not say why" } else { &o.error })) }
    }

    /// None if there is no such service.
    pub fn unit(&self, name: &str) -> Result<Option<Unit>, String> {
        let text = self.ask("systemctl", &["show", "-p", "LoadState,ActiveState,UnitFileState", "--", name])?;
        let get = |k: &str| value(&text, k).unwrap_or_default();
        Ok(match get("LoadState") {
            "loaded" => Some(Unit { on: On { enabled: get("UnitFileState") == "enabled", active: matches!(get("ActiveState"), "active" | "activating" | "reloading") }, settable: matches!(get("UnitFileState"), "enabled" | "disabled") }),
            // It can neither start nor be started.
            "masked" => Some(Unit { on: On { enabled: false, active: false }, settable: false }),
            "not-found" => None,
            other => return Err(format!("the state of {name} is not understood: {other:?}")),
        })
    }

    pub fn runs(&self, name: &str) -> bool {
        matches!(self.unit(name), Ok(Some(u)) if u.on.active)
    }

    pub fn turn(&self, name: &str, to: On) -> Result<(), String> {
        self.ask("systemctl", &[if to.enabled { "enable" } else { "disable" }, "--quiet", "--", name])?;
        self.ask("systemctl", &[if to.active { "start" } else { "stop" }, "--", name]).map(drop)
    }
}

/// `Key=value`, as systemd writes it.
pub fn value<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
}

pub fn sync_folder(file: &Path) -> std::io::Result<()> {
    std::fs::File::open(file.parent().unwrap_or(Path::new("/")))?.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_whole_or_it_is_not_there() {
        let root = std::env::temp_dir().join(format!("oxhive-keeper-host-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("etc")).unwrap();
        let h = Host { root: root.clone(), tools: None };
        assert_eq!(h.read("/etc/a/b"), Ok(None));
        h.write("/etc/a/b", Some("one\n")).unwrap();
        h.write("/etc/a/b", Some("two\n")).unwrap();
        assert_eq!((h.read("/etc/a/b"), h.list("/etc/a", &["b", "part"])), (Ok(Some("two\n".into())), vec!["/etc/a/b".to_string()]));
        h.write("/etc/a/b", None).unwrap();
        h.write("/etc/a/b", None).unwrap();
        assert!(!h.exists("/etc/a/b"));
        // Never through a link, which would lead to a file of somebody else.
        std::fs::write(root.join("theirs"), "x").unwrap();
        std::os::unix::fs::symlink(root.join("theirs"), root.join("etc/a/b")).unwrap();
        assert!(h.write("/etc/a/b", Some("y")).is_err() && h.write("/etc/a/b", None).is_err());
        assert_eq!(std::fs::read_to_string(root.join("theirs")).unwrap(), "x");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_tool_gets_no_shell_and_says_what_went_wrong() {
        let h = Host::default();
        assert_eq!(h.ask("echo", &["$(id); b"]).unwrap(), "$(id); b\n");
        assert!(h.ask("ls", &["/oxhive-none"]).unwrap_err().contains("oxhive-none"));
        assert!(h.run("oxhive-none", &[]).is_err_and(|e| e.contains("not installed")));
    }
}
