//! What was guaranteed to the machines of this node, and whether one more fits beside it. What is counted, and how,
//! is in `oxhive_placement::promise`, the same for whoever chooses the node. See docs/RESOURCES.md.
//!
//! Where a person reads the answer, what cannot be kept is refused. Where nobody does, the machine starts and
//! its page says it: being off is worse than not having a guarantee.

use super::*;
use oxhive_placement::promise::{Load, Promise, Room, Short, map, size, taken};

/// Who is told that a machine cannot start for this reason.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Reader {
    /// It starts, whatever was guaranteed.
    Nobody,
    /// They may not know how loaded the node is.
    Anybody,
    WhoSeesTheNode,
}

/// The machines that are starting: they do not run yet, but they already count.
#[derive(Default)]
pub(super) struct Starting(Mutex<BTreeMap<u32, Load>>);

/// Its place, until it runs or it is known that it does not.
pub(super) struct Place<'a>(&'a Starting, u32);

impl Drop for Place<'_> {
    fn drop(&mut self) {
        self.0.0.lock().unwrap().remove(&self.1);
    }
}

/// What its QEMU keeps in memory of where each piece of its disks is.
pub(super) fn maps(vm: &Vm) -> u64 {
    vm.disks.iter().map(|d| map(d.size_gib) * if d.place.as_ref().is_some_and(|p| p.base.is_some()) { 2 } else { 1 }).sum()
}

pub(super) fn load(vm: &Vm) -> Load {
    let (s, r) = (&vm.settings, vm.settings.resources.unwrap_or_default());
    // Never more than what it has now, which may be less than what it will have at its next start.
    let cpu = r.cpu_guaranteed.map_or(0, u64::from).min(u64::from(s.cores) * 100);
    let memory_mib = taken(s.memory_mib, maps(vm));
    Load { memory_mib, besides: memory_mib.saturating_sub(s.memory_mib), promise: Promise { cpu, memory_mib: r.memory_guaranteed.unwrap_or(0).min(s.memory_mib) } }
}

fn cores(hundredths: u64) -> String {
    let n = hundredths as f64 / 100.0;
    format!("{n} {}", if hundredths == 100 { "core" } else { "cores" })
}

/// So that nobody finds a figure that is not what they typed.
fn parts(l: &Load) -> String {
    if l.besides == 0 { size(l.memory_mib) } else { format!("{} ({} of its own and {} for the program that runs it)", size(l.memory_mib), size(l.memory_mib - l.besides), size(l.besides)) }
}

fn all_of(loads: &[(u32, Load)]) -> (u64, u64) {
    loads.iter().fold((0, 0), |(m, b), (_, l)| (m.saturating_add(l.memory_mib), b.saturating_add(l.besides)))
}

/// The ones with the most first, and how many more there are.
fn who(mut all: Vec<(String, u64)>, text: fn(u64) -> String) -> String {
    all.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    let more = all.len().saturating_sub(NAMED);
    let named: Vec<_> = all.into_iter().take(NAMED).map(|(name, n)| format!("{name} {}", text(n))).collect();
    if more > 0 { format!("{} and {more} more", named.join(", ")) } else { named.join(", ") }
}
const NAMED: usize = 5;

/// What a person has just written, which has to make sense with what the machine has.
pub(super) fn check_written(s: &Settings, before: Option<&Settings>) -> Result<()> {
    let r = s.resources.unwrap_or_default();
    let old = before.and_then(|b| b.resources).unwrap_or_default();
    // Whoever only makes the machine smaller may not be allowed to change this: it counts as far as it goes.
    if (r.cpu_guaranteed, r.memory_guaranteed) == (old.cpu_guaranteed, old.memory_guaranteed) {
        return Ok(());
    }
    if r.cpu_guaranteed.is_some_and(|g| g > s.cores * 100) {
        return Err(Error::bad(format!("It has {}, so it cannot be guaranteed more than that", cores(u64::from(s.cores) * 100))));
    }
    if r.memory_guaranteed.is_some_and(|g| g > s.memory_mib) {
        return Err(Error::bad(format!("It has {} of memory, so it cannot be guaranteed more than that", size(s.memory_mib))));
    }
    Ok(())
}

