//! Gives each machine that runs what its settings ask for: its part of the processor, its limits and its
//! place when the memory runs out. The design is in docs/RESOURCES.md.
//!
//! Everything is looked at again every few seconds and only what is different is written, so nothing has
//! to be undone when a machine starts, stops, arrives or changes, whoever did it.

use super::*;
use crate::confine::Seat;
use crate::groups::{Groups, Killed, Reading, Rule, first_to_go};
use crate::resources::{Resources, ceiling, weights};
use std::sync::OnceLock;

const EVERY: Duration = Duration::from_secs(5);
/// The group of a machine that is starting is empty for a moment.
const STARTING: Duration = Duration::from_secs(60);

/// Of the node.
#[derive(Default)]
pub(super) struct Shares {
    /// Nothing until this is the server: a command that only shuts machines down leaves this alone.
    groups: OnceLock<std::result::Result<Groups, String>>,
    turn: Mutex<()>,
    seats: Mutex<BTreeMap<u32, Instant>>,
    wake: tokio::sync::Notify,
}

/// Of a machine.
#[derive(Clone, Debug, Default)]
pub(super) struct Share {
    /// Of which process this is.
    pid: u32,
    /// What it gets if all want everything at once, in percent of a core.
    least: Option<u32>,
    ceiling: Option<u64>,
    missing: Vec<String>,
    last: Option<Reading>,
    /// Percent of the last seconds.
    waited: Option<f64>,
    held: Option<f64>,
    /// Why it is off, if the kernel ended it.
    ended: Option<&'static str>,
}

#[derive(Serialize)]
pub(super) struct ShareView {
    /// What it gets of the processor if every machine wants all of it at once, in percent of a core. Null if
    /// nobody shares it out.
    cpu_least: Option<u32>,
    /// Percent of the last seconds in which it wanted the processor and had to wait.
    cpu_waited: Option<f64>,
    /// Percent of the last seconds in which it reached its own limit.
    cpu_held: Option<f64>,
    /// Bytes past which its process is ended.
    memory_ceiling: Option<u64>,
    /// What is not limited, and why.
    missing: Vec<String>,
}

fn told(k: Killed) -> &'static str {
    match k {
        Killed::Ceiling => "Its process took much more memory than the machine has, so the system ended it. The others were not touched. Its log may say more.",
        Killed::Node => "The node ran out of memory, and the system ended this machine to go on.",
    }
}

impl Manager {
    /// From now on the machines share the node as their settings say.
    pub fn share_node(&self) {
        let found = if cfg!(target_os = "linux") { Groups::find() } else { Err("Only Linux shares the node out among the machines".into()) };
        if let Err(why) = &found {
            println!("The machines run without limits: {why}.");
        }
        let _ = self.shares.groups.set(found);
    }

    fn groups(&self) -> Option<&Groups> {
        self.shares.groups.get()?.as_ref().ok()
    }

    fn rule(&self, vm: &Vm, weight: u32) -> Rule {
        let s = &vm.settings;
        let translated = self.accel_of(s).first().is_none_or(|a| a != "kvm") || !Path::new("/dev/kvm").exists();
        // What it is about to be given counts before it takes it.
        let memory = vm.next.as_ref().map_or(0, |n| n.memory_mib).max(s.memory_mib);
        Rule { weight, cpu_limit: s.resources.unwrap_or_default().cpu_limit, ceiling: Some(ceiling(memory, translated)) }
    }

    /// Whether a machine that runs can take this much memory without being ended for it. Normally its ceiling
    /// was raised already, when the change was written down.
    pub(super) fn has_room(&self, vm: &Vm, memory_mib: u64) -> Result<()> {
        let Some(now) = self.groups().and_then(|g| g.ceiling(vm.id)) else { return Ok(()) };
        let with = Vm { settings: Settings { memory_mib, ..vm.settings.clone() }, next: None, ..vm.clone() };
        // What the kernel has is rounded down to its pages.
        if self.rule(&with, 1).ceiling.is_some_and(|c| c >> 20 > now.div_ceil(1 << 20)) {
            return Err(Error::conflict("The limit of memory of its process could not be raised, and with more memory the system would end it. The page of the machine says why"));
        }
        Ok(())
    }

