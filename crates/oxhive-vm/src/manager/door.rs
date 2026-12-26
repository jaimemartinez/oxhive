//! The one place where the settings of a machine or a container come in.
//!
//! Every way to make or change one ends in the functions of the manager that ask here, so a new route has
//! nothing to remember. Who asks goes with the task (`Tasks::spawn`). What the node does by itself, or was
//! accepted by the node that a machine comes from, has nobody asking, and passes.

use crate::access::{Permission::{self, *}, What};
use crate::containers::check_reach;
use crate::error::{Error, Result};
use crate::audit::{note, noted};
use crate::model::{Network, Settings, Vm};
use crate::networks::check_protection;
use crate::users_api::{asking, check_networks, check_resources, network_of};
use oxhive_box::proto::{Ask, BoxNetwork, Settings as BoxSettings};

/// What whoever asks may put in a machine: all of it is new without `before`, and otherwise what there
/// was may be kept.
pub(crate) fn settings(before: Option<&Settings>, after: &mut Settings) -> Result<()> {
    if asking().is_none() {
        return Ok(());
    }
    check_protection(before, after)?;
    check_networks(before.as_slice(), after)?;
    if before.is_none() && after.folders.is_some() {
        return Err(Error::bad("Create the machine first, and then give it folders of the node"));
    }
    check_resources(before.and_then(|b| b.resources), after)
}

/// Whether they may make machines anywhere on the node, which includes using all of it.
fn makes_anywhere() -> bool {
    asking().is_none_or(|me| [VmCreate, VmClone, VmRestore].iter().any(|p| me.access.may(*p, What::Node)))
}

/// One made from another, from a backup or from an image. For whoever may not configure the whole node,
/// its cards come protected: what an administrator allowed was for the other one.
pub(super) fn whole_machine(made: &mut Vm) -> Result<()> {
    if asking().is_none_or(|me| me.access.may(VmConfigure, What::Node)) {
        return Ok(());
    }
    let mut less = false;
    for c in made.settings.networks.iter_mut().chain(made.isolated.iter_mut().flatten()) {
        if let Network::Named { addresses, any_address, dhcp_server, .. } = &mut c.network {
            less |= !addresses.is_empty() || *any_address || *dhcp_server;
            addresses.clear();
            (*any_address, *dhcp_server) = (false, false);
        }
    }
    if less {
        note(PROTECTED, true);
    }
    // Whoever makes them anywhere may use all of its networks.
    if makes_anywhere() { Ok(()) } else { settings(None, &mut made.settings) }
}

/// The same for a container from a backup. A copy of one never has a fixed address.
pub(super) fn whole_box(made: &mut BoxSettings) {
    if asking().is_none_or(|me| me.access.may(VmConfigure, What::Node)) {
        return;
    }
    for n in &mut made.networks {
        if let BoxNetwork::Named { address: a @ Some(_), .. } = n {
            *a = None;
            note(PROTECTED, true);
        }
    }
}

/// Something that a machine had at a moment to which it may return, and does not have now.
pub(super) struct Brought {
    pub what: String,
    /// What whoever asks lacks to give it today.
    pub lacks: Option<String>,
}

