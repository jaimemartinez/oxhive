use super::super::arrive::tests::{READS_ALWAYS, fail_once, guest_goes_on_reading, guest_reads, kill};
use super::super::backup::tests::Lab;
use super::super::copy_base::base_name;
use super::*;
use crate::agent::{Line, fake::{Agent, Mood}};

/// Different in each MiB, so that a piece out of place is noticed.
async fn pattern(lab: &Lab, disk: usize, mib: usize, seed: usize) {
    for at in 0..mib {
        lab.guest(disk, &format!("write -P {} {at}M 1M", value(at, seed))).await;
    }
}

fn value(at: usize, seed: usize) -> usize {
    (at * 7 + seed) % 250 + 1
}

/// Machine 100, running, with contents in its two disks.
async fn running() -> Lab {
    let lab = Lab::new().await;
    lab.0.start(100).await.unwrap();
    pattern(&lab, 0, 12, 1).await;
    pattern(&lab, 1, 3, 90).await;
    lab
}

async fn ask(m: &Arc<Manager>, id: u32, line: &str) -> String {
    m.entry(id).unwrap().qmp("human-monitor-command", Some(json!({ "command-line": line }))).await.unwrap().as_str().unwrap_or_default().to_string()
}

/// Whether a running machine has there what it had to have. With an error QEMU says it in its log.
pub(in crate::manager) async fn has(m: &Arc<Manager>, id: u32, disk: usize, at: usize, value: usize) -> bool {
    let log = m.vm_dir(id).join("qemu.log");
    let before = std::fs::read(&log).unwrap_or_default().len();
    ask(m, id, &format!("qemu-io disk{disk} \"read -P {value} {at}M 1M\"")).await;
    let text = String::from_utf8_lossy(&std::fs::read(&log).unwrap()[before..]).into_owned();
    let good = text.contains("read 1048576") && !text.contains("verification failed");
    if !good {
        println!("machine {id}, disk {disk}, MiB {at}: {text}");
    }
    good
}

/// All that the original had when they were made.
async fn has_the_instant(m: &Arc<Manager>, id: u32) -> bool {
    for (disk, mib, seed) in [(0, 12, 1), (1, 3, 90)] {
        for at in 0..mib {
            if !has(m, id, disk, at, value(at, seed)).await {
                return false;
            }
        }
        if !has(m, id, disk, 500, 0).await {
            return false;
        }
    }
    true
}

/// The processes that give the base of machine 100.
fn readers(m: &Manager) -> Vec<u32> {
    let files = std::fs::read_dir(m.vm_dir(100)).unwrap().flatten().map(|f| f.path());
    files.filter(|p| p.file_name().unwrap().to_string_lossy().starts_with("base-") && p.extension().is_some_and(|x| x == "pid")).map(|p| std::fs::read_to_string(p).unwrap().trim().parse().unwrap()).collect()
}

fn copies(count: u32, start: bool) -> NewCopies {
    serde_json::from_value(json!({ "name": "copy", "count": count, "start": start })).unwrap()
}

/// How long a copy may take depends on the computer. That it does not advance for two minutes does not.
#[derive(Default)]
struct Patience(Option<(Value, Instant)>);

impl Patience {
    fn look(&mut self, view: Option<Value>) {
        let done = view.as_ref().map_or(Value::Null, |v| v["done"].clone());
        match &self.0 {
            Some((was, since)) if *was == done => assert!(since.elapsed() < Duration::from_secs(120), "{view:?}"),
            _ => self.0 = Some((done, Instant::now())),
        }
    }
}

