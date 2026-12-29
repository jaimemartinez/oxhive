//! The memory that the guests give back, through the balloon of QEMU. When, and how much, is in `crate::given`.
//!
//! How much each one is without is kept by its QEMU, so nothing is lost when this service restarts or the
//! machine moves.

use super::*;
use crate::given::{Guest, decide};

const EVERY: Duration = Duration::from_secs(5);
/// While somebody is without part of its memory: whoever uses it notices each second that it is missing.
const SOON: Duration = Duration::from_secs(1);
/// Seconds without news after which its driver is taken for gone.
const SILENCE: u64 = 30;
/// One that needed its memory back is not asked again for a while.
const REST: Duration = Duration::from_secs(600);

#[derive(Default)]
pub(super) struct Given {
    /// Of which process this is.
    pid: u32,
    /// How often its system is asked how much it has.
    every: Duration,
    /// Its system tells how much memory it has free. False also until it does for the first time.
    answers: bool,
    /// The same, in the look before.
    answered: bool,
    /// In MiB.
    gone: u64,
    /// What was taken from it between the last two looks.
    took: u64,
    available: u64,
    swapped: Option<u64>,
    hurt: Option<Instant>,
    said: Option<String>,
}

/// For the page: without how much it is and what it could still give, in bytes.
pub(super) struct GivenView {
    pub gone: u64,
    pub available: Option<u64>,
    pub said: Option<String>,
}

const SILENT: &str = "Its memory cannot be asked back: its system does not answer. It takes the driver of the balloon of VirtIO, which Linux has and Windows needs installed";

const PINNED: &str = "Its memory cannot be asked back: it has a card of the node, which needs all of it in its place";

/// QEMU says the most there can be for what the guest did not tell.
fn told(v: &Value) -> Option<u64> {
    v.as_u64().filter(|n| *n != u64::MAX)
}

impl Entry {
    /// What its guest says of its memory. Nothing for a machine that has no way to give it back.
    async fn look_at_memory(&self, pid: u32) -> Result<Option<Guest>> {
        let vm = self.vm();
        if !vm.shape.is_some_and(|s| s.gives) || self.runtime().is_none_or(|r| r.status != "running") {
            return Ok(None);
        }
        if self.has_card() {
            *self.given.lock().unwrap() = Given { pid, said: Some(PINNED.into()), ..Default::default() };
            return Ok(None);
        }
        let path = format!("/machine/peripheral/{}", qemu::BALLOON);
        let (known, now, gone) = { let g = self.given.lock().unwrap(); (g.pid == pid, g.every, g.gone) };
        let every = if known && gone > 0 { SOON } else { EVERY };
        if !known || now != every {
            self.qmp("qom-set", Some(json!({ "path": path, "property": "guest-stats-polling-interval", "value": every.as_secs() }))).await?;
            let mut g = self.given.lock().unwrap();
            if !known {
                *g = Given { pid, ..Default::default() };
            }
            g.every = every;
        }
        let stats = self.qmp("qom-get", Some(json!({ "path": path, "property": "guest-stats" }))).await?;
        let actual = self.qmp("query-balloon", None).await?["actual"].as_u64().unwrap_or(0) >> 20;
        let (r, shape) = (vm.settings.resources.unwrap_or_default(), vm.shape.unwrap_or_default());
        let (whole, base) = (vm.settings.memory_mib, if shape.more_mib > 0 { shape.memory_mib } else { vm.settings.memory_mib });
        let (told_at, s) = (stats["last-update"].as_u64().unwrap_or(0), &stats["stats"]);
        let available = told(&s["stat-available-memory"]).map(|b| b >> 20);
        let mut g = self.given.lock().unwrap();
        g.said = None;
        let gone = base.saturating_sub(actual);
        let took = gone.saturating_sub(g.gone);
        // What its system says may be from before it was taken, so it counts in the next look too.
        let lately = took.max(std::mem::replace(&mut g.took, took));
        g.gone = gone;
        g.answers = told_at > 0 && crate::tasks::now().saturating_sub(told_at) < SILENCE && available.is_some();
        let before = g.answered.then_some(g.available);
        (g.available, g.answered) = (available.unwrap_or(0), g.answers);
        let swapped = told(&s["stat-swap-out"]);
        let wrote = g.swapped.zip(swapped).is_some_and(|(old, new)| new > old);
        g.swapped = swapped;
        // Never without half of what it started with: a system needs some memory at the beginning of it.
        let floor = r.memory_guaranteed.unwrap_or(whole / 2).max(whole.saturating_sub(base / 2));
        let mut guest = Guest { id: vm.id, kind: r.importance, whole, gone: g.gone, available: g.available, floor, pressed: false, rests: false };
        guest.pressed = !g.answers || wrote || guest.is_tight(before, lately);
        if guest.pressed && g.answers && (wrote || g.gone > 0) {
            g.hurt = Some(Instant::now());
        }
        guest.rests = g.hurt.is_some_and(|h| h.elapsed() < REST);
        Ok(Some(guest))
    }

