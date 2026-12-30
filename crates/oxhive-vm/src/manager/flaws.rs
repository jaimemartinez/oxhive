//! What the QEMU that a machine runs is known to do wrong: with its disks, and before a hostile guest.
//!
//! When they are copied: from 8.0 on, a write that is on its way while a mirror begins may be left out of the copy, and
//! nothing says so. Corrected in 11.0, 10.2.2, 10.1.5 and 10.0.9 ("mirror: Fix missed dirty bitmap
//! writes during startup"), and by Ubuntu in its own packages of 8.2.2 and 10.2.1 (LP #2156307).
//!
//! While it runs, copied or not: space that the guest gives back can be taken away under a write to it that has not ended, and the
//! image is damaged. Corrected in 11.1, 11.0.2, 10.2.4 and 10.0.11 ("qcow2: Fix corruption on discard during write with COW").
//! No version before those has the correction, so all the earlier ones have it. It forbids nothing, because a copy is not worse with it.
//!
//! Before a hostile guest: 10.0.14, 10.0.15 and 10.0.16 correct published faults of devices that the machines of Oxhive have. 11.1 has them all in
//! 11.1.4. It is only told, once for the whole node. See "The published faults of QEMU" in docs/CONFINEMENT.md.
//!
//! It is asked to the process, not to what is installed: a machine keeps the QEMU it started with,
//! also after an update. For Debian and Ubuntu it says the version of its package.

use super::*;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub(super) struct Flaw {
    /// Whoever packaged it may have corrected it without changing its number: a person may know.
    pub unsure: bool,
    /// What it runs, and from which one on it is corrected.
    pub version: String,
    pub cure: &'static str,
    pub text: String,
}

/// Packages that have the correction although the number of their QEMU says otherwise.
const CURED: [(&str, u64); 2] = [("1:8.2.2+ds-0ubuntu1.", 19), ("1:10.2.1+ds-1ubuntu3.", 3)];

fn is_cured(package: &str) -> bool {
    CURED.iter().any(|(start, from)| {
        let Some(rest) = package.strip_prefix(start) else { return false };
        let end = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
        // `~` comes before the version that follows it.
        !rest[end..].starts_with('~') && rest[..end].parse::<u64>().is_ok_and(|n| n >= *from)
    })
}

/// The three numbers, and the package without spaces around.
fn said(v: &Value) -> (Option<u64>, Option<u64>, Option<u64>, &str) {
    let n = |k: &str| v["qemu"][k].as_u64();
    (n("major"), n("minor"), n("micro"), v["package"].as_str().unwrap_or_default().trim())
}

/// How it is told to a person.
fn words(number: Option<String>, package: &str) -> String {
    match (number, package.strip_prefix("Debian ")) {
        (None, _) => "of a version that it does not say".to_string(),
        (_, Some(p)) => p.escape_debug().to_string(),
        (Some(n), _) if package.is_empty() => n,
        (Some(n), _) => format!("{n}, {}", package.escape_debug()),
    }
}

/// The last packages of Ubuntu that were looked at, which have the fault of what is given back. A later one may not.
const LOOKED_AT: [(&str, u64); 2] = [("1:8.2.2+ds-0ubuntu1.", 20), ("1:10.2.1+ds-1ubuntu3.", 4)];

/// Whether what the guest gives back can damage its disks. `v` is what `query-version` answers.
pub(super) fn of_discards(v: &Value) -> Option<Flaw> {
    let (a, b, c, package) = said(v);
    let number = match (a, b, c) {
        (Some(a), Some(b), Some(c)) => {
            let cured = match (a, b) {
                (10, 0) => (11..50).contains(&c),
                (10, 2) => (4..50).contains(&c),
                (11, 0) => (2..50).contains(&c),
                _ => (a, b) >= (11, 1),
            };
            if cured {
                return None;
            }
            Some(format!("{a}.{b}.{c}"))
        }
        _ => None,
    };
    let ours = package.strip_prefix("Debian ");
    let later = |p: &str| LOOKED_AT.iter().any(|(start, last)| p.strip_prefix(start).is_some_and(|r| {
        let end = r.find(|c: char| !c.is_ascii_digit()).unwrap_or(r.len());
        r[..end].parse::<u64>().is_ok_and(|n| n > *last)
    }));
    let unsure = number.is_none() || ours.map_or(!package.is_empty(), later);
    let cure = if ours.is_some_and(|p| p.starts_with("1:10.0.")) { "1:10.0.11+ds-0+deb13u1" } else { "10.0.11, 10.2.4, 11.0.2, 11.1" };
    let version = words(number, package);
    let text = format!("The QEMU that the machine runs ({version}) can damage its disks when the guest gives back space that it is still writing to");
    Some(Flaw { unsure, version, cure, text })
}

