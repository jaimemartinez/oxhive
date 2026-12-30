//! What a browser needs to go from the picture that it has to the one there is now.
//!
//! The format is ours and small, so that the browser decodes most of it with what it already has:
//!
//! `1, number: u32, width: u16, height: u16, length: u32, orders (deflate), JPEG images`
//!
//! Each order is a letter and four numbers `x, y, w, h: u16` (all of them little endian), and then:
//! - `C` (copy) `x, y: u16` where it is now, for what moved
//! - `F` (fill) `r, g, b`
//! - `P` (palette) `n - 1: u8`, `n` colours, and the points with 1, 2, 4 or 8 bits, each row on its own
//! - `R` (exact) `r, g, b` of each point, less those of the one on its left
//! - `J` (JPEG) `length: u32` in the images

use super::rfb::{Picture, Rect};
use std::collections::HashMap;
use std::time::{Duration, Instant};

pub const TILE: usize = 64;
/// How long a piece has to be still before it is sent again without loss.
pub const STILL: Duration = Duration::from_millis(400);
/// A piece that changed this many times lately is moving pictures.
const MOVING: u8 = 3;
const LATELY: Duration = Duration::from_millis(700);
/// From this many pieces on, what moves is a film and not a small thing.
const FILM: usize = 12;

/// Which pieces of a picture changed.
#[derive(Clone, Default)]
pub struct Marks {
    cols: usize,
    rows: usize,
    set: Vec<bool>,
}

impl Marks {
    pub fn all(p: &Picture) -> Self {
        let (cols, rows) = (p.w.div_ceil(TILE), p.h.div_ceil(TILE));
        Self { cols, rows, set: vec![true; cols * rows] }
    }

    pub fn add(&mut self, r: &Rect) {
        if r.w == 0 || r.h == 0 {
            return;
        }
        for y in r.y / TILE..((r.y + r.h - 1) / TILE + 1).min(self.rows) {
            for x in r.x / TILE..((r.x + r.w - 1) / TILE + 1).min(self.cols) {
                self.set[y * self.cols + x] = true;
            }
        }
    }

    pub fn any(&self) -> bool {
        self.set.contains(&true)
    }

    pub fn take(&mut self) -> Self {
        let empty = Self { cols: self.cols, rows: self.rows, set: vec![false; self.set.len()] };
        std::mem::replace(self, empty)
    }

    /// Those of a picture of another size say nothing of this one.
    pub fn join(&mut self, other: Marks) {
        if self.set.len() == other.set.len() && self.cols == other.cols {
            self.set.iter_mut().zip(other.set).for_each(|(a, b)| *a |= b);
        }
    }
}

#[derive(Clone, Copy)]
struct Piece {
    changed: Instant,
    times: u8,
    lossy: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Want {
    /// Of the JPEG images, 1 to 100.
    pub quality: u8,
    /// The same, for what does not stop moving.
    pub moving: u8,
    /// Everything exact, whatever it takes.
    pub exact: bool,
    /// Bytes that may be spent now on sending again without loss.
    pub spare: usize,
}

pub struct Encoder {
    /// What the browser has, except that some pieces are not exact there.
    shown: Picture,
    pieces: Vec<Piece>,
    number: u32,
    /// Frames to wait before looking again for what moved, after looking in vain.
    skip: u8,
    vain: u8,
}

pub struct Frame {
    pub number: u32,
    pub bytes: Vec<u8>,
    /// How many of the bytes are images of what does not stop moving.
    pub moving: usize,
}

#[derive(Default)]
struct Out {
    orders: Vec<u8>,
    images: Vec<u8>,
}

impl Out {
    fn order(&mut self, kind: u8, r: &Rect) {
        self.orders.push(kind);
        [r.x, r.y, r.w, r.h].iter().for_each(|v| self.orders.extend((*v as u16).to_le_bytes()));
    }
}

fn rgb(p: u32) -> [u8; 3] {
    [(p >> 16) as u8, (p >> 8) as u8, p as u8]
}

/// Up to 256 colours, in order of appearance.
struct Palette {
    slots: [(u32, u16); 1024],
    colours: Vec<u32>,
}

impl Palette {
    fn new() -> Self {
        Self { slots: [(0, 0); 1024], colours: Vec::with_capacity(256) }
    }

    fn empty(&mut self) {
        self.slots.fill((0, 0));
        self.colours.clear();
    }

