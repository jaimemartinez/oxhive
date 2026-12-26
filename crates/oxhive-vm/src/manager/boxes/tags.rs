//! The tags of the containers and of their volumes, and what each one is counted as in a project.
//!
//! The module knows nothing of tags: they are kept here, beside, each with what says that it is of that
//! one and of no other. An older version does not look at this file.

use super::*;
use crate::access::VolumeId;
use crate::model::check_tags;

/// In a backup: the tags of the container and those of each of its volumes, in their order.
pub(super) const TAGS: &str = "tags";

#[derive(Clone, Default, Serialize, Deserialize)]
struct OfBox {
    identity: String,
    tags: Vec<String>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    boxes: BTreeMap<u32, OfBox>,
    /// By name, with when it was made: another one with its name is not that one.
    volumes: BTreeMap<String, (u64, Vec<String>)>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct InBackup {
    container: Vec<String>,
    volumes: Vec<Vec<String>>,
}

#[derive(Default)]
pub(super) struct Tags {
    kept: Mutex<Kept>,
    /// It could not be read, so nobody knows which ones there were.
    damaged: AtomicBool,
}

/// What a container is counted as: hundredths of a processor, MiB of memory and GiB of disk.
pub type BoxSize = (u64, u64, u64);

fn id_of(v: &Volume) -> VolumeId {
    (v.name.clone(), v.created)
}

impl Manager {
    fn tags_file(&self) -> PathBuf {
        self.data.join("containers-tags.json")
    }

    fn volumes_file(&self) -> PathBuf {
        self.data.join("containers-volumes.json")
    }

    /// Only once, before anything starts.
    pub(super) fn load_tags(&self) {
        let read = |p: &Path| match std::fs::read(p) {
            Ok(b) => Ok(Some(b)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.to_string()),
        };
        let file = self.tags_file();
        match read(&file).and_then(|b| b.map_or(Ok(Kept::default()), |b| serde_json::from_slice(&b).map_err(|e| e.to_string()))) {
            Ok(k) => *self.boxes.tags.kept.lock().unwrap() = k,
            Err(e) => {
                eprintln!("Warning: the tags of the containers are not known, because {} cannot be read: {e}", file.display());
                self.boxes.tags.damaged.store(true, Ordering::Relaxed);
            }
        }
        self.boxes.known.lock().unwrap().volumes = read(&self.volumes_file()).ok().flatten().and_then(|b| serde_json::from_slice(&b).ok());
    }

    fn change_tags(&self, change: impl FnOnce(&mut Kept)) -> Result<()> {
        let mut now = self.boxes.tags.kept.lock().unwrap();
        let mut next = now.clone();
        change(&mut next);
        let file = self.tags_file();
        if self.boxes.tags.damaged.load(Ordering::Relaxed) {
            // Somebody may still find out what it said.
            match std::fs::rename(&file, file.with_extension("damaged")) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            }
        }
        write_atomic(&file, &serde_json::to_vec(&next)?)?;
        self.boxes.tags.damaged.store(false, Ordering::Relaxed);
        *now = next;
        Ok(())
    }

    /// None if it is not known which ones they are.
    pub fn box_tags(&self, id: u32) -> Option<Vec<String>> {
        let identity = self.known_box(id)?.identity;
        self.tags_of(id, &identity)
    }

    pub(super) fn tags_of(&self, id: u32, identity: &str) -> Option<Vec<String>> {
        if self.boxes.tags.damaged.load(Ordering::Relaxed) {
            return None;
        }
        let k = self.boxes.tags.kept.lock().unwrap();
        Some(k.boxes.get(&id).filter(|b| b.identity == identity).map(|b| b.tags.clone()).unwrap_or_default())
    }

    pub fn tags_of_volume(&self, id: &VolumeId) -> Option<Vec<String>> {
        if self.boxes.tags.damaged.load(Ordering::Relaxed) {
            return None;
        }
        let k = self.boxes.tags.kept.lock().unwrap();
        Some(k.volumes.get(&id.0).filter(|v| v.0 == id.1).map(|v| v.1.clone()).unwrap_or_default())
    }

