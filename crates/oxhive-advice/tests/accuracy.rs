//! Histories whose end is known, to measure how often the advice is right and how often it is not.
//! The figures of docs/ADVICE.md come from here: `cargo test -p oxhive-advice --test accuracy -- --nocapture`.

use oxhive_advice::forecast::{Outlook, naive, outlook};
use oxhive_advice::history::{Digest, Line, Usage, digest};
use oxhive_advice::judge::{Action, Facts, Machine, judge};
use oxhive_advice::store::State;
use oxhive_advice::{DAY, GIB};

struct Dice(u64);
impl Dice {
    fn new(n: usize) -> Self {
        // `SEED=1` are other histories of the same kinds, which nothing was adjusted with.
        let seed: u64 = std::env::var("SEED").ok().and_then(|s| s.parse().ok()).unwrap_or(0);
        let mut d = Self(0x5851_f42d_4c95_7f2d ^ (n as u64 + 1 + seed * 1_000_000).wrapping_mul(0x9e37_79b9_7f4a_7c15));
        (0..8).for_each(|_| _ = d.next());
        d
    }
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
    fn between(&mut self, a: f64, b: f64) -> f64 {
        a + self.next() * (b - a)
    }
    /// About 0, with deviation 1.
    fn normal(&mut self) -> f64 {
        (0..12).map(|_| self.next()).sum::<f64>() - 6.0
    }
}

// ---- When a drive fills ----

const FIRST: u32 = 20_000;
const LAST: u32 = 760;
const LIMIT: f64 = 1000.0;

const KINDS: [&str; 10] = ["steady growth", "weekly season", "monthly closing", "weekly clean-up", "one large copy", "a leak that begins", "growth that stops", "nothing grows", "weeks without data", "random walk"];

/// What is used each day, out of 1000, for more than two years.
fn truth(kind: &str, d: &mut Dice) -> Vec<f64> {
    let (start, noise) = (d.between(200.0, 500.0), d.between(0.5, 4.0));
    let pace = d.between(0.4, 2.5);
    let event = d.between(150.0, 500.0) as u32;
    let mut walk = 0.0;
    (0..LAST).map(|t| {
        let x = f64::from(t);
        let base = match kind {
            "weekly season" => start + pace * x + if t % 7 < 5 { 12.0 } else { -20.0 },
            "monthly closing" => start + pace * 30.0 * f64::from(t / 30) + if t % 30 < 2 { 40.0 } else { 0.0 },
            "weekly clean-up" => start + pace * 0.5 * x + f64::from(t % 7) * 15.0,
            "one large copy" => start + if t >= event { 250.0 } else { 0.0 },
            "a leak that begins" => start + f64::from(t.saturating_sub(event)) * pace * 1.5,
            "growth that stops" => start + pace * f64::from(t.min(event)),
            "nothing grows" => start + 300.0,
            "random walk" => {
                walk += d.normal() * 12.0;
                start + 200.0 + walk
            }
            _ => start + pace * x,
        };
        (base + noise * d.normal()).max(0.0)
    }).collect()
}

#[derive(Default)]
struct Score {
    /// Drives that filled, and of them those announced at least two weeks before.
    filled: u32,
    in_time: u32,
    /// Times that it said "within eight weeks", and of them those in which it took more than double.
    said: u32,
    wrong: u32,
    error: Vec<f64>,
    /// Real ends inside the range that was given.
    ranges: u32,
    inside: u32,
}

impl Score {
    fn add(&mut self, o: &Score) {
        self.filled += o.filled;
        self.in_time += o.in_time;
        self.said += o.said;
        self.wrong += o.wrong;
        self.error.extend(&o.error);
        self.ranges += o.ranges;
        self.inside += o.inside;
    }
    fn row(&mut self, name: &str) -> String {
        self.error.sort_by(f64::total_cmp);
        let of = |a: u32, b: u32| if b == 0 { "-".to_string() } else { format!("{:.0} %", f64::from(a) * 100.0 / f64::from(b)) };
        let error = self.error.get(self.error.len() / 2).map_or("-".into(), |e| format!("{:.0} %", e * 100.0));
        format!("| {name} | {} | {} | {} | {} | {error} | {} |", self.filled, of(self.in_time, self.filled), self.said, of(self.wrong, self.said), of(self.inside, self.ranges))
    }
}

/// From the days so far, the level and today: from when, around when and until when.
type Answer<'a> = &'a mut dyn FnMut(&[(u32, f64)], f64, u32) -> Option<(u32, u32, u32)>;

