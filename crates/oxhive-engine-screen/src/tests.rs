// Own
//! The chip and its picture together, as a guest and somebody who looks see them.
use crate::chip::{Vga, video_memory};
use crate::regs::{dispi, port};
use crate::scan::Seen;
use crate::surface::Surface;

const MIB: u64 = 1 << 20;

fn vga() -> Vga {
    let mut v = Vga::new(video_memory(MIB).unwrap(), MIB, false).unwrap();
    v.port_write(port::MISC, 0x67);
    v
}
fn pairs(v: &mut Vga, at: u16, all: &[(u8, u8)]) {
    for (n, value) in all {
        v.port_write(at, *n);
        v.port_write(at + 1, *value);
    }
}
fn attributes(v: &mut Vga, all: &[(u8, u8)]) {
    v.port_read(port::STATUS_1);
    for (n, value) in all {
        v.port_write(port::ATTRIBUTE, *n);
        v.port_write(port::ATTRIBUTE, *value);
    }
    v.port_write(port::ATTRIBUTE, 0x20);
}
fn colours(v: &mut Vga, all: &[(u8, [u8; 3])]) {
    for (n, c) in all {
        v.port_write(port::DAC_WRITE, *n);
        c.iter().for_each(|c| v.port_write(port::DAC, *c));
    }
}
fn display(v: &mut Vga, all: &[(usize, u16)]) {
    for (n, value) in all {
        v.set_display_index(*n as u16);
        v.display_write(*value);
    }
}
fn seen(v: &Vga, to: &mut Surface) -> bool {
    Seen::of(&v.s, v.size()).draw(v.video(), to, true)
}
fn size(s: &Surface) -> (usize, usize) {
    (s.width(), s.height())
}

/// 80 by 25 letters of 9 by 16, as the mode 3 of every PC.
fn text(v: &mut Vga) {
    pairs(v, port::SEQUENCER_INDEX, &[(1, 0), (2, 4), (3, 0), (4, 6)]);
    // The letters, one after another, in the plane 2.
    pairs(v, port::GRAPHICS_INDEX, &[(3, 0), (5, 0), (6, 4), (8, 0xff)]);
    pairs(v, port::CRT_INDEX, &[(0x11, 0), (0x17, 0xa3)]);
    v.memory_write(0x41 * 32, 0x81);
    v.memory_write(0xc4 * 32 + 1, 0xff);
    pairs(v, port::SEQUENCER_INDEX, &[(2, 3), (4, 2)]);
    pairs(v, port::GRAPHICS_INDEX, &[(5, 0x10), (6, 0x0e)]);
    pairs(v, port::CRT_INDEX, &[(1, 79), (7, 0x1f), (9, 0x4f), (0x0a, 14), (0x0b, 15), (0x0c, 0), (0x0d, 0), (0x0e, 0), (0x0f, 2), (0x12, 0x8f), (0x13, 40), (0x18, 0xff)]);
    attributes(v, &[(0, 0), (1, 1), (7, 7), (0x10, 4), (0x12, 15), (0x13, 8)]);
    colours(v, &[(0, [0, 0, 0]), (1, [0, 0, 42]), (7, [42, 42, 42])]);
}

#[test]
fn a_text() {
    let mut v = vga();
    text(&mut v);
    for (n, b) in [0x41, 0x17, 0xc4, 0x07].into_iter().enumerate() {
        v.memory_write(0x18000 + n as u64, b);
    }
    assert_eq!([v.memory_read(0x18000), v.memory_read(0x18001), v.memory_read(0x18002)], [0x41, 0x17, 0xc4]);
    let mut s = Surface::default();
    assert!(seen(&v, &mut s));
    assert_eq!(size(&s), (720, 400));
    let (grey, blue) = (0xa8a8a8, 0x0000a8);
    assert_eq!(s.row(0)[..9], [grey, blue, blue, blue, blue, blue, blue, grey, blue]);
    // The lines go on to the next letter, and the letters do not.
    assert_eq!(s.row(1)[..20], [[blue; 9].as_slice(), &[grey; 9], &[0; 2]].concat());
    // The cursor has the first colour of its letter.
    v.memory_write(0x18005, 0x07);
    seen(&v, &mut s);
    assert_eq!((s.row(13)[18], s.row(14)[18..27].to_vec(), s.row(15)[27]), (0, vec![grey; 9], 0));
    Seen::of(&v.s, v.size()).draw(v.video(), &mut s, false);
    assert_eq!(s.row(14)[18], 0);
    s.take();
    v.memory_write(0x18000, 0x20);
    Seen::of(&v.s, v.size()).draw(v.video(), &mut s, false);
    let changed = s.take().rects(1000);
    assert!(!changed.is_empty() && changed.iter().all(|r| r.x == 0 && r.width == 16 && r.y < 16), "{changed:?}");
}

