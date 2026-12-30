// Own
//! Images from somebody hostile: whatever they say, nothing panics, nothing takes more memory than its file justifies, and a repair ends with an image that is
//! right or says that it could not.

use super::*;
use crate::bytes::{Bytes, Stretch};
use crate::node::{Preallocation, Zeros};
use crate::qcow2::bitmaps::Change;
use crate::qcow2::Change as Amend;
use crate::qcow2::format::OFFSET;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// Of each thread: what it has now, and the most that it has had.
#[derive(Clone, Copy)]
struct Had {
    now: i64,
    most: i64,
}

thread_local! {
    static HAD: std::cell::Cell<Had> = const { std::cell::Cell::new(Had { now: 0, most: 0 }) };
}

struct Counted;

impl Counted {
    fn add(n: i64) {
        // A thread that ends has none any more.
        let _ = HAD.try_with(|h| {
            let now = h.get().now + n;
            h.set(Had { now, most: h.get().most.max(now) });
        });
    }
}

// SAFETY: all is done by that of the system, and this only counts.
unsafe impl std::alloc::GlobalAlloc for Counted {
    unsafe fn alloc(&self, l: std::alloc::Layout) -> *mut u8 {
        Self::add(l.size() as i64);
        // SAFETY: as whoever calls has promised.
        unsafe { std::alloc::System.alloc(l) }
    }
    unsafe fn alloc_zeroed(&self, l: std::alloc::Layout) -> *mut u8 {
        Self::add(l.size() as i64);
        // SAFETY: as whoever calls has promised.
        unsafe { std::alloc::System.alloc_zeroed(l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: std::alloc::Layout, new: usize) -> *mut u8 {
        Self::add(new as i64 - l.size() as i64);
        // SAFETY: as whoever calls has promised.
        unsafe { std::alloc::System.realloc(p, l, new) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: std::alloc::Layout) {
        Self::add(-(l.size() as i64));
        // SAFETY: as whoever calls has promised.
        unsafe { std::alloc::System.dealloc(p, l) }
    }
}

#[global_allocator]
static COUNTED: Counted = Counted;

/// The most that this thread takes while it does that, in MiB.
fn most_memory(work: impl FnOnce()) -> i64 {
    let before = HAD.get().now;
    HAD.set(Had { now: before, most: before });
    work();
    (HAD.get().most - before) >> 20
}

/// What is being done, for whoever watches that it ends.
static DOING: std::sync::Mutex<(&str, Option<std::time::Instant>)> = std::sync::Mutex::new(("", None));

fn doing(what: &'static str) {
    *DOING.lock().unwrap_or_else(|e| e.into_inner()) = (what, Some(std::time::Instant::now()));
}

/// All that is done to an image that nobody trusts. A fuzzer can call it with anything.
pub fn all_of_it(data: &[u8]) {
    let m = Arc::new(Memory::from_vec(data));
    doing("check");
    let _ = check(&m, Fix::No);
    doing("open to read");
    if let Ok(i) = open(&m, false, false) {
        let mut b = vec![0; i.len().min(1 << 20) as usize];
        let _ = i.read(0, &mut b);
        let _ = i.bitmaps();
        for s in i.snapshots().iter().take(3) {
            if i.snapshot_open(&s.id).is_ok() {
                let _ = i.read(0, &mut b);
            }
        }
    }
    doing("open to write");
    if let Ok(i) = open(&Arc::new(Memory::from_vec(data)), true, false) {
        let len = i.len();
        let _ = i.write(0, &vec![7; len.min(5000) as usize]);
        doing("make a snapshot");
        let _ = i.snapshot_create("x", 1, 2);
        if let Some(s) = i.snapshots().first() {
            doing("go back to a snapshot");
            let _ = i.snapshot_apply(&s.id);
            doing("delete a snapshot");
            let _ = i.snapshot_delete(&s.id, &s.name);
        }
        doing("make a bitmap");
        let _ = i.bitmap_change("b", &Change::Add { granularity: Some(65536) });
        doing("make it shorter");
        let _ = i.resize(len / 2 / 512 * 512, Preallocation::Off);
        doing("make it longer");
        let _ = i.resize((len / 512 * 512).saturating_add(4096).min(1 << 40), Preallocation::Off);
        doing("close");
        let _ = i.close();
    }
    for (what, change) in [
        ("go to version 2", Amend { version: Some(2), ..Amend::default() }),
        ("widen the refcounts", Amend { refcount_bits: Some(64), ..Amend::default() }),
        ("narrow the refcounts", Amend { refcount_bits: Some(1), ..Amend::default() }),
    ] {
        if let Ok(i) = open(&Arc::new(Memory::from_vec(data)), true, false) {
            doing(what);
            let _ = i.amend(&change, &mut |_, _| {});
            let _ = i.close();
        }
    }
    if let Ok(i) = open(&Arc::new(Memory::from_vec(data)), true, false) {
        doing("change the bitmaps");
        for b in i.bitmaps().unwrap_or_default().iter().take(3) {
            let _ = i.bitmap_change(&b.name, &Change::Merge(b.name.clone()));
            let _ = i.bitmap_change(&b.name, &Change::Clear);
            let _ = i.bitmap_change(&b.name, &Change::Remove);
        }
        doing("make it longer, with its tables");
        let _ = i.resize((i.len() / 512 * 512).saturating_add(1 << 20).min(1 << 30), Preallocation::Metadata);
        let _ = i.close();
    }
    doing("repair");
    if let (Ok(r), _) = check(&m, Fix::All)
        && r.check_errors + r.corruptions + r.leaks == 0
    {
        let (again, said) = check(&m, Fix::No);
        // What cannot be mended is never said to be right.
        assert!(again.is_ok_and(|r| r.check_errors + r.corruptions + r.leaks == 0), "{said:#?}");
    }
}

/// MiB. The largest tables that the format allows are 32 for the disk and 8 for the refcounts, and going from one to another there are two of them.
const CEILING: i64 = 256;

/// An image with that many snapshots, whose tables of L1 are all told to be that long and to be where that of the disk is.
fn on_top(snapshots: usize, entries: u32) -> Arc<Memory> {
    let shape = Shape { version: 3, cluster_bits: 16, order: 4, extended: false, lazy: false, size: 4 << 20 };
    let m = Arc::new(Memory::from_vec(&blank(shape)));
    let i = open(&m, true, false).unwrap();
    i.write(0, &[1; 70_000]).unwrap();
    for n in 0..snapshots {
        i.snapshot_create(&format!("s{n}"), 0, 0).unwrap();
    }
    i.close().unwrap();
    let mut b = m.to_vec();
    let h = open(&m, false, false).unwrap().header();
    let mut at = h.snapshots_at as usize;
    for s in open(&m, false, false).unwrap().snapshots() {
        at = at.next_multiple_of(8);
        b[at..at + 8].copy_from_slice(&h.l1_at.to_be_bytes());
        b[at + 8..at + 12].copy_from_slice(&entries.to_be_bytes());
        at += s.stored as usize;
    }
    Arc::new(Memory::from_vec(&b))
}

#[test]
fn tables_on_top_of_each_other_are_not_all_read() {
    // The largest that the format allows, one more, and the largest that can be written.
    for (entries, said) in [(4 << 20, "do not fit"), ((4 << 20) + 1, "too large"), (u32::MAX, "too large")] {
        let m = on_top(300, entries);
        let before = m.to_vec();
        let begun = std::time::Instant::now();
        let most = most_memory(|| {
            let i = open(&m, true, false).unwrap();
            let e = i.amend(&Amend { version: Some(2), ..Amend::default() }, &mut |_, _| {}).unwrap_err();
            assert!(e.cause.as_ref().is_some_and(|c| c.contains(said)), "{entries}: {e:?}");
            assert!(!e.corrupt);
        });
        assert!(most <= 64, "{entries}: {most} MiB");
        assert!(begun.elapsed().as_secs() < 20);
        assert!(m.to_vec() == before, "{entries}: something was written before it was refused");
    }
}

/// A table of refcounts whose blocks are all in one place, beyond the end of the file or nowhere: what goes through all of them would read thousands of times
/// what the file has.
#[test]
fn blocks_that_the_file_does_not_have_are_not_gone_through() {
    let shape = Shape { version: 3, cluster_bits: 16, order: 4, extended: false, lazy: false, size: 1 << 30 };
    let good = blank(shape);
    let at = u64::from_be_bytes(good[48..56].try_into().unwrap()) as usize;
    let block = u64::from_be_bytes(good[at..at + 8].try_into().unwrap());
    for (entry, said) in [(block, "several places"), (1 << 40, "beyond the end"), (0x0303_0303_0303_0200, "unaligned")] {
        let mut b = good.clone();
        b[at + 8..at + 65536].as_chunks_mut::<8>().0.iter_mut().for_each(|e| *e = entry.to_be_bytes());
        let begun = std::time::Instant::now();
        let m = Arc::new(Memory::from_vec(&b));
        let shorter = open(&m, true, false).unwrap().resize(1 << 20, Preallocation::Off).unwrap_err();
        assert!(shorter.corrupt && shorter.message().starts_with("Failed to discard unused refblocks"), "{shorter:?}");
        assert_eq!(m.to_vec()[24..32], good[24..32], "the size was changed before it was looked at");
        let wider = open(&Arc::new(Memory::from_vec(&b)), true, false).unwrap().amend(&Amend { refcount_bits: Some(64), ..Amend::default() }, &mut |_, _| {}).unwrap_err();
        assert!(wider.corrupt && wider.to_string().contains(said), "{entry:#x}: {wider:?}");
        assert!(begun.elapsed().as_secs() < 5, "{entry:#x}: {:?}", begun.elapsed());
    }
}

/// What cannot be freed because its place cannot be true is let go of all the same: it reads as zeros, and the rest goes on. To write there is refused.
#[test]
fn an_entry_that_is_nowhere_can_be_discarded_and_not_written() {
    let shape = Shape { version: 3, cluster_bits: 16, order: 4, extended: false, lazy: false, size: 1 << 20 };
    let m = Arc::new(Memory::from_vec(&blank(shape)));
    let i = open(&m, true, false).unwrap();
    i.write(0, &[7; 1 << 17]).unwrap();
    i.close().unwrap();
    let mut b = m.to_vec();
    let at = |b: &[u8], from: usize| (u64::from_be_bytes(b[from..from + 8].try_into().unwrap()) & OFFSET) as usize;
    let table = at(&b, at(&b, 40));
    let entry = u64::from_be_bytes(b[table..table + 8].try_into().unwrap());
    b[table..table + 8].copy_from_slice(&(entry | 0x2a00).to_be_bytes());
    let i = open(&Arc::new(Memory::from_vec(&b)), true, false).unwrap();
    i.discard(0, 1 << 17).unwrap();
    assert!(read(&i).iter().all(|&b| b == 0));
    i.close().unwrap();
    let e = open(&Arc::new(Memory::from_vec(&b)), true, false).unwrap().write(512, &[1; 512]).unwrap_err();
    assert_eq!(e.message(), format!("Data cluster offset {:#x} unaligned (guest offset: 0x200)", (entry & OFFSET) | 0x2a00));
}

/// A short image can be in a file that is very long and has nothing after it, and its table can say of every block that it is where none can be: what a check
/// says of that is not a line for each cluster that there could be.
#[test]
fn a_long_file_with_no_refcounts_is_checked_soon() {
    let shape = Shape { version: 3, cluster_bits: 14, order: 4, extended: true, lazy: false, size: 307_200 };
    let mut b = blank(shape);
    let at = u64::from_be_bytes(b[48..56].try_into().unwrap()) as usize;
    b[at..at + 16384].as_chunks_mut::<8>().0.iter_mut().for_each(|e| *e = 0x0303_0303_0303_0200u64.to_be_bytes());
    let m = Arc::new(Memory::from_vec(&b));
    // All the clusters that the table can count: 2048 blocks of 8192.
    m.set_len(1 << 38).unwrap();
    let begun = std::time::Instant::now();
    let mut lines = 0;
    let r = open(&m, false, true).unwrap().check(Fix::No, &mut |_| lines += 1).unwrap();
    assert_eq!(r.check_errors, 1 << 24);
    assert!(lines < 10_000, "{lines} lines");
    assert!(begun.elapsed().as_secs() < 20, "{:?}", begun.elapsed());
}

/// A snapshot that says that it takes 600 MiB of a file that has not even one, and a block of refcounts far beyond the end, for which the repair makes the file longer.
#[test]
fn a_repair_lets_go_only_of_what_the_file_had() {
    let shape = Shape { version: 3, cluster_bits: 9, order: 6, extended: false, lazy: false, size: 307_200 };
    let mut b = blank(shape);
    let refs = u64::from_be_bytes(b[48..56].try_into().unwrap()) as usize;
    b[refs + 8..refs + 16].copy_from_slice(&0x4000_0000u64.to_be_bytes());
    let at = b.len().next_multiple_of(512);
    b.resize(at + 512, 0);
    b[60..64].copy_from_slice(&1u32.to_be_bytes());
    b[64..72].copy_from_slice(&(at as u64).to_be_bytes());
    b[at + 36..at + 40].copy_from_slice(&(600u32 << 20).to_be_bytes());
    let m = Arc::new(Memory::from_vec(&b));
    let begun = std::time::Instant::now();
    let r = open(&m, true, true).unwrap().check(Fix::All, &mut |_| ()).unwrap();
    assert!(r.after.is_some_and(|a| a.is_clean()));
    assert!(begun.elapsed().as_secs() < 20, "{:?}", begun.elapsed());
    let i = open(&m, true, false).unwrap();
    assert_eq!(i.snapshots().len(), 1);
    i.write(0, &[1; 512]).unwrap();
    i.close().unwrap();
    assert!(open(&m, false, true).unwrap().check(Fix::No, &mut |_| ()).unwrap().is_clean());
}

/// A snapshot that ends in the cluster after the end of the file: nobody counted that one, and the check says it and puts it right.
#[test]
fn a_snapshot_that_ends_just_after_the_file_is_all_looked_at() {
    let shape = Shape { version: 3, cluster_bits: 9, order: 4, extended: false, lazy: false, size: 307_200 };
    let mut b = blank(shape);
    let at = b.len().next_multiple_of(512);
    b.resize(at + 4 * 512, 0);
    b[60..64].copy_from_slice(&1u32.to_be_bytes());
    b[64..72].copy_from_slice(&(at as u64).to_be_bytes());
    // 40 bytes and these are four clusters and a bit.
    b[at + 36..at + 40].copy_from_slice(&2048u32.to_be_bytes());
    let m = Arc::new(Memory::from_vec(&b));
    let mut said = Vec::new();
    let r = open(&m, true, true).unwrap().check(Fix::All, &mut |s| said.push(s.to_string())).unwrap();
    let after = format!("ERROR cluster {} refcount=0 reference=1", at / 512 + 4);
    assert!(said.contains(&after), "{said:?}");
    assert!(r.after.is_some_and(|a| a.is_clean()), "{said:?}");
    assert_eq!(open(&m, true, false).unwrap().snapshots().len(), 1);
}

/// Bitmaps that are all in the same clusters: each one is right by itself, and together they would take what they like.
#[test]
fn bitmaps_on_top_of_each_other_are_not_all_read() {
    let shape = Shape { version: 3, cluster_bits: 16, order: 4, extended: false, lazy: false, size: 1 << 40 };
    let m = Arc::new(Memory::from_vec(&blank(shape)));
    let i = open(&m, true, false).unwrap();
    // 32 clusters each one.
    for n in 0..40 {
        i.bitmap_change(&format!("b{n}"), &Change::Add { granularity: Some(65536) }).unwrap();
    }
    i.write(0, &[1; 512]).unwrap();
    i.close().unwrap();
    let mut b = m.to_vec();
    let e = open(&m, false, false).unwrap().header().bitmaps.unwrap();
    let number = |b: &[u8], at: usize| u64::from_be_bytes(b[at..at + 8].try_into().unwrap()) as usize;
    let (first, mut at) = (number(&b, e.directory_at as usize), e.directory_at as usize);
    // The first one has all its clusters in one place, and all the others are the first one.
    let cluster = number(&b, first) as u64;
    assert!(cluster != 0 && cluster.is_multiple_of(65536), "it has data in its first cluster");
    for n in 0..32 {
        b[first + n * 8..][..8].copy_from_slice(&cluster.to_be_bytes());
    }
    for _ in 0..e.count {
        b[at..at + 8].copy_from_slice(&(first as u64).to_be_bytes());
        let (name, extra) = (u16::from_be_bytes([b[at + 18], b[at + 19]]), u32::from_be_bytes(b[at + 20..at + 24].try_into().unwrap()));
        at += (24 + usize::from(name) + extra as usize).next_multiple_of(8);
    }
    let len = b.len() as i64;
    let m = Arc::new(Memory::from_vec(&b));
    let most = most_memory(|| {
        let i = open(&m, true, false).unwrap();
        i.write(1 << 30, &[2; 512]).unwrap();
        i.close().unwrap();
    });
    assert!(most <= 16 + (len >> 20) * 3, "{most} MiB for a file of {} MiB", len >> 20);
}

/// An L1 as long as one may be, with the same table of L2 in each of its places: to go through it would be a million times what the file has.
#[test]
fn one_table_in_every_place_is_not_gone_through() {
    let shape = Shape { version: 3, cluster_bits: 21, order: 4, extended: false, lazy: false, size: 1 << 61 };
    let mut b = blank(shape);
    let table = b.len().next_multiple_of(1 << 21);
    b.resize(table + (1 << 21), 0);
    let l1 = u64::from_be_bytes(b[40..48].try_into().unwrap()) as usize;
    b[l1..l1 + (32 << 20)].as_chunks_mut::<8>().0.iter_mut().for_each(|e| *e = (table as u64).to_be_bytes());
    let m = Arc::new(Memory::from_vec(&b));
    let begun = std::time::Instant::now();
    let i = open(&m, true, false).unwrap();
    for e in [i.snapshot_create("one", 0, 0).unwrap_err(), i.resize(1 << 30, Preallocation::Off).unwrap_err()] {
        assert!(format!("{e:?}").contains("on top of each other"), "{e:?}");
    }
    assert!(begun.elapsed().as_secs() < 20, "{:?}", begun.elapsed());
    assert_eq!(open(&m, false, false).unwrap().header().size, 1 << 61);
}

/// The same in the L1 of a snapshot: neither going back to it nor removing it goes through it, and nothing is written before that is known.
#[test]
fn a_snapshot_with_one_table_in_every_place_is_not_gone_through() {
    let shape = Shape { version: 3, cluster_bits: 21, order: 4, extended: false, lazy: false, size: 1 << 61 };
    let m = Arc::new(Memory::from_vec(&blank(shape)));
    let i = open(&m, true, false).unwrap();
    i.snapshot_create("one", 0, 0).unwrap();
    let l1 = i.snapshots()[0].l1_at as usize;
    i.close().unwrap();
    let mut b = m.to_vec();
    let table = b.len().next_multiple_of(1 << 21);
    b.resize(table + (1 << 21), 0);
    b[l1..l1 + (32 << 20)].as_chunks_mut::<8>().0.iter_mut().for_each(|e| *e = (table as u64).to_be_bytes());
    let m = Arc::new(Memory::from_vec(&b));
    let begun = std::time::Instant::now();
    let i = open(&m, true, false).unwrap();
    for e in [i.snapshot_apply("one").unwrap_err(), i.snapshot_delete("1", "one").unwrap_err()] {
        assert_eq!(e.code, crate::error::code::EFBIG, "{e:?}");
    }
    assert!(begun.elapsed().as_secs() < 20, "{:?}", begun.elapsed());
    assert_eq!(i.snapshots().len(), 1);
    drop(i);
    assert!(m.to_vec() == b, "something was written before it was refused");
}

/// A bitmap that cannot be what it says: the image is not opened, neither to read, and that takes no memory. A check can still look at it.
#[test]
fn a_bitmap_that_cannot_be_is_not_opened() {
    let shape = Shape { version: 3, cluster_bits: 16, order: 4, extended: false, lazy: false, size: 1 << 40 };
    let m = Arc::new(Memory::from_vec(&blank(shape)));
    let i = open(&m, true, false).unwrap();
    // 32 clusters: just what the disk needs.
    i.bitmap_change("b", &Change::Add { granularity: Some(65536) }).unwrap();
    i.close().unwrap();
    let at = open(&m, false, false).unwrap().header().bitmaps.unwrap().directory_at as usize;
    let with = |table: Option<u64>, entries: u32, in_use: bool| {
        let mut b = m.to_vec();
        if let Some(table) = table {
            b[at..at + 8].copy_from_slice(&table.to_be_bytes());
        }
        b[at + 8..at + 12].copy_from_slice(&entries.to_be_bytes());
        b[at + 15] |= u8::from(in_use);
        let m = Arc::new(Memory::from_vec(&b));
        m.set_len(1 << 40).unwrap();
        m
    };
    // One in use may be of before the disk changed its size.
    for (entries, in_use) in [(32, false), (33, false), (31, true)] {
        open(&with(None, entries, in_use), true, false).unwrap();
    }
    let cases = [(None, 31, false), (None, 0, true), (Some(0), 32, false), (Some((1 << 36) + 512), 32, false), (Some(1 << 36), 1 << 25, false), (Some(1 << 36), u32::MAX, true)];
    for (table, entries, in_use) in cases {
        let m = with(table, entries, in_use);
        let most = most_memory(|| {
            for write in [false, true] {
                let Err(e) = open(&m, write, false) else { panic!("{table:?} {entries} {in_use}: it was opened") };
                assert!(e.to_string().contains("Bitmap 'b' doesn't satisfy the constraints"), "{e}");
            }
        });
        assert!(most <= 32, "{entries}: {most} MiB");
        open(&m, false, true).unwrap();
    }
}

/// A longer disk with its room set apart over another that has something there: it is zeros for the guest, whatever there is in that room.
#[test]
fn room_set_apart_over_another_disk_says_that_it_is_zeros() {
    for extended in [false, true] {
        for how in [Preallocation::Metadata, Preallocation::Falloc, Preallocation::Full] {
            let shape = Shape { version: 3, cluster_bits: 16, order: 4, extended, lazy: false, size: 1 << 20 };
            let m = Arc::new(Memory::from_vec(&blank(shape)));
            let i = open(&m, true, false).unwrap();
            let below = Memory::from_vec(&vec![7; 8 << 20]);
            i.set_behind(Some(Arc::new(crate::raw::Raw::new(Arc::new(below), false).unwrap()))).unwrap();
            i.resize(4 << 20, how).unwrap();
            let s = i.status(1 << 20, 3 << 20).unwrap();
            assert!(s.zero && !s.data && s.at.is_some(), "{extended} {how:?}: {s:?}");
            i.write((2 << 20) + 512, &[1; 512]).unwrap();
            let mut b = vec![9; 4 << 20];
            i.read(0, &mut b).unwrap();
            assert!(b[..1 << 20].iter().all(|&b| b == 7) && b[(2 << 20) + 512..][..512] == [1; 512]);
            b[(2 << 20) + 512..][..512].fill(0);
            assert!(b[1 << 20..].iter().all(|&b| b == 0), "{extended} {how:?}");
            i.close().unwrap();
            assert!(open(&m, false, true).unwrap().check(Fix::No, &mut |_| ()).unwrap().is_clean());
        }
    }
}

/// The same full block of refcounts in every place of its table: whoever looks for room would read it as many times, and a check would say as many lines.
#[test]
fn one_full_block_in_every_place_is_not_gone_through() {
    let shape = Shape { version: 3, cluster_bits: 14, order: 4, extended: false, lazy: false, size: 1 << 30 };
    let mut b = blank(shape);
    let at = u64::from_be_bytes(b[48..56].try_into().unwrap()) as usize;
    let block = u64::from_be_bytes(b[at..at + 8].try_into().unwrap());
    b[at..at + 16384].as_chunks_mut::<8>().0.iter_mut().for_each(|e| *e = block.to_be_bytes());
    b[block as usize..][..16384].as_chunks_mut::<2>().0.iter_mut().for_each(|e| *e = [0, 1]);
    let m = Arc::new(Memory::from_vec(&b));
    let i = open(&m, true, false).unwrap();
    let e = i.write(0, &[1; 512]).unwrap_err();
    assert!(e.corrupt && format!("{e:?}").contains("several places"), "{e:?}");
    drop(i);
    // All that the table can count: 2048 blocks of 8192.
    let m = Arc::new(Memory::from_vec(&b));
    m.set_len(1 << 38).unwrap();
    let (mut lines, begun) = (0u64, std::time::Instant::now());
    let r = open(&m, false, true).unwrap().check(Fix::No, &mut |_| lines += 1).unwrap();
    assert!(r.leaks > (1 << 24) - 100, "{r:?}");
    assert!(lines < (1 << 20) + 100, "{lines} lines");
    assert!(begun.elapsed().as_secs() < 60, "{:?}", begun.elapsed());
}

/// A table of a bitmap that says that it has thousands of millions of entries, and many as long as they can be with nothing in them: the check of a file of a few
/// KiB ends soon.
#[test]
fn a_check_does_not_go_through_the_holes_of_the_tables_of_bitmaps() {
    let shape = Shape { version: 3, cluster_bits: 9, order: 4, extended: false, lazy: false, size: 1 << 20 };
    let m = Arc::new(Memory::from_vec(&blank(shape)));
    let i = open(&m, true, false).unwrap();
    for n in 0..200 {
        i.bitmap_change(&format!("b{n}"), &Change::Add { granularity: Some(512) }).unwrap();
    }
    i.close().unwrap();
    let e = open(&m, false, false).unwrap().header().bitmaps.unwrap();
    let mut b = m.to_vec();
    // 2^20 entries are 512 MiB of bitmap, which is all that there can be of one.
    for (entries, is_read) in [(1u32 << 20, true), (u32::MAX, false)] {
        let (mut at, mut hole) = (e.directory_at as usize, 1u64 << 30);
        for _ in 0..e.count {
            b[at..at + 8].copy_from_slice(&hole.to_be_bytes());
            b[at + 8..at + 12].copy_from_slice(&entries.to_be_bytes());
            hole += 8 << 20;
            let (name, extra) = (u16::from_be_bytes([b[at + 18], b[at + 19]]), u32::from_be_bytes(b[at + 20..at + 24].try_into().unwrap()));
            at += (24 + usize::from(name) + extra as usize).next_multiple_of(8);
        }
        let m = Arc::new(Memory::from_vec(&b));
        m.set_len(1 << 32).unwrap();
        let begun = std::time::Instant::now();
        let r = open(&m, false, true).unwrap().check(Fix::No, &mut |_| ());
        assert_eq!(r.is_ok(), is_read, "{entries}: {:?}", r.err());
        assert!(begun.elapsed().as_secs() < 20, "{entries}: {:?}", begun.elapsed());
    }
}

/// Bitmaps whose clusters are all holes of a file that says that it is very long, and tables of theirs that would be longer than the file has anything.
#[test]
fn bitmaps_in_the_holes_of_a_file_take_no_memory() {
    let shape = Shape { version: 3, cluster_bits: 16, order: 4, extended: false, lazy: false, size: 1 << 40 };
    let m = Arc::new(Memory::from_vec(&blank(shape)));
    let i = open(&m, true, false).unwrap();
    // 256 MiB each one.
    for n in 0..20 {
        i.bitmap_change(&format!("b{n}"), &Change::Add { granularity: Some(512) }).unwrap();
    }
    i.close().unwrap();
    let e = open(&m, false, false).unwrap().header().bitmaps.unwrap();
    let mut b = m.to_vec();
    let mut entries = Vec::new();
    let (mut at, mut hole) = (e.directory_at as usize, 1u64 << 36);
    for _ in 0..e.count {
        entries.push(at);
        let table = u64::from_be_bytes(b[at..at + 8].try_into().unwrap()) as usize;
        for n in 0..4096 {
            b[table + n * 8..][..8].copy_from_slice(&hole.to_be_bytes());
            hole += 65536;
        }
        let (name, extra) = (u16::from_be_bytes([b[at + 18], b[at + 19]]), u32::from_be_bytes(b[at + 20..at + 24].try_into().unwrap()));
        at += (24 + usize::from(name) + extra as usize).next_multiple_of(8);
    }
    let m = Arc::new(Memory::from_vec(&b));
    m.set_len(1 << 40).unwrap();
    let most = most_memory(|| {
        let i = open(&m, true, false).unwrap();
        i.write(1 << 30, &[2; 512]).unwrap();
        i.close().unwrap();
    });
    assert!(most <= 64, "{most} MiB");
    // Now all of them say that they have the same 8 million entries, that no bitmap has.
    for at in entries {
        b[at..at + 8].copy_from_slice(&(1u64 << 36).to_be_bytes());
        b[at + 8..at + 12].copy_from_slice(&(1u32 << 23).to_be_bytes());
    }
    let m = Arc::new(Memory::from_vec(&b));
    m.set_len(1 << 40).unwrap();
    let e = open(&m, false, true).unwrap().check(Fix::No, &mut |_| ()).unwrap_err();
    assert!(format!("{e:?}").contains("constraints"), "{e:?}");
}

/// The image that is being tried.
static NOW: std::sync::Mutex<(usize, u64)> = std::sync::Mutex::new((0, 0));

#[test]
fn nothing_that_an_image_says_is_believed() {
    let rounds = std::env::var("OXHIVE_ROUNDS").ok().and_then(|n| n.parse().ok()).unwrap_or(400);
    // Whoever makes us work for ever has won too.
    std::thread::spawn(|| {
        loop {
            std::thread::sleep(std::time::Duration::from_secs(1));
            let (what, since) = *DOING.lock().unwrap_or_else(|e| e.into_inner());
            if since.is_some_and(|s| s.elapsed().as_secs() > 60) {
                eprintln!("shape and round {:?}: {what} does not end", *NOW.lock().unwrap());
                std::process::exit(1);
            }
        }
    });
    for (n, shape) in [SHAPES[0], SHAPES[1], SHAPES[3], SHAPES[4]].into_iter().enumerate() {
        let base = cuts::used(shape);
        let cluster = 1u64 << shape.cluster_bits;
        for round in 0..rounds {
            let mut dice = Dice::new(n as u64 * 1_000_000 + round);
            let mut b = base.clone();
            for _ in 0..1 + dice.n(4) {
                // The tables are at the beginning, and the header is worth more than the rest.
                let end = [112, cluster, 5 * cluster, b.len() as u64][dice.n(4) as usize].min(b.len() as u64);
                let at = dice.n(end) as usize;
                match dice.n(4) {
                    0 => b[at] ^= 1 << dice.n(8),
                    1 => b[at] = dice.n(256) as u8,
                    2 => {
                        let at = at & !7;
                        if let Some(b) = b.get_mut(at..at + 8) {
                            let n = [0, u64::MAX, dice.n(64) * cluster, 1 << dice.n(64), dice.n(1 << 32) << 24][dice.n(5) as usize];
                            b.copy_from_slice(&n.to_be_bytes());
                        }
                    }
                    _ => {
                        let (from, len) = (dice.n(b.len() as u64) as usize & !7, 8 << dice.n(6));
                        if from + len <= b.len() && (at & !7) + len <= b.len() {
                            b.copy_within(from..from + len, at & !7);
                        }
                    }
                }
            }
            *NOW.lock().unwrap() = (n, round);
            let mut done = Ok(());
            let most = most_memory(|| done = std::panic::catch_unwind(|| all_of_it(&b)));
            assert!(done.is_ok(), "shape {n}, round {round}");
            assert!(most <= CEILING, "shape {n}, round {round}: {most} MiB");
        }
    }
    DOING.lock().unwrap().1 = None;
}

/// Rule 7 and 8 of `docs/engine-specs/must-not.md`: each number that an image says, one by one, at each of its edges. The dice above may not get to one of them.
#[test]
fn each_number_of_an_image_at_its_edges() {
    let m = Arc::new(Memory::from_vec(&cuts::used(SHAPES[0])));
    let i = open(&m, true, false).unwrap();
    i.bitmap_change("b", &Change::Add { granularity: Some(512) }).unwrap();
    i.write(0, &[9; 5000]).unwrap();
    i.close().unwrap();
    let (base, h) = (m.to_vec(), open(&m, false, false).unwrap().header());
    let bitmaps = h.bitmaps.clone().expect("it has a bitmap");
    assert!(h.snapshots > 0);
    let number = |at: usize, width: usize| base[at..at + width].iter().fold(0u64, |n, b| n << 8 | u64::from(*b));
    // Where each one is, and its bytes.
    let mut all: Vec<(usize, usize)> = [8, 24, 40, 48, 64, 72, 80, 88].map(|at| (at, 8)).to_vec();
    all.extend([4, 16, 20, 32, 36, 56, 60, 96, 100].map(|at| (at, 4)));
    // The first two extensions of the header: the kind and the length of each.
    let first = number(100, 4) as usize;
    let mut at = first;
    for _ in 0..2 {
        all.extend([(at, 4), (at + 4, 4)]);
        at += 8 + (number(at + 4, 4) as usize).next_multiple_of(8);
    }
    let bitmaps_say = (first..h.cluster() as usize).step_by(8).find(|&at| number(at, 4) == 0x2385_2875).expect("its extension");
    all.extend([(bitmaps_say + 8, 4), (bitmaps_say + 16, 8), (bitmaps_say + 24, 8)]);
    let snapshot = h.snapshots_at as usize;
    all.extend([(0, 8), (8, 4), (12, 2), (14, 2), (32, 4), (36, 4), (40, 8), (48, 8)].map(|(at, width)| (snapshot + at, width)));
    let bitmap = bitmaps.directory_at as usize;
    all.extend([(0, 8), (8, 4), (12, 4), (16, 1), (17, 1), (18, 2), (20, 4)].map(|(at, width)| (bitmap + at, width)));
    // One entry of each table: L1, L2, refcounts, a block of them, and a bitmap.
    let l1 = (h.l1_at as usize..).step_by(8).find(|&at| number(at, 8) != 0).expect("it has data");
    let refs = h.reftable_at as usize;
    all.extend([l1, (number(l1, 8) & 0x00ff_ffff_ffff_fe00) as usize, refs, number(refs, 8) as usize, number(bitmap, 8) as usize].map(|at| (at, 8)));
    let mut slowest = (0, 0, 0);
    for (at, width) in all {
        let (was, top) = (number(at, width), u64::MAX >> (64 - 8 * width));
        let edges = [0, 1, was.wrapping_sub(1), was + 1, was.wrapping_mul(2), was | 1 << (8 * width - 1), top >> 1, top.wrapping_sub(511), top - 7, top - 1, top, base.len() as u64, base.len() as u64 - 1];
        for n in edges.map(|n| n & top) {
            let mut b = base.clone();
            b[at..at + width].copy_from_slice(&n.to_be_bytes()[8 - width..]);
            let begun = std::time::Instant::now();
            let mut done = Ok(());
            let most = most_memory(|| done = std::panic::catch_unwind(|| all_of_it(&b)));
            assert!(done.is_ok(), "{width} bytes at {at:#x} say {n:#x}");
            assert!(most <= CEILING, "{width} bytes at {at:#x} say {n:#x}: {most} MiB");
            slowest = slowest.max((begun.elapsed().as_millis(), at, n));
        }
    }
    println!("the slowest: {} ms, with {:#x} at {:#x}", slowest.0, slowest.2, slowest.1);
    // The file is small, and what it says is not to cost more than what it has.
    assert!(slowest.0 < 10_000, "{slowest:?}");
}

/// The images with which the fuzz found a fault, by what they have in them: the length, and the numbers of 8 bytes from each place on.
type Found = (usize, &'static [(usize, &'static [u64])]);
const FOUND: [Found; 1] = [
    // The list of snapshots, the bitmaps and the table of L2 are after the end of the file, and so is one block of refcounts.
    (
        10926,
        &[
            (0x0, &[0x514649fb00000003, 0, 9, 0x4b000, 0xa, 0x600, 0x200, 0x100000001, 0x3000, 0, 0, 1, 0x400000070, 0]),
            (0x70, &[0x2385287500000018, 0x200000000, 0x40, 0x5000]),
            (0x200, &[0x400]),
            (0x308, &[0x8000000]),
            (0x400, &[0x1000100010001, 0x1000200020001, 0x1000200020002, 0x2000100010001, 0x1000100010002, 0x2000200020001, 0x1000100010001, 0x1000100010001, 0x1000100010001, 1, 0x1000000000000]),
            (0x600, &[0x8000000000003200]),
            (0x7b8, &[0x100000]),
        ],
    ),
];

#[test]
fn what_the_fuzz_found() {
    for (n, (len, parts)) in FOUND.into_iter().enumerate() {
        println!("found {n}");
        let mut b = vec![0; len];
        for (at, numbers) in parts {
            for (i, x) in numbers.iter().enumerate() {
                b[at + i * 8..][..8].copy_from_slice(&x.to_be_bytes());
            }
        }
        all_of_it(&b);
    }
}

/// A drive that says that it wrote, and one time it did not.
struct Deaf {
    memory: Memory,
    left: AtomicU64,
}

impl Bytes for Deaf {
    fn len(&self) -> Result<u64> {
        self.memory.len()
    }
    fn read(&self, at: u64, into: &mut [u8]) -> Result<()> {
        self.memory.read(at, into)
    }
    fn write(&self, at: u64, from: &[u8]) -> Result<()> {
        if self.left.fetch_sub(1, Relaxed) == 0 { Ok(()) } else { self.memory.write(at, from) }
    }
    fn zero(&self, at: u64, len: u64, how: Zeros) -> Result<()> {
        self.memory.zero(at, len, how)
    }
    fn discard(&self, at: u64, len: u64) -> Result<()> {
        self.memory.discard(at, len)
    }
    fn set_len(&self, len: u64) -> Result<()> {
        self.memory.set_len(len)
    }
    fn reserve(&self, from: u64, len: u64, written: bool) -> Result<()> {
        self.memory.reserve(from, len, written)
    }
    fn sync(&self) -> Result<()> {
        self.memory.sync()
    }
    fn stretch(&self, at: u64, len: u64) -> Result<(Stretch, u64)> {
        self.memory.stretch(at, len)
    }
    fn stored(&self) -> Option<u64> {
        self.memory.stored()
    }
    fn name(&self) -> &str {
        "deaf"
    }
}

/// Whatever write of a repair is lost without a word, the repair does not say that the image is right when it is not.
#[test]
fn a_repair_looks_at_what_it_wrote() {
    for shape in [SHAPES[0], SHAPES[3], SHAPES[5]] {
        let cluster = 1usize << shape.cluster_bits;
        let (base, mut caught) = (cuts::used(shape), 0);
        for (name, at, len) in [("the block", 2 * cluster, cluster), ("the table", cluster, cluster), ("half a block", 2 * cluster + cluster / 2, cluster / 2)] {
            let mut bad = base.clone();
            bad[at..at + len].fill(0);
            for n in 0..10_000 {
                let deaf = Arc::new(Deaf { memory: Memory::from_vec(&bad), left: AtomicU64::new(n) });
                let i = Image::open(deaf.clone(), Open { write: true, check: true, cache: 1 << 20, unmap: true }, &|_| Ok(Parts::default())).unwrap();
                let says = i.check(Fix::All, &mut |_| ()).is_ok_and(|r| r.is_clean());
                // Before it is closed, which has nothing left to write.
                let (is, said) = check(&Arc::new(Memory::from_vec(&deaf.memory.to_vec())), Fix::No);
                let is = is.is_ok_and(|r| r.is_clean());
                assert!(is || !says, "{name} of {shape:?}, write {n}: {said:#?}");
                caught += u32::from(!says);
                if deaf.left.load(Relaxed) < u64::MAX / 2 {
                    // There were not so many.
                    assert!(says, "{name} of {shape:?}: {said:#?}");
                    break;
                }
            }
        }
        assert!(caught > 0, "{shape:?}: no write that was lost made any difference");
    }
}

/// A file of holes costs nothing to whoever sends it, so its length alone must not cost us anything.
#[test]
fn a_file_that_says_that_it_is_huge_is_no_work() {
    let shape = Shape { version: 3, cluster_bits: 16, order: 4, extended: false, lazy: false, size: 4 << 20 };
    let m = Arc::new(Memory::from_vec(&cuts::used(shape)));
    // The end of what a file can have. In walks of one cluster it would take days.
    m.set_len(1 << 62).unwrap();
    let begun = std::time::Instant::now();
    let _ = check(&m, Fix::No);
    let i = open(&m, true, false).unwrap();
    let before = read(&i);
    i.write(0, &[1; 70_000]).unwrap();
    i.zero(1 << 20, 1 << 20, Zeros { unmap: true, fast: false }).unwrap();
    i.discard(0, 1 << 16).unwrap();
    for at in (0..i.len()).step_by(1 << 16) {
        i.status(at, 1 << 16).unwrap();
    }
    i.resize(3 << 20, Preallocation::Off).unwrap();
    assert!(m.len().unwrap() < 64 << 20, "what is free at the end goes back");
    i.close().unwrap();
    assert!(read(&i)[2 << 20..] == before[2 << 20..3 << 20]);
    assert!(begun.elapsed().as_secs() < 60);
    clean(&m, "short again");
}
