// From: hw/ide/atapi.c
// From: hw/block/cdrom.c
// Public: SCSI Multi-Media Commands - 5 (MMC-5), T10/1675-D
//
// Release 10.0.16 of QEMU.
//
// QEMU ATAPI CD-ROM Emulator
//
// Copyright (c) 2006 Fabrice Bellard
//
// QEMU ATAPI Emulation
//
// Copyright (c) 2003 Fabrice Bellard
// Copyright (c) 2006 Openedhand Ltd.
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL
// THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
// THE SOFTWARE.
//! The commands of a CD, that come to it in packets of 12 bytes.
use super::{ABORTED, Act, CD_SECTOR, Drive, GOOD, IS_COMMAND, Move, RAW_SECTOR, TO_GUEST, status};
use oxhive_engine_base::Answer;

mod key {
    pub const NOT_READY: u8 = 2;
    pub const MEDIUM: u8 = 3;
    pub const ILLEGAL: u8 = 5;
    pub const ATTENTION: u8 = 6;
}
mod why {
    pub const UNREADABLE: u8 = 0x11;
    pub const COMMAND: u8 = 0x20;
    pub const BEYOND: u8 = 0x21;
    pub const FIELD: u8 = 0x24;
    pub const CHANGED: u8 = 0x28;
    pub const FORMAT: u8 = 0x30;
    pub const SAVED: u8 = 0x39;
    pub const EMPTY: u8 = 0x3a;
    pub const TOO_SHORT: u8 = 0x4b;
    pub const LOCKED: u8 = 0x53;
}
/// With more sectors of 512 than these it is a DVD: 80 minutes.
const MOST_OF_CD: u64 = 80 * 60 * 75 * 4;

/// What a command needs or may do.
mod may {
    /// It goes on although there is something that the guest was not told.
    pub const ATTENTION: u8 = 1;
    pub const NEEDS_DISC: u8 = 2;
    /// It never gives data, or it looks by itself at whether it can.
    pub const NO_DATA: u8 = 4;
}

fn wide(p: &[u8], at: usize) -> u16 {
    p.get(at..at + 2).map_or(0, |b| u16::from(b[0]) << 8 | u16::from(b[1]))
}
fn long(p: &[u8], at: usize) -> u32 {
    u32::from(wide(p, at)) << 16 | u32::from(wide(p, at + 2))
}
/// Minutes, seconds and frames.
pub fn as_time(at: u64) -> [u8; 3] {
    let at = at + 150;
    [(at / 75 / 60) as u8, (at / 75 % 60) as u8, (at % 75) as u8]
}
/// What goes before the data of a sector that is read whole. After them 288 bytes at 0 go: the sums are not worked out.
pub fn before_raw(at: u64) -> [u8; 16] {
    let mut b = [0xff; 16];
    (b[0], b[11]) = (0, 0);
    b[12..15].copy_from_slice(&as_time(at));
    b[15] = 1;
    b
}
/// An address as the guest asked for it.
fn place(times: bool, at: u64) -> [u8; 4] {
    if times {
        let [m, s, f] = as_time(at);
        [0, m, s, f]
    } else {
        (at as u32).to_be_bytes()
    }
}
/// Text of a fixed length.
fn text(out: &mut Vec<u8>, text: &str, len: usize) {
    out.extend(text.bytes().chain(std::iter::repeat(b' ')).take(len));
}