#[test]
fn sixteen_colours_and_the_latch() {
    let mut v = vga();
    pairs(&mut v, port::SEQUENCER_INDEX, &[(1, 1), (2, 15), (4, 6)]);
    pairs(&mut v, port::GRAPHICS_INDEX, &[(0, 0), (1, 0), (3, 0), (5, 2), (6, 5), (7, 15), (8, 0xff)]);
    pairs(&mut v, port::CRT_INDEX, &[(0x11, 0), (1, 79), (7, 0x3e), (9, 0x40), (0x12, 0xdf), (0x13, 40), (0x17, 0xe3), (0x18, 0xff)]);
    let all: Vec<(u8, u8)> = (0..16).map(|n| (n, n)).chain([(0x10, 1), (0x12, 15)]).collect();
    attributes(&mut v, &all);
    colours(&mut v, &[(5, [63, 0, 63]), (9, [0, 63, 0])]);
    // Only the bits of the mask, with the colour 5, and then 9 in some others.
    v.memory_read(80);
    pairs(&mut v, port::GRAPHICS_INDEX, &[(8, 0xf0)]);
    v.memory_write(80, 5);
    v.memory_read(80);
    pairs(&mut v, port::GRAPHICS_INDEX, &[(8, 0x01)]);
    v.memory_write(80, 9);
    let mut s = Surface::default();
    assert!(seen(&v, &mut s));
    assert_eq!(size(&s), (640, 480));
    assert_eq!(s.row(1)[..9], [0xff00ff, 0xff00ff, 0xff00ff, 0xff00ff, 0, 0, 0, 0x00ff00, 0]);
    // Looking for a colour.
    pairs(&mut v, port::GRAPHICS_INDEX, &[(5, 8), (2, 5)]);
    assert_eq!(v.memory_read(80), 0xf0);
    // The latch goes whole to another place.
    pairs(&mut v, port::GRAPHICS_INDEX, &[(5, 1)]);
    v.memory_write(81, 0);
    seen(&v, &mut s);
    assert_eq!(s.row(1)[..8], s.row(1)[8..16]);
    // Moved three points to the left.
    attributes(&mut v, &[(0x13, 3)]);
    seen(&v, &mut s);
    assert_eq!(s.row(1)[..6], [0xff00ff, 0, 0, 0, 0x00ff00, 0xff00ff]);
}

/// 320 by 200 points of 256 colours, seen twice each way.
fn mode_13(v: &mut Vga) {
    pairs(v, port::SEQUENCER_INDEX, &[(1, 1), (2, 15), (4, 14)]);
    pairs(v, port::GRAPHICS_INDEX, &[(5, 0x40), (6, 5), (8, 0xff)]);
    pairs(v, port::CRT_INDEX, &[(0x11, 0), (1, 79), (7, 0x1f), (9, 0x41), (0x12, 0x8f), (0x13, 40), (0x14, 0x40), (0x17, 0xa3), (0x18, 0xff)]);
    attributes(v, &[(0x10, 0x41), (0x12, 15), (0x13, 0)]);
}

#[test]
fn bytes_seen_twice() {
    let mut v = vga();
    mode_13(&mut v);
    colours(&mut v, &[(200, [63, 32, 0])]);
    assert_eq!(v.direct(), Some((0xa0000, 0x10000, 0)));
    v.memory_write(321, 200);
    assert_eq!((v.memory_read(321), v.video().load_u8(321)), (200, Ok(200)), "the window shows the same");
    let mut s = Surface::default();
    seen(&v, &mut s);
    assert_eq!(size(&s), (640, 400));
    for y in 0..5 {
        let there = if (2..4).contains(&y) { 0xff8000 } else { 0 };
        assert_eq!(s.row(y)[..5], [0, 0, there, there, 0], "{y}");
    }
    // The panning is of half points.
    attributes(&mut v, &[(0x13, 2)]);
    seen(&v, &mut s);
    assert_eq!(s.row(2)[..3], [0xff8000, 0xff8000, 0]);
}

