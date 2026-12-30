//! The order of an update, and what is done when a step fails or the power goes. It does not know how
//! anything is done, so that the tests can cut it at every step.
//!
//! Each step is written down before it is made. After a cut there are two parts: `recover`, before the services
//! start, leaves the files of one version whole; `resume`, with them running, changes the
//! modules that are missing and checks them all.

use crate::proto::{Job, Machine, Phase, Release, Step, StepState};

pub type Done = Result<(), String>;

pub trait Host {
    /// It has to be on the disk when it returns.
    fn save(&mut self, job: &Job) -> Done;
    fn now(&self) -> u64;
    /// Puts the files of a version, whatever there is now, also if it is halfway.
    fn install(&mut self, release: &Release) -> Done;
    /// Whether what was left halfway can be finished now. After a cut the volume of the data may come later than this.
    fn ready(&mut self) -> Done;
    /// Whether that version reads what this node has now, besides the format of the data.
    fn fits(&mut self, release: &Release) -> Done;
    /// What has to change to the installed version, in order.
    fn services(&mut self) -> Result<Vec<String>, String>;
    /// Those that do not work now.
    fn broken(&mut self) -> Vec<String>;
    /// Restarts it unless it already runs the installed version, and waits until it works. With
    /// `any` it is enough that it runs.
    fn change(&mut self, service: &str, any: bool) -> Done;
    /// That all of them go on working for a while.
    fn settle(&mut self, broken: &[String]) -> Done;
    fn machines(&mut self) -> Vec<Machine>;
}

fn step(h: &mut impl Host, job: &mut Job, name: &str, state: StepState) -> Done {
    let at = h.now();
    match job.steps.iter_mut().find(|s| s.name == name) {
        Some(s) => (s.state, s.at) = (state, at),
        None => job.steps.push(Step { name: name.into(), state, at }),
    }
    h.save(job)
}

fn phase(h: &mut impl Host, job: &mut Job, phase: Phase) -> Done {
    job.phase = phase;
    if !phase.under_way() {
        job.ended = Some(h.now());
        let gone: Vec<String> = {
            let left = h.machines();
            job.machines.iter().filter(|m| !left.contains(m)).map(|m| m.name.clone()).collect()
        };
        if !gone.is_empty() {
            // It may have shut down by itself: that is not known from here.
            job.notes.push(format!("these machines were running before and are not now: {}", gone.join(", ")));
        }
    }
    h.save(job)
}

fn install(h: &mut impl Host, job: &mut Job, release: &Release) -> Done {
    step(h, job, "files", StepState::Running)?;
    let done = h.install(release);
    step(h, job, "files", if done.is_ok() { StepState::Ok } else { StepState::Failed })?;
    done
}

/// Module by module: with the first one that fails, the others are not touched.
fn change_all(h: &mut impl Host, job: &mut Job) -> Done {
    let services = h.services()?;
    job.steps.retain(|s| s.name == "files");
    let now = h.now();
    job.steps.extend(services.iter().map(|s| Step { name: s.clone(), state: StepState::Waiting, at: now }));
    for s in &services {
        step(h, job, s, StepState::Running)?;
        let done = h.change(s, job.broken.contains(s));
        step(h, job, s, if done.is_ok() { StepState::Ok } else { StepState::Failed })?;
        done.map_err(|e| format!("{s} does not work: {e}"))?;
    }
    step(h, job, "check", StepState::Running)?;
    let done = h.settle(&job.broken.clone());
    step(h, job, "check", if done.is_ok() { StepState::Ok } else { StepState::Failed })?;
    done
}

/// From the start to the end. An error is only that it could not be written down.
pub fn run(h: &mut impl Host, from: Release, to: Release) -> Result<Job, String> {
    let mut job = Job { phase: Phase::Installing, from: Some(from), to: Some(to.clone()), started: h.now(), ..Job::default() };
    (job.broken, job.machines) = (h.broken(), h.machines());
    h.save(&job)?;
    if let Err(e) = install(h, &mut job, &to) {
        return undo(h, job, format!("it could not be installed: {e}"));
    }
    phase(h, &mut job, Phase::Restarting)?;
    forward(h, job)
}

fn forward(h: &mut impl Host, mut job: Job) -> Result<Job, String> {
    match change_all(h, &mut job) {
        Ok(()) => phase(h, &mut job, Phase::Done)?,
        Err(e) => return undo(h, job, e),
    }
    Ok(job)
}

