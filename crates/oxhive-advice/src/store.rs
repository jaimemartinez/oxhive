//! What must be remembered: what a person decided, and what nobody else keeps.

use crate::{DAY, write_private};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// Only what a person gave: what is missing is said to be missing, and nothing takes its place.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Prices {
    /// As it is written after the number: `EUR`.
    pub currency: String,
    pub energy_kwh: Option<f64>,
    /// What the node cost, and over how many years.
    pub hardware: Option<f64>,
    pub years: Option<f64>,
    /// Power of the node at rest and with all its cores busy, for when it cannot measure it.
    pub idle_watts: Option<f64>,
    pub busy_watts: Option<f64>,
    /// Of what the disks take, each month.
    pub space_tib: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Group {
    pub name: String,
    /// Names of machines, where `*` is anything. The first group that matches counts.
    pub machines: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub prices: Prices,
    pub groups: Vec<Group>,
    /// A summary each Monday through the channels of the alerts.
    pub weekly: bool,
}

pub fn matches(pattern: &str, name: &str) -> bool {
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or("");
    let Some(mut rest) = name.strip_prefix(first) else { return false };
    let parts: Vec<&str> = parts.collect();
    let Some((last, middle)) = parts.split_last() else { return rest.is_empty() };
    for p in middle {
        let Some(at) = rest.find(p) else { return false };
        rest = &rest[at + p.len()..];
    }
    rest.ends_with(last)
}

impl Settings {
    pub fn check(&self) -> Result<(), String> {
        let p = &self.prices;
        let named = |s: &str, most: usize| s.chars().count() <= most && !s.chars().any(char::is_control);
        for (what, v, most) in [
            ("The price of the energy", p.energy_kwh, 1e6), ("The price of the node", p.hardware, 1e12), ("The power at rest", p.idle_watts, 1e6),
            ("The power with all its cores busy", p.busy_watts, 1e6), ("The price of the space", p.space_tib, 1e9),
        ] {
            if v.is_some_and(|v| !(0.0..=most).contains(&v)) {
                return Err(format!("{what} is not a sensible number"));
            }
        }
        if p.years.is_some_and(|y| !(0.5..=50.0).contains(&y)) {
            return Err("The years of the node go from half a year to 50".into());
        }
        if p.hardware.is_some() != p.years.is_some() {
            return Err("The price of the node and its years go together".into());
        }
        if p.idle_watts.is_some() != p.busy_watts.is_some() || p.idle_watts.zip(p.busy_watts).is_some_and(|(i, b)| b < i) {
            return Err("Give the power at rest and with all its cores busy, which cannot be lower".into());
        }
        let any = p.energy_kwh.is_some() || p.hardware.is_some() || p.space_tib.is_some();
        if !named(&p.currency, 8) || (any && p.currency.trim().is_empty()) {
            return Err("Say the currency, in at most 8 letters".into());
        }
        if self.groups.len() > 100 {
            return Err("At most 100 groups".into());
        }
        for (i, g) in self.groups.iter().enumerate() {
            if g.name.trim().is_empty() || !named(&g.name, 40) || self.groups[..i].iter().any(|o| o.name == g.name) {
                return Err("Each group needs a name of its own, of at most 40 letters".into());
            }
            if g.machines.is_empty() || g.machines.len() > 200 || g.machines.iter().any(|m| m.is_empty() || !named(m, 63)) {
                return Err(format!("The group {} needs names of machines, like web-*", g.name));
            }
        }
        Ok(())
    }

    pub fn group_of(&self, name: &str) -> Option<&str> {
        self.groups.iter().find(|g| g.machines.iter().any(|m| matches(m, name))).map(|g| g.name.as_str())
    }
}

/// Why something is not shown, until what it was about changes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Dismissal {
    pub at: u64,
    pub by: String,
    pub reason: String,
    pub title: String,
    /// The figures it had then. The larger, the worse.
    pub measure: Vec<f64>,
    /// The day it was to happen, if it was about one.
    pub ends: Option<u32>,
    /// Last time that it was still true.
    pub seen: u64,
}