#[test]
fn the_display_registers() {
    let mut v = vga();
    attributes(&mut v, &[]);
    v.video().write(0, &[0x11; 64]).unwrap();
    display(&mut v, &[(dispi::ENABLE, 0), (dispi::WIDTH, 100), (dispi::HEIGHT, 50), (dispi::BITS, 32), (dispi::ENABLE, 0x41)]);
    assert_eq!(v.video().load_u64(0), Ok(0), "it begins black");
    let mut s = Surface::default();
    seen(&v, &mut s);
    assert_eq!(size(&s), (96, 50), "a width is a multiple of 8");
    v.video().write(4 * 97, &0x00a1_b2c3u32.to_le_bytes()).unwrap();
    seen(&v, &mut s);
    assert_eq!(s.row(1)[..2], [0, 0xa1b2c3]);
    v.s.big_first = true;
    seen(&v, &mut s);
    assert_eq!(s.row(1)[1], 0xb2a100);
    v.s.big_first = false;
    // A virtual screen, and where it is seen from.
    display(&mut v, &[(dispi::LINE_WIDTH, 200), (dispi::X, 1), (dispi::Y, 1)]);
    v.video().write(4 * 201, &0x0012_3456u32.to_le_bytes()).unwrap();
    seen(&v, &mut s);
    assert_eq!(s.row(0)[0], 0x123456);
    for (bits, bytes, colour) in [(15, vec![0xff, 0x7f], 0xffffff), (16, vec![0x00, 0xf8], 0xff0000), (24, vec![3, 2, 1], 0x010203)] {
        display(&mut v, &[(dispi::ENABLE, 0), (dispi::BITS, bits), (dispi::ENABLE, 1)]);
        v.video().write(0, &bytes).unwrap();
        seen(&v, &mut s);
        assert_eq!(s.row(0)[..2], [colour, 0], "{bits}");
    }
    // What there is no room for.
    display(&mut v, &[(dispi::BITS, 32), (dispi::WIDTH, 0xffff), (dispi::HEIGHT, 0xffff), (dispi::Y, 0xffff), (dispi::X, 0xffff)]);
    v.check(&v.s).unwrap();
    seen(&v, &mut s);
    assert_eq!(size(&s), (16000, 16));
    v.set_display_index(10);
    assert_eq!(v.display_read(), 16);
}

/// Must not 15: text, points, black, points of another size, text, with sizes that go up and down, and a photograph in between. What is drawn is always of the size that goes with it.
#[test]
fn one_mode_after_another() {
    let mut s = Surface::default();
    let mut v = vga();
    for round in 0..3 {
        text(&mut v);
        assert!(seen(&v, &mut s) && size(&s) == (720, 400), "{round}");
        mode_13(&mut v);
        assert!(seen(&v, &mut s) && size(&s) == (640, 400));
        pairs(&mut v, port::CRT_INDEX, &[(1, 39), (7, 0x1d), (0x12, 9)]);
        let mut photograph = Surface::default();
        assert!(seen(&v, &mut photograph) && size(&photograph) == (320, 10));
        assert!(seen(&v, &mut s) && size(&s) == (320, 10));
        // It is off: the same size, and black.
        v.video().write(0, &[7; 4000]).unwrap();
        v.port_read(port::STATUS_1);
        v.port_write(port::ATTRIBUTE, 0);
        assert!(seen(&v, &mut s) && size(&s) == (320, 10) && s.points().iter().all(|p| *p == 0));
        attributes(&mut v, &[]);
        for (w, h) in [(1024, 200), (8, 1), (800, 300)] {
            display(&mut v, &[(dispi::ENABLE, 0), (dispi::WIDTH, w), (dispi::HEIGHT, h), (dispi::BITS, 32), (dispi::ENABLE, 1)]);
            assert!(seen(&v, &mut s) && size(&s) == (w.into(), h.into()));
        }
        display(&mut v, &[(dispi::ENABLE, 0)]);
    }
}

/// Must not 16: whatever the guest writes in its registers, its state is one that it takes back, the window stays inside, and drawing it neither panics nor asks for what is not there.
#[test]
fn nothing_is_seen_from_out_of_the_memory() {
    let mut odd = 0x2545_f491_4f6c_dd1du64;
    let mut next = |most: u64| {
        odd ^= odd << 13;
        odd ^= odd >> 7;
        odd ^= odd << 17;
        (odd >> 20) % most
    };
    let mut s = Surface::default();
    let (mut drawn, mut texts) = (0, 0);
    for round in 0..400 {
        let mut v = vga();
        for _ in 0..next(120) {
            match next(8) {
                0..5 => {
                    let at = [port::SEQUENCER_INDEX, port::GRAPHICS_INDEX, port::CRT_INDEX, port::CRT_INDEX][next(4) as usize];
                    pairs(&mut v, at, &[(next(25) as u8, next(256) as u8)]);
                }
                5 => attributes(&mut v, &[(next(21) as u8, next(256) as u8)]),
                6 => {
                    let value = [next(65536), next(2048), next(33), 0xffff][next(4) as usize];
                    display(&mut v, &[(next(11) as usize, value as u16)]);
                }
                _ => {
                    let at = next(0x20000);
                    v.memory_write(at, next(256) as u8);
                    v.memory_read(at ^ 0x8000);
                }
            }
        }
        attributes(&mut v, &[]);
        v.check(&v.s).unwrap_or_else(|e| panic!("{round}: its own state is refused: {e}"));
        if let Some((_, len, from)) = v.direct() {
            assert!(from + len <= MIB);
        }
        let what = Seen::of(&v.s, v.size());
        if let Seen::Picture(p) = &what {
            texts += u32::from(p.is_text());
        }
        drawn += u32::from(what.draw(v.video(), &mut s, true));
    }
    assert!(drawn > 200 && texts > 20, "{drawn} drawn, {texts} of them texts");
}
