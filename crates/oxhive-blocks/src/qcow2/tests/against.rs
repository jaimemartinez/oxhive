// Own
//! The same images for `qemu-img check` and for this program: the same counts, the same lines, the same way to end. Only with OXHIVE_QEMU_IMG=1.

use super::*;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

fn run(program: &str, args: &[&str]) -> (i32, String, String) {
    let o = Command::new(program).args(args).env("LC_ALL", "C").output().unwrap();
    let text = |b: Vec<u8>| String::from_utf8_lossy(&b).into_owned();
    (o.status.code().unwrap_or(-1), text(o.stdout), text(o.stderr))
}

/// What `qemu-img check` prints of a report.
fn human(r: &Report) -> String {
    let mut s = String::new();
    if r.corruptions + r.leaks + r.check_errors == 0 {
        s += "No errors were found on the image.\n";
    }
    if r.corruptions > 0 {
        s += &format!("\n{} errors were found on the image.\nData may be corrupted, or further writes to the image may corrupt it.\n", r.corruptions);
    }
    if r.leaks > 0 {
        s += &format!("\n{} leaked clusters were found on the image.\nThis means waste of disk space, but no harm to data.\n", r.leaks);
    }
    if r.check_errors > 0 {
        s += &format!("\n{} internal errors have occurred during the check.\n", r.check_errors);
    }
    if r.total != 0 && r.allocated != 0 {
        let of = |a: u64, b: u64| a as f64 * 100.0 / b as f64;
        s += &format!(
            "{}/{} = {:.2}% allocated, {:.2}% fragmented, {:.2}% compressed clusters\n",
            r.allocated,
            r.total,
            of(r.allocated, r.total),
            of(r.fragmented, r.allocated),
            of(r.compressed, r.allocated)
        );
    }
    if r.end != 0 {
        s += &format!("Image end offset: {}\n", r.end);
    }
    s
}

/// The end, the output and the messages of this program, as `qemu-img check` has them.
fn ours(m: &Arc<Memory>, fix: Fix) -> (i32, String, Vec<String>) {
    let mut said = Vec::new();
    let mut out = String::new();
    let mut go = || {
        let i = open(m, fix != Fix::No, true)?;
        let mut r = i.check(fix, &mut |line| said.push(line.to_string()))?;
        if r.corruptions_fixed + r.leaks_fixed > 0 {
            out += &format!(
                "The following inconsistencies were found and repaired:\n\n    {} leaked clusters\n    {} corruptions\n\nDouble checking the fixed image now...\n",
                r.leaks_fixed, r.corruptions_fixed
            );
            r = i.check(Fix::No, &mut |line| said.push(line.to_string()))?;
        }
        out += &human(&r);
        i.close()?;
        Ok(r)
    };
    let r: Result<Report> = go();
    if let Err(e) = &r {
        out += &format!("({e})");
    }
    let end = match &r {
        Err(_) => 1,
        Ok(r) if r.check_errors > 0 => 1,
        Ok(r) if r.corruptions > 0 => 2,
        Ok(r) if r.leaks > 0 => 3,
        Ok(_) => 0,
    };
    (end, out, said)
}