impl Drive<'_> {
    fn disc(&self) -> bool {
        !self.s.open && self.s.sectors() > 0
    }
    fn there(&self) -> bool {
        self.s.medium.as_ref().is_some_and(|m| m.there)
    }
    /// The first block that is not there.
    fn end(&self) -> u64 {
        self.s.sectors() / (CD_SECTOR / super::SECTOR)
    }

    fn good(&mut self) -> Act {
        self.packet_given();
        Act::End { tells: true }
    }
    /// All that the packet gives was taken.
    pub fn packet_given(&mut self) {
        self.s.error = 0;
        self.s.status = GOOD;
        self.s.count = self.s.count & !7 | TO_GUEST | IS_COMMAND;
    }
    fn wrong(&mut self, key: u8, why: u8) -> Act {
        self.s.error = key << 4;
        self.s.status = status::READY | status::ERROR;
        self.s.count = self.s.count & !7 | TO_GUEST | IS_COMMAND;
        self.s.sense = (key, why);
        Act::End { tells: true }
    }
    /// The drive below failed.
    pub fn packet_failed(&mut self, _why: &Answer) {
        if self.there() { self.wrong(key::MEDIUM, why::UNREADABLE) } else { self.wrong(key::NOT_READY, why::EMPTY) };
    }
    /// How many bytes at most in each piece, by program. An odd number is only for the last one.
    pub fn limit(&self) -> u16 {
        let n = u16::from(self.s.high[0]) << 8 | u16::from(self.s.low[0]);
        if n == 0xffff { 0xfffe } else { n }
    }
    fn give(&mut self, mut bytes: Vec<u8>, most: usize) -> Act {
        bytes.truncate(most);
        if bytes.is_empty() {
            return self.good();
        }
        self.s.status = GOOD;
        Act::Give(bytes)
    }

    /// The guest gave the packet of the command that is under way. What it says with `Give` or `Move` ends with `packet_given`.
    pub fn packet(&mut self, p: &[u8; 12]) -> Act {
        let needs = match p[0] {
            0x03 | 0x12 | 0x46 | 0x4a => may::ATTENTION,
            0x00 | 0x2b | 0xbe => may::NEEDS_DISC | may::NO_DATA,
            0x25 | 0x28 | 0x43 | 0x51 | 0xa8 | 0xad => may::NEEDS_DISC,
            0x5a | 0xbd => 0,
            // Those that there are not, too: what is told comes before.
            _ => may::NO_DATA,
        };
        let dma = self.s.feature[0] & 1 != 0;
        if needs & may::ATTENTION == 0 {
            if self.s.sense.0 == key::ATTENTION {
                self.s.error = 0x20 | key::ATTENTION << 4;
                self.s.status = status::ERROR;
                self.s.count = 0;
                return Act::End { tells: true };
            }
            if !self.s.open && self.there() && self.s.changed != 0 {
                let first = self.s.changed == 1;
                self.s.changed = if first { 2 } else { 0 };
                return if first { self.wrong(key::NOT_READY, why::EMPTY) } else { self.wrong(key::ATTENTION, why::CHANGED) };
            }
        }
        if needs & may::NEEDS_DISC != 0 && !self.disc() {
            return self.wrong(key::NOT_READY, why::EMPTY);
        }
        // By program the guest says how much it takes each time, and nothing is not enough.
        if needs & may::NO_DATA == 0 && !dma && self.limit() == 0 {
            return self.no_room();
        }
        match p[0] {
            0x00 | 0xbb => self.good(),
            0x03 => {
                let (key, why) = self.s.sense;
                if key == key::ATTENTION {
                    self.s.sense.0 = 0;
                }
                let mut b = vec![0; 18];
                (b[0], b[2], b[7], b[12]) = (0xf0, key, 10, why);
                self.give(b, p[4].into())
            }
            0x12 => self.inquiry(p),
            0x1b => self.start_stop(p),
            0x1e => {
                self.s.locked = p[4] & 1 != 0;
                self.good()
            }
            0x25 => {
                let mut b = (self.end().wrapping_sub(1) as u32).to_be_bytes().to_vec();
                b.extend((CD_SECTOR as u32).to_be_bytes());
                self.give(b, 8)
            }
            0x28 => self.read(p, wide(p, 7).into(), 0x10),
            0xa8 => self.read(p, long(p, 6), 0x10),
            0xbe => self.read(p, long(p, 5) & 0xff_ffff, p[9] & 0xf8),
            0x2b => {
                if u64::from(long(p, 2)) >= self.end() {
                    return self.wrong(key::ILLEGAL, why::BEYOND);
                }
                self.good()
            }
            0x43 => self.contents(p),
            0x46 => self.features(p),
            0x4a => self.events(p),
            0x51 => {
                if p[1] & 7 != 0 {
                    return self.wrong(key::ILLEGAL, why::FIELD);
                }
                let mut b = vec![0; 34];
                // It is closed, with one session and one track, for any use.
                b[1..8].copy_from_slice(&[32, 0x0e, 1, 1, 1, 1, 0x20]);
                self.give(b, wide(p, 7).into())
            }
            0x5a => self.modes(p),
            0xad => self.structure(p),
            0xbd => self.give(vec![0, 0, 0, 0, 0, 1, 0, 0], wide(p, 8).into()),
            _ => self.wrong(key::ILLEGAL, why::COMMAND),
        }
    }
    fn no_room(&mut self) -> Act {
        self.s.status = status::READY | status::ERROR;
        self.s.error = ABORTED;
        Act::End { tells: true }
    }

    /// `what` says which part of each sector: 0x10 the data, 0xf8 all of it.
    fn read(&mut self, p: &[u8; 12], count: u32, what: u8) -> Act {
        if count == 0 {
            return self.good();
        }
        let (at, count) = (u64::from(long(p, 2)), u64::from(count));
        if at >= self.end() || count > self.end() - at {
            return self.wrong(key::ILLEGAL, why::BEYOND);
        }
        if what == 0 {
            return self.good();
        }
        let dma = self.s.feature[0] & 1 != 0;
        if !dma && self.limit() == 0 {
            return self.no_room();
        }
        let raw = match what {
            0x10 => false,
            0xf8 => true,
            _ => return self.wrong(key::ILLEGAL, why::FIELD),
        };
        self.s.status = GOOD;
        Act::Move(Move { write: false, at: at * CD_SECTOR, len: count * if raw { RAW_SECTOR } else { CD_SECTOR }, safe: false, dma, raw })
    }

    fn inquiry(&mut self, p: &[u8; 12]) -> Act {
        let most = usize::from(p[4]);
        let mut b;
        if p[1] & 1 != 0 {
            b = vec![5, p[2], 0, 0];
            match p[2] {
                0x00 => b.extend([0x00, 0x83]),
                0x83 => {
                    if b.len() + 24 > most {
                        return self.wrong(key::ILLEGAL, why::TOO_SHORT);
                    }
                    b.extend([2, 0, 0, 20]);
                    text(&mut b, self.setup.serial(), 20);
                    if b.len() + 72 <= most {
                        b.extend([2, 1, 0, 68]);
                        text(&mut b, "ATA", 8);
                        text(&mut b, self.setup.model(), 40);
                        text(&mut b, self.setup.serial(), 20);
                        if self.setup.wwn != 0 && b.len() + 12 <= most {
                            b.extend([1, 3, 0, 8]);
                            b.extend(self.setup.wwn.to_be_bytes());
                        }
                    }
                }
                _ => return self.wrong(key::ILLEGAL, why::FIELD),
            }
            b[3] = b.len() as u8 - 4;
        } else {
            b = vec![5, 0x80, 0, 0x21, 31, 0, 0, 0];
            text(&mut b, "QEMU", 8);
            text(&mut b, "QEMU DVD-ROM", 16);
            text(&mut b, &self.setup.version, 4);
        }
        self.give(b, most)
    }

    fn start_stop(&mut self, p: &[u8; 12]) -> Act {
        let start = p[4] & 1 != 0;
        // The tray moves only if the guest does not speak of power.
        if p[4] & 0xf0 == 0 && p[4] & 2 != 0 {
            if !start && !self.s.open && self.s.locked {
                let key = if self.there() { key::NOT_READY } else { key::ILLEGAL };
                return self.wrong(key, why::LOCKED);
            }
            self.s.open = !start;
        }
        self.good()
    }

    fn contents(&mut self, p: &[u8; 12]) -> Act {
        match contents(self.end(), p[1] & 2 != 0, p[6], p[9] >> 6) {
            Some(b) => self.give(b, wide(p, 7).into()),
            None => self.wrong(key::ILLEGAL, why::FIELD),
        }
    }

    /// GET CONFIGURATION: only the list of what discs it takes.
    fn features(&mut self, p: &[u8; 12]) -> Act {
        if p[2] != 0 || p[3] != 0 {
            return self.wrong(key::ILLEGAL, why::FIELD);
        }
        let now: [u8; 2] = match self.s.sectors() {
            _ if !self.disc() => [0, 0],
            n if n > MOST_OF_CD => [0, 0x10],
            _ => [0, 8],
        };
        let mut b = vec![0, 0, 0, 16, 0, 0, now[0], now[1], 0, 0, 3, 8];
        for kind in [[0, 0x10], [0, 8]] {
            b.extend([kind[0], kind[1], u8::from(kind == now), 0]);
        }
        self.give(b, wide(p, 7).into())
    }

    /// GET EVENT STATUS NOTIFICATION: what happened with the disc.
    fn events(&mut self, p: &[u8; 12]) -> Act {
        const DISC: u8 = 4;
        // It never waits for something to happen.
        if p[1] & 1 == 0 {
            return self.wrong(key::ILLEGAL, why::FIELD);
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
        self.give(b, wide(p, 7).into())
    }

    fn modes(&mut self, p: &[u8; 12]) -> Act {
        let page: Vec<u8> = match (p[2] >> 6, p[2] & 0x3f) {
            (3, _) => return self.wrong(key::ILLEGAL, why::SAVED),
            (0, 0x01) => vec![0x01, 6, 0, 5, 0, 0, 0, 0],
            (0, 0x0e) => [&[0x0e, 14][..], &[0; 14]].concat(),
            (0, 0x2a) => {
                // It reads all kinds of discs and plays sound, with a tray that can be locked and opened; four times the speed of a CD.
                let mut b = vec![0; 22];
                b[..5].copy_from_slice(&[0x2a, 20, 0x3b, 0, 0x71]);
                b[5] = 3 << 5;
                b[6] = 1 | 1 << 3 | 1 << 5 | if self.s.locked { 2 } else { 0 };
                b[8..10].copy_from_slice(&704u16.to_be_bytes());
                b[11] = 2;
                b[12..14].copy_from_slice(&512u16.to_be_bytes());
                b[14..16].copy_from_slice(&704u16.to_be_bytes());
                b
            }
            _ => return self.wrong(key::ILLEGAL, why::FIELD),
        };
        let mut b = ((page.len() + 6) as u16).to_be_bytes().to_vec();
        b.extend([0x70, 0, 0, 0, 0, 0]);
        b.extend(page);
        self.give(b, wide(p, 7).into())
    }

    fn structure(&mut self, p: &[u8; 12]) -> Act {
        match structure(self.end(), p) {
            Ok(b) => self.give(b, wide(p, 8).into()),
            Err(why) => self.wrong(key::ILLEGAL, why),
        }
    }
}

