//! Against disks made by Linux: `sudo tests/images.sh FOLDER`, and then these with
//! `OXHIVE_FILES_IMAGES=FOLDER cargo test -p oxhive-files --test images -- --ignored`.
#![cfg(target_os = "linux")]

use serde_json::{Value, json};
use std::fs::File;
use std::io::{BufReader, Read, Write};
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

fn images() -> Vec<(String, Vec<PathBuf>)> {
    let dir = PathBuf::from(std::env::var_os("OXHIVE_FILES_IMAGES").expect("OXHIVE_FILES_IMAGES says where the disks are"));
    let mut names: Vec<String> = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.unwrap().file_name().into_string().ok()?.strip_suffix(".sums").map(str::to_string)).collect();
    names.sort();
    assert!(!names.is_empty());
    names.into_iter().map(|n| {
        let one = dir.join(format!("{n}.img"));
        let disks = if one.exists() { vec![one] } else { (0..2).map(|i| dir.join(format!("{n}.{i}.img"))).collect() };
        (n, disks)
    }).collect()
}

struct Answer {
    json: Vec<Value>,
    data: Vec<u8>,
    /// `None` if it was cut without saying anything.
    end: Option<Result<(), String>>,
    reads: usize,
}

type Spoil<'a> = &'a dyn Fn(u32, u64, &mut [u8]) -> Result<(), &'static str>;

/// Asks the real program, which is confined. `spoil` changes what it reads.
fn ask(disks: &[PathBuf], what: Value, spoil: Spoil) -> Answer {
    let files: Vec<File> = disks.iter().map(|d| File::open(d).unwrap()).collect();
    let mut request = what;
    request["disks"] = json!(files.iter().map(|f| f.metadata().unwrap().len()).collect::<Vec<_>>());
    let mut child = Command::new(env!("CARGO_BIN_EXE_oxhive-files")).arg(request.to_string()).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let (mut to, mut from) = (child.stdin.take().unwrap(), BufReader::new(child.stdout.take().unwrap()));
    let mut a = Answer { json: vec![], data: vec![], end: None, reads: 0 };
    let mut head = [0; 5];
    while from.read_exact(&mut head).is_ok() {
        let mut body = vec![0; u32::from_le_bytes(head[1..].try_into().unwrap()) as usize];
        from.read_exact(&mut body).unwrap();
        match head[0] {
            b'R' => {
                a.reads += 1;
                let (disk, at) = (u32::from_le_bytes(body[..4].try_into().unwrap()), u64::from_le_bytes(body[4..12].try_into().unwrap()));
                let mut b = vec![0; u32::from_le_bytes(body[12..].try_into().unwrap()) as usize];
                files[disk as usize].read_exact_at(&mut b, at).unwrap();
                let sent = match spoil(disk, at, &mut b) {
                    Ok(()) => to.write_all(&[&[0], &b[..]].concat()),
                    Err(why) => to.write_all(&[&[1], &(why.len() as u32).to_le_bytes()[..], why.as_bytes()].concat()),
                };
                if sent.is_err() {
                    break;
                }
            }
            b'J' => a.json.push(serde_json::from_slice(&body).unwrap()),
            b'D' => a.data.extend(body),
            b'E' => a.end = Some(Err(String::from_utf8(body).unwrap())),
            b'Z' => a.end = Some(Ok(())),
            k => panic!("{k}"),
        }
    }
    drop(to);
    let status = child.wait().unwrap();
    assert!(status.success() || a.end.is_none(), "{status}");
    a
}

fn fine(_: u32, _: u64, _: &mut [u8]) -> Result<(), &'static str> {
    Ok(())
}

/// The volume with the files, which is the last one that has any.
fn volume(disks: &[PathBuf]) -> (usize, Value) {
    let a = ask(disks, json!({ "do": "volumes" }), &fine);
    assert_eq!(a.end, Some(Ok(())));
    let all = a.json[0].as_array().unwrap().clone();
    let n = all.iter().rposition(|v| v["problem"].is_null()).unwrap_or_else(|| panic!("{all:?}"));
    (n, all[n].clone())
}

