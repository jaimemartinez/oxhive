// Spec: docs/engine-specs/edid.md
// Public: VESA Enhanced EDID Standard 1.4; VESA DMT 1.0; CTA-861; VESA DisplayID 1.3
//! What the monitor that nobody has says of itself. The guest chooses its size by it.
use oxhive_engine_base::{Opt, Options, Refused};

/// The options of all the cards that have one.
pub const EDID: Opt = Opt { name: "edid", kind: "yes", about: "it has a monitor that says its sizes (on)" };
pub const XRES: Opt = Opt { name: "xres", kind: "number", about: "the width that the monitor likes most (1280)" };
pub const YRES: Opt = Opt { name: "yres", kind: "number", about: "its height (800)" };
pub const XMAX: Opt = Opt { name: "xmax", kind: "number", about: "it offers no width over this one, or any if it is 0 (0)" };
pub const YMAX: Opt = Opt { name: "ymax", kind: "number", about: "the same of the height (0)" };
pub const RATE: Opt = Opt { name: "refresh_rate", kind: "number", about: "how many times it is drawn in a thousand seconds (75000)" };

/// A size that is offered: its code in CTA-861, and the byte and the bit of the third table of standard timings.
struct Offer(u32, u32, Option<u8>, Option<(usize, u8)>);

const OFFERS: [Offer; 19] = [
    Offer(5120, 2160, Some(0x7d), None),
    Offer(4096, 2160, Some(0x65), None),
    Offer(3840, 2160, Some(0x60), None),
    Offer(2560, 1080, Some(0x59), None),
    Offer(2048, 1152, None, None),
    Offer(1920, 1080, Some(0x1f), None),
    Offer(3840, 2160, Some(0x61), None),
    Offer(1920, 1200, None, Some((10, 0))),
    Offer(1600, 1200, None, Some((9, 2))),
    Offer(1680, 1050, None, Some((9, 5))),
    Offer(1440, 900, None, Some((8, 5))),
    Offer(1280, 1024, None, Some((7, 1))),
    Offer(1280, 960, None, Some((7, 3))),
    Offer(1280, 768, None, Some((7, 6))),
    Offer(1920, 1440, None, Some((11, 5))),
    Offer(1856, 1392, None, Some((10, 3))),
    Offer(1792, 1344, None, Some((10, 5))),
    Offer(1440, 1050, None, Some((8, 1))),
    Offer(1360, 768, None, Some((8, 7))),
];

/// What the monitor is like. A 0 is what it has by itself.
#[derive(Clone, Copy, Default, Debug)]
pub struct Monitor {
    pub width: u32,
    pub height: u32,
    /// In millimetres, if a window knows them.
    pub real: (u32, u32),
    pub widest: u32,
    pub highest: u32,
    pub rate: u32,
}

/// The width of one way of the timing: what is seen, what is not, and in it the front and the pulse.
struct Way {
    seen: u32,
    blank: u32,
    front: u32,
    pulse: u32,
}

