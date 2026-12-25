//! The screen of Linux, `/dev/fb0`, written as a file.
use crate::draw::Color;
use std::{fs, io, os::unix::fs::FileExt, path::Path};

pub struct Screen {
    file: fs::File,
    pub width: usize,
    pub height: usize,
    stride: usize,
    bytes: usize,
    /// What is on it, to write only what changes.
    shown: Vec<Color>,
}

/// The size of what is seen and how it is kept, from the files of the kernel.
fn shape(modes: &str, virtual_size: &str, bits: &str, stride: &str) -> Option<(usize, usize, usize, usize)> {
    let pair = |t: &str, by: char| {
        let (a, b) = t.split_once(by)?;
        let number = |t: &str| t.chars().take_while(char::is_ascii_digit).collect::<String>().parse::<usize>().ok();
        Some((number(a)?, number(b)?))
    };
    // Such as "U:1280x800p-0". Without it, all that is kept.
    let seen = modes.lines().next().and_then(|m| pair(m.split_once(':')?.1, 'x'));
    let kept = pair(virtual_size.trim(), ',')?;
    let (w, h) = seen.filter(|s| s.0 <= kept.0 && s.1 <= kept.1).unwrap_or(kept);
    let bytes = match bits.trim() {
        "32" => 4,
        "24" => 3,
        "16" => 2,
        _ => return None,
    };
    let stride = stride.trim().parse().ok()?;
    (w > 0 && h > 0 && w <= 16384 && h <= 16384 && stride >= w * bytes).then_some((w, h, stride, bytes))
}

impl Screen {
    pub fn open(device: &Path, about: &Path) -> io::Result<Self> {
        let read = |n: &str| fs::read_to_string(about.join(n)).unwrap_or_default();
        let (width, height, stride, bytes) = shape(&read("modes"), &read("virtual_size"), &read("bits_per_pixel"), &read("stride")).ok_or_else(|| io::Error::other("the screen is not understood"))?;
        Ok(Self { file: fs::OpenOptions::new().write(true).open(device)?, width, height, stride, bytes, shown: vec![] })
    }

    /// Writes what has changed, never less than two rows at once: from a single whole row Linux works out that the
    /// change ends at the column 0, and it stays in the memory without reaching the screen.
    pub fn show(&mut self, pixels: &[Color]) -> io::Result<()> {
        let w = self.width;
        let same: Vec<bool> = pixels.chunks_exact(w).take(self.height).enumerate().map(|(y, now)| self.shown.get(y * w..(y + 1) * w) == Some(now)).collect();
        let (mut y, mut out) = (0, vec![]);
        while let Some(from) = same.iter().skip(y).position(|s| !s).map(|n| y + n) {
            let mut to = from + same[from..].iter().position(|s| *s).unwrap_or(same.len() - from);
            to = to.max((from + 2).min(same.len()));
            let from = from.min(to.saturating_sub(2));
            out.clear();
            for (n, now) in pixels[from * w..to * w].chunks_exact(w).enumerate() {
                out.resize(n * self.stride, 0);
                for &p in now {
                    match self.bytes {
                        2 => out.extend_from_slice(&((p >> 8 & 0xf800 | p >> 5 & 0x07e0 | p >> 3 & 0x1f) as u16).to_le_bytes()),
                        n => out.extend_from_slice(&p.to_le_bytes()[..n]),
                    }
                }
            }
            self.file.write_all_at(&out, (from * self.stride) as u64)?;
            y = to;
        }
        self.shown.clear();
        self.shown.extend_from_slice(pixels);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_understands_the_screens_that_there_are() {
        assert_eq!(shape("U:1280x800p-0\n", "1280,800\n", "32\n", "5120\n"), Some((1280, 800, 5120, 4)));
        assert_eq!(shape("", "1024,768\n", "16\n", "2048\n"), Some((1024, 768, 2048, 2)));
        assert_eq!(shape("U:1024x768p-0\n", "1024,1536\n", "32\n", "4352\n"), Some((1024, 768, 4352, 4)));
        for bad in [("", "", "", ""), ("", "640,480", "4", "320"), ("", "1024,768", "32", "1024"), ("", "0,0", "32", "0"), ("", "x,y", "32", "9")] {
            assert_eq!(shape(bad.0, bad.1, bad.2, bad.3), None, "{bad:?}");
        }
    }

    #[test]
    fn it_writes_each_row_in_its_place() {
        let dir = std::env::temp_dir().join(format!("oxhive-installer-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        for (n, t) in [("fb", ""), ("modes", ""), ("virtual_size", "2,2"), ("bits_per_pixel", "16"), ("stride", "6")] {
            fs::write(dir.join(n), t).unwrap();
        }
        let mut s = Screen::open(&dir.join("fb"), &dir).unwrap();
        s.show(&[0xffffff, 0xff0000, 0x00ff00, 0x0000ff]).unwrap();
        assert_eq!(fs::read(dir.join("fb")).unwrap(), [0xff, 0xff, 0x00, 0xf8, 0, 0, 0xe0, 0x07, 0x1f, 0x00]);
        fs::remove_dir_all(dir).unwrap();
    }

    /// What Linux does with each write: the rows and columns that it takes to the screen (`drm_fb_helper_memory_range_to_clip`).
    fn arrives(at: usize, long: usize, stride: usize) -> bool {
        let (end, first) = (at + long, at / stride);
        end.div_ceil(stride) - first > 1 || at % stride < end % stride
    }

    #[test]
    fn all_that_is_written_arrives_at_the_screen() {
        assert!(!arrives(5120, 5120, 5120), "a whole row alone");
        let dir = std::env::temp_dir().join(format!("oxhive-installer-rows-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let (w, h) = (4, 6);
        for (n, t) in [("fb", ""), ("modes", ""), ("virtual_size", "4,6"), ("bits_per_pixel", "32"), ("stride", "16")] {
            fs::write(dir.join(n), t).unwrap();
        }
        let mut s = Screen::open(&dir.join("fb"), &dir).unwrap();
        let mut now = vec![1; w * h];
        s.show(&now).unwrap();
        // Any rows that change: those alone, at the ends, and several apart.
        for (turn, changed) in (0..1u32 << h).enumerate() {
            for y in (0..h).filter(|y| changed >> y & 1 == 1) {
                now[y * w] = turn as u32 + 2;
            }
            // What is not written again would stay with this.
            fs::write(dir.join("fb"), [0xee; 96]).unwrap();
            s.show(&now).unwrap();
            let got = fs::read(dir.join("fb")).unwrap();
            let rows: Vec<bool> = got.chunks(16).map(|r| r != [0xee; 16]).collect();
            for y in 0..h {
                assert!(changed >> y & 1 == 0 || rows[y], "{changed:b}: the row {y} is written");
                assert!(!rows[y] || y > 0 && rows[y - 1] || y + 1 < h && rows[y + 1], "{changed:b}: the row {y} goes alone");
                assert!(!rows[y] || got[y * 16..][..4] == now[y * w].to_le_bytes(), "{changed:b}: the row {y} is right");
            }
        }
        fs::remove_dir_all(dir).unwrap();
    }
}
