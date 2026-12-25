//! The service and its client, through the real socket.
#![cfg(unix)]

use oxhive_node::client::ask;
use oxhive_node::drives::Places;
use oxhive_node::proto::{Ask, Drives, Fault, Message};
use oxhive_node::serve::{Node, uid_of};
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

const LIMIT: Duration = Duration::from_secs(10);

fn open(name: &str, uid: u32) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("oxhive-node-serve-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("sys/block")).unwrap();
    let places = Places { sys: dir.join("sys"), dev: dir.join("dev"), mounts: dir.join("mounts"), tools: Some(dir.join("tools")) };
    let run = dir.join("run");
    std::thread::spawn(move || Node::new(uid, places).serve(run));
    let socket = dir.join("run/vm.sock");
    while UnixStream::connect(&socket).is_err() {
        std::thread::sleep(Duration::from_millis(10));
    }
    socket
}

fn close(socket: &Path) {
    std::fs::remove_dir_all(socket.parent().unwrap().parent().unwrap()).unwrap();
}

#[test]
fn answers_only_what_it_knows() {
    let me = rustix::process::geteuid().as_raw();
    let socket = open("ok", me);
    assert_eq!(ask::<Drives>(&socket, &Ask::Drives {}, LIMIT).unwrap(), Drives::default());
    let messages = |unit: &str| ask::<Vec<Message>>(&socket, &Ask::Messages { unit: unit.into(), lines: 5 }, LIMIT).unwrap_err();
    assert!(matches!(messages("ssh"), Fault::Refused(_)));
    assert!(matches!(messages("oxhive"), Fault::Failed(_)), "there is no journalctl");
    for bad in ["", "\n", "{}\n", "{\"op\":\"drives\"}", &format!("{{\"op\":\"drives\"{}}}\n", " ".repeat(5000))] {
        let mut s = UnixStream::connect(&socket).unwrap();
        s.write_all(bad.as_bytes()).unwrap();
        s.shutdown(std::net::Shutdown::Write).unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        assert!(!out.contains("Ok"), "{bad:?}: {out}");
    }
    assert!(ask::<Drives>(&socket, &Ask::Drives {}, LIMIT).is_ok());
    close(&socket);
}

#[test]
fn nobody_else_is_served() {
    let socket = open("other", rustix::process::geteuid().as_raw() + 1);
    assert!(matches!(ask::<Drives>(&socket, &Ask::Drives {}, LIMIT), Err(Fault::Absent(_))));
    close(&socket);
    assert!(matches!(ask::<Drives>(Path::new("/none/vm.sock"), &Ask::Drives {}, LIMIT), Err(Fault::Absent(m)) if m.contains("not running")));
}

#[test]
fn finds_the_number_of_a_user() {
    let users = "root:x:0:0::/root:/bin/sh\noxhive:x:997:997::/var/lib/oxhive:/usr/sbin/nologin\n";
    assert_eq!((uid_of("oxhive", users), uid_of("oxhiv", users)), (Some(997), None));
}
