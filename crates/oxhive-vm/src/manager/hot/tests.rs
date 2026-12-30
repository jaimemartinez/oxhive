//! Real QEMUs with nothing to boot. A guest lets go of a device when it wants to; here it does when
//! it restarts, which is the other way in which QEMU takes it out.

use super::super::backup::tests::Lab;
use super::super::storage::tests::{Drives, message};
use super::*;
use crate::agent::Line;
use crate::agent::fake::{Agent, Mood};
use std::cell::RefCell;
use std::process::Stdio;
use tokio::process::Command;

thread_local!(static DIES: RefCell<Option<&'static str>> = const { RefCell::new(None) });

/// Whether the server of this test ends here, once.
pub(super) fn dies(at: &str) -> bool {
    DIES.with_borrow_mut(|d| d.take_if(|d| *d == at).is_some())
}

fn die(at: &'static str) {
    DIES.set(Some(at));
}

fn new_disk() -> NewDisk {
    NewDisk { size_gib: 1, ..Default::default() }
}

fn view(m: &Manager, id: u32) -> Value {
    serde_json::to_value(m.view(id).unwrap()).unwrap()
}

fn numbers(m: &Manager, id: u32) -> (Vec<u8>, Vec<u8>) {
    let vm = m.entry(id).unwrap().vm();
    ((0..vm.disks.len()).map(|i| vm.number(i) as u8).collect(), vm.detached.iter().map(|d| d.disk.number.unwrap()).collect())
}

/// Restarts the machine shortly after it is asked to let go of something, until this is dropped.
struct Obeys(tokio::task::JoinHandle<()>);

impl Obeys {
    fn new(e: &Arc<Entry>) -> Self {
        let e = e.clone();
        Self(tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_millis(200)).await;
                if !e.hot.leaving.lock().unwrap().is_empty() {
                    let _ = e.qmp("system_reset", None).await;
                }
            }
        }))
    }
}

