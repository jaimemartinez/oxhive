// Public: RFC 6143, 7.7; "The RFB Protocol" of the community, the encodings zlib, Tight and Tight PNG
//! A client that only reads, for the tests: what it draws has to be what was sent.
use super::*;
use flate2::{Decompress, FlushDecompress};

#[derive(Default)]
pub struct Reader {
    zlib: Option<Decompress>,
    zrle: Option<Decompress>,
    tight: [Option<Decompress>; 4],
}

fn loosen(with: &mut Option<Decompress>, bytes: &[u8], most: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(most + 1);
    let with = with.get_or_insert_with(|| Decompress::new(true));
    let from = with.total_in();
    with.decompress_vec(bytes, &mut out, FlushDecompress::Sync).unwrap();
    assert_eq!((with.total_in() - from) as usize, bytes.len(), "all of it is read");
    assert!(out.len() <= most);
    out
}

pub struct Bytes<'a>(pub &'a [u8]);

type How = fn(PixelFormat, u32, &mut Vec<u8>);

impl<'a> Bytes<'a> {
    pub fn some(&mut self, n: usize) -> &'a [u8] {
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        a
    }
    pub fn u8(&mut self) -> u8 {
        self.some(1)[0]
    }
    pub fn u16(&mut self) -> usize {
        u16::from_be_bytes(self.some(2).try_into().unwrap()).into()
    }
    pub fn u32(&mut self) -> u32 {
        u32::from_be_bytes(self.some(4).try_into().unwrap())
    }
    /// The bytes of a point, as many as that way to write it has.
    fn point(&mut self, f: PixelFormat, how: How) -> Vec<u8> {
        let mut one = Vec::new();
        how(f, 0, &mut one);
        self.some(one.len()).to_vec()
    }
    fn points(&mut self, f: PixelFormat, how: How, n: usize) -> Vec<Vec<u8>> {
        (0..n).map(|_| self.point(f, how)).collect()
    }
    fn compact(&mut self) -> usize {
        let a = usize::from(self.u8());
        if a < 128 {
            return a;
        }
        let b = usize::from(self.u8());
        if b < 128 {
            return a & 127 | b << 7;
        }
        a & 127 | (b & 127) << 7 | usize::from(self.u8()) << 14
    }
    fn length(&mut self) -> usize {
        let mut n = 1;
        loop {
            let b = self.u8();
            n += usize::from(b);
            if b != 255 {
                return n;
            }
        }
    }
}

impl Reader {
    /// One rectangle: where it is, its encoding, and the bytes that each point of it had.
    pub fn rect(&mut self, from: &mut Bytes, f: PixelFormat) -> (Rect, i32, Vec<Vec<u8>>) {
        let r = Rect { x: from.u16(), y: from.u16(), width: from.u16(), height: from.u16() };
        let encoding = from.u32() as i32;
        let many = r.width * r.height;
        let to = match encoding {
            0 => from.points(f, PixelFormat::put, many),
            5 => hextile(from, f, r),
            6 => {
                let n = from.u32() as usize;
                loosen(&mut self.zlib, from.some(n), many * f.bytes()).chunks(f.bytes()).map(<[u8]>::to_vec).collect()
            }
            16 => {
                let n = from.u32() as usize;
                let all = loosen(&mut self.zrle, from.some(n), many * 5 + 4096);
                zrle(&mut Bytes(&all), f, r)
            }
            7 | -260 => self.tight(from, f, r),
            other => panic!("{other} is not one of the encodings"),
        };
        (r, encoding, to)
    }
    fn tight(&mut self, from: &mut Bytes, f: PixelFormat, r: Rect) -> Vec<Vec<u8>> {
        let what = from.u8();
        let (one, many) = (f.tight_bytes(), r.width * r.height);
        let stream = &mut self.tight[usize::from(what >> 4 & 3)];
        let mut some = |from: &mut Bytes, n: usize| {
            if n < 12 {
                return from.some(n).to_vec();
            }
            let m = from.compact();
            loosen(stream, from.some(m), n)
        };
        match what >> 4 {
            8 => vec![from.point(f, PixelFormat::put_tight); many],
            9 | 10 => {
                let n = from.compact();
                let start = if what >> 4 == 9 { b"\xff\xd8\xff".as_slice() } else { b"\x89PNG" };
                assert!(from.some(n).starts_with(start));
                vec![Vec::new(); many]
            }
            0..4 => some(from, many * one).chunks(one).map(<[u8]>::to_vec).collect(),
            4..8 => {
                assert_eq!(from.u8(), 1, "a table");
                let colours = usize::from(from.u8()) + 1;
                let table = from.points(f, PixelFormat::put_tight, colours);
                if colours == 2 {
                    let row = r.width.div_ceil(8);
                    let all = some(from, row * r.height);
                    (0..many).map(|n| table[usize::from(all[n / r.width * row + n % r.width / 8] >> (7 - n % r.width % 8) & 1)].clone()).collect()
                } else {
                    some(from, many).iter().map(|b| table[usize::from(*b)].clone()).collect()
                }
            }
            _ => panic!("Tight has no {what:#x}"),
        }
    }
}

