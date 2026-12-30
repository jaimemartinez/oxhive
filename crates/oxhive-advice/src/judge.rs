//! What is worth telling a person. Each piece of advice has its figures, what it wins, what can go
//! wrong and what would be done. When the history does not support it, it says so and says when.

use crate::forecast::{Outlook, outlook};
use crate::history::{Day, Digest};
use crate::store::{Dismissal, State};
use crate::{DAY, GIB, bytes, date, plural};
use serde::Serialize;

/// Days that have to be known before calling a machine too large: the end of a quarter is in them.
const QUARTER: u32 = 95;
const FORGOTTEN: u32 = 60;
const OLD: u32 = 30;
/// Less space than this is not worth anybody's time.
const LITTLE: f64 = 5.0 * GIB;
/// Bytes per second. A forgotten machine still answers to its network.
const SILENT: f32 = 100.0;
/// What a processor may be asked for, of what it can give, after making a machine smaller.
const ROOM: f64 = 0.7;

#[derive(Clone, Debug, Default)]
pub struct Machine {
    pub id: u32,
    pub name: String,
    pub cores: u32,
    pub memory_mib: u64,
    pub status: String,
    pub template: bool,
    /// Cores and memory in MiB that wait for its next start.
    pub resizing: Option<(u32, u64)>,
    /// It starts with the node.
    pub autostart: bool,
    pub cards: usize,
    /// Of its disks, if they fill up.
    pub disk_gib: u64,
    /// In MiB, what its QEMU takes for the maps of its disks.
    pub maps: u64,
    /// `None` if it could not be read yet.
    pub digest: Option<Digest>,
    pub snapshots: Option<Vec<Snapshot>>,
    pub last_backup: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Snapshot {
    pub name: String,
    pub created: u64,
}

#[derive(Clone, Debug, Default)]
pub struct Location {
    /// `None` is the data folder.
    pub name: Option<String>,
    pub total: Option<u64>,
    pub free: Option<u64>,
    pub unused: Vec<Volume>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Volume {
    pub name: String,
    pub stored: u64,
    pub created: Option<u64>,
}

#[derive(Clone, Debug, Default)]
pub struct Facts {
    pub node: String,
    pub cores: u32,
    pub memory: u64,
    pub digest: Option<Digest>,
    pub machines: Vec<Machine>,
    pub locations: Vec<Location>,
    /// The ones that no machine has in its drive, with their size.
    pub isos: Vec<(String, u64)>,
}

/// What the page offers to do, always asking first. Nothing here is done by this module.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Action {
    Resize { vm: u32, name: String, cores: u32, to_cores: u32, memory_mib: u64, to_memory_mib: u64 },
    ShutDown { vm: u32, name: String },
    /// With a backup first, if it has none.
    Remove { vm: u32, name: String, last_backup: Option<u64> },
    DeleteSnapshots { vm: u32, name: String, snapshots: Vec<Snapshot> },
    DeleteVolumes { location: String, volumes: Vec<String> },
    DeleteIsos { names: Vec<String> },
    /// Nothing that can be done for them: where to look.
    Open { path: String, label: String },
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Advice {
    /// Always the same for the same thing.
    pub key: String,
    pub kind: &'static str,
    pub title: String,
    /// In one line.
    pub why: String,
    pub since: u64,
    pub wins: Option<String>,
    pub risk: Option<String>,
    pub figures: Vec<(String, String)>,
    pub action: Action,
    /// Something stops working if nobody does anything.
    pub needs: bool,
    /// What it frees, if it is worth money.
    #[serde(skip)]
    pub frees: Frees,
    #[serde(skip)]
    pub weight: f64,
    #[serde(skip)]
    pub measure: Vec<f64>,
    #[serde(skip)]
    pub ends: Option<u32>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Frees {
    pub memory: f64,
    pub space: f64,
}

/// Something that can run out.
#[derive(Clone, Debug, Serialize)]
pub struct Resource {
    pub key: String,
    pub name: String,
    pub unit: &'static str,
    pub level: f64,
    pub limit: f64,
    pub outlook: Outlook,
    pub text: String,
    /// The last weeks, from old to new: day and value.
    pub points: Vec<(u32, f64)>,
}

/// A question that cannot be answered yet.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Unknown {
    pub about: String,
    pub why: String,
    pub from: Option<u32>,
}

#[derive(Clone, Debug, Default)]
pub struct Verdict {
    pub advice: Vec<Advice>,
    pub dismissed: Vec<(String, Dismissal)>,
    pub resources: Vec<Resource>,
    pub unknown: Vec<Unknown>,
}

const fn round_up(v: u64, step: u64) -> u64 {
    v.div_ceil(step) * step
}

fn percent(v: f64) -> String {
    if v > 0.0 && v < 1.0 { "less than 1%".into() } else { format!("{v:.0}%") }
}

fn list(names: &[String]) -> String {
    match names {
        [a, b, c, rest @ ..] if !rest.is_empty() => format!("{a}, {b}, {c} and {} more", rest.len()),
        [first @ .., last] if !first.is_empty() => format!("{} and {last}", first.join(", ")),
        _ => names.join(""),
    }
}

struct Judge<'a> {
    f: &'a Facts,
    s: &'a mut State,
    now: u64,
    today: u32,
    out: Verdict,
    /// Memory promised to the machines that are on, of what the node has.
    promised: f64,
    promised_cores: f64,
}

pub fn judge(f: &Facts, s: &mut State, now: u64) -> Verdict {
    let on = |m: &&Machine| m.status != "stopped";
    let promised = f.machines.iter().filter(on).map(|m| (m.memory_mib << 20) as f64).sum::<f64>() / (f.memory.max(1) as f64);
    let promised_cores = f.machines.iter().filter(on).map(|m| f64::from(m.cores)).sum::<f64>() / f64::from(f.cores.max(1));
    let mut j = Judge { f, s, now, today: (now / DAY) as u32, out: Verdict::default(), promised, promised_cores };
    j.resources();
    for m in f.machines.iter().filter(|m| !m.template) {
        j.machine(m);
    }
    j.leftovers();
    j.finish()
}

impl Judge<'_> {
    fn say(&mut self, a: Advice) {
        let since = State::since(&mut self.s.said, &a.key, self.now);
        self.out.advice.push(Advice { since, ..a });
    }

