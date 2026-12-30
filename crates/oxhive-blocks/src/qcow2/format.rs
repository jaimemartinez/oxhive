// Public: docs/interop/qcow2.txt of QEMU, the description of the format
// From: block/qcow2.c
// Copyright (c) 2004-2006 Fabrice Bellard
// The whole notices are in NOTICES.md.
//! The numbers of qcow2 as they are in the file: the header, its extensions and the entries of the tables. Nothing here touches a file.
//! Every image may come from somebody hostile, so nothing here trusts a number before it is checked.

use crate::{Error, Result};
use crate::error::code::*;

pub const MAGIC: u32 = 0x5146_49fb;
pub const MIN_CLUSTER_BITS: u32 = 9;
pub const MAX_CLUSTER_BITS: u32 = 21;
pub const MAX_L1_BYTES: u64 = 32 << 20;
pub const MAX_REFTABLE_BYTES: u64 = 8 << 20;
pub const MAX_SNAPSHOTS: u32 = 65536;
pub const MAX_BITMAPS: u32 = 65535;
pub const MAX_BITMAP_DIRECTORY: u64 = 1024 * MAX_BITMAPS as u64;

pub mod incompatible {
    pub const DIRTY: u64 = 1;
    pub const CORRUPT: u64 = 2;
    pub const DATA_FILE: u64 = 4;
    pub const COMPRESSION: u64 = 8;
    pub const EXTENDED_L2: u64 = 16;
    pub const KNOWN: u64 = 31;
}
pub mod compatible {
    pub const LAZY_REFCOUNTS: u64 = 1;
}
pub mod autoclear {
    pub const BITMAPS: u64 = 1;
    pub const DATA_FILE_RAW: u64 = 2;
    pub const KNOWN: u64 = 3;
}

pub const EXT_END: u32 = 0;
pub const EXT_BACKING_FORMAT: u32 = 0xe279_2aca;
pub const EXT_FEATURES: u32 = 0x6803_f857;
pub const EXT_CRYPTO: u32 = 0x0537_be77;
pub const EXT_BITMAPS: u32 = 0x2385_2875;
pub const EXT_DATA_FILE: u32 = 0x4441_5441;

/// Bits 9 to 55 of an entry of L1, or of a standard entry of L2.
pub const OFFSET: u64 = 0x00ff_ffff_ffff_fe00;
/// A number as the messages of the original write it: a zero has no `0x`.
pub(super) fn hex(n: u64) -> String {
    if n == 0 { "0".into() } else { format!("{n:#x}") }
}

/// Nobody else uses that cluster.
pub const COPIED: u64 = 1 << 63;
pub const COMPRESSED: u64 = 1 << 62;
pub const ZERO: u64 = 1;
pub const L1_RESERVED: u64 = 0x7f00_0000_0000_01ff;
pub const L2_RESERVED: u64 = 0x3f00_0000_0000_01fe;
/// Bits 9 to 63 of an entry of the table of refcounts.
pub const REFTABLE_OFFSET: u64 = 0xffff_ffff_ffff_fe00;

/// Encryption, as the header numbers it.
pub const CRYPT_NONE: u32 = 0;
pub const CRYPT_AES: u32 = 1;
pub const CRYPT_LUKS: u32 = 2;

fn be32(b: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(b[at..at + 4].try_into().expect("four bytes"))
}
fn be64(b: &[u8], at: usize) -> u64 {
    u64::from_be_bytes(b[at..at + 8].try_into().expect("eight bytes"))
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct BitmapsExtension {
    pub count: u32,
    pub directory_size: u64,
    pub directory_at: u64,
}

/// The header with its extensions, as it is written.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Header {
    pub version: u32,
    pub cluster_bits: u32,
    pub size: u64,
    pub crypt_method: u32,
    pub l1_size: u32,
    pub l1_at: u64,
    pub reftable_at: u64,
    pub reftable_clusters: u32,
    pub snapshots: u32,
    pub snapshots_at: u64,
    pub incompatible: u64,
    pub compatible: u64,
    pub autoclear: u64,
    pub refcount_order: u32,
    /// 0 deflate, 1 zstd.
    pub compression: u8,
    /// Fields after those that are known. They are kept as they are.
    pub unknown_fields: Vec<u8>,
    pub backing_file: Option<String>,
    pub backing_format: Option<String>,
    pub data_file: Option<String>,
    /// Where the header of LUKS is, and its length.
    pub crypto: Option<(u64, u64)>,
    pub bitmaps: Option<BitmapsExtension>,
    pub unknown_extensions: Vec<(u32, Vec<u8>)>,
}

