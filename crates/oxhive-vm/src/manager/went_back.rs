//! When the system of a machine is told that it was put back in time or is a copy, and when not, in every way that there is.
//! It is asked of QEMU, and looked for in the memory of the guest, which is where its system reads it.

use super::backup::tests::Lab;
use super::*;
use crate::nodes::Peer;
use std::collections::HashSet;

async fn asked(m: &Manager, id: u32) -> Option<Value> {
    m.entry(id).unwrap().qmp("query-vm-generation-id", None).await.ok().map(|v| v["guid"].clone())
}

/// Written over the picture of its screen, the only file besides its disks that its QEMU may write.
async fn has_inside(m: &Manager, id: u32, g: Guid) -> bool {
    let (e, file) = (m.entry(id).unwrap(), reach::screen(&m.vm_dir(id)));
    e.qmp("pmemsave", Some(json!({ "val": 0, "size": e.vm().settings.memory_mib << 20, "filename": file.to_string_lossy() }))).await.unwrap();
    let all = std::fs::read(&file).unwrap();
    all.as_chunks::<8>().0.windows(2).any(|w| w.concat() == g.inside())
}

/// What it is told, once its firmware has put it where its system looks.
async fn told(m: &Manager, id: u32) -> Guid {
    let g = m.entry(id).unwrap().vm().generation.expect("it has one");
    assert_eq!(asked(m, id).await, Some(json!(g)));
    let begun = Instant::now();
    while !has_inside(m, id, g).await {
        assert!(begun.elapsed() < Duration::from_secs(60), "{g} is not in its memory");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    g
}

#[tokio::test(flavor = "multi_thread")]
async fn it_is_the_same_while_a_machine_goes_on_and_another_when_it_goes_back() {
    let lab = Lab::new().await;
    let m = &lab.0;
    let again = async || { m.stop(100).await.unwrap(); m.start(100).await.unwrap(); };
    m.start(100).await.unwrap();
    let first = told(m, 100).await;
    again().await;
    assert_eq!(told(m, 100).await, first, "a start");
    m.command(100, "system_reset").await.unwrap();
    assert_eq!(told(m, 100).await, first, "a restart");
    m.suspend(100).await.unwrap();
    m.start(100).await.unwrap();
    assert_eq!(told(m, 100).await, first, "it was suspended");
    let settings = m.entry(100).unwrap().vm().settings;
    m.update(100, Settings { name: "other".into(), memory_mib: 96, ..settings }, true).await.unwrap();
    again().await;
    assert_eq!((told(m, 100).await, m.entry(100).unwrap().vm().settings.memory_mib), (first, 96), "a change of its settings");
    m.snapshot_create(100, "disks").await.unwrap();
    m.snapshot_with_memory(100, "memory").await.unwrap();
    assert_eq!(told(m, 100).await, first, "whoever has a snapshot taken goes on");

    let mut all = HashSet::from([first.to_string()]);
    let mut is_new = |g: Guid, what: &str| assert!(all.insert(g.to_string()), "{what}: {g} is of before");
    for times in ["back to its memory", "and again to the same one"] {
        m.snapshot_return(100, "memory").await.unwrap();
        is_new(told(m, 100).await, times);
        assert!(!has_inside(m, 100, first).await, "nothing is left inside of the one that it had");
    }
    let now = told(m, 100).await;
    m.command(100, "system_reset").await.unwrap();
    assert_eq!(told(m, 100).await, now, "its firmware gives the same one after a restart");
    m.stop(100).await.unwrap();
    m.snapshot_return(100, "memory").await.unwrap();
    is_new(told(m, 100).await, "from off, back to its memory");
    m.stop(100).await.unwrap();
    m.snapshot_rollback(100, "disks").await.unwrap();
    m.start(100).await.unwrap();
    let last = told(m, 100).await;
    is_new(last, "back to its disks");
    m.stop(100).await.unwrap();
    m.disconnect().await;
    let second = Lab::open(&lab.1);
    second.start(100).await.unwrap();
    assert_eq!(told(&second, 100).await, last, "another server on the same folder");
    second.stop(100).await.unwrap();
}

/// What its firmware tells of the computer.
async fn computer(m: &Manager, id: u32) -> Value {
    m.entry(id).unwrap().qmp("query-uuid", None).await.unwrap()["UUID"].clone()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_machine_is_the_same_computer_all_its_life() {
    let lab = Lab::new().await;
    let m = &lab.0;
    let written = |id: u32| m.entry(id).unwrap().vm().uuid;
    let first = written(100).unwrap();
    let again = async || { m.stop(100).await.unwrap(); m.start(100).await.unwrap(); };
    m.start(100).await.unwrap();
    m.snapshot_with_memory(100, "memory").await.unwrap();
    again().await;
    m.snapshot_return(100, "memory").await.unwrap();
    assert_eq!(computer(m, 100).await, json!(first));
    m.stop(100).await.unwrap();
    m.backup(100, true).await.unwrap();
    let backup = lab.newest().await["id"].as_str().unwrap().to_string();
    m.put_back(backup.clone(), vec![], false).await.unwrap();
    assert_eq!(written(100), Some(first));
    m.keep_restored(100).await.unwrap();
    // Beside it, another one. When it is not there any more, the same one is back.
    let other = m.restore_backup(backup.clone(), None, false, vec![]).await.unwrap();
    let copy = m.clone_vm(100, serde_json::from_value(json!({ "name": "copy" })).unwrap()).await.unwrap();
    let all: HashSet<_> = [100, other, copy].iter().map(|id| written(*id).unwrap().to_string()).collect();
    assert_eq!(all.len(), 3);
    m.start(copy).await.unwrap();
    assert_eq!(computer(m, copy).await, json!(written(copy)));
    m.stop(copy).await.unwrap();
    m.delete(100).await.unwrap();
    assert_eq!(m.restore_backup(backup.clone(), Some(150), false, vec![]).await.unwrap(), 150);
    assert_ne!(written(150), Some(first), "under another number it is another machine");
    assert_eq!(m.restore_backup(backup, None, false, vec![]).await.unwrap(), 100);
    assert_eq!(written(100), Some(first));

    // One from before goes on as it was, with zeros, and its copies are new machines.
    let e = m.entry(100).unwrap();
    m.save(&e, Vm { uuid: None, ..e.vm() }).unwrap();
    m.start(100).await.unwrap();
    assert_eq!(computer(m, 100).await, json!("00000000-0000-0000-0000-000000000000"));
    again().await;
    m.stop(100).await.unwrap();
    m.backup(100, true).await.unwrap();
    let backup = lab.newest().await["id"].as_str().unwrap().to_string();
    m.put_back(backup, vec![], false).await.unwrap();
    assert_eq!(written(100), None);
    let copy = m.clone_vm(100, serde_json::from_value(json!({ "name": "later" })).unwrap()).await.unwrap();
    assert!(written(copy).is_some());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_copy_and_whatever_comes_from_a_backup_have_another() {
    let lab = Lab::new().await;
    let m = &lab.0;
    fn new<T: serde::de::DeserializeOwned>(v: Value) -> T {
        serde_json::from_value(v).unwrap()
    }
    let mut all = HashSet::new();
    let mut is_new = |g: Guid, what: &str| assert!(all.insert(g.to_string()), "{what}: {g} is of before");
    m.start(100).await.unwrap();
    let first = told(m, 100).await;
    is_new(first, "the first one");
    #[cfg(target_os = "linux")]
    {
        let made = m.copy_running(100, new(json!({ "name": "live", "count": 2, "start": true })), false).await.unwrap().0;
        for id in made {
            is_new(told(m, id).await, "a copy of one that runs");
            m.stop(id).await.unwrap();
        }
        assert_eq!(told(m, 100).await, first, "its original goes on");
    }
    m.stop(100).await.unwrap();
    m.clone_vm(100, new(json!({ "id": 201, "name": "whole" }))).await.unwrap();
    m.start(201).await.unwrap();
    is_new(told(m, 201).await, "a copy");
    m.stop(201).await.unwrap();
    m.set_template(201, true).await.unwrap();
    for (id, linked) in [(202, false), (203, true)] {
        m.clone_vm(201, new(json!({ "id": id, "name": format!("from-{id}"), "linked": linked }))).await.unwrap();
        m.start(id).await.unwrap();
        is_new(told(m, id).await, "one from a template");
        m.stop(id).await.unwrap();
    }
    m.backup(100, true).await.unwrap();
    let backup = lab.newest().await["id"].as_str().unwrap().to_string();
    let restored = m.restore_backup(backup.clone(), None, false, vec![]).await.unwrap();
    m.start(restored).await.unwrap();
    is_new(told(m, restored).await, "a backup restored as another");
    m.stop(restored).await.unwrap();
    m.start(100).await.unwrap();
    assert_eq!(told(m, 100).await, first, "nothing of that is of the original");
    m.stop(100).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restore_over_the_machine_and_regretting_it_are_told_both() {
    let lab = Lab::new().await;
    let m = &lab.0;
    m.start(100).await.unwrap();
    let mut all = HashSet::from([told(m, 100).await.to_string()]);
    let mut is_new = |g: Guid, what: &str| assert!(all.insert(g.to_string()), "{what}: {g} is of before");
    m.stop(100).await.unwrap();
    m.backup(100, true).await.unwrap();
    let backup = lab.newest().await["id"].as_str().unwrap().to_string();
    // All of it, one disk, and started while its disks still arrive.
    for (disks, start) in [(vec![], false), (vec![1], false), (vec![], true)] {
        m.put_back(backup.clone(), disks.clone(), start).await.unwrap();
        if !start {
            m.start(100).await.unwrap();
        }
        is_new(told(m, 100).await, &format!("restored: {disks:?} {start}"));
        m.stop(100).await.unwrap();
        m.go_back(100).await.unwrap();
        m.start(100).await.unwrap();
        is_new(told(m, 100).await, "what it had before");
        m.stop(100).await.unwrap();
    }
}

/// A memory only fits in the machine that it was, and no node has to update all of them at once.
#[tokio::test(flavor = "multi_thread")]
async fn one_from_before_has_the_device_from_the_next_time_that_it_starts_from_zero() {
    let lab = Lab::new().await;
    let (m, e, node) = (&lab.0, lab.0.entry(100).unwrap(), "a".repeat(64));
    m.nodes.pair(Peer { name: "other".into(), fingerprint: node.clone(), address: None }).unwrap();
    let mut old = e.vm();
    (old.shape.as_mut().unwrap().tells, old.generation) = (false, None);
    m.save(&e, old).unwrap();
    m.start(100).await.unwrap();
    let without = async |what: &str| assert!(asked(m, 100).await.is_none() && !e.vm().shape.unwrap().tells, "{what}");
    without("a node of the cluster could not receive it").await;
    m.snapshot_with_memory(100, "old").await.unwrap();
    m.suspend(100).await.unwrap();
    m.shared.heard_as(&node, &["generation"]);
    m.start(100).await.unwrap();
    without("it goes on from its memory").await;
    m.snapshot_return(100, "old").await.unwrap();
    without("and from the one of a snapshot").await;
    let again = async || { m.stop(100).await.unwrap(); m.start(100).await.unwrap(); };
    again().await;
    let first = told(m, 100).await;
    m.snapshot_with_memory(100, "new").await.unwrap();
    m.snapshot_return(100, "old").await.unwrap();
    without("a memory from before it").await;
    again().await;
    let second = told(m, 100).await;
    assert_ne!(first, second, "it went back, and hears it as soon as it can");
    m.snapshot_return(100, "new").await.unwrap();
    assert_ne!(told(m, 100).await, second);
    // One that has it does not lose it for a node that went back to the version before.
    m.shared.heard_as(&node, &["names"]);
    let third = told(m, 100).await;
    again().await;
    assert_eq!(told(m, 100).await, third);
    // A system that would ask for a driver.
    m.stop(100).await.unwrap();
    let settings = e.vm().settings;
    m.update(100, Settings { os: Some("windows-7".into()), ..settings }, false).await.unwrap();
    m.start(100).await.unwrap();
    without("Windows 7").await;
    m.stop(100).await.unwrap();
}