const CHECK: &str = r#"
import hashlib, sys, zipfile
z = zipfile.ZipFile(sys.argv[1]); assert z.testzip() is None
want = {}
for line in open(sys.argv[2], encoding="utf-8"):
    want[line[66:].rstrip("\n").removeprefix("./")] = line[:64]
have = {}
for i in z.infolist():
    if i.is_dir() or i.filename == "_not included.txt": continue
    h = hashlib.sha256()
    with z.open(i) as f:
        while b := f.read(1 << 20): h.update(b)
    have[i.filename] = h.hexdigest()
missing, extra = want.keys() - have.keys(), have.keys() - want.keys()
wrong = [n for n in want if n in have and want[n] != have[n]]
assert not (missing or extra or wrong), (len(want), sorted(missing)[:5], sorted(extra)[:5], sorted(wrong)[:5])
print(len(want), "files", sum(i.file_size for i in z.infolist()) >> 20, "MiB")
"#;

#[test]
#[ignore = "needs the disks of tests/images.sh"]
fn every_file_is_as_linux_reads_it() {
    for (name, disks) in images() {
        let (n, v) = volume(&disks);
        let start = Instant::now();
        let a = ask(&disks, json!({ "do": "zip", "volume": n, "node": null, "only": [] }), &fine);
        assert_eq!(a.end, Some(Ok(())), "{name}");
        let zip = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}.zip"));
        std::fs::write(&zip, &a.data).unwrap();
        let took = start.elapsed();
        let out = Command::new("python3").args(["-I", "-c", CHECK]).arg(&zip).arg(disks[0].with_file_name(format!("{name}.sums"))).output().unwrap();
        std::fs::remove_file(&zip).unwrap();
        assert!(out.status.success(), "{name}: {}", String::from_utf8_lossy(&out.stderr));
        println!("{name}: {} {} {:?}, {} in {took:?}, {} reads", v["kind"], v["place"], v["notes"], String::from_utf8_lossy(&out.stdout).trim(), a.reads);
        assert_eq!(v["notes"].as_array().unwrap().len(), 0, "{name}: {v}");
    }
}

