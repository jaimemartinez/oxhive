//! Where the service may write once it starts again.
//!
//! systemd gives it a view of the files where everything is only to read, except the folders that its unit names. A drive that
//! is mounted while the service runs comes into that view with permission to write, so a location there works until the
//! next restart, and then its machines do not start. The unit as systemd has it now says it before.

use std::path::{Path, PathBuf};
use std::time::Duration;

/// What it may write in, or nothing if nobody limits it or it cannot be known.
pub async fn given() -> Option<Vec<PathBuf>> {
    let unit = unit_of(&std::fs::read_to_string("/proc/self/cgroup").ok()?)?;
    let ask = tokio::process::Command::new("systemctl").args(["show", "-p", "ProtectSystem,ReadWritePaths,StateDirectory", "--", &unit]).kill_on_drop(true).output();
    let out = tokio::time::timeout(Duration::from_secs(5), ask).await.ok()?.ok()?;
    understood(&String::from_utf8_lossy(&out.stdout))
}

/// The folder is not one of them. The drives may be slow to answer about a link.
pub fn is_left_out(given: &[PathBuf], path: &Path) -> bool {
    let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.into());
    !given.iter().any(|g| path.starts_with(g)) && !{
        let path = real(path);
        given.iter().any(|g| path.starts_with(real(g)))
    }
}

/// What is missing in the unit, for a person.
pub fn cure(path: &Path) -> String {
    let path = path.display().to_string().replace('%', "%%");
    let line = format!("-{path}");
    let line = if path.contains([' ', '"', '\'', '\\']) { format!("\"{}\"", line.replace('\\', "\\\\").replace('"', "\\\"")) } else { line };
    format!("Run \"systemctl edit oxhive\" in a terminal of the node, as root, write these two lines, and restart Oxhive: [Service] and ReadWritePaths={line}")
}

fn unit_of(cgroup: &str) -> Option<String> {
    let path = cgroup.lines().find_map(|l| l.strip_prefix("0::"))?;
    path.split('/').rev().find(|p| p.ends_with(".service")).map(Into::into)
}

fn understood(said: &str) -> Option<Vec<PathBuf>> {
    let of = |name: &str| said.lines().find_map(|l| l.strip_prefix(name)?.strip_prefix('='));
    if of("ProtectSystem")? != "strict" {
        return None;
    }
    let own = words(of("StateDirectory").unwrap_or_default()).into_iter().map(|w| Path::new("/var/lib").join(w.split(':').next().unwrap_or_default()));
    Some(words(of("ReadWritePaths")?).into_iter().map(|w| PathBuf::from(w.trim_start_matches(['-', '+']))).chain(own).collect())
}

/// One with spaces comes between quotes.
fn words(text: &str) -> Vec<String> {
    let (mut out, mut word, mut quote, mut any) = (vec![], String::new(), None, false);
    let mut all = text.chars();
    while let Some(c) = all.next() {
        match (c, quote) {
            ('\\', q) if q != Some('\'') => word.extend(all.next()),
            (c, Some(q)) if c == q => quote = None,
            (c, Some(_)) => word.push(c),
            ('"' | '\'', None) => (quote, any) = (Some(c), true),
            (c, None) if c.is_whitespace() => {
                if any || !word.is_empty() {
                    out.push(std::mem::take(&mut word));
                }
                any = false;
            }
            (c, None) => word.push(c),
        }
    }
    if any || !word.is_empty() {
        out.push(word);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_where_it_may_write_after_a_restart() {
        assert_eq!(unit_of("0::/system.slice/oxhive.service/manager\n").as_deref(), Some("oxhive.service"));
        assert_eq!(unit_of("0::/user.slice/user-1000.slice/session-4.scope\n"), None);
        assert_eq!(unit_of("12:cpu:/x.service\n"), None);

        let given = understood("ProtectSystem=strict\nReadWritePaths=-/var/lib/at -/sys/x \"-/mnt/my disks\" /mnt/b\\ c +/mnt/d\n").unwrap();
        assert_eq!(given, ["/var/lib/at", "/sys/x", "/mnt/my disks", "/mnt/b c", "/mnt/d"].map(PathBuf::from));
        for (path, out) in [("/mnt/d", false), ("/mnt/d/in", false), ("/mnt/my disks/a", false), ("/mnt/dd", true), ("/mnt", true), ("/srv", true)] {
            assert_eq!(is_left_out(&given, Path::new(path)), out, "{path}");
        }
        assert_eq!(understood("ReadWritePaths=\nProtectSystem=strict\n"), Some(vec![]));
        assert_eq!(understood("ReadWritePaths=\nProtectSystem=strict\nStateDirectory=oxhive\n"), Some(vec!["/var/lib/oxhive".into()]));
        assert_eq!(understood("ProtectSystem=no\nReadWritePaths=\n"), None);
        assert_eq!(understood(""), None);
    }

    #[test]
    fn says_the_line_that_is_missing() {
        assert!(cure(Path::new("/mnt/nas")).ends_with("ReadWritePaths=-/mnt/nas"));
        assert!(cure(Path::new("/mnt/my 5%")).ends_with("ReadWritePaths=\"-/mnt/my 5%%\""));
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_a_folder_that_is_given_is_given_too() {
        let dir = std::fs::canonicalize(std::env::temp_dir()).unwrap().join(format!("oxhive-confined-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("real/in")).unwrap();
        std::os::unix::fs::symlink(dir.join("real"), dir.join("link")).unwrap();
        assert!(!is_left_out(&[dir.join("real")], &dir.join("link/in")) && !is_left_out(&[dir.join("link")], &dir.join("real/in")));
        assert!(is_left_out(&[dir.join("other")], &dir.join("link/in")));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
