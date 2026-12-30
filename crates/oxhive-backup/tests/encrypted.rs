//! What encryption adds. The rules common to every repository run here too.

#[path = "repo.rs"]
mod rules;

use oxhive_backup::{Apart, CHUNK, Meta, RecoveryKey, Repo, Secret};
use rules::common::*;
use std::fs;
use std::path::PathBuf;

fn record(d: &Dir, id: &str) -> PathBuf {
    d.0.join("backups").join(format!("{id}.json"))
}

fn opens(d: &Dir, key: &str) -> bool {
    Repo::open_existing(&d.0, Some(&Secret::parse(key).unwrap())).is_ok()
}

fn files(dir: &std::path::Path, out: &mut Vec<PathBuf>) {
    for f in fs::read_dir(dir).unwrap() {
        let p = f.unwrap().path();
        if p.is_dir() { files(&p, out) } else { out.push(p) }
    }
}

#[test]
fn nothing_readable_is_left_in_the_folder() {
    let d = Dir::new("plain-text");
    let r = open(&d.0);
    let data = b"SECRET-CONTENTS ".repeat(CHUNK / 16);
    let meta = Meta { owner: "SECRET-OWNER".into(), label: "SECRET-LABEL".into(), automatic: true, config: "SECRET-CONFIG".into() };
    let b = r.create(meta, vec![source(&data)], &mut |_| Ok(())).unwrap();
    assert_eq!(verify(&r, &b.id), 0);
    let plain = blake3::hash(&data).to_hex().to_string();
    let mut all = vec![];
    files(&d.0, &mut all);
    assert!(all.len() >= 5);
    for f in all {
        let bytes = fs::read(&f).unwrap();
        assert!(!bytes.windows(6).any(|w| w == b"SECRET" || w == b"disk-0"), "{}", f.display());
        let name = f.to_string_lossy().into_owned();
        assert!(!name.contains("SECRET") && !name.contains(&plain), "{name}");
    }
    let other = Dir::new("plain-text-2");
    encrypted(&other.0, "a").create(meta_of("x"), vec![source(&data)], &mut |_| Ok(())).unwrap();
    let names = |d: &Dir| d.chunks().iter().map(|p| p.file_name().unwrap().to_owned()).collect::<Vec<_>>();
    assert!(names(&d).iter().all(|n| !names(&other).contains(n)), "the same data has other names in another repository");
}

fn meta_of(owner: &str) -> Meta {
    Meta { owner: owner.into(), ..meta() }
}

#[test]
fn only_the_right_key_opens_it() {
    let d = Dir::new("keys");
    let (confirmed, text) = recovery();
    let r = Repo::create_encrypted(&d.0, &secret("a"), &confirmed, CHEAP).unwrap();
    let data = noise(2, 20);
    let b = save(&r, &data);
    assert!(error(Repo::open_existing(&d.0, Some(&secret("b")))).contains("wrong passphrase"));
    assert!(error(Repo::open_existing(&d.0, Some(&Secret::parse(&recovery().1).unwrap()))).contains("wrong recovery key"));
    assert!(error(Repo::open_existing(&d.0, None)).contains("is encrypted"));
    assert!(error(Repo::open(&d.0)).contains("is encrypted"));
    // As somebody would type it from paper.
    let typed = Secret::parse(&format!(" {} ", text.to_uppercase().replace('-', " "))).unwrap();
    let r = Repo::open_existing(&d.0, Some(&typed)).unwrap();
    assert_eq!(r.read_all(&r.get(&b.id).unwrap().disks[0]).unwrap(), data);
    assert!(error(Repo::create_encrypted(&d.0, &secret("a"), &recovery().0, CHEAP)).contains("already"));
}

#[test]
fn a_recovery_key_must_be_kept_before_it_is_used() {
    let key = RecoveryKey::generate().unwrap();
    let text = key.reveal().to_string();
    let last = if text.ends_with('0') { "1" } else { "0" };
    let wrong = format!("{}{last}", &text[..text.len() - 1]);
    assert!(error(Secret::parse(&wrong)).contains("mistake"), "a slip is not taken for a passphrase");
    assert!(key.confirm(&wrong).is_err());
    assert!(RecoveryKey::generate().unwrap().confirm(&text).is_err(), "it is another one");
    assert!(Secret::parse("short").is_err());
}

