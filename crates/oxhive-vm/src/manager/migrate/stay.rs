//! A move between two nodes that see the same storage location: the disks stay where they are.
//!
//! The mark of a location says which one it is, but a copy of the folder has it too. So the source makes
//! a file there, and the target has to find it.
//!
//! If the machine is off, only its configuration moves. If it runs, both QEMU have the same files open, and only one of them uses them. The one that waits does not
//! touch them until `cont` (`late-block-activate`), and that is said only after the source has given
//! the machine up for good. The source lets go of them, with everything written, before it sends the
//! end of the memory: a target that has all of the memory knows that the disks are complete too.
//! If something of this failed, the locks of QEMU would still refuse the second one, unless both
//! nodes are the same one for an NFS server: see `apart_on_nfs`.
//!
//! There is a single copy of the disks, so whoever ends without the machine forgets them and
//! never deletes them: that is what `Record::stays` is for.

use super::*;
use crate::nfs::{self, Identity};

/// What QEMU asks a drive of the network for each disk when it is told to go on: 5 locks, 5 looks at who has them,
/// 5 reads and its size. Counted with QEMU 8.2 and 11.1.
const REQUESTS: f64 = 16.0;

/// Ms that a drive takes to have something for good.
fn time_to_settle(file: &Path) -> std::io::Result<f64> {
    use std::io::Write;
    let mut f = std::fs::File::options().write(true).create_new(true).open(file)?;
    let _gone = Proof(vec![file.into()]);
    let t = Instant::now();
    f.write_all(&[b'x'; 4096])?;
    f.sync_all()?;
    Ok(t.elapsed().as_secs_f64() * 1e3)
}

/// Ms that a drive takes to answer, with a new file of ours: nobody else has it open.
fn time_a_request(file: &Path) -> std::io::Result<f64> {
    const TIMES: u32 = 5;
    let f = std::fs::File::options().read(true).write(true).create_new(true).open(file)?;
    let _gone = Proof(vec![file.into()]);
    let mut all = vec![];
    for i in 0..TIMES {
        // A server that lends the file to this node leaves the locks to it, but it has to be asked for a name.
        let t = Instant::now();
        let _ = std::fs::symlink_metadata(file.with_extension(i.to_string()));
        let name = t.elapsed();
        #[cfg(unix)]
        let lock = {
            use rustix::fs::{FlockOperation::{NonBlockingLockExclusive, NonBlockingUnlock}, fcntl_lock};
            let t = Instant::now();
            fcntl_lock(&f, NonBlockingLockExclusive)?;
            fcntl_lock(&f, NonBlockingUnlock)?;
            t.elapsed() / 2
        };
        #[cfg(not(unix))]
        let lock = Duration::ZERO;
        all.push(name.max(lock));
    }
    drop(f);
    all.sort();
    Ok(all[all.len() / 2].as_secs_f64() * 1e3)
}

/// How long the target would take to have its replicated disks, with the machine stopped.
pub(super) struct Handing {
    /// What it took the last times, in ms: a drive that is busy now and then does not fit either.
    last: [f64; 5],
    /// Since when it has been too much.
    since: Option<Instant>,
}

impl Handing {
    fn new() -> Self {
        Self { last: [f64::MAX; 5], since: None }
    }

    pub(super) fn saw(&mut self, ms: f64) {
        self.last.rotate_left(1);
        self.last[4] = ms;
    }

    /// What to expect from the next one.
    pub(super) fn takes(&self) -> f64 {
        self.last.into_iter().fold(0.0, f64::max)
    }

    /// The same, if it was measured already.
    pub(super) fn known(&self) -> Option<f64> {
        Some(self.takes()).filter(|ms| *ms < f64::MAX)
    }

    /// It begins to wait again.
    pub(super) fn again(&mut self) {
        self.since = None;
    }

