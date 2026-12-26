//! What came after the first format of `access.json`, in a file beside it: newer permissions of the roles, and
//! the containers and volumes accepted for each tag.
//!
//! A version that does not know one would not read `access.json` at all, and going back to it would leave
//! everybody without their groups. It does not look at this file, so there each role only gives less, and a
//! container is not reached by a tag.
//! What is here is for one exact `access.json`: if anybody else wrote it, a role that is in both could have
//! been deleted and made again, so nothing of this is given and it is said. Containers and volumes are then
//! waiting to be accepted, as when somebody else puts the tag.

use super::{digest, random};
use crate::access::{Permission, Table, VolumeId};
use crate::manager::write_atomic;
use anyhow::Result;
use oxhive_box::proto::is_box;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::io::ErrorKind;
use std::path::Path;

type Words = BTreeMap<String, BTreeSet<String>>;

#[derive(Default, Serialize, Deserialize)]
struct Beside {
    /// The last one that was written, and the one before in case that `access.json` did not get to change.
    given: Vec<For>,
    #[serde(default)]
    lost: Words,
    #[serde(default)]
    damaged: bool,
}

#[derive(Default, Serialize, Deserialize)]
struct For {
    /// The digest of its `access.json`.
    of: String,
    roles: Words,
    /// Accepted for each tag.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    boxes: BTreeMap<String, BTreeSet<u32>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    volumes: BTreeMap<String, BTreeSet<VolumeId>>,
    /// Of each container of a project.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    snapshots: BTreeMap<String, u32>,
}

fn known(word: &str) -> Option<Permission> {
    serde_json::from_value(json!(word)).ok()
}

fn seal(bytes: &[u8]) -> String {
    digest(&String::from_utf8_lossy(bytes))
}

fn read(file: &Path) -> Result<Option<Beside>> {
    match std::fs::read(file) {
        Ok(b) => Ok(Some(serde_json::from_slice(&b)?)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// To the roles that were read from `bytes`, the content of `file`.
pub(super) fn add(table: &mut Table, file: &Path, bytes: &[u8]) {
    let path = file.with_file_name("access-later.json");
    let beside = match read(&path) {
        Ok(None) => return,
        Ok(Some(b)) => b,
        Err(e) => {
            eprintln!("Warning: the newer permissions of the roles are given to nobody, because {} cannot be read: {e}", path.display());
            table.apart.damaged = true;
            return;
        }
    };
    (table.apart.lost, table.apart.damaged) = (beside.lost, beside.damaged);
    let of = seal(bytes);
    if let Some(g) = beside.given.iter().find(|g| g.of == of) {
        for (role, words) in &g.roles {
            let Some(has) = table.roles.get_mut(role) else { continue };
            for w in words {
                match known(w) {
                    Some(p) => drop(has.insert(p)),
                    None => drop(table.apart.unknown.entry(role.clone()).or_default().insert(w.clone())),
                }
            }
        }
        for (tag, l) in &g.boxes {
            if let Some(has) = table.tags.get_mut(tag) {
                has.extend(l.iter().filter(|id| is_box(**id)));
            }
        }
        table.volumes = g.volumes.iter().filter(|(t, l)| table.tags.contains_key(*t) && !l.is_empty()).map(|(t, l)| (t.clone(), l.clone())).collect();
        table.snapshots = g.snapshots.iter().filter(|(t, _)| table.projects.contains_key(*t)).map(|(t, n)| (t.clone(), *n)).collect();
    } else if let Some(g) = beside.given.into_iter().next() {
        if !g.boxes.is_empty() || !g.volumes.is_empty() || !g.snapshots.is_empty() {
            eprintln!("Warning: the containers and volumes have to be accepted again for their tags, and the snapshots of each project are the usual ones: {} was changed without {}", file.display(), path.display());
        }
        for (role, words) in g.roles {
            table.apart.lost.entry(role).or_default().extend(words);
        }
    }
    table.apart.lost.retain(|r, _| table.roles.contains_key(r));
    for (role, words) in &table.apart.lost {
        eprintln!("Warning: the role {role} no longer gives {}: {} was changed without {}", words.iter().cloned().collect::<Vec<_>>().join(", "), file.display(), path.display());
    }
}

/// The table in its two files. A cut between them leaves what there was.
pub(super) fn save(file: &Path, table: &Table) -> Result<()> {
    let (mut first, mut roles) = (table.clone(), table.apart.unknown.clone());
    for (name, has) in &mut first.roles {
        let later = has.iter().filter(|p| p.is_later()).map(|p| p.word());
        roles.entry(name.clone()).or_default().extend(later);
        has.retain(|p| !p.is_later());
    }
    roles.retain(|name, words| !words.is_empty() && first.roles.contains_key(name));
    let mut boxes: BTreeMap<String, BTreeSet<u32>> = BTreeMap::new();
    for (tag, l) in &mut first.tags {
        let of: BTreeSet<u32> = l.iter().copied().filter(|id| is_box(*id)).collect();
        if !of.is_empty() {
            l.retain(|id| !is_box(*id));
            boxes.insert(tag.clone(), of);
        }
    }
    let mut bytes = serde_json::to_vec_pretty(&first)?;
    let path = file.with_file_name("access-later.json");
    let before = read(&path);
    if !roles.is_empty() || !boxes.is_empty() || !table.volumes.is_empty() || !table.snapshots.is_empty() || table.apart != Default::default() || !matches!(before, Ok(None)) {
        // No other program writes the same again. JSON does not mind spaces at the end.
        bytes.push(b'\n');
        bytes.extend(random(16)?.iter().flat_map(|b| (0..8).map(move |i| if b >> i & 1 == 1 { b'\t' } else { b' ' })));
        let mut given = vec![For { of: seal(&bytes), roles, boxes, volumes: table.volumes.clone(), snapshots: table.snapshots.clone() }];
        if before.is_err() {
            // Somebody may still find out what it said.
            std::fs::rename(&path, path.with_extension("damaged"))?;
        }
        if let Ok(now) = std::fs::read(file) {
            let of = seal(&now);
            let old = before.ok().flatten().and_then(|b| b.given.into_iter().find(|g| g.of == of));
            given.push(old.unwrap_or(For { of, ..For::default() }));
        }
        write_atomic(&path, &serde_json::to_vec_pretty(&Beside { given, lost: table.apart.lost.clone(), damaged: table.apart.damaged })?)?;
    }
    write_atomic(file, &bytes)
}

/// What each role gives that a version with these words does not know. One that says nothing of permissions knows the first ones.
pub(super) fn unknown_to(table: &Table, words: &[String]) -> Words {
    let says = |w: &str| words.iter().any(|x| x.strip_prefix("permission=") == Some(w));
    let mut out = table.apart.unknown.clone();
    for (name, has) in &table.roles {
        out.entry(name.clone()).or_default().extend(has.iter().filter(|p| p.is_later()).map(|p| p.word()));
    }
    out.values_mut().for_each(|l| l.retain(|w| !says(w)));
    out.retain(|_, l| !l.is_empty());
    out
}

/// For a person.
pub(super) fn in_words(roles: &Words) -> Value {
    let text = |w: &String| known(w).map_or_else(|| format!("{w}, which this version does not know"), |p| p.about().text.into());
    json!(roles.iter().map(|(r, l)| json!({ "role": r, "permissions": l.iter().map(text).collect::<Vec<String>>() })).collect::<Vec<_>>())
}

#[cfg(test)]
mod tests;
