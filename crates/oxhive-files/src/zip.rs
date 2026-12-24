//! A folder as a zip file, made while it is sent: nothing is kept, so its size does not matter.
//!
//! The names come from a guest that may be hostile, and whoever opens the file trusts them: none
//! leads outside of the folder, and links are not included.

use crate::fs::{Fs, Kind, Out};
use anyhow::{Result, ensure};
use std::collections::HashSet;

const MOST: u64 = 2_000_000;
const DEEP: usize = 128;

const CRC: [u32; 256] = {
    let (mut t, mut n) = ([0; 256], 0);
    while n < 256 {
        let (mut c, mut k) = (n as u32, 0);
        while k < 8 {
            c = if c & 1 != 0 { 0xedb8_8320 ^ c >> 1 } else { c >> 1 };
            k += 1;
        }
        t[n] = c;
        n += 1;
    }
    t
};

struct Zip<'a> {
    fs: &'a dyn Fs,
    out: Out<'a>,
    at: u64,
    index: Vec<u8>,
    count: u64,
    left_out: Vec<String>,
}

/// A name that can only be one level, in any system.
fn safe(name: &str) -> String {
    let s: String = name.chars().map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { '_' } else { c }).collect();
    if s.trim_matches(['.', ' ']).is_empty() { "_".repeat(s.len().clamp(1, 8)) } else { s }
}

/// Date and time of MS-DOS, which is what a zip file has.
fn dos(t: i64) -> (u16, u16) {
    let t = t.clamp(315_532_800, 4_354_819_198);
    let (days, s) = (t / 86400 + 719_468, t % 86400);
    let era = days / 146_097;
    let doe = days % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let y = yoe + era * 400 + i64::from(m <= 2);
    ((((y - 1980) << 9) | (m << 5) | d) as u16, (((s / 3600) << 11) | ((s / 60 % 60) << 5) | (s % 60 / 2)) as u16)
}

