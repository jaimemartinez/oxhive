// Public: RFC 1952, GZIP file format specification; RFC 8878, Zstandard Compression; the EFI image of Linux that holds itself compressed (zboot), as its header says it: the kernel, Documentation/admin-guide/efi-stub.rst
//! A kernel that came compressed, as it is inside. What it opens to is never longer than what was said, whatever the file says.
use oxhive_engine_base::Refused;
use std::io::{ErrorKind, Read};

/// Reads all, up to `most` bytes.
fn all(from: impl Read, most: u64) -> Result<Vec<u8>, Refused> {
    let mut out = Vec::new();
    from.take(most.saturating_add(1)).read_to_end(&mut out).map_err(|e| Refused::new(format!("it cannot be uncompressed: {e}")))?;
    if out.len() as u64 > most { Err(Refused::new(format!("uncompressed it has more than {most} bytes"))) } else { Ok(out) }
}

fn gzip(bytes: &[u8], most: u64) -> Result<Vec<u8>, Refused> {
    all(flate2::bufread::GzDecoder::new(bytes), most)
}
fn zstd(bytes: &[u8], most: u64) -> Result<Vec<u8>, Refused> {
    let made = ruzstd::decoding::StreamingDecoder::new(bytes).map_err(|e| std::io::Error::new(ErrorKind::InvalidData, e.to_string()));
    all(made.map_err(|e| Refused::new(format!("it cannot be uncompressed: {e}")))?, most)
}

/// What there is inside, if it is one of these. Only once: one that has another one inside stays so.
pub fn open(bytes: Vec<u8>, most: u64) -> Result<Vec<u8>, Refused> {
    if bytes.starts_with(&[0x1f, 0x8b, 8]) {
        return gzip(&bytes, most);
    }
    if !bytes.starts_with(b"MZ") || bytes.get(4..8) != Some(b"zimg") {
        return Ok(bytes);
    }
    // Where it is and how long; and by its name, how it is compressed.
    let word = |at: usize| bytes.get(at..at + 4).and_then(|b| b.try_into().ok()).map(|b| u32::from_le_bytes(b) as usize);
    let inside = word(8).zip(word(12)).and_then(|(at, len)| bytes.get(at..at.checked_add(len)?)).ok_or_else(|| Refused::new("what it has compressed is beyond its end"))?;
    let name = bytes.get(24..56).unwrap_or_default();
    let name = name.split(|b| *b == 0).next().unwrap_or_default();
    match name {
        b"gzip" => gzip(inside, most),
        b"zstd" => zstd(inside, most),
        other => Err(Refused::new(format!("it is compressed as '{}', and only gzip and zstd are known here", other.escape_ascii()))),
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::io::Write;

    pub fn packed(bytes: &[u8]) -> Vec<u8> {
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        e.write_all(bytes).unwrap();
        e.finish().unwrap()
    }
    pub fn within(how: &[u8], inside: &[u8]) -> Vec<u8> {
        let mut b = b"MZ\0\0zimg".to_vec();
        b.extend(64u32.to_le_bytes());
        b.extend((inside.len() as u32).to_le_bytes());
        b.resize(24, 0);
        b.extend(how);
        b.resize(64, 0);
        b.extend(inside);
        b
    }

    #[test]
    fn each_kind_is_opened() {
        let inside = [7; 5000];
        assert_eq!(open(packed(&inside), 5000).unwrap(), inside);
        assert_eq!(open(within(b"gzip", &packed(&inside)), 5000).unwrap(), inside);
        let small = ruzstd::encoding::compress_to_vec(&inside[..], ruzstd::encoding::CompressionLevel::Fastest);
        assert_eq!(open(within(b"zstd", &small), 5000).unwrap(), inside);
        for as_it_is in [b"MZ".to_vec(), vec![], vec![0x1f, 0x8b], b"MZ\0\0zimh".to_vec()] {
            assert_eq!(open(as_it_is.clone(), 1).unwrap(), as_it_is);
        }
    }

    /// A few bytes that open to many, and those that lie.
    #[test]
    fn it_never_opens_to_more_than_it_may() {
        let many = packed(&vec![0; 1 << 20]);
        assert!(many.len() < 8000);
        assert!(open(many.clone(), 1 << 20).is_ok() && open(many.clone(), (1 << 20) - 1).is_err() && open(within(b"gzip", &many), 0).is_err());
        assert!(open(many[..many.len() / 2].to_vec(), 1 << 20).is_err());
        assert!(open(within(b"lzma", &many), 1 << 20).err().is_some_and(|e| e.to_string().contains("'lzma'")));
        assert!(open(within(b"zstd", &many), 1 << 20).is_err());
        let whole = within(b"gzip", &many);
        for (at, value) in [(8, u32::MAX), (12, u32::MAX), (8, whole.len() as u32 + 1)] {
            let mut b = whole.clone();
            b[at..at + 4].copy_from_slice(&value.to_le_bytes());
            assert!(open(b, 1 << 20).is_err());
        }
        assert!((0..whole.len().min(200)).all(|n| open(whole[..n].to_vec(), 1 << 20).is_ok() == (n < 8)));
    }
}