impl Dismissal {
    /// A quarter worse, a quarter sooner, or already close when it was far away.
    pub fn outdated(&self, measure: &[f64], ends: Option<u32>, now: u64) -> bool {
        let (then, today) = ((self.at / DAY) as u32, (now / DAY) as u32);
        let sooner = self.ends.zip(ends).is_some_and(|(old, new)| {
            let left = old.saturating_sub(then);
            f64::from(new) < f64::from(old) - 0.25 * f64::from(left) || (left > 14 && new.saturating_sub(today) <= 14)
        });
        sooner || measure.len() != self.measure.len() || measure.iter().zip(&self.measure).any(|(n, o)| *n > o * 1.25 + 1e-9)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Said {
    pub since: u64,
    pub last: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Size {
    pub cores: u32,
    /// 0 if it has been like that since we know it.
    pub since: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    /// Whatever has no date of its own: when it was first seen so.
    pub first: BTreeMap<String, Said>,
    pub said: BTreeMap<String, Said>,
    pub dismissed: BTreeMap<String, Dismissal>,
    /// Cores of each machine. What it used before is about another number of them.
    pub sizes: BTreeMap<u32, Size>,
    /// Bytes used in each storage location, by day: the node only keeps the drive of its data folder.
    pub places: BTreeMap<String, Vec<(u32, u64)>>,
    /// Watts measured by the node: sum and number of looks, by day.
    pub watts: BTreeMap<u32, (f64, u32)>,
    /// Last week whose summary was given to the alerts.
    pub told: Option<u32>,
}

/// Something may be missing from one look without having ended.
const GRACE: u64 = 3 * DAY;
const KEEP_DISMISSED: u64 = 30 * DAY;

impl State {
    /// Since when `key` is so.
    pub fn since(map: &mut BTreeMap<String, Said>, key: &str, now: u64) -> u64 {
        let s = map.entry(key.into()).or_insert(Said { since: now, last: now });
        // A clock that went back must not leave it in the future.
        s.since = s.since.min(now);
        s.last = now;
        s.since
    }

    pub fn forget(&mut self, now: u64) {
        for map in [&mut self.first, &mut self.said] {
            map.retain(|_, s| s.last + GRACE > now);
        }
        self.dismissed.retain(|_, d| d.seen + KEEP_DISMISSED > now);
        let old = ((now / DAY) as u32).saturating_sub(400);
        self.places.values_mut().for_each(|p| p.retain(|(d, _)| *d > old));
        self.places.retain(|_, p| !p.is_empty());
        self.watts.retain(|d, _| *d > old);
    }

    /// Cores since when, for the ones there are. Others lose their line, because a number may be used again.
    pub fn sized(&mut self, machines: &[(u32, u32)], now: u64) {
        self.sizes.retain(|id, _| machines.iter().any(|m| m.0 == *id));
        for (id, cores) in machines {
            let s = self.sizes.entry(*id).or_insert(Size { cores: *cores, since: 0 });
            if s.cores != *cores {
                *s = Size { cores: *cores, since: now };
            }
        }
    }

    pub fn place(&mut self, name: &str, used: u64, now: u64) {
        let (day, v) = ((now / DAY) as u32, self.places.entry(name.into()).or_default());
        v.retain(|(d, _)| *d < day);
        v.push((day, used));
    }
}

pub struct Files {
    pub settings: PathBuf,
    pub state: PathBuf,
}

impl Files {
    /// What cannot be read is set aside, and it is said.
    pub fn load(&self, now: u64) -> (Settings, State, Vec<String>) {
        let mut notes = vec![];
        let settings = read(&self.settings, "prices and groups", now, &mut notes);
        let state = read(&self.state, "record of what was said and put away", now, &mut notes);
        (settings, state, notes)
    }

    pub fn save(path: &std::path::Path, what: &impl Serialize) -> Result<()> {
        write_private(path, &serde_json::to_vec(what)?)
    }
}

fn read<T: Default + for<'a> Deserialize<'a>>(path: &std::path::Path, what: &str, now: u64, notes: &mut Vec<String>) -> T {
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return T::default(),
        Err(e) => {
            notes.push(format!("The {what} cannot be read: {e}"));
            return T::default();
        }
    };
    serde_json::from_slice(&bytes).unwrap_or_else(|e| {
        let aside = path.with_extension(format!("damaged-{now}"));
        let kept = if std::fs::rename(path, &aside).is_ok() { ", and the old file was set aside" } else { "" };
        notes.push(format!("The {what} was damaged ({e}). It starts again{kept}"));
        T::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_prices() {
        for (p, n, yes) in [("web-*", "web-01", true), ("web-*", "db", false), ("db", "db", true), ("db", "db2", false), ("*", "x", true), ("*-a*b", "x-a-b", true), ("a*a", "a", false), ("**", "", true)] {
            assert_eq!(matches(p, n), yes, "{p} {n}");
        }
        let with = |t: &str| serde_json::from_str::<Settings>(t).unwrap().check();
        with("{}").unwrap();
        with(r#"{"prices":{"currency":"EUR","energy_kwh":0.2,"hardware":4000,"years":5,"idle_watts":80,"busy_watts":250,"space_tib":10}}"#).unwrap();
        for bad in [
            r#"{"prices":{"energy_kwh":0.2}}"#, r#"{"prices":{"currency":"EUR","energy_kwh":-1}}"#, r#"{"prices":{"currency":"EUR","hardware":1}}"#, r#"{"prices":{"idle_watts":9,"busy_watts":3}}"#,
            r#"{"groups":[{"name":"","machines":["a"]}]}"#, r#"{"groups":[{"name":"a","machines":[]}]}"#, r#"{"groups":[{"name":"a","machines":["a"]},{"name":"a","machines":["b"]}]}"#,
        ] {
            assert!(with(bad).is_err(), "{bad}");
        }
        assert!(serde_json::from_str::<Settings>(r#"{"price":{}}"#).is_err());
    }

    #[test]
    fn what_was_put_away_comes_back_only_if_it_changed() {
        let day = |d: u32| u64::from(d) * DAY;
        let d = Dismissal { at: day(100), by: "ana".into(), reason: String::new(), title: String::new(), measure: vec![4.0, 0.0], ends: None, seen: day(100) };
        assert!(!d.outdated(&[4.9, 0.0], None, day(300)) && !d.outdated(&[1.0, 0.0], None, day(300)));
        assert!(d.outdated(&[5.1, 0.0], None, day(101)) && d.outdated(&[4.0, 1.0], None, day(101)));
        let d = Dismissal { measure: vec![], ends: Some(200), ..d };
        assert!(!d.outdated(&[], Some(180), day(110)), "a little sooner");
        assert!(d.outdated(&[], Some(170), day(110)) && d.outdated(&[], Some(200), day(190)), "much sooner, or already close");
        let near = Dismissal { ends: Some(110), ..d };
        assert!(!near.outdated(&[], Some(110), day(105)), "it was already close");
    }

    #[test]
    fn remembers_what_nobody_else_keeps() {
        let mut s = State::default();
        s.sized(&[(100, 2), (101, 4)], 10);
        s.sized(&[(100, 8)], 50);
        assert_eq!(s.sizes, [(100, Size { cores: 8, since: 50 })].into());
        s.place("a", 5, DAY);
        s.place("a", 6, DAY + 9);
        s.place("a", 7, 2 * DAY);
        assert_eq!(s.places["a"], [(1, 6), (2, 7)]);
        assert_eq!(State::since(&mut s.first, "x", 5 * DAY), 5 * DAY);
        assert_eq!(State::since(&mut s.first, "x", 7 * DAY), 5 * DAY);
        assert_eq!(State::since(&mut s.first, "x", DAY), DAY, "the clock went back");
        s.forget(6 * DAY);
        assert!(s.first.is_empty() && !s.places.is_empty());
        let dir = std::env::temp_dir().join(format!("oxhive-advice-store-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = Files { settings: dir.join("settings.json"), state: dir.join("state.json") };
        assert_eq!(f.load(1), (Settings::default(), State::default(), vec![]));
        Files::save(&f.state, &s).unwrap();
        std::fs::write(&f.settings, "{oops").unwrap();
        let (settings, state, notes) = f.load(1);
        assert_eq!((settings, state, notes.len()), (Settings::default(), s, 1));
        assert!(dir.join("settings.damaged-1").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
