//! What the history of a machine or of the node says of each day.

use crate::DAY;
use serde::Deserialize;
use std::collections::BTreeMap;

/// What `GET …/metrics` answers.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Usage {
    pub step: u64,
    pub from: u64,
    pub series: BTreeMap<String, Option<Line>>,
    /// Size of the drive of the data folder, only for the node.
    #[serde(default)]
    pub drive: Option<u64>,
}

/// `None` where nothing was measured.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Line {
    pub average: Vec<Option<f32>>,
    pub highest: Vec<Option<f32>>,
}

/// A day of UTC with something measured.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Day {
    /// Since 1970.
    pub day: u32,
    pub hours: f32,
    /// Percent of all its cores.
    pub cpu: f32,
    /// Its busiest two hours, on average.
    pub cpu_top: f32,
    /// More than its busiest ten minutes can have been.
    pub cpu_need: f32,
    pub memory: f32,
    pub memory_top: f32,
    /// The highest look of all, in bytes.
    pub memory_high: f32,
    pub space: Option<f32>,
    /// Bytes per second sent on average, by whoever counts them.
    pub sent: Option<f32>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Digest {
    pub days: Vec<Day>,
    /// Of the last 28 days, and of the time measured in them: half hours above 90 % and above 98 %.
    pub busy: f32,
    pub pegged: f32,
    pub busy_days: u32,
    /// Part of the last 30 days that it was on.
    pub on: f32,
    pub drive: Option<u64>,
}

type Record = (u64, f32, f32);

impl Usage {
    /// Time, average and highest of each record, without those of a clock that was ahead.
    fn records<'a>(&'a self, name: &str, now: u64) -> impl Iterator<Item = Record> + 'a {
        let (from, step) = (self.from, self.step.max(1));
        let line = self.series.get(name).and_then(Option::as_ref);
        line.into_iter().flat_map(move |l| {
            l.average.iter().zip(&l.highest).enumerate().filter_map(move |(i, (a, h))| Some((from + i as u64 * step, (*a)?, (*h)?)))
        }).filter(move |r| r.0 <= now && r.1.is_finite() && r.2.is_finite())
    }
}

/// The average hides a peak, and the highest is a look of two seconds that any start makes 100 %.
/// Between both: with this average, and never resting more than `base`, its busiest ten minutes
/// cannot have been above this.
fn need(base: f32, average: f32, highest: f32, slots: f32) -> f32 {
    let rest = base.min(average);
    (rest + (average - rest) * slots).min(highest)
}

/// The time of the day of a record, in pairs of hours.
const fn turn(t: u64) -> usize {
    (t % DAY / 7200) as usize
}

/// What the last month says of each time of the day: the average of two hours that it reached, and
/// the most that its busiest ten minutes needed. Also the hours beside it, because of the days in
/// which the clocks change.
fn usual(month: &[Record], base: f32, step: u64) -> [(f32, f32); 12] {
    let mut hours: BTreeMap<u64, (f32, f32)> = BTreeMap::new();
    let mut one = [(0f32, 0f32); 12];
    let whole = (7200 / step.max(1)).max(1) as f32;
    for &(t, avg, high) in month {
        let h = hours.entry(t / 7200).or_default();
        *h = (h.0 + avg, h.1 + 1.0);
        one[turn(t)].1 = one[turn(t)].1.max(need(base, avg, high, (step as f32 / 600.0).max(1.0)));
    }
    for (t, (sum, n)) in hours.into_iter().filter(|(_, h)| h.1 >= whole) {
        let o = &mut one[turn(t * 7200)];
        o.0 = o.0.max(sum / n);
    }
    std::array::from_fn(|i| [(i + 11) % 12, i, (i + 1) % 12].iter().fold((0.0, 0.0), |a: (f32, f32), j| (a.0.max(one[*j].0), a.1.max(one[*j].1))))
}