impl Drop for Obeys {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// How large the disc in the drive is: a confined QEMU does not know the name of its file.
async fn disc_size(e: &Entry) -> Option<u64> {
    e.disc_drive().await.unwrap().unwrap().1["inserted"]["image"]["virtual-size"].as_u64()
}

/// The files that it was handed and has not given back.
async fn handed(e: &Entry) -> usize {
    if cfg!(target_os = "linux") { e.qmp("query-fdsets", None).await.unwrap().as_array().unwrap().len() } else { 0 }
}

/// Where the guest finds each device, by its PCI place.
async fn places(e: &Entry) -> Vec<String> {
    let said = e.console("info qtree".into()).await.unwrap();
    let mut out: Vec<String> = vec![];
    for l in said.lines().map(str::trim) {
        if let Some(dev) = l.strip_prefix("dev: ") {
            out.push(dev.to_string());
        } else if let Some(at) = l.strip_prefix("addr = ")
            && let Some(last) = out.last_mut()
        {
            *last = format!("{last} {at}");
        }
    }
    out.retain(|l| l.contains("dev-") && l.contains("virtio-blk-pci") || l.contains("virtio-net-pci") || ["e1000", "rtl8139", "vmxnet3"].iter().any(|k| l.starts_with(k)));
    out.sort();
    out
}

async fn content(m: &Manager, file: &Path, at: u64) -> u8 {
    use std::io::{Read, Seek, SeekFrom};
    let raw = m.data.join(format!("{}.raw", crate::auth::random_hex(4).unwrap()));
    qemu::img(&m.tools, ["convert".as_ref(), "-f".as_ref(), "qcow2".as_ref(), "-O".as_ref(), "raw".as_ref(), file.as_os_str(), raw.as_os_str()]).await.unwrap();
    let mut f = std::fs::File::open(&raw).unwrap();
    f.seek(SeekFrom::Start(at)).unwrap();
    let mut b = [0];
    f.read_exact(&mut b).unwrap();
    drop(f);
    std::fs::remove_file(raw).unwrap();
    b[0]
}

/// As if the server had been killed and started again.
async fn reopen(lab: &Lab) -> Arc<Manager> {
    lab.0.disconnect().await;
    let m = Lab::open(&lab.1);
    m.adopt().await;
    m
}

async fn settled(m: &Arc<Manager>, id: u32) {
    let e = m.entry(id).unwrap();
    let _op = e.op.lock().await;
    m.settle_held(&e).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_disk_comes_and_goes_while_it_runs() {
    let lab = Lab::new().await;
    let m = lab.0.clone();
    m.start(100).await.unwrap();
    let e = m.entry(100).unwrap();
    m.add_disk(100, new_disk()).await.unwrap();
    assert_eq!(numbers(&m, 100), (vec![0, 1, 2], vec![]));
    assert_eq!((&view(&m, 100)["serials"][1], &view(&m, 100)["serials"][2]), (&Value::Null, &json!("disk2")), "what it is called inside");
    lab.guest(2, "write -P 7 0 1M").await;
    // Those that cannot, and why.
    assert!(message(m.detach_disk(100, 0, true)).await.contains("first disk"));
    assert!(message(m.detach_disk(100, 1, true)).await.contains("SATA"));
    assert!(message(m.detach_disk(100, 9, true)).await.contains("does not exist"));
    let sata = NewDisk { size_gib: 1, bus: Bus::Sata, location: None, encrypted: None };
    assert!(message(m.add_disk(100, sata)).await.contains("SATA"));
    assert_eq!(numbers(&m, 100), (vec![0, 1, 2], vec![]), "nothing of the refused one stays");
    assert!(!disk_path(&m.vm_dir(100), 3).exists());

    // Its guest says nothing: it is still there, and it is known.
    assert!(message(m.detach_disk(100, 2, false)).await.contains("still connected"));
    assert_eq!((numbers(&m, 100), &view(&m, 100)["unsettled"]["leaving"]), ((vec![0, 1, 2], vec![]), &json!(["disk2"])));
    assert!(e.why_not_leave()[0].contains("disk2"));
    lab.guest(2, "write -P 8 1M 1M").await;
    // It goes when it restarts, and nobody has to ask again.
    e.qmp("system_reset", None).await.unwrap();
    for _ in 0..100 {
        m.refresh(&e).await;
        m.settle_devices_soon();
        if !e.vm().detached.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!((numbers(&m, 100), &view(&m, 100)["unsettled"]), ((vec![0, 1], vec![2]), &Value::Null));
    let file = disk_path(&m.vm_dir(100), 2);
    assert_eq!((content(&m, &file, 0).await, content(&m, &file, 1 << 20).await), (7, 8), "QEMU has let go of it, with everything written");
    assert!(e.why_not_leave()[0].contains("detached"));

    // Nobody deletes it by surprise.
    m.clean_leftovers().await;
    assert!(file.exists());
    m.attach_disk(100, 2, None).await.unwrap();
    lab.guest(2, "write -P 9 2M 1M").await;
    let obeys = Obeys::new(&e);
    m.detach_disk(100, 2, false).await.unwrap();
    drop(obeys);
    m.stop(100).await.unwrap();
    assert!(message(m.delete(100)).await.contains("detached disks"));
    assert_eq!(content(&m, &file, 2 << 20).await, 9);
    m.attach_disk(100, 2, None).await.unwrap();
    assert_eq!(numbers(&m, 100), (vec![0, 1, 2], vec![]));
    m.start(100).await.unwrap();
    let obeys = Obeys::new(&e);
    m.detach_disk(100, 2, false).await.unwrap();
    drop(obeys);
    m.delete_detached(100, 2).await.unwrap();
    m.clean_leftovers().await;
    assert!(!file.exists());
    m.stop(100).await.unwrap();
    m.delete(100).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_disk_is_connected_in_another_way_with_the_machine_off() {
    let lab = Lab::new().await;
    let m = lab.0.clone();
    let vm = || m.entry(100).unwrap().vm();
    let first = vm();
    m.start(100).await.unwrap();
    lab.guest(1, "write -P 7 0 1M").await;
    assert!(message(m.change_bus(100, 1, Bus::Virtio)).await.contains("shut it down"));
    // What waits for its next start goes on waiting.
    m.update(100, Settings { cores: first.settings.cores + 1, ..first.settings.clone() }, true).await.unwrap();
    m.stop(100).await.unwrap();
    m.change_bus(100, 1, Bus::Virtio).await.unwrap();
    let changed = vm();
    assert_eq!((changed.disks[1].bus, changed.number(1), changed.next.is_some()), (Bus::Virtio, 1, true));
    assert!(disk_path(&m.vm_dir(100), 1).exists());

    // It starts with it, the guest reads the same, and the others are where they were.
    m.start(100).await.unwrap();
    lab.guest(1, "read -P 7 0 1M").await;
    assert_eq!((vm().settings.cores, vm().disks[0].seat), (first.settings.cores + 1, first.disks[0].seat));
    assert_eq!(vm().settings.networks.iter().map(|c| c.seat).collect::<Vec<_>>(), first.settings.networks.iter().map(|c| c.seat).collect::<Vec<_>>());
    m.stop(100).await.unwrap();

    // Also the first one, and back again, as if nothing had happened.
    for bus in [Bus::Sata, Bus::Virtio] {
        m.change_bus(100, 0, bus).await.unwrap();
        m.start(100).await.unwrap();
        m.stop(100).await.unwrap();
    }
    m.change_bus(100, 1, Bus::Sata).await.unwrap();
    m.start(100).await.unwrap();
    lab.guest(1, "read -P 7 0 1M").await;
    m.stop(100).await.unwrap();
    assert_eq!((vm().disks[1].bus, vm().disks[1].seat), (Bus::Sata, None));

    m.detach_disk(100, 1, false).await.unwrap();
    assert!(message(m.change_bus(100, 1, Bus::Virtio)).await.contains("attach it first"));
    assert!(message(m.change_bus(100, 9, Bus::Virtio)).await.contains("does not exist"));
    m.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_rest_stays_where_it_was_afterwards() {
    let lab = Lab::new().await;
    let m = lab.0.clone();
    m.start(100).await.unwrap();
    let e = m.entry(100).unwrap();
    m.add_disk(100, new_disk()).await.unwrap();
    m.add_disk(100, new_disk()).await.unwrap();
    let _obeys = Obeys::new(&e);
    m.detach_disk(100, 2, false).await.unwrap();
    lab.guest(3, "write -P 3 0 1M").await;
    let (was, names) = (places(&e).await, numbers(&m, 100));
    assert_eq!((was.len(), names), (4, (vec![0, 1, 3], vec![2])), "{was:?}");
    m.stop(100).await.unwrap();
    m.start(100).await.unwrap();
    assert_eq!(places(&e).await, was);
    m.stop(100).await.unwrap();
    assert_eq!(content(&m, &disk_path(&m.vm_dir(100), 3), 0).await, 3);
    // A copy has the same ones, without what is detached.
    let copy = m.clone_vm(100, serde_json::from_value(json!({ "name": "copy" })).unwrap()).await.unwrap();
    assert_eq!(numbers(&m, copy), (vec![0, 1, 3], vec![]));
    m.start(copy).await.unwrap();
    assert_eq!(places(&m.entry(copy).unwrap()).await.len(), 4);
    m.stop(copy).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn dying_halfway_loses_no_disk() {
    let lab = Lab::new().await;
    lab.0.start(100).await.unwrap();
    die("plugged");
    assert_eq!(message(lab.0.add_disk(100, new_disk())).await, "dead");
    let file = disk_path(&lab.0.vm_dir(100), 2);
    lab.0.clean_leftovers().await;
    assert!(file.exists() && numbers(&lab.0, 100) == (vec![0, 1], vec![2]), "QEMU has it open, so nobody may delete it");
    // Without dying either: the same server finds out by itself.
    settled(&lab.0, 100).await;
    assert_eq!(numbers(&lab.0, 100), (vec![0, 1, 2], vec![]));
    let mut vm = lab.0.entry(100).unwrap().vm();
    let disk = vm.disks.pop().unwrap();
    vm.detached.push(Detached { disk, since: 0 });
    lab.0.save(&lab.0.entry(100).unwrap(), vm).unwrap();
    let m = reopen(&lab).await;
    settled(&m, 100).await;
    assert_eq!(numbers(&m, 100), (vec![0, 1, 2], vec![]), "QEMU has it, so the machine does too");

    let e = m.entry(100).unwrap();
    let obeys = Obeys::new(&e);
    die("unplugged");
    assert_eq!(message(m.detach_disk(100, 2, false)).await, "dead");
    drop(obeys);
    m.disconnect().await;
    let m = Lab::open(&lab.1);
    m.adopt().await;
    settled(&m, 100).await;
    assert_eq!(numbers(&m, 100), (vec![0, 1], vec![2]));
    assert!(disk_path(&m.vm_dir(100), 2).exists());
    m.stop(100).await.unwrap();
    m.disconnect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_disk_goes_to_another_machine_whole_or_not_at_all() {
    for at in ["none", "renamed", "given"] {
        let lab = Lab::new().await;
        let m = lab.0.clone();
        let other = m.create(None, serde_json::from_value(json!({ "name": "other", "cores": 1, "memory_mib": 64 })).unwrap(), vec![new_disk()]).await.unwrap();
        m.start(100).await.unwrap();
        m.start(other).await.unwrap();
        m.add_disk(100, new_disk()).await.unwrap();
        lab.guest(2, "write -P 5 0 1M").await;
        {
            let _obeys = Obeys::new(&m.entry(100).unwrap());
            m.detach_disk(100, 2, false).await.unwrap();
        }
        assert!(message(m.attach_disk(100, 2, Some(999))).await.contains("not exist"));
        die(at);
        let gave = m.attach_disk(100, 2, Some(other)).await;
        let m = if at == "none" { gave.unwrap(); m } else {
            assert_eq!(gave.unwrap_err().message, "dead");
            // It may also fail without dying, and then the cleaning goes on.
            m.hold(m.being_given()).unwrap();
            m.clean_leftovers().await;
            assert!(disk_path(&m.vm_dir(other), 1).exists(), "{at}: it is the only copy");
            for id in [100, other] {
                assert!(message(m.delete(id)).await.contains(if m.entry(id).unwrap().runtime().is_some() { "" } else { "being given" }), "{at}");
                assert!(m.require_none_given(id).is_err(), "{at}");
            }
            let m = reopen(&lab).await;
            assert_eq!((numbers(&m, 100), numbers(&m, other)), ((vec![0, 1], vec![]), (vec![0], vec![1])), "{at}");
            m.attach_disk(other, 1, None).await.unwrap();
            m
        };
        DIES.set(None);
        assert_eq!((numbers(&m, 100), numbers(&m, other)), ((vec![0, 1], vec![]), (vec![0, 1], vec![])), "{at}");
        m.stop(other).await.unwrap();
        m.clean_leftovers().await;
        assert_eq!(content(&m, &disk_path(&m.vm_dir(other), 1), 0).await, 5, "{at}");
        assert!(!disk_path(&m.vm_dir(100), 2).exists() && !m.data.join("handing.json").exists(), "{at}");
        m.stop(100).await.unwrap();
        m.disconnect().await;
    }
}

/// Every step of giving a disk to another machine, in order.
const GIFT: [&str; 4] = ["written", "renamed", "given", "taken"];

/// Every disk file there is, wherever it is.
fn all_files(d: &Drives) -> Vec<PathBuf> {
    let vms = std::fs::read_dir(d.lab.1.join("vms")).unwrap().flat_map(|dir| std::fs::read_dir(dir.unwrap().path()).unwrap()).map(|f| f.unwrap().path());
    let mut all: Vec<_> = vms.filter(|f| f.extension().is_some_and(|x| x == "qcow2")).chain(d.files("a")).chain(d.files("b")).collect();
    all.sort();
    all
}

/// Each file is there once and is of exactly one machine, and the one that was given is whole.
async fn nothing_is_lost(d: &Drives, m: &Arc<Manager>, step: &str) {
    m.clean_leftovers().await;
    let mut known: Vec<_> = m.entries().iter().map(|e| e.vm()).flat_map(|v| v.every_disk().map(|(n, disk)| m.file_of(v.id, n, disk).unwrap()).collect::<Vec<_>>()).collect();
    known.sort();
    assert_eq!((known.len(), &known), (4, &all_files(d)), "{step}");
    // As it was written, without a process for each file.
    let whole = known.iter().filter(|f| std::fs::read(f).unwrap().chunks(4096).filter(|c| c.iter().all(|b| *b == 5)).count() == 256).count();
    assert_eq!(whole, 1, "{step}");
}

/// The server dies at each step, and the one that starts again also dies at each step that it
/// reaches. In the data folder, where the file changes its name, and in a location, where it does not.
#[tokio::test(flavor = "multi_thread")]
async fn a_gift_survives_dying_at_any_step() {
    for place in [None, Some("a")] {
        for first in GIFT {
            for second in std::iter::once("none").chain(GIFT) {
                let step = format!("{place:?}, {first}, then {second}");
                let d = Drives::new().await;
                let m = d.lab.0.clone();
                let other = d.machine("other", &[None]).await;
                m.add_disk(100, NewDisk { size_gib: 1, location: place.map(Into::into), ..Default::default() }).await.unwrap();
                let raw = d.lab.1.join("five.raw");
                std::fs::write(&raw, vec![5; 1 << 20]).unwrap();
                let file = m.disk_file(&m.entry(100).unwrap().vm(), 2).unwrap();
                qemu::img(&m.tools, ["convert".as_ref(), "-f".as_ref(), "raw".as_ref(), "-O".as_ref(), "qcow2".as_ref(), raw.as_os_str(), file.as_os_str()]).await.unwrap();
                m.detach_disk(100, 2, false).await.unwrap();
                nothing_is_lost(&d, &m, "before").await;

                die(first);
                assert_eq!(message(m.attach_disk(100, 2, Some(other))).await, "dead", "{step}");
                assert!(m.data.join("handing.json").exists(), "{step}");
                m.disconnect().await;
                if second != "none" {
                    die(second);
                    let m = Lab::open(&d.lab.1);
                    assert!(DIES.with_borrow(|d| d.is_none()), "{step}: it did not get there");
                    assert!(m.data.join("handing.json").exists(), "{step}");
                    assert!(message(m.delete(other)).await.contains("being given"), "{step}");
                    // What this one cleans before it is stopped must not matter.
                    m.clean_leftovers().await;
                    assert_eq!(all_files(&d).len(), 4, "{step}");
                    m.disconnect().await;
                }
                let m = Lab::open(&d.lab.1);
                assert!(!m.data.join("handing.json").exists(), "{step}");
                nothing_is_lost(&d, &m, &step).await;
                assert_eq!((numbers(&m, 100), numbers(&m, other)), ((vec![0, 1], vec![]), (vec![0], vec![1])), "{step}");
                // And it can be used where it is now.
                m.attach_disk(other, 1, None).await.unwrap();
                nothing_is_lost(&d, &m, &step).await;
                // One more start has nothing left to do.
                m.disconnect().await;
                let m = Lab::open(&d.lab.1);
                assert_eq!((numbers(&m, 100), numbers(&m, other)), ((vec![0, 1], vec![]), (vec![0, 1], vec![])), "{step}");
                nothing_is_lost(&d, &m, &step).await;
                m.disconnect().await;
            }
        }
    }
}

/// Does one step with the disks of a machine and stays there until the whole computer is without power: see
/// `tests/real/suspended_cut.py`. In the points that are not of `dies`, the person has already been told that it is done.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "only run by the trial that cuts the power"]
async fn held_with_its_disks_until_the_power_goes() {
    let said = std::env::var("OXHIVE_CUT").expect("where to stay, and where the disk is");
    let (point, place) = said.split_once(' ').unwrap();
    // `die` keeps it for as long as the program lasts.
    let point: &'static str = point.to_string().leak();
    let place = (place != "data").then_some(place);
    let new = || NewDisk { size_gib: 1, location: place.map(Into::into), ..Default::default() };
    let d = Drives::new().await;
    let m = d.lab.0.clone();
    let mut other = if point == "created" { 0 } else { d.machine("other", &[None]).await };
    m.start(100).await.unwrap();
    if !["created", "added", "plugged"].contains(&point) {
        m.add_disk(100, new()).await.unwrap();
        // As a system that writes a file and is told that it is kept.
        d.lab.guest(2, "write -P 5 0 1M").await;
        d.lab.guest(2, "flush").await;
    }
    let obeys = Obeys::new(&m.entry(100).unwrap());
    if point == "gave" || GIFT.contains(&point) {
        m.detach_disk(100, 2, false).await.unwrap();
    }
    // Only what comes now is looked at.
    assert!(std::process::Command::new("sync").status().unwrap().success());
    match point {
        "created" => other = d.machine("other", &[place]).await,
        "added" => m.add_disk(100, new()).await.unwrap(),
        "detached" => m.detach_disk(100, 2, false).await.unwrap(),
        "gave" => m.attach_disk(100, 2, Some(other)).await.unwrap(),
        _ => {
            die(point);
            let dead = match point {
                "plugged" => m.add_disk(100, new()).await,
                "unplugged" => m.detach_disk(100, 2, false).await,
                _ => m.attach_disk(100, 2, Some(other)).await,
            };
            assert_eq!(dead.unwrap_err().message, "dead", "{point}");
        }
    }
    drop(obeys);
    println!("HELD {point} {other} {}", d.lab.1.display());
    std::future::pending::<()>().await;
}

/// With what the one before said, once the power is back.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "only run by the trial that cuts the power"]
async fn its_disks_after_the_power_is_back() {
    let said = std::env::var("OXHIVE_CUT").expect("what was said before the cut");
    let mut words = said.splitn(3, ' ');
    let mut next = || words.next().expect("the point, the other machine and the folder");
    let (point, other, data) = (next(), next().parse::<u32>().unwrap(), PathBuf::from(next()));
    let drives = data.with_extension("drives");
    let m = Lab::open(&data);
    m.adopt().await;
    let (mine, its) = (numbers(&m, 100), numbers(&m, other));
    println!("the machine has {mine:?} and the other one {its:?}");
    assert!(m.entries().iter().all(|e| e.runtime().is_none()), "nothing runs after a power cut");
    assert!(!data.join("handing.json").exists());
    m.clean_leftovers().await;

    // Each file is there once and is of exactly one machine, and it is a disk.
    let mut known: Vec<_> = m.entries().iter().map(|e| e.vm()).flat_map(|v| v.every_disk().map(|(n, disk)| m.file_of(v.id, n, disk).unwrap()).collect::<Vec<_>>()).collect();
    let (mut all, mut folders) = (vec![], vec![data.join("vms"), drives.clone()]);
    while let Some(dir) = folders.pop() {
        for f in std::fs::read_dir(dir).unwrap().map(|f| f.unwrap().path()) {
            if f.is_dir() { folders.push(f) } else if f.extension().is_some_and(|x| x == "qcow2") { all.push(f) }
        }
    }
    known.sort();
    all.sort();
    assert_eq!(known, all);
    for f in &known {
        let said = Command::new("qemu-img").args(["check", "-f", "qcow2"]).arg(f).output().await.unwrap();
        // 3: some of its space was asked for and not used yet, which is what a power cut leaves in any image.
        assert!(matches!(said.status.code(), Some(0 | 3)), "{}: {}", f.display(), String::from_utf8_lossy(&said.stderr));
    }

    let whole = |detached: &[u8], disks: &[u8]| (disks.to_vec(), detached.to_vec());
    match point {
        "created" => assert_eq!((&mine, &its), (&whole(&[], &[0, 1]), &whole(&[], &[0]))),
        "added" => assert_eq!((&mine, &its), (&whole(&[], &[0, 1, 2]), &whole(&[], &[0]))),
        "plugged" | "detached" => assert_eq!((&mine, &its), (&whole(&[2], &[0, 1]), &whole(&[], &[0]))),
        // Nobody was told yet, so either of them.
        "unplugged" => assert!(mine == whole(&[2], &[0, 1]) || mine == whole(&[], &[0, 1, 2]), "{mine:?}"),
        "gave" => assert_eq!((&mine, &its), (&whole(&[], &[0, 1]), &whole(&[], &[0, 1]))),
        _ => assert_eq!((&mine, &its), (&whole(&[], &[0, 1]), &whole(&[1], &[0]))),
    }
    let (owner, number) = if point == "gave" || GIFT.contains(&point) { (other, 1) } else { (100, 2) };
    if !["created", "added", "plugged"].contains(&point) {
        let vm = m.entry(owner).unwrap().vm();
        let file = vm.every_disk().find(|(n, _)| *n == number).map(|(n, disk)| m.file_of(owner, n, disk).unwrap()).unwrap();
        for at in [0, (1 << 20) - 1] {
            assert_eq!(content(&m, &file, at).await, 5, "what its system had been told was kept");
        }
    }
    // And they can be used.
    for (id, loose) in [(100, mine.1), (other, its.1)] {
        for n in loose {
            m.attach_disk(id, n.into(), None).await.unwrap();
        }
        m.start(id).await.unwrap();
        m.stop(id).await.unwrap();
    }
    std::fs::remove_dir_all(&data).unwrap();
    std::fs::remove_dir_all(&drives).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_disk_in_use_is_not_taken_out_without_being_sure() {
    let (lab, agent) = (Lab::new().await, Agent::new(Mood::Good).await);
    let m = lab.0.clone();
    m.start(100).await.unwrap();
    let e = m.entry(100).unwrap();
    *e.guest.fake.lock().unwrap() = Some(Line::Open(agent.endpoint()));
    m.add_disk(100, new_disk()).await.unwrap();
    assert!(message(m.detach_disk(100, 2, false)).await.contains("using it in /srv"));
    assert_eq!(view(&m, 100)["unsettled"], Value::Null, "it was not even asked");
    // An agent that does not tell the disks, and one that does not answer: it is not known.
    agent.state.lock().unwrap().mounts = Some(json!([{ "name": "vdb", "mountpoint": "/srv/more", "type": "ext4", "disk": [{ "bus-type": "virtio" }] }]));
    assert!(message(m.detach_disk(100, 2, false)).await.contains("not known whether this one is in use"));
    agent.set(Mood::Stuck);
    assert!(message(m.detach_disk(100, 2, false)).await.contains("not known whether its system is using it"));
    agent.set(Mood::Good);
    assert_eq!(view(&m, 100)["unsettled"], Value::Null, "nor now");
    m.command(100, "stop").await.unwrap();
    assert!(message(m.detach_disk(100, 2, true)).await.contains("paused"));
    m.command(100, "cont").await.unwrap();
    let _obeys = Obeys::new(&e);
    m.detach_disk(100, 2, true).await.unwrap();
    m.stop(100).await.unwrap();
}

/// The agent of Gentoo answers without the serial number of any disk, and one that was mounted was taken out.
#[test]
fn a_disk_that_the_agent_does_not_name_may_be_in_use() {
    let at = |bus: i32, slot: i32| json!({ "bus-type": "virtio", "bus": 0, "unit": 0, "target": 0, "pci-controller": { "domain": 0, "bus": bus, "slot": slot, "function": 0 } });
    let fs = |at: &str, kind: &str, name: &str, disk: Value| json!({ "mountpoint": at, "type": kind, "name": name, "disk": disk });
    let said = |l: &[Value]| may_be_in_use(&json!(l), "disk1", 4);
    let root = fs("/", "xfs", "vda3", json!([at(0, 3)]));
    // The disk of the system is in a place of its own, so it is not this one.
    assert_eq!(said(&[root.clone(), fs("/snap/a", "squashfs", "loop0", json!([])), fs("/mnt/b", "ext4", "loop1", json!([])), fs("/cd", "iso9660", "sr0", json!([{ "bus-type": "sata" }]))]), None);
    // In a port, or in what an older agent says of it: the port.
    for one in [at(2, 0), at(0, 9), json!({ "bus-type": "virtio" }), json!({ "serial": "", "bus-type": "virtio" }), json!({ "pci-controller": { "domain": -1, "bus": -1, "slot": -1, "function": -1 } })] {
        let why = said(&[root.clone(), fs("/srv/more", "ext4", "vdb", json!([one]))]).unwrap();
        assert!(why.contains("on which disk it has /srv/more,") && why.contains("not known whether"), "{why}");
    }
    assert!(said(&[fs("/pool", "ext4", "dm-0", json!([]))]).is_some());
    assert!(said(&[fs("/pool", "ext4", "dm-0", json!([{ "serial": "disk2" }, at(3, 0)]))]).is_some(), "one of its two disks is not known");
    // With their names there is no doubt.
    let named = |n: &str| json!([{ "serial": n, "pci-controller": { "domain": 0, "bus": 2, "slot": 0, "function": 0 } }]);
    assert_eq!(said(&[fs("/", "ext4", "vda1", named("disk0")), fs("/srv", "ext4", "vdc", named("disk2"))]), None);
    let why = said(&[fs("/x", "ext4", "vdc", json!([at(3, 0)])), fs("/srv", "ext4", "vdb", named("disk1"))]).unwrap();
    assert!(why.starts_with("Its system is using it in /srv."), "{why}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_disk_grows_while_it_runs() {
    let lab = Lab::new().await;
    let m = lab.0.clone();
    m.start(100).await.unwrap();
    m.resize_disk(100, 0, 3).await.unwrap();
    let e = m.entry(100).unwrap();
    assert_eq!(e.block_devices(2).await.unwrap()[0].size, 3 << 30);
    // If we die before writing it down, QEMU knows.
    let mut vm = e.vm();
    vm.disks[0].size_gib = 1;
    m.save(&e, vm).unwrap();
    settled(&m, 100).await;
    assert_eq!(e.vm().disks[0].size_gib, 3);
    m.stop(100).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn settings_change_now_or_wait_and_it_says_which() {
    let lab = Lab::new().await;
    let m = lab.0.clone();
    std::fs::write(m.iso_dir().join("other.iso"), vec![0; 4096]).unwrap();
    let e = m.entry(100).unwrap();
    let free = { let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); l.local_addr().unwrap().port() };
    let mut s = e.vm().settings;
    // A confined one can only publish the ports it started with, but whenever it is asked to.
    s.networks[0].network = serde_json::from_value(json!({ "mode": "user", "forwards": [{ "host": free, "guest": 23 }] })).unwrap();
    m.update(100, s.clone(), false).await.unwrap();
    m.start(100).await.unwrap();
    s.boot = Boot::Cdrom;
    s.iso = Some("other.iso".into());
    s.networks[0].network = serde_json::from_value(json!({ "mode": "user", "forwards": [{ "host": free, "guest": 22 }] })).unwrap();
    s.networks.push(serde_json::from_value(json!({ "mode": "user" })).unwrap());
    let plan = m.preview(100, s.clone()).await.unwrap();
    let when = |now: bool| plan["changes"].as_array().unwrap().iter().filter(|c| c["now"] == now).map(|c| c["text"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    assert_eq!(when(false), ["boots first from the disc"]);
    assert_eq!(when(true).len(), 3, "{plan}");
    assert_eq!(e.vm().settings.iso.as_deref(), Some("gone.iso"), "asking changes nothing");

    m.change(100, s.clone()).await.unwrap();
    let vm = e.vm();
    assert_eq!((vm.settings.boot, vm.settings.networks.len(), vm.settings.iso.as_deref()), (Boot::Disk, 3, Some("other.iso")));
    assert_eq!((vm.next.as_ref().unwrap().boot, view(&m, 100)["changes"].clone()), (Boot::Cdrom, json!(["boots first from the disc"])));
    std::net::TcpStream::connect(("127.0.0.1", free)).expect("the port is published");
    assert_eq!(disc_size(&e).await, Some(4096));

    // One that fails does not stop the others, and is not forgotten.
    let mut s = vm.next.clone().unwrap();
    s.networks[0].network = serde_json::from_value(json!({ "mode": "user" })).unwrap();
    m.change(100, s.clone()).await.unwrap();
    assert!(std::net::TcpStream::connect(("127.0.0.1", free)).is_err(), "the old one is closed");
    let _busy = std::net::TcpListener::bind(("127.0.0.1", free)).unwrap();
    s.networks[0].network = serde_json::from_value(json!({ "mode": "user", "forwards": [{ "host": free, "guest": 22 }] })).unwrap();
    s.iso = None;
    let said = message(m.change(100, s)).await;
    assert!(said.contains("in use") && said.contains("no disc"), "{said}");
    assert!(e.vm().settings.iso.is_none() && e.vm().next.is_some());
    assert!(e.disc_drive().await.unwrap().unwrap().1["inserted"].is_null());

    // What it was made with stays while it runs, and it is said before and after.
    let mut s = e.vm().settings;
    s.networks.remove(1);
    let plan = m.preview(100, s.clone()).await.unwrap();
    assert!(plan["changes"][0]["now"] == false && plan["changes"][0]["why"].as_str().unwrap().contains("since the machine was made"), "{plan}");
    assert!(m.change(100, s).await.unwrap().unwrap().starts_with("From its next start"));
    assert_eq!((e.vm().settings.networks.len(), e.vm().next.unwrap().networks.len()), (3, 2));
    m.update(100, e.vm().settings, true).await.unwrap();

    // Taking out one that was added needs the guest.
    let mut s = e.vm().settings;
    s.networks.remove(2);
    let said = message(m.change(100, s.clone())).await;
    assert!(said.contains("network card 3 taken out") && said.contains("still connected"), "{said}");
    assert_eq!(e.vm().settings.networks.len(), 3);
    // Its network is not there: the card stays where it was.
    #[cfg(target_os = "linux")]
    {
        let _obeys = Obeys::new(&e);
        let (before, mut s) = (e.vm().settings.networks, e.vm().settings);
        s.networks[2].network = serde_json::from_value(json!({ "mode": "bridge", "bridge": "nothing0" })).unwrap();
        let said = message(m.change(100, s.clone())).await;
        assert!(said.contains("goes on as it was"), "{said}");
        let slots = |all: &[crate::model::Card]| all.iter().map(|c| (c.slot, c.network.clone())).collect::<Vec<_>>();
        assert_eq!((slots(&e.vm().settings.networks), slots(&e.vm().next.unwrap().networks)), (slots(&before), slots(&s.networks)));
        assert_eq!(places(&e).await.iter().filter(|p| p.contains("net")).count(), 3);
        m.update(100, Settings { networks: before, ..s }, true).await.unwrap();
        assert!(e.vm().next.is_none());
    }
    let mut s = e.vm().settings;
    s.networks.remove(2);
    {
        let _obeys = Obeys::new(&e);
        m.change(100, s).await.unwrap();
    }
    let vm = e.vm();
    assert_eq!((vm.settings.networks.iter().map(|c| c.slot.unwrap()).collect::<Vec<_>>(), vm.next.is_none()), (vec![0, 1], true));
    assert_eq!(places(&e).await.iter().filter(|p| p.contains("net")).count(), 2);
    let was = places(&e).await;
    m.stop(100).await.unwrap();
    m.start(100).await.unwrap();
    assert_eq!(places(&e).await, was);
    m.stop(100).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_card_that_is_not_virtio_waits_for_the_machine_to_be_off_and_goes_on_with_its_memory() {
    let lab = Lab::new().await;
    let m = lab.0.clone();
    m.start(100).await.unwrap();
    let e = m.entry(100).unwrap();
    let was = e.vm().settings;
    let mut s = was.clone();
    s.networks[0].model = Some(crate::model::CardModel::E1000);
    s.networks.push(serde_json::from_value(json!({ "mode": "user", "model": "e1000e" })).unwrap());
    let plan = m.preview(100, s.clone()).await.unwrap();
    let all = plan["changes"].as_array().unwrap();
    assert_eq!(all.iter().map(|c| c["text"].as_str().unwrap()).collect::<Vec<_>>(), ["network card 1 is Intel e1000 instead of VirtIO", "a new network card (Intel e1000e) in NAT"]);
    assert!(all.iter().all(|c| c["now"] == false && c["why"].as_str().unwrap().contains("waits for it to be off")), "{plan}");
    assert!(m.change(100, s).await.unwrap().unwrap().starts_with("From its next start"));
    assert_eq!(e.vm().settings.networks, was.networks);
    let before = places(&e).await;
    m.stop(100).await.unwrap();
    m.start(100).await.unwrap();
    assert!(e.vm().next.is_none() && e.vm().settings.networks.iter().filter(|c| c.is_emulated()).count() == 2);
    let after = places(&e).await;
    assert_eq!((after.iter().filter(|p| p.contains("e1000")).count(), after.len()), (2, before.len() + 1), "{after:?}");
    // Its published ports change while it runs, as with the other.
    let free = { let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); l.local_addr().unwrap().port() };
    let mut s = e.vm().settings;
    s.networks[1].network = serde_json::from_value(json!({ "mode": "user", "forwards": [{ "host": free, "guest": 22 }] })).unwrap();
    let plan = m.preview(100, s).await.unwrap();
    assert!(plan["changes"][0]["text"] == "other published ports in network card 2", "{plan}");
    let mut s = e.vm().settings;
    s.networks.remove(1);
    let plan = m.preview(100, s).await.unwrap();
    assert!(plan["changes"][0]["now"] == false, "{plan}");
    // Its state goes with the memory.
    m.suspend(100).await.unwrap();
    m.start(100).await.unwrap();
    assert_eq!(places(&e).await, after);
    // And that of the others.
    m.stop(100).await.unwrap();
    let mut s = e.vm().settings;
    for (c, model) in s.networks.iter_mut().zip(["rtl8139", "vmxnet3"]) {
        c.model = Some(serde_json::from_value(json!(model)).unwrap());
    }
    m.change(100, s).await.unwrap();
    m.start(100).await.unwrap();
    let after = places(&e).await;
    assert!(["rtl8139", "vmxnet3"].iter().all(|k| after.iter().any(|p| p.starts_with(k))), "{after:?}");
    m.suspend(100).await.unwrap();
    m.start(100).await.unwrap();
    assert_eq!(places(&e).await, after);
    m.stop(100).await.unwrap();
    lab.end().await;
}

/// With a real QEMU, which has to take their state back from the memory that it wrote.
#[tokio::test(flavor = "multi_thread")]
async fn disks_keep_the_controller_that_they_had_in_another_platform() {
    let lab = Lab::new().await;
    let m = lab.0.clone();
    let e = m.entry(100).unwrap();
    assert!(message(m.change_bus(100, 0, Bus::Pvscsi)).await.contains("only for the disks that a machine brings"));
    m.save(&e, Vm { controllers: vec![Bus::Pvscsi], ..e.vm() }).unwrap();
    m.change_bus(100, 0, Bus::Pvscsi).await.unwrap();
    m.change_bus(100, 1, Bus::Pvscsi).await.unwrap();
    let seats: Vec<_> = e.vm().disks.iter().map(|d| d.seat).collect();
    assert!(seats.iter().all(|s| matches!(s, Some(Seat::Fixed(_)))) && seats[0] != seats[1]);
    m.start(100).await.unwrap();
    let there = async || {
        let said = e.console("info qtree".into()).await.unwrap();
        ["dev: pvscsi, id \"scsi-disk0\"", "dev: pvscsi, id \"scsi-disk1\"", "dev: scsi-hd, id \"dev-disk0\"", "dev: scsi-hd, id \"dev-disk1\""].iter().all(|k| said.contains(k))
    };
    assert!(there().await);
    assert_eq!(view(&m, 100)["serials"], json!(["disk0", "disk1"]));
    assert!(view(&m, 100)["stays"][1].as_str().unwrap().contains("another platform"));
    assert!(message(m.detach_disk(100, 1, true)).await.contains("another platform"));
    assert!(message(m.add_disk(100, NewDisk { size_gib: 1, bus: Bus::Pvscsi, ..Default::default() })).await.contains("only for the disks that a machine brings"));
    m.suspend(100).await.unwrap();
    m.start(100).await.unwrap();
    assert!(there().await);
    m.stop(100).await.unwrap();
    // Out and in again with it off, with a place of its own.
    m.detach_disk(100, 1, false).await.unwrap();
    m.attach_disk(100, 1, None).await.unwrap();
    assert_eq!((e.vm().disks[1].bus, e.vm().disks[1].seat.is_some()), (Bus::Pvscsi, true));
    m.start(100).await.unwrap();
    assert!(there().await);
    m.stop(100).await.unwrap();
    m.change_bus(100, 0, Bus::Virtio).await.unwrap();
    m.start(100).await.unwrap();
    m.stop(100).await.unwrap();
    assert!(e.vm().controllers.contains(&Bus::Pvscsi));
    lab.end().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_disc_goes_in_and_out() {
    let lab = Lab::new().await;
    let m = lab.0.clone();
    std::fs::write(m.iso_dir().join("other.iso"), vec![0; 4096]).unwrap();
    m.start(100).await.unwrap();
    let e = m.entry(100).unwrap();
    for iso in [Some("other.iso"), None, Some("gone.iso"), Some("other.iso"), None] {
        m.set_disc(100, iso.map(Into::into), false).await.unwrap();
        let size = iso.map(|i| if i == "other.iso" { 4096 } else { 512 });
        assert_eq!((disc_size(&e).await, e.vm().settings.iso.as_deref()), (size, iso));
    }
    let nodes = e.qmp("query-named-block-nodes", None).await.unwrap().to_string();
    assert!(!nodes.contains(".iso") && !nodes.contains("disc-") && handed(&e).await == 0, "nothing keeps them open");
    assert!(m.set_disc(100, Some("never.iso".into()), false).await.is_err());
    assert!(m.set_disc(100, Some("../x.iso".into()), false).await.is_err());
    m.stop(100).await.unwrap();
    m.set_disc(100, Some("other.iso".into()), false).await.unwrap();
    m.start(100).await.unwrap();
    m.set_disc(100, None, false).await.unwrap();
    m.stop(100).await.unwrap();
}

/// Nothing of what is added was there when it started, so it could not open it by itself.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn a_confined_machine_is_handed_what_is_added() {
    let lab = Lab::new().await;
    let m = lab.0.clone();
    m.add_disk(100, new_disk()).await.unwrap();
    m.start(100).await.unwrap();
    lab.guest(2, "write -P 6 0 1M").await;
    m.stop(100).await.unwrap();
    m.set_template(100, true).await.unwrap();
    let id = m.clone_vm(100, serde_json::from_value(json!({ "name": "linked", "linked": true })).unwrap()).await.unwrap();
    m.detach_disk(id, 2, false).await.unwrap();
    m.start(id).await.unwrap();
    let e = m.entry(id).unwrap();
    let report = e.runtime().unwrap().confinement.unwrap();
    assert!(report.level != Level::None, "{report:?}");

    // One that is made from the disk of a template, which it never saw.
    m.attach_disk(id, 2, None).await.unwrap();
    assert_eq!(handed(&e).await, 2, "the disk and the one of the template");
    e.qmp("human-monitor-command", Some(json!({ "command-line": "qemu-io disk2 \"write -P 4 1M 1M\"" }))).await.unwrap();
    // It goes to another file, of which it was not told either, and is there to be backed up.
    let far = lab.1.with_extension("far");
    std::fs::create_dir(&far).unwrap();
    m.add_location("far", far.to_str().unwrap()).await.unwrap();
    m.move_disk(id, 2, Some("far".into())).await.unwrap();
    assert_eq!(handed(&e).await, 2, "those of the old one were given back");
    m.backup(id, false).await.unwrap();
    m.add_disk(id, new_disk()).await.unwrap();
    {
        let _obeys = Obeys::new(&e);
        m.detach_disk(id, 2, false).await.unwrap();
        m.detach_disk(id, 3, false).await.unwrap();
    }
    assert_eq!(handed(&e).await, 0);
    let file = m.file_of(id, 2, &e.vm().detached.iter().find(|d| d.disk.number == Some(2)).unwrap().disk).unwrap();
    assert_eq!((content(&m, &file, 0).await, content(&m, &file, 1 << 20).await), (6, 4));
    m.stop(id).await.unwrap();

    // Without a door to the network from the start there is none later.
    let settings = json!({ "name": "alone", "cores": 1, "memory_mib": 64, "networks": [] });
    let alone = m.create(None, serde_json::from_value(settings).unwrap(), vec![new_disk()]).await.unwrap();
    m.start(alone).await.unwrap();
    let mut s = m.entry(alone).unwrap().vm().settings;
    s.networks.push(serde_json::from_value(json!({ "mode": "user" })).unwrap());
    let plan = m.preview(alone, s.clone()).await.unwrap();
    assert!(plan["changes"][0]["now"] == false && plan["changes"][0]["why"].as_str().unwrap().contains("confined"), "{plan}");
    let said = m.change(alone, s).await.unwrap().unwrap();
    assert!(said.starts_with("From its next start"), "{said}");
    m.stop(alone).await.unwrap();
    m.start(alone).await.unwrap();
    assert_eq!(m.entry(alone).unwrap().vm().settings.networks.len(), 1);
    let mut s = m.entry(alone).unwrap().vm().settings;
    s.networks[0].network = serde_json::from_value(json!({ "mode": "user", "forwards": [{ "host": 45871, "guest": 22 }] })).unwrap();
    let plan = m.preview(alone, s).await.unwrap();
    assert_eq!(plan["changes"][0]["now"] == false, report.landlock.is_some_and(|v| v >= 4), "{plan}");
    m.stop(alone).await.unwrap();
    std::fs::remove_dir_all(far).unwrap();
}

/// The kernel keeps what a confined QEMU was allowed to touch while it runs, whatever it is called and even
/// if nobody has it open.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn what_a_running_machine_no_longer_has_takes_no_space() {
    use super::super::storage::{When, discard, tests::watched};
    use std::os::unix::fs::MetadataExt;
    let d = Drives::new().await;
    let m = d.lab.0.clone();
    std::fs::write(m.iso_dir().join("big.iso"), vec![1; 4 << 20]).unwrap();
    m.set_disc(100, Some("big.iso".into()), false).await.unwrap();
    m.add_disk(100, new_disk()).await.unwrap();
    // So that what is written is in the files that it has when it starts.
    m.start(100).await.unwrap();
    for disk in [0, 2] {
        d.lab.fill(disk, 7, 8).await;
    }
    let e = m.entry(100).unwrap();
    let report = e.runtime().unwrap().confinement.unwrap();
    assert!(report.level != Level::None, "{report:?}");
    let files = [disk_path(&m.vm_dir(100), 0), disk_path(&m.vm_dir(100), 2), m.iso_dir().join("big.iso")];
    let seen = files.each_ref().map(|f| watched(f));
    // Blocks of 512 bytes, and whether it has a name.
    let left = |i: usize| seen[i].metadata().map(|f| (f.blocks(), f.nlink())).unwrap();
    assert!((0..3).all(|i| left(i).0 >= 4 << 11 && left(i).1 == 1));

    m.move_disk(100, 0, Some("a".into())).await.unwrap();
    m.clean_leftovers().await;
    {
        let _obeys = Obeys::new(&e);
        m.detach_disk(100, 2, false).await.unwrap();
    }
    m.delete_detached(100, 2).await.unwrap();
    m.clean_leftovers().await;
    m.set_disc(100, None, false).await.unwrap();
    discard(&files[2], When::After).unwrap();
    for (i, file) in files.iter().enumerate() {
        assert!(!file.exists() && left(i).0 < 64 && left(i).1 == 0, "{}: {:?}", file.display(), left(i));
    }
    assert!(m.entry(100).unwrap().is_on());

    // As if the server had died between emptying the old one and deleting it.
    std::fs::write(&files[0], b"").unwrap();
    let old = m.hold(vec![Manager::spot(100, 0, &None, false)]).unwrap();
    std::mem::forget(old);
    m.stop(100).await.unwrap();
    m.disconnect().await;
    let second = Lab::open(&d.lab.1);
    second.clean_leftovers().await;
    let now = second.disk_file(&second.entry(100).unwrap().vm(), 0).unwrap();
    assert!(!files[0].exists() && now.starts_with(d.root.0.join("a")), "{}", now.display());
    assert_eq!(content(&second, &now, 0).await, 7);
    second.disconnect().await;
}

/// Nothing here takes memory, as in a system without the driver. The processors QEMU adds by itself.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn processors_are_added_and_memory_only_if_it_is_taken() {
    let lab = Lab::new().await;
    let m = lab.0.clone();
    m.start(100).await.unwrap();
    let e = m.entry(100).unwrap();
    let shape = e.vm().shape.unwrap();
    if shape.cores < 2 {
        panic!("this test needs a computer with two processors");
    }
    assert!(shape.memory_mib == 64 && shape.more_mib >= 128, "{shape:?}");
    let mut s = e.vm().settings;
    (s.cores, s.memory_mib) = (2, 128);
    let said = message(m.change(100, s)).await;
    assert!(said.contains("does not take more memory") && said.contains("Changed: 2 cores instead of 1"), "{said}");
    assert_eq!(e.qmp("query-cpus-fast", None).await.unwrap().as_array().unwrap().len(), 2);
    let vm = e.vm();
    assert_eq!((vm.settings.cores, vm.settings.memory_mib, vm.next.unwrap().memory_mib), (2, 64, 128));
    assert_eq!(e.more_memory().await.unwrap(), (0, 0), "nothing stays asked for");

    // Fewer, or more than fit, wait.
    for (cores, mib) in [(1, 64), (shape.cores + 1, 64), (2, 64 + shape.more_mib + 2), (2, 63), (2, 65)] {
        let new = Settings { cores, memory_mib: mib, ..e.vm().settings };
        assert_eq!(m.preview(100, new).await.map(|p| p["changes"][0]["now"].clone()).unwrap_or(json!(false)), json!(false), "{cores} {mib}");
    }
    // What was done and not written down is found out.
    let mut vm = e.vm();
    vm.settings.cores = 1;
    m.save(&e, vm).unwrap();
    settled(&m, 100).await;
    assert_eq!(e.vm().settings.cores, 2);
    // Its disks keep the queues they had, also those connected now, or it could not move.
    m.add_disk(100, new_disk()).await.unwrap();
    assert_eq!(queues(&e).await, ["1", "1"]);
    m.stop(100).await.unwrap();
    // Those that start afresh do not inherit them.
    assert_eq!((e.vm().shape.unwrap().queues, e.vm().settings.cores), (1, 2));
    m.backup(100, false).await.unwrap();
    let restored = m.restore_backup(lab.newest().await["id"].as_str().unwrap().into(), None, false, vec![]).await.unwrap();
    let copy = m.clone_vm(100, serde_json::from_value(json!({ "name": "copy" })).unwrap()).await.unwrap();
    for id in [restored, copy, 100] {
        m.start(id).await.unwrap();
        let e = m.entry(id).unwrap();
        assert_eq!((queues(&e).await, e.vm().shape.unwrap().queues), (vec!["2".to_string(); 2], 2), "{id}");
        // What was waiting is only for the machine where it was asked for.
        let mib = if id == 100 { 128 } else { 64 };
        assert_eq!((e.vm().shape.unwrap().memory_mib, e.vm().settings.memory_mib), (mib, mib), "{id}");
        m.stop(id).await.unwrap();
    }
}

/// Those that QEMU gave to each VirtIO disk.
#[cfg(target_os = "linux")]
async fn queues(e: &Entry) -> Vec<String> {
    let said = e.console("info qtree".into()).await.unwrap();
    let mut disk = false;
    let mut found = vec![];
    for line in said.lines().map(str::trim) {
        if line.starts_with("dev: ") {
            disk = line.starts_with("dev: virtio-blk-device");
        } else if let Some(n) = line.strip_prefix("num-queues = ").filter(|_| disk) {
            found.push(n.split_whitespace().next().unwrap().to_string());
        }
    }
    found
}

/// What waited for its turn while the machine was deleted does not touch the one that has its number now.
#[tokio::test(flavor = "multi_thread")]
async fn what_waited_leaves_alone_another_machine_with_the_same_number() {
    let lab = Lab::new().await;
    let m = lab.0.clone();
    m.detach_disk(100, 1, false).await.unwrap();
    let old = m.entry(100).unwrap();
    let turn = old.op.lock().await;
    let s = Settings { name: "changed".into(), ..old.vm().settings };
    let waiting = [
        tokio::spawn({ let m = m.clone(); async move { m.detach_disk(100, 0, false).await } }),
        tokio::spawn({ let m = m.clone(); async move { m.attach_disk(100, 1, None).await } }),
        tokio::spawn({ let m = m.clone(); async move { m.delete_detached(100, 1).await } }),
        tokio::spawn({ let m = m.clone(); async move { m.add_disk(100, new_disk()).await } }),
        tokio::spawn({ let m = m.clone(); async move { m.set_disc(100, None, false).await } }),
        tokio::spawn({ let m = m.clone(); async move { m.change(100, s).await.map(|_| ()) } }),
    ];
    tokio::time::sleep(Duration::from_millis(500)).await;
    let vm = Vm { settings: Settings { name: "another".into(), ..old.vm().settings }, ..old.vm() };
    let new = Entry::new(vm.clone(), None);
    m.save(&new, vm).unwrap();
    m.vms.write().unwrap().insert(100, new.clone());
    let config = m.vm_dir(100).join("config.json");
    let before = std::fs::read(&config).unwrap();
    drop(turn);
    for w in waiting {
        let said = message(async { w.await.unwrap() }).await;
        assert!(said.contains("does not exist"), "{said}");
    }
    assert_eq!(std::fs::read(&config).unwrap(), before);
    // Whoever asks now does reach it.
    m.attach_disk(100, 1, None).await.unwrap();
    assert_eq!(numbers(&m, 100), (vec![0, 1], vec![]));
}

/// A port that somebody has is said before it is saved, and not when the machine is off and has to start.
#[tokio::test(flavor = "multi_thread")]
async fn a_port_in_use_is_refused_before_anything_changes() {
    let lab = Lab::new().await;
    let m = lab.0.clone();
    let make = async |name: &str| m.create(None, serde_json::from_value(json!({ "name": name, "cores": 1, "memory_mib": 64, "networks": [{ "mode": "user" }] })).unwrap(), vec![]).await.unwrap();
    let (one, two) = (make("one").await, make("two").await);
    let busy = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = busy.local_addr().unwrap().port();
    let with = |id: u32| {
        let mut s = m.entry(id).unwrap().vm().settings;
        s.networks[0].network = serde_json::from_value(json!({ "mode": "user", "forwards": [{ "host": port, "guest": 80 }] })).unwrap();
        s
    };
    let check = |id: u32| m.check_node_ports(&m.view(id).unwrap(), &with(id)).map_err(|e| e.message);
    assert_eq!(check(one).unwrap_err(), format!("Host port {port} is in use: choose another one"));
    // What it has already is not looked at: it may be itself who has it.
    m.update(one, with(one), false).await.unwrap();
    check(one).unwrap();
    // Two that never run together may have the same.
    check(two).unwrap();
    m.start(two).await.unwrap();
    assert!(check(two).is_err());
    drop(busy);
    // Another test that is starting a program at that moment holds a copy of it until the program begins.
    let limit = Instant::now() + Duration::from_secs(10);
    while check(two).is_err() && Instant::now() < limit {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    check(two).unwrap();
    m.stop(two).await.unwrap();
}

/// What is there when a machine is made has no port, so its system has no way to take it out. In a copy it is in the same places.
#[tokio::test(flavor = "multi_thread")]
async fn a_new_machine_has_nothing_in_its_ports() {
    let lab = Lab::new().await;
    let m = lab.0.clone();
    let settings = json!({ "name": "new", "cores": 1, "memory_mib": 64, "networks": [{ "mode": "user" }, { "mode": "user" }] });
    let id = m.create(None, serde_json::from_value(settings).unwrap(), vec![new_disk(), new_disk()]).await.unwrap();
    let copy = m.clone_vm(id, serde_json::from_value(json!({ "name": "copy", "linked": false })).unwrap()).await.unwrap();
    let (vm, other) = (m.entry(id).unwrap().vm(), m.entry(copy).unwrap().vm());
    assert!(vm.disks.iter().map(|d| d.seat).chain(vm.settings.networks.iter().map(|c| c.seat)).all(|s| matches!(s, Some(Seat::Fixed(_)))), "{vm:?}");
    assert_eq!((other.disks[1].seat, other.settings.networks[1].seat, other.shape.unwrap().rooted), (vm.disks[1].seat, vm.settings.networks[1].seat, true));
    assert_eq!((view(&m, id)["serials"].clone(), &view(&m, id)["stays"][1]), (json!(["disk0", "disk1"]), &json!(THERE)));

    m.start(id).await.unwrap();
    let e = m.entry(id).unwrap();
    let had = places(&e).await;
    assert_eq!(had.len(), 4);
    // The first bus is the root. Whatever is in a port says another one.
    let said = e.console("info pci".into()).await.unwrap();
    let behind = |said: &str| said.lines().filter(|l| l.trim_start().starts_with("Bus ") && !l.trim_start().starts_with("Bus  0,")).count();
    assert_eq!(behind(&said), 0, "{said}");
    assert!(message(m.detach_disk(id, 1, true)).await.contains("since the machine was made"));
    // What is added goes to a port, and comes out.
    m.add_disk(id, new_disk()).await.unwrap();
    assert!(Seat::is_port(e.vm().disks[2].seat) && view(&m, id)["stays"][2].is_null());
    {
        let _obeys = Obeys::new(&e);
        m.detach_disk(id, 2, false).await.unwrap();
    }
    m.stop(id).await.unwrap();
    m.start(id).await.unwrap();
    assert_eq!(places(&e).await, had);
    m.stop(id).await.unwrap();
}

/// What QEMU really has, and not only what it is asked for: whatever it would add by itself is a door that nobody chose.
#[tokio::test(flavor = "multi_thread")]
async fn a_new_machine_has_no_device_that_nobody_chose() {
    let lab = Lab::new().await;
    let m = lab.0.clone();
    m.start(100).await.unwrap();
    let e = m.entry(100).unwrap();
    let said = e.console("info qtree".into()).await.unwrap();
    let mut all: Vec<_> = said.lines().filter_map(|l| l.trim().strip_prefix("dev: ")).filter_map(|l| l.split(',').next()).collect();
    all.sort();
    all.dedup();
    // Of the board, of the processor, and then what we ask for.
    let known = ["ICH9 SMB", "ICH9-LPC", "ICH9-SMB", "acpi-ged", "cfi.pflash01", "fw_cfg_io", "hpet", "i8042", "i8257", "ich9-ahci", "ioapic", "isa-i8259", "isa-pcspk", "isa-pit", "kvm-i8259", "kvm-ioapic", "kvm-pit", "kvmclock", "kvmvapic", "mc146818rtc", "mch", "port92", "ps2-kbd", "ps2-mouse", "q35-pcihost", "smbus-eeprom",
        "VGA", "ide-cd", "ide-hd", "isa-serial", "pcie-root-port", "qemu-xhci", "usb-hub", "usb-tablet", "virtconsole", "virtio-balloon-device", "virtio-balloon-pci", "virtio-blk-device", "virtio-blk-pci", "virtio-mem", "virtio-mem-pci",
        "virtio-net-device", "virtio-net-pci", "virtio-serial-device", "virtio-serial-pci", "virtserialport"];
    let other: Vec<_> = all.iter().filter(|d| !known.contains(d)).collect();
    assert!(other.is_empty(), "{other:?} of {all:?}");
    m.stop(100).await.unwrap();
}

/// Every device of the root bus, with its place, of a QEMU that does not run.
async fn root_bus(m: &Manager, vm: &Vm) -> Vec<String> {
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let accel = [std::env::var("OXHIVE_TEST_ACCEL").unwrap_or("tcg".into())];
    let at = qmp::Endpoint::Tcp(port);
    let mut cmd = Command::new(&m.tools.system);
    cmd.args(build_args(vm, &m.vm_dir(vm.id), &m.drives(vm).await.unwrap(), &m.iso_dir(), &at, &accel, None));
    cmd.arg("-S").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).kill_on_drop(true);
    let mut child = cmd.spawn().unwrap();
    let (mut c, asked) = (qmp::Connection::default(), Instant::now());
    let said = loop {
        match c.execute(&at, "human-monitor-command", Some(json!({ "command-line": "info pci" }))).await {
            Ok(v) => break v,
            // It takes a moment to listen.
            Err(_) if asked.elapsed() < Duration::from_secs(60) && child.try_wait().unwrap().is_none() => tokio::time::sleep(Duration::from_millis(100)).await,
            Err(e) => {
                let _ = child.kill().await;
                panic!("{e:#}: {}", String::from_utf8_lossy(&child.wait_with_output().await.unwrap().stderr));
            }
        }
    };
    c.close();
    child.kill().await.unwrap();
    let text = said.as_str().unwrap().to_string();
    let lines: Vec<_> = text.lines().map(str::trim).collect();
    let found: Vec<_> = lines.windows(2).filter(|l| l[0].starts_with("Bus ")).map(|l| l.join(" ")).collect();
    assert!(!found.is_empty(), "{text}");
    found
}

/// Windows would ask to be activated again, and Linux would call its network cards something else.
#[tokio::test(flavor = "multi_thread")]
async fn updating_moves_no_device_of_the_machines_there_were() {
    let lab = Lab::new().await;
    let m = lab.0.clone();
    m.add_disk(100, new_disk()).await.unwrap();
    let e = m.entry(100).unwrap();
    // As the earlier versions wrote it.
    let mut old = Vm { shape: None, ..e.vm() };
    old.disks.iter_mut().for_each(|d| (d.seat, d.number) = (None, None));
    old.settings.networks.iter_mut().for_each(|c| c.seat = None);
    old.settings.give_back = None;
    m.save(&e, old.clone()).unwrap();
    let before = root_bus(&m, &old).await;
    m.start(100).await.unwrap();
    m.stop(100).await.unwrap();
    let now = e.vm();
    assert_eq!(now.shape, m.shape_for(&now));
    let after = root_bus(&m, &now).await;
    assert_eq!(before.iter().filter(|d| !after.contains(d)).collect::<Vec<_>>(), Vec::<&String>::new(), "{after:#?}");
    let new: Vec<_> = after.iter().filter(|d| !before.contains(d)).collect();
    let (ports, other): (Vec<_>, Vec<_>) = new.into_iter().partition(|d| d.contains("PCI bridge"));
    assert!(ports.len() == 4 && other.iter().all(|d| d.contains("device  11")), "{other:#?}");
}

/// A machine starts with few places, and the more that it gets move nothing of what it had.
#[tokio::test(flavor = "multi_thread")]
async fn one_that_fills_its_places_has_more_when_it_starts_again() {
    let lab = Lab::new().await;
    let m = lab.0.clone();
    m.start(100).await.unwrap();
    let e = m.entry(100).unwrap();
    assert_eq!(e.vm().shape.unwrap().ports, 4);
    let mut added = 0;
    let said = loop {
        match m.add_disk(100, new_disk()).await {
            Ok(_) => added += 1,
            Err(x) => break x.message,
        }
        assert!(added <= 4);
    };
    // With the two that it was made with, which take none. The last place is for a card.
    assert!(added == 3 && said.contains("At most 5 disks"), "{added}: {said}");
    let card = || serde_json::from_value(json!({ "mode": "user" })).unwrap();
    let mut s = e.vm().settings;
    s.networks.push(card());
    m.change(100, s).await.unwrap();
    assert!(matches!(e.vm().settings.networks.last().unwrap().seat, Some(Seat::Port(_))));
    assert_eq!(e.vm().every_disk().filter(|(_, d)| d.seat == Some(Seat::Port(4))).count(), 0);
    let mut s = e.vm().settings;
    s.networks.push(card());
    assert!(m.preview(100, s.clone()).await.unwrap()["changes"][0]["why"].as_str().unwrap().contains("no place left"));
    let had = places(&e).await;
    m.stop(100).await.unwrap();
    let bus = root_bus(&m, &e.vm()).await;
    m.start(100).await.unwrap();
    assert_eq!((e.vm().shape.unwrap().ports, places(&e).await), (16, had));
    m.change(100, s).await.unwrap();
    assert!(Seat::is_port(e.vm().settings.networks.last().unwrap().seat) && m.view(100).unwrap().is_running());
    m.stop(100).await.unwrap();
    let now = root_bus(&m, &e.vm()).await;
    // The one of a bridge also says how many there are behind it, which is not where it is.
    let at = |l: &[String]| l.iter().map(|d| d.split(&[':', ','][..]).take(3).collect::<String>()).collect::<Vec<_>>();
    assert!(at(&bus).iter().all(|d| at(&now).contains(d)), "{bus:#?} {now:#?}");
    // It does not lose them when it has less.
    for (n, _) in e.vm().every_disk().map(|(n, d)| (n, d.clone())).collect::<Vec<_>>().into_iter().rev().take(added) {
        m.detach_disk(100, n, false).await.unwrap();
    }
    m.start(100).await.unwrap();
    assert_eq!(e.vm().shape.unwrap().ports, 16);
}

#[tokio::test(flavor = "multi_thread")]
async fn one_started_by_an_earlier_version_changes_at_its_next_start() {
    let lab = Lab::new().await;
    let m = lab.0.clone();
    m.start(100).await.unwrap();
    let e = m.entry(100).unwrap();
    m.save(&e, Vm { shape: None, ..e.vm() }).unwrap();
    for text in [message(m.add_disk(100, new_disk())).await, { let mut s = e.vm().settings; s.networks.push(serde_json::from_value(json!({ "mode": "user" })).unwrap()); m.preview(100, s).await.unwrap()["changes"][0]["why"].as_str().unwrap().to_string() }] {
        assert!(text.contains("earlier version"), "{text}");
    }
    assert_eq!(numbers(&m, 100), (vec![0, 1], vec![]));
    m.stop(100).await.unwrap();
    m.start(100).await.unwrap();
    m.add_disk(100, new_disk()).await.unwrap();
    m.stop(100).await.unwrap();
}

#[test]
fn a_few_blocks_that_the_guest_cannot_empty_are_not_a_fault() {
    assert!(given_enough(0, 0) && given_enough(0, 6) && given_enough(256, 272));
    assert!(!given_enough(0, 18) && !given_enough(256, 254) && !given_enough(256, 0), "more than those, or less than it was given");
}

/// Debian 12 sees the memory that it is given and leaves it off. Nobody here takes any, so only what is asked of the agent is tried.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn the_agent_turns_on_the_memory_that_was_given_and_no_other() {
    let (lab, agent) = (Lab::new().await, Agent::new(Mood::Good).await);
    let m = lab.0.clone();
    m.start(100).await.unwrap();
    let e = m.entry(100).unwrap();
    assert_eq!(m.light_memory(&e).await, None, "without an agent it is not known");
    *e.guest.fake.lock().unwrap() = Some(Line::Open(agent.endpoint()));
    assert_eq!(m.light_memory(&e).await, None, "nor with one that does not know what that is");
    let all = e.qmp("query-memory-devices", None).await.unwrap();
    let first = all[0]["data"]["memaddr"].as_u64().unwrap().div_ceil(128 << 20);
    let blocks = [(0, true), (1, false), (first, true), (first + 1, false), (first + 2, false)];
    agent.state.lock().unwrap().blocks = blocks.into();
    assert_eq!(m.light_memory(&e).await, Some(384));
    assert_eq!(agent.state.lock().unwrap().blocks, [(0, true), (1, false), (first, true), (first + 1, true), (first + 2, true)].into(), "what was off before is of somebody else");
    {
        let mut s = agent.state.lock().unwrap();
        s.blocks.insert(first + 1, false);
        s.stuck = vec![first + 1];
    }
    assert_eq!(m.light_memory(&e).await, Some(256), "the one that does not turn on does not count");
    m.stop(100).await.unwrap();
}

/// What is there and turned off is not said to be in use.
#[test]
fn memory_that_is_off_is_not_in_use() {
    let h = Hot::default();
    let noted = |on: Option<u64>, asked, given| {
        *h.lit_mib.lock().unwrap() = on;
        h.note_memory(2048, asked, given);
        h.memory_in_use()
    };
    assert_eq!([noted(None, 512, 512), noted(Some(512), 512, 512), noted(Some(640), 520, 520)], [None; 3], "whole blocks may be more than what was given");
    assert_eq!([noted(Some(0), 512, 512), noted(Some(128), 512, 512), noted(Some(512), 512, 256)], [Some(2048), Some(2176), Some(2304)]);
    assert_eq!(noted(Some(512), 0, 128), Some(2176), "asked back, and not given yet");
}

/// Its agent turns them on, so there is nothing to do inside.
#[test]
fn new_processors_and_memory_are_only_warned_about_without_an_agent() {
    let vm: Vm = serde_json::from_value(json!({ "id": 100, "disks": [], "shape": { "cores": 8 }, "settings": { "name": "a", "cores": 1, "memory_mib": 64 } })).unwrap();
    let rt = Runtime { status: "running".into(), ..serde_json::from_value(json!({ "pid": 1, "qmp": { "tcp": 1 } })).unwrap() };
    let new = Settings { cores: 2, ..vm.settings.clone() };
    let said = |agent| differences(&vm, &new, true, Some(&rt), &[], agent).remove(0).text;
    assert_eq!(said(true), "2 cores instead of 1");
    assert!(said(false).contains("without the guest agent"), "{}", said(false));
    let vm = Vm { shape: Some(Shape { memory_mib: 64, more_mib: 1024, ..Default::default() }), ..vm.clone() };
    let said = |from: u64, to: u64, agent| {
        let vm = Vm { settings: Settings { memory_mib: from, ..vm.settings.clone() }, ..vm.clone() };
        differences(&vm, &Settings { memory_mib: to, ..vm.settings.clone() }, true, Some(&rt), &[], agent).remove(0).text
    };
    assert_eq!((said(64, 128, true).as_str(), said(128, 64, false).as_str()), ("128 MiB of memory instead of 64 MiB", "64 MiB of memory instead of 128 MiB"));
    assert!(said(64, 128, false).contains("without the guest agent, it may have to be turned on inside"));
}

/// What is not said here would be saved and never reach the machine, without a word.
#[test]
fn whoever_adds_a_setting_says_what_it_does_to_a_running_machine() {
    let vm: Vm = serde_json::from_value(json!({ "id": 100, "disks": [], "settings": { "name": "a", "cores": 1, "memory_mib": 64 } })).unwrap();
    let old = vm.settings.clone();
    // Without `..`, so that a new one does not compile until it is here.
    let Settings { name: _, cores, memory_mib, arch: _, iso: _, firmware: _, boot: _, secure_boot, tpm, networks: _, autostart: _, screen, system: _, os: _, tags: _, note: _, resources: _, give_back: _, nested: _, processor: _, folders } = old.clone();
    let of = |s: Settings| differences(&vm, &s, true, None, &[], false).len();
    for (what, new) in [
        ("cores", Settings { cores: cores + 1, ..old.clone() }),
        ("memory", Settings { memory_mib: memory_mib + 64, ..old.clone() }),
        ("disc", Settings { iso: Some("a.iso".into()), ..old.clone() }),
        ("firmware", Settings { firmware: Firmware::Uefi, ..old.clone() }),
        ("boot", Settings { boot: crate::model::Boot::Cdrom, ..old.clone() }),
        ("secure boot", Settings { secure_boot: !secure_boot, ..old.clone() }),
        ("TPM", Settings { tpm: !tpm, ..old.clone() }),
        ("cards", Settings { networks: vec![], ..old.clone() }),
        ("screen", Settings { screen: crate::model::Seen { sound: !screen.sound, ..screen }, ..old.clone() }),
        ("system", Settings { system: crate::model::System::Windows, ..old.clone() }),
        ("virtual machines inside", Settings { nested: Some(false), ..old.clone() }),
        ("processor", Settings { processor: Some("shared".into()), ..old.clone() }),
        ("folders", Settings { folders: folders.xor(Some(vec![])), ..old.clone() }),
    ] {
        assert_eq!(of(new), 1, "{what}");
    }
    // These are of the node, not of what runs. The processor cannot change.
    let labels = Settings { name: "b".into(), autostart: Some(Default::default()), tags: vec!["t".into()], note: "n".into(), os: Some("debian".into()), resources: Some(crate::resources::Resources { cpu_limit: Some(100), ..Default::default() }), ..old.clone() };
    assert_eq!((of(labels), of(old)), (0, 0));
}

/// The one that receives cannot be read when the server comes back, halfway.
#[tokio::test(flavor = "multi_thread")]
async fn a_gift_waits_for_the_machine_that_cannot_be_read() {
    for at in GIFT {
        let lab = Lab::new().await;
        let m = lab.0.clone();
        let named = |name: &str| serde_json::from_value::<Settings>(json!({ "name": name, "cores": 1, "memory_mib": 64 })).unwrap();
        let other = m.create(None, named("other"), vec![new_disk()]).await.unwrap();
        let third = m.create(None, named("third"), vec![new_disk()]).await.unwrap();
        m.detach_disk(100, 1, false).await.unwrap();
        m.detach_disk(third, 0, false).await.unwrap();
        die(at);
        assert_eq!(message(m.attach_disk(100, 1, Some(other))).await, "dead", "{at}");
        m.disconnect().await;
        let file = m.vm_dir(other).join("config.json");
        let good = std::fs::read(&file).unwrap();
        std::fs::write(&file, b"{").unwrap();

        let m = Lab::open(&lab.1);
        m.clean_leftovers().await;
        assert!([(100, 1), (other, 1)].iter().any(|(id, n)| disk_path(&m.vm_dir(*id), *n).exists()), "{at}");
        // The others go on with theirs, but there is one journal.
        m.attach_disk(third, 0, None).await.unwrap();
        m.detach_disk(third, 0, false).await.unwrap();
        for said in [message(m.attach_disk(third, 0, Some(100))).await, message(m.delete(100)).await] {
            assert!(said.contains(&format!("files of machine {other} can be read")), "{at}: {said}");
        }
        m.read_again().await;
        assert!(m.data.join("handing.json").exists(), "{at}");

        std::fs::write(&file, &good).unwrap();
        m.read_again().await;
        assert!(!m.data.join("handing.json").exists(), "{at}");
        assert_eq!((numbers(&m, 100), numbers(&m, other)), ((vec![0], vec![]), (vec![0], vec![1])), "{at}");
        assert!(disk_path(&m.vm_dir(other), 1).exists() && !disk_path(&m.vm_dir(100), 1).exists(), "{at}");
        m.disconnect().await;
    }
}

/// An old copy of a configuration still has the disk that was given.
#[tokio::test(flavor = "multi_thread")]
async fn a_disk_is_never_of_two_machines() {
    let d = Drives::new().await;
    let lab = &d.lab;
    let m = lab.0.clone();
    let other = m.create(None, serde_json::from_value(json!({ "name": "other", "cores": 1, "memory_mib": 64 })).unwrap(), vec![new_disk()]).await.unwrap();
    m.add_disk(100, NewDisk { size_gib: 1, location: Some("a".into()), ..Default::default() }).await.unwrap();
    let file = m.vm_dir(100).join("config.json");
    let old = std::fs::read(&file).unwrap();
    m.detach_disk(100, 2, false).await.unwrap();
    die("written");
    assert_eq!(message(m.attach_disk(100, 2, Some(other))).await, "dead");
    m.disconnect().await;
    let new = std::fs::read(&file).unwrap();
    let third = m.create(None, serde_json::from_value(json!({ "name": "third", "cores": 1, "memory_mib": 64 })).unwrap(), vec![new_disk()]).await.unwrap();

    // Halfway: it is not finished, and nobody else has it.
    std::fs::write(&file, &old).unwrap();
    let m = Lab::open(&lab.1);
    assert!(m.data.join("handing.json").exists() && numbers(&m, other) == (vec![0], vec![]));
    m.detach_disk(third, 0, false).await.unwrap();
    m.attach_disk(third, 0, None).await.unwrap();
    assert!(message(m.delete(other)).await.contains("old copy"));
    m.disconnect().await;
    std::fs::write(&file, &new).unwrap();
    let m = Lab::open(&lab.1);
    assert!(!m.data.join("handing.json").exists());
    m.disconnect().await;

    // Finished: neither starts until it is known whose it is.
    let good = std::fs::read(&file).unwrap();
    std::fs::write(&file, &old).unwrap();
    let m = Lab::open(&lab.1);
    for id in [100, other] {
        assert!(message(m.start(id)).await.contains("have the same disk"));
    }
    m.read_again().await;
    assert!(m.entry(100).unwrap().require_read().is_err());
    std::fs::write(&file, &good).unwrap();
    // Whichever is looked at first.
    m.read_again().await;
    m.read_again().await;
    assert!([100, other].iter().all(|id| m.entry(*id).unwrap().require_read().is_ok()));
    m.disconnect().await;
}