    /// The place where a machine about to start has to be from the beginning, so that all the memory that
    /// it takes is counted. Without it, it starts all the same.
    pub(super) fn seat(&self, vm: &Vm) -> Option<Seat> {
        let g = self.groups()?;
        let _turn = self.shares.turn.lock().unwrap();
        self.shares.seats.lock().unwrap().insert(vm.id, Instant::now());
        self.close_group(g, vm.id);
        let asks: Vec<_> = self.on_now().iter().map(|(_, v, _)| v).filter(|v| v.id != vm.id).chain([vm]).map(ask).collect();
        let work = || {
            g.open(vm.id)?;
            g.apply(vm.id, &self.rule(vm, weights(&asks).1[&vm.id]))?;
            g.seat(vm.id)
        };
        // What it is missing is told by `share_out`.
        work().ok()
    }

    /// After something changed.
    pub(super) fn share_again(&self) {
        self.shares.wake.notify_one();
    }

    fn on_now(&self) -> Vec<(Arc<Entry>, Vm, u32)> {
        self.entries().into_iter().filter_map(|e| { let (vm, rt) = (e.vm(), e.runtime()?); Some((e, vm, rt.pid)) }).collect()
    }

    /// Reads why its machine ended, if it did not end by itself, before removing it.
    fn close_group(&self, g: &Groups, id: u32) {
        let killed = g.killed(id);
        // With something in it still, the next time.
        if g.close(id).is_ok()
            && let (Some(k), Ok(e)) = (killed, self.entry(id))
        {
            eprintln!("Warning: machine {id} was ended by the system. {}", told(k));
            e.share.lock().unwrap().ended = Some(told(k));
        }
    }

    /// Makes what the kernel has the same as what the settings say.
    pub(super) fn share_out(&self) {
        let Some(found) = self.shares.groups.get() else { return };
        let _turn = self.shares.turn.lock().unwrap();
        let on = self.on_now();
        let asks: Vec<_> = on.iter().map(|(_, v, _)| ask(v)).collect();
        let (ours, each) = weights(&asks);
        let all = f64::from(ours) + each.values().map(|w| f64::from(*w)).sum::<f64>();
        let cores = self.sys.lock().unwrap().cpus().len() as f64;
        let mut missing: Vec<String> = found.as_ref().err().into_iter().cloned().collect();
        if let Ok(g) = found
            && let Err(e) = g.weigh_ours(ours)
        {
            missing.push(format!("The part of Oxhive itself could not be set: {e}"));
        }
        for (e, vm, pid) in &on {
            let r = vm.settings.resources.unwrap_or_default();
            let mut s = Share { pid: *pid, missing: missing.clone(), ..Default::default() };
            if let Err(err) = first_to_go(*pid, r.importance.first_to_go()) && cfg!(target_os = "linux") {
                s.missing.push(format!("If the memory of the node runs out, the system does not know what this machine is for: {err}"));
            }
            if let Ok(g) = found {
                let rule = self.rule(vm, each[&vm.id]);
                match self.keep_in(g, vm.id, *pid, rule) {
                    Ok(ceiling) => {
                        let least = f64::from(rule.weight) / all * cores * 100.0;
                        s.least = Some(least.min(f64::from(vm.settings.cores) * 100.0).min(r.cpu_limit.map_or(f64::MAX, f64::from)).round() as u32);
                        s.ceiling = ceiling;
                        if ceiling.is_none() {
                            s.missing.push("Its memory: it was already running when its limits came, so they count from its next start".into());
                        }
                    }
                    Err(err) => s.missing.push(format!("Its processor and memory: {err}")),
                }
                s.last = g.read(vm.id);
            }
            let mut old = e.share.lock().unwrap();
            if let (Some(a), Some(b)) = (old.last.filter(|_| old.pid == *pid), s.last) {
                let time = (b.at - a.at).as_micros() as f64;
                // Two looks one after another say little.
                if time < 1e6 {
                    (s.last, s.waited, s.held) = (old.last, old.waited, old.held);
                } else {
                    let part = |new: u64, old: u64| Some((new.checked_sub(old)? as f64 / time * 100.0).min(100.0));
                    s.waited = a.waited.zip(b.waited).and_then(|(a, b)| part(b, a));
                    s.held = part(b.held, a.held);
                }
            }
            *old = s;
        }
        if let Ok(g) = found {
            let mut seats = self.shares.seats.lock().unwrap();
            seats.retain(|id, since| since.elapsed() < STARTING && !each.contains_key(id));
            for id in g.all().into_iter().filter(|id| !each.contains_key(id) && !seats.contains_key(id)) {
                self.close_group(g, id);
            }
        }
    }