/// The names of the features that this program knows: (kind, bit, name).
const FEATURES: [(u8, u8, &str); 8] = [
    (0, 0, "dirty bit"),
    (0, 1, "corrupt bit"),
    (0, 2, "external data file"),
    (0, 3, "compression type"),
    (0, 4, "extended L2 entries"),
    (1, 0, "lazy refcounts"),
    (2, 0, "bitmaps"),
    (2, 1, "raw external data"),
];

/// The length of the header of version 3 that this program writes.
const LENGTH: usize = 112;

impl Header {
    /// `first` is the first cluster, or what there is of it: at least 72 bytes. `check`: it is opened to be checked, so what a check can repair is let through.
    /// What it says for a person that is no error goes to `warn`.
    pub fn parse(first: &[u8], check: bool, warn: &mut dyn FnMut(&str)) -> Result<Self> {
        if first.len() < 72 || be32(first, 0) != MAGIC {
            return Err(Error::invalid("Image is not in qcow2 format"));
        }
        let version = be32(first, 4);
        if !(2..=3).contains(&version) {
            return Err(Error::new(ENOTSUP, format!("Unsupported qcow2 version {version}")));
        }
        let cluster_bits = be32(first, 20);
        if !(MIN_CLUSTER_BITS..=MAX_CLUSTER_BITS).contains(&cluster_bits) {
            return Err(Error::invalid(format!("Unsupported cluster size: 2^{cluster_bits}")));
        }
        let cluster = 1usize << cluster_bits;
        // What the file does not have reads as zeros.
        let mut whole = vec![0; cluster];
        let n = first.len().min(cluster);
        whole[..n].copy_from_slice(&first[..n]);
        let b = &whole[..];
        let mut h = Self {
            version,
            cluster_bits,
            size: be64(b, 24),
            crypt_method: be32(b, 32),
            l1_size: be32(b, 36),
            l1_at: be64(b, 40),
            reftable_at: be64(b, 48),
            reftable_clusters: be32(b, 56),
            snapshots: be32(b, 60),
            snapshots_at: be64(b, 64),
            refcount_order: 4,
            ..Self::default()
        };
        let mut length = 72;
        if version == 3 {
            h.incompatible = be64(b, 72);
            h.compatible = be64(b, 80);
            h.autoclear = be64(b, 88);
            h.refcount_order = be32(b, 96);
            length = be32(b, 100) as usize;
            if length < 104 {
                return Err(Error::invalid("qcow2 header too short"));
            }
        }
        if length > cluster {
            return Err(Error::invalid("qcow2 header exceeds cluster size"));
        }
        if length > LENGTH {
            h.unknown_fields = b[LENGTH..length].to_vec();
        }
        let backing_at = be64(b, 8);
        if backing_at > cluster as u64 {
            return Err(Error::invalid("Invalid backing file offset"));
        }
        let end = if backing_at != 0 { backing_at as usize } else { cluster };
        if length > 104 {
            h.compression = b[104];
        }
        h.check_compression()?;
        let unknown = h.incompatible & !incompatible::KNOWN;
        if unknown != 0 {
            return Err(Error::new(ENOTSUP, format!("Unsupported qcow2 feature(s): {}", feature_names(b, length, end, unknown))));
        }
        if h.incompatible & incompatible::EXTENDED_L2 != 0 && cluster_bits < 14 {
            return Err(Error::invalid(format!("Unsupported subcluster size: {}", cluster / 32)));
        }
        if h.refcount_order > 6 {
            return Err(Error::invalid("Reference count entry width too large; may not exceed 64 bits"));
        }
        if h.crypt_method > CRYPT_LUKS {
            return Err(Error::invalid(format!("Unsupported encryption method {}", h.crypt_method)));
        }
        if h.reftable_clusters == 0 && !check {
            return Err(Error::invalid("Image does not contain a reference count table"));
        }
        h.table(h.reftable_at, h.reftable_clusters.into(), cluster as u64, MAX_REFTABLE_BYTES, "Reference count table")?;
        if !check {
            h.table(h.snapshots_at, h.snapshots.into(), 40, 40 * u64::from(MAX_SNAPSHOTS), "Snapshot table")?;
        }
        h.table(h.l1_at, h.l1_size.into(), 8, MAX_L1_BYTES, "Active L1 table")?;
        let needed = h.l1_needed(h.size);
        if needed > i32::MAX as u64 {
            return Err(Error::new(EFBIG, "Image is too big"));
        }
        if u64::from(h.l1_size) < needed {
            return Err(Error::invalid("L1 table is too small"));
        }
        h.extensions(b, length, end, warn)?;
        if h.crypt_method == CRYPT_LUKS && h.crypto.is_none() {
            return Err(Error::invalid(format!("Missing CRYPTO header for crypt method {}", h.crypt_method)));
        }
        if backing_at != 0 {
            let len = be32(b, 16) as usize;
            if len > 1023.min(cluster - backing_at as usize) {
                return Err(Error::invalid("Backing file name too long"));
            }
            h.backing_file = Some(text(&b[backing_at as usize..][..len])).filter(|t| !t.is_empty());
        }
        Ok(h)
    }