fn undo(h: &mut impl Host, mut job: Job, why: String) -> Result<Job, String> {
    job.why.get_or_insert(why);
    if !job.can_return() {
        phase(h, &mut job, Phase::Stuck)?;
        return Ok(job);
    }
    let old = job.from.clone().expect("it can return");
    // Before anything changes: what there is stays whole.
    if let Err(e) = h.fits(&old) {
        return stuck(h, job, format!("it cannot go back: {e}"));
    }
    phase(h, &mut job, Phase::Undoing)?;
    if let Err(e) = install(h, &mut job, &old) {
        return stuck(h, job, format!("the version before could not be put back: {e}"));
    }
    phase(h, &mut job, Phase::Returning)?;
    back(h, job)
}

fn back(h: &mut impl Host, mut job: Job) -> Result<Job, String> {
    match change_all(h, &mut job) {
        Ok(()) => phase(h, &mut job, Phase::Returned)?,
        Err(e) => return stuck(h, job, format!("after going back, {e}")),
    }
    Ok(job)
}

fn stuck(h: &mut impl Host, mut job: Job, more: String) -> Result<Job, String> {
    job.why = Some(job.why.map_or(more.clone(), |w| format!("{w}. Then, {more}")));
    phase(h, &mut job, Phase::Stuck)?;
    Ok(job)
}

/// After a cut and before the services start: the files of one version, whole.
pub fn recover(h: &mut impl Host, mut job: Job) -> Result<Job, String> {
    if !job.phase.under_way() {
        return Ok(job);
    }
    // It stays as it was, to be tried again: for this nobody has to be called.
    h.ready()?;
    // One that cannot go back only has the way forward.
    let returns = job.can_return() && job.from.as_ref().is_some_and(|r| h.fits(r).is_ok());
    let (during, release, then) = if returns { (Phase::Undoing, job.from.clone(), Phase::Returning) } else { (Phase::Installing, job.to.clone(), Phase::Restarting) };
    if returns {
        job.why.get_or_insert("it was cut halfway, by a power cut or because the update service ended".into());
    }
    phase(h, &mut job, during)?;
    let release = release.ok_or("what was being installed was not written down")?;
    if let Err(e) = install(h, &mut job, &release) {
        return stuck(h, job, format!("version {} could not be put whole: {e}", release.version));
    }
    phase(h, &mut job, then)?;
    Ok(job)
}

