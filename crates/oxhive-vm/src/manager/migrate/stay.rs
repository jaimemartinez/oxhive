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

impl Manager {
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
        let files = self.disk_files(vm).map_err(plain)?;
        blocking(move || files.iter().try_for_each(|f| sync_file(f))).await
    }

    /// This side ends without the machine: its disks go too, unless they are the only ones.
    pub(super) fn part_with(&self, r: &Record, vm: &Vm) -> anyhow::Result<()> {
        if r.stays { self.disown(vm) } else { self.forget_disks(vm) }.map_err(plain)
    }
}
