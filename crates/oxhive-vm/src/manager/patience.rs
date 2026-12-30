//! How long a QEMU that does not answer yet is waited for. It says nothing until all the memory of the machine is in its
//! place, and that depends on how much it is, on the node and on what else it does: while it advances, it is not stuck.

use crate::error::{Error, Result};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// `oxhive-ha` waits 15 s for an answer. By then it has heard either how it ended or that it goes on.
const ANSWER: Duration = Duration::from_secs(5);
/// Without advancing.
const PROTECTED: Duration = Duration::from_secs(12);
const OTHERS: Duration = Duration::from_secs(20);
/// Working without taking more memory: longer than this, it goes round in circles.
const CIRCLES: Duration = Duration::from_secs(120);
/// However much it advances, and however late we are: its guest may already be running, and taking memory, in a QEMU that answers nobody.
const MOST: Duration = Duration::from_secs(600);
/// What a slow node sets aside in a second, in MiB: a large machine may take longer than that.
const SLOWEST: u64 = 100;
/// Between two looks. With more than this, the service did not have the processor when it wanted it.
const LATE: Duration = Duration::from_secs(1);
/// Processor time, in ns. One that hangs wakes up now and then, and that is not work.
const WORK: u64 = 10_000_000;

pub(super) const CALLED_OFF: &str = "It was switched off before it had started";

/// The start of a machine that is under way, if there is one, and whether somebody has switched the machine off
/// meanwhile. Whoever does so does not wait for it: its guest has not run yet.
#[derive(Default)]
pub(super) struct Start {
    called_off: Mutex<Option<bool>>,
    /// How much memory its QEMU is setting aside for the cards of the machine before it answers, in MiB. 0 if it is not.
    aside: AtomicU64,
    answered: AtomicBool,
}

/// However it ends.
pub(super) struct Begun<'a>(&'a Start);

impl Drop for Begun<'_> {
    fn drop(&mut self) {
        *self.0.called_off.lock().unwrap() = None;
        self.0.set_aside(0);
    }
}

impl Start {
    /// With `op` held, so there is only one.
    pub(super) fn begin(&self) -> Begun<'_> {
        *self.called_off.lock().unwrap() = Some(false);
        self.answered.store(false, Ordering::SeqCst);
        Begun(self)
    }

    /// Whether there was one. It ends at once, unless it had just finished: `op` tells.
    pub(super) fn call_off(&self) -> bool {
        let mut start = self.called_off.lock().unwrap();
        if let Some(off) = start.as_mut() {
            *off = true;
        }
        start.is_some()
    }

    pub(super) fn is_under_way(&self) -> bool {
        self.called_off.lock().unwrap().is_some()
    }

    /// Its QEMU, for the first time.
    pub(super) fn has_answered(&self) {
        self.set_aside(0);
        self.answered.store(true, Ordering::SeqCst);
    }

    /// There is a start under way whose QEMU has not answered.
    pub(super) fn is_rising(&self) -> bool {
        self.is_under_way() && !self.answered.load(Ordering::SeqCst)
    }

    pub(super) fn is_called_off(&self) -> bool {
        *self.called_off.lock().unwrap() == Some(true)
    }

    /// Only with cards is all of it locked, so only then can it be said how far it is.
    pub(super) fn set_aside(&self, mib: u64) {
        self.aside.store(mib, Ordering::SeqCst);
    }

    pub(super) fn aside(&self) -> u64 {
        self.aside.load(Ordering::SeqCst)
    }

    pub(super) fn require_wanted(&self) -> Result<()> {
        if self.is_called_off() { Err(Error::conflict(CALLED_OFF)) } else { Ok(()) }
    }
}

#[derive(Clone, Copy, Default)]
struct Seen {
    ran: u64,
    /// In KiB, wherever it is counted: the one that is locked for a card is also resident, but growing is enough.
    memory: u64,
}

fn read(pid: u32, file: &str) -> String {
    std::fs::read_to_string(format!("/proc/{pid}/{file}")).unwrap_or_default()
}

fn kib(status: &str, name: &str) -> u64 {
    status.lines().find_map(|l| l.strip_prefix(name)?.split_whitespace().next()?.parse().ok()).unwrap_or(0)
}

/// How much memory of a program is locked in its place, in KiB.
pub(super) fn kept(pid: u32) -> u64 {
    kib(&read(pid, "status"), "VmLck:")
}

fn look(pid: u32) -> Seen {
    let status = read(pid, "status");
    // Of its first thread, which does everything until it answers but touching the memory.
    let ran = read(pid, "schedstat").split_whitespace().next().and_then(|n| n.parse().ok()).unwrap_or(0);
    Seen { ran, memory: ["VmRSS:", "VmLck:", "HugetlbPages:"].iter().map(|n| kib(&status, n)).sum() }
}

/// Where the system does not say how it goes, the limits count from the start.
pub(super) struct Patience {
    pid: u32,
    protected: bool,
    most: Duration,
    begun: Instant,
    seen: Seen,
    advanced: Instant,
    grew: Instant,
    looked: Instant,
}

