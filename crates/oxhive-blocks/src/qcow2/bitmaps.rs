// Public: docs/interop/qcow2.txt of QEMU, the description of the format
// Own
//! The bitmaps that an image keeps: which parts of the disk have changed since each of them was begun. A backup trusts them, so one that may have missed a write
//! is worse than none. While an image can be written, those that follow the writes say in the file that they are in use; if the power goes, they still say so,
//! and nobody trusts them again.
//!
//! The list goes to a new place each time that it changes, and one write of the header switches to it, as with the snapshots.

use super::Image;
use super::format::{BitmapsExtension, Header, MAX_BITMAPS, OFFSET, autoclear};
use super::tables::{Steps, Tables, bytes_of, held};
use crate::bytes::{Bytes, Stretch};
use crate::error::code::*;
use crate::{Error, Result};
use std::sync::atomic::{AtomicBool, Ordering::*};
use std::sync::{Mutex, MutexGuard};

const IN_USE: u32 = 1;
const AUTO: u32 = 2;
/// Its extra data can be ignored.
const EXTRA_OK: u32 = 4;
/// Bytes of an entry of the directory before its extra data and its name.
const FIXED: usize = 24;
const MAX_NAME: usize = 1023;
/// Bytes of one bitmap, at most.
const MAX_BYTES: u64 = 512 << 20;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BitmapInfo {
    pub name: String,
    pub granularity: u64,
    pub in_use: bool,
    pub auto: bool,
}

/// An entry of the directory.
#[derive(Clone, Debug, PartialEq)]
struct Entry {
    table_at: u64,
    entries: u32,
    flags: u32,
    kind: u8,
    granularity_bits: u8,
    extra: Vec<u8>,
    name: Vec<u8>,
    /// Where it is in the directory of the file.
    at: u64,
}

impl Entry {
    fn info(&self) -> BitmapInfo {
        BitmapInfo {
            name: String::from_utf8_lossy(&self.name).into_owned(),
            granularity: 1u64.checked_shl(self.granularity_bits.into()).unwrap_or(0),
            in_use: self.flags & IN_USE != 0,
            auto: self.flags & AUTO != 0,
        }
    }

    /// What this program knows, and yet cannot be: whoever opened the disk to write would leave without following a bitmap that somebody trusts.
    fn fits(&self, h: &Header) -> Result<()> {
        if !self.known() {
            return Ok(());
        }
        let bytes = u64::from(self.entries) * h.cluster();
        let placed = self.table_at != 0 && self.table_at.is_multiple_of(h.cluster());
        // One in use may be as it was before the disk changed its size. With at most 2^32 bits of 2^31 bytes, the product fits.
        let covers = || self.flags & IN_USE != 0 || h.size <= (bytes * 8) << self.granularity_bits;
        if placed && self.entries != 0 && self.name.len() <= MAX_NAME && bytes <= MAX_BYTES && covers() {
            return Ok(());
        }
        Err(Error::invalid(format!("Bitmap '{}' doesn't satisfy the constraints", String::from_utf8_lossy(&self.name))))
    }

    /// Whether it can be trusted.
    fn usable(&self) -> Result<()> {
        if self.known() && self.flags & IN_USE == 0 {
            return Ok(());
        }
        Err(Error::invalid(format!("Bitmap '{}' is inconsistent and cannot be used", String::from_utf8_lossy(&self.name))))
    }

    /// Whether this program knows all that it says.
    fn known(&self) -> bool {
        self.kind == 1 && (9..=31).contains(&self.granularity_bits) && self.flags & !(IN_USE | AUTO | EXTRA_OK) == 0 && (self.extra.is_empty() || self.flags & EXTRA_OK != 0)
    }
}