/// Returning to the memory of a machine brings its settings too. What was taken away since comes back only with
/// whoever could give it today: nobody else gets it by having a snapshot of before.
pub(super) fn brought(id: u32, now: &Settings, then: &Settings) -> Vec<Brought> {
    let me = asking();
    let mut all = vec![];
    let mut has = |what: String, needs: &[(Permission, What)]| {
        let no = needs.iter().find(|(p, over)| me.as_ref().is_some_and(|me| !me.access.may(*p, *over)));
        all.push(Brought { what, lacks: no.map(|(p, over)| {
            let place = match over { What::Machine(_) => "it".into(), What::Network(n) => format!("the network {n}"), _ => "the whole node".into() };
            format!("\u{201c}{}\u{201d} over {place}", p.about().text)
        }) });
    };
    let own = (VmConfigure, What::Machine(id));
    let mut left: Vec<_> = now.networks.iter().map(|c| &c.network).collect();
    for n in then.networks.iter().map(|c| &c.network) {
        if let Some(i) = left.iter().position(|l| *l == n) {
            left.remove(i);
            continue;
        }
        let mut needs = vec![own, (NetworkUse, network_of(n))];
        let what = match n {
            Network::User { forwards } if !forwards.is_empty() => format!("a card in NAT with ports of the node: {}", forwards.iter().map(|f| f.host.to_string()).collect::<Vec<_>>().join(", ")),
            Network::Named { addresses, any_address, dhcp_server, .. } if !addresses.is_empty() || *any_address || *dhcp_server => {
                needs.insert(0, (VmConfigure, What::Node));
                let how = [(!addresses.is_empty(), "with fixed addresses"), (*any_address, "without protection against false addresses"), (*dhcp_server, "without protection against other DHCP servers")];
                format!("a card in {} {}", n.describe(), how.iter().filter(|h| h.0).map(|h| h.1).collect::<Vec<_>>().join(" and "))
            }
            _ => format!("a card in {}", n.describe()),
        };
        has(what, &needs);
    }
    if let Some(iso) = then.iso.as_ref().filter(|i| now.iso.as_ref() != Some(i)) {
        has(format!("the disc {iso}"), &[own]);
    }
    for f in then.folders.iter().flatten() {
        if !now.folders.iter().flatten().any(|n| n.name == f.name && (n.write || !f.write)) {
            has(format!("the folder {} of the node{}", f.name, if f.write { ", to write in it" } else { "" }), &[(FolderShare, What::Node)]);
        }
    }
    if then.cores > now.cores {
        has(format!("{} processors instead of {}", then.cores, now.cores), &[own]);
    }
    if then.memory_mib > now.memory_mib {
        has(format!("{} MiB of memory instead of {}", then.memory_mib, now.memory_mib), &[own]);
    }
    if then.screen != now.screen {
        has("the screen and sound that it had".into(), &[own]);
    }
    all
}

/// Why whoever asks may not bring it back.
pub(super) fn not_theirs(all: &[Brought]) -> Vec<String> {
    all.iter().filter_map(|b| Some(format!("It would have again {}, which was taken away since. Somebody with {} may do it", b.what, b.lacks.as_ref()?))).collect()
}

const PROTECTED: &str = "protected";

/// What the task that made one says, besides its number in the record.
pub(crate) fn made(id: u32) -> Option<String> {
    note("new", id);
    protected()
}

pub(crate) fn protected() -> Option<String> {
    noted(PROTECTED).then(|| "Its network cards come protected and without fixed addresses: somebody who may configure the whole node can change that".into())
}