impl Manager {
    pub(super) fn room(&self) -> Room {
        self.room_of(&self.sys.lock().unwrap())
    }

    pub(super) fn room_of(&self, sys: &System) -> Room {
        Room::of(sys.cpus().len() as u64, sys.total_memory() >> 20, crate::process::cache_that_stays() >> 20, self.ha.given())
    }

    /// The machines that run, the oldest first, and then those that arrive from another node, the containers and
    /// whatever is starting.
    pub(super) fn loads(&self) -> Vec<(u32, Load)> {
        let mut on: Vec<_> = self.entries().iter().filter_map(|e| Some((e.runtime()?.started, e.vm()))).collect();
        // One that has just started does not say yet since when.
        on.sort_by_key(|(since, vm)| (*since == 0, *since, vm.id));
        let mut all: Vec<_> = on.iter().map(|(_, vm)| (vm.id, load(vm))).collect();
        let coming = self.arriving_running().into_iter().map(|vm| (vm.id, load(&vm)));
        // Of the processor they were promised nothing.
        let boxes = self.boxes_memory().into_iter().map(|(id, memory_mib)| (id, Load { memory_mib, ..Default::default() }));
        for (id, l) in coming.chain(boxes).chain(self.starting.0.lock().unwrap().iter().map(|(id, l)| (*id, *l))) {
            if all.iter().all(|(i, _)| *i != id) {
                all.push((id, l));
            }
        }
        all
    }

    /// What everything that runs here could take if all of it used what it has, how much of that is not of the machines
    /// themselves, and what there is for it. In bytes, for the page.
    pub(super) fn all_together(&self) -> (u64, u64, u64) {
        let (all, besides) = all_of(&self.loads());
        (all << 20, besides << 20, self.room().memory_mib << 20)
    }

    /// What is in the way of a machine beside the others.
    fn check_beside(&self, id: u32, new: &Load) -> Vec<Short> {
        let others: Vec<_> = self.loads().into_iter().filter(|(i, _)| *i != id).map(|(_, l)| l).collect();
        self.room().check(&others, new)
    }

    /// For whoever sees the node: how much is missing, and who has it.
    fn refusal(&self, id: u32, new: &Load, no: &[Short]) -> Error {
        let names: BTreeMap<u32, String> = self.entries().iter().map(|e| e.vm()).chain(self.arriving_running()).map(|v| (v.id, v.settings.name)).collect();
        let those = |of: fn(&Load) -> u64| -> Vec<(String, u64)> {
            self.loads().iter().filter(|(i, l)| *i != id && of(l) > 0).map(|(i, l)| (names.get(i).map_or_else(|| i.to_string(), |n| format!("{n} ({i})")), of(l))).collect()
        };
        let said = no.iter().map(|s| match *s {
            Short::Cpu { asked, taken, room } => format!(
                "{} missing. It can guarantee {} in all, and this machine asks for {}{}",
                if taken + asked - room == 100 { "1 core is".into() } else { format!("{} are", cores(taken + asked - room)) }, cores(room), cores(asked), if taken > 0 { format!(". Guaranteed to others: {}", who(those(|l| l.promise.cpu), cores)) } else { String::new() }
            ),
            Short::Memory { asked, taken, room, .. } => {
                let sure = those(|l| l.promise.memory_mib);
                let holders = if sure.is_empty() { "this one".into() } else { who(sure, size) };
                let others: Vec<_> = self.loads().into_iter().filter(|(i, _)| *i != id).collect();
                let (_, besides) = all_of(&others);
                let those = if besides == 0 { size(taken) } else { format!("{}, {} of them for the programs that run them", size(taken), size(besides)) };
                format!("{} of memory are missing. This one needs {}. Those that run may take {those}. All of them may have {} together while some have memory guaranteed ({holders}). {}", size(taken + asked - room), parts(new), size(room), self.room().rest.words())
            }
        });
        Error::conflict(format!("This node could not keep what it guarantees: {}", said.collect::<Vec<_>>().join(". Also, ")))
    }

    /// Why this node cannot guarantee any processor, if it cannot.
    fn no_shares(&self, l: &Load) -> Option<String> {
        self.why_no_groups().filter(|_| l.promise.cpu > 0).map(|why| format!("This node cannot guarantee processor. {why}"))
    }