/// Whether it lacks corrections against a guest that attacks it. `v` is what `query-version` answers.
pub(super) fn of_attacks(v: &Value) -> Option<Flaw> {
    let (a, b, c, package) = said(v);
    let number = match (a, b, c) {
        (Some(a), Some(b), Some(c)) => {
            let cured = match (a, b) {
                (10, 0) => (16..50).contains(&c),
                (11, 1) => (4..50).contains(&c),
                _ => (a, b) >= (11, 2),
            };
            if cured {
                return None;
            }
            Some(format!("{a}.{b}.{c}"))
        }
        _ => None,
    };
    // Those of Debian 13 correct by taking a later number. Of the others nobody here has read the list of changes.
    let debian = package.strip_prefix("Debian ").filter(|p| p.starts_with("1:10.0."));
    let unsure = number.is_none() || debian.is_none() && !package.is_empty();
    let cure = match debian {
        Some(p) if p.contains("Oxhive") => "oxhive-qemu-arm 10.0.16",
        Some(_) => "1:10.0.16+ds-0+deb13u1",
        None => "10.0.16, 11.1.4, 11.2",
    };
    let version = words(number, package);
    let text = format!("The QEMU that the machine runs ({version}) lacks corrections against a guest that attacks it");
    Some(Flaw { unsure, version, cure, text })
}

/// Whether it loses writes when a copy begins. `v` is what `query-version` answers.
pub(super) fn of_version(v: &Value) -> Option<Flaw> {
    let (a, b, c, package) = said(v);
    let number = match (a, b, c) {
        (Some(a), Some(b), Some(c)) => {
            // From 50 on it is on the way to the next one, and may be from before the correction.
            let cured = match (a, b) {
                (..=7, _) => true,
                (10, 0) => (9..50).contains(&c),
                (10, 1) => (5..50).contains(&c),
                (10, 2) => (2..50).contains(&c),
                (8..=10, _) => false,
                _ => true,
            };
            if cured {
                return None;
            }
            Some(format!("{a}.{b}.{c}"))
        }
        _ => None,
    };
    let ours = package.strip_prefix("Debian ");
    if ours.is_some_and(is_cured) {
        return None;
    }
    let cure = match ours {
        Some(p) if p.starts_with("1:8.2.2+ds-0ubuntu1") => "1:8.2.2+ds-0ubuntu1.19",
        Some(p) if p.starts_with("1:10.2.1+ds-1ubuntu3") => "1:10.2.1+ds-1ubuntu3.3",
        Some(p) if p.starts_with("1:10.0.") => "1:10.0.10+ds-0+deb13u1",
        _ => "10.0.9, 10.1.5, 10.2.2, 11.0",
    };
    // Without a package, whoever built it left it as it was published.
    let unsure = number.is_none() || ours.is_none() && !package.is_empty();
    let version = words(number, package);
    let what = "can lose, without any error, what is written just when a copy of its disks begins";
    let what = if unsure { format!("It is not known whether the QEMU that the machine runs ({version}) {what}") } else { format!("The QEMU that the machine runs ({version}) {what}") };
    let text = format!("{what}. Update QEMU on this node to {cure} or later, and then stop the machine and start it again: a restart from inside is not enough. With the machine off its disks can be copied");
    Some(Flaw { unsure, version, cure, text })
}

#[cfg(test)]
pub(super) static PRETEND: Mutex<Vec<(PathBuf, Value)>> = Mutex::new(vec![]);