#[test]
#[ignore = "needs the disks of tests/images.sh"]
fn looks_and_reads_one_by_one() {
    for (name, disks) in images() {
        let (n, _) = volume(&disks);
        let list = |node: Value, find: &str| {
            let a = ask(&disks, json!({ "do": "list", "volume": n, "node": node, "find": find }), &fine);
            assert_eq!(a.end, Some(Ok(())), "{name}");
            a.json[0].clone()
        };
        let named = |v: &Value, name: &str| v["items"].as_array().unwrap().iter().find(|i| i["name"] == name).unwrap_or_else(|| panic!("{name}: {v}")).clone();
        let node = |v: &Value| json!(v["node"].as_str().unwrap().parse::<u64>().unwrap());
        let root = list(Value::Null, "");
        let etc = list(node(&named(&root, "etc")), "");
        let passwd = named(&etc, "passwd");
        let a = ask(&disks, json!({ "do": "file", "volume": n, "node": node(&passwd) }), &fine);
        assert_eq!((a.data.as_slice(), a.end), (&b"root:x:0:0\n"[..], Some(Ok(()))), "{name}");
        assert!(passwd["modified"].as_i64().unwrap() > 1_700_000_000, "{passwd}");
        let some = list(node(&named(&root, "many")), "NUMBER 20");
        let total = some["total"].as_u64().unwrap();
        // 20 and 200 to 209, of all that there are.
        assert!(total >= 200 && some["found"].as_u64().unwrap() >= if total > 209 { 11 } else { 2 }, "{name}: {some}");
        if name.starts_with("ext") || name.starts_with("xfs") {
            let names = list(node(&named(&root, "names")), "");
            assert_eq!(named(&names, "short link")["target"], "../etc/passwd");
            assert_eq!(named(&names, "long link")["target"].as_str().unwrap().len(), 201);
        }
        // What is not a file is not read as one.
        let a = ask(&disks, json!({ "do": "file", "volume": n, "node": node(&named(&root, "etc")) }), &fine);
        assert!(matches!(a.end, Some(Err(_))) && a.data.is_empty(), "{name}");
        // A failure of the disk is said, and nothing goes out as if it were the file.
        let large = named(&list(node(&named(&list(node(&named(&etc, "deep")), ""), "er")), ""), "still");
        let large = named(&list(node(&large), ""), "large");
        // The last thing that is read is of the file. A packed one is read in pieces as small as those of the tables, so its size does not say it.
        let large = json!({ "do": "file", "volume": n, "node": node(&large) });
        let whole = ask(&disks, large.clone(), &fine);
        assert_eq!(whole.end, Some(Ok(())), "{name}");
        let left = std::cell::Cell::new(whole.reads);
        let a = ask(&disks, large, &|_, _, _| {
            left.set(left.get().saturating_sub(1));
            if left.get() == 0 { Err("block 7 is damaged") } else { Ok(()) }
        });
        assert!(a.end.as_ref().is_some_and(|e| e.as_ref().is_err_and(|e| e.contains("block 7"))), "{name}: {:?}", a.end);
        assert!(a.data.len() < whole.data.len(), "{name}");
        // Nor is a disk whose beginning cannot be read taken for an empty one.
        if name == "lvm" {
            // This one has another table of partitions at its end, and with it everything is found.
            let look = json!({ "do": "volumes" });
            let a = ask(&disks, look.clone(), &|disk, at, _| if (disk, at) == (0, 0) { Err("block 7 is damaged") } else { Ok(()) });
            assert_eq!((a.end, a.json), (Some(Ok(())), ask(&disks, look, &fine).json), "{name}");
            continue;
        }
        let a = ask(&disks[..1], json!({ "do": "volumes" }), &|_, at, _| if at == 0 { Err("block 7 is damaged") } else { Ok(()) });
        assert!(a.json[0].to_string().contains("block 7"), "{name}: {:?}", a.json);
    }
}

/// Whatever a guest writes, the reader answers something, soon and without breaking.
#[test]
#[ignore = "needs the disks of tests/images.sh"]
fn nothing_that_a_guest_writes_breaks_it() {
    let rounds: u64 = std::env::var("OXHIVE_FILES_ROUNDS").ok().and_then(|r| r.parse().ok()).unwrap_or(40);
    for (name, disks) in images() {
        let (n, _) = volume(&disks);
        let (mut said, mut slowest) = (0, 0.0f64);
        for round in 0..rounds {
            let mut seed = (round + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15);
            let start = Instant::now();
            // Changes some bytes in the small reads, which are the ones that describe.
            let spoil = move |disk: u32, at: u64, b: &mut [u8]| {
                let mut x = seed ^ at.wrapping_mul(0xff51_afd7_ed55_8ccd) ^ u64::from(disk);
                if b.len() <= 65536 {
                    for _ in 0..1 + round % 12 {
                        x ^= x << 13; x ^= x >> 7; x ^= x << 17;
                        let i = (x >> 8) as usize % b.len();
                        // Where there is something: zeros are mostly empty space.
                        if at > 0 && b[i] != 0 { b[i] = x as u8; }
                    }
                }
                Ok(())
            };
            let a = ask(&disks, json!({ "do": "zip", "volume": n, "node": null, "only": [] }), &spoil);
            seed += 1;
            let _ = seed;
            assert!(a.end.is_some(), "{name}: the reader died in round {round}");
            said += u32::from(matches!(a.end, Some(Err(_))));
            slowest = slowest.max(start.elapsed().as_secs_f64());
        }
        assert!(slowest < 60.0, "{name}: {slowest}");
        println!("{name}: {rounds} rounds, {said} refused, the slowest {slowest:.1} s");
    }
}
