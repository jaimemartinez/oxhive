//! What is declared, as it is kept on disk.
//!
//! A version of Oxhive refuses a file with a field that it does not know, because what it does not
//! know could be who may talk to whom. So whatever is new is kept in a file of its own, and
//! `applied.json` and `change.json` stay as the versions of before know them: if one of those comes
//! back, the node has all its networks and its filter, and only what is new stops meanwhile.
//!
//! Both files are written for one change, and `applied.json` is the one that decides. The other says
//! of which `applied.json` each part of it is, and keeps the one of before, so with a cut between the
//! two the old one still has its own.

use crate::engine::{Engine, now, read_json, write_atomic, write_whole};
use crate::error::{Error, Result};
use crate::model::{Broken, Desired, Exit, FRONT, Front, Kind, fnv};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Last declaration applied (and confirmed, if that was needed).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(from = "Disk", into = "Disk")]
pub struct Saved {
    pub desired: Desired,
    pub accept_risk: bool,
}

/// The first two are what the versions of before know. What else there is here, they pass over.
#[derive(Clone, Serialize, Deserialize)]
struct Disk {
    desired: Desired,
    accept_risk: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    fronts: Vec<Row>,
    /// `Port::limit`, by the interface of its card. Whoever says which cards there are says it again, so a version
    /// that loses it costs nothing more than the time until then.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    limits: BTreeMap<String, u32>,
    /// The rules for what leaves. A version that does not know them goes on as if nobody had written them, which
    /// is also what it says.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    exits: Vec<Exit>,
    /// Those of each network between nodes.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    shared_exits: BTreeMap<String, Vec<Exit>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Row {
    network: String,
    front: Value,
    /// Why it is not given. It stays so until somebody changes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    why: Option<String>,
    /// Another version wrote it, so it is looked at again each time.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    newer: bool,
}

#[derive(Serialize, Deserialize)]
struct Part {
    /// The `applied.json` that it goes with.
    of: String,
    fronts: Vec<Row>,
}

#[derive(Serialize, Deserialize)]
struct Parts {
    now: Part,
    before: Option<Part>,
}

impl From<Saved> for Disk {
    fn from(s: Saved) -> Self {
        let (mut desired, mut fronts) = (s.desired, vec![]);
        for n in &mut desired.networks {
            fronts.extend(std::mem::take(&mut n.fronts).into_iter().map(|f| Row { network: n.name.clone(), front: serde_json::to_value(f).expect("only text and numbers"), why: None, newer: false }));
        }
        fronts.extend(std::mem::take(&mut desired.broken).into_iter().map(|b| Row { network: b.network, front: b.front, why: Some(b.why), newer: b.newer }));
        let limits = desired.ports.iter_mut().filter_map(|p| Some((p.tap(), p.limit.take()?))).collect();
        let exits = std::mem::take(&mut desired.exits);
        let mut shared_exits = BTreeMap::new();
        for n in &mut desired.networks {
            if let Kind::Shared(s) = &mut n.kind
                && !s.exits.is_empty()
            {
                shared_exits.insert(n.name.clone(), std::mem::take(&mut s.exits));
            }
        }
        Self { desired, accept_risk: s.accept_risk, fronts, limits, exits, shared_exits }
    }
}

impl From<Disk> for Saved {
    fn from(d: Disk) -> Self {
        let mut desired = d.desired;
        for p in &mut desired.ports {
            p.limit = p.limit.or_else(|| d.limits.get(&p.tap()).copied());
        }
        desired.exits.extend(d.exits);
        let mut shared_exits = d.shared_exits;
        for n in &mut desired.networks {
            if let Kind::Shared(s) = &mut n.kind {
                s.exits.extend(shared_exits.remove(&n.name).unwrap_or_default());
            }
        }
        put(&mut desired, d.fronts, false);
        Self { desired, accept_risk: d.accept_risk }
    }
}

fn problems(d: &Desired) -> Vec<String> {
    match d.validate() {
        Ok(()) => vec![],
        Err(Error::Invalid(e)) => e,
        Err(e) => vec![e.to_string()],
    }
}

