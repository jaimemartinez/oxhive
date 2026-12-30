//! The disks of a file of UTM, which is a zip with a machine inside.
//!
//! It is hostile until proven otherwise: its names are only compared, nothing in it says where something is
//! written, and nothing grows beyond what it said before.

use anyhow::{Context, Result, ensure};
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::path::Path;

const MAX_FILES: u64 = 4096;
const MAX_LIST: u64 = 4 << 20;
const DAMAGED: &str = "the zip file is damaged or cut short";

#[derive(Debug)]
pub struct Item {
    pub name: String,
    pub size: u64,
    packed: u64,
    at: u64,
    way: u16,
    sum: u32,
}

fn u16_at(b: &[u8], at: usize) -> Result<u16> {
    Ok(u16::from_le_bytes(b.get(at..at + 2).context(DAMAGED)?.try_into()?))
}

fn u32_at(b: &[u8], at: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(b.get(at..at + 4).context(DAMAGED)?.try_into()?))
}

fn u64_at(b: &[u8], at: usize) -> Result<u64> {
    Ok(u64::from_le_bytes(b.get(at..at + 8).context(DAMAGED)?.try_into()?))
}

fn read_at(f: &mut File, at: u64, len: u64) -> Result<Vec<u8>> {
    f.seek(SeekFrom::Start(at))?;
    let mut out = vec![];
    f.take(len).read_to_end(&mut out)?;
    ensure!(out.len() as u64 == len, DAMAGED);
    Ok(out)
}

/// What there is in it, from the list that it has at its end.
pub fn list(path: &Path) -> Result<Vec<Item>> {
    let mut f = File::open(path)?;
    let len = f.metadata()?.len();
    let tail = len.min(22 + 65535);
    let end = read_at(&mut f, len - tail, tail)?;
    let i = end.windows(4).rposition(|w| w == b"PK\x05\x06").context(DAMAGED)?;
    let (mut count, mut size, mut at) = (u16_at(&end, i + 10)? as u64, u32_at(&end, i + 12)? as u64, u32_at(&end, i + 16)? as u64);
    // The large ones have another end before it.
    if i >= 20 && end[i - 20..].starts_with(b"PK\x06\x07") {
        let more = read_at(&mut f, u64_at(&end, i - 20 + 8)?, 56)?;
        ensure!(more.starts_with(b"PK\x06\x06"), DAMAGED);
        (count, size, at) = (u64_at(&more, 32)?, u64_at(&more, 40)?, u64_at(&more, 48)?);
    }
    ensure!(count <= MAX_FILES && size <= MAX_LIST, "the zip file has too many files");
    let all = read_at(&mut f, at, size)?;
    let (mut out, mut k) = (vec![], 0);
    for _ in 0..count {
        ensure!(all.get(k..k + 4) == Some(b"PK\x01\x02"), DAMAGED);
        ensure!(u16_at(&all, k + 8)? & 1 == 0, "the zip file is encrypted");
        let (name, extra, note) = (u16_at(&all, k + 28)? as usize, u16_at(&all, k + 30)? as usize, u16_at(&all, k + 32)? as usize);
        let mut item = Item {
            name: String::from_utf8_lossy(all.get(k + 46..k + 46 + name).context(DAMAGED)?).into_owned(),
            size: u32_at(&all, k + 24)?.into(),
            packed: u32_at(&all, k + 20)?.into(),
            at: u32_at(&all, k + 42)?.into(),
            way: u16_at(&all, k + 10)?,
            sum: u32_at(&all, k + 16)?,
        };
        let extra = all.get(k + 46 + name..k + 46 + name + extra).context(DAMAGED)?;
        let mut e = 0;
        while e + 4 <= extra.len() {
            let n = u16_at(extra, e + 2)? as usize;
            if u16_at(extra, e)? == 1 {
                // Only those that did not fit are there, and in this order.
                let mut p = e + 4;
                for v in [&mut item.size, &mut item.packed, &mut item.at] {
                    if *v == u32::MAX as u64 {
                        *v = u64_at(extra, p)?;
                        p += 8;
                    }
                }
            }
            e += 4 + n;
        }
        out.push(item);
        k += 46 + name + extra.len() + note;
    }
    Ok(out)
}

