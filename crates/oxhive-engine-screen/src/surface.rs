// Own
//! A picture in the memory of the engine: what somebody looks at. It is drawn a row at a time, and it finds by itself what changed.

/// More points than these are not drawn: 7680 by 4320 fit. They are 128 MiB, and the guest chooses the size.
pub const MOST_POINTS: u64 = 1 << 25;
/// What changed is known by pieces of this many points of a row.
pub const PIECE: usize = 16;

/// The size goes with the points, and both change at once: see [`Surface::size`].
#[derive(Clone, Default)]
pub struct Surface {
    width: usize,
    height: usize,
    /// `width * height` of them, as 0x00RRGGBB.
    points: Vec<u32>,
    /// A bit for each piece of each row.
    changed: Vec<u64>,
}

impl Surface {
    pub fn width(&self) -> usize {
        self.width
    }
    pub fn height(&self) -> usize {
        self.height
    }
    pub fn is_empty(&self) -> bool {
        self.points.is_empty()
    }
    /// How many words of bits each row has.
    fn words(&self) -> usize {
        self.width.div_ceil(PIECE * 64)
    }
    /// Makes it of another size, all black and all changed. True if it was not of this one. One that is too big, or has nothing, is refused, and it stays as it was.
    pub fn size(&mut self, width: u32, height: u32) -> Result<bool, TooBig> {
        if width == 0 || height == 0 || u64::from(width) * u64::from(height) > MOST_POINTS {
            return Err(TooBig);
        }
        let (width, height) = (width as usize, height as usize);
        if (width, height) == (self.width, self.height) {
            return Ok(false);
        }
        *self = Surface { width, height, points: vec![0; width * height], changed: Vec::new() };
        self.changed = vec![u64::MAX; self.words() * height];
        Ok(true)
    }
    /// A row, from 0. Nothing if there is no such one.
    pub fn row(&self, y: usize) -> &[u32] {
        if y >= self.height { &[] } else { &self.points[y * self.width..][..self.width] }
    }
    /// The whole picture, one row after another.
    pub fn points(&self) -> &[u32] {
        &self.points
    }
    /// Puts these points in a row, from `x` on. What goes beyond its edges is left out.
    pub fn put(&mut self, x: usize, y: usize, points: &[u32]) {
        if x >= self.width || y >= self.height {
            return;
        }
        let points = &points[..points.len().min(self.width - x)];
        let at = y * self.width + x;
        let there = &mut self.points[at..at + points.len()];
        // Most rows are as they were.
        if there == points {
            return;
        }
        let words = self.width.div_ceil(PIECE * 64);
        let bits = &mut self.changed[y * words..][..words];
        let mut done = 0;
        while done < points.len() {
            let piece = (x + done) / PIECE;
            let n = ((piece + 1) * PIECE - (x + done)).min(points.len() - done);
            if there[done..done + n] != points[done..done + n] {
                there[done..done + n].copy_from_slice(&points[done..done + n]);
                bits[piece / 64] |= 1 << (piece % 64);
            }
            done += n;
        }
    }
    pub fn black(&mut self) {
        let row = vec![0; self.width];
        for y in 0..self.height {
            self.put(0, y, &row);
        }
    }
    /// Whether something changed since `take`.
    pub fn is_changed(&self) -> bool {
        self.changed.iter().any(|w| *w != 0)
    }
    /// What changed since the last time, and it forgets it.
    pub fn take(&mut self) -> Changed {
        let changed = Changed { width: self.width, height: self.height, words: self.words(), bits: self.changed.clone() };
        self.changed.fill(0);
        changed
    }
}

/// The guest asked for a picture that is not drawn.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct TooBig;

/// A piece of a picture.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Rect {
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
}

/// Which pieces of which rows changed, of a picture of that size.
#[derive(Clone, Default)]
pub struct Changed {
    width: usize,
    height: usize,
    words: usize,
    bits: Vec<u64>,
}

