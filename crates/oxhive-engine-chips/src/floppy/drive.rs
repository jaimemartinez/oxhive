// From: hw/block/fdc.c
// From: hw/block/fdc-internal.h
//
// Copyright (c) 2003, 2007 Jocelyn Mayer
// Copyright (c) 2008 Hervé Poussineau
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
//! The drives of the floppy, and which disk there is in each one.
use oxhive_engine_base::*;

choice! {
    /// What a drive takes. A drive that there is not takes nothing.
    pub enum Takes {
        Nothing = 0,
        /// 5 1/4 inches, 1.2 MB.
        F120 = 1,
        /// 3 1/2 inches, 1.44 MB.
        F144 = 2,
        /// 3 1/2 inches, 2.88 MB.
        F288 = 3,
    }
}

impl Takes {
    pub fn of(text: &str) -> Option<Takes> {
        Some(match text {
            "none" => Takes::Nothing,
            "120" => Takes::F120,
            "144" => Takes::F144,
            "288" => Takes::F288,
            _ => return None,
        })
    }
    /// Of a drive of which nobody said what it takes: what its first disk is, or `fallback`.
    pub fn of_disk(bytes: Option<u64>, fallback: Takes) -> Takes {
        bytes.and_then(|b| known(b / SECTOR as u64)).map_or(fallback, |f| f.takes)
    }
    /// The number that it has in the memory of the clock of a PC.
    pub fn in_clock(self) -> u8 {
        match self {
            Takes::Nothing => 0,
            Takes::F120 => 2,
            Takes::F144 => 4,
            Takes::F288 => 5,
        }
    }
    fn is_small(self) -> bool {
        self != Takes::F120
    }
}

/// How fast its bits go, as the guest says it.
const K500: u8 = 0;
const K300: u8 = 1;
const K250: u8 = 2;
const M1: u8 = 3;

struct Format {
    takes: Takes,
    sectors: u8,
    tracks: u8,
    sides: u8,
    rate: u8,
}
const fn f(takes: Takes, sectors: u8, tracks: u8, sides: u8, rate: u8) -> Format {
    Format { takes, sectors, tracks, sides, rate }
}
/// The first one of each kind is the usual one.
static FORMATS: [Format; 32] = [
    f(Takes::F144, 18, 80, 2, K500),
    f(Takes::F144, 20, 80, 2, K500),
    f(Takes::F144, 21, 80, 2, K500),
    f(Takes::F144, 21, 82, 2, K500),
    f(Takes::F144, 21, 83, 2, K500),
    f(Takes::F144, 22, 80, 2, K500),
    f(Takes::F144, 23, 80, 2, K500),
    f(Takes::F144, 24, 80, 2, K500),
    f(Takes::F288, 36, 80, 2, M1),
    f(Takes::F288, 39, 80, 2, M1),
    f(Takes::F288, 40, 80, 2, M1),
    f(Takes::F288, 44, 80, 2, M1),
    f(Takes::F288, 48, 80, 2, M1),
    f(Takes::F144, 9, 80, 2, K250),
    f(Takes::F144, 10, 80, 2, K250),
    f(Takes::F144, 10, 82, 2, K250),
    f(Takes::F144, 10, 83, 2, K250),
    f(Takes::F144, 13, 80, 2, K250),
    f(Takes::F144, 14, 80, 2, K250),
    f(Takes::F120, 15, 80, 2, K500),
    f(Takes::F120, 18, 80, 2, K500),
    f(Takes::F120, 18, 82, 2, K500),
    f(Takes::F120, 18, 83, 2, K500),
    f(Takes::F120, 20, 80, 2, K500),
    f(Takes::F120, 9, 80, 2, K250),
    f(Takes::F120, 11, 80, 2, K250),
    f(Takes::F120, 9, 40, 2, K300),
    f(Takes::F120, 9, 40, 1, K300),
    f(Takes::F120, 10, 41, 2, K300),
    f(Takes::F120, 10, 42, 2, K300),
    f(Takes::F120, 8, 40, 2, K250),
    f(Takes::F120, 8, 40, 1, K250),
];
/// The same size as one of 5 1/4, that is likelier.
static LAST: Format = f(Takes::F144, 9, 80, 1, K250);

/// The likeliest format of a disk of so many sectors.
fn known(sectors: u64) -> Option<&'static Format> {
    FORMATS.iter().chain([&LAST]).find(|f| u64::from(f.sides) * u64::from(f.tracks) * u64::from(f.sectors) == sectors)
}
/// The format of a disk of so many sectors in such a drive.
fn format(drive: Takes, sectors: u64) -> &'static Format {
    let all = || FORMATS.iter().chain([&LAST]);
    let size = |f: &Format| u64::from(f.sides) * u64::from(f.tracks) * u64::from(f.sectors);
    all()
        .find(|f| f.takes == drive && size(f) == sectors)
        .or_else(|| all().find(|f| f.takes.is_small() == drive.is_small() && size(f) == sectors))
        .or_else(|| all().find(|f| f.takes == drive))
        .unwrap_or(&FORMATS[0])
}

pub const SECTOR: usize = 512;

