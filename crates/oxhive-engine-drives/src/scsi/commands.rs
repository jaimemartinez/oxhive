// Public: SCSI Block Commands - 3 (SBC-3), T10/BSR INCITS 514; SCSI Primary Commands - 3 (SPC-3), T10/1416-D; SCSI Multi-Media Commands - 6 (MMC-6), T10/1836-D
//! What each command does. Nothing here knows how the bytes travel: [`Unit::begin`] says what is to be done, and [`super::bus`] does it.
use super::{Sense, Setup, UnitState, key, why};
use crate::ata::{Medium, SECTOR, packet};
use oxhive_engine_base::Answer;

/// The most bytes that a guest gives with a command that is not a write.
pub const MOST_GIVEN: u32 = 1 << 16;
/// The most ranges that it gives back in one order: those that fit in what one has.
pub(super) const RANGES: usize = 4095;

pub struct Unit<'a> {
    pub setup: &'a Setup,
    pub s: &'a mut UnitState,
}

/// What is to be done for a command.
#[derive(PartialEq, Debug)]
pub enum Act {
    Good,
    Wrong(Sense),
    /// These bytes for the guest.
    Give(Vec<u8>),
    /// The guest gives so many, for [`Unit::taken`].
    Take(u32),
    Move(Move),
    /// All that was written before is made safe.
    Flush,
    /// Zeros there, from where and how many bytes.
    Zero { at: u64, len: u64, holes: bool, safe: bool },
    /// The same block over and over.
    Same { at: u64, len: u64, block: Vec<u8>, safe: bool },
    /// Those pieces are given back, and then it ends with this.
    Back { ranges: Vec<(u64, u64)>, ends: Sense },
}
/// Bytes between the guest and the drive.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Move {
    pub write: bool,
    pub at: u64,
    pub len: u64,
    /// Of a write, that it is safe before the command ends. Of a read, that all that was written before is safe before it begins.
    pub safe: bool,
}

/// Which way the bytes of a command go, and how many.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Way {
    None,
    ToGuest(u64),
    FromGuest(u64),
}

/// The bytes that a command has of itself. More than what it needs may come.
pub type Cdb = [u8; 16];

fn wide(p: &Cdb, at: usize) -> u16 {
    u16::from_be_bytes([p[at], p[at + 1]])
}
fn long(p: &Cdb, at: usize) -> u32 {
    u32::from(wide(p, at)) << 16 | u32::from(wide(p, at + 2))
}

/// The first block and how many, of the commands that have them.
fn blocks(p: &Cdb) -> (u64, u64) {
    match p[0] >> 5 {
        0 => ((long(p, 0) & 0x1f_ffff).into(), if p[4] == 0 { 256 } else { p[4].into() }),
        1 | 2 => (long(p, 2).into(), wide(p, 7).into()),
        5 => (long(p, 2).into(), long(p, 6).into()),
        _ => (u64::from(long(p, 2)) << 32 | u64::from(long(p, 6)), long(p, 10).into()),
    }
}

