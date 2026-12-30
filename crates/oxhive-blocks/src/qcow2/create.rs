// From: block/qcow2.c, block/qcow2-cluster.c
// Copyright (c) 2004-2006 Fabrice Bellard
// The whole notices are in NOTICES.md.
//! A new image. Where each thing goes is decided first, without the file, and then each cluster is written once; the header goes last.

mod plan;

use super::format::*;
use crate::bytes::{Bytes, Zeros};
use crate::crypto::New;
use crate::error::code::*;
use crate::node::Preallocation;
use crate::{Error, Result};
use plan::Plan;
use std::sync::Arc;

#[derive(Clone, Debug)]
pub struct Options {
    pub size: u64,
    pub version: u32,
    pub cluster_size: u64,
    pub refcount_bits: u32,
    pub lazy_refcounts: bool,
    pub extended_l2: bool,
    pub compression: u8,
    pub preallocation: Preallocation,
    pub backing_file: Option<String>,
    pub backing_format: Option<String>,
    pub data_file: Option<String>,
    pub data_file_raw: bool,
    pub crypt: Option<New>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            size: 0,
            version: 3,
            cluster_size: 65536,
            refcount_bits: 16,
            lazy_refcounts: false,
            extended_l2: false,
            compression: 0,
            preallocation: Preallocation::Off,
            backing_file: None,
            backing_format: None,
            data_file: None,
            data_file_raw: false,
            crypt: None,
        }
    }
}

fn check(o: &Options, data: bool) -> Result<()> {
    let no = |text: &str| Err(Error::invalid(text));
    let least = 1u64 << MIN_CLUSTER_BITS;
    let most = 1u64 << MAX_CLUSTER_BITS;
    if !o.size.is_multiple_of(512) {
        return no("Image size must be a multiple of 512 bytes");
    }
    if o.extended_l2 && o.version < 3 {
        return no("Extended L2 entries are only supported with compatibility level 1.1 and above (use version=v3 or greater)");
    }
    if !o.cluster_size.is_power_of_two() || !(least..=most).contains(&o.cluster_size) {
        return Err(Error::invalid(format!("Cluster size must be a power of two between {least} and {}k", most >> 10)));
    }
    if o.extended_l2 && o.cluster_size < least * 32 {
        return Err(Error::invalid(format!("Extended L2 entries are only supported with cluster sizes of at least {} bytes", least * 32)));
    }
    if o.backing_file.is_some() && o.preallocation != Preallocation::Off && !o.extended_l2 {
        return no("Backing file and preallocation can only be used at the same time if extended_l2 is on");
    }
    if o.backing_format.is_some() && o.backing_file.is_none() {
        return no("Backing format cannot be used without backing file");
    }
    if o.version < 3 && o.lazy_refcounts {
        return no("Lazy refcounts only supported with compatibility level 1.1 and above (use version=v3 or greater)");
    }
    if o.refcount_bits > 64 || !o.refcount_bits.is_power_of_two() {
        return no("Refcount width must be a power of two and may not exceed 64 bits");
    }
    if o.version < 3 && o.refcount_bits != 16 {
        return no("Different refcount widths than 16 bits require compatibility level 1.1 or above (use version=v3 or greater)");
    }
    if o.data_file_raw && !data {
        return no("data-file-raw requires data-file");
    }
    if o.data_file_raw && o.backing_file.is_some() {
        return no("Backing file and data-file-raw cannot be used at the same time");
    }
    if data && o.version < 3 {
        return no("External data files are only supported with compatibility level 1.1 and above (use version=v3 or greater)");
    }
    if o.compression != 0 && o.version < 3 {
        return no("Non-zlib compression type is only supported with compatibility level 1.1 and above (use version=v3 or greater)");
    }
    if o.compression > 1 {
        return no("Unknown compression type");
    }
    Ok(())
}

/// Guest clusters that are together in the file too, set apart beforehand.
struct Run {
    guest: u64,
    host: u64,
    n: u64,
}

/// Where the tables of L2 and the clusters of the disk go, all in clusters.
struct Map {
    tables: Vec<u64>,
    runs: Vec<Run>,
    /// Entries of a table.
    per: u64,
    /// As many entries as QEMU takes at once: it decides what goes beside what.
    slice: u64,
}

impl Map {
    fn table(&mut self, plan: &mut Plan, c: u64) -> Result<()> {
        let t = &mut self.tables[(c / self.per) as usize];
        if *t == 0 {
            *t = plan.allocate(1)?;
        }
        Ok(())
    }

