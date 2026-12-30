// Own
//! The same works over real images: of qcow2 in memory with power cuts, and in files beside `qemu-img`.

use super::sim::Rng;
use super::*;
use crate::memory::Memory;
use crate::node::{Node, Zeros};
use crate::qcow2::image::{Open, Parts};
use crate::qcow2::{Image, Options, create};
use std::sync::Arc;

const SIZE: u64 = 1 << 20;

fn image(file: &Arc<Memory>, behind: Option<Arc<dyn Node>>) -> Arc<dyn Node> {
    let how = Open { write: true, check: false, cache: 1 << 20, unmap: true };
    Arc::new(Image::open(file.clone(), how, &|_| Ok(Parts { backing: behind.clone(), ..Parts::default() })).expect("it opens"))
}

fn make(cluster_size: u64, behind: bool) -> Arc<Memory> {
    let file = Arc::new(Memory::new());
    let backing_file = behind.then(|| "behind".to_string());
    let backing_format = behind.then(|| "qcow2".to_string());
    create(file.clone(), None, &Options { size: SIZE, cluster_size, backing_file, backing_format, ..Options::default() }).expect("it is made");
    file
}

fn fill(node: &dyn Node, rng: &mut Rng, times: u64) {
    for _ in 0..times {
        let at = rng.below(SIZE / 512) * 512;
        let len = (512 << rng.below(9)).min(SIZE - at);
        if rng.chance(25) {
            node.zero(at, len, Zeros { unmap: true, fast: false }).expect("zeros");
        } else {
            node.write(at, &vec![1 + rng.below(255) as u8; len as usize]).expect("a write");
        }
    }
}

fn all(node: &dyn Node) -> Vec<u8> {
    let mut v = vec![0; SIZE as usize];
    node.read(0, &mut v).expect("it reads");
    v
}

/// The base loses its power at some call, or none, and then all the files are opened again.
#[test]
fn a_commit_of_qcow2_survives_power_cuts() {
    for seed in 0..150 {
        let mut rng = Rng(seed);
        let clusters = [512, 4096, 65536];
        let mut files = Vec::new();
        let mut nodes: Vec<Arc<dyn Node>> = Vec::new();
        for n in 0..3 {
            let file = make(clusters[rng.below(3) as usize], n > 0);
            let node = image(&file, nodes.last().cloned());
            fill(&*node, &mut rng, 12);
            node.flush().expect("a flush");
            files.push(file);
            nodes.push(node);
        }
        let wanted = all(&*nodes[2]);
        let base = rng.below(2) as usize;
        let empty = base == 1 && rng.chance(70);
        let last = if empty && rng.chance(40) { 2 } else { base };
        if rng.chance(80) {
            files[last].fail_at(files[last].calls() + rng.below(if last == 2 { 12 } else { 60 }));
        }
        let end = commit(&Commit { top: &nodes[2], base: &nodes[base], workers: 1 + rng.below(4) as usize, empty }, &Free);
        drop(nodes);
        for cut in 0..4 {
            let mut behind = None;
            for (n, file) in files.iter().enumerate() {
                let node = image(&Arc::new(file.cut(seed * 7 + cut)), behind);
                if n == base && end == Ok(End::Done) {
                    assert!(all(&*node) == wanted, "seed {seed}, cut {cut}: the base");
                }
                behind = Some(node);
            }
            assert!(all(&*behind.expect("the top")) == wanted, "seed {seed}, cut {cut}: the top");
        }
    }
}

