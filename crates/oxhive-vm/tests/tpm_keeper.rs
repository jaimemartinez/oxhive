//! What stands between QEMU and `swtpm`, with a TPM that only counts and a QEMU that only asks.
#![cfg(target_os = "linux")]

use oxhive_vm::confine::Mode;
use oxhive_vm::guard::process::send_with;
use oxhive_vm::tpm::keeper::{self, KEEPER, Order, Place};
use oxhive_vm::tpm::volume::{self, State};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const COUNT: u8 = b'c';
const READ: u8 = b'r';

struct Lab {
    dir: PathBuf,
    keeper: Child,
    control: UnixStream,
    data: UnixStream,
}

impl Drop for Lab {
    fn drop(&mut self) {
        let _ = self.keeper.kill();
        let _ = self.keeper.wait();
    }
}

fn number(bytes: &[u8]) -> u64 {
    bytes.get(..8).map_or(0, |b| u64::from_be_bytes(b.try_into().unwrap()))
}

/// Like `swtpm`: it takes what there is in its folder, and changes it with a rename before it answers.
fn tpm(l: UnixListener, dir: PathBuf) {
    let (control, _) = l.accept().unwrap();
    let mut b = [0; 64];
    let (n, data) = keeper::receive(&control, &mut b).unwrap();
    assert_eq!((&b[..n], data.is_some()), (&b"take"[..], true));
    let mut data = UnixStream::from(data.unwrap());
    let path = dir.join("state");
    let mut count = std::fs::read(&path).map_or(0, |b| number(&b));
    (&control).write_all(b"done").unwrap();
    let mut what = [0];
    while data.read(&mut what).unwrap() == 1 {
        if what[0] == COUNT {
            count += 1;
            // As large as a real one.
            std::fs::write(dir.join("state.tmp"), [&count.to_be_bytes()[..], &[7; 9000]].concat()).unwrap();
            std::fs::rename(dir.join("state.tmp"), &path).unwrap();
        }
        if data.write_all(&count.to_be_bytes()).is_err() {
            return;
        }
    }
}

fn kept(dir: &Path) -> State {
    volume::look(&mut std::fs::File::open(dir.join("volume")).unwrap(), "a").unwrap()
}

fn begin(dir: &Path) -> (Child, UnixStream) {
    for f in ["listen", "swtpm", "pid", "ask"] {
        let _ = std::fs::remove_file(dir.join(f));
    }
    let l = UnixListener::bind(dir.join("swtpm")).unwrap();
    let order = Order { listen: "listen".into(), pid: "pid".into(), ask: "ask".into(), swtpm: "swtpm".into(), state: "state".into(), volume: Place::File("volume".into()), identity: "a".into(), by: "test".into(), confine: Mode::Available, waits: false };
    let mut child = Command::new(env!("CARGO_BIN_EXE_oxhive-vm"))
        .arg(KEEPER)
        .arg(serde_json::to_string(&order).unwrap())
        .current_dir(dir)
        .stdin(Stdio::null())
        .spawn()
        .unwrap();
    let start = Instant::now();
    while std::fs::read_to_string(dir.join("pid")).unwrap_or_default().is_empty() {
        assert!(child.try_wait().unwrap().is_none(), "it ended");
        assert!(start.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(5));
    }
    let to = dir.to_path_buf();
    std::thread::spawn(move || tpm(l, to));
    (child, UnixStream::connect(dir.join("listen")).unwrap())
}

impl Lab {
    fn start(dir: &Path) -> Self {
        let (keeper, mut control) = begin(dir);
        let (data, theirs) = UnixStream::pair().unwrap();
        send_with(&control, b"take", theirs.as_raw_fd()).unwrap();
        let mut b = [0; 4];
        control.read_exact(&mut b).unwrap();
        assert_eq!(&b, b"done");
        data.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        Self { dir: dir.into(), keeper, control, data }
    }

    fn ask(&mut self, what: u8) -> u64 {
        self.data.write_all(&[what]).unwrap();
        let mut b = [0; 8];
        self.data.read_exact(&mut b).unwrap();
        number(&b)
    }

