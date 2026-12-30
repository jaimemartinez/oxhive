// Public: Portable Network Graphics (PNG) Specification (Second Edition), W3C; the manual of netpbm, ppm(5)
//! Looking at a card. A [`View`] asks its device for its registers, which stops it for as long as copying them takes, and draws from its memory with nobody stopped. It does so only when it is called: whoever has one says how many times in a second.
use crate::chip::VgaState;
use crate::scan::Seen;
use crate::surface::{Rect, Surface};
use flate2::{Compression, write::ZlibEncoder};
use oxhive_engine_base::{Machine, Refused, Slot, State};
use oxhive_engine_pci::Whole;
use std::io::{self, Write};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

/// The cursor of a text is seen for so long, and then is not for as long.
const BLINK: Duration = Duration::from_millis(267);
/// What is seen of a card that has shown nothing yet.
const FIRST: (u32, u32) = (640, 480);

/// The registers of any of the cards that are looked at like this. The kind is found in the bytes themselves, that say whose they are.
fn registers(state: &[u8]) -> Option<VgaState> {
    Whole::<VgaState>::from_bytes(state).map(|w| w.device().clone()).or_else(|_| VgaState::from_bytes(state)).ok()
}

/// One that looks at a card.
pub struct View {
    machine: Weak<Machine>,
    card: Weak<Slot>,
    size: u32,
    began: Instant,
    pub surface: Surface,
}

impl View {
    /// `None` if that device has no picture.
    pub fn of(machine: &Arc<Machine>, card: &Arc<Slot>) -> Option<View> {
        let size = card.memory()?.pieces().find(|p| p.0 == 0)?.1.len();
        registers(&machine.take_one(card))?;
        let mut surface = Surface::default();
        surface.size(FIRST.0, FIRST.1).ok()?;
        Some(View { machine: Arc::downgrade(machine), card: Arc::downgrade(card), size: u32::try_from(size).ok().filter(|n| n.is_power_of_two())?, began: Instant::now(), surface })
    }
    /// The first card with a picture that the machine has.
    pub fn first(machine: &Arc<Machine>) -> Option<View> {
        machine.slots().iter().find_map(|s| View::of(machine, s))
    }
    /// Draws what is seen now. What changed is known by the surface. False if there was nothing to draw: the card is not there any more, or is being put in another mode.
    pub fn look(&mut self) -> bool {
        let (Some(machine), Some(card)) = (self.machine.upgrade(), self.card.upgrade()) else { return false };
        let (Some(state), Some(video)) = (registers(&machine.take_one(&card)), card.memory()) else { return false };
        let blink = (self.began.elapsed().as_millis() / BLINK.as_millis()).is_multiple_of(2);
        Seen::of(&state, self.size).draw(video, &mut self.surface, blink)
    }
}

/// What a card shows now.
pub fn photograph(machine: &Arc<Machine>, card: Option<&Arc<Slot>>) -> Result<Surface, Refused> {
    let mut view = match card {
        Some(card) => View::of(machine, card).ok_or_else(|| Refused::new(format!("{} has no picture", card.name())))?,
        None => View::first(machine).ok_or_else(|| Refused::new("there is no screen"))?,
    };
    view.look();
    Ok(view.surface)
}

/// As a PPM file (P6).
pub fn to_ppm(of: &Surface, out: &mut impl Write) -> io::Result<()> {
    write!(out, "P6\n{} {}\n255\n", of.width(), of.height())?;
    of.points().iter().try_for_each(|p| out.write_all(&p.to_be_bytes()[1..]))
}

/// As a PNG file, as its specification (W3C, second edition) says: eight bits of each colour, and each row less the one above.
pub fn to_png(of: &Surface, out: &mut impl Write) -> io::Result<()> {
    piece_to_png(of, Rect { x: 0, y: 0, width: of.width(), height: of.height() }, 1, out)
}
/// The same with only a piece of it, compressed from 0 to 9.
pub(crate) fn piece_to_png(of: &Surface, r: Rect, level: u32, out: &mut impl Write) -> io::Result<()> {
    out.write_all(b"\x89PNG\r\n\x1a\n")?;
    let mut piece = |name: &[u8; 4], bytes: &[u8]| {
        let mut sum = flate2::Crc::new();
        sum.update(name);
        sum.update(bytes);
        out.write_all(&(bytes.len() as u32).to_be_bytes())?;
        out.write_all(name)?;
        out.write_all(bytes)?;
        out.write_all(&sum.sum().to_be_bytes())
    };
    let mut head = Vec::from((r.width as u32).to_be_bytes());
    head.extend((r.height as u32).to_be_bytes());
    head.extend([8, 2, 0, 0, 0]);
    let mut all = ZlibEncoder::new(Vec::new(), Compression::new(level));
    let mut above = vec![0; r.width * 3];
    for y in r.y..r.y + r.height {
        let row: Vec<u8> = of.row(y)[r.x..r.x + r.width].iter().flat_map(|p| p.to_be_bytes().into_iter().skip(1)).collect();
        // The way 2: each byte, less the one over it.
        all.write_all(&[2])?;
        all.write_all(&row.iter().zip(&above).map(|(b, a)| b.wrapping_sub(*a)).collect::<Vec<u8>>())?;
        above = row;
    }
    let all = all.finish()?;
    piece(b"IHDR", &head)?;
    for part in all.chunks(1 << 20) {
        piece(b"IDAT", part)?;
    }
    piece(b"IEND", &[])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn the_files_of_a_photograph() {
        let mut s = Surface::default();
        s.size(3, 2).unwrap();
        s.put(0, 1, &[0xff0102, 0, 0x0a0b0c]);
        let mut ppm = Vec::new();
        to_ppm(&s, &mut ppm).unwrap();
        assert_eq!(ppm, [b"P6\n3 2\n255\n".as_slice(), &[0; 9], &[255, 1, 2, 0, 0, 0, 10, 11, 12]].concat());
        let mut png = Vec::new();
        to_png(&s, &mut png).unwrap();
        // The end of every file of PNG, with its sum, is in the specification.
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x03\0\0\0\x02\x08\x02\0\0\0") && png.ends_with(b"\0\0\0\0IEND\xaeB`\x82"));
        let at = png.windows(4).position(|w| w == b"IDAT").unwrap();
        let mut points = Vec::new();
        flate2::read::ZlibDecoder::new(&png[at + 4..]).read_to_end(&mut points).unwrap();
        assert_eq!(points, [[2].as_slice(), &[0; 9], &[2, 255, 1, 2, 0, 0, 0, 10, 11, 12]].concat());
    }
}
