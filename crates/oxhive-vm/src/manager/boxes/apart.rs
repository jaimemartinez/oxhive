//! A restored container that has a fixed address, while its original may still be on another node. If both were on the
//! network, the new one would say that the address is its own as soon as it starts, and the one that works would stop
//! being found. So it starts without its networks until a person connects it. On this node the original needs nothing
//! of this: the network module gives an address to only one of the two.
//!
//! Each one has a file, written before anybody can start it. One that cannot be read counts too.

use super::*;
use crate::manager::copy_live::Original;

impl Manager {
    fn apart_file(&self, id: u32) -> PathBuf {
        self.data.join("containers").join(format!("{id}.apart"))
    }

    pub(super) fn load_apart(&self) {
        let mut all = BTreeMap::new();
        for f in std::fs::read_dir(self.data.join("containers")).into_iter().flatten().flatten() {
            if let Some(id) = f.file_name().to_str().and_then(|n| n.strip_suffix(".apart")?.parse().ok()) {
                let why = std::fs::read(f.path()).ok().and_then(|b| serde_json::from_slice(&b).ok());
                all.insert(id, why.unwrap_or_else(|| "what is known of this restored container cannot be read".into()));
            }
        }
        *self.boxes.apart.lock().unwrap() = all;
    }

    /// Why it is not on its networks, if it is not.
    pub(super) fn box_apart(&self, id: u32) -> Option<String> {
        self.boxes.apart.lock().unwrap().get(&id).cloned()
    }

    pub(super) fn set_box_apart(&self, id: u32, why: &str) -> Result<()> {
        std::fs::create_dir_all(self.data.join("containers"))?;
        write_atomic(&self.apart_file(id), &serde_json::to_vec(why)?)?;
        self.boxes.apart.lock().unwrap().insert(id, why.into());
        Ok(())
    }

    /// Of one that is gone, or of one that begins and may have the number of another.
    pub(super) fn no_longer_apart_box(&self, id: u32) {
        let _ = std::fs::remove_file(self.apart_file(id));
        self.boxes.apart.lock().unwrap().remove(&id);
    }

    /// Why one restored from this backup starts without its networks. All the paired nodes are asked, and one that does not answer
    /// may have the original.
    pub(super) async fn apart_from(&self, b: &Backup, settings: &oxhive_box::proto::Settings) -> Option<String> {
        if written(settings).is_empty() {
            return None;
        }
        let owners = self.owners();
        match owners.of(b) {
            // One that is apart itself holds no address, so its copy would take the one of the first.
            (Some(id), identity::Of::Own) => return self.box_apart(id),
            (id, identity::Of::Unknown) => {
                let here = id.is_some_and(|id| self.known_box(id).is_some());
                return (!here && !self.nodes.peers().is_empty()).then(|| "it has the fixed address of its original, and its backup is from before containers had an identity, so the other nodes cannot be asked whether it is there".into());
            }
            _ => {}
        }
        match self.original_of(b).await {
            Original::Gone => None,
            Original::Here(at) => Some(format!("it has the fixed address of its original, which still exists {at}, and only one of the two can use it at once")),
            Original::Unknown(why) => Some(format!("it has the fixed address of its original, which may still exist: {why}")),
        }
    }

    /// A person says that it may be on its networks. One that runs is started again, because its cards are given at the start.
    pub async fn connect_box(&self, id: u32) -> Result<()> {
        let turn = self.box_turn(id);
        let _turn = turn.lock().await;
        self.look_at_boxes().await?;
        let v = self.known_box(id).ok_or_else(|| Error::not_found(format!("Container {id} does not exist")))?;
        if self.box_apart(id).is_none() {
            return Err(Error::conflict("This container is not kept out of its networks"));
        }
        door::joining(&v.settings)?;
        let (runs, stops) = (v.state != State::Stopped, self.stops_of(id));
        if runs {
            self.stop_box_now(id, GRACE).await?;
        }
        if let Err(e) = std::fs::remove_file(self.apart_file(id)) && e.kind() != std::io::ErrorKind::NotFound {
            return Err(e.into());
        }
        self.boxes.apart.lock().unwrap().remove(&id);
        self.check_ports();
        if !runs {
            return Ok(());
        }
        self.start_box_now(id, stops).await?.then_some(()).ok_or_else(|| Error::conflict(MEANWHILE))
    }
}
