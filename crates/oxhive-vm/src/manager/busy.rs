//! How busy the processors of the node are. `sysinfo` leaves out the time that machines run, so a node
//! full of them looked almost idle.

use sysinfo::System;

/// Ticks since the node started.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Ticks {
    used: u64,
    total: u64,
}

impl Ticks {
    /// The first line of `/proc/stat`. The time of machines (`guest`) comes last and is already inside `user` and
    /// `nice`, so it is not added again. Waiting for a drive is not work. What the host of a node that is itself
    /// a machine took for others (`steal`) counts as used: it is not there for anybody here.
    fn read(stat: &str) -> Option<Self> {
        let line = stat.lines().next()?.strip_prefix("cpu ")?;
        let all: Vec<u64> = line.split_whitespace().map(str::parse).collect::<Result<_, _>>().ok()?;
        let [user, nice, system, idle, iowait, irq, softirq, steal] = *all.first_chunk()?;
        let used = user + nice + system + irq + softirq + steal;
        Some(Self { used, total: used + idle + iowait })
    }

    /// Those that wait may go back a little, says the kernel.
    fn since(self, before: Self) -> Option<f32> {
        let (used, total) = (self.used.saturating_sub(before.used), self.total.saturating_sub(before.total));
        (total > 0).then(|| (used as f32 / total as f32 * 100.0).min(100.0))
    }
}

/// Measures between two looks.
#[derive(Debug, Default)]
pub(super) struct Busy {
    before: Option<Ticks>,
    percent: f32,
}

impl Busy {
    /// Looks again, also for the processors of `sys`, which its processes are measured against.
    pub(super) fn look(&mut self, sys: &mut System) {
        crate::process::look_at_processors(sys);
        let now = if cfg!(target_os = "linux") { std::fs::read_to_string("/proc/stat").ok().and_then(|t| Ticks::read(&t)) } else { None };
        match now {
            Some(now) => {
                self.percent = self.before.and_then(|b| now.since(b)).unwrap_or(self.percent);
                self.before = Some(now);
            }
            None => self.percent = sys.global_cpu_usage(),
        }
    }

    /// From 0 to 100, of all the processors.
    pub(super) fn percent(&self) -> f32 {
        self.percent
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ten seconds of a node of two processors with two machines that work.
    const BEFORE: &str = "cpu  1211740 2204 460266 11574217 786412 0 139197 715890 992499 0\ncpu0 1 2 3 4 5 6 7 8 9 0\n";
    const AFTER: &str = "cpu  1213372 2204 460547 11574242 786436 0 139209 715950 994004 0\ncpu0 1 2 3 4 5 6 7 8 9 0\n";

    #[test]
    fn the_time_of_machines_counts_once() {
        let (a, b) = (Ticks::read(BEFORE).unwrap(), Ticks::read(AFTER).unwrap());
        assert_eq!((b.used - a.used, b.total - a.total), (1632 + 281 + 12 + 60, 1985 + 25 + 24));
        assert!((b.since(a).unwrap() - 97.6).abs() < 0.1);
    }

    #[test]
    fn what_cannot_be_measured_gives_nothing() {
        let a = Ticks::read(BEFORE).unwrap();
        assert_eq!(a.since(a), None);
        // A kernel that knows no `guest`, and what is not that line.
        assert_eq!(Ticks::read("cpu  1 2 3 4 5 6 7 8\n"), Some(Ticks { used: 27, total: 36 }));
        assert!(["", "cpu  1 2 3\n", "cpu  1 2 3 4 5 6 7 x\n", "cpu0 1 2 3 4 5 6 7 8\n"].iter().all(|t| Ticks::read(t).is_none()));
        // Only what waits went back.
        assert_eq!(Ticks { used: 10, total: 90 }.since(Ticks { used: 10, total: 100 }), None);
    }
}
