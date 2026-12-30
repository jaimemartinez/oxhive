use oxhive_backup::wrap;
use oxhive_keys::{By, Confirmed, Cost, How, Place, RecoveryKey, Ring, Secret, Tag, With, look, place, tag};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::Command;
use zeroize::Zeroizing;

const CHEAP: Cost = Cost { memory_kib: 64, passes: 1 };

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("oxhive-keys-{}", oxhive_backup::hex(&wrap::new_key().unwrap()[..6])));
        std::fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    fn sub(&self, name: &str) -> PathBuf {
        let dir = self.0.join(name);
        std::fs::create_dir(&dir).unwrap();
        dir
    }

    fn volume(&self, name: &str) -> PathBuf {
        let file = self.0.join(name);
        File::create(&file).unwrap().set_len(place::VOLUME).unwrap();
        file
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn paper() -> (Confirmed, Secret) {
    let k = RecoveryKey::generate().unwrap();
    let text = k.reveal();
    (k.confirm(&text).unwrap(), Secret::parse(&text).unwrap())
}

fn recovery(s: &Secret) -> &RecoveryKey {
    let Secret::Recovery(r) = s else { panic!() };
    r
}

fn phrase(text: &str) -> Secret {
    Secret::parse(text).unwrap()
}

fn error<T>(r: anyhow::Result<T>) -> String {
    format!("{:#}", r.err().expect("it should have failed"))
}

/// The header of an encrypted disk, with nothing else.
fn image(path: &Path, luks: bool, extra: &[u8]) {
    let mut b = vec![0u8; 64 << 10];
    b[..8].copy_from_slice(b"QFI\xfb\0\0\0\x03");
    b[23] = 16;
    b[35] = 2 * luks as u8;
    b[103] = 112;
    b[112..112 + extra.len()].copy_from_slice(extra);
    std::fs::write(path, b).unwrap();
}

#[test]
fn the_drive_and_the_paper_are_enough_and_the_drive_alone_is_not() {
    let f = Folder::new();
    let (node, drive, other, data) = (f.sub("node"), f.sub("drive"), f.sub("other"), f.sub("data"));
    let (confirmed, paper1) = paper();
    let mut ring = Ring::create(&node, How::Passphrase(&phrase("a long passphrase"), CHEAP), &confirmed, 5).unwrap();
    assert!(error(ring.new_disk("d1")).contains("no key yet"));
    ring.prepare("d1", Place::Folder(&drive)).unwrap();
    let (key, tag) = ring.new_disk("d1").unwrap();
    let (key2, tag2) = ring.new_disk("d1").unwrap();
    assert!(key.reveal().len() == 64 && *key.reveal() != *key2.reveal() && tag.by() == tag2.by());

    // Nothing of what is written anywhere is a key.
    for file in [node.join("node.json"), drive.join("keys.json")] {
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(!text.contains(&*key.reveal()) && !text.contains("passphrase\": \"a long"));
        #[cfg(unix)]
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&file).unwrap().permissions()) & 0o777, 0o600);
    }
    assert!(!serde_json::to_string(&tag).unwrap().contains(&*key.reveal()) && !format!("{key:?}").contains(&*key.reveal()));

    // The same node, after a restart.
    let closed = look(&node).unwrap().unwrap();
    assert_eq!(closed.by(), By::Passphrase);
    assert!(error(closed.open(With::Secret(&phrase("another passphrase")))).contains("not the passphrase"));
    assert!(error(closed.open(With::File)).contains("not opened that way"));
    let again = closed.open(With::Secret(&phrase("a long passphrase"))).unwrap();
    assert_eq!((*again.disk(&tag).unwrap().reveal()).clone(), *key.reveal());
    // Without the passphrase, with the paper.
    assert_eq!(*closed.open(With::Secret(&paper1)).unwrap().disk(&tag).unwrap().reveal(), *key.reveal());

    // Another node, which only has the drive and the paper of the first one.
    let (confirmed2, paper2) = paper();
    let mut new = Ring::create(&other, How::Passphrase(&phrase("the one of the other"), CHEAP), &confirmed2, 5).unwrap();
    assert!(error(new.disk(&tag)).contains("recovery key of that one") && !new.can(&tag));
    assert!(error(new.adopt(Place::Folder(&drive), recovery(&paper2))).contains("opens nothing here"));
    assert!(error(new.adopt(Place::Folder(&data), recovery(&paper1))).contains("nothing was ever encrypted"));
    assert_eq!(new.adopt(Place::Folder(&drive), recovery(&paper1)).unwrap(), 1);
    assert_eq!(*new.disk(&tag).unwrap().reveal(), *key.reveal());
    // It makes its own there, and what there was stays.
    new.prepare("d1", Place::Folder(&drive)).unwrap();
    assert_ne!(new.new_disk("d1").unwrap().1.by(), tag.by());
    let new = look(&other).unwrap().unwrap().open(With::Secret(&paper2)).unwrap();
    assert_eq!(*new.disk(&tag2).unwrap().reveal(), *key2.reveal());
}