impl Monitor {
    pub fn of(options: &Options) -> Result<Monitor, Refused> {
        let number = |o: Opt| {
            let n = options.number(o.name)?.unwrap_or(0);
            u32::try_from(n).map_err(|_| Refused::new(format!("{}={n} is too large", o.name)))
        };
        Ok(Monitor { width: number(XRES)?, height: number(YRES)?, real: (0, 0), widest: number(XMAX)?, highest: number(YMAX)?, rate: number(RATE)? })
    }
    /// Its bytes, in as many blocks of 128 as there is room for, up to 3.
    pub fn bytes(&self, room: usize) -> Result<Vec<u8>, Refused> {
        let or = |n: u32, usual| if n == 0 { usual } else { n };
        let (width, height, rate) = (or(self.width, 1280), or(self.height, 800), or(self.rate, 75000));
        if width > 1 << 16 || height > 1 << 16 {
            return Err(Refused::new(format!("no monitor has {width}x{height} points: 65536 is the most")));
        }
        let across = Way { seen: width, blank: width * 35 / 100, front: width * 25 / 100, pulse: width * 3 / 100 };
        let down = Way { seen: height, blank: height * 35 / 1000, front: height * 5 / 1000, pulse: height * 5 / 1000 };
        let clock = u128::from(rate) * u128::from(width + across.blank) * u128::from(height + down.blank) / 10_000_000;
        let Some(clock) = u32::try_from(clock).ok().filter(|c| *c < 1 << 24) else {
            return Err(Refused::new(format!("{width}x{height} at {rate} thousandths of Hz is too fast for a monitor")));
        };
        let large = width >= 4096 || height >= 4096 || clock >= 1 << 16;
        let mm = |points: u32| points * 254 / 10 / 100;
        let real = if self.real.0 != 0 && self.real.1 != 0 { self.real } else { (mm(width), mm(height)) };
        let fits = |w: u32, h: u32| (self.widest == 0 || w <= self.widest) && (self.highest == 0 || h <= self.highest);

        let mut b = vec![0; room.min(384) / 128 * 128];
        if b.is_empty() {
            return Err(Refused::new("a monitor needs 128 bytes"));
        }
        b[..38].copy_from_slice(&[
            0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0, // It is one of these.
            0x4a, 0x14, 0x34, 0x12, 0, 0, 0, 0, 42, 24, 1, 4, // Who made it and when, and the version.
            0xa5, (real.0 / 10) as u8, (real.1 / 10) as u8, 0x78, 0x06, // Digital, of that size, and of a gamma of 2.2.
            0xee, 0x91, 0xa3, 0x54, 0x4c, 0x99, 0x26, 0x0f, 0x50, 0x54, // The colours of sRGB.
            0, 0, 0,
        ]);
        b[35] = u8::from(fits(800, 600)) | u8::from(fits(640, 480)) << 5;
        b[36] = u8::from(fits(1024, 768)) << 3;

        let mut standard = Vec::new();
        let mut third = [0; 18];
        third[..6].copy_from_slice(&[0, 0, 0, 0xf7, 0, 10]);
        let mut codes = Vec::new();
        for Offer(w, h, code, bit) in OFFERS.iter().filter(|o| fits(o.0, o.1)) {
            codes.extend(code);
            if standard.len() < 16 {
                let shape = match () {
                    () if w * 10 == h * 16 => 0,
                    () if w * 3 == h * 4 => 1,
                    () if w * 4 == h * 5 => 2,
                    () if w * 9 == h * 16 => 3,
                    () => continue,
                };
                if let Ok(wide) = u8::try_from(w / 8 - 31) {
                    standard.extend([wide, shape << 6]);
                }
            } else if let Some((at, bit)) = bit {
                third[*at] |= 1 << bit;
            }
        }
        standard.resize(16, 1);
        b[38..54].copy_from_slice(&standard);

        let mut all = Vec::new();
        if !large {
            all.push(detailed(clock, &across, &down, real));
        }
        all.push(third);
        // From 50 to 125 Hz, from 30 to 160 kHz, and up to 2550 MHz.
        all.push(*b"\0\0\0\xfd\0\x32\x7d\x1e\xa0\xff\x01\n      ");
        all.push(*b"\0\0\0\xfc\0QEMU Monitor\n");
        let mut empty = [0; 18];
        empty[3] = 0x10;
        let mut all = all.into_iter().chain(std::iter::repeat(empty));
        for place in b[54..126].as_chunks_mut::<18>().0 {
            *place = all.next().unwrap_or(empty);
        }
        let blocks = b.len() / 128;
        b[126] = blocks.min(if large { 3 } else { 2 }) as u8 - 1;
        sum(&mut b[..128]);
        if blocks > 1 {
            let b = &mut b[128..256];
            let from = 5 + codes.len();
            b[..5].copy_from_slice(&[2, 3, from as u8, 0, 0x40 | codes.len() as u8]);
            b[5..from].copy_from_slice(&codes);
            for place in b[from..127].as_chunks_mut::<18>().0 {
                *place = all.next().unwrap_or(empty);
            }
            sum(b);
        }
        if blocks > 2 && large {
            let b = &mut b[256..384];
            b[..8].copy_from_slice(&[0x70, 0x13, 0x17, 3, 0, 3, 0, 0x14]);
            b[8..11].copy_from_slice(&clock.to_le_bytes()[..3]);
            b[11] = 0x88;
            let numbers = [across.seen, across.blank, across.front, across.pulse, down.seen, down.blank, down.front, down.pulse];
            for (place, n) in b[12..28].as_chunks_mut().0.iter_mut().zip(numbers) {
                *place = (n.wrapping_sub(1) as u16).to_le_bytes();
            }
            sum(&mut b[1..29]);
            sum(b);
        }
        Ok(b)
    }
}

