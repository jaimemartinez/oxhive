use super::*;
use crate::qemu::Tools;
use std::path::PathBuf;
use std::process::Command;

struct Folder(PathBuf, PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Folder {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("oxhive-ends-{}", crate::auth::random_hex(6).unwrap()));
        std::fs::create_dir(&dir).unwrap();
        Self(dir, Tools::find(None).unwrap().img)
    }

    fn path(&self, name: &str) -> String {
        self.0.join(name).to_str().unwrap().into()
    }

    /// Whether it went well.
    fn tries(&self, args: &[&str]) -> bool {
        Command::new(&self.1).args(args).output().unwrap().status.success()
    }

    fn img(&self, args: &[&str]) {
        let out = Command::new(&self.1).args(args).output().unwrap();
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
    }

    fn write(&self, kind: &str, name: &str, what: &str) {
        let io = self.1.with_file_name(format!("qemu-io{}", std::env::consts::EXE_SUFFIX));
        let out = Command::new(io).args(["-f", kind, "-c", &format!("write -q {what}"), &self.path(name)]).output().unwrap();
        assert!(out.status.success() && out.stdout.is_empty(), "{what}: {out:?}");
    }

    fn end(&self, name: &str) -> anyhow::Result<End> {
        let part = Part::whole(self.0.join(name).as_path())?;
        look(&part, part.driver(true, false)?, &|| false)
    }

    /// The bytes of tables that it read, however it ended.
    fn work(&self, name: &str) -> u64 {
        let part = Part::whole(self.0.join(name).as_path()).unwrap();
        part.driver(true, false).map_or(0, |d| look_up_to(&part, d, &|| false, MAX_WORK).1)
    }

    /// What there would be in a machine made from it, or nothing if QEMU refuses it.
    fn inside(&self, kind: &str, name: &str) -> Option<Vec<u8>> {
        let out = self.path("out");
        let _ = std::fs::remove_file(&out);
        self.tries(&["convert", "-f", kind, "-O", "raw", &self.path(name), &out]).then(|| std::fs::read(out).unwrap())
    }
}

/// Every way in which these programs keep the same disk.
const WAYS: &[(&str, &[&str])] = &[
    ("qcow2", &[]),
    ("qcow2", &["-c"]),
    ("qcow2", &["-o", "compat=0.10"]),
    ("qcow2", &["-o", "cluster_size=512"]),
    ("qcow2", &["-o", "cluster_size=2M"]),
    ("qcow2", &["-o", "extended_l2=on"]),
    ("qcow2", &["-o", "preallocation=metadata"]),
    ("qcow2", &["-c", "-o", "compression_type=zstd"]),
    ("vmdk", &[]),
    ("vmdk", &["-o", "subformat=streamOptimized"]),
    ("vdi", &[]),
    ("vdi", &["-o", "static=on"]),
    ("vpc", &["-o", "force_size=on"]),
    ("vpc", &["-o", "subformat=fixed,force_size=on"]),
    ("vhdx", &["-o", "block_size=1M"]),
    ("vhdx", &["-o", "subformat=fixed,block_size=1M"]),
];

/// It is not all of the same, so that a lost piece is noticed.
fn sample(len: usize) -> Vec<u8> {
    let mut disk = vec![0; len];
    let mut n = 0x9e37_79b9_u32;
    for (i, c) in disk.chunks_mut(4096).enumerate() {
        // Some of it is empty, and the end is not.
        if !(300..900).contains(&i) {
            for b in c.iter_mut().step_by(3) {
                n = n.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                *b = (n >> 24) as u8;
            }
        }
    }
    disk
}