pub(super) fn container(ask: &Ask, now: impl Fn(u32) -> Option<BoxSettings>) -> Result<()> {
    let Some(me) = asking() else { return Ok(()) };
    let need = |p: Permission, what: What| {
        if me.access.may(p, what) {
            return Ok(());
        }
        Err(Error { status: axum::http::StatusCode::FORBIDDEN, message: format!("Your role does not allow this: it needs \u{201c}{}\u{201d}", p.about().text) })
    };
    let over = |p, id: &u32| need(p, What::Machine(*id));
    // Every order by its name and never the rest of them together: a new one does not compile until somebody decides who may give it.
    match ask {
        // What the node asks for itself in the middle of anything. Whoever asked is told nothing of it.
        Ask::Given { .. } | Ask::List {} | Ask::Use {} => Ok(()),
        Ask::Status {} | Ask::Images {} | Ask::Volumes {} => need(NodeView, What::Node),
        Ask::Look { id } => over(VmView, id),
        Ask::Create { settings, .. } => need(VmCreate, What::Node).and_then(|()| check_reach(None, settings)),
        Ask::Update { id, settings } => over(VmConfigure, id).and_then(|()| check_reach(now(*id).as_ref(), settings)),
        Ask::Delete { id } => over(VmDelete, id),
        Ask::Start { id, .. } | Ask::Stop { id, .. } => over(VmPower, id),
        Ask::Logs { id, .. } => over(VmConsole, id),
        Ask::TermOpen { id, .. } | Ask::TermRead { id, .. } | Ask::TermWrite { id, .. } | Ask::TermSize { id, .. } | Ask::TermClose { id, .. } => over(VmTerminal, id),
        Ask::Systems {} | Ask::Pull { .. } | Ask::PullCancel {} | Ask::ImageDelete { .. } => need(ImagesManage, What::Node),
        Ask::VolumeCreate { .. } | Ask::VolumeGrow { .. } | Ask::VolumeDelete { .. } => need(StorageManage, What::Node),
        Ask::Snapshot { id, .. } | Ask::SnapshotDelete { id, .. } | Ask::Rollback { id, .. } => over(VmSnapshot, id),
        Ask::Copy { .. } => need(VmClone, What::Node),
        Ask::BackupBegin { id } | Ask::BackupDisk { id, .. } | Ask::BackupEnd { id } => over(VmBackup, id),
        Ask::RestoreBegin { .. } | Ask::RestoreDisk { .. } | Ask::RestoreEnd { .. } => need(VmRestore, What::Node),
    }
}

#[cfg(test)]
mod tests {
    use super::super::backup::tests::Lab;
    use super::super::template::NewClone;
    use super::super::Manager;
    use super::*;
    use crate::users::{Access, Role};
    use crate::auth::Identity;
    use crate::tasks::{State, Tasks};
    use crate::users_api::as_whoever;
    use serde_json::{Value, json};
    use std::sync::Arc;

    /// Machine 100 is theirs, and any network, but not the node.
    fn ana() -> Option<Arc<Identity>> {
        let access = Access { role: Role::Administrator, vms: Some([100].into()) };
        Some(Arc::new(Identity { user: "ana".into(), access: access.into(), session: Some("s".into()), token: None }))
    }

    fn with(networks: Value) -> Settings {
        serde_json::from_value(json!({ "name": "new", "cores": 1, "memory_mib": 64, "networks": networks })).unwrap()
    }

    fn cards() -> [Value; 3] {
        [json!({ "addresses": ["192.0.2.9"] }), json!({ "any_address": true }), json!({ "dhcp_server": true })].map(|mut c| {
            c["mode"] = "named".into();
            c["network"] = "lan".into();
            json!([c])
        })
    }

    fn refused<T: std::fmt::Debug>(r: Result<T>) {
        assert_eq!(r.unwrap_err().status, 403);
    }

