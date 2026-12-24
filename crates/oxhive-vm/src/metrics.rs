//! Usage kept for a year, at falling resolution, in a file of fixed size for each machine and one
//! for the node.
//!
//! Each tier is a ring of records, and the time says the place of each one, so nothing has to be
//! moved, indexed or cleaned up. Every record carries its own time and checksum: whatever a power
//! cut leaves halfway counts as not measured, and the rest does not depend on it. That is why
//! nothing is forced to the disk, and the order in which the system writes does not matter.
//!
//! What is still being added up, and the last record of each tier, are also written in one of two
//! places by turns. The other one is always whole, and it is one round old.

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// One thing that is measured. The order is that of the file.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Metric {
    /// Percent of all the cores.
    Cpu,
    /// Bytes.
    Memory,
    /// Bytes per second.
    DiskRead,
    DiskWrite,
    /// Milliseconds for each operation. Its weight is the number of operations.
    ReadTime,
    WriteTime,
    /// Bytes taken on the drive.
    Space,
    /// Bytes per second, counted by the node.
    NetIn,
    NetOut,
    /// The same, counted by the guest.
    GuestIn,
    GuestOut,
}
use Metric::*;

pub const METRICS: [(Metric, &str); 11] = [
    (Cpu, "cpu"),
    (Memory, "memory"),
    (DiskRead, "disk_read"),
    (DiskWrite, "disk_write"),
    (ReadTime, "read_ms"),
    (WriteTime, "write_ms"),
    (Space, "space"),
    (NetIn, "net_in"),
    (NetOut, "net_out"),
    (GuestIn, "guest_in"),
    (GuestOut, "guest_out"),
];
const M: usize = METRICS.len();

pub struct Tier {
    /// Seconds of each record.
    pub step: u32,
    pub slots: u32,
}

/// Each step is a multiple of the previous one, and each tier lasts a little more than what is
/// shown from it: an hour, a day, 31 days and 366 days.
pub const TIERS: [Tier; 4] = [Tier { step: 10, slots: 372 }, Tier { step: 60, slots: 1452 }, Tier { step: 600, slots: 4476 }, Tier { step: 7200, slots: 4404 }];
const T: usize = TIERS.len();

/// What can be asked for: its name, its tier, how many records make each point, and how many points.
/// Never more points than a wide screen can show, and for a year whole days (of UTC): with less, every
/// day and its night make a solid block. The last one is not to be drawn: it is all that is kept of the year.
pub const RANGES: [(&str, usize, u32, u32); 6] = [("hour", 0, 1, 360), ("day", 1, 1, 1440), ("week", 2, 1, 1008), ("month", 2, 3, 1488), ("year", 3, 12, 366), ("detail", 3, 1, 4392)];

const MAGIC: &[u8; 8] = b"OXHMET01";
const HEADER: u64 = 64;
/// Time, number of samples, average, highest and weight of each metric, and checksum.
const RECORD: usize = 8 + M * 12 + 4;
/// Its number, two records for each tier and checksum.
const OPEN: usize = 8 + 2 * T * RECORD + 4;
/// All that a machine takes, from the first day.
pub const FILE_SIZE: u64 = ring_at(T);
/// While it cannot be written, this many records of each tier wait in memory.
const WAITING: usize = 400;
/// How long somebody waits for a drive that does not answer.
const PATIENCE: Duration = Duration::from_secs(5);

const fn ring_at(tier: usize) -> u64 {
    let (mut at, mut i) = (HEADER + 2 * OPEN as u64, 0);
    while i < tier {
        at += TIERS[i].slots as u64 * RECORD as u64;
        i += 1;
    }
    at
}

fn slot_at(tier: usize, idx: u32) -> u64 {
    ring_at(tier) + u64::from(idx % TIERS[tier].slots) * RECORD as u64
}

