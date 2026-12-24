//! The server with tools that only write down what they are asked to do. What LVM and ZFS do in
//! truth is tested in oxhive-vm, with real pools.
#![cfg(unix)]

use oxhive_volumes::client::ask;
use oxhive_volumes::config::Config;
use oxhive_volumes::proto::{Ask, Fault, Kind, MIB, Pool, State, Why};
use oxhive_volumes::serve::Volumes;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

const OURS: &str = "oxhive-0123456789ab-web0-1f";
const LIMIT: Duration = Duration::from_secs(30);

struct Node(PathBuf);

impl Node {
    /// `uid` is the user that is served.
    fn new(uid: u32) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!("oxhive-volumes-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(dir.join("tools")).unwrap();
        let n = Self(dir);
        n.tool("zpool", "echo ONLINE");
        // The dataset, one volume of ours, and three that are not.
        let mut list = "t/d\tguid\t7\t-\nt/d\tavailable\t99999999999\t-\nt/d\tused\t1\t-\nt/d\tsync\tdisabled\tlocal\n".to_string();
        for (name, owner) in [(OURS, "0123456789ab\tlocal"), ("oxhive-0123456789ab-fake0-1", "-\t-"), ("oxhive-0123456789ab-other0-1", "0123456789ab\tinherited from t/d"), ("root", "0123456789ab\tlocal")] {
            list += &format!("t/d/{name}\tvolsize\t{}\tlocal\nt/d/{name}\tused\t5\t-\nt/d/{name}\torg.oxhive:server\t{owner}\n", 100 * MIB);
        }
        std::fs::write(n.0.join("list"), list).unwrap();
        let at = n.0.display();
        n.tool("zfs", &format!("case \"$*\" in *' sync '*) echo disabled;; get*) cat {at}/list;; *) for a; do printf '%s|' \"$a\"; done >> {at}/done; echo >> {at}/done;; esac"));
        let config = Config { uid, pools: vec![Pool { name: "tank".into(), kind: Kind::Zfs, of: "t/d".into() }, Pool { name: "gone".into(), kind: Kind::Lvm, of: "v/t".into() }] };
        let v = Volumes::new(config, n.0.join("run"), Some(n.0.join("tools")));
        std::thread::spawn(move || v.serve().unwrap());
        while UnixStream::connect(n.socket()).is_err() {
            std::thread::sleep(Duration::from_millis(5));
        }
        n
    }

    fn tool(&self, name: &str, text: &str) {
        let path = self.0.join("tools").join(name);
        // Another process writes it: a file that this one had open could still be so in a child that another
        // test starts at that moment, and then it cannot be run ("Text file busy").
        let write = "printf '%s' \"$1\" > \"$0\" && chmod 755 \"$0\"";
        assert!(std::process::Command::new("sh").args(["-c", write]).arg(path).arg(format!("#!/bin/sh\n{text}\n")).status().unwrap().success());
    }

    fn socket(&self) -> PathBuf {
        self.0.join("run/vm.sock")
    }

    fn ask(&self, a: Ask) -> Result<serde_json::Value, Fault> {
        ask(&self.socket(), &a, LIMIT)
    }

    fn done(&self) -> String {
        std::fs::read_to_string(self.0.join("done")).unwrap_or_default()
    }

    fn raw(&self, text: &[u8]) -> String {
        let mut s = UnixStream::connect(self.socket()).unwrap();
        s.set_read_timeout(Some(LIMIT)).unwrap();
        let _ = s.write_all(text);
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out
    }
}

