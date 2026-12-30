//! Starts machines together with the node.
//!
//! Machines outlive the server, so a new server does not mean that the node has booted: the
//! sequence runs once per boot. The machines still to be started are on disk, so that a server
//! that dies halfway leaves the rest to the next one and not the whole sequence.

use super::actions::Act;
use super::*;
use crate::tasks::{Tasks, now};
use tokio::sync::oneshot;

/// Waits between attempts: what is missing right after booting (a drive, a bridge) takes a while.
const RETRIES: [Duration; 3] = [Duration::from_secs(10), Duration::from_secs(30), Duration::from_secs(60)];
/// How many start at the same time. Each one is ready much sooner while those that already run are few, so they do not
/// wait for each other unless somebody asked for it.
const TOGETHER: usize = 32;
/// Without an identity from the system, two boots further apart than this are different.
const TOLERANCE_SECS: u64 = 60;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Boot {
    /// Given by Linux.
    id: Option<String>,
    /// Unix seconds, calculated from the uptime: it moves if the clock is corrected.
    at: u64,
    uptime: u64,
}

impl Boot {
    fn current() -> Self {
        let id = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok().map(|s| s.trim().to_string());
        let uptime = System::uptime();
        Self { id, at: now().saturating_sub(uptime), uptime }
    }