    /// Returns the ceiling of its memory, if it has one.
    fn keep_in(&self, g: &Groups, id: u32, pid: u32, mut rule: Rule) -> std::io::Result<Option<u64>> {
        if !g.holds(id, pid) {
            g.bring(id, pid)?;
        }
        // It only goes up while it runs: a guest that was asked for memory back may take long to give it, and
        // with less than what it still has it would be ended.
        rule.ceiling = g.ceiling(id).map(|now| now.max(rule.ceiling.unwrap_or(0)));
        g.apply(id, &rule)?;
        Ok(rule.ceiling)
    }

    pub async fn follow_shares(self: Arc<Self>) {
        loop {
            let this = self.clone();
            if let Err(e) = tokio::task::spawn_blocking(move || this.share_out()).await {
                eprintln!("Warning: the machines could not be given their parts of the node: {e}");
            }
            let _ = tokio::time::timeout(EVERY, self.shares.wake.notified()).await;
        }
    }

    pub(super) fn share_metrics(&self, p: &mut measure::Page, sees: impl Fn(u32) -> bool) {
        let all: Vec<_> = self.on_now().into_iter().filter(|(_, v, _)| sees(v.id)).map(|(e, v, pid)| {
            let s = e.share.lock().unwrap().clone();
            (format!("vm=\"{}\"", v.id), v.settings.resources.unwrap_or_default(), if s.pid == pid { s } else { Share::default() })
        }).collect();
        type Value = fn(&Resources, &Share) -> Option<f64>;
        const FAMILIES: [(&str, &str, &str, Value); 6] = [
            ("vm_cpu_share", "gauge", "Its share of the processor for each core; 100 is a normal machine.", |r, _| Some(r.share().into())),
            ("vm_cpu_limit_cores", "gauge", "The most processor that it may use, in cores.", |r, _| r.cpu_limit.map(|l| f64::from(l) / 100.0)),
            ("vm_cpu_least_cores", "gauge", "What it gets if every machine wants all the processor at once, in cores.", |_, s| s.least.map(|l| f64::from(l) / 100.0)),
            ("vm_cpu_waited_seconds_total", "counter", "Time in which it wanted the processor and had to wait.", |_, s| s.last?.waited.map(|w| w as f64 / 1e6)),
            ("vm_cpu_held_seconds_total", "counter", "Time in which it reached its own limit.", |_, s| Some(s.last?.held as f64 / 1e6)),
            ("vm_memory_ceiling_bytes", "gauge", "Memory past which its process is ended.", |_, s| s.ceiling.map(|c| c as f64)),
        ];
        for (name, kind, help, value) in FAMILIES {
            p.family(name, kind, help, all.iter().filter_map(|(l, r, s)| Some((l.clone(), value(r, s)?))));
        }
    }
}

fn ask(vm: &Vm) -> (u32, u32, Resources) {
    (vm.id, vm.settings.cores, vm.settings.resources.unwrap_or_default())
}

impl Entry {
    /// While it runs; nothing before it was looked at.
    pub(super) fn share_view(&self) -> Option<ShareView> {
        let (pid, s) = (self.runtime()?.pid, self.share.lock().unwrap().clone());
        let part = |v: Option<f64>| v.map(|v| (v * 10.0).round() / 10.0);
        (s.pid == pid).then(|| ShareView { cpu_least: s.least, cpu_waited: part(s.waited), cpu_held: part(s.held), memory_ceiling: s.ceiling, missing: s.missing })
    }

    /// Why it is off, if the system ended it.
    pub(super) fn ended_by_system(&self) -> Option<&'static str> {
        self.runtime().is_none().then(|| self.share.lock().unwrap().ended).flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::super::backup::tests::Lab;
    use super::*;
    use crate::resources::Importance;

