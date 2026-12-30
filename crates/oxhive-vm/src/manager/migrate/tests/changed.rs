//! A machine that changed while it ran, with a Linux inside that takes and lets go of things when
//! it wants to, and that then goes to another node. The disc comes from `tests/tools/small-guest.sh`.

use super::*;
use std::io::{Read, Write};

/// How to talk to the shell of the guest: a published port, or somewhere that it calls by itself.
trait Door {
    fn open(&self) -> std::io::Result<std::net::TcpStream>;
}

impl Door for u16 {
    fn open(&self) -> std::io::Result<std::net::TcpStream> {
        std::net::TcpStream::connect(("127.0.0.1", *self))
    }
}

/// It does not wait.
impl Door for &std::net::TcpListener {
    fn open(&self) -> std::io::Result<std::net::TcpStream> {
        let s = self.accept()?.0;
        s.set_nonblocking(false)?;
        Ok(s)
    }
}

fn inside(door: impl Door, line: &str) -> String {
    for _ in 0..600 {
        let Ok(mut s) = door.open() else {
            std::thread::sleep(Duration::from_millis(100));
            continue;
        };
        s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        let _ = s.write_all(format!("({line}) 2>&1; echo E''ND; exit\n").as_bytes());
        let (mut all, mut buf) = (String::new(), [0; 4096]);
        while let Ok(n) = s.read(&mut buf) {
            if n == 0 {
                break;
            }
            all += &String::from_utf8_lossy(&buf[..n]);
            if let Some((said, _)) = all.split_once("END") {
                return said.trim().to_string();
            }
        }
        // QEMU accepts before anybody listens inside.
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("the guest does not answer to {line}");
}

fn port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn memory(door: impl Door) -> u64 {
    inside(door, "grep MemTotal /proc/meminfo | tr -dc 0-9").parse::<u64>().unwrap() / 1024
}

/// What Oxhive gave to QEMU is there for the guest a moment later, and not much later.
fn seen(what: &str, mut f: impl FnMut() -> bool) {
    let t = Instant::now();
    while !f() {
        assert!(t.elapsed() < Duration::from_secs(10), "the guest does not see {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
    println!("seen after {} ms: {what}", t.elapsed().as_millis());
}

#[test]
#[ignore = "needs KVM and a disc made with tests/tools/small-guest.sh, in OXHIVE_TEST_GUEST"]
fn a_real_guest_changes_while_it_runs_and_moves() {
    let disc = std::env::var("OXHIVE_TEST_GUEST").expect("OXHIVE_TEST_GUEST says where the disc is");
    let lab = Lab::new();
    let m = lab.a.m().clone();
    for s in [&lab.a, &lab.b] {
        std::fs::copy(&disc, s.data.join("iso/guest.iso")).unwrap();
        std::fs::write(s.data.join("iso/one.iso"), vec![b'1'; 2 << 20]).unwrap();
        std::fs::write(s.data.join("iso/two.iso"), vec![b'2'; 4 << 20]).unwrap();
    }
    let p = port();
    let e = m.entry(VM).unwrap();
    let mut s = e.vm().settings;
    (s.memory_mib, s.iso, s.boot) = (512, Some("guest.iso".into()), crate::model::Boot::Cdrom);
    s.networks[0].network = serde_json::from_value(json!({ "mode": "user", "forwards": [{ "host": p, "guest": 7000 }] })).unwrap();
    lab.a.run(m.update(VM, s, false)).unwrap();
    lab.a.run(m.start(VM)).unwrap();
    println!("inside: {}", inside(p, "uname -r; ls /sys/class/net /sys/block; cat /sys/devices/system/cpu/online"));
    let took = |what: &str, t: Instant| println!("{what}: {} ms", t.elapsed().as_millis());

    // A disk comes, is written, goes and comes back.
    let t = Instant::now();
    lab.a.run(m.add_disk(VM, NewDisk { size_gib: 1, ..Default::default() })).unwrap();
    seen("the disk", || inside(p, "ls /sys/block").contains("vdb"));
    took("disk added and seen", t);
    assert_eq!(inside(p, "cat /sys/block/vdb/serial"), "disk2");
    inside(p, "echo still here | dd of=/dev/vdb bs=512 seek=9 conv=sync; sync");
    let t = Instant::now();
    lab.a.run(m.detach_disk(VM, 2, false)).unwrap();
    took("disk detached", t);
    assert!(!inside(p, "ls /sys/block").contains("vdb"));
    lab.a.run(m.attach_disk(VM, 2, None)).unwrap();
    seen("the disk again", || inside(p, "ls /sys/block").contains("vdb"));
    assert!(inside(p, "dd if=/dev/vdb bs=512 skip=9 count=1").contains("still here"));

    // A card, more processors and more memory, at once.
    let mut s = e.vm().settings;
    (s.cores, s.memory_mib) = (3, 1024);
    s.networks.push(serde_json::from_value(json!({ "mode": "user" })).unwrap());
    let (t, before) = (Instant::now(), memory(p));
    println!("{:?}", lab.a.run(m.change(VM, s)).unwrap());
    took("processors, memory and card", t);
    seen("the memory", || memory(p) >= before + 400);
    seen("the processors", || inside(p, "cat /sys/devices/system/cpu/present") == "0-2");
    seen("the card", || inside(p, "ls /sys/class/net").contains("eth1"));
    inside(p, "for c in 1 2; do echo 1 > /sys/devices/system/cpu/cpu$c/online; done");
    assert!(e.vm().next.is_none());
    // Some goes back, never what it started with.
    let less = Settings { memory_mib: 640, ..e.vm().settings };
    lab.a.run(m.change(VM, less)).unwrap();
    seen("that there is less memory", || memory(p) < before + 200);

    // Discs, and one that is not let go of.
    lab.a.run(m.set_disc(VM, Some("one.iso".into()), false)).unwrap();
    seen("the first disc", || inside(p, "head -c 3 /dev/sr0") == "111");
    inside(p, "eject -i on /dev/sr0");
    let said = lab.a.run(m.set_disc(VM, Some("two.iso".into()), false)).unwrap_err().message;
    println!("{said}");
    assert!(said.contains("by force"));
    assert_eq!((e.vm().settings.iso.as_deref(), inside(p, "head -c 3 /dev/sr0").as_str()), (Some("one.iso"), "111"), "nothing changed");
    lab.a.run(m.set_disc(VM, Some("two.iso".into()), true)).unwrap();
    seen("the second disc", || inside(p, "head -c 3 /dev/sr0") == "222");
    lab.a.run(m.set_disc(VM, None, true)).unwrap();

    // It goes to the other node as it is now, and goes on changing there. Both nodes are this computer, so its port is
    // closed before, and a confined QEMU can only open the ports it started with: until it is started again it is the guest who calls.
    let ports = |m: &Manager, to: Option<u16>| {
        let mut s = m.entry(VM).unwrap().vm().settings;
        let list: Vec<_> = to.iter().map(|h| json!({ "host": h, "guest": 7000 })).collect();
        s.networks[0].network = serde_json::from_value(json!({ "mode": "user", "forwards": list })).unwrap();
        s
    };
    let calls = port();
    inside(p, &format!("echo kept > /proof; setsid sh -c 'while :; do nc 10.0.2.2 {calls} -e /bin/sh; sleep 1; done' </dev/null >/dev/null 2>&1 &"));
    lab.a.run(m.change(VM, ports(&m, None))).unwrap();
    println!("{}", lab.a.run(m.migrate(VM, lab.fast_trip())).unwrap());
    // Not before: a call through the network of the source would be left halfway.
    let called = std::net::TcpListener::bind(("127.0.0.1", calls)).unwrap();
    called.set_nonblocking(true).unwrap();
    let (m, p, door) = (lab.b.m().clone(), port(), &called);
    assert_eq!(inside(door, "cat /proof; cat /sys/devices/system/cpu/online; ls /sys/class/net | tr '\\n' ' '"), "kept\n0-2\neth0 eth1 lo");
    assert!(inside(door, "dd if=/dev/vdb bs=512 skip=9 count=1").contains("still here"));
    lab.b.run(m.detach_disk(VM, 2, false)).unwrap();
    let e = m.entry(VM).unwrap();
    let mut s = e.vm().settings;
    (s.cores, s.memory_mib) = (4, 1024);
    s.networks.pop();
    println!("{:?}", lab.b.run(m.change(VM, s)).unwrap());
    assert_eq!(e.vm().settings.networks.len(), 1);
    seen("the fourth processor", || inside(door, "cat /sys/devices/system/cpu/present") == "0-3");
    seen("the memory there", || memory(door) >= before + 400);
    seen("that the card is gone", || !inside(door, "ls /sys/class/net").contains("eth1"));
    // And off and on, everything is where it was.
    lab.b.run(m.stop(VM)).unwrap();
    lab.b.run(m.attach_disk(VM, 2, None)).unwrap();
    std::fs::copy(&disc, lab.b.data.join("iso/guest.iso")).unwrap();
    lab.b.run(m.set_disc(VM, Some("guest.iso".into()), false)).unwrap();
    lab.b.run(m.update(VM, ports(&m, Some(p)), false)).unwrap();
    lab.b.run(m.start(VM)).unwrap();
    assert!(inside(p, "dd if=/dev/vdb bs=512 skip=9 count=1").contains("still here"));
    lab.b.run(m.stop(VM)).unwrap();
}
