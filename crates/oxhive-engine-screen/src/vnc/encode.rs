// Public: RFC 6143, 7.7; "The RFB Protocol" of the community, the encodings zlib, Tight and Tight PNG
//! The ways to send a piece of a picture. Each client has its own [`Encoder`], as what is compressed goes on from what was sent before.
use super::pixels::PixelFormat;
use crate::surface::{Rect, Surface};
use crate::view;
use flate2::{Compress, Compression, FlushCompress};

/// The encodings, as their numbers are.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(i32)]
pub enum Encoding {
    Raw = 0,
    Hextile = 5,
    Zlib = 6,
    Tight = 7,
    Zrle = 16,
    TightPng = -260,
}

/// So many points a side has each piece of Tight at the most, and each one of ZRLE.
const PIECE: usize = 128;
const TILE: usize = 64;
/// Less than this is not compressed by Tight.
const LITTLE: usize = 12;

pub struct Encoder {
    pub format: PixelFormat,
    pub encoding: Encoding,
    level: u32,
    /// How good a JPEG, from 0 to 9. Without it nothing is lost.
    pub quality: Option<u8>,
    zlib: Option<Compress>,
    zrle: Option<Compress>,
    tight: [Option<Compress>; 4],
    /// The points of a piece, as the client reads them.
    values: Vec<u32>,
    bytes: Vec<u8>,
}

impl Default for Encoder {
    fn default() -> Encoder {
        Encoder { format: PixelFormat::OURS, encoding: Encoding::Raw, level: 6, quality: None, zlib: None, zrle: None, tight: Default::default(), values: Vec::new(), bytes: Vec::new() }
    }
}

impl Encoder {
    /// From 0 to 9. What was compressed until now goes on with the new one.
    pub fn set_level(&mut self, level: u32) {
        if level.min(9) != self.level {
            self.level = level.min(9);
            for c in self.tight.iter_mut().chain([&mut self.zlib, &mut self.zrle]).flatten() {
                // Nothing waits inside, as each piece ends with all of it out. If it does not take it, it goes on as it was, which is right too.
                let _ = c.set_level(Compression::new(self.level));
            }
        }
    }
    /// Writes a piece of the picture and says how many rectangles it was.
    pub fn put(&mut self, of: &Surface, r: Rect, out: &mut Vec<u8>) -> usize {
        match self.encoding {
            Encoding::Raw => {
                self.head(r, out);
                self.load(of, r);
                self.values.iter().for_each(|v| self.format.put(*v, out));
                1
            }
            Encoding::Hextile => {
                self.head(r, out);
                self.hextile(of, r, out);
                1
            }
            Encoding::Zlib => {
                self.head(r, out);
                self.load(of, r);
                self.bytes.clear();
                self.values.iter().for_each(|v| self.format.put(*v, &mut self.bytes));
                with_length(&mut self.zlib, self.level, &self.bytes, out);
                1
            }
            Encoding::Zrle => {
                self.head(r, out);
                self.zrle(of, r, out);
                1
            }
            Encoding::Tight | Encoding::TightPng => {
                let mut n = 0;
                for piece in pieces(r, PIECE) {
                    self.head(piece, out);
                    self.tight(of, piece, out);
                    n += 1;
                }
                n
            }
        }
    }
    fn head(&self, r: Rect, out: &mut Vec<u8>) {
        super::head(out, [r.x, r.y, r.width, r.height].map(|n| n as u16), self.encoding as i32);
    }
    fn load(&mut self, of: &Surface, r: Rect) {
        self.values.clear();
        for y in r.y..r.y + r.height {
            self.values.extend(of.row(y)[r.x..r.x + r.width].iter().map(|p| self.format.value(*p)));
        }
    }

