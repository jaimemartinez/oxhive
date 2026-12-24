//! Client for the VNC server of QEMU (RFB 3.8), over a connection that was handed to QEMU.
//!
//! What comes through here is drawn by the guest: every size is checked before memory is asked for,
//! and anything that does not fit ends the connection. Only what QEMU sends when asked this way is
//! understood, and nothing of it reaches a browser as it came.

use anyhow::{Context, Result, bail, ensure};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// Larger than any screen that QEMU offers. Four bytes for each point: 100 MiB at most.
pub const MAX_SIDE: u16 = 8192;
pub const MAX_POINTS: usize = 5120 * 5120;
const MAX_POINTER: u16 = 256;
const MAX_RECTS: u16 = 32768;
const MAX_CUT: u32 = 1 << 20;

const RAW: i32 = 0;
const POINTER: i32 = -239;
const POINTER_ALPHA: i32 = -314;
const SIZE: i32 = -223;
const SIZE_EXT: i32 = -308;
const RELATIVE: i32 = -257;
const EXT_KEYS: i32 = -258;
const LEDS: i32 = -261;
const SOUND: i32 = -259;
const MAX_SOUND: u32 = 1 << 20;

/// A picture, each point as 0x00RRGGBB.
#[derive(Clone, Default, PartialEq)]
pub struct Picture {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u32>,
}

impl Picture {
    pub fn new(w: usize, h: usize) -> Self {
        Self { w, h, px: vec![0; w * h] }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
}

/// The shape of the pointer of the guest, as RGBA. Without width, the guest hides it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shape {
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
    pub rgba: Vec<u8>,
}

#[derive(Debug, PartialEq)]
pub enum Event {
    /// These parts of the picture are new. All of them belong to the same moment.
    Drawn(Vec<Rect>),
    /// The picture has another size and is black until it is drawn again.
    Resized,
    Shape(Shape),
    /// The guest follows movements and not positions.
    Relative(bool),
    /// Scroll, Num and Caps, from the lowest bit.
    Leds(u8),
    /// Whether the guest took the size that it was asked for.
    Resizes(bool),
    Bell,
    /// 16 bits, two sides, at the rate of `sound`.
    Sound(Vec<u8>),
}

fn check_size(w: u16, h: u16) -> Result<()> {
    ensure!((1..=MAX_SIDE).contains(&w) && (1..=MAX_SIDE).contains(&h) && w as usize * h as usize <= MAX_POINTS, "a screen of {w} by {h} is too large");
    Ok(())
}

pub struct Reader<R> {
    io: R,
    pub picture: Picture,
    /// Reused, so that a moving picture does not ask for memory all the time.
    row: Vec<u8>,
}

/// Agrees the protocol and returns the reader with the picture still black.
pub async fn begin<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(mut r: R, w: &mut W) -> Result<Reader<R>> {
    let mut hello = [0; 12];
    r.read_exact(&mut hello).await?;
    ensure!(&hello[..4] == b"RFB ", "it is not a VNC server");
    w.write_all(b"RFB 003.008\n").await?;
    let n = r.read_u8().await?;
    let mut kinds = vec![0; n as usize];
    r.read_exact(&mut kinds).await?;
    ensure!(kinds.contains(&1), "QEMU asks for a password for its screen");
    w.write_all(&[1]).await?;
    ensure!(r.read_u32().await? == 0, "QEMU refused to show its screen");
    // Not shared: QEMU does not count these against a limit that it sets to zero without a door.
    w.write_all(&[0]).await?;
    let (width, height) = (r.read_u16().await?, r.read_u16().await?);
    check_size(width, height)?;
    r.read_exact(&mut [0; 16]).await?;
    let name = r.read_u32().await?;
    ensure!(name <= 4096, "strange name");
    r.read_exact(&mut vec![0; name as usize]).await?;

    let mut out = vec![0, 0, 0, 0];
    // 32 bits, little endian, red on top: as `Picture` has them.
    out.extend([32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 16, 8, 0, 0, 0, 0]);
    let kinds = [RAW, SIZE, SIZE_EXT, POINTER_ALPHA, POINTER, RELATIVE, EXT_KEYS, LEDS, SOUND];
    out.extend([2, 0]);
    out.extend((kinds.len() as u16).to_be_bytes());
    kinds.iter().for_each(|k| out.extend(k.to_be_bytes()));
    w.write_all(&out).await?;
    Ok(Reader { io: r, picture: Picture::new(width as usize, height as usize), row: vec![] })
}

