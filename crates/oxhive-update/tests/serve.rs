#![cfg(target_os = "linux")]
//! The service over its socket, without installing anything: that is tried in packaging/trial.

use oxhive_update::client::ask;
use oxhive_update::proto::{Ask, Fault, Job, Phase, Release, Status};
use oxhive_update::serve::{Settings, Updater};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

const LIMIT: Duration = Duration::from_secs(10);

fn start(name: &str, uid: u32, job: Option<&Job>) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("oxhive-update-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    if let Some(j) = job {
        std::fs::write(dir.join("state.json"), serde_json::to_vec(j).unwrap()).unwrap();
    }
    let up = Arc::new(Updater::new(Settings { dir: dir.clone(), supervisor: ([127, 0, 0, 1], 1).into(), uid }).unwrap());
    let run = dir.clone();
    std::thread::spawn(move || up.serve(&run).unwrap());
    while !dir.join("vm.sock").exists() {
        std::thread::sleep(Duration::from_millis(5));
    }
    dir
}

fn me() -> u32 {
    rustix::process::getuid().as_raw()
}

#[test]
fn takes_nothing_that_nobody_signed() {
    let done = Job { phase: Phase::Done, from: Some(Release { version: "0.0.1".into(), data: 1, ..Default::default() }), to: Some(Release { version: "0.0.2".into(), data: 1, ..Default::default() }), ..Job::default() };
    let dir = start("put", me(), Some(&done));
    let socket = dir.join("vm.sock");
    let s: Status = ask(&socket, &Ask::Status {}, &mut std::io::empty(), LIMIT).unwrap();
    assert!(s.job == done && s.ready.is_none() && s.previous.is_none(), "the package of the one before is not there: {s:?}");
    if s.keys == 0 {
        // Bigger than what a socket holds: whoever sends it gets the reason all the same.
        let r = ask::<Release>(&socket, &Ask::Put { size: 8 << 20, signature: "x".into() }, &mut std::io::Read::take(std::io::repeat(1), 8 << 20), LIMIT);
        assert!(matches!(&r, Err(Fault::Refused(m)) if m.contains("no key")), "{r:?}");
    }
    let r = ask::<()>(&socket, &Ask::Start { version: "../x".into(), no_return: true }, &mut std::io::empty(), LIMIT);
    assert!(matches!(&r, Err(Fault::Refused(_))), "{r:?}");
    let r = ask::<()>(&socket, &Ask::Back { version: "0.0.1".into() }, &mut std::io::empty(), LIMIT);
    assert!(matches!(&r, Err(Fault::Refused(_))), "{r:?}");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn only_the_manager_is_served() {
    let dir = start("who", me() + 1, None);
    let r = ask::<Status>(&dir.join("vm.sock"), &Ask::Status {}, &mut std::io::empty(), LIMIT);
    assert!(matches!(r, Err(Fault::Absent(_))), "{r:?}");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn what_was_being_done_is_never_taken_for_nothing() {
    let dir = std::env::temp_dir().join(format!("oxhive-update-damaged-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("state.json"), b"{\"phase\":").unwrap();
    assert!(Updater::new(Settings { dir: dir.clone(), supervisor: ([127, 0, 0, 1], 1).into(), uid: me() }).is_err());
    std::fs::remove_dir_all(dir).unwrap();
}
