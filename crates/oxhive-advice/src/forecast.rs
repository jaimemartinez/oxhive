//! When something that grows will reach its limit.
//!
//! In words: how much it grew each week, over the last weeks in which it grew at the pace of now.
//! The next weeks are drawn from those, many times, and the answer is when most of the draws
//! arrive. It begins where the highest day of a usual week is, because that one fills it first. A
//! jump that happened once is set aside and said.

use crate::DAY;
use serde::Serialize;

pub const DRAWS: usize = 400;
/// Weeks, and a rate needs two.
const LEAST: usize = 4;
const FARTHEST: usize = 26;
/// A week counts with this many days measured.
const DAYS: usize = 3;
/// Without news for longer, there is nothing to say about today.
const STALE: u32 = 3;
/// Weeks that it looks back.
const YEAR: usize = 53;
/// Times the usual spread, for two paces to be different ones.
const APART: f64 = 4.0;

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Outlook {
    /// It reaches the limit between `low` and `high`, days since 1970. Without `high`, or later.
    Ends { low: u32, mid: u32, high: Option<u32>, pace: Pace },
    /// Not within the days that can be seen from here.
    Steady { until: u32, pace: Pace },
    /// Not enough to say anything, and since when there will be. `None` if nobody knows.
    Unknown { from: Option<u32>, why: String },
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Pace {
    /// Each week, in its own unit.
    pub weekly: f64,
    /// Over how many weeks.
    pub weeks: usize,
    /// Part of the draws that arrive.
    pub chance: f64,
    /// How much it changed at once, and in which week.
    pub jump: Option<(f64, u32)>,
}

fn median(v: &mut [f64]) -> f64 {
    v.sort_by(f64::total_cmp);
    match v.len() {
        0 => 0.0,
        n if n % 2 == 1 => v[n / 2],
        n => (v[n / 2 - 1] + v[n / 2]) / 2.0,
    }
}

fn mean(v: &[f64]) -> f64 {
    v.iter().sum::<f64>() / v.len().max(1) as f64
}

/// Always the same: the answer must not change because it is asked again.
struct Dice(u64);
impl Dice {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (((self.0 >> 32) * n as u64) >> 32) as usize
    }
}

/// How many weeks ago, its middle day and its middle value.
type Week = (usize, (f64, f64));

/// How much it changed each week, from new to old, with the week it ended in. A gap is one change,
/// at the average rate.
fn changes(days: &[(u32, f64)], today: u32) -> (Vec<(u32, f64)>, Vec<Week>) {
    let mut weeks: Vec<Vec<(f64, f64)>> = vec![];
    for (day, v) in days.iter().filter(|d| d.0 <= today && d.0 + 7 * YEAR as u32 > today) {
        let w = ((today - day) / 7) as usize;
        weeks.resize(weeks.len().max(w + 1), vec![]);
        weeks[w].push((f64::from(*day), *v));
    }
    let middle = |w: &Vec<(f64, f64)>| (mean(&w.iter().map(|d| d.0).collect::<Vec<_>>()), median(&mut w.iter().map(|d| d.1).collect::<Vec<_>>()));
    let known: Vec<Week> = weeks.iter().enumerate().filter(|(_, w)| w.len() >= DAYS).map(|(i, w)| (i, middle(w))).collect();
    (known.windows(2).map(|w| (today - 7 * w[0].0 as u32, (w[0].1.1 - w[1].1.1) / (w[0].1.0 - w[1].1.0) * 7.0)).collect(), known)
}