    /// As when QEMU ends.
    fn end(mut self) {
        self.data.shutdown(std::net::Shutdown::Both).unwrap();
        self.control.shutdown(std::net::Shutdown::Both).unwrap();
        let start = Instant::now();
        while self.keeper.try_wait().unwrap().is_none() {
            assert!(start.elapsed() < Duration::from_secs(20), "it does not end with QEMU");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

/// With a TPM that never started. It goes with what it holds.
struct Folder(PathBuf);

impl Folder {
    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn folder() -> Folder {
    let d = Folder(std::env::temp_dir().join(format!("oxhive-tpm-{}", oxhive_vm::auth::random_hex(6).unwrap())));
    std::fs::create_dir(d.path()).unwrap();
    keeper::create(&d.path().join("volume"), "a", "test", &[]).unwrap();
    d
}

#[test]
fn what_is_answered_is_kept_and_what_changes_nothing_is_not_written() {
    let d = folder();
    let mut l = Lab::start(d.path());
    for n in 1..=50 {
        assert_eq!(l.ask(COUNT), n);
        assert_eq!(number(&kept(d.path()).bytes), n, "it was answered before it was kept");
    }
    let turn = kept(d.path()).turn;
    let start = Instant::now();
    for _ in 0..2000 {
        assert_eq!(l.ask(READ), 50);
    }
    println!("2000 commands that change nothing: {:?}", start.elapsed());
    assert_eq!(kept(d.path()).turn, turn, "nothing had changed");
    l.end();
    // Another start, with nothing left in the folder of the TPM.
    std::fs::remove_file(d.path().join("state")).unwrap();
    let mut l = Lab::start(d.path());
    assert_eq!(l.ask(COUNT), 51);
    l.end();
}

/// Wherever the process that writes ends, the machine only waits: nothing is counted twice, nor lost.
#[test]
fn it_goes_on_when_the_process_that_writes_ends() {
    let d = folder();
    let mut l = Lab::start(d.path());
    let mut n = 0;
    for _ in 0..5 {
        for point in ["asked", "kept", "settled"] {
            for what in [COUNT, READ] {
                std::fs::write(d.path().join("tpm-stop"), point).unwrap();
                // The last point is passed after the answer.
                for what in [what, READ, COUNT] {
                    n += u64::from(what == COUNT);
                    assert_eq!(l.ask(what), n, "{point}");
                    assert_eq!(number(&kept(d.path()).bytes), n, "{point}");
                }
                assert!(!l.dir.join("tpm-stop").exists(), "it did not end at {point}");
            }
        }
    }
    l.end();
    assert_eq!(number(&kept(d.path()).bytes), n);
}

/// While it cannot be written, there is no answer. Afterwards it is that of the only time that it was asked.
#[test]
fn without_its_volume_it_says_nothing() {
    let d = folder();
    let mut l = Lab::start(d.path());
    assert_eq!(l.ask(COUNT), 1);
    let (volume, away) = (d.path().join("volume"), d.path().join("away"));
    std::fs::rename(&volume, &away).unwrap();
    // The one that has it open would go on with it.
    std::fs::write(d.path().join("tpm-stop"), "asked").unwrap();
    l.data.write_all(&[COUNT]).unwrap();
    l.data.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let mut b = [0; 8];
    assert!(l.data.read(&mut b).is_err(), "it answered without keeping it");
    std::fs::rename(&away, &volume).unwrap();
    l.data.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    l.data.read_exact(&mut b).unwrap();
    assert_eq!((number(&b), number(&kept(d.path()).bytes)), (2, 2));
    // And if QEMU goes meanwhile, it does not stay there for ever.
    std::fs::rename(&volume, &away).unwrap();
    std::fs::write(d.path().join("tpm-stop"), "asked").unwrap();
    l.data.write_all(&[COUNT]).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    l.end();
}

#[test]
fn a_damaged_volume_or_one_in_use_is_not_an_empty_tpm() {
    let d = folder();
    let l = Lab::start(d.path());
    let start = |dir: &Path| {
        for f in ["other", "behind", "other-ask"] {
            let _ = std::fs::remove_file(dir.join(f));
        }
        let _behind = UnixListener::bind(dir.join("behind")).unwrap();
        let order = Order { listen: "other".into(), pid: "other-pid".into(), ask: "other-ask".into(), swtpm: "behind".into(), state: "other-state".into(), volume: Place::File("volume".into()), identity: "a".into(), by: "test".into(), confine: Mode::Available, waits: false };
        Command::new(env!("CARGO_BIN_EXE_oxhive-vm")).arg(KEEPER).arg(serde_json::to_string(&order).unwrap()).current_dir(dir).stdin(Stdio::null()).output().unwrap()
    };
    let two = start(d.path());
    let said = String::from_utf8_lossy(&two.stderr).into_owned();
    assert!(!two.status.success() && said.contains("another process has the TPM"), "{said}");
    l.end();
    std::fs::write(d.path().join("volume"), vec![0; volume::SIZE as usize]).unwrap();
    let none = start(d.path());
    let said = String::from_utf8_lossy(&none.stderr).into_owned();
    assert!(!none.status.success() && said.contains("damaged"), "{said}");
    assert!(std::fs::read(d.path().join("other-pid")).unwrap().is_empty() && !d.path().join("other-state").exists());
}