    fn add(&mut self, guest: u64, host: u64, n: u64) {
        match self.runs.last_mut() {
            Some(r) if r.guest + r.n == guest && r.host + r.n == host => r.n += n,
            _ => self.runs.push(Run { guest, host, n }),
        }
    }

    /// Only the tables point to them. Returns the first cluster after the last.
    fn metadata(&mut self, plan: &mut Plan, clusters: u64, most: u64, external: bool) -> Result<u64> {
        let (mut c, mut end) = (0, 0);
        while c < clusters {
            let mut left = most.min(clusters - c);
            let mut host = None;
            while left > 0 {
                self.table(plan, c)?;
                let n = left.min(self.slice - c % self.slice);
                let (at, n) = match host {
                    _ if external => (c, n),
                    None => (plan.allocate(n)?, n),
                    Some(at) => (at, plan.allocate_at(at, n)?),
                };
                if n == 0 {
                    break;
                }
                self.add(c, at, n);
                host = Some(at + n);
                end = at + n;
                c += n;
                left -= n;
            }
        }
        Ok(end)
    }

    /// All the clusters of the disk together. Returns the first cluster after them.
    fn whole(&mut self, plan: &mut Plan, clusters: u64) -> Result<u64> {
        let tables = clusters.div_ceil(self.per) + 1;
        let start = plan.area(plan.end(), clusters + tables, true, None)?;
        if plan.allocate_at(start, clusters)? != clusters {
            return Err(Error::code(EIO));
        }
        let mut c = 0;
        while c < clusters {
            self.table(plan, c)?;
            c = (c / self.per + 1) * self.per;
        }
        if clusters != 0 {
            self.add(0, start, clusters);
        }
        Ok(start + clusters)
    }
}

/// `file` and `data` are there already, empty. All is on the drive when it returns.
pub fn create(file: Arc<dyn Bytes>, data: Option<Arc<dyn Bytes>>, o: &Options) -> Result<()> {
    check(o, data.is_some())?;
    let cluster = o.cluster_size;
    let bits = cluster.trailing_zeros();
    let flag = |yes: bool, bit: u64| if yes { bit } else { 0 };
    let mut header = Header {
        version: o.version,
        cluster_bits: bits,
        size: o.size,
        incompatible: flag(data.is_some(), incompatible::DATA_FILE)
            | flag(o.compression != 0, incompatible::COMPRESSION)
            | flag(o.extended_l2, incompatible::EXTENDED_L2),
        compatible: flag(o.lazy_refcounts, compatible::LAZY_REFCOUNTS),
        autoclear: flag(o.data_file_raw, autoclear::DATA_FILE_RAW),
        refcount_order: o.refcount_bits.trailing_zeros(),
        compression: o.compression,
        data_file: if data.is_some() { o.data_file.clone() } else { None },
        crypt_method: match &o.crypt {
            None => CRYPT_NONE,
            Some(New::Old) => CRYPT_AES,
            Some(New::Luks(_)) => CRYPT_LUKS,
        },
        // Where it is comes later: this is to know whether all fits.
        crypto: matches!(o.crypt, Some(New::Luks(_))).then_some((0, 0)),
        ..Header::default()
    };
    // What cannot be said in the header is told before anything is written.
    header.encode().map_err(|e| e.at("Could not update qcow2 header"))?;
    if let Some(name) = &o.backing_file {
        header.backing_file = Some(name.clone()).filter(|n| !n.is_empty());
        header.backing_format = o.backing_format.clone();
        let fits = if name.len() > 1023 { Err(Error::code(EINVAL)) } else { header.encode().map(drop) };
        let format = o.backing_format.as_deref().unwrap_or("(null)");
        fits.map_err(|e| e.at(format!("Could not assign backing file '{name}' with format '{format}'")))?;
    }

    let resize = |e: Error| e.before("Could not resize image: ");
    let mut plan = Plan::new(bits, header.refcount_order);
    let l1 = header.l1_needed(o.size);
    if l1 > MAX_L1_BYTES / 8 {
        return Err(resize(Error::code(EFBIG).at("Failed to grow the L1 table")));
    }
    let l1_at = if l1 == 0 { 0 } else { plan.allocate((l1 * 8).div_ceil(cluster))? };
    let entry = if o.extended_l2 { 16 } else { 8 };
    let mut map = Map { tables: vec![0; l1 as usize], runs: Vec::new(), per: header.l2_entries(), slice: cluster.min(65536) / entry };
    let clusters = o.size.div_ceil(cluster);
    let begun = if l1 == 0 { 3 * cluster } else { l1_at * cluster + l1 * 8 };
    let mode = match o.preallocation {
        Preallocation::Off if o.data_file_raw => Preallocation::Metadata,
        mode => mode,
    };
    let mut len = begun;
    match (mode, &data) {
        (Preallocation::Off, None) => {}
        (Preallocation::Off, Some(data)) => data.set_len(o.size).map_err(resize)?,
        (Preallocation::Metadata, _) | (_, Some(_)) => {
            let most = (i32::MAX as u64 & !(cluster - 1)) >> bits;
            let end = map.metadata(&mut plan, clusters, most, data.is_some()).map_err(|e| resize(e.at("Allocating clusters failed")))?;
            // The last cluster of the disk may not be whole.
            let end = end * cluster - (clusters * cluster - o.size);
            match &data {
                None => len = len.max(end),
                Some(data) => {
                    let there = data.len()?;
                    if end > there {
                        let grown = match mode {
                            Preallocation::Metadata => data.set_len(end),
                            mode => data.reserve(there, end, mode == Preallocation::Full),
                        };
                        grown.map_err(resize)?;
                    }
                }
            }
        }
        (mode, None) => {
            let end = map.whole(&mut plan, clusters).map_err(|e| resize(e.at("Failed to resize refcount structures")))? * cluster;
            file.reserve(begun, end, mode == Preallocation::Full).map_err(|e| resize(e.before("Failed to resize underlying file: ")))?;
            len = len.max(end);
        }
    }

    let mut keys = None;
    if let Some(New::Luks(made)) = &o.crypt {
        let n = made.before().div_ceil(cluster);
        let at = plan.allocate(n)? * cluster;
        header.crypto = Some((at, made.before()));
        keys = Some((made, at, n * cluster));
        len = len.max(at + n * cluster);
    }

    header.l1_at = l1_at * cluster;
    header.l1_size = l1 as u32;
    header.reftable_at = plan.reftable_at * cluster;
    header.reftable_clusters = plan.reftable_clusters() as u32;
    // In a place that was there before, the end of the table would be whatever it had.
    let used = file.len()? != 0;
    write(&*file, &header, &plan, &map, used)?;
    if file.len()? < len {
        file.set_len(len).map_err(resize)?;
    }
    if let Some((made, at, room)) = keys {
        file.zero(at, room, Zeros::default()).and_then(|()| made.write(&*file, at)).map_err(|e| e.at("Could not write encryption header"))?;
    }
    let first = header.encode()?;
    file.write(0, &first).map_err(|e| e.at("Could not write qcow2 header"))?;
    if let Some(data) = &data {
        data.sync()?;
    }
    file.sync()
}