    pub fn set_box_tags(&self, id: u32, tags: Vec<String>) -> Result<()> {
        check_tags(&tags)?;
        let v = self.known_box(id).ok_or_else(|| Error::not_found(format!("Container {id} does not exist")))?;
        self.change_tags(|k| {
            if tags.is_empty() { drop(k.boxes.remove(&id)) } else { drop(k.boxes.insert(id, OfBox { identity: v.identity, tags })) }
        })
    }

    pub fn set_volume_tags(&self, id: &VolumeId, tags: Vec<String>) -> Result<()> {
        check_tags(&tags)?;
        self.change_tags(|k| {
            if tags.is_empty() { drop(k.volumes.remove(&id.0)) } else { drop(k.volumes.insert(id.0.clone(), (id.1, tags))) }
        })
    }

    pub(super) fn forget_tags(&self, id: u32) {
        if self.boxes.tags.kept.lock().unwrap().boxes.contains_key(&id)
            && let Err(e) = self.change_tags(|k| drop(k.boxes.remove(&id)))
        {
            // They are of an identity that nobody has any more.
            eprintln!("Warning: the tags of the deleted container {id} are still written: {}", e.message);
        }
    }

    /// Those of each container that is known. One that cannot be told is not here.
    pub fn tagged_boxes(&self) -> Vec<(u32, Vec<String>)> {
        self.box_ids().into_iter().filter_map(|id| Some((id, self.box_tags(id)?))).collect()
    }

    pub fn tagged_volumes(&self) -> Vec<(VolumeId, Vec<String>)> {
        let all: Vec<_> = self.boxes.known.lock().unwrap().volumes.iter().flatten().map(id_of).collect();
        all.into_iter().filter_map(|id| { let tags = self.tags_of_volume(&id)?; Some((id, tags)) }).collect()
    }

    // ---- Volumes ----

    /// Asked by the node itself, whoever is waiting for it.
    pub async fn look_at_volumes(&self) -> Result<Vec<Volume>> {
        let got: Vec<Volume> = self.hear(Ask::Volumes {}, 20).await?.map_err(told)?;
        let gist = |l: &[Volume]| l.iter().map(|v| (id_of(v), v.size_gib)).collect::<Vec<_>>();
        let mut k = self.boxes.known.lock().unwrap();
        if k.volumes.as_deref().map(gist) != Some(gist(&got)) {
            // To count them while the module is away.
            write_atomic(&self.volumes_file(), &serde_json::to_vec(&got)?)?;
        }
        (k.volumes, k.volumes_heard) = (Some(got.clone()), true);
        Ok(got)
    }

    /// For the page, each with its tags.
    pub async fn volumes_view(&self) -> Result<Vec<Value>> {
        Ok(self.look_at_volumes().await?.into_iter().map(|v| {
            let tags = self.tags_of_volume(&id_of(&v)).unwrap_or_default();
            let mut out = json!(v);
            out["revision"] = super::super::careful::mark(&tags).into();
            out["tags"] = json!(tags);
            out
        }).collect())
    }

    /// Asks for something that changes them, and learns how they were left.
    pub async fn change_volumes(&self, ask: Ask, secs: u64) -> Result<()> {
        let done = self.ask_box::<()>(ask, secs).await;
        let _ = self.look_at_volumes().await;
        done
    }

    /// The one that has that name now.
    pub fn volume_id(&self, name: &str) -> Option<VolumeId> {
        self.boxes.known.lock().unwrap().volumes.iter().flatten().find(|v| v.name == name).map(id_of)
    }

    /// Its tags go with it, so another one with its name has none.
    pub fn forget_volume_tags(&self, id: &VolumeId) {
        if self.boxes.tags.kept.lock().unwrap().volumes.get(&id.0).is_some_and(|v| v.0 == id.1)
            && let Err(e) = self.set_volume_tags(id, vec![])
        {
            eprintln!("Warning: the tags of the deleted volume {} are still written: {}", id.0, e.message);
        }
    }

    // ---- Counting ----

    /// None for one that was deleted. What is not known now is never nothing: it is an error.
    pub fn box_size(&self, id: u32) -> Result<Option<BoxSize>> {
        if let Some(v) = self.known_box(id) {
            // While a change waits for its next start, the largest of both.
            let (cpu, memory) = v.has.unwrap_or_default();
            return Ok(Some((v.settings.cpu.max(cpu).into(), v.settings.memory_mib.max(memory), v.settings.disk_gib)));
        }
        if self.box_was_deleted(id) { Ok(None) } else { Err(Error::conflict(format!("container {id} is not known now"))) }
    }