fn directory(h: &Header, file: &dyn Bytes) -> Result<Vec<Entry>> {
    let Some(e) = &h.bitmaps else { return Ok(Vec::new()) };
    // The header has been checked: at most 64 MiB. What the file does not have is not made up.
    if e.directory_at.saturating_add(e.directory_size) > file.len()?.next_multiple_of(h.cluster()) {
        return Err(Error::invalid("The bitmap directory is beyond the end of the file"));
    }
    let mut d = vec![0; e.directory_size as usize];
    file.read(e.directory_at, &mut d)?;
    let mut list = Vec::new();
    let mut at = 0;
    for i in 0..e.count {
        let bad = || Error::invalid(format!("Bitmap directory entry {i} is corrupted"));
        let b = d.get(at..at + FIXED).ok_or_else(bad)?;
        let n32 = |i: usize| u32::from_be_bytes(b[i..i + 4].try_into().expect("four bytes"));
        let name = usize::from(u16::from_be_bytes([b[18], b[19]]));
        let rest = at + FIXED + n32(20) as usize;
        list.push(Entry {
            table_at: u64::from_be_bytes(b[..8].try_into().expect("eight bytes")),
            entries: n32(8),
            flags: n32(12),
            kind: b[16],
            granularity_bits: b[17],
            extra: d.get(at + FIXED..rest).ok_or_else(bad)?.to_vec(),
            name: d.get(rest..rest + name).ok_or_else(bad)?.to_vec(),
            at: e.directory_at + at as u64,
        });
        at = (rest + name).next_multiple_of(8);
    }
    Ok(list)
}

/// A stretch of a bitmap: what one cluster of the file has of it.
#[derive(Clone, Debug, PartialEq)]
enum Part {
    None,
    All,
    Some(Box<[u8]>),
}

#[derive(Clone, Debug)]
struct Bits {
    granularity_bits: u32,
    /// Bytes of a part.
    size: usize,
    parts: Vec<Part>,
}

/// What the bitmaps that are loaded together may still take.
struct Room {
    /// Of the file, that no other bitmap has taken. Without that, many bitmaps could have the same clusters, and take any amount of memory.
    file: u64,
    /// Of memory. A file can be as long as it likes with nothing in it, so its length is not enough.
    memory: u64,
}

impl Room {
    fn of(h: &Header, file: &dyn Bytes) -> Result<Self> {
        // The largest bitmap that there is, twice, in any file.
        Ok(Self { file: file.len()?.next_multiple_of(h.cluster()), memory: held(file)?.saturating_mul(4).saturating_add(2 * MAX_BYTES) })
    }

    /// `false`: there is not so much.
    fn take(&mut self, file: u64, memory: u64) -> bool {
        let (Some(f), Some(m)) = (self.file.checked_sub(file), self.memory.checked_sub(memory)) else { return false };
        (self.file, self.memory) = (f, m);
        true
    }
}

/// Clusters of a bitmap of that granularity.
fn parts_of(h: &Header, granularity_bits: u32) -> Result<usize> {
    let bytes = h.size.div_ceil(1 << granularity_bits).div_ceil(8);
    if bytes > MAX_BYTES {
        return Err(Error::invalid("The disk is too large for a bitmap of that granularity"));
    }
    Ok(bytes.div_ceil(h.cluster()) as usize)
}

impl Bits {
    fn new(h: &Header, granularity_bits: u32) -> Result<Self> {
        Ok(Self { granularity_bits, size: h.cluster() as usize, parts: vec![Part::None; parts_of(h, granularity_bits)?] })
    }

    fn load(h: &Header, file: &dyn Bytes, e: &Entry, room: &mut Room) -> Result<Self> {
        let parts = parts_of(h, e.granularity_bits.into())?;
        let bad = |what: &str| Error::invalid(format!("Bitmap '{}' is corrupted: {what}", String::from_utf8_lossy(&e.name)));
        if e.entries as usize != parts || !e.table_at.is_multiple_of(h.cluster()) || e.table_at > i64::MAX as u64 / 2 {
            return Err(bad("its table cannot be"));
        }
        let mut take = |file: u64, memory: u64| if room.take(file, memory) { Ok(()) } else { Err(bad("the file does not have so much")) };
        take(u64::from(e.entries) * 8, (parts * size_of::<Part>()) as u64)?;
        let mut bits = Self::new(h, e.granularity_bits.into())?;
        let mut table = vec![0; e.entries as usize * 8];
        file.read(e.table_at, &mut table)?;
        let len = file.len()?;
        for (part, b) in bits.parts.iter_mut().zip(table.as_chunks::<8>().0) {
            let n = u64::from_be_bytes(*b);
            let at = n & OFFSET;
            *part = match n {
                0 => Part::None,
                1 => Part::All,
                _ if n != at || !at.is_multiple_of(h.cluster()) || at >= len => return Err(bad("an entry of its table cannot be")),
                _ => {
                    take(bits.size as u64, bits.size as u64)?;
                    let mut b = vec![0; bits.size].into_boxed_slice();
                    file.read(at, &mut b)?;
                    if b.iter().all(|&b| b == 0) { Part::None } else { Part::Some(b) }
                }
            };
        }
        Ok(bits)
    }