/// All but the header.
fn write(file: &dyn Bytes, header: &Header, plan: &Plan, map: &Map, used: bool) -> Result<()> {
    let cluster = header.cluster();
    let mut b = vec![0; cluster as usize];
    let mut reftable = Vec::with_capacity(plan.reftable.len() * 8);
    for (i, &at) in plan.reftable.iter().enumerate() {
        reftable.extend((at * cluster).to_be_bytes());
        if at != 0 {
            plan.fill(i as u64, &mut b);
            file.write(at * cluster, &b)?;
        }
    }
    if used {
        reftable.resize(header.reftable_clusters as usize * cluster as usize, 0);
    }
    file.write(header.reftable_at, &reftable).map_err(|e| e.at("Could not write refcount table"))?;
    drop(reftable);
    let mut l1 = Vec::with_capacity(map.tables.len() * 8);
    for &at in &map.tables {
        l1.extend((if at == 0 { 0 } else { (at * cluster) | COPIED }).to_be_bytes());
    }
    if !l1.is_empty() {
        file.write(header.l1_at, &l1)?;
    }
    let width = (cluster / map.per) as usize;
    let mut runs = map.runs.iter().peekable();
    for (i, &at) in map.tables.iter().enumerate().filter(|(_, at)| **at != 0) {
        b.fill(0);
        let (first, end) = (i as u64 * map.per, (i as u64 + 1) * map.per);
        while let Some(r) = runs.peek().filter(|r| r.guest < end) {
            let (from, to) = (r.guest.max(first), (r.guest + r.n).min(end));
            for c in from..to {
                // With parts of clusters, the bitmap stays empty: room is set apart, and there is no data in it.
                let entry = ((r.host + c - r.guest) * cluster) | COPIED;
                b[(c - first) as usize * width..][..8].copy_from_slice(&entry.to_be_bytes());
            }
            if r.guest + r.n > end {
                break;
            }
            runs.next();
        }
        file.write(at * cluster, &b)?;
    }
    Ok(())
}