    fn slot(&self, p: u32) -> usize {
        let mut i = (p.wrapping_mul(0x9e37_79b1) >> 22) as usize;
        while self.slots[i].1 != 0 && self.slots[i].0 != p {
            i = (i + 1) & 1023;
        }
        i
    }

    /// False if there is no room for it.
    fn add(&mut self, p: u32) -> bool {
        let i = self.slot(p);
        if self.slots[i].1 == 0 {
            if self.colours.len() == 256 {
                return false;
            }
            self.colours.push(p);
            self.slots[i] = (p, self.colours.len() as u16);
        }
        true
    }

    fn of(&self, p: u32) -> u8 {
        (self.slots[self.slot(p)].1 - 1) as u8
    }
}

/// The smallest part of `r` that holds all the differences.
fn differs(a: &Picture, b: &Picture, r: &Rect) -> Option<Rect> {
    let row = |p: &Picture, y: usize| -> std::ops::Range<usize> { y * p.w + r.x..y * p.w + r.x + r.w };
    let changed = |y: &usize| a.px[row(a, *y)] != b.px[row(b, *y)];
    let top = (r.y..r.y + r.h).find(changed)?;
    let end = (top..r.y + r.h).rev().find(changed)? + 1;
    let (mut left, mut right) = (r.w, 0);
    for y in top..end {
        let (l, m) = (&a.px[row(a, y)], &b.px[row(b, y)]);
        left = l.iter().zip(m).take(left).position(|(p, q)| p != q).unwrap_or(left);
        right = right + l[right..].iter().zip(&m[right..]).rposition(|(p, q)| p != q).map_or(0, |i| i + 1);
    }
    Some(Rect { x: r.x + left, y: top, w: right - left, h: end - top })
}

impl Encoder {
    pub fn new() -> Self {
        Self { shown: Picture::default(), pieces: vec![], number: 0, skip: 0, vain: 0 }
    }

    /// When the first of the pieces that are not exact may be sent again.
    pub fn owes(&self) -> Option<Instant> {
        self.pieces.iter().filter(|p| p.lossy).map(|p| p.changed + STILL).min()
    }

