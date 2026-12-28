//! That the security fixes of Debian are installed by themselves, and nothing else is.

use super::{MARK, Plan, Step1, fixed, ours, point, told, unknown};
use crate::host::{Host, value};
use crate::proto::{On, Point};

/// The last one that is read: what it says is what counts.
const FILE: &str = "/etc/apt/apt.conf.d/99oxhive";
const TIMERS: [&str; 2] = ["apt-daily.timer", "apt-daily-upgrade.timer"];
const ON: &str = "APT::Periodic::Update-Package-Lists \"1\";\nAPT::Periodic::Unattended-Upgrade \"1\";\n";
const ONLY: &str = "#clear Unattended-Upgrade::Allowed-Origins;\n#clear Unattended-Upgrade::Origins-Pattern;\nUnattended-Upgrade::Origins-Pattern { \"origin=Debian,codename=${distro_codename}-security,label=Debian-Security\"; };\n";
const STAY: &str = "Unattended-Upgrade::Automatic-Reboot \"false\";\n";

/// The values of a key and of its list, from `apt-config dump`.
fn all<'a>(dump: &'a str, key: &str) -> Vec<&'a str> {
    dump.lines().filter_map(|l| {
        let (k, v) = l.split_once(" \"")?;
        (k.trim_end_matches("::").eq_ignore_ascii_case(key)).then(|| v.trim_end_matches("\";"))
    }).filter(|v| !v.is_empty()).collect()
}

/// The one that our image installs has a name of its own, and its packages come from Debian. Of others that are like it, nobody knows from where.
fn debian(h: &Host) -> bool {
    value(&h.text("/etc/os-release"), "ID").is_some_and(|v| matches!(v.trim_matches('"'), "debian" | "oxhive"))
}

pub fn look(h: &Host) -> Vec<Point> {
    let p = point("updates.on", "Security updates of Debian", "Installed every day by themselves", "Most attacks use faults that were already corrected. These are the fixes of the system; Oxhive is updated on its own page.");
    if !debian(h) {
        return vec![unknown(p, "this system is not Debian")];
    }
    if !h.exists("/usr/bin/unattended-upgrade") {
        return vec![fixed(told(p, "Nobody installs them", false), Some("it needs a package that is not here, and Oxhive does not install packages of the system by itself: sudo apt install unattended-upgrades".into()))];
    }
    let dump = match h.ask("apt-config", &["dump"]) {
        Ok(d) => d,
        Err(e) => return vec![unknown(p, e)],
    };
    // Every so many days; also with a unit, as in "always" or "12h".
    let set = |k: &str| all(&dump, k).last().is_some_and(|v| *v != "0");
    let timers = TIMERS.iter().all(|t| matches!(h.unit(t), Ok(Some(u)) if u.on == On { enabled: true, active: true }));
    let on = if !(set("APT::Periodic::Update-Package-Lists") && set("APT::Periodic::Unattended-Upgrade")) { told(p, "Off", false) } else if !timers { told(p, "Set, but the timer that does it is off", false) } else { told(p, "On", true) };

    let from = [all(&dump, "Unattended-Upgrade::Origins-Pattern"), all(&dump, "Unattended-Upgrade::Allowed-Origins")].concat();
    let safe = |o: &&str| o.to_ascii_lowercase().contains("-security");
    let p = point("updates.only", "What is installed by itself", "Only security fixes", "The rest can bring another QEMU or another kernel. That is better done on a day that a person chooses, with the machines moved away.");
    let only = if from.is_empty() { told(p, "Nothing", false) } else if from.iter().all(safe) { told(p, "Only security fixes", true) } else { told(p, "Also other new versions", false) };

    let p = point("updates.restart", "Restart after an update", "Only when a person decides it", "A node that restarts alone takes its machines with it.");
    let alone = all(&dump, "Unattended-Upgrade::Automatic-Reboot").last().is_some_and(|v| matches!(v.to_ascii_lowercase().as_str(), "true" | "yes" | "1" | "on" | "with" | "enable"));
    let restart = told(p, if alone { "By itself" } else { "Only when a person decides it" }, !alone);
    [on, only, restart].into_iter().map(|p| fixed(p, None)).collect()
}

pub fn plan(h: &Host, points: &[String]) -> Step1<Plan> {
    let mut p = Plan::default();
    let before = ours(h, FILE)?;
    let asked = |id: &str| points.iter().any(|p| p == id);
    let mut text = format!("// {MARK}\n");
    for (id, part) in [("updates.on", ON), ("updates.only", ONLY), ("updates.restart", STAY)] {
        // What it already had is kept.
        if asked(id) || before.as_ref().is_some_and(|b| b.contains(part)) {
            text += part;
        }
    }
    p.file(FILE, before, text);
    if asked("updates.on") {
        for t in TIMERS {
            p.unit(h, t, On { enabled: true, active: true })?;
        }
        p.warnings.push("A fix of a program that is running needs that program, or the node, to restart. That is still up to you.".into());
    }
    Ok(p)
}
