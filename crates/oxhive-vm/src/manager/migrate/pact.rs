//! Who has the machine after a crash in the middle of a hand-over.
//!
//! While the machine is stopped nobody waits for a disk. Before that, each side records what it may
//! do (`Promised`, `Armed`) next to a seal that is not broken yet. The source breaks its seal just
//! before it tells the target to start the machine, and the target breaks its own just before it
//! starts it. The disk gets them a moment later, so only a node that loses its power in that moment
//! does not know what it did; and then it does not guess: it asks the other one.
//!
//! If the disks are the same for both (`stay.rs`), what the target did is in them whoever has the
//! machine, so nothing is lost if it goes back. But then the memory that the source still has is
//! older than its disks, and it must never go on with it: it starts from them.
//!
//! A target that broke its seal and then could not start the machine gives it back whole, with its memory, only if it
//! *knows* that it did not run: its QEMU answered with an error, and has ended. It knows it until its server
//! restarts, and nothing says it on disk before `Refused` does. Not having an answer is not knowing it.

use super::Stage::{self, *};

const SEAL: usize = 512;
const BROKEN: &[u8] = b"owned";

/// What a side knows it did, from its own disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Did {
    No,
    Yes,
    /// The node started again since, and what it had not written yet was lost.
    Unsure,
}

/// `same_boot`: nothing that was written can have been lost, because the node did not go down.
pub fn did(broken: bool, same_boot: bool) -> Did {
    match (broken, same_boot) {
        (true, _) => Did::Yes,
        (false, true) => Did::No,
        (false, false) => Did::Unsure,
    }
}

/// How a source that had `Promised` goes on after a restart.
pub fn source_returns(did: Did) -> Stage {
    match did {
        Did::Yes => HandedOver,
        Did::No => Copying,
        Did::Unsure => Promised,
    }
}

/// How an `Armed` target goes on after a restart. `alive`: the QEMU with its memory is still there.
pub fn target_returns(did: Did, alive: bool) -> Stage {
    match did {
        Did::Yes => Owned,
        Did::No if !alive => Refused,
        _ => Armed,
    }
}

/// What the target does when it is asked.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Act {
    /// It is ours: start it if it is not running.
    Take,
    /// It never ran here and never will.
    Refuse,
    /// It may have run here, and the source does not know whether it told us to.
    Unknown,
}

/// The source has handed it over. `usable`: everything is here and can go on where it was.
pub fn on_go(did: Did, usable: bool) -> Act {
    match did {
        // The source says that it is ours, and it may have run: it is as if it had been switched off here.
        Did::Yes | Did::Unsure => Act::Take,
        Did::No if usable => Act::Take,
        Did::No => Act::Refuse,
    }
}

/// The source does not know whether it handed it over.
pub fn on_back(did: Did, stays: bool) -> Act {
    match did {
        Did::Yes => Act::Take,
        // It does not run anywhere: both nodes went down.
        Did::Unsure if stays => Act::Refuse,
        Did::Unsure => Act::Unknown,
        Did::No => Act::Refuse,
    }
}

/// Whether a target that gives the machine back may have changed the disks that the source uses.
pub fn may_have_written(did: Did, stays: bool) -> bool {
    stays && did != Did::No
}

/// What the source can do with a machine that the target gives back. `failed`: the QEMU of the target answered the first
/// order to run with an error. `alive`: that QEMU is still there.
pub fn never_ran(failed: bool, alive: bool) -> bool {
    failed && !alive
}

/// Of a disk that is slow to grow files: breaking the seal is one write over what is already there.
pub fn new_seal(path: &std::path::Path) -> anyhow::Result<()> {
    std::fs::write(path, [b'-'; SEAL])?;
    super::sync_file(path)
}

/// Not on disk until `sync_file`, but whoever reads it from now on sees it, unless the node goes down.
pub fn break_seal(path: &std::path::Path) -> anyhow::Result<()> {
    use std::io::Write;
    let mut sector = [b'-'; SEAL];
    sector[..BROKEN.len()].copy_from_slice(BROKEN);
    Ok(std::fs::OpenOptions::new().write(true).open(path)?.write_all(&sector)?)
}