    fn hextile(&mut self, of: &Surface, r: Rect, out: &mut Vec<u8>) {
        const RAW: u8 = 1;
        const BACK: u8 = 2;
        const FRONT: u8 = 4;
        const ANY: u8 = 8;
        const COLOURED: u8 = 16;
        let (mut last_back, mut last_front) = (None, None);
        for tile in pieces(r, 16) {
            self.load(of, tile);
            let colours = Colours::of(&self.values, 2);
            let back = colours.most();
            let front = colours.other(back);
            let coloured = front.is_none() && !colours.is_one();
            self.bytes.clear();
            let mut count = 0u8;
            if !colours.is_one() {
                let format = self.format;
                let bytes = &mut self.bytes;
                let most = tile.width * tile.height * format.bytes();
                let whole = apart(&mut self.values, tile.width, back, |x, y, w, h, value| {
                    if count == u8::MAX {
                        return false;
                    }
                    if coloured {
                        format.put(value, bytes);
                    }
                    bytes.extend([(x << 4 | y) as u8, ((w - 1) << 4 | (h - 1)) as u8]);
                    count += 1;
                    bytes.len() < most
                });
                if !whole {
                    out.push(RAW);
                    self.load(of, tile);
                    self.values.iter().for_each(|v| format.put(*v, out));
                    // Those of before are not known after it.
                    (last_back, last_front) = (None, None);
                    continue;
                }
            }
            let mut what = 0;
            what |= if last_back == Some(back) { 0 } else { BACK };
            what |= if front.is_some() && last_front != front { FRONT } else { 0 };
            what |= if count > 0 { ANY } else { 0 };
            what |= if coloured { COLOURED } else { 0 };
            out.push(what);
            if what & BACK != 0 {
                self.format.put(back, out);
            }
            if let Some(front) = front.filter(|_| what & FRONT != 0) {
                self.format.put(front, out);
            }
            if count > 0 {
                out.push(count);
                out.extend_from_slice(&self.bytes);
            }
            last_back = Some(back);
            last_front = if coloured { None } else { front.or(last_front) };
        }
    }

    fn zrle(&mut self, of: &Surface, r: Rect, out: &mut Vec<u8>) {
        let mut all = std::mem::take(&mut self.bytes);
        all.clear();
        for tile in pieces(r, TILE) {
            self.load(of, tile);
            let (f, values) = (self.format, &self.values);
            let one = f.compact_bytes();
            let colours = Colours::of(values, 127);
            if colours.is_one() {
                all.push(1);
                f.put_compact(values[0], &mut all);
                continue;
            }
            // What each way would take.
            let (mut runs, mut tails, mut singles) = (0, 0, 0);
            each_run(values, |_, n| {
                runs += 1;
                tails += (n - 1) / 255 + 1;
                singles += usize::from(n == 1);
            });
            let raw = values.len() * one;
            let plain = runs * one + tails;
            let known = colours.all();
            let table = known.map_or(usize::MAX, |c| c.len() * one + runs + tails - singles);
            let bits = known.and_then(|c| match c.len() {
                2 => Some(1),
                3..=4 => Some(2),
                5..=16 => Some(4),
                _ => None,
            });
            let packed = bits.zip(known).map_or(usize::MAX, |(b, c)| c.len() * one + (tile.width * b).div_ceil(8) * tile.height);
            let least = raw.min(plain).min(table).min(packed);
            match (known, bits) {
                (Some(known), Some(bits)) if packed == least => {
                    all.push(known.len() as u8);
                    known.iter().for_each(|c| f.put_compact(*c, &mut all));
                    for row in values.chunks(tile.width) {
                        pack(row.iter().map(|v| colours.place(*v)), bits, &mut all);
                    }
                }
                (Some(known), _) if table == least => {
                    all.push(128 + known.len() as u8);
                    known.iter().for_each(|c| f.put_compact(*c, &mut all));
                    each_run(values, |v, n| {
                        let place = colours.place(v) as u8;
                        if n == 1 {
                            all.push(place);
                        } else {
                            all.push(place | 128);
                            length(n, &mut all);
                        }
                    });
                }
                _ if plain == least => {
                    all.push(128);
                    each_run(values, |v, n| {
                        f.put_compact(v, &mut all);
                        length(n, &mut all);
                    });
                }
                _ => {
                    all.push(0);
                    values.iter().for_each(|v| f.put_compact(*v, &mut all));
                }
            }
        }
        with_length(&mut self.zrle, self.level, &all, out);
        self.bytes = all;
    }

