use super::*;

struct Lab(PathBuf);

impl Lab {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("oxhive-audit-{}", crate::auth::random_hex(6).unwrap()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn open(&self) -> Arc<Audit> {
        Audit::new(self.0.join("audit"))
    }

    fn files(&self) -> Vec<PathBuf> {
        files(&self.0.join("audit")).unwrap().into_iter().map(|f| f.1).collect()
    }

    fn report(&self) -> Report {
        verify(&self.0.join("audit"), &[]).unwrap()
    }

    /// Changes the file as somebody with an editor would.
    fn edit(&self, f: impl FnOnce(Vec<String>) -> Vec<String>) {
        let path = &self.files()[0];
        let lines = std::fs::read_to_string(path).unwrap().lines().map(str::to_owned).collect();
        std::fs::write(path, f(lines).iter().map(|l| format!("{l}\n")).collect::<String>()).unwrap();
    }
}

impl Drop for Lab {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn ana() -> Actor {
    Actor::User { user: "ana".into() }
}

fn draft(name: &str) -> Draft {
    Draft::new("user.delete", ana()).field("name", name)
}

fn act(a: &Arc<Audit>, name: &str) {
    a.begin_now(draft(name), false).finish_now(Outcome::Ok, Some(204), None, Map::new());
}

fn all(a: &Audit) -> Vec<(String, &'static str)> {
    let mut out = vec![];
    a.read(|e| {
        out.push((e.text(), e.result));
        ControlFlow::Continue(())
    })
    .unwrap();
    out
}

#[test]
fn each_action_is_told_with_its_result() {
    let lab = Lab::new();
    let a = lab.open();
    act(&a, "eva");
    a.begin_now(draft("leo"), true).finish_now(Outcome::Refused, Some(403), None, Map::new());
    a.begin_now(draft("max"), true).finish_now(Outcome::Failed, Some(409), None, Map::new());
    let open = a.begin_now(draft("zoe"), true);
    assert_eq!(all(&a), [
        ("ana asked to delete user zoe".into(), "running"),
        ("ana could not delete user max".into(), "failed"),
        ("ana was not allowed to delete user leo".into(), "refused"),
        ("ana deleted user eva".into(), "ok"),
    ]);
    // The process dies here.
    std::mem::forget(open);
    let b = lab.open();
    act(&b, "kim");
    assert_eq!(all(&b)[1], ("ana asked to delete user zoe, and it is not known how it ended".into(), "unknown"));
    let r = lab.report();
    assert!(r.sound() && r.records == 10 && r.torn == 0, "{r:?}");
}

#[test]
fn what_is_changed_or_removed_is_noticed() {
    type Edit = fn(Vec<String>) -> Vec<String>;
    let edits: [(&str, Edit); 7] = [
        ("changed", |mut l| { l[5] = l[5].replace("n2", "n9"); l }),
        ("missing", |mut l| { l.remove(4); l }),
        ("not in its place", |mut l| { l.swap(4, 5); l }),
        ("not in its place", |mut l| { let x = l[4].clone(); l.insert(5, x); l }),
        ("the end is missing", |mut l| { l.truncate(5); l }),
        ("not because it was their turn", |mut l| { l.drain(..3); l }),
        ("cannot be read", |mut l| { l[4] = "x".into(); l }),
    ];
    for (what, edit) in edits {
        let lab = Lab::new();
        let a = lab.open();
        (0..5).for_each(|i| act(&a, &format!("n{i}")));
        a.close();
        assert!(lab.report().sound());
        lab.edit(edit);
        let r = lab.report();
        assert!(r.problems.iter().any(|p| p.contains(what)), "{what}: {r:?}");
        // It does not go away by starting again and writing more.
        let a = lab.open();
        act(&a, "later");
        a.close();
        assert!(!lab.report().sound(), "{what}");
    }
}

#[test]
fn a_rewritten_log_needs_a_head_from_elsewhere() {
    let lab = Lab::new();
    let a = lab.open();
    (0..5).for_each(|i| act(&a, &format!("n{i}")));
    a.close();
    let kept = a.head();
    drop(a);
    // Whoever may write here can make another one from the start, and nothing in it is wrong.
    std::fs::remove_dir_all(lab.0.join("audit")).unwrap();
    let a = lab.open();
    (0..8).for_each(|i| act(&a, &format!("other{i}")));
    a.close();
    let dir = lab.0.join("audit");
    assert!(lab.report().sound());
    for hash in [kept.hash.clone(), kept.hash[..12].to_string()] {
        assert!(!verify(&dir, &[Head { seq: kept.seq, hash }]).unwrap().sound());
    }
    assert!(verify(&dir, &[a.head()]).unwrap().sound());
}

#[test]
fn a_line_cut_by_a_crash_is_tolerated() {
    for cut in [1, 30, 70, 120] {
        let lab = Lab::new();
        let a = lab.open();
        act(&a, "eva");
        act(&a, "leo");
        drop(a);
        let path = lab.files()[0].clone();
        let mut bytes = std::fs::read(&path).unwrap();
        bytes.truncate(bytes.len() - cut);
        std::fs::write(&path, &bytes).unwrap();
        let r = lab.report();
        assert!(r.sound() && r.unfinished, "{r:?}");
        let a = lab.open();
        act(&a, "max");
        let r = lab.report();
        assert!(r.sound() && r.torn == u64::from(cut > 1) && !r.unfinished, "{cut}: {r:?}");
        assert_eq!(all(&a).iter().map(|e| e.1).collect::<Vec<_>>(), ["ok", if cut > 1 { "unknown" } else { "ok" }, "ok"]);
    }
    // Zeros, as some file systems leave, or nothing at all.
    for tail in [vec![0; 300], vec![0, b'\n', 0, b'\n'], vec![]] {
        let lab = Lab::new();
        act(&lab.open(), "eva");
        let path = lab.files()[0].clone();
        let bytes = [std::fs::read(&path).unwrap(), tail].concat();
        std::fs::write(&path, bytes).unwrap();
        act(&lab.open(), "max");
        assert!(lab.report().sound());
        // A new file that only got its name.
        std::fs::write(lab.0.join("audit").join("000000000006.log"), b"").unwrap();
        let a = lab.open();
        act(&a, "zoe");
        let r = lab.report();
        assert!(r.sound() && all(&a).len() == 3, "{r:?}");
    }
}

#[test]
fn it_takes_no_more_room_than_it_was_given() {
    let lab = Lab::new();
    let a = lab.open();
    a.limit(Limits { total: 64 << 10, days: None });
    for i in 0..1500 {
        act(&a, &format!("n{i}"));
    }
    let size: u64 = lab.files().iter().map(|p| p.metadata().unwrap().len()).sum();
    assert!(size <= (64 << 10) + 1000 && size > 40 << 10, "{size}");
    a.close();
    let r = lab.report();
    assert!(r.sound() && r.pruned && r.files > 4, "{r:?}");
    assert_eq!(all(&a)[0].0, "ana deleted user n1499");
    // Taking one more away is not the same as its turn having come.
    std::fs::remove_file(&lab.files()[0]).unwrap();
    assert!(!lab.report().sound());
    std::fs::remove_file(&lab.files()[1]).unwrap();
    assert!(lab.report().problems.len() > 1);
}

#[test]
fn a_command_makes_no_room() {
    let lab = Lab::new();
    let a = lab.open();
    // More than what a server without options would keep, made in the size of a test.
    a.limit(Limits { total: 1 << 20, days: None });
    (0..1500).for_each(|i| act(&a, &format!("n{i}")));
    a.close();
    let before = lab.files();
    assert!(before.len() > 2);
    let command = lab.open();
    command.limit(Limits::NONE);
    act(&command, "last");
    command.close();
    assert_eq!(lab.files(), before);
    assert_eq!(all(&command).len(), 1501);
    // With less room it would have.
    let server = lab.open();
    server.limit(Limits { total: 256 << 10, days: None });
    act(&server, "one more");
    assert!(lab.files().len() < before.len());
}

#[test]
fn old_records_go_after_their_days() {
    let lab = Lab::new();
    let a = lab.open();
    a.limit(Limits { days: Some(30), ..Limits::default() });
    act(&a, "eva");
    // Its file was started long ago and nothing has been written on it for more than that.
    let path = lab.files()[0].clone();
    a.log().current.as_mut().unwrap().since -= 40 * 86400;
    File::options().append(true).open(&path).unwrap().set_modified(std::time::SystemTime::now() - Duration::from_secs(40 * 86400)).unwrap();
    a.tidy();
    assert!(!path.exists());
    a.close();
    let r = lab.report();
    assert!(r.sound() && r.pruned && all(&a).len() == 1, "{r:?}");
}

#[test]
fn a_failure_is_not_final_and_leaves_a_mark() {
    let lab = Lab::new();
    // A file where the folder should be.
    std::fs::write(lab.0.join("audit"), "").unwrap();
    let a = lab.open();
    assert!(a.begin_now(draft("eva"), true).seq.is_none());
    act(&a, "leo");
    assert!(a.failing().is_some());
    std::fs::remove_file(lab.0.join("audit")).unwrap();
    std::thread::sleep(RETRY);
    a.tidy();
    assert!(a.failing().is_none());
    assert_eq!(all(&a), [("Oxhive could not record 2 things before this".into(), "ok")]);
    // Its file taken away under its feet.
    act(&a, "max");
    a.close();
    std::fs::write(&lab.files()[0], "").unwrap();
    a.tidy();
    assert!(a.failing().is_some());
    std::thread::sleep(RETRY);
    act(&a, "zoe");
    assert!(all(&a).iter().any(|e| e.0 == "Oxhive found that this log had been changed or cut"));
    a.close();
    assert!(!lab.report().sound());
}

/// The drive fails, and the system drops what it had for it. `there` says what is left in its place.
fn dropped(a: &Audit, there: impl Fn(&[u8]) -> Vec<u8>) {
    let mut log = a.log();
    let c = log.current.as_ref().unwrap();
    let (path, kept) = (c.path.clone(), c.paper.kept.load(SeqCst) as usize);
    let mut bytes = std::fs::read(&path).unwrap();
    assert!(bytes.len() > kept, "all of it was safe");
    let rest = there(&bytes[kept..]);
    bytes.truncate(kept);
    std::fs::write(&path, [bytes, rest].concat()).unwrap();
    log.failed(&anyhow::anyhow!("Input/output error"));
}

#[test]
fn what_a_drive_that_failed_dropped_is_written_again() {
    type Left = fn(&[u8]) -> Vec<u8>;
    let left: [(&str, Left); 4] = [
        ("zeros", |b| vec![0; b.len()]),
        ("nothing", |_| vec![]),
        ("half of it", |b| b.iter().enumerate().map(|(i, b)| if i < 700 { *b } else { 0 }).collect()),
        ("all, which the system still shows", |b| b.to_vec()),
    ];
    for (what, there) in left {
        let lab = Lab::new();
        let a = lab.open();
        assert!(a.begin_now(draft("eva"), true).seq.is_some());
        (0..20).for_each(|i| act(&a, &format!("n{i}")));
        dropped(&a, there);
        act(&a, "refused");
        std::thread::sleep(RETRY);
        assert!(a.begin_now(draft("zoe"), true).seq.is_some(), "{what}");
        let told = all(&a);
        assert!((0..20).all(|i| told.contains(&(format!("ana deleted user n{i}"), "ok"))), "{what}: {told:?}");
        a.close();
        let r = lab.report();
        assert!(r.sound() && r.torn == 0, "{what}: {r:?}");
    }
    // But never over what somebody else wrote there.
    let lab = Lab::new();
    let a = lab.open();
    assert!(a.begin_now(draft("eva"), true).seq.is_some());
    act(&a, "leo");
    dropped(&a, |b| String::from_utf8(b.to_vec()).unwrap().replace("leo", "max").into_bytes());
    std::thread::sleep(RETRY);
    act(&a, "zoe");
    a.close();
    assert!(!lab.report().sound());
}

#[test]
fn what_another_process_left_halfway_to_a_drive_that_fails_is_written_again() {
    let lab = Lab::new();
    let a = lab.open();
    (0..20).for_each(|i| act(&a, &format!("n{i}")));
    {
        let mut log = a.log();
        let path = log.current.take().unwrap().path;
        let bytes = std::fs::read(&path).unwrap();
        std::fs::write(&path, vec![0; bytes.len()]).unwrap();
        log.again = Some(Again { path, at: 0, bytes });
    }
    act(&a, "zoe");
    a.close();
    let r = lab.report();
    assert!(r.sound() && r.torn == 0, "{r:?}");
    assert!(std::fs::read_dir(&a.dir).unwrap().all(|f| f.unwrap().path().extension().is_none_or(|e| e != "new")));
}

#[test]
fn many_at_once_wait_for_the_drive_and_each_one_is_there() {
    let lab = Lab::new();
    let a = lab.open();
    a.limit(Limits { total: FILES * 4096, days: None });
    std::thread::scope(|s| {
        for t in 0..8 {
            let a = &a;
            s.spawn(move || (0..10).for_each(|i| {
                let open = a.begin_now(draft(&format!("n{t}-{i}")), true);
                let seq = open.seq.expect("it was written");
                let log = a.log();
                let c = log.current.as_ref().unwrap();
                assert!(seq < log.head.seq || c.fresh.is_empty(), "{seq} did not wait");
            }));
        }
    });
    a.close();
    assert!(lab.report().sound());
}

#[test]
fn whoever_insists_does_not_keep_it_closed() {
    let lab = Lab::new();
    std::fs::write(lab.0.join("audit"), "").unwrap();
    let a = lab.open();
    act(&a, "eva");
    assert!(a.failing().is_some());
    std::fs::remove_file(lab.0.join("audit")).unwrap();
    let begun = Instant::now();
    while a.failing().is_some() {
        assert!(begun.elapsed() < RETRY * 5, "it is still closed");
        std::thread::sleep(Duration::from_millis(100));
        act(&a, "leo");
    }
}

#[test]
fn whoever_insists_is_counted_and_not_written_down() {
    let lab = Lab::new();
    let a = lab.open();
    let written = (0..5000).filter(|_| a.allows("failed logins")).count();
    assert_eq!(written, BURST as usize);
    assert!(a.allows("logins of ana"), "each origin has its own");
    a.tidy();
    let told = all(&a);
    assert_eq!(told, [("Oxhive left out 4900 more like the previous ones, from failed logins".into(), "ok")]);
    assert!(!a.allows("failed logins"));
    a.tidy();
    assert_eq!(all(&a).len(), 1, "not every second");
}

#[test]
fn hostile_names_stay_in_their_place() {
    assert_eq!(clean("a\r\nb\0\u{1b}[31m"), "a\\u{d}\\u{a}b\\u{0}\\u{1b}[31m");
    assert_eq!(clean("ana\u{202e}nimda\u{200b}"), "ana\\u{202e}nimda\\u{200b}");
    assert_eq!(clean("x oxh_0123"), "(hidden)");
    assert_eq!(clean("https://ana:pass@word@store.example/x"), "https://(hidden)@store.example/x");
    assert_eq!(clean("not to ana:hunter2@registry.example/app:1, but later"), "not to (hidden)@registry.example/app:1, but later");
    for kept in ["ana@node-2", "ssh://ana@192.0.2.9:22", "registry.example:5000/app:1", &format!("app:1@sha256:{}", "ab".repeat(32))] {
        assert_eq!(clean(kept), kept);
    }
    assert_eq!(clean(&"ñ".repeat(5000)).chars().count(), MAX_TEXT + 1);
    assert_eq!(plain(&json!({ "a": 1 })), None);
    assert_eq!(plain(&json!([1, "a\nb", { "x": 1 }, [2, "c\n", null], []])), Some(json!([1, "a\\u{a}b", "2, c\\u{a}", "none"])));
    let lab = Lab::new();
    let a = lab.open();
    act(&a, &format!("x\n{} {{\"seq\":9}}", "0".repeat(64)));
    act(&a, "{name}{vm}\u{2028}");
    let r = lab.report();
    assert!(r.sound() && r.records == 5, "{r:?}");
}

/// Not a test of anything: `cargo test --release -- --ignored --nocapture cost`.
#[test]
#[ignore = "only measures"]
fn cost() {
    let lab = Lab::new();
    let a = lab.open();
    let time = |n: u32, what: &str, f: &dyn Fn(u32)| {
        let t = Instant::now();
        (0..n).for_each(f);
        println!("{what}: {:?}", t.elapsed() / n);
    };
    time(200, "strict action, waiting for the disk", &|_| a.begin_now(draft("eva"), true).finish_now(Outcome::Ok, None, None, Map::new()));
    time(20000, "normal action", &|_| act(&a, "eva"));
    time(200000, "looking a route up", &|_| assert!(std::hint::black_box(actions::find("GET", "/vms", None)).is_none()));
    let size: u64 = lab.files().iter().map(|p| p.metadata().unwrap().len()).sum();
    println!("{} bytes for each action", size / 20200);
    while a.head().seq < 270_000 {
        act(&a, "eva");
    }
    let size: u64 = lab.files().iter().map(|p| p.metadata().unwrap().len()).sum();
    time(3, &format!("reading {} MiB", size >> 20), &|_| drop(all(&a)));
    time(3, "verifying them", &|_| assert!(lab.report().sound()));
}