    /// Takes the place of a machine that is about to start.
    pub(super) fn take_place(&self, vm: &Vm, reader: Reader) -> Result<Place<'_>> {
        let place = self.place(vm.id, load(vm), reader)?;
        match self.no_shares(&load(vm)).filter(|_| reader != Reader::Nobody) {
            Some(why) => Err(Error::conflict(format!("{why}. Take its guarantee away to start it here"))),
            None => Ok(place),
        }
    }

    /// A container that somebody starts. It has no guarantees, but it may take what was guaranteed to a machine.
    pub async fn start_box_asked(&self, id: u32) -> Result<()> {
        let memory_mib = self.known_box(id).map_or(0, |v| v.settings.memory_mib);
        let _place = self.place(id, Load { memory_mib, ..Default::default() }, Reader::Anybody)?;
        self.start_box(id).await
    }

    fn place(&self, id: u32, new: Load, reader: Reader) -> Result<Place<'_>> {
        // One at a time, or two would find the same place free.
        let _turn = self.promising.lock().unwrap();
        if reader != Reader::Nobody {
            let no = self.check_beside(id, &new);
            match reader {
                _ if no.is_empty() => {}
                Reader::WhoSeesTheNode => return Err(self.refusal(id, &new, &no)),
                _ => return Err(Error::conflict("What this node has guaranteed to its machines leaves no place for this one now. Whoever manages the node can see how much is missing")),
            }
        }
        self.starting.0.lock().unwrap().insert(id, new);
        Ok(Place(&self.starting, id))
    }

    /// Why a machine that would run here could not have what it was guaranteed, or would take it from others.
    pub(super) fn no_place_for(&self, vm: &Vm) -> Vec<String> {
        let new = load(vm);
        let no = self.check_beside(vm.id, &new);
        (!no.is_empty()).then(|| self.refusal(vm.id, &new, &no).message).into_iter().chain(self.no_shares(&new)).collect()
    }

    /// A machine that runs is about to change. Only what grows is looked at: with less, nobody loses anything.
    /// What it returns has to be held until the change is written.
    pub(super) fn may_grow(&self, now: &Vm, after: &Vm) -> Result<std::sync::MutexGuard<'_, ()>> {
        let turn = self.promising.lock().unwrap();
        let (old, new) = (load(now), load(after));
        let more_cpu = new.promise.cpu > old.promise.cpu;
        if more_cpu && let Some(why) = self.no_shares(&new) {
            return Err(Error::conflict(why));
        }
        let more_memory = new.memory_mib > old.memory_mib || new.promise.memory_mib > 0 && old.promise.memory_mib == 0;
        let mut no = self.check_beside(now.id, &new);
        no.retain(|s| match s { Short::Cpu { .. } => more_cpu, Short::Memory { .. } => more_memory });
        if no.is_empty() { Ok(turn) } else { Err(self.refusal(now.id, &new, &no)) }
    }

    /// What of the guarantees of each machine that runs is not kept, and why, and how much processor is.
    pub(super) fn promises_kept(&self) -> BTreeMap<u32, (u64, Vec<String>)> {
        let (all, room) = (self.loads(), self.room());
        let loads: Vec<Load> = all.iter().map(|(_, l)| *l).collect();
        let no_shares = self.why_no_groups();
        let memory = room.keeps_memory(&loads);
        let (taken, besides) = all_of(&all);
        let mut out = BTreeMap::new();
        for ((id, l), kept) in all.iter().zip(room.kept_cpu(&loads)) {
            let mut no = vec![];
            if let Some(why) = no_shares.as_ref().filter(|_| l.promise.cpu > 0) {
                no.push(format!("Its processor. {why}"));
            } else if !kept {
                no.push(format!("Its processor: it started where nobody could be asked, and this node can guarantee {} in all. The machines that were running before keep theirs", cores(room.cpu)));
            }
            if l.promise.memory_mib > 0 && !memory {
                no.push(format!("Its memory: the machines that run may take {} together ({} of their own and {} for the programs that run them), and this node has {} for them. {}. If they all use what they have, one of them would be stopped", size(taken), size(taken - besides), size(besides), size(room.memory_mib), room.rest.words()));
            }
            out.insert(*id, (if kept && no_shares.is_none() { l.promise.cpu } else { 0 }, no));
        }
        out
    }
}