    // ---- What will run out ----

    fn resources(&mut self) {
        let f = self.f;
        if let Some(d) = &f.digest {
            let of = |v: &dyn Fn(&Day) -> Option<f32>| d.days.iter().filter_map(|d| Some((d.day, f64::from(v(d)?)))).collect::<Vec<_>>();
            if let Some(total) = d.drive {
                let days = of(&|d| d.space);
                self.resource("drive", "Drive of the data folder".into(), "bytes", days, total as f64, "/storage");
            }
            // Some must be left for the node itself.
            self.resource("memory", "Memory of the node".into(), "bytes", of(&|d| Some(d.memory_top).filter(|m| *m > 0.0)), f.memory as f64 * 0.95, "");
            self.resource("cpu", "Processor of the node".into(), "percent", of(&|d| Some(d.cpu_top).filter(|c| *c > 0.0)), 90.0, "");
        }
        for l in &f.locations {
            let (Some(name), Some(total)) = (&l.name, l.total) else { continue };
            let days = self.s.places.get(name).into_iter().flatten().map(|(d, v)| (*d, *v as f64)).collect();
            self.resource(&format!("location:{name}"), format!("Storage location {name}"), "bytes", days, total as f64, "/storage");
        }
    }

    fn resource(&mut self, what: &str, name: String, unit: &'static str, days: Vec<(u32, f64)>, limit: f64, path: &str) {
        let drive = path == "/storage";
        let mut last: Vec<f64> = days.iter().filter(|d| d.0 <= self.today).rev().take(if drive { 1 } else { 7 }).map(|d| d.1).collect();
        last.sort_by(f64::total_cmp);
        let level = last.get(last.len() / 2).copied().unwrap_or(0.0);
        let key = format!("ends:{what}");
        let o = outlook(&days, level, limit, self.now, self.s.said.contains_key(&key));
        let amount = |v: f64| if unit == "bytes" { bytes(v.abs()) } else { format!("{:.1} points", v.abs()) };
        let pace = |weekly: f64, weeks: usize| {
            let still = weekly.abs() * 26.0 < limit * 0.01;
            if still { format!("It hardly changed over the last {weeks} weeks") } else { format!("It {} {} a week over the last {weeks} weeks", if weekly > 0.0 { "grew" } else { "went down" }, amount(weekly)) }
        };
        let jump = |j: Option<(f64, u32)>| j.map_or(String::new(), |(by, day)| format!(". A single change of {}{} around {} is not counted as growth", if by < 0.0 { "-" } else { "" }, amount(by), date(day)));
        let full = if drive { "is full" } else { "has no room left at its busiest hours" };
        let text = match &o {
            Outlook::Ends { low, .. } if *low <= self.today && level >= limit => format!("It already {full}"),
            Outlook::Ends { low, high, pace: p, .. } => {
                let when = high.map_or_else(|| format!("from {} on", date(*low)), |h| if h == *low { format!("around {}", date(h)) } else { format!("between {} and {}", date(*low), date(h)) });
                format!("{}{}. At that pace it {full} {when}", pace(p.weekly, p.weeks), jump(p.jump))
            }
            Outlook::Steady { until, pace: p } => format!("{}{}. It does not run out before {}", pace(p.weekly, p.weeks), jump(p.jump), date(*until)),
            Outlook::Unknown { from, why } => {
                self.out.unknown.push(Unknown { about: name.clone(), why: why.clone(), from: *from });
                format!("Not known yet: {why}{}", from.map_or(String::new(), |d| format!(". Known from {}", date(d))))
            }
        };
        if let Outlook::Ends { low, mid, high, .. } = &o {
            let left = mid.saturating_sub(self.today);
            let mut figures = vec![
                ("Used".into(), format!("{} of {}", if unit == "bytes" { bytes(level) } else { percent(level) }, if unit == "bytes" { bytes(limit) } else { percent(limit) })),
                ("Runs out".into(), if level >= limit { "Now".into() } else { format!("{} to {}", date(*low), high.map_or("later".into(), date)) }),
            ];
            if what == "drive" && let Some(g) = self.growers() {
                figures.push(("Grew the most in 4 weeks".into(), g));
            }
            let action = match what {
                "memory" | "cpu" => Action::Open { path: "/advice/what-if".into(), label: "Try what would help".into() },
                _ => Action::Open { path: path.into(), label: "See the storage".into() },
            };
            self.say(Advice {
                title: if level >= limit { format!("{name}: {}", if drive { "full" } else { "no room left" }) } else { format!("{name}: runs out in about {}", plural(left as usize, "day")) },
                risk: Some(if drive { "When a drive is full, the machines that write to it are paused until there is room." } else { "The machines get slower, and new ones do not fit." }.into()),
                needs: left <= 60, ends: Some(*mid), weight: 1000.0 - f64::from(left),
                ..self.about(key.clone(), "ends", text.clone(), figures, action)
            });
        }
        let points = days.iter().rev().filter(|d| d.0 <= self.today).step_by(7).take(27).copied().collect::<Vec<_>>().into_iter().rev().collect();
        self.out.resources.push(Resource { key: what.into(), name, unit, level, limit, outlook: o, text, points });
    }

