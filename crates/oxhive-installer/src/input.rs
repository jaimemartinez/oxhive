//! The keyboard, as the console gives it once its layout is applied, and the mouse, as `/dev/input/mice` gives it.

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Key {
    Char(char),
    Up,
    Down,
    Left,
    Right,
    Tab,
    BackTab,
    Enter,
    Erase,
    EraseAll,
    Escape,
    F2,
    F5,
}

/// What was pressed. What is left halfway stays in `bytes` for the next time.
pub fn keys(bytes: &mut Vec<u8>) -> Vec<Key> {
    let mut out = vec![];
    // As the console of Linux sends them, longest first.
    const NAMED: [(&[u8], Option<Key>); 9] = [
        (b"\x1b[[B", Some(Key::F2)),
        (b"\x1b[[E", Some(Key::F5)),
        (b"\x1b[A", Some(Key::Up)),
        (b"\x1b[B", Some(Key::Down)),
        (b"\x1b[C", Some(Key::Right)),
        (b"\x1b[D", Some(Key::Left)),
        (b"\x1b[Z", Some(Key::BackTab)),
        (b"\x1b\t", Some(Key::BackTab)),
        (b"\x1b\x1b", Some(Key::Escape)),
    ];
    loop {
        let rest = &bytes[..];
        let Some(&first) = rest.first() else { break };
        if let Some((k, key)) = NAMED.iter().find(|(k, _)| rest.starts_with(k)) {
            out.extend(*key);
            bytes.drain(..k.len());
            continue;
        }
        let used = match first {
            0x1b if rest.len() == 1 => {
                // Alone, it is the key: the console sends the others whole.
                out.push(Key::Escape);
                1
            }
            0x1b if rest[1] == b'[' => match rest.iter().skip(2).position(|b| (0x40..0x7f).contains(b) && *b != b'[') {
                // Another one, which does nothing.
                Some(n) => n + 3,
                None if rest.len() < 16 => break,
                None => rest.len(),
            },
            0x1b => 2,
            b'\r' | b'\n' => {
                out.push(Key::Enter);
                1
            }
            b'\t' => {
                out.push(Key::Tab);
                1
            }
            0x7f | 0x08 => {
                out.push(Key::Erase);
                1
            }
            0x15 => {
                out.push(Key::EraseAll);
                1
            }
            0..0x20 => 1,
            _ => {
                let long = match first {
                    0..0x80 => 1,
                    0xc2..0xe0 => 2,
                    0xe0..0xf0 => 3,
                    0xf0..0xf5 => 4,
                    _ => 0,
                };
                if long > rest.len() {
                    break;
                }
                match std::str::from_utf8(&rest[..long]).ok().and_then(|t| t.chars().next()) {
                    Some(c) => {
                        out.push(Key::Char(c));
                        long
                    }
                    None => 1,
                }
            }
        };
        bytes.drain(..used);
    }
    out
}

/// Where the arrow is, in pixels, and whether its button is pressed.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Mouse {
    pub x: f32,
    pub y: f32,
    pub down: bool,
}

impl Mouse {
    /// Three bytes for each movement. True if the button has just been pressed. The mouse of a remote console says where
    /// it is, not how far it moved: Linux turns that into steps over a screen of 1024x768, from its middle, as ours.
    pub fn moved(&mut self, b: [u8; 3], width: usize, height: usize) -> bool {
        let far = |sign: u8, v: u8| if b[0] & sign != 0 { v as f32 - 256.0 } else { v as f32 };
        self.x = (self.x + far(0x10, b[1]) * width as f32 / 1024.0).clamp(0.0, width as f32 - 1.0);
        self.y = (self.y - far(0x20, b[2]) * height as f32 / 768.0).clamp(0.0, height as f32 - 1.0);
        let before = std::mem::replace(&mut self.down, b[0] & 1 != 0);
        self.down && !before
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_of_the_console() {
        let mut b = "aé€\x1b[A\x1b[[E\t\x1b[Z\r\x7f\x1b[3~ñ".as_bytes().to_vec();
        assert_eq!(keys(&mut b), [Key::Char('a'), Key::Char('é'), Key::Char('€'), Key::Up, Key::F5, Key::Tab, Key::BackTab, Key::Enter, Key::Erase, Key::Char('ñ')]);
        assert!(b.is_empty());
        // In two halves.
        let mut b = vec![0xc3];
        assert_eq!(keys(&mut b), []);
        b.push(0xb1);
        assert_eq!(keys(&mut b), [Key::Char('ñ')]);
        // Anything ends.
        for a in 0..=255u8 {
            for c in 0..=255u8 {
                keys(&mut vec![a, c, 0x1b, a, c]);
            }
        }
    }

    #[test]
    fn the_mouse_stays_on_the_screen() {
        let mut m = Mouse { x: 900.0, y: 700.0, down: false };
        assert!(m.moved([0x09, 10, 0], 1024, 768));
        assert_eq!((m.x, m.y), (910.0, 700.0));
        assert!(!m.moved([0x09 | 0x20, 200, 0x80], 1024, 768));
        assert_eq!((m.x, m.y), (1023.0, 767.0));
        assert!(!m.moved([0x38, 0, 255], 1024, 768));
        assert_eq!(m.y, 767.0);
        // That of a remote console gets from the middle to every edge.
        for (w, h) in [(800, 600), (1280, 800), (3840, 2160)] {
            for (sx, sy, x, y) in [(0x00, 0x20, w - 1, h - 1), (0x10, 0x00, 0, 0)] {
                let mut m = Mouse { x: w as f32 / 2.0, y: h as f32 / 2.0, down: false };
                let half = |sign: bool, n: u8| if sign { n.wrapping_neg() } else { n };
                for _ in 0..8 {
                    m.moved([sx | sy, half(sx != 0, 64), half(sy != 0, 48)], w, h);
                }
                assert_eq!((m.x, m.y), (x as f32, y as f32), "{w}x{h}");
            }
        }
    }
}
