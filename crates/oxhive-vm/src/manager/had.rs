//! What the original of a new machine had, that goes by its identity and so would be lost: a copy, one
//! made from a template and one restored as new are other machines.
//!
//! Each part is of a module, with its name. The rules for backups and snapshots go by themselves, because a
//! copy without them could be less protected and nobody would know. The backup carries them too, in a field that an
//! earlier version ignores: the original may be gone, or may never have been on this node.
//!
//! The parts are kept as they were written. What says which other machines or nodes there are is never shown
//! from here: whoever adds such a part shows it by its own route, to whom may see them.

use super::luggage::{Kit, whole, words};
use super::*;

/// In the configuration that a backup has.
const FIELD: &str = "had";
/// Who it was before it went to another site for the first time. Written even if there is nothing else to say.
const FIRST: &str = "had_first";
/// In the folder of the machine, until somebody has seen it.
const FILE: &str = "had.json";
const PROTECTION: &str = "protection";

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(super) struct Had {
    /// The identity of the original, for a module that has its part by it.
    original: String,
    parts: serde_json::Map<String, Value>,
    /// The identity from before the original went to another site: that one may still be there, off, when this comes back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    first: Option<String>,
    /// Why some parts are not in the new machine.
    #[serde(default)]
    lost: BTreeMap<String, String>,
}

pub(super) fn read(dir: &Path) -> Option<Had> {
    serde_json::from_slice(&std::fs::read(dir.join(FILE)).ok()?).ok()
}

/// From a backup, with whose it was. One made before this has nothing to say.
pub(super) fn in_backup(config: &Value) -> Option<Had> {
    let (original, first) = (config["identity"].as_str()?.to_string(), config[FIRST].as_str().map(Into::into));
    let parts = config[FIELD].as_object().cloned().unwrap_or_default();
    (first.is_some() || !parts.is_empty()).then(|| Had { original, parts, first, lost: Default::default() })
}

fn says(k: &Kit) -> Vec<String> {
    let mut out = vec![];
    if let Some(b) = &k.backups {
        let kept = b.protect_days.map(|d| format!(", and nobody can delete a new one for {d} days")).unwrap_or_default();
        out.push(format!("Automatic backups that stay: {}{kept}", words(&b.keep)));
    }
    if let Some(s) = &k.snapshots {
        out.push(s.every_hours.map_or("No automatic snapshots".into(), |h| format!("Automatic snapshots every {h} h, and those that stay: {}", words(&s.keep))));
    }
    out
}

impl Had {
    fn view(&self) -> Value {
        let known = self.parts.get(PROTECTION).map(|v| json!({ "module": PROTECTION, "says": whole(v).map(|k| says(&k)).unwrap_or_default(), "lost": self.lost.get(PROTECTION) }));
        json!(known.into_iter().collect::<Vec<_>>())
    }
}

impl Entry {
    /// Nothing if there is nothing to say.
    pub(super) fn had_view(&self) -> Option<Value> {
        self.had.read().unwrap().as_ref().map(Had::view).filter(|v| v != &json!([]))
    }
}

impl Manager {
    /// What a copy of this machine would lose.
    pub(super) fn had_by(&self, vm: &Vm) -> anyhow::Result<Option<Had>> {
        let Some(original) = vm.identity.clone() else { return Ok(None) };
        let own = self.luggage(vm)?.own;
        let mut parts = serde_json::Map::new();
        if own != Kit::default() {
            parts.insert(PROTECTION.into(), serde_json::to_value(own)?);
        }
        Ok((!parts.is_empty()).then(|| Had { original, parts, first: None, lost: Default::default() }))
    }

    /// For its backup. That a file of rules is damaged does not leave a machine without one.
    pub(super) fn write_had(&self, vm: &Vm, config: &mut Value) {
        let dir = self.vm_dir(vm.id);
        // From one site to another and to a third one, the oldest is the one that counts.
        if let Some(first) = read(&dir).and_then(|h| h.first).or_else(|| sites::was(&dir)) {
            config[FIRST] = json!(first);
        }
        match self.had_by(vm) {
            Ok(Some(h)) => config[FIELD] = Value::Object(h.parts),
            Ok(None) => {}
            Err(e) => eprintln!("Warning: the backup of machine {} does not say which rules it has of its own: {e:#}", vm.id),
        }
    }

    /// The new machine is here already: nothing of this may undo it.
    pub(super) fn take_had(&self, e: &Entry, had: Option<Had>) {
        let Some(mut had) = had else { return };
        if let Some(v) = had.parts.get(PROTECTION) {
            let done = match whole(v) {
                None => Err("they are of a later version of Oxhive".to_string()),
                Some(k) => match self.identify(e) {
                    None => Err("something else was being done with the machine".into()),
                    Some(_) => self.unpack(&e.vm(), &k).map_err(|e| e.message),
                },
            };
            if let Err(why) = done {
                eprintln!("Warning: machine {} does not have the rules of its original: {why}", e.vm().id);
                had.lost.insert(PROTECTION.into(), why);
            }
        }
        let written = serde_json::to_vec(&had).map_err(anyhow::Error::from).and_then(|b| write_atomic(&self.vm_dir(e.vm().id).join(FILE), &b));
        if let Err(err) = written {
            eprintln!("Warning: what the original of machine {} had is only told until Oxhive ends: {err:#}", e.vm().id);
        }
        *e.had.write().unwrap() = Some(had);
    }

