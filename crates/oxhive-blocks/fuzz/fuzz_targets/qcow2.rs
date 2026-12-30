// Own
//! An image with anything in it is opened, read, checked, written, resized and repaired: no panic, and what a repair says that is right, is right.
//!
//!     cargo +nightly fuzz run qcow2 -- -max_total_time=300 -max_len=65536 -rss_limit_mb=512 -malloc_limit_mb=256

#![no_main]

use libfuzzer_sys::fuzz_target;
use oxhive_blocks::memory::Memory;
use oxhive_blocks::node::{Node, Preallocation};
use oxhive_blocks::options::Flat;
use oxhive_blocks::qcow2::bitmaps::Change;
use oxhive_blocks::qcow2::image::{Open, Parts};
use oxhive_blocks::qcow2::{Change as Amend, Fix, Image};
use std::sync::Arc;

fn open(m: &Arc<Memory>, write: bool, check: bool) -> Option<Image> {
    Image::open(m.clone(), Open { write, check, cache: 1 << 20, unmap: true }, &|_| Ok(Parts::default())).ok()
}

fuzz_target!(|bytes: &[u8]| {
    let m = Arc::new(Memory::from_vec(bytes));
    if let Some(i) = open(&m, false, false) {
        let mut b = vec![0; i.len().min(1 << 20) as usize];
        _ = i.read(0, &mut b);
        _ = i.bitmaps();
        for s in i.snapshots().iter().take(3) {
            if i.snapshot_open(&s.id).is_ok() {
                _ = i.read(0, &mut b);
            }
        }
    }
    if let Some(i) = open(&Arc::new(Memory::from_vec(bytes)), true, false) {
        let len = i.len();
        if bytes.len() % 2 == 1 {
            // Each write looks also at the tables of the snapshots.
            let mut all = Flat::new();
            all.set("overlap-check", "all");
            _ = i.change(&mut all);
        }
        _ = i.write(0, &vec![7; len.min(5000) as usize]);
        _ = i.snapshot_create("x", 1, 2);
        if let Some(s) = i.snapshots().first() {
            _ = i.snapshot_apply(&s.id);
            _ = i.snapshot_delete(&s.id, &s.name);
        }
        _ = i.bitmap_change("b", &Change::Add { granularity: Some(65536) });
        _ = i.resize(len / 1024 * 512, Preallocation::Off);
        _ = i.resize((len / 512 * 512).saturating_add(1 << 20).min(1 << 30), Preallocation::Metadata);
        _ = i.close();
    }
    for change in [Amend { version: Some(2), ..Amend::default() }, Amend { refcount_bits: Some(64), ..Amend::default() }] {
        if let Some(i) = open(&Arc::new(Memory::from_vec(bytes)), true, false) {
            for b in i.bitmaps().unwrap_or_default().iter().take(2) {
                _ = i.bitmap_change(&b.name, &Change::Merge(b.name.clone()));
                _ = i.bitmap_change(&b.name, &Change::Remove);
            }
            _ = i.amend(&change, &mut |_, _| {});
            _ = i.close();
        }
    }
    let sound = open(&m, true, true).is_some_and(|i| i.check(Fix::All, &mut |_| ()).is_ok_and(|r| r.check_errors + r.corruptions + r.leaks == 0) && i.close().is_ok());
    if sound {
        let r = open(&m, false, true).expect("it opened before").check(Fix::No, &mut |_| ()).expect("it was right");
        assert_eq!(r.check_errors + r.corruptions + r.leaks, 0);
    }
});
