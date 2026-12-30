//! What is asked to the agent inside each guest, when there is one.
//!
//! Nothing here holds up anything else: without an answer in time, every caller goes on as if
//! there were no agent. The delicate part is a guest told to freeze its file systems: a task of
//! its own always tells it to go on, and a new server asks every guest whether one was left so.

use super::*;
use crate::agent::{self, Connection, Failure, Info, Line, Room};
use std::collections::HashSet;
use tokio::sync::{OwnedMutexGuard, oneshot};

/// A little less than the finest step of the history, which so always finds something new.
const EVERY: Duration = Duration::from_secs(9);
/// For a guest that may be frozen, and for the first moments of the server.
const SOON: Duration = Duration::from_secs(2);
const QUICK: Duration = Duration::from_secs(3);
/// How often its file systems are looked at: they do not fill in seconds, and each one is asked to its drive.
const ROOMS: Duration = Duration::from_secs(60);
/// The same, for one that did not answer that in time.
const ROOMS_LATER: Duration = Duration::from_secs(900);
/// How long a system may take to come to rest, and to go on.
#[derive(Clone, Copy)]
struct Patience {
    freeze: Duration,
    thaw: Duration,
    /// How often it is told to go on before leaving it for `look`.
    times: usize,
}
/// Freezing writes everything pending first, and whoever writes waits from the first file system on.
const PATIENCE: Patience = Patience { freeze: Duration::from_secs(10), thaw: QUICK, times: 3 };
/// Windows asks each of its programs to prepare, which go on meanwhile, and holds them for 10 seconds at most, whatever
/// happens to us. So if this server ends in the middle nobody is left waiting, and the next one tells it to go on. It took 20 to 44 seconds, and 15 to 23 to go on (docs/WINDOWS.md). Asked again it only has more to answer.
const WINDOWS: Patience = Patience { freeze: Duration::from_secs(150), thaw: Duration::from_secs(90), times: 1 };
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
    /// Who waits to pause it, switch it off or restart it: nobody makes them wait for it to come to rest.
    pub(super) hurried: AtomicUsize,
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
    /// Its file systems, and when they are looked at again.
    rooms: Option<Vec<Room>>,
    rooms_next: Option<Instant>,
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
    /// How long it took to be at rest.
    took: Duration,
}

impl Frozen {
    /// Whether it was at rest until now.
    async fn thaw(mut self) -> bool {
        self.done.take();
        (&mut self.result).await.unwrap_or(false)
    }
}

const NO_AGENT: &str = "there is no guest agent running in it";
const NO_LINE: &str = "it was started without a connection for the guest agent";
const HURRIED: &str = "somebody wanted to pause it, switch it off or restart it before it was at rest";

pub(super) struct Hurry<'a>(&'a Entry);

impl<'a> Hurry<'a> {
    pub(super) fn new(e: &'a Entry) -> Self {
        e.guest.hurried.fetch_add(1, Ordering::SeqCst);
        Self(e)
    }
}

impl Drop for Hurry<'_> {
    fn drop(&mut self) {
        self.0.guest.hurried.fetch_sub(1, Ordering::SeqCst);
    }
}

/// How the disks of a running machine were caught: how long it took to be at rest, or why it was not.
pub(super) type Rest = std::result::Result<Duration, String>;

/// For the log of tasks.
pub(super) fn describe_rest(r: &Rest) -> String {
    match r {
        Ok(took) => format!("Taken with the file systems of the guest at rest, after {:.1} s", took.as_secs_f64()),
        Err(why) => format!("Consistent as after a power cut: {why}"),
    }
}