impl<R: AsyncRead + Unpin> Reader<R> {
    /// Everything that the next message says. Not to be cancelled halfway.
    pub async fn next(&mut self) -> Result<Vec<Event>> {
        match self.io.read_u8().await.context("QEMU closed its screen")? {
            0 => self.update().await,
            2 => Ok(vec![Event::Bell]),
            // Its clipboard is not used, but it may come.
            3 => {
                self.io.read_exact(&mut [0; 3]).await?;
                let n = self.io.read_i32().await?.unsigned_abs();
                ensure!(n <= MAX_CUT, "a text of {n} bytes is too long");
                self.skip(n as usize).await?;
                Ok(vec![])
            }
            255 => {
                ensure!(self.io.read_u8().await? == 1, "unknown message of QEMU");
                if self.io.read_u16().await? != 2 {
                    return Ok(vec![]);
                }
                let n = self.io.read_u32().await?;
                ensure!(n <= MAX_SOUND, "{n} bytes of sound are too many");
                let mut b = vec![0; n as usize];
                self.io.read_exact(&mut b).await?;
                Ok(vec![Event::Sound(b)])
            }
            t => bail!("unknown message {t}"),
        }
    }

    async fn skip(&mut self, mut n: usize) -> Result<()> {
        let mut some = [0; 4096];
        while n > 0 {
            let k = n.min(some.len());
            self.io.read_exact(&mut some[..k]).await?;
            n -= k;
        }
        Ok(())
    }

    async fn update(&mut self) -> Result<Vec<Event>> {
        self.io.read_u8().await?;
        let count = self.io.read_u16().await?;
        ensure!(count <= MAX_RECTS, "too many pieces");
        let (mut events, mut drawn) = (vec![], vec![]);
        for _ in 0..count {
            let (x, y) = (self.io.read_u16().await?, self.io.read_u16().await?);
            let (w, h) = (self.io.read_u16().await?, self.io.read_u16().await?);
            match self.io.read_i32().await? {
                RAW => {
                    let r = Rect { x: x as usize, y: y as usize, w: w as usize, h: h as usize };
                    self.raw(&r).await?;
                    if w > 0 && h > 0 {
                        drawn.push(r);
                    }
                }
                kind @ (SIZE | SIZE_EXT) => {
                    if kind == SIZE_EXT {
                        let n = self.io.read_u8().await? as usize;
                        self.skip(3 + 16 * n).await?;
                        // An answer to what was asked: that it could not be or, with 4, that the guest was told.
                        if x == 1 {
                            events.push(Event::Resizes(matches!(y, 0 | 4)));
                        }
                        if x == 1 && y != 0 {
                            continue;
                        }
                    }
                    check_size(w, h)?;
                    if (self.picture.w, self.picture.h) != (w as usize, h as usize) {
                        self.picture = Picture::new(w as usize, h as usize);
                        drawn.clear();
                        events.push(Event::Resized);
                    }
                }
                kind @ (POINTER | POINTER_ALPHA) => events.push(Event::Shape(self.shape(x, y, w, h, kind == POINTER_ALPHA).await?)),
                RELATIVE => events.push(Event::Relative(x == 0)),
                EXT_KEYS | SOUND => {}
                LEDS => events.push(Event::Leds(self.io.read_u8().await? & 7)),
                other => bail!("QEMU sent a kind of picture that was not asked for ({other})"),
            }
        }
        if !drawn.is_empty() {
            events.push(Event::Drawn(drawn));
        }
        Ok(events)
    }

    async fn raw(&mut self, r: &Rect) -> Result<()> {
        ensure!(r.x + r.w <= self.picture.w && r.y + r.h <= self.picture.h, "a piece falls outside the screen");
        if r.w == 0 {
            return Ok(());
        }
        // Several rows at once: each read costs more than what it brings.
        let rows = (256 << 10) / (r.w * 4) + 1;
        let mut y = r.y;
        while y < r.y + r.h {
            let n = rows.min(r.y + r.h - y);
            self.row.resize(n * r.w * 4, 0);
            self.io.read_exact(&mut self.row).await?;
            for (i, line) in self.row.chunks_exact(r.w * 4).enumerate() {
                let at = (y + i) * self.picture.w + r.x;
                for (p, b) in self.picture.px[at..at + r.w].iter_mut().zip(line.as_chunks::<4>().0) {
                    *p = u32::from_le_bytes([b[0], b[1], b[2], 0]);
                }
            }
            y += n;
        }
        Ok(())
    }