/// The length that a command says where those of its size have it.
fn size(p: &Cdb) -> u64 {
    match p[0] >> 5 {
        0 => p[4].into(),
        1 | 2 => wide(p, 7).into(),
        5 => long(p, 6).into(),
        _ => long(p, 10).into(),
    }
}
/// What a command moves if it is done, by its own bytes. One that is not known moves nothing.
pub fn way(p: &Cdb, block: u32) -> Way {
    let (moved, block) = (blocks(p).1, u64::from(block));
    let to = |n: u64| if n == 0 { Way::None } else { Way::ToGuest(n) };
    let from = |n: u64| if n == 0 { Way::None } else { Way::FromGuest(n) };
    match p[0] {
        0x03 | 0x1a => to(p[4].into()),
        0x12 => to(wide(p, 3).into()),
        0x25 => to(8),
        0x04 if p[1] & 0x10 != 0 => Way::FromGuest(4),
        0x9e | 0xa0 => to(if p[0] == 0x9e { long(p, 10) } else { long(p, 6) }.into()),
        0x5a => to(wide(p, 7).into()),
        0x43 | 0x46 | 0x4a | 0x51 | 0x56 | 0x57 => to(wide(p, 7).into()),
        0xad | 0xbd => to(wide(p, 8).into()),
        0x08 | 0x28 | 0xa8 | 0x88 => to(moved * block),
        0x0a | 0x2a | 0xaa | 0x8a | 0x2e | 0xae | 0x8e => from(moved * block),
        0x2f | 0xaf | 0x8f => match p[1] & 6 {
            2 => from(moved * block),
            6 => from(block),
            _ => Way::None,
        },
        0x41 => from(block),
        0x93 if p[1] & 1 == 0 => from(block),
        0x15 => from(p[4].into()),
        0x55 => from(wide(p, 7).into()),
        0x42 => from(wide(p, 7).into()),
        // Those that are of no use here, and that a controller compares with its room before anything else.
        0x02 | 0x05 | 0x06 | 0x09 | 0x0c..=0x0f | 0x13 | 0x14 | 0x1c | 0x1f..=0x23 | 0x26 | 0x27 | 0x29 | 0x2c | 0x2d | 0x37 | 0x3c | 0x3e | 0x44 | 0x45 | 0x47..=0x49 | 0x4b | 0x4d..=0x50 | 0x52 | 0x54 | 0x58 | 0x59 | 0x5b | 0x5c | 0x5e => to(size(p)),
        0x81 | 0x83 | 0x84 | 0x86 | 0x87 | 0x89 | 0x8b..=0x8d | 0x94..=0x9d | 0x9f | 0xa2 | 0xa3 | 0xa5 | 0xa6 | 0xa9 | 0xab | 0xac | 0xb3..=0xb5 | 0xb7..=0xba | 0xbc => to(size(p)),
        0x07 | 0x18 | 0x1d | 0x24 | 0x30..=0x32 | 0x38..=0x3b | 0x40 | 0x4c | 0x5d | 0x5f | 0xa4 | 0xb0..=0xb2 | 0xb6 | 0xbf => from(size(p)),
        _ => Way::None,
    }
}

