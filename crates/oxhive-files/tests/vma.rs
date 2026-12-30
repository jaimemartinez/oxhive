//! Backups of Proxmox VE, whole and damaged.

mod make;

use make::{sealed, vma};
use oxhive_files::vma::{Head, Piece, md5, read};
use std::io::Write;

struct Got {
    head: Option<Head>,
    disks: Vec<Vec<u8>>,
}

fn open(b: &[u8]) -> (Got, Result<bool, String>) {
    let mut got = Got { head: None, disks: vec![] };
    let end = read(b, &mut |p| {
        match p {
            Piece::Head(h) => {
                got.disks = h.disks.iter().map(|d| vec![0; d.size.min(1 << 24) as usize]).collect();
                got.head = Some(h.clone());
            }
            Piece::Data(n, at, data) => {
                let size = got.head.as_ref().unwrap().disks[n].size;
                assert!(at + data.len() as u64 <= size && at.is_multiple_of(65536), "beyond the end");
                if size <= 1 << 24 {
                    got.disks[n][at as usize..][..data.len()].copy_from_slice(data);
                }
            }
        }
        Ok(())
    });
    (got, end.map_err(|e| format!("{e:#}")))
}

fn sample() -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    let mut a = vec![0; 5 << 20];
    a[..9000].fill(1);
    a[70_000..70_001].fill(2);
    a[4 << 20..(4 << 20) + 200_000].fill(3);
    // Its end is not that of a cluster, nor that of a block.
    let mut b = vec![0; 540_672 + 512];
    b[540_672..].fill(4);
    let v = vma("name: web\nscsi0: x\n", &[("drive-scsi0", &a), ("vmstate", &[9; 5000]), ("drive-efidisk0", &b)]);
    (v, a, b)
}

fn gzip(b: &[u8]) -> Vec<u8> {
    let mut z = flate2::write::GzEncoder::new(vec![], flate2::Compression::fast());
    z.write_all(b).unwrap();
    z.finish().unwrap()
}

