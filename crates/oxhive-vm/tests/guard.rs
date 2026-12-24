//! The process that takes the limits off the disks when the server is gone, with a real QEMU.

use oxhive_vm::{qemu::Tools, qmp::{Connection, Endpoint}};
use serde_json::json;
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

async fn limit(ep: &Endpoint) -> u64 {
    let v = Connection::default().execute(ep, "query-block", None).await.unwrap();
    v[0]["inserted"]["bps_wr"].as_u64().unwrap()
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
    let slow = json!({ "device": "disk0", "bps": 0, "bps_rd": 0, "bps_wr": 1 << 20, "iops": 0, "iops_rd": 0, "iops_wr": 16 });
    // Told that all is done, it touches nothing. Otherwise, whatever happened, it takes them off.
    for (told, left) in [(true, 1 << 20), (false, 0)] {
        Connection::default().execute(&ep, "block_set_io_throttle", Some(slow.clone())).await.unwrap();
        let mut guard = Command::new(env!("CARGO_BIN_EXE_oxhive-vm"))
            .args(["release-disks", &serde_json::to_string(&ep).unwrap()])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        guard.stdout.as_mut().unwrap().read_exact(&mut [0]).unwrap();
        assert_eq!(limit(&ep).await, 1 << 20, "not while the server lives");
        let mut pipe = guard.stdin.take().unwrap();
        if told {
            pipe.write_all(b".").unwrap();
        }
        drop(pipe);
        assert!(tokio::task::spawn_blocking(move || guard.wait()).await.unwrap().unwrap().success());
        assert_eq!(limit(&ep).await, left);
    }
}