impl Manager {
    /// Of the process that runs now. Without an answer it is not known, and the error says why.
    pub(super) async fn flaw(&self, e: &Entry) -> Result<Option<Flaw>> {
        #[cfg(test)]
        if let Some((_, v)) = PRETEND.lock().unwrap().iter().rev().find(|(d, _)| *d == self.data) {
            return Ok(of_version(v));
        }
        Ok(of_version(&e.qmp("query-version", None).await?))
    }

    /// Before its disks are copied while it runs. `knowing`: whoever asks for it accepted what is not known.
    pub(super) async fn require_sound(&self, e: &Entry, knowing: bool) -> Result<()> {
        match self.flaw(e).await? {
            Some(f) if f.unsure && knowing => Ok(()),
            Some(f) if f.unsure => Err(Error::conflict(format!("{}. It is only copied while it runs if that is accepted", f.text))),
            Some(f) => Err(Error::conflict(f.text)),
            None => Ok(()),
        }
    }

    /// For the alerts: one of each fault for the whole node, whatever the machines.
    pub(crate) fn flaw_notices(&self) -> Vec<Value> {
        let all = self.entries();
        let mut l = notices(all.iter().filter_map(|e| Some((e.vm().settings.name, e.known_flaw()?))));
        l.extend(discard_notices(all.iter().filter(|e| !e.vm().disks.is_empty()).filter_map(|e| Some((e.vm().settings.name, e.known_faults()?.1?)))));
        l.extend(attack_notices(all.iter().filter_map(|e| Some((e.vm().settings.name, e.known_faults()?.2?)))));
        l
    }
}

impl Entry {
    /// What was found the last time that this process was looked at: when its disks are copied, with what it gives back, and before an attack.
    fn known_faults(&self) -> Option<Faults> {
        let pid = self.runtime()?.pid;
        self.flaw.lock().unwrap().as_ref().filter(|(p, _)| *p == pid).map(|(_, f)| f.clone())
    }

    pub(super) fn known_flaw(&self) -> Option<Flaw> {
        self.known_faults()?.0
    }
}

pub(super) type Faults = (Option<Flaw>, Option<Flaw>, Option<Flaw>);

pub(super) fn faults(v: &Value) -> Faults {
    (of_version(v), of_discards(v), of_attacks(v))
}

/// Which machines have it, by version, and from which one on it is corrected.
fn listed(all: impl Iterator<Item = (String, Flaw)>) -> Option<(String, String)> {
    let (mut of, mut cures): (BTreeMap<String, Vec<String>>, BTreeSet<&str>) = Default::default();
    for (name, f) in all {
        of.entry(if f.unsure { format!("{}, not known", f.version) } else { f.version }).or_default().push(name);
        cures.insert(f.cure);
    }
    if of.is_empty() {
        return None;
    }
    let who: Vec<_> = of.into_iter().map(|(version, names)| format!("{} ({version})", names.join(", "))).collect();
    Some((who.join("; "), cures.into_iter().collect::<Vec<_>>().join(", or ")))
}

fn discard_notices(all: impl Iterator<Item = (String, Flaw)>) -> Vec<Value> {
    let Some((who, cures)) = listed(all) else { return vec![] };
    let detail = format!("Because of the QEMU that they run, a disk can be damaged if the guest gives back space (discard, TRIM) at the same moment that it writes next to it: {who}. It is rare. Update QEMU on this node to {cures} or later, and then stop each one and start it again: a restart from inside is not enough. Meanwhile, keep their backups up to date.");
    vec![json!({ "subject": "discard", "title": "The QEMU of some machines can damage their disks", "detail": detail })]
}

fn attack_notices(all: impl Iterator<Item = (String, Flaw)>) -> Vec<Value> {
    let Some((who, cures)) = listed(all) else { return vec![] };
    let debian = if cures.contains("+deb13u") { " It comes with Debian 13.9; until then there is nothing to install." } else { "" };
    let detail = format!("A later QEMU corrects published faults of the screen, of the USB controller and of other devices, with which an administrator inside of a machine could take over the program that runs it. Meanwhile what holds that program is the confinement of the machine, which its page shows. They run without those corrections: {who}. Update QEMU on this node to {cures} or later.{debian} That alone is not enough: then stop each one and start it again, or move it to a node that has the new QEMU. A restart from inside changes nothing.");
    vec![json!({ "subject": "attacks", "title": "Some machines run a QEMU without its latest security corrections", "detail": detail })]
}

