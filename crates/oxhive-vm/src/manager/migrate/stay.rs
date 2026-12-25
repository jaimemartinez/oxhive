//! A live move between two nodes that see the same storage location: the disks stay where they are.
//!
//! Both QEMU have the same files open, and only one of them uses them. The one that waits does not
//! touch them until `cont` (`late-block-activate`), and that is said only after the source has given
//! the machine up for good. The source lets go of them, with everything written, before it sends the
//! end of the memory: a target that has all of the memory knows that the disks are complete too.
//! If something of this failed, the locks of QEMU would still refuse the second one.
//!
//! There is a single copy of the disks, so whoever ends without the machine forgets them and
//! never deletes them: that is what `Record::stays` is for.

use super::*;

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

    /// What to expect from the next one.
    pub(super) fn takes(&self) -> f64 {
        self.last.into_iter().fold(0.0, f64::max)
    }

    fn words(&self) -> String {
        format!("the nodes that keep its disks take {:.1} s to agree on who has them", self.takes() / 1e3)
    }

    /// Why it has to wait, if it does not fit. If that lasts too long, the move ends there.
    pub(super) fn wait(&mut self, allowed: f64, patience: Duration) -> anyhow::Result<Option<String>> {
        if self.takes() <= allowed {
            self.since = None;
            return Ok(None);
        }
        if self.takes() == f64::MAX {
            return Ok(Some("Seeing how long the nodes that keep its disks take".into()));
        }
        let since = *self.since.get_or_insert_with(Instant::now);
        ensure!(since.elapsed() < patience, "The machine was not stopped, because it would be for too long: {}. Try again when their drives are less busy", self.words());
        Ok(Some(format!("Waiting for a better moment, with the machine running: {}, and it would be stopped meanwhile", self.words())))
    }
}

impl Manager {
    /// With replicated disks, waits until the target can take them in no more than a pause may last.
    /// Before the memory is copied: a machine that does nothing may stop as soon as it has been.
    pub(super) async fn can_hand(&self, m: &Move, link: &mut Link, patience: Duration) -> anyhow::Result<Option<Handing>> {
        let r = m.record();
        if !r.stays || !self.disk_files(&r.vm).map_err(plain)?.iter().any(|f| storage::is_replicated(f)) {
            return Ok(None);
        }
        let mut h = Handing::new();
        loop {
            m.go_on()?;
            self.rehearse(&mut h, m, link).await?;
            let Some(why) = h.wait(SHORT.1 - FIXED, patience)? else { return Ok(Some(h)) };
            m.note(why);
            // Not to be what keeps the drives busy.
            tokio::time::sleep(Duration::from_millis(if h.takes() == f64::MAX { 0 } else { 1000 })).await;
        }
    }

    pub(super) async fn rehearse(&self, h: &mut Handing, m: &Move, link: &mut Link) -> anyhow::Result<()> {
        let t = Instant::now();
        m.ask(link, Ask::Rehearse, SWITCH).await?;
        h.last.rotate_left(1);
        h.last[4] = t.elapsed().as_secs_f64() * 1e3;
        Ok(())
    }

    /// Identity of each location of its disks, if other nodes may have them all.
    pub(super) async fn common_places(&self, vm: &Vm) -> Option<BTreeMap<String, String>> {
        if self.unshareable(vm).await.is_some() {
            return None;
        }
        let of = |d: &Disk| Some((d.place.as_ref()?.location.clone(), self.storage.site(Some(&d.place.as_ref()?.location)).ok()?.mark().to_string()));
        vm.disks.iter().map(of).collect()
    }

    /// The disks of a machine that comes without them, where this node sees them.
    pub(super) async fn places_here(&self, o: &Offer) -> Result<Vec<Disk>> {
        let (mut vm, marks) = (o.vm.clone(), o.stays.clone().unwrap_or_default());
        if o.live.as_ref().is_none_or(|l| !l.running) {
            return Err(Error::conflict("Only a machine that is running can leave its disks where they are: resume it or start it first"));
        }
        self.place_here(&mut vm, &marks, "the other node").await?;
        for i in 0..vm.disks.len() {
            if let Some(other) = self.owner_of(&self.disk_file(&vm, i)?) {
                return Err(Error::conflict(format!("Disk {i} is of machine {other} of this node")));
            }
        }
        Ok(vm.disks)
    }

    /// QEMU does not touch the disks when the memory arrives, but when it is told to run.
    pub(super) async fn wait_for_disks(&self, e: &Entry) -> anyhow::Result<()> {
        let on = json!({ "capabilities": [{ "capability": "late-block-activate", "state": true }] });
        e.qmp("migrate-set-capabilities", Some(on)).await.map(|_| ()).map_err(plain)
    }

    /// QEMU has written everything and closed them. On a network drive, also what this computer
    /// had not sent yet.
    pub(super) async fn sync_shared(&self, vm: &Vm) -> anyhow::Result<()> {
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
        assert!(h.wait(800.0, Duration::ZERO).unwrap().is_some(), "nothing is known yet, and that is no reason to give up");
        h.last = [20.0, 30.0, 20.0, 20.0, 20.0];
        assert!(h.wait(250.0, Duration::ZERO).unwrap().is_none());
        // Once is enough to wait, and the time counts from there.
        h.last[4] = 5000.0;
        assert!(h.wait(800.0, long).unwrap().unwrap().contains("5.0 s"));
        assert!(h.wait(800.0, Duration::ZERO).unwrap_err().to_string().contains("was not stopped"));
        h.last = [40.0; 5];
        assert!(h.wait(800.0, Duration::ZERO).unwrap().is_none() && h.since.is_none());
    }
}