fn hextile(from: &mut Bytes, f: PixelFormat, r: Rect) -> Vec<Vec<u8>> {
    let mut to = vec![Vec::new(); r.width * r.height];
    let (mut back, mut front) = (Vec::new(), Vec::new());
    for t in pieces(Rect { x: 0, y: 0, ..r }, 16) {
        let what = from.u8();
        let mut fill = |x: usize, y: usize, w: usize, h: usize, p: &Vec<u8>| {
            assert!(x + w <= t.width && y + h <= t.height && !p.is_empty());
            (y..y + h).for_each(|y| to[(t.y + y) * r.width + t.x + x..][..w].fill(p.clone()));
        };
        if what & 1 != 0 {
            for (n, p) in from.points(f, PixelFormat::put, t.width * t.height).iter().enumerate() {
                fill(n % t.width, n / t.width, 1, 1, p);
            }
            (back, front) = (Vec::new(), Vec::new());
            continue;
        }
        if what & 2 != 0 {
            back = from.point(f, PixelFormat::put);
        }
        if what & 4 != 0 {
            front = from.point(f, PixelFormat::put);
        }
        fill(0, 0, t.width, t.height, &back);
        let n = if what & 8 != 0 { from.u8() } else { 0 };
        for _ in 0..n {
            let p = if what & 16 != 0 { from.point(f, PixelFormat::put) } else { front.clone() };
            let (at, size) = (usize::from(from.u8()), usize::from(from.u8()));
            fill(at >> 4, at & 15, (size >> 4) + 1, (size & 15) + 1, &p);
        }
        if what & 16 != 0 {
            front = Vec::new();
        }
    }
    to
}

fn zrle(all: &mut Bytes, f: PixelFormat, r: Rect) -> Vec<Vec<u8>> {
    let mut to = vec![Vec::new(); r.width * r.height];
    let how: How = PixelFormat::put_compact;
    for t in pieces(Rect { x: 0, y: 0, ..r }, 64) {
        let what = usize::from(all.u8());
        let many = t.width * t.height;
        let mut points: Vec<Vec<u8>> = Vec::new();
        match what {
            0 => points = all.points(f, how, many),
            1 => points = vec![all.point(f, how); many],
            2..=16 => {
                let table = all.points(f, how, what);
                let bits = match what {
                    2 => 1,
                    3 | 4 => 2,
                    _ => 4,
                };
                for _ in 0..t.height {
                    let row = all.some((t.width * bits).div_ceil(8));
                    points.extend((0..t.width).map(|x| table[usize::from(row[x * bits / 8]) >> (8 - bits - x * bits % 8) & ((1 << bits) - 1)].clone()));
                }
            }
            128 => {
                while points.len() < many {
                    let p = all.point(f, how);
                    points.extend(vec![p; all.length()]);
                }
            }
            130.. => {
                let table = all.points(f, how, what - 128);
                while points.len() < many {
                    let at = usize::from(all.u8());
                    let n = if at >= 128 { all.length() } else { 1 };
                    points.extend(vec![table[at & 127].clone(); n]);
                }
            }
            _ => panic!("ZRLE has no {what}"),
        }
        assert_eq!(points.len(), many);
        points.chunks(t.width).enumerate().for_each(|(y, row)| to[(t.y + y) * r.width + t.x..][..t.width].clone_from_slice(row));
    }
    assert!(all.0.is_empty());
    to
}

