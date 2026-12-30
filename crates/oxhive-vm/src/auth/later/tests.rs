use super::*;
use crate::access::{Given, GroupOfPeople, Over};
use std::path::PathBuf;

#[path = "before.rs"]
mod before;

const SHARE: Permission = Permission::FolderShare;

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("oxhive-later-{}", crate::auth::random_hex(6).unwrap()));
        std::fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    fn file(&self) -> PathBuf {
        self.0.join("access.json")
    }

    fn beside(&self) -> PathBuf {
        self.0.join("access-later.json")
    }

    fn open(&self) -> Table {
        let b = std::fs::read(self.file()).unwrap();
        let mut t = serde_json::from_slice(&b).unwrap();
        add(&mut t, &self.file(), &b);
        t
    }

    /// The version before does something and writes it, as it does it.
    fn before(&self, change: impl FnOnce(&mut before::Table)) {
        let mut t: before::Table = serde_json::from_slice(&std::fs::read(self.file()).unwrap()).unwrap();
        change(&mut t);
        std::fs::write(self.file(), serde_json::to_vec_pretty(&t).unwrap()).unwrap();
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Two roles of one's own, one of them with something new, and a group.
fn table() -> Table {
    let mut t = Table::default();
    t.set_role("night", Some([Permission::VmPower].into())).unwrap();
    t.set_role("media", Some([Permission::VmConsole, SHARE].into())).unwrap();
    t.groups.insert("ops".into(), GroupOfPeople { members: ["ana".to_string()].into(), grants: vec![Given { role: "media".into(), on: Over::All {} }] });
    t
}

fn lost(t: &Table) -> Vec<(&str, Vec<&str>)> {
    t.apart.lost.iter().map(|(r, l)| (r.as_str(), l.iter().map(String::as_str).collect())).collect()
}

#[test]
fn the_version_before_reads_all_but_what_it_does_not_know() {
    let f = Folder::new();
    save(&f.file(), &table()).unwrap();
    assert_eq!(f.open(), table());
    let t: before::Table = serde_json::from_slice(&std::fs::read(f.file()).unwrap()).unwrap();
    assert_eq!(serde_json::to_value(&t.groups).unwrap(), serde_json::to_value(table().groups).unwrap());
    assert_eq!(serde_json::to_value(&t.roles).unwrap(), json!({ "media": ["vm-view", "vm-console", "node-view"], "night": ["vm-view", "vm-power"] }));
    // Looking is not writing: everything is there on coming back.
    assert_eq!(f.open(), table());
    // Every one that the version before does not read is of those that go beside.
    for a in crate::access::CATALOGUE {
        assert_eq!(serde_json::from_value::<before::Permission>(json!(a.permission)).is_err(), a.permission.is_later(), "{:?}", a.permission);
    }
}

#[test]
fn containers_go_beside_and_wait_if_something_else_was_written() {
    let f = Folder::new();
    let volume: VolumeId = ("facts".into(), 7);
    let mut t = Table::default();
    t.tags.insert("web".into(), [100, 1_000_001].into());
    t.volumes.insert("web".into(), [volume].into());
    t.projects.insert("web".into(), serde_json::from_value(json!({ "machines": 1, "cores": null, "memory_mib": null, "disk_gib": null })).unwrap());
    t.set_snapshots("web", 3).unwrap();
    save(&f.file(), &t).unwrap();
    assert_eq!(f.open(), t);
    let old: Table = serde_json::from_slice(&std::fs::read(f.file()).unwrap()).unwrap();
    assert_eq!(old.tags["web"], [100].into(), "the version before does not know what a container is");
    // It writes something, whatever it is: machines stay, and the rest is for a person to accept.
    f.before(|t| drop(t.roles.insert("x".into(), Default::default())));
    let now = f.open();
    assert_eq!(now.tags["web"], [100].into());
    assert!(now.volumes.is_empty() && now.snapshots.is_empty() && now.projects == t.projects);
}

#[test]
fn a_role_made_again_does_not_inherit() {
    let f = Folder::new();
    save(&f.file(), &table()).unwrap();
    // Deleted and made again with the same name and the same permissions.
    f.before(|t| {
        let old = t.roles.remove("media").unwrap();
        t.roles.insert("media".into(), old);
    });
    let mut t = f.open();
    assert!(!t.roles["media"].contains(&SHARE) && t.roles["media"].contains(&Permission::VmConsole));
    assert_eq!((lost(&t), t.groups.len()), (vec![("media", vec!["folder-share"])], 1));
    // It goes on being said after other changes, until a person decides.
    t.set_role("other", Some([Permission::VmPower].into())).unwrap();
    save(&f.file(), &t).unwrap();
    let mut t = f.open();
    assert_eq!(lost(&t).len(), 1);
    let same = t.roles["media"].clone();
    t.set_role("media", Some(same)).unwrap();
    save(&f.file(), &t).unwrap();
    assert!(f.open() == t && lost(&t).is_empty() && !t.roles["media"].contains(&SHARE));
    // One that is gone is not talked about.
    save(&f.file(), &table()).unwrap();
    f.before(|t| drop(t.roles.remove("media")));
    assert!(lost(&f.open()).is_empty());
    // Here neither: deleted and made again, it has only what it is given now.
    save(&f.file(), &table()).unwrap();
    let mut t = f.open();
    t.groups.clear();
    t.set_role("media", None).unwrap();
    save(&f.file(), &t).unwrap();
    t.set_role("media", Some([Permission::VmConsole].into())).unwrap();
    save(&f.file(), &t).unwrap();
    assert!(!f.open().roles["media"].contains(&SHARE));
}

#[test]
fn a_damaged_file_beside_only_takes_its_own() {
    let f = Folder::new();
    save(&f.file(), &table()).unwrap();
    std::fs::write(f.beside(), "{\"given\":").unwrap();
    let mut t = f.open();
    assert!(t.apart.damaged && !t.roles["media"].contains(&SHARE) && t.roles.len() == 2 && t.groups.len() == 1);
    // What it said is kept, and that it was not read is not forgotten by a change of something else.
    t.groups.clear();
    save(&f.file(), &t).unwrap();
    assert_eq!(std::fs::read_to_string(f.0.join("access-later.damaged")).unwrap(), "{\"given\":");
    assert!(f.open().apart.damaged);
    t.set_role("media", Some([SHARE].into())).unwrap();
    save(&f.file(), &t).unwrap();
    assert!(f.open() == t && !t.apart.damaged && t.roles["media"].contains(&SHARE));
}

#[test]
fn a_cut_between_the_two_files_leaves_what_there_was() {
    let f = Folder::new();
    // Nothing new in it: one file, as always.
    let mut t = table();
    t.set_role("media", Some([Permission::VmConsole].into())).unwrap();
    save(&f.file(), &t).unwrap();
    assert!(!f.beside().exists() && std::fs::read(f.file()).unwrap() == serde_json::to_vec_pretty(&t).unwrap());
    for next in [table(), t.clone(), table()] {
        let (before, bytes) = (f.open(), std::fs::read(f.file()).unwrap());
        save(&f.file(), &next).unwrap();
        let after = std::fs::read(f.file()).unwrap();
        std::fs::write(f.file(), bytes).unwrap();
        assert_eq!(f.open(), before);
        std::fs::write(f.file(), after).unwrap();
        assert_eq!(f.open(), next);
    }
}

#[test]
fn what_a_later_version_wrote_waits_for_it() {
    let f = Folder::new();
    save(&f.file(), &table()).unwrap();
    std::fs::write(f.beside(), std::fs::read_to_string(f.beside()).unwrap().replace("folder-share", "time-travel")).unwrap();
    let mut t = f.open();
    assert!(!t.roles["media"].contains(&SHARE) && lost(&t).is_empty());
    t.set_role("other", Some([Permission::VmPower].into())).unwrap();
    save(&f.file(), &t).unwrap();
    assert!(f.open() == t && std::fs::read_to_string(f.beside()).unwrap().contains("time-travel"));
    assert_eq!(in_words(&unknown_to(&t, &[])), json!([{ "role": "media", "permissions": ["time-travel, which this version does not know"] }]));
    // Whoever changes the role did not see it.
    t.set_role("media", Some([Permission::VmConsole].into())).unwrap();
    assert!(unknown_to(&t, &[]).is_empty());
}

#[test]
fn it_is_known_what_each_version_would_not_give() {
    let t = table();
    let words = |l: &[&str]| l.iter().map(|w| w.to_string()).collect::<Vec<_>>();
    for old in [words(&[]), words(&["name", "cores"]), words(&["permission=vm-view"])] {
        assert_eq!(in_words(&unknown_to(&t, &old)), json!([{ "role": "media", "permissions": ["Share folders of the node with machines"] }]));
    }
    let now: Vec<String> = crate::manager::unread::understood().into_iter().collect();
    assert!(unknown_to(&t, &now).is_empty());
}