#[test]
fn whatever_is_cut_is_noticed_and_nothing_else() {
    let f = Folder::new();
    let mut unnoticed_by_qemu = 0;
    // One ends where the pieces do, and the other in the middle of one: there the rest of the last piece is of nobody.
    for (extra, (kind, options)) in [0, 5 * 512].iter().flat_map(|e| WAYS.iter().map(move |w| (*e, *w))) {
        let disk = sample((9 << 20) + extra);
        std::fs::write(f.path("raw"), &disk).unwrap();
        let what = format!("{kind} {options:?} and {extra}");
        let _ = std::fs::remove_file(f.path("whole"));
        f.img(&[&["convert", "-f", "raw", "-O", kind], options, &[f.path("raw").as_str(), f.path("whole").as_str()]].concat());
        assert_eq!(f.end("whole").unwrap(), End::Whole, "{what}");
        assert!(f.inside(kind, "whole").unwrap().starts_with(&disk), "{what}");
        let file = std::fs::read(f.path("whole")).unwrap();
        let len = file.len();
        // The header, the tables, the middle, the last piece, and the last byte.
        let mut cuts = vec![1, 3, 9, 71, 100, 511, 512, 600, 1024, 4096, 65536, 66000, 131_072, 196_608, 196_700, 262_144, 327_680, 1 << 20, (1 << 20) + 7, 2 << 20, 3 << 20, len / 3, len / 2, len / 2 + 13, len * 9 / 10,
            len - (1 << 20), len - 70_000, len - 65_536, len - 4096, len - 1536, len - 1024, len - 513, len - 512, len - 511, len - 2, len - 1];
        cuts.extend((1..24).map(|i| len / 24 * i + i));
        for cut in cuts.into_iter().filter(|c| *c < len) {
            std::fs::write(f.path("cut"), &file[..cut]).unwrap();
            let seen = f.end("cut");
            match (&seen, f.inside(kind, "cut")) {
                // With its name it is not even taken for one of these, or it is refused with a reason.
                (Err(_), _) => {}
                (Ok(End::Short(s)), now) => {
                    assert!(s.missing.is_none_or(|(n, of)| n > 0 && of <= len as u64 && n == of - cut as u64), "{what} cut at {cut} of {len}: {s:?}");
                    unnoticed_by_qemu += now.is_some_and(|n| !n.starts_with(&disk)) as u32;
                }
                (Ok(End::Unknown), _) => assert!(cut < 512 || kind == "vpc" && options[1].contains("fixed"), "{what} cut at {cut} of {len}"),
                // That is only for tables of more than 8 GiB. Of a small image it would be a cut that nobody was told about.
                (Ok(End::Beyond), _) => panic!("{what} cut at {cut} of {len}: it was not looked at whole"),
                // All of the disk is there. The disk ends in the middle of a piece of 2 MiB, and the other half, which is 1 MiB, is of nobody.
                (Ok(End::Whole), now) => assert!(now.is_some_and(|n| n.starts_with(&disk)) && len - cut <= 1 << 20, "{what} cut at {cut} of {len} passes for whole"),
            }
        }
        // One byte is enough, and it is said how much it is, or that it is not known.
        std::fs::write(f.path("cut"), &file[..len - 1]).unwrap();
        println!("{what}: {:?}", f.end("cut"));
        let fixed = options.iter().any(|o| o.contains("subformat=fixed,force"));
        // As above, it was of nobody if the disk is still there to its last byte. It depends on the version of QEMU too: 10.2 fills the last sector
        // of a VMDK made in one go with zeros, and 8.2 ends it where its last piece does.
        let nobody = f.inside(kind, "cut").is_some_and(|n| n.starts_with(&disk));
        assert!(fixed || nobody || matches!(f.end("cut"), Ok(End::Short(_))), "{what}: one byte: {:?}", f.end("cut"));
    }
    // This is what it is for.
    println!("{unnoticed_by_qemu} cuts that QEMU takes for good, with zeros where there was something");
    assert!(unnoticed_by_qemu > 100);
}