impl Zip<'_> {
    fn put(&mut self, b: &[u8]) -> Result<()> {
        self.at += b.len() as u64;
        (self.out)(b)
    }

    /// `fill` hands over exactly `size` bytes.
    fn entry(&mut self, name: &str, modified: i64, size: u64, fill: &mut dyn FnMut(Out) -> Result<()>) -> Result<()> {
        ensure!(name.len() <= 65535, "a name is too long");
        let (at, (date, time)) = (self.at, dos(modified));
        // Bit 11: the name is UTF-8. Bit 3: the check comes after the contents.
        let common = |b: &mut Vec<u8>, crc: u32| {
            for v in [45, 0x808u16, 0, time, date] {
                b.extend(v.to_le_bytes());
            }
            b.extend(crc.to_le_bytes());
            b.extend([0xff; 8]);
            b.extend((name.len() as u16).to_le_bytes());
        };
        let mut head = b"PK\x03\x04".to_vec();
        common(&mut head, 0);
        head.extend(20u16.to_le_bytes());
        head.extend(name.as_bytes());
        head.extend([1, 0, 16, 0]);
        head.extend([size.to_le_bytes(), size.to_le_bytes()].concat());
        self.put(&head)?;
        let (mut crc, mut sent) = (!0u32, 0);
        fill(&mut |p| {
            crc = p.iter().fold(crc, |c, b| CRC[((c ^ u32::from(*b)) & 255) as usize] ^ c >> 8);
            sent += p.len() as u64;
            self.at += p.len() as u64;
            (self.out)(p)
        })?;
        ensure!(sent == size, "a file is cut short");
        let mut tail = b"PK\x07\x08".to_vec();
        tail.extend((!crc).to_le_bytes());
        tail.extend([size.to_le_bytes(), size.to_le_bytes()].concat());
        self.put(&tail)?;
        self.index.extend(b"PK\x01\x02\x2d\x00");
        common(&mut self.index, !crc);
        self.index.extend(28u16.to_le_bytes());
        // Without comment, disk nor attributes, except that a folder is one.
        self.index.extend([0; 6]);
        self.index.extend(if name.ends_with('/') { [16, 0, 0, 0] } else { [0; 4] });
        self.index.extend([0xff; 4]);
        self.index.extend(name.as_bytes());
        self.index.extend([1, 0, 24, 0]);
        self.index.extend([size.to_le_bytes(), size.to_le_bytes(), at.to_le_bytes()].concat());
        self.count += 1;
        ensure!(self.count <= MOST, "there are more than {MOST} files: choose a smaller folder");
        Ok(())
    }

    fn folder(&mut self, node: u64, path: &str, only: &[u64], above: &mut Vec<u64>) -> Result<()> {
        let mut names = vec![];
        self.fs.list(node, &mut |n| {
            if only.is_empty() || only.contains(&n.node) {
                names.push(n);
            }
            ensure!(names.len() as u64 <= MOST, "there are more than {MOST} files: choose a smaller folder");
            Ok(())
        })?;
        names.sort_by(|a, b| a.name.cmp(&b.name));
        // Those that are equal once made safe, or for a system that ignores capitals.
        let mut used = HashSet::new();
        above.push(node);
        for n in names {
            let mut name = safe(&n.name);
            let mut i = 2;
            while !used.insert(name.to_lowercase()) {
                name = format!("{} ({i})", safe(&n.name));
                i += 1;
            }
            let full = format!("{path}{name}");
            let s = match self.fs.stat(n.node) {
                Ok(s) => s,
                Err(e) => {
                    self.left_out.push(format!("{full}: {e:#}"));
                    continue;
                }
            };
            let fs = self.fs;
            match (s.kind, s.refused) {
                (_, Some(why)) => self.left_out.push(format!("{full}: {why}")),
                (Kind::File, _) => self.entry(&full, s.modified, s.size, &mut |out| fs.read(n.node, out))?,
                (Kind::Folder, _) if above.contains(&n.node) || above.len() >= DEEP => self.left_out.push(format!("{full}: it is inside of itself, or too deep")),
                (Kind::Folder, _) => {
                    let full = format!("{full}/");
                    self.entry(&full, s.modified, 0, &mut |_| Ok(()))?;
                    self.folder(n.node, &full, &[], above)?;
                }
                (Kind::Link, _) => {
                    let to = fs.target(n.node).unwrap_or_else(|_| "?".into());
                    self.left_out.push(format!("{full}: it is a link to {to:?}"));
                }
                (Kind::Other, _) => self.left_out.push(format!("{full}: it is a device, a socket or a pipe")),
            }
        }
        above.pop();
        Ok(())
    }
}

pub fn folder(fs: &dyn Fs, node: u64, only: &[u64], out: Out) -> Result<()> {
    let mut z = Zip { fs, out, at: 0, index: vec![], count: 0, left_out: vec![] };
    z.folder(node, "", only, &mut vec![])?;
    if !z.left_out.is_empty() {
        let text = format!("These were not included:\n\n{}\n", z.left_out.join("\n"));
        z.entry("_not included.txt", 0, text.len() as u64, &mut |out| out(text.as_bytes()))?;
    }
    let (start, count, index) = (z.at, z.count, std::mem::take(&mut z.index));
    z.put(&index)?;
    let end = z.at;
    let mut b = b"PK\x06\x06".to_vec();
    b.extend(44u64.to_le_bytes());
    b.extend([45, 0, 45, 0]);
    b.extend([0; 8]);
    for v in [count, count, end - start, start] {
        b.extend(v.to_le_bytes());
    }
    b.extend(b"PK\x06\x07\0\0\0\0");
    b.extend(end.to_le_bytes());
    b.extend([1, 0, 0, 0]);
    b.extend(b"PK\x05\x06\0\0\0\0");
    b.extend([0xff; 12]);
    b.extend([0; 2]);
    z.put(&b)
}