    fn growers(&self) -> Option<String> {
        let mut all: Vec<(f64, &str)> = self.f.machines.iter().filter_map(|m| {
            let of = |old: bool| m.digest.as_ref()?.days.iter().rev().filter(|d| !old || d.day + 28 <= self.today).find_map(|d| d.space);
            Some((f64::from(of(false)?) - f64::from(of(true)?), m.name.as_str()))
        }).filter(|g| g.0 > GIB).collect();
        all.sort_by(|a, b| b.0.total_cmp(&a.0));
        (!all.is_empty()).then(|| all.iter().take(3).map(|(by, name)| format!("{name} {}", bytes(*by))).collect::<Vec<_>>().join(", "))
    }

    fn about(&self, key: String, kind: &'static str, why: String, figures: Vec<(String, String)>, action: Action) -> Advice {
        Advice { key, kind, title: String::new(), why, since: self.now, wins: None, risk: None, figures, action, needs: false, frees: Frees::default(), weight: 0.0, measure: vec![], ends: None }
    }

    // ---- Machines ----

    fn machine(&mut self, m: &Machine) {
        self.snapshots(m);
        if let Some((cores, memory)) = m.resizing {
            self.say(Advice {
                title: format!("The new size of {} waits for its next start", m.name), weight: 50.0, measure: vec![f64::from(cores), memory as f64],
                risk: Some("Restarting it from inside is not enough.".into()),
                ..self.about(format!("waits:{}", m.id), "waits", "It changes when it is restarted from here, or shut down and started. Until then it goes on as it was".into(), vec![
                    ("Now".into(), format!("{}, {}", plural(m.cores as usize, "core"), bytes((m.memory_mib << 20) as f64))),
                    ("From its next start".into(), format!("{}, {}", plural(cores as usize, "core"), bytes((memory << 20) as f64))),
                ], Action::Open { path: format!("/vm/{}", m.id), label: "Look at the machine".into() })
            });
        }
        let Some(d) = &m.digest else { return };
        if m.status == "stopped" {
            self.off(m, d);
        } else if !self.silent(m, d) && m.resizing.is_none() && !self.small(m, d) {
            self.large(m, d);
        }
    }

