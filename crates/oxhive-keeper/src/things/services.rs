//! Services that a node should have, and those that it should not.

use super::{Plan, Step1, fixed, point, told, unknown};
use crate::host::Host;
use crate::proto::{On, Point};

/// The ones of Oxhive that are on from the first day. The others are turned on by who needs them.
const OURS: [(&str, &str, &str); 3] = [
    ("oxhive-machines.service", "Orderly shutdown of the machines", "Without it, the machines are cut off when the node is turned off."),
    ("oxhive-node.service", "Reader of the drives", "Without it nobody tells that a drive is about to fail."),
    ("oxhive-update.service", "Updates of Oxhive", "Without it a new version cannot be installed from the page, nor undone."),
];
/// They come from when the network was trusted: what is typed, passwords too, travels as it is.
const OLD: [&str; 8] = ["telnet.socket", "inetd.service", "openbsd-inetd.service", "xinetd.service", "rsh.socket", "rlogin.socket", "rexec.socket", "tftpd-hpa.service"];

pub fn look(h: &Host) -> Vec<Point> {
    let mut out = vec![];
    for (unit, what, why) in OURS {
        let p = point(&format!("services.{unit}"), what, "On", why);
        out.push(match h.unit(unit) {
            Err(e) => unknown(p, e),
            Ok(None) => fixed(told(p, "Not installed", false), Some("the package of Oxhive has it: install it again".into())),
            Ok(Some(u)) => {
                let is = match (u.on.active, u.on.enabled) {
                    (true, true) => "On",
                    (true, false) => "On, but it does not start with the node",
                    (false, true) => "Stopped, although it starts with the node",
                    (false, false) => "Off",
                };
                fixed(told(p, is, u.on == On { enabled: true, active: true }), (!u.settable).then(|| "somebody decided that it cannot start (it is masked)".into()))
            }
        });
    }
    // Only the ones that there are: to say that nobody has telnet teaches nothing.
    let mut there = false;
    for unit in OLD {
        let Ok(Some(u)) = h.unit(unit) else { continue };
        if u.on.active || u.on.enabled {
            there = true;
            let p = point(&format!("services.{unit}"), unit.split('.').next().unwrap_or(unit), "Off", "What goes through it is not encrypted, passwords included, and anybody in the network can read it.");
            out.push(fixed(told(p, "On", false), (!u.settable).then(|| "it is not one that can be turned off from here".into())));
        }
    }
    if !there {
        out.push(told(point("services.old", "Services without encryption", "None", "What goes through them can be read by anybody in the network."), "None", true));
    }
    out
}

pub fn is_off(h: &Host, id: &str) -> Step1<bool> {
    let Some(unit) = OLD.iter().find(|u| id.strip_prefix("services.") == Some(u)) else { return Ok(false) };
    Ok(h.unit(unit)?.is_none_or(|u| !u.on.active && !u.on.enabled))
}

pub fn plan(h: &Host, points: &[String]) -> Step1<Plan> {
    let mut p = Plan::default();
    for id in points {
        let unit = id.trim_start_matches("services.");
        let on = OURS.iter().any(|(u, ..)| *u == unit);
        if !on {
            p.warnings.push(format!("Whoever uses {unit} is cut off."));
        }
        p.unit(h, unit, On { enabled: on, active: on })?;
    }
    Ok(p)
}