    #[tokio::test(flavor = "multi_thread")]
    async fn they_change_while_it_runs_and_do_not_disturb_what_waits() {
        let lab = Lab::new().await;
        let m = &lab.0;
        m.start(100).await.unwrap();
        let now = || m.entry(100).unwrap().vm();
        let old = now().settings;
        let with = |r| Settings { resources: Some(r), ..old.clone() };
        let critical = Resources { importance: Importance::Critical, ..Default::default() };
        m.update(100, Settings { cores: 2, ..old.clone() }, true).await.unwrap();
        m.update(100, with(critical), false).await.unwrap();
        assert_eq!((now().settings.resources, now().settings.cores), (Some(critical), old.cores));
        let next = now().next.unwrap();
        assert_eq!((next.resources, next.cores), (Some(critical), 2), "what was waiting goes on waiting");
        // Said or not, a change of something else leaves them.
        m.update(100, Settings { cores: 3, ..old.clone() }, true).await.unwrap();
        assert_eq!((now().settings.resources, now().next.unwrap().resources), (Some(critical), Some(critical)));
        assert!(m.update(100, with(Resources { cpu_limit: Some(1), ..critical }), false).await.is_err());
        m.update(100, with(Resources::default()), false).await.unwrap();
        assert_eq!(now().settings.resources, None);
        // Nobody shares anything here, and nothing is said about it.
        assert!(m.view(100).unwrap().share.is_none());
        m.stop(100).await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn without_a_group_it_runs_and_says_what_is_missing() {
        let lab = Lab::new().await;
        let m = &lab.0;
        let _ = m.shares.groups.set(Err("There is nothing here".into()));
        m.start(100).await.unwrap();
        m.share_out();
        let e = m.entry(100).unwrap();
        let s = e.share_view().unwrap();
        assert_eq!((s.missing, s.cpu_least, s.memory_ceiling), (vec!["There is nothing here".to_string()], None, None));
        #[cfg(target_os = "linux")]
        {
            let first = || std::fs::read_to_string(format!("/proc/{}/oom_score_adj", e.runtime().unwrap().pid)).unwrap().trim().parse::<i32>().unwrap();
            // Of whoever runs this: it is never less than that.
            let least = std::fs::read_to_string("/proc/self/oom_score_adj").unwrap().trim().parse::<i32>().unwrap();
            assert_eq!(first(), least.max(400));
            let to = |importance| Settings { resources: Some(Resources { importance, ..Default::default() }), ..e.vm().settings };
            m.update(100, to(Importance::Background), false).await.unwrap();
            assert_eq!(first(), 1000);
            m.update(100, to(Importance::Critical), false).await.unwrap();
            assert_eq!(first(), least.max(0), "also back down");
        }
        m.stop(100).await.unwrap();
    }

    /// The guest here has no system, so it never takes what it is offered.
    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "multi_thread")]
    async fn the_ceiling_is_there_before_the_memory_and_never_comes_down_on_a_running_machine() {
        let lab = Lab::new().await;
        let (m, dir) = (&lab.0, lab.1.with_extension("groups"));
        m.start(100).await.unwrap();
        let e = m.entry(100).unwrap();
        let g = Groups::pretend(dir.clone());
        let had = e.vm().settings.memory_mib;
        let top = |mib: u64| m.rule(&Vm { settings: Settings { memory_mib: mib, ..e.vm().settings }, next: None, ..e.vm() }, 1).ceiling;
        g.pretend_for(100, e.runtime().unwrap().pid);
        g.apply(100, &Rule { weight: 1, cpu_limit: None, ceiling: top(had) }).unwrap();
        m.shares.groups.set(Ok(g)).ok().unwrap();
        let now = || m.groups().unwrap().ceiling(100);
        m.share_out();
        assert_eq!(now(), top(had));
        assert!(m.has_room(&e.vm(), had).is_ok());

        let more = had + 2048;
        let to = |mib| Settings { memory_mib: mib, ..e.vm().settings };
        assert!(top(more) > top(had));
        let (did, seen) = tokio::join!(m.change(100, to(more)), async {
            // While it is being offered, which is when a guest would be taking it.
            let asked = Instant::now();
            while e.more_memory().await.unwrap().0 == 0 {
                assert!(asked.elapsed() < Duration::from_secs(20), "it was never offered");
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            now()
        });
        assert!(did.unwrap_err().message.contains("does not take more memory"));
        assert_eq!(seen, top(more), "with less, taking it would end the machine");
        // It waits for its next start.
        assert_eq!((e.vm().settings.memory_mib, e.vm().next.unwrap().memory_mib), (had, more));
        // Whoever regrets it does not bring it down: a guest may have it still.
        m.change(100, to(had)).await.unwrap();
        m.share_out();
        assert_eq!((now(), e.share_view().unwrap().memory_ceiling), (top(more), top(more)));

        // If it cannot be raised, nothing is offered.
        let file = dir.join("machine-100/memory.max");
        let mut perms = std::fs::metadata(&file).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&file, perms).unwrap();
        let err = m.change(100, to(more + 1024)).await.unwrap_err().message;
        assert!(err.contains("could not be raised"), "{err}");
        assert_eq!((e.more_memory().await.unwrap().0, e.vm().settings.memory_mib), (0, had));
        assert!(e.share_view().unwrap().missing[0].contains("Its processor and memory"));
        m.stop(100).await.unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }
}