    /// `None` if the browser has it already.
    pub fn frame(&mut self, now: &Picture, marks: &Marks, want: Want, at: Instant) -> Option<Frame> {
        let cols = now.w.div_ceil(TILE);
        let mut out = Out::default();
        let whole;
        let mut marks = marks;
        let fresh = (self.shown.w, self.shown.h) != (now.w, now.h);
        if fresh {
            self.shown = Picture::new(now.w, now.h);
            // Black on both sides counts as sent, so the size goes even if there is nothing else.
            whole = Marks::all(now);
            marks = &whole;
            self.pieces = vec![Piece { changed: at, times: 0, lossy: false }; marks.set.len()];
        } else if marks.set.len() != self.pieces.len() && !marks.set.is_empty() {
            whole = Marks::all(now);
            marks = &whole;
        }
        let area = |i: usize| {
            let (x, y) = (i % cols * TILE, i / cols * TILE);
            Rect { x, y, w: TILE.min(now.w - x), h: TILE.min(now.h - y) }
        };
        let mut changed: Vec<(usize, Rect)> = (0..marks.set.len()).filter(|i| marks.set[*i]).filter_map(|i| Some((i, differs(now, &self.shown, &area(i))?))).collect();
        for (i, _) in &changed {
            let p = &mut self.pieces[*i];
            p.times = if at.duration_since(p.changed) < LATELY { p.times.saturating_add(1) } else { 1 };
            p.changed = at;
        }
        if changed.len() >= 6 && !fresh {
            if self.skip > 0 {
                self.skip -= 1;
            } else if self.moved(now, &changed, &mut out) {
                self.vain = 0;
                changed = changed.iter().filter_map(|(i, _)| Some((*i, differs(now, &self.shown, &area(*i))?))).collect();
            } else {
                self.vain = (self.vain + 1).min(5);
                self.skip = (1 << self.vain) - 1;
            }
        }

        // A film: many whole pieces that do not stop. There even few colours are a photo.
        let film = !want.exact && changed.iter().filter(|(i, r)| self.pieces[*i].times >= MOVING && r.w * r.h * 2 > TILE * TILE).count() >= FILM;
        let mut photos = vec![];
        let mut palette = Palette::new();
        for (i, r) in changed {
            let most = if film && self.pieces[i].times >= MOVING { 16 } else { 256 };
            if !self.simple(now, &r, most, &mut palette, &mut out) {
                photos.push((i, r));
            } else if r == area(i) {
                self.pieces[i].lossy = false;
            }
        }
        let many = photos.len() * 5 > self.pieces.len() && photos.len() > 8;
        let (exact, lossy): (Vec<_>, Vec<_>) = photos.into_iter().partition(|(i, _)| want.exact || !(many || want.quality < 70 || self.pieces[*i].times >= MOVING));
        for (i, r) in &exact {
            exactly(now, r, &mut out);
            if *r == area(*i) {
                self.pieces[*i].lossy = false;
            }
        }
        let mut moving = 0;
        let (fast, slow): (Vec<_>, Vec<_>) = lossy.into_iter().partition(|(i, _)| film && self.pieces[*i].times >= MOVING);
        for (list, quality) in [(slow, want.quality), (fast, want.quality.min(want.moving))] {
            let mut left: Vec<bool> = vec![false; self.pieces.len()];
            for (i, _) in &list {
                left[*i] = true;
                self.pieces[*i].lossy = true;
            }
            let before = out.images.len();
            for r in join(&mut left, cols, now) {
                picture(now, &r, quality, &mut out);
            }
            moving = out.images.len() - before;
        }

        // Only when nothing moves there.
        let mut spent = 0;
        for i in 0..self.pieces.len() {
            let p = &mut self.pieces[i];
            if !p.lossy || spent >= want.spare || at.duration_since(p.changed) < STILL {
                continue;
            }
            p.lossy = false;
            let (before, r) = (out.orders.len(), area(i));
            exactly(now, &r, &mut out);
            // More or less what is left of it after deflate.
            spent += (out.orders.len() - before) / 2;
        }

        for (i, on) in marks.set.iter().enumerate() {
            if *on {
                let r = area(i);
                for y in r.y..r.y + r.h {
                    let k = y * now.w + r.x;
                    self.shown.px[k..k + r.w].copy_from_slice(&now.px[k..k + r.w]);
                }
            }
        }
        if out.orders.is_empty() && !fresh {
            return None;
        }
        self.number = self.number.wrapping_add(1).max(1);
        let packed = miniz_oxide::deflate::compress_to_vec(&out.orders, 1);
        let mut bytes = Vec::with_capacity(13 + packed.len() + out.images.len());
        bytes.push(1);
        bytes.extend(self.number.to_le_bytes());
        bytes.extend((now.w as u16).to_le_bytes());
        bytes.extend((now.h as u16).to_le_bytes());
        bytes.extend((packed.len() as u32).to_le_bytes());
        bytes.extend(packed);
        bytes.extend(out.images);
        Some(Frame { number: self.number, bytes, moving })
    }

