// Own
//! The whole program over disks in memory.

use super::command::Opening;
use super::disk::{Disk, Keep};
use super::out::{Kept, Say};
use super::session::Drives;
use super::start::{Input, run};
use crate::memory::Memory;
use crate::raw::Raw;
use crate::{Error, Result};
use std::sync::Arc;

/// Only `disk` is there.
struct Shelf(Arc<Memory>);

impl Drives for Shelf {
    fn open(&self, how: &Opening, _image_opts: bool, _warn: &mut dyn FnMut(&str)) -> Result<Disk> {
        if how.name.as_deref() != Some("disk") {
            return Err(Error::code(crate::error::code::ENOENT).at("Could not open"));
        }
        Ok(Disk::new(Arc::new(Raw::new(self.0.clone(), !how.read_only)?), Keep::of(how)))
    }
}

struct Ran {
    out: String,
    err: String,
    status: i32,
}

fn with(shelf: &Shelf, words: &[&str], typed: &str) -> Ran {
    let (mut out, mut err) = (vec![], vec![]);
    let say = Say::new(Kept::new(Box::new(&mut out), 4096, false), Box::new(&mut err), "/bin/qemu-io");
    let status = run(words, say, Input { from: Box::new(typed.as_bytes()), terminal: false, came: || true }, shelf);
    Ran { out: String::from_utf8(out).unwrap(), err: String::from_utf8(err).unwrap(), status }
}

fn shelf() -> Shelf {
    Shelf(Arc::new(Memory::from_vec(&vec![0; 1 << 20])))
}

/// The commands over a disk of 1 MiB with zeros. Times and rates, which are on lines of their own, are left out.
fn does(commands: &[&str]) -> (String, String, i32) {
    let mut words = vec!["disk"];
    for command in commands {
        words.extend(["-c", command]);
    }
    let ran = with(&shelf(), &words, "");
    let out = ran.out.lines().filter(|l| !l.contains(" ops; ")).map(|l| format!("{l}\n")).collect();
    (out, ran.err, ran.status)
}

#[test]
fn what_is_written_is_read() {
    let (out, err, status) = does(&["write -P 7 1k 3k", "read -P 7 1k 3k", "read -P 0 0 1k", "read -P 7 0 2k", "length", "read -v 1022 4"]);
    let wanted = "wrote 3072/3072 bytes at offset 1024\nread 3072/3072 bytes at offset 1024\nread 1024/1024 bytes at offset 0\n\
        Pattern verification failed at offset 0, 2048 bytes\nread 2048/2048 bytes at offset 0\n1 MiB\n\
        000003fe:  00 00 07 07  ....\nread 4/4 bytes at offset 1022\n";
    assert_eq!((&*out, &*err, status), (wanted, "", 1));
}

#[test]
fn zeros_discard_map_and_alloc() {
    let (out, err, status) = does(&["write -q 0 64k", "write -qzu 0 4k", "read -qP 0 0 4k", "discard -q 4k 4k", "map", "alloc 1023k 4k", "alloc 2m"]);
    let wanted = "1 MiB (0x100000) bytes     allocated at offset 0 bytes (0x0)\n1024/1024 bytes allocated at offset 1023 KiB\n0/0 bytes allocated at offset 2 MiB\n";
    assert_eq!((&*out, &*err, status), (wanted, "", 0));
}

#[test]
fn past_the_end() {
    let (out, _, status) = does(&["read 1m 1", "writev 0 1m 1", "write -c 1m 512", "discard 1m 512", "write -z 1m 1"]);
    let wanted = "read failed: Input/output error\nwritev failed: Input/output error\nwrite failed: Input/output error\n\
        discard failed: Input/output error\nwrite failed: Input/output error\n";
    assert_eq!((&*out, status), (wanted, 1));
}

#[test]
fn nobody_waits_for_these_and_their_failure_does_not_count() {
    let (out, err, status) = does(&["aio_write -P 9 0 64k", "aio_write 1m 1", "aio_flush", "aio_read -qP 9 0 64k", "read -q 0 1", "aio_discard 0 4k", "aio_read -i 0 0"]);
    let mut lines: Vec<&str> = out.lines().collect();
    lines.sort_unstable();
    // The second one may be told before the first.
    assert_eq!(lines, ["aio_write failed: Input/output error", "discarded  4096/4096 bytes at offset 0", "injecting invalid read request", "wrote 65536/65536 bytes at offset 0"]);
    assert_eq!((&*err, status), ("", 0));
}