/// `fine` is the year and `month` its last 31 days with more detail. What was used of the
/// processor before `sized` was of another number of cores, and is left out.
pub fn digest(fine: &Usage, month: Option<&Usage>, sized: u64, now: u64) -> Digest {
    let mut days: BTreeMap<u32, (Day, u32)> = BTreeMap::new();
    let of = |t: u64| (t / DAY) as u32;
    let hours = fine.step as f32 / 3600.0;
    let slots = |step: u64| (step as f32 / 600.0).max(1.0);
    let cpu: Vec<Record> = fine.records("cpu", now).filter(|r| r.0 >= sized).collect();
    let mut sorted: Vec<f32> = cpu.iter().map(|r| r.1).collect();
    sorted.sort_by(f32::total_cmp);
    let base = sorted.get(sorted.len() / 10).copied().unwrap_or(0.0);
    let detailed = month.and_then(|m| m.records("cpu", now).find(|r| r.0 >= sized)).map_or(u64::MAX, |r| r.0.next_multiple_of(DAY));
    let recent: Vec<Record> = month.into_iter().flat_map(|m| m.records("cpu", now)).filter(|r| r.0 >= sized).collect();
    let usual = month.map(|m| usual(&recent, base, m.step));
    for (t, avg, high) in cpu {
        let (d, n) = days.entry(of(t)).or_default();
        (d.cpu, *n) = (d.cpu + avg, *n + 1);
        d.cpu_top = d.cpu_top.max(avg);
        if t < detailed {
            // As busy as the same hours of the last month: like them. More than that, the worst it can have been.
            let like = usual.map(|u| u[turn(t)]).filter(|u| avg <= u.0 * 1.25);
            let most = need(base, avg, high, slots(fine.step));
            d.cpu_need = d.cpu_need.max(like.map_or(most, |u| most.min(u.1)));
        }
    }
    for (d, n) in days.values_mut() {
        d.cpu /= *n as f32;
    }
    let mut memory: BTreeMap<u32, (f32, f32)> = BTreeMap::new();
    for (t, avg, high) in fine.records("memory", now) {
        let (d, _) = days.entry(of(t)).or_default();
        let m = memory.entry(of(t)).or_default();
        (m.0, m.1) = (m.0 + avg, m.1 + 1.0);
        d.hours += hours;
        d.memory_top = d.memory_top.max(avg);
        d.memory_high = d.memory_high.max(high);
    }
    for (t, avg, _) in fine.records("space", now) {
        days.entry(of(t)).or_default().0.space = Some(avg);
    }
    // By the node if it can tell, and otherwise by the guest: never the two together.
    let by = if fine.records("net_out", now).next().is_some() { "net_out" } else { "guest_out" };
    let mut sent: BTreeMap<u32, (f32, f32)> = BTreeMap::new();
    for (t, avg, _) in fine.records(by, now) {
        let s = sent.entry(of(t)).or_default();
        (s.0, s.1) = (s.0 + avg, s.1 + 1.0);
    }
    for (day, (sum, n)) in sent {
        days.entry(day).or_default().0.sent = Some(sum / n);
    }
    let mut out = Digest { drive: fine.drive, ..Default::default() };
    if let Some(m) = month {
        for &(t, avg, high) in recent.iter().filter(|r| r.0 >= detailed) {
            let (d, _) = days.entry(of(t)).or_default();
            d.cpu_need = d.cpu_need.max(need(base, avg, high, slots(m.step)));
        }
        let last: Vec<&Record> = recent.iter().filter(|r| r.0 + 28 * DAY > now).collect();
        let part = |above: f32| last.iter().filter(|r| r.1 >= above).count() as f32 / last.len().max(1) as f32;
        (out.busy, out.pegged) = (part(90.0), part(98.0));
        let mut on: Vec<u32> = last.iter().filter(|r| r.1 >= 90.0).map(|r| of(r.0)).collect();
        on.dedup();
        out.busy_days = on.len() as u32;
        out.on = (m.records("memory", now).filter(|r| r.0 + 30 * DAY > now).count() as f32 * m.step as f32 / (30 * DAY) as f32).min(1.0);
    }
    out.days = days.into_iter().map(|(day, (d, _))| Day { day, memory: memory.get(&day).map_or(0.0, |m| m.0 / m.1), ..d }).collect();
    out
}

impl Digest {
    pub fn last(&self) -> Option<u32> {
        self.days.last().map(|d| d.day)
    }

    /// Those that count for the processor.
    pub fn cpu_days(&self) -> impl Iterator<Item = &Day> {
        self.days.iter().filter(|d| d.cpu_need > 0.0 || d.cpu_top > 0.0)
    }

    pub fn space(&self) -> Option<f64> {
        self.days.iter().rev().find_map(|d| d.space).map(f64::from)
    }

