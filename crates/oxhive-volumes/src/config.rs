//! What the administrator allows. Nothing else in the node can be touched through here.

use crate::proto::{Kind, Pool, is_pool_name};
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    /// The only user that is served, who also gets the devices.
    user: String,
    #[serde(default)]
    pools: Vec<Entry>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    name: String,
    /// `group/thin-pool`
    lvm: Option<String>,
    /// `pool/dataset`
    zfs: Option<String>,
}

#[derive(Debug)]
pub struct Config {
    pub uid: u32,
    pub pools: Vec<Pool>,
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

fn parse(text: &str, users: &str) -> Result<Config> {
    let file: File = toml::from_str(text)?;
    let uid: u32 = users.lines().map(|l| l.split(':').collect::<Vec<_>>()).find(|f| f[0] == file.user).and_then(|f| f.get(2)?.parse().ok())
        .with_context(|| format!("there is no user {:?} in /etc/passwd", file.user))?;
    ensure!(uid != 0, "the user cannot be root");
    let mut pools: Vec<Pool> = vec![];
    for e in file.pools {
        ensure!(is_pool_name(&e.name), "invalid name {:?}: up to 32 lower case letters, digits or hyphens", e.name);
        let (kind, of) = match (e.lvm, e.zfs) {
            (Some(of), None) => (Kind::Lvm, of),
            (None, Some(of)) => (Kind::Zfs, of),
            _ => bail!("pool {} needs either `lvm` or `zfs`", e.name),
        };
        let part = |p: &str| !p.is_empty() && p.len() <= 100 && !p.starts_with(['-', '.']) && p.bytes().all(|b| b.is_ascii_alphanumeric() || b"+_.-:".contains(&b));
        let parts = of.split('/').count();
        ensure!(of.split('/').all(part) && of.len() <= 180 && if kind == Kind::Lvm { parts == 2 } else { parts >= 2 }, "invalid {of:?} in pool {}: write `group/thin-pool` or `pool/dataset`", e.name);
        ensure!(pools.iter().all(|p| p.name != e.name && (p.kind, &p.of) != (kind, &of)), "pool {} is repeated", e.name);
        pools.push(Pool { name: e.name, kind, of });
    }
    Ok(Config { uid, pools })
}

#[cfg(test)]
mod tests {
    use super::*;

    const USERS: &str = "root:x:0:0::/root:/bin/sh\noxhive:x:997:997::/var/lib/oxhive:/usr/sbin/nologin\n";

    #[test]
    fn reads_what_is_allowed() {
        let c = parse("user = \"oxhive\"\n[[pools]]\nname = \"fast\"\nlvm = \"vg0/thin\"\n[[pools]]\nname = \"tank\"\nzfs = \"tank/vm/oxhive\"", USERS).unwrap();
        assert_eq!((c.uid, c.pools.len(), c.pools[1].of.as_str(), c.pools[1].kind), (997, 2, "tank/vm/oxhive", Kind::Zfs));
        assert!(parse("user = \"oxhive\"", USERS).unwrap().pools.is_empty(), "nothing is allowed by default");
    }

    #[test]
    fn refuses_what_is_not_clear() {
        let pool = |t: &str| format!("user = \"oxhive\"\n[[pools]]\n{t}");
        for bad in ["".into(), "user = \"root\"".into(), "user = \"nobody\"".into(), pool("name = \"a\""), pool("name = \"a\"\nlvm = \"v/t\"\nzfs = \"p/d\""), pool("name = \"A b\"\nlvm = \"v/t\""),
            pool("name = \"a\"\nlvm = \"v\""), pool("name = \"a\"\nlvm = \"v/t/x\""), pool("name = \"a\"\nlvm = \"-v/t\""), pool("name = \"a\"\nlvm = \"v/t --yes\""), pool("name = \"a\"\nzfs = \"tank\""),
            pool("name = \"a\"\nzfs = \"tank/../x\""), pool("name = \"a\"\nzfs = \"tank/x@y\""), pool("name = \"a\"\nlvm = \"v/t\"\nforce = true"),
            pool("name = \"a\"\nlvm = \"v/t\"\n[[pools]]\nname = \"a\"\nlvm = \"v/u\""), pool("name = \"a\"\nlvm = \"v/t\"\n[[pools]]\nname = \"b\"\nlvm = \"v/t\"")] {
            assert!(parse(&bad, USERS).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_file_that_others_can_change_is_not_used() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("oxhive-volumes-config-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("volumes.toml");
        std::fs::write(&file, "user = \"nobody\"").unwrap();
        let set = |p: &Path, mode| std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
        set(&dir, 0o755);
        for mode in [0o666, 0o620, 0o602] {
            set(&file, mode);
            assert!(load(&file).unwrap_err().to_string().contains("must belong to root"));
        }
        set(&file, 0o644);
        assert!(load(&file).is_ok());
        set(&dir, 0o777);
        assert!(load(&file).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
