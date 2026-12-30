//! Machines of this server that may be running in the other site instead.
//!
//! Both sites leave each other notes in the repository that they share (`oxhive_backup` seals
//! them, and `oxhive-far` lets nobody but its own server write the ones of that side). The other
//! site writes that it takes a machine before it starts it; here the machine loses its network, or
//! does not start, and only then is it confirmed. So by accident both are never on the network:
//! whoever wants to go on without that confirmation has to say that this server is off.
//!
//! A machine that can be taken does not start while the other site cannot be asked. It is worse
//! to have two than to wait for somebody who knows.

use super::backup::blocking;
use super::*;
use crate::tasks::now;
use futures_util::future::BoxFuture;
use std::collections::BTreeSet;

const FILE: &str = "away.json";
const EACH: Duration = Duration::from_secs(5);
/// For the guest to shut down when the other site asks for its machine.
const GUEST: Duration = Duration::from_secs(180);
const ASK: Duration = Duration::from_secs(20);
pub(super) const READY: &str = "ours-ready";
/// Between looks when no machine of here is copied there. The storage may charge for each one, so it is
/// seldom if there is no other site.
const QUIET: Duration = Duration::from_secs(30);
const ALONE: Duration = Duration::from_secs(600);
/// For another server that uses the same place to say that a machine that nobody knows here is its own.
const OTHERS: Duration = Duration::from_secs(if cfg!(test) { 5 } else { 30 });

/// What each note has. `run` is the attempt that it belongs to.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct Note {
    pub(super) run: String,
    #[serde(default)]
    pub(super) at: u64,
    /// Of the last point, with nothing after it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) origin: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) why: Option<String>,
}

impl Note {
    pub(super) fn of(run: &str) -> Self {
        Self { run: run.into(), at: now(), ..Default::default() }
    }
}

