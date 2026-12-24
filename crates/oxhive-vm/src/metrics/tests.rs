use super::*;
use std::path::PathBuf;

/// The same every time.
struct Dice(u64);
impl Dice {
    fn roll(&mut self, n: u64) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 33) % n
    }
}

struct Folder(PathBuf);
impl Folder {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("oxhive-metrics-{}", crate::auth::random_hex(6).unwrap()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    fn file(&self) -> PathBuf {
        self.0.join("metrics.bin")
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn flush(s: &Series, path: &Path) {
    s.flush(&mut s.disk.try_lock().unwrap(), path).unwrap();
}
fn read(s: &Series, path: &Path, range: usize, now: u64) -> Points {
    s.read(&mut s.disk.try_lock().unwrap(), path, range, now).unwrap()
}

const START: u64 = 1_800_000_000;

type Sample = (u64, Vec<(Metric, f64, f64)>);

/// Samples every few seconds, with gaps, and some metrics only at times.
fn samples(dice: &mut Dice, from: u64, count: usize, most: u64) -> Vec<Sample> {
    let mut now = from;
    (0..count)
        .map(|_| {
            now += if dice.roll(400) == 0 { dice.roll(90_000) } else { 1 + dice.roll(most) };
            let mut v = vec![(Cpu, dice.roll(100_000) as f64 / 1000.0, 2.0), (Memory, dice.roll(1 << 40) as f64, 2.0)];
            if dice.roll(3) == 0 {
                v.push((ReadTime, dice.roll(5000) as f64 / 100.0, 1.0 + dice.roll(300) as f64));
            }
            (now, v)
        })
        .collect()
}

/// What `read` has to say, from the samples themselves.
fn naive(all: &[Sample], range: usize, now: u64) -> Points {
    let (_, tier, group, count) = RANGES[range];
    let step = u64::from(TIERS[tier].step * group);
    let first = now / step + 1 - u64::from(count);
    let mut sums = vec![[(0f64, 0f64, f64::MIN); M]; count as usize];
    for (at, values) in all.iter().filter(|(at, _)| at / step >= first && at / step <= now / step) {
        for (m, v, w) in values {
            let c = &mut sums[(at / step - first) as usize][*m as usize];
            *c = (c.0 + v * w, c.1 + w, c.2.max(*v));
        }
    }
    let values = sums.iter().map(|p| p.map(|(sum, w, high)| (w > 0.0).then(|| ((sum / w) as f32, high as f32)))).collect();
    Points { step: step as u32, from: first * step, values }
}

/// Up to the rounding of what goes through a file or joins several records.
fn same(a: &Points, b: &Points) {
    assert_eq!((a.step, a.from, a.values.len()), (b.step, b.from, b.values.len()));
    for (i, (x, y)) in a.values.iter().flatten().zip(b.values.iter().flatten()).enumerate() {
        match (x, y) {
            (None, None) => {}
            (Some(x), Some(y)) => assert!((x.0 - y.0).abs() <= y.0.abs() * 2e-6 && x.1 == y.1, "{i}: {x:?} {y:?}"),
            _ => panic!("{i}: {x:?} {y:?}"),
        }
    }
}

#[test]
fn every_resolution_says_the_same_as_all_the_samples() {
    let (dir, mut dice) = (Folder::new(), Dice(1));
    let s = Series::default();
    // Some 14 months, thicker at the end.
    let mut all = samples(&mut dice, START, 60_000, 1200);
    // And three days off, so that the days of the year have a gap too.
    let recent = samples(&mut dice, all.last().unwrap().0 + 3 * 86400, 30_000, 8);
    all.extend(recent);
    for (i, (now, v)) in all.iter().enumerate() {
        s.add(*now, v);
        if i % 150 == 0 {
            flush(&s, &dir.file());
        }
    }
    let now = all.last().unwrap().0;
    assert!(now - START > 400 * 86400);
    for (range, (_, _, group, _)) in RANGES.iter().enumerate() {
        let (got, want) = (read(&s, &dir.file(), range, now), naive(&all, range, now));
        same(&got, &want);
        // Where a point is a single record there is nothing to round.
        if *group == 1 {
            assert_eq!(got, want);
        }
        assert!(want.values.iter().flatten().any(Option::is_some) && want.values.iter().any(|p| p[0].is_none()), "gaps and values");
    }
    // A year later it still takes what it took on the first day.
    assert_eq!(std::fs::metadata(dir.file()).unwrap().len(), FILE_SIZE);
    assert_eq!(FILE_SIZE, 1_543_768);
}

#[test]
fn a_restart_goes_on_where_it_was() {
    let (dir, mut dice) = (Folder::new(), Dice(2));
    let mut s = Series::default();
    let all = samples(&mut dice, START, 20_000, 60);
    for (i, (now, v)) in all.iter().enumerate() {
        s.add(*now, v);
        if i % 700 == 699 {
            flush(&s, &dir.file());
            s = Series::default();
            // It may already be measuring before it reads what there was.
        }
    }
    let now = all.last().unwrap().0;
    for range in 0..RANGES.len() {
        same(&read(&s, &dir.file(), range, now), &naive(&all, range, now));
    }
}

/// Each part of the drive may have the new contents or the old ones, and one of them is cut
/// anywhere: what was written the time before is all there, and nothing is made up.
#[test]
fn a_power_cut_loses_only_the_last_samples() {
    let (dir, mut dice) = (Folder::new(), Dice(3));
    let cut = dir.0.join("cut.bin");
    let s = Series::default();
    let all = samples(&mut dice, START, 12_000, 20);
    let (mut old, mut safe, mut at) = (vec![], 0, 0);
    for (i, (now, v)) in all.iter().enumerate() {
        s.add(*now, v);
        if i % 60 != 59 {
            continue;
        }
        flush(&s, &dir.file());
        let new = std::fs::read(dir.file()).unwrap();
        if !old.is_empty() && dice.roll(4) == 0 {
            let changed: Vec<usize> = (0..new.len().div_ceil(512)).filter(|i| new[i * 512..].iter().take(512).ne(old[i * 512..].iter().take(512))).collect();
            assert!(changed.len() < 40, "it writes little: {}", changed.len());
            let mut mixed: Vec<u8> = old.clone();
            for sector in &changed {
                let begin = sector * 512;
                let end = match dice.roll(5) { 0 | 1 => begin, 2 => begin + dice.roll(512) as usize, _ => begin + 512 };
                let end = end.min(new.len());
                mixed[begin..end].copy_from_slice(&new[begin..end]);
            }
            std::fs::write(&cut, mixed).unwrap();
            let after = Series::default();
            for range in 0..RANGES.len() {
                let (got, want) = (read(&after, &cut, range, *now), read(&s, &dir.file(), range, *now));
                let safe_only = naive(&all[..=at], range, *now);
                for (p, ((g, w), before)) in got.values.iter().zip(&want.values).zip(&safe_only.values).enumerate() {
                    let ends = got.from + (p as u64 + 1) * u64::from(got.step);
                    for m in 0..M {
                        assert!(g[m].is_some() || before[m].is_none(), "range {range}, point {p}: lost what was safe");
                        if ends <= safe {
                            assert_eq!(g[m], w[m], "range {range}, point {p}");
                        } else if let Some(g) = g[m] {
                            assert!(w[m].is_some_and(|w| g.1 <= w.1), "range {range}, point {p}: made up");
                        }
                    }
                }
            }
            // And it can be used.
            after.add(now + 5, &[(Cpu, 1.0, 1.0)]);
            flush(&after, &cut);
        }
        (old, safe, at) = (new, *now, i);
    }
}

#[test]
fn a_damaged_file_starts_again() {
    let dir = Folder::new();
    for junk in [vec![], vec![7; 100], vec![7; FILE_SIZE as usize]] {
        std::fs::write(dir.file(), junk).unwrap();
        let s = Series::default();
        s.add(START, &[(Cpu, 5.0, 1.0)]);
        flush(&s, &dir.file());
        let p = read(&Series::default(), &dir.file(), 0, START);
        assert_eq!(p.values.last().unwrap()[0], Some((5.0, 5.0)));
        assert_eq!(p.values.iter().flatten().flatten().count(), 1);
    }
}

#[test]
fn the_clock_can_go_anywhere() {
    let (dir, path) = (Folder::new(), "metrics.bin");
    let path = dir.0.join(path);
    let s = Series::default();
    let feed = |from: u64, secs: u64, value: f64| {
        for t in (from..from + secs).step_by(2) {
            s.add(t, &[(Cpu, value, 2.0)]);
            if t % 300 < 2 {
                flush(&s, &path);
            }
        }
    };
    let day = START - START % 86400;
    feed(day, 7200, 10.0);
    // A moment to the next year and to the last century, and back.
    feed(day + 7200 + 400 * 86400, 20, 99.0);
    feed(1000, 20, 99.0);
    feed(day + 7200, 3600, 20.0);
    // Ten minutes are measured twice, as when the clock is put right.
    feed(day + 10200, 3600, 30.0);
    let now = day + 13799;
    for (range, (_, _, _, count)) in RANGES.iter().enumerate() {
        let p = read(&s, &path, range, now);
        assert_eq!(p.values.len(), *count as usize);
        let seen: Vec<f32> = p.values.iter().filter_map(|v| Some(v[0]?.1)).collect();
        assert!(!seen.is_empty() && seen.iter().all(|v| [10.0, 20.0, 30.0].contains(v)), "nothing of the other times: {seen:?}");
        assert_eq!(p.values.last().unwrap()[0].unwrap().1, 30.0);
    }
    let hour = read(&s, &path, 0, now);
    assert!(hour.values.iter().all(|v| v[0].is_some()), "no gap where it went back");
    // With the clock in the past, what is ahead is not shown.
    assert!(read(&s, &path, 0, day + 3599).values.iter().flatten().flatten().all(|v| *v == (10.0, 10.0)));
}

#[test]
fn what_was_not_measured_is_not_zero() {
    let (dir, s) = (Folder::new(), Series::default());
    s.add(START, &[(Cpu, f64::NAN, 1.0), (Memory, -1.0, 1.0), (Space, 3.0, 0.0)]);
    flush(&s, &dir.file());
    assert!(!dir.file().exists(), "nothing to write");
    s.add(START, &[(Cpu, 0.0, 1.0)]);
    s.add(START + 40, &[(NetIn, 8.0, 10.0)]);
    let p = read(&s, &dir.file(), 0, START + 40);
    let tail: Vec<_> = p.values[p.values.len() - 5..].iter().map(|v| (v[Cpu as usize].map(|v| v.0), v[NetIn as usize].map(|v| v.0))).collect();
    assert_eq!(tail, [(Some(0.0), None), (None, None), (None, None), (None, None), (None, Some(8.0))]);
}

#[test]
fn a_drive_that_fails_only_loses_what_does_not_fit_in_memory() {
    let dir = Folder::new();
    let s = Series::default();
    let nowhere = dir.0.join("gone").join("metrics.bin");
    for t in (0..86400).step_by(5) {
        s.add(START + t, &[(Cpu, 1.0, 5.0)]);
        if t % 300 == 0 {
            assert!(s.flush(&mut s.disk.try_lock().unwrap(), &nowhere).is_err());
        }
    }
    assert!(s.memory.lock().unwrap().waiting.len() <= T * WAITING);
    // It comes back.
    flush(&s, &dir.file());
    assert!(s.memory.lock().unwrap().waiting.is_empty());
    let p = read(&Series::default(), &dir.file(), 0, START + 86399);
    assert!(p.values.iter().skip(1).all(|v| v[0] == Some((1.0, 1.0))));
}

#[tokio::test]
async fn nobody_waits_for_a_drive_that_hangs() {
    let (dir, s) = (Folder::new(), Arc::new(Series::default()));
    let (free, stuck) = std::sync::mpsc::channel::<()>();
    let hung = { let s = s.clone(); tokio::spawn(async move { s.on_disk(move |_, _| Ok(stuck.recv())).await.is_err() }) };
    tokio::task::yield_now().await;
    let begun = std::time::Instant::now();
    s.add(START, &[(Cpu, 1.0, 1.0)]);
    assert!(begun.elapsed() < Duration::from_millis(500));
    assert!(s.points(&dir.file(), 0, START).await.is_err() && hung.await.unwrap());
    drop(free);
    assert!(s.points(&dir.file(), 0, START).await.is_ok());
    // Once closed it leaves nothing behind.
    s.hold().await.unwrap().end();
    s.save(&dir.file()).await.unwrap();
    assert!(!dir.file().exists());
}