    fn off(&mut self, m: &Machine, d: &Digest) {
        // It never was on here, or it was before it came: then only since we look.
        let since = d.last().unwrap_or_else(|| (State::since(&mut self.s.first, &format!("off:{}:{}", m.id, m.name), self.now) / DAY) as u32);
        let days = self.today.saturating_sub(since);
        // One that starts with the node is meant to be used.
        if days < FORGOTTEN || m.autostart {
            return;
        }
        let space = d.space();
        let backup = m.last_backup.map_or("None".into(), |t| date((t / DAY) as u32));
        let figures = vec![
            (if d.last().is_some() { "Last used" } else { "Not used since at least" }.into(), date(since)),
            ("Its disks take".into(), space.map_or(format!("Not known, at most {} GiB", m.disk_gib), bytes)),
            ("Last backup".into(), backup),
        ];
        let action = Action::Remove { vm: m.id, name: m.name.clone(), last_backup: m.last_backup };
        self.say(Advice {
            title: format!("{} has been off for {}", m.name, plural(days as usize, "day")),
            wins: space.map(|s| format!("{} of space", bytes(s))),
            risk: Some("Somebody may still want what is in it. Ask before, and keep a backup.".into()),
            weight: self.space_weight(space.unwrap_or(0.0)).max(1.0), measure: vec![space.unwrap_or(0.0)],
            frees: Frees { memory: 0.0, space: space.unwrap_or(0.0) },
            ..self.about(format!("off:{}", m.id), "forgotten", format!("Nobody has started it since {}", date(since)), figures, action)
        });
    }

    /// On, but nobody talks with it and it does nothing.
    fn silent(&mut self, m: &Machine, d: &Digest) -> bool {
        let last: Vec<&Day> = d.days.iter().filter(|d| d.day + FORGOTTEN > self.today && d.hours > 0.0).collect();
        let known = last.iter().filter(|d| d.sent.is_some()).count() as u32;
        if m.cards == 0 || known < FORGOTTEN * 3 / 4 || last.iter().any(|d| d.sent.is_some_and(|s| s > SILENT) || d.cpu > 5.0 || d.cpu_top > 10.0) {
            return false;
        }
        let sent = last.iter().filter_map(|d| d.sent).fold(0.0, f32::max);
        let cpu = last.iter().map(|d| d.cpu).fold(0.0, f32::max);
        let memory = last.last().map_or(0.0, |d| f64::from(d.memory));
        self.say(Advice {
            title: format!("{} is on, but nobody uses it", m.name),
            wins: Some(format!("{} of memory", bytes(memory))),
            risk: Some("It may do something that does not go through the network. Shutting it down can be undone.".into()),
            weight: self.memory_weight((m.memory_mib << 20) as f64).max(2.0), measure: vec![1.0], frees: Frees { memory: (m.memory_mib << 20) as f64, space: 0.0 },
            ..self.about(format!("silent:{}", m.id), "forgotten", format!("In {FORGOTTEN} days it sent next to nothing and its processor rested"), vec![
                ("Sent on its busiest day".into(), format!("{} a second", bytes(sent.into()))),
                ("Processor on its busiest day".into(), percent(cpu.into())),
                ("Days looked at".into(), last.len().to_string()),
            ], Action::ShutDown { vm: m.id, name: m.name.clone() })
        });
        true
    }

    fn small(&mut self, m: &Machine, d: &Digest) -> bool {
        let days = d.cpu_days().filter(|d| d.day + 28 > self.today).count();
        let enough = if self.s.said.contains_key(&format!("small:{}", m.id)) { 0.03 } else { 0.05 };
        if days < 14 || d.busy < enough || d.busy_days < 5 {
            return false;
        }
        let stuck = d.pegged > 0.95;
        let to = (m.cores * 2).min(self.f.cores).max(m.cores);
        let figures = vec![
            ("With its processor above 90%".into(), format!("{} of the time, on {}", percent(f64::from(d.busy) * 100.0), plural(d.busy_days as usize, "day"))),
            ("Cores".into(), m.cores.to_string()),
        ];
        let resize = Action::Resize { vm: m.id, name: m.name.clone(), cores: m.cores, to_cores: to, memory_mib: m.memory_mib, to_memory_mib: m.memory_mib };
        let look = Action::Open { path: format!("/vm/{}", m.id), label: "Look at the machine".into() };
        let (title, why, risk) = if stuck {
            (format!("{} uses all its processor without a rest", m.name), "In four weeks it hardly ever went below 98%: it is either always calculating or something in it is stuck", "More cores do not help a program that is stuck.")
        } else {
            (format!("{} is short of processor", m.name), "In the last four weeks it often had no processor left for half an hour or more", "More cores do not help a program that only uses one.")
        };
        self.say(Advice {
            title, needs: !stuck, risk: Some(risk.into()), weight: 500.0 + 100.0 * f64::from(d.busy), measure: vec![f64::from(d.busy), f64::from(m.cores)],
            ..self.about(format!("small:{}", m.id), "small", why.into(), figures, if stuck || to == m.cores { look } else { resize })
        });
        true
    }