impl Changed {
    pub fn none(width: usize, height: usize) -> Changed {
        let words = width.div_ceil(PIECE * 64);
        Changed { width, height, words, bits: vec![0; words * height] }
    }
    pub fn whole(width: usize, height: usize) -> Changed {
        let words = width.div_ceil(PIECE * 64);
        Changed { width, height, words, bits: vec![u64::MAX; words * height] }
    }
    pub fn is_empty(&self) -> bool {
        self.bits.iter().all(|w| *w == 0)
    }
    /// Those of both. If they are not of the same size, it is all of `next`.
    pub fn and(&mut self, next: &Changed) {
        if (self.width, self.height) == (next.width, next.height) {
            self.bits.iter_mut().zip(&next.bits).for_each(|(a, b)| *a |= b);
        } else {
            *self = Changed::whole(next.width, next.height);
        }
    }
    pub fn size(&self) -> (usize, usize) {
        (self.width, self.height)
    }
    /// What is of that rectangle counts too, up to the edge of the pieces where it is.
    pub fn add(&mut self, r: Rect) {
        let (right, down) = (r.x.saturating_add(r.width).min(self.width), r.y.saturating_add(r.height).min(self.height));
        if r.x >= right {
            return;
        }
        for y in r.y..down {
            for p in r.x / PIECE..right.div_ceil(PIECE) {
                self.bits[y * self.words + p / 64] |= 1 << (p % 64);
            }
        }
    }
    /// As `rects`, but if they are more than so many, only one for each of those rows that has something, with what is between them.
    pub fn few(self, most_rows: usize, most: usize) -> Vec<Rect> {
        let height = self.height;
        let all = self.rects(most_rows);
        if all.len() <= most {
            return all;
        }
        let mut out: Vec<Rect> = Vec::new();
        for band in (0..height).step_by(most_rows.max(1)) {
            let end = (band + most_rows.max(1)).min(height);
            // A rectangle may go on from the one above.
            let of = all.iter().filter(|r| r.y < end && r.y + r.height > band);
            let around = of.fold(None, |a: Option<(usize, usize)>, r| Some(a.map_or((r.x, r.x + r.width), |(x, right)| (x.min(r.x), right.max(r.x + r.width)))));
            out.extend(around.map(|(x, right)| Rect { x, y: band, width: right - x, height: end - band }));
        }
        out
    }
    fn is(&self, piece: usize, y: usize) -> bool {
        self.bits.get(y * self.words + piece / 64).is_some_and(|w| w >> (piece % 64) & 1 != 0)
    }
    /// As rectangles that are not one over another, up to so many rows each: pieces that are together in a row, and go on in those below.
    pub fn rects(mut self, most_rows: usize) -> Vec<Rect> {
        let pieces = self.width.div_ceil(PIECE);
        let mut out = Vec::new();
        for y in 0..self.height {
            let row = &self.bits[y * self.words..][..self.words];
            if row.iter().all(|w| *w == 0) {
                continue;
            }
            let mut first = 0;
            while first < pieces {
                if !self.is(first, y) {
                    first += 1;
                    continue;
                }
                let end = (first..pieces).find(|p| !self.is(*p, y)).unwrap_or(pieces);
                let mut rows = 1;
                while y + rows < self.height && rows < most_rows.max(1) && (first..end).all(|p| self.is(p, y + rows)) {
                    rows += 1;
                }
                for (row, p) in (y..y + rows).flat_map(|row| (first..end).map(move |p| (row, p))) {
                    self.bits[row * self.words + p / 64] &= !(1 << (p % 64));
                }
                let x = first * PIECE;
                out.push(Rect { x, y, width: (end * PIECE).min(self.width) - x, height: rows });
                first = end;
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_finds_what_changed() {
        let mut s = Surface::default();
        assert_eq!(s.size(100, 40), Ok(true));
        assert_eq!(s.take().rects(1000), [Rect { x: 0, y: 0, width: 100, height: 40 }]);
        assert_eq!(s.size(100, 40), Ok(false));
        s.put(0, 3, &[0; 100]);
        assert!(!s.is_changed(), "what is the same is no change");
        s.put(30, 3, &[1; 4]);
        s.put(30, 4, &[1; 4]);
        s.put(98, 4, &[1; 40]);
        s.put(0, 40, &[1; 40]);
        s.put(100, 0, &[1; 40]);
        let changed = s.take();
        assert_eq!(changed.clone().rects(1000), [Rect { x: 16, y: 3, width: 32, height: 2 }, Rect { x: 96, y: 4, width: 4, height: 1 }]);
        assert_eq!(changed.rects(1).len(), 3);
        assert_eq!((s.row(3)[29..35].to_vec(), s.row(4)[97..].to_vec(), s.row(40).len()), (vec![0, 1, 1, 1, 1, 0], vec![0, 1, 1], 0));
        s.black();
        assert_eq!(s.take().rects(1000).len(), 2);
    }

    #[test]
    fn a_size_that_is_too_big_changes_nothing() {
        let mut s = Surface::default();
        assert!(s.size(7680, 4320).is_ok());
        for (w, h) in [(16000, 12000), (0, 5), (5, 0), (u32::MAX, u32::MAX)] {
            assert_eq!(s.size(w, h), Err(TooBig));
            assert_eq!((s.width(), s.height(), s.points().len()), (7680, 4320, 7680 * 4320));
        }
    }

    /// Must not 20: however the guest scatters what it changes, there are not more rectangles than was said, and all of it is inside of them.
    #[test]
    fn few_rectangles() {
        let mut c = Changed { width: 1000, height: 300, words: 1, bits: vec![0; 300] };
        for y in 0..300 {
            for x in (y % 2..62).step_by(2) {
                c.add(Rect { x: x * PIECE + 3, y, width: 1, height: 1 });
            }
        }
        c.add(Rect { x: 999, y: 299, width: usize::MAX, height: usize::MAX });
        c.add(Rect { x: 1000, y: 0, width: 5, height: 5 });
        assert_eq!(c.clone().rects(64).len(), 31 * 300);
        let few = c.clone().few(64, 100);
        assert_eq!(few.len(), 5);
        for r in c.rects(1) {
            assert!(few.iter().any(|f| f.x <= r.x && f.y <= r.y && f.x + f.width >= r.x + r.width && f.y + f.height > r.y), "{r:?}");
        }
    }
}