/// The images to begin with, each with what was done to it.
fn images(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut v = Vec::new();
    let options = [
        "cluster_size=512",
        "cluster_size=512,compat=0.10",
        "cluster_size=4096,refcount_bits=1",
        "cluster_size=4096,refcount_bits=2",
        "cluster_size=4096,refcount_bits=64",
        "cluster_size=16384,extended_l2=on",
        "cluster_size=65536",
        "cluster_size=65536,lazy_refcounts=on",
    ];
    for (n, o) in options.iter().enumerate() {
        for what in 0..3 {
            let mut dice = Dice::new((n * 3 + what) as u64);
            let path = dir.join("base.qcow2");
            let p = path.to_str().unwrap();
            let size = if o.contains("=512") { 200 << 10 } else { 4 << 20 };
            let (end, _, err) = run("qemu-img", &["create", "-q", "-f", "qcow2", "-o", o, p, &size.to_string()]);
            assert_eq!(end, 0, "{err}");
            for part in 0..3 {
                let mut args = vec!["-f".to_string(), "qcow2".into()];
                for _ in 0..6 {
                    let at = dice.n(size / 512) * 512;
                    let len = ((1 + dice.n(200)) * 512).min(size - at);
                    let how = match dice.n(6) {
                        0 => "write -z",
                        1 => "discard",
                        _ => "write -P 7",
                    };
                    args.extend(["-c".into(), format!("{how} {at} {len}")]);
                    if what == 1 {
                        let cluster = if o.contains("=512") { 512 } else { 65536 };
                        args.extend(["-c".into(), format!("write -c -P {} {} {cluster}", 1 + dice.n(200), dice.n(size / cluster) * cluster)]);
                    }
                }
                args.push(p.into());
                run("qemu-io", &args.iter().map(|a| &a[..]).collect::<Vec<_>>());
                if what > 0 && part < 2 {
                    run("qemu-img", &["snapshot", "-c", &format!("s{part}"), p]);
                }
            }
            v.push((format!("{o} {what}"), std::fs::read(&path).unwrap()));
        }
    }
    v
}

fn get(b: &[u8], at: u64, n: usize) -> u64 {
    b.get(at as usize..at as usize + n).map_or(0, |b| b.iter().fold(0, |x, &b| x << 8 | u64::from(b)))
}

/// Breaks something of the tables, and says what.
fn damage(b: &mut Vec<u8>, dice: &mut Dice) -> String {
    let cluster = 1u64 << get(b, 20, 4);
    let (l1, l1_size) = (get(b, 40, 8), get(b, 36, 4));
    let (table, snapshots) = (get(b, 48, 8), get(b, 64, 8));
    let l2s: Vec<u64> = (0..l1_size).map(|i| get(b, l1 + i * 8, 8) & 0x00ff_ffff_ffff_fe00).filter(|&n| n != 0).collect();
    let block = get(b, table, 8);
    let l2 = if l2s.is_empty() { l1 } else { l2s[dice.n(l2s.len() as u64) as usize] };
    let used = |b: &[u8], from: u64, dice: &mut Dice| {
        let some: Vec<u64> = (0..cluster / 8).map(|i| from + i * 8).filter(|&at| get(b, at, 8) != 0).collect();
        if some.is_empty() || dice.n(5) == 0 { from + dice.n(cluster / 8) * 8 } else { some[dice.n(some.len() as u64) as usize] }
    };
    let (name, at) = match dice.n(12) {
        0 | 1 => ("L1", l1 + dice.n(l1_size.max(1)) * 8),
        2..=6 => ("L2", used(b, l2, dice)),
        7 | 8 => ("block", used(b, block, dice)),
        9 => ("table", table + dice.n(3) * 8),
        10 if get(b, 60, 4) > 0 => ("snapshots", snapshots + dice.n(5) * 8),
        10 => ("block", block + dice.n(cluster / 8) * 8),
        _ => {
            let len = b.len() as u64;
            let to = len - 1 - dice.n(len.min(6 * cluster));
            b.truncate(to as usize);
            return format!("cut to {to}");
        }
    };
    let old = get(b, at, 8);
    let new = match dice.n(7) {
        0 => 0,
        1 | 2 => old ^ 1 << dice.n(64),
        3 => old ^ 1 << 63,
        4 => old.wrapping_add(cluster),
        5 => get(b, used(b, l2, dice), 8),
        _ => old ^ (1 + dice.n(255)) << (8 * dice.n(8)),
    };
    if let Some(b) = b.get_mut(at as usize..at as usize + 8) {
        b.copy_from_slice(&new.to_be_bytes());
    }
    format!("{name} at {at:#x}: {old:x} to {new:x}")
}

