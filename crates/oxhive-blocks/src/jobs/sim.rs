// Own
//! Disks in memory that do no more than [`Node`] promises. A power cut leaves of each place any of the things that it has been since the last flush, each
//! place by itself, so an order of the writes that nobody asked for cannot be counted on.

use crate::bytes::Bytes;
use crate::error::code::{EIO, ENOSPC};
use crate::memory::Memory;
use crate::node::{Node, Preallocation, Status, Zeros};
use crate::{Error, Result};
use std::sync::{Arc, Mutex, MutexGuard};

pub const SECTOR: u64 = 512;

#[derive(Clone)]
pub struct Rng(pub u64);

impl Rng {
    pub fn draw(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    /// In [0, n).
    pub fn below(&mut self, n: u64) -> u64 {
        self.draw() % n.max(1)
    }
    pub fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Cell {
    Nothing,
    Zeros,
    Data(Vec<u8>),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Op {
    Read,
    Write,
    Flush,
    Status,
    Resize,
    Empty,
    Link,
}

/// From the operation `from` of its kind on, `times` of them fail.
#[derive(Clone, Copy, Debug)]
pub struct Fault {
    pub op: Op,
    pub from: u64,
    pub times: u64,
}

/// A fault that is put into the disks to see whether it is found: each is what an engine without one of its cares would leave.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Plant {
    /// As if nobody had flushed.
    NoFlush,
    /// As if nobody had looked at the error of a flush.
    FlushErrorLost,
    /// As if nobody had looked at the error of a write.
    WriteErrorLost,
    /// As if zeros had been taken for nothing.
    ZerosForgotten,
    /// What is new of a longer disk shows what is far behind.
    GrowShowsBehind,
    /// The last sector of a write is missing.
    ShortWrite,
}

/// The first of each list is what the drive has for sure, and the last is what is there now.
#[derive(Clone)]
struct Disk {
    cluster: u64,
    /// In memory.
    behind: Option<usize>,
    /// In the file.
    header: Vec<Option<usize>>,
    len: Vec<u64>,
    cells: Vec<Vec<Cell>>,
    /// A flush failed: what the drive has is not known any more.
    broken: bool,
}

struct State {
    disks: Vec<Disk>,
    calls: u64,
    of_kind: [u64; 7],
    cut_at: Option<u64>,
    off: bool,
    fault: Option<Fault>,
    plant: Option<Plant>,
}

type Visitor = Box<dyn FnMut() + Send>;

pub struct World {
    state: Mutex<State>,
    /// Called before each operation, but not for its own.
    visitor: Mutex<Option<Visitor>>,
    /// Which disk each open one is, by its address.
    open: Mutex<Vec<(usize, usize)>>,
}

fn now<T>(was: &[T]) -> &T {
    was.last().expect("there is always one")
}

impl Disk {
    fn len(&self) -> u64 {
        *now(&self.len)
    }

    fn settle(&mut self) {
        for was in &mut self.cells {
            was.drain(..was.len() - 1);
        }
        self.len.drain(..self.len.len() - 1);
        self.header.drain(..self.header.len() - 1);
    }

    /// As a power cut may leave it.
    fn cut(&self, rng: &mut Rng) -> Self {
        // Some lose everything or nothing, which a die for each place would hardly ever do.
        let mode = rng.below(4);
        let mut pick = |n: usize| match mode {
            0 => 0,
            1 => n - 1,
            _ => rng.below(n as u64) as usize,
        };
        let len = self.len[pick(self.len.len())];
        let mut cells = Vec::new();
        for was in &self.cells {
            let i = pick(was.len());
            let mut cell = was[i].clone();
            if let Cell::Data(bytes) = &mut cell {
                // Of what was written over in its place, each sector is of any of the times.
                let first = was[..i].iter().rposition(|c| !matches!(c, Cell::Data(_))).map_or(0, |n| n + 1);
                let last = was[i..].iter().position(|c| !matches!(c, Cell::Data(_))).map_or(was.len(), |n| i + n);
                for (n, sector) in bytes.chunks_mut(SECTOR as usize).enumerate() {
                    if let Cell::Data(other) = &was[first + pick(last - first)] {
                        sector.copy_from_slice(&other[n * SECTOR as usize..][..SECTOR as usize]);
                    }
                }
            }
            cells.push(vec![cell]);
        }
        cells.truncate(len.div_ceil(self.cluster) as usize);
        let behind = self.header[pick(self.header.len())];
        Self { len: vec![len], cells, broken: false, behind, header: vec![behind], ..*self }
    }
}

impl State {
    /// `Ok(true)`: the power goes at this very moment, so what it does may be half there.
    fn begin(&mut self, op: Op) -> Result<bool> {
        if self.off {
            return Err(Error::code(EIO));
        }
        let (call, kind) = (self.calls, self.of_kind[op as usize]);
        self.calls += 1;
        self.of_kind[op as usize] += 1;
        if self.cut_at == Some(call) {
            self.off = true;
            return Ok(true);
        }
        match self.fault {
            Some(f) if f.op == op && kind >= f.from && kind - f.from < f.times => Err(Error::code(if op == Op::Write { ENOSPC } else { EIO })),
            _ => Ok(false),
        }
    }

    fn read(&self, id: usize, at: u64, into: &mut [u8]) {
        let d = &self.disks[id];
        let mut done = 0;
        while done < into.len() {
            let place = at + done as u64;
            let skip = (place % d.cluster) as usize;
            let n = (d.cluster as usize - skip).min(into.len() - done);
            let part = &mut into[done..done + n];
            match d.cells.get((place / d.cluster) as usize).map(|was| now(was)) {
                None | Some(Cell::Zeros) => part.fill(0),
                Some(Cell::Data(b)) => part.copy_from_slice(&b[skip..skip + n]),
                Some(Cell::Nothing) => match d.behind {
                    Some(b) => self.read(b, place, part),
                    None => part.fill(0),
                },
            }
            done += n;
        }
    }

    /// `None`: zeros.
    fn write(&mut self, id: usize, at: u64, len: u64, from: Option<&[u8]>) {
        let cluster = self.disks[id].cluster;
        let mut done = 0;
        while done < len {
            let place = at + done;
            let (index, skip) = ((place / cluster) as usize, place % cluster);
            let n = (cluster - skip).min(len - done);
            let cell = if from.is_none() && n == cluster {
                Cell::Zeros
            } else {
                let mut b = vec![0; cluster as usize];
                self.read(id, place - skip, &mut b);
                let part = &mut b[skip as usize..(skip + n) as usize];
                match from {
                    Some(from) => part.copy_from_slice(&from[done as usize..(done + n) as usize]),
                    None => part.fill(0),
                }
                Cell::Data(b)
            };
            self.disks[id].cells[index].push(cell);
            done += n;
        }
    }
}

impl World {
    pub fn new() -> Self {
        let state = Mutex::new(State { disks: Vec::new(), calls: 0, of_kind: [0; 7], cut_at: None, off: false, fault: None, plant: None });
        Self { state, visitor: Mutex::new(None), open: Mutex::default() }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Someone else who uses the disks at the same time, in every gap of the work.
    pub fn visited_by(&self, visitor: impl FnMut() + Send + 'static) {
        *self.visitor.lock().unwrap() = Some(Box::new(visitor));
    }

    pub fn alone_again(&self) {
        self.visitor.lock().unwrap().take();
    }

    fn visit(&self) {
        let visitor = self.visitor.lock().unwrap().take();
        if let Some(mut v) = visitor {
            v();
            self.visitor.lock().unwrap().replace(v);
        }
    }

    /// A disk with `cells` already safe, over another one.
    pub fn add(&self, cluster: u64, cells: Vec<Cell>, behind: Option<usize>) -> usize {
        let mut s = self.lock();
        let len = cells.len() as u64 * cluster;
        s.disks.push(Disk { cluster, behind, header: vec![behind], len: vec![len], cells: cells.into_iter().map(|c| vec![c]).collect(), broken: false });
        s.disks.len() - 1
    }

    /// Counted from now on.
    pub fn trouble(&self, cut_at: Option<u64>, fault: Option<Fault>, plant: Option<Plant>) {
        let mut s = self.lock();
        s.cut_at = cut_at.map(|n| n + s.calls);
        s.fault = fault.map(|f| Fault { from: f.from + s.of_kind[f.op as usize], ..f });
        s.plant = plant;
    }

    pub fn calls(&self) -> u64 {
        self.lock().calls
    }

    pub fn is_off(&self) -> bool {
        self.lock().off
    }

    /// The same disks after a power cut at this moment, with no trouble any more.
    pub fn cut(&self, seed: u64) -> Self {
        let mut rng = Rng(seed);
        let disks = self.lock().disks.iter().map(|d| d.cut(&mut rng)).collect();
        let w = Self::new();
        w.lock().disks = disks;
        w
    }

    /// All that a guest would read, without any trouble in between.
    pub fn all(&self, id: usize) -> Vec<u8> {
        let s = self.lock();
        let mut v = vec![0; s.disks[id].len() as usize];
        s.read(id, 0, &mut v);
        v
    }

    pub fn behind(&self, id: usize) -> Option<usize> {
        self.lock().disks[id].behind
    }

    /// What it has of its own.
    pub fn own(&self, id: usize) -> Vec<Cell> {
        self.lock().disks[id].cells.iter().map(|was| now(was).clone()).collect()
    }
}

/// One of the disks, as an engine sees it.
pub struct Open {
    world: Arc<World>,
    id: usize,
    backing: Mutex<Option<Arc<dyn Node>>>,
    file: Arc<dyn Bytes>,
}

impl Open {
    pub fn node(world: &Arc<World>, id: usize, backing: Option<Arc<dyn Node>>) -> Arc<dyn Node> {
        let node = Arc::new(Self { world: world.clone(), id, backing: Mutex::new(backing), file: Arc::new(Memory::new()) });
        world.open.lock().unwrap().push((Arc::as_ptr(&node) as *const () as usize, id));
        node
    }

    fn change(&self, op: Op, at: u64, len: u64, from: Option<&[u8]>) -> Result<()> {
        self.world.visit();
        let mut s = self.world.lock();
        assert!(at + len <= s.disks[self.id].len(), "an engine wrote beyond the end");
        if s.disks[self.id].broken {
            return Err(Error::code(EIO));
        }
        let begun = s.begin(op);
        let whole = if s.plant == Some(Plant::ShortWrite) { len.saturating_sub(SECTOR) } else { len };
        match begun {
            Ok(false) => {
                s.write(self.id, at, whole, from.map(|b| &b[..whole as usize]));
                Ok(())
            }
            // A write that fails may have been half done.
            Ok(true) | Err(_) => {
                if !s.off || begun.is_ok() {
                    let half = len / 2 / SECTOR * SECTOR;
                    s.write(self.id, at, half, from.map(|b| &b[..half as usize]));
                }
                if s.plant == Some(Plant::WriteErrorLost) && !s.off { Ok(()) } else { Err(begun.err().unwrap_or(Error::code(EIO))) }
            }
        }
    }
}

impl Node for Open {
    fn format(&self) -> &'static str {
        "sim"
    }
    fn len(&self) -> u64 {
        self.world.lock().disks[self.id].len()
    }
    fn writable(&self) -> bool {
        true
    }
    fn read(&self, at: u64, into: &mut [u8]) -> Result<()> {
        self.world.visit();
        let mut s = self.world.lock();
        assert!(at + into.len() as u64 <= s.disks[self.id].len(), "an engine read beyond the end");
        if s.begin(Op::Read)? {
            return Err(Error::code(EIO));
        }
        s.read(self.id, at, into);
        Ok(())
    }
    fn write(&self, at: u64, from: &[u8]) -> Result<()> {
        self.change(Op::Write, at, from.len() as u64, Some(from))
    }
    fn zero(&self, at: u64, len: u64, _how: Zeros) -> Result<()> {
        self.change(Op::Write, at, len, None)
    }
    fn discard(&self, at: u64, len: u64) -> Result<()> {
        self.change(Op::Write, at, len, None)
    }
    fn flush(&self) -> Result<()> {
        self.world.visit();
        let mut s = self.world.lock();
        let plant = s.plant;
        let done = match s.begin(Op::Flush) {
            _ if s.disks[self.id].broken => Err(Error::code(EIO)),
            Ok(false) => {
                if plant != Some(Plant::NoFlush) {
                    s.disks[self.id].settle();
                }
                Ok(())
            }
            Ok(true) => Err(Error::code(EIO)),
            Err(e) => {
                s.disks[self.id].broken = true;
                Err(e)
            }
        };
        if plant == Some(Plant::FlushErrorLost) && !s.off { Ok(()) } else { done }
    }
    fn resize(&self, len: u64, _preallocation: Preallocation) -> Result<()> {
        self.world.visit();
        let mut s = self.world.lock();
        let begun = s.begin(Op::Resize)?;
        // What is new reads as zeros, whatever is behind.
        let new = if s.plant == Some(Plant::GrowShowsBehind) { Cell::Nothing } else { Cell::Zeros };
        let d = &mut s.disks[self.id];
        assert!(len >= d.len() && d.len().is_multiple_of(d.cluster), "these only grow, from a whole cluster");
        d.cells.resize(len.div_ceil(d.cluster) as usize, vec![new]);
        d.len.push(len);
        if begun { Err(Error::code(EIO)) } else { Ok(()) }
    }
    fn status(&self, at: u64, len: u64) -> Result<Status> {
        self.world.visit();
        let mut s = self.world.lock();
        if s.begin(Op::Status)? {
            return Err(Error::code(EIO));
        }
        // How much it tells at once is its own matter.
        let clusters = 1 + s.calls % 3;
        let hidden = s.plant == Some(Plant::ZerosForgotten);
        let d = &s.disks[self.id];
        assert!(len > 0 && at + len <= d.len(), "an engine asked beyond the end");
        let kind = |index: u64| match now(&d.cells[index as usize]) {
            Cell::Nothing => 0,
            Cell::Zeros => 1,
            Cell::Data(_) => 2,
        };
        let first = at / d.cluster;
        let mut end = first + 1;
        while end < first + clusters && end * d.cluster < at + len && kind(end) == kind(first) {
            end += 1;
        }
        let len = len.min(end * d.cluster - at);
        Ok(match kind(first) {
            2 => Status { len, allocated: true, data: true, ..Status::default() },
            1 if !hidden => Status { len, allocated: true, zero: true, ..Status::default() },
            _ => Status { len, zero: d.behind.is_none(), ..Status::default() },
        })
    }
    fn backing(&self) -> Option<Arc<dyn Node>> {
        self.backing.lock().unwrap().clone()
    }
    /// The name is the number of the disk.
    fn set_backing(&self, name: Option<&str>, _format: Option<&str>) -> Result<()> {
        self.world.visit();
        let mut s = self.world.lock();
        let begun = s.begin(Op::Link)?;
        let d = &mut s.disks[self.id];
        d.header.push(name.map(|n| n.parse().expect("the number of a disk")));
        if begun {
            return Err(Error::code(EIO));
        }
        d.header.drain(..d.header.len() - 1);
        Ok(())
    }
    fn set_behind(&self, backing: Option<Arc<dyn Node>>) -> Result<()> {
        let id = backing.as_ref().map(|b| {
            let at = Arc::as_ptr(b) as *const () as usize;
            self.world.open.lock().unwrap().iter().find(|o| o.0 == at).expect("one of these disks").1
        });
        self.world.lock().disks[self.id].behind = id;
        *self.backing.lock().unwrap() = backing;
        Ok(())
    }
    fn empty(&self) -> Result<()> {
        self.world.visit();
        let mut s = self.world.lock();
        let begun = s.begin(Op::Empty);
        if s.disks[self.id].broken {
            return Err(Error::code(EIO));
        }
        let off = s.off;
        let d = &mut s.disks[self.id];
        if begun.is_ok() || !off {
            d.cells.iter_mut().for_each(|was| was.push(Cell::Nothing));
        }
        match begun {
            Ok(false) => d.settle(),
            Ok(true) => return Err(Error::code(EIO)),
            Err(e) => return Err(e),
        }
        Ok(())
    }
    fn file(&self) -> &Arc<dyn Bytes> {
        &self.file
    }
    fn cluster_size(&self) -> Option<u64> {
        Some(self.world.lock().disks[self.id].cluster)
    }
}
