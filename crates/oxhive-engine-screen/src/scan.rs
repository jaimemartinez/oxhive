// From: hw/display/vga.c
// From: hw/display/vga-helpers.h
// From: hw/display/vga-access.h
// Public: IBM VGA/XGA Technical Reference Manual, IBM, May 1992
//
// Release 10.0.16 of QEMU.
//
// Copyright (c) 2003-2004 Fabrice Bellard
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
//! The picture of a VGA. [`Scan`] is all that its registers say of it at one moment, in one thing: the size, where each row begins, how a point is written and the colours. Whoever draws has that and the memory, and nothing else, so a size
//! never goes with the points of another one. No address is trusted: each one is taken inside of the memory, that goes around, as in the chip.
use crate::chip::{VgaState, planes};
use crate::regs::{attribute as att, crt, dispi, graphics as gfx, sequencer as seq};
use crate::surface::Surface;
use oxhive_engine_base::Memory;

/// The most letters of a text: those of a bigger one are of a mode that is being changed.
const MOST_LETTERS: u32 = 160 * 100;
/// A set of letters: 256, with 32 rows of a byte each, one byte of every four.
const LETTERS: usize = 256 * 32 * 4;

/// How the points of a row are in the memory.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Points {
    /// Eight points in four bytes: a bit of each in each plane.
    Planes,
    /// The same, two bits together: those of a CGA.
    Pairs,
    /// A byte for each.
    Bytes,
    /// Of 15, 16, 24 or 32 bits, that say the colour.
    Colour(u8),
}

#[derive(Clone, Debug)]
struct Text {
    columns: u32,
    rows: u32,
    /// How wide a letter is (8, 9 or 16), and how high.
    wide: usize,
    high: u32,
    /// Where the two sets of letters are.
    letters: [u32; 2],
    /// The ninth point of those that draw lines goes on.
    lines_go_on: bool,
    /// Which letter has it, from the beginning of the memory, and which of its rows.
    cursor: Option<(u32, std::ops::RangeInclusive<u32>)>,
}

#[derive(Clone, Debug)]
struct Drawing {
    points: Points,
    /// Each point is seen twice, one at the side of the other.
    double: bool,
    big_first: bool,
    /// How many points of the memory are left out at the beginning of each row, and whether that ends where the picture splits.
    skip: usize,
    skip_ends: bool,
    /// Each row of the memory is seen so many times more.
    again: u32,
    /// The bits of the CRT that say where a CGA has its rows.
    mode: u8,
    planes: u32,
}

#[derive(Clone, Debug)]
enum What {
    Text(Text),
    Drawing(Drawing),
}

/// A picture as the registers of a card say it at one moment.
#[derive(Clone, Debug)]
pub struct Scan {
    width: u32,
    height: u32,
    /// Where it begins and how long a row is, in bytes, and the row after which it goes on from the beginning of the memory.
    start: u32,
    line: u32,
    split: u32,
    /// The size of the memory, less one: a power of 2.
    inside: u32,
    /// As 0x00RRGGBB.
    colours: Box<[u32; 256]>,
    what: What,
}

/// What there is to see.
#[derive(Clone, Debug)]
pub enum Seen {
    /// The guest has it off: black, of the size that it had.
    Off,
    /// It makes no sense now: a mode that is being changed. What was seen stays.
    Nothing,
    Picture(Box<Scan>),
}

/// Six bits as eight.
fn six(c: u8) -> u8 {
    let c = c & 0x3f;
    c << 2 | (c & 1) << 1 | c & 1
}
fn colour(palette: &[u8], n: usize, wide: bool) -> u32 {
    let c = |i: usize| palette.get(n * 3 + i).copied().unwrap_or(0);
    let c = |i| if wide { c(i) } else { six(c(i)) };
    u32::from_be_bytes([0, c(0), c(1), c(2)])
}

impl Seen {
    /// Of a card with so much memory: a power of 2.
    pub fn of(s: &VgaState, size: u32) -> Seen {
        if s.ar_index & att::SEEN == 0 {
            return Seen::Off;
        }
        let scan = if s.gr[gfx::MISC] & gfx::PICTURE != 0 { Scan::drawing(s, size) } else { Scan::text(s, size) };
        scan.map_or(Seen::Nothing, |s| Seen::Picture(Box::new(s)))
    }