    fn check_compression(&self) -> Result<()> {
        if self.compression > 1 {
            return Err(Error::new(ENOTSUP, format!("qcow2: unknown compression type: {}", self.compression)));
        }
        let said = self.incompatible & incompatible::COMPRESSION != 0;
        match (self.compression, said) {
            (0, true) => Err(Error::invalid("qcow2: Compression type incompatible feature bit must not be set")),
            (1, false) => Err(Error::invalid("qcow2: Compression type incompatible feature bit must be set")),
            _ => Ok(()),
        }
    }

    /// Whether a table of `entries` may be at `at`.
    pub fn table(&self, at: u64, entries: u64, entry: u64, most: u64, name: &str) -> Result<()> {
        if entries > most / entry {
            return Err(Error::new(EFBIG, format!("{name} too large")));
        }
        if (i64::MAX as u64) - entries * entry < at || !at.is_multiple_of(self.cluster()) {
            return Err(Error::invalid(format!("{name} offset invalid")));
        }
        Ok(())
    }

    fn extensions(&mut self, b: &[u8], start: usize, end: usize, warn: &mut dyn FnMut(&str)) -> Result<()> {
        let mut at = start;
        while at < end {
            if end - at < 8 {
                return Err(Error::invalid("Header extension too large"));
            }
            let (kind, len) = (be32(b, at), be32(b, at + 4) as usize);
            at += 8;
            if len > end - at {
                return Err(Error::invalid("Header extension too large"));
            }
            let d = &b[at..at + len];
            match kind {
                EXT_END => return Ok(()),
                EXT_BACKING_FORMAT => {
                    if len >= 16 {
                        return Err(Error::invalid(format!("ERROR: ext_backing_format: len={len} too large (>=16)")));
                    }
                    self.backing_format = Some(text(d));
                }
                // It is written again with the names that this program knows.
                EXT_FEATURES => {}
                EXT_CRYPTO => {
                    if self.crypt_method != CRYPT_LUKS {
                        return Err(Error::invalid("CRYPTO header extension only expected with LUKS encryption method"));
                    }
                    if len != 16 {
                        return Err(Error::invalid(format!("CRYPTO header extension size {len}, but expected size 16")));
                    }
                    let place = be64(d, 0);
                    if !place.is_multiple_of(self.cluster()) {
                        return Err(Error::invalid(format!("Encryption header offset '{place}' is not a multiple of cluster size '{}'", self.cluster())));
                    }
                    self.crypto = Some((place, be64(d, 8)));
                }
                EXT_BITMAPS => {
                    if len != 24 {
                        return Err(Error::invalid("bitmaps_ext: Invalid extension length"));
                    }
                    if self.autoclear & autoclear::BITMAPS == 0 {
                        warn(if self.version < 3 {
                            "This qcow2 v2 image contains bitmaps, but they may have been modified by a program without persistent bitmap support; so now they must all be considered inconsistent"
                        } else {
                            "a program lacking bitmap support modified this file, so all bitmaps are now considered inconsistent"
                        });
                    } else {
                        self.bitmaps = Some(self.bitmaps_extension(d)?);
                    }
                }
                EXT_DATA_FILE => self.data_file = Some(text(d)),
                _ => self.unknown_extensions.push((kind, d.to_vec())),
            }
            at += len.next_multiple_of(8);
        }
        Ok(())
    }