/// READ TOC of a disc with so many blocks: one session, from track 1 to track 1. `format` goes from 0 to 2.
pub fn contents(end: u64, times: bool, from: u8, format: u8) -> Option<Vec<u8>> {
    let mut b = vec![0, 0, 1, 1];
    match format {
        0 if from <= 1 || from == 0xaa => {
            if from <= 1 {
                b.extend([0, 0x14, 1, 0]);
                b.extend(place(times, 0));
            }
            b.extend([0, 0x16, 0xaa, 0]);
            b.extend(place(times, end));
        }
        1 => b.extend([0; 8]),
        2 => {
            b.extend([1, 0x14, 0, 0xa0, 0, 0, 0, 0, 1, 0, 0]);
            b.extend([1, 0x14, 0, 0xa1, 0, 0, 0, 0, 1, 0, 0]);
            b.extend([1, 0x14, 0, 0xa2, 0, 0, 0]);
            b.extend(place(times, end));
            b.extend([1, 0x14, 0, 1, 0, 0, 0]);
            b.extend(place(times, 0));
        }
        _ => return None,
    }
    let len = (b.len() - 2) as u16;
    b[..2].copy_from_slice(&len.to_be_bytes());
    Some(b)
}

/// Whether a disc with so many blocks is a DVD.
pub fn is_dvd(end: u64) -> bool {
    end * (CD_SECTOR / super::SECTOR) > MOST_OF_CD
}

