// Own
use super::*;
use crate::error::code::{EACCES, EAGAIN, EPERM};
use crate::file::Cache;
use std::ffi::OsString;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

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
    Away::let_go(asked.zip(disks.into_iter().map(|(_, n)| n)).collect()).unwrap()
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
    let source = Away::let_go(source.collect()).unwrap();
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
    let away = Away::let_go(disks).unwrap();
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
    let Err(Refused::Here(e, disks)) = Away::let_go(disks) else { panic!() };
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
    drop(Away::let_go(writer).unwrap());
    made(&["create", "-f", "qcow2", "-F", "qcow2", "-b", &base, &top]);
    let away = Away::let_go(opened(vec![qcow2("d", &top)])).unwrap();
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
    let away = Away::let_go(disks).unwrap();
    let (ids, nodes): (Vec<_>, Vec<_>) = away.take().unwrap().into_iter().unzip();
    assert!(one(&nodes) && !Arc::ptr_eq(&old, &nodes[0]));
    assert_eq!(ids, ["base", "a", "b"]);
}

#[test]
fn another_file_or_another_size_is_not_taken() {
    let dir = Dir::new("other");
    let (path, other) = (dir.at("d"), dir.at("other"));
    made(&["create", "-f", "qcow2", &path, "4M"]);
    let away = Away::let_go(opened(vec![qcow2("d", &path)])).unwrap();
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
    let source = Away::let_go(source).unwrap();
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
    let away = Away::let_go(vec![(given(), disks[0].1.clone())]).unwrap();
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
    let away = Away::let_go(disks).unwrap();
    holds(&*away.take().unwrap()[0].1, 0, 65536, 1);
    assert!(Path::new(&path).exists());
    is_clean(&path);
}
