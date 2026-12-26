//! What is asked to the agent inside each guest, when there is one.
//!
//! Nothing here holds up anything else: without an answer in time, every caller goes on as if
//! there were no agent. The delicate part is a guest told to freeze its file systems: a task of
//! its own always tells it to go on, and a new server asks every guest whether one was left so.

use super::*;
use crate::agent::{self, Connection, Failure, Info, Line};
use std::collections::HashSet;
use tokio::sync::{OwnedMutexGuard, oneshot};

/// A little less than the finest step of the history, which so always finds something new.
const EVERY: Duration = Duration::from_secs(9);
/// For a guest that may be frozen, and for the first moments of the server.
const SOON: Duration = Duration::from_secs(2);
const QUICK: Duration = Duration::from_secs(3);
/// Freezing writes everything pending first.
const FREEZE: Duration = Duration::from_secs(10);
/// Longest that a guest is kept frozen.
const HOLD: Duration = Duration::from_secs(10);
const TRIM: Duration = Duration::from_secs(600);
/// How often a guest that does not leave is asked again.
const BUTTON: Duration = Duration::from_secs(15);

#[derive(Default)]
pub(super) struct Guest {
    line: Arc<tokio::sync::Mutex<Connection>>,
    seen: Mutex<Seen>,
    /// It was told to freeze and it is not certain that it goes on.
    frozen: Arc<AtomicBool>,
    /// It is restarting: when it switches off, it is started again.
    pub(super) returning: AtomicBool,
    /// Its clock stopped with it, and nobody has seen it right since.
    late: Mutex<Option<Late>>,
    #[cfg(test)]
    pub(super) fake: Mutex<Option<Line>>,
}

#[derive(Clone, Default)]
struct Seen {
    /// Of the process it was seen in; another one may be another system.
    pid: u32,
    state: &'static str,
    info: Info,
    /// When it said it.
    at: Option<Instant>,
}

#[derive(Clone, Serialize)]
struct Late {
    #[serde(skip)]
    pid: u32,
    /// Seconds that it was stopped.
    seconds: u64,
    /// When it went on.
    at: u64,
    #[serde(skip)]
    since: Instant,
    #[serde(skip)]
    right: bool,
    /// Its agent answers.
    #[serde(skip)]
    agent: bool,
}

/// A guest with its file systems at rest. It goes on when this is dropped, or after `HOLD`.
pub(super) struct Frozen {
    done: Option<oneshot::Sender<()>>,
    result: oneshot::Receiver<bool>,
}

impl Frozen {
    /// Whether it was at rest until now.
    async fn thaw(mut self) -> bool {
        self.done.take();
        (&mut self.result).await.unwrap_or(false)
    }
}

/// How the disks of a running machine were caught: `Err` says why not at rest.
pub(super) type Rest = std::result::Result<(), String>;

/// For the log of tasks.
pub(super) fn describe_rest(r: &Rest) -> String {
    match r {
        Ok(()) => "Taken with the file systems of the guest at rest".into(),
        Err(why) => format!("Consistent as after a power cut: {why}"),
    }
}