/// READ DISC STRUCTURE, only of a DVD. If not, why.
pub fn structure(end: u64, p: &[u8; 12]) -> Result<Vec<u8>, u8> {
    let kind = p[7];
    if kind < 0xff && !is_dvd(end) {
        return Err(why::FORMAT);
    }
    if p[1] != 0 {
        return Err(why::FIELD);
    }
    let mut b = vec![0; 2052];
    let said: u16 = match kind {
        0x00 if p[6] == 0 => {
            // A DVD-ROM of 120 mm, of one layer.
            b[4..7].copy_from_slice(&[1, 0x0f, 1]);
            let last = (end.wrapping_sub(1) as u32).to_be_bytes();
            b[12..16].copy_from_slice(&last);
            b[16..20].copy_from_slice(&last);
            2050
        }
        0x01 => {
            b.truncate(8);
            6
        }
        0x04 => 2050,
        0xff => {
            b.truncate(20);
            for (to, (kind, len)) in b[4..].chunks_mut(4).zip([(0u8, 2052u16), (1, 8), (3, 192), (4, 2052)]) {
                (to[0], to[1]) = (kind, 0x40);
                to[2..].copy_from_slice(&len.to_be_bytes());
            }
            18
        }
        _ => return Err(why::FIELD),
    };
    b[..2].copy_from_slice(&said.to_be_bytes());
    Ok(b)
}