    fn bitmaps_extension(&self, d: &[u8]) -> Result<BitmapsExtension> {
        let e = BitmapsExtension { count: be32(d, 0), directory_size: be64(d, 8), directory_at: be64(d, 16) };
        if be32(d, 4) != 0 {
            return Err(Error::invalid("bitmaps_ext: Reserved field is not zero"));
        }
        if e.count > MAX_BITMAPS {
            return Err(Error::invalid(format!("bitmaps_ext: Image has {} bitmaps, exceeding the QEMU supported maximum of {MAX_BITMAPS}", e.count)));
        }
        if e.count == 0 {
            return Err(Error::invalid("found bitmaps extension with zero bitmaps"));
        }
        if !e.directory_at.is_multiple_of(self.cluster()) {
            return Err(Error::invalid("bitmaps_ext: invalid bitmap directory offset"));
        }
        if e.directory_size > MAX_BITMAP_DIRECTORY {
            return Err(Error::invalid(format!(
                "bitmaps_ext: bitmap directory size ({}) exceeds the maximum supported size ({MAX_BITMAP_DIRECTORY})",
                e.directory_size
            )));
        }
        Ok(e)
    }

    /// The whole first cluster.
    pub fn encode(&self) -> Result<Vec<u8>> {
        let cluster = self.cluster() as usize;
        let mut b = Vec::with_capacity(cluster);
        let u32s = |b: &mut Vec<u8>, n: u32| b.extend(n.to_be_bytes());
        let u64s = |b: &mut Vec<u8>, n: u64| b.extend(n.to_be_bytes());
        u32s(&mut b, MAGIC);
        u32s(&mut b, self.version);
        u64s(&mut b, 0); // the backing file, below
        u32s(&mut b, 0);
        u32s(&mut b, self.cluster_bits);
        u64s(&mut b, self.size);
        u32s(&mut b, self.crypt_method);
        u32s(&mut b, self.l1_size);
        u64s(&mut b, self.l1_at);
        u64s(&mut b, self.reftable_at);
        u32s(&mut b, self.reftable_clusters);
        u32s(&mut b, self.snapshots);
        u64s(&mut b, self.snapshots_at);
        if self.version >= 3 {
            u64s(&mut b, self.incompatible);
            u64s(&mut b, self.compatible);
            u64s(&mut b, self.autoclear);
            u32s(&mut b, self.refcount_order);
            u32s(&mut b, (LENGTH + self.unknown_fields.len()) as u32);
            b.push(self.compression);
            b.resize(LENGTH, 0);
            b.extend(&self.unknown_fields);
        }
        let ext = |b: &mut Vec<u8>, kind: u32, d: &[u8]| {
            b.extend(kind.to_be_bytes());
            b.extend((d.len() as u32).to_be_bytes());
            b.extend(d);
            b.resize(b.len().next_multiple_of(8), 0);
        };
        if let Some(f) = &self.backing_format {
            ext(&mut b, EXT_BACKING_FORMAT, f.as_bytes());
        }
        if let Some(f) = &self.data_file {
            ext(&mut b, EXT_DATA_FILE, f.as_bytes());
        }
        if let Some((at, len)) = self.crypto {
            ext(&mut b, EXT_CRYPTO, &[at.to_be_bytes(), len.to_be_bytes()].concat());
        }
        // It would not fit in the smallest clusters beside the rest.
        if self.version >= 3 && cluster > 4096 {
            let mut table = Vec::with_capacity(48 * FEATURES.len());
            for (kind, bit, name) in FEATURES {
                table.extend([kind, bit]);
                table.extend(name.as_bytes());
                table.resize(table.len().next_multiple_of(48), 0);
            }
            ext(&mut b, EXT_FEATURES, &table);
        }
        if let Some(e) = &self.bitmaps {
            let mut d = Vec::with_capacity(24);
            u32s(&mut d, e.count);
            u32s(&mut d, 0);
            u64s(&mut d, e.directory_size);
            u64s(&mut d, e.directory_at);
            ext(&mut b, EXT_BITMAPS, &d);
        }
        for (kind, d) in &self.unknown_extensions {
            ext(&mut b, *kind, d);
        }
        ext(&mut b, EXT_END, &[]);
        if let Some(f) = &self.backing_file {
            let at = b.len() as u64;
            b[8..16].copy_from_slice(&at.to_be_bytes());
            b[16..20].copy_from_slice(&(f.len() as u32).to_be_bytes());
            b.extend(f.as_bytes());
        }
        if b.len() > cluster {
            return Err(Error::code(ENOSPC));
        }
        b.resize(cluster, 0);
        Ok(b)
    }

