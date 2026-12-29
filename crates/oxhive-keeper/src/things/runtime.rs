//! The program that starts the containers. It is of the distribution, which corrects it: here only whether that has arrived.

use super::{fixed, point, told, unknown};
use crate::host::Host;
use crate::proto::Point;
use std::cmp::Ordering;
use std::io::{BufRead, BufReader};
use std::sync::Mutex;

const LISTS: &str = "/var/lib/apt/lists";

/// Nothing if there is no runc: it is only needed for containers.
pub fn look(h: &Host) -> Option<Point> {
    let program = h.find("runc")?;
    let p = point("kernel.runc", "runc, which starts the containers", "The last one that the system offers", "It prepares each container and closes it in before its programs run, so a fault of it can let one out. A container that already runs is not started again for this.");
    let owner = h.ask("dpkg-query", &["-S", &program.to_string_lossy()]).ok().and_then(|t| Some(t.lines().next()?.split_once(": ")?.0.split(&[':', ','][..]).next()?.to_string()));
    let Some(package) = owner else { return Some(unknown(p, "no package of the system brought it, so nobody says when there is a newer one: look at the page of runc yourself")) };
    let has = match h.ask("dpkg-query", &["-W", "-f=${Version}", &package]) {
        Ok(v) => v.trim().to_string(),
        Err(e) => return Some(unknown(p, e)),
    };
    let Some(offered) = offered(h, &package) else { return Some(unknown(p, format!("the system has no list of what it offers with {package} in it: sudo apt update"))) };
    if older(&has, &offered) != Ordering::Less {
        return Some(told(p, has, true));
    }
    let mut p = told(p, format!("{has}, and there is {offered}"), false);
    p.should = offered;
    Some(fixed(p, Some(format!("Oxhive does not install packages of the system by itself: sudo apt install --only-upgrade {package}. The containers that run go on"))))
}

type Files = Vec<(String, u64, Option<i64>)>;
/// What was read of the lists, and which ones they were: they are tens of MiB, and change once a day.
static READ: Mutex<Option<(String, Files, Option<String>)>> = Mutex::new(None);

/// The newest one that this system would install by itself, as of the last time that it asked for its lists.
fn offered(h: &Host, package: &str) -> Option<String> {
    let arch = match std::env::consts::ARCH { "x86_64" => "amd64", "aarch64" => "arm64", other => other };
    let end = format!("_binary-{arch}_Packages");
    let files: Files = h.list(LISTS, &[&end]).into_iter().map(|f| { let (size, at) = (std::fs::metadata(h.at(&f)).map_or(0, |m| m.len()), h.placed(&f)); (f, size, at) }).collect();
    let mut read = READ.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((p, f, v)) = &*read && p == package && *f == files {
        return v.clone();
    }
    // From those with this mark, such as the ones of backports, nothing is installed unless somebody asks for it.
    let aside: Vec<String> = h.list(LISTS, &["_InRelease", "_Release"]).into_iter().filter(|f| h.text(f).lines().any(|l| l.trim() == "NotAutomatic: yes")).filter_map(|f| Some(f.rsplit_once('_')?.0.to_string() + "_")).collect();
    let newest = files.iter().filter(|(f, ..)| !aside.iter().any(|a| f.starts_with(a))).filter_map(|(f, ..)| in_list(h, f, package)).max_by(|a, b| older(a, b));
    *read = Some((package.into(), files, newest.clone()));
    newest
}

fn in_list(h: &Host, file: &str, package: &str) -> Option<String> {
    let (mut from, mut line, mut here, mut best) = (BufReader::new(std::fs::File::open(h.at(file)).ok()?), vec![], false, None::<String>);
    loop {
        line.clear();
        if from.read_until(b'\n', &mut line).ok()? == 0 {
            return best;
        }
        if let Some(name) = line.strip_prefix(b"Package: ") {
            here = name.trim_ascii() == package.as_bytes();
        } else if let Some(v) = line.strip_prefix(b"Version: ").filter(|_| here) {
            let v = String::from_utf8_lossy(v.trim_ascii()).into_owned();
            if best.as_ref().is_none_or(|b| older(b, &v) == Ordering::Less) {
                best = Some(v);
            }
        }
    }
}

/// How Debian orders two versions: `epoch:version-revision`.
fn older(a: &str, b: &str) -> Ordering {
    let parts = |v: &str| {
        let (epoch, rest) = v.split_once(':').unwrap_or(("0", v));
        let (version, revision) = rest.rsplit_once('-').unwrap_or((rest, ""));
        (epoch.parse::<u64>().unwrap_or(0), version.to_string(), revision.to_string())
    };
    let (a, b) = (parts(a), parts(b));
    a.0.cmp(&b.0).then_with(|| pieces(&a.1, &b.1)).then_with(|| pieces(&a.2, &b.2))
}