    /// Draws what is to be seen. True if there was something. `blink`: the cursor is in the half in which it is seen.
    pub fn draw(&self, video: &Memory, to: &mut Surface, blink: bool) -> bool {
        match self {
            Seen::Off => to.black(),
            Seen::Nothing => return false,
            Seen::Picture(scan) => return scan.draw(video, to, blink),
        }
        true
    }
}

impl Scan {
    /// The 16 colours are chosen with the attributes, and the 256 are those that there are.
    fn new(s: &VgaState, size: u32, (width, height): (u32, u32), of_16: bool, what: What) -> Scan {
        let palette = s.palette.as_slice();
        let mut colours = Box::new([0; 256]);
        if of_16 {
            let page = s.ar[att::COLOUR];
            for (to, a) in colours.iter_mut().zip(&s.ar[..16]) {
                let n = if s.ar[att::MODE] & att::COLOUR_54 != 0 { (page & 0x0f) << 4 | a & 0x0f } else { (page & 0x0c) << 4 | a & 0x3f };
                *to = colour(palette, n.into(), false);
            }
        } else {
            for (n, to) in colours.iter_mut().enumerate() {
                *to = colour(palette, n, s.dac_wide);
            }
        }
        let (start, line, split) = if s.display_on() {
            (s.start.wrapping_mul(4), s.line, u32::MAX)
        } else {
            let start = u32::from(s.crt(crt::START_HIGH)) << 8 | u32::from(s.crt(crt::START_LOW));
            let split = u32::from(s.crt(crt::LINE_COMPARE)) | (u32::from(s.crt(crt::OVERFLOW)) & 0x10) << 4 | (u32::from(s.crt(crt::MAX_SCAN)) & 0x40) << 3;
            (start * 4, u32::from(s.crt(crt::OFFSET)) << 3, split)
        };
        Scan { width, height, start, line, split, inside: size - 1, colours, what }
    }

    fn text(s: &VgaState, size: u32) -> Option<Scan> {
        let high = u32::from(s.crt(crt::MAX_SCAN) & 0x1f) + 1;
        let clock = s.sequencer(seq::CLOCK);
        let wide = if clock & seq::HALF_CLOCK != 0 {
            16
        } else if clock & seq::EIGHT_DOTS != 0 {
            8
        } else {
            9
        };
        let columns = u32::from(s.crt(crt::H_DISPLAY_END)) + 1;
        // The mode of a CGA with 160 by 100 points is a text whose letters have two rows, and says so only in this.
        let rows = if s.crt(crt::V_TOTAL) == 100 { 100 } else { (s.last_line() + 1) / high };
        if !(2..=MOST_LETTERS).contains(&(columns * rows)) {
            return None;
        }
        let sets = s.sequencer(seq::LETTERS);
        let set = |n: u8| u32::from(n) * LETTERS as u32;
        let first = s.crt(crt::CURSOR_START);
        let rows_of_cursor = u32::from(first & 0x1f)..=u32::from(s.crt(crt::CURSOR_END) & 0x1f).min(high - 1);
        let cursor = (first & crt::NO_CURSOR == 0).then(|| (u32::from(s.crt(crt::CURSOR_HIGH)) << 8 | u32::from(s.crt(crt::CURSOR_LOW)), rows_of_cursor));
        let text = Text {
            columns,
            rows,
            wide,
            high,
            letters: [set(sets >> 4 & 1 | sets << 1 & 6), set(sets >> 5 & 1 | sets >> 1 & 6)],
            lines_go_on: s.ar[att::MODE] & att::LINES_GO_ON != 0,
            cursor,
        };
        Some(Scan::new(s, size, (columns * wide as u32, rows * high), true, What::Text(text)))
    }