    /// Those bytes of the disk have changed. Yes: it did not say so already.
    fn set(&mut self, at: u64, len: u64) -> bool {
        let mut more = false;
        let (mut from, end) = (at >> self.granularity_bits, ((at + len - 1) >> self.granularity_bits) + 1);
        let per = self.size as u64 * 8;
        while from < end {
            let to = end.min((from / per + 1) * per);
            let Some(part) = self.parts.get_mut((from / per) as usize) else { return more };
            if to - from == per {
                more |= !matches!(part, Part::All);
                *part = Part::All;
            }
            if matches!(part, Part::None) {
                *part = Part::Some(vec![0; self.size].into_boxed_slice());
            }
            if let Part::Some(b) = part {
                let (mut i, last) = ((from % per) as usize, ((to - 1) % per) as usize);
                while i <= last {
                    if i.is_multiple_of(8) && last - i >= 7 {
                        more |= b[i / 8] != 0xff;
                        b[i / 8] = 0xff;
                        i += 8;
                    } else {
                        more |= b[i / 8] >> (i % 8) & 1 == 0;
                        b[i / 8] |= 1 << (i % 8);
                        i += 1;
                    }
                }
            }
            from = to;
        }
        more
    }

    /// Nothing is said of what is after the end of the disk.
    fn end_at(&mut self, size: u64) {
        let end = size.div_ceil(1 << self.granularity_bits);
        let bits = (end % (self.size as u64 * 8)) as usize;
        if bits == 0 {
            return;
        }
        if let Some(Part::Some(b)) = self.parts.last_mut() {
            b[bits.div_ceil(8)..].fill(0);
            if !bits.is_multiple_of(8) {
                b[bits / 8] &= (1 << (bits % 8)) - 1;
            }
        }
    }

    fn get(&self, at: u64) -> bool {
        let n = at >> self.granularity_bits;
        let per = self.size as u64 * 8;
        match self.parts.get((n / per) as usize) {
            Some(Part::All) => true,
            Some(Part::Some(b)) => b[(n % per / 8) as usize] >> (n % 8) & 1 != 0,
            _ => false,
        }
    }

    /// Adds what another one has, of any granularity, up to the end of a disk of `size`.
    fn merge(&mut self, other: &Self, size: u64) {
        let step = 1u64 << other.granularity_bits;
        let whole = step * other.size as u64 * 8;
        for (i, part) in other.parts.iter().enumerate() {
            let from = i as u64 * whole;
            if from >= size {
                return;
            }
            match part {
                Part::None => {}
                Part::All => {
                    self.set(from, whole.min(size - from));
                }
                Part::Some(b) => {
                    for (j, _) in b.iter().enumerate().filter(|(_, b)| **b != 0) {
                        for at in (0..8).map(|k| from + (j as u64 * 8 + k) * step).filter(|&at| at < size && other.get(at)) {
                            self.set(at, step.min(size - at));
                        }
                    }
                }
            }
        }
    }

    /// Writes it in new places. Returns those of its table: (offset, entries).
    fn store(&self, t: &mut Tables, file: &dyn Bytes, places: &mut Vec<(u64, u64)>) -> Result<(u64, u32)> {
        let before = places.len();
        self.store_parts(t, file, places).inspect_err(|_| {
            for (at, len) in places.drain(before..) {
                t.undo(file, at, len);
            }
        })
    }

    fn store_parts(&self, t: &mut Tables, file: &dyn Bytes, places: &mut Vec<(u64, u64)>) -> Result<(u64, u32)> {
        let mut table = Vec::with_capacity(self.parts.len());
        for part in &self.parts {
            table.push(match part {
                Part::None => 0,
                Part::All => 1,
                Part::Some(b) if b.iter().all(|&b| b == 0) => 0,
                Part::Some(b) => new_place(t, file, b, places)?,
            });
        }
        Ok((new_place(t, file, &bytes_of(&table), places)?, table.len() as u32))
    }
}

fn new_place(t: &mut Tables, file: &dyn Bytes, b: &[u8], places: &mut Vec<(u64, u64)>) -> Result<u64> {
    if b.is_empty() {
        return Ok(0);
    }
    let at = t.allocate(file, (b.len() as u64).div_ceil(t.header.cluster()))?;
    places.push((at, b.len() as u64));
    t.overlap(file, at, b.len() as u64)?;
    file.write(at, b)?;
    Ok(at)
}