/// `step` is told how much was written, and may stop it.
pub fn unpack(from: &Path, item: &Item, to: &Path, step: &dyn Fn(u64) -> Result<()>) -> Result<()> {
    let mut f = File::open(from)?;
    let head = read_at(&mut f, item.at, 30)?;
    ensure!(head.starts_with(b"PK\x03\x04"), DAMAGED);
    let begins = item.at.checked_add(30 + u16_at(&head, 26)? as u64 + u16_at(&head, 28)? as u64).context(DAMAGED)?;
    f.seek(SeekFrom::Start(begins))?;
    let packed = BufReader::with_capacity(1 << 20, f.take(item.packed));
    let mut read: Box<dyn Read> = match item.way {
        0 => Box::new(packed),
        8 => Box::new(flate2::read::DeflateDecoder::new(packed)),
        _ => anyhow::bail!("the zip file is compressed in a way that is not known here"),
    };
    let mut out = std::fs::OpenOptions::new().write(true).create_new(true).open(to)?;
    let (mut sum, mut done, mut buf) = (flate2::Crc::new(), 0, vec![0; 1 << 20]);
    loop {
        let n = read.read(&mut buf).context(DAMAGED)?;
        if n == 0 {
            break;
        }
        done += n as u64;
        ensure!(done <= item.size, DAMAGED);
        sum.update(&buf[..n]);
        out.write_all(&buf[..n])?;
        step(done)?;
    }
    ensure!(done == item.size && sum.sum() == item.sum, DAMAGED);
    Ok(())
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A zip with these files, compressed or not.
    pub fn zip(files: &[(&str, &[u8], bool)]) -> Vec<u8> {
        let (mut out, mut list) = (vec![], vec![]);
        for (name, data, small) in files {
            let mut crc = flate2::Crc::new();
            crc.update(data);
            let body = if *small { miniz_oxide::deflate::compress_to_vec(data, 6) } else { data.to_vec() };
            let at = out.len() as u32;
            let mut same = vec![20, 0, 0, 0, if *small { 8 } else { 0 }, 0, 0, 0, 0, 0];
            same.extend(crc.sum().to_le_bytes());
            same.extend((body.len() as u32).to_le_bytes());
            same.extend((data.len() as u32).to_le_bytes());
            same.extend((name.len() as u16).to_le_bytes());
            same.extend([0, 0]);
            out.extend(b"PK\x03\x04");
            out.extend(&same);
            out.extend(name.as_bytes());
            out.extend(body);
            list.extend(b"PK\x01\x02\x14\0");
            list.extend(&same);
            list.extend([0; 10]);
            list.extend(at.to_le_bytes());
            list.extend(name.as_bytes());
        }
        let at = out.len() as u32;
        out.extend(&list);
        out.extend(b"PK\x05\x06\0\0\0\0");
        out.extend((files.len() as u16).to_le_bytes());
        out.extend((files.len() as u16).to_le_bytes());
        out.extend((list.len() as u32).to_le_bytes());
        out.extend(at.to_le_bytes());
        out.extend([0, 0]);
        out
    }

    #[test]
    fn what_is_in_a_zip_comes_out_equal_or_not_at_all() {
        let d = tempdir();
        let (path, to) = (d.join("a.zip"), d.join("out"));
        let long: Vec<u8> = (0..3_000_000u32).map(|i| (i / 1000) as u8).collect();
        let whole = zip(&[("a/vda.qcow2", &long, true), ("b", b"as it is", false)]);
        std::fs::write(&path, &whole).unwrap();
        let l = list(&path).unwrap();
        assert_eq!(l.iter().map(|i| (i.name.as_str(), i.size)).collect::<Vec<_>>(), [("a/vda.qcow2", 3_000_000), ("b", 8)]);
        for (item, want) in l.iter().zip([&long[..], b"as it is"]) {
            unpack(&path, item, &to, &|_| Ok(())).unwrap();
            assert_eq!(std::fs::read(&to).unwrap(), want);
            // Never over something that is there.
            assert!(unpack(&path, item, &to, &|_| Ok(())).is_err());
            std::fs::remove_file(&to).unwrap();
        }
        assert!(unpack(&path, &l[0], &to, &|_| anyhow::bail!("stopped")).is_err());
        std::fs::remove_file(&to).unwrap();
        // Cut, changed, or saying that it is smaller than it is.
        for (cut, change) in [(whole.len() - 30, None), (whole.len(), Some(60)), (100, None)] {
            let mut b = whole[..cut].to_vec();
            if let Some(at) = change {
                b[at] ^= 0x55;
            }
            std::fs::write(&path, b).unwrap();
            let end = list(&path).and_then(|l| unpack(&path, &l[0], &to, &|_| Ok(())));
            assert!(end.is_err(), "{cut} {change:?}");
            let _ = std::fs::remove_file(&to);
        }
        std::fs::remove_dir_all(d).unwrap();
    }

    fn tempdir() -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("oxhive-unzip-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    proptest::proptest! {
        #[test]
        fn nothing_in_it_makes_it_fall(b in proptest::collection::vec(proptest::num::u8::ANY, 0..300), at in 0usize..200) {
            let mut all = zip(&[("x", b"some text", true)]);
            for (i, v) in b.iter().enumerate().take(12) {
                let k = (at + i) % all.len();
                all[k] = *v;
            }
            let d = tempdir();
            let path = d.join(format!("p{at}-{}", b.len()));
            std::fs::write(&path, all).unwrap();
            if let Ok(l) = list(&path) {
                for i in l {
                    let to = d.join("po");
                    let _ = std::fs::remove_file(&to);
                    let _ = unpack(&path, &i, &to, &|_| Ok(()));
                }
            }
            let _ = std::fs::remove_file(&path);
        }
    }
}
