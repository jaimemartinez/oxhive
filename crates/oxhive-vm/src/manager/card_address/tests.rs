use super::super::backup::tests::Lab;
use super::*;
use crate::auth::Identity;
use crate::manager::template::NewClone;
use crate::users::{Access, Role};
use crate::users_api::as_whoever;

const A: &str = "00:50:56:12:34:56";
const B: &str = "00:50:56:12:34:57";

/// Machine 100 is theirs, or all of the node.
fn ana(vms: Option<u32>) -> Option<Arc<Identity>> {
    let access = Access { role: Role::Administrator, vms: vms.map(|id| [id].into()) };
    Some(Arc::new(Identity { user: "ana".into(), access: access.into(), session: Some("s".into()), token: None }))
}

/// Cards behind NAT, each one with what is asked for it.
fn with(asked: &[Option<&str>]) -> Settings {
    let cards: Vec<_> = asked.iter().enumerate().map(|(i, a)| json!({ "slot": i, "mode": "user", "hardware_address": a })).collect();
    serde_json::from_value(json!({ "name": "lab", "cores": 1, "memory_mib": 64, "networks": cards })).unwrap()
}

fn macs(m: &Manager, id: u32) -> Vec<String> {
    let vm = m.entry(id).unwrap().vm();
    vm.settings.networks.iter().map(|c| vm.mac(c)).collect()
}

fn status<T: std::fmt::Debug>(r: Result<T>) -> u16 {
    r.unwrap_err().status.as_u16()
}

const FIRST: &str = "52:54:00:00:00:64";
const SECOND: &str = "52:54:00:10:00:64";