/// Asks once a week, as time goes by, and looks at what really happened.
fn follow(values: &[f64], kind: &str, answer: Answer) -> Score {
    let mut s = Score::default();
    let end = values.iter().position(|v| *v >= LIMIT).map(|e| e as u32);
    let mut early = false;
    for t in (40..LAST - 120).step_by(7) {
        if end.is_some_and(|e| t >= e) {
            break;
        }
        let gap = |i: u32| kind == "weeks without data" && i % 100 > 75;
        // The node was off: there is nothing to ask.
        if gap(t) {
            continue;
        }
        let seen: Vec<(u32, f64)> = (0..=t).filter(|i| !gap(*i)).map(|i| (FIRST + i, values[i as usize])).collect();
        let Some((low, mid, high)) = answer(&seen, values[t as usize], FIRST + t) else { continue };
        let ahead = mid.saturating_sub(FIRST + t);
        if ahead > 56 {
            continue;
        }
        s.said += 1;
        match end {
            Some(e) => {
                let left = e - t;
                early |= left >= 14;
                s.wrong += u32::from(left > (ahead * 2).max(ahead + 14));
                if left >= 14 {
                    s.error.push((f64::from(left) - f64::from(ahead)).abs() / f64::from(left));
                }
                s.ranges += 1;
                s.inside += u32::from((low..=high).contains(&(FIRST + e)));
            }
            None => s.wrong += 1,
        }
    }
    if end.is_some_and(|e| (70..LAST - 120).contains(&e)) {
        s.filled += 1;
        s.in_time += u32::from(early);
    }
    s
}

#[test]
fn drives_that_fill() {
    const EACH: usize = 60;
    let head = "| | Filled | Announced two weeks before | Times it was said | Wrong | Error | Inside the range |\n|---|---|---|---|---|---|---|";
    println!("\n{head}");
    let (mut ours, mut lines) = (Score::default(), [(14, Score::default()), (30, Score::default()), (90, Score::default())]);
    for (k, kind) in KINDS.iter().enumerate() {
        let mut here = Score::default();
        for n in 0..EACH {
            let v = truth(kind, &mut Dice::new(k * 1000 + n));
            let mut said = false;
            here.add(&follow(&v, kind, &mut |days, level, today| {
                let o = outlook(days, level, LIMIT, u64::from(today) * DAY, said);
                said = matches!(o, Outlook::Ends { .. });
                match o {
                    Outlook::Ends { low, mid, high, .. } => Some((low, mid, high.unwrap_or(u32::MAX))),
                    _ => None,
                }
            }));
            for (span, s) in &mut lines {
                s.add(&follow(&v, kind, &mut |days, _, today| naive(days, LIMIT, u64::from(today) * DAY, *span).map(|d| (d, d, d))));
            }
        }
        println!("{}", here.row(kind));
        ours.add(&here);
    }
    println!("{}", ours.row("**All**"));
    let part = |a: u32, b: u32| f64::from(a) / f64::from(b);
    for (span, s) in &mut lines {
        println!("{}", s.row(&format!("Straight line of {span} days")));
        assert!(part(ours.wrong, ours.said) < part(s.wrong, s.said), "a simpler one is wrong less often");
    }
    assert!(part(ours.in_time, ours.filled) > 0.9 && part(ours.wrong, ours.said) < 0.12);
    assert!(part(ours.inside, ours.ranges) > 0.6);
}

// ---- Machines that are too large ----

const TENS: u64 = 600;
const YEARS: u32 = 730;
const CORES: u32 = 8;
const MEMORY: u64 = 32768;

const USES: [&str; 7] = ["web of an office", "nightly backup", "monthly closing", "quarterly closing", "yearly closing", "always busy", "grows slowly"];

/// Percent of its processor and memory in MiB, by ten minutes, for two years. The memory that QEMU
/// takes only goes up.
fn use_of(kind: &str, d: &mut Dice) -> (Vec<f32>, Vec<f32>) {
    let (rest, day) = (d.between(1.0, 4.0), d.between(4.0, 12.0));
    let (peak, long) = (d.between(50.0, 100.0), d.between(3.0, 24.0) as u64);
    let hour = d.between(0.0, 5.0) as u64;
    let (mut memory, small) = (0.0, d.between(1500.0, 6000.0));
    let mut out = (vec![], vec![]);
    for i in 0..u64::from(YEARS) * 144 {
        let (t, h) = ((i / 144) as u32, i % 144 / 6);
        let office = t % 7 < 5 && (8..18).contains(&h);
        let started = i % 144 >= hour * 6 && i % 144 < hour * 6 + long;
        let on = match kind {
            "nightly backup" => started,
            "monthly closing" => t % 30 == 29 && started,
            "quarterly closing" => t % 91 == 90 && started,
            "yearly closing" => t % 365 == 364 && started,
            _ => false,
        };
        let level = match kind {
            "always busy" => 60.0 + 20.0 * f64::from(u8::from(office)),
            "grows slowly" => day + f64::from(t) * 0.08,
            _ => if office { day } else { rest },
        };
        let cpu = if on { peak } else { level + d.normal().abs() * level * 0.3 };
        let wanted = small * if on { 3.0 } else if kind == "grows slowly" { 1.0 + f64::from(t) / 300.0 } else if office { 1.0 } else { 0.7 };
        memory = f64::max(memory, wanted);
        out.0.push(cpu.min(100.0) as f32);
        out.1.push(memory as f32);
    }
    out
}