    /// Without any route in between, so it does not depend on one of them remembering it.
    #[tokio::test(flavor = "multi_thread")]
    async fn no_way_in_takes_a_card_without_protection() {
        let lab = Lab::new().await;
        let m = &lab.0;
        let plain = || with(json!([{ "mode": "named", "network": "lan" }]));
        as_whoever(ana(), m.update(100, plain(), false)).await.unwrap();
        for c in cards() {
            refused(as_whoever(ana(), m.create(None, with(c.clone()), vec![])).await);
            refused(as_whoever(ana(), m.update(100, with(c.clone()), false)).await);
            refused(as_whoever(ana(), m.update(100, with(c.clone()), true)).await);
            refused(as_whoever(ana(), m.change(100, with(c.clone()))).await);
            assert!(m.view(100).unwrap().settings().networks[0].network == plain().networks[0].network && m.view(101).is_err());
            // One that has it keeps it, and another one does not get it from it.
            m.update(100, with(c.clone()), false).await.unwrap();
            as_whoever(ana(), m.update(100, Settings { cores: 2, ..with(c.clone()) }, false)).await.unwrap();
            let copy = |linked| serde_json::from_value::<NewClone>(json!({ "name": "copy", "linked": linked })).unwrap();
            for linked in [false, true] {
                m.set_template(100, linked).await.unwrap();
                let made = as_whoever(ana(), m.clone_vm(100, copy(linked))).await;
                // What was allowed was for the other one.
                let id = made.unwrap();
                assert!(m.view(id).unwrap().settings().networks[0].network == plain().networks[0].network);
                m.delete(id).await.unwrap();
            }
            m.set_template(100, false).await.unwrap();
            m.update(100, plain(), false).await.unwrap();
        }
        // The node itself, with the same function.
        m.create(None, with(cards()[1].clone()), vec![]).await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_backup_does_not_bring_it_either() {
        let lab = Lab::new().await;
        let m = &lab.0;
        m.update(100, with(cards()[1].clone()), false).await.unwrap();
        m.backup(100, false).await.unwrap();
        let backup = || async { lab.newest().await["id"].as_str().unwrap().to_string() };
        let open = |id| matches!(&m.view(id).unwrap().settings().networks[0].network, Network::Named { any_address: true, .. });
        let hers = [
            as_whoever(ana(), m.restore_backup(backup().await, None, false, vec![])).await.unwrap(),
            as_whoever(ana(), m.run_backup(backup().await, None, false, vec![], false, false)).await.unwrap(),
        ];
        assert_eq!(hers.map(open), [false; 2]);
        // Without network, it is protected from before she connects it.
        let apart = as_whoever(ana(), m.run_backup(backup().await, None, false, vec![], false, true)).await.unwrap();
        as_whoever(ana(), m.connect_isolated(apart)).await.unwrap();
        assert!(!open(apart));
        // The node by itself, as in a recovery plan, changes nothing.
        assert!(open(m.restore_backup(backup().await, None, false, vec![]).await.unwrap()));
        // One that somebody else brought without network is only connected by who could write its cards.
        let id = m.run_backup(backup().await, None, false, vec![], false, true).await.unwrap();
        refused(as_whoever(ana(), m.connect_isolated(id)).await);
        assert!(m.view(id).unwrap().settings().networks.is_empty());
        // Over the same machine only its disks come back.
        m.update(100, with(json!([{ "mode": "named", "network": "lan" }])), false).await.unwrap();
        as_whoever(ana(), m.put_back(backup().await, vec![], false)).await.unwrap();
        assert!(matches!(&m.view(100).unwrap().settings().networks[0].network, Network::Named { any_address: false, .. }));
        m.connect_isolated(id).await.unwrap();
        assert!(matches!(&m.view(id).unwrap().settings().networks[0].network, Network::Named { any_address: true, .. }));
    }

    /// Somebody turned it on again after it was asked for, and before its turn.
    #[tokio::test(flavor = "multi_thread")]
    async fn what_counts_is_what_there_is_when_its_turn_comes() {
        let lab = Lab::new().await;
        let m = lab.0.clone();
        let off = with(cards()[1].clone());
        m.update(100, off.clone(), false).await.unwrap();
        settings(Some(m.view(100).unwrap().settings()), &mut off.clone()).unwrap();
        m.update(100, with(json!([{ "mode": "named", "network": "lan" }])), false).await.unwrap();
        refused(as_whoever(ana(), m.update(100, off, false)).await);
    }

    /// Who asks is still who asks in the task, and in nobody else's.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_task_knows_who_asked_for_it() {
        let lab = Lab::new().await;
        let tasks = Arc::new(Tasks::load(lab.1.join("tasks.jsonl")));
        let make = |m: &Arc<Manager>, name: &str| {
            let (m, s) = (m.clone(), Settings { name: name.into(), ..with(cards()[2].clone()) });
            async move { m.create(None, s, vec![]).await.map(drop) }
        };
        // And what it took from a copy is in what the task says.
        lab.0.update(100, with(cards()[2].clone()), false).await.unwrap();
        let copy = |m: Arc<Manager>, name: &str| {
            let new = serde_json::from_value::<NewClone>(json!({ "name": name })).unwrap();
            async move { m.clone_vm(100, new).await.map(made) }
        };
        let less = as_whoever(ana(), async { tasks.spawn("copy", None, "ana", copy(lab.0.clone(), "less")) }).await;
        let same = tasks.spawn("copy", None, "oxhive", copy(lab.0.clone(), "same"));
        let hers = as_whoever(ana(), async { tasks.spawn("create", None, "ana", make(&lab.0, "hers")) }).await;
        let ours = tasks.spawn("create", None, "oxhive", make(&lab.0, "ours"));
        let end = async |id| loop {
            match tasks.get(id).unwrap().state {
                State::Running => tokio::time::sleep(std::time::Duration::from_millis(10)).await,
                s => break s,
            }
        };
        assert_eq!((end(hers).await, end(ours).await), (State::Error, State::Ok));
        assert_eq!((end(less).await, end(same).await), (State::Ok, State::Ok));
        assert!(tasks.get(less).unwrap().message.unwrap().contains("protected") && tasks.get(same).unwrap().message.is_none());
        let names: Vec<_> = lab.0.entries().iter().map(|e| e.vm().settings.name).collect();
        assert!(names.contains(&"ours".into()) && !names.contains(&"hers".into()));
    }