/// With the services running, what `recover` left.
pub fn resume(h: &mut impl Host, job: Job) -> Result<Job, String> {
    if job.phase.under_way() {
        h.ready()?;
    }
    match job.phase {
        Phase::Restarting => forward(h, job),
        Phase::Returning => back(h, job),
        _ => Ok(job),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};

    /// A node in memory. After `cut` actions the power goes: that one does not happen, or only half.
    #[derive(Clone, Default)]
    struct Fake {
        disk: Job,
        files: String,
        /// Its files are of two versions.
        half: bool,
        running: BTreeMap<String, String>,
        /// What does not work, and with which version.
        bad: BTreeSet<(String, String)>,
        bad_package: BTreeSet<String>,
        machines: Vec<Machine>,
        actions: usize,
        cut: Option<usize>,
        /// Each change of module, to see the order.
        log: Vec<String>,
        /// The replicated disks are in the format of the second version as soon as it runs.
        converts: bool,
        /// The volume of the data is not mounted.
        away: bool,
        /// The versions that wrote data.
        wrote: BTreeSet<String>,
    }

    const CUT: &str = "cut";

    impl Fake {
        fn new() -> Self {
            let running = ["node", "watch", "vm", "oxhive"].map(|s| (s.to_string(), "1".to_string())).into();
            Self { files: "1".into(), running, machines: vec![Machine { pid: 7, since: 1, name: "web".into() }], ..Self::default() }
        }
        fn tick(&mut self) -> bool {
            self.actions += 1;
            self.cut.is_some_and(|c| self.actions > c)
        }
        /// Everything starts with the files that there are.
        fn boot(&mut self) {
            self.cut = None;
            for v in self.running.values_mut() {
                *v = self.files.clone();
            }
            self.wrote.insert(self.files.clone());
        }
        fn all(&self, version: &str) -> bool {
            !self.half && self.files == version && self.running.values().all(|v| v == version)
        }
    }

    impl Host for Fake {
        fn save(&mut self, job: &Job) -> Done {
            if self.tick() { return Err(CUT.into()) }
            self.disk = job.clone();
            Ok(())
        }
        fn now(&self) -> u64 {
            self.actions as u64
        }
        fn install(&mut self, r: &Release) -> Done {
            if self.tick() {
                self.half = true;
                return Err(CUT.into());
            }
            if self.bad_package.contains(&r.version) {
                self.half = true;
                return Err("broken package".into());
            }
            (self.files, self.half) = (r.version.clone(), false);
            Ok(())
        }
        fn ready(&mut self) -> Done {
            if self.away { Err("not mounted".into()) } else { Ok(()) }
        }
        fn fits(&mut self, r: &Release) -> Done {
            assert!(!self.away, "asked of data that are not there");
            if self.converts && self.wrote.contains("2") && r.store < 2 { Err("format 2".into()) } else { Ok(()) }
        }
        fn services(&mut self) -> Result<Vec<String>, String> {
            Ok(["node", "watch", "vm", "oxhive"].map(String::from).into())
        }
        fn broken(&mut self) -> Vec<String> {
            self.running.iter().filter(|(s, v)| self.bad.contains(&(s.to_string(), v.to_string()))).map(|x| x.0.clone()).collect()
        }
        fn change(&mut self, s: &str, any: bool) -> Done {
            if self.tick() { return Err(CUT.into()) }
            assert!(!self.half, "never with files of two versions");
            if self.running[s] != self.files {
                self.running.insert(s.into(), self.files.clone());
                self.log.push(format!("{s} {}", self.files));
            }
            self.wrote.insert(self.files.clone());
            if !any && self.bad.contains(&(s.into(), self.files.clone())) { Err("no answer".into()) } else { Ok(()) }
        }
        fn settle(&mut self, broken: &[String]) -> Done {
            if self.tick() { return Err(CUT.into()) }
            let bad = self.broken().into_iter().find(|b| !broken.contains(b));
            bad.map_or(Ok(()), |b| Err(format!("{b} stopped")))
        }
        fn machines(&mut self) -> Vec<Machine> {
            self.machines.clone()
        }
    }

    fn release(version: &str, data: u32) -> Release {
        Release { version: version.into(), data, store: version.parse().unwrap(), ..Default::default() }
    }

    #[test]
    fn does_not_go_back_once_the_replicated_disks_were_converted() {
        for (bad, phase, files) in [("vm", Phase::Stuck, "2"), ("", Phase::Done, "2")] {
            let mut h = Fake { converts: true, ..Fake::new() };
            h.bad.insert((bad.into(), "2".into()));
            let job = run(&mut h, release("1", 1), release("2", 1)).unwrap();
            assert!(job.phase == phase && h.files == files && !h.half, "{job:?}");
            assert_eq!(job.why.is_some_and(|w| w.contains("format 2")), phase == Phase::Stuck);
        }
        // The first one did not even install: nothing was converted, and it goes back.
        let mut h = Fake { converts: true, ..Fake::new() };
        h.bad_package.insert("2".into());
        assert_eq!(run(&mut h, release("1", 1), release("2", 1)).unwrap().phase, Phase::Returned);
        // Cut at any moment, version 1 never starts over what 2 converted.
        for cut in 0..40 {
            let mut h = Fake { converts: true, ..Fake::new() };
            h.cut = Some(cut);
            let _ = run(&mut h, release("1", 1), release("2", 1));
            let converted = h.wrote.contains("2");
            (h.actions, h.cut) = (0, None);
            let disk = h.disk.clone();
            let job = recover(&mut h, disk).unwrap();
            h.boot();
            let job = resume(&mut h, job).unwrap();
            assert!(!job.phase.under_way() && !h.half && (!converted || h.files == "2"), "cut at {cut}: {job:?}");
        }
    }

    #[test]
    fn module_by_module_to_the_new_one() {
        let mut h = Fake::new();
        let job = run(&mut h, release("1", 1), release("2", 1)).unwrap();
        assert!(job.phase == Phase::Done && h.all("2") && job.why.is_none() && job.notes.is_empty(), "{job:?}");
        assert_eq!(h.log, ["node 2", "watch 2", "vm 2", "oxhive 2"]);
        assert!(job.steps.iter().all(|s| s.state == StepState::Ok) && h.disk == job);
    }

    #[test]
    fn goes_back_at_the_first_one_that_does_not_work() {
        let mut h = Fake::new();
        h.bad.insert(("watch".into(), "2".into()));
        let job = run(&mut h, release("1", 1), release("2", 1)).unwrap();
        assert!(job.phase == Phase::Returned && h.all("1"), "{job:?}");
        assert_eq!(h.log, ["node 2", "watch 2", "node 1", "watch 1"], "vm is never touched");
        assert!(job.why.unwrap().starts_with("watch does not work"));

        let mut h = Fake::new();
        h.bad_package.insert("2".into());
        let job = run(&mut h, release("1", 1), release("2", 1)).unwrap();
        assert!(job.phase == Phase::Returned && h.all("1") && h.log.is_empty(), "{job:?}");
    }

    #[test]
    fn never_goes_back_to_one_that_cannot_read_the_data() {
        let mut h = Fake::new();
        h.bad.insert(("vm".into(), "2".into()));
        let job = run(&mut h, release("1", 1), release("2", 2)).unwrap();
        assert!(job.phase == Phase::Stuck && h.files == "2" && h.log.iter().all(|l| l.ends_with('2')), "{job:?}");
    }

    #[test]
    fn what_was_already_broken_does_not_send_it_back() {
        let mut h = Fake::new();
        h.bad = [("watch".into(), "1".into()), ("watch".into(), "2".into())].into();
        assert_eq!(run(&mut h, release("1", 1), release("2", 1)).unwrap().phase, Phase::Done);
    }

    #[test]
    fn when_neither_works_a_person_is_told() {
        let mut h = Fake::new();
        h.bad.insert(("vm".into(), "2".into()));
        h.bad_package.insert("1".into());
        let job = run(&mut h, release("1", 1), release("2", 1)).unwrap();
        let why = job.why.unwrap();
        assert!(job.phase == Phase::Stuck && why.contains("vm does not work") && why.contains("could not be put back"), "{why}");
    }

    #[test]
    fn says_which_machines_are_gone() {
        let mut h = Fake::new();
        h.bad.insert(("vm".into(), "2".into()));
        let mut job = Job { machines: vec![Machine { pid: 7, since: 9, name: "db".into() }], ..Job::default() };
        phase(&mut h, &mut job, Phase::Done).unwrap();
        assert!(job.notes[0].ends_with(": db"), "one with its number is not it");
    }

    /// After a cut the volume of the data can take longer to be mounted than this to begin.
    #[test]
    fn what_was_left_halfway_waits_for_the_volume_of_the_data() {
        for data in [1, 2] {
            let mut whole = Fake::new();
            run(&mut whole, release("1", 1), release("2", data)).unwrap();
            for cut in 0..whole.actions {
                let mut h = Fake::new();
                h.cut = Some(cut);
                let _ = run(&mut h, release("1", 1), release("2", data));
                (h.cut, h.away) = (None, true);
                let left = h.disk.clone();
                if left.phase.under_way() {
                    let before = (h.actions, h.files.clone(), h.half);
                    assert!(recover(&mut h, left.clone()).is_err() && resume(&mut h, left.clone()).is_err(), "cut at {cut}");
                    assert!(h.disk == left && before == (h.actions, h.files.clone(), h.half), "cut at {cut}: it was touched: {:?}", h.disk);
                }
                h.away = false;
                let job = recover(&mut h, left).unwrap();
                h.boot();
                let job = resume(&mut h, job).unwrap();
                assert!(!job.phase.under_way() && job.phase != Phase::Stuck && !h.half, "cut at {cut}: {job:?}");
            }
        }
    }

    /// The power goes at each action, and again at each action of what follows.
    #[test]
    fn a_power_cut_at_any_moment_leaves_one_whole_version() {
        for (data, fails) in [(1, false), (1, true), (2, false)] {
            let start = || {
                let mut h = Fake::new();
                if fails { h.bad.insert(("vm".into(), "2".into())); }
                h
            };
            let mut whole = start();
            run(&mut whole, release("1", 1), release("2", data)).unwrap();
            let mut ends = BTreeSet::new();
            for first in 0..whole.actions {
                let mut h = start();
                h.cut = Some(first);
                let _ = run(&mut h, release("1", 1), release("2", data));
                let after = h.clone();
                for second in 0..60 {
                    let mut h = after.clone();
                    (h.actions, h.cut) = (0, Some(second));
                    // It is cut again while it recovers, and then it is let go on.
                    let disk = h.disk.clone();
                    let _ = recover(&mut h, disk).and_then(|j| {
                        h.running.values_mut().for_each(|v| *v = h.files.clone());
                        resume(&mut h, j)
                    });
                    (h.actions, h.cut) = (0, None);
                    let disk = h.disk.clone();
                    let job = recover(&mut h, disk).unwrap();
                    assert!(!h.half, "cut at {first} and {second}: files of two versions when the services start");
                    h.boot();
                    let job = resume(&mut h, job).unwrap();
                    assert!(!job.phase.under_way(), "{job:?}");
                    let version = h.files.clone();
                    assert!(h.all(&version), "cut at {first} and {second}: {job:?} {:?}", h.running);
                    if data == 2 {
                        assert!(!h.wrote.contains("2") || version == "2", "cut at {first} and {second}: went back over data that it cannot read");
                    }
                    if fails {
                        assert_eq!(version, "1", "cut at {first} and {second}: {job:?}");
                    }
                    ends.insert(format!("{:?} {version}", job.phase));
                }
            }
            println!("data {data}, fails {fails}: {ends:?}");
            assert!(!ends.iter().any(|e| e.starts_with("Stuck")), "{ends:?}");
        }
    }
}
