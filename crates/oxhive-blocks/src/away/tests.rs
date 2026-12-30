// Own
use super::*;
use crate::error::code::{EACCES, EAGAIN, EPERM};
use crate::file::Cache;
use std::ffi::OsString;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// A folder that goes with the test.
struct Dir(PathBuf);
impl Dir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("oxhive-away-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    fn at(&self, name: &str) -> String {
        self.0.join(name).to_str().unwrap().to_string()
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        _ = std::fs::remove_dir_all(&self.0);
    }
}

fn img(words: &[&str]) -> (i32, String) {
    let args: Vec<OsString> = std::iter::once("img").chain(words.iter().copied()).map(OsString::from).collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = crate::img::main(&args, &mut out, &mut err);
    (code, String::from_utf8_lossy(&[out, err].concat()).into_owned())
}
fn made(words: &[&str]) {
    let (code, said) = img(words);
    assert_eq!(code, 0, "{said}");
}
fn is_clean(path: &str) {
    let (code, said) = img(&["check", "-f", "qcow2", path]);
    assert_eq!(code, 0, "{said}");
}

fn want(write: bool) -> Want {
    Want { access: Access { write, ..Access::default() }, backing: true, data: true, ..Want::default() }
}
fn asked(id: &str, options: &[(&str, &str)]) -> Asked {
    let mut o = Flat::new();
    options.iter().for_each(|(k, v)| o.set(k, *v));
    Asked { id: id.into(), how: How::Options(o), want: want(true) }
}
fn qcow2(id: &str, path: &str) -> Asked {
    asked(id, &[("driver", "qcow2"), ("file.driver", "file"), ("file.filename", path)])
}
/// Opened as the engine does, each one with the names of those before.
fn opened(all: Vec<Asked>) -> Vec<(Asked, Arc<dyn Node>)> {
    let disks = open_all(all.iter(), |a| a).unwrap();
    all.into_iter().zip(disks.into_iter().map(|(_, n)| n)).collect()
}
fn gone(node: &dyn Node) {
    assert_eq!(node.read(0, &mut [0; 512]).unwrap_err().code, EPERM);
    assert!(node.write(0, &[1; 512]).is_err());
}
fn holds(node: &dyn Node, at: u64, len: usize, with: u8) {
    let mut b = vec![!with; len];
    node.read(at, &mut b).unwrap();
    assert!(b.iter().all(|x| *x == with), "{at}: not {with}");
}

const LIMIT: Duration = Duration::from_secs(60);
const TURNS: u8 = 14;
const LEN: usize = 100_000;

fn a_turn(away: Away, turn: u8) -> Away {
    let disks = away.take().unwrap();
    let node = &*disks[0].1;
    for old in 1..turn {
        holds(node, u64::from(old) << 20, LEN, old);
    }
    if turn > 1 {
        holds(node, 0, LEN, turn - 1);
    }
    node.write(0, &vec![turn; LEN]).unwrap();
    node.write(u64::from(turn) << 20, &vec![turn; LEN]).unwrap();
    let asked = away.0.into_iter().map(|o| o.asked);
    Away::let_go(asked.zip(disks.into_iter().map(|(_, n)| n)).collect(), LIMIT).unwrap()
}

/// The other program of the next test. By itself it does nothing.
#[test]
fn the_other_program() {
    let Ok(path) = std::env::var("OXHIVE_AWAY_IMAGE") else { return };
    let (mut away, _) = Away::waiting(vec![qcow2("d", &path)]).unwrap();
    println!("\nready 0");
    for line in std::io::stdin().lines() {
        let turn = line.unwrap().parse().unwrap();
        away = a_turn(away, turn);
        println!("\nready {turn}");
    }
}