/// The last byte makes that all of them are 0 together.
fn sum(b: &mut [u8]) {
    if let Some((last, all)) = b.split_last_mut() {
        *last = all.iter().fold(0u8, |s, n| s.wrapping_sub(*n));
    }
}

/// The 18 bytes of a timing. Every number has less than 12 bits, and the clock 16.
fn detailed(clock: u32, x: &Way, y: &Way, (wide, high): (u32, u32)) -> [u8; 18] {
    let two = |a: u32, b: u32| ((a >> 8 & 15) << 4 | (b >> 8 & 15)) as u8;
    [
        clock as u8,
        (clock >> 8) as u8,
        x.seen as u8,
        x.blank as u8,
        two(x.seen, x.blank),
        y.seen as u8,
        y.blank as u8,
        two(y.seen, y.blank),
        x.front as u8,
        x.pulse as u8,
        ((y.front & 15) << 4 | (y.pulse & 15)) as u8,
        ((x.front >> 8 & 3) << 6 | (x.pulse >> 8 & 3) << 4 | (y.front >> 4 & 3) << 2 | (y.pulse >> 4 & 3)) as u8,
        wide as u8,
        high as u8,
        two(wide, high),
        0,
        0,
        0x18,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(width: u32, height: u32) -> Monitor {
        Monitor { width, height, ..Monitor::default() }
    }
    fn hex(text: &str) -> Vec<u8> {
        text.split_whitespace().map(|b| u8::from_str_radix(b, 16).unwrap()).collect()
    }

    /// Those that the description worked out.
    #[test]
    fn known_ones() {
        let first = "00 ff ff ff ff ff ff 00 4a 14 34 12 00 00 00 00 2a 18 01 04 a5 20 14 78 06 ee 91 a3 54 4c 99 26 0f 50 54 21 08 00 e1 c0 d1 c0 d1 00 a9 40 b3 00
            95 00 81 80 81 40 ea 29 00 c0 51 20 1c 30 40 26 44 40 45 cb 10 00 00 18 00 00 00 f7 00 0a 00 40 82 00 28 20 00 00 00 00 00 00 00 00 00 fd 00 32
            7d 1e a0 ff 01 0a 20 20 20 20 20 20 00 00 00 fc 00 51 45 4d 55 20 4d 6f 6e 69 74 6f 72 0a 01 39";
        let b = Monitor::default().bytes(384).unwrap();
        assert_eq!(b[..128], hex(first));
        assert_eq!(b[128..142], hex("02 03 0b 00 46 7d 65 60 59 1f 61 00 00 00"));
        assert_eq!((b[255], &b[256..]), (0x2f, &[0; 128][..]));
        let b = of(1920, 1080).bytes(384).unwrap();
        assert_eq!((b[54..72].to_vec(), b[127]), (hex("d2 54 80 a0 72 38 25 40 e0 39 55 40 e7 12 11 00 00 18"), 0xaf));
        let b = of(5120, 2160).bytes(384).unwrap();
        assert_eq!((b[54..60].to_vec(), b[126], b[127]), (hex("00 00 00 f7 00 0a"), 2, 0x56));
        assert_eq!(b[256..286], hex("70 13 17 03 00 03 00 14 96 c4 01 88 ff 13 ff 06 ff 04 98 00 6f 08 4a 00 09 00 09 00 54 00"));
        assert_eq!(b[383], 0x90);
    }

    #[test]
    fn any_one() {
        for (w, h, rate) in [(1, 1, 0), (1, 65536, 1), (65536, 1, 1), (4095, 2000, 0), (4096, 1, 0), (640, 480, 60000), (3840, 2160, 60000)] {
            for room in [128, 256, 384, 1024] {
                let b = Monitor { rate, widest: 1000, highest: 700, ..of(w, h) }.bytes(room).unwrap();
                assert_eq!(b.len(), room.min(384));
                assert!(b.chunks(128).all(|b| b.iter().fold(0u8, |a, b| a.wrapping_add(*b)) == 0), "{w} {h}");
                assert_eq!((b[35], b[36], b[38]), (0x21, 0, 1), "what is over the limits is not offered");
            }
        }
        assert!(of(65537, 1).bytes(384).is_err() && of(65536, 65536).bytes(384).is_err() && of(640, 480).bytes(127).is_err());
        assert!(Monitor { rate: u32::MAX, ..of(1920, 1080) }.bytes(384).is_err());
    }
}