/// What a bitmap takes in the file: its table and its clusters.
fn taken(h: &Header, file: &dyn Bytes, e: &Entry) -> Result<Vec<(u64, u64)>> {
    let len = u64::from(e.entries) * 8;
    let end = file.len()?.next_multiple_of(h.cluster());
    if e.table_at.saturating_add(len) > end || !e.table_at.is_multiple_of(h.cluster()) {
        return Err(Error::invalid(format!("Bitmap '{}' is corrupted", String::from_utf8_lossy(&e.name))));
    }
    // Its size is what the image says, and most of it may be a hole.
    Steps::of(file)?.take(e.entries.into())?;
    let mut b = vec![0; len.min(65536) as usize];
    let mut v = vec![(e.table_at, len)];
    for from in (0..len).step_by(65536) {
        let b = &mut b[..(len - from).min(65536) as usize];
        file.read(e.table_at + from, b)?;
        v.extend(b.as_chunks::<8>().0.iter().map(|b| u64::from_be_bytes(*b) & OFFSET).filter(|&at| at != 0).map(|at| (at, h.cluster())));
    }
    v.retain(|p| p.1 > 0);
    Ok(v)
}

/// Another list in the place of the one that the header has. `new` is where what it points to was put, and goes away if it fails; `old`, what nobody will
/// point to after it.
fn publish(t: &mut Tables, file: &dyn Bytes, list: &[Entry], mut new: Vec<(u64, u64)>, old: Vec<(u64, u64)>) -> Result<()> {
    let before = t.header.bitmaps.clone();
    let mut pointed = false;
    let mut go = || {
        let mut b = Vec::new();
        for e in list {
            b.extend(e.table_at.to_be_bytes());
            b.extend(e.entries.to_be_bytes());
            b.extend(e.flags.to_be_bytes());
            b.extend([e.kind, e.granularity_bits]);
            b.extend((e.name.len() as u16).to_be_bytes());
            b.extend((e.extra.len() as u32).to_be_bytes());
            b.extend(&e.extra);
            b.extend(&e.name);
            b.resize(b.len().next_multiple_of(8), 0);
        }
        let directory_at = new_place(t, file, &b, &mut new)?;
        t.commit(file)?;
        t.header.bitmaps = (!list.is_empty()).then_some(BitmapsExtension { count: list.len() as u32, directory_size: b.len() as u64, directory_at });
        t.header.autoclear = t.header.autoclear & !autoclear::BITMAPS | if list.is_empty() { 0 } else { autoclear::BITMAPS };
        let b = t.header.encode()?;
        pointed = true;
        switch_header(t, file, &b)
    };
    if let Err(e) = go() {
        t.header.bitmaps = before;
        if t.header.bitmaps.is_some() {
            t.header.autoclear |= autoclear::BITMAPS;
        } else {
            t.header.autoclear &= !autoclear::BITMAPS;
        }
        if !pointed {
            for (at, len) in new {
                t.undo(file, at, len);
            }
        }
        return Err(e);
    }
    if let Some(e) = before {
        t.release(e.directory_at, e.directory_size);
    }
    for (at, len) in old {
        t.release(at, len);
    }
    t.commit(file)
}

/// The header, as if with one write. A drive writes a sector whole or not at all: if the changes are in more than one, the image says meanwhile that it has no
/// bitmaps that can be trusted, and at worst they are lost.
fn switch_header(t: &Tables, file: &dyn Bytes, new: &[u8]) -> Result<()> {
    let mut old = vec![0; new.len()];
    file.read(0, &mut old)?;
    let changed: Vec<usize> = (0..new.len() / 512).filter(|i| old[i * 512..][..512] != new[i * 512..][..512]).collect();
    if let [one] = changed[..] {
        file.write(one as u64 * 512, &new[one * 512..][..512])?;
        return file.sync();
    }
    if changed.is_empty() {
        return Ok(());
    }
    file.write(88, &(t.header.autoclear & !autoclear::BITMAPS).to_be_bytes())?;
    file.sync()?;
    file.write(512, &new[512..])?;
    file.sync()?;
    file.write(0, &new[..512])?;
    file.sync()
}

fn write_flags(file: &dyn Bytes, e: &Entry) -> Result<()> {
    file.write(e.at + 12, &e.flags.to_be_bytes())
}