impl Patience {
    pub(super) fn new(pid: u32, protected: bool, memory_mib: u64) -> Self {
        let now = Instant::now();
        Self { pid, protected, most: MOST + Duration::from_secs(memory_mib / SLOWEST), begun: now, seen: Seen::default(), advanced: now, grew: now, looked: now }
    }

    /// Several times each second.
    pub(super) fn look(&mut self) {
        let now = Instant::now();
        self.was_away(now);
        self.note(look(self.pid), now);
    }

    /// On a node with too much to do it is this service that comes late, to look and to hear the answer. That time
    /// does not count against a QEMU that may have been ready all along.
    fn was_away(&mut self, now: Instant) {
        let late = (now - self.looked).saturating_sub(LATE);
        (self.looked, self.advanced) = (now, (self.advanced + late).min(now));
    }

    fn note(&mut self, s: Seen, now: Instant) {
        if s.memory > self.seen.memory {
            (self.advanced, self.grew) = (now, now);
        } else if s.ran >= self.seen.ran + WORK && now < self.grew + CIRCLES {
            self.advanced = now;
        } else {
            return;
        }
        self.seen = Seen { ran: s.ran, memory: self.seen.memory.max(s.memory) };
    }

    #[cfg(all(test, target_os = "linux"))]
    pub(super) fn pretend(&mut self) {
        self.advanced = Instant::now();
    }

    /// It is going to take longer than an answer, and just now it was advancing.
    pub(super) fn goes_on(&self) -> bool {
        self.begun.elapsed() >= ANSWER && self.advanced.elapsed() < Duration::from_secs(2)
    }

    fn is_too_long(&self, now: Instant) -> bool {
        now - self.begun >= self.most
    }

    /// Until `told` that it goes on, somebody waits for the answer.
    pub(super) fn is_over(&self, told: bool) -> bool {
        self.is_too_long(Instant::now()) || match (self.protected, told) {
            (true, false) => self.begun.elapsed() >= PROTECTED,
            (true, true) => self.advanced.elapsed() >= PROTECTED,
            (false, _) => self.advanced.elapsed() >= OTHERS,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_advances_is_waited_for() {
        let mut p = Patience::new(0, true, 1024);
        let at = |s: u64| p.begun + Duration::from_secs(s);
        let (t1, t100, t130, t200, t400) = (at(1), at(100), at(130), at(200), at(400));
        let ms = |n: u64| n * 1_000_000;
        p.note(Seen { ran: ms(50), memory: 1_000 }, t1);
        assert!(p.advanced == t1 && p.grew == t1);
        // It wakes up now and then.
        p.note(Seen { ran: ms(55), memory: 1_000 }, t100);
        assert!(p.advanced == t1);
        // Little by little is also work.
        p.note(Seen { ran: ms(61), memory: 900 }, t100);
        assert!(p.advanced == t100 && p.grew == t1);
        p.note(Seen { ran: ms(9_000), memory: 1_000 }, t130);
        assert!(p.advanced == t100, "it goes round in circles");
        p.note(Seen { ran: ms(9_000), memory: 1_004 }, t200);
        assert!(p.advanced == t200 && p.grew == t200);
        p.note(Seen { ran: ms(9_000), memory: 1_004 }, t400);
        assert!(p.advanced == t200);
    }

    #[test]
    fn it_does_not_pay_for_our_being_late() {
        let mut p = Patience::new(0, false, 1024);
        let begun = p.begun;
        let at = |ms: u64| begun + Duration::from_millis(ms);
        p.was_away(at(200));
        p.was_away(at(1_100));
        assert!(p.advanced == begun);
        p.was_away(at(5_100));
        assert!(p.advanced == at(3_000), "of four seconds, three were ours");
        p.was_away(at(5_300));
        assert!(p.advanced == at(3_000) && p.looked == at(5_300));
    }

    #[test]
    fn it_has_an_end_although_it_advances() {
        for (mib, seconds) in [(1024, 610), (1 << 20, 600 + 10_485)] {
            let mut p = Patience::new(0, false, mib);
            let at = |s: u64| p.begun + Duration::from_secs(s);
            let (before, end) = (at(seconds - 1), at(seconds));
            // Its guest takes a little more each time, and we come late to see it.
            p.was_away(before);
            p.note(Seen { ran: 1, memory: 5 }, before);
            assert!(p.advanced == before && !p.is_too_long(before) && p.is_too_long(end), "{mib} MiB");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_system_says_how_it_goes() {
        let run = |what: &str| std::process::Command::new("sh").args(["-c", what]).spawn().unwrap();
        let (mut busy, mut idle) = (run("while :; do :; done"), run("exec sleep 60"));
        std::thread::sleep(Duration::from_millis(500));
        let before = (look(busy.id()), look(idle.id()));
        assert!(before.0.memory > 0 && before.1.memory > 0);
        std::thread::sleep(Duration::from_secs(1));
        let after = (look(busy.id()), look(idle.id()));
        for c in [&mut busy, &mut idle] {
            c.kill().unwrap();
            c.wait().unwrap();
        }
        assert!(after.0.ran >= before.0.ran + WORK && after.1.ran < before.1.ran + WORK);
    }
}