#[cfg(test)]
impl Manager {
    pub(super) fn pretend_starting(&self, id: u32, cpu: u64) {
        self.starting.0.lock().unwrap().insert(id, Load { memory_mib: 1, besides: 0, promise: Promise { cpu, memory_mib: 0 } });
    }
}

#[cfg(test)]
mod tests {
    use super::super::backup::tests::Lab;
    use super::*;
    use oxhive_placement::promise::Given;
    use crate::resources::Resources;

    fn sure(cpu: Option<u32>, memory: Option<u64>) -> Option<Resources> {
        Some(Resources { cpu_guaranteed: cpu, memory_guaranteed: memory, ..Default::default() })
    }

    async fn other(lab: &Lab, id: u32, resources: Option<Resources>, memory_mib: u64) {
        let s: Settings = serde_json::from_value(json!({ "name": format!("m{id}"), "cores": 1, "memory_mib": memory_mib, "networks": [], "resources": resources })).unwrap();
        lab.0.create(Some(id), s, vec![]).await.unwrap();
    }

    fn text(r: Result<impl Sized>) -> String {
        r.err().expect("it was refused").message
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_promise_is_refused_with_what_the_others_have() {
        let lab = Lab::new().await;
        let m = &lab.0;
        let (e, room) = (m.entry(100).unwrap(), m.room());
        let to = |s: &Settings, resources| Settings { resources, ..s.clone() };
        let s = e.vm().settings;
        assert!(text(m.update(100, to(&s, sure(Some(s.cores * 100 + 1), None)), false).await).contains("cannot be guaranteed more"));
        assert!(text(m.update(100, to(&s, sure(None, Some(s.memory_mib + 1))), false).await).contains("cannot be guaranteed more"));
        // The whole room, so that whatever comes next is one too many.
        let full = Load { memory_mib: 1, besides: 0, promise: Promise { cpu: room.cpu, memory_mib: 0 } };
        m.starting.0.lock().unwrap().insert(900, full);
        // It is off, so nothing is promised yet.
        m.update(100, to(&s, sure(Some(50), None)), false).await.unwrap();
        let said = text(m.start_told(100).await);
        assert!(said.contains("0.5 cores are missing") && said.contains(&format!("to others: 900 {}", cores(room.cpu))), "{said}");
        let said = text(m.start(100).await);
        assert!(said.contains("leaves no place") && !said.contains("cores"), "nothing of how loaded the node is: {said}");
        assert!(m.starting.0.lock().unwrap().keys().eq([&900]), "a start that was refused leaves its place");
        // Nobody would read that one, so it starts, and it is said.
        m.start_unseen(100).await.unwrap();
        assert!(m.starting.0.lock().unwrap().keys().eq([&900]));
        let kept = m.promises_kept();
        // The one that already ran goes first, whoever came before.
        assert_eq!((kept[&100].0, kept[&100].1.len()), (50, 0));
        assert_eq!((kept[&900].0, kept[&900].1.len()), (0, 1), "{:?}", kept[&900]);
        // While it runs, more is refused, less is not, and something else is not this.
        let two = Settings { cores: 2, ..s.clone() };
        assert!(text(m.update(100, to(&s, sure(Some(51), None)), false).await).contains("could not keep"));
        assert_eq!(e.vm().settings.resources, sure(Some(50), None));
        m.update(100, Settings { note: "x".into(), ..to(&s, None) }, false).await.unwrap();
        m.update(100, to(&s, sure(Some(20), None)), false).await.unwrap();
        // What waits for the next start counts then.
        m.update(100, to(&two, sure(Some(20), None)), true).await.unwrap();
        assert_eq!(m.promises_kept()[&100].0, 20);
        m.starting.0.lock().unwrap().clear();
        m.update(100, to(&s, sure(Some(60), None)), false).await.unwrap();
        m.stop(100).await.unwrap();
        assert!(m.promises_kept().is_empty());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn memory_that_is_guaranteed_is_not_given_twice() {
        let lab = Lab::new().await;
        let m = &lab.0;
        let room = m.room().memory_mib;
        other(&lab, 101, sure(None, Some(32)), 64).await;
        other(&lab, 102, None, 64).await;
        m.start(102).await.unwrap();
        // Without a guarantee, as many as somebody wants.
        let rest = |m| Load { memory_mib: m, ..Default::default() };
        m.starting.0.lock().unwrap().insert(900, rest(room));
        assert!(m.no_place_for(&m.entry(100).unwrap().vm()).is_empty());
        assert!(text(m.start_told(101).await).contains("memory guaranteed"));
        m.starting.0.lock().unwrap().insert(900, rest(room - 2 * taken(64, 0)));
        m.start(101).await.unwrap();
        // It is full now, also for one that asks for nothing, wherever it comes from.
        let s = m.entry(100).unwrap().vm().settings;
        let said = text(m.start_told(100).await);
        let needs = load(&m.entry(100).unwrap().vm());
        assert!(needs.besides >= 128 && said.contains(&format!("{} of memory are missing", size(needs.memory_mib))) && said.contains(&format!("({} of its own and {} for the program", size(s.memory_mib), size(needs.besides))) && said.contains("(m101 (101) 32 MiB)"), "{said}");
        assert_eq!(m.no_place_for(&m.entry(100).unwrap().vm()).len(), 1);
        m.start_unseen(100).await.unwrap();
        let kept = m.promises_kept();
        assert!(kept[&101].1[0].contains("Its memory") && kept[&100].1.is_empty(), "{kept:?}");
        let mine = m.entry(102).unwrap().vm().settings;
        assert!(text(m.update(102, Settings { resources: sure(None, Some(1)), ..mine }, false).await).contains("m101 (101)"));
        // Whether anything was guaranteed or not, the page says what they could take.
        assert_eq!(m.all_together(), ((room + needs.memory_mib) << 20, (2 * 128 + needs.besides) << 20, room << 20));
        assert_eq!(m.node()["memory_could"], json!((room + needs.memory_mib) << 20));
        m.stop(100).await.unwrap();
        assert!(m.promises_kept()[&101].1.is_empty(), "it is kept as soon as there is room");
        for id in [101, 102] {
            m.stop(id).await.unwrap();
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn there_is_room_from_the_first_moment() {
        let room = Lab::new().await.0.room();
        assert!(room.cpu >= 90 && room.memory_mib > 0, "{room:?}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn what_a_person_gave_for_the_cluster_rules_here_too() {
        let lab = Lab::new().await;
        let m = &lab.0;
        let own = m.room();
        other(&lab, 101, sure(None, Some(32)), 64).await;
        let mib = [100, 101].iter().map(|id| load(&m.entry(*id).unwrap().vm()).memory_mib).sum::<u64>() - 64;
        m.ha_look(Some(Given { mib, chosen: true }));
        assert_eq!(m.room().memory_mib, mib);
        m.start(101).await.unwrap();
        let said = text(m.start_told(100).await);
        assert!(said.contains("64 MiB of memory are missing") && said.contains("It was given that much for the cluster"), "{said}");
        m.ha_look(None);
        assert_eq!(m.room(), own);
        m.start(100).await.unwrap();
        for id in [100, 101] {
            m.stop(id).await.unwrap();
        }
    }

    #[test]
    fn names_only_a_few() {
        let all = |n: u64| (1..=n).map(|i| (format!("m{i}"), i * 100)).collect();
        assert_eq!(who(all(2), cores), "m2 2 cores, m1 1 core");
        assert!(who(all(9), cores).ends_with("m5 5 cores and 4 more"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn two_that_start_at_once_are_not_promised_the_same() {
        let lab = Lab::new().await;
        let m = &lab.0;
        for id in 101..105 {
            other(&lab, id, sure(Some(100), None), 64).await;
        }
        let taken = Load { memory_mib: 1, besides: 0, promise: Promise { cpu: m.room().cpu - 199, memory_mib: 0 } };
        m.starting.0.lock().unwrap().insert(900, taken);
        let done = futures_util::future::join_all((101..105).map(|id| m.start(id))).await;
        assert_eq!(done.iter().filter(|d| d.is_ok()).count(), 1);
        assert!(m.promises_kept().values().all(|k| k.1.is_empty()));
        for id in 101..105 {
            let _ = m.stop(id).await;
        }
    }
}