struct Loaded {
    name: Vec<u8>,
    bits: Bits,
    changed: bool,
    /// It takes note of the writes. The others are here only because the disk has another size.
    follows: bool,
}

/// Those that follow the writes of an open image.
#[derive(Default)]
pub(crate) struct Live {
    begun: AtomicBool,
    any: AtomicBool,
    list: Mutex<Vec<Loaded>>,
}

impl Live {
    fn lock(&self) -> MutexGuard<'_, Vec<Loaded>> {
        self.list.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn begun(&self) -> bool {
        self.begun.load(Acquire)
    }

    /// Before the first write to the disk: brings to memory those that are enabled, and says in the file that they are in use.
    pub fn begin(&self, t: &Tables, file: &dyn Bytes) -> Result<()> {
        if self.begun() {
            return Ok(());
        }
        self.lock().clear();
        self.load(t, file, false)
    }

    /// Before the disk has another size: those that follow nothing have to change too.
    pub fn begin_all(&self, t: &Tables, file: &dyn Bytes) -> Result<()> {
        if directory(&t.header, file)?.iter().any(|e| !e.known() && e.flags & IN_USE == 0) {
            return Err(Error::new(ENOTSUP, "Cannot resize an image with bitmaps of an unknown kind"));
        }
        self.begin(t, file)?;
        self.load(t, file, true)
    }

    fn load(&self, t: &Tables, file: &dyn Bytes, all: bool) -> Result<()> {
        let mut list = self.lock();
        let mut said = false;
        let mut room = Room::of(&t.header, file)?;
        for mut e in directory(&t.header, file)? {
            if (e.flags & AUTO == 0 && !all) || e.flags & IN_USE != 0 {
                continue;
            }
            // One that cannot be read is not followed, so nobody may trust it after a write.
            if e.known() {
                match Bits::load(&t.header, file, &e, &mut room) {
                    Ok(bits) => list.push(Loaded { name: e.name.clone(), bits, changed: false, follows: e.flags & AUTO != 0 }),
                    Err(e) => crate::error::warn(e),
                }
            }
            e.flags |= IN_USE;
            write_flags(file, &e)?;
            said = true;
        }
        // Without bitmaps there is nothing to say, and no wait for the drive.
        if said {
            file.sync()?;
        }
        self.any.store(!list.is_empty(), Release);
        self.begun.store(true, Release);
        Ok(())
    }

    /// Something changes in those bytes of the disk. It is said before the write is answered.
    pub fn mark(&self, at: u64, len: u64) {
        if len == 0 || !self.any.load(Acquire) {
            return;
        }
        for l in self.lock().iter_mut().filter(|l| l.follows) {
            l.changed |= l.bits.set(at, len);
        }
    }

    /// The whole disk is another one, maybe of another size.
    pub fn all_changed(&self, h: &Header) {
        // One that does not fit any more is not followed, and stays as one that nobody trusts.
        self.lock().retain_mut(|l| {
            let Ok(new) = Bits::new(h, l.bits.granularity_bits) else { return false };
            l.bits = new;
            l.bits.parts.fill(Part::All);
            l.changed = true;
            true
        });
    }

    /// The disk has another size, and nothing has been written in what is new. It is noted all the same: if the disk was shorter for a while, what was there
    /// is zeros now, and nothing else would say so.
    pub fn resized(&self, h: &Header, old: u64) {
        self.lock().retain_mut(|l| {
            let Ok(new) = Bits::new(h, l.bits.granularity_bits) else { return false };
            l.bits.parts.resize(new.parts.len(), Part::None);
            if h.size < old {
                l.bits.end_at(h.size);
            } else if l.follows && h.size > old {
                l.bits.set(old, h.size - old);
            }
            l.changed = true;
            true
        });
    }

    /// Nobody will write any more, and all that was written is on the drive: they can be trusted again.
    pub fn end(&self, t: &mut Tables, file: &dyn Bytes) -> Result<()> {
        let mut live = self.lock();
        if live.is_empty() {
            self.begun.store(false, Release);
            return Ok(());
        }
        let mut list = directory(&t.header, file)?;
        let (mut new, mut old) = (Vec::new(), Vec::new());
        let mut moved = false;
        for l in live.iter() {
            let Some(e) = list.iter_mut().find(|e| e.name == l.name) else { continue };
            e.flags &= !IN_USE;
            if l.changed {
                old.extend(taken(&t.header, file, e)?);
                (e.table_at, e.entries) = l.bits.store(t, file, &mut new)?;
                moved = true;
            }
        }
        if moved {
            publish(t, file, &list, new, old)?;
        } else {
            for e in list.iter().filter(|e| live.iter().any(|l| l.name == e.name)) {
                write_flags(file, e)?;
            }
            file.sync()?;
        }
        live.clear();
        self.any.store(false, Release);
        self.begun.store(false, Release);
        Ok(())
    }
}