#[test]
fn says_what_qemu_says() {
    if std::env::var_os("OXHIVE_QEMU_IMG").is_none() {
        eprintln!("not tried: it needs qemu-img and OXHIVE_QEMU_IMG=1");
        return;
    }
    let dir: PathBuf = std::env::temp_dir().join(format!("oxhive-check-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("one.qcow2");
    let p = path.to_str().unwrap();
    let mut wrong: BTreeMap<String, u32> = BTreeMap::new();
    let (mut tried, mut more, mut limits, mut ends, mut better) = (0, 0, 0, BTreeMap::new(), BTreeMap::new());
    for (n, (name, base)) in images(&dir).iter().enumerate() {
        for seed in 0..60 {
            let mut dice = Dice::new((n * 1000 + seed) as u64);
            let mut b = base.clone();
            let done: Vec<String> = (0..seed.min(3)).map(|_| damage(&mut b, &mut dice)).collect();
            for (fix, args) in [(Fix::No, &["check", "-f", "qcow2", p][..]), (Fix::Leaks, &["check", "-f", "qcow2", "-r", "leaks", p]), (Fix::All, &["check", "-f", "qcow2", "-r", "all", p])] {
                std::fs::write(&path, &b).unwrap();
                let (end, out, err) = run("qemu-img", args);
                let failed: Vec<&str> = err.lines().filter(|l| l.starts_with("qemu-img: ") || l.starts_with("qcow2: ")).collect();
                let err: Vec<&str> = err.lines().map(|l| l.strip_prefix("qemu-img: ERROR").map_or(l, |_| &l[10..]))
                    .filter(|l| !l.starts_with("qemu-img: ") && !l.starts_with("qcow2: ")).collect();
                let m = Arc::new(Memory::from_vec(&b));
                let (our_end, our_out, our_err) = ours(&m, fix);
                tried += 1;
                *ends.entry(end).or_insert(0) += 1;
                let our_out = if our_end == 1 && end == 1 && out.is_empty() { String::new() } else { our_out };
                if (end, &out) == (our_end, &our_out) && err == our_err {
                    continue;
                }
                let gave_up = |what: &str| failed.iter().any(|l| l.contains(what));
                if gave_up("File too large") || gave_up("Cannot allocate memory") || gave_up("No medium found") {
                    // A file of terabytes, which only the drive of this test refuses, and a check that goes on after it closed its own image.
                    limits += 1;
                    continue;
                }
                if fix == Fix::All && end != 1 && run("qemu-img", &["check", "-f", "qcow2", p]).0 == 1 {
                    // What it left cannot even be opened.
                    limits += 1;
                    continue;
                }
                if fix == Fix::All && end == 1 && (gave_up("Preventing invalid write") || our_end == 1 && err == our_err) {
                    // It puts something new in the place of a table that it could not count, and then refuses to write there. What we leave instead has to be
                    // as good as we say, and it is qemu-img that says it.
                    std::fs::write(&path, m.to_vec()).unwrap();
                    let (end, out, _) = run("qemu-img", &["check", "-f", "qcow2", p]);
                    let again = ours(&m, Fix::No);
                    if (end, &out) == (again.0, &again.1) {
                        more += 1;
                        *better.entry((end, our_end)).or_insert(0) += 1;
                        continue;
                    }
                }
                let many = wrong.entry(name.clone()).or_default();
                *many += 1;
                if *many <= 3 {
                    println!("---- {name}, seed {seed}, {fix:?}: {done:#?}\nqemu: {end}, {failed:?}\n{out}{}", err.iter().take(12).copied().collect::<Vec<_>>().join("\n"));
                    let first = (0..err.len().max(our_err.len())).find(|&n| err.get(n).copied() != our_err.get(n).map(|l| &l[..])).unwrap_or_default();
                    println!("first other line, {first}: {:?} and {:?}", err.get(first), our_err.get(first));
                    println!("ours: {our_end}\n{our_out}{}", our_err.iter().take(12).cloned().collect::<Vec<_>>().join("\n"));
                }
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    println!("{tried} checks, by how qemu-img ended: {ends:?}. Given up there and not here: {more}, which end like this after it: {better:?}. Too large: {limits}. Different: {wrong:?}");
    assert!(wrong.is_empty());
}

/// What qemu-img lists of the snapshots, without their dates.
fn listed(p: &str) -> Vec<(String, String)> {
    let (end, out, err) = run("qemu-img", &["snapshot", "-l", "-U", p]);
    assert_eq!(end, 0, "{err}");
    out.lines().filter(|l| l.starts_with(|c: char| c.is_ascii_digit())).map(|l| l.split_whitespace()).map(|mut l| (l.next().unwrap().into(), l.next().unwrap().into())).collect()
}

/// The same things are done by qemu-img to a file and by us to another: both give the same disks and snapshots, and qemu-img finds nothing wrong in ours.
#[test]
fn does_what_qemu_does() {
    if std::env::var_os("OXHIVE_QEMU_IMG").is_none() {
        eprintln!("not tried: it needs qemu-img and OXHIVE_QEMU_IMG=1");
        return;
    }
    let dir: PathBuf = std::env::temp_dir().join(format!("oxhive-does-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (theirs, mine) = (dir.join("theirs.qcow2"), dir.join("ours.qcow2"));
    let (theirs, mine) = (theirs.to_str().unwrap(), mine.to_str().unwrap());
    let raw = |p: &str, snapshot: Option<&str>| {
        let to = dir.join("raw");
        let to = to.to_str().unwrap();
        let mut args = vec!["convert", "-U", "-f", "qcow2", "-O", "raw"];
        let name = snapshot.map(|s| format!("snapshot.name={s}"));
        args.extend(name.iter().flat_map(|n| ["-l", n]));
        args.extend([p, to]);
        let (end, _, err) = run("qemu-img", &args);
        assert_eq!(end, 0, "{err}");
        std::fs::read(to).unwrap()
    };
    let (mut done, mut refused) = (0, 0);
    for (n, (name, base)) in images(&dir).iter().enumerate() {
        std::fs::write(theirs, base).unwrap();
        // Some of theirs have leaks from the beginning.
        let (end, out, err) = run("qemu-img", &["check", "-f", "qcow2", "-r", "all", theirs]);
        assert_eq!(end, 0, "{out}{err}");
        let m = Arc::new(Memory::from_vec(&std::fs::read(theirs).unwrap()));
        let mut dice = Dice::new(n as u64);
        let mut last = String::new();
        for round in 0..12 {
            let i = open(&m, true, false).unwrap();
            let all = i.snapshots();
            let some = (!all.is_empty()).then(|| all[dice.n(all.len() as u64) as usize].name.clone());
            let new = format!("n{round}");
            let size = ((1 + dice.n(i.len() / 256)) * 512).to_string();
            let (args, how) = match (dice.n(5), &some) {
                (0 | 1, Some(s)) => (vec!["snapshot", "-a", s, theirs], i.snapshot_apply(s)),
                (2, Some(s)) => {
                    let id = all.iter().find(|a| a.name == *s).unwrap().id.clone();
                    (vec!["snapshot", "-d", s, theirs], i.snapshot_delete(&id, s))
                }
                (3, _) => (vec!["resize", "--shrink", "-f", "qcow2", theirs, &size], i.resize(size.parse().unwrap(), crate::node::Preallocation::Off)),
                _ => (vec!["snapshot", "-c", &new, theirs], i.snapshot_create(&new, 1, 1)),
            };
            let what = format!("{name}, after {last:?}: {args:?}");
            let (end, _, err) = run("qemu-img", &args);
            assert_eq!(end == 0, how.is_ok(), "{what}: {err} and {how:?}");
            last = args.join(" ");
            done += 1;
            refused += u32::from(end != 0);
            if let Err(e) = &how {
                assert!(err.contains(&e.to_string()), "{what}: {err} and {e}");
            }
            i.close().unwrap();
            drop(i);
            std::fs::write(mine, m.to_vec()).unwrap();
            let (end, out, err) = run("qemu-img", &["check", "-f", "qcow2", mine]);
            assert_eq!(end, 0, "{what}: {out}{err}");
            let list = listed(mine);
            assert_eq!(list, listed(theirs), "{what}");
            assert!(raw(mine, None) == raw(theirs, None), "{what}: the disk");
            if round % 4 == 3 {
                for (_, s) in &list {
                    assert!(raw(mine, Some(s)) == raw(theirs, Some(s)), "{what}: the snapshot {s}");
                }
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    println!("{done} things done by both, {refused} refused by both");
}