pub fn is_broken(path: &std::path::Path) -> anyhow::Result<bool> {
    use anyhow::Context;
    match std::fs::read(path) {
        Ok(b) => Ok(b.starts_with(BROKEN)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e).with_context(|| format!("cannot read {}", path.display())),
    }
}

/// Changes each time the node starts. Elsewhere it is when it started, which moves with its clock:
/// at worst a node believes that it went down, and asks.
pub fn boot() -> String {
    let id = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap_or_default();
    if id.trim().is_empty() { sysinfo::System::boot_time().to_string() } else { id.trim().into() }
}

pub fn same_boot(then: &str) -> bool {
    let now = boot();
    now == then || matches!((now.parse::<u64>(), then.parse::<u64>()), (Ok(a), Ok(b)) if a.abs_diff(b) <= 3)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashSet, VecDeque};

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    enum Msg {
        Go,
        Back,
        Abort,
        Owned,
        Started,
        Refused,
        Stale,
    }
    const MSGS: [Msg; 7] = [Msg::Go, Msg::Back, Msg::Abort, Msg::Owned, Msg::Started, Msg::Refused, Msg::Stale];

    /// Each side: what it has in memory if its server lives, what is on its disk, and what its
    /// system has not written yet.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    struct Side {
        up: bool,
        stage: Stage,
        disk: Stage,
        broken: bool,
        broken_on_disk: bool,
        same_boot: bool,
        qemu: bool,
        running: bool,
        stale: bool,
        /// Only in memory, at the target: it was taken here, and nobody has told its QEMU to run yet.
        fresh: bool,
        /// Only in memory, at the target: its QEMU answered that it cannot run.
        failed: bool,
    }

    /// Faults put in on purpose, which have to be noticed.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    enum Wrong {
        Nothing,
        /// `Refused` is written with the QEMU still there.
        EarlyRecord,
        /// No answer to the order to run is taken as if it had failed.
        SilenceIsNo,
        /// The answer goes out before the record is safe on the disk.
        EarlyAnswer,
        /// The server believes after a restart that it did not run.
        Remembers,
    }

    impl Side {
        fn new(stage: Stage, running: bool) -> Self {
            Side { up: true, stage, disk: stage, broken: false, broken_on_disk: false, same_boot: true, qemu: true, running, stale: false, fresh: false, failed: false }
        }
        fn did(&self) -> Did {
            did(self.broken, self.same_boot)
        }
        fn record(&mut self, stage: Stage) {
            (self.stage, self.disk) = (stage, stage);
        }
        fn power_cut(&mut self) {
            (self.up, self.qemu, self.running, self.same_boot) = (false, false, false, false);
            self.broken = self.broken_on_disk;
            (self.fresh, self.failed) = (false, false);
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    struct World {
        a: Side,
        b: Side,
        /// On their way. They can be lost, repeated, and arrive in any order.
        net: u8,
        /// The disks and the memory got there whole.
        complete: bool,
        /// It ran at the target, so going back to the source loses what it did.
        ran: bool,
        /// Nodes that lost their power.
        cuts: u8,
        /// The disks are the same for both.
        stays: bool,
        wrong: Wrong,
    }

    impl World {
        fn has(&self, m: Msg) -> bool {
            self.net & 1 << m as u8 != 0
        }
        fn send(mut self, m: Msg) -> Self {
            self.net |= 1 << m as u8;
            self
        }

        fn keep_stale(&mut self) {
            self.a.stale = true;
            self.a.record(Kept);
        }

        fn refuse(&mut self) {
            let ran = !never_ran(self.b.failed, self.b.qemu);
            self.b.stale |= ran && self.stays && matches!(self.b.stage, Owned | Started) || ran && may_have_written(self.b.did(), self.stays);
            self.b.failed = false;
            (self.b.qemu, self.b.running) = (false, false);
            self.b.record(Refused);
        }

        /// What only people do, following what they are told.
        fn decisions(&self) -> Vec<World> {
            let (mut out, a, b) = (vec![], self.a, self.b);
            if self.stays && a.up && matches!(a.stage, Promised | HandedOver) && !b.up && !b.qemu {
                let mut w = *self;
                w.keep_stale();
                out.push(w);
            }
            if self.stays && b.up && b.stage == Owned && !b.qemu {
                let mut w = *self;
                w.refuse();
                out.push(w);
            }
            out
        }

        fn check(&self) {
            assert!(!(self.a.running && self.b.running), "both run: {self:?}");
            // With the same disks, it woke up with a memory that is older than them.
            assert!(!(self.ran && self.a.running), "what it did at the target is lost: {self:?}");
            // It was told to run, and may still write.
            assert!(!(self.a.running && self.b.qemu && self.b.broken), "the source goes on and the QEMU of the target is there: {self:?}");
            assert!(!(self.b.running && matches!(self.a.stage, Copying | Kept)), "the source has it too: {self:?}");
            assert!(self.complete || !matches!(self.b.stage, Owned | Started), "the target takes half a copy: {self:?}");
            // Whoever deletes its copy knows that the other one is good.
            assert!(!(self.a.stage == Moved && self.b.disk == Refused), "nobody has it: {self:?}");
            assert!(self.stays || !(self.b.disk == Refused && self.ran), "the target deletes a machine that ran there: {self:?}");
        }

        /// Everything that can happen next, apart from what breaks.
        fn steps(&self) -> Vec<World> {
            let mut out = vec![];
            let mut to = |f: &dyn Fn(&mut World)| {
                let mut w = *self;
                f(&mut w);
                if w != *self {
                    out.push(w);
                }
            };
            let (a, b) = (self.a, self.b);
            if a.up {
                match a.stage {
                    Copying if a.running => {
                        // First the target records that it may be told, and then the source that it may tell it.
                        if b.up && b.stage == Arriving {
                            to(&|w| w.b.record(Armed));
                        }
                        if a.disk == Copying && b.stage == Armed {
                            to(&|w| w.a.disk = Promised);
                        }
                        // Only then it stops the machine and copies the rest.
                        if a.disk == Promised {
                            to(&|w| w.a.running = false);
                        }
                        // Or it gives up, also with the promise on disk, and without having stopped it.
                        to(&|w| w.a.record(Kept));
                    }
                    Copying => {
                        to(&|w| w.a.record(Kept));
                        // `Promised` on disk is `Copying` in memory: only now does it change its mind.
                        if a.qemu && b.up && b.stage == Armed && b.qemu {
                            to(&|w| w.complete = true);
                        }
                        if self.complete && a.disk == Promised && a.same_boot && b.up && b.stage == Armed && b.qemu && b.did() == Did::No {
                            to(&|w| (w.a.broken, w.a.stage) = (true, HandedOver));
                        }
                    }
                    Promised => {
                        to(&|w| *w = w.send(Msg::Back));
                        if self.has(Msg::Refused) {
                            to(&|w| w.a.record(Kept));
                        }
                        if self.has(Msg::Stale) {
                            to(&|w| w.keep_stale());
                        }
                        if self.has(Msg::Owned) {
                            to(&|w| w.a.record(HandedOver));
                        }
                    }
                    HandedOver => {
                        to(&|w| *w = w.send(Msg::Go));
                        if self.has(Msg::Refused) {
                            to(&|w| w.a.record(Kept));
                        }
                        if self.has(Msg::Stale) {
                            to(&|w| w.keep_stale());
                        }
                        if self.has(Msg::Started) {
                            to(&|w| w.a.record(Moved));
                        }
                    }
                    Kept => {
                        if a.qemu && a.stale {
                            to(&|w| w.a.qemu = false);
                        } else if a.qemu {
                            to(&|w| w.a.running = true);
                        } else if self.stays {
                            // Somebody starts it from its disks: they have it all.
                            to(&|w| (w.a.qemu, w.a.running, w.a.stale, w.ran) = (true, true, false, false));
                        }
                        to(&|w| *w = w.send(Msg::Abort));
                    }
                    _ => {}
                }
                if a.broken {
                    to(&|w| w.a.broken_on_disk = true);
                }
            } else {
                to(&|w| {
                    w.a.up = true;
                    w.a.stage = if w.a.disk == Promised { source_returns(w.a.did()) } else { w.a.disk };
                    w.a.disk = w.a.stage;
                });
            }
            if b.up {
                let take = |w: &mut World| {
                    w.b.fresh = w.b.qemu && w.b.did() == Did::No;
                    (w.b.stage, w.b.broken) = (Owned, true);
                };
                // Its connection ended, or the source gave up: it deletes what arrived.
                if b.stage == Arriving && (!a.up || a.stage != Copying) {
                    to(&|w| {
                        w.b.qemu = false;
                        w.b.record(Refused);
                    });
                }
                if b.stage == Armed {
                    let mut act = |m: Msg, act: Act| {
                        if self.has(m) {
                            match act {
                                Act::Take => to(&|w| take(w)),
                                Act::Refuse => to(&|w| w.refuse()),
                                Act::Unknown => {}
                            }
                        }
                    };
                    act(Msg::Go, on_go(b.did(), b.qemu && self.complete));
                    act(Msg::Back, on_back(b.did(), self.stays));
                    if self.has(Msg::Abort) {
                        to(&|w| w.b.record(Refused));
                    }
                }
                if b.stage == Owned {
                    if b.qemu && !b.failed {
                        to(&|w| (w.b.running, w.b.fresh, w.ran) = (true, false, true));
                    }
                    // A disk that cannot be opened. If it is not known that nothing ran before, it is a QEMU that ended.
                    if b.qemu && b.fresh {
                        to(&|w| (w.b.fresh, w.b.failed) = (false, true));
                    }
                    if b.failed && b.qemu {
                        to(&|w| w.b.qemu = false);
                    }
                    if b.failed && (!b.qemu || self.wrong == Wrong::EarlyRecord) {
                        if self.wrong == Wrong::EarlyAnswer {
                            to(&|w| (w.b.stage, w.b.failed) = (Refused, false));
                        } else if self.wrong == Wrong::EarlyRecord {
                            to(&|w| w.b.record(Refused));
                        } else {
                            to(&|w| w.refuse());
                        }
                    }
                    if self.wrong == Wrong::SilenceIsNo && b.running {
                        to(&|w| (w.b.qemu, w.b.running, w.b.failed) = (false, false, true));
                    }
                    if b.running || !b.qemu && !b.failed {
                        to(&|w| w.b.record(Started));
                    }
                    if self.has(Msg::Back) {
                        to(&|w| *w = w.send(Msg::Owned));
                    }
                }
                if self.stays && matches!(b.stage, Owned | Started) && !b.qemu && !b.failed {
                    if self.has(Msg::Abort) {
                        to(&|w| w.refuse());
                    }
                    // Started again there: only once the source is out of it.
                    if b.stage == Started && matches!(a.disk, Moved) {
                        to(&|w| (w.b.qemu, w.b.running, w.ran) = (true, true, true));
                    }
                }
                if b.stage == Started && self.has(Msg::Back) {
                    to(&|w| *w = w.send(Msg::Owned));
                }
                if b.stage == Started && self.has(Msg::Go) {
                    to(&|w| *w = w.send(Msg::Started));
                }
                if b.stage == Refused && [Msg::Go, Msg::Back, Msg::Abort].iter().any(|m| self.has(*m)) {
                    to(&|w| *w = w.send(if w.b.stale { Msg::Stale } else { Msg::Refused }));
                }
                if b.broken {
                    to(&|w| w.b.broken_on_disk = true);
                }
            } else {
                to(&|w| {
                    w.b.up = true;
                    w.b.failed = w.wrong == Wrong::Remembers && w.b.disk == Owned && !w.b.qemu;
                    w.b.stage = match w.b.disk {
                        Armed => target_returns(w.b.did(), w.b.qemu),
                        // It deletes what arrived, and knows nothing of it.
                        Arriving => Refused,
                        s => s,
                    };
                    w.b.disk = w.b.stage;
                });
            }
            out
        }

        fn faults(&self) -> Vec<World> {
            let mut out: Vec<World> = MSGS.iter().filter(|m| self.has(**m)).map(|m| World { net: self.net & !(1 << *m as u8), ..*self }).collect();
            let mut to = |f: &dyn Fn(&mut World)| {
                let mut w = *self;
                f(&mut w);
                out.push(w);
            };
            // The server alone, its QEMU alone, and the whole node.
            to(&|w| w.a.up = false);
            to(&|w| (w.b.up, w.b.fresh, w.b.failed) = (false, false, false));
            to(&|w| (w.a.qemu, w.a.running) = (false, false));
            to(&|w| (w.b.qemu, w.b.running) = (false, false));
            to(&|w| {
                w.a.power_cut();
                w.cuts |= 1;
            });
            to(&|w| {
                w.b.power_cut();
                w.cuts |= 2;
            });
            out
        }

        fn settled(&self) -> bool {
            self.a.up && self.b.up && (self.a.stage == Moved && self.b.stage == Started || self.a.stage == Kept && self.b.stage == Refused)
        }
    }

    /// Every order of messages, crashes, power cuts and restarts.
    #[test]
    fn never_two_never_lost_and_always_an_end() {
        assert!(explore(false, Wrong::Nothing) > 0, "without a common disk, sometimes a person has to decide");
    }

    #[test]
    fn with_the_same_disks_nobody_has_to_decide() {
        assert_eq!(explore(true, Wrong::Nothing), 0);
    }

    /// What gives the machine back to the source rests on these: without any of them, it would be noticed.
    #[test]
    fn giving_it_back_after_a_failed_start_has_to_be_done_in_order() {
        for (wrong, says) in [(Wrong::EarlyRecord, "the QEMU of the target is there"), (Wrong::SilenceIsNo, "is lost"), (Wrong::EarlyAnswer, ""), (Wrong::Remembers, "")] {
            let found: Vec<String> = [false, true].into_iter().filter_map(|stays| {
                let e = std::panic::catch_unwind(|| explore(stays, wrong)).err()?;
                Some(e.downcast_ref::<String>().cloned().unwrap_or_default())
            }).collect();
            println!("{wrong:?}: {found:?}");
            assert!(found.iter().any(|f| f.contains(says)), "{wrong:?} is not noticed: {found:?}");
        }
    }

    /// Returns in how many states only a person can go on.
    fn explore(stays: bool, wrong: Wrong) -> usize {
        let start = World { a: Side::new(Copying, true), b: Side::new(Arriving, false), net: 0, complete: false, ran: false, cuts: 0, stays, wrong };
        let (mut seen, mut next) = (HashSet::from([start]), VecDeque::from([start]));
        while let Some(w) = next.pop_front() {
            w.check();
            for n in w.steps().into_iter().chain(w.faults()).chain(w.decisions()) {
                if seen.insert(n) {
                    next.push_back(n);
                }
            }
        }
        // From anywhere, if nothing else breaks, it can be settled; except if both nodes lost their
        // power in the moment that neither had on disk yet: then a person decides.
        let mut good: HashSet<World> = seen.iter().filter(|w| w.settled()).copied().collect();
        loop {
            let more: Vec<_> = seen.iter().filter(|w| !good.contains(w) && w.steps().iter().any(|n| good.contains(n))).copied().collect();
            if more.is_empty() {
                break;
            }
            good.extend(more);
        }
        let stuck: Vec<_> = seen.iter().filter(|w| !good.contains(w)).collect();
        println!("{} states, {} settled, {} for a person", seen.len(), seen.iter().filter(|w| w.settled()).count(), stuck.len());
        assert!(seen.iter().any(|w| w.a.stage == Kept && w.a.running && w.b.stage == Armed), "given up after promising");
        assert!(seen.iter().any(|w| w.settled() && w.ran) && seen.iter().any(|w| w.settled() && w.a.running));
        assert!(seen.iter().any(|w| w.a.running && w.a.stage == Kept && w.b.stage == Refused && w.b.broken && !w.b.stale), "the target could not start it, and it goes on at the source");
        for w in &stuck {
            assert_eq!(w.cuts, 3, "{w:?}");
        }
        stuck.len()
    }

    /// What the target has of one of two moves of the same machine, one after the other.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
    struct Try {
        /// Its record, as it is on disk.
        disk: Option<Stage>,
        /// What whoever still attends its connection has in memory, although its record is gone.
        held: Option<Stage>,
        forgotten: bool,
        /// Its folder, out of the way: being made or being deleted.
        aside: bool,
        begun: bool,
        /// The source keeps its machine, and may already try again.
        given_up: bool,
        /// The source has not heard yet how it ended.
        asks: bool,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    struct Target {
        up: bool,
        tries: [Try; 2],
        /// Whose the folder with the number of the machine is, and whether everything is in it.
        folder: Option<(usize, bool)>,
        /// The source has not deleted its copy.
        source: bool,
    }

    /// How it is known what may be deleted. Without them, as it was once: by the number.
    #[derive(Clone, Copy)]
    struct Rules {
        mark: bool,
        flag: bool,
    }

    impl Target {
        /// Every step of the two moves, and a crash after each one.
        fn next(&self, rules: Rules) -> Vec<Target> {
            let mut out = vec![];
            let mut to = |f: &dyn Fn(&mut Target)| {
                let mut t = *self;
                f(&mut t);
                if t != *self {
                    out.push(t);
                }
            };
            let ours = |i: usize| self.folder.is_some_and(|(of, _)| of == i || !rules.mark);
            if !self.up {
                // What `load` does.
                to(&|t| {
                    t.up = true;
                    for (i, x) in self.tries.iter().enumerate() {
                        if matches!(x.disk, Some(Arriving | Refused)) {
                            if t.folder.is_some_and(|(of, _)| of == i || !rules.mark) {
                                t.folder = None;
                            }
                            t.tries[i].aside = false;
                        }
                        if x.disk == Some(Arriving) {
                            t.tries[i].disk = None;
                        }
                    }
                });
                return out;
            }
            to(&|t| {
                t.up = false;
                t.tries.iter_mut().for_each(|x| (x.held, x.forgotten) = (None, false));
            });
            for (i, x) in self.tries.into_iter().enumerate() {
                let before = self.tries[..i].iter().all(|b| b.given_up);
                if !x.begun && before && self.source && self.folder.is_none() {
                    to(&|t| t.tries[i] = Try { disk: Some(Arriving), held: Some(Arriving), begun: true, asks: true, ..x });
                }
                if x.held == Some(Arriving) && !x.forgotten {
                    if !x.aside && self.folder.is_none() {
                        to(&|t| t.tries[i].aside = true);
                    }
                    if x.aside && self.folder.is_none() {
                        to(&|t| (t.tries[i].aside, t.folder) = (false, Some((i, false))));
                    }
                    if self.folder == Some((i, false)) && !x.given_up {
                        to(&|t| {
                            (t.tries[i].disk, t.tries[i].held) = (Some(Started), Some(Started));
                            t.folder = Some((i, true));
                        });
                    }
                }
                // Told by the source, or because the connection ended: refused, deleted and forgotten.
                let acts = !(rules.flag && x.forgotten);
                if acts && x.held == Some(Arriving) {
                    to(&|t| (t.tries[i].disk, t.tries[i].held) = (Some(Refused), Some(Refused)));
                }
                if acts && (x.held == Some(Refused) || x.disk == Some(Refused)) {
                    if ours(i) {
                        to(&|t| (t.folder, t.tries[i].aside) = (None, true));
                    } else if x.aside {
                        to(&|t| t.tries[i].aside = false);
                    } else if x.asks {
                        // Without the flag, whoever attends the connection still believes that it arrives.
                        to(&|t| (t.tries[i].disk, t.tries[i].forgotten, t.tries[i].held) = (None, true, x.held.map(|_| Arriving)));
                    }
                }
                if x.held.is_some() && (x.forgotten || x.held == Some(Started)) {
                    to(&|t| t.tries[i].held = None);
                }
                if x.asks && x.disk != Some(Started) {
                    to(&|t| t.tries[i].given_up = true);
                }
                if x.given_up && x.disk.is_none() {
                    to(&|t| t.tries[i].asks = false);
                }
                if x.disk == Some(Started) {
                    if x.asks {
                        to(&|t| (t.source, t.tries[i].asks) = (false, false));
                    } else {
                        to(&|t| (t.tries[i].disk, t.tries[i].forgotten) = (None, true));
                    }
                }
            }
            out
        }

        fn is_lost(&self) -> bool {
            !self.source && !matches!(self.folder, Some((_, true)))
        }

        fn settled(&self) -> bool {
            self.up && self.tries.iter().all(|x| x.disk.is_none() && !x.aside && !x.asks) && if self.source { self.folder.is_none() } else { !self.is_lost() }
        }
    }

    /// In how many states nobody has the machine, and from how many there is no way to a clean end.
    fn explore_twice(rules: Rules) -> (usize, usize) {
        let start = Target { up: true, tries: Default::default(), folder: None, source: true };
        let (mut seen, mut queue) = (HashSet::from([start]), VecDeque::from([start]));
        while let Some(t) = queue.pop_front() {
            queue.extend(t.next(rules).into_iter().filter(|n| seen.insert(*n)));
        }
        let mut good: HashSet<Target> = seen.iter().filter(|t| t.settled()).copied().collect();
        loop {
            let more: Vec<_> = seen.iter().filter(|t| !good.contains(t) && t.next(rules).iter().any(|n| good.contains(n))).copied().collect();
            if more.is_empty() {
                break;
            }
            good.extend(more);
        }
        assert!(seen.iter().any(|t| t.settled() && !t.source && t.tries[1].begun), "the second one works sometimes");
        println!("{} states of two moves", seen.len());
        (seen.iter().filter(|t| t.is_lost()).count(), seen.len() - good.len())
    }

    #[test]
    fn what_a_move_left_does_not_delete_the_next_one() {
        assert_eq!(explore_twice(Rules { mark: true, flag: true }), (0, 0));
        assert!(explore_twice(Rules { mark: false, flag: false }).0 > 0, "by the number alone, the machine is lost");
        assert!(explore_twice(Rules { mark: false, flag: true }).0 > 0, "a record that stayed is enough");
        let (lost, stuck) = explore_twice(Rules { mark: true, flag: false });
        assert!(lost == 0 && stuck > 0, "a record that comes back never goes away: {lost} {stuck}");
    }

    #[test]
    fn a_seal_is_one_write_over_what_is_there() {
        let path = std::env::temp_dir().join(format!("oxhive-seal-{}", crate::auth::random_hex(6).unwrap()));
        assert!(!is_broken(&path).unwrap());
        assert!(break_seal(&path).is_err(), "it has to be there before");
        new_seal(&path).unwrap();
        assert!(!is_broken(&path).unwrap());
        break_seal(&path).unwrap();
        assert!(is_broken(&path).unwrap());
        assert_eq!(std::fs::metadata(&path).unwrap().len(), SEAL as u64, "it does not grow");
        std::fs::remove_file(path).unwrap();
        assert!(same_boot(&boot()) && !same_boot("") && !same_boot("other"));
    }
}