    /// Text that goes up or down: what is already in the browser is moved there. True if it found any.
    fn moved(&mut self, now: &Picture, changed: &[(usize, Rect)], out: &mut Out) -> bool {
        let cols = now.w.div_ceil(TILE);
        let (mut top, mut end) = (now.h, 0);
        let mut strips = vec![false; cols];
        for (i, r) in changed {
            (top, end) = (top.min(r.y), end.max(r.y + r.h));
            strips[i % cols] = true;
        }
        /// A number for each row of a strip; zero for one of a single colour, which tells nothing.
        fn rows(p: &Picture, c: usize, top: usize, end: usize) -> Vec<u64> {
            let (x, w) = (c * TILE, TILE.min(p.w - c * TILE));
            (top..end)
                .map(|y| {
                    let row = &p.px[y * p.w + x..y * p.w + x + w];
                    if row.iter().all(|v| *v == row[0]) {
                        return 0;
                    }
                    row.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, v| (h ^ *v as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(23)) | 1
                })
                .collect()
        }
        let mut votes: HashMap<isize, usize> = HashMap::new();
        for c in (0..cols).filter(|c| strips[*c]) {
            let (new, old) = (rows(now, c, top, end), rows(&self.shown, c, top, end));
            // A row that is there twice could have come from either.
            let mut at: HashMap<u64, Option<usize>> = HashMap::new();
            for (y, h) in old.iter().enumerate().filter(|(_, h)| **h != 0) {
                at.entry(*h).and_modify(|v| *v = None).or_insert(Some(y));
            }
            for (y, h) in new.iter().enumerate().filter(|(y, h)| **h != 0 && old[*y] != **h) {
                if let Some(Some(from)) = at.get(h) {
                    *votes.entry(*from as isize - y as isize).or_default() += 1;
                }
            }
        }
        let Some((by, count)) = votes.into_iter().max_by_key(|(by, n)| (*n, -by.abs())) else { return false };
        if count < 12 {
            return false;
        }
        // The rows of each strip that come from there, joined with the same ones of the next strip.
        let row = |p: &Picture, c: usize, y: usize| -> std::ops::Range<usize> { y * p.w + c * TILE..y * p.w + (c * TILE + TILE).min(p.w) };
        let mut copies: Vec<Rect> = vec![];
        let mut open: Vec<Rect> = vec![];
        for c in 0..cols {
            let mut runs = vec![];
            if strips[c] {
                let (mut from, mut useful) = (None, 0);
                for y in top..=end {
                    let source = y as isize + by;
                    let same = y < end && (top as isize..end as isize).contains(&source) && now.px[row(now, c, y)] == self.shown.px[row(&self.shown, c, source as usize)];
                    if same {
                        from.get_or_insert(y);
                        useful += (now.px[row(now, c, y)] != self.shown.px[row(&self.shown, c, y)]) as usize;
                    } else if let Some(f) = from.take() {
                        if useful >= 4 {
                            runs.push(Rect { x: c * TILE, y: f, w: TILE.min(now.w - c * TILE), h: y - f });
                        }
                        useful = 0;
                    }
                }
            }
            let mut next = vec![];
            for r in runs {
                match open.iter().position(|o| (o.y, o.h) == (r.y, r.h)) {
                    Some(k) => {
                        let mut o = open.swap_remove(k);
                        o.w += r.w;
                        next.push(o);
                    }
                    None => next.push(r),
                }
            }
            copies.extend(std::mem::replace(&mut open, next));
        }
        copies.extend(open);
        // One copy must not tread on what another one still has to read.
        copies.sort_by_key(|r| if by > 0 { r.y as isize } else { -(r.y as isize) });
        for r in &copies {
            let from = (r.y as isize + by) as usize;
            out.order(b'C', r);
            out.orders.extend((r.x as u16).to_le_bytes());
            out.orders.extend((from as u16).to_le_bytes());
            let lines: Vec<usize> = if by > 0 { (0..r.h).collect() } else { (0..r.h).rev().collect() };
            for l in lines {
                let (a, b) = ((from + l) * now.w + r.x, (r.y + l) * now.w + r.x);
                self.shown.px.copy_within(a..a + r.w, b);
            }
            // What was not exact there is not exact here.
            for ty in r.y / TILE..=(r.y + r.h - 1) / TILE {
                for tx in r.x / TILE..=(r.x + r.w - 1) / TILE {
                    let sources = ((ty * TILE).max(r.y) as isize + by) as usize / TILE..=(((ty + 1) * TILE).min(r.y + r.h) as isize - 1 + by) as usize / TILE;
                    if sources.into_iter().any(|s| self.pieces[s * cols + tx].lossy) {
                        self.pieces[ty * cols + tx].lossy = true;
                    }
                }
            }
        }
        !copies.is_empty()
    }