    fn large(&mut self, m: &Machine, d: &Digest) {
        let cpu: Vec<&Day> = d.cpu_days().collect();
        let first = |days: &[&Day]| days.first().map_or(self.today, |d| d.day);
        let all: Vec<&Day> = d.days.iter().filter(|d| d.memory_high > 0.0).collect();
        let seen = |days: &[&Day]| self.today.saturating_sub(first(days)) >= QUARTER && days.len() as u32 >= QUARTER * 2 / 3;
        if !seen(&all) || !seen(&cpu) {
            if m.cores >= 4 || m.memory_mib >= 4096 {
                let from = first(&cpu).max(first(&all)) + QUARTER;
                self.out.unknown.push(Unknown { about: m.name.clone(), why: format!("it takes {QUARTER} days with it on to know whether it is too large"), from: Some(from.max(self.today + 1)) });
            }
            return;
        }
        let said = self.s.said.contains_key(&format!("large:{}", m.id));
        let top = cpu.iter().max_by(|a, b| a.cpu_need.total_cmp(&b.cpu_need)).unwrap();
        // Smaller today and short next year would be bad advice.
        let (more_cpu, more_memory) = (d.growth(|d| if d.cpu_need > 0.0 { d.cpu } else { 0.0 }), d.growth(|d| d.memory));
        let wanted = ((f64::from(top.cpu_need) * more_cpu / 100.0 * f64::from(m.cores) / ROOM).ceil() as u32).max(1);
        // Half at least, or it is not worth stopping it.
        let to_cores = if wanted * 2 <= m.cores + u32::from(said) && m.cores >= wanted + 2 { wanted } else { m.cores };
        let high = all.iter().max_by(|a, b| a.memory_high.total_cmp(&b.memory_high)).unwrap();
        let wanted = round_up((f64::from(high.memory_high) * 1.25 * more_memory) as u64 >> 20, 512);
        let to_memory = if wanted * if said { 8 } else { 10 } <= m.memory_mib * 6 && m.memory_mib >= wanted + 1024 { wanted } else { m.memory_mib };
        if (to_cores, to_memory) == (m.cores, m.memory_mib) {
            return;
        }
        let (cores, memory) = (m.cores - to_cores, ((m.memory_mib - to_memory) << 20) as f64);
        let weight = self.memory_weight(memory) + 10.0 * f64::from(cores) / f64::from(self.f.cores.max(1)) * (self.promised_cores / 4.0).min(1.0);
        let (mut wins, mut figures) = (vec![], vec![]);
        if cores > 0 {
            wins.push(plural(cores as usize, "core"));
            figures.push(("Its busiest ten minutes".into(), format!("At most {} of {}, on {}", percent(top.cpu_need.into()), plural(m.cores as usize, "core"), date(top.day))));
        }
        if memory > 0.0 {
            wins.push(format!("{} of memory", bytes(memory)));
            figures.push(("The most memory it ever took".into(), format!("{} of {}, on {}", bytes(high.memory_high.into()), bytes((m.memory_mib << 20) as f64), date(high.day))));
        }
        let span = self.today - first(&all);
        figures.push(("History looked at".into(), format!("{}, all its peaks included", plural(span as usize, "day"))));
        if more_cpu.max(more_memory) > 1.1 {
            figures.push(("It grows".into(), "What it would grow in another year is counted".into()));
        }
        let year = if span < 360 { " What it only does once a year may not be in its history yet." } else { "" };
        self.say(Advice {
            title: format!("{} is larger than it needs", m.name),
            wins: Some(format!("{} that others can have", wins.join(" and "))),
            risk: Some(format!("It has to be shut down to change it, and it can be undone.{year}")),
            weight, measure: vec![f64::from(cores), memory / GIB], frees: Frees { memory, space: 0.0 },
            ..self.about(format!("large:{}", m.id), "large", format!("In {} it never came close to what it has", plural(span as usize, "day")), figures,
                Action::Resize { vm: m.id, name: m.name.clone(), cores: m.cores, to_cores, memory_mib: m.memory_mib, to_memory_mib: to_memory })
        });
    }