/// How far above its own week the highest day of a usual week goes: that is the one that reaches the
/// limit first. `odd` is the week of a jump, which belongs to two levels.
fn crest(days: &[(u32, f64)], weeks: &[Week], weekly: f64, today: u32, odd: Option<u32>) -> f64 {
    let odd = odd.map(|day| ((today - day) / 7) as usize);
    let mut tops = [f64::MIN; 5];
    for (day, v) in days.iter().filter(|d| d.0 <= today && d.0 + 35 > today) {
        let w = ((today - day) / 7) as usize;
        let Some((_, (at, middle))) = weeks.iter().find(|k| k.0 == w && odd.is_none_or(|o| w != o && w != o + 1)) else { continue };
        tops[w] = tops[w].max(v - middle - weekly / 7.0 * (f64::from(*day) - at));
    }
    median(&mut tops.into_iter().filter(|t| *t > f64::MIN).collect::<Vec<_>>()).max(0.0)
}

/// How many of the last weeks go at the pace of now. If some of the last ones are clearly different
/// from as many before them, what came before does not count.
fn stretch(rates: &[f64]) -> usize {
    let off = |v: &[f64]| { let m = mean(v); v.iter().map(|r| (r - m).powi(2)).sum::<f64>() };
    let mut n = rates.len();
    loop {
        let apart = |cut: usize| {
            let (new, old) = (&rates[..cut], &rates[cut..n.min(cut + cut.max(8))]);
            let (a, b) = (new.len() as f64, old.len() as f64);
            let spread = ((off(new) + off(old)) / (a + b - 2.0)).sqrt() + 1e-9 * mean(old).abs() + 1e-300;
            (mean(new) - mean(old)).abs() / (spread * (1.0 / a + 1.0 / b).sqrt())
        };
        let least = LEAST - 1;
        let Some((cut, t)) = (least..=n.saturating_sub(least)).map(|c| (c, apart(c))).max_by(|a, b| a.1.total_cmp(&b.1)) else { return n };
        if t < APART {
            return n;
        }
        n = cut;
    }
}

/// `days` has the value of each day measured, in order. `said` is whether it was already said that it
/// ends: then it takes more to stop saying it, so that it does not come and go.
pub fn outlook(days: &[(u32, f64)], level: f64, limit: f64, now: u64, said: bool) -> Outlook {
    let today = (now / DAY) as u32;
    let unknown = |from, why: String| Outlook::Unknown { from, why };
    let Some(last) = days.iter().rev().find(|d| d.0 <= today) else {
        return unknown(None, "nothing was measured yet".into());
    };
    if last.0 + STALE < today {
        return unknown(None, format!("nothing was measured since {}", crate::date(last.0)));
    }
    let (all, weeks) = changes(days, today);
    if level >= limit {
        return Outlook::Ends { low: today, mid: today, high: Some(today), pace: Pace { weekly: all.first().map_or(0.0, |c| c.1), weeks: all.len() + 1, chance: 1.0, jump: None } };
    }
    if all.len() + 1 < LEAST {
        let have = if all.is_empty() { usize::from(days.len() >= DAYS) } else { all.len() + 1 };
        return unknown(Some(today + 7 * (LEAST - have) as u32), format!("it takes {LEAST} weeks of history{}", match have { 0 => String::new(), 1 => ", and there is 1".into(), n => format!(", and there are {n}") }));
    }
    // Once is an event and not growth. Twice is how it grows.
    let mid = median(&mut all.iter().map(|c| c.1).collect::<Vec<_>>());
    let usual = 1.48 * median(&mut all.iter().map(|c| (c.1 - mid).abs()).collect::<Vec<_>>());
    let odd = |c: &(u32, f64)| (c.1 - mid).abs() > 5.0 * usual + 0.01 * limit;
    let recent = &all[..all.len().min(13)];
    let jumps: Vec<_> = recent.iter().filter(|c| odd(c)).collect();
    let jump = (jumps.len() == 1 && all.len() > LEAST).then(|| *jumps[0]);
    let rates: Vec<f64> = all.iter().filter(|c| Some(**c) != jump).map(|c| c.1).collect();
    let k = stretch(&rates);
    let rates = &rates[..k];

    let weekly = mean(rates);
    // Where its highest days are now, and not only today.
    let (_, (at, middle)) = weeks[0];
    let usually = middle + weekly / 7.0 * (f64::from(today) - at);
    let odd_week = jump.map(|j| j.0);
    // Somebody has just made room: it counts from today, and not once the week is over. How low it
    // goes in a usual week, if it is cleaned in each one, is the crest seen upside down.
    let (low_days, low_weeks) = (days.iter().map(|d| (d.0, -d.1)).collect::<Vec<_>>(), weeks.iter().map(|w| (w.0, (w.1.0, -w.1.1))).collect::<Vec<_>>());
    let freed = usually - level > crest(&low_days, &low_weeks, -weekly, today, odd_week) + 5.0 * usual + 0.01 * limit;
    let start = if freed { level } else { level.max(usually + crest(days, &weeks, weekly, today, odd_week)) };
    let horizon = FARTHEST.min(2 * (k + 1));
    let mut dice = Dice(0x9e37_79b9_7f4a_7c15);
    let mut arrivals: Vec<f64> = (0..DRAWS).map(|_| {
        // Also in doubt is whether those weeks were typical.
        let these: Vec<f64> = (0..k).map(|_| rates[dice.below(k)]).collect();
        let mut at = start;
        if at >= limit {
            return 0.0;
        }
        for week in 0..horizon {
            let step = these[dice.below(k)];
            if at + step >= limit {
                return week as f64 + ((limit - at) / step).clamp(0.0, 1.0);
            }
            at += step;
        }
        f64::INFINITY
    }).collect();
    arrivals.sort_by(f64::total_cmp);
    let chance = arrivals.iter().filter(|a| a.is_finite()).count() as f64 / DRAWS as f64;
    let pace = Pace { weekly, weeks: k + 1, chance, jump: jump.map(|(day, by)| (by, day)) };
    if chance < if said { 0.6 } else { 0.8 } {
        return Outlook::Steady { until: today + 7 * horizon as u32, pace };
    }
    let day = |q: f64| Some(arrivals[(q * (DRAWS - 1) as f64) as usize]).filter(|a| a.is_finite()).map(|a| today + (a * 7.0).round() as u32);
    Outlook::Ends { low: day(0.05).unwrap_or(today), mid: day(0.5).unwrap_or(today), high: day(0.95), pace }
}