/// Asks until it answers that it goes on. The count of file systems, or nothing if it was not frozen.
async fn thaw(c: &mut Connection, ep: &Endpoint, frozen: &AtomicBool, p: Patience) -> Option<u64> {
    for _ in 0..p.times {
        match c.insist(ep, "guest-fsfreeze-thaw", p.thaw).await {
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
    fn patience(&self) -> Patience {
        let said = |s: &Seen| s.info.os.as_deref().is_some_and(|o| o.contains("Windows"));
        if self.vm().settings.system == crate::model::System::Windows || said(&self.guest.seen.lock().unwrap()) { WINDOWS } else { PATIENCE }
    }

    /// Ends when somebody wants something of the machine that cannot wait.
    async fn hurry(&self) {
        while self.guest.hurried.load(Ordering::SeqCst) == 0 {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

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
            Ok(Line::Closed) => return Err(NO_AGENT.into()),
            Ok(Line::Missing) => return Err(NO_LINE.into()),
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
        v["file_systems"] = json!(s.rooms);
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

    /// How full its file systems are, if it says so now.
    pub(super) fn guest_rooms(&self) -> Option<Vec<Room>> {
        let pid = self.runtime()?.pid;
        let s = self.guest.seen.lock().unwrap();
        (s.pid == pid).then(|| s.rooms.clone())?
    }

    /// Puts the file systems of the guest at rest. Do as little as possible until `thaw`.
    async fn freeze(&self, dir: &Path) -> std::result::Result<Frozen, String> {
        let (ep, mut line) = self.agent(dir).await?;
        line.call(&ep, "guest-ping", None, QUICK).await.map_err(|e| e.to_string())?;
        let (frozen, p, begun) = (self.guest.frozen.clone(), self.patience(), Instant::now());
        let ((ready, is_ready), (done, is_done), (tell, result)) = (oneshot::channel(), oneshot::channel(), oneshot::channel());
        // From here on it does not matter what becomes of whoever asked for it.
        tokio::spawn(async move {
            frozen.store(true, Ordering::SeqCst);
            let r = match line.call(&ep, "guest-fsfreeze-freeze", None, p.freeze).await {
                Ok(n) if n.as_u64().is_some_and(|n| n > 0) => Ok(()),
                Ok(_) => Err("the guest agent found nothing to put at rest".to_string()),
                Err(Failure::Silent(_)) => Err(format!("its system did not come to rest in {} seconds", p.freeze.as_secs())),
                Err(e) => Err(e.to_string()),
            };
            let good = r.is_ok();
            let mut in_time = false;
            if ready.send(r).is_ok() && good {
                in_time = tokio::time::timeout(HOLD, is_done).await.is_ok();
            }
            let thawed = thaw(&mut line, &ep, &frozen, p).await.is_some();
            let _ = tell.send(in_time && thawed);
        });
        tokio::select! {
            r = is_ready => r.map_err(|_| "internal failure".to_string())??,
            _ = self.hurry() => return Err(HURRIED.into()),
        }
        Ok(Frozen { done: Some(done), result, took: begun.elapsed() })
    }
}

/// The guest while something is done to its disks, frozen if it could be.
pub(super) struct Resting(std::result::Result<Frozen, String>);

impl Resting {
    pub(super) async fn new(e: &Entry, dir: &Path) -> Self {
        Self(e.freeze(dir).await)
    }

    pub(super) fn unasked() -> Self {
        Self(Err("nobody asked it to be at rest".into()))
    }

    pub(super) async fn end(self, e: &Entry) -> Rest {
        let frozen = self.0?;
        let took = frozen.took;
        // What was done to its disks is done: it only has to say that it was at rest until now.
        tokio::select! {
            good = frozen.thaw() => if good { Ok(took) } else { Err("the guest did not stay at rest long enough".into()) },
            _ = e.hurry() => Err(HURRIED.into()),
        }
    }
}

/// How many backups in a row have to be as after a power cut for somebody to be told.
const OFTEN: usize = 3;

impl Manager {
    /// Machines whose backups are always as after a power cut, although they could be better: there is an agent in it,
    /// or there was one in time of another backup. From the list of backups, which goes from new to old.
    pub fn unrested(&self, items: &Value) -> Vec<Value> {
        let mut all: BTreeMap<u64, Vec<&Value>> = BTreeMap::new();
        // Those made with it off or suspended say nothing of its agent.
        for b in items.as_array().into_iter().flatten().filter(|b| b["of"] == "own" && (b["at_rest"] == true || b["not_at_rest"].is_string())) {
            if let Some(id) = b["vm"].as_u64() {
                all.entry(id).or_default().push(b);
            }
        }
        let tell = |(id, l): (u64, Vec<&Value>)| {
            let name = self.entry(id as u32).ok()?.vm().settings.name;
            let last = l.iter().take_while(|b| b["at_rest"] != true).count();
            let lacks = |b: &&Value| [NO_AGENT, NO_LINE].iter().any(|w| b["not_at_rest"] == **w);
            if last < OFTEN || (last == l.len() && l.iter().all(lacks)) {
                return None;
            }
            let why = l[0]["not_at_rest"].as_str().unwrap_or_default();
            Some(json!({
                "subject": format!("rest-{id}"), "title": format!("The backups of machine {name} are as after a power cut"),
                "detail": format!("Its system was not at rest in the last {last}. In the last one, {why}. They can be restored, but its databases may need to repair themselves. Look at its guest agent."),
            }))
        };
        all.into_iter().filter_map(tell).collect()
    }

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
                    thaw(&mut c, &ep, &e.guest.frozen, e.patience()).await;
                }
                let macs: Vec<_> = vm.settings.networks.iter().map(|c| vm.mac(c)).collect();
                match agent::describe(&mut c, &ep, &macs).await {
                    Ok(info) => {
                        (seen.info, seen.at) = (info, Some(Instant::now()));
                        if seen.rooms_next.is_none_or(|t| t <= Instant::now()) {
                            let said = c.call(&ep, "guest-get-fsinfo", None, QUICK).await;
                            // One of its drives may not answer, and then its agent does nothing else: it is left in peace for a while.
                            seen.rooms_next = Some(Instant::now() + if said.is_ok() { ROOMS } else { ROOMS_LATER });
                            seen.rooms = said.ok().as_ref().and_then(agent::rooms);
                        }
                        "up"
                    }
                    Err(_) => "quiet",
                }
            }
        };
        if seen.state != "up" {
            // What it said last is not how full they are now.
            (seen.rooms, seen.rooms_next) = (None, None);
        }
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
                    this.settle_light(&e).await;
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

    /// What its agent says of its file systems, or why it does not. Nothing if there is no agent.
    pub(super) async fn file_systems(&self, e: &Entry) -> Option<std::result::Result<Value, String>> {
        let (ep, mut c) = match e.agent(&self.vm_dir(e.vm().id)).await {
            Ok(line) => line,
            Err(why) if [NO_AGENT, NO_LINE].contains(&why.as_str()) => return None,
            Err(why) => return Some(Err(why)),
        };
        Some(c.call(&ep, "guest-get-fsinfo", None, QUICK).await.map_err(|f| f.to_string()))
    }

    // ---- Shutting down ----

    /// Asks the guest to shut down: through its agent, which works even if it ignores the power
    /// button, or else with the button. Whether the agent took care of it.
    pub(super) async fn ask_to_leave(&self, e: &Entry) -> Result<bool> {
        e.require_unheld()?;
        if let Ok((ep, mut c)) = e.agent(&self.vm_dir(e.vm().id)).await {
            // It could not write anything while leaving.
            if c.call(&ep, "guest-fsfreeze-status", None, QUICK).await.is_ok_and(|v| v == "frozen") {
                thaw(&mut c, &ep, &e.guest.frozen, e.patience()).await;
            }
            if c.send(&ep, "guest-shutdown", json!({ "mode": "powerdown" })).await.is_ok() {
                return Ok(true);
            }
        }
        // Its button only turns the screen off, so it is told through our tools as soon as they are there.
        if e.vm().settings.system == crate::model::System::Android {
            self.hold_tools(e).await;
            if e.port.tell(crate::screen::off()) {
                return Ok(false);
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
        assert_eq!(v["file_systems"], json!([{ "path": "/srv", "used": 3u64 << 30, "total": 4u64 << 30 }]));
        assert!(lab.0.prometheus(false, |_| true).contains("oxhive_vm_file_system_used_bytes{vm=\"100\",path=\"/srv\"} 3221225472"));
        // It is not asked each time.
        let asked = || agent.state.lock().unwrap().commands.iter().filter(|c| *c == "guest-get-fsinfo").count();
        lab.0.look(&e).await;
        assert_eq!(asked(), 1);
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
        assert!(frozen.end(&e).await.unwrap_err().contains("long enough"));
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
            let v = e.guest_view().unwrap();
            assert_eq!((&v["state"], &v["file_systems"]), (&json!("quiet"), &Value::Null), "{mood:?}");
            assert!(begun.elapsed() < Duration::from_secs(40), "{mood:?}: {:?}", begun.elapsed());
            assert!(!agent.frozen());
        }
        lab.0.backup(100, false).await.unwrap();
        let last = lab.newest().await;
        assert!(last["at_rest"] == false && last["not_at_rest"].as_str().unwrap().contains("agent"), "{last}");
        // The power button is still there, and so is the plug.
        assert!(!lab.0.ask_to_leave(&e).await.unwrap());
        lab.0.stop(100).await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_windows_is_given_the_time_that_it_needs() {
        let (lab, agent, e) = with(Mood::Slow).await;
        // Whoever writes in a Linux waits all that time.
        let said = lab.0.snapshot_create(100, "short").await.unwrap().unwrap();
        assert!(said.contains("did not come to rest in 10 seconds"), "{said}");
        until("thaw", || !agent.frozen()).await;
        until("its agent", || e.guest.line.clone().try_lock_owned().is_ok()).await;

        let mut vm = e.vm();
        vm.settings.system = crate::model::System::Windows;
        lab.0.save(&e, vm).unwrap();
        let said = lab.0.backup(100, false).await.unwrap().unwrap();
        assert!(said.contains("at rest") && !agent.frozen(), "{said}");
        let last = lab.newest().await;
        assert!(last["at_rest"] == true && last["not_at_rest"].is_null() && (12..16).contains(&last["rest_seconds"].as_u64().unwrap()), "{last}");

        // Nobody waits for it to be switched off.
        let m = lab.0.clone();
        let taken = tokio::spawn(async move { m.snapshot_create(100, "cut").await });
        until("freezing", || e.guest.frozen.load(Ordering::SeqCst)).await;
        let begun = Instant::now();
        lab.0.command(100, "stop").await.unwrap();
        assert!(begun.elapsed() < Duration::from_secs(5), "{:?}", begun.elapsed());
        assert!(taken.await.unwrap().unwrap().unwrap().contains("somebody wanted"));
        until("thaw", || !agent.frozen()).await;
        lab.0.stop(100).await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn it_is_told_when_backups_are_never_at_rest() {
        let (lab, _agent, _e) = with(Mood::Good).await;
        let told = |l: &[(&str, &str)]| {
            let l: Vec<_> = l.iter().map(|(of, why)| json!({ "vm": 100, "of": of, "at_rest": why.is_empty(), "not_at_rest": (!why.is_empty()).then_some(why) })).collect();
            lab.0.unrested(&json!(l))
        };
        let slow = ("own", "its system did not come to rest");
        assert!(told(&[slow, slow]).is_empty() && told(&[slow, slow, ("own", ""), slow]).is_empty() && told(&[slow, ("other", "x"), slow]).is_empty());
        let one = told(&[slow, slow, slow]);
        assert_eq!((one.len(), &one[0]["subject"]), (1, &json!("rest-100")));
        assert!(one[0]["detail"].as_str().unwrap().contains("last 3. In the last one, its system did not"), "{one:?}");
        // One that never had an agent is as its owner wants it; one that lost it is not.
        let none = ("own", NO_AGENT);
        assert!(told(&[none; 5]).is_empty());
        assert_eq!(told(&[none, none, none, ("own", "")]).len(), 1);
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