impl Unit<'_> {
    pub fn blocks(&self) -> u64 {
        self.s.medium.as_ref().map_or(0, |m| m.sectors) / (u64::from(self.setup.block) / SECTOR)
    }
    pub(super) fn read_only(&self) -> bool {
        self.s.medium.as_ref().is_some_and(|m| m.there && m.read_only)
    }
    pub(super) fn shape(&self) -> (u16, u8, u8) {
        let sectors = self.s.medium.as_ref().map_or(0, |m| m.sectors);
        self.setup.shape.unwrap_or(((sectors / (16 * 63)).clamp(2, 16383) as u16, 16, 63))
    }
    fn there(&self) -> bool {
        self.s.medium.as_ref().is_some_and(|m| m.there)
    }
    fn ready(&self) -> bool {
        !self.s.open && self.there()
    }

    /// Whoever serves it says what there is in it. Whether something changed that the guest is told by itself.
    pub fn medium(&mut self, answer: &Answer) -> Option<Sense> {
        let new = match answer {
            Answer::Medium { change, bytes, read_only } => Medium { change: *change, sectors: bytes.unwrap_or(0) / SECTOR, there: bytes.is_some(), read_only: *read_only },
            Answer::OpenPlease { force } => {
                self.s.wants_out = self.setup.removable;
                self.s.locked &= !force;
                return None;
            }
            // Nobody serves it: it is as if there were nothing.
            _ => Medium { change: 0, sectors: 0, there: false, read_only: true },
        };
        let new = Medium { sectors: new.sectors.min(1 << 54), ..new };
        let there = new.there;
        let Some(old) = self.s.medium.replace(new) else {
            self.s.blocks = self.blocks();
            return None;
        };
        if self.setup.cd {
            // The guest is told first that there is none, and then that there is another one.
            (self.s.open, self.s.changed, self.s.news, self.s.wants_out) = (!there, there, there, false);
            self.s.blocks = self.blocks();
            self.attend(why::TAKEN_OUT);
            return None;
        }
        let grew = self.s.medium.as_ref().is_some_and(|m| m.sectors != old.sectors);
        if grew {
            self.attend(why::GREW);
        }
        grew.then_some(why::GREW)
    }
    /// Something that the guest is told with its next command. That it was reset says more than any other.
    pub fn attend(&mut self, what: Sense) {
        if self.s.attention != why::RESET {
            self.s.attention = what;
        }
    }
    /// It is as when it was turned on, but for what there is in it and for what the guest said of its cache.
    pub fn reset(&mut self) {
        let s = &mut *self.s;
        (s.sense, s.attention, s.changed, s.open, s.locked) = (why::NONE, why::RESET, false, false, false);
        self.s.blocks = self.blocks();
    }
    /// The guest has the sense already. It is kept in case it asks for it, unless it only said that something had happened.
    pub(super) fn was_told(&mut self) {
        if self.s.sense[0] == key::ATTENTION {
            self.s.sense = why::NONE;
        }
        self.s.knows = true;
    }
    /// What there is to tell, which is told once.
    fn told(&mut self) -> Sense {
        let what = std::mem::take(&mut self.s.attention);
        if what == why::TAKEN_OUT && std::mem::take(&mut self.s.changed) {
            self.s.attention = why::CHANGED;
        }
        what
    }

    /// A command begins, when it is known what there is in the drive.
    pub fn begin(&mut self, p: &Cdb) -> Act {
        // These have nothing to do with it, or it is the reason of the command before.
        let apart = matches!(p[0], 0x12 | 0xa0 | 0x46 | 0x4a) || p[0] == 0x03 && self.s.sense != why::NONE && !self.s.knows;
        if !apart && self.s.attention != why::NONE {
            return Act::Wrong(self.told());
        }
        if p[0] != 0x03 {
            self.s.sense = why::NONE;
        }
        self.s.knows = false;
        self.does(p).unwrap_or_else(Act::Wrong)
    }
    fn does(&mut self, p: &Cdb) -> Result<Act, Sense> {
        let cd = self.setup.cd;
        let ready = |u: &Self| if u.ready() { Ok(()) } else { Err(why::EMPTY) };
        Ok(match p[0] {
            0x00 => {
                ready(self)?;
                Act::Good
            }
            0x03 => {
                let mut sense = std::mem::take(&mut self.s.sense);
                if sense == why::NONE && cd && !self.ready() {
                    sense = why::EMPTY;
                }
                let mut b = sense_as(p, sense);
                if sense != why::NONE {
                    b.truncate(p[4].into());
                    return Ok(if b.is_empty() { Act::Good } else { Act::Give(b) });
                }
                self.give(b, p[4].into())
            }
            0x12 => {
                let asked = usize::from(wide(p, 3));
                let b = match (p[1] & 1, p[2]) {
                    (0, 0) => self.setup.inquiry(asked),
                    (1, page) => self.setup.vital(page).ok_or(why::FIELD)?,
                    _ => return Err(why::FIELD),
                };
                self.give(b, asked)
            }
            0x1a => self.modes(p[2], false, p[1] & 8 == 0).map(|b| self.give(b, p[4].into()))?,
            0x5a => self.modes(p[2], true, p[1] & 8 == 0).map(|b| self.give(b, wide(p, 7).into()))?,
            0x15 | 0x55 => {
                let len = if p[0] == 0x15 { p[4].into() } else { u32::from(wide(p, 7)) };
                if len == 0 {
                    return Ok(Act::Good);
                }
                // By pages, and only for now.
                if p[1] & 0x11 != 0x10 {
                    return Err(why::FIELD);
                }
                Act::Take(len)
            }
            0x1b => {
                // The tray moves only if the guest does not speak of power.
                if self.setup.removable && p[4] & 0xf0 == 0 && p[4] & 2 != 0 {
                    let start = p[4] & 1 != 0;
                    if !start && !self.s.open && self.s.locked {
                        return Err(if self.there() { why::LOCKED } else { why::LOCKED_EMPTY });
                    }
                    self.s.open = !start;
                }
                Act::Good
            }
            0x1e => {
                self.s.locked = p[4] & 1 != 0;
                Act::Good
            }
            0x25 => {
                ready(self)?;
                // The end of all of it, whichever block is said to begin from.
                if p[8] & 1 == 0 && long(p, 2) != 0 {
                    return Err(why::FIELD);
                }
                self.s.blocks = self.blocks();
                let last = u32::try_from(self.s.blocks.saturating_sub(1)).unwrap_or(u32::MAX);
                Act::Give([last.to_be_bytes(), self.setup.block.to_be_bytes()].concat())
            }
            0x9e if p[1] & 0x1f == 0x10 => {
                ready(self)?;
                if p[14] & 1 == 0 && (long(p, 2) | long(p, 6)) != 0 {
                    return Err(why::FIELD);
                }
                self.s.blocks = self.blocks();
                let mut b = self.s.blocks.saturating_sub(1).to_be_bytes().to_vec();
                b.extend(self.setup.block.to_be_bytes());
                b.extend([0, (self.setup.physical / self.setup.block).trailing_zeros() as u8, u8::from(self.setup.grain != 0) << 7]);
                self.give(b, long(p, 10).min(8192) as usize)
            }
            0x9e => return Err(why::FIELD),
            // One bus, and all that was written in it: what is asked for to be safe is all of it.
            0x35 => Act::Flush,
            0x16 | 0x17 => Act::Good,
            0x56 | 0x57 => self.give(vec![], wide(p, 7).into()),
            // There is nothing to do, also if the guest has a list of what is wrong in it.
            0x04 if p[1] & 0x10 != 0 => Act::Take(4),
            0x04 => Act::Good,
            0x2b => {
                ready(self)?;
                if blocks(p).0 >= self.s.blocks {
                    return Err(why::BEYOND);
                }
                Act::Good
            }
            0x08 | 0x28 | 0xa8 | 0x88 => {
                ready(self)?;
                let (at, len) = self.place(p)?;
                if len == 0 { Act::Good } else { Act::Move(Move { write: false, at, len, safe: p[0] != 0x08 && p[1] & 8 != 0 }) }
            }
            0x0a | 0x2a | 0xaa | 0x8a | 0x2e | 0xae | 0x8e => {
                ready(self)?;
                self.writable()?;
                let (at, len) = self.place(p)?;
                let checked = matches!(p[0], 0x2e | 0xae | 0x8e);
                let safe = checked || p[0] != 0x0a && p[1] & 8 != 0 || !self.s.keeps_writes;
                if len == 0 { Act::Good } else { Act::Move(Move { write: true, at, len, safe }) }
            }
            // Without bytes to compare with, there is nothing that a drive of this kind can find.
            0x2f | 0xaf | 0x8f => {
                if p[1] & 6 != 0 {
                    return Err(why::FIELD);
                }
                Act::Good
            }
            0x41 | 0x93 => {
                ready(self)?;
                self.writable()?;
                if p[1] & 0x16 != 0 {
                    return Err(why::FIELD);
                }
                let (first, count) = blocks(p);
                if count == 0 {
                    return Err(why::FIELD);
                }
                self.within(first, count)?;
                // The guest says by itself that they are zeros.
                if p[0] == 0x93 && p[1] & 1 != 0 { self.same(p, &[]) } else { Act::Take(self.setup.block) }
            }
            0x42 if !cd => {
                ready(self)?;
                self.writable()?;
                if p[1] & 1 != 0 {
                    return Err(why::FIELD);
                }
                match wide(p, 7) {
                    0 => Act::Good,
                    n => Act::Take(n.into()),
                }
            }
            0xa0 => return Err(why::FIELD),
            0x43 if cd => {
                ready(self)?;
                let b = packet::contents(self.blocks(), p[1] & 2 != 0, p[6], p[2] & 0xf).ok_or(why::FIELD)?;
                self.give(b, wide(p, 7).into())
            }
            0x46 if cd => {
                let now: [u8; 2] = match self.blocks() {
                    _ if !self.ready() => [0, 0],
                    n if packet::is_dvd(n) => [0, 0x10],
                    _ => [0, 8],
                };
                let mut b = vec![0, 0, 0, 36, 0, 0, now[0], now[1], 0, 0, 3, 8];
                for kind in [[0, 0x10], [0, 8]] {
                    b.extend([kind[0], kind[1], u8::from(kind == now), 0]);
                }
                // What all have, by ATAPI and SCSI; and that its disc can be taken out, with a tray.
                b.extend([0, 1, 0x0b, 8, 0, 0, 0, 1, 1, 0, 0, 0]);
                b.extend([0, 3, 0x0b, 4, 0x39, 0, 0, 0]);
                self.give(b, wide(p, 7).into())
            }
            0x4a if cd => self.events(p)?,
            0x51 if cd => {
                ready(self)?;
                if p[1] & 7 != 0 {
                    return Err(why::FIELD);
                }
                let mut b = vec![0; 34];
                // It is closed, with one session and one track, for any use.
                b[1..8].copy_from_slice(&[32, 0x0e, 1, 1, 1, 1, 0x20]);
                self.give(b, wide(p, 7).into())
            }
            0xad if cd => {
                ready(self)?;
                let mut short = [0; 12];
                short.copy_from_slice(&p[..12]);
                let b = packet::structure(self.blocks(), &short).map_err(|code| [key::ILLEGAL, code, 0])?;
                self.give(b, wide(p, 8).into())
            }
            0xbd if cd => self.give(vec![0, 0, 0, 0, 0, 1, 0, 0], wide(p, 8).into()),
            0xbd => return Err(why::FIELD),
            _ => return Err(why::COMMAND),
        })
    }
    /// Those bytes and zeros after them, up to what was asked for: whoever looks at all that it asked for finds nothing of before.
    fn give(&self, mut b: Vec<u8>, asked: usize) -> Act {
        b.resize(asked, 0);
        if b.is_empty() { Act::Good } else { Act::Give(b) }
    }
    fn writable(&self) -> Result<(), Sense> {
        if self.setup.cd || self.read_only() { Err(why::READ_ONLY) } else { Ok(()) }
    }
    fn within(&self, first: u64, count: u64) -> Result<(), Sense> {
        if first.checked_add(count).is_some_and(|end| end <= self.s.blocks) { Ok(()) } else { Err(why::BEYOND) }
    }
    /// Where a read or a write goes, in bytes.
    fn place(&self, p: &Cdb) -> Result<(u64, u64), Sense> {
        // Protection of each block: there is none. In the short ones it was the number of the unit.
        if p[1] & 0xe0 != 0 {
            return Err(why::FIELD);
        }
        let (first, count) = blocks(p);
        self.within(first, count)?;
        Ok((first * u64::from(self.setup.block), count * u64::from(self.setup.block)))
    }
    fn same(&self, p: &Cdb, block: &[u8]) -> Act {
        let ((first, count), size) = (blocks(p), u64::from(self.setup.block));
        let (at, len, safe) = (first * size, count * size, !self.s.keeps_writes);
        if block.iter().all(|b| *b == 0) { Act::Zero { at, len, holes: p[1] & 8 != 0, safe } } else { Act::Same { at, len, block: block.to_vec(), safe } }
    }

    /// GET EVENT STATUS NOTIFICATION: what happened with the disc.
    fn events(&mut self, p: &Cdb) -> Result<Act, Sense> {
        const DISC: u8 = 4;
        // It never waits for something to happen.
        if p[1] & 1 == 0 {
            return Err(why::FIELD);
        }
        let mut b = vec![0, 0, 0x80, 1 << DISC];
        if p[4] & 1 << DISC != 0 {
            let how = if self.s.open { 1 } else if self.there() { 2 } else { 0 };
            let what = if self.s.open {
                0
            } else if std::mem::take(&mut self.s.news) {
                2
            } else if std::mem::take(&mut self.s.wants_out) {
                1
            } else {
                0
            };
            b = vec![0, 4, DISC, 1 << DISC, what, how, 0, 0];
        }
        Ok(self.give(b, wide(p, 7).into()))
    }

    /// The guest gave what a command asked for with [`Act::Take`].
    pub fn taken(&mut self, p: &Cdb, b: &[u8]) -> Act {
        match p[0] {
            0x15 | 0x55 => match self.select(b, p[0] == 0x55) {
                Ok(true) => Act::Flush,
                Ok(false) => Act::Good,
                Err(why) => Act::Wrong(why),
            },
            0x41 | 0x93 => self.same(p, b),
            0x42 => self.unmap(b).unwrap_or_else(Act::Wrong),
            _ => Act::Good,
        }
    }
    /// Those before one that cannot be are given back.
    fn unmap(&self, b: &[u8]) -> Result<Act, Sense> {
        let list = b.get(8..).ok_or(why::LENGTH)?;
        let len = usize::from(b[2]) << 8 | usize::from(b[3]);
        let whole = usize::from(b[0]) << 8 | usize::from(b[1]);
        if whole + 2 > b.len() || len > list.len() || !len.is_multiple_of(16) || len / 16 > RANGES {
            return Err(why::LENGTH);
        }
        let size = u64::from(self.setup.block);
        let (mut ranges, mut ends) = (Vec::new(), why::NONE);
        for d in list[..len].as_chunks::<16>().0 {
            let first = d[..8].iter().fold(0, |n, b| n << 8 | u64::from(*b));
            let count = d[8..12].iter().fold(0, |n, b| n << 8 | u64::from(*b));
            if let Err(why) = self.within(first, count) {
                ends = why;
                break;
            }
            if count > 0 {
                ranges.push((first * size, count * size));
            }
        }
        Ok(match (ranges.is_empty(), ends) {
            (true, why::NONE) => Act::Good,
            (true, why) => Act::Wrong(why),
            _ => Act::Back { ranges, ends },
        })
    }

    /// The drive could not do it.
    pub fn failed(&self, write: bool, answer: &Answer) -> Sense {
        match answer {
            _ if !self.there() => why::EMPTY,
            Answer::NoRoom => why::FULL,
            _ if write => why::FAILED,
            _ => why::UNREADABLE,
        }
    }
}

/// What REQUEST SENSE gives, in the form that it was asked for.
pub(super) fn sense_as(p: &Cdb, sense: Sense) -> Vec<u8> {
    if p[1] & 1 != 0 { vec![0x72, sense[0], sense[1], sense[2], 0, 0, 0, 0] } else { super::fixed(sense).to_vec() }
}
