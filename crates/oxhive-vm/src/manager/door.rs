//! The one place where the settings of a machine or a container come in.
//!
//! Every way to make or change one ends in the functions of the manager that ask here, so a new route has
//! nothing to remember. Who asks goes with the task (`Tasks::spawn`). What the node does by itself, or was
//! accepted by the node that a machine comes from, has nobody asking, and passes.

use crate::access::{Permission::*, What};
use crate::containers::check_reach;
use crate::error::{Error, Result};
use crate::model::Settings;
use crate::networks::check_protection;
use crate::users_api::{asking, check_networks, check_resources};
use oxhive_box::proto::{Ask, Settings as BoxSettings};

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

/// One made from another, from a backup or from an image. Whoever makes them anywhere brings it as it was;
/// for anybody else it is as if they had written it.
pub(super) fn whole_machine(made: &Settings) -> Result<()> {
    if makes_anywhere() { Ok(()) } else { settings(None, &mut made.clone()) }
}

pub(super) fn container(ask: &Ask, now: impl Fn(u32) -> Option<BoxSettings>) -> Result<()> {
    match ask {
        _ if asking().is_none() => Ok(()),
        Ask::Create { settings, .. } => check_reach(None, settings),
        Ask::Update { id, settings } => check_reach(now(*id).as_ref(), settings),
        Ask::Copy { .. } | Ask::RestoreBegin { .. } if !makes_anywhere() => Err(Error { status: axum::http::StatusCode::FORBIDDEN, message: "Making containers takes the whole node".into() }),
        _ => Ok(()),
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
    use crate::model::Network;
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
        for (i, c) in cards().into_iter().enumerate() {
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
                if i > 0 {
                    refused(made);
                    continue;
                }
                // Fixed addresses are of one machine, so no copy has them.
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
        refused(as_whoever(ana(), m.restore_backup(backup().await, None, false, vec![])).await);
        refused(as_whoever(ana(), m.run_backup(backup().await, None, false, vec![], false, false)).await);
        // One without network comes, and is only connected by somebody who could write its cards.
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
        let hers = as_whoever(ana(), async { tasks.spawn("create", None, "ana", make(&lab.0, "hers")) }).await;
        let ours = tasks.spawn("create", None, "oxhive", make(&lab.0, "ours"));
        let end = async |id| loop {
            match tasks.get(id).unwrap().state {
                State::Running => tokio::time::sleep(std::time::Duration::from_millis(10)).await,
                s => break s,
            }
        };
        assert_eq!((end(hers).await, end(ours).await), (State::Error, State::Ok));
        assert!(lab.0.view(101).is_ok() && lab.0.view(102).is_err());
    }

    #[test]
    fn a_container_is_not_a_way_around() {
        let ask = |v: Value| serde_json::from_value::<BoxSettings>(v).unwrap();
        let fixed = ask(json!({ "name": "c", "cpu": 100, "memory_mib": 64, "disk_gib": 1, "networks": [{ "mode": "named", "network": "lan", "address": "192.0.2.9" }] }));
        let create = Ask::Create { settings: fixed.clone(), image: "x".into() };
        let update = Ask::Update { id: 100_000, settings: fixed.clone() };
        let copy = Ask::Copy { id: 100_000, name: "d".into() };
        assert!(container(&create, |_| None).is_ok());
        let run = tokio::runtime::Builder::new_current_thread().build().unwrap();
        run.block_on(as_whoever(ana(), async {
            refused(container(&create, |_| None));
            refused(container(&update, |_| Some(BoxSettings { networks: vec![], ..fixed.clone() })));
            refused(container(&copy, |_| None));
            container(&update, |_| Some(fixed.clone())).unwrap();
        }));
    }
}