    fn snapshots(&mut self, m: &Machine) {
        let old: Vec<Snapshot> = m.snapshots.iter().flatten().filter(|s| (s.created / DAY) as u32 + OLD <= self.today).cloned().collect();
        let Some(oldest) = old.iter().map(|s| (s.created / DAY) as u32).min() else { return };
        let days = m.digest.as_ref().map_or(&[][..], |d| &d.days);
        let then = days.iter().find(|d| d.day >= oldest && d.space.is_some()).filter(|d| d.day <= oldest + 7).and_then(|d| d.space);
        let now = m.digest.as_ref().and_then(Digest::space);
        // What was not there before the oldest one: what was written again, or for the first time.
        let held = then.zip(now).map(|(then, now)| (now - f64::from(then)).max(0.0));
        let names: Vec<String> = old.iter().map(|s| s.name.clone()).collect();
        let figures = vec![
            ("Snapshots".into(), list(&names)),
            ("The oldest".into(), date(oldest)),
            ("Its disks grew since then".into(), held.map_or("Not known".into(), bytes)),
        ];
        let action = Action::DeleteSnapshots { vm: m.id, name: m.name.clone(), snapshots: old.clone() };
        self.say(Advice {
            title: format!("{} keeps {} of more than {OLD} days", m.name, plural(old.len(), "old snapshot")),
            wins: held.filter(|h| *h > GIB).map(|h| format!("Up to {} for the disks of the machine to use again", bytes(h))),
            risk: Some("The machine cannot go back to that point any more. Its disks stay as they are now.".into()),
            weight: self.space_weight(held.unwrap_or(0.0)).max(0.5), measure: vec![old.len() as f64, held.unwrap_or(0.0) / LITTLE],
            ..self.about(format!("snapshots:{}", m.id), "snapshots", "A snapshot is a way back for some days. It is not a backup, and every change since then takes space".into(), figures, action)
        });
    }

    // ---- What no machine has ----

    fn leftovers(&mut self) {
        let f = self.f;
        for l in &f.locations {
            let Some(name) = &l.name else { continue };
            let old: Vec<&Volume> = l.unused.iter().filter(|v| {
                let first = State::since(&mut self.s.first, &format!("volume:{name}:{}", v.name), self.now);
                self.now.saturating_sub(v.created.unwrap_or(first).min(first)) / DAY >= u64::from(OLD)
            }).collect();
            let stored = old.iter().map(|v| v.stored).sum::<u64>() as f64;
            if old.is_empty() {
                continue;
            }
            let names: Vec<String> = old.iter().map(|v| v.name.clone()).collect();
            self.say(Advice {
                title: format!("{} without a machine in {name}", plural(old.len(), "volume")),
                wins: Some(format!("{} of space", bytes(stored))),
                risk: Some("They may be the only copy of the disk of a machine that is not here. This cannot be undone.".into()),
                weight: self.space_weight(stored).max(0.5), measure: vec![old.len() as f64], frees: Frees { memory: 0.0, space: stored },
                ..self.about(format!("volumes:{name}"), "unused", format!("No machine of this node has used them for {OLD} days or more"), vec![("Volumes".into(), list(&names)), ("They take".into(), bytes(stored))],
                    Action::DeleteVolumes { location: name.clone(), volumes: names.clone() })
            });
        }
        let isos: Vec<&(String, u64)> = f.isos.iter().filter(|i| (self.now - State::since(&mut self.s.first, &format!("iso:{}", i.0), self.now)) / DAY >= u64::from(OLD)).collect();
        let size = isos.iter().map(|i| i.1).sum::<u64>() as f64;
        if size >= LITTLE {
            let names: Vec<String> = isos.iter().map(|i| i.0.clone()).collect();
            self.say(Advice {
                title: format!("{} that no machine has used for {OLD} days", plural(isos.len(), "ISO image")),
                wins: Some(format!("{} of space", bytes(size))), risk: Some("To install from them again, they have to be uploaded again.".into()),
                weight: self.space_weight(size), measure: vec![size], frees: Frees { memory: 0.0, space: size },
                ..self.about("isos".into(), "unused", "They are only needed to install a system".into(), vec![("Images".into(), list(&names)), ("They take".into(), bytes(size))], Action::DeleteIsos { names })
            });
        }
    }

    // ---- What matters most ----

    /// Percent of the drive that it frees, and more when there is little left.
    fn space_weight(&self, space: f64) -> f64 {
        let Some((d, total)) = self.f.digest.as_ref().and_then(|d| Some((d, d.drive? as f64))) else { return space / LITTLE };
        let used = d.space().unwrap_or(0.0) / total.max(1.0);
        100.0 * space / total.max(1.0) * (0.25 + used)
    }

