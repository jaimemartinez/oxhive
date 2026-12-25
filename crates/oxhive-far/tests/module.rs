//! The program as the supervisor starts it.

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[test]
fn it_runs_as_a_module_and_stops_with_stdin() {
    let dir = std::env::temp_dir().join(format!("oxhive-far-module-{}", std::process::id()));
    // As in packaging/etc/oxhive.toml, with what the supervisor adds.
    let mut child = Command::new(env!("CARGO_BIN_EXE_oxhive-far")).arg("--dir").arg(&dir).args(["serve", "--when-needed", "--supervised"]).stdin(Stdio::piped()).spawn().unwrap();
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(child.try_wait().unwrap(), None, "it ended by itself");
    drop(child.stdin.take());
    let start = Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        if start.elapsed() > Duration::from_secs(10) {
            child.kill().unwrap();
            panic!("still running without stdin");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(status.success(), "{status}");
    let _ = std::fs::remove_dir_all(&dir);
}