/// What is done to the bitmap of a name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    /// With that granularity, or the one that suits the image.
    Add { granularity: Option<u64> },
    Remove,
    Clear,
    Enable,
    Disable,
    /// Adds what the one of another name has.
    Merge(String),
}

/// The bitmap of that name, which can be trusted.
fn load_from(list: &[Entry], h: &Header, file: &dyn Bytes, name: &str) -> Result<Bits> {
    let e = list.iter().find(|e| e.name == name.as_bytes()).ok_or_else(|| Error::new(ENOENT, format!("Dirty bitmap '{name}' not found")))?;
    e.usable()?;
    Bits::load(h, file, e, &mut Room::of(h, file)?)
}

fn change(t: &mut Tables, file: &dyn Bytes, name: &str, what: &Change) -> Result<()> {
    let mut list = directory(&t.header, file)?;
    let place = list.iter().position(|e| e.name == name.as_bytes());
    let (mut new, mut old) = (Vec::new(), Vec::new());
    if let Change::Add { granularity } = what {
        if t.header.version < 3 {
            return Err(Error::invalid("Cannot store dirty bitmaps in qcow2 v2 files"));
        }
        if place.is_some() {
            return Err(Error::invalid(format!("Bitmap already exists: {name}")));
        }
        if name.is_empty() {
            return Err(Error::invalid("Bitmap name cannot be empty"));
        }
        if name.len() > MAX_NAME {
            return Err(Error::invalid(format!("Name length exceeds maximum ({MAX_NAME} characters)")));
        }
        if list.len() >= MAX_BITMAPS as usize {
            return Err(Error::invalid("Maximum number of persistent bitmaps is already reached"));
        }
        let granularity = granularity.unwrap_or(t.header.cluster().clamp(4096, 65536));
        if !granularity.is_power_of_two() || !(512..=1 << 31).contains(&granularity) {
            return Err(Error::invalid("Granularity must be power of 2 and at least 512"));
        }
        let bits = Bits::new(&t.header, granularity.trailing_zeros())?;
        let (table_at, entries) = bits.store(t, file, &mut new)?;
        let granularity_bits = granularity.trailing_zeros() as u8;
        list.push(Entry { table_at, entries, flags: AUTO, kind: 1, granularity_bits, extra: Vec::new(), name: name.into(), at: 0 });
        return publish(t, file, &list, new, old);
    }
    let i = place.ok_or_else(|| Error::new(ENOENT, format!("Dirty bitmap '{name}' not found")))?;
    if *what == Change::Remove {
        old = taken(&t.header, file, &list[i])?;
        list.remove(i);
        return publish(t, file, &list, new, old);
    }
    list[i].usable()?;
    match what {
        Change::Enable => list[i].flags |= AUTO,
        Change::Disable => list[i].flags &= !AUTO,
        _ => {
            let mut bits = Bits::new(&t.header, list[i].granularity_bits.into())?;
            if let Change::Merge(from) = what {
                let other = load_from(&list, &t.header, file, from)?;
                bits = Bits::load(&t.header, file, &list[i], &mut Room::of(&t.header, file)?)?;
                bits.merge(&other, t.header.size);
            }
            old = taken(&t.header, file, &list[i])?;
            (list[i].table_at, list[i].entries) = bits.store(t, file, &mut new)?;
            return publish(t, file, &list, new, old);
        }
    }
    write_flags(file, &list[i])?;
    file.sync()
}

impl Image {
    pub fn bitmaps(&self) -> Result<Vec<BitmapInfo>> {
        Ok(directory(&self.lock().header, &*self.file)?.iter().map(Entry::info).collect())
    }

    /// What the guest wrote until now is in the bitmaps first. The next write begins them again.
    pub fn bitmap_change(&self, name: &str, what: &Change) -> Result<()> {
        self.may_write()?;
        self.alone(|t, file| {
            t.commit(file)?;
            self.live.end(t, file)?;
            change(t, file, name, what)
        })
    }