    /// Few colours: exact, and small. False if there are more than `most`.
    fn simple(&self, now: &Picture, r: &Rect, most: usize, palette: &mut Palette, out: &mut Out) -> bool {
        palette.empty();
        let row = |y: usize| &now.px[y * now.w + r.x..y * now.w + r.x + r.w];
        for y in r.y..r.y + r.h {
            let mut last = None;
            for p in row(y) {
                if last != Some(p) && (!palette.add(*p) || palette.colours.len() > most) {
                    return false;
                }
                last = Some(p);
            }
        }
        let n = palette.colours.len();
        if n == 1 {
            out.order(b'F', r);
            out.orders.extend(rgb(palette.colours[0]));
            return true;
        }
        let bits = match n {
            0..=2 => 1,
            3..=4 => 2,
            5..=16 => 4,
            _ => 8,
        };
        if bits == 8 && n * 3 + r.w * r.h > r.w * r.h * 2 {
            return false;
        }
        out.order(b'P', r);
        out.orders.push((n - 1) as u8);
        palette.colours.iter().for_each(|c| out.orders.extend(rgb(*c)));
        for y in r.y..r.y + r.h {
            let (mut byte, mut used) = (0u8, 0);
            for p in row(y) {
                byte = if bits == 8 { 0 } else { byte << bits } | palette.of(*p);
                used += bits;
                if used == 8 {
                    out.orders.push(byte);
                    (byte, used) = (0, 0);
                }
            }
            if used > 0 {
                out.orders.push(byte << (8 - used));
            }
        }
        true
    }
}

fn exactly(now: &Picture, r: &Rect, out: &mut Out) {
    out.order(b'R', r);
    for y in r.y..r.y + r.h {
        let mut last = [0u8; 3];
        for p in &now.px[y * now.w + r.x..y * now.w + r.x + r.w] {
            let c = rgb(*p);
            out.orders.extend([c[0].wrapping_sub(last[0]), c[1].wrapping_sub(last[1]), c[2].wrapping_sub(last[2])]);
            last = c;
        }
    }
}

/// Neighbouring pieces in as few rectangles as it is easy to find.
fn join(left: &mut [bool], cols: usize, now: &Picture) -> Vec<Rect> {
    let rows = left.len() / cols;
    let mut found = vec![];
    for y in 0..rows {
        for x in 0..cols {
            if !left[y * cols + x] {
                continue;
            }
            let w = (x..cols).take_while(|c| left[y * cols + c]).count();
            let h = (y..rows).take_while(|l| left[l * cols + x..l * cols + x + w].iter().all(|v| *v)).count();
            (y..y + h).for_each(|l| left[l * cols + x..l * cols + x + w].fill(false));
            let (px, py) = (x * TILE, y * TILE);
            found.push(Rect { x: px, y: py, w: (w * TILE).min(now.w - px), h: (h * TILE).min(now.h - py) });
        }
    }
    found
}

fn picture(now: &Picture, r: &Rect, quality: u8, out: &mut Out) {
    let mut bytes = Vec::with_capacity(r.w * r.h * 3);
    for y in r.y..r.y + r.h {
        now.px[y * now.w + r.x..y * now.w + r.x + r.w].iter().for_each(|p| bytes.extend(rgb(*p)));
    }
    let before = out.images.len();
    let mut e = jpeg_encoder::Encoder::new(&mut out.images, quality);
    e.set_sampling_factor(if quality >= 85 { jpeg_encoder::SamplingFactor::F_1_1 } else { jpeg_encoder::SamplingFactor::F_2_2 });
    if e.encode(&bytes, r.w as u16, r.h as u16, jpeg_encoder::ColorType::Rgb).is_err() {
        // It does not happen with sizes that were checked; exact is always right.
        out.images.truncate(before);
        return exactly(now, r, out);
    }
    out.order(b'J', r);
    out.orders.extend(((out.images.len() - before) as u32).to_le_bytes());
}

#[cfg(test)]
pub mod tests {
    use super::*;

    const EXACT: Want = Want { quality: 80, moving: 80, exact: true, spare: 0 };

    /// The same as the browser does, except for the JPEG images: their rectangles are returned.
    pub fn apply(p: &mut Picture, bytes: &[u8]) -> Vec<Rect> {
        let u16_at = |b: &[u8], i: usize| u16::from_le_bytes([b[i], b[i + 1]]) as usize;
        let u32_at = |b: &[u8], i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap()) as usize;
        assert_eq!(bytes[0], 1);
        let (w, h, n) = (u16_at(bytes, 5), u16_at(bytes, 7), u32_at(bytes, 9));
        if (p.w, p.h) != (w, h) {
            *p = Picture::new(w, h);
        }
        let o = miniz_oxide::inflate::decompress_to_vec(&bytes[13..13 + n]).unwrap();
        let (mut i, mut images, mut at) = (0, vec![], 13 + n);
        let colour = |b: &[u8]| (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        while i < o.len() {
            let r = Rect { x: u16_at(&o, i + 1), y: u16_at(&o, i + 3), w: u16_at(&o, i + 5), h: u16_at(&o, i + 7) };
            let kind = o[i];
            i += 9;
            match kind {
                b'C' => {
                    let (sx, sy) = (u16_at(&o, i), u16_at(&o, i + 2));
                    i += 4;
                    let old = p.clone();
                    for y in 0..r.h {
                        let (a, b) = ((sy + y) * w + sx, (r.y + y) * w + r.x);
                        p.px[b..b + r.w].copy_from_slice(&old.px[a..a + r.w]);
                    }
                }
                b'F' => {
                    (r.y..r.y + r.h).for_each(|y| p.px[y * w + r.x..y * w + r.x + r.w].fill(colour(&o[i..])));
                    i += 3;
                }
                b'P' => {
                    let n = o[i] as usize + 1;
                    let table: Vec<u32> = o[i + 1..].chunks(3).take(n).map(colour).collect();
                    i += 1 + 3 * n;
                    let bits = if n <= 2 { 1 } else if n <= 4 { 2 } else if n <= 16 { 4 } else { 8 };
                    let line = (r.w * bits).div_ceil(8);
                    for y in 0..r.h {
                        for x in 0..r.w {
                            let b = o[i + y * line + x * bits / 8] as usize;
                            p.px[(r.y + y) * w + r.x + x] = table[b >> (8 - bits - x * bits % 8) & ((1 << bits) - 1)];
                        }
                    }
                    i += line * r.h;
                }
                b'R' => {
                    for y in 0..r.h {
                        let mut last = [0u8; 3];
                        for x in 0..r.w {
                            (0..3).for_each(|c| last[c] = last[c].wrapping_add(o[i + c]));
                            i += 3;
                            p.px[(r.y + y) * w + r.x + x] = colour(&last);
                        }
                    }
                }
                b'J' => {
                    let n = u32_at(&o, i);
                    i += 4;
                    assert_eq!(&bytes[at..at + 2], b"\xff\xd8");
                    at += n;
                    images.push(r);
                }
                k => panic!("{k}"),
            }
        }
        assert_eq!(at, bytes.len());
        images
    }