/// Asks until it answers that it goes on. The count of file systems, or nothing if it was not frozen.
async fn thaw(c: &mut Connection, ep: &Endpoint, frozen: &AtomicBool) -> Option<u64> {
    for _ in 0..3 {
        match c.insist(ep, "guest-fsfreeze-thaw", QUICK).await {
            Ok(n) => {
                frozen.store(false, Ordering::SeqCst);
                return n.as_u64().filter(|n| *n > 0);
            }
            Err(Failure::Refused(_)) => {
                // On Windows it also complains when the limit of the system came first.
                if c.call(ep, "guest-fsfreeze-status", None, QUICK).await.is_ok_and(|v| v != "frozen") {
                    frozen.store(false, Ordering::SeqCst);
                    return None;
                }
            }
            Err(Failure::Silent(_)) => {}
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    None
}

impl Entry {
    async fn agent_line(&self, dir: &Path) -> Result<Line> {
        #[cfg(test)]
        if let Some(l) = self.guest.fake.lock().unwrap().clone() {
            return Ok(l);
        }
        Ok(agent::line(&self.qmp("query-chardev", None).await?, dir))
    }

    /// The agent, for whoever has to speak to it now.
    async fn agent(&self, dir: &Path) -> std::result::Result<(Endpoint, OwnedMutexGuard<Connection>), String> {
        let ep = match self.agent_line(dir).await {
            Ok(Line::Open(ep)) => ep,
            Ok(Line::Closed) => return Err("there is no guest agent running in it".into()),
            Ok(Line::Missing) => return Err("it was started without a connection for the guest agent".into()),
            Err(e) => return Err(e.message),
        };
        let line = tokio::time::timeout(QUICK, self.guest.line.clone().lock_owned()).await;
        Ok((ep, line.map_err(|_| "its guest agent is busy".to_string())?))
    }

    /// Whether a guest agent answers in it now.
    pub(super) async fn guest_speaks(&self, dir: &Path) -> bool {
        match self.agent(dir).await {
            Ok((ep, mut c)) => c.call(&ep, "guest-ping", None, QUICK).await.is_ok(),
            Err(_) => false,
        }
    }

    /// When it went on with its memory, if it is still that process.
    pub(super) fn went_on(&self) -> Option<Instant> {
        let pid = self.runtime()?.pid;
        self.guest.late.lock().unwrap().as_ref().filter(|l| l.pid == pid).map(|l| l.since)
    }

    /// Its process is another one, or there is none.
    pub(super) fn forget_guest(&self) {
        self.guest.frozen.store(false, Ordering::SeqCst);
        *self.guest.seen.lock().unwrap() = Seen::default();
    }

    /// `state` is `up`, `quiet` (nobody answers) or `missing` (this process has no connection for it).
    pub(super) fn guest_view(&self) -> Option<Value> {
        let pid = self.runtime()?.pid;
        let s = self.guest.seen.lock().unwrap().clone();
        if s.pid != pid {
            return None;
        }
        let mut v = json!(s.info);
        v["state"] = json!(s.state);
        if let Some(l) = self.guest.late.lock().unwrap().as_ref().filter(|l| l.pid == pid && !l.right) {
            v["late"] = json!(l);
        }
        Some(v)
    }

    /// Bytes received and sent as the guest counts them, and when it said so.
    pub(super) fn guest_traffic(&self, pid: u32) -> Option<(Instant, (u64, u64))> {
        let s = self.guest.seen.lock().unwrap();
        (s.pid == pid).then_some(())?;
        s.at.zip(s.info.traffic)
    }

    /// Puts the file systems of the guest at rest. Do as little as possible until `thaw`.
    async fn freeze(&self, dir: &Path) -> std::result::Result<Frozen, String> {
        let (ep, mut line) = self.agent(dir).await?;
        line.call(&ep, "guest-ping", None, QUICK).await.map_err(|e| e.to_string())?;
        let frozen = self.guest.frozen.clone();
        let ((ready, is_ready), (done, is_done), (tell, result)) = (oneshot::channel(), oneshot::channel(), oneshot::channel());
        // From here on it does not matter what becomes of whoever asked for it.
        tokio::spawn(async move {
            frozen.store(true, Ordering::SeqCst);
            let r = match line.call(&ep, "guest-fsfreeze-freeze", None, FREEZE).await {
                Ok(n) if n.as_u64().is_some_and(|n| n > 0) => Ok(()),
                Ok(_) => Err("the guest agent found nothing to put at rest".to_string()),
                Err(e) => Err(e.to_string()),
            };
            let good = r.is_ok();
            let mut in_time = false;
            if ready.send(r).is_ok() && good {
                in_time = tokio::time::timeout(HOLD, is_done).await.is_ok();
            }
            let thawed = thaw(&mut line, &ep, &frozen).await.is_some();
            let _ = tell.send(in_time && thawed);
        });
        is_ready.await.map_err(|_| "internal failure".to_string())??;
        Ok(Frozen { done: Some(done), result })
    }
}

/// The guest while something is done to its disks, frozen if it could be.
pub(super) struct Resting(std::result::Result<Frozen, String>);

impl Resting {
    pub(super) async fn new(e: &Entry, dir: &Path) -> Self {
        Self(e.freeze(dir).await)
    }

    pub(super) async fn end(self) -> Rest {
        if self.0?.thaw().await { Ok(()) } else { Err("the guest did not stay at rest long enough".into()) }
    }
}

impl Manager {
    // ---- Following every guest ----

    /// Looks at one guest. Bounded, whatever is inside.
    pub(super) async fn look(&self, e: &Entry) {
        // Its connection moves with it: nobody else should speak now.
        if e.require_here().is_err() {
            return;
        }
        let Some(rt) = e.runtime().filter(|r| r.status == "running") else { return };
        let vm = e.vm();
        let Ok(line) = e.agent_line(&self.vm_dir(vm.id)).await else { return };
        let mut seen = e.guest.seen.lock().unwrap().clone();
        if seen.pid != rt.pid {
            seen = Seen { pid: rt.pid, ..Default::default() };
        }
        seen.state = match line {
            Line::Missing => "missing",
            Line::Closed => "quiet",
            Line::Open(ep) => {
                // Somebody is using it, so there is nothing to find out.
                let Ok(mut c) = e.guest.line.clone().try_lock_owned() else { return };
                let status = c.call(&ep, "guest-fsfreeze-status", None, QUICK).await;
                // Nobody holds it, because that would be holding the connection: whoever froze it is gone.
                if e.guest.frozen.load(Ordering::SeqCst) || status.as_ref().is_ok_and(|v| v == "frozen") {
                    e.guest.frozen.store(true, Ordering::SeqCst);
                    eprintln!("Machine {} was left with its file systems at rest; telling it to go on", vm.id);
                    thaw(&mut c, &ep, &e.guest.frozen).await;
                }
                let macs: Vec<_> = vm.settings.networks.iter().map(|c| vm.mac(c)).collect();
                match agent::describe(&mut c, &ep, &macs).await {
                    Ok(info) => { (seen.info, seen.at) = (info, Some(Instant::now())); "up" }
                    Err(_) => "quiet",
                }
            }
        };
        if e.runtime().is_some_and(|r| r.pid == rt.pid) {
            *e.guest.seen.lock().unwrap() = seen;
        }
    }

    pub async fn follow_guests(self: Arc<Self>) {
        let begun = Instant::now();
        let mut next: BTreeMap<u32, Instant> = BTreeMap::new();
        let looking: Arc<Mutex<HashSet<u32>>> = Default::default();
        loop {
            for e in self.entries() {
                let id = e.vm().id;
                let running = e.runtime().is_some_and(|r| r.status == "running");
                if !running || next.get(&id).is_some_and(|t| *t > Instant::now()) || !looking.lock().unwrap().insert(id) {
                    continue;
                }
                let soon = begun.elapsed() < Duration::from_secs(30) || e.guest.frozen.load(Ordering::SeqCst);
                next.insert(id, Instant::now() + if soon { SOON } else { EVERY });
                let (this, looking) = (self.clone(), looking.clone());
                tokio::spawn(async move {
                    this.look(&e).await;
                    looking.lock().unwrap().remove(&id);
                });
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }

    /// Before closing: a guest at rest goes on in a moment.
    pub(super) async fn release_guests(&self) {
        let limit = HOLD + QUICK * 4;
        let wait = self.entries().into_iter().map(|e| async move {
            // A question takes an instant; any other request can be left halfway.
            let limit = if e.guest.frozen.load(Ordering::SeqCst) { limit } else { Duration::from_secs(1) };
            if let Ok(mut c) = tokio::time::timeout(limit, e.guest.line.lock()).await {
                c.close();
            }
        });
        futures_util::future::join_all(wait).await;
    }

    /// What its agent answers, if there is one.
    pub(super) async fn ask_guest(&self, e: &Entry, what: &str, args: Option<Value>) -> Option<Value> {
        let (ep, mut c) = e.agent(&self.vm_dir(e.vm().id)).await.ok()?;
        c.call(&ep, what, args, QUICK).await.ok()
    }

    /// The same, with why it did not.
    pub(super) async fn tell_guest(&self, e: &Entry, what: &str, args: Value) -> std::result::Result<Value, String> {
        let (ep, mut c) = e.agent(&self.vm_dir(e.vm().id)).await?;
        c.call(&ep, what, Some(args), QUICK).await.map_err(|e| e.to_string())
    }

    // ---- Shutting down ----

    /// Asks the guest to shut down: through its agent, which works even if it ignores the power
    /// button, or else with the button. Whether the agent took care of it.
    pub(super) async fn ask_to_leave(&self, e: &Entry) -> Result<bool> {
        e.require_unheld()?;
        if let Ok((ep, mut c)) = e.agent(&self.vm_dir(e.vm().id)).await {
            // It could not write anything while leaving.
            if c.call(&ep, "guest-fsfreeze-status", None, QUICK).await.is_ok_and(|v| v == "frozen") {
                thaw(&mut c, &ep, &e.guest.frozen).await;
            }
            if c.send(&ep, "guest-shutdown", json!({ "mode": "powerdown" })).await.is_ok() {
                return Ok(true);
            }
        }
        e.qmp("system_powerdown", None).await?;
        Ok(false)
    }

    /// Asks the guest to shut down and waits for it. `false` if it is still there at the end.
    pub(super) async fn leave(&self, e: &Entry, pid: u32, limit: Duration) -> Result<bool> {
        let begun = Instant::now();
        let mut agreed = {
            let _op = e.op.lock().await;
            e.require_not_handed()?;
            if e.runtime().is_none_or(|r| r.pid != pid) {
                return Ok(true);
            }
            self.ask_to_leave(e).await?
        };
        let mut press = BUTTON;
        // Without holding `op`, so a forced stop is possible in the meantime.
        while e.runtime().is_some_and(|r| r.pid == pid) {
            // The host may be going away, with nobody left to notice that a process ended.
            if self.probe(pid).is_none() {
                self.clear_runtime(e, pid);
                break;
            }
            if begun.elapsed() >= limit {
                return Ok(false);
            }
            // Again and again: one that is still starting does not notice the first ones.
            if begun.elapsed() >= press {
                press += BUTTON;
                if agreed {
                    let _ = e.qmp("system_powerdown", None).await;
                } else {
                    agreed = self.ask_to_leave(e).await.unwrap_or(false);
                }
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        Ok(true)
    }

    /// Shuts the guest down and starts it again, so that it also gets whatever changed in its
    /// machine meanwhile.
    pub async fn reboot(self: &Arc<Self>, id: u32) -> Result<()> {
        self.reboot_within(id, Duration::from_secs(120)).await
    }

    pub(super) async fn reboot_within(self: &Arc<Self>, id: u32, limit: Duration) -> Result<()> {
        let e = self.entry(id)?;
        let pid = { let _op = self.turn_of(&e).await?; e.runtime() }.ok_or_else(|| Error::conflict("The machine is not running"))?.pid;
        e.guest.returning.store(true, Ordering::SeqCst);
        e.ha.expect(Some(ha::Off::Ended));
        let left = self.leave(&e, pid, limit).await;
        // Somebody started it, or switched it off for good, in the meantime.
        let ours = e.guest.returning.swap(false, Ordering::SeqCst);
        match left {
            // `oxhive-ha` starts it again.
            Ok(true) if e.ha.is_marked() => Ok(()),
            // Deleted while it shut down: its number may be of another one.
            Ok(true) if ours && self.is_current(&e) => self.power_on(id, false, Reader::Nobody).await,
            Ok(true) => Ok(()),
            Ok(false) => {
                e.ha.expect(None);
                // A reset does not give a copy its networks.
                let way = if e.cards_are_out() { "switch it off and start it" } else { "reset it" };
                Err(anyhow::anyhow!("The guest did not shut down within {} s, so it was not started again; you can {way}", limit.as_secs()).into())
            }
            Err(e) => Err(e),
        }
    }

    // ---- Small favours ----

    /// The clock of a guest stops with it. One that was already right is left alone, and one that is
    /// changed is read again.
    pub(super) async fn set_clock(&self, e: &Entry) -> std::result::Result<(), String> {
        let now = || std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        let (ep, mut c) = e.agent(&self.vm_dir(e.vm().id)).await?;
        for again in [true, true, false] {
            let there = c.call(&ep, "guest-get-time", None, QUICK).await.map_err(|e| e.to_string())?;
            if there.as_i64().is_some_and(|t| t.abs_diff(now().as_nanos() as i64) <= 1_000_000_000) {
                return Ok(());
            }
            if again {
                agent::set_time(&mut c, &ep, now).await.map_err(|e| e.to_string())?;
                // Where `date` does it, nobody says when it has finished.
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
        }
        Err("its guest agent says that it did, and it is still wrong".into())
    }

    /// It has just gone on after `seconds` without running. Whoever started it waits a moment for its
    /// clock. If it is not known to be right by then it is tried again, and the machine says so.
    pub(super) async fn follow_late_clock(self: &Arc<Self>, e: &Arc<Entry>, seconds: u64) {
        let Some(pid) = e.runtime().map(|r| r.pid) else { return };
        *e.guest.late.lock().unwrap() = Some(Late { pid, seconds, at: crate::tasks::now(), since: Instant::now(), right: false, agent: true });
        let begun = Instant::now();
        while begun.elapsed() < Duration::from_secs(8) {
            if self.try_clock(e, pid).await.is_ok() {
                return;
            }
            // It would have come with the memory.
            if matches!(e.agent_line(&self.vm_dir(e.vm().id)).await, Ok(Line::Closed | Line::Missing)) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        let (this, e) = (self.clone(), e.clone());
        tokio::spawn(async move {
            let mut tries = 0;
            while e.runtime().is_some_and(|r| r.pid == pid) {
                match this.try_clock(&e, pid).await {
                    Ok(()) => return,
                    Err(why) if tries == 5 => eprintln!("Warning: the clock of machine {} may be {seconds} s late, and it could not be put right: {why}", e.vm().id),
                    Err(_) => {}
                }
                tries += 1;
                tokio::time::sleep(if tries < 6 { SOON } else { Duration::from_secs(60) }).await;
            }
        });
    }

    async fn try_clock(&self, e: &Entry, pid: u32) -> std::result::Result<(), String> {
        let r = self.set_clock(e).await;
        let agent = r.is_ok() || e.guest_speaks(&self.vm_dir(e.vm().id)).await;
        if let Some(l) = e.guest.late.lock().unwrap().as_mut().filter(|l| l.pid == pid) {
            (l.right, l.agent) = (r.is_ok(), agent);
        }
        r
    }

    /// What there is to say about the clock of one that has just gone on.
    pub fn clock_said(&self, id: u32) -> Option<String> {
        let e = self.entry(id).ok()?;
        let pid = e.runtime()?.pid;
        let l = e.guest.late.lock().unwrap().clone().filter(|l| l.pid == pid && l.seconds > 1)?;
        Some(match l {
            Late { right: true, seconds, .. } => format!("Its clock lost {seconds} s, and it is right again"),
            Late { agent: true, seconds, .. } => format!("Its clock lost {seconds} s, and it is still being put right"),
            Late { seconds, .. } => format!("Its clock lost {seconds} s and no guest agent answers in it, so it stays late until its own system sets it"),
        })
    }

    /// The guest says which blocks it no longer uses, so that the disks here shrink. Of use after
    /// restoring or copying a machine, whose deleted files come along.
    pub async fn trim(&self, id: u32) -> Result<String> {
        let e = self.entry(id)?;
        let (ep, mut c) = {
            let _op = self.turn_of(&e).await?;
            // During a backup, everything released would have to be set aside first.
            e.require_idle()?;
            if e.runtime().is_none() {
                return Err(Error::conflict("The machine is not running"));
            }
            e.agent(&self.vm_dir(id)).await.map_err(|why| Error::conflict(format!("This needs the guest agent, and {why}")))?
        };
        let v = c.call(&ep, "guest-fstrim", Some(json!({})), TRIM).await.map_err(|e| Error::conflict(format!("Nothing was released: {e}")))?;
        let bytes: u64 = v["paths"].as_array().into_iter().flatten().filter_map(|p| p["trimmed"].as_u64()).fold(0, u64::saturating_add);
        Ok(format!("The guest released {} MiB", bytes >> 20))
    }
}

#[cfg(test)]
mod tests {
    use super::super::backup::tests::Lab;
    use super::*;
    use crate::agent::fake::{Agent, Mood};

    /// Machine 100 running, with a made-up agent in place of its guest.
    async fn with(mood: Mood) -> (Lab, Agent, Arc<Entry>) {
        let (lab, agent) = (Lab::new().await, Agent::new(mood).await);
        lab.0.start(100).await.unwrap();
        let e = lab.0.entry(100).unwrap();
        *e.guest.fake.lock().unwrap() = Some(Line::Open(agent.endpoint()));
        (lab, agent, e)
    }

    async fn until(what: &str, done: impl Fn() -> bool) {
        for _ in 0..600 {
            if done() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("it never happens: {what}");
    }

    /// Switches the machine off as soon as its agent is told, as a guest would.
    fn obey(agent: &Agent, e: &Arc<Entry>) -> tokio::task::JoinHandle<()> {
        let (state, e) = (agent.state.clone(), e.clone());
        tokio::spawn(async move {
            while !state.lock().unwrap().commands.iter().any(|c| c == "guest-shutdown") {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            let _ = e.qmp("quit", None).await;
        })
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_device_is_there_with_nobody_behind() {
        let lab = Lab::new().await;
        lab.0.start(100).await.unwrap();
        let e = lab.0.entry(100).unwrap();
        assert_eq!(e.agent_line(&lab.0.vm_dir(100)).await.unwrap(), Line::Closed);
        lab.0.look(&e).await;
        assert_eq!(e.guest_view().unwrap()["state"], "quiet");
        let said = lab.0.snapshot_create(100, "plain").await.unwrap().unwrap();
        assert!(said.starts_with("Consistent as after a power cut: there is no guest agent"), "{said}");
        assert!(lab.0.trim(100).await.unwrap_err().message.contains("guest agent"));
        // One started by an earlier version.
        *e.guest.fake.lock().unwrap() = Some(Line::Missing);
        lab.0.look(&e).await;
        assert_eq!(lab.0.view(100).unwrap().agent.unwrap()["state"], "missing");
        lab.0.stop(100).await.unwrap();
        assert!(lab.0.view(100).unwrap().agent.is_none());
        assert_eq!(lab.0.snapshot_create(100, "off").await.unwrap(), None);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn copies_are_taken_at_rest_and_the_guest_goes_on() {
        let (lab, agent, e) = with(Mood::Good).await;
        lab.0.look(&e).await;
        let v = e.guest_view().unwrap();
        assert_eq!((&v["state"], &v["os"], &v["addresses"][0]), (&json!("up"), &json!("Fake Linux1.0"), &json!({ "card": 0, "ip": "192.0.2.5" })));
        for _ in 0..2 {
            let said = lab.0.backup(100, false).await.unwrap().unwrap();
            assert!(said.contains("at rest"), "{said}");
            assert_eq!(lab.newest().await["at_rest"], true);
            assert!(!agent.frozen() && !e.guest.frozen.load(Ordering::SeqCst));
        }
        assert!(lab.0.snapshot_create(100, "x").await.unwrap().unwrap().contains("at rest"));
        assert!(!agent.frozen());
        // It fails with the guest already frozen: it goes on all the same.
        assert!(lab.0.snapshot_create(100, "x").await.is_err());
        for no_hwclock in [false, true] {
            {
                let mut s = agent.state.lock().unwrap();
                (s.time, s.no_hwclock) = (None, no_hwclock);
            }
            lab.0.command(100, "stop").await.unwrap();
            lab.0.command(100, "cont").await.unwrap();
            until("the clock", || agent.state.lock().unwrap().time.is_some_and(|t| t > 1_700_000_000_000_000_000)).await;
        }
        assert_eq!(lab.0.trim(100).await.unwrap(), "The guest released 3 MiB");

        // Whoever asked for it disappears.
        let frozen = e.freeze(&lab.0.vm_dir(100)).await.ok().unwrap();
        assert!(agent.frozen());
        drop(frozen);
        until("thaw", || !agent.frozen()).await;
        // Or takes too long.
        let begun = Instant::now();
        let frozen = Resting(e.freeze(&lab.0.vm_dir(100)).await);
        until("thaw", || !agent.frozen()).await;
        assert!((HOLD..HOLD + QUICK).contains(&begun.elapsed()));
        assert!(frozen.end().await.unwrap_err().contains("long enough"));
        lab.0.stop(100).await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_hostile_agent_does_not_hold_anything_up() {
        let (lab, agent, e) = with(Mood::Good).await;
        for (i, mood) in [Mood::Mute, Mood::Flood, Mood::Chatter, Mood::Stuck, Mood::Garbage, Mood::Rude].into_iter().enumerate() {
            agent.set(mood);
            let begun = Instant::now();
            let said = lab.0.snapshot_create(100, &format!("s{i}")).await.unwrap().unwrap();
            assert!(said.contains("as after a power cut"), "{mood:?}: {said}");
            lab.0.look(&e).await;
            assert_eq!(e.guest_view().unwrap()["state"], "quiet", "{mood:?}");
            assert!(begun.elapsed() < Duration::from_secs(40), "{mood:?}: {:?}", begun.elapsed());
            assert!(!agent.frozen());
        }
        lab.0.backup(100, false).await.unwrap();
        assert_eq!(lab.newest().await["at_rest"], false);
        // The power button is still there, and so is the plug.
        assert!(!lab.0.ask_to_leave(&e).await.unwrap());
        lab.0.stop(100).await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn one_left_frozen_is_told_until_it_goes_on() {
        let (lab, agent, e) = with(Mood::Clings).await;
        let said = lab.0.snapshot_create(100, "x").await.unwrap().unwrap();
        assert!(said.contains("long enough"), "{said}");
        assert!(agent.frozen() && e.guest.frozen.load(Ordering::SeqCst));
        let run = tokio::spawn(lab.0.clone().follow_guests());
        tokio::time::sleep(Duration::from_secs(1)).await;
        agent.set(Mood::Good);
        until("thaw", || !agent.frozen()).await;
        run.abort();

        // The server died with it frozen: the next one knows nothing about it.
        agent.state.lock().unwrap().frozen = true;
        lab.0.disconnect().await;
        let second = Lab::open(&lab.1);
        *second.entry(100).unwrap().guest.fake.lock().unwrap() = Some(Line::Open(agent.endpoint()));
        second.adopt().await;
        second.refresh(&second.entry(100).unwrap()).await;
        let run = tokio::spawn(second.clone().follow_guests());
        until("thaw", || !agent.frozen()).await;
        run.abort();
        second.disconnect().await;
        lab.0.stop(100).await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn shuts_down_and_restarts_through_the_agent() {
        let (lab, agent, e) = with(Mood::Good).await;
        let pid = e.runtime().unwrap().pid;
        // Left frozen, it could not write anything while leaving.
        agent.state.lock().unwrap().frozen = true;
        let guest = obey(&agent, &e);
        // One request is enough to change its size.
        let now = e.vm().settings;
        let larger = crate::model::Settings { cores: now.cores + 1, memory_mib: now.memory_mib + 64, ..now.clone() };
        lab.0.update(100, larger.clone(), true).await.unwrap();
        assert_eq!((e.vm().settings, e.vm().next), (now, Some(larger.clone())));
        lab.0.reboot(100).await.unwrap();
        guest.await.unwrap();
        assert!(!agent.frozen());
        assert_ne!(e.runtime().unwrap().pid, pid);
        assert_eq!((e.vm().settings, e.vm().next), (larger, None));

        agent.state.lock().unwrap().commands.clear();
        let guest = obey(&agent, &e);
        lab.0.shutdown(100).await.unwrap();
        guest.await.unwrap();
        assert!(e.runtime().is_none());

        // Switched off by hand while it restarts: it stays off.
        agent.state.lock().unwrap().commands.clear();
        lab.0.start(100).await.unwrap();
        let m = lab.0.clone();
        let task = tokio::spawn(async move { m.reboot(100).await });
        until("the request", || agent.saw("guest-shutdown")).await;
        lab.0.stop(100).await.unwrap();
        task.await.unwrap().unwrap();
        assert!(e.runtime().is_none());
        assert!(lab.0.reboot(100).await.is_err());
    }
}
