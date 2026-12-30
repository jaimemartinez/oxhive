//! Where the state of the TPM of each machine is. It is in the folder of the machine, or beside its disks if it is protected, where the node
//! that starts it when this one is gone finds it: see docs/design/tpm.md. It only changes place with the machine off.

use super::storage::{NewFile, PATIENCE, Spot, aside, capital, is_replicated};
use super::*;
use crate::tpm::Beside;

pub(super) const WAITS: &str = "The keys of its TPM are only on this node until it starts again: shut it down and start it, and they go beside its disks";
const SILENT: &str = "the drive with the state of its TPM does not answer";

async fn away<T: Send + 'static>(f: impl FnOnce() -> anyhow::Result<T> + Send + 'static) -> Result<T> {
    let done = aside(PATIENCE, f).await.unwrap_or_else(|| Err(anyhow::anyhow!(SILENT)));
    done.map_err(|e| Error::conflict(capital(&format!("{e:#}"))))
}

impl Manager {
    /// Its file beside the disks, if it is there.
    pub(super) fn tpm_file(&self, vm: &Vm) -> Result<Option<PathBuf>> {
        let Some(p) = &vm.tpm_place else { return Ok(None) };
        let site = self.storage.site(Some(&p.location)).map_err(|_| Error::conflict(format!("The state of its TPM is in location {}, which is not among those of this server", p.location)))?;
        Ok(Some(site.file(&p.file)))
    }

    /// For its TPM to start. Its replicated disks are already of this node.
    pub(super) fn tpm_beside(&self, vm: &Vm) -> Result<Option<Beside>> {
        let Some(file) = self.tpm_file(vm)? else { return Ok(None) };
        self.beside(vm, file).map(Some)
    }

    fn beside(&self, vm: &Vm, file: PathBuf) -> Result<Beside> {
        let place = if is_replicated(&file) {
            let session = self.session_of(&file).ok_or_else(|| Error::conflict("The replicated volume of its TPM has not been taken"))?;
            tpm::Place::Store { socket: file, session }
        } else {
            tpm::Place::File(file)
        };
        Ok(Beside { place, identity: vm.identity.clone().unwrap_or_default(), waits: false })
    }

    /// For what this server does with it while the machine is off.
    async fn tpm_taken(&self, vm: &Vm, file: PathBuf) -> Result<Beside> {
        self.take_one(&file, self.ha.epoch_of(vm)).await?;
        self.beside(vm, file)
    }

    /// What it has now, also while it runs. `None` if it has never been started.
    pub(super) async fn tpm_state(&self, vm: &Vm) -> Result<Option<Vec<u8>>> {
        let dir = self.vm_dir(vm.id);
        let Some(file) = self.tpm_file(vm)? else { return Ok(tpm::read(&dir)?) };
        // Only the one that keeps it has the volume open.
        if tpm::alive(&dir) {
            return Ok(tpm::worked_with(&dir)?);
        }
        let b = self.tpm_taken(vm, file).await?;
        away(move || b.read()).await
    }

    /// Another one, on purpose, with the machine off.
    pub(super) async fn set_tpm_state(&self, vm: &Vm, state: Vec<u8>) -> Result<()> {
        let Some(file) = self.tpm_file(vm)? else { return Ok(tpm::write(&self.vm_dir(vm.id), &state)?) };
        let b = self.tpm_taken(vm, file).await?;
        away(move || b.write(tpm::BY, &state)).await
    }

    pub(super) fn has_tpm_state(&self, vm: &Vm) -> bool {
        vm.tpm_place.is_some() || tpm::state_path(&self.vm_dir(vm.id)).exists()
    }

    /// One that was taken away from it keeps its state, for when it has it again.
    pub(super) fn has_tpm(&self, vm: &Vm) -> bool {
        vm.settings.tpm || self.has_tpm_state(vm)
    }

    /// Whether another node would find it.
    pub(super) fn tpm_is_shared(vm: &Vm) -> bool {
        !vm.settings.tpm || vm.tpm_place.is_some()
    }

    /// Puts it where it has to be from now on. With `op` held and the machine off.
    pub(super) async fn settle_tpm(self: &Arc<Self>, e: &Entry, shared: bool) -> Result<()> {
        let vm = e.vm();
        let first = vm.disks.first().and_then(|d| d.place.clone()).filter(|_| shared && self.has_tpm(&vm));
        match (&first, &vm.tpm_place) {
            (None, None) => return Ok(()),
            // The other nodes were told of the one that it has.
            (Some(a), Some(b)) if a.location == b.location || e.ha.is_marked() => return Ok(()),
            _ => {}
        }
        let dir = self.vm_dir(vm.id);
        tpm::settle(&dir).await;
        // A cut from here on leaves it where it was, until the machine says that it is at the other place.
        let state = self.tpm_state(&vm).await?.unwrap_or_default();
        let new = match &first {
            Some(first) => Some(self.allot_tpm(&vm, first, state).await?),
            None => {
                tpm::forget(&dir)?;
                tpm::write(&dir, &state)?;
                None
            }
        };
        let old: Vec<Spot> = vm.tpm_place.iter().map(|p| Spot { location: Some(p.location.clone()), file: p.file.clone() }).collect();
        // Deleted once nobody has it.
        let _old = self.hold(old)?;
        self.save(e, Vm { tpm_place: new.as_ref().and_then(|n| n.place.clone()), ..vm })?;
        if new.is_some() {
            tpm::forget(&dir)?;
        }
        Ok(())
    }

    async fn allot_tpm(self: &Arc<Self>, vm: &Vm, first: &crate::model::Place, state: Vec<u8>) -> Result<NewFile> {
        let site = self.ready(Some(&first.location)).await?;
        let name = &vm.settings.name;
        let new = if site.is_replicated() {
            self.allot_beside(&site, name, &first.file).await?
        } else {
            let file = format!("{}/{name}-tpm-{}.tpm", self.storage.server(), crate::auth::random_hex(6)?);
            let place = crate::model::Place { location: first.location.clone(), file, ..Default::default() };
            self.new_file(site.file(&place.file), place)?
        };
        let b = self.tpm_taken(vm, new.path.clone()).await?;
        away(move || b.create(tpm::BY, &state)).await?;
        Ok(new)
    }
}
