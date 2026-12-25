//! What the administrator of the node allows. Nothing else can be reached through here.

use crate::proto::{Folder, is_name};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

/// Of the system or of Oxhive: neither these, nor what is in them, nor what has them inside.
const NEVER: [&str; 18] = ["/bin", "/boot", "/dev", "/etc", "/lib", "/lib64", "/proc", "/root", "/run", "/sbin", "/sys", "/usr", "/var/lib/oxhive", "/var/lib/oxhive-box", "/var/lib/oxhive-net", "/var/lib/oxhive-shares", "/var/lib/oxhive-update", "/var/log"];

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    /// The only user that is served.
    user: String,
    /// The one whose permissions count inside the folders.
    #[serde(rename = "as", default = "own")]
    own: String,
    #[serde(default)]
    folders: Vec<Entry>,
}

fn own() -> String {
    "oxhive-folders".into()
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    name: String,
    path: PathBuf,
    #[serde(default)]
    write: bool,
}

#[derive(Clone, Debug)]
pub struct User {
    pub name: String,
    pub uid: u32,
    pub gid: u32,
}

#[derive(Debug)]
pub struct Config {
    pub uid: u32,
    pub own: User,
    pub folders: Vec<Folder>,
}

/// Those who can write here decide what root does.
fn check_owner(path: &Path) -> Result<()> {
    let me = rustix::process::geteuid().as_raw();
    for p in [path, path.parent().unwrap_or(Path::new("/"))] {
        let m = std::fs::metadata(p).with_context(|| format!("cannot open {}", p.display()))?;
        ensure!([0, me].contains(&m.uid()) && m.mode() & 0o022 == 0, "{} must belong to root, and nobody else may write to it", p.display());
    }
    Ok(())
}

pub fn load(path: &Path) -> Result<Config> {
    check_owner(path)?;
    let users = std::fs::read_to_string("/etc/passwd")?;
    parse(&std::fs::read_to_string(path)?, &users).with_context(|| format!("in {}", path.display()))
}

fn user(name: &str, users: &str) -> Result<User> {
    let found = users.lines().map(|l| l.split(':').collect::<Vec<_>>()).find(|f| f[0] == name);
    let ids = found.and_then(|f| Some((f.get(2)?.parse().ok()?, f.get(3)?.parse().ok()?)));
    let (uid, gid) = ids.with_context(|| format!("there is no user {name:?} in /etc/passwd"))?;
    ensure!(uid != 0 && gid != 0, "the user {name} cannot be root");
    Ok(User { name: name.into(), uid, gid })
}

fn parse(text: &str, users: &str) -> Result<Config> {
    let file: File = toml::from_str(text)?;
    let (served, own) = (user(&file.user, users)?, user(&file.own, users)?);
    ensure!(served.uid != own.uid, "`user` and `as` must be different: the first one owns the disks of every machine");
    let mut folders: Vec<Folder> = vec![];
    for Entry { name, path, write } in file.folders {
        ensure!(is_name(&name), "invalid name {name:?}: up to 32 lower case letters, digits or hyphens");
        ensure!(folders.iter().all(|f| f.name != name), "folder {name} is repeated");
        let mut parts = path.components();
        let plain = parts.next() == Some(Component::RootDir) && parts.all(|p| matches!(p, Component::Normal(_)));
        ensure!(plain && path.to_str().is_some(), "the path of folder {name} must be complete, without `..`");
        // Written in one way only, so that it can be compared.
        let path: PathBuf = path.components().collect();
        let near = NEVER.iter().map(Path::new).find(|n| path.starts_with(n) || n.starts_with(&path));
        if let Some(n) = near {
            anyhow::bail!("folder {name} cannot be {}: {} is of the system or of Oxhive", path.display(), n.display());
        }
        folders.push(Folder { name, path, write });
    }
    Ok(Config { uid: served.uid, own, folders })
}

#[cfg(test)]
mod tests {
    use super::*;

    const USERS: &str = "root:x:0:0::/root:/bin/sh\noxhive:x:997:997::/var/lib/oxhive:/usr/sbin/nologin\noxhive-folders:x:996:996::/:/usr/sbin/nologin\nodd:x:995:0::/:/bin/sh\n";

    #[test]
    fn reads_what_is_allowed() {
        let c = parse("user = \"oxhive\"\n[[folders]]\nname = \"media\"\npath = \"/srv/media/\"\n[[folders]]\nname = \"in\"\npath = \"/srv/in\"\nwrite = true", USERS).unwrap();
        assert_eq!((c.uid, c.own.uid, c.own.gid), (997, 996, 996));
        assert_eq!(c.folders, [Folder { name: "media".into(), path: "/srv/media".into(), write: false }, Folder { name: "in".into(), path: "/srv/in".into(), write: true }]);
        assert!(parse("user = \"oxhive\"", USERS).unwrap().folders.is_empty(), "nothing is allowed by default");
    }

    #[test]
    fn refuses_what_is_not_clear() {
        let one = |name: &str, path: &str| format!("user = \"oxhive\"\n[[folders]]\nname = {name:?}\npath = {path:?}");
        for bad in ["/", "srv", "/srv/../etc", "/etc", "/etc/ssl", "/var", "/var/lib", "/var/lib/oxhive", "/var/lib/oxhive/vms", "/var/lib/oxhive-shares/private", "/var/lib/oxhive-update", "/usr/share", "/proc/1/root", "/run/x", "/root", ""] {
            assert!(parse(&one("a", bad), USERS).is_err(), "{bad}");
        }
        for bad in ["", "A", "a b", "-a", "a/b", "../a", "a,b", &"x".repeat(33)] {
            assert!(parse(&one(bad, "/srv/a"), USERS).is_err(), "{bad}");
        }
        for bad in ["user = \"root\"", "user = \"nobody\"", "user = \"oxhive\"\nas = \"oxhive\"", "user = \"oxhive\"\nas = \"root\"", "user = \"oxhive\"\nas = \"odd\"", "user = \"oxhive\"\nforce = true"] {
            assert!(parse(bad, USERS).is_err(), "{bad}");
        }
        assert!(parse(&format!("{}\n[[folders]]\nname = \"a\"\npath = \"/srv/b\"", one("a", "/srv/a")), USERS).is_err());
        assert!(parse(&one("a", "/srv/oxhive"), USERS).is_ok() && parse(&one("a", "/var/lib/oxhive-shared"), USERS).is_ok(), "only whole names count");
    }
}