state! {
    pub struct Drive: "floppy", version 1 {
        pub takes: Takes,
        /// Where its head is.
        pub side: u8,
        pub track: u8,
        pub sector: u8,
        pub perpendicular: u8,
        /// Of the disk: its bytes, or `None` if there is none, and its form.
        pub bytes: Option<u64>,
        pub read_only: bool,
        pub two_sides: bool,
        pub sectors: u8,
        pub tracks: u8,
        pub rate: u8,
        /// It was changed, and the head has not moved since.
        pub changed: bool,
        /// The last change of disk that it knows, and the request for the next one.
        pub seen: u64,
        pub asked: Option<Ask>,
    }
}

/// How it went to look for a sector.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Sought {
    Here,
    Moved,
    NoTrack,
    NoSector,
}

impl Drive {
    /// Without a disk. The head can go anywhere if the drive is there.
    pub fn new(takes: Takes) -> Drive {
        let most = if takes == Takes::Nothing { 0 } else { 0xff };
        Drive {
            takes,
            side: 0,
            track: 0,
            sector: 0,
            perpendicular: 0,
            bytes: None,
            read_only: true,
            two_sides: false,
            sectors: most,
            tracks: most,
            rate: K500,
            changed: true,
            seen: 0,
            asked: None,
        }
    }
    pub fn is_there(&self) -> bool {
        self.takes != Takes::Nothing
    }

    /// Another disk, or none. `any`: what the drive takes is not known yet, and it is what this disk is.
    pub fn put_in(&mut self, change: u64, bytes: Option<u64>, read_only: bool, any: bool) {
        (self.seen, self.bytes, self.read_only, self.changed) = (change, bytes, read_only, true);
        let Some(bytes) = bytes else {
            (self.sectors, self.tracks) = (0xff, 0xff);
            return;
        };
        let sectors = bytes / SECTOR as u64;
        if any && let Some(f) = known(sectors) {
            self.takes = f.takes;
        }
        let f = format(self.takes, sectors);
        (self.two_sides, self.sectors, self.tracks, self.rate) = (f.sides == 2, f.sectors, f.tracks, f.rate);
    }

    /// The number of a sector from the beginning of the disk, from 1.
    fn number(&self, side: u8, track: u8, sector: u8) -> u64 {
        let sides = if self.two_sides { 2 } else { 1 };
        (u64::from(track) * sides + u64::from(side)) * u64::from(self.sectors) + u64::from(sector)
    }
    /// Where the sector that is under the head begins, if the disk has it.
    pub fn at(&self) -> Option<u64> {
        let at = self.number(self.side, self.track, self.sector).checked_sub(1)? * SECTOR as u64;
        self.bytes.is_some_and(|bytes| at + SECTOR as u64 <= bytes).then_some(at)
    }

    pub fn seek(&mut self, side: u8, track: u8, sector: u8) -> Sought {
        if track > self.tracks || side > u8::from(self.two_sides) {
            return Sought::NoTrack;
        }
        if sector > self.sectors {
            return Sought::NoSector;
        }
        let mut how = Sought::Here;
        if self.number(side, track, sector) != self.number(self.side, self.track, self.sector) {
            if track != self.track {
                how = Sought::Moved;
                self.changed &= self.bytes.is_none();
            }
            (self.side, self.track, self.sector) = (side, track, sector);
        }
        if self.bytes.is_none() { Sought::NoTrack } else { how }
    }

    pub fn check(&self) -> bool {
        self.side < 2 && self.rate < 4 && self.perpendicular < 16 && (self.is_there() || self.bytes.is_none())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_disk_it_is() {
        let of = |drive, kb: u64| {
            let f = format(drive, kb * 2);
            (f.takes, f.sectors, f.tracks, f.sides, f.rate)
        };
        assert_eq!(of(Takes::F144, 1440), (Takes::F144, 18, 80, 2, K500));
        assert_eq!(of(Takes::F288, 1440), (Takes::F144, 18, 80, 2, K500));
        assert_eq!(of(Takes::F120, 1440), (Takes::F120, 18, 80, 2, K500));
        assert_eq!(of(Takes::F144, 720), (Takes::F144, 9, 80, 2, K250));
        assert_eq!(of(Takes::F144, 360), (Takes::F144, 9, 80, 1, K250));
        assert_eq!(of(Takes::F120, 360), (Takes::F120, 9, 40, 2, K300));
        assert_eq!(of(Takes::F288, 1000), (Takes::F288, 36, 80, 2, M1));
        let mut d = Drive::new(Takes::F288);
        d.put_in(1, Some(1200 * 1024), false, true);
        assert_eq!((d.takes, d.sectors), (Takes::F120, 15));
        assert_eq!([Some(1440 << 10), Some(5), None].map(|b| Takes::of_disk(b, Takes::F288)), [Takes::F144, Takes::F288, Takes::F288]);
    }

    #[test]
    fn where_a_sector_is() {
        let mut d = Drive::new(Takes::F144);
        assert_eq!((d.seek(0, 3, 1), d.track, d.changed, d.at()), (Sought::NoTrack, 3, true, None));
        d.put_in(1, Some(1440 * 1024), false, false);
        assert_eq!((d.seek(1, 2, 3), d.at(), d.changed), (Sought::Moved, Some((5 * 18 + 2) * 512), false));
        assert_eq!((d.seek(1, 2, 19), d.seek(0, 81, 1), d.seek(1, 2, 4)), (Sought::NoSector, Sought::NoTrack, Sought::Here));
        // The one after the last track, and the one before the first sector.
        assert_eq!((d.seek(0, 80, 1), d.at()), (Sought::Moved, None));
        assert_eq!((d.seek(0, 0, 0), d.at()), (Sought::Moved, None));
    }
}