#[test]
fn a_stream_and_a_backup_of_qcow2() {
    for seed in 0..40 {
        let mut rng = Rng(seed);
        let clusters = [512, 4096, 65536];
        let (low, high, copy) = (make(clusters[rng.below(3) as usize], false), make(clusters[rng.below(3) as usize], true), make(65536, false));
        let base = image(&low, None);
        fill(&*base, &mut rng, 12);
        let top = image(&high, Some(base));
        fill(&*top, &mut rng, 6);
        let wanted = all(&*top);

        let target = image(&copy, None);
        let shield = Shield::new(top.clone(), target.clone(), unit_for(&*target, 1), None, Broken::Write).expect("a shield");
        std::thread::scope(|s| {
            let work = s.spawn(|| backup(&Backup { shield: &shield, workers: 4, top: false }, &Free));
            fill(&*shield, &mut rng, 30);
            assert_eq!(work.join().expect("the backup"), Ok(End::Done));
        });
        assert!(all(&*image(&Arc::new(copy.cut(seed)), None)) == wanted, "seed {seed}: the backup");

        let wanted = all(&*top);
        let front = Front::new(top.clone());
        assert_eq!(stream(&Stream { top: &front, base: None, workers: 4 }, &Free), Ok(End::Done));
        relink(&*top, None, None, None).expect("a link");
        assert!(all(&*top) == wanted, "seed {seed}: the stream");
        assert!(all(&*image(&Arc::new(high.cut(seed)), None)) == wanted, "seed {seed}: the stream after a cut");
    }
}