#[test]
fn another_recovery_key_reaches_each_location_when_it_is_there() {
    let f = Folder::new();
    let (node, a, b, third) = (f.sub("node"), f.sub("a"), f.volume("b"), f.sub("third"));
    let b = File::options().read(true).write(true).open(b).unwrap();
    let ((c1, p1), (c2, p2)) = (paper(), paper());
    let mut ring = Ring::create(&node, How::Passphrase(&phrase("a long passphrase"), CHEAP), &c1, 5).unwrap();
    ring.prepare("a", Place::Folder(&a)).unwrap();
    ring.prepare("b", Place::Volume(&b)).unwrap();
    let (key, tag) = ring.new_disk("b").unwrap();
    assert!(ring.behind().is_empty());
    ring.renew_recovery(&c2, 9).unwrap();
    assert_eq!((ring.behind(), ring.tried()), (vec!["a", "b"], 9));
    // Only one of them is connected.
    ring.prepare("a", Place::Folder(&a)).unwrap();
    assert_eq!(ring.behind(), ["b"]);
    assert!(error(ring.try_recovery(&p1, 10)).contains("not the recovery key"));
    ring.try_recovery(&p2, 11).unwrap();
    let closed = look(&node).unwrap().unwrap();
    assert!(closed.open(With::Secret(&p1)).is_err());
    let mut ring = closed.open(With::Secret(&p2)).unwrap();
    assert_eq!((ring.behind(), ring.tried()), (vec!["b"], 11));

    let (c3, _) = paper();
    let mut other = Ring::create(&third, How::Passphrase(&phrase("the one of the other"), CHEAP), &c3, 5).unwrap();
    // What `behind` promises.
    assert!(other.adopt(Place::Folder(&a), recovery(&p1)).is_err());
    assert!(other.adopt(Place::Volume(&b), recovery(&p2)).is_err());
    ring.prepare("b", Place::Volume(&b)).unwrap();
    assert!(other.adopt(Place::Volume(&b), recovery(&p1)).is_err());
    other.adopt(Place::Volume(&b), recovery(&p2)).unwrap();
    assert_eq!(*other.disk(&tag).unwrap().reveal(), *key.reveal());
    assert_eq!(*ring.disk(&tag).unwrap().reveal(), *key.reveal());
}

#[test]
fn every_way_of_opening_it_and_from_one_to_another() {
    let f = Folder::new();
    let (node, drive, file) = (f.sub("node"), f.sub("drive"), f.0.join("node.key"));
    let (c, p) = paper();
    let mut ring = Ring::create(&node, How::File(&file), &c, 1).unwrap();
    ring.prepare("d", Place::Folder(&drive)).unwrap();
    let (key, tag) = ring.new_disk("d").unwrap();
    let right = |r: Ring| assert_eq!(*r.disk(&tag).unwrap().reveal(), *key.reveal());
    let closed = || look(&node).unwrap().unwrap();
    right(closed().open(With::File).unwrap());
    // Whoever has the same name for something else does not lose it.
    assert!(error(ring.change(How::File(&file))).contains("already exists"));
    let good = std::fs::read(&file).unwrap();
    for bad in [&good[1..], &[b'0'; 64][..], &[b'x'; 64][..]] {
        std::fs::write(&file, bad).unwrap();
        assert!(closed().open(With::File).is_err());
    }
    std::fs::write(&file, &good).unwrap();

    // The TPM, which here is a turn of the bytes.
    let turn = |b: &[u8]| b.iter().map(|b| b ^ 0x55).collect::<Vec<_>>();
    let seal = |k: &[u8]| Ok(turn(k).iter().map(|b| format!("{b:02x}")).collect::<String>());
    let unseal = |t: &str| Ok(Zeroizing::new(turn(&(0..t.len()).step_by(2).map(|i| u8::from_str_radix(&t[i..i + 2], 16).unwrap()).collect::<Vec<_>>())));
    assert_eq!(ring.change(How::Sealed(&seal)).unwrap(), Some(file));
    assert_eq!(closed().by(), By::Sealed);
    right(closed().open(With::Sealed(&unseal)).unwrap());
    // One that was cleared gives nothing, or something else.
    assert!(error(closed().open(With::Sealed(&|_| anyhow::bail!("the TPM was cleared")))).contains("cleared"));
    assert!(error(closed().open(With::Sealed(&|_| Ok(Zeroizing::new(vec![7; 32]))))).contains("does not open"));
    assert!(closed().open(With::Sealed(&|_| Ok(Zeroizing::new(vec![7; 3])))).is_err());
    right(closed().open(With::Secret(&p)).unwrap());

    assert_eq!(ring.change(How::Passphrase(&phrase("a long passphrase"), CHEAP)).unwrap(), None);
    right(closed().open(With::Secret(&phrase("a long passphrase"))).unwrap());
    assert!(ring.change(How::Passphrase(&p, CHEAP)).is_err(), "the paper as a passphrase");
}

