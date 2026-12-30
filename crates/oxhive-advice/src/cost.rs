//! What the node and each machine cost in a month, only from the prices that a person gave.
//!
//! The node costs the same whoever is on it. Its hardware and what it uses at rest are shared by the
//! memory each machine has while it is on, because memory is what limits how many fit; what it uses
//! above that, by the processor each one used; and the space, by what its disks take. What no
//! machine has stays apart, so that everything adds up.

use crate::DAY;
use crate::history::Digest;
use crate::judge::Facts;
use crate::store::{Settings, State};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const HOURS: f64 = 8766.0 / 12.0;
/// Days that it looks back.
const LOOK: u32 = 30;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Parts {
    pub hardware: f64,
    pub energy: f64,
    pub space: f64,
    pub total: f64,
}

impl Parts {
    fn new(hardware: f64, energy: f64, space: f64) -> Self {
        Self { hardware, energy, space, total: hardware + energy + space }
    }
    fn plus(self, o: Self) -> Self {
        Self::new(self.hardware + o.hardware, self.energy + o.energy, self.space + o.space)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Machine {
    pub id: u32,
    pub name: String,
    pub group: Option<String>,
    pub month: Parts,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Costs {
    pub currency: String,
    pub node: Parts,
    pub machines: Vec<Machine>,
    pub groups: BTreeMap<String, Parts>,
    /// What no machine has.
    pub spare: Parts,
    pub watts: Option<f64>,
    /// By the node itself, and not from the two figures that were given.
    pub measured: bool,
    /// What cannot be counted, and why.
    pub missing: Vec<String>,
}

/// What a new machine would have.
#[derive(Clone, Copy, Debug, Deserialize)]
pub struct Size {
    pub memory_mib: u64,
    pub disk_gib: u64,
}

/// What each part costs in a month, or nothing if its price is not known.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Guess {
    pub hardware: Option<f64>,
    pub energy: Option<f64>,
    pub space: Option<f64>,
    /// Of what is known.
    pub total: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Prices {
    pub currency: String,
    pub months: Vec<Guess>,
    pub missing: Vec<String>,
}

/// Before there is one, always on and with its disks full: the most that it has of the node, but for the work of its processor.
pub fn price(c: &Costs, f: &Facts, set: &Settings, sizes: &[Size]) -> Prices {
    let p = &set.prices;
    let hardware = p.hardware.is_some().then_some(c.node.hardware);
    // Without the figure at rest, all of the energy is shared by memory, as in `costs`.
    let rest = match (c.watts, p.idle_watts) {
        (Some(w), Some(i)) if w > 0.0 => (i / w).min(1.0),
        _ => 1.0,
    };
    let energy = (p.energy_kwh.is_some() && c.watts.is_some()).then_some(c.node.energy * rest);
    let months = sizes.iter().map(|s| {
        let share = if f.memory == 0 { 1.0 } else { (s.memory_mib as f64 * 1_048_576.0 / f.memory as f64).min(1.0) };
        let (hardware, energy) = (hardware.map(|h| h * share), energy.map(|e| e * share));
        let space = p.space_tib.map(|t| s.disk_gib as f64 / 1024.0 * t);
        Guess { hardware, energy, space, total: [hardware, energy, space].into_iter().flatten().sum() }
    }).collect();
    let mut missing: Vec<String> = vec![];
    if hardware.is_none() {
        missing.push("The hardware: its price is not known".into());
    }
    missing.push(if energy.is_none() { "The energy: its price is not known" } else { "The energy that the work of its processor takes" }.into());
    if p.space_tib.is_none() {
        missing.push("The space: its price is not known".into());
    }
    Prices { currency: c.currency.clone(), months, missing }
}

/// `None` without a single price.
pub fn costs(f: &Facts, set: &Settings, s: &State, now: u64) -> Option<Costs> {
    let (p, today) = (&set.prices, (now / DAY) as u32);
    if p.energy_kwh.is_none() && p.hardware.is_none() && p.space_tib.is_none() {
        return None;
    }
    let mut missing = vec![];
    let hardware = p.hardware.zip(p.years).map(|(h, y)| h / y / 12.0);
    if hardware.is_none() {
        missing.push("The hardware: its price and its years are not given".into());
    }
    let looked: Vec<_> = s.watts.range(today.saturating_sub(LOOK)..).map(|(_, w)| w).collect();
    let looks: f64 = looked.iter().map(|w| f64::from(w.1)).sum();
    let measured = (looks > 0.0).then(|| looked.iter().map(|w| w.0).sum::<f64>() / looks);
    let cpu = f.digest.as_ref().and_then(|d| d.recent(LOOK, now, |d| d.cpu)).map(|c| c / 100.0);
    let guessed = p.idle_watts.zip(p.busy_watts).zip(cpu).map(|((i, b), c)| i + (b - i) * c);
    let watts = measured.or(guessed);
    let energy = watts.zip(p.energy_kwh).map(|(w, k)| w / 1000.0 * HOURS * k);
    if energy.is_none() {
        missing.push(match (p.energy_kwh, watts) {
            (None, _) => "The energy: its price is not given",
            (_, None) if p.idle_watts.is_none() => "The energy: this node does not measure it, and its power at rest and busy is not given",
            _ => "The energy: the use of the processor is not known yet",
        }.into());
    }
    if p.space_tib.is_none() {
        missing.push("The space: its price is not given".into());
    }
    let quiet: Vec<&str> = f.machines.iter().filter(|m| m.digest.as_ref().is_some_and(|d| d.on > 0.0 && d.recent_cpu(LOOK, now).is_none())).map(|m| m.name.as_str()).collect();
    if energy.is_some() && !quiet.is_empty() {
        missing.push(format!("The energy of the processor of {}: what it used is not known yet, or was with another number of cores", quiet.join(", ")));
    }
    // At rest it uses the same whatever the machines do.
    let rest = match (watts, p.idle_watts) {
        (Some(w), Some(i)) if w > 0.0 => (i / w).min(1.0),
        _ => 1.0,
    };
    let (hardware, energy, price) = (hardware.unwrap_or(0.0), energy.unwrap_or(0.0), p.space_tib.unwrap_or(0.0));

    let of = |d: Option<&Digest>, v: &dyn Fn(&Digest) -> f64| d.map_or(0.0, v);
    let shares: Vec<(f64, f64, f64)> = f.machines.iter().map(|m| {
        let d = m.digest.as_ref();
        let on = of(d, &|d| f64::from(d.on));
        let memory = (m.memory_mib << 20) as f64 / f.memory.max(1) as f64 * on;
        let used = of(d, &|d| d.recent_cpu(LOOK, now).unwrap_or(0.0)) / 100.0 * f64::from(m.cores) / f64::from(f.cores.max(1)) * on;
        (memory, used, of(d, &|d| d.space().unwrap_or(0.0)))
    }).collect();
    // More may be promised than there is, and nobody pays twice.
    let promised = shares.iter().map(|s| s.0).sum::<f64>().max(1.0);
    let used = shares.iter().map(|s| s.1).sum::<f64>().max(cpu.unwrap_or(0.0)).max(1e-9);
    let machines: Vec<Machine> = f.machines.iter().zip(&shares).map(|(m, (memory, cpu, space))| {
        let share = memory / promised;
        Machine {
            id: m.id, name: m.name.clone(), group: set.group_of(&m.name).map(Into::into),
            month: Parts::new(hardware * share, energy * (rest * share + (1.0 - rest) * cpu / used), space / 2f64.powi(40) * price),
        }
    }).collect();
    let all = machines.iter().fold(Parts::default(), |a, m| a.plus(m.month));
    let node = Parts::new(hardware, energy, all.space);
    let mut groups: BTreeMap<String, Parts> = BTreeMap::new();
    for m in &machines {
        if let Some(g) = &m.group {
            let sum = groups.entry(g.clone()).or_default();
            *sum = sum.plus(m.month);
        }
    }
    let spare = Parts::new((node.hardware - all.hardware).max(0.0), (node.energy - all.energy).max(0.0), 0.0);
    Some(Costs { currency: p.currency.trim().into(), node, machines, groups, spare, watts, measured: measured.is_some(), missing })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::Day;
    use crate::judge;

    fn digest(cpu: f32, space: f32, on: f32) -> Option<Digest> {
        let day = |day| Day { day, hours: 24.0, cpu, cpu_top: cpu.max(1.0), space: Some(space), ..Default::default() };
        Some(Digest { days: (70..=100).map(day).collect(), on, ..Default::default() })
    }

    #[test]
    fn everything_adds_up_and_nothing_is_invented() {
        let vm = |id, name: &str, memory_mib, cpu, on| judge::Machine { id, name: name.into(), cores: 4, memory_mib, digest: digest(cpu, 2f32.powi(39), on), ..Default::default() };
        let mut f = Facts { cores: 16, memory: 64 << 30, digest: digest(50.0, 0.0, 1.0), machines: vec![vm(1, "web-1", 16384, 100.0, 1.0), vm(2, "web-2", 16384, 0.0, 0.5), vm(3, "db", 8192, 50.0, 1.0)], ..Default::default() };
        let mut set: Settings = serde_json::from_str(r#"{"groups":[{"name":"Web","machines":["web-*"]}]}"#).unwrap();
        let (mut s, now) = (State::default(), 100 * DAY);
        assert_eq!(costs(&f, &set, &s, now), None);

        set.prices = serde_json::from_str(r#"{"currency":"EUR","hardware":6000,"years":5}"#).unwrap();
        let c = costs(&f, &set, &s, now).unwrap();
        assert_eq!((c.node.total, c.machines[0].month.total, c.machines[1].month.total, c.missing.len(), c.watts), (100.0, 25.0, 12.5, 2, None));

        set.prices = serde_json::from_str(r#"{"currency":"EUR","hardware":6000,"years":5,"energy_kwh":0.2,"idle_watts":100,"busy_watts":300,"space_tib":10}"#).unwrap();
        let sum = |c: &Costs| c.machines.iter().fold(c.spare, |a, m| a.plus(m.month));
        let c = costs(&f, &set, &s, now).unwrap();
        assert_eq!((c.watts, c.measured, c.missing.len()), (Some(200.0), false, 0));
        assert!((c.node.energy - 29.22).abs() < 0.01 && (c.machines[0].month.space - 5.0).abs() < 1e-6);
        assert!((sum(&c).total - c.node.total).abs() < 1e-9, "{c:?}");
        assert!((c.groups["Web"].total - c.machines[0].month.total - c.machines[1].month.total).abs() < 1e-9);

        // Before there is one: a quarter of the memory, of what the node uses at rest, and its disk full.
        let guess = price(&c, &f, &set, &[Size { memory_mib: 16384, disk_gib: 512 }, Size { memory_mib: u64::MAX, disk_gib: 0 }]);
        let one = guess.months[0];
        assert!((one.hardware.unwrap() - 25.0).abs() < 1e-9 && (one.energy.unwrap() - 29.22 / 8.0).abs() < 0.01 && (one.space.unwrap() - 5.0).abs() < 1e-9, "{one:?}");
        assert!((one.total - 33.65).abs() < 0.01 && guess.months[1].hardware == Some(100.0), "{guess:?}");
        let mut some = set.clone();
        (some.prices.energy_kwh, some.prices.space_tib) = (None, None);
        let guess = price(&costs(&f, &some, &s, now).unwrap(), &f, &some, &[Size { memory_mib: 16384, disk_gib: 512 }]);
        assert_eq!((guess.months[0].energy, guess.months[0].space, guess.months[0].total, guess.missing.len()), (None, None, 25.0, 2));

        // Measured, and with more memory promised than there is.
        s.watts = [(90, (300.0, 2)), (20, (9999.0, 1))].into();
        f.machines.push(vm(4, "big", 65536, 10.0, 1.0));
        let c = costs(&f, &set, &s, now).unwrap();
        assert_eq!((c.watts, c.measured), (Some(150.0), true));
        assert!((sum(&c).total - c.node.total).abs() < 1e-9 && c.spare.hardware.abs() < 1e-9, "{c:?}");

        // Its cores were just changed: what it used is not zero.
        for d in &mut f.machines[0].digest.as_mut().unwrap().days {
            (d.cpu, d.cpu_top) = (0.0, 0.0);
        }
        let c = costs(&f, &set, &s, now).unwrap();
        assert!(c.missing.len() == 1 && c.missing[0].contains("of web-1:"), "{:?}", c.missing);
    }
}