/// Each does the same commit over a copy of the same files, and the one of the system looks at both.
#[cfg(target_os = "linux")]
#[test]
fn commit_does_what_qemu_img_does() {
    use crate::file::Access;
    use crate::open::{Want, open};
    use std::process::Command;
    let tool = |args: &[&str]| {
        let out = Command::new("qemu-img").args(args).output().expect("qemu-img");
        assert!(out.status.success(), "{args:?}: {}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    };
    if Command::new("qemu-img").arg("--version").output().is_err() {
        eprintln!("there is no qemu-img here: nothing is compared");
        return;
    }
    let dir = std::env::temp_dir().join(format!("oxhive-jobs-{}", std::process::id()));
    for seed in 0..12u64 {
        let mut rng = Rng(seed);
        let name = |who: &str, n: usize| dir.join(who).join(format!("{n}.img")).to_str().expect("a name").to_string();
        for who in ["ours", "theirs"] {
            std::fs::create_dir_all(dir.join(who)).expect("a folder");
        }
        let formats = [if rng.chance(50) { "raw" } else { "qcow2" }, "qcow2", "qcow2"];
        for n in 0..3 {
            let cluster = format!("cluster_size={}", [4096, 65536, 1 << 20][rng.below(3) as usize]);
            let (path, behind) = (name("ours", n), format!("{}.img", n.max(1) - 1));
            let mut args = vec!["create", "-q", "-f", formats[n]];
            if formats[n] == "qcow2" {
                args.extend(["-o", &cluster]);
            }
            if n > 0 {
                args.extend(["-b", &behind, "-F", formats[n - 1]]);
            }
            args.extend([&path, "1M"]);
            tool(&args);
            let access = Access { write: true, unmap: true, ..Access::default() };
            let node = open(&path, &Want { format: Some(formats[n].into()), access, backing: true, check: false, data: true, ..Want::default() }).expect("it opens");
            fill(&*node, &mut rng, 10);
            // Room kept for later writes is given back here. Without it both copies would begin with leaked clusters.
            node.close().expect("it closes");
            drop(node);
            std::fs::copy(&path, name("theirs", n)).expect("a copy");
        }
        let base = rng.below(2) as usize;
        let empty = base == 1 && rng.chance(70);
        {
            let access = Access { write: true, unmap: true, ..Access::default() };
            let want = |n: usize, backing| Want { format: Some(formats[n].into()), access, backing, check: false, data: true, ..Want::default() };
            let mut nodes = vec![open(&name("ours", 0), &want(0, true)).expect("the base")];
            for n in 1..3 {
                let node = open(&name("ours", n), &want(n, false)).expect("an image");
                node.set_behind(nodes.last().cloned()).expect("what is behind");
                nodes.push(node);
            }
            let end = commit(&Commit { top: &nodes[2], base: &nodes[base], workers: 4, empty }, &Free);
            assert_eq!(end, Ok(End::Done));
            for node in nodes.iter().rev().filter(|n| n.writable()) {
                node.close().expect("it closes");
            }
        }
        let (below, theirs) = (format!("{base}.img"), name("theirs", 2));
        if empty {
            tool(&["commit", "-q", "-f", "qcow2", &theirs]);
        } else {
            tool(&["commit", "-q", "-d", "-b", &below, "-f", "qcow2", &theirs]);
        }
        for n in [base, 2] {
            tool(&["compare", "-q", "-f", formats[n], "-F", formats[n], &name("ours", n), &name("theirs", n)]);
        }
        for n in [base, 2] {
            if formats[n] == "qcow2" {
                tool(&["check", "-q", "-f", "qcow2", &name("ours", n)]);
            }
        }
    }
    std::fs::remove_dir_all(dir).ok();
}

/// One work over files, for `compare.py`: `JOBS_DO` is which, and `JOBS_FILES` the disk and the other one. It prints what it took.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "only for compare.py"]
fn one_work() {
    use crate::file::Access;
    use crate::open::{Want, open};
    let text = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name} is missing"));
    let (work, files) = (text("JOBS_DO"), text("JOBS_FILES"));
    let files: Vec<_> = files.split_whitespace().collect();
    let want = |backing| {
        let access = Access { write: true, unmap: true, ..Access::default() };
        Want { format: Some("qcow2".into()), access, backing, check: false, data: true, ..Want::default() }
    };
    let proc = |file: &str| std::fs::read_to_string(format!("/proc/self/{file}")).expect("proc");
    let ticks = || {
        let all = proc("stat");
        let after = all.rsplit(')').next().unwrap_or_default().split_whitespace().skip(11).take(2);
        after.map(|n| n.parse::<f64>().expect("ticks")).sum::<f64>() / 100.0
    };
    let (disk, other) = if work == "commit" {
        let base = open(files[1], &want(true)).expect("the base");
        let top = open(files[0], &want(false)).expect("the disk");
        top.set_behind(Some(base.clone())).expect("what is behind");
        (top, Some(base))
    } else {
        (open(files[0], &want(true)).expect("the disk"), files.get(1).map(|f| open(f, &want(false)).expect("the other one")))
    };
    let (from, cpu) = (std::time::Instant::now(), ticks());
    let workers = std::env::var("JOBS_WORKERS").ok().and_then(|n| n.parse().ok()).unwrap_or(4);
    let end = match (work.as_str(), &other) {
        ("commit", Some(base)) => commit(&Commit { top: &disk, base, workers, empty: false }, &Free),
        ("stream", _) => {
            let end = stream(&Stream { top: &Front::new(disk.clone()), base: None, workers }, &Free);
            relink(&*disk, None, None, None).expect("a link");
            end
        }
        ("backup", Some(target)) => {
            let shield = Shield::new(disk.clone(), target.clone(), unit_for(&**target, 1), None, Broken::Write).expect("a shield");
            backup(&Backup { shield: &shield, workers, top: false }, &Free)
        }
        ("mirror", Some(target)) => {
            let echo = Echo::new(disk.clone(), target.clone(), 65536, false).expect("an echo");
            mirror(&Mirror { echo: &echo, from: Start::All, workers, enough: &|| true }, &Free)
        }
        _ => panic!("what is {work}?"),
    };
    assert_eq!(end, Ok(End::Done));
    let (seconds, cpu) = (from.elapsed().as_secs_f64(), ticks() - cpu);
    // Room that is no longer used is given back here, and it is not part of the work.
    disk.close().expect("it closes");
    if let Some(other) = &other {
        other.close().expect("it closes");
    }
    let status = proc("status");
    let peak = status.lines().find_map(|l| l.strip_prefix("VmHWM:")).and_then(|l| l.split_whitespace().next()).unwrap_or("0").to_string();
    println!("OURS {seconds:.3} {cpu:.2} {peak}");
}