    #[test]
    fn a_container_is_not_a_way_around() {
        let ask = |v: Value| serde_json::from_value::<BoxSettings>(v).unwrap();
        let fixed = ask(json!({ "name": "c", "cpu": 100, "memory_mib": 64, "disk_gib": 1, "networks": [{ "mode": "named", "network": "lan", "address": "192.0.2.9" }] }));
        let create = Ask::Create { settings: fixed.clone(), image: "x".into() };
        let update = Ask::Update { id: 100, settings: fixed.clone() };
        let copy = Ask::Copy { id: 100_000, name: "d".into() };
        assert!(container(&create, |_| None).is_ok());
        let mut back = fixed.clone();
        whole_box(&mut back);
        assert_eq!(back, fixed);
        let run = tokio::runtime::Builder::new_current_thread().build().unwrap();
        run.block_on(as_whoever(ana(), async {
            refused(container(&create, |_| None));
            refused(container(&update, |_| Some(BoxSettings { networks: vec![], ..fixed.clone() })));
            refused(container(&copy, |_| None));
            container(&update, |_| Some(fixed.clone())).unwrap();
            let mut back = fixed.clone();
            whole_box(&mut back);
            assert!(matches!(back.networks[0], BoxNetwork::Named { address: None, .. }));
        }));
    }