    fn tight(&mut self, of: &Surface, r: Rect, out: &mut Vec<u8>) {
        const FILL: u8 = 0x80;
        const JPEG: u8 = 0x90;
        const PNG: u8 = 0xa0;
        const FILTER: u8 = 0x40;
        self.load(of, r);
        let f = self.format;
        let colours = Colours::of(&self.values, 256);
        if colours.is_one() {
            out.push(FILL);
            f.put_tight(self.values[0], out);
            return;
        }
        if self.encoding == Encoding::TightPng {
            out.push(PNG);
            self.bytes.clear();
            // Nothing that is written in memory fails.
            let _ = view::piece_to_png(of, r, self.level, &mut self.bytes);
            compact(self.bytes.len(), out);
            out.extend_from_slice(&self.bytes);
            return;
        }
        // A table is worth it only if there are many points for each colour of it.
        let known = colours.all().filter(|c| c.len() * 8 <= self.values.len());
        if let Some(quality) = self.quality.filter(|_| f.bytes() > 1 && known.is_none_or(|c| c.len() > 24))
            && let Some(jpeg) = jpeg(of, r, quality)
        {
            out.push(JPEG);
            compact(jpeg.len(), out);
            out.extend_from_slice(&jpeg);
            return;
        }
        self.bytes.clear();
        let stream = match known {
            Some(known) => {
                let stream = if known.len() == 2 { 1 } else { 2 };
                out.extend([FILTER | stream << 4, 1, (known.len() - 1) as u8]);
                known.iter().for_each(|c| f.put_tight(*c, out));
                if known.len() == 2 {
                    for row in self.values.chunks(r.width) {
                        pack(row.iter().map(|v| colours.place(*v)), 1, &mut self.bytes);
                    }
                } else {
                    self.bytes.extend(self.values.iter().map(|v| colours.place(*v) as u8));
                }
                stream
            }
            None => {
                out.push(0);
                self.values.iter().for_each(|v| f.put_tight(*v, &mut self.bytes));
                0
            }
        };
        if self.bytes.len() < LITTLE {
            out.extend_from_slice(&self.bytes);
            return;
        }
        let mut small = Vec::new();
        squeeze(&mut self.tight[usize::from(stream)], self.level, &self.bytes, &mut small);
        compact(small.len(), out);
        out.extend_from_slice(&small);
    }
}

/// The pieces of a rectangle, of so many points a side at the most, by rows.
fn pieces(r: Rect, side: usize) -> impl Iterator<Item = Rect> {
    (0..r.height.div_ceil(side)).flat_map(move |down| {
        (0..r.width.div_ceil(side)).map(move |across| {
            let (x, y) = (across * side, down * side);
            Rect { x: r.x + x, y: r.y + y, width: (r.width - x).min(side), height: (r.height - y).min(side) }
        })
    })
}

/// Compresses, with all of it out.
fn squeeze(with: &mut Option<Compress>, level: u32, bytes: &[u8], out: &mut Vec<u8>) {
    let with = with.get_or_insert_with(|| Compress::new(Compression::new(level), true));
    let from = with.total_in();
    loop {
        out.reserve(bytes.len() / 4 + 64);
        let done = (with.total_in() - from) as usize;
        // It only fails if it is used after its end, and it has none.
        let _ = with.compress_vec(&bytes[done..], out, FlushCompress::Sync);
        // While there is no room left it may have more to say.
        if (with.total_in() - from) as usize == bytes.len() && out.len() < out.capacity() {
            return;
        }
    }
}
/// The same after its length, in four bytes.
fn with_length(with: &mut Option<Compress>, level: u32, bytes: &[u8], out: &mut Vec<u8>) {
    let at = out.len();
    out.extend([0; 4]);
    squeeze(with, level, bytes, out);
    let n = (out.len() - at - 4) as u32;
    out[at..at + 4].copy_from_slice(&n.to_be_bytes());
}
/// A length of Tight: up to three bytes, the lowest first.
fn compact(n: usize, out: &mut Vec<u8>) {
    debug_assert!(n < 1 << 22);
    out.push((n & 0x7f) as u8 | if n > 0x7f { 0x80 } else { 0 });
    if n > 0x7f {
        out.push((n >> 7 & 0x7f) as u8 | if n > 0x3fff { 0x80 } else { 0 });
    }
    if n > 0x3fff {
        out.push((n >> 14) as u8);
    }
}
/// A length of ZRLE.
fn length(n: usize, out: &mut Vec<u8>) {
    out.extend(std::iter::repeat_n(255, (n - 1) / 255));
    out.push(((n - 1) % 255) as u8);
}
fn each_run(values: &[u32], mut tell: impl FnMut(u32, usize)) {
    values.chunk_by(|a, b| a == b).for_each(|run| tell(run[0], run.len()));
}
/// A row of so many bits for each point, the first ones the highest.
fn pack(row: impl Iterator<Item = usize>, bits: usize, out: &mut Vec<u8>) {
    let (mut now, mut n) = (0, 0);
    for v in row {
        now = now << bits | v;
        n += bits;
        if n == 8 {
            out.push(now as u8);
            (now, n) = (0, 0);
        }
    }
    if n > 0 {
        out.push((now << (8 - n)) as u8);
    }
}
/// The rectangles that are not of the background, each of one colour. Its points are left as the background. It ends when it is told so, and then says no.
fn apart(values: &mut [u32], width: usize, back: u32, mut tell: impl FnMut(usize, usize, usize, usize, u32) -> bool) -> bool {
    let height = values.len() / width;
    for y in 0..height {
        let mut x = 0;
        while x < width {
            let v = values[y * width + x];
            if v == back {
                x += 1;
                continue;
            }
            let w = values[y * width + x..(y + 1) * width].iter().take_while(|o| **o == v).count();
            let h = (y..height).take_while(|row| values[row * width + x..][..w].iter().all(|o| *o == v)).count();
            for row in y..y + h {
                values[row * width + x..][..w].fill(back);
            }
            if !tell(x, y, w, h, v) {
                return false;
            }
            x += w;
        }
    }
    true
}