#[test]
fn two_programs_take_an_image_by_turns() {
    let dir = Dir::new("turns");
    let path = dir.at("d");
    made(&["create", "-f", "qcow2", &path, "64M"]);
    let (mut away, looked) = Away::waiting(vec![qcow2("d", &path)]).unwrap();
    assert_eq!(looked[0].1.len(), 64 << 20);
    gone(&*looked[0].1);
    let mut other = Command::new(std::env::current_exe().unwrap())
        .args(["away::tests::the_other_program", "--exact", "--nocapture"])
        .env("OXHIVE_AWAY_IMAGE", &path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut to = other.stdin.take().unwrap();
    let mut lines = BufReader::new(other.stdout.take().unwrap()).lines();
    let mut wait = |turn: u8| assert!(lines.any(|l| l.unwrap() == format!("ready {turn}")), "the other program ended at {turn}");
    wait(0);
    for turn in 1..=TURNS {
        if turn % 2 == 0 {
            away = a_turn(away, turn);
        } else {
            writeln!(to, "{turn}").unwrap();
            wait(turn);
        }
    }
    drop(to);
    assert!(other.wait().unwrap().success());
    is_clean(&path);
}

/// Each disk of a machine has something before it that writes down what changes, and the image below has to be closed all the same.
#[test]
fn a_disk_with_bitmaps_is_let_go_of_whole() {
    let dir = Dir::new("noted");
    let path = dir.at("d");
    made(&["create", "-f", "qcow2", &path, "4M"]);
    let disks: Vec<_> = opened(vec![qcow2("d", &path)]).into_iter().map(|(a, n)| (a, crate::jobs::Noted::over(n))).collect();
    let late = disks[0].1.clone();
    late.notes().unwrap().add("b", late.len(), 65536, true).unwrap();
    late.write(65536, &[7; 65536]).unwrap();
    let away = Away::let_go(disks, LIMIT).unwrap();
    is_clean(&path);
    gone(&*late);
    let disks = away.take().unwrap();
    holds(&*disks[0].1, 65536, 65536, 7);
}

/// A moment that is kept beside a disk is not lost without a word.
#[test]
fn a_disk_whose_moment_is_kept_is_not_let_go_of() {
    let dir = Dir::new("moment");
    let (path, beside) = (dir.at("d"), dir.at("beside"));
    for p in [&path, &beside] {
        made(&["create", "-f", "qcow2", p, "4M"]);
    }
    let text = format!(r#"json:{{"driver": "copy-before-write", "file": {{"driver": "qcow2", "file.filename": "{path}"}}, "target": {{"driver": "qcow2", "file.filename": "{beside}"}}}}"#);
    let asked = || Asked { id: "d".into(), how: How::Name(text.clone()), want: Want { access: Access { write: true, ..Access::default() }, backing: true, data: true, ..Want::default() } };
    let disks = opened(vec![asked()]);
    disks[0].1.write(0, &[1; 65536]).unwrap();
    let Err(Refused::Here(e, disks)) = Away::let_go(disks, LIMIT) else { panic!() };
    assert_eq!(e.code, crate::error::code::EBUSY);
    disks[0].1.write(65536, &[2; 65536]).unwrap();
    holds(&*disks[0].1, 0, 65536, 1);
    disks[0].1.close().unwrap();
    drop(disks);
    assert!(Away::waiting(vec![asked()]).is_err());
    [&path, &beside].into_iter().for_each(|p| is_clean(p));
}

#[test]
fn it_is_said_whether_a_lock_reaches_other_computers() {
    let with = |kind_and_options: &str, again| crate::file::reach_of(&format!("25 1 8:1 / / rw - ext4 /dev/sda1 rw\n31 25 0:44 /a /mnt/a\\040b rw,noatime shared:7 - {kind_and_options}\n"), 31, again);
    let of = |kind_and_options: &str| with(kind_and_options, Some("N\n"));
    assert_eq!(of("nfs4 there:/a rw,vers=4.2,hard,local_lock=none,addr=192.0.2.1"), Some(true));
    assert_eq!(of("nfs there:/a rw,vers=3,hard,local_lock=flock"), Some(true));
    assert_eq!(of("nfs there:/a rw,vers=3,nolock,local_lock=all"), Some(false));
    assert_eq!(of("nfs there:/a rw,vers=3,local_lock=posix"), Some(false));
    assert_eq!(of("xfs /dev/sdb1 rw"), Some(false));
    // One that was lost is taken again in silence, or it is not known.
    let v4 = "nfs4 there:/a rw,vers=4.2,local_lock=none";
    assert_eq!((with(v4, Some("Y\n")), with(v4, None)), (Some(false), None));
    // Without the word, and those that depend on more than what is written there.
    for kind in ["nfs4 there:/a rw,vers=4.2", "ocfs2 /dev/sdb rw", "gfs2 /dev/sdb rw", "ceph there:/ rw", "cifs //there/a rw", "fuse.other x rw", "overlay overlay rw"] {
        assert_eq!(of(kind), None, "{kind}");
    }
    assert_eq!(crate::file::reach_of("25 1 8:1 / / rw - ext4 /dev/sda1 rw\n", 31, None), None);

    let path = format!("/dev/shm/oxhive-reach-{}", std::process::id());
    made(&["create", "-f", "qcow2", &path, "1M"]);
    let (away, _) = Away::waiting(vec![qcow2("in memory", &path)]).unwrap();
    assert_eq!(away.locks_reach().collect::<Vec<_>>(), [("in memory", Some(false))]);
    std::fs::remove_file(path).unwrap();
}

/// A file of a server (it is only said that it is), that from a moment on cannot be written. While it can be read it is an error of the drive and nothing else.
#[test]
fn a_disk_whose_lock_was_lost_is_not_written_any_more() {
    use crate::error::code::{EIO, ESTALE};
    use crate::file::{Trial, set_trial};
    let dir = Dir::new("lost");
    for format in ["raw", "qcow2"] {
        let path = dir.at(format);
        made(&["create", "-f", format, &path, "4M"]);
        let what = asked("d", &[("driver", format), ("file.driver", "file"), ("file.filename", &path)]);
        set_trial(&path, Trial::Well);
        let away = Away::let_go(opened(vec![what.clone()]), LIMIT).unwrap();
        assert_eq!(away.locks_reach().collect::<Vec<_>>(), [("d", Some(true))]);
        let node = away.take().unwrap().remove(0).1;
        node.write(0, &[1; 65536]).unwrap();
        node.flush().unwrap();
        set_trial(&path, Trial::Fails);
        assert_eq!(node.write(0, &[2; 65536]).unwrap_err().code, EIO, "{format}");
        assert!(!node.lost());
        set_trial(&path, Trial::Well);
        node.write(0, &[3; 65536]).unwrap();
        node.flush().unwrap();
        // In qcow2 this one leaves something in memory to be written.
        node.write(1 << 20, &[4; 65536]).unwrap();
        let before = std::fs::read(&path).unwrap();
        set_trial(&path, Trial::Lost);
        assert_eq!(node.write(0, &[5; 65536]).unwrap_err().code, ESTALE, "{format}");
        assert!(node.lost());
        // Also if the server is there again: another one may have had it.
        set_trial(&path, Trial::Well);
        assert_eq!(node.read(0, &mut [0; 512]).unwrap_err().code, ESTALE);
        assert!(node.write(0, &[5; 512]).is_err() && node.flush().is_err());
        assert!(matches!(node.straight(0, 4096, true), crate::node::Way::Usual));
        let Err(Refused::Here(_, disks)) = Away::let_go(vec![(what.clone(), node)], LIMIT) else { panic!("{format}: it was let go of") };
        let node = disks[0].1.clone();
        let away = Away::lost(vec![(what, disks.into_iter().next().unwrap().1)]);
        _ = node.close();
        gone(&*node);
        drop(node);
        assert!(std::fs::read(&path).unwrap() == before, "{format}: it was written");
        let disks = away.take().unwrap();
        assert!(!disks[0].1.lost());
        holds(&*disks[0].1, 0, 65536, 3);
    }
}

#[test]
fn what_another_has_is_not_taken_nor_touched() {
    let dir = Dir::new("refused");
    let (a, b) = (dir.at("a"), dir.at("b"));
    made(&["create", "-f", "qcow2", &a, "4M"]);
    made(&["create", "-f", "qcow2", &b, "4M"]);
    let all = || vec![qcow2("a", &a), qcow2("b", &b)];
    let source = opened(all());
    source[1].1.write(0, &[1; 4096]).unwrap();
    source[1].1.flush().unwrap();
    let (away, _) = Away::waiting(all()).unwrap();
    let files = || (std::fs::read(&a).unwrap(), std::fs::read(&b).unwrap());
    let before = files();
    // Only the second one is still there.
    let mut source = source.into_iter();
    drop(source.next());
    let e = away.take().err().unwrap();
    assert!(matches!(e.code, EAGAIN | EACCES) && e.to_string().starts_with("'b': ") && e.to_string().contains("lock"), "{e}");
    assert!(files() == before);
    // Nor was the first one kept.
    let first = opened(vec![qcow2("a", &a)]);
    drop(first);
    let source = Away::let_go(source.collect(), LIMIT).unwrap();
    let disks = away.take().unwrap();
    holds(&*disks[1].1, 0, 4096, 1);
    assert!(source.take().is_err());
    drop(disks);
    holds(&*source.take().unwrap()[0].1, 0, 4096, 1);
}

#[test]
fn what_comes_late_does_not_reach_the_image() {
    let dir = Dir::new("late");
    let path = dir.at("d");
    made(&["create", "-f", "qcow2", &path, "4M"]);
    let disks = opened(vec![qcow2("d", &path)]);
    let late = disks[0].1.clone();
    late.write(0, &[1; 65536]).unwrap();
    let away = Away::let_go(disks, LIMIT).unwrap();
    let before = std::fs::read(&path).unwrap();
    gone(&*late);
    assert!(late.write(1 << 20, &[2; 65536]).is_err() && late.zero(0, 65536, crate::bytes::Zeros::default()).is_err());
    _ = late.discard(0, 65536);
    _ = late.flush();
    _ = late.close();
    assert!(late.reopen(Access { write: true, ..Access::default() }).is_err());
    // It has no lock, though it is still there.
    let disks = away.take().unwrap();
    holds(&*disks[0].1, 0, 65536, 1);
    drop(late);
    // To drop it does not take the lock of the new one away.
    assert!(away.take().is_err());
    drop(disks);
    assert!(std::fs::read(&path).unwrap() == before);
    is_clean(&path);
}

type Ask = fn(&dyn Node) -> Result<()>;

/// All that can be asked of a disk and can fail.
const ASKED: &[(&str, Ask)] = &[
    ("read", |n| n.read(0, &mut [0; 512])),
    ("write", |n| n.write(0, &[1; 512])),
    ("write_compressed", |n| n.write_compressed(0, &[1; 65536])),
    ("write_through", |n| n.write_through(0, &[1; 512])),
    ("zero", |n| n.zero(0, 65536, crate::bytes::Zeros::default())),
    ("discard", |n| n.discard(0, 65536)),
    ("flush", |n| n.flush()),
    ("resize", |n| n.resize(8 << 20, crate::node::Preallocation::Off)),
    ("change", |n| n.change(&mut Flat::new())),
    ("read_state", |n| n.read_state(0, &mut [0; 512])),
    ("write_state", |n| n.write_state(0, &[1; 512])),
    ("status", |n| n.status(0, 65536).map(drop)),
    ("set_behind", |n| n.set_behind(None)),
    ("set_backing", |n| n.set_backing(None, None)),
    ("empty", |n| n.empty()),
    ("check", |n| n.check(crate::node::Fix::No, &mut |_| ()).map(drop)),
    ("reopen", |n| n.reopen(Access { write: true, ..Access::default() })),
    ("reopen", |n| n.reopen(Access::default())),
];
/// What only tells something that is in memory, and the two that are the end of a disk.
const NOT_ASKED: &[&str] = &["goes_straight", "straight", "pass", "shield", "notes",
    "format", "len", "is_empty", "writable", "close", "let_go", "state_at", "backing", "lost", "other_file", "again", "below", "several", "debug", "file", "plain", "cluster_size", "qcow2", "luks",
];

/// Whatever is added to a disk has to be in one of the two lists, or this fails.
#[test]
fn all_that_can_be_asked_is_in_the_list() {
    let text = include_str!("../node.rs");
    let begin = text.find("pub trait Node").unwrap();
    let lines = text[begin..].lines().map(str::trim_end).take_while(|l| *l != "}");
    let all: std::collections::BTreeSet<&str> = lines.filter_map(|l| l.strip_prefix("    fn ")).map(|l| &l[..l.find(['(', '<']).unwrap()]).collect();
    let listed = ASKED.iter().map(|a| a.0).chain(NOT_ASKED.iter().copied()).collect();
    assert_eq!(all, listed);
}

#[test]
fn what_was_let_go_says_no_to_everything_in_the_same_way() {
    use crate::error::code::ENOTSUP;
    use crate::options::objects::{Asked as Object, read};
    let dir = Dir::new("all");
    let id = "away-secret";
    let Object::Make(w) = read(&format!("secret,id={id},data=only-for-this-test")).unwrap() else { panic!() };
    crate::crypto::secret::add(&w).unwrap();
    let secret = format!("secret,id={id}-2,data=only-for-this-test");
    let key = format!("key-secret={id}-2,iter-time=10");
    let make = |name: &str, format: &str| {
        let path = dir.at(name);
        match format {
            "luks" => made(&["create", "--object", &secret, "-f", "luks", "-o", &key, &path, "4M"]),
            f => made(&["create", "-f", f, &path, "4M"]),
        }
        let mut options = vec![("driver", format), ("file.driver", "file"), ("file.filename", path.as_str())];
        if format == "luks" {
            options.push(("key-secret", id));
        }
        asked("d", &options)
    };
    for format in ["raw", "qcow2", "luks"] {
        // What it can never do may be said in its own way.
        let cannot = |i: usize| {
            let disks = opened(vec![make(&format!("{format}-{i}"), format)]);
            ASKED[i].1(&*disks[0].1).is_err_and(|e| e.code == ENOTSUP)
        };
        let cannot: Vec<bool> = (0..ASKED.len()).map(cannot).collect();
        let what = make(format, format);
        let disks = opened(vec![what.clone()]);
        let late = disks[0].1.clone();
        let _away = Away::let_go(disks, LIMIT).unwrap();
        let (_other, looked) = Away::waiting(vec![what]).unwrap();
        for (node, who) in [(&late, "let go"), (&looked[0].1, "only looked at")] {
            for ((name, ask), cannot) in ASKED.iter().zip(&cannot) {
                let Err(e) = ask(&**node) else { panic!("{format}, {who}, {name}: yes") };
                let same = e.code == EPERM && e.to_string() == crate::bytes::gone().to_string();
                assert!(same || (*cannot && e.code == ENOTSUP), "{format}, {who}, {name}: {e:?}");
            }
            // They say that it has to be asked the usual way, which is an error.
            assert!([false, true].iter().all(|&w| matches!(node.straight(0, 4096, w), crate::node::Way::Usual)), "{format}, {who}");
            _ = node.close();
        }
    }
    crate::crypto::secret::remove(id);
}

/// A write that is held below, in a raw file and in qcow2: the image is not let go of, who comes meanwhile waits and is served, and all of it is there later.
#[test]
fn a_request_that_does_not_end_keeps_the_image_here() {
    let dir = Dir::new("held");
    for format in ["raw", "qcow2"] {
        let path = dir.at(format);
        made(&["create", "-f", format, &path, "4M"]);
        let other = dir.at(&format!("{format}-2"));
        made(&["create", "-f", "qcow2", &other, "4M"]);
        let slow = [("driver", format), ("file.driver", "blkdebug"), ("file.image.driver", "file"), ("file.image.filename", path.as_str())];
        let disks = opened(vec![asked("slow", &slow), qcow2("other", &other)]);
        let (node, second) = (disks[0].1.clone(), disks[1].1.clone());
        let debug = node.debug().unwrap();
        debug.stop_at("write_aio", "held").unwrap();
        let disks = std::thread::scope(|s| {
            let held = s.spawn(|| node.write(0, &[1; 65536]));
            debug.wait_stopped("held");
            let begun = std::time::Instant::now();
            let letting = s.spawn(|| Away::let_go(disks, Duration::from_millis(700)));
            std::thread::sleep(Duration::from_millis(200));
            let late = [s.spawn(|| node.write(1 << 20, &[2; 65536])), s.spawn(|| second.write(0, &[3; 65536]))];
            let answer = letting.join().unwrap();
            let took = begun.elapsed();
            let late = late.map(|l| l.join().unwrap());
            let still = !held.is_finished();
            // Before anything is looked at, so that a failure does not wait for ever.
            debug.resume("held").unwrap();
            held.join().unwrap().unwrap();
            let Err(Refused::Here(e, disks)) = answer else { panic!("{format}: it was let go of") };
            assert!(e.code == crate::error::code::ETIMEDOUT && e.to_string().starts_with("'slow': "), "{e}");
            assert!(still && took >= Duration::from_millis(700) && took < Duration::from_secs(30));
            assert!(late.iter().all(|l| l.is_ok()), "{late:?}");
            // It is still ours.
            assert!(Away::waiting(vec![qcow2("other", &other)]).unwrap().0.take().is_err());
            disks
        });
        let all: Vec<_> = vec![asked("slow", &slow), qcow2("other", &other)].into_iter().zip(disks.into_iter().map(|(_, n)| n)).collect();
        let disks = Away::let_go(all, LIMIT).unwrap().take().unwrap();
        holds(&*disks[0].1, 0, 65536, 1);
        holds(&*disks[0].1, 1 << 20, 65536, 2);
        holds(&*disks[1].1, 0, 65536, 3);
        gone(&*node);
    }
}

/// Two over the same one, that go on reading it while they are let go of: what is below answers until both have ended.
#[test]
fn what_is_below_answers_until_all_above_have_ended() {
    let dir = Dir::new("both");
    let (base, one, two) = (dir.at("base"), dir.at("one"), dir.at("two"));
    made(&["create", "-f", "qcow2", &base, "4M"]);
    opened(vec![qcow2("base", &base)])[0].1.write_through(0, &[7; 1 << 20]).unwrap();
    let over = |id: &str, path: &str| {
        made(&["create", "-f", "qcow2", path, "4M"]);
        asked(id, &[("driver", "qcow2"), ("file.driver", "file"), ("file.filename", path), ("backing", "base")])
    };
    let mut low = qcow2("base", &base);
    low.want.access.write = false;
    let all = [low, over("one", &one), over("two", &two)];
    let mut disks = opened(all.to_vec());
    for _ in 0..20 {
        let nodes = [disks[1].1.clone(), disks[2].1.clone()];
        std::thread::scope(|s| {
            for n in nodes.iter().flat_map(|n| [n, n]) {
                s.spawn(move || {
                    let mut b = [0; 4096];
                    while n.read(65536, &mut b).is_ok() {
                        assert!(b == [7; 4096]);
                    }
                });
            }
            std::thread::sleep(Duration::from_millis(5));
            let away = Away::let_go(std::mem::take(&mut disks), LIMIT).unwrap();
            disks = all.iter().cloned().zip(away.take().unwrap().into_iter().map(|(_, n)| n)).collect();
        });
    }
}

/// Who goes straight to the file counts too, once it says so.
#[test]
fn who_goes_straight_to_the_file_is_waited_for() {
    let dir = Dir::new("plain");
    let path = dir.at("d");
    made(&["create", "-f", "raw", &path, "4M"]);
    let raw = || asked("d", &[("driver", "raw"), ("file.driver", "file"), ("file.filename", &path)]);
    let disks = opened(vec![raw()]);
    let plain = disks[0].1.plain().unwrap();
    plain.begin(2).unwrap();
    let Err(Refused::Here(_, disks)) = Away::let_go(disks, Duration::from_millis(50)) else { panic!() };
    plain.end(1);
    let disks = vec![raw()].into_iter().zip(disks.into_iter().map(|(_, n)| n)).collect();
    std::thread::scope(|s| {
        let letting = s.spawn(|| Away::let_go(disks, LIMIT));
        std::thread::sleep(Duration::from_millis(100));
        assert!(!letting.is_finished() && plain.fd().is_some());
        // Who may not wait is told.
        assert!(!plain.try_begin(1));
        plain.end(1);
        letting.join().unwrap().unwrap();
    });
    assert_eq!(plain.begin(1).unwrap_err().code, EPERM);
    assert!(plain.fd().is_none());
}

/// Four write until they are told no, also what is only a change of the tables. What was answered is there, whoever has the image next.
#[test]
fn what_was_answered_while_it_was_let_go_is_there() {
    use crate::bytes::Zeros;
    let dir = Dir::new("race");
    for round in 0..12 {
        let path = dir.at(&format!("d{round}"));
        made(&["create", "-f", "qcow2", &path, "256M"]);
        let disks = opened(vec![qcow2("d", &path)]);
        let node = disks[0].1.clone();
        node.write(0, &vec![0xee; 256 << 20]).unwrap();
        let (away, done) = std::thread::scope(|s| {
            let write = |w: u64| {
                let place = |n: u64| (n * 4 + w) << 16;
                let one = |n: u64| if n.is_multiple_of(2) { node.zero(place(n), 65536, Zeros::default()) } else { node.write(place(n), &[w as u8 + 1; 65536]) };
                (0..1024).take_while(|&n| one(n).is_ok()).count() as u64
            };
            let writers: Vec<_> = (0..4).map(|w| s.spawn(move || write(w))).collect();
            std::thread::sleep(std::time::Duration::from_millis(round * 2));
            let away = Away::let_go(disks, LIMIT).unwrap();
            (away, writers.into_iter().map(|w| w.join().unwrap()).collect::<Vec<_>>())
        });
        let disks = away.take().unwrap();
        for (w, n) in (0u64..).zip(done) {
            for i in 0..n {
                holds(&*disks[0].1, (i * 4 + w) << 16, 65536, if i % 2 == 0 { 0 } else { w as u8 + 1 });
            }
        }
        drop(disks);
        is_clean(&path);
        std::fs::remove_file(&path).unwrap();
    }
}

#[test]
fn with_one_that_cannot_be_closed_all_stay() {
    let dir = Dir::new("stays");
    let (a, b) = (dir.at("a"), dir.at("b"));
    made(&["create", "-f", "qcow2", &a, "4M"]);
    made(&["create", "-f", "qcow2", &b, "4M"]);
    let faulty = [
        ("driver", "qcow2"),
        ("file.driver", "blkdebug"),
        ("file.image.driver", "file"),
        ("file.image.filename", a.as_str()),
        ("file.inject-error.0.event", "flush_to_disk"),
        ("file.inject-error.0.iotype", "flush"),
        ("file.inject-error.0.once", "on"),
    ];
    let disks = opened(vec![asked("a", &faulty), qcow2("b", &b)]);
    disks.iter().for_each(|(_, n)| n.write(0, &[1; 65536]).unwrap());
    let Err(Refused::Here(e, disks)) = Away::let_go(disks, LIMIT) else { panic!() };
    assert!(e.to_string().starts_with("'a': "), "{e}");
    for (_, n) in &disks {
        holds(&**n, 0, 65536, 1);
        n.write(1 << 20, &[2; 65536]).unwrap();
        n.close().unwrap();
    }
    assert!(Away::waiting(vec![qcow2("b", &b)]).unwrap().0.take().is_err());
    drop(disks);
    is_clean(&a);
    is_clean(&b);
}

#[test]
fn a_base_goes_with_its_disk() {
    let dir = Dir::new("base");
    let (base, top) = (dir.at("base"), dir.at("top"));
    made(&["create", "-f", "qcow2", &base, "4M"]);
    let writer = opened(vec![qcow2("w", &base)]);
    writer[0].1.write(0, &[1; 65536]).unwrap();
    drop(Away::let_go(writer, LIMIT).unwrap());
    made(&["create", "-f", "qcow2", "-F", "qcow2", "-b", &base, &top]);
    let away = Away::let_go(opened(vec![qcow2("d", &top)]), LIMIT).unwrap();
    // Both are free, and with the base taken the disk is not either.
    let writer = opened(vec![qcow2("w", &base)]);
    assert!(away.take().is_err());
    drop(opened(vec![qcow2("t", &top)].into_iter().map(|mut a| { a.want.backing = false; a }).collect()));
    drop(writer);
    holds(&*away.take().unwrap()[0].1, 0, 65536, 1);
}

#[test]
fn a_disk_that_two_have_is_one_again() {
    let dir = Dir::new("shared");
    let (base, a, b) = (dir.at("base"), dir.at("a"), dir.at("b"));
    made(&["create", "-f", "qcow2", &base, "4M"]);
    for top in [&a, &b] {
        made(&["create", "-f", "qcow2", "-F", "qcow2", "-b", &base, top]);
    }
    let over = |id: &str, path: &str| asked(id, &[("driver", "qcow2"), ("file.driver", "file"), ("file.filename", path), ("backing", "base")]);
    let mut low = qcow2("base", &base);
    low.want.access.write = false;
    let one = |all: &[Arc<dyn Node>]| all[1..].iter().all(|n| Arc::ptr_eq(&n.backing().unwrap(), &all[0]));
    let disks = opened(vec![low, over("a", &a), over("b", &b)]);
    assert!(one(&disks.iter().map(|(_, n)| n.clone()).collect::<Vec<_>>()));
    let old = disks[0].1.clone();
    let away = Away::let_go(disks, LIMIT).unwrap();
    let (ids, nodes): (Vec<_>, Vec<_>) = away.take().unwrap().into_iter().unzip();
    assert!(one(&nodes) && !Arc::ptr_eq(&old, &nodes[0]));
    assert_eq!(ids, ["base", "a", "b"]);
}

#[test]
fn another_file_or_another_size_is_not_taken() {
    let dir = Dir::new("other");
    let (path, other) = (dir.at("d"), dir.at("other"));
    made(&["create", "-f", "qcow2", &path, "4M"]);
    let away = Away::let_go(opened(vec![qcow2("d", &path)]), LIMIT).unwrap();
    std::fs::copy(&path, &other).unwrap();
    std::fs::rename(&path, dir.at("was")).unwrap();
    std::fs::rename(&other, &path).unwrap();
    assert_eq!(away.take().err().unwrap().to_string(), "'d': There is another file with that name");
    std::fs::rename(dir.at("was"), &path).unwrap();
    made(&["resize", "-f", "qcow2", &path, "8M"]);
    assert_eq!(away.take().err().unwrap().to_string(), "'d': The disk has another size");
    // Nobody was left with it.
    drop(opened(vec![qcow2("d", &path)]));
}

#[test]
fn to_look_writes_nothing_whatever_the_options_say() {
    let dir = Dir::new("look");
    let path = dir.at("d");
    std::fs::write(&path, vec![1; 1 << 20]).unwrap();
    let raw = || asked("d", &[("driver", "raw"), ("read-only", "off"), ("force-share", "off"), ("file.driver", "file"), ("file.filename", &path), ("file.read-only", "off")]);
    let source = opened(vec![raw()]);
    let (away, looked) = Away::waiting(vec![raw()]).unwrap();
    assert!(!looked[0].1.writable());
    // The source goes on with its own meanwhile.
    source[0].1.write(0, &[2; 512]).unwrap();
    let source = Away::let_go(source, LIMIT).unwrap();
    let disks = away.take().unwrap();
    holds(&*disks[0].1, 0, 512, 2);
    disks[0].1.write(512, &[3; 512]).unwrap();
    drop(disks);
    holds(&*source.take().unwrap()[0].1, 512, 512, 3);
}

/// The set keeps the file open all the time, so only what is done on purpose lets go of it.
#[test]
fn with_files_that_somebody_else_opened() {
    let dir = Dir::new("sets");
    let path = dir.at("d");
    made(&["create", "-f", "qcow2", &path, "4M"]);
    let file = std::fs::File::options().read(true).write(true).open(&path).unwrap();
    crate::sets::add(file, Some(7002), None).unwrap();
    let given = || qcow2("d", "/dev/fdset/7002");
    let by_name = || Away::waiting(vec![qcow2("d", &path)]).unwrap().0;
    let (away, _) = Away::waiting(vec![given()]).unwrap();
    let other = by_name().take().unwrap();
    assert!(away.take().is_err());
    // What was locked before it was refused is not kept.
    drop(other);
    drop(by_name().take().unwrap());
    let disks = away.take().unwrap();
    disks[0].1.write(0, &[1; 65536]).unwrap();
    assert!(by_name().take().is_err());
    let away = Away::let_go(vec![(given(), disks[0].1.clone())], LIMIT).unwrap();
    let other = by_name().take().unwrap();
    holds(&*other[0].1, 0, 65536, 1);
    drop((other, disks));
    // Dropped without letting go of it, the lock goes too.
    drop(away.take().unwrap());
    drop(by_name().take().unwrap());
    crate::sets::remove(7002, None).unwrap();
}

#[test]
fn without_flushes_all_is_there_too() {
    let dir = Dir::new("unsafe");
    let path = dir.at("d");
    made(&["create", "-f", "qcow2", &path, "4M"]);
    let mut a = qcow2("d", &path);
    a.want.access.cache = Cache::Unsafe;
    let disks = opened(vec![a]);
    disks[0].1.write(0, &[1; 65536]).unwrap();
    let away = Away::let_go(disks, LIMIT).unwrap();
    holds(&*away.take().unwrap()[0].1, 0, 65536, 1);
    assert!(Path::new(&path).exists());
    is_clean(&path);
}

/// As a machine that comes is made: one after another, each one over some of those before.
#[test]
fn one_by_one_they_are_told_and_then_taken() {
    let dir = Dir::new("one-by-one");
    let (a, b) = (dir.at("a"), dir.at("b"));
    made(&["create", "-f", "qcow2", &a, "4M"]);
    std::fs::write(&b, vec![0; 2 << 20]).unwrap();
    let file = asked("file", &[("driver", "file"), ("filename", &a)]);
    let over = asked("over", &[("driver", "qcow2"), ("file", "file")]);
    let read = Asked { want: want(false), ..asked("read", &[("driver", "raw"), ("file.driver", "file"), ("file.filename", &b)]) };
    let mut away = Away::default();
    assert!(away.is_empty() && away.add(over.clone(), &["file".into()]).is_err(), "what it is over is not there");
    away.add(file, &[]).unwrap();
    let told = away.add(over, &["file".into()]).unwrap();
    assert_eq!((told.len(), told.writable(), told.format()), (4 << 20, true, "qcow2"));
    assert_eq!(told.read(0, &mut [0; 512]).unwrap_err().code, EPERM);
    let told = away.add(read, &[]).unwrap();
    assert_eq!((told.len(), told.writable()), (2 << 20, false));
    let disks = away.take().unwrap();
    assert_eq!(disks.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(), ["file", "over", "read"]);
    disks[1].1.write(0, &[7; 4096]).unwrap();
    holds(&*disks[1].1, 0, 4096, 7);
    disks[1].1.flush().unwrap();
    drop(disks);
    away.remove("read");
    // The file is longer now, because of the image in it.
    assert_eq!(away.take().unwrap().len(), 2);
}