    /// Adds to the bitmap `name` what `from` of another image has, up to the end of this disk.
    pub fn bitmap_merge(&self, name: &str, source: &Self, from: &str) -> Result<()> {
        self.may_write()?;
        let other = {
            let h = source.header();
            load_from(&directory(&h, &*source.file)?, &h, &*source.file, from)?
        };
        self.alone(|t, file| {
            t.commit(file)?;
            self.live.end(t, file)?;
            let mut list = directory(&t.header, file)?;
            let mut bits = load_from(&list, &t.header, file, name)?;
            bits.merge(&other, t.header.size);
            let Some(e) = list.iter_mut().find(|e| e.name == name.as_bytes()) else { return Err(Error::code(ENOENT)) };
            let old = taken(&t.header, file, e)?;
            let mut new = Vec::new();
            (e.table_at, e.entries) = bits.store(t, file, &mut new)?;
            publish(t, file, &list, new, old)
        })
    }

    /// Whether that bitmap says that there were changes at each of those places of the disk.
    pub fn bitmap_read(&self, name: &str, at: &[u64]) -> Result<Vec<bool>> {
        let h = self.header();
        let e = directory(&h, &*self.file)?.into_iter().find(|e| e.name == name.as_bytes() && e.known());
        let bits = Bits::load(&h, &*self.file, &e.ok_or_else(|| Error::new(ENOENT, format!("Dirty bitmap '{name}' not found")))?, &mut Room::of(&h, &*self.file)?)?;
        Ok(at.iter().map(|&at| bits.get(at)).collect())
    }
}

/// Before an image is used.
pub(super) fn all_fit(h: &Header, file: &dyn Bytes) -> Result<()> {
    directory(h, file)?.iter().try_for_each(|e| e.fits(h))
}

/// Where the table of each one is.
#[cfg(test)]
pub(crate) fn tables(h: &Header, file: &dyn Bytes) -> Result<Vec<(String, u64)>> {
    Ok(directory(h, file)?.iter().map(|e| (String::from_utf8_lossy(&e.name).into_owned(), e.table_at)).collect())
}

/// Tells `visit` of each stretch of the file that they take: (offset, length). It answers whether the file has it, and only then it is read.
pub(super) fn places(header: &Header, file: &dyn Bytes, steps: &mut Steps, visit: &mut dyn FnMut(u64, u64) -> bool) -> Result<()> {
    let Some(e) = &header.bitmaps else { return Ok(()) };
    if !visit(e.directory_at, e.directory_size) {
        return Ok(());
    }
    // The header has been checked: at most 64 MiB.
    let mut d = vec![0; e.directory_size as usize];
    file.read(e.directory_at, &mut d)?;
    let mut at = 0;
    for i in 0..e.count {
        let bad = || Error::invalid(format!("Bitmap directory entry {i} is corrupted"));
        let b = d.get(at..at + FIXED).ok_or_else(bad)?;
        let table = u64::from_be_bytes(b[..8].try_into().expect("eight bytes"));
        let entries = u32::from_be_bytes(b[8..12].try_into().expect("four bytes"));
        let name = usize::from(u16::from_be_bytes([b[18], b[19]]));
        let extra = u32::from_be_bytes(b[20..24].try_into().expect("four bytes")) as usize;
        at = (at + FIXED + extra + name).next_multiple_of(8);
        if at > d.len() {
            return Err(bad());
        }
        if u64::from(entries) * header.cluster() > MAX_BYTES {
            return Err(Error::invalid(format!("Bitmap directory entry {i} doesn't satisfy the constraints")));
        }
        let len = u64::from(entries) * 8;
        if !visit(table, len) {
            continue;
        }
        let mut b = vec![0; len.min(65536) as usize];
        let mut from = 0;
        while from < len {
            // There is no entry in a hole, and there can be as many of them as somebody likes. The first entry after it is read whole.
            if let Ok((Stretch::Hole, n)) = file.stretch(table + from, len - from)
                && n >= 8
            {
                from += n / 8 * 8;
                steps.take(1)?;
                continue;
            }
            let b = &mut b[..(len - from).min(65536) as usize];
            steps.take(b.len() as u64 / 8)?;
            file.read(table + from, b)?;
            from += b.len() as u64;
            for n in b.as_chunks::<8>().0 {
                let at = u64::from_be_bytes(*n) & OFFSET;
                if at != 0 {
                    visit(at, header.cluster());
                }
            }
        }
    }
    Ok(())
}