    /// The longest pause if nobody chose it: what it takes, without going over `most`.
    pub(super) fn fair(&self, reopen: f64, most: f64) -> f64 {
        let usual = SHORT as f64 + reopen;
        (usual + self.takes()).min(most.max(usual))
    }

    fn words(&self) -> String {
        format!("the nodes that keep its disks take {} to agree on who has them", time(self.takes()))
    }

    /// Why it has to wait, if with the `rest` of the pause it does not fit. If that lasts too long, the move ends there.
    pub(super) fn wait(&mut self, pause: f64, rest: f64, patience: Duration) -> anyhow::Result<Option<String>> {
        let all = rest + self.takes();
        if all <= pause {
            self.since = None;
            return Ok(None);
        }
        if self.takes() == f64::MAX {
            return Ok(Some("Seeing how long the nodes that keep its disks take".into()));
        }
        let since = *self.since.get_or_insert_with(Instant::now);
        let longer = if all.ceil() <= *SENSIBLE.end() as f64 { format!(", or with a longest pause of {:.0} ms or more", all.ceil()) } else { ": no pause that can be chosen is that long".into() };
        ensure!(since.elapsed() < patience, "The machine was not stopped, because it would be for {}, and {} are allowed: {}. Try again when their drives are less busy{longer}", time(all), time(pause), self.words());
        Ok(Some(format!("Waiting for a better moment, with the machine running: {}, and it would be stopped for {}", self.words(), time(all))))
    }
}

pub(super) fn time(ms: f64) -> String {
    if ms < 1000.0 { format!("{ms:.0} ms") } else { format!("{:.1} s", ms / 1e3) }
}

/// For longer than this, in ms, no machine is stopped because of its replicated disks without somebody having chosen it,
/// or having read it in the plan to empty the node.
const UNTOLD: f64 = 1000.0;
/// How a node ends its no when it has the location, and what fails is having the disks from it. The node that asks reads it.
pub(in crate::manager) const NOT_NOW: &str = "(its disks cannot be had there now)";
/// Between one rehearsal and the next, not to be what keeps the drives busy.
pub(super) const APART: Duration = Duration::from_millis(400);
/// For how long what a plan said counts: later on, nobody has read it.
const TOLD: Duration = Duration::from_secs(3600);

/// The files that show the target that it sees the same. They go when the move has begun, or if it does not.
pub(super) struct Proof(Vec<PathBuf>);

impl Drop for Proof {
    fn drop(&mut self) {
        let files = std::mem::take(&mut self.0);
        // The drive may not answer.
        std::thread::spawn(move || files.iter().for_each(|f| drop(std::fs::remove_file(f))));
    }
}

const REOPENED: &str = "reopened.json";

/// For each way, when the last moves were and the ms that each disk took to open. In seconds since 1970.
#[derive(Default, Serialize, Deserialize)]
pub(super) struct Reopened(BTreeMap<String, Vec<(u64, f64)>>);

impl Reopened {
    const MOVES: usize = 10;
    const DAYS: u64 = 30;