#[test]
fn what_is_wrong_is_said_where_it_has_to_be() {
    let (out, err, status) = does(&["nope", "read", "read 0", "read -x 0 1", "help nope", "open disk", "close", "length", "", "zone_open 0 1", "quit", "nope"]);
    assert!(out.starts_with("read [-bCqrv]") && out.ends_with("command nope not found\n"), "{out}");
    let wanted = "command \"nope\" not found\nbad argument count 0 to read, expected at least 2 arguments\nbad argument count 1 to read, expected at least 2 arguments\n\
        read: invalid option -- 'x'\nqemu-io: file open already, try 'help close'\nno file open, try 'help open'\nno file open, try 'help open'\n";
    assert_eq!((&*err, status), (wanted, 1));
}

#[test]
fn a_disk_that_is_only_to_be_read() {
    let ran = with(&shelf(), &["-r", "disk", "-c", "write x", "-c", "write x y", "-c", "length"], "");
    let wanted = "bad argument count 1 to write, expected at least 2 arguments\nqemu-io: Block node is read-only\n";
    assert_eq!((&*ran.out, &*ran.err, ran.status), ("1 MiB\n", wanted, 1));
}

#[test]
fn typed_commands() {
    let ran = with(&shelf(), &["disk"], "length\n\ntruncate 2m\nlength\nq\nlength\n");
    assert_eq!((&*ran.out, &*ran.err, ran.status), ("qemu-io> 1 MiB\nqemu-io> qemu-io> qemu-io> 2 MiB\nqemu-io> ", "", 0));
    let ran = with(&shelf(), &[], "length");
    assert_eq!((&*ran.out, &*ran.err, ran.status), ("qemu-io> qemu-io> ", "no file open, try 'help open'\n", 1));
}

#[test]
fn the_start() {
    let one = |words: &[&str]| with(&shelf(), words, "");
    let ran = one(&["other", "-c", "length"]);
    assert_eq!((&*ran.out, &*ran.err, ran.status), ("", "qemu-io: can't open device other: Could not open: No such file or directory\n", 1));
    assert_eq!(one(&["-t", "x"]).err, "qemu-io: Invalid cache option: x\n");
    assert_eq!(one(&["--image-opts", "-f", "raw"]).err, "qemu-io: --image-opts and -f are mutually exclusive\n");
    let ran = one(&["-x"]);
    assert!(ran.err == "qemu-io: invalid option -- 'x'\n" && ran.out.starts_with("Usage: qemu-io [OPTIONS]") && ran.status == 1);
    assert_eq!((one(&["-h"]).status, one(&["-V"]).status, one(&["a", "b"]).status), (0, 0, 1));
}

/// With the mode that is used if none is said, what was answered is there after a power cut. With `writeback`, after a `flush`.
#[test]
fn what_was_answered_survives_a_power_cut() {
    for (how, last, kept) in [("writethrough", "sleep 0", true), ("writeback", "flush", true), ("directsync", "sleep 0", true)] {
        let shelf = shelf();
        let disk = shelf.open(&Opening { name: Some("disk".into()), cache: crate::file::Cache::parse(how).unwrap(), ..Opening::default() }, false, &mut |_| {}).unwrap();
        disk.write(0, &[5; 4096], false).unwrap();
        if last == "flush" {
            disk.flush().unwrap();
        }
        for seed in 0..8 {
            assert_eq!(shelf.0.cut(seed).to_vec()[..4096] == [5; 4096], kept, "{how}");
        }
    }
}

/// No line makes it panic or stop answering.
#[test]
fn any_line() {
    let words = ["read", "write", "-P", "-z", "-qv", "0", "-1", "9e", "1k", "é", "-é", "aio_write", "truncate", "-m", "x", "map", "alloc", "zrp", "reopen", "-r", "\0", "7e", "-s", "511", "zap", "discard", "help"];
    let mut seed = 1u64;
    let mut text = String::new();
    for _ in 0..3000 {
        for _ in 0..5 {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            text.push_str(words[(seed >> 40) as usize % words.len()]);
            text.push(' ');
        }
        text.push('\n');
    }
    with(&shelf(), &["disk"], &text);
}