/// The different values that there are, in the order in which they come, if they are not more than so many.
struct Colours {
    list: Vec<u32>,
    /// How many points have each of the first two.
    count: [usize; 2],
    more: bool,
    /// Where each one is in the list, and one more: by their value, or in the next free place.
    places: Vec<u16>,
}

const PLACES: usize = 1024;

impl Colours {
    fn of(values: &[u32], most: usize) -> Colours {
        let mut c = Colours { list: Vec::new(), count: [0; 2], more: false, places: vec![0; PLACES] };
        for run in values.chunk_by(|a, b| a == b) {
            let at = c.find(run[0]);
            if c.places[at] == 0 {
                if c.list.len() == most {
                    c.more = true;
                    break;
                }
                c.list.push(run[0]);
                c.places[at] = c.list.len() as u16;
            }
            if let Some(count) = c.count.get_mut(usize::from(c.places[at]) - 1) {
                *count += run.len();
            }
        }
        c
    }
    /// Its place, or that where it would be. As three of each four are always free, it ends.
    fn find(&self, value: u32) -> usize {
        let mut at = (value.wrapping_mul(0x9e37_79b1) >> 22) as usize;
        while self.places[at] != 0 && self.list[usize::from(self.places[at]) - 1] != value {
            at = (at + 1) % PLACES;
        }
        at
    }
    /// The number of one of them.
    fn place(&self, value: u32) -> usize {
        usize::from(self.places[self.find(value)]).saturating_sub(1)
    }
    fn is_one(&self) -> bool {
        self.list.len() == 1 && !self.more
    }
    fn all(&self) -> Option<&[u32]> {
        (!self.more).then_some(&self.list)
    }
    /// The one of the first two that more points have.
    fn most(&self) -> u32 {
        self.list[usize::from(self.count[1] > self.count[0])]
    }
    /// The other one, if there are only two.
    fn other(&self, than: u32) -> Option<u32> {
        self.all().filter(|l| l.len() == 2)?.iter().copied().find(|v| *v != than)
    }
}

fn jpeg(of: &Surface, r: Rect, quality: u8) -> Option<Vec<u8>> {
    let rgb: Vec<u8> = (r.y..r.y + r.height).flat_map(|y| &of.row(y)[r.x..r.x + r.width]).flat_map(|p| p.to_be_bytes().into_iter().skip(1)).collect();
    let mut out = Vec::new();
    jpeg_encoder::Encoder::new(&mut out, 10 + quality.min(9) * 10).encode(&rgb, r.width as u16, r.height as u16, jpeg_encoder::ColorType::Rgb).ok()?;
    Some(out)
}

#[cfg(test)]
#[path = "reader.rs"]
pub(super) mod reader;