    pub fn cluster(&self) -> u64 {
        1 << self.cluster_bits
    }

    pub fn extended_l2(&self) -> bool {
        self.incompatible & incompatible::EXTENDED_L2 != 0
    }

    pub fn has_data_file(&self) -> bool {
        self.incompatible & incompatible::DATA_FILE != 0
    }

    /// Entries in a table of L2.
    pub fn l2_entries(&self) -> u64 {
        self.cluster() / if self.extended_l2() { 16 } else { 8 }
    }

    /// How many entries of L1 a disk of that size takes.
    pub fn l1_needed(&self, size: u64) -> u64 {
        size.div_ceil(self.cluster()).div_ceil(self.l2_entries())
    }

    pub fn refcount_bits(&self) -> u32 {
        1 << self.refcount_order
    }

    pub fn refcount_max(&self) -> u64 {
        u64::MAX >> (64 - self.refcount_bits())
    }

    /// Clusters whose refcount is in one block.
    pub fn block_entries(&self) -> u64 {
        self.cluster() * 8 / u64::from(self.refcount_bits())
    }

    /// The first byte of a compressed cluster, and how many bytes its sectors take from there.
    pub fn compressed(&self, entry: u64) -> (u64, u64) {
        let shift = 62 - (self.cluster_bits - 8);
        let at = entry & ((1 << shift) - 1);
        let more = (entry >> shift) & ((1 << (self.cluster_bits - 8)) - 1);
        (at, (more + 1) * 512 - at % 512)
    }

    /// The entry of a cluster that was compressed to `len` bytes at `at`. None if `at` does not fit in it.
    pub fn compressed_entry(&self, at: u64, len: u64) -> Option<u64> {
        let shift = 62 - (self.cluster_bits - 8);
        let more = (at + len - 1) / 512 - at / 512;
        (at < 1 << shift.min(56)).then_some(COMPRESSED | more << shift | at)
    }
}

fn text(b: &[u8]) -> String {
    let n = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..n]).into_owned()
}

/// The names of the bits of `unknown`, from the table of the image if it has one.
fn feature_names(b: &[u8], start: usize, end: usize, mut unknown: u64) -> String {
    let mut names = Vec::new();
    let mut at = start;
    while at < end && end - at >= 8 {
        let (kind, len) = (be32(b, at), be32(b, at + 4) as usize);
        at += 8;
        if kind == EXT_END || len > end - at {
            break;
        }
        if kind == EXT_FEATURES {
            for f in b[at..at + len].chunks(48).filter(|f| f.len() > 2) {
                if f[0] == 0 && f[1] < 64 && unknown & 1 << f[1] != 0 {
                    names.push(text(&f[2..]));
                    unknown &= !(1 << f[1]);
                }
            }
        }
        at += len.next_multiple_of(8);
    }
    if unknown != 0 {
        names.push(format!("Unknown incompatible feature: {unknown:x}"));
    }
    names.join(", ")
}

/// What an entry of L2 says of its cluster.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Unallocated,
    /// Zeros, with nowhere to write.
    Zero,
    /// Zeros, with a cluster that is already its own.
    ZeroAllocated,
    Normal,
    Compressed,
}

/// The first number of an entry with subclusters. Its bit of zeros says nothing, unless it is compressed: then it is a part of the address.
pub fn with_parts(entry: u64) -> u64 {
    if entry & COMPRESSED != 0 { entry } else { entry & !ZERO }
}

/// Of a table without subclusters. With an external data file, a cluster may be at 0, and then COPIED says it.
pub fn kind(entry: u64, data_file: bool) -> Kind {
    let there = entry & OFFSET != 0 || (data_file && entry & COPIED != 0);
    if entry & COMPRESSED != 0 {
        Kind::Compressed
    } else if entry & ZERO != 0 {
        if there { Kind::ZeroAllocated } else { Kind::Zero }
    } else if there {
        Kind::Normal
    } else {
        Kind::Unallocated
    }
}
