//! The process that takes the limits off the disks when the server is gone, with a real QEMU.

use oxhive_vm::{qemu::Tools, qmp::{Connection, Endpoint}};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Qemu(Child);

impl Drop for Qemu {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Bytes and operations, first of everything and then of writes, and who shares them.
async fn limits(ep: &Endpoint) -> ([u64; 4], String) {
    let v = Connection::default().execute(ep, "query-block", None).await.unwrap();
    let on = &v[0]["inserted"];
    (["bps", "iops", "bps_wr", "iops_wr"].map(|k| on[k].as_u64().unwrap()), on["group"].as_str().unwrap_or_default().into())
}

fn asks(l: [u64; 4], group: &str) -> Value {
    json!({ "device": "disk0", "group": group, "bps": l[0], "bps_rd": 0, "bps_wr": l[2], "iops": l[1], "iops_rd": 0, "iops_wr": l[3] })
}

#[tokio::test]
async fn the_limits_go_with_the_server() {
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let qemu = Command::new(Tools::find(None).unwrap().system)
        .args(["-machine", "none", "-nodefaults", "-display", "none", "-drive", "if=none,id=disk0,driver=null-co,size=1M"])
        .args(["-qmp", &format!("tcp:127.0.0.1:{port},server=on,wait=off")])
        .stdin(Stdio::null())
        .spawn();
    let _qemu = Qemu(qemu.unwrap());
    let ep = Endpoint::Tcp(port);
    let start = Instant::now();
    while Connection::default().execute(&ep, "query-status", None).await.is_err() {
        assert!(start.elapsed() < Duration::from_secs(20));
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let (mib, free) = (1 << 20, json!({ "bytes": 0, "operations": 0 }));
    let chosen = json!({ "bytes": 5 * mib, "operations": 300 });
    let none = ([0; 4], "");
    let theirs = ([5 * mib, 300, 0, 0], "machine");
    let (slow, slower) = ([0, 0, mib, 16], [mib, 16, 0, 0]);
    // Told that all is done, it touches nothing. Otherwise, whatever happened, it takes off the limits of
    // the copy, and leaves those that a person chose.
    for (pace, had, told, left) in [
        (&free, (slow, "disk0"), true, (slow, "disk0")),
        (&free, (slow, "disk0"), false, none),
        (&chosen, (slower, "disk0"), false, theirs),
        // The next server was faster, and the person had chosen something else since.
        (&chosen, ([9 * mib, 0, 0, 0], "machine"), false, ([9 * mib, 0, 0, 0], "machine")),
        (&chosen, none, false, none),
    ] {
        Connection::default().execute(&ep, "block_set_io_throttle", Some(asks(had.0, if had.1.is_empty() { "disk0" } else { had.1 }))).await.unwrap();
        let mut guard = Command::new(env!("CARGO_BIN_EXE_oxhive-vm"))
            .args(["release-disks", &json!([ep, pace]).to_string()])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        guard.stdout.as_mut().unwrap().read_exact(&mut [0]).unwrap();
        assert_eq!(limits(&ep).await.0, had.0, "not while the server lives");
        let mut pipe = guard.stdin.take().unwrap();
        if told {
            pipe.write_all(b".").unwrap();
        }
        drop(pipe);
        assert!(tokio::task::spawn_blocking(move || guard.wait()).await.unwrap().unwrap().success());
        let now = limits(&ep).await;
        assert_eq!(now.0, left.0);
        assert!(left.1.is_empty() || now.1 == left.1, "{now:?}");
    }
}
