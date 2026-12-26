//! The clock. Certificates, second factors and the agreement between nodes need it to be right.

use super::{MARK, Plan, Step1, fixed, listed, ours, point, told, unknown};
use crate::host::{Host, value};
use crate::proto::{On, Point, Verb, Want};

const FILE: &str = "/etc/systemd/timesyncd.conf.d/90-oxhive.conf";
const UNIT: &str = "systemd-timesyncd.service";
/// Others that do the same. Two at once would fight over the clock.
const OTHERS: [&str; 5] = ["chrony.service", "chronyd.service", "ntpsec.service", "ntp.service", "openntpd.service"];

fn other(h: &Host) -> Option<&'static str> {
    OTHERS.into_iter().find(|u| h.runs(u))
}

/// Why it is not written from here.
fn not_ours(h: &Host) -> Option<String> {
    if let Some(o) = other(h) {
        return Some(format!("{} keeps the time of this node, and Oxhive does not write its settings", o.trim_end_matches(".service")));
    }
    match h.unit(UNIT) {
        Ok(Some(_)) => None,
        Ok(None) => Some("systemd-timesyncd is not installed".into()),
        Err(e) => Some(e),
    }
}

pub fn look(h: &Host, want: &Want) -> Vec<Point> {
    let p = point("time.synced", "The clock", "In time with a server", "With a wrong clock certificates stop being valid, the codes of the second factor do not fit and backups are made at another hour.");
    let synced = match h.ask("timedatectl", &["show"]) {
        Err(e) => unknown(p, e),
        Ok(t) => match value(&t, "NTPSynchronized") {
            Some("yes") => told(p, "In time with a server", true),
            Some("no") => {
                let runs = h.runs(UNIT);
                let why = not_ours(h).or_else(|| runs.then(|| "it is asked for, but no server has answered yet".into()));
                fixed(told(p, if runs || other(h).is_some() { "Not in time yet" } else { "Nobody keeps it in time" }, false), why)
            }
            _ => unknown(p, "the system does not say"),
        },
    };
    if want.ntp.is_empty() {
        return vec![synced];
    }
    let p = point("time.servers", "Servers of time", listed(&want.ntp), "All the nodes have to agree on the time. With the same servers they do, also without the Internet.");
    let servers = match (not_ours(h), h.ask("timedatectl", &["show-timesync"])) {
        (Some(why), _) => unknown(p, why),
        // It only answers when it runs.
        (None, Err(_)) => fixed(told(p, "Not in use", false), None),
        (None, Ok(t)) => {
            let get = |k| value(&t, k).unwrap_or_default().split_whitespace().map(String::from).collect::<Vec<_>>();
            let is = get("SystemNTPServers");
            let good = is == want.ntp;
            let is = if is.is_empty() { format!("The ones of the network or of the system: {}", listed(&[get("LinkNTPServers"), get("FallbackNTPServers")].concat())) } else { listed(&is) };
            fixed(told(p, is, good), None)
        }
    };
    vec![synced, servers]
}

pub fn plan(h: &Host, points: &[String], want: &Want) -> Step1<Plan> {
    let mut p = Plan::default();
    if points.iter().any(|i| i == "time.servers") {
        // An empty line forgets the ones that other files said before.
        p.file(FILE, ours(h, FILE)?, format!("# {MARK}\n[Time]\nNTP=\nNTP={}\n", want.ntp.join(" ")));
        p.wake.push((Verb::Restart, UNIT.into()));
    }
    p.unit(h, UNIT, On { enabled: true, active: true })?;
    Ok(p)
}