#[test]
fn changing_the_keys_does_not_touch_the_data() {
    let d = Dir::new("change");
    let (confirmed, old) = recovery();
    let r = Repo::create_encrypted(&d.0, &secret("a"), &confirmed, CHEAP).unwrap();
    let b = save(&r, &noise(2, 21));
    let contents = || d.chunks().into_iter().chain([record(&d, &b.id)]).map(|p| fs::read(p).unwrap()).collect::<Vec<_>>();
    let before = contents();
    r.set_passphrase(&secret("b"), CHEAP).unwrap();
    assert!(!opens(&d, "only for tests a") && opens(&d, "only for tests b") && opens(&d, &old));
    // With the recovery key alone, a lost passphrase can be replaced.
    let r = Repo::open_existing(&d.0, Some(&Secret::parse(&old).unwrap())).unwrap();
    r.set_passphrase(&secret("c"), CHEAP).unwrap();
    let (confirmed, new) = recovery();
    r.set_recovery(&confirmed).unwrap();
    assert!(opens(&d, "only for tests c") && opens(&d, &new) && !opens(&d, &old));
    assert!(r.set_passphrase(&Secret::parse(&new).unwrap(), CHEAP).is_err());
    assert!(contents() == before);
    assert_eq!(verify(&encrypted(&d.0, "c"), &b.id), 0);
}

#[test]
fn losing_the_wrapped_key_is_survivable() {
    let d = Dir::new("header");
    let r = open(&d.0);
    let b = save(&r, &noise(1, 22));
    let (mark, spare) = (d.0.join("format.json"), d.0.join("format.copy.json"));
    let good = fs::read(&mark).unwrap();
    assert!(good == fs::read(&spare).unwrap());
    let middle = good.windows(5).position(|w| w == b"\"key\"").unwrap() + 20;
    for case in 0..4 {
        match case {
            0 => fs::remove_file(&mark).unwrap(),
            1 => fs::write(&mark, &good[..good.len() / 2]).unwrap(),
            2 => fs::write(&mark, b"").unwrap(),
            _ => flip(&mark, middle),
        }
        assert!(error(Repo::open_existing(&d.0, Some(&secret("a")))).contains("copy it over"), "case {case}");
        assert!(Repo::open(&d.0).is_err(), "case {case}: never a new repository on top");
        fs::copy(&spare, &mark).unwrap();
        assert_eq!(verify(&encrypted(&d.0, "a"), &b.id), 0);
    }
    // Cut between the two writes of a change of passphrase: the old one still works.
    r.set_passphrase(&secret("b"), CHEAP).unwrap();
    fs::write(&mark, &good).unwrap();
    assert!(opens(&d, "only for tests a"));
}