pub(in crate::manager) async fn separated(m: &Arc<Manager>, id: u32) {
    m.separate(id).await.unwrap();
    let e = m.entry(id).unwrap();
    let mut patience = Patience::default();
    while e.arriving().is_some() {
        patience.look(e.sharing_view());
        m.tend(&e).await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn names(m: &Arc<Manager>) -> Vec<(String, Option<usize>)> {
    m.snapshots(100).await.unwrap().into_iter().map(|s| (s.name, s.copies)).collect()
}

/// Until its agent did what it could, or nobody can.
async fn followed(m: &Arc<Manager>, id: u32) -> Value {
    let (e, begun) = (m.entry(id).unwrap(), Instant::now());
    loop {
        // What the loop of the service does.
        if e.runtime().is_some() {
            let _ = m.refresh(&e).await;
        }
        m.follow_apart();
        let v = e.apart_view().unwrap();
        // Then it waits for its system to shut down.
        if v["joined"] == true || v["state"] != "waiting" && !m.bases.asked.lock().unwrap().contains(&id) {
            return v;
        }
        assert!(begun.elapsed() < Duration::from_secs(120), "{v}");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// Whoever may copy and not start gets the copies, and is told why they are off.
#[tokio::test(flavor = "multi_thread")]
async fn they_only_start_with_the_permission_to_start() {
    use crate::access::Permission::*;
    let lab = running().await;
    let m = lab.0.clone();
    for (all, starts) in [(vec![VmView, VmClone], false), (vec![VmView, VmClone, VmPower], true)] {
        let who = crate::auth::Identity { user: "bob".into(), access: crate::access::Rights::only(&all), session: Some("s".into()), token: None };
        let (made, said) = crate::users_api::as_whoever(Some(Arc::new(who)), m.copy_running(100, copies(1, true), false)).await.unwrap();
        assert_eq!((m.entry(made[0]).unwrap().runtime().is_some(), said.contains("Start, stop and pause")), (starts, !starts), "{said}");
        if starts {
            m.stop(made[0]).await.unwrap();
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn they_have_that_instant_and_the_original_does_not_notice() {
    let lab = running().await;
    let m = lab.0.clone();
    let pid = m.entry(100).unwrap().runtime().unwrap().pid;
    let (made, said) = m.copy_running(100, copies(3, false), false).await.unwrap();
    assert_eq!((made.len(), m.entry(100).unwrap().runtime().unwrap().pid), (3, pid), "{said}");
    // The original goes on, over what they share.
    lab.guest(0, "write -P 251 0 6M").await;
    lab.guest(1, "write -z 0 3M").await;
    let mut seen = std::collections::BTreeSet::new();
    for id in [100].iter().chain(&made) {
        let vm = m.entry(*id).unwrap().vm();
        for c in &vm.settings.networks {
            assert!(seen.insert(vm.mac(c)), "{id} has the address of another: {}", vm.mac(c));
        }
    }
    assert_eq!(made.iter().map(|id| m.entry(*id).unwrap().vm().settings.name).collect::<Vec<_>>(), ["copy-1", "copy-2", "copy-3"]);
    // A machine gets its identity when something asks for it, and a copy does not have that of the original.
    seen.insert(m.entry(100).unwrap().vm().identity.unwrap());
    for id in &made {
        let e = m.entry(*id).unwrap();
        assert_eq!(e.vm().identity, None, "{id}");
        m.give_identity(&e).unwrap();
        assert!(seen.insert(e.vm().identity.unwrap()), "{id} has the identity of another");
    }
    for id in &made[..2] {
        m.start(*id).await.unwrap();
        assert!(has_the_instant(&m, *id).await);
        assert!(ask(&m, *id, "info network").await.contains("hub"), "{}", ask(&m, *id, "info network").await);
    }
    // Each one writes in its own.
    ask(&m, made[0], "qemu-io disk0 \"write -P 9 2M 1M\"").await;
    assert!(has(&m, made[0], 0, 2, 9).await && has_the_instant(&m, made[1]).await && has(&m, 100, 0, 2, 251).await);

    // What the original may not do meanwhile, and what it may.
    let base = names(&m).await;
    assert!(base.len() == 1 && base[0].1 == Some(3), "{base:?}");
    assert!(m.delete(100).await.is_err() && m.snapshot_delete(100, &base[0].0).await.is_err() && m.set_template(100, true).await.is_err());
    m.snapshot_create(100, "mine").await.unwrap();
    m.snapshot_delete(100, "mine").await.unwrap();
    m.stop(100).await.unwrap();
    assert!(m.delete(100).await.is_err() && has_the_instant(&m, made[1]).await, "its base does not need the original to run");
    m.start(100).await.unwrap();
    // Nor what a copy may not do.
    assert!(m.snapshot_create(made[1], "x").await.is_err() && m.backup(made[1], false).await.is_err());
    assert!(m.copy_running(made[1], copies(1, false), false).await.is_err());

    // One separates while it runs, another off, and the last one is deleted.
    separated(&m, made[0]).await;
    assert!(has(&m, made[0], 0, 2, 9).await && has(&m, made[0], 0, 3, value(3, 1)).await);
    m.stop(made[1]).await.unwrap();
    separated(&m, made[1]).await;
    assert_eq!(names(&m).await[0].1, Some(1));
    m.delete(made[2]).await.unwrap();
    // With the original running it stays until somebody wants it to go.
    m.sweep_bases().await;
    assert_eq!(names(&m).await[0].1, Some(0));
    m.stop(100).await.unwrap();
    m.sweep_bases().await;
    assert!(names(&m).await.is_empty());
    assert!(!std::fs::read_dir(m.vm_dir(100)).unwrap().flatten().any(|f| f.file_name().to_string_lossy().starts_with("base")));
    m.delete(100).await.unwrap();
    m.start(made[1]).await.unwrap();
    assert!(has_the_instant(&m, made[1]).await);
    lab.end().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn they_go_on_without_their_base_and_without_the_service() {
    let mut lab = running().await;
    let m = lab.0.clone();
    let id = m.copy_running(100, copies(1, true), false).await.unwrap().0[0];
    let e = m.entry(id).unwrap();
    assert_eq!(readers(&m).len(), 2, "one for each disk");
    readers(&m).into_iter().for_each(kill);
    // The disk of the original has grown meanwhile, and what they share is given with another size.
    m.resize_disk(100, 0, 2).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    m.tend(&e).await.unwrap();
    assert!(has_the_instant(&m, id).await);
    let _ = m.refresh(&e).await;
    assert_eq!(e.runtime().unwrap().status, "running");
    // Another service takes it as it is.
    m.disconnect().await;
    drop((m, e));
    lab.0 = Lab::open(&lab.1);
    lab.0.adopt().await;
    let m = lab.0.clone();
    assert!(m.entry(id).unwrap().is_apart() && m.entry(id).unwrap().cards_are_out());
    m.tend(&m.entry(id).unwrap()).await.unwrap();
    assert!(has_the_instant(&m, id).await && m.delete(100).await.is_err());
    // After a cut of the node there is no process of any of them.
    m.stop(id).await.unwrap();
    m.stop(100).await.unwrap();
    m.start(id).await.unwrap();
    assert!(has_the_instant(&m, id).await);
    // The words of the versions that know nothing of this.
    assert_eq!(m.copies_lost_by(&[]), [json!({ "id": id, "name": "copy" })]);
    assert!(m.copies_lost_by(&super::super::unread::understood().into_iter().collect::<Vec<_>>()).is_empty());
    lab.end().await;
}

/// The guest reads with each tick of its clock, and stops for good if it is ever told of an error.
#[tokio::test(flavor = "multi_thread")]
async fn a_confined_copy_waits_for_its_base_and_never_sees_an_error() {
    async fn again(lab: &mut Lab) -> Arc<Manager> {
        lab.0.disconnect().await;
        // Translated: with KVM inside another machine, some processors leave this guest stuck at its start.
        lab.0 = Lab::open_as(&lab.1, "tcg".into(), |t| t.confine = crate::confine::Mode::Required);
        lab.0.adopt().await;
        lab.0.clone()
    }
    let mut lab = running().await;
    lab.guest(0, "write -P 0 0 512").await;
    for (at, byte) in READS_ALWAYS.iter().copied().enumerate().chain([(510, 0x55), (511, 0xaa)]).filter(|(_, b)| *b != 0) {
        lab.guest(0, &format!("write -P {byte} {at} 1")).await;
    }
    lab.0.stop(100).await.unwrap();
    let mut m = again(&mut lab).await;
    m.start(100).await.unwrap();
    let id = m.copy_running(100, copies(1, true), false).await.unwrap().0[0];
    let (e, first) = (m.entry(id).unwrap(), m.entry(100).unwrap());
    let rt = e.runtime().unwrap();
    assert_eq!(rt.confinement.unwrap().level, crate::confine::Level::Full);
    guest_goes_on_reading(&m, id, 3).await;

    // It ends, there cannot be another for a while, and what it will give then is bigger.
    m.resize_disk(100, 0, 3).await.unwrap();
    let busy = first.op.lock().await;
    readers(&m).into_iter().for_each(kill);
    let (following, start) = (tokio::spawn(m.clone().follow_arrivals()), Instant::now());
    let state = async |m: &Arc<Manager>| m.entry(id).unwrap().qmp("query-status", None).await.unwrap()["status"].clone();
    while state(&m).await != "io-error" {
        assert!(start.elapsed() < Duration::from_secs(90), "it does not pause: {:?} reads and failures", guest_reads(&m, id).await);
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(start.elapsed() > Duration::from_secs(15), "it waits before it gives up");
    m.refresh(&e).await;
    let said = e.problem.lock().unwrap().as_ref().unwrap().text.clone();
    assert!(said.starts_with("Waiting for the disk that it was copied from") && said.contains("goes on by itself"), "{said}");
    drop(busy);
    let mut since = Instant::now();
    while since.elapsed() < Duration::from_secs(6) {
        assert!(start.elapsed() < Duration::from_secs(180), "it does not go on: {:?}", e.sharing_view());
        if state(&m).await != "running" {
            since = Instant::now();
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    guest_goes_on_reading(&m, id, 3).await;
    assert_eq!(guest_reads(&m, id).await.1, 0, "the guest was told that it could not read");
    following.abort();
    let _ = following.await;
    drop((e, first));

    // The next service, and once more.
    m = again(&mut lab).await;
    readers(&m).into_iter().for_each(kill);
    m.tend(&m.entry(id).unwrap()).await.unwrap();
    guest_goes_on_reading(&m, id, 3).await;
    assert_eq!((m.entry(id).unwrap().runtime().unwrap().pid, guest_reads(&m, id).await.1), (rt.pid, 0));
    separated(&m, id).await;
    guest_goes_on_reading(&m, id, 3).await;
    m.stop(100).await.unwrap();
    m.sweep_bases().await;
    m.delete(100).await.unwrap();
    guest_goes_on_reading(&m, id, 3).await;
    lab.end().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn it_is_on_its_networks_once_it_is_another_machine() {
    let lab = running().await;
    let m = lab.0.clone();
    let agent = Agent::new(Mood::Good).await;
    agent.state.lock().unwrap().renewed = Some("forgot=2\n".into());
    let id = m.copy_running(100, copies(1, false), false).await.unwrap().0[0];
    let e = m.entry(id).unwrap();
    *e.guest.fake.lock().unwrap() = Some(Line::Open(agent.endpoint()));
    m.start(id).await.unwrap();
    assert!(e.cards_are_out());
    let v = followed(&m, id).await;
    assert_eq!((&v["state"], &v["joined"]), (&json!("done"), &json!(true)), "{v}");
    assert!(agent.saw("guest-exec") && v["changed"].as_array().unwrap().len() == 3);
    // It was asked to restart by itself. Nothing in it answers that here.
    m.stop(id).await.unwrap();
    m.start(id).await.unwrap();
    assert!(!e.cards_are_out() && !ask(&m, id, "info network").await.contains("hub"));
    assert!(has_the_instant(&m, id).await);
    m.connect_isolated(id).await.unwrap();
    assert!(e.apart_view().is_none() && !m.vm_dir(id).join(FILE).exists());
    lab.end().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_copy_of_one_that_is_off_does_not_pass_for_it_either() {
    let lab = Lab::new().await;
    let m = lab.0.clone();
    let copy = async |v: Value| m.clone_vm(100, serde_json::from_value(v).unwrap()).await.unwrap();
    let alone = copy(json!({ "name": "alone" })).await;
    assert!(m.entry(alone).unwrap().apart_view().is_none(), "in NAT there is nobody else");
    {
        let e = m.entry(100).unwrap();
        let mut vm = e.vm();
        vm.settings.networks[0].network = crate::model::Network::Bridge { bridge: "br0".into(), tap: None };
        m.save(&e, vm).unwrap();
    }
    let own = json!({ "hostname": "b", "user": "ana", "password": "one two" });
    let configured = copy(json!({ "name": "configured", "guest": own })).await;
    assert!(m.entry(configured).unwrap().apart_view().is_none(), "it asks as itself");

    let (a, b, c) = (copy(json!({ "name": "a" })).await, copy(json!({ "name": "b" })).await, copy(json!({ "name": "c" })).await);
    let apart = |id| m.entry(id).unwrap().is_apart();
    assert!(apart(a) && apart(b) && apart(c));
    // Of only its disks anything can be made.
    m.set_template(a, true).await.unwrap();
    assert!(!apart(a) && !m.vm_dir(a).join(FILE).exists());
    let again = m.clone_vm(b, serde_json::from_value(json!({ "name": "again" })).unwrap()).await.unwrap();
    assert!(apart(again));
    // Whoever knows what it is connects it before its first start.
    m.connect_isolated(b).await.unwrap();
    assert!(!apart(b));

    let agent = Agent::new(Mood::Good).await;
    agent.state.lock().unwrap().renewed = Some(String::new());
    *m.entry(c).unwrap().guest.fake.lock().unwrap() = Some(Line::Open(agent.endpoint()));
    m.start(c).await.unwrap();
    assert!(m.entry(c).unwrap().cards_are_out() && ask(&m, c, "info network").await.contains("hub"));
    let v = followed(&m, c).await;
    assert_eq!((&v["state"], &v["joined"]), (&json!("done"), &json!(true)), "{v}");
    m.stop(c).await.unwrap();
    lab.end().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn one_restored_beside_its_original_does_not_pass_for_it() {
    let lab = Lab::new().await;
    let m = lab.0.clone();
    m.backup(100, false).await.unwrap();
    let in_nat = lab.newest().await["id"].as_str().unwrap().to_string();
    {
        let e = m.entry(100).unwrap();
        let mut vm = e.vm();
        vm.settings.networks[0].network = crate::model::Network::Bridge { bridge: "br0".into(), tap: None };
        m.save(&e, vm).unwrap();
    }
    tokio::time::sleep(Duration::from_millis(1100)).await;
    m.backup(100, false).await.unwrap();
    let backup = lab.newest().await["id"].as_str().unwrap().to_string();
    let restored = async |backup: &str, new_address| { let id = m.restore_backup(backup.into(), None, new_address, vec![]).await.unwrap(); m.entry(id).unwrap() };
    assert!(restored(&in_nat, true).await.apart_view().is_none());
    let v = restored(&backup, true).await.apart_view().unwrap();
    assert_eq!((&v["state"], &v["joined"], &v["why"]), (&json!("waiting"), &json!(false), &Value::Null));
    let same = restored(&backup, false).await;
    let v = same.apart_view().unwrap();
    assert!(v["state"] == "person" && v["why"].as_str().unwrap().contains("still exists on this node, as machine 100"), "{v}");
    m.connect_isolated(same.vm().id).await.unwrap();
    assert!(!same.is_apart());

    // Over the machine itself there is no other.
    m.put_back(backup.clone(), vec![], false).await.unwrap();
    m.keep_restored(100).await.unwrap();
    assert!(m.entry(100).unwrap().apart_view().is_none() && !m.entry(100).unwrap().is_apart());

    // Deleted here, nobody has to be asked, although a node does not answer.
    m.nodes.pair(crate::nodes::Peer { name: "far".into(), fingerprint: "ab".repeat(32), address: Some("127.0.0.1:1".into()) }).unwrap();
    m.delete(100).await.unwrap();
    let again = m.restore_backup(backup.clone(), Some(100), false, vec![]).await.unwrap();
    assert!(again == 100 && m.entry(100).unwrap().apart_view().is_none(), "nobody else is it");
    // As if it had gone to another node.
    std::fs::remove_file(lab.1.join("identities.json")).unwrap();
    let v = restored(&backup, true).await.apart_view().unwrap();
    assert!(v["state"] == "person" && v["why"].as_str().unwrap().contains("far did not say"), "{v}");
    lab.end().await;
}

/// With its own at once, cloud-init would begin again, without any network.
#[tokio::test(flavor = "multi_thread")]
async fn it_configures_itself_only_once_it_is_on_its_networks() {
    let lab = Lab::new().await;
    let m = lab.0.clone();
    let guest = |v: Value| Some(serde_json::from_value::<crate::seed::NewGuest>(v).unwrap());
    m.set_guest(100, guest(json!({ "hostname": "lab", "user": "ana", "password": "one two" }))).await.unwrap();
    m.start(100).await.unwrap();
    let id = m.copy_running(100, copies(1, true), false).await.unwrap().0[0];
    let of = |id: u32| serde_json::to_value(m.view(id).unwrap()).unwrap()["guest"]["instance_id"].as_str().unwrap().to_string();
    let sees = |what: String| std::fs::read(qemu::seed_path(&m.vm_dir(id))).unwrap().windows(what.len()).any(|w| w == what.as_bytes());
    assert!(of(id) != of(100) && sees(of(100)) && !sees(of(id)));
    let e = m.entry(id).unwrap();
    m.connect_isolated(id).await.unwrap();
    m.stop(id).await.unwrap();
    assert!(e.apart_view().unwrap()["connected"] == false, "it is not on them while it is off");
    m.start(id).await.unwrap();
    assert!(sees(of(id)) && !sees(of(100)) && e.apart_view().unwrap()["connected"] == true);

    // The address of the original is in what it will do then.
    let fixed = json!({ "hostname": "lab", "user": "ana", "network": { "mode": "static", "address": "192.0.2.5/24" } });
    m.stop(100).await.unwrap();
    m.set_guest(100, guest(fixed)).await.unwrap();
    m.start(100).await.unwrap();
    let agent = Agent::new(Mood::Good).await;
    agent.state.lock().unwrap().renewed = Some(String::new());
    let id = m.copy_running(100, copies(1, false), false).await.unwrap().0[0];
    *m.entry(id).unwrap().guest.fake.lock().unwrap() = Some(Line::Open(agent.endpoint()));
    m.start(id).await.unwrap();
    let v = followed(&m, id).await;
    assert!(v["state"] == "person" && v["why"].as_str().unwrap().starts_with("Its initial configuration has the fixed address"), "{v}");
    lab.end().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_person_decides_when_nobody_can_give_it_another_identity() {
    let lab = running().await;
    let m = lab.0.clone();
    for (renewed, why) in [(None, "could not give it"), (Some("fixed=/etc/netplan/a.yaml\n"), "fixed address")] {
        let agent = Agent::new(Mood::Good).await;
        agent.state.lock().unwrap().renewed = renewed.map(String::from);
        let id = m.copy_running(100, copies(1, false), false).await.unwrap().0[0];
        let e = m.entry(id).unwrap();
        *e.guest.fake.lock().unwrap() = Some(Line::Open(agent.endpoint()));
        m.start(id).await.unwrap();
        let v = followed(&m, id).await;
        assert!(v["state"] == "person" && v["joined"] == false && v["why"].as_str().unwrap().contains(why), "{v}");
        // Not even by being restarted.
        m.stop(id).await.unwrap();
        m.start(id).await.unwrap();
        assert!(e.cards_are_out() && m.set_template(id, true).await.is_err());
        m.connect_isolated(id).await.unwrap();
        assert!(e.cards_are_out() && !e.is_apart(), "from its next start");
        m.stop(id).await.unwrap();
        m.start(id).await.unwrap();
        assert!(!ask(&m, id, "info network").await.contains("hub"));
        m.stop(id).await.unwrap();
        m.delete(id).await.unwrap();
        // What it shared goes when it can: two of the same second would be the same.
        tokio::time::sleep(Duration::from_millis(1100)).await;
    }
    lab.end().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn what_a_cut_leaves_goes_and_what_cannot_be_read_is_not_taken_for_nothing() {
    let mut lab = running().await;
    let m = lab.0.clone();
    // A cut after taking it and before any copy was there.
    m.give_identity(&m.entry(100).unwrap()).unwrap();
    let name = base_name(m.entry(100).unwrap().vm().identity.as_deref().unwrap(), 1_700_000_000);
    m.note_base(100, &name).unwrap();
    { let e = m.entry(100).unwrap(); let _op = m.turn_of(&e).await.unwrap(); m.take_held(&e, &name).await.unwrap(); }
    m.sweep_bases().await;
    assert_eq!(names(&m).await, [(name.clone(), Some(0))], "not while it runs");
    assert!(m.snapshot_create(100, "copies-1").await.is_err() || !names(&m).await.is_empty());
    m.stop(100).await.unwrap();
    m.sweep_bases().await;
    assert!(names(&m).await.iter().all(|(n, _)| *n != name));

    m.start(100).await.unwrap();
    let id = m.copy_running(100, copies(1, false), false).await.unwrap().0[0];
    let note = m.vm_dir(id).join(arrive::JOURNAL);
    let good = std::fs::read(&note).unwrap();
    m.stop(100).await.unwrap();
    m.disconnect().await;
    drop(m);
    std::fs::write(&note, b"{").unwrap();
    lab.0 = Lab::open(&lab.1);
    lab.0.adopt().await;
    let m = lab.0.clone();
    m.sweep_bases().await;
    assert!(m.delete(100).await.is_err() && m.start(id).await.is_err());
    std::fs::write(&note, good).unwrap();
    m.disconnect().await;
    drop(m);
    lab.0 = Lab::open(&lab.1);
    lab.0.adopt().await;
    let m = lab.0.clone();
    m.start(id).await.unwrap();
    assert!(has_the_instant(&m, id).await);
    lab.end().await;
}

/// A folder of the node is a way out as much as a cable.
#[tokio::test(flavor = "multi_thread")]
async fn a_copy_does_not_see_the_folders_of_the_original() {
    let lab = running().await;
    let m = &lab.0;
    let folder = || crate::model::SharedFolder { name: "data".into(), write: true };
    m.entry(100).unwrap().vm.write().unwrap().settings.folders = Some(vec![folder()]);
    let (made, said) = m.copy_running(100, copies(1, false), false).await.unwrap();
    assert!(said.contains("without the folders of the node"), "{said}");
    assert_eq!(m.entry(made[0]).unwrap().vm().settings.folders, None);
    let no = m.set_folders(made[0], vec![folder()]).await.unwrap_err();
    assert!(no.message.contains("connect it first"), "{}", no.message);
}

/// Its drive gave an error while it was getting disks of its own: it goes on with what it shares, for ever.
#[tokio::test(flavor = "multi_thread")]
async fn one_whose_drive_failed_never_lets_go_of_what_it_shares() {
    let lab = running().await;
    let m = lab.0.clone();
    let id = m.copy_running(100, copies(1, true), false).await.unwrap().0[0];
    let e = m.entry(id).unwrap();
    fail_once(&m.vm_dir(id));
    m.separate(id).await.unwrap();
    let mut patience = Patience::default();
    while e.sharing_view().expect("it still shares")["spoiled"] != true {
        patience.look(e.sharing_view());
        m.tend(&e).await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    for again in 0..3 {
        for _ in 0..5 {
            m.tend(&e).await.unwrap();
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let v = e.sharing_view().unwrap();
        assert!(v["spoiled"] == true && v["trouble"].as_str().unwrap().contains("stays held"), "{again}: {v}");
        assert_eq!(names(&m).await[0].1, Some(1), "{again}: its base is still held");
        if e.runtime().is_some() {
            assert!(has_the_instant(&m, id).await, "{again}");
            m.stop(id).await.unwrap();
        } else {
            m.start(id).await.unwrap();
        }
    }
    if e.runtime().is_some() {
        m.stop(id).await.unwrap();
    }
    m.delete(id).await.unwrap();
    assert_eq!(names(&m).await[0].1, Some(0));
    lab.end().await;
}