fn crc(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(!0u32, |c, b| (0..8).fold(c ^ u32::from(*b), |c, _| (c >> 1) ^ (0xedb8_8320 & (c & 1).wrapping_neg())))
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Cell {
    average: f32,
    highest: f32,
    /// Zero if it was not measured.
    weight: f32,
}
const NOTHING: Cell = Cell { average: 0.0, highest: 0.0, weight: 0.0 };

/// What is kept of a stretch of time.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Record {
    /// Unix time divided by the step of its tier.
    idx: u32,
    samples: u32,
    cells: [Cell; M],
}

impl Record {
    fn write(&self, out: &mut Vec<u8>) {
        let from = out.len();
        out.extend(self.idx.to_le_bytes());
        out.extend(self.samples.to_le_bytes());
        for c in &self.cells {
            for v in [c.average, c.highest, c.weight] {
                out.extend(v.to_le_bytes());
            }
        }
        out.extend(crc(&out[from..]).to_le_bytes());
    }

    fn read(b: &[u8]) -> Option<Self> {
        let word = |i: usize| b[i * 4..i * 4 + 4].try_into().unwrap();
        let number = |i| u32::from_le_bytes(word(i));
        if number(RECORD / 4 - 1) != crc(&b[..RECORD - 4]) {
            return None;
        }
        let cells = std::array::from_fn(|m| {
            let [average, highest, weight] = [0, 1, 2].map(|k| f32::from_le_bytes(word(2 + m * 3 + k)));
            Cell { average, highest, weight }
        });
        Some(Self { idx: number(0), samples: number(1), cells }).filter(|r| r.samples > 0)
    }
}

/// A record while samples arrive. All of them count the same, so a coarse tier is as exact as if it
/// had kept every one.
#[derive(Clone, Copy, Debug)]
struct Sum {
    idx: u32,
    samples: u32,
    /// Sum by weight, highest and weight.
    cells: [(f64, f32, f64); M],
}

impl Sum {
    fn new(idx: u32) -> Self {
        Self { idx, samples: 0, cells: [(0.0, 0.0, 0.0); M] }
    }

    fn add(&mut self, m: usize, value: f64, highest: f32, weight: f64) {
        let c = &mut self.cells[m];
        c.1 = if c.2 == 0.0 { highest } else { c.1.max(highest) };
        c.0 += value * weight;
        c.2 += weight;
    }

    fn merge(&mut self, r: &Record) {
        self.samples = self.samples.saturating_add(r.samples);
        for (m, c) in r.cells.iter().enumerate().filter(|(_, c)| c.weight > 0.0) {
            self.add(m, c.average.into(), c.highest, c.weight.into());
        }
    }

    fn record(&self) -> Record {
        let cells = self.cells.map(|(sum, highest, weight)| if weight > 0.0 { Cell { average: (sum / weight) as f32, highest, weight: weight as f32 } } else { NOTHING });
        Record { idx: self.idx, samples: self.samples, cells }
    }
}

/// If the clock goes back, the same time is measured twice: what was measured more is kept.
fn keep(into: &mut BTreeMap<(usize, u32), Record>, tier: usize, r: Record) {
    let old = into.entry((tier, r.idx)).or_insert(r);
    if r.samples >= old.samples {
        *old = r;
    }
}

#[derive(Default)]
struct Memory {
    open: [Option<Sum>; T],
    /// The last one of each tier that ended, for the two places.
    last: [Option<Record>; T],
    waiting: BTreeMap<(usize, u32), Record>,
    /// Something changed since it was last written.
    changed: bool,
}

/// Only one at a time, and never while holding the memory.
#[derive(Default)]
struct Disk {
    /// What the file had when we began is already in memory.
    joined: bool,
    /// Its folder is being deleted.
    closed: bool,
    turn: u64,
}

/// The history of a machine or of the node.
#[derive(Default)]
pub struct Series {
    memory: Mutex<Memory>,
    disk: Arc<tokio::sync::Mutex<Disk>>,
}