#[test]
fn images_with_only_a_part_written_are_whole() {
    let f = Folder::new();
    for (kind, options) in WAYS.iter().filter(|(_, o)| !o.contains(&"-c") && !o.iter().any(|x| x.contains("stream"))) {
        for (n, disk) in ["1G", "67109376", "100000256"].iter().enumerate() {
            let name = "part";
            let _ = std::fs::remove_file(f.path(name));
            f.img(&[&["create", "-q", "-f", kind], *options, &[f.path(name).as_str(), *disk]].concat());
            let what = format!("{kind} {options:?} {disk}");
            assert_eq!(f.end(name).unwrap(), End::Whole, "{what}, empty");
            for w in ["-P 1 0 512", "-P 2 5M 1k", "-P 3 7340544 4k", "-P 4 33M 70k"] {
                f.write(kind, name, w);
                assert_eq!(f.end(name).unwrap(), End::Whole, "{what}, after {w}");
            }
            if n > 0 {
                let end: u64 = disk.parse().unwrap();
                f.write(kind, name, &format!("-P 5 {} 512", end - 512));
                assert_eq!(f.end(name).unwrap(), End::Whole, "{what}, after its last sector");
            }
            if *kind == "qcow2" {
                f.write(kind, name, "-z -u 5M 1M");
                f.img(&["snapshot", "-c", "s", &f.path(name)]);
                f.write(kind, name, "-P 6 0 2M");
                assert_eq!(f.end(name).unwrap(), End::Whole, "{what}, with a snapshot");
            }
        }
    }
}

#[test]
fn a_raw_image_is_as_long_as_its_partitions_say() {
    let f = Folder::new();
    let end = |b: &[u8]| {
        std::fs::write(f.path("a.raw"), b).unwrap();
        f.end("a.raw").unwrap()
    };
    let short = |n, of| End::Short(Short { missing: Some((n, of)), tail: false });
    // Nothing is known of one without partitions, but that it has whole sectors.
    assert_eq!(end(&[7; 4096]), End::Unknown);
    assert_eq!(end(&[7; 4095]), short(1, 4096));
    assert_eq!(end(&[7; 100]), short(412, 512));

    let mut disk = vec![0; 1 << 20];
    disk[446..462].copy_from_slice(&[0x80, 0, 0, 0, 0x83, 0, 0, 0, 8, 0, 0, 0, 0xf8, 7, 0, 0]);
    disk[510..512].copy_from_slice(&[0x55, 0xaa]);
    assert_eq!(end(&disk), End::Unknown, "the partition ends where the disk does");
    assert_eq!(end(&disk[..disk.len() - 1]), short(1, 1 << 20));
    assert_eq!(end(&disk[..1 << 19]), short(1 << 19, 1 << 20));
    // The first sector of a volume without partitions is not a table.
    let mut volume = disk.clone();
    volume[446..510].fill(b'a');
    assert_eq!(end(&volume[..1 << 19]), End::Unknown);

    for sector in [512, 4096] {
        let mut disk = vec![0; 1 << 20];
        disk[446 + 4] = 0xee;
        disk[446 + 8] = 1;
        disk[446 + 12..462].fill(0xff);
        disk[510..512].copy_from_slice(&[0x55, 0xaa]);
        disk[sector..sector + 8].copy_from_slice(b"EFI PART");
        disk[sector + 32..sector + 40].copy_from_slice(&((1u64 << 20) / sector as u64 - 1).to_le_bytes());
        assert_eq!(end(&disk), End::Unknown);
        assert_eq!(end(&disk[..disk.len() - 1]), short(1, 1 << 20));
        assert_eq!(end(&disk[..70_000]), short((1 << 20) - 70_000, 1 << 20));
        // One that was made larger, and whose table does not know.
        disk.resize(2 << 20, 0);
        assert_eq!(end(&disk), End::Unknown);
    }
}

#[test]
fn a_hostile_image_neither_hangs_nor_breaks_it() {
    let f = Folder::new();
    std::fs::write(f.path("raw"), sample(3 << 20)).unwrap();
    for (kind, options) in WAYS {
        let _ = std::fs::remove_file(f.path("good"));
        f.img(&[&["convert", "-f", "raw", "-O", kind], *options, &[f.path("raw").as_str(), f.path("good").as_str()]].concat());
        let file = std::fs::read(f.path("good")).unwrap();
        let len = file.len();
        let places = (0..512).chain(65536..65600).chain(196_608..196_700).chain(1 << 20..(1 << 20) + 64).chain((2 << 20..(2 << 20) + 256).step_by(3)).chain(len.saturating_sub(1536)..len);
        // Those with large tables take longer to read, and their entries are all alike.
        let places = places.filter(|p| *p < len && (*p < 512 || len < 8 << 20 || p.is_multiple_of(7)));
        // By what is read and not by the clock, which depends on what else the computer does. No table is read twice, but some formats
        // let two of them be one over the other.
        let (most, mut worst) = (6 * len as u64 + 8192, 0);
        let mut bad = File::options().write(true).open(f.path("good")).unwrap();
        for p in places {
            for v in [0, 0x7f, 0xff, file[p]] {
                bad.seek(SeekFrom::Start(p as u64)).unwrap();
                std::io::Write::write_all(&mut bad, &[v]).unwrap();
                if v != file[p] {
                    worst = worst.max(f.work("good"));
                }
            }
        }
        assert_eq!(f.end("good").unwrap(), End::Whole);
        assert!(worst <= most, "{kind} {options:?}: {worst} of a file of {len}");
    }
}