    /// How many times as much it would use in a year, if it goes on growing like in its history. Whole
    /// weeks are compared, and what does not grow is 1.
    pub fn growth(&self, of: impl Fn(&Day) -> f32) -> f64 {
        let all: Vec<(u32, f32)> = self.days.iter().map(|d| (d.day, of(d))).filter(|d| d.1 > 0.0).collect();
        let n = if all.len() >= 56 { 28 } else { 14 };
        if all.len() < 2 * n {
            return 1.0;
        }
        let middle = |v: &[(u32, f32)]| {
            let mut v: Vec<f32> = v.iter().map(|d| d.1).collect();
            v.sort_by(f32::total_cmp);
            f64::from(v[v.len() / 2])
        };
        let (old, new) = (middle(&all[..n]), middle(&all[all.len() - n..]));
        let span = f64::from(all[all.len() - n].0 - all[0].0).max(1.0);
        1.0 + ((new - old) / span * 365.0 / new).max(0.0)
    }

    /// Average of the last `n` days with something measured.
    pub fn recent(&self, n: u32, now: u64, of: impl Fn(&Day) -> f32) -> Option<f64> {
        let from = ((now / DAY) as u32).saturating_sub(n);
        let v: Vec<f64> = self.days.iter().filter(|d| d.day > from && d.hours > 0.0).map(|d| f64::from(of(d))).collect();
        (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64)
    }

    /// The same of the processor. What it used with another number of cores is not known, and is not zero.
    pub fn recent_cpu(&self, n: u32, now: u64) -> Option<f64> {
        let from = ((now / DAY) as u32).saturating_sub(n);
        let v: Vec<f64> = self.cpu_days().filter(|d| d.day > from).map(|d| f64::from(d.cpu)).collect();
        (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usage(step: u64, from: u64, cpu: &[Option<(f32, f32)>]) -> Usage {
        let line = |k: f32| Some(Line { average: cpu.iter().map(|c| c.map(|c| c.0 * k)).collect(), highest: cpu.iter().map(|c| c.map(|c| c.1 * k)).collect() });
        Usage { step, from, drive: None, series: [("cpu".to_string(), line(1.0)), ("memory".into(), line(10.0)), ("net_in".into(), None)].into() }
    }

    #[test]
    fn a_peak_is_bounded_and_not_guessed() {
        // Two hours at 14.5 % that rest at 5 %: ten minutes at 100 % fit in it, and it may be them.
        assert_eq!(need(5.0, 14.5, 100.0, 12.0), 100.0);
        // At 6 %, the 100 % that was seen cannot have lasted.
        assert_eq!(need(5.0, 6.0, 100.0, 12.0), 17.0);
        assert_eq!(need(5.0, 3.0, 20.0, 12.0), 3.0);
        assert_eq!(need(5.0, 50.0, 60.0, 12.0), 60.0);
    }

    #[test]
    fn days_come_from_what_was_measured() {
        let mut v = vec![Some((5.0, 6.0)); 36];
        v[13] = Some((50.0, 100.0));
        (20..24).for_each(|i| v[i] = None);
        let d = digest(&usage(7200, 10 * DAY, &v), None, 0, 100 * DAY);
        assert_eq!(d.days.iter().map(|d| (d.day, d.hours)).collect::<Vec<_>>(), [(10, 24.0), (11, 16.0), (12, 24.0)]);
        assert_eq!((d.days[1].cpu_top, d.days[1].cpu_need, d.days[0].cpu_need), (50.0, 100.0, 5.0));
        assert_eq!((d.days[1].memory_high, d.days[0].memory, d.days[0].sent), (1000.0, 50.0, None));
        // Another number of cores until the day 12, and a clock that was ahead.
        let d = digest(&usage(7200, 10 * DAY, &v), None, 12 * DAY, 12 * DAY + 7200);
        assert_eq!(d.cpu_days().map(|d| d.day).collect::<Vec<_>>(), [12]);
        assert_eq!((d.days.len(), d.days[2].hours), (3, 4.0), "the memory still counts");
    }

    #[test]
    fn the_detail_of_the_last_month_replaces_the_bound() {
        let year = vec![Some((5.0, 100.0)); 13];
        let mut half = vec![Some((3.0, 100.0)); 48];
        half[5] = Some((35.0, 100.0));
        let d = digest(&usage(7200, 0, &year), Some(&usage(1800, 0, &half)), 0, 2 * DAY);
        assert_eq!(d.days[0].cpu_need, 95.0);
        assert_eq!((d.busy, d.busy_days), (0.0, 0));
        half[7] = Some((95.0, 100.0));
        let d = digest(&usage(7200, 0, &year), Some(&usage(1800, 0, &half)), 0, 2 * DAY);
        assert_eq!((d.busy, d.busy_days), (1.0 / 48.0, 1));
    }
}
