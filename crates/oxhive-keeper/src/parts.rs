//! Turns on and off the two parts that come off: networks of one's own and containers. Each one is a service of root, so a node that
//! does not use it does not carry it. Whoever asks says which of the two, and never the name of a service.

use crate::engine::{Keeper, failed, now, refused};
use crate::host::Host;
use crate::proto::{Fault, On, Part, PartSeen, Result};
use serde_json::{Value, json};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

/// Until it answers. It takes less than one second, but for a node that is starting many machines.
const TO_ANSWER: Duration = Duration::from_secs(20);
const BOXES: &str = "/var/lib/oxhive-box/boxes";
const CARDS: &str = "/sys/class/net";
/// Those of the machines that go by a bridge of the node. With one in a network, there is a network.
const OUTSIDE: &str = "oxe";

struct Facts {
    unit: &'static str,
    /// It starts this one, which does nothing without it.
    with: Option<&'static str>,
    socket: &'static str,
    /// Each program that it cannot do without, and the package of Debian that brings it.
    needs: &'static [(&'static str, &'static str)],
}

fn facts(part: Part) -> Facts {
    match part {
        Part::Networks => Facts { unit: "oxhive-net.service", with: Some("oxhive-front.service"), socket: "/run/oxhive-net/vm.sock", needs: &[("nft", "nftables"), ("ip", "iproute2")] },
        Part::Containers => Facts {
            unit: "oxhive-box.service",
            with: None,
            socket: "/run/oxhive-box/vm.sock",
            needs: &[("runc", "runc"), ("xz", "xz-utils"), ("dmsetup", "dmsetup"), ("nft", "nftables"), ("ip", "iproute2"), ("mkfs.ext4", "e2fsprogs")],
        },
    }
}

/// Asked to the files and to the kernel: the part itself may be off.
fn used(h: &Host, part: Part) -> std::result::Result<Vec<String>, String> {
    let json = |path: &str| -> std::result::Result<Option<Value>, String> { h.read(path)?.map(|t| serde_json::from_str(&t).map_err(|e| format!("{path} is damaged: {e}"))).transpose() };
    match part {
        Part::Networks => {
            let d = json("/var/lib/oxhive-net/applied.json")?.unwrap_or_default();
            let named = |what: &str, list: &Value| list.as_array().into_iter().flatten().map(|n| format!("{what} {}", n["name"].as_str().unwrap_or("?"))).collect::<Vec<_>>();
            let mut out = [named("network", &d["desired"]["networks"]), named("group of cards", &d["desired"]["bonds"])].concat();
            if h.exists("/var/lib/oxhive-net/change.json") {
                out.push("a change of the networks that is not confirmed yet".into());
            }
            // With somebody at the other end: one that a machine left behind holds nothing up.
            let open = h.list(CARDS, &[""]).iter().filter(|p| p.rsplit('/').next().is_some_and(|n| n.starts_with(OUTSIDE)) && h.text(&format!("{p}/carrier")).trim() == "1").count();
            if open > 0 {
                out.push(format!("{open} network card{} of machines that are on, by a bridge of the node", if open == 1 { "" } else { "s" }));
            }
            Ok(out)
        }
        Part::Containers => {
            if !h.exists(BOXES) {
                return Ok(vec![]);
            }
            // One that cannot be read is there all the same. Those half made or half deleted have a word before the number.
            let there = std::fs::read_dir(h.at(BOXES)).map_err(|e| format!("{BOXES} cannot be read: {e}"))?;
            let mut ids: Vec<u32> = there.flatten().filter_map(|e| e.file_name().to_str()?.parse().ok()).collect();
            ids.sort_unstable();
            Ok(ids.into_iter().map(|id| format!("container {}", json(&format!("{BOXES}/{id}/box.json")).ok().flatten().and_then(|b| b["settings"]["name"].as_str().map(String::from)).unwrap_or_else(|| id.to_string()))).collect())
        }
    }
}

impl Keeper {
    pub fn parts(&self) -> Result<Vec<PartSeen>> {
        [Part::Networks, Part::Containers].into_iter().map(|p| self.part(p)).collect()
    }

    fn part(&self, part: Part) -> Result<PartSeen> {
        let f = facts(part);
        let on = self.host.unit(f.unit).map_err(Fault::Failed)?.map_or(On { enabled: false, active: false }, |u| u.on);
        let missing = f.needs.iter().filter(|(tool, _)| self.host.find(tool).is_none()).map(|(_, package)| package.to_string()).collect();
        let used = used(&self.host, part).unwrap_or_else(|e| vec![format!("something that is not known, because {e}")]);
        Ok(PartSeen { part, enabled: on.enabled, active: on.active, missing, used })
    }