    pub fn volume_size(&self, id: &VolumeId) -> Result<u64> {
        let k = self.boxes.known.lock().unwrap();
        k.volumes.iter().flatten().find(|v| v.name == id.0 && v.created == id.1).map(|v| v.size_gib).ok_or_else(|| Error::conflict(format!("the volume {} is not known now", id.0)))
    }

    /// What its snapshots take on the drive.
    pub fn box_snapshots_size(&self, id: u32) -> u64 {
        self.known_box(id).map_or(0, |v| v.snapshots.iter().map(|s| s.used).sum())
    }

    /// Here, since the server started. Before that, permissions were settled without it.
    fn box_was_deleted(&self, id: u32) -> bool {
        self.boxes.known.lock().unwrap().gone.contains(&id)
    }

    /// The module answers and does not have it, and it was not deleted here. Its folder may be lost or damaged.
    pub fn is_lost_box(&self, id: u32) -> bool {
        let here = { let k = self.boxes.known.lock().unwrap(); !k.heard || k.fault.is_some() || k.all.contains_key(&id) };
        !here && !self.box_was_deleted(id)
    }

    pub fn is_lost_volume(&self, id: &VolumeId) -> bool {
        let k = self.boxes.known.lock().unwrap();
        k.volumes_heard && k.fault.is_none() && !k.volumes.iter().flatten().any(|v| v.name == id.0 && v.created == id.1)
    }

    // ---- Snapshots ----

    pub fn check_snapshots(&self, id: u32, most: Option<u32>) -> Result<()> {
        let there = self.known_box(id).map_or(0, |v| v.snapshots.len());
        match most {
            Some(most) if there >= most as usize => Err(Error::conflict(format!("It has {there} snapshots, and its project lets each container have {most}: delete one first"))),
            _ => Ok(()),
        }
    }

    /// `most` is asked again when its turn comes.
    pub async fn snapshot_box(&self, id: u32, name: String, most: impl Fn() -> Option<u32>) -> Result<()> {
        let turn = self.boxes.snapping.lock().unwrap().entry(id).or_default().clone();
        let Ok(_one) = turn.try_lock() else {
            return Err(Error::conflict("Another snapshot of this container is being taken: wait until it ends"));
        };
        self.look_at_boxes().await?;
        self.check_snapshots(id, most())?;
        self.change_box(Ask::Snapshot { id, name }, 3600).await
    }

    // ---- Backups ----

    pub(super) fn tags_for_backup(&self, v: &View) -> Value {
        let container = self.tags_of(v.id, &v.identity).unwrap_or_default();
        let volumes = v.settings.mounts.iter().map(|m| self.volume_id(&m.volume).and_then(|id| self.tags_of_volume(&id)).unwrap_or_default()).collect();
        json!(InBackup { container, volumes })
    }

    /// They come back with it, and none is accepted: that is for a person to say.
    pub(super) async fn bring_tags(&self, id: u32, config: &Value) {
        let had: InBackup = serde_json::from_value(config[TAGS].clone()).unwrap_or_default();
        let said = |done: Result<()>| {
            if let Err(e) = done {
                eprintln!("Warning: container {id} was left without some of its tags: {}", e.message);
            }
        };
        said(self.look_at_volumes().await.map(drop));
        if !had.container.is_empty() {
            said(self.set_box_tags(id, had.container));
        }
        // The names may be others, but not their order.
        let mounts = self.known_box(id).map(|v| v.settings.mounts).unwrap_or_default();
        for (m, tags) in mounts.iter().zip(had.volumes).filter(|(_, t)| !t.is_empty()) {
            if let Some(v) = self.volume_id(&m.volume) {
                said(self.set_volume_tags(&v, tags));
            }
        }
    }

    /// The same for a copy.
    pub async fn copy_tags(&self, from: u32, to: u32) {
        if let Some(v) = self.known_box(from) {
            self.bring_tags(to, &json!({ TAGS: self.tags_for_backup(&v) })).await;
        }
    }
}