/// The bytes that a point has in an encoding.
pub fn wanted(encoding: i32, f: PixelFormat, point: u32) -> Vec<u8> {
    let mut out = Vec::new();
    match encoding {
        16 => f.put_compact(f.value(point), &mut out),
        7 | -260 => f.put_tight(f.value(point), &mut out),
        _ => f.put(f.value(point), &mut out),
    }
    out
}

#[test]
fn what_is_read_is_what_was_seen() {
    let mut odd = 88_172_645_463_325_252u64;
    let mut next = |most: u64| {
        odd ^= odd << 13;
        odd ^= odd >> 7;
        odd ^= odd << 17;
        (odd >> 20) % most
    };
    let of = |b: [u8; 16]| PixelFormat::of(&b).unwrap();
    let formats = [
        PixelFormat::OURS,
        PixelFormat::TABLE,
        of([16, 16, 1, 1, 0, 31, 0, 63, 0, 31, 11, 5, 0, 0, 0, 0]),
        of([32, 24, 1, 1, 0, 255, 0, 255, 0, 255, 24, 16, 8, 0, 0, 0]),
        of([32, 32, 0, 1, 0, 255, 0, 255, 0, 255, 0, 8, 24, 0, 0, 0]),
    ];
    for encoding in [Encoding::Raw, Encoding::Hextile, Encoding::Zlib, Encoding::Zrle, Encoding::Tight] {
        for format in formats {
            let (mut e, mut client) = (Encoder { encoding, format, ..Encoder::default() }, Reader::default());
            let mut s = Surface::default();
            s.size(300, 140).unwrap();
            for round in 0..16 {
                // Of one colour, of two, of a few, of many in runs, and of any.
                let many = [1, 2, 4, 16, 17, 100, 300, 1 << 24][round % 8];
                for y in 0..140 {
                    let mut row = Vec::new();
                    while row.len() < 300 {
                        let c = (next(many) as u32).wrapping_mul(0x01_4f2b) & 0xff_ffff;
                        row.extend(std::iter::repeat_n(c, 1 + next([600, 40, 3, 1][(round + round / 8) % 4]) as usize));
                    }
                    s.put(0, y, &row[..300]);
                }
                e.set_level(round as u32);
                let (x, y) = (next(290) as usize, next(130) as usize);
                let some = Rect { x, y, width: 1 + next(300 - x as u64) as usize, height: 1 + next(140 - y as u64) as usize };
                for r in [Rect { x: 0, y: 0, width: 300, height: 140 }, some, Rect { x, y, width: 1, height: 1 }] {
                    let mut out = Vec::new();
                    let n = e.put(&s, r, &mut out);
                    let mut from = Bytes(&out);
                    let mut points = 0;
                    for _ in 0..n {
                        let (at, said, to) = client.rect(&mut from, format);
                        assert!(said == encoding as i32 && at.x >= r.x && at.y >= r.y && at.x + at.width <= r.x + r.width && at.y + at.height <= r.y + r.height);
                        points += to.len();
                        for (n, p) in to.iter().enumerate() {
                            assert_eq!(*p, wanted(said, format, s.row(at.y + n / at.width)[at.x + n % at.width]), "{encoding:?} {format:?} {round} {r:?} {n}");
                        }
                    }
                    assert!(from.0.is_empty() && points == r.width * r.height);
                }
            }
        }
    }
}

#[test]
fn pictures_inside() {
    let mut s = Surface::default();
    s.size(200, 130).unwrap();
    for y in 0..130u32 {
        s.put(0, y as usize, &(0..200).map(|x| (x * y * 77) & 0xff_ffff).collect::<Vec<u32>>());
    }
    let r = Rect { x: 0, y: 0, width: 200, height: 130 };
    for (encoding, quality) in [(Encoding::Tight, Some(5)), (Encoding::TightPng, None)] {
        let mut e = Encoder { encoding, quality, ..Encoder::default() };
        let mut out = Vec::new();
        assert_eq!(e.put(&s, r, &mut out), 4);
        let (mut client, mut from) = (Reader::default(), Bytes(&out));
        (0..4).for_each(|_| assert_eq!(client.rect(&mut from, PixelFormat::OURS).1, encoding as i32));
        assert!(from.0.is_empty());
    }
}