pub struct Held(tokio::sync::OwnedMutexGuard<Disk>);

impl Held {
    /// The folder of the file is gone, and another machine may have one with the same name.
    pub fn end(mut self) {
        self.0.closed = true;
    }
}

fn silent() -> io::Error {
    io::Error::new(io::ErrorKind::TimedOut, "the drive with the history does not answer")
}

/// The points of a range, from old to new.
#[derive(Debug, PartialEq)]
pub struct Points {
    pub step: u32,
    /// Unix time at which the first one begins.
    pub from: u64,
    /// For each metric, average and highest of each point. `None` where nothing was measured.
    pub values: Vec<[Option<(f32, f32)>; M]>,
}

impl Series {
    /// Adds what was measured at `now`: value and weight, which for almost all is the seconds it
    /// stands for. Never waits for a drive.
    pub fn add(&self, now: u64, values: &[(Metric, f64, f64)]) {
        let good = |(_, v, w): &&(Metric, f64, f64)| v.is_finite() && *v >= 0.0 && w.is_finite() && *w > 0.0;
        if !values.iter().any(|v| good(&v)) {
            return;
        }
        let mut m = self.memory.lock().unwrap();
        m.changed = true;
        for (i, t) in TIERS.iter().enumerate() {
            let idx = (now / u64::from(t.step)) as u32;
            if m.open[i].is_none_or(|s| s.idx != idx) {
                if let Some(s) = m.open[i].take() {
                    m.last[i] = Some(s.record());
                    keep(&mut m.waiting, i, s.record());
                }
                let mut sum = Sum::new(idx);
                // The clock went away and came back.
                if let Some(r) = m.waiting.remove(&(i, idx)) {
                    sum.merge(&r);
                }
                m.open[i] = Some(sum);
                while m.waiting.range((i, 0)..(i + 1, 0)).count() > WAITING {
                    let oldest = *m.waiting.range((i, 0)..).next().unwrap().0;
                    m.waiting.remove(&oldest);
                }
            }
            let sum = m.open[i].as_mut().unwrap();
            sum.samples = sum.samples.saturating_add(1);
            for (metric, v, w) in values.iter().filter(good) {
                sum.add(*metric as usize, *v, *v as f32, *w);
            }
        }
    }

    /// Takes in what a previous server left. Only once, and before writing anything.
    fn join(&self, disk: &mut Disk, path: &Path) -> io::Result<()> {
        if disk.joined {
            return Ok(());
        }
        let left = match open(path)? {
            None => None,
            Some(mut f) => read_open(&mut f)?,
        };
        if let Some((turn, records)) = left {
            disk.turn = turn;
            let mut m = self.memory.lock().unwrap();
            for ((i, _), r) in records {
                // Of the same stretch, but not the same samples: what is in memory came later.
                if let Some(s) = m.open[i].as_mut().filter(|s| s.idx == r.idx) {
                    s.merge(&r);
                    continue;
                }
                let mut sum = Sum::new(r.idx);
                sum.merge(&r);
                if let Some(later) = m.waiting.get(&(i, r.idx)) {
                    sum.merge(later);
                }
                if m.last[i].is_some_and(|l| l.idx == r.idx) {
                    m.last[i] = Some(sum.record());
                }
                m.waiting.insert((i, r.idx), sum.record());
            }
        }
        disk.joined = true;
        Ok(())
    }