/// What most dashboards do: the straight line of the last `span` days. Only to compare.
pub fn naive(days: &[(u32, f64)], limit: f64, now: u64, span: u32) -> Option<u32> {
    let today = (now / DAY) as u32;
    let v: Vec<(f64, f64)> = days.iter().filter(|d| d.0 <= today && d.0 + span > today).map(|d| (f64::from(d.0) - f64::from(today), d.1)).collect();
    if v.len() < 7 {
        return None;
    }
    let n = v.len() as f64;
    let (x, y) = (v.iter().map(|p| p.0).sum::<f64>() / n, v.iter().map(|p| p.1).sum::<f64>() / n);
    let slope = v.iter().map(|p| (p.0 - x) * (p.1 - y)).sum::<f64>() / v.iter().map(|p| (p.0 - x).powi(2)).sum::<f64>();
    let ahead = (limit - (y - slope * x)) / slope;
    (slope > 0.0 && ahead <= 7.0 * FARTHEST as f64).then(|| today + ahead.max(0.0) as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 400 * DAY;
    fn line(n: u32, f: impl Fn(u32) -> f64) -> Vec<(u32, f64)> {
        (400 - n..=400).map(|d| (d, f(d))).collect()
    }

    #[test]
    fn a_line_ends_where_it_does() {
        let days = line(100, f64::from);
        let Outlook::Ends { low, mid, high, pace } = outlook(&days, 400.0, 450.0, NOW, false) else { panic!() };
        assert!((449..=451).contains(&low) && (449..=451).contains(&mid) && high.is_some_and(|h| h <= 451), "{low} {mid} {high:?}");
        assert_eq!((pace.weekly, pace.jump), (7.0, None));
        assert!(matches!(outlook(&days, 400.0, 5000.0, NOW, false), Outlook::Steady { until, .. } if until == 400 + 26 * 7));
        assert!(matches!(outlook(&line(100, |_| 50.0), 50.0, 100.0, NOW, false), Outlook::Steady { .. }));
        assert!(matches!(outlook(&days, 460.0, 450.0, NOW, false), Outlook::Ends { mid: 400, .. }));
    }

    #[test]
    fn says_when_it_will_know() {
        assert!(matches!(outlook(&[], 0.0, 1.0, NOW, false), Outlook::Unknown { from: None, .. }));
        let Outlook::Unknown { from: Some(from), .. } = outlook(&line(10, f64::from), 400.0, 1000.0, NOW, false) else { panic!() };
        assert!((407..=421).contains(&from), "{from}");
        // And then it does.
        let later = u64::from(from) * DAY;
        let days: Vec<_> = (390..=from).map(|d| (d, f64::from(d))).collect();
        assert!(!matches!(outlook(&days, 400.0, 1000.0, later, false), Outlook::Unknown { .. }));
        assert!(matches!(outlook(&line(100, f64::from)[..90], 390.0, 500.0, NOW, false), Outlook::Unknown { from: None, .. }), "stale");
    }

    #[test]
    fn what_is_freed_counts_from_the_same_day() {
        let full = line(140, |d| 500.0 + f64::from(d));
        let ends = |days: &[(u32, f64)], level| match outlook(days, level, 950.0, NOW, true) { Outlook::Ends { mid, .. } => mid, o => panic!("{o:?}") };
        assert!((445..=455).contains(&ends(&full, 900.0)));
        let freed = line(140, |d| if d < 400 { 500.0 + f64::from(d) } else { 850.0 });
        assert!((495..=505).contains(&ends(&freed, 850.0)), "{}", ends(&freed, 850.0));
        // Cleaned each Sunday, the Sunday is not news.
        let weekly = line(140, |d| 500.0 + f64::from(d) + f64::from((d + 6) % 7) * 4.0);
        let (before, clean) = (ends(&weekly[..140], weekly[139].1), ends(&weekly, weekly[140].1));
        assert!(before.abs_diff(clean) <= 3, "{before} {clean}");
        // As much room as it had is beyond what can be seen.
        assert!(matches!(outlook(&line(140, |d| if d < 400 { 500.0 + f64::from(d) } else { 100.0 }), 100.0, 950.0, NOW, true), Outlook::Steady { .. }));
    }

    #[test]
    fn a_jump_is_set_aside_and_a_change_of_pace_is_not() {
        let step = line(140, |d| if d < 370 { 100.0 } else { 300.0 });
        let Outlook::Steady { pace, .. } = outlook(&step, 300.0, 500.0, NOW, false) else { panic!("one jump is not growth") };
        assert!(pace.jump.is_some_and(|(by, _)| by > 100.0));
        let leak = line(200, |d| 100.0 + f64::from(d.saturating_sub(365)) * 3.0);
        let Outlook::Ends { mid, pace, .. } = outlook(&leak, 205.0, 300.0, NOW, false) else { panic!("a leak that began five weeks ago") };
        assert!((428..=440).contains(&mid) && pace.weeks <= 8, "{mid} {pace:?}");
    }

    #[test]
    fn gaps_and_an_odd_clock_break_nothing() {
        let days: Vec<_> = line(200, f64::from).into_iter().filter(|d| !(300..360).contains(&d.0)).chain([(900, 1e9)]).collect();
        let Outlook::Ends { mid, .. } = outlook(&days, 400.0, 450.0, NOW, false) else { panic!() };
        assert!((447..=453).contains(&mid), "{mid}");
        assert_eq!(naive(&line(60, f64::from), 450.0, NOW, 30), Some(450));
        assert_eq!(naive(&line(60, |_| 3.0), 450.0, NOW, 30), None);
    }
}