impl Drop for Node {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn me() -> u32 {
    rustix::process::getuid().as_raw()
}

fn on(volume: &str) -> (String, String) {
    ("tank".into(), volume.into())
}

#[test]
fn touches_only_what_is_ours_and_allowed() {
    let n = Node::new(me());
    let look = |pool: &str, server: &str| n.ask(Ask::Look { pool: pool.into(), server: server.into() });
    let s: State = serde_json::from_value(look("tank", "0123456789ab").unwrap()).unwrap();
    assert_eq!(s.volumes.iter().map(|v| v.name.as_str()).collect::<Vec<_>>(), [OURS]);
    assert_eq!(std::fs::metadata(&s.lock).unwrap().permissions().mode() & 0o777, 0o400);
    assert_eq!(look("other", "0123456789ab").unwrap_err().why, Why::Refused);
    assert_eq!(look("tank", "../../../etc").unwrap_err().why, Why::Refused);
    let gone = look("gone", "0123456789ab").unwrap_err();
    assert!(gone.why == Why::Absent && gone.message.contains("lvs is not installed"), "{gone}");

    for (name, why) in [("root", Why::Refused), ("../root", Why::Refused), ("oxhive-0123456789ab-a@b", Why::Refused), ("-r", Why::Refused), ("oxhive-0123456789ab-fake0-1", Why::Missing),
        ("oxhive-0123456789ab-other0-1", Why::Missing), ("oxhive-0123456789ab-none0-1", Why::Missing)] {
        let (pool, volume) = on(name);
        for a in [Ask::Delete { pool: pool.clone(), volume: volume.clone() }, Ask::Grow { pool: pool.clone(), volume: volume.clone(), size: 200 * MIB }, Ask::Open { pool, volume }] {
            assert_eq!(n.ask(a.clone()).unwrap_err().why, why, "{a:?}");
        }
    }
    let (pool, volume) = on(OURS);
    for size in [0, 1, MIB + 1, u64::MAX, 1 << 60] {
        assert_eq!(n.ask(Ask::Grow { pool: pool.clone(), volume: volume.clone(), size }).unwrap_err().why, Why::Refused);
    }
    assert!(n.ask(Ask::Create { pool: pool.clone(), volume: volume.clone(), size: MIB }).unwrap_err().message.contains("already exists"));
    n.ask(Ask::Grow { pool: pool.clone(), volume: volume.clone(), size: 50 * MIB }).unwrap();
    assert_eq!(n.done(), "", "nothing was changed, and nothing is made smaller");

    n.ask(Ask::Grow { pool: pool.clone(), volume: volume.clone(), size: 200 * MIB }).unwrap();
    // The tool says that it did it, but the volume is still there.
    assert!(n.ask(Ask::Delete { pool: pool.clone(), volume }).unwrap_err().message.contains("still there"));
    let new = "oxhive-0123456789ab-new0-1";
    n.ask(Ask::Create { pool, volume: new.into(), size: MIB }).unwrap_err();
    assert_eq!(n.done(), format!("set|volsize={}|t/d/{OURS}|\ndestroy|t/d/{OURS}|\ncreate|-s|-V|{MIB}|-o|volmode=dev|-o|org.oxhive:server=0123456789ab|-o|sync=standard|t/d/{new}|\n", 200 * MIB));
}

#[test]
fn nonsense_and_strangers_get_nothing() {
    let n = Node::new(me());
    for text in [&b"\n"[..], b"{}\n", b"[1]\n", b"\xff\xfe\n", b"{\"op\":\"pools\",\"x\":1}\n"] {
        assert!(n.raw(text).contains("not understood"), "{text:?}");
    }
    assert_eq!(n.raw(b"{\"op\":\"pools\"}"), "", "the line never ends");
    assert!(!n.raw(&vec![b'a'; 100_000]).contains("Ok"));
    assert!(n.raw(b"{\"op\":\"pools\"}\n").contains("tank"));

    let other = Node::new(me() + 1);
    assert_eq!(other.raw(b"{\"op\":\"pools\"}\n"), "");
}

#[test]
fn a_pool_that_hangs_is_said_to_be_absent() {
    let n = Node::new(me());
    n.tool("zpool", "echo SUSPENDED");
    let look = || n.ask(Ask::Look { pool: "tank".into(), server: "0123456789ab".into() }).unwrap_err();
    assert!(look().message.contains("SUSPENDED"));
    n.tool("zpool", "exec sleep 60");
    let e = look();
    assert!(e.why == Why::Absent && e.message.contains("does not answer"), "{e}");
    assert!(n.ask(Ask::Pools {}).is_ok(), "the others go on");
}