    async fn shape(&mut self, x: u16, y: u16, w: u16, h: u16, alpha: bool) -> Result<Shape> {
        ensure!(w <= MAX_POINTER && h <= MAX_POINTER, "a pointer of {w} by {h} is too large");
        if alpha {
            ensure!(self.io.read_i32().await? == RAW, "a pointer in an unknown format");
        }
        let n = w as usize * h as usize;
        let mut rgba = vec![0; n * 4];
        self.io.read_exact(&mut rgba).await?;
        if !alpha {
            // As points of the screen, and then which of them are seen.
            let line = (w as usize).div_ceil(8);
            let mut mask = vec![0; line * h as usize];
            self.io.read_exact(&mut mask).await?;
            for (i, p) in rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let (row, col) = (i / w as usize, i % w as usize);
                p.swap(0, 2);
                p[3] = if mask[row * line + col / 8] & (0x80 >> (col % 8)) != 0 { 255 } else { 0 };
            }
        }
        if rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 0) {
            return Ok(Shape::default());
        }
        Ok(Shape { x: x.min(w - 1), y: y.min(h - 1), w, h, rgba })
    }
}

// ---- What is sent to QEMU ----

/// Of what changed since the last time, or everything.
pub fn ask(changed: bool, w: usize, h: usize) -> [u8; 10] {
    let ([a, b], [c, d]) = ((w as u16).to_be_bytes(), (h as u16).to_be_bytes());
    [3, changed as u8, 0, 0, 0, 0, a, b, c, d]
}

/// `code` is the number of the key in the first set of codes of the PC; with its prefix, plus 0x80.
/// No symbol goes with it, so QEMU has nothing to guess about layouts.
pub fn key(code: u8, down: bool) -> [u8; 12] {
    [255, 0, 0, down as u8, 0, 0, 0, 0, 0, 0, 0, code]
}

/// A position; or, if the guest wants movements, those around 0x7fff.
pub fn pointer(buttons: u8, x: u16, y: u16) -> [u8; 6] {
    let ([a, b], [c, d]) = (x.to_be_bytes(), y.to_be_bytes());
    [5, buttons, a, b, c, d]
}

/// Asks for what the guest plays, or for no more of it.
pub fn sound(on: bool) -> Vec<u8> {
    let [a, b, c, d] = super::sound::RATE.to_be_bytes();
    if on { vec![255, 1, 0, 2, 3, 2, a, b, c, d, 255, 1, 0, 0] } else { vec![255, 1, 0, 1] }
}