    fn read(file: &Path) -> Self {
        std::fs::read(file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub(super) fn add(&mut self, way: String, now: u64, ms: f64) {
        self.0.retain(|_, l| l.last().is_some_and(|(t, _)| Self::counts(*t, now)));
        let list = self.0.entry(way).or_default();
        list.push((now, ms));
        list.drain(..list.len().saturating_sub(Self::MOVES));
    }

    fn counts(at: u64, now: u64) -> bool {
        now.saturating_sub(at) < Self::DAYS * 86_400
    }

    pub(super) fn worst(&self, way: &str, now: u64) -> f64 {
        self.0.get(way).into_iter().flatten().filter(|(t, _)| Self::counts(*t, now)).map(|(_, ms)| *ms).fold(0.0, f64::max)
    }
}

impl Manager {
    /// With replicated disks, waits until the target can take them in what the pause may last, as `pause` says of what they take.
    /// Before the memory is copied: a machine that does nothing may stop as soon as it has been.
    pub(super) async fn can_hand(&self, m: &Move, link: &mut Link, pause: impl Fn(&Handing) -> f64, rest: f64, patience: Duration) -> anyhow::Result<Option<Handing>> {
        let r = m.record();
        if !r.stays || !r.resume || !self.has_replicated(&r.vm) {
            return Ok(None);
        }
        let mut h = Handing::new();
        let mut accepted = *m.accepted.lock().unwrap();
        loop {
            m.go_on()?;
            self.rehearse(&mut h, m, link).await?;
            let last = *m.accepted.lock().unwrap();
            if last != accepted {
                accepted = last;
                h.again();
            }
            let Some(why) = h.wait(pause(&h), rest, patience)? else { return Ok(Some(h)) };
            m.note(why);
            if let Some(takes) = h.known() {
                m.needs(rest + takes);
            }
            // Not to be what keeps the drives busy.
            tokio::time::sleep(Duration::from_millis(if h.takes() == f64::MAX { 0 } else { 1000 })).await;
        }
    }

    fn has_replicated(&self, vm: &Vm) -> bool {
        self.disk_files(vm).is_ok_and(|l| l.iter().any(|f| storage::is_replicated(f)))
    }

    /// The longest of a few rehearsals here, in ms, for a machine that has not come yet.
    pub(super) async fn handing_ms(&self, offer: &Offer) -> Option<f64> {
        let mut vm = offer.vm.clone();
        vm.disks = self.places_here(offer).await.ok()?;
        let mut worst = 0.0f64;
        for _ in 0..if self.has_replicated(&vm) { 3 } else { 0 } {
            let t = Instant::now();
            self.rehearse_replicated(&vm).await.ok()?;
            worst = worst.max(t.elapsed().as_secs_f64() * 1e3);
        }
        Some(worst)
    }

    /// What the other node says, or nothing if it cannot: it is measured again when it moves.
    pub(super) async fn handing_at(&self, peer: &Peer, offer: &Offer) -> f64 {
        if !self.has_replicated(&offer.vm) {
            return 0.0;
        }
        let ask = async {
            let mut link = self.nodes.connect(peer).await.ok()?;
            if !link.knows(HAND).await {
                return None;
            }
            serde_json::from_value::<Option<f64>>(link.try_ask(&Ask::Hand { offer: offer.clone() }, Duration::from_secs(40)).await.ok()?.ok()?).ok()?
        };
        let ms = ask.await.filter(|ms| ms.is_finite() && *ms >= 0.0).unwrap_or_default();
        #[cfg(test)]
        let ms = ms + super::tests::hand_lag(&self.data);
        ms
    }

    /// For the plan to empty this node: that a machine would be stopped for longer than `UNTOLD`, and for how long. That
    /// is then what it may be.
    pub(super) async fn long_stop(&self, id: u32, to: &str) -> Option<String> {
        let (vm, peer) = (self.entry(id).ok()?.vm(), self.paired(to).ok()?);
        if !self.has_replicated(&vm) {
            return None;
        }
        let v = crate::tasks::apart(|| self.check_trip(id, &peer.fingerprint, None, Some(Disks::Stay), true)).await.ok()?;
        // Another one is looking: what was told is still good.
        if v["busy"] == true {
            return None;
        }
        let ms = |k: &str| v[k].as_f64().unwrap_or(0.0);
        let way = (id, peer.fingerprint.clone());
        let all = SHORT as f64 + ms("reopen_ms") + ms("hand_ms");
        if all <= UNTOLD {
            self.pauses_told.lock().unwrap().remove(&way);
            return None;
        }
        // In tenths, as it is told, and with room for what changes until then.
        let most = ((all * 1.25 / 100.0).ceil() * 100.0).min(*SENSIBLE.end() as f64);
        self.pauses_told.lock().unwrap().insert(way, (most, Instant::now()));
        Some(format!("{} ({id}) may be stopped for up to {} when it moves: the nodes that keep its disks take {} to agree on who has them", vm.settings.name, time(most), time(ms("hand_ms"))))
    }

    /// The longest pause, in ms, for a move in which nobody chose it. What a plan said is for one move, however it ends.
    pub(super) fn take_told_pause(&self, id: u32, node: &str) -> f64 {
        let told = self.pauses_told.lock().unwrap().remove(&(id, node.to_string()));
        told.filter(|(_, at)| at.elapsed() < TOLD).map_or(UNTOLD, |(ms, _)| ms)
    }

    pub(super) async fn rehearse(&self, h: &mut Handing, m: &Move, link: &mut Link) -> anyhow::Result<()> {
        let t = Instant::now();
        m.ask(link, Ask::Rehearse, SWITCH).await?;
        #[cfg(test)]
        tokio::time::sleep(Duration::from_secs_f64(super::tests::hand_lag(&self.data) / 1e3)).await;
        h.saw(t.elapsed().as_secs_f64() * 1e3);
        Ok(())
    }

    /// The same on a connection of its own, while something else goes on. It is one for each time: they go when it ends.
    pub(super) fn rehearse_apart(self: &Arc<Self>, m: &Move) -> tokio::task::JoinHandle<anyhow::Result<f64>> {
        let (this, r) = (self.clone(), m.record());
        tokio::spawn(async move {
            tokio::time::sleep(APART).await;
            let mut link = this.nodes.connect(&this.nodes.peer(&r.node).map_err(plain)?).await?;
            let t = Instant::now();
            link.ask(&Ask::RehearseOf { id: r.id }, SWITCH).await?;
            #[cfg(test)]
            tokio::time::sleep(Duration::from_secs_f64(super::tests::hand_lag(&this.data) / 1e3)).await;
            Ok(t.elapsed().as_secs_f64() * 1e3)
        })
    }

    /// Identity of each location of its disks, or why no other node may have them all.
    pub(super) async fn common_places(&self, vm: &Vm) -> std::result::Result<BTreeMap<String, String>, String> {
        if let Some(why) = self.unshareable(vm).await {
            return Err(why);
        }
        // Looking at them is what tells whether their server forgot the locks.
        for s in vm.disks.iter().filter_map(|d| self.storage.site(Some(&d.place.as_ref()?.location)).ok()) {
            let _ = self.free_in(&s).await;
        }
        if let Some(l) = self.entry(vm.id).ok().and_then(|e| self.unlocked_in(&e)) {
            return Err(format!("The server of location {l} forgot the locks of this node, and its disks may have none now. {}", storage::UNLOCKED));
        }
        let of = |d: &Disk| Some((d.place.as_ref()?.location.clone(), self.storage.site(Some(&d.place.as_ref()?.location)).ok()?.mark().to_string()));
        vm.disks.iter().map(of).collect::<Option<_>>().ok_or("The storage location of its disks is not there".into())
    }

    /// Makes a file in each location whose disks stay, for the target to look for.
    pub(super) async fn prove(&self, o: &mut Offer) -> Result<Option<Proof>> {
        let Some(places) = &o.stays else { return Ok(None) };
        let name = format!("{}/move-{}", self.storage.server(), crate::auth::random_hex(16)?);
        let mut proof = Proof(vec![]);
        for l in places.keys() {
            let site = self.storage.site(Some(l))?;
            // Its identity is the one of the nodes that keep it, and nobody has it by copying a folder.
            if site.is_replicated() {
                continue;
            }
            self.free_in(&site).await?;
            let file = site.disks().join(&name);
            proof.0.push(file.clone());
            let made = storage::aside(storage::PATIENCE, move || {
                storage::forget_old_proofs(&file);
                std::fs::File::options().write(true).create_new(true).open(&file)?.sync_all()
            });
            match made.await {
                Some(Ok(())) => {}
                Some(Err(e)) => return Err(Error::conflict(format!("Nothing can be written in {}: {e}", site.words()))),
                None => return Err(Error::conflict(format!("{} does not answer", storage::capital(&site.words())))),
            }
        }
        o.proof = Some(name);
        Ok(Some(proof))
    }

    /// Whether the locations of these disks are the ones that the source has, and not copies of them.
    async fn same_places(&self, vm: &Vm, proof: &str) -> Result<()> {
        if !proof.split_once('/').is_some_and(|(server, file)| is_safe_name(server, 64) && is_safe_name(file, 64)) {
            return Err(Error::bad("The proof of the source is not valid"));
        }
        for l in vm.disks.iter().filter_map(|d| d.place.as_ref()).map(|p| &p.location).collect::<std::collections::BTreeSet<_>>() {
            let site = self.storage.site(Some(l))?;
            if site.is_replicated() {
                continue;
            }
            let file = site.disks().join(proof);
            match storage::aside(storage::PATIENCE, move || std::fs::symlink_metadata(file).map(|m| m.is_file())).await {
                Some(Ok(true)) => {}
                None => return Err(Error::conflict(format!("Location {l} does not answer"))),
                _ => return Err(Error::conflict(format!("Location {l} has the mark of the one of the other node, but not what that node has just written in it: it is a copy, or it is seen late"))),
            }
        }
        Ok(())
    }

    /// The disks of a machine that comes without them, where this node sees them.
    pub(super) async fn places_here(&self, o: &Offer) -> Result<Vec<Disk>> {
        let (mut vm, marks) = (o.vm.clone(), o.stays.clone().unwrap_or_default());
        if o.live.as_ref().is_some_and(|l| !l.running) {
            return Err(Error::conflict("A paused machine cannot leave its disks where they are: resume it or shut it down first"));
        }
        self.place_here(&mut vm, &marks, "the other node").await?;
        if let Some(proof) = &o.proof {
            self.same_places(&vm, proof).await?;
        }
        for i in 0..vm.disks.len() {
            if let Some(other) = self.owner_of(&self.disk_file(&vm, i)?) {
                return Err(Error::conflict(format!("Disk {i} is of machine {other} of this node")));
            }
        }
        Ok(vm.disks)
    }

    /// What the other node says, or nothing if it cannot.
    pub(super) async fn reopening_at(&self, peer: &Peer, offer: &Offer) -> f64 {
        let ask = async {
            let mut link = self.nodes.connect(peer).await.ok()?;
            if !link.knows(REOPEN).await {
                return None;
            }
            serde_json::from_value::<Option<f64>>(link.try_ask(&Ask::Reopen { offer: offer.clone() }, Duration::from_secs(20)).await.ok()?.ok()?).ok()?
        };
        ask.await.filter(|ms| ms.is_finite() && *ms >= 0.0).unwrap_or_default()
    }

    /// An estimate, by how each location answers now: QEMU opens one disk after another, and asks one thing at a time.
    pub(super) async fn reopening(&self, offer: &Offer) -> Option<f64> {
        let (mut each, mut all) = (BTreeMap::new(), 0.0);
        for d in self.places_here(offer).await.ok()? {
            let location = d.place?.location;
            if !each.contains_key(&location) {
                let site = self.storage.site(Some(&location)).ok()?;
                // Those wait for other nodes, and that is measured apart.
                if site.is_replicated() {
                    continue;
                }
                self.free_in(&site).await.ok()?;
                let file = site.disks().join(self.storage.server()).join(format!("move-{}", crate::auth::random_hex(16).ok()?));
                let took = storage::aside(storage::PATIENCE, move || time_a_request(&file)).await?.ok()?;
                #[cfg(test)]
                let took = super::tests::lag(&self.data).unwrap_or(took);
                each.insert(location.clone(), took);
            }
            all += each[&location] * REQUESTS;
        }
        Some(all)
    }

    /// For how long a machine that writes without rest would be stopped if its disks are copied there, by how that node answers now. An
    /// earlier version does not say what its drive takes, and then it is not counted.
    pub(super) async fn restless_at(&self, peer: &Peer, offer: &Offer) -> Option<f64> {
        let mut link = self.nodes.connect(peer).await.ok()?;
        let knows = link.knows(SETTLE).await;
        let mut ends = Ends::new(false);
        for _ in 0..3 {
            let t = Instant::now();
            link.try_ask(&Ask::Knows, Duration::from_secs(20)).await.ok()?.ok()?;
            ends.heard(t.elapsed(), t.elapsed());
        }
        let drive = if knows { serde_json::from_value::<Option<f64>>(link.try_ask(&Ask::Settle { location: offer.location.clone() }, Duration::from_secs(20)).await.ok()?.ok()?).ok()? } else { None };
        let drive = drive.filter(|ms| ms.is_finite() && *ms >= 0.0).unwrap_or_default();
        // What it writes is put on disk twice: at the end of the copy, and before the other node opens it.
        Some(FIXED + ends.whole() + 2.0 * drive)
    }

    /// The most of three times, in ms, where the copies of disks would be.
    pub(super) async fn settling(&self, location: Option<String>) -> Option<f64> {
        let folder = match location {
            Some(l) => {
                let site = self.storage.site(Some(&l)).ok()?;
                // Those wait for other nodes too.
                if site.is_replicated() {
                    return None;
                }
                self.free_in(&site).await.ok()?;
                site.disks().join(self.storage.server())
            }
            None => self.data.clone(),
        };
        let mut most = 0.0f64;
        for _ in 0..3 {
            let file = folder.join(format!("move-{}", crate::auth::random_hex(16).ok()?));
            most = most.max(storage::aside(storage::PATIENCE, move || time_to_settle(&file)).await?.ok()?);
        }
        Some(most)
    }

    /// The way of a machine to another node: what opening its disks there takes depends on both.
    fn way(node: &str, vm: &Vm) -> String {
        let places: std::collections::BTreeSet<_> = vm.disks.iter().filter_map(|d| d.place.as_ref()).map(|p| p.location.as_str()).collect();
        format!("{node} {}", places.into_iter().collect::<Vec<_>>().join(","))
    }

    /// Writes down how long the other node really took, for the next ones. If it cannot, only what is measured before each move is known.
    pub(super) async fn note_reopening(&self, node: &str, vm: &Vm, took: Duration) {
        let (file, way, each) = (self.data.join(REOPENED), Self::way(node, vm), took.as_secs_f64() * 1e3 / vm.disks.len().max(1) as f64);
        let write = move || {
            // Two machines that go at the same time.
            static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
            let _one = ONE.lock().unwrap();
            let mut all = Reopened::read(&file);
            all.add(way, crate::tasks::now(), each);
            write_atomic(&file, &serde_json::to_vec(&all)?)
        };
        if let Err(e) = blocking(write).await {
            eprintln!("Warning: could not write down how long the disks took to open at the other node: {e:#}");
        }
    }

    /// The longest of the last moves there, and not their average: one measure just before does not see a drive that stalls now and then.
    pub(super) async fn worst_reopening(&self, node: &str, vm: &Vm) -> f64 {
        let (file, way) = (self.data.join(REOPENED), Self::way(node, vm));
        let worst = blocking(move || Ok(Reopened::read(&file).worst(&way, crate::tasks::now()))).await.unwrap_or(0.0);
        worst * vm.disks.len() as f64
    }

    pub(super) fn name_on_nfs(&self) -> Option<Identity> {
        #[cfg(test)]
        if let Some(name) = super::tests::nfs_name(&self.data) {
            return name;
        }
        nfs::identity()
    }

    /// Whether an NFS server can tell this node from the other one. If it cannot, the disks have
    /// no locks and the first node may already be unable to write. Or what could not be known.
    pub(super) async fn apart_on_nfs(&self, peer: &Peer, vm: &Vm) -> Result<Option<String>> {
        let on_nfs = self.disk_files(vm)?.iter().any(|f| nfs::is_on_nfs(f));
        #[cfg(test)]
        let on_nfs = on_nfs || super::tests::nfs_name(&self.data).is_some();
        if !on_nfs {
            return Ok(None);
        }
        let theirs = async {
            let answer = self.nodes.connect(peer).await.ok()?.try_ask(&Ask::Nfs, Duration::from_secs(20)).await.ok()?.ok()?;
            serde_json::from_value::<Option<Identity>>(answer).ok()?
        };
        match (self.name_on_nfs(), theirs.await) {
            (Some(a), Some(b)) if a == b => Err(Error::conflict(format!("This node and {} are the same one for the NFS server of its disks, because both are called {}. Each takes away the locks of the other, so the machine may already be unable to write: disconnect the drive on one of them and give that node another host name", peer.name, a.host))),
            (Some(_), Some(_)) => Ok(None),
            _ => Ok(Some(format!("It is not known whether the NFS server of its disks can tell this node from {}. If both have the same host name, do not move it: see Storage", peer.name))),
        }
    }

    /// QEMU does not touch the disks when the memory arrives, but when it is told to run.
    pub(super) async fn wait_for_disks(&self, e: &Entry) -> anyhow::Result<()> {
        let on = json!({ "capabilities": [{ "capability": "late-block-activate", "state": true }] });
        e.qmp("migrate-set-capabilities", Some(on)).await.map(|_| ()).map_err(plain)
    }

    /// QEMU has written everything and closed them. On a network drive, also what this computer
    /// had not sent yet.
    pub(in crate::manager) async fn sync_shared(&self, vm: &Vm) -> anyhow::Result<()> {
        // What a replicated disk has confirmed is already in the nodes.
        let files: Vec<_> = self.disk_files(vm).map_err(plain)?.into_iter().filter(|f| !storage::is_replicated(f)).collect();
        blocking(move || files.iter().try_for_each(|f| sync_file(f))).await
    }

    /// This side ends without the machine: its disks go too, unless they are the only ones.
    pub(super) fn part_with(&self, r: &Record, vm: &Vm) -> anyhow::Result<()> {
        if r.stays { self.disown(vm) } else { self.forget_disks(vm) }.map_err(plain)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_machine_is_not_stopped_if_its_disks_would_take_too_long() {
        let (mut h, long) = (Handing::new(), Duration::from_secs(60));
        assert!(h.wait(950.0, 150.0, Duration::ZERO).unwrap().is_some(), "nothing is known yet, and that is no reason to give up");
        h.last = [20.0, 30.0, 20.0, 20.0, 20.0];
        assert!(h.wait(400.0, 150.0, Duration::ZERO).unwrap().is_none());
        // Once is enough to wait, and the time counts from there.
        h.last[4] = 5000.0;
        assert!(h.wait(950.0, 150.0, long).unwrap().unwrap().contains("5.0 s"));
        let no = h.wait(950.0, 150.0, Duration::ZERO).unwrap_err().to_string();
        assert!(no.contains("was not stopped") && no.contains("950 ms are allowed") && no.contains("5150 ms or more"), "{no}");
        h.last[4] = 9900.0;
        let no = h.wait(950.0, 150.0, Duration::ZERO).unwrap_err().to_string();
        assert!(!no.contains("or more") && no.contains("no pause that can be chosen"), "{no}");
        h.last = [40.0; 5];
        assert!(h.wait(950.0, 150.0, Duration::ZERO).unwrap().is_none() && h.since.is_none());
        // Without a chosen one it is what they take, up to what may be done without telling anybody.
        assert_eq!(h.fair(0.0, UNTOLD), 340.0);
        h.last[0] = 1500.0;
        assert_eq!((h.fair(0.0, UNTOLD), h.fair(1200.0, UNTOLD), h.fair(0.0, 2300.0)), (1000.0, 1500.0, 1800.0));
        assert!(h.wait(h.fair(0.0, UNTOLD), 150.0, long).unwrap().is_some());
    }
}