    /// Writes what is new. If it fails, it stays in memory for the next time.
    fn flush(&self, disk: &mut Disk, path: &Path) -> io::Result<()> {
        if disk.closed {
            return Ok(());
        }
        self.join(disk, path)?;
        let (waiting, both) = {
            let mut m = self.memory.lock().unwrap();
            if !m.changed {
                return Ok(());
            }
            m.changed = false;
            let both: Vec<_> = (0..T).flat_map(|i| [m.last[i], m.open[i].map(|s| s.record())]).collect();
            (m.waiting.clone(), both)
        };
        let done = (|| {
            let mut f = match open(path)? {
                Some(f) => f,
                None => create(path)?,
            };
            for (at, bytes) in plan(&mut f, disk.turn + 1, &waiting, &both)? {
                f.seek(SeekFrom::Start(at))?;
                f.write_all(&bytes)?;
            }
            Ok(())
        })();
        let mut m = self.memory.lock().unwrap();
        if done.is_ok() {
            disk.turn += 1;
            m.waiting.retain(|k, r| waiting.get(k) != Some(r));
        } else {
            m.changed = true;
        }
        done
    }

    fn read(&self, disk: &mut Disk, path: &Path, range: usize, now: u64) -> io::Result<Points> {
        self.join(disk, path)?;
        let (_, tier, group, count) = RANGES[range];
        let t = &TIERS[tier];
        let step = t.step * group;
        // Whole points, always at the same times, so that they do not change as time goes by.
        let last = (now / u64::from(step)) as u32;
        let first = (last + 1).saturating_sub(count);
        let mut found: BTreeMap<(usize, u32), Record> = BTreeMap::new();
        let shown = first * group..(last + 1) * group;
        if let Some(mut f) = open(path)? {
            let mut ring = vec![0; t.slots as usize * RECORD];
            f.seek(SeekFrom::Start(ring_at(tier)))?;
            f.read_exact(&mut ring)?;
            for (slot, b) in ring.as_chunks::<RECORD>().0.iter().enumerate() {
                if let Some(r) = Record::read(b).filter(|r| r.idx % t.slots == slot as u32) {
                    found.insert((tier, r.idx), r);
                }
            }
        }
        {
            let m = self.memory.lock().unwrap();
            m.waiting.range((tier, 0)..(tier + 1, 0)).for_each(|(_, r)| keep(&mut found, tier, *r));
            m.open[tier].iter().for_each(|s| keep(&mut found, tier, s.record()));
        }
        let mut points: Vec<Sum> = (first..=last).map(Sum::new).collect();
        for ((_, idx), r) in found.iter().filter(|((_, i), _)| shown.contains(i)) {
            points[(idx / group - first) as usize].merge(r);
        }
        let value = |c: Cell| (c.weight > 0.0).then_some((c.average, c.highest));
        Ok(Points { step, from: u64::from(first) * u64::from(step), values: points.iter().map(|s| s.record().cells.map(value)).collect() })
    }

    /// Does it where it may block, one at a time: if the drive never answers, a single thread waits.
    async fn on_disk<R: Send + 'static>(self: &Arc<Self>, work: impl FnOnce(&Self, &mut Disk) -> io::Result<R> + Send + 'static) -> io::Result<R> {
        let this = self.clone();
        let all = async move {
            let mut disk = this.disk.clone().lock_owned().await;
            tokio::task::spawn_blocking(move || work(&this, &mut disk)).await?
        };
        tokio::time::timeout(PATIENCE, all).await.map_err(|_| silent())?
    }

    pub async fn save(self: &Arc<Self>, path: &Path) -> io::Result<()> {
        let path = path.to_owned();
        self.on_disk(move |s, d| s.flush(d, &path)).await
    }

    /// Nothing touches the file while this is kept, nor afterwards if it says so.
    pub async fn hold(&self) -> io::Result<Held> {
        tokio::time::timeout(PATIENCE, self.disk.clone().lock_owned()).await.map(Held).map_err(|_| silent())
    }

    /// One of `RANGES`, up to `now`.
    pub async fn points(self: &Arc<Self>, path: &Path, range: usize, now: u64) -> io::Result<Points> {
        let path = path.to_owned();
        self.on_disk(move |s, d| s.read(d, &path, range, now)).await
    }
}

