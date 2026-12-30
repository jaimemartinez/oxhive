// From: block/qcow2.c
// Copyright (c) 2004-2006 Fabrice Bellard
// The whole notices are in NOTICES.md.
//! The options with which an image is used. They change nothing in the file.

use super::format::Header;
use crate::options::Flat;
use crate::{Error, Result};

/// The most that a table in memory grows to. It takes only what is used of it.
pub(crate) const CACHE: usize = 32 << 20;

/// What was asked for. Nothing: what is best, or what the header says.
#[derive(Clone, Debug, Default)]
pub struct Settings {
    pub lazy: Option<bool>,
    /// What a guest gives back reaches the drive.
    pub unmap: Option<bool>,
    all: Option<u64>,
    l2: Option<u64>,
    l2_piece: Option<u64>,
    refs: Option<u64>,
    clean: Option<u64>,
    overlap: Option<String>,
    template: Option<String>,
    /// The tables that the snapshots keep are looked at before each write.
    inactive_l2: Option<bool>,
    no_unref: Option<bool>,
}

const OVERLAP: [&str; 9] =
    ["main-header", "active-l1", "active-l2", "refcount-table", "refcount-block", "snapshot-table", "inactive-l1", "inactive-l2", "bitmap-directory"];

impl Settings {
    /// Takes its own options out of `o`.
    pub fn take(o: &mut Flat) -> Result<Self> {
        let mut s = Self {
            lazy: o.switch("lazy-refcounts")?,
            unmap: o.switch("pass-discard-request")?,
            all: o.size("cache-size")?,
            l2: o.size("l2-cache-size")?,
            l2_piece: o.size("l2-cache-entry-size")?,
            refs: o.size("refcount-cache-size")?,
            clean: o.number("cache-clean-interval")?,
            overlap: o.text("overlap-check")?,
            template: o.text("overlap-check.template")?,
            inactive_l2: None,
            no_unref: o.switch("discard-no-unref")?,
        };
        // What else is given back to the drive is only a wish, and before each write all is looked at, but for what has to be read for it.
        for key in ["pass-discard-snapshot", "pass-discard-other"] {
            o.switch(key)?;
        }
        for key in OVERLAP {
            let asked = o.switch(&format!("overlap-check.{key}"))?;
            if key == "inactive-l2" {
                s.inactive_l2 = asked;
            }
        }
        Ok(s)
    }

    pub fn check(&self, header: &Header) -> Result<()> {
        let wrong = |text: &str| Err(Error::invalid(text));
        if let Some(all) = self.all {
            if self.l2.is_some() && self.refs.is_some() {
                return wrong("cache-size, l2-cache-size and refcount-cache-size may not be set at the same time");
            }
            if self.l2.is_some_and(|n| n > all) {
                return wrong("l2-cache-size may not exceed cache-size");
            }
            if self.refs.is_some_and(|n| n > all) {
                return wrong("refcount-cache-size may not exceed cache-size");
            }
        }
        let cluster = header.cluster();
        if self.l2_piece.is_some_and(|n| n < 512 || n > cluster || !n.is_power_of_two()) {
            return Err(Error::invalid(format!("L2 cache entry size must be a power of two between 512 and the cluster size ({cluster})")));
        }
        let (l2, piece, refs) = self.sizes(header);
        if l2 / piece > i32::MAX as u64 {
            return wrong("L2 cache size too big");
        }
        if refs / cluster > i32::MAX as u64 {
            return wrong("Refcount cache size too big");
        }
        if self.clean.is_some_and(|n| n > u64::from(u32::MAX)) {
            return wrong("Cache clean interval too big");
        }
        if self.lazy == Some(true) && header.version < 3 {
            return wrong("Lazy refcounts require a qcow2 image with at least qemu 1.1 compatibility level");
        }
        if let (Some(a), Some(b)) = (&self.overlap, &self.template)
            && a != b
        {
            return Err(Error::invalid(format!("Conflicting values for qcow2 options 'overlap-check' ('{a}') and 'overlap-check.template' ('{b}')")));
        }
        if let Some(what) = self.overlap.as_ref().or(self.template.as_ref())
            && !["none", "constant", "cached", "all"].contains(&&**what)
        {
            return Err(Error::invalid(format!(
                "Unsupported value '{what}' for qcow2 option 'overlap-check'. Allowed are any of the following: none, constant, cached, all"
            )));
        }
        if self.no_unref == Some(true) && header.version < 3 {
            return wrong("discard-no-unref is only supported since qcow2 version 3");
        }
        Ok(())
    }

    /// What the original would take: for L2, each piece of it, and the refcounts. Here it only says what is too much.
    fn sizes(&self, header: &Header) -> (u64, u64, u64) {
        let cluster = header.cluster();
        let most = (header.size.div_ceil(cluster) * if header.extended_l2() { 16 } else { 8 }).next_multiple_of(cluster);
        let least = 4 * cluster;
        let mut l2 = most.min(self.l2.unwrap_or(CACHE as u64));
        let mut refs = self.refs.unwrap_or(0);
        if let Some(all) = self.all {
            if self.l2.is_some() {
                refs = all.saturating_sub(l2);
            } else if self.refs.is_some() {
                l2 = all.saturating_sub(refs);
            } else if all >= most.saturating_add(least) {
                (l2, refs) = (most, all - most);
            } else {
                refs = all.min(least);
                l2 = all - refs;
            }
        }
        let piece = self.l2_piece.unwrap_or(if l2 < most { cluster.min(4096) } else { cluster });
        (l2, piece, refs)
    }

    pub fn deep(&self) -> bool {
        self.inactive_l2.unwrap_or(self.overlap.as_ref().or(self.template.as_ref()).is_some_and(|what| what == "all"))
    }

    /// The clusters that a guest gives back stay its own.
    pub fn keeps(&self) -> bool {
        self.no_unref == Some(true)
    }

    /// Bytes for the tables in memory.
    pub fn cache(&self) -> usize {
        self.l2.or(self.all).map_or(CACHE, |n| usize::try_from(n).unwrap_or(usize::MAX).clamp(1 << 16, 1 << 30))
    }
}