    fn memory_weight(&self, memory: f64) -> f64 {
        100.0 * memory / self.f.memory.max(1) as f64 * self.promised.min(1.0)
    }

    fn finish(mut self) -> Verdict {
        let (s, now) = (self.s, self.now);
        // The rest would only take the place of what matters.
        self.out.advice.retain(|a| a.weight >= 0.5);
        self.out.advice.retain(|a| {
            let Some(d) = s.dismissed.get_mut(&a.key) else { return true };
            d.seen = now;
            if d.outdated(&a.measure, a.ends, now) {
                s.dismissed.remove(&a.key);
                return true;
            }
            false
        });
        self.out.advice.sort_by(|a, b| b.weight.total_cmp(&a.weight).then_with(|| a.key.cmp(&b.key)));
        self.out.dismissed = s.dismissed.iter().map(|(k, d)| (k.clone(), d.clone())).collect();
        self.out.unknown.sort_by_key(|u| u.from.unwrap_or(u32::MAX));
        s.forget(now);
        self.out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TODAY: u32 = 20_800;
    const NOW: u64 = TODAY as u64 * DAY + 3600;

    fn days(n: u32, f: impl Fn(u32, &mut Day)) -> Option<Digest> {
        let one = |day| {
            let mut d = Day { day, hours: 24.0, cpu: 5.0, cpu_top: 8.0, cpu_need: 12.0, memory: 2e9, memory_top: 2e9, memory_high: 2e9, space: Some(20e9), sent: Some(5000.0) };
            f(day, &mut d);
            d
        };
        Some(Digest { days: (TODAY - n..=TODAY).map(one).collect(), on: 1.0, ..Default::default() })
    }
    fn machine(digest: Option<Digest>) -> Machine {
        Machine { id: 100, name: "web".into(), cores: 8, memory_mib: 16384, status: "running".into(), cards: 1, disk_gib: 100, digest, snapshots: Some(vec![]), ..Default::default() }
    }
    fn facts(m: Machine) -> Facts {
        let digest = Digest { drive: Some(1 << 40), ..days(100, |_, d| (d.memory_top, d.cpu_top, d.space) = (20e9, 20.0, Some(300e9))).unwrap() };
        Facts { node: "hive".into(), cores: 16, memory: 64 << 30, digest: Some(digest), machines: vec![m], ..Default::default() }
    }
    fn keys(v: &Verdict) -> Vec<&str> {
        v.advice.iter().map(|a| a.key.as_str()).collect()
    }

    #[test]
    fn too_large_with_its_peaks_counted() {
        let mut s = State::default();
        let v = judge(&facts(machine(days(200, |_, _| {}))), &mut s, NOW);
        assert_eq!(keys(&v), ["large:100"]);
        let Action::Resize { to_cores, to_memory_mib, .. } = v.advice[0].action else { panic!() };
        assert_eq!((to_cores, to_memory_mib), (2, 2560));
        // One day of closing in the whole history is enough to leave the processor alone.
        let v = judge(&facts(machine(days(200, |d, x| if d == TODAY - 150 { x.cpu_need = 90.0 }))), &mut s, NOW);
        assert!(matches!(v.advice[0].action, Action::Resize { cores: 8, to_cores: 8, .. }));
        let v = judge(&facts(machine(days(200, |d, x| if d == TODAY - 150 { (x.cpu_need, x.memory_high) = (90.0, 15e9) }))), &mut s, NOW);
        assert!(keys(&v).is_empty());
    }

    #[test]
    fn what_waits_for_its_next_start_is_not_advised_again() {
        let m = Machine { resizing: Some((2, 2048)), ..machine(days(200, |_, _| {})) };
        assert_eq!(keys(&judge(&facts(m), &mut State::default(), NOW)), ["waits:100"]);
    }

    #[test]
    fn a_short_history_says_when_there_will_be_an_answer() {
        let v = judge(&facts(machine(days(12, |_, _| {}))), &mut State::default(), NOW);
        assert!(keys(&v).is_empty());
        assert_eq!(v.unknown.iter().map(|u| (u.about.as_str(), u.from)).collect::<Vec<_>>(), [("web", Some(TODAY - 12 + QUARTER))]);
    }

    #[test]
    fn too_small_stuck_and_silent() {
        let small = |busy, pegged| {
            let d = Digest { busy, busy_days: 20, pegged, ..days(200, |_, x| x.cpu_need = 100.0).unwrap() };
            judge(&facts(machine(Some(d))), &mut State::default(), NOW)
        };
        let v = small(0.2, 0.05);
        assert!(v.advice[0].needs && matches!(v.advice[0].action, Action::Resize { cores: 8, to_cores: 16, .. }), "{:?}", v.advice);
        assert!(matches!(small(1.0, 0.99).advice[0].action, Action::Open { .. }));
        assert_ne!(keys(&small(0.01, 0.0)), ["small:100"]);

        let quiet = |sent: Option<f32>| judge(&facts(machine(days(100, |_, x| (x.sent, x.cpu, x.cpu_top) = (sent, 1.0, 1.0)))), &mut State::default(), NOW);
        assert_eq!(keys(&quiet(Some(20.0))), ["silent:100"]);
        // Without anybody to count it, nobody knows.
        assert_ne!(keys(&quiet(None)), ["silent:100"]);
        assert_ne!(keys(&quiet(Some(500.0))), ["silent:100"]);
    }

    #[test]
    fn off_for_months() {
        let mut d = days(200, |_, _| {}).unwrap();
        d.days.retain(|d| d.day <= TODAY - 90);
        let off = |d: Digest, autostart| facts(Machine { status: "stopped".into(), autostart, ..machine(Some(d)) });
        let v = judge(&off(d.clone(), false), &mut State::default(), NOW);
        assert_eq!((keys(&v), v.advice[0].title.as_str()), (vec!["off:100"], "web has been off for 90 days"));
        assert!(keys(&judge(&off(d, true), &mut State::default(), NOW)).is_empty());
        // It came from another node without history: it counts from when it was first seen.
        let mut s = State::default();
        for n in 0..60 {
            assert!(keys(&judge(&off(Digest::default(), false), &mut s, NOW + n * DAY)).is_empty());
        }
        assert_eq!(keys(&judge(&off(Digest::default(), false), &mut s, NOW + 60 * DAY)), ["off:100"]);
    }

    #[test]
    fn snapshots_volumes_and_images() {
        let at = |day: u32| u64::from(day) * DAY;
        let mut f = facts(Machine { cores: 2, memory_mib: 2048, ..machine(days(200, |d, x| x.space = Some(20e9 + (d - (TODAY - 200)) as f32 * 1e8))) });
        f.machines[0].snapshots = Some(vec![Snapshot { name: "before".into(), created: at(TODAY - 100) }, Snapshot { name: "new".into(), created: at(TODAY - 2) }]);
        f.locations = vec![Location { name: Some("tank".into()), unused: vec![Volume { name: "v1".into(), stored: 50 << 30, created: Some(at(TODAY - 40)) }, Volume { name: "v2".into(), stored: 1, created: Some(at(TODAY - 4)) }], ..Default::default() }];
        f.isos = vec![("a.iso".into(), 20 << 30)];
        let mut s = State::default();
        let v = judge(&f, &mut s, NOW);
        assert_eq!(keys(&v), ["volumes:tank", "snapshots:100"]);
        assert!(matches!(&v.advice[1].action, Action::DeleteSnapshots { snapshots, .. } if snapshots.len() == 1));
        assert_eq!(v.advice[1].wins.as_deref(), Some("Up to 9.3 GiB for the disks of the machine to use again"));
        assert!(matches!(&v.advice[0].action, Action::DeleteVolumes { volumes, .. } if volumes == &["v1"]));
        // An image has no date: a month has to go by with us looking.
        s.first.get_mut("iso:a.iso").unwrap().since -= 31 * DAY;
        assert!(keys(&judge(&f, &mut s, NOW)).contains(&"isos"));
    }

    #[test]
    fn a_drive_that_fills_goes_first_and_what_is_put_away_stays_away() {
        let mut f = facts(machine(days(200, |_, _| {})));
        f.digest.as_mut().unwrap().days.iter_mut().for_each(|d| d.space = Some(1e12 - (TODAY - d.day) as f32 * 3e9));
        let mut s = State::default();
        let v = judge(&f, &mut s, NOW);
        assert_eq!(keys(&v), ["ends:drive", "large:100"]);
        assert!(v.advice[0].needs && v.resources.len() == 3);
        let a = &v.advice[1];
        s.dismissed.insert(a.key.clone(), Dismissal { at: NOW, by: "ana".into(), reason: String::new(), title: a.title.clone(), measure: a.measure.clone(), ends: a.ends, seen: NOW });
        assert_eq!(keys(&judge(&f, &mut s, NOW + DAY)), ["ends:drive"]);
        // It was given twice as much since then.
        f.machines[0].memory_mib *= 2;
        assert_eq!(keys(&judge(&f, &mut s, NOW + DAY)), ["ends:drive", "large:100"]);
        assert!(s.dismissed.is_empty());
    }
}