/// `None` if there is none that can be used.
fn open(path: &Path) -> io::Result<Option<File>> {
    let mut f = match OpenOptions::new().read(true).write(true).open(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        f => f?,
    };
    let mut head = [0; HEADER as usize];
    let good = f.metadata()?.len() == FILE_SIZE && f.read_exact(&mut head).is_ok() && head == header();
    Ok(good.then_some(f))
}

/// Also how the rest is laid out, so that another version does not read it as its own.
fn header() -> [u8; HEADER as usize] {
    let mut out = [0; HEADER as usize];
    out[..8].copy_from_slice(MAGIC);
    let numbers = [M as u32].into_iter().chain(TIERS.iter().flat_map(|t| [t.step, t.slots]));
    for (i, n) in numbers.enumerate() {
        out[8 + i * 4..12 + i * 4].copy_from_slice(&n.to_le_bytes());
    }
    out
}

/// It takes all its room now: later it cannot fail for lack of it, nor take it from the machines.
fn create(path: &Path) -> io::Result<File> {
    let part = path.with_extension("part");
    let made = (|| {
        let mut f = OpenOptions::new().read(true).write(true).create(true).truncate(true).open(&part)?;
        // Some network drives do not know how to reserve it.
        if fs4::FileExt::allocate(&f, FILE_SIZE).is_err() {
            io::copy(&mut io::repeat(0).take(FILE_SIZE), &mut f)?;
            f.seek(SeekFrom::Start(0))?;
        }
        f.set_len(FILE_SIZE)?;
        f.write_all(&header())?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&part, path)
    })();
    if let Err(e) = made {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    open(path)?.ok_or_else(|| io::Error::other("the history that was just created cannot be read"))
}

type Left = (u64, BTreeMap<(usize, u32), Record>);

/// What the whole ones of the two places have, and the number of the newest. The old one also
/// counts: a cut may leave the new one whole without what was written with it in the rings.
fn read_open(f: &mut File) -> io::Result<Option<Left>> {
    let mut all = vec![0; 2 * OPEN];
    f.seek(SeekFrom::Start(HEADER))?;
    f.read_exact(&mut all)?;
    let (mut newest, mut records) = (None, BTreeMap::new());
    for b in all.as_chunks::<OPEN>().0.iter().filter(|b| b[OPEN - 4..] == crc(&b[..OPEN - 4]).to_le_bytes()) {
        newest = newest.max(Some(u64::from_le_bytes(b[..8].try_into().unwrap())));
        for (i, r) in b[8..OPEN - 4].as_chunks::<RECORD>().0.iter().enumerate() {
            if let Some(r) = Record::read(r) {
                keep(&mut records, i / 2, r);
            }
        }
    }
    Ok(newest.map(|turn| (turn, records)))
}

/// What has to be written, and where. Records that follow each other go together.
fn plan(f: &mut File, turn: u64, waiting: &BTreeMap<(usize, u32), Record>, both: &[Option<Record>]) -> io::Result<Vec<(u64, Vec<u8>)>> {
    let mut out: Vec<(u64, Vec<u8>)> = vec![];
    for ((tier, idx), r) in waiting {
        let at = slot_at(*tier, *idx);
        let mut b = [0; RECORD];
        f.seek(SeekFrom::Start(at))?;
        f.read_exact(&mut b)?;
        if Record::read(&b).is_some_and(|old| old.idx == *idx && old.samples > r.samples) {
            continue;
        }
        match out.last_mut() {
            Some((from, bytes)) if *from + bytes.len() as u64 == at => r.write(bytes),
            _ => {
                let mut bytes = vec![];
                r.write(&mut bytes);
                out.push((at, bytes));
            }
        }
    }
    let mut bytes = turn.to_le_bytes().to_vec();
    for r in both {
        match r {
            Some(r) => r.write(&mut bytes),
            None => bytes.extend([0; RECORD]),
        }
    }
    bytes.extend(crc(&bytes).to_le_bytes());
    out.push((HEADER + (turn % 2) * OPEN as u64, bytes));
    Ok(out)
}

#[cfg(test)]
mod tests;
