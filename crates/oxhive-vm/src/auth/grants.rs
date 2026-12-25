//! What is given besides the access of each user: how it is kept, changed and looked at.

use super::*;
use crate::access::{self, Given, GroupOfPeople, Permission, Tagged, What};
use crate::projects::ProjectLimits;
use serde::Deserialize;
use std::io::ErrorKind;

/// A change of who may do what. Exactly one of `role`, `group`, `person` and `project`.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    #[serde(default)]
    pub role: Option<RoleChange>,
    #[serde(default)]
    pub group: Option<GroupChange>,
    #[serde(default)]
    pub person: Option<PersonChange>,
    #[serde(default)]
    pub project: Option<ProjectChange>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectChange {
    pub tag: String,
    /// Null to take them away.
    #[serde(deserialize_with = "Option::deserialize")]
    pub limits: Option<ProjectLimits>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoleChange {
    pub name: String,
    /// Null to delete it.
    #[serde(deserialize_with = "Option::deserialize")]
    pub permissions: Option<BTreeSet<Permission>>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupChange {
    pub name: String,
    /// Null to delete it.
    #[serde(deserialize_with = "Option::deserialize")]
    pub to: Option<GroupOfPeople>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PersonChange {
    pub name: String,
    /// The access of the user itself, only to look at what would change: it is saved with the user.
    #[serde(default)]
    pub access: Option<Access>,
    /// Null for the ones there are.
    #[serde(default)]
    pub grants: Option<Vec<Given>>,
}

/// A damaged file gives nothing and is left as it is, so that it can be repaired. The users
/// themselves, and the last administrator, are in another one.
pub(super) fn load(file: &Path, users: &Users) -> Option<Table> {
    let read = match std::fs::read(file) {
        Ok(b) => serde_json::from_slice::<Table>(&b).map_err(|e| e.to_string()).map(|mut t| {
            later::add(&mut t, file, &b);
            t
        }),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Table::default()),
        Err(e) => Err(e.to_string()),
    };
    match read {
        Ok(mut t) => {
            let gone: Vec<_> = t.people.keys().chain(t.groups.values().flat_map(|g| &g.members)).filter(|n| !users.contains_key(*n)).cloned().collect();
            gone.iter().for_each(|n| t.forget_person(n));
            Some(t)
        }
        Err(e) => {
            eprintln!("Warning: groups, roles of your own and what they give do not count, because {} cannot be read: {e}", file.display());
            None
        }
    }
}

/// Two looks at the same give the same.
fn revision(table: &Table, users: &Users) -> Result<String> {
    let access: Vec<_> = users.iter().map(|(n, u)| (n, &u.access, u.disabled)).collect();
    Ok(digest(&serde_json::to_string(&(table, access))?)[..16].into())
}

impl State {
    pub(super) fn rights(&self, name: &str, u: &User) -> Rights {
        self.table.as_ref().map_or_else(|| Rights::from(&u.access), |t| t.rights(name, &u.access))
    }

    /// Either the change is on disk or it did not happen.
    pub(super) fn edit_table<T>(&mut self, file: &Path, f: impl FnOnce(&mut Table, &Users) -> Result<T>) -> Result<T> {
        let mut next = self.table.clone().ok_or_else(|| Error::conflict("access.json, with the groups and roles, is damaged: repair it or bring it back from a copy, and restart"))?;
        let out = f(&mut next, &self.users)?;
        if Some(&next) != self.table.as_ref() {
            later::save(file, &next)?;
            self.table = Some(next);
            self.devices.changed.notify_one();
        }
        Ok(out)
    }

    /// Before the name can be of somebody else. With a damaged file nothing is given to anybody.
    pub(super) fn forget_person(&mut self, file: &Path, name: &str) -> Result<()> {
        if !self.table.as_ref().is_some_and(|t| t.names_person(name)) {
            return Ok(());
        }
        self.edit_table(file, |t, _| {
            t.forget_person(name);
            Ok(())
        })
    }
}

impl Change {
    fn apply(self, table: &mut Table, users: &mut Users, tagged: &Tagged) -> Result<()> {
        match (self.role, self.group, self.person, self.project) {
            (Some(r), None, None, None) => table.set_role(&r.name, r.permissions)?,
            (None, Some(g), None, None) => table.set_group(&g.name, g.to, users)?,
            (None, None, None, Some(p)) => table.set_project(&p.tag, p.limits)?,
            (None, None, Some(p), None) => {
                if let Some(access) = p.access {
                    user(users, &p.name)?.access = access;
                }
                if let Some(grants) = p.grants {
                    table.set_person(&p.name, grants, users)?;
                }
            }
            _ => return Err(Error::bad("Say one change: of a role, of a group, of a person or of a project")),
        }
        table.settle_tags(tagged);
        Ok(())
    }
}

impl Auth {
    /// What there is, for whoever decides it. `tagged` are the machines with each tag now.
    pub fn grants(&self, tagged: &Tagged) -> Result<Value> {
        let s = self.state();
        let Some(t) = &s.table else { return Ok(json!({ "damaged": true })) };
        let tags = t.tags.iter().map(|(tag, l)| json!({ "tag": tag, "machines": l, "waiting": tagged.get(tag).map(|now| now - l).unwrap_or_default() }));
        Ok(json!({
            "damaged": false, "lost": later::in_words(&t.apart.lost), "lost_unread": t.apart.damaged, "roles": t.roles_view(), "groups": t.groups, "people": t.people, "projects": t.projects, "tags": tags.collect::<Vec<_>>(),
            "permissions": access::CATALOGUE.iter().map(|a| json!({ "id": a.permission, "of": a.of, "text": a.text, "least": a.least })).collect::<Vec<_>>(),
        }))
    }

    /// The roles that would give less in a version that understands these words, and what.
    pub fn unknown_to(&self, words: &[String]) -> Value {
        self.state().table.as_ref().map(|t| later::in_words(&later::unknown_to(t, words))).unwrap_or_else(|| json!([]))
    }

    /// Who gains and who loses what. Nothing changes.
    pub fn preview(&self, change: Change, tagged: &Tagged, machines: &[u32]) -> Result<Value> {
        let (users, table) = {
            let s = self.state();
            (s.users.clone(), s.table.clone())
        };
        let table = table.ok_or_else(|| Error::conflict("access.json is damaged"))?;
        let (mut new_users, mut new) = (users.clone(), table.clone());
        change.apply(&mut new, &mut new_users, tagged)?;
        let begins: Vec<_> = new.tags.iter().filter(|(t, _)| !table.tags.contains_key(*t)).map(|(t, l)| json!({ "tag": t, "machines": l })).collect();
        Ok(json!({ "people": access::preview((&users, &table), (&new_users, &new), machines), "tags": begins, "seen": revision(&new, &new_users)? }))
    }

    /// With `seen`, only if it still does what the preview said.
    pub fn change_grants(&self, change: Change, tagged: &Tagged, seen: Option<&str>) -> Result<()> {
        let mut s = self.state();
        s.edit_table(&self.table_file, |t, users| {
            let mut same = users.clone();
            change.apply(t, &mut same, tagged)?;
            match seen {
                Some(seen) if revision(t, &same)? != seen => Err(Error::conflict("Something changed since you looked at what this does: look again")),
                _ => Ok(()),
            }
        })
    }

    /// The limits of each project and the machines that count for it.
    pub fn projects(&self) -> BTreeMap<String, (ProjectLimits, BTreeSet<u32>)> {
        let s = self.state();
        let Some(t) = &s.table else { return BTreeMap::new() };
        t.projects.iter().map(|(tag, l)| (tag.clone(), (l.clone(), t.tags.get(tag).cloned().unwrap_or_default()))).collect()
    }

    /// What changes the size of a project does it with this held.
    pub fn project_turn(&self, tag: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.turns.lock().unwrap().entry(tag.into()).or_default().clone()
    }

    /// Accepts machines that have a tag that gives access.
    pub fn accept_tag(&self, tag: &str, machines: &BTreeSet<u32>, tagged: &Tagged) -> Result<()> {
        if let Some(id) = machines.iter().find(|id| !tagged.get(tag).is_some_and(|l| l.contains(id))) {
            return Err(Error::bad(format!("Machine {id} does not have that tag")));
        }
        self.state().edit_table(&self.table_file, |t, _| {
            t.tags.get_mut(tag).ok_or_else(|| Error::not_found("That tag gives access to nobody"))?.extend(machines);
            Ok(())
        })
    }

    /// Before a machine loses its other tags: whoever had it by one of them stops having it.
    pub fn untag(&self, vm: u32, left: &[String]) -> Result<()> {
        let mut s = self.state();
        if s.table.is_none() {
            return Ok(());
        }
        s.edit_table(&self.table_file, |t, _| {
            t.untag(vm, left);
            Ok(())
        })
    }

    /// After somebody who gives access put these tags on a machine.
    pub fn accept(&self, vm: u32, tags: &[String]) -> Result<()> {
        let mut s = self.state();
        if tags.is_empty() || s.table.is_none() {
            return Ok(());
        }
        s.edit_table(&self.table_file, |t, _| {
            t.accept(vm, tags);
            Ok(())
        })
    }

    /// When starting: what a machine lost while nobody looked is not given.
    pub fn settle_tags(&self, now: &BTreeMap<u32, Vec<String>>) -> Result<()> {
        let mut s = self.state();
        if s.table.is_none() {
            return Ok(());
        }
        s.edit_table(&self.table_file, |t, _| {
            let known: BTreeSet<u32> = t.tags.values().flatten().copied().collect();
            // One that could not be read may still have them.
            for id in known {
                if let Some(tags) = now.get(&id) {
                    t.untag(id, tags);
                }
            }
            Ok(())
        })
    }

    /// Everything about one person over one thing, with the reasons.
    pub fn explain(&self, name: &str, what: What) -> Result<Value> {
        let s = self.state();
        let u = s.users.get(name).ok_or_else(|| Error::not_found("That user does not exist"))?;
        let (rights, none) = (s.rights(name, u), Table::default());
        Ok(json!({
            "user": name, "disabled": u.disabled, "rules": rights.rules(),
            "permissions": access::explain(s.table.as_ref().unwrap_or(&none), &rights, what),
        }))
    }
}