#[test]
fn what_cannot_be_read_is_never_written_over() {
    let f = Folder::new();
    let (node, drive) = (f.sub("node"), f.sub("drive"));
    let (c, _) = paper();
    let how = || How::Passphrase(Box::leak(Box::new(phrase("a long passphrase"))), CHEAP);
    let mut ring = Ring::create(&node, how(), &c, 1).unwrap();
    assert!(error(Ring::create(&node, how(), &c, 1)).contains("already has"));
    let list = drive.join("keys.json");
    for (text, why) in [("{", "damaged"), ("", "damaged"), (r#"{"format":2,"turn":1,"keys":[]}"#, "later version"), (r#"{"format":1,"turn":1,"keys":[],"more":1}"#, "damaged")] {
        std::fs::write(&list, text).unwrap();
        assert!(error(ring.prepare("d", Place::Folder(&drive))).contains(why), "{text}");
        assert_eq!(std::fs::read_to_string(&list).unwrap(), text);
    }
    assert!(ring.new_disk("d").is_err());
    // A drive that is not there is not one without keys.
    assert!(ring.prepare("d", Place::Folder(&f.0.join("absent"))).is_err());
    std::fs::remove_file(&list).unwrap();
    ring.prepare("d", Place::Folder(&drive)).unwrap();
    let before = ring.new_disk("d").unwrap();
    // Somebody deletes it: it is put back, and is the same.
    std::fs::remove_file(&list).unwrap();
    ring.prepare("d", Place::Folder(&drive)).unwrap();
    assert!(Place::Folder(&drive).read().unwrap().unwrap().has(before.1.by()));
    assert_eq!(*ring.disk(&before.1).unwrap().reveal(), *before.0.reveal());

    let text = std::fs::read_to_string(node.join("node.json")).unwrap();
    std::fs::write(node.join("node.json"), text.replacen("\"format\": 1", "\"format\": 2", 1)).unwrap();
    assert!(error(look(&node).map(|_| ())).contains("later version"));
    assert!(error(Ring::create(&node, how(), &c, 1)).contains("later version"));
}

#[test]
fn a_cut_while_a_volume_is_written_leaves_the_list_of_before() {
    let f = Folder::new();
    let (node, volume) = (f.sub("node"), f.volume("keys"));
    let (c, _) = paper();
    let mut ring = Ring::create(&node, How::Passphrase(&phrase("a long passphrase"), CHEAP), &c, 1).unwrap();
    let open = File::options().read(true).write(true).open(&volume).unwrap();
    let at = Place::Volume(&open);
    assert!(at.read().unwrap().is_none());
    let mut before = std::fs::read(&volume).unwrap();
    for name in ["one", "two", "three", "four"] {
        let known = at.read().unwrap();
        ring.prepare(name, at).unwrap();
        let after = std::fs::read(&volume).unwrap();
        let mut changed: Vec<usize> = (0..after.len()).filter(|i| after[*i] != before[*i]).map(|i| i / 512).collect();
        changed.dedup();
        assert!(known.is_none() || changed[0] >> 11 == changed[changed.len() - 1] >> 11, "it touched both copies");
        // Cut after each sector.
        for cut in changed[..changed.len() - 1].iter().map(|s| (s + 1) * 512) {
            let mut torn = before.clone();
            torn[..cut].copy_from_slice(&after[..cut]);
            std::fs::write(&volume, &torn).unwrap();
            let now = at.read();
            assert!(match (&known, &now) {
                (Some(k), Ok(Some(n))) => k == n,
                // The first time nothing uses it yet: either it is there whole, or it can be made again.
                (None, Ok(None)) => cut < 1 << 20,
                (None, Ok(Some(n))) => n.has(ring.new_disk("one").unwrap().1.by()),
                _ => false,
            }, "{name} cut at {cut}: {now:?}");
        }
        std::fs::write(&volume, &after).unwrap();
        before = after;
    }
    // A later version in one of the two copies.
    let mut b = before.clone();
    let text = br#"{"format":2}"#;
    let slot = if ring_turn(&before[..1 << 20]) > ring_turn(&before[1 << 20..2 << 20]) { 1 << 20 } else { 0 };
    b[slot..slot + (1 << 20)].fill(0);
    b[slot..slot + text.len()].copy_from_slice(text);
    std::fs::write(&volume, b).unwrap();
    assert!(error(at.read()).contains("later version"));
}

fn ring_turn(slot: &[u8]) -> u64 {
    let end = slot.iter().position(|b| *b == 0).unwrap();
    serde_json::from_slice::<serde_json::Value>(&slot[..end]).unwrap()["turn"].as_u64().unwrap()
}

#[test]
fn the_header_of_a_disk_is_not_believed() {
    let f = Folder::new();
    let disk = f.0.join("d.qcow2");
    let mine: Tag = serde_json::from_str(r#"{"format":1,"by":"aa","key":"bb"}"#).unwrap();
    image(&disk, true, &[]);
    assert_eq!(tag::read(&disk).unwrap(), tag::Head { luks: true, tag: None });
    tag::write(&disk, &mine).unwrap();
    assert_eq!(tag::read(&disk).unwrap().tag, Some(mine.clone()));
    assert!(error(tag::write(&disk, &mine)).contains("already has"));
    image(&disk, false, &[]);
    assert!(error(tag::write(&disk, &mine)).contains("not encrypted"));

    let ext = |kind: u32, len: u32, data: &[u8]| [&kind.to_be_bytes()[..], &len.to_be_bytes(), data].concat();
    let kind = 0x4f78_486b;
    for (what, extra) in [
        ("longer than the file", ext(1, u32::MAX, &[])),
        ("ours, longer than any", ext(kind, 5000, &[b' '; 5000])),
        ("ours, not text", ext(kind, 8, b"\0\xff\0\xff\0\xff\0\xff")),
        ("ours, of something else", ext(kind, 8, br#"{"a":1} "#)),
        ("ours, twice", [ext(kind, 8, b"{}      "), ext(kind, 8, b"{}      ")].concat()),
        ("without an end", ext(1, 0, &[]).repeat(8178)),
    ] {
        image(&disk, true, &extra);
        assert!(tag::read(&disk).is_err(), "{what}");
        assert!(tag::write(&disk, &mine).is_err(), "{what}");
    }
    image(&disk, true, &ext(kind, 12, br#"{"format":2}    "#));
    assert!(error(tag::read(&disk)).contains("later version"));
    for text in ["", "QFI", "something else"] {
        std::fs::write(&disk, text).unwrap();
        assert!(tag::read(&disk).is_err());
    }
}

/// With the real program, which has to be there.
#[cfg(target_os = "linux")]
#[test]
fn qemu_opens_the_disk_and_keeps_what_it_says() {
    use std::io::Write;
    use std::process::Stdio;
    let f = Folder::new();
    let (node, drive, disk) = (f.sub("node"), f.sub("drive"), f.0.join("d.qcow2"));
    let (c, _) = paper();
    let mut ring = Ring::create(&node, How::Passphrase(&phrase("a long passphrase"), CHEAP), &c, 1).unwrap();
    ring.prepare("d", Place::Folder(&drive)).unwrap();
    let (key, tag) = ring.new_disk("d").unwrap();
    let img = |key: &str, args: &[&str]| {
        let mut p = Command::new("qemu-img").args(&args[..1]).args(["--object", "secret,id=k,file=/dev/stdin"]).args(&args[1..]).stdin(Stdio::piped()).stderr(Stdio::piped()).stdout(Stdio::null()).spawn().unwrap();
        p.stdin.take().unwrap().write_all(key.as_bytes()).unwrap();
        let out = p.wait_with_output().unwrap();
        (out.status.success(), String::from_utf8_lossy(&out.stderr).into_owned())
    };
    let path = disk.to_str().unwrap();
    let opts = format!("driver=qcow2,file.filename={path},encrypt.key-secret=k");
    let make = img(&key.reveal(), &["create", "-q", "-f", "qcow2", "-o", "encrypt.format=luks,encrypt.key-secret=k,encrypt.iter-time=10", path, "64M"]);
    assert!(make.0, "{}", make.1);
    tag::write(&disk, &tag).unwrap();
    for args in [
        &["check", "--image-opts", &opts][..],
        &["resize", "--image-opts", &opts, "128M"],
        &["snapshot", "--image-opts", "-c", "one", &opts],
        &["snapshot", "--image-opts", "-a", "one", &opts],
        &["snapshot", "--image-opts", "-d", "one", &opts],
        &["bitmap", "--image-opts", "--add", &opts, "b"],
        &["check", "-r", "all", "--image-opts", &opts],
    ] {
        let did = img(&key.reveal(), args);
        assert!(did.0, "{args:?}: {}", did.1);
        assert_eq!(tag::read(&disk).unwrap(), tag::Head { luks: true, tag: Some(tag.clone()) }, "{args:?}");
        assert!(!img(&"0".repeat(64), args).0, "{args:?} with another key");
    }
    let found = ring.disk(&tag::read(&disk).unwrap().tag.unwrap()).unwrap();
    assert!(img(&found.reveal(), &["check", "--image-opts", &opts]).0);
}
