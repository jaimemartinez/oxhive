//! What the QEMU that a machine runs is known to do wrong when its disks are copied.
//!
//! From 8.0 on, a write that is on its way while a mirror begins may be left out of the copy, and
//! nothing says so. Corrected in 11.0, 10.2.2, 10.1.5 and 10.0.9 ("mirror: Fix missed dirty bitmap
//! writes during startup"), and by Ubuntu in its own packages of 8.2.2 and 10.2.1 (LP #2156307).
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

/// `v` is what `query-version` answers.
pub(super) fn of_version(v: &Value) -> Option<Flaw> {
    let n = |k: &str| v["qemu"][k].as_u64();
    let package = v["package"].as_str().unwrap_or_default().trim();
    let number = match (n("major"), n("minor"), n("micro")) {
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
    let version = match (number, ours) {
        (None, _) => "of a version that it does not say".to_string(),
        (_, Some(p)) => p.escape_debug().to_string(),
        (Some(n), _) if package.is_empty() => n,
        (Some(n), _) => format!("{n}, {}", package.escape_debug()),
    };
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

    /// For the alerts: one for the whole node, whatever the machines.
    pub(crate) fn flaw_notices(&self) -> Vec<Value> {
        notices(self.entries().iter().filter_map(|e| Some((e.vm().settings.name, e.known_flaw()?))))
    }
}

impl Entry {
    /// What was found the last time that this process was looked at.
    pub(super) fn known_flaw(&self) -> Option<Flaw> {
        let pid = self.runtime()?.pid;
        self.flaw.lock().unwrap().as_ref().filter(|(p, _)| *p == pid).and_then(|(_, f)| f.clone())
    }
}

fn notices(all: impl Iterator<Item = (String, Flaw)>) -> Vec<Value> {
    let (mut of, mut cures): (BTreeMap<String, Vec<String>>, BTreeSet<&str>) = Default::default();
    for (name, f) in all {
        of.entry(if f.unsure { format!("{}, not known", f.version) } else { f.version }).or_default().push(name);
        cures.insert(f.cure);
    }
    if of.is_empty() {
        return vec![];
    }
    let who: Vec<_> = of.into_iter().map(|(version, names)| format!("{} ({version})", names.join(", "))).collect();
    let cures: Vec<_> = cures.into_iter().collect();
    let detail = format!("Because of the QEMU that they run, what they write just when a copy of their disks begins can be lost without any error: {}. Update QEMU on this node to {} or later, and then stop each one and start it again: a restart from inside is not enough.", who.join("; "), cures.join(", or "));
    vec![json!({ "subject": "writes", "title": "Copying the disks of some machines while they run can lose data", "detail": detail })]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look(version: [u64; 3], package: &str) -> Option<Flaw> {
        of_version(&json!({ "qemu": { "major": version[0], "minor": version[1], "micro": version[2] }, "package": package }))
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
