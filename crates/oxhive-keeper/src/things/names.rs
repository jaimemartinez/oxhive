//! What the node is called, and whom it asks for the address of others.

use super::{MARK, Plan, Step1, fixed, listed, ours, point, told, unknown};
use crate::host::Host;
use crate::proto::{Point, Verb, Want, is_host};
use std::net::IpAddr;
use std::time::Duration;

const FILE: &str = "/etc/systemd/resolved.conf.d/90-oxhive.conf";
const UNIT: &str = "systemd-resolved.service";
const MOST: usize = 12;

/// Whether programs ask systemd-resolved. If not, its settings change nothing.
fn resolved(h: &Host) -> Step1<()> {
    if !h.runs(UNIT) {
        return Err("systemd-resolved does not run here, and /etc/resolv.conf belongs to whoever wrote it".into());
    }
    let link = std::fs::read_link(h.at("/etc/resolv.conf")).unwrap_or_default();
    if !link.to_string_lossy().contains("systemd/resolve/") {
        return Err("/etc/resolv.conf does not lead to systemd-resolved, so it belongs to whoever wrote it".into());
    }
    Ok(())
}

/// The addresses of a line, without the port or the name of the certificate.
fn addresses(text: &str) -> Vec<IpAddr> {
    text.split_whitespace().filter_map(|w| w.split(['#', '%']).next()?.parse().ok()).collect()
}

/// The ones for everything, and the ones that came with each card.
fn servers(h: &Host) -> Step1<(Vec<IpAddr>, Vec<IpAddr>)> {
    let (mut global, mut cards) = (vec![], vec![]);
    for l in h.ask("resolvectl", &["dns"])?.lines() {
        if let Some(l) = l.trim().strip_prefix("Global:") {
            global.extend(addresses(l));
        } else if let Some((_, l)) = l.split_once("): ").filter(|(k, _)| k.trim().starts_with("Link")) {
            cards.extend(addresses(l));
        }
    }
    Ok((global, cards))
}

pub fn look(h: &Host, want: &Want) -> Vec<Point> {
    let p = point("names.name", "Name of the node", "The same now and after a restart", "The networks and the certificate of the node go by its name. If it changes with a restart, they do not find it.");
    let (now, later) = (h.text("/proc/sys/kernel/hostname"), h.text("/etc/hostname"));
    // Comments are allowed there.
    let (now, later) = (now.trim(), later.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('#')).unwrap_or_default());
    let name = match (now, later) {
        ("", _) => unknown(p, "the kernel does not say it"),
        (n, "") => told(p, format!("{n}, but it is not written down"), false),
        (n, l) if n == l => told(p, n, true),
        (n, l) => told(p, format!("{n} now, {l} after a restart"), false),
    };
    let name = fixed(name, Some("other modules use the name now: change it with the node in maintenance".into()));

    let should = if want.dns.is_empty() { "At least one".into() } else { listed(&want.dns.iter().map(ToString::to_string).collect::<Vec<_>>()) };
    let p = point("names.dns", "Servers of names", should, "Without them the node finds neither its updates, nor its time, nor other nodes that have a name.");
    let show = |l: &[IpAddr]| listed(&l.iter().map(ToString::to_string).collect::<Vec<_>>());
    let dns = match resolved(h) {
        Err(why) => {
            let found: Vec<IpAddr> = h.text("/etc/resolv.conf").lines().filter_map(|l| l.trim().strip_prefix("nameserver")).flat_map(addresses).collect();
            let good = if want.dns.is_empty() { !found.is_empty() } else { found == want.dns };
            fixed(told(p, show(&found), good), Some(why))
        }
        Ok(()) => match servers(h) {
            Err(e) => unknown(p, e),
            Ok((global, cards)) if want.dns.is_empty() => {
                let all = [global, cards].concat();
                fixed(told(p, show(&all), !all.is_empty()), Some("write in the definition which ones they should be".into()))
            }
            Ok((global, cards)) => {
                let is = if global.is_empty() { format!("The ones of the network: {}", show(&cards)) } else { show(&global) };
                fixed(told(p, is, global == want.dns), None)
            }
        },
    };
    vec![name, dns]
}

/// The machines that the node asks for its packages.
fn sources(h: &Host) -> Vec<String> {
    let mut files = h.list("/etc/apt/sources.list.d", &[".list", ".sources"]);
    files.insert(0, "/etc/apt/sources.list".into());
    let lines: Vec<String> = files.iter().flat_map(|f| h.text(f).lines().filter(|l| !l.trim_start().starts_with('#')).map(String::from).collect::<Vec<_>>()).collect();
    lines.iter().flat_map(|l| l.split_whitespace()).filter_map(|w| w.split_once("://")?.1.split('/').next()?.rsplit('@').next()?.split(':').next().map(String::from)).collect()
}

/// Through the servers that are set now, and not from what is remembered.
pub fn finds(h: &Host, name: &str) -> bool {
    h.run_for("resolvectl", &["query", "--cache=no", "--legend=no", "--", name], Duration::from_secs(10)).is_ok_and(|o| o.ok)
}

pub fn plan(h: &Host, want: &Want, names: &[String]) -> Step1<Plan> {
    let mut p = Plan { guarded: true, ..Plan::default() };
    let list: Vec<String> = want.dns.iter().map(ToString::to_string).collect();
    // "~." is every name. Those of the inner network that a card knows still go to that card.
    p.file(FILE, ours(h, FILE)?, format!("# {MARK}\n[Resolve]\nDNS=\nDNS={}\nDomains=~.\n", list.join(" ")));
    p.wake.push((Verb::Restart, UNIT.into()));
    for n in names.iter().cloned().chain(sources(h)).chain(want.ntp.clone()) {
        if is_host(&n) && n.parse::<IpAddr>().is_err() && !p.names.contains(&n) && p.names.len() < MOST {
            p.names.push(n);
        }
    }
    p.warnings.push("The servers of names that each card got from its network are only used for the names of that network.".into());
    p.warnings.push(if p.names.is_empty() { "There is no name to try the new servers with: before confirming, check that the node finds what it needs.".into() } else { format!("Afterwards these are looked up with the new servers, and if one that was found before is not, it is undone: {}.", p.names.join(", ")) });
    Ok(p)
}