/// What the node keeps of it: averages, and the highest look of two seconds, that any start makes 100 %.
fn kept(cpu: &[f32], memory: &[f32], step: u64, from: u32, to: u32) -> Usage {
    let n = (step / TENS) as usize;
    let of = |v: &[f32], spike: f32, k: f32| {
        let some: Vec<&[f32]> = v[from as usize * 144..to as usize * 144].chunks(n).collect();
        let average = some.iter().map(|c| Some(c.iter().sum::<f32>() / c.len() as f32 * k)).collect();
        let highest = some.iter().map(|c| Some((c.iter().copied().fold(0.0, f32::max) + spike).min(if spike > 0.0 { 100.0 } else { f32::MAX }) * k)).collect();
        Some(Line { average, highest })
    };
    Usage { step, from: u64::from(FIRST + from) * DAY, series: [("cpu".to_string(), of(cpu, 60.0, 1.0)), ("memory".into(), of(memory, 0.0, (1 << 20) as f32))].into(), drive: None }
}

#[test]
fn machines_that_are_too_large() {
    const EACH: usize = 20;
    println!("\n| | Advised | Cores freed | Too small afterwards | With the average of 30 days |\n|---|---|---|---|---|");
    let (mut all, mut bad, mut known) = (0, 0, 0);
    for (k, kind) in USES.iter().enumerate() {
        let (mut said, mut freed, mut short, mut simple, mut asked) = (0, 0, 0, 0, 0);
        for n in 0..EACH {
            let mut d = Dice::new(90_000 + k * 100 + n);
            let (cpu, memory) = use_of(kind, &mut d);
            // Known since 100 days ago, since half a year ago, or for a whole year.
            for (from, today) in [(200, 300), (190, 370), (5, 370)] {
                asked += 1;
                let g = digest(&kept(&cpu, &memory, 7200, from, today), Some(&kept(&cpu, &memory, 1800, (today - 31).max(from), today)), 0, u64::from(FIRST + today) * DAY);
                let average = g.recent(30, u64::from(FIRST + today) * DAY, |d| d.cpu).unwrap();
                let m = Machine { id: 100, name: "m".into(), cores: CORES, memory_mib: MEMORY, status: "running".into(), digest: Some(g), ..Default::default() };
                let f = Facts { cores: 32, memory: 128 * GIB as u64, digest: Some(Digest::default()), machines: vec![m], ..Default::default() };
                let v = judge(&f, &mut State::default(), u64::from(FIRST + today) * DAY + 60);
                // Whether the hour that follows in the next year would have had enough.
                let after = today as usize * 144..(today as usize + 360) * 144;
                let most = cpu[after.clone()].iter().copied().fold(0.0, f32::max) / 100.0 * CORES as f32;
                let took = memory[after].iter().copied().fold(0.0, f32::max);
                if (average / 100.0 * f64::from(CORES) / 0.7).ceil() < f64::from(most) {
                    simple += 1;
                }
                let Some(Action::Resize { to_cores, to_memory_mib, .. }) = v.advice.iter().find(|a| a.kind == "large").map(|a| &a.action) else { continue };
                said += 1;
                freed += CORES - to_cores;
                if most > *to_cores as f32 || took > *to_memory_mib as f32 {
                    short += 1;
                }
            }
        }
        println!("| {kind} | {said} of {asked} | {:.1} | {short} | {simple} |", f64::from(freed) / f64::from(said.max(1)));
        all += said;
        bad += short;
        // What nobody could know, because it had not happened yet, does not count here.
        if !["yearly closing", "grows slowly"].contains(kind) {
            known += short;
        }
    }
    println!("| **All** | {all} | | {bad} | |\n");
    assert_eq!(known, 0, "a peak that was in its history was ignored");
    assert!(all > 100);
}

#[test]
fn a_clock_that_changes_and_a_machine_that_moved() {
    let mut d = Dice::new(7);
    let (cpu, memory) = use_of("nightly backup", &mut d);
    let now = |t: u32| u64::from(FIRST + t) * DAY;
    // It came from another node ten days ago, where its history stayed: nothing is said, but when.
    let g = digest(&kept(&cpu, &memory, 7200, 300, 310), None, 0, now(310));
    let m = |g| Machine { id: 100, name: "m".into(), cores: 8, memory_mib: MEMORY, status: "running".into(), digest: Some(g), ..Default::default() };
    let facts = |g| Facts { cores: 32, memory: 128 << 30, digest: Some(Digest::default()), machines: vec![m(g)], ..Default::default() };
    let v = judge(&facts(g), &mut State::default(), now(310) + 60);
    assert!(v.advice.is_empty() && v.unknown[0].from == Some(FIRST + 395), "{v:?}");
    // The clock went a year ahead, came back, and what it left there is ignored.
    let g = digest(&kept(&cpu, &memory, 7200, 5, 700), None, 0, now(300));
    assert_eq!(g.last(), Some(FIRST + 300));
    let mut days: Vec<(u32, f64)> = (0..300).map(|i| (FIRST + i, 500.0 + f64::from(i))).collect();
    days.extend((600..640).map(|i| (FIRST + i, 0.0)));
    let Outlook::Ends { mid, .. } = outlook(&days, 799.0, 850.0, now(299), false) else { panic!() };
    assert!((FIRST + 345..=FIRST + 355).contains(&mid));
}