/// By turns, what is not a number, letter by letter, and what is. `~` goes before anything, also before the end.
fn pieces(a: &str, b: &str) -> Ordering {
    let weight = |c: Option<&u8>| match c {
        Some(b'~') => -1,
        None => 0,
        Some(c) if c.is_ascii_digit() => 0,
        Some(c) if c.is_ascii_alphabetic() => i32::from(*c),
        Some(c) => i32::from(*c) + 256,
    };
    let (mut a, mut b) = (a.as_bytes(), b.as_bytes());
    while !a.is_empty() || !b.is_empty() {
        while a.first().is_some_and(|c| !c.is_ascii_digit()) || b.first().is_some_and(|c| !c.is_ascii_digit()) {
            let o = weight(a.first()).cmp(&weight(b.first()));
            if o != Ordering::Equal {
                return o;
            }
            (a, b) = (a.get(1..).unwrap_or_default(), b.get(1..).unwrap_or_default());
        }
        let number = |v: &[u8]| v.iter().take_while(|c| c.is_ascii_digit()).count();
        let (n, m) = (number(a), number(b));
        let trim = |v: &[u8]| v.iter().skip_while(|c| **c == b'0').copied().collect::<Vec<_>>();
        let (x, y) = (trim(&a[..n]), trim(&b[..m]));
        let o = x.len().cmp(&y.len()).then_with(|| x.cmp(&y));
        if o != Ordering::Equal {
            return o;
        }
        (a, b) = (&a[n..], &b[m..]);
    }
    Ordering::Equal
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn versions_go_in_the_order_of_debian() {
        for (a, b) in [("1.1.5+ds1-1", "1.1.5+ds1-1+deb12u1"), ("1.1.15+ds1-2+b4", "1.3.3+ds1-1"), ("1.3.3-0ubuntu1~24.04.2", "1.3.3-0ubuntu1~24.04.3"), ("1.3.3-0ubuntu1~24.04.3", "1.3.3-0ubuntu1"), ("1.3.0~rc1-1", "1.3.0-1"), ("1.9-1", "1.10-1"), ("2.0-1", "1:1.0-1"), ("1.2.8", "1.3.3-1"), ("1.0-1", "1.0+a-1")] {
            assert_eq!((older(a, b), older(b, a), older(a, a)), (Ordering::Less, Ordering::Greater, Ordering::Equal), "{a} {b}");
        }
        assert_eq!(older("1.01-1", "1.1-1"), Ordering::Equal);
    }

    #[test]
    fn one_that_is_older_than_what_the_system_offers_is_told() {
        let root = std::env::temp_dir().join(format!("oxhive-keeper-runc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let tools = root.join("tools");
        std::fs::create_dir_all(&tools).unwrap();
        let h = Host { root: root.clone(), tools: Some(tools.clone()) };
        assert!(look(&h).is_none(), "without it there are no containers");
        let tool = |name: &str, text: &str| {
            std::fs::write(tools.join(name), text).unwrap();
            std::fs::set_permissions(tools.join(name), PermissionsExt::from_mode(0o755)).unwrap();
        };
        tool("runc", "#!/bin/sh\n");
        tool("dpkg-query", "#!/bin/sh\nexit 1\n");
        assert_eq!(look(&h).unwrap().good, None);
        tool("dpkg-query", "#!/bin/sh\n[ $1 = -S ] && echo runc: /usr/sbin/runc || echo 1.1.15+ds1-2+b4\n");
        assert_eq!(look(&h).unwrap().good, None, "nobody knows what there is");
        let arch = if cfg!(target_arch = "aarch64") { "arm64" } else { "amd64" };
        let list = |suite: &str, mark: &str, version: &str| {
            let at = root.join("var/lib/apt/lists");
            std::fs::create_dir_all(&at).unwrap();
            std::fs::write(at.join(format!("deb_debian_dists_{suite}_InRelease")), format!("Suite: {suite}\n{mark}\n")).unwrap();
            std::fs::write(at.join(format!("deb_debian_dists_{suite}_main_binary-{arch}_Packages")), format!("Package: other\nVersion: 9\n\nPackage: runc\nArchitecture: amd64\nVersion: {version}\n\nPackage: runc-x\nVersion: 8\n")).unwrap();
        };
        list("trixie", "", "1.1.15+ds1-2+b4");
        list("trixie-backports", "NotAutomatic: yes", "1.4.0-1~bpo13+1");
        let p = look(&h).unwrap();
        assert_eq!((p.good, p.is.as_str()), (Some(true), "1.1.15+ds1-2+b4"));
        list("trixie-security", "", "1.1.15+ds1-2+deb13u1");
        let p = look(&h).unwrap();
        assert_eq!((p.good, p.should.as_str(), p.fix), (Some(false), "1.1.15+ds1-2+deb13u1", false));
        assert!(p.unfixed.unwrap().contains("--only-upgrade runc"));
        std::fs::remove_dir_all(root).unwrap();
    }
}