/// Each one in its network. With `look`, only if it still fits: another version may have changed
/// what it stands on.
fn put(d: &mut Desired, rows: Vec<Row>, look: bool) {
    let mut known = None;
    for r in rows {
        let broken = |why: String, newer| Broken { network: r.network.clone(), front: r.front.clone(), why, newer };
        if let Some(why) = r.why.as_ref().filter(|_| !r.newer) {
            d.broken.push(broken(why.clone(), false));
            continue;
        }
        let front: Front = match serde_json::from_value(r.front.clone()) {
            Ok(f) => f,
            Err(e) => {
                d.broken.push(broken(format!("Another version of Oxhive wrote it, with something that this one does not know: {}", e.to_string().split(", expected").next().unwrap_or_default().replace('`', "")), true));
                continue;
            }
        };
        if (look || r.newer) && known.is_none() {
            known = Some(problems(d));
        }
        let Some(i) = d.networks.iter().position(|n| n.name == r.network) else {
            d.broken.push(broken(format!("Its network, {}, does not exist any more", r.network), false));
            continue;
        };
        if d.networks[i].fronts.contains(&front) {
            continue;
        }
        d.networks[i].fronts.push(front);
        if look || r.newer {
            let new: Vec<_> = problems(d).into_iter().filter(|p| !known.iter().flatten().any(|k| k == p)).collect();
            if !new.is_empty() {
                d.networks[i].fronts.pop();
                d.broken.push(broken(new.join(". "), false));
            }
        }
    }
}

fn sum(text: &[u8]) -> String {
    format!("{:016x}", fnv(&[&String::from_utf8_lossy(text)]))
}

fn read(path: &Path) -> Result<Option<Vec<u8>>> {
    match std::fs::read(path) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// The cards of the services are apart too: the versions of before do not know what they are.
pub(crate) fn write_journal(path: &Path, j: &impl Serialize) -> Result<()> {
    let mut v = serde_json::to_value(j)?;
    let mut apart = serde_json::Map::new();
    if let Some(links) = v["previous"]["links"].as_object_mut() {
        let names: Vec<_> = links.keys().filter(|n| n.starts_with(FRONT)).cloned().collect();
        apart.extend(names.into_iter().filter_map(|n| links.remove_entry(&n)));
    }
    if !apart.is_empty() {
        v["front_links"] = apart.into();
    }
    write_atomic(path, &v)
}

pub(crate) fn read_journal<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    let Some(mut v) = read_json::<Value>(path)? else { return Ok(None) };
    if let Some(Value::Object(apart)) = v.as_object_mut().and_then(|o| o.remove("front_links"))
        && let Some(links) = v["previous"]["links"].as_object_mut()
    {
        links.extend(apart);
    }
    serde_json::from_value(v).map(Some).map_err(|e| Error::internal(format!("{} is damaged: {e}", path.display())))
}

impl<H> Engine<H> {
    pub(crate) fn saved(&self) -> PathBuf {
        self.dir.join("applied.json")
    }

    fn fronts_file(&self) -> PathBuf {
        self.dir.join("fronts.json")
    }

    pub fn current(&self) -> Result<Option<Saved>> {
        loop {
            let Some(text) = read(&self.saved())? else { return Ok(None) };
            let disk: Disk = serde_json::from_slice(&text).map_err(|e| Error::internal(format!("{} is damaged: {e}", self.saved().display())))?;
            let mut s = Saved::from(disk);
            let Parts { now, before } = match read_json::<Parts>(&self.fronts_file()) {
                Ok(None) => return Ok(Some(s)),
                Ok(Some(p)) => p,
                Err(e) => {
                    // The networks do not wait for this.
                    s.desired.broken.push(Broken { network: String::new(), front: serde_json::json!({ "name": "fronts.json" }), why: format!("The services of this node cannot be read, so none is given. {e}"), newer: false });
                    return Ok(Some(s));
                }
            };
            let of = sum(&text);
            match before {
                _ if now.of == of => put(&mut s.desired, now.fronts, false),
                Some(b) if b.of == of => put(&mut s.desired, b.fronts, false),
                // Between one and the other somebody wrote both.
                _ if read(&self.saved())?.as_ref() != Some(&text) => continue,
                // Only a version that does not know of this file leaves them so.
                _ => put(&mut s.desired, now.fronts, true),
            }
            return Ok(Some(s));
        }
    }

    /// With the lock.
    pub(crate) fn save(&self, s: &Saved) -> Result<()> {
        let mut disk = Disk::from(s.clone());
        let fronts = std::mem::take(&mut disk.fronts);
        let text = serde_json::to_vec_pretty(&disk)?;
        let file = self.fronts_file();
        if fronts.is_empty() && !file.exists() {
            return write_whole(&self.saved(), &text);
        }
        // What nobody could read may still be of use to somebody.
        if read_json::<Parts>(&file).is_err() {
            std::fs::rename(&file, self.dir.join(format!("fronts.json.damaged-{}", now())))?;
        }
        let before = match (read(&self.saved())?, self.current()) {
            (Some(b), Ok(Some(old))) => Some(Part { of: sum(&b), fronts: Disk::from(old).fronts }),
            _ => None,
        };
        let none = fronts.is_empty();
        write_atomic(&file, &Parts { now: Part { of: sum(&text), fronts }, before })?;
        write_whole(&self.saved(), &text)?;
        if none {
            std::fs::remove_file(&file)?;
        }
        Ok(())
    }
}