    /// Every order that the module knows, against what is written here, for somebody with one container and for
    /// somebody with nothing. One that is missing here is a failure, and one without a judge does not compile.
    #[test]
    fn every_order_about_containers_has_a_judge() {
        let plain = json!({ "name": "c", "cpu": 100, "memory_mib": 64, "disk_gib": 1, "networks": [] });
        // For the administrator of only that container, the same about another one, a viewer of only that one.
        let table = [
            ("Status", json!({}), "nnn"), ("List", json!({}), "yyy"), ("Look", json!({ "id": 100 }), "yny"), ("Given", json!({ "last": 9 }), "yyy"), ("Use", json!({}), "yyy"),
            ("Create", json!({ "settings": plain, "image": "x" }), "nnn"), ("Update", json!({ "id": 100, "settings": plain }), "ynn"), ("Delete", json!({ "id": 100 }), "ynn"),
            ("Start", json!({ "id": 100 }), "ynn"), ("Stop", json!({ "id": 100, "seconds": 1 }), "ynn"), ("Logs", json!({ "id": 100 }), "ynn"),
            ("TermOpen", json!({ "id": 100, "rows": 1, "cols": 1 }), "ynn"), ("TermRead", json!({ "id": 100, "term": "t", "at": 0 }), "ynn"), ("TermWrite", json!({ "id": 100, "term": "t", "data": "" }), "ynn"),
            ("TermSize", json!({ "id": 100, "term": "t", "rows": 1, "cols": 1 }), "ynn"), ("TermClose", json!({ "id": 100, "term": "t" }), "ynn"),
            ("Images", json!({}), "nnn"), ("Systems", json!({}), "nnn"), ("Pull", json!({ "reference": "x" }), "nnn"), ("PullCancel", json!({}), "nnn"), ("ImageDelete", json!({ "image": "x" }), "nnn"),
            ("Volumes", json!({}), "nnn"), ("VolumeCreate", json!({ "name": "v", "size_gib": 1 }), "nnn"), ("VolumeGrow", json!({ "name": "v", "size_gib": 2 }), "nnn"), ("VolumeDelete", json!({ "name": "v" }), "nnn"),
            ("Snapshot", json!({ "id": 100, "name": "s" }), "ynn"), ("SnapshotDelete", json!({ "id": 100, "name": "s" }), "ynn"), ("Rollback", json!({ "id": 100, "name": "s" }), "ynn"), ("Copy", json!({ "id": 100, "name": "d" }), "nnn"),
            ("BackupBegin", json!({ "id": 100 }), "ynn"), ("BackupDisk", json!({ "id": 100, "index": 0 }), "ynn"), ("BackupEnd", json!({ "id": 100 }), "ynn"),
            ("RestoreBegin", json!({ "saved": { "settings": plain, "image": oxhive_box::proto::Origin::default() }, "sizes": [] }), "nnn"), ("RestoreDisk", json!({ "id": 100, "index": 0 }), "nnn"), ("RestoreEnd", json!({ "id": 100, "good": true }), "nnn"),
        ];
        let text = include_str!("../../../oxhive-box/src/proto.rs").replace("\r\n", "\n");
        let text = text.split_once("pub enum Ask {").unwrap().1.split_once("\n}").unwrap().0;
        let there: Vec<&str> = text.lines().filter_map(|l| l.strip_prefix("    ")).filter(|l| l.starts_with(char::is_uppercase)).map(|l| l.split([' ', '{']).next().unwrap()).collect();
        let mut names: Vec<&str> = table.iter().map(|t| t.0).collect();
        assert!(there.iter().all(|n| names.contains(n)), "one is not in the table: {there:?}");
        names.retain(|n| !there.contains(n));
        assert!(names.is_empty(), "these are not orders: {names:?}");
        let who = |role, vm: u32| Some(Arc::new(Identity { user: "ana".into(), access: Access { role, vms: Some([vm].into()) }.into(), session: Some("s".into()), token: None }));
        let run = tokio::runtime::Builder::new_current_thread().build().unwrap();
        for (name, what, want) in table {
            let op = name.char_indices().fold(String::new(), |s, (i, c)| s + if i > 0 && c.is_uppercase() { "_" } else { "" } + &c.to_lowercase().to_string());
            let mut said = what;
            said["op"] = op.into();
            let ask: Ask = serde_json::from_value(said).unwrap();
            let got: String = [who(Role::Administrator, 100), who(Role::Administrator, 101), who(Role::Viewer, 100)].into_iter().map(|w| {
                if run.block_on(as_whoever(w, async { container(&ask, |_| None) })).is_ok() { 'y' } else { 'n' }
            }).collect();
            assert_eq!(got, want, "{name}");
            assert!(container(&ask, |_| None).is_ok(), "{name}, by the node itself");
            let admin = Some(Arc::new(Identity { access: Access { role: Role::Administrator, vms: None }.into(), ..(*who(Role::Viewer, 100).unwrap()).clone() }));
            assert!(run.block_on(as_whoever(admin, async { container(&ask, |_| None) })).is_ok(), "{name}, by an administrator");
        }
    }
}