    struct Noise(u64);
    impl Noise {
        fn next(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % n.max(1) as u64) as usize
        }
    }

    fn same(a: &Picture, b: &Picture) -> bool {
        a.w == b.w && a.px == b.px
    }

    /// Lines of text of different lengths, as in a terminal.
    fn text(p: &mut Picture, first: usize) {
        for y in 0..p.h {
            let line = first + y / 16;
            for x in 0..p.w {
                let ink = x / 8 < 20 + line * 7 % 40 && y % 16 > 2 && ((line * 31 + x / 8 + 1) * 2_654_435_761) >> (y % 16 + x % 8) & 1 == 1;
                p.px[y * p.w + x] = if ink { 0xdddddd } else { 0x101010 };
            }
        }
    }

    #[test]
    fn whatever_changes_arrives_exact() {
        let mut n = Noise(77);
        let (mut now, mut there, mut e) = (Picture::new(300, 200), Picture::default(), Encoder::new());
        let mut at = Instant::now();
        for round in 0..400 {
            let mut marks = Marks::all(&now).take();
            marks.set.fill(false);
            if round % 97 == 96 {
                now = Picture::new(1 + n.next(400), 1 + n.next(300));
                marks = Marks::all(&now);
            }
            for _ in 0..1 + n.next(4) {
                let (x, y) = (n.next(now.w), n.next(now.h));
                let r = Rect { x, y, w: 1 + n.next(now.w - x), h: 1 + n.next(now.h - y) };
                let colours = [1, 2, 4, 16, 200, 1 << 24][n.next(6)];
                for y in r.y..r.y + r.h {
                    for x in r.x..r.x + r.w {
                        now.px[y * now.w + x] = n.next(colours) as u32;
                    }
                }
                marks.add(&r);
            }
            at += Duration::from_millis(33);
            let f = e.frame(&now, &marks, EXACT, at).unwrap();
            assert!(apply(&mut there, &f.bytes).is_empty());
            assert!(same(&now, &there), "round {round}");
        }
        assert!(e.frame(&now, &Marks::all(&now), EXACT, at).is_none(), "nothing changed");
    }

    #[test]
    fn text_that_scrolls_is_moved_and_not_sent_again() {
        for back in [false, true] {
            let (mut now, mut there, mut e) = (Picture::new(800, 600), Picture::default(), Encoder::new());
            let at = Instant::now();
            text(&mut now, 50);
            let first = e.frame(&now, &Marks::all(&now), EXACT, at).unwrap();
            apply(&mut there, &first.bytes);
            text(&mut now, if back { 47 } else { 53 });
            // A clock that has nothing to do with it.
            now.px[790] = 5;
            let f = e.frame(&now, &Marks::all(&now), EXACT, at).unwrap();
            apply(&mut there, &f.bytes);
            assert!(same(&now, &there));
            assert!(f.bytes.len() * 4 < first.bytes.len(), "{} of {}", f.bytes.len(), first.bytes.len());
        }
    }

