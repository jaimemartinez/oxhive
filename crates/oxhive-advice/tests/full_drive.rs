//! The program itself, the first time that it starts, when nothing can be written.
#![cfg(target_os = "linux")]

use std::fs::{File, read_to_string};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[test]
fn it_starts_with_the_drive_full_and_is_found_when_there_is_room() {
    let dir = std::env::temp_dir().join(format!("oxhive-advice-full-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let log = File::create(dir.join("log")).unwrap();
    // As with the drive full, whatever it writes in a file is refused.
    let mut child = Command::new("sh")
        .args(["-c", "trap '' XFSZ; ulimit -S -f 0; exec \"$0\" \"$@\"", env!("CARGO_BIN_EXE_oxhive-advice"), "--data"])
        .arg(&dir)
        .args(["serve", "--supervised", "--listen", &format!("127.0.0.1:{port}")])
        .stdin(Stdio::piped()).stdout(log.try_clone().unwrap()).stderr(log).spawn().unwrap();
    let begun = Instant::now();
    while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(child.try_wait().unwrap().is_none() && begun.elapsed() < Duration::from_secs(20), "it does not start");
        std::thread::sleep(Duration::from_millis(50));
    }
    let own = dir.join("advice");
    assert!(!own.join("api.addr").exists() && !own.join("api.token").exists() && read_to_string(dir.join("log")).unwrap().is_empty());
    assert!(Command::new("prlimit").args(["--pid", &child.id().to_string(), "--fsize=unlimited"]).status().unwrap().success());
    while !own.join("api.addr").exists() || !own.join("api.token").exists() {
        assert!(child.try_wait().unwrap().is_none() && begun.elapsed() < Duration::from_secs(60), "it is not written");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(read_to_string(own.join("api.addr")).unwrap(), format!("127.0.0.1:{port}"));
    let token = read_to_string(own.join("api.token")).unwrap();
    assert!(token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit()), "{token}");
    drop(child.stdin.take());
    assert!(child.wait().unwrap().success());
    std::fs::remove_dir_all(dir).unwrap();
}