#[test]
fn an_unencrypted_repository_cannot_take_its_place() {
    let d = Dir::new("downgrade");
    let r = open(&d.0);
    let b = save(&r, &noise(1, 23));
    fs::write(d.0.join("format.json"), br#"{"format":1}"#).unwrap();
    assert!(error(Repo::open_existing(&d.0, Some(&secret("a")))).contains("not encrypted"));
    let plain = Repo::open(&d.0).unwrap();
    assert_eq!(plain.list().unwrap().1, [b.id]);
    // The cost comes from the file: it must not be able to exhaust the memory.
    let mut h: serde_json::Value = serde_json::from_slice(&fs::read(d.0.join("format.copy.json")).unwrap()).unwrap();
    h["passphrase"]["memory_kib"] = u32::MAX.into();
    for f in ["format.json", "format.copy.json"] {
        fs::write(d.0.join(f), h.to_string()).unwrap();
    }
    assert!(error(Repo::open_existing(&d.0, Some(&secret("a")))).contains("out of range"));
}

#[test]
fn swapped_and_renamed_files_are_detected() {
    let d = Dir::new("swap");
    let r = open(&d.0);
    let (a, b) = (save(&r, &noise(2, 24)), save(&r, &noise(2, 25)));
    assert_eq!((verify(&r, &a.id), verify(&r, &b.id)), (0, 0));
    let swap = |x: &PathBuf, y: &PathBuf| {
        let (p, q) = (fs::read(x).unwrap(), fs::read(y).unwrap());
        fs::write(x, q).unwrap();
        fs::write(y, p).unwrap();
    };
    // Chunks.
    let c = d.chunks();
    swap(&c[0], &c[1]);
    assert!(r.read_all(&a.disks[0]).is_err() || r.read_all(&b.disks[0]).is_err());
    swap(&c[0], &c[1]);
    // Records: exchanged, under a new name, truncated or altered anywhere.
    let (x, y) = (record(&d, &a.id), record(&d, &b.id));
    swap(&x, &y);
    assert_eq!(r.list().unwrap().1.len(), 2);
    swap(&x, &y);
    fs::copy(&x, record(&d, "1-other")).unwrap();
    assert_eq!(r.list().unwrap().1, ["1-other"]);
    assert!(r.clean().is_err());
    fs::remove_file(record(&d, "1-other")).unwrap();
    let good = fs::read(&x).unwrap();
    for at in (0..good.len()).step_by(7) {
        flip(&x, at);
        assert!(r.get(&a.id).is_err());
        fs::write(&x, &good[..at]).unwrap();
        assert!(r.get(&a.id).is_err());
        fs::write(&x, &good).unwrap();
    }
    assert!(r.get(&a.id).is_ok());
    // The result of a verification of another backup, or written by somebody without the key.
    let result = |id: &str| d.0.join("verified").join(format!("{id}.json"));
    let shown = || r.list().unwrap().0.iter().filter(|l| l.verified.is_some()).count();
    assert_eq!(shown(), 2);
    fs::copy(result(&a.id), result(&b.id)).unwrap();
    assert_eq!(shown(), 1);
    fs::write(result(&a.id), br#"{"at":1,"damaged":0}"#).unwrap();
    assert_eq!(shown(), 0);
}

#[test]
fn files_of_another_repository_are_not_accepted() {
    let (d, e) = (Dir::new("foreign"), Dir::new("foreign-2"));
    let (r, other) = (open(&d.0), open(&e.0)); // same passphrase, different key
    let b = save(&other, &noise(1, 26));
    fs::copy(record(&e, &b.id), record(&d, &b.id)).unwrap();
    assert_eq!(r.list().unwrap().1, [b.id]);
}

#[test]
fn the_key_file_must_be_private_and_outside() {
    let (d, k) = (Dir::new("key-file"), Dir::new("key-file-keys"));
    open(&d.0);
    fs::create_dir_all(&k.0).unwrap();
    let write = |p: PathBuf, text: &str| {
        let _ = fs::remove_file(&p);
        fs::write(&p, text).unwrap();
        #[cfg(unix)]
        fs::set_permissions(&p, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
        p
    };
    let good = write(k.0.join("key"), "\u{feff}only for tests a\r\n");
    let read = |p: &PathBuf| Secret::from_file(p, &[&d.0]);
    assert!(Repo::open_existing(&d.0, Some(&read(&good).unwrap())).is_ok());
    assert!(error(read(&write(d.0.join("key"), "only for tests a"))).contains("inside the repository"));
    assert!(error(read(&write(k.0.join("two"), "only for tests a\nonly for tests b"))).contains("single line"));
    assert!(read(&write(k.0.join("empty"), "")).is_err() && read(&k.0.join("missing")).is_err());
    #[cfg(unix)]
    {
        fs::set_permissions(&good, std::os::unix::fs::PermissionsExt::from_mode(0o640)).unwrap();
        assert!(error(read(&good)).contains("chmod 600"));
    }
    let key = RecoveryKey::generate().unwrap();
    assert!(key.save(&d.0.join("recovery"), &[&d.0]).is_err());
    let out = k.0.join("recovery");
    key.save(&out, &[&d.0]).unwrap();
    assert!(key.save(&out, &[&d.0]).is_err(), "it never overwrites another key");
    assert!(matches!(Secret::from_file(&out, &[&d.0]).unwrap(), Secret::Recovery(_)));
}

/// With `TMPDIR` in the drive to measure, and after `cargo build --release -p oxhive-backup --examples`:
/// `cargo test --release -p oxhive-backup --test encrypted -- --ignored --nocapture cost`
#[test]
#[ignore = "only measures"]
fn cost() {
    use std::time::Instant;
    let data = noise(512, 27);
    let speed = |t: Instant| format!("{:.0} MiB/s", 512.0 / t.elapsed().as_secs_f64());
    for round in 0..3 {
        for (enc, apart) in [(false, false), (true, false), (true, true)] {
            let d = Dir::new(&format!("cost-{round}-{enc}-{apart}"));
            let r = if apart {
                let mut run = std::process::Command::new(PathBuf::from(env!("CARGO_TARGET_TMPDIR")).with_file_name("release/examples/keep-folder"));
                run.arg(&d.0);
                let by = Apart::start(&d.0, run, Default::default()).unwrap();
                Repo::create_encrypted_through(&d.0, &by, &secret("a"), &recovery().0, CHEAP).unwrap()
            } else if enc {
                encrypted(&d.0, "a")
            } else {
                Repo::open(&d.0).unwrap()
            };
            let t = Instant::now();
            let b = save(&r, &data);
            let first = speed(t);
            let t = Instant::now();
            save(&r, &data);
            let again = speed(t);
            let t = Instant::now();
            assert_eq!(verify(&r, &b.id), 0);
            println!("encrypted {enc}, apart {apart}: first {first}, unchanged {again}, verify {}, {} bytes added", speed(t), b.added);
        }
    }
    let d = Dir::new("cost-open");
    let (confirmed, text) = recovery();
    Repo::create_encrypted(&d.0, &secret("a"), &confirmed, Default::default()).unwrap();
    for s in [secret("a"), Secret::parse(&text).unwrap()] {
        let t = Instant::now();
        Repo::open_existing(&d.0, Some(&s)).unwrap();
        println!("open: {:?}", t.elapsed());
    }
}