#[tokio::test(flavor = "multi_thread")]
async fn it_is_changed_and_goes_back_to_that_of_oxhive() {
    let lab = Lab::new().await;
    let m = &lab.0;
    assert_eq!(macs(m, 100), [FIRST, SECOND]);
    as_whoever(ana(None), m.update(100, with(&[Some("00-50-56-12-34-56"), None]), false)).await.unwrap();
    assert_eq!(macs(m, 100), [A, SECOND]);
    // Nothing is said of it, and it stays. Neither the request nor its `mac` is of anybody else.
    let mut echo = with(&[None, None]);
    echo.networks[0].mac = Some(CardMac { of: 100, address: B.into() });
    m.update(100, Settings { cores: 2, ..echo }, false).await.unwrap();
    assert_eq!(macs(m, 100), [A, SECOND]);
    let written = std::fs::read_to_string(m.vm_dir(100).join("config.json")).unwrap();
    assert!(written.contains(A) && !written.contains("hardware_address"), "an older version reads it");
    let shown = json!(m.view(100).unwrap());
    assert_eq!((&shown["macs"][0], shown.to_string().contains("hardware_address")), (&json!(A), false));
    // What somebody wrote by hand in a file, or in a backup, is not something that anybody asks for.
    let mut planted: Value = serde_json::from_str(&written).unwrap();
    planted["settings"]["networks"][0]["hardware_address"] = json!(B);
    let planted: Vm = serde_json::from_value(planted).unwrap();
    assert!(planted.settings.networks.iter().all(|c| c.hardware_address.is_none()));
    m.update(100, with(&[Some(""), Some("")]), false).await.unwrap();
    assert_eq!(macs(m, 100), [FIRST, SECOND]);
    assert!(m.entry(100).unwrap().vm().settings.networks.iter().all(|c| c.mac.is_none()), "exactly as before");
    // Both at once, one for the other.
    m.update(100, with(&[Some(SECOND), Some(FIRST)]), false).await.unwrap();
    assert_eq!(macs(m, 100), [SECOND, FIRST]);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_one_of_a_single_card() {
    let lab = Lab::new().await;
    let m = &lab.0;
    for bad in ["01:50:56:12:34:56", "ff:ff:ff:ff:ff:ff", "00:00:00:00:00:00", "00:50:56:12:34", "00:50:56:12:34:5g", "00:50:56:12:34:56,x=y", " ", "02:6f:78:00:00:01", "02:6f:7b:00:00:01"] {
        assert_eq!(status(m.update(100, with(&[Some(bad), None]), false).await), 400, "{bad}");
        assert_eq!(status(m.create(None, with(&[Some(bad)]), vec![]).await), 400, "{bad}");
    }
    assert!(macs(m, 100) == [FIRST, SECOND] && m.view(101).is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn it_takes_who_administers_the_node() {
    let lab = Lab::new().await;
    let m = &lab.0;
    let hers = || ana(Some(100));
    for wait in [false, true] {
        assert_eq!(status(as_whoever(hers(), m.update(100, with(&[Some(A), None]), wait)).await), 403);
    }
    assert_eq!(status(as_whoever(hers(), m.change(100, with(&[Some(A), None]))).await), 403);
    // Whether another machine has it is not told either.
    assert_eq!(status(as_whoever(hers(), m.preview(100, with(&[Some(A), None]))).await), 403);
    assert_eq!(status(as_whoever(hers(), m.create(None, with(&[Some(A)]), vec![])).await), 403);
    assert!(macs(m, 100) == [FIRST, SECOND] && m.view(101).is_err());
    // What it has, she may say again, and she does not take away what somebody chose.
    as_whoever(hers(), m.update(100, with(&[Some(FIRST), Some("")]), false)).await.unwrap();
    m.update(100, with(&[Some(A), None]), false).await.unwrap();
    as_whoever(hers(), m.update(100, Settings { cores: 2, ..with(&[Some(A), None]) }, false)).await.unwrap();
    assert_eq!(status(as_whoever(hers(), m.update(100, with(&[Some(""), None]), false)).await), 403);
    assert_eq!(macs(m, 100), [A, SECOND]);
    // Nor gets it again from a moment of before.
    let chosen = m.entry(100).unwrap().vm().settings;
    let mut plain = chosen.clone();
    plain.networks[0].mac = None;
    let lost = |now: &Settings, then: &Settings| door::not_theirs(&door::brought(100, now, then)).len();
    as_whoever(hers(), async { assert_eq!([lost(&plain, &chosen), lost(&chosen, &chosen), lost(&chosen, &plain)], [1, 0, 0]) }).await;
    as_whoever(ana(None), async { assert_eq!(lost(&plain, &chosen), 0) }).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn no_two_have_the_same() {
    let lab = Lab::new().await;
    let m = &lab.0;
    let other = m.create(None, with(&[Some(A)]), vec![]).await.unwrap();
    assert_eq!((other, macs(m, other)), (101, vec![A.to_string()]), "a new one may have it from the beginning");
    let no = m.update(100, with(&[Some(A), None]), false).await.unwrap_err();
    assert!(no.status == 409 && no.message.contains("Machine 101"), "{}", no.message);
    assert_eq!(status(m.create(None, with(&[Some(FIRST)]), vec![]).await), 409);
    assert_eq!(status(m.update(100, with(&[Some(B), Some(B)]), false).await), 409);
    assert_eq!(status(m.update(100, with(&[Some(SECOND), None]), false).await), 409);
    assert!(macs(m, 100) == [FIRST, SECOND] && m.view(102).is_err());
    // The one that waits for the next start of another is taken too.
    let e = m.entry(101).unwrap();
    let mut vm = e.vm();
    let mut next = vm.settings.clone();
    next.networks[0].mac = Some(CardMac { of: 101, address: B.into() });
    vm.next = Some(next);
    m.save(&e, vm).unwrap();
    assert_eq!(status(m.update(100, with(&[Some(B), None]), false).await), 409);
    // That of a machine that does not exist yet: it gets another one when it does, and so does a second card.
    m.update(100, with(&[Some("52:54:00:00:00:66"), Some("52:54:00:20:00:64")]), false).await.unwrap();
    let new = m.create(Some(102), with(&[None]), vec![]).await.unwrap();
    assert!(macs(m, new)[0].starts_with("56:6f:"));
    let mut more = with(&[None, None, None]);
    more.networks[2].slot = Some(2);
    as_whoever(ana(Some(100)), m.update(100, more, false)).await.unwrap();
    assert!(macs(m, 100)[2].starts_with("56:6f:"));
    // Two that ask at the same moment.
    let (one, two) = tokio::join!(m.update(101, with(&[Some("00:50:56:00:00:01")]), false), m.update(102, with(&[Some("00:50:56:00:00:01")]), false));
    assert_ne!(one.is_ok(), two.is_ok());
}

#[test]
fn those_of_the_node_itself_are_known() {
    let dir = std::env::temp_dir().join(format!("oxhive-links-{}", crate::auth::random_hex(6).unwrap()));
    for (name, kind, address) in [("eno1", "device", "00:11:22:33:44:55\n"), ("br0", "bridge", "00:11:22:33:44:66\n"), ("tap0", "", "fe:00:00:00:00:01\n")] {
        std::fs::create_dir_all(dir.join(name).join(kind)).unwrap();
        std::fs::write(dir.join(name).join("address"), address).unwrap();
    }
    let mut all = of_the_node(&dir);
    all.sort();
    assert_eq!(all, [("br0".to_string(), "00:11:22:33:44:66".to_string()), ("eno1".into(), "00:11:22:33:44:55".into())]);
    assert!(of_the_node(&dir.join("nothing")).is_empty());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn while_it_runs_it_waits_for_the_next_start() {
    let lab = Lab::new().await;
    let m = &lab.0;
    // As the page sends them: all that there is, and what is asked for each card.
    let with = |asked: &[Option<&str>]| {
        let mut s = m.entry(100).unwrap().vm().settings;
        s.networks.iter_mut().zip(asked).for_each(|(c, a)| c.hardware_address = a.map(String::from));
        s
    };
    m.start(100).await.unwrap();
    assert_eq!(status(m.update(100, with(&[Some(A), None]), false).await), 409);
    let seen = m.preview(100, with(&[Some(A), None])).await.unwrap();
    assert_eq!((&seen["changes"][0]["now"], seen["changes"].as_array().unwrap().len()), (&json!(false), 1));
    assert!(seen["changes"][0]["text"].as_str().unwrap().contains(A), "{seen}");
    let next = || json!(m.view(100).unwrap())["next_macs"].clone();
    let said = m.change(100, with(&[Some(A), None])).await.unwrap().unwrap();
    assert!(said.contains("From its next start") && said.contains(A), "{said}");
    assert_eq!((macs(m, 100), next()), (vec![FIRST.to_string(), SECOND.into()], json!([A, SECOND])));
    // Another change does not lose it, nor does somebody who may not choose it.
    as_whoever(ana(Some(100)), m.update(100, Settings { memory_mib: 128, ..with(&[None, None]) }, true)).await.unwrap();
    assert_eq!(next(), json!([A, SECOND]));
    // It is undone by going back to what it has, and nothing is left.
    m.update(100, with(&[Some(FIRST), Some(SECOND)]), true).await.unwrap();
    assert_eq!(next(), Value::Null);
    m.update(100, with(&[Some(A), None]), true).await.unwrap();
    m.update(100, with(&[Some(""), None]), true).await.unwrap();
    assert_eq!(next(), Value::Null);
    m.update(100, with(&[Some(A), None]), true).await.unwrap();
    m.stop(100).await.unwrap();
    m.start(100).await.unwrap();
    assert_eq!((macs(m, 100), next()), (vec![A.to_string(), SECOND.into()], Value::Null));
    // One that another card has until it is switched off is not for now.
    assert_eq!(status(m.update(100, with(&[Some(B), Some(A)]), true).await), 409);
    // The one of QEMU, which is the one that its system sees.
    let said = m.entry(100).unwrap().qmp("human-monitor-command", Some(json!({ "command-line": "info network" }))).await.unwrap();
    assert!(said.as_str().unwrap().to_ascii_lowercase().contains(A), "{said}");
    m.stop(100).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_copy_gets_another_and_its_backup_keeps_it() {
    let lab = Lab::new().await;
    let m = &lab.0;
    m.update(100, with(&[Some(A), None]), false).await.unwrap();
    m.backup(100, false).await.unwrap();
    let backup = lab.newest().await["id"].as_str().unwrap().to_string();
    for linked in [false, true] {
        m.set_template(100, linked).await.unwrap();
        assert_eq!(macs(m, 100)[0], A, "a template keeps it");
        let copy = serde_json::from_value::<NewClone>(json!({ "name": "copy", "linked": linked })).unwrap();
        let id = m.clone_vm(100, copy).await.unwrap();
        assert!(!macs(m, id).contains(&A.to_string()));
        m.delete(id).await.unwrap();
    }
    m.set_template(100, false).await.unwrap();
    let new = m.restore_backup(backup.clone(), None, true, vec![]).await.unwrap();
    assert!(!macs(m, new).contains(&A.to_string()), "it is another machine");
    m.delete(new).await.unwrap();
    m.delete(100).await.unwrap();
    let back = m.restore_backup(backup, None, false, vec![]).await.unwrap();
    assert_eq!(macs(m, back)[0], A, "it is the same machine, which knows its cards");
}

/// A card that somebody else can see: on a bridge of the node.
fn on_bridge(slot: u8, bridge: &str) -> Value {
    json!({ "slot": slot, "mode": "bridge", "bridge": bridge })
}

fn having(cards: Value) -> Settings {
    serde_json::from_value(json!({ "name": "lab", "cores": 1, "memory_mib": 64, "networks": cards })).unwrap()
}

/// Each node numbers its machines by itself, and the bridges of two may reach the same network.
#[tokio::test(flavor = "multi_thread")]
async fn the_same_number_in_two_nodes_is_not_the_same_address() {
    let (a, b) = (Lab::new().await, Lab::new().await);
    let mut seen = BTreeSet::new();
    for m in [&a.0, &b.0] {
        m.delete(100).await.unwrap();
        let cards = json!([{ "mode": "user" }, { "mode": "bridge", "bridge": "br0" }, { "mode": "named", "network": "lan" }]);
        assert_eq!(m.create(Some(100), having(cards), vec![]).await.unwrap(), 100);
        let mine = macs(m, 100);
        assert_eq!(mine[0], FIRST, "behind NAT nobody else sees it");
        assert!(mine[1..].iter().all(|a| a.starts_with("56:6f:") && seen.insert(a.clone())), "{mine:?} {seen:?}");
        // One more later, and one that leaves NAT, which keeps what it got when it goes on to another place or comes back.
        m.update(100, having(json!([on_bridge(0, "br0"), on_bridge(1, "br0"), { "slot": 2, "mode": "named", "network": "lan" }, on_bridge(3, "br1")])), false).await.unwrap();
        let now = macs(m, 100);
        assert_eq!(now[1..3], mine[1..]);
        assert!([0, 3].iter().all(|i| now[*i].starts_with("56:6f:") && seen.insert(now[*i].clone())), "{now:?} {seen:?}");
        m.update(100, having(json!([{ "slot": 0, "mode": "named", "network": "lan" }, { "slot": 1, "mode": "user" }, on_bridge(2, "br1"), on_bridge(3, "br0")])), false).await.unwrap();
        assert_eq!(macs(m, 100), now);
        // Of the one that was made from it, nobody knows.
        let copy = m.clone_vm(100, serde_json::from_value::<NewClone>(json!({ "name": "copy" })).unwrap()).await.unwrap();
        let others = macs(m, copy);
        assert!([0, 2, 3].iter().all(|i| others[*i].starts_with("56:6f:") && seen.insert(others[*i].clone())), "{others:?} {seen:?}");
    }
}

/// A machine of before, whose card on a bridge has the address of its number. Its system, a DHCP server or a license know it by that one.
#[tokio::test(flavor = "multi_thread")]
async fn one_of_before_keeps_the_address_of_its_number() {
    let lab = Lab::new().await;
    let m = lab.0.clone();
    let old = |bridge: &str| having(json!([on_bridge(0, bridge), { "slot": 1, "mode": "named", "network": "lan" }]));
    let e = m.entry(100).unwrap();
    let vm = e.vm();
    m.save(&e, Vm { settings: Settings { autostart: None, ..old("br0") }, ..vm }).unwrap();
    let same = |m: &Manager, id: u32, when: &str| {
        assert_eq!(macs(m, id), [FIRST, SECOND], "{when}");
        assert!(m.entry(id).unwrap().vm().settings.networks.iter().all(|c| c.mac.is_none()), "{when}: an older version reads the same");
    };
    same(&m, 100, "at first");
    m.update(100, Settings { cores: 2, ..old("br0") }, false).await.unwrap();
    same(&m, 100, "after another change");
    let mut said = old("br0");
    said.networks.iter_mut().for_each(|c| c.hardware_address = Some(String::new()));
    m.update(100, said, false).await.unwrap();
    same(&m, 100, "after asking for the one of Oxhive");
    m.update(100, old("br1"), false).await.unwrap();
    same(&m, 100, "in another bridge");
    // Going through NAT it is the same card until it leaves it.
    m.update(100, having(json!([{ "slot": 0, "mode": "user" }, { "slot": 1, "mode": "named", "network": "lan" }])), false).await.unwrap();
    same(&m, 100, "behind NAT");
    m.save(&e, Vm { settings: old("br1"), ..e.vm() }).unwrap();

    m.snapshot_create(100, "s").await.unwrap();
    m.snapshot_rollback(100, "s").await.unwrap();
    m.set_template(100, true).await.unwrap();
    m.set_template(100, false).await.unwrap();
    same(&m, 100, "after a snapshot and being a template");
    m.backup(100, false).await.unwrap();
    let backup = lab.newest().await["id"].as_str().unwrap().to_string();
    m.put_back(backup.clone(), vec![], false).await.unwrap();
    same(&m, 100, "restored over itself");
    m.keep_restored(100).await.unwrap();
    let other = m.restore_backup(backup.clone(), Some(200), false, vec![]).await.unwrap();
    same(&m, other, "restored with another number as the same machine");
    m.delete(other).await.unwrap();
    m.delete(100).await.unwrap();
    m.restore_backup(backup, Some(100), false, vec![]).await.unwrap();
    same(&m, 100, "restored after it was deleted");

    // Another process of Oxhive, or another node, only has what is written of it.
    let written: Vm = serde_json::from_slice(&std::fs::read(m.vm_dir(100).join("config.json")).unwrap()).unwrap();
    assert_eq!(written.settings.networks.iter().map(|c| written.mac(c)).collect::<Vec<_>>(), [FIRST, SECOND]);
    // One card more does not change those that there were.
    let mut more = old("br1");
    more.networks.push(serde_json::from_value(on_bridge(2, "br1")).unwrap());
    m.update(100, more, false).await.unwrap();
    let now = macs(&m, 100);
    assert!(now[..2] == [FIRST, SECOND] && now[2].starts_with("56:6f:"), "{now:?}");
}

/// Its card has an address of its own, and QEMU, what waits for a start and a memory that is kept go on with that one.
#[tokio::test(flavor = "multi_thread")]
async fn a_given_address_stays_while_it_runs_waits_and_sleeps() {
    let lab = Lab::new().await;
    let m = lab.0.clone();
    // The tests have no bridge to start it on: it goes back behind NAT, and keeps it.
    m.update(100, having(json!([on_bridge(0, "br0"), { "slot": 1, "mode": "user" }])), false).await.unwrap();
    let own = macs(&m, 100);
    let nat = || having(json!([{ "slot": 0, "mode": "user" }, { "slot": 1, "mode": "user" }]));
    m.update(100, nat(), false).await.unwrap();
    assert!(own[0].starts_with("56:6f:") && macs(&m, 100) == own);
    m.start(100).await.unwrap();
    // The other one leaves NAT on its next start. What it gets is already chosen, and does not change each time.
    let next = || json!(m.view(100).unwrap())["next_macs"].clone();
    let leaves = having(json!([{ "slot": 0, "mode": "user" }, on_bridge(1, "br0")]));
    m.update(100, leaves.clone(), true).await.unwrap();
    let waits = next();
    assert!(waits[0] == own[0].as_str() && waits[1].as_str().unwrap().starts_with("56:6f:"), "{waits}");
    m.update(100, Settings { memory_mib: 128, ..leaves }, true).await.unwrap();
    assert_eq!((next(), macs(&m, 100)), (waits, own.clone()));
    // Undone, nothing is left of it.
    m.update(100, nat(), true).await.unwrap();
    assert_eq!((next(), macs(&m, 100)), (Value::Null, own.clone()));
    m.suspend(100).await.unwrap();
    m.start(100).await.unwrap();
    assert_eq!(macs(&m, 100), own);
    let said = m.entry(100).unwrap().qmp("human-monitor-command", Some(json!({ "command-line": "info network" }))).await.unwrap();
    assert!(own.iter().all(|a| said.as_str().unwrap().to_ascii_lowercase().contains(a)), "{said}");
    m.stop(100).await.unwrap();
}