/// Each table where the one before has not ended yet, which is the most that a small file can ask for.
#[test]
fn a_hostile_image_has_a_limit_of_work_and_can_be_cancelled() {
    let f = Folder::new();
    const LEN: usize = 4 << 20;
    let mut b = vec![0; LEN];
    b[..4].copy_from_slice(b"KDMV");
    // The directory goes from sector 1 to 64, and all the tables after it. They have nothing, so nothing is missing.
    const FIRST: usize = 66;
    let many = (LEN / 512 - 4 - FIRST) as u64;
    for (at, v) in [(12, many * 512 * 128), (20, 128), (56, 1)] {
        b[at..at + 8].copy_from_slice(&u64::to_le_bytes(v));
    }
    b[44..48].copy_from_slice(&512u32.to_le_bytes());
    for n in 0..many as usize {
        b[512 + n * 4..][..4].copy_from_slice(&((n + FIRST) as u32).to_le_bytes());
    }
    std::fs::write(f.path("a.vmdk"), &b).unwrap();
    let part = Part::whole(f.0.join("a.vmdk").as_path()).unwrap();
    assert_eq!(part.driver(false, false).unwrap(), "vmdk");
    let (end, work) = look_up_to(&part, "vmdk", &|| false, MAX_WORK);
    assert_eq!(end.unwrap(), End::Whole);
    assert!(work > 3 * LEN as u64 && work < 5 * LEN as u64, "{work}");
    let (end, read) = look_up_to(&part, "vmdk", &|| false, 1 << 20);
    assert!(end.unwrap() == End::Beyond && read <= 1 << 20, "{read}");
    assert!(End::Beyond.view()["problem"].as_str().unwrap().contains("a cut cannot be ruled out"));
    // What is known to be missing is said all the same.
    std::fs::write(f.path("b.vmdk"), { let mut c = b.clone(); c[4096 * 512..][..4].copy_from_slice(&(LEN as u32).to_le_bytes()); c }).unwrap();
    let (end, _) = look_up_to(&Part::whole(f.0.join("b.vmdk").as_path()).unwrap(), "vmdk", &|| false, 3 * LEN as u64);
    assert!(matches!(end, Ok(End::Short(_))), "{end:?}");

    // Whoever cancels does not wait until it has read everything.
    let asked = std::cell::Cell::new(0);
    let (end, read) = look_up_to(&part, "vmdk", &|| asked.replace(asked.get() + 1) == 100, MAX_WORK);
    assert!(end.unwrap_err().to_string().contains("cancelled") && read < 1 << 20, "{read}");
}

#[test]
fn it_says_how_much_is_missing_and_why() {
    // Before there is enough to look at. A long one is not of this kind.
    assert_eq!(stub(b"QFI\xfb", 4), Some(Short { missing: Some((68, 72)), tail: false }));
    for len in [72, 73, 1 << 30, u64::MAX] {
        assert_eq!(stub(b"QFI\xfb", len), None);
    }
    assert!(stub(b"other", 1).is_none());
    let of = |missing, tail| Short { missing, tail }.to_string();
    assert!(of(Some((3 << 29, 8 << 30)), false).starts_with("the image is cut short: at least 1.5 GiB of 8.0 GiB are missing. The copy or the upload was probably cut."));
    assert!(of(Some((1, 65536)), true).contains("has 1 byte less than it should"));
    assert!(of(None, false).contains("is not known"));
}