    /// Somebody has seen it. What came with the machine stays.
    pub fn forget_had(&self, id: u32) -> Result<()> {
        let e = self.entry(id)?;
        let file = self.vm_dir(id).join(FILE);
        let mut had = e.had.write().unwrap();
        // Its next backup still has to say who it was.
        let kept = had.as_ref().filter(|h| h.first.is_some()).map(|h| Had { original: h.original.clone(), first: h.first.clone(), ..Default::default() });
        match &kept {
            Some(h) => write_atomic(&file, &serde_json::to_vec(h)?)?,
            None => match std::fs::remove_file(file) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            },
        }
        *had = kept;
        Ok(())
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::super::backup::tests::Lab;
    use super::*;
    use oxhive_backup::retention::Keep;

    fn give(m: &Arc<Manager>, id: u32) -> Kit {
        let k = Kit { backups: Some(OwnRule { keep: Keep { monthly: 6, ..Keep::last(9) }, protect_days: Some(20) }), snapshots: Some(SnapshotRule { every_hours: Some(3), keep: Keep::last(5) }) };
        m.set_own_rule(id, k.backups.clone()).unwrap();
        m.set_own_snapshot_rule(id, k.snapshots).unwrap();
        k
    }

    fn own(m: &Manager, id: u32) -> Kit {
        m.luggage(&m.entry(id).unwrap().vm()).unwrap().own
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_restored_machine_has_the_rules_of_the_original_even_if_it_is_gone() {
        let lab = Lab::new().await;
        let m = lab.0.clone();
        let k = give(&m, 100);
        m.backup(100, false).await.unwrap();
        let backup = m.backups().await.unwrap()["items"][0]["id"].as_str().unwrap().to_string();
        let first = m.entry(100).unwrap().vm().identity;
        m.delete(100).await.unwrap();
        let id = m.restore_backup(backup, None, false, vec![]).await.unwrap();
        assert!(m.entry(id).unwrap().vm().identity != first && own(&m, id) == k);
        let v = m.entry(id).unwrap().had_view().unwrap();
        assert!(v[0]["module"] == PROTECTION && v[0]["lost"].is_null(), "{v}");
        assert_eq!(v[0]["says"], json!(["Automatic backups that stay: 9 newest, 6 monthly, and nobody can delete a new one for 20 days", "Automatic snapshots every 3 h, and those that stay: 5 newest"]));
        // It is still told after a restart, and until somebody has seen it.
        let m = Lab::open(&lab.1);
        assert_eq!(m.entry(id).unwrap().had_view(), Some(v));
        m.forget_had(id).unwrap();
        m.forget_had(id).unwrap();
        let m = Lab::open(&lab.1);
        assert!(m.entry(id).unwrap().had_view().is_none() && own(&m, id) == k);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_copy_has_them_and_changing_them_changes_only_the_copy() {
        let lab = Lab::new().await;
        let m = lab.0.clone();
        let plain = m.clone_vm(100, serde_json::from_value(json!({ "name": "plain" })).unwrap()).await.unwrap();
        assert!(m.entry(plain).unwrap().had_view().is_none(), "there is nothing to say");
        let k = give(&m, 100);
        let id = m.clone_vm(100, serde_json::from_value(json!({ "name": "copy" })).unwrap()).await.unwrap();
        assert!(own(&m, id) == k && m.entry(id).unwrap().had_view().is_some());
        m.set_own_rule(id, None).unwrap();
        assert_eq!(own(&m, 100), k);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn what_a_later_version_wrote_is_told_and_not_guessed() {
        let lab = Lab::new().await;
        let m = lab.0.clone();
        give(&m, 100);
        let e = m.entry(100).unwrap();
        let mut had = m.had_by(&e.vm()).unwrap().unwrap();
        had.parts[PROTECTION]["backups"]["weekday"] = json!(1);
        had.parts.insert("other".into(), json!({ "with": "db-1" }));
        let id = m.clone_vm(100, serde_json::from_value(json!({ "name": "copy" })).unwrap()).await.unwrap();
        m.unpack(&m.entry(id).unwrap().vm(), &Kit::default()).unwrap();
        m.take_had(&m.entry(id).unwrap(), Some(had));
        assert_eq!(own(&m, id), Kit::default());
        let v = m.entry(id).unwrap().had_view().unwrap().to_string();
        assert!(v.contains("later version") && !v.contains("db-1"), "{v}");
        assert!(read(&m.vm_dir(id)).unwrap().parts.contains_key("other"), "it is kept for whoever knows it");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_backup_says_who_it_was_before_it_went_to_another_site() {
        let lab = Lab::new().await;
        let m = lab.0.clone();
        let says = |id: u32| {
            let mut c = json!({ "identity": "now" });
            m.write_had(&m.entry(id).unwrap().vm(), &mut c);
            in_backup(&c)
        };
        assert!(says(100).is_none());
        let came = |rehearsal: bool| std::fs::write(m.vm_dir(100).join("came.json"), json!({ "site": "s", "identity": "x", "run": "r", "rehearsal": rehearsal }).to_string()).unwrap();
        came(true);
        assert!(says(100).is_none(), "one that is only tried is nobody");
        came(false);
        let had = says(100).unwrap();
        assert_eq!((had.original.as_str(), had.first.as_deref(), had.parts.len()), ("now", Some("x"), 0));
        // It came here with another one from before: that is who it is, also after somebody has seen the list.
        let e = m.entry(100).unwrap();
        m.take_had(&e, Some(Had { first: Some("older".into()), ..had }));
        assert!(e.had_view().is_none(), "there is nothing to show");
        m.forget_had(100).unwrap();
        assert_eq!(says(100).unwrap().first.as_deref(), Some("older"));
    }

    #[test]
    fn a_backup_from_before_this_says_nothing() {
        assert!(in_backup(&json!({ "identity": "a" })).is_none() && in_backup(&json!({ "had": {} })).is_none());
    }
}