pub(super) fn wanted(identity: &str) -> String {
    format!("ours-wanted-{identity}")
}
pub(super) fn taken(identity: &str) -> String {
    format!("ours-taken-{identity}")
}
pub(super) fn returned(identity: &str) -> String {
    format!("ours-returned-{identity}")
}
/// Whoever has the machine and is going to answer.
fn heard(identity: &str) -> String {
    format!("from-heard-{identity}")
}
pub(super) fn handed(identity: &str) -> String {
    format!("from-handed-{identity}")
}
pub(super) fn yielded(identity: &str) -> String {
    format!("from-yielded-{identity}")
}
pub(super) fn refused(identity: &str) -> String {
    format!("from-refused-{identity}")
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum State {
    /// Shutting down for its last point. Nothing has been given yet.
    Leaving,
    /// Off, and the other site can start it.
    Handed,
    /// The other site took it without asking.
    Taken,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Away {
    state: State,
    run: String,
    since: u64,
    /// It was running when it was asked for.
    #[serde(default)]
    ran: bool,
    #[serde(default)]
    origin: Option<String>,
}

/// By the identity of each machine: a number may be of another tomorrow.
type All = BTreeMap<String, Away>;

/// What whoever follows the other site remembers between looks.
#[derive(Default)]
struct Follow {
    next: Option<Instant>,
    /// Machines that are asked for and are not copied from here: the attempt, since when it is seen,
    /// and whether it was answered.
    strange: BTreeMap<String, (String, Instant, bool)>,
}

impl Manager {
    /// Of the machines that are here, by their number.
    fn away(&self) -> anyhow::Result<BTreeMap<u32, Away>> {
        Ok(self.numbered(&self.all_away()?))
    }

    fn all_away(&self) -> anyhow::Result<All> {
        match std::fs::read(self.data.join(FILE)) {
            Ok(b) => serde_json::from_slice(&b).context("away.json is damaged, so it is not known which machines are in the other site"),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Default::default()),
            Err(e) => Err(e).context("cannot read away.json"),
        }
    }

    fn set_away(&self, id: u32, a: Option<Away>) -> anyhow::Result<()> {
        match a {
            Some(a) => self.change_away(self.uid_of(id)?, Some(a)),
            None => self.uid_of(id).map_or(Ok(()), |uid| self.change_away(uid, None)),
        }
    }

    fn change_away(&self, uid: String, a: Option<Away>) -> anyhow::Result<()> {
        let _one = self.rules_turn.lock().unwrap();
        let mut all = self.all_away()?;
        match a {
            Some(a) => _ = all.insert(uid, a),
            None if all.remove(&uid).is_none() => return Ok(()),
            None => {}
        }
        write_atomic(&self.data.join(FILE), &serde_json::to_vec_pretty(&all)?)
    }

    pub(super) fn is_away(&self, id: u32) -> bool {
        self.away().map_or(true, |a| a.contains_key(&id))
    }

    /// It goes on in the other site, so what is here is not copied nor gets late.
    pub(super) fn is_there(&self, id: u32) -> bool {
        self.away().is_ok_and(|a| a.get(&id).is_some_and(|a| a.state != State::Leaving))
    }

    pub(super) fn knows_away(&self, identity: &str) -> anyhow::Result<bool> {
        Ok(self.all_away()?.contains_key(identity))
    }

    pub(super) fn away_view(&self) -> Value {
        self.away().map_or_else(|e| json!({ "0": { "error": format!("{e:#}") } }), |a| json!(a))
    }

    pub(super) fn forget_away(&self, uid: &str) -> anyhow::Result<()> {
        self.change_away(uid.into(), None)
    }

    /// Before starting a machine that the other site could have.
    pub(super) async fn require_not_away(self: &Arc<Self>, e: &Entry) -> Result<()> {
        let vm = e.vm();
        match self.away()?.get(&vm.id).map(|a| a.state) {
            Some(State::Leaving) => return Err(Error::conflict("The machine is being handed over to the other site")),
            Some(State::Handed) => return Err(Error::conflict("The machine was handed over to the other site, and it may be running there. To have it here again, give it back from there")),
            Some(State::Taken) => return Err(Error::conflict("The other site took this machine over, and it may be running there. To have it here again, give it back from there")),
            None => {}
        }
        let Some(identity) = vm.identity.filter(|_| self.can_be_taken(vm.id)) else { return Ok(()) };
        let unknown = |why: String| Error::conflict(format!("This machine can also be started in the other site, which cannot be asked now ({why}). If you know that it is not running there, start it anyway"));
        let second = self.second_place().ok_or_else(|| unknown("there is no place for the second copy".into()))?;
        let (t, r) = (taken(&identity), returned(&identity));
        let ask = blocking(move || {
            let repo = second.get()?;
            Ok((repo.note::<Note>(&t)?, repo.note::<Note>(&r)?))
        });
        let (taken, returned) = match tokio::time::timeout(ASK, ask).await {
            Ok(Ok(n)) => n,
            Ok(Err(e)) => return Err(unknown(format!("{e:#}"))),
            Err(_) => return Err(unknown("it does not answer".into())),
        };
        match taken.filter(|t| returned.is_none_or(|r| r.run != t.run)) {
            None => Ok(()),
            Some(t) => {
                self.set_away(vm.id, Some(Away { state: State::Taken, run: t.run, since: now(), ran: false, origin: None }))?;
                Err(Error::conflict("The other site took this machine over, and it may be running there. To have it here again, give it back from there"))
            }
        }
    }

    /// Somebody who knows that it is not running in the other site.
    pub async fn start_anyway(self: &Arc<Self>, id: u32) -> Result<()> {
        let e = self.entry(id)?;
        self.cancel_autostart(id);
        e.guest.returning.store(false, Ordering::SeqCst);
        let _op = self.turn_of(&e).await?;
        if self.away()?.get(&id).is_some_and(|a| a.state == State::Leaving) {
            return Err(Error::conflict("The machine is being handed over to the other site: wait until that ends"));
        }
        self.set_away(id, None)?;
        if e.runtime().is_some() {
            return Err(Error::conflict("The machine is already running"));
        }
        e.require_ours()?;
        e.require_sole()?;
        self.require_time(&e.vm())?;
        let _begun = e.start.begin();
        self.bring_up(&e, None, Reader::Anybody).await
    }

    /// Its cards as if somebody had pulled the cables out. False if one could not be.
    async fn cables(&self, e: &Entry, up: bool) -> bool {
        let mut all = true;
        for slot in e.vm().settings.networks.iter().filter_map(|c| c.slot) {
            all &= e.qmp("set_link", Some(json!({ "name": format!("net{slot}"), "up": up }))).await.is_ok();
        }
        all
    }

    // ---- Following what the other site says ----

    pub async fn follow_site(self: Arc<Self>) {
        self.resume_leaving().await;
        // They end with whoever follows. The same machine is never twice in it.
        let (mut work, mut busy, mut follow) = (tokio::task::JoinSet::new(), BTreeMap::new(), Follow::default());
        loop {
            tokio::time::sleep(EACH).await;
            while work.try_join_next().is_some() {}
            busy.retain(|_, w: &mut tokio::task::AbortHandle| !w.is_finished());
            match self.noted_machines(&mut follow).await {
                // Each one by itself: a guest may take minutes to shut down, and the others do not wait.
                Ok(ids) => for id in ids {
                    let this = self.clone();
                    busy.entry(id).or_insert_with(|| work.spawn(async move {
                        if let Err(e) = this.look_at_machine(id).await {
                            eprintln!("The notes of the other site for machine {id} could not be followed: {e:#}");
                        }
                    }));
                },
                Err(e) => eprintln!("The notes of the other site could not be followed: {e:#}"),
            }
        }
    }

    /// The machines that the other site says something of, or that may be there.
    async fn noted_machines(self: &Arc<Self>, follow: &mut Follow) -> anyhow::Result<Vec<u32>> {
        let away = self.away()?;
        let ids: BTreeSet<u32> = self.replicated().into_iter().chain(away.keys().copied()).collect();
        if ids.is_empty() && follow.next.is_some_and(|t| Instant::now() < t) {
            return Ok(vec![]);
        }
        let Some(second) = self.second_place().filter(|s| !ids.is_empty() || s.is_far()) else { return Ok(vec![]) };
        // A place that is not there is said elsewhere.
        let Ok(names) = blocking(move || second.get()?.notes()).await else { return Ok(vec![]) };
        follow.next = Some(Instant::now() + if names.contains(READY) { QUIET } else { ALONE });
        self.note_takeable(names.contains(READY))?;
        if let Err(e) = self.answer_for_the_rest(&ids, &names, follow).await {
            eprintln!("The other site asks for a machine that is not copied from here, and it could not be answered: {e:#}");
        }
        let noted = |id: u32| self.entry(id).ok().and_then(|e| e.vm().identity).is_some_and(|i| names.iter().any(|n| n.starts_with("ours-") && n.ends_with(&i)));
        Ok(ids.into_iter().filter(|id| away.contains_key(id) || noted(*id)).collect())
    }

    /// The other site asks for what it had once, and what it had may not be here any more. Without an
    /// answer it would wait for all that a guest may take to shut down.
    async fn answer_for_the_rest(self: &Arc<Self>, copied: &BTreeSet<u32>, names: &BTreeSet<String>, follow: &mut Follow) -> anyhow::Result<()> {
        let here: BTreeMap<String, u32> = self.entries().iter().map(|e| e.vm()).filter_map(|v| Some((v.identity?, v.id))).collect();
        let prefix = wanted("");
        let asked: BTreeSet<&str> = names.iter().filter_map(|n| n.strip_prefix(&prefix)).filter(|i| here.get(*i).is_none_or(|id| !copied.contains(id))).collect();
        follow.strange.retain(|i, _| asked.contains(i.as_str()));
        for i in asked {
            let (second, id) = (self.second_place().context("there is no second copy")?, i.to_owned());
            let (w, r, h) = blocking(move || {
                let repo = second.get()?;
                let one = |n: String| repo.note::<Note>(&n);
                Ok((one(wanted(&id))?, one(returned(&id))?, one(heard(&id))?))
            })
            .await?;
            let Some(w) = w.filter(|w| r.is_none_or(|r| r.run != w.run)) else { continue };
            let seen = follow.strange.entry(i.to_owned()).or_insert_with(|| (w.run.clone(), Instant::now(), false));
            if seen.0 != w.run {
                *seen = (w.run.clone(), Instant::now(), false);
            }
            let why = if here.contains_key(i) {
                "It is not copied from there any more, so its last changes could not arrive. Copy it again there first"
            } else if self.was_deleted(i)? {
                "It was deleted there. From its last copy it can still be taken over"
            } else if seen.1.elapsed() >= OTHERS && h.is_none_or(|h| h.run != w.run) {
                "Its server does not have it. From its last copy it can still be taken over"
            } else {
                continue;
            };
            if !seen.2 {
                self.leave_note(refused(i), Note { why: Some(why.into()), ..Note::of(&w.run) }).await?;
                seen.2 = true;
            }
        }
        Ok(())
    }

    async fn look_at_machine(self: &Arc<Self>, id: u32) -> anyhow::Result<()> {
        let Ok(e) = self.entry(id) else { return Ok(()) };
        let Some(identity) = e.vm().identity else { return Ok(()) };
        let second = self.second_place().context("there is no second copy")?;
        let i = identity.clone();
        let (w, t, r, h, x, y) = blocking(move || {
            let repo = second.get()?;
            let one = |n: String| repo.note::<Note>(&n);
            Ok((one(wanted(&i))?, one(taken(&i))?, one(returned(&i))?, one(handed(&i))?, one(refused(&i))?, one(yielded(&i))?))
        })
        .await?;
        let away = self.away()?.remove(&id);
        let over = |n: &Note| r.as_ref().is_some_and(|r| r.run == n.run);
        let (w, t) = (w.filter(|n| !over(n)), t.filter(|n| !over(n)));
        // The attempt that is returned may be one that this server never saw. While it is asked
        // for, one that was handed over stays off.
        let back = |a: &Away| a.state != State::Leaving && r.as_ref().is_some_and(|r| r.run == a.run || a.state == State::Taken || w.is_none());
        match (&away, &t, &w) {
            (Some(a), None, _) if back(a) => self.come_back(&e, a).await?,
            (Some(a), None, w) if a.state == State::Handed => {
                // The other site was cut and asks again: nothing has changed here since.
                let run = w.as_ref().map_or(&a.run, |w| &w.run);
                self.switch_off(&e).await?;
                if *run != a.run {
                    self.set_away(id, Some(Away { run: run.clone(), ..a.clone() }))?;
                }
                if h.is_none_or(|h| h.run != *run) {
                    self.leave_note(handed(&identity), Note { origin: a.origin.clone(), ..Note::of(run) }).await?;
                }
            }
            (Some(a), Some(t), _) if a.state == State::Handed && a.run == t.run => self.switch_off(&e).await?,
            (a, Some(t), _) if a.as_ref().is_none_or(|a| a.state != State::Leaving) => self.let_it_go(&e, a.as_ref(), &identity, &t.run, y.is_none_or(|y| y.run != t.run)).await?,
            (None, None, Some(w)) if x.as_ref().is_none_or(|x| x.run != w.run) => {
                self.leave_note(heard(&identity), Note::of(&w.run)).await?;
                if let Err(err) = self.hand_over(&e, &identity, &w.run).await {
                    eprintln!("Machine {id} was not handed over to the other site: {}", err.message);
                    self.leave_note(refused(&identity), Note { why: Some(err.message), ..Note::of(&w.run) }).await?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    async fn leave_note(self: &Arc<Self>, name: String, n: Note) -> anyhow::Result<()> {
        let second = self.second_place().context("there is no second copy")?;
        blocking(move || second.get()?.put_note(&name, &n)).await
    }

    /// The other site took it: here it goes off the network, and only then is that confirmed.
    async fn let_it_go(self: &Arc<Self>, e: &Arc<Entry>, before: Option<&Away>, identity: &str, run: &str, tell: bool) -> anyhow::Result<()> {
        let id = e.vm().id;
        if before.is_none_or(|a| a.run != run || a.state != State::Taken) {
            // Written first: if this ends here, it does not start again.
            let ran = e.runtime().is_some() || before.is_some_and(|a| a.ran);
            self.set_away(id, Some(Away { state: State::Taken, run: run.into(), since: now(), ran, origin: None }))?;
            self.cancel_autostart(id);
            eprintln!("Machine {id} was taken over by the other site: here it is off the network and does not start");
        }
        let _op = e.op.lock().await;
        // Going to another node, which would not know: that it is off the network is not said.
        if let Err(e) = e.require_here() {
            anyhow::bail!(e.message);
        }
        // Each time, in case somebody gave it another card.
        if e.runtime().is_some() && !self.cables(e, false).await {
            anyhow::bail!("machine {id} runs in the other site too, and its network here could not be cut");
        }
        if tell { self.leave_note(yielded(identity), Note::of(run)).await } else { Ok(()) }
    }

    /// One that was handed over. This server may have ended before it did this.
    async fn switch_off(&self, e: &Entry) -> anyhow::Result<()> {
        if e.runtime().is_some() {
            self.stop(e.vm().id).await.map_err(|e| anyhow::anyhow!(e.message))?;
        }
        Ok(())
    }

    /// The other site does not have it, nor will it.
    async fn come_back(self: &Arc<Self>, e: &Arc<Entry>, a: &Away) -> anyhow::Result<()> {
        let id = e.vm().id;
        // Its network first: once it is not noted, nobody would give it back.
        let runs = e.runtime().is_some();
        if runs && !self.cables(e, true).await {
            anyhow::bail!("machine {id} is of this site again, but its network could not be connected");
        }
        self.set_away(id, None)?;
        if !runs && a.ran {
            self.start_unseen(id).await.map_err(|e| anyhow::anyhow!("machine {id} is of this site again, but it did not start: {}", e.message))?;
        }
        Ok(())
    }

    // ---- Handing it over without losing anything ----

    async fn hand_over(self: &Arc<Self>, e: &Arc<Entry>, identity: &str, run: &str) -> Result<()> {
        let id = e.vm().id;
        if !self.may_hand_over(id) {
            return Err(Error::conflict("On its server nobody allowed the other site to ask for this machine"));
        }
        let ran = e.runtime().is_some();
        if ran {
            // While it goes on running, so that little is left for when it does not.
            self.replicate(id).await?;
        }
        {
            // Not while it goes to another node of here, or somebody does something with its disks.
            let _op = self.turn_of(e).await?;
            e.require_here()?;
            e.require_idle()?;
            self.set_away(id, Some(Away { state: State::Leaving, run: run.into(), since: now(), ran, origin: None }))?;
        }
        self.cancel_autostart(id);
        self.hand_it(e, identity, run, ran).await
    }

    /// From the mark that it is leaving. Also for a server that found that mark when it began.
    async fn hand_it(self: &Arc<Self>, e: &Arc<Entry>, identity: &str, run: &str, ran: bool) -> Result<()> {
        let id = e.vm().id;
        match self.last_point(e, identity, ran).await {
            Ok(origin) => {
                self.set_away(id, Some(Away { state: State::Handed, run: run.into(), since: now(), ran, origin: Some(origin.clone()) }))?;
                // From here on it does not start here, whatever happens. What fails now is tried
                // again by whoever looks at the other site.
                let told = async {
                    self.switch_off(e).await?;
                    self.leave_note(handed(identity), Note { origin: Some(origin), ..Note::of(run) }).await
                };
                if let Err(err) = told.await {
                    eprintln!("Machine {id} is handed over, but the other site does not know it yet: {err:#}");
                }
                Ok(())
            }
            Err(err) => {
                // Whoever asked need not wait until it is as it was.
                let (this, e, run) = (self.clone(), e.clone(), run.to_owned());
                tokio::spawn(async move { this.stay(&e, &run, ran).await });
                Err(err)
            }
        }
    }

    /// The guest shuts down but QEMU stays, so that it still knows what changed.
    async fn last_point(self: &Arc<Self>, e: &Arc<Entry>, identity: &str, ran: bool) -> Result<String> {
        let id = e.vm().id;
        if ran {
            e.qmp("set-action", Some(json!({ "shutdown": "pause" }))).await?;
            let begun = Instant::now();
            let (mut press, mut ask) = (Duration::ZERO, EACH);
            loop {
                if e.runtime().is_none() {
                    break;
                }
                if e.qmp("query-status", None).await?["status"] == "shutdown" {
                    break;
                }
                if begun.elapsed() >= GUEST {
                    return Err(Error::conflict(format!("Its guest did not shut down in {} minutes", GUEST.as_secs() / 60)));
                }
                // If the other site asks again after a cut, it is of another attempt, and that one gets it.
                if begun.elapsed() >= ask {
                    ask = begun.elapsed() + EACH;
                    if self.asked_by(identity).await.is_ok_and(|n| n.is_none()) {
                        return Err(Error::conflict("The other site does not ask for it any more"));
                    }
                }
                if begun.elapsed() >= press {
                    press += Duration::from_secs(20);
                    let _ = self.ask_to_leave(e).await;
                }
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
        }
        self.replicate(id).await?;
        let backup = self.last_replica(id).context("the last point is not known")?;
        Ok(self.repo(move |r| Ok(r.record(&backup)?.1)).await?)
    }

    /// It was not handed over: as it was.
    async fn stay(self: &Arc<Self>, e: &Arc<Entry>, run: &str, ran: bool) {
        let id = e.vm().id;
        let begun = Instant::now();
        let mut ask = EACH;
        // Nobody can take back the press of a button: a guest that heard it may still shut down, and
        // then it has to start again. Until that is known it is noted as leaving.
        let off = loop {
            let off = e.runtime().is_some() && e.qmp("query-status", None).await.is_ok_and(|s| s["status"] == "shutdown");
            if off || !ran || e.runtime().is_none() || begun.elapsed() >= GUEST {
                break off;
            }
            // Asked for again meanwhile: whoever does it need not wait until this one is over.
            if begun.elapsed() >= ask && let Some(identity) = e.vm().identity {
                ask = begun.elapsed() + EACH;
                if let Ok(Some(n)) = self.asked_by(&identity).await && n.run != run && self.may_hand_over(id) {
                    match self.set_away(id, Some(Away { state: State::Leaving, run: n.run.clone(), since: now(), ran, origin: None })) {
                        Ok(()) => return self.clone().hand_again(e.clone(), identity, n.run, ran).await,
                        Err(err) => eprintln!("Machine {id} could not be noted as leaving: {err:#}"),
                    }
                }
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        };
        if off {
            let _ = self.stop(id).await;
        } else if e.runtime().is_some() {
            let _ = e.qmp("set-action", Some(json!({ "shutdown": "poweroff" }))).await;
        }
        if let Err(err) = self.set_away(id, None) {
            eprintln!("Machine {id} does not start until this is solved: {err:#}");
            return;
        }
        if ran && e.runtime().is_none()
            && let Err(err) = self.start_unseen(id).await
        {
            eprintln!("Machine {id} was not handed over, and it did not start again: {}", err.message);
        }
    }

    /// One that is already noted as leaving. Its type is written because `stay` is part of it.
    fn hand_again(self: Arc<Self>, e: Arc<Entry>, identity: String, run: String, ran: bool) -> BoxFuture<'static, ()> {
        Box::pin(async move {
            if let Err(err) = self.hand_it(&e, &identity, &run, ran).await {
                eprintln!("Machine {} was not handed over to the other site: {}", e.vm().id, err.message);
                let _ = self.leave_note(refused(&identity), Note { why: Some(err.message), ..Note::of(&run) }).await;
            }
        })
    }

    /// This server ended in the middle of handing one over: nothing had been given yet. If the other
    /// site still waits for it, it goes on. If not, or if it cannot be asked, it stays here.
    async fn resume_leaving(self: &Arc<Self>) {
        for (id, a) in self.away().unwrap_or_default().into_iter().filter(|(_, a)| a.state == State::Leaving) {
            let Ok(e) = self.entry(id) else { continue };
            let this = self.clone();
            // Each one by itself: a guest may take minutes.
            tokio::spawn(async move {
                let Some(identity) = e.vm().identity else { return };
                if !this.still_asked_for(&identity, &a.run).await {
                    return this.stay(&e, &a.run, a.ran).await;
                }
                this.hand_again(e, identity, a.run, a.ran).await
            });
        }
    }

    async fn still_asked_for(self: &Arc<Self>, identity: &str, run: &str) -> bool {
        self.asked_by(identity).await.is_ok_and(|n| n.is_some_and(|n| n.run == run))
    }

    /// An error if it is not known.
    async fn asked_by(self: &Arc<Self>, identity: &str) -> anyhow::Result<Option<Note>> {
        let second = self.second_place().context("there is no second copy")?;
        let name = wanted(identity);
        tokio::time::timeout(ASK, blocking(move || second.get()?.note::<Note>(&name))).await?
    }
}

#[cfg(test)]
mod tests {
    use super::super::backup::tests::Lab;
    use super::*;
    use futures_util::FutureExt;

    /// Somebody insists on starting it, and while they wait it begins to be handed over.
    #[tokio::test(flavor = "multi_thread")]
    async fn nobody_starts_one_that_began_to_leave_while_they_waited() {
        let lab = Lab::new().await;
        let (m, e) = (&lab.0, lab.0.entry(100).unwrap());
        let turn = e.op.lock().await;
        m.give_identity(&e).unwrap();
        let mut start = Box::pin(m.start_anyway(100));
        assert!((&mut start).now_or_never().is_none());
        m.set_away(100, Some(Away { state: State::Leaving, run: "one".into(), since: 1, ran: false, origin: None })).unwrap();
        drop(turn);
        assert!(start.await.unwrap_err().message.contains("being handed over"));
        assert!(m.is_away(100) && e.runtime().is_none());
    }
}