    fn drawing(s: &VgaState, size: u32) -> Option<Scan> {
        let on = s.display_on();
        let (width, height) = if on {
            (s.display[dispi::WIDTH].into(), s.display[dispi::HEIGHT].into())
        } else {
            ((u32::from(s.crt(crt::H_DISPLAY_END)) + 1) * 8, s.last_line() + 1)
        };
        let half = s.sequencer(seq::CLOCK) & seq::HALF_CLOCK != 0;
        let (points, double) = match (s.gr[gfx::MODE] >> 5 & 3, s.display[dispi::BITS]) {
            (0, _) => (Points::Planes, half),
            (1, _) => (Points::Pairs, half),
            (_, 8) if on => (Points::Bytes, false),
            (_, bits @ (15 | 16 | 24 | 32)) if on => (Points::Colour(bits as u8), false),
            _ => (Points::Bytes, true),
        };
        let of_16 = matches!(points, Points::Planes | Points::Pairs);
        // In the planes each step is a point, and in bytes there are two steps for each.
        let steps = if on || matches!(points, Points::Colour(_)) { 0 } else { usize::from(s.ar[att::PANNING] & 7) };
        let scan = s.crt(crt::MAX_SCAN);
        let twice = u32::from(scan >> 7);
        let mode = s.crt(crt::MODE);
        let drawing = Drawing {
            points,
            double,
            big_first: s.big_first,
            skip: if of_16 { steps } else { steps / 2 },
            skip_ends: s.ar[att::MODE] & att::PANNING_SPLITS != 0,
            // Those of a CGA have their rows by themselves.
            again: if mode & 1 != 0 { ((u32::from(scan & 0x1f) + 1) << twice) - 1 } else { twice },
            mode,
            planes: planes(s.ar[att::PLANES] & 0x0f),
        };
        // The 256 colours of a VGA are of half as many points as it says, each one twice, and the others that are double are twice as many.
        let seen = if double && of_16 { width * 2 } else { width };
        Some(Scan::new(s, size, (seen, height), of_16, What::Drawing(drawing)))
    }

    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }
    pub fn is_text(&self) -> bool {
        matches!(self.what, What::Text(_))
    }

    /// Copies from the memory, that goes around.
    fn copy(&self, video: &Memory, at: u32, out: &mut [u8]) {
        let mut at = at & self.inside;
        let mut out = out;
        while !out.is_empty() {
            let n = out.len().min((self.inside - at) as usize + 1);
            let (now, rest) = out.split_at_mut(n);
            if video.read(at.into(), now).is_err() {
                now.fill(0);
            }
            (out, at) = (rest, 0);
        }
    }

    fn draw(&self, video: &Memory, to: &mut Surface, blink: bool) -> bool {
        if to.size(self.width, self.height).is_err() {
            return false;
        }
        match &self.what {
            What::Text(text) => self.draw_text(text, video, to, blink),
            What::Drawing(how) => self.draw_points(how, video, to),
        }
        true
    }

    fn draw_text(&self, t: &Text, video: &Memory, to: &mut Surface, blink: bool) {
        let sets = t.letters.map(|at| {
            let mut all = vec![0; LETTERS];
            self.copy(video, at, &mut all);
            all
        });
        let mut row = vec![0u8; t.columns as usize * 4];
        let mut points = vec![0u32; self.width as usize];
        let mut start = self.start;
        for y in 0..t.rows {
            self.copy(video, start, &mut row);
            for line in 0..t.high {
                for ((n, cell), out) in (0..).zip(row.as_chunks::<4>().0).zip(points.chunks_exact_mut(t.wide)) {
                    let (letter, how) = (cell[0], usize::from(cell[1]));
                    // It is the third byte of every four, where the plane of the letters is.
                    let mut bits = sets[how >> 3 & 1][usize::from(letter) * 128 + (line as usize & 31) * 4 + 2];
                    let mut goes_on = t.lines_go_on && (0xb0..=0xdf).contains(&letter);
                    if blink && t.cursor.as_ref().is_some_and(|(at, rows)| (start / 4).wrapping_add(n) == *at && rows.contains(&line)) {
                        (bits, goes_on) = (0xff, true);
                    }
                    let colours = [self.colours[how >> 4], self.colours[how & 15]];
                    match t.wide {
                        16 => out.iter_mut().enumerate().for_each(|(x, p)| *p = colours[usize::from(bits >> (7 - x / 2) & 1)]),
                        _ => {
                            let nine = u16::from(bits) << 1 | u16::from(goes_on && bits & 1 != 0);
                            out.iter_mut().enumerate().for_each(|(x, p)| *p = colours[usize::from(nine >> (8 - x) & 1)]);
                        }
                    }
                }
                to.put(0, (y * t.high + line) as usize, &points);
            }
            start = if (y * t.high..(y + 1) * t.high).contains(&self.split.saturating_sub(1)) && self.split > 0 { 0 } else { start.wrapping_add(self.line) };
        }
    }

    fn draw_points(&self, how: &Drawing, video: &Memory, to: &mut Surface) {
        let width = self.width as usize;
        // So many points come from the memory, and a few more that are left out.
        let own = if how.double { width / 2 } else { width };
        let of_16 = matches!(how.points, Points::Planes | Points::Pairs);
        let len = match how.points {
            Points::Planes | Points::Pairs => (own + how.skip).div_ceil(8) * 4,
            Points::Bytes => own + how.skip,
            Points::Colour(bits) => own * usize::from(bits.div_ceil(8)),
        };
        let mut bytes = vec![0u8; len];
        let mut row = vec![0u32; own + 16];
        let mut wide = vec![0u32; if how.double { width } else { 0 }];
        let (mut start, mut skip) = (self.start, how.skip);
        let (mut line, mut left) = (0u32, how.again);
        // The same row of the memory is drawn once and put several times.
        let mut last = None;
        for y in 0..self.height {
            let mut at = start;
            if how.mode & 1 == 0 {
                let bit = 1 << (14 + (how.mode >> 6 & 1));
                at = at & !bit | if line & 1 != 0 { bit } else { 0 };
            }
            if how.mode & 2 == 0 {
                at = at & !0x8000 | (line & 2) << 14;
            }
            if last != Some((at, skip)) {
                last = Some((at, skip));
                self.copy(video, at, &mut bytes);
                if of_16 {
                    self.of_planes(how, &bytes, &mut row);
                } else {
                    self.of_bytes(how, &bytes, &mut row);
                }
                if how.double {
                    wide.as_chunks_mut::<2>().0.iter_mut().zip(&row[skip..]).for_each(|(two, p)| two.fill(*p));
                }
            }
            to.put(0, y as usize, if how.double { &wide } else { &row[skip..][..width] });
            if left > 0 {
                left -= 1;
            } else {
                // A CGA has two or four rows in the same place of its pieces.
                let rows = u32::from(how.mode & 3 ^ 3);
                if line & rows == rows {
                    start = start.wrapping_add(self.line);
                }
                line = line.wrapping_add(1);
                left = how.again;
            }
            if y == self.split {
                start = 0;
                if how.skip_ends {
                    skip = 0;
                }
            }
        }
    }

    /// Eight points of every four bytes.
    fn of_planes(&self, how: &Drawing, bytes: &[u8], row: &mut [u32]) {
        for (four, out) in bytes.as_chunks::<4>().0.iter().zip(row.as_chunks_mut::<8>().0) {
            let word = u32::from_le_bytes(*four) & how.planes;
            for (x, p) in (0..8u32).zip(out) {
                let n = if how.points == Points::Planes {
                    let bits = word >> (7 - x) & 0x0101_0101;
                    // A bit of each byte, together.
                    bits | bits >> 7 | bits >> 14 | bits >> 21
                } else {
                    // The first four are in the planes 0 and 2, and the others in 1 and 3.
                    let two = word >> (8 * (x / 4)) >> (6 - 2 * (x % 4));
                    two & 3 | two >> 14 & 0x0c
                };
                *p = self.colours[(n & 15) as usize];
            }
        }
    }

    fn of_bytes(&self, how: &Drawing, bytes: &[u8], row: &mut [u32]) {
        // The highest bits again under them, so that white is white.
        let five = |v: u32| (v & 31) << 3 | (v & 31) >> 2;
        let green = |v: u32| (v & 63) << 2 | (v & 63) >> 4;
        let two = |b: [u8; 2]| u32::from(if how.big_first { u16::from_be_bytes(b) } else { u16::from_le_bytes(b) });
        match how.points {
            Points::Colour(15) => bytes.as_chunks().0.iter().zip(row).for_each(|(b, p)| {
                let v = two(*b);
                *p = five(v >> 10) << 16 | five(v >> 5) << 8 | five(v);
            }),
            Points::Colour(16) => bytes.as_chunks().0.iter().zip(row).for_each(|(b, p)| {
                let v = two(*b);
                *p = five(v >> 11) << 16 | green(v >> 5) << 8 | five(v);
            }),
            Points::Colour(24) => bytes.as_chunks::<3>().0.iter().zip(row).for_each(|([a, b, c], p)| *p = u32::from_be_bytes(if how.big_first { [0, *a, *b, *c] } else { [0, *c, *b, *a] })),
            Points::Colour(_) => bytes.as_chunks::<4>().0.iter().zip(row).for_each(|(b, p)| *p = if how.big_first { u32::from_be_bytes(*b) } else { u32::from_le_bytes(*b) } & 0xff_ffff),
            _ => bytes.iter().zip(row).for_each(|(b, p)| *p = self.colours[usize::from(*b)]),
        }
    }
}