fn notices(all: impl Iterator<Item = (String, Flaw)>) -> Vec<Value> {
    let Some((who, cures)) = listed(all) else { return vec![] };
    let detail = format!("Because of the QEMU that they run, what they write just when a copy of their disks begins can be lost without any error: {who}. Update QEMU on this node to {cures} or later, and then stop each one and start it again: a restart from inside is not enough.");
    vec![json!({ "subject": "writes", "title": "Copying the disks of some machines while they run can lose data", "detail": detail })]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look(version: [u64; 3], package: &str) -> Option<Flaw> {
        of_version(&json!({ "qemu": { "major": version[0], "minor": version[1], "micro": version[2] }, "package": package }))
    }

    /// What QEMU does wrong before 10.0.15 only if the disks have threads of their own (`iothread`):
    ///
    /// - A guest writes sectors of 512 bytes. Where the drive, or the server of a replicated disk, only takes blocks of 4096, QEMU reads
    ///   the block, changes its part and writes it back, and keeps the other writes of that block waiting meanwhile. One from another
    ///   thread can slip past that wait, and what one of the two wrote is lost without an error ("block: Fix corruption from broken RMW
    ///   atomicity", 0bd5a1b3d60c).
    /// - It ends when limits are put on a disk that is in use ("block/throttle-groups: fix crash when enabling I/O limits on a busy
    ///   disk", 429bf66a1f23).
    ///
    /// Without such threads all that a QEMU asks of its disks takes turns. Also in oxhive-qemu-arm, which is made from the source of the
    /// QEMU of Debian and has the same faults: it translates in several threads, but each one takes the lock of QEMU to touch a device.
    /// This looks for the threads in what any QEMU of ours is told: machines, helpers and what is asked while they run.
    #[test]
    fn no_qemu_gets_more_threads_for_its_disks() {
        fn look(dir: &Path, out: &mut Vec<PathBuf>) {
            for f in std::fs::read_dir(dir).unwrap() {
                let f = f.unwrap().path();
                if f.is_dir() { look(&f, out) } else if f.extension().is_some_and(|x| x == "rs") && !f.ends_with("tests.rs") { out.push(f) }
            }
        }
        let mut files = vec![];
        for c in std::fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("..")).unwrap() {
            let src = c.unwrap().path().join("src");
            if src.is_dir() { look(&src, &mut files) }
        }
        let (mut disks, mut found) = (false, vec![]);
        for f in files {
            let text = std::fs::read_to_string(&f).unwrap();
            // The tests of each file are at its end.
            let code = text.split("\nmod tests {").next().unwrap();
            disks |= code.contains("virtio-blk-pci");
            // `iothread-vq-mapping` and `x-blockdev-set-iothread` too. The daemon has the same fault, and nothing here asks for its version.
            let is_one = |l: &&str| !l.trim_start().starts_with("//") && ["iothread", "qemu-storage-daemon"].iter().any(|w| l.contains(w));
            found.extend(code.lines().filter(is_one).map(|l| format!("{}: {}", f.display(), l.trim())));
        }
        assert!(disks, "this no longer looks at what the machines are started with");
        assert!(found.is_empty(), "Only a QEMU from 10.0.15 on may have its disks in other threads: ask the process its version first, as of_version() does. See \"Settings of the disks\" in docs/STORAGE.md:\n{}", found.join("\n"));
    }

    #[test]
    fn one_notice_for_the_node() {
        let (old, other) = (look([10, 0, 8], "Debian 1:10.0.8+ds-0+deb13u1").unwrap(), look([10, 1, 0], "").unwrap());
        assert!(notices(std::iter::empty()).is_empty());
        let l = notices([("web", &old), ("mail", &other), ("db", &old)].into_iter().map(|(n, f)| (n.to_string(), f.clone())));
        let text = l[0]["detail"].as_str().unwrap();
        assert!(l.len() == 1 && text.contains("web, db (1:10.0.8+ds-0+deb13u1)") && text.contains("mail (10.1.0)") && text.contains("1:10.0.10+ds-0+deb13u1"), "{text}");
    }

    #[test]
    fn what_a_version_does_with_what_is_given_back() {
        let look = |[a, b, c]: [u64; 3], package: &str| of_discards(&json!({ "qemu": { "major": a, "minor": b, "micro": c }, "package": package }));
        for (v, p) in [
            ([10, 0, 11], "Debian 1:10.0.11+ds-0+deb13u1"), ([10, 0, 13], "Debian 1:10.0.13+ds-0+deb13u1"), ([10, 2, 4], ""), ([11, 0, 2], ""),
            ([11, 0, 3], "Debian 1:11.0.3+ds-2ubuntu2"), ([11, 1, 0], ""), ([12, 0, 0], "qemu-12.0.0-1.fc46"),
        ] {
            assert_eq!(look(v, p), None, "{v:?} {p}");
        }
        for (v, p, cure) in [
            ([10, 0, 10], "Debian 1:10.0.10+ds-0+deb13u1", "1:10.0.11+ds"), ([10, 0, 2], "Debian 1:10.0.2+ds-2+deb13u1", "1:10.0.11+ds"), ([7, 2, 22], "", "10.0.11"), ([10, 1, 5], "", "10.2.4"),
            ([10, 2, 3], "", "10.2.4"), ([11, 0, 1], "", "11.0.2"), ([11, 0, 50], "", "11.1"), ([8, 2, 2], "Debian 1:8.2.2+ds-0ubuntu1.20", "10.0.11"), ([10, 2, 1], "Debian 1:10.2.1+ds-1ubuntu3.4", "10.2.4"),
        ] {
            let f = look(v, p).unwrap_or_else(|| panic!("{v:?} {p}"));
            assert!(!f.unsure && f.cure.contains(cure), "{f:?}");
        }
        for f in [look([8, 2, 2], "Debian 1:8.2.2+ds-0ubuntu1.21"), look([10, 1, 0], "qemu-kvm-10.1.0-9.el10"), of_discards(&Value::Null)] {
            assert!(f.as_ref().is_some_and(|f| f.unsure), "{f:?}");
        }
        // Its copies are right, and it is told apart from the other fault.
        let ten = json!({ "qemu": { "major": 10, "minor": 0, "micro": 10 }, "package": "Debian 1:10.0.10+ds-0+deb13u1" });
        let (copies, given_back, _) = faults(&ten);
        assert_eq!(copies, None);
        let l = discard_notices([("web".to_string(), given_back.unwrap())].into_iter());
        let text = l[0]["detail"].as_str().unwrap();
        assert!(l.len() == 1 && l[0]["subject"] == "discard" && text.contains("web (1:10.0.10+ds-0+deb13u1)") && text.contains("1:10.0.11+ds-0+deb13u1 or later"), "{text}");
        assert!(discard_notices(std::iter::empty()).is_empty());
    }

    #[test]
    fn what_a_version_lacks_before_an_attack() {
        let look = |[a, b, c]: [u64; 3], package: &str| of_attacks(&json!({ "qemu": { "major": a, "minor": b, "micro": c }, "package": package }));
        for (v, p) in [
            ([10, 0, 16], "Debian 1:10.0.16+ds-0+deb13u1"), ([10, 0, 17], ""), ([10, 0, 16], "Debian 1:10.0.16+ds-0+deb13u1, changed by Oxhive"),
            ([11, 1, 4], "Debian 1:11.1.4+ds-1~bpo13+2"), ([11, 2, 0], ""), ([12, 0, 0], "qemu-12.0.0-1.fc46"),
        ] {
            assert_eq!(look(v, p), None, "{v:?} {p}");
        }
        for (v, p, cure, unsure) in [
            ([10, 0, 13], "Debian 1:10.0.13+ds-0+deb13u1", "1:10.0.16+ds-0+deb13u1", false), ([10, 0, 2], "Debian 1:10.0.2+ds-2+deb13u1", "1:10.0.16+ds-0+deb13u1", false),
            ([10, 0, 13], "Debian 1:10.0.13+ds-0+deb13u1, changed by Oxhive", "oxhive-qemu-arm 10.0.16", false), ([10, 0, 15], "", "10.0.16", false), ([11, 1, 3], "", "11.1.4", false),
            ([11, 0, 3], "", "11.1.4", false), ([8, 2, 2], "Debian 1:8.2.2+ds-0ubuntu1.20", "10.0.16", true), ([10, 1, 0], "qemu-kvm-10.1.0-9.el10", "10.0.16", true),
        ] {
            let f = look(v, p).unwrap_or_else(|| panic!("{v:?} {p}"));
            assert!(f.unsure == unsure && f.cure.contains(cure), "{f:?}");
        }
        assert!(of_attacks(&Value::Null).is_some_and(|f| f.unsure));

        let (old, ours) = (look([10, 0, 13], "Debian 1:10.0.13+ds-0+deb13u1").unwrap(), look([10, 0, 13], "Debian 1:10.0.13+ds-0+deb13u1, changed by Oxhive").unwrap());
        let told = |l: &[(&str, &Flaw)]| attack_notices(l.iter().map(|(n, f)| (n.to_string(), (*f).clone())));
        assert!(told(&[]).is_empty());
        let l = told(&[("web", &old), ("arm", &ours), ("db", &old)]);
        let text = l[0]["detail"].as_str().unwrap();
        assert!(l.len() == 1 && l[0]["subject"] == "attacks" && l[0]["critical"].is_null(), "{l:?}");
        for part in ["web, db (1:10.0.13+ds-0+deb13u1)", "arm (1:10.0.13+ds-0+deb13u1, changed by Oxhive)", "to 1:10.0.16+ds-0+deb13u1, or oxhive-qemu-arm 10.0.16 or later", "Debian 13.9", "stop each one and start it again, or move it"] {
            assert!(text.contains(part), "{part}: {text}");
        }
        assert!(!told(&[("arm", &ours)])[0]["detail"].as_str().unwrap().contains("Debian 13.9"));
    }

    #[test]
    fn what_a_version_does_wrong() {
        for (v, p) in [
            ([8, 2, 2], "Debian 1:8.2.2+ds-0ubuntu1.19"), ([8, 2, 2], "Debian 1:8.2.2+ds-0ubuntu1.20"), ([10, 2, 1], "Debian 1:10.2.1+ds-1ubuntu3.4"),
            ([10, 0, 10], "Debian 1:10.0.10+ds-0+deb13u1"), ([7, 2, 22], ""), ([10, 1, 5], ""), ([10, 2, 2], "qemu-10.2.2-1.fc44"), ([11, 0, 0], ""), ([11, 1, 4], ""),
        ] {
            assert_eq!(look(v, p), None, "{v:?} {p}");
        }
        for (v, p, cure) in [
            ([8, 2, 2], "Debian 1:8.2.2+ds-0ubuntu1", "0ubuntu1.19"), ([8, 2, 2], "Debian 1:8.2.2+ds-0ubuntu1.18", "0ubuntu1.19"), ([8, 2, 2], "Debian 1:8.2.2+ds-0ubuntu1.19~test1", "0ubuntu1.19"),
            ([10, 2, 1], "Debian 1:10.2.1+ds-1ubuntu3.2", "1ubuntu3.3"), ([10, 0, 8], "Debian 1:10.0.8+ds-0+deb13u1", "1:10.0.10+ds"), ([10, 1, 0], "Debian 1:10.1.0+ds-5ubuntu2.7", "10.1.5"),
            ([8, 0, 0], "", "10.0.9"), ([8, 2, 10], "", "10.0.9"), ([9, 2, 4], "", "10.0.9"), ([10, 2, 1], "", "10.2.2"), ([10, 2, 50], "", "11.0"),
        ] {
            let f = look(v, p).unwrap_or_else(|| panic!("{v:?} {p}"));
            assert!(!f.unsure && f.text.contains(cure) && f.text.contains("stop the machine and start it again") && f.text.contains("With the machine off"), "{f:?}");
        }
        // Others correct things without changing the number.
        for f in [look([10, 1, 0], "qemu-kvm-10.1.0-9.el10"), of_version(&json!({})), of_version(&Value::Null)] {
            assert!(f.as_ref().is_some_and(|f| f.unsure && f.text.contains("not known")), "{f:?}");
        }
    }
}