#[test]
fn sums_as_the_rfc_says() {
    for (text, sum) in [
        ("", "d41d8cd98f00b204e9800998ecf8427e"),
        ("abc", "900150983cd24fb0d6963f7d28e17f72"),
        ("12345678901234567890123456789012345678901234567890123456789012345678901234567890", "57edf4a22be3c955ac49da2e2107b67a"),
    ] {
        assert_eq!(md5(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect::<String>(), sum);
    }
}

#[test]
fn reads_a_whole_one() {
    let (v, a, b) = sample();
    let plain = ruzstd::encoding::compress_to_vec(&v[..], ruzstd::encoding::CompressionLevel::Fastest);
    for (what, bytes, sum) in [("plain", v.clone(), Some(false)), ("gzip", gzip(&v), Some(true)), ("zstd", plain, None)] {
        let (got, end) = open(&bytes);
        let checked = end.unwrap_or_else(|e| panic!("{what}: {e}"));
        assert!(sum.is_none_or(|s| s == checked), "{what}");
        let head = got.head.unwrap();
        assert_eq!((head.config.as_str(), head.memory), ("name: web\nscsi0: x\n", true));
        assert_eq!(head.disks.iter().map(|d| (d.name.as_str(), d.size)).collect::<Vec<_>>(), [("drive-scsi0", a.len() as u64), ("drive-efidisk0", b.len() as u64)]);
        assert!(got.disks[0] == a && got.disks[1] == b, "{what}");
    }
}

#[test]
fn checks_the_sum_that_zstd_brings() {
    let (v, ..) = sample();
    // One frame of blocks as they are, with the sum that the format asks for: the low half of XXH64.
    let mut z = vec![0x28, 0xb5, 0x2f, 0xfd, 0x04, 0x38];
    let mut parts = v.chunks(100_000).peekable();
    while let Some(p) = parts.next() {
        z.extend(&((p.len() as u32) << 3 | u32::from(parts.peek().is_none())).to_le_bytes()[..3]);
        z.extend(p);
    }
    let sum = { use std::hash::Hasher; let mut h = twox_hash::XxHash64::with_seed(0); h.write(&v); h.finish() as u32 };
    z.extend(sum.to_le_bytes());
    assert_eq!(open(&z).1, Ok(true));
    // A byte of a disk, which the format itself cannot notice.
    let n = z.len() - 1000;
    z[n] ^= 1;
    assert!(open(&z).1.unwrap_err().contains("sum does not match"));
    let mut plain = v;
    let n = plain.len() - 1000;
    plain[n] ^= 1;
    assert_eq!(open(&plain).1, Ok(false));
}

#[test]
fn says_what_it_does_not_read() {
    let mut tar = vec![0; 1024];
    tar[257..262].copy_from_slice(b"ustar");
    for (b, why) in [(&b""[..], "empty"), (b"VM", "empty"), (b"QFI\xfb and more of it", "not a backup"), (b"\x89LZO\0\r\n\x1a\n", "ZSTD, GZIP"), (&tar, "container"), (b"VMA\0\0\0\0\x01", "incomplete")] {
        let e = open(b).1.unwrap_err();
        assert!(e.contains(why), "{e}");
    }
}

#[test]
fn opens_to_no_more_than_its_disks_need() {
    let (v, ..) = sample();
    let whole = u32::from_be_bytes(v[56..60].try_into().unwrap()) as usize;
    // A piece with nothing in it, which some program could leave at the end.
    let mut e = v[whole..whole + 512].to_vec();
    e[6..8].fill(0);
    e[40..].fill(0);
    let empty = sealed(e, 24);
    assert!(open(&[v.clone(), empty.clone()].concat()).1.is_ok());
    let e = open(&gzip(&[v, empty.repeat(100_000)].concat())).1.unwrap_err();
    assert!(e.contains("more pieces than its disks need"), "{e}");
}

#[test]
fn zstd_does_not_look_further_back_than_it_may() {
    // Three bytes, in a piece that says how much has to be kept: 128 and 256 MiB.
    let e = |window: u8| open(&[0x28, 0xb5, 0x2f, 0xfd, 0, window, 0x19, 0, 0, b'V', b'M', b'A']).1.unwrap_err();
    assert!(e(17 << 3).contains("not a backup"), "{}", e(17 << 3));
    assert!(e(18 << 3).contains("damaged"), "{}", e(18 << 3));
}

#[test]
fn refuses_what_does_not_add_up() {
    let (v, ..) = sample();
    let whole = u32::from_be_bytes(v[56..60].try_into().unwrap()) as usize;
    let head = |at: usize, b: &[u8]| {
        let mut h = v[..whole].to_vec();
        h[at..at + b.len()].copy_from_slice(b);
        [sealed(h, 32), v[whole..].to_vec()].concat()
    };
    let piece = |at: usize, b: &[u8]| {
        let mut e = v[whole..whole + 512].to_vec();
        e[at..at + b.len()].copy_from_slice(b);
        [v[..whole].to_vec(), sealed(e, 24), v[whole + 512..].to_vec()].concat()
    };
    let mut unsealed = v.clone();
    unsealed[100] = 1;
    let mut last = v.clone();
    last[whole + 100] ^= 1;
    for (what, b, why) in [
        ("version", head(4, &[0, 0, 0, 2]), "version"),
        ("a header without end", head(56, &[0xff; 4]), "header is damaged"),
        ("texts outside", head(48, &[0x7f; 4]), "header is damaged"),
        ("a name outside", head(4096 + 32, &[0x7f; 4]), "names"),
        ("no definition", head(3068, &[0x7f; 4]), "definition"),
        ("a disk of nothing", head(4096 + 32 + 8, &[0; 8]), "size of drive-scsi0"),
        ("a disk of everything", head(4096 + 32 + 8, &[0xff; 8]), "size of drive-scsi0"),
        ("a disk that grew", head(4096 + 32 + 8, &(6u64 << 20).to_be_bytes()), "incomplete"),
        ("a disk that shrank", head(4096 + 32 + 8, &(1u64 << 20).to_be_bytes()), "beyond"),
        ("without its sum", unsealed, "sum does not match"),
        ("a piece without its sum", last, "piece of the backup is damaged"),
        ("of another backup", piece(8, &[0]), "piece of the backup is damaged"),
        ("of no disk", piece(43, &[0]), "of no disk"),
        ("of a disk that is not there", piece(43, &[77]), "does not have"),
        ("beyond the end", piece(44, &[0xff; 4]), "beyond"),
        ("blocks that do not add up", piece(6, &[0, 1]), "add up"),
        ("the same twice", [&v[..], &v[whole..]].concat(), "twice"),
        ("more after the end", [&v[..], &[0; 100]].concat(), "incomplete"),
    ] {
        let e = open(&b).1.expect_err(what);
        assert!(e.contains(why), "{what}: {e}");
    }
}

/// Never a whole one from half a file, and never a panic nor something outside of its disk.
#[test]
fn stands_random_damage() {
    let data = |n: usize| (0..n).map(|i| (i / 4096 % 3) as u8).collect::<Vec<u8>>();
    let v = vma("name: x\n", &[("drive-scsi0", &data(9 << 16)), ("drive-virtio1", &data(300_000))]);
    let whole = u32::from_be_bytes(v[56..60].try_into().unwrap()) as usize;
    assert!(open(&v).1.is_ok());
    for (kind, all) in [("plain", v.clone()), ("gzip", gzip(&v))] {
        for n in (0..all.len()).step_by(all.len() / 400 + 1) {
            assert!(open(&all[..n]).1.is_err(), "{kind} cut at {n}");
        }
    }
    let zstd = ruzstd::encoding::compress_to_vec(&v[..], ruzstd::encoding::CompressionLevel::Fastest);
    let zipped = gzip(&v);
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut dice = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n as u64) as usize
    };
    for turn in 0..6000 {
        let mut b = match turn % 4 { 0 => zstd.clone(), 1 => zipped.clone(), _ => v.clone() };
        // Half of the time where the format is, and with its sums made again so that it is read further.
        let deep = turn % 4 == 3;
        for _ in 0..1 + dice(4) {
            let at = match (deep, dice(3)) {
                (true, 0) => whole + dice(512),
                (true, 1) => 2044 + dice(8) * 4 + dice(4),
                (true, _) => [4 + dice(4), 48 + dice(12), 4096 + dice(128), 12288 + dice(whole - 12288)][dice(4)],
                _ => dice(b.len()),
            };
            b[at] = dice(256) as u8;
        }
        if deep {
            b = [sealed(b[..whole].to_vec(), 32), sealed(b[whole..whole + 512].to_vec(), 24), b[whole + 512..].to_vec()].concat();
        }
        let _ = open(&b);
    }
}