    /// Whoever asks for what there already is gets it: two people may press at once.
    pub fn turn(&self, part: Part, on: bool, by: &str) -> Result<PartSeen> {
        let _lock = self.lock()?;
        let f = facts(part);
        let Some(unit) = self.host.unit(f.unit).map_err(Fault::Failed)? else { return refused("this node does not have that part. Install the package of Oxhive again") };
        let seen = self.part(part)?;
        if on && seen.enabled && seen.active && self.answers(&f) || !on && !seen.enabled && !seen.active {
            return Ok(seen);
        }
        if !unit.settable {
            return refused(format!("somebody decided in a terminal of this node how {} starts, and that is not changed from here. \"systemctl status {}\" says how", f.unit, f.unit));
        }
        if on {
            self.turn_on(part, &f, seen, by)?;
        } else {
            self.turn_off(part, &f, seen, by)?;
        }
        self.part(part)
    }

    fn turn_on(&self, part: Part, f: &Facts, seen: PartSeen, by: &str) -> Result<()> {
        if !seen.missing.is_empty() {
            return refused(format!("this node lacks {}, which this part needs. As root in a terminal of the node: apt update && apt install {}", seen.missing.join(" and "), seen.missing.join(" ")));
        }
        self.tell(part, "turn on", by, None).map_err(failed)?;
        let since = now();
        let r = self.host.turn(f.unit, On { enabled: true, active: true }).and_then(|()| self.wait_for(f, since));
        let Err(why) = r else { return Ok(()) };
        // As it was. Somebody may have had it running, or starting with the node.
        let back = self.host.turn(f.unit, On { enabled: seen.enabled, active: seen.active });
        let why = format!("it did not start, so it was put back as it was. {}{}", why, back.err().map_or(String::new(), |e| format!(". And that did not go well: {e}")));
        self.too_late(part, "not turned on", by, &why);
        Err(Fault::Failed(why))
    }

    fn turn_off(&self, part: Part, f: &Facts, seen: PartSeen, by: &str) -> Result<()> {
        let free = || match used(&self.host, part).map_err(Fault::Failed)? {
            l if l.is_empty() => Ok(()),
            l => refused(format!("it is in use: {}", l.join(", "))),
        };
        free()?;
        self.tell(part, "turn off", by, None).map_err(failed)?;
        let stop = |unit: &str| self.host.ask("systemctl", &["stop", "--", unit]).map(drop).map_err(Fault::Failed);
        // Somebody may have made something between one look and the other. Once it is stopped, nobody can.
        let r = stop(f.unit).and_then(|()| free()).and_then(|()| self.host.turn(f.unit, On { enabled: false, active: false }).map_err(Fault::Failed));
        if let Err(e) = r {
            if let Err(e) = self.host.turn(f.unit, On { enabled: seen.enabled, active: seen.active }) {
                eprintln!("Warning: {} was not put back as it was: {e}", f.unit);
            }
            self.too_late(part, "not turned off", by, &e.to_string());
            return Err(e);
        }
        // It holds nothing without the other one, and the next start of the node does not bring it.
        if let Some(Err(e)) = f.with.map(stop) {
            eprintln!("Warning: {e}");
        }
        Ok(())
    }

    fn answers(&self, f: &Facts) -> bool {
        UnixStream::connect(self.host.at(f.socket)).is_ok()
    }

    /// That systemd started it does not say that it goes on running.
    fn wait_for(&self, f: &Facts, since: u64) -> std::result::Result<(), String> {
        let began = Instant::now();
        loop {
            if self.answers(f) && self.host.runs(f.unit) {
                return Ok(());
            }
            if began.elapsed() > TO_ANSWER {
                let said = self.host.ask("journalctl", &["-q", "--no-pager", "-o", "cat", "-n", "50", "--since", &format!("@{since}"), "-u", f.unit]).unwrap_or_default();
                return Err(match said.lines().rev().find_map(|l| l.trim().strip_prefix("Error: ")) {
                    Some(l) => format!("It said: {}", l.chars().take(400).collect::<String>()),
                    None => format!("It does not say why. \"journalctl -u {}\" in a terminal of the node tells more", f.unit),
                });
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn tell(&self, part: Part, what: &str, by: &str, why: Option<&str>) -> std::io::Result<()> {
        println!("{what}: {part:?} (asked by {by})");
        self.write_down(json!({ "at": now(), "what": what, "part": part, "by": by, "more": { "why": why } }))
    }

    fn too_late(&self, part: Part, what: &str, by: &str, why: &str) {
        if let Err(e) = self.tell(part, what, by, Some(why)) {
            eprintln!("Warning: {what} is not in the record of changes: {e}");
        }
    }
}