/// Asks the guest for a screen of this size, if its card knows how to.
pub fn resize(w: u16, h: u16) -> [u8; 24] {
    let ([a, b], [c, d]) = (w.to_be_bytes(), h.to_be_bytes());
    [251, 0, a, b, c, d, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, a, b, c, d, 0, 0, 0, 0]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hello(w: u16, h: u16) -> Vec<u8> {
        let mut v = b"RFB 003.008\n\x01\x01\0\0\0\0".to_vec();
        v.extend(w.to_be_bytes());
        v.extend(h.to_be_bytes());
        v.extend([0; 16]);
        v.extend(b"\0\0\0\x04QEMU");
        v
    }

    fn rect(x: u16, y: u16, w: u16, h: u16, kind: i32) -> Vec<u8> {
        [x, y, w, h].iter().flat_map(|v| v.to_be_bytes()).chain(kind.to_be_bytes()).collect()
    }

    async fn open(more: &[u8]) -> Result<Reader<&'static [u8]>> {
        let all: &'static [u8] = Vec::leak([hello(4, 2), more.to_vec()].concat());
        begin(all, &mut tokio::io::sink()).await
    }

    #[tokio::test]
    async fn draws_and_changes_size() {
        let mut m = vec![0, 0, 0, 1];
        m.extend(rect(1, 1, 2, 1, RAW));
        m.extend([0x33, 0x22, 0x11, 0, 0xff, 0, 0, 9]);
        m.extend([0, 0, 0, 2]);
        m.extend(rect(0, 0, 3, 3, SIZE_EXT));
        m.extend([1, 0, 0, 0]);
        m.extend([0; 16]);
        m.extend(rect(0, 0, 1, 1, RELATIVE));
        let mut r = open(&m).await.unwrap();
        assert_eq!(r.next().await.unwrap(), [Event::Drawn(vec![Rect { x: 1, y: 1, w: 2, h: 1 }])]);
        assert_eq!(r.picture.px, [0, 0, 0, 0, 0, 0x112233, 0xff, 0]);
        assert_eq!(r.next().await.unwrap(), [Event::Resized, Event::Relative(true)]);
        assert_eq!((r.picture.w, r.picture.px.len()), (3, 9));
        assert!(r.next().await.is_err());
    }

    #[tokio::test]
    async fn reads_both_kinds_of_pointer() {
        let mut m = vec![0, 0, 0, 3];
        m.extend(rect(9, 0, 1, 2, POINTER));
        m.extend([1, 2, 3, 0, 4, 5, 6, 0, 0x80, 0]);
        m.extend(rect(0, 0, 1, 1, POINTER_ALPHA));
        m.extend([0, 0, 0, 0, 7, 8, 9, 128]);
        m.extend(rect(0, 0, 0, 0, POINTER));
        let e = open(&m).await.unwrap().next().await.unwrap();
        assert_eq!(e[0], Event::Shape(Shape { x: 0, y: 0, w: 1, h: 2, rgba: vec![3, 2, 1, 255, 6, 5, 4, 0] }));
        assert_eq!(e[1], Event::Shape(Shape { x: 0, y: 0, w: 1, h: 1, rgba: vec![7, 8, 9, 128] }));
        assert_eq!(e[2], Event::Shape(Shape::default()));
    }

    #[tokio::test]
    async fn refuses_what_does_not_fit() {
        for (r, why) in [
            (rect(3, 0, 2, 1, RAW), "outside"),
            (rect(0, 1, 1, 2, RAW), "outside"),
            (rect(0, 0, 9000, 1, SIZE), "too large"),
            (rect(0, 0, 8000, 8000, SIZE), "too large"),
            (rect(0, 0, 0, 5, SIZE), "too large"),
            (rect(0, 0, 300, 1, POINTER), "too large"),
            (rect(0, 0, 1, 1, 7), "not asked"),
        ] {
            let e = open(&[vec![0, 0, 0, 1], r].concat()).await.unwrap().next().await.unwrap_err();
            assert!(e.to_string().contains(why), "{e}");
        }
        assert!(open(&[255, 1, 0, 2, 0x7f, 0, 0, 0]).await.unwrap().next().await.is_err());
        assert_eq!(open(&[255, 1, 0, 2, 0, 0, 0, 2, 5, 6]).await.unwrap().next().await.unwrap(), [Event::Sound(vec![5, 6])]);
        assert!(open(&[3, 0, 0, 0, 0x7f, 0, 0, 0]).await.unwrap().next().await.is_err());
        let mut huge: &[u8] = &hello(u16::MAX, u16::MAX);
        assert!(begin(&mut huge, &mut tokio::io::sink()).await.is_err());
    }

    /// Whatever comes, it ends in a message or an error, and the picture has the size it says.
    #[tokio::test]
    async fn survives_noise() {
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for round in 0..3000 {
            let mut m = vec![];
            for _ in 0..6 {
                m.extend([0, 0, 0, (next() % 4) as u8]);
                for _ in 0..3 {
                    let kinds = [RAW, SIZE, SIZE_EXT, POINTER, POINTER_ALPHA, RELATIVE, LEDS, EXT_KEYS];
                    m.extend(rect((next() % 5) as u16, (next() % 3) as u16, (next() % 6) as u16, (next() % 4) as u16, kinds[(next() % 8) as usize]));
                    m.extend((0..next() % 80).map(|_| if round % 2 == 0 { 0 } else { next() as u8 }).collect::<Vec<_>>());
                }
            }
            let mut r = open(&m).await.unwrap();
            while r.next().await.is_ok() {
                assert_eq!(r.picture.px.len(), r.picture.w * r.picture.h);
            }
        }
    }
}