    /// While it runs; nothing if it has no way to give it back or nobody has looked yet.
    pub(super) fn given_view(&self) -> Option<GivenView> {
        let (pid, g) = (self.runtime()?.pid, self.given.lock().unwrap());
        (g.pid == pid && self.vm().shape.is_some_and(|s| s.gives)).then(|| GivenView {
            gone: g.gone << 20,
            available: g.answers.then_some(g.available << 20),
            said: g.said.clone().or_else(|| (!g.answers).then(|| SILENT.into())),
        })
    }
}

impl Manager {
    pub async fn follow_memory(self: Arc<Self>) {
        let mut last = Instant::now();
        loop {
            let short = self.entries().iter().any(|e| e.given_view().is_some_and(|g| g.gone > 0));
            tokio::time::sleep(if short { SOON } else { EVERY }).await;
            // In between, only whoever needs it is looked after.
            let whole = !short || last.elapsed() >= EVERY;
            if whole {
                last = Instant::now();
            }
            let (free, total) = {
                let mut sys = self.sys.lock().unwrap();
                sys.refresh_memory();
                let (total, free) = crate::process::memory(&sys);
                (free >> 20, total >> 20)
            };
            self.ask_memory(free, total, whole).await;
        }
    }

    /// One look at all of them. `free` and `total` are of the node, in MiB. If it is not `whole`, it only gives back
    /// all of it to whoever is short.
    pub(super) async fn ask_memory(&self, free: u64, total: u64, whole: bool) {
        let on: Vec<_> = self.entries().into_iter().filter_map(|e| { let pid = e.runtime()?.pid; Some((e, pid)) }).collect();
        // All at once: one that does not answer must not keep the others waiting.
        let seen = futures_util::future::join_all(on.iter().map(|(e, pid)| async move {
            match tokio::time::timeout(EVERY, e.look_at_memory(*pid)).await.unwrap_or_else(|_| Err(Error::conflict("QEMU does not answer"))) {
                Ok(g) => g,
                Err(err) => {
                    e.given.lock().unwrap().said = Some(format!("Its memory cannot be asked back: {}", err.message));
                    None
                }
            }
        })).await;
        let guests: Vec<_> = seen.into_iter().flatten().collect();
        for (id, gone) in decide(free, total, &guests) {
            if !whole && !guests.iter().any(|g| g.id == id && g.pressed) {
                continue;
            }
            let Some((e, _)) = on.iter().find(|(e, _)| e.vm().id == id) else { continue };
            let had = e.given.lock().unwrap().gone;
            // Nothing is taken from one that something is being done with. It can always have it back.
            let op = e.op.try_lock();
            if gone > had && (op.is_err() || e.moving.lock().unwrap().is_some()) {
                continue;
            }
            let vm = e.vm();
            let base = vm.shape.filter(|s| s.more_mib > 0).map_or(vm.settings.memory_mib, |s| s.memory_mib);
            if let Ok(Err(err)) = tokio::time::timeout(EVERY, e.qmp("balloon", Some(json!({ "value": base.saturating_sub(gone) << 20 })))).await {
                eprintln!("Warning: the memory of machine {id} could not be changed: {}", err.message);
            }
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::super::backup::tests::Lab;
    use crate::model::Seat;
    use super::*;

    async fn has_balloon(m: &Manager) -> bool {
        m.entry(100).unwrap().qmp("query-balloon", None).await.is_ok()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_machine_only_gets_the_device_when_it_is_new_or_somebody_asks() {
        let lab = Lab::new().await;
        let (m, e) = (&lab.0, lab.0.entry(100).unwrap());
        assert!(e.vm().settings.gives_back(), "a new one has it");
        // As one from before.
        let mut vm = e.vm();
        vm.settings.give_back = None;
        m.save(&e, vm.clone()).unwrap();
        m.start(100).await.unwrap();
        assert!(!has_balloon(m).await);
        m.ask_memory(0, 1000, true).await;
        assert!(e.given_view().is_none());
        // Whoever does not know about it changes nothing.
        m.update(100, Settings { name: "other".into(), ..vm.settings.clone() }, false).await.unwrap();
        assert!(!e.vm().settings.gives_back());
        let on = Settings { give_back: Some(true), ..e.vm().settings };
        assert!(m.update(100, on.clone(), false).await.is_err(), "not while it runs");
        m.update(100, on, true).await.unwrap();
        assert!(hot::changes(&e.vm())[0].contains("gives its free memory back"));
        assert!(!has_balloon(m).await && !e.vm().settings.gives_back());
        m.stop(100).await.unwrap();
        m.start(100).await.unwrap();
        assert!(has_balloon(m).await && e.vm().settings.gives_back());
        let names = |l: Vec<Value>| l.iter().map(|v| v["name"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!(names(m.held_by(&[])), ["other"], "an earlier version could not move it");
        assert!(m.held_by(&["give_back".into(), "generation".into()]).is_empty());
        m.stop(100).await.unwrap();
        assert!(m.held_by(&[]).is_empty());
        // With a disk where it goes.
        let mut vm = e.vm();
        vm.settings.give_back = None;
        vm.disks[0].seat = Some(Seat::Fixed(qemu::BALLOON_PLACE));
        m.save(&e, vm.clone()).unwrap();
        let no = m.update(100, Settings { give_back: Some(true), ..vm.settings }, false).await.unwrap_err();
        assert!(no.message.contains("has the place"), "{}", no.message);
    }

    /// That a machine can move while it runs matters more than its free memory.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_new_machine_has_it_only_if_every_node_could_receive_it() {
        let lab = Lab::new().await;
        let m = &lab.0;
        let settings = Settings { name: "new".into(), give_back: None, ..m.entry(100).unwrap().vm().settings };
        let new = async |s: &Settings| {
            let id = m.create(None, s.clone(), vec![]).await.unwrap();
            m.entry(id).unwrap().vm().settings.gives_back()
        };
        let copy = async |name: &str| {
            let id = m.clone_vm(100, serde_json::from_value(json!({ "name": name })).unwrap()).await.unwrap();
            m.entry(id).unwrap().vm().settings.gives_back()
        };
        assert!(m.without_returns().is_empty() && new(&settings).await && copy("one").await, "a node alone");
        let node = "a".repeat(64);
        m.nodes.pair(crate::nodes::Peer { name: "other".into(), fingerprint: node.clone(), address: None }).unwrap();
        assert_eq!(m.node()["memory_returns_not_in"], json!(["other"]), "it has not said anything yet");
        assert!(!new(&settings).await && !copy("two").await);
        assert!(new(&Settings { give_back: Some(true), ..settings.clone() }).await, "whoever asks for it has it");
        m.shared.heard_as(&node, &["ipv6", "names", "newer-networks"]);
        assert!(!new(&settings).await, "an earlier version");
        m.shared.heard_as(&node, &["memory-returns"]);
        assert!(m.without_returns().is_empty() && new(&settings).await);
        // It went back to the version before.
        m.shared.heard_as(&node, &["names"]);
        assert!(!new(&settings).await);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn one_whose_system_does_not_answer_is_left_alone_and_it_is_said() {
        let lab = Lab::new().await;
        let (m, e) = (&lab.0, lab.0.entry(100).unwrap());
        m.start(100).await.unwrap();
        for _ in 0..3 {
            m.ask_memory(0, 100_000, true).await;
        }
        let v = e.given_view().unwrap();
        assert!(v.gone == 0 && v.available.is_none() && v.said.unwrap().contains("does not answer"));
        assert_eq!(e.qmp("query-balloon", None).await.unwrap()["actual"], 64 << 20);
        // With a card of the node it is not even asked.
        let card = json!({ "slot": 11, "device": "pci:10de:2684:port:0000:00/01.0/00.0", "name": "A card", "what": "Other" });
        m.save(&e, Vm { devices: vec![serde_json::from_value(card).unwrap()], ..e.vm() }).unwrap();
        m.ask_memory(0, 100_000, true).await;
        assert!(e.given_view().unwrap().said.unwrap().contains("card of the node"));
        m.save(&e, Vm { devices: vec![], ..e.vm() }).unwrap();
        m.ask_memory(0, 100_000, true).await;
        assert!(e.given_view().unwrap().said.unwrap().contains("does not answer"));
        m.stop(100).await.unwrap();
        assert!(e.given_view().is_none());
    }
}