    fn is_same(&self, later: &Self) -> bool {
        match (&self.id, &later.id) {
            (Some(a), Some(b)) => a == b,
            _ => later.uptime >= self.uptime && self.at.abs_diff(later.at) <= TOLERANCE_SECS,
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Queue {
    boot: Boot,
    /// Not started yet, in order.
    waiting: Vec<u32>,
}

/// Those that start with the node.
fn in_order(vms: impl Iterator<Item = Vm>) -> Vec<u32> {
    let mut list: Vec<_> = vms.filter_map(|v| Some((v.settings.autostart?.order, v.id))).collect();
    list.sort_unstable();
    list.into_iter().map(|(_, id)| id).collect()
}

async fn all_of(first: &mut VecDeque<oneshot::Receiver<bool>>) {
    for f in first.drain(..) {
        let _ = f.await;
    }
}

impl Manager {
    fn save_queue(&self, q: &Queue) {
        let written = serde_json::to_vec(q).map_err(Into::into).and_then(|b| write_atomic(&self.data.join("autostart.json"), &b));
        if let Err(e) = written {
            eprintln!("Warning: could not record the automatic start: {e:#}");
        }
    }

    pub(super) fn is_waiting(&self, id: u32) -> bool {
        self.autostart.lock().unwrap().waiting.contains(&id)
    }

    /// Whether it was waiting. If a start is under way, it still finishes.
    pub(super) fn cancel_autostart(&self, id: u32) -> bool {
        let mut q = self.autostart.lock().unwrap();
        let Some(i) = q.waiting.iter().position(|w| *w == id) else { return false };
        q.waiting.remove(i);
        self.save_queue(&q);
        true
    }

    fn saved_queue(&self) -> anyhow::Result<Option<Queue>> {
        match std::fs::read(self.data.join("autostart.json")) {
            Ok(b) => Ok(Some(serde_json::from_slice(&b)?)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Before the node switches these off. After another boot everything starts as always; but if
    /// the boot turns out to be the same (some restarts keep the kernel), the next server would
    /// take them for switched off by somebody.
    pub(super) fn start_again(&self, running: &[Vm]) {
        let Ok(Some(q)) = self.saved_queue() else { return };
        if q.boot.is_same(&Boot::current()) {
            let vms = self.entries().into_iter().map(|e| e.vm());
            let waiting = in_order(vms.filter(|v| q.waiting.contains(&v.id) || running.iter().any(|r| r.id == v.id)));
            self.save_queue(&Queue { waiting, ..q });
        }
    }

    fn plan_autostart(&self, boot: Boot) {
        let waiting = match self.saved_queue() {
            Ok(Some(q)) if q.boot.is_same(&boot) => q.waiting,
            Ok(_) => {
                let mut all = in_order(self.entries().iter().map(|e| e.vm()));
                // Those that a rule has on at this hour come after.
                let wanted = self.wanted_by_rules(now());
                let on = self.entries().into_iter().map(|e| e.vm()).filter(|v| v.identity.as_ref().is_some_and(|u| wanted.get(u) == Some(&(Act::Start, true))));
                let more: Vec<u32> = on.map(|v| v.id).filter(|id| !all.contains(id)).collect();
                all.extend(more);
                all
            }
            // Better not to start anything than to start what somebody switched off.
            Err(e) => {
                eprintln!("Warning: automatic start skipped, its record cannot be read: {e:#}");
                vec![]
            }
        };
        let mut q = self.autostart.lock().unwrap();
        *q = Queue { boot, waiting };
        self.save_queue(&q);
    }

    /// The machines count as waiting as soon as this is called, before the first request arrives.
    pub fn autostart(self: Arc<Self>, tasks: Arc<Tasks>) -> impl Future<Output = ()> {
        self.plan_autostart(Boot::current());
        async move {
            // What the previous server or boot left must be known before starting anything.
            self.adopt().await;
            self.start_waiting(&tasks, &RETRIES).await;
            loop {
                tokio::time::sleep(Duration::from_secs(60)).await;
                self.follow_clock(Boot::current());
            }
        }
    }

    /// While we are alive the boot is the same: if its time moves, the clock was corrected, and
    /// the next server must not take it for another boot.
    fn follow_clock(&self, seen: Boot) {
        let mut q = self.autostart.lock().unwrap();
        if seen.id.is_none() && seen.at.abs_diff(q.boot.at) > 5 {
            q.boot = seen;
            self.save_queue(&q);
        }
    }

    pub(super) async fn start_waiting(self: &Arc<Self>, tasks: &Arc<Tasks>, retries: &'static [Duration]) {
        let list = self.autostart.lock().unwrap().waiting.clone();
        // Those of the same order that have not ended their first attempt, and that order.
        let (mut under_way, mut last) = (VecDeque::new(), None);
        for id in list {
            let order = self.entry(id).ok().and_then(|e| e.vm().settings.autostart.map(|a| a.order));
            if order != last {
                all_of(&mut under_way).await;
                last = order;
            }
            while under_way.len() >= TOGETHER {
                let _ = under_way.pop_front().unwrap().await;
            }
            // Cancelled, or gone, while the previous ones started.
            if !self.is_waiting(id) {
                continue;
            }
            let wanted = self.wanted_by_rules(now());
            let start = |vm: Vm| match vm.identity.and_then(|u| wanted.get(&u).copied()) {
                // What a rule switched off stays off until its hour, or until a person starts it.
                Some((Act::Stop, _)) => None,
                Some((Act::Start, true)) => Some(vm.settings.autostart.map_or(0, |a| a.delay_secs)),
                _ => vm.settings.autostart.map(|a| a.delay_secs),
            };
            let Some(delay) = self.entry(id).ok().filter(|e| !e.ha.is_marked() && !self.died_leaving(e)).and_then(|e| start(e.vm())) else {
                self.cancel_autostart(id);
                continue;
            };
            let (tx, first) = oneshot::channel();
            let this = self.clone();
            tasks.spawn("automatic start", Some(id), "oxhive", async move { this.start_with_retries(id, retries, tx).await });
            // One that fails goes on trying by itself, without holding up the rest.
            if delay == 0 {
                under_way.push_back(first);
                continue;
            }
            all_of(&mut under_way).await;
            if first.await.unwrap_or(false) {
                tokio::time::sleep(Duration::from_secs(delay.into())).await;
            }
        }
        all_of(&mut under_way).await;
    }

    /// Tells `first` whether the first attempt worked.
    async fn start_with_retries(self: Arc<Self>, id: u32, retries: &[Duration], first: oneshot::Sender<bool>) -> Result<Option<String>> {
        // Somebody may have to type a passphrase, which nobody knows when: meanwhile it waits, and holds up no other.
        let mut first = Some(first);
        if self.keys_closed_for(id) {
            let _ = first.take().map(|f| f.send(false));
            self.wait_for_keys(id, || self.is_waiting(id)).await;
            if !self.is_waiting(id) {
                return Err(Error::conflict("Automatic start cancelled"));
            }
        }
        let mut result = self.power_on(id, true, Reader::Nobody).await;
        let _ = first.take().map(|f| f.send(result.is_ok()));
        for wait in retries {
            let since = Instant::now();
            while result.is_err() && self.is_waiting(id) && since.elapsed() < *wait {
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            if result.is_ok() || !self.is_waiting(id) {
                break;
            }
            result = self.power_on(id, true, Reader::Nobody).await;
        }
        if self.cancel_autostart(id) {
            result.map_err(|e| Error { message: format!("Gave up after {} attempts. {}", retries.len() + 1, e.message), ..e })?;
            return Ok(self.not_kept(id));
        }
        // Somebody decided for it in the meantime.
        match self.entry(id) {
            Ok(e) if e.runtime().is_some() => Ok(self.not_kept(id)),
            _ => Err(Error::conflict("Automatic start cancelled")),
        }
    }
}

#[cfg(test)]
impl Manager {
    pub(super) fn pretend_all_started(&self) {
        self.save_queue(&Queue { boot: Boot::current(), waiting: vec![] });
    }

    /// What a server that begins now would start.
    pub(super) fn planned(&self) -> Vec<u32> {
        self.plan_autostart(Boot::current());
        self.autostart.lock().unwrap().waiting.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Autostart;
    use crate::tasks::State;

    const QUICK: [Duration; 2] = [Duration::from_millis(300); 2];
    const PATIENT: [Duration; 1] = [Duration::from_secs(60)];

    fn boot(id: Option<&str>, at: u64, uptime: u64) -> Boot {
        Boot { id: id.map(Into::into), at, uptime }
    }

    struct Lab(Arc<Manager>, Arc<Tasks>, PathBuf);

    impl Lab {
        /// One machine per rule, from 100 on, without disks.
        async fn new(rules: &[Option<(u32, u32)>]) -> Self {
            let data = std::env::temp_dir().join(format!("oxhive-start-{}", crate::auth::random_hex(6).unwrap()));
            std::fs::create_dir_all(&data).unwrap();
            let lab = Self(Self::open(&data), Arc::new(Tasks::load(data.join("tasks.jsonl"))), data);
            for (i, rule) in rules.iter().enumerate() {
                let mut s: Settings = serde_json::from_value(json!({ "name": format!("m{i}"), "cores": 1, "memory_mib": 64, "networks": [] })).unwrap();
                s.autostart = rule.map(|(order, delay_secs)| Autostart { order, delay_secs });
                lab.0.create(None, s, vec![]).await.unwrap();
            }
            lab
        }

        fn open(data: &Path) -> Arc<Manager> {
            let accel = std::env::var("OXHIVE_TEST_ACCEL").unwrap_or("tcg".into());
            Manager::new(data.into(), data.join("backups"), Tools::find(None).unwrap(), vec![accel]).unwrap()
        }

        /// What a new server plans to start.
        fn plan(&self, b: Boot) -> Vec<u32> {
            let m = Self::open(&self.2);
            m.plan_autostart(b);
            m.autostart.lock().unwrap().waiting.clone()
        }

        fn launch(&self, retries: &'static [Duration]) -> tokio::task::JoinHandle<()> {
            self.0.plan_autostart(boot(Some("a"), 0, 0));
            let (m, tasks) = (self.0.clone(), self.1.clone());
            tokio::spawn(async move { m.start_waiting(&tasks, retries).await })
        }

        fn runs(&self, id: u32) -> bool {
            self.0.entry(id).unwrap().runtime().is_some()
        }

        /// Results in the task log, once nothing is pending.
        async fn log(&self) -> Vec<(u32, State, String)> {
            until(|| self.1.list().iter().all(|t| t.ended.is_some())).await;
            self.1.list().into_iter().rev().map(|t| (t.vm.unwrap(), t.state, t.message.unwrap_or_default())).collect()
        }

        async fn block(&self, id: u32) -> std::net::TcpListener {
            let port = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let mut s = self.0.entry(id).unwrap().vm().settings;
            let host = port.local_addr().unwrap().port();
            s.networks = serde_json::from_value(json!([{ "mode": "user", "forwards": [{ "host": host, "guest": 22 }] }])).unwrap();
            self.0.update(id, s, false).await.unwrap();
            port
        }
    }

    impl Drop for Lab {
        fn drop(&mut self) {
            for e in self.0.entries() {
                if let Some(rt) = e.runtime()
                    && self.0.probe(rt.pid).is_some()
                    && crate::process::send(rt.pid, sysinfo::Signal::Kill)
                {
                    crate::process::wait(Pid::from_u32(rt.pid));
                }
            }
            let _ = std::fs::remove_dir_all(&self.2);
        }
    }

    async fn until(done: impl Fn() -> bool) {
        for _ in 0..600 {
            if done() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("it never happens");
    }

    #[test]
    fn tells_boots_apart() {
        let linux = boot(Some("a"), 1000, 50);
        assert!(linux.is_same(&boot(Some("a"), 9000, 60)), "the clock does not matter");
        assert!(!linux.is_same(&boot(Some("b"), 1000, 60)));
        let other = boot(None, 1000, 50);
        assert!(other.is_same(&boot(None, 1030, 400)), "small corrections of the clock");
        assert!(!other.is_same(&boot(None, 1500, 400)));
        assert!(!other.is_same(&boot(None, 1040, 20)), "a quick reboot");
        let here = Boot::current();
        assert!(here.is_same(&Boot::current()));
        assert_eq!(here.id.is_some(), cfg!(target_os = "linux"));
    }

    #[tokio::test]
    async fn plans_once_per_boot() {
        let lab = Lab::new(&[Some((2, 0)), None, Some((1, 0)), Some((1, 0))]).await;
        let first = boot(None, 1000, 10);
        assert_eq!(lab.plan(first.clone()), [102, 103, 100]);
        // The first server died after starting 102; the user then switched 103 off.
        let second = Lab::open(&lab.2);
        second.plan_autostart(boot(None, 1001, 20));
        second.cancel_autostart(102);
        second.stop(103).await.unwrap();
        assert!(second.stop(103).await.is_err(), "it is no longer waiting");
        assert_eq!(lab.plan(boot(None, 1001, 30)), [100], "only what was left");
        second.cancel_autostart(100);
        assert_eq!(lab.plan(boot(None, 1001, 40)), [0; 0]);
        assert_eq!(lab.plan(boot(None, 5000, 10)), [102, 103, 100], "the node booted again");

        // The clock is corrected by an hour while a server is running.
        lab.0.plan_autostart(boot(None, 5000, 20));
        for id in [100, 102, 103] {
            lab.0.cancel_autostart(id);
        }
        lab.0.follow_clock(boot(None, 8600, 100));
        assert_eq!(lab.plan(boot(None, 8600, 200)), [0; 0]);

        std::fs::write(lab.2.join("autostart.json"), b"{").unwrap();
        assert_eq!(lab.plan(boot(None, 99_999, 1)), [0; 0], "in doubt, nothing is started");
        assert_eq!(lab.plan(boot(None, 199_999, 1)).len(), 3);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_failure_does_not_hold_up_the_rest() {
        let lab = Lab::new(&[Some((0, 30)), Some((1, 0)), Some((2, 0)), None]).await;
        let (_forever, late) = (lab.block(100).await, lab.block(101).await);
        let begun = Instant::now();
        let run = lab.launch(&QUICK);
        until(|| lab.1.list().iter().any(|t| t.vm == Some(101))).await;
        drop(late);
        run.await.unwrap();
        let log = lab.log().await;
        assert!(begun.elapsed() < Duration::from_secs(25), "nothing waits for a machine that did not start");
        assert_eq!(log.iter().map(|l| (l.0, l.1)).collect::<Vec<_>>(), [(100, State::Error), (101, State::Ok), (102, State::Ok)]);
        assert!(log[0].2.contains("3 attempts") && log[0].2.contains("in use"), "{}", log[0].2);
        assert_eq!([100, 101, 102, 103].map(|id| lab.runs(id)), [false, true, true, false]);
        assert!(lab.0.autostart.lock().unwrap().waiting.is_empty());

        // The server restarts: what the user switched off stays off.
        lab.0.stop(102).await.unwrap();
        lab.0.disconnect().await;
        let second = Lab::open(&lab.2);
        second.plan_autostart(boot(Some("a"), 0, 0));
        second.adopt().await;
        second.start_waiting(&lab.1, &QUICK).await;
        assert!(second.entry(101).unwrap().runtime().is_some() && second.entry(102).unwrap().runtime().is_none());
        assert_eq!(lab.1.list().len(), 3);
        second.disconnect().await;

        // Automatic start and the labels can be changed on a running machine; the rest waits, if asked to.
        let mut s = lab.0.entry(101).unwrap().vm().settings;
        s.autostart = None;
        lab.0.update(101, s.clone(), false).await.unwrap();
        assert_eq!(lab.0.entry(101).unwrap().vm().settings.autostart, None);
        s.cores = 2;
        assert!(lab.0.update(101, s.clone(), false).await.is_err());
        let vm = || lab.0.entry(101).unwrap().vm();
        lab.0.update(101, s.clone(), true).await.unwrap();
        assert_eq!((vm().settings.cores, vm().next.unwrap().cores), (1, 2));
        let tagged = Settings { tags: vec!["web".into()], note: "Ask Ana".into(), ..vm().settings };
        lab.0.update(101, tagged.clone(), false).await.unwrap();
        assert_eq!((vm().settings.tags, vm().next), (tagged.tags.clone(), Some(Settings { cores: 2, ..tagged.clone() })), "what was waiting is still there");
        lab.0.update(101, tagged.clone(), true).await.unwrap();
        assert_eq!(vm().next, None, "the same it has now: nothing to wait for");
        lab.0.update(101, Settings { cores: 2, ..tagged.clone() }, true).await.unwrap();
        lab.0.stop(101).await.unwrap();
        lab.0.start(101).await.unwrap();
        assert_eq!((vm().settings, vm().next), (Settings { cores: 2, ..tagged }, None));
        lab.0.stop(101).await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn those_of_the_same_order_do_not_wait_for_each_other() {
        let lab = Lab::new(&[Some((0, 0)), Some((0, 0)), Some((1, 0)), Some((1, 2)), Some((1, 0))]).await;
        // The first one does not even begin until it is let go.
        let e = lab.0.entry(100).unwrap();
        let op = e.op.lock().await;
        let run = lab.launch(&QUICK);
        until(|| lab.runs(101)).await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!([102, 103, 104].iter().all(|id| lab.0.is_waiting(*id) && !lab.runs(*id)), "the next order waits for the one before");
        drop(op);
        until(|| lab.runs(102) && lab.runs(103)).await;
        let since = Instant::now();
        assert!(lab.0.is_waiting(104) && !lab.runs(104));
        run.await.unwrap();
        until(|| lab.runs(104)).await;
        assert!(since.elapsed() > Duration::from_secs(1), "somebody asked for that wait");
        lab.log().await;
        for id in 100..105 {
            lab.0.stop(id).await.unwrap();
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn what_was_leaving_waits_for_another_node() {
        let lab = Lab::new(&[Some((0, 0)), Some((1, 0))]).await;
        lab.0.was_leaving(100);
        lab.launch(&QUICK).await.unwrap();
        assert_eq!([100, 101].map(|id| (lab.runs(id), lab.0.is_waiting(id))), [(false, false), (true, false)]);
        // Only once, or it would never start again if its protection was removed.
        assert!(!lab.0.died_leaving(&lab.0.entry(100).unwrap()));
        lab.0.stop(101).await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_user_has_the_last_word() {
        let lab = Lab::new(&[Some((0, 0)), Some((1, 3)), Some((2, 0)), Some((3, 0)), Some((4, 0)), Some((5, 0))]).await;
        let _busy = lab.block(100).await;
        let run = lab.launch(&PATIENT);
        until(|| lab.runs(101)).await;
        assert!(lab.0.view(102).unwrap().waiting && lab.0.view(100).unwrap().waiting);
        // Between attempts, before its turn, started and stopped by hand, disabled and deleted.
        lab.0.stop(100).await.unwrap();
        lab.0.shutdown(102).await.unwrap();
        lab.0.start(103).await.unwrap();
        lab.0.stop(103).await.unwrap();
        let mut s = lab.0.entry(104).unwrap().vm().settings;
        s.autostart = None;
        lab.0.update(104, s, false).await.unwrap();
        lab.0.delete(105).await.unwrap();
        run.await.unwrap();
        let log = lab.log().await;
        assert_eq!(log.len(), 2, "{log:?}");
        assert_eq!((log[0].0, log[0].1, log[0].2.as_str()), (100, State::Error, "Automatic start cancelled"));
        assert_eq!((log[1].0, log[1].1), (101, State::Ok));
        assert_eq!([100, 101, 102, 103, 104].map(|id| lab.runs(id)), [false, true, false, false, false]);
        lab.0.stop(101).await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn stopping_during_the_start_itself_leaves_it_off() {
        let lab = Lab::new(&[Some((0, 0))]).await;
        // The start is held back at its very beginning, and the user stops the machine meanwhile.
        let e = lab.0.entry(100).unwrap();
        let op = e.op.lock().await;
        let run = lab.launch(&QUICK);
        until(|| !lab.1.list().is_empty()).await;
        let m = lab.0.clone();
        let stop = tokio::spawn(async move { m.stop(100).await });
        until(|| !lab.0.is_waiting(100)).await;
        drop(op);
        stop.await.unwrap().unwrap();
        run.await.unwrap();
        assert_eq!(lab.log().await[0].1, State::Error);
        assert!(!lab.runs(100));

        // And once QEMU is already coming up.
        std::fs::remove_file(lab.2.join("autostart.json")).unwrap();
        let run = lab.launch(&QUICK);
        until(|| lab.runs(100)).await;
        lab.0.stop(100).await.unwrap();
        run.await.unwrap();
        lab.log().await;
        assert!(!lab.runs(100));
    }
}