    #[test]
    fn moving_pictures_lose_detail_and_get_it_back_when_they_stop() {
        let mut n = Noise(5);
        let (mut now, mut there, mut e) = (Picture::new(640, 480), Picture::default(), Encoder::new());
        let mut at = Instant::now();
        let want = Want { quality: 60, moving: 60, exact: false, spare: 100_000 };
        let mut video = |now: &mut Picture| now.px.iter_mut().for_each(|p| *p = n.next(1 << 24) as u32);
        for _ in 0..5 {
            video(&mut now);
            at += Duration::from_millis(33);
            let f = e.frame(&now, &Marks::all(&now), want, at).unwrap();
            assert!(!apply(&mut there, &f.bytes).is_empty());
            assert!(e.frame(&now, &Marks::all(&now), want, at).is_none(), "not while it may still move");
        }
        let (still, mut frames) = (e.owes().unwrap(), 0);
        assert!(still > at);
        while let Some(f) = e.frame(&now, &Marks::default(), want, still) {
            assert!(f.bytes.len() < 400_000);
            apply(&mut there, &f.bytes);
            frames += 1;
        }
        assert!(same(&now, &there) && frames > 3 && e.owes().is_none(), "{frames}");
    }

    #[test]
    fn a_black_screen_has_a_size_too() {
        let mut e = Encoder::new();
        let p = Picture::new(720, 400);
        let mut there = Picture::default();
        apply(&mut there, &e.frame(&p, &Marks::all(&p), EXACT, Instant::now()).unwrap().bytes);
        assert_eq!((there.w, there.h), (720, 400));
        assert!(e.frame(&p, &Marks::all(&p), EXACT, Instant::now()).is_none());
    }

    /// Shades that slide, with hard edges: more than most films ask for.
    fn film(p: &mut Picture, n: usize) {
        for y in 0..360 {
            for x in 0..640 {
                let k = x + n * 5;
                p.px[y * p.w + x] = (((y * 5) ^ k) & 255) as u32 | (((k + y * 2) & 255) as u32) << 8 | (((k * 3 + y) & 255) as u32) << 16;
            }
        }
    }

    /// With `cargo test --release -- --ignored --nocapture how_fast`.
    #[test]
    #[ignore = "only measures"]
    fn how_fast() {
        let mut n = Noise(5);
        let mut now = Picture::new(1920, 1080);
        let report = |what: &str, e: &mut Encoder, now: &Picture, want: Want, at: Instant| {
            let t = Instant::now();
            let f = e.frame(now, &Marks::all(now), want, at);
            println!("{what}: {:?}, {} KiB", t.elapsed(), f.map_or(0, |f| f.bytes.len() >> 10));
        };
        let (mut e, mut at) = (Encoder::new(), Instant::now());
        let want = Want { quality: 75, moving: 75, exact: false, spare: 0 };
        for i in 0..4 {
            text(&mut now, i * 3);
            report("text", &mut e, &now, want, at);
        }
        report("nothing", &mut e, &now, want, at);
        for _ in 0..5 {
            let k = n.next(1000);
            (0..now.px.len()).for_each(|p| now.px[p] = (((p % 1920 + k) / 8) as u32 & 255) << 16 | ((p / 1920 / 5) as u32 & 255) << 8 | (n.0 as u32 >> (p % 20)) & 7);
            at += Duration::from_millis(33);
            report("video", &mut e, &now, want, at);
        }
        // A window of 640x360 with pictures that move, on a desktop at rest.
        now = Picture::new(1280, 800);
        text(&mut now, 0);
        let mut e = Encoder::new();
        for i in 0..12 {
            film(&mut now, i);
            at += Duration::from_millis(66);
            let mut marks = Marks { set: vec![false; Marks::all(&now).set.len()], ..Marks::all(&now) };
            marks.add(&Rect { x: 0, y: 0, w: 640, h: 360 });
            let t = Instant::now();
            let f = e.frame(&now, &marks, want, at);
            println!("film: {:?}, {} KiB", t.elapsed(), f.map_or(0, |f| f.bytes.len() >> 10));
        }
        for quality in [85, 75, 60, 50, 40, 30] {
            let mut o = Out::default();
            let t = Instant::now();
            picture(&now, &Rect { x: 0, y: 0, w: 640, h: 360 }, quality, &mut o);
            println!("one image of quality {quality}: {:?}, {} KiB", t.elapsed(), o.images.len() >> 10);
        }
    }
}
